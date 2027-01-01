//! Standalone filter term parsers and matching helpers for session queries.

use super::{Flow, Message, contains_ascii_ignore_case, contains_bytes_ascii_ignore_case};

pub(super) fn starts_with_ignore_ascii(text: &str, prefix: &str) -> bool {
    let text = text.as_bytes();
    let prefix = prefix.as_bytes();
    text.len() >= prefix.len()
        && text
            .iter()
            .zip(prefix)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
}

/// `*.suffix` matches `suffix` or a host that ends in `.suffix`. The byte before
/// the suffix must be a dot, so `notexample.com` does not match `*.example.com`.
fn ends_with_dot_suffix(host: &str, suffix: &str) -> bool {
    let host = host.as_bytes();
    let suffix = suffix.as_bytes();
    if suffix.is_empty() || host.len() <= suffix.len() {
        return false;
    }
    let dot = host.len() - suffix.len() - 1;
    host[dot] == b'.'
        && host[dot + 1..]
            .iter()
            .zip(suffix)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
}

#[inline(always)]
pub(super) fn bytes_contain(bytes: &[u8], keyword: &str) -> bool {
    contains_bytes_ascii_ignore_case(bytes, keyword.as_bytes())
}

pub(super) fn body_group_matches(
    req: &[u8],
    res: &[u8],
    messages: &[Message],
    group: &[String],
) -> bool {
    group.iter().any(|keyword| {
        bytes_contain(req, keyword)
            || bytes_contain(res, keyword)
            || messages.iter().any(|msg| {
                contains_ascii_ignore_case(&msg.text, keyword)
                    || contains_ascii_ignore_case(&msg.kind, keyword)
            })
    })
}

pub(super) fn body_groups_match(
    req: &[u8],
    res: &[u8],
    messages: &[Message],
    groups: &[Vec<String>],
) -> bool {
    if groups.is_empty() {
        return true;
    }
    groups
        .iter()
        .all(|group| body_group_matches(req, res, messages, group))
}

pub(super) fn content_type_matches(flow: &Flow, kinds: &[String]) -> bool {
    flow.response_headers
        .iter()
        .chain(flow.request_headers.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .is_some_and(|(_, value)| {
            kinds
                .iter()
                .any(|kind| contains_ascii_ignore_case(value, kind))
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HeaderTerm {
    Pair { name: String, value: String },
    Keyword(String),
}

fn strip_matching_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(s)
}

fn is_header_name_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn split_header_pair(term: &str, sep: char, reject_url_slash: bool) -> Option<(&str, &str)> {
    let (raw_name, raw_val) = term.split_once(sep)?;
    let name = strip_matching_quotes(raw_name.trim());
    let value = strip_matching_quotes(raw_val.trim());
    if !is_header_name_token(name) || (reject_url_slash && value.starts_with("//")) {
        return None;
    }
    Some((name, value))
}

impl HeaderTerm {
    pub(super) fn parse(raw: &str) -> Self {
        let term = strip_matching_quotes(raw.trim());
        // Prefer `=` over `:` so values containing colons (`x-real-ip=::1`, URLs) keep intact.
        if let Some((name, value)) =
            split_header_pair(term, '=', false).or_else(|| split_header_pair(term, ':', true))
        {
            return Self::Pair {
                name: name.to_string(),
                value: value.to_string(),
            };
        }
        Self::Keyword(term.to_string())
    }

    pub(super) fn matches(&self, flow: &Flow) -> bool {
        let mut headers = flow
            .request_headers
            .iter()
            .chain(flow.response_headers.iter());
        match self {
            Self::Pair { name, value } => headers.any(|(h_name, h_val)| {
                h_name.eq_ignore_ascii_case(name)
                    && (value.is_empty() || contains_ascii_ignore_case(h_val, value))
            }),
            Self::Keyword(kw) => {
                !kw.is_empty()
                    && headers.any(|(h_name, h_val)| {
                        contains_ascii_ignore_case(h_name, kw)
                            || contains_ascii_ignore_case(h_val, kw)
                    })
            }
        }
    }
}

pub(super) const METHODS: &[&str] = &[
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT", "TCP", "TLS",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StatusMatch {
    Exact(u16),
    Class(u16),
    Failed,
}

impl StatusMatch {
    pub(super) fn parse(token: &str) -> Option<Self> {
        let lower = token.trim().to_ascii_lowercase();
        if lower == "fail" || lower == "失败" || lower == "err" || lower == "error" {
            return Some(Self::Failed);
        }
        if let Some(class) = lower.strip_suffix("xx")
            && class.len() == 1
            && let Ok(digit) = class.parse::<u16>()
            && (1..6).contains(&digit)
        {
            return Some(Self::Class(digit));
        }
        if lower.len() == 3
            && lower.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(code) = lower.parse::<u16>()
        {
            return Some(Self::Exact(code));
        }
        None
    }

    pub(super) fn matches(&self, flow: &Flow) -> bool {
        match self {
            Self::Failed => flow.is_failed(),
            Self::Exact(code) => flow.status == Some(*code),
            Self::Class(digit) => flow.status.is_some_and(|code| code / 100 == *digit),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GrpcTerm {
    Code(i32),
    Err,
    Unmatched,
}

impl GrpcTerm {
    pub(super) fn parse(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "err" | "error" | "fail" | "failed" | "失败") {
            return Self::Err;
        }
        if let Some(code) = crate::grpc::parse_grpc_status_code(&lower) {
            return Self::Code(code);
        }
        Self::Unmatched
    }

    pub(super) fn matches(&self, flow: &Flow) -> bool {
        match self {
            Self::Code(code) => crate::grpc::grpc_status(flow) == Some(*code),
            Self::Err => {
                crate::grpc::is_grpc_flow(flow)
                    && (crate::grpc::grpc_status(flow).is_some_and(|c| c != 0)
                        || flow.is_failed()
                        || flow.status.is_some_and(|s| s >= 400))
            }
            Self::Unmatched => false,
        }
    }
}

/// Splits filter text on whitespace while preserving quoted segments (`"..."`).
pub fn split_filter_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if !in_quotes && ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub(super) fn split_or_terms(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if !in_quotes && (ch == '|' || ch == ',') {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_ascii_lowercase());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_ascii_lowercase());
    }
    parts
}

/// Combines a base setup filter and a secondary list filter into a two-stage
/// filter string (`\n`-separated) so the secondary filter narrows down the
/// results of the base filter.
pub fn combine_filters(base: &str, secondary: &str) -> String {
    let b = base.trim();
    let s = secondary.trim();
    match (b.is_empty(), s.is_empty()) {
        (true, true) => String::new(),
        (false, true) => b.to_string(),
        (true, false) => s.to_string(),
        (false, false) => format!("{b}\n{s}"),
    }
}

/// Joins `|` tokens separated by spaces (`a | b` -> `a|b`) so whitespace
/// splitting keeps an OR group together.
pub fn normalize_filter_pipes(filter: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut join_next = false;
    for raw in split_filter_words(filter) {
        if raw == "|" {
            join_next = true;
            continue;
        }
        if let Some(rest) = raw.strip_prefix('|') {
            if let Some(last) = tokens.last_mut() {
                last.push('|');
                last.push_str(rest);
            } else if !rest.is_empty() {
                tokens.push(rest.to_string());
            }
            join_next = raw.ends_with('|');
            continue;
        }
        if join_next {
            if let Some(last) = tokens.last_mut() {
                if !last.ends_with('|') {
                    last.push('|');
                }
                last.push_str(&raw);
            } else {
                tokens.push(raw);
            }
            join_next = tokens.last().is_some_and(|t| t.ends_with('|'));
            continue;
        }
        join_next = raw.ends_with('|');
        tokens.push(raw);
    }
    tokens.join(" ")
}

fn glob_ascii_ignore_case(text: &str, pattern: &str) -> bool {
    let t = text.as_bytes();
    let p = pattern.as_bytes();
    let (mut ti, mut pi) = (0, 0);
    let (mut star_pi, mut match_ti) = (None, 0);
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

pub(super) fn host_matches(host: &str, pattern: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return !suffix.contains('*') && ends_with_dot_suffix(host, suffix);
    }
    if pattern.contains('*') {
        return glob_ascii_ignore_case(host, pattern);
    }
    host.eq_ignore_ascii_case(pattern)
}

pub(super) fn path_prefix_matches(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return true;
    }
    if starts_with_ignore_ascii(path, prefix) {
        return true;
    }
    if prefix.starts_with('/') {
        return false;
    }
    path.strip_prefix('/')
        .is_some_and(|rest| starts_with_ignore_ascii(rest, prefix))
}

fn unquote_rule_segment(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner.replace("\\\"", "\"")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuleTerm {
    AnyHit,
    LineIndex(usize),
    KindAndTarget { group: String, line_no: usize },
    Plain(String),
}

impl RuleTerm {
    pub(super) fn parse(term: &str) -> Self {
        let clean = term.trim().trim_start_matches('#');
        if clean.is_empty() {
            return Self::AnyHit;
        }
        if let Ok(line_no) = clean.parse::<usize>() {
            return Self::LineIndex(line_no);
        }
        if let Some((group, line_part)) = clean.rsplit_once(':')
            && !group.is_empty()
            && let Ok(line_no) = line_part.trim_start_matches('#').parse::<usize>()
            && line_no > 0
        {
            return Self::KindAndTarget {
                group: unquote_rule_segment(group),
                line_no,
            };
        }
        Self::Plain(unquote_rule_segment(clean))
    }

    pub(super) fn matches(&self, flow: &Flow) -> bool {
        match self {
            Self::AnyHit => !flow.rule_hits.is_empty() || !flow.rule_hit.is_empty(),
            Self::LineIndex(line_no) => {
                *line_no > 0 && flow.rule_hits.iter().any(|h| h.line_no == *line_no)
            }
            Self::KindAndTarget { group, line_no } => flow.rule_hits.iter().any(|h| {
                h.line_no == *line_no
                    && h.group_name
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(group))
            }),
            Self::Plain(target) => {
                flow.rule_hits.iter().any(|h| {
                    h.verb.eq_ignore_ascii_case(target)
                        || h.group_name
                            .as_deref()
                            .is_some_and(|g| g.eq_ignore_ascii_case(target))
                }) || flow
                    .rule_hit
                    .split_whitespace()
                    .any(|w| w.eq_ignore_ascii_case(target))
            }
        }
    }
}

pub(super) fn comment_has_repeat_id(comment: &str, id_str: &str) -> bool {
    let bytes = comment.as_bytes();
    let tag = b"repeat:";
    let id = id_str.as_bytes();
    if id.is_empty() || bytes.len() < tag.len() + id.len() {
        return false;
    }
    let last = bytes.len() - tag.len() - id.len();
    for i in 0..=last {
        if !bytes[i..i + tag.len()]
            .iter()
            .zip(tag)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
        {
            continue;
        }
        let after = i + tag.len();
        if !bytes[after..after + id.len()]
            .iter()
            .zip(id)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
        {
            continue;
        }
        let end = after + id.len();
        if end == bytes.len() || !bytes[end].is_ascii_digit() {
            return true;
        }
    }
    false
}

pub(super) fn u64_eq_digits(n: u64, digits: &str) -> bool {
    let digits = digits.as_bytes();
    if digits.is_empty() || !digits.iter().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let mut buf = [0u8; 20];
    let mut value = n;
    let mut index = buf.len();
    loop {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    digits == &buf[index..]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClientIpTerm {
    raw: String,
    spaced: Option<String>,
}

impl ClientIpTerm {
    pub(super) fn parse(raw: String) -> Self {
        let spaced = raw.contains('_').then(|| raw.replace('_', " "));
        Self { raw, spaced }
    }

    pub(super) fn matches(&self, client_ip: &str) -> bool {
        if client_ip.is_empty() {
            return false;
        }
        if contains_ascii_ignore_case(client_ip, &self.raw) {
            return true;
        }
        self.spaced
            .as_deref()
            .is_some_and(|spaced| contains_ascii_ignore_case(client_ip, spaced))
    }
}
