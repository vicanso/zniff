//! Cross-platform iOS / Android NSH UI shell reusing `zniff-ui` and `zniff-core`.

pub mod android_ca_guide_sheet;
pub mod app_filter_sheet;
pub mod ca_manager;
pub mod ca_onboarding;
pub mod capture_tab;
pub mod capture_toolbar;
mod detail_body_mobile;
pub mod detail_page;
pub mod detail_panels;
pub mod filter_sheet;
pub mod flow_row;
pub mod header_actions;
pub mod host_bridge;
pub mod mobile_prefs;
pub mod pin_pair_sheet;
pub mod preview;
mod quick_rule_panels;
pub mod quick_rule_sheet;
mod quick_rule_syntax;
pub mod replay;
pub mod replay_modal;
pub mod rule_group_sheet;
pub mod rules_tab;
pub mod session_store;
pub mod settings_ca;
pub mod settings_p12;
pub mod settings_pro;
pub mod settings_tab;
pub mod shell;
pub mod state;
pub mod state_app_filter;
mod state_detail;
mod state_flow_actions;
mod state_onboarding;
pub mod state_pro;
pub mod state_quick_rule;
mod state_timers;
pub mod state_tls_bypass;
pub mod sync_client;
pub mod sync_tab;
pub mod tls_bypass_sheet;
pub mod toast_host;
pub mod ui_helpers;
pub mod vpn_disclosure_sheet;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_android_ca;
#[cfg(test)]
mod tests_app_filter;
#[cfg(test)]
mod tests_bridge_guidance;
#[cfg(test)]
mod tests_ca_onboarding;
#[cfg(test)]
mod tests_detail_upgrades;
#[cfg(test)]
mod tests_engine_controls;
#[cfg(test)]
mod tests_flow_actions;
#[cfg(test)]
mod tests_har_export;
#[cfg(test)]
mod tests_harness;
#[cfg(test)]
mod tests_onboarding;
#[cfg(test)]
mod tests_perf;
#[cfg(test)]
mod tests_prefs;
#[cfg(test)]
mod tests_pro_billing;
#[cfg(test)]
mod tests_quick_rule;
#[cfg(test)]
mod tests_replay_ui;
#[cfg(test)]
mod tests_sample_har;
#[cfg(test)]
mod tests_sync_contract;
#[cfg(test)]
mod tests_tls_bypass;
#[cfg(test)]
mod tests_ui;
#[cfg(test)]
mod tests_ui_polish;

use std::path::PathBuf;
use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::ca::data_dir;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::provide_appearance_prefs;
use zniff_ui::code_highlight::ensure_highlighters_registered;
use zniff_ui::filter_autocomplete::FilterSuggestionsCatalog;
use zniff_ui::font::provide_mono_font;
use zniff_ui::kit::{Density, provide_density};

use crate::host_bridge::{HostBridge, NshHostBridge};
use crate::shell::mobile_root_shell;
use crate::state::MobileAppState;

/// Resolves active mobile distribution channel (`"play"`, `"github"`, or `"ios"`).
pub fn default_distribution_channel() -> String {
    if let Ok(ch) = std::env::var("ZNIFF_DISTRIBUTION_CHANNEL") {
        let norm = ch.trim().to_ascii_lowercase();
        if matches!(norm.as_str(), "play" | "github" | "ios") {
            return norm;
        }
    }
    if matches!(try_os(), Some(nsh_core::platform::Os::Ios)) {
        "ios".to_string()
    } else {
        "github".to_string()
    }
}

/// Root component configuration passed by iOS/Android hosts or headless test harnesses.
#[derive(Clone)]
pub struct MobileLaunchConfig {
    pub ring_dir: PathBuf,
    pub ca_dir: PathBuf,
    pub lang: Option<Lang>,
    pub theme_mode: ThemeMode,
    pub host: Arc<dyn HostBridge>,
    pub app_filter_supported: Option<bool>,
    pub distribution_channel: Option<String>,
    pub license_pubkey: Option<[u8; 32]>,
    pub commercial_enabled: bool,
}

impl Default for MobileLaunchConfig {
    fn default() -> Self {
        let base = data_dir();
        Self {
            ring_dir: base.join("ring"),
            ca_dir: base,
            lang: None,
            theme_mode: ThemeMode::System,
            host: NshHostBridge::new(),
            app_filter_supported: None,
            distribution_channel: None,
            license_pubkey: None,
            commercial_enabled: zniff_core::license::is_commercial_build(),
        }
    }
}

/// Registers every NSH component family required by `zniff-mobile` (`zniff-ui` + `nsh_base`;
/// `TabBar` is already provided by `nsh_core::runtime::registries()`).
pub fn register_components(registry: &mut Registry) {
    registry.register::<MobileApp>();
    nsh_base::parts::core(registry);
    nsh_base::parts::menu(registry);
    nsh_base::parts::overlays(registry);
    nsh_base::parts::editor(registry);
    registry
        .register::<nsh_base::TextView>()
        .module::<nsh_base::TextView>();
    nsh_base::parts::tree(registry);
    nsh_base::parts::fields(registry);
    nsh_base::parts::toast(registry);
    registry.register::<nsh_base::SplitView>();
}

/// Builds the full mobile/tablet UI root tree with shared [`MobileLaunchConfig`] providers.
pub fn mount_mobile_app_with(cfg: MobileLaunchConfig) -> impl IntoElement {
    ensure_highlighters_registered();
    provide_density(Some(Density::Touch));
    let prefs =
        mobile_prefs::load_mobile_prefs_with_commercial(&cfg.ca_dir, cfg.commercial_enabled);
    let langs = signal(cfg.lang.or_else(|| prefs.parsed_lang()));
    provide_context(langs);
    provide_mono_font(false);
    let initial_theme = if cfg.theme_mode != ThemeMode::System {
        cfg.theme_mode
    } else {
        prefs.theme_mode
    };
    let appearance =
        provide_appearance_prefs(initial_theme, prefs.ui_zoom, prefs.reduce_transparency);
    let filter_catalog = signal(FilterSuggestionsCatalog::default());
    provide_context(filter_catalog);

    let state = MobileAppState::new_with_prefs(
        cfg.ring_dir,
        cfg.ca_dir,
        cfg.host,
        langs,
        appearance,
        filter_catalog,
        prefs,
    );
    state.pro.commercial_enabled.set(cfg.commercial_enabled);
    if let Some(ch) = cfg.distribution_channel {
        let norm = ch.trim().to_ascii_lowercase();
        if matches!(norm.as_str(), "play" | "github" | "ios") {
            state.pro.distribution_channel.set(norm);
        }
    }
    if let Some(pubkey) = cfg.license_pubkey {
        state.set_license_pubkey(pubkey);
    } else {
        state.recompute_license_summary();
    }
    if let Some(supported) = cfg.app_filter_supported {
        state.app_filter.supported.set(supported);
        state.ca_guide.supported.set(supported);
    }
    provide_context(state.clone());
    state.sync_app_filter_on_init();
    if cfg.commercial_enabled && (state.is_play_channel() || !cfg!(test)) {
        state.sync_billing_on_init();
    }

    let event_state = state.clone();
    NshHostBridge::subscribe_events(move |ev| {
        event_state.apply_host_event(ev);
    });

    mobile_root_shell(state)
}

/// Top-level NSH component entry point for iOS and Android shells.
#[component]
pub fn MobileApp() -> impl IntoElement {
    let mut cfg = use_context::<MobileLaunchConfig>().unwrap_or_default();
    if let Some(params) = use_context::<nsh_core::JsonValue>()
        && let Some(flag) = params.get("commercial_enabled").and_then(|v| v.as_bool())
    {
        cfg.commercial_enabled = flag;
    }
    mount_mobile_app_with(cfg)
}

/// Interactive preview root for Mac Catalyst (`nsh run --target catalyst`) and UI E2E tests.
#[component]
pub fn PreviewMobileApp() -> impl IntoElement {
    preview::mount_preview_mobile_app()
}

/// Exposes mobile root components to NSH CLI runners (`nsh run` / `nsh test`).
#[native_module("zniff-mobile/native")]
fn native(registry: &mut Registry) {
    registry.register::<MobileApp>();
    registry.register::<PreviewMobileApp>();
}
