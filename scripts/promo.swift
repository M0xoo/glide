// Draws the launch picture for X (16:9) into docs/promo.png.
//   swift scripts/promo.swift      (run from the repo root, after scripts/shots.sh)
// Left: the announcement. Right: a Mac screen where Glide's ring marks a button and its
// answer panel (the real render from shots/panel-answer.png) floats on top.
import AppKit

let W = 3200, H = 1800
let cs = CGColorSpace(name: CGColorSpace.sRGB)!
let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
// Top-left origin, like a screen, so the layout numbers read naturally.
ctx.translateBy(x: 0, y: CGFloat(H)); ctx.scaleBy(x: 1, y: -1)

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: a)
}
func load(_ path: String) -> CGImage {
    NSBitmapImageRep(data: try! Data(contentsOf: URL(fileURLWithPath: path)))!.cgImage!
}
func rounded(_ r: CGRect, _ radius: CGFloat) -> CGPath {
    CGPath(roundedRect: r, cornerWidth: radius, cornerHeight: radius, transform: nil)
}
func fill(_ r: CGRect, _ radius: CGFloat, _ c: CGColor) {
    ctx.addPath(rounded(r, radius)); ctx.setFillColor(c); ctx.fillPath()
}
func stroke(_ r: CGRect, _ radius: CGFloat, _ c: CGColor, _ w: CGFloat) {
    ctx.addPath(rounded(r, radius)); ctx.setStrokeColor(c); ctx.setLineWidth(w); ctx.strokePath()
}
/// Draws an image the right way up in the flipped context.
func image(_ img: CGImage, _ r: CGRect) {
    ctx.saveGState(); ctx.translateBy(x: r.minX, y: r.maxY); ctx.scaleBy(x: 1, y: -1)
    ctx.draw(img, in: CGRect(origin: .zero, size: r.size)); ctx.restoreGState()
}
/// Draws text with its top-left at (x, y); returns the line width.
@discardableResult
func text(_ s: String, _ x: CGFloat, _ y: CGFloat, _ size: CGFloat, _ color: CGColor,
          _ weight: NSFont.Weight = .regular, kern: CGFloat = 0) -> CGFloat {
    let font = NSFont.systemFont(ofSize: size, weight: weight)
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [
        .font: font, .foregroundColor: NSColor(cgColor: color)!, .kern: kern]))
    ctx.saveGState(); ctx.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
    ctx.textPosition = CGPoint(x: x, y: y + font.ascender); CTLineDraw(line, ctx); ctx.restoreGState()
    return CTLineGetTypographicBounds(line, nil, nil, nil)
}
func gradient(_ colors: [CGColor], _ from: CGPoint, _ to: CGPoint) {
    let g = CGGradient(colorsSpace: cs, colors: colors as CFArray, locations: nil)!
    ctx.drawLinearGradient(g, start: from, end: to, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
}
func glow(_ c: CGPoint, _ radius: CGFloat, _ color: CGColor) {
    let g = CGGradient(colorsSpace: cs, colors: [color, color.copy(alpha: 0)!] as CFArray, locations: [0, 1])!
    ctx.drawRadialGradient(g, startCenter: c, startRadius: 0, endCenter: c, endRadius: radius, options: [])
}

// Background: near-black with indigo light from the right.
ctx.setFillColor(rgb(0x0B0B10)); ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))
glow(CGPoint(x: 2350, y: 800), 1500, rgb(0x4B45E6, 0.30))
glow(CGPoint(x: 300, y: 1750), 900, rgb(0x7C3AED, 0.12))

// ── Left: the announcement ───────────────────────────────────────────────
let left: CGFloat = 170
image(load("app/assets/glide.png"), CGRect(x: left - 22, y: 300, width: 230, height: 230))
text("Introducing Glide", left, 560, 46, rgb(0xA5A1FF), .semibold, kern: 0.5)
text("Tell your Mac", left, 640, 128, rgb(0xFFFFFF), .bold, kern: -3)
text("what to do.", left, 790, 128, rgb(0xFFFFFF), .bold, kern: -3)
text("Watch it happen.", left, 940, 128, rgb(0x8E8AFF), .bold, kern: -3)
let dim = rgb(0xFFFFFF, 0.62)
text("It clicks, types and reads on your screen while you watch.", left, 1135, 42, dim)
text("Talk to it mid-task. Take the mouse back any time.", left, 1195, 42, dim)
text("Runs on the Claude subscription you already have.", left, 1255, 42, dim)

// Call to action.
let cta = CGRect(x: left, y: 1385, width: 560, height: 116)
fill(cta, 58, rgb(0x8E8AFF))
text("Download for Mac", cta.minX + 74, cta.minY + 32, 46, rgb(0x0B0B10), .semibold)
text("mokh.xyz/glide", cta.maxX + 44, cta.minY + 32, 46, rgb(0xFFFFFF, 0.85), .medium)
text("Free and open source  ·  macOS 26  ·  Apple silicon", left, 1560, 36, rgb(0xFFFFFF, 0.42))

// ── Right: the screen ────────────────────────────────────────────────────
let screen = CGRect(x: 1480, y: 220, width: 1580, height: 1100)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: 40), blur: 120, color: rgb(0x000000, 0.7))
fill(screen, 40, rgb(0x16161D))
ctx.restoreGState()
ctx.saveGState(); ctx.addPath(rounded(screen, 40)); ctx.clip()
gradient([rgb(0x0E3B63), rgb(0x241A45), rgb(0x3A1420)], CGPoint(x: screen.minX, y: screen.minY), CGPoint(x: screen.maxX, y: screen.maxY))
// Menu bar.
ctx.setFillColor(rgb(0x000000, 0.28)); ctx.fill(CGRect(x: screen.minX, y: screen.minY, width: screen.width, height: 46))

// A browser window with a booking page.
let win = CGRect(x: screen.minX + 60, y: screen.minY + 100, width: 980, height: 760)
ctx.saveGState(); ctx.setShadow(offset: CGSize(width: 0, height: 20), blur: 60, color: rgb(0x000000, 0.5))
fill(win, 22, rgb(0xF6F6F9)); ctx.restoreGState()
fill(CGRect(x: win.minX, y: win.minY, width: win.width, height: 64), 22, rgb(0xE9E9EF))
ctx.setFillColor(rgb(0xE9E9EF)); ctx.fill(CGRect(x: win.minX, y: win.minY + 40, width: win.width, height: 24))
for (i, c) in [0xFF5F57, 0xFEBC2E, 0x28C840].enumerated() {
    ctx.setFillColor(rgb(UInt32(c))); ctx.fillEllipse(in: CGRect(x: win.minX + 26 + CGFloat(i) * 34, y: win.minY + 22, width: 20, height: 20))
}
fill(CGRect(x: win.minX + 300, y: win.minY + 14, width: 440, height: 36), 10, rgb(0xFFFFFF))
text("hotels · Lisbon", win.minX + 440, win.minY + 20, 22, rgb(0x000000, 0.45))
text("Lisbon · 12–14 April", win.minX + 50, win.minY + 104, 40, rgb(0x15151C), .bold)
text("2 guests · under €150", win.minX + 50, win.minY + 160, 26, rgb(0x000000, 0.45))
let hotels = [("Memmo Alfama", "€142", 0x7FB3D5), ("Hotel das Flores", "€118", 0xE8B07A), ("LX Boutique", "€96", 0xA7C99A)]
for (i, h) in hotels.enumerated() {
    let row = CGRect(x: win.minX + 50, y: win.minY + 230 + CGFloat(i) * 165, width: win.width - 100, height: 140)
    fill(row, 18, rgb(0xFFFFFF)); stroke(row, 18, rgb(0x000000, 0.06), 2)
    fill(CGRect(x: row.minX + 18, y: row.minY + 18, width: 150, height: 104), 12, rgb(UInt32(h.2)))
    text(h.0, row.minX + 196, row.minY + 30, 30, rgb(0x15151C), .semibold)
    fill(CGRect(x: row.minX + 196, y: row.minY + 86, width: 230, height: 16), 8, rgb(0x000000, 0.08))
    text(h.1, row.maxX - 280, row.minY + 44, 36, rgb(0x15151C), .bold)
    let btn = CGRect(x: row.maxX - 160, y: row.minY + 40, width: 130, height: 60)
    fill(btn, 14, rgb(0x15151C)); text("Book", btn.minX + 32, btn.minY + 14, 26, rgb(0xFFFFFF), .semibold)
    if i == 1 { // Glide's target ring, with a soft glow.
        let ring = btn.insetBy(dx: -14, dy: -14)
        ctx.saveGState(); ctx.setShadow(offset: .zero, blur: 30, color: rgb(0x8E8AFF, 0.9))
        stroke(ring, 22, rgb(0x8E8AFF), 6); ctx.restoreGState()
    }
}
// Glide's cursor gliding in along its trail.
let tip = CGPoint(x: win.maxX - 120, y: win.minY + 230 + 165 + 86)
let trail = CGMutablePath()
trail.move(to: CGPoint(x: tip.x - 520, y: tip.y + 330))
trail.addCurve(to: tip, control1: CGPoint(x: tip.x - 380, y: tip.y + 330), control2: CGPoint(x: tip.x - 120, y: tip.y + 220))
ctx.saveGState(); ctx.addPath(trail); ctx.setLineWidth(10); ctx.setLineCap(.round)
ctx.replacePathWithStrokedPath(); ctx.clip()
gradient([rgb(0x8E8AFF, 0), rgb(0x8E8AFF, 0.9)], CGPoint(x: tip.x - 520, y: tip.y + 330), tip)
ctx.restoreGState()
let arrow = CGMutablePath()
arrow.move(to: tip); arrow.addLine(to: CGPoint(x: tip.x, y: tip.y + 62)); arrow.addLine(to: CGPoint(x: tip.x + 16, y: tip.y + 48))
arrow.addLine(to: CGPoint(x: tip.x + 30, y: tip.y + 76)); arrow.addLine(to: CGPoint(x: tip.x + 42, y: tip.y + 70))
arrow.addLine(to: CGPoint(x: tip.x + 28, y: tip.y + 43)); arrow.addLine(to: CGPoint(x: tip.x + 48, y: tip.y + 43)); arrow.closeSubpath()
ctx.saveGState(); ctx.setShadow(offset: CGSize(width: 0, height: 4), blur: 12, color: rgb(0x000000, 0.5))
ctx.addPath(arrow); ctx.setFillColor(rgb(0x4B45E6)); ctx.fillPath(); ctx.restoreGState()
ctx.addPath(arrow); ctx.setStrokeColor(rgb(0xFFFFFF)); ctx.setLineWidth(4); ctx.setLineJoin(.round); ctx.strokePath()
ctx.restoreGState() // end screen clip
stroke(screen, 40, rgb(0xFFFFFF, 0.10), 3)

// Glide's real answer panel, floating over the corner of the screen.
let shot = load("shots/panel-answer.png")
let card = shot.cropping(to: CGRect(x: 82, y: 332, width: 556, height: 628))!
let cardRect = CGRect(x: 2570, y: 880, width: 556, height: 628)
ctx.saveGState(); ctx.setShadow(offset: CGSize(width: 0, height: 36), blur: 90, color: rgb(0x000000, 0.75))
fill(cardRect, 48, rgb(0x111116)); ctx.restoreGState()
ctx.saveGState(); ctx.addPath(rounded(cardRect.insetBy(dx: 2, dy: 2), 46)); ctx.clip(); image(card, cardRect); ctx.restoreGState()
stroke(cardRect, 48, rgb(0xFFFFFF, 0.12), 3)

let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "docs/promo.png"
try! NSBitmapImageRep(cgImage: ctx.makeImage()!).representation(using: .png, properties: [:])!
    .write(to: URL(fileURLWithPath: out))
print(out)
