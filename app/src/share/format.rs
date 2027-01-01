use std::time::{SystemTime, UNIX_EPOCH};

use super::{
    BODY_CHARS, HEX_PREVIEW_CAP, IMAGE_INLINE_CAP, MESSAGE_CAP, ShareConnInfo, ShareFlow,
    ShareMessage,
};
use crate::redact::{
    RedactOptions, STRICT_REDACTED_BODY, clip_chars, redact_json_value, redact_string_value,
};
use crate::session::{Direction, Flow};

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

pub(super) fn extract_safe_image_preview(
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

pub(super) fn extract_form_rows(content_type: Option<&str>, bytes: &[u8]) -> Vec<(String, String)> {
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

pub(super) fn extract_hex_b64(bytes: &[u8]) -> String {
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

pub(super) fn extract_messages_bundle(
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

struct RequestShareFields {
    body: String,
    pretty: String,
    kind: String,
    form_rows: Vec<(String, String)>,
    hex_b64: String,
    raw_len: usize,
    graphql_op: Option<String>,
}

fn build_request_share_fields(
    flow: &Flow,
    req_ct: Option<&str>,
    redact: Option<&RedactOptions>,
    spilled: bool,
) -> RequestShareFields {
    if spilled {
        return RequestShareFields {
            body: String::new(),
            pretty: String::new(),
            kind: String::new(),
            form_rows: Vec::new(),
            hex_b64: String::new(),
            raw_len: 0,
            graphql_op: crate::present::graphql_operation_label(&flow.path, &[]),
        };
    }
    let (body, pretty, kind, parsed_json) = share_body_bundle(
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
    let graphql_op = if flow.request_body == STRICT_REDACTED_BODY {
        crate::present::graphql_operation_label(&flow.path, &[])
    } else {
        crate::present::graphql_operation_label_with_json(
            &flow.path,
            &flow.request_body,
            parsed_json.as_ref(),
        )
    };
    RequestShareFields {
        body,
        pretty,
        kind,
        form_rows: extract_form_rows(req_ct, &flow.request_body),
        hex_b64: extract_hex_b64(&flow.request_body),
        raw_len,
        graphql_op,
    }
}

struct ResponseShareFields {
    body: String,
    pretty: String,
    kind: String,
    hex_b64: String,
    raw_len: usize,
    image_data_url: Option<String>,
    image_dims: Option<(u32, u32)>,
}

fn build_response_share_fields(
    flow: &Flow,
    res_ct: Option<&str>,
    redact: Option<&RedactOptions>,
    spilled: bool,
) -> ResponseShareFields {
    if spilled {
        return ResponseShareFields {
            body: String::new(),
            pretty: String::new(),
            kind: String::new(),
            hex_b64: String::new(),
            raw_len: 0,
            image_data_url: None,
            image_dims: None,
        };
    }
    let (body, pretty, kind, _) = share_body_bundle(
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
    let (image_data_url, image_dims) = extract_safe_image_preview(res_ct, &flow.response_body);
    ResponseShareFields {
        body,
        pretty,
        kind,
        hex_b64: extract_hex_b64(&flow.response_body),
        raw_len,
        image_data_url,
        image_dims,
    }
}

pub(super) fn share_flow(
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
    let req = build_request_share_fields(flow, req_ct, redact, request_body_spilled);
    let res = build_response_share_fields(flow, res_ct, redact, response_body_spilled);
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
        color: flow.color().map(str::to_string),
        is_marker: flow.is_marker(),
        rule_hit: flow.rule_hit.clone(),
        comment: flow.comment.clone(),
        client_ip,
        relay_source: flow.relay_source().map(str::to_string),
        graphql_op: req.graphql_op,
        conn_info: share_conn_info(flow),
        query: crate::present::query_pairs(&flow.url),
        request_headers: flow.request_headers.clone(),
        response_headers: flow.response_headers.clone(),
        request_body_spilled,
        response_body_spilled,
        request_body: req.body,
        request_body_pretty: req.pretty,
        response_body: res.body,
        response_body_pretty: res.pretty,
        request_body_kind: req.kind,
        response_body_kind: res.kind,
        request_form_rows: req.form_rows,
        request_hex_b64: req.hex_b64,
        response_hex_b64: res.hex_b64,
        request_raw_len: req.raw_len,
        response_raw_len: res.raw_len,
        request_truncated: flow.request_truncated,
        response_truncated: flow.response_truncated,
        request_expired: flow.request_expired(),
        response_expired: flow.response_expired(),
        request_encoding_error: flow.request_encoding_error().map(str::to_string),
        response_encoding_error: flow.response_encoding_error().map(str::to_string),
        response_image_data_url: res.image_data_url,
        response_image_dims: res.image_dims,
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

pub(super) fn share_body_bundle(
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

pub(super) fn share_body(bytes: &[u8], truncated: bool) -> String {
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
