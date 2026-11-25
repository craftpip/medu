// Render the existing waveform into a macOS iconset using system frameworks.
import AppKit

let svg = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
let output = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
let paths = try NSRegularExpression(pattern: #"<path[^>]*d="([^"]+)"[^>]*stroke="(#[0-9a-fA-F]+)"[^>]*stroke-width="([0-9.]+)""#)
let tokens = try NSRegularExpression(pattern: #"[MHC]|-?[0-9]+(?:\.[0-9]+)?"#)
let range = NSRange(svg.startIndex..., in: svg)
func svgColor(_ hex: String) -> CGColor {
    let rgb = UInt32(hex.dropFirst(), radix: 16)!
    return NSColor(srgbRed: CGFloat((rgb >> 16) & 255) / 255,
        green: CGFloat((rgb >> 8) & 255) / 255,
        blue: CGFloat(rgb & 255) / 255, alpha: 1).cgColor
}
let circles = try NSRegularExpression(pattern: #"<circle cx="([0-9.]+)" cy="([0-9.]+)" r="([0-9.]+)" fill="(#[0-9a-fA-F]+)""#)
for (points, scale) in [(16,1),(16,2),(32,1),(32,2),(128,1),(128,2),(256,1),(256,2),(512,1),(512,2)] {
    let size = points * scale
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let context = NSGraphicsContext(bitmapImageRep: bitmap)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = context
    let cg = context.cgContext
    cg.clear(CGRect(x: 0, y: 0, width: size, height: size))
    cg.scaleBy(x: CGFloat(size) / 1024, y: CGFloat(size) / 1024)
    cg.translateBy(x: 0, y: 1024)
    cg.scaleBy(x: 4, y: -4)
    for match in circles.matches(in: svg, range: range) {
        func value(_ index: Int) -> String { String(svg[Range(match.range(at: index), in: svg)!]) }
        let x = Double(value(1))!, y = Double(value(2))!, radius = Double(value(3))!
        cg.setFillColor(svgColor(value(4)))
        cg.fillEllipse(in: CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2))
    }
    for match in paths.matches(in: svg, range: range) {
        let d = String(svg[Range(match.range(at: 1), in: svg)!])
        let color = String(svg[Range(match.range(at: 2), in: svg)!])
        let width = Double(svg[Range(match.range(at: 3), in: svg)!])!
        let values = tokens.matches(in: d, range: NSRange(d.startIndex..., in: d))
            .map { String(d[Range($0.range, in: d)!]) }
        let path = CGMutablePath()
        var i = 0
        func number() -> CGFloat { defer { i += 1 }; return CGFloat(Double(values[i])!) }
        while i < values.count {
            let command = values[i]; i += 1
            switch command {
            case "M": let x = number(); let y = number(); path.move(to: CGPoint(x: x, y: y))
            case "H": path.addLine(to: CGPoint(x: number(), y: path.currentPoint.y))
            case "C":
                let x1 = number(), y1 = number(), x2 = number(), y2 = number(), x = number(), y = number()
                path.addCurve(to: CGPoint(x: x, y: y), control1: CGPoint(x: x1, y: y1), control2: CGPoint(x: x2, y: y2))
            default: fatalError("Unsupported waveform SVG command: \(command)")
            }
        }
        cg.setStrokeColor(svgColor(color))
        cg.setLineWidth(width)
        cg.setLineCap(.round)
        cg.setLineJoin(.round)
        cg.addPath(path)
        cg.strokePath()
    }
    NSGraphicsContext.restoreGraphicsState()
    let suffix = scale == 2 ? "@2x" : ""
    try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent("icon_\(points)x\(points)\(suffix).png"))
}
