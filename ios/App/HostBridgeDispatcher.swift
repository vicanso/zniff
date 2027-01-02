import Foundation
import Security
import UIKit
import os

/// All `HostCommand` methods defined in `crates/zniff-mobile/src/host_bridge.rs`.
enum HostBridgeCommand: String, CaseIterable {
    case vpnStart = "vpn.start"
    case vpnStop = "vpn.stop"
    case vpnStatus = "vpn.status"
    case vpnSetMode = "vpn.set_mode"
    case vpnReloadRules = "vpn.reload_rules"
    case vpnClearRing = "vpn.clear_ring"
    case vpnListApps = "vpn.list_apps"
    case vpnSetAllowedApps = "vpn.set_allowed_apps"
    case caInstall = "ca.install"
    case caProbePlatform = "ca.probe_platform"
    case caImportP12 = "ca.import_p12"
    case caExportP12 = "ca.export_p12"
    case syncScanQr = "sync.scan_qr"
    case syncMdnsDiscover = "sync.mdns_discover"
    case shareExportHar = "share.export_har"
    case billingStatus = "billing.status"
    case billingPurchase = "billing.purchase"
    case billingRestore = "billing.restore"
}

/// All `HostEvent` channels defined in `crates/zniff-mobile/src/host_bridge.rs`.
enum HostBridgeEvent: String, CaseIterable {
    case vpnStateChanged = "vpn.state_changed"
    case ringUpdated = "ring.updated"
    case caTrustChanged = "ca.trust_changed"
    case qrScanned = "sync.qr_scanned"
    case mdnsDiscovered = "sync.mdns_discovered"
    case bridgeDisconnected = "sync.bridge_disconnected"
    case harImported = "share.har_imported"
    case billingUpdated = "billing.updated"
}

/// 1:1 native dispatcher handling every command and emitting every event in `host_bridge.rs`.
@MainActor
final class HostBridgeDispatcher {
    typealias EventSink = @MainActor (String, [String: Any]) -> Void

    private static let maxImportedHarBytes = 16 * 1024 * 1024

    private let logger = Logger(subsystem: "dev.zniff.app", category: "HostBridge")
    private let eventSink: EventSink

    private lazy var tunnelManager = TunnelManager { [weak self] eventName, payload in
        self?.emit(eventName, payload: payload)
    }
    private let profileServer = LocalProfileServer()
    private let bonjourDiscovery = BonjourDiscovery()
    private let qrScanner = QrScannerBridge()
    private let shareBridge = ShareBridge()

    private weak var presentingViewController: UIViewController?
    private var installFlowStarted = false
    private var lastCertDER: Data?
    private var lastCATrusted: Bool?

    init(eventSink: @escaping EventSink) {
        self.eventSink = eventSink
    }

    func setPresentingViewController(_ viewController: UIViewController?) {
        presentingViewController = viewController
    }

    func registerHandlers(on surface: ZniffHostSurface) {
        for command in HostBridgeCommand.allCases {
            surface.handle(command.rawValue) { [weak self] rawPayload, reply in
                guard let self else {
                    reply.reject("Host dispatcher deallocated")
                    return
                }
                self.dispatch(command: command, rawPayload: rawPayload, reply: reply)
            }
        }
    }

    /// Dispatches a `{ "cmd": "...", "payload": ... }` JSON envelope matching `HostCommand` serde format.
    func dispatchEnvelopeData(_ data: Data, reply: HostReplyProtocol) {
        guard let envelope = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            reply.reject("Invalid HostCommand JSON envelope")
            return
        }
        dispatchEnvelope(envelope, reply: reply)
    }

    func dispatchEnvelope(_ envelope: [String: Any], reply: HostReplyProtocol) {
        guard let cmdName = envelope["cmd"] as? String,
              let command = HostBridgeCommand(rawValue: cmdName)
        else {
            let unknown = (envelope["cmd"] as? String) ?? "<missing>"
            reply.reject("Unknown host command: \(unknown)")
            return
        }
        dispatch(command: command, rawPayload: envelope["payload"], reply: reply)
    }

    func dispatch(command: HostBridgeCommand, rawPayload: Any?, reply: HostReplyProtocol) {
        let payload = (rawPayload as? [String: Any]) ?? [:]
        switch command {
        case .vpnStart, .vpnStop, .vpnStatus, .vpnSetMode, .vpnReloadRules, .vpnClearRing, .vpnListApps, .vpnSetAllowedApps:
            dispatchVpnCommand(command, payload: payload, reply: reply)
        case .caInstall, .caProbePlatform, .caImportP12, .caExportP12:
            dispatchCaCommand(command, payload: payload, reply: reply)
        case .syncScanQr, .syncMdnsDiscover, .shareExportHar:
            dispatchSyncAndShareCommand(command, payload: payload, reply: reply)
        case .billingStatus, .billingPurchase, .billingRestore:
            dispatchBillingCommand(command, reply: reply)
        }
    }

    func handleIncomingURL(_ url: URL) {
        if url.scheme?.lowercased() == "zniff" {
            handleIncomingPairingURL(url)
        } else if url.isFileURL {
            handleIncomingFileURL(url)
        }
    }

    func handleIncomingPairingURL(_ url: URL) {
        guard url.scheme?.lowercased() == "zniff" else { return }
        emitEvent(.qrScanned, payload: ["uri": url.absoluteString])
    }

    func handleIncomingFileURL(_ url: URL) {
        guard url.isFileURL else { return }
        let didAccess = url.startAccessingSecurityScopedResource()
        defer {
            if didAccess {
                url.stopAccessingSecurityScopedResource()
            }
        }
        do {
            let values = try url.resourceValues(forKeys: [.fileSizeKey])
            if let fileSize = values.fileSize, fileSize > Self.maxImportedHarBytes {
                logger.error("Rejected oversized HAR file (\(fileSize, privacy: .public) bytes)")
                return
            }
            let data = try Data(contentsOf: url, options: [.mappedIfSafe])
            guard data.count <= Self.maxImportedHarBytes else {
                logger.error("Rejected oversized HAR data (\(data.count, privacy: .public) bytes)")
                return
            }
            guard let harJSON = String(data: data, encoding: .utf8) else {
                logger.error("Rejected non-UTF-8 HAR file: \(url.lastPathComponent, privacy: .public)")
                return
            }
            let filename = url.lastPathComponent.isEmpty ? "capture.har" : url.lastPathComponent
            emitEvent(.harImported, payload: [
                "filename": filename,
                "har_json": harJSON,
            ])
        } catch {
            logger.error("Failed to open incoming HAR file: \(error.localizedDescription, privacy: .public)")
        }
    }

    func refreshStatusAndTrust() {
        tunnelManager.fetchStatus { _ in }
        evaluateLocalCATrustIfRelevant()
    }

    // MARK: - Domain Command Dispatch

    private func dispatchVpnCommand(_ command: HostBridgeCommand, payload: [String: Any], reply: HostReplyProtocol) {
        switch command {
        case .vpnStart:
            tunnelManager.startTunnel(with: payload) { Self.complete(reply, with: $0) }
        case .vpnStop:
            tunnelManager.stopTunnel { Self.complete(reply, with: $0) }
        case .vpnStatus:
            tunnelManager.fetchStatus { Self.complete(reply, with: $0) }
        case .vpnSetMode:
            tunnelManager.setMode(with: payload) { Self.complete(reply, with: $0) }
        case .vpnReloadRules:
            tunnelManager.reloadRules(with: payload) { Self.complete(reply, with: $0) }
        case .vpnClearRing:
            tunnelManager.clearRing(ringDir: payload["ring_dir"] as? String) {
                Self.complete(reply, with: $0)
            }
        case .vpnListApps, .vpnSetAllowedApps:
            reply.resolve([
                "supported": false,
                "full_list": false,
                "apps": [[String: Any]](),
                "selected_packages": [String](),
                "needs_restart": false,
            ])
        default:
            break
        }
    }

    private func dispatchCaCommand(_ command: HostBridgeCommand, payload: [String: Any], reply: HostReplyProtocol) {
        switch command {
        case .caInstall:
            handleCaInstall(payload, reply: reply)
        case .caProbePlatform:
            reply.resolve(["handled": false])
        case .caImportP12:
            handleCaImportP12(payload, reply: reply)
        case .caExportP12:
            let filename = (payload["filename"] as? String) ?? "zniff-ca.p12"
            let p12Base64 = (payload["p12_base64"] as? String) ?? ""
            shareBridge.exportP12(filename: filename, p12Base64: p12Base64, from: topPresenter()) {
                Self.complete(reply, with: $0)
            }
        default:
            break
        }
    }

    private func dispatchSyncAndShareCommand(
        _ command: HostBridgeCommand,
        payload: [String: Any],
        reply: HostReplyProtocol
    ) {
        switch command {
        case .syncScanQr:
            qrScanner.presentScanner(from: topPresenter()) { [weak self] result in
                switch result {
                case .success(let uri):
                    self?.emitEvent(.qrScanned, payload: ["uri": uri])
                    reply.resolve(["ok": true, "uri": uri])
                case .failure(let error):
                    reply.reject(error.localizedDescription)
                }
            }
        case .syncMdnsDiscover:
            let timeoutMs = (payload["timeout_ms"] as? NSNumber)?.uint64Value ?? 2500
            bonjourDiscovery.discover(timeoutMs: timeoutMs) { [weak self] peers in
                self?.emitEvent(.mdnsDiscovered, payload: ["peers": peers])
                reply.resolve(["ok": true, "peers": peers])
            }
        case .shareExportHar:
            let filename = (payload["filename"] as? String) ?? "zniff-mobile.har"
            let harJSON = (payload["har_json"] as? String) ?? ""
            shareBridge.exportHAR(filename: filename, harJSON: harJSON, from: topPresenter()) {
                Self.complete(reply, with: $0)
            }
        default:
            break
        }
    }

    private func dispatchBillingCommand(_ command: HostBridgeCommand, reply: HostReplyProtocol) {
        switch command {
        case .billingStatus, .billingPurchase, .billingRestore:
            reply.resolve([
                "channel": "ios",
                "billing_supported": false,
                "active": false,
                "product_id": "",
                "formatted_price_yearly": "",
                "formatted_price_lifetime": "",
            ])
        default:
            break
        }
    }

    // MARK: - CA Install, Import & Trust Evaluation

    private func handleCaImportP12(_ payload: [String: Any], reply: HostReplyProtocol) {
        let password = (payload["password"] as? String) ?? ""
        let inlineB64 = payload["p12_base64"] as? String
        shareBridge.importP12(
            password: password,
            inlineBase64: inlineB64,
            from: topPresenter()
        ) { [weak self] result in
            guard let self else {
                Self.complete(reply, with: result)
                return
            }
            if case .success(let info) = result {
                if let b64 = info["cert_der_base64"] as? String,
                   let der = Data(base64Encoded: b64) {
                    self.lastCertDER = der
                }
                let trusted = (info["trusted"] as? Bool) ?? false
                self.lastCATrusted = trusted
                self.installFlowStarted = !trusted
                let detail = trusted
                    ? "Imported CA from .p12 (trusted by iOS)"
                    : "Imported CA from .p12; install profile and enable Full Trust in Certificate Trust Settings"
                self.emitEvent(.caTrustChanged, payload: [
                    "trusted": trusted,
                    "detail": detail,
                ])
            } else if case .failure(let error) = result {
                self.logger.error("ca.import_p12 failed: \(error.localizedDescription, privacy: .public)")
            }
            Self.complete(reply, with: result)
        }
    }

    private func handleCaInstall(_ payload: [String: Any], reply: HostReplyProtocol) {
        let caName = (payload["ca_name"] as? String) ?? "zniff CA"
        let rawDerBase64 = (payload["cert_der_base64"] as? String) ?? ""
        let certDerBase64 = !rawDerBase64.isEmpty
            ? rawDerBase64
            : Self.extractBase64Body(fromPEM: (payload["pem"] as? String) ?? "")
        let mobileconfigXML = payload["mobileconfig_xml"] as? String

        if let der = Data(base64Encoded: certDerBase64, options: .ignoreUnknownCharacters), !der.isEmpty {
            lastCertDER = der
        }
        installFlowStarted = true

        profileServer.startAndBuildURL(
            caName: caName,
            certDerBase64: certDerBase64,
            mobileconfigXML: mobileconfigXML
        ) { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                reply.reject(error.localizedDescription)
            case .success(let profileURL):
                self.profileServer.openInSafari(url: profileURL) { [weak self] opened in
                    guard let self else { return }
                    if opened {
                        self.emitEvent(.caTrustChanged, payload: [
                            "trusted": false,
                            "detail": "Profile opened in Safari. Install the profile, then enable Full Trust in Settings -> General -> About -> Certificate Trust Settings.",
                        ])
                        reply.resolve([
                            "ok": true,
                            "profile_url": profileURL.absoluteString,
                        ])
                    } else {
                        reply.reject("Unable to open Safari for .mobileconfig installation")
                    }
                }
            }
        }
    }

    private func evaluateLocalCATrustIfRelevant() {
        guard let der = resolveCurrentCACertificateDER() else { return }
        guard let cert = SecCertificateCreateWithData(nil, der as CFData) else { return }

        let isTrusted = Pkcs12CaImporter.evaluateSystemTrust(for: cert)
        if isTrusted {
            if lastCATrusted != true {
                lastCATrusted = true
                emitEvent(.caTrustChanged, payload: [
                    "trusted": true,
                    "detail": "zniff CA is trusted in iOS Certificate Trust Settings",
                ])
            }
        } else if installFlowStarted || lastCATrusted == true {
            lastCATrusted = false
            emitEvent(.caTrustChanged, payload: [
                "trusted": false,
                "detail": "Enable Full Trust in Settings -> General -> About -> Certificate Trust Settings",
            ])
        }
    }

    private func resolveCurrentCACertificateDER() -> Data? {
        if let lastCertDER, !lastCertDER.isEmpty {
            return lastCertDER
        }
        let certURL = AppGroupPaths.caDirectory().appendingPathComponent("ca.crt")
        guard let pem = try? String(contentsOf: certURL, encoding: .utf8) else {
            return nil
        }
        return Data(base64Encoded: Self.extractBase64Body(fromPEM: pem), options: .ignoreUnknownCharacters)
    }

    private static func extractBase64Body(fromPEM pem: String) -> String {
        pem.split(whereSeparator: \.isNewline)
            .filter { !$0.hasPrefix("-----BEGIN") && !$0.hasPrefix("-----END") }
            .joined()
    }

    // MARK: - Helpers

    private func emitEvent(_ event: HostBridgeEvent, payload: [String: Any]) {
        emit(event.rawValue, payload: payload)
    }

    private func emit(_ eventName: String, payload: [String: Any]) {
        logger.debug("Emit host event: \(eventName, privacy: .public)")
        eventSink(eventName, payload)
    }

    private func topPresenter() -> UIViewController? {
        var current = presentingViewController ?? activeWindowRootViewController()
        while let presented = current?.presentedViewController {
            current = presented
        }
        return current
    }

    private func activeWindowRootViewController() -> UIViewController? {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)?
            .rootViewController
    }

    private static func complete(_ reply: HostReplyProtocol, with result: Result<[String: Any], Error>) {
        switch result {
        case .success(let payload):
            reply.resolve(payload)
        case .failure(let error):
            reply.reject(error.localizedDescription)
        }
    }
}
