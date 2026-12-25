//! Incremental mobile-to-desktop flow and deferred body delta types, parsers, and `Session` reducers.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use zniff_core::proxy::Hub;
use zniff_core::session::{
    BODY_CAP, ConnInfo, Direction, FlowDraft, Message, Protocol, Session, base64_decode,
};

use crate::mobile_sync::{BodyRequestCallback, PairedDevicePublic};

pub const MAX_SYNC_BATCH_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SYNC_BATCH_ITEMS: usize = 500;
pub const MAX_SYNC_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SyncApiError {
    pub status: u16,
    pub reason: &'static str,
    pub message: String,
}

impl SyncApiError {
    pub fn new(status: u16, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            reason,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SyncConnInfoInput {
    #[serde(default)]
    pub dns_ms: Option<u64>,
    #[serde(default)]
    pub tcp_ms: Option<u64>,
    #[serde(default)]
    pub tls_ms: Option<u64>,
    #[serde(default)]
    pub reused: bool,
    #[serde(default)]
    pub server_addr: String,
    #[serde(default)]
    pub tls_version: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SyncMessageInput {
    Line(String),
    Structured {
        direction: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        text: String,
    },
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SyncFlowDelta {
    #[serde(default, alias = "remote_id")]
    pub id: u64,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub request_headers: Vec<(String, String)>,
    #[serde(default)]
    pub response_headers: Vec<(String, String)>,
    #[serde(default)]
    pub request_body: Option<String>,
    #[serde(default)]
    pub request_body_b64: Option<String>,
    #[serde(default)]
    pub response_body: Option<String>,
    #[serde(default)]
    pub response_body_b64: Option<String>,
    #[serde(default, alias = "request_body_spilled")]
    pub request_body_deferred: bool,
    #[serde(default, alias = "response_body_spilled")]
    pub response_body_deferred: bool,
    #[serde(default)]
    pub request_bytes: u64,
    #[serde(default)]
    pub response_bytes: u64,
    #[serde(default)]
    pub started_ms: Option<u64>,
    #[serde(default)]
    pub response_ms: Option<u64>,
    #[serde(default)]
    pub finished_ms: Option<u64>,
    #[serde(default)]
    pub ttfb_ms: Option<u64>,
    #[serde(default)]
    pub total_ms: Option<u64>,
    #[serde(default)]
    pub finished: Option<bool>,
    #[serde(default)]
    pub conn_info: Option<SyncConnInfoInput>,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub rule_hit: String,
    #[serde(default)]
    pub messages: Vec<SyncMessageInput>,
    #[serde(default)]
    pub app: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SyncFlowBatch {
    #[serde(default)]
    pub reset: bool,
    #[serde(default)]
    pub device_label: Option<String>,
    #[serde(default)]
    pub flows: Vec<SyncFlowDelta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncFlowAck {
    pub ok: bool,
    pub accepted: usize,
    pub created: usize,
    pub updated: usize,
    pub local_ids: Vec<u64>,
    pub want_bodies: Vec<u64>,
    pub device_label: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SyncBodyUpload {
    #[serde(default, alias = "id")]
    pub remote_id: u64,
    #[serde(default)]
    pub request_body: Option<String>,
    #[serde(default)]
    pub request_body_b64: Option<String>,
    #[serde(default)]
    pub response_body: Option<String>,
    #[serde(default)]
    pub response_body_b64: Option<String>,
    #[serde(default)]
    pub request_bytes: Option<u64>,
    #[serde(default)]
    pub response_bytes: Option<u64>,
    #[serde(default)]
    pub messages: Vec<SyncMessageInput>,
}

#[derive(Default)]
pub(crate) struct FlowTracking {
    pub(crate) remote_to_local: HashMap<(String, u64), u64>,
    pub(crate) local_to_remote: HashMap<u64, (String, u64)>,
    pub(crate) pending_bodies: HashMap<String, Vec<u64>>,
}

impl FlowTracking {
    pub(crate) fn remove_device(&mut self, device_id: &str) {
        self.pending_bodies.remove(device_id);
        self.remote_to_local.retain(|(dev, _), _| dev != device_id);
        self.local_to_remote.retain(|_, (dev, _)| dev != device_id);
    }

    pub(crate) fn reset_device(&mut self, hub: &Hub, device_id: &str) {
        let doomed: Vec<u64> = self
            .remote_to_local
            .iter()
            .filter(|((dev, _), _)| dev == device_id)
            .map(|(_, &local_id)| local_id)
            .collect();
        self.remove_device(device_id);
        if !doomed.is_empty() {
            hub.with_session(|session| {
                for id in doomed {
                    let _ = session.drop_cached_flow(id);
                }
            });
        }
    }
}

pub(crate) fn apply_flow_batch_inner(
    tracking: &mut FlowTracking,
    hub: &Hub,
    device: &PairedDevicePublic,
    batch: SyncFlowBatch,
) -> SyncFlowAck {
    let base_label = batch
        .device_label
        .as_deref()
        .map(sanitize_device_label_override)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| device.device_label.clone());
    // Decode Base64 payloads before acquiring the session mutex.
    struct DecodedFlowDelta {
        delta: SyncFlowDelta,
        inline_req: Option<Vec<u8>>,
        inline_res: Option<Vec<u8>>,
    }
    let prepared: Vec<DecodedFlowDelta> = batch
        .flows
        .into_iter()
        .map(|mut delta| {
            let inline_req =
                decode_inline_body(delta.request_body_b64.take(), delta.request_body.take());
            let inline_res =
                decode_inline_body(delta.response_body_b64.take(), delta.response_body.take());
            DecodedFlowDelta {
                delta,
                inline_req,
                inline_res,
            }
        })
        .collect();
    if batch.reset {
        tracking.reset_device(hub, &device.device_id);
    }
    let mut created = 0_usize;
    let mut updated = 0_usize;
    let mut local_ids = Vec::with_capacity(prepared.len());
    hub.with_session(|session| {
        for DecodedFlowDelta {
            delta,
            inline_req,
            inline_res,
        } in prepared
        {
            let remote_id = delta.id;
            let existing = tracking
                .remote_to_local
                .get(&(device.device_id.clone(), remote_id))
                .copied()
                .filter(|&local_id| session.get(local_id).is_some());
            let label = flow_origin_label(&base_label, delta.app.as_deref());
            let local_id = match existing {
                Some(id) => {
                    updated += 1;
                    apply_flow_delta_to_session(session, id, &label, delta, inline_req, inline_res);
                    id
                }
                None => {
                    created += 1;
                    let id = open_flow_from_delta(session, &label, delta, inline_req, inline_res);
                    tracking
                        .remote_to_local
                        .insert((device.device_id.clone(), remote_id), id);
                    tracking
                        .local_to_remote
                        .insert(id, (device.device_id.clone(), remote_id));
                    id
                }
            };
            local_ids.push(local_id);
        }
    });
    hub.touch();
    let want_bodies = tracking
        .pending_bodies
        .get(&device.device_id)
        .cloned()
        .unwrap_or_default();
    SyncFlowAck {
        ok: true,
        accepted: created + updated,
        created,
        updated,
        local_ids,
        want_bodies,
        device_label: base_label,
    }
}

pub(crate) fn queue_body_request(
    tracking: &mut FlowTracking,
    cb: Option<&BodyRequestCallback>,
    local_id: u64,
) -> Option<(String, u64)> {
    let (dev, rem) = tracking.local_to_remote.get(&local_id)?.clone();
    let queue = tracking.pending_bodies.entry(dev.clone()).or_default();
    if !queue.contains(&rem) {
        if queue.len() >= 128 {
            queue.remove(0);
        }
        queue.push(rem);
    }
    if let Some(callback) = cb {
        callback(&dev, rem);
    }
    Some((dev, rem))
}

pub(crate) fn apply_body_upload_inner(
    tracking: &mut FlowTracking,
    hub: &Hub,
    device: &PairedDevicePublic,
    upload: SyncBodyUpload,
) -> Result<u64, SyncApiError> {
    let local_id = tracking
        .remote_to_local
        .get(&(device.device_id.clone(), upload.remote_id))
        .copied()
        .ok_or_else(|| SyncApiError::new(404, "Not Found", "flow not synced"))?;
    let req_bytes = decode_body_choice(upload.request_body_b64, upload.request_body)?;
    let res_bytes = decode_body_choice(upload.response_body_b64, upload.response_body)?;
    let messages = parse_sync_messages(&upload.messages);
    let applied = hub.with_session(|session| {
        let Some(flow) = session.get(local_id) else {
            return false;
        };
        let req_headers = flow.request_headers.clone();
        let res_headers = flow.response_headers.clone();
        let status = flow.status.unwrap_or(200);
        let orig_req_size = flow.request_bytes;
        let orig_res_size = flow.response_bytes;
        let response_at = flow.response_at;
        let finished_at = flow.finished_at;
        if let Some(body) = req_bytes {
            session.replace_request(local_id, req_headers, clip_body(body));
        }
        if let Some(body) = res_bytes {
            session.replace_response(local_id, status, res_headers, clip_body(body));
        }
        let req_wire = upload
            .request_bytes
            .or_else(|| (orig_req_size > 0).then_some(orig_req_size));
        let res_wire = upload
            .response_bytes
            .or_else(|| (orig_res_size > 0).then_some(orig_res_size));
        session.restore_imported(local_id, response_at, finished_at, req_wire, res_wire);
        for msg in messages {
            session.add_message(local_id, msg.direction, msg.kind, msg.text);
        }
        true
    });
    if !applied {
        return Err(SyncApiError::new(404, "Not Found", "flow evicted"));
    }
    if let Some(queue) = tracking.pending_bodies.get_mut(&device.device_id) {
        queue.retain(|&id| id != upload.remote_id);
    }
    hub.touch();
    Ok(local_id)
}

/// Parses an incremental flow batch from either JSON (`{"flows":[...]}` / `[...]` / `{...}`)
/// or NDJSON (one JSON object per line) directly into typed structs without building a DOM tree.
pub fn parse_sync_flow_batch(bytes: &[u8]) -> Result<SyncFlowBatch, SyncApiError> {
    if bytes.len() > MAX_SYNC_BATCH_BYTES {
        return Err(SyncApiError::new(
            413,
            "Content Too Large",
            "sync batch exceeds size limit",
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| SyncApiError::new(400, "Bad Request", "sync payload must be UTF-8"))?
        .trim();
    if text.is_empty() {
        return Err(SyncApiError::new(400, "Bad Request", "empty sync payload"));
    }
    match text.as_bytes().first() {
        Some(b'[') => {
            let flows = serde_json::from_str::<Vec<SyncFlowDelta>>(text)
                .map_err(|err| SyncApiError::new(400, "Bad Request", err.to_string()))?;
            validate_batch_count(SyncFlowBatch {
                flows,
                ..Default::default()
            })
        }
        Some(b'{') => {
            if let Some((_, rest)) = text.split_once('\n')
                && rest.trim_start().starts_with('{')
            {
                return parse_ndjson_batch(text);
            }
            if has_top_level_json_key(text, "flows") {
                serde_json::from_str::<SyncFlowBatch>(text)
                    .map_err(|err| SyncApiError::new(400, "Bad Request", err.to_string()))
                    .and_then(validate_batch_count)
            } else {
                match serde_json::from_str::<SyncFlowDelta>(text) {
                    Ok(single) => validate_batch_count(SyncFlowBatch {
                        flows: vec![single],
                        ..Default::default()
                    }),
                    Err(err) if text.contains('\n') => parse_ndjson_batch(text)
                        .or(Err(SyncApiError::new(400, "Bad Request", err.to_string()))),
                    Err(err) => Err(SyncApiError::new(400, "Bad Request", err.to_string())),
                }
            }
        }
        _ => Err(SyncApiError::new(
            400,
            "Bad Request",
            "sync payload must be JSON or NDJSON",
        )),
    }
}

fn has_top_level_json_key(json: &str, needle: &str) -> bool {
    let bytes = json.as_bytes();
    let needle_bytes = needle.as_bytes();
    let mut i = 0;
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut expect_key_at_depth_one = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                if depth == 1 && expect_key_at_depth_one {
                    let start = i + 1;
                    let mut end = start;
                    let mut key_esc = false;
                    while end < bytes.len() {
                        let kb = bytes[end];
                        if key_esc {
                            key_esc = false;
                        } else if kb == b'\\' {
                            key_esc = true;
                        } else if kb == b'"' {
                            break;
                        }
                        end += 1;
                    }
                    if end < bytes.len() && &bytes[start..end] == needle_bytes {
                        let mut k = end + 1;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if bytes.get(k) == Some(&b':') {
                            return true;
                        }
                    }
                    expect_key_at_depth_one = false;
                    i = end.min(bytes.len() - 1) + 1;
                    continue;
                }
                in_string = true;
            }
            b'{' => {
                depth += 1;
                if depth == 1 {
                    expect_key_at_depth_one = true;
                }
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                expect_key_at_depth_one = false;
            }
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b',' if depth == 1 => expect_key_at_depth_one = true,
            _ if depth == 1 && !b.is_ascii_whitespace() => {
                expect_key_at_depth_one = false;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn parse_ndjson_batch(text: &str) -> Result<SyncFlowBatch, SyncApiError> {
    let mut flows = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let item = serde_json::from_str::<SyncFlowDelta>(trimmed).map_err(|err| {
            SyncApiError::new(
                400,
                "Bad Request",
                format!("invalid NDJSON line {}: {err}", idx + 1),
            )
        })?;
        flows.push(item);
        if flows.len() > MAX_SYNC_BATCH_ITEMS {
            return Err(SyncApiError::new(
                413,
                "Content Too Large",
                "too many flows in sync batch",
            ));
        }
    }
    if flows.is_empty() {
        return Err(SyncApiError::new(400, "Bad Request", "empty NDJSON batch"));
    }
    Ok(SyncFlowBatch {
        flows,
        ..Default::default()
    })
}

fn validate_batch_count(batch: SyncFlowBatch) -> Result<SyncFlowBatch, SyncApiError> {
    if batch.flows.len() > MAX_SYNC_BATCH_ITEMS {
        return Err(SyncApiError::new(
            413,
            "Content Too Large",
            "too many flows in sync batch",
        ));
    }
    Ok(batch)
}

fn open_flow_from_delta(
    session: &mut Session,
    label: &str,
    delta: SyncFlowDelta,
    inline_req: Option<Vec<u8>>,
    inline_res: Option<Vec<u8>>,
) -> u64 {
    let protocol = parse_protocol(&delta.protocol);
    let method = if delta.method.trim().is_empty() {
        "GET".to_string()
    } else {
        delta.method.clone()
    };
    let path = if delta.path.is_empty() {
        "/".to_string()
    } else {
        delta.path.clone()
    };
    let url = if delta.url.is_empty() {
        if delta.host.is_empty() {
            path.clone()
        } else {
            format!("http://{}{}", delta.host, path)
        }
    } else {
        delta.url.clone()
    };
    let id = session.open(FlowDraft {
        protocol,
        method,
        host: delta.host.clone(),
        path,
        url,
        request_headers: delta.request_headers.clone(),
    });
    apply_flow_delta_to_session(session, id, label, delta, inline_req, inline_res);
    id
}

fn apply_flow_delta_to_session(
    session: &mut Session,
    id: u64,
    label: &str,
    delta: SyncFlowDelta,
    inline_req: Option<Vec<u8>>,
    inline_res: Option<Vec<u8>>,
) {
    session.set_client_ip(id, label);
    apply_flow_identity(session, id, &delta);
    let started = apply_flow_started(session, id, &delta);
    apply_flow_headers_and_bodies(session, id, &delta, inline_req, inline_res);
    apply_flow_metadata(session, id, started, delta);
}

fn apply_flow_identity(session: &mut Session, id: u64, delta: &SyncFlowDelta) {
    if !delta.protocol.is_empty() {
        session.set_protocol(id, parse_protocol(&delta.protocol));
    }
    if !delta.method.trim().is_empty() {
        let _ = session.set_method(id, delta.method.trim());
    }
    if delta.host.is_empty() && delta.path.is_empty() && delta.url.is_empty() {
        return;
    }
    let (host, path, url) = {
        let cur = session.get(id);
        (
            if delta.host.is_empty() {
                cur.map(|f| f.host.clone()).unwrap_or_default()
            } else {
                delta.host.clone()
            },
            if delta.path.is_empty() {
                cur.map(|f| f.path.clone()).unwrap_or_else(|| "/".into())
            } else {
                delta.path.clone()
            },
            if delta.url.is_empty() {
                cur.map(|f| f.url.clone()).unwrap_or_default()
            } else {
                delta.url.clone()
            },
        )
    };
    session.retarget(id, host, path, url);
}

fn apply_flow_started(session: &mut Session, id: u64, delta: &SyncFlowDelta) -> SystemTime {
    if let Some(started_ms) = delta.started_ms
        && started_ms > 0
    {
        session.set_started(id, UNIX_EPOCH + Duration::from_millis(started_ms));
    }
    session
        .get(id)
        .map(|f| f.started)
        .unwrap_or_else(SystemTime::now)
}

fn apply_flow_headers_and_bodies(
    session: &mut Session,
    id: u64,
    delta: &SyncFlowDelta,
    inline_req: Option<Vec<u8>>,
    inline_res: Option<Vec<u8>>,
) {
    if let Some(req_bytes) = inline_req {
        let headers = if delta.request_headers.is_empty() {
            session
                .get(id)
                .map(|f| f.request_headers.clone())
                .unwrap_or_default()
        } else {
            delta.request_headers.clone()
        };
        session.replace_request(id, headers, clip_body(req_bytes));
    } else if !delta.request_headers.is_empty() {
        let existing_body = session
            .get(id)
            .map(|f| f.request_body.clone())
            .unwrap_or_default();
        session.replace_request(id, delta.request_headers.clone(), existing_body);
    }
    if let Some(res_bytes) = inline_res {
        let status = delta
            .status
            .or_else(|| session.get(id).and_then(|f| f.status))
            .unwrap_or(200);
        let headers = if delta.response_headers.is_empty() {
            session
                .get(id)
                .map(|f| f.response_headers.clone())
                .unwrap_or_default()
        } else {
            delta.response_headers.clone()
        };
        session.replace_response(id, status, headers, clip_body(res_bytes));
    } else if let Some(status) = delta.status {
        let headers = if delta.response_headers.is_empty() {
            session
                .get(id)
                .map(|f| f.response_headers.clone())
                .unwrap_or_default()
        } else {
            delta.response_headers.clone()
        };
        session.set_response(id, status, headers, Some(parse_protocol(&delta.protocol)));
    }
}

fn apply_flow_metadata(session: &mut Session, id: u64, started: SystemTime, delta: SyncFlowDelta) {
    if let Some(err) = delta.error.filter(|s| !s.is_empty()) {
        if zniff_core::session::is_tunnel_notice(&err) {
            session.set_tunnel_notice(id, err);
        } else {
            session.set_error(id, err);
        }
    }
    if let Some(ci) = delta.conn_info {
        session.set_conn_info(
            id,
            ConnInfo {
                dns_ms: ci.dns_ms,
                tcp_ms: ci.tcp_ms,
                tls_ms: ci.tls_ms,
                reused: ci.reused,
                server_addr: ci.server_addr,
                tls_version: ci.tls_version,
                client_cert: String::new(),
                dialed_before_start: false,
            },
        );
    }
    if !delta.rule_hit.is_empty() {
        session.set_rule_hit(id, delta.rule_hit);
    }
    if !delta.comment.is_empty() {
        let _ = session.set_comment(id, delta.comment);
    }
    for msg in parse_sync_messages(&delta.messages) {
        session.add_message(id, msg.direction, msg.kind, msg.text);
    }
    let response_at = delta
        .response_ms
        .map(|ms| UNIX_EPOCH + Duration::from_millis(ms))
        .or_else(|| delta.ttfb_ms.map(|ms| started + Duration::from_millis(ms)));
    let finished_at = delta
        .finished_ms
        .map(|ms| UNIX_EPOCH + Duration::from_millis(ms))
        .or_else(|| delta.total_ms.map(|ms| started + Duration::from_millis(ms)))
        .or_else(|| (delta.finished == Some(true)).then_some(SystemTime::now()));
    let req_wire = (delta.request_bytes > 0).then_some(delta.request_bytes);
    let res_wire = (delta.response_bytes > 0).then_some(delta.response_bytes);
    if response_at.is_some() || finished_at.is_some() || req_wire.is_some() || res_wire.is_some() {
        session.restore_imported(id, response_at, finished_at, req_wire, res_wire);
    } else if delta.finished == Some(true) {
        session.mark_finished_at(id, SystemTime::now());
    }
}

fn decode_inline_body(b64: Option<String>, text: Option<String>) -> Option<Vec<u8>> {
    if let Some(encoded) = b64
        && let Some(bytes) = base64_decode(encoded.trim())
    {
        return Some(bytes);
    }
    text.map(String::into_bytes)
}

fn decode_body_choice(
    b64: Option<String>,
    text: Option<String>,
) -> Result<Option<Vec<u8>>, SyncApiError> {
    if let Some(encoded) = b64 {
        let bytes = base64_decode(encoded.trim())
            .ok_or_else(|| SyncApiError::new(400, "Bad Request", "invalid base64 body"))?;
        if bytes.len() > MAX_SYNC_BODY_BYTES {
            return Err(SyncApiError::new(
                413,
                "Content Too Large",
                "body exceeds sync limit",
            ));
        }
        return Ok(Some(bytes));
    }
    if let Some(text) = text {
        if text.len() > MAX_SYNC_BODY_BYTES {
            return Err(SyncApiError::new(
                413,
                "Content Too Large",
                "body exceeds sync limit",
            ));
        }
        return Ok(Some(text.into_bytes()));
    }
    Ok(None)
}

fn clip_body(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.len() > BODY_CAP {
        bytes.truncate(BODY_CAP);
    }
    bytes
}

fn parse_sync_messages(items: &[SyncMessageInput]) -> Vec<Message> {
    items
        .iter()
        .filter_map(|item| match item {
            SyncMessageInput::Line(line) => {
                let (direction, rest) = if let Some(r) = line.strip_prefix("→ ") {
                    (Direction::Request, r)
                } else {
                    (Direction::Response, line.strip_prefix("← ")?)
                };
                let (kind, text) = rest.split_once(' ').unwrap_or((rest, ""));
                Some(Message {
                    direction,
                    kind: kind.to_string(),
                    text: text.to_string(),
                })
            }
            SyncMessageInput::Structured {
                direction,
                kind,
                text,
            } => {
                let dir = if direction.eq_ignore_ascii_case("request")
                    || direction.eq_ignore_ascii_case("req")
                {
                    Direction::Request
                } else {
                    Direction::Response
                };
                Some(Message {
                    direction: dir,
                    kind: if kind.is_empty() {
                        "text".to_string()
                    } else {
                        kind.clone()
                    },
                    text: text.clone(),
                })
            }
        })
        .collect()
}

fn parse_protocol(label: &str) -> Protocol {
    if label.eq_ignore_ascii_case("HTTP/2") || label.eq_ignore_ascii_case("h2") {
        Protocol::Http2
    } else if label.eq_ignore_ascii_case("WebSocket") || label.eq_ignore_ascii_case("ws") {
        Protocol::WebSocket
    } else if label == "隧道"
        || label.eq_ignore_ascii_case("Tunnel")
        || label.eq_ignore_ascii_case("TCP")
        || label.eq_ignore_ascii_case("TLS")
    {
        Protocol::Tunnel
    } else {
        Protocol::Http11
    }
}

fn flow_origin_label(base: &str, app: Option<&str>) -> String {
    let Some(app) = app.map(str::trim).filter(|s| !s.is_empty()) else {
        return base.to_string();
    };
    let clean: String = app
        .chars()
        .filter(|&c| !c.is_control() && c != '(' && c != ')')
        .take(48)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        base.to_string()
    } else {
        format!("{base} · {clean}")
    }
}

fn sanitize_device_label_override(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !c.is_control() && c != '(' && c != ')')
        .take(64)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Serializes `SyncFlowDelta` items as newline-delimited JSON (NDJSON).
#[allow(dead_code)]
pub fn encode_sync_flows_ndjson(items: &[SyncFlowDelta]) -> Result<Vec<u8>, SyncApiError> {
    let mut out = Vec::new();
    for item in items {
        serde_json::to_writer(&mut out, item)
            .map_err(|err| SyncApiError::new(500, "Internal Server Error", err.to_string()))?;
        out.push(b'\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ca::Ca;
    use crate::mobile_sync::PairedDevicePublic;
    use crate::proxy::new_desktop_hub;
    use std::sync::Arc;

    #[test]
    fn parse_sync_flow_batch_supports_all_shapes_without_double_ndjson_parse() {
        let arr = br#"[{"id":1,"host":"api.vicanso.dev","path":"/a"},{"id":2,"host":"api.vicanso.dev","path":"/b"}]"#;
        let b1 = parse_sync_flow_batch(arr).unwrap();
        assert_eq!(b1.flows.len(), 2);
        assert!(!b1.reset);

        let reordered = br#"{"reset":true,"device_label":"Phone","flows":[{"id":3,"host":"test.vicanso.dev","path":"/c"}]}"#;
        let b2 = parse_sync_flow_batch(reordered).unwrap();
        assert!(b2.reset);
        assert_eq!(b2.device_label.as_deref(), Some("Phone"));
        assert_eq!(b2.flows.len(), 1);
        assert_eq!(b2.flows[0].id, 3);

        // Nested `"flows"` text inside a single delta must NOT be misclassified as batch.
        let single =
            br#"{"id":4,"host":"api.vicanso.dev","path":"/d","request_body":"{\"flows\":1}"}"#;
        let b3 = parse_sync_flow_batch(single).unwrap();
        assert_eq!(b3.flows.len(), 1);
        assert_eq!(b3.flows[0].id, 4);

        let ndjson = br#"{"id":5,"host":"a.vicanso.dev"}
{"id":6,"host":"b.vicanso.dev"}
"#;
        let b4 = parse_sync_flow_batch(ndjson).unwrap();
        assert_eq!(b4.flows.len(), 2);
        assert_eq!(b4.flows[0].id, 5);
        assert_eq!(b4.flows[1].id, 6);

        let bad_ndjson = b"{\"id\":5,\"host\":\"a.vicanso.dev\"}\n{\"id\":\"oops\"}";
        let err = parse_sync_flow_batch(bad_ndjson).unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("line 2"), "{}", err.message);
    }

    #[test]
    fn apply_flow_batch_decodes_b64_and_updates_identity_without_cloning_flow() {
        let dir = std::env::temp_dir().join(format!("zniff-sync-flows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let mut tracking = FlowTracking::default();
        let dev = PairedDevicePublic {
            device_id: "dev-1".into(),
            device_name: "iPhone".into(),
            device_label: "iPhone".into(),
            platform: "ios".into(),
            paired_at: 1,
            last_seen_at: 1,
        };
        let b64 = zniff_core::session::base64_encode(br#"{"hello":"vicanso.dev"}"#);
        let ack1 = apply_flow_batch_inner(
            &mut tracking,
            &hub,
            &dev,
            SyncFlowBatch {
                flows: vec![SyncFlowDelta {
                    id: 10,
                    method: "POST".into(),
                    host: "api.vicanso.dev".into(),
                    path: "/v1".into(),
                    url: "https://api.vicanso.dev/v1".into(),
                    request_body_b64: Some(b64),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let local_id = ack1.local_ids[0];
        let _ = apply_flow_batch_inner(
            &mut tracking,
            &hub,
            &dev,
            SyncFlowBatch {
                flows: vec![SyncFlowDelta {
                    id: 10,
                    path: "/v2".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        hub.with_session(|s| {
            let f = s.get(local_id).unwrap();
            assert_eq!(f.host, "api.vicanso.dev");
            assert_eq!(f.path, "/v2");
            assert_eq!(f.url, "https://api.vicanso.dev/v1");
            assert_eq!(f.request_body, br#"{"hello":"vicanso.dev"}"#);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
