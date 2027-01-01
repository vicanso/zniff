use self::format::{
    extract_form_rows, extract_hex_b64, extract_messages_bundle, extract_safe_image_preview,
    share_body_bundle, share_flow,
};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(target_arch = "wasm32"))]
use ring::rand::{SecureRandom, SystemRandom};

pub use crate::redact::*;
use crate::session::Flow;

mod format;
mod viewer;

pub use self::viewer::{expired_page, page, prefers_zh};

#[cfg(test)]
mod share_tests;

/// Newest flows kept in one share document.
pub(crate) const FLOW_CAP: usize = 400;
/// Characters of one body included in the share.
pub(super) const BODY_CHARS: usize = 16_000;
/// Maximum WebSocket frames or SSE events included per shared flow.
pub(super) const MESSAGE_CAP: usize = 200;
/// Raw bytes encoded as base64 for 16/32-byte hex dump preview.
pub(super) const HEX_PREVIEW_CAP: usize = 4_096;
/// Maximum raster image byte size embedded inline as a `data:` URL.
pub(super) const IMAGE_INLINE_CAP: usize = 256 * 1024;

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
pub(super) struct ShareDoc {
    pub(super) expires: u64,
    pub(super) filter: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) redacted: bool,
    pub(super) omitted: usize,
    pub(super) rev: u64,
    pub(super) incremental: bool,
    pub(super) ids: Vec<u64>,
    pub(super) flows: Vec<ShareFlow>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ShareConnInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reused: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) tls_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) client_cert: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) server_addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dns_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tcp_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tls_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) download_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ShareMessage {
    pub(super) dir: String,
    pub(super) kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) label: String,
    pub(super) text: String,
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
pub(super) struct ShareFlow {
    pub(super) id: u64,
    pub(super) method: String,
    pub(super) status: Option<u16>,
    pub(super) error: Option<String>,
    pub(super) protocol: String,
    pub(super) host: String,
    pub(super) path: String,
    pub(super) url: String,
    pub(super) started: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub(super) started_ms: u64,
    pub(super) gap: String,
    pub(super) elapsed: String,
    pub(super) slow: bool,
    pub(super) size: String,
    pub(super) request_bytes: u64,
    pub(super) response_bytes: u64,
    pub(super) ttfb_ms: Option<u128>,
    pub(super) total_ms: Option<u128>,
    pub(super) pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) color: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) is_marker: bool,
    pub(super) rule_hit: String,
    pub(super) comment: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) client_ip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) relay_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) graphql_op: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) conn_info: Option<ShareConnInfo>,
    pub(super) query: Vec<(String, String)>,
    pub(super) request_headers: Vec<(String, String)>,
    pub(super) response_headers: Vec<(String, String)>,
    pub(super) request_body_spilled: bool,
    pub(super) response_body_spilled: bool,
    pub(super) request_body: String,
    pub(super) request_body_pretty: String,
    pub(super) response_body: String,
    pub(super) response_body_pretty: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) request_body_kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) response_body_kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) request_form_rows: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) request_hex_b64: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) response_hex_b64: String,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub(super) request_raw_len: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub(super) response_raw_len: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) request_truncated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) response_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) request_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) response_expired: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) request_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) response_encoding_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) response_image_data_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) response_image_dims: Option<(u32, u32)>,
    pub(super) messages: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) message_items: Vec<ShareMessage>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) messages_truncated: bool,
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
