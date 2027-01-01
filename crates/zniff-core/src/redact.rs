//! Flow redaction helpers for safe HTML/HAR export, live share, and preview.

#[path = "redact_multipart.rs"]
mod redact_multipart;

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;

use crate::session::Flow;

use redact_multipart::{
    extract_multipart_boundary_param, redact_event_stream, redact_multipart_body,
};

/// Placeholder written in place of unstructured or binary bodies when `RedactOptions::strict` is on.
pub const STRICT_REDACTED_BODY: &[u8] =
    b"[REDACTED: unstructured or binary body omitted in strict mode]";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactOptions {
    pub enabled: bool,
    pub strict: bool,
    pub extra_fields: Vec<String>,
}

impl RedactOptions {
    pub fn new(enabled: bool, extra_raw: &str) -> Self {
        let mut strict = false;
        let extra_fields = extra_raw
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter_map(|s| {
                if s.eq_ignore_ascii_case("@strict") {
                    strict = true;
                    None
                } else {
                    Some(s.to_ascii_lowercase())
                }
            })
            .collect();
        Self {
            enabled,
            strict,
            extra_fields,
        }
    }

    pub const fn with_strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn to_wire_fields(&self) -> String {
        let mut items = self.extra_fields.clone();
        if self.strict {
            items.push("@strict".to_string());
        }
        items.join(", ")
    }

    pub fn is_sensitive_header(&self, name: &str) -> bool {
        const COMPACT_DEFAULT_HEADERS: &[&str] = &[
            "authorization",
            "proxyauthorization",
            "cookie",
            "setcookie",
            "xapikey",
            "xauthtoken",
            "xaccesstoken",
            "xcsrftoken",
            "xxsrftoken",
            "apikey",
        ];
        matches_sensitive_key(name, COMPACT_DEFAULT_HEADERS, &self.extra_fields)
    }

    pub fn is_sensitive_field(&self, name: &str) -> bool {
        const COMPACT_DEFAULT_FIELDS: &[&str] = &[
            "password",
            "passwd",
            "pass",
            "pwd",
            "secret",
            "clientsecret",
            "token",
            "accesstoken",
            "refreshtoken",
            "idtoken",
            "authtoken",
            "apikey",
            "privatekey",
            "sessionid",
            "sid",
            "session",
            "jwt",
            "authorization",
            "proxyauthorization",
            "credential",
            "credentials",
            "cvv",
            "cvc",
            "ssn",
            "pin",
            "cookie",
            "cookies",
            "setcookie",
            "xapikey",
            "xauthtoken",
            "xaccesstoken",
            "xcsrftoken",
            "xxsrftoken",
            "csrftoken",
            "xsrftoken",
            "csrf",
            "xsrf",
        ];
        matches_sensitive_key(name, COMPACT_DEFAULT_FIELDS, &self.extra_fields)
    }
}

fn matches_sensitive_key(name: &str, defaults: &[&str], extra_fields: &[String]) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    const STACK_CAP: usize = 128;
    if trimmed.len() <= STACK_CAP {
        let mut lower_buf = [0u8; STACK_CAP];
        let mut compact_buf = [0u8; STACK_CAP];
        let mut compact_len = 0usize;
        for (idx, &b) in trimmed.as_bytes().iter().enumerate() {
            let lb = b.to_ascii_lowercase();
            lower_buf[idx] = lb;
            if lb != b'-' && lb != b'_' {
                compact_buf[compact_len] = lb;
                compact_len += 1;
            }
        }
        let lower = std::str::from_utf8(&lower_buf[..trimmed.len()]).unwrap_or_default();
        let compact = std::str::from_utf8(&compact_buf[..compact_len]).unwrap_or_default();
        return defaults.contains(&compact) || matches_extra_field(extra_fields, lower, compact);
    }

    let lower = trimmed.to_ascii_lowercase();
    let compact: String = lower.chars().filter(|&c| c != '-' && c != '_').collect();
    defaults.contains(&compact.as_str()) || matches_extra_field(extra_fields, &lower, &compact)
}

fn matches_extra_field(extra_fields: &[String], lower: &str, compact: &str) -> bool {
    extra_fields
        .iter()
        .any(|extra| extra == lower || eq_compact_ascii_lower(extra, compact))
}

fn eq_compact_ascii_lower(raw: &str, compact: &str) -> bool {
    raw.bytes()
        .filter(|&b| b != b'-' && b != b'_')
        .map(|b| b.to_ascii_lowercase())
        .eq(compact.bytes())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactReport {
    pub redacted_headers: usize,
    pub redacted_query_params: usize,
    pub redacted_body_fields: usize,
    pub unsanitizable_req_body: bool,
    pub unsanitizable_res_body: bool,
    pub strict_masked_req_body: bool,
    pub strict_masked_res_body: bool,
}

impl RedactReport {
    pub fn total_redacted(&self) -> usize {
        self.redacted_headers + self.redacted_query_params + self.redacted_body_fields
    }

    pub fn has_unsanitizable_body(&self) -> bool {
        self.unsanitizable_req_body || self.unsanitizable_res_body
    }

    pub fn has_strict_masked_body(&self) -> bool {
        self.strict_masked_req_body || self.strict_masked_res_body
    }

    pub fn note(&self) -> Option<String> {
        let total = self.total_redacted();
        match (
            self.unsanitizable_req_body,
            self.unsanitizable_res_body,
            self.strict_masked_req_body,
            self.strict_masked_res_body,
        ) {
            (true, true, _, _) => Some("[REDACTED; req/res body format not sanitizable]".into()),
            (true, false, _, _) => Some("[REDACTED; req body format not sanitizable]".into()),
            (false, true, _, _) => Some("[REDACTED; res body format not sanitizable]".into()),
            (false, false, true, true) => {
                Some("[REDACTED; req/res body omitted in strict mode]".into())
            }
            (false, false, true, false) => {
                Some("[REDACTED; req body omitted in strict mode]".into())
            }
            (false, false, false, true) => {
                Some("[REDACTED; res body omitted in strict mode]".into())
            }
            (false, false, false, false) if total > 0 => Some("[REDACTED]".into()),
            (false, false, false, false) => None,
        }
    }
}

pub fn redact_flow(flow: &Flow, opts: &RedactOptions) -> (Flow, RedactReport) {
    let mut out = flow.clone();
    if !opts.enabled {
        return (out, RedactReport::default());
    }
    let mut report = RedactReport::default();

    for (name, value) in &mut out.request_headers {
        if let Some(new_val) = redact_header_value(name, value, opts)
            && *value != new_val
        {
            *value = new_val;
            report.redacted_headers += 1;
        }
    }
    for (name, value) in &mut out.response_headers {
        if let Some(new_val) = redact_header_value(name, value, opts)
            && *value != new_val
        {
            *value = new_val;
            report.redacted_headers += 1;
        }
    }
    let mut trailers = out.response_trailers().to_vec();
    let mut trailers_changed = false;
    for (name, value) in &mut trailers {
        if let Some(new_val) = redact_header_value(name, value, opts)
            && *value != new_val
        {
            *value = new_val;
            report.redacted_headers += 1;
            trailers_changed = true;
        }
    }
    if trailers_changed {
        out.set_response_trailers(trailers);
    }

    let (new_url, url_q_count) = redact_url_query(&out.url, opts);
    out.url = new_url;
    let (new_path, path_q_count) = redact_url_query(&out.path, opts);
    out.path = new_path;
    report.redacted_query_params += url_q_count.max(path_q_count);

    let req_ct = crate::present::content_type(&out.request_headers)
        .unwrap_or("")
        .to_string();
    if !out.request_body.is_empty() {
        let (new_body, count, unsanitizable, strict_masked) =
            redact_body_bytes(&out.request_body, &req_ct, opts);
        out.request_body = new_body;
        report.redacted_body_fields += count;
        report.unsanitizable_req_body = unsanitizable;
        report.strict_masked_req_body = strict_masked;
    }

    let res_ct = crate::present::content_type(&out.response_headers)
        .unwrap_or("")
        .to_string();
    if !out.response_body.is_empty() {
        let (new_body, count, unsanitizable, strict_masked) =
            redact_body_bytes(&out.response_body, &res_ct, opts);
        out.response_body = new_body;
        report.redacted_body_fields += count;
        report.unsanitizable_res_body = unsanitizable;
        report.strict_masked_res_body = strict_masked;
    }

    redact_flow_messages(&mut out, opts, &mut report);

    if let Some(note) = report.note() {
        if out.comment.is_empty() {
            out.comment = note;
        } else if !out.comment.contains("[REDACTED") {
            out.comment = format!("{} {note}", out.comment);
        }
    }

    (out, report)
}

fn redact_flow_messages(out: &mut Flow, opts: &RedactOptions, report: &mut RedactReport) {
    for msg in &mut out.messages {
        let is_binary_frame = msg.kind == "二进制" || msg.kind.eq_ignore_ascii_case("binary");
        if opts.strict && is_binary_frame {
            let strict_str = String::from_utf8_lossy(STRICT_REDACTED_BODY).into_owned();
            if msg.text != strict_str {
                msg.text = strict_str;
                report.redacted_body_fields += 1;
            }
        } else if let Ok(mut json_val) = serde_json::from_str::<serde_json::Value>(&msg.text) {
            let count = redact_json_value(&mut json_val, opts);
            if count > 0
                && let Ok(serialized) = serde_json::to_string(&json_val)
            {
                msg.text = serialized;
                report.redacted_body_fields += count;
            }
        } else {
            let count = redact_string_value(&mut msg.text, opts, 0);
            report.redacted_body_fields += count;
        }
    }
}

fn redact_header_value(name: &str, value: &str, opts: &RedactOptions) -> Option<String> {
    if !opts.is_sensitive_header(name) {
        return None;
    }
    let lower = name.trim().to_ascii_lowercase();
    if lower == "authorization" || lower == "proxy-authorization" {
        let trimmed = value.trim();
        if let Some((scheme, rest)) = trimmed.split_once(char::is_whitespace)
            && !rest.trim().is_empty()
        {
            return Some(format!("{scheme} [REDACTED]"));
        }
        return Some("[REDACTED]".into());
    }
    if lower == "cookie" {
        let parts: Vec<String> = value
            .split(';')
            .map(|seg| {
                let s = seg.trim();
                if let Some((k, _)) = s.split_once('=') {
                    format!("{}=[REDACTED]", k.trim())
                } else if s.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".into()
                }
            })
            .filter(|s| !s.is_empty())
            .collect();
        return Some(parts.join("; "));
    }
    if lower == "set-cookie" {
        let mut iter = value.split(';');
        let first = iter.next().unwrap_or("").trim();
        let redacted_first = if let Some((k, _)) = first.split_once('=') {
            format!("{}=[REDACTED]", k.trim())
        } else {
            "[REDACTED]".into()
        };
        let mut out = vec![redacted_first];
        for attr in iter {
            let attr_trimmed = attr.trim();
            if !attr_trimmed.is_empty() {
                out.push(attr_trimmed.to_string());
            }
        }
        return Some(out.join("; "));
    }
    Some("[REDACTED]".into())
}

fn redact_url_query(url_or_path: &str, opts: &RedactOptions) -> (String, usize) {
    let Some((before_q, after_q)) = url_or_path.split_once('?') else {
        return (url_or_path.to_string(), 0);
    };
    let (query, frag) = match after_q.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (after_q, None),
    };
    let (new_query, count) = redact_urlencoded_pairs(query, opts);
    if count == 0 {
        return (url_or_path.to_string(), 0);
    }
    let mut out = format!("{before_q}?{new_query}");
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    (out, count)
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 3);
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn redact_urlencoded_pairs(query: &str, opts: &RedactOptions) -> (String, usize) {
    let mut count = 0;
    let mut parts = Vec::new();
    for seg in query.split('&') {
        if let Some((k, v)) = seg.split_once('=') {
            let decoded_k = percent_decode_key(k);
            if opts.is_sensitive_field(&decoded_k) && v != "[REDACTED]" && v != "%5BREDACTED%5D" {
                parts.push(format!("{k}=[REDACTED]"));
                count += 1;
            } else if v.contains('?') {
                let (new_v, v_count) = redact_url_query(v, opts);
                if v_count > 0 {
                    parts.push(format!("{k}={new_v}"));
                    count += v_count;
                } else {
                    parts.push(seg.to_string());
                }
            } else if v.contains("%3F")
                || v.contains("%3f")
                || ((v.contains("%3D") || v.contains("%3d"))
                    && (v.contains("%26")
                        || percent_decode_key(v)
                            .split_once('=')
                            .is_some_and(|(sub_k, _)| {
                                opts.is_sensitive_field(&percent_decode_key(sub_k))
                            })))
            {
                let decoded_v = percent_decode_key(v);
                let (new_decoded_v, v_count) = if decoded_v.contains('?') {
                    redact_url_query(&decoded_v, opts)
                } else {
                    redact_urlencoded_pairs(&decoded_v, opts)
                };
                if v_count > 0 {
                    let re_encoded = percent_encode_component(&new_decoded_v);
                    parts.push(format!("{k}={re_encoded}"));
                    count += v_count;
                } else {
                    parts.push(seg.to_string());
                }
            } else {
                parts.push(seg.to_string());
            }
        } else {
            parts.push(seg.to_string());
        }
    }
    (parts.join("&"), count)
}

pub(crate) fn percent_decode_key(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn finish_unsanitizable_body(body: &[u8], opts: &RedactOptions) -> (Vec<u8>, usize, bool, bool) {
    if opts.strict {
        (STRICT_REDACTED_BODY.to_vec(), 1, false, true)
    } else {
        (body.to_vec(), 0, true, false)
    }
}

fn redact_body_bytes(
    body: &[u8],
    content_type: &str,
    opts: &RedactOptions,
) -> (Vec<u8>, usize, bool, bool) {
    if body.is_empty() || body == STRICT_REDACTED_BODY {
        return (body.to_vec(), 0, false, false);
    }
    let ct_lower = content_type.to_ascii_lowercase();
    if ct_lower.contains("multipart/form-data") {
        if let Some(boundary) = extract_multipart_boundary_param(content_type)
            && let Some(res) = redact_multipart_body(body, &boundary, opts)
        {
            return res;
        }
        return finish_unsanitizable_body(body, opts);
    }
    let Ok(text) = std::str::from_utf8(body) else {
        return finish_unsanitizable_body(body, opts);
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (body.to_vec(), 0, false, false);
    }
    if ct_lower.contains("event-stream") {
        let (redacted_sse, count) = redact_event_stream(text, opts);
        if count > 0 {
            return (redacted_sse.into_bytes(), count, false, false);
        }
        return (body.to_vec(), 0, false, false);
    }
    let looks_json = ct_lower.contains("json")
        || (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    if looks_json {
        if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let count = redact_json_value(&mut val, opts);
            if count > 0
                && let Ok(out) = serde_json::to_vec(&val)
            {
                return (out, count, false, false);
            }
            return (body.to_vec(), 0, false, false);
        }
        if ct_lower.contains("json") {
            return finish_unsanitizable_body(body, opts);
        }
    }
    if ct_lower.contains("application/x-www-form-urlencoded") {
        let (redacted_form, count) = redact_urlencoded_pairs(text, opts);
        if count > 0 {
            return (redacted_form.into_bytes(), count, false, false);
        }
        return (body.to_vec(), 0, false, false);
    }
    finish_unsanitizable_body(body, opts)
}

pub fn redact_json_value(val: &mut serde_json::Value, opts: &RedactOptions) -> usize {
    redact_json_value_depth(val, opts, 0)
}

fn redact_json_value_depth(
    val: &mut serde_json::Value,
    opts: &RedactOptions,
    depth: usize,
) -> usize {
    if depth > 16 {
        return 0;
    }
    match val {
        serde_json::Value::Object(map) => {
            let mut count = 0;
            for (k, v) in map.iter_mut() {
                if opts.is_sensitive_field(k) && !v.is_null() {
                    if v.as_str() != Some("[REDACTED]") {
                        *v = serde_json::Value::String("[REDACTED]".into());
                        count += 1;
                    }
                } else {
                    count += redact_json_value_depth(v, opts, depth);
                }
            }
            count
        }
        serde_json::Value::Array(arr) => arr
            .iter_mut()
            .map(|item| redact_json_value_depth(item, opts, depth))
            .sum(),
        serde_json::Value::String(s) => redact_string_value(s, opts, depth),
        _ => 0,
    }
}

pub fn redact_string_value(s: &mut String, opts: &RedactOptions, depth: usize) -> usize {
    if s == "[REDACTED]" {
        return 0;
    }
    let trimmed = s.trim();
    // 1. Unpack stringified JSON if it starts with { or [
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && let Ok(mut nested) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let count = redact_json_value_depth(&mut nested, opts, depth + 1);
        if count > 0
            && let Ok(serialized) = serde_json::to_string(&nested)
        {
            *s = serialized;
            return count;
        }
        return 0;
    }

    // 2. Redact URL query parameters if it contains '?'
    if s.contains('?') {
        let (new_s, count) = redact_url_query(s, opts);
        if count > 0 {
            *s = new_s;
        }
        return count;
    }

    // 2b. Redact percent-encoded URL query parameters if it contains %3F or %3f
    if s.contains("%3F") || s.contains("%3f") {
        let decoded = percent_decode_key(s);
        if decoded.contains('?') {
            let (new_decoded, count) = redact_url_query(&decoded, opts);
            if count > 0 {
                *s = percent_encode_component(&new_decoded);
            }
            return count;
        }
    }

    // 3. Redact standalone urlencoded query string (e.g. "token=xyz&secret=123" or single pair "password=123")
    if s.contains('=')
        && (s.contains('&')
            || s.split_once('=')
                .is_some_and(|(k, _)| opts.is_sensitive_field(&percent_decode_key(k))))
    {
        let (new_s, count) = redact_urlencoded_pairs(s, opts);
        if count > 0 {
            *s = new_s;
            return count;
        }
    }

    0
}

pub fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub fn format_redact_preview(
    flow: &Flow,
    opts: &RedactOptions,
    zh: bool,
) -> (String, String, RedactReport) {
    let mut enabled_opts = opts.clone();
    enabled_opts.enabled = true;
    let (sanitized, report) = redact_flow(flow, &enabled_opts);
    (
        format_flow_snapshot(flow, zh),
        format_flow_snapshot(&sanitized, zh),
        report,
    )
}

fn format_flow_snapshot(flow: &Flow, zh: bool) -> String {
    let mut lines = Vec::new();
    lines.push(format!("{} {}", flow.method, flow.url));
    if !flow.comment.is_empty() {
        let label = if zh { "备注" } else { "Note" };
        lines.push(format!("# {label}: {}", flow.comment));
    }
    lines.push(String::new());
    lines.push(if zh {
        "--- 请求头 ---".into()
    } else {
        "--- Request Headers ---".into()
    });
    for (k, v) in &flow.request_headers {
        lines.push(format!("{k}: {v}"));
    }
    if !flow.request_body.is_empty() {
        lines.push(String::new());
        lines.push(if zh {
            "--- 请求 Body ---".into()
        } else {
            "--- Request Body ---".into()
        });
        let req_ct = crate::present::content_type(&flow.request_headers);
        if let Ok(text) = std::str::from_utf8(&flow.request_body) {
            lines.push(clip_chars(
                &crate::present::pretty_body(req_ct, text),
                4_000,
            ));
        } else {
            lines.push(format!("[binary {} bytes]", flow.request_body.len()));
        }
    }
    if !flow.response_headers.is_empty() || flow.status.is_some() {
        lines.push(String::new());
        lines.push(if zh {
            format!("--- 响应头 ({}) ---", flow.status.unwrap_or(0))
        } else {
            format!("--- Response Headers ({}) ---", flow.status.unwrap_or(0))
        });
        for (k, v) in &flow.response_headers {
            lines.push(format!("{k}: {v}"));
        }
    }
    if !flow.response_body.is_empty() {
        lines.push(String::new());
        lines.push(if zh {
            "--- 响应 Body ---".into()
        } else {
            "--- Response Body ---".into()
        });
        let res_ct = crate::present::content_type(&flow.response_headers);
        if let Ok(text) = std::str::from_utf8(&flow.response_body) {
            lines.push(clip_chars(
                &crate::present::pretty_body(res_ct, text),
                4_000,
            ));
        } else {
            lines.push(format!("[binary {} bytes]", flow.response_body.len()));
        }
    }
    lines.join("\n")
}
