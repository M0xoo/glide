// Draws Glide's icons: "Trail", one smooth stroke gliding up to land as a dot (Glide's cursor
// reaching its target).
//   swift scripts/icons.swift app/assets   → glide.png (app icon, 1024) and tray.png (menu bar)
import AppKit

let outDir = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "."
let S: CGFloat = 1024
let cs = CGColorSpace(name: CGColorSpace.sRGB)!
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> CGColor { CGColor(srgbRed: r, green: g, blue: b, alpha: a) }
func hex(_ h: UInt32, _ a: CGFloat = 1) -> CGColor { rgb(CGFloat((h >> 16) & 255) / 255, CGFloat((h >> 8) & 255) / 255, CGFloat(h & 255) / 255, a) }

/// The stroke, in 1024 space, scaled by `s` and moved by `o`; it ends at the dot.
func trail(_ s: CGFloat = 1, _ o: CGPoint = .zero) -> CGPath {
    let p = CGMutablePath()
    p.move(to: CGPoint(x: o.x + 250 * s, y: o.y + 330 * s))
    p.addCurve(to: CGPoint(x: o.x + 690 * s, y: o.y + 650 * s), control1: CGPoint(x: o.x + 470 * s, y: o.y + 260 * s), control2: CGPoint(x: o.x + 560 * s, y: o.y + 640 * s))
    return p
}

func linear(_ ctx: CGContext, _ colors: [CGColor], _ from: CGPoint, _ to: CGPoint) {
    let g = CGGradient(colorsSpace: cs, colors: colors as CFArray, locations: nil)!
    ctx.drawLinearGradient(g, start: from, end: to, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
}

func write(_ px: Int, _ name: String, _ draw: (CGContext) -> Void) {
    let ctx = CGContext(data: nil, width: px, height: px, bitsPerComponent: 8, bytesPerRow: 0, space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.scaleBy(x: CGFloat(px) / S, y: CGFloat(px) / S)
    draw(ctx)
    let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(outDir)/\(name)"))
}

// App icon: the macOS tile (824 in 1024) with a soft shadow, light face, hairline edge.
write(1024, "glide.png") { ctx in
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let shape = NSBezierPath(roundedRect: tile, xRadius: 185, yRadius: 185).cgPath
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 30, color: rgb(0, 0, 0, 0.30))
    ctx.addPath(shape); ctx.setFillColor(rgb(0, 0, 0)); ctx.fillPath()
    ctx.restoreGState()
    ctx.saveGState(); ctx.addPath(shape); ctx.clip()
    linear(ctx, [hex(0xFFFFFF), hex(0xE9EBF5)], CGPoint(x: 0, y: 924), CGPoint(x: 0, y: 100))
    ctx.saveGState()
    ctx.addPath(trail()); ctx.setLineWidth(84); ctx.setLineCap(.round)
    ctx.replacePathWithStrokedPath(); ctx.clip()
    linear(ctx, [hex(0x9AA6FF, 0.35), hex(0x5B5BF0)], CGPoint(x: 250, y: 330), CGPoint(x: 690, y: 650))
    ctx.restoreGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -8), blur: 24, color: hex(0x3B32C8, 0.45))
    ctx.addEllipse(in: CGRect(x: 690 - 74, y: 650 - 74, width: 148, height: 148)); ctx.setFillColor(hex(0x4B45E6)); ctx.fillPath()
    ctx.restoreGState()
    ctx.addPath(NSBezierPath(roundedRect: tile.insetBy(dx: 1.5, dy: 1.5), xRadius: 184, yRadius: 184).cgPath)
    ctx.setStrokeColor(rgb(0, 0, 0, 0.06)); ctx.setLineWidth(3); ctx.strokePath()
}

// Menu-bar template: black on clear, 18pt at 2x; macOS tints it for the bar.
write(36, "tray.png") { ctx in
    ctx.setFillColor(rgb(0, 0, 0)); ctx.setStrokeColor(rgb(0, 0, 0))
    ctx.addPath(trail(1.25, CGPoint(x: -150, y: -110))); ctx.setLineWidth(120); ctx.setLineCap(.round); ctx.strokePath()
    ctx.addEllipse(in: CGRect(x: 712 - 150, y: 702 - 150, width: 300, height: 300)); ctx.fillPath()
}
print("wrote \(outDir)/glide.png and tray.png")
