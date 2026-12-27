import Foundation
@preconcurrency import NetworkExtension
import os

private final class DarwinNotificationBox: @unchecked Sendable {
    private let lock = NSLock()
    private var handler: (@MainActor () -> Void)?

    init(handler: @escaping @MainActor () -> Void) {
        self.handler = handler
    }

    func fire() {
        lock.lock()
        let fn = handler
        lock.unlock()
        guard let fn else { return }
        Task { @MainActor in
            fn()
        }
    }

    func invalidate() {
        lock.lock()
        handler = nil
        lock.unlock()
    }
}

private struct UncheckedSendableBox<T>: @unchecked Sendable {
    let value: T
}

private final class SendableTimer: @unchecked Sendable {
    let timer: Timer

    init(_ timer: Timer) {
        self.timer = timer
    }

    func invalidate() {
        timer.invalidate()
    }
}

private final class TunnelCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var observers: [NSObjectProtocol] = []
    private var pollTimer: SendableTimer?
    private var darwinBox: DarwinNotificationBox?

    func addObserver(_ observer: NSObjectProtocol) {
        lock.lock()
        observers.append(observer)
        lock.unlock()
    }

    func replacePollTimer(_ next: Timer?) {
        lock.lock()
        let previous = pollTimer
        pollTimer = next.map(SendableTimer.init)
        lock.unlock()
        previous?.invalidate()
    }

    func setDarwinBox(_ box: DarwinNotificationBox) {
        lock.lock()
        darwinBox = box
        lock.unlock()
    }

    func cleanup() {
        lock.lock()
        let currentObservers = observers
        let timer = pollTimer
        let box = darwinBox
        observers.removeAll()
        pollTimer = nil
        darwinBox = nil
        lock.unlock()

        for observer in currentObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        if let timer {
            if Thread.isMainThread {
                timer.invalidate()
            } else {
                DispatchQueue.main.async {
                    timer.invalidate()
                }
            }
        }
        if let box {
            box.invalidate()
            let center = CFNotificationCenterGetDarwinNotifyCenter()
            let token = Unmanaged.passUnretained(box).toOpaque()
            CFNotificationCenterRemoveObserver(
                center,
                token,
                CFNotificationName("dev.zniff.app.ringUpdated" as CFString),
                nil
            )
        }
    }
}

/// Manages the iOS `NETunnelProviderManager` (`dev.zniff.app.tunnel`) lifecycle and control IPC.
@MainActor
final class TunnelManager {
    typealias EventEmitter = @MainActor (String, [String: Any]) -> Void

    static let sceneDidEnterBackgroundNotification = Notification.Name("dev.zniff.app.sceneDidEnterBackground")
    static let sceneDidBecomeActiveNotification = Notification.Name("dev.zniff.app.sceneDidBecomeActive")

    private let logger = Logger(subsystem: "dev.zniff.app", category: "TunnelManager")
    private let emitEvent: EventEmitter

    private var cachedManager: NETunnelProviderManager?
    private let cleanupBox = TunnelCleanupBox()
    private let liveActivity = CaptureLiveActivityController()
    private var lastMode: String = "local_mitm"
    private var lastMemoryPressure = false
    private var lastRingEpoch: UInt64 = 0
    private var lastRingRev: UInt64 = 0
    private var lastPolledEpoch: UInt64 = 0
    private var lastPolledStatsRev: UInt64 = 0
    private var lastWasConnected = false
    private var isAppInBackground = false
    private var stopRequested = false

    init(emitEvent: @escaping EventEmitter) {
        self.emitEvent = emitEvent
        observeVpnStatus()
        observeAppLifecycle()
        observeDarwinRingNotification()
    }

    deinit {
        cleanupBox.cleanup()
    }

    func startTunnel(
        with payload: [String: Any],
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        let mode = (payload["mode"] as? String) ?? "local_mitm"
        lastMode = mode
        stopRequested = false

        loadOrCreateManager { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                self.emitStateChanged(active: false, mode: mode, error: error.localizedDescription)
                completion(.failure(error))
            case .success(let manager):
                let proto = (manager.protocolConfiguration as? NETunnelProviderProtocol) ?? NETunnelProviderProtocol()
                proto.providerBundleIdentifier = AppGroupPaths.tunnelBundleID
                proto.serverAddress = "10.0.0.1"
                proto.providerConfiguration = self.buildProviderConfiguration(from: payload)

                manager.protocolConfiguration = proto
                manager.localizedDescription = "zniff Local Capture"
                manager.isEnabled = true

                manager.saveToPreferences { [weak self] saveError in
                    Task { @MainActor [weak self] in
                        guard let self else { return }
                        if let saveError {
                            self.emitStateChanged(active: false, mode: mode, error: saveError.localizedDescription)
                            completion(.failure(saveError))
                            return
                        }
                        manager.loadFromPreferences { [weak self] reloadError in
                            Task { @MainActor [weak self] in
                                guard let self else { return }
                                if let reloadError {
                                    self.emitStateChanged(active: false, mode: mode, error: reloadError.localizedDescription)
                                    completion(.failure(reloadError))
                                    return
                                }
                                do {
                                    try manager.connection.startVPNTunnel()
                                    self.cachedManager = manager
                                    self.startRingPollingTimer()
                                    completion(.success([
                                        "ok": true,
                                        "active": true,
                                        "mode": mode,
                                    ]))
                                } catch {
                                    self.emitStateChanged(active: false, mode: mode, error: error.localizedDescription)
                                    completion(.failure(error))
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    func stopTunnel(completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void) {
        loadOrCreateManager { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                completion(.failure(error))
            case .success(let manager):
                self.stopRequested = true
                self.stopRingPollingTimer()
                manager.connection.stopVPNTunnel()
                self.liveActivity.endAll()
                self.emitStateChanged(active: false, mode: self.lastMode, error: nil)
                completion(.success([
                    "ok": true,
                    "active": false,
                    "mode": self.lastMode,
                ]))
            }
        }
    }

    func fetchStatus(completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void) {
        loadExistingManager { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                completion(.failure(error))
            case .success(let manager):
                guard let manager else {
                    self.emitStateChanged(active: false, mode: self.lastMode, error: nil)
                    completion(.success([
                        "ok": true,
                        "active": false,
                        "status": "disconnected",
                        "mode": self.lastMode,
                    ]))
                    return
                }
                let status = manager.connection.status
                let active = status == .connected && !self.stopRequested
                let uptime = active
                    ? UInt64(max(0, Date().timeIntervalSince(manager.connection.connectedDate ?? Date())))
                    : 0
                if active {
                    self.fetchActiveStatus(manager: manager, status: status, uptime: uptime, completion: completion)
                } else {
                    self.completeInactiveStatus(status: status, completion: completion)
                }
            }
        }
    }

    private func fetchActiveStatus(
        manager: NETunnelProviderManager,
        status: NEVPNStatus,
        uptime: UInt64,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        startRingPollingTimer()
        sendControlMessage(action: "stats", payload: [:]) { [weak self] msgResult in
            guard let self else { return }
            let liveStatus = (self.cachedManager ?? manager).connection.status
            guard liveStatus == .connected, !self.stopRequested else {
                self.completeInactiveStatus(status: liveStatus, completion: completion)
                return
            }
            switch msgResult {
            case .success(var stats):
                let bytesIn = (stats["bytes_in"] as? NSNumber)?.uint64Value ?? 0
                let bytesOut = (stats["bytes_out"] as? NSNumber)?.uint64Value ?? 0
                let mitmFlows = (stats["mitm_flows"] as? NSNumber)?.uint64Value ?? 0
                let pressure = (stats["memory_pressure_active"] as? Bool) ?? false
                self.lastMemoryPressure = pressure
                self.liveActivity.updateStats(
                    mode: self.lastMode,
                    mitmFlows: mitmFlows,
                    bytesIn: bytesIn,
                    bytesOut: bytesOut,
                    memoryPressure: pressure,
                    startedAt: manager.connection.connectedDate
                )
                stats["ok"] = true
                stats["active"] = true
                stats["status"] = Self.describeStatus(status)
                stats["mode"] = self.lastMode
                stats["uptime_secs"] = uptime
                stats["memory_pressure"] = pressure
                self.emitStateChanged(
                    active: true,
                    mode: self.lastMode,
                    bytesIn: bytesIn,
                    bytesOut: bytesOut,
                    uptimeSecs: uptime,
                    memoryPressure: pressure,
                    error: nil
                )
                completion(.success(stats))
            case .failure:
                self.emitStateChanged(active: true, mode: self.lastMode, uptimeSecs: uptime, error: nil)
                completion(.success([
                    "ok": true,
                    "active": true,
                    "status": Self.describeStatus(status),
                    "mode": self.lastMode,
                    "uptime_secs": uptime,
                ]))
            }
        }
    }

    private func completeInactiveStatus(
        status: NEVPNStatus,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        if status == .disconnected || status == .invalid {
            stopRequested = false
        }
        lastMemoryPressure = false
        liveActivity.endAll()
        emitStateChanged(active: false, mode: lastMode, memoryPressure: false, error: nil)
        completion(.success([
            "ok": true,
            "active": false,
            "status": Self.describeStatus(status),
            "mode": lastMode,
            "uptime_secs": 0,
            "memory_pressure": false,
        ]))
    }

    func setMode(
        with payload: [String: Any],
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        let mode = (payload["mode"] as? String) ?? "local_mitm"
        lastMode = mode
        stopRequested = false
        sendControlMessage(action: "set_mode", payload: payload) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let reply):
                let connected = self.cachedManager?.connection.status == .connected
                if connected {
                    self.liveActivity.updateMode(
                        mode,
                        startedAt: self.cachedManager?.connection.connectedDate,
                        memoryPressure: self.lastMemoryPressure
                    )
                }
                self.emitStateChanged(active: connected, mode: mode, error: nil)
                completion(.success(reply))
            case .failure(let error):
                if self.cachedManager?.connection.status != .connected {
                    completion(.success(["ok": true, "mode": mode, "deferred": true]))
                } else {
                    completion(.failure(error))
                }
            }
        }
    }

    func reloadRules(
        with payload: [String: Any],
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        var normalized = payload
        if normalized["bypass_text"] == nil {
            normalized["bypass_text"] = ""
        }
        sendControlMessage(action: "reload_rules", payload: normalized) { [weak self] result in
            switch result {
            case .success(let reply):
                completion(.success(reply))
            case .failure(let error):
                if self?.cachedManager?.connection.status != .connected {
                    completion(.success(["ok": true, "deferred": true]))
                } else {
                    completion(.failure(error))
                }
            }
        }
    }

    func clearRing(
        ringDir: String?,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        loadExistingManager { [weak self] result in
            guard let self else { return }
            if case .success(let manager) = result,
               let status = manager?.connection.status,
               status == .connected || status == .connecting {
                self.sendControlMessage(action: "clear_ring", payload: [:]) { [weak self] msgResult in
                    if case .success(let reply) = msgResult {
                        let epoch = (reply["ring_epoch"] as? NSNumber)?.uint64Value ?? 0
                        self?.emitRingUpdated(epoch: epoch, rev: 0)
                    }
                    completion(msgResult)
                }
                return
            }

            // Tunnel is inactive: safely remove persisted `seg-*.ring` segments (`ring_log.rs`) offline.
            let targetDir = (ringDir?.isEmpty == false)
                ? URL(fileURLWithPath: ringDir!, isDirectory: true)
                : AppGroupPaths.ringDirectory()
            if let entries = try? FileManager.default.contentsOfDirectory(
                at: targetDir,
                includingPropertiesForKeys: nil
            ) {
                for url in entries where url.pathExtension.lowercased() == "ring" {
                    try? FileManager.default.removeItem(at: url)
                }
            }
            self.lastRingEpoch &+= 1
            self.lastRingRev = 0
            self.lastPolledEpoch = self.lastRingEpoch
            self.lastPolledStatsRev = 0
            self.emitRingUpdated(epoch: self.lastRingEpoch, rev: 0)
            completion(.success(["ok": true, "ring_epoch": self.lastRingEpoch]))
        }
    }

    func sendControlMessage(
        action: String,
        payload: [String: Any],
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        loadExistingManager { result in
            switch result {
            case .failure(let error):
                completion(.failure(error))
            case .success(let manager):
                guard
                    let session = manager?.connection as? NETunnelProviderSession,
                    session.status == .connected || session.status == .connecting
                else {
                    completion(.failure(NSError(
                        domain: "dev.zniff.app.tunnel",
                        code: -1,
                        userInfo: [NSLocalizedDescriptionKey: "VPN tunnel is not running"]
                    )))
                    return
                }
                let message: [String: Any] = [
                    "action": action,
                    "payload": payload,
                ]
                guard let data = try? JSONSerialization.data(withJSONObject: message) else {
                    completion(.failure(NSError(
                        domain: "dev.zniff.app.tunnel",
                        code: -2,
                        userInfo: [NSLocalizedDescriptionKey: "Failed to serialize IPC message"]
                    )))
                    return
                }
                do {
                    try session.sendProviderMessage(data) { responseData in
                        Task { @MainActor in
                            guard let responseData,
                                  let json = try? JSONSerialization.jsonObject(with: responseData) as? [String: Any]
                            else {
                                completion(.success(["ok": true]))
                                return
                            }
                            if let ok = json["ok"] as? Bool, !ok {
                                let errMsg = (json["error"] as? String) ?? "Tunnel IPC rejected"
                                completion(.failure(NSError(
                                    domain: "dev.zniff.app.tunnel",
                                    code: -3,
                                    userInfo: [NSLocalizedDescriptionKey: errMsg]
                                )))
                            } else {
                                completion(.success(json))
                            }
                        }
                    }
                } catch {
                    completion(.failure(error))
                }
            }
        }
    }

    // MARK: - Private Helpers

    private func buildProviderConfiguration(from payload: [String: Any]) -> [String: Any] {
        let dropQuic = (payload["drop_quic_on_fakedns"] as? Bool) ?? true
        var cfg: [String: Any] = [
            "mode": (payload["mode"] as? String) ?? "local_mitm",
            "ca_dir": AppGroupPaths.caDirectory().path,
            "ring_dir": AppGroupPaths.ringDirectory().path,
            "allow_hosts": (payload["allow_hosts"] as? String) ?? "",
            "rules_text": (payload["rules_text"] as? String) ?? "",
            "bypass_text": (payload["bypass_text"] as? String) ?? "",
            "dns_mode": (payload["dns_mode"] as? String) ?? "fake_dns",
            "drop_quic_on_fakedns": dropQuic,
        ]
        if let bridge = payload["bridge"] as? [String: Any] {
            cfg["bridge"] = bridge
        }
        return cfg
    }

    private func loadExistingManager(
        completion: @escaping @MainActor (Result<NETunnelProviderManager?, Error>) -> Void
    ) {
        if let cachedManager {
            completion(.success(cachedManager))
            return
        }
        NETunnelProviderManager.loadAllFromPreferences { [weak self] managers, error in
            let boxedManagers = UncheckedSendableBox(value: managers)
            Task { @MainActor [weak self] in
                if let error {
                    completion(.failure(error))
                    return
                }
                let matched = boxedManagers.value?.first { manager in
                    (manager.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier
                        == AppGroupPaths.tunnelBundleID
                }
                if let self, let matched {
                    self.cachedManager = matched
                    if let proto = matched.protocolConfiguration as? NETunnelProviderProtocol,
                       let savedMode = proto.providerConfiguration?["mode"] as? String,
                       !savedMode.isEmpty {
                        self.lastMode = savedMode
                    }
                    self.lastWasConnected = matched.connection.status == .connected
                } else {
                    self?.cachedManager = matched
                }
                completion(.success(matched))
            }
        }
    }

    private func loadOrCreateManager(
        completion: @escaping @MainActor (Result<NETunnelProviderManager, Error>) -> Void
    ) {
        loadExistingManager { [weak self] result in
            switch result {
            case .failure(let error):
                completion(.failure(error))
            case .success(let existing):
                if let existing {
                    completion(.success(existing))
                } else {
                    let created = NETunnelProviderManager()
                    self?.cachedManager = created
                    completion(.success(created))
                }
            }
        }
    }

    private func observeVpnStatus() {
        let observer = NotificationCenter.default.addObserver(
            forName: .NEVPNStatusDidChange,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            let connection = notification.object as? NEVPNConnection
            MainActor.assumeIsolated {
                self?.handleStatusDidChange(connection)
            }
        }
        cleanupBox.addObserver(observer)
    }

    private func observeAppLifecycle() {
        let bgObserver = NotificationCenter.default.addObserver(
            forName: Self.sceneDidEnterBackgroundNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.isAppInBackground = true
                self?.stopRingPollingTimer()
            }
        }
        let fgObserver = NotificationCenter.default.addObserver(
            forName: Self.sceneDidBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.isAppInBackground = false
                if self.cachedManager?.connection.status == .connected || self.lastWasConnected {
                    self.startRingPollingTimer()
                }
            }
        }
        cleanupBox.addObserver(bgObserver)
        cleanupBox.addObserver(fgObserver)
    }

    private func handleStatusDidChange(_ connection: NEVPNConnection?) {
        if let cachedManager {
            let activeConnection = connection ?? cachedManager.connection
            guard activeConnection === cachedManager.connection else { return }
            applyConnectionStatus(activeConnection.status)
            return
        }

        guard let connection else { return }
        applyConnectionStatus(connection.status)
        loadExistingManager { _ in }
    }

    private func applyConnectionStatus(_ status: NEVPNStatus) {
        switch status {
        case .connected:
            stopRequested = false
            lastWasConnected = true
            startRingPollingTimer()
            liveActivity.syncConnected(
                mode: lastMode,
                startedAt: cachedManager?.connection.connectedDate,
                memoryPressure: lastMemoryPressure
            )
            emitStateChanged(active: true, mode: lastMode, error: nil)
            pollExtensionStatsForEvents()
        case .disconnected, .invalid:
            stopRequested = false
            let droppedBridge = lastWasConnected && lastMode == "desktop_bridge"
            lastWasConnected = false
            stopRingPollingTimer()
            liveActivity.endAll()
            emitStateChanged(active: false, mode: lastMode, error: nil)
            if droppedBridge {
                emitEvent("sync.bridge_disconnected", [
                    "reason": "VPN tunnel disconnected while Desktop Bridge mode was active",
                ])
            }
        case .connecting, .reasserting, .disconnecting:
            break
        @unknown default:
            break
        }
    }

    private func startRingPollingTimer() {
        stopRingPollingTimer()
        guard !isAppInBackground else { return }
        let timer = Timer.scheduledTimer(withTimeInterval: 0.75, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.pollExtensionStatsForEvents()
            }
        }
        cleanupBox.replacePollTimer(timer)
    }

    private func stopRingPollingTimer() {
        cleanupBox.replacePollTimer(nil)
    }

    private func pollExtensionStatsForEvents(forceEmitOnFallback: Bool = false) {
        loadExistingManager { [weak self] result in
            guard let self,
                  !self.stopRequested,
                  case .success(let manager) = result,
                  manager?.connection.status == .connected
            else {
                return
            }
            self.sendControlMessage(action: "stats", payload: [:]) { [weak self] msgResult in
                guard let self else { return }
                let liveStatus = (self.cachedManager ?? manager)?.connection.status
                guard liveStatus == .connected, !self.stopRequested else {
                    return
                }
                switch msgResult {
                case .success(let stats):
                    let pressure = (stats["memory_pressure_active"] as? Bool) ?? false
                    let bytesIn = (stats["bytes_in"] as? NSNumber)?.uint64Value ?? 0
                    let bytesOut = (stats["bytes_out"] as? NSNumber)?.uint64Value ?? 0
                    let mitmFlows = (stats["mitm_flows"] as? NSNumber)?.uint64Value ?? 0
                    self.liveActivity.updateStats(
                        mode: self.lastMode,
                        mitmFlows: mitmFlows,
                        bytesIn: bytesIn,
                        bytesOut: bytesOut,
                        memoryPressure: pressure,
                        startedAt: self.cachedManager?.connection.connectedDate
                    )
                    if pressure != self.lastMemoryPressure {
                        self.lastMemoryPressure = pressure
                        let uptime = self.cachedManager?.connection.connectedDate.map {
                            UInt64(max(0, Date().timeIntervalSince($0)))
                        } ?? 0
                        self.emitStateChanged(
                            active: true,
                            mode: self.lastMode,
                            bytesIn: bytesIn,
                            bytesOut: bytesOut,
                            uptimeSecs: uptime,
                            memoryPressure: pressure,
                            error: nil
                        )
                    }
                    let epoch = (stats["ring_epoch"] as? NSNumber)?.uint64Value ?? self.lastRingEpoch
                    let totalBytes = (stats["ring_total_bytes"] as? NSNumber)?.uint64Value ?? 0
                    let rev = totalBytes ^ (mitmFlows &* 0x9e37_79b9_7f4a_7c15)
                    if forceEmitOnFallback || epoch != self.lastPolledEpoch || rev != self.lastPolledStatsRev {
                        self.lastPolledEpoch = epoch
                        self.lastPolledStatsRev = rev
                        self.emitRingUpdated(epoch: epoch, rev: rev)
                    }
                case .failure:
                    if forceEmitOnFallback {
                        self.emitRingUpdated(epoch: self.lastRingEpoch, rev: self.lastRingRev &+ 1)
                    }
                }
            }
        }
    }

    private func observeDarwinRingNotification() {
        let box = DarwinNotificationBox { [weak self] in
            guard let self else { return }
            self.emitRingUpdated(epoch: self.lastRingEpoch, rev: self.lastRingRev &+ 1)
        }
        cleanupBox.setDarwinBox(box)

        let center = CFNotificationCenterGetDarwinNotifyCenter()
        let observerPtr = Unmanaged.passUnretained(box).toOpaque()
        CFNotificationCenterAddObserver(
            center,
            observerPtr,
            { _, observer, _, _, _ in
                guard let observer else { return }
                let box = Unmanaged<DarwinNotificationBox>.fromOpaque(observer).takeUnretainedValue()
                box.fire()
            },
            "dev.zniff.app.ringUpdated" as CFString,
            nil,
            .deliverImmediately
        )
    }

    private func emitRingUpdated(epoch: UInt64, rev: UInt64) {
        lastRingEpoch = epoch
        lastRingRev = rev
        emitEvent("ring.updated", [
            "epoch": epoch,
            "rev": rev,
        ])
    }

    private func emitStateChanged(
        active: Bool,
        mode: String,
        bytesIn: UInt64 = 0,
        bytesOut: UInt64 = 0,
        uptimeSecs: UInt64 = 0,
        memoryPressure: Bool? = nil,
        error: String?
    ) {
        let effectivePressure = active ? (memoryPressure ?? lastMemoryPressure) : false
        lastMemoryPressure = effectivePressure
        var payload: [String: Any] = [
            "active": active,
            "mode": mode,
            "bytes_in": bytesIn,
            "bytes_out": bytesOut,
            "uptime_secs": uptimeSecs,
            "memory_pressure": effectivePressure,
        ]
        if let error, !error.isEmpty {
            payload["error"] = error
        }
        logger.info("VPN state changed: active=\(active) mode=\(mode, privacy: .public)")
        emitEvent("vpn.state_changed", payload)
    }

    private static func describeStatus(_ status: NEVPNStatus) -> String {
        switch status {
        case .invalid: return "invalid"
        case .disconnected: return "disconnected"
        case .connecting: return "connecting"
        case .connected: return "connected"
        case .reasserting: return "reasserting"
        case .disconnecting: return "disconnecting"
        @unknown default: return "unknown"
        }
    }
}
