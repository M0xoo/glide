// glide-voice: on-device streaming speech-to-text for Glide (Apple SpeechAnalyzer).
//
// Glide runs this inside its app bundle and talks to it over pipes:
//   stdin  (one command a line): start | next | stop | cancel | context <word>\t<word>… | quit
//     `next` ends the current utterance but keeps the mic open: the audio goes straight on
//     into a fresh (pre-warmed) analyzer, so nothing said after the cut is lost or delayed.
//   stdout (one JSON event a line); `u` numbers the utterance an event belongs to:
//     {"type":"ready","locale":"en_US"}            model loaded, an analyzer is warm
//     {"type":"permission","mic":"granted|denied|undetermined"}
//     {"type":"status","message":"…"}             e.g. downloading the speech model
//     {"type":"listening","u":3}                   utterance 3 is taking the audio
//     {"type":"level","rms":0.12}                  input level, ~20 a second
//     {"type":"partial","u":3,"text":"…"}          volatile text: replaces the previous partial
//     {"type":"final","u":3,"text":"…"}            settled text: append it, clear the partial
//     {"type":"ended","u":3,"finalize_ms":120}     after `stop`/`next`: all of 3 has been delivered
//     {"type":"cancelled","u":3}
//     {"type":"error","message":"…","permission":true?}
//
// `glide-voice --file speech.aiff [--cut-at 2.5]…` streams a file through the same path in real
// time (calling `next` at each cut) and exits: Glide's tests use it.
//
// The mic is open only between `start` and `stop`/`cancel`, so macOS shows its recording
// indicator only while the user is talking to Glide.

import AVFoundation
import Foundation
import Speech

// MARK: - Output

let out = FileHandle.standardOutput
let outLock = NSLock()

func emit(_ fields: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: fields) else { return }
    outLock.lock()
    out.write(data + Data([0x0A]))
    outLock.unlock()
}

func fail(_ message: String, permission: Bool = false) {
    var f: [String: Any] = ["type": "error", "message": message]
    if permission { f["permission"] = true }
    emit(f)
}

// MARK: - One utterance

/// An analyzer fed from an async stream. Built ahead of time (warm) so `start` only has to open
/// the mic.
final class Utterance {
    nonisolated(unsafe) static var count = 0
    let id: Int
    let analyzer: SpeechAnalyzer
    let transcriber: SpeechTranscriber
    let input: AsyncStream<AnalyzerInput>.Continuation
    private let stream: AsyncStream<AnalyzerInput>
    private var results: Task<Void, Never>?

    init(locale: Locale, context: [String]) async throws {
        Utterance.count += 1
        id = Utterance.count
        transcriber = SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            reportingOptions: [.volatileResults, .fastResults],
            attributeOptions: []
        )
        let ctx = AnalysisContext()
        if !context.isEmpty { ctx.contextualStrings[.general] = context }
        analyzer = SpeechAnalyzer(modules: [transcriber])
        (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        try await analyzer.setContext(ctx)
        try await analyzer.prepareToAnalyze(in: await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]))
    }

    func begin() async throws {
        let transcriber = self.transcriber
        let id = self.id
        results = Task {
            do {
                for try await r in transcriber.results {
                    let text = String(r.text.characters)
                    emit(["type": r.isFinal ? "final" : "partial", "u": id, "text": text])
                }
            } catch is CancellationError {
                // Cancelled on purpose (`cancel`): not a failure.
            } catch {
                if !Task.isCancelled { fail("Transcription failed: \(error.localizedDescription)") }
            }
        }
        try await analyzer.start(inputSequence: stream)
    }

    /// No more audio: deliver everything said so far.
    func finish() async {
        input.finish()
        do { try await analyzer.finalizeAndFinishThroughEndOfInput() } catch { fail("Couldn't finish: \(error.localizedDescription)") }
        await results?.value
    }

    func cancel() async {
        input.finish()
        await analyzer.cancelAndFinishNow()
        results?.cancel()
    }
}

// MARK: - Audio

/// Where converted audio goes: the live utterance, or (between two, for the moment a cold
/// analyzer takes to build) a short backlog handed to the next one, so no word is dropped.
final class Sink: @unchecked Sendable {
    private let lock = NSLock()
    private var target: AsyncStream<AnalyzerInput>.Continuation?
    private var backlog: [AnalyzerInput] = []

    func yield(_ input: AnalyzerInput) {
        lock.lock(); defer { lock.unlock() }
        if let target { target.yield(input) } else if backlog.count < 400 { backlog.append(input) }
    }

    /// Send from now on to `next` (backlog first). Returns the previous target.
    func attach(_ next: AsyncStream<AnalyzerInput>.Continuation) {
        lock.lock(); defer { lock.unlock() }
        for b in backlog { next.yield(b) }
        backlog.removeAll()
        target = next
    }

    /// Hold audio until the next `attach`.
    func detach() {
        lock.lock(); defer { lock.unlock() }
        target = nil
    }

    func reset() {
        lock.lock(); defer { lock.unlock() }
        target = nil
        backlog.removeAll()
    }
}

/// Converts mic buffers to the analyzer's format and reports the input level.
final class Feeder {
    private let target: AVAudioFormat
    private var converter: AVAudioConverter?
    private var lastLevel = Date.distantPast

    init(target: AVAudioFormat) { self.target = target }

    func feed(_ buffer: AVAudioPCMBuffer, into input: Sink) {
        reportLevel(buffer)
        if buffer.format == target {
            input.yield(AnalyzerInput(buffer: buffer))
            return
        }
        if converter == nil || converter?.inputFormat != buffer.format {
            converter = AVAudioConverter(from: buffer.format, to: target)
            converter?.primeMethod = .none
        }
        guard let converter else { return }
        let ratio = target.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * ratio).rounded(.up)) + 16
        guard let outBuf = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
        var fed = false
        var error: NSError?
        converter.convert(to: outBuf, error: &error) { _, status in
            if fed { status.pointee = .noDataNow; return nil }
            fed = true
            status.pointee = .haveData
            return buffer
        }
        if error == nil, outBuf.frameLength > 0 { input.yield(AnalyzerInput(buffer: outBuf)) }
    }

    private func reportLevel(_ buffer: AVAudioPCMBuffer) {
        let now = Date()
        guard now.timeIntervalSince(lastLevel) >= 0.05, let ch = buffer.floatChannelData?[0] else { return }
        lastLevel = now
        let n = Int(buffer.frameLength)
        guard n > 0 else { return }
        var sum: Float = 0
        for i in 0..<n { sum += ch[i] * ch[i] }
        emit(["type": "level", "rms": Double((sum / Float(n)).squareRoot())])
    }
}

// MARK: - The service

actor Voice {
    private let locale: Locale
    private let format: AVAudioFormat
    private let audio = AVAudioEngine()
    private var context: [String] = []
    private var warm: Utterance?
    private var live: Utterance?

    init(locale: Locale, format: AVAudioFormat) {
        self.locale = locale
        self.format = format
    }

    func setContext(_ words: [String]) { context = words; warm = nil }

    /// Build the next utterance ahead of time.
    func prewarm() async {
        if warm == nil { warm = try? await Utterance(locale: locale, context: context) }
    }

    private let sink = Sink()
    private var micOpen = false

    func start() async {
        if let u = live {
            // Already listening (Glide lost track, e.g. after an error): say so again.
            emit(["type": "listening", "u": u.id])
            return
        }
        guard await micAllowed() else { return }
        do {
            try openMic()
            try await attachNext()
        } catch {
            closeMic()
            fail("Couldn't start listening: \(error.localizedDescription)")
        }
    }

    /// End this utterance, keep listening: the mic stays open and the audio goes on into the
    /// next analyzer while this one settles its last words.
    func next() async {
        guard let u = live else { return }
        sink.detach()
        live = nil
        Task.detached {
            let t0 = Date()
            await u.finish()
            emit(["type": "ended", "u": u.id, "finalize_ms": Int(Date().timeIntervalSince(t0) * 1000)])
        }
        do { try await attachNext() } catch {
            closeMic()
            fail("Couldn't keep listening: \(error.localizedDescription)")
        }
    }

    func stop() async {
        guard let u = live else { return }
        live = nil
        closeMic()
        let t0 = Date()
        await u.finish()
        emit(["type": "ended", "u": u.id, "finalize_ms": Int(Date().timeIntervalSince(t0) * 1000)])
        await prewarm()
    }

    func cancel() async {
        guard let u = live else { return }
        live = nil
        closeMic()
        await u.cancel()
        emit(["type": "cancelled", "u": u.id])
        await prewarm()
    }

    /// Hand the audio to the warm utterance (or a new one), then warm the one after.
    private func attachNext() async throws {
        let u: Utterance
        if let w = warm { u = w } else { u = try await Utterance(locale: locale, context: context) }
        warm = nil
        try await u.begin()
        live = u
        emit(["type": "listening", "u": u.id])
        sink.attach(u.input)
        await prewarm()
    }

    /// The input device changed (AirPods connected, a mic plugged in): AVAudioEngine stops and
    /// drops its tap. Reopen on the new device and carry on with the same utterance.
    func inputChanged() {
        guard micOpen else { return }
        micOpen = false
        audio.inputNode.removeTap(onBus: 0)
        audio.stop()
        do {
            try installTap()
        } catch {
            fail("Lost the microphone: \(error.localizedDescription)")
        }
    }

    private func openMic() throws {
        guard !micOpen else { return }
        sink.reset()
        try installTap()
    }

    private func installTap() throws {
        let feeder = Feeder(target: format)
        let sink = self.sink
        let node = audio.inputNode
        // 512 frames (~11 ms): the level, and so "you're talking", shows without delay.
        node.installTap(onBus: 0, bufferSize: 512, format: node.outputFormat(forBus: 0)) { buffer, _ in
            feeder.feed(buffer, into: sink)
        }
        audio.prepare()
        do { try audio.start() } catch {
            node.removeTap(onBus: 0)
            throw error
        }
        micOpen = true
    }

    private func closeMic() {
        sink.reset()
        guard micOpen else { return }
        micOpen = false
        audio.inputNode.removeTap(onBus: 0)
        audio.stop()
    }

    private func micAllowed() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return true
        case .notDetermined:
            let ok = await AVCaptureDevice.requestAccess(for: .audio)
            emit(["type": "permission", "mic": ok ? "granted" : "denied"])
            if !ok { fail("Glide needs the microphone. Turn it on in System Settings › Privacy & Security › Microphone.", permission: true) }
            return ok
        default:
            fail("Glide needs the microphone. Turn it on in System Settings › Privacy & Security › Microphone.", permission: true)
            return false
        }
    }

    /// Tests: stream a file at real-time pace through the same path, then finish.
    /// `cuts`: seconds into the file at which to call `next` (as hands-free does at a pause).
    func streamFile(_ url: URL, cuts: [Double] = []) async throws {
        var cuts = cuts.sorted()
        let file = try AVAudioFile(forReading: url)
        try await attachNext()
        let feeder = Feeder(target: format)
        let chunk = AVAudioFrameCount(file.processingFormat.sampleRate / 10)  // 100 ms
        while file.framePosition < file.length {
            guard let buf = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: chunk) else { break }
            try file.read(into: buf, frameCount: chunk)
            feeder.feed(buf, into: sink)
            try await Task.sleep(nanoseconds: 100_000_000)
            if let c = cuts.first, Double(file.framePosition) / file.processingFormat.sampleRate >= c {
                cuts.removeFirst()
                await next()
            }
        }
        guard let u = live else { return }
        live = nil
        let t0 = Date()
        await u.finish()
        emit(["type": "ended", "u": u.id, "finalize_ms": Int(Date().timeIntervalSince(t0) * 1000)])
    }
}

// MARK: - Setup

func micState() -> String {
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized: return "granted"
    case .notDetermined: return "undetermined"
    default: return "denied"
    }
}

/// Pick the user's language (or English), make sure its model is installed, and find the
/// audio format the analyzer wants.
func prepare() async throws -> (Locale, AVAudioFormat) {
    let wanted = ProcessInfo.processInfo.environment["GLIDE_VOICE_LOCALE"].map { Locale(identifier: $0) } ?? Locale.current
    var found = await SpeechTranscriber.supportedLocale(equivalentTo: wanted)
    if found == nil { found = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en_US")) }
    guard let locale = found else {
        throw NSError(domain: "glide-voice", code: 1, userInfo: [NSLocalizedDescriptionKey: "Speech recognition isn't available on this Mac."])
    }
    let probe = SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [.volatileResults], attributeOptions: [])
    let installed = await SpeechTranscriber.installedLocales.map { $0.identifier(.bcp47) }
    if !installed.contains(locale.identifier(.bcp47)), let request = try await AssetInventory.assetInstallationRequest(supporting: [probe]) {
        emit(["type": "status", "message": "Downloading the speech model for \(locale.identifier)…"])
        try await request.downloadAndInstall()
    }
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [probe]) else {
        throw NSError(domain: "glide-voice", code: 2, userInfo: [NSLocalizedDescriptionKey: "No audio format for speech recognition."])
    }
    return (locale, format)
}

// MARK: - Main

let args = CommandLine.arguments
Task {
    do {
        let (locale, format) = try await prepare()
        let voice = Voice(locale: locale, format: format)
        if let i = args.firstIndex(of: "--file"), i + 1 < args.count {
            emit(["type": "ready", "locale": locale.identifier])
            let cuts = args.indices.filter { args[$0] == "--cut-at" && $0 + 1 < args.count }.compactMap { Double(args[$0 + 1]) }
            try await voice.streamFile(URL(fileURLWithPath: args[i + 1]), cuts: cuts)
            try await Task.sleep(nanoseconds: 1_500_000_000)  // let a detached `next` finish
            exit(0)
        }
        await voice.prewarm()
        let changes = NotificationCenter.default.notifications(named: .AVAudioEngineConfigurationChange)
        Task { for await _ in changes { await voice.inputChanged() } }
        emit(["type": "permission", "mic": micState()])
        emit(["type": "ready", "locale": locale.identifier])
        // Commands arrive on a background thread; each is handled in order on the actor.
        let (commands, sink) = AsyncStream<String>.makeStream()
        Thread {
            while let line = readLine() { sink.yield(line) }
            sink.finish()
        }.start()
        for await line in commands {
            let parts = line.split(separator: " ", maxSplits: 1).map(String.init)
            switch parts.first ?? "" {
            case "start": await voice.start()
            case "next": await voice.next()
            case "stop": await voice.stop()
            case "cancel": await voice.cancel()
            case "context":
                let words = parts.count > 1 ? parts[1].split(separator: "\t").map(String.init) : []
                await voice.setContext(words)
                await voice.prewarm()
            case "quit": exit(0)
            default: break
            }
        }
        await voice.cancel()
        exit(0)
    } catch {
        fail(error.localizedDescription)
        exit(1)
    }
}
RunLoop.main.run()
