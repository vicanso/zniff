use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use zniff_core::config::*;

use super::raw::RawConfig;
use crate::present::DEFAULT_PORT;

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

pub(super) const LEGACY: &[&str] = &[
    "listen-port",
    "listen-all",
    "use-system-proxy",
    "language",
    "bypass-hosts",
    "rules",
    "upstream-proxy",
];

pub(super) fn default_ui_zoom() -> u16 {
    UI_ZOOM_DEFAULT
}

pub(super) fn is_default_ui_zoom(zoom: &u16) -> bool {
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

pub(super) fn sanitize_profile(mut profile: SavedProfile) -> Option<SavedProfile> {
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
    /// Optional NSS `SSLKEYLOGFILE` destination for dumping TLS session secrets.
    /// Belongs to this machine; omitted from saved profiles.
    pub ssl_keylog_path: String,
    /// Optional custom release-mirror base URL used before falling back to GitHub Releases.
    #[serde(default)]
    pub update_mirror_url: String,
    /// Unix epoch seconds when the local 14-day Pro trial started (`0` = uninitialized).
    #[serde(default)]
    pub trial_started_at: u64,
    /// Optional offline Ed25519 `ZNIFF1...` license token.
    #[serde(default)]
    pub license_key: String,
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
    /// Per-direction max captured/rewritten body size in MiB (`1..=16`, default `1`).
    pub max_body_mb: u8,
    /// Custom keyboard shortcut overrides keyed by action ID (`""` unbinds).
    pub shortcuts: BTreeMap<String, String>,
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
            ssl_keylog_path: String::new(),
            update_mirror_url: String::new(),
            trial_started_at: 0,
            license_key: String::new(),
            external_ca: String::new(),
            tp_capture_all: false,
            tp_targets: String::new(),
            tp_block_quic: true,
            reverse_proxy: crate::reverse_proxy::ReverseProxyConfig::default(),
            timeouts: ProxyTimeouts::default(),
            max_body_mb: DEFAULT_MAX_BODY_MB,
            shortcuts: BTreeMap::new(),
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

pub(super) fn default_port() -> u16 {
    DEFAULT_PORT
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn default_list_width() -> u32 {
    LIST_WIDTH_DEFAULT
}

pub(super) fn default_sidebar_width() -> u32 {
    SIDEBAR_WIDTH_DEFAULT
}

pub(super) fn default_list_height() -> u32 {
    320
}

pub(super) fn default_window_width() -> u32 {
    WINDOW_WIDTH_DEFAULT
}

pub(super) fn default_window_height() -> u32 {
    WINDOW_HEIGHT_DEFAULT
}

pub(super) fn is_true(value: &bool) -> bool {
    *value
}

pub(super) fn is_false(value: &bool) -> bool {
    !*value
}

pub(super) fn is_default_list_width(value: &u32) -> bool {
    *value == LIST_WIDTH_DEFAULT
}

pub(super) fn is_default_sidebar_width(value: &u32) -> bool {
    *value == SIDEBAR_WIDTH_DEFAULT
}

pub(super) fn is_default_list_height(value: &u32) -> bool {
    *value == 320
}

pub(super) fn is_default_window_width(value: &u32) -> bool {
    *value == WINDOW_WIDTH_DEFAULT
}

pub(super) fn is_default_window_height(value: &u32) -> bool {
    *value == WINDOW_HEIGHT_DEFAULT
}
