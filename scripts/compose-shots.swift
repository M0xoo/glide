// Composes the README images from the rendered scenes in shots/ (see scripts/shots.sh).
//   docs/hero.png    the icon, then Glide's answer, a question and talking mid-task, side by side
//   docs/states.png  the one-line panel in each of its states
import AppKit

let cs = CGColorSpace(name: CGColorSpace.sRGB)!
func load(_ path: String) -> CGImage {
    let rep = NSBitmapImageRep(data: try! Data(contentsOf: URL(fileURLWithPath: path)))!
    return rep.cgImage!
}
func save(_ ctx: CGContext, _ path: String) {
    try! NSBitmapImageRep(cgImage: ctx.makeImage()!).representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: path))
}
func canvas(_ w: Int, _ h: Int) -> CGContext {
    CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
}
/// The bottom `h` pixels of an image (the panel sits at the bottom of each scene).
func bottom(_ img: CGImage, _ h: Int) -> CGImage {
    img.cropping(to: CGRect(x: 0, y: img.height - h, width: img.width, height: h))!
}
func label(_ ctx: CGContext, _ s: String, _ x: CGFloat, _ y: CGFloat, _ size: CGFloat, _ color: NSColor, _ weight: NSFont.Weight = .semibold) {
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: [.font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color]))
    ctx.textPosition = CGPoint(x: x, y: y); CTLineDraw(line, ctx)
}

// Hero.
let shots = [("Answers in full, as Markdown", "answer"), ("Asks when it must", "ask"), ("Talk to it mid-task", "talking")]
let first = load("shots/panel-answer.png")
let sceneW = first.width, sceneH = first.height, pad = 40, head = 260
let hero = canvas(pad + shots.count * (sceneW + pad), sceneH + head + pad)
hero.setFillColor(CGColor(srgbRed: 0.075, green: 0.075, blue: 0.09, alpha: 1)); hero.fill(CGRect(x: 0, y: 0, width: hero.width, height: hero.height))
hero.draw(load("app/assets/glide.png"), in: CGRect(x: pad - 18, y: sceneH + pad + 40, width: 190, height: 190))
label(hero, "Glide", CGFloat(pad + 180), CGFloat(sceneH + pad + 130), 76, .white, .bold)
label(hero, "A Mac assistant you watch and talk to while it works, on your Claude subscription.", CGFloat(pad + 184), CGFloat(sceneH + pad + 78), 30, NSColor(white: 1, alpha: 0.6), .regular)
for (i, (title, scene)) in shots.enumerated() {
    let x = pad + i * (sceneW + pad)
    let img = load("shots/panel-\(scene).png")
    let r = CGRect(x: x, y: pad, width: sceneW, height: sceneH)
    hero.saveGState()
    hero.addPath(CGPath(roundedRect: r, cornerWidth: 28, cornerHeight: 28, transform: nil)); hero.clip()
    hero.draw(img, in: r)
    hero.restoreGState()
    label(hero, title, CGFloat(x + 36), CGFloat(pad + sceneH - 70), 30, .white)
}
save(hero, "docs/hero.png")

// States.
let states = [("Idle", "idle"), ("Listening", "listening"), ("Hearing you", "speaking"), ("Working", "working"), ("Talking mid-task", "talking"), ("Typing", "typing"), ("You took over", "paused"), ("First run", "setup")]
let rowH = 300, labelW = 360
let sheet = canvas(labelW + sceneW, states.count * rowH)
for (i, (title, scene)) in states.enumerated() {
    let y = (states.count - 1 - i) * rowH
    let strip = bottom(load("shots/panel-\(scene).png"), rowH)
    sheet.draw(strip, in: CGRect(x: labelW, y: y, width: sceneW, height: rowH))
    sheet.setFillColor(CGColor(srgbRed: 0.075, green: 0.075, blue: 0.09, alpha: 1)); sheet.fill(CGRect(x: 0, y: y, width: labelW, height: rowH))
    label(sheet, title, 40, CGFloat(y + rowH / 2 - 12), 32, NSColor(white: 1, alpha: 0.85))
}
save(sheet, "docs/states.png")
print("docs/hero.png, docs/states.png")
