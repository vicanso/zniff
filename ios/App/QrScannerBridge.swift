@preconcurrency import AVFoundation
import CoreImage
import Foundation
import PhotosUI
import UIKit
import UniformTypeIdentifiers

/// Camera + Photo Library (`PHPickerViewController`) QR scanner bridge emitting `sync.qr_scanned` pairing URIs.
@MainActor
final class QrScannerBridge {
    private var activeController: QrScannerViewController?

    func presentScanner(
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<String, Error>) -> Void
    ) {
        guard let presenter else {
            completion(.failure(QrScannerError.noPresenter))
            return
        }

        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            let state: CameraAvailability = AVCaptureDevice.default(for: .video) != nil ? .ready : .unavailable
            presentScannerController(from: presenter, cameraState: state, completion: completion)
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self, weak presenter] granted in
                Task { @MainActor [weak self, weak presenter] in
                    guard let self, let presenter else {
                        completion(.failure(QrScannerError.noPresenter))
                        return
                    }
                    let state: CameraAvailability = granted
                        ? (AVCaptureDevice.default(for: .video) != nil ? .ready : .unavailable)
                        : .permissionDenied
                    self.presentScannerController(from: presenter, cameraState: state, completion: completion)
                }
            }
        case .denied, .restricted:
            presentScannerController(from: presenter, cameraState: .permissionDenied, completion: completion)
        @unknown default:
            presentScannerController(from: presenter, cameraState: .unavailable, completion: completion)
        }
    }

    private func presentScannerController(
        from presenter: UIViewController,
        cameraState: CameraAvailability,
        completion: @escaping @MainActor (Result<String, Error>) -> Void
    ) {
        if let existing = activeController {
            existing.dismiss(animated: false)
            activeController = nil
        }
        let controller = QrScannerViewController(cameraState: cameraState) { [weak self] result in
            Task { @MainActor [weak self] in
                self?.activeController = nil
                completion(result)
            }
        }
        controller.modalPresentationStyle = .fullScreen
        activeController = controller
        presenter.present(controller, animated: true)
    }
}

private enum CameraAvailability {
    case ready
    case permissionDenied
    case unavailable
}

private enum QrScannerLocale: Sendable {
    case zh
    case en

    static func current() -> QrScannerLocale {
        let prefsURL = AppGroupPaths.caDirectory().appendingPathComponent("mobile-prefs.json")
        if let data = try? Data(contentsOf: prefsURL),
           let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let rawLang = json["lang"] as? String {
            let trimmed = rawLang.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if trimmed.hasPrefix("zh") { return .zh }
            if trimmed.hasPrefix("en") { return .en }
        }
        if let preferred = Locale.preferredLanguages.first?.lowercased(), preferred.hasPrefix("zh") {
            return .zh
        }
        return .en
    }

    func text(_ zh: String, _ en: String) -> String {
        self == .zh ? zh : en
    }
}

private enum QrScannerError: LocalizedError {
    case noPresenter
    case permissionDenied
    case cameraUnavailable
    case cancelled
    case captureSetupFailed(String)

    var errorDescription: String? {
        let locale = QrScannerLocale.current()
        switch self {
        case .noPresenter:
            return locale.text(
                "无法定位用于打开二维码扫描器的页面。",
                "Unable to locate active UIViewController for QR scanner."
            )
        case .permissionDenied:
            return locale.text(
                "未获得相机权限，请在 iOS 设置中允许 zniff 访问相机，或点击下方「从相册选码」。",
                "Camera access was denied. Enable Camera access in iOS Settings or choose a QR image from Photos."
            )
        case .cameraUnavailable:
            return locale.text(
                "当前 iOS 设备或模拟器无可用相机，请点击下方「从相册选码」。",
                "No camera device is available on this iOS device or simulator. Choose a QR image from Photos."
            )
        case .cancelled:
            return locale.text("已取消扫码", "QR scan cancelled")
        case .captureSetupFailed(let detail):
            return locale.text("二维码扫描器初始化失败：\(detail)", "QR scanner setup failed: \(detail)")
        }
    }
}

private enum PhotoQrDecodeError: Error, Sendable {
    case unreadableImage
    case noQrFound
}

private struct PendingPhotoDecode {
    let token: UUID
    var pickerDismissed = false
    var outcome: Result<String, PhotoQrDecodeError>?
}

private final class QrMetadataRelay: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
    private let onCode: @Sendable (String) -> Void
    private let lock = NSLock()
    private var delivered = false

    init(onCode: @escaping @Sendable (String) -> Void) {
        self.onCode = onCode
    }

    func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        for obj in metadataObjects {
            guard let readable = obj as? AVMetadataMachineReadableCodeObject,
                  readable.type == .qr,
                  let value = readable.stringValue?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !value.isEmpty
            else { continue }
            lock.lock()
            let shouldEmit = !delivered
            if shouldEmit { delivered = true }
            lock.unlock()
            if shouldEmit { onCode(value) }
            return
        }
    }
}

@MainActor
private final class QrScannerViewController: UIViewController, PHPickerViewControllerDelegate {
    private let sessionQueue = DispatchQueue(label: "dev.zniff.app.qr-session")
    private let captureSession = AVCaptureSession()
    private let cameraState: CameraAvailability
    private let locale: QrScannerLocale

    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var metadataRelay: QrMetadataRelay?
    private var completion: (@MainActor (Result<String, Error>) -> Void)?
    private var sessionConfigured = false
    private var pendingPhotoDecode: PendingPhotoDecode?

    private let statusLabel = UILabel()
    private let photosButton = UIButton(type: .system)

    init(
        cameraState: CameraAvailability,
        completion: @escaping @MainActor (Result<String, Error>) -> Void
    ) {
        self.cameraState = cameraState
        self.locale = QrScannerLocale.current()
        self.completion = completion
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        configurePreviewAndChrome()
        configureInitialCameraState()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        stopSession()
    }

    private func configurePreviewAndChrome() {
        let preview = AVCaptureVideoPreviewLayer(session: captureSession)
        preview.videoGravity = .resizeAspectFill
        preview.frame = view.bounds
        view.layer.addSublayer(preview)
        previewLayer = preview

        let closeButton = makeCapsuleButton(
            title: locale.text("取消", "Cancel"),
            systemImage: nil,
            action: #selector(handleCancel)
        )
        configureCapsuleButton(
            photosButton,
            title: locale.text("从相册选码", "Photos"),
            systemImage: "photo.on.rectangle",
            action: #selector(handlePickPhoto)
        )

        let hintLabel = UILabel()
        hintLabel.text = locale.text("扫描桌面端 zniff 配对二维码", "Scan zniff Desktop Pairing QR")
        hintLabel.textColor = .white
        hintLabel.font = .preferredFont(forTextStyle: .headline)
        hintLabel.textAlignment = .center
        hintLabel.numberOfLines = 2
        hintLabel.translatesAutoresizingMaskIntoConstraints = false

        let frameGuide = makeFrameGuide()
        statusLabel.textColor = UIColor.white.withAlphaComponent(0.9)
        statusLabel.font = .preferredFont(forTextStyle: .subheadline)
        statusLabel.textAlignment = .center
        statusLabel.numberOfLines = 0
        statusLabel.isHidden = true
        statusLabel.translatesAutoresizingMaskIntoConstraints = false

        frameGuide.addSubview(statusLabel)
        view.addSubview(frameGuide)
        view.addSubview(hintLabel)
        view.addSubview(closeButton)
        view.addSubview(photosButton)
        activateChromeConstraints(frameGuide: frameGuide, hintLabel: hintLabel, closeButton: closeButton)
    }

    private func makeFrameGuide() -> UIView {
        let frameGuide = UIView()
        frameGuide.layer.borderColor = UIColor.systemBlue.cgColor
        frameGuide.layer.borderWidth = 2.5
        frameGuide.layer.cornerRadius = 16
        frameGuide.backgroundColor = .clear
        frameGuide.isUserInteractionEnabled = false
        frameGuide.translatesAutoresizingMaskIntoConstraints = false
        return frameGuide
    }

    private func activateChromeConstraints(frameGuide: UIView, hintLabel: UILabel, closeButton: UIButton) {
        let centerY = frameGuide.centerYAnchor.constraint(equalTo: view.centerYAnchor)
        centerY.priority = .defaultHigh
        let guideWidth = frameGuide.widthAnchor.constraint(equalToConstant: 240)
        guideWidth.priority = .defaultHigh
        let photosTop = photosButton.topAnchor.constraint(equalTo: frameGuide.bottomAnchor, constant: 28)
        photosTop.priority = .defaultHigh

        NSLayoutConstraint.activate([
            frameGuide.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            centerY,
            guideWidth,
            frameGuide.widthAnchor.constraint(lessThanOrEqualToConstant: 240),
            frameGuide.heightAnchor.constraint(equalTo: frameGuide.widthAnchor),
            frameGuide.topAnchor.constraint(greaterThanOrEqualTo: hintLabel.bottomAnchor, constant: 16),

            statusLabel.leadingAnchor.constraint(equalTo: frameGuide.leadingAnchor, constant: 16),
            statusLabel.trailingAnchor.constraint(equalTo: frameGuide.trailingAnchor, constant: -16),
            statusLabel.centerYAnchor.constraint(equalTo: frameGuide.centerYAnchor),

            hintLabel.topAnchor.constraint(greaterThanOrEqualTo: closeButton.bottomAnchor, constant: 12),
            hintLabel.bottomAnchor.constraint(equalTo: frameGuide.topAnchor, constant: -20),
            hintLabel.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            hintLabel.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),

            closeButton.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 16),
            closeButton.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -20),
            closeButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),

            photosButton.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            photosTop,
            photosButton.topAnchor.constraint(greaterThanOrEqualTo: frameGuide.bottomAnchor, constant: 16),
            photosButton.bottomAnchor.constraint(lessThanOrEqualTo: view.safeAreaLayoutGuide.bottomAnchor, constant: -16),
            photosButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
    }

    private func makeCapsuleButton(title: String, systemImage: String?, action: Selector) -> UIButton {
        let button = UIButton(type: .system)
        configureCapsuleButton(button, title: title, systemImage: systemImage, action: action)
        return button
    }

    private func configureCapsuleButton(_ button: UIButton, title: String, systemImage: String?, action: Selector) {
        var config = UIButton.Configuration.filled()
        config.title = title
        if let systemImage {
            config.image = UIImage(systemName: systemImage)
            config.imagePadding = 8
        }
        config.baseBackgroundColor = UIColor.black.withAlphaComponent(0.65)
        config.baseForegroundColor = .white
        config.cornerStyle = .capsule
        config.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 18, bottom: 10, trailing: 18)
        button.configuration = config
        button.translatesAutoresizingMaskIntoConstraints = false
        button.addTarget(self, action: action, for: .touchUpInside)
    }

    private func configureInitialCameraState() {
        switch cameraState {
        case .ready:
            configureCaptureSession()
        case .permissionDenied:
            showCameraFallback(QrScannerError.permissionDenied.localizedDescription)
        case .unavailable:
            showCameraFallback(QrScannerError.cameraUnavailable.localizedDescription)
        }
    }

    private func showCameraFallback(_ message: String) {
        statusLabel.text = message
        statusLabel.isHidden = false
    }

    private func configureCaptureSession() {
        guard let device = AVCaptureDevice.default(for: .video) else {
            showCameraFallback(QrScannerError.cameraUnavailable.localizedDescription)
            return
        }
        do {
            let input = try AVCaptureDeviceInput(device: device)
            guard captureSession.canAddInput(input) else {
                showCameraFallback(QrScannerError.captureSetupFailed("Cannot attach video input").localizedDescription)
                return
            }
            captureSession.addInput(input)

            let output = AVCaptureMetadataOutput()
            guard captureSession.canAddOutput(output) else {
                showCameraFallback(QrScannerError.captureSetupFailed("Cannot attach metadata output").localizedDescription)
                return
            }
            captureSession.addOutput(output)

            let relay = QrMetadataRelay { [weak self] code in
                Task { @MainActor [weak self] in
                    UINotificationFeedbackGenerator().notificationOccurred(.success)
                    self?.finish(with: .success(code))
                }
            }
            metadataRelay = relay
            output.setMetadataObjectsDelegate(relay, queue: sessionQueue)
            if output.availableMetadataObjectTypes.contains(.qr) {
                output.metadataObjectTypes = [.qr]
            }
            sessionConfigured = true
            startSessionIfConfigured()
        } catch {
            showCameraFallback(QrScannerError.captureSetupFailed(error.localizedDescription).localizedDescription)
        }
    }

    private func startSessionIfConfigured() {
        guard sessionConfigured else { return }
        let session = captureSession
        sessionQueue.async {
            if !session.isRunning { session.startRunning() }
        }
    }

    private func stopSession() {
        let session = captureSession
        sessionQueue.async {
            if session.isRunning { session.stopRunning() }
        }
    }

    @objc private func handleCancel() {
        finish(with: .failure(QrScannerError.cancelled))
    }

    @objc private func handlePickPhoto() {
        stopSession()
        var config = PHPickerConfiguration()
        config.filter = .images
        config.selectionLimit = 1
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = self
        present(picker, animated: true)
    }

    nonisolated func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        guard let provider = results.first?.itemProvider else {
            Task { @MainActor [weak self] in
                picker.dismiss(animated: true) { [weak self] in self?.startSessionIfConfigured() }
            }
            return
        }

        let token = UUID()
        Task { @MainActor [weak self] in
            self?.beginPhotoDismissal(picker: picker, token: token)
        }

        let typeId = provider.hasItemConformingToTypeIdentifier(UTType.image.identifier)
            ? UTType.image.identifier
            : provider.registeredTypeIdentifiers.first
        guard let typeId else {
            Task { @MainActor [weak self] in
                self?.receivePhotoDecodeOutcome(.failure(.unreadableImage), for: token)
            }
            return
        }

        provider.loadDataRepresentation(forTypeIdentifier: typeId) { [weak self] data, _ in
            let outcome = Self.decodeOutcome(from: data)
            Task { @MainActor [weak self] in
                self?.receivePhotoDecodeOutcome(outcome, for: token)
            }
        }
    }

    private func beginPhotoDismissal(picker: PHPickerViewController, token: UUID) {
        if pendingPhotoDecode?.token != token {
            pendingPhotoDecode = PendingPhotoDecode(token: token)
        }
        picker.dismiss(animated: true) { [weak self] in
            guard let self, var pending = self.pendingPhotoDecode, pending.token == token else { return }
            pending.pickerDismissed = true
            self.pendingPhotoDecode = pending
            if let outcome = pending.outcome {
                self.pendingPhotoDecode = nil
                self.handlePhotoDecodeOutcome(outcome)
            }
        }
    }

    private func receivePhotoDecodeOutcome(_ outcome: Result<String, PhotoQrDecodeError>, for token: UUID) {
        var pending = pendingPhotoDecode ?? PendingPhotoDecode(token: token)
        guard pending.token == token else { return }
        pending.outcome = outcome
        pendingPhotoDecode = pending
        if pending.pickerDismissed {
            pendingPhotoDecode = nil
            handlePhotoDecodeOutcome(outcome)
        }
    }

    private func handlePhotoDecodeOutcome(_ outcome: Result<String, PhotoQrDecodeError>) {
        guard completion != nil else { return }
        switch outcome {
        case .success(let code):
            UINotificationFeedbackGenerator().notificationOccurred(.success)
            finish(with: .success(code))
        case .failure(let error):
            let (title, message): (String, String) = switch error {
            case .noQrFound:
                (
                    locale.text("未识别到二维码", "No QR Code Found"),
                    locale.text(
                        "所选图片中未检测到有效二维码，请换一张图片或使用相机扫描。",
                        "The selected photo does not contain a readable QR code. Try another photo or scan with the camera."
                    )
                )
            case .unreadableImage:
                (
                    locale.text("无法读取图片", "Unable to Load Photo"),
                    locale.text(
                        "无法读取所选图片，请重新选择。",
                        "Unable to load the selected photo. Please try again."
                    )
                )
            }
            let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
            alert.addAction(UIAlertAction(title: locale.text("好", "OK"), style: .default) { [weak self] _ in
                self?.startSessionIfConfigured()
            })
            present(alert, animated: true)
        }
    }

    private nonisolated static func decodeOutcome(from data: Data?) -> Result<String, PhotoQrDecodeError> {
        guard let data, !data.isEmpty else { return .failure(.unreadableImage) }
        return decodeQRCode(from: data).map(Result.success) ?? .failure(.noQrFound)
    }

    private nonisolated static func decodeQRCode(from imageData: Data) -> String? {
        guard let baseImage = CIImage(data: imageData, options: [.applyOrientationProperty: true])
            ?? CIImage(data: imageData),
              let detector = CIDetector(
                ofType: CIDetectorTypeQRCode,
                context: nil,
                options: [CIDetectorAccuracy: CIDetectorAccuracyHigh]
              )
        else { return nil }

        if let found = firstQRString(detector: detector, image: baseImage) { return found }
        if let invertFilter = CIFilter(name: "CIColorInvert") {
            invertFilter.setValue(baseImage, forKey: kCIInputImageKey)
            if let inverted = invertFilter.outputImage,
               let found = firstQRString(detector: detector, image: inverted) {
                return found
            }
        }
        return nil
    }

    private nonisolated static func firstQRString(detector: CIDetector, image: CIImage) -> String? {
        for feature in detector.features(in: image) {
            if let qr = feature as? CIQRCodeFeature,
               let text = qr.messageString?.trimmingCharacters(in: .whitespacesAndNewlines),
               !text.isEmpty {
                return text
            }
        }
        return nil
    }

    private func finish(with result: Result<String, Error>) {
        guard let completion else { return }
        self.completion = nil
        stopSession()
        dismiss(animated: true) {
            Task { @MainActor in completion(result) }
        }
    }
}
