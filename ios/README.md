# zniff iOS Shell (`ios/`)

Thin native iOS / iPadOS shell hosting the shared Rust NSH UI (`zniff-mobile` via `NativeShell.xcframework`) and the `NEPacketTunnelProvider` VPN capture extension (`zniff-tun` via `libzniff_tun.a`).

## Targets & Identifiers

| Target | Type | Bundle ID | Entitlements | Primary Role |
| :--- | :--- | :--- | :--- | :--- |
| `ZniffApp` | Application | `dev.zniff.app` | `App/ZniffApp.entitlements` | Hosts `NshAppView`, `HostBridgeDispatcher`, `.mobileconfig` loopback server, Bonjour discovery, QR scanner, HAR/PKCS#12 share/import, and `NETunnelProviderManager` IPC. |
| `ZniffPacketTunnel` | Network Extension | `dev.zniff.app.tunnel` | `PacketTunnel/PacketTunnel.entitlements` | Bridges `NEPacketTunnelFlow` L3 packets to `zniff_tun` C-ABI (`zniff_tun.h`), enforces the 50 MB Jetsam ceiling via `os_proc_available_memory()` + `task_vm_info`, and writes cross-process ring segments into the shared App Group. |

- **App Group**: `group.dev.zniff.app` (shared `ca_dir` at `<group>/Library/Application Support/zniff` and `ring_dir` at `<group>/Library/Application Support/zniff/ring`).
- **NetworkExtension capability**: `packet-tunnel-provider` on **both** `dev.zniff.app` and `dev.zniff.app.tunnel` (requires separate App IDs and provisioning profiles with the Network Extension entitlement approved by Apple Developer).

## Directory Layout

- `ios/project.yml`: XcodeGen specification for `ZniffApp` and `ZniffPacketTunnel`.
- `ios/App/`:
  - `AppDelegate.swift`: App lifecycle, `ZNIFF_DATA_DIR` App Group wiring, `zniff://pair?...` deep link handling, foreground CA trust refresh.
  - `ZniffAppHost.swift`: `ZniffHostSurface` wrapper around `NativeShell.NshAppView` (`#if canImport(NativeShell)` with clean simulator fallback so `swiftc -typecheck` succeeds standalone).
  - `HostBridgeDispatcher.swift`: 1:1 dispatcher for all 12 `HostCommand` methods and 6 `HostEvent` channels in `crates/zniff-mobile/src/host_bridge.rs`.
  - `Pkcs12CaImporter.swift`: unlocks PKCS#12 (`.p12`) bundles via `SecPKCS12Import`, verifies X.509 `BasicConstraints` `cA == true`, converts EC X9.63 / RSA PKCS#1 keys into PEM accepted by `zniff-core`, and atomically writes `ca.crt`/`ca.key` (`0600`) into the App Group.
  - `TunnelManager.swift`: `NETunnelProviderManager` preferences, start/stop, `sendProviderMessage` IPC (`reload_rules`, `set_mode`, `clear_ring`, `stats`), offline `seg-*.ring` cleanup, Darwin ring notifications.
  - `LocalProfileServer.swift`: `Network.NWListener` HTTP server on `127.0.0.1:0` serving `zniff-ca.mobileconfig` (`application/x-apple-aspen-config`) to Safari.
  - `BonjourDiscovery.swift`: `Network.NWBrowser` discovering `_zniff._tcp` desktop instances (`sync.mdns_discovered`).
  - `QrScannerBridge.swift`: `AVCaptureSession` QR camera scanner (`sync.qr_scanned`).
  - `ShareBridge.swift`: `UIActivityViewController` (`.har` / `.p12` export) and `UIDocumentPickerViewController` (`.p12` import with `SecPKCS12Import` passphrase check).
- `ios/PacketTunnel/`:
  - `ZniffTun-Bridging-Header.h`: imports `../../crates/zniff-tun/include/zniff_tun.h`.
  - `TunPayloads.swift`: Codable `TunConfig` / `CaptureMode` / `RulesReloadPayload` contracts and `@unchecked Sendable` handle/monitor wrappers.
  - `PacketTunnelProvider.swift`: `NEPacketTunnelProvider` implementation, App Group resolution, L3 packet pump, `handleAppMessage` IPC, and 50 MB Jetsam memory monitor (`zniff_tun_report_memory`).

## Prerequisites

1. Xcode with iOS SDK (`xcrun --sdk iphonesimulator --show-sdk-path`).
2. Rust iOS targets (for compiling `libzniff_tun.a` and `libzniff_mobile.a`):
   ```sh
   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
   ```
3. Optional tools for full `.xcodeproj` generation and `.app` / `.ipa` packaging:
   - `brew install xcodegen`
   - `NativeShell.xcframework` (from NSH iOS runtime distribution; set `ZNIFF_NATIVE_SHELL_XCFRAMEWORK=/path/to/NativeShell.xcframework` when staging).

## Build & Verification

Run static checks (plists, Swift 5 + Swift 6 typecheck, C-ABI & HostBridge contract parity):

```sh
scripts/build-ios.sh --check
scripts/verify-ios-shell.sh
```

Compile Rust static libraries for iOS Simulator (`aarch64-apple-ios-sim`) or Device (`aarch64-apple-ios`) and stage `ios/Frameworks/`:

```sh
scripts/build-ios.sh --simulator
# or for device + simulator:
scripts/build-ios.sh --all
```

Generate the Xcode project with XcodeGen (once `xcodegen` and `NativeShell.xcframework` are present):

```sh
cd ios
xcodegen generate
xcodebuild -project Zniff.xcodeproj -scheme ZniffApp -destination 'generic/platform=iOS Simulator' build
```

## On-Device Notes

- **NetworkExtension Entitlement**: Physical iOS device builds require Apple-approved `com.apple.developer.networking.networkextension` (`packet-tunnel-provider`) provisioning profiles for both `dev.zniff.app` and `dev.zniff.app.tunnel`.
- **Root CA Trust**: After tapping **Install CA Profile** in Settings, Safari downloads `zniff-ca.mobileconfig` from the local loopback server. After installing the profile in **Settings -> General -> VPN & Device Management**, enable full trust under **Settings -> General -> About -> Certificate Trust Settings**.
