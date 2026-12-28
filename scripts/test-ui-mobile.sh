#!/usr/bin/env bash
# Isolated mobile UI interaction test runner for zniff-mobile (`nsh test`).
# Defaults to Mac Catalyst (`nsh run --target catalyst` + `nsh test --attach`) on macOS
# so real UIKit screens render directly in an iPhone-sized desktop window.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
MOBILE_CRATE_DIR="$REPO_ROOT/crates/zniff-mobile"
NSH_VERSION="0.11.1"

usage() {
  cat <<'EOF'
Usage: scripts/test-ui-mobile.sh [OPTIONS]

Options:
  --target <catalyst|ios|headless>
                        Test target (default: catalyst on Darwin, else headless)
  --device <device>     iOS Simulator name/UDID passed through when --target ios
  --filter <pattern>    Run only tests matching <pattern>
  --screenshots <dir>   Save window screenshots into <dir>
  -v, --verbose         Pass -v to nsh test
  -h, --help            Show this help message
EOF
}

default_target() {
  case "$(uname -s)" in
    Darwin) printf 'catalyst' ;;
    *) printf 'headless' ;;
  esac
}

TARGET="$(default_target)"
DEVICE=""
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
    --device)
      [ $# -ge 2 ] || { echo "Missing value for --device" >&2; exit 2; }
      DEVICE="$2"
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
  catalyst|ios|headless) ;;
  *)
    echo "Unsupported --target '$TARGET' (expected catalyst, ios, or headless)" >&2
    exit 2
    ;;
esac

if [ "$TARGET" = "catalyst" ] || [ "$TARGET" = "ios" ]; then
  if [ "$(uname -s)" != "Darwin" ]; then
    echo "Error: --target $TARGET requires macOS with Xcode" >&2
    exit 1
  fi
fi

if [ "$TARGET" = "catalyst" ]; then
  if ! rustup target list --installed | grep -qx 'aarch64-apple-ios-macabi'; then
    echo "Error: Rust target 'aarch64-apple-ios-macabi' is not installed." >&2
    echo "Run: rustup target add aarch64-apple-ios-macabi" >&2
    exit 1
  fi
fi

# Scrub ambient proxy and zniff environment variables so nothing leaks into the test run.
unset HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy
unset ZNIFF_DEV ZNIFF_DATA_DIR ZNIFF_ALLOW_HOSTS ZNIFF_STRICT_ALLOW_HOSTS ZNIFF_PROXY_AUTH ZNIFF_WEB_AUTH ZNIFF_WEB_PREFIX ZNIFF_WEB_ROOT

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

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zniff-mobile-e2e.XXXXXX")"
MOBILE_DATA_DIR="$TMP_DIR/data"
mkdir -p "$MOBILE_DATA_DIR"
export ZNIFF_MOBILE_DATA_DIR="$MOBILE_DATA_DIR"
export ZNIFF_MOBILE_SEED_SAMPLE="${ZNIFF_MOBILE_SEED_SAMPLE:-1}"

SHOTS_STAGE="$MOBILE_CRATE_DIR/.nsh/mobile-ui-shots"
rm -rf "$SHOTS_STAGE"
mkdir -p "$SHOTS_STAGE"

ABS_SHOTS_DIR=""
if [ -n "$SCREENSHOTS_DIR" ]; then
  mkdir -p "$SCREENSHOTS_DIR"
  ABS_SHOTS_DIR="$(cd "$SCREENSHOTS_DIR" && pwd)"
fi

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
CATALYST_PID=""

stop_catalyst_host() {
  if [ -n "$CATALYST_PID" ]; then
    pkill -TERM -P "$CATALYST_PID" >/dev/null 2>&1 || true
    kill "$CATALYST_PID" >/dev/null 2>&1 || true
    wait "$CATALYST_PID" >/dev/null 2>&1 || true
    CATALYST_PID=""
  fi
  if [ -n "${MOBILE_DATA_DIR:-}" ]; then
    pkill -TERM -f "nsh-ios-host" >/dev/null 2>&1 || true
  fi
}

cleanup() {
  local rc=$?
  stop_catalyst_host
  if [ -n "$ABS_SHOTS_DIR" ] && [ -d "$SHOTS_STAGE" ]; then
    shopt -s nullglob
    local staged_pngs=("$SHOTS_STAGE"/*.png)
    shopt -u nullglob
    if [ "${#staged_pngs[@]}" -gt 0 ]; then
      cp -f "${staged_pngs[@]}" "$ABS_SHOTS_DIR"/
    fi
  fi
  if [ -f "$TMP_DIR/user-data-before.txt" ]; then
    snapshot_user_data_dir > "$TMP_DIR/user-data-after.txt" || true
    if ! diff -u "$TMP_DIR/user-data-before.txt" "$TMP_DIR/user-data-after.txt" >&2; then
      echo "ERROR: Real user zniff data directory changed during mobile UI test run!" >&2
      rc=1
    fi
  fi
  if [ "$IS_DARWIN" -eq 1 ] && [ -f "$TMP_DIR/proxy-before.txt" ]; then
    scutil --proxy > "$TMP_DIR/proxy-after.txt" || true
    if ! diff -u "$TMP_DIR/proxy-before.txt" "$TMP_DIR/proxy-after.txt" >&2; then
      echo "ERROR: macOS system proxy configuration changed during mobile UI test run!" >&2
      rc=1
    fi
  fi
  rm -rf "$SHOTS_STAGE" "$TMP_DIR"
  exit "$rc"
}
trap cleanup EXIT INT TERM

start_catalyst_host() {
  local data_dir="$1"
  local port="$2"
  local log_file="$3"
  mkdir -p "$data_dir"
  (
    cd "$MOBILE_CRATE_DIR"
    exec env ZNIFF_MOBILE_DATA_DIR="$data_dir" ZNIFF_MOBILE_LANG=en ZNIFF_MOBILE_THEME=dark \
      "$NSH_BIN" run e2e/CatalystPreview.tsx --target catalyst --port "$port"
  ) >"$log_file" 2>&1 &
  CATALYST_PID=$!

  local ready=0
  for _ in $(seq 1 480); do
    if ! kill -0 "$CATALYST_PID" >/dev/null 2>&1; then
      echo "ERROR: Mac Catalyst host exited unexpectedly:" >&2
      cat "$log_file" >&2 || true
      exit 1
    fi
    if [ -f "$data_dir/ca.crt" ] && nc -z 127.0.0.1 "$port" >/dev/null 2>&1; then
      ready=1
      break
    fi
    sleep 0.5
  done
  if [ "$ready" -ne 1 ]; then
    echo "ERROR: Timed out waiting for Mac Catalyst host on port $port:" >&2
    cat "$log_file" >&2 || true
    exit 1
  fi
  if [ "$data_dir" != "$MOBILE_DATA_DIR" ] && [ ! -f "$MOBILE_DATA_DIR/ca.crt" ]; then
    cp -f "$data_dir/ca.crt" "$MOBILE_DATA_DIR/ca.crt"
  fi
  # Give UIKit window & host socket a brief settle window after preview CA seed.
  sleep 1
}

if [ "$TARGET" = "catalyst" ]; then
  unset ZNIFF_MOBILE_FALLBACK_TABS
  CASES_DIR="$TMP_DIR/catalyst-cases"
  mkdir -p "$CASES_DIR"
  python3 - "$MOBILE_CRATE_DIR/e2e/mobile_catalyst.test.tsx" "$CASES_DIR" "$FILTER" <<'PY'
import pathlib, re, sys

src = pathlib.Path(sys.argv[1]).read_text()
out_dir = pathlib.Path(sys.argv[2])
filter_pat = sys.argv[3]

def find_matching(text, open_idx, open_ch, close_ch):
    depth = 0
    brace_depth = 0
    i = open_idx
    n = len(text)
    in_str = None
    tpl_depths = []
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if in_str:
            if ch == "\\":
                i += 2
                continue
            if in_str == "`" and ch == "$" and nxt == "{":
                tpl_depths.append(brace_depth)
                brace_depth += 1
                if open_ch == "{":
                    depth += 1
                in_str = None
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch == "/" and nxt == "/":
            nl = text.find("\n", i + 2)
            i = n if nl == -1 else nl + 1
            continue
        if ch == "/" and nxt == "*":
            end = text.find("*/", i + 2)
            i = n if end == -1 else end + 2
            continue
        if ch in ("'", '"', "`"):
            in_str = ch
            i += 1
            continue
        if ch == "{":
            brace_depth += 1
        elif ch == "}":
            brace_depth -= 1
            if tpl_depths and brace_depth == tpl_depths[-1]:
                tpl_depths.pop()
                if open_ch == "{":
                    depth -= 1
                in_str = "`"
                i += 1
                continue
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    raise ValueError(f"Unmatched {open_ch} starting at {open_idx}")

tests = []
spans = []
pos = 0
test_re = re.compile(r"\btest\s*\(\s*(['\"])((?:\\.|(?!\1).)*)\1\s*,\s*async\s*\(\s*\)\s*=>\s*\{", re.S)
while True:
    m = test_re.search(src, pos)
    if not m:
        break
    open_brace = m.end() - 1
    close_brace = find_matching(src, open_brace, "{", "}")
    open_paren = src.find("(", m.start())
    close_paren = find_matching(src, open_paren, "(", ")")
    end = close_paren + 1
    if end < len(src) and src[end] == ";":
        end += 1
    title = m.group(2)
    body = src[open_brace + 1 : close_brace]
    body = re.sub(r"^\s*const\s+app\s*=\s*await\s+open\([^)]*\)\s*;?\s*\n?", "", body, count=1)
    tests.append((title, body))
    spans.append((m.start(), end))
    pos = end

if not tests:
    raise SystemExit(f"ERROR: Found 0 test(...) blocks in {sys.argv[1]}")

# Shared helpers come from everything outside test(...) blocks, minus top-level import lines.
chunks = []
last = 0
for s, e in spans:
    chunks.append(src[last:s])
    last = e
chunks.append(src[last:])
helpers = "\n".join(chunks)
helpers = re.sub(r"^\s*import\b[^;]*;\s*$", "", helpers, flags=re.M).strip()

matched = [(title, body) for (title, body) in tests if not filter_pat or filter_pat in title]
if not matched:
    raise SystemExit(f"ERROR: No Catalyst tests in {sys.argv[1]} match --filter '{filter_pat}'")

for idx, (title, body) in enumerate(matched, 1):
    (out_dir / f"{idx:03d}.title").write_text(title)
    (out_dir / f"{idx:03d}.steps.ts").write_text(f"{helpers}\n\n{body.strip()}\n")
PY

  CASE_FILES=("$CASES_DIR"/*.steps.ts)
  TOTAL_CASES="${#CASE_FILES[@]}"
  CASE_INDEX=0
  for steps_file in "${CASE_FILES[@]}"; do
    CASE_INDEX=$((CASE_INDEX + 1))
    case_title="$(cat "${steps_file%.steps.ts}.title")"
    CASE_DATA_DIR="$TMP_DIR/data-case-${CASE_INDEX}"
    CATALYST_PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"

    echo "==> [$CASE_INDEX/$TOTAL_CASES] Starting Mac Catalyst host (port=$CATALYST_PORT, case='$case_title')..."
    start_catalyst_host "$CASE_DATA_DIR" "$CATALYST_PORT" "$TMP_DIR/catalyst-${CASE_INDEX}.log"

    # nsh 0.11.1 `nsh test --attach=<PORT>` reads test steps from stdin only and always names the
    # generated test "steps", so `--filter` is applied above before piping each test case.
    ATTACH_CMD=("$NSH_BIN" test --attach="$CATALYST_PORT")
    if [ "$VERBOSE" -eq 1 ]; then
      ATTACH_CMD+=(-v)
    fi

    echo "==> [$CASE_INDEX/$TOTAL_CASES] Running Catalyst attach UI test '$case_title' (port=$CATALYST_PORT)..."
    (cd "$MOBILE_CRATE_DIR" && "${ATTACH_CMD[@]}" < "$steps_file")
    stop_catalyst_host
    sleep 0.3
  done
  echo "==> Passed $TOTAL_CASES Catalyst UI test(s)."
else
  if [ "$TARGET" = "headless" ]; then
    export ZNIFF_MOBILE_FALLBACK_TABS=1
  else
    unset ZNIFF_MOBILE_FALLBACK_TABS
  fi
  CMD=("$NSH_BIN" test e2e/mobile_ui.test.tsx)
  if [ "$TARGET" != "headless" ]; then
    CMD+=(--target "$TARGET")
  fi
  if [ -n "$DEVICE" ]; then
    CMD+=(--device "$DEVICE")
  fi
  if [ -n "$FILTER" ]; then
    CMD+=(--filter "$FILTER")
  fi
  if [ "$VERBOSE" -eq 1 ]; then
    CMD+=(-v)
  fi

  echo "==> Running zniff-mobile UI tests (target=$TARGET, mobile_data_dir=$ZNIFF_MOBILE_DATA_DIR)..."
  (cd "$MOBILE_CRATE_DIR" && "${CMD[@]}")
fi

if [ ! -f "$MOBILE_DATA_DIR/ca.crt" ]; then
  echo "ERROR: ZNIFF_MOBILE_DATA_DIR isolation check failed ($MOBILE_DATA_DIR/ca.crt was not created)!" >&2
  exit 1
fi
echo "==> Verified ZNIFF_MOBILE_DATA_DIR isolation ($MOBILE_DATA_DIR/ca.crt created cleanly)."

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
    echo "==> Saved ${#pngs[@]} mobile UI screenshot(s) to $ABS_SHOTS_DIR"
  fi
fi

if [ "$IS_DARWIN" -eq 1 ]; then
  scutil --proxy > "$TMP_DIR/proxy-check.txt"
  if ! diff -u "$TMP_DIR/proxy-before.txt" "$TMP_DIR/proxy-check.txt" >&2; then
    echo "ERROR: macOS system proxy configuration changed during mobile UI test run!" >&2
    exit 1
  fi
  echo "==> Verified macOS system proxy (scutil --proxy) unchanged."
fi
