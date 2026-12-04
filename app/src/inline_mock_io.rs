//! Shared inline-mock persistence and rule-generation helpers used by both the
//! desktop/web UI and headless web API server.

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// Headers managed automatically by the proxy transport that should not be
/// emitted as manual `header res set` overrides.
#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
pub(crate) fn is_hop_by_hop_mock_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "content-length"
            | "transfer-encoding"
            | "content-encoding"
            | "connection"
            | "keep-alive"
            | "date"
    )
}

/// Formats editable response headers, excluding transport-managed hop-by-hop headers.
#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
pub(crate) fn format_mock_headers(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .filter(|(k, _)| !is_hop_by_hop_mock_header(k))
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Formats a response body for inline editing, pretty-printing valid JSON when possible.
#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
pub(crate) fn format_mock_body(headers: &[(String, String)], body: &[u8]) -> String {
    if body.is_empty() {
        return String::new();
    }
    let text = String::from_utf8_lossy(body);
    let looks_json = crate::present::content_type(headers)
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("json"))
        || text.trim_start().starts_with(['{', '[']);
    if looks_json
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Ok(pretty) = serde_json::to_string_pretty(&val)
    {
        return pretty;
    }
    text.into_owned()
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
fn sanitize_path_segment(raw: &str, fallback: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            prev_underscore = false;
            ch.to_ascii_lowercase()
        } else if prev_underscore {
            continue;
        } else {
            prev_underscore = true;
            '_'
        };
        out.push(mapped);
        if out.len() >= max_len {
            break;
        }
    }
    let trimmed = out.trim_matches(['_', '.']);
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
    .to_string()
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn mock_body_ext(headers: &[(String, String)], body: &[u8]) -> &'static str {
    const CT_EXTS: &[(&str, &str)] = &[
        ("json", "json"),
        ("html", "html"),
        ("xml", "xml"),
        ("javascript", "js"),
        ("ecmascript", "js"),
        ("css", "css"),
    ];
    if let Some(ct) = crate::present::content_type(headers) {
        let lower = ct.to_ascii_lowercase();
        if let Some((_, ext)) = CT_EXTS.iter().find(|(pat, _)| lower.contains(pat)) {
            return ext;
        }
    }
    let trimmed = body.trim_ascii_start();
    if trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
        "json"
    } else {
        "txt"
    }
}

/// Computes the deterministic mock body file path under `<base_dir>/mocks/<host>/...`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mock_file_path(
    base_dir: &Path,
    host: &str,
    path: &str,
    flow_id: u64,
    headers: &[(String, String)],
    body: &[u8],
) -> PathBuf {
    let safe_host = sanitize_path_segment(host, "host", 64);
    let clean_path = path.split('?').next().unwrap_or(path).trim_matches('/');
    let safe_path = sanitize_path_segment(clean_path, "root", 48);
    let ext = mock_body_ext(headers, body);
    base_dir
        .join("mocks")
        .join(safe_host)
        .join(format!("{safe_path}_{flow_id}.{ext}"))
}

#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
pub(crate) fn mock_rule_pattern(host: &str, path: &str) -> String {
    let clean_path = path.split('?').next().unwrap_or(path).trim();
    let host = host.trim();
    if clean_path.is_empty() || clean_path == "/" {
        host.to_string()
    } else if clean_path.starts_with('/') {
        format!("{host}{clean_path}")
    } else {
        format!("{host}/{clean_path}")
    }
}

/// Appends a `map-local` rule plus any added/modified/removed response header rules.
#[cfg_attr(
    all(not(feature = "desktop"), not(target_arch = "wasm32")),
    allow(dead_code)
)]
pub(crate) fn build_inline_mock_rules(
    existing_rules: &str,
    host: &str,
    path: &str,
    saved_file: Option<&str>,
    status: u16,
    edited_headers: &[(String, String)],
    original_headers: &[(String, String)],
) -> Option<String> {
    let mut next =
        crate::rules::append_map_local_line(existing_rules, host, path, saved_file, Some(status))?;
    let pattern = crate::rules::quote_rule_token(&mock_rule_pattern(host, path));

    for (name, value) in edited_headers {
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty()
            || value.is_empty()
            || is_hop_by_hop_mock_header(name)
            || original_headers
                .iter()
                .any(|(ok, ov)| ok.eq_ignore_ascii_case(name) && ov.trim() == value)
        {
            continue;
        }
        let safe_name = crate::rules::quote_rule_token(name);
        let safe_val = crate::rules::quote_rule_token(value);
        next.push_str(&format!(
            "\nheader {pattern} res set {safe_name} {safe_val}"
        ));
    }

    for (orig_k, _) in original_headers {
        let orig_k = orig_k.trim();
        if orig_k.is_empty()
            || is_hop_by_hop_mock_header(orig_k)
            || edited_headers
                .iter()
                .any(|(k, _)| k.trim().eq_ignore_ascii_case(orig_k))
        {
            continue;
        }
        next.push_str(&format!(
            "\nheader {pattern} res del {}",
            crate::rules::quote_rule_token(orig_k)
        ));
    }

    Some(next)
}

/// Payload used to persist an edited mock response body and generate rules.
pub(crate) struct InlineMockSaveInput<'a> {
    pub(crate) host: &'a str,
    pub(crate) path: &'a str,
    pub(crate) flow_id: u64,
    pub(crate) status: u16,
    pub(crate) edited_headers: &'a [(String, String)],
    pub(crate) original_headers: &'a [(String, String)],
    pub(crate) body_bytes: &'a [u8],
}

/// Writes the edited mock body under `<base_dir>/mocks/` and computes updated rules.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn persist_inline_mock_files(
    base_dir: &Path,
    existing_rules: &str,
    input: &InlineMockSaveInput<'_>,
) -> std::io::Result<(PathBuf, String)> {
    let target = mock_file_path(
        base_dir,
        input.host,
        input.path,
        input.flow_id,
        input.edited_headers,
        input.body_bytes,
    );
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, input.body_bytes)?;
    let saved_str = target.display().to_string();
    let next_rules = build_inline_mock_rules(
        existing_rules,
        input.host,
        input.path,
        Some(saved_str.as_str()),
        input.status,
        input.edited_headers,
        input.original_headers,
    )
    .ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid host or path for inline mock",
        )
    })?;
    Ok((target, next_rules))
}
