//! Filter box prefix & value autocomplete from current session + inline syntax validation (D2).

#[allow(unused_imports)]
use crate::prelude::*;

const CATALOG_CAP: usize = 24;
const SUGGESTION_CAP: usize = 8;

/// Session-derived values used to suggest filter completions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilterSuggestionsCatalog {
    pub hosts: Vec<String>,
    pub statuses: Vec<String>,
    pub grpc_statuses: Vec<String>,
    pub colors: Vec<String>,
    pub apps: Vec<String>,
    pub graphql_ops: Vec<String>,
    pub methods: Vec<String>,
    pub rule_tokens: Vec<String>,
    pub markers: Vec<String>,
    /// Per-rule-line hit counts keyed by `(lowercase_group_name, 1-based line_no)`.
    pub rule_line_hits: HashMap<(Option<String>, usize), usize>,
}

impl FilterSuggestionsCatalog {
    pub fn hits_for_rule_line(&self, group_name: Option<&str>, line_no: usize) -> usize {
        if line_no == 0 {
            return 0;
        }
        let key = (group_name.map(str::to_ascii_lowercase), line_no);
        self.rule_line_hits.get(&key).copied().unwrap_or(0)
    }

    pub fn from_flows<'a>(
        flows: impl IntoIterator<Item = &'a session::Flow>,
        facets: &session::SessionFacets,
    ) -> Self {
        let take_labels = |items: &[session::FacetEntry]| -> Vec<String> {
            items
                .iter()
                .take(CATALOG_CAP)
                .map(|e| e.label.clone())
                .collect()
        };
        let hosts = take_labels(&facets.domains);
        let apps: Vec<String> = facets
            .apps
            .iter()
            .take(CATALOG_CAP)
            .map(|e| e.token.clone())
            .collect();
        let mut status_counts: HashMap<u16, usize> = HashMap::new();
        let mut grpc_counts: HashMap<i32, usize> = HashMap::new();
        let mut grpc_err_count: usize = 0;
        let mut err_count: usize = 0;
        let (mut method_counts, mut op_counts, mut rule_token_counts, mut color_counts) = (
            HashMap::<String, usize>::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
        );
        let mut rule_line_hits = HashMap::new();
        let mut markers: Vec<String> = Vec::new();

        for flow in flows {
            if flow.is_marker() {
                let label = flow.path.trim();
                if !label.is_empty() && !markers.iter().any(|m| m.eq_ignore_ascii_case(label)) {
                    markers.push(label.to_string());
                }
                continue;
            }
            if let Some(code) = flow.status {
                *status_counts.entry(code).or_default() += 1;
            } else if flow.error.is_some() {
                err_count += 1;
            }
            if zniff_core::grpc::is_grpc_flow(flow) {
                if let Some(code) = zniff_core::grpc::grpc_status(flow) {
                    *grpc_counts.entry(code).or_default() += 1;
                    if code != 0 {
                        grpc_err_count += 1;
                    }
                } else if flow.is_failed() || flow.status.is_some_and(|s| s >= 400) {
                    grpc_err_count += 1;
                }
            }
            let method = flow.method.trim();
            if !method.is_empty() {
                if method.bytes().any(|b| b.is_ascii_lowercase()) {
                    *method_counts
                        .entry(method.to_ascii_uppercase())
                        .or_default() += 1;
                } else if let Some(count) = method_counts.get_mut(method) {
                    *count += 1;
                } else {
                    method_counts.insert(method.to_string(), 1);
                }
            }
            if !flow.request_body.is_empty() || flow.path.contains('?') {
                for op in present::graphql_operations(&flow.path, &flow.request_body) {
                    if !op.is_empty() {
                        *op_counts.entry(op).or_default() += 1;
                    }
                }
            }
            record_flow_rule_hits(flow, &mut rule_token_counts, &mut rule_line_hits);
            if let Some(c) = flow.flow_color() {
                *color_counts.entry(c.as_str().to_string()).or_default() += 1;
            }
        }

        let mut status_items: Vec<(String, usize)> = status_counts
            .into_iter()
            .map(|(code, count)| (code.to_string(), count))
            .collect();
        if err_count > 0 {
            status_items.push(("err".to_string(), err_count));
        }
        let mut grpc_items: Vec<(String, usize)> = grpc_counts
            .into_iter()
            .map(|(code, count)| (code.to_string(), count))
            .collect();
        if grpc_err_count > 0 {
            grpc_items.push(("err".to_string(), grpc_err_count));
        }

        Self {
            hosts,
            statuses: sort_count_items(status_items),
            grpc_statuses: sort_count_items(grpc_items),
            colors: sort_counts(color_counts),
            apps,
            graphql_ops: sort_counts(op_counts),
            methods: sort_counts(method_counts),
            rule_tokens: sort_counts(rule_token_counts),
            markers,
            rule_line_hits,
        }
    }
}

fn record_flow_rule_hits(
    flow: &session::Flow,
    rule_token_counts: &mut HashMap<String, usize>,
    rule_line_hits: &mut HashMap<(Option<String>, usize), usize>,
) {
    if !flow.rule_hits.is_empty() {
        for hit in &flow.rule_hits {
            if !hit.verb.is_empty() {
                *rule_token_counts.entry(hit.verb.clone()).or_default() += 1;
            }
            if hit.line_no > 0 {
                let key = (
                    hit.group_name.as_deref().map(str::to_ascii_lowercase),
                    hit.line_no,
                );
                *rule_line_hits.entry(key).or_default() += 1;
                let line_tok = match hit.group_name.as_deref() {
                    Some(g) => format!("{g}:{}", hit.line_no),
                    None => hit.line_no.to_string(),
                };
                *rule_token_counts.entry(line_tok).or_default() += 1;
            }
        }
    } else if !flow.rule_hit.is_empty() {
        for verb in flow.rule_hit.split_whitespace() {
            *rule_token_counts.entry(verb.to_string()).or_default() += 1;
        }
    }
}

fn sort_count_items(mut items: Vec<(String, usize)>) -> Vec<String> {
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
        .into_iter()
        .take(CATALOG_CAP)
        .map(|(k, _)| k)
        .collect()
}

fn sort_counts(map: HashMap<String, usize>) -> Vec<String> {
    sort_count_items(map.into_iter().collect())
}

struct PrefixMeta {
    prefix: &'static str,
    zh: &'static str,
    en: &'static str,
    flag_only: bool,
    canonical: bool,
}

fn parse_prefix(raw: &'static str) -> PrefixMeta {
    let (flag_only, rest) = raw.strip_prefix('!').map_or((false, raw), |r| (true, r));
    let (canonical, rest) = rest.strip_prefix('@').map_or((true, rest), |r| (false, r));
    let mut p = rest.splitn(3, '|');
    PrefixMeta {
        prefix: p.next().unwrap_or(""),
        zh: p.next().unwrap_or(""),
        en: p.next().unwrap_or(""),
        flag_only,
        canonical,
    }
}

fn prefix_specs() -> impl Iterator<Item = PrefixMeta> {
    PREFIX_SPECS.iter().copied().map(parse_prefix)
}

const PREFIX_SPECS: &[&str] = &[
    "host:|精确或通配域名|Exact or wildcard host",
    "path:|路径前缀|Path prefix",
    "status:|状态码 / 2xx-5xx / err|Status code / 2xx-5xx / err",
    "grpc:|gRPC 状态（ok, err, 0–16, NOT_FOUND…）|gRPC status (ok, err, 0–16, NOT_FOUND…)",
    "method:|HTTP 方法|HTTP method",
    "type:|内容类型（json, html…）|Content-Type (json, html…)",
    "app:|来源应用或客户端 IP|Source app or client IP",
    "color:|标记颜色（red, orange, yellow, green, blue, purple, any）|Highlight color (red, orange, yellow, green, blue, purple, any)",
    "op:|GraphQL 操作名或类型（query, mutation, subscription）|GraphQL operation name or kind (query, mutation, subscription)",
    "body:|请求/响应正文或 WS 消息|Request/response body or WS",
    "header:|请求/响应头（关键词或 name=val / name:val）|Header (keyword or name=val / name:val)",
    "note:|流量备注|Flow comment / note",
    "repeat:|批量重放批次或源 ID|Batch repeat tag or source ID",
    "rule:|命中的规则行号或动词|Matched rule line or verb",
    "mark:|会话时间标记段|Session marker section",
    "!pin:|仅看星标流量|Pinned flows only",
    "!slow:|仅看耗时 ≥ 1s 流量|Slow flows (≥ 1s) only",
    "mute:|排除域名或关键词|Exclude host or keyword",
    "@domain:|同 host:|Alias for host:",
    "@ct:|同 type:|Alias for type:",
    "@client:|同 app:|Alias for app:",
    "@proc:|同 app:|Alias for app:",
    "@ip:|同 app:|Alias for app:",
    "@gql:|同 op:|Alias for op:",
    "@operation:|同 op:|Alias for op:",
    "@comment:|同 note:|Alias for note:",
];

const STANDARD_STATUSES: &[&str] = &["2xx", "3xx", "4xx", "5xx", "err", "200", "404", "500"];
const STANDARD_GRPC_STATUSES: &[&str] = &[
    "ok", "err", "0", "1", "3", "4", "5", "7", "12", "13", "14", "16",
];
const STANDARD_COLORS: &[&str] = &["red", "orange", "yellow", "green", "blue", "purple", "any"];
const STANDARD_GRAPHQL_KINDS: &[&str] = &["query", "mutation", "subscription"];
const STANDARD_METHODS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "OPTIONS", "HEAD", "TCP", "TLS",
];
const STANDARD_TYPES: &[&str] = &[
    "json", "html", "xml", "text", "js", "css", "image", "grpc", "protobuf", "ws", "sse",
];
const STANDARD_RULE_VERBS: &[&str] = &[
    "replace",
    "map-local",
    "map-remote",
    "replay-har",
    "header",
    "break",
    "break-res",
    "block",
    "delay",
    "cors",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterSyntaxErrorKind {
    UnknownPrefix(String),
    InvalidStatus(String),
    InvalidGrpc(String),
    InvalidColor(String),
    MissingValue(String),
    UnexpectedValue(String),
    EmptyOrSegment(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterSyntaxError {
    pub token: String,
    pub kind: FilterSyntaxErrorKind,
}

fn is_known_prefix(prefix_with_colon: &str, negated: bool) -> Option<PrefixMeta> {
    if negated && prefix_with_colon == "mute:" {
        return None;
    }
    prefix_specs().find(|spec| spec.prefix == prefix_with_colon)
}

fn is_valid_status_term(term: &str) -> bool {
    let lower = term.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "err" | "error" | "fail" | "failed" | "失败" | "1xx" | "2xx" | "3xx" | "4xx" | "5xx"
    ) || lower
        .parse::<u16>()
        .is_ok_and(|code| (100..=599).contains(&code))
}

fn is_valid_grpc_term(term: &str) -> bool {
    let lower = term.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "err" | "error" | "fail" | "failed" | "失败")
        || zniff_core::grpc::parse_grpc_status_code(&lower).is_some()
}

fn is_valid_color_term(term: &str) -> bool {
    let trimmed = term.trim();
    let lower = trimmed.to_ascii_lowercase();
    matches!(lower.as_str(), "any" | "*")
        || matches!(trimmed, "任意" | "全部")
        || session::FlowColor::parse(trimmed).is_some()
}

fn looks_like_url_or_host_port(token: &str, prefix: &str, rest: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || token.starts_with('[')
        || prefix.contains('.')
        || !prefix.bytes().all(|b| b.is_ascii_alphabetic())
        || (prefix.eq_ignore_ascii_case("localhost")
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Validates filter syntax and returns any inline syntax errors.
pub fn validate_filter_syntax(filter: &str) -> Vec<FilterSyntaxError> {
    let trailing_ws = filter.ends_with(char::is_whitespace);
    let tokens = split_filter_tokens(filter);
    let last_idx = tokens.len().saturating_sub(1);
    tokens
        .iter()
        .enumerate()
        .filter_map(|(idx, token)| validate_single_token(token, idx == last_idx && !trailing_ws))
        .collect()
}

fn syntax_err(token: &str, kind: FilterSyntaxErrorKind) -> FilterSyntaxError {
    FilterSyntaxError {
        token: token.to_string(),
        kind,
    }
}

fn validate_single_token(token: &str, in_progress: bool) -> Option<FilterSyntaxError> {
    let (negated, body) = token
        .strip_prefix('-')
        .map_or((false, token), |r| (true, r));
    if body.is_empty() {
        return (!in_progress)
            .then(|| syntax_err(token, FilterSyntaxErrorKind::MissingValue("-".to_string())));
    }
    let colon = body.find(':')?;
    let (prefix, rest) = (&body[..colon], &body[colon + 1..]);
    if looks_like_url_or_host_port(body, prefix, rest) {
        return None;
    }
    let prefix_with_colon = format!("{}:", prefix.to_ascii_lowercase());
    let Some(spec) = is_known_prefix(&prefix_with_colon, negated) else {
        let disp = if negated {
            format!("-{prefix_with_colon}")
        } else {
            prefix_with_colon
        };
        return Some(syntax_err(
            token,
            FilterSyntaxErrorKind::UnknownPrefix(disp),
        ));
    };
    if spec.flag_only {
        return (!rest.is_empty()).then(|| {
            syntax_err(
                token,
                FilterSyntaxErrorKind::UnexpectedValue(spec.prefix.to_string()),
            )
        });
    }
    if rest.is_empty() {
        let optional =
            matches!(spec.prefix, "repeat:" | "rule:" | "mark:" | "grpc:") || in_progress;
        return (!optional).then(|| {
            syntax_err(
                token,
                FilterSyntaxErrorKind::MissingValue(spec.prefix.to_string()),
            )
        });
    }
    if rest.starts_with(['|', ','])
        || rest.contains("||")
        || rest.contains(",,")
        || (!in_progress && rest.ends_with(['|', ',']))
    {
        return Some(syntax_err(
            token,
            FilterSyntaxErrorKind::EmptyOrSegment(token.to_string()),
        ));
    }
    if spec.prefix == "status:"
        && let Some(bad) = rest
            .split(['|', ','])
            .find(|p| !p.is_empty() && !is_valid_status_term(p))
    {
        return Some(syntax_err(
            token,
            FilterSyntaxErrorKind::InvalidStatus(bad.to_string()),
        ));
    }
    if spec.prefix == "grpc:"
        && let Some(bad) = rest
            .split(['|', ','])
            .find(|p| !p.is_empty() && !is_valid_grpc_term(p))
    {
        return Some(syntax_err(
            token,
            FilterSyntaxErrorKind::InvalidGrpc(bad.to_string()),
        ));
    }
    if spec.prefix == "color:"
        && let Some(bad) = rest
            .split(['|', ','])
            .find(|p| !p.is_empty() && !is_valid_color_term(p))
    {
        return Some(syntax_err(
            token,
            FilterSyntaxErrorKind::InvalidColor(bad.to_string()),
        ));
    }
    None
}

pub fn format_filter_syntax_error(lang: Lang, err: &FilterSyntaxError) -> String {
    match &err.kind {
        FilterSyntaxErrorKind::UnknownPrefix(p) => match lang {
            Lang::Zh => format!("未知过滤前缀「{p}」"),
            Lang::En => format!("Unknown filter prefix \"{p}\""),
        },
        FilterSyntaxErrorKind::InvalidStatus(v) => match lang {
            Lang::Zh => format!("无效状态码「{v}」（支持 100–599、1xx–5xx、err）"),
            Lang::En => format!("Invalid status \"{v}\" (use 100–599, 1xx–5xx, or err)"),
        },
        FilterSyntaxErrorKind::InvalidGrpc(v) => match lang {
            Lang::Zh => format!("无效 gRPC 状态「{v}」（支持 0–16、ok、err 或标准名如 NOT_FOUND）"),
            Lang::En => format!(
                "Invalid gRPC status \"{v}\" (use 0–16, ok, err, or a standard code like NOT_FOUND)"
            ),
        },
        FilterSyntaxErrorKind::InvalidColor(v) => match lang {
            Lang::Zh => format!(
                "无效颜色「{v}」（支持 red/orange/yellow/green/blue/purple、中文颜色名或 any）"
            ),
            Lang::En => format!(
                "Invalid color \"{v}\" (use red, orange, yellow, green, blue, purple, or any)"
            ),
        },
        FilterSyntaxErrorKind::MissingValue(p) => match lang {
            Lang::Zh => format!("「{p}」缺少取值"),
            Lang::En => format!("Missing value after \"{p}\""),
        },
        FilterSyntaxErrorKind::UnexpectedValue(p) => match lang {
            Lang::Zh => format!("「{p}」不需要附加取值"),
            Lang::En => format!("\"{p}\" does not take a value"),
        },
        FilterSyntaxErrorKind::EmptyOrSegment(t) => match lang {
            Lang::Zh => format!("「{t}」包含空的 OR 分隔项"),
            Lang::En => format!("Empty OR item in \"{t}\""),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterSuggestion {
    /// Complete replacement for the active token (e.g. `host:`, `host:api.local`).
    pub insert_token: String,
    /// Primary text displayed in the popup list.
    pub label: String,
    /// Secondary category/description text.
    pub hint: String,
    /// True for completed values/flags (`host:api.local`, `pin:`), false for prefixes (`host:`).
    pub append_space: bool,
}

/// Computes prefix or session-value autocomplete suggestions for the trailing token in `input`.
pub fn suggest_filter_completions(
    input: &str,
    catalog: &FilterSuggestionsCatalog,
    lang: Lang,
) -> Vec<FilterSuggestion> {
    if input.is_empty() || input.ends_with(char::is_whitespace) {
        return prefix_specs()
            .filter(|s| s.canonical)
            .map(|s| prefix_suggestion("", &s, lang))
            .collect();
    }
    let token = input
        .rfind(char::is_whitespace)
        .map_or(input, |pos| &input[pos + 1..]);
    let (neg_str, body) = token.strip_prefix('-').map_or(("", token), |r| ("-", r));
    if let Some(colon) = body.find(':') {
        return suggest_values(
            neg_str,
            &body[..colon].to_ascii_lowercase(),
            &body[colon + 1..],
            catalog,
            lang,
        );
    }
    suggest_prefixes(neg_str, body, lang)
}

fn prefix_suggestion(neg: &str, spec: &PrefixMeta, lang: Lang) -> FilterSuggestion {
    let insert_token = format!("{neg}{}", spec.prefix);
    FilterSuggestion {
        label: insert_token.clone(),
        insert_token,
        hint: t(lang, spec.zh, spec.en).to_string(),
        append_space: spec.flag_only,
    }
}

fn suggest_prefixes(neg: &str, partial: &str, lang: Lang) -> Vec<FilterSuggestion> {
    let query = partial.to_ascii_lowercase();
    let (mut starts, mut contains) = (Vec::new(), Vec::new());
    for spec in prefix_specs() {
        if !neg.is_empty() && spec.prefix == "mute:" {
            continue;
        }
        let name = spec.prefix.trim_end_matches(':');
        if (query.is_empty() && spec.canonical) || (!query.is_empty() && name.starts_with(&query)) {
            starts.push(prefix_suggestion(neg, &spec, lang));
        } else if !query.is_empty() && spec.canonical && name.contains(&query) {
            contains.push(prefix_suggestion(neg, &spec, lang));
        }
    }
    starts.extend(contains);
    if !query.is_empty() {
        starts.truncate(SUGGESTION_CAP);
    }
    starts
}

fn value_candidates(
    prefix: &str,
    catalog: &FilterSuggestionsCatalog,
    lang: Lang,
) -> Option<(Vec<String>, &'static str)> {
    Some(match prefix {
        "host" | "domain" | "mute" => (
            catalog.hosts.clone(),
            t(lang, "当前会话域名", "Session host"),
        ),
        "status" => (
            merge_candidates(&catalog.statuses, STANDARD_STATUSES),
            t(lang, "状态码", "Status"),
        ),
        "grpc" => (
            merge_candidates(&catalog.grpc_statuses, STANDARD_GRPC_STATUSES),
            t(lang, "gRPC 状态", "gRPC status"),
        ),
        "app" | "proc" | "client" | "ip" => {
            (catalog.apps.clone(), t(lang, "当前会话应用", "Session app"))
        }
        "color" => (
            merge_candidates(&catalog.colors, STANDARD_COLORS),
            t(lang, "标记颜色", "Highlight color"),
        ),
        "op" | "gql" | "operation" => (
            merge_candidates(&catalog.graphql_ops, STANDARD_GRAPHQL_KINDS),
            t(lang, "GraphQL 操作 / 类型", "GraphQL op / kind"),
        ),
        "mark" => (
            catalog.markers.clone(),
            t(lang, "会话标记", "Session marker"),
        ),
        "method" => (
            merge_candidates(&catalog.methods, STANDARD_METHODS),
            t(lang, "HTTP 方法", "Method"),
        ),
        "type" | "ct" => (
            STANDARD_TYPES.iter().map(|s| (*s).to_string()).collect(),
            t(lang, "内容类型", "Content-Type"),
        ),
        "rule" => (
            merge_candidates(&catalog.rule_tokens, STANDARD_RULE_VERBS),
            t(lang, "命中规则", "Matched rule"),
        ),
        _ => return None,
    })
}

fn suggest_values(
    neg: &str,
    prefix: &str,
    rest: &str,
    catalog: &FilterSuggestionsCatalog,
    lang: Lang,
) -> Vec<FilterSuggestion> {
    let Some((candidates, hint)) = value_candidates(prefix, catalog, lang) else {
        return Vec::new();
    };
    let (or_head, partial) = rest
        .rfind(['|', ','])
        .map_or(("", rest), |pos| (&rest[..=pos], &rest[pos + 1..]));
    let existing: Vec<String> = or_head
        .split(['|', ','])
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let query = partial.to_ascii_lowercase();
    let (mut starts, mut contains) = (Vec::new(), Vec::new());
    for cand in candidates {
        let lower = cand.to_ascii_lowercase();
        if existing.contains(&lower) || (!query.is_empty() && lower == query) {
            continue;
        }
        let (value_tok, item_hint) = if prefix == "mark" {
            let marker_tok = marker_filter_token(&cand);
            let stripped = marker_tok.strip_prefix("mark:").unwrap_or(&marker_tok);
            let full = if stripped == cand {
                hint.to_string()
            } else {
                format!("{hint}: {cand}")
            };
            (stripped.to_string(), full)
        } else {
            (cand.clone(), hint.to_string())
        };
        if existing.contains(&value_tok.to_ascii_lowercase()) {
            continue;
        }
        let item = FilterSuggestion {
            insert_token: format!("{neg}{prefix}:{or_head}{value_tok}"),
            label: cand,
            hint: item_hint,
            append_space: true,
        };
        if query.is_empty() || lower.starts_with(&query) {
            starts.push(item);
        } else if lower.contains(&query) {
            contains.push(item);
        }
    }
    starts.extend(contains);
    starts.truncate(SUGGESTION_CAP);
    starts
}

fn merge_candidates(primary: &[String], fallback: &[&str]) -> Vec<String> {
    let mut out = Vec::with_capacity(primary.len() + fallback.len());
    for item in primary
        .iter()
        .map(String::as_str)
        .chain(fallback.iter().copied())
    {
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(item))
        {
            out.push(item.to_string());
        }
    }
    out
}

/// Applies `suggestion` to `input`, replacing the trailing partial token (or appending after whitespace).
pub fn apply_filter_suggestion(input: &str, suggestion: &FilterSuggestion) -> String {
    let prefix = if input.is_empty() || input.ends_with(char::is_whitespace) {
        input
    } else {
        input
            .rfind(char::is_whitespace)
            .map_or("", |pos| &input[..=pos])
    };
    let mut out = String::with_capacity(prefix.len() + suggestion.insert_token.len() + 1);
    out.push_str(prefix);
    out.push_str(&suggestion.insert_token);
    if suggestion.append_space {
        out.push(' ');
    }
    out
}

mod assist;
pub use self::assist::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_from_flows_aggregates_numeric_statuses_errors_and_case_methods() {
        let mut s = session::Session::default();
        let make_draft = |method: &str, path: &str| session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: method.into(),
            host: "api.vicanso.dev".into(),
            path: path.into(),
            url: format!("https://api.vicanso.dev{path}"),
            request_headers: Vec::new(),
        };
        let f1 = s.open(make_draft("GET", "/a"));
        s.set_response(f1, 200, Vec::new(), None);
        let f2 = s.open(make_draft("get", "/b"));
        s.set_response(f2, 200, Vec::new(), None);
        let f3 = s.open(make_draft("post", "/graphql"));
        s.append_body(
            f3,
            session::Direction::Request,
            br#"{"operationName":"CreateItem","query":"mutation CreateItem { id }"}"#,
        );
        s.set_error(f3, "connection reset");

        let flows: Vec<session::Flow> = s.iter().cloned().collect();
        let facets = session::SessionFacets::from_flows(&flows);
        let catalog = FilterSuggestionsCatalog::from_flows(&flows, &facets);

        assert_eq!(catalog.statuses, vec!["200", "err"]);
        assert_eq!(catalog.methods, vec!["GET", "POST"]);
        assert_eq!(catalog.graphql_ops, vec!["CreateItem"]);
    }

    #[test]
    fn color_filter_catalog_autocomplete_and_validation_work() {
        let mut s = session::Session::default();
        let f1 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/color".into(),
            url: "https://api.vicanso.dev/color".into(),
            request_headers: Vec::new(),
        });
        assert!(s.set_flow_color(f1, Some(session::FlowColor::Purple)));
        let flows: Vec<session::Flow> = s.iter().cloned().collect();
        let facets = session::SessionFacets::from_flows(&flows);
        let catalog = FilterSuggestionsCatalog::from_flows(&flows, &facets);
        assert_eq!(catalog.colors, vec!["purple"]);

        let pref = suggest_filter_completions("co", &catalog, Lang::En);
        assert!(pref.iter().any(|p| p.insert_token == "color:"));

        let vals = suggest_filter_completions("-color:p", &catalog, Lang::En);
        assert_eq!(vals[0].insert_token, "-color:purple");

        assert!(validate_filter_syntax("color:red").is_empty());
        assert!(validate_filter_syntax("color:红").is_empty());
        assert!(validate_filter_syntax("-color:any").is_empty());
        assert!(validate_filter_syntax("color:*").is_empty());
        assert!(validate_filter_syntax("color:").is_empty());

        let missing = validate_filter_syntax("color: ");
        assert_eq!(missing.len(), 1);
        assert!(matches!(
            missing[0].kind,
            FilterSyntaxErrorKind::MissingValue(ref p) if p == "color:"
        ));

        let bad = validate_filter_syntax("color:teal");
        assert_eq!(bad.len(), 1);
        assert!(matches!(
            bad[0].kind,
            FilterSyntaxErrorKind::InvalidColor(ref v) if v == "teal"
        ));
        assert!(format_filter_syntax_error(Lang::En, &bad[0]).contains("teal"));
        assert!(format_filter_syntax_error(Lang::Zh, &bad[0]).contains("teal"));
    }

    #[test]
    fn graphql_kind_autocomplete_suggests_query_mutation_subscription_alongside_ops() {
        let mut s = session::Session::default();
        let f1 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/graphql".into(),
            url: "https://api.vicanso.dev/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        s.append_body(
            f1,
            session::Direction::Request,
            br#"{"operationName":"CreateOrder","query":"mutation CreateOrder { ok }"}"#,
        );
        let flows: Vec<session::Flow> = s.iter().cloned().collect();
        let facets = session::SessionFacets::from_flows(&flows);
        let catalog = FilterSuggestionsCatalog::from_flows(&flows, &facets);

        let mut_vals = suggest_filter_completions("gql:m", &catalog, Lang::En);
        assert_eq!(mut_vals[0].insert_token, "gql:mutation");

        let qry_vals = suggest_filter_completions("op:q", &catalog, Lang::Zh);
        assert_eq!(qry_vals[0].insert_token, "op:query");

        let sub_vals = suggest_filter_completions("operation:sub", &catalog, Lang::En);
        assert_eq!(sub_vals[0].insert_token, "operation:subscription");

        let name_vals = suggest_filter_completions("op:Create", &catalog, Lang::En);
        assert_eq!(name_vals[0].insert_token, "op:CreateOrder");
    }
}
