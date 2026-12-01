//! Reverse proxy route specification, matching, and runtime status types.
//!
//! Cross-platform (desktop, CLI `--web`, and `wasm32`) without native OS or clock dependencies.

use serde::{Deserialize, Serialize};

pub const REVERSE_DEFAULT_PORT: u16 = 8880;
pub const REVERSE_ENV: &str = "ZNIFF_REVERSE";
pub const REVERSE_PORT_ENV: &str = "ZNIFF_REVERSE_PORT";
pub const REVERSE_BIND_ENV: &str = "ZNIFF_REVERSE_BIND";

const fn is_false(value: &bool) -> bool {
    !*value
}

const fn default_reverse_port() -> u16 {
    REVERSE_DEFAULT_PORT
}

const fn is_default_reverse_port(port: &u16) -> bool {
    *port == REVERSE_DEFAULT_PORT
}

/// Persisted reverse proxy settings stored under `[reverse_proxy]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverseProxyConfig {
    #[serde(
        default = "default_reverse_port",
        skip_serializing_if = "is_default_reverse_port"
    )]
    pub port: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    pub listen_all: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub routes: String,
}

impl Default for ReverseProxyConfig {
    fn default() -> Self {
        Self {
            port: REVERSE_DEFAULT_PORT,
            listen_all: false,
            routes: String::new(),
        }
    }
}

impl ReverseProxyConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn sanitized(mut self) -> Self {
        if self.port == 0 {
            self.port = REVERSE_DEFAULT_PORT;
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReverseMatch {
    Any,
    Exact { host: String, port: Option<u16> },
    Wildcard { suffix: String, port: Option<u16> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseRoute {
    pub line: usize,
    pub raw: String,
    pub matcher: ReverseMatch,
    pub scheme: &'static str,
    pub upstream_host: String,
    pub upstream_port: u16,
    pub base_path: String,
    pub preserve_host: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverseRouteError {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReverseParseResult {
    pub routes: Vec<ReverseRoute>,
    pub errors: Vec<ReverseRouteError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedReverseTarget {
    pub scheme: &'static str,
    pub flow_host: String,
    pub flow_port: u16,
    pub host_header: String,
    pub dial_host: String,
    pub dial_port: u16,
    pub dial_override: Option<(String, u16)>,
    pub path: String,
    pub preserve_host: bool,
}

/// Live status payload returned by `GET /api/reverse` / `POST /api/reverse` and shared with the UI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReverseRuntimeStatus {
    pub running: bool,
    pub listen: String,
    pub port: u16,
    pub listen_all: bool,
    pub bind_ip: String,
    pub routes: String,
    pub route_count: usize,
    pub error: String,
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

fn format_authority(host: &str, port: u16, scheme: &str) -> String {
    let bare = host.trim_matches(|c| c == '[' || c == ']');
    let host_part = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    };
    if port == default_port(scheme) {
        host_part
    } else {
        format!("{host_part}:{port}")
    }
}

/// Parses a Host header or match pattern like `vicanso.dev`, `vicanso.dev:8443`, `[::1]:8880`.
pub fn parse_host_and_port(raw: &str) -> Result<(String, Option<u16>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("主机名为空".to_string());
    }
    if trimmed.starts_with('[') {
        let Some(end) = trimmed.find(']') else {
            return Err(format!("IPv6 主机缺少 ']': {trimmed}"));
        };
        let host = trimmed[1..end].to_ascii_lowercase();
        if host.is_empty() {
            return Err("IPv6 主机为空".to_string());
        }
        let rest = &trimmed[end + 1..];
        if rest.is_empty() {
            return Ok((host, None));
        }
        let Some(port_str) = rest.strip_prefix(':') else {
            return Err(format!("主机格式无效: {trimmed}"));
        };
        let port = parse_nonzero_port(port_str)?;
        return Ok((host, Some(port)));
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':')
        && !host.contains(':')
    {
        if host.is_empty() {
            return Err(format!("主机名为空: {trimmed}"));
        }
        let port = parse_nonzero_port(port_str)?;
        return Ok((host.to_ascii_lowercase(), Some(port)));
    }
    if trimmed.contains(':') {
        return Ok((trimmed.to_ascii_lowercase(), None));
    }
    Ok((trimmed.to_ascii_lowercase(), None))
}

fn parse_nonzero_port(raw: &str) -> Result<u16, String> {
    let port: u16 = raw.trim().parse().map_err(|_| format!("端口无效: {raw}"))?;
    if port == 0 {
        return Err("端口不能为 0".to_string());
    }
    Ok(port)
}

fn parse_matcher(token: &str) -> Result<ReverseMatch, String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err("匹配域名不能为空".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('?') || trimmed.contains('#') {
        return Err(format!("匹配模式不能包含路径或查询串: {trimmed}"));
    }
    if trimmed == "*" {
        return Ok(ReverseMatch::Any);
    }
    if let Some(after_star) = trimmed.strip_prefix("*.") {
        let (suffix, port) = parse_host_and_port(after_star)?;
        if suffix.is_empty() || suffix.contains('*') {
            return Err(format!("通配符域名无效: {trimmed}"));
        }
        return Ok(ReverseMatch::Wildcard { suffix, port });
    }
    if trimmed.contains('*') {
        return Err(format!("通配符仅支持 `*` 或 `*.domain`: {trimmed}"));
    }
    let (host, port) = parse_host_and_port(trimmed)?;
    Ok(ReverseMatch::Exact { host, port })
}

struct ParsedUpstreamUrl {
    scheme: &'static str,
    host: String,
    port: u16,
    base_path: String,
}

fn parse_upstream_url(raw: &str) -> Result<ParsedUpstreamUrl, String> {
    let trimmed = raw.trim();
    let Some((scheme_raw, after)) = trimmed.split_once("://") else {
        return Err(format!("上游地址必须包含 http:// 或 https://: {trimmed}"));
    };
    let scheme = match scheme_raw.to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        _ => return Err(format!("上游协议仅支持 http 或 https: {scheme_raw}")),
    };
    if after.contains('?') || after.contains('#') {
        return Err(format!("上游基地址不能包含 `?` 或 `#`: {trimmed}"));
    }
    let (authority, raw_path) = match after.find('/') {
        Some(idx) => (&after[..idx], &after[idx..]),
        None => (after, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("上游主机无效: {trimmed}"));
    }
    let (host, port_opt) = parse_host_and_port(authority)?;
    let port = port_opt.unwrap_or_else(|| default_port(scheme));
    let trimmed_path = raw_path.trim_end_matches('/');
    let base_path = if trimmed_path.is_empty() || trimmed_path == "/" {
        String::new()
    } else if trimmed_path.starts_with('/') {
        trimmed_path.to_string()
    } else {
        format!("/{trimmed_path}")
    };
    Ok(ParsedUpstreamUrl {
        scheme,
        host,
        port,
        base_path,
    })
}

fn split_matcher_and_rest(line: &str) -> (&str, &str) {
    if let Some((left, right)) = line.split_once("->") {
        return (left.trim(), right.trim());
    }
    let scheme_pos = line.find("://").unwrap_or(line.len());
    if let Some(eq_pos) = line[..scheme_pos].find('=') {
        return (line[..eq_pos].trim(), line[eq_pos + 1..].trim());
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() >= 2 && !parts[0].contains("://") {
        let first_len = line.find(parts[0]).unwrap_or(0) + parts[0].len();
        return (parts[0], line[first_len..].trim());
    }
    ("*", line.trim())
}

fn parse_route_line(line_no: usize, raw_line: &str) -> Result<ReverseRoute, String> {
    let (matcher_raw, rest) = split_matcher_and_rest(raw_line);
    let mut tokens = rest.split_whitespace();
    let Some(url_raw) = tokens.next() else {
        return Err("缺少上游地址 (http:// 或 https://)".to_string());
    };
    let mut preserve_host = false;
    for flag in tokens {
        if flag.eq_ignore_ascii_case("preserve-host") || flag.eq_ignore_ascii_case("keep-host") {
            preserve_host = true;
        } else {
            return Err(format!("未知路由标记 `{flag}`（支持 `preserve-host`）"));
        }
    }
    let matcher = parse_matcher(matcher_raw)?;
    let upstream = parse_upstream_url(url_raw)?;
    Ok(ReverseRoute {
        line: line_no,
        raw: raw_line.to_string(),
        matcher,
        scheme: upstream.scheme,
        upstream_host: upstream.host,
        upstream_port: upstream.port,
        base_path: upstream.base_path,
        preserve_host,
    })
}

/// Parses reverse proxy route rules (one per line; `#` comments and blank lines skipped).
pub fn parse_reverse_routes(text: &str) -> ReverseParseResult {
    let mut out = ReverseParseResult::default();
    for (idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let line_no = idx + 1;
        match parse_route_line(line_no, trimmed) {
            Ok(route) => out.routes.push(route),
            Err(message) => out.errors.push(ReverseRouteError {
                line: line_no,
                message,
            }),
        }
    }
    out
}

pub fn format_reverse_errors(errors: &[ReverseRouteError]) -> String {
    errors
        .iter()
        .take(3)
        .map(|err| format!("L{}: {}", err.line, err.message))
        .collect::<Vec<_>>()
        .join("; ")
}

fn join_base_and_request_path(base_path: &str, req_path: &str) -> String {
    let req = if req_path.is_empty() { "/" } else { req_path };
    if base_path.is_empty() {
        return req.to_string();
    }
    if req == "/" {
        return base_path.to_string();
    }
    if let Some(query) = req.strip_prefix("/?") {
        return format!("{base_path}?{query}");
    }
    if req.starts_with('/') {
        format!("{base_path}{req}")
    } else {
        format!("{base_path}/{req}")
    }
}

fn match_rank(matcher: &ReverseMatch, in_host: &str, in_port: Option<u16>) -> Option<(u8, usize)> {
    match matcher {
        ReverseMatch::Exact { host, port } => {
            if host != in_host {
                return None;
            }
            match port {
                Some(p) if Some(*p) == in_port => Some((4, host.len())),
                Some(_) => None,
                None => Some((3, host.len())),
            }
        }
        ReverseMatch::Wildcard { suffix, port } => {
            if in_host.len() <= suffix.len() + 1 {
                return None;
            }
            let dot_pos = in_host.len() - suffix.len() - 1;
            if in_host.as_bytes()[dot_pos] != b'.' || &in_host[dot_pos + 1..] != suffix.as_str() {
                return None;
            }
            match port {
                Some(p) if Some(*p) == in_port => Some((2, suffix.len())),
                Some(_) => None,
                None => Some((1, suffix.len())),
            }
        }
        ReverseMatch::Any => Some((0, 0)),
    }
}

/// Resolves an inbound HTTP request's `Host` and path against configured reverse routes.
/// Precedence: exact host+port > exact host > longest wildcard+port > longest wildcard > `*`.
pub fn resolve_reverse_target(
    routes: &[ReverseRoute],
    raw_host: &str,
    req_path: &str,
) -> Option<ResolvedReverseTarget> {
    let parsed_host = parse_host_and_port(raw_host).ok();
    let in_host = parsed_host.as_ref().map(|(h, _)| h.as_str()).unwrap_or("");
    let in_port = parsed_host.as_ref().and_then(|(_, p)| *p);

    let mut best: Option<((u8, usize, usize), &ReverseRoute)> = None;
    for (idx, route) in routes.iter().enumerate() {
        let Some((tier, specificity)) = match_rank(&route.matcher, in_host, in_port) else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some(((best_tier, best_spec, _), _)) => (tier, specificity) > (*best_tier, *best_spec),
        };
        if replace {
            best = Some(((tier, specificity, idx), route));
        }
    }

    let (_, route) = best?;
    let path = join_base_and_request_path(&route.base_path, req_path);
    let preserve_active = route.preserve_host && !in_host.is_empty();
    let (flow_host, flow_port, host_header, dial_override) = if preserve_active {
        (
            in_host.to_string(),
            in_port.unwrap_or_else(|| default_port(route.scheme)),
            raw_host.trim().to_string(),
            Some((route.upstream_host.clone(), route.upstream_port)),
        )
    } else {
        (
            route.upstream_host.clone(),
            route.upstream_port,
            format_authority(&route.upstream_host, route.upstream_port, route.scheme),
            None,
        )
    };
    Some(ResolvedReverseTarget {
        scheme: route.scheme,
        flow_host,
        flow_port,
        host_header,
        dial_host: route.upstream_host.clone(),
        dial_port: route.upstream_port,
        dial_override,
        path,
        preserve_host: preserve_active,
    })
}

/// Splits semicolon- or newline-separated environment route strings (`ZNIFF_REVERSE`).
pub fn split_env_reverse_entries(raw: &str) -> Vec<String> {
    raw.split(['\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(str::to_string)
        .collect()
}

pub fn join_reverse_entries(entries: &[String]) -> String {
    entries
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_supports_bare_arrow_equals_space_and_comments() {
        let text = "\
# comment line
https://default.vicanso.dev
vicanso.dev -> https://origin.vicanso.dev/api/
api.vicanso.dev=http://127.0.0.1:9000 preserve-host
*.vicanso.dev https://cdn.vicanso.dev:8443 keep-host
";
        let res = parse_reverse_routes(text);
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.routes.len(), 4);
        assert_eq!(res.routes[0].matcher, ReverseMatch::Any);
        assert_eq!(res.routes[0].upstream_host, "default.vicanso.dev");
        assert_eq!(res.routes[0].upstream_port, 443);
        assert_eq!(res.routes[1].base_path, "/api");
        assert!(res.routes[2].preserve_host);
        assert_eq!(res.routes[3].upstream_port, 8443);
        assert!(res.routes[3].preserve_host);
    }

    #[test]
    fn parse_rejects_invalid_routes_with_line_numbers() {
        let text = "\
vicanso.dev -> ftp://bad.vicanso.dev
api.vicanso.dev -> https://origin.vicanso.dev?x=1
sub.*.vicanso.dev -> https://origin.vicanso.dev
vicanso.dev -> https://origin.vicanso.dev bogus-flag
";
        let res = parse_reverse_routes(text);
        assert_eq!(res.routes.len(), 0);
        assert_eq!(res.errors.len(), 4);
        assert_eq!(res.errors[0].line, 1);
        assert_eq!(res.errors[1].line, 2);
        assert_eq!(res.errors[2].line, 3);
        assert_eq!(res.errors[3].line, 4);
    }

    #[test]
    fn resolve_precedence_prefers_exact_port_then_exact_then_longest_wildcard_then_any() {
        let res = parse_reverse_routes(
            "\
* -> https://fallback.vicanso.dev
*.vicanso.dev -> https://wild.vicanso.dev
*.sub.vicanso.dev -> https://deep-wild.vicanso.dev
api.vicanso.dev -> https://exact.vicanso.dev
api.vicanso.dev:8443 -> https://exact-port.vicanso.dev:9443
",
        );
        assert!(res.errors.is_empty());

        let exact_port = resolve_reverse_target(&res.routes, "api.vicanso.dev:8443", "/").unwrap();
        assert_eq!(exact_port.dial_host, "exact-port.vicanso.dev");
        assert_eq!(exact_port.dial_port, 9443);

        let exact = resolve_reverse_target(&res.routes, "API.VICANSO.DEV", "/v1").unwrap();
        assert_eq!(exact.dial_host, "exact.vicanso.dev");

        let deep = resolve_reverse_target(&res.routes, "a.sub.vicanso.dev", "/").unwrap();
        assert_eq!(deep.dial_host, "deep-wild.vicanso.dev");

        let wild = resolve_reverse_target(&res.routes, "edge.vicanso.dev", "/").unwrap();
        assert_eq!(wild.dial_host, "wild.vicanso.dev");

        // Bare apex domain does not match `*.vicanso.dev`, so it falls through to `*`.
        let apex = resolve_reverse_target(&res.routes, "vicanso.dev", "/").unwrap();
        assert_eq!(apex.dial_host, "fallback.vicanso.dev");
    }

    #[test]
    fn resolve_preserve_host_and_base_path_joining() {
        let res =
            parse_reverse_routes("api.vicanso.dev -> https://10.0.0.8:8443/gw/ preserve-host");
        assert!(res.errors.is_empty());

        let root = resolve_reverse_target(&res.routes, "api.vicanso.dev", "/").unwrap();
        assert_eq!(root.path, "/gw");
        assert_eq!(root.flow_host, "api.vicanso.dev");
        assert_eq!(root.flow_port, 443);
        assert_eq!(root.host_header, "api.vicanso.dev");
        assert_eq!(root.dial_override, Some(("10.0.0.8".to_string(), 8443)));

        let query = resolve_reverse_target(&res.routes, "api.vicanso.dev", "/?k=1").unwrap();
        assert_eq!(query.path, "/gw?k=1");

        let nested = resolve_reverse_target(&res.routes, "api.vicanso.dev", "/v1/me?x=2").unwrap();
        assert_eq!(nested.path, "/gw/v1/me?x=2");
    }

    #[test]
    fn config_default_and_env_splitting_behave_cleanly() {
        let cfg = ReverseProxyConfig::default();
        assert!(cfg.is_default());
        assert_eq!(cfg.port, 8880);
        assert_eq!(
            split_env_reverse_entries(
                "vicanso.dev -> http://127.0.0.1:8081; # skip\n https://api.vicanso.dev"
            ),
            vec![
                "vicanso.dev -> http://127.0.0.1:8081".to_string(),
                "https://api.vicanso.dev".to_string(),
            ]
        );
    }
}
