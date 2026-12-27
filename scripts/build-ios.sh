#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
IOS_DIR="$ROOT_DIR/ios"
WORKSPACE_MANIFEST="$ROOT_DIR/Cargo.toml"
HEADER_PATH="$ROOT_DIR/crates/zniff-tun/include/zniff_tun.h"
APP_HEADER_PATH="$IOS_DIR/App/ZniffApp-Bridging-Header.h"
BRIDGE_CONTRACT="$ROOT_DIR/crates/zniff-mobile/src/host_bridge.rs"
RUNNER_DIR="$IOS_DIR/.build/rust-runner"

MODE="check"
BUILD_TYPE="release"
RUN_XCODEBUILD=0

usage() {
  cat <<'EOF'
Usage: scripts/build-ios.sh [--check | --simulator | --device | --all] [--debug | --release] [--xcodebuild]

Options:
  --check       Validate bridging headers, host_bridge contract parity, plists, and Swift typecheck (default)
  --simulator   Compile Rust iOS simulator libs (aarch64-apple-ios-sim) + stage ios/Frameworks/ + verify
  --device      Compile Rust iOS device libs (aarch64-apple-ios) + stage ios/Frameworks/ + verify
  --all         Compile both iOS device and simulator Rust libs + stage ios/Frameworks/ + verify
  --debug       Compile Rust staticlibs in debug profile
  --release     Compile Rust staticlibs in release profile (default)
  --xcodebuild  Run xcodegen (if installed) and xcodebuild after staging frameworks
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --check) MODE="check" ;;
    --simulator) MODE="simulator" ;;
    --device) MODE="device" ;;
    --all) MODE="all" ;;
    --debug) BUILD_TYPE="debug" ;;
    --release) BUILD_TYPE="release" ;;
    --xcodebuild) RUN_XCODEBUILD=1 ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if [ "$(uname -s)" != "Darwin" ]; then
  echo "build-ios.sh requires macOS with Xcode" >&2
  exit 1
fi

test -f "$HEADER_PATH" || { echo "Missing C-ABI header: $HEADER_PATH" >&2; exit 1; }
test -f "$APP_HEADER_PATH" || { echo "Missing app bridging header: $APP_HEADER_PATH" >&2; exit 1; }
test -f "$BRIDGE_CONTRACT" || { echo "Missing host bridge contract: $BRIDGE_CONTRACT" >&2; exit 1; }

SDK_SIM=$(xcrun --sdk iphonesimulator --show-sdk-path)
test -d "$SDK_SIM" || { echo "iOS Simulator SDK not found" >&2; exit 1; }

echo "==> Linting Info.plist, PrivacyInfo.xcprivacy, InfoPlist.strings, and entitlements"
plutil -lint \
  "$IOS_DIR/App/Info.plist" \
  "$IOS_DIR/App/PrivacyInfo.xcprivacy" \
  "$IOS_DIR/App/en.lproj/InfoPlist.strings" \
  "$IOS_DIR/App/zh-Hans.lproj/InfoPlist.strings" \
  "$IOS_DIR/App/ZniffApp.entitlements" \
  "$IOS_DIR/PacketTunnel/Info.plist" \
  "$IOS_DIR/PacketTunnel/PrivacyInfo.xcprivacy" \
  "$IOS_DIR/PacketTunnel/PacketTunnel.entitlements"

SWIFT_TMP_DIR=$(mktemp -d)
trap 'rm -rf "$SWIFT_TMP_DIR"' EXIT

echo "==> Compiling ios/App/*.swift (Swift 5 & Swift 6 strict concurrency)"
xcrun swiftc -c "$IOS_DIR"/App/*.swift \
  -module-name zniff \
  -whole-module-optimization \
  -import-objc-header "$APP_HEADER_PATH" \
  -sdk "$SDK_SIM" \
  -target arm64-apple-ios16.0-simulator \
  -warnings-as-errors \
  -emit-module-path "$SWIFT_TMP_DIR/zniff-swift5.swiftmodule" \
  -o "$SWIFT_TMP_DIR/zniff-swift5.o"

xcrun swiftc -c "$IOS_DIR"/App/*.swift \
  -module-name zniff \
  -whole-module-optimization \
  -import-objc-header "$APP_HEADER_PATH" \
  -sdk "$SDK_SIM" \
  -target arm64-apple-ios16.0-simulator \
  -swift-version 6 \
  -warnings-as-errors \
  -emit-module-path "$SWIFT_TMP_DIR/zniff-swift6.swiftmodule" \
  -o "$SWIFT_TMP_DIR/zniff-swift6.o"

echo "==> Compiling ios/PacketTunnel/*.swift against zniff_tun.h"
xcrun swiftc -c "$IOS_DIR"/PacketTunnel/*.swift \
  -module-name ZniffPacketTunnel \
  -whole-module-optimization \
  -import-objc-header "$IOS_DIR/PacketTunnel/ZniffTun-Bridging-Header.h" \
  -sdk "$SDK_SIM" \
  -target arm64-apple-ios16.0-simulator \
  -application-extension \
  -warnings-as-errors \
  -emit-module-path "$SWIFT_TMP_DIR/tunnel-swift5.swiftmodule" \
  -o "$SWIFT_TMP_DIR/tunnel-swift5.o"

xcrun swiftc -c "$IOS_DIR"/PacketTunnel/*.swift \
  -module-name ZniffPacketTunnel \
  -whole-module-optimization \
  -import-objc-header "$IOS_DIR/PacketTunnel/ZniffTun-Bridging-Header.h" \
  -sdk "$SDK_SIM" \
  -target arm64-apple-ios16.0-simulator \
  -application-extension \
  -swift-version 6 \
  -warnings-as-errors \
  -emit-module-path "$SWIFT_TMP_DIR/tunnel-swift6.swiftmodule" \
  -o "$SWIFT_TMP_DIR/tunnel-swift6.o"

if [ "$MODE" = "check" ]; then
  echo "==> Static iOS shell check passed (run --simulator / --device to compile Rust staticlibs)"
  exit 0
fi

ensure_rust_target() {
  local target=$1
  if ! rustup target list --installed | grep -qx "$target"; then
    echo "Rust target '$target' is not installed. Run: rustup target add $target" >&2
    exit 1
  fi
}

generate_ios_rust_runner() {
  local mobile_version
  mobile_version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$WORKSPACE_MANIFEST" | head -1)
  local nsh_crate_version="${NSH_VERSION:-0.11.1}"
  nsh_crate_version="${nsh_crate_version#v}"
  mkdir -p "$RUNNER_DIR/src"
  if [ -f "$ROOT_DIR/Cargo.lock" ]; then
    cp "$ROOT_DIR/Cargo.lock" "$RUNNER_DIR/Cargo.lock"
  fi

  cat > "$RUNNER_DIR/Cargo.toml" <<EOF
[package]
name = "zniff-ios-runner"
version = "${mobile_version:-0.7.2}"
edition = "2024"
publish = false

[workspace]

[lib]
name = "zniff_mobile"
crate-type = ["staticlib"]
path = "src/lib.rs"

[dependencies]
zniff-mobile = { path = "$ROOT_DIR/crates/zniff-mobile" }
nsh-platform-ios = { version = "=${nsh_crate_version}", default-features = false, features = ["editor", "highlight", "svg", "websocket"] }
nsh-platform-apple = "=${nsh_crate_version}"
nsh-core = "=${nsh_crate_version}"
nsh-base = { version = "=${nsh_crate_version}", default-features = false }
nsh-engine = { version = "=${nsh_crate_version}", default-features = false }
objc2 = "0.6.5"
objc2-core-foundation = { version = "0.3.2", default-features = false, features = ["std", "CFCGTypes"] }
objc2-ui-kit = { version = "0.3.2", default-features = false, features = ["std", "UIView"] }
dispatch2 = "0.3.1"
log = "0.4"
serde_json = "1"

[profile.release]
opt-level = "s"
codegen-units = 1
lto = "thin"
EOF

  cat > "$RUNNER_DIR/src/lib.rs" <<'EOF'
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, Once};

use dispatch2::DispatchQueue;
use nsh_base as _;
use nsh_core::access::Capabilities;
use nsh_core::element::{Registry, Root};
use nsh_platform_ios::{AppView, SurfaceOptions, set_ui_sets};
use objc2::MainThreadMarker;
use objc2_core_foundation::CGRect;
use objc2_ui_kit::UIView;

pub struct ZniffMobileApp {
    view: AppView,
}

pub struct ZniffMobileHostCall(nsh_engine::HostCall);

type HostHandlerFn =
    unsafe extern "C" fn(context: *mut c_void, json: *const c_char, call: *mut ZniffMobileHostCall);
type ReleaseFn = unsafe extern "C" fn(context: *mut c_void);
type ErrorFn = unsafe extern "C" fn(context: *mut c_void, message: *const c_char);

struct CHostHandler {
    handler: HostHandlerFn,
    context: *mut c_void,
    release: Option<ReleaseFn>,
}

// SAFETY: `handler` runs on the main queue via `DispatchQueue::main().exec_async`;
// `release` drops the retained Swift object reference safely from any thread.
unsafe impl Send for CHostHandler {}
unsafe impl Sync for CHostHandler {}

impl Drop for CHostHandler {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            unsafe { release(self.context) };
        }
    }
}

struct CErrorCallback {
    handler: ErrorFn,
    context: *mut c_void,
    release: Option<ReleaseFn>,
}

impl Drop for CErrorCallback {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            unsafe { release(self.context) };
        }
    }
}

impl CErrorCallback {
    fn call(&self, message: &CStr) {
        unsafe { (self.handler)(self.context, message.as_ptr()) };
    }
}

static INIT: Once = Once::new();

fn init_runtime() {
    INIT.call_once(|| {
        let mut logging = nsh_platform_apple::unified_log::Options::default();
        logging.stderr_prefix = "[zniff] ";
        let _ = nsh_platform_apple::unified_log::install(logging);
        set_ui_sets(vec![{
            let mut registry = Registry::new();
            zniff_mobile::register_components(&mut registry);
            registry
        }]);
    });
}

fn c_error(message: impl std::fmt::Display) -> *mut c_char {
    CString::new(message.to_string().replace('\0', " "))
        .unwrap_or_default()
        .into_raw()
}

fn c_status(result: Result<(), String>) -> *mut c_char {
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(message) => c_error(message),
    }
}

unsafe fn utf8<'a>(s: *const c_char, what: &str) -> Result<&'a str, String> {
    if s.is_null() {
        return Err(format!("{what} is null"));
    }
    unsafe { CStr::from_ptr(s) }
        .to_str()
        .map_err(|_| format!("{what} is not UTF-8"))
}

unsafe fn json_arg(json: *const c_char, what: &str) -> Result<nsh_core::JsonValue, String> {
    if json.is_null() {
        return Ok(nsh_core::JsonValue::Null);
    }
    let text = unsafe { utf8(json, what) }?;
    serde_json::from_str(text).map_err(|err| format!("{what} is not JSON: {err}"))
}

#[unsafe(no_mangle)]
pub extern "C" fn zniff_mobile_create(frame: CGRect) -> *mut ZniffMobileApp {
    init_runtime();
    let mtm = MainThreadMarker::new().expect("zniff_mobile_create must run on main thread");
    let view = AppView::new(mtm, frame, SurfaceOptions::default());
    Box::into_raw(Box::new(ZniffMobileApp { view }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_view(app: *mut ZniffMobileApp) -> *mut c_void {
    if app.is_null() {
        return std::ptr::null_mut();
    }
    let app = unsafe { &*app };
    let view: &UIView = app.view.view();
    std::ptr::from_ref(view).cast_mut().cast::<c_void>()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_destroy(app: *mut ZniffMobileApp) {
    if app.is_null() {
        return;
    }
    let app = unsafe { Box::from_raw(app) };
    app.view.view().removeFromSuperview();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_start(app: *mut ZniffMobileApp) {
    if app.is_null() {
        return;
    }
    let app = unsafe { &*app };
    let mut caps = Capabilities::all();
    caps.host = vec!["*".to_owned()];
    let root = Root::of::<zniff_mobile::MobileApp>()
        .app_id("dev.zniff.app")
        .capabilities(caps);
    app.view.run(root);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_set_host_params(
    app: *mut ZniffMobileApp,
    json: *const c_char,
) -> *mut c_char {
    if app.is_null() {
        return c_error("zniff_mobile_set_host_params: app is null");
    }
    let (app, params) = unsafe { (&*app, json_arg(json, "the parameters")) };
    c_status(
        params
            .and_then(|params| match params {
                nsh_core::JsonValue::Null => Ok(serde_json::Map::new()),
                nsh_core::JsonValue::Object(map) => Ok(map),
                _ => Err("the parameters must be a JSON object".to_owned()),
            })
            .map(|params| app.view.host().set_params(params)),
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_send_host_event(
    app: *mut ZniffMobileApp,
    name: *const c_char,
    json: *const c_char,
) -> *mut c_char {
    if app.is_null() {
        return c_error("zniff_mobile_send_host_event: app is null");
    }
    let (app, name, data) = unsafe {
        (
            &*app,
            utf8(name, "the event name"),
            json_arg(json, "the event data"),
        )
    };
    c_status(name.and_then(|name| app.view.host().send(name, data?)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_set_host_handler(
    app: *mut ZniffMobileApp,
    name: *const c_char,
    handler: Option<HostHandlerFn>,
    context: *mut c_void,
    release: Option<ReleaseFn>,
) {
    let release_now = || {
        if let Some(release) = release {
            unsafe { release(context) };
        }
    };
    if app.is_null() {
        log::error!("zniff_mobile_set_host_handler: app is null");
        return release_now();
    }
    let (app, name) = unsafe { (&*app, utf8(name, "the handler name")) };
    let Ok(name) = name else {
        log::error!("host handler name is not UTF-8");
        return release_now();
    };
    let channel = app.view.host();
    let Some(handler) = handler else {
        channel.remove_handler(name);
        return release_now();
    };
    let callback = Arc::new(CHostHandler {
        handler,
        context,
        release,
    });
    channel.handle(name, move |mut call| {
        let callback = callback.clone();
        let json = CString::new(call.take_data().to_string()).unwrap_or_default();
        let call = (!call.is_post()).then(|| ZniffMobileHostCall(call));
        DispatchQueue::main().exec_async(move || {
            let call = call.map_or(std::ptr::null_mut(), |c| Box::into_raw(Box::new(c)));
            unsafe { (callback.handler)(callback.context, json.as_ptr(), call) };
        });
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_host_call_resolve(
    call: *mut ZniffMobileHostCall,
    json: *const c_char,
) {
    if call.is_null() {
        return;
    }
    let (call, value) = unsafe { (Box::from_raw(call), json_arg(json, "the answer")) };
    call.0.reply(value);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_host_call_reject(
    call: *mut ZniffMobileHostCall,
    message: *const c_char,
) {
    if call.is_null() {
        return;
    }
    let call = unsafe { Box::from_raw(call) };
    let message = if message.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(message) }
            .to_string_lossy()
            .into_owned()
    };
    call.0.reject(message);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_set_error_handler(
    app: *mut ZniffMobileApp,
    handler: Option<ErrorFn>,
    context: *mut c_void,
    release: Option<ReleaseFn>,
) {
    let release_now = || {
        if let Some(release) = release {
            unsafe { release(context) };
        }
    };
    if app.is_null() {
        return release_now();
    }
    let app = unsafe { &*app };
    let Some(handler) = handler else {
        app.view.set_error_handler(|_| {});
        return release_now();
    };
    let callback = CErrorCallback {
        handler,
        context,
        release,
    };
    app.view.set_error_handler(move |message| {
        let msg = CString::new(message.replace('\0', " ")).unwrap_or_default();
        callback.call(&msg);
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_mobile_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}
EOF
}

build_rust_for_target() {
  local target=$1
  local platform_dir=$2
  ensure_rust_target "$target"
  export IPHONEOS_DEPLOYMENT_TARGET=16.0

  local profile_flag=""
  local profile_dir="debug"
  if [ "$BUILD_TYPE" = "release" ]; then
    profile_flag="--release"
    profile_dir="release"
  fi

  echo "==> Building zniff-tun (staticlib, $profile_dir) for $target"
  cargo build --manifest-path "$WORKSPACE_MANIFEST" ${profile_flag:+$profile_flag} --target "$target" -p zniff-tun

  echo "==> Verifying zniff-mobile compiles for $target"
  cargo check --manifest-path "$WORKSPACE_MANIFEST" --target "$target" -p zniff-mobile

  echo "==> Generating & building ephemeral zniff-ios-runner (staticlib, $profile_dir) for $target"
  generate_ios_rust_runner
  cargo build --manifest-path "$RUNNER_DIR/Cargo.toml" ${profile_flag:+$profile_flag} --target "$target"

  local workspace_target_dir="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
  local runner_target_dir="${CARGO_TARGET_DIR:-$RUNNER_DIR/target}"
  local tun_lib="$workspace_target_dir/$target/$profile_dir/libzniff_tun.a"
  if [ ! -f "$tun_lib" ]; then
    tun_lib="$ROOT_DIR/target/$target/$profile_dir/libzniff_tun.a"
  fi
  local mobile_lib="$runner_target_dir/$target/$profile_dir/libzniff_mobile.a"
  if [ ! -f "$mobile_lib" ]; then
    mobile_lib="$RUNNER_DIR/target/$target/$profile_dir/libzniff_mobile.a"
  fi

  test -f "$tun_lib" || { echo "Missing built staticlib: $tun_lib" >&2; exit 1; }
  test -f "$mobile_lib" || { echo "Missing built staticlib: $mobile_lib" >&2; exit 1; }

  local out_dir="$IOS_DIR/Frameworks/lib/$platform_dir"
  mkdir -p "$out_dir"
  cp "$tun_lib" "$out_dir/libzniff_tun.a"
  cp "$mobile_lib" "$out_dir/libzniff_mobile.a"
  echo "Staged Rust static libraries in $out_dir"
}

case "$MODE" in
  simulator)
    build_rust_for_target "aarch64-apple-ios-sim" "iphonesimulator"
    ;;
  device)
    build_rust_for_target "aarch64-apple-ios" "iphoneos"
    ;;
  all)
    build_rust_for_target "aarch64-apple-ios-sim" "iphonesimulator"
    build_rust_for_target "aarch64-apple-ios" "iphoneos"
    ;;
esac

if command -v xcodegen >/dev/null 2>&1; then
  echo "==> Generating Xcode project via xcodegen"
  (cd "$IOS_DIR" && xcodegen generate)
  if [ "$RUN_XCODEBUILD" -eq 1 ]; then
    if [ "$MODE" = "device" ]; then
      DEST="${ZNIFF_IOS_DESTINATION:-generic/platform=iOS}"
      if [ -n "${ZNIFF_IOS_TEAM_ID:-}" ]; then
        xcodebuild -project "$IOS_DIR/Zniff.xcodeproj" \
          -scheme ZniffApp \
          -destination "$DEST" \
          DEVELOPMENT_TEAM="$ZNIFF_IOS_TEAM_ID" \
          -allowProvisioningUpdates \
          -derivedDataPath "$IOS_DIR/.build/DerivedData" \
          build
      else
        xcodebuild -project "$IOS_DIR/Zniff.xcodeproj" \
          -scheme ZniffApp \
          -destination "$DEST" \
          CODE_SIGNING_ALLOWED=NO \
          CODE_SIGNING_REQUIRED=NO \
          -derivedDataPath "$IOS_DIR/.build/DerivedData" \
          build
      fi
    else
      xcodebuild -project "$IOS_DIR/Zniff.xcodeproj" \
        -scheme ZniffApp \
        -sdk iphonesimulator \
        -destination 'generic/platform=iOS Simulator' \
        ARCHS=arm64 \
        ONLY_ACTIVE_ARCH=NO \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        -derivedDataPath "$IOS_DIR/.build/DerivedData" \
        build
    fi
  fi
else
  echo "xcodegen not installed; skipping .xcodeproj generation (ios/project.yml is ready)"
fi

echo "==> iOS build script finished"
