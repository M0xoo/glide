// Vocabulary benchmark: transcribe recorded screen commands with Apple's on-device recognizers,
// set up one way or another, and print what each heard (with its alternatives) as JSON lines.
//
//   bench <config> <corpus.json> <clips dir> [--noise <snr dB>] [--lm <dir>]
//
// config: speech | speech-ctx | dict | dict-ctx | dict-lm | dict-lm-ctx
//   speech  SpeechTranscriber (Glide's default), dict  DictationTranscriber (shortForm)
//   -ctx    AnalysisContext.contextualStrings: Glide's vocabulary plus the labels on the clip's screen
//   -lm     a custom language model of screen commands (templates over app names, keys, verbs)
// Each clip is <clips dir>/<id>-<voice>.aiff. No microphone involved.

import AVFoundation
import Foundation
import Speech

struct Item: Decodable { let id: String; let say: String; let terms: [String]; let screen: [String] }

func emit(_ obj: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys])
    FileHandle.standardOutput.write(data + Data([0x0A]))
}

let args = CommandLine.arguments
// `bench build-lm`: build the custom language model (only works sandboxed: run from LMBuild.app).
let buildOnly = args.count >= 2 && args[1] == "build-lm"
guard buildOnly || args.count >= 4 else { fatalError("usage: bench <config> <corpus.json> <clips dir> [--noise snr] [--lm dir]") }
let config = buildOnly ? "dict-lm" : args[1]
let items = buildOnly ? [] : try JSONDecoder().decode([Item].self, from: Data(contentsOf: URL(fileURLWithPath: args[2])))
let clips = URL(fileURLWithPath: buildOnly ? "/" : args[3])
let noiseSNR: Double? = args.firstIndex(of: "--noise").map { Double(args[$0 + 1])! }
let lmDir = args.firstIndex(of: "--lm").map { URL(fileURLWithPath: args[$0 + 1]) } ?? URL(fileURLWithPath: NSHomeDirectory() + "/Library/Caches/glide-vocab-lm")
let useDictation = config.hasPrefix("dict")
let useContext = config.hasSuffix("-ctx")
let useLM = config.contains("-lm")
let locale = Locale(identifier: "en_US")

/// What Glide always knows: installed apps, keys, command words.
func appNames() -> [String] {
    var names: [String] = []
    for dir in ["/Applications", "/System/Applications", "/System/Applications/Utilities"] {
        let list = (try? FileManager.default.contentsOfDirectory(atPath: dir)) ?? []
        names += list.filter { $0.hasSuffix(".app") }.map { String($0.dropLast(4)) }
    }
    return Array(Set(names)).sorted()
}
let apps = appNames()
let keys = ["escape", "enter", "return", "tab", "space", "delete", "page up", "page down", "home", "end", "up arrow", "down arrow", "left arrow", "right arrow", "command", "shift", "option", "control"]
let commands = ["click", "double click", "right click", "press", "open", "close", "quit", "switch to", "scroll down", "scroll up", "go back", "select all", "undo", "redo", "copy", "paste", "zoom in", "zoom out", "keep going", "finish it", "stop", "continue", "up", "down", "left", "right"]

// MARK: custom language model

func lmConfiguration() -> SFSpeechLanguageModel.Configuration {
    SFSpeechLanguageModel.Configuration(languageModel: lmDir.appendingPathComponent("glide.lm"), vocabulary: lmDir.appendingPathComponent("glide.vocab"))
}

func prepareLM() async throws -> SFSpeechLanguageModel.Configuration {
    try FileManager.default.createDirectory(at: lmDir, withIntermediateDirectories: true)
    let data = lmDir.appendingPathComponent("glide.bin")
    let model = lmDir.appendingPathComponent("glide.lm")
    let vocab = lmDir.appendingPathComponent("glide.vocab")
    let started = Date()
    let lm = SFCustomLanguageModelData(locale: locale, identifier: "dev.glide.commands", version: "1") {
        SFCustomLanguageModelData.PhraseCountsFromTemplates(classes: [
            "app": apps,
            "key": keys,
            "dir": ["up", "down", "left", "right"],
            "n": ["two", "three", "four", "five"],
        ]) {
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("open <app>", count: 4000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("switch to <app>", count: 2000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("quit <app>", count: 1000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("press <key>", count: 3000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("press command <key>", count: 1000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("<dir>", count: 3000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("<dir> arrow", count: 2000)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("<dir> <n> times", count: 500)
            SFCustomLanguageModelData.TemplatePhraseCountGenerator.Template("scroll <dir>", count: 2000)
        }
        for c in commands { SFCustomLanguageModelData.PhraseCount(phrase: c, count: 500) }
        SFCustomLanguageModelData.PhraseCount(phrase: "go to github dot com", count: 100)
        SFCustomLanguageModelData.PhraseCount(phrase: "close this tab", count: 200)
        SFCustomLanguageModelData.PhraseCount(phrase: "refresh the page", count: 200)
    }
    try await lm.export(to: data)
    let cfg = SFSpeechLanguageModel.Configuration(languageModel: model, vocabulary: vocab)
    try await SFSpeechLanguageModel.prepareCustomLanguageModel(for: data, configuration: cfg)
    FileHandle.standardError.write("LM prepared in \(Int(Date().timeIntervalSince(started) * 1000)) ms\n".data(using: .utf8)!)
    return cfg
}

// MARK: transcription

func transcriber(lm: SFSpeechLanguageModel.Configuration?) -> any SpeechModule {
    if useDictation {
        var hints: Set<DictationTranscriber.ContentHint> = [.shortForm]
        if let lm { hints.insert(.customizedLanguage(modelConfiguration: lm)) }
        return DictationTranscriber(locale: locale, contentHints: hints, transcriptionOptions: [.punctuation],
                                    reportingOptions: [.alternativeTranscriptions], attributeOptions: [])
    }
    return SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [.alternativeTranscriptions], attributeOptions: [])
}

func samples(_ url: URL, format: AVAudioFormat) throws -> AVAudioPCMBuffer {
    let file = try AVAudioFile(forReading: url)
    let inBuf = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length))!
    try file.read(into: inBuf)
    let conv = AVAudioConverter(from: file.processingFormat, to: format)!
    let cap = AVAudioFrameCount(Double(file.length) * format.sampleRate / file.processingFormat.sampleRate) + 4096
    // Silence around the words, as at a real mic: a moment before (the recognizer misses a word
    // that starts at its first sample) and a second and a half after, as before Glide ends the
    // turn (with less, a short word like "up" ends before the recognizer settles on anything).
    let lead = Int(format.sampleRate * 0.4), pad = Int(format.sampleRate * 1.5)
    let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: cap + AVAudioFrameCount(lead + pad))!
    var fed = false
    conv.convert(to: out, error: nil) { _, status in
        if fed { status.pointee = .endOfStream; return nil }
        fed = true; status.pointee = .haveData; return inBuf
    }
    let n = Int(out.frameLength)
    if let ch = out.int16ChannelData {
        let p = ch[0]
        (p + lead).update(from: p, count: n)
        for i in 0..<lead { p[i] = 0 }
        for i in 0..<pad { p[lead + n + i] = 0 }
        out.frameLength = AVAudioFrameCount(lead + n + pad)
        if let snr = noiseSNR { addNoise(p, Int(out.frameLength), snr) }
    } else if let ch = out.floatChannelData {
        let p = ch[0]
        (p + lead).update(from: p, count: n)
        for i in 0..<lead { p[i] = 0 }
        for i in 0..<pad { p[lead + n + i] = 0 }
        out.frameLength = AVAudioFrameCount(lead + n + pad)
    }
    return out
}

/// White noise at `snr` dB below the speech's power (a fan, a busy room, a laptop mic).
func addNoise(_ p: UnsafeMutablePointer<Int16>, _ n: Int, _ snr: Double) {
    var power = 0.0, count = 0
    for i in 0..<n where abs(Int(p[i])) > 300 { power += Double(p[i]) * Double(p[i]); count += 1 }
    let rms = sqrt(power / Double(max(count, 1)))
    let noise = rms / pow(10, snr / 20)
    var rng = SystemRandomNumberGenerator()
    for i in 0..<n {
        let u = Double.random(in: -1...1, using: &rng) + Double.random(in: -1...1, using: &rng) + Double.random(in: -1...1, using: &rng)
        p[i] = Int16(clamping: Int((Double(p[i]) + u * noise).rounded()))
    }
}

/// The words, and each final segment's alternatives (best first).
func transcribe(_ url: URL, context: [String], lm: SFSpeechLanguageModel.Configuration?) async throws -> (String, [[String]], Int) {
    let module = transcriber(lm: lm)
    let analyzer = SpeechAnalyzer(modules: [module])
    if useContext {
        let ctx = AnalysisContext()
        ctx.contextualStrings[.general] = context
        try await analyzer.setContext(ctx)
    }
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) else { fatalError("no format") }
    let buffer = try samples(url, format: format)
    let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
    let started = Date()
    let collect = Task { () -> (String, [[String]]) in
        var text = "", segs: [[String]] = []
        if let t = module as? DictationTranscriber {
            for try await r in t.results where r.isFinal {
                text += String(r.text.characters)
                segs.append(r.alternatives.isEmpty ? [String(r.text.characters)] : r.alternatives.map { String($0.characters) })
            }
        } else if let t = module as? SpeechTranscriber {
            for try await r in t.results where r.isFinal {
                text += String(r.text.characters)
                segs.append(r.alternatives.isEmpty ? [String(r.text.characters)] : r.alternatives.map { String($0.characters) })
            }
        }
        return (text, segs)
    }
    try await analyzer.start(inputSequence: stream)
    input.yield(AnalyzerInput(buffer: buffer))
    input.finish()
    try await analyzer.finalizeAndFinishThroughEndOfInput()
    let (text, alts) = try await collect.value
    return (text.trimmingCharacters(in: .whitespaces), alts, Int(Date().timeIntervalSince(started) * 1000))
}

// MARK: main

let semaphore = DispatchSemaphore(value: 0)
Task {
    do {
        if buildOnly {
            _ = try await prepareLM()
            try "ok \(apps.count) apps".write(to: lmDir.appendingPathComponent("built.txt"), atomically: true, encoding: .utf8)
            semaphore.signal()
            return
        }
        let lm = useLM ? lmConfiguration() : nil
        let probe = transcriber(lm: lm)
        if let req = try await AssetInventory.assetInstallationRequest(supporting: [probe]) { try await req.downloadAndInstall() }
        let files = try FileManager.default.contentsOfDirectory(atPath: clips.path).filter { $0.hasSuffix(".aiff") }.sorted()
        for item in items {
            let context = apps + keys + commands + item.screen
            for f in files where f.hasPrefix(item.id + "-") {
                let voice = String(f.dropFirst(item.id.count + 1).dropLast(5))
                let (text, alts, ms) = try await transcribe(clips.appendingPathComponent(f), context: context, lm: lm)
                emit(["config": config, "id": item.id, "voice": voice, "said": item.say, "text": text, "segments": alts, "ms": ms, "noise": noiseSNR as Any])
            }
        }
    } catch {
        try? "failed: \(error)".write(to: lmDir.appendingPathComponent("built.txt"), atomically: true, encoding: .utf8)
        FileHandle.standardError.write("bench failed: \(error)\n".data(using: .utf8)!)
        exit(1)
    }
    semaphore.signal()
}
semaphore.wait()
