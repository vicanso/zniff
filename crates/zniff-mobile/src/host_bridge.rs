//! Single-source-of-truth host bridge contract between `zniff-mobile` (Rust/NSH)
//! and native platform wrappers (`android/` `VpnService` + `KeyChain`,
//! `ios/` `NEPacketTunnelProvider` + `ASWebAuthenticationSession`/Settings/Camera/Bonjour).
//!
//! Commands serialize cleanly as `{ "cmd": "...", "payload": ... }` JSON envelopes and
//! dispatch through `nsh_core::prelude::host_post` / `host_call` when running under NSH,
//! or through an injectable [`HostBridge`] implementation in headless tests.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use nsh_core::JsonValue;
use serde::{Deserialize, Serialize};

/// Mobile packet capture / forwarding pipeline mode.
///
/// Mirrors `zniff_tun::config::CaptureMode` wire values (`local_mitm` / `desktop_bridge`)
/// without pulling `smoltcp` into the UI crate dependency tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MobileCaptureMode {
    #[default]
    LocalMitm,
    DesktopBridge,
}

impl MobileCaptureMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalMitm => "local_mitm",
            Self::DesktopBridge => "desktop_bridge",
        }
    }
}

/// Optional DNS resolution mode propagated to the TUN runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MobileDnsMode {
    #[default]
    FakeDns,
    RelayAndSnoop,
}

/// Paired desktop bridge connection parameters sent with `vpn.set_mode` / `vpn.start`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DesktopBridgeTarget {
    pub endpoint_url: String,
    pub device_token: String,
    #[serde(default)]
    pub desktop_id: String,
    #[serde(default)]
    pub desktop_name: String,
    #[serde(default)]
    pub proxy_port: u16,
}

/// Named rule group exported to the native TUN/proxy runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeRuleGroup {
    pub name: String,
    pub enabled: bool,
    pub rules: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnStartPayload {
    pub mode: MobileCaptureMode,
    pub ring_dir: String,
    pub ca_dir: String,
    #[serde(default)]
    pub allow_hosts: String,
    #[serde(default)]
    pub rules_text: String,
    #[serde(default)]
    pub bypass_text: String,
    #[serde(default)]
    pub dns_mode: MobileDnsMode,
    #[serde(default = "default_true")]
    pub drop_quic_on_fakedns: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge: Option<DesktopBridgeTarget>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnSetModePayload {
    pub mode: MobileCaptureMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge: Option<DesktopBridgeTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnReloadRulesPayload {
    pub rules_text: String,
    #[serde(default)]
    pub groups: Vec<BridgeRuleGroup>,
    #[serde(default)]
    pub bypass_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnClearRingPayload {
    pub ring_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnAllowedAppsPayload {
    pub packages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturableAppEntry {
    pub package_name: String,
    pub display_name: String,
    pub is_system: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaInstallPayload {
    pub ca_name: String,
    pub pem: String,
    pub cert_der_base64: String,
    pub sha256_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobileconfig_xml: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaProbePlatformPayload {
    #[serde(default)]
    pub sha256_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaImportP12Payload {
    #[serde(default)]
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p12_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaExportP12Payload {
    pub filename: String,
    pub p12_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MdnsDiscoverPayload {
    #[serde(default = "default_discover_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_discover_timeout_ms() -> u64 {
    2500
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareExportHarPayload {
    pub filename: String,
    pub har_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillingPurchasePayload {
    pub product_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BillingSnapshotPayload {
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub billing_supported: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub product_id: String,
    #[serde(default)]
    pub formatted_price_yearly: String,
    #[serde(default)]
    pub formatted_price_lifetime: String,
}

/// Strongly-typed commands sent from `zniff-mobile` to the iOS / Android host shell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "payload")]
pub enum HostCommand {
    #[serde(rename = "vpn.start")]
    VpnStart(VpnStartPayload),
    #[serde(rename = "vpn.stop")]
    VpnStop,
    #[serde(rename = "vpn.status")]
    VpnStatus,
    #[serde(rename = "vpn.set_mode")]
    VpnSetMode(VpnSetModePayload),
    #[serde(rename = "vpn.reload_rules")]
    VpnReloadRules(VpnReloadRulesPayload),
    #[serde(rename = "vpn.clear_ring")]
    VpnClearRing(VpnClearRingPayload),
    #[serde(rename = "vpn.list_apps")]
    VpnListApps,
    #[serde(rename = "vpn.set_allowed_apps")]
    VpnSetAllowedApps(VpnAllowedAppsPayload),
    #[serde(rename = "ca.install")]
    CaInstall(CaInstallPayload),
    #[serde(rename = "ca.probe_platform")]
    CaProbePlatform(CaProbePlatformPayload),
    #[serde(rename = "ca.import_p12")]
    CaImportP12(CaImportP12Payload),
    #[serde(rename = "ca.export_p12")]
    CaExportP12(CaExportP12Payload),
    #[serde(rename = "sync.scan_qr")]
    SyncScanQr,
    #[serde(rename = "sync.mdns_discover")]
    SyncMdnsDiscover(MdnsDiscoverPayload),
    #[serde(rename = "share.export_har")]
    ShareExportHar(ShareExportHarPayload),
    #[serde(rename = "billing.status")]
    BillingStatus,
    #[serde(rename = "billing.purchase")]
    BillingPurchase(BillingPurchasePayload),
    #[serde(rename = "billing.restore")]
    BillingRestore,
}

impl HostCommand {
    /// Returns the wire method name understood by Swift / Kotlin host handlers.
    pub fn method(&self) -> &'static str {
        match self {
            Self::VpnStart(_) => "vpn.start",
            Self::VpnStop => "vpn.stop",
            Self::VpnStatus => "vpn.status",
            Self::VpnSetMode(_) => "vpn.set_mode",
            Self::VpnReloadRules(_) => "vpn.reload_rules",
            Self::VpnClearRing(_) => "vpn.clear_ring",
            Self::VpnListApps => "vpn.list_apps",
            Self::VpnSetAllowedApps(_) => "vpn.set_allowed_apps",
            Self::CaInstall(_) => "ca.install",
            Self::CaProbePlatform(_) => "ca.probe_platform",
            Self::CaImportP12(_) => "ca.import_p12",
            Self::CaExportP12(_) => "ca.export_p12",
            Self::SyncScanQr => "sync.scan_qr",
            Self::SyncMdnsDiscover(_) => "sync.mdns_discover",
            Self::ShareExportHar(_) => "share.export_har",
            Self::BillingStatus => "billing.status",
            Self::BillingPurchase(_) => "billing.purchase",
            Self::BillingRestore => "billing.restore",
        }
    }

    /// Serializes just the command's payload argument for `host_call` / `host_post`.
    pub fn payload_json(&self) -> JsonValue {
        let envelope = serde_json::to_value(self).unwrap_or(JsonValue::Null);
        envelope
            .get("payload")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}))
    }
}

/// Discovered desktop peer announced via `_zniff._tcp.local.` mDNS/Bonjour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredDesktop {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub pair_uri: Option<String>,
}

/// Events emitted asynchronously by the iOS / Android host shell into `zniff-mobile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload")]
pub enum HostEvent {
    #[serde(rename = "vpn.state_changed")]
    VpnStateChanged {
        active: bool,
        mode: MobileCaptureMode,
        #[serde(default)]
        bytes_in: u64,
        #[serde(default)]
        bytes_out: u64,
        #[serde(default)]
        uptime_secs: u64,
        #[serde(default)]
        memory_pressure: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    #[serde(rename = "ring.updated")]
    RingUpdated { epoch: u64, rev: u64 },
    #[serde(rename = "ca.trust_changed")]
    CaTrustChanged { trusted: bool, detail: String },
    #[serde(rename = "sync.qr_scanned")]
    QrScanned { uri: String },
    #[serde(rename = "sync.mdns_discovered")]
    MdnsDiscovered { peers: Vec<DiscoveredDesktop> },
    #[serde(rename = "sync.bridge_disconnected")]
    BridgeDisconnected { reason: String },
    #[serde(rename = "share.har_imported")]
    HarImported { filename: String, har_json: String },
    #[serde(rename = "billing.updated")]
    BillingUpdated {
        channel: String,
        #[serde(default)]
        billing_supported: bool,
        #[serde(default)]
        active: bool,
        #[serde(default)]
        product_id: String,
        #[serde(default)]
        formatted_price_yearly: String,
        #[serde(default)]
        formatted_price_lifetime: String,
    },
}

impl HostEvent {
    /// Parses a named host event and raw JSON payload coming from `on_host_event`.
    pub fn from_channel(event_name: &str, payload: &JsonValue) -> Option<Self> {
        let envelope = serde_json::json!({
            "event": event_name,
            "payload": payload,
        });
        serde_json::from_value(envelope).ok()
    }

    pub const fn channel_names() -> &'static [&'static str] {
        &[
            "vpn.state_changed",
            "ring.updated",
            "ca.trust_changed",
            "sync.qr_scanned",
            "sync.mdns_discovered",
            "sync.bridge_disconnected",
            "share.har_imported",
            "billing.updated",
        ]
    }
}

pub type HostCallFuture = Pin<Box<dyn Future<Output = Result<JsonValue, String>> + 'static>>;
pub type HostEventListener = Arc<dyn Fn(&HostEvent) + Send + Sync>;

/// Abstract dispatcher bridging `zniff-mobile` commands/events to native host layers.
pub trait HostBridge: Send + Sync {
    /// Fire-and-forget command post (safe synchronously from UI press handlers).
    fn post(&self, cmd: HostCommand);

    /// Request/response command call returning the host's JSON answer.
    fn call(&self, cmd: HostCommand) -> HostCallFuture;
}

/// Production NSH host bridge wiring commands onto `nsh_core::prelude::{host_post, host_call}`.
#[derive(Debug, Default)]
pub struct NshHostBridge;

impl NshHostBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    /// Subscribes an NSH component owner to all [`HostEvent`] channels via `on_host_event`.
    pub fn subscribe_events(on_event: impl Fn(HostEvent) + Clone + 'static) {
        for &name in HostEvent::channel_names() {
            let cb = on_event.clone();
            nsh_core::prelude::on_host_event(name, move |payload: &JsonValue| {
                if let Some(ev) = HostEvent::from_channel(name, payload) {
                    cb(ev);
                }
            });
        }
    }
}

impl HostBridge for NshHostBridge {
    fn post(&self, cmd: HostCommand) {
        let method = cmd.method();
        let payload = cmd.payload_json();
        nsh_core::prelude::host_post(method, payload);
    }

    fn call(&self, cmd: HostCommand) -> HostCallFuture {
        let method = cmd.method().to_string();
        let payload = cmd.payload_json();
        Box::pin(async move {
            nsh_core::prelude::host_call(method, payload)
                .await
                .map_err(|err| format!("{err:?}"))
        })
    }
}

/// Deterministic in-memory bridge used in headless UI and contract tests.
#[derive(Default)]
pub struct MockHostBridge {
    recorded: Mutex<Vec<HostCommand>>,
    queued_replies: Mutex<VecDeque<Result<JsonValue, String>>>,
    listeners: Mutex<Vec<HostEventListener>>,
}

impl MockHostBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn push_reply(&self, reply: Result<JsonValue, String>) {
        self.queued_replies
            .lock()
            .expect("mock replies lock")
            .push_back(reply);
    }

    pub fn take_commands(&self) -> Vec<HostCommand> {
        let mut guard = self.recorded.lock().expect("mock recorded lock");
        std::mem::take(&mut *guard)
    }

    pub fn commands(&self) -> Vec<HostCommand> {
        self.recorded.lock().expect("mock recorded lock").clone()
    }

    pub fn on_event(&self, listener: HostEventListener) {
        self.listeners
            .lock()
            .expect("mock listeners lock")
            .push(listener);
    }

    pub fn emit(&self, event: HostEvent) {
        let listeners = self.listeners.lock().expect("mock listeners lock").clone();
        for listener in listeners {
            listener(&event);
        }
    }
}

impl HostBridge for MockHostBridge {
    fn post(&self, cmd: HostCommand) {
        self.recorded.lock().expect("mock recorded lock").push(cmd);
    }

    fn call(&self, cmd: HostCommand) -> HostCallFuture {
        self.recorded.lock().expect("mock recorded lock").push(cmd);
        let reply = self
            .queued_replies
            .lock()
            .expect("mock replies lock")
            .pop_front()
            .unwrap_or_else(|| Ok(serde_json::json!({ "ok": true })));
        Box::pin(async move { reply })
    }
}

/// Standard `_zniff._tcp.local.` Bonjour / mDNS service type name.
pub const MDNS_SERVICE_TYPE: &str = "_zniff._tcp.local.";

/// Parses base64 text without adding another crate dependency (used by P12 import payloads).
pub fn encode_base64(bytes: &[u8]) -> String {
    zniff_core::session::base64_encode(bytes)
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    zniff_core::session::base64_decode(text)
}
