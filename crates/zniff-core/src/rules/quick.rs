//! Quick Add Rule builders and line formatting helpers.

use std::time::Duration;

use crate::rules_cond::{BreakCondition, ReqCond, parse_header_cond_opt, parse_op_opt};

use super::DELAY_CAP;
use super::matcher::{request_pattern, split_pattern};
use super::parse::{parse_line, parse_single_rule};
use super::parse_tokens::{
    parse_delay, parse_hook_target, parse_json_path, parse_resolve_target, parse_status_opt,
    parse_throttle_tokens, parse_upstream_target, quote_rule_token, rule_tokens,
};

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
    Upstream,
    WsReplace,
    ReplayHar,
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
            Self::Upstream => ("上游", "Upstream"),
            Self::WsReplace => ("WS 替换", "WS Replace"),
            Self::ReplayHar => ("HAR 回放", "HAR Replay"),
        }
    }

    pub const fn supports_graphql_op(self) -> bool {
        !matches!(
            self,
            Self::Cors | Self::Throttle | Self::Cert | Self::Resolve | Self::WsReplace
        )
    }
}

pub fn append_break_line(rules: &str, host: &str, path: &str) -> Option<String> {
    let pattern = request_pattern(host, path)?;
    push_line(rules, &format!("break {pattern}"))
}

pub fn append_replay_har_line(
    rules: &str,
    pattern: &str,
    file: &str,
    fallback: bool,
) -> Option<String> {
    let pattern = pattern.trim();
    let file = file.trim();
    if pattern.is_empty()
        || file.is_empty()
        || pattern.contains(char::is_whitespace)
        || pattern.contains('\n')
        || pattern.contains('\r')
        || file.contains('\n')
        || file.contains('\r')
    {
        return None;
    }
    let fb = if fallback { " fallback" } else { "" };
    let line = format!("replay-har {pattern} {}{fb}", quote_rule_token(file));
    let parsed = parse_single_rule(&line)?;
    if super::parse_rules(rules).iter().any(|r| r == &parsed) {
        return Some(rules.to_string());
    }
    push_line(rules, &line)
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

    if kind == QuickRule::Replace && cond.is_empty() {
        return append_replace_line(existing, pattern, response, from, to);
    }

    let line = match kind {
        QuickRule::Replace => format_quick_replace(pattern, response, from, to, &cond)?,
        QuickRule::Json => format_quick_json(pattern, response, from, to, &cond)?,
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
        QuickRule::Local => format_quick_local(pattern, response, from, to, &cond)?,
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
        QuickRule::Throttle => format_quick_throttle(pattern, from, to)?,
        QuickRule::Break => format_quick_break_line(pattern, from, to, &cond)?,
        QuickRule::BreakRes => format_quick_break_res_line(pattern, from, to, &cond)?,
        QuickRule::Header => format_quick_header(pattern, response, from, to, &cond)?,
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
        QuickRule::Block => format_quick_block(pattern, response, from, to, &cond)?,
        QuickRule::Cert => format_quick_cert(pattern, response, from, to)?,
        QuickRule::Resolve => format_quick_resolve(pattern, from, to, &cond)?,
        QuickRule::Hook => format_quick_hook(pattern, response, from, to, &cond)?,
        QuickRule::Upstream => format_quick_upstream(pattern, from, &cond)?,
        QuickRule::WsReplace => format_quick_ws_replace(pattern, response, from, to)?,
        QuickRule::ReplayHar => format_quick_replay_har(pattern, response, from, &cond)?,
    };
    parse_single_rule(&line)?;
    push_line(existing, &line)
}

fn format_quick_replay_har(
    pattern: &str,
    fallback: bool,
    from: &str,
    cond: &ReqCond,
) -> Option<String> {
    let file = from.trim();
    if file.is_empty() || !to_single_line_safe(file) {
        return None;
    }
    let quoted = quote_rule_token(file);
    let fb = if fallback { " fallback" } else { "" };
    let mut base = format!("replay-har {pattern} {quoted}{fb}");
    cond.push_rule_tokens(&mut base, false);
    Some(base)
}

fn format_quick_ws_replace(pattern: &str, response: bool, from: &str, to: &str) -> Option<String> {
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
    Some(format!(
        "ws-replace {pattern} {side} {quoted_from} -> {rhs}"
    ))
}

fn format_quick_replace(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
    Some(line)
}

fn format_quick_json(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
    Some(base)
}

fn format_quick_local(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
    Some(base)
}

fn format_quick_throttle(pattern: &str, from: &str, to: &str) -> Option<String> {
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
    Some(format!("throttle {pattern} {}", tokens.join(" ")))
}

fn format_quick_header(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
    Some(line)
}

fn format_quick_block(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
        let resolved = merge_legacy_op(cond, legacy_raw)?;
        let mut line = format!("block {pattern} drop");
        resolved.push_rule_tokens(&mut line, false);
        Some(line)
    } else {
        let status = if from.is_empty() {
            None
        } else {
            Some(parse_status_opt(from)?)
        };
        let resolved = merge_legacy_op(cond, to)?;
        let mut line = format!("block {pattern}");
        if let Some(code) = status
            && code != 403
        {
            line.push_str(&format!(" status={code}"));
        }
        resolved.push_rule_tokens(&mut line, false);
        Some(line)
    }
}

fn format_quick_cert(pattern: &str, response: bool, from: &str, to: &str) -> Option<String> {
    if from.is_empty() || from.contains('\n') || to.contains('\n') {
        return None;
    }
    let (host_only, _) = split_pattern(pattern);
    let cmd = if response { "client-cert" } else { "cert" };
    let quoted_cert = quote_rule_token(from);
    if to.is_empty() {
        Some(format!("{cmd} {host_only} {quoted_cert}"))
    } else {
        let quoted_key = quote_rule_token(to);
        Some(format!("{cmd} {host_only} {quoted_cert} {quoted_key}"))
    }
}

fn format_quick_upstream(pattern: &str, from: &str, cond: &ReqCond) -> Option<String> {
    if !to_single_line_safe(from) || from.trim().is_empty() {
        return None;
    }
    let target = parse_upstream_target(from.trim())?;
    let mut line = format!("upstream {pattern} {}", quote_rule_token(target.as_str()));
    cond.push_rule_tokens(&mut line, false);
    Some(line)
}

fn to_single_line_safe(text: &str) -> bool {
    !text.contains('\n') && !text.contains('\r')
}

fn format_quick_resolve(pattern: &str, from: &str, to: &str, cond: &ReqCond) -> Option<String> {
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
    Some(match port {
        Some(p) if target_host.contains(':') => format!("resolve {host_only} [{target_host}]:{p}"),
        Some(p) => format!("resolve {host_only} {target_host}:{p}"),
        None => format!("resolve {host_only} {target_host}"),
    })
}

fn format_quick_hook(
    pattern: &str,
    response: bool,
    from: &str,
    to: &str,
    cond: &ReqCond,
) -> Option<String> {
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
    Some(line)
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
