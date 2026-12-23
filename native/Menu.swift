import AppKit
import SystemConfiguration

// The USB worker emits a line protocol. A lost cable, a deliberate stop and
// a helper failure must not all look like the same generic warning.
struct SessionEvents {
    var updateRequired = false
    var interrupted = false
    var error: String?

    mutating func consume(_ line: String) -> Phase? {
        if line == "UPDATE" { updateRequired = true }
        if line == "LINK_LOST" { interrupted = true }
        if line == "ROUTING" { return .routing }
        if line.hasPrefix("UP utun") { return .active(String(line.dropFirst(3))) }
        if line.hasPrefix("VPN utun") {
            return .active(String(line.dropFirst(4)) + text(" · VPN 우선", " · VPN first"))
        }
        let prefix = "TetherLite: "
        if line.hasPrefix(prefix) { error = String(line.dropFirst(prefix.count)) }
        return nil
    }

    func end(requested: Bool, released: Bool) -> Phase {
        if !released { return .recovery }
        if requested { return .idle }
        if updateRequired { return .refresh }
        if interrupted { return .interrupted }
        return .failed(error ?? text("USB 엔진이 종료됐습니다. 폰의 테더링 상태를 확인한 뒤 다시 연결하세요.", "The USB worker stopped. Check tethering on your phone and reconnect."))
    }
}

@MainActor
final class Controller: NSObject, NSApplicationDelegate {
    private let status = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let panel = Panel()
    private let popover = NSPopover()
    private var process: Process?
    private var meter = TransferMeter()
    private var rateTimer: Timer?
    private var interfaceName: String?
    private var quitting = false
    private var installed: Bool {
        FileManager.default.fileExists(atPath: "/Library/LaunchDaemons/local.tetherlite.personal.session.plist") ||
        FileManager.default.fileExists(atPath: "/Library/PrivilegedHelperTools/local.tetherlite.personal.session")
    }
    private var resting: Phase { installed ? .idle : .setup }
    private var phase = Phase.idle {
        didSet {
            panel.update(phase, installed: installed)
            status.button?.image = phase.mark.menuImage(label: phase.hint)
            status.button?.toolTip = phase.hint
            status.button?.setAccessibilityLabel(phase.hint)
            resetMeter()
        }
    }

    private func resetMeter() {
        rateTimer?.invalidate()
        rateTimer = nil
        interfaceName = nil
        meter = TransferMeter()
        guard case .active(let path) = phase, let name = path.split(separator: " ").first else { return }
        interfaceName = String(name)
        refreshRate()
        let timer = Timer(timeInterval: 1, target: self, selector: #selector(refreshRate), userInfo: nil, repeats: true)
        timer.tolerance = 0.15
        RunLoop.main.add(timer, forMode: .common)
        rateTimer = timer
    }

    @objc private func refreshRate() {
        guard let interfaceName else { return }
        guard let rate = meter.update(.read(interfaceName)) else {
            panel.updateRate(down: "—", up: "—")
            status.button?.toolTip = phase.hint
            return
        }
        panel.updateRate(down: rate.down, up: rate.up)
        status.button?.toolTip = phase.hint + "\n" + text("수신 \(rate.down) · 송신 \(rate.up)", "Down \(rate.down) · Up \(rate.up)")
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        popover.contentViewController = panel
        popover.behavior = .transient
        popover.contentSize = Panel.size
        status.button?.target = self
        status.button?.action = #selector(toggle)
        panel.action.target = self
        panel.action.action = #selector(connectOrStop)
        panel.quit.target = NSApp
        panel.quit.action = #selector(NSApplication.terminate(_:))
        panel.remove.target = self
        panel.remove.action = #selector(removeHelper)
        phase = resting
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(sleeping),
            name: NSWorkspace.willSleepNotification, object: nil)
    }

    @objc private func sleeping() {
        if case .managing = phase { return }
        if process != nil { connectOrStop() }
    }

    @objc private func removeHelper() {
        guard installed, process == nil, phase != .stopping else { return }
        start("remove-helper")
    }

    @objc private func toggle() {
        guard let button = status.button else { return }
        if popover.isShown { popover.performClose(nil) }
        else {
            if phase == .idle || phase == .setup { phase = resting }
            popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        }
    }

    @objc private func connectOrStop() {
        guard phase != .stopping else { return }
        if case .managing = phase { return }
        if phase == .recovery {
            if Self.released() { phase = resting }
            return
        }
        if let process {
            phase = .stopping
            if process.isRunning { process.terminate() }
            return
        }
        start(installed && phase != .refresh ? "connect" : "install-helper")
    }

    private func start(_ operation: String) {
        guard Self.released() else { phase = .recovery; return }
        let setup = operation != "connect"
        guard let tool = Bundle.main.url(forAuxiliaryExecutable: "tetherlite") else {
            phase = .failed(text("USB 엔진이 없습니다. 앱을 다시 빌드하세요.", "The USB worker is missing. Rebuild the app."))
            return
        }
        let task = Process()
        let pipe = Pipe()
        task.executableURL = tool
        task.arguments = [operation]
        task.environment = ["PATH": "/usr/bin:/usr/sbin:/bin:/sbin", "TETHERLITE_PARENT": String(getpid()), "LANG": korean ? "ko_KR.UTF-8" : "en_US.UTF-8"]
        task.standardOutput = pipe
        task.standardError = pipe
        task.standardInput = FileHandle.nullDevice
        do { try task.run() }
        catch { phase = .failed(text("USB 엔진을 실행할 수 없습니다.", "The USB worker could not start.")); return }
        process = task
        phase = setup ? .managing(operation == "install-helper") : .negotiating
        Task { @MainActor in
            var events = SessionEvents()
            do {
                for try await line in pipe.fileHandleForReading.bytes.lines where phase != .stopping {
                    if let next = events.consume(line) { phase = next }
                }
            } catch {
                if task.isRunning { task.terminate() }
            }
            let requested = phase == .stopping
            phase = .stopping
            while task.isRunning { try? await Task.sleep(for: .milliseconds(50)) }
            process = nil
            if setup {
                let expected = operation == "install-helper"
                phase = task.terminationStatus == 0 && installed == expected ? resting : .failed(events.error ?? text("헬퍼 등록 상태를 확인하세요.", "Check the helper registration."))
            } else {
                var removed = false
                for _ in 0..<60 {
                    if Self.released() { removed = true; break }
                    try? await Task.sleep(for: .milliseconds(100))
                }
                phase = events.end(requested: requested, released: removed)
            }
            if quitting { NSApp.reply(toApplicationShouldTerminate: true) }
        }
    }

    private static func released() -> Bool {
        guard let store = SCDynamicStoreCreate(nil, "TetherLite status" as CFString, nil, nil) else { return false }
        return ["DNS", "IPv4"].allSatisfy { key in
            SCDynamicStoreCopyValue(store, "State:/Network/Service/TetherLite/\(key)" as CFString) == nil && SCError() == kSCStatusNoKey
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard process != nil || phase == .stopping else { return .terminateNow }
        quitting = true
        if case .managing = phase { return .terminateLater }
        connectOrStop()
        return .terminateLater
    }
}

@main
struct MenuApp {
    @MainActor static func main() throws {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        #if PREVIEW
        try preview(at: URL(fileURLWithPath: CommandLine.arguments[1]))
        #else
        let controller = Controller()
        app.delegate = controller
        withExtendedLifetime(controller) { app.run() }
        #endif
    }
}
