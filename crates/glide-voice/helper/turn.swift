// The user's turn as audio: whether it sounds finished (Smart Turn), and, for measuring that on
// real speech, a recording of what the mic heard.
//
// Smart Turn v3.2 (pipecat-ai, BSD-2) listens to the last 8 s of a turn, 16 kHz mono, and gives
// the chance the speaker is done: falling pitch, a drawn-out last syllable. It runs in ~3 ms on
// the Neural Engine. Glide only uses it to shorten a wait the words already say may end (see
// docs/full-duplex.md).
//
//   stdin `turn`  → {"type":"turn","p":0.93,"ms":3,"audio_ms":2400}  this turn, so far
//   GLIDE_VOICE_RECORD=<dir>   writes the mic, as the recognizer gets it, to
//                              <dir>/mic-<ms since 1970 at its first sample>.caf (16 kHz mono,
//                              readable even if Glide is killed), one file each time the mic
//                              opens. Off unless set; never leaves the Mac.
//   GLIDE_TURN_MODEL=<path>    the compiled model (default: smart_turn.mlmodelc next to this
//                              helper, or in the app's Resources)
//
// `glide-voice --turn-replay` reads `file.caf<TAB>from_s<TAB>to_s` lines on stdin and prints the
// chance for the audio between (at most the last 8 s of it), one line each: Glide's tools use it
// to replay the model on recorded speech.

import AVFoundation
import CoreML
import Foundation

final class TurnAudio: @unchecked Sendable {
    static let shared = TurnAudio()
    static let rate: Double = 16_000
    static let window = 128_000  // 8 s

    private let lock = NSLock()
    private let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: TurnAudio.rate, channels: 1, interleaved: false)!
    private var converter: AVAudioConverter?
    /// This turn's audio so far, the last 8 s of it.
    private var samples: [Float] = []
    private var turnFrames = 0
    private var recorder: AVAudioFile?
    private let recordDir = ProcessInfo.processInfo.environment["GLIDE_VOICE_RECORD"].map { URL(fileURLWithPath: $0) }
    private lazy var model: MLModel? = TurnAudio.loadModel()

    /// Audio as the recognizer gets it.
    func take(_ buffer: AVAudioPCMBuffer) {
        guard let mono = convert(buffer), let ch = mono.floatChannelData?[0] else { return }
        let n = Int(mono.frameLength)
        lock.lock(); defer { lock.unlock() }
        samples.append(contentsOf: UnsafeBufferPointer(start: ch, count: n))
        if samples.count > TurnAudio.window * 2 { samples.removeFirst(samples.count - TurnAudio.window) }
        turnFrames += n
        if let dir = recordDir {
            if recorder == nil {
                let ms = Int(Date().timeIntervalSince1970 * 1000) - n * 1000 / Int(TurnAudio.rate)
                let settings: [String: Any] = [AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: TurnAudio.rate, AVNumberOfChannelsKey: 1,
                                               AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false]
                try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                recorder = try? AVAudioFile(forWriting: dir.appendingPathComponent("mic-\(ms).caf"), settings: settings,
                                            commonFormat: .pcmFormatFloat32, interleaved: false)
            }
            try? recorder?.write(from: mono)
        }
    }

    /// A new turn starts (Glide took the last one).
    func newTurn() {
        lock.lock(); defer { lock.unlock() }
        samples.removeAll(keepingCapacity: true)
        turnFrames = 0
    }

    /// The mic closed: the next audio starts a new recording.
    func micClosed() {
        lock.lock(); defer { lock.unlock() }
        recorder = nil
        converter = nil
        samples.removeAll(keepingCapacity: true)
        turnFrames = 0
    }

    /// Does this turn sound finished?
    func judge() -> [String: Any] {
        lock.lock()
        let window = Array(samples.suffix(TurnAudio.window))
        let audioMs = turnFrames * 1000 / Int(TurnAudio.rate)
        lock.unlock()
        let t0 = Date()
        guard let p = TurnAudio.predict(window, model: model) else { return ["type": "turn", "error": "no model"] }
        return ["type": "turn", "p": Double(p), "ms": Int(Date().timeIntervalSince(t0) * 1000), "audio_ms": audioMs]
    }

    private func convert(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        if buffer.format == format { return buffer }
        if converter == nil || converter?.inputFormat != buffer.format {
            converter = AVAudioConverter(from: buffer.format, to: format)
            converter?.primeMethod = .none
        }
        guard let converter else { return nil }
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * TurnAudio.rate / buffer.format.sampleRate).rounded(.up)) + 16
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return nil }
        var fed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if fed { status.pointee = .noDataNow; return nil }
            fed = true
            status.pointee = .haveData
            return buffer
        }
        return error == nil && out.frameLength > 0 ? out : nil
    }

    static func loadModel() -> MLModel? {
        let env = ProcessInfo.processInfo.environment["GLIDE_TURN_MODEL"]
        let exe = URL(fileURLWithPath: CommandLine.arguments[0]).resolvingSymlinksInPath().deletingLastPathComponent()
        let candidates = [env.map { URL(fileURLWithPath: $0) },
                          exe.appendingPathComponent("smart_turn.mlmodelc"),
                          exe.deletingLastPathComponent().appendingPathComponent("Resources/smart_turn.mlmodelc")].compactMap { $0 }
        guard let url = candidates.first(where: { FileManager.default.fileExists(atPath: $0.path) }) else { return nil }
        let config = MLModelConfiguration()
        config.computeUnits = .cpuAndNeuralEngine
        return try? MLModel(contentsOf: url, configuration: config)
    }

    /// The chance `audio` (16 kHz mono, most recent last) ends a turn: zeros in front to 8 s.
    static func predict(_ audio: [Float], model: MLModel?) -> Float? {
        guard let model, let input = try? MLMultiArray(shape: [1, NSNumber(value: window)], dataType: .float32) else { return nil }
        let p = input.dataPointer.bindMemory(to: Float.self, capacity: window)
        let take = min(audio.count, window)
        p.update(repeating: 0, count: window - take)
        audio.suffix(take).withUnsafeBufferPointer { (p + window - take).update(from: $0.baseAddress!, count: take) }
        guard let out = try? model.prediction(from: MLDictionaryFeatureProvider(dictionary: ["audio": input])),
              let prob = out.featureValue(for: "probability")?.multiArrayValue else { return nil }
        return prob[0].floatValue
    }
}

/// `--turn-replay`: the model on stretches of recorded files.
func turnReplay() {
    let model = TurnAudio.loadModel()
    if model == nil { fail("no Smart Turn model (set GLIDE_TURN_MODEL)"); exit(1) }
    var files: [String: [Float]] = [:]
    while let line = readLine() {
        let f = line.split(separator: "\t").map(String.init)
        guard f.count == 3, let from = Double(f[1]), let to = Double(f[2]) else { continue }
        if files[f[0]] == nil { files[f[0]] = readMono16k(f[0]) }
        let all = files[f[0]] ?? []
        let a = max(0, min(all.count, Int(from * TurnAudio.rate))), b = max(a, min(all.count, Int(to * TurnAudio.rate)))
        let p = TurnAudio.predict(Array(all[a..<b]), model: model) ?? -1
        print(String(format: "%.4f", p))
        fflush(stdout)
    }
}

private func readMono16k(_ path: String) -> [Float] {
    guard let file = try? AVAudioFile(forReading: URL(fileURLWithPath: path)),
          let fmt = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: TurnAudio.rate, channels: 1, interleaved: false),
          let conv = AVAudioConverter(from: file.processingFormat, to: fmt),
          let inBuf = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)),
          (try? file.read(into: inBuf)) != nil,
          let out = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: AVAudioFrameCount(Double(file.length) * TurnAudio.rate / file.processingFormat.sampleRate) + 1024)
    else { return [] }
    var done = false
    conv.convert(to: out, error: nil) { _, s in
        if done { s.pointee = .endOfStream; return nil }
        done = true
        s.pointee = .haveData
        return inBuf
    }
    return Array(UnsafeBufferPointer(start: out.floatChannelData![0], count: Int(out.frameLength)))
}
