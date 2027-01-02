//! Interactive Mac Catalyst / mobile preview harness and deterministic demo seeding.
//!
//! Used by `PreviewMobileApp` (`nsh.json` root) so iOS / iPadOS layouts, UIKit navigation,
//! bottom sheets, and detail views can be inspected and screenshot-tested on macOS via
//! `nsh run --target catalyst` and `nsh test --target catalyst` without touching user data.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use nsh_core::JsonValue;
use nsh_core::prelude::*;
use zniff_core::ca::Ca;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{ConnInfo, Direction, FlowDraft, Protocol, RuleHit};

use crate::host_bridge::{
    DiscoveredDesktop, HostBridge, HostCallFuture, HostCommand, HostEvent, MobileCaptureMode,
};
use crate::session_store::MobileSessionStore;
use crate::state::MobileAppState;
use crate::{MobileLaunchConfig, mount_mobile_app_with};

const DEMO_PAIR_URI: &str = "zniff://pair?v=1&hosts=192.168.1.42&port=8877&id=mac-preview&name=zniff-mac.local&token=preview";

const DEMO_LLM_SSE: &str = concat!(
    "event: response.created\n",
    "data: {\"type\":\"response.created\",\"response\":{\"model\":\"o4-mini\"}}\n\n",
    "event: response.reasoning_summary_text.delta\n",
    "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Inspect mobile TLS tunnel and ring log frames. \"}\n\n",
    "event: response.output_text.delta\n",
    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Captured 6 sample HTTP(S) flows over mobile preview mode.\"}\n\n",
    "event: response.output_item.added\n",
    "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"inspect_flow\"}}\n\n",
    "event: response.function_call_arguments.delta\n",
    "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"host\\\":\\\"api.vicanso.dev\\\"}\"}\n\n",
    "event: response.completed\n",
    "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":42,\"output_tokens\":24,\"total_tokens\":66}}}\n\n",
);

#[derive(Debug, Default)]
struct PreviewBridgeState {
    active: bool,
    mode: MobileCaptureMode,
    rev: u64,
}

/// Self-contained in-memory [`HostBridge`] for macOS Catalyst / headless previews.
#[derive(Default)]
pub struct PreviewHostBridge {
    state: Mutex<PreviewBridgeState>,
    events: Mutex<VecDeque<HostEvent>>,
}

impl PreviewHostBridge {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn drain_events(&self) -> Vec<HostEvent> {
        let mut guard = self.events.lock().expect("preview events lock");
        guard.drain(..).collect()
    }

    fn push_event(&self, event: HostEvent) {
        self.events
            .lock()
            .expect("preview events lock")
            .push_back(event);
    }

    fn handle_command(&self, cmd: HostCommand) -> Result<JsonValue, String> {
        match cmd {
            HostCommand::VpnStart(p) => {
                let mode = {
                    let mut st = self.state.lock().expect("preview state lock");
                    st.active = true;
                    st.mode = p.mode;
                    st.mode
                };
                self.push_event(HostEvent::VpnStateChanged {
                    active: true,
                    mode,
                    bytes_in: 4_820,
                    bytes_out: 1_940,
                    uptime_secs: 1,
                    memory_pressure: false,
                    error: None,
                });
            }
            HostCommand::VpnStop => {
                let mode = {
                    let mut st = self.state.lock().expect("preview state lock");
                    st.active = false;
                    st.mode
                };
                self.push_event(HostEvent::VpnStateChanged {
                    active: false,
                    mode,
                    bytes_in: 0,
                    bytes_out: 0,
                    uptime_secs: 0,
                    memory_pressure: false,
                    error: None,
                });
            }
            HostCommand::VpnStatus => {
                let (active, mode) = {
                    let st = self.state.lock().expect("preview state lock");
                    (st.active, st.mode)
                };
                self.push_event(HostEvent::VpnStateChanged {
                    active,
                    mode,
                    bytes_in: 0,
                    bytes_out: 0,
                    uptime_secs: 0,
                    memory_pressure: false,
                    error: None,
                });
            }
            HostCommand::VpnSetMode(p) => {
                let (active, mode) = {
                    let mut st = self.state.lock().expect("preview state lock");
                    st.mode = p.mode;
                    (st.active, st.mode)
                };
                self.push_event(HostEvent::VpnStateChanged {
                    active,
                    mode,
                    bytes_in: 0,
                    bytes_out: 0,
                    uptime_secs: 0,
                    memory_pressure: false,
                    error: None,
                });
            }
            HostCommand::VpnClearRing(p) => {
                if let Ok(sink) = RingLogSink::open(RingLogConfig::new(&p.ring_dir)) {
                    let _ = sink.clear();
                }
                let rev = {
                    let mut st = self.state.lock().expect("preview state lock");
                    st.rev = st.rev.saturating_add(1);
                    st.rev
                };
                self.push_event(HostEvent::RingUpdated { epoch: 1, rev });
            }
            HostCommand::CaInstall(_) => {
                self.push_event(HostEvent::CaTrustChanged {
                    trusted: true,
                    detail: "Preview CA trusted".to_string(),
                });
            }
            HostCommand::SyncScanQr => {
                self.push_event(HostEvent::QrScanned {
                    uri: DEMO_PAIR_URI.to_string(),
                });
            }
            HostCommand::SyncMdnsDiscover(_) => {
                self.push_event(HostEvent::MdnsDiscovered {
                    peers: vec![DiscoveredDesktop {
                        id: "mac-preview".to_string(),
                        name: "zniff-mac.local".to_string(),
                        host: "192.168.1.42".to_string(),
                        port: 8877,
                        pair_uri: Some(DEMO_PAIR_URI.to_string()),
                    }],
                });
            }
            HostCommand::VpnListApps | HostCommand::VpnSetAllowedApps(_) => {
                return Ok(serde_json::json!({
                    "supported": false,
                    "full_list": false,
                    "apps": [],
                    "selected_packages": [],
                    "needs_restart": false,
                }));
            }
            HostCommand::CaProbePlatform(_) => {
                return Ok(serde_json::json!({ "handled": false }));
            }
            HostCommand::BillingStatus
            | HostCommand::BillingPurchase(_)
            | HostCommand::BillingRestore => {
                return Ok(serde_json::json!({
                    "channel": crate::default_distribution_channel(),
                    "billing_supported": false,
                    "active": false,
                    "product_id": "",
                    "formatted_price_yearly": "",
                    "formatted_price_lifetime": "",
                }));
            }
            HostCommand::VpnReloadRules(_)
            | HostCommand::CaImportP12(_)
            | HostCommand::CaExportP12(_)
            | HostCommand::ShareExportHar(_) => {}
        }
        Ok(serde_json::json!({ "ok": true }))
    }
}

impl HostBridge for PreviewHostBridge {
    fn post(&self, cmd: HostCommand) {
        let _ = self.handle_command(cmd);
    }

    fn call(&self, cmd: HostCommand) -> HostCallFuture {
        let reply = self.handle_command(cmd);
        Box::pin(async move { reply })
    }
}

/// Resolves an isolated preview data directory without touching the desktop user profile.
pub fn preview_data_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("ZNIFF_MOBILE_DATA_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    std::env::temp_dir().join("zniff-mobile-preview")
}

struct DemoFlowSpec<'a> {
    method: &'a str,
    host: &'a str,
    path: &'a str,
    status: u16,
    req_ct: &'a str,
    res_ct: &'a str,
    req_body: &'a [u8],
    res_body: &'a [u8],
    elapsed_ms: u64,
    rule_hit: Option<(&'a str, &'a str)>,
}

fn append_demo_flow(sink: &RingLogSink, spec: &DemoFlowSpec<'_>, age_secs: u64) {
    let now = SystemTime::now();
    let started = now
        .checked_sub(Duration::from_secs(age_secs))
        .unwrap_or(now);
    let ttfb_ms = (spec.elapsed_ms / 2).max(12);
    let response_at = started + Duration::from_millis(ttfb_ms);
    let finished_at = started + Duration::from_millis(spec.elapsed_ms.max(ttfb_ms + 4));

    let Ok(id) = sink.append_flow_created(
        None,
        &RingFlowCreated::from_draft(
            FlowDraft {
                protocol: Protocol::Http2,
                method: spec.method.to_string(),
                host: spec.host.to_string(),
                path: spec.path.to_string(),
                url: format!("https://{}{}", spec.host, spec.path),
                request_headers: vec![
                    ("content-type".into(), spec.req_ct.into()),
                    ("x-request-id".into(), format!("req_preview_{age_secs}")),
                ],
            },
            Some("127.0.0.1 (iOS)"),
            started,
        ),
    ) else {
        return;
    };

    if !spec.req_body.is_empty() {
        let _ = sink.append_body_chunk(
            id,
            Direction::Request,
            spec.req_body.len() as u64,
            spec.req_body,
            65536,
            true,
        );
    }

    let rule_hits_set = spec.rule_hit.map(|(verb, summary)| {
        (
            summary.to_string(),
            vec![RuleHit {
                group_name: Some("Preview".to_string()),
                line_no: 1,
                verb: verb.to_string(),
            }],
        )
    });

    let _ = sink.append_flow_updated(
        id,
        &RingFlowUpdate {
            conn_info: Some(ConnInfo {
                dns_ms: Some(8),
                tcp_ms: Some(15),
                tls_ms: Some(21),
                reused: false,
                server_addr: "198.51.100.20:443".to_string(),
                tls_version: "TLSv1.3".to_string(),
                client_cert: String::new(),
                dialed_before_start: false,
            }),
            response: Some(RingResponseHead {
                status: spec.status,
                response_at,
                headers: vec![
                    ("content-type".into(), spec.res_ct.into()),
                    ("x-edge-pop".into(), "hkg-01".into()),
                ],
                protocol: Some(Protocol::Http2),
            }),
            rule_hits_set,
            finished_at: Some(finished_at),
            ..Default::default()
        },
    );

    if !spec.res_body.is_empty() {
        let _ = sink.append_body_chunk(
            id,
            Direction::Response,
            spec.res_body.len() as u64,
            spec.res_body,
            65536,
            true,
        );
    }
}

/// Initializes CA certificates and optional demo HTTP(S) ring flows in `base_dir`.
pub fn seed_preview_workspace(base_dir: &Path, seed_sample: bool) -> (PathBuf, PathBuf) {
    let ring_dir = base_dir.join("ring");
    let ca_dir = base_dir.to_path_buf();
    let _ = std::fs::create_dir_all(&ring_dir);
    let _ = Ca::open_in_dir(&ca_dir);

    if seed_sample
        && MobileSessionStore::open(&ring_dir)
            .matching_rows("")
            .is_empty()
        && let Ok(sink) = RingLogSink::open(RingLogConfig::new(&ring_dir))
    {
        let demos = [
            DemoFlowSpec {
                method: "GET",
                host: "api.vicanso.dev",
                path: "/v1/profile?include=roles",
                status: 200,
                req_ct: "application/json",
                res_ct: "application/json",
                req_body: b"{\"include\":[\"roles\",\"prefs\"]}",
                res_body: br#"{"id":"usr_42","name":"Demo Developer","plan":"pro","roles":["developer","reviewer"]}"#,
                elapsed_ms: 114,
                rule_hit: Some(("header", "header: X-Env preview")),
            },
            DemoFlowSpec {
                method: "POST",
                host: "api.vicanso.dev",
                path: "/graphql",
                status: 200,
                req_ct: "application/json",
                res_ct: "application/json",
                req_body: br#"{"operationName":"GetWorkspace","query":"query GetWorkspace { me { id plan } }"}"#,
                res_body: br#"{"data":{"me":{"id":"usr_42","plan":"pro"}}}"#,
                elapsed_ms: 97,
                rule_hit: None,
            },
            DemoFlowSpec {
                method: "POST",
                host: "llm.vicanso.dev",
                path: "/v1/responses",
                status: 200,
                req_ct: "application/json",
                res_ct: "text/event-stream",
                req_body: br#"{"model":"o4-mini","stream":true,"input":"Summarize ring capture"}"#,
                res_body: DEMO_LLM_SSE.as_bytes(),
                elapsed_ms: 420,
                rule_hit: None,
            },
            DemoFlowSpec {
                method: "GET",
                host: "shop.vicanso.dev",
                path: "/",
                status: 200,
                req_ct: "text/plain",
                res_ct: "text/html; charset=utf-8",
                req_body: b"",
                res_body: b"<!doctype html><html><body><h1>zniff demo</h1></body></html>",
                elapsed_ms: 88,
                rule_hit: None,
            },
            DemoFlowSpec {
                method: "POST",
                host: "auth.vicanso.dev",
                path: "/oauth/token",
                status: 401,
                req_ct: "application/x-www-form-urlencoded",
                res_ct: "application/json",
                req_body: b"grant_type=refresh_token&scope=read",
                res_body: br#"{"error":"invalid_grant","error_description":"Session token expired"}"#,
                elapsed_ms: 96,
                rule_hit: None,
            },
            DemoFlowSpec {
                method: "POST",
                host: "checkout.vicanso.dev",
                path: "/v1/orders",
                status: 502,
                req_ct: "application/json",
                res_ct: "application/json",
                req_body: br#"{"sku":"pro-annual","qty":1}"#,
                res_body: br#"{"error":"upstream_timeout","code":"BAD_GATEWAY"}"#,
                elapsed_ms: 1420,
                rule_hit: Some(("delay", "delay: 1200ms")),
            },
        ];
        for (idx, spec) in demos.iter().enumerate() {
            append_demo_flow(&sink, spec, (demos.len() - idx) as u64 * 2);
        }
    }

    (ring_dir, ca_dir)
}

/// Mounts the mobile UI wired to [`PreviewHostBridge`] and isolated preview demo state.
pub fn mount_preview_mobile_app() -> impl IntoElement {
    let base_dir = preview_data_dir();
    let seed_sample = std::env::var("ZNIFF_MOBILE_SEED_SAMPLE")
        .map(|v| v.trim() != "0")
        .unwrap_or(true);
    let (ring_dir, ca_dir) = seed_preview_workspace(&base_dir, seed_sample);
    let bridge = PreviewHostBridge::new();

    let lang = std::env::var("ZNIFF_MOBILE_LANG").ok().and_then(|v| {
        match v.trim().to_ascii_lowercase().as_str() {
            "en" => Some(Lang::En),
            "zh" => Some(Lang::Zh),
            _ => None,
        }
    });
    let theme_mode = match std::env::var("ZNIFF_MOBILE_THEME")
        .ok()
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dark") => ThemeMode::Dark,
        Some("light") => ThemeMode::Light,
        _ => ThemeMode::System,
    };

    let ui = mount_mobile_app_with(MobileLaunchConfig {
        ring_dir,
        ca_dir,
        lang,
        theme_mode,
        host: bridge.clone(),
        app_filter_supported: None,
        distribution_channel: None,
        license_pubkey: None,
        commercial_enabled: zniff_core::license::is_commercial_build(),
    });

    if let Some(state) = use_context::<MobileAppState>() {
        let poll = set_interval(Duration::from_millis(80), move || {
            let drained = bridge.drain_events();
            if drained.is_empty() {
                return;
            }
            untracked(|| {
                for ev in drained {
                    state.apply_host_event(ev);
                }
            });
        });
        cleanup(move || poll.cancel());
    }

    ui
}
