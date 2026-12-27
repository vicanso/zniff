import Darwin
import Foundation

let zniffAppGroupID = "group.dev.zniff.app"
let zniffRingUpdatedNotificationName = "dev.zniff.app.ringUpdated"

final class CompletionBox<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var handler: ((Value) -> Void)?

    init(_ handler: @escaping (Value) -> Void) {
        self.handler = handler
    }

    func call(_ value: Value) {
        lock.lock()
        let fn = handler
        handler = nil
        lock.unlock()
        fn?(value)
    }
}

enum TunnelControlError: LocalizedError {
    case invalidConfiguration(String)
    case engineCreationFailed(String)
    case engineCallFailed(String, Int32)

    var errorDescription: String? {
        switch self {
        case .invalidConfiguration(let detail):
            return "Invalid zniff tunnel configuration: \(detail)"
        case .engineCreationFailed(let detail):
            return "Failed to create zniff-tun engine: \(detail)"
        case .engineCallFailed(let fn, let code):
            return "\(fn) failed with status \(code)"
        }
    }
}

struct TunRuleGroupPayload: Codable {
    let name: String
    let enabled: Bool
    let rules: String
}

struct TunCaptureModePayload: Codable {
    let mode: String
    let endpoint: String?
    let token: String?
    let device_label: String?
    let auth_mode: String?

    init(from providerConfig: [String: Any], fallbackLabel: String) throws {
        let rawMode = (providerConfig["mode"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? "local_mitm"
        let bridge = providerConfig["bridge"] as? [String: Any]

        if rawMode == "desktop_bridge" {
            let endpoint = ((bridge?["endpoint_url"] as? String)
                ?? (bridge?["endpoint"] as? String)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let token = ((bridge?["device_token"] as? String)
                ?? (bridge?["token"] as? String)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !endpoint.isEmpty, !token.isEmpty else {
                throw TunnelControlError.invalidConfiguration(
                    "desktop_bridge mode requires non-empty endpoint and token"
                )
            }
            let desktopName = (bridge?["desktop_name"] as? String) ?? ""
            let customLabel = (bridge?["device_label"] as? String) ?? ""
            let label: String
            if !customLabel.isEmpty {
                label = customLabel
            } else if !desktopName.isEmpty {
                label = "\(fallbackLabel) · \(desktopName)"
            } else {
                label = fallbackLabel
            }

            self.mode = "desktop_bridge"
            self.endpoint = endpoint
            self.token = token
            self.device_label = label
            self.auth_mode = (bridge?["auth_mode"] as? String) ?? "bearer"
        } else if rawMode == "local_mitm" {
            self.mode = "local_mitm"
            self.endpoint = nil
            self.token = nil
            self.device_label = nil
            self.auth_mode = nil
        } else {
            throw TunnelControlError.invalidConfiguration("unsupported mode: \(rawMode)")
        }
    }
}

struct TunDnsConfigPayload: Codable {
    let mode: String
    let ttl_secs: UInt32
    let max_entries: Int
    let drop_quic_on_fakedns: Bool
}

struct TunMemoryThresholdsPayload: Codable {
    let rss_high_bytes: UInt64
    let rss_low_bytes: UInt64
    let min_available_bytes: UInt64
    let recover_available_bytes: UInt64
    let max_tcp_flows: Int
    let max_udp_sessions: Int
}

struct TunConfigPayload: Codable {
    let ca_dir: String
    let ring_dir: String
    let mode: TunCaptureModePayload
    let client_label: String
    let mtu: Int
    let rules_text: String
    let rule_groups: [TunRuleGroupPayload]
    let rules_enabled: Bool
    let bypass_text: String
    let allow_hosts_text: String
    let dns: TunDnsConfigPayload
    let memory: TunMemoryThresholdsPayload
    let worker_threads: Int
}

struct TunRulesReloadPayload: Codable {
    let rules_text: String?
    let rule_groups: [TunRuleGroupPayload]?
    let rules_enabled: Bool?
    let bypass_text: String?
    let allow_hosts_text: String?
}

/// Thread-safe owner for the C-ABI `ZniffTunHandle` pointer across packet I/O, IPC, and teardown.
final class TunEngineBox: @unchecked Sendable {
    private let lock = NSLock()
    private var handle: OpaquePointer?
    private var active = false

    func installPending(_ newHandle: OpaquePointer) {
        lock.lock()
        if let previous = handle {
            active = false
            handle = nil
            lock.unlock()
            zniff_tun_set_packet_callback(previous, nil, nil)
            zniff_tun_stop(previous)
            zniff_tun_destroy(previous)
            lock.lock()
        }
        handle = newHandle
        active = false
        lock.unlock()
    }

    func activatePending(callback: ZniffTunPacketCallback, context: UnsafeMutableRawPointer) -> Int32? {
        lock.lock()
        guard let handle else {
            lock.unlock()
            return nil
        }
        let cbRc = zniff_tun_set_packet_callback(handle, callback, context)
        guard cbRc == Int32(ZNIFF_TUN_OK.rawValue) else {
            self.handle = nil
            lock.unlock()
            zniff_tun_destroy(handle)
            return cbRc
        }
        let startRc = zniff_tun_start(handle)
        guard startRc == Int32(ZNIFF_TUN_OK.rawValue) else {
            zniff_tun_set_packet_callback(handle, nil, nil)
            self.handle = nil
            lock.unlock()
            zniff_tun_destroy(handle)
            return startRc
        }
        active = true
        lock.unlock()
        return Int32(ZNIFF_TUN_OK.rawValue)
    }

    func withHandle<T>(_ body: (OpaquePointer?) -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body(active ? handle : nil)
    }

    func isActive() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return active && handle != nil
    }

    func takeForTeardown() -> OpaquePointer? {
        lock.lock()
        active = false
        let raw = handle
        handle = nil
        lock.unlock()
        return raw
    }
}

final class TunnelMonitorState: @unchecked Sendable {
    private let lock = NSLock()
    private var memoryTimer: DispatchSourceTimer?
    private var memoryPressureSource: DispatchSourceMemoryPressure?
    private var lastNotifiedRingBytes: UInt64 = 0
    private var lastNotifiedRingEpoch: UInt64 = 0
    private var lastNotifiedFlowTotal: UInt64 = 0
    private var lastPressureActive = false

    func replaceSources(timer: DispatchSourceTimer, pressure: DispatchSourceMemoryPressure) {
        lock.lock()
        let oldTimer = memoryTimer
        let oldPressure = memoryPressureSource
        memoryTimer = timer
        memoryPressureSource = pressure
        lock.unlock()

        oldTimer?.cancel()
        oldPressure?.cancel()
    }

    func stop() {
        lock.lock()
        let oldTimer = memoryTimer
        let oldPressure = memoryPressureSource
        memoryTimer = nil
        memoryPressureSource = nil
        lock.unlock()

        oldTimer?.cancel()
        oldPressure?.cancel()
    }

    func updatePressure(_ active: Bool) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        let changed = active != lastPressureActive
        lastPressureActive = active
        return changed
    }

    func shouldNotifyRing(totalBytes: UInt64, epoch: UInt64, flowTotal: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if totalBytes != lastNotifiedRingBytes || epoch != lastNotifiedRingEpoch || flowTotal != lastNotifiedFlowTotal {
            lastNotifiedRingBytes = totalBytes
            lastNotifiedRingEpoch = epoch
            lastNotifiedFlowTotal = flowTotal
            return true
        }
        return false
    }
}
