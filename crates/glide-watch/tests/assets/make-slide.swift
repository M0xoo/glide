import AppKit
// slides.swift <out.png> <title> <body> <corner>
let a = CommandLine.arguments
let size = NSSize(width: 1280, height: 720)
let img = NSImage(size: size)
img.lockFocus()
NSColor(calibratedRed: 0.1, green: 0.12, blue: 0.2, alpha: 1).setFill()
NSRect(origin: .zero, size: size).fill()
let title: [NSAttributedString.Key: Any] = [.font: NSFont.boldSystemFont(ofSize: 64), .foregroundColor: NSColor.white]
let body: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: 36), .foregroundColor: NSColor(white: 0.85, alpha: 1)]
let small: [NSAttributedString.Key: Any] = [.font: NSFont.monospacedSystemFont(ofSize: 30, weight: .medium), .foregroundColor: NSColor.yellow]
(a[2] as NSString).draw(at: NSPoint(x: 80, y: 560), withAttributes: title)
(a[3] as NSString).draw(in: NSRect(x: 80, y: 120, width: 1100, height: 400), withAttributes: body)
(a[4] as NSString).draw(at: NSPoint(x: 1000, y: 40), withAttributes: small)
img.unlockFocus()
let rep = NSBitmapImageRep(data: img.tiffRepresentation!)!
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[1]))
