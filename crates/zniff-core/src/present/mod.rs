//! Display helpers that do not touch the window: cURL, pretty bodies, query
//! strings, and the remembered listen port.

pub mod body_fmt;
pub mod codegen;
pub mod curl_parse;
pub mod diff_fmt;
pub mod graphql_fmt;
pub mod image;
pub mod sequence;
mod sequence_deps;
pub mod timing;

#[cfg(test)]
mod tests_body_image;
#[cfg(test)]
mod tests_codegen_curl;
#[cfg(test)]
mod tests_sequence_diff;

#[cfg(test)]
use crate::session::{Flow, FlowDraft, Protocol, Session};

pub use body_fmt::{
    decode_msgpack_to_json, decode_protobuf_wire, filter_body_lines, find_bytes_ascii_ignore_case,
    form_pairs, hex_dump_raw, is_form, is_msgpack, is_protobuf, multipart_pairs, parse_json_body,
    pretty_binary_body, pretty_binary_body_with_json, pretty_body, pretty_body_with_json,
    query_pairs,
};
pub use codegen::{
    RuntimeEnvSpec, RuntimeSnippetTarget, curl_command, curl_socks5_command, fetch_snippet,
    go_http, jvm_truststore_display_path, jvm_truststore_java_tool_options, python_requests,
    runtime_ca_env_exports, runtime_ca_env_vars, rust_reqwest, rust_serde_struct, rust_string,
    shell_quote, typescript_interface,
};
pub use curl_parse::{CurlFormPart, CurlFormPartKind, CurlRequest, parse_curl};
#[cfg(test)]
pub use diff_fmt::flow_snapshot;
pub use diff_fmt::{
    DiffKind, DiffLine, annotate_value, cookie_pairs, editor_language, flow_snapshot_scoped,
    line_diff, pretty_cookie_rows, sort_headers_pretty,
};
pub use graphql_fmt::{
    graphql_operation_label, graphql_operation_label_with_json, graphql_operations,
    graphql_operations_with_json, pretty_graphql_json, pretty_graphql_value,
};
pub use image::{
    ImageBody, crc32, ico_to_png, image_body, image_extension, image_pixel_size, png_chunk,
    preview_box, sniff_raster_extension, without_hex_cap_note,
};
#[cfg(test)]
pub use sequence::mermaid_sequence_diagram;
pub use sequence::{
    DepKind, DependencyStage, FlowDependency, SequenceDiagramData, SequenceStep, WaterfallBar,
    build_sequence_diagram_data, build_sequence_mermaid, mermaid_markdown_block, resolve_flow_host,
    resolve_flow_target,
};
pub use timing::{
    TimingBreakdown, bytes, flow_timing_breakdown, format_clock, format_elapsed,
    format_exact_bytes, format_gap, format_thousands, format_timing, is_slow,
};

pub const DEFAULT_PORT: u16 = 8877;

pub fn parse_port(text: &str) -> Option<u16> {
    let port: u16 = text.trim().parse().ok()?;
    if port == 0 { None } else { Some(port) }
}

pub fn is_valid_port_input(text: &str) -> bool {
    parse_port(text).is_some()
}

pub fn is_valid_upstream_proxy(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    if text.chars().any(char::is_whitespace) {
        return false;
    }
    let (rest, default_port) = if let Some((scheme, after)) = text.split_once("://") {
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "ntlm" => (after, 8080_u16),
            "https" => (after, 443_u16),
            "socks5" | "socks5h" => (after, 1080_u16),
            _ => return false,
        }
    } else {
        (text, 80_u16)
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() || authority.contains('?') || authority.contains('#') {
        return false;
    }
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    if !host_port.starts_with('[') && host_port.matches(':').count() > 1 {
        return false;
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let Some((host, tail)) = after_open.split_once(']') else {
            return false;
        };
        if host.is_empty() {
            return false;
        }
        if let Some(port_text) = tail.strip_prefix(':') {
            return parse_port(port_text).is_some();
        }
        return tail.is_empty() && default_port > 0;
    }
    match host_port.rsplit_once(':') {
        Some((host, port_text)) => !host.is_empty() && parse_port(port_text).is_some(),
        None => !host_port.is_empty() && default_port > 0,
    }
}

pub fn content_type(headers: &[(String, String)]) -> Option<&str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Splits a `text/event-stream` body into events. A blank line ends one.
pub fn sse_events(body: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut event = "message".to_string();
    let mut data: Vec<String> = Vec::new();
    for line in body.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            if !data.is_empty() {
                events.push(SseEvent {
                    event: event.clone(),
                    data: data.join("\n"),
                });
                data.clear();
                event = "message".to_string();
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => event = value.to_string(),
            "data" => data.push(value.to_string()),
            _ => {}
        }
    }
    if !data.is_empty() {
        events.push(SseEvent {
            event,
            data: data.join("\n"),
        });
    }
    events
}

pub const REPEAT_COUNT_MIN: u32 = 1;
pub const REPEAT_COUNT_MAX: u32 = 100;
pub const REPEAT_COUNT_DEFAULT: u32 = 5;
pub const REPEAT_CONCURRENCY_MIN: u32 = 1;
pub const REPEAT_CONCURRENCY_MAX: u32 = 20;
pub const REPEAT_CONCURRENCY_DEFAULT: u32 = 1;
pub const REPEAT_INTERVAL_MAX_MS: u64 = 60_000;
pub const REPEAT_INTERVAL_DEFAULT_MS: u64 = 200;

pub fn parse_repeat_count(text: &str) -> u32 {
    text.trim()
        .parse::<u32>()
        .unwrap_or(REPEAT_COUNT_DEFAULT)
        .clamp(REPEAT_COUNT_MIN, REPEAT_COUNT_MAX)
}

pub fn parse_repeat_concurrency(text: &str) -> u32 {
    text.trim()
        .parse::<u32>()
        .unwrap_or(REPEAT_CONCURRENCY_DEFAULT)
        .clamp(REPEAT_CONCURRENCY_MIN, REPEAT_CONCURRENCY_MAX)
}

pub fn parse_repeat_interval_ms(text: &str) -> u64 {
    text.trim()
        .parse::<u64>()
        .unwrap_or(REPEAT_INTERVAL_DEFAULT_MS)
        .min(REPEAT_INTERVAL_MAX_MS)
}

/// Returns true if the message line label represents a WebSocket message.
pub fn is_ws_message(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("客户端 ")
        || lower.starts_with("client ")
        || lower.starts_with("源站 ")
        || lower.starts_with("origin ")
        || lower.starts_with('↑')
        || lower.starts_with('↓')
}

pub fn is_ws_client_message(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("客户端 ") || lower.starts_with("client ") || lower.starts_with('↑')
}

pub fn is_ws_origin_message(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("源站 ") || lower.starts_with("origin ") || lower.starts_with('↓')
}

/// Checks whether a WebSocket or SSE message row (`(name, value)`) matches the
/// details message filter (`query`, `dir`: `0 = All`, `1 = Client ↑`, `2 = Origin ↓`,
/// `kind`: `0 = All`, `1 = Text`, `2 = Binary`, `3 = Control (ping/pong/close)`).
pub fn message_matches_filter(name: &str, value: &str, query: &str, dir: u8, kind: u8) -> bool {
    if name == "…" {
        return true;
    }
    let is_client = is_ws_client_message(name);
    let is_origin = is_ws_origin_message(name);
    let is_ws = is_client || is_origin;
    let is_grpc_req = name.starts_with('→');
    let is_grpc_res = name.starts_with('←');
    match dir {
        1 if (is_ws && !is_client) || is_grpc_res => return false,
        2 if (is_ws && !is_origin) || is_grpc_req => return false,
        _ => {}
    }
    if is_ws && kind != 0 {
        let name_lower = name.to_lowercase();
        let is_text = name_lower.ends_with(" 文本") || name_lower.ends_with(" text");
        let is_binary = name_lower.ends_with(" 二进制") || name_lower.ends_with(" binary");
        let is_ctrl = name_lower.ends_with(" ping")
            || name_lower.ends_with(" pong")
            || name_lower.ends_with(" 关闭")
            || name_lower.ends_with(" close");
        match kind {
            1 if !is_text => return false,
            2 if !is_binary => return false,
            3 if !is_ctrl => return false,
            _ => {}
        }
    }
    let needle = query.trim().to_lowercase();
    if !needle.is_empty() {
        let name_lower = name.to_lowercase();
        let value_lower = value.to_lowercase();
        if !name_lower.contains(&needle) && !value_lower.contains(&needle) {
            return false;
        }
    }
    true
}

fn encode_userinfo_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Formats a proxy URL (`http` or `socks5h`) targeting `host:port` with optional URL-encoded `user:pass` auth.
pub fn proxy_url_for_host(scheme: &str, host: &str, port: u16, proxy_auth: &str) -> String {
    let trimmed_auth = proxy_auth.trim();
    if trimmed_auth.is_empty() {
        format!("{scheme}://{host}:{port}")
    } else {
        let (user, pass) = trimmed_auth.split_once(':').unwrap_or((trimmed_auth, ""));
        format!(
            "{scheme}://{}:{}@{host}:{port}",
            encode_userinfo_component(user),
            encode_userinfo_component(pass)
        )
    }
}

/// Formats a local proxy URL (`http` or `socks5h`) with optional URL-encoded `user:pass` auth.
pub fn local_proxy_url(scheme: &str, port: u16, proxy_auth: &str) -> String {
    proxy_url_for_host(scheme, "127.0.0.1", port, proxy_auth)
}

/// Formats zniff's inbound `socks5h://` listener URL with optional auth.
pub fn socks5_proxy_url(port: u16, proxy_auth: &str) -> String {
    local_proxy_url("socks5h", port, proxy_auth)
}

/// Shell exports so curl, Node, Python, Git, Cargo, Deno, and JVM tools trust this proxy.
#[cfg(test)]
pub fn proxy_env(port: u16, cert_path: &str) -> String {
    proxy_env_with_auth(port, cert_path, "")
}

/// Returns raw environment `(NAME, VALUE)` pairs for proxying CLI tools, Node,
/// Python, Git, Cargo, Deno, and JVM processes through zniff.
pub fn proxy_env_vars(port: u16, cert_path: &str, proxy_auth: &str) -> Vec<(&'static str, String)> {
    let http_proxy = local_proxy_url("http", port, proxy_auth);
    proxy_env_vars_with_all(port, cert_path, &http_proxy, &http_proxy)
}

/// Returns environment `(NAME, VALUE)` pairs routing HTTP(S) through `http://` and
/// `all_proxy` / `ALL_PROXY` through zniff's inbound `socks5h://` listener.
pub fn proxy_env_vars_socks5(
    port: u16,
    cert_path: &str,
    proxy_auth: &str,
) -> Vec<(&'static str, String)> {
    let http_proxy = local_proxy_url("http", port, proxy_auth);
    let socks_proxy = socks5_proxy_url(port, proxy_auth);
    proxy_env_vars_with_all(port, cert_path, &http_proxy, &socks_proxy)
}

fn proxy_env_vars_with_all(
    port: u16,
    cert_path: &str,
    http_proxy: &str,
    all_proxy: &str,
) -> Vec<(&'static str, String)> {
    let java_opts = format!(
        "-Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort={port} -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort={port}"
    );
    vec![
        ("http_proxy", http_proxy.to_string()),
        ("https_proxy", http_proxy.to_string()),
        ("all_proxy", all_proxy.to_string()),
        ("HTTP_PROXY", http_proxy.to_string()),
        ("HTTPS_PROXY", http_proxy.to_string()),
        ("ALL_PROXY", all_proxy.to_string()),
        ("SSL_CERT_FILE", cert_path.to_string()),
        ("NODE_EXTRA_CA_CERTS", cert_path.to_string()),
        ("REQUESTS_CA_BUNDLE", cert_path.to_string()),
        ("CURL_CA_BUNDLE", cert_path.to_string()),
        ("GIT_SSL_CAINFO", cert_path.to_string()),
        ("CARGO_HTTP_CAINFO", cert_path.to_string()),
        ("DENO_CERT", cert_path.to_string()),
        ("JAVA_TOOL_OPTIONS", java_opts),
    ]
}

fn format_proxy_env_exports(vars: Vec<(&'static str, String)>) -> String {
    vars.into_iter()
        .map(|(name, value)| {
            let formatted = if matches!(
                name,
                "SSL_CERT_FILE"
                    | "NODE_EXTRA_CA_CERTS"
                    | "REQUESTS_CA_BUNDLE"
                    | "PIP_CERT"
                    | "CURL_CA_BUNDLE"
                    | "GIT_SSL_CAINFO"
                    | "CARGO_HTTP_CAINFO"
                    | "DENO_CERT"
                    | "JAVA_TOOL_OPTIONS"
                    | "GRADLE_OPTS"
                    | "MAVEN_OPTS"
            ) {
                shell_quote(&value)
            } else {
                value
            };
            format!("export {name}={formatted}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Returns shell environment `(NAME, VALUE)` pairs for zniff's proxied terminal,
/// enriching [`proxy_env_vars`] with `PIP_CERT`, `NODE_USE_ENV_PROXY=1`, and
/// JVM PKCS#12 truststore options (`JAVA_TOOL_OPTIONS`, `GRADLE_OPTS`, `MAVEN_OPTS`)
/// when `truststore_path` is provided.
pub fn proxied_terminal_env_vars(
    port: u16,
    cert_path: &str,
    truststore_path: Option<&str>,
    proxy_auth: &str,
) -> Vec<(&'static str, String)> {
    let mut vars = proxy_env_vars(port, cert_path, proxy_auth);
    vars.push(("PIP_CERT", cert_path.to_string()));
    vars.push(("NODE_USE_ENV_PROXY", "1".to_string()));
    if let Some(ts) = truststore_path.map(str::trim).filter(|s| !s.is_empty()) {
        let jvm_opts = jvm_truststore_java_tool_options(port, ts);
        if let Some((_, val)) = vars.iter_mut().find(|(k, _)| *k == "JAVA_TOOL_OPTIONS") {
            *val = jvm_opts.clone();
        } else {
            vars.push(("JAVA_TOOL_OPTIONS", jvm_opts.clone()));
        }
        vars.push(("GRADLE_OPTS", jvm_opts.clone()));
        vars.push(("MAVEN_OPTS", jvm_opts));
    }
    vars
}

/// Formats [`proxied_terminal_env_vars`] as `export NAME=VALUE` shell lines.
pub fn proxied_terminal_exports(
    port: u16,
    cert_path: &str,
    truststore_path: Option<&str>,
    proxy_auth: &str,
) -> String {
    format_proxy_env_exports(proxied_terminal_env_vars(
        port,
        cert_path,
        truststore_path,
        proxy_auth,
    ))
}

pub fn proxy_env_with_auth(port: u16, cert_path: &str, proxy_auth: &str) -> String {
    format_proxy_env_exports(proxy_env_vars(port, cert_path, proxy_auth))
}

/// Shell exports configuring `ALL_PROXY=socks5h://...` alongside HTTP proxy & CA vars.
pub fn proxy_env_socks5_export_with_auth(port: u16, cert_path: &str, proxy_auth: &str) -> String {
    format_proxy_env_exports(proxy_env_vars_socks5(port, cert_path, proxy_auth))
}

#[cfg(test)]
pub fn proxy_env_export(port: u16, cert_path: &str) -> String {
    proxy_env(port, cert_path)
}

pub fn proxy_env_export_with_auth(port: u16, cert_path: &str, proxy_auth: &str) -> String {
    proxy_env_with_auth(port, cert_path, proxy_auth)
}

pub(super) fn push_section(out: &mut String, title: &str, body: &str) {
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(title);
    out.push('\n');
    out.push_str(body);
}

#[cfg(test)]
pub(super) fn sample_flow() -> Flow {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "example.com".into(),
        path: "/v1?q=a%20b&n=1".into(),
        url: "https://example.com/v1?q=a%20b&n=1".into(),
        request_headers: vec![
            ("Host".into(), "example.com".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
    });
    session.append_body(id, crate::session::Direction::Request, br#"{"a":1}"#);
    session.get(id).unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::is_valid_upstream_proxy;

    #[test]
    fn is_valid_upstream_proxy_accepts_ntlm_and_https_schemes() {
        assert!(is_valid_upstream_proxy(
            r"ntlm://CORP\alice:pass@proxy.vicanso.dev:8080"
        ));
        assert!(is_valid_upstream_proxy(
            "ntlm://alice@corp.vicanso.dev:pass@proxy.vicanso.dev"
        ));
        assert!(is_valid_upstream_proxy("https://proxy.vicanso.dev:8443"));
        assert!(!is_valid_upstream_proxy("ntlm://"));
        assert!(!is_valid_upstream_proxy("ntlm://bad host:8080"));
    }
}
