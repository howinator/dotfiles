import AppKit
import CoreText

let url = URL(fileURLWithPath: "RexStack.ttf")
let installed = CommandLine.arguments.contains("--installed")
if !installed {
    precondition(CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil))
}
let base = 0x10F000
func glyph(_ index: Int) -> String { String(UnicodeScalar(base + index)!) }

func stack(_ pr: Int?, _ ticket: Int?) -> String {
    let top = pr.map { String($0).compactMap(\.wholeNumberValue) } ?? []
    let bottom = ticket.map { String($0).compactMap(\.wholeNumberValue) } ?? []
    let width = max(top.count, bottom.count)
    func pad(_ digits: [Int]) -> [Int] {
        Array(repeating: 10, count: width - digits.count) + digits
    }
    var columns = zip(pad(top), pad(bottom)).map { glyph($0 * 11 + $1) }
    if top.isEmpty != bottom.isEmpty {
        let dot = 0x100 + (top.isEmpty ? 2 : 0) + (width.isMultiple(of: 2) ? 1 : 0)
        columns.insert(glyph(dot), at: (width + 1) / 2)
    }
    return columns.joined()
}

func fonts(_ text: String, _ font: NSFont) -> [String] {
    let value = NSAttributedString(string: text, attributes: [.font: font])
    let line = CTLineCreateWithAttributedString(value)
    return (CTLineGetGlyphRuns(line) as! [CTRun]).map { run in
        let ct = (CTRunGetAttributes(run) as NSDictionary)[kCTFontAttributeName] as! CTFont
        return CTFontCopyPostScriptName(ct) as String
    }
}
let sample = stack(108, 427)
print("Default fallback", fonts(sample, .systemFont(ofSize: 13)))
let custom = installed ? NSFont.systemFont(ofSize: 13) : NSFont(name: "RexStack-Regular", size: 13)!
precondition(fonts(sample, custom) == ["RexStack-Regular"])
precondition(sample == glyph(15) + glyph(2) + glyph(95))
precondition(stack(97, 1042) == glyph(111) + glyph(110) + glyph(103) + glyph(79))
precondition(stack(108, nil) == glyph(21) + glyph(10) + glyph(0x100) + glyph(98))
precondition(stack(nil, 427) == glyph(114) + glyph(112) + glyph(0x102) + glyph(117))
precondition(stack(nil, nil).isEmpty)
precondition(stack(97, nil) == glyph(109) + glyph(0x101) + glyph(87))
precondition(stack(nil, 1042) == glyph(111) + glyph(110) + glyph(0x103) + glyph(114) + glyph(112))
for index in Array(0..<120) + Array(0x100...0x103) {
    let line = CTLineCreateWithAttributedString(
        NSAttributedString(string: glyph(index), attributes: [.font: custom]))
    precondition(fonts(glyph(index), custom) == ["RexStack-Regular"])
    let advance = CTLineGetTypographicBounds(line, nil, nil, nil)
    precondition(abs(advance - (index < 120 ? 13 * 0.446 : 0)) < 0.01)
    let bounds = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
    precondition(!bounds.isEmpty && bounds.minY >= -2.22 && bounds.maxY <= 10.41)
    // The older pixel font has the same name and width but shorter eights.
    if index == 8 * 11 + 8 {
        precondition(bounds.height > 12.5, "Expected Rex Stack 1.5 rounded digits")
    }
}
print("Verified 120 digit pairs and four separators")
let rows: [(Int?, Int?, String, String)] = [
    (108, 427, "🟢", "Fix tab labels"),
    (97, 1042, "🟡", "Project shortcuts"),
    (1192, 52, "❓", "Review feedback"),
    (118, nil, "🟢", "Fix tab labels"),
    (97, nil, "🟡", "Project shortcuts"),
    (1192, nil, "❓", "Review feedback"),
    (nil, 427, "🔴", "Session routing"),
    (nil, 1042, "👀", "Agent handoffs"),
    (nil, nil, "❓", "Tag filters"),
]
let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1104, pixelsHigh: 696,
    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
let context = NSGraphicsContext(bitmapImageRep: image)!
NSGraphicsContext.current = context
context.cgContext.scaleBy(x: 2, y: 2)
NSColor(calibratedRed: 0.105, green: 0.11, blue: 0.15, alpha: 1).setFill()
NSRect(x: 0, y: 0, width: 552, height: 348).fill()
func write(_ text: String, _ x: CGFloat, _ y: CGFloat, _ font: NSFont, _ color: NSColor = .white) -> CGFloat {
    let attr = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: color])
    let line = CTLineCreateWithAttributedString(attr)
    context.cgContext.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, context.cgContext)
    return x + CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
}
for (column, size) in [CGFloat(13), CGFloat(17)].enumerated() {
    let x = CGFloat(column * 258 + 22)
    let font = NSFont.systemFont(ofSize: size)
    let badge = installed ? font : NSFont(name: "RexStack-Regular", size: size)!
    let heading = NSFont.systemFont(ofSize: 11, weight: .semibold)
    _ = write("PR / TICKET     ·     \(Int(size)) PT", x, 319, heading, .lightGray)
    _ = write("MISSING NUMBERS", x, 196, heading, .lightGray)
    for (i, row) in rows.enumerated() {
        let (pr, ticket, status, title) = row
        let y = CGFloat(290 - i * 29 - (i >= 3 ? 36 : 0))
        let separator = (pr == nil) != (ticket == nil) ? " " : " · "
        let left = write("\(i + 1)" + separator, x, y, font, .lightGray)
        let digits = stack(pr, ticket)
        let right = digits.isEmpty ? left : write(digits, left, y, badge)
        _ = write((digits.isEmpty ? "" : " ") + status + " " + title, right, y, font)
    }
}
try image.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "RexStack.png"))
