import AppIntents
import Foundation
@preconcurrency import NetworkExtension

struct StartZniffCaptureIntent: AppIntent {
    static let title: LocalizedStringResource = "Start zniff Capture"
    static let description = IntentDescription("Starts the local zniff packet capture tunnel.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        .result(dialog: IntentDialog(stringLiteral: try await ZniffShortcutTunnel.startCapture()))
    }
}

struct StopZniffCaptureIntent: AppIntent {
    static let title: LocalizedStringResource = "Stop zniff Capture"
    static let description = IntentDescription("Stops the active zniff packet capture tunnel.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        .result(dialog: IntentDialog(stringLiteral: try await ZniffShortcutTunnel.stopCapture()))
    }
}

struct ToggleZniffCaptureIntent: AppIntent {
    static let title: LocalizedStringResource = "Toggle zniff Capture"
    static let description = IntentDescription("Starts or stops the local zniff packet capture tunnel.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        .result(dialog: IntentDialog(stringLiteral: try await ZniffShortcutTunnel.toggleCapture()))
    }
}

@available(iOS 17.0, *)
struct ZniffShortcutsProvider: AppShortcutsProvider {
    static var shortcutTileColor: ShortcutTileColor { .blue }

    @AppShortcutsBuilder
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: StartZniffCaptureIntent(),
            phrases: ["Start \(.applicationName) capture", "Start sniffing with \(.applicationName)"],
            shortTitle: "Start Capture",
            systemImageName: "play.circle.fill"
        )
        AppShortcut(
            intent: StopZniffCaptureIntent(),
            phrases: ["Stop \(.applicationName) capture", "Stop sniffing with \(.applicationName)"],
            shortTitle: "Stop Capture",
            systemImageName: "stop.circle.fill"
        )
        AppShortcut(
            intent: ToggleZniffCaptureIntent(),
            phrases: ["Toggle \(.applicationName) capture", "Switch \(.applicationName) capture"],
            shortTitle: "Toggle Capture",
            systemImageName: "antenna.radiowaves.left.and.right"
        )
    }
}

private enum ShortcutLocale: Sendable {
    case zh
    case en

    static func resolve(prefsLang: String?) -> ShortcutLocale {
        if let raw = prefsLang?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !raw.isEmpty {
            if raw.hasPrefix("zh") { return .zh }
            if raw.hasPrefix("en") { return .en }
        }
        return (Locale.preferredLanguages.first?.lowercased().hasPrefix("zh") == true) ? .zh : .en
    }

    func text(_ zh: String, _ en: String) -> String {
        self == .zh ? zh : en
    }
}

private enum ZniffShortcutError: LocalizedError {
    case disclosureRequired(ShortcutLocale)
    case tunnelUnavailable(String)

    var errorDescription: String? {
        switch self {
        case .disclosureRequired(let locale):
            return locale.text(
                "请先打开 zniff 阅读并同意 VPN 抓包说明，再通过快捷指令或控制中心开启。",
                "Open zniff once and review the VPN capture disclosure before starting capture from Shortcuts or Control Center."
            )
        case .tunnelUnavailable(let detail):
            return detail
        }
    }
}

private struct ShortcutPrefs {
    private static let systemPinningHosts = [
        "*.push.apple.com", "*.icloud.com", "gateway.icloud.com", "*.mzstatic.com",
        "itunes.apple.com", "xp.apple.com", "albert.apple.com", "captive.apple.com",
    ]

    let locale: ShortcutLocale
    let vpnDisclosureAccepted: Bool
    let rulesText: String
    let ruleGroups: [[String: Any]]
    let allowHostsText: String
    let dnsMode: String
    let blockQuic: Bool
    let bypassModeOnly: Bool
    let bypassHostsText: String
    let systemPinningBypass: Bool

    static func load() -> ShortcutPrefs {
        let prefsURL = AppGroupPaths.caDirectory().appendingPathComponent("mobile-prefs.json")
        let dict: [String: Any]
        if let data = try? Data(contentsOf: prefsURL),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            dict = parsed
        } else {
            dict = [:]
        }

        let groups = ((dict["rule_groups"] as? [[String: Any]]) ?? []).compactMap { item -> [String: Any]? in
            guard let name = item["name"] as? String,
                  let enabled = item["enabled"] as? Bool,
                  let rules = item["rules"] as? String
            else { return nil }
            return ["name": name, "enabled": enabled, "rules": rules]
        }

        return ShortcutPrefs(
            locale: ShortcutLocale.resolve(prefsLang: dict["lang"] as? String),
            vpnDisclosureAccepted: (dict["vpn_disclosure_accepted"] as? Bool) ?? false,
            rulesText: (dict["applied_rules_text"] as? String) ?? (dict["rules_text"] as? String) ?? "",
            ruleGroups: groups,
            allowHostsText: (dict["allow_hosts_text"] as? String) ?? "",
            dnsMode: (dict["dns_mode"] as? String) ?? "fake_dns",
            blockQuic: (dict["block_quic"] as? Bool) ?? true,
            bypassModeOnly: (dict["bypass_mode_only"] as? Bool) ?? false,
            bypassHostsText: (dict["bypass_hosts_text"] as? String) ?? "",
            systemPinningBypass: (dict["system_pinning_bypass"] as? Bool) ?? true
        )
    }

    func buildProviderConfiguration(existing: [String: Any]?) -> [String: Any] {
        var mode = "local_mitm"
        var preservedBridge: [String: Any]?
        if (existing?["mode"] as? String) == "desktop_bridge",
           let bridge = existing?["bridge"] as? [String: Any],
           let endpoint = bridge["endpoint_url"] as? String, !endpoint.isEmpty,
           let token = bridge["device_token"] as? String, !token.isEmpty {
            mode = "desktop_bridge"
            preservedBridge = bridge
        }

        var cfg: [String: Any] = [
            "mode": mode,
            "ca_dir": AppGroupPaths.caDirectory().path,
            "ring_dir": AppGroupPaths.ringDirectory().path,
            "allow_hosts": allowHostsText,
            "rules_text": rulesText,
            "rule_groups": ruleGroups,
            "bypass_text": computeBypassText(),
            "dns_mode": dnsMode,
            "drop_quic_on_fakedns": blockQuic,
        ]
        if let preservedBridge { cfg["bridge"] = preservedBridge }
        return cfg
    }

    private func computeBypassText() -> String {
        var hosts = Self.normalizeHosts(bypassHostsText)
        if bypassModeOnly {
            return hosts.isEmpty ? "*" : "only: \(hosts.joined(separator: ", "))"
        }
        if systemPinningBypass {
            for sys in Self.systemPinningHosts where !hosts.contains(sys) {
                hosts.append(sys)
            }
        }
        return hosts.joined(separator: ", ")
    }

    private static func normalizeHosts(_ raw: String) -> [String] {
        var out: [String] = []
        let seps = CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: ",;|"))
        for piece in raw.components(separatedBy: seps) {
            var token = piece.trimmingCharacters(in: .whitespacesAndNewlines)
            if token.lowercased().hasPrefix("only:") {
                token = String(token.dropFirst(5)).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            if token.isEmpty || token.caseInsensitiveCompare("only") == .orderedSame { continue }
            var cleaned = token.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased()
            while cleaned.hasSuffix(".") { cleaned.removeLast() }
            if !cleaned.isEmpty && !out.contains(cleaned) { out.append(cleaned) }
        }
        return out
    }
}

private struct UncheckedManagerBox: @unchecked Sendable {
    let managers: [NETunnelProviderManager]?
}

@MainActor
private enum ZniffShortcutTunnel {
    static func startCapture() async throws -> String {
        AppGroupPaths.configureRustEnvironment()
        let prefs = ShortcutPrefs.load()
        guard prefs.vpnDisclosureAccepted else {
            throw ZniffShortcutError.disclosureRequired(prefs.locale)
        }

        let existing = try await loadExistingManager()
        if let existing, isActiveStatus(existing.connection.status) {
            return prefs.locale.text("zniff 抓包已在运行中。", "zniff capture is already active.")
        }

        let manager = existing ?? NETunnelProviderManager()
        let proto = (manager.protocolConfiguration as? NETunnelProviderProtocol) ?? NETunnelProviderProtocol()
        proto.providerBundleIdentifier = AppGroupPaths.tunnelBundleID
        proto.serverAddress = "10.0.0.1"
        proto.providerConfiguration = prefs.buildProviderConfiguration(existing: proto.providerConfiguration)
        manager.protocolConfiguration = proto
        manager.localizedDescription = "zniff Local Capture"
        manager.isEnabled = true

        try await runVoidPreferenceOp { manager.saveToPreferences(completionHandler: $0) }
        try await runVoidPreferenceOp { manager.loadFromPreferences(completionHandler: $0) }
        do {
            try manager.connection.startVPNTunnel()
        } catch {
            throw ZniffShortcutError.tunnelUnavailable(error.localizedDescription)
        }
        return prefs.locale.text("已开启 zniff 抓包。", "Started zniff capture.")
    }

    static func stopCapture() async throws -> String {
        let prefs = ShortcutPrefs.load()
        guard let manager = try await loadExistingManager(), isActiveStatus(manager.connection.status) else {
            return prefs.locale.text("zniff 抓包当前未运行。", "zniff capture is not currently running.")
        }
        manager.connection.stopVPNTunnel()
        return prefs.locale.text("已停止 zniff 抓包。", "Stopped zniff capture.")
    }

    static func toggleCapture() async throws -> String {
        let prefs = ShortcutPrefs.load()
        if let manager = try await loadExistingManager(), isActiveStatus(manager.connection.status) {
            manager.connection.stopVPNTunnel()
            return prefs.locale.text("已停止 zniff 抓包。", "Stopped zniff capture.")
        }
        return try await startCapture()
    }

    private static func isActiveStatus(_ status: NEVPNStatus) -> Bool {
        status == .connected || status == .connecting || status == .reasserting
    }

    private static func loadExistingManager() async throws -> NETunnelProviderManager? {
        let box: UncheckedManagerBox = try await withCheckedThrowingContinuation { continuation in
            NETunnelProviderManager.loadAllFromPreferences { managers, error in
                if let error {
                    continuation.resume(throwing: error)
                } else {
                    continuation.resume(returning: UncheckedManagerBox(managers: managers))
                }
            }
        }
        return box.managers?.first { manager in
            (manager.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier
                == AppGroupPaths.tunnelBundleID
        }
    }

    private static func runVoidPreferenceOp(_ op: (@escaping @Sendable (Error?) -> Void) -> Void) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            op { error in
                if let error {
                    continuation.resume(throwing: error)
                } else {
                    continuation.resume()
                }
            }
        }
    }
}
