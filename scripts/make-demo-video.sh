#!/usr/bin/env bash
# scripts/make-demo-video.sh
# Records a narrated-style product demo of zniff on macOS and renders
# screenshots/zniff_demo.mp4 (1920x1080, 60 fps) + screenshots/zniff_demo_poster.png (Frame 0).
#
# How it differs from a plain screen capture:
#   * Frame 0 opens on an unobstructed Retina hero capture with a sleek bottom title bar;
#   * the cursor glides along eased paths and text is typed key by key;
#   * the storyboard below *is* the final pacing (no dead time from tooling);
#   * a virtual camera zooms into whatever the scene is about;
#   * chapter captions (EN + 中文), a backdrop with shadow, hero intro and outro cards.
#
# Needs: macOS 14+, ffmpeg, Xcode command line tools (swiftc), Screen Recording and
# Accessibility permission for the terminal. It takes over mouse and keyboard
# for about a minute and temporarily switches the system appearance.
#
# Env: ZNIFF_BIN=<path> to skip building, DEMO_OUT=<file.mp4>,
#      DEMO_POSTER_OUT=<file.png>, DEMO_LANG=en|zh, DEMO_KEEP=1 to keep temp run files.

set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/demo-video/lib.sh"

OUT="${DEMO_OUT:-$REPO_ROOT/screenshots/zniff_demo.mp4}"
POSTER_OUT="${DEMO_POSTER_OUT:-$REPO_ROOT/screenshots/zniff_demo_poster.png}"
RAW="$WORK/raw.mov"
export DRV_LOG="$WORK/driver.log"
rm -f "$RAW" "$RAW.start" "$DRV_LOG"

ORIGINAL_DARK="$(osascript -e 'tell application "System Events" to tell appearance preferences to get dark mode' 2>/dev/null || echo true)"
cleanup_all() {
    demo_cleanup
    if [ "${DEMO_KEEP:-0}" != "1" ]; then
        rm -rf "$WORK"
    fi
}
trap cleanup_all EXIT INT TERM
osascript -e 'tell application "System Events" to tell appearance preferences to set dark mode to true' >/dev/null 2>&1 || true

demo_build_driver
swiftc -O "$DEMO_DIR/assets.swift" -o "$WORK/assets" 2>/dev/null
swiftc -O "$DEMO_DIR/recorder.swift" -o "$WORK/recorder" 2>/dev/null
demo_find_binary
demo_start_mock
demo_write_config
demo_launch_app
caffeinate -d -t 300 &
CAFF_PID=$!

d() { "$DRV" "$@"; }
mark() { d mark "$@"; }
cam() { d cam "$@"; }
row() { echo $((133 + 34 * ($1 - 1) + ${2:-0})); }
hold() { sleep "$1"; }

d move 18 672 0.2
demo_front
echo "==> Recording window $WID..."
# ScreenCaptureKit window capture: only zniff's own pixels end up in the file,
# even if another window is moved on top of it during the recording.
"$WORK/recorder" "$WID" "$RAW" &
REC_PID=$!
sleep 1.5
# Keep our exact zniff PID frontmost so clicks land on it.
for _ in {1..20}; do
    demo_front
    sleep 0.3
    [ "$(osascript -e 'tell application "System Events" to get unix id of first process whose frontmost is true' 2>/dev/null)" = "$ZNIFF_PID" ] && break
done
sleep 0.6

# ----------------------------------------------------------------- storyboard
mark begin
hold 0.45

# Chapter 01 — Live HTTP + background non-HTTP TCP capture
mark capture "Capture every request, live" "实时捕获每一个请求"
cam 1.25 460 320 1.2
demo_traffic 0.22
hold 1.1

# Chapter 02 — TSX hook preview card (hero Frame 0!) + GraphQL, PNG, Protobuf
mark inspect "TSX hook cards & rich body viewers" "TSX 脚本预览卡片与 GraphQL、图片、Protobuf 深度解析"
cam 1.25 830 360 1.0
d click 292 "$(row 11)" 0.45
d move -30 473 0.2
hold 1.2
mark hero
hold 1.3
d click 292 "$(row 5)" 0.45
d move -30 269 0.18
hold 2.1
d click 292 "$(row 2)" 0.45
d move -30 167 0.18
hold 1.9
d click 292 "$(row 8)" 0.45
d move -30 371 0.18
hold 1.9

# Chapter 03 — Non-HTTP TCP/TLS tunnels on demand
mark nonhttp "Inspect non-HTTP TCP/TLS tunnels on demand" "按需显隐非 HTTP（TCP / TLS）原始连接"
cam 1.3 760 320 0.95
d move -30 64 0.16
d move 292 64 0.18
d click 745 64 0.35
hold 0.85
d move 292 64 0.25
d click 292 "$(row 6)" 0.35
d move -30 303 0.2
hold 2.5
d move -30 64 0.16
d move 292 64 0.18
d click 754 64 0.32
hold 0.75

# Chapter 04 — Filter query language
mark filter "Filter with a tiny query language" "简洁的过滤语法，随打随筛"
cam 1.4 500 250 0.95
d click 440 64 0.45
hold 0.25
d type "POST" 10
hold 1.5
d key 0 cmd
d type "status:5xx|304" 12
hold 1.6
d key 0 cmd
d type "body:alice" 12
hold 1.6
d key 0 cmd
d key 51
d key 53
cam 1 640 360 0.85
hold 0.6

# Chapter 05 — Waterfall & Sequence diagram
mark sequence "One click to a waterfall & sequence diagram" "一键生成瀑布图与时序图"
d click 897 20 0.5
hold 0.5
d click 1182 85 0.5
cam 1.4 1050 380 0.95
hold 2.3
d click 1019 414 0.5
hold 2.2
d click 1220 79 0.5
cam 1 640 360 0.85
hold 0.5

# Chapter 06 — Breakpoints (Continue + Drop)
mark breakpoint "Pause, edit and resume requests" "断点拦截：改完再放行"
req GET "http://api.vicanso.dev/api/v1/checkout/payment" &
BP_PIDS="$!"
sleep 0.3
req POST "http://api.vicanso.dev/api/v1/checkout/confirm" -H 'Content-Type: application/json' -d '{"orderId":"ord_88231"}' &
BP_PIDS="$BP_PIDS $!"
hold 0.7
cam 1.5 920 130 0.95
d move 1075 62 0.75
hold 1.0
d click 1075 62 0.15
hold 1.4
d click 1244 62 0.55
hold 1.4
cam 1 640 360 0.85
hold 0.5

# Chapter 07 — 17 rewrite rules & Cmd+Shift+P Command Palette
mark rules "17 rewrite rules & Cmd+Shift+P command palette" "17 种改写规则与 Cmd+Shift+P 命令面板"
d click 1074 20 0.5
cam 1.3 760 280 0.9
hold 1.4
d click 1071 350 0.45
hold 1.3
d click 578 66 0.45
hold 1.1
d key 53
d move -30 66 0.2
d move -30 473 0.12
hold 0.25
cam 1.25 640 240 0.7
d key 35 cmd shift
hold 0.55
d type "non-http" 12
hold 1.6
d key 53
cam 1 640 360 0.8
hold 0.4

# Chapter 08 — Native Light & Dark mode
mark theme "Native app that follows light & dark mode" "原生应用，自动适配深浅色"
d click 292 "$(row 11)" 0.45
d move -30 473 0.2
hold 0.9
osascript -e 'tell application "System Events" to tell appearance preferences to set dark mode to false' >/dev/null 2>&1 || true
hold 3.8
mark end
# ---------------------------------------------------------------------------

sleep 0.5
kill -INT "$REC_PID" 2>/dev/null || true
wait "$REC_PID" 2>/dev/null || true
unset REC_PID
kill "$CAFF_PID" 2>/dev/null || true
unset CAFF_PID
demo_cleanup

echo "==> Composing video..."
mkdir -p "$(dirname "$OUT")" "$(dirname "$POSTER_OUT")"
python3 "$DEMO_DIR/compose.py" "$RAW" "$DRV_LOG" "$WORK" "$WORK/assets" "$REPO_ROOT/icons/zniff.icns" "$OUT" "$POSTER_OUT"
if [ "${DEMO_KEEP:-0}" != "1" ]; then
    rm -rf "$WORK"
fi
trap - EXIT INT TERM
echo "==> Done: $OUT ($(du -h "$OUT" | cut -f1)) | poster: $POSTER_OUT"
