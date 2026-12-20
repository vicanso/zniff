#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
ANDROID_DIR="$ROOT_DIR/android"
JNILIBS_DIR="$ANDROID_DIR/app/src/main/jniLibs"
LIBS_DIR="$ANDROID_DIR/app/libs"
RUNNER_DIR="$ANDROID_DIR/.build/rust-runner"

FLAVOR="github"
FORMAT="apk"
BUILD_TYPE="release"
ABIS_RAW=""
SPLIT_APK=false
RUST_ONLY=false
NSH_AAR_PATH="${NSH_AAR:-}"
VERSION_NAME=""
VERSION_CODE=""

usage() {
  cat <<'EOF'
Usage: scripts/build-android.sh [options]

Options:
  --flavor play|github       Product flavor to build (default: github)
  --abi <list>               Comma-separated ABIs: arm64-v8a,armeabi-v7a,x86_64 or 'all'
                             (default: arm64-v8a,armeabi-v7a,x86_64; repeatable)
  --format apk|aab           Android output package format (default: apk)
  --debug                    Build debug variant instead of release
  --release                  Build release variant (default)
  --split-apk                Enable per-ABI split APKs (only valid with --format apk)
  --version-name <str>       Override Android versionName (-Pzniff.versionName)
  --version-code <int>       Override Android versionCode (-Pzniff.versionCode)
  --nsh-aar <path>           Path to nsh.aar (defaults to $NSH_AAR or auto-discovery)
  --rust-only                Build Rust zniff-tun and zniff-mobile libs only (skip Gradle)
  -h, --help                 Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --flavor)
      FLAVOR="${2:-}"
      shift 2
      ;;
    --abi)
      if [[ -n "$ABIS_RAW" ]]; then
        ABIS_RAW="$ABIS_RAW,${2:-}"
      else
        ABIS_RAW="${2:-}"
      fi
      shift 2
      ;;
    --format)
      FORMAT="${2:-}"
      shift 2
      ;;
    --debug)
      BUILD_TYPE="debug"
      shift
      ;;
    --release)
      BUILD_TYPE="release"
      shift
      ;;
    --split-apk)
      SPLIT_APK=true
      shift
      ;;
    --version-name)
      VERSION_NAME="${2:-}"
      shift 2
      ;;
    --version-code)
      VERSION_CODE="${2:-}"
      shift 2
      ;;
    --nsh-aar)
      NSH_AAR_PATH="${2:-}"
      shift 2
      ;;
    --rust-only)
      RUST_ONLY=true
      shift
      ;;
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
done

case "$FLAVOR" in
  play|github) ;;
  *)
    echo "Invalid --flavor '$FLAVOR' (expected: play or github)" >&2
    exit 2
    ;;
esac

case "$FORMAT" in
  apk|aab) ;;
  *)
    echo "Invalid --format '$FORMAT' (expected: apk or aab)" >&2
    exit 2
    ;;
esac

if [[ "$SPLIT_APK" == true && "$FORMAT" == "aab" ]]; then
  echo "--split-apk cannot be combined with --format aab" >&2
  exit 2
fi

if [[ -z "$ABIS_RAW" || "$ABIS_RAW" == "all" ]]; then
  ABIS_RAW="arm64-v8a,armeabi-v7a,x86_64"
fi

IFS=',' read -r -a REQUESTED_ABIS <<< "$ABIS_RAW"
CLEAN_ABIS=()
for abi in "${REQUESTED_ABIS[@]}"; do
  abi="$(printf '%s' "$abi" | tr -d '[:space:]')"
  [[ -z "$abi" ]] && continue
  case "$abi" in
    arm64-v8a|armeabi-v7a|x86_64) CLEAN_ABIS+=("$abi") ;;
    *)
      echo "Unsupported Android ABI: '$abi' (allowed: arm64-v8a, armeabi-v7a, x86_64)" >&2
      exit 2
      ;;
  esac
done

if [[ ${#CLEAN_ABIS[@]} -eq 0 ]]; then
  echo "At least one ABI must be specified" >&2
  exit 2
fi

abi_to_rust_target() {
  case "$1" in
    arm64-v8a) printf 'aarch64-linux-android' ;;
    armeabi-v7a) printf 'armv7-linux-androideabi' ;;
    x86_64) printf 'x86_64-linux-android' ;;
  esac
}

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Missing required tool '$1': $2" >&2
    exit 1
  fi
}

require_cmd cargo "Install Rust via https://rustup.rs"
require_cmd rustup "Install rustup via https://rustup.rs"
require_cmd cargo-ndk "Install via: cargo install cargo-ndk"
require_cmd python3 "Install Python 3"

if [[ -z "${ANDROID_NDK_HOME:-}" && -n "${ANDROID_NDK_LATEST_HOME:-}" ]]; then
  export ANDROID_NDK_HOME="$ANDROID_NDK_LATEST_HOME"
fi
if [[ -z "${ANDROID_NDK_HOME:-}" && -z "${ANDROID_HOME:-}" && -z "${ANDROID_SDK_ROOT:-}" ]]; then
  echo "ANDROID_NDK_HOME or ANDROID_HOME must be set to cross-compile Android JNI libraries" >&2
  exit 1
fi
if [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
  export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
fi

INSTALLED_TARGETS="$(rustup target list --installed)"
for abi in "${CLEAN_ABIS[@]}"; do
  triple="$(abi_to_rust_target "$abi")"
  if ! printf '%s\n' "$INSTALLED_TARGETS" | grep -qx "$triple"; then
    echo "Missing Rust target '$triple' for ABI '$abi'. Run: rustup target add $triple" >&2
    exit 1
  fi
done

PROFILE_FLAG=""
PROFILE_DIR="debug"
if [[ "$BUILD_TYPE" == "release" ]]; then
  PROFILE_FLAG="--release"
  PROFILE_DIR="release"
fi

MOBILE_VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
MOBILE_VERSION="${MOBILE_VERSION:-0.7.2}"
NSH_CRATE_VERSION="${NSH_VERSION:-0.10.0}"
NSH_CRATE_VERSION="${NSH_CRATE_VERSION#v}"

echo "==> Building Rust zniff-tun & zniff-mobile for ABIs: ${CLEAN_ABIS[*]} ($BUILD_TYPE)"
rm -rf "$JNILIBS_DIR"
mkdir -p "$JNILIBS_DIR" "$RUNNER_DIR/src"

# Build zniff-tun cdylib (libzniff_tun.so) directly into app/src/main/jniLibs/<abi>/.
for abi in "${CLEAN_ABIS[@]}"; do
  echo "  -> zniff-tun ($abi)"
  (cd "$ROOT_DIR" && cargo ndk -t "$abi" --platform 26 -o "$JNILIBS_DIR" -- \
    build -p zniff-tun ${PROFILE_FLAG:+$PROFILE_FLAG})
done

# Generate ephemeral Android NSH cdylib runner under android/.build/rust-runner/
# linking zniff-mobile + nsh-platform-android into libnsh.so without mutating crates/.
if [[ -f "$ROOT_DIR/Cargo.lock" ]]; then
  cp "$ROOT_DIR/Cargo.lock" "$RUNNER_DIR/Cargo.lock"
fi

cat > "$RUNNER_DIR/Cargo.toml" <<EOF
[package]
name = "zniff-android-runner"
version = "${MOBILE_VERSION}"
edition = "2024"
publish = false
build = "build.rs"

[workspace]

[lib]
name = "zniff_android_runner"
crate-type = ["cdylib"]
path = "src/lib.rs"

[dependencies]
zniff-mobile = { path = "$ROOT_DIR/crates/zniff-mobile" }
nsh-core = "=${NSH_CRATE_VERSION}"
nsh-base = { version = "=${NSH_CRATE_VERSION}", default-features = false }
nsh-engine = { version = "=${NSH_CRATE_VERSION}", default-features = false }

[target.'cfg(target_os = "android")'.dependencies]
nsh-platform-android = { version = "=${NSH_CRATE_VERSION}", default-features = false, features = ["editor", "highlight", "svg", "websocket"] }

[profile.release]
opt-level = "s"
codegen-units = 1
lto = true
strip = true
panic = "abort"
EOF

cat > "$RUNNER_DIR/build.rs" <<'EOF'
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,common-page-size=16384");
        println!("cargo:rustc-link-arg-cdylib=-Wl,--pack-dyn-relocs=android");
    }
}
EOF

cat > "$RUNNER_DIR/src/lib.rs" <<'EOF'
use {nsh_base as _, nsh_core as _, nsh_engine as _, zniff_mobile as _};

#[cfg(target_os = "android")]
nsh::ui_sets!(vec![{
    let mut registry = nsh::Registry::new();
    zniff_mobile::register_components(&mut registry);
    registry
}]);

#[cfg(target_os = "android")]
fn app_root() -> nsh::Root {
    let mut caps = nsh_core::access::Capabilities::all();
    caps.host = vec!["*".to_owned()];
    nsh::Root::of::<zniff_mobile::MobileApp>()
        .app_id("dev.zniff.app")
        .capabilities(caps)
}

#[cfg(target_os = "android")]
nsh::main!(app_root());
EOF

RUNNER_OUT_DIR="$RUNNER_DIR/jniOut"
rm -rf "$RUNNER_OUT_DIR"
mkdir -p "$RUNNER_OUT_DIR"
for abi in "${CLEAN_ABIS[@]}"; do
  echo "  -> zniff-android-runner libnsh.so ($abi)"
  (cd "$RUNNER_DIR" && cargo ndk -t "$abi" --platform 26 -o "$RUNNER_OUT_DIR" -- \
    build ${PROFILE_FLAG:+$PROFILE_FLAG})
  src_so="$RUNNER_OUT_DIR/$abi/libzniff_android_runner.so"
  if [[ ! -f "$src_so" ]]; then
    echo "Missing built runner cdylib: $src_so" >&2
    exit 1
  fi
  mkdir -p "$JNILIBS_DIR/$abi"
  cp "$src_so" "$JNILIBS_DIR/$abi/libnsh.so"
done

python3 - "$JNILIBS_DIR" "${CLEAN_ABIS[@]}" <<'PY'
import os
import struct
import sys

jnilibs_dir = sys.argv[1]
abis = sys.argv[2:]

def defined_dynsyms(path: str) -> set[str]:
    with open(path, "rb") as f:
        data = f.read()
    assert data[:4] == b"\x7fELF" and data[5] == 1, f"{path}: expected little-endian ELF"
    cls = data[4]
    if cls == 1:
        (e_shoff,) = struct.unpack_from("<I", data, 32)
        e_shentsize, e_shnum = struct.unpack_from("<HH", data, 46)
        sh_fmt = "<IIIIIIIIII"
    elif cls == 2:
        (e_shoff,) = struct.unpack_from("<Q", data, 40)
        e_shentsize, e_shnum = struct.unpack_from("<HH", data, 58)
        sh_fmt = "<IIQQQQIIQQ"
    else:
        raise AssertionError(f"{path}: unsupported ELF class {cls}")
    sections = [
        struct.unpack_from(sh_fmt, data, e_shoff + i * e_shentsize)
        for i in range(e_shnum)
    ]
    syms: set[str] = set()
    for sh in sections:
        if sh[1] != 11:  # SHT_DYNSYM
            continue
        sh_offset, sh_size, sh_link, sh_entsize = sh[4], sh[5], sh[6], sh[9]
        str_sh = sections[sh_link]
        dynstr = data[str_sh[4] : str_sh[4] + str_sh[5]]
        step = sh_entsize or (16 if cls == 1 else 24)
        for off in range(sh_offset, sh_offset + sh_size, step):
            if cls == 1:
                st_name, _, _, _, _, st_shndx = struct.unpack_from("<IIIBBH", data, off)
            else:
                st_name, _, _, st_shndx, _, _ = struct.unpack_from("<IBBHQQ", data, off)
            if st_shndx != 0 and st_name < len(dynstr):
                end = dynstr.find(b"\x00", st_name)
                name = dynstr[st_name : (end if end != -1 else len(dynstr))].decode("utf-8", "replace")
                syms.add(name)
    return syms

required = {
    "libnsh.so": [
        "JNI_OnLoad",
        "Java_com_longbridge_nsh_Native_create",
        "Java_com_longbridge_nsh_Native_runRust",
        "nsh_app_ui_sets",
    ],
    "libzniff_tun.so": [
        "Java_dev_zniff_tun_ZniffTunBridge_nativeCreate",
        "Java_dev_zniff_tun_ZniffTunBridge_nativeStartFd",
    ],
}
for abi in abis:
    for lib_name, expected_syms in required.items():
        so_path = os.path.join(jnilibs_dir, abi, lib_name)
        assert os.path.isfile(so_path), f"Missing staged JNI library: {so_path}"
        syms = defined_dynsyms(so_path)
        missing = [s for s in expected_syms if s not in syms]
        assert not missing, f"{so_path} missing required dynamic symbol(s): {missing}"
print(f"==> Verified JNI ELF exports in {jnilibs_dir} for ABIs: {', '.join(abis)}")
PY

if [[ "$RUST_ONLY" == true ]]; then
  echo "==> --rust-only complete; native libraries staged under $JNILIBS_DIR"
  exit 0
fi

# Stage nsh.aar into android/app/libs/nsh.aar.
mkdir -p "$LIBS_DIR"
if [[ -n "$NSH_AAR_PATH" ]]; then
  if [[ ! -f "$NSH_AAR_PATH" ]]; then
    echo "Specified --nsh-aar file does not exist: $NSH_AAR_PATH" >&2
    exit 1
  fi
  cp "$NSH_AAR_PATH" "$LIBS_DIR/nsh.aar"
elif [[ ! -f "$LIBS_DIR/nsh.aar" ]]; then
  CANDIDATE_AAR="$(find "$HOME/.nsh" -name 'nsh.aar' 2>/dev/null | head -n 1 || true)"
  if [[ -n "$CANDIDATE_AAR" && -f "$CANDIDATE_AAR" ]]; then
    cp "$CANDIDATE_AAR" "$LIBS_DIR/nsh.aar"
  fi
fi

if [[ ! -f "$LIBS_DIR/nsh.aar" ]]; then
  echo "Missing $LIBS_DIR/nsh.aar (pass --nsh-aar /path/to/nsh.aar or set NSH_AAR)" >&2
  exit 1
fi

# Strip bundled stub `jni/*.so` / `jni/*/*.so` from nsh.aar so only zniff-android-runner's libnsh.so enters the APK.
python3 - "$LIBS_DIR/nsh.aar" <<'PY'
import os
import sys
import zipfile

aar_path = sys.argv[1]
tmp_path = aar_path + ".stripped"
removed = []
with zipfile.ZipFile(aar_path, "r") as zin, zipfile.ZipFile(tmp_path, "w", compression=zipfile.ZIP_DEFLATED) as zout:
    for info in zin.infolist():
        if info.filename.startswith("jni/") and info.filename.endswith(".so"):
            removed.append(info.filename)
            continue
        zout.writestr(info, zin.read(info.filename))
os.replace(tmp_path, aar_path)
if removed:
    print(f"==> Stripped {len(removed)} stub .so file(s) from {aar_path}: {', '.join(removed)}")
PY

if [[ -z "${ANDROID_HOME:-}" && -z "${ANDROID_SDK_ROOT:-}" ]]; then
  echo "ANDROID_HOME or ANDROID_SDK_ROOT must be set to package APK/AAB with Gradle" >&2
  exit 1
fi

GRADLE_CMD=""
if [[ -x "$ANDROID_DIR/gradlew" ]]; then
  GRADLE_CMD="$ANDROID_DIR/gradlew"
elif command -v gradle >/dev/null 2>&1; then
  GRADLE_CMD="gradle"
else
  echo "Neither android/gradlew nor 'gradle' found in PATH. Install Gradle 8.9+ or run Android Studio." >&2
  exit 1
fi

FLAVOR_CAP="$(printf '%s' "$FLAVOR" | awk '{print toupper(substr($0,1,1)) substr($0,2)}')"
TYPE_CAP="$(printf '%s' "$BUILD_TYPE" | awk '{print toupper(substr($0,1,1)) substr($0,2)}')"
if [[ "$FORMAT" == "aab" ]]; then
  TASK="bundle${FLAVOR_CAP}${TYPE_CAP}"
else
  TASK="assemble${FLAVOR_CAP}${TYPE_CAP}"
fi

ABIS_CSV="$(IFS=','; echo "${CLEAN_ABIS[*]}")"
GRADLE_ARGS=("-p" "$ANDROID_DIR" "$TASK" "-Pzniff.abis=$ABIS_CSV")
if [[ "$SPLIT_APK" == true ]]; then
  GRADLE_ARGS+=("-Pzniff.splitAbi=true")
fi
if [[ -n "$VERSION_NAME" ]]; then
  GRADLE_ARGS+=("-Pzniff.versionName=$VERSION_NAME")
fi
if [[ -n "$VERSION_CODE" ]]; then
  GRADLE_ARGS+=("-Pzniff.versionCode=$VERSION_CODE")
fi

echo "==> Running Gradle task: $TASK (ABIs=$ABIS_CSV, profile=$PROFILE_DIR)"
"$GRADLE_CMD" "${GRADLE_ARGS[@]}"

if [[ "$FORMAT" == "aab" ]]; then
  OUT_DIR="$ANDROID_DIR/app/build/outputs/bundle/${FLAVOR}${TYPE_CAP}"
else
  OUT_DIR="$ANDROID_DIR/app/build/outputs/apk/${FLAVOR}/${BUILD_TYPE}"
fi
echo "==> Build succeeded. Outputs under: $OUT_DIR"
