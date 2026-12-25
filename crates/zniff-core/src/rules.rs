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

use std::path::PathBuf;
use std::time::Duration;

pub use crate::rules_cond::{BreakCondition, ReqCond, ReqMatchCtx};
use crate::rules_cond::{
    parse_header_cond_opt, parse_op_opt, parse_req_cond_tokens, split_trailing_req_cond,
    try_apply_req_cond_token,
};

pub const DELAY_CAP: Duration = Duration::from_secs(30);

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
            | Self::Hook { cond, .. } => Some(cond),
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

pub fn parse_single_rule(line: &str) -> Option<Rule> {
    let clean = strip_rule_comment(line).trim();
    if clean.is_empty() {
        None
    } else {
        parse_line(clean)
    }
}

pub fn parse_rules(text: &str) -> Vec<Rule> {
    text.lines().filter_map(parse_single_rule).collect()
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

fn rule_verb_and_terminal(rule: &Rule) -> Option<(&'static str, bool)> {
    match rule {
        Rule::MapLocal { .. } => Some(("map-local", true)),
        Rule::MapRemote { .. } => Some(("map-remote", true)),
        Rule::Break { .. } => Some(("break", true)),
        Rule::BreakResponse { .. } => Some(("break-res", true)),
        Rule::Delay { .. } => Some(("delay", false)),
        Rule::Throttle { .. } => Some(("throttle", false)),
        Rule::Cert { .. } => Some(("cert", false)),
        Rule::ClientCert { .. } => Some(("client-cert", false)),
        Rule::Header { .. } => Some(("header", false)),
        Rule::Query { .. } => Some(("query", false)),
        Rule::Cors { .. } => Some(("cors", false)),
        Rule::Replace { .. } => Some(("replace", false)),
        Rule::Json { .. } => Some(("json", false)),
        Rule::NoCache { .. } => Some(("no-cache", false)),
        Rule::Block { .. } => Some(("block", true)),
        Rule::Resolve { .. } => Some(("resolve", false)),
        Rule::Proto { .. } => None,
        Rule::Hook { .. } => Some(("webhook", false)),
    }
}

/// Computes both the legacy space-joined verb summary and the attributed [`crate::session::RuleHit`]
/// list (capped at [`crate::session::MAX_RULE_HITS`]) in rule order.
pub fn hit_details_with_ops(
    rules: &[AttributedRule],
    host: &str,
    path: &str,
    ops: &[String],
    include_breaks: bool,
) -> (String, Vec<crate::session::RuleHit>) {
    hit_details_with_req(
        rules,
        &ReqMatchCtx::from_ops(host, path, ops),
        include_breaks,
    )
}

/// Computes both the legacy space-joined verb summary and the attributed [`crate::session::RuleHit`]
/// list (capped at [`crate::session::MAX_RULE_HITS`]) for a full [`ReqMatchCtx`].
pub fn hit_details_with_req(
    rules: &[AttributedRule],
    ctx: &ReqMatchCtx<'_>,
    include_breaks: bool,
) -> (String, Vec<crate::session::RuleHit>) {
    let mut labels: Vec<&'static str> = Vec::new();
    let mut hits: Vec<crate::session::RuleHit> = Vec::new();
    let mut took_terminal = false;
    for entry in rules {
        if !entry.rule.matches_request(ctx) {
            continue;
        }
        let Some((label, terminal)) = rule_verb_and_terminal(&entry.rule) else {
            continue;
        };
        if terminal {
            if took_terminal {
                continue;
            }
            took_terminal = true;
        }
        if !include_breaks && (label == "break" || label == "break-res") {
            continue;
        }
        if !labels.contains(&label) {
            labels.push(label);
        }
        if hits.len() < crate::session::MAX_RULE_HITS {
            hits.push(crate::session::RuleHit {
                group_name: entry.group_name.clone(),
                line_no: entry.line_no,
                verb: label.to_string(),
            });
        }
    }
    (labels.join(" "), hits)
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

/// Labels of the rules that actually apply, in text order. The first terminal
/// rule stops later terminal rules. Modifiers still count after it.
#[cfg(test)]
pub fn hit_summary(rules: &[Rule], host: &str, path: &str) -> String {
    hit_summary_with_ops(rules, host, path, &[])
}

#[cfg(test)]
pub fn hit_summary_with_ops(rules: &[Rule], host: &str, path: &str, ops: &[String]) -> String {
    hit_summary_with_req(rules, &ReqMatchCtx::from_ops(host, path, ops))
}

#[cfg(test)]
pub fn hit_summary_with_req(rules: &[Rule], ctx: &ReqMatchCtx<'_>) -> String {
    let mut labels = Vec::new();
    let mut took_terminal = false;
    for rule in rules {
        if !rule.matches_request(ctx) {
            continue;
        }
        let Some((label, terminal)) = rule_verb_and_terminal(rule) else {
            continue;
        };
        if terminal {
            if took_terminal {
                continue;
            }
            took_terminal = true;
        }
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels.join(" ")
}

/// Drops a request or response pause. Delay, headers, CORS, replace, and map stay.
pub fn without_breaks(mut effect: Effect) -> Effect {
    if matches!(
        effect.action,
        Some(Action::BreakRequest(_) | Action::BreakResponse(_))
    ) {
        effect.action = None;
    }
    effect
}

/// `hit_summary` with the pause labels removed.
#[cfg(test)]
pub fn without_break_labels(summary: &str) -> String {
    summary
        .split_whitespace()
        .filter(|label| *label != "break" && *label != "break-res")
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
pub fn first_match<'a>(rules: &'a [Rule], host: &str, path: &str) -> Option<&'a Rule> {
    rules.iter().find(|rule| rule.matches(host, path))
}

/// Modifiers accumulate. The first matching terminal rule is the action.
#[cfg(test)]
pub fn effect(rules: &[Rule], host: &str, path: &str) -> Effect {
    effect_with_ops(rules, host, path, &[])
}

pub fn effect_with_ops(rules: &[Rule], host: &str, path: &str, ops: &[String]) -> Effect {
    effect_with_req(rules, &ReqMatchCtx::from_ops(host, path, ops))
}

/// Evaluates all matching rules for `ctx` and accumulates their modifiers and first terminal action.
pub fn effect_with_req(rules: &[Rule], ctx: &ReqMatchCtx<'_>) -> Effect {
    let mut effect = Effect::default();
    for rule in rules {
        if !rule.matches_request(ctx) {
            continue;
        }
        match rule {
            Rule::Delay {
                response, delay, ..
            } => {
                if *response {
                    effect.response_delay = cap_delay(effect.response_delay.saturating_add(*delay));
                } else {
                    effect.delay = cap_delay(effect.delay.saturating_add(*delay));
                }
            }
            Rule::Throttle {
                down_bps, up_bps, ..
            } => {
                if let Some(down) = down_bps {
                    effect.throttle_down_bps =
                        Some(effect.throttle_down_bps.map_or(*down, |cur| cur.min(*down)));
                }
                if let Some(up) = up_bps {
                    effect.throttle_up_bps =
                        Some(effect.throttle_up_bps.map_or(*up, |cur| cur.min(*up)));
                }
            }
            Rule::Header {
                response,
                remove,
                name,
                value,
                ..
            } => {
                let op = if *remove {
                    HeaderOp::Remove { name: name.clone() }
                } else {
                    HeaderOp::Set {
                        name: name.clone(),
                        value: value.clone(),
                    }
                };
                if *response {
                    effect.response_headers.push(op);
                } else {
                    effect.request_headers.push(op);
                }
            }
            Rule::Query {
                remove,
                name,
                value,
                ..
            } => {
                let op = if *remove {
                    QueryOp::Remove { name: name.clone() }
                } else {
                    QueryOp::Set {
                        name: name.clone(),
                        value: value.clone(),
                    }
                };
                effect.query_ops.push(op);
            }
            Rule::Cors { .. } => effect.cors = true,
            Rule::NoCache { .. } => {
                effect.request_headers.push(HeaderOp::Remove {
                    name: "If-Modified-Since".to_string(),
                });
                effect.request_headers.push(HeaderOp::Remove {
                    name: "If-None-Match".to_string(),
                });
                effect.request_headers.push(HeaderOp::Set {
                    name: "Cache-Control".to_string(),
                    value: "no-cache, no-store, must-revalidate".to_string(),
                });
                effect.request_headers.push(HeaderOp::Set {
                    name: "Pragma".to_string(),
                    value: "no-cache".to_string(),
                });
                effect.response_headers.push(HeaderOp::Remove {
                    name: "ETag".to_string(),
                });
                effect.response_headers.push(HeaderOp::Remove {
                    name: "Last-Modified".to_string(),
                });
                effect.response_headers.push(HeaderOp::Set {
                    name: "Cache-Control".to_string(),
                    value: "no-cache, no-store, must-revalidate".to_string(),
                });
                effect.response_headers.push(HeaderOp::Set {
                    name: "Pragma".to_string(),
                    value: "no-cache".to_string(),
                });
                effect.response_headers.push(HeaderOp::Set {
                    name: "Expires".to_string(),
                    value: "0".to_string(),
                });
            }
            Rule::Replace {
                response, from, to, ..
            } => {
                let pair = (from.clone(), to.clone());
                if *response {
                    effect.response_replaces.push(pair);
                } else {
                    effect.request_replaces.push(pair);
                }
            }
            Rule::Json {
                response,
                remove,
                json_path,
                value,
                ..
            } => {
                let op = if *remove {
                    JsonOp::Remove {
                        path: json_path.clone(),
                    }
                } else {
                    JsonOp::Set {
                        path: json_path.clone(),
                        value: value.clone(),
                    }
                };
                if *response {
                    effect.response_json_ops.push(op);
                } else {
                    effect.request_json_ops.push(op);
                }
            }
            Rule::MapLocal {
                path_prefix,
                file,
                status,
                delay,
                fallback,
                ..
            } if effect.action.is_none() => {
                effect.delay = cap_delay(effect.delay.saturating_add(*delay));
                effect.action = Some(Action::MapLocal {
                    path_prefix: path_prefix.clone(),
                    file: file.clone(),
                    status: status.unwrap_or(200),
                    fallback: *fallback,
                });
            }
            Rule::MapRemote {
                url, path_prefix, ..
            } if effect.action.is_none() => {
                effect.action = Some(Action::MapRemote {
                    url: url.clone(),
                    path_prefix: path_prefix.clone(),
                });
            }
            Rule::Break { cond, .. } if effect.action.is_none() => {
                effect.action = Some(Action::BreakRequest(cond.to_break_condition()));
            }
            Rule::BreakResponse { cond, .. } if effect.action.is_none() => {
                effect.action = Some(Action::BreakResponse(cond.clone()));
            }
            Rule::Block {
                drop_conn, status, ..
            } if effect.action.is_none() => {
                effect.action = Some(Action::Block {
                    drop_conn: *drop_conn,
                    status: *status,
                });
            }
            Rule::Hook {
                target,
                phase,
                mode: HookMode::Mutate,
                timeout,
                ..
            } => {
                effect.hooks.push(HookSpec {
                    target: target.clone(),
                    phase: *phase,
                    mode: HookMode::Mutate,
                    timeout: *timeout,
                });
            }
            _ => {}
        }
    }
    effect
}

pub fn apply_header_ops(headers: &mut Vec<(String, String)>, ops: &[HeaderOp]) {
    for op in ops {
        match op {
            HeaderOp::Remove { name } => {
                headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
            }
            HeaderOp::Set { name, value } => {
                headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
                headers.push((name.clone(), value.clone()));
            }
        }
    }
}

pub fn cors_pairs() -> Vec<(String, String)> {
    vec![
        ("Access-Control-Allow-Origin".into(), "*".into()),
        (
            "Access-Control-Allow-Methods".into(),
            "GET, POST, PUT, PATCH, DELETE, OPTIONS, HEAD".into(),
        ),
        ("Access-Control-Allow-Headers".into(), "*".into()),
        ("Access-Control-Max-Age".into(), "86400".into()),
    ]
}

pub fn ensure_cors(headers: &mut Vec<(String, String)>) {
    for (name, value) in cors_pairs() {
        if headers
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        headers.push((name, value));
    }
}

fn cap_delay(delay: Duration) -> Duration {
    if delay > DELAY_CAP { DELAY_CAP } else { delay }
}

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
fn strip_rule_comment(line: &str) -> &str {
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
fn unquote_optional(text: &str) -> Option<String> {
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

fn rule_tokens(line: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        let (token, next) = next_rule_token(rest)?;
        tokens.push(token);
        rest = next.trim_start();
    }
    Some(tokens)
}

fn parse_status_opt(text: &str) -> Option<u16> {
    let raw = text.trim().strip_prefix("status=").unwrap_or(text.trim());
    let code: u16 = raw.parse().ok()?;
    (100..600).contains(&code).then_some(code)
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

fn parse_resolve_target(tokens: &[String]) -> Option<(String, Option<u16>)> {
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

fn format_quick_break_line(pattern: &str, from: &str, to: &str, cond: &ReqCond) -> Option<String> {
    let mut merged = cond.clone();
    if let Some(op_str) = from
        .strip_prefix("op=")
        .or_else(|| from.strip_prefix("operation="))
    {
        let legacy = parse_op_opt(op_str)?;
        if merged.op.as_ref().is_some_and(|exp| exp != &legacy) {
            return None;
        }
        merged.op = Some(legacy);
    } else if !from.is_empty() {
        let parsed = parse_header_cond_opt(from)?;
        if merged.header.as_ref().is_some_and(|exp| exp != &parsed) {
            return None;
        }
        merged.header = Some(parsed);
    }
    if !to.is_empty() {
        if to.contains('\n') {
            return None;
        }
        if merged.body.as_deref().is_some_and(|exp| exp != to) {
            return None;
        }
        merged.body = Some(to.to_string());
    }
    let mut line = format!("break {pattern}");
    merged.push_rule_tokens(&mut line, false);
    Some(line)
}

fn format_quick_break_res_line(
    pattern: &str,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
    let mut resolved_req = cond.clone();
    let mut res_cond = BreakCondition::default();
    if let Some(op_str) = from
        .strip_prefix("op=")
        .or_else(|| from.strip_prefix("operation="))
    {
        let legacy = parse_op_opt(op_str)?;
        if resolved_req.op.as_ref().is_some_and(|exp| exp != &legacy) {
            return None;
        }
        resolved_req.op = Some(legacy);
    } else if !from.is_empty() {
        res_cond.header = Some(parse_header_cond_opt(from)?);
    }
    if !to.is_empty() {
        if to.contains('\n') {
            return None;
        }
        res_cond.body = Some(to.to_string());
    }
    let mut line = format!("break-res {pattern}");
    if res_cond.header.is_some() {
        line.push(' ');
        line.push_str(&quote_rule_token(&format!(
            "header={}",
            res_cond.format_header_spec()
        )));
    }
    if let Some(body) = &res_cond.body {
        line.push(' ');
        line.push_str(&quote_rule_token(&format!("body={body}")));
    }
    resolved_req.push_rule_tokens(&mut line, true);
    Some(line)
}

fn parse_map_local_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let tokens = rule_tokens(rest)?;
    let mut file: Option<PathBuf> = None;
    let mut status = None;
    let mut delay = Duration::ZERO;
    let mut cond = ReqCond::default();
    let mut fallback = false;
    for token in tokens {
        if let Some(code_str) = token.strip_prefix("status=") {
            status = Some(parse_status_opt(code_str)?);
        } else if let Some(delay_str) = token.strip_prefix("delay=") {
            delay = parse_delay(delay_str)?;
        } else if token.eq_ignore_ascii_case("fallback")
            || token.eq_ignore_ascii_case("fallback=true")
            || token.eq_ignore_ascii_case("fallback=1")
        {
            fallback = true;
        } else if token.eq_ignore_ascii_case("fallback=false")
            || token.eq_ignore_ascii_case("fallback=0")
        {
            fallback = false;
        } else {
            match try_apply_req_cond_token(&mut cond, &token, true) {
                Ok(true) => {}
                Ok(false) if file.is_none() && !token.is_empty() => {
                    file = Some(PathBuf::from(token));
                }
                _ => return None,
            }
        }
    }
    if (file.is_none() && status.is_none()) || (fallback && file.is_none()) {
        return None;
    }
    Some(Rule::MapLocal {
        host,
        path_prefix,
        file,
        status,
        delay,
        cond,
        fallback,
    })
}

fn parse_break_res_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let tokens = rule_tokens(rest)?;
    let mut req_cond = ReqCond::default();
    let mut cond = BreakCondition::default();
    for token in &tokens {
        match try_apply_req_cond_token(&mut req_cond, token, false) {
            Ok(true) => {}
            Ok(false) => {
                if let Some(hdr_str) = token.strip_prefix("header=") {
                    if cond.header.is_some() {
                        return None;
                    }
                    cond.header = Some(parse_header_cond_opt(hdr_str)?);
                } else {
                    let body_str = token.strip_prefix("body=")?;
                    if cond.body.is_some() || body_str.is_empty() {
                        return None;
                    }
                    cond.body = Some(body_str.to_string());
                }
            }
            Err(()) => return None,
        }
    }
    Some(Rule::BreakResponse {
        host,
        path_prefix,
        req_cond,
        cond,
    })
}

fn parse_delay_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let tokens = rule_tokens(rest)?;
    let mut response: Option<bool> = None;
    let mut delay = None;
    let mut cond = ReqCond::default();
    for tok in &tokens {
        match tok.as_str() {
            "req" | "request" if response.is_none() => response = Some(false),
            "res" | "response" if response.is_none() => response = Some(true),
            _ => match try_apply_req_cond_token(&mut cond, tok, true) {
                Ok(true) => {}
                Ok(false) if delay.is_none() => delay = Some(parse_delay(tok)?),
                _ => return None,
            },
        }
    }
    Some(Rule::Delay {
        host,
        path_prefix,
        response: response.unwrap_or(false),
        delay: delay?,
        cond,
    })
}

fn parse_header_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (side, rest) = next_rule_token(rest)?;
    let (op, rest) = next_rule_token(rest)?;
    let (name, rest) = next_rule_token(rest)?;
    let name = name.trim_end_matches(':').to_string();
    if name.is_empty() {
        return None;
    }
    let response = match side.as_str() {
        "res" | "response" => true,
        "req" | "request" => false,
        _ => return None,
    };
    let remove = match op.as_str() {
        "del" | "delete" | "rm" => true,
        "set" | "add" => false,
        _ => return None,
    };
    let (value, cond) = if remove {
        let cond = parse_req_cond_tokens(&rule_tokens(rest)?)?;
        (String::new(), cond)
    } else {
        let rest = rest.trim();
        if rest.starts_with('"') {
            let (token, after_val) = next_rule_token(rest)?;
            let cond = parse_req_cond_tokens(&rule_tokens(after_val)?)?;
            (token, cond)
        } else {
            let (val_str, cond) = split_trailing_req_cond(rest)?;
            if val_str.is_empty() {
                return None;
            }
            (val_str.to_string(), cond)
        }
    };
    Some(Rule::Header {
        host,
        path_prefix,
        response,
        remove,
        name,
        value,
        cond,
    })
}

fn parse_query_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (op, rest) = next_rule_token(rest)?;
    let remove = match op.as_str() {
        "del" | "delete" | "rm" => true,
        "set" | "add" => false,
        _ => return None,
    };
    let (first, rest) = next_rule_token(rest)?;
    let (name, value, cond) = if remove {
        if first.is_empty() {
            return None;
        }
        let cond = parse_req_cond_tokens(&rule_tokens(rest)?)?;
        (first, String::new(), cond)
    } else if let Some((k, v)) = first.split_once('=') {
        if k.is_empty() {
            return None;
        }
        let cond = parse_req_cond_tokens(&rule_tokens(rest)?)?;
        (k.to_string(), v.to_string(), cond)
    } else {
        let rest = rest.trim();
        let (val, cond) = if rest.starts_with('"') {
            let (token, after_val) = next_rule_token(rest)?;
            let cond = parse_req_cond_tokens(&rule_tokens(after_val)?)?;
            (token, cond)
        } else {
            let (val_str, cond) = split_trailing_req_cond(rest)?;
            if val_str.is_empty() {
                return None;
            }
            (val_str.to_string(), cond)
        };
        (first, val, cond)
    };
    if name.is_empty() {
        return None;
    }
    Some(Rule::Query {
        host,
        path_prefix,
        remove,
        name,
        value,
        cond,
    })
}

fn parse_replace_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (side, rest) = next_rule_token(rest)?;
    let rest = rest.trim();
    // `from ->` with nothing after the arrow deletes that text.
    // Whitespace around the arrow is not part of either side unless quoted.
    let (raw_from, raw_to) = if let Some((from, to)) = rest.split_once(" -> ") {
        (from, to)
    } else {
        let from = rest.strip_suffix(" ->")?;
        (from, "")
    };
    let from = unquote_optional(raw_from)?;
    if from.is_empty() {
        return None;
    }
    let raw_to = raw_to.trim();
    let (to, cond) = if raw_to.starts_with('"') {
        let (token, after_to) = next_rule_token(raw_to)?;
        let cond = parse_req_cond_tokens(&rule_tokens(after_to)?)?;
        (token, cond)
    } else {
        let (val_str, cond) = split_trailing_req_cond(raw_to)?;
        let to = unquote_optional(val_str)?;
        (to, cond)
    };
    let response = match side.as_str() {
        "res" | "response" => true,
        "req" | "request" => false,
        _ => return None,
    };
    Some(Rule::Replace {
        host,
        path_prefix,
        response,
        from,
        to,
        cond,
    })
}

fn parse_json_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (side, rest) = next_rule_token(rest)?;
    let response = match side.as_str() {
        "res" | "response" => true,
        "req" | "request" => false,
        _ => return None,
    };
    let (op, rest) = next_rule_token(rest)?;
    let remove = match op.as_str() {
        "del" | "delete" | "rm" => true,
        "set" | "add" => false,
        _ => return None,
    };
    let (json_path, rest) = next_rule_token(rest)?;
    let json_path = json_path.trim().to_string();
    if json_path.is_empty() || parse_json_path(&json_path).is_empty() {
        return None;
    }
    if remove {
        let cond = parse_req_cond_tokens(&rule_tokens(rest)?)?;
        Some(Rule::Json {
            host,
            path_prefix,
            response,
            remove: true,
            json_path,
            value: serde_json::Value::Null,
            cond,
        })
    } else {
        let rest = rest.trim();
        let (value, cond) = if rest.starts_with('"') {
            let (token, after_val) = next_rule_token(rest)?;
            let cond = parse_req_cond_tokens(&rule_tokens(after_val)?)?;
            (serde_json::Value::String(token), cond)
        } else {
            let (val_str, cond) = split_trailing_req_cond(rest)?;
            if val_str.is_empty() {
                return None;
            }
            let value = parse_json_rule_value(val_str)?;
            (value, cond)
        };
        Some(Rule::Json {
            host,
            path_prefix,
            response,
            remove: false,
            json_path,
            value,
            cond,
        })
    }
}

fn parse_line(line: &str) -> Option<Rule> {
    let (kind, rest) = next_rule_token(line)?;
    let (pattern, rest) = next_rule_token(rest)?;
    let (host, path_prefix) = split_pattern(&pattern);
    match kind.as_str() {
        "map-local" => parse_map_local_rule(host, path_prefix, rest),
        "map-remote" => {
            let tokens = rule_tokens(rest)?;
            let mut url = None;
            let mut cond = ReqCond::default();
            for token in tokens {
                match try_apply_req_cond_token(&mut cond, &token, true) {
                    Ok(true) => {}
                    Ok(false)
                        if url.is_none()
                            && (token.starts_with("http://") || token.starts_with("https://")) =>
                    {
                        url = Some(token);
                    }
                    _ => return None,
                }
            }
            Some(Rule::MapRemote {
                host,
                path_prefix,
                url: url?,
                cond,
            })
        }
        "break" => {
            let tokens = rule_tokens(rest)?;
            let cond = parse_req_cond_tokens(&tokens)?;
            Some(Rule::Break {
                host,
                path_prefix,
                cond,
            })
        }
        "break-res" | "break-response" => parse_break_res_rule(host, path_prefix, rest),
        "delay" => parse_delay_rule(host, path_prefix, rest),
        "throttle" => {
            let tokens = rule_tokens(rest)?;
            let (down_bps, up_bps) = parse_throttle_tokens(&tokens)?;
            Some(Rule::Throttle {
                host,
                path_prefix,
                down_bps,
                up_bps,
            })
        }
        "cert" => {
            let tokens = rule_tokens(rest)?;
            if tokens.is_empty()
                || tokens.len() > 2
                || tokens[0].is_empty()
                || tokens
                    .iter()
                    .any(|t| t.starts_with("op=") || t.starts_with("operation="))
            {
                return None;
            }
            let cert_path = PathBuf::from(&tokens[0]);
            let key_path = tokens.get(1).filter(|s| !s.is_empty()).map(PathBuf::from);
            Some(Rule::Cert {
                host,
                cert_path,
                key_path,
            })
        }
        "client-cert" | "mtls" => {
            let tokens = rule_tokens(rest)?;
            if tokens.is_empty()
                || tokens.len() > 2
                || tokens[0].is_empty()
                || tokens
                    .iter()
                    .any(|t| t.starts_with("op=") || t.starts_with("operation="))
            {
                return None;
            }
            let cert_path = PathBuf::from(&tokens[0]);
            let key_path = tokens.get(1).filter(|s| !s.is_empty()).map(PathBuf::from);
            Some(Rule::ClientCert {
                host,
                cert_path,
                key_path,
            })
        }
        "resolve" | "dns" | "hosts" => {
            if pattern.contains('/') || pattern.contains(':') || host.is_empty() {
                return None;
            }
            let tokens = rule_tokens(rest)?;
            let (target_host, port) = parse_resolve_target(&tokens)?;
            Some(Rule::Resolve {
                host,
                target_host,
                port,
            })
        }
        "webhook" => {
            let tokens = rule_tokens(rest)?;
            if tokens.is_empty() {
                return None;
            }
            let target = parse_hook_target(&tokens[0])?;
            let (phase, mode, timeout, cond) = parse_hook_options(&tokens[1..])?;
            Some(Rule::Hook {
                host,
                path_prefix,
                target,
                phase,
                mode,
                timeout,
                cond,
            })
        }
        "proto" => {
            let tokens = rule_tokens(rest)?;
            if tokens.is_empty() {
                return None;
            }
            let schema_path = PathBuf::from(&tokens[0]);
            let mut req_type = None;
            let mut res_type = None;
            for tok in &tokens[1..] {
                if let Some(v) = tok
                    .strip_prefix("req=")
                    .or_else(|| tok.strip_prefix("request="))
                    && req_type.is_none()
                    && !v.is_empty()
                {
                    req_type = Some(v.to_string());
                } else if let Some(v) = tok
                    .strip_prefix("res=")
                    .or_else(|| tok.strip_prefix("response="))
                    && res_type.is_none()
                    && !v.is_empty()
                {
                    res_type = Some(v.to_string());
                } else {
                    return None;
                }
            }
            Some(Rule::Proto {
                host,
                path_prefix,
                schema_path,
                req_type,
                res_type,
            })
        }
        "header" => parse_header_rule(host, path_prefix, rest),
        "query" => parse_query_rule(host, path_prefix, rest),
        "cors" => {
            if !rest.trim().is_empty() {
                return None;
            }
            Some(Rule::Cors { host, path_prefix })
        }
        "no-cache" | "nocache" => {
            let tokens = rule_tokens(rest)?;
            let cond = parse_req_cond_tokens(&tokens)?;
            Some(Rule::NoCache {
                host,
                path_prefix,
                cond,
            })
        }
        "block" => {
            let tokens = rule_tokens(rest)?;
            let mut drop_conn = false;
            let mut status = 403u16;
            let mut mode_set = false;
            let mut cond = ReqCond::default();
            for token in tokens {
                match try_apply_req_cond_token(&mut cond, &token, true) {
                    Ok(true) => {}
                    Ok(false)
                        if !mode_set
                            && (token.eq_ignore_ascii_case("drop")
                                || token.eq_ignore_ascii_case("reset")
                                || token.eq_ignore_ascii_case("abort")) =>
                    {
                        drop_conn = true;
                        mode_set = true;
                    }
                    Ok(false) if !mode_set => {
                        status = parse_status_opt(&token)?;
                        drop_conn = false;
                        mode_set = true;
                    }
                    _ => return None,
                }
            }
            Some(Rule::Block {
                host,
                path_prefix,
                drop_conn,
                status,
                cond,
            })
        }
        "replace" => parse_replace_rule(host, path_prefix, rest),
        "json" => parse_json_rule(host, path_prefix, rest),
        _ => None,
    }
}

/// Applies `query` rules to a request target (`/path` or `/path?a=1&b=2`).
/// Returns `None` when `ops` is empty, `path` does not start with `/`, or nothing changes.
pub fn apply_query_ops(path: &str, ops: &[QueryOp]) -> Option<String> {
    if ops.is_empty() || !path.starts_with('/') {
        return None;
    }
    let (base_path, query_str) = match path.split_once('?') {
        Some((base, q)) => (base, q),
        None => (path, ""),
    };
    let mut pairs: Vec<(String, Option<String>)> = query_str
        .split('&')
        .filter(|seg| !seg.is_empty())
        .map(|seg| match seg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (seg.to_string(), None),
        })
        .collect();

    for op in ops {
        match op {
            QueryOp::Remove { name } => {
                pairs.retain(|(k, _)| k != name && decode_query_component(k) != *name);
            }
            QueryOp::Set { name, value } => {
                let encoded_name = encode_query_component(name);
                let encoded_val = encode_query_component(value);
                let mut replaced = false;
                let mut next_pairs = Vec::with_capacity(pairs.len() + 1);
                for (k, v) in pairs {
                    if k == *name || decode_query_component(&k) == *name {
                        if !replaced {
                            next_pairs.push((encoded_name.clone(), Some(encoded_val.clone())));
                            replaced = true;
                        }
                    } else {
                        next_pairs.push((k, v));
                    }
                }
                if !replaced {
                    next_pairs.push((encoded_name, Some(encoded_val)));
                }
                pairs = next_pairs;
            }
        }
    }

    let next = if pairs.is_empty() {
        base_path.to_string()
    } else {
        let joined = pairs
            .into_iter()
            .map(|(k, v)| match v {
                Some(v) => format!("{k}={v}"),
                None => k,
            })
            .collect::<Vec<_>>()
            .join("&");
        format!("{base_path}?{joined}")
    };
    (next != path).then_some(next)
}

fn decode_query_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'+' {
            out.push(b' ');
            idx += 1;
        } else if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let Ok(val) = u8::from_str_radix(&input[idx + 1..idx + 3], 16)
        {
            out.push(val);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_query_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    for (idx, &byte) in bytes.iter().enumerate() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' | b'/' => {
                out.push(byte as char)
            }
            b'%' if bytes.get(idx + 1).is_some_and(|b| b.is_ascii_hexdigit())
                && bytes.get(idx + 2).is_some_and(|b| b.is_ascii_hexdigit()) =>
            {
                out.push('%');
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Replaces each pair in order. `None` when the text is not UTF-8, `from` is
/// empty, or nothing changed. Callers keep the original bytes in that case.
pub fn apply_replaces(body: &[u8], pairs: &[(String, String)]) -> Option<Vec<u8>> {
    if pairs.is_empty() {
        return None;
    }
    let mut text = std::str::from_utf8(body).ok()?.to_string();
    let mut changed = false;
    for (from, to) in pairs {
        if from.is_empty() || !text.contains(from.as_str()) {
            continue;
        }
        text = text.replace(from, to);
        changed = true;
    }
    changed.then(|| text.into_bytes())
}

/// Applies `req` pairs to the request target, path and query together.
/// `None` when nothing changes or the result would not still start with `/`.
pub fn replace_target(path: &str, pairs: &[(String, String)]) -> Option<String> {
    let next = apply_replaces(path.as_bytes(), pairs)?;
    let next = String::from_utf8(next).ok()?;
    next.starts_with('/').then_some(next)
}

fn parse_json_rule_value(raw: &str) -> Option<serde_json::Value> {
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
fn parse_json_path(path: &str) -> Vec<String> {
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

/// Applies JSON-aware `set`/`del` operations in order.
/// - Returns `Ok(Some(bytes))` when valid JSON was modified.
/// - Returns `Ok(None)` when `ops` is empty or the operations did not change the JSON document.
/// - Returns `Err(reason)` when `ops` is non-empty and `body` is not valid UTF-8 JSON.
pub fn apply_json_ops(body: &[u8], ops: &[JsonOp]) -> Result<Option<Vec<u8>>, &'static str> {
    if ops.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(body).map_err(|_| "non-UTF-8 body")?;
    let mut root: serde_json::Value =
        serde_json::from_str(text.trim()).map_err(|_| "non-JSON body")?;
    let mut changed = false;
    for op in ops {
        match op {
            JsonOp::Set { path, value } => {
                let segs = parse_json_path(path);
                if !segs.is_empty() {
                    changed |= json_set_at(&mut root, &segs, value.clone());
                }
            }
            JsonOp::Remove { path } => {
                let segs = parse_json_path(path);
                if !segs.is_empty() {
                    changed |= json_remove_at(&mut root, &segs);
                }
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    serde_json::to_vec(&root)
        .map(Some)
        .map_err(|_| "JSON serialization failed")
}

fn json_set_at(node: &mut serde_json::Value, segs: &[String], val: serde_json::Value) -> bool {
    let Some((first, rest)) = segs.split_first() else {
        return false;
    };
    if rest.is_empty() {
        match node {
            serde_json::Value::Object(map) => {
                if let Some(existing) = map.get_mut(first) {
                    if *existing == val {
                        return false;
                    }
                    *existing = val;
                    return true;
                }
                map.insert(first.clone(), val);
                return true;
            }
            serde_json::Value::Array(arr) => {
                if first == "-" {
                    arr.push(val);
                    return true;
                }
                if let Ok(idx) = first.parse::<usize>() {
                    if idx < arr.len() {
                        if arr[idx] == val {
                            return false;
                        }
                        arr[idx] = val;
                        return true;
                    }
                    if idx == arr.len() {
                        arr.push(val);
                        return true;
                    }
                }
            }
            _ => {}
        }
        return false;
    }
    match node {
        serde_json::Value::Object(map) => {
            if let Some(entry) = map.get_mut(first) {
                if entry.is_null() {
                    let mut obj = serde_json::Value::Object(serde_json::Map::new());
                    let _ = json_set_at(&mut obj, rest, val);
                    *entry = obj;
                    return true;
                }
                return json_set_at(entry, rest, val);
            }
            let mut obj = serde_json::Value::Object(serde_json::Map::new());
            let _ = json_set_at(&mut obj, rest, val);
            map.insert(first.clone(), obj);
            true
        }
        serde_json::Value::Array(arr) => {
            if let Ok(idx) = first.parse::<usize>()
                && let Some(child) = arr.get_mut(idx)
            {
                return json_set_at(child, rest, val);
            }
            false
        }
        _ => false,
    }
}

fn json_remove_at(node: &mut serde_json::Value, segs: &[String]) -> bool {
    let Some((first, rest)) = segs.split_first() else {
        return false;
    };
    if rest.is_empty() {
        return match node {
            serde_json::Value::Object(map) => map.shift_remove(first).is_some(),
            serde_json::Value::Array(arr) => {
                if let Ok(idx) = first.parse::<usize>()
                    && idx < arr.len()
                {
                    arr.remove(idx);
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
    }
    match node {
        serde_json::Value::Object(map) => map
            .get_mut(first)
            .is_some_and(|child| json_remove_at(child, rest)),
        serde_json::Value::Array(arr) => first
            .parse::<usize>()
            .ok()
            .and_then(|idx| arr.get_mut(idx))
            .is_some_and(|child| json_remove_at(child, rest)),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuickRule {
    Replace,
    Json,
    Remote,
    Local,
    Delay,
    Throttle,
    Break,
    BreakRes,
    Header,
    Query,
    Cors,
    Cert,
    NoCache,
    Block,
    Resolve,
    Hook,
}

impl QuickRule {
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Replace => ("替换", "Replace"),
            Self::Json => ("JSON", "JSON"),
            Self::Remote => ("转发", "Forward"),
            Self::Local => ("文件", "File"),
            Self::Delay => ("延迟", "Delay"),
            Self::Throttle => ("限速", "Throttle"),
            Self::Break => ("断点", "Break"),
            Self::BreakRes => ("响应断点", "Break res"),
            Self::Header => ("改头", "Header"),
            Self::Query => ("改参", "Query"),
            Self::Cors => ("跨域", "CORS"),
            Self::Cert => ("证书", "Cert"),
            Self::NoCache => ("禁缓存", "No-cache"),
            Self::Block => ("阻断", "Block"),
            Self::Resolve => ("解析", "Resolve"),
            Self::Hook => ("钩子", "Hook"),
        }
    }

    pub const fn supports_graphql_op(self) -> bool {
        !matches!(
            self,
            Self::Cors | Self::Throttle | Self::Cert | Self::Resolve
        )
    }
}

/// Counts 1-based line numbers whose rule syntax could not be parsed.
pub fn invalid_rule_lines(text: &str) -> Vec<usize> {
    let mut bad = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let stripped = strip_rule_comment(line).trim();
        if stripped.is_empty() {
            continue;
        }
        if parse_line(stripped).is_none() {
            bad.push(index + 1);
        }
    }
    bad
}

/// `host` plus the path, without the query. Both must be one token.
pub fn request_pattern(host: &str, path: &str) -> Option<String> {
    let host = host.trim();
    let path = path.split('?').next().unwrap_or(path).trim();
    if host.is_empty() || host.contains(char::is_whitespace) || path.contains(char::is_whitespace) {
        return None;
    }
    let path = if path.is_empty() || !path.starts_with('/') {
        return None;
    } else {
        path
    };
    Some(format!("{host}{path}"))
}

pub fn append_break_line(rules: &str, host: &str, path: &str) -> Option<String> {
    let pattern = request_pattern(host, path)?;
    push_line(rules, &format!("break {pattern}"))
}

/// Appends (or updates an existing `map-local <pattern>` line) for a captured flow.
pub fn append_map_local_line(
    rules: &str,
    host: &str,
    path: &str,
    file: Option<&str>,
    status: Option<u16>,
) -> Option<String> {
    let pattern = request_pattern(host, path)?;
    let file = file.map(str::trim).filter(|s| !s.is_empty());
    let status = status.filter(|code| (100..600).contains(code));
    if file.is_none() && status.is_none() {
        return None;
    }
    let mut line = format!("map-local {pattern}");
    if let Some(file) = file {
        if file.contains('\n') || file.contains('\r') {
            return None;
        }
        line.push(' ');
        line.push_str(&quote_rule_token(file));
    }
    if let Some(code) = status
        && (file.is_none() || code != 200)
    {
        line.push_str(&format!(" status={code}"));
    }
    push_line(rules, &line)
}

/// Extra request-side matching conditions accepted by the Quick Add Rule builder.
#[derive(Debug, Clone, Copy, Default)]
pub struct QuickRuleExtra<'a> {
    pub op: &'a str,
    pub req_body: &'a str,
    pub req_header: &'a str,
}

fn parse_quick_extra(kind: QuickRule, extra: QuickRuleExtra<'_>) -> Option<ReqCond> {
    let op = extra.op.trim();
    let req_body = extra.req_body.trim();
    let req_header = extra.req_header.trim();
    if !kind.supports_graphql_op()
        && (!op.is_empty() || !req_body.is_empty() || !req_header.is_empty())
    {
        return None;
    }
    let parsed_op = if op.is_empty() {
        None
    } else {
        Some(parse_op_opt(op)?)
    };
    let parsed_header = if req_header.is_empty() {
        None
    } else {
        Some(parse_header_cond_opt(req_header)?)
    };
    let parsed_body = if req_body.is_empty() {
        None
    } else if req_body.contains('\n') {
        return None;
    } else {
        Some(req_body.to_string())
    };
    Some(ReqCond {
        op: parsed_op,
        header: parsed_header,
        body: parsed_body,
    })
}

fn merge_legacy_op(cond: &ReqCond, legacy_raw: &str) -> Option<ReqCond> {
    if legacy_raw.is_empty() {
        return Some(cond.clone());
    }
    let legacy = parse_op_opt(legacy_raw)?;
    if cond.op.as_ref().is_some_and(|exp| exp != &legacy) {
        return None;
    }
    let mut out = cond.clone();
    out.op = Some(legacy);
    Some(out)
}

pub fn append_quick_rule(
    rules: &str,
    kind: QuickRule,
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
) -> Option<String> {
    append_quick_rule_with_cond(
        rules,
        kind,
        pattern,
        response,
        from,
        to,
        QuickRuleExtra::default(),
    )
}

pub fn append_quick_rule_with_op(
    existing: &str,
    kind: QuickRule,
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    op: &str,
) -> Option<String> {
    append_quick_rule_with_cond(
        existing,
        kind,
        pattern,
        response,
        from,
        to,
        QuickRuleExtra {
            op,
            ..QuickRuleExtra::default()
        },
    )
}

/// Formats and appends one rule from the Quick Add Rule builder, including optional
/// `op=`, `header=`/`req-header=`, and `body=`/`req-body=` request matching conditions.
pub fn append_quick_rule_with_cond(
    existing: &str,
    kind: QuickRule,
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    extra: QuickRuleExtra<'_>,
) -> Option<String> {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern.contains(char::is_whitespace) {
        return None;
    }
    let from = from.trim();
    let to = to.trim();
    let cond = parse_quick_extra(kind, extra)?;

    let line = match kind {
        QuickRule::Replace => {
            if !cond.is_empty() {
                if from.is_empty()
                    || from.contains("->")
                    || pattern.contains('\n')
                    || from.contains('\n')
                    || to.contains('\n')
                {
                    return None;
                }
                let side = if response { "res" } else { "req" };
                let quoted_from = quote_rule_token(from);
                let rhs = if to.is_empty() {
                    "\"\"".to_string()
                } else {
                    quote_rule_token(to)
                };
                let mut line = format!("replace {pattern} {side} {quoted_from} -> {rhs}");
                cond.push_rule_tokens(&mut line, false);
                line
            } else {
                return append_replace_line(existing, pattern, response, from, to);
            }
        }
        QuickRule::Json => {
            if from.is_empty()
                || from.contains(char::is_whitespace)
                || parse_json_path(from).is_empty()
                || to.contains('\n')
            {
                return None;
            }
            let side = if response { "res" } else { "req" };
            let mut base = if to.is_empty() {
                format!("json {pattern} {side} del {from}")
            } else {
                format!("json {pattern} {side} set {from} {to}")
            };
            cond.push_rule_tokens(&mut base, false);
            parse_line(&base)?;
            base
        }
        QuickRule::Remote => {
            if !(from.starts_with("http://") || from.starts_with("https://"))
                || from.contains(char::is_whitespace)
            {
                return None;
            }
            let resolved = merge_legacy_op(&cond, to)?;
            let mut line = format!("map-remote {pattern} {from}");
            resolved.push_rule_tokens(&mut line, false);
            line
        }
        QuickRule::Local => {
            if from.contains('\n') || to.contains('\n') {
                return None;
            }
            let status_from_to = if to.is_empty() {
                None
            } else {
                Some(parse_status_opt(to)?)
            };
            let mut base = if from.is_empty() {
                let code = status_from_to?;
                format!("map-local {pattern} status={code}")
            } else if status_from_to.is_none()
                && let Some(code) = from.strip_prefix("status=").and_then(parse_status_opt)
            {
                format!("map-local {pattern} status={code}")
            } else {
                let quoted = quote_rule_token(from);
                let fb = if response { " fallback" } else { "" };
                match status_from_to {
                    Some(code) => format!("map-local {pattern} {quoted} status={code}{fb}"),
                    None => format!("map-local {pattern} {quoted}{fb}"),
                }
            };
            cond.push_rule_tokens(&mut base, false);
            base
        }
        QuickRule::Delay => {
            if from.is_empty() || from.contains(char::is_whitespace) || parse_delay(from).is_none()
            {
                return None;
            }
            let mut line = if response {
                format!("delay {pattern} res {from}")
            } else {
                format!("delay {pattern} {from}")
            };
            cond.push_rule_tokens(&mut line, false);
            line
        }
        QuickRule::Throttle => {
            let spec = if to.is_empty() {
                from.to_string()
            } else if from.is_empty() {
                format!("up={to}")
            } else if from.contains('=') || to.contains('=') {
                format!("{from} {to}")
            } else {
                format!("down={from} up={to}")
            };
            let tokens = rule_tokens(&spec)?;
            let _ = parse_throttle_tokens(&tokens)?;
            format!("throttle {pattern} {}", tokens.join(" "))
        }
        QuickRule::Break => format_quick_break_line(pattern, from, to, &cond)?,
        QuickRule::BreakRes => format_quick_break_res_line(pattern, from, to, &cond)?,
        QuickRule::Header => {
            let from = from.trim_end_matches(':').trim();
            if from.is_empty() || from.contains(char::is_whitespace) || to.contains('\n') {
                return None;
            }
            let side = if response { "res" } else { "req" };
            let mut line = if to.is_empty() {
                format!("header {pattern} {side} del {from}")
            } else if cond.is_empty() {
                format!("header {pattern} {side} set {from} {to}")
            } else {
                let quoted_to = quote_rule_token(to);
                format!("header {pattern} {side} set {from} {quoted_to}")
            };
            cond.push_rule_tokens(&mut line, false);
            line
        }
        QuickRule::Query => {
            if from.is_empty()
                || from.contains(char::is_whitespace)
                || from.contains('=')
                || to.contains('\n')
            {
                return None;
            }
            let mut base = if to.is_empty() {
                format!("query {pattern} del {from}")
            } else {
                let quoted_to = quote_rule_token(to);
                format!("query {pattern} set {from} {quoted_to}")
            };
            cond.push_rule_tokens(&mut base, false);
            base
        }
        QuickRule::Cors => format!("cors {pattern}"),
        QuickRule::NoCache => {
            let resolved = merge_legacy_op(&cond, from)?;
            let mut line = format!("no-cache {pattern}");
            resolved.push_rule_tokens(&mut line, false);
            line
        }
        QuickRule::Block => {
            let is_drop = response
                || from.eq_ignore_ascii_case("drop")
                || from.eq_ignore_ascii_case("reset")
                || from.eq_ignore_ascii_case("abort");
            if is_drop {
                let legacy_raw = if response {
                    if !from.is_empty() { from } else { to }
                } else {
                    to
                };
                let resolved = merge_legacy_op(&cond, legacy_raw)?;
                let mut line = format!("block {pattern} drop");
                resolved.push_rule_tokens(&mut line, false);
                line
            } else {
                let status = if from.is_empty() {
                    None
                } else {
                    Some(parse_status_opt(from)?)
                };
                let resolved = merge_legacy_op(&cond, to)?;
                let mut line = format!("block {pattern}");
                if let Some(code) = status
                    && code != 403
                {
                    line.push_str(&format!(" status={code}"));
                }
                resolved.push_rule_tokens(&mut line, false);
                line
            }
        }
        QuickRule::Cert => {
            if from.is_empty() || from.contains('\n') || to.contains('\n') {
                return None;
            }
            let (host_only, _) = split_pattern(pattern);
            let cmd = if response { "client-cert" } else { "cert" };
            let quoted_cert = quote_rule_token(from);
            if to.is_empty() {
                format!("{cmd} {host_only} {quoted_cert}")
            } else {
                let quoted_key = quote_rule_token(to);
                format!("{cmd} {host_only} {quoted_cert} {quoted_key}")
            }
        }
        QuickRule::Resolve => {
            if !cond.is_empty()
                || from.is_empty()
                || from.contains('\n')
                || to.contains('\n')
                || pattern.contains(':')
                || pattern.contains('/')
            {
                return None;
            }
            let (host_only, _) = split_pattern(pattern);
            if host_only.is_empty() {
                return None;
            }
            let tokens = if to.is_empty() {
                vec![from.to_string()]
            } else {
                vec![from.to_string(), to.to_string()]
            };
            let (target_host, port) = parse_resolve_target(&tokens)?;
            match port {
                Some(p) if target_host.contains(':') => {
                    format!("resolve {host_only} [{target_host}]:{p}")
                }
                Some(p) => format!("resolve {host_only} {target_host}:{p}"),
                None => format!("resolve {host_only} {target_host}"),
            }
        }
        QuickRule::Hook => {
            if from.is_empty() || from.contains('\n') || to.contains('\n') {
                return None;
            }
            let target = parse_hook_target(from)?;
            let mut phase = if response { "res" } else { "req" };
            let mut timeout_ms: Option<u128> = None;
            for tok in to.split_whitespace() {
                if tok.eq_ignore_ascii_case("both") {
                    phase = "both";
                } else if tok.eq_ignore_ascii_case("req") || tok.eq_ignore_ascii_case("request") {
                    phase = "req";
                } else if tok.eq_ignore_ascii_case("res") || tok.eq_ignore_ascii_case("response") {
                    phase = "res";
                } else {
                    let raw = tok
                        .strip_prefix("timeout=")
                        .or_else(|| tok.strip_prefix("delay="))
                        .unwrap_or(tok);
                    let parsed = parse_delay(raw)?;
                    timeout_ms = Some(
                        parsed
                            .clamp(Duration::from_millis(50), DELAY_CAP)
                            .as_millis(),
                    );
                }
            }
            let mut line = format!(
                "webhook {pattern} {} {phase}",
                quote_rule_token(&target.display_target())
            );
            if let Some(ms) = timeout_ms {
                line.push_str(&format!(" timeout={ms}ms"));
            }
            cond.push_rule_tokens(&mut line, false);
            parse_single_rule(&line)?;
            line
        }
    };
    parse_single_rule(&line)?;
    push_line(existing, &line)
}

fn push_line(rules: &str, line: &str) -> Option<String> {
    if line.contains('\n') {
        return None;
    }
    let mut next = rules.to_string();
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(line);
    next.push('\n');
    Some(next)
}

/// One line for the rules box. `from` is quoted when it contains spaces; `->` is rejected.
pub fn append_replace_line(
    rules: &str,
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
) -> Option<String> {
    let pattern = pattern.trim();
    let from = from.trim();
    let to = to.trim();
    if pattern.is_empty()
        || from.is_empty()
        || pattern.contains(char::is_whitespace)
        || from.contains("->")
        || pattern.contains('\n')
        || from.contains('\n')
        || to.contains('\n')
    {
        return None;
    }
    let side = if response { "res" } else { "req" };
    let quoted_from = quote_rule_token(from);
    let line = format!("replace {pattern} {side} {quoted_from} -> {to}");
    let mut next = rules.to_string();
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&line);
    next.push('\n');
    Some(next)
}

fn parse_delay(text: &str) -> Option<Duration> {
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

/// Validates and normalizes a local loopback HTTP webhook URL (`127.0.0.1`,
/// `localhost`, or `[::1]`) so rules cannot accidentally exfiltrate traffic off-host.
pub fn parse_loopback_hook_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))?;
    if rest.is_empty() {
        return None;
    }
    let (authority, path_part) = match rest.find(['/', '?', '#']) {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let valid_host = if let Some(after_bracket) = authority.strip_prefix("[::1]") {
        after_bracket.is_empty()
            || after_bracket
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .is_some_and(|p| p > 0)
    } else if let Some((h, p)) = authority.split_once(':') {
        let lower = h.to_ascii_lowercase();
        (lower == "127.0.0.1" || lower == "localhost")
            && p.parse::<u16>().ok().is_some_and(|port| port > 0)
    } else {
        let lower = authority.to_ascii_lowercase();
        lower == "127.0.0.1" || lower == "localhost"
    };
    if !valid_host {
        return None;
    }
    Some(format!("http://{authority}{path_part}"))
}

pub fn parse_hook_target(raw: &str) -> Option<HookTarget> {
    parse_loopback_hook_url(raw).map(HookTarget::Http)
}

fn parse_hook_options(tokens: &[String]) -> Option<(HookPhase, HookMode, Duration, ReqCond)> {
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

/// Builds a single-token rule pattern from a domain input (which may already
/// include a path, or multiple domains separated by `|` / `,` / spaces) and an
/// optional path-prefix input (multiple prefixes separated by `|` / `,` / spaces).
pub fn combine_rule_pattern(host_input: &str, path_input: &str) -> String {
    let host_trimmed = host_input.trim();
    let path_trimmed = path_input.trim();
    if path_trimmed.is_empty()
        && host_trimmed.contains('/')
        && !host_trimmed.contains(char::is_whitespace)
    {
        return host_trimmed.to_string();
    }
    let hosts: Vec<String> = host_trimmed
        .split(|ch: char| ch == '|' || ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.trim_end_matches('/').to_string())
        .collect();
    let paths: Vec<String> = path_trimmed
        .split(|ch: char| ch == '|' || ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            if part.starts_with('/') {
                part.to_string()
            } else {
                format!("/{part}")
            }
        })
        .collect();
    // An empty scope matches every host and every path. `*` is all hosts;
    // a missing path is `/`, which already matches every path.
    if hosts.is_empty() && paths.is_empty() {
        return "*".to_string();
    }
    let host_part = if hosts.is_empty() {
        "*".to_string()
    } else {
        hosts.join("|")
    };
    if paths.is_empty() {
        host_part
    } else {
        format!("{host_part}{}", paths.join("|"))
    }
}

pub fn split_pattern(pattern: &str) -> (String, String) {
    let pattern = pattern.trim();
    if let Some((host, path)) = pattern.split_once('/') {
        let path = if path.is_empty() {
            "/".to_string()
        } else {
            format!("/{path}")
        };
        (normalize_host_list(host), path)
    } else {
        (normalize_host_list(pattern), "/".to_string())
    }
}

fn normalize_host_list(rule: &str) -> String {
    rule.split(['|', ','])
        .map(normalize_host)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("|")
}

fn normalize_host_slice(host: &str) -> &str {
    host.trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.')
}

pub fn host_matches(rule: &str, host: &str) -> bool {
    let host = normalize_host_slice(host);
    let host_bytes = host.as_bytes();
    rule.split(['|', ','])
        .map(normalize_host_slice)
        .filter(|part| !part.is_empty())
        .any(|part| {
            if part == "*" {
                true
            } else if let Some(rest) = part.strip_prefix("*.") {
                let rest_bytes = rest.as_bytes();
                host_bytes.len() > rest_bytes.len()
                    && host_bytes[host_bytes.len() - rest_bytes.len() - 1] == b'.'
                    && host_bytes[host_bytes.len() - rest_bytes.len()..]
                        .eq_ignore_ascii_case(rest_bytes)
            } else {
                part.eq_ignore_ascii_case(host)
            }
        })
}

pub fn path_matches(prefix: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path).as_bytes();
    prefix
        .split(['|', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| {
            let pb = part.as_bytes();
            let core = if pb.first() == Some(&b'/') {
                &pb[1..]
            } else {
                pb
            };
            if core.is_empty() {
                return true;
            }
            let mut end = core.len();
            while end > 0 && core[end - 1] == b'/' {
                end -= 1;
            }
            let trimmed_core = &core[..end];
            if trimmed_core.is_empty() {
                return path == b"//" || path.is_empty() || path.starts_with(b"/");
            }
            path.first() == Some(&b'/') && {
                let rest = &path[1..];
                rest == core
                    || rest == trimmed_core
                    || (rest.len() > trimmed_core.len()
                        && rest.starts_with(trimmed_core)
                        && rest[trimmed_core.len()] == b'/')
            }
        })
}

fn normalize_host(host: &str) -> String {
    normalize_host_slice(host).to_ascii_lowercase()
}

pub fn op_matches(pattern: &str, ops: &[String]) -> bool {
    if ops.is_empty() {
        return false;
    }
    pattern
        .split(['|', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| ops.iter().any(|op| wildcard_matches(part, op)))
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    if p == b"*" {
        return true;
    }
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            match_ti = ti;
        } else if pi < p.len() && t[ti].eq_ignore_ascii_case(&p[pi]) {
            ti += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug)]
pub enum MapLocalError {
    NotFound(std::io::Error),
    Io(std::io::Error),
    Traversal,
}

impl MapLocalError {
    pub fn message(&self) -> String {
        match self {
            Self::NotFound(err) | Self::Io(err) => format!("map-local 读不到文件: {err}"),
            Self::Traversal => "map-local 拒绝越界路径: 请求路径超出映射目录".to_string(),
        }
    }
}

/// Resolves a `map-local` file or directory target against the matched `path_prefix`
/// and incoming `req_path` (which may include a `?query` string).
///
/// - When `file` is `None`, returns `Ok(None)` (status-only response with empty body).
/// - When `file` is a regular file, returns `Ok(Some(file))`.
/// - When `file` is a directory, strips the matched `path_prefix` and `?query`,
///   percent-decodes relative segments, defaults `/` or a subdirectory to `index.html`,
///   and verifies via `canonicalize` that the resolved path stays inside the directory root.
pub fn resolve_map_local_target(
    file: Option<&std::path::Path>,
    path_prefix: &str,
    req_path: &str,
) -> Result<Option<PathBuf>, MapLocalError> {
    let Some(base) = file else {
        return Ok(None);
    };
    let meta = match std::fs::metadata(base) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(base).is_ok() {
                return Err(MapLocalError::Io(err));
            }
            return Err(MapLocalError::NotFound(err));
        }
        Err(err) => return Err(MapLocalError::Io(err)),
    };
    if !meta.is_dir() {
        return Ok(Some(base.to_path_buf()));
    }
    let canonical_root = std::fs::canonicalize(base).map_err(MapLocalError::Io)?;
    let clean_path = req_path.split(['?', '#']).next().unwrap_or(req_path);
    let suffix = matched_route_suffix(path_prefix, clean_path);
    if suffix.contains('\\') || suffix.contains('\0') {
        return Err(MapLocalError::Traversal);
    }
    let mut cur = canonical_root.clone();
    for raw_seg in suffix.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            return Err(MapLocalError::Traversal);
        }
        let seg = percent_decode_segment(raw_seg).ok_or(MapLocalError::Traversal)?;
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('/') || seg.contains('\\') || seg.contains('\0') {
            return Err(MapLocalError::Traversal);
        }
        let mut comps = std::path::Path::new(&seg).components();
        if !matches!(comps.next(), Some(std::path::Component::Normal(_))) || comps.next().is_some()
        {
            return Err(MapLocalError::Traversal);
        }
        let next = cur.join(&seg);
        if std::fs::symlink_metadata(&next).is_ok() {
            let canon = std::fs::canonicalize(&next).map_err(|_| MapLocalError::Traversal)?;
            if !canon.starts_with(&canonical_root) {
                return Err(MapLocalError::Traversal);
            }
        }
        cur = next;
    }
    let with_json_ext = |path: &std::path::Path| -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".json");
        PathBuf::from(os)
    };
    let candidates: Vec<PathBuf> = if cur == canonical_root || suffix.ends_with('/') || cur.is_dir()
    {
        let mut list = vec![cur.join("index.html"), cur.join("index.json")];
        if cur != canonical_root && !suffix.ends_with('/') && cur.extension().is_none() {
            list.push(with_json_ext(&cur));
        }
        list
    } else if cur.extension().is_none() {
        vec![cur.clone(), with_json_ext(&cur)]
    } else {
        vec![cur.clone()]
    };

    let mut last_not_found: Option<std::io::Error> = None;
    for candidate in candidates {
        let meta = match std::fs::symlink_metadata(&candidate) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                last_not_found = Some(err);
                continue;
            }
            Err(err) => return Err(MapLocalError::Io(err)),
        };
        let canon_file = std::fs::canonicalize(&candidate).map_err(|err| {
            if meta.file_type().is_symlink() {
                MapLocalError::Traversal
            } else {
                MapLocalError::Io(err)
            }
        })?;
        if !canon_file.starts_with(&canonical_root) {
            return Err(MapLocalError::Traversal);
        }
        if !canon_file.is_file() {
            last_not_found = Some(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "resolved path is not a regular file",
            ));
            continue;
        }
        return Ok(Some(canon_file));
    }
    Err(MapLocalError::NotFound(last_not_found.unwrap_or_else(
        || std::io::Error::new(std::io::ErrorKind::NotFound, "mock target not found"),
    )))
}

pub fn matched_route_suffix<'a>(prefix: &str, clean_path: &'a str) -> &'a str {
    let mut best_len: Option<usize> = None;
    for part in prefix
        .split(['|', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let p = if part.starts_with('/') {
            part.to_string()
        } else {
            format!("/{part}")
        };
        if p == "/" {
            best_len = Some(best_len.unwrap_or(0));
            continue;
        }
        let trimmed = p.trim_end_matches('/');
        if clean_path == trimmed || clean_path.starts_with(&format!("{trimmed}/")) {
            let len = trimmed.len();
            if best_len.is_none_or(|cur| len > cur) {
                best_len = Some(len);
            }
        }
    }
    let cut = best_len.unwrap_or(0).min(clean_path.len());
    &clean_path[cut..]
}

pub fn map_remote_path(dest_url_path: &str, path_prefix: &str, req_path: &str) -> String {
    let clean_req = req_path.split(['?', '#']).next().unwrap_or(req_path);
    let req_query = req_path.split_once('?').map(|(_, q)| q);
    let suffix = matched_route_suffix(path_prefix, clean_req);

    let (dest_path, dest_query) = dest_url_path.split_once('?').unwrap_or((dest_url_path, ""));

    let clean_dest = dest_path.trim_end_matches('/');
    let combined_path = if suffix.is_empty() {
        if clean_dest.is_empty() {
            "/".to_string()
        } else {
            dest_path.to_string()
        }
    } else if suffix.starts_with('/') {
        if clean_dest.is_empty() {
            suffix.to_string()
        } else {
            format!("{clean_dest}{suffix}")
        }
    } else {
        if clean_dest.is_empty() {
            format!("/{suffix}")
        } else {
            format!("{clean_dest}/{suffix}")
        }
    };

    let query_part = match (dest_query.is_empty(), req_query.filter(|q| !q.is_empty())) {
        (true, None) => None,
        (false, None) => Some(dest_query.to_string()),
        (true, Some(rq)) => Some(rq.to_string()),
        (false, Some(rq)) => Some(format!("{dest_query}&{rq}")),
    };

    if let Some(query) = query_part {
        format!("{combined_path}?{query}")
    } else {
        combined_path
    }
}

fn percent_decode_segment(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            if idx + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[idx + 1] as char).to_digit(16)? as u8;
            let lo = (bytes[idx + 2] as char).to_digit(16)? as u8;
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
