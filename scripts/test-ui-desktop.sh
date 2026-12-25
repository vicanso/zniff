#!/usr/bin/env bash
# Isolated desktop UI interaction test runner for zniff (`nsh test`).
# Uses a temporary --data-dir (`ZNIFF_DATA_DIR`), deterministic config/update-check
# seeds, and verifies macOS system proxy settings (`scutil --proxy`) are untouched.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
NSH_VERSION="0.11.0"

usage() {
  cat <<'EOF'
Usage: scripts/test-ui-desktop.sh [OPTIONS]

Options:
  --target <macos|linux|windows|headless|web>
                        Test target (default: macos on Darwin, linux on Linux, else headless)
  --filter <pattern>    Run only tests matching <pattern>
  --screenshots <dir>   Save window screenshots into <dir>
  -v, --verbose         Pass -v to nsh test
  -h, --help            Show this help message
EOF
}

default_target() {
  case "$(uname -s)" in
    Darwin) printf 'macos' ;;
    Linux) printf 'linux' ;;
    *) printf 'headless' ;;
  esac
}

TARGET="$(default_target)"
FILTER=""
SCREENSHOTS_DIR=""
VERBOSE=0

while [ $# -gt 0 ]; do
  case "$1" in
    --target)
      [ $# -ge 2 ] || { echo "Missing value for --target" >&2; exit 2; }
      TARGET="$2"
      shift 2
      ;;
    --filter)
      [ $# -ge 2 ] || { echo "Missing value for --filter" >&2; exit 2; }
      FILTER="$2"
      shift 2
      ;;
    --screenshots)
      [ $# -ge 2 ] || { echo "Missing value for --screenshots" >&2; exit 2; }
      SCREENSHOTS_DIR="$2"
      shift 2
      ;;
    -v|--verbose)
      VERBOSE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$TARGET" in
  macos|linux|windows|headless|web) ;;
  *)
    echo "Unsupported --target '$TARGET' (expected macos, linux, windows, headless, or web)" >&2
    exit 2
    ;;
esac

# Scrub ambient proxy and zniff environment variables so nothing leaks into the test run.
unset HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy
unset ZNIFF_DEV ZNIFF_ALLOW_HOSTS ZNIFF_STRICT_ALLOW_HOSTS ZNIFF_PROXY_AUTH ZNIFF_WEB_AUTH ZNIFF_WEB_PREFIX ZNIFF_WEB_ROOT

resolve_nsh_bin() {
  if [ -n "${NSH_BIN:-}" ] && [ -x "${NSH_BIN}" ]; then
    printf '%s' "$NSH_BIN"
  elif [ -x "$HOME/.nsh/v${NSH_VERSION}/nsh/bin/nsh" ]; then
    printf '%s' "$HOME/.nsh/v${NSH_VERSION}/nsh/bin/nsh"
  elif [ -x "/tmp/nsh-${NSH_VERSION}/nsh/bin/nsh" ]; then
    printf '%s' "/tmp/nsh-${NSH_VERSION}/nsh/bin/nsh"
  elif command -v nsh >/dev/null 2>&1; then
    command -v nsh
  fi
}

NSH_BIN="$(resolve_nsh_bin || true)"
if [ -z "$NSH_BIN" ]; then
  echo "Error: nsh ${NSH_VERSION} binary not found (set NSH_BIN or install nsh ${NSH_VERSION})" >&2
  exit 1
fi
ACTUAL_NSH_VER="$("$NSH_BIN" --version 2>/dev/null || true)"
case "$ACTUAL_NSH_VER" in
  *"$NSH_VERSION"*) ;;
  *)
    echo "Error: nsh must be ${NSH_VERSION}, found '${ACTUAL_NSH_VER:-<none>}' at $NSH_BIN" >&2
    exit 1
    ;;
esac

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zniff-ui-e2e.XXXXXX")"
DATA_DIR="$TMP_DIR/data"
mkdir -p "$DATA_DIR"
export ZNIFF_DATA_DIR="$DATA_DIR"

SHOTS_STAGE="$REPO_ROOT/app/.nsh/ui-e2e-shots"
rm -rf "$SHOTS_STAGE"
mkdir -p "$SHOTS_STAGE"

ABS_SHOTS_DIR=""
if [ -n "$SCREENSHOTS_DIR" ]; then
  mkdir -p "$SCREENSHOTS_DIR"
  ABS_SHOTS_DIR="$(cd "$SCREENSHOTS_DIR" && pwd)"
fi

NOW_UNIX="$(date +%s)"
for cfg_name in config.toml config.dev.toml; do
  cat > "$DATA_DIR/$cfg_name" <<'EOF'
capturing = false
use_system_proxy = false
theme_mode = "system"
reduce_transparency = false
show_tray = false
minimize_to_tray = false
window_width = 1280
window_height = 800
EOF
done

for chk_name in update-check.toml update-check.dev.toml; do
  printf 'checked_unix = %s\n' "$NOW_UNIX" > "$DATA_DIR/$chk_name"
done

resolve_user_data_dir() {
  case "$(uname -s)" in
    Darwin) printf '%s/Library/Application Support/zniff' "$HOME" ;;
    Linux) printf '%s/zniff' "${XDG_DATA_HOME:-$HOME/.local/share}" ;;
    *) printf '' ;;
  esac
}

snapshot_user_data_dir() {
  local dir
  dir="$(resolve_user_data_dir)"
  if [ -z "$dir" ] || [ ! -d "$dir" ]; then
    printf 'ABSENT\n'
    return 0
  fi
  python3 - "$dir" <<'PY'
import os, sys
root = sys.argv[1]
names = sorted(os.listdir(root))
for name in names:
    if name == ".DS_Store":
        continue
    path = os.path.join(root, name)
    st = os.lstat(path)
    print(f"{name}\t{st.st_mode}\t{st.st_size}\t{st.st_mtime_ns}")
PY
}

IS_DARWIN=0
if [ "$(uname -s)" = "Darwin" ]; then
  IS_DARWIN=1
  scutil --proxy > "$TMP_DIR/proxy-before.txt"
fi

snapshot_user_data_dir > "$TMP_DIR/user-data-before.txt"

cleanup() {
  local rc=$?
  if [ -f "$TMP_DIR/user-data-before.txt" ]; then
    snapshot_user_data_dir > "$TMP_DIR/user-data-after.txt" || true
    if ! diff -u "$TMP_DIR/user-data-before.txt" "$TMP_DIR/user-data-after.txt" >&2; then
      echo "ERROR: Real user zniff data directory changed during UI test run!" >&2
      rc=1
    fi
  fi
  if [ "$IS_DARWIN" -eq 1 ] && [ -f "$TMP_DIR/proxy-before.txt" ]; then
    scutil --proxy > "$TMP_DIR/proxy-after.txt" || true
    if ! diff -u "$TMP_DIR/proxy-before.txt" "$TMP_DIR/proxy-after.txt" >&2; then
      echo "ERROR: macOS system proxy configuration changed during UI test run!" >&2
      rc=1
    fi
  fi
  rm -rf "$SHOTS_STAGE" "$TMP_DIR"
  exit "$rc"
}
trap cleanup EXIT INT TERM

CMD=("$NSH_BIN" test e2e/desktop_ui.test.tsx)
if [ "$TARGET" != "headless" ]; then
  CMD+=(--target "$TARGET")
fi
if [ -n "$FILTER" ]; then
  CMD+=(--filter "$FILTER")
fi
if [ "$VERBOSE" -eq 1 ]; then
  CMD+=(-v)
fi

echo "==> Running zniff UI tests (target=$TARGET, data_dir=$ZNIFF_DATA_DIR)..."
(cd "$REPO_ROOT/app" && "${CMD[@]}")

if [ "$TARGET" = "headless" ]; then
  if [ ! -f "$DATA_DIR/ca.crt" ]; then
    echo "ERROR: ZNIFF_DATA_DIR isolation check failed ($DATA_DIR/ca.crt was not created)!" >&2
    exit 1
  fi
  echo "==> Verified ZNIFF_DATA_DIR isolation ($DATA_DIR/ca.crt created cleanly)."
else
  snapshot_user_data_dir > "$TMP_DIR/user-data-check.txt"
  if ! diff -u "$TMP_DIR/user-data-before.txt" "$TMP_DIR/user-data-check.txt" >&2; then
    echo "ERROR: Real user zniff data directory changed during UI test run!" >&2
    exit 1
  fi
  echo "==> Verified host isolation (real user data dir untouched; host uses per-run --data-dir)."
fi

if [ -n "$ABS_SHOTS_DIR" ]; then
  shopt -s nullglob
  pngs=("$SHOTS_STAGE"/*.png)
  shopt -u nullglob
  if [ "$TARGET" != "headless" ] && [ "${#pngs[@]}" -eq 0 ]; then
    echo "ERROR: Expected UI screenshots in $SHOTS_STAGE for target=$TARGET, found 0 PNG files!" >&2
    exit 1
  fi
  if [ "${#pngs[@]}" -gt 0 ]; then
    cp -f "${pngs[@]}" "$ABS_SHOTS_DIR"/
    echo "==> Saved ${#pngs[@]} UI screenshot(s) to $ABS_SHOTS_DIR"
  fi
fi

if [ "$IS_DARWIN" -eq 1 ]; then
  scutil --proxy > "$TMP_DIR/proxy-check.txt"
  if ! diff -u "$TMP_DIR/proxy-before.txt" "$TMP_DIR/proxy-check.txt" >&2; then
    echo "ERROR: macOS system proxy configuration changed during UI test run!" >&2
    exit 1
  fi
  echo "==> Verified macOS system proxy (scutil --proxy) unchanged."
fi
