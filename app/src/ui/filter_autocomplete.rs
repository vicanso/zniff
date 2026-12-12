//! Filter box prefix & value autocomplete from current session + inline syntax validation (D2).

#[allow(unused_imports)]
use super::*;

const CATALOG_CAP: usize = 24;
const SUGGESTION_CAP: usize = 8;

/// Session-derived values used to suggest filter completions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct FilterSuggestionsCatalog {
    pub(crate) hosts: Vec<String>,
    pub(crate) statuses: Vec<String>,
    pub(crate) apps: Vec<String>,
    pub(crate) graphql_ops: Vec<String>,
    pub(crate) methods: Vec<String>,
    pub(crate) rule_tokens: Vec<String>,
    pub(crate) markers: Vec<String>,
    /// Per-rule-line hit counts keyed by `(lowercase_group_name, 1-based line_no)`.
    pub(crate) rule_line_hits: HashMap<(Option<String>, usize), usize>,
}

impl FilterSuggestionsCatalog {
    pub(crate) fn hits_for_rule_line(&self, group_name: Option<&str>, line_no: usize) -> usize {
        if line_no == 0 {
            return 0;
        }
        let key = (group_name.map(str::to_ascii_lowercase), line_no);
        self.rule_line_hits.get(&key).copied().unwrap_or(0)
    }

    pub(crate) fn from_flows<'a>(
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
        let (mut status_counts, mut method_counts, mut op_counts, mut rule_token_counts) = (
            HashMap::new(),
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
                *status_counts.entry(code.to_string()).or_default() += 1;
            } else if flow.error.is_some() {
                *status_counts.entry("err".to_string()).or_default() += 1;
            }
            let method = flow.method.trim();
            if !method.is_empty() {
                *method_counts
                    .entry(method.to_ascii_uppercase())
                    .or_default() += 1;
            }
            if !flow.request_body.is_empty() || flow.path.contains('?') {
                for op in present::graphql_operations(&flow.path, &flow.request_body) {
                    if !op.is_empty() {
                        *op_counts.entry(op).or_default() += 1;
                    }
                }
            }
            record_flow_rule_hits(flow, &mut rule_token_counts, &mut rule_line_hits);
        }

        Self {
            hosts,
            statuses: sort_counts(status_counts),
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

fn sort_counts(map: HashMap<String, usize>) -> Vec<String> {
    let mut items: Vec<(String, usize)> = map.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
        .into_iter()
        .take(CATALOG_CAP)
        .map(|(k, _)| k)
        .collect()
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
    "method:|HTTP 方法|HTTP method",
    "type:|内容类型（json, html…）|Content-Type (json, html…)",
    "app:|来源应用或客户端 IP|Source app or client IP",
    "op:|GraphQL 操作名|GraphQL operation name",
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
    "header",
    "break",
    "break-res",
    "block",
    "delay",
    "cors",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilterSyntaxErrorKind {
    UnknownPrefix(String),
    InvalidStatus(String),
    MissingValue(String),
    UnexpectedValue(String),
    EmptyOrSegment(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilterSyntaxError {
    pub(crate) token: String,
    pub(crate) kind: FilterSyntaxErrorKind,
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
pub(crate) fn validate_filter_syntax(filter: &str) -> Vec<FilterSyntaxError> {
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
        let optional = matches!(spec.prefix, "repeat:" | "rule:" | "mark:") || in_progress;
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
    None
}

pub(crate) fn format_filter_syntax_error(lang: Lang, err: &FilterSyntaxError) -> String {
    match &err.kind {
        FilterSyntaxErrorKind::UnknownPrefix(p) => match lang {
            Lang::Zh => format!("未知过滤前缀「{p}」"),
            Lang::En => format!("Unknown filter prefix \"{p}\""),
        },
        FilterSyntaxErrorKind::InvalidStatus(v) => match lang {
            Lang::Zh => format!("无效状态码「{v}」（支持 100–599、1xx–5xx、err）"),
            Lang::En => format!("Invalid status \"{v}\" (use 100–599, 1xx–5xx, or err)"),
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
pub(crate) struct FilterSuggestion {
    /// Complete replacement for the active token (e.g. `host:`, `host:api.local`).
    pub(crate) insert_token: String,
    /// Primary text displayed in the popup list.
    pub(crate) label: String,
    /// Secondary category/description text.
    pub(crate) hint: String,
    /// True for completed values/flags (`host:api.local`, `pin:`), false for prefixes (`host:`).
    pub(crate) append_space: bool,
}

/// Computes prefix or session-value autocomplete suggestions for the trailing token in `input`.
pub(crate) fn suggest_filter_completions(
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
        "app" | "proc" | "client" | "ip" => {
            (catalog.apps.clone(), t(lang, "当前会话应用", "Session app"))
        }
        "op" | "gql" | "operation" => (
            catalog.graphql_ops.clone(),
            t(lang, "GraphQL 操作", "GraphQL op"),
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
pub(crate) fn apply_filter_suggestion(input: &str, suggestion: &FilterSuggestion) -> String {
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

pub(crate) fn filter_catalog_context() -> Signal<FilterSuggestionsCatalog> {
    use_context::<Signal<FilterSuggestionsCatalog>>()
        .unwrap_or_else(|| signal(FilterSuggestionsCatalog::default()))
}

fn filter_syntax_error_text(first_error: Memo<Option<FilterSyntaxError>>) -> Text {
    let langs = ui_langs();
    text(move || -> SharedString {
        let lang = ui_lang(langs);
        first_error
            .get()
            .map(|err| format_filter_syntax_error(lang, &err))
            .unwrap_or_default()
            .into()
    })
    .number_of_lines(1)
    .text_size(px(TEXT_XS))
    .text_color(status_err_fg())
}

/// Compact inline syntax error strip shown directly below a filter input when syntax errors exist.
pub(crate) fn filter_syntax_error_strip(value: Signal<String>) -> impl IntoElement {
    let first_error = computed(move || validate_filter_syntax(&value.get()).into_iter().next());
    when(
        move || first_error.get().is_some(),
        move || {
            view()
                .w_full()
                .px(px(LIST_INSET))
                .py_1()
                .flex_row()
                .items_center()
                .gap_1p5()
                .bg(status_err_bg())
                .border_b_1()
                .border_b_color(border_strong())
                .child(filter_syntax_error_text(first_error))
        },
    )
}

/// Compact inline syntax error text for inside popovers (like the primary Filter Expression field).
pub(crate) fn filter_syntax_error_inline(value: Signal<String>) -> impl IntoElement {
    let first_error = computed(move || validate_filter_syntax(&value.get()).into_iter().next());
    when(
        move || first_error.get().is_some(),
        move || filter_syntax_error_text(first_error),
    )
}

#[derive(Clone, Copy)]
struct AssistCtx {
    value: Signal<String>,
    open: Signal<bool>,
    selected_idx: Signal<Option<usize>>,
    focus_ref: ElementRef,
}

fn accept_assist_pick(ctx: AssistCtx, item: &FilterSuggestion) {
    ctx.value
        .set(apply_filter_suggestion(&ctx.value.get_untracked(), item));
    ctx.selected_idx.set(None);
    ctx.open.set(!item.append_space);
    ctx.focus_ref.focus();
}

fn handle_assist_key(key: &str, ctx: AssistCtx, suggestions: Memo<Vec<FilterSuggestion>>) {
    if key == "Escape" {
        ctx.open.set(false);
        ctx.selected_idx.set(None);
    } else if key == "ArrowDown" || key == "ArrowUp" {
        ctx.open.set(true);
        let count = suggestions.with_untracked(Vec::len);
        if count > 0 {
            ctx.selected_idx.update(|s| {
                *s = Some(match (key == "ArrowDown", *s) {
                    (true, Some(i)) => (i + 1) % count,
                    (true, None) => 0,
                    (false, Some(0) | None) => count - 1,
                    (false, Some(i)) => i - 1,
                });
            });
        }
    } else if key == "Tab"
        && ctx.open.get_untracked()
        && let Some(item) = suggestions.with_untracked(|list| {
            list.get(ctx.selected_idx.get_untracked().unwrap_or(0))
                .cloned()
        })
    {
        accept_assist_pick(ctx, &item);
    }
}

fn filter_assist_overlay(
    anchor: ElementRef,
    ctx: AssistCtx,
    suggestions: Memo<Vec<FilterSuggestion>>,
) -> impl IntoElement {
    overlay()
        .anchor(&anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .on_press_outside(move |_: &Point<Points>| {
            ctx.open.set(false);
            ctx.selected_idx.set(None);
        })
        .on_cancel(move || {
            ctx.open.set(false);
            ctx.selected_idx.set(None);
        })
        .child(filter_autocomplete_popup(suggestions, ctx))
}

fn handle_assist_submit(ctx: AssistCtx, suggestions: Memo<Vec<FilterSuggestion>>) {
    if ctx.open.get_untracked()
        && let Some(idx) = ctx.selected_idx.get_untracked()
        && let Some(item) = suggestions.with_untracked(|list| list.get(idx).cloned())
    {
        accept_assist_pick(ctx, &item);
    } else {
        ctx.open.set(false);
        ctx.selected_idx.set(None);
    }
}

/// Filter input with inline red syntax error border and anchored prefix/value autocomplete dropdown.
pub(crate) fn filter_assist_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    pad_right_when_non_empty: f32,
    focus_ref: ElementRef,
) -> impl IntoElement {
    let langs = ui_langs();
    let catalog = filter_catalog_context();
    let anchor = element_ref();
    let ctx = AssistCtx {
        value,
        open: signal(false),
        selected_idx: signal(None),
        focus_ref,
    };
    let has_error = computed(move || !validate_filter_syntax(&value.get()).is_empty());
    let suggestions = computed(move || {
        catalog.with(|cat| suggest_filter_completions(&value.get(), cat, ui_lang(langs)))
    });
    let placeholder_rx = placeholder.into_reactive();
    let label_rx = placeholder_rx.clone();

    view()
        .element_ref(&anchor)
        .w_full()
        .relative()
        .flex_row()
        .items_center()
        .child(
            ui_text_input(
                value,
                move || SharedString::from(label_rx.get()),
                placeholder_rx,
                move |text| {
                    ctx.value.set(text.to_string());
                    ctx.selected_idx.set(None);
                    ctx.open.set(true);
                },
            )
            .element_ref(&focus_ref)
            .h(move || scaled_px(height))
            .pr(move || {
                px(if value.get().is_empty() {
                    10.0
                } else {
                    pad_right_when_non_empty
                })
            })
            .border_color(move || {
                if has_error.get() {
                    status_err_fg()
                } else {
                    border_control()
                }
            })
            .focus(move |s| {
                s.border_color(move || {
                    if has_error.get() {
                        status_err_fg()
                    } else {
                        accent_blue()
                    }
                })
            })
            .on_focus(move || {
                ctx.selected_idx.set(None);
                ctx.open.set(true);
            })
            .on_key_press(move |key: &str| handle_assist_key(key, ctx, suggestions))
            .on_submit(move |_: &str| handle_assist_submit(ctx, suggestions)),
        )
        .child(when(
            move || ctx.open.get() && !suggestions.with(Vec::is_empty),
            move || filter_assist_overlay(anchor, ctx, suggestions),
        ))
}

fn filter_autocomplete_popup(
    suggestions: Memo<Vec<FilterSuggestion>>,
    ctx: AssistCtx,
) -> impl IntoElement {
    view()
        .w(px(300.0))
        .max_w(move || px((window().width.0 - 24.0).max(200.0)))
        .p_1()
        .rounded(px(RADIUS_LG))
        .bg(bg_card())
        .border_1()
        .border_color(border_strong())
        .shadow_lg()
        .flex_col()
        .child(scroll().w_full().max_h(px(260.0)).child(dynamic(move || {
            let mut col = view().w_full().flex_col().gap_0p5();
            for (idx, item) in suggestions.get().into_iter().enumerate() {
                let pick = item.clone();
                let is_selected = move || ctx.selected_idx.get() == Some(idx);
                col = col.child(
                    ui_row_button(is_selected, move || accept_assist_pick(ctx, &pick))
                        .h(px(26.0))
                        .px_2()
                        .py_0()
                        .border_color(AdaptiveColor::TRANSPARENT)
                        .accessibility_label(item.insert_token.clone())
                        .child(
                            mono(item.label)
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail)
                                .text_size(px(TEXT_SM))
                                .text_color(move || {
                                    if is_selected() {
                                        accent_blue_text()
                                    } else {
                                        fg_primary()
                                    }
                                }),
                        )
                        .child(
                            text(item.hint)
                                .flex_shrink_0()
                                .number_of_lines(1)
                                .text_size(px(TEXT_XS))
                                .text_color(fg_muted()),
                        ),
                );
            }
            Some(col)
        })))
}
