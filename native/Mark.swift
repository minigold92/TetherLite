import AppKit

// Menu-bar points, origin at the bottom left. Two identical quarter arcs, one
// per device. Joined, each round end rests at the centre of the other's curve,
// so the gap between them is the same width all the way along.
enum CableMark: CaseIterable {
    case ready, pending, connected, interrupted, setup

    private static let radius: CGFloat = 6
    private static let weight: CGFloat = 4.7

    // How far each piece moves away from the joint; the other mirrors it.
    private var parting: NSSize {
        switch self {
        case .connected, .pending: return .zero
        case .ready, .setup: return NSSize(width: 2, height: 0)
        case .interrupted: return NSSize(width: 2, height: 3.2)
        }
    }

    private static func piece(center: NSPoint, from start: CGFloat) {
        let arc = NSBezierPath()
        arc.appendArc(withCenter: center, radius: radius, startAngle: start, endAngle: start + 90)
        arc.lineWidth = weight
        arc.lineCapStyle = .round
        arc.stroke()
    }

    // Shared by the status item, the Finder icon and larger panel artwork.
    // The first colour is the Mac's piece, the second the phone's.
    func draw(cable: NSColor, signal: NSColor) {
        let gap = parting
        cable.setStroke()
        Self.piece(center: NSPoint(x: 10.5 - gap.width, y: 6 + gap.height), from: 90)
        // A piece that has not arrived yet is present, but faint.
        let waiting = self == .pending || self == .setup
        (waiting ? signal.withAlphaComponent(0.38) : signal).setStroke()
        Self.piece(center: NSPoint(x: 10.5 + gap.width, y: 12 - gap.height), from: 270)
    }

    func menuImage(label: String) -> NSImage {
        let image = NSImage(size: NSSize(width: 21, height: 18), flipped: false) { _ in
            self.draw(cable: .black, signal: .black)
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = label
        return image
    }

    func badge(size: CGFloat) -> NSImage {
        NSImage(size: NSSize(width: size, height: size), flipped: false) { area in
            NSColor(srgbRed: 0, green: 0.40, blue: 1, alpha: 1).setFill()
            NSBezierPath(roundedRect: area, xRadius: size * 0.225, yRadius: size * 0.225).fill()
            NSGraphicsContext.saveGraphicsState()
            let t = NSAffineTransform()
            t.translateX(by: size * 0.08, yBy: size * 0.14)
            t.scale(by: size / 25)
            t.concat()
            self.draw(cable: .white, signal: .white)
            NSGraphicsContext.restoreGraphicsState()
            return true
        }
    }
}

#if ICON_BUILD || PREVIEW
extension NSImage {
    @MainActor func png(_ url: URL, pixels: Int, height: Int? = nil) throws {
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: height ?? pixels,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        bitmap.size = size
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
        draw(in: NSRect(origin: .zero, size: size))
        NSGraphicsContext.restoreGraphicsState()
        try bitmap.representation(using: .png, properties: [:])!.write(to: url)
    }
}
#endif

#if ICON_BUILD
@main
struct IconBuild {
    @MainActor static func main() throws {
        let out = URL(fileURLWithPath: CommandLine.arguments[1])
        let icon = NSImage(size: NSSize(width: 1024, height: 1024), flipped: false) { _ in
            CableMark.connected.badge(size: 824).draw(at: NSPoint(x: 100, y: 100), from: .zero, operation: .sourceOver, fraction: 1)
            return true
        }
        for points in [16, 32, 128, 256, 512] {
            for scale in [1, 2] {
                let name = "icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"
                try icon.png(out.appendingPathComponent(name), pixels: points * scale)
            }
        }
    }
}
#endif
