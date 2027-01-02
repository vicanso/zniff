//! Pure runtime configuration types, defaults, timeouts, rule groups, and host-policy helpers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::present::DEFAULT_PORT;

const FILE_NAME: &str = "config.toml";
const DEV_FILE_NAME: &str = "config.dev.toml";
pub const DEV_DEFAULT_PORT: u16 = 8878;

/// True in debug builds (outside `cargo test`) or when `ZNIFF_DEV` is enabled.
/// Dev mode isolates `config.dev.toml` and `proxy-snapshot.dev.toml` while
/// sharing `ca.crt` and `ca.key`.
pub fn is_dev_mode() -> bool {
    (cfg!(debug_assertions) && !crate::is_test_isolation())
        || is_dev_env(std::env::var("ZNIFF_DEV").ok().as_deref())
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
pub const SSL_KEYLOG_ENV: &str = "ZNIFF_SSLKEYLOGFILE";
pub const UPDATE_MIRROR_ENV: &str = "ZNIFF_UPDATE_MIRROR";

fn is_loopback_mirror_host(host: &str) -> bool {
    host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") || host == "::1"
}

fn extract_mirror_host(authority: &str) -> std::result::Result<String, String> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((host, after_close)) = after_open.split_once(']') else {
            return Err("invalid bracketed host in update mirror URL".into());
        };
        if host.is_empty() {
            return Err("empty host in update mirror URL".into());
        }
        if !after_close.is_empty() {
            let port_str = after_close
                .strip_prefix(':')
                .ok_or_else(|| "invalid authority in update mirror URL".to_string())?;
            let port: u16 = port_str
                .parse()
                .map_err(|_| "invalid port in update mirror URL".to_string())?;
            if port == 0 {
                return Err("port must be non-zero in update mirror URL".into());
            }
        }
        return Ok(host.to_string());
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            return Err("invalid host in update mirror URL".into());
        }
        let port: u16 = port_str
            .parse()
            .map_err(|_| "invalid port in update mirror URL".to_string())?;
        if port == 0 {
            return Err("port must be non-zero in update mirror URL".into());
        }
        return Ok(host.to_string());
    }
    Ok(authority.to_string())
}

/// Validates and normalizes an optional release-mirror base URL.
///
/// Accepts `https://...` with a non-empty host, or `http://` strictly for local loopback
/// (`127.0.0.1`, `localhost`, `[::1]`) testing. Empty/whitespace clears the mirror (`Ok("")`).
pub fn normalize_update_mirror_url(raw: &str) -> std::result::Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("update mirror URL cannot contain whitespace".into());
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err("update mirror URL cannot contain query parameters or fragments".into());
    }
    let (scheme, is_https, rest) =
        if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
            ("https", true, &trimmed[8..])
        } else if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
            ("http", false, &trimmed[7..])
        } else {
            return Err("update mirror URL must start with https://".into());
        };
    let (authority, tail) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/')),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("update mirror URL must include a valid host".into());
    }
    let host = extract_mirror_host(authority)?;
    if !is_https && !is_loopback_mirror_host(&host) {
        return Err(
            "update mirror URL must use https:// (http:// is allowed only for loopback)".into(),
        );
    }
    Ok(format!("{scheme}://{authority}{tail}"))
}

/// Resolves effective update mirror URL honoring valid non-empty env override over saved config.
pub fn resolve_update_mirror_url(env: Option<&str>, saved: &str) -> Option<String> {
    if let Some(candidate) = env.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(normalized) = normalize_update_mirror_url(candidate)
        && !normalized.is_empty()
    {
        return Some(normalized);
    }
    normalize_update_mirror_url(saved)
        .ok()
        .filter(|s| !s.is_empty())
}

#[cfg(not(target_arch = "wasm32"))]
/// Returns the effective updater mirror base URL (`ZNIFF_UPDATE_MIRROR` when valid > `saved`).
pub fn effective_update_mirror_url(saved: &str) -> Option<String> {
    let env = std::env::var(UPDATE_MIRROR_ENV).ok();
    resolve_update_mirror_url(env.as_deref(), saved)
}

#[cfg(target_arch = "wasm32")]
/// Returns the effective updater mirror base URL from saved config (`wasm32`).
pub fn effective_update_mirror_url(saved: &str) -> Option<String> {
    resolve_update_mirror_url(None, saved)
}

static SSL_KEYLOG_OVERRIDE: Mutex<Option<String>> = Mutex::new(None);

/// Overrides `ssl_keylog_path` for the current process (used by `--ssl-keylog`).
pub fn set_ssl_keylog_override(path: impl Into<String>) {
    *SSL_KEYLOG_OVERRIDE
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(path.into().trim().to_string());
}

/// Resolved machine-level `SSLKEYLOGFILE` destination at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSslKeylog {
    pub path: String,
    pub locked: bool,
}

/// Resolves `SSLKEYLOGFILE` priority (`--ssl-keylog` > `ZNIFF_SSLKEYLOGFILE` > saved config).
pub fn resolve_ssl_keylog(cli: Option<&str>, env: Option<&str>, saved: &str) -> RuntimeSslKeylog {
    if let Some(cli) = cli {
        return RuntimeSslKeylog {
            path: cli.trim().to_string(),
            locked: true,
        };
    }
    if let Some(env) = env.map(str::trim).filter(|s| !s.is_empty()) {
        return RuntimeSslKeylog {
            path: env.to_string(),
            locked: true,
        };
    }
    RuntimeSslKeylog {
        path: saved.trim().to_string(),
        locked: false,
    }
}

/// Resolves the effective runtime `SSLKEYLOGFILE` path from process overrides, env, and saved config.
pub fn runtime_ssl_keylog(saved: &str) -> RuntimeSslKeylog {
    let cli = SSL_KEYLOG_OVERRIDE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    let env = std::env::var(SSL_KEYLOG_ENV).ok();
    resolve_ssl_keylog(cli.as_deref(), env.as_deref(), saved)
}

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

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Maximum number of independent rule groups persisted in `config.toml`.
pub const RULE_GROUP_CAP: usize = 32;

/// Maximum number of saved watch alert rules persisted in `config.toml`.
pub const WATCH_RULE_CAP: usize = 16;

/// One saved filter expression monitored for live hits, toast alerts, and optional actions (E6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchRule {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub filter: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_pin: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_color: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auto_comment: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub webhook_url: String,
}

impl Default for WatchRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            filter: String::new(),
            enabled: true,
            auto_pin: false,
            auto_color: None,
            auto_comment: String::new(),
            webhook_url: String::new(),
        }
    }
}

impl WatchRule {
    /// Parses and canonicalizes `auto_color` via [`crate::session::FlowColor::parse`].
    pub fn resolved_auto_color(&self) -> Option<crate::session::FlowColor> {
        self.auto_color
            .as_deref()
            .and_then(crate::session::FlowColor::parse)
    }

    /// Validates `webhook_url` as a loopback `http://` or `https://` target.
    pub fn resolved_webhook_url(&self) -> Option<String> {
        crate::rules::parse_loopback_watch_webhook_url(&self.webhook_url)
    }

    /// True when any automatic watch action is configured on this rule.
    pub fn has_actions(&self) -> bool {
        self.auto_pin
            || self.resolved_auto_color().is_some()
            || !self.auto_comment.trim().is_empty()
            || self.resolved_webhook_url().is_some()
    }
}

/// Returns true when `raw` is empty (no webhook) or a valid loopback `http(s)://` webhook URL.
pub fn is_valid_watch_webhook_input(raw: &str) -> bool {
    raw.trim().is_empty() || crate::rules::parse_loopback_watch_webhook_url(raw).is_some()
}

/// Trims watch rule fields, drops empty filters, deduplicates by filter case-insensitively,
/// canonicalizes `auto_color`, enforces loopback-only `webhook_url`, and caps at [`WATCH_RULE_CAP`].
pub fn sanitize_watch_rules(rules: Vec<WatchRule>) -> Vec<WatchRule> {
    let mut out: Vec<WatchRule> = Vec::new();
    for mut rule in rules {
        rule.name = rule.name.trim().to_string();
        rule.filter = rule.filter.trim().to_string();
        if rule.filter.is_empty() {
            continue;
        }
        rule.auto_color = rule
            .auto_color
            .as_deref()
            .and_then(crate::session::FlowColor::parse)
            .map(|c| c.as_str().to_string());
        rule.auto_comment = rule.auto_comment.trim().to_string();
        rule.webhook_url =
            crate::rules::parse_loopback_watch_webhook_url(&rule.webhook_url).unwrap_or_default();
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

/// One persisted Compose request entry in `Config::compose_history`.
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

    #[doc(hidden)]
    #[allow(dead_code)]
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

pub const DEFAULT_MAX_BODY_MB: u8 = 1;
pub const MIN_MAX_BODY_MB: u8 = 1;
pub const MAX_BODY_MB: u8 = 16;
pub const MAX_BODY_MB_OPTIONS: [u8; 5] = [1, 2, 4, 8, 16];

/// Clamps the per-direction body capture/rewrite limit in MiB to `1..=16`.
pub fn clamp_max_body_mb(mb: u8) -> u8 {
    if mb == 0 {
        return DEFAULT_MAX_BODY_MB;
    }
    mb.clamp(MIN_MAX_BODY_MB, MAX_BODY_MB)
}

pub fn default_max_body_mb() -> u8 {
    DEFAULT_MAX_BODY_MB
}

pub fn is_default_max_body_mb(mb: &u8) -> bool {
    clamp_max_body_mb(*mb) == DEFAULT_MAX_BODY_MB
}

/// Converts a configured MiB ceiling (`1..=16`) into byte count (`1 MB..=16 MB`).
pub fn max_body_cap_bytes(mb: u8) -> usize {
    (usize::from(clamp_max_body_mb(mb))) * 1024 * 1024
}

#[cfg(test)]
mod mirror_url_tests {
    use super::*;

    #[test]
    fn normalize_and_resolve_update_mirror_url() {
        assert_eq!(normalize_update_mirror_url("  /  ").unwrap(), "");
        assert_eq!(
            normalize_update_mirror_url(" HTTPS://mirror.vicanso.dev/releases/ ").unwrap(),
            "https://mirror.vicanso.dev/releases"
        );
        assert_eq!(
            normalize_update_mirror_url("http://127.0.0.1:8080/mirror/").unwrap(),
            "http://127.0.0.1:8080/mirror"
        );
        assert_eq!(
            normalize_update_mirror_url("http://localhost:9000").unwrap(),
            "http://localhost:9000"
        );
        assert_eq!(
            normalize_update_mirror_url("http://[::1]:8080/").unwrap(),
            "http://[::1]:8080"
        );
        assert!(normalize_update_mirror_url("http://remote.vicanso.dev").is_err());
        assert!(normalize_update_mirror_url("https://").is_err());
        assert!(normalize_update_mirror_url("ftp://mirror.vicanso.dev").is_err());
        assert!(normalize_update_mirror_url("https://mirror.vicanso.dev?q=1").is_err());

        assert_eq!(
            resolve_update_mirror_url(Some("https://env.vicanso.dev/"), "https://cfg.vicanso.dev")
                .as_deref(),
            Some("https://env.vicanso.dev")
        );
        assert_eq!(
            resolve_update_mirror_url(
                Some("http://remote.vicanso.dev"),
                "https://cfg.vicanso.dev/"
            )
            .as_deref(),
            Some("https://cfg.vicanso.dev")
        );
    }
}
