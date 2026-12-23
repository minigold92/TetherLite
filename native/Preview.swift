import AppKit

@MainActor func preview(at out: URL) throws {
    let language = korean ? "ko" : "en"
    let panel = Panel()
    var meter = TransferMeter()
    precondition(meter.update(.init(time: 0, received: .max - 99, sent: 2)) == nil)
    let rates = meter.update(.init(time: 2, received: 1900, sent: 82))
    precondition(rates?.down == "1 KB/s" && rates?.up == "40 B/s")
    precondition(meter.update(nil) == nil)
    precondition(meter.update(.init(time: 3, received: 15000, sent: 600)) == nil)
    var stream = SessionEvents()
    let active = stream.consume("UP utun8 · 04e8:6864")!
    let vpn = stream.consume("VPN utun8 · 04e8:6864")!
    _ = stream.consume("LINK_LOST")
    let dropped = stream.end(requested: false, released: true)
    precondition(dropped == .interrupted && dropped.mark == .interrupted)
    precondition(stream.end(requested: true, released: true) == .idle)
    precondition(stream.end(requested: true, released: false) == .recovery)
    precondition(dropped.hint.contains("TetherLite") && dropped.hint.contains(dropped.detail))
    var change = SessionEvents()
    _ = change.consume("UPDATE")
    precondition(change.end(requested: false, released: true) == .refresh)
    let states: [(String, Phase)] = [
        ("idle", .idle), ("negotiating", .negotiating), ("routing", .routing), ("active", active),
        ("vpn", vpn), ("stopping", .stopping), ("lost", dropped), ("setup", .setup),
        ("install", .managing(true)), ("remove", .managing(false)), ("update", .refresh), ("recovery", .recovery),
        ("error", .failed(text("기존 VPN이 인터넷 경로를 사용 중입니다. VPN 설정은 변경하지 않았습니다. USB를 먼저 연결하세요.", "A VPN already owns the internet route. TetherLite left it unchanged. Connect USB first.")))
    ]
    for (theme, style) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
        let appearance = NSAppearance(named: style)!
        let view = panel.view
        view.appearance = appearance
        view.wantsLayer = true
        for (name, phase) in states {
            panel.update(phase, installed: !["setup", "install"].contains(name))
            if phase.mark == .connected { panel.updateRate(down: "4.86 MB/s", up: "825 KB/s") }
            view.layoutSubtreeIfNeeded()
            precondition(panel.action.isEnabled != ["stopping", "install", "remove"].contains(name))
            precondition(panel.remove.isHidden != ["idle", "lost", "update", "error"].contains(name))
            // Compare siblings in a single coordinate space, even inside stacks.
            func bounds(_ item: NSView) -> NSRect { item.convert(item.bounds, to: view) }
            let title = bounds(panel.heading)
            let body = bounds(panel.detail)
            precondition(!body.intersects(title) && !body.intersects(bounds(panel.action)))
            precondition(view.bounds.contains(body) && view.bounds.contains(title))
            precondition(panel.heading.intrinsicContentSize.width <= title.width + 1)
            precondition(!bounds(panel.action).intersects(bounds(panel.quit)))
            if !panel.remove.isHidden { precondition(!body.intersects(bounds(panel.remove))) }
            let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds)!
            appearance.performAsCurrentDrawingAppearance {
                view.layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
                view.cacheDisplay(in: view.bounds, to: rep)
            }
            let url = out.appendingPathComponent("\(language)-\(theme)-\(name).png")
            try rep.representation(using: .png, properties: [:])!.write(to: url)
        }
    }
    try CableMark.connected.badge(size: 128).png(out.appendingPathComponent("badge.png"), pixels: 256)
    // Use the shipping 21×18 template at both backing scales, not a redrawn logo.
    let marks: [Phase] = [.idle, .routing, active, dropped, .setup]
    let strip = NSImage(size: NSSize(width: 200, height: 64), flipped: false) { _ in
        for (row, bg, fg) in [(CGFloat(32), NSColor.white, NSColor.black), (0, .black, .white)] {
            bg.setFill()
            NSRect(x: 0, y: row, width: 200, height: 32).fill()
            for (index, phase) in marks.enumerated() {
                let icon = phase.mark.menuImage(label: phase.hint)
                precondition(icon.isTemplate)
                let bounds = NSRect(x: 10 + CGFloat(index) * 40, y: row + 7, width: 21, height: 18)
                let mask = NSImage(size: icon.size, flipped: false) { rect in
                    icon.draw(in: rect)
                    fg.setFill()
                    rect.fill(using: .sourceIn)
                    return true
                }
                mask.draw(in: bounds)
            }
        }
        return true
    }
    for scale in [1, 2] {
        try strip.png(out.appendingPathComponent("marks-\(scale)x.png"), pixels: 200 * scale, height: 64 * scale)
    }
    print("\(language): \(states.count) states × 2 appearances; menu glyphs @1x and @2x")
}
