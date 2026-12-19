import Foundation
import Network
import UIKit
import os

/// Loopback HTTP server serving Apple `.mobileconfig` root CA profiles to Safari for 1-tap install.
@MainActor
final class LocalProfileServer {
    private let logger = Logger(subsystem: "dev.zniff.app", category: "LocalProfileServer")
    private var activeRunner: ListenerRunner?
    private var shutdownWorkItem: DispatchWorkItem?
    private var backgroundTaskID: UIBackgroundTaskIdentifier = .invalid

    /// Starts (or refreshes) the `127.0.0.1` loopback HTTP server and returns the `.mobileconfig` URL.
    func startAndBuildURL(
        caName: String,
        certDerBase64: String,
        mobileconfigXML: String?,
        completion: @escaping @MainActor (Result<URL, Error>) -> Void
    ) {
        let profileXML: String
        if let provided = mobileconfigXML?.trimmingCharacters(in: .whitespacesAndNewlines),
           !provided.isEmpty {
            profileXML = provided
        } else {
            profileXML = Self.fallbackMobileConfigXML(caName: caName, certDerBase64: certDerBase64)
        }

        let profileData = Data(profileXML.utf8)
        let certData = Data(base64Encoded: certDerBase64, options: .ignoreUnknownCharacters)

        stop()

        do {
            let runner = try ListenerRunner(profileData: profileData, certData: certData, logger: logger)
            activeRunner = runner
            runner.start { [weak self] result in
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    switch result {
                    case .success(let port):
                        guard let url = URL(string: "http://127.0.0.1:\(port)/zniff-ca.mobileconfig") else {
                            completion(.failure(NSError(
                                domain: "dev.zniff.app.profile",
                                code: -1,
                                userInfo: [NSLocalizedDescriptionKey: "Invalid loopback profile URL"]
                            )))
                            return
                        }
                        self.beginBackgroundKeepAlive()
                        self.scheduleAutoShutdown()
                        completion(.success(url))
                    case .failure(let error):
                        self.stop()
                        completion(.failure(error))
                    }
                }
            }
        } catch {
            completion(.failure(error))
        }
    }

    func openInSafari(url: URL, completion: (@MainActor (Bool) -> Void)? = nil) {
        UIApplication.shared.open(url, options: [:]) { accepted in
            Task { @MainActor in
                completion?(accepted)
            }
        }
    }

    func stop() {
        shutdownWorkItem?.cancel()
        shutdownWorkItem = nil
        activeRunner?.stop()
        activeRunner = nil
        endBackgroundKeepAlive()
    }

    private func beginBackgroundKeepAlive() {
        endBackgroundKeepAlive()
        backgroundTaskID = UIApplication.shared.beginBackgroundTask(
            withName: "dev.zniff.ca-profile-download"
        ) { [weak self] in
            Task { @MainActor [weak self] in
                self?.endBackgroundKeepAlive()
            }
        }
    }

    private func endBackgroundKeepAlive() {
        guard backgroundTaskID != .invalid else { return }
        UIApplication.shared.endBackgroundTask(backgroundTaskID)
        backgroundTaskID = .invalid
    }

    private func scheduleAutoShutdown() {
        shutdownWorkItem?.cancel()
        let item = DispatchWorkItem { [weak self] in
            Task { @MainActor [weak self] in
                self?.stop()
            }
        }
        shutdownWorkItem = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 120, execute: item)
    }

    private static func fallbackMobileConfigXML(caName: String, certDerBase64: String) -> String {
        let cleanName = xmlEscape(caName.isEmpty ? "zniff CA" : caName)
        let cleanB64 = certDerBase64
            .components(separatedBy: .whitespacesAndNewlines)
            .joined()
        let profileUUID = UUID().uuidString.uppercased()
        let certUUID = UUID().uuidString.uppercased()
        return """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
        \t<key>PayloadContent</key>
        \t<array>
        \t\t<dict>
        \t\t\t<key>PayloadCertificateFileName</key>
        \t\t\t<string>zniff-ca.cer</string>
        \t\t\t<key>PayloadContent</key>
        \t\t\t<data>
        \t\t\t\(cleanB64)
        \t\t\t</data>
        \t\t\t<key>PayloadDescription</key>
        \t\t\t<string>zniff Root Certificate for local HTTPS inspection</string>
        \t\t\t<key>PayloadDisplayName</key>
        \t\t\t<string>\(cleanName)</string>
        \t\t\t<key>PayloadIdentifier</key>
        \t\t\t<string>dev.zniff.ca.root</string>
        \t\t\t<key>PayloadType</key>
        \t\t\t<string>com.apple.security.root</string>
        \t\t\t<key>PayloadUUID</key>
        \t\t\t<string>\(certUUID)</string>
        \t\t\t<key>PayloadVersion</key>
        \t\t\t<integer>1</integer>
        \t\t</dict>
        \t</array>
        \t<key>PayloadDescription</key>
        \t<string>Enables zniff local HTTPS inspection. After installing this profile, enable Full Trust in Settings -&gt; General -&gt; About -&gt; Certificate Trust Settings.</string>
        \t<key>PayloadDisplayName</key>
        \t<string>\(cleanName) Root CA</string>
        \t<key>PayloadIdentifier</key>
        \t<string>dev.zniff.ca.profile</string>
        \t<key>PayloadOrganization</key>
        \t<string>zniff</string>
        \t<key>PayloadRemovalDisallowed</key>
        \t<false/>
        \t<key>PayloadType</key>
        \t<string>Configuration</string>
        \t<key>PayloadUUID</key>
        \t<string>\(profileUUID)</string>
        \t<key>PayloadVersion</key>
        \t<integer>1</integer>
        </dict>
        </plist>
        """
    }

    private static func xmlEscape(_ raw: String) -> String {
        raw
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "'", with: "&apos;")
    }
}

private final class ListenerRunner: @unchecked Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "dev.zniff.app.profile-server")
    private let profileData: Data
    private let certData: Data?
    private let logger: Logger
    private let lock = NSLock()
    private var readyHandler: (@Sendable (Result<UInt16, Error>) -> Void)?
    private var stopped = false

    init(profileData: Data, certData: Data?, logger: Logger) throws {
        let params = NWParameters.tcp
        params.allowLocalEndpointReuse = true
        params.requiredLocalEndpoint = NWEndpoint.hostPort(host: .ipv4(.loopback), port: .any)
        self.listener = try NWListener(using: params)
        self.profileData = profileData
        self.certData = certData
        self.logger = logger
    }

    func start(onReady: @escaping @Sendable (Result<UInt16, Error>) -> Void) {
        lock.lock()
        readyHandler = onReady
        lock.unlock()

        listener.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            switch state {
            case .ready:
                if let port = self.listener.port?.rawValue, port > 0 {
                    self.completeReady(.success(port))
                }
            case .failed(let error):
                self.completeReady(.failure(error))
            case .cancelled:
                self.completeReady(.failure(NSError(
                    domain: "dev.zniff.app.profile",
                    code: -2,
                    userInfo: [NSLocalizedDescriptionKey: "Profile server cancelled"]
                )))
            default:
                break
            }
        }

        listener.newConnectionHandler = { [weak self] connection in
            self?.handleConnection(connection)
        }
        listener.start(queue: queue)
    }

    func stop() {
        lock.lock()
        let wasStopped = stopped
        stopped = true
        readyHandler = nil
        lock.unlock()
        if !wasStopped {
            listener.cancel()
        }
    }

    private func completeReady(_ result: Result<UInt16, Error>) {
        lock.lock()
        let fn = readyHandler
        readyHandler = nil
        lock.unlock()
        fn?(result)
    }

    private func handleConnection(_ connection: NWConnection) {
        connection.start(queue: queue)
        connection.receive(minimumIncompleteLength: 1, maximumLength: 8192) { [weak self] data, _, _, error in
            guard let self else {
                connection.cancel()
                return
            }
            if let error {
                self.logger.debug("Loopback HTTP receive error: \(error.localizedDescription, privacy: .public)")
                connection.cancel()
                return
            }
            let rawRequest = String(data: data ?? Data(), encoding: .utf8) ?? ""
            let (method, path) = Self.parseRequestLine(rawRequest)
            let response = self.buildHTTPResponse(method: method, path: path)
            connection.send(content: response, completion: .contentProcessed { _ in
                connection.cancel()
            })
        }
    }

    private func buildHTTPResponse(method: String, path: String) -> Data {
        let isHead = method == "HEAD"
        switch path {
        case "/", "/zniff-ca.mobileconfig", "/ca.mobileconfig":
            return Self.httpResponse(
                status: "200 OK",
                contentType: "application/x-apple-aspen-config",
                disposition: "attachment; filename=\"zniff-ca.mobileconfig\"",
                body: profileData,
                headOnly: isHead
            )
        case "/zniff-ca.cer":
            if let certData {
                return Self.httpResponse(
                    status: "200 OK",
                    contentType: "application/pkix-cert",
                    disposition: "attachment; filename=\"zniff-ca.cer\"",
                    body: certData,
                    headOnly: isHead
                )
            }
            return Self.httpResponse(
                status: "404 Not Found",
                contentType: "text/plain; charset=utf-8",
                disposition: nil,
                body: Data("Certificate not found".utf8),
                headOnly: isHead
            )
        case "/health":
            return Self.httpResponse(
                status: "200 OK",
                contentType: "application/json",
                disposition: nil,
                body: Data("{\"ok\":true}".utf8),
                headOnly: isHead
            )
        default:
            return Self.httpResponse(
                status: "404 Not Found",
                contentType: "text/plain; charset=utf-8",
                disposition: nil,
                body: Data("Not Found".utf8),
                headOnly: isHead
            )
        }
    }

    private static func parseRequestLine(_ request: String) -> (method: String, path: String) {
        guard let firstLine = request.split(separator: "\r\n", maxSplits: 1).first else {
            return ("GET", "/")
        }
        let parts = firstLine.split(separator: " ")
        let method = parts.first.map { String($0).uppercased() } ?? "GET"
        guard parts.count >= 2 else { return (method, "/") }
        let rawTarget = String(parts[1])
        let path = rawTarget.split(separator: "?", maxSplits: 1).first.map(String.init) ?? "/"
        return (method, path)
    }

    private static func httpResponse(
        status: String,
        contentType: String,
        disposition: String?,
        body: Data,
        headOnly: Bool
    ) -> Data {
        var headers = "HTTP/1.1 \(status)\r\n"
        headers += "Content-Type: \(contentType)\r\n"
        if let disposition {
            headers += "Content-Disposition: \(disposition)\r\n"
        }
        headers += "Content-Length: \(body.count)\r\n"
        headers += "Cache-Control: no-store, no-cache, must-revalidate\r\n"
        headers += "Connection: close\r\n\r\n"
        var out = Data(headers.utf8)
        if !headOnly {
            out.append(body)
        }
        return out
    }
}
