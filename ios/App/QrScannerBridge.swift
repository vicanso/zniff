@preconcurrency import AVFoundation
import Foundation
import UIKit

/// Camera QR scanner bridge (`AVCaptureSession`) emitting `sync.qr_scanned` pairing URIs.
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
            presentCameraController(from: presenter, completion: completion)
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self, weak presenter] granted in
                Task { @MainActor [weak self, weak presenter] in
                    guard let self else { return }
                    if granted {
                        self.presentCameraController(from: presenter, completion: completion)
                    } else {
                        completion(.failure(QrScannerError.permissionDenied))
                    }
                }
            }
        case .denied, .restricted:
            completion(.failure(QrScannerError.permissionDenied))
        @unknown default:
            completion(.failure(QrScannerError.cameraUnavailable))
        }
    }

    private func presentCameraController(
        from presenter: UIViewController?,
        completion: @escaping @MainActor (Result<String, Error>) -> Void
    ) {
        guard let presenter else {
            completion(.failure(QrScannerError.noPresenter))
            return
        }
        guard AVCaptureDevice.default(for: .video) != nil else {
            completion(.failure(QrScannerError.cameraUnavailable))
            return
        }

        if let existing = activeController {
            existing.dismiss(animated: false)
            activeController = nil
        }

        let controller = QrScannerViewController { [weak self] result in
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

private enum QrScannerError: LocalizedError {
    case noPresenter
    case permissionDenied
    case cameraUnavailable
    case cancelled
    case captureSetupFailed(String)

    var errorDescription: String? {
        switch self {
        case .noPresenter:
            return "Unable to locate active UIViewController for QR scanner"
        case .permissionDenied:
            return "Camera access was denied. Enable Camera access in iOS Settings to scan pairing QR codes."
        case .cameraUnavailable:
            return "No camera device is available on this iOS device or simulator."
        case .cancelled:
            return "QR scan cancelled"
        case .captureSetupFailed(let detail):
            return "QR scanner setup failed: \(detail)"
        }
    }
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
            else {
                continue
            }
            lock.lock()
            let shouldEmit = !delivered
            if shouldEmit {
                delivered = true
            }
            lock.unlock()
            if shouldEmit {
                onCode(value)
            }
            return
        }
    }
}

@MainActor
private final class QrScannerViewController: UIViewController {
    private let sessionQueue = DispatchQueue(label: "dev.zniff.app.qr-session")
    private let captureSession = AVCaptureSession()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var metadataRelay: QrMetadataRelay?
    private var completion: (@MainActor (Result<String, Error>) -> Void)?

    init(completion: @escaping @MainActor (Result<String, Error>) -> Void) {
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
        configureCaptureSession()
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

        let closeButton = UIButton(type: .system)
        var config = UIButton.Configuration.filled()
        config.title = "Cancel"
        config.baseBackgroundColor = UIColor.black.withAlphaComponent(0.65)
        config.baseForegroundColor = .white
        config.cornerStyle = .capsule
        closeButton.configuration = config
        closeButton.translatesAutoresizingMaskIntoConstraints = false
        closeButton.addTarget(self, action: #selector(handleCancel), for: .touchUpInside)

        let hintLabel = UILabel()
        hintLabel.text = "Scan zniff Desktop Pairing QR"
        hintLabel.textColor = .white
        hintLabel.font = .preferredFont(forTextStyle: .headline)
        hintLabel.textAlignment = .center
        hintLabel.translatesAutoresizingMaskIntoConstraints = false

        let frameGuide = UIView()
        frameGuide.layer.borderColor = UIColor.systemBlue.cgColor
        frameGuide.layer.borderWidth = 2.5
        frameGuide.layer.cornerRadius = 16
        frameGuide.backgroundColor = .clear
        frameGuide.isUserInteractionEnabled = false
        frameGuide.translatesAutoresizingMaskIntoConstraints = false

        view.addSubview(frameGuide)
        view.addSubview(hintLabel)
        view.addSubview(closeButton)

        NSLayoutConstraint.activate([
            frameGuide.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            frameGuide.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            frameGuide.widthAnchor.constraint(equalToConstant: 240),
            frameGuide.heightAnchor.constraint(equalToConstant: 240),

            hintLabel.bottomAnchor.constraint(equalTo: frameGuide.topAnchor, constant: -24),
            hintLabel.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            hintLabel.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),

            closeButton.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 16),
            closeButton.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -20),
            closeButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44),
        ])
    }

    private func configureCaptureSession() {
        guard let device = AVCaptureDevice.default(for: .video) else {
            finish(with: .failure(QrScannerError.cameraUnavailable))
            return
        }
        do {
            let input = try AVCaptureDeviceInput(device: device)
            guard captureSession.canAddInput(input) else {
                finish(with: .failure(QrScannerError.captureSetupFailed("Cannot attach video input")))
                return
            }
            captureSession.addInput(input)

            let output = AVCaptureMetadataOutput()
            guard captureSession.canAddOutput(output) else {
                finish(with: .failure(QrScannerError.captureSetupFailed("Cannot attach metadata output")))
                return
            }
            captureSession.addOutput(output)

            let relay = QrMetadataRelay { [weak self] code in
                Task { @MainActor [weak self] in
                    let feedback = UINotificationFeedbackGenerator()
                    feedback.notificationOccurred(.success)
                    self?.finish(with: .success(code))
                }
            }
            metadataRelay = relay
            output.setMetadataObjectsDelegate(relay, queue: sessionQueue)
            if output.availableMetadataObjectTypes.contains(.qr) {
                output.metadataObjectTypes = [.qr]
            }

            let session = captureSession
            sessionQueue.async {
                session.startRunning()
            }
        } catch {
            finish(with: .failure(QrScannerError.captureSetupFailed(error.localizedDescription)))
        }
    }

    private func stopSession() {
        let session = captureSession
        sessionQueue.async {
            if session.isRunning {
                session.stopRunning()
            }
        }
    }

    @objc private func handleCancel() {
        finish(with: .failure(QrScannerError.cancelled))
    }

    private func finish(with result: Result<String, Error>) {
        guard let completion else { return }
        self.completion = nil
        stopSession()
        dismiss(animated: true) {
            Task { @MainActor in
                completion(result)
            }
        }
    }
}
