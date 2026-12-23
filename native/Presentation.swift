import AppKit

// The menu and its child process must agree on the language even when Finder
// launches the app without a terminal locale.
let korean = (Locale.preferredLanguages.first ?? "en").hasPrefix("ko")
func text(_ ko: String, _ en: String) -> String { korean ? ko : en }

enum Phase: Equatable {
    case setup, refresh, managing(Bool), idle, negotiating, routing, active(String), stopping
    case interrupted, failed(String), recovery

    var mark: CableMark {
        switch self {
        case .idle: return .ready
        case .active: return .connected
        case .setup, .refresh: return .setup
        case .interrupted, .failed, .recovery: return .interrupted
        default: return .pending
        }
    }

    var title: String {
        switch self {
        case .setup: return text("처음 한 번만 승인", "One-time setup")
        case .refresh: return text("헬퍼 갱신 필요", "Helper update needed")
        case .managing(let install): return install ? text("헬퍼 등록 중", "Registering helper") : text("헬퍼 제거 중", "Removing helper")
        case .idle: return text("연결 대기 중", "Not connected")
        case .negotiating: return text("Android 확인 중", "Checking your phone")
        case .routing: return text("USB 경로 확인 중", "Checking the USB route")
        case .active: return text("USB 연결됨", "USB connected")
        case .stopping: return text("연결 해제 중", "Disconnecting")
        case .interrupted: return text("USB 연결이 끊겼습니다", "USB disconnected")
        case .failed: return text("연결을 확인하세요", "Connection needs attention")
        case .recovery: return text("경로 해제 확인 필요", "Check network recovery")
        }
    }

    var action: String {
        switch self {
        case .setup: return text("헬퍼 등록…", "Register helper…")
        case .refresh: return text("헬퍼 갱신…", "Update helper…")
        case .managing: return text("승인 대기 중", "Awaiting approval")
        case .idle: return text("Mac 전체 연결", "Connect Mac")
        case .negotiating, .routing: return text("연결 취소", "Cancel")
        case .active: return text("연결 해제", "Disconnect")
        case .stopping: return text("해제 중…", "Disconnecting…")
        case .failed, .interrupted: return text("다시 연결", "Reconnect")
        case .recovery: return text("상태 다시 확인", "Check again")
        }
    }

    var detail: String {
        switch self {
        case .setup: return text("이 Mac에 네트워크 헬퍼를 등록합니다. 연결할 때만 실행되며 메뉴에서 제거할 수 있습니다.", "Register a network helper on this Mac. It runs on demand. You can remove it from this menu.")
        case .refresh: return text("등록된 헬퍼와 앱 버전이 다릅니다. 이 빌드를 사용하려면 다시 승인하세요.", "The registered helper doesn’t match this build. Approve the update to connect.")
        case .managing: return text("macOS 승인 창을 확인하세요. 관리자 암호는 저장하지 않습니다.", "Use the macOS approval dialog. TetherLite never stores your password.")
        case .idle: return text("신뢰하는 폰 한 대를 USB로 연결한 뒤 폰에서 USB 테더링을 켜세요.", "Connect one trusted Android phone with a data cable and turn on USB tethering.")
        case .negotiating: return text("폰에서 네트워크 주소를 받고 있습니다.", "Waiting for a network address from your phone.")
        case .routing: return text("이번 연결에만 사용할 IPv4 경로와 DNS를 확인하고 있습니다.", "Checking the temporary IPv4 route and DNS for this connection.")
        case .active(let name): return text("USB 경로: \(name)\n인터넷·VPN 연결은 별도로 확인하세요.", "USB route: \(name)\nCheck internet and VPN access separately.")
        case .stopping: return text("임시 네트워크 설정이 해제됐는지 확인하고 있습니다.", "Checking that the temporary network settings are gone.")
        case .interrupted: return text("케이블을 다시 꽂고 폰에서 USB 테더링을 켜세요. 임시 네트워크 설정은 해제됐습니다.", "Reconnect the cable and enable USB tethering on your phone. Temporary settings are cleared.")
        case .failed(let reason): return reason
        case .recovery: return text("임시 네트워크 설정 해제를 확인하지 못했습니다. 다른 TetherLite 연결을 종료한 뒤 다시 확인하세요.", "Temporary settings may still be active. Close other TetherLite sessions, then check again.")
        }
    }

    var hint: String {
        switch self {
        case .active(let path): return "TetherLite · \(title) · \(path)"
        case .failed, .interrupted, .recovery: return "TetherLite · \(title)\n\(detail)"
        default: return "TetherLite · \(title)"
        }
    }
}

@MainActor
final class Panel: NSViewController {
    static let size = NSSize(width: 300, height: 144)
    let heading = NSTextField(labelWithString: "")
    let detail = NSTextField(wrappingLabelWithString: "")
    let action = NSButton(title: "", target: nil, action: nil)
    let quit = NSButton(title: text("종료", "Quit"), target: nil, action: nil)
    let remove = NSButton(title: text("헬퍼 제거…", "Remove helper…"), target: nil, action: nil)
    private let icon = NSImageView()
    private let downRate = NSTextField(labelWithString: "—")
    private let upRate = NSTextField(labelWithString: "—")
    private let downArrow = NSImageView()
    private let upArrow = NSImageView()

    private static func adaptive(light: NSColor, dark: NSColor) -> NSColor {
        NSColor(name: nil) { $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light }
    }
    private static let linked = adaptive(
        light: NSColor(srgbRed: 0, green: 0.38, blue: 0.84, alpha: 1),
        dark: NSColor(srgbRed: 0.38, green: 0.7, blue: 1, alpha: 1))
    private static let broken = adaptive(
        light: NSColor(srgbRed: 0.72, green: 0.3, blue: 0, alpha: 1),
        dark: NSColor(srgbRed: 1, green: 0.67, blue: 0.32, alpha: 1))

    override func loadView() {
        let root = NSView(frame: NSRect(origin: .zero, size: Self.size))
        view = root

        icon.imageScaling = .scaleProportionallyDown
        icon.setAccessibilityElement(false)
        let brand = NSTextField(labelWithString: "TetherLite")
        brand.font = .systemFont(ofSize: 13, weight: .semibold)
        brand.toolTip = text("IPv4 전용 · VPN 설정 유지", "IPv4 only · VPN unchanged")
        heading.font = .systemFont(ofSize: 13, weight: .medium)
        heading.alignment = .right
        heading.setContentCompressionResistancePriority(.required, for: .horizontal)

        detail.font = .systemFont(ofSize: 12)
        detail.lineBreakMode = .byWordWrapping
        detail.cell?.wraps = true
        detail.cell?.usesSingleLineMode = false
        detail.cell?.truncatesLastVisibleLine = true
        detail.preferredMaxLayoutWidth = Self.size.width - 32

        let weight = NSImage.SymbolConfiguration(pointSize: 11, weight: .semibold)
        for (view, symbol) in [(downArrow, "arrow.down"), (upArrow, "arrow.up")] {
            view.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)?.withSymbolConfiguration(weight)
            view.contentTintColor = .secondaryLabelColor
            view.setAccessibilityElement(false)
        }
        // 숫자 폭을 고정해 속도가 바뀌어도 글자가 흔들리지 않는다.
        for value in [downRate, upRate] {
            value.font = .monospacedDigitSystemFont(ofSize: 15, weight: .medium)
            value.lineBreakMode = .byTruncatingTail
        }

        action.bezelStyle = .rounded
        action.controlSize = .regular
        for button in [quit, remove] {
            button.isBordered = false
            button.font = .systemFont(ofSize: 11)
            button.contentTintColor = .secondaryLabelColor
        }
        quit.keyEquivalent = "q"
        quit.keyEquivalentModifierMask = .command

        let items: [NSView] = [
            icon, brand, heading, detail, downArrow, downRate, upArrow, upRate, action, quit, remove
        ]
        for item in items {
            item.translatesAutoresizingMaskIntoConstraints = false
            root.addSubview(item)
        }
        let left = root.leadingAnchor, right = root.trailingAnchor, top = root.topAnchor
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: left, constant: 16),
            icon.topAnchor.constraint(equalTo: top, constant: 14),
            icon.widthAnchor.constraint(equalToConstant: 20),
            icon.heightAnchor.constraint(equalToConstant: 20),
            brand.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 7),
            brand.centerYAnchor.constraint(equalTo: icon.centerYAnchor),
            heading.leadingAnchor.constraint(greaterThanOrEqualTo: brand.trailingAnchor, constant: 8),
            heading.trailingAnchor.constraint(equalTo: right, constant: -16),
            heading.centerYAnchor.constraint(equalTo: icon.centerYAnchor),

            detail.leadingAnchor.constraint(equalTo: left, constant: 16),
            detail.trailingAnchor.constraint(equalTo: right, constant: -16),
            detail.topAnchor.constraint(equalTo: top, constant: 43),
            detail.bottomAnchor.constraint(lessThanOrEqualTo: action.topAnchor, constant: -4),

            downArrow.leadingAnchor.constraint(equalTo: detail.leadingAnchor),
            downArrow.widthAnchor.constraint(equalToConstant: 12),
            downArrow.centerYAnchor.constraint(equalTo: downRate.centerYAnchor),
            downRate.leadingAnchor.constraint(equalTo: downArrow.trailingAnchor, constant: 5),
            downRate.trailingAnchor.constraint(equalTo: root.centerXAnchor, constant: -6),
            downRate.topAnchor.constraint(equalTo: top, constant: 66),
            upArrow.leadingAnchor.constraint(equalTo: root.centerXAnchor, constant: 6),
            upArrow.widthAnchor.constraint(equalToConstant: 12),
            upArrow.centerYAnchor.constraint(equalTo: upRate.centerYAnchor),
            upRate.leadingAnchor.constraint(equalTo: upArrow.trailingAnchor, constant: 5),
            upRate.trailingAnchor.constraint(equalTo: detail.trailingAnchor),
            upRate.topAnchor.constraint(equalTo: downRate.topAnchor),

            action.trailingAnchor.constraint(equalTo: detail.trailingAnchor),
            action.bottomAnchor.constraint(equalTo: root.bottomAnchor, constant: -14),
            quit.leadingAnchor.constraint(equalTo: detail.leadingAnchor),
            quit.centerYAnchor.constraint(equalTo: action.centerYAnchor),
            quit.heightAnchor.constraint(equalToConstant: 20),
            remove.leadingAnchor.constraint(equalTo: quit.trailingAnchor, constant: 14),
            remove.centerYAnchor.constraint(equalTo: action.centerYAnchor),
            remove.heightAnchor.constraint(equalToConstant: 20),
            remove.trailingAnchor.constraint(lessThanOrEqualTo: action.leadingAnchor, constant: -8)
        ])
    }

    private func word(_ phase: Phase) -> String {
        switch phase {
        case .setup: return text("미등록", "Setup")
        case .refresh: return text("갱신 필요", "Update")
        case .managing(let install): return install ? text("등록 중", "Registering") : text("제거 중", "Removing")
        case .idle: return text("대기", "Ready")
        case .negotiating, .routing: return text("연결 중", "Connecting")
        case .active: return text("연결됨", "Connected")
        case .stopping: return text("해제 중", "Disconnecting")
        case .interrupted: return text("끊김", "Disconnected")
        case .failed: return text("실패", "Failed")
        case .recovery: return text("확인 필요", "Check")
        }
    }

    // 화면에는 지금 필요한 말만 쓰고, 전체 설명은 툴팁에 남긴다.
    private func line(_ phase: Phase) -> String {
        switch phase {
        case .setup: return text("처음 한 번 헬퍼 등록이 필요합니다.", "Register the helper once to get started.")
        case .refresh: return text("이 버전에 맞게 헬퍼를 갱신하세요.", "Update the helper to match this version.")
        case .managing: return text("macOS 승인 창을 확인하세요.", "Respond to the macOS approval dialog.")
        case .idle: return text("폰을 USB로 연결하고 테더링을 켜세요.", "Plug in your phone and turn on USB tethering.")
        case .negotiating: return text("폰에서 주소를 받고 있습니다.", "Waiting for an address from your phone.")
        case .routing: return text("IPv4 경로와 DNS를 확인하고 있습니다.", "Checking the IPv4 route and DNS.")
        case .active(let path): return path
        case .stopping: return text("임시 설정 해제를 확인하고 있습니다.", "Checking that temporary settings are gone.")
        case .interrupted: return text("케이블을 다시 꽂고 테더링을 켜세요.", "Reconnect the cable and turn on tethering.")
        case .failed(let reason): return reason
        case .recovery: return text("임시 설정이 남아 있을 수 있습니다. 다른 TetherLite 연결을 종료하세요.", "Temporary settings may remain. Close other TetherLite sessions.")
        }
    }

    func updateRate(down: String, up: String) {
        downRate.stringValue = down
        upRate.stringValue = up
        downRate.setAccessibilityLabel(text("받는 속도 \(down)", "Download speed \(down)"))
        upRate.setAccessibilityLabel(text("보내는 속도 \(up)", "Upload speed \(up)"))
    }

    func update(_ phase: Phase, installed: Bool) {
        _ = view
        let connected = phase.mark == .connected
        let trouble = phase.mark == .interrupted
        icon.image = phase.mark.badge(size: 20)
        heading.stringValue = word(phase)
        heading.toolTip = phase.title
        heading.textColor = connected ? Self.linked : trouble ? Self.broken : .secondaryLabelColor
        detail.maximumNumberOfLines = connected ? 1 : 3
        detail.stringValue = line(phase)
        detail.textColor = trouble ? .labelColor : .secondaryLabelColor
        detail.toolTip = phase.detail
        detail.setAccessibilityHelp(phase.detail)

        let rates: [NSView] = [downArrow, downRate, upArrow, upRate]
        for item in rates { item.isHidden = !connected }
        if !connected { updateRate(down: "—", up: "—") }

        action.title = phase.action
        action.bezelColor = nil
        action.isEnabled = phase != .stopping
        quit.isEnabled = true
        remove.isHidden = true
        switch phase {
        case .managing:
            action.isEnabled = false
            quit.isEnabled = false
        case .failed, .idle, .interrupted, .setup, .refresh:
            action.bezelColor = .controlAccentColor
            remove.isHidden = !installed
            if !installed { action.title = Phase.setup.action }
        case .recovery:
            action.bezelColor = .controlAccentColor
        default: break
        }
    }
}
