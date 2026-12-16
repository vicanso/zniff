#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
IOS_DIR="$ROOT_DIR/ios"

echo "==> Running build-ios.sh --check"
bash -n "$ROOT_DIR/scripts/build-ios.sh"
bash -n "$ROOT_DIR/scripts/verify-ios-shell.sh"
"$ROOT_DIR/scripts/build-ios.sh" --check

echo "==> Verifying HostCommand, HostEvent, and zniff_tun.h C-ABI parity"
python3 - "$ROOT_DIR" <<'PY'
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
host_bridge_rs = (root / "crates/zniff-mobile/src/host_bridge.rs").read_text()
dispatcher_swift = (root / "ios/App/HostBridgeDispatcher.swift").read_text()
app_host_swift = (root / "ios/App/ZniffAppHost.swift").read_text()
app_bridging_h = (root / "ios/App/ZniffApp-Bridging-Header.h").read_text()
zniff_tun_h = (root / "crates/zniff-tun/include/zniff_tun.h").read_text()
tunnel_swift = (root / "ios/PacketTunnel/PacketTunnelProvider.swift").read_text()
project_yml = (root / "ios/project.yml").read_text()

# 1. Extract every #[serde(rename = "...")] in HostCommand and HostEvent from host_bridge.rs.
cmd_block = re.search(r"pub enum HostCommand \{(.*?)\n\}", host_bridge_rs, re.S).group(1)
rust_cmds = sorted(re.findall(r'#\[serde\(rename = "([^"]+)"\)\]', cmd_block))
swift_cmds = sorted(re.findall(r'case \w+ = "([^"]+)"', dispatcher_swift.split("enum HostBridgeEvent")[0]))
assert rust_cmds == swift_cmds, f"HostCommand mismatch: rust={rust_cmds} swift={swift_cmds}"
assert len(rust_cmds) == 12, f"Expected 12 HostCommands, got {len(rust_cmds)}"

event_block = re.search(r"pub enum HostEvent \{(.*?)\n\}", host_bridge_rs, re.S).group(1)
rust_events = sorted(re.findall(r'#\[serde\(rename = "([^"]+)"\)\]', event_block))
swift_events = sorted(re.findall(r'case \w+ = "([^"]+)"', dispatcher_swift.split("enum HostBridgeEvent")[1].split("/// 1:1 native")[0]))
assert rust_events == swift_events, f"HostEvent mismatch: rust={rust_events} swift={swift_events}"
assert len(rust_events) == 6, f"Expected 6 HostEvents, got {len(rust_events)}"

# 2. Verify all required C-ABI symbols from zniff_tun.h are referenced in PacketTunnelProvider.swift.
expected_c_syms = [
    "zniff_tun_create",
    "zniff_tun_last_error",
    "zniff_tun_set_packet_callback",
    "zniff_tun_start",
    "zniff_tun_stop",
    "zniff_tun_push_packet",
    "zniff_tun_reload_rules",
    "zniff_tun_set_mode",
    "zniff_tun_clear_ring",
    "zniff_tun_report_memory",
    "zniff_tun_stats",
    "zniff_tun_destroy",
    "ZniffTunPacketCallback",
    "ZniffTunStats",
]
for sym in expected_c_syms:
    assert sym in zniff_tun_h, f"Missing {sym} in zniff_tun.h"
    assert sym in tunnel_swift, f"Missing {sym} usage in PacketTunnelProvider.swift"

# 3. Verify wire-field parity across HostCommand/HostEvent payloads & zniff-tun TunConfig/TunStats.
all_swift = "\n".join(p.read_text() for p in sorted((root / "ios").rglob("*.swift")))
expected_bridge_fields = [
    "mode", "ring_dir", "ca_dir", "allow_hosts", "rules_text", "dns_mode", "bridge",
    "endpoint_url", "device_token", "desktop_name", "groups",
    "ca_name", "pem", "cert_der_base64", "mobileconfig_xml",
    "password", "p12_base64", "filename", "timeout_ms", "har_json",
    "active", "bytes_in", "bytes_out", "uptime_secs", "error",
    "epoch", "rev", "trusted", "detail", "uri", "peers", "reason",
]
for field in expected_bridge_fields:
    assert f'"{field}"' in all_swift, f"Missing wire field '{field}' across ios/ Swift sources"

expected_tun_fields = [
    "ca_dir", "ring_dir", "mode", "client_label", "mtu",
    "rules_text", "rule_groups", "rules_enabled", "allow_hosts_text",
    "dns", "drop_quic_on_fakedns", "memory",
    "rss_high_bytes", "rss_low_bytes", "min_available_bytes", "recover_available_bytes",
    "worker_threads", "packets_in", "packets_out", "mitm_flows", "bridge_flows",
    "memory_pressure_active", "last_rss_bytes", "last_available_bytes", "ring_epoch", "ring_total_bytes",
]
for field in expected_tun_fields:
    assert field in tunnel_swift, f"Missing zniff-tun field '{field}' in PacketTunnelProvider.swift"

# 4. Verify Bundle IDs, App Group, and bridging header wiring in project.yml + plists/entitlements.
for required in ("dev.zniff.app", "dev.zniff.app.tunnel", "group.dev.zniff.app", "libzniff_mobile.a", "libzniff_tun.a"):
    if required.startswith("lib"):
        lib_flag = f"-l{required[3:-2]}"
        assert lib_flag in project_yml, f"Missing {lib_flag} in ios/project.yml"
    else:
        assert required in project_yml, f"Missing {required} in ios/project.yml"

app_c_syms = sorted(set(re.findall(r"\b(zniff_mobile_[a-z0-9_]+)\s*\(", app_bridging_h)))
assert len(app_c_syms) == 11, f"Expected 11 zniff_mobile_* functions, got {app_c_syms}"
for sym in app_c_syms:
    assert sym in app_host_swift, f"Missing {sym} usage in ios/App/ZniffAppHost.swift"

app_plist = (root / "ios/App/Info.plist").read_text()
for key in ("NSCameraUsageDescription", "NSLocalNetworkUsageDescription", "NSBonjourServices", "_zniff._tcp", "UIApplicationSceneManifest"):
    assert key in app_plist, f"Missing {key} in ios/App/Info.plist"

tun_plist = (root / "ios/PacketTunnel/Info.plist").read_text()
assert "com.apple.networkextension.packet-tunnel" in tun_plist

for ent_path in ("ios/App/ZniffApp.entitlements", "ios/PacketTunnel/PacketTunnel.entitlements"):
    ent_text = (root / ent_path).read_text()
    assert "packet-tunnel-provider" in ent_text, f"Missing packet-tunnel-provider in {ent_path}"
    assert "group.dev.zniff.app" in ent_text, f"Missing group.dev.zniff.app in {ent_path}"

print(f"Contract parity OK: {len(rust_cmds)} commands, {len(rust_events)} events, {len(expected_c_syms)} tun C-ABI symbols, {len(app_c_syms)} app C-ABI symbols.")
PY

echo "==> Verifying bridging headers preprocess cleanly with Clang"
SDK_SIM=$(xcrun --sdk iphonesimulator --show-sdk-path)
xcrun clang -fsyntax-only -x objective-c "$IOS_DIR/App/ZniffApp-Bridging-Header.h" -isysroot "$SDK_SIM" -target arm64-apple-ios16.0-simulator
xcrun clang -fsyntax-only -x c "$IOS_DIR/PacketTunnel/ZniffTun-Bridging-Header.h" -isysroot "$SDK_SIM" -target arm64-apple-ios16.0-simulator

echo "==> All iOS shell checks passed"
