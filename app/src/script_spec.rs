//! ADR-0001 script specification, `[[scripts]]` config schema, `export const meta`
//! validation, role inference, and `rules.rs`-aligned pattern matching.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use crate::hook_view_spec::estimate_view_nodes_bytes;
#[allow(unused_imports)]
pub use crate::hook_view_spec::{
    HookViewAction, HookViewTabItem, PreviewCardNode, PreviewTone, TextSizeTier,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::layout_tsx::{CompiledScriptProgram, MAX_LAYOUT_SCRIPT_BYTES, compile_script_program};
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use crate::script_dts::{ZNIFF_SCRIPT_DTS, default_script_template};

/// Maximum number of `[[scripts]]` entries persisted in `config.toml`.
pub const SCRIPT_CAP: usize = 32;

/// Default wall-clock budget for live `Interceptor` scripts (`onRequest` / `onResponse`).
pub const DEFAULT_SCRIPT_TIMEOUT_MS: u64 = 80;

/// Default wall-clock budget for offline `Inspector` (`inspect`) and `Action` (`onAction`) scripts.
pub const DEFAULT_OFFLINE_SCRIPT_TIMEOUT_MS: u64 = 2_000;

/// Minimum allowed script timeout in milliseconds.
pub const MIN_SCRIPT_TIMEOUT_MS: u64 = 10;

/// Maximum allowed script timeout in milliseconds.
pub const MAX_SCRIPT_TIMEOUT_MS: u64 = 10_000;

/// Maximum `vars` entries allowed per configured script.
pub const MAX_SCRIPT_VARS: usize = 32;
pub(crate) const MAX_VAR_KEY_BYTES: usize = 64;
pub(crate) const MAX_VAR_VAL_BYTES: usize = 4096;
pub const MAX_META_NAME_BYTES: usize = 128;
pub const MAX_MATCH_PATTERNS: usize = 32;

const fn default_true() -> bool {
    true
}

fn is_true(val: &bool) -> bool {
    *val
}

/// Script roles inferred strictly from exported handler functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptRole {
    Interceptor,
    Inspector,
    Action,
}

impl ScriptRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interceptor => "interceptor",
            Self::Inspector => "inspector",
            Self::Action => "action",
        }
    }
}

/// Exported lifecycle functions discovered in a script module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptExports {
    #[serde(default)]
    pub on_request: bool,
    #[serde(default)]
    pub on_response: bool,
    #[serde(default)]
    pub inspect: bool,
    #[serde(default)]
    pub on_action: bool,
}

impl ScriptExports {
    /// Infers canonical script roles strictly from exported functions.
    pub fn roles(self) -> Vec<ScriptRole> {
        let mut out = Vec::with_capacity(3);
        if self.on_request || self.on_response {
            out.push(ScriptRole::Interceptor);
        }
        if self.inspect {
            out.push(ScriptRole::Inspector);
        }
        if self.on_action {
            out.push(ScriptRole::Action);
        }
        out
    }

    pub fn is_empty(self) -> bool {
        !self.on_request && !self.on_response && !self.inspect && !self.on_action
    }
}

fn deserialize_match_patterns<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        One(String),
        Many(Vec<String>),
    }
    match Option::<StringOrVec>::deserialize(deserializer)? {
        None => Ok(Vec::new()),
        Some(StringOrVec::One(s)) => Ok(vec![s]),
        Some(StringOrVec::Many(items)) => Ok(items),
    }
}

/// Declarative code-first metadata extracted from `export const meta = { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        rename = "match",
        default,
        deserialize_with = "deserialize_match_patterns",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub match_patterns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

impl ScriptMeta {
    /// Parses and validates `export const meta` from a serialized JSON value.
    pub fn parse_json_value(val: &serde_json::Value) -> Result<Self, String> {
        if val.is_null() {
            return Ok(Self::default());
        }
        let Some(obj) = val.as_object() else {
            return Err("`export const meta` must be a plain object".to_string());
        };
        for key in obj.keys() {
            if !matches!(key.as_str(), "name" | "match" | "timeoutMs") {
                return Err(format!(
                    "unknown meta field `{key}` (expected `name`, `match`, or `timeoutMs`)"
                ));
            }
        }
        let name = parse_meta_name(obj.get("name"))?;
        let match_patterns = parse_meta_match(obj.get("match"))?;
        let timeout_ms = parse_meta_timeout(obj.get("timeoutMs"))?;
        Ok(Self {
            name,
            match_patterns,
            timeout_ms,
        })
    }

    /// Validates an already-constructed `ScriptMeta` (safe for native and `wasm32`).
    pub fn validate(&self) -> Result<Self, String> {
        let name = match &self.name {
            Some(raw) => validate_meta_name_str(raw)?,
            None => None,
        };
        let match_patterns = validate_match_patterns(&self.match_patterns)?;
        if let Some(ms) = self.timeout_ms {
            validate_timeout_ms_range(ms)?;
        }
        Ok(Self {
            name,
            match_patterns,
            timeout_ms: self.timeout_ms,
        })
    }

    pub fn matches_location(&self, host: &str, path: &str) -> bool {
        script_matches_location(&self.match_patterns, host, path)
    }

    pub fn effective_timeout_ms(&self, fallback_ms: u64) -> u64 {
        self.timeout_ms
            .unwrap_or(fallback_ms)
            .clamp(MIN_SCRIPT_TIMEOUT_MS, MAX_SCRIPT_TIMEOUT_MS)
    }
}

fn parse_meta_name(val: Option<&serde_json::Value>) -> Result<Option<String>, String> {
    let Some(val) = val else { return Ok(None) };
    if val.is_null() {
        return Ok(None);
    }
    let Some(raw) = val.as_str() else {
        return Err("`meta.name` must be a string".to_string());
    };
    validate_meta_name_str(raw)
}

fn validate_meta_name_str(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_META_NAME_BYTES {
        return Err(format!("`meta.name` exceeds {MAX_META_NAME_BYTES} bytes"));
    }
    Ok(Some(trimmed.to_string()))
}

fn parse_meta_match(val: Option<&serde_json::Value>) -> Result<Vec<String>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let raw_list = match val {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(items) => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err("`meta.match` entries must be strings".to_string());
                };
                list.push(s.to_string());
            }
            list
        }
        _ => return Err("`meta.match` must be a string or string[]".to_string()),
    };
    validate_match_patterns(&raw_list)
}

fn parse_meta_timeout(val: Option<&serde_json::Value>) -> Result<Option<u64>, String> {
    let Some(val) = val else { return Ok(None) };
    if val.is_null() {
        return Ok(None);
    }
    let Some(num) = val.as_number() else {
        return Err("`meta.timeoutMs` must be a finite number".to_string());
    };
    let ms = if let Some(u) = num.as_u64() {
        u
    } else if let Some(f) = num.as_f64()
        && f.is_finite()
        && f >= 0.0
        && f.fract() == 0.0
        && f <= u64::MAX as f64
    {
        f as u64
    } else {
        return Err(format!(
            "`meta.timeoutMs` must be an integer between {MIN_SCRIPT_TIMEOUT_MS} and {MAX_SCRIPT_TIMEOUT_MS}"
        ));
    };
    validate_timeout_ms_range(ms)?;
    Ok(Some(ms))
}

fn validate_timeout_ms_range(ms: u64) -> Result<(), String> {
    if !(MIN_SCRIPT_TIMEOUT_MS..=MAX_SCRIPT_TIMEOUT_MS).contains(&ms) {
        return Err(format!(
            "`meta.timeoutMs` must be between {MIN_SCRIPT_TIMEOUT_MS} and {MAX_SCRIPT_TIMEOUT_MS} ms"
        ));
    }
    Ok(())
}

/// Persisted configuration entry for one `<data_dir>/scripts/*.tsx|*.ts` script (`[[scripts]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptConfig {
    pub id: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
}

/// Live filesystem initialization status for `<data_dir>/scripts`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptInitStatus {
    pub dir_path: String,
    pub dir_exists: bool,
    pub dts_exists: bool,
    pub dts_up_to_date: bool,
    pub script_count: usize,
    #[serde(default)]
    pub legacy_hooks_present: bool,
}

impl ScriptInitStatus {
    pub fn is_initialized(&self) -> bool {
        self.dir_exists && self.dts_exists && self.dts_up_to_date
    }

    pub fn needs_dts_sync(&self) -> bool {
        self.dir_exists && !self.dts_up_to_date
    }
}

/// Summary metadata for a discovered or configured script.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptSummary {
    pub id: String,
    pub file_name: String,
    pub configured: bool,
    pub enabled: bool,
    pub has_file: bool,
    #[serde(default)]
    pub meta: ScriptMeta,
    #[serde(default)]
    pub roles: Vec<ScriptRole>,
    #[serde(default)]
    pub exports: ScriptExports,
    pub circuit_tripped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_error: Option<String>,
}

/// Full script metadata plus source code for UI and `/api/scripts`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptEntry {
    pub id: String,
    pub file_name: String,
    pub configured: bool,
    pub enabled: bool,
    pub has_file: bool,
    #[serde(default)]
    pub meta: ScriptMeta,
    #[serde(default)]
    pub roles: Vec<ScriptRole>,
    #[serde(default)]
    pub exports: ScriptExports,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    pub circuit_tripped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_error: Option<String>,
    pub source: String,
}

impl ScriptEntry {
    /// Converts a full [`ScriptEntry`] into a lightweight [`ScriptSummary`] without script source.
    pub fn to_summary(&self) -> ScriptSummary {
        ScriptSummary {
            id: self.id.clone(),
            file_name: self.file_name.clone(),
            configured: self.configured,
            enabled: self.enabled,
            has_file: self.has_file,
            meta: self.meta.clone(),
            roles: self.roles.clone(),
            exports: self.exports,
            circuit_tripped: self.circuit_tripped,
            meta_error: self.meta_error.clone(),
        }
    }
}

/// Result of transpiling and validating a script's metadata and exported roles.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptValidationResult {
    pub ok: bool,
    #[serde(default)]
    pub meta: ScriptMeta,
    #[serde(default)]
    pub roles: Vec<ScriptRole>,
    #[serde(default)]
    pub exports: ScriptExports,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Whole-flow visual inspection slots returned by single-pass `inspect(ctx)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptInspectResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overview: Vec<PreviewCardNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request: Vec<PreviewCardNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response: Vec<PreviewCardNode>,
}

impl ScriptInspectResult {
    pub fn is_empty(&self) -> bool {
        self.overview.is_empty() && self.request.is_empty() && self.response.is_empty()
    }

    pub fn estimated_bytes(&self) -> usize {
        let mut total = 64usize;
        if !self.overview.is_empty() {
            total = total.saturating_add(estimate_view_nodes_bytes(&self.overview));
        }
        if !self.request.is_empty() {
            total = total.saturating_add(estimate_view_nodes_bytes(&self.request));
        }
        if !self.response.is_empty() {
            total = total.saturating_add(estimate_view_nodes_bytes(&self.response));
        }
        total
    }

    pub fn merge_from(&mut self, other: Self) {
        if !other.overview.is_empty() {
            self.overview = merge_view_nodes(&self.overview, &other.overview);
        }
        if !other.request.is_empty() {
            self.request = merge_view_nodes(&self.request, &other.request);
        }
        if !other.response.is_empty() {
            self.response = merge_view_nodes(&self.response, &other.response);
        }
    }
}

/// Concatenates `base` and `extra` in execution order, skipping consecutive duplicates.
pub(crate) fn merge_view_nodes(
    base: &[PreviewCardNode],
    extra: &[PreviewCardNode],
) -> Vec<PreviewCardNode> {
    let mut out = Vec::with_capacity(base.len() + extra.len());
    for node in base.iter().chain(extra.iter()) {
        if out.last() != Some(node) {
            out.push(node.clone());
        }
    }
    out
}

/// Lookup state for asynchronous whole-flow `inspect(ctx)` execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptInspectLookup {
    Pending,
    Ready(ScriptInspectResult),
}

/// Result produced by invoking an on-demand `Action` script (`onAction(ctx)`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptActionReport {
    pub script_id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub view: Vec<PreviewCardNode>,
    #[serde(default)]
    pub duration_ms: u64,
}

/// Validates and normalizes a single `host[/path]` match pattern using `rules.rs` syntax.
pub fn validate_match_pattern(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("match pattern cannot be empty".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("match pattern cannot contain whitespace".to_string());
    }
    if trimmed.contains("://") {
        return Err("match pattern must use `host[/path]` syntax without URL scheme".to_string());
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err(
            "match pattern matches host and path prefix only (`?` and `#` are not supported)"
                .to_string(),
        );
    }
    let (host_raw, path_raw) = match trimmed.split_once('/') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    validate_host_spec(host_raw)?;
    if let Some(path) = path_raw
        && !path.is_empty()
        && path.split(['|', ',']).any(|seg| seg.trim().is_empty())
    {
        return Err("match pattern path contains an empty alternative".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_host_spec(host_raw: &str) -> Result<(), String> {
    if host_raw.trim().is_empty() {
        return Err("match pattern must include a host (use `*` for all hosts)".to_string());
    }
    for part in host_raw.split(['|', ',']) {
        let p = part.trim();
        if p.is_empty() {
            return Err("match pattern host contains an empty alternative".to_string());
        }
        if p == "*" {
            continue;
        }
        if let Some(rest) = p.strip_prefix("*.") {
            if rest.is_empty() || rest.starts_with('.') || rest.contains('*') {
                return Err(format!("invalid wildcard host `{p}` in match pattern"));
            }
        } else if p.contains('*') {
            return Err(format!(
                "host wildcard `{p}` must be `*` or `*.domain` in match pattern"
            ));
        }
    }
    Ok(())
}

/// Validates and deduplicates a `meta.match` pattern list.
pub fn validate_match_patterns(patterns: &[String]) -> Result<Vec<String>, String> {
    if patterns.len() > MAX_MATCH_PATTERNS {
        return Err(format!(
            "`meta.match` exceeds {MAX_MATCH_PATTERNS} pattern limit"
        ));
    }
    let mut out = Vec::with_capacity(patterns.len());
    for raw in patterns {
        let normalized = validate_match_pattern(raw)?;
        if !out
            .iter()
            .any(|seen: &String| seen.eq_ignore_ascii_case(&normalized))
        {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// Matches `(host, path)` against script `meta.match` patterns reusing `rules.rs` semantics.
pub fn script_matches_location(patterns: &[String], host: &str, path: &str) -> bool {
    patterns.iter().any(|pattern| {
        let (rule_host, path_prefix) = crate::rules::split_pattern(pattern);
        !rule_host.is_empty()
            && crate::rules::host_matches(&rule_host, host)
            && crate::rules::path_matches(&path_prefix, path)
    })
}

/// Parses `KEY=VALUE` lines (ignoring blanks and `#` comments) into bounded script variables.
pub fn parse_script_vars_text(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let mut vars = BTreeMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            return Err(format!(
                "Line {} must use KEY=VALUE syntax",
                idx.saturating_add(1)
            ));
        };
        let key = raw_key.trim();
        let val = raw_val.trim();
        if key.is_empty() || key.len() > MAX_VAR_KEY_BYTES {
            return Err(format!(
                "Variable key on line {} must be 1–{MAX_VAR_KEY_BYTES} bytes",
                idx.saturating_add(1)
            ));
        }
        if val.len() > MAX_VAR_VAL_BYTES {
            return Err(format!(
                "Variable `{key}` exceeds {MAX_VAR_VAL_BYTES} bytes"
            ));
        }
        vars.insert(key.to_string(), val.to_string());
        if vars.len() > MAX_SCRIPT_VARS {
            return Err(format!(
                "At most {MAX_SCRIPT_VARS} script variables allowed"
            ));
        }
    }
    Ok(vars)
}

/// Formats script variables as `KEY=VALUE` lines sorted by key.
pub fn format_script_vars_text(vars: &BTreeMap<String, String>) -> String {
    vars.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Validates and normalizes a script ID (`[a-zA-Z0-9_-]`, 1–48 chars).
pub fn sanitize_script_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let trimmed = trimmed
        .strip_suffix(".tsx")
        .or_else(|| trimmed.strip_suffix(".ts"))
        .unwrap_or(trimmed);
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err("script ID must be 1–48 characters".to_string());
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("script ID may only use letters, digits, `-`, and `_`".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "default" | "zniff-script" | "zniff-hook" | "zniff-layout"
    ) {
        return Err(format!("`{trimmed}` is a reserved script ID"));
    }
    Ok(trimmed.to_string())
}

/// Validates and normalizes a script filename relative to `<data_dir>/scripts/`.
pub fn sanitize_script_file(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let trimmed = trimmed.strip_prefix('@').unwrap_or(trimmed).trim();
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err("script file must be a plain file name inside scripts/".to_string());
    }
    let ext = if trimmed.ends_with(".ts") && !trimmed.ends_with(".tsx") {
        "ts"
    } else {
        "tsx"
    };
    let stem = sanitize_script_id(trimmed)?;
    Ok(format!("{stem}.{ext}"))
}

/// Parses optional JSON object `{ key: "value" }` into bounded script variables.
pub fn parse_script_vars_json(
    val: Option<&serde_json::Value>,
) -> Result<Option<BTreeMap<String, String>>, String> {
    let Some(val) = val else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(map) = val.as_object() else {
        return Err("`vars` must be a JSON object of string values".to_string());
    };
    let mut vars = BTreeMap::new();
    for (raw_key, raw_val) in map {
        let key = raw_key.trim();
        if key.is_empty() || key.len() > MAX_VAR_KEY_BYTES {
            return Err(format!(
                "Variable key `{raw_key}` must be 1–{MAX_VAR_KEY_BYTES} bytes"
            ));
        }
        let Some(text) = raw_val.as_str() else {
            return Err(format!("Variable `{key}` must be a string value"));
        };
        if text.len() > MAX_VAR_VAL_BYTES {
            return Err(format!(
                "Variable `{key}` exceeds {MAX_VAR_VAL_BYTES} bytes"
            ));
        }
        vars.insert(key.to_string(), text.to_string());
        if vars.len() > MAX_SCRIPT_VARS {
            return Err(format!(
                "At most {MAX_SCRIPT_VARS} script variables allowed"
            ));
        }
    }
    Ok(Some(vars))
}

/// Parses optional JSON array of integer flow IDs (`flow_ids`) for `onAction(ctx)`.
pub fn parse_flow_ids_json(val: Option<&serde_json::Value>) -> Result<Option<Vec<u64>>, String> {
    let Some(val) = val else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(arr) = val.as_array() else {
        return Err("`flow_ids` must be an array of flow IDs".to_string());
    };
    let mut ids = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(id) = item.as_u64() else {
            return Err("`flow_ids` entries must be non-negative integers".to_string());
        };
        ids.push(id);
    }
    Ok(Some(ids))
}

/// Sanitizes and bounds a key-value map for script `vars`.
pub(crate) fn sanitize_script_vars_map(raw: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    for (k, v) in raw {
        let key = k.trim();
        if key.is_empty() || key.len() > MAX_VAR_KEY_BYTES || v.len() > MAX_VAR_VAL_BYTES {
            continue;
        }
        vars.insert(key.to_string(), v);
        if vars.len() >= MAX_SCRIPT_VARS {
            break;
        }
    }
    vars
}

/// Clamps and sanitizes a `[[scripts]]` list (caps count, deduplicates IDs, cleans `vars`).
pub fn sanitize_scripts(items: Vec<ScriptConfig>) -> Vec<ScriptConfig> {
    let mut out: Vec<ScriptConfig> = Vec::new();
    for item in items {
        let Ok(id) = sanitize_script_id(&item.id) else {
            continue;
        };
        if out.iter().any(|seen| seen.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        out.push(ScriptConfig {
            id,
            enabled: item.enabled,
            vars: sanitize_script_vars_map(item.vars),
        });
        if out.len() >= SCRIPT_CAP {
            break;
        }
    }
    out
}

/// Inserts or updates a `ScriptConfig`, replacing `prev_id` if renamed.
pub fn upsert_script_config(
    configs: &[ScriptConfig],
    next: ScriptConfig,
    prev_id: Option<&str>,
) -> Vec<ScriptConfig> {
    let prev = prev_id.map(str::trim).filter(|s| !s.is_empty());
    let mut list: Vec<ScriptConfig> = configs
        .iter()
        .filter(|cfg| {
            !cfg.id.eq_ignore_ascii_case(&next.id)
                || prev.is_some_and(|old| cfg.id.eq_ignore_ascii_case(old))
        })
        .cloned()
        .collect();
    if let Some(pos) = prev
        .and_then(|old| list.iter().position(|c| c.id.eq_ignore_ascii_case(old)))
        .or_else(|| {
            list.iter()
                .position(|c| c.id.eq_ignore_ascii_case(&next.id))
        })
    {
        list[pos] = next;
    } else {
        list.push(next);
    }
    sanitize_scripts(list)
}

/// Removes any `ScriptConfig` matching `id` (case-insensitive).
pub fn remove_script_config(configs: &[ScriptConfig], id: &str) -> Vec<ScriptConfig> {
    configs
        .iter()
        .filter(|cfg| !cfg.id.eq_ignore_ascii_case(id.trim()))
        .cloned()
        .collect()
}

/// Updates or inserts a script's `enabled` toggle in `[[scripts]]`.
pub fn set_script_enabled(configs: &[ScriptConfig], id: &str, enabled: bool) -> Vec<ScriptConfig> {
    let Ok(clean_id) = sanitize_script_id(id) else {
        return sanitize_scripts(configs.to_vec());
    };
    let mut next = configs.to_vec();
    if let Some(slot) = next
        .iter_mut()
        .find(|cfg| cfg.id.eq_ignore_ascii_case(&clean_id))
    {
        slot.enabled = enabled;
    } else {
        next.push(ScriptConfig {
            id: clean_id,
            enabled,
            vars: BTreeMap::new(),
        });
    }
    sanitize_scripts(next)
}

/// Transpiles a `<data_dir>/scripts/*.tsx|*.ts` script and extracts explicit export names.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn transpile_script_tsx(source: &str) -> Result<CompiledScriptProgram, String> {
    if source.len() > MAX_LAYOUT_SCRIPT_BYTES {
        return Err(format!(
            "script exceeds size limit ({MAX_LAYOUT_SCRIPT_BYTES} bytes)"
        ));
    }
    if source.trim().is_empty() {
        return Err("script cannot be empty".to_string());
    }
    compile_script_program(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_script_id_and_file_rejects_traversal_and_reserved() {
        assert_eq!(sanitize_script_id("biz-crypto").unwrap(), "biz-crypto");
        assert_eq!(sanitize_script_id("auth_v2.tsx").unwrap(), "auth_v2");
        assert!(sanitize_script_id("../evil").is_err());
        assert!(sanitize_script_id("a/b").is_err());
        assert!(sanitize_script_id("zniff-script").is_err());
        assert!(sanitize_script_id("zniff-hook").is_err());
        assert!(sanitize_script_id("").is_err());

        assert_eq!(sanitize_script_file("orders").unwrap(), "orders.tsx");
        assert_eq!(sanitize_script_file("dec.ts").unwrap(), "dec.ts");
        assert!(sanitize_script_file("../dec.tsx").is_err());
    }

    #[test]
    fn script_meta_parses_string_or_array_and_matches_vicanso_dev_rules_semantics() {
        let single = serde_json::json!({
            "name": "  Orders Interceptor  ",
            "match": "api.vicanso.dev/v1",
            "timeoutMs": 120
        });
        let meta = ScriptMeta::parse_json_value(&single).unwrap();
        assert_eq!(meta.name.as_deref(), Some("Orders Interceptor"));
        assert_eq!(meta.match_patterns, vec!["api.vicanso.dev/v1"]);
        assert_eq!(meta.timeout_ms, Some(120));
        assert!(meta.matches_location("api.vicanso.dev", "/v1/orders"));
        assert!(meta.matches_location("api.vicanso.dev", "/v1?page=1"));
        assert!(!meta.matches_location("api.vicanso.dev", "/v10/orders"));
        assert!(!meta.matches_location("cdn.vicanso.dev", "/v1/orders"));

        let multi = serde_json::json!({
            "match": ["*.vicanso.dev/auth", "gateway.vicanso.dev"]
        });
        let multi_meta = ScriptMeta::parse_json_value(&multi).unwrap();
        assert!(multi_meta.matches_location("sso.vicanso.dev", "/auth/token"));
        assert!(!multi_meta.matches_location("vicanso.dev", "/auth/token"));
        assert!(multi_meta.matches_location("gateway.vicanso.dev", "/anything"));
        assert!(!ScriptMeta::default().matches_location("api.vicanso.dev", "/v1"));
    }

    #[test]
    fn script_meta_rejects_invalid_fields_patterns_and_timeouts() {
        for bad in [
            serde_json::json!("bad"),
            serde_json::json!({ "unknown": true }),
            serde_json::json!({ "name": 42 }),
            serde_json::json!({ "match": 123 }),
            serde_json::json!({ "match": "" }),
            serde_json::json!({ "match": ["https://api.vicanso.dev/v1"] }),
            serde_json::json!({ "match": "/v1/only-path" }),
            serde_json::json!({ "match": "api.*.vicanso.dev" }),
            serde_json::json!({ "match": "api.vicanso.dev/v1?x=1" }),
            serde_json::json!({ "timeoutMs": "80" }),
            serde_json::json!({ "timeoutMs": 5 }),
            serde_json::json!({ "timeoutMs": 20_000 }),
        ] {
            assert!(
                ScriptMeta::parse_json_value(&bad).is_err(),
                "expected invalid meta: {bad}"
            );
        }
    }

    #[test]
    fn role_inference_and_config_sanitization_follow_adr0001() {
        let none = ScriptExports::default();
        assert!(none.is_empty());
        assert!(none.roles().is_empty());

        let all = ScriptExports {
            on_request: true,
            on_response: true,
            inspect: true,
            on_action: true,
        };
        assert_eq!(
            all.roles(),
            vec![
                ScriptRole::Interceptor,
                ScriptRole::Inspector,
                ScriptRole::Action,
            ]
        );
        assert_eq!(ScriptRole::Interceptor.as_str(), "interceptor");
        assert_eq!(ScriptRole::Inspector.as_str(), "inspector");
        assert_eq!(ScriptRole::Action.as_str(), "action");
        assert_eq!(
            ScriptExports {
                on_response: true,
                ..Default::default()
            }
            .roles(),
            vec![ScriptRole::Interceptor]
        );

        let validated = ScriptMeta {
            name: Some("  Clean  ".into()),
            match_patterns: vec!["api.vicanso.dev".into(), "API.VICANSO.DEV".into()],
            timeout_ms: Some(120),
        }
        .validate()
        .unwrap();
        assert_eq!(validated.name.as_deref(), Some("Clean"));
        assert_eq!(validated.match_patterns, vec!["api.vicanso.dev"]);
        assert_eq!(
            validated.effective_timeout_ms(DEFAULT_SCRIPT_TIMEOUT_MS),
            120
        );
        assert_eq!(
            ScriptMeta::default().effective_timeout_ms(DEFAULT_OFFLINE_SCRIPT_TIMEOUT_MS),
            2_000
        );

        let vars = parse_script_vars_text("# note\nENV=qa\nTOKEN=a=b\n").unwrap();
        assert_eq!(format_script_vars_text(&vars), "ENV=qa\nTOKEN=a=b");

        let sanitized = sanitize_scripts(vec![
            ScriptConfig {
                id: "orders".into(),
                enabled: false,
                vars,
            },
            ScriptConfig {
                id: "ORDERS".into(),
                enabled: true,
                vars: BTreeMap::new(),
            },
        ]);
        assert_eq!(sanitized.len(), 1);
        assert!(!sanitized[0].enabled);

        let upserted = upsert_script_config(
            &sanitized,
            ScriptConfig {
                id: "orders-v2".into(),
                enabled: true,
                vars: BTreeMap::new(),
            },
            Some("orders"),
        );
        assert_eq!(upserted.len(), 1);
        assert_eq!(upserted[0].id, "orders-v2");
        assert!(remove_script_config(&upserted, "ORDERS-V2").is_empty());

        let toggled = set_script_enabled(&sanitized, "orders", true);
        assert!(toggled[0].enabled);
        let added = set_script_enabled(&toggled, "audit", false);
        assert_eq!(added.len(), 2);
        assert!(!added[1].enabled);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn transpiles_adr0001_script_and_tracks_explicit_exports() {
        let src = r#"
import type { ScriptMeta, RequestContext, InspectContext, ActionContext } from "zniff/script";
import { Section, Badge, KeyValue } from "zniff/script";

function onRequest() {} // not exported!

export const meta: ScriptMeta = {
  name: "API Inspector",
  match: ["api.vicanso.dev/v1", "*.vicanso.dev/auth"],
  timeoutMs: 120,
};

export function onResponse(ctx: ResponseContext) {
  return { setHeaders: { "X-Env": ctx.vars.env ?? "dev" } };
}

export function inspect(ctx: InspectContext) {
  const token = ctx.req.header("authorization");
  return {
    overview: {
      view: (
        <Section title="Auth">
          <Badge tone={token ? "ok" : "warn"}>{token ? "Bearer" : "Anon"}</Badge>
          <KeyValue label="Host" value={ctx.host} />
        </Section>
      ),
    },
  };
}

export function onAction(ctx: ActionContext) {
  return { summary: ctx.filter };
}
"#;
        let compiled = transpile_script_tsx(src).expect("compile ADR-0001 script");
        assert!(compiled.exported_names.contains("meta"));
        assert!(compiled.exported_names.contains("onResponse"));
        assert!(compiled.exported_names.contains("inspect"));
        assert!(compiled.exported_names.contains("onAction"));
        assert!(!compiled.exported_names.contains("onRequest"));
        assert!(!compiled.js.contains("import "));
        assert!(!compiled.js.contains("export "));
        assert!(compiled.js.contains("__zniff_h(Section"));

        let bad_import = r#"import { Section } from "zniff/hook"; export function inspect() {}"#;
        assert!(transpile_script_tsx(bad_import).is_err());
    }

    #[test]
    fn inspect_result_and_action_report_roundtrip_and_merge_slots() {
        let mut combined = ScriptInspectResult::default();
        assert!(combined.is_empty());
        let first = ScriptInspectResult {
            overview: vec![PreviewCardNode::Divider],
            request: vec![PreviewCardNode::Divider],
            response: Vec::new(),
        };
        let second = ScriptInspectResult {
            overview: vec![PreviewCardNode::Divider],
            request: Vec::new(),
            response: vec![PreviewCardNode::Divider],
        };
        combined.merge_from(first);
        combined.merge_from(second);
        assert!(!combined.is_empty());
        assert_eq!(combined.overview.len(), 1);
        assert_eq!(combined.request.len(), 1);
        assert_eq!(combined.response.len(), 1);
        assert!(combined.estimated_bytes() > 64);

        let report = ScriptActionReport {
            script_id: "orders".into(),
            summary: "ok".into(),
            view: vec![PreviewCardNode::Divider],
            duration_ms: 12,
        };
        let encoded = serde_json::to_string(&report).unwrap();
        assert!(!encoded.contains("cards"));
        assert!(encoded.contains("\"scriptId\":\"orders\""));
    }
}
