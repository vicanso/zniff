import Foundation
import Security
import UIKit
import os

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

/// Reply abstraction matching `zniff-mobile`'s async `host.call` resolution callback.
@MainActor
protocol HostReplyProtocol {
    func resolve(_ value: Any?)
    func reject(_ message: String)
}

private final class RawOpaqueSlot: @unchecked Sendable {
    private let lock = NSLock()
    private var ptr: OpaquePointer?

    init(_ ptr: OpaquePointer?) {
        self.ptr = ptr
    }

    func get() -> OpaquePointer? {
        lock.lock()
        defer { lock.unlock() }
        return ptr
    }

    func take() -> OpaquePointer? {
        lock.lock()
        defer { lock.unlock() }
        let current = ptr
        ptr = nil
        return current
    }
}

private final class MobileHostReply: HostReplyProtocol, @unchecked Sendable {
    private let callSlot: RawOpaqueSlot

    init(rawCall: OpaquePointer?) {
        self.callSlot = RawOpaqueSlot(rawCall)
    }

    deinit {
        if let call = callSlot.take() {
            zniff_mobile_host_call_reject(call, "Host reply dropped without resolution")
        }
    }

    func resolve(_ value: Any?) {
        guard let call = callSlot.take() else { return }
        guard let value, !(value is NSNull) else {
            zniff_mobile_host_call_resolve(call, nil)
            return
        }
        if JSONSerialization.isValidJSONObject(value),
           let data = try? JSONSerialization.data(withJSONObject: value, options: []),
           let json = String(data: data, encoding: .utf8) {
            json.withCString { zniff_mobile_host_call_resolve(call, $0) }
            return
        }
        if let fragmentData = try? JSONSerialization.data(withJSONObject: [value], options: []),
           let arrayStr = String(data: fragmentData, encoding: .utf8),
           arrayStr.count >= 2 {
            let inner = String(arrayStr.dropFirst().dropLast())
            inner.withCString { zniff_mobile_host_call_resolve(call, $0) }
            return
        }
        "\"\(value)\"".withCString { zniff_mobile_host_call_resolve(call, $0) }
    }

    func reject(_ message: String) {
        guard let call = callSlot.take() else { return }
        message.withCString { zniff_mobile_host_call_reject(call, $0) }
    }
}

/// Host surface abstraction bridging `zniff-mobile` (`libzniff_mobile.a`).
@MainActor
protocol ZniffHostSurface: AnyObject {
    var hostView: UIView { get }
    var params: [String: Any] { get set }
    var onError: ((String) -> Void)? { get set }

    func handle(_ name: String, handler: @escaping (Any?, HostReplyProtocol) -> Void)
    func send(_ name: String, _ data: Any?)
    func start()
}

@MainActor
private final class HostHandlerBox {
    let handler: (Any?, HostReplyProtocol) -> Void

    init(_ handler: @escaping (Any?, HostReplyProtocol) -> Void) {
        self.handler = handler
    }
}

@MainActor
private final class ErrorHandlerBox {
    let callback: (String) -> Void

    init(_ callback: @escaping (String) -> Void) {
        self.callback = callback
    }
}

@MainActor
private final class RustMobileHostSurface: ZniffHostSurface {
    private let appSlot: RawOpaqueSlot
    let hostView: UIView

    private var storedParams: [String: Any] = [:]
    private var errorHandler: ((String) -> Void)?

    init() {
        guard let rawApp = zniff_mobile_create(CGRect(x: 0, y: 0, width: 390, height: 844)),
              let rawView = zniff_mobile_view(rawApp)
        else {
            fatalError("Failed to initialize Rust zniff-mobile AppView")
        }
        self.appSlot = RawOpaqueSlot(rawApp)
        self.hostView = Unmanaged<UIView>.fromOpaque(rawView).takeUnretainedValue()
    }

    deinit {
        let slot = appSlot
        if Thread.isMainThread {
            if let app = slot.take() {
                zniff_mobile_destroy(app)
            }
        } else {
            DispatchQueue.main.async {
                if let app = slot.take() {
                    zniff_mobile_destroy(app)
                }
            }
        }
    }

    private var appPtr: OpaquePointer? {
        appSlot.get()
    }

    var params: [String: Any] {
        get { storedParams }
        set {
            storedParams = newValue
            guard let app = appPtr else { return }
            let jsonText: String?
            if JSONSerialization.isValidJSONObject(newValue),
               let data = try? JSONSerialization.data(withJSONObject: newValue, options: []),
               let str = String(data: data, encoding: .utf8) {
                jsonText = str
            } else {
                jsonText = nil
            }
            let errPtr: UnsafeMutablePointer<CChar>?
            if let jsonText {
                errPtr = jsonText.withCString { zniff_mobile_set_host_params(app, $0) }
            } else {
                errPtr = zniff_mobile_set_host_params(app, nil)
            }
            reportCErrorIfAny(errPtr)
        }
    }

    var onError: ((String) -> Void)? {
        get { errorHandler }
        set {
            errorHandler = newValue
            guard let app = appPtr else { return }
            if let newValue {
                let box = ErrorHandlerBox(newValue)
                let ctx = Unmanaged.passRetained(box).toOpaque()
                zniff_mobile_set_error_handler(
                    app,
                    { context, messagePtr in
                        guard let context, let messagePtr else { return }
                        let message = String(cString: messagePtr)
                        MainActor.assumeIsolated {
                            let box = Unmanaged<ErrorHandlerBox>.fromOpaque(context).takeUnretainedValue()
                            box.callback(message)
                        }
                    },
                    ctx,
                    { context in
                        guard let context else { return }
                        Unmanaged<ErrorHandlerBox>.fromOpaque(context).release()
                    }
                )
            } else {
                zniff_mobile_set_error_handler(app, nil, nil, nil)
            }
        }
    }

    func handle(_ name: String, handler: @escaping (Any?, HostReplyProtocol) -> Void) {
        guard let app = appPtr else { return }
        let box = HostHandlerBox(handler)
        let ctx = Unmanaged.passRetained(box).toOpaque()
        name.withCString { namePtr in
            zniff_mobile_set_host_handler(
                app,
                namePtr,
                { context, jsonPtr, rawCall in
                    guard let context else {
                        if let rawCall {
                            zniff_mobile_host_call_reject(rawCall, "Missing host handler context")
                        }
                        return
                    }
                    let reply = MobileHostReply(rawCall: rawCall)
                    MainActor.assumeIsolated {
                        var parsed: Any? = nil
                        if let jsonPtr {
                            let jsonData = Data(bytes: jsonPtr, count: strlen(jsonPtr))
                            parsed = try? JSONSerialization.jsonObject(
                                with: jsonData,
                                options: [.fragmentsAllowed]
                            )
                        }
                        let box = Unmanaged<HostHandlerBox>.fromOpaque(context).takeUnretainedValue()
                        box.handler(parsed, reply)
                    }
                },
                ctx,
                { context in
                    guard let context else { return }
                    Unmanaged<HostHandlerBox>.fromOpaque(context).release()
                }
            )
        }
    }

    func send(_ name: String, _ data: Any?) {
        guard let app = appPtr else { return }
        let jsonText: String?
        if let data, !(data is NSNull) {
            if JSONSerialization.isValidJSONObject(data),
               let encoded = try? JSONSerialization.data(withJSONObject: data, options: []),
               let str = String(data: encoded, encoding: .utf8) {
                jsonText = str
            } else if let encoded = try? JSONSerialization.data(withJSONObject: [data], options: []),
                      let arrayStr = String(data: encoded, encoding: .utf8),
                      arrayStr.count >= 2 {
                jsonText = String(arrayStr.dropFirst().dropLast())
            } else {
                jsonText = nil
            }
        } else {
            jsonText = nil
        }

        let errPtr: UnsafeMutablePointer<CChar>? = name.withCString { namePtr in
            if let jsonText {
                return jsonText.withCString { jsonPtr in
                    zniff_mobile_send_host_event(app, namePtr, jsonPtr)
                }
            } else {
                return zniff_mobile_send_host_event(app, namePtr, nil)
            }
        }
        reportCErrorIfAny(errPtr)
    }

    func start() {
        guard let app = appPtr else { return }
        zniff_mobile_start(app)
    }

    private func reportCErrorIfAny(_ errPtr: UnsafeMutablePointer<CChar>?) {
        guard let errPtr else { return }
        let message = String(cString: errPtr)
        zniff_mobile_string_free(errPtr)
        errorHandler?(message)
    }
}

/// Hosts the embedded NSH UI surface (`zniff-mobile`) and wires all native iOS bridges.
@MainActor
final class ZniffAppHost {
    private let logger = Logger(subsystem: "dev.zniff.app", category: "Host")
    let surface: ZniffHostSurface
    let dispatcher: HostBridgeDispatcher

    init() {
        AppGroupPaths.configureRustEnvironment()

        let surface: ZniffHostSurface = RustMobileHostSurface()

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
