# zniff Android Shell (`android/`)

Gradle Kotlin DSL host shell for **zniff** on Android (API 26–35), embedding the shared NSH 0.10 UI (`zniff-mobile` via `nsh.aar` + `libnsh.so`) and the userspace TUN MITM engine (`zniff-tun` via `libzniff_tun.so`).

## Architecture

- **`dev.zniff.tun.ZniffTunBridge`** (`app/src/main/java/dev/zniff/tun/ZniffTunBridge.kt`)
  - Loads `libzniff_tun.so` and exposes all 12 `@JvmStatic external fun` JNI entry points matching `crates/zniff-tun/src/jni_bridge.rs` 1:1.
  - Translates `zniff-mobile` command payloads into `zniff-tun` `TunConfig`, `CaptureMode`, and `RulesReloadPayload` JSON schemas (`TunJsonPayloads`).
- **`dev.zniff.app.ZniffVpnService`** (`app/src/main/java/dev/zniff/app/ZniffVpnService.kt`)
  - Foreground `VpnService` (`foregroundServiceType="specialUse"`) with persistent capture notification displaying live flow/byte metrics and a quick **Stop** action.
  - Configures TUN (`10.0.0.2/24`, `fd7a:115c:a1e0::2/64`, FakeDNS routes), guards against self-loops (`addDisallowedApplication(packageName)` or self-excluded `addAllowedApplication`), detaches `ParcelFileDescriptor` into `ZniffTunBridge.nativeStartFd`, and polls memory pressure (`nativeReportMemory`) & ring log updates (`nativeStatsJson`).
- **`dev.zniff.app.HostBridgeDispatcher` & `MainActivity`** (`app/src/main/java/dev/zniff/app/`)
  - Embeds `com.longbridge.nsh.NshView`, exports `ZNIFF_DATA_DIR` (`filesDir/zniff`) before initialization, and wires all 12 `HostCommand` handlers (`vpn.{start,stop,status,set_mode,reload_rules,clear_ring}`, `ca.{install,import_p12,export_p12}`, `sync.{scan_qr,mdns_discover}`, `share.export_har`) and 6 `HostEvent` channels from `crates/zniff-mobile/src/host_bridge.rs`.
  - Uses `KeyChain.createInstallIntent()` + `AndroidCAStore` probe, `NsdManager` (`_zniff._tcp.`), ZXing QR scanner + `zniff://pair?...` deep-link handler, `ActivityResultContracts.OpenDocument` PKCS#12 importer, and `FileProvider` (`${applicationId}.fileprovider`) sharing.

## Product Flavors (`play` vs `github`)

| Flavor | Manifest Permissions | App Filtering | CA Trust Helper |
| :--- | :--- | :--- | :--- |
| **`play`** | Minimal permissions, **no** `QUERY_ALL_PACKAGES` (Google Play `VpnService` compliant) | Manual package allowlist entry or full-device capture | Non-root `KeyChain` user CA + `network_security_config.xml` guidance |
| **`github`** | Includes `QUERY_ALL_PACKAGES` | Full installed-app picker (`PackageManager`) | Non-root `KeyChain` + Root/Magisk/Shizuku `/apex/com.android.conscrypt/cacerts` helper |

## Prerequisites

1. **Android SDK & NDK**:
   - `ANDROID_HOME` (or `ANDROID_SDK_ROOT`) with Android Platform `android-35` and Build-Tools `35.0.x`
   - Android NDK (`ANDROID_NDK_HOME` or `$ANDROID_HOME/ndk/<version>`)
   - JDK 17+
   - Gradle 8.9+ (`gradle` in `PATH` or `./gradlew` inside `android/`)
2. **Rust Android Tooling**:
   ```sh
   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
   cargo install cargo-ndk
   ```
3. **NSH Android Runtime (`nsh.aar`)**:
   - Generate or obtain `nsh.aar` matching NSH `0.10.1` (e.g. via `NSH_AAR=/path/to/nsh.aar` or `--nsh-aar /path/to/nsh.aar`).
   - `scripts/build-android.sh` stages `nsh.aar` into `android/app/libs/nsh.aar`.

## Building

```sh
# Build signed GitHub release APKs (per-ABI + universal) with version overrides
ANDROID_KEYSTORE_FILE=/path/to/zniff-release.jks \
ANDROID_KEYSTORE_PASSWORD=... \
ANDROID_KEY_ALIAS=zniff \
ANDROID_KEY_PASSWORD=... \
scripts/build-android.sh --flavor github --format apk --split-apk \
  --version-name 0.7.2 --version-code 7025000

# Build Rust JNI libraries + unsigned GitHub release APK (arm64-v8a, armeabi-v7a, x86_64)
scripts/build-android.sh --flavor github --format apk

# Build Google Play release App Bundle (AAB) for arm64-v8a + armeabi-v7a
scripts/build-android.sh --flavor play --abi arm64-v8a,armeabi-v7a --format aab

# Build only Rust native libraries (useful before opening android/ in Android Studio)
scripts/build-android.sh --rust-only --abi arm64-v8a

# Verify XML manifests, build script syntax, and 1:1 Rust<->Kotlin bridge contracts (no SDK needed)
scripts/verify-android-shell.sh
```

Release signing reads Gradle properties (`-Pzniff.keystoreFile`, `-Pzniff.keystorePassword`, `-Pzniff.keyAlias`, `-Pzniff.keyPassword`) or environment variables (`ANDROID_KEYSTORE_FILE`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`). When omitted, debug builds and unsigned local release builds continue to work without a keystore.

## Notes on Android 7+ & 14+ HTTPS Inspection

- Android 7.0+ (API 24+) apps ignore user-installed CA certificates by default unless they opt in via `res/xml/network_security_config.xml` (`<debug-overrides>`).
- On Android 14+ (API 34+), system root certificates live in the read-only Conscrypt APEX (`/apex/com.android.conscrypt/cacerts`). The `github` flavor generates the `subject_hash_old` (`<hash>.0`) script for Magisk/Shizuku/root tmpfs injection when inspecting release APKs.
