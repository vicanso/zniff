//! Loopback HTTP webhook execution for custom request/response mutation.
//!
//! Invokes only local HTTP endpoints (`127.0.0.1`, `localhost`, `[::1]`) on a
//! direct TCP + HTTP/1.1 connection (bypassing the zniff proxy) with bounded
//! payloads (`<= BODY_CAP`) and per-hook timeouts, failing open on errors.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use rustls::RootCertStore;
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::proxy::{Hub, HubDesktopExt};
pub use crate::proxy::{
    RequestHookMutation, RequestHookOutcome, ResponseHookMutation, SyntheticHookResponse,
    split_url_host_path,
};
use crate::rules::{
    HookSpec, HookTarget, parse_loopback_hook_url, parse_loopback_watch_webhook_url,
};
use crate::script_runtime::{
    RequestInterceptorState, RequestLocation, ResponseInterceptorState, ResponseLocation,
    run_request_interceptors, run_response_interceptors,
};
use crate::session::{base64_decode, base64_encode, body_cap_mb};

/// Direct-connect timeout for background Watch Alert webhook notifications.
pub const WATCH_WEBHOOK_TIMEOUT: Duration = Duration::from_secs(2);

struct LoopbackEndpoint {
    connect_host: String,
    sni_host: String,
    port: u16,
    host_header: String,
    path_and_query: String,
    use_tls: bool,
}

fn watch_webhook_tls_connector() -> TlsConnector {
    static CONNECTOR: OnceLock<TlsConnector> = OnceLock::new();
    CONNECTOR
        .get_or_init(|| {
            zniff_core::tls_provider::install_default_crypto_provider();
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let mut config = zniff_core::tls_provider::tls_client_config_builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            TlsConnector::from(std::sync::Arc::new(config))
        })
        .clone()
}

fn parse_endpoint_with_schemes(raw_url: &str, allow_https: bool) -> Result<LoopbackEndpoint> {
    let normalized = if allow_https {
        parse_loopback_watch_webhook_url(raw_url)
            .context("webhook URL must target loopback http(s):// host")?
    } else {
        parse_loopback_hook_url(raw_url).context("hook URL must target loopback http:// host")?
    };
    let (use_tls, rest) = if let Some(rest) = normalized.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = normalized.strip_prefix("http://") {
        (false, rest)
    } else {
        anyhow::bail!("unsupported webhook scheme");
    };
    let default_port = if use_tls { 443 } else { 80 };
    let (authority, path_and_query) = match rest.find(['/', '?', '#']) {
        Some(idx) => {
            let p = &rest[idx..];
            let clean = p.split('#').next().unwrap_or(p);
            (
                &rest[..idx],
                if clean.is_empty() {
                    "/".to_string()
                } else {
                    clean.to_string()
                },
            )
        }
        None => (rest, "/".to_string()),
    };
    let (connect_host, sni_host, port) = if let Some(after) = authority.strip_prefix("[::1]") {
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().context("invalid hook port")?,
            None => default_port,
        };
        ("::1".to_string(), "::1".to_string(), port)
    } else if let Some((host, port_str)) = authority.split_once(':') {
        let port = port_str.parse::<u16>().context("invalid hook port")?;
        let connect_host = if host.eq_ignore_ascii_case("localhost") {
            "127.0.0.1"
        } else {
            host
        };
        (connect_host.to_string(), host.to_string(), port)
    } else {
        let connect_host = if authority.eq_ignore_ascii_case("localhost") {
            "127.0.0.1"
        } else {
            authority
        };
        (
            connect_host.to_string(),
            authority.to_string(),
            default_port,
        )
    };
    Ok(LoopbackEndpoint {
        connect_host,
        sni_host,
        port,
        host_header: authority.to_string(),
        path_and_query,
        use_tls,
    })
}

fn parse_endpoint(raw_url: &str) -> Result<LoopbackEndpoint> {
    parse_endpoint_with_schemes(raw_url, false)
}

async fn send_http1_json_post<S>(
    stream: S,
    endpoint: &LoopbackEndpoint,
    body: Vec<u8>,
    max_resp_bytes: usize,
) -> Result<Vec<u8>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .context("HTTP/1.1 handshake")?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(&endpoint.path_and_query)
        .header("Host", &endpoint.host_header)
        .header("Content-Type", "application/json")
        .header("Content-Length", body.len().to_string())
        .header("Connection", "close")
        .body(Full::new(Bytes::from(body)))
        .context("build hook request")?;
    let resp = sender
        .send_request(req)
        .await
        .context("send hook request")?;
    let status = resp.status();
    let collected = resp
        .into_body()
        .collect()
        .await
        .context("read hook response body")?
        .to_bytes();
    if !status.is_success() {
        anyhow::bail!("HTTP {}", status.as_u16());
    }
    if collected.len() > max_resp_bytes {
        anyhow::bail!("hook response exceeds size cap");
    }
    Ok(collected.to_vec())
}

async fn post_loopback_json_raw(
    endpoint: &LoopbackEndpoint,
    body: Vec<u8>,
    limit: Duration,
    max_resp_bytes: usize,
) -> Result<Vec<u8>> {
    timeout(limit, async {
        let stream = TcpStream::connect((endpoint.connect_host.as_str(), endpoint.port))
            .await
            .with_context(|| format!("connect {}:{}", endpoint.connect_host, endpoint.port))?;
        if endpoint.use_tls {
            let server_name = ServerName::try_from(endpoint.sni_host.clone())
                .map_err(|_| anyhow::anyhow!("invalid loopback TLS host: {}", endpoint.sni_host))?;
            let tls = watch_webhook_tls_connector()
                .connect(server_name, stream)
                .await
                .with_context(|| {
                    format!("TLS handshake {}:{}", endpoint.sni_host, endpoint.port)
                })?;
            send_http1_json_post(tls, endpoint, body, max_resp_bytes).await
        } else {
            send_http1_json_post(stream, endpoint, body, max_resp_bytes).await
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("hook timed out after {} ms", limit.as_millis()))?
}

/// Dispatches a Watch Alert JSON notification directly to a loopback HTTP(S) webhook
/// (bypassing any configured system or capture proxy) with a 2-second timeout.
pub async fn post_watch_webhook_json(url: &str, payload: &Value) -> Result<()> {
    let endpoint = parse_endpoint_with_schemes(url, true)?;
    let bytes = serde_json::to_vec(payload).context("serialize watch webhook JSON")?;
    let _ = post_loopback_json_raw(&endpoint, bytes, WATCH_WEBHOOK_TIMEOUT, 64 * 1024).await?;
    Ok(())
}

/// Spawns a non-blocking Watch Alert webhook POST on the active Tokio runtime or a fresh
/// background worker thread. Invalid or non-loopback URLs are rejected immediately.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn spawn_watch_webhook(url: String, payload: Value) {
    if parse_loopback_watch_webhook_url(&url).is_none() {
        return;
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            if let Err(err) = post_watch_webhook_json(&url, &payload).await {
                log::debug!("watch webhook {url}: {err:#}");
            }
        });
        return;
    }
    let _ = std::thread::Builder::new()
        .name("zniff-watch-hook".into())
        .spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async move {
                    if let Err(err) = post_watch_webhook_json(&url, &payload).await {
                        log::debug!("watch webhook {url}: {err:#}");
                    }
                });
            }
        });
}

async fn post_hook_json(
    url: &str,
    body: Vec<u8>,
    limit: Duration,
    body_cap: usize,
) -> Result<Option<Value>> {
    let endpoint = parse_endpoint(url)?;
    let raw_resp = post_loopback_json_raw(&endpoint, body, limit, body_cap + 512 * 1024).await?;

    let text = String::from_utf8(raw_resp).context("hook response is not UTF-8 JSON")?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    let val: Value = serde_json::from_str(&text).context("parse hook response JSON")?;
    match val {
        Value::Null => Ok(None),
        Value::Object(map) if map.is_empty() => Ok(None),
        Value::Object(_) => Ok(Some(val)),
        _ => anyhow::bail!("hook response JSON must be an object or null"),
    }
}

fn parse_headers_override(val: &Value) -> Result<Vec<(String, String)>> {
    match val {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let pair = item
                    .as_array()
                    .filter(|p| p.len() == 2)
                    .context("headers array items must be [name, value]")?;
                let name = pair[0].as_str().context("header name must be string")?;
                let value = pair[1].as_str().context("header value must be string")?;
                if !name.is_empty() {
                    out.push((name.to_string(), value.to_string()));
                }
            }
            Ok(out)
        }
        Value::Object(map) => {
            let mut out = Vec::with_capacity(map.len());
            for (name, v) in map {
                let value = v.as_str().context("header object value must be string")?;
                if !name.is_empty() {
                    out.push((name.clone(), value.to_string()));
                }
            }
            Ok(out)
        }
        _ => anyhow::bail!("headers override must be object or array of pairs"),
    }
}

fn parse_body_override(
    obj: &serde_json::Map<String, Value>,
    body_cap: usize,
) -> Result<Option<Vec<u8>>> {
    let cap_mb = body_cap_mb(body_cap);
    if let Some(b64) = obj.get("body_base64").and_then(Value::as_str) {
        let decoded = base64_decode(b64).context("invalid body_base64 in hook response")?;
        if decoded.len() > body_cap {
            anyhow::bail!("hook body_base64 exceeds {cap_mb} MB");
        }
        return Ok(Some(decoded));
    }
    if let Some(text) = obj.get("body_utf8").and_then(Value::as_str) {
        if text.len() > body_cap {
            anyhow::bail!("hook body_utf8 exceeds {cap_mb} MB");
        }
        return Ok(Some(text.as_bytes().to_vec()));
    }
    Ok(None)
}

fn encode_body_fields(body: &[u8], body_cap: usize) -> (String, Value) {
    let slice = &body[..body.len().min(body_cap)];
    let b64 = base64_encode(slice);
    let utf8 = match std::str::from_utf8(slice) {
        Ok(s) => Value::String(s.to_string()),
        Err(_) => Value::Null,
    };
    (b64, utf8)
}

fn header_pairs_json(headers: &[(String, String)]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect::<Vec<_>>(),
    )
}

/// Runs matching request-phase `webhook` rules and then matching enabled `Interceptor`
/// scripts (`onRequest`) in fixed ADR-0001 pipeline order, failing open on errors.
#[allow(clippy::too_many_arguments)]
pub async fn run_request_hooks(
    hub: &Hub,
    id: u64,
    specs: &[HookSpec],
    method: &str,
    scheme: &str,
    host: &str,
    authority: &str,
    initial_path: &str,
    initial_headers: &[(String, String)],
    initial_body: &[u8],
) -> Option<RequestHookOutcome> {
    let has_webhook = specs.iter().any(|s| s.phase.runs_request());
    let scripts = if hub.rules_enabled() {
        hub.matching_interceptors(host, initial_path, false)
    } else {
        Vec::new()
    };
    if !has_webhook && scripts.is_empty() {
        return None;
    }
    let mut cur_method = method.to_string();
    let mut cur_path = initial_path.to_string();
    let mut cur_headers = initial_headers.to_vec();
    let mut cur_body = initial_body.to_vec();
    let mut changed_method = false;
    let mut changed_path = false;
    let mut changed_headers = false;
    let mut changed_body = false;

    let body_cap = hub.body_cap();
    for spec in specs.iter().filter(|s| s.phase.runs_request()) {
        match &spec.target {
            HookTarget::Http(url) => {
                let (body_b64, body_utf8) = encode_body_fields(&cur_body, body_cap);
                let payload = json!({
                    "id": id,
                    "phase": "request",
                    "method": cur_method,
                    "url": format!("{scheme}://{authority}{cur_path}"),
                    "host": host,
                    "path": cur_path,
                    "headers": header_pairs_json(&cur_headers),
                    "body_base64": body_b64,
                    "body_utf8": body_utf8,
                });
                let Ok(bytes) = serde_json::to_vec(&payload) else {
                    continue;
                };
                match post_hook_json(url, bytes, spec.timeout, body_cap).await {
                    Ok(Some(Value::Object(map))) => {
                        if let Some(next_path) = map.get("path").and_then(Value::as_str)
                            && next_path.starts_with('/')
                        {
                            cur_path = next_path.to_string();
                            changed_path = true;
                        }
                        if let Some(hdr_val) = map.get("headers") {
                            match parse_headers_override(hdr_val) {
                                Ok(next_hdrs) => {
                                    cur_headers = next_hdrs;
                                    changed_headers = true;
                                }
                                Err(err) => {
                                    hub.append_comment(id, &format!("[webhook failed: {err}]"));
                                }
                            }
                        }
                        match parse_body_override(&map, body_cap) {
                            Ok(Some(next_body)) => {
                                cur_body = next_body;
                                changed_body = true;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                hub.append_comment(id, &format!("[webhook failed: {err}]"));
                            }
                        }
                        if let Some(comment) = map.get("comment").and_then(Value::as_str)
                            && !comment.trim().is_empty()
                        {
                            hub.append_comment(id, comment.trim());
                        }
                    }
                    Ok(_) => {}
                    Err(err) => hub.append_comment(id, &format!("[webhook failed: {err}]")),
                }
            }
        }
    }

    if !scripts.is_empty() {
        let state = run_request_interceptors(
            scripts,
            hub.hook_session_host(),
            RequestLocation {
                flow_id: id,
                scheme,
                host,
                authority,
            },
            RequestInterceptorState {
                method: cur_method,
                path: cur_path,
                headers: cur_headers,
                body: cur_body,
                changed_method,
                changed_path,
                changed_headers,
                changed_body,
                short_circuit: None,
                comments: Vec::new(),
                errors: Vec::new(),
            },
        )
        .await;
        for msg in state.comments.iter().chain(state.errors.iter()) {
            hub.append_comment(id, msg);
        }
        if let Some(sc) = state.short_circuit {
            return Some(RequestHookOutcome::RespondWith(SyntheticHookResponse {
                status: sc.status,
                headers: sc.headers,
                body: sc.body,
            }));
        }
        cur_method = state.method;
        cur_path = state.path;
        cur_headers = state.headers;
        cur_body = state.body;
        changed_method = state.changed_method;
        changed_path = state.changed_path;
        changed_headers = state.changed_headers;
        changed_body = state.changed_body;
    }

    if changed_method || changed_path || changed_headers || changed_body {
        Some(RequestHookOutcome::Mutate(RequestHookMutation {
            method: changed_method.then_some(cur_method),
            path: changed_path.then_some(cur_path),
            headers: changed_headers.then_some(cur_headers),
            body: changed_body.then_some(cur_body),
        }))
    } else {
        None
    }
}

/// Runs matching response-phase `webhook` rules and then matching enabled `Interceptor`
/// scripts (`onResponse`) in fixed ADR-0001 pipeline order, failing open on errors.
#[allow(clippy::too_many_arguments)]
pub async fn run_response_hooks(
    hub: &Hub,
    id: u64,
    specs: &[HookSpec],
    method: &str,
    url: &str,
    initial_status: u16,
    initial_headers: &[(String, String)],
    initial_body: &[u8],
) -> Option<ResponseHookMutation> {
    let (host, path) = split_url_host_path(url);
    let has_webhook = specs.iter().any(|s| s.phase.runs_response());
    let scripts = if hub.rules_enabled() {
        hub.matching_interceptors(&host, &path, true)
    } else {
        Vec::new()
    };
    if !has_webhook && scripts.is_empty() {
        return None;
    }
    let mut cur_status = initial_status;
    let mut cur_headers = initial_headers.to_vec();
    let mut cur_body = initial_body.to_vec();
    let mut changed_status = false;
    let mut changed_headers = false;
    let mut changed_body = false;

    let body_cap = hub.body_cap();
    for spec in specs.iter().filter(|s| s.phase.runs_response()) {
        match &spec.target {
            HookTarget::Http(hook_url) => {
                let (body_b64, body_utf8) = encode_body_fields(&cur_body, body_cap);
                let payload = json!({
                    "id": id,
                    "phase": "response",
                    "method": method,
                    "url": url,
                    "status": cur_status,
                    "headers": header_pairs_json(&cur_headers),
                    "body_base64": body_b64,
                    "body_utf8": body_utf8,
                });
                let Ok(bytes) = serde_json::to_vec(&payload) else {
                    continue;
                };
                match post_hook_json(hook_url, bytes, spec.timeout, body_cap).await {
                    Ok(Some(Value::Object(map))) => {
                        if let Some(code) = map.get("status").and_then(Value::as_u64)
                            && (100..600).contains(&code)
                        {
                            cur_status = code as u16;
                            changed_status = true;
                        }
                        if let Some(hdr_val) = map.get("headers") {
                            match parse_headers_override(hdr_val) {
                                Ok(next_hdrs) => {
                                    cur_headers = next_hdrs;
                                    changed_headers = true;
                                }
                                Err(err) => {
                                    hub.append_comment(id, &format!("[webhook failed: {err}]"));
                                }
                            }
                        }
                        match parse_body_override(&map, body_cap) {
                            Ok(Some(next_body)) => {
                                cur_body = next_body;
                                changed_body = true;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                hub.append_comment(id, &format!("[webhook failed: {err}]"));
                            }
                        }
                        if let Some(comment) = map.get("comment").and_then(Value::as_str)
                            && !comment.trim().is_empty()
                        {
                            hub.append_comment(id, comment.trim());
                        }
                    }
                    Ok(_) => {}
                    Err(err) => hub.append_comment(id, &format!("[webhook failed: {err}]")),
                }
            }
        }
    }

    if !scripts.is_empty() {
        let state = run_response_interceptors(
            scripts,
            hub.hook_session_host(),
            ResponseLocation {
                flow_id: id,
                method,
                host: &host,
                path: &path,
                url,
            },
            ResponseInterceptorState {
                status: cur_status,
                headers: cur_headers,
                body: cur_body,
                changed_status,
                changed_headers,
                changed_body,
                comments: Vec::new(),
                errors: Vec::new(),
            },
        )
        .await;
        for msg in state.comments.iter().chain(state.errors.iter()) {
            hub.append_comment(id, msg);
        }
        cur_status = state.status;
        cur_headers = state.headers;
        cur_body = state.body;
        changed_status = state.changed_status;
        changed_headers = state.changed_headers;
        changed_body = state.changed_body;
    }

    if changed_status || changed_headers || changed_body {
        Some(ResponseHookMutation {
            status: changed_status.then_some(cur_status),
            headers: changed_headers.then_some(cur_headers),
            body: changed_body.then_some(cur_body),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_endpoint_accepts_loopback_forms_and_rejects_remote() {
        let ep1 = parse_endpoint("http://127.0.0.1:9100/mutate?x=1").unwrap();
        assert_eq!(ep1.connect_host, "127.0.0.1");
        assert_eq!(ep1.port, 9100);
        assert_eq!(ep1.path_and_query, "/mutate?x=1");

        let ep2 = parse_endpoint("http://localhost:8085").unwrap();
        assert_eq!(ep2.connect_host, "127.0.0.1");
        assert_eq!(ep2.port, 8085);
        assert_eq!(ep2.path_and_query, "/");

        let ep3 = parse_endpoint("http://[::1]:9200/hook").unwrap();
        assert_eq!(ep3.connect_host, "::1");
        assert_eq!(ep3.port, 9200);
        assert_eq!(ep3.path_and_query, "/hook");

        assert!(parse_endpoint("http://api.vicanso.dev/hook").is_err());
        assert!(parse_endpoint("https://127.0.0.1:8443/hook").is_err());
    }

    #[test]
    fn parse_watch_endpoint_accepts_http_and_https_loopback_and_rejects_remote() {
        let http_ep = parse_endpoint_with_schemes("http://127.0.0.1:9100/watch", true).unwrap();
        assert!(!http_ep.use_tls);
        assert_eq!(http_ep.port, 9100);
        assert_eq!(http_ep.path_and_query, "/watch");

        let https_ep =
            parse_endpoint_with_schemes("HTTPS://localhost:8443/hook?src=watch", true).unwrap();
        assert!(https_ep.use_tls);
        assert_eq!(https_ep.connect_host, "127.0.0.1");
        assert_eq!(https_ep.sni_host, "localhost");
        assert_eq!(https_ep.port, 8443);
        assert_eq!(https_ep.path_and_query, "/hook?src=watch");

        let v6_ep = parse_endpoint_with_schemes("https://[::1]/cb", true).unwrap();
        assert!(v6_ep.use_tls);
        assert_eq!(v6_ep.connect_host, "::1");
        assert_eq!(v6_ep.port, 443);

        for bad in [
            "",
            "ftp://127.0.0.1/watch",
            "https://api.vicanso.dev/watch",
            "http://user:pass@127.0.0.1:9000/watch",
            "http://127.0.0.1:0/watch",
            "http://localhost/watch with space",
        ] {
            assert!(
                parse_endpoint_with_schemes(bad, true).is_err(),
                "expected reject for {bad}"
            );
        }
    }

    #[tokio::test]
    async fn watch_webhook_posts_json_to_live_loopback_server_and_enforces_timeout() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(1);
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]);
                    let len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    let body_start = pos + 4;
                    if buf.len() >= body_start + len {
                        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned()).await;
                        break;
                    }
                }
            }
            let _ = sock
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        });

        let hook_url = format!("http://{addr}/watch-hook");
        let payload = json!({
            "event": "watch.match",
            "rule": "Pay 5xx",
            "flow_id": 42,
            "method": "POST",
            "url": "https://pay.vicanso.dev/v1/charge",
            "status": 502,
            "pinned": true,
            "color": "red",
            "comment": "[oncall]"
        });
        post_watch_webhook_json(&hook_url, &payload).await.unwrap();
        let raw_req = rx.recv().await.unwrap();
        assert!(raw_req.starts_with("POST /watch-hook HTTP/1.1\r\n"));
        assert!(raw_req.contains("https://pay.vicanso.dev/v1/charge"));
        assert!(raw_req.contains("\"status\":502"));
        assert!(raw_req.contains("\"color\":\"red\""));

        // Non-loopback host is rejected prior to dialing.
        assert!(
            post_watch_webhook_json("https://api.vicanso.dev/watch-hook", &payload)
                .await
                .is_err()
        );

        // Silent listener times out within WATCH_WEBHOOK_TIMEOUT (2s).
        let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled_addr = stalled.local_addr().unwrap();
        let _hold = tokio::spawn(async move {
            let (_s, _) = stalled.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let started = std::time::Instant::now();
        let err = post_watch_webhook_json(&format!("http://{stalled_addr}/slow"), &payload)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err:#}");
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn run_request_and_response_hooks_skip_when_no_webhooks_or_scripts_match() {
        let dir = std::env::temp_dir().join(format!("zniff-webhook-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ca = std::sync::Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = crate::proxy::new_desktop_hub(ca).unwrap();
        hub.set_rules_enabled(true);

        let req_out = run_request_hooks(
            &hub,
            1,
            &[],
            "GET",
            "https",
            "api.vicanso.dev",
            "api.vicanso.dev",
            "/v1/items",
            &[],
            b"",
        )
        .await;
        assert!(req_out.is_none());

        let res_out = run_response_hooks(
            &hub,
            1,
            &[],
            "GET",
            "https://api.vicanso.dev/v1/items",
            200,
            &[],
            b"",
        )
        .await;
        assert!(res_out.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
