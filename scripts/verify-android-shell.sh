#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> [1/4] Checking shell script syntax"
bash -n scripts/build-android.sh
bash -n scripts/verify-android-shell.sh

echo "==> [2/4] Parsing all Android XML manifests & resources"
python3 - <<'PY'
import pathlib
import xml.etree.ElementTree as ET

xml_files = sorted(pathlib.Path("android").rglob("*.xml"))
assert xml_files, "No XML files found under android/"
for path in xml_files:
    ET.parse(path)
    print(f"  OK XML: {path}")
PY

echo "==> [3/4] Checking 1:1 JNI & HostBridge contracts against Rust sources"
python3 - <<'PY'
import pathlib
import re

# 1. Verify ZniffTunBridge.kt <-> crates/zniff-tun/src/jni_bridge.rs (all 12 exports)
jni_rs = pathlib.Path("crates/zniff-tun/src/jni_bridge.rs").read_text(encoding="utf-8")
bridge_kt = pathlib.Path("android/app/src/main/java/dev/zniff/tun/ZniffTunBridge.kt").read_text(encoding="utf-8")

assert "package dev.zniff.tun" in bridge_kt, "ZniffTunBridge.kt missing package dev.zniff.tun"
assert "object ZniffTunBridge" in bridge_kt, "ZniffTunBridge.kt missing object ZniffTunBridge"
assert 'System.loadLibrary("zniff_tun")' in bridge_kt, "ZniffTunBridge.kt missing System.loadLibrary(\"zniff_tun\")"

fn_blocks = re.findall(
    r'pub\s+extern\s+"system"\s+fn\s+Java_dev_zniff_tun_ZniffTunBridge_(\w+)<[^>]+>\((.*?)\)(?:\s*->\s*([^\s{]+))?\s*\{',
    jni_rs,
    flags=re.S,
)
assert len(fn_blocks) == 12, f"Expected 12 JNI exports in jni_bridge.rs, got {len(fn_blocks)}"

rust_to_kotlin = {
    "JString": "String",
    "jlong": "Long",
    "jint": "Int",
    "jboolean": "Boolean",
    "JByteArray": "ByteArray",
}
ret_to_kotlin = {
    None: None,
    "jlong": "Long",
    "jboolean": "Boolean",
    "JByteArray": "ByteArray?",
    "JString": "String",
}

for fn_name, raw_params, raw_ret in fn_blocks:
    params = []
    for line in raw_params.splitlines():
        line = line.strip().rstrip(",")
        if not line or line.startswith("mut env:") or line.startswith("_class:"):
            continue
        m = re.match(r"(\w+)\s*:\s*([A-Za-z0-9_]+)", line)
        assert m, f"Could not parse JNI param '{line}' in {fn_name}"
        params.append(rust_to_kotlin[m.group(2)])
    ret_base = raw_ret.split("<")[0] if raw_ret else None
    kt_ret = ret_to_kotlin[ret_base]

    kt_match = re.search(
        rf"@JvmStatic\s+external\s+fun\s+{re.escape(fn_name)}\(([^)]*)\)(?:\s*:\s*([A-Za-z0-9_?]+))?",
        bridge_kt,
    )
    assert kt_match, f"Missing @JvmStatic external fun {fn_name} in ZniffTunBridge.kt"
    kt_params_raw = kt_match.group(1).strip()
    kt_params = [p.split(":")[1].strip() for p in kt_params_raw.split(",") if p.strip()]
    kt_actual_ret = kt_match.group(2)
    assert kt_params == params, f"Param mismatch for {fn_name}: rust={params} vs kotlin={kt_params}"
    assert kt_actual_ret == kt_ret, f"Return mismatch for {fn_name}: rust={kt_ret} vs kotlin={kt_actual_ret}"
    print(f"  OK JNI 1:1: {fn_name}({', '.join(params)}) -> {kt_ret or 'Unit'}")

# Verify TunStats JSON fields & TunConfig/RulesReloadPayload fields from crates/zniff-tun/src/config.rs
tun_cfg_rs = pathlib.Path("crates/zniff-tun/src/config.rs").read_text(encoding="utf-8")
for field in [
    "packets_in", "packets_out", "bytes_in", "bytes_out",
    "tcp_active", "tcp_total", "udp_active", "udp_total",
    "dns_queries", "fakedns_hits", "mitm_flows", "bridge_flows",
    "pressure_passthroughs", "dropped_packets", "memory_pressure_active",
    "last_rss_bytes", "last_available_bytes", "ring_epoch", "ring_total_bytes",
]:
    assert field in tun_cfg_rs and f'"{field}"' in bridge_kt, f"Missing TunStats field {field}"

for cfg_key in ["ca_dir", "ring_dir", "mode", "client_label", "mtu", "rules_text", "rules_enabled", "bypass_text", "allow_hosts_text", "dns", "rule_groups"]:
    assert f'"{cfg_key}"' in bridge_kt, f"Missing TunConfig/RulesReloadPayload key '{cfg_key}' in ZniffTunBridge.kt"

# 2. Verify HostBridgeDispatcher.kt <-> crates/zniff-mobile/src/host_bridge.rs
host_rs = pathlib.Path("crates/zniff-mobile/src/host_bridge.rs").read_text(encoding="utf-8")
disp_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/HostBridgeDispatcher.kt").read_text(encoding="utf-8")
vpn_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/ZniffVpnService.kt").read_text(encoding="utf-8")
mdns_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/MdnsDiscoveryHelper.kt").read_text(encoding="utf-8")
play_billing_kt = pathlib.Path("android/app/src/play/java/dev/zniff/app/BillingBridge.kt").read_text(encoding="utf-8")
gh_billing_kt = pathlib.Path("android/app/src/github/java/dev/zniff/app/BillingBridge.kt").read_text(encoding="utf-8")

method_block = re.search(r'pub\s+fn\s+method\(&self\).*?match\s+self\s*\{(.*?)\n\s*\}', host_rs, flags=re.S)
assert method_block, "Could not locate HostCommand::method(&self) in host_bridge.rs"
cmd_methods = re.findall(r'Self::\w+(?:\(_\))?\s*=>\s*"([^"]+)"', method_block.group(1))
assert len(cmd_methods) == 18, f"Expected 18 HostCommand methods in host_bridge.rs, got {len(cmd_methods)}"
for cmd in cmd_methods:
    m_const = re.search(rf'const\s+val\s+(CMD_\w+)\s*=\s*"{re.escape(cmd)}"', disp_kt)
    assert m_const, f"Missing HostCommand constant for '{cmd}' in HostBridgeDispatcher.kt"
    const_name = m_const.group(1)
    assert re.search(rf'nshView\.handle\({re.escape(const_name)}\)', disp_kt), (
        f"Command {cmd} ({const_name}) not registered via nshView.handle(...) in HostBridgeDispatcher.kt"
    )
    print(f"  OK HostCommand: {cmd} -> {const_name}")

channels_block = re.search(r'pub\s+const\s+fn\s+channel_names\(\).*?&\[(.*?)\]', host_rs, flags=re.S)
assert channels_block, "Could not locate HostEvent::channel_names() in host_bridge.rs"
event_names = re.findall(r'"([^"]+)"', channels_block.group(1))
assert len(event_names) == 8, f"Expected 8 HostEvent channels, got {len(event_names)}"
for ev in event_names:
    m_const = re.search(rf'const\s+val\s+(EVENT_\w+)\s*=\s*"{re.escape(ev)}"', disp_kt)
    assert m_const, f"Missing HostEvent constant for '{ev}' in HostBridgeDispatcher.kt"
    const_name = m_const.group(1)
    assert re.search(rf'sendEvent\(\s*{re.escape(const_name)}', disp_kt), (
        f"Event {ev} ({const_name}) not emitted via sendEvent(...) in HostBridgeDispatcher.kt"
    )
    print(f"  OK HostEvent: {ev} -> {const_name}")

# Check key payload field contracts across Kotlin handlers
combined_kt = "\n".join([disp_kt, vpn_kt, mdns_kt, bridge_kt, play_billing_kt, gh_billing_kt])
required_wire_fields = [
    "ring_dir", "ca_dir", "allow_hosts", "rules_text", "bypass_text", "dns_mode", "drop_quic_on_fakedns", "bridge",
    "endpoint_url", "device_token", "groups", "ca_name", "pem", "cert_der_base64",
    "sha256_fingerprint", "password", "p12_base64", "filename", "timeout_ms", "har_json",
    "active", "mode", "bytes_in", "bytes_out", "uptime_secs", "memory_pressure", "error",
    "epoch", "rev", "trusted", "detail", "uri", "peers", "id", "name", "host", "port", "pair_uri", "reason",
    "supported", "full_list", "apps", "selected_packages", "package_name",
    "display_name", "is_system", "packages", "needs_restart",
    "handled", "scope", "allow_root_ca_helper", "helper_info",
    "product_id", "channel", "billing_supported", "formatted_price_yearly", "formatted_price_lifetime",
]
for field in required_wire_fields:
    assert f'"{field}"' in combined_kt, f"Wire contract field '\"{field}\"' missing in Kotlin host bridge"
ca_helper_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/CaTrustHelper.kt").read_text(encoding="utf-8")
assert "val scope: String = \"none\"" in ca_helper_kt, "TrustProbeResult must expose scope: String"
for scope_val in ('"system"', '"user"', '"none"'):
    assert scope_val in ca_helper_kt, f"CaTrustHelper.kt missing TrustProbeResult scope {scope_val}"
for helper_call in (
    "FlavorCapabilities.listCapturableApps",
    "FlavorCapabilities.setSelectedAllowedPackages",
    "CaTrustHelper.probeAndroidCaStore",
    "FlavorCapabilities.systemCaHelperInfo",
):
    assert helper_call in disp_kt, f"HostBridgeDispatcher.kt must call {helper_call}"
print(f"  OK Wire Fields: {len(required_wire_fields)} verified")
PY

echo "==> [4/5] Checking flavor manifests & FlavorCapabilities parity"
python3 - <<'PY'
import pathlib
import re

main_manifest = pathlib.Path("android/app/src/main/AndroidManifest.xml").read_text(encoding="utf-8")
play_manifest = pathlib.Path("android/app/src/play/AndroidManifest.xml").read_text(encoding="utf-8")
gh_manifest = pathlib.Path("android/app/src/github/AndroidManifest.xml").read_text(encoding="utf-8")
gradle_app = pathlib.Path("android/app/build.gradle.kts").read_text(encoding="utf-8")

assert "QUERY_ALL_PACKAGES" not in main_manifest, "main manifest must NOT request QUERY_ALL_PACKAGES"
assert "QUERY_ALL_PACKAGES" not in play_manifest, "play manifest must NOT request QUERY_ALL_PACKAGES"
assert "QUERY_ALL_PACKAGES" in gh_manifest, "github manifest MUST declare QUERY_ALL_PACKAGES"

for perm in [
    "android.permission.INTERNET",
    "android.permission.FOREGROUND_SERVICE",
    "android.permission.FOREGROUND_SERVICE_SPECIAL_USE",
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.CAMERA",
    "android.permission.ACCESS_NETWORK_STATE",
]:
    assert perm in main_manifest, f"Missing permission {perm} in main manifest"

assert "${applicationId}.fileprovider" in main_manifest, "FileProvider authority must be ${applicationId}.fileprovider"
assert "PROPERTY_SPECIAL_USE_FGS_SUBTYPE" in main_manifest, "Missing specialUse FGS property for targetSdk 35"
assert 'android:allowBackup="false"' in main_manifest, "allowBackup must be false to protect ca.key"

assert 'applicationId = "dev.zniff.app"' in gradle_app
assert "minSdk = 26" in gradle_app
assert "targetSdk = 35" in gradle_app
for abi in ["arm64-v8a", "armeabi-v7a", "x86_64"]:
    assert abi in gradle_app, f"Missing ABI {abi} in app/build.gradle.kts"
assert re.search(r'^        versionName = "[^"]+"$', gradle_app, flags=re.M), (
    'Makefile sync-version requires exact `        versionName = "..."` line in app/build.gradle.kts'
)
for marker in [
    "signingConfigs",
    "ANDROID_KEYSTORE_FILE",
    "ANDROID_KEYSTORE_PASSWORD",
    "ANDROID_KEY_ALIAS",
    "ANDROID_KEY_PASSWORD",
    "zniff.versionName",
    "zniff.versionCode",
]:
    assert marker in gradle_app, (
        f"Missing release signing/version marker '{marker}' in app/build.gradle.kts"
    )

play_cap = pathlib.Path("android/app/src/play/java/dev/zniff/app/FlavorCapabilities.kt").read_text(encoding="utf-8")
gh_cap = pathlib.Path("android/app/src/github/java/dev/zniff/app/FlavorCapabilities.kt").read_text(encoding="utf-8")
assert "IS_PLAY_FLAVOR: Boolean = true" in play_cap
assert "IS_PLAY_FLAVOR: Boolean = false" in gh_cap
assert "/apex/com.android.conscrypt/cacerts" in gh_cap
assert "/apex/com.android.conscrypt/cacerts" not in play_cap

for sym in [
    "listCapturableApps",
    "selectedAllowedPackages",
    "setSelectedAllowedPackages",
    "selectedDisallowedPackages",
    "systemCaHelperInfo",
    "buildSystemCaInstallScript",
]:
    assert f"fun {sym}(" in play_cap, f"Missing {sym} in play FlavorCapabilities"
    assert f"fun {sym}(" in gh_cap, f"Missing {sym} in github FlavorCapabilities"

print("  OK Flavor manifests, permissions, ABIs, and FlavorCapabilities parity")

# Play Billing v7 flavor isolation & BillingBridge parity
assert '"playImplementation"("com.android.billingclient:billing-ktx:7.1.1")' in gradle_app, (
    'app/build.gradle.kts must declare "playImplementation"("com.android.billingclient:billing-ktx:7.1.1")'
)
billing_lines = [line for line in gradle_app.splitlines() if "billingclient" in line.lower()]
assert billing_lines and all('"playImplementation"' in line for line in billing_lines), (
    f'billingclient dependency MUST be scoped strictly to "playImplementation": {billing_lines}'
)
assert not any("githubImplementation" in line for line in billing_lines), (
    "github flavor must not pull com.android.billingclient"
)

play_billing = pathlib.Path("android/app/src/play/java/dev/zniff/app/BillingBridge.kt").read_text(encoding="utf-8")
gh_billing = pathlib.Path("android/app/src/github/java/dev/zniff/app/BillingBridge.kt").read_text(encoding="utf-8")
main_act_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/MainActivity.kt").read_text(encoding="utf-8")
assert "com.android.billingclient" not in gh_billing, "github BillingBridge must not import Play Billing"
assert "com.google.android.gms" not in gh_billing, "github BillingBridge must have zero GMS imports"
for sig in [
    "fun statusSnapshot(context: Context): Map<String, Any?>",
    "fun initialize(activity: ComponentActivity, onUpdated: (Map<String, Any?>) -> Unit)",
    "fun launchPurchase(",
    "fun restorePurchases(",
    "fun release()",
]:
    assert sig in play_billing, f"play BillingBridge missing {sig}"
    assert sig in gh_billing, f"github BillingBridge missing {sig}"
for marker in [
    "PendingPurchasesParams.newBuilder()",
    ".enableOneTimeProducts()",
    ".build()",
    "AcknowledgePurchaseParams",
    "Purchase.PurchaseState.PURCHASED",
    "queryPurchasesAsync",
    "zniff_pro_yearly",
    "zniff_pro_lifetime",
]:
    assert marker in play_billing, f"play BillingBridge missing {marker}"
assert "ZNIFF_DISTRIBUTION_CHANNEL" in main_act_kt, "MainActivity missing ZNIFF_DISTRIBUTION_CHANNEL"
assert "refreshBillingOnResume()" in main_act_kt, "MainActivity missing refreshBillingOnResume()"
host_disp_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/HostBridgeDispatcher.kt").read_text(encoding="utf-8")
for label, src in [
    ("android/app/build.gradle.kts", gradle_app),
    ("MainActivity.kt", main_act_kt),
    ("HostBridgeDispatcher.kt", host_disp_kt),
]:
    assert "COMMERCIAL_ENABLED" in src, f"{label} missing COMMERCIAL_ENABLED"
print("  OK Play Billing v7 flavor isolation & BillingBridge parity")

build_android = pathlib.Path("scripts/build-android.sh").read_text(encoding="utf-8")
assert 'name = "zniff_android_runner"' in build_android, (
    "build-android.sh must name runner lib 'zniff_android_runner' to avoid colliding with nsh-platform-android"
)
assert 'name = "nsh"' not in build_android, (
    "build-android.sh must not name runner lib 'nsh' (collides with nsh-platform-android)"
)
assert "[target.'cfg(target_os = \"android\")'.dependencies]" in build_android, (
    "build-android.sh missing target-gated nsh-platform-android dependency table"
)
assert "use nsh_platform_android::" not in build_android, (
    "build-android.sh must import via `nsh::*`, not `nsh_platform_android::*`"
)
for marker in [
    "nsh::ui_sets!",
    "nsh::main!(app_root())",
    '.app_id("dev.zniff.app")',
    'caps.host = vec!["*".to_owned()]',
    "max-page-size=16384",
]:
    assert marker in build_android, (
        f"Missing runner marker '{marker}' in scripts/build-android.sh"
    )

tun_build_rs = pathlib.Path("crates/zniff-tun/build.rs")
assert tun_build_rs.is_file(), "Missing crates/zniff-tun/build.rs"
tun_build_text = tun_build_rs.read_text(encoding="utf-8")
for marker in ["max-page-size=16384", "--pack-dyn-relocs=android"]:
    assert marker in tun_build_text, f"Missing '{marker}' in crates/zniff-tun/build.rs"

print("  OK zniff-android-runner & zniff-tun Android build contracts")
PY

echo "==> [5/5] Checking adaptive icon, Quick Settings tile, localization parity & Play AAB CI"
python3 - <<'PY'
import pathlib
import re
import xml.etree.ElementTree as ET

ANDROID_NS = "{http://schemas.android.com/apk/res/android}"

# 1. Adaptive launcher icon drawables & mipmap-anydpi-v26 XMLs
res_dir = pathlib.Path("android/app/src/main/res")
for rel in [
    "drawable/ic_launcher_background.xml",
    "drawable/ic_launcher_foreground.xml",
    "drawable/ic_launcher_monochrome.xml",
    "mipmap-anydpi-v26/ic_launcher.xml",
    "mipmap-anydpi-v26/ic_launcher_round.xml",
]:
    assert (res_dir / rel).is_file(), f"Missing launcher icon resource: res/{rel}"

for vec_rel in [
    "drawable/ic_launcher_background.xml",
    "drawable/ic_launcher_foreground.xml",
    "drawable/ic_launcher_monochrome.xml",
]:
    root = ET.parse(res_dir / vec_rel).getroot()
    assert root.tag == "vector", f"{vec_rel}: root tag must be <vector>"
    assert root.attrib.get(f"{ANDROID_NS}width") == "108dp", f"{vec_rel}: width must be 108dp"
    assert root.attrib.get(f"{ANDROID_NS}height") == "108dp", f"{vec_rel}: height must be 108dp"
    assert root.attrib.get(f"{ANDROID_NS}viewportWidth") == "108", f"{vec_rel}: viewportWidth must be 108"
    assert root.attrib.get(f"{ANDROID_NS}viewportHeight") == "108", f"{vec_rel}: viewportHeight must be 108"

mono_root = ET.parse(res_dir / "drawable/ic_launcher_monochrome.xml").getroot()
mono_colors = set()
for p in mono_root.findall("path"):
    for attr in ("fillColor", "strokeColor"):
        val = p.attrib.get(f"{ANDROID_NS}{attr}")
        if val:
            mono_colors.add(val)
assert len(mono_colors) == 1, f"ic_launcher_monochrome.xml must be single-color, found {mono_colors}"

for mip_rel in ["mipmap-anydpi-v26/ic_launcher.xml", "mipmap-anydpi-v26/ic_launcher_round.xml"]:
    root = ET.parse(res_dir / mip_rel).getroot()
    assert root.tag == "adaptive-icon", f"{mip_rel}: root tag must be <adaptive-icon>"
    bg = root.find("background")
    fg = root.find("foreground")
    mono = root.find("monochrome")
    assert bg is not None and bg.attrib.get(f"{ANDROID_NS}drawable") == "@drawable/ic_launcher_background", (
        f"{mip_rel}: missing @drawable/ic_launcher_background"
    )
    assert fg is not None and fg.attrib.get(f"{ANDROID_NS}drawable") == "@drawable/ic_launcher_foreground", (
        f"{mip_rel}: missing @drawable/ic_launcher_foreground"
    )
    assert mono is not None and mono.attrib.get(f"{ANDROID_NS}drawable") == "@drawable/ic_launcher_monochrome", (
        f"{mip_rel}: missing @drawable/ic_launcher_monochrome"
    )
print("  OK Adaptive launcher icon XMLs")

# 2. Manifest application icons + ZniffTileService registration
manifest_root = ET.parse("android/app/src/main/AndroidManifest.xml").getroot()
app_el = manifest_root.find("application")
assert app_el is not None, "AndroidManifest.xml missing <application>"
assert app_el.attrib.get(f"{ANDROID_NS}icon") == "@mipmap/ic_launcher", (
    "AndroidManifest.xml <application> missing android:icon=\"@mipmap/ic_launcher\""
)
assert app_el.attrib.get(f"{ANDROID_NS}roundIcon") == "@mipmap/ic_launcher_round", (
    "AndroidManifest.xml <application> missing android:roundIcon=\"@mipmap/ic_launcher_round\""
)

tile_services = [
    s for s in app_el.findall("service")
    if s.attrib.get(f"{ANDROID_NS}name") == ".ZniffTileService"
]
assert len(tile_services) == 1, "AndroidManifest.xml must declare .ZniffTileService exactly once"
tile_svc = tile_services[0]
assert tile_svc.attrib.get(f"{ANDROID_NS}exported") == "true", ".ZniffTileService must be exported=true"
assert tile_svc.attrib.get(f"{ANDROID_NS}icon") == "@drawable/ic_zniff_vpn", ".ZniffTileService icon mismatch"
assert tile_svc.attrib.get(f"{ANDROID_NS}label") == "@string/qs_tile_label", ".ZniffTileService label mismatch"
assert tile_svc.attrib.get(f"{ANDROID_NS}permission") == "android.permission.BIND_QUICK_SETTINGS_TILE", (
    ".ZniffTileService missing BIND_QUICK_SETTINGS_TILE permission"
)
qs_actions = [
    act.attrib.get(f"{ANDROID_NS}name")
    for flt in tile_svc.findall("intent-filter")
    for act in flt.findall("action")
]
assert "android.service.quicksettings.action.QS_TILE" in qs_actions, (
    ".ZniffTileService missing android.service.quicksettings.action.QS_TILE intent-filter"
)
print("  OK AndroidManifest.xml launcher icon & .ZniffTileService")

# 3. ZniffTileService.kt implementation checks
tile_kt = pathlib.Path("android/app/src/main/java/dev/zniff/app/ZniffTileService.kt").read_text(encoding="utf-8")
for marker in [
    "package dev.zniff.app",
    "class ZniffTileService : TileService(), ZniffVpnService.VpnEventListener",
    "override fun onStartListening()",
    "override fun onStopListening()",
    "override fun onClick()",
    "override fun onVpnStateChanged(",
    "override fun onRingUpdated(",
    "override fun onBridgeDisconnected(",
    "ZniffVpnService.addListener(this)",
    "ZniffVpnService.removeListener(this)",
    "ZniffVpnService.currentSnapshot()",
    "ZniffVpnService.ACTION_STOP",
    "Tile.STATE_ACTIVE",
    "Tile.STATE_INACTIVE",
    "Build.VERSION_CODES.Q",
    "tile.subtitle",
    "tile.updateTile()",
    "Build.VERSION_CODES.UPSIDE_DOWN_CAKE",
    "PendingIntent.getActivity(",
    "PendingIntent.FLAG_IMMUTABLE",
    "PendingIntent.FLAG_UPDATE_CURRENT",
    "Intent.FLAG_ACTIVITY_NEW_TASK",
    "Intent.FLAG_ACTIVITY_SINGLE_TOP",
    "Intent.FLAG_ACTIVITY_CLEAR_TOP",
    "startActivityAndCollapse(",
]:
    assert marker in tile_kt, f"ZniffTileService.kt missing required marker: {marker}"
print("  OK ZniffTileService.kt contracts")

# 4. Localization parity: values/strings.xml == values-zh/strings.xml
def load_string_keys(path: pathlib.Path) -> set[str]:
    root = ET.parse(path).getroot()
    keys = [el.attrib["name"] for el in root.findall("string")]
    assert len(keys) == len(set(keys)), f"Duplicate string keys in {path}"
    for el in root.findall("string"):
        assert (el.text or "").strip(), f"Empty string value for {el.attrib['name']} in {path}"
    return set(keys)

en_keys = load_string_keys(res_dir / "values/strings.xml")
zh_keys = load_string_keys(res_dir / "values-zh/strings.xml")
assert en_keys == zh_keys, f"strings.xml key mismatch: en-zh={en_keys - zh_keys}, zh-en={zh_keys - en_keys}"
for req_key in ["qs_tile_label", "qs_tile_subtitle_on", "qs_tile_subtitle_bridge", "qs_tile_subtitle_off"]:
    assert req_key in en_keys, f"Missing required string key: {req_key}"
print(f"  OK strings.xml localization parity ({len(en_keys)} keys)")

# 5. CI Google Play .aab build & verification in .github/workflows/publish.yml
publish_yml = pathlib.Path(".github/workflows/publish.yml").read_text(encoding="utf-8")
for marker in [
    "--flavor play",
    "--format aab",
    "android/app/build/outputs/bundle/playRelease/app-play-release.aab",
    "base/lib/",
    "libnsh.so",
    "libzniff_tun.so",
    "META-INF/",
    "jarsigner -verify",
    "${APP_NAME}-android-play.aab",
]:
    assert marker in publish_yml, f".github/workflows/publish.yml missing Play AAB marker: {marker}"
print("  OK .github/workflows/publish.yml Play AAB build & verification")
PY

echo "ALL ANDROID SHELL CHECKS PASSED"
