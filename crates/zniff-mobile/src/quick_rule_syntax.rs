//! Pure rule draft types, presets, target normalization, `#`-safe quoting,
//! and parser-validated single-line rule generation for the mobile rule builder.

use zniff_core::rules;

/// Top-level rule action categories offered inside the visual mobile rule builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickRuleKind {
    #[default]
    Delay,
    Block,
    Header,
    Mock,
}

/// Sub-modes available when building a response mock rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MockSubKind {
    #[default]
    Status,
    Json,
    Replace,
}

/// One-tap latency presets for `Delay` mode.
pub const DELAY_PRESETS: &[&str] = &["300ms", "1000ms", "3000ms", "5000ms"];
/// One-tap abort/status presets for `Block` mode.
pub const BLOCK_PRESETS: &[&str] = &["403", "404", "500", "502", "drop"];
/// One-tap status presets for `Mock -> Status` mode.
pub const MOCK_STATUS_PRESETS: &[&str] = &["200", "204", "400", "401", "403", "404", "500"];
/// One-tap common `(Header Name, Header Value)` presets for `Header` mode.
pub const HEADER_PRESETS: &[(&str, &str)] = &[
    ("Cache-Control", "no-store"),
    ("Access-Control-Allow-Origin", "*"),
    ("X-Zniff-Debug", "1"),
];
/// One-tap common `(JSON Path, JSON Value)` presets for `Mock -> JSON` mode.
pub const JSON_MOCK_PRESETS: &[(&str, &str)] =
    &[("ok", "true"), ("code", "0"), ("data.enabled", "false")];

pub(crate) const DEFAULT_DELAY_SPEC: &str = "300ms";
pub(crate) const DEFAULT_BLOCK_MODE: &str = "403";
pub(crate) const DEFAULT_MOCK_STATUS: &str = "200";

/// Plain snapshot of all quick-rule inputs used for pure deterministic rule generation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuickRuleDraftSnapshot {
    pub host: String,
    pub path: String,
    pub match_path_too: bool,
    pub kind: QuickRuleKind,
    pub delay_spec: String,
    pub block_mode: String,
    pub header_res: bool,
    pub header_del: bool,
    pub header_key: String,
    pub header_val: String,
    pub mock_sub: MockSubKind,
    pub mock_status: String,
    pub mock_json_path: String,
    pub mock_json_val: String,
    pub mock_replace_from: String,
    pub mock_replace_to: String,
}

/// Strips query strings, fragments, and whitespace from a captured flow path, keeping a leading `/`.
pub fn normalize_rule_path(raw: &str) -> String {
    let base = raw.split(&['?', '#'][..]).next().unwrap_or("").trim();
    let stripped: String = base.chars().filter(|c| !c.is_whitespace()).collect();
    if stripped.is_empty() {
        "/".to_string()
    } else if stripped.starts_with('/') {
        stripped
    } else {
        format!("/{stripped}")
    }
}

fn is_valid_single_token(raw: &str) -> bool {
    !raw.is_empty() && !raw.chars().any(char::is_whitespace) && !raw.contains('#')
}

/// Builds the rule pattern (`<host>` or `<host><normalized_path>`) when `host` is a single token.
pub fn quick_rule_target(host: &str, path: &str, match_path_too: bool) -> Option<String> {
    let clean_host = host.trim();
    if !is_valid_single_token(clean_host) {
        return None;
    }
    if match_path_too {
        Some(format!("{clean_host}{}", normalize_rule_path(path)))
    } else {
        Some(clean_host.to_string())
    }
}

fn contains_line_break(value: &str) -> bool {
    value.contains('\n') || value.contains('\r')
}

fn has_single_line_fields(draft: &QuickRuleDraftSnapshot) -> bool {
    ![
        draft.host.as_str(),
        draft.path.as_str(),
        draft.delay_spec.as_str(),
        draft.block_mode.as_str(),
        draft.header_key.as_str(),
        draft.header_val.as_str(),
        draft.mock_status.as_str(),
        draft.mock_json_path.as_str(),
        draft.mock_json_val.as_str(),
        draft.mock_replace_from.as_str(),
        draft.mock_replace_to.as_str(),
    ]
    .into_iter()
    .any(contains_line_break)
}

/// Quotes rule argument tokens containing whitespace, quotes, backslashes, or `#`
/// so `zniff_core::rules::strip_rule_comment` never truncates unquoted `#...` text.
fn quote_rule_arg(raw: &str) -> String {
    if raw.contains('#') {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        rules::quote_rule_token(raw)
    }
}

fn format_json_rule_val(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"')
        && trimmed.ends_with('"')
        && trimmed.len() >= 2
        && serde_json::from_str::<String>(trimmed).is_ok()
    {
        return Some(trimmed.to_string());
    }
    Some(quote_rule_arg(trimmed))
}

fn build_mock_rule_line(target: &str, draft: &QuickRuleDraftSnapshot) -> Option<String> {
    match draft.mock_sub {
        MockSubKind::Status => {
            let code = draft.mock_status.trim();
            is_valid_single_token(code).then(|| format!("map-local {target} status={code}"))
        }
        MockSubKind::Json => {
            let jpath = draft.mock_json_path.trim();
            if !is_valid_single_token(jpath) {
                return None;
            }
            let val = format_json_rule_val(&draft.mock_json_val)?;
            Some(format!("json {target} res set {jpath} {val}"))
        }
        MockSubKind::Replace => {
            let from = draft.mock_replace_from.trim();
            if from.is_empty() {
                return None;
            }
            let to = draft.mock_replace_to.trim();
            let to_tok = if to.is_empty() {
                "\"\"".to_string()
            } else {
                quote_rule_arg(to)
            };
            Some(format!(
                "replace {target} res {} -> {to_tok}",
                quote_rule_arg(from)
            ))
        }
    }
}

/// Formats and validates a single `zniff_core::rules` line from the current draft.
/// Returns `None` whenever parameters are incomplete or fail `rules::invalid_rule_lines` / `rules::parse_rules`.
pub fn build_quick_rule_line(draft: &QuickRuleDraftSnapshot) -> Option<String> {
    if !has_single_line_fields(draft) {
        return None;
    }
    let target = quick_rule_target(&draft.host, &draft.path, draft.match_path_too)?;
    let line = match draft.kind {
        QuickRuleKind::Delay => {
            let spec = draft.delay_spec.trim();
            if !is_valid_single_token(spec) {
                return None;
            }
            format!("delay {target} {spec}")
        }
        QuickRuleKind::Block => {
            let mode = draft.block_mode.trim();
            if !is_valid_single_token(mode) {
                return None;
            }
            let norm = if mode.eq_ignore_ascii_case("drop") {
                "drop"
            } else {
                mode
            };
            format!("block {target} {norm}")
        }
        QuickRuleKind::Header => {
            let side = if draft.header_res { "res" } else { "req" };
            let key = draft.header_key.trim().trim_end_matches(':');
            if !is_valid_single_token(key) {
                return None;
            }
            if draft.header_del {
                format!("header {target} {side} del {key}")
            } else {
                let val = draft.header_val.trim();
                if val.is_empty() {
                    return None;
                }
                format!("header {target} {side} set {key} {}", quote_rule_arg(val))
            }
        }
        QuickRuleKind::Mock => build_mock_rule_line(&target, draft)?,
    };
    if rules::invalid_rule_lines(&line).is_empty() && !rules::parse_rules(&line).is_empty() {
        Some(line)
    } else {
        None
    }
}
