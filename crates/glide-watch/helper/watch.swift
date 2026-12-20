// glide-watch: watches one window (or a video file) for Glide without sending every frame.
//
// Frames come from ScreenCaptureKit at a few a second. Each is shrunk to a 9x8 and a 17x16
// grey thumbnail and hashed (difference hash: one bit per pair of neighbouring pixels, so it
// survives scaling, compression and small shifts). A frame is kept as a "shot" (saved as a
// JPEG and read with Vision OCR) when it differs enough from the last shot to be a new scene,
// or when anything in it changed and the last read is older than --read-every. Glide decides
// which shots are keyframes and checks the agent's condition on every read.
// The window's sound goes through SpeechTranscriber, with each phrase's time.
//
//   glide-watch --window <id> | --app <name> [--title <part>] | --file <video>
//               --out <dir> [--fps 2] [--read-every 1000] [--scene-bits 12] [--width 1280]
//               [--ocr accurate|fast] [--no-audio] [--realtime] [--list]
//   stdin: `stop` ends it.
//   stdout, one JSON object a line ("t": ms since the watch started, in the video's time for a
//   file; "wall": ms since 1970):
//     {"type":"ready","app":…,"title":…,"window":id,"x":…,"y":…,"w":…,"h":…,"audio":true}
//                                                the window's frame in screen points
//     {"type":"frame","t":…,"d":bits,"px":n}     every frame looked at; d: scene distance from the last
//                                                frame, px: pixels changed since the last shot
//     {"type":"shot","t":…,"hash":"…","path":"…","lines":["…"],"boxes":[[x,y,w,h]],"ocr_ms":…,"why":"scene|changed|first"}
//     {"type":"speech","start":s,"end":s,"text":"…"}
//     {"type":"status","message":"…"}
//     {"type":"error","message":"…","permission":true?}
//     {"type":"ended","reason":"stopped|closed|end of file"}

import AVFoundation
import CoreImage
import Foundation
import ScreenCaptureKit
import Speech
import Vision

// MARK: - Output

let outLock = NSLock()

func emit(_ fields: [String: Any]) {
    var fields = fields
    fields["wall"] = Int(Date().timeIntervalSince1970 * 1000)
    guard let data = try? JSONSerialization.data(withJSONObject: fields) else { return }
    outLock.lock()
    FileHandle.standardOutput.write(data + Data([0x0A]))
    outLock.unlock()
}

func fail(_ message: String, permission: Bool = false) -> Never {
    var f: [String: Any] = ["type": "error", "message": message]
    if permission { f["permission"] = true }
    emit(f)
    exit(1)
}

// MARK: - Options

struct Options {
    var window: UInt32?
    var app: String?
    var title: String?
    var file: String?
    var out = FileManager.default.temporaryDirectory.path
    var fps = 2.0
    var readEveryMs = 1000.0
    var sceneBits = 12
    var width = 1280.0
    var accurate = true
    var audio = true
    var realtime = false
    var list = false

    init(_ args: [String]) {
        var i = 1
        func value() -> String {
            i += 1
            guard i < args.count else { fail("\(args[i - 1]) needs a value") }
            return args[i]
        }
        while i < args.count {
            switch args[i] {
            case "--window": window = UInt32(value())
            case "--app": app = value()
            case "--title": title = value()
            case "--file": file = value()
            case "--out": out = value()
            case "--fps": fps = Double(value()) ?? fps
            case "--read-every": readEveryMs = Double(value()) ?? readEveryMs
            case "--scene-bits": sceneBits = Int(value()) ?? sceneBits
            case "--width": width = Double(value()) ?? width
            case "--ocr": accurate = value() != "fast"
            case "--no-audio": audio = false
            case "--realtime": realtime = true
            case "--list": list = true
            default: fail("unknown option \(args[i])")
            }
            i += 1
        }
        fps = min(max(fps, 0.2), 10)
    }
}

// MARK: - Looking at a frame

/// Difference hash: `w`+1 x `h` grey pixels, a bit set where a pixel is brighter than its
/// right-hand neighbour. Bytes in order, as hex.
func dhash(_ image: CGImage, w: Int, h: Int) -> [UInt8] {
    let cw = w + 1
    var pixels = [UInt8](repeating: 0, count: cw * h)
    let space = CGColorSpaceCreateDeviceGray()
    pixels.withUnsafeMutableBytes { buf in
        guard let ctx = CGContext(data: buf.baseAddress, width: cw, height: h, bitsPerComponent: 8, bytesPerRow: cw,
                                  space: space, bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return }
        ctx.interpolationQuality = .medium
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: cw, height: h))
    }
    var bytes = [UInt8](repeating: 0, count: (w * h + 7) / 8)
    var bit = 0
    for y in 0..<h {
        for x in 0..<w {
            if pixels[y * cw + x] > pixels[y * cw + x + 1] { bytes[bit / 8] |= 1 << UInt8(bit % 8) }
            bit += 1
        }
    }
    return bytes
}

func hex(_ b: [UInt8]) -> String { b.map { String(format: "%02x", $0) }.joined() }

func distance(_ a: [UInt8], _ b: [UInt8]) -> Int {
    guard a.count == b.count else { return a.count * 8 }
    return zip(a, b).reduce(0) { $0 + ($1.0 ^ $1.1).nonzeroBitCount }
}

/// The text Vision reads in `image`, top to bottom, each line with where it is: [x, y, w, h]
/// as fractions of the image, from its top left.
func read(_ image: CGImage, accurate: Bool) -> [(String, [Double])] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = accurate ? .accurate : .fast
    request.usesLanguageCorrection = accurate
    let handler = VNImageRequestHandler(cgImage: image, options: [:])
    try? handler.perform([request])
    let found = (request.results ?? []).compactMap { o -> (CGRect, String)? in
        guard let s = o.topCandidates(1).first?.string, !s.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        return (o.boundingBox, s)
    }
    // Vision's y grows upwards. Rows a few % apart count as one line, read left to right.
    let sorted = found.sorted { abs($0.0.midY - $1.0.midY) > 0.012 ? $0.0.midY > $1.0.midY : $0.0.minX < $1.0.minX }
    let round = { (v: CGFloat) in (Double(v) * 10_000).rounded() / 10_000 }
    return sorted.map { ($0.1, [round($0.0.minX), round(1 - $0.0.maxY), round($0.0.width), round($0.0.height)]) }
}

/// A grey thumbnail `w` pixels wide, for telling small changes (a score, a status line) apart.
func thumbnail(_ image: CGImage, w: Int) -> [UInt8] {
    let h = max(1, w * image.height / max(image.width, 1))
    var pixels = [UInt8](repeating: 0, count: w * h)
    pixels.withUnsafeMutableBytes { buf in
        guard let ctx = CGContext(data: buf.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w,
                                  space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return }
        ctx.interpolationQuality = .medium
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
    }
    return pixels
}

/// How many pixels of two thumbnails differ by more than video noise does.
func changedPixels(_ a: [UInt8], _ b: [UInt8]) -> Int {
    guard a.count == b.count else { return a.count }
    return zip(a, b).reduce(0) { $0 + (abs(Int($1.0) - Int($1.1)) > 24 ? 1 : 0) }
}

/// Thumbnail width: a 30 pt digit in a 1440 pt window still spans a few pixels.
let FINE_WIDTH = 320
/// Pixels that must change for a frame to count as changed (compression shimmer stays below).
let FINE_PIXELS = 4

final class Looker: @unchecked Sendable {
    let opts: Options
    let ci = CIContext(options: [.cacheIntermediates: false])
    let queue = DispatchQueue(label: "glide-watch.frames")
    private let lock = NSLock()
    private var pending = 0
    private var lastFrame: [UInt8]?
    private var lastShot: (coarse: [UInt8], fine: [UInt8], t: Double)?
    private var shots = 0

    init(_ opts: Options) {
        self.opts = opts
        // Vision loads its text model on first use (tens of seconds the very first time on a
        // Mac): do it now, not on the first frame that matters.
        queue.async {
            if let blank = CGContext(data: nil, width: 64, height: 32, bitsPerComponent: 8, bytesPerRow: 64,
                                     space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)?.makeImage() {
                _ = read(blank, accurate: opts.accurate)
            }
        }
    }

    /// One frame at `t` ms. A frame that comes while the last is still being read is dropped,
    /// not queued: the next one is newer anyway.
    func take(_ image: CIImage, t: Double) {
        lock.lock()
        if pending > 0 { lock.unlock(); return }
        pending += 1
        lock.unlock()
        queue.async { [self] in
            defer { lock.lock(); pending -= 1; lock.unlock() }
            guard let cg = ci.createCGImage(image, from: image.extent) else { return }
            let coarse = dhash(cg, w: 8, h: 8)
            let fine = thumbnail(cg, w: FINE_WIDTH)
            let d = lastFrame.map { distance($0, coarse) } ?? 64
            lastFrame = coarse
            let why: String?
            var px = 0
            if let last = lastShot {
                px = changedPixels(last.fine, fine)
                let scene = distance(last.coarse, coarse) >= opts.sceneBits
                why = scene ? "scene" : (px >= FINE_PIXELS && t - last.t >= opts.readEveryMs ? "changed" : nil)
            } else {
                why = "first"
            }
            emit(["type": "frame", "t": Int(t), "d": d, "px": px])
            guard let why else { return }
            lastShot = (coarse, fine, t)
            shots += 1
            let path = URL(fileURLWithPath: opts.out).appendingPathComponent(String(format: "shot-%05d.jpg", shots))
            let started = Date()
            let found = read(cg, accurate: opts.accurate)
            let ocrMs = Int(Date().timeIntervalSince(started) * 1000)
            save(image, to: path)
            emit(["type": "shot", "t": Int(t), "hash": hex(coarse), "path": path.path, "lines": found.map { $0.0 },
                  "boxes": found.map { $0.1 }, "ocr_ms": ocrMs, "why": why])
        }
    }

    func drain() { queue.sync {} }

    private func save(_ image: CIImage, to url: URL) {
        let scale = min(1, opts.width / max(image.extent.width, 1))
        let small = image.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        try? ci.writeJPEGRepresentation(of: small, to: url, colorSpace: space,
                                        options: [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.7])
    }
}

// MARK: - Hearing it

final class Ears: @unchecked Sendable {
    private let transcriber: SpeechTranscriber
    private let analyzer: SpeechAnalyzer
    private let input: AsyncStream<AnalyzerInput>.Continuation
    private let stream: AsyncStream<AnalyzerInput>
    private let format: AVAudioFormat
    private var converter: AVAudioConverter?
    private let lock = NSLock()
    private var results: Task<Void, Never>?
    /// Where the audio fed so far ends, in seconds: a buffer that starts later follows a gap.
    private var fedUntil: Double?

    init?() async {
        let wanted = ProcessInfo.processInfo.environment["GLIDE_VOICE_LOCALE"].map { Locale(identifier: $0) } ?? Locale.current
        var found = await SpeechTranscriber.supportedLocale(equivalentTo: wanted)
        if found == nil { found = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en_US")) }
        guard let locale = found else { return nil }
        transcriber = SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [.audioTimeRange])
        let installed = await SpeechTranscriber.installedLocales.map { $0.identifier(.bcp47) }
        if !installed.contains(locale.identifier(.bcp47)),
           let request = try? await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            emit(["type": "status", "message": "Downloading the speech model for \(locale.identifier)…"])
            try? await request.downloadAndInstall()
        }
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) else { return nil }
        self.format = format
        analyzer = SpeechAnalyzer(modules: [transcriber])
        (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
    }

    func start() async throws {
        let transcriber = self.transcriber
        results = Task {
            do {
                for try await r in transcriber.results {
                    let text = String(r.text.characters).trimmingCharacters(in: .whitespaces)
                    guard !text.isEmpty else { continue }
                    emit(["type": "speech", "start": r.range.start.seconds, "end": r.range.end.seconds, "text": text])
                }
            } catch {
                emit(["type": "status", "message": "Transcription stopped: \(error.localizedDescription)"])
            }
        }
        try await analyzer.start(inputSequence: stream)
    }

    /// A buffer of the window's sound, starting `at` seconds into the watch.
    func take(_ sample: CMSampleBuffer, at seconds: Double) {
        guard let raw = Ears.pcm(sample) else { return }
        lock.lock()
        defer { lock.unlock() }
        if converter == nil || converter?.inputFormat != raw.format {
            converter = AVAudioConverter(from: raw.format, to: format)
            converter?.primeMethod = .none
        }
        guard let converter else { return }
        let capacity = AVAudioFrameCount((Double(raw.frameLength) * format.sampleRate / raw.format.sampleRate).rounded(.up)) + 16
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return }
        var fed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if fed { status.pointee = .noDataNow; return nil }
            fed = true
            status.pointee = .haveData
            return raw
        }
        guard error == nil, out.frameLength > 0 else { return }
        // Contiguous audio goes on the analyzer's own clock (resampling shifts buffers by a few
        // samples, and a start before the last end is refused); after a gap, its real start.
        let length = Double(out.frameLength) / format.sampleRate
        if let until = fedUntil, seconds < until + 0.25 {
            input.yield(AnalyzerInput(buffer: out))
            fedUntil = until + length
        } else {
            let at = max(seconds, fedUntil ?? 0)
            input.yield(AnalyzerInput(buffer: out, bufferStartTime: CMTime(seconds: at, preferredTimescale: 48_000)))
            fedUntil = at + length
        }
    }

    func finish() async {
        input.finish()
        try? await analyzer.finalizeAndFinishThroughEndOfInput()
        await results?.value
    }

    static func pcm(_ sample: CMSampleBuffer) -> AVAudioPCMBuffer? {
        guard let desc = sample.formatDescription else { return nil }
        let format = AVAudioFormat(cmAudioFormatDescription: desc)
        let frames = AVAudioFrameCount(sample.numSamples)
        guard frames > 0, let buf = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames) else { return nil }
        buf.frameLength = frames
        let status = CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(frames), into: buf.mutableAudioBufferList)
        return status == noErr ? buf : nil
    }
}

// MARK: - A window, live

final class Live: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    let looker: Looker
    let ears: Ears?
    /// The first sample's time, screen or sound: both outputs call in, each on its own queue.
    private var start: CMTime?
    private let startLock = NSLock()
    let ended: (String) -> Void
    private var lastFrameAt = -1.0
    private let interval: Double

    init(looker: Looker, ears: Ears?, fps: Double, ended: @escaping (String) -> Void) {
        self.looker = looker
        self.ears = ears
        self.interval = 1000 / fps
        self.ended = ended
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard sample.isValid else { return }
        let pts = sample.presentationTimeStamp
        startLock.lock()
        if start == nil { start = pts }
        let first = start ?? pts
        startLock.unlock()
        // A sample stamped before the first one (the other queue got in first) counts as 0.
        let ms = max(0, (pts - first).seconds * 1000)
        switch type {
        case .screen:
            // Only complete frames carry a picture (idle ones repeat the last).
            guard let info = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
                  let raw = info.first?[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
                  let pixels = sample.imageBuffer else { return }
            guard ms - lastFrameAt >= interval * 0.9 || lastFrameAt < 0 else { return }
            lastFrameAt = ms
            looker.take(CIImage(cvPixelBuffer: pixels), t: ms)
        case .audio:
            ears?.take(sample, at: ms / 1000)
        default:
            break
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        ended("the capture stopped: \(error.localizedDescription)")
    }
}

/// On screen, front to back: the first window of `app` whose title has `title`.
func findWindow(_ content: SCShareableContent, opts: Options) -> SCWindow? {
    let usable = content.windows.filter { $0.windowLayer == 0 && $0.frame.width > 80 && $0.frame.height > 80 }
    if let id = opts.window { return content.windows.first { $0.windowID == id } }
    let order = (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? [])
        .compactMap { $0[kCGWindowNumber as String] as? UInt32 }
    func rank(_ w: SCWindow) -> Int { order.firstIndex(of: w.windowID) ?? Int.max }
    let matches = usable.filter { w in
        let name = w.owningApplication?.applicationName ?? ""
        let bundle = w.owningApplication?.bundleIdentifier ?? ""
        let appOk = opts.app.map { name.localizedCaseInsensitiveContains($0) || bundle.localizedCaseInsensitiveContains($0) } ?? true
        let titleOk = opts.title.map { (w.title ?? "").localizedCaseInsensitiveContains($0) } ?? true
        let notMe = w.owningApplication?.processID != getppid() && w.owningApplication?.processID != getpid()
        return appOk && titleOk && notMe
    }
    // Front to back, but an app's own windows before its popups: Chrome's address-bar
    // suggestions, a tab's hover card or a menu are windows of their own (untitled, often a thin
    // strip) and the front one while they show; watching one sees a black bar, not the page.
    return matches.min { (kind($0), rank($0)) < (kind($1), rank($1)) }
}

/// 0: a titled window of a real size (what an app's window is); 1: untitled but sizable;
/// 2: small or strip-shaped (a popup, a bar).
func kind(_ w: SCWindow) -> Int {
    let big = w.frame.width >= 200 && w.frame.height >= 150 && w.frame.width / max(w.frame.height, 1) <= 6
    if !big { return 2 }
    return (w.title ?? "").isEmpty ? 1 : 0
}

func watchLive(_ opts: Options) async {
    let content: SCShareableContent
    do {
        content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: false)
    } catch {
        fail("Screen Recording isn't allowed for Glide (\(error.localizedDescription)).", permission: true)
    }
    if opts.list {
        for w in content.windows where w.windowLayer == 0 && w.frame.width > 80 {
            emit(["type": "window", "window": w.windowID, "app": w.owningApplication?.applicationName ?? "", "title": w.title ?? "",
                  "on_screen": w.isOnScreen, "w": Int(w.frame.width), "h": Int(w.frame.height), "kind": kind(w)])
        }
        exit(0)
    }
    guard let window = findWindow(content, opts: opts) else {
        let asked = [opts.app.map { "of “\($0)”" }, opts.title.map { "titled “\($0)”" }].compactMap { $0 }.joined(separator: " ")
        fail(asked.isEmpty ? "No such window is open." : "No window \(asked) is open.")
    }
    let looker = Looker(opts)
    let ears: Ears? = opts.audio ? await Ears() : nil
    try? await ears?.start()
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let config = SCStreamConfiguration()
    // The window's own pixels a point (2 on a Retina display, 1 on others), at most --width
    // pixels across: a buffer bigger than the window gets the window in its top left corner,
    // and every place read in it is off.
    let area = filter.contentRect.size
    let perPoint = Double(filter.pointPixelScale)
    let scale = min(perPoint, opts.width / max(Double(area.width), 1))
    config.width = max(2, Int(Double(area.width) * scale))
    config.height = max(2, Int(Double(area.height) * scale))
    config.scalesToFit = true
    config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, (opts.fps * 2).rounded())))
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.showsCursor = false
    config.queueDepth = 3
    config.capturesAudio = opts.audio && ears != nil
    config.excludesCurrentProcessAudio = true
    config.sampleRate = 48_000
    config.channelCount = 1
    let done = DispatchSemaphore(value: 0)
    var reason = "stopped"
    let live = Live(looker: looker, ears: ears, fps: opts.fps) { why in reason = why; done.signal() }
    let stream = SCStream(filter: filter, configuration: config, delegate: live)
    do {
        try stream.addStreamOutput(live, type: .screen, sampleHandlerQueue: DispatchQueue(label: "glide-watch.screen"))
        if config.capturesAudio {
            try stream.addStreamOutput(live, type: .audio, sampleHandlerQueue: DispatchQueue(label: "glide-watch.audio"))
        }
        try await stream.startCapture()
    } catch {
        fail("Couldn't watch the window: \(error.localizedDescription)", permission: (error as NSError).code == -3801)
    }
    emit(["type": "ready", "app": window.owningApplication?.applicationName ?? "", "title": window.title ?? "",
          "window": window.windowID, "x": Double(window.frame.minX), "y": Double(window.frame.minY),
          "w": Int(window.frame.width), "h": Int(window.frame.height), "audio": config.capturesAudio])
    Thread.detachNewThread {
        while let line = readLine() {
            if line.trimmingCharacters(in: .whitespaces) == "stop" { break }
        }
        done.signal()
    }
    await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
        DispatchQueue.global().async { done.wait(); c.resume() }
    }
    try? await stream.stopCapture()
    looker.drain()
    await ears?.finish()
    emit(["type": "ended", "reason": reason])
}

// MARK: - A video file, for tests and measurements

func watchFile(_ opts: Options, path: String) async {
    let asset = AVURLAsset(url: URL(fileURLWithPath: path))
    guard let video = try? await asset.loadTracks(withMediaType: .video).first else { fail("No video in \(path).") }
    let size = (try? await video.load(.naturalSize)) ?? .zero
    let looker = Looker(opts)
    let ears: Ears? = opts.audio ? await Ears() : nil
    try? await ears?.start()
    emit(["type": "ready", "app": "file", "title": (path as NSString).lastPathComponent, "window": 0,
          "w": Int(size.width), "h": Int(size.height), "audio": ears != nil])
    let began = Date()
    // Sound first, on its own reader: interleaving two outputs of one reader stalls it.
    let hearing = Task {
        guard let ears, let track = try? await asset.loadTracks(withMediaType: .audio).first,
              let reader = try? AVAssetReader(asset: asset) else { return }
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMIsFloatKey: true, AVLinearPCMBitDepthKey: 32,
            AVLinearPCMIsNonInterleaved: false, AVNumberOfChannelsKey: 1,
        ])
        reader.add(output)
        reader.startReading()
        while let s = output.copyNextSampleBuffer() {
            let at = s.presentationTimeStamp.seconds
            if opts.realtime {
                let ahead = at - Date().timeIntervalSince(began)
                if ahead > 0 { try? await Task.sleep(nanoseconds: UInt64(ahead * 1e9)) }
            }
            ears.take(s, at: at)
        }
    }
    guard let reader = try? AVAssetReader(asset: asset) else { fail("Can't read \(path).") }
    let output = AVAssetReaderTrackOutput(track: video, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA])
    output.alwaysCopiesSampleData = false
    reader.add(output)
    reader.startReading()
    let interval = 1000 / opts.fps
    var next = 0.0
    while let s = output.copyNextSampleBuffer() {
        let ms = s.presentationTimeStamp.seconds * 1000
        guard ms >= next, let pixels = s.imageBuffer else { continue }
        next = max(next + interval, ms - interval * 0.5)
        if opts.realtime {
            let ahead = ms / 1000 - Date().timeIntervalSince(began)
            if ahead > 0 { try? await Task.sleep(nanoseconds: UInt64(ahead * 1e9)) }
            looker.take(CIImage(cvPixelBuffer: pixels), t: ms)
        } else {
            // As fast as reading allows, but every frame looked at.
            looker.take(CIImage(cvPixelBuffer: pixels), t: ms)
            looker.drain()
        }
    }
    looker.drain()
    await hearing.value
    await ears?.finish()
    emit(["type": "ended", "reason": "end of file"])
}

// MARK: - Main

let opts = Options(CommandLine.arguments)
try? FileManager.default.createDirectory(atPath: opts.out, withIntermediateDirectories: true)
let main = Task {
    if let file = opts.file { await watchFile(opts, path: file) } else { await watchLive(opts) }
    exit(0)
}
RunLoop.main.run()
