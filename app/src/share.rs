//! A snapshot HTML file, and one live share link.
//!
//! The link is a random id on the proxy port. It expires, and a new share
//! replaces the previous id. Requests for it are not recorded as flows.

use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(target_arch = "wasm32"))]
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

pub use crate::redact::*;
use crate::redact::{clip_chars, redact_json_value, redact_string_value};
use crate::session::{Direction, Flow};

/// Newest flows kept in one share document.
pub(crate) const FLOW_CAP: usize = 400;
/// Characters of one body included in the share.
const BODY_CHARS: usize = 16_000;
/// Maximum WebSocket frames or SSE events included per shared flow.
const MESSAGE_CAP: usize = 200;
/// Raw bytes encoded as base64 for 16/32-byte hex dump preview.
const HEX_PREVIEW_CAP: usize = 4_096;
/// Maximum raster image byte size embedded inline as a `data:` URL.
const IMAGE_INLINE_CAP: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveShare {
    pub id: String,
    pub expires: SystemTime,
    /// Filter text from the box at the moment the link was created.
    /// Later polls keep using it, including on flows that arrive after that.
    pub filter: String,
    pub redact: RedactOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharePath {
    Page,
    Data { since: Option<u64> },
    FlowBody(u64),
}

pub fn new_id() -> String {
    let mut bytes = [0_u8; 16];
    #[cfg(not(target_arch = "wasm32"))]
    let filled = SystemRandom::new().fill(&mut bytes).is_ok();
    #[cfg(target_arch = "wasm32")]
    let filled = false;
    if !filled {
        let nanos = crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        bytes.copy_from_slice(&nanos.to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

#[derive(Deserialize, Default)]
pub struct InboundShare {
    #[serde(default)]
    pub expires: u64,
    #[serde(default)]
    pub flows: Vec<InboundFlow>,
}

#[derive(Deserialize, Default)]
pub struct InboundFlow {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub request_headers: Vec<(String, String)>,
    #[serde(default)]
    pub response_headers: Vec<(String, String)>,
    #[serde(default)]
    pub request_body: String,
    #[serde(default)]
    pub response_body: String,
    #[serde(default)]
    pub request_bytes: u64,
    #[serde(default)]
    pub response_bytes: u64,
    #[serde(default)]
    pub ttfb_ms: Option<u128>,
    #[serde(default)]
    pub total_ms: Option<u128>,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub rule_hit: String,
    #[serde(default)]
    pub messages: Vec<String>,
}

#[derive(Deserialize, Default)]
pub struct InboundBody {
    #[serde(default)]
    pub request_body: String,
    #[serde(default)]
    pub response_body: String,
    #[serde(default)]
    pub messages: Vec<String>,
}

pub fn parse_inbound_share(bytes: &[u8]) -> Option<InboundShare> {
    serde_json::from_slice(bytes).ok()
}

pub fn parse_inbound_body(bytes: &[u8]) -> Option<InboundBody> {
    serde_json::from_slice(bytes).ok()
}

pub fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 13 | 18 | 23) || byte.is_ascii_hexdigit())
}

/// Origin-form `/s/{id}`, `/s/{id}/flows.json[?since=N]`, or `/s/{id}/flows/{flow_id}.json`.
pub fn parse_share_path(path_and_query: &str) -> Option<(String, SharePath)> {
    let (path, query) = path_and_query
        .split_once('?')
        .map_or((path_and_query, ""), |(p, q)| (p, q));
    let rest = path.strip_prefix("/s/")?;
    if let Some(id) = rest.strip_suffix("/flows.json") {
        if !valid_id(id) {
            return None;
        }
        let since = query.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == "since").then(|| v.parse::<u64>().ok()).flatten()
        });
        return Some((id.to_string(), SharePath::Data { since }));
    }
    if let Some((id, tail)) = rest.split_once("/flows/") {
        if !valid_id(id) {
            return None;
        }
        let flow_id = tail.strip_suffix(".json")?.parse::<u64>().ok()?;
        return Some((id.to_string(), SharePath::FlowBody(flow_id)));
    }
    valid_id(rest).then(|| (rest.to_string(), SharePath::Page))
}

pub fn grant_ok(share: &LiveShare, id: &str, now: SystemTime) -> bool {
    share.id == id && now < share.expires
}

#[derive(Serialize)]
struct ShareDoc {
    expires: u64,
    filter: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    redacted: bool,
    omitted: usize,
    rev: u64,
    incremental: bool,
    ids: Vec<u64>,
    flows: Vec<ShareFlow>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ShareConnInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reused: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tls_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    client_cert: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    server_addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dns_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tcp_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tls_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    download_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ShareMessage {
    dir: String,
    kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    label: String,
    text: String,
}

#[derive(Default, Serialize)]
struct ShareFlowBody {
    id: u64,
    request_body: String,
    request_body_pretty: String,
    response_body: String,
    response_body_pretty: String,
    messages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graphql_op: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request_body_kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    response_body_kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    request_form_rows: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request_hex_b64: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    response_hex_b64: String,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    request_raw_len: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    response_raw_len: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    request_truncated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    response_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_image_data_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_image_dims: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    message_items: Vec<ShareMessage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    messages_truncated: bool,
}

#[derive(Default, Serialize)]
struct ShareFlow {
    id: u64,
    method: String,
    status: Option<u16>,
    error: Option<String>,
    protocol: String,
    host: String,
    path: String,
    url: String,
    started: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    started_ms: u64,
    gap: String,
    elapsed: String,
    slow: bool,
    size: String,
    request_bytes: u64,
    response_bytes: u64,
    ttfb_ms: Option<u128>,
    total_ms: Option<u128>,
    pinned: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_marker: bool,
    rule_hit: String,
    comment: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    client_ip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relay_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    graphql_op: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conn_info: Option<ShareConnInfo>,
    query: Vec<(String, String)>,
    request_headers: Vec<(String, String)>,
    response_headers: Vec<(String, String)>,
    request_body_spilled: bool,
    response_body_spilled: bool,
    request_body: String,
    request_body_pretty: String,
    response_body: String,
    response_body_pretty: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request_body_kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    response_body_kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    request_form_rows: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    request_hex_b64: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    response_hex_b64: String,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    request_raw_len: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    response_raw_len: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    request_truncated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    response_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_image_data_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_image_dims: Option<(u32, u32)>,
    messages: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    message_items: Vec<ShareMessage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    messages_truncated: bool,
}

#[allow(dead_code)]
pub fn export_html(flows: &[Flow], filter: &str, redact: &RedactOptions, zh: bool) -> String {
    let doc = document_with_redact(flows, crate::clock::now(), filter, redact);
    page(&doc, "", zh)
}

pub fn document_with_redact(
    flows: &[Flow],
    expires: SystemTime,
    filter: &str,
    redact: &RedactOptions,
) -> String {
    document_since_with_redact(flows, expires, filter, 0, None, redact)
}

pub fn document_since_with_redact(
    flows: &[Flow],
    expires: SystemTime,
    filter: &str,
    session_rev: u64,
    since: Option<u64>,
    redact: &RedactOptions,
) -> String {
    let omitted = flows.len().saturating_sub(FLOW_CAP);
    document_window_with_redact(
        omitted,
        &flows[omitted..],
        expires,
        filter,
        session_rev,
        since,
        redact,
    )
    .2
}

pub(crate) fn document_window_with_redact(
    omitted: usize,
    window: &[Flow],
    expires: SystemTime,
    filter: &str,
    session_rev: u64,
    since: Option<u64>,
    redact: &RedactOptions,
) -> (u64, Vec<u64>, String) {
    let ids: Vec<u64> = window.iter().map(|flow| flow.id).collect();
    let rev = session_rev.max(window.iter().map(|flow| flow.rev).max().unwrap_or(0));
    let mut previous = None;
    let mut out = Vec::with_capacity(window.len());
    let mut spilled_ids = Vec::new();
    for flow in window {
        let prev = previous;
        previous = Some(flow.started);
        if since.is_none_or(|s| flow.rev > s) {
            let item = if redact.enabled {
                let (sanitized, _) = redact_flow(flow, redact);
                share_flow(&sanitized, prev, Some(redact))
            } else {
                share_flow(flow, prev, None)
            };
            if item.request_body_spilled || item.response_body_spilled {
                spilled_ids.push(item.id);
            }
            out.push(item);
        }
    }
    let doc = ShareDoc {
        expires: expires
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
        filter: filter.to_string(),
        redacted: redact.enabled,
        omitted,
        rev,
        incremental: since.is_some(),
        ids,
        flows: out,
    };
    let json = serde_json::to_string(&doc).unwrap_or_else(|_| "{}".into());
    (rev, spilled_ids, json)
}

pub fn flow_body_document_with_redact(flow: &Flow, redact: &RedactOptions) -> String {
    let owned;
    let (target, redact_ref) = if redact.enabled {
        let (sanitized, _) = redact_flow(flow, redact);
        owned = sanitized;
        (&owned, Some(redact))
    } else {
        (flow, None)
    };
    let req_ct = crate::present::content_type(&target.request_headers);
    let res_ct = crate::present::content_type(&target.response_headers);
    let (request_body, request_body_pretty, request_body_kind, req_json) = share_body_bundle(
        &target.request_body,
        target.request_truncated,
        target.request_expired(),
        req_ct,
        redact_ref,
    );
    let (response_body, response_body_pretty, response_body_kind, _) = share_body_bundle(
        &target.response_body,
        target.response_truncated,
        target.response_expired(),
        res_ct,
        redact_ref,
    );
    let (messages, message_items, messages_truncated) = extract_messages_bundle(target, res_ct);
    let request_form_rows = extract_form_rows(req_ct, &target.request_body);
    let request_hex_b64 = extract_hex_b64(&target.request_body);
    let response_hex_b64 = extract_hex_b64(&target.response_body);
    let (response_image_data_url, response_image_dims) =
        extract_safe_image_preview(res_ct, &target.response_body);
    let graphql_op = if target.request_body == STRICT_REDACTED_BODY {
        crate::present::graphql_operation_label(&target.path, &[])
    } else {
        crate::present::graphql_operation_label_with_json(
            &target.path,
            &target.request_body,
            req_json.as_ref(),
        )
    };
    let doc = ShareFlowBody {
        id: target.id,
        request_body,
        request_body_pretty,
        response_body,
        response_body_pretty,
        messages,
        graphql_op,
        request_body_kind,
        response_body_kind,
        request_form_rows,
        request_hex_b64,
        response_hex_b64,
        request_raw_len: if target.request_body == STRICT_REDACTED_BODY {
            0
        } else {
            target.request_body.len()
        },
        response_raw_len: if target.response_body == STRICT_REDACTED_BODY {
            0
        } else {
            target.response_body.len()
        },
        request_truncated: target.request_truncated,
        response_truncated: target.response_truncated,
        request_expired: target.request_expired(),
        response_expired: target.response_expired(),
        request_encoding_error: target.request_encoding_error().map(str::to_string),
        response_encoding_error: target.response_encoding_error().map(str::to_string),
        response_image_data_url,
        response_image_dims,
        message_items,
        messages_truncated,
    };
    serde_json::to_string(&doc).unwrap_or_else(|_| "{}".into())
}

fn format_bytes_short(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{:.2} MB", bytes as f64 / MB)
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if bytes.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn safe_raster_image_mime(content_type: Option<&str>) -> Option<&'static str> {
    let base = content_type?.split(';').next()?.trim().to_ascii_lowercase();
    match base.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/bmp" | "image/x-ms-bmp" => Some("image/bmp"),
        "image/x-icon" | "image/vnd.microsoft.icon" | "image/ico" | "image/icon" => {
            Some("image/x-icon")
        }
        "image/avif" => Some("image/avif"),
        _ => None,
    }
}

fn extract_safe_image_preview(
    content_type: Option<&str>,
    bytes: &[u8],
) -> (Option<String>, Option<(u32, u32)>) {
    if bytes.is_empty() || bytes == STRICT_REDACTED_BODY || bytes.len() > IMAGE_INLINE_CAP {
        return (None, None);
    }
    let Some(mime) = safe_raster_image_mime(content_type) else {
        return (None, None);
    };
    let dims = crate::present::image_pixel_size(bytes);
    let url = format!("data:{mime};base64,{}", base64_encode(bytes));
    (Some(url), dims)
}

fn classify_special_body_kind(content_type: Option<&str>, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if bytes == STRICT_REDACTED_BODY {
        return Some("text".into());
    }
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if safe_raster_image_mime(content_type).is_some()
        || (ct.starts_with("image/") && !ct.contains("svg"))
    {
        return Some("image".into());
    }
    if crate::present::is_protobuf(content_type) {
        return Some("protobuf".into());
    }
    if crate::present::is_msgpack(content_type) {
        return Some("msgpack".into());
    }
    if ct.contains("multipart/form-data") {
        return Some("multipart".into());
    }
    if ct.contains("x-www-form-urlencoded") {
        return Some("form".into());
    }
    None
}

fn classify_utf8_kind_with_json(
    content_type: Option<&str>,
    parsed_json: Option<&serde_json::Value>,
) -> String {
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if let Some(val) = parsed_json {
        if crate::present::pretty_graphql_value(val).is_some() || ct.contains("graphql") {
            return "graphql".into();
        }
        return "json".into();
    }
    if ct.contains("graphql") {
        return "graphql".into();
    }
    if ct.contains("html") {
        return "html".into();
    }
    if ct.contains("markdown") || ct.contains("text/md") || ct.contains("text/x-markdown") {
        return "markdown".into();
    }
    if ct.contains("xml") || ct.contains("svg") {
        return "xml".into();
    }
    "text".into()
}

fn classify_body_kind(content_type: Option<&str>, bytes: &[u8]) -> String {
    if let Some(special) = classify_special_body_kind(content_type, bytes) {
        return special;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let (_, parsed) = crate::present::pretty_body_with_json(content_type, text);
        classify_utf8_kind_with_json(content_type, parsed.as_ref())
    } else {
        "binary".into()
    }
}

fn extract_form_rows(content_type: Option<&str>, bytes: &[u8]) -> Vec<(String, String)> {
    if bytes.is_empty() || bytes == STRICT_REDACTED_BODY {
        return Vec::new();
    }
    if let Some(rows) = crate::present::multipart_pairs(content_type, bytes) {
        return rows;
    }
    let ct = content_type.unwrap_or("").to_ascii_lowercase();
    if ct.contains("x-www-form-urlencoded")
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        return crate::present::form_pairs(text);
    }
    Vec::new()
}

fn extract_hex_b64(bytes: &[u8]) -> String {
    if bytes.is_empty() || bytes == STRICT_REDACTED_BODY {
        return String::new();
    }
    base64_encode(&bytes[..bytes.len().min(HEX_PREVIEW_CAP)])
}

fn normalize_ws_kind(raw_kind: &str) -> (&'static str, String) {
    let lower = raw_kind.trim().to_lowercase();
    match lower.as_str() {
        "文本" | "text" => ("text", String::new()),
        "续帧" | "continuation" => ("text", raw_kind.to_string()),
        "二进制" | "binary" => ("binary", String::new()),
        "关闭" | "close" => ("control", "Close".into()),
        "ping" => ("control", "Ping".into()),
        "pong" => ("control", "Pong".into()),
        _ => ("text", raw_kind.to_string()),
    }
}

fn extract_messages_bundle(
    flow: &Flow,
    res_ct: Option<&str>,
) -> (Vec<String>, Vec<ShareMessage>, bool) {
    if !flow.messages.is_empty() {
        let truncated = flow.messages_truncated || flow.messages.len() > MESSAGE_CAP;
        let mut legacy = Vec::with_capacity(flow.messages.len().min(MESSAGE_CAP));
        let mut items = Vec::with_capacity(flow.messages.len().min(MESSAGE_CAP));
        for message in flow.messages.iter().take(MESSAGE_CAP) {
            let (side, dir) = match message.direction {
                Direction::Request => ("→", "up"),
                Direction::Response => ("←", "down"),
            };
            let text = clip_chars(&message.text, 4_000);
            legacy.push(format!("{side} {} {text}", message.kind));
            let (kind, label) = normalize_ws_kind(&message.kind);
            items.push(ShareMessage {
                dir: dir.into(),
                kind: kind.into(),
                label,
                text,
            });
        }
        (legacy, items, truncated)
    } else if res_ct.is_some_and(|ct| ct.to_ascii_lowercase().contains("event-stream"))
        && flow.response_body != STRICT_REDACTED_BODY
        && let Ok(text) = std::str::from_utf8(&flow.response_body)
    {
        let all_events = crate::present::sse_events(text);
        let truncated = flow.response_truncated || all_events.len() > MESSAGE_CAP;
        let mut legacy = Vec::with_capacity(all_events.len().min(MESSAGE_CAP));
        let mut items = Vec::with_capacity(all_events.len().min(MESSAGE_CAP));
        for ev in all_events.into_iter().take(MESSAGE_CAP) {
            let data = clip_chars(&ev.data, 4_000);
            legacy.push(format!("← [{}] {data}", ev.event));
            items.push(ShareMessage {
                dir: "down".into(),
                kind: "sse".into(),
                label: ev.event,
                text: data,
            });
        }
        (legacy, items, truncated)
    } else {
        (Vec::new(), Vec::new(), flow.messages_truncated)
    }
}

fn share_conn_info(flow: &Flow) -> Option<ShareConnInfo> {
    let tb = crate::present::flow_timing_breakdown(flow);
    if !tb.has_content() {
        return None;
    }
    let reused = if flow.conn_info.is_empty() {
        None
    } else {
        Some(tb.reused)
    };
    Some(ShareConnInfo {
        reused,
        tls_version: tb.tls_version,
        client_cert: tb.client_cert,
        server_addr: tb.server_addr,
        dns_ms: tb.dns_ms,
        tcp_ms: tb.tcp_ms,
        tls_ms: tb.tls_ms,
        wait_ms: tb.wait_ms,
        download_ms: tb.download_ms,
    })
}

fn share_flow(
    flow: &Flow,
    previous: Option<SystemTime>,
    redact: Option<&RedactOptions>,
) -> ShareFlow {
    let req_ct = crate::present::content_type(&flow.request_headers);
    let res_ct = crate::present::content_type(&flow.response_headers);
    let request_body_spilled = flow.request_spill.is_some()
        && flow.request_body.is_empty()
        && flow.request_expired().is_none();
    let response_body_spilled = flow.response_spill.is_some()
        && flow.response_body.is_empty()
        && flow.response_expired().is_none();
    let (
        request_body,
        request_body_pretty,
        request_body_kind,
        request_form_rows,
        request_hex_b64,
        request_raw_len,
        graphql_op,
    ) = if request_body_spilled {
        (
            String::new(),
            String::new(),
            classify_body_kind(req_ct, b" ").trim().to_string(),
            Vec::new(),
            String::new(),
            0,
            crate::present::graphql_operation_label(&flow.path, &[]),
        )
    } else {
        let (rb, rbp, kind, parsed_json) = share_body_bundle(
            &flow.request_body,
            flow.request_truncated,
            flow.request_expired(),
            req_ct,
            redact,
        );
        let raw_len = if flow.request_body == STRICT_REDACTED_BODY {
            0
        } else {
            flow.request_body.len()
        };
        let gql = if flow.request_body == STRICT_REDACTED_BODY {
            crate::present::graphql_operation_label(&flow.path, &[])
        } else {
            crate::present::graphql_operation_label_with_json(
                &flow.path,
                &flow.request_body,
                parsed_json.as_ref(),
            )
        };
        (
            rb,
            rbp,
            kind,
            extract_form_rows(req_ct, &flow.request_body),
            extract_hex_b64(&flow.request_body),
            raw_len,
            gql,
        )
    };
    let (
        response_body,
        response_body_pretty,
        response_body_kind,
        response_hex_b64,
        response_raw_len,
        response_image_data_url,
        response_image_dims,
    ) = if response_body_spilled {
        (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            0,
            None,
            None,
        )
    } else {
        let (rb, rbp, kind, _) = share_body_bundle(
            &flow.response_body,
            flow.response_truncated,
            flow.response_expired(),
            res_ct,
            redact,
        );
        let raw_len = if flow.response_body == STRICT_REDACTED_BODY {
            0
        } else {
            flow.response_body.len()
        };
        let (img_url, img_dims) = extract_safe_image_preview(res_ct, &flow.response_body);
        (
            rb,
            rbp,
            kind,
            extract_hex_b64(&flow.response_body),
            raw_len,
            img_url,
            img_dims,
        )
    };
    let ttfb_ms = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok())
        .map(|d| d.as_millis());
    let total_ms = flow
        .finished_at
        .and_then(|at| at.duration_since(flow.started).ok())
        .map(|d| d.as_millis());
    let started_ms = flow
        .started
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let (messages, message_items, messages_truncated) = extract_messages_bundle(flow, res_ct);
    let req_bytes = flow.req_bytes() as u64;
    let res_bytes = flow.res_bytes() as u64;
    let client_ip = if !flow.client_ip.is_empty() {
        flow.client_ip.clone()
    } else if let Some(src) = flow.relay_source() {
        crate::session::relay_label(src)
    } else {
        String::new()
    };

    ShareFlow {
        id: flow.id,
        method: flow.method.clone(),
        status: flow.status,
        error: flow.error.clone(),
        protocol: flow.protocol.label().to_string(),
        host: flow.host.clone(),
        path: flow.path.clone(),
        url: flow.url.clone(),
        started: crate::present::format_clock(flow.started),
        started_ms,
        gap: crate::present::format_gap(previous, flow.started),
        elapsed: crate::present::format_elapsed(flow.started, flow.finished_at),
        slow: flow.finished_at.is_some()
            && crate::present::is_slow(
                flow.started,
                flow.finished_at,
                flow.finished_at.unwrap_or(flow.started),
            ),
        size: format_bytes_short(res_bytes),
        request_bytes: req_bytes,
        response_bytes: res_bytes,
        ttfb_ms,
        total_ms,
        pinned: flow.pinned,
        is_marker: flow.is_marker(),
        rule_hit: flow.rule_hit.clone(),
        comment: flow.comment.clone(),
        client_ip,
        relay_source: flow.relay_source().map(str::to_string),
        graphql_op,
        conn_info: share_conn_info(flow),
        query: crate::present::query_pairs(&flow.url),
        request_headers: flow.request_headers.clone(),
        response_headers: flow.response_headers.clone(),
        request_body_spilled,
        response_body_spilled,
        request_body,
        request_body_pretty,
        response_body,
        response_body_pretty,
        request_body_kind: if request_body_spilled {
            String::new()
        } else {
            request_body_kind
        },
        response_body_kind,
        request_form_rows,
        request_hex_b64,
        response_hex_b64,
        request_raw_len,
        response_raw_len,
        request_truncated: flow.request_truncated,
        response_truncated: flow.response_truncated,
        request_expired: flow.request_expired(),
        response_expired: flow.response_expired(),
        request_encoding_error: flow.request_encoding_error().map(str::to_string),
        response_encoding_error: flow.response_encoding_error().map(str::to_string),
        response_image_data_url,
        response_image_dims,
        messages,
        message_items,
        messages_truncated,
    }
}

fn clip_and_ellipsis(text: &str, max_chars: usize, force_ellipsis: bool) -> String {
    let cut_at = text.char_indices().nth(max_chars).map(|(idx, _)| idx);
    let slice = cut_at.map_or(text, |end| &text[..end]);
    let add_ellipsis = cut_at.is_some() || force_ellipsis;
    let mut out = String::with_capacity(slice.len() + if add_ellipsis { 4 } else { 0 });
    out.push_str(slice);
    if add_ellipsis {
        out.push_str("\n…");
    }
    out
}

fn share_body_bundle(
    bytes: &[u8],
    truncated: bool,
    expired: Option<usize>,
    content_type: Option<&str>,
    redact: Option<&RedactOptions>,
) -> (String, String, String, Option<serde_json::Value>) {
    if bytes.is_empty() {
        if let Some(exp) = expired {
            let msg = format!(
                "[large body ({}) reclaimed]",
                format_bytes_short(exp as u64)
            );
            return (msg, String::new(), String::new(), None);
        }
        let raw = if truncated {
            "…".into()
        } else {
            String::new()
        };
        return (raw, String::new(), String::new(), None);
    }
    let raw = share_body(bytes, truncated);
    let special_kind = classify_special_body_kind(content_type, bytes);
    if bytes == STRICT_REDACTED_BODY {
        return (
            raw,
            String::new(),
            special_kind.unwrap_or_else(|| "text".into()),
            None,
        );
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let (pretty_full, parsed_json) = crate::present::pretty_body_with_json(content_type, text);
        let kind = special_kind
            .clone()
            .unwrap_or_else(|| classify_utf8_kind_with_json(content_type, parsed_json.as_ref()));
        if pretty_full != text {
            let pretty = clip_and_ellipsis(&pretty_full, BODY_CHARS, truncated);
            return (raw, pretty, kind, parsed_json);
        }
        if let Some(pretty) = pretty_binary_share_body(content_type, bytes, truncated, redact) {
            return (raw, pretty, kind, parsed_json);
        }
        return (raw, String::new(), kind, parsed_json);
    }
    let kind = special_kind.unwrap_or_else(|| "binary".into());
    if let Some(pretty) = pretty_binary_share_body(content_type, bytes, truncated, redact) {
        return (raw, pretty, kind, None);
    }
    (raw, String::new(), kind, None)
}

fn pretty_binary_share_body(
    content_type: Option<&str>,
    bytes: &[u8],
    truncated: bool,
    redact: Option<&RedactOptions>,
) -> Option<String> {
    let mut decoded = crate::present::pretty_binary_body(content_type, bytes)?;
    if let Some(opts) = redact
        && opts.enabled
    {
        if crate::present::is_msgpack(content_type)
            && let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&decoded)
        {
            let _ = redact_json_value(&mut val, opts);
            if let Ok(sanitized_pretty) = serde_json::to_string_pretty(&val) {
                decoded = sanitized_pretty;
            }
        } else {
            let _ = redact_string_value(&mut decoded, opts, 0);
        }
    }
    Some(clip_and_ellipsis(&decoded, BODY_CHARS, truncated))
}

fn share_body(bytes: &[u8], truncated: bool) -> String {
    if bytes.is_empty() {
        return if truncated {
            "…".into()
        } else {
            String::new()
        };
    }
    let text = String::from_utf8_lossy(bytes);
    let mut broken = 0_usize;
    let mut cut_at = None;
    for (chars_seen, (idx, ch)) in text.char_indices().enumerate() {
        if chars_seen == BODY_CHARS {
            cut_at = Some(idx);
        }
        if ch == '\u{FFFD}' {
            broken += 1;
        }
    }
    if broken > 0 && bytes.len() > 64 && broken.saturating_mul(8) > bytes.len() {
        return format!("[{} bytes]", bytes.len());
    }
    let slice = cut_at.map_or(text.as_ref(), |end| &text[..end]);
    let add_ellipsis = cut_at.is_some() || truncated;
    let mut out = String::with_capacity(slice.len() + if add_ellipsis { 4 } else { 0 });
    out.push_str(slice);
    if add_ellipsis {
        out.push_str("\n…");
    }
    out
}

fn push_safe_script_json(out: &mut String, json: &str) {
    if !json.contains(['<', '\u{2028}', '\u{2029}']) {
        out.push_str(json);
        return;
    }
    let mut last = 0_usize;
    for (idx, ch) in json.char_indices() {
        let esc = match ch {
            '<' => "\\u003c",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            _ => continue,
        };
        out.push_str(&json[last..idx]);
        out.push_str(esc);
        last = idx + ch.len_utf8();
    }
    out.push_str(&json[last..]);
}

fn push_safe_live(out: &mut String, live: &str) {
    if !live.contains(['\\', '"', '<']) {
        out.push_str(live);
        return;
    }
    for ch in live.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '<' => {}
            _ => out.push(ch),
        }
    }
}

/// `live` is the polling path. An empty live path is a file that does not refresh.
pub fn page(json: &str, live: &str, zh: bool) -> String {
    let lang = if zh { "zh-CN" } else { "en" };
    let title = if zh { "zniff 分享" } else { "zniff share" };
    let zh_bool = if zh { "true" } else { "false" };
    let mut out = String::with_capacity(PAGE_TEMPLATE.len() + json.len() + live.len() + 64);
    let mut rest = PAGE_TEMPLATE;
    while let Some(pos) = rest.find("__ZNIFF_") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(tail) = after.strip_prefix("__ZNIFF_LANG__") {
            out.push_str(lang);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_TITLE__") {
            out.push_str(title);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_LIVE__") {
            push_safe_live(&mut out, live);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_ZH_BOOL__") {
            out.push_str(zh_bool);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_INITIAL_JSON__") {
            push_safe_script_json(&mut out, json);
            rest = tail;
        } else {
            out.push_str("__ZNIFF_");
            rest = &after["__ZNIFF_".len()..];
        }
    }
    out.push_str(rest);
    out
}

const PAGE_TEMPLATE: &str = r##"<!DOCTYPE html>
<html lang="__ZNIFF_LANG__">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="icon" href="data:,">
<title>__ZNIFF_TITLE__</title>
<style>
  :root {
    --bg-canvas: #141416;
    --bg-chrome: #1a1a1d;
    --bg-chrome-glass: rgba(26, 26, 29, 0.78);
    --bg-list: #141416;
    --bg-list-header: #1c1c1f;
    --bg-row-odd: #141416;
    --bg-row-even: #18181b;
    --bg-row-hover: #242428;
    --bg-row-selected: rgba(10, 132, 255, 0.20);
    --bg-card: #1c1c1f;
    --bg-card-glass: rgba(28, 28, 31, 0.84);
    --bg-code: #161618;
    --bg-control: #26262a;
    --bg-control-hover: #303036;
    --border-strong: rgba(255, 255, 255, 0.12);
    --border-subtle: rgba(255, 255, 255, 0.06);
    --border-control: rgba(255, 255, 255, 0.16);
    --border-material: rgba(255, 255, 255, 0.14);
    --fg-primary: #f5f5f7;
    --fg-secondary: #d1d1d6;
    --fg-muted: #98989d;
    --accent: #0a84ff;
    --accent-blue: #0a84ff;
    --accent-blue-soft: rgba(10, 132, 255, 0.18);
    --accent-blue-border: rgba(10, 132, 255, 0.42);
    --accent-blue-text: #64b5ff;
    --ok-fg: #30d158; --ok-bg: rgba(48, 209, 88, 0.14);
    --warn-fg: #ffd60a; --warn-bg: rgba(255, 214, 10, 0.14);
    --err-fg: #ff6961; --err-bg: rgba(255, 105, 97, 0.15);
    --m-get-fg: #5ac8fa; --m-get-bg: rgba(90, 200, 250, 0.14);
    --m-post-fg: #30d158; --m-post-bg: rgba(48, 209, 88, 0.14);
    --m-put-fg: #ff9f0a; --m-put-bg: rgba(255, 159, 10, 0.14);
    --m-del-fg: #ff6961; --m-del-bg: rgba(255, 105, 97, 0.14);
    --m-con-fg: #bf5af2; --m-con-bg: rgba(191, 90, 242, 0.16);
    --t-dns: #5ac8fa; --t-tcp: #ff9f0a; --t-tls: #bf5af2; --t-wait: #30d158; --t-dl: #0a84ff;
    --diff-del-bg: rgba(255, 105, 97, 0.16); --diff-del-fg: #ff8a82;
    --diff-add-bg: rgba(48, 209, 88, 0.16); --diff-add-fg: #66e285;
    --shadow-pop: 0 14px 36px rgba(0, 0, 0, 0.56);
    --shadow-card: 0 1px 4px rgba(0, 0, 0, 0.28);
  }
  html[data-theme="light"] {
    --bg-canvas: #f5f5f7;
    --bg-chrome: #ffffff;
    --bg-chrome-glass: rgba(248, 248, 250, 0.80);
    --bg-list: #ffffff;
    --bg-list-header: #f5f5f7;
    --bg-row-odd: #ffffff;
    --bg-row-even: #fafafa;
    --bg-row-hover: #eff6ff;
    --bg-row-selected: rgba(0, 122, 255, 0.12);
    --bg-card: #ffffff;
    --bg-card-glass: rgba(255, 255, 255, 0.84);
    --bg-code: #f5f5f7;
    --bg-control: #eef0f3;
    --bg-control-hover: #e2e5ea;
    --border-strong: rgba(0, 0, 0, 0.10);
    --border-subtle: rgba(0, 0, 0, 0.05);
    --border-control: rgba(0, 0, 0, 0.12);
    --border-material: rgba(0, 0, 0, 0.10);
    --fg-primary: #1d1d1f;
    --fg-secondary: #3a3a3c;
    --fg-muted: #6e6e73;
    --accent: #007aff;
    --accent-blue: #007aff;
    --accent-blue-soft: rgba(0, 122, 255, 0.10);
    --accent-blue-border: rgba(0, 122, 255, 0.34);
    --accent-blue-text: #0066cc;
    --ok-fg: #248a3d; --ok-bg: rgba(40, 205, 65, 0.12);
    --warn-fg: #b25000; --warn-bg: rgba(255, 159, 10, 0.14);
    --err-fg: #d70015; --err-bg: rgba(255, 59, 48, 0.12);
    --m-get-fg: #0071a4; --m-get-bg: rgba(50, 173, 230, 0.14);
    --m-post-fg: #248a3d; --m-post-bg: rgba(40, 205, 65, 0.12);
    --m-put-fg: #b25000; --m-put-bg: rgba(255, 159, 10, 0.14);
    --m-del-fg: #d70015; --m-del-bg: rgba(255, 59, 48, 0.12);
    --m-con-fg: #8944ab; --m-con-bg: rgba(175, 82, 222, 0.12);
    --t-dns: #0071a4; --t-tcp: #b25000; --t-tls: #8944ab; --t-wait: #248a3d; --t-dl: #007aff;
    --diff-del-bg: rgba(255, 59, 48, 0.12); --diff-del-fg: #c9182b;
    --diff-add-bg: rgba(40, 205, 65, 0.12); --diff-add-fg: #1c7c34;
    --shadow-pop: 0 12px 32px rgba(0, 0, 0, 0.14);
    --shadow-card: 0 1px 3px rgba(0, 0, 0, 0.05);
  }
  * { box-sizing: border-box; }
  html, body { margin: 0; height: 100%; overflow: hidden; background: var(--bg-canvas); color: var(--fg-primary); font: 13px/1.45 -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", Roboto, sans-serif; -webkit-font-smoothing: antialiased; }
  button, input { font-family: inherit; }
  .mono { font-family: "JetBrains Mono", "JetBrains Mono NL", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; }
  .shell { display: flex; flex-direction: column; height: 100vh; height: 100dvh; width: 100vw; overflow: hidden; }
  .topbar { height: 44px; flex-shrink: 0; background: var(--bg-chrome-glass); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); border-bottom: 1px solid var(--border-material); padding: 0 12px; display: flex; align-items: center; justify-content: space-between; gap: 10px; min-width: 0; }
  .brand { display: flex; align-items: center; gap: 8px; min-width: 0; flex: 1; overflow: hidden; }
  .logo { width: 22px; height: 22px; border-radius: 6px; background: var(--accent); color: #fff; font-weight: 800; font-size: 12px; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
  .brand-name { font-weight: 700; font-size: 14px; letter-spacing: -0.02em; flex-shrink: 0; }
  .status-dot { width: 7px; height: 7px; border-radius: 99px; background: var(--ok-fg); flex-shrink: 0; }
  .status-dot:not(.ended):not(.snapshot) { animation: livePulse 1.6s ease-in-out infinite; }
  @keyframes livePulse { 0%, 100% { opacity: 1; } 50% { opacity: 0.42; } }
  .status-dot.ended { background: var(--err-fg); }
  .status-dot.snapshot { background: var(--accent); }
  .meta-text { color: var(--fg-muted); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; }
  .toolbar-right { display: flex; align-items: center; gap: 6px; flex-shrink: 0; }
  .pill, .chip, .icon-btn, .mini-btn, .seg-btn, .menu-item { transition: transform 90ms cubic-bezier(0.22, 1, 0.36, 1), background-color 120ms ease, color 120ms ease; }
  .pill:active, .chip:active, .icon-btn:active, .mini-btn:active, .seg-btn:active, .menu-item:active { transform: scale(0.97); }
  .pill { height: 28px; padding: 0 9px; border-radius: 7px; background: var(--bg-control); border: 1px solid var(--border-control); color: var(--fg-primary); font-size: 12px; font-weight: 500; display: inline-flex; align-items: center; gap: 5px; cursor: pointer; user-select: none; white-space: nowrap; }
  .pill:hover { background: var(--bg-control-hover); }
  .pill.active { background: var(--accent-blue-soft); border-color: var(--accent-blue-border); color: var(--accent-blue-text); }
  .seg-group { height: 28px; display: inline-flex; align-items: center; background: var(--bg-code); border: 1px solid var(--border-control); border-radius: 7px; padding: 2px; gap: 1px; }
  .seg-btn { height: 22px; padding: 0 7px; border-radius: 5px; border: none; background: transparent; color: var(--fg-muted); font-size: 11.5px; cursor: pointer; white-space: nowrap; }
  .seg-btn:hover { color: var(--fg-primary); }
  .seg-btn.active { background: var(--accent-blue-soft); color: var(--accent-blue-text); font-weight: 600; }
  .workspace { flex: 1; min-height: 0; display: flex; overflow: hidden; }
  .left-pane { width: 660px; min-width: 280px; max-width: 1100px; flex-shrink: 0; background: var(--bg-list); display: flex; flex-direction: column; min-height: 0; overflow: hidden; }
  .splitter { width: 5px; flex-shrink: 0; background: var(--border-strong); cursor: col-resize; transition: background 0.12s; }
  .splitter:hover, .splitter.dragging { background: var(--accent); }
  .filter-bar { padding: 7px 8px 6px; background: var(--bg-chrome); border-bottom: 1px solid var(--border-strong); display: flex; flex-direction: column; gap: 6px; flex-shrink: 0; }
  .filter-input-wrap { position: relative; display: flex; align-items: center; min-width: 0; flex: 1; }
  .filter-input { width: 100%; height: 29px; padding: 0 28px 0 9px; border-radius: 6px; border: 1px solid var(--border-control); background: var(--bg-code); color: var(--fg-primary); font-size: 12px; outline: none; }
  .filter-input:focus { border-color: var(--accent); }
  .filter-clear { position: absolute; right: 5px; width: 18px; height: 18px; border-radius: 4px; border: none; background: transparent; color: var(--fg-muted); cursor: pointer; display: none; align-items: center; justify-content: center; font-size: 14px; padding: 0; }
  .filter-clear:hover { color: var(--fg-primary); background: var(--bg-control); }
  .chips-row { display: flex; align-items: center; gap: 5px; flex-wrap: wrap; }
  .chip { height: 22px; padding: 0 8px; border-radius: 5px; border: 1px solid var(--border-control); background: var(--bg-control); color: var(--fg-secondary); font-size: 11px; cursor: pointer; display: inline-flex; align-items: center; gap: 4px; user-select: none; }
  .chip:hover { background: var(--bg-control-hover); }
  .chip.active { background: var(--accent-blue-soft); border-color: var(--accent-blue-border); color: var(--accent-blue-text); }
  .chip-dot { width: 5px; height: 5px; border-radius: 99px; background: var(--fg-muted); }
  .chip.active .chip-dot { background: var(--accent); }
  .sub-bar { padding: 5px 8px; background: var(--bg-chrome); border-bottom: 1px solid var(--border-strong); display: flex; align-items: center; gap: 6px; flex-shrink: 0; }
  .sub-input { width: 100%; height: 26px; padding: 0 92px 0 8px; border-radius: 5px; border: 1px solid var(--border-control); background: var(--bg-code); color: var(--fg-primary); font-size: 11.5px; outline: none; }
  .sub-input:focus { border-color: var(--accent); }
  .sub-actions { position: absolute; right: 4px; display: inline-flex; align-items: center; gap: 3px; }
  .merge-btn { height: 20px; padding: 0 6px; border-radius: 4px; border: 1px solid var(--accent-blue-border); background: var(--accent-blue-soft); color: var(--accent-blue-text); font-size: 10.5px; cursor: pointer; display: none; white-space: nowrap; }
  .icon-btn { height: 26px; padding: 0 8px; border-radius: 5px; border: 1px solid var(--border-control); background: var(--bg-control); color: var(--fg-secondary); font-size: 11.5px; cursor: pointer; display: inline-flex; align-items: center; gap: 4px; flex-shrink: 0; user-select: none; }
  .icon-btn:hover { background: var(--bg-control-hover); color: var(--fg-primary); }
  .icon-btn.active { background: var(--accent-blue-soft); border-color: var(--accent-blue-border); color: var(--accent-blue-text); }
  .facet-drawer { display: none; background: var(--bg-chrome); border-bottom: 1px solid var(--border-strong); padding: 8px; max-height: 196px; overflow-y: auto; flex-shrink: 0; flex-direction: column; gap: 8px; }
  .facet-drawer.open { display: flex; }
  .facet-sec-head { display: flex; align-items: center; justify-content: space-between; font-size: 11px; font-weight: 600; color: var(--fg-muted); margin-bottom: 4px; }
  .facet-pills { display: flex; flex-wrap: wrap; gap: 5px; }
  .facet-pill { display: inline-flex; align-items: center; height: 22px; border-radius: 5px; border: 1px solid var(--border-control); background: var(--bg-control); color: var(--fg-secondary); font-size: 11px; overflow: hidden; }
  .facet-pill.active { background: var(--accent-blue-soft); border-color: var(--accent-blue-border); color: var(--accent-blue-text); }
  .facet-pill.muted { background: var(--err-bg); border-color: var(--err-fg); color: var(--err-fg); text-decoration: line-through; }
  .facet-main { height: 100%; padding: 0 7px; border: none; background: transparent; color: inherit; font-size: 11px; cursor: pointer; display: inline-flex; align-items: center; gap: 4px; max-width: 220px; }
  .facet-main:hover { background: rgba(148, 163, 184, 0.12); }
  .facet-lbl { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .facet-cnt { color: var(--fg-muted); font-size: 10.5px; }
  .facet-err { color: var(--err-fg); font-weight: 700; font-size: 10.5px; }
  .facet-mute { height: 100%; padding: 0 5px; border: none; border-left: 1px solid var(--border-control); background: transparent; color: var(--fg-muted); cursor: pointer; font-size: 12px; line-height: 1; }
  .facet-mute:hover { background: var(--err-bg); color: var(--err-fg); }
  .table-scroll { flex: 1; min-height: 0; overflow: auto; position: relative; }
  table.flow-table { width: 100%; border-collapse: separate; border-spacing: 0; table-layout: fixed; }
  .flow-table thead th { position: sticky; top: 0; z-index: 3; height: 28px; padding: 0 6px; background: var(--bg-list-header); border-bottom: 1px solid var(--border-strong); color: var(--fg-muted); font-size: 11px; font-weight: 600; text-align: left; white-space: nowrap; cursor: pointer; user-select: none; overflow: hidden; text-overflow: ellipsis; }
  .flow-table thead th:hover { color: var(--fg-primary); }
  .flow-table thead th.sticky-col { z-index: 5; background: var(--bg-list-header); }
  .flow-table thead th.num, .flow-table tbody td.num { text-align: right; }
  .flow-table tbody tr { height: 29px; cursor: pointer; user-select: none; background: var(--bg-row-odd); }
  .flow-table tbody tr:nth-child(even) { background: var(--bg-row-even); }
  .flow-table tbody tr:hover { background: var(--bg-row-hover); }
  .flow-table tbody tr.selected { background: var(--bg-row-selected); }
  .flow-table tbody td { padding: 0 6px; height: 29px; border-bottom: 1px solid var(--border-subtle); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; background: inherit; vertical-align: middle; }
  .flow-table tbody td.sticky-col { position: sticky; z-index: 2; background: inherit; }
  .flow-table .sticky-edge { border-right: 1px solid var(--border-subtle); }
  .flow-table tbody tr.selected td.lead-cell { box-shadow: inset 3px 0 0 var(--accent); }
  .flow-table tbody tr.baseline:not(.selected) td.lead-cell { box-shadow: inset 3px 0 0 var(--err-fg); }
  .flow-table tbody tr.baseline td.method-cell .base-bar { display: inline-block; }
  .base-bar { display: none; width: 3px; height: 14px; border-radius: 2px; background: var(--err-fg); flex-shrink: 0; }
  .method-wrap { display: inline-flex; align-items: center; gap: 4px; max-width: 100%; }
  .pin-slot { width: 7px; height: 7px; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
  .pin-dot { width: 6px; height: 6px; border-radius: 99px; background: var(--accent); }
  .m-badge { padding: 1px 5px; border-radius: 4px; font-size: 10.5px; font-weight: 700; line-height: 1.35; background: var(--bg-control); color: var(--fg-secondary); display: inline-block; }
  .m-GET { color: var(--m-get-fg); background: var(--m-get-bg); }
  .m-POST { color: var(--m-post-fg); background: var(--m-post-bg); }
  .m-PUT, .m-PATCH { color: var(--m-put-fg); background: var(--m-put-bg); }
  .m-DELETE { color: var(--m-del-fg); background: var(--m-del-bg); }
  .m-CONNECT { color: var(--m-con-fg); background: var(--m-con-bg); }
  .relay-tag { padding: 0 5px; border-radius: 4px; font-size: 10px; background: var(--bg-control); color: var(--fg-muted); border: 1px solid var(--border-control); margin-right: 4px; }
  .row-note { color: var(--accent-blue-text); font-size: 11px; margin-left: 4px; }
  .s-ok { color: var(--ok-fg) !important; font-weight: 600; }
  .s-warn { color: var(--warn-fg) !important; font-weight: 600; }
  .s-err { color: var(--err-fg) !important; font-weight: 600; }
  .slow { color: var(--warn-fg) !important; font-weight: 600; }
  .muted-cell { color: var(--fg-muted); }
  .path-cell { color: var(--fg-secondary); }
  .path-cell.failed { color: var(--err-fg); }
  .right-pane { flex: 1; min-width: 340px; background: var(--bg-canvas); overflow-y: auto; padding: 10px; display: flex; flex-direction: column; gap: 10px; }
  .empty-state { margin: auto; color: var(--fg-muted); font-size: 12.5px; text-align: center; padding: 28px 16px; }
  .card { background: var(--bg-card); border: 1px solid var(--border-strong); border-radius: 10px; box-shadow: var(--shadow-card); overflow: hidden; flex-shrink: 0; }
  .summary-card { position: sticky; top: 0; z-index: 6; padding: 10px 12px; display: flex; flex-direction: column; gap: 8px; background: var(--bg-card-glass); border-color: var(--border-material); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); }
  .summary-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
  .summary-badges { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
  .s-badge { padding: 2px 7px; border-radius: 4px; font-size: 11px; font-weight: 700; }
  .s-badge.info { color: var(--accent-blue-text); background: var(--accent-blue-soft); }
  .s-badge.ok { color: var(--ok-fg); background: var(--ok-bg); }
  .s-badge.warn { color: var(--warn-fg); background: var(--warn-bg); }
  .s-badge.err { color: var(--err-fg); background: var(--err-bg); }
  .proto-badge { padding: 2px 7px; border-radius: 4px; font-size: 11px; background: var(--bg-control); color: var(--fg-secondary); }
  .gql-badge { padding: 2px 7px; border-radius: 4px; font-size: 11px; background: var(--m-con-bg); color: var(--m-con-fg); font-weight: 600; }
  .rule-badge { padding: 2px 7px; border-radius: 4px; font-size: 11px; background: var(--accent-blue-soft); color: var(--accent-blue-text); border: 1px solid var(--accent-blue-border); }
  .url-box { padding: 7px 9px; border-radius: 6px; background: var(--bg-code); border: 1px solid var(--border-subtle); color: var(--fg-primary); font-size: 12px; word-break: break-all; line-height: 1.45; }
  .note-box { padding: 5px 9px; border-radius: 6px; background: var(--accent-blue-soft); border: 1px solid var(--accent-blue-border); color: var(--accent-blue-text); font-size: 12px; }
  .err-box { padding: 6px 9px; border-radius: 6px; background: var(--err-bg); color: var(--err-fg); font-size: 12px; }
  .meta-grid { display: flex; flex-wrap: wrap; gap: 6px 14px; color: var(--fg-muted); font-size: 11.5px; }
  .meta-item b { color: var(--fg-secondary); font-weight: 600; }
  .timing-box { padding: 8px 10px; border-radius: 6px; background: var(--bg-code); border: 1px solid var(--border-subtle); display: flex; flex-direction: column; gap: 6px; }
  .timing-meta { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; font-size: 11px; color: var(--fg-secondary); }
  .timing-bar { height: 7px; border-radius: 99px; background: var(--bg-control); overflow: hidden; display: flex; width: 100%; }
  .timing-seg { height: 100%; min-width: 2px; }
  .timing-legend { display: flex; flex-wrap: wrap; gap: 6px 12px; font-size: 11px; color: var(--fg-muted); }
  .t-dot { width: 7px; height: 7px; border-radius: 99px; display: inline-block; margin-right: 4px; }
  .stats-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px; }
  .stat-tile { padding: 8px 10px; border-radius: 6px; background: var(--bg-code); border: 1px solid var(--border-subtle); }
  .stat-lbl { font-size: 11px; color: var(--fg-muted); }
  .stat-val { font-size: 16px; font-weight: 700; color: var(--fg-primary); margin-top: 2px; }
  .stat-sub { font-size: 11px; color: var(--fg-muted); margin-top: 2px; }
  .slowest-row { padding: 7px 10px; border-radius: 6px; background: var(--bg-code); border: 1px solid var(--border-control); display: flex; align-items: center; justify-content: space-between; gap: 8px; cursor: pointer; font-size: 12px; }
  .slowest-row:hover { background: var(--bg-row-hover); border-color: var(--accent); }
  .card-head { min-height: 34px; padding: 4px 10px; display: flex; align-items: center; justify-content: space-between; gap: 8px; cursor: pointer; user-select: none; background: var(--bg-card); flex-wrap: wrap; }
  .card-head:hover { background: var(--bg-row-hover); }
  .card-title-wrap { display: flex; align-items: center; gap: 6px; min-width: 0; }
  .card-arrow { font-size: 10px; color: var(--fg-muted); width: 12px; display: inline-block; transition: transform 0.12s; }
  .card.folded .card-arrow { transform: rotate(-90deg); }
  .card.folded .card-body { display: none; }
  .card-title { font-size: 12px; font-weight: 600; color: var(--fg-primary); white-space: nowrap; }
  .count-badge { padding: 0 6px; height: 18px; border-radius: 99px; background: var(--bg-control); color: var(--fg-muted); font-size: 11px; font-weight: 600; display: inline-flex; align-items: center; }
  .card-actions { display: flex; align-items: center; gap: 5px; flex-wrap: wrap; }
  .mini-input { height: 22px; width: 132px; padding: 0 6px; border-radius: 4px; border: 1px solid var(--border-control); background: var(--bg-code); color: var(--fg-primary); font-size: 11px; outline: none; }
  .mini-input:focus { border-color: var(--accent); }
  .mini-btn { height: 22px; padding: 0 8px; border-radius: 5px; border: 1px solid var(--border-control); background: var(--bg-control); color: var(--fg-secondary); font-size: 11px; cursor: pointer; display: inline-flex; align-items: center; gap: 4px; white-space: nowrap; }
  .mini-btn:hover { background: var(--bg-control-hover); color: var(--fg-primary); }
  .mini-btn.active { background: var(--accent-blue-soft); border-color: var(--accent-blue-border); color: var(--accent-blue-text); }
  .mini-btn.primary { background: var(--accent); border-color: var(--accent); color: #fff; font-weight: 600; }
  .mini-btn.primary:hover { filter: brightness(1.08); }
  .card-body { border-top: 1px solid var(--border-strong); }
  .body-note { padding: 5px 12px; font-size: 11.5px; color: var(--warn-fg); background: var(--warn-bg); border-bottom: 1px solid var(--border-subtle); }
  .kv-row { display: grid; grid-template-columns: 180px minmax(0, 1fr); gap: 10px; padding: 6px 12px; font-size: 12px; line-height: 1.45; border-top: 1px solid var(--border-subtle); }
  .kv-row:first-child { border-top: none; }
  .kv-key { color: var(--fg-muted); word-break: break-all; font-weight: 500; }
  .kv-val { color: var(--fg-primary); word-break: break-all; white-space: pre-wrap; min-width: 0; }
  .kv-hint { margin-top: 3px; padding: 3px 7px; border-radius: 4px; background: var(--bg-code); border: 1px solid var(--border-control); color: var(--accent-blue-text); font-size: 11px; white-space: pre-wrap; word-break: break-all; }
  .code-viewer { max-height: 260px; overflow: auto; background: var(--bg-code); font-size: 12px; line-height: 1.5; }
  .code-viewer.expanded { max-height: 640px; }
  .code-viewer.hex-dump { font-size: 11px; line-height: 1.45; }
  .code-viewer.hex-dump .code-line { padding: 0 8px; }
  .code-viewer.hex-dump .ln { width: 34px; padding-right: 8px; }
  .code-line { display: flex; padding: 0 10px; min-width: max-content; }
  .code-line:hover { background: var(--bg-row-hover); }
  .ln { width: 46px; flex-shrink: 0; color: var(--fg-muted); user-select: none; padding-right: 10px; text-align: right; opacity: 0.75; }
  .lc { white-space: pre; color: var(--fg-secondary); }
  mark.hl { background: var(--warn-bg); color: var(--warn-fg); border-radius: 2px; padding: 0 1px; }
  .img-preview-wrap { padding: 12px; background: var(--bg-code); display: flex; flex-direction: column; align-items: flex-start; gap: 8px; }
  .img-checker { padding: 8px; border-radius: 6px; border: 1px solid var(--border-control); background-image: linear-gradient(45deg, rgba(148,163,184,0.12) 25%, transparent 25%), linear-gradient(-45deg, rgba(148,163,184,0.12) 25%, transparent 25%), linear-gradient(45deg, transparent 75%, rgba(148,163,184,0.12) 75%), linear-gradient(-45deg, transparent 75%, rgba(148,163,184,0.12) 75%); background-size: 16px 16px; background-position: 0 0, 0 8px, 8px -8px, -8px 0; }
  .img-checker img { display: block; max-width: 200px; max-height: 200px; width: auto; height: auto; }
  .html-preview-frame { width: 100%; height: 280px; border: none; background: #ffffff; display: block; }
  .md-preview { padding: 12px 14px; background: var(--bg-code); color: var(--fg-primary); font-size: 13px; line-height: 1.6; max-height: 320px; overflow: auto; }
  .md-preview h1, .md-preview h2, .md-preview h3 { margin: 8px 0 6px; line-height: 1.3; }
  .md-preview pre { padding: 8px 10px; border-radius: 6px; background: var(--bg-card); border: 1px solid var(--border-strong); overflow-x: auto; }
  .md-preview code { padding: 1px 4px; border-radius: 4px; background: var(--bg-control); font-size: 12px; }
  .diff-viewer { max-height: 340px; overflow: auto; background: var(--bg-code); font-size: 12px; line-height: 1.45; }
  .diff-line { display: flex; padding: 1px 10px; white-space: pre; min-width: max-content; }
  .diff-line.del { background: var(--diff-del-bg); color: var(--diff-del-fg); }
  .diff-line.add { background: var(--diff-add-bg); color: var(--diff-add-fg); }
  .diff-line.ctx { color: var(--fg-muted); }
  .diff-sign { width: 18px; flex-shrink: 0; user-select: none; font-weight: 700; }
  .msg-list { max-height: 320px; overflow-y: auto; }
  .msg-row { display: flex; align-items: flex-start; gap: 8px; padding: 6px 10px; border-top: 1px solid var(--border-subtle); font-size: 12px; }
  .msg-row:first-child { border-top: none; }
  .msg-dir { padding: 1px 6px; border-radius: 4px; font-size: 10.5px; font-weight: 700; flex-shrink: 0; }
  .msg-dir.up { background: var(--m-get-bg); color: var(--m-get-fg); }
  .msg-dir.down { background: var(--m-post-bg); color: var(--m-post-fg); }
  .msg-kind { padding: 1px 5px; border-radius: 4px; font-size: 10.5px; background: var(--bg-control); color: var(--fg-muted); flex-shrink: 0; }
  .msg-text { flex: 1; min-width: 0; white-space: pre-wrap; word-break: break-all; color: var(--fg-primary); }
  .pop-menu { position: fixed; z-index: 60; min-width: 196px; max-width: 280px; max-height: calc(100vh - 24px); overflow-y: auto; background: var(--bg-card-glass); border: 1px solid var(--border-material); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); border-radius: 10px; box-shadow: var(--shadow-pop); padding: 4px; display: none; }
  .pop-menu.open { display: block; }
  .menu-sec { padding: 4px 8px 2px; font-size: 10.5px; font-weight: 600; color: var(--fg-muted); }
  .menu-sep { height: 1px; background: var(--border-strong); margin: 4px 2px; }
  .menu-item { width: 100%; min-height: 27px; padding: 3px 8px; border: none; border-radius: 5px; background: transparent; color: var(--fg-primary); font-size: 12px; text-align: left; cursor: pointer; display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .menu-item:hover:not(:disabled) { background: var(--bg-row-hover); }
  .menu-item:disabled { opacity: 0.45; cursor: not-allowed; }
  .col-row { display: flex; align-items: center; justify-content: space-between; padding: 2px 6px; border-radius: 5px; font-size: 12px; }
  .col-row:hover { background: var(--bg-row-hover); }
  .col-row label { display: flex; align-items: center; gap: 6px; cursor: pointer; flex: 1; }
  .col-ord-btns { display: inline-flex; gap: 2px; }
  .col-ord-btn { width: 20px; height: 20px; border-radius: 4px; border: 1px solid var(--border-control); background: var(--bg-control); color: var(--fg-muted); font-size: 10px; cursor: pointer; padding: 0; }
  .col-ord-btn:hover:not(:disabled) { color: var(--fg-primary); background: var(--bg-control-hover); }
  .col-ord-btn:disabled { opacity: 0.35; cursor: default; }
  .modal-backdrop { position: fixed; inset: 0; z-index: 80; background: rgba(2, 6, 23, 0.62); display: none; align-items: center; justify-content: center; padding: 24px; }
  .modal-backdrop.open { display: flex; }
  .modal-box { width: min(1120px, calc(100vw - 48px)); max-height: calc(100vh - 64px); background: var(--bg-card-glass); border: 1px solid var(--border-material); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); border-radius: 12px; box-shadow: var(--shadow-pop); display: flex; flex-direction: column; overflow: hidden; }
  .modal-head { padding: 10px 14px; background: var(--bg-chrome); border-bottom: 1px solid var(--border-strong); display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-shrink: 0; flex-wrap: wrap; }
  .modal-sub { padding: 7px 14px; background: var(--bg-list-header); border-bottom: 1px solid var(--border-strong); display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-shrink: 0; flex-wrap: wrap; font-size: 12px; }
  .modal-body { flex: 1; min-height: 0; display: flex; overflow: hidden; }
  .seq-pick-list { width: 250px; flex-shrink: 0; border-right: 1px solid var(--border-strong); overflow-y: auto; padding: 6px; background: var(--bg-list); }
  .seq-pick-item { display: flex; align-items: center; gap: 6px; padding: 4px 6px; border-radius: 5px; font-size: 11.5px; cursor: pointer; }
  .seq-pick-item:hover { background: var(--bg-row-hover); }
  .seq-preview { flex: 1; min-width: 0; overflow: auto; padding: 10px 12px; background: var(--bg-canvas); display: flex; flex-direction: column; gap: 6px; }
  .wf-row, .seq-step-row, .dep-card { padding: 6px 8px; border-radius: 6px; background: var(--bg-card); border: 1px solid var(--border-subtle); cursor: pointer; display: flex; align-items: center; gap: 8px; font-size: 12px; }
  .wf-row:hover, .seq-step-row:hover, .dep-card:hover { border-color: var(--accent); background: var(--bg-row-hover); }
  .wf-track { flex: 1; min-width: 140px; height: 10px; border-radius: 99px; background: var(--bg-code); position: relative; overflow: hidden; }
  .wf-bar { position: absolute; top: 0; bottom: 0; min-width: 3px; border-radius: 99px; display: flex; overflow: hidden; }
  .toast { position: fixed; bottom: 36px; right: 16px; z-index: 100; padding: 6px 12px; border-radius: 6px; background: var(--accent); color: #fff; font-size: 12px; font-weight: 600; box-shadow: var(--shadow-pop); opacity: 0; transform: translateY(6px); pointer-events: none; transition: opacity 150ms cubic-bezier(0.22, 1, 0.36, 1), transform 150ms cubic-bezier(0.22, 1, 0.36, 1); }
  .toast.show { opacity: 1; transform: translateY(0); }
  .bottombar { height: 26px; flex-shrink: 0; background: var(--bg-chrome); border-top: 1px solid var(--border-strong); padding: 0 12px; display: flex; align-items: center; justify-content: space-between; font-size: 11.5px; color: var(--fg-muted); }
  @media (max-width: 860px) {
    .shell { height: 100dvh; }
    .topbar { height: auto; min-height: 44px; padding: 6px 10px; flex-wrap: wrap; row-gap: 6px; }
    .toolbar-right { max-width: 100%; overflow-x: auto; -webkit-overflow-scrolling: touch; }
    .workspace { flex-direction: column; }
    .left-pane { width: 100% !important; max-width: none; height: 46%; border-bottom: 1px solid var(--border-strong); }
    .splitter { display: none; }
    .right-pane { height: 54%; min-width: 0; }
    .kv-row { grid-template-columns: 120px minmax(0, 1fr); }
    .modal-backdrop { padding: 10px; }
    .modal-box { width: calc(100vw - 20px); max-height: calc(100dvh - 20px); }
    .modal-head { touch-action: none; }
    .modal-body { flex-direction: column; }
    .seq-pick-list { width: 100%; max-height: 34%; border-right: none; border-bottom: 1px solid var(--border-strong); }
    .stats-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  }
  @media (pointer: coarse) {
    .pill, .chip, .mini-btn, .icon-btn, .menu-item { min-height: 34px; }
  }
  @media (prefers-reduced-transparency: reduce) {
    :root, html[data-theme="light"] { --bg-chrome-glass: var(--bg-chrome); --bg-card-glass: var(--bg-card); --border-material: var(--border-strong); }
    .topbar, .summary-card, .pop-menu, .modal-box { backdrop-filter: none !important; -webkit-backdrop-filter: none !important; }
  }
  @media (prefers-contrast: more) {
    :root { --border-strong: rgba(255, 255, 255, 0.28); --border-control: rgba(255, 255, 255, 0.34); --border-material: rgba(255, 255, 255, 0.34); --fg-muted: #d1d1d6; }
    html[data-theme="light"] { --border-strong: rgba(0, 0, 0, 0.26); --border-control: rgba(0, 0, 0, 0.32); --border-material: rgba(0, 0, 0, 0.30); --fg-muted: #3a3a3c; }
  }
  @media (prefers-reduced-motion: reduce) {
    *, *::before, *::after { transition: none !important; animation: none !important; }
  }
</style>
</head>
<body>
<div class="shell">
  <header class="topbar">
    <div class="brand">
      <span class="logo">Z</span>
      <span class="brand-name">zniff</span>
      <span class="status-dot" id="status-dot"></span>
      <span class="meta-text" id="meta"></span>
    </div>
    <div class="toolbar-right">
      <button class="pill mono" id="count-pill" type="button">0</button>
      <button class="pill" id="summary-btn" type="button"></button>
      <button class="pill" id="seq-top-btn" type="button"></button>
      <button class="pill active" id="pretty-btn" type="button"></button>
      <div class="seg-group" id="theme-seg"></div>
      <div class="seg-group" id="lang-seg"></div>
    </div>
  </header>

  <div class="workspace" id="workspace">
    <section class="left-pane" id="left-pane">
      <div class="filter-bar">
        <div class="filter-input-wrap">
          <input class="filter-input" id="filter-input" type="text" autocomplete="off" spellcheck="false">
          <button class="filter-clear" id="filter-clear" type="button">×</button>
        </div>
        <div class="chips-row" id="chips-row"></div>
      </div>
      <div class="sub-bar">
        <div class="filter-input-wrap">
          <input class="sub-input" id="sub-filter-input" type="text" autocomplete="off" spellcheck="false">
          <div class="sub-actions">
            <button class="merge-btn" id="merge-sub-btn" type="button"></button>
            <button class="filter-clear" id="sub-filter-clear" type="button" style="position:static">×</button>
          </div>
        </div>
        <button class="icon-btn" id="facet-btn" type="button"></button>
        <button class="icon-btn" id="col-btn" type="button"></button>
      </div>
      <div class="facet-drawer" id="facet-drawer"></div>
      <div class="table-scroll" id="table-scroll">
        <table class="flow-table" id="flow-table">
          <colgroup id="table-colgroup"></colgroup>
          <thead id="table-head"></thead>
          <tbody id="table-body"></tbody>
        </table>
      </div>
    </section>
    <div class="splitter" id="splitter"></div>
    <section class="right-pane" id="right-pane"></section>
  </div>

  <footer class="bottombar">
    <span id="footer-left"></span>
    <span id="footer-right"></span>
  </footer>
</div>

<div class="pop-menu" id="col-menu"></div>
<div class="pop-menu" id="ctx-menu"></div>
<div class="pop-menu" id="more-menu"></div>
<div class="modal-backdrop" id="seq-modal">
  <div class="modal-box" id="seq-modal-box"></div>
</div>
<div class="toast" id="toast"></div>

<script>
const RAW_LIVE = "__ZNIFF_LIVE__";
const LIVE = RAW_LIVE
  ? ((typeof location !== "undefined" && location.pathname && /\/s\/[0-9a-fA-F-]{36}\/?$/.test(location.pathname))
      ? `${location.pathname.replace(/\/+$/, "")}/flows.json`
      : RAW_LIVE)
  : "";
const DEFAULT_ZH = __ZNIFF_ZH_BOOL__;
const INITIAL = __ZNIFF_INITIAL_JSON__;
const FIXED_DEF = [
  { key: "id", zh: "序号", en: "ID", width: 44, defOn: true, num: false },
  { key: "method", zh: "方法", en: "Method", width: 78, defOn: true, num: false },
  { key: "path", zh: "路径", en: "Path", width: 220, defOn: true, num: false, flex: true },
];
const SCROLL_DEF = [
  { key: "status", zh: "状态", en: "Status", width: 52, defOn: true, num: false },
  { key: "gap", zh: "间隔", en: "Gap", width: 66, defOn: true, num: true },
  { key: "elapsed", zh: "耗时", en: "Time", width: 68, defOn: true, num: true },
  { key: "size", zh: "大小", en: "Size", width: 66, defOn: true, num: true },
  { key: "protocol", zh: "协议", en: "Proto", width: 80, defOn: false, num: false },
  { key: "host", zh: "主机", en: "Host", width: 156, defOn: false, num: false },
  { key: "client_ip", zh: "来源 IP", en: "Client IP", width: 156, defOn: false, num: false },
];
const ALL_COL_MAP = Object.fromEntries(FIXED_DEF.concat(SCROLL_DEF).map(c => [c.key, c]));

function safeGetLS(k) { try { return localStorage.getItem(k); } catch (_) { return null; } }
function safeSetLS(k, v) { try { localStorage.setItem(k, v); } catch (_) {} }

function defaultColPrefs() {
  const vis = {};
  FIXED_DEF.concat(SCROLL_DEF).forEach(c => { vis[c.key] = c.defOn; });
  return {
    fixedOrder: FIXED_DEF.map(c => c.key),
    scrollOrder: SCROLL_DEF.map(c => c.key),
    vis,
    showFullUrl: false,
    ellipsize: "middle",
  };
}

function loadColPrefs() {
  const base = defaultColPrefs();
  const raw = safeGetLS("zniff_share_cols_v2");
  if (!raw) return base;
  try {
    const p = JSON.parse(raw);
    if (Array.isArray(p.fixedOrder)) {
      const valid = p.fixedOrder.filter(k => FIXED_DEF.some(c => c.key === k));
      FIXED_DEF.forEach(c => { if (!valid.includes(c.key)) valid.push(c.key); });
      base.fixedOrder = valid;
    }
    if (Array.isArray(p.scrollOrder)) {
      const valid = p.scrollOrder.filter(k => SCROLL_DEF.some(c => c.key === k));
      SCROLL_DEF.forEach(c => { if (!valid.includes(c.key)) valid.push(c.key); });
      base.scrollOrder = valid;
    }
    if (p.vis && typeof p.vis === "object") {
      Object.keys(base.vis).forEach(k => { if (typeof p.vis[k] === "boolean") base.vis[k] = p.vis[k]; });
    }
    if (typeof p.showFullUrl === "boolean") base.showFullUrl = p.showFullUrl;
    if (["head", "middle", "tail"].includes(p.ellipsize)) base.ellipsize = p.ellipsize;
  } catch (_) {}
  return base;
}

function parseInitialHashFlowId() {
  const m = String(location.hash || "").match(/^#flow=(\d+)$/);
  if (!m) return null;
  const id = Number(m[1]);
  const flows = (INITIAL && Array.isArray(INITIAL.flows)) ? INITIAL.flows : [];
  return flows.some(f => f.id === id) ? id : null;
}

const savedLang = safeGetLS("zniff_share_lang");
const savedTheme = safeGetLS("zniff_share_theme");

let state = {
  data: INITIAL || { flows: [] },
  ended: false,
  zh: savedLang === "zh" ? true : (savedLang === "en" ? false : DEFAULT_ZH),
  themePref: ["system", "dark", "light"].includes(savedTheme) ? savedTheme : "system",
  cols: loadColPrefs(),
  filter: "",
  listFilter: "",
  facetOpen: false,
  sortCol: null,
  sortDir: 0,
  selectedId: parseInitialHashFlowId(),
  baselineId: null,
  localPins: new Map(),
  pretty: true,
  folded: {},
  reqBodySearch: "",
  resBodySearch: "",
  reqPreview: false,
  resPreview: false,
  reqExpanded: false,
  resExpanded: false,
  diffChangesOnly: false,
  msgDir: "all",
  msgKind: "all",
  msgSearch: "",
  hexCols: 16,
  seqOpen: false,
  seqTab: "waterfall",
  seqMermaidKind: "sequence",
  seqIncludeRes: true,
  seqIncludeQuery: false,
  seqChecked: new Set(),
};

function tr(zh, en) { return state.zh ? zh : en; }

function applyTheme() {
  let eff = state.themePref;
  if (eff === "system") {
    eff = (window.matchMedia && window.matchMedia("(prefers-color-scheme: light)").matches) ? "light" : "dark";
  }
  document.documentElement.setAttribute("data-theme", eff);
  document.documentElement.setAttribute("lang", state.zh ? "zh-CN" : "en");
}
applyTheme();
if (window.matchMedia) {
  const mq = window.matchMedia("(prefers-color-scheme: light)");
  if (mq.addEventListener) mq.addEventListener("change", () => { if (state.themePref === "system") applyTheme(); });
}

function esc(text) {
  return String(text ?? "").replace(/[&<>"']/g, ch => ({"&":"&amp;","<":"&lt;",">":"&gt;","\"":"&quot;","'":"&#39;"}[ch]));
}

function showToast(msg) {
  const el = document.getElementById("toast");
  if (!el) return;
  el.textContent = msg;
  el.classList.add("show");
  clearTimeout(showToast._t);
  showToast._t = setTimeout(() => el.classList.remove("show"), 1400);
}

function copyFallback(str) {
  const ta = document.createElement("textarea");
  ta.value = str;
  ta.setAttribute("readonly", "");
  ta.style.position = "fixed";
  ta.style.left = "-9999px";
  ta.style.opacity = "0";
  document.body.appendChild(ta);
  ta.select();
  let ok = false;
  try { ok = document.execCommand("copy"); } catch (_) {}
  document.body.removeChild(ta);
  return ok;
}

async function copyRawText(text, btn) {
  const str = String(text ?? "");
  let copied = false;
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try {
      await navigator.clipboard.writeText(str);
      copied = true;
    } catch (_) {}
  }
  if (!copied) copied = copyFallback(str);
  if (copied) {
    if (btn) {
      const prev = btn.textContent;
      btn.textContent = tr("已复制", "Copied");
      setTimeout(() => { btn.textContent = prev; }, 900);
    } else {
      showToast(tr("已复制到剪贴板", "Copied to clipboard"));
    }
  } else {
    showToast(tr("复制失败", "Copy failed"));
  }
}

function localizeError(err) {
  const s = String(err || "");
  if (!s) return "";
  const map = [
    ["断点丢弃", "Dropped at breakpoint"],
    ["连接被拒绝", "Connection refused"],
    ["连接超时", "Connection timed out"],
    ["DNS 解析失败", "DNS lookup failed"],
    ["TLS 握手失败", "TLS handshake failed"],
    ["客户端断开", "Client disconnected"],
    ["源站关闭连接", "Origin closed connection"],
  ];
  for (const [zh, en] of map) {
    if (state.zh && s.includes(en)) return s.replace(en, zh);
    if (!state.zh && s.includes(zh)) return s.replace(zh, en);
  }
  return s;
}

function formatBytes(b) {
  const n = Number(b || 0);
  if (n < 1024) return n + " B";
  if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
  return (n / (1024 * 1024)).toFixed(2) + " MB";
}

function formatGapMs(ms) {
  if (!Number.isFinite(ms) || ms <= 0) return "0 ms";
  if (ms < 1000) return Math.round(ms) + " ms";
  if (ms < 60000) return (ms / 1000).toFixed(2) + " s";
  return (ms / 60000).toFixed(1) + " m";
}

function ellipsizeText(text, maxLen, mode) {
  const s = String(text || "");
  if (s.length <= maxLen) return s;
  if (mode === "head") return "…" + s.slice(-(maxLen - 1));
  if (mode === "tail") return s.slice(0, maxLen - 1) + "…";
  const half = Math.max(4, Math.floor((maxLen - 1) / 2));
  return s.slice(0, half) + "…" + s.slice(-(maxLen - 1 - half));
}

function isPinned(flow) {
  if (state.localPins.has(flow.id)) return state.localPins.get(flow.id);
  return !!flow.pinned;
}

function togglePin(flow) {
  state.localPins.set(flow.id, !isPinned(flow));
  renderAll();
}

function isSlow(flow) {
  return !!flow.slow || (flow.total_ms != null && Number(flow.total_ms) >= 1000);
}

function relayShort(src) {
  return String(src || "").replace(/[^0-9a-fA-F]/g, "").slice(0, 8);
}

function flowClientIp(flow) {
  if (flow.client_ip) return flow.client_ip;
  if (flow.relay_source) return (state.zh ? "中继 " : "Relay ") + relayShort(flow.relay_source);
  return "";
}

function extractAppFacet(flow) {
  const raw = flowClientIp(flow).trim();
  if (!raw || raw === "—") return null;
  let label = raw;
  if (raw.endsWith(")")) {
    const idx = raw.lastIndexOf("(");
    if (idx >= 0) {
      const inner = raw.slice(idx + 1, -1).trim();
      if (inner) label = inner;
    }
  }
  const token = label.split(/\s+/).filter(Boolean).join("_");
  return token ? { label, token } : null;
}

function statusClass(flow) {
  const failed = !!flow.error && flow.status == null;
  if (failed || (flow.status != null && flow.status >= 400)) return "s-err";
  if (flow.status != null && flow.status >= 300) return "s-warn";
  if (flow.status != null && flow.status >= 100) return "s-ok";
  return "muted-cell";
}

function statusBadgeClass(flow) {
  const failed = !!flow.error && flow.status == null;
  if (failed || (flow.status != null && flow.status >= 400)) return "s-badge err";
  if (flow.status != null && flow.status >= 300) return "s-badge warn";
  if (flow.status != null && flow.status >= 200) return "s-badge ok";
  if (flow.status != null && flow.status >= 100) return "s-badge info";
  return "proto-badge";
}

function extractGraphqlOps(flow) {
  const ops = [];
  if (flow.graphql_op) {
    String(flow.graphql_op).split(",").map(s => s.trim().toLowerCase()).filter(Boolean).forEach(op => {
      if (!ops.includes(op)) ops.push(op);
    });
  }
  const addFromQuery = (q) => {
    const cleaned = String(q || "").replace(/#[^\r\n]*/g, " ").trim();
    if (!cleaned) return;
    const m = cleaned.match(/^(?:query|mutation|subscription)\b\s*([_A-Za-z][_0-9A-Za-z]*)?/);
    if (m) {
      const name = (m[1] || "anonymous").toLowerCase();
      if (!ops.includes(name)) ops.push(name);
      return;
    }
    if (cleaned.startsWith("{") && !ops.includes("anonymous")) ops.push("anonymous");
  };
  const addFromObj = (obj) => {
    if (!obj || typeof obj !== "object") return;
    if (typeof obj.operationName === "string" && obj.operationName.trim()) {
      const name = obj.operationName.trim().toLowerCase();
      if (!ops.includes(name)) ops.push(name);
      return;
    }
    if (typeof obj.query === "string") addFromQuery(obj.query);
  };
  const raw = (flow.request_body || "").trim();
  if (raw.startsWith("{") || raw.startsWith("[")) {
    try {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) parsed.forEach(addFromObj);
      else addFromObj(parsed);
    } catch (_) {
      if (raw.startsWith("{")) addFromQuery(raw);
    }
  } else if (raw && (flow.request_body_kind === "graphql" || String(flow.path || "").toLowerCase().includes("graphql"))) {
    addFromQuery(raw);
  }
  if (!ops.length && Array.isArray(flow.query)) {
    const opPair = flow.query.find(p => String(p[0]).toLowerCase() === "operationname");
    const qPair = flow.query.find(p => String(p[0]).toLowerCase() === "query");
    if (opPair && String(opPair[1]).trim()) ops.push(String(opPair[1]).trim().toLowerCase());
    else if (qPair) addFromQuery(qPair[1]);
  }
  return ops;
}

function graphqlDisplayLabel(flow) {
  if (flow.graphql_op) return flow.graphql_op;
  const ops = extractGraphqlOps(flow);
  return ops.length ? ops.join(", ") : "";
}

function matchWildcard(pat, val) {
  if (!pat.includes("*")) return val === pat;
  const parts = pat.split("*");
  let pos = 0;
  for (let i = 0; i < parts.length; i++) {
    const seg = parts[i];
    if (!seg) continue;
    const idx = val.indexOf(seg, pos);
    if (idx < 0) return false;
    if (i === 0 && !pat.startsWith("*") && idx !== 0) return false;
    pos = idx + seg.length;
  }
  return pat.endsWith("*") || val.endsWith(parts[parts.length - 1]);
}

function matchHostTerm(host, pat) {
  if (!pat) return true;
  if (pat.startsWith("*.")) {
    const bare = pat.slice(2);
    return host === bare || host.endsWith("." + bare);
  }
  if (pat.includes("*")) return matchWildcard(pat, host);
  return host.includes(pat);
}

function unquoteHeaderPart(s) {
  return s.length >= 2 && s.startsWith("\"") && s.endsWith("\"") ? s.slice(1, -1) : s;
}

function isHeaderNameToken(s) {
  return /^[a-z0-9_-]+$/i.test(s) && /[a-z]/i.test(s);
}

function matchHeaderTerm(allH, raw) {
  const k = unquoteHeaderPart(String(raw || "").trim());
  if (!k) return false;
  const splitPair = (sep, rejectSlash) => {
    const idx = k.indexOf(sep);
    if (idx <= 0) return null;
    const name = unquoteHeaderPart(k.slice(0, idx).trim());
    const val = unquoteHeaderPart(k.slice(idx + 1).trim());
    if (!isHeaderNameToken(name) || (rejectSlash && val.startsWith("//"))) return null;
    return [name, val];
  };
  const pair = splitPair("=", false) || splitPair(":", true);
  if (pair) {
    const [name, val] = pair;
    return allH.some(h => {
      const hn = String(h[0] || "").toLowerCase();
      const hv = String(h[1] || "").toLowerCase();
      return hn === name && (!val || hv.includes(val));
    });
  }
  return allH.some(h => {
    const hn = String(h[0] || "").toLowerCase();
    const hv = String(h[1] || "").toLowerCase();
    return hn.includes(k) || hv.includes(k);
  });
}

function evalSingleToken(flow, rawTok, ctx) {
  const { host, path, comment, method, failed, ct, clientIp, gqlLabel } = ctx;
  let neg = false;
  let tok = rawTok;
  if (tok.startsWith("-") && tok.length > 1) {
    neg = true;
    tok = tok.slice(1);
  }
  const apply = (matched) => neg ? !matched : matched;

  if (tok === "pin:") return apply(isPinned(flow));
  if (tok === "slow:") return apply(isSlow(flow));
  if (tok.startsWith("mute:")) {
    const ex = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!ex.length) return true;
    const hit = ex.some(p => matchHostTerm(host, p));
    return neg ? hit : !hit;
  }
  if (tok.startsWith("host:") || tok.startsWith("domain:")) {
    const terms = tok.replace(/^(host|domain):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => matchHostTerm(host, p)));
  }
  if (tok.startsWith("path:")) {
    const terms = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => path.includes(p) || path.startsWith(p) || path.replace(/^\//, "").startsWith(p)));
  }
  if (tok.startsWith("ip:") || tok.startsWith("client:") || tok.startsWith("app:") || tok.startsWith("proc:")) {
    const terms = tok.replace(/^(ip|client|app|proc):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return apply(!!clientIp);
    const normIp = clientIp.replace(/\s+/g, "_");
    return apply(terms.some(p => clientIp.includes(p) || normIp.includes(p) || clientIp.includes(p.replace(/_/g, " "))));
  }
  if (tok.startsWith("method:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => p.toUpperCase() === method));
  }
  if (tok.startsWith("status:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    return apply(terms.some(p => {
      if (["fail", "failed", "err", "error", "失败"].includes(p)) return failed;
      if (/^[1-5]xx$/.test(p)) return flow.status != null && Math.floor(flow.status / 100) === Number(p[0]);
      return /^\d{3}$/.test(p) && flow.status === Number(p);
    }));
  }
  if (tok.startsWith("type:") || tok.startsWith("ct:")) {
    const terms = tok.replace(/^(type|ct):/, "").split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    const proto = String(flow.protocol || "").toLowerCase();
    const kinds = (flow.request_body_kind || "") + " " + (flow.response_body_kind || "");
    return apply(terms.some(k => {
      if (k === "ws" || k === "websocket") return proto.includes("websocket");
      if (k === "gql" || k === "graphql") return kinds.includes("graphql") || extractGraphqlOps(flow).length > 0;
      return ct.includes(k) || kinds.includes(k) || proto.includes(k);
    }));
  }
  if (tok.startsWith("header:")) {
    const terms = tok.slice(7).split(/[|,]/).filter(Boolean);
    if (!terms.length) return true;
    const allH = (flow.request_headers || []).concat(flow.response_headers || []);
    return apply(terms.some(k => matchHeaderTerm(allH, k)));
  }
  if (tok.startsWith("note:") || tok.startsWith("comment:")) {
    const val = tok.replace(/^(note|comment):/, "");
    if (!val) return apply(comment.length > 0);
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(k => comment.includes(k)));
  }
  if (tok.startsWith("repeat:")) {
    const val = tok.slice(7).trim();
    if (!val) return apply(comment.includes("repeat:"));
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(k => comment.includes("repeat:" + k) || String(flow.id) === k));
  }
  if (tok.startsWith("op:") || tok.startsWith("gql:") || tok.startsWith("operation:")) {
    const val = tok.replace(/^(op|gql|operation):/, "");
    const ops = extractGraphqlOps(flow);
    if (!val) return apply(ops.length > 0);
    const terms = val.split(/[|,]/).filter(Boolean);
    return apply(terms.some(pat => ops.some(op => matchWildcard(pat, op) || (!pat.includes("*") && op.includes(pat)))));
  }
  if (tok.startsWith("body:")) {
    const terms = tok.slice(5).split(/[|,]/).filter(Boolean);
    if (!terms.length) return apply(!!(flow.request_body || flow.response_body));
    const reqB = ((flow.request_body || "") + "\n" + (flow.request_body_pretty || "")).toLowerCase();
    const resB = ((flow.response_body || "") + "\n" + (flow.response_body_pretty || "")).toLowerCase();
    const msgs = (flow.messages || []).map(m => String(m).toLowerCase())
      .concat((flow.message_items || []).map(m => String(m.text || "").toLowerCase()));
    return apply(terms.some(k => reqB.includes(k) || resB.includes(k) || msgs.some(m => m.includes(k))));
  }

  const ors = tok.split(/[|,]/).filter(Boolean);
  if (!ors.length) return true;
  if (ors.every(p => ["get","post","put","patch","delete","head","options","connect"].includes(p))) {
    return apply(ors.some(p => p.toUpperCase() === method));
  }
  if (ors.every(p => ["fail","failed","err","error","失败"].includes(p) || /^[1-5]xx$/.test(p) || /^\d{3}$/.test(p))) {
    return apply(ors.some(p => {
      if (["fail","failed","err","error","失败"].includes(p)) return failed || (flow.status != null && flow.status >= 400);
      if (/^[1-5]xx$/.test(p)) return flow.status != null && Math.floor(flow.status / 100) === Number(p[0]);
      return flow.status === Number(p);
    }));
  }
  return apply(ors.some(p => host.includes(p) || path.includes(p) || comment.includes(p) || clientIp.includes(p) || gqlLabel.includes(p)));
}

function matchesFlow(flow, rawFilter) {
  const trimmed = String(rawFilter || "").trim().toLowerCase();
  if (!trimmed) return true;
  const tokens = trimmed.replace(/\s*\|\s*/g, "|").split(/\s+/).filter(Boolean);
  const ctx = {
    host: String(flow.host || "").toLowerCase(),
    path: String(flow.path || "").toLowerCase(),
    comment: String(flow.comment || "").toLowerCase(),
    method: String(flow.method || "").toUpperCase(),
    failed: !!flow.error && flow.status == null,
    ct: (flow.response_headers || []).concat(flow.request_headers || []).filter(h => String(h[0]).toLowerCase() === "content-type").map(h => h[1]).join(" ").toLowerCase(),
    clientIp: flowClientIp(flow).toLowerCase(),
    gqlLabel: String(flow.graphql_op || "").toLowerCase(),
  };
  for (const tok of tokens) {
    if (!evalSingleToken(flow, tok, ctx)) return false;
  }
  return true;
}

function hasToken(filter, token) {
  return String(filter || "").toLowerCase().trim().split(/\s+/).includes(token.toLowerCase());
}

function setMainFilter(next) {
  state.filter = String(next || "").trim();
  const el = document.getElementById("filter-input");
  if (el && el.value !== state.filter) el.value = state.filter;
  renderAll();
}

function toggleToken(token, aliases) {
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  const targets = new Set([token].concat(aliases || []).map(t => t.toLowerCase()));
  const next = parts.filter(p => !targets.has(p.toLowerCase()));
  if (next.length === parts.length) next.push(token);
  setMainFilter(next.join(" "));
}

function mergeSecondaryFilter() {
  const sec = state.listFilter.trim();
  if (!sec) return;
  const mainParts = state.filter.trim().split(/\s+/).filter(Boolean);
  const seen = new Set(mainParts.map(t => t.toLowerCase()));
  sec.split(/\s+/).filter(Boolean).forEach(t => {
    if (!seen.has(t.toLowerCase())) {
      seen.add(t.toLowerCase());
      mainParts.push(t);
    }
  });
  state.listFilter = "";
  const subEl = document.getElementById("sub-filter-input");
  if (subEl) subEl.value = "";
  setMainFilter(mainParts.join(" "));
}

function togglePrefixOrToken(prefix, value) {
  const lowPre = prefix.toLowerCase();
  const lowVal = value.toLowerCase();
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  const out = [];
  let foundGroup = false;
  let removed = false;
  for (const p of parts) {
    if (p.toLowerCase().startsWith(lowPre)) {
      foundGroup = true;
      const items = p.slice(prefix.length).split("|").filter(Boolean);
      const idx = items.findIndex(x => x.toLowerCase() === lowVal);
      if (idx >= 0) {
        items.splice(idx, 1);
        removed = true;
      } else {
        items.push(value);
      }
      if (items.length) out.push(prefix + items.join("|"));
    } else {
      out.push(p);
    }
  }
  if (!foundGroup && !removed) out.push(prefix + value);
  setMainFilter(out.join(" "));
}

function onlyHostFilter(host) {
  if (!host) return;
  const parts = state.filter.trim().split(/\s+/).filter(p => p && !/^(host|domain|mute):/i.test(p));
  parts.unshift("host:" + host);
  setMainFilter(parts.join(" "));
}

function shellQuote(s) { return "'" + String(s ?? "").replace(/'/g, "'\\''") + "'"; }

function buildCurl(flow) {
  const parts = ["curl -X " + shellQuote(flow.method || "GET") + " " + shellQuote(flow.url || "")];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    parts.push("-H " + shellQuote(k + ": " + v));
  }
  if (flow.request_body && !flow.request_body.startsWith("[")) {
    parts.push("--data-raw " + shellQuote(flow.request_body));
  }
  return parts.join(" \\\n  ");
}

function buildFetch(flow) {
  const hdrs = {};
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length|connection)$/i.test(k)) continue;
    hdrs[k] = v;
  }
  const opts = { method: flow.method || "GET" };
  if (Object.keys(hdrs).length) opts.headers = hdrs;
  if (flow.request_body && !["GET", "HEAD"].includes((flow.method || "").toUpperCase())) {
    opts.body = flow.request_body;
  }
  return `const res = await fetch(${JSON.stringify(flow.url || "")}, ${JSON.stringify(opts, null, 2)});\nconst text = await res.text();`;
}

function buildPythonRequests(flow) {
  const hdrs = (flow.request_headers || []).filter(([k]) => !/^(host|content-length)$/i.test(k));
  const hLines = hdrs.map(([k, v]) => `    ${JSON.stringify(k)}: ${JSON.stringify(v)},`).join("\n");
  let call = `resp = requests.request(\n    ${JSON.stringify(flow.method || "GET")},\n    ${JSON.stringify(flow.url || "")},`;
  if (hdrs.length) call += `\n    headers={\n${hLines}\n    },`;
  if (flow.request_body) call += `\n    data=${JSON.stringify(flow.request_body)},`;
  call += "\n)\nprint(resp.status_code, resp.text)";
  return "import requests\n\n" + call;
}

function buildRustReqwest(flow) {
  const m = (flow.method || "GET").toUpperCase();
  const lines = [
    "let client = reqwest::Client::new();",
    `let resp = client.request(reqwest::Method::from_bytes(b${JSON.stringify(m)})?, ${JSON.stringify(flow.url || "")})`,
  ];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    lines.push(`    .header(${JSON.stringify(k)}, ${JSON.stringify(v)})`);
  }
  if (flow.request_body) lines.push(`    .body(${JSON.stringify(flow.request_body)})`);
  lines.push("    .send()", "    .await?;");
  return lines.join("\n");
}

function buildGoHttp(flow) {
  const hasBody = !!flow.request_body;
  const bodyExpr = hasBody ? `strings.NewReader(${JSON.stringify(flow.request_body)})` : "nil";
  const lines = [
    `req, err := http.NewRequest(${JSON.stringify(flow.method || "GET")}, ${JSON.stringify(flow.url || "")}, ${bodyExpr})`,
    "if err != nil { panic(err) }",
  ];
  for (const [k, v] of (flow.request_headers || [])) {
    if (/^(host|content-length)$/i.test(k)) continue;
    lines.push(`req.Header.Set(${JSON.stringify(k)}, ${JSON.stringify(v)})`);
  }
  lines.push("resp, err := http.DefaultClient.Do(req)");
  return lines.join("\n");
}

function sampleJsonForTypes(flow) {
  for (const candidate of [flow.response_body, flow.response_body_pretty, flow.request_body]) {
    if (!candidate) continue;
    try {
      const v = JSON.parse(candidate);
      if (v && typeof v === "object") return Array.isArray(v) ? (v[0] && typeof v[0] === "object" ? v[0] : null) : v;
    } catch (_) {}
  }
  return null;
}

function tsTypeOf(v) {
  if (v === null) return "null";
  if (Array.isArray(v)) return v.length ? `${tsTypeOf(v[0])}[]` : "unknown[]";
  if (typeof v === "object") return "Record<string, unknown>";
  return typeof v;
}

function buildTsInterface(flow) {
  const obj = sampleJsonForTypes(flow);
  if (!obj) return "// No JSON object body";
  const fields = Object.entries(obj).map(([k, v]) => {
    const safeK = /^[$_a-zA-Z][$_a-zA-Z0-9]*$/.test(k) ? k : JSON.stringify(k);
    return `  ${safeK}: ${tsTypeOf(v)};`;
  });
  return `export interface RootPayload {\n${fields.join("\n")}\n}`;
}

function rustTypeOf(v) {
  if (v === null) return "Option<serde_json::Value>";
  if (typeof v === "boolean") return "bool";
  if (typeof v === "number") return Number.isInteger(v) ? "i64" : "f64";
  if (typeof v === "string") return "String";
  if (Array.isArray(v)) return v.length ? `Vec<${rustTypeOf(v[0])}>` : "Vec<serde_json::Value>";
  return "serde_json::Value";
}

const RUST_KEYWORDS = new Set([
  "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else",
  "enum", "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro",
  "match", "mod", "move", "mut", "priv", "pub", "ref", "return", "self", "Self", "static",
  "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "yield"
]);

function rustFieldIdent(key) {
  let snake = "";
  let prevLowerOrDigit = false;
  for (const ch of String(key)) {
    if (/^[a-zA-Z0-9]$/.test(ch)) {
      if (ch >= "A" && ch <= "Z") {
        if (prevLowerOrDigit && !snake.endsWith("_")) snake += "_";
        snake += ch.toLowerCase();
        prevLowerOrDigit = false;
      } else {
        snake += ch;
        prevLowerOrDigit = true;
      }
    } else {
      if (snake && !snake.endsWith("_")) snake += "_";
      prevLowerOrDigit = false;
    }
  }
  const clean = snake.replace(/^_+|_+$/g, "");
  let ident = !clean ? "field" : (/^\d/.test(clean) ? `f_${clean}` : clean);
  let renameNeeded = ident !== key;
  if (RUST_KEYWORDS.has(ident)) {
    if (ident === "self" || ident === "Self" || ident === "super" || ident === "crate") {
      return { ident: ident + "_", renameNeeded: true };
    }
    ident = `r#${ident}`;
  }
  return { ident, renameNeeded };
}

function buildRustStruct(flow) {
  const obj = sampleJsonForTypes(flow);
  if (!obj) return "// No JSON object body";
  const lines = [
    "use serde::{Deserialize, Serialize};",
    "",
    "#[derive(Debug, Clone, Serialize, Deserialize)]",
    "pub struct RootPayload {"
  ];
  const seen = new Set();
  for (const [k, v] of Object.entries(obj)) {
    let { ident, renameNeeded } = rustFieldIdent(k);
    const base = ident.replace(/^r#/, "");
    let n = 2;
    while (seen.has(ident)) {
      ident = `${base}_${n++}`;
      renameNeeded = true;
    }
    seen.add(ident);
    if (renameNeeded) lines.push(`    #[serde(rename = ${JSON.stringify(k)})]`);
    lines.push(`    pub ${ident}: ${rustTypeOf(v)},`);
  }
  lines.push("}");
  return lines.join("\n");
}

function decodeBase64Utf8(b64) {
  const norm = b64.replace(/-/g, "+").replace(/_/g, "/");
  const pad = norm + "=".repeat((4 - (norm.length % 4)) % 4);
  const bin = atob(pad);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
}

function annotateValue(rawVal) {
  const s = String(rawVal ?? "").trim();
  if (!s || s.includes("[REDACTED]")) return "";
  const tokenCandidate = s.replace(/^(Bearer|JWT)\s+/i, "").trim();
  const jwtParts = tokenCandidate.split(".");
  if (jwtParts.length === 3 && jwtParts[0].startsWith("eyJ") && jwtParts[1].length >= 4) {
    try {
      const hdr = JSON.parse(decodeBase64Utf8(jwtParts[0]));
      const pay = JSON.parse(decodeBase64Utf8(jwtParts[1]));
      let expNote = "";
      if (typeof pay.exp === "number") {
        expNote = ` · exp ${new Date(pay.exp * 1000).toISOString()}`;
      }
      return `JWT (${hdr.alg || "?"})${expNote}\n` + JSON.stringify(pay);
    } catch (_) {}
  }
  if (/^\d{10}$/.test(s)) {
    const sec = Number(s);
    if (sec >= 946684800 && sec <= 4102444800) return `Unix s → ${new Date(sec * 1000).toISOString()}`;
  }
  if (/^\d{13}$/.test(s)) {
    const ms = Number(s);
    if (ms >= 946684800000 && ms <= 4102444800000) return `Unix ms → ${new Date(ms).toISOString()}`;
  }
  if (s.length >= 16 && s.length <= 512 && s.length % 4 === 0 && /^[A-Za-z0-9+/]+={0,2}$/.test(s)) {
    try {
      const dec = decodeBase64Utf8(s);
      if (dec && dec.length >= 8 && /^[\x09\x0A\x0D\x20-\x7E\u00A0-\uFFFF]+$/.test(dec)) {
        return "Base64 → " + (dec.length > 180 ? dec.slice(0, 180) + "…" : dec);
      }
    } catch (_) {}
  }
  return "";
}
function closeAllMenus() {
  document.querySelectorAll(".pop-menu.open").forEach(el => el.classList.remove("open"));
}

function positionMenu(menuEl, x, y) {
  menuEl.style.left = "0px";
  menuEl.style.top = "0px";
  menuEl.classList.add("open");
  const rect = menuEl.getBoundingClientRect();
  const maxX = Math.max(8, window.innerWidth - rect.width - 8);
  const maxY = Math.max(8, window.innerHeight - rect.height - 8);
  menuEl.style.left = Math.max(8, Math.min(x, maxX)) + "px";
  menuEl.style.top = Math.max(8, Math.min(y, maxY)) + "px";
}

function selectFlowById(id) {
  state.selectedId = id;
  try {
    if (id == null) {
      if (location.hash.startsWith("#flow=")) history.replaceState(null, "", location.pathname + location.search);
    } else {
      history.replaceState(null, "", "#flow=" + id);
    }
  } catch (_) {}
  renderAll();
}

function countActiveFacets() {
  const parts = state.filter.trim().split(/\s+/).filter(Boolean);
  let n = 0;
  for (const p of parts) {
    const low = p.toLowerCase();
    if (/^(host|domain|mute|app|client|ip|proc):/.test(low)) {
      const val = p.slice(p.indexOf(":") + 1);
      n += val.split(/[|,]/).filter(Boolean).length || 1;
    }
  }
  return n;
}

function renderToolbar(filteredCount, totalCount, allFlows) {
  const dot = document.getElementById("status-dot");
  const meta = document.getElementById("meta");
  const countPill = document.getElementById("count-pill");
  const summaryBtn = document.getElementById("summary-btn");
  const seqTopBtn = document.getElementById("seq-top-btn");
  const prettyBtn = document.getElementById("pretty-btn");
  const themeSeg = document.getElementById("theme-seg");
  const langSeg = document.getElementById("lang-seg");

  summaryBtn.textContent = tr("统计", "Summary");
  summaryBtn.classList.toggle("active", state.selectedId == null && filteredCount > 0);
  seqTopBtn.textContent = tr("生成时序图", "Sequence");
  prettyBtn.textContent = state.pretty ? tr("美化", "Pretty") : tr("原文", "Raw");
  prettyBtn.classList.toggle("active", state.pretty);

  const themes = [
    ["system", tr("系统", "Auto")],
    ["dark", tr("深色", "Dark")],
    ["light", tr("浅色", "Light")],
  ];
  themeSeg.innerHTML = themes.map(([k, lbl]) =>
    `<button class="seg-btn${state.themePref === k ? " active" : ""}" data-theme="${k}" type="button">${esc(lbl)}</button>`
  ).join("");
  themeSeg.querySelectorAll(".seg-btn").forEach(btn => {
    btn.onclick = () => {
      state.themePref = btn.dataset.theme;
      safeSetLS("zniff_share_theme", state.themePref);
      applyTheme();
      renderAll();
    };
  });

  langSeg.innerHTML = `<button class="seg-btn${state.zh ? " active" : ""}" data-lang="zh" type="button">中文</button>`
    + `<button class="seg-btn${!state.zh ? " active" : ""}" data-lang="en" type="button">EN</button>`;
  langSeg.querySelectorAll(".seg-btn").forEach(btn => {
    btn.onclick = () => {
      state.zh = btn.dataset.lang === "zh";
      safeSetLS("zniff_share_lang", state.zh ? "zh" : "en");
      applyTheme();
      renderAll();
    };
  });

  const filterInput = document.getElementById("filter-input");
  const filterClear = document.getElementById("filter-clear");
  const subInput = document.getElementById("sub-filter-input");
  const subClear = document.getElementById("sub-filter-clear");
  const mergeBtn = document.getElementById("merge-sub-btn");
  const facetBtn = document.getElementById("facet-btn");
  const colBtn = document.getElementById("col-btn");

  filterInput.placeholder = tr(
    "过滤域名、路径、状态码、方法、type:json、body:、header:、note:、op:、app:、-词…",
    "Filter host, path, status, method, type:json, body:, header:, note:, op:, app:, -term…"
  );
  subInput.placeholder = tr("在当前结果中再次过滤…", "Filter within current results…");
  mergeBtn.textContent = tr("并入主过滤", "Merge");
  const hasSub = !!state.listFilter.trim();
  mergeBtn.style.display = hasSub ? "inline-flex" : "none";
  subClear.style.display = hasSub ? "inline-flex" : "none";
  filterClear.style.display = state.filter ? "inline-flex" : "none";

  const activeFacets = countActiveFacets();
  facetBtn.innerHTML = esc(tr("导航", "Facets")) + (activeFacets ? ` <span class="count-badge mono">${activeFacets}</span>` : "");
  facetBtn.classList.toggle("active", state.facetOpen || activeFacets > 0);
  colBtn.textContent = tr("列设置", "Columns");

  document.getElementById("footer-left").textContent = tr(
    "↑ / ↓ 切换请求 · Esc 返回统计 · Cmd/Ctrl+F 搜索 · 右键行或表头打开菜单",
    "↑ / ↓ navigate · Esc summary · Cmd/Ctrl+F search · Right-click row or header"
  );

  if (state.ended || !state.data || !state.data.flows) {
    dot.className = "status-dot ended";
    meta.textContent = tr("分享已结束或已过期", "This share has ended or expired");
    countPill.textContent = "0";
    return;
  }
  dot.className = LIVE ? "status-dot" : "status-dot snapshot";
  const parts = [LIVE ? tr("实时分享", "Live share") : tr("快照归档", "Snapshot")];
  if (LIVE && state.data.expires) {
    const when = new Date(state.data.expires * 1000);
    parts.push(tr("有效期至 ", "Expires ") + when.toLocaleTimeString());
  }
  if (state.data.redacted) parts.push(tr("已脱敏", "Redacted"));
  if (state.data.filter) parts.push(tr("分享过滤: ", "Share filter: ") + state.data.filter);
  if (state.data.omitted) parts.push(tr("已省略较早记录 ", "Omitted ") + "(" + state.data.omitted + ")");
  meta.textContent = parts.join(" · ");

  const hasAnyFilter = !!(state.filter.trim() || state.listFilter.trim());
  countPill.textContent = hasAnyFilter ? `${filteredCount} / ${totalCount}` : String(totalCount);
  countPill.title = tr("点击查看当前列表统计", "Click to view current list summary");

  const chips = [
    { token: "type:json", aliases: ["ct:json"], label: "JSON" },
    {
      token: "status:4xx|5xx|err",
      aliases: ["status:4xx,5xx,err", "4xx|5xx|err", "4xx,5xx,err"],
      label: tr("出错", "Errors"),
    },
    { token: "pin:", label: tr("星标", "Starred") },
    { token: "slow:", label: tr("慢请求", "Slow") },
  ];
  const chipsRow = document.getElementById("chips-row");
  chipsRow.innerHTML = chips.map((c, idx) => {
    const all = [c.token].concat(c.aliases || []);
    const on = all.some(t => hasToken(state.filter, t)) ? " active" : "";
    return `<button class="chip${on}" data-chip="${idx}" data-token="${esc(c.token)}" type="button"><span class="chip-dot"></span>${esc(c.label)}</button>`;
  }).join("");
  chipsRow.querySelectorAll(".chip").forEach(btn => {
    const chip = chips[Number(btn.dataset.chip)];
    btn.onclick = () => toggleToken(chip.token, chip.aliases || []);
  });

  renderFacetDrawer(allFlows);
}

function renderFacetDrawer(allFlows) {
  const drawer = document.getElementById("facet-drawer");
  drawer.classList.toggle("open", state.facetOpen);
  if (!state.facetOpen) return;

  const domainMap = new Map();
  const appMap = new Map();
  for (const f of allFlows) {
    const isErr = (!!f.error && f.status == null) || (f.status != null && f.status >= 400);
    const h = String(f.host || "").trim();
    if (h) {
      const k = h.toLowerCase();
      let e = domainMap.get(k);
      if (!e) { e = { label: h, token: h, count: 0, err: 0 }; domainMap.set(k, e); }
      e.count++;
      if (isErr) e.err++;
    }
    const app = extractAppFacet(f);
    if (app) {
      const k = app.token.toLowerCase();
      let e = appMap.get(k);
      if (!e) { e = { label: app.label, token: app.token, count: 0, err: 0 }; appMap.set(k, e); }
      e.count++;
      if (isErr) e.err++;
    }
  }
  const domains = Array.from(domainMap.values()).sort((a, b) => b.count - a.count || a.token.localeCompare(b.token)).slice(0, 24);
  const apps = Array.from(appMap.values()).sort((a, b) => b.count - a.count || a.token.localeCompare(b.token)).slice(0, 24);

  const fParts = state.filter.toLowerCase().trim().split(/\s+/).filter(Boolean);
  const isOrActive = (pre, val) => fParts.some(p => p.startsWith(pre) && p.slice(pre.length).split(/[|,]/).includes(val.toLowerCase()));

  let html = `<div><div class="facet-sec-head"><span>${esc(tr("域名", "Domains"))} (${domains.length})</span>`
    + (countActiveFacets() > 0 ? `<button class="mini-btn" id="clear-facets-btn" type="button" style="height:18px;font-size:10px">${esc(tr("清除导航筛选", "Clear"))}</button>` : "")
    + `</div><div class="facet-pills">`;
  if (!domains.length) {
    html += `<span class="muted-cell" style="font-size:11px">${esc(tr("暂无域名", "No domains"))}</span>`;
  } else {
    for (const d of domains) {
      const on = isOrActive("host:", d.token) || isOrActive("domain:", d.token);
      const muted = isOrActive("mute:", d.token);
      const cls = muted ? " muted" : (on ? " active" : "");
      html += `<span class="facet-pill${cls}">`
        + `<button class="facet-main mono" data-host="${esc(d.token)}" type="button" title="${esc(d.label)}">`
        + `<span class="facet-lbl">${esc(d.label)}</span>`
        + `<span class="facet-cnt">${d.count}</span>`
        + (d.err ? `<span class="facet-err">${d.err}!</span>` : "")
        + `</button>`
        + `<button class="facet-mute" data-mute="${esc(d.token)}" type="button" title="${esc(tr("屏蔽此域名 (mute:)", "Mute domain (mute:)"))}">×</button>`
        + `</span>`;
    }
  }
  html += `</div></div>`;

  html += `<div><div class="facet-sec-head"><span>${esc(tr("应用 / 来源", "Apps / Sources"))} (${apps.length})</span></div><div class="facet-pills">`;
  if (!apps.length) {
    html += `<span class="muted-cell" style="font-size:11px">${esc(tr("暂无来源进程信息", "No client attribution"))}</span>`;
  } else {
    for (const a of apps) {
      const on = isOrActive("app:", a.token) || isOrActive("client:", a.token);
      html += `<span class="facet-pill${on ? " active" : ""}">`
        + `<button class="facet-main mono" data-app="${esc(a.token)}" type="button">`
        + `<span class="facet-lbl">${esc(a.label)}</span>`
        + `<span class="facet-cnt">${a.count}</span>`
        + (a.err ? `<span class="facet-err">${a.err}!</span>` : "")
        + `</button></span>`;
    }
  }
  html += `</div></div>`;

  drawer.innerHTML = html;
  const clr = document.getElementById("clear-facets-btn");
  if (clr) {
    clr.onclick = () => {
      const rest = state.filter.trim().split(/\s+/).filter(p => p && !/^(host|domain|mute|app|client|ip|proc):/i.test(p));
      setMainFilter(rest.join(" "));
    };
  }
  drawer.querySelectorAll("[data-host]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("host:", btn.dataset.host);
  });
  drawer.querySelectorAll("[data-mute]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("mute:", btn.dataset.mute);
  });
  drawer.querySelectorAll("[data-app]").forEach(btn => {
    btn.onclick = () => togglePrefixOrToken("app:", btn.dataset.app);
  });
}

function saveColsAndRender() {
  safeSetLS("zniff_share_cols_v2", JSON.stringify(state.cols));
  renderAll();
}

function openColumnsMenu(x, y) {
  closeAllMenus();
  const menu = document.getElementById("col-menu");
  const renderContent = () => {
    const groupHtml = (title, arrName) => {
      const arr = state.cols[arrName];
      return `<div class="menu-sec">${esc(title)}</div>` + arr.map((k, idx) => {
        const def = ALL_COL_MAP[k];
        const checked = state.cols.vis[k] ? "checked" : "";
        return `<div class="col-row">`
          + `<label><input type="checkbox" data-col-vis="${k}" ${checked}> <span>${esc(tr(def.zh, def.en))}</span></label>`
          + `<span class="col-ord-btns">`
          + `<button class="col-ord-btn" data-grp="${arrName}" data-idx="${idx}" data-dir="-1" type="button" ${idx === 0 ? "disabled" : ""}>↑</button>`
          + `<button class="col-ord-btn" data-grp="${arrName}" data-idx="${idx}" data-dir="1" type="button" ${idx === arr.length - 1 ? "disabled" : ""}>↓</button>`
          + `</span></div>`;
      }).join("");
    };

    const ellModes = [
      ["head", tr("开头", "Head")],
      ["middle", tr("中间", "Middle")],
      ["tail", tr("结尾", "Tail")],
    ];

    menu.innerHTML = groupHtml(tr("固定列", "Pinned columns"), "fixedOrder")
      + `<div class="menu-sep"></div>`
      + groupHtml(tr("滚动列", "Scrollable columns"), "scrollOrder")
      + `<div class="menu-sep"></div>`
      + `<div class="menu-sec">${esc(tr("路径显示", "Path display"))}</div>`
      + `<button class="menu-item" id="toggle-full-url" type="button"><span>${esc(state.cols.showFullUrl ? tr("显示: 完整 URL", "Mode: Full URL") : tr("显示: 仅路径", "Mode: Path only"))}</span><span>⇄</span></button>`
      + `<div class="menu-sec">${esc(tr("省略位置", "Ellipsize"))}</div>`
      + `<div style="display:flex;gap:4px;padding:2px 6px 4px">`
      + ellModes.map(([m, lbl]) => `<button class="mini-btn${state.cols.ellipsize === m ? " active" : ""}" data-ell="${m}" type="button" style="flex:1;justify-content:center">${esc(lbl)}</button>`).join("")
      + `</div>`
      + `<div class="menu-sep"></div>`
      + `<button class="menu-item" id="reset-cols-btn" type="button"><span>${esc(tr("恢复默认列", "Reset columns"))}</span></button>`;

    menu.querySelectorAll("[data-col-vis]").forEach(cb => {
      cb.onchange = () => {
        const key = cb.dataset.colVis;
        const visCount = Object.values(state.cols.vis).filter(Boolean).length;
        if (!cb.checked && visCount <= 1) { cb.checked = true; return; }
        state.cols.vis[key] = cb.checked;
        saveColsAndRender();
      };
    });
    menu.querySelectorAll(".col-ord-btn").forEach(btn => {
      btn.onclick = (e) => {
        e.stopPropagation();
        const grp = state.cols[btn.dataset.grp];
        const i = Number(btn.dataset.idx);
        const j = i + Number(btn.dataset.dir);
        if (j < 0 || j >= grp.length) return;
        const tmp = grp[i]; grp[i] = grp[j]; grp[j] = tmp;
        saveColsAndRender();
        renderContent();
      };
    });
    menu.querySelector("#toggle-full-url").onclick = (e) => {
      e.stopPropagation();
      state.cols.showFullUrl = !state.cols.showFullUrl;
      saveColsAndRender();
      renderContent();
    };
    menu.querySelectorAll("[data-ell]").forEach(btn => {
      btn.onclick = (e) => {
        e.stopPropagation();
        state.cols.ellipsize = btn.dataset.ell;
        saveColsAndRender();
        renderContent();
      };
    });
    menu.querySelector("#reset-cols-btn").onclick = () => {
      state.cols = defaultColPrefs();
      saveColsAndRender();
      closeAllMenus();
    };
  };
  renderContent();
  positionMenu(menu, x, y);
}

function openRowContextMenu(flow, x, y) {
  closeAllMenus();
  const menu = document.getElementById("ctx-menu");
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;
  menu.innerHTML = [
    `<button class="menu-item" data-act="url" type="button"><span>${esc(tr("复制 URL", "Copy URL"))}</span></button>`,
    `<button class="menu-item" data-act="curl" type="button"><span>${esc(tr("复制 cURL", "Copy cURL"))}</span></button>`,
    `<div class="menu-sep"></div>`,
    `<button class="menu-item" data-act="only-host" type="button" ${flow.host ? "" : "disabled"}><span>${esc(tr("只看此域名", "Only this host"))}</span><span class="muted-cell mono" style="font-size:10.5px">${esc(ellipsizeText(flow.host || "", 16, "middle"))}</span></button>`,
    `<button class="menu-item" data-act="mute-host" type="button" ${flow.host ? "" : "disabled"}><span>${esc(tr("屏蔽此域名", "Mute this host"))}</span></button>`,
    `<div class="menu-sep"></div>`,
    `<button class="menu-item" data-act="pin" type="button"><span>${esc(pinned ? tr("取消星标", "Unstar") : tr("星标", "Star"))}</span><span>${pinned ? "★" : "☆"}</span></button>`,
    `<button class="menu-item" data-act="base" type="button"><span>${esc(isBase ? tr("取消基准", "Clear baseline") : tr("设为基准", "Set as baseline"))}</span></button>`,
  ].join("");

  menu.querySelectorAll("[data-act]").forEach(btn => {
    btn.onclick = () => {
      closeAllMenus();
      const act = btn.dataset.act;
      if (act === "url") copyRawText(flow.url || flow.path || "");
      else if (act === "curl") copyRawText(buildCurl(flow));
      else if (act === "only-host") onlyHostFilter(flow.host);
      else if (act === "mute-host") togglePrefixOrToken("mute:", flow.host);
      else if (act === "pin") togglePin(flow);
      else if (act === "base") {
        state.baselineId = isBase ? null : flow.id;
        if (state.baselineId != null) ensureFlowBody(flow);
        renderAll();
      }
    };
  });
  positionMenu(menu, x, y);
}

function getVisibleColumnList(availW) {
  const fixed = state.cols.fixedOrder.filter(k => state.cols.vis[k]).map(k => ({ ...ALL_COL_MAP[k], fixed: true }));
  const scroll = state.cols.scrollOrder.filter(k => state.cols.vis[k]).map(k => ({ ...ALL_COL_MAP[k], fixed: false }));
  const all = fixed.concat(scroll);
  const nonFlexSum = all.filter(c => !c.flex).reduce((acc, c) => acc + c.width, 0);
  const flexCol = all.find(c => c.flex);
  if (flexCol) {
    const minFlex = flexCol.width || 220;
    flexCol.width = (availW && availW > nonFlexSum + minFlex) ? Math.floor(availW - nonFlexSum) : minFlex;
  }
  let leftAcc = 0;
  fixed.forEach((col, i) => {
    col.left = leftAcc;
    leftAcc += col.width;
    col.lastFixed = i === fixed.length - 1 && scroll.length > 0;
  });
  const totalW = all.reduce((acc, c) => acc + c.width, 0);
  return { cols: all, totalW };
}

function sortValue(flow, col) {
  switch (col) {
    case "id": return Number(flow.id || 0);
    case "method": return String(flow.method || "");
    case "path": return String(state.cols.showFullUrl ? (flow.url || flow.path) : (flow.path || flow.url) || "");
    case "status": return flow.status == null ? (flow.error ? 999 : 0) : Number(flow.status);
    case "gap": return Number(flow._dynGapMs || 0);
    case "elapsed": return flow.total_ms == null ? -1 : Number(flow.total_ms);
    case "size": return Number(flow.response_bytes || 0);
    case "protocol": return String(flow.protocol || "");
    case "host": return String(flow.host || "");
    case "client_ip": return flowClientIp(flow);
    default: return Number(flow.id || 0);
  }
}

function computeVisibleFlows(allFlows) {
  let list = allFlows.filter(f => matchesFlow(f, state.filter));
  if (state.listFilter.trim()) {
    list = list.filter(f => matchesFlow(f, state.listFilter));
  }
  for (let i = 0; i < list.length; i++) {
    const cur = list[i];
    if (i === 0) {
      cur._dynGapMs = 0;
      cur._dynGapStr = "0 ms";
    } else {
      const prev = list[i - 1];
      if (cur.started_ms && prev.started_ms) {
        const diff = Math.max(0, cur.started_ms - prev.started_ms);
        cur._dynGapMs = diff;
        cur._dynGapStr = formatGapMs(diff);
      } else {
        cur._dynGapMs = 0;
        cur._dynGapStr = cur.gap || "0 ms";
      }
    }
  }
  if (state.sortCol && state.sortDir !== 0) {
    const col = state.sortCol;
    const dir = state.sortDir;
    list = list.slice().sort((a, b) => {
      const va = sortValue(a, col);
      const vb = sortValue(b, col);
      if (typeof va === "number" && typeof vb === "number") return (va - vb) * dir || (a.id - b.id);
      return String(va).localeCompare(String(vb)) * dir || (a.id - b.id);
    });
  }
  return list;
}

function renderList(flows) {
  const tableEl = document.getElementById("flow-table");
  const colgroup = document.getElementById("table-colgroup");
  const thead = document.getElementById("table-head");
  const tbody = document.getElementById("table-body");
  const scrollWrap = document.getElementById("table-scroll");
  const leftPane = document.getElementById("left-pane");
  const availW = scrollWrap.clientWidth || (leftPane ? parseFloat(leftPane.style.width) || leftPane.clientWidth : 660) || 660;
  const { cols, totalW } = getVisibleColumnList(availW);

  tableEl.style.width = totalW <= availW ? "100%" : (totalW + "px");
  if (colgroup) {
    colgroup.innerHTML = cols.map(c => `<col style="width:${c.width}px">`).join("");
  }

  thead.innerHTML = `<tr>` + cols.map(c => {
    const arrow = state.sortCol === c.key ? (state.sortDir === 1 ? " ↑" : (state.sortDir === -1 ? " ↓" : "")) : "";
    const cls = [c.fixed ? "sticky-col" : "", c.lastFixed ? "sticky-edge" : "", c.num ? "num" : ""].filter(Boolean).join(" ");
    const st = `width:${c.width}px;min-width:${c.width}px;max-width:${c.width}px;` + (c.fixed ? `left:${c.left}px;` : "");
    return `<th class="${cls}" style="${st}" data-sort="${c.key}">${esc(tr(c.zh, c.en) + arrow)}</th>`;
  }).join("") + `</tr>`;

  thead.oncontextmenu = (e) => {
    e.preventDefault();
    openColumnsMenu(e.clientX, e.clientY);
  };
  thead.querySelectorAll("th[data-sort]").forEach(th => {
    th.onclick = () => {
      const k = th.dataset.sort;
      if (state.sortCol !== k) { state.sortCol = k; state.sortDir = 1; }
      else if (state.sortDir === 1) state.sortDir = -1;
      else { state.sortCol = null; state.sortDir = 0; }
      renderAll();
    };
  });

  if (!flows.length) {
    tbody.innerHTML = `<tr><td colspan="${cols.length}" style="height:180px;text-align:center;color:var(--fg-muted);border:none">${esc(tr("暂无匹配的抓包记录", "No matching flows"))}</td></tr>`;
    return;
  }

  const nearBottom = scrollWrap.scrollHeight - scrollWrap.scrollTop - scrollWrap.clientHeight < 36;
  const ellMode = state.cols.ellipsize;

  tbody.innerHTML = flows.map(flow => {
    if (flow.is_marker) {
      const label = flow.path || tr("标记", "Marker");
      const at = flow.started || "";
      return `<tr class="marker-row" data-id="${flow.id}"><td colspan="${cols.length}" style="background:rgba(37,99,235,0.08);color:var(--accent,#2563eb);font-weight:600;border-top:1px solid rgba(37,99,235,0.22);border-bottom:1px solid rgba(37,99,235,0.22);padding:5px 10px"><span class="mono" style="margin-right:8px;opacity:0.85">[MARK]</span>${esc(label)}${at ? `<span class="mono" style="float:right;font-weight:400;opacity:0.75">${esc(at)}</span>` : ""}</td></tr>`;
    }
    const isSel = flow.id === state.selectedId;
    const isBase = flow.id === state.baselineId;
    const rowCls = [isSel ? "selected" : "", isBase ? "baseline" : ""].filter(Boolean).join(" ");
    const failed = !!flow.error && flow.status == null;
    const statusText = flow.status == null ? (failed ? "ERR" : "—") : String(flow.status);
    const sCls = statusClass(flow);
    const pinned = isPinned(flow);
    const slow = isSlow(flow);

    const cells = cols.map((c, idx) => {
      const baseCls = [
        idx === 0 ? "lead-cell" : "",
        c.fixed ? "sticky-col" : "",
        c.lastFixed ? "sticky-edge" : "",
        c.num ? "num" : "",
      ];
      const st = `width:${c.width}px;min-width:${c.width}px;max-width:${c.width}px;` + (c.fixed ? `left:${c.left}px;` : "");
      if (c.key === "id") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${flow.id}</td>`;
      }
      if (c.key === "method") {
        baseCls.push("method-cell");
        const pinHtml = pinned ? `<span class="pin-dot"></span>` : "";
        return `<td class="${baseCls.join(" ")}" style="${st}"><span class="method-wrap"><span class="base-bar"></span><span class="pin-slot">${pinHtml}</span><span class="m-badge mono m-${esc(flow.method)}">${esc(flow.method)}</span></span></td>`;
      }
      if (c.key === "path") {
        baseCls.push("mono", "path-cell");
        if (failed) baseCls.push("failed");
        const rawTarget = failed ? localizeError(flow.error || "ERR") : (state.cols.showFullUrl ? (flow.url || flow.path || "/") : (flow.path || flow.url || "/"));
        const maxPathChars = Math.max(24, Math.floor((c.width - 14) / 7));
        const shownTarget = ellipsizeText(rawTarget, maxPathChars, ellMode);
        const relayHtml = flow.relay_source ? `<span class="relay-tag mono">${esc(tr("中继 ", "Relay ") + relayShort(flow.relay_source))}</span>` : "";
        const noteHtml = flow.comment ? `<span class="row-note">#${esc(ellipsizeText(flow.comment, 22, "tail"))}</span>` : "";
        const fullHover = (flow.url || rawTarget) + (flow.comment ? ` · #${flow.comment}` : "");
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(fullHover)}">${relayHtml}${esc(shownTarget)}${noteHtml}</td>`;
      }
      if (c.key === "status") {
        baseCls.push("mono", sCls);
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(statusText)}</td>`;
      }
      if (c.key === "gap") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(flow.started || "")}">${esc(flow._dynGapStr || flow.gap || "0 ms")}</td>`;
      }
      if (c.key === "elapsed") {
        baseCls.push("mono", slow ? "slow" : "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.elapsed || "—")}</td>`;
      }
      if (c.key === "size") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.size || "0 B")}</td>`;
      }
      if (c.key === "protocol") {
        baseCls.push("mono", "muted-cell");
        return `<td class="${baseCls.join(" ")}" style="${st}">${esc(flow.protocol || "HTTP/1.1")}</td>`;
      }
      if (c.key === "host") {
        baseCls.push("mono", "muted-cell");
        const h = flow.host || "—";
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(h)}">${esc(ellipsizeText(h, 24, ellMode))}</td>`;
      }
      if (c.key === "client_ip") {
        baseCls.push("mono", "muted-cell");
        const ip = flowClientIp(flow) || "—";
        return `<td class="${baseCls.join(" ")}" style="${st}" title="${esc(ip)}">${esc(ip)}</td>`;
      }
      return `<td style="${st}"></td>`;
    });

    return `<tr class="${rowCls}" data-id="${flow.id}">${cells.join("")}</tr>`;
  }).join("");

  tbody.querySelectorAll("tr[data-id]").forEach(trEl => {
    const id = Number(trEl.dataset.id);
    trEl.onclick = () => selectFlowById(id);
    trEl.oncontextmenu = (e) => {
      e.preventDefault();
      state.selectedId = id;
      renderAll();
      const picked = flows.find(f => f.id === id);
      if (picked) openRowContextMenu(picked, e.clientX, e.clientY);
    };
  });

  if (LIVE && nearBottom) {
    scrollWrap.scrollTop = scrollWrap.scrollHeight;
  }
}
function renderSummaryView(visibleFlows) {
  const pane = document.getElementById("right-pane");
  if (!visibleFlows.length) {
    pane.innerHTML = `<div class="empty-state">${esc(tr("暂无匹配的抓包记录", "No matching flows"))}</div>`;
    return;
  }
  let s1 = 0, s2 = 0, s3 = 0, s4 = 0, s5 = 0, sErr = 0, sPend = 0;
  let reqSum = 0, resSum = 0, elapsedSum = 0, elapsedCnt = 0;
  let slowest = null;

  for (const f of visibleFlows) {
    if (f.is_marker) continue;
    reqSum += Number(f.request_bytes || 0);
    resSum += Number(f.response_bytes || 0);
    const st = f.status;
    if (st != null && st >= 100 && st < 200) s1++;
    else if (st != null && st >= 200 && st < 300) s2++;
    else if (st != null && st >= 300 && st < 400) s3++;
    else if (st != null && st >= 400 && st < 500) s4++;
    else if (st != null && st >= 500 && st < 600) s5++;
    else if (f.error) sErr++;
    else if (st == null) sPend++;

    if (f.total_ms != null) {
      const ms = Number(f.total_ms);
      elapsedSum += ms;
      elapsedCnt++;
      if (!slowest || ms > slowest.ms) slowest = { flow: f, ms };
    }
  }
  const avgStr = elapsedCnt ? Math.round(elapsedSum / elapsedCnt) + " ms" : "—";
  const statusPills = [
    { tok: "1xx", lbl: `1xx · ${s1}`, cnt: s1, cls: "info" },
    { tok: "2xx", lbl: `2xx · ${s2}`, cnt: s2, cls: "ok" },
    { tok: "3xx", lbl: `3xx · ${s3}`, cnt: s3, cls: "warn" },
    { tok: "4xx", lbl: `4xx · ${s4}`, cnt: s4, cls: "err" },
    { tok: "5xx", lbl: `5xx · ${s5}`, cnt: s5, cls: "err" },
    { tok: "失败", lbl: `${tr("失败", "ERR")} · ${sErr}`, cnt: sErr, cls: "err" },
  ].filter(p => p.cnt > 0);

  let html = `<div class="card summary-card">`
    + `<div class="summary-top">`
    + `<div style="font-size:13px;font-weight:700">${esc(tr("当前列表统计", "Current list summary"))}</div>`
    + `<button class="mini-btn primary" id="open-seq-btn" type="button">${esc(tr("生成时序图", "Sequence diagram"))}</button>`
    + `</div>`
    + `<div class="stats-grid">`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("总请求", "Requests"))}</div><div class="stat-val mono">${visibleFlows.length}</div><div class="stat-sub">${sPend ? esc(tr(`进行中 ${sPend}`, `${sPend} pending`)) : esc(tr("已完成", "Completed"))}</div></div>`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("总流量", "Transfer"))}</div><div class="stat-val mono">${esc(formatBytes(reqSum + resSum))}</div><div class="stat-sub mono">↑ ${esc(formatBytes(reqSum))} · ↓ ${esc(formatBytes(resSum))}</div></div>`
    + `<div class="stat-tile"><div class="stat-lbl">${esc(tr("平均耗时", "Avg time"))}</div><div class="stat-val mono">${esc(avgStr)}</div><div class="stat-sub">${esc(tr(`${elapsedCnt} 条已结束`, `${elapsedCnt} finished`))}</div></div>`
    + `</div>`;

  if (statusPills.length) {
    html += `<div class="summary-badges">` + statusPills.map(p =>
      `<button class="s-badge ${p.cls} mono" data-st-tok="${esc(p.tok)}" type="button" style="border:none;cursor:pointer">${esc(p.lbl)}</button>`
    ).join("") + `</div>`;
  }

  if (slowest) {
    const sf = slowest.flow;
    const target = (sf.host || "") + (sf.path || "");
    html += `<div class="slowest-row" id="jump-slowest-row" title="${esc(sf.url || target)}">`
      + `<div style="display:flex;align-items:center;gap:6px;min-width:0">`
      + `<span class="muted-cell" style="font-size:11px;flex-shrink:0">${esc(tr("最慢请求", "Slowest"))}</span>`
      + `<span class="mono muted-cell">#${sf.id}</span>`
      + `<span class="m-badge mono m-${esc(sf.method)}">${esc(sf.method)}</span>`
      + `<span class="mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(ellipsizeText(target || sf.url, 54, "middle"))}</span>`
      + `</div>`
      + `<span class="mono ${slowest.ms >= 1000 ? "slow" : "muted-cell"}" style="flex-shrink:0">${slowest.ms} ms →</span>`
      + `</div>`;
  }
  html += `</div>`
    + `<div class="empty-state" style="margin:12px auto">${esc(tr("从左侧列表点击一条请求查看请求头、正文、时序与消息", "Select a request on the left to inspect headers, body, timing, and frames"))}</div>`;

  pane.innerHTML = html;
  const seqBtn = document.getElementById("open-seq-btn");
  if (seqBtn) seqBtn.onclick = () => openSequenceModal(visibleFlows);
  pane.querySelectorAll("[data-st-tok]").forEach(btn => {
    btn.onclick = () => toggleToken(btn.dataset.stTok);
  });
  const jumpRow = document.getElementById("jump-slowest-row");
  if (jumpRow && slowest) jumpRow.onclick = () => selectFlowById(slowest.flow.id);
}

function mermaidSafeId(host, idx) { return "P" + idx + "_" + String(host || "origin").replace(/[^a-zA-Z0-9]/g, "_").slice(0, 18); }
function mermaidEsc(s) { return String(s || "").replace(/["#;\r\n]/g, " ").trim(); }

function detectDependencies(flows) {
  const capped = flows.slice(-200);
  const produced = new Map();
  const addToken = (val, flow, source) => {
    const s = String(val ?? "").trim();
    if (s.length < 4 || s.length > 256 || /^(true|false|null|undefined|\d{1,2}|\[REDACTED\])$/i.test(s)) return;
    if (!produced.has(s)) produced.set(s, { flow, source });
  };

  const edges = [];
  const seenEdge = new Set();

  for (const f of capped) {
    const checkConsume = (val, via) => {
      const s = String(val ?? "").trim();
      const hit = produced.get(s);
      if (hit && hit.flow.id !== f.id) {
        const key = `${hit.flow.id}->${f.id}:${via}`;
        if (!seenEdge.has(key)) {
          seenEdge.add(key);
          edges.push({ from: hit.flow, to: f, via, source: hit.source });
        }
      }
    };

    for (const [qk, qv] of (f.query || [])) checkConsume(qv, `query.${qk}`);
    for (const [hk, hv] of (f.request_headers || [])) {
      const low = hk.toLowerCase();
      if (low === "authorization") checkConsume(hv.replace(/^Bearer\s+/i, "").trim(), "Authorization");
      else if (low === "cookie") {
        hv.split(";").forEach(seg => {
          const eq = seg.indexOf("=");
          if (eq > 0) checkConsume(seg.slice(eq + 1).trim(), `Cookie.${seg.slice(0, eq).trim()}`);
        });
      } else if (/token|key|session|csrf|id/i.test(low)) {
        checkConsume(hv, hk);
      }
    }
    for (const [fk, fv] of (f.request_form_rows || [])) checkConsume(fv, `form.${fk}`);
    if (f.request_body && f.request_body.trim().startsWith("{")) {
      try {
        const obj = JSON.parse(f.request_body);
        const walkReq = (o, pre) => {
          if (!o || typeof o !== "object") return;
          for (const [k, v] of Object.entries(o)) {
            if (typeof v === "string" || typeof v === "number") checkConsume(v, pre ? `${pre}.${k}` : k);
            else if (v && typeof v === "object" && !Array.isArray(v)) walkReq(v, k);
          }
        };
        walkReq(obj, "");
      } catch (_) {}
    }

    for (const [hk, hv] of (f.response_headers || [])) {
      const low = hk.toLowerCase();
      if (low === "set-cookie") {
        const first = hv.split(";")[0] || "";
        const eq = first.indexOf("=");
        if (eq > 0) addToken(first.slice(eq + 1).trim(), f, `Set-Cookie.${first.slice(0, eq).trim()}`);
      } else if (low === "location") {
        addToken(hv, f, "Location");
      }
    }
    if (f.response_body && f.response_body.trim().startsWith("{")) {
      try {
        const obj = JSON.parse(f.response_body);
        const walkRes = (o, depth) => {
          if (!o || typeof o !== "object" || depth > 3) return;
          for (const [k, v] of Object.entries(o)) {
            if ((typeof v === "string" || typeof v === "number") && /(^id$|_id$|Id$|token|Token|code|cursor|session|key)/i.test(k)) {
              addToken(v, f, `json.${k}`);
            } else if (v && typeof v === "object") {
              if (Array.isArray(v)) { if (v[0]) walkRes(v[0], depth + 1); }
              else walkRes(v, depth + 1);
            }
          }
        };
        walkRes(obj, 0);
      } catch (_) {}
    }
  }
  return edges;
}

function buildMermaidSequence(flows, includeRes, includeQuery) {
  const lines = ["sequenceDiagram", "  autonumber", "  participant Client"];
  const hostIds = new Map();
  flows.forEach(f => {
    const h = f.host || "origin";
    if (!hostIds.has(h)) {
      const pid = mermaidSafeId(h, hostIds.size + 1);
      hostIds.set(h, pid);
      lines.push(`  participant ${pid} as ${mermaidEsc(h)}`);
    }
  });
  for (const f of flows) {
    const pid = hostIds.get(f.host || "origin");
    let p = f.path || "/";
    if (!includeQuery) p = p.split("?")[0] || "/";
    const gql = graphqlDisplayLabel(f);
    const reqLbl = `${f.method} ${mermaidEsc(ellipsizeText(p, 56, "middle"))}${gql ? " [" + mermaidEsc(gql) + "]" : ""}`;
    lines.push(`  Client->>${pid}: #${f.id} ${reqLbl}`);
    if (includeRes) {
      const st = f.status == null ? (f.error ? "ERR" : "...") : String(f.status);
      lines.push(`  ${pid}-->>Client: ${st} (${mermaidEsc(f.elapsed || "—")})`);
    }
  }
  return lines.join("\n");
}

function buildMermaidFlowchart(flows, edges) {
  const lines = ["flowchart TD"];
  for (const f of flows) {
    const p = (f.path || "/").split("?")[0];
    const st = f.status == null ? (f.error ? "ERR" : "...") : String(f.status);
    lines.push(`  F${f.id}["#${f.id} ${mermaidEsc(f.method)} ${mermaidEsc(ellipsizeText((f.host || "") + p, 42, "middle"))} (${st})"]`);
  }
  if (edges.length) {
    for (const e of edges) {
      lines.push(`  F${e.from.id} -->|${mermaidEsc(e.via)}| F${e.to.id}`);
    }
  } else {
    for (let i = 1; i < Math.min(flows.length, 60); i++) {
      lines.push(`  F${flows[i - 1].id} -.-> F${flows[i].id}`);
    }
  }
  return lines.join("\n");
}

function currentVisibleFlows() {
  const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  return computeVisibleFlows(all);
}

function openSequenceModal(visibleFlows) {
  if (!Array.isArray(visibleFlows)) visibleFlows = currentVisibleFlows();
  state.seqChecked = new Set(visibleFlows.map(f => f.id));
  state.seqOpen = true;
  renderSequenceModal(visibleFlows);
}

function closeSequenceModal() {
  state.seqOpen = false;
  document.getElementById("seq-modal").classList.remove("open");
}

function renderSequenceModal(visibleFlows) {
  const backdrop = document.getElementById("seq-modal");
  const box = document.getElementById("seq-modal-box");
  backdrop.classList.toggle("open", state.seqOpen);
  if (!state.seqOpen) return;
  if (!Array.isArray(visibleFlows)) visibleFlows = currentVisibleFlows();

  const checkedFlows = visibleFlows.filter(f => state.seqChecked.has(f.id));
  const previewFlows = checkedFlows.slice(-200);
  const cappedNotice = checkedFlows.length > 200
    ? `<div class="body-note">${esc(tr(`已勾选 ${checkedFlows.length} 条，预览仅展示最近 200 条；复制 Mermaid / Markdown 包含全部勾选流量。`, `${checkedFlows.length} checked; preview shows latest 200. Copying Mermaid / Markdown includes all checked flows.`))}</div>`
    : "";
  const edges = (state.seqTab === "dependency" || (state.seqTab === "mermaid" && state.seqMermaidKind === "flowchart"))
    ? detectDependencies(previewFlows)
    : [];

  const tabs = [
    ["waterfall", tr("瀑布图", "Waterfall")],
    ["sequence", tr("时序图", "Sequence")],
    ["dependency", tr("依赖图", "Dependency")],
    ["mermaid", tr("源码", "Mermaid")],
  ];

  const mermaidSrc = state.seqMermaidKind === "flowchart"
    ? buildMermaidFlowchart(checkedFlows, edges)
    : buildMermaidSequence(checkedFlows, state.seqIncludeRes, state.seqIncludeQuery);

  let previewBody = "";
  if (!checkedFlows.length) {
    previewBody = `<div class="empty-state">${esc(tr("请在左侧至少勾选一条流量", "Check at least one flow on the left"))}</div>`;
  } else if (state.seqTab === "waterfall") {
    const validStarts = previewFlows.map(f => f.started_ms).filter(Boolean);
    const minStart = validStarts.length ? Math.min(...validStarts) : 0;
    let maxEnd = minStart + 1;
    previewFlows.forEach((f, idx) => {
      const s = f.started_ms || (minStart + idx * 25);
      const dur = Math.max(2, Number(f.total_ms || 20));
      if (s + dur > maxEnd) maxEnd = s + dur;
    });
    const span = Math.max(1, maxEnd - minStart);
    previewBody = `<div class="timing-legend" style="padding:2px 4px 6px">`
      + `<span><i class="t-dot" style="background:var(--t-dns)"></i>DNS</span>`
      + `<span><i class="t-dot" style="background:var(--t-tcp)"></i>TCP</span>`
      + `<span><i class="t-dot" style="background:var(--t-tls)"></i>TLS</span>`
      + `<span><i class="t-dot" style="background:var(--t-wait)"></i>${esc(tr("等待", "Wait"))}</span>`
      + `<span><i class="t-dot" style="background:var(--t-dl)"></i>${esc(tr("下载", "Download"))}</span>`
      + `</div>` + previewFlows.map((f, idx) => {
        const s = f.started_ms || (minStart + idx * 25);
        const dur = Math.max(2, Number(f.total_ms || 15));
        const leftPct = Math.min(96, Math.max(0, ((s - minStart) / span) * 100));
        const widthPct = Math.max(1.2, Math.min(100 - leftPct, (dur / span) * 100));
        const ci = f.conn_info || {};
        const phases = [
          [ci.dns_ms, "var(--t-dns)"],
          [ci.tcp_ms, "var(--t-tcp)"],
          [ci.tls_ms, "var(--t-tls)"],
          [ci.wait_ms, "var(--t-wait)"],
          [ci.download_ms, "var(--t-dl)"],
        ].filter(([v]) => v != null && v > 0);
        const pSum = phases.reduce((a, [v]) => a + v, 0);
        const segHtml = pSum > 0
          ? phases.map(([v, col]) => `<span style="width:${(v / pSum) * 100}%;background:${col}"></span>`).join("")
          : `<span style="width:100%;background:var(--accent)"></span>`;
        const p = state.seqIncludeQuery ? (f.path || "/") : (f.path || "/").split("?")[0];
        return `<div class="wf-row" data-jump="${f.id}">`
          + `<span class="mono muted-cell" style="width:36px">#${f.id}</span>`
          + `<span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span>`
          + `<span class="mono" style="width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap" title="${esc(f.url || "")}">${esc(ellipsizeText((f.host || "") + p, 34, "middle"))}</span>`
          + `<div class="wf-track"><div class="wf-bar" style="left:${leftPct.toFixed(2)}%;width:${widthPct.toFixed(2)}%">${segHtml}</div></div>`
          + `<span class="mono ${isSlow(f) ? "slow" : "muted-cell"}" style="width:68px;text-align:right">${esc(f.elapsed || "—")}</span>`
          + `</div>`;
      }).join("");
  } else if (state.seqTab === "sequence") {
    const baseMs = (previewFlows[0] && previewFlows[0].started_ms) || 0;
    previewBody = previewFlows.map(f => {
      const off = (baseMs && f.started_ms) ? `+${Math.max(0, f.started_ms - baseMs)} ms` : (f.started || "");
      const p = state.seqIncludeQuery ? (f.path || "/") : (f.path || "/").split("?")[0];
      const st = f.status == null ? (f.error ? "ERR" : "…") : String(f.status);
      return `<div class="seq-step-row" data-jump="${f.id}">`
        + `<span class="mono muted-cell" style="width:72px">${esc(off)}</span>`
        + `<span class="mono muted-cell">#${f.id}</span>`
        + `<span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span>`
        + `<span class="mono" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">Client → <b>${esc(f.host || "origin")}</b>${esc(ellipsizeText(p, 48, "middle"))}</span>`
        + (state.seqIncludeRes ? `<span class="${statusBadgeClass(f)} mono">${esc(st)}</span><span class="mono muted-cell">${esc(f.elapsed || "—")}</span>` : "")
        + `</div>`;
    }).join("");
  } else if (state.seqTab === "dependency") {
    if (edges.length) {
      previewBody = edges.map(e =>
        `<div class="dep-card" data-jump="${e.to.id}">`
        + `<span class="mono">#${e.from.id} ${esc(e.from.host || "")}${esc(ellipsizeText((e.from.path || "").split("?")[0], 24, "tail"))}</span>`
        + `<span class="rule-badge mono">${esc(e.source)} → ${esc(e.via)}</span>`
        + `<span class="mono">▶ #${e.to.id} <b>${esc(e.to.method)}</b> ${esc(e.to.host || "")}${esc(ellipsizeText((e.to.path || "").split("?")[0], 24, "tail"))}</span>`
        + `</div>`
      ).join("");
    } else {
      const byHost = new Map();
      previewFlows.forEach(f => { const h = f.host || "origin"; byHost.set(h, (byHost.get(h) || []).concat(f)); });
      previewBody = `<div class="muted-cell" style="font-size:12px;padding:4px">${esc(tr("未检测到跨请求显式 Token/ID 传递，按源站调用链聚合：", "No explicit cross-flow token/ID edges detected; grouped by host call chain:"))}</div>`
        + Array.from(byHost.entries()).map(([h, list]) =>
          `<div class="dep-card" data-jump="${list[0].id}"><b class="mono">${esc(h)}</b><span class="count-badge mono">${list.length}</span><span class="mono muted-cell" style="flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${list.map(x => "#" + x.id + " " + x.method).join(" → ")}</span></div>`
        ).join("");
    }
  } else {
    previewBody = `<div class="card"><div class="code-viewer expanded mono">${renderCodeLines(mermaidSrc, "").html}</div></div>`;
  }

  box.innerHTML = `<div class="modal-head">`
    + `<div style="display:flex;align-items:center;gap:10px">`
    + `<b style="font-size:14px">${esc(tr("生成时序图", "Sequence & Dependency Diagram"))}</b>`
    + `<div class="seg-group">` + tabs.map(([k, lbl]) => `<button class="seg-btn${state.seqTab === k ? " active" : ""}" data-seq-tab="${k}" type="button">${esc(lbl)}</button>`).join("") + `</div>`
    + `</div>`
    + `<div style="display:flex;align-items:center;gap:6px">`
    + `<button class="mini-btn" id="copy-mermaid-btn" type="button">${esc(tr("复制 Mermaid", "Copy Mermaid"))}</button>`
    + `<button class="mini-btn" id="copy-md-btn" type="button">${esc(tr("复制 Markdown", "Copy Markdown"))}</button>`
    + `<button class="mini-btn" id="close-seq-btn" type="button">✕</button>`
    + `</div></div>`
    + `<div class="modal-sub">`
    + `<div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">`
    + `<button class="mini-btn" id="seq-all-btn" type="button">${esc(tr("全选", "All"))}</button>`
    + `<button class="mini-btn" id="seq-none-btn" type="button">${esc(tr("全不选", "None"))}</button>`
    + `<button class="mini-btn" id="seq-inv-btn" type="button">${esc(tr("反选", "Invert"))}</button>`
    + `<span class="muted-cell mono">${checkedFlows.length} / ${visibleFlows.length}</span>`
    + `</div>`
    + `<div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap">`
    + (state.seqTab === "mermaid" ? `<div class="seg-group"><button class="seg-btn${state.seqMermaidKind === "sequence" ? " active" : ""}" data-mk="sequence" type="button">sequenceDiagram</button><button class="seg-btn${state.seqMermaidKind === "flowchart" ? " active" : ""}" data-mk="flowchart" type="button">flowchart TD</button></div>` : "")
    + `<label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer"><input type="checkbox" id="seq-inc-res" ${state.seqIncludeRes ? "checked" : ""}> ${esc(tr("含响应", "Responses"))}</label>`
    + `<label style="display:inline-flex;align-items:center;gap:4px;cursor:pointer"><input type="checkbox" id="seq-inc-q" ${state.seqIncludeQuery ? "checked" : ""}> ${esc(tr("含查询参数", "Query params"))}</label>`
    + `</div></div>`
    + cappedNotice
    + `<div class="modal-body">`
    + `<div class="seq-pick-list">` + visibleFlows.map(f =>
      `<label class="seq-pick-item"><input type="checkbox" data-seq-id="${f.id}" ${state.seqChecked.has(f.id) ? "checked" : ""}><span class="mono muted-cell">#${f.id}</span><span class="m-badge mono m-${esc(f.method)}">${esc(f.method)}</span><span class="mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(ellipsizeText((f.path || "/").split("?")[0], 20, "tail"))}</span></label>`
    ).join("") + `</div>`
    + `<div class="seq-preview">${previewBody}</div>`
    + `</div>`;

  box.querySelector("#close-seq-btn").onclick = closeSequenceModal;
  box.querySelector("#copy-mermaid-btn").onclick = function() { copyRawText(mermaidSrc, this); };
  box.querySelector("#copy-md-btn").onclick = function() { copyRawText("```mermaid\n" + mermaidSrc + "\n```", this); };
  box.querySelector("#seq-all-btn").onclick = () => { visibleFlows.forEach(f => state.seqChecked.add(f.id)); renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-none-btn").onclick = () => { state.seqChecked.clear(); renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-inv-btn").onclick = () => {
    visibleFlows.forEach(f => { if (state.seqChecked.has(f.id)) state.seqChecked.delete(f.id); else state.seqChecked.add(f.id); });
    renderSequenceModal(visibleFlows);
  };
  box.querySelector("#seq-inc-res").onchange = (e) => { state.seqIncludeRes = e.target.checked; renderSequenceModal(visibleFlows); };
  box.querySelector("#seq-inc-q").onchange = (e) => { state.seqIncludeQuery = e.target.checked; renderSequenceModal(visibleFlows); };
  box.querySelectorAll("[data-seq-tab]").forEach(btn => {
    btn.onclick = () => { state.seqTab = btn.dataset.seqTab; renderSequenceModal(visibleFlows); };
  });
  box.querySelectorAll("[data-mk]").forEach(btn => {
    btn.onclick = () => { state.seqMermaidKind = btn.dataset.mk; renderSequenceModal(visibleFlows); };
  });
  box.querySelectorAll("[data-seq-id]").forEach(cb => {
    cb.onchange = () => {
      const id = Number(cb.dataset.seqId);
      if (cb.checked) state.seqChecked.add(id); else state.seqChecked.delete(id);
      renderSequenceModal(visibleFlows);
    };
  });
  box.querySelectorAll("[data-jump]").forEach(row => {
    row.onclick = () => {
      const id = Number(row.dataset.jump);
      closeSequenceModal();
      selectFlowById(id);
    };
  });
}

function b64ToBytes(b64) {
  if (!b64) return new Uint8Array(0);
  try {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch (_) {
    return new Uint8Array(0);
  }
}

function formatHexDump(b64, cols) {
  const bytes = b64ToBytes(b64);
  if (!bytes.length) return { html: "", cleanHex: "" };
  const perLine = cols === 32 ? 32 : 16;
  const linesHtml = [];
  let rowIdx = 0;
  for (let off = 0; off < bytes.length; off += perLine) {
    const slice = bytes.subarray(off, Math.min(bytes.length, off + perLine));
    const hexParts = [];
    let ascii = "";
    for (let i = 0; i < perLine; i++) {
      if (i === 16 && perLine === 32) hexParts.push("");
      if (i < slice.length) {
        const h = slice[i].toString(16).padStart(2, "0");
        hexParts.push(h);
        ascii += (slice[i] >= 0x20 && slice[i] <= 0x7e) ? String.fromCharCode(slice[i]) : ".";
      } else {
        hexParts.push("  ");
      }
    }
    rowIdx++;
    const ln = String(rowIdx).padStart(4, "0");
    linesHtml.push(`<div class="code-line"><span class="ln">${ln}</span><span class="lc">${esc(hexParts.join(" "))}  ${esc(ascii)}</span></div>`);
  }
  const cleanLines = [];
  for (let off = 0; off < bytes.length; off += 16) {
    const slice = bytes.subarray(off, Math.min(bytes.length, off + 16));
    const row = [];
    for (let i = 0; i < slice.length; i++) row.push(slice[i].toString(16).padStart(2, "0"));
    cleanLines.push(row.join(" "));
  }
  return { html: linesHtml.join(""), cleanHex: cleanLines.join("\n") };
}

function highlightEscaped(line, needleLower) {
  if (!needleLower) return esc(line);
  const low = line.toLowerCase();
  let out = "";
  let pos = 0;
  while (pos < line.length) {
    const idx = low.indexOf(needleLower, pos);
    if (idx < 0) { out += esc(line.slice(pos)); break; }
    out += esc(line.slice(pos, idx));
    out += `<mark class="hl">${esc(line.slice(idx, idx + needleLower.length))}</mark>`;
    pos = idx + needleLower.length;
  }
  return out;
}

function renderCodeLines(text, query) {
  const raw = String(text ?? "");
  const lines = raw.split("\n");
  const q = String(query || "").trim().toLowerCase();
  if (!q) {
    const html = lines.map((line, i) =>
      `<div class="code-line"><span class="ln">${String(i + 1).padStart(4, "0")}</span><span class="lc">${esc(line)}</span></div>`
    ).join("");
    return { hits: 0, html };
  }
  let hits = 0;
  const matched = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const low = line.toLowerCase();
    let pos = 0, c = 0;
    while ((pos = low.indexOf(q, pos)) >= 0) { c++; pos += q.length; }
    if (c > 0) {
      hits += c;
      matched.push(`<div class="code-line"><span class="ln">[L${i + 1}]</span><span class="lc">${highlightEscaped(line, q)}</span></div>`);
    }
  }
  const html = matched.length
    ? matched.join("")
    : `<div style="padding:10px 12px;color:var(--fg-muted)">${esc(tr("无匹配行", "No matching lines"))}</div>`;
  return { hits, html };
}

function renderSafeMarkdown(md) {
  const lines = String(md || "").replace(/\r\n/g, "\n").split("\n");
  let out = "";
  let inCode = false;
  let codeBuf = [];
  const fmtInline = (s) => {
    let e = esc(s);
    e = e.replace(/`([^`]+)`/g, "<code>$1</code>");
    e = e.replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
    e = e.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>');
    return e;
  };
  for (const line of lines) {
    if (line.trim().startsWith("```")) {
      if (inCode) { out += `<pre class="mono">${esc(codeBuf.join("\n"))}</pre>`; codeBuf = []; inCode = false; }
      else inCode = true;
      continue;
    }
    if (inCode) { codeBuf.push(line); continue; }
    if (/^###\s+/.test(line)) out += `<h3>${fmtInline(line.replace(/^###\s+/, ""))}</h3>`;
    else if (/^##\s+/.test(line)) out += `<h2>${fmtInline(line.replace(/^##\s+/, ""))}</h2>`;
    else if (/^#\s+/.test(line)) out += `<h1>${fmtInline(line.replace(/^#\s+/, ""))}</h1>`;
    else if (/^[-*]\s+/.test(line)) out += `<div>• ${fmtInline(line.replace(/^[-*]\s+/, ""))}</div>`;
    else if (!line.trim()) out += `<div style="height:6px"></div>`;
    else out += `<div>${fmtInline(line)}</div>`;
  }
  if (inCode && codeBuf.length) out += `<pre class="mono">${esc(codeBuf.join("\n"))}</pre>`;
  return out;
}

function flowCanonicalSnapshot(flow) {
  const lines = [`${flow.method || "GET"} ${flow.url || flow.path || "/"}`];
  const reqH = (flow.request_headers || []).slice().sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()));
  reqH.forEach(([k, v]) => lines.push(`${k}: ${v}`));
  if (flow.request_body_pretty || flow.request_body) {
    lines.push("", "--- request body ---");
    String(flow.request_body_pretty || flow.request_body).split("\n").forEach(l => lines.push(l));
  }
  lines.push("", `HTTP ${flow.status != null ? flow.status : (flow.error ? "ERR" : "—")}`);
  const resH = (flow.response_headers || []).slice().sort((a, b) => a[0].toLowerCase().localeCompare(b[0].toLowerCase()));
  resH.forEach(([k, v]) => lines.push(`${k}: ${v}`));
  if (flow.response_body_pretty || flow.response_body) {
    lines.push("", "--- response body ---");
    String(flow.response_body_pretty || flow.response_body).split("\n").forEach(l => lines.push(l));
  }
  return lines;
}

function computeLineDiff(a, b) {
  const maxLines = 400;
  const left = a.slice(0, maxLines);
  const right = b.slice(0, maxLines);
  const n = left.length, m = right.length;
  const dp = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = left[i] === right[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const out = [];
  let i = 0, j = 0;
  while (i < n && j < m) {
    if (left[i] === right[j]) { out.push({ kind: "ctx", text: left[i] }); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) { out.push({ kind: "del", text: left[i++] }); }
    else { out.push({ kind: "add", text: right[j++] }); }
  }
  while (i < n) out.push({ kind: "del", text: left[i++] });
  while (j < m) out.push({ kind: "add", text: right[j++] });
  return out;
}
async function ensureFlowBody(flow) {
  if (!LIVE || !flow || flow._bodyLoading || flow._bodyLoaded) return;
  if (!flow.request_body_spilled && !flow.response_body_spilled) return;
  flow._bodyLoading = true;
  try {
    const base = LIVE.replace(/\/flows\.json.*$/, "");
    const res = await fetch(`${base}/flows/${flow.id}.json`, { cache: "no-store" });
    if (res.ok) {
      const b = await res.json();
      const keys = [
        "request_body", "request_body_pretty", "request_body_kind", "request_form_rows",
        "request_hex_b64", "request_raw_len", "request_truncated", "request_expired", "request_encoding_error",
        "response_body", "response_body_pretty", "response_body_kind",
        "response_hex_b64", "response_raw_len", "response_truncated", "response_expired", "response_encoding_error",
        "response_image_data_url", "response_image_dims",
        "graphql_op", "messages", "message_items", "messages_truncated"
      ];
      for (const k of keys) {
        if (b[k] !== undefined) flow[k] = b[k];
      }
      flow.request_body_spilled = false;
      flow.response_body_spilled = false;
      flow._bodyLoaded = true;
      renderAll();
    }
  } catch (_) {
  } finally {
    flow._bodyLoading = false;
  }
}

function downloadResponseBody(flow) {
  let blob = null;
  let ext = "bin";
  const kind = flow.response_body_kind || "text";
  if (flow.response_image_data_url && flow.response_image_data_url.startsWith("data:")) {
    const comma = flow.response_image_data_url.indexOf(",");
    if (comma > 0) {
      const meta = flow.response_image_data_url.slice(5, comma);
      const mime = meta.split(";")[0] || "application/octet-stream";
      const bytes = b64ToBytes(flow.response_image_data_url.slice(comma + 1));
      blob = new Blob([bytes], { type: mime });
      const sub = (mime.split("/")[1] || "bin").replace("jpeg", "jpg").replace("x-icon", "ico");
      ext = sub.replace(/[^a-z0-9]/gi, "") || "img";
    }
  }
  if (!blob && flow.response_body) {
    const extMap = { json: "json", graphql: "graphql", html: "html", xml: "xml", markdown: "md", text: "txt" };
    ext = extMap[kind] || "txt";
    blob = new Blob([flow.response_body], { type: "text/plain;charset=utf-8" });
  }
  if (!blob && flow.response_hex_b64) {
    blob = new Blob([b64ToBytes(flow.response_hex_b64)], { type: "application/octet-stream" });
    ext = "bin";
  }
  if (!blob) return;
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `flow-${flow.id}.${ext}`;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function openDetailMoreMenu(flow, anchorBtn) {
  closeAllMenus();
  const menu = document.getElementById("more-menu");
  const hasJson = !!sampleJsonForTypes(flow);
  const reqCopy = state.pretty && flow.request_body_pretty ? flow.request_body_pretty : (flow.request_body || "");
  const resCopy = state.pretty && flow.response_body_pretty ? flow.response_body_pretty : (flow.response_body || "");
  const canDl = !!(flow.response_image_data_url || flow.response_body || flow.response_hex_b64);
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;

  const items = [
    { lbl: tr("复制 URL", "Copy URL"), fn: () => copyRawText(flow.url || flow.path || "") },
    { lbl: tr("复制 cURL", "Copy cURL"), fn: () => copyRawText(buildCurl(flow)) },
    { lbl: tr("复制 fetch", "Copy fetch"), fn: () => copyRawText(buildFetch(flow)) },
    { lbl: tr("复制 Python requests", "Copy Python requests"), fn: () => copyRawText(buildPythonRequests(flow)) },
    { lbl: tr("复制 Rust reqwest", "Copy Rust reqwest"), fn: () => copyRawText(buildRustReqwest(flow)) },
    { lbl: tr("复制 Go net/http", "Copy Go net/http"), fn: () => copyRawText(buildGoHttp(flow)) },
    { lbl: tr("复制 TS 类型", "Copy TS interface"), dis: !hasJson, fn: () => copyRawText(buildTsInterface(flow)) },
    { lbl: tr("复制 Rust 结构体", "Copy Rust struct"), dis: !hasJson, fn: () => copyRawText(buildRustStruct(flow)) },
    { sep: true },
    { lbl: tr("复制请求正文", "Copy request body"), dis: !reqCopy, fn: () => copyRawText(reqCopy) },
    { lbl: tr("复制响应正文", "Copy response body"), dis: !resCopy, fn: () => copyRawText(resCopy) },
    { lbl: tr("另存响应正文", "Download response"), dis: !canDl, fn: () => downloadResponseBody(flow) },
    { sep: true },
    { lbl: tr("只看此域名", "Only this host"), dis: !flow.host, fn: () => onlyHostFilter(flow.host) },
    { lbl: tr("屏蔽此域名", "Mute this host"), dis: !flow.host, fn: () => togglePrefixOrToken("mute:", flow.host) },
    { lbl: pinned ? tr("取消星标", "Unstar") : tr("星标", "Star"), fn: () => togglePin(flow) },
    { lbl: isBase ? tr("取消基准", "Clear baseline") : tr("设为基准", "Set as baseline"), fn: () => { state.baselineId = isBase ? null : flow.id; if (state.baselineId != null) ensureFlowBody(flow); renderAll(); } },
    { lbl: state.pretty ? tr("切换原文", "Switch to Raw") : tr("切换美化", "Switch to Pretty"), fn: () => { state.pretty = !state.pretty; renderAll(); } },
  ];

  menu.innerHTML = items.map((it, i) => it.sep
    ? `<div class="menu-sep"></div>`
    : `<button class="menu-item" data-mi="${i}" type="button" ${it.dis ? "disabled" : ""}><span>${esc(it.lbl)}</span></button>`
  ).join("");

  menu.querySelectorAll("button[data-mi]").forEach(btn => {
    btn.onclick = () => {
      const it = items[Number(btn.dataset.mi)];
      closeAllMenus();
      if (it && !it.dis && it.fn) it.fn();
    };
  });

  const rect = anchorBtn.getBoundingClientRect();
  positionMenu(menu, rect.right - 200, rect.bottom + 4);
}

function formatHeadersForCard(rows, pretty, splitCookie) {
  const src = Array.isArray(rows) ? rows.slice() : [];
  if (pretty) {
    src.sort((a, b) => String(a[0]).toLowerCase().localeCompare(String(b[0]).toLowerCase()));
  }
  if (!pretty || !splitCookie) return src;
  const out = [];
  for (const [k, v] of src) {
    if (String(k).toLowerCase() === "cookie") {
      const parts = String(v || "").split(";").map(s => s.trim()).filter(Boolean);
      if (parts.length > 1) {
        for (const p of parts) {
          const eq = p.indexOf("=");
          if (eq > 0) out.push([`Cookie · ${p.slice(0, eq).trim()}`, p.slice(eq + 1).trim()]);
          else out.push(["Cookie", p]);
        }
        continue;
      }
    }
    out.push([k, v]);
  }
  return out;
}

function createKvCard(foldKey, title, displayRows, rawCopyText) {
  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";
  head.innerHTML = `<div class="card-title-wrap"><span class="card-arrow">▾</span><span class="card-title">${esc(title)}</span><span class="count-badge mono">${displayRows.length}</span></div>`
    + `<div class="card-actions"><button class="mini-btn" data-act="copy" type="button">${esc(tr("复制", "Copy"))}</button></div>`;
  head.onclick = (e) => {
    if (e.target.closest("button")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelector('[data-act="copy"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(rawCopyText, e.currentTarget);
  };
  const body = document.createElement("div");
  body.className = "card-body mono";
  body.innerHTML = displayRows.map(([k, v]) => {
    const hint = annotateValue(v);
    const hintHtml = hint ? `<div class="kv-hint mono">${esc(hint)}</div>` : "";
    return `<div class="kv-row"><div class="kv-key">${esc(k)}</div><div class="kv-val">${esc(v)}${hintHtml}</div></div>`;
  }).join("");
  card.appendChild(head);
  card.appendChild(body);
  return card;
}

function createBodyCard(side, flow) {
  const isRes = side === "res";
  const foldKey = isRes ? "res_body" : "req_body";
  const rawText = isRes ? (flow.response_body || "") : (flow.request_body || "");
  const prettyText = isRes ? (flow.response_body_pretty || "") : (flow.request_body_pretty || "");
  const kind = (isRes ? flow.response_body_kind : flow.request_body_kind) || "text";
  const formRows = !isRes ? (flow.request_form_rows || []) : [];
  const imgUrl = isRes ? (flow.response_image_data_url || "") : "";
  const imgDims = isRes ? flow.response_image_dims : null;
  const hexB64 = isRes ? (flow.response_hex_b64 || "") : (flow.request_hex_b64 || "");
  const spilled = isRes ? !!flow.response_body_spilled : !!flow.request_body_spilled;
  const truncated = isRes ? !!flow.response_truncated : !!flow.request_truncated;
  const expired = isRes ? flow.response_expired : flow.request_expired;
  const encErr = isRes ? (flow.response_encoding_error || "") : (flow.request_encoding_error || "");
  const rawLen = Number((isRes ? flow.response_raw_len : flow.request_raw_len) || (isRes ? flow.response_bytes : flow.request_bytes) || 0);

  if (!rawText && !prettyText && !formRows.length && !imgUrl && !hexB64 && !spilled && !truncated && expired == null && !encErr) {
    return null;
  }

  const canPreview = (kind === "html" || kind === "markdown") && !!rawText;
  const previewOn = canPreview && (isRes ? state.resPreview : state.reqPreview);
  const expanded = isRes ? state.resExpanded : state.reqExpanded;
  const title = isRes ? tr("响应正文", "Response Body") : tr("请求正文", "Request Body");
  const kindBadge = kind.toUpperCase() + (rawLen ? ` · ${formatBytes(rawLen)}` : "");

  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";

  const searchValInit = isRes ? state.resBodySearch : state.reqBodySearch;
  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(title)}</span>`
    + `<span class="count-badge mono">${esc(kindBadge)}</span>`
    + `<span class="count-badge mono" data-role="hits" style="display:none"></span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<input class="mini-input" data-role="search" type="text" value="${esc(searchValInit)}" placeholder="${esc(tr("正文内搜索…", "Search body…"))}" autocomplete="off" spellcheck="false">`
    + (canPreview ? `<button class="mini-btn${previewOn ? " active" : ""}" data-act="preview" type="button">${esc(tr("预览", "Preview"))}</button>` : "")
    + `<button class="mini-btn${expanded ? " active" : ""}" data-act="expand" type="button">${esc(expanded ? tr("收起高度", "Compact") : tr("展开高度", "Expand"))}</button>`
    + `<button class="mini-btn${state.pretty ? " active" : ""}" data-act="pretty" type="button">${esc(state.pretty ? tr("美化", "Pretty") : tr("原文", "Raw"))}</button>`
    + `<button class="mini-btn" data-act="copy" type="button">${esc(tr("复制", "Copy"))}</button>`
    + (isRes && (imgUrl || rawText || hexB64) ? `<button class="mini-btn" data-act="dl" type="button">${esc(tr("另存", "Save"))}</button>` : "")
    + `</div>`;

  const bodyEl = document.createElement("div");
  bodyEl.className = "card-body";
  let currentCopyPayload = "";

  const renderInner = () => {
    const q = (isRes ? state.resBodySearch : state.reqBodySearch).trim();
    const hitsBadge = head.querySelector('[data-role="hits"]');
    let notesHtml = "";

    if (spilled) {
      bodyEl.innerHTML = `<div class="body-note">${esc(LIVE ? tr("正在按需加载大体积正文…", "Loading spilled body…") : tr("大体积正文未内联", "Large body omitted"))}</div>`;
      hitsBadge.style.display = "none";
      currentCopyPayload = "";
      return;
    }
    if (expired != null) {
      notesHtml += `<div class="body-note">${esc(tr(`大体积正文（${formatBytes(expired)}）已从溢出缓冲区回收`, `Large body (${formatBytes(expired)}) reclaimed from spill ring`))}</div>`;
    }
    if (encErr) {
      notesHtml += `<div class="body-note">${esc(tr(`解压失败，按原文展示：${encErr}`, `Decompression failed, showing raw: ${encErr}`))}</div>`;
    }
    if (truncated) {
      notesHtml += `<div class="body-note">${esc(tr(`正文超过记录上限已截断（总计 ${formatBytes(rawLen)}）`, `Body truncated at capture cap (${formatBytes(rawLen)} total)`))}</div>`;
    }

    const showPrettyImage = isRes && state.pretty && !!imgUrl && !previewOn;
    if (showPrettyImage) {
      hitsBadge.style.display = "none";
      const dimStr = Array.isArray(imgDims) ? `${imgDims[0]} × ${imgDims[1]} px · ` : "";
      currentCopyPayload = imgUrl;
      bodyEl.innerHTML = notesHtml
        + `<div class="img-preview-wrap">`
        + `<div class="img-checker"><img src="${esc(imgUrl)}" alt="response image"></div>`
        + `<div class="muted-cell mono" style="font-size:11px">${esc(dimStr + formatBytes(rawLen))}</div>`
        + `</div>`;
      return;
    }

    if (previewOn && kind === "html") {
      hitsBadge.style.display = "none";
      currentCopyPayload = rawText;
      bodyEl.innerHTML = notesHtml + `<iframe class="html-preview-frame" sandbox="" referrerpolicy="no-referrer" srcdoc="${esc(rawText)}"></iframe>`;
      return;
    }
    if (previewOn && kind === "markdown") {
      hitsBadge.style.display = "none";
      currentCopyPayload = rawText;
      bodyEl.innerHTML = notesHtml + `<div class="md-preview">${renderSafeMarkdown(rawText)}</div>`;
      return;
    }

    if (!isRes && state.pretty && formRows.length > 0) {
      const qLow = q.toLowerCase();
      const filteredRows = qLow ? formRows.filter(([k, v]) => k.toLowerCase().includes(qLow) || v.toLowerCase().includes(qLow)) : formRows;
      if (qLow) {
        hitsBadge.style.display = "inline-flex";
        hitsBadge.textContent = tr(`${filteredRows.length} 项命中`, `${filteredRows.length} hits`);
      } else {
        hitsBadge.style.display = "none";
      }
      currentCopyPayload = rawText || formRows.map(([k, v]) => `${k}=${v}`).join("&");
      bodyEl.innerHTML = notesHtml + `<div class="mono">` + (filteredRows.length
        ? filteredRows.map(([k, v]) => {
            const hint = annotateValue(v);
            return `<div class="kv-row"><div class="kv-key">${highlightEscaped(k, qLow)}</div><div class="kv-val">${highlightEscaped(v, qLow)}${hint ? `<div class="kv-hint mono">${esc(hint)}</div>` : ""}</div></div>`;
          }).join("")
        : `<div style="padding:10px 12px;color:var(--fg-muted)">${esc(tr("无匹配表单项", "No matching fields"))}</div>`
      ) + `</div>`;
      return;
    }

    const useHex = !!hexB64 && (kind === "binary" || (!state.pretty && ["image", "protobuf", "msgpack"].includes(kind)));
    if (useHex) {
      if (rawLen > 4096) {
        notesHtml += `<div class="body-note">${esc(tr(`十六进制只画前 4096 字节（共 ${formatBytes(rawLen)}）`, `Hex view shows first 4096 bytes (${formatBytes(rawLen)} total)`))}</div>`;
      }
      const hexRes = formatHexDump(hexB64, state.hexCols);
      currentCopyPayload = hexRes.cleanHex;
      if (q) {
        const codeRes = renderCodeLines(hexRes.cleanHex, q);
        hitsBadge.style.display = "inline-flex";
        hitsBadge.textContent = tr(`${codeRes.hits} 处命中`, `${codeRes.hits} hits`);
        bodyEl.innerHTML = notesHtml + `<div class="code-viewer hex-dump mono${expanded ? " expanded" : ""}">${codeRes.html}</div>`;
      } else {
        hitsBadge.style.display = "none";
        bodyEl.innerHTML = notesHtml + `<div class="code-viewer hex-dump mono${expanded ? " expanded" : ""}">${hexRes.html}</div>`;
      }
      return;
    }

    const shownText = (state.pretty && prettyText) ? prettyText : (rawText || prettyText);
    currentCopyPayload = shownText;
    if (!shownText) {
      hitsBadge.style.display = "none";
      bodyEl.innerHTML = notesHtml;
      return;
    }
    const codeRes = renderCodeLines(shownText, q);
    if (q) {
      hitsBadge.style.display = "inline-flex";
      hitsBadge.textContent = tr(`${codeRes.hits} 处命中`, `${codeRes.hits} hits`);
    } else {
      hitsBadge.style.display = "none";
    }
    bodyEl.innerHTML = notesHtml + `<div class="code-viewer mono${expanded ? " expanded" : ""}">${codeRes.html}</div>`;
  };

  renderInner();

  head.onclick = (e) => {
    if (e.target.closest("button") || e.target.closest("input")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  const searchInput = head.querySelector('[data-role="search"]');
  searchInput.onclick = (e) => e.stopPropagation();
  searchInput.oninput = () => {
    if (isRes) state.resBodySearch = searchInput.value;
    else state.reqBodySearch = searchInput.value;
    renderInner();
  };
  const prevBtn = head.querySelector('[data-act="preview"]');
  if (prevBtn) {
    prevBtn.onclick = (e) => {
      e.stopPropagation();
      if (isRes) state.resPreview = !state.resPreview;
      else state.reqPreview = !state.reqPreview;
      renderAll();
    };
  }
  head.querySelector('[data-act="expand"]').onclick = (e) => {
    e.stopPropagation();
    if (isRes) state.resExpanded = !state.resExpanded;
    else state.reqExpanded = !state.reqExpanded;
    renderAll();
  };
  head.querySelector('[data-act="pretty"]').onclick = (e) => {
    e.stopPropagation();
    state.pretty = !state.pretty;
    renderAll();
  };
  head.querySelector('[data-act="copy"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(currentCopyPayload, e.currentTarget);
  };
  const dlBtn = head.querySelector('[data-act="dl"]');
  if (dlBtn) {
    dlBtn.onclick = (e) => {
      e.stopPropagation();
      downloadResponseBody(flow);
    };
  }

  card.appendChild(head);
  card.appendChild(bodyEl);
  return card;
}
function createDiffCard(flow) {
  if (state.baselineId == null || state.baselineId === flow.id) return null;
  const all = (state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  const baseFlow = all.find(f => f.id === state.baselineId);
  if (!baseFlow) return null;
  ensureFlowBody(baseFlow);

  const foldKey = "diff";
  const diffRows = computeLineDiff(flowCanonicalSnapshot(baseFlow), flowCanonicalSnapshot(flow));
  let adds = 0, dels = 0;
  for (const r of diffRows) {
    if (r.kind === "add") adds++;
    else if (r.kind === "del") dels++;
  }
  const shown = state.diffChangesOnly ? diffRows.filter(r => r.kind !== "ctx") : diffRows;

  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");
  const head = document.createElement("div");
  head.className = "card-head";
  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(tr(`行级对比 #${baseFlow.id} (基准) ↔ #${flow.id} (当前)`, `Diff #${baseFlow.id} (Base) ↔ #${flow.id} (Current)`))}</span>`
    + `<span class="count-badge mono">+${adds} / -${dels}</span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<button class="mini-btn${state.diffChangesOnly ? " active" : ""}" data-act="changes" type="button">${esc(tr("仅看差异", "Changes only"))}</button>`
    + `<button class="mini-btn" data-act="clear-base" type="button">${esc(tr("取消基准", "Clear baseline"))}</button>`
    + `</div>`;

  head.onclick = (e) => {
    if (e.target.closest("button")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelector('[data-act="changes"]').onclick = (e) => {
    e.stopPropagation();
    state.diffChangesOnly = !state.diffChangesOnly;
    renderAll();
  };
  head.querySelector('[data-act="clear-base"]').onclick = (e) => {
    e.stopPropagation();
    state.baselineId = null;
    renderAll();
  };

  const body = document.createElement("div");
  body.className = "card-body";
  if (adds === 0 && dels === 0) {
    body.innerHTML = `<div style="padding:10px 12px;color:var(--fg-muted);font-size:12px">${esc(tr("与基准请求完全一致", "Identical to baseline flow"))}</div>`;
  } else {
    body.innerHTML = `<div class="diff-viewer mono">` + shown.map(r => {
      const sign = r.kind === "del" ? "-" : (r.kind === "add" ? "+" : " ");
      return `<div class="diff-line ${r.kind}"><span class="diff-sign">${sign}</span><span>${esc(r.text)}</span></div>`;
    }).join("") + `</div>`;
  }
  card.appendChild(head);
  card.appendChild(body);
  return card;
}

function normalizeMessageItems(flow) {
  if (Array.isArray(flow.message_items) && flow.message_items.length) return flow.message_items;
  const raw = Array.isArray(flow.messages) ? flow.messages : [];
  return raw.map(line => {
    const s = String(line || "");
    if (s.startsWith("SSE")) {
      const idx = s.indexOf("·");
      return { dir: "down", kind: "sse", label: idx > 0 ? s.slice(0, idx).trim() : "SSE", text: idx > 0 ? s.slice(idx + 1).trim() : s };
    }
    const sseLegacy = s.match(/^←\s*\[([^\]]+)\]\s*([\s\S]*)$/);
    if (sseLegacy) {
      return { dir: "down", kind: "sse", label: sseLegacy[1] || "message", text: sseLegacy[2] || "" };
    }
    const up = s.startsWith("↑") || s.startsWith("→");
    const rest = s.replace(/^[↑↓→←]\s*/, "");
    let lbl = "text", txt = rest;
    const dotIdx = rest.indexOf("·");
    const spIdx = rest.indexOf(" ");
    if (dotIdx > 0 && (spIdx < 0 || dotIdx < spIdx + 8)) {
      lbl = rest.slice(0, dotIdx).trim();
      txt = rest.slice(dotIdx + 1).trim();
    } else if (spIdx > 0) {
      lbl = rest.slice(0, spIdx).trim();
      txt = rest.slice(spIdx + 1);
    }
    const low = lbl.toLowerCase();
    const kind = (low.includes("二进制") || low.includes("bin")) ? "binary"
      : ((low.includes("ping") || low.includes("pong") || low.includes("close") || low.includes("关闭")) ? "control" : "text");
    return { dir: up ? "up" : "down", kind, label: lbl, text: txt };
  });
}

function createMessagesCard(flow) {
  const items = normalizeMessageItems(flow);
  if (!items.length) return null;
  const foldKey = "messages";
  const card = document.createElement("div");
  card.className = "card" + (state.folded[foldKey] ? " folded" : "");

  const head = document.createElement("div");
  head.className = "card-head";
  const badgeStr = String(items.length) + (flow.messages_truncated ? "+" : "");

  const dirs = [
    ["all", tr("全部", "All")],
    ["up", tr("↑ 客户端", "↑ Client")],
    ["down", tr("↓ 源站", "↓ Server")],
  ];
  const kinds = [
    ["all", tr("全部", "All")],
    ["text", tr("文本", "Text")],
    ["binary", tr("二进制", "Bin")],
    ["control", tr("控制", "Ctrl")],
  ];

  head.innerHTML = `<div class="card-title-wrap">`
    + `<span class="card-arrow">▾</span>`
    + `<span class="card-title">${esc(tr("消息", "Messages"))}</span>`
    + `<span class="count-badge mono">${esc(badgeStr)}</span>`
    + `</div>`
    + `<div class="card-actions">`
    + `<div class="seg-group">` + dirs.map(([k, l]) => `<button class="seg-btn${state.msgDir === k ? " active" : ""}" data-mdir="${k}" type="button">${esc(l)}</button>`).join("") + `</div>`
    + `<div class="seg-group">` + kinds.map(([k, l]) => `<button class="seg-btn${state.msgKind === k ? " active" : ""}" data-mkind="${k}" type="button">${esc(l)}</button>`).join("") + `</div>`
    + `<input class="mini-input" data-role="msearch" type="text" value="${esc(state.msgSearch)}" placeholder="${esc(tr("搜索消息…", "Search frames…"))}" autocomplete="off" spellcheck="false" style="width:110px">`
    + `<button class="mini-btn" data-act="copy-all" type="button">${esc(tr("复制全部", "Copy all"))}</button>`
    + `</div>`;

  const bodyEl = document.createElement("div");
  bodyEl.className = "card-body";
  let filteredCopyText = "";

  const renderInner = () => {
    const q = state.msgSearch.trim().toLowerCase();
    const filtered = items.filter(it => {
      if (state.msgDir !== "all" && it.dir !== state.msgDir) return false;
      if (state.msgKind !== "all") {
        if (state.msgKind === "text" && it.kind !== "text" && it.kind !== "sse") return false;
        if (state.msgKind !== "text" && it.kind !== state.msgKind) return false;
      }
      if (q && !String(it.text || "").toLowerCase().includes(q) && !String(it.label || "").toLowerCase().includes(q)) return false;
      return true;
    });
    filteredCopyText = filtered.map(it => `${it.kind === "sse" ? "SSE" : (it.dir === "up" ? "↑" : "↓")} [${it.label}] ${it.text}`).join("\n");

    let html = flow.messages_truncated
      ? `<div class="body-note">${esc(tr("消息较多，仅展示前 200 条帧", "Showing first 200 message frames"))}</div>`
      : "";
    if (!filtered.length) {
      html += `<div style="padding:10px 12px;color:var(--fg-muted);font-size:12px">${esc(tr("无匹配消息帧", "No matching frames"))}</div>`;
    } else {
      html += `<div class="msg-list">` + filtered.map((it, idx) => {
        const dirBadge = it.kind === "sse"
          ? `<span class="msg-dir down mono">SSE</span>`
          : `<span class="msg-dir ${it.dir === "up" ? "up" : "down"} mono">${it.dir === "up" ? "↑" : "↓"}</span>`;
        return `<div class="msg-row">`
          + dirBadge
          + `<span class="msg-kind mono">${esc(it.label || it.kind)}</span>`
          + `<div class="msg-text mono">${highlightEscaped(String(it.text || ""), q)}</div>`
          + `<button class="mini-btn" data-mcopy="${idx}" type="button" style="flex-shrink:0">${esc(tr("复制", "Copy"))}</button>`
          + `</div>`;
      }).join("") + `</div>`;
    }
    bodyEl.innerHTML = html;
    bodyEl.querySelectorAll("[data-mcopy]").forEach(btn => {
      btn.onclick = () => {
        const it = filtered[Number(btn.dataset.mcopy)];
        if (it) copyRawText(it.text || "", btn);
      };
    });
  };

  renderInner();

  head.onclick = (e) => {
    if (e.target.closest("button") || e.target.closest("input")) return;
    state.folded[foldKey] = !state.folded[foldKey];
    card.classList.toggle("folded", !!state.folded[foldKey]);
  };
  head.querySelectorAll("[data-mdir]").forEach(btn => {
    btn.onclick = (e) => { e.stopPropagation(); state.msgDir = btn.dataset.mdir; renderAll(); };
  });
  head.querySelectorAll("[data-mkind]").forEach(btn => {
    btn.onclick = (e) => { e.stopPropagation(); state.msgKind = btn.dataset.mkind; renderAll(); };
  });
  const mSearch = head.querySelector('[data-role="msearch"]');
  mSearch.onclick = (e) => e.stopPropagation();
  mSearch.oninput = () => { state.msgSearch = mSearch.value; renderInner(); };
  head.querySelector('[data-act="copy-all"]').onclick = (e) => {
    e.stopPropagation();
    copyRawText(filteredCopyText, e.currentTarget);
  };

  card.appendChild(head);
  card.appendChild(bodyEl);
  return card;
}

function renderDetail(flow, visibleFlows) {
  const pane = document.getElementById("right-pane");
  if (state.ended || !state.data || !state.data.flows) {
    pane.innerHTML = `<div class="empty-state">${esc(tr("分享已结束或已过期", "This share has ended or expired"))}</div>`;
    return;
  }
  if (!flow) {
    renderSummaryView(visibleFlows);
    return;
  }
  ensureFlowBody(flow);
  pane.innerHTML = "";

  const failed = !!flow.error && flow.status == null;
  const statusText = flow.status == null ? (failed ? "ERR" : "—") : String(flow.status);
  const pinned = isPinned(flow);
  const isBase = state.baselineId === flow.id;
  const gql = graphqlDisplayLabel(flow);
  const clientIp = flowClientIp(flow);
  const ci = flow.conn_info || null;

  let timingHtml = "";
  if (ci) {
    const connMeta = [];
    if (ci.reused != null) connMeta.push(`<span class="proto-badge">${esc(ci.reused ? tr("复用连接", "Reused") : tr("新建连接", "New conn"))}</span>`);
    if (ci.tls_version) connMeta.push(`<span class="proto-badge mono">${esc(ci.tls_version)}</span>`);
    if (ci.client_cert) {
      const certBase = String(ci.client_cert).split(/[\\/]/).pop() || ci.client_cert;
      connMeta.push(`<span class="proto-badge mono" title="${esc(ci.client_cert)}">mTLS ${esc(certBase)}</span>`);
    }
    if (ci.server_addr) connMeta.push(`<span class="mono muted-cell">${esc(ci.server_addr)}</span>`);

    const phases = [
      { lbl: "DNS", ms: ci.dns_ms, color: "var(--t-dns)" },
      { lbl: "TCP", ms: ci.tcp_ms, color: "var(--t-tcp)" },
      { lbl: "TLS", ms: ci.tls_ms, color: "var(--t-tls)" },
      { lbl: tr("等待", "Wait"), ms: ci.wait_ms, color: "var(--t-wait)" },
      { lbl: tr("下载", "Download"), ms: ci.download_ms, color: "var(--t-dl)" },
    ].filter(p => p.ms != null && Number(p.ms) >= 0);

    const sumMs = phases.reduce((a, p) => a + Math.max(0, Number(p.ms || 0)), 0);
    const barHtml = sumMs > 0
      ? `<div class="timing-bar">` + phases.filter(p => Number(p.ms) > 0).map(p =>
          `<span class="timing-seg" style="width:${((Number(p.ms) / sumMs) * 100).toFixed(2)}%;background:${p.color}" title="${esc(p.lbl)}: ${p.ms} ms"></span>`
        ).join("") + `</div>`
      : "";
    const legHtml = phases.length
      ? `<div class="timing-legend mono">` + phases.map(p =>
          `<span><span class="t-dot" style="background:${p.color}"></span>${esc(p.lbl)} ${p.ms} ms</span>`
        ).join("") + `</div>`
      : "";

    if (connMeta.length || barHtml || legHtml) {
      timingHtml = `<div class="timing-box">`
        + (connMeta.length ? `<div class="timing-meta">${connMeta.join("")}</div>` : "")
        + barHtml + legHtml
        + `</div>`;
    }
  }

  const summary = document.createElement("div");
  summary.className = "card summary-card";
  summary.innerHTML = `<div class="summary-top">`
    + `<div class="summary-badges">`
    + `<span class="m-badge mono m-${esc(flow.method)}">${esc(flow.method)}</span>`
    + `<span class="${statusBadgeClass(flow)} mono">${esc(statusText)}</span>`
    + `<span class="proto-badge mono">${esc(flow.protocol || "HTTP/1.1")}</span>`
    + (flow.relay_source ? `<span class="proto-badge mono">${esc(tr("中继 ", "Relay ") + relayShort(flow.relay_source))}</span>` : "")
    + (gql ? `<span class="gql-badge mono">gql:${esc(gql)}</span>` : "")
    + (flow.rule_hit ? `<span class="rule-badge">${esc(flow.rule_hit)}</span>` : "")
    + `</div>`
    + `<div class="card-actions">`
    + `<button class="mini-btn${pinned ? " active" : ""}" id="sum-pin-btn" type="button">${esc(pinned ? tr("★ 已星标", "★ Starred") : tr("☆ 星标", "☆ Star"))}</button>`
    + `<button class="mini-btn${isBase ? " active" : ""}" id="sum-base-btn" type="button">${esc(isBase ? tr("取消基准", "Clear base") : tr("基准", "Baseline"))}</button>`
    + `<button class="mini-btn" id="sum-more-btn" type="button">${esc(tr("更多 ▾", "More ▾"))}</button>`
    + `</div>`
    + `</div>`
    + `<div class="url-box mono">${esc(flow.url || flow.path || "/")}</div>`
    + (flow.comment ? `<div class="note-box"># ${esc(flow.comment)}</div>` : "")
    + (flow.error ? `<div class="err-box">${esc(localizeError(flow.error))}</div>` : "")
    + `<div class="meta-grid mono">`
    + `<span class="meta-item">${esc(tr("时间", "Time"))}: <b>${esc(flow.started || "—")}</b></span>`
    + (clientIp ? `<span class="meta-item">${esc(tr("来源", "Client"))}: <b>${esc(clientIp)}</b></span>` : "")
    + (flow.ttfb_ms != null ? `<span class="meta-item">TTFB: <b>${flow.ttfb_ms} ms</b></span>` : "")
    + `<span class="meta-item">${esc(tr("耗时", "Elapsed"))}: <b class="${isSlow(flow) ? "slow" : ""}">${esc(flow.elapsed || "—")}</b></span>`
    + `<span class="meta-item">${esc(tr("请求 / 响应", "Req / Res"))}: <b>${esc(formatBytes(flow.request_bytes || 0))} / ${esc(formatBytes(flow.response_bytes || 0))}</b></span>`
    + `</div>`
    + timingHtml;

  summary.querySelector("#sum-pin-btn").onclick = () => togglePin(flow);
  summary.querySelector("#sum-base-btn").onclick = () => {
    state.baselineId = isBase ? null : flow.id;
    if (state.baselineId != null) ensureFlowBody(flow);
    renderAll();
  };
  summary.querySelector("#sum-more-btn").onclick = (e) => {
    e.stopPropagation();
    openDetailMoreMenu(flow, e.currentTarget);
  };
  pane.appendChild(summary);

  const resBodyCard = createBodyCard("res", flow);
  if (resBodyCard) pane.appendChild(resBodyCard);

  if ((flow.response_headers || []).length) {
    const disp = formatHeadersForCard(flow.response_headers, state.pretty, false);
    const raw = flow.response_headers.map(([k, v]) => `${k}: ${v}`).join("\n");
    pane.appendChild(createKvCard("res_headers", tr("响应头", "Response Headers"), disp, raw));
  }

  const reqBodyCard = createBodyCard("req", flow);
  if (reqBodyCard) pane.appendChild(reqBodyCard);

  if ((flow.query || []).length) {
    const raw = flow.query.map(([k, v]) => `${k}=${v}`).join("&");
    pane.appendChild(createKvCard("query", tr("查询参数", "Query Params"), flow.query, raw));
  }

  if ((flow.request_headers || []).length) {
    const disp = formatHeadersForCard(flow.request_headers, state.pretty, true);
    const raw = flow.request_headers.map(([k, v]) => `${k}: ${v}`).join("\n");
    pane.appendChild(createKvCard("req_headers", tr("请求头", "Request Headers"), disp, raw));
  }

  const diffCard = createDiffCard(flow);
  if (diffCard) pane.appendChild(diffCard);

  const msgCard = createMessagesCard(flow);
  if (msgCard) pane.appendChild(msgCard);
}

function renderAll() {
  const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
  const visible = computeVisibleFlows(all);
  renderToolbar(visible.length, all.length, all);
  renderList(visible);
  const selected = state.selectedId != null ? (visible.find(f => f.id === state.selectedId) || null) : null;
  renderDetail(selected, visible);
  if (state.seqOpen) renderSequenceModal();
}

function initSplitter() {
  const leftPane = document.getElementById("left-pane");
  const splitter = document.getElementById("splitter");
  const clampW = (w) => Math.max(280, Math.min(w, Math.min(1100, Math.max(280, window.innerWidth - 340))));
  const savedW = Number(safeGetLS("zniff_share_list_w"));
  let curW = clampW(Number.isFinite(savedW) && savedW >= 280 ? savedW : 660);
  leftPane.style.width = curW + "px";

  let dragging = false;
  splitter.addEventListener("mousedown", (e) => {
    e.preventDefault();
    dragging = true;
    splitter.classList.add("dragging");
    document.body.style.cursor = "col-resize";
  });
  window.addEventListener("mousemove", (e) => {
    if (!dragging) return;
    curW = clampW(e.clientX);
    leftPane.style.width = curW + "px";
    renderList(currentVisibleFlows());
  });
  window.addEventListener("mouseup", () => {
    if (!dragging) return;
    dragging = false;
    splitter.classList.remove("dragging");
    document.body.style.cursor = "";
    safeSetLS("zniff_share_list_w", String(Math.round(curW)));
    renderList(currentVisibleFlows());
  });
  window.addEventListener("resize", () => {
    curW = clampW(curW);
    leftPane.style.width = curW + "px";
    renderList(currentVisibleFlows());
  });
}

function initHexWidthObserver() {
  const rightPane = document.getElementById("right-pane");
  const leftPane = document.getElementById("left-pane");
  const calcHexCols = (w) => w >= 980 ? 32 : 16;
  const initW = (rightPane && rightPane.clientWidth)
    || Math.max(340, window.innerWidth - ((leftPane && parseFloat(leftPane.style.width)) || 660) - 5);
  state.hexCols = calcHexCols(initW);
  if (!window.ResizeObserver || !rightPane) return;
  const ro = new window.ResizeObserver(entries => {
    for (const ent of entries) {
      const nextCols = calcHexCols(ent.contentRect.width);
      if (nextCols !== state.hexCols) {
        state.hexCols = nextCols;
        if (state.selectedId != null) renderAll();
      }
    }
  });
  ro.observe(rightPane);
}

document.getElementById("count-pill").onclick = () => selectFlowById(null);
document.getElementById("summary-btn").onclick = () => selectFlowById(null);
document.getElementById("seq-top-btn").onclick = () => openSequenceModal();
document.getElementById("pretty-btn").onclick = () => { state.pretty = !state.pretty; renderAll(); };

const mainInput = document.getElementById("filter-input");
mainInput.oninput = () => { state.filter = mainInput.value; renderAll(); };
document.getElementById("filter-clear").onclick = () => setMainFilter("");

const subInput = document.getElementById("sub-filter-input");
subInput.oninput = () => { state.listFilter = subInput.value; renderAll(); };
document.getElementById("sub-filter-clear").onclick = () => {
  state.listFilter = "";
  subInput.value = "";
  renderAll();
};
document.getElementById("merge-sub-btn").onclick = () => mergeSecondaryFilter();

document.getElementById("facet-btn").onclick = () => {
  state.facetOpen = !state.facetOpen;
  renderAll();
};
document.getElementById("col-btn").onclick = (e) => {
  e.stopPropagation();
  const rect = e.currentTarget.getBoundingClientRect();
  openColumnsMenu(rect.right - 210, rect.bottom + 4);
};

["col-menu", "ctx-menu", "more-menu"].forEach(id => {
  document.getElementById(id).addEventListener("click", e => e.stopPropagation());
});
document.addEventListener("click", () => closeAllMenus());
document.getElementById("seq-modal").addEventListener("click", (e) => {
  if (e.target.id === "seq-modal") {
    state.seqOpen = false;
    e.currentTarget.classList.remove("open");
  }
});

window.addEventListener("keydown", (e) => {
  const tag = document.activeElement ? document.activeElement.tagName : "";
  const inInput = tag === "INPUT" || tag === "TEXTAREA";
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
    e.preventDefault();
    mainInput.focus();
    mainInput.select();
    return;
  }
  if (e.key === "Escape") {
    if (document.querySelector(".pop-menu.open")) { closeAllMenus(); return; }
    if (state.seqOpen) {
      state.seqOpen = false;
      document.getElementById("seq-modal").classList.remove("open");
      return;
    }
    if (inInput) { document.activeElement.blur(); return; }
    if (state.selectedId != null) { selectFlowById(null); return; }
    return;
  }
  if (inInput || state.seqOpen) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const all = (!state.ended && state.data && Array.isArray(state.data.flows)) ? state.data.flows : [];
    const vis = computeVisibleFlows(all);
    if (!vis.length) return;
    e.preventDefault();
    const idx = vis.findIndex(f => f.id === state.selectedId);
    const nextIdx = idx < 0
      ? (e.key === "ArrowDown" ? 0 : vis.length - 1)
      : Math.max(0, Math.min(vis.length - 1, idx + (e.key === "ArrowDown" ? 1 : -1)));
    selectFlowById(vis[nextIdx].id);
    const row = document.querySelector(`#table-body tr[data-id="${vis[nextIdx].id}"]`);
    if (row) row.scrollIntoView({ block: "nearest" });
  }
});

function sameIdList(a, b) {
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function mergeLoadedSides(oldFlow, f) {
  if (!oldFlow || !oldFlow._bodyLoaded) return;
  if (f.request_body_spilled) {
    const reqKeys = [
      "request_body", "request_body_pretty", "request_body_kind", "request_form_rows",
      "request_hex_b64", "request_raw_len", "request_truncated", "request_expired",
      "request_encoding_error", "graphql_op"
    ];
    for (const k of reqKeys) {
      if (oldFlow[k] !== undefined) f[k] = oldFlow[k];
    }
    f.request_body_spilled = false;
  }
  if (f.response_body_spilled) {
    const resKeys = [
      "response_body", "response_body_pretty", "response_body_kind",
      "response_hex_b64", "response_raw_len", "response_truncated", "response_expired",
      "response_encoding_error", "response_image_data_url", "response_image_dims",
      "messages", "message_items", "messages_truncated"
    ];
    for (const k of resKeys) {
      if (oldFlow[k] !== undefined) f[k] = oldFlow[k];
    }
    f.response_body_spilled = false;
  }
  f._bodyLoaded = !f.request_body_spilled && !f.response_body_spilled;
}

function applyShareUpdate(prevData, next) {
  const prev = (prevData && Array.isArray(prevData.flows)) ? prevData : null;
  const prevIds = prev ? (Array.isArray(prev.ids) ? prev.ids : prev.flows.map(f => f.id)) : [];
  const nextIds = Array.isArray(next.ids) ? next.ids : (Array.isArray(next.flows) ? next.flows.map(f => f.id) : []);

  if (prev && next.incremental && (!next.flows || next.flows.length === 0)
      && sameIdList(prevIds, nextIds) && (next.omitted || 0) === (prev.omitted || 0)
      && !!next.redacted === !!prev.redacted) {
    if (next.rev != null) prev.rev = next.rev;
    if (next.expires != null) prev.expires = next.expires;
    return { data: prev, changed: false, needFullSync: false };
  }
  if (prev && !next.incremental && next.rev != null && next.rev === prev.rev
      && sameIdList(prevIds, nextIds) && (next.omitted || 0) === (prev.omitted || 0)
      && !!next.redacted === !!prev.redacted) {
    if (next.expires != null) prev.expires = next.expires;
    return { data: prev, changed: false, needFullSync: false };
  }

  let mergedFlows = [];
  let needFullSync = false;
  if (next.incremental && prev) {
    const map = new Map(prev.flows.map(f => [f.id, f]));
    for (const f of (next.flows || [])) {
      mergeLoadedSides(map.get(f.id), f);
      map.set(f.id, f);
    }
    if (Array.isArray(next.ids)) {
      needFullSync = next.ids.some(id => !map.has(id));
      mergedFlows = next.ids.map(id => map.get(id)).filter(Boolean);
    } else {
      mergedFlows = Array.from(map.values()).sort((a, b) => a.id - b.id);
    }
  } else {
    const prevMap = new Map(prev ? prev.flows.map(f => [f.id, f]) : []);
    const inFlows = Array.isArray(next.flows) ? next.flows : [];
    for (const f of inFlows) mergeLoadedSides(prevMap.get(f.id), f);
    if (Array.isArray(next.ids)) {
      const inMap = new Map(inFlows.map(f => [f.id, f]));
      mergedFlows = next.ids.map(id => inMap.get(id)).filter(Boolean);
    } else {
      mergedFlows = inFlows;
    }
  }

  const liveIds = new Set(mergedFlows.map(f => f.id));
  if (state.selectedId != null && !liveIds.has(state.selectedId)) state.selectedId = null;
  if (state.baselineId != null && !liveIds.has(state.baselineId)) state.baselineId = null;
  for (const k of Array.from(state.localPins.keys())) {
    if (!liveIds.has(k)) state.localPins.delete(k);
  }

  const outData = Object.assign({}, next, {
    ids: Array.isArray(next.ids) ? next.ids : mergedFlows.map(f => f.id),
    flows: mergedFlows
  });
  return { data: outData, changed: true, needFullSync };
}

function initTouchSheetGestures() {
  const modalBackdrop = document.getElementById("seq-modal");
  const modalBox = document.getElementById("seq-modal-box");
  const drawer = document.getElementById("facet-drawer");
  const isMobile = () => window.matchMedia && window.matchMedia("(max-width: 860px)").matches;
  const reducedMotion = () => window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const rubberband = (offset, dim) => {
    const c = 0.55;
    const d = Math.max(120, dim || 280);
    const abs = Math.abs(offset);
    return Math.sign(offset) * ((abs * d * c) / (d + abs * c));
  };
  const project = (velocity, decelRate) => (velocity / 1000) * decelRate / (1 - decelRate);

  const attachSheetDrag = (target, opts) => {
    if (!target) return;
    let active = null;
    target.addEventListener("pointerdown", (e) => {
      if (!isMobile() || (e.pointerType !== "touch" && e.pointerType !== "pen" && e.button !== 0)) return;
      if (opts.canStart && !opts.canStart(e)) return;
      active = {
        id: e.pointerId,
        startY: e.clientY,
        startX: e.clientX,
        lastY: e.clientY,
        lastT: e.timeStamp || Date.now(),
        vy: 0,
        dragging: false,
      };
      opts.element().style.transition = "none";
    });
    target.addEventListener("pointermove", (e) => {
      if (!active || e.pointerId !== active.id) return;
      const dx = e.clientX - active.startX;
      const dy = e.clientY - active.startY;
      if (!active.dragging) {
        if (Math.abs(dy) < 8 || Math.abs(dy) < Math.abs(dx)) return;
        if (opts.canDrag && !opts.canDrag(dy)) {
          active = null;
          return;
        }
        active.dragging = true;
      }
      const now = e.timeStamp || Date.now();
      const dt = Math.max(1, now - active.lastT);
      active.vy = ((e.clientY - active.lastY) / dt) * 1000;
      active.lastY = e.clientY;
      active.lastT = now;
      const el = opts.element();
      const dim = el.offsetHeight || 280;
      const offset = opts.mapOffset(dy, dim, rubberband);
      el.style.transform = `translate3d(0, ${offset.toFixed(1)}px, 0)`;
    });
    const finish = (e) => {
      if (!active || e.pointerId !== active.id) return;
      const wasDragging = active.dragging;
      const dy = e.clientY - active.startY;
      const vy = active.vy;
      active = null;
      const el = opts.element();
      if (!wasDragging) {
        el.style.transition = "";
        return;
      }
      const proj = project(vy, 0.998);
      if (opts.shouldDismiss(dy, dy + proj)) {
        el.style.transform = "";
        el.style.transition = "";
        opts.dismiss();
      } else {
        el.style.transition = reducedMotion() ? "none" : "transform 260ms cubic-bezier(0.22, 1, 0.36, 1)";
        el.style.transform = "translate3d(0, 0, 0)";
        window.setTimeout(() => {
          el.style.transform = "";
          el.style.transition = "";
        }, reducedMotion() ? 0 : 270);
      }
    };
    target.addEventListener("pointerup", finish);
    target.addEventListener("pointercancel", finish);
  };

  if (modalBox) {
    attachSheetDrag(modalBox, {
      element: () => modalBox,
      canStart: (e) => {
        if (!state.seqOpen) return false;
        const head = e.target && e.target.closest ? e.target.closest(".modal-head") : null;
        return Boolean(head && !e.target.closest("button, input, select, a"));
      },
      canDrag: (dy) => dy > 0 || modalBox.scrollTop <= 0,
      mapOffset: (dy, dim, rb) => (dy < 0 ? rb(dy, dim) : dy),
      shouldDismiss: (dy, projected) => dy > 72 || projected > 160,
      dismiss: () => {
        state.seqOpen = false;
        if (modalBackdrop) modalBackdrop.classList.remove("open");
      },
    });
  }

  if (drawer) {
    attachSheetDrag(drawer, {
      element: () => drawer,
      canStart: (e) => {
        if (!state.facetOpen) return false;
        return !(e.target && e.target.closest && e.target.closest("input, select, a"));
      },
      canDrag: (dy) => dy < 0 && drawer.scrollTop + drawer.clientHeight >= drawer.scrollHeight - 4,
      mapOffset: (dy, dim, rb) => (dy > 0 ? rb(dy, dim) : dy),
      shouldDismiss: (dy, projected) => dy < -56 || projected < -130,
      dismiss: () => {
        state.facetOpen = false;
        renderAll();
      },
    });
  }
}

initSplitter();
initTouchSheetGestures();
initHexWidthObserver();
renderAll();

if (LIVE) {
  let timer = null;
  const poll = async (forceFull) => {
    try {
      const sep = LIVE.includes("?") ? "&" : "?";
      const curRev = (!forceFull && state.data && state.data.rev) ? state.data.rev : 0;
      const url = curRev ? `${LIVE}${sep}since=${curRev}` : LIVE;
      const res = await fetch(url, { cache: "no-store" });
      if (res.status === 404 || res.status === 410) {
        if (!state.ended) {
          state.ended = true;
          renderAll();
        }
        clearInterval(timer);
        return;
      }
      if (!res.ok) return;
      const next = await res.json();
      const upd = applyShareUpdate(state.data, next);
      state.data = upd.data;
      if (upd.needFullSync && !forceFull) {
        await poll(true);
        return;
      }
      if (upd.changed) renderAll();
    } catch (_) {}
  };
  timer = setInterval(() => poll(false), 2000);
}
</script>
</body>
</html>
"##;

pub fn expired_page(zh: bool) -> String {
    let title = if zh { "分享已结束" } else { "Share ended" };
    let body = if zh {
        "这个分享地址已经停止，或超过了有效期。"
    } else {
        "This share link was stopped, or it is past its expiry."
    };
    format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><link rel=\"icon\" href=\"data:,\"><title>{title}</title></head><body style=\"background:#0d1017;color:#e2e8f0;font:16px sans-serif;padding:24px\"><h1>{title}</h1><p>{body}</p></body></html>",
        lang = if zh { "zh-CN" } else { "en" },
    )
}

pub fn prefers_zh(accept_language: Option<&str>) -> bool {
    let primary = accept_language
        .unwrap_or("")
        .split(',')
        .next()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    primary.is_empty() || primary.to_ascii_lowercase().starts_with("zh")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_paths_accept_only_the_id() {
        let id = "550e8400-e29b-41d4-a716-446655440000";
        assert!(valid_id(id));
        assert_eq!(
            parse_share_path(&format!("/s/{id}")),
            Some((id.into(), SharePath::Page))
        );
        assert_eq!(
            parse_share_path(&format!("/s/{id}/flows.json")),
            Some((id.into(), SharePath::Data { since: None }))
        );
        assert_eq!(
            parse_share_path(&format!("/s/{id}/flows.json?since=42")),
            Some((id.into(), SharePath::Data { since: Some(42) }))
        );
        assert_eq!(
            parse_share_path(&format!("/s/{id}/flows/7.json")),
            Some((id.into(), SharePath::FlowBody(7)))
        );
        assert!(parse_share_path("/s/not-a-uuid").is_none());
        assert!(parse_share_path("/zniff").is_none());
        assert!(parse_share_path(&format!("http://example.com/s/{id}")).is_none());
    }

    #[test]
    fn grant_ends_at_the_deadline() {
        let share = LiveShare {
            id: "550e8400-e29b-41d4-a716-446655440000".into(),
            expires: UNIX_EPOCH + std::time::Duration::from_secs(100),
            filter: "header:cookie".into(),
            redact: RedactOptions::default(),
        };
        assert!(grant_ok(
            &share,
            &share.id,
            UNIX_EPOCH + std::time::Duration::from_secs(99)
        ));
        assert!(!grant_ok(
            &share,
            &share.id,
            UNIX_EPOCH + std::time::Duration::from_secs(100)
        ));
        assert!(!grant_ok(&share, "other", UNIX_EPOCH));
    }

    #[test]
    fn page_escapes_a_script_in_the_body() {
        let json = document_from_body("</script><script>alert(1)</script>");
        let html = page(&json, "", true);
        assert!(!html.contains("</script><script>"), "{html}");
        assert!(html.contains("\\u003c"));
    }

    fn document_from_body(body: &str) -> String {
        let doc = ShareDoc {
            expires: 0,
            filter: String::new(),
            redacted: false,
            omitted: 0,
            rev: 1,
            incremental: false,
            ids: vec![1],
            flows: vec![ShareFlow {
                id: 1,
                method: "GET".into(),
                status: Some(200),
                protocol: "HTTP/1.1".into(),
                host: "example.test".into(),
                path: "/".into(),
                url: "http://example.test/".into(),
                started: "00:00:00.000".into(),
                gap: "0 ms".into(),
                elapsed: "10 ms".into(),
                size: "12 B".into(),
                response_bytes: 12,
                ttfb_ms: Some(4),
                total_ms: Some(10),
                request_headers: vec![("Cookie".into(), "<script>".into())],
                response_body: body.into(),
                ..ShareFlow::default()
            }],
        };
        serde_json::to_string(&doc).unwrap()
    }

    #[test]
    fn redact_sse_event_stream_sanitizes_data_before_extracting_messages() {
        let mut session = crate::session::Session::default();
        let id = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "GET".into(),
            host: "stream.example.com".into(),
            path: "/v1/events".into(),
            url: "https://stream.example.com/v1/events".into(),
            request_headers: vec![],
        });
        session.set_response(
            id,
            200,
            vec![(
                "Content-Type".into(),
                "text/event-stream; charset=utf-8".into(),
            )],
            None,
        );
        let sse_raw = concat!(
            "event: auth\n",
            "id: 1\n",
            "data: {\"access_token\":\"tok_live_123\",\"user\":\"alice\"}\n\n",
            "event: redirect\n",
            "data: https://app.example.com/cb?api_key=key_999&ok=1\n\n",
            "event: multiline\n",
            "data: {\n",
            "data:   \"secret\": \"multi_sec\",\n",
            "data:   \"step\": 2\n",
            "data: }\n\n",
            "data: [DONE]\n\n"
        );
        session.append_body(id, Direction::Response, sse_raw.as_bytes());
        session.mark_finished(id);

        let flow = session.hydrated(id).unwrap();
        let opts = RedactOptions::new(true, "");
        let (sanitized, rep) = redact_flow(&flow, &opts);
        assert_eq!(rep.redacted_body_fields, 3);
        assert!(!rep.unsanitizable_res_body);

        let body_text = std::str::from_utf8(&sanitized.response_body).unwrap();
        assert!(!body_text.contains("tok_live_123"), "{body_text}");
        assert!(!body_text.contains("key_999"), "{body_text}");
        assert!(!body_text.contains("multi_sec"), "{body_text}");
        assert!(body_text.contains("data: [DONE]"), "{body_text}");

        // Extracted SSE messages in share JSON & body doc must already be redacted.
        let doc_json =
            document_with_redact(std::slice::from_ref(&flow), SystemTime::now(), "", &opts);
        assert!(!doc_json.contains("tok_live_123"), "{doc_json}");
        assert!(!doc_json.contains("key_999"), "{doc_json}");
        assert!(!doc_json.contains("multi_sec"), "{doc_json}");
        let parsed_doc: InboundShare = parse_inbound_share(doc_json.as_bytes()).unwrap();
        assert_eq!(parsed_doc.flows.len(), 1);
        assert!(
            parsed_doc.flows[0]
                .messages
                .iter()
                .any(|m| m.contains("[REDACTED]") && m.contains("alice")),
            "messages: {:?}",
            parsed_doc.flows[0].messages
        );

        let body_doc = flow_body_document_with_redact(&flow, &opts);
        assert!(!body_doc.contains("tok_live_123"), "{body_doc}");
        assert!(!body_doc.contains("multi_sec"), "{body_doc}");

        // Idempotency on Pass 2
        let (sanitized2, rep2) = redact_flow(&sanitized, &opts);
        assert_eq!(rep2.total_redacted(), 0);
        assert_eq!(sanitized2.response_body, sanitized.response_body);
    }

    #[test]
    fn share_page_js_supports_note_graphql_op_messages_body_and_comment_search() {
        let html = page("{\"flows\":[]}", "", false);
        assert!(html.contains("function extractGraphqlOps(flow) {"));
        assert!(html.contains("tok.startsWith(\"note:\") || tok.startsWith(\"comment:\")"));
        assert!(html.contains(
            "tok.startsWith(\"op:\") || tok.startsWith(\"gql:\") || tok.startsWith(\"operation:\")"
        ));
        assert!(html.contains("flow.messages || []"));
        assert!(html.contains("host.includes(p) || path.includes(p) || comment.includes(p)"));
    }

    #[test]
    fn share_document_includes_rich_parity_fields_and_stays_inbound_compatible() {
        let mut session = crate::session::Session::default();
        let id = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::WebSocket,
            method: "POST".into(),
            host: "api.example.com".into(),
            path: "/graphql".into(),
            url: "https://api.example.com/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.set_client_ip(id, "127.0.0.1 (curl)");
        session.set_conn_info(
            id,
            crate::session::ConnInfo {
                dns_ms: Some(12),
                tcp_ms: Some(18),
                tls_ms: Some(25),
                reused: false,
                server_addr: "93.184.216.34:443".into(),
                tls_version: "TLSv1.3".into(),
                client_cert: String::new(),
                dialed_before_start: false,
            },
        );
        session.set_comment(id, "checkout step");
        session.set_rule_hit(id, "map-local 200");
        session.append_body(
            id,
            Direction::Request,
            br#"{"operationName":"GetUserProfile","query":"query GetUserProfile($id: ID!) { user(id: $id) { id } }","variables":{"id":"42"}}"#,
        );
        session.set_response(
            id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(id, Direction::Response, br#"{"data":{"user":{"id":"42"}}}"#);
        for idx in 0..205 {
            let dir = if idx % 2 == 0 {
                Direction::Request
            } else {
                Direction::Response
            };
            let kind = match idx % 3 {
                0 => "文本",
                1 => "二进制",
                _ => "Ping",
            };
            session.add_message(id, dir, kind, format!("frame-{idx}"));
        }
        session.mark_finished(id);

        let mut flow = session.hydrated(id).unwrap();
        flow.pinned = true;
        flow.response_at = Some(flow.started + std::time::Duration::from_millis(90));
        flow.finished_at = Some(flow.started + std::time::Duration::from_millis(120));

        let doc_str = document_with_redact(
            std::slice::from_ref(&flow),
            SystemTime::now(),
            "",
            &RedactOptions::default(),
        );
        let doc_val: serde_json::Value = serde_json::from_str(&doc_str).unwrap();
        let f = &doc_val["flows"][0];
        assert_eq!(f["client_ip"], "127.0.0.1 (curl)");
        assert_eq!(f["pinned"], true);
        assert_eq!(f["graphql_op"], "GetUserProfile");
        assert_eq!(f["request_body_kind"], "graphql");
        assert_eq!(f["response_body_kind"], "json");
        assert_eq!(f["conn_info"]["reused"], false);
        assert_eq!(f["conn_info"]["tls_version"], "TLSv1.3");
        assert_eq!(f["conn_info"]["server_addr"], "93.184.216.34:443");
        assert_eq!(f["conn_info"]["dns_ms"], 12);
        assert_eq!(f["conn_info"]["tcp_ms"], 18);
        assert_eq!(f["conn_info"]["tls_ms"], 25);
        assert_eq!(f["conn_info"]["wait_ms"], 35);
        assert_eq!(f["conn_info"]["download_ms"], 30);
        assert_eq!(f["messages"].as_array().unwrap().len(), 200);
        assert_eq!(f["message_items"].as_array().unwrap().len(), 200);
        assert_eq!(f["messages_truncated"], true);
        assert_eq!(f["message_items"][0]["dir"], "up");
        assert_eq!(f["message_items"][0]["kind"], "text");
        assert_eq!(f["message_items"][1]["dir"], "down");
        assert_eq!(f["message_items"][1]["kind"], "binary");
        assert_eq!(f["message_items"][2]["kind"], "control");

        // InboundShare & InboundBody remain 100% backwards-compatible
        let inbound = parse_inbound_share(doc_str.as_bytes()).expect("valid InboundShare");
        assert_eq!(inbound.flows.len(), 1);
        assert_eq!(inbound.flows[0].messages.len(), 200);

        let body_str = flow_body_document_with_redact(&flow, &RedactOptions::default());
        let inbound_body = parse_inbound_body(body_str.as_bytes()).expect("valid InboundBody");
        assert_eq!(inbound_body.messages.len(), 200);
        assert!(inbound_body.request_body.contains("GetUserProfile"));
    }

    #[test]
    fn share_flow_decodes_protobuf_msgpack_form_hex_and_safe_images_with_redaction() {
        let mut session = crate::session::Session::default();

        // 1. Form + MessagePack with redaction
        let f_msgpack = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "POST".into(),
            host: "rpc.example.com".into(),
            path: "/login".into(),
            url: "https://rpc.example.com/login".into(),
            request_headers: vec![(
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            )],
        });
        session.append_body(
            f_msgpack,
            Direction::Request,
            b"user=alice&password=super_secret_pw",
        );
        // MessagePack fixmap(2): {"ok": true, "access_token": "mp_secret_123"}
        let mp_bytes: &[u8] = &[
            0x82, 0xa2, b'o', b'k', 0xc3, 0xac, b'a', b'c', b'c', b'e', b's', b's', b'_', b't',
            b'o', b'k', b'e', b'n', 0xad, b'm', b'p', b'_', b's', b'e', b'c', b'r', b'e', b't',
            b'_', b'1', b'2', b'3',
        ];
        session.set_response(
            f_msgpack,
            200,
            vec![("Content-Type".into(), "application/x-msgpack".into())],
            None,
        );
        session.append_body(f_msgpack, Direction::Response, mp_bytes);
        session.mark_finished(f_msgpack);

        // 2. Protobuf response + Hex preview
        let f_pb = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "POST".into(),
            host: "grpc.example.com".into(),
            path: "/pkg.Svc/Call".into(),
            url: "https://grpc.example.com/pkg.Svc/Call".into(),
            request_headers: vec![("Content-Type".into(), "application/grpc".into())],
        });
        // gRPC frame: 0x00 (uncompressed) + len 7 + field 1 string "hello" (0x0a 0x05 "hello")
        let grpc_frame: &[u8] = &[
            0x00, 0x00, 0x00, 0x00, 0x07, 0x0a, 0x05, b'h', b'e', b'l', b'l', b'o',
        ];
        session.set_response(
            f_pb,
            200,
            vec![("Content-Type".into(), "application/grpc+proto".into())],
            None,
        );
        session.append_body(f_pb, Direction::Response, grpc_frame);
        session.mark_finished(f_pb);

        // 3. Safe raster PNG vs unsafe SVG
        let f_png = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "cdn.example.com".into(),
            path: "/dot.png".into(),
            url: "https://cdn.example.com/dot.png".into(),
            request_headers: vec![],
        });
        let mut png_bytes = vec![
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x08,
        ];
        png_bytes.extend_from_slice(&[0u8; 12]);
        session.set_response(
            f_png,
            200,
            vec![("Content-Type".into(), "image/png".into())],
            None,
        );
        session.append_body(f_png, Direction::Response, &png_bytes);
        session.mark_finished(f_png);

        let f_svg = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "cdn.example.com".into(),
            path: "/xss.svg".into(),
            url: "https://cdn.example.com/xss.svg".into(),
            request_headers: vec![],
        });
        session.set_response(
            f_svg,
            200,
            vec![("Content-Type".into(), "image/svg+xml".into())],
            None,
        );
        session.append_body(
            f_svg,
            Direction::Response,
            br#"<svg onload="alert(1)"></svg>"#,
        );
        session.mark_finished(f_svg);

        let flows = [f_msgpack, f_pb, f_png, f_svg]
            .into_iter()
            .map(|id| session.hydrated(id).unwrap())
            .collect::<Vec<_>>();

        let redact = RedactOptions::new(true, "");
        let doc_str = document_with_redact(&flows, SystemTime::now(), "", &redact);
        let v: serde_json::Value = serde_json::from_str(&doc_str).unwrap();

        // Check form rows & redacted MessagePack pretty JSON
        let j_mp = &v["flows"][0];
        assert_eq!(j_mp["request_body_kind"], "form");
        let form_rows = j_mp["request_form_rows"].as_array().unwrap();
        assert!(form_rows.iter().any(|r| r[0] == "user" && r[1] == "alice"));
        assert!(
            form_rows
                .iter()
                .any(|r| r[0] == "password" && r[1] == "[REDACTED]")
        );
        assert_eq!(j_mp["response_body_kind"], "msgpack");
        let mp_pretty = j_mp["response_body_pretty"].as_str().unwrap();
        assert!(mp_pretty.contains("\"ok\": true"), "{mp_pretty}");
        assert!(mp_pretty.contains("[REDACTED]"), "{mp_pretty}");
        assert!(!mp_pretty.contains("mp_secret_123"), "{mp_pretty}");

        // Check Protobuf wire decode + hex b64
        let j_pb = &v["flows"][1];
        assert_eq!(j_pb["response_body_kind"], "protobuf");
        assert!(
            j_pb["response_body_pretty"]
                .as_str()
                .unwrap()
                .contains("hello")
        );
        assert!(!j_pb["response_hex_b64"].as_str().unwrap().is_empty());

        // Check PNG allowed vs SVG blocked from inline data URL
        let j_png = &v["flows"][2];
        assert_eq!(j_png["response_body_kind"], "image");
        assert!(
            j_png["response_image_data_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(j_png["response_image_dims"], serde_json::json!([16, 8]));

        let j_svg = &v["flows"][3];
        assert!(j_svg.get("response_image_data_url").is_none());

        // Strict mode omits binary image data URL and hex bytes completely
        let strict = RedactOptions::new(true, "@strict");
        let strict_str = document_with_redact(&flows, SystemTime::now(), "", &strict);
        let sv: serde_json::Value = serde_json::from_str(&strict_str).unwrap();
        assert!(sv["flows"][2].get("response_image_data_url").is_none());
        assert!(sv["flows"][2].get("response_hex_b64").is_none());
        assert!(!strict_str.contains("mp_secret_123"));
    }

    #[test]
    fn share_spilled_and_evicted_bodies_serialize_cleanly() {
        let mut session = crate::session::Session::default();
        let id = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "POST".into(),
            host: "spill.example.com".into(),
            path: "/upload".into(),
            url: "https://spill.example.com/upload".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        let big_json = format!("{{\"payload\":\"{}\"}}", "a".repeat(24 * 1024));
        session.append_body(id, Direction::Request, big_json.as_bytes());
        session.set_response(id, 200, vec![], None);
        session.mark_finished(id);

        // Raw flow in session has request_spill.is_some() and empty inline request_body
        let raw_flow = session.get(id).unwrap().clone();
        assert!(raw_flow.request_spill.is_some());
        let lazy_doc = document_since_with_redact(
            std::slice::from_ref(&raw_flow),
            SystemTime::now(),
            "",
            1,
            None,
            &RedactOptions::default(),
        );
        let lv: serde_json::Value = serde_json::from_str(&lazy_doc).unwrap();
        assert_eq!(lv["flows"][0]["request_body_spilled"], true);
        assert_eq!(lv["flows"][0]["request_body"], "");

        // Hydrated flow body endpoint includes full pretty JSON & hex preview
        let hydrated = session.hydrated(id).unwrap();
        let body_doc = flow_body_document_with_redact(&hydrated, &RedactOptions::default());
        let bv: serde_json::Value = serde_json::from_str(&body_doc).unwrap();
        assert!(
            bv["request_body_pretty"]
                .as_str()
                .unwrap()
                .contains("\"payload\"")
        );
        assert_eq!(bv["request_raw_len"], big_json.len());
        assert!(!bv["request_hex_b64"].as_str().unwrap().is_empty());

        // Simulated rotated spill ring (expired) marks request_body_spilled = false and surfaces note
        let mut evicted = raw_flow;
        evicted.set_request_expired(Some(big_json.len()));
        let ev_doc = document_since_with_redact(
            &[evicted],
            SystemTime::now(),
            "",
            2,
            None,
            &RedactOptions::default(),
        );
        let ev: serde_json::Value = serde_json::from_str(&ev_doc).unwrap();
        assert_eq!(ev["flows"][0]["request_body_spilled"], false);
        assert_eq!(ev["flows"][0]["request_expired"], big_json.len());
        assert!(
            ev["flows"][0]["request_body"]
                .as_str()
                .unwrap()
                .contains("reclaimed")
        );
    }

    #[test]
    fn share_page_html_has_parity_controls_and_strict_sandbox_iframe() {
        let html_zh = export_html(&[], "", &RedactOptions::default(), true);
        assert!(html_zh.contains("lang=\"zh-CN\""));
        assert!(html_zh.contains("--fg-muted: #98989d"));
        assert!(html_zh.contains("--fg-muted: #6e6e73"));
        assert!(html_zh.contains("backdrop-filter: blur(20px) saturate(180%)"));
        assert!(html_zh.contains("prefers-reduced-transparency: reduce"));
        assert!(html_zh.contains("prefers-contrast: more"));
        assert!(html_zh.contains("initTouchSheetGestures"));
        assert!(html_zh.contains("id=\"theme-seg\""));
        assert!(html_zh.contains("id=\"lang-seg\""));
        assert!(html_zh.contains("id=\"summary-btn\""));
        assert!(html_zh.contains("id=\"seq-top-btn\""));
        assert!(html_zh.contains("id=\"sub-filter-input\""));
        assert!(html_zh.contains("id=\"merge-sub-btn\""));
        assert!(html_zh.contains("id=\"facet-btn\""));
        assert!(html_zh.contains("id=\"col-btn\""));
        assert!(html_zh.contains("function buildFetch(flow)"));
        assert!(html_zh.contains("function buildPythonRequests(flow)"));
        assert!(html_zh.contains("function buildRustReqwest(flow)"));
        assert!(html_zh.contains("function buildGoHttp(flow)"));
        assert!(html_zh.contains("function buildTsInterface(flow)"));
        assert!(html_zh.contains("function buildRustStruct(flow)"));
        assert!(html_zh.contains("function annotateValue(rawVal)"));
        assert!(html_zh.contains("function formatHexDump(b64, cols)"));
        assert!(html_zh.contains("sandbox=\"\" referrerpolicy=\"no-referrer\""));
        assert!(!html_zh.contains("allow-scripts"));
        assert!(!html_zh.contains("allow-same-origin"));

        let html_en = page(
            "{\"flows\":[]}",
            "/s/550e8400-e29b-41d4-a716-446655440000/flows.json",
            false,
        );
        assert!(html_en.contains("lang=\"en\""));
        assert!(html_en.contains("const DEFAULT_ZH = false;"));
    }

    #[test]
    fn share_page_js_uses_rev_incremental_ids_protocol_and_rust_keyword_escapes() {
        let html = page(
            "{\"flows\":[]}",
            "/s/550e8400-e29b-41d4-a716-446655440000/flows.json",
            true,
        );
        assert!(html.contains("function applyShareUpdate(prevData, next)"));
        assert!(html.contains("function matchHeaderTerm(allH, raw)"));
        assert!(html.contains("splitPair(\"=\", false) || splitPair(\":\", true)"));
        assert!(html.contains("return hn === name && (!val || hv.includes(val));"));
        assert!(html.contains("token: \"status:4xx|5xx|err\""));
        assert!(html.contains("label: tr(\"出错\", \"Errors\")"));
        assert!(html.contains("state.data.rev"));
        assert!(html.contains("${LIVE}${sep}since=${curRev}"));
        assert!(html.contains("next.incremental"));
        assert!(html.contains("Array.isArray(next.ids)"));
        assert!(html.contains("if (upd.changed) renderAll();"));
        assert!(!html.contains("state.data.seq"));
        assert!(!html.contains("next.seq"));
        assert!(html.contains("id=\"table-colgroup\""));
        assert!(html.contains("const RUST_KEYWORDS = new Set("));
        assert!(html.contains("ident = `r#${ident}`"));
        assert!(html.contains("onlyHostFilter(flow.host)"));
        assert!(html.contains(".code-viewer.hex-dump"));
        assert!(html.contains("w >= 980 ? 32 : 16"));
        assert!(html.contains("prefers-reduced-motion: reduce"));
        assert!(html.contains("execCommand"));
        assert!(html.contains("100dvh"));
    }

    #[test]
    fn html_export_renders_session_marker_rows() {
        let mut session = crate::session::Session::default();
        let m_id = session.add_marker("Start login");
        let flows = vec![session.get(m_id).unwrap().clone()];
        let html = export_html(&flows, "", &RedactOptions::default(), false);
        assert!(html.contains("\"is_marker\":true"));
        assert!(html.contains("Start login"));
        assert!(html.contains("class=\"marker-row\""));
    }

    #[test]
    fn share_body_single_pass_and_page_escaping_behave_accurately() {
        let valid = "你好".repeat(BODY_CHARS + 5);
        let clipped = share_body(valid.as_bytes(), false);
        assert!(clipped.ends_with("\n…"));
        assert_eq!(
            clipped.strip_suffix("\n…").unwrap().chars().count(),
            BODY_CHARS
        );

        let mut mostly_invalid = vec![0xffu8; 100];
        mostly_invalid[..4].copy_from_slice(b"test");
        assert_eq!(share_body(&mostly_invalid, false), "[100 bytes]");

        let (_, pretty, kind, parsed) = share_body_bundle(
            br#"{"query":"query Viewer { ok }"}"#,
            false,
            None,
            Some("application/json"),
            None,
        );
        assert_eq!(kind, "graphql");
        assert!(parsed.is_some());
        assert!(pretty.contains("Viewer"));

        let escaped = page(
            r#"{"xss":"</script>\u2028"}"#.replace("\\u2028", "\u{2028}").as_str(),
            r#"/s/id/flows.json"a\<b"#,
            false,
        );
        assert!(escaped.contains("\\u003c/script>\\u2028"));
        assert!(escaped.contains("/s/id/flows.json\\\"a\\\\b"));
    }
}
