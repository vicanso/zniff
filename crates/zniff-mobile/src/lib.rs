//! Cross-platform iOS / Android NSH UI shell reusing `zniff-ui` and `zniff-core`.

pub mod ca_manager;
pub mod capture_tab;
pub mod capture_toolbar;
pub mod detail_page;
pub mod detail_panels;
pub mod filter_sheet;
pub mod flow_row;
pub mod header_actions;
pub mod host_bridge;
pub mod mobile_prefs;
pub mod pin_pair_sheet;
pub mod preview;
pub mod replay;
pub mod replay_modal;
pub mod rule_group_sheet;
pub mod rules_tab;
pub mod session_store;
pub mod settings_ca;
pub mod settings_p12;
pub mod settings_tab;
pub mod shell;
pub mod state;
pub mod sync_client;
pub mod sync_tab;
pub mod toast_host;
pub mod ui_helpers;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_harness;
#[cfg(test)]
mod tests_prefs;
#[cfg(test)]
mod tests_sync_contract;
#[cfg(test)]
mod tests_ui;
#[cfg(test)]
mod tests_ui_polish;

use std::path::PathBuf;
use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::ca::data_dir;
use zniff_core::config::ThemeMode;
use zniff_core::i18n::{Lang, lang_from_tag};
use zniff_ui::appearance::provide_appearance_prefs;
use zniff_ui::code_highlight::ensure_highlighters_registered;
use zniff_ui::filter_autocomplete::FilterSuggestionsCatalog;
use zniff_ui::font::provide_mono_font;
use zniff_ui::kit::{Density, provide_density};

use crate::host_bridge::{HostBridge, NshHostBridge};
use crate::shell::mobile_root_shell;
use crate::state::MobileAppState;

/// Root component configuration passed by iOS/Android hosts or headless test harnesses.
#[derive(Clone)]
pub struct MobileLaunchConfig {
    pub ring_dir: PathBuf,
    pub ca_dir: PathBuf,
    pub lang: Option<Lang>,
    pub theme_mode: ThemeMode,
    pub host: Arc<dyn HostBridge>,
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
    nsh_base::parts::select(registry);
    nsh_base::parts::editor(registry);
    nsh_base::parts::diff(registry);
    nsh_base::parts::text_view(registry);
    nsh_base::parts::tree(registry);
    nsh_base::parts::fields(registry);
    nsh_base::parts::toast(registry);
    nsh_base::parts::dock(registry);
}

/// Builds the full mobile/tablet UI root tree with shared [`MobileLaunchConfig`] providers.
pub fn mount_mobile_app_with(cfg: MobileLaunchConfig) -> impl IntoElement {
    ensure_highlighters_registered();
    provide_density(Some(Density::Touch));
    let prefs = mobile_prefs::load_mobile_prefs(&cfg.ca_dir);
    let detected = lang_from_tag(locale().as_str());
    let initial_lang = cfg.lang.or_else(|| prefs.parsed_lang()).unwrap_or(detected);
    let langs = signal(Some(initial_lang));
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
    provide_context(state.clone());

    let timer_state = state.clone();
    let timer_tick = set_interval(std::time::Duration::from_millis(80), move || {
        timer_state.tick_timers();
    });
    cleanup(move || timer_tick.cancel());

    let event_state = state.clone();
    NshHostBridge::subscribe_events(move |ev| {
        event_state.apply_host_event(ev);
    });

    mobile_root_shell(state)
}

/// Top-level NSH component entry point for iOS and Android shells.
#[component]
pub fn MobileApp() -> impl IntoElement {
    let cfg = use_context::<MobileLaunchConfig>().unwrap_or_default();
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
