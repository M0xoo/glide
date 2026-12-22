// glide-voice: on-device streaming speech-to-text for Glide (Apple SpeechAnalyzer).
//
// Glide runs this inside its app bundle and talks to it over pipes:
//   stdin  (one command a line): start | next | stop | cancel | context <word>\t<word>… | turn | quit
//     `turn` asks whether the turn so far sounds finished (helper/turn.swift).
//     `next` ends the current utterance but keeps the mic open: the audio goes straight on
//     into a fresh (pre-warmed) analyzer, so nothing said after the cut is lost or delayed.
//   stdout (one JSON event a line); `u` numbers the utterance an event belongs to:
//     {"type":"ready","locale":"en_US"}            model loaded, an analyzer is warm
//     {"type":"permission","mic":"granted|denied|undetermined"}
//     {"type":"status","message":"…"}             e.g. downloading the speech model
//     {"type":"listening","u":3}                   utterance 3 is taking the audio
//     {"type":"level","rms":0.12}                  input level, ~20 a second
//     {"type":"partial","u":3,"text":"…","loud":…}  volatile text: replaces the previous partial
//     {"type":"early","u":3,"text":"…"}            all said so far as a quicker, rougher
//                                                  recognizer hears it (EarlyEar)
//     {"type":"final","u":3,"text":"…","loud":0.4,"peak":0.12,"alts":["…"],"words":[["Open ",0.06],…]}
//                                                  alts: the recognizer's other readings; words:
//                                                  the text in pieces, each with its own peak
//                                                  settled text: append it, clear the partial.
//                                                  loud: share of its audio above the talking
//                                                  level; peak: its loudest moment (someone at the
//                                                  mic is loud, a voice across the room is not)
//     {"type":"ended","u":3,"finalize_ms":120}     after `stop`/`next`: all of 3 has been delivered
//     {"type":"cancelled","u":3}
//     {"type":"error","message":"…","permission":true?}
//   Every event also carries "t": when it happened, in ms since 1970.
//
// `glide-voice --file speech.aiff [--cut-at 2.5]…` streams a file through the same path in real
// time (calling `next` at each cut) and exits: Glide's tests use it.
//
// `glide-voice --hear-names` reads `voice<TAB>sentence` lines on stdin. Each sentence is said
// by that system voice into a file (never out loud) and transcribed, alternatives and all, and
// printed as {"type":"heard","voice":…,"said":…,"segs":[["best","alt",…],…]}. Glide learns
// from it, when nothing else is going on, how names the recognizer doesn't know come out
// ("Saoirse" is heard "Sersha"). The mic is never opened.
//
// The mic is open only between `start` and `stop`/`cancel`, so macOS shows its recording
// indicator only while the user is talking to Glide. It runs through Apple's voice processing
// (echo cancellation), so sound the Mac itself plays is not heard as the user talking.

import AVFoundation
import Foundation
import Speech

// MARK: - Output

let out = FileHandle.standardOutput
let outLock = NSLock()

func emit(_ fields: [String: Any]) {
    var fields = fields
    fields["t"] = Int(Date().timeIntervalSince1970 * 1000)  // when it happened (ms since 1970)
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

// MARK: - The early ear

/// A second recognizer on the same audio, for the words as soon as they're said: Apple's
/// dictation model reports about every 240 ms, SpeechTranscriber once every 960. Its words are
/// rougher, so they only tell Glide what it may start on; what was said stays the main one's.
/// An analyzer of its own: sharing one, the end of a turn would wait for both.
final class EarlyEar {
    /// Off with `GLIDE_VOICE_EARLY=0`, and when the main recognizer is the dictation one. Only
    /// with a model already on this Mac: never a download for it.
    static func locale(for l: Locale) async -> Locale? {
        guard ProcessInfo.processInfo.environment["GLIDE_VOICE_EARLY"] != "0", !Utterance.dictation,
              let l = await DictationTranscriber.supportedLocale(equivalentTo: l) else { return nil }
        let id = l.identifier(.bcp47)
        return await DictationTranscriber.installedLocales.contains { $0.identifier(.bcp47) == id } ? l : nil
    }

    private let analyzer: SpeechAnalyzer
    private let transcriber: DictationTranscriber
    private let stream: AsyncStream<AnalyzerInput>
    private let input: AsyncStream<AnalyzerInput>.Continuation
    private var results: Task<Void, Never>?

    /// `nil` when it can't take the main recognizer's audio as it is.
    init?(locale: Locale, format: AVAudioFormat?, context: AnalysisContext) async {
        transcriber = DictationTranscriber(
            locale: locale,
            contentHints: [.shortForm],
            transcriptionOptions: [.punctuation],
            reportingOptions: [.volatileResults, .frequentFinalization],
            attributeOptions: []
        )
        analyzer = SpeechAnalyzer(modules: [transcriber])
        (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        guard let format, await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) == format else { return nil }
        do {
            try await analyzer.setContext(context)
            try await analyzer.prepareToAnalyze(in: format)
        } catch { return nil }
    }

    /// Reports all it has heard of utterance `u` each time it changes. It's a help, not the ear:
    /// if it fails, it goes quiet and the main one carries on.
    func begin(_ u: Int) async {
        let transcriber = self.transcriber
        results = Task {
            var settled = ""
            do {
                for try await r in transcriber.results {
                    let text = settled + String(r.text.characters)
                    if r.isFinal { settled = text }
                    emit(["type": "early", "u": u, "text": text])
                }
            } catch {}
        }
        try? await analyzer.start(inputSequence: stream)
    }

    func take(_ chunk: AnalyzerInput) { input.yield(chunk) }

    /// The turn is over: what it would still say is of no use.
    func end() {
        input.finish()
        results?.cancel()
        let analyzer = self.analyzer
        Task.detached { await analyzer.cancelAndFinishNow() }
    }
}

// MARK: - One utterance

/// An analyzer fed from an async stream. Built ahead of time (warm) so `start` only has to open
/// the mic.
final class Utterance {
    nonisolated(unsafe) private static var count = 0
    private static let countLock = NSLock()
    let id: Int
    let analyzer: SpeechAnalyzer
    let transcriber: any SpeechModule
    let input: AsyncStream<AnalyzerInput>.Continuation
    private let stream: AsyncStream<AnalyzerInput>
    private var results: Task<Void, Never>?
    private var early: EarlyEar?
    /// How loud each chunk of this utterance's audio was: (frame the chunk ends at, its level).
    /// Lets each final segment say how loud the audio behind its words was, so Glide can tell
    /// someone at the mic from a voice across the room.
    private var levels: [(from: Int, to: Int, rms: Float)] = []
    private var frames = 0
    private var rate: Double = 16000
    private let levelLock = NSLock()

    init(locale: Locale, context: [String]) async throws {
        id = Utterance.countLock.withLock {
            Utterance.count += 1
            return Utterance.count
        }
        transcriber = Utterance.makeTranscriber(locale: locale)
        let ctx = AnalysisContext()
        if !context.isEmpty { ctx.contextualStrings[.general] = context }
        analyzer = SpeechAnalyzer(modules: [transcriber])
        (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        try await analyzer.setContext(ctx)
        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber])
        if let format { rate = format.sampleRate }
        try await analyzer.prepareToAnalyze(in: format)
        if let l = await EarlyEar.locale(for: locale) { early = await EarlyEar(locale: l, format: format, context: ctx) }
    }

    /// Which of Apple's on-device recognizers: `GLIDE_VOICE_MODEL=dictation` for
    /// DictationTranscriber (built for live dictation), else SpeechTranscriber.
    static let dictation = ProcessInfo.processInfo.environment["GLIDE_VOICE_MODEL"] == "dictation"

    static func makeTranscriber(locale: Locale) -> any SpeechModule {
        // Each word's audio time is needed to tell who said it (see `spoken`).
        if dictation {
            return DictationTranscriber(
                locale: locale,
                contentHints: [.shortForm],
                transcriptionOptions: [.punctuation],
                reportingOptions: [.volatileResults, .frequentFinalization, .alternativeTranscriptions],
                attributeOptions: [.audioTimeRange]
            )
        }
        return SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            // Alternatives: Glide picks the reading that names what's on screen (glide_core::vocab).
            reportingOptions: [.volatileResults, .fastResults, .alternativeTranscriptions],
            attributeOptions: [.audioTimeRange]
        )
    }

    /// Audio for this utterance, with its level.
    func take(_ chunk: Chunk) {
        levelLock.lock()
        levels.append((frames, frames + chunk.frames, chunk.rms))
        frames += chunk.frames
        levelLock.unlock()
        input.yield(chunk.input)
        early?.take(chunk.input)
    }

    /// How loud the speech in `range` (seconds into this utterance) was: the share of it above
    /// the talking level, and its loudest chunk. Measured over the voiced part only: a range can
    /// start long before the words (a partial's runs from the last final), and the silence
    /// before and after them says nothing about who spoke.
    func loudness(of range: CMTimeRange) -> (loud: Double, peak: Double) {
        let start = Int(range.start.seconds * rate), end = Int(range.end.seconds * rate)
        guard end > start else { return (0, 0) }
        levelLock.lock(); defer { levelLock.unlock() }
        let spans = levels.compactMap { c -> (frames: Int, rms: Float)? in
            let overlap = min(c.to, end) - max(c.from, start)
            return overlap > 0 ? (overlap, c.rms) : nil
        }
        guard let first = spans.firstIndex(where: { $0.rms > voiceLevel }),
              let last = spans.lastIndex(where: { $0.rms > voiceLevel })
        else { return (0, Double(spans.map(\.rms).max() ?? 0)) }
        var loud = 0, total = 0, peak: Float = 0
        for s in spans[first...last] {
            total += s.frames
            if s.rms > talkingLevel { loud += s.frames }
            peak = max(peak, s.rms)
        }
        return (Double(loud) / Double(total), Double(peak))
    }

    /// Each run of the text (a word, with its spacing) and the loudest chunk of its own audio.
    /// Text with no time of its own (punctuation, a space) goes with the word before it, or the
    /// first word after it at the start. No timed word at all: nothing (the text stands).
    func wordPeaks(_ text: AttributedString) -> [[Any]] {
        var pieces: [(word: String, peak: Double)] = []
        var lead = ""
        for run in text.runs {
            let word = String(text[run.range].characters)
            guard let t = run.audioTimeRange, t.duration.seconds > 0, !word.trimmingCharacters(in: .whitespaces).isEmpty else {
                if pieces.isEmpty { lead += word } else { pieces[pieces.count - 1].word += word }
                continue
            }
            pieces.append((lead + word, (loudness(of: t).peak * 10000).rounded() / 10000))
            lead = ""
        }
        return pieces.map { [$0.word, $0.peak] as [Any] }
    }

    /// The audio the words of a result came from: from its first word's start to its last
    /// word's end. A result's own range runs back to the previous final, over whatever was
    /// there before the words (a TV, the echo of a video), which says nothing about who spoke.
    static func spoken(_ text: AttributedString, in range: CMTimeRange) -> CMTimeRange {
        var start: CMTime?, end: CMTime?
        for run in text.runs {
            guard let t = run.audioTimeRange, t.duration.seconds > 0 else { continue }
            if start == nil || t.start < start! { start = t.start }
            if end == nil || t.end > end! { end = t.end }
        }
        guard let start, let end, end > start else { return range }
        return CMTimeRange(start: start, end: end)
    }

    /// Words up to `frame` are settled: later ranges never reach back before it.
    func forget(before seconds: Double) {
        let frame = Int(seconds * rate)
        levelLock.lock(); defer { levelLock.unlock() }
        levels.removeAll { $0.to <= frame }
    }

    func begin() async throws {
        if let t = transcriber as? SpeechTranscriber {
            results = pump(t.results) { ($0.text, $0.range, $0.isFinal, $0.alternatives) }
        } else if let t = transcriber as? DictationTranscriber {
            results = pump(t.results) { ($0.text, $0.range, $0.isFinal, $0.alternatives) }
        }
        try await analyzer.start(inputSequence: stream)
        // Not waited for: the main recognizer never hangs on this one (its audio is kept meanwhile).
        if let early { Task { [id] in await early.begin(id) } }
    }

    /// Reports each result as it comes: its words, and how loud the audio behind them was.
    private func pump<S: AsyncSequence & Sendable>(
        _ results: S, _ parts: @escaping @Sendable (S.Element) -> (AttributedString, CMTimeRange, Bool, [AttributedString])
    ) -> Task<Void, Never> {
        let id = self.id
        return Task { [weak self] in
            do {
                for try await r in results {
                    let (text, range, isFinal, alternatives) = parts(r)
                    var event: [String: Any] = ["type": isFinal ? "final" : "partial", "u": id, "text": String(text.characters)]
                    if isFinal {
                        let alts = alternatives.map { String($0.characters) }.filter { $0 != String(text.characters) }
                        if !alts.isEmpty { event["alts"] = Array(alts.prefix(5)) }
                        // Each word's own peak: a voice across the room can share a result with
                        // the person's ("…the vote. Open Safari"), but not a word.
                        if let words = self?.wordPeaks(text), !words.isEmpty { event["words"] = words }
                    }
                    if let (loud, peak) = self?.loudness(of: Utterance.spoken(text, in: range)) {
                        event["loud"] = (loud * 1000).rounded() / 1000
                        event["peak"] = (peak * 10000).rounded() / 10000
                    }
                    emit(event)
                    if isFinal { self?.forget(before: range.end.seconds) }
                }
            } catch is CancellationError {
                // Cancelled on purpose (`cancel`): not a failure.
            } catch {
                if !Task.isCancelled { fail("Transcription failed: \(error.localizedDescription)") }
            }
        }
    }

    /// No more audio: deliver everything said so far.
    func finish() async {
        early?.end()
        input.finish()
        do { try await analyzer.finalizeAndFinishThroughEndOfInput() } catch { fail("Couldn't finish: \(error.localizedDescription)") }
        await results?.value
    }

    func cancel() async {
        early?.end()
        input.finish()
        await analyzer.cancelAndFinishNow()
        results?.cancel()
    }
}

// MARK: - Audio

/// The level above which the input counts as someone talking (Glide's engine uses the same).
let talkingLevel: Float = 0.012
/// Above this there's a voice at all (with echo cancellation, a quiet room sits at about 0.001;
/// a TV across the room talks at 0.003–0.03).
let voiceLevel: Float = 0.003

/// A piece of converted audio, its length in the analyzer's frames and how loud it was.
struct Chunk {
    let input: AnalyzerInput
    let frames: Int
    let rms: Float
}

/// Where converted audio goes: the live utterance, or (between two, for the moment a cold
/// analyzer takes to build) a short backlog handed to the next one, so no word is dropped.
final class Sink: @unchecked Sendable {
    private let lock = NSLock()
    private var target: Utterance?
    private var backlog: [Chunk] = []

    func yield(_ chunk: Chunk) {
        TurnAudio.shared.take(chunk.input.buffer)
        lock.lock(); defer { lock.unlock() }
        if let target { target.take(chunk) } else if backlog.count < 400 { backlog.append(chunk) }
    }

    /// Send from now on to `next` (backlog first).
    func attach(_ next: Utterance) {
        lock.lock(); defer { lock.unlock() }
        for b in backlog { next.take(b) }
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

/// What the analyzer hears, also handed to Glide as Opus packets (48 kHz mono, 20 ms each) while
/// it asks for them (`audio on`): for a recognizer that isn't on this Mac.
final class OpusTap: @unchecked Sendable {
    static let shared = OpusTap()
    private static let block = 960
    private let lock = NSLock()
    private var on = false
    private var resampler: AVAudioConverter?
    private var encoder: AVAudioConverter?
    private var waiting: [Float] = []
    private let pcm = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false)!

    func turn(on: Bool) {
        lock.lock(); defer { lock.unlock() }
        self.on = on
        (resampler, encoder) = (nil, nil)
        waiting.removeAll()
    }

    func take(_ buffer: AVAudioPCMBuffer) {
        lock.lock(); defer { lock.unlock() }
        guard on, let at48k = resample(buffer), let ch = at48k.floatChannelData else { return }
        waiting.append(contentsOf: UnsafeBufferPointer(start: ch[0], count: Int(at48k.frameLength)))
        while waiting.count >= OpusTap.block {
            if let packet = encode(waiting.prefix(OpusTap.block)) {
                emit(["type": "audio", "opus": packet.base64EncodedString()])
            }
            waiting.removeFirst(OpusTap.block)
        }
    }

    private func resample(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        if buffer.format == pcm { return buffer }
        if resampler?.inputFormat != buffer.format {
            resampler = AVAudioConverter(from: buffer.format, to: pcm)
            resampler?.primeMethod = .none
        }
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * 48_000 / buffer.format.sampleRate).rounded(.up)) + 16
        guard let resampler, let out = AVAudioPCMBuffer(pcmFormat: pcm, frameCapacity: capacity) else { return nil }
        return OpusTap.convert(resampler, buffer, to: out) ? out : nil
    }

    private func encode(_ samples: ArraySlice<Float>) -> Data? {
        if encoder == nil {
            var d = AudioStreamBasicDescription(mSampleRate: 48_000, mFormatID: kAudioFormatOpus, mFormatFlags: 0, mBytesPerPacket: 0, mFramesPerPacket: UInt32(OpusTap.block), mBytesPerFrame: 0, mChannelsPerFrame: 1, mBitsPerChannel: 0, mReserved: 0)
            guard let opus = AVAudioFormat(streamDescription: &d) else { return nil }
            encoder = AVAudioConverter(from: pcm, to: opus)
            encoder?.bitRate = 32_000
        }
        guard let encoder, let block = AVAudioPCMBuffer(pcmFormat: pcm, frameCapacity: AVAudioFrameCount(samples.count)) else { return nil }
        block.frameLength = AVAudioFrameCount(samples.count)
        for (i, x) in samples.enumerated() { block.floatChannelData![0][i] = x }
        let out = AVAudioCompressedBuffer(format: encoder.outputFormat, packetCapacity: 1, maximumPacketSize: max(encoder.maximumOutputPacketSize, 1_500))
        guard OpusTap.convert(encoder, block, to: out), out.packetCount == 1, let p = out.packetDescriptions?[0] else { return nil }
        return Data(bytes: out.data + Int(p.mStartOffset), count: Int(p.mDataByteSize))
    }

    private static func convert(_ converter: AVAudioConverter, _ from: AVAudioPCMBuffer, to: AVAudioBuffer) -> Bool {
        var fed = false
        var error: NSError?
        let status = converter.convert(to: to, error: &error) { _, status in
            if fed { status.pointee = .noDataNow; return nil }
            fed = true
            status.pointee = .haveData
            return from
        }
        return status != .error && error == nil
    }
}

/// Converts mic buffers to the analyzer's format and reports the input level.
final class Feeder {
    private let target: AVAudioFormat
    private var converter: AVAudioConverter?
    private var lastLevel = Date.distantPast

    init(target: AVAudioFormat) { self.target = target }

    func feed(_ raw: AVAudioPCMBuffer, into input: Sink) {
        // With voice processing on, the input can carry several channels: the first is the
        // cleaned-up voice, the rest are reference signals. Recognize the voice alone.
        let buffer = Feeder.firstChannel(of: raw)
        Injector.shared?.mix(into: buffer)
        let rms = Feeder.rms(of: buffer)
        reportLevel(rms)
        OpusTap.shared.take(buffer)
        if buffer.format == target {
            input.yield(Chunk(input: AnalyzerInput(buffer: buffer), frames: Int(buffer.frameLength), rms: rms))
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
        if error == nil, outBuf.frameLength > 0 {
            input.yield(Chunk(input: AnalyzerInput(buffer: outBuf), frames: Int(outBuf.frameLength), rms: rms))
        }
    }

    static func firstChannel(of buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer {
        let f = buffer.format
        guard f.channelCount > 1, f.commonFormat == .pcmFormatFloat32, let src = buffer.floatChannelData,
              let mono = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: f.sampleRate, channels: 1, interleaved: false),
              let out = AVAudioPCMBuffer(pcmFormat: mono, frameCapacity: buffer.frameLength)
        else { return buffer }
        out.frameLength = buffer.frameLength
        let n = Int(buffer.frameLength)
        if f.isInterleaved {
            let stride = Int(f.channelCount)
            for i in 0..<n { out.floatChannelData![0][i] = src[0][i * stride] }
        } else {
            out.floatChannelData![0].update(from: src[0], count: n)
        }
        return out
    }

    static func rms(of buffer: AVAudioPCMBuffer) -> Float {
        guard let ch = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return 0 }
        let n = Int(buffer.frameLength)
        var sum: Float = 0
        for i in 0..<n { sum += ch[i] * ch[i] }
        return (sum / Float(n)).squareRoot()
    }

    /// The level for the panel's dot and Glide's "they're talking", about 20 times a second.
    private func reportLevel(_ rms: Float) {
        let now = Date()
        guard now.timeIntervalSince(lastLevel) >= 0.05 else { return }
        lastLevel = now
        emit(["type": "level", "rms": Double(rms)])
    }
}

/// Tests only: `GLIDE_VOICE_INJECT=/path/speech.aiff@3.0` adds that recording to the mic signal
/// (after echo cancellation), starting 3 s after the mic first opens, as if the person had said it
/// into the mic. It plays once per process. Glide's end-to-end tests use it to check that the
/// person is still heard while the Mac plays something, which can't be done with the speakers
/// (whatever they play is cancelled).
/// `GLIDE_VOICE_INJECT_DIR=/path` plays each `.aiff` a test drops in that folder (in name order,
/// one at a time) as soon as it appears, then renames it `….played`: a conversation, said a turn
/// at a time. With `GLIDE_VOICE_INJECT_SOLO=1` the room is left out: the mic signal is replaced
/// by silence plus the recordings, so a case doesn't depend on who is talking nearby.
final class Injector: @unchecked Sendable {
    static let shared: Injector? = {
        let env = ProcessInfo.processInfo.environment
        if let dir = env["GLIDE_VOICE_INJECT_DIR"], !dir.isEmpty {
            return Injector(url: nil, delay: 0, dir: URL(fileURLWithPath: dir))
        }
        guard let spec = env["GLIDE_VOICE_INJECT"], !spec.isEmpty else { return nil }
        let parts = spec.split(separator: "@", maxSplits: 1).map(String.init)
        return Injector(url: URL(fileURLWithPath: parts[0]), delay: parts.count > 1 ? Double(parts[1]) ?? 0 : 0, dir: nil)
    }()

    private let url: URL?
    private let delay: Double
    private let dir: URL?
    private var samples: [Float] = []
    private var rate: Double = 0
    private var elapsed = 0
    private var start = 0
    private var playing = false
    private var lastPoll = 0
    private var clip = ""
    private let lock = NSLock()
    private let solo = ProcessInfo.processInfo.environment["GLIDE_VOICE_INJECT_SOLO"] == "1"

    init(url: URL?, delay: Double, dir: URL?) { self.url = url; self.delay = delay; self.dir = dir }

    func mix(into buffer: AVAudioPCMBuffer) {
        lock.lock(); defer { lock.unlock() }
        guard let ch = buffer.floatChannelData else { return }
        let sr = buffer.format.sampleRate
        let n = Int(buffer.frameLength)
        if solo {
            let stride = buffer.format.isInterleaved ? Int(buffer.format.channelCount) : 1
            for i in 0..<n { ch[0][i * stride] = 0 }
        }
        if rate != sr {
            rate = sr
            if let url {
                samples = Injector.load(url, at: sr); start = Int(delay * sr); playing = true; clip = url.lastPathComponent
            }
        }
        if !playing, let dir, elapsed - lastPoll >= Int(0.05 * sr) {
            lastPoll = elapsed
            if let next = Injector.next(in: dir) {
                samples = Injector.load(next, at: sr); start = elapsed; playing = true; clip = next.lastPathComponent
                // Out of the queue whatever happens: a clip left in place would play again and again.
                if (try? FileManager.default.moveItem(at: next, to: next.appendingPathExtension("played"))) == nil {
                    try? FileManager.default.removeItem(at: next)
                }
            }
        }
        defer { elapsed += n }
        guard playing else { return }
        let stride = buffer.format.isInterleaved ? Int(buffer.format.channelCount) : 1
        for i in 0..<n {
            let t = elapsed + i - start
            if t >= 0, t < samples.count { ch[0][i * stride] += samples[t] }
        }
        // Tell the tests exactly when the "person" starts and stops talking.
        if elapsed <= start, elapsed + n > start { emit(["type": "injecting", "clip": clip]) }
        let end = start + samples.count
        if elapsed <= end, elapsed + n > end {
            emit(["type": "injected", "clip": clip])
            playing = false
        }
    }

    /// The first recording waiting in `dir`.
    private static func next(in dir: URL) -> URL? {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []
        return names.filter { $0.hasSuffix(".aiff") }.sorted().first.map { dir.appendingPathComponent($0) }
    }

    /// The whole file as mono float samples at `rate`.
    private static func load(_ url: URL, at rate: Double) -> [Float] {
        guard let file = try? AVAudioFile(forReading: url),
              let inBuf = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)),
              (try? file.read(into: inBuf)) != nil,
              let mono = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false),
              let conv = AVAudioConverter(from: file.processingFormat, to: mono)
        else { fail("Couldn't load \(url.path) to inject"); return [] }
        let cap = AVAudioFrameCount(Double(file.length) * rate / file.processingFormat.sampleRate) + 1024
        guard let out = AVAudioPCMBuffer(pcmFormat: mono, frameCapacity: cap) else { return [] }
        var fed = false
        conv.convert(to: out, error: nil) { _, status in
            if fed { status.pointee = .endOfStream; return nil }
            fed = true; status.pointee = .haveData; return inBuf
        }
        return Array(UnsafeBufferPointer(start: out.floatChannelData![0], count: Int(out.frameLength)))
    }
}

/// Tests: `GLIDE_VOICE_VIRTUAL_MIC=1` listens to no device. The "mic" is a quiet room at
/// real-time pace, plus the recordings `GLIDE_VOICE_INJECT(_DIR)` adds, through the same path as
/// the real one. Nothing is recorded and no permission is needed, so a test can run while someone
/// is using the computer.
final class VirtualMic: @unchecked Sendable {
    static let on = ProcessInfo.processInfo.environment["GLIDE_VOICE_VIRTUAL_MIC"] == "1"
    private let lock = NSLock()
    private var generation = 0

    func start(feeding sink: Sink, format target: AVAudioFormat) {
        lock.lock(); generation += 1; let mine = generation; lock.unlock()
        let feeder = Feeder(target: target)
        guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000, channels: 1, interleaved: false) else { return }
        let mic = Thread {
            let t0 = Date()
            var sent = 0
            while self.current(mine) {
                // Whatever real time owes, in 512-frame buffers as the mic tap delivers them.
                if Int(Date().timeIntervalSince(t0) * 48_000) - sent < 512 {
                    Thread.sleep(forTimeInterval: 0.003)
                    continue
                }
                guard let buf = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 512), let ch = buf.floatChannelData else { return }
                buf.frameLength = 512
                for i in 0..<512 { ch[0][i] = Float.random(in: -0.0004...0.0004) }
                feeder.feed(buf, into: sink)
                sent += 512
            }
        }
        // As the real mic's audio thread: on a busy Mac it must not fall behind real time.
        mic.qualityOfService = .userInteractive
        mic.start()
    }

    func stop() { lock.lock(); generation += 1; lock.unlock() }

    private func current(_ g: Int) -> Bool { lock.lock(); defer { lock.unlock() }; return g == generation }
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

    /// Names to expect, from the next utterance on. The one ready with the old names is replaced
    /// once another is built: a turn that ends meanwhile still has one waiting.
    func setContext(_ words: [String]) {
        guard words != context else { return }
        context = words
        guard renewal == nil else { return }
        renewal = Task {
            // One at a time, until the one waiting has the newest names.
            var built: [String]?
            while built != context {
                let want = context
                guard let u = try? await Utterance(locale: locale, context: want) else {
                    // Tried again with the next one (`prewarm`).
                    break
                }
                built = want
                let old = want == context ? warm : u
                if want == context { (warm, named) = (u, true) }
                if let old { Task.detached { await old.cancel() } }
            }
            renewal = nil
        }
    }

    private var renewal: Task<Void, Never>?
    /// An utterance with names has been built.
    private var named = false

    /// Build the next utterance ahead of time.
    func prewarm() async {
        guard warm == nil, let u = try? await Utterance(locale: locale, context: context) else { return }
        // One with newer names came in meanwhile.
        if warm == nil { warm = u } else { await u.cancel() }
    }

    private let sink = Sink()
    private var micOpen = false
    private let virtualMic = VirtualMic()

    func start() async {
        if let u = live {
            // Already listening (Glide lost track, e.g. after an error): say so again.
            emit(["type": "listening", "u": u.id])
            return
        }
        guard await micAllowed() else { return }
        TurnAudio.shared.newTurn()
        do {
            try openMic()
            // The first thing said has the names too; the audio is kept meanwhile (`Sink`).
            if !named { await renewal?.value }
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
        TurnAudio.shared.newTurn()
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
        // Taken before anything waits: one swapped in meanwhile is the next one's.
        let ready = warm
        warm = nil
        let u: Utterance
        if let ready { u = ready } else { u = try await Utterance(locale: locale, context: context) }
        try await u.begin()
        live = u
        emit(["type": "listening", "u": u.id])
        sink.attach(u)
        await prewarm()
    }

    /// The input device changed (AirPods connected, a mic plugged in): AVAudioEngine stops and
    /// drops its tap. Reopen on the new device and carry on with the same utterance.
    func inputChanged() {
        // The engine posts this for any change (voice processing coming on, headphones for the
        // output); it only needs reopening when the change stopped it.
        guard micOpen, !VirtualMic.on, !audio.isRunning else { return }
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
        if VirtualMic.on {
            virtualMic.start(feeding: sink, format: format)
            micOpen = true
            return
        }
        let feeder = Feeder(target: format)
        let sink = self.sink
        let node = audio.inputNode
        cancelEcho(on: node)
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

    /// Echo cancellation: Apple's voice processing takes what the Mac is playing (a video, music,
    /// a call) out of the mic signal, so Glide hears the person, not the speakers. Other apps'
    /// audio dips only while the person is actually talking, and as little as macOS allows.
    /// `GLIDE_VOICE_AEC=0` turns it off (for comparison); if the device can't do it, Glide
    /// listens to the plain mic as before.
    private func cancelEcho(on node: AVAudioInputNode) {
        guard ProcessInfo.processInfo.environment["GLIDE_VOICE_AEC"] != "0", !node.isVoiceProcessingEnabled else { return }
        do {
            try node.setVoiceProcessingEnabled(true)
            node.voiceProcessingOtherAudioDuckingConfiguration =
                AVAudioVoiceProcessingOtherAudioDuckingConfiguration(enableAdvancedDucking: true, duckingLevel: .min)
        } catch {
            emit(["type": "status", "message": "Echo cancellation is unavailable: \(error.localizedDescription)"])
        }
    }

    private func closeMic() {
        sink.reset()
        TurnAudio.shared.micClosed()
        guard micOpen else { return }
        micOpen = false
        if VirtualMic.on { virtualMic.stop(); return }
        audio.inputNode.removeTap(onBus: 0)
        audio.stop()
    }

    private func micAllowed() async -> Bool {
        if VirtualMic.on { return true }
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
    // The virtual mic needs no permission: the launcher's own (maybe denied) one doesn't apply.
    if VirtualMic.on { return "granted" }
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
    func supported(_ l: Locale) async -> Locale? {
        Utterance.dictation ? await DictationTranscriber.supportedLocale(equivalentTo: l) : await SpeechTranscriber.supportedLocale(equivalentTo: l)
    }
    var found = await supported(wanted)
    if found == nil { found = await supported(Locale(identifier: "en_US")) }
    guard let locale = found else {
        throw NSError(domain: "glide-voice", code: 1, userInfo: [NSLocalizedDescriptionKey: "Speech recognition isn't available on this Mac."])
    }
    let probe = Utterance.makeTranscriber(locale: locale)
    let installed = await (Utterance.dictation ? DictationTranscriber.installedLocales : SpeechTranscriber.installedLocales).map { $0.identifier(.bcp47) }
    if !installed.contains(locale.identifier(.bcp47)), let request = try await AssetInventory.assetInstallationRequest(supporting: [probe]) {
        emit(["type": "status", "message": "Downloading the speech model for \(locale.identifier)…"])
        try await request.downloadAndInstall()
    }
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [probe]) else {
        throw NSError(domain: "glide-voice", code: 2, userInfo: [NSLocalizedDescriptionKey: "No audio format for speech recognition."])
    }
    return (locale, format)
}

// MARK: - Hearing names

/// Say `sentence` with `voice` into a file and transcribe it: the recognizer's readings of
/// each segment, its choice first.
func hear(_ sentence: String, voice: String, locale: Locale, dir: URL) async throws -> [[String]] {
    let file = dir.appendingPathComponent("said-\(UUID().uuidString).aiff")
    defer { try? FileManager.default.removeItem(at: file) }
    let say = Process()
    say.executableURL = URL(fileURLWithPath: "/usr/bin/say")
    say.arguments = ["-v", voice, "-o", file.path, sentence]
    try say.run()
    say.waitUntilExit()
    guard say.terminationStatus == 0 else { return [] }
    let transcriber = SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [.alternativeTranscriptions], attributeOptions: [])
    let analyzer = SpeechAnalyzer(modules: [transcriber])
    let audio = try AVAudioFile(forReading: file)
    async let segments: [[String]] = {
        var out: [[String]] = []
        for try await r in transcriber.results {
            var seg = [String(r.text.characters)]
            for a in r.alternatives {
                let text = String(a.characters)
                if !seg.contains(text) { seg.append(text) }
            }
            out.append(seg)
        }
        return out
    }()
    if let last = try await analyzer.analyzeSequence(from: audio) {
        try await analyzer.finalizeAndFinish(through: last)
    } else {
        await analyzer.cancelAndFinishNow()
    }
    return try await segments
}

func hearNames(locale: Locale) async {
    // The voices that say the names are English, and so is the word list Glide tells names
    // from words by: in another language what comes back would be ordinary words read as names.
    guard locale.language.languageCode?.identifier == "en" else { return }
    let dir = FileManager.default.temporaryDirectory
    while let line = readLine() {
        let parts = line.split(separator: "\t", maxSplits: 1).map(String.init)
        guard parts.count == 2 else { continue }
        do {
            let segs = try await hear(parts[1], voice: parts[0], locale: locale, dir: dir)
            emit(["type": "heard", "voice": parts[0], "said": parts[1], "segs": segs])
        } catch {
            emit(["type": "heard", "voice": parts[0], "said": parts[1], "segs": [[String]](), "error": error.localizedDescription])
        }
    }
}

// MARK: - Main

let args = CommandLine.arguments
if args.contains("--turn-replay") {
    turnReplay()
    exit(0)
}
Task {
    do {
        let (locale, format) = try await prepare()
        if args.contains("--hear-names") {
            await hearNames(locale: locale)
            exit(0)
        }
        let voice = Voice(locale: locale, format: format)
        if let i = args.firstIndex(of: "--file"), i + 1 < args.count {
            emit(["type": "ready", "locale": locale.identifier])
            OpusTap.shared.turn(on: args.contains("--audio"))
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
            case "turn": Task.detached { emit(TurnAudio.shared.judge()) }
            case "audio": OpusTap.shared.turn(on: parts.count > 1 && parts[1] == "on")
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
