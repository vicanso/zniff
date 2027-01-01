//! Rule evaluation, hit attribution, and header/query/body/JSON mutation helpers.

use std::time::Duration;

use crate::rules_cond::ReqMatchCtx;

use super::parse_tokens::parse_json_path;
use super::{
    Action, AttributedRule, DELAY_CAP, Effect, HeaderOp, HookMode, HookSpec, JsonOp, QueryOp, Rule,
};

fn rule_verb_and_terminal(rule: &Rule) -> Option<(&'static str, bool)> {
    match rule {
        Rule::MapLocal { .. } => Some(("map-local", true)),
        Rule::ReplayHar { .. } => Some(("replay-har", true)),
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
        Rule::Upstream { .. } => Some(("upstream", false)),
        Rule::Proto { .. } | Rule::WsReplace { .. } => None,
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
        if rule.matches_request(ctx) {
            apply_rule_to_effect(&mut effect, rule);
        }
    }
    effect
}

fn apply_rule_to_effect(effect: &mut Effect, rule: &Rule) {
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
        } => effect.query_ops.push(if *remove {
            QueryOp::Remove { name: name.clone() }
        } else {
            QueryOp::Set {
                name: name.clone(),
                value: value.clone(),
            }
        }),
        Rule::Cors { .. } => effect.cors = true,
        Rule::NoCache { .. } => apply_no_cache_ops(effect),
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
        Rule::Hook {
            target,
            phase,
            mode: HookMode::Mutate,
            timeout,
            ..
        } => effect.hooks.push(HookSpec {
            target: target.clone(),
            phase: *phase,
            mode: HookMode::Mutate,
            timeout: *timeout,
        }),
        _ => apply_terminal_rule_to_effect(effect, rule),
    }
}

fn apply_terminal_rule_to_effect(effect: &mut Effect, rule: &Rule) {
    if effect.action.is_some() {
        return;
    }
    match rule {
        Rule::MapLocal {
            path_prefix,
            file,
            status,
            delay,
            fallback,
            ..
        } => {
            effect.delay = cap_delay(effect.delay.saturating_add(*delay));
            effect.action = Some(Action::MapLocal {
                path_prefix: path_prefix.clone(),
                file: file.clone(),
                status: status.unwrap_or(200),
                fallback: *fallback,
            });
        }
        Rule::ReplayHar {
            path_prefix,
            file,
            fallback,
            ..
        } => {
            effect.action = Some(Action::ReplayHar {
                path_prefix: path_prefix.clone(),
                file: file.clone(),
                fallback: *fallback,
            });
        }
        Rule::MapRemote {
            url, path_prefix, ..
        } => {
            effect.action = Some(Action::MapRemote {
                url: url.clone(),
                path_prefix: path_prefix.clone(),
            });
        }
        Rule::Break { cond, .. } => {
            effect.action = Some(Action::BreakRequest(cond.to_break_condition()));
        }
        Rule::BreakResponse { cond, .. } => {
            effect.action = Some(Action::BreakResponse(cond.clone()));
        }
        Rule::Block {
            drop_conn, status, ..
        } => {
            effect.action = Some(Action::Block {
                drop_conn: *drop_conn,
                status: *status,
            });
        }
        Rule::WsReplace { .. } => {}
        _ => {}
    }
}

/// Applies all matching `ws-replace` rules sequentially to a UTF-8 WebSocket text
/// frame (`opcode == 0x1`) for `(host, path, direction)`, returning the rewritten
/// string and attributed `RuleHit` entries when any `from` matched.
pub fn apply_ws_replace(
    rules: &[AttributedRule],
    host: &str,
    path: &str,
    direction: crate::session::Direction,
    text: &str,
) -> Option<(String, Vec<crate::session::RuleHit>)> {
    let mut current: Option<String> = None;
    let mut hits: Vec<crate::session::RuleHit> = Vec::new();
    for entry in rules {
        let Rule::WsReplace {
            direction: ws_dir,
            from,
            to,
            ..
        } = &entry.rule
        else {
            continue;
        };
        if !ws_dir.matches(direction) || !entry.rule.matches_location(host, path) {
            continue;
        }
        let haystack = current.as_deref().unwrap_or(text);
        if haystack.contains(from.as_str()) {
            current = Some(haystack.replace(from.as_str(), to.as_str()));
            if hits.len() < crate::session::MAX_RULE_HITS {
                hits.push(crate::session::RuleHit {
                    group_name: entry.group_name.clone(),
                    line_no: entry.line_no,
                    verb: "ws-replace".to_string(),
                });
            }
        }
    }
    current.map(|rewritten| (rewritten, hits))
}

fn apply_no_cache_ops(effect: &mut Effect) {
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
