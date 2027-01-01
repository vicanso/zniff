//! HAR 1.2 export and import. Binary bodies are base64.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::session::{ConnInfo, Direction, Flow, Message, Protocol};

#[cfg(test)]
#[path = "har_tests.rs"]
mod tests;

const WS_MESSAGE_CAP: usize = 200;
const WS_BYTE_CAP: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct Imported {
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub response_trailers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub started: SystemTime,
    pub response_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
    /// `None` when HAR `bodySize` is missing or negative.
    pub request_bytes: Option<u64>,
    pub response_bytes: Option<u64>,
    pub comment: Option<String>,
    pub conn_info: ConnInfo,
    #[cfg_attr(not(test), allow(dead_code))]
    pub messages: Vec<Message>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub messages_truncated: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub message_times: Vec<Option<SystemTime>>,
}

#[cfg(test)]
pub fn export_har(flows: &[Flow]) -> Value {
    export_har_with_redact(flows, &crate::redact::RedactOptions::default())
}

pub fn export_har_with_redact(flows: &[Flow], redact: &crate::redact::RedactOptions) -> Value {
    let entries: Vec<Value> = if redact.enabled {
        flows
            .iter()
            .map(|f| {
                let (sanitized, _) = crate::redact::redact_flow(f, redact);
                entry(&sanitized)
            })
            .collect()
    } else {
        flows.iter().map(entry).collect()
    };
    let mut log = json!({
        "version": "1.2",
        "creator": {"name": "zniff", "version": env!("CARGO_PKG_VERSION")},
        "entries": entries,
    });
    let markers: Vec<Value> = flows
        .iter()
        .filter(|f| f.is_marker())
        .map(|f| {
            json!({
                "startedDateTime": iso_utc(f.started),
                "label": f.path,
            })
        })
        .collect();
    if !markers.is_empty() {
        log["_zniffMarkers"] = Value::Array(markers);
    }
    if redact.enabled {
        log["_redacted"] = json!(true);
    }
    json!({ "log": log })
}

pub fn import_har(value: &Value) -> Vec<Imported> {
    value
        .get("log")
        .and_then(|log| log.get("entries"))
        .and_then(|entries| entries.as_array())
        .map(|entries| entries.iter().filter_map(import_entry).collect())
        .unwrap_or_default()
}

fn marker_entry(flow: &Flow) -> Value {
    json!({
        "_zniffMarker": true,
        "_zniffMarkerLabel": flow.path,
        "startedDateTime": iso_utc(flow.started),
        "time": 0,
        "comment": flow.path,
        "request": {
            "method": "MARK",
            "url": format!("zniff://marker/{}", flow.id),
            "httpVersion": "HTTP/1.1",
            "cookies": [],
            "headers": [],
            "queryString": [],
            "headersSize": -1,
            "bodySize": 0,
        },
        "response": {
            "status": 0,
            "statusText": "",
            "httpVersion": "HTTP/1.1",
            "cookies": [],
            "headers": [],
            "content": {"size": 0, "mimeType": "text/plain"},
            "redirectURL": "",
            "headersSize": -1,
            "bodySize": 0,
        },
        "cache": {},
        "timings": {"send": 0, "wait": 0, "receive": 0},
    })
}

fn entry(flow: &Flow) -> Value {
    if flow.is_marker() {
        return marker_entry(flow);
    }
    let wait = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let total = flow
        .finished_at
        .and_then(|at| at.duration_since(flow.started).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(wait);
    let mut obj = json!({
        "startedDateTime": iso_utc(flow.started),
        "time": total,
        "request": message(
            &flow.method,
            &flow.url,
            flow.protocol,
            &flow.request_headers,
            &flow.request_body,
            true,
        ),
        "response": {
            "status": flow.status.unwrap_or(0),
            "statusText": flow.error.clone().unwrap_or_default(),
            "httpVersion": http_version(flow.protocol),
            "headers": header_json(&flow.response_headers),
            "_trailers": header_json(flow.response_trailers()),
            "content": content(&flow.response_headers, &flow.response_body),
            "headersSize": -1,
            "bodySize": flow.response_body.len() as i64,
        },
        "cache": {},
        "timings": {
            "blocked": -1,
            "dns": flow.conn_info.dns_ms.map(|v| v as i64).unwrap_or(-1),
            "connect": flow.conn_info.tcp_ms.map(|v| v as i64).unwrap_or(-1),
            "ssl": flow.conn_info.tls_ms.map(|v| v as i64).unwrap_or(-1),
            "send": 0,
            "wait": wait,
            "receive": total.saturating_sub(wait),
        },
    });
    append_flow_extensions(&mut obj, flow);
    obj
}

fn append_flow_extensions(obj: &mut Value, flow: &Flow) {
    if let Some(err) = flow.error.as_deref().filter(|s| !s.is_empty()) {
        obj["_error"] = json!(err);
    }
    if !flow.conn_info.server_addr.is_empty() {
        let ip_only = flow
            .conn_info
            .server_addr
            .parse::<std::net::SocketAddr>()
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|_| flow.conn_info.server_addr.clone());
        obj["serverIPAddress"] = json!(ip_only);
        obj["_serverAddress"] = json!(flow.conn_info.server_addr);
    }
    if !flow.conn_info.tls_version.is_empty() {
        obj["_tlsVersion"] = json!(flow.conn_info.tls_version);
    }
    if !flow.conn_info.client_cert.is_empty() {
        obj["_clientCert"] = json!(flow.conn_info.client_cert);
    }
    if flow.conn_info.reused {
        obj["_reusedConnection"] = json!(true);
    }
    if flow.conn_info.dialed_before_start {
        obj["_dialedBeforeStart"] = json!(true);
    }
    if !flow.comment.is_empty() {
        obj["comment"] = json!(flow.comment);
    }
    if !flow.rule_hits.is_empty() {
        obj["_zniffRules"] = Value::Array(
            flow.rule_hits
                .iter()
                .map(|hit| {
                    json!({
                        "group": hit.group_name,
                        "line": hit.line_no,
                        "verb": hit.verb,
                    })
                })
                .collect(),
        );
    }
    if let Some(code) = crate::grpc::grpc_status(flow) {
        obj["_grpcStatus"] = json!(code);
        if let Some(name) = crate::grpc::grpc_status_name(code) {
            obj["_grpcStatusName"] = json!(name);
        }
        if let Some(msg) = crate::grpc::grpc_message(flow) {
            obj["_grpcMessage"] = json!(msg);
        }
    }
    if should_export_ws_messages(flow) {
        let base_time = epoch_secs_ms(flow.response_at.unwrap_or(flow.started));
        let ws_messages: Vec<Value> = flow
            .messages
            .iter()
            .map(|msg| {
                json!({
                    "type": match msg.direction {
                        Direction::Request => "send",
                        Direction::Response => "receive",
                    },
                    "time": base_time,
                    "opcode": ws_opcode_from_kind(&msg.kind),
                    "data": msg.text,
                })
            })
            .collect();
        obj["_webSocketMessages"] = Value::Array(ws_messages);
        if flow.messages_truncated {
            obj["_webSocketMessagesTruncated"] = json!(true);
        }
    }
}

fn message(
    method: &str,
    url: &str,
    protocol: Protocol,
    headers: &[(String, String)],
    body: &[u8],
    request: bool,
) -> Value {
    let mut value = json!({
        "method": method,
        "url": url,
        "httpVersion": http_version(protocol),
        "headers": header_json(headers),
        "queryString": crate::present::query_pairs(url)
            .into_iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect::<Vec<_>>(),
        "headersSize": -1,
        "bodySize": body.len() as i64,
    });
    if request && !body.is_empty() {
        let mime = crate::present::content_type(headers).unwrap_or("");
        value["postData"] = if let Ok(text) = std::str::from_utf8(body) {
            json!({"mimeType": mime, "text": text})
        } else {
            json!({"mimeType": mime, "text": crate::session::base64_encode(body), "encoding": "base64"})
        };
    }
    value
}

fn content(headers: &[(String, String)], body: &[u8]) -> Value {
    let mime = crate::present::content_type(headers).unwrap_or("");
    if let Ok(text) = std::str::from_utf8(body) {
        json!({"mimeType": mime, "size": body.len(), "text": text})
    } else {
        json!({"mimeType": mime, "size": body.len(), "text": crate::session::base64_encode(body), "encoding": "base64"})
    }
}

fn header_json(headers: &[(String, String)]) -> Value {
    headers
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect::<Vec<_>>()
        .into()
}

fn import_marker_entry(entry: &Value) -> Imported {
    let started = entry
        .get("startedDateTime")
        .and_then(Value::as_str)
        .and_then(parse_iso)
        .unwrap_or_else(crate::clock::now);
    let label = entry
        .get("_zniffMarkerLabel")
        .or_else(|| entry.get("comment"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    Imported {
        protocol: Protocol::Marker,
        method: "MARK".to_string(),
        host: String::new(),
        path: label,
        url: String::new(),
        status: None,
        error: None,
        request_headers: Vec::new(),
        response_headers: Vec::new(),
        response_trailers: Vec::new(),
        request_body: Vec::new(),
        response_body: Vec::new(),
        started,
        response_at: None,
        finished_at: Some(started),
        request_bytes: Some(0),
        response_bytes: Some(0),
        comment: None,
        conn_info: ConnInfo::default(),
        messages: Vec::new(),
        messages_truncated: false,
        message_times: Vec::new(),
    }
}

fn import_conn_info(entry: &Value, timings: Option<&Value>) -> ConnInfo {
    let dns_ms = non_negative_ms(timings.and_then(|t| t.get("dns")));
    let tcp_ms = non_negative_ms(timings.and_then(|t| t.get("connect")));
    let tls_ms = non_negative_ms(timings.and_then(|t| t.get("ssl")));
    let server_addr = entry
        .get("_serverAddress")
        .or_else(|| entry.get("serverIPAddress"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let tls_version = entry
        .get("_tlsVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let client_cert = entry
        .get("_clientCert")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let reused = entry
        .get("_reusedConnection")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dialed_before_start = entry
        .get("_dialedBeforeStart")
        .and_then(Value::as_bool)
        .unwrap_or(entry.get("_serverAddress").is_none());
    ConnInfo {
        dns_ms,
        tcp_ms,
        tls_ms,
        reused,
        server_addr,
        tls_version,
        client_cert,
        dialed_before_start,
    }
}

fn import_entry(entry: &Value) -> Option<Imported> {
    if entry.get("_zniffMarker").and_then(Value::as_bool) == Some(true) {
        return Some(import_marker_entry(entry));
    }
    let request = entry.get("request")?;
    let url = request.get("url")?.as_str()?.to_string();
    let (host, path) = split_url(&url);
    let response = entry.get("response");
    let status = response
        .and_then(|response| response.get("status"))
        .and_then(|status| status.as_u64())
        .filter(|status| *status > 0)
        .map(|status| status as u16);
    let version = request
        .get("httpVersion")
        .and_then(|version| version.as_str())
        .unwrap_or("HTTP/1.1");
    let error = entry
        .get("_error")
        .or_else(|| response.and_then(|response| response.get("_error")))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            if status.is_none() {
                response
                    .and_then(|response| response.get("statusText"))
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
            } else {
                None
            }
        })
        .map(str::to_string);
    let started = entry
        .get("startedDateTime")
        .and_then(|value| value.as_str())
        .and_then(parse_iso)
        .unwrap_or_else(crate::clock::now);
    let timings = entry.get("timings");
    let wait = non_negative_ms(timings.and_then(|timings| timings.get("wait")));
    let receive = non_negative_ms(timings.and_then(|timings| timings.get("receive")));
    let conn_info = import_conn_info(entry, timings);
    let total = non_negative_ms(entry.get("time")).or_else(|| match (wait, receive) {
        (Some(wait), Some(receive)) => Some(wait.saturating_add(receive)),
        (Some(wait), None) => Some(wait),
        _ => None,
    });
    let ws = import_ws_messages(entry);
    let protocol = if status == Some(101) || is_ws_url(&url) || ws.has_entries {
        Protocol::WebSocket
    } else {
        protocol_from(version)
    };
    let base_finished = total.map(|ms| started + Duration::from_millis(ms));
    let finished_at = match (base_finished, ws.latest_time) {
        (Some(fin), Some(last)) if last > fin => Some(last),
        (None, Some(last)) if last >= started => Some(last),
        (fin, _) => fin,
    };
    Some(Imported {
        protocol,
        method: request
            .get("method")
            .and_then(|method| method.as_str())
            .unwrap_or("GET")
            .to_string(),
        host,
        path,
        url,
        status,
        error,
        request_headers: headers_from(request),
        response_headers: response.map(headers_from).unwrap_or_default(),
        response_trailers: response
            .and_then(|r| r.get("_trailers"))
            .map(pairs_from_headers_value)
            .unwrap_or_default(),
        request_body: request
            .get("postData")
            .map(body_from_post)
            .unwrap_or_default(),
        response_body: response
            .and_then(|response| response.get("content"))
            .map(body_from_content)
            .unwrap_or_default(),
        started,
        response_at: wait.map(|ms| started + Duration::from_millis(ms)),
        finished_at,
        request_bytes: non_negative_ms(request.get("bodySize")),
        response_bytes: response.and_then(|response| non_negative_ms(response.get("bodySize"))),
        comment: entry
            .get("comment")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        conn_info,
        messages: ws.messages,
        messages_truncated: ws.truncated,
        message_times: ws.message_times,
    })
}

struct ImportedWs {
    has_entries: bool,
    messages: Vec<Message>,
    message_times: Vec<Option<SystemTime>>,
    truncated: bool,
    latest_time: Option<SystemTime>,
}

fn import_ws_messages(entry: &Value) -> ImportedWs {
    let explicit_truncated = entry
        .get("_webSocketMessagesTruncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let Some(arr) = entry.get("_webSocketMessages").and_then(Value::as_array) else {
        return ImportedWs {
            has_entries: false,
            messages: Vec::new(),
            message_times: Vec::new(),
            truncated: explicit_truncated,
            latest_time: None,
        };
    };
    let has_entries = !arr.is_empty();
    let mut messages = Vec::with_capacity(arr.len().min(WS_MESSAGE_CAP));
    let mut message_times = Vec::with_capacity(arr.len().min(WS_MESSAGE_CAP));
    let mut truncated = explicit_truncated;
    let mut used_bytes = 0usize;
    let mut latest_time: Option<SystemTime> = None;

    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let msg_time = parse_ws_time(obj.get("time"));
        if let Some(t) = msg_time {
            latest_time = Some(latest_time.map_or(t, |prev| prev.max(t)));
        }
        if messages.len() >= WS_MESSAGE_CAP || used_bytes >= WS_BYTE_CAP {
            truncated = true;
            continue;
        }
        let direction = match obj.get("type").and_then(Value::as_str).unwrap_or("receive") {
            s if s.eq_ignore_ascii_case("send") => Direction::Request,
            _ => Direction::Response,
        };
        let opcode = obj.get("opcode").and_then(Value::as_u64).unwrap_or(1);
        let kind = ws_kind_from_opcode(opcode).to_string();
        let mut text = obj
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let room = WS_BYTE_CAP - used_bytes;
        if text.len() > room {
            let end = text.floor_char_boundary(room);
            text.truncate(end);
            truncated = true;
        }
        used_bytes += text.len();
        messages.push(Message {
            direction,
            kind,
            text,
        });
        message_times.push(msg_time);
    }

    ImportedWs {
        has_entries,
        messages,
        message_times,
        truncated,
        latest_time,
    }
}

fn should_export_ws_messages(flow: &Flow) -> bool {
    !flow.messages.is_empty()
        && (flow.protocol == Protocol::WebSocket
            || flow.status == Some(101)
            || is_ws_url(&flow.url)
            || flow
                .messages
                .iter()
                .any(|m| m.direction == Direction::Request || is_ws_frame_kind(&m.kind)))
}

fn is_ws_url(url: &str) -> bool {
    let trimmed = url.trim_start();
    trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("ws://"))
        || trimmed
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("wss://"))
}

fn is_ws_frame_kind(kind: &str) -> bool {
    matches!(
        kind.trim(),
        "文本" | "二进制" | "关闭" | "Ping" | "Pong" | "续帧" | "帧"
    ) || matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "text" | "binary" | "close" | "ping" | "pong" | "continuation" | "frame"
    )
}

fn ws_opcode_from_kind(kind: &str) -> u8 {
    match kind.trim() {
        "文本" => 1,
        "二进制" => 2,
        "关闭" => 8,
        "Ping" => 9,
        "Pong" => 10,
        other => match other.to_ascii_lowercase().as_str() {
            "binary" => 2,
            "close" => 8,
            "ping" => 9,
            "pong" => 10,
            _ => 1,
        },
    }
}

fn ws_kind_from_opcode(opcode: u64) -> &'static str {
    match opcode {
        1 => "文本",
        2 => "二进制",
        8 => "关闭",
        9 => "Ping",
        10 => "Pong",
        _ => "文本",
    }
}

fn epoch_secs_ms(time: SystemTime) -> f64 {
    let ms = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    (ms as f64) / 1000.0
}

fn parse_ws_time(value: Option<&Value>) -> Option<SystemTime> {
    let secs = value?.as_f64()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let millis = (secs * 1000.0).round();
    if millis > u64::MAX as f64 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_millis(millis as u64))
}

fn non_negative_ms(value: Option<&Value>) -> Option<u64> {
    let number = value?.as_f64()?;
    if !number.is_finite() || number < 0.0 {
        None
    } else {
        Some(number.round() as u64)
    }
}

fn headers_from(value: &Value) -> Vec<(String, String)> {
    value
        .get("headers")
        .map(pairs_from_headers_value)
        .unwrap_or_default()
}

fn pairs_from_headers_value(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .map(|headers| {
            headers
                .iter()
                .filter_map(|header| {
                    Some((
                        header.get("name")?.as_str()?.to_string(),
                        header.get("value")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn body_from_post(post: &Value) -> Vec<u8> {
    let text = post
        .get("text")
        .and_then(|text| text.as_str())
        .unwrap_or("");
    if post.get("encoding").and_then(|encoding| encoding.as_str()) == Some("base64") {
        crate::session::base64_decode(text).unwrap_or_default()
    } else {
        text.as_bytes().to_vec()
    }
}

fn body_from_content(content: &Value) -> Vec<u8> {
    let text = content
        .get("text")
        .and_then(|text| text.as_str())
        .unwrap_or("");
    if content
        .get("encoding")
        .and_then(|encoding| encoding.as_str())
        == Some("base64")
    {
        crate::session::base64_decode(text).unwrap_or_default()
    } else {
        text.as_bytes().to_vec()
    }
}

pub fn split_url(url: &str) -> (String, String) {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let (authority, path) = match (rest.find('/'), rest.find('?')) {
        (Some(slash), Some(q)) if q < slash => (&rest[..q], format!("/{}", &rest[q..])),
        (Some(slash), _) => {
            let tail = &rest[slash + 1..];
            let p = if tail.is_empty() {
                "/".to_string()
            } else {
                format!("/{tail}")
            };
            (&rest[..slash], p)
        }
        (None, Some(q)) => (&rest[..q], format!("/{}", &rest[q..])),
        (None, None) => (rest, "/".to_string()),
    };
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        after_open
            .split_once(']')
            .map(|(ipv6, _)| ipv6)
            .unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    (host.to_string(), path)
}

pub fn protocol_from(version: &str) -> Protocol {
    let version = version.trim();
    if version.eq_ignore_ascii_case("h2")
        || version.eq_ignore_ascii_case("HTTP/2")
        || version.eq_ignore_ascii_case("HTTP/2.0")
    {
        Protocol::Http2
    } else {
        Protocol::Http11
    }
}

fn http_version(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Http2 => "HTTP/2",
        Protocol::WebSocket => "HTTP/1.1",
        Protocol::Tunnel => "HTTP/1.1",
        Protocol::Http11 | Protocol::Marker => "HTTP/1.1",
    }
}

fn iso_utc(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = duration.as_secs();
    let ms = duration.subsec_millis();
    let days = secs / 86_400;
    let time_of_day = secs % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60
    )
}

fn parse_tz_offset_secs(tz: &str) -> Option<i64> {
    if tz.is_empty() || tz.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let (sign, rest) = if let Some(r) = tz.strip_prefix('+') {
        (1i64, r)
    } else {
        let r = tz.strip_prefix('-')?;
        (-1i64, r)
    };
    let (hours, mins): (u64, u64) = if let Some((h, m)) = rest.split_once(':') {
        if h.len() != 2 || m.len() != 2 {
            return None;
        }
        (h.parse().ok()?, m.parse().ok()?)
    } else if rest.len() == 4 {
        (rest[..2].parse().ok()?, rest[2..].parse().ok()?)
    } else if rest.len() == 2 {
        (rest.parse().ok()?, 0)
    } else {
        return None;
    };
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(sign * (hours as i64 * 3600 + mins as i64 * 60))
}

pub fn parse_iso(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let sep = text.find(['T', 't', ' '])?;
    let date = &text[..sep];
    let rest = text[sep + 1..].trim();

    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() {
        return None;
    }

    let (clock_and_frac, offset_secs) =
        if let Some(stripped) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
            (stripped, 0i64)
        } else if let Some(tz_pos) = rest[1..].rfind(['+', '-']).map(|idx| idx + 1) {
            let offset = parse_tz_offset_secs(&rest[tz_pos..])?;
            (&rest[..tz_pos], offset)
        } else {
            (rest, 0i64)
        };

    let (clock_str, nanos) = match clock_and_frac.split_once(['.', ',']) {
        Some((c, frac)) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut ns = 0u32;
            let mut scale = 100_000_000u32;
            for b in frac.bytes().take(9) {
                ns += (b - b'0') as u32 * scale;
                scale /= 10;
            }
            (c, ns)
        }
        None => (clock_and_frac, 0u32),
    };

    let mut clock = clock_str.split(':');
    let hour: u64 = clock.next()?.parse().ok()?;
    let minute: u64 = clock.next()?.parse().ok()?;
    let second: u64 = clock.next()?.parse().ok()?;
    if clock.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let days = days_from_civil(year, month, day)?;
    let local_secs = days * 86_400 + (hour * 3600 + minute * 60 + second) as i64;
    let utc_secs = local_secs.checked_sub(offset_secs)?;
    if utc_secs < 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::new(utc_secs as u64, nanos))
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year as i32, month as u32, day as u32)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp as u64 + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe as i64 - 719_468)
}
