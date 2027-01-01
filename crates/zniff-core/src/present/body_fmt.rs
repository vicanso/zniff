//! Textual, binary, form, multipart, Protobuf, MessagePack, and body search formatters.

use super::graphql_fmt::pretty_graphql_value;
use super::timing::format_count;

pub fn query_pairs(url: &str) -> Vec<(String, String)> {
    let Some(query) = url.split_once('?').map(|(_, query)| query) else {
        return Vec::new();
    };
    let query = query.split('#').next().unwrap_or(query);
    if query.is_empty() {
        return Vec::new();
    }
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

pub fn pretty_body(content_type: Option<&str>, body: &str) -> String {
    pretty_body_with_json(content_type, body).0
}

/// Formats a textual payload when possible and returns any parsed JSON AST
/// so detail views can populate the JSON tree without parsing twice.
pub fn pretty_body_with_json(
    content_type: Option<&str>,
    body: &str,
) -> (String, Option<serde_json::Value>) {
    let kind = content_type.unwrap_or("").to_ascii_lowercase();
    let parsed = if kind.contains("json") || kind.contains("graphql") || looks_like_json(body) {
        serde_json::from_str::<serde_json::Value>(body).ok()
    } else {
        None
    };
    if let Some(ref value) = parsed {
        if let Some(gql) = pretty_graphql_value(value) {
            return (gql, parsed);
        }
        if (kind.contains("json") || looks_like_json(body))
            && let Ok(pretty) = serde_json::to_string_pretty(value)
        {
            return (pretty, parsed);
        }
    }
    (pretty_body_fallback(content_type, &kind, body), parsed)
}

fn pretty_body_fallback(content_type: Option<&str>, kind: &str, body: &str) -> String {
    if let Some(pairs) = multipart_pairs(content_type, body.as_bytes()) {
        return pairs
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if kind.contains("x-www-form-urlencoded")
        || (!kind.contains('/') && body.contains('=') && body.contains('&'))
    {
        return pretty_form(body);
    }
    if kind.contains("xml") || kind.contains("html") {
        return pretty_markup(body);
    }
    body.to_string()
}

/// Decodes binary Protobuf (including gRPC length-prefixed frames) or MessagePack
/// payloads into a human-readable string when `pretty` mode is active.
pub fn pretty_binary_body(content_type: Option<&str>, body: &[u8]) -> Option<String> {
    pretty_binary_body_with_json(content_type, body).0
}

/// Like [`pretty_binary_body`], also returning the parsed JSON value for MessagePack
/// payloads so callers do not decode the MessagePack buffer twice.
pub fn pretty_binary_body_with_json(
    content_type: Option<&str>,
    body: &[u8],
) -> (Option<String>, Option<serde_json::Value>) {
    if is_msgpack(content_type) {
        let Some(val) = decode_msgpack_value(body) else {
            return (None, None);
        };
        let pretty = serde_json::to_string_pretty(&val).ok();
        return (pretty, Some(val));
    }
    if is_protobuf(content_type) {
        return (decode_protobuf_wire(content_type, body), None);
    }
    (None, None)
}

fn append_filtered_line(out: &mut String, line_no: usize, line: &str) {
    use std::fmt::Write as _;
    if !out.is_empty() {
        out.push('\n');
    }
    let _ = write!(out, "[L{line_no}] {line}");
}

fn filter_body_lines_ascii(text: &str, trimmed: &str) -> (usize, String) {
    let needle = trimmed.as_bytes();
    let mut needle_lower: Option<String> = None;
    let mut hits = 0usize;
    let mut out = String::new();
    for (idx, line) in text.lines().enumerate() {
        let line_hits = if line.is_ascii() {
            count_bytes_ascii_ignore_case(line.as_bytes(), needle)
        } else {
            let nl = needle_lower.get_or_insert_with(|| trimmed.to_ascii_lowercase());
            line.to_lowercase().matches(nl.as_str()).count()
        };
        if line_hits > 0 {
            hits += line_hits;
            append_filtered_line(&mut out, idx + 1, line);
        }
    }
    (hits, out)
}

/// Case-insensitive keyword search inside a body text. Returns `(match_count, filtered_text)`
/// where each matching line is prefixed with `[L<n>] ` so its original line number stays visible.
pub fn filter_body_lines(text: &str, query: &str) -> (usize, String) {
    let trimmed = query.trim();
    if trimmed.is_empty() || text.is_empty() {
        return (0, text.to_string());
    }
    if trimmed.is_ascii() {
        return filter_body_lines_ascii(text, trimmed);
    }
    let needle = trimmed.to_lowercase();
    let mut hits = 0usize;
    let mut out = String::new();
    for (idx, line) in text.lines().enumerate() {
        let line_hits = line.to_lowercase().matches(&needle).count();
        if line_hits > 0 {
            hits += line_hits;
            append_filtered_line(&mut out, idx + 1, line);
        }
    }
    (hits, out)
}

/// Formats binary bytes as 16-bytes-per-line hex without line numbers.
pub fn hex_dump_raw(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity((bytes.len() / 16 + 1) * 76);
    for (line_idx, chunk) in bytes.chunks(16).enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        for (byte_idx, b) in chunk.iter().enumerate() {
            if byte_idx > 0 {
                out.push(' ');
            }
            let _ = write!(&mut out, "{b:02x}");
        }
    }
    out
}

pub(super) fn looks_like_json(body: &str) -> bool {
    let trimmed = body.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

pub fn is_form(content_type: Option<&str>, body: &str) -> bool {
    let kind = content_type.unwrap_or("").to_ascii_lowercase();
    kind.contains("x-www-form-urlencoded")
        || (!kind.contains('/') && body.contains('=') && body.contains('&'))
}

pub fn form_pairs(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

/// Parses a `multipart/form-data` body into `(field_name, summary_or_value)` pairs
/// when the `Content-Type` header supplies a valid `boundary` parameter.
pub fn multipart_pairs(content_type: Option<&str>, body: &[u8]) -> Option<Vec<(String, String)>> {
    let ct = content_type?;
    if !ct.to_ascii_lowercase().contains("multipart/form-data") {
        return None;
    }
    let boundary = extract_multipart_boundary(ct)?;
    if boundary.is_empty() || body.is_empty() {
        return None;
    }
    let marker = format!("--{boundary}");
    let marker_bytes = marker.as_bytes();
    let mut parts = Vec::new();
    let mut cursor = 0usize;
    while let Some(pos) = find_subslice(&body[cursor..], marker_bytes) {
        let start = cursor + pos + marker_bytes.len();
        if body[start..].starts_with(b"--") {
            break;
        }
        let after_line = if body[start..].starts_with(b"\r\n") {
            start + 2
        } else if body[start..].starts_with(b"\n") {
            start + 1
        } else {
            cursor = start;
            continue;
        };
        let Some(next_rel) = find_subslice(&body[after_line..], marker_bytes) else {
            break;
        };
        let mut part_end = after_line + next_rel;
        if part_end >= after_line + 2 && &body[part_end - 2..part_end] == b"\r\n" {
            part_end -= 2;
        } else if part_end > after_line && body[part_end - 1] == b'\n' {
            part_end -= 1;
        }
        if let Some(pair) = parse_multipart_part(&body[after_line..part_end]) {
            parts.push(pair);
        }
        cursor = after_line + next_rel;
    }
    if parts.is_empty() { None } else { Some(parts) }
}

fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    for segment in content_type.split(';').skip(1) {
        let segment = segment.trim();
        let Some((key, value)) = segment.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("boundary") {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_multipart_part(part: &[u8]) -> Option<(String, String)> {
    let (head_bytes, payload) = if let Some(pos) = find_subslice(part, b"\r\n\r\n") {
        (&part[..pos], &part[pos + 4..])
    } else {
        let pos = find_subslice(part, b"\n\n")?;
        (&part[..pos], &part[pos + 2..])
    };
    let head_str = std::str::from_utf8(head_bytes).ok()?;
    let mut name = String::new();
    let mut filename: Option<String> = None;
    let mut part_ct: Option<String> = None;
    for line in head_str.lines() {
        let line = line.trim();
        let Some((h_name, h_val)) = line.split_once(':') else {
            continue;
        };
        let h_name = h_name.trim();
        let h_val = h_val.trim();
        if h_name.eq_ignore_ascii_case("content-disposition") {
            for param in h_val.split(';').skip(1) {
                let Some((k, v)) = param.trim().split_once('=') else {
                    continue;
                };
                let k = k.trim();
                let v = v.trim().trim_matches('"');
                if k.eq_ignore_ascii_case("name") {
                    name = v.to_string();
                } else if k.eq_ignore_ascii_case("filename") {
                    filename = Some(v.to_string());
                }
            }
        } else if h_name.eq_ignore_ascii_case("content-type") && !h_val.is_empty() {
            part_ct = Some(h_val.to_string());
        }
    }
    if name.is_empty() {
        name = filename.clone().unwrap_or_else(|| "part".to_string());
    }
    let value = format_multipart_part_value(filename, part_ct.as_deref(), payload);
    Some((name, value))
}

fn format_multipart_part_value(
    filename: Option<String>,
    part_ct: Option<&str>,
    payload: &[u8],
) -> String {
    match (filename, std::str::from_utf8(payload)) {
        (Some(fname), Ok(text)) if payload.len() <= 256 && !text.contains('\0') => {
            let ct_note = part_ct.unwrap_or("text/plain");
            if text.is_empty() {
                format!("[{fname} · {ct_note} · 0 B]")
            } else {
                format!(
                    "[{fname} · {ct_note} · {}] {text}",
                    format_count(payload.len() as u64)
                )
            }
        }
        (Some(fname), _) => {
            let ct_note = part_ct.unwrap_or("application/octet-stream");
            format!(
                "[{fname} · {ct_note} · {}]",
                format_count(payload.len() as u64)
            )
        }
        (None, Ok(text)) => text.to_string(),
        (None, Err(_)) => format!(
            "[{} · {}]",
            part_ct.unwrap_or("binary"),
            format_count(payload.len() as u64)
        ),
    }
}

fn pretty_form(body: &str) -> String {
    form_pairs(body)
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn pretty_markup(body: &str) -> String {
    let mut out = String::new();
    let mut depth: i32 = 0;
    let mut at_line_start = true;
    for line in body.split_inclusive('>') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let closing = trimmed.starts_with("</");
        let declaration = trimmed.starts_with("<!") || trimmed.starts_with("<?");
        if closing {
            depth = depth.saturating_sub(1);
        }
        if !at_line_start {
            out.push('\n');
        }
        for _ in 0..depth.max(0) {
            out.push_str("  ");
        }
        out.push_str(trimmed);
        at_line_start = false;
        let self_closing = trimmed.ends_with("/>") || declaration;
        if !closing && !self_closing && trimmed.starts_with('<') {
            depth += 1;
        }
    }
    if out.is_empty() {
        body.to_string()
    } else {
        out
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = &text[index + 1..index + 3];
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    index += 3;
                } else {
                    out.push(b'%');
                    index += 1;
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// Finds the first byte offset at or after `start` where `needle` matches `haystack`
/// using ASCII case-insensitive byte comparison.
pub fn find_bytes_ascii_ignore_case(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    let Some((&first, rest)) = needle.split_first() else {
        return (start <= haystack.len()).then_some(start);
    };
    if needle.len() > haystack.len().saturating_sub(start) {
        return None;
    }
    let search_head = &haystack[start..=haystack.len() - needle.len()];
    let first_lo = first.to_ascii_lowercase();
    let first_up = first.to_ascii_uppercase();
    let mut offset = 0;
    while let Some(rel) = memchr::memchr2(first_lo, first_up, &search_head[offset..]) {
        let abs_tail_start = start + offset + rel + 1;
        if haystack[abs_tail_start..abs_tail_start + rest.len()].eq_ignore_ascii_case(rest) {
            return Some(start + offset + rel);
        }
        offset += rel + 1;
    }
    None
}

fn count_bytes_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(hit) = find_bytes_ascii_ignore_case(haystack, needle, pos) {
        count += 1;
        pos = hit + needle.len();
    }
    count
}

pub(super) fn contains_bytes_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    find_bytes_ascii_ignore_case(haystack, needle, 0).is_some()
}

pub fn is_protobuf(content_type: Option<&str>) -> bool {
    let Some(ct) = content_type else {
        return false;
    };
    let lower = ct.to_ascii_lowercase();
    lower.contains("protobuf")
        || lower.contains("application/grpc")
        || lower.contains("x-google-protobuf")
}

/// Decodes a binary Protobuf or gRPC wire payload without requiring a `.proto` schema.
pub fn decode_protobuf_wire(content_type: Option<&str>, body: &[u8]) -> Option<String> {
    if !is_protobuf(content_type) || body.is_empty() {
        return None;
    }
    let lower = content_type.unwrap_or("").to_ascii_lowercase();
    if lower.contains("grpc")
        && let Some(grpc_out) = decode_grpc_frames(body)
    {
        return Some(grpc_out);
    }
    let mut out = String::new();
    if decode_proto_fields(body, 0, &mut out) && !out.is_empty() {
        Some(out.trim_end().to_string())
    } else {
        None
    }
}

fn decode_grpc_frames(body: &[u8]) -> Option<String> {
    if body.len() < 5 || (body[0] != 0 && body[0] != 1) {
        return None;
    }
    let mut cursor = 0usize;
    let mut frames = Vec::new();
    while cursor + 5 <= body.len() {
        let compressed = body[cursor];
        if compressed > 1 {
            return None;
        }
        let frame_len = u32::from_be_bytes(body[cursor + 1..cursor + 5].try_into().ok()?) as usize;
        if cursor + 5 + frame_len > body.len() {
            return None;
        }
        frames.push((compressed == 1, &body[cursor + 5..cursor + 5 + frame_len]));
        cursor += 5 + frame_len;
    }
    if cursor != body.len() || frames.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (idx, (compressed, payload)) in frames.into_iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        if compressed {
            out.push_str(&format!(
                "# gRPC frame #{} (compressed, {} B)",
                idx + 1,
                payload.len()
            ));
        } else if payload.is_empty() {
            out.push_str(&format!("# gRPC frame #{} (0 B)", idx + 1));
        } else {
            let mut decoded = String::new();
            if !decode_proto_fields(payload, 0, &mut decoded) {
                return None;
            }
            if idx > 0 {
                out.push_str(&format!("# gRPC frame #{}\n", idx + 1));
            }
            out.push_str(decoded.trim_end());
        }
    }
    (!out.is_empty()).then_some(out)
}

fn decode_proto_fields(bytes: &[u8], depth: usize, out: &mut String) -> bool {
    if depth > 6 || bytes.is_empty() {
        return false;
    }
    let mut cursor = 0usize;
    let mut count = 0usize;
    while cursor < bytes.len() {
        let Some((tag, next)) = read_varint(bytes, cursor) else {
            return false;
        };
        cursor = next;
        let field_num = tag >> 3;
        let wire_type = (tag & 0x07) as u8;
        if field_num == 0 || field_num > 536_870_911 {
            return false;
        }
        let indent = "  ".repeat(depth);
        match wire_type {
            0 => {
                let Some((val, next)) = read_varint(bytes, cursor) else {
                    return false;
                };
                cursor = next;
                out.push_str(&format!("{indent}field #{field_num} (varint): {val}\n"));
            }
            1 => {
                if cursor + 8 > bytes.len() {
                    return false;
                }
                let raw: [u8; 8] = bytes[cursor..cursor + 8].try_into().unwrap();
                cursor += 8;
                let u_val = u64::from_le_bytes(raw);
                out.push_str(&format!("{indent}field #{field_num} (fixed64): {u_val}\n"));
            }
            2 => {
                let Some((len_u64, next)) = read_varint(bytes, cursor) else {
                    return false;
                };
                let len = len_u64 as usize;
                cursor = next;
                if cursor + len > bytes.len() {
                    return false;
                }
                let sub = &bytes[cursor..cursor + len];
                cursor += len;
                decode_proto_length_delimited(field_num, sub, depth, &indent, out);
            }
            5 => {
                if cursor + 4 > bytes.len() {
                    return false;
                }
                let raw: [u8; 4] = bytes[cursor..cursor + 4].try_into().unwrap();
                cursor += 4;
                let u_val = u32::from_le_bytes(raw);
                out.push_str(&format!("{indent}field #{field_num} (fixed32): {u_val}\n"));
            }
            _ => return false,
        }
        count += 1;
        if out.len() > 256 * 1024 {
            break;
        }
    }
    count > 0 && cursor == bytes.len()
}

fn decode_proto_length_delimited(
    field_num: u64,
    sub: &[u8],
    depth: usize,
    indent: &str,
    out: &mut String,
) {
    if let Ok(s) = std::str::from_utf8(sub)
        && !s.is_empty()
        && s.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    {
        out.push_str(&format!("{indent}field #{field_num} (string): {s:?}\n"));
    } else if !sub.is_empty() && depth < 5 {
        let mut nested = String::new();
        if decode_proto_fields(sub, depth + 1, &mut nested) && !nested.is_empty() {
            out.push_str(&format!(
                "{indent}field #{field_num} (message): {{\n{nested}{indent}}}\n"
            ));
        } else {
            out.push_str(&format!(
                "{indent}field #{field_num} (bytes, {} B): {}\n",
                sub.len(),
                hex_preview(sub, 24)
            ));
        }
    } else {
        out.push_str(&format!(
            "{indent}field #{field_num} (bytes, {} B): {}\n",
            sub.len(),
            hex_preview(sub, 24)
        ));
    }
}

fn read_varint(bytes: &[u8], mut cursor: usize) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while cursor < bytes.len() {
        let b = bytes[cursor];
        cursor += 1;
        result |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((result, cursor));
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn hex_preview(bytes: &[u8], limit: usize) -> String {
    if bytes.is_empty() {
        return "\"\"".into();
    }
    let shown = bytes.len().min(limit);
    let mut hex = bytes[..shown]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes.len() > shown {
        hex.push_str(" …");
    }
    hex
}

pub fn is_msgpack(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("msgpack"))
}

fn decode_msgpack_value(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    let mut pos = 0usize;
    let val = read_msgpack_value(body, &mut pos, 0)?;
    (pos == body.len()).then_some(val)
}

/// Decodes a binary MessagePack payload into pretty-printed JSON.
pub fn decode_msgpack_to_json(body: &[u8]) -> Option<String> {
    let val = decode_msgpack_value(body)?;
    serde_json::to_string_pretty(&val).ok()
}

/// Parses a stored body payload (UTF-8 JSON/GraphQL-JSON or MessagePack) into a JSON value.
pub fn parse_json_body(content_type: Option<&str>, body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    if is_msgpack(content_type) {
        return decode_msgpack_value(body);
    }
    let text = std::str::from_utf8(body).ok()?;
    let kind = content_type.unwrap_or("").to_ascii_lowercase();
    if kind.contains("json") || kind.contains("graphql") || looks_like_json(text) {
        serde_json::from_str(text).ok()
    } else {
        None
    }
}

fn take_msgpack_bytes<'a>(bytes: &'a [u8], pos: &mut usize, n: usize) -> Option<&'a [u8]> {
    if *pos + n > bytes.len() {
        None
    } else {
        let slice = &bytes[*pos..*pos + n];
        *pos += n;
        Some(slice)
    }
}

fn read_msgpack_value(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<serde_json::Value> {
    if depth > 16 || *pos >= bytes.len() {
        return None;
    }
    let marker = bytes[*pos];
    *pos += 1;
    match marker {
        0x00..=0x7f => Some(serde_json::Value::from(marker)),
        0x80..=0x8f => read_msgpack_map(bytes, pos, (marker & 0x0f) as usize, depth + 1),
        0x90..=0x9f => read_msgpack_array(bytes, pos, (marker & 0x0f) as usize, depth + 1),
        0xa0..=0xbf => {
            let s = take_msgpack_bytes(bytes, pos, (marker & 0x1f) as usize)?;
            Some(serde_json::Value::String(
                String::from_utf8_lossy(s).into_owned(),
            ))
        }
        0xc0..=0xdf => read_msgpack_extended(bytes, pos, marker, depth),
        0xe0..=0xff => Some(serde_json::Value::from(marker as i8)),
    }
}

fn read_msgpack_bin_or_str(
    bytes: &[u8],
    pos: &mut usize,
    len_size: usize,
    is_bin: bool,
) -> Option<serde_json::Value> {
    let n = match len_size {
        1 => take_msgpack_bytes(bytes, pos, 1)?[0] as usize,
        2 => u16::from_be_bytes(take_msgpack_bytes(bytes, pos, 2)?.try_into().ok()?) as usize,
        4 => u32::from_be_bytes(take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?) as usize,
        _ => return None,
    };
    let slice = take_msgpack_bytes(bytes, pos, n)?;
    if is_bin {
        Some(serde_json::Value::String(format!(
            "<bin {n} B: {}>",
            hex_preview(slice, 16)
        )))
    } else {
        Some(serde_json::Value::String(
            String::from_utf8_lossy(slice).into_owned(),
        ))
    }
}

fn read_msgpack_extended(
    bytes: &[u8],
    pos: &mut usize,
    marker: u8,
    depth: usize,
) -> Option<serde_json::Value> {
    match marker {
        0xc0 => Some(serde_json::Value::Null),
        0xc2 => Some(serde_json::Value::Bool(false)),
        0xc3 => Some(serde_json::Value::Bool(true)),
        0xc4 => read_msgpack_bin_or_str(bytes, pos, 1, true),
        0xc5 => read_msgpack_bin_or_str(bytes, pos, 2, true),
        0xc6 => read_msgpack_bin_or_str(bytes, pos, 4, true),
        0xca => {
            let f = f32::from_be_bytes(take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?) as f64;
            serde_json::Number::from_f64(f).map(serde_json::Value::Number)
        }
        0xcb => {
            let f = f64::from_be_bytes(take_msgpack_bytes(bytes, pos, 8)?.try_into().ok()?);
            serde_json::Number::from_f64(f).map(serde_json::Value::Number)
        }
        0xcc => Some(serde_json::Value::from(
            take_msgpack_bytes(bytes, pos, 1)?[0],
        )),
        0xcd => Some(serde_json::Value::from(u16::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 2)?.try_into().ok()?,
        ))),
        0xce => Some(serde_json::Value::from(u32::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?,
        ))),
        0xcf => Some(serde_json::Value::from(u64::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 8)?.try_into().ok()?,
        ))),
        0xd0 => Some(serde_json::Value::from(
            take_msgpack_bytes(bytes, pos, 1)?[0] as i8,
        )),
        0xd1 => Some(serde_json::Value::from(i16::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 2)?.try_into().ok()?,
        ))),
        0xd2 => Some(serde_json::Value::from(i32::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?,
        ))),
        0xd3 => Some(serde_json::Value::from(i64::from_be_bytes(
            take_msgpack_bytes(bytes, pos, 8)?.try_into().ok()?,
        ))),
        0xd9 => read_msgpack_bin_or_str(bytes, pos, 1, false),
        0xda => read_msgpack_bin_or_str(bytes, pos, 2, false),
        0xdb => read_msgpack_bin_or_str(bytes, pos, 4, false),
        0xdc => {
            let n =
                u16::from_be_bytes(take_msgpack_bytes(bytes, pos, 2)?.try_into().ok()?) as usize;
            read_msgpack_array(bytes, pos, n, depth + 1)
        }
        0xdd => {
            let n =
                u32::from_be_bytes(take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?) as usize;
            read_msgpack_array(bytes, pos, n, depth + 1)
        }
        0xde => {
            let n =
                u16::from_be_bytes(take_msgpack_bytes(bytes, pos, 2)?.try_into().ok()?) as usize;
            read_msgpack_map(bytes, pos, n, depth + 1)
        }
        0xdf => {
            let n =
                u32::from_be_bytes(take_msgpack_bytes(bytes, pos, 4)?.try_into().ok()?) as usize;
            read_msgpack_map(bytes, pos, n, depth + 1)
        }
        _ => None,
    }
}

fn read_msgpack_array(
    bytes: &[u8],
    pos: &mut usize,
    len: usize,
    depth: usize,
) -> Option<serde_json::Value> {
    if len > 10_000 {
        return None;
    }
    let mut items = Vec::with_capacity(len.min(256));
    for _ in 0..len {
        items.push(read_msgpack_value(bytes, pos, depth)?);
    }
    Some(serde_json::Value::Array(items))
}

fn read_msgpack_map(
    bytes: &[u8],
    pos: &mut usize,
    len: usize,
    depth: usize,
) -> Option<serde_json::Value> {
    if len > 10_000 {
        return None;
    }
    let mut map = serde_json::Map::with_capacity(len.min(256));
    for _ in 0..len {
        let key_val = read_msgpack_value(bytes, pos, depth)?;
        let key = match key_val {
            serde_json::Value::String(s) => s,
            other => other.to_string(),
        };
        let val = read_msgpack_value(bytes, pos, depth)?;
        map.insert(key, val);
    }
    Some(serde_json::Value::Object(map))
}
