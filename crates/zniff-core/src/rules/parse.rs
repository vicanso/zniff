//! Per-line DSL rule parser and syntax validator.

use std::path::PathBuf;
use std::time::Duration;

use crate::rules_cond::{
    BreakCondition, ReqCond, parse_header_cond_opt, parse_req_cond_tokens, split_trailing_req_cond,
    try_apply_req_cond_token,
};

use super::matcher::split_pattern;
use super::parse_tokens::{
    next_rule_token, parse_delay, parse_hook_options, parse_hook_target, parse_json_path,
    parse_json_rule_value, parse_resolve_target, parse_status_opt, parse_throttle_tokens,
    parse_upstream_target, rule_tokens, strip_rule_comment, unquote_optional,
};
use super::{Rule, WsDirection};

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

pub(super) fn parse_line(line: &str) -> Option<Rule> {
    let (kind, rest) = next_rule_token(line)?;
    let (pattern, rest) = next_rule_token(rest)?;
    let (host, path_prefix) = split_pattern(&pattern);
    match kind.as_str() {
        "map-local" => parse_map_local_rule(host, path_prefix, rest),
        "replay-har" => parse_replay_har_rule(host, path_prefix, rest),
        "map-remote" => parse_map_remote_rule(host, path_prefix, rest),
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
        "cert" => parse_cert_like_rule(host, rest, false),
        "client-cert" | "mtls" => parse_cert_like_rule(host, rest, true),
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
        "webhook" => parse_webhook_rule(host, path_prefix, rest),
        "proto" => parse_proto_rule(host, path_prefix, rest),
        "upstream" => parse_upstream_rule(host, path_prefix, rest),
        "header" => parse_header_rule(host, path_prefix, rest),
        "query" => parse_query_rule(host, path_prefix, rest),
        "cors" => rest
            .trim()
            .is_empty()
            .then_some(Rule::Cors { host, path_prefix }),
        "no-cache" | "nocache" => {
            let tokens = rule_tokens(rest)?;
            let cond = parse_req_cond_tokens(&tokens)?;
            Some(Rule::NoCache {
                host,
                path_prefix,
                cond,
            })
        }
        "block" => parse_block_rule(host, path_prefix, rest),
        "replace" => parse_replace_rule(host, path_prefix, rest),
        "ws-replace" => parse_ws_replace_rule(host, path_prefix, rest),
        "json" => parse_json_rule(host, path_prefix, rest),
        _ => None,
    }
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

fn parse_replay_har_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let tokens = rule_tokens(rest)?;
    let mut file: Option<PathBuf> = None;
    let mut cond = ReqCond::default();
    let mut fallback = false;
    for token in tokens {
        if token.eq_ignore_ascii_case("fallback")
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
                Ok(false) if file.is_none() && !token.trim().is_empty() => {
                    file = Some(PathBuf::from(token));
                }
                _ => return None,
            }
        }
    }
    Some(Rule::ReplayHar {
        host,
        path_prefix,
        file: file?,
        cond,
        fallback,
    })
}

fn parse_map_remote_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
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

fn parse_upstream_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let tokens = rule_tokens(rest)?;
    let mut target = None;
    let mut cond = ReqCond::default();
    for token in tokens {
        match try_apply_req_cond_token(&mut cond, &token, true) {
            Ok(true) => {}
            Ok(false) if target.is_none() => {
                target = Some(parse_upstream_target(&token)?);
            }
            _ => return None,
        }
    }
    Some(Rule::Upstream {
        host,
        path_prefix,
        target: target?,
        cond,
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

fn parse_cert_like_rule(host: String, rest: &str, client_cert: bool) -> Option<Rule> {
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
    if client_cert {
        Some(Rule::ClientCert {
            host,
            cert_path,
            key_path,
        })
    } else {
        Some(Rule::Cert {
            host,
            cert_path,
            key_path,
        })
    }
}

fn parse_webhook_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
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

fn parse_proto_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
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

fn parse_block_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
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

fn split_arrow_from_to(rest: &str) -> Option<(String, &str)> {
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
    Some((from, raw_to.trim()))
}

fn parse_replace_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (side, rest) = next_rule_token(rest)?;
    let (from, raw_to) = split_arrow_from_to(rest)?;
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

fn parse_ws_replace_rule(host: String, path_prefix: String, rest: &str) -> Option<Rule> {
    let (side, rest) = next_rule_token(rest)?;
    let direction = match side.as_str() {
        "req" | "request" => WsDirection::Req,
        "res" | "response" => WsDirection::Res,
        "both" => WsDirection::Both,
        _ => return None,
    };
    let (from, raw_to) = split_arrow_from_to(rest)?;
    let to = if raw_to.is_empty() {
        String::new()
    } else if raw_to.starts_with('"') {
        let (token, after_to) = next_rule_token(raw_to)?;
        if !after_to.trim().is_empty() {
            return None;
        }
        token
    } else {
        unquote_optional(raw_to)?
    };
    Some(Rule::WsReplace {
        host,
        path_prefix,
        direction,
        from,
        to,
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
