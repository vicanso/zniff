import Foundation
import UIKit
import UniformTypeIdentifiers

/// Handles HAR / `.p12` sharing via `UIActivityViewController` and `.p12` import via `UIDocumentPickerViewController`.
@MainActor
final class ShareBridge: NSObject, UIDocumentPickerDelegate {
    private enum ShareBridgeError: LocalizedError {
        case noPresenter
        case emptyPayload
        case cancelled
        case unreadableFile(String)

        var errorDescription: String? {
            switch self {
            case .noPresenter:
                return "Unable to locate presenting UIViewController"
            case .emptyPayload:
                return "Export payload is empty"
            case .cancelled:
                return "Operation cancelled"
            case .unreadableFile(let detail):
                return "Failed to read selected .p12 file: \(detail)"
            }
        }
    }

    private var pendingImportCompletion: (@MainActor (Result<[String: Any], Error>) -> Void)?
    private var pendingImportPassword: String = ""

    func exportHAR(
        filename: String,
        harJSON: String,
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        let data = Data(harJSON.utf8)
        guard !data.isEmpty else {
            completion(.failure(ShareBridgeError.emptyPayload))
            return
        }
        let cleanName = sanitizeFilename(filename, defaultName: "zniff-mobile.har", expectedExt: "har")
        presentActivityShare(data: data, filename: cleanName, from: presenter, completion: completion)
    }

    func exportP12(
        filename: String,
        p12Base64: String,
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        guard let data = Data(base64Encoded: p12Base64, options: .ignoreUnknownCharacters), !data.isEmpty else {
            completion(.failure(Pkcs12ImportError.invalidBase64))
            return
        }
        let cleanName = sanitizeFilename(filename, defaultName: "zniff-ca.p12", expectedExt: "p12")
        presentActivityShare(data: data, filename: cleanName, from: presenter, completion: completion)
    }

    func importP12(
        password: String,
        inlineBase64: String?,
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        if let inlineBase64, !inlineBase64.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            guard let data = Data(base64Encoded: inlineBase64, options: .ignoreUnknownCharacters), !data.isEmpty else {
                completion(.failure(Pkcs12ImportError.invalidBase64))
                return
            }
            finishImport(data: data, filename: "zniff-ca.p12", password: password, completion: completion)
            return
        }

        guard let presenter else {
            completion(.failure(ShareBridgeError.noPresenter))
            return
        }

        pendingImportCompletion = completion
        pendingImportPassword = password

        let types: [UTType] = [
            .pkcs12,
            UTType(filenameExtension: "p12"),
            UTType(filenameExtension: "pfx"),
        ].compactMap { $0 }

        let picker = UIDocumentPickerViewController(forOpeningContentTypes: types, asCopy: true)
        picker.delegate = self
        picker.allowsMultipleSelection = false
        presenter.present(picker, animated: true)
    }

    // MARK: - UIDocumentPickerDelegate

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let completion = pendingImportCompletion else { return }
        let password = pendingImportPassword
        pendingImportCompletion = nil
        pendingImportPassword = ""

        guard let url = urls.first else {
            completion(.failure(ShareBridgeError.cancelled))
            return
        }

        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed {
                url.stopAccessingSecurityScopedResource()
            }
        }

        do {
            let data = try Data(contentsOf: url)
            finishImport(data: data, filename: url.lastPathComponent, password: password, completion: completion)
        } catch {
            completion(.failure(ShareBridgeError.unreadableFile(error.localizedDescription)))
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        guard let completion = pendingImportCompletion else { return }
        pendingImportCompletion = nil
        pendingImportPassword = ""
        completion(.failure(ShareBridgeError.cancelled))
    }

    // MARK: - Helpers

    private func finishImport(
        data: Data,
        filename: String,
        password: String,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        do {
            let imported = try Pkcs12CaImporter.importBundle(
                data,
                password: password,
                into: AppGroupPaths.caDirectory()
            )
            completion(.success([
                "ok": true,
                "filename": filename,
                "p12_base64": data.base64EncodedString(),
                "cert_der_base64": imported.certDER.base64EncodedString(),
                "trusted": imported.trustedByOS,
            ]))
        } catch {
            completion(.failure(error))
        }
    }

    private func presentActivityShare(
        data: Data,
        filename: String,
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<[String: Any], Error>) -> Void
    ) {
        guard let presenter else {
            completion(.failure(ShareBridgeError.noPresenter))
            return
        }

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("zniff-share-\(UUID().uuidString)", isDirectory: true)
        let fileURL = tempDir.appendingPathComponent(filename)

        do {
            try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
            try data.write(to: fileURL, options: .atomic)
        } catch {
            completion(.failure(error))
            return
        }

        let activity = UIActivityViewController(activityItems: [fileURL], applicationActivities: nil)
        if let popover = activity.popoverPresentationController {
            popover.sourceView = presenter.view
            popover.sourceRect = CGRect(
                x: presenter.view.bounds.midX,
                y: presenter.view.bounds.midY,
                width: 1,
                height: 1
            )
            popover.permittedArrowDirections = []
        }

        activity.completionWithItemsHandler = { _, completed, _, activityError in
            try? FileManager.default.removeItem(at: tempDir)
            Task { @MainActor in
                if let activityError {
                    completion(.failure(activityError))
                } else {
                    completion(.success([
                        "ok": true,
                        "completed": completed,
                        "filename": filename,
                    ]))
                }
            }
        }
        presenter.present(activity, animated: true)
    }

    private func sanitizeFilename(_ raw: String, defaultName: String, expectedExt: String) -> String {
        let base = URL(fileURLWithPath: raw).lastPathComponent
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "..", with: "")
        let candidate = base.isEmpty ? defaultName : base
        if candidate.lowercased().hasSuffix(".\(expectedExt)") {
            return candidate
        }
        return "\(candidate).\(expectedExt)"
    }
}
