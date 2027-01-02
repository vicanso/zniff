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
import json
import pathlib
import plistlib
import re
import subprocess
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
assert len(rust_cmds) == 18, f"Expected 18 HostCommands, got {len(rust_cmds)}"

event_block = re.search(r"pub enum HostEvent \{(.*?)\n\}", host_bridge_rs, re.S).group(1)
rust_events = sorted(re.findall(r'#\[serde\(rename = "([^"]+)"\)\]', event_block))
swift_events = sorted(re.findall(r'case \w+ = "([^"]+)"', dispatcher_swift.split("enum HostBridgeEvent")[1].split("/// 1:1 native")[0]))
assert rust_events == swift_events, f"HostEvent mismatch: rust={rust_events} swift={swift_events}"
assert len(rust_events) == 8, f"Expected 8 HostEvents, got {len(rust_events)}"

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
    "mode", "ring_dir", "ca_dir", "allow_hosts", "rules_text", "bypass_text", "dns_mode", "drop_quic_on_fakedns", "bridge",
    "endpoint_url", "device_token", "desktop_name", "groups",
    "ca_name", "pem", "cert_der_base64", "mobileconfig_xml",
    "password", "p12_base64", "filename", "timeout_ms", "har_json",
    "active", "bytes_in", "bytes_out", "uptime_secs", "memory_pressure", "error",
    "epoch", "rev", "trusted", "detail", "uri", "peers", "reason",
    "supported", "full_list", "apps", "selected_packages", "needs_restart", "handled",
    "channel", "billing_supported", "product_id", "formatted_price_yearly", "formatted_price_lifetime",
]
for field in expected_bridge_fields:
    assert f'"{field}"' in all_swift, f"Missing wire field '{field}' across ios/ Swift sources"

expected_tun_fields = [
    "ca_dir", "ring_dir", "mode", "client_label", "mtu",
    "rules_text", "rule_groups", "rules_enabled", "bypass_text", "allow_hosts_text",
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

app_plist_data = plistlib.loads(app_plist.encode("utf-8"))
assert app_plist_data.get("ITSAppUsesNonExemptEncryption") is False, "ITSAppUsesNonExemptEncryption must be false"
assert app_plist_data.get("LSSupportsOpeningDocumentsInPlace") is False, "LSSupportsOpeningDocumentsInPlace must be false"
assert app_plist_data.get("NSSupportsLiveActivities") is True, "NSSupportsLiveActivities must be true"
localizations = app_plist_data.get("CFBundleLocalizations") or []
for lang in ("en", "zh-Hans"):
    assert lang in localizations, f"Missing '{lang}' in CFBundleLocalizations"

doc_types = app_plist_data.get("CFBundleDocumentTypes") or []
assert any(
    "com.janodvarko.har" in (entry.get("LSItemContentTypes") or [])
    and entry.get("LSHandlerRank") == "Alternate"
    for entry in doc_types
), "Missing .har CFBundleDocumentTypes entry for com.janodvarko.har with LSHandlerRank=Alternate"

ut_decls = app_plist_data.get("UTImportedTypeDeclarations") or []
assert any(
    entry.get("UTTypeIdentifier") == "com.janodvarko.har"
    and "public.json" in (entry.get("UTTypeConformsTo") or [])
    and "public.data" in (entry.get("UTTypeConformsTo") or [])
    and "har" in ((entry.get("UTTypeTagSpecification") or {}).get("public.filename-extension") or [])
    for entry in ut_decls
), "Missing .har UTImportedTypeDeclarations entry for com.janodvarko.har"

for locale in ("en", "zh-Hans"):
    strings_path = root / f"ios/App/{locale}.lproj/InfoPlist.strings"
    assert strings_path.is_file(), f"Missing {strings_path}"
    raw_json = subprocess.check_output(["plutil", "-convert", "json", "-o", "-", str(strings_path)])
    parsed_strings = json.loads(raw_json.decode("utf-8"))
    for key in ("NSCameraUsageDescription", "NSLocalNetworkUsageDescription"):
        assert str(parsed_strings.get(key, "")).strip(), f"Missing {key} in {strings_path}"

expected_reasons = {
    "NSPrivacyAccessedAPICategoryFileTimestamp": ["C617.1"],
    "NSPrivacyAccessedAPICategorySystemBootTime": ["35F9.1"],
    "NSPrivacyAccessedAPICategoryDiskSpace": ["E174.1"],
    "NSPrivacyAccessedAPICategoryUserDefaults": ["CA92.1"],
}
for target_dir, rel_manifest in (
    ("App", "App/PrivacyInfo.xcprivacy"),
    ("PacketTunnel", "PacketTunnel/PrivacyInfo.xcprivacy"),
):
    privacy_path = root / "ios" / rel_manifest
    assert privacy_path.is_file(), f"Missing {privacy_path}"
    manifest = plistlib.loads(privacy_path.read_bytes())
    assert manifest.get("NSPrivacyTracking") is False, f"NSPrivacyTracking must be false in {privacy_path}"
    assert manifest.get("NSPrivacyTrackingDomains") == [], f"NSPrivacyTrackingDomains must be empty in {privacy_path}"
    assert manifest.get("NSPrivacyCollectedDataTypes") == [], f"NSPrivacyCollectedDataTypes must be empty in {privacy_path}"
    api_types = {
        entry.get("NSPrivacyAccessedAPIType"): entry.get("NSPrivacyAccessedAPITypeReasons")
        for entry in (manifest.get("NSPrivacyAccessedAPITypes") or [])
    }
    assert api_types == expected_reasons, f"PrivacyInfo API reasons mismatch in {privacy_path}: {api_types}"
    assert rel_manifest in project_yml, f"Missing {rel_manifest} in ios/project.yml"

assert "App/Assets.xcassets" in project_yml, "Missing App/Assets.xcassets in ios/project.yml"
assert "ASSETCATALOG_COMPILER_APPICON_NAME: AppIcon" in project_yml, "Missing ASSETCATALOG_COMPILER_APPICON_NAME: AppIcon in ios/project.yml"
assets_root = root / "ios/App/Assets.xcassets"
assert (assets_root / "Contents.json").is_file(), "Missing ios/App/Assets.xcassets/Contents.json"
appicon_contents_path = assets_root / "AppIcon.appiconset/Contents.json"
assert appicon_contents_path.is_file(), f"Missing {appicon_contents_path}"
appicon_contents = json.loads(appicon_contents_path.read_text())
assert any(
    img.get("filename") == "AppIcon-1024.png" and img.get("size") == "1024x1024"
    for img in (appicon_contents.get("images") or [])
), "AppIcon.appiconset/Contents.json missing 1024x1024 AppIcon-1024.png entry"

appicon_png = assets_root / "AppIcon.appiconset/AppIcon-1024.png"
assert appicon_png.is_file(), f"Missing {appicon_png}"
sips_out = subprocess.check_output(
    ["sips", "-g", "pixelWidth", "-g", "pixelHeight", "-g", "hasAlpha", str(appicon_png)],
    text=True,
)
assert "pixelWidth: 1024" in sips_out, f"AppIcon-1024.png width is not 1024:\n{sips_out}"
assert "pixelHeight: 1024" in sips_out, f"AppIcon-1024.png height is not 1024:\n{sips_out}"
assert "hasAlpha: no" in sips_out, f"AppIcon-1024.png must have no alpha channel:\n{sips_out}"

tun_plist = (root / "ios/PacketTunnel/Info.plist").read_text()
assert "com.apple.networkextension.packet-tunnel" in tun_plist

shortcuts_path = root / "ios/App/ZniffShortcuts.swift"
assert shortcuts_path.is_file(), f"Missing {shortcuts_path}"
shortcuts_src = shortcuts_path.read_text()
for sym in (
    "StartZniffCaptureIntent",
    "StopZniffCaptureIntent",
    "ToggleZniffCaptureIntent",
    "AppShortcutsProvider",
    "vpn_disclosure_accepted",
):
    assert sym in shortcuts_src, f"Missing '{sym}' in {shortcuts_path}"

live_activity_path = root / "ios/App/CaptureLiveActivity.swift"
assert live_activity_path.is_file(), f"Missing {live_activity_path}"
live_activity_src = live_activity_path.read_text()
for sym in (
    "ZniffCaptureActivityAttributes",
    "ActivityKit",
    "@available(iOS 16.1, *)",
    "CaptureLiveActivityController",
):
    assert sym in live_activity_src, f"Missing '{sym}' in {live_activity_path}"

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
