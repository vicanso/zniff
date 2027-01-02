use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use zniff_core::config::*;

use super::io::{
    clamp_profile_history, clamp_saved_filters, clamp_saved_rules, migrate_saved_profiles_from,
    same_profile_content,
};
use super::types::{
    Config, LayoutMode, ListEllipsize, PathDisplay, SavedProfile, SavedRuleSet,
    default_list_height, default_list_width, default_sidebar_width, default_true, default_ui_zoom,
    default_window_height, default_window_width, is_default_list_height, is_default_list_width,
    is_default_sidebar_width, is_default_ui_zoom, is_default_window_height,
    is_default_window_width, is_false, is_true, normalize_folded_cards, sanitize_layout_id_pref,
    sanitize_layout_pane_sizes,
};
use crate::config_shortcuts::sanitize_shortcuts;

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct RawConfig {
    #[serde(default)]
    pub(super) listen_port: u16,
    #[serde(default)]
    pub(super) listen_all: bool,
    #[serde(default)]
    pub(super) use_system_proxy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) active_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bypass_hosts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) rules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) upstream_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) rules_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) breaks_enabled: Option<bool>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_id: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_method: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_status: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) show_protocol: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_path: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_gap: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_elapsed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) show_host: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) show_client_ip: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_size: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) show_full_url: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) path_display: Option<PathDisplay>,
    #[serde(default, skip_serializing_if = "ListEllipsize::is_default")]
    pub(super) ellipsize: ListEllipsize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) system_mono_font: bool,
    #[serde(default, skip_serializing_if = "FontPreset::is_default")]
    pub(super) font_preset: FontPreset,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) ui_font: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) mono_font: String,
    #[serde(default, skip_serializing_if = "ThemeMode::is_default")]
    pub(super) theme_mode: ThemeMode,
    #[serde(
        default = "default_ui_zoom",
        skip_serializing_if = "is_default_ui_zoom"
    )]
    pub(super) ui_zoom: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) reduce_transparency: bool,
    #[serde(default, skip_serializing_if = "LayoutMode::is_default")]
    pub(super) layout_mode: LayoutMode,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) active_layout: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) layout_pane_sizes: BTreeMap<String, BTreeMap<String, u32>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) sidebar_collapsed: bool,
    #[serde(
        default = "default_sidebar_width",
        skip_serializing_if = "is_default_sidebar_width"
    )]
    pub(super) sidebar_width: u32,
    #[serde(
        default = "default_list_width",
        skip_serializing_if = "is_default_list_width"
    )]
    pub(super) list_width: u32,
    #[serde(
        default = "default_list_height",
        skip_serializing_if = "is_default_list_height"
    )]
    pub(super) list_height: u32,
    #[serde(
        default = "default_window_width",
        skip_serializing_if = "is_default_window_width"
    )]
    pub(super) window_width: u32,
    #[serde(
        default = "default_window_height",
        skip_serializing_if = "is_default_window_height"
    )]
    pub(super) window_height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) window_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) window_y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) window_display_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) window_mode: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) show_tray: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) minimize_to_tray: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) onboarding_strip_dismissed: bool,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) default_pretty: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) default_json_tree: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) folded_cards: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) show_tunnel_failures: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) show_non_http: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) filter: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) capturing: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) column_order: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) redact_export: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) redact_strict: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) redact_fields: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) relay_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) relay_token: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) relay_accept: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) relay_view_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) web_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) proxy_auth: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) allow_hosts: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) ssl_keylog_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) update_mirror_url: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub(super) trial_started_at: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) license_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) external_ca: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) tp_capture_all: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) tp_targets: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub(super) tp_block_quic: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::reverse_proxy::ReverseProxyConfig::is_default"
    )]
    pub(super) reverse_proxy: crate::reverse_proxy::ReverseProxyConfig,
    #[serde(default, skip_serializing_if = "ProxyTimeouts::is_default")]
    pub(super) timeouts: ProxyTimeouts,
    #[serde(
        default = "default_max_body_mb",
        skip_serializing_if = "is_default_max_body_mb"
    )]
    pub(super) max_body_mb: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) shortcuts: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) saved_filters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) saved_rules: Vec<SavedRuleSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) saved_profiles: Vec<SavedProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) profile_history: Vec<SavedProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) rule_groups: Vec<RuleGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) scripts: Vec<crate::script_spec::ScriptConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) watch_rules: Vec<WatchRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) compose_history: Vec<ComposeHistoryItem>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) column_widths: HashMap<String, u32>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) column_widths_top_bottom: HashMap<String, u32>,
}

struct ResolvedSetupFields {
    active_profile: String,
    filter: String,
    bypass_hosts: String,
    rules: String,
    upstream_proxy: String,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnel_failures: bool,
}

fn infer_active_profile_name(
    raw: &RawConfig,
    saved_profiles: &[SavedProfile],
    setup: &mut ResolvedSetupFields,
) -> String {
    let has_setup_content = !setup.filter.trim().is_empty()
        || !setup.bypass_hosts.trim().is_empty()
        || !setup.rules.trim().is_empty()
        || !setup.upstream_proxy.trim().is_empty();
    if raw.active_profile.is_some() || !has_setup_content {
        return String::new();
    }
    let probe = SavedProfile {
        name: String::new(),
        filter: setup.filter.clone(),
        bypass_hosts: setup.bypass_hosts.clone(),
        rules: setup.rules.clone(),
        upstream_proxy: setup.upstream_proxy.clone(),
        rules_enabled: setup.rules_enabled,
        breaks_enabled: setup.breaks_enabled,
        show_tunnel_failures: setup.show_tunnel_failures,
    };
    if let Some(preset) = saved_profiles
        .iter()
        .find(|item| same_profile_content(item, &probe))
    {
        return preset.name.clone();
    }
    if raw.rules_enabled.is_none()
        && raw.breaks_enabled.is_none()
        && let Some(preset) = saved_profiles.iter().find(|item| {
            item.filter.trim() == setup.filter.trim()
                && item.bypass_hosts.trim() == setup.bypass_hosts.trim()
                && item.rules.trim() == setup.rules.trim()
                && item.upstream_proxy.trim() == setup.upstream_proxy.trim()
                && item.show_tunnel_failures == setup.show_tunnel_failures
        })
    {
        setup.rules_enabled = preset.rules_enabled;
        setup.breaks_enabled = preset.breaks_enabled;
        return preset.name.clone();
    }
    String::new()
}

fn resolve_setup_fields(raw: &RawConfig, saved_profiles: &[SavedProfile]) -> ResolvedSetupFields {
    let explicit_active = raw
        .active_profile
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());

    if let Some(preset) = explicit_active.and_then(|name| {
        saved_profiles
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(name))
    }) {
        return ResolvedSetupFields {
            active_profile: preset.name.clone(),
            filter: raw.filter.clone().unwrap_or_else(|| preset.filter.clone()),
            bypass_hosts: raw
                .bypass_hosts
                .clone()
                .unwrap_or_else(|| preset.bypass_hosts.clone()),
            rules: raw.rules.clone().unwrap_or_else(|| preset.rules.clone()),
            upstream_proxy: raw
                .upstream_proxy
                .clone()
                .unwrap_or_else(|| preset.upstream_proxy.clone()),
            rules_enabled: raw.rules_enabled.unwrap_or(preset.rules_enabled),
            breaks_enabled: raw.breaks_enabled.unwrap_or(preset.breaks_enabled),
            show_tunnel_failures: raw
                .show_tunnel_failures
                .unwrap_or(preset.show_tunnel_failures),
        };
    }

    let mut setup = ResolvedSetupFields {
        active_profile: String::new(),
        filter: raw.filter.clone().unwrap_or_default(),
        bypass_hosts: raw.bypass_hosts.clone().unwrap_or_default(),
        rules: raw.rules.clone().unwrap_or_default(),
        upstream_proxy: raw.upstream_proxy.clone().unwrap_or_default(),
        rules_enabled: raw.rules_enabled.unwrap_or(true),
        breaks_enabled: raw.breaks_enabled.unwrap_or(true),
        show_tunnel_failures: raw.show_tunnel_failures.unwrap_or(false),
    };
    setup.active_profile = infer_active_profile_name(raw, saved_profiles, &mut setup);
    setup
}

struct SerializedSetupFields {
    active_profile: Option<String>,
    filter: Option<String>,
    bypass_hosts: Option<String>,
    rules: Option<String>,
    upstream_proxy: Option<String>,
    rules_enabled: Option<bool>,
    breaks_enabled: Option<bool>,
    show_tunnel_failures: Option<bool>,
}

fn serialize_setup_fields(config: &Config) -> SerializedSetupFields {
    let active_name = config.active_profile.trim();
    let matched = (!active_name.is_empty())
        .then(|| {
            config
                .saved_profiles
                .iter()
                .find(|item| item.name.eq_ignore_ascii_case(active_name))
        })
        .flatten();

    if let Some(preset) = matched {
        return SerializedSetupFields {
            active_profile: Some(preset.name.clone()),
            filter: (config.filter.trim() != preset.filter.trim()).then(|| config.filter.clone()),
            bypass_hosts: (config.bypass_hosts.trim() != preset.bypass_hosts.trim())
                .then(|| config.bypass_hosts.clone()),
            rules: (config.rules.trim() != preset.rules.trim()).then(|| config.rules.clone()),
            upstream_proxy: (config.upstream_proxy.trim() != preset.upstream_proxy.trim())
                .then(|| config.upstream_proxy.clone()),
            rules_enabled: (config.rules_enabled != preset.rules_enabled)
                .then_some(config.rules_enabled),
            breaks_enabled: (config.breaks_enabled != preset.breaks_enabled)
                .then_some(config.breaks_enabled),
            show_tunnel_failures: (config.show_tunnel_failures != preset.show_tunnel_failures)
                .then_some(config.show_tunnel_failures),
        };
    }

    SerializedSetupFields {
        active_profile: None,
        filter: (!config.filter.is_empty()).then(|| config.filter.clone()),
        bypass_hosts: (!config.bypass_hosts.is_empty()).then(|| config.bypass_hosts.clone()),
        rules: (!config.rules.is_empty()).then(|| config.rules.clone()),
        upstream_proxy: (!config.upstream_proxy.is_empty()).then(|| config.upstream_proxy.clone()),
        rules_enabled: (!config.rules_enabled).then_some(false),
        breaks_enabled: (!config.breaks_enabled).then_some(false),
        show_tunnel_failures: config.show_tunnel_failures.then_some(true),
    }
}

impl From<RawConfig> for Config {
    fn from(raw: RawConfig) -> Self {
        let mut saved_filters = raw.saved_filters.clone();
        let mut saved_rules = raw.saved_rules.clone();
        let mut saved_profiles = raw.saved_profiles.clone();
        let mut profile_history = raw.profile_history.clone();
        let rule_groups = sanitize_rule_groups(raw.rule_groups.clone());
        let scripts = crate::script_spec::sanitize_scripts(raw.scripts.clone());
        let watch_rules = sanitize_watch_rules(raw.watch_rules.clone());
        let compose_history = sanitize_compose_history(raw.compose_history.clone());
        clamp_saved_filters(&mut saved_filters);
        clamp_saved_rules(&mut saved_rules);
        migrate_saved_profiles_from(&saved_filters, &saved_rules, &mut saved_profiles);
        clamp_profile_history(&mut profile_history);

        let setup = resolve_setup_fields(&raw, &saved_profiles);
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
            active_profile: setup.active_profile,
            bypass_hosts: setup.bypass_hosts,
            rules: setup.rules,
            upstream_proxy: setup.upstream_proxy,
            rules_enabled: setup.rules_enabled,
            breaks_enabled: setup.breaks_enabled,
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
            show_tunnel_failures: setup.show_tunnel_failures,
            show_non_http: raw.show_non_http,
            filter: setup.filter,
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
            ssl_keylog_path: raw.ssl_keylog_path,
            update_mirror_url: normalize_update_mirror_url(&raw.update_mirror_url)
                .unwrap_or_default(),
            trial_started_at: raw.trial_started_at,
            license_key: raw.license_key.trim().to_string(),
            external_ca: normalize_external_ca(raw.external_ca.as_deref().unwrap_or("")),
            tp_capture_all: raw.tp_capture_all,
            tp_targets: raw.tp_targets,
            tp_block_quic: raw.tp_block_quic,
            reverse_proxy: raw.reverse_proxy.sanitized(),
            timeouts: raw.timeouts.sanitized(),
            max_body_mb: clamp_max_body_mb(raw.max_body_mb),
            shortcuts: sanitize_shortcuts(raw.shortcuts),
        }
    }
}

impl From<Config> for RawConfig {
    fn from(config: Config) -> Self {
        let setup = serialize_setup_fields(&config);

        Self {
            listen_port: config.listen_port,
            listen_all: config.listen_all,
            use_system_proxy: config.use_system_proxy,
            language: config.language,
            active_profile: setup.active_profile,
            bypass_hosts: setup.bypass_hosts,
            rules: setup.rules,
            upstream_proxy: setup.upstream_proxy,
            rules_enabled: setup.rules_enabled,
            breaks_enabled: setup.breaks_enabled,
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
            sidebar_width: super::types::clamp_sidebar_width(config.sidebar_width),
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
            show_tunnel_failures: setup.show_tunnel_failures,
            show_non_http: config.show_non_http,
            filter: setup.filter,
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
            ssl_keylog_path: config.ssl_keylog_path,
            update_mirror_url: normalize_update_mirror_url(&config.update_mirror_url)
                .unwrap_or_default(),
            trial_started_at: config.trial_started_at,
            license_key: config.license_key.trim().to_string(),
            external_ca: {
                let norm = normalize_external_ca(&config.external_ca);
                (!norm.is_empty()).then_some(norm)
            },
            tp_capture_all: config.tp_capture_all,
            tp_targets: config.tp_targets,
            tp_block_quic: config.tp_block_quic,
            reverse_proxy: config.reverse_proxy.sanitized(),
            timeouts: config.timeouts.sanitized(),
            max_body_mb: clamp_max_body_mb(config.max_body_mb),
            shortcuts: sanitize_shortcuts(config.shortcuts),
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
