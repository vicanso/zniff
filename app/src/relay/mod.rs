//! Live-share relay.
//!
//! The capturing zniff pushes snapshots to another zniff that both people can
//! reach. `zniff --relay` is the headless listener: it stores the latest
//! document and serves `/s/{id}`. It does not capture and it does not record.
//! A normal zniff accepts the same uploads on its capture port when relay
//! receive is on, and copies those flows into the session list.

use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

mod cli;
mod client;
mod server;

pub use self::cli::*;
pub use self::client::*;
pub use self::server::*;

#[cfg(test)]
mod tests;

/// Largest accepted upload. A share is at most 400 flows with clipped bodies.
pub(crate) const MAX_BODY: usize = 32 * 1024 * 1024;
/// Same ceiling as the longest share in the menu.
pub(super) const MAX_TTL: Duration = Duration::from_secs(8 * 3600);
pub(crate) const SLOT_CAP: usize = 32;
static RELAY_IO_TIMEOUT_SECS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(crate::config::DEFAULT_RELAY_TIMEOUT_SECS);

pub fn set_io_timeout(secs: u64) {
    let clamped = secs.clamp(1, crate::config::MAX_RELAY_TIMEOUT_SECS);
    RELAY_IO_TIMEOUT_SECS.store(clamped, Ordering::Relaxed);
}

pub(super) fn io_timeout() -> Duration {
    Duration::from_secs(RELAY_IO_TIMEOUT_SECS.load(Ordering::Relaxed))
}

/// Viewer credential for `zniff --relay` when `--view-auth` is absent.
pub const VIEW_AUTH_ENV: &str = "ZNIFF_RELAY_VIEW_AUTH";
/// URL path prefix for `zniff --relay` / `zniff --web --relay`.
pub const PREFIX_ENV: &str = "ZNIFF_RELAY_PREFIX";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayBase {
    pub origin: String,
    pub prefix: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl RelayBase {
    pub fn share_url(&self, id: &str) -> String {
        format!("{}{}/s/{id}", self.origin, self.prefix)
    }
}

pub fn normalize_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return Ok(String::new());
    }
    if trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("{flag} 路径前缀格式无效"));
    }
    let inner = trimmed.trim_matches('/');
    if inner.is_empty()
        || inner
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("{flag} 路径前缀格式无效"));
    }
    let prefix = format!("/{inner}");
    if prefix == "/health" || prefix.starts_with("/health/") {
        return Err(format!("{flag} 不能使用 /health"));
    }
    Ok(prefix)
}

pub fn normalize_relay_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let prefix = normalize_prefix(raw, flag)?;
    if prefix == "/s" || prefix.starts_with("/s/") || prefix.ends_with("/s") {
        return Err(format!("{flag} 不能使用 /s"));
    }
    Ok(prefix)
}

pub fn normalize_web_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let prefix = normalize_prefix(raw, flag)?;
    if prefix == "/api" || prefix.starts_with("/api/") {
        return Err(format!("{flag} 不能使用 /api"));
    }
    Ok(prefix)
}

pub fn resolve_prefix(
    cli: Option<&str>,
    env: Option<&str>,
    flag: &str,
    is_relay: bool,
) -> Result<String, String> {
    let picked = [cli, env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or("");
    if picked.is_empty() {
        return Ok(String::new());
    }
    if is_relay {
        normalize_relay_prefix(picked, flag)
    } else {
        normalize_web_prefix(picked, flag)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareRouteError {
    BadUrl,
    EmptyToken,
}

#[derive(Debug)]
pub enum ShareRoute {
    Local { base: String, local_only: bool },
    Relay(RelayBase),
}

/// Empty `relay_url` keeps the link on this computer. A filled-in address
/// must be `http(s)://host[:port][/prefix]`, with a one-word token.
pub fn share_route(
    relay_url: &str,
    relay_token: &str,
    local_base: &str,
    local_only: bool,
) -> Result<ShareRoute, ShareRouteError> {
    if relay_url.trim().is_empty() {
        return Ok(ShareRoute::Local {
            base: local_base.to_string(),
            local_only,
        });
    }
    let base = normalize_base(relay_url).ok_or(ShareRouteError::BadUrl)?;
    if usable_token(relay_token).is_empty() {
        return Err(ShareRouteError::EmptyToken);
    }
    Ok(ShareRoute::Relay(base))
}

/// A one-word secret. Blank and any ASCII whitespace mean "no token".
pub(crate) fn usable_token(raw: &str) -> String {
    let token = raw.trim();
    if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        String::new()
    } else {
        token.to_string()
    }
}

pub(crate) struct RelayStatus {
    pub status: u16,
    pub reason: &'static str,
    pub message: &'static str,
}

pub(crate) fn bearer_ok(expected: &str, authorization: Option<&str>) -> bool {
    authorization.is_some_and(|value| tokens_equal(expected, value))
}

pub fn normalize_base(raw: &str) -> Option<RelayBase> {
    let raw = raw.trim();
    let (tls, rest) = strip_ignore_case(raw, "https://")
        .map(|rest| (true, rest))
        .or_else(|| strip_ignore_case(raw, "http://").map(|rest| (false, rest)))?;
    if rest.is_empty()
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.contains('\\')
        || rest
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return None;
    }
    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return None;
    }
    let prefix = normalize_relay_prefix(raw_path, "relay_url").ok()?;
    let default_port = if tls { 443 } else { 80 };
    let (host, port) = split_host_port(authority, default_port)?;
    let origin = if host.contains(':') {
        format!("{}://[{host}]:{port}", if tls { "https" } else { "http" })
    } else {
        format!("{}://{host}:{port}", if tls { "https" } else { "http" })
    };
    Some(RelayBase {
        origin,
        prefix,
        host,
        port,
        tls,
    })
}

fn tokens_equal(expected: &str, header_value: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(got) = presented_token(header_value) else {
        return false;
    };
    let left = expected.as_bytes();
    let right = got.as_bytes();
    let mut diff = left.len() ^ right.len();
    let width = left.len().max(right.len());
    for index in 0..width {
        let x = left.get(index).copied().unwrap_or(0);
        let y = right.get(index).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn presented_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let mut parts = value.splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let rest = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() {
        Some(rest)
    } else {
        None
    }
}

pub(super) fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

pub(super) async fn wait_shutdown(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

pub(super) fn host_header(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn strip_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

fn split_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = port.trim_start_matches(':');
        let port = if port.is_empty() {
            default_port
        } else {
            port.parse().ok()?
        };
        return Some((host.to_string(), port));
    }
    if authority.matches(':').count() > 1 {
        return None;
    }
    if let Some((host, port)) = authority.rsplit_once(':')
        && !host.is_empty()
        && let Ok(port) = port.parse::<u16>()
    {
        return Some((host.to_string(), port));
    }
    if authority.is_empty() {
        return None;
    }
    Some((authority.to_string(), default_port))
}

pub(super) fn parse_bind_ip(text: &str) -> Result<IpAddr, String> {
    text.parse()
        .map_err(|_| "监听地址要写成 0.0.0.0 或 127.0.0.1".to_string())
}
