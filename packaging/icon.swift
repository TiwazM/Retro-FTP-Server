// Draws the app icon: swift packaging/icon.swift out.png
import AppKit
let n = 1024
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: n, pixelsHigh: n, bitsPerSample: 8, samplesPerPixel: 4,
                           hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat) -> NSColor { NSColor(deviceRed: r/255, green: g/255, blue: b/255, alpha: 1) }
let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
NSGradient(starting: rgb(20, 92, 214), ending: rgb(64, 168, 255))!.draw(in: tile, angle: 90)
// Folder: a tab behind a body.
rgb(206, 228, 255).setFill()
NSBezierPath(roundedRect: NSRect(x: 252, y: 560, width: 250, height: 160), xRadius: 40, yRadius: 40).fill()
NSColor.white.setFill()
NSBezierPath(roundedRect: NSRect(x: 252, y: 304, width: 520, height: 356), xRadius: 48, yRadius: 48).fill()
// One arrow each way.
func arrow(_ x: CGFloat, up: Bool) {
    let p = NSBezierPath()
    let (tail, tip): (CGFloat, CGFloat) = up ? (376, 588) : (588, 376)
    let back: CGFloat = up ? -78 : 78
    p.move(to: NSPoint(x: x, y: tail)); p.line(to: NSPoint(x: x, y: tip))
    p.move(to: NSPoint(x: x - 78, y: tip + back)); p.line(to: NSPoint(x: x, y: tip)); p.line(to: NSPoint(x: x + 78, y: tip + back))
    p.lineWidth = 46; p.lineCapStyle = .round; p.lineJoinStyle = .round
    rgb(24, 104, 226).setStroke(); p.stroke()
}
arrow(402, up: true); arrow(622, up: false)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
