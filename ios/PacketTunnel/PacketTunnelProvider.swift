import Darwin
import Foundation
import NetworkExtension
import os

/// Packet tunnel extension bridging iOS `NEPacketTunnelFlow` to Rust `zniff-tun`.
final class PacketTunnelProvider: NEPacketTunnelProvider, @unchecked Sendable {
    private let logger = Logger(subsystem: "dev.zniff.app.tunnel", category: "PacketTunnel")
    private let controlQueue = DispatchQueue(label: "dev.zniff.app.tunnel.control")
    private let engineBox = TunEngineBox()
    private let monitorState = TunnelMonitorState()
    private let idleTracker = IdleMonitorTracker()

    override func startTunnel(
        options: [String: NSObject]?,
        completionHandler: @escaping (Error?) -> Void
    ) {
        let providerConfig = mergeConfiguration(options: options)
        let mtu = 1500
        let modePayload: TunCaptureModePayload
        let configJSON: String
        do {
            modePayload = try TunCaptureModePayload(from: providerConfig, fallbackLabel: "iOS")
            let paths = try resolveSharedPaths(from: providerConfig)
            configJSON = try buildTunConfigJSON(
                providerConfig: providerConfig,
                paths: paths,
                mode: modePayload,
                mtu: mtu
            )
        } catch {
            logger.error("Failed preparing tunnel configuration: \(error.localizedDescription, privacy: .public)")
            completionHandler(error)
            return
        }

        guard let createdHandle = configJSON.withCString({ zniff_tun_create($0) }) else {
            let errText = readLastEngineError()
            logger.error("zniff_tun_create failed: \(errText, privacy: .public)")
            completionHandler(TunnelControlError.engineCreationFailed(errText))
            return
        }
        engineBox.installPending(createdHandle)

        let bridgeHostIP = extractBridgeHostIP(from: modePayload.endpoint)
        let completion = CompletionBox(completionHandler)
        let settings = buildNetworkSettings(mtu: mtu, bridgeHostIP: bridgeHostIP)
        setTunnelNetworkSettings(settings) { [weak self] settingsError in
            guard let self else {
                completion.call(nil)
                return
            }
            self.activateEngineAfterSettings(
                settingsError: settingsError,
                modeName: modePayload.mode,
                completion: completion
            )
        }
    }

    private func buildTunConfigJSON(
        providerConfig: [String: Any],
        paths: (caDir: URL, ringDir: URL),
        mode: TunCaptureModePayload,
        mtu: Int
    ) throws -> String {
        let dnsMode = (providerConfig["dns_mode"] as? String) ?? "fake_dns"
        let dropQuic = (providerConfig["drop_quic_on_fakedns"] as? Bool) ?? true
        let rulesText = (providerConfig["rules_text"] as? String) ?? ""
        let bypassText = (providerConfig["bypass_text"] as? String) ?? ""
        let allowHosts = (providerConfig["allow_hosts"] as? String) ?? ""
        let ruleGroups = parseRuleGroups(from: providerConfig["rule_groups"] ?? providerConfig["groups"])

        let tunConfig = TunConfigPayload(
            ca_dir: paths.caDir.path,
            ring_dir: paths.ringDir.path,
            mode: mode,
            client_label: "iOS",
            mtu: mtu,
            rules_text: rulesText,
            rule_groups: ruleGroups,
            rules_enabled: true,
            bypass_text: bypassText,
            allow_hosts_text: allowHosts,
            dns: TunDnsConfigPayload(
                mode: dnsMode,
                ttl_secs: 5,
                max_entries: 4096,
                drop_quic_on_fakedns: dropQuic
            ),
            memory: TunMemoryThresholdsPayload(
                rss_high_bytes: 36 * 1024 * 1024,
                rss_low_bytes: 28 * 1024 * 1024,
                min_available_bytes: 10 * 1024 * 1024,
                recover_available_bytes: 15 * 1024 * 1024,
                max_tcp_flows: 256,
                max_udp_sessions: 256
            ),
            worker_threads: 1
        )
        let encoded = try JSONEncoder().encode(tunConfig)
        guard let text = String(data: encoded, encoding: .utf8) else {
            throw TunnelControlError.invalidConfiguration("UTF-8 encoding failed")
        }
        return text
    }

    private func activateEngineAfterSettings(
        settingsError: Error?,
        modeName: String,
        completion: CompletionBox<Error?>
    ) {
        if let settingsError {
            if let pending = engineBox.takeForTeardown() {
                zniff_tun_destroy(pending)
            }
            logger.error("setTunnelNetworkSettings failed: \(settingsError.localizedDescription, privacy: .public)")
            completion.call(settingsError)
            return
        }

        let ctx = Unmanaged.passUnretained(self).toOpaque()
        let startRc = engineBox.activatePending(callback: Self.outboundPacketCallback, context: ctx)
        guard startRc == Int32(ZNIFF_TUN_OK.rawValue) else {
            let errText = readLastEngineError()
            logger.error("zniff_tun_start failed: \(errText, privacy: .public)")
            completion.call(
                TunnelControlError.engineCallFailed("zniff_tun_start", startRc ?? Int32(ZNIFF_TUN_ERR_NULL.rawValue))
            )
            return
        }

        startMemoryAndRingMonitor()
        readNextPacketBatch()
        logger.notice("PacketTunnel started (mode=\(modeName, privacy: .public))")
        completion.call(nil)
    }

    override func stopTunnel(
        with reason: NEProviderStopReason,
        completionHandler: @escaping () -> Void
    ) {
        logger.notice("Stopping PacketTunnel (reason=\(reason.rawValue))")
        stopMonitors()

        if let raw = engineBox.takeForTeardown() {
            zniff_tun_set_packet_callback(raw, nil, nil)
            zniff_tun_stop(raw)
            zniff_tun_destroy(raw)
        }
        completionHandler()
    }

    override func handleAppMessage(
        _ messageData: Data,
        completionHandler: ((Data?) -> Void)?
    ) {
        guard
            let json = try? JSONSerialization.jsonObject(with: messageData) as? [String: Any],
            let action = json["action"] as? String
        else {
            completionHandler?(encodeJSON(["ok": false, "error": "Invalid IPC envelope"]))
            return
        }

        let payload = (json["payload"] as? [String: Any]) ?? [:]
        switch action {
        case "reload_rules":
            completionHandler?(encodeJSON(handleReloadRules(payload)))
        case "set_mode":
            completionHandler?(encodeJSON(handleSetMode(payload)))
        case "clear_ring":
            completionHandler?(encodeJSON(handleClearRing()))
        case "stats":
            completionHandler?(encodeJSON(handleStats()))
        default:
            completionHandler?(encodeJSON(["ok": false, "error": "Unknown tunnel action: \(action)"]))
        }
    }

    // MARK: - Packet Pumping

    private static let ipv4ProtocolNumber = NSNumber(value: AF_INET)
    private static let ipv6ProtocolNumber = NSNumber(value: AF_INET6)

    private static let outboundPacketCallback: ZniffTunPacketCallback = { ctx, data, len in
        guard let ctx, let data, len > 0 else { return }
        let firstByte = data.pointee
        let version = firstByte >> 4
        let protoNumber: NSNumber
        switch version {
        case 4:
            protoNumber = ipv4ProtocolNumber
        case 6:
            protoNumber = ipv6ProtocolNumber
        default:
            return
        }
        autoreleasepool {
            let provider = Unmanaged<PacketTunnelProvider>.fromOpaque(ctx).takeUnretainedValue()
            let packet = Data(bytes: data, count: len)
            provider.packetFlow.writePackets([packet], withProtocols: [protoNumber])
        }
    }

    private func readNextPacketBatch() {
        guard engineBox.isActive() else { return }
        packetFlow.readPackets { [weak self] packets, _ in
            guard let self, self.engineBox.isActive() else { return }
            self.engineBox.withHandle { handle in
                guard let handle else { return }
                for packet in packets where !packet.isEmpty {
                    packet.withUnsafeBytes { rawBuf in
                        guard let base = rawBuf.bindMemory(to: UInt8.self).baseAddress else { return }
                        _ = zniff_tun_push_packet(handle, base, rawBuf.count)
                    }
                }
            }
            self.readNextPacketBatch()
        }
    }

    // MARK: - IPC Handlers

    private func handleReloadRules(_ payload: [String: Any]) -> [String: Any] {
        let reloadPayload = TunRulesReloadPayload(
            rules_text: payload["rules_text"] as? String,
            rule_groups: parseRuleGroups(from: payload["rule_groups"] ?? payload["groups"]),
            rules_enabled: payload["rules_enabled"] as? Bool,
            bypass_text: payload["bypass_text"] as? String,
            allow_hosts_text: (payload["allow_hosts_text"] as? String) ?? (payload["allow_hosts"] as? String)
        )
        guard
            let encoded = try? JSONEncoder().encode(reloadPayload),
            let jsonString = String(data: encoded, encoding: .utf8)
        else {
            return ["ok": false, "error": "Failed to encode RulesReloadPayload"]
        }

        let rc = engineBox.withHandle { handle -> Int32 in
            guard let handle else { return Int32(ZNIFF_TUN_ERR_NULL.rawValue) }
            return jsonString.withCString { zniff_tun_reload_rules(handle, $0) }
        }
        if rc == Int32(ZNIFF_TUN_OK.rawValue) {
            return ["ok": true]
        }
        return ["ok": false, "error": readLastEngineError(), "code": rc]
    }

    private func handleSetMode(_ payload: [String: Any]) -> [String: Any] {
        let modePayload: TunCaptureModePayload
        do {
            modePayload = try TunCaptureModePayload(from: payload, fallbackLabel: "iOS")
        } catch {
            return ["ok": false, "error": error.localizedDescription]
        }
        guard
            let encoded = try? JSONEncoder().encode(modePayload),
            let jsonString = String(data: encoded, encoding: .utf8)
        else {
            return ["ok": false, "error": "Failed to encode CaptureMode"]
        }

        let rc = engineBox.withHandle { handle -> Int32 in
            guard let handle else { return Int32(ZNIFF_TUN_ERR_NULL.rawValue) }
            return jsonString.withCString { zniff_tun_set_mode(handle, $0) }
        }
        if rc == Int32(ZNIFF_TUN_OK.rawValue) {
            let bridgeHostIP = extractBridgeHostIP(from: modePayload.endpoint)
            let settings = buildNetworkSettings(mtu: 1500, bridgeHostIP: bridgeHostIP)
            setTunnelNetworkSettings(settings) { [weak self] error in
                if let error {
                    self?.logger.warning(
                        "Failed refreshing tunnel routes after set_mode: \(error.localizedDescription, privacy: .public)"
                    )
                }
            }
            return ["ok": true, "mode": modePayload.mode]
        }
        return ["ok": false, "error": readLastEngineError(), "code": rc]
    }

    private func handleClearRing() -> [String: Any] {
        var epoch: UInt64 = 0
        let rc = engineBox.withHandle { handle -> Int32 in
            guard let handle else { return Int32(ZNIFF_TUN_ERR_NULL.rawValue) }
            let code = zniff_tun_clear_ring(handle)
            var stats = ZniffTunStats()
            if zniff_tun_stats(handle, &stats) == Int32(ZNIFF_TUN_OK.rawValue) {
                epoch = stats.ring_epoch
            }
            return code
        }
        if rc == Int32(ZNIFF_TUN_OK.rawValue) {
            postRingUpdatedNotification()
            return ["ok": true, "ring_epoch": epoch]
        }
        return ["ok": false, "error": readLastEngineError(), "code": rc]
    }

    private func handleStats() -> [String: Any] {
        var stats = ZniffTunStats()
        let rc = engineBox.withHandle { handle -> Int32 in
            guard let handle else { return Int32(ZNIFF_TUN_ERR_NULL.rawValue) }
            return zniff_tun_stats(handle, &stats)
        }
        guard rc == Int32(ZNIFF_TUN_OK.rawValue) else {
            return ["ok": false, "active": false, "error": readLastEngineError()]
        }
        return [
            "ok": true,
            "active": true,
            "packets_in": stats.packets_in,
            "packets_out": stats.packets_out,
            "bytes_in": stats.bytes_in,
            "bytes_out": stats.bytes_out,
            "tcp_active": stats.tcp_active,
            "tcp_total": stats.tcp_total,
            "udp_active": stats.udp_active,
            "udp_total": stats.udp_total,
            "dns_queries": stats.dns_queries,
            "fakedns_hits": stats.fakedns_hits,
            "mitm_flows": stats.mitm_flows,
            "bridge_flows": stats.bridge_flows,
            "pressure_passthroughs": stats.pressure_passthroughs,
            "dropped_packets": stats.dropped_packets,
            "memory_pressure_active": stats.memory_pressure_active != 0,
            "last_rss_bytes": stats.last_rss_bytes,
            "last_available_bytes": stats.last_available_bytes,
            "ring_epoch": stats.ring_epoch,
            "ring_total_bytes": stats.ring_total_bytes,
        ]
    }

    // MARK: - Memory Ceiling (50 MB Jetsam) & Ring Monitoring

    private func startMemoryAndRingMonitor() {
        stopMonitors()

        let pressure = DispatchSource.makeMemoryPressureSource(
            eventMask: [.warning, .critical],
            queue: controlQueue
        )
        pressure.setEventHandler { [weak self, weak pressure] in
            guard let self, let pressure else { return }
            let isCritical = pressure.data.contains(.critical)
            self.pollAndReportMemoryAndRing(forceLowAvailable: isCritical)
        }
        pressure.resume()

        let timer = DispatchSource.makeTimerSource(queue: controlQueue)
        timer.schedule(
            deadline: .now() + .milliseconds(250),
            repeating: .milliseconds(500),
            leeway: .milliseconds(200)
        )
        timer.setEventHandler { [weak self] in
            self?.pollAndReportMemoryAndRing(forceLowAvailable: false)
        }
        timer.resume()
        monitorState.replaceSources(timer: timer, pressure: pressure)
    }

    private func stopMonitors() {
        idleTracker.reset()
        monitorState.stop()
    }

    private func pollAndReportMemoryAndRing(forceLowAvailable: Bool) {
        guard idleTracker.shouldRunFullPoll(force: forceLowAvailable) else {
            return
        }

        // `os_proc_available_memory()` returns 0 when Jetsam headroom is unavailable (e.g. simulator);
        // pass `UINT64_MAX` in that case so `zniff_tun_report_memory` relies on RSS rather than treating 0 as OOM.
        let rawAvail = os_proc_available_memory()
        let availBytes: UInt64
        if rawAvail > 0 {
            availBytes = UInt64(rawAvail)
        } else if forceLowAvailable {
            availBytes = 4 * 1024 * 1024
        } else {
            availBytes = UInt64.max
        }
        let rssBytes = readTaskResidentBytes()

        var stats = ZniffTunStats()
        var hasStats = false
        var pressureActive = false

        engineBox.withHandle { handle in
            guard let handle else { return }
            let rc = zniff_tun_report_memory(handle, availBytes, rssBytes)
            pressureActive = rc > 0
            if zniff_tun_stats(handle, &stats) == Int32(ZNIFF_TUN_OK.rawValue) {
                hasStats = true
            }
        }

        if monitorState.updatePressure(pressureActive) {
            logger.warning(
                "Memory pressure state changed: active=\(pressureActive) rss=\(rssBytes) avail=\(availBytes)"
            )
        }

        if hasStats {
            idleTracker.record(packetsIn: stats.packets_in, packetsOut: stats.packets_out)
            let flowTotal = stats.mitm_flows &+ stats.bridge_flows
            if monitorState.shouldNotifyRing(
                totalBytes: stats.ring_total_bytes,
                epoch: stats.ring_epoch,
                flowTotal: flowTotal
            ) {
                postRingUpdatedNotification()
            }
        }
    }

    private func readTaskResidentBytes() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size
        )
        let kerr: kern_return_t = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { intPtr in
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), intPtr, &count)
            }
        }
        guard kerr == KERN_SUCCESS else { return 0 }
        let footprint = UInt64(max(0, info.phys_footprint))
        if footprint > 0 {
            return footprint
        }
        return UInt64(max(0, info.resident_size))
    }

    private func postRingUpdatedNotification() {
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        CFNotificationCenterPostNotification(
            center,
            CFNotificationName(zniffRingUpdatedNotificationName as CFString),
            nil,
            nil,
            true
        )
    }

    // MARK: - Helpers

    private func mergeConfiguration(options: [String: NSObject]?) -> [String: Any] {
        var merged: [String: Any] = [:]
        if let proto = protocolConfiguration as? NETunnelProviderProtocol,
           let providerConfig = proto.providerConfiguration {
            merged.merge(providerConfig) { _, new in new }
        }
        if let options {
            for (k, v) in options {
                merged[k] = v
            }
        }
        return merged
    }

    private func resolveSharedPaths(from config: [String: Any]) throws -> (caDir: URL, ringDir: URL) {
        let fm = FileManager.default
        let baseURL: URL
        if let groupURL = fm.containerURL(forSecurityApplicationGroupIdentifier: zniffAppGroupID) {
            baseURL = groupURL
                .appendingPathComponent("Library", isDirectory: true)
                .appendingPathComponent("Application Support", isDirectory: true)
                .appendingPathComponent("zniff", isDirectory: true)
        } else {
            let appSupport = try fm.url(
                for: .applicationSupportDirectory,
                in: .userDomainMask,
                appropriateFor: nil,
                create: true
            )
            baseURL = appSupport.appendingPathComponent("zniff", isDirectory: true)
        }

        let groupPrefix = fm.containerURL(forSecurityApplicationGroupIdentifier: zniffAppGroupID)?
            .standardizedFileURL.path

        func pickSharedDir(_ configuredPath: String?, fallback: URL) -> URL {
            guard let raw = configuredPath?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !raw.isEmpty
            else {
                return fallback
            }
            let candidate = URL(fileURLWithPath: raw, isDirectory: true).standardizedFileURL
            if let groupPrefix, !candidate.path.hasPrefix(groupPrefix) {
                return fallback
            }
            return candidate
        }

        let caDir = pickSharedDir(config["ca_dir"] as? String, fallback: baseURL)
        let ringDir = pickSharedDir(
            config["ring_dir"] as? String,
            fallback: baseURL.appendingPathComponent("ring", isDirectory: true)
        )

        try fm.createDirectory(at: caDir, withIntermediateDirectories: true)
        try fm.createDirectory(at: ringDir, withIntermediateDirectories: true)
        return (caDir, ringDir)
    }

    private func buildNetworkSettings(mtu: Int, bridgeHostIP: String?) -> NEPacketTunnelNetworkSettings {
        let settings = NEPacketTunnelNetworkSettings(tunnelRemoteAddress: "10.0.0.1")
        settings.mtu = NSNumber(value: mtu)

        let ipv4 = NEIPv4Settings(addresses: ["10.0.0.2"], subnetMasks: ["255.255.255.0"])
        ipv4.includedRoutes = [NEIPv4Route.default()]
        var excludedV4: [NEIPv4Route] = [
            NEIPv4Route(destinationAddress: "169.254.0.0", subnetMask: "255.255.0.0"),
            NEIPv4Route(destinationAddress: "172.20.10.0", subnetMask: "255.255.255.240"),
            NEIPv4Route(destinationAddress: "192.168.2.0", subnetMask: "255.255.255.0"),
            NEIPv4Route(destinationAddress: "192.168.42.0", subnetMask: "255.255.255.0"),
            NEIPv4Route(destinationAddress: "192.168.43.0", subnetMask: "255.255.255.0"),
            NEIPv4Route(destinationAddress: "224.0.0.0", subnetMask: "240.0.0.0"),
        ]
        if let bridgeHostIP, !bridgeHostIP.contains(":") {
            excludedV4.append(NEIPv4Route(destinationAddress: bridgeHostIP, subnetMask: "255.255.255.255"))
        }
        ipv4.excludedRoutes = excludedV4
        settings.ipv4Settings = ipv4

        let ipv6 = NEIPv6Settings(addresses: ["fd7a:115c:a1e0::2"], networkPrefixLengths: [64])
        ipv6.includedRoutes = [NEIPv6Route.default()]
        var excludedV6: [NEIPv6Route] = [
            NEIPv6Route(destinationAddress: "fe80::", networkPrefixLength: 10),
            NEIPv6Route(destinationAddress: "ff00::", networkPrefixLength: 8),
        ]
        if let bridgeHostIP, bridgeHostIP.contains(":") {
            excludedV6.append(NEIPv6Route(destinationAddress: bridgeHostIP, networkPrefixLength: 128))
        }
        ipv6.excludedRoutes = excludedV6
        settings.ipv6Settings = ipv6

        let dns = NEDNSSettings(servers: ["10.0.0.1"])
        dns.matchDomains = [""]
        settings.dnsSettings = dns

        return settings
    }

    private func extractBridgeHostIP(from endpoint: String?) -> String? {
        guard let raw = endpoint?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        let normalized = raw.hasPrefix("http://") || raw.hasPrefix("https://") ? raw : "http://\(raw)"
        guard let host = URLComponents(string: normalized)?.host, !host.isEmpty else {
            return nil
        }
        var addrV4 = in_addr()
        if inet_pton(AF_INET, host, &addrV4) == 1 {
            return host
        }
        var addrV6 = in6_addr()
        if inet_pton(AF_INET6, host, &addrV6) == 1 {
            return host
        }
        return nil
    }

    private func parseRuleGroups(from raw: Any?) -> [TunRuleGroupPayload] {
        guard let list = raw as? [[String: Any]] else { return [] }
        return list.compactMap { item in
            guard
                let name = item["name"] as? String,
                let enabled = item["enabled"] as? Bool,
                let rules = item["rules"] as? String
            else {
                return nil
            }
            return TunRuleGroupPayload(name: name, enabled: enabled, rules: rules)
        }
    }

    private func readLastEngineError() -> String {
        var buffer = [CChar](repeating: 0, count: 512)
        let len = zniff_tun_last_error(&buffer, buffer.count)
        if len > 0 {
            let bytes = buffer.prefix(Int(len)).map { UInt8(bitPattern: $0) }
            return String(decoding: bytes, as: UTF8.self)
        }
        return "unknown zniff-tun error"
    }

    private func encodeJSON(_ object: [String: Any]) -> Data? {
        try? JSONSerialization.data(withJSONObject: object)
    }
}

private final class IdleMonitorTracker: @unchecked Sendable {
    private let lock = NSLock()
    private var hasPolled = false
    private var isIdle = false
    private var lastPacketsIn: UInt64 = 0
    private var lastPacketsOut: UInt64 = 0
    private var skippedTicks = 0

    func shouldRunFullPoll(force: Bool) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if !hasPolled || force || !isIdle {
            skippedTicks = 0
            return true
        }
        if skippedTicks >= 5 {
            skippedTicks = 0
            return true
        }
        skippedTicks += 1
        return false
    }

    func record(packetsIn: UInt64, packetsOut: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        isIdle = hasPolled && packetsIn == lastPacketsIn && packetsOut == lastPacketsOut
        hasPolled = true
        lastPacketsIn = packetsIn
        lastPacketsOut = packetsOut
        skippedTicks = 0
    }

    func reset() {
        lock.lock()
        hasPolled = false
        isIdle = false
        lastPacketsIn = 0
        lastPacketsOut = 0
        skippedTicks = 0
        lock.unlock()
    }
}
