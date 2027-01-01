//! Low-level tokenization, quoting, delay, bandwidth, resolve, hook, and JSON path parsers.

use std::time::Duration;

use crate::rules_cond::{ReqCond, try_apply_req_cond_token};

use super::{DELAY_CAP, HookMode, HookPhase, HookTarget};

pub(crate) fn is_windows_path_start(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if bytes.starts_with(br"\\?\") {
        return true;
    }
    if bytes.len() >= 3 && bytes[0] == b'\\' && bytes[1] == b'\\' && bytes[2] != b'\\' {
        return true;
    }
    false
}

pub(crate) fn has_subsequent_closing_quote(rest: &str) -> bool {
    let mut chars = rest.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            chars.next();
        } else if ch == '"' {
            let after = &rest[idx + '"'.len_utf8()..];
            return after.is_empty() || after.starts_with(char::is_whitespace);
        }
    }
    false
}

/// Strips a trailing `# ...` comment when `#` is outside `"..."` quotes.
pub(super) fn strip_rule_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    let mut quote_start = 0;
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    for (i, &(idx, ch)) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes {
            if ch == '\\' {
                if let Some(&(_, '"')) = chars.get(i + 1) {
                    let rest = &line[idx + 2..];
                    let at_boundary = rest.is_empty() || rest.starts_with(char::is_whitespace);
                    if at_boundary
                        && is_windows_path_start(&line[quote_start..])
                        && !has_subsequent_closing_quote(rest)
                    {
                        continue;
                    }
                }
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
            continue;
        }
        if ch == '"' {
            in_quotes = true;
            quote_start = idx + 1;
        } else if ch == '#' {
            return &line[..idx];
        }
    }
    line
}

/// Quotes a rule token with `"..."` when it contains whitespace, quotes, or backslashes.
pub fn quote_rule_token(text: &str) -> String {
    if text.is_empty()
        || text.chars().any(char::is_whitespace)
        || text.contains('"')
        || text.contains('\\')
    {
        let mut out = String::with_capacity(text.len() + 2);
        out.push('"');
        for ch in text.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                _ => out.push(ch),
            }
        }
        out.push('"');
        out
    } else {
        text.to_string()
    }
}

/// Unquotes an optional `"..."` wrapper, or returns the trimmed text when unquoted.
/// Returns `None` if the text starts with `"` but has an unclosed quote or trailing characters.
pub(super) fn unquote_optional(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.starts_with('"') {
        return Some(text.to_string());
    }
    let (token, rest) = next_rule_token(text)?;
    if !rest.trim().is_empty() {
        return None;
    }
    Some(token)
}

pub(crate) fn next_rule_token(input: &str) -> Option<(String, &str)> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_open) = trimmed.strip_prefix('"') {
        let is_win_path = is_windows_path_start(after_open);
        let mut out = String::new();
        let mut chars = after_open.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            match ch {
                '"' => {
                    let rest = &after_open[idx + 1..];
                    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                        return None;
                    }
                    return Some((out, rest));
                }
                '\\' => {
                    if out.is_empty()
                        && after_open.starts_with(r"\\")
                        && !after_open.starts_with(r"\\\\")
                    {
                        chars.next();
                        out.push_str(r"\\");
                        continue;
                    }

                    let (_, esc) = chars.next()?;
                    match esc {
                        '"' => {
                            let esc_idx = idx + ch.len_utf8();
                            let rest = &after_open[esc_idx + '"'.len_utf8()..];
                            let at_boundary =
                                rest.is_empty() || rest.starts_with(char::is_whitespace);
                            if at_boundary && is_win_path {
                                let closed = rest.is_empty()
                                    || rest.trim_start().starts_with('"')
                                    || !has_subsequent_closing_quote(rest);
                                if closed {
                                    out.push('\\');
                                    return Some((out, rest));
                                }
                            }
                            out.push('"');
                        }
                        '\\' => out.push('\\'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                }
                other => out.push(other),
            }
        }
        None
    } else {
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        Some((trimmed[..end].to_string(), &trimmed[end..]))
    }
}

pub(super) fn rule_tokens(line: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        let (token, next) = next_rule_token(rest)?;
        tokens.push(token);
        rest = next.trim_start();
    }
    Some(tokens)
}

pub(super) fn parse_status_opt(text: &str) -> Option<u16> {
    let raw = text.trim().strip_prefix("status=").unwrap_or(text.trim());
    let code: u16 = raw.parse().ok()?;
    (100..600).contains(&code).then_some(code)
}

use super::UpstreamTarget;

/// Parsed authority components for an explicit `http://`, `https://`, `socks5://`, or `socks5h://` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamUrlSpec {
    pub scheme: &'static str,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub pass: Option<String>,
    pub authority: String,
}

fn percent_decode_auth(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[idx + 1] as char).to_digit(16),
                (bytes[idx + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_upstream_host_port(host_port: &str, default_port: u16) -> Option<(String, u16)> {
    if host_port.is_empty()
        || host_port.contains(|c: char| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '@' | '/' | '?' | '#' | '*' | '|' | ',')
        })
    {
        return None;
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let (inside, rem) = after_open.split_once(']')?;
        let ip = inside.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if rem.is_empty() {
            default_port
        } else {
            rem.strip_prefix(':')?
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)?
        };
        return Some((ip.to_string(), port));
    }
    if let Some((host_part, port_str)) = host_port.split_once(':') {
        if port_str.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        let host = if let Ok(ip4) = host_part.parse::<std::net::Ipv4Addr>() {
            ip4.to_string()
        } else if is_valid_resolve_hostname(host_part) {
            host_part.trim_end_matches('.').to_ascii_lowercase()
        } else {
            return None;
        };
        return Some((host, port));
    }
    if let Ok(ip4) = host_port.parse::<std::net::Ipv4Addr>() {
        return Some((ip4.to_string(), default_port));
    }
    if is_valid_resolve_hostname(host_port) {
        return Some((
            host_port.trim_end_matches('.').to_ascii_lowercase(),
            default_port,
        ));
    }
    None
}

/// Parses an explicit upstream URL (`http://`, `https://`, `ntlm://`, `socks5://`, `socks5h://`).
pub fn parse_upstream_url_spec(raw: &str) -> Option<UpstreamUrlSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#'))
    {
        return None;
    }
    let sep = trimmed.find("://")?;
    let (scheme_raw, rest) = (&trimmed[..sep], &trimmed[sep + 3..]);
    let (scheme, default_port) = if scheme_raw.eq_ignore_ascii_case("http") {
        ("http", 80)
    } else if scheme_raw.eq_ignore_ascii_case("https") {
        ("https", 443)
    } else if scheme_raw.eq_ignore_ascii_case("ntlm") {
        ("ntlm", 8080)
    } else if scheme_raw.eq_ignore_ascii_case("socks5") {
        ("socks5", 1080)
    } else if scheme_raw.eq_ignore_ascii_case("socks5h") {
        ("socks5h", 1080)
    } else {
        return None;
    };
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.contains('/') {
        return None;
    }
    let (user, pass, host_port) = if let Some((auth, host_port)) = authority.rsplit_once('@') {
        if auth.is_empty() {
            return None;
        }
        let (u, p) = match auth.split_once(':') {
            Some((u, p)) => (percent_decode_auth(u), Some(percent_decode_auth(p))),
            None => (percent_decode_auth(auth), None),
        };
        (Some(u), p, host_port)
    } else {
        (None, None, authority)
    };
    let (host, port) = parse_upstream_host_port(host_port, default_port)?;
    Some(UpstreamUrlSpec {
        scheme,
        host,
        port,
        user,
        pass,
        authority: authority.to_string(),
    })
}

/// Validates and parses an `upstream` rule destination (`direct` or proxy URL).
pub fn parse_upstream_target(raw: &str) -> Option<UpstreamTarget> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("direct") {
        return Some(UpstreamTarget::Direct);
    }
    let spec = parse_upstream_url_spec(trimmed)?;
    Some(UpstreamTarget::Proxy(format!(
        "{}://{}",
        spec.scheme, spec.authority
    )))
}

fn is_valid_resolve_hostname(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    !labels
        .last()
        .is_none_or(|last| last.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn parse_resolve_target(tokens: &[String]) -> Option<(String, Option<u16>)> {
    if tokens.is_empty()
        || tokens.len() > 2
        || tokens
            .iter()
            .any(|t| t.starts_with("op=") || t.starts_with("operation="))
    {
        return None;
    }
    let raw_target = tokens[0].as_str();
    if raw_target.is_empty()
        || raw_target.contains(|c: char| {
            c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@' | '*' | '|' | ',')
        })
    {
        return None;
    }
    let (target_host, inline_port) = if let Some(after_open) = raw_target.strip_prefix('[') {
        let (inside, after) = after_open.split_once(']')?;
        let ip = inside.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if after.is_empty() {
            None
        } else {
            let port_str = after.strip_prefix(':')?;
            Some(port_str.parse::<u16>().ok().filter(|&p| p > 0)?)
        };
        (ip.to_string(), port)
    } else if let Ok(ip) = raw_target.parse::<std::net::IpAddr>() {
        (ip.to_string(), None)
    } else if let Some((host_part, port_str)) = raw_target.split_once(':') {
        if port_str.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        let target_host = if let Ok(ip4) = host_part.parse::<std::net::Ipv4Addr>() {
            ip4.to_string()
        } else if is_valid_resolve_hostname(host_part) {
            host_part.trim_end_matches('.').to_ascii_lowercase()
        } else {
            return None;
        };
        (target_host, Some(port))
    } else if is_valid_resolve_hostname(raw_target) {
        (raw_target.trim_end_matches('.').to_ascii_lowercase(), None)
    } else {
        return None;
    };

    let port = if let Some(port_tok) = tokens.get(1) {
        if inline_port.is_some() {
            return None;
        }
        let port_str = port_tok.strip_prefix("port=").unwrap_or(port_tok.as_str());
        Some(port_str.parse::<u16>().ok().filter(|&p| p > 0)?)
    } else {
        inline_port
    };

    Some((target_host, port))
}

pub(super) fn parse_delay(text: &str) -> Option<Duration> {
    let text = text.trim();
    let text = text.strip_prefix("delay=").unwrap_or(text);
    let (num, unit) = if let Some(num) = text.strip_suffix("ms") {
        (num, 1u64)
    } else if let Some(num) = text.strip_suffix('s') {
        (num, 1000)
    } else {
        (text, 1)
    };
    if num.is_empty() || !num.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let ms = num.parse::<u64>().ok()?.saturating_mul(unit);
    Some(Duration::from_millis(ms.min(DELAY_CAP.as_millis() as u64)))
}

fn is_loopback_http_authority(authority: &str) -> bool {
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if let Some(after_bracket) = authority.strip_prefix("[::1]") {
        return after_bracket.is_empty()
            || after_bracket
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .is_some_and(|p| p > 0);
    }
    if let Some((h, p)) = authority.split_once(':') {
        let lower = h.to_ascii_lowercase();
        (lower == "127.0.0.1" || lower == "localhost")
            && p.parse::<u16>().ok().is_some_and(|port| port > 0)
    } else {
        let lower = authority.to_ascii_lowercase();
        lower == "127.0.0.1" || lower == "localhost"
    }
}

fn normalize_loopback_url_with_schemes(raw: &str, allow_https: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let (scheme, rest) = if let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
    {
        ("http://", rest)
    } else if allow_https {
        let rest = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("HTTPS://"))?;
        ("https://", rest)
    } else {
        return None;
    };
    if rest.is_empty() {
        return None;
    }
    let (authority, path_part) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if !is_loopback_http_authority(authority) {
        return None;
    }
    Some(format!("{scheme}{authority}{path_part}"))
}

/// Validates and normalizes a local loopback HTTP webhook URL (`127.0.0.1`,
/// `localhost`, or `[::1]`) so rules cannot accidentally exfiltrate traffic off-host.
pub fn parse_loopback_hook_url(raw: &str) -> Option<String> {
    normalize_loopback_url_with_schemes(raw, false)
}

/// Validates and normalizes a loopback HTTP or HTTPS webhook URL for Watch alert actions
/// (`http(s)://127.0.0.1`, `localhost`, or `[::1]`).
pub fn parse_loopback_watch_webhook_url(raw: &str) -> Option<String> {
    normalize_loopback_url_with_schemes(raw, true)
}

pub fn parse_hook_target(raw: &str) -> Option<HookTarget> {
    parse_loopback_hook_url(raw).map(HookTarget::Http)
}

pub(super) fn parse_hook_options(
    tokens: &[String],
) -> Option<(HookPhase, HookMode, Duration, ReqCond)> {
    let mut phase = HookPhase::Both;
    let mut seen_phase = false;
    let mut timeout = Duration::from_secs(2);
    let mut seen_timeout = false;
    let mut cond = ReqCond::default();
    for token in tokens {
        match token.as_str() {
            "req" | "request" if !seen_phase => {
                phase = HookPhase::Request;
                seen_phase = true;
            }
            "res" | "response" if !seen_phase => {
                phase = HookPhase::Response;
                seen_phase = true;
            }
            "both" if !seen_phase => {
                phase = HookPhase::Both;
                seen_phase = true;
            }
            t if (t.starts_with("timeout=") || t.starts_with("delay=")) && !seen_timeout => {
                let raw = t.split_once('=').map(|(_, v)| v)?;
                let parsed = parse_delay(raw)?;
                timeout = parsed.clamp(Duration::from_millis(50), DELAY_CAP);
                seen_timeout = true;
            }
            t => match try_apply_req_cond_token(&mut cond, t, true) {
                Ok(true) => {}
                _ => return None,
            },
        }
    }
    Some((phase, HookMode::Mutate, timeout, cond))
}

pub const THROTTLE_MIN_BPS: u64 = 512;
pub const THROTTLE_MAX_BPS: u64 = 100 * 1024 * 1024;

/// Parses `throttle` rule tokens into `(down_bps, up_bps)` in bytes per second.
/// Supports presets (`2g` / `slow-3g`, `3g`, `4g` / `slow-4g`), directional
/// `down=<rate>` / `up=<rate>`, or a single bare `<rate>` token (applied to both
/// download and upload).
pub fn parse_throttle_tokens(tokens: &[String]) -> Option<(Option<u64>, Option<u64>)> {
    if tokens.is_empty() {
        return None;
    }
    if tokens.len() == 1 {
        let single = tokens[0].trim();
        let lower = single.to_ascii_lowercase();
        match lower.as_str() {
            "2g" | "slow-3g" | "slow3g" => return Some((Some(50_000), Some(20_000))),
            "3g" | "regular-3g" | "fast-3g" => return Some((Some(96_000), Some(32_000))),
            "4g" | "slow-4g" | "slow4g" => return Some((Some(512_000), Some(128_000))),
            _ => {}
        }
        if !lower.contains('=') {
            let bps = parse_bandwidth_bps(single)?;
            return Some((Some(bps), Some(bps)));
        }
    }
    let mut down_bps = None;
    let mut up_bps = None;
    for token in tokens {
        let lower = token.trim().to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("down=")
            .or_else(|| lower.strip_prefix("dl="))
        {
            if down_bps.is_some() {
                return None;
            }
            down_bps = Some(parse_bandwidth_bps(rest)?);
        } else {
            let rest = lower
                .strip_prefix("up=")
                .or_else(|| lower.strip_prefix("ul="))?;
            if up_bps.is_some() {
                return None;
            }
            up_bps = Some(parse_bandwidth_bps(rest)?);
        }
    }
    if down_bps.is_none() && up_bps.is_none() {
        return None;
    }
    Some((down_bps, up_bps))
}

/// Parses a bandwidth rate token into bytes per second (`B/s`), clamped to
/// `[THROTTLE_MIN_BPS, THROTTLE_MAX_BPS]`.
///
/// Supported units (case-insensitive):
/// - `mb/s`, `mbyte/s`: `n * 1024 * 1024` B/s
/// - `mbps`, `mbit/s`, `mb`: `n * 125_000` B/s (megabits/s)
/// - `kb/s`, `kbyte/s`: `n * 1024` B/s
/// - `kbps`, `kbit/s`, `kb`, or bare integer: `n * 125` B/s (kilobits/s; `8 kbps = 1000 B/s`)
/// - `b/s`, `bps`: `n` B/s
pub fn parse_bandwidth_bps(text: &str) -> Option<u64> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let (num_str, multiplier, divisor) = if let Some(n) = lower
        .strip_suffix("mb/s")
        .or_else(|| lower.strip_suffix("mbyte/s"))
    {
        (n, 1024 * 1024, 1)
    } else if let Some(n) = lower
        .strip_suffix("mbps")
        .or_else(|| lower.strip_suffix("mbit/s"))
        .or_else(|| lower.strip_suffix("mb"))
    {
        (n, 1_000_000, 8)
    } else if let Some(n) = lower
        .strip_suffix("kb/s")
        .or_else(|| lower.strip_suffix("kbyte/s"))
    {
        (n, 1024, 1)
    } else if let Some(n) = lower
        .strip_suffix("kbps")
        .or_else(|| lower.strip_suffix("kbit/s"))
        .or_else(|| lower.strip_suffix("kb"))
    {
        (n, 1000, 8)
    } else if let Some(n) = lower
        .strip_suffix("b/s")
        .or_else(|| lower.strip_suffix("bps"))
    {
        (n, 1, 1)
    } else {
        (lower.as_str(), 1000, 8)
    };
    let num_str = num_str.trim();
    if num_str.is_empty() || !num_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val = num_str.parse::<u64>().ok()?;
    if val == 0 {
        return None;
    }
    let bps = val.saturating_mul(multiplier) / divisor;
    Some(bps.clamp(THROTTLE_MIN_BPS, THROTTLE_MAX_BPS))
}

pub(super) fn parse_json_rule_value(raw: &str) -> Option<serde_json::Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(val);
    }
    let unquoted = unquote_optional(trimmed)?;
    Some(serde_json::Value::String(unquoted))
}

/// Parses either RFC 6901 JSON Pointer (`/a/b/0`) or dot/bracket notation (`$.a.b[0]` / `a.b.0`).
pub(super) fn parse_json_path(path: &str) -> Vec<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(rest) = trimmed.strip_prefix('/') {
        return rest
            .split('/')
            .map(|seg| seg.replace("~1", "/").replace("~0", "~"))
            .collect();
    }
    let body = trimmed
        .strip_prefix("$.")
        .or_else(|| trimmed.strip_prefix('$'))
        .unwrap_or(trimmed);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '.' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '[' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                let mut bracket = String::new();
                for bch in chars.by_ref() {
                    if bch == ']' {
                        break;
                    }
                    bracket.push(bch);
                }
                let btrimmed = bracket.trim().trim_matches('"').trim_matches('\'');
                if !btrimmed.is_empty() {
                    out.push(btrimmed.to_string());
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}
