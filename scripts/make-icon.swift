// Draws the Rimble DB Client app icon (a database cylinder on a dark tile) as a
// 1024×1024 PNG. Usage: swift scripts/make-icon.swift <out.png>
// scripts/make-icon.sh turns it into packaging/AppIcon.icns.

import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let canvas: CGFloat = 1024
// macOS icon grid: an 824-pt tile centred on the 1024 canvas.
let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
let tileRadius: CGFloat = 185

// Cylinder geometry (top-left origin, see the flip below).
let center: CGFloat = 512
let rx: CGFloat = 228
let ry: CGFloat = 74
let topY: CGFloat = 318
let bottomY: CGFloat = 706
let seams: [CGFloat] = [447, 576]

func rgb(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
        green: CGFloat((hex >> 8) & 0xFF) / 255,
        blue: CGFloat(hex & 0xFF) / 255,
        alpha: alpha)
}

func gradient(_ stops: [(CGFloat, CGColor)]) -> CGGradient {
    CGGradient(
        colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
        colors: stops.map { $0.1 } as CFArray,
        locations: stops.map { $0.0 })!
}

func ellipse(y: CGFloat, rx: CGFloat = rx, ry: CGFloat = ry) -> CGRect {
    CGRect(x: center - rx, y: y - ry, width: rx * 2, height: ry * 2)
}

/// Outline of the cylinder's side: top half-ellipse down to the bottom one.
func bodyPath() -> CGPath {
    let p = CGMutablePath()
    p.move(to: CGPoint(x: center - rx, y: topY))
    addFrontArc(p, y: bottomY, startWithLine: true)
    p.addLine(to: CGPoint(x: center + rx, y: topY))
    p.closeSubpath()
    return p
}

/// Lower half of the ellipse at `y`, left to right (the cylinder's front edge).
func addFrontArc(_ p: CGMutablePath, y: CGFloat, startWithLine: Bool) {
    let steps = 96
    for i in 0...steps {
        let t = CGFloat.pi * CGFloat(i) / CGFloat(steps)
        let point = CGPoint(x: center - rx * cos(t), y: y + ry * sin(t))
        if i == 0 && !startWithLine { p.move(to: point) } else { p.addLine(to: point) }
    }
}

func frontArc(y: CGFloat) -> CGPath {
    let p = CGMutablePath()
    addFrontArc(p, y: y, startWithLine: false)
    return p
}

func draw(_ ctx: CGContext) {
    // Work in top-left coordinates like the design grid.
    ctx.translateBy(x: 0, y: canvas)
    ctx.scaleBy(x: 1, y: -1)

    let tilePath = CGPath(roundedRect: tile, cornerWidth: tileRadius, cornerHeight: tileRadius, transform: nil)

    // Drop shadow under the tile.
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: 12), blur: 28, color: rgb(0x000000, 0.35))
    ctx.addPath(tilePath)
    ctx.setFillColor(rgb(0x161a22))
    ctx.fillPath()
    ctx.restoreGState()

    // Tile: dark slate gradient with a soft sheen on the upper half.
    ctx.saveGState()
    ctx.addPath(tilePath)
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([(0, rgb(0x2b3448)), (0.55, rgb(0x171c27)), (1, rgb(0x0d1016))]),
        start: CGPoint(x: 0, y: tile.minY), end: CGPoint(x: 0, y: tile.maxY), options: [])
    ctx.drawRadialGradient(
        gradient([(0, rgb(0x4c8dff, 0.30)), (1, rgb(0x4c8dff, 0))]),
        startCenter: CGPoint(x: center, y: 470), startRadius: 0,
        endCenter: CGPoint(x: center, y: 470), endRadius: 420, options: [])
    ctx.restoreGState()

    // Hairline edge highlight.
    ctx.addPath(CGPath(roundedRect: tile.insetBy(dx: 1.5, dy: 1.5), cornerWidth: tileRadius - 1.5, cornerHeight: tileRadius - 1.5, transform: nil))
    ctx.setStrokeColor(rgb(0xffffff, 0.10))
    ctx.setLineWidth(3)
    ctx.strokePath()

    // Cylinder side: horizontal gradient for a rounded, lit-from-the-left look.
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: 18), blur: 36, color: rgb(0x000000, 0.45))
    ctx.addPath(bodyPath())
    ctx.setFillColor(rgb(0x2a5fe0))
    ctx.fillPath()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(bodyPath())
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([(0, rgb(0x1a3fae)), (0.32, rgb(0x5a97ff)), (0.62, rgb(0x2f66e6)), (1, rgb(0x16358f))]),
        start: CGPoint(x: center - rx, y: 0), end: CGPoint(x: center + rx, y: 0), options: [])
    ctx.restoreGState()

    // Seams between the discs: a dark groove with a light lip below it.
    for y in seams {
        ctx.addPath(frontArc(y: y))
        ctx.setStrokeColor(rgb(0x0b1f5c, 0.75))
        ctx.setLineWidth(10)
        ctx.setLineCap(.butt)
        ctx.strokePath()
        ctx.addPath(frontArc(y: y + 9))
        ctx.setStrokeColor(rgb(0xbcd6ff, 0.35))
        ctx.setLineWidth(4)
        ctx.strokePath()
    }

    // Top cap.
    ctx.saveGState()
    ctx.addEllipse(in: ellipse(y: topY))
    ctx.clip()
    ctx.drawLinearGradient(
        gradient([(0, rgb(0xb9d4ff)), (1, rgb(0x5c96ff))]),
        start: CGPoint(x: 0, y: topY - ry), end: CGPoint(x: 0, y: topY + ry), options: [])
    ctx.restoreGState()
    ctx.addEllipse(in: ellipse(y: topY))
    ctx.setStrokeColor(rgb(0xe4eeff, 0.85))
    ctx.setLineWidth(5)
    ctx.strokePath()

    // Glint on the cap.
    ctx.addEllipse(in: CGRect(x: center - 130, y: topY - 34, width: 150, height: 34))
    ctx.setFillColor(rgb(0xffffff, 0.35))
    ctx.fillPath()
}

let args = CommandLine.arguments
guard args.count == 2 else {
    FileHandle.standardError.write("usage: swift make-icon.swift <out.png>\n".data(using: .utf8)!)
    exit(2)
}
let size = Int(canvas)
guard let ctx = CGContext(
    data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
else { fatalError("cannot create bitmap context") }
draw(ctx)
let url = URL(fileURLWithPath: args[1])
guard let image = ctx.makeImage(),
    let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)
else { fatalError("cannot write \(url.path)") }
CGImageDestinationAddImage(dest, image, nil)
guard CGImageDestinationFinalize(dest) else { fatalError("cannot write \(url.path)") }
