//! Mobile-to-Desktop pairing, discovery, incremental flow push, and rule sync client.
//!
//! Aligns with the Step 3A desktop sync endpoints (`zniff://pair?...`, `POST /api/pair/exchange`,
//! `POST /sync/flows`, `GET /sync/rules`, `PUT /sync/rules`) while strictly preserving auth
//! credential isolation (`pair_token` -> revocable `device_token`).

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zniff_core::i18n::{Lang, t};
pub use zniff_core::rules_portable::SkippedRuleWarning;
use zniff_core::session::Flow;

use crate::host_bridge::{BridgeRuleGroup, DesktopBridgeTarget, MobileCaptureMode};
use crate::replay::execute_http_direct;

/// Parsed fields from a `zniff://pair?...` desktop QR / deep-link URI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub version: u8,
    pub hosts: Vec<String>,
    pub control_port: u16,
    pub proxy_port: u16,
    pub desktop_id: String,
    pub desktop_name: String,
    pub pair_token: String,
    pub ca_fingerprint: String,
    #[serde(default)]
    pub expires_at: Option<u64>,
}

impl PairingUri {
    /// Parses `zniff://pair?...` supporting comma-separated candidate LAN IPs (`ips=` or `hosts=`),
    /// `ctrl=` control port + `port=` proxy port (Step 3A Desktop format), and fallback legacy `port=`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        Self::parse_in(raw, Lang::En)
    }

    /// Parses `zniff://pair?...` with validation error messages localized to `lang`.
    pub fn parse_in(raw: &str, lang: Lang) -> Result<Self, String> {
        let trimmed = raw.trim();
        let query = trimmed.strip_prefix("zniff://pair?").ok_or_else(|| {
            t(
                lang,
                "配对链接必须以 zniff://pair? 开头",
                "URI must begin with zniff://pair?",
            )
            .to_string()
        })?;

        let mut version: u8 = 1;
        let mut hosts: Vec<String> = Vec::new();
        let mut port_param: Option<u16> = None;
        let mut explicit_ctrl: Option<u16> = None;
        let mut explicit_proxy: Option<u16> = None;
        let mut desktop_id = String::new();
        let mut desktop_name = String::new();
        let mut pair_token = String::new();
        let mut ca_fingerprint = String::new();
        let mut expires_at: Option<u64> = None;

        for pair in query.split('&').filter(|s| !s.is_empty()) {
            let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = percent_decode(raw_k);
            let v = percent_decode(raw_v);
            match k.as_str() {
                "v" => {
                    version = v.parse::<u8>().map_err(|_| {
                        t(lang, "配对链接版本号无效", "invalid pairing URI version").to_string()
                    })?;
                }
                "ips" | "hosts" | "host" | "addrs" | "ip" => {
                    for part in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if !hosts.iter().any(|existing| existing == part) {
                            hosts.push(part.to_string());
                        }
                    }
                }
                "ctrl" | "control_port" => {
                    explicit_ctrl = v.parse::<u16>().ok().filter(|&p| p > 0);
                }
                "port" => {
                    port_param = v.parse::<u16>().ok().filter(|&p| p > 0);
                }
                "proxy_port" | "bridge_port" => {
                    explicit_proxy = v.parse::<u16>().ok().filter(|&p| p > 0);
                }
                "id" | "desktop_id" => desktop_id = v,
                "name" | "desktop_name" => desktop_name = v,
                "token" | "pair_token" => pair_token = v,
                "fp" | "ca_fp" | "fingerprint" | "ca_fingerprint" => ca_fingerprint = v,
                "exp" | "expires_at" => expires_at = v.parse::<u64>().ok().filter(|&e| e > 0),
                _ => {}
            }
        }

        if hosts.is_empty() {
            return Err(t(lang, "配对链接缺少主机 IP", "pairing URI missing host IP").to_string());
        }
        let proxy_port = explicit_proxy
            .or(port_param)
            .or(explicit_ctrl)
            .ok_or_else(|| {
                t(
                    lang,
                    "配对链接缺少有效端口",
                    "pairing URI missing valid port",
                )
                .to_string()
            })?;
        let control_port = explicit_ctrl
            .or(port_param)
            .or(explicit_proxy)
            .ok_or_else(|| {
                t(
                    lang,
                    "配对链接缺少有效控制端口",
                    "pairing URI missing valid control port",
                )
                .to_string()
            })?;
        if pair_token.is_empty() {
            return Err(t(
                lang,
                "配对链接缺少配对令牌",
                "pairing URI missing pair token",
            )
            .to_string());
        }
        Ok(Self {
            version,
            hosts,
            control_port,
            proxy_port,
            desktop_id: if desktop_id.is_empty() {
                "desktop".to_string()
            } else {
                desktop_id
            },
            desktop_name: if desktop_name.is_empty() {
                "zniff Desktop".to_string()
            } else {
                desktop_name
            },
            pair_token,
            ca_fingerprint,
            expires_at,
        })
    }

    pub fn candidate_base_urls(&self) -> Vec<String> {
        self.hosts
            .iter()
            .map(|host| format_http_origin(host, self.control_port))
            .collect()
    }
}

fn format_http_origin(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}")
    } else {
        format!("http://{host}:{port}")
    }
}

/// Request payload sent to `POST /api/pair/exchange`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeRequest {
    pub pair_token: String,
    pub device_name: String,
    pub platform: String,
}

/// Response returned by `POST /api/pair/exchange` (aligned with Step 3A `PairExchangeResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeResponse {
    #[serde(default)]
    pub ok: bool,
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub device_label: String,
    pub device_token: String,
    #[serde(default, alias = "instance_id")]
    pub desktop_id: String,
    #[serde(default)]
    pub desktop_name: String,
    #[serde(default)]
    pub proxy_port: Option<u16>,
    #[serde(default)]
    pub sync_port: Option<u16>,
    #[serde(default)]
    pub control_port: Option<u16>,
    #[serde(default)]
    pub ca_fingerprint: String,
}

/// Active paired desktop state held on mobile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDesktop {
    pub desktop_id: String,
    pub desktop_name: String,
    pub host: String,
    pub control_port: u16,
    pub base_url: String,
    pub proxy_port: u16,
    pub device_id: String,
    pub device_token: String,
    pub ca_fingerprint: String,
    pub mode: MobileCaptureMode,
}

impl PairedDesktop {
    /// Returns the desktop HTTP bridge origin pointing at `proxy_port` (separate from `control_port`
    /// when `--web` runs on e.g. `8080` while capture/bridge runs on `8877`).
    pub fn bridge_endpoint_url(&self) -> String {
        format_http_origin(&self.host, self.proxy_port)
    }

    pub fn to_bridge_target(&self) -> DesktopBridgeTarget {
        DesktopBridgeTarget {
            endpoint_url: self.bridge_endpoint_url(),
            device_token: self.device_token.clone(),
            desktop_id: self.desktop_id.clone(),
            desktop_name: self.desktop_name.clone(),
            proxy_port: self.proxy_port,
        }
    }
}

/// Incremental flow payload pushed to `POST /sync/flows`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncFlowPushItem {
    pub remote_id: u64,
    pub rev: u64,
    pub protocol: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub device_label: String,
    pub rule_hit: String,
    pub comment: String,
}

impl SyncFlowPushItem {
    pub fn from_flow(flow: &Flow, device_label: &str) -> Self {
        Self {
            remote_id: flow.id,
            rev: flow.rev,
            protocol: flow.protocol.label_in(Lang::En).to_string(),
            method: flow.method.clone(),
            host: flow.host.clone(),
            path: flow.path.clone(),
            url: flow.url.clone(),
            status: flow.status,
            error: flow.error.clone(),
            request_bytes: flow.request_bytes,
            response_bytes: flow.response_bytes,
            device_label: device_label.to_string(),
            rule_hit: flow.rule_hit.clone(),
            comment: flow.comment.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRulesDocument {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub rules_revision: u64,
    #[serde(default)]
    pub rules_enabled: bool,
    #[serde(default)]
    pub bypass_hosts: String,
    #[serde(default, alias = "rules_text")]
    pub rules: String,
    #[serde(default, alias = "groups")]
    pub rule_groups: Vec<BridgeRuleGroup>,
    #[serde(default)]
    pub skipped_rules: Vec<SkippedRuleWarning>,
}

/// Exchanges a one-time `pair_token` against candidate desktop URLs via `POST /api/pair/exchange`.
pub async fn exchange_pair_token(
    uri: &PairingUri,
    device_name: &str,
    platform: &str,
) -> Result<PairedDesktop, String> {
    let body = serde_json::to_vec(&PairExchangeRequest {
        pair_token: uri.pair_token.clone(),
        device_name: device_name.to_string(),
        platform: platform.to_string(),
    })
    .map_err(|e| e.to_string())?;
    let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    let mut last_err = "no candidate host reached".to_string();

    for host in &uri.hosts {
        let base_url = format_http_origin(host, uri.control_port);
        let url = format!("{base_url}/api/pair/exchange");
        match execute_http_direct("POST", &url, &headers, &body, Duration::from_secs(4)).await {
            Ok(resp) if (200..300).contains(&resp.status) => {
                let parsed: PairExchangeResponse =
                    serde_json::from_slice(&resp.body).map_err(|e| format!("bad JSON: {e}"))?;
                let control_port = parsed.control_port.unwrap_or(uri.control_port);
                let proxy_port = parsed.proxy_port.unwrap_or(uri.proxy_port);
                return Ok(PairedDesktop {
                    desktop_id: if parsed.desktop_id.is_empty() {
                        uri.desktop_id.clone()
                    } else {
                        parsed.desktop_id
                    },
                    desktop_name: if parsed.desktop_name.is_empty() {
                        uri.desktop_name.clone()
                    } else {
                        parsed.desktop_name
                    },
                    host: host.clone(),
                    control_port,
                    base_url: format_http_origin(host, control_port),
                    proxy_port,
                    device_id: parsed.device_id,
                    device_token: parsed.device_token,
                    ca_fingerprint: if parsed.ca_fingerprint.is_empty() {
                        uri.ca_fingerprint.clone()
                    } else {
                        parsed.ca_fingerprint
                    },
                    mode: MobileCaptureMode::LocalMitm,
                });
            }
            Ok(resp) => {
                last_err = format!("HTTP {}: {}", resp.status, resp.body_preview());
            }
            Err(err) => {
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// Tracks which flow revisions have been pushed so `POST /sync/flows` only sends diffs.
#[derive(Debug, Default)]
pub struct IncrementalFlowPusher {
    sent_revs: HashMap<u64, u64>,
}

impl IncrementalFlowPusher {
    pub fn pending_batch(
        &self,
        flows: &[Flow],
        device_label: &str,
    ) -> Vec<(u64, u64, SyncFlowPushItem)> {
        let mut batch = Vec::new();
        for flow in flows {
            if flow.is_marker() {
                continue;
            }
            if self.sent_revs.get(&flow.id).copied() == Some(flow.rev) {
                continue;
            }
            batch.push((
                flow.id,
                flow.rev,
                SyncFlowPushItem::from_flow(flow, device_label),
            ));
        }
        batch
    }

    pub fn mark_sent(&mut self, items: &[(u64, u64, SyncFlowPushItem)]) {
        for (id, rev, _) in items {
            self.sent_revs.insert(*id, *rev);
        }
    }

    pub fn reset(&mut self) {
        self.sent_revs.clear();
    }

    pub async fn push_pending(
        &mut self,
        paired: &PairedDesktop,
        flows: &[Flow],
        device_label: &str,
    ) -> Result<usize, String> {
        let pending = self.pending_batch(flows, device_label);
        if pending.is_empty() {
            return Ok(0);
        }
        let items: Vec<SyncFlowPushItem> =
            pending.iter().map(|(_, _, item)| item.clone()).collect();
        let count = send_flow_batch(paired, &items).await?;
        self.mark_sent(&pending);
        Ok(count)
    }
}

/// Pushes an explicit batch of incremental flow items to `POST /sync/flows`.
pub async fn send_flow_batch(
    paired: &PairedDesktop,
    batch: &[SyncFlowPushItem],
) -> Result<usize, String> {
    if batch.is_empty() {
        return Ok(0);
    }
    let body =
        serde_json::to_vec(&serde_json::json!({ "flows": batch })).map_err(|e| e.to_string())?;
    let headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        (
            "Authorization".to_string(),
            format!("Bearer {}", paired.device_token),
        ),
    ];
    let url = format!("{}/sync/flows", paired.base_url);
    let resp = execute_http_direct("POST", &url, &headers, &body, Duration::from_secs(5)).await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("push failed HTTP {}", resp.status));
    }
    Ok(batch.len())
}

/// Pulls desktop rules via `GET /sync/rules` and filters out desktop-only actions cleanly.
pub async fn pull_rules(paired: &PairedDesktop) -> Result<SyncRulesDocument, String> {
    let url = format!("{}/sync/rules", paired.base_url);
    let headers = vec![(
        "Authorization".to_string(),
        format!("Bearer {}", paired.device_token),
    )];
    let resp = execute_http_direct("GET", &url, &headers, &[], Duration::from_secs(5)).await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("pull rules HTTP {}", resp.status));
    }
    let mut doc: SyncRulesDocument =
        serde_json::from_slice(&resp.body).map_err(|e| format!("bad rules JSON: {e}"))?;
    let (filtered, mut skipped) = filter_mobile_compatible_rules(&doc.rules);
    doc.rules = filtered;
    doc.skipped_rules.append(&mut skipped);
    Ok(doc)
}

/// Pushes mobile rules cleanly via `PUT /sync/rules`.
pub async fn push_rules(
    paired: &PairedDesktop,
    rules_text: &str,
    groups: &[BridgeRuleGroup],
) -> Result<SyncRulesDocument, String> {
    let url = format!("{}/sync/rules", paired.base_url);
    let payload = serde_json::json!({
        "rules": rules_text,
        "rule_groups": groups,
    });
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        (
            "Authorization".to_string(),
            format!("Bearer {}", paired.device_token),
        ),
    ];
    let resp = execute_http_direct("PUT", &url, &headers, &body, Duration::from_secs(5)).await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("push rules HTTP {}", resp.status));
    }
    serde_json::from_slice(&resp.body).map_err(|e| format!("bad rules JSON: {e}"))
}

/// Formats low-level desktop sync error messages cleanly for the active UI language.
pub fn localize_sync_error(err: &str, lang: Lang) -> String {
    if lang == Lang::En {
        return err.to_string();
    }
    if err == "no candidate host reached" {
        return "未能连通任何桌面地址".to_string();
    }
    if let Some(status) = err.strip_prefix("push failed HTTP ") {
        return format!("推送流量失败（HTTP {status}）");
    }
    if let Some(status) = err.strip_prefix("pull rules HTTP ") {
        return format!("拉取规则失败（HTTP {status}）");
    }
    if let Some(status) = err.strip_prefix("push rules HTTP ") {
        return format!("推送规则失败（HTTP {status}）");
    }
    if let Some(rest) = err.strip_prefix("bad rules JSON: ") {
        return format!("规则 JSON 解析失败：{rest}");
    }
    if let Some(rest) = err.strip_prefix("bad JSON: ") {
        return format!("响应 JSON 解析失败：{rest}");
    }
    err.to_string()
}

/// Filters out desktop-only rules (`map-local` host paths, loopback `webhook`, breakpoints)
/// while keeping pure Rust matching/rewrite/header/status/block/throttle rules intact.
pub fn filter_mobile_compatible_rules(rules_text: &str) -> (String, Vec<SkippedRuleWarning>) {
    zniff_core::rules_portable::filter_portable_rules(rules_text, "workspace", None, false)
}

fn percent_decode(input: &str) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            bytes.push(val);
            i += 3;
            continue;
        }
        if raw[i] == b'+' {
            bytes.push(b' ');
        } else {
            bytes.push(raw[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
