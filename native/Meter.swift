import Darwin
import Foundation

// These are byte counters on our tunnel, not cellular signal strength, carrier
// billing or a speed test. Nothing leaves this Mac to refresh the menu.
struct TransferMeter {
    struct Sample {
        let time: TimeInterval
        let received: UInt32
        let sent: UInt32

        static func read(_ name: String) -> Sample? {
            var list: UnsafeMutablePointer<ifaddrs>?
            guard getifaddrs(&list) == 0, let head = list else { return nil }
            defer { freeifaddrs(head) }
            var cursor = list
            while let node = cursor {
                let item = node.pointee
                cursor = item.ifa_next
                guard let address = item.ifa_addr, Int32(address.pointee.sa_family) == AF_LINK,
                      let data = item.ifa_data, String(cString: item.ifa_name) == name else { continue }
                let link = data.loadUnaligned(as: if_data.self)
                return Sample(time: ProcessInfo.processInfo.systemUptime,
                              received: link.ifi_ibytes, sent: link.ifi_obytes)
            }
            return nil
        }
    }

    private var previous: Sample?

    mutating func update(_ next: Sample?) -> (down: String, up: String)? {
        defer { previous = next }
        guard let next, let previous else { return nil }
        let elapsed = next.time - previous.time
        guard elapsed > 0, elapsed < 5 else { return nil }
        // getifaddrs exposes wrapping 32-bit counters on Darwin.
        func rate(_ bytes: UInt32) -> String {
            let value = Double(bytes) / elapsed
            if value >= 1_000_000 { return String(format: "%.2f MB/s", value / 1_000_000) }
            if value >= 1000 { return String(format: "%.0f KB/s", value / 1000) }
            return String(format: "%.0f B/s", value)
        }
        return (rate(next.received &- previous.received), rate(next.sent &- previous.sent))
    }
}
