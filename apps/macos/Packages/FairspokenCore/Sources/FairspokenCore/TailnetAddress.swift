import Darwin
import Foundation

/// This computer's Tailscale address, read from its network interfaces. Tailscale gives each
/// device an IPv4 address in 100.64.0.0/10, the shared address space that it uses for tailnets.
public enum TailnetAddress {
    /// The first Tailscale IPv4 address on an interface that is up, or nil when Tailscale isn't
    /// connected.
    public static func current() -> String? {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return nil }
        defer { freeifaddrs(first) }
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        while let entry = cursor {
            defer { cursor = entry.pointee.ifa_next }
            let flags = Int32(entry.pointee.ifa_flags)
            guard let addr = entry.pointee.ifa_addr, addr.pointee.sa_family == UInt8(AF_INET),
                  flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0 else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            guard getnameinfo(addr, socklen_t(addr.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0
            else { continue }
            let address = String(cString: host)
            if isTailnet(address) { return address }
        }
        return nil
    }

    /// True for an IPv4 address in 100.64.0.0/10.
    public static func isTailnet(_ address: String) -> Bool {
        let parts = address.split(separator: ".", omittingEmptySubsequences: false).compactMap { Int($0) }
        return parts.count == 4 && parts[0] == 100 && (64...127).contains(parts[1])
    }
}
