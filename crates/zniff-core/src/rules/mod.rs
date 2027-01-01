//! Map Local, Map Remote, breakpoints, and non-terminal tweaks.
//!
//! One rule per line. The first matching terminal rule wins. `delay`,
//! `header`, and `cors` do not consume the match: every matching one applies,
//! including lines after the terminal rule.
//!
//! ```text
//! map-local example.com/api ./body.json status=429 delay=2000ms
//! map-remote example.com/api https://other.test/v1
//! break example.com/pay
//! break-res example.com/pay
//! delay example.com/api 2000ms
//! header example.com/api res set X-Debug 1
//! header example.com/api req del Cookie
//! cors example.com
//! replace example.com/api res hello -> hi there
//! resolve example.com 10.0.0.8
//! resolve example.com 127.0.0.1:8443
//! ```
//!
//! `replace` changes UTF-8 text. `res` changes the response body. `req`
//! changes the request target (`/path?query`) and the request body.
//! `from` is one token. `to` may contain spaces. It is not a terminal rule.
//! A request-target replacement that does not still start with `/` is ignored.
//!
//! `delay` is capped at 30s. A response break buffers at most 1 MB.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

mod eval;
mod matcher;
mod parse;
mod parse_tokens;
mod quick;

#[cfg(test)]
#[path = "../rules_tests/mod.rs"]
mod tests;

use std::path::PathBuf;
use std::time::Duration;

pub use crate::rules_cond::{BreakCondition, ReqCond, ReqMatchCtx};

pub use eval::{
    apply_header_ops, apply_json_ops, apply_query_ops, apply_replaces, apply_ws_replace,
    cors_pairs, effect_with_ops, effect_with_req, ensure_cors, hit_details_with_ops,
    hit_details_with_req, replace_target, without_breaks,
};
#[cfg(test)]
pub use eval::{
    effect, first_match, hit_summary, hit_summary_with_ops, hit_summary_with_req,
    without_break_labels,
};
pub use matcher::{
    MapLocalError, combine_rule_pattern, host_matches, map_remote_path, matched_route_suffix,
    op_matches, path_matches, request_pattern, resolve_map_local_target, split_pattern,
};
pub use parse::{invalid_rule_lines, parse_rules, parse_single_rule};
pub use parse_tokens::{
    THROTTLE_MAX_BPS, THROTTLE_MIN_BPS, UpstreamUrlSpec, parse_bandwidth_bps, parse_hook_target,
    parse_loopback_hook_url, parse_loopback_watch_webhook_url, parse_throttle_tokens,
    parse_upstream_target, parse_upstream_url_spec, quote_rule_token,
};
pub(crate) use parse_tokens::{
    has_subsequent_closing_quote, is_windows_path_start, next_rule_token,
};
pub use quick::{
    QuickRule, QuickRuleExtra, append_break_line, append_map_local_line, append_quick_rule,
    append_quick_rule_with_cond, append_quick_rule_with_op, append_replace_line,
    append_replay_har_line,
};

pub const DELAY_CAP: Duration = Duration::from_secs(30);

/// Destination override for a per-host/path `upstream` routing rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamTarget {
    /// Bypass any configured global `upstream_proxy` and connect directly to origin.
    Direct,
    /// Route matching traffic through an explicit `http://`, `https://`, `socks5://`, or `socks5h://` proxy URL.
    Proxy(String),
}

impl UpstreamTarget {
    /// Returns the canonical rule-line token for this target (`"direct"` or the proxy URL).
    pub fn as_str(&self) -> &str {
        match self {
            Self::Direct => "direct",
            Self::Proxy(url) => url.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    MapLocal {
        host: String,
        path_prefix: String,
        file: Option<PathBuf>,
        status: Option<u16>,
        delay: Duration,
        cond: ReqCond,
        fallback: bool,
    },
    MapRemote {
        host: String,
        path_prefix: String,
        url: String,
        cond: ReqCond,
    },
    /// Offline HAR server-replay terminal rule (`replay-har <host[/path]> "<file.har>" [fallback]`).
    ReplayHar {
        host: String,
        path_prefix: String,
        file: PathBuf,
        cond: ReqCond,
        fallback: bool,
    },
    Break {
        host: String,
        path_prefix: String,
        cond: ReqCond,
    },
    BreakResponse {
        host: String,
        path_prefix: String,
        req_cond: ReqCond,
        cond: BreakCondition,
    },
    Delay {
        host: String,
        path_prefix: String,
        response: bool,
        delay: Duration,
        cond: ReqCond,
    },
    Header {
        host: String,
        path_prefix: String,
        response: bool,
        remove: bool,
        name: String,
        value: String,
        cond: ReqCond,
    },
    Query {
        host: String,
        path_prefix: String,
        remove: bool,
        name: String,
        value: String,
        cond: ReqCond,
    },
    Cors {
        host: String,
        path_prefix: String,
    },
    /// Substitute text in the request or response body. Not a terminal rule.
    Replace {
        host: String,
        path_prefix: String,
        response: bool,
        from: String,
        to: String,
        cond: ReqCond,
    },
    /// Set or remove a JSON property/element by JSON Pointer (`/a/b/0`) or dot/bracket path (`a.b[0]`).
    Json {
        host: String,
        path_prefix: String,
        response: bool,
        remove: bool,
        json_path: String,
        value: serde_json::Value,
        cond: ReqCond,
    },
    /// Bandwidth limit in bytes per second for download (`down_bps`) and/or upload (`up_bps`).
    Throttle {
        host: String,
        path_prefix: String,
        down_bps: Option<u64>,
        up_bps: Option<u64>,
    },
    /// Custom TLS certificate chain and private key for MITM handshakes on `host`.
    /// When `key_path` is `None`, `cert_path` is a combined PEM containing both
    /// certificate(s) and the private key.
    Cert {
        host: String,
        cert_path: PathBuf,
        key_path: Option<PathBuf>,
    },
    /// Client certificate chain and private key for upstream mutual TLS (mTLS) on `host`.
    ClientCert {
        host: String,
        cert_path: PathBuf,
        key_path: Option<PathBuf>,
    },
    /// Strips conditional request headers and sets `Cache-Control: no-cache, no-store, must-revalidate`
    /// on both request and response. Not a terminal rule.
    NoCache {
        host: String,
        path_prefix: String,
        cond: ReqCond,
    },
    /// Blocks the request either by immediately closing/resetting the connection (`drop_conn: true`)
    /// or returning a synthetic empty response with `status` (default `403`). Terminal rule.
    Block {
        host: String,
        path_prefix: String,
        drop_conn: bool,
        status: u16,
        cond: ReqCond,
    },
    /// Custom DNS / host resolution for `host`. Dials `(target_host, port.unwrap_or(orig_port))`
    /// over TCP while preserving original HTTP `Host`, TLS SNI, and certificate verification name.
    Resolve {
        host: String,
        target_host: String,
        port: Option<u16>,
    },
    /// Loopback HTTP webhook (`http://127.0.0.1:...`) that can mutate request/response metadata & body.
    Hook {
        host: String,
        path_prefix: String,
        target: HookTarget,
        phase: HookPhase,
        mode: HookMode,
        timeout: Duration,
        cond: ReqCond,
    },
    /// `.proto` schema mount rule (`proto <host[/path]> <schema_path> [req=<Msg>] [res=<Msg>]`)
    /// for read-only Protobuf/gRPC detail decoding.
    Proto {
        host: String,
        path_prefix: String,
        schema_path: PathBuf,
        req_type: Option<String>,
        res_type: Option<String>,
    },
    /// Route matching traffic through a specific upstream proxy URL or bypass global upstream via `direct`.
    Upstream {
        host: String,
        path_prefix: String,
        target: UpstreamTarget,
        cond: ReqCond,
    },
    /// Substitute matching UTF-8 text inside live WebSocket text (`0x1`) frames.
    WsReplace {
        host: String,
        path_prefix: String,
        direction: WsDirection,
        from: String,
        to: String,
    },
}

/// Direction filter for [`Rule::WsReplace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsDirection {
    Req,
    Res,
    Both,
}

impl WsDirection {
    pub fn matches(self, dir: crate::session::Direction) -> bool {
        match self {
            Self::Req => dir == crate::session::Direction::Request,
            Self::Res => dir == crate::session::Direction::Response,
            Self::Both => true,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Req => "req",
            Self::Res => "res",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoSpec {
    pub schema_path: PathBuf,
    pub req_type: Option<String>,
    pub res_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HookMode {
    #[default]
    Mutate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPhase {
    Request,
    Response,
    Both,
}

impl HookPhase {
    pub fn runs_request(self) -> bool {
        matches!(self, Self::Request | Self::Both)
    }

    pub fn runs_response(self) -> bool {
        matches!(self, Self::Response | Self::Both)
    }
}

/// Target endpoint for a `webhook` rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookTarget {
    Http(String),
}

impl HookTarget {
    /// Human-readable representation used by quick-rule editors and comments.
    pub fn display_target(&self) -> String {
        match self {
            Self::Http(url) => url.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSpec {
    pub target: HookTarget,
    pub phase: HookPhase,
    pub mode: HookMode,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderOp {
    Set { name: String, value: String },
    Remove { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryOp {
    Set { name: String, value: String },
    Remove { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonOp {
    Set {
        path: String,
        value: serde_json::Value,
    },
    Remove {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    MapLocal {
        path_prefix: String,
        file: Option<PathBuf>,
        status: u16,
        fallback: bool,
    },
    MapRemote {
        url: String,
        path_prefix: String,
    },
    ReplayHar {
        path_prefix: String,
        file: PathBuf,
        fallback: bool,
    },
    BreakRequest(BreakCondition),
    BreakResponse(BreakCondition),
    Block {
        drop_conn: bool,
        status: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    pub delay: Duration,
    /// Optional post-origin delay applied after receiving the upstream response
    /// and before delivering it to the client (`delay <pattern> res <dur>`).
    pub response_delay: Duration,
    pub throttle_down_bps: Option<u64>,
    pub throttle_up_bps: Option<u64>,
    pub request_headers: Vec<HeaderOp>,
    pub response_headers: Vec<HeaderOp>,
    pub query_ops: Vec<QueryOp>,
    pub cors: bool,
    pub action: Option<Action>,
    /// `(from, to)` applied in order to a UTF-8 body that fits in one flow.
    pub request_replaces: Vec<(String, String)>,
    pub response_replaces: Vec<(String, String)>,
    /// Structured JSON path set/remove operations applied to JSON request/response bodies.
    pub request_json_ops: Vec<JsonOp>,
    pub response_json_ops: Vec<JsonOp>,
    /// Local loopback webhook hooks applied during request and/or response forwarding.
    pub hooks: Vec<HookSpec>,
}

impl Default for Effect {
    fn default() -> Self {
        Self {
            delay: Duration::ZERO,
            response_delay: Duration::ZERO,
            throttle_down_bps: None,
            throttle_up_bps: None,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            query_ops: Vec::new(),
            cors: false,
            action: None,
            request_replaces: Vec::new(),
            response_replaces: Vec::new(),
            request_json_ops: Vec::new(),
            response_json_ops: Vec::new(),
            hooks: Vec::new(),
        }
    }
}

impl Rule {
    #[cfg(test)]
    pub fn matches(&self, host: &str, path: &str) -> bool {
        self.matches_with_ops(host, path, &[])
    }

    /// Returns `true` when `host` and `path` match the rule's target location
    /// before checking any request conditions (`op=`, `header=`, `body=`).
    pub fn matches_location(&self, host: &str, path: &str) -> bool {
        let (rule_host, prefix) = self.target();
        host_matches(rule_host, host) && path_matches(prefix, path)
    }

    pub fn matches_with_ops(&self, host: &str, path: &str, ops: &[String]) -> bool {
        self.matches_request(&ReqMatchCtx::from_ops(host, path, ops))
    }

    /// Returns `true` when `ctx` matches both the rule's `(host, path)` location
    /// and any request-side condition (`op=`, `header=`, `body=`).
    pub fn matches_request(&self, ctx: &ReqMatchCtx<'_>) -> bool {
        self.matches_location(ctx.host, ctx.path) && self.req_cond().is_none_or(|c| c.matches(ctx))
    }

    /// Returns the request-side matching condition attached to this rule, if any.
    pub fn req_cond(&self) -> Option<&ReqCond> {
        match self {
            Self::MapLocal { cond, .. }
            | Self::ReplayHar { cond, .. }
            | Self::MapRemote { cond, .. }
            | Self::Break { cond, .. }
            | Self::BreakResponse { req_cond: cond, .. }
            | Self::Delay { cond, .. }
            | Self::Header { cond, .. }
            | Self::Query { cond, .. }
            | Self::Replace { cond, .. }
            | Self::Json { cond, .. }
            | Self::NoCache { cond, .. }
            | Self::Block { cond, .. }
            | Self::Hook { cond, .. }
            | Self::Upstream { cond, .. } => Some(cond),
            _ => None,
        }
    }

    pub fn op(&self) -> Option<&str> {
        self.req_cond().and_then(|c| c.op.as_deref())
    }

    fn target(&self) -> (&str, &str) {
        match self {
            Self::MapLocal {
                host, path_prefix, ..
            }
            | Self::ReplayHar {
                host, path_prefix, ..
            }
            | Self::MapRemote {
                host, path_prefix, ..
            }
            | Self::Break {
                host, path_prefix, ..
            }
            | Self::BreakResponse {
                host, path_prefix, ..
            }
            | Self::Delay {
                host, path_prefix, ..
            }
            | Self::Header {
                host, path_prefix, ..
            }
            | Self::Query {
                host, path_prefix, ..
            }
            | Self::Cors {
                host, path_prefix, ..
            }
            | Self::Replace {
                host, path_prefix, ..
            }
            | Self::Json {
                host, path_prefix, ..
            }
            | Self::Throttle {
                host, path_prefix, ..
            }
            | Self::NoCache {
                host, path_prefix, ..
            }
            | Self::Block {
                host, path_prefix, ..
            }
            | Self::Hook {
                host, path_prefix, ..
            }
            | Self::Proto {
                host, path_prefix, ..
            }
            | Self::Upstream {
                host, path_prefix, ..
            }
            | Self::WsReplace {
                host, path_prefix, ..
            } => (host, path_prefix),
            Self::Cert { host, .. }
            | Self::ClientCert { host, .. }
            | Self::Resolve { host, .. } => (host, "/"),
        }
    }
}

/// First matching `cert` rule for `host`, returning `(cert_path, key_path)`.
pub fn custom_cert(rules: &[Rule], host: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    rules.iter().find_map(|rule| match rule {
        Rule::Cert {
            host: rule_host,
            cert_path,
            key_path,
        } if host_matches(rule_host, host) => Some((cert_path.clone(), key_path.clone())),
        _ => None,
    })
}

/// First matching `client-cert` rule for `host`, returning `(cert_path, key_path)`.
pub fn custom_client_cert(rules: &[Rule], host: &str) -> Option<(PathBuf, Option<PathBuf>)> {
    rules.iter().find_map(|rule| match rule {
        Rule::ClientCert {
            host: rule_host,
            cert_path,
            key_path,
        } if host_matches(rule_host, host) => Some((cert_path.clone(), key_path.clone())),
        _ => None,
    })
}

/// First matching `resolve` rule for `host`, returning `(target_host, port)`.
pub fn custom_resolve(rules: &[Rule], host: &str) -> Option<(String, Option<u16>)> {
    rules.iter().find_map(|rule| match rule {
        Rule::Resolve {
            host: rule_host,
            target_host,
            port,
        } if host_matches(rule_host, host) => Some((target_host.clone(), *port)),
        _ => None,
    })
}

/// Combines workspace `rules` (highest precedence) with all enabled rule groups.
pub fn combine_effective_rules_text(
    groups: &[crate::config::RuleGroup],
    workspace_rules: &str,
) -> String {
    let mut parts = Vec::new();
    let ws = workspace_rules.trim();
    if !ws.is_empty() {
        parts.push(ws.to_string());
    }
    for group in groups {
        if group.enabled {
            let text = group.rules.trim();
            if !text.is_empty() {
                parts.push(text.to_string());
            }
        }
    }
    parts.join("\n")
}

/// Returns true when at least one rule matching `(host, path)` by host and path
/// also carries a GraphQL `op=<name>` condition.
pub fn has_op_rules(rules: &[Rule], host: &str, path: &str) -> bool {
    rules
        .iter()
        .any(|rule| rule.op().is_some() && rule.matches_location(host, path))
}

/// Returns true when at least one `break` rule matching `(host, path)` requires inspecting
/// the request body (`body=<substr>` or `req-body=<substr>`).
pub fn has_request_body_break(rules: &[Rule], host: &str, path: &str) -> bool {
    rules.iter().any(|rule| {
        matches!(rule, Rule::Break { cond, .. } if cond.needs_body())
            && rule.matches_location(host, path)
    })
}

/// Returns true when at least one rule matching `(host, path)` requires buffering
/// the decoded request body for `body=` / `req-body=` matching.
pub fn has_request_body_cond(rules: &[Rule], host: &str, path: &str) -> bool {
    rules.iter().any(|rule| {
        rule.req_cond().is_some_and(ReqCond::needs_body) && rule.matches_location(host, path)
    })
}

/// Returns true when at least one mutating `webhook` rule matching `(host, path)` runs on requests.
pub fn has_request_hooks(rules: &[Rule], host: &str, path: &str) -> bool {
    rules.iter().any(|rule| {
        matches!(
            rule,
            Rule::Hook {
                phase,
                mode: HookMode::Mutate,
                ..
            } if phase.runs_request()
        ) && rule.matches_location(host, path)
    })
}

/// Returns `.proto` schema mount specs matching `(host, path)` for detail decoding.
pub fn proto_specs(rules: &[Rule], host: &str, path: &str) -> Vec<ProtoSpec> {
    let mut out = Vec::new();
    for rule in rules {
        if let Rule::Proto {
            schema_path,
            req_type,
            res_type,
            ..
        } = rule
            && rule.matches_location(host, path)
        {
            out.push(ProtoSpec {
                schema_path: schema_path.clone(),
                req_type: req_type.clone(),
                res_type: res_type.clone(),
            });
        }
    }
    out
}

/// A parsed [`Rule`] paired with its source buffer (`group_name`) and 1-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributedRule {
    pub group_name: Option<String>,
    pub line_no: usize,
    pub rule: Rule,
}

/// Parses workspace rules (highest precedence) followed by all enabled rule groups,
/// preserving exact 1-based line numbers within each source buffer.
pub fn parse_rules_attributed(
    groups: &[crate::config::RuleGroup],
    workspace_rules: &str,
) -> Vec<AttributedRule> {
    let mut out = Vec::new();
    for (idx, line) in workspace_rules.lines().enumerate() {
        if let Some(rule) = parse_single_rule(line) {
            out.push(AttributedRule {
                group_name: None,
                line_no: idx + 1,
                rule,
            });
        }
    }
    for group in groups {
        if !group.enabled {
            continue;
        }
        for (idx, line) in group.rules.lines().enumerate() {
            if let Some(rule) = parse_single_rule(line) {
                out.push(AttributedRule {
                    group_name: Some(group.name.clone()),
                    line_no: idx + 1,
                    rule,
                });
            }
        }
    }
    out
}

/// Result of offline dry-run evaluation of a rule text against session flows (B3).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DryRunSummary {
    /// Number of valid parsed rules in the evaluated text.
    pub rule_count: usize,
    /// Total session flows inspected.
    pub total_flows: usize,
    /// Number of distinct flows matched by at least one rule.
    pub matched_flows: usize,
    /// Up to 3 sample matched flow targets (`host/path`) for preview tooltips.
    pub sample_targets: Vec<String>,
}

/// Evaluates `rules_text` offline against `flows` without mutating any state.
pub fn dry_run_rules<'a>(
    rules_text: &str,
    flows: impl IntoIterator<Item = &'a crate::session::Flow>,
) -> DryRunSummary {
    let rules = parse_rules(rules_text);
    let mut summary = DryRunSummary {
        rule_count: rules.len(),
        ..Default::default()
    };
    if rules.is_empty() {
        return summary;
    }
    let needs_ops = rules
        .iter()
        .any(|rule| rule.req_cond().is_some_and(ReqCond::needs_op));
    for flow in flows {
        summary.total_flows += 1;
        let ops = if needs_ops && has_op_rules(&rules, &flow.host, &flow.path) {
            crate::present::graphql_operations(&flow.path, &flow.request_body)
        } else {
            Vec::new()
        };
        let ctx = ReqMatchCtx {
            host: &flow.host,
            path: &flow.path,
            headers: &flow.request_headers,
            body: Some(&flow.request_body),
            ops: &ops,
        };
        let matched = rules.iter().any(|rule| rule.matches_request(&ctx));
        if matched {
            summary.matched_flows += 1;
            if summary.sample_targets.len() < 3 {
                summary
                    .sample_targets
                    .push(format!("{}{}", flow.host, flow.path));
            }
        }
    }
    summary
}

/// First matching `upstream` rule for `(host, path)`.
pub fn custom_upstream(rules: &[Rule], host: &str, path: &str) -> Option<UpstreamTarget> {
    let ctx = ReqMatchCtx::from_ops(host, path, &[]);
    custom_upstream_with_req(rules, &ctx)
}

/// First matching `upstream` rule for request context `ctx`.
pub fn custom_upstream_with_req(rules: &[Rule], ctx: &ReqMatchCtx<'_>) -> Option<UpstreamTarget> {
    rules.iter().find_map(|rule| match rule {
        Rule::Upstream { target, .. } if rule.matches_request(ctx) => Some(target.clone()),
        _ => None,
    })
}

/// Finds the first matching `upstream` rule for `(host, path)` with its source attribution.
pub fn matching_upstream_hit(
    rules: &[AttributedRule],
    host: &str,
    path: &str,
) -> Option<crate::session::RuleHit> {
    let ctx = ReqMatchCtx::from_ops(host, path, &[]);
    rules.iter().find_map(|entry| {
        if let Rule::Upstream { .. } = &entry.rule
            && entry.rule.matches_request(&ctx)
        {
            Some(crate::session::RuleHit {
                group_name: entry.group_name.clone(),
                line_no: entry.line_no,
                verb: "upstream".to_string(),
            })
        } else {
            None
        }
    })
}

/// Finds the first matching `resolve` rule for `host` with its source attribution.
pub fn matching_resolve_hit(
    rules: &[AttributedRule],
    host: &str,
) -> Option<crate::session::RuleHit> {
    rules.iter().find_map(|entry| {
        if let Rule::Resolve { host: pat, .. } = &entry.rule
            && host_matches(pat, host)
        {
            Some(crate::session::RuleHit {
                group_name: entry.group_name.clone(),
                line_no: entry.line_no,
                verb: "resolve".to_string(),
            })
        } else {
            None
        }
    })
}
