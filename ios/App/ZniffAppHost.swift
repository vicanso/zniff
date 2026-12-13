import Foundation
import Security
import UIKit
import os

#if canImport(NativeShell)
import NativeShell
#endif

/// Shared App Group directories used by both `dev.zniff.app` and `dev.zniff.app.tunnel`.
enum AppGroupPaths {
    static let appGroupID = "group.dev.zniff.app"
    static let tunnelBundleID = "dev.zniff.app.tunnel"

    static func baseDirectory() -> URL {
        let fm = FileManager.default
        if let groupURL = fm.containerURL(forSecurityApplicationGroupIdentifier: appGroupID) {
            return groupURL
                .appendingPathComponent("Library", isDirectory: true)
                .appendingPathComponent("Application Support", isDirectory: true)
                .appendingPathComponent("zniff", isDirectory: true)
        }
        let fallback = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fm.temporaryDirectory
        return fallback.appendingPathComponent("zniff", isDirectory: true)
    }

    static func caDirectory() -> URL {
        baseDirectory()
    }

    static func ringDirectory() -> URL {
        baseDirectory().appendingPathComponent("ring", isDirectory: true)
    }

    static func ensureDirectoriesExist() {
        let fm = FileManager.default
        try? fm.createDirectory(at: caDirectory(), withIntermediateDirectories: true)
        try? fm.createDirectory(at: ringDirectory(), withIntermediateDirectories: true)
    }

    /// Ensures Rust `zniff_core::ca::data_dir()` resolves into the App Group container
    /// so `zniff-mobile` (`RingLogReader`, `Ca`) shares storage with `PacketTunnelProvider`.
    static func configureRustEnvironment() {
        ensureDirectoriesExist()
        if getenv("ZNIFF_DATA_DIR") == nil {
            setenv("ZNIFF_DATA_DIR", caDirectory().path, 1)
        }
    }
}

/// Reply abstraction matching `NshAppView`'s async `host.call` resolution callback.
@MainActor
protocol HostReplyProtocol {
    func resolve(_ value: Any?)
    func reject(_ message: String)
}

@MainActor
final class ClosureHostReply: HostReplyProtocol {
    private let onResolve: (Any?) -> Void
    private let onReject: (String) -> Void
    private var completed = false

    init(onResolve: @escaping (Any?) -> Void, onReject: @escaping (String) -> Void) {
        self.onResolve = onResolve
        self.onReject = onReject
    }

    func resolve(_ value: Any?) {
        guard !completed else { return }
        completed = true
        onResolve(value)
    }

    func reject(_ message: String) {
        guard !completed else { return }
        completed = true
        onReject(message)
    }
}

/// Host surface abstraction bridging `zniff-mobile` (`NshAppView`) with a clean simulator fallback.
@MainActor
protocol ZniffHostSurface: AnyObject {
    var hostView: UIView { get }
    var params: [String: Any] { get set }
    var onError: ((String) -> Void)? { get set }

    func handle(_ name: String, handler: @escaping (Any?, HostReplyProtocol) -> Void)
    func send(_ name: String, _ data: Any?)
    func start()
}

#if canImport(NativeShell)
@MainActor
private final class NativeShellHostSurface: ZniffHostSurface {
    private let appView = NshAppView()

    var hostView: UIView { appView }

    var params: [String: Any] {
        get { appView.params }
        set { appView.params = newValue }
    }

    var onError: ((String) -> Void)? {
        get { appView.onError }
        set { appView.onError = newValue }
    }

    func handle(_ name: String, handler: @escaping (Any?, HostReplyProtocol) -> Void) {
        appView.handle(name) { data, reply in
            let adapter = ClosureHostReply(
                onResolve: { value in reply.resolve(value) },
                onReject: { message in reply.reject(message) }
            )
            handler(data, adapter)
        }
    }

    func send(_ name: String, _ data: Any?) {
        appView.send(name, data)
    }

    func start() {
        #if DEBUG
        if let devURLString = ProcessInfo.processInfo.environment["NSH_DEV_URL"],
           let devURL = URL(string: devURLString) {
            do {
                try appView.connectDevServer(devURL)
                return
            } catch {
                appView.onError?("connectDevServer failed: \(error.localizedDescription)")
            }
        }
        #endif
        if let bundleURL = Bundle.main.url(forResource: "bundle", withExtension: "nshc", subdirectory: "nsh")
            ?? Bundle.main.url(forResource: "bundle", withExtension: "nshc") {
            do {
                try appView.loadBundle(at: bundleURL)
            } catch {
                appView.onError?("loadBundle failed: \(error.localizedDescription)")
            }
        }
    }
}
#endif

@MainActor
private final class FallbackHostSurface: ZniffHostSurface {
    let hostView: UIView
    var params: [String: Any] = [:]
    var onError: ((String) -> Void)?

    private var handlers: [String: (Any?, HostReplyProtocol) -> Void] = [:]
    private let statusLabel = UILabel()

    init() {
        let container = UIView()
        container.backgroundColor = .systemBackground

        statusLabel.numberOfLines = 0
        statusLabel.textAlignment = .center
        statusLabel.font = .preferredFont(forTextStyle: .callout)
        statusLabel.textColor = .secondaryLabel
        statusLabel.text = "zniff iOS Host Shell\nWaiting for NativeShell.xcframework bundle"
        statusLabel.translatesAutoresizingMaskIntoConstraints = false

        container.addSubview(statusLabel)
        NSLayoutConstraint.activate([
            statusLabel.centerXAnchor.constraint(equalTo: container.centerXAnchor),
            statusLabel.centerYAnchor.constraint(equalTo: container.centerYAnchor),
            statusLabel.leadingAnchor.constraint(greaterThanOrEqualTo: container.leadingAnchor, constant: 24),
            statusLabel.trailingAnchor.constraint(lessThanOrEqualTo: container.trailingAnchor, constant: -24),
        ])
        self.hostView = container
    }

    func handle(_ name: String, handler: @escaping (Any?, HostReplyProtocol) -> Void) {
        handlers[name] = handler
    }

    func send(_ name: String, _ data: Any?) {
        _ = (name, data)
    }

    func start() {
        let caPath = (params["ca_dir"] as? String) ?? AppGroupPaths.caDirectory().path
        let ringPath = (params["ring_dir"] as? String) ?? AppGroupPaths.ringDirectory().path
        statusLabel.text = "zniff iOS Host Shell\nApp Group: \(AppGroupPaths.appGroupID)\nCA: \(caPath)\nRing: \(ringPath)"
    }
}

/// Hosts the embedded NSH UI surface and wires all native iOS bridges.
@MainActor
final class ZniffAppHost {
    private let logger = Logger(subsystem: "dev.zniff.app", category: "Host")
    let surface: ZniffHostSurface
    let dispatcher: HostBridgeDispatcher

    init() {
        AppGroupPaths.configureRustEnvironment()

        #if canImport(NativeShell)
        let surface: ZniffHostSurface = NativeShellHostSurface()
        #else
        let surface: ZniffHostSurface = FallbackHostSurface()
        #endif

        self.surface = surface
        self.dispatcher = HostBridgeDispatcher(eventSink: { [weak surface] eventName, payload in
            surface?.send(eventName, payload)
        })

        surface.params = [
            "app_group": AppGroupPaths.appGroupID,
            "ca_dir": AppGroupPaths.caDirectory().path,
            "ring_dir": AppGroupPaths.ringDirectory().path,
            "platform": "ios",
        ]
        surface.onError = { [weak self] message in
            self?.logger.error("NshAppView error: \(message, privacy: .public)")
        }
        dispatcher.registerHandlers(on: surface)
    }

    func attach(to rootViewController: UIViewController) {
        dispatcher.setPresentingViewController(rootViewController)
        let child = surface.hostView
        child.translatesAutoresizingMaskIntoConstraints = false
        rootViewController.view.addSubview(child)
        NSLayoutConstraint.activate([
            child.topAnchor.constraint(equalTo: rootViewController.view.topAnchor),
            child.bottomAnchor.constraint(equalTo: rootViewController.view.bottomAnchor),
            child.leadingAnchor.constraint(equalTo: rootViewController.view.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: rootViewController.view.trailingAnchor),
        ])
        surface.start()
        dispatcher.refreshStatusAndTrust()
    }
}

/// Root UIKit view controller hosting `ZniffAppHost` and forwarding foreground transitions.
@MainActor
final class ZniffRootViewController: UIViewController {
    let appHost: ZniffAppHost

    init(appHost: ZniffAppHost) {
        self.appHost = appHost
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        appHost.attach(to: self)
    }
}
