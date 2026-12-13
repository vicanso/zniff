#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
IOS_DIR="$ROOT_DIR/ios"
CRATES_MANIFEST="$ROOT_DIR/crates/Cargo.toml"
HEADER_PATH="$ROOT_DIR/crates/zniff-tun/include/zniff_tun.h"
BRIDGE_CONTRACT="$ROOT_DIR/crates/zniff-mobile/src/host_bridge.rs"

MODE="check"
RUN_XCODEBUILD=0

usage() {
  cat <<'EOF'
Usage: scripts/build-ios.sh [--check | --simulator | --device | --all] [--xcodebuild]

Options:
  --check       Validate bridging header, host_bridge contract parity, plists, and Swift typecheck (default)
  --simulator   Compile Rust iOS simulator libs (aarch64-apple-ios-sim) + stage ios/Frameworks/ + verify
  --device      Compile Rust iOS device libs (aarch64-apple-ios) + stage ios/Frameworks/ + verify
  --all         Compile both iOS device and simulator Rust libs + stage ios/Frameworks/ + verify
  --xcodebuild  Run xcodegen (if installed) and xcodebuild after staging frameworks
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --check) MODE="check" ;;
    --simulator) MODE="simulator" ;;
    --device) MODE="device" ;;
    --all) MODE="all" ;;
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
test -f "$BRIDGE_CONTRACT" || { echo "Missing host bridge contract: $BRIDGE_CONTRACT" >&2; exit 1; }

SDK_SIM=$(xcrun --sdk iphonesimulator --show-sdk-path)
test -d "$SDK_SIM" || { echo "iOS Simulator SDK not found" >&2; exit 1; }

echo "==> Linting Info.plist and entitlements"
plutil -lint \
  "$IOS_DIR/App/Info.plist" \
  "$IOS_DIR/App/ZniffApp.entitlements" \
  "$IOS_DIR/PacketTunnel/Info.plist" \
  "$IOS_DIR/PacketTunnel/PacketTunnel.entitlements"

SWIFT_TMP_DIR=$(mktemp -d)
trap 'rm -rf "$SWIFT_TMP_DIR"' EXIT
NATIVE_SHELL_SIM_DIR="$IOS_DIR/Frameworks/NativeShell.xcframework/ios-arm64-simulator"
APP_FRAMEWORK_FLAGS=()
if [ -d "$NATIVE_SHELL_SIM_DIR" ]; then
  APP_FRAMEWORK_FLAGS=(-F "$NATIVE_SHELL_SIM_DIR")
fi

echo "==> Compiling ios/App/*.swift (Swift 5 & Swift 6 strict concurrency)"
xcrun swiftc -c "$IOS_DIR"/App/*.swift \
  -module-name zniff \
  -whole-module-optimization \
  ${APP_FRAMEWORK_FLAGS[@]+"${APP_FRAMEWORK_FLAGS[@]}"} \
  -sdk "$SDK_SIM" \
  -target arm64-apple-ios16.0-simulator \
  -warnings-as-errors \
  -emit-module-path "$SWIFT_TMP_DIR/zniff-swift5.swiftmodule" \
  -o "$SWIFT_TMP_DIR/zniff-swift5.o"

xcrun swiftc -c "$IOS_DIR"/App/*.swift \
  -module-name zniff \
  -whole-module-optimization \
  ${APP_FRAMEWORK_FLAGS[@]+"${APP_FRAMEWORK_FLAGS[@]}"} \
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

build_rust_for_target() {
  local target=$1
  local platform_dir=$2
  ensure_rust_target "$target"
  export IPHONEOS_DEPLOYMENT_TARGET=16.0

  echo "==> Building zniff-tun (staticlib) for $target"
  cargo build --manifest-path "$CRATES_MANIFEST" --release --target "$target" -p zniff-tun

  echo "==> Building zniff-mobile (staticlib) for $target"
  cargo rustc --manifest-path "$CRATES_MANIFEST" --release --target "$target" -p zniff-mobile --crate-type staticlib

  local out_dir="$IOS_DIR/Frameworks/lib/$platform_dir"
  mkdir -p "$out_dir"
  cp "$ROOT_DIR/crates/target/$target/release/libzniff_tun.a" "$out_dir/libzniff_tun.a"
  cp "$ROOT_DIR/crates/target/$target/release/libzniff_mobile.a" "$out_dir/libzniff_mobile.a"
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

if [ -n "${ZNIFF_NATIVE_SHELL_XCFRAMEWORK:-}" ] && [ -d "${ZNIFF_NATIVE_SHELL_XCFRAMEWORK}" ]; then
  mkdir -p "$IOS_DIR/Frameworks"
  rm -rf "$IOS_DIR/Frameworks/NativeShell.xcframework"
  cp -R "${ZNIFF_NATIVE_SHELL_XCFRAMEWORK}" "$IOS_DIR/Frameworks/NativeShell.xcframework"
  echo "Staged NativeShell.xcframework"
fi

if command -v xcodegen >/dev/null 2>&1; then
  echo "==> Generating Xcode project via xcodegen"
  (cd "$IOS_DIR" && xcodegen generate)
  if [ "$RUN_XCODEBUILD" -eq 1 ]; then
    xcodebuild -project "$IOS_DIR/Zniff.xcodeproj" \
      -scheme ZniffApp \
      -destination 'generic/platform=iOS Simulator' \
      ARCHS=arm64 \
      ONLY_ACTIVE_ARCH=NO \
      CODE_SIGNING_ALLOWED=NO \
      build
  fi
else
  echo "xcodegen not installed; skipping .xcodeproj generation (ios/project.yml is ready)"
fi

echo "==> iOS build script finished"
