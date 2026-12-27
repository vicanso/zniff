//! Single-flow HTTP replay and edit-and-resend support for mobile and tablet UI.
//!
//! Hosted NSH runtime builds can invoke [`execute_via_nsh_fetch`] to honor the OS
//! TLS trust store (including the user-trusted `zniff CA`), while direct/headless
//! runs and unit tests can execute clear-text HTTP/1.1 requests over `tokio` TCP.

use std::time::{Duration, Instant};

use nsh_core::platform::HttpRequest;
use nsh_core::prelude::HttpResponse;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zniff_core::present;
use zniff_core::session::Flow;

/// Editable single-flow request draft shown inside the mobile Edit & Resend sheet.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReplayDraft {
    pub source_flow_id: Option<u64>,
    pub method: String,
    pub url: String,
    pub headers_text: String,
    pub body_text: String,
}

impl ReplayDraft {
    /// Populates an editable replay draft from a captured [`Flow`].
    pub fn from_flow(flow: &Flow) -> Self {
        let mut headers = Vec::with_capacity(flow.request_headers.len());
        for (k, v) in &flow.request_headers {
            if k.starts_with(':') || k.eq_ignore_ascii_case("content-length") {
                continue;
            }
            headers.push(format!("{k}: {v}"));
        }
        let body_text = String::from_utf8_lossy(&flow.request_body).into_owned();
        let url = if !flow.url.is_empty() {
            flow.url.clone()
        } else {
            let scheme = if flow.url.starts_with("https://") {
                "https"
            } else {
                "http"
            };
            format!("{scheme}://{}{}", flow.host, flow.path)
        };
        Self {
            source_flow_id: Some(flow.id),
            method: if flow.method.is_empty() {
                "GET".to_string()
            } else {
                flow.method.clone()
            },
            url,
            headers_text: headers.join("\n"),
            body_text,
        }
    }

    /// Parses header lines in `Key: Value` format cleanly, skipping blanks.
    pub fn parsed_headers(&self) -> Vec<(String, String)> {
        self.headers_text
            .lines()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    return None;
                }
                let (k, v) = trimmed.split_once(':')?;
                let key = k.trim();
                if key.is_empty() {
                    return None;
                }
                Some((key.to_string(), v.trim().to_string()))
            })
            .collect()
    }

    /// Converts this draft into an NSH [`HttpRequest`].
    pub fn to_http_request(&self) -> Result<HttpRequest, String> {
        let url = self.url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err("Replay URL must start with http:// or https://".to_string());
        }
        let method = self.method.trim().to_ascii_uppercase();
        let method = if method.is_empty() {
            "GET".to_string()
        } else {
            method
        };
        let mut req = HttpRequest::new(method, url.to_string());
        for (k, v) in self.parsed_headers() {
            req = req.header(k, v);
        }
        if !self.body_text.is_empty() {
            req = req.body(self.body_text.as_bytes().to_vec());
        }
        Ok(req)
    }
}

/// Completed replay response displayed inline in the mobile sheet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplayOutcome {
    pub status: u16,
    pub status_text: String,
    pub elapsed_ms: u64,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ReplayOutcome {
    pub fn from_nsh_response(resp: HttpResponse, elapsed_ms: u64) -> Self {
        Self {
            status: resp.head.status,
            status_text: resp.head.status_text,
            elapsed_ms,
            headers: resp.head.headers,
            body: resp.body,
        }
    }

    pub fn body_preview(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Formats response bytes cleanly using MIME-aware pretty printing or hex dump fallback.
    pub fn formatted_body(&self) -> String {
        if self.body.is_empty() {
            return String::new();
        }
        let ct = present::content_type(&self.headers);
        if let Ok(txt) = std::str::from_utf8(&self.body) {
            return present::pretty_body(ct, txt);
        }
        if let Some(decoded) = present::pretty_binary_body(ct, &self.body) {
            return decoded;
        }
        present::hex_dump_raw(&self.body[..self.body.len().min(65_536)])
    }
}

/// Returns `true` when replay must execute through NSH native `fetch` for `current_os` and `url`.
///
/// On `Os::Ios | Os::Android`, both `http://` and `https://` route through `fetch` so system TUN,
/// FakeDNS, active rules, and capture logging handle all traffic uniformly. On non-mobile desktop
/// and headless test hosts, `http://` uses [`execute_http_direct`] for loopback compatibility.
pub fn should_use_nsh_fetch_for_os(current_os: nsh_core::platform::Os, url: &str) -> bool {
    match current_os {
        nsh_core::platform::Os::Ios | nsh_core::platform::Os::Android => true,
        _ => !url
            .trim_start()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://")),
    }
}

fn current_replay_host_os() -> nsh_core::platform::Os {
    #[cfg(target_os = "ios")]
    {
        nsh_core::platform::Os::Ios
    }
    #[cfg(target_os = "android")]
    {
        nsh_core::platform::Os::Android
    }
    #[cfg(target_os = "macos")]
    {
        nsh_core::platform::Os::MacOs
    }
    #[cfg(target_os = "windows")]
    {
        nsh_core::platform::Os::Windows
    }
    #[cfg(target_os = "linux")]
    {
        nsh_core::platform::Os::Linux
    }
    #[cfg(not(any(
        target_os = "ios",
        target_os = "android",
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    )))]
    {
        nsh_core::platform::Os::Unknown
    }
}

/// Unified replay entrypoint routing mobile `http://` + `https://` through `fetch`, while keeping
/// non-mobile `http://` direct TCP execution for loopback tests.
pub async fn execute_mobile_replay(draft: &ReplayDraft) -> Result<ReplayOutcome, String> {
    if should_use_nsh_fetch_for_os(current_replay_host_os(), &draft.url) {
        execute_via_nsh_fetch(draft).await
    } else {
        let hdrs = draft.parsed_headers();
        execute_http_direct(
            &draft.method,
            &draft.url,
            &hdrs,
            draft.body_text.as_bytes(),
            Duration::from_secs(10),
        )
        .await
    }
}

/// Executes a replay request through the NSH native `fetch` pipeline (used on iOS / Android).
pub async fn execute_via_nsh_fetch(draft: &ReplayDraft) -> Result<ReplayOutcome, String> {
    let req = draft.to_http_request()?;
    let started = Instant::now();
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|err| format!("fetch failed: {err:?}"))?;
    Ok(ReplayOutcome::from_nsh_response(
        resp,
        started.elapsed().as_millis() as u64,
    ))
}

/// Parses an HTTP/HTTPS `http://host:port/path` URL into `(is_https, host_port, host_header, path_and_query)`.
pub(crate) fn split_http_url(url: &str) -> Result<(bool, String, String, String), String> {
    let (is_https, rest) = if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else {
        return Err("URL must begin with http:// or https://".to_string());
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("URL missing host".to_string());
    }
    let default_port = if is_https { 443 } else { 80 };
    let host_port = if authority.starts_with('[') {
        if authority.contains("]:") {
            authority.to_string()
        } else {
            format!("{authority}:{default_port}")
        }
    } else if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:{default_port}")
    };
    Ok((
        is_https,
        host_port,
        authority.to_string(),
        path_and_query.to_string(),
    ))
}

/// Races TCP connects across `hosts` in USB-first order (RFC 8305 style 60ms stagger).
/// Opens only a single socket when `hosts` resolves to one unique host.
pub async fn connect_happy_eyeballs(
    hosts: &[String],
    port: u16,
    timeout: Duration,
) -> Result<(String, TcpStream), String> {
    const STAGGER: Duration = Duration::from_millis(60);
    let ordered = zniff_core::lan_addrs::order_usb_first_hosts(hosts);
    if ordered.is_empty() {
        return Err("no candidate host".to_string());
    }
    if ordered.len() == 1 {
        let host = ordered.into_iter().next().unwrap_or_default();
        let stream = tokio::time::timeout(
            timeout,
            zniff_core::direct_tcp::connect_tcp_bypassing_tun(&host, port),
        )
        .await
        .map_err(|_| format!("connect {host}:{port} timed out"))?
        .map_err(|e| format!("connect {host}:{port}: {e}"))?;
        return Ok((host, stream));
    }

    let total = ordered.len();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<(String, TcpStream), String>>(total);
    let mut handles: Vec<tokio::task::JoinHandle<()>> = Vec::with_capacity(total);
    let mut in_flight = 0usize;
    let mut last_err: Option<String> = None;

    let spawn_one = |host: String,
                     tx: tokio::sync::mpsc::Sender<Result<(String, TcpStream), String>>,
                     handles: &mut Vec<tokio::task::JoinHandle<()>>,
                     in_flight: &mut usize| {
        *in_flight += 1;
        handles.push(tokio::spawn(async move {
            let res = zniff_core::direct_tcp::connect_tcp_bypassing_tun(&host, port)
                .await
                .map(|stream| (host.clone(), stream))
                .map_err(|e| format!("connect {host}:{port}: {e}"));
            let _ = tx.send(res).await;
        }));
    };

    spawn_one(ordered[0].clone(), tx.clone(), &mut handles, &mut in_flight);
    let mut next_idx = 1usize;

    let deadline = tokio::time::Instant::now() + timeout;
    let mut next_stagger = tokio::time::Instant::now() + STAGGER;

    let result = loop {
        if in_flight == 0 && next_idx >= total {
            break Err(last_err.unwrap_or_else(|| format!("connect :{port} failed")));
        }
        if tokio::time::Instant::now() >= deadline {
            break Err(last_err.unwrap_or_else(|| format!("connect :{port} timed out")));
        }
        let wait_target = if next_idx < total {
            next_stagger.min(deadline)
        } else {
            deadline
        };
        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    Some(Ok(won)) => break Ok(won),
                    Some(Err(err)) => {
                        in_flight = in_flight.saturating_sub(1);
                        last_err = Some(err);
                        if next_idx < total {
                            spawn_one(ordered[next_idx].clone(), tx.clone(), &mut handles, &mut in_flight);
                            next_idx += 1;
                            next_stagger = tokio::time::Instant::now() + STAGGER;
                        }
                    }
                    None => break Err(last_err.unwrap_or_else(|| format!("connect :{port} failed"))),
                }
            }
            _ = tokio::time::sleep_until(wait_target) => {
                if tokio::time::Instant::now() >= deadline {
                    break Err(last_err.unwrap_or_else(|| format!("connect :{port} timed out")));
                }
                if next_idx < total {
                    spawn_one(ordered[next_idx].clone(), tx.clone(), &mut handles, &mut in_flight);
                    next_idx += 1;
                    next_stagger = tokio::time::Instant::now() + STAGGER;
                }
            }
        }
    };

    for handle in handles {
        handle.abort();
    }
    result
}

/// Sends a single HTTP/1.1 request over an already-connected `TcpStream` and reads its response.
pub async fn execute_http_on_stream(
    mut stream: TcpStream,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> Result<ReplayOutcome, String> {
    let (is_https, _host_port, host_header, path) = split_http_url(url.trim())?;
    if is_https {
        return Err("direct HTTP helper handles http:// only; use nsh fetch for https://".into());
    }
    let started = Instant::now();

    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    let has_host = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host"));
    if !has_host {
        req.push_str(&format!("Host: {host_header}\r\n"));
    }
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("connection") {
            continue;
        }
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n");
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");

    let mut wire = req.into_bytes();
    wire.extend_from_slice(body);
    tokio::time::timeout(timeout, stream.write_all(&wire))
        .await
        .map_err(|_| "write timed out".to_string())?
        .map_err(|e| format!("write error: {e}"))?;

    let mut raw = Vec::new();
    tokio::time::timeout(timeout, stream.read_to_end(&mut raw))
        .await
        .map_err(|_| "read timed out".to_string())?
        .map_err(|e| format!("read error: {e}"))?;

    parse_http1_response(&raw, started.elapsed().as_millis() as u64)
}

/// Lightweight HTTP/1.1 direct executor over `tokio` for `http://` targets and tests.
pub async fn execute_http_direct(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> Result<ReplayOutcome, String> {
    let (is_https, host_port, _, _) = split_http_url(url.trim())?;
    if is_https {
        return Err("direct HTTP helper handles http:// only; use nsh fetch for https://".into());
    }
    let stream = tokio::time::timeout(
        timeout,
        zniff_core::direct_tcp::connect_tcp_addr_bypassing_tun(&host_port),
    )
    .await
    .map_err(|_| "connect timed out".to_string())?
    .map_err(|e| format!("connect error: {e}"))?;
    execute_http_on_stream(stream, method, url, headers, body, timeout).await
}

fn parse_http1_response(raw: &[u8], elapsed_ms: u64) -> Result<ReplayOutcome, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response headers".to_string())?;
    let head = std::str::from_utf8(&raw[..split])
        .map_err(|_| "non-UTF8 HTTP response headers".to_string())?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "missing HTTP status line".to_string())?;
    let mut parts = status_line.splitn(3, ' ');
    let _proto = parts.next();
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid status line: {status_line}"))?;
    let status_text = parts.next().unwrap_or_default().to_string();

    let mut headers = Vec::new();
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
            headers.push((key, val));
        }
    }
    let body_slice = &raw[split + 4..];
    let body = if chunked {
        decode_chunked_body(body_slice)?
    } else {
        body_slice.to_vec()
    };

    Ok(ReplayOutcome {
        status,
        status_text,
        elapsed_ms,
        headers,
        body,
    })
}

fn decode_chunked_body(mut raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = raw.windows(2).position(|w| w == b"\r\n") else {
            return Err("truncated chunked header".to_string());
        };
        let size_str = std::str::from_utf8(&raw[..pos])
            .map_err(|_| "invalid chunk size".to_string())?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| "invalid hex chunk size".to_string())?;
        raw = &raw[pos + 2..];
        if size == 0 {
            break;
        }
        if raw.len() < size + 2 {
            return Err("truncated chunk payload".to_string());
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
    Ok(out)
}
