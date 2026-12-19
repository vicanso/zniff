import Foundation
import Network
import os

/// Bonjour / mDNS discovery (`_zniff._tcp`) emitting `sync.mdns_discovered` peer payloads.
@MainActor
final class BonjourDiscovery {
    nonisolated static let serviceType = "_zniff._tcp"
    nonisolated static let serviceDomain = "local."

    private let logger = Logger(subsystem: "dev.zniff.app", category: "BonjourDiscovery")
    private var activeSession: DiscoverySession?

    func discover(
        timeoutMs: UInt64,
        onComplete: @escaping @MainActor ([[String: Any]]) -> Void
    ) {
        stop()

        let clampedMs = min(max(timeoutMs, 500), 10_000)
        let session = DiscoverySession(logger: logger)
        activeSession = session
        session.run(timeoutMs: clampedMs) { [weak self] peers in
            Task { @MainActor [weak self] in
                if self?.activeSession === session {
                    self?.activeSession = nil
                }
                onComplete(peers.map { $0.toDictionary() })
            }
        }
    }

    func stop() {
        activeSession?.cancel()
        activeSession = nil
    }
}

private struct DiscoveredPeer: Sendable {
    let id: String
    let name: String
    let host: String
    let port: UInt16
    let hasTxtID: Bool

    func toDictionary() -> [String: Any] {
        [
            "id": id,
            "name": name,
            "host": host,
            "port": port,
        ]
    }
}

private final class DiscoverySession: @unchecked Sendable {
    private let queue = DispatchQueue(label: "dev.zniff.app.bonjour")
    private let logger: Logger
    private let lock = NSLock()

    private var browser: NWBrowser?
    private var resolvers: [NWConnection] = []
    private var discoveredByKey: [String: DiscoveredPeer] = [:]
    private var finished = false
    private var completion: (@Sendable ([DiscoveredPeer]) -> Void)?
    private var timeoutWorkItem: DispatchWorkItem?

    init(logger: Logger) {
        self.logger = logger
    }

    func run(timeoutMs: UInt64, completion: @escaping @Sendable ([DiscoveredPeer]) -> Void) {
        lock.lock()
        self.completion = completion
        lock.unlock()

        let descriptor = NWBrowser.Descriptor.bonjourWithTXTRecord(
            type: BonjourDiscovery.serviceType,
            domain: BonjourDiscovery.serviceDomain
        )
        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = true
        let browser = NWBrowser(for: descriptor, using: parameters)

        lock.lock()
        self.browser = browser
        lock.unlock()

        browser.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            if case .failed(let error) = state {
                self.logger.error("NWBrowser failed: \(error.localizedDescription, privacy: .public)")
                self.finish()
            }
        }

        browser.browseResultsChangedHandler = { [weak self] results, _ in
            guard let self else { return }
            for result in results {
                self.resolveResult(result)
            }
        }

        let workItem = DispatchWorkItem { [weak self] in
            self?.finish()
        }
        lock.lock()
        timeoutWorkItem = workItem
        lock.unlock()

        browser.start(queue: queue)
        queue.asyncAfter(deadline: .now() + .milliseconds(Int(timeoutMs)), execute: workItem)
    }

    func cancel() {
        finish()
    }

    private func resolveResult(_ result: NWBrowser.Result) {
        let txtFields = extractTXTFields(from: result.metadata)
        let serviceName: String
        if case .service(let name, _, _, _) = result.endpoint {
            serviceName = name
        } else {
            serviceName = txtFields["name"] ?? "zniff Desktop"
        }

        let txtID = txtFields["id"] ?? serviceName
        let hasTxtID = txtFields["id"] != nil
        let txtName = txtFields["name"] ?? serviceName
        let txtPort = txtFields["port"].flatMap(UInt16.init) ?? 0

        let connection = NWConnection(to: result.endpoint, using: .tcp)
        lock.lock()
        if finished {
            lock.unlock()
            return
        }
        resolvers.append(connection)
        lock.unlock()

        connection.stateUpdateHandler = { [weak self, weak connection] state in
            guard let self, let connection else { return }
            switch state {
            case .ready, .waiting:
                if let resolved = self.extractHostAndPort(from: connection.currentPath?.remoteEndpoint) {
                    let finalPort = txtPort > 0 ? txtPort : resolved.port
                    if finalPort > 0 && !resolved.host.isEmpty {
                        self.recordPeer(
                            id: txtID,
                            name: txtName,
                            host: resolved.host,
                            port: finalPort,
                            hasTxtID: hasTxtID
                        )
                    }
                    connection.cancel()
                }
            case .failed, .cancelled:
                break
            default:
                break
            }
        }
        connection.start(queue: queue)
    }

    private func extractTXTFields(from metadata: NWBrowser.Result.Metadata) -> [String: String] {
        guard case .bonjour(let txtRecord) = metadata else {
            return [:]
        }
        return txtRecord.dictionary
    }

    private func extractHostAndPort(from endpoint: NWEndpoint?) -> (host: String, port: UInt16)? {
        guard let endpoint, case .hostPort(let host, let port) = endpoint else {
            return nil
        }
        let rawHost: String
        switch host {
        case .ipv4(let v4):
            rawHost = stripInterfaceScope(v4.debugDescription)
        case .ipv6(let v6):
            rawHost = stripInterfaceScope(v6.debugDescription)
        case .name(let name, _):
            rawHost = name
        @unknown default:
            return nil
        }
        return (rawHost, port.rawValue)
    }

    private func stripInterfaceScope(_ host: String) -> String {
        if let pctIndex = host.firstIndex(of: "%") {
            return String(host[..<pctIndex])
        }
        return host
    }

    private func recordPeer(id: String, name: String, host: String, port: UInt16, hasTxtID: Bool) {
        let normalizedHost = host.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let key = "\(normalizedHost)|\(port)"
        let entry = DiscoveredPeer(id: id, name: name, host: host, port: port, hasTxtID: hasTxtID)
        lock.lock()
        let existing = discoveredByKey[key]
        if existing == nil || hasTxtID || existing?.hasTxtID == false {
            discoveredByKey[key] = entry
        }
        lock.unlock()
    }

    private func finish() {
        lock.lock()
        if finished {
            lock.unlock()
            return
        }
        finished = true
        let activeBrowser = browser
        browser = nil
        let activeResolvers = resolvers
        resolvers.removeAll()
        let timeoutItem = timeoutWorkItem
        timeoutWorkItem = nil
        let peers = discoveredByKey.values.sorted { $0.name < $1.name }
        let handler = completion
        completion = nil
        lock.unlock()

        timeoutItem?.cancel()
        activeBrowser?.cancel()
        for conn in activeResolvers {
            conn.cancel()
        }
        handler?(peers)
    }
}
