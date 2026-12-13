import UIKit

@main
@MainActor
final class AppDelegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?
    private var appHost: ZniffAppHost?

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        AppGroupPaths.configureRustEnvironment()

        let host = ZniffAppHost()
        let rootVC = ZniffRootViewController(appHost: host)

        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = rootVC
        window.makeKeyAndVisible()

        self.appHost = host
        self.window = window

        if let launchURL = launchOptions?[.url] as? URL {
            host.dispatcher.handleIncomingPairingURL(launchURL)
        }
        return true
    }

    func applicationDidBecomeActive(_ application: UIApplication) {
        appHost?.dispatcher.refreshStatusAndTrust()
    }

    func application(
        _ app: UIApplication,
        open url: URL,
        options: [UIApplication.OpenURLOptionsKey: Any] = [:]
    ) -> Bool {
        appHost?.dispatcher.handleIncomingPairingURL(url)
        return true
    }
}
