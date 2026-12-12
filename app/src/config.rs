//! User settings in one `config.toml`. The system-proxy snapshot stays in its
//! own file: a failed write while restoring the proxy must not take the port
//! and rules with it.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::i18n::{Lang, parse_pref};
use crate::present::DEFAULT_PORT;

const FILE_NAME: &str = "config.toml";
const DEV_FILE_NAME: &str = "config.dev.toml";
pub const DEV_DEFAULT_PORT: u16 = 8878;

/// True in debug builds (outside `cargo test`) or when `ZNIFF_DEV` is enabled.
/// Dev mode isolates `config.dev.toml` and `proxy-snapshot.dev.toml` while
/// sharing `ca.crt` and `ca.key`.
pub fn is_dev_mode() -> bool {
    cfg!(all(debug_assertions, not(test))) || is_dev_env(std::env::var("ZNIFF_DEV").ok().as_deref())
}

pub fn is_dev_env(val: Option<&str>) -> bool {
    val.is_some_and(|text| {
        let trimmed = text.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

pub fn config_file_name(dev: bool) -> &'static str {
    if dev { DEV_FILE_NAME } else { FILE_NAME }
}

pub fn default_listen_port(dev: bool) -> u16 {
    if dev { DEV_DEFAULT_PORT } else { DEFAULT_PORT }
}

static PROXY_AUTH_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

/// Overrides `proxy_auth` for the current process (used by `--proxy-auth`).
pub fn set_proxy_auth_override(auth: impl Into<String>) {
    *PROXY_AUTH_OVERRIDE
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(auth.into().trim().to_string());
}

pub fn resolve_proxy_auth(cli: Option<&str>, env: Option<&str>, saved: &str) -> String {
    if let Some(cli) = cli {
        return cli.trim().to_string();
    }
    if let Some(env) = env {
        return env.trim().to_string();
    }
    saved.trim().to_string()
}

pub const ALLOW_HOSTS_ENV: &str = "ZNIFF_ALLOW_HOSTS";
pub const STRICT_ALLOW_HOSTS_ENV: &str = "ZNIFF_STRICT_ALLOW_HOSTS";

/// Resolved machine-level proxy host allow-list state at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeAllowHosts {
    pub text: String,
    pub strict: bool,
    pub locked: bool,
}

static ALLOW_HOSTS_OVERRIDE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static STRICT_ALLOW_HOSTS_OVERRIDE: AtomicBool = AtomicBool::new(false);

fn allow_hosts_override_slot() -> &'static Mutex<Option<String>> {
    ALLOW_HOSTS_OVERRIDE.get_or_init(|| Mutex::new(None))
}

/// Overrides `allow_hosts` for the current process (used by `--allow-hosts`).
pub fn set_allow_hosts_override(hosts: impl Into<String>) {
    *allow_hosts_override_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(hosts.into().trim().to_string());
}

/// Enables strict deny-by-default host policy for the current process (`--strict-allow-hosts`).
pub fn set_strict_allow_hosts_override(strict: bool) {
    STRICT_ALLOW_HOSTS_OVERRIDE.store(strict, Ordering::Relaxed);
}

/// Resolves whether strict deny-by-default host policy is enabled.
pub fn resolve_strict_allow_hosts(cli: bool, env: Option<&str>) -> bool {
    cli || is_dev_env(env)
}

/// Resolves effective allowed hosts and lock state with `CLI > env > config.toml` precedence.
/// Empty `ZNIFF_ALLOW_HOSTS` falls back to saved config to stay friendly to Compose `${VAR:-}`.
pub fn resolve_allow_hosts(
    cli: Option<&str>,
    env: Option<&str>,
    saved: &str,
    strict: bool,
) -> RuntimeAllowHosts {
    if let Some(cli) = cli.map(str::trim).filter(|s| !s.is_empty()) {
        return RuntimeAllowHosts {
            text: cli.to_string(),
            strict,
            locked: true,
        };
    }
    if let Some(env) = env.map(str::trim).filter(|s| !s.is_empty()) {
        return RuntimeAllowHosts {
            text: env.to_string(),
            strict,
            locked: true,
        };
    }
    RuntimeAllowHosts {
        text: saved.trim().to_string(),
        strict,
        locked: false,
    }
}

/// Resolves runtime allowed hosts from process flags, environment variables, and saved config.
pub fn runtime_allow_hosts(saved: &str) -> RuntimeAllowHosts {
    let cli_hosts = allow_hosts_override_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    let env_hosts = std::env::var(ALLOW_HOSTS_ENV).ok();
    let strict = resolve_strict_allow_hosts(
        STRICT_ALLOW_HOSTS_OVERRIDE.load(Ordering::Relaxed),
        std::env::var(STRICT_ALLOW_HOSTS_ENV).ok().as_deref(),
    );
    resolve_allow_hosts(cli_hosts.as_deref(), env_hosts.as_deref(), saved, strict)
}

pub fn runtime_proxy_auth(saved: &str) -> String {
    let cli = PROXY_AUTH_OVERRIDE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    let env = std::env::var("ZNIFF_PROXY_AUTH").ok();
    resolve_proxy_auth(cli.as_deref(), env.as_deref(), saved)
}

/// Left pane width when `config.toml` has no `list_width`.
pub const LIST_WIDTH_DEFAULT: u32 = 660;
pub const LIST_WIDTH_MIN: u32 = 280;
pub const LIST_WIDTH_MAX: u32 = 1100;
pub const LIST_HEIGHT_MIN: u32 = 160;
pub const LIST_HEIGHT_MAX: u32 = 720;
pub const SIDEBAR_WIDTH_DEFAULT: u32 = 218;
pub const SIDEBAR_WIDTH_MIN: u32 = 176;
pub const SIDEBAR_WIDTH_MAX: u32 = 340;

/// Window size when `config.toml` has no `window_width` / `window_height`.
pub const WINDOW_WIDTH_DEFAULT: u32 = 1200;
pub const WINDOW_WIDTH_MIN: u32 = 720;
pub const WINDOW_WIDTH_MAX: u32 = 7680;
pub const WINDOW_HEIGHT_DEFAULT: u32 = 760;
pub const WINDOW_HEIGHT_MIN: u32 = 480;
pub const WINDOW_HEIGHT_MAX: u32 = 4320;

pub fn clamp_list_width(width: u32) -> u32 {
    width.clamp(LIST_WIDTH_MIN, LIST_WIDTH_MAX)
}

pub fn clamp_sidebar_width(width: u32) -> u32 {
    width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX)
}

pub fn clamp_window_width(width: u32) -> u32 {
    width.clamp(WINDOW_WIDTH_MIN, WINDOW_WIDTH_MAX)
}

pub fn clamp_window_height(height: u32) -> u32 {
    height.clamp(WINDOW_HEIGHT_MIN, WINDOW_HEIGHT_MAX)
}

pub fn parse_window_display_id(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
    if trimmed.is_empty() || trimmed.len() > 16 {
        return None;
    }
    u64::from_str_radix(trimmed, 16).ok()
}

pub const LAYOUT_PANE_SIZE_MIN: u32 = 120;
pub const LAYOUT_PANE_SIZE_MAX: u32 = 4096;

pub fn clamp_layout_pane_size(size: u32) -> u32 {
    size.clamp(LAYOUT_PANE_SIZE_MIN, LAYOUT_PANE_SIZE_MAX)
}

/// Normalizes `Config::active_layout` (empty string selects built-in `layout_mode`).
pub fn sanitize_layout_id_pref(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .strip_suffix(".tsx")
        .or_else(|| raw.trim().strip_suffix(".ts"))
        .unwrap_or_else(|| raw.trim());
    if trimmed.is_empty()
        || trimmed.len() > 48
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "split" | "top_bottom" | "default" | "zniff-layout"
    ) {
        return String::new();
    }
    trimmed.to_string()
}

/// Sanitizes persisted per-layout splitter pixel sizes (`layout_id -> node_path -> px`).
pub fn sanitize_layout_pane_sizes(
    raw: BTreeMap<String, BTreeMap<String, u32>>,
) -> BTreeMap<String, BTreeMap<String, u32>> {
    let mut out = BTreeMap::new();
    for (layout_id, panes) in raw.into_iter().take(64) {
        let id = sanitize_layout_id_pref(&layout_id);
        if id.is_empty() {
            continue;
        }
        let mut clean_panes = BTreeMap::new();
        for (path, size) in panes.into_iter().take(32) {
            let trimmed = path.trim();
            if trimmed.is_empty() || trimmed.len() > 64 {
                continue;
            }
            clean_panes.insert(trimmed.to_string(), clamp_layout_pane_size(size));
        }
        if !clean_panes.is_empty() {
            out.insert(id, clean_panes);
        }
    }
    out
}

pub fn format_window_display_id(id: u64) -> String {
    format!("{id:016x}")
}

pub fn normalize_window_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "maximized" => "maximized".to_string(),
        "fullscreen" | "full_screen" | "full-screen" => "fullscreen".to_string(),
        _ => String::new(),
    }
}

const LEGACY: &[&str] = &[
    "listen-port",
    "listen-all",
    "use-system-proxy",
    "language",
    "bypass-hosts",
    "rules",
    "upstream-proxy",
];

/// Color scheme preference persisted in `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::System
    }
}

impl Serialize for ThemeMode {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThemeMode {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::parse(&text))
    }
}

/// Curated UI + monospace font sets persisted in `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontPreset {
    #[default]
    Default,
    System,
    ModernSans,
    Developer,
    CjkReading,
    Classic,
}

impl FontPreset {
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::System,
        Self::ModernSans,
        Self::Developer,
        Self::CjkReading,
        Self::Classic,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::System => "system",
            Self::ModernSans => "modern_sans",
            Self::Developer => "developer",
            Self::CjkReading => "cjk_reading",
            Self::Classic => "classic",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "system" => Self::System,
            "modern_sans" => Self::ModernSans,
            "developer" => Self::Developer,
            "cjk_reading" => Self::CjkReading,
            "classic" => Self::Classic,
            _ => Self::Default,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

impl Serialize for FontPreset {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for FontPreset {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::parse(&text))
    }
}

/// Normalizes a user-configured font family or comma-separated fallback stack:
/// collapses `\r`/`\n`/`\t` whitespace, strips control characters, trims
/// outer whitespace and commas, and caps length at 256 Unicode scalar values.
pub fn sanitize_font_family(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t' | ' ') {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    let trimmed = out.trim().trim_matches(',').trim();
    if trimmed.chars().count() <= 256 {
        trimmed.to_string()
    } else {
        trimmed
            .chars()
            .take(256)
            .collect::<String>()
            .trim()
            .trim_end_matches(',')
            .trim()
            .to_string()
    }
}

pub const UI_ZOOM_MIN: u16 = 80;
pub const UI_ZOOM_MAX: u16 = 150;
pub const UI_ZOOM_STEP: u16 = 10;
pub const UI_ZOOM_DEFAULT: u16 = 100;

pub fn clamp_ui_zoom(zoom: u16) -> u16 {
    if zoom == 0 {
        return UI_ZOOM_DEFAULT;
    }
    zoom.clamp(UI_ZOOM_MIN, UI_ZOOM_MAX)
}

fn default_ui_zoom() -> u16 {
    UI_ZOOM_DEFAULT
}

fn is_default_ui_zoom(zoom: &u16) -> bool {
    *zoom == UI_ZOOM_DEFAULT
}

/// How long paths/URLs and hosts are truncated in the flow list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListEllipsize {
    Head,
    #[default]
    Middle,
    Tail,
}

impl ListEllipsize {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Middle => "middle",
            Self::Tail => "tail",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "head" | "start" => Self::Head,
            "tail" | "end" => Self::Tail,
            _ => Self::Middle,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Middle
    }
}

impl Serialize for ListEllipsize {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ListEllipsize {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::parse(&text))
    }
}

/// What the Path column displays in the flow list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathDisplay {
    #[default]
    Auto,
    PathOnly,
    HostAndPath,
    FullUrl,
}

impl PathDisplay {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::PathOnly => "path_only",
            Self::HostAndPath => "host_and_path",
            Self::FullUrl => "full_url",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "path" | "path_only" | "path-only" => Self::PathOnly,
            "host_path" | "host_and_path" | "host-and-path" | "domain_path" => Self::HostAndPath,
            "full_url" | "full-url" | "url" => Self::FullUrl,
            _ => Self::Auto,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }
}

impl Serialize for PathDisplay {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PathDisplay {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::parse(&text))
    }
}

/// Main workspace pane layout mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    #[default]
    Split,
    TopBottom,
}

impl LayoutMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::TopBottom => "top_bottom",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "top_bottom" | "top-bottom" | "vertical" => Self::TopBottom,
            _ => Self::Split,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Split
    }
}

impl Serialize for LayoutMode {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for LayoutMode {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self::parse(&text))
    }
}

/// One named set of proxy rules saved by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRuleSet {
    pub name: String,
    pub rules: String,
}

/// One named snapshot of the filter panel and the rules panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProfile {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub filter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bypass_hosts: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rules: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub upstream_proxy: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub rules_enabled: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub breaks_enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub show_tunnel_failures: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileExport {
    #[serde(default, alias = "saved_profiles")]
    pub profiles: Vec<SavedProfile>,
}

fn sanitize_profile(mut profile: SavedProfile) -> Option<SavedProfile> {
    profile.name = profile.name.trim().to_string();
    profile.filter = profile.filter.trim().to_string();
    profile.bypass_hosts = profile.bypass_hosts.trim().to_string();
    profile.rules = profile.rules.trim().to_string();
    profile.upstream_proxy = profile.upstream_proxy.trim().to_string();
    if profile.name.is_empty() {
        return None;
    }
    if profile.filter.is_empty()
        && profile.bypass_hosts.is_empty()
        && profile.rules.is_empty()
        && profile.upstream_proxy.is_empty()
    {
        return None;
    }
    Some(profile)
}

pub fn export_profiles_toml(profiles: &[SavedProfile]) -> std::result::Result<String, String> {
    let cleaned: Vec<SavedProfile> = profiles
        .iter()
        .cloned()
        .filter_map(sanitize_profile)
        .collect();
    if cleaned.is_empty() {
        return Err("no saved setups to export".to_string());
    }
    toml::to_string_pretty(&ProfileExport { profiles: cleaned }).map_err(|err| err.to_string())
}

pub fn parse_profiles_toml(text: &str) -> std::result::Result<Vec<SavedProfile>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("empty TOML".to_string());
    }
    if let Ok(bundle) = toml::from_str::<ProfileExport>(trimmed) {
        let cleaned: Vec<SavedProfile> = bundle
            .profiles
            .into_iter()
            .filter_map(sanitize_profile)
            .collect();
        if !cleaned.is_empty() {
            return Ok(cleaned);
        }
    }
    let single = toml::from_str::<SavedProfile>(trimmed).map_err(|err| err.to_string())?;
    sanitize_profile(single)
        .map(|profile| vec![profile])
        .ok_or_else(|| "no valid setup found in TOML".to_string())
}

pub fn merge_imported_profiles(
    existing: &[SavedProfile],
    incoming: &[SavedProfile],
    cap: usize,
) -> Vec<SavedProfile> {
    let mut out: Vec<SavedProfile> = Vec::new();
    for item in incoming.iter().cloned().filter_map(sanitize_profile) {
        if !out
            .iter()
            .any(|seen| seen.name.eq_ignore_ascii_case(&item.name))
        {
            out.push(item);
        }
    }
    for item in existing.iter().cloned() {
        if !out
            .iter()
            .any(|seen| seen.name.eq_ignore_ascii_case(&item.name))
        {
            out.push(item);
        }
    }
    out.truncate(cap);
    out
}

/// Maximum number of independent rule groups persisted in `config.toml`.
pub const RULE_GROUP_CAP: usize = 32;

/// Maximum number of saved watch alert rules persisted in `config.toml`.
pub const WATCH_RULE_CAP: usize = 16;

/// One saved filter expression monitored for live hits and toast alerts (E6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchRule {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub filter: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
}

/// Trims watch rule fields, drops empty filters, deduplicates by filter case-insensitively,
/// and caps the list at [`WATCH_RULE_CAP`].
pub fn sanitize_watch_rules(rules: Vec<WatchRule>) -> Vec<WatchRule> {
    let mut out: Vec<WatchRule> = Vec::new();
    for mut rule in rules {
        rule.name = rule.name.trim().to_string();
        rule.filter = rule.filter.trim().to_string();
        if rule.filter.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|seen| seen.filter.eq_ignore_ascii_case(&rule.filter))
        {
            out.push(rule);
        }
        if out.len() >= WATCH_RULE_CAP {
            break;
        }
    }
    out
}

/// One toggleable named rule group evaluated alongside workspace `rules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleGroup {
    pub name: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rules: String,
}

/// Trims group names, drops empty names, deduplicates case-insensitively (keeping first),
/// and caps the list at [`RULE_GROUP_CAP`].
pub fn sanitize_rule_groups(groups: Vec<RuleGroup>) -> Vec<RuleGroup> {
    let mut out: Vec<RuleGroup> = Vec::new();
    for mut group in groups {
        group.name = group.name.trim().to_string();
        if group.name.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|seen| seen.name.eq_ignore_ascii_case(&group.name))
        {
            out.push(group);
        }
        if out.len() >= RULE_GROUP_CAP {
            break;
        }
    }
    out
}

/// Inserts or updates a named [`RuleGroup`] (matching case-insensitively) and clamps at [`RULE_GROUP_CAP`].
pub fn upsert_rule_group(
    existing: &[RuleGroup],
    name: &str,
    rules: &str,
    enabled: bool,
) -> Vec<RuleGroup> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return sanitize_rule_groups(existing.to_vec());
    }
    let clean_rules = rules.trim().to_string();
    let mut next = existing.to_vec();
    if let Some(slot) = next
        .iter_mut()
        .find(|item| item.name.eq_ignore_ascii_case(clean_name))
    {
        slot.rules = clean_rules;
        slot.enabled = enabled;
    } else {
        next.push(RuleGroup {
            name: clean_name.to_string(),
            enabled,
            rules: clean_rules,
        });
    }
    sanitize_rule_groups(next)
}

/// Maximum number of Compose recent requests persisted in `config.toml`.
pub const COMPOSE_HISTORY_CAP: usize = 20;

/// One persisted Compose request entry in [`Config::compose_history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeHistoryItem {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub headers: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

/// Trims method/url, drops blank URLs, deduplicates keeping newest first,
/// and truncates at [`COMPOSE_HISTORY_CAP`].
pub fn sanitize_compose_history(items: Vec<ComposeHistoryItem>) -> Vec<ComposeHistoryItem> {
    let mut out: Vec<ComposeHistoryItem> = Vec::new();
    for mut item in items {
        item.url = item.url.trim().to_string();
        if item.url.is_empty() {
            continue;
        }
        let method = item.method.trim();
        item.method = if method.is_empty() {
            "GET".to_string()
        } else {
            method.to_string()
        };
        if !out.contains(&item) {
            out.push(item);
        }
        if out.len() >= COMPOSE_HISTORY_CAP {
            break;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RawConfig", into = "RawConfig")]
pub struct Config {
    pub listen_port: u16,
    pub listen_all: bool,
    pub use_system_proxy: bool,
    /// `None` follows the system locale. Only `zh` and `en` are stored.
    pub language: Option<String>,
    /// Name of the active entry in `saved_profiles`, or empty when using an unnamed setup.
    pub active_profile: String,
    pub bypass_hosts: String,
    pub rules: String,
    pub upstream_proxy: String,
    pub rules_enabled: bool,
    pub breaks_enabled: bool,
    /// On unless the file says otherwise, so an older `config.toml` keeps today's list.
    pub show_id: bool,
    pub show_method: bool,
    pub show_status: bool,
    pub show_protocol: bool,
    pub show_path: bool,
    pub show_gap: bool,
    /// On unless the file says otherwise. Time from the request to the full response.
    pub show_elapsed: bool,
    pub show_host: bool,
    pub show_client_ip: bool,
    pub show_size: bool,
    /// False shows only `flow.path` in the Path column; true shows `flow.url`.
    pub show_full_url: bool,
    /// What the Path column displays (`auto`, `path_only`, `host_and_path`, `full_url`).
    pub path_display: PathDisplay,
    /// Where to ellipsize overflowing Path/URL and Host cells (`head`, `middle`, `tail`).
    pub ellipsize: ListEllipsize,
    /// False draws monospaced text in the bundled JetBrains Mono; true uses the system's.
    pub system_mono_font: bool,
    /// Curated UI + monospace font set preset (`default`, `system`, `modern_sans`, `developer`, `cjk_reading`, `classic`).
    pub font_preset: FontPreset,
    /// Custom UI font family or comma-separated fallback stack (`""` uses the preset).
    pub ui_font: String,
    /// Custom monospaced font family or fallback stack (`""` uses the preset, `"bundled"`, or `"system"`).
    pub mono_font: String,
    /// Color scheme preference (`system`, `light`, `dark`).
    pub theme_mode: ThemeMode,
    /// UI and monospace font zoom percentage (`80..=150`, default `100`).
    pub ui_zoom: u16,
    /// Replaces translucent window and overlay materials with high-contrast solid surfaces.
    pub reduce_transparency: bool,
    pub layout_mode: LayoutMode,
    pub active_layout: String,
    pub layout_pane_sizes: BTreeMap<String, BTreeMap<String, u32>>,
    pub sidebar_collapsed: bool,
    pub sidebar_width: u32,
    pub list_width: u32,
    pub list_height: u32,
    pub window_width: u32,
    pub window_height: u32,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    /// Persistent display identifier (16-char lowercase hex of `nsh_core::desktop::DisplayId`).
    pub window_display_id: Option<String>,
    /// Window mode when not normal: `""` (normal), `"maximized"`, or `"fullscreen"`.
    pub window_mode: String,
    /// When true on desktop, closing the main window hides it to the system tray instead of quitting.
    pub show_tray: bool,
    pub minimize_to_tray: bool,
    pub onboarding_strip_dismissed: bool,
    /// Pretty is the body default unless the file says otherwise.
    pub default_pretty: bool,
    /// JSON bodies open in the interactive tree view by default when pretty is enabled.
    pub default_json_tree: bool,
    /// Persisted collapsed detail cards (`req_headers`, `res_headers`, `query`, `req_body`, `res_body`, `messages`).
    pub folded_cards: Vec<String>,
    /// Origin TLS probe failures stay out of the list unless this is on.
    pub show_tunnel_failures: bool,
    /// Non-HTTP custom TCP / TLS tunnels stay hidden in the list unless this is on.
    pub show_non_http: bool,
    /// Restored into the filter box on the next launch.
    pub filter: String,
    /// The last window was capturing. The next launch presses Start itself.
    pub capturing: bool,
    /// Filters the user saved on purpose. Newest first.
    pub saved_filters: Vec<String>,
    /// Named rule presets the user saved on purpose. Newest first.
    pub saved_rules: Vec<SavedRuleSet>,
    /// Filter, bypass, rules, and upstream saved as one preset. Newest first.
    pub saved_profiles: Vec<SavedProfile>,
    /// Recent setup snapshots (up to 10, newest first) for recovering previous versions.
    pub profile_history: Vec<SavedProfile>,
    /// Named rule groups stacked alongside workspace `rules`.
    pub rule_groups: Vec<RuleGroup>,
    /// Configured ADR-0001 scripts (`[[scripts]]`: `id`, `enabled`, `vars`).
    pub scripts: Vec<crate::script_spec::ScriptConfig>,
    /// Saved filter expressions watched for live hit counts and toast alerts (E6).
    pub watch_rules: Vec<WatchRule>,
    /// Persisted recent Compose requests (up to [`COMPOSE_HISTORY_CAP`], newest first).
    pub compose_history: Vec<ComposeHistoryItem>,
    /// Dragged list-column widths, in points, keyed by `method`, `path`, and the rest.
    pub column_widths: HashMap<String, u32>,
    pub column_widths_top_bottom: HashMap<String, u32>,
    /// Custom list-column order when reordered from [`DEFAULT_COLUMN_ORDER`].
    pub column_order: Vec<String>,
    /// Sanitize sensitive headers, query params, and JSON/form fields on HAR/HTML export and live share.
    pub redact_export: bool,
    /// When `redact_export` is enabled, replace binary or unstructured bodies with a placeholder instead of exporting raw bytes.
    pub redact_strict: bool,
    /// Extra comma-separated sensitive header or field names to redact on export/share.
    pub redact_fields: String,
    /// Base URL of a `zniff --relay` process, such as `http://10.0.0.1:8877`.
    /// Empty keeps the share link on this computer.
    pub relay_url: String,
    /// Bearer token sent with share uploads. The relay process expects the same value.
    pub relay_token: String,
    /// Accept relay uploads on the capture port. Off until the user turns it on.
    pub relay_accept: bool,
    /// HTTP Basic `user:pass` that `zniff --relay` asks viewers for. Empty keeps
    /// share pages open. `--view-auth` and `ZNIFF_RELAY_VIEW_AUTH` override it.
    pub relay_view_auth: String,
    /// HTTP Basic `user:pass` for the `zniff --web` console. Empty keeps it open.
    /// `--web-auth` and `ZNIFF_WEB_AUTH` override it.
    pub web_auth: String,
    /// Optional HTTP Basic credential (`user:pass`) required on the capture port.
    /// Belongs to this machine; omitted from saved profiles.
    pub proxy_auth: String,
    /// Optional allowed host rules enforced on the capture port, map-remote, and replay.
    /// Belongs to this machine; omitted from saved profiles.
    pub allow_hosts: String,
    /// Active external root CA provider id (`"whistle"`, `"mitmproxy"`, `"mkcert"`, `"proxyman"`),
    /// or empty when using zniff's own built-in root CA.
    pub external_ca: String,
    /// macOS transparent proxy: capture all non-excluded apps rather than only `tp_targets`.
    pub tp_capture_all: bool,
    /// macOS transparent proxy: comma/newline-separated target app names or bundle IDs.
    pub tp_targets: String,
    /// macOS transparent proxy: drop outbound UDP 443 to force HTTP/3 fallback to HTTPS TCP.
    pub tp_block_quic: bool,
    /// Reverse proxy listener settings and host-to-upstream route mappings.
    pub reverse_proxy: crate::reverse_proxy::ReverseProxyConfig,
    /// User-configurable proxy forwarding and relay timeouts (seconds).
    pub timeouts: ProxyTimeouts,
}

pub const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 20;
pub const DEFAULT_RESPONSE_HEADER_TIMEOUT_SECS: u64 = 0;
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 45;
pub const DEFAULT_RELAY_TIMEOUT_SECS: u64 = 5;
pub const MAX_PROXY_TIMEOUT_SECS: u64 = 3600;
pub const MAX_RELAY_TIMEOUT_SECS: u64 = 300;

fn default_connect_timeout_secs() -> u64 {
    DEFAULT_CONNECT_TIMEOUT_SECS
}

fn default_idle_timeout_secs() -> u64 {
    DEFAULT_IDLE_TIMEOUT_SECS
}

fn default_relay_timeout_secs() -> u64 {
    DEFAULT_RELAY_TIMEOUT_SECS
}

/// User-configurable forwarding and relay timeouts (in seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyTimeouts {
    /// TCP/SOCKS dial, TLS handshake, and inbound request-header read timeout (`1..=3600` s).
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_secs: u64,
    /// Upstream response-header timeout (`0` = no limit, `1..=3600` s).
    #[serde(default)]
    pub response_header_secs: u64,
    /// Upstream idle connection pool eviction timeout (`1..=3600` s).
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_secs: u64,
    /// Relay push/receive socket I/O timeout (`1..=300` s).
    #[serde(default = "default_relay_timeout_secs")]
    pub relay_secs: u64,
}

impl Default for ProxyTimeouts {
    fn default() -> Self {
        Self {
            connect_secs: DEFAULT_CONNECT_TIMEOUT_SECS,
            response_header_secs: DEFAULT_RESPONSE_HEADER_TIMEOUT_SECS,
            idle_secs: DEFAULT_IDLE_TIMEOUT_SECS,
            relay_secs: DEFAULT_RELAY_TIMEOUT_SECS,
        }
    }
}

impl ProxyTimeouts {
    pub fn sanitized(self) -> Self {
        Self {
            connect_secs: self.connect_secs.clamp(1, MAX_PROXY_TIMEOUT_SECS),
            response_header_secs: self.response_header_secs.min(MAX_PROXY_TIMEOUT_SECS),
            idle_secs: self.idle_secs.clamp(1, MAX_PROXY_TIMEOUT_SECS),
            relay_secs: self.relay_secs.clamp(1, MAX_RELAY_TIMEOUT_SECS),
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn connect_timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(self.connect_secs.clamp(1, MAX_PROXY_TIMEOUT_SECS))
    }

    pub fn response_header_timeout(self) -> Option<std::time::Duration> {
        let secs = self.response_header_secs.min(MAX_PROXY_TIMEOUT_SECS);
        (secs > 0).then(|| std::time::Duration::from_secs(secs))
    }

    pub fn idle_timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(self.idle_secs.clamp(1, MAX_PROXY_TIMEOUT_SECS))
    }

    #[cfg(test)]
    pub fn parse_secs(raw: &str, min: u64, max: u64) -> Option<u64> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let val = trimmed.parse::<u64>().ok()?;
        (min..=max).contains(&val).then_some(val)
    }
}

pub fn normalize_external_ca(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "whistle" => "whistle".to_string(),
        "mitmproxy" => "mitmproxy".to_string(),
        "mkcert" => "mkcert".to_string(),
        "proxyman" => "proxyman".to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RawConfig {
    #[serde(default)]
    listen_port: u16,
    #[serde(default)]
    listen_all: bool,
    #[serde(default)]
    use_system_proxy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bypass_hosts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upstream_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    breaks_enabled: Option<bool>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_id: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_method: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_status: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    show_protocol: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_path: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_gap: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_elapsed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    show_host: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    show_client_ip: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_size: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    show_full_url: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path_display: Option<PathDisplay>,
    #[serde(default, skip_serializing_if = "ListEllipsize::is_default")]
    ellipsize: ListEllipsize,
    #[serde(default, skip_serializing_if = "is_false")]
    system_mono_font: bool,
    #[serde(default, skip_serializing_if = "FontPreset::is_default")]
    font_preset: FontPreset,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    ui_font: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mono_font: String,
    #[serde(default, skip_serializing_if = "ThemeMode::is_default")]
    theme_mode: ThemeMode,
    #[serde(
        default = "default_ui_zoom",
        skip_serializing_if = "is_default_ui_zoom"
    )]
    ui_zoom: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    reduce_transparency: bool,
    #[serde(default, skip_serializing_if = "LayoutMode::is_default")]
    layout_mode: LayoutMode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    active_layout: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    layout_pane_sizes: BTreeMap<String, BTreeMap<String, u32>>,
    #[serde(default, skip_serializing_if = "is_false")]
    sidebar_collapsed: bool,
    #[serde(
        default = "default_sidebar_width",
        skip_serializing_if = "is_default_sidebar_width"
    )]
    sidebar_width: u32,
    #[serde(
        default = "default_list_width",
        skip_serializing_if = "is_default_list_width"
    )]
    list_width: u32,
    #[serde(
        default = "default_list_height",
        skip_serializing_if = "is_default_list_height"
    )]
    list_height: u32,
    #[serde(
        default = "default_window_width",
        skip_serializing_if = "is_default_window_width"
    )]
    window_width: u32,
    #[serde(
        default = "default_window_height",
        skip_serializing_if = "is_default_window_height"
    )]
    window_height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_display_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    window_mode: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    show_tray: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    minimize_to_tray: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    onboarding_strip_dismissed: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    default_pretty: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    default_json_tree: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folded_cards: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    show_tunnel_failures: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    show_non_http: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filter: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    capturing: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    column_order: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    redact_export: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    redact_strict: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    redact_fields: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    relay_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    relay_token: String,
    #[serde(default, skip_serializing_if = "is_false")]
    relay_accept: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    relay_view_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    web_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    proxy_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    allow_hosts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_ca: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    tp_capture_all: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tp_targets: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    tp_block_quic: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::reverse_proxy::ReverseProxyConfig::is_default"
    )]
    reverse_proxy: crate::reverse_proxy::ReverseProxyConfig,
    #[serde(default, skip_serializing_if = "ProxyTimeouts::is_default")]
    timeouts: ProxyTimeouts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_filters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_rules: Vec<SavedRuleSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    saved_profiles: Vec<SavedProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    profile_history: Vec<SavedProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rule_groups: Vec<RuleGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scripts: Vec<crate::script_spec::ScriptConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    watch_rules: Vec<WatchRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    compose_history: Vec<ComposeHistoryItem>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    column_widths: HashMap<String, u32>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    column_widths_top_bottom: HashMap<String, u32>,
}

impl From<RawConfig> for Config {
    fn from(raw: RawConfig) -> Self {
        let mut saved_filters = raw.saved_filters;
        let mut saved_rules = raw.saved_rules;
        let mut saved_profiles = raw.saved_profiles;
        let mut profile_history = raw.profile_history;
        let rule_groups = sanitize_rule_groups(raw.rule_groups);
        let scripts = crate::script_spec::sanitize_scripts(raw.scripts);
        let watch_rules = sanitize_watch_rules(raw.watch_rules);
        let compose_history = sanitize_compose_history(raw.compose_history);
        clamp_saved_filters(&mut saved_filters);
        clamp_saved_rules(&mut saved_rules);
        migrate_saved_profiles_from(&saved_filters, &saved_rules, &mut saved_profiles);
        clamp_profile_history(&mut profile_history);

        let explicit_active = raw
            .active_profile
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());

        let (
            active_profile,
            filter,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled,
            breaks_enabled,
            show_tunnel_failures,
        ) = if let Some(preset) = explicit_active.and_then(|name| {
            saved_profiles
                .iter()
                .find(|item| item.name.eq_ignore_ascii_case(name))
        }) {
            (
                preset.name.clone(),
                raw.filter.unwrap_or_else(|| preset.filter.clone()),
                raw.bypass_hosts
                    .unwrap_or_else(|| preset.bypass_hosts.clone()),
                raw.rules.unwrap_or_else(|| preset.rules.clone()),
                raw.upstream_proxy
                    .unwrap_or_else(|| preset.upstream_proxy.clone()),
                raw.rules_enabled.unwrap_or(preset.rules_enabled),
                raw.breaks_enabled.unwrap_or(preset.breaks_enabled),
                raw.show_tunnel_failures
                    .unwrap_or(preset.show_tunnel_failures),
            )
        } else {
            let filter = raw.filter.unwrap_or_default();
            let bypass_hosts = raw.bypass_hosts.unwrap_or_default();
            let rules = raw.rules.unwrap_or_default();
            let upstream_proxy = raw.upstream_proxy.unwrap_or_default();
            let mut rules_enabled = raw.rules_enabled.unwrap_or(true);
            let mut breaks_enabled = raw.breaks_enabled.unwrap_or(true);
            let show_tunnel_failures = raw.show_tunnel_failures.unwrap_or(false);
            let has_setup_content = !filter.trim().is_empty()
                || !bypass_hosts.trim().is_empty()
                || !rules.trim().is_empty()
                || !upstream_proxy.trim().is_empty();
            let inferred_active = if raw.active_profile.is_none() && has_setup_content {
                let probe = SavedProfile {
                    name: String::new(),
                    filter: filter.clone(),
                    bypass_hosts: bypass_hosts.clone(),
                    rules: rules.clone(),
                    upstream_proxy: upstream_proxy.clone(),
                    rules_enabled,
                    breaks_enabled,
                    show_tunnel_failures,
                };
                if let Some(preset) = saved_profiles
                    .iter()
                    .find(|item| same_profile_content(item, &probe))
                {
                    preset.name.clone()
                } else if raw.rules_enabled.is_none()
                    && raw.breaks_enabled.is_none()
                    && let Some(preset) = saved_profiles.iter().find(|item| {
                        item.filter.trim() == filter.trim()
                            && item.bypass_hosts.trim() == bypass_hosts.trim()
                            && item.rules.trim() == rules.trim()
                            && item.upstream_proxy.trim() == upstream_proxy.trim()
                            && item.show_tunnel_failures == show_tunnel_failures
                    })
                {
                    rules_enabled = preset.rules_enabled;
                    breaks_enabled = preset.breaks_enabled;
                    preset.name.clone()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            (
                inferred_active,
                filter,
                bypass_hosts,
                rules,
                upstream_proxy,
                rules_enabled,
                breaks_enabled,
                show_tunnel_failures,
            )
        };

        let ui_font = sanitize_font_family(&raw.ui_font);
        let mono_font = sanitize_font_family(&raw.mono_font);
        let font_preset = if raw.font_preset == FontPreset::Default
            && ui_font.is_empty()
            && mono_font.is_empty()
            && raw.system_mono_font
        {
            FontPreset::System
        } else {
            raw.font_preset
        };

        Self {
            listen_port: raw.listen_port,
            listen_all: raw.listen_all,
            use_system_proxy: raw.use_system_proxy,
            language: raw.language,
            active_profile,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled,
            breaks_enabled,
            show_id: raw.show_id,
            show_method: raw.show_method,
            show_status: raw.show_status,
            show_protocol: raw.show_protocol,
            show_path: raw.show_path,
            show_gap: raw.show_gap,
            show_elapsed: raw.show_elapsed,
            show_host: raw.show_host,
            show_client_ip: raw.show_client_ip,
            show_size: raw.show_size,
            show_full_url: raw.show_full_url,
            path_display: raw.path_display.unwrap_or(if raw.show_full_url {
                PathDisplay::FullUrl
            } else {
                PathDisplay::Auto
            }),
            ellipsize: raw.ellipsize,
            system_mono_font: raw.system_mono_font,
            font_preset,
            ui_font,
            mono_font,
            theme_mode: raw.theme_mode,
            ui_zoom: clamp_ui_zoom(raw.ui_zoom),
            reduce_transparency: raw.reduce_transparency,
            layout_mode: raw.layout_mode,
            active_layout: sanitize_layout_id_pref(&raw.active_layout),
            layout_pane_sizes: sanitize_layout_pane_sizes(raw.layout_pane_sizes),
            sidebar_collapsed: raw.sidebar_collapsed,
            sidebar_width: raw.sidebar_width,
            list_width: raw.list_width,
            list_height: raw.list_height,
            window_width: raw.window_width,
            window_height: raw.window_height,
            window_x: raw.window_x,
            window_y: raw.window_y,
            window_display_id: raw.window_display_id,
            window_mode: raw.window_mode,
            show_tray: raw.show_tray,
            minimize_to_tray: raw.show_tray && raw.minimize_to_tray,
            onboarding_strip_dismissed: raw.onboarding_strip_dismissed,
            default_pretty: raw.default_pretty,
            default_json_tree: raw.default_json_tree,
            folded_cards: normalize_folded_cards(&raw.folded_cards),
            show_tunnel_failures,
            show_non_http: raw.show_non_http,
            filter,
            capturing: raw.capturing,
            saved_filters,
            saved_rules,
            saved_profiles,
            profile_history,
            rule_groups,
            scripts,
            watch_rules,
            compose_history,
            column_widths: raw.column_widths,
            column_widths_top_bottom: raw.column_widths_top_bottom,
            column_order: raw.column_order,
            redact_export: raw.redact_export,
            redact_strict: raw.redact_strict,
            redact_fields: raw.redact_fields,
            relay_url: raw.relay_url,
            relay_token: raw.relay_token,
            relay_accept: raw.relay_accept,
            relay_view_auth: raw.relay_view_auth,
            web_auth: raw.web_auth,
            proxy_auth: raw.proxy_auth,
            allow_hosts: raw.allow_hosts,
            external_ca: normalize_external_ca(raw.external_ca.as_deref().unwrap_or("")),
            tp_capture_all: raw.tp_capture_all,
            tp_targets: raw.tp_targets,
            tp_block_quic: raw.tp_block_quic,
            reverse_proxy: raw.reverse_proxy.sanitized(),
            timeouts: raw.timeouts.sanitized(),
        }
    }
}

impl From<Config> for RawConfig {
    fn from(config: Config) -> Self {
        let active_name = config.active_profile.trim();
        let matched = (!active_name.is_empty())
            .then(|| {
                config
                    .saved_profiles
                    .iter()
                    .find(|item| item.name.eq_ignore_ascii_case(active_name))
            })
            .flatten();

        let (
            active_profile,
            filter,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled,
            breaks_enabled,
            show_tunnel_failures,
        ) = if let Some(preset) = matched {
            (
                Some(preset.name.clone()),
                (config.filter.trim() != preset.filter.trim()).then(|| config.filter.clone()),
                (config.bypass_hosts.trim() != preset.bypass_hosts.trim())
                    .then(|| config.bypass_hosts.clone()),
                (config.rules.trim() != preset.rules.trim()).then(|| config.rules.clone()),
                (config.upstream_proxy.trim() != preset.upstream_proxy.trim())
                    .then(|| config.upstream_proxy.clone()),
                (config.rules_enabled != preset.rules_enabled).then_some(config.rules_enabled),
                (config.breaks_enabled != preset.breaks_enabled).then_some(config.breaks_enabled),
                (config.show_tunnel_failures != preset.show_tunnel_failures)
                    .then_some(config.show_tunnel_failures),
            )
        } else {
            (
                None,
                (!config.filter.is_empty()).then_some(config.filter),
                (!config.bypass_hosts.is_empty()).then_some(config.bypass_hosts),
                (!config.rules.is_empty()).then_some(config.rules),
                (!config.upstream_proxy.is_empty()).then_some(config.upstream_proxy),
                (!config.rules_enabled).then_some(false),
                (!config.breaks_enabled).then_some(false),
                config.show_tunnel_failures.then_some(true),
            )
        };

        Self {
            listen_port: config.listen_port,
            listen_all: config.listen_all,
            use_system_proxy: config.use_system_proxy,
            language: config.language,
            active_profile,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled,
            breaks_enabled,
            show_id: config.show_id,
            show_method: config.show_method,
            show_status: config.show_status,
            show_protocol: config.show_protocol,
            show_path: config.show_path,
            show_gap: config.show_gap,
            show_elapsed: config.show_elapsed,
            show_host: config.show_host,
            show_client_ip: config.show_client_ip,
            show_size: config.show_size,
            show_full_url: (config.show_full_url && config.path_display == PathDisplay::Auto)
                || config.path_display == PathDisplay::FullUrl,
            path_display: (!config.path_display.is_default()).then_some(config.path_display),
            ellipsize: config.ellipsize,
            system_mono_font: config.system_mono_font,
            font_preset: config.font_preset,
            ui_font: sanitize_font_family(&config.ui_font),
            mono_font: sanitize_font_family(&config.mono_font),
            theme_mode: config.theme_mode,
            ui_zoom: clamp_ui_zoom(config.ui_zoom),
            reduce_transparency: config.reduce_transparency,
            layout_mode: config.layout_mode,
            active_layout: sanitize_layout_id_pref(&config.active_layout),
            layout_pane_sizes: sanitize_layout_pane_sizes(config.layout_pane_sizes),
            sidebar_collapsed: config.sidebar_collapsed,
            sidebar_width: clamp_sidebar_width(config.sidebar_width),
            list_width: config.list_width,
            list_height: config.list_height,
            window_width: config.window_width,
            window_height: config.window_height,
            window_x: config.window_x,
            window_y: config.window_y,
            window_display_id: config.window_display_id,
            window_mode: config.window_mode,
            show_tray: config.show_tray,
            minimize_to_tray: config.show_tray && config.minimize_to_tray,
            onboarding_strip_dismissed: config.onboarding_strip_dismissed,
            default_pretty: config.default_pretty,
            default_json_tree: config.default_json_tree,
            folded_cards: normalize_folded_cards(&config.folded_cards),
            show_tunnel_failures,
            show_non_http: config.show_non_http,
            filter,
            capturing: config.capturing,
            column_order: config.column_order,
            redact_export: config.redact_export,
            redact_strict: config.redact_strict,
            redact_fields: config.redact_fields,
            relay_url: config.relay_url,
            relay_token: config.relay_token,
            relay_accept: config.relay_accept,
            relay_view_auth: config.relay_view_auth,
            web_auth: config.web_auth,
            proxy_auth: config.proxy_auth,
            allow_hosts: config.allow_hosts,
            external_ca: {
                let norm = normalize_external_ca(&config.external_ca);
                (!norm.is_empty()).then_some(norm)
            },
            tp_capture_all: config.tp_capture_all,
            tp_targets: config.tp_targets,
            tp_block_quic: config.tp_block_quic,
            reverse_proxy: config.reverse_proxy.sanitized(),
            timeouts: config.timeouts.sanitized(),
            saved_filters: config.saved_filters,
            saved_rules: config.saved_rules,
            saved_profiles: config.saved_profiles,
            profile_history: config.profile_history,
            rule_groups: sanitize_rule_groups(config.rule_groups),
            scripts: crate::script_spec::sanitize_scripts(config.scripts),
            watch_rules: sanitize_watch_rules(config.watch_rules),
            compose_history: sanitize_compose_history(config.compose_history),
            column_widths: config.column_widths,
            column_widths_top_bottom: config.column_widths_top_bottom,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen_port: default_port(),
            listen_all: false,
            use_system_proxy: false,
            language: None,
            active_profile: String::new(),
            bypass_hosts: String::new(),
            rules: String::new(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_id: true,
            show_method: true,
            show_status: true,
            show_protocol: false,
            show_path: true,
            show_gap: true,
            show_elapsed: true,
            show_host: false,
            show_client_ip: false,
            show_size: true,
            show_full_url: false,
            path_display: PathDisplay::Auto,
            ellipsize: ListEllipsize::Middle,
            system_mono_font: false,
            font_preset: FontPreset::Default,
            ui_font: String::new(),
            mono_font: String::new(),
            theme_mode: ThemeMode::System,
            ui_zoom: UI_ZOOM_DEFAULT,
            reduce_transparency: false,
            layout_mode: LayoutMode::Split,
            active_layout: String::new(),
            layout_pane_sizes: BTreeMap::new(),
            sidebar_collapsed: false,
            sidebar_width: default_sidebar_width(),
            list_width: default_list_width(),
            list_height: default_list_height(),
            window_width: default_window_width(),
            window_height: default_window_height(),
            window_x: None,
            window_y: None,
            window_display_id: None,
            window_mode: String::new(),
            show_tray: true,
            minimize_to_tray: false,
            onboarding_strip_dismissed: false,
            default_pretty: true,
            default_json_tree: false,
            folded_cards: Vec::new(),
            show_tunnel_failures: false,
            show_non_http: false,
            filter: String::new(),
            capturing: false,
            saved_filters: Vec::new(),
            saved_rules: Vec::new(),
            saved_profiles: Vec::new(),
            profile_history: Vec::new(),
            rule_groups: Vec::new(),
            scripts: Vec::new(),
            watch_rules: Vec::new(),
            compose_history: Vec::new(),
            column_widths: HashMap::new(),
            column_widths_top_bottom: HashMap::new(),
            column_order: Vec::new(),
            redact_export: false,
            redact_strict: false,
            redact_fields: String::new(),
            relay_url: String::new(),
            relay_token: String::new(),
            relay_accept: false,
            relay_view_auth: String::new(),
            web_auth: String::new(),
            proxy_auth: String::new(),
            allow_hosts: String::new(),
            external_ca: String::new(),
            tp_capture_all: false,
            tp_targets: String::new(),
            tp_block_quic: true,
            reverse_proxy: crate::reverse_proxy::ReverseProxyConfig::default(),
            timeouts: ProxyTimeouts::default(),
        }
    }
}

impl Config {
    pub fn default_for(dev: bool) -> Self {
        Self {
            listen_port: default_listen_port(dev),
            ..Self::default()
        }
    }
}

/// Default, narrowest, and widest width of one list column, in points.
pub struct ColumnWidth {
    pub default: u32,
    pub min: u32,
    pub max: u32,
}

/// `None` when `key` is not a list column.
pub fn column_width_limit(key: &str) -> Option<ColumnWidth> {
    Some(match key {
        "method" => ColumnWidth {
            default: 76,
            min: 56,
            max: 220,
        },
        "id" => ColumnWidth {
            default: 46,
            min: 42,
            max: 120,
        },
        "path" => ColumnWidth {
            default: 300,
            min: 80,
            max: 800,
        },
        "status" => ColumnWidth {
            default: 52,
            min: 44,
            max: 160,
        },
        "protocol" => ColumnWidth {
            default: 78,
            min: 48,
            max: 200,
        },
        "gap" => ColumnWidth {
            default: 60,
            min: 48,
            max: 200,
        },
        "elapsed" => ColumnWidth {
            default: 54,
            min: 48,
            max: 200,
        },
        "host" => ColumnWidth {
            default: 88,
            min: 64,
            max: 480,
        },
        "client_ip" => ColumnWidth {
            default: 100,
            min: 64,
            max: 260,
        },
        "size" => ColumnWidth {
            default: 74,
            min: 48,
            max: 180,
        },
        _ => return None,
    })
}

/// Default order of all list columns.
pub const DEFAULT_COLUMN_ORDER: [&str; 10] = [
    "id",
    "method",
    "path",
    "status",
    "gap",
    "elapsed",
    "size",
    "protocol",
    "host",
    "client_ip",
];

pub fn is_fixed_column_key(key: &str) -> bool {
    matches!(key, "id" | "method" | "path")
}

/// Resolves `order` into all 10 column keys while keeping fixed columns
/// (`id`, `method`, `path`) in the leading fixed zone and scrolling columns
/// in the trailing scrolling zone.
pub fn resolve_column_order(order: &[String]) -> Vec<String> {
    let mut fixed: Vec<String> = Vec::with_capacity(3);
    let mut scroll: Vec<String> = Vec::with_capacity(7);
    for raw in order {
        let key = raw.trim();
        let Some(&canonical) = DEFAULT_COLUMN_ORDER.iter().find(|&&k| k == key) else {
            continue;
        };
        let target = if is_fixed_column_key(canonical) {
            &mut fixed
        } else {
            &mut scroll
        };
        if !target.iter().any(|seen| seen == canonical) {
            target.push(canonical.to_string());
        }
    }
    for canonical in DEFAULT_COLUMN_ORDER {
        let target = if is_fixed_column_key(canonical) {
            &mut fixed
        } else {
            &mut scroll
        };
        if !target.iter().any(|seen| seen == canonical) {
            target.push(canonical.to_string());
        }
    }
    fixed.extend(scroll);
    fixed
}

/// Returns an empty `Vec` when `order` resolves to [`DEFAULT_COLUMN_ORDER`]
/// so default `config.toml` stays compact.
pub fn normalize_column_order(order: &[String]) -> Vec<String> {
    let resolved = resolve_column_order(order);
    if resolved.iter().map(String::as_str).eq(DEFAULT_COLUMN_ORDER) {
        Vec::new()
    } else {
        resolved
    }
}

/// Detail cards whose collapsed state persists across launches (canonical order).
pub const PERSISTED_FOLDED_CARDS: [&str; 6] = [
    "req_headers",
    "res_headers",
    "query",
    "req_body",
    "res_body",
    "messages",
];

/// Keeps only recognized persisted card keys in canonical order without duplicates.
pub fn normalize_folded_cards(cards: &[String]) -> Vec<String> {
    PERSISTED_FOLDED_CARDS
        .iter()
        .filter(|&&key| {
            cards
                .iter()
                .any(|item| item.trim().eq_ignore_ascii_case(key))
        })
        .map(|&key| key.to_string())
        .collect()
}

/// Drops unknown keys and clamps the rest to [`column_width_limit`].
pub fn clamp_column_widths(widths: &mut HashMap<String, u32>) {
    widths.retain(|key, width| match column_width_limit(key) {
        Some(limit) => {
            *width = (*width).clamp(limit.min, limit.max);
            true
        }
        None => false,
    });
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_true() -> bool {
    true
}

fn default_list_width() -> u32 {
    LIST_WIDTH_DEFAULT
}

fn default_sidebar_width() -> u32 {
    SIDEBAR_WIDTH_DEFAULT
}

fn default_list_height() -> u32 {
    320
}

fn default_window_width() -> u32 {
    WINDOW_WIDTH_DEFAULT
}

fn default_window_height() -> u32 {
    WINDOW_HEIGHT_DEFAULT
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_default_list_width(value: &u32) -> bool {
    *value == LIST_WIDTH_DEFAULT
}

fn is_default_sidebar_width(value: &u32) -> bool {
    *value == SIDEBAR_WIDTH_DEFAULT
}

fn is_default_list_height(value: &u32) -> bool {
    *value == 320
}

fn is_default_window_width(value: &u32) -> bool {
    *value == WINDOW_WIDTH_DEFAULT
}

fn is_default_window_height(value: &u32) -> bool {
    *value == WINDOW_HEIGHT_DEFAULT
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

enum Read {
    Ready {
        config: Box<Config>,
        migrated_active: bool,
    },
    Missing,
    Broken(std::io::Error),
}

/// Reads `config.toml`, or the old one-file-per-setting layout the first time.
/// A broken file stays on disk and this returns the defaults.
///
/// Keyed by full config file path (`config_path_for(dir, dev)`) so concurrent
/// loads against distinct data directories (e.g. parallel tests or prod/dev)
/// never clobber one another's error state.
static LAST_LOAD_ERRORS: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();

fn load_error_map() -> &'static Mutex<HashMap<PathBuf, String>> {
    LAST_LOAD_ERRORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_load_error(dir: &Path, dev: bool, err: Option<String>) {
    let key = config_path_for(dir, dev);
    let mut map = load_error_map().lock().unwrap_or_else(|e| e.into_inner());
    match err {
        Some(msg) => {
            map.insert(key, msg);
        }
        None => {
            map.remove(&key);
        }
    }
}

#[allow(dead_code)]
pub fn last_load_error_for(dir: &Path, dev: bool) -> Option<String> {
    let key = config_path_for(dir, dev);
    load_error_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn take_last_load_error_for(dir: &Path, dev: bool) -> Option<String> {
    let key = config_path_for(dir, dev);
    load_error_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn load(dir: &Path) -> Config {
    load_mode(dir, false)
}

pub fn load_mode_ext(dir: &Path, dev: bool) -> (Config, Option<String>) {
    let _guard = lock();
    match read_config(dir, dev) {
        Read::Ready {
            config,
            migrated_active,
        } => {
            if migrated_active {
                let _ = store_unlocked(dir, dev, &config);
            }
            set_load_error(dir, dev, None);
            (*config, None)
        }
        Read::Broken(err) => {
            let msg = err.to_string();
            set_load_error(dir, dev, Some(msg.clone()));
            (Config::default_for(dev), Some(msg))
        }
        Read::Missing if dev => {
            let config = Config::default_for(true);
            let _ = store_unlocked(dir, true, &config);
            set_load_error(dir, dev, None);
            (config, None)
        }
        Read::Missing => {
            let config = migrate_legacy(dir);
            if store_unlocked(dir, false, &config).is_ok() {
                remove_legacy(dir);
            }
            set_load_error(dir, dev, None);
            (config, None)
        }
    }
}

/// Reads `config.toml` (`dev == false`) or `config.dev.toml` (`dev == true`).
/// Dev mode never touches `config.toml` or legacy single-setting files.
pub fn load_mode(dir: &Path, dev: bool) -> Config {
    load_mode_ext(dir, dev).0
}

/// Changes one or more fields and writes the whole file back.
/// A broken `config.toml` is left untouched.
#[cfg_attr(not(test), allow(dead_code))]
pub fn update(dir: &Path, change: impl FnOnce(&mut Config)) -> Result<()> {
    update_mode(dir, false, change)
}

pub fn config_path_for(dir: &Path, dev: bool) -> std::path::PathBuf {
    dir.join(config_file_name(dev))
}

pub fn backup_and_reset_mode(
    dir: &Path,
    dev: bool,
    current: &Config,
) -> Result<std::path::PathBuf> {
    let _guard = lock();
    let path = dir.join(config_file_name(dev));
    let base_name = config_file_name(dev);
    let mut backup = dir.join(format!("{base_name}.broken"));
    if backup.exists() {
        let secs = crate::clock::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        backup = dir.join(format!("{base_name}.broken.{secs}"));
    }
    if path.exists() {
        fs::copy(&path, &backup)?;
    }
    let normalized = normalize_for(current.clone(), dev);
    store_unlocked(dir, dev, &normalized)?;
    set_load_error(dir, dev, None);
    Ok(backup)
}

pub fn update_mode(dir: &Path, dev: bool, change: impl FnOnce(&mut Config)) -> Result<()> {
    let _guard = lock();
    let mut config = match read_config(dir, dev) {
        Read::Ready { config, .. } => *config,
        Read::Missing if dev => Config::default_for(true),
        Read::Missing => migrate_legacy(dir),
        Read::Broken(err) => {
            set_load_error(dir, dev, Some(err.to_string()));
            return Err(err);
        }
    };
    change(&mut config);
    config = normalize_for(config, dev);
    store_unlocked(dir, dev, &config)?;
    if !dev {
        remove_legacy(dir);
    }
    set_load_error(dir, dev, None);
    Ok(())
}

fn read_config(dir: &Path, dev: bool) -> Read {
    let path = dir.join(config_file_name(dev));
    match fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<RawConfig>(&text) {
            Ok(raw) => {
                let had_active = raw.active_profile.is_some();
                let config = normalize_for(Config::from(raw), dev);
                let migrated_active = !had_active && !config.active_profile.is_empty();
                Read::Ready {
                    config: Box::new(config),
                    migrated_active,
                }
            }
            Err(err) => Read::Broken(std::io::Error::new(ErrorKind::InvalidData, err)),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => Read::Missing,
        Err(err) => Read::Broken(err),
    }
}

fn migrate_legacy(dir: &Path) -> Config {
    let mut config = Config::default();
    if let Some(text) = read_legacy(dir, "listen-port")
        && let Some(port) = crate::present::parse_port(&text)
    {
        config.listen_port = port;
    }
    if let Some(text) = read_legacy(dir, "listen-all") {
        config.listen_all = text.trim() == "1";
    }
    if let Some(text) = read_legacy(dir, "use-system-proxy") {
        config.use_system_proxy = text.trim() == "1";
    }
    if let Some(text) = read_legacy(dir, "language") {
        config.language = language_name(parse_pref(&text));
    }
    if let Some(text) = read_legacy(dir, "bypass-hosts") {
        config.bypass_hosts = text;
    }
    if let Some(text) = read_legacy(dir, "rules") {
        config.rules = text;
    }
    if let Some(text) = read_legacy(dir, "upstream-proxy") {
        config.upstream_proxy = text;
    }
    config
}

pub fn language_name(lang: Option<Lang>) -> Option<String> {
    lang.map(|lang| {
        match lang {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
        .to_string()
    })
}

fn normalize_for(mut config: Config, dev: bool) -> Config {
    if config.listen_port == 0 {
        config.listen_port = default_listen_port(dev);
    }
    config.language = language_name(config.language.as_deref().and_then(parse_pref));
    config.ui_font = sanitize_font_family(&config.ui_font);
    config.mono_font = sanitize_font_family(&config.mono_font);
    config.ui_zoom = clamp_ui_zoom(config.ui_zoom);
    config.active_layout = sanitize_layout_id_pref(&config.active_layout);
    let clean_panes = sanitize_layout_pane_sizes(std::mem::take(&mut config.layout_pane_sizes));
    config.layout_pane_sizes = clean_panes;
    config.sidebar_width = clamp_sidebar_width(config.sidebar_width);
    config.list_width = clamp_list_width(config.list_width);
    config.window_width = clamp_window_width(config.window_width);
    config.window_height = clamp_window_height(config.window_height);
    config.window_display_id = config
        .window_display_id
        .as_deref()
        .and_then(parse_window_display_id)
        .map(format_window_display_id);
    config.window_mode = normalize_window_mode(&config.window_mode);
    if config.window_x.is_none() || config.window_y.is_none() {
        config.window_x = None;
        config.window_y = None;
    }
    clamp_column_widths(&mut config.column_widths);
    clamp_column_widths(&mut config.column_widths_top_bottom);
    config.column_order = normalize_column_order(&config.column_order);
    config.folded_cards = normalize_folded_cards(&config.folded_cards);
    config.relay_url = config.relay_url.trim().to_string();
    config.relay_token = config.relay_token.trim().to_string();
    config.relay_view_auth = config.relay_view_auth.trim().to_string();
    config.web_auth = config.web_auth.trim().to_string();
    config.proxy_auth = config.proxy_auth.trim().to_string();
    config.allow_hosts = config.allow_hosts.trim().to_string();
    config.external_ca = normalize_external_ca(&config.external_ca);
    clamp_saved_filters(&mut config.saved_filters);
    clamp_saved_rules(&mut config.saved_rules);
    migrate_saved_profiles(&mut config);
    clamp_profile_history(&mut config.profile_history);
    let active = config.active_profile.trim();
    config.active_profile = if active.is_empty() {
        String::new()
    } else {
        config
            .saved_profiles
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(active))
            .map(|preset| preset.name.clone())
            .unwrap_or_default()
    };
    config
}

fn migrate_saved_profiles(config: &mut Config) {
    migrate_saved_profiles_from(
        &config.saved_filters,
        &config.saved_rules,
        &mut config.saved_profiles,
    );
}

fn migrate_saved_profiles_from(
    saved_filters: &[String],
    saved_rules: &[SavedRuleSet],
    saved_profiles: &mut Vec<SavedProfile>,
) {
    if !saved_profiles.is_empty() {
        clamp_saved_profiles(saved_profiles);
        return;
    }
    for entry in saved_filters {
        let (name, expr) = entry.split_once('\t').unwrap_or(("", entry));
        let expr = expr.trim();
        if expr.is_empty() {
            continue;
        }
        let name = name.trim();
        saved_profiles.push(SavedProfile {
            name: if name.is_empty() {
                expr.chars().take(28).collect()
            } else {
                name.to_string()
            },
            filter: expr.to_string(),
            bypass_hosts: String::new(),
            rules: String::new(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        });
    }
    for rule in saved_rules {
        let rules = rule.rules.trim();
        if rules.is_empty() {
            continue;
        }
        let name = rule.name.trim();
        saved_profiles.push(SavedProfile {
            name: if name.is_empty() {
                rules.lines().next().unwrap_or("规则").trim().to_string()
            } else {
                name.to_string()
            },
            filter: String::new(),
            bypass_hosts: String::new(),
            rules: rules.to_string(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        });
    }
    clamp_saved_profiles(saved_profiles);
}

const SAVED_PROFILE_CAP: usize = 16;
pub const PROFILE_HISTORY_CAP: usize = 10;

pub fn same_profile_content(a: &SavedProfile, b: &SavedProfile) -> bool {
    a.filter.trim() == b.filter.trim()
        && a.bypass_hosts.trim() == b.bypass_hosts.trim()
        && a.rules.trim() == b.rules.trim()
        && a.upstream_proxy.trim() == b.upstream_proxy.trim()
        && a.rules_enabled == b.rules_enabled
        && a.breaks_enabled == b.breaks_enabled
        && a.show_tunnel_failures == b.show_tunnel_failures
}

fn clamp_profile_history(items: &mut Vec<SavedProfile>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        if item.filter.trim().is_empty()
            && item.bypass_hosts.trim().is_empty()
            && item.rules.trim().is_empty()
            && item.upstream_proxy.trim().is_empty()
        {
            continue;
        }
        let name = if name.is_empty() {
            "配置".to_string()
        } else {
            name
        };
        let normalized = SavedProfile {
            name,
            filter: item.filter.trim().to_string(),
            bypass_hosts: item.bypass_hosts.trim().to_string(),
            rules: item.rules.trim().to_string(),
            upstream_proxy: item.upstream_proxy.trim().to_string(),
            rules_enabled: item.rules_enabled,
            breaks_enabled: item.breaks_enabled,
            show_tunnel_failures: item.show_tunnel_failures,
        };
        if kept
            .iter()
            .any(|existing: &SavedProfile| same_profile_content(existing, &normalized))
        {
            continue;
        }
        kept.push(normalized);
        if kept.len() == PROFILE_HISTORY_CAP {
            break;
        }
    }
    *items = kept;
}

fn clamp_saved_profiles(items: &mut Vec<SavedProfile>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        let filter = item.filter.trim().to_string();
        let bypass_hosts = item.bypass_hosts.trim().to_string();
        let rules = item.rules.trim().to_string();
        let upstream_proxy = item.upstream_proxy.trim().to_string();
        if filter.is_empty()
            && bypass_hosts.is_empty()
            && rules.is_empty()
            && upstream_proxy.is_empty()
        {
            continue;
        }
        let name = if name.is_empty() {
            "配置".to_string()
        } else {
            name
        };
        if kept
            .iter()
            .any(|existing: &SavedProfile| existing.name.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        kept.push(SavedProfile {
            name,
            filter,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled: item.rules_enabled,
            breaks_enabled: item.breaks_enabled,
            show_tunnel_failures: item.show_tunnel_failures,
        });
        if kept.len() == SAVED_PROFILE_CAP {
            break;
        }
    }
    *items = kept;
}

const SAVED_FILTER_CAP: usize = 16;
const SAVED_RULE_CAP: usize = 16;

fn clamp_saved_filters(items: &mut Vec<String>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let item = item.trim().to_string();
        if item.is_empty() || kept.iter().any(|existing: &String| existing == &item) {
            continue;
        }
        kept.push(item);
        if kept.len() == SAVED_FILTER_CAP {
            break;
        }
    }
    *items = kept;
}

fn clamp_saved_rules(items: &mut Vec<SavedRuleSet>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        let rules = item.rules.trim().to_string();
        if rules.is_empty()
            || kept
                .iter()
                .any(|existing: &SavedRuleSet| existing.name == name && existing.rules == rules)
        {
            continue;
        }
        let name = if name.is_empty() {
            rules.lines().next().unwrap_or("规则").trim().to_string()
        } else {
            name
        };
        kept.push(SavedRuleSet { name, rules });
        if kept.len() == SAVED_RULE_CAP {
            break;
        }
    }
    *items = kept;
}

fn read_legacy(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

fn remove_legacy(dir: &Path) {
    for name in LEGACY {
        let _ = fs::remove_file(dir.join(name));
    }
}

fn store_unlocked(dir: &Path, dev: bool, config: &Config) -> Result<()> {
    let text = toml::to_string_pretty(config)
        .map_err(|err| std::io::Error::new(ErrorKind::InvalidData, err))?;
    write_atomic(&dir.join(config_file_name(dev)), &text)
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_path(path);
    fs::write(&tmp, text)?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "zniff-config-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos()
            ));
            fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn system_proxy_is_on_only_for_the_old_one_file() {
        for (text, on) in [
            ("", false),
            ("0\n", false),
            ("true", false),
            ("1", true),
            ("1\n", true),
        ] {
            let dir = Scratch::new();
            fs::write(dir.path().join("use-system-proxy"), text).unwrap();
            assert_eq!(load(dir.path()).use_system_proxy, on, "{text:?}");
        }
        let empty = Scratch::new();
        assert!(!load(empty.path()).use_system_proxy);
    }

    #[test]
    fn legacy_files_become_one_toml() {
        let dir = Scratch::new();
        fs::write(dir.path().join("listen-port"), "8877\n").unwrap();
        fs::write(dir.path().join("listen-all"), "1\n").unwrap();
        fs::write(dir.path().join("language"), "zh\n").unwrap();
        fs::write(dir.path().join("rules"), "break example.com /api\n").unwrap();
        fs::write(dir.path().join("upstream-proxy"), "127.0.0.1:9").unwrap();

        let config = load(dir.path());
        assert_eq!(config.listen_port, 8877);
        assert!(config.listen_all);
        assert!(!config.use_system_proxy);
        assert_eq!(config.language.as_deref(), Some("zh"));
        assert_eq!(config.rules, "break example.com /api\n");
        assert_eq!(config.upstream_proxy, "127.0.0.1:9");
        assert!(dir.path().join("config.toml").is_file());
        assert!(!dir.path().join("listen-port").exists());
        assert!(!dir.path().join("language").exists());
        assert!(!dir.path().join("rules").exists());

        let again = load(dir.path());
        assert_eq!(again, config);
    }

    #[test]
    fn update_keeps_the_other_fields() {
        let dir = Scratch::new();
        fs::write(dir.path().join("bypass-hosts"), "*.pin.dev\n").unwrap();
        load(dir.path());
        update(dir.path(), |config| {
            config.listen_port = 8080;
            config.rules = "map-local / \"quoted\"\n# keep\n".to_string();
        })
        .unwrap();
        update(dir.path(), |config| {
            config.language = Some("en".to_string())
        })
        .unwrap();
        update(dir.path(), |config| config.language = None).unwrap();

        let config = load(dir.path());
        assert_eq!(config.listen_port, 8080);
        assert_eq!(config.bypass_hosts, "*.pin.dev\n");
        assert_eq!(config.rules, "map-local / \"quoted\"\n# keep\n");
        assert_eq!(config.language, None);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("language"));
        assert!(text.contains("quoted"));
    }

    #[test]
    fn zero_port_and_a_broken_file_do_not_wipe_settings() {
        let dir = Scratch::new();
        fs::write(
            dir.path().join("config.toml"),
            "listen_port = 0\nlisten_all = true\n",
        )
        .unwrap();
        assert_eq!(load(dir.path()).listen_port, DEFAULT_PORT);
        assert!(load(dir.path()).listen_all);

        fs::write(dir.path().join("config.toml"), "listen_port = \"").unwrap();
        let broken = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert_eq!(load(dir.path()).listen_port, DEFAULT_PORT);
        let err = update(dir.path(), |config| config.listen_port = 9).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            broken
        );
    }

    #[test]
    fn list_layout_keeps_today_columns_and_clamps_width() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        let config = load(dir.path());
        assert!(
            config.show_id
                && config.show_method
                && config.show_status
                && config.show_path
                && config.show_gap
                && config.show_elapsed
                && config.show_size
        );
        assert!(!config.show_protocol && !config.show_host && !config.show_client_ip);
        assert_eq!(config.list_width, LIST_WIDTH_DEFAULT);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("show_status"), "{text}");
        assert!(!text.contains("show_method"), "{text}");
        assert!(!text.contains("show_client_ip"), "{text}");
        assert!(!text.contains("list_width"), "{text}");

        update(dir.path(), |config| {
            config.show_protocol = true;
            config.show_client_ip = true;
            config.show_size = false;
            config.list_width = 9_999;
        })
        .unwrap();
        let config = load(dir.path());
        assert!(config.show_protocol);
        assert!(config.show_client_ip);
        assert!(!config.show_size);
        assert!(config.show_status);
        assert_eq!(config.list_width, LIST_WIDTH_MAX);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("show_protocol = true"), "{text}");
        assert!(text.contains("show_client_ip = true"), "{text}");
        assert!(text.contains("show_size = false"), "{text}");
        assert!(!text.contains("show_status"), "{text}");
        assert!(!text.contains("show_host"), "{text}");
        assert!(
            text.contains(&format!("list_width = {LIST_WIDTH_MAX}")),
            "{text}"
        );

        fs::write(
            dir.path().join("config.toml"),
            "list_width = 10\nshow_path = false\n",
        )
        .unwrap();
        let config = load(dir.path());
        assert_eq!(config.list_width, LIST_WIDTH_MIN);
        assert!(!config.show_path);
        assert!(config.show_gap);
        assert!(!config.show_protocol);
        assert!(config.default_pretty);
    }

    #[test]
    fn column_widths_clamp_and_drop_unknown_keys() {
        let dir = Scratch::new();
        update(dir.path(), |config| {
            config.column_widths.insert("path".into(), 9_999);
            config.column_widths.insert("method".into(), 1);
            config.column_widths.insert("nope".into(), 80);
        })
        .unwrap();
        let config = load(dir.path());
        assert_eq!(config.column_widths.get("path").copied(), Some(800));
        assert_eq!(config.column_widths.get("method").copied(), Some(56));
        assert!(!config.column_widths.contains_key("nope"));
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("path = 800"), "{text}");
        assert!(!text.contains("nope"), "{text}");
    }

    #[test]
    fn size_column_width_default_is_74() {
        let limit = column_width_limit("size").unwrap();
        assert_eq!(limit.default, 74);
        assert_eq!(limit.min, 48);
    }

    #[test]
    fn id_column_width_accounts_for_left_list_inset() {
        let limit = column_width_limit("id").unwrap();
        assert_eq!(limit.default, 46);
        assert_eq!(limit.min, 42);
    }

    #[test]
    fn default_pretty_stays_on_unless_the_file_turns_it_off() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        assert!(load(dir.path()).default_pretty);
        update(dir.path(), |config| config.default_pretty = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("default_pretty = false"), "{text}");
        assert!(!load(dir.path()).default_pretty);
        update(dir.path(), |config| config.default_pretty = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("default_pretty"), "{text}");
    }

    #[test]
    fn default_json_tree_defaults_off_and_persists() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        assert!(!load(dir.path()).default_json_tree);
        update(dir.path(), |config| config.default_json_tree = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("default_json_tree = true"), "{text}");
        assert!(load(dir.path()).default_json_tree);
        update(dir.path(), |config| config.default_json_tree = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("default_json_tree"), "{text}");
    }

    #[test]
    fn show_non_http_defaults_off_and_persists() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        assert!(!load(dir.path()).show_non_http);
        update(dir.path(), |config| config.show_non_http = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("show_non_http = true"), "{text}");
        assert!(load(dir.path()).show_non_http);
        update(dir.path(), |config| config.show_non_http = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("show_non_http"), "{text}");
    }

    #[test]
    fn tunnel_failures_stay_hidden_unless_the_file_shows_them() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        assert!(!load(dir.path()).show_tunnel_failures);
        update(dir.path(), |config| config.show_tunnel_failures = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("show_tunnel_failures = true"), "{text}");
        assert!(load(dir.path()).show_tunnel_failures);
        update(dir.path(), |config| config.show_tunnel_failures = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("show_tunnel_failures"), "{text}");
    }

    #[test]
    fn filter_text_is_kept_and_absent_until_set() {
        let dir = Scratch::new();
        fs::write(
            dir.path().join("config.toml"),
            "listen_port = 8877\nrecent_filters = [\"api.test\"]\n",
        )
        .unwrap();
        let config = load(dir.path());
        assert!(config.filter.is_empty());
        update(dir.path(), |config| {
            config.filter = "api.test".into();
        })
        .unwrap();
        let loaded = load(dir.path());
        assert_eq!(loaded.filter, "api.test");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("recent_filters"), "{text}");
        update(dir.path(), |config| {
            config.filter.clear();
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("filter"), "{text}");
    }

    #[test]
    fn capturing_stays_off_unless_the_file_says_so() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
        assert!(!load(dir.path()).capturing);
        update(dir.path(), |config| config.capturing = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("capturing = true"), "{text}");
        assert!(load(dir.path()).capturing);
        update(dir.path(), |config| config.capturing = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("capturing"), "{text}");
    }

    #[test]
    fn dev_mode_isolates_config_file_and_default_port() {
        let dir = Scratch::new();
        fs::write(
            dir.path().join("config.toml"),
            "listen_port = 8877\ncapturing = true\nrules = \"break prod.test /\"\n",
        )
        .unwrap();
        fs::write(dir.path().join("listen-port"), "9000\n").unwrap();

        let dev = load_mode(dir.path(), true);
        assert_eq!(dev.listen_port, DEV_DEFAULT_PORT);
        assert!(!dev.capturing);
        assert!(dev.rules.is_empty());
        assert!(dir.path().join("config.dev.toml").is_file());
        assert!(dir.path().join("listen-port").is_file());

        update_mode(dir.path(), true, |config| {
            config.rules = "delay dev.test / 100ms".into();
            config.listen_port = 0;
        })
        .unwrap();

        let dev_again = load_mode(dir.path(), true);
        assert_eq!(dev_again.listen_port, DEV_DEFAULT_PORT);
        assert_eq!(dev_again.rules, "delay dev.test / 100ms");

        let prod = load_mode(dir.path(), false);
        assert_eq!(prod.listen_port, 8877);
        assert!(prod.capturing);
        assert_eq!(prod.rules, "break prod.test /");

        assert!(is_dev_env(Some("1")));
        assert!(is_dev_env(Some(" true ")));
        assert!(!is_dev_env(Some("0")));
        assert!(!is_dev_env(None));
    }

    #[test]
    fn system_mono_font_defaults_off_and_persists() {
        let dir = Scratch::new();
        assert!(!load(dir.path()).system_mono_font);
        update(dir.path(), |config| config.system_mono_font = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("system_mono_font = true"), "{text}");
        assert!(load(dir.path()).system_mono_font);
        update(dir.path(), |config| config.system_mono_font = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("system_mono_font"), "{text}");
    }

    #[test]
    fn font_preset_and_custom_fonts_round_trip_and_sanitize() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert_eq!(initial.font_preset, FontPreset::Default);
        assert!(initial.ui_font.is_empty());
        assert!(initial.mono_font.is_empty());

        // Legacy `system_mono_font = true` promotes Default preset to System.
        fs::write(dir.path().join("config.toml"), "system_mono_font = true\n").unwrap();
        let promoted = load(dir.path());
        assert_eq!(promoted.font_preset, FontPreset::System);
        assert!(promoted.system_mono_font);

        // Save custom preset + sanitized UI/Mono fonts.
        update(dir.path(), |config| {
            config.font_preset = FontPreset::Developer;
            config.system_mono_font = false;
            config.ui_font = "  Inter,\n PingFang SC\x07, sans-serif , ".to_string();
            config.mono_font = "  Fira Code\t, Menlo ".to_string();
        })
        .unwrap();
        let reloaded = load(dir.path());
        assert_eq!(reloaded.font_preset, FontPreset::Developer);
        assert_eq!(reloaded.ui_font, "Inter, PingFang SC, sans-serif");
        assert_eq!(reloaded.mono_font, "Fira Code , Menlo");

        // Unknown font_preset falls back cleanly and length caps at 256.
        let too_long = "A".repeat(300);
        let capped = sanitize_font_family(&too_long);
        assert_eq!(capped.len(), 256);
        assert_eq!(FontPreset::parse("unknown_preset"), FontPreset::Default);

        // Resetting to defaults omits font keys from config.toml.
        update(dir.path(), |config| {
            config.font_preset = FontPreset::Default;
            config.ui_font.clear();
            config.mono_font.clear();
            config.system_mono_font = false;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("font_preset"), "{text}");
        assert!(!text.contains("ui_font"), "{text}");
        assert!(!text.contains("mono_font"), "{text}");
    }

    #[test]
    fn minimize_to_tray_defaults_off_and_persists() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert!(initial.show_tray);
        assert!(!initial.minimize_to_tray);
        update(dir.path(), |config| config.minimize_to_tray = true).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("minimize_to_tray = true"), "{text}");
        assert!(!text.contains("show_tray"), "{text}");
        assert!(load(dir.path()).minimize_to_tray);
        update(dir.path(), |config| config.show_tray = false).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("show_tray = false"), "{text}");
        assert!(!text.contains("minimize_to_tray"), "{text}");
        let disabled = load(dir.path());
        assert!(!disabled.show_tray);
        assert!(!disabled.minimize_to_tray);
    }

    #[test]
    fn theme_mode_and_ui_zoom_default_clamp_and_persist() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert_eq!(initial.theme_mode, ThemeMode::System);
        assert_eq!(initial.ui_zoom, UI_ZOOM_DEFAULT);

        update(dir.path(), |config| {
            config.theme_mode = ThemeMode::Dark;
            config.ui_zoom = 120;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("theme_mode = \"dark\""), "{text}");
        assert!(text.contains("ui_zoom = 120"), "{text}");
        let loaded = load(dir.path());
        assert_eq!(loaded.theme_mode, ThemeMode::Dark);
        assert_eq!(loaded.ui_zoom, 120);

        update(dir.path(), |config| {
            config.theme_mode = ThemeMode::Light;
            config.ui_zoom = 300;
        })
        .unwrap();
        let clamped = load(dir.path());
        assert_eq!(clamped.theme_mode, ThemeMode::Light);
        assert_eq!(clamped.ui_zoom, UI_ZOOM_MAX);

        update(dir.path(), |config| {
            config.theme_mode = ThemeMode::System;
            config.ui_zoom = UI_ZOOM_DEFAULT;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("theme_mode"), "{text}");
        assert!(!text.contains("ui_zoom"), "{text}");
        assert_eq!(clamp_ui_zoom(0), UI_ZOOM_DEFAULT);
        assert_eq!(clamp_ui_zoom(50), UI_ZOOM_MIN);
    }

    #[test]
    fn reduce_transparency_defaults_false_persists_true_and_omits_default() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert!(!initial.reduce_transparency);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap_or_default();
        assert!(!text.contains("reduce_transparency"), "{text}");

        update(dir.path(), |config| {
            config.reduce_transparency = true;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("reduce_transparency = true"), "{text}");
        assert!(load(dir.path()).reduce_transparency);

        update(dir.path(), |config| {
            config.reduce_transparency = false;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("reduce_transparency"), "{text}");
        assert!(!load(dir.path()).reduce_transparency);
    }

    #[test]
    fn full_url_and_ellipsize_persist_and_default_cleanly() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert!(!initial.show_full_url);
        assert_eq!(initial.ellipsize, ListEllipsize::Middle);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("show_full_url"), "{text}");
        assert!(!text.contains("ellipsize"), "{text}");

        update(dir.path(), |config| {
            config.show_full_url = true;
            config.ellipsize = ListEllipsize::Head;
        })
        .unwrap();
        let updated = load(dir.path());
        assert!(updated.show_full_url);
        assert_eq!(updated.ellipsize, ListEllipsize::Head);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("show_full_url = true"), "{text}");
        assert!(text.contains("ellipsize = \"head\""), "{text}");

        fs::write(
            dir.path().join("config.toml"),
            "ellipsize = \"tail\"\nshow_full_url = false\n",
        )
        .unwrap();
        let tail = load(dir.path());
        assert!(!tail.show_full_url);
        assert_eq!(tail.ellipsize, ListEllipsize::Tail);

        fs::write(dir.path().join("config.toml"), "ellipsize = \"invalid\"\n").unwrap();
        assert_eq!(load(dir.path()).ellipsize, ListEllipsize::Middle);
    }

    #[test]
    fn relay_settings_default_empty_and_trim_on_write() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
        let config = load(dir.path());
        assert_eq!(config.relay_url, "");
        assert_eq!(config.relay_token, "");
        assert!(!config.relay_accept);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("relay_"), "{text}");

        update(dir.path(), |config| {
            config.relay_url = "  http://10.1.2.3:9/  ".into();
            config.relay_token = "\tsecret\t".into();
            config.relay_accept = true;
        })
        .unwrap();
        let config = load(dir.path());
        assert_eq!(config.relay_url, "http://10.1.2.3:9/");
        assert_eq!(config.relay_token, "secret");
        assert!(config.relay_accept);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("relay_accept = true"), "{text}");

        update(dir.path(), |config| {
            config.relay_url.clear();
            config.relay_token.clear();
            config.relay_accept = false;
        })
        .unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("relay_"), "{text}");
    }

    #[test]
    fn proxy_auth_persists_at_machine_level_and_resolves_overrides() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
        let config = load(dir.path());
        assert_eq!(config.proxy_auth, "");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("proxy_auth"), "{text}");

        update(dir.path(), |config| {
            config.proxy_auth = "  alice:s3cr3t  ".into();
        })
        .unwrap();
        let config = load(dir.path());
        assert_eq!(config.proxy_auth, "alice:s3cr3t");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("proxy_auth = \"alice:s3cr3t\""), "{text}");

        update(dir.path(), |config| config.proxy_auth.clear()).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("proxy_auth"), "{text}");

        assert_eq!(
            resolve_proxy_auth(Some("cli:pw"), Some("env:pw"), "cfg:pw"),
            "cli:pw"
        );
        assert_eq!(
            resolve_proxy_auth(None, Some("  env:pw  "), "cfg:pw"),
            "env:pw"
        );
        assert_eq!(resolve_proxy_auth(None, Some(""), "cfg:pw"), "");
        assert_eq!(resolve_proxy_auth(None, None, " cfg:pw "), "cfg:pw");
    }

    #[test]
    fn allow_hosts_persists_at_machine_level_and_resolves_overrides() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
        let config = load(dir.path());
        assert_eq!(config.allow_hosts, "");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("allow_hosts"), "{text}");

        update(dir.path(), |config| {
            config.allow_hosts = "  api.vicanso.dev\n*.staging.vicanso.dev  ".into();
        })
        .unwrap();
        let config = load(dir.path());
        assert_eq!(config.allow_hosts, "api.vicanso.dev\n*.staging.vicanso.dev");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("allow_hosts ="), "{text}");

        update(dir.path(), |config| config.allow_hosts.clear()).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("allow_hosts"), "{text}");

        assert!(!resolve_strict_allow_hosts(false, None));
        assert!(!resolve_strict_allow_hosts(false, Some("0")));
        assert!(resolve_strict_allow_hosts(false, Some("1")));
        assert!(resolve_strict_allow_hosts(true, Some("0")));

        assert_eq!(
            resolve_allow_hosts(
                Some(" cli.vicanso.dev "),
                Some("env.vicanso.dev"),
                "cfg.vicanso.dev",
                true
            ),
            RuntimeAllowHosts {
                text: "cli.vicanso.dev".into(),
                strict: true,
                locked: true,
            }
        );
        assert_eq!(
            resolve_allow_hosts(None, Some("  env.vicanso.dev  "), "cfg.vicanso.dev", true),
            RuntimeAllowHosts {
                text: "env.vicanso.dev".into(),
                strict: true,
                locked: true,
            }
        );
        assert_eq!(
            resolve_allow_hosts(None, Some("   "), " cfg.vicanso.dev ", false),
            RuntimeAllowHosts {
                text: "cfg.vicanso.dev".into(),
                strict: false,
                locked: false,
            }
        );
    }

    #[test]
    fn external_ca_persists_normalized_and_omits_default_empty() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
        let cfg = load(dir.path());
        assert_eq!(cfg.external_ca, "");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("external_ca"), "{text}");

        update(dir.path(), |c| c.external_ca = "  Whistle ".into()).unwrap();
        let cfg = load(dir.path());
        assert_eq!(cfg.external_ca, "whistle");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("external_ca = \"whistle\""), "{text}");

        update(dir.path(), |c| c.external_ca = "unknown-tool".into()).unwrap();
        let cfg = load(dir.path());
        assert_eq!(cfg.external_ca, "");
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("external_ca"), "{text}");
    }

    #[test]
    fn saved_profiles_export_import_and_merge_case_insensitively() {
        let p1 = SavedProfile {
            name: "Staging".into(),
            filter: "host:staging.test".into(),
            bypass_hosts: String::new(),
            rules: "delay staging.test/api 200ms".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: false,
            show_tunnel_failures: true,
        };
        let p2 = SavedProfile {
            name: "Local".into(),
            filter: String::new(),
            bypass_hosts: "*.internal".into(),
            rules: String::new(),
            upstream_proxy: "127.0.0.1:9090".into(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        };
        let toml_text = export_profiles_toml(&[p1.clone(), p2.clone()]).unwrap();
        assert!(toml_text.contains("[[profiles]]"), "{toml_text}");
        let parsed = parse_profiles_toml(&toml_text).unwrap();
        assert_eq!(parsed, vec![p1.clone(), p2.clone()]);

        let single_toml = "name = \"staging\"\nfilter = \"host:new.staging.test\"\n";
        let single_parsed = parse_profiles_toml(single_toml).unwrap();
        assert_eq!(single_parsed.len(), 1);
        assert_eq!(single_parsed[0].name, "staging");

        let merged = merge_imported_profiles(&[p1, p2.clone()], &single_parsed, 16);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "staging");
        assert_eq!(merged[0].filter, "host:new.staging.test");
        assert_eq!(merged[1], p2);

        assert!(parse_profiles_toml("").is_err());
        assert!(parse_profiles_toml("name = \"empty_only\"\n").is_err());
    }

    #[test]
    fn window_size_defaults_cleanly_and_clamps_bounds() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert_eq!(initial.window_width, WINDOW_WIDTH_DEFAULT);
        assert_eq!(initial.window_height, WINDOW_HEIGHT_DEFAULT);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("window_width"), "{text}");
        assert!(!text.contains("window_height"), "{text}");

        update(dir.path(), |config| {
            config.window_width = 1440;
            config.window_height = 900;
        })
        .unwrap();
        let resized = load(dir.path());
        assert_eq!(resized.window_width, 1440);
        assert_eq!(resized.window_height, 900);
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("window_width = 1440"), "{text}");
        assert!(text.contains("window_height = 900"), "{text}");

        update(dir.path(), |config| {
            config.window_width = 100;
            config.window_height = 99_999;
        })
        .unwrap();
        let clamped = load(dir.path());
        assert_eq!(clamped.window_width, WINDOW_WIDTH_MIN);
        assert_eq!(clamped.window_height, WINDOW_HEIGHT_MAX);

        update(dir.path(), |config| {
            config.window_x = Some(120);
            config.window_y = Some(80);
            config.window_display_id = Some("00ff11aa22bb33cc".into());
            config.window_mode = "Maximized".into();
        })
        .unwrap();
        let placed = load(dir.path());
        assert_eq!(placed.window_x, Some(120));
        assert_eq!(placed.window_y, Some(80));
        assert_eq!(
            placed.window_display_id.as_deref(),
            Some("00ff11aa22bb33cc")
        );
        assert_eq!(placed.window_mode, "maximized");
        assert_eq!(
            parse_window_display_id("00ff11aa22bb33cc"),
            Some(0x00ff_11aa_22bb_33cc)
        );

        update(dir.path(), |config| {
            config.window_display_id = Some("not-hex!".into());
            config.window_mode = "normal".into();
        })
        .unwrap();
        let cleaned = load(dir.path());
        assert_eq!(cleaned.window_display_id, None);
        assert_eq!(cleaned.window_mode, "");
    }

    #[test]
    fn column_order_normalizes_zones_and_omits_default_order() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert!(initial.column_order.is_empty());
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("column_order"), "{text}");

        update(dir.path(), |config| {
            config.column_order = vec![
                "method".into(),
                "host".into(),
                "id".into(),
                "unknown".into(),
                "client_ip".into(),
                "status".into(),
            ];
        })
        .unwrap();
        let loaded = load(dir.path());
        assert_eq!(
            loaded.column_order,
            vec![
                "method",
                "id",
                "path",
                "host",
                "client_ip",
                "status",
                "gap",
                "elapsed",
                "size",
                "protocol",
            ]
        );
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("column_order"), "{text}");

        update(dir.path(), |config| {
            config.column_order = DEFAULT_COLUMN_ORDER.iter().map(|s| s.to_string()).collect();
        })
        .unwrap();
        let reset = load(dir.path());
        assert!(reset.column_order.is_empty());
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("column_order"), "{text}");
    }

    #[test]
    fn folded_cards_defaults_empty_normalizes_and_omits_when_empty() {
        let dir = Scratch::new();
        let initial = load(dir.path());
        assert!(initial.folded_cards.is_empty());
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("folded_cards"), "{text}");

        update(dir.path(), |config| {
            config.folded_cards = vec![
                "messages".into(),
                "query".into(),
                "RES_BODY".into(),
                "REQ_HEADERS".into(),
                "req_headers".into(),
                "diff".into(),
                "unknown".into(),
            ];
        })
        .unwrap();
        let loaded = load(dir.path());
        assert_eq!(
            loaded.folded_cards,
            vec!["req_headers", "query", "res_body", "messages"]
        );
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(text.contains("folded_cards"), "{text}");

        update(dir.path(), |config| {
            config.folded_cards.clear();
        })
        .unwrap();
        let reset = load(dir.path());
        assert!(reset.folded_cards.is_empty());
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!text.contains("folded_cards"), "{text}");
    }

    #[test]
    fn load_mode_ext_captures_broken_toml_syntax_error() {
        let dir = Scratch::new();
        fs::write(
            dir.path().join("config.toml"),
            "listen_port = \"unclosed string",
        )
        .unwrap();
        let (config, err) = load_mode_ext(dir.path(), false);
        assert_eq!(config.listen_port, DEFAULT_PORT);
        assert!(err.is_some());
        let err_msg = err.unwrap();
        assert!(
            err_msg.contains("TOML parse error") || err_msg.contains("invalid data"),
            "{err_msg}"
        );
        assert!(last_load_error_for(dir.path(), false).is_some());
        assert_eq!(
            take_last_load_error_for(dir.path(), false).as_deref(),
            Some(err_msg.as_str())
        );
        assert!(last_load_error_for(dir.path(), false).is_none());
    }

    #[test]
    fn update_mode_preserves_broken_file_without_clobbering() {
        let dir = Scratch::new();
        let broken_content = "listen_port = \"broken string\n";
        fs::write(dir.path().join("config.toml"), broken_content).unwrap();

        let res = update_mode(dir.path(), false, |cfg| cfg.listen_port = 8899);
        assert!(res.is_err());
        assert_eq!(res.unwrap_err().kind(), ErrorKind::InvalidData);

        let file_after = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert_eq!(file_after, broken_content);
    }

    #[test]
    fn load_mode_ext_clears_error_on_valid_config() {
        let dir = Scratch::new();
        fs::write(dir.path().join("config.toml"), "listen_port = 8899\n").unwrap();
        let (config, err) = load_mode_ext(dir.path(), false);
        assert_eq!(config.listen_port, 8899);
        assert!(err.is_none());
        assert!(last_load_error_for(dir.path(), false).is_none());
    }

    #[test]
    fn active_profile_persists_only_unsaved_overrides_including_empty_clear() {
        let dir = Scratch::new();
        let preset = SavedProfile {
            name: "test".into(),
            filter: "host:api.example.com".into(),
            bypass_hosts: String::new(),
            rules: "delay api.example.com/* 100ms".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        };
        update(dir.path(), |config| {
            config.saved_profiles = vec![preset.clone()];
            config.active_profile = "test".into();
            config.filter = preset.filter.clone();
            config.rules = preset.rules.clone();
        })
        .unwrap();

        // User temporarily clears `filter` without clicking Save yet.
        update(dir.path(), |config| {
            config.filter.clear();
            config.breaks_enabled = false;
        })
        .unwrap();

        let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        let before_tables = raw_toml.split("[[").next().unwrap();
        assert!(
            before_tables.contains("active_profile = \"test\""),
            "{raw_toml}"
        );
        assert!(before_tables.contains("filter = \"\""), "{raw_toml}");
        assert!(
            before_tables.contains("breaks_enabled = false"),
            "{raw_toml}"
        );
        assert!(!before_tables.contains("\nrules ="), "{raw_toml}");

        let draft_loaded = load(dir.path());
        assert_eq!(draft_loaded.active_profile, "test");
        assert_eq!(draft_loaded.filter, "");
        assert_eq!(draft_loaded.rules, preset.rules);
        assert!(!draft_loaded.breaks_enabled);

        // User clicks Save to commit the changes into `test`.
        update(dir.path(), |config| {
            config.saved_profiles[0].filter.clear();
            config.saved_profiles[0].breaks_enabled = false;
        })
        .unwrap();

        let saved_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        let saved_top = saved_toml.split("[[").next().unwrap();
        assert!(
            saved_top.contains("active_profile = \"test\""),
            "{saved_toml}"
        );
        assert!(!saved_top.contains("filter ="), "{saved_toml}");
        assert!(!saved_top.contains("breaks_enabled ="), "{saved_toml}");
    }

    #[test]
    fn deleting_active_profile_clears_reference_and_keeps_live_setup() {
        let dir = Scratch::new();
        let preset = SavedProfile {
            name: "test".into(),
            filter: "host:a.test".into(),
            bypass_hosts: String::new(),
            rules: "break a.test /api".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        };
        update(dir.path(), |config| {
            config.saved_profiles = vec![preset.clone()];
            config.active_profile = "test".into();
            config.filter = preset.filter.clone();
            config.rules = preset.rules.clone();
        })
        .unwrap();

        update(dir.path(), |config| {
            config.saved_profiles.clear();
        })
        .unwrap();

        let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!raw_toml.contains("active_profile"), "{raw_toml}");
        assert!(raw_toml.contains("filter = \"host:a.test\""), "{raw_toml}");
        assert!(
            raw_toml.contains("rules = \"break a.test /api\""),
            "{raw_toml}"
        );

        let reloaded = load(dir.path());
        assert!(reloaded.active_profile.is_empty());
        assert_eq!(reloaded.filter, "host:a.test");
        assert_eq!(reloaded.rules, "break a.test /api");
    }

    #[test]
    fn clamp_saved_profiles_trims_fields_and_deduplicates_default_name() {
        let dir = Scratch::new();
        update(dir.path(), |config| {
            config.saved_profiles = vec![
                SavedProfile {
                    name: "   ".into(),
                    filter: "  host:first.test  ".into(),
                    bypass_hosts: "  a.internal  ".into(),
                    rules: "  cors first.test  ".into(),
                    upstream_proxy: "  127.0.0.1:7890  ".into(),
                    rules_enabled: true,
                    breaks_enabled: true,
                    show_tunnel_failures: false,
                },
                SavedProfile {
                    name: String::new(),
                    filter: "host:duplicate-empty-name.test".into(),
                    bypass_hosts: String::new(),
                    rules: String::new(),
                    upstream_proxy: String::new(),
                    rules_enabled: true,
                    breaks_enabled: true,
                    show_tunnel_failures: false,
                },
                SavedProfile {
                    name: "配置".into(),
                    filter: "host:explicit-default-name.test".into(),
                    bypass_hosts: String::new(),
                    rules: String::new(),
                    upstream_proxy: String::new(),
                    rules_enabled: true,
                    breaks_enabled: true,
                    show_tunnel_failures: false,
                },
            ];
        })
        .unwrap();

        let reloaded = load(dir.path());
        assert_eq!(reloaded.saved_profiles.len(), 1);
        let p = &reloaded.saved_profiles[0];
        assert_eq!(p.name, "配置");
        assert_eq!(p.filter, "host:first.test");
        assert_eq!(p.bypass_hosts, "a.internal");
        assert_eq!(p.rules, "cors first.test");
        assert_eq!(p.upstream_proxy, "127.0.0.1:7890");
    }

    #[test]
    fn redact_strict_persists_when_true_and_omits_default_false() {
        let dir = Scratch::new();
        assert!(!load(dir.path()).redact_strict);

        update(dir.path(), |config| {
            config.redact_export = true;
            config.redact_strict = true;
            config.redact_fields = "phone, id_card".into();
        })
        .unwrap();

        let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(raw_toml.contains("redact_strict = true"), "{raw_toml}");

        let reloaded = load(dir.path());
        assert!(reloaded.redact_export);
        assert!(reloaded.redact_strict);
        assert_eq!(reloaded.redact_fields, "phone, id_card");

        update(dir.path(), |config| {
            config.redact_strict = false;
        })
        .unwrap();
        let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!raw_toml.contains("redact_strict"), "{raw_toml}");
        assert!(!load(dir.path()).redact_strict);
    }

    #[test]
    fn backup_and_reset_preserves_broken_toml_and_clears_load_error() {
        let dir = Scratch::new();
        let broken_body = "listen_port = \"not-a-port\"\n# keep user notes\n";
        fs::write(dir.path().join("config.toml"), broken_body).unwrap();

        let (cfg, broken_err) = load_mode_ext(dir.path(), false);
        assert_eq!(cfg.listen_port, 8877);
        assert!(broken_err.is_some());
        assert!(last_load_error_for(dir.path(), false).is_some());

        // Subsequent saves fail loudly without clobbering the user's broken file
        let err = update_mode(dir.path(), false, |c| c.filter = "host:api.test".into())
            .expect_err("broken config must refuse silent overwrite");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            fs::read_to_string(dir.path().join("config.toml")).unwrap(),
            broken_body
        );

        // Backup & reset moves the broken file to config.toml.broken and restores saving
        let mut reset_cfg = Config::default_for(false);
        reset_cfg.filter = "host:recovered.test".into();
        let backup = backup_and_reset_mode(dir.path(), false, &reset_cfg).unwrap();
        assert_eq!(backup, dir.path().join("config.toml.broken"));
        assert_eq!(fs::read_to_string(&backup).unwrap(), broken_body);
        assert!(last_load_error_for(dir.path(), false).is_none());

        let reloaded = load_mode(dir.path(), false);
        assert_eq!(reloaded.filter, "host:recovered.test");

        // Subsequent saves succeed again
        update_mode(dir.path(), false, |c| c.listen_port = 9090).unwrap();
        assert_eq!(load_mode(dir.path(), false).listen_port, 9090);
    }

    #[test]
    fn rule_groups_roundtrip_sanitize_and_upsert() {
        let dir = Scratch::new();
        assert!(load(dir.path()).rule_groups.is_empty());

        update(dir.path(), |config| {
            let next = upsert_rule_group(
                &config.rule_groups,
                " Staging ",
                "cors api.vicanso.dev\n",
                true,
            );
            let next = upsert_rule_group(
                &next,
                "MockAuth",
                "header api.vicanso.dev req set X-Auth ok",
                false,
            );
            config.rule_groups = next;
        })
        .unwrap();

        let reloaded = load(dir.path());
        assert_eq!(reloaded.rule_groups.len(), 2);
        assert_eq!(reloaded.rule_groups[0].name, "Staging");
        assert!(reloaded.rule_groups[0].enabled);
        assert_eq!(reloaded.rule_groups[0].rules, "cors api.vicanso.dev");
        assert_eq!(reloaded.rule_groups[1].name, "MockAuth");
        assert!(!reloaded.rule_groups[1].enabled);

        // Case-insensitive upsert replaces in place instead of creating duplicate
        let updated = upsert_rule_group(
            &reloaded.rule_groups,
            "staging",
            "block test.vicanso.dev",
            false,
        );
        assert_eq!(updated.len(), 2);
        assert_eq!(updated[0].rules, "block test.vicanso.dev");
        assert!(!updated[0].enabled);

        // Sanitize drops blanks, dedupes case-insensitively, and enforces cap
        let mut noisy = vec![
            RuleGroup {
                name: "".into(),
                enabled: true,
                rules: "x".into(),
            },
            RuleGroup {
                name: "Alpha".into(),
                enabled: true,
                rules: "r1".into(),
            },
            RuleGroup {
                name: "alpha".into(),
                enabled: false,
                rules: "r2".into(),
            },
        ];
        for i in 0..(RULE_GROUP_CAP + 5) {
            noisy.push(RuleGroup {
                name: format!("Group-{i}"),
                enabled: true,
                rules: String::new(),
            });
        }
        let cleaned = sanitize_rule_groups(noisy);
        assert_eq!(cleaned.len(), RULE_GROUP_CAP);
        assert_eq!(cleaned[0].name, "Alpha");
        assert!(cleaned[0].enabled);
    }

    #[test]
    fn compose_history_roundtrip_and_cap_20() {
        let dir = Scratch::new();
        assert!(load(dir.path()).compose_history.is_empty());

        let mut items = Vec::new();
        for i in 0..25 {
            items.push(ComposeHistoryItem {
                method: "post".into(),
                url: format!("https://api.vicanso.dev/items/{i}"),
                headers: "Accept: application/json".into(),
                body: format!("{{\"i\":{i}}}"),
            });
        }
        // Duplicate + blank URL + whitespace method should be cleaned and capped at 20
        items.insert(
            0,
            ComposeHistoryItem {
                method: " ".into(),
                url: "   ".into(),
                headers: String::new(),
                body: String::new(),
            },
        );
        items.push(items[1].clone());

        update(dir.path(), |config| {
            config.compose_history = sanitize_compose_history(items);
        })
        .unwrap();

        let reloaded = load(dir.path());
        assert_eq!(reloaded.compose_history.len(), COMPOSE_HISTORY_CAP);
        assert_eq!(reloaded.compose_history[0].method, "post");
        assert_eq!(
            reloaded.compose_history[0].url,
            "https://api.vicanso.dev/items/0"
        );
        assert_eq!(
            reloaded.compose_history[19].url,
            "https://api.vicanso.dev/items/19"
        );

        update(dir.path(), |config| {
            config.compose_history.clear();
        })
        .unwrap();
        let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(!raw_toml.contains("compose_history"), "{raw_toml}");
        assert!(load(dir.path()).compose_history.is_empty());
    }

    #[test]
    fn watch_rules_roundtrip_and_sanitize() {
        let dir = Scratch::new();
        update(dir.path(), |config| {
            config.watch_rules = vec![
                WatchRule {
                    name: "  API 5xx ".into(),
                    filter: " status:5xx host:api.x.com ".into(),
                    enabled: true,
                },
                WatchRule {
                    name: "dup".into(),
                    filter: "STATUS:5XX HOST:API.X.COM".into(),
                    enabled: false,
                },
                WatchRule {
                    name: "empty".into(),
                    filter: "   ".into(),
                    enabled: true,
                },
            ];
        })
        .unwrap();
        let reloaded = load(dir.path());
        assert_eq!(reloaded.watch_rules.len(), 1);
        assert_eq!(reloaded.watch_rules[0].name, "API 5xx");
        assert_eq!(reloaded.watch_rules[0].filter, "status:5xx host:api.x.com");
        assert!(reloaded.watch_rules[0].enabled);
    }

    #[test]
    fn onboarding_strip_dismissed_defaults_false_and_roundtrips() {
        let dir = Scratch::new();
        assert!(!load(dir.path()).onboarding_strip_dismissed);
        update(dir.path(), |cfg| cfg.onboarding_strip_dismissed = true).unwrap();
        assert!(load(dir.path()).onboarding_strip_dismissed);
    }

    #[test]
    fn active_layout_and_pane_sizes_roundtrip_and_sanitize() {
        let dir = Scratch::new();

        update(dir.path(), |cfg| {
            cfg.active_layout = "  focus.tsx ".to_string();
            let mut panes = BTreeMap::new();
            panes.insert("root[0]".to_string(), 40);
            panes.insert("root[1]".to_string(), 9999);
            panes.insert("  ".to_string(), 300);
            cfg.layout_pane_sizes.insert("focus".to_string(), panes);

            let mut invalid = BTreeMap::new();
            invalid.insert("root[0]".to_string(), 240);
            cfg.layout_pane_sizes.insert("../bad".to_string(), invalid);
            cfg.layout_pane_sizes.insert(
                "split".to_string(),
                BTreeMap::from([("root[0]".to_string(), 250)]),
            );
        })
        .unwrap();

        let reloaded = load(dir.path());
        assert_eq!(reloaded.active_layout, "focus");
        assert_eq!(reloaded.layout_pane_sizes.len(), 1);
        let focus = reloaded
            .layout_pane_sizes
            .get("focus")
            .expect("focus panes");
        assert_eq!(focus.get("root[0]"), Some(&LAYOUT_PANE_SIZE_MIN));
        assert_eq!(focus.get("root[1]"), Some(&LAYOUT_PANE_SIZE_MAX));
        assert!(!focus.contains_key("  "));

        assert_eq!(sanitize_layout_id_pref("../escape"), "");
        assert_eq!(sanitize_layout_id_pref("split"), "");
        assert_eq!(sanitize_layout_id_pref("top_bottom"), "");
    }

    #[test]
    fn scripts_roundtrip_and_legacy_script_hooks_ignored_in_toml() {
        let dir = Scratch::new();
        assert!(load(dir.path()).scripts.is_empty());

        update(dir.path(), |cfg| {
            cfg.scripts = vec![
                crate::script_spec::ScriptConfig {
                    id: "biz-crypto".into(),
                    enabled: true,
                    vars: BTreeMap::from([("env".into(), "staging".into())]),
                },
                crate::script_spec::ScriptConfig {
                    id: "paused-script".into(),
                    enabled: false,
                    vars: BTreeMap::new(),
                },
            ];
        })
        .unwrap();

        let saved_toml = fs::read_to_string(config_path_for(dir.path(), false)).unwrap();
        assert!(saved_toml.contains("[[scripts]]"));
        assert!(!saved_toml.contains("script_hooks"));
        assert!(!saved_toml.contains("stages"));
        assert!(!saved_toml.contains("match ="));

        let reloaded = load(dir.path());
        assert_eq!(reloaded.scripts.len(), 2);
        assert_eq!(reloaded.scripts[0].id, "biz-crypto");
        assert!(reloaded.scripts[0].enabled);
        assert_eq!(
            reloaded.scripts[0].vars.get("env").map(String::as_str),
            Some("staging")
        );
        assert_eq!(reloaded.scripts[1].id, "paused-script");
        assert!(!reloaded.scripts[1].enabled);

        // Legacy `[[script_hooks]]` and deprecated `match`/`stages` inside `[[scripts]]`
        // must be silently ignored on read and never re-serialized on write.
        let legacy_toml = r#"
listen_port = 8877

[[script_hooks]]
id = "old-hook"
name = "Old Hook"
script = "old-hook.tsx"
stages = ["request", "preview"]
timeout_ms = 120

[[scripts]]
id = "api-inspector"
match = "api.vicanso.dev/v1"
stages = ["preview"]

[scripts.vars]
region = "cn"
"#;
        let legacy_dir = Scratch::new();
        fs::write(config_path_for(legacy_dir.path(), false), legacy_toml).unwrap();
        let (legacy_loaded, load_err) = load_mode_ext(legacy_dir.path(), false);
        assert!(load_err.is_none(), "{load_err:?}");
        assert_eq!(legacy_loaded.scripts.len(), 1);
        assert_eq!(legacy_loaded.scripts[0].id, "api-inspector");
        assert!(legacy_loaded.scripts[0].enabled);
        assert_eq!(
            legacy_loaded.scripts[0]
                .vars
                .get("region")
                .map(String::as_str),
            Some("cn")
        );

        update_mode(legacy_dir.path(), false, |_| {}).unwrap();
        let rewritten = fs::read_to_string(config_path_for(legacy_dir.path(), false)).unwrap();
        assert!(!rewritten.contains("script_hooks"));
        assert!(!rewritten.contains("stages"));
        assert!(!rewritten.contains("match"));
    }

    #[test]
    fn proxy_timeouts_roundtrip_defaults_and_sanitization() {
        let dir = Scratch::new();
        let def = ProxyTimeouts::default();
        assert!(def.is_default());
        assert_eq!(def.connect_secs, 20);
        assert_eq!(def.response_header_secs, 0);
        assert_eq!(def.idle_secs, 45);
        assert_eq!(def.relay_secs, 5);
        assert!(def.response_header_timeout().is_none());

        // Default timeouts are omitted from TOML output.
        update_mode(dir.path(), false, |cfg| cfg.timeouts = def).unwrap();
        let raw_default = fs::read_to_string(config_path_for(dir.path(), false)).unwrap();
        assert!(!raw_default.contains("[timeouts]"), "{raw_default}");

        // Non-default values round-trip and clamp out-of-range values on load.
        let custom = ProxyTimeouts {
            connect_secs: 35,
            response_header_secs: 12,
            idle_secs: 120,
            relay_secs: 15,
        };
        update_mode(dir.path(), false, |cfg| cfg.timeouts = custom).unwrap();
        let loaded = load_mode(dir.path(), false);
        assert_eq!(loaded.timeouts, custom);
        assert_eq!(
            loaded.timeouts.response_header_timeout(),
            Some(std::time::Duration::from_secs(12))
        );

        let clamped = ProxyTimeouts {
            connect_secs: 0,
            response_header_secs: 99_999,
            idle_secs: 0,
            relay_secs: 999,
        }
        .sanitized();
        assert_eq!(clamped.connect_secs, 1);
        assert_eq!(clamped.response_header_secs, MAX_PROXY_TIMEOUT_SECS);
        assert_eq!(clamped.idle_secs, 1);
        assert_eq!(clamped.relay_secs, MAX_RELAY_TIMEOUT_SECS);
        assert_eq!(ProxyTimeouts::parse_secs("0", 0, 3600), Some(0));
        assert_eq!(ProxyTimeouts::parse_secs("0", 1, 3600), None);
        assert_eq!(ProxyTimeouts::parse_secs("45", 1, 3600), Some(45));
        assert_eq!(ProxyTimeouts::parse_secs("abc", 1, 3600), None);
    }
}
