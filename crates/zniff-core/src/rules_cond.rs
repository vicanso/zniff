//! Request-side matching conditions (`body=`, `header=`, `op=`) and response
//! breakpoint conditions shared across rule parsing, evaluation, and dry-run.

use crate::rules::{op_matches, quote_rule_token};

/// Optional header and/or body substring filter for breakpoints (`BreakCondition`)
/// and response-side checks. No regex; case-insensitive header name/value substring
/// match and UTF-8 body substring match bounded by [`crate::session::BODY_CAP`] (1 MB).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BreakCondition {
    /// `(header_name, value_substring)` parsed from `header=<k:v>` (or `header=<k>` for presence).
    pub header: Option<(String, String)>,
    /// UTF-8 substring parsed from `body=<substr>`.
    pub body: Option<String>,
}

impl BreakCondition {
    pub fn needs_body(&self) -> bool {
        self.body.is_some()
    }

    pub fn matches_headers(&self, headers: &[(String, String)]) -> bool {
        header_cond_matches(self.header.as_ref(), headers)
    }

    pub fn matches_body(&self, body: &[u8]) -> bool {
        self.matches_body_capped(body, crate::session::BODY_CAP)
    }

    pub fn matches_body_capped(&self, body: &[u8], cap: usize) -> bool {
        body_cond_matches_capped(self.body.as_deref(), body, cap)
    }

    pub fn format_header_spec(&self) -> String {
        format_header_pair(self.header.as_ref())
    }
}

/// Request-side matching conditions shared across request-evaluated rules:
/// GraphQL `op=`/`operation=`, `header=`/`req-header=`, and `body=`/`req-body=`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReqCond {
    pub op: Option<String>,
    /// `(header_name, value_substring)` parsed from `header=<k[:v]>` or `req-header=<k[:v]>`.
    pub header: Option<(String, String)>,
    /// UTF-8 substring parsed from `body=<substr>` or `req-body=<substr>` (bounded by `BODY_CAP` = 1 MB).
    pub body: Option<String>,
}

/// Request attributes passed when evaluating request-conditioned rules.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReqMatchCtx<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub headers: &'a [(String, String)],
    /// Decoded request body bytes (`Some(&[])` when empty), or `None` when body
    /// exceeded `1 MB` or was not buffered before matching.
    pub body: Option<&'a [u8]>,
    pub ops: &'a [String],
}

impl<'a> ReqMatchCtx<'a> {
    /// Builds a minimal context carrying only host, path, and GraphQL operations
    /// (with empty headers and an empty buffered body) for legacy `*_with_ops` callers.
    pub fn from_ops(host: &'a str, path: &'a str, ops: &'a [String]) -> Self {
        Self {
            host,
            path,
            headers: &[],
            body: Some(&[]),
            ops,
        }
    }
}

impl ReqCond {
    pub fn is_empty(&self) -> bool {
        self.op.is_none() && self.header.is_none() && self.body.is_none()
    }

    pub fn needs_body(&self) -> bool {
        self.body.is_some()
    }

    pub fn needs_op(&self) -> bool {
        self.op.is_some()
    }

    pub fn to_break_condition(&self) -> BreakCondition {
        BreakCondition {
            header: self.header.clone(),
            body: self.body.clone(),
        }
    }

    pub fn format_header_spec(&self) -> String {
        format_header_pair(self.header.as_ref())
    }

    pub fn matches(&self, ctx: &ReqMatchCtx<'_>) -> bool {
        if let Some(op_pat) = &self.op
            && !op_matches(op_pat, ctx.ops)
        {
            return false;
        }
        if !header_cond_matches(self.header.as_ref(), ctx.headers) {
            return false;
        }
        if let Some(substr) = &self.body {
            let Some(body) = ctx.body else {
                return false;
            };
            if !body_cond_matches_capped(Some(substr.as_str()), body, crate::session::MAX_BODY_CAP)
            {
                return false;
            }
        }
        true
    }

    /// Appends serialized condition tokens onto `out` in canonical `header`, `body`, `op` order.
    pub fn push_rule_tokens(&self, out: &mut String, explicit_req_prefix: bool) {
        if self.header.is_some() {
            let spec = self.format_header_spec();
            let prefix = if explicit_req_prefix {
                "req-header="
            } else {
                "header="
            };
            out.push(' ');
            out.push_str(&quote_rule_token(&format!("{prefix}{spec}")));
        }
        if let Some(body) = &self.body {
            let prefix = if explicit_req_prefix {
                "req-body="
            } else {
                "body="
            };
            out.push(' ');
            out.push_str(&quote_rule_token(&format!("{prefix}{body}")));
        }
        if let Some(op) = &self.op {
            out.push_str(&format!(" op={op}"));
        }
    }
}

fn format_header_pair(pair: Option<&(String, String)>) -> String {
    match pair {
        Some((k, v)) if !v.is_empty() => format!("{k}:{v}"),
        Some((k, _)) => k.clone(),
        None => String::new(),
    }
}

fn header_cond_matches(cond: Option<&(String, String)>, headers: &[(String, String)]) -> bool {
    let Some((name, val_sub)) = cond else {
        return true;
    };
    headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case(name)
            && (val_sub.is_empty() || crate::session::contains_ascii_ignore_case(v, val_sub))
    })
}

fn body_cond_matches_capped(substr: Option<&str>, body: &[u8], cap: usize) -> bool {
    let Some(substr) = substr else {
        return true;
    };
    let cap = cap.min(crate::session::MAX_BODY_CAP);
    let capped = if body.len() > cap { &body[..cap] } else { body };
    memchr::memmem::find(capped, substr.as_bytes()).is_some()
}

pub(crate) fn parse_op_opt(text: &str) -> Option<String> {
    let raw = text
        .trim()
        .strip_prefix("op=")
        .or_else(|| text.trim().strip_prefix("operation="))
        .unwrap_or(text.trim())
        .trim();
    if raw.is_empty() || raw.contains(char::is_whitespace) {
        return None;
    }
    Some(raw.to_string())
}

pub(crate) fn parse_header_cond_opt(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (name, value) = match trimmed.split_once(':') {
        Some((k, v)) => (k.trim(), v.trim()),
        None => (trimmed, ""),
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    Some((name.to_string(), value.to_string()))
}

/// Attempts to consume one decoded rule token into `cond`.
///
/// Returns `Ok(true)` if consumed, `Ok(false)` if `token` does not use a condition prefix,
/// or `Err(())` if a condition prefix was present with duplicate or malformed syntax.
pub(crate) fn try_apply_req_cond_token(
    cond: &mut ReqCond,
    token: &str,
    allow_bare_body_header: bool,
) -> Result<bool, ()> {
    if let Some(op_str) = token
        .strip_prefix("op=")
        .or_else(|| token.strip_prefix("operation="))
    {
        if cond.op.is_some() {
            return Err(());
        }
        cond.op = Some(parse_op_opt(op_str).ok_or(())?);
        return Ok(true);
    }
    let hdr_opt = token.strip_prefix("req-header=").or_else(|| {
        allow_bare_body_header
            .then(|| token.strip_prefix("header="))
            .flatten()
    });
    if let Some(hdr_str) = hdr_opt {
        if cond.header.is_some() {
            return Err(());
        }
        cond.header = Some(parse_header_cond_opt(hdr_str).ok_or(())?);
        return Ok(true);
    }
    let body_opt = token.strip_prefix("req-body=").or_else(|| {
        allow_bare_body_header
            .then(|| token.strip_prefix("body="))
            .flatten()
    });
    if let Some(body_str) = body_opt {
        if cond.body.is_some() || body_str.is_empty() {
            return Err(());
        }
        cond.body = Some(body_str.to_string());
        return Ok(true);
    }
    Ok(false)
}

pub(crate) fn parse_req_cond_tokens(tokens: &[String]) -> Option<ReqCond> {
    let mut cond = ReqCond::default();
    for token in tokens {
        match try_apply_req_cond_token(&mut cond, token, true) {
            Ok(true) => {}
            _ => return None,
        }
    }
    Some(cond)
}

/// Scans `text` left-to-right tracking top-level `"..."` quote spans (matching
/// `rules::strip_rule_comment` escape behavior) and returns `Some(last_start)`
/// only when at least one non-whitespace value token precedes `last_start`.
fn trailing_token_start_with_prefix(text: &str) -> Option<usize> {
    let mut in_quotes = false;
    let mut escaped = false;
    let mut quote_start = 0usize;
    let mut in_token = false;
    let mut token_count = 0usize;
    let mut last_start = 0usize;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(idx, ch)) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes {
            if ch == '\\' {
                if let Some(&(_, '"')) = chars.get(i + 1) {
                    let rest = &text[idx + 2..];
                    let at_boundary = rest.is_empty() || rest.starts_with(char::is_whitespace);
                    if at_boundary
                        && crate::rules::is_windows_path_start(&text[quote_start..])
                        && !crate::rules::has_subsequent_closing_quote(rest)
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
        if ch.is_whitespace() {
            in_token = false;
            continue;
        }
        if !in_token {
            in_token = true;
            token_count += 1;
            last_start = idx;
        }
        if ch == '"' {
            in_quotes = true;
            quote_start = idx + 1;
        }
    }
    (token_count >= 2).then_some(last_start)
}

/// Peels trailing `op=`, `header=`/`req-header=`, and `body=`/`req-body=` tokens
/// from an unquoted value tail while requiring a non-empty value prefix before
/// any peeled token.
pub(crate) fn split_trailing_req_cond(text: &str) -> Option<(&str, ReqCond)> {
    let mut cur = text.trim();
    let mut cond = ReqCond::default();
    if cur.is_empty() {
        return Some(("", cond));
    }
    while let Some(last_start) = trailing_token_start_with_prefix(cur) {
        let raw_tok = &cur[last_start..];
        let Some((decoded, rest)) = crate::rules::next_rule_token(raw_tok) else {
            break;
        };
        if !rest.trim().is_empty() {
            break;
        }
        match try_apply_req_cond_token(&mut cond, &decoded, true) {
            Ok(true) => {
                cur = cur[..last_start].trim_end();
            }
            Ok(false) => break,
            Err(()) => return None,
        }
    }
    Some((cur, cond))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{JsonOp, apply_json_ops, host_matches, op_matches, path_matches};

    #[test]
    fn zero_alloc_cond_host_path_op_and_json_noop_checks() {
        let cond = BreakCondition {
            header: Some(("X-Env".into(), "Staging".into())),
            body: Some("needle_42".into()),
        };
        assert!(cond.matches_headers(&[("x-env".into(), "prod-staging-us".into())]));
        assert!(!cond.matches_headers(&[("x-env".into(), "prod".into())]));
        assert!(cond.matches_body(b"\xff\x00prefix-needle_42-suffix\xfe"));
        assert!(!cond.matches_body(b"\xff\x00NEEDLE_42\xfe"));

        assert!(host_matches("*.VICANSO.DEV", "api.vicanso.dev."));
        assert!(!host_matches("*.vicanso.dev", "vicanso.dev"));
        assert!(host_matches("[::1]", "::1"));
        assert!(!host_matches("a.vicanso.dev", "测".repeat(4).as_str()));

        assert!(path_matches("/v1/orders/", "/v1/orders?page=2"));
        assert!(path_matches("v1/orders", "/v1/orders/99"));
        assert!(!path_matches("/v1/orders", "/v1/orders2"));
        assert!(path_matches("/", "/anything"));

        assert!(op_matches("*Cart*|GetUser", &["MutateCart".into()]));
        assert!(!op_matches("GetUser", &["MutateCart".into()]));

        let body = br#"{"a":{"b":1},"arr":[10,20]}"#;
        let noop_ops = [
            JsonOp::Set {
                path: "/a/b".into(),
                value: serde_json::json!(1),
            },
            JsonOp::Set {
                path: "/arr/0".into(),
                value: serde_json::json!(10),
            },
            JsonOp::Remove {
                path: "/missing".into(),
            },
        ];
        assert_eq!(apply_json_ops(body, &noop_ops).unwrap(), None);
        let change_ops = [JsonOp::Set {
            path: "/a/b".into(),
            value: serde_json::json!(2),
        }];
        let updated = apply_json_ops(body, &change_ops).unwrap().unwrap();
        let val: serde_json::Value = serde_json::from_slice(&updated).unwrap();
        assert_eq!(val["a"]["b"], 2);
    }
}
