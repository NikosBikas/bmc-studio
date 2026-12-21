// Draws the app icon (1024×1024 PNG) with CoreGraphics.
// Usage: swift tools/make-icon.swift assets/icon-1024.png
import AppKit
import CoreGraphics

let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let S: CGFloat = 1024
let cs = CGColorSpaceCreateDeviceRGB()
guard let ctx = CGContext(data: nil, width: Int(S), height: Int(S), bitsPerComponent: 8, bytesPerRow: 0,
                          space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { fatalError("no context") }

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(red: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255, blue: CGFloat(hex & 0xFF) / 255, alpha: a)
}
func gradient(_ colors: [CGColor], _ locs: [CGFloat]) -> CGGradient {
    CGGradient(colorsSpace: cs, colors: colors as CFArray, locations: locs)!
}
// CoreGraphics' origin is bottom-left; everything below uses top-left y.
func r(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect { CGRect(x: x, y: S - y - h, width: w, height: h) }

// 1. The macOS icon shape (824 px square, 100 px margin) with a soft shadow.
let tile = r(100, 100, 824, 824)
let tilePath = CGPath(roundedRect: tile, cornerWidth: 186, cornerHeight: 186, transform: nil)
ctx.saveGState()
ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 34, color: rgb(0x000000, 0.45))
ctx.addPath(tilePath); ctx.setFillColor(rgb(0x0B1022)); ctx.fillPath()
ctx.restoreGState()

ctx.saveGState()
ctx.addPath(tilePath); ctx.clip()
ctx.drawLinearGradient(gradient([rgb(0x2B2F7A), rgb(0x16194A), rgb(0x0A0D24)], [0, 0.55, 1]),
                       start: CGPoint(x: 0, y: S - 100), end: CGPoint(x: 0, y: 100), options: [])
// Cyan glow from the top left, violet from the bottom right.
ctx.drawRadialGradient(gradient([rgb(0x22D3EE, 0.42), rgb(0x22D3EE, 0)], [0, 1]),
                       startCenter: CGPoint(x: 250, y: S - 230), startRadius: 0,
                       endCenter: CGPoint(x: 250, y: S - 230), endRadius: 520, options: [])
ctx.drawRadialGradient(gradient([rgb(0xA855F7, 0.35), rgb(0xA855F7, 0)], [0, 1]),
                       startCenter: CGPoint(x: 860, y: 170), startRadius: 0,
                       endCenter: CGPoint(x: 860, y: 170), endRadius: 480, options: [])
// Fine top highlight.
ctx.drawLinearGradient(gradient([rgb(0xFFFFFF, 0.10), rgb(0xFFFFFF, 0)], [0, 1]),
                       start: CGPoint(x: 0, y: S - 100), end: CGPoint(x: 0, y: S - 360), options: [])

// 2. Three server units.
let unitW: CGFloat = 560, unitH: CGFloat = 132, gap: CGFloat = 30
let x0 = (S - unitW) / 2
let y0 = (S - (unitH * 3 + gap * 2)) / 2 + 6
for i in 0..<3 {
    let y = y0 + CGFloat(i) * (unitH + gap)
    let u = r(x0, y, unitW, unitH)
    let p = CGPath(roundedRect: u, cornerWidth: 30, cornerHeight: 30, transform: nil)
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -8), blur: 18, color: rgb(0x000000, 0.5))
    ctx.addPath(p); ctx.setFillColor(rgb(0xE8ECF6)); ctx.fillPath()
    ctx.restoreGState()
    ctx.saveGState()
    ctx.addPath(p); ctx.clip()
    ctx.drawLinearGradient(gradient([rgb(0xFFFFFF), rgb(0xCDD4E6)], [0, 1]),
                           start: CGPoint(x: 0, y: u.maxY), end: CGPoint(x: 0, y: u.minY), options: [])
    ctx.restoreGState()

    // Status lights: green, with a glow.
    for j in 0..<2 {
        let cx = x0 + 70 + CGFloat(j) * 58
        let cy = S - (y + unitH / 2)
        let led = j == 0 ? rgb(0x22C55E) : rgb(0x22D3EE)
        ctx.drawRadialGradient(gradient([j == 0 ? rgb(0x4ADE80, 0.9) : rgb(0x67E8F9, 0.85), rgb(0x4ADE80, 0)], [0, 1]),
                               startCenter: CGPoint(x: cx, y: cy), startRadius: 0,
                               endCenter: CGPoint(x: cx, y: cy), endRadius: 40, options: [])
        ctx.setFillColor(led)
        ctx.fillEllipse(in: CGRect(x: cx - 17, y: cy - 17, width: 34, height: 34))
        ctx.setFillColor(rgb(0xFFFFFF, 0.7))
        ctx.fillEllipse(in: CGRect(x: cx - 8, y: cy + 2, width: 11, height: 9))
    }
    // Drive bays / vents on the right (the middle unit carries the heartbeat).
    ctx.setFillColor(rgb(0x1E254F, 0.55))
    for k in 0..<(i == 1 ? 0 : 5) {
        let vx = x0 + unitW - 92 - CGFloat(k) * 46
        let vp = CGPath(roundedRect: r(vx, y + 38, 22, unitH - 76), cornerWidth: 9, cornerHeight: 9, transform: nil)
        ctx.addPath(vp); ctx.fillPath()
    }
}

// 3. Heartbeat across the middle unit.
let midY = S - (y0 + unitH + gap + unitH / 2)
let pulse = CGMutablePath()
let px0 = x0 + 180, px1 = x0 + unitW - 52
let mid = (px0 + px1) / 2
pulse.move(to: CGPoint(x: px0, y: midY))
pulse.addLine(to: CGPoint(x: mid - 70, y: midY))
pulse.addLine(to: CGPoint(x: mid - 40, y: midY + 46))
pulse.addLine(to: CGPoint(x: mid, y: midY - 52))
pulse.addLine(to: CGPoint(x: mid + 32, y: midY + 26))
pulse.addLine(to: CGPoint(x: mid + 56, y: midY))
pulse.addLine(to: CGPoint(x: px1, y: midY))
ctx.saveGState()
ctx.setLineCap(.round); ctx.setLineJoin(.round)
ctx.setShadow(offset: .zero, blur: 16, color: rgb(0x22D3EE, 0.9))
ctx.addPath(pulse); ctx.setStrokeColor(rgb(0x0891B2)); ctx.setLineWidth(13); ctx.strokePath()
ctx.restoreGState()

ctx.restoreGState()

// 4. A thin inner edge so the shape reads on dark and light docks.
ctx.addPath(CGPath(roundedRect: tile.insetBy(dx: 1.5, dy: 1.5), cornerWidth: 185, cornerHeight: 185, transform: nil))
ctx.setStrokeColor(rgb(0xFFFFFF, 0.14)); ctx.setLineWidth(3); ctx.strokePath()

let img = ctx.makeImage()!
let rep = NSBitmapImageRep(cgImage: img)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
print("wrote \(out)")
