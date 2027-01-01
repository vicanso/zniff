//! Header annotations (JWT/Unix timestamp/base64), line diff, editor language,
//! cookie splitting, and flow snapshot formatting helpers.

use crate::i18n::{Lang, t};
use crate::session::Flow;

use super::body_fmt::{is_msgpack, is_protobuf, looks_like_json};
use super::push_section;

/// Extra readable text for a header value: JWT payload, a unix time, or
/// printable base64. The original value stays intact.
/// Splits a `Cookie` or `Set-Cookie` value on `;`. A piece without `=` is a flag.
pub fn cookie_pairs(value: &str) -> Vec<(String, String)> {
    value
        .split(';')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            let (key, val) = part.split_once('=').unwrap_or((part, ""));
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_string(), val.trim().to_string()))
        })
        .collect()
}

/// Case-insensitive `a–z`. Equal names keep their original order and case.
pub fn sort_headers_pretty(headers: &mut [(String, String)]) {
    headers.sort_by(|left, right| {
        left.0
            .to_ascii_lowercase()
            .cmp(&right.0.to_ascii_lowercase())
    });
}

/// Pretty rows for one `Cookie` header. Other headers (including `Set-Cookie`) return `None`.
pub fn pretty_cookie_rows(header: &str, value: &str) -> Option<Vec<(String, String)>> {
    if !header.eq_ignore_ascii_case("cookie") {
        return None;
    }
    let pairs = cookie_pairs(value);
    if pairs.is_empty() {
        return None;
    }
    Some(
        pairs
            .into_iter()
            .map(|(key, val)| {
                let shown = if val.is_empty() {
                    String::new()
                } else if let Some(hint) = annotate_value(&key, &val) {
                    format!("{val}\n{hint}")
                } else {
                    val
                };
                (format!("{header} · {key}"), shown)
            })
            .collect(),
    )
}

pub fn annotate_value(name: &str, value: &str) -> Option<String> {
    if let Some(text) = jwt_hint(name, value) {
        return Some(text);
    }
    if let Some(text) = timestamp_hint(value.trim()) {
        return Some(text);
    }
    base64_hint(value.trim())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Same,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

/// Line diff capped at 200 lines on each side.
pub fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let left: Vec<&str> = before.lines().take(200).collect();
    let right: Vec<&str> = after.lines().take(200).collect();
    let rows = left.len();
    let cols = right.len();
    let mut score = vec![vec![0u16; cols + 1]; rows + 1];
    for i in (0..rows).rev() {
        for j in (0..cols).rev() {
            score[i][j] = if left[i] == right[j] {
                score[i + 1][j + 1].saturating_add(1)
            } else {
                score[i + 1][j].max(score[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < rows && j < cols {
        if left[i] == right[j] {
            out.push(DiffLine {
                kind: DiffKind::Same,
                text: left[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if score[i + 1][j] >= score[i][j + 1] {
            out.push(DiffLine {
                kind: DiffKind::Remove,
                text: left[i].to_string(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: DiffKind::Add,
                text: right[j].to_string(),
            });
            j += 1;
        }
    }
    while i < rows {
        out.push(DiffLine {
            kind: DiffKind::Remove,
            text: left[i].to_string(),
        });
        i += 1;
    }
    while j < cols {
        out.push(DiffLine {
            kind: DiffKind::Add,
            text: right[j].to_string(),
        });
        j += 1;
    }
    out
}

/// Language for the read-only body editor. Short or binary text stays a
/// plain block. JSON, HTML, and XML use their highlighter; other long
/// multiline text uses plain text with line numbers.
pub fn editor_language(content_type: Option<&str>, text: &str) -> Option<&'static str> {
    if text.is_empty() {
        return None;
    }
    let kind = content_type.unwrap_or("").to_ascii_lowercase();
    if is_msgpack(content_type) && looks_like_json(text) {
        return Some("json");
    }
    if is_protobuf(content_type) && text.contains('\n') {
        return Some("plaintext");
    }
    if kind.contains("json") && !looks_like_json(text) && text.contains('\n') {
        return Some("plaintext");
    }
    if kind.contains("json")
        || ((kind.is_empty() || kind.contains("text/plain")) && looks_like_json(text))
    {
        return Some("json");
    }
    if kind.contains("html") {
        return Some("html");
    }
    if kind.contains("markdown") {
        return Some("markdown");
    }
    if kind.contains("xml") {
        return Some("xml");
    }
    if kind.contains("javascript") {
        return Some("javascript");
    }
    let textual = kind.is_empty()
        || kind.contains("text/")
        || kind.contains("yaml")
        || kind.contains("csv")
        || kind.contains("graphql");
    if textual && text.contains('\n') && text.len() >= 80 {
        return Some(if kind.contains("yaml") {
            "yaml"
        } else {
            "plaintext"
        });
    }
    None
}

/// One block the diff view can compare: URL, both header lists, both bodies.
#[cfg(test)]
pub fn flow_snapshot(flow: &Flow, lang: Lang) -> String {
    flow_snapshot_scoped(flow, lang, 0)
}

/// Scoped snapshot for the diff view (`0`: All, `1`: Bodies only, `2`: Headers & URL, `3`: JSON Paths).
pub fn flow_snapshot_scoped(flow: &Flow, lang: Lang, scope: u8) -> String {
    if scope == 3 {
        return crate::json_diff::flow_json_paths_snapshot(flow, lang);
    }
    let mut out = String::new();
    let include_headers = scope != 1;
    let include_bodies = scope != 2;
    if include_headers {
        push_section(&mut out, t(lang, "URL", "URL"), &flow.url);
        push_section(
            &mut out,
            t(lang, "请求头", "Request headers"),
            &header_block(&flow.request_headers),
        );
    }
    if include_bodies {
        push_section(
            &mut out,
            t(lang, "请求正文", "Request body"),
            &body_text(&flow.request_body),
        );
    }
    if include_headers {
        push_section(
            &mut out,
            t(lang, "响应头", "Response headers"),
            &header_block(&flow.response_headers),
        );
        if !flow.response_trailers().is_empty() {
            push_section(
                &mut out,
                t(lang, "响应 Trailers", "Response Trailers"),
                &header_block(flow.response_trailers()),
            );
        }
    }
    if include_bodies {
        push_section(
            &mut out,
            t(lang, "响应正文", "Response body"),
            &body_text(&flow.response_body),
        );
    }
    out
}

fn header_block(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn body_text(body: &[u8]) -> String {
    match std::str::from_utf8(body) {
        Ok(text) => text.to_string(),
        Err(_) => format!("<{len} binary bytes>", len = body.len()),
    }
}

fn jwt_hint(name: &str, value: &str) -> Option<String> {
    let token = value.trim();
    let token = if name.eq_ignore_ascii_case("authorization") {
        token
            .strip_prefix("Bearer ")
            .or_else(|| token.strip_prefix("bearer "))?
    } else {
        token
    };
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some() || payload.is_empty() {
        return None;
    }
    let bytes = crate::session::base64_decode(payload)?;
    let text = String::from_utf8(bytes).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pretty = serde_json::to_string_pretty(&value).ok()?;
    let mut out = format!("JWT\n{pretty}");
    if let Some(exp) = value.get("exp").and_then(|item| item.as_i64()) {
        out.push_str(&format!("\nexp {}", format_unix_utc(exp)));
    }
    Some(out)
}

fn timestamp_hint(value: &str) -> Option<String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (secs, label) = if value.len() == 13 {
        (value.parse::<i64>().ok()? / 1000, "unix ms")
    } else if value.len() == 10 {
        (value.parse::<i64>().ok()?, "unix")
    } else {
        return None;
    };
    let year = format_unix_utc(secs);
    if !year.starts_with("20") {
        return None;
    }
    Some(format!("{label} {year}"))
}

fn base64_hint(value: &str) -> Option<String> {
    if value.len() < 16 || !value.len().is_multiple_of(4) || value.contains('.') {
        return None;
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/' || byte == b'=')
    {
        return None;
    }
    let bytes = crate::session::base64_decode(value)?;
    let text = String::from_utf8(bytes).ok()?;
    if text.len() < 8
        || text
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    {
        return None;
    }
    Some(format!("base64 {text}"))
}

fn format_unix_utc(secs: i64) -> String {
    let tod = secs.rem_euclid(86_400);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02} UTC")
}
