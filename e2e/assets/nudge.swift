// Move the pointer a little, the way a hand on the mouse would: real mouse-moved events
// (not a warp), with no Glide mark, so Glide sees the user take over.
import CoreGraphics
import Foundation

let start = CGEvent(source: nil)!.location
for i in 1...12 {
    let p = CGPoint(x: start.x + CGFloat(i * 10), y: start.y + CGFloat(i * 6))
    CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)?.post(tap: .cghidEventTap)
    usleep(15_000)
}
