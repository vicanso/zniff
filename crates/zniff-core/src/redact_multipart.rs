//! SSE (`text/event-stream`) and `multipart/form-data` redaction helpers.

use super::{
    RedactOptions, STRICT_REDACTED_BODY, percent_decode_key, redact_body_bytes, redact_json_value,
    redact_string_value,
};

fn redact_sse_payload(payload: &str, opts: &RedactOptions) -> (String, usize) {
    let trimmed = payload.trim();
    if !trimmed.is_empty()
        && ((trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && let Ok(mut val) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        let count = redact_json_value(&mut val, opts);
        if count > 0
            && let Ok(serialized) = serde_json::to_string(&val)
        {
            return (serialized, count);
        }
        return (payload.to_string(), 0);
    }
    let mut s = payload.to_string();
    let count = redact_string_value(&mut s, opts, 0);
    (s, count)
}

fn redact_sse_event_block(lines: &[(&str, &str)], opts: &RedactOptions) -> (String, usize) {
    // Check if multiple `data:` lines in one SSE event combine into a single JSON document.
    let mut data_parts: Vec<&str> = Vec::new();
    for &(line, _) in lines {
        if let Some(rest) = line.strip_prefix("data:") {
            data_parts.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data_parts.len() > 1 {
        let joined = data_parts.join("\n");
        let trimmed = joined.trim();
        if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']')))
            && let Ok(mut val) = serde_json::from_str::<serde_json::Value>(trimmed)
        {
            let count = redact_json_value(&mut val, opts);
            if count > 0
                && let Ok(serialized) = serde_json::to_string(&val)
            {
                let mut out = String::new();
                let mut emitted_data = false;
                for &(line, ending) in lines {
                    if line.starts_with("data:") {
                        if !emitted_data {
                            out.push_str("data: ");
                            out.push_str(&serialized);
                            out.push_str(ending);
                            emitted_data = true;
                        }
                    } else {
                        out.push_str(line);
                        out.push_str(ending);
                    }
                }
                return (out, count);
            }
            let mut unchanged = String::new();
            for &(line, ending) in lines {
                unchanged.push_str(line);
                unchanged.push_str(ending);
            }
            return (unchanged, 0);
        }
    }

    let mut out = String::new();
    let mut total = 0;
    for &(line, ending) in lines {
        if let Some(rest) = line.strip_prefix("data:") {
            let (prefix, payload) = match rest.strip_prefix(' ') {
                Some(p) => ("data: ", p),
                None => ("data:", rest),
            };
            let (new_payload, count) = redact_sse_payload(payload, opts);
            if count > 0 {
                out.push_str(prefix);
                out.push_str(&new_payload);
                out.push_str(ending);
                total += count;
            } else {
                out.push_str(line);
                out.push_str(ending);
            }
        } else {
            out.push_str(line);
            out.push_str(ending);
        }
    }
    (out, total)
}

pub(super) fn redact_event_stream(text: &str, opts: &RedactOptions) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut total_count = 0;
    let mut event_lines: Vec<(&str, &str)> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (line, ending, next) = match rest.find('\n') {
            Some(nl) => {
                if nl > 0 && rest.as_bytes()[nl - 1] == b'\r' {
                    (&rest[..nl - 1], "\r\n", &rest[nl + 1..])
                } else {
                    (&rest[..nl], "\n", &rest[nl + 1..])
                }
            }
            None => (rest, "", ""),
        };
        rest = next;
        if line.is_empty() {
            if !event_lines.is_empty() {
                let (block_out, c) = redact_sse_event_block(&event_lines, opts);
                out.push_str(&block_out);
                total_count += c;
                event_lines.clear();
            }
            out.push_str(ending);
        } else {
            event_lines.push((line, ending));
        }
    }
    if !event_lines.is_empty() {
        let (block_out, c) = redact_sse_event_block(&event_lines, opts);
        out.push_str(&block_out);
        total_count += c;
    }
    (out, total_count)
}

pub(super) fn extract_multipart_boundary_param(content_type: &str) -> Option<String> {
    let mut parts = content_type.split(';');
    let mime = parts.next()?.trim();
    if !mime.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    for param in parts {
        let param = param.trim();
        if let Some((k, v)) = param.split_once('=')
            && k.trim().eq_ignore_ascii_case("boundary")
        {
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn extract_disposition_param(disposition: &str, target: &str) -> Option<String> {
    for seg in disposition.split(';').skip(1) {
        let seg = seg.trim();
        let Some((k, v)) = seg.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.eq_ignore_ascii_case(target) {
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        } else if key.eq_ignore_ascii_case(&format!("{target}*")) {
            let raw = v.trim().trim_matches('"');
            let encoded = raw.split_once("''").map(|(_, rest)| rest).unwrap_or(raw);
            let decoded = percent_decode_key(encoded);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    None
}

fn filename_matches_sensitive(filename: &str, opts: &RedactOptions) -> bool {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    opts.is_sensitive_field(base)
        || base
            .rsplit_once('.')
            .is_some_and(|(stem, _)| !stem.is_empty() && opts.is_sensitive_field(stem))
}

fn find_boundary_positions(body: &[u8], delim: &[u8]) -> Vec<usize> {
    if delim.is_empty() || body.len() < delim.len() {
        return Vec::new();
    }
    let mut positions = Vec::new();
    let mut i = 0;
    while i + delim.len() <= body.len() {
        if &body[i..i + delim.len()] == delim && (i == 0 || body[i - 1] == b'\n') {
            positions.push(i);
            i += delim.len();
        } else {
            i += 1;
        }
    }
    positions
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Default)]
struct MultipartStats {
    total_count: usize,
    any_unsanitizable: bool,
    any_strict_masked: bool,
    changed: bool,
}

fn redact_multipart_part_payload(
    disp_name: Option<&str>,
    disp_filename: Option<&str>,
    part_ct: Option<&str>,
    payload: &[u8],
    opts: &RedactOptions,
    stats: &mut MultipartStats,
) -> Vec<u8> {
    let field_sensitive = disp_name.is_some_and(|n| opts.is_sensitive_field(n))
        || disp_filename.is_some_and(|f| filename_matches_sensitive(f, opts));

    if field_sensitive {
        if payload == b"[REDACTED]" || payload == STRICT_REDACTED_BODY {
            return payload.to_vec();
        }
        stats.total_count += 1;
        stats.changed = true;
        return b"[REDACTED]".to_vec();
    }
    if payload.is_empty() || payload == STRICT_REDACTED_BODY {
        return payload.to_vec();
    }

    let ct_str = part_ct.unwrap_or("");
    let ct_lower = ct_str.to_ascii_lowercase();
    let is_plain_form_value =
        disp_filename.is_none() && (ct_lower.is_empty() || ct_lower.starts_with("text/plain"));
    if !is_plain_form_value {
        let (sub_out, sub_cnt, sub_unsan, sub_strict) = redact_body_bytes(payload, ct_str, opts);
        if sub_cnt > 0 || sub_strict {
            stats.changed = true;
        }
        stats.total_count += sub_cnt;
        stats.any_unsanitizable |= sub_unsan;
        stats.any_strict_masked |= sub_strict;
        return sub_out;
    }

    let Ok(text) = std::str::from_utf8(payload) else {
        if opts.strict {
            stats.total_count += 1;
            stats.any_strict_masked = true;
            stats.changed = true;
            return STRICT_REDACTED_BODY.to_vec();
        }
        stats.any_unsanitizable = true;
        return payload.to_vec();
    };
    let trimmed = text.trim();
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
    {
        let (sub_out, sub_cnt, _, _) = redact_body_bytes(payload, "application/json", opts);
        if sub_cnt > 0 {
            stats.total_count += sub_cnt;
            stats.changed = true;
        }
        return sub_out;
    }
    let mut val_str = text.to_string();
    let sub_cnt = redact_string_value(&mut val_str, opts, 0);
    if sub_cnt > 0 {
        stats.total_count += sub_cnt;
        stats.changed = true;
        val_str.into_bytes()
    } else {
        payload.to_vec()
    }
}

fn process_multipart_part<'a>(
    part: &'a [u8],
    opts: &RedactOptions,
    stats: &mut MultipartStats,
) -> Option<(&'a [u8], &'a [u8], Vec<u8>)> {
    let (sep_pos, sep_len) = if let Some(p) = find_bytes(part, b"\r\n\r\n") {
        (p, 4)
    } else {
        let p = find_bytes(part, b"\n\n")?;
        (p, 2)
    };
    let raw_headers = &part[..sep_pos];
    let sep = &part[sep_pos..sep_pos + sep_len];
    let payload = &part[sep_pos + sep_len..];
    let headers_str = std::str::from_utf8(raw_headers).ok()?;

    let mut disp_name: Option<String> = None;
    let mut disp_filename: Option<String> = None;
    let mut part_ct: Option<String> = None;
    for line in headers_str.lines() {
        let line = line.trim_end_matches('\r');
        let Some((h_name, h_val)) = line.split_once(':') else {
            continue;
        };
        let h_name = h_name.trim();
        let h_val = h_val.trim();
        if h_name.eq_ignore_ascii_case("content-disposition") {
            disp_name = extract_disposition_param(h_val, "name");
            disp_filename = extract_disposition_param(h_val, "filename");
        } else if h_name.eq_ignore_ascii_case("content-type") {
            part_ct = Some(h_val.to_string());
        }
    }

    let new_payload = redact_multipart_part_payload(
        disp_name.as_deref(),
        disp_filename.as_deref(),
        part_ct.as_deref(),
        payload,
        opts,
        stats,
    );
    Some((raw_headers, sep, new_payload))
}

pub(super) fn redact_multipart_body(
    body: &[u8],
    boundary: &str,
    opts: &RedactOptions,
) -> Option<(Vec<u8>, usize, bool, bool)> {
    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();
    let positions = find_boundary_positions(body, delim_bytes);
    if positions.len() < 2 {
        return None;
    }

    let mut out = Vec::with_capacity(body.len());
    out.extend_from_slice(&body[..positions[0]]);
    let mut stats = MultipartStats::default();
    let mut saw_closing = false;

    for (idx, &pos) in positions.iter().enumerate() {
        let after_delim = pos + delim_bytes.len();
        if body[after_delim..].starts_with(b"--") {
            out.extend_from_slice(&body[pos..]);
            saw_closing = true;
            break;
        }
        let after_nl_len = if body[after_delim..].starts_with(b"\r\n") {
            2
        } else if body[after_delim..].starts_with(b"\n") {
            1
        } else {
            return None;
        };
        let part_start = after_delim + after_nl_len;
        let &next_pos = positions.get(idx + 1)?;
        let (part_end, pre_next_nl): (usize, &[u8]) =
            if next_pos >= 2 && &body[next_pos - 2..next_pos] == b"\r\n" {
                (next_pos - 2, b"\r\n")
            } else if next_pos >= 1 && body[next_pos - 1] == b'\n' {
                (next_pos - 1, b"\n")
            } else {
                return None;
            };
        if part_end < part_start {
            return None;
        }
        let (raw_headers, sep, new_payload) =
            process_multipart_part(&body[part_start..part_end], opts, &mut stats)?;
        out.extend_from_slice(&body[pos..part_start]);
        out.extend_from_slice(raw_headers);
        out.extend_from_slice(sep);
        out.extend_from_slice(&new_payload);
        out.extend_from_slice(pre_next_nl);
    }

    if !saw_closing {
        return None;
    }
    if !stats.changed {
        return Some((
            body.to_vec(),
            0,
            stats.any_unsanitizable,
            stats.any_strict_masked,
        ));
    }
    Some((
        out,
        stats.total_count,
        stats.any_unsanitizable,
        stats.any_strict_masked,
    ))
}
