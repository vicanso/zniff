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

use crate::host_bridge::{
    BridgeRuleGroup, DesktopBridgeTarget, DiscoveredDesktop, MobileCaptureMode,
};
use crate::replay::{ReplayOutcome, connect_happy_eyeballs, execute_http_on_stream};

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
    #[serde(default)]
    pub candidate_hosts: Vec<String>,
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
    #[serde(default)]
    pub candidate_hosts: Vec<String>,
}

impl PairedDesktop {
    /// Returns the desktop HTTP bridge origin pointing at `proxy_port` (separate from `control_port`
    /// when `--web` runs on e.g. `8080` while capture/bridge runs on `8877`).
    pub fn bridge_endpoint_url(&self) -> String {
        format_http_origin(&self.host, self.proxy_port)
    }

    pub fn is_usb_direct(&self) -> bool {
        zniff_core::lan_addrs::is_usb_tether_host(&self.host)
    }

    pub fn candidate_order_for_request(&self) -> Vec<String> {
        let mut raw = Vec::with_capacity(self.candidate_hosts.len() + 1);
        if !self.host.is_empty() {
            raw.push(self.host.clone());
        }
        raw.extend(self.candidate_hosts.iter().cloned());
        zniff_core::lan_addrs::order_usb_first_hosts(&raw)
    }

    pub fn with_active_host(&self, host: &str) -> Self {
        let clean = host.trim();
        let mut raw = vec![clean.to_string()];
        raw.extend(self.candidate_hosts.iter().cloned());
        if !self.host.is_empty() {
            raw.push(self.host.clone());
        }
        let candidate_hosts = zniff_core::lan_addrs::order_usb_first_hosts(&raw);
        Self {
            host: clean.to_string(),
            base_url: format_http_origin(clean, self.control_port),
            candidate_hosts,
            ..self.clone()
        }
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
    let hosts = zniff_core::lan_addrs::order_usb_first_hosts(&uri.hosts);
    if hosts.is_empty() {
        return Err("no candidate host reached".to_string());
    }
    let (host, stream) =
        connect_happy_eyeballs(&hosts, uri.control_port, Duration::from_secs(4)).await?;
    let base_url = format_http_origin(&host, uri.control_port);
    let url = format!("{base_url}/api/pair/exchange");
    let resp = execute_http_on_stream(
        stream,
        "POST",
        &url,
        &headers,
        &body,
        Duration::from_secs(4),
    )
    .await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("HTTP {}: {}", resp.status, resp.body_preview()));
    }
    let parsed: PairExchangeResponse =
        serde_json::from_slice(&resp.body).map_err(|e| format!("bad JSON: {e}"))?;
    let control_port = parsed.control_port.unwrap_or(uri.control_port);
    let proxy_port = parsed.proxy_port.unwrap_or(uri.proxy_port);
    let mut merged_raw = vec![host.clone()];
    merged_raw.extend(parsed.candidate_hosts);
    merged_raw.extend(hosts);
    let candidate_hosts = zniff_core::lan_addrs::order_usb_first_hosts(&merged_raw);
    Ok(PairedDesktop {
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
        base_url: format_http_origin(&host, control_port),
        proxy_port,
        device_id: parsed.device_id,
        device_token: parsed.device_token,
        ca_fingerprint: if parsed.ca_fingerprint.is_empty() {
            uri.ca_fingerprint.clone()
        } else {
            parsed.ca_fingerprint
        },
        mode: MobileCaptureMode::LocalMitm,
        candidate_hosts,
    })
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

async fn execute_paired_http(
    paired: &PairedDesktop,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> Result<(ReplayOutcome, Option<PairedDesktop>), String> {
    let candidates = paired.candidate_order_for_request();
    if candidates.is_empty() {
        return Err("no candidate host reached".to_string());
    }
    let (winner, stream) =
        connect_happy_eyeballs(&candidates, paired.control_port, timeout).await?;
    let url = format!(
        "{}{}",
        format_http_origin(&winner, paired.control_port),
        path
    );
    let resp = execute_http_on_stream(stream, method, &url, headers, body, timeout).await?;
    let promoted = (winner != paired.host).then(|| paired.with_active_host(&winner));
    Ok((resp, promoted))
}

/// Pushes an explicit batch of incremental flow items to `POST /sync/flows`, preferring USB Direct
/// or failing over across candidate desktop hosts and returning an updated `PairedDesktop` if switched.
pub async fn send_flow_batch_smart(
    paired: &PairedDesktop,
    batch: &[SyncFlowPushItem],
) -> Result<(usize, Option<PairedDesktop>), String> {
    if batch.is_empty() {
        return Ok((0, None));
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
    let (resp, promoted) = execute_paired_http(
        paired,
        "POST",
        "/sync/flows",
        &headers,
        &body,
        Duration::from_secs(5),
    )
    .await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("push failed HTTP {}", resp.status));
    }
    Ok((batch.len(), promoted))
}

/// Pushes an explicit batch of incremental flow items to `POST /sync/flows`.
pub async fn send_flow_batch(
    paired: &PairedDesktop,
    batch: &[SyncFlowPushItem],
) -> Result<usize, String> {
    send_flow_batch_smart(paired, batch)
        .await
        .map(|(count, _)| count)
}

/// Pulls desktop rules via `GET /sync/rules` across candidate hosts and filters out desktop-only actions cleanly.
pub async fn pull_rules_smart(
    paired: &PairedDesktop,
) -> Result<(SyncRulesDocument, Option<PairedDesktop>), String> {
    let headers = vec![(
        "Authorization".to_string(),
        format!("Bearer {}", paired.device_token),
    )];
    let (resp, promoted) = execute_paired_http(
        paired,
        "GET",
        "/sync/rules",
        &headers,
        &[],
        Duration::from_secs(5),
    )
    .await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("pull rules HTTP {}", resp.status));
    }
    let mut doc: SyncRulesDocument =
        serde_json::from_slice(&resp.body).map_err(|e| format!("bad rules JSON: {e}"))?;
    let (filtered, mut skipped) = filter_mobile_compatible_rules(&doc.rules);
    doc.rules = filtered;
    doc.skipped_rules.append(&mut skipped);
    Ok((doc, promoted))
}

/// Pulls desktop rules via `GET /sync/rules` and filters out desktop-only actions cleanly.
pub async fn pull_rules(paired: &PairedDesktop) -> Result<SyncRulesDocument, String> {
    pull_rules_smart(paired).await.map(|(doc, _)| doc)
}

/// Pushes mobile rules cleanly via `PUT /sync/rules`, preferring USB Direct or failing over across candidate hosts.
pub async fn push_rules_smart(
    paired: &PairedDesktop,
    rules_text: &str,
    groups: &[BridgeRuleGroup],
) -> Result<(SyncRulesDocument, Option<PairedDesktop>), String> {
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
    let (resp, promoted) = execute_paired_http(
        paired,
        "PUT",
        "/sync/rules",
        &headers,
        &body,
        Duration::from_secs(5),
    )
    .await?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("push rules HTTP {}", resp.status));
    }
    let doc = serde_json::from_slice(&resp.body).map_err(|e| format!("bad rules JSON: {e}"))?;
    Ok((doc, promoted))
}

/// Pushes mobile rules cleanly via `PUT /sync/rules`.
pub async fn push_rules(
    paired: &PairedDesktop,
    rules_text: &str,
    groups: &[BridgeRuleGroup],
) -> Result<SyncRulesDocument, String> {
    push_rules_smart(paired, rules_text, groups)
        .await
        .map(|(doc, _)| doc)
}

fn peer_quality_score(peer: &DiscoveredDesktop) -> (bool, bool, bool) {
    let clean_id = peer.id.trim();
    let clean_name = peer.name.trim();
    (
        peer.pair_uri.is_some(),
        !clean_id.is_empty() && clean_id != clean_name,
        !clean_name.is_empty(),
    )
}

fn peer_host_rank(host: &str) -> u8 {
    if let Ok(ip) = host.trim().parse::<std::net::Ipv4Addr>() {
        if zniff_core::lan_addrs::is_active_phone_tether_v4("", ip) {
            0
        } else if zniff_core::lan_addrs::is_usb_tether_host(host) {
            1
        } else {
            2
        }
    } else {
        3
    }
}

/// Deduplicates discovered desktop peers by `(host, port)` and `(desktop_id, port)`,
/// preferring entries that carry the authoritative TXT desktop ID and active USB/Hotspot IP.
pub fn dedup_discovered_peers(peers: Vec<DiscoveredDesktop>) -> Vec<DiscoveredDesktop> {
    let mut by_host_port: HashMap<(String, u16), DiscoveredDesktop> = HashMap::new();
    for peer in peers {
        let clean_host = peer.host.trim();
        if clean_host.is_empty() {
            continue;
        }
        if let Ok(ip) = clean_host.parse::<std::net::Ipv4Addr>()
            && zniff_core::lan_addrs::fake_ip(ip)
        {
            continue;
        }
        let key = (clean_host.to_ascii_lowercase(), peer.port);
        match by_host_port.get(&key) {
            Some(existing) if peer_quality_score(existing) >= peer_quality_score(&peer) => {}
            _ => {
                by_host_port.insert(key, peer);
            }
        }
    }

    let mut by_id_port: HashMap<(String, u16), DiscoveredDesktop> = HashMap::new();
    let mut anonymous = Vec::new();
    for peer in by_host_port.into_values() {
        let clean_id = peer.id.trim();
        let clean_name = peer.name.trim();
        if clean_id.is_empty() || clean_id == clean_name {
            anonymous.push(peer);
            continue;
        }
        let key = (clean_id.to_string(), peer.port);
        match by_id_port.get(&key) {
            Some(existing)
                if (
                    peer_host_rank(&existing.host),
                    std::cmp::Reverse(peer_quality_score(existing)),
                ) <= (
                    peer_host_rank(&peer.host),
                    std::cmp::Reverse(peer_quality_score(&peer)),
                ) => {}
            _ => {
                by_id_port.insert(key, peer);
            }
        }
    }

    let mut out: Vec<DiscoveredDesktop> = by_id_port.into_values().chain(anonymous).collect();
    out.sort_by(|a, b| {
        peer_host_rank(&a.host)
            .cmp(&peer_host_rank(&b.host))
            .then(a.name.cmp(&b.name))
            .then(a.host.cmp(&b.host))
            .then(a.port.cmp(&b.port))
    });
    out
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
