//! UI submodules for the zniff desktop and web capture console.

#[allow(unused_imports)]
pub(crate) use std::cell::{Cell, RefCell};
#[allow(unused_imports)]
pub(crate) use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
pub(crate) use std::net::{Ipv4Addr, SocketAddr};
#[allow(unused_imports)]
pub(crate) use std::rc::Rc;
#[allow(unused_imports)]
pub(crate) use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use std::time::Instant;
#[allow(unused_imports)]
pub(crate) use std::time::{Duration, SystemTime};

#[allow(unused_imports)]
pub(crate) use nsh_base::data_table::ColumnFixed;
#[allow(unused_imports)]
pub(crate) use nsh_base::{
    Anchor, ButtonElement, CheckboxEvent, DataTable, DataTableApi, DataTableCell, DataTableClasses,
    DataTableColumn, DataTableColumnMove, DataTableContextMenu, DataTableEvent,
    DataTableHeaderCell, DataTablePress, DataTableRange, DataTableRows, DataTableSelection,
    DiffLayout, Editor, EditorApi, HandleEdge, LinkEvent, LinkOpenWith, RadioEvent,
    ResizeHandleEvent, ResizeHandleState, SelectEntry, SelectEvent, SelectGroup, SelectItem,
    SelectValue, SheetEvent, ToastManager, ToastMotion, ToastOptions, ToastStackState,
    ToastTransitionStatus, Tree, TreeEntry, TreeEvent, TreeItem, button, checkbox, collapsible,
    data_table, dialog, diff_view, editor, input, link, menu, menu_item, menu_separator, popover,
    progress, radio, radio_group, resize_handle, select, sheet, switch, tab, tabs, theme, toast,
    toast_stack, toggle, toggle_group, toolbar_separator, tooltip, tree,
};
#[allow(unused_imports)]
pub(crate) use nsh_core::EllipsizeMode;
#[allow(unused_imports)]
pub(crate) use nsh_core::geometry::Axis;
#[allow(unused_imports)]
pub(crate) use nsh_core::platform::Lifecycle;
#[allow(unused_imports)]
pub(crate) use nsh_core::prelude::*;

pub(crate) use zniff_ui::context::set_clipboard;

#[allow(unused_imports)]
pub(crate) use crate::ca::Ca;
#[allow(unused_imports)]
pub(crate) use crate::i18n::{
    Lang, PrefName, Side, StatusMsg, direction_name, lang_from_tag, localize_error, parse_pref, t,
    ws_kind,
};
#[allow(unused_imports)]
pub(crate) use crate::icon::{Glyph, glyph, glyph_px};
#[allow(unused_imports)]
pub(crate) use crate::proxy::{
    BreakDecision, BreakSide, Capture, Hub, HubDesktopExt, ReplayOverride, new_desktop_hub,
};
#[allow(unused_imports)]
pub(crate) use crate::session::Direction;
#[allow(unused_imports)]
pub(crate) use crate::{
    ai_context, allow_hosts, ca, clock, collections, config, copy_formats, graphql_inspect, i18n,
    icon, import_charles, import_whistle, license, llm_stream, multipart_build, openapi, pcap,
    present, proxy, redact, rules, session, tls_keylog,
};
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use crate::{
    bypass, client_hello, decompress, external_ca, har, launcher, mcp, mock_gen, relay, share,
    sysproxy, transparent_proxy, updater, web, ws,
};

/// A desktop-only child. Native stays `parent.child(child)`. The web build
/// drops the child, so system proxy, certificates, and updates are not shown.
macro_rules! desktop_child {
    ($parent:expr, $child:expr) => {{
        #[cfg(not(target_arch = "wasm32"))]
        {
            $parent.child($child)
        }
        #[cfg(target_arch = "wasm32")]
        {
            $parent
        }
    }};
}

mod a11y;
mod about_modal;
mod access_popover;
mod action_run_modal;
mod allow_denied_summary;
mod app_icon;
mod app_runtime;
mod app_shell;
mod appearance;
mod break_bar;
mod cli_state;
mod code_highlight;
mod column_picker;
mod command_palette;
mod compose_box;
mod compose_multipart;
mod compose_state;
#[cfg(not(target_arch = "wasm32"))]
mod connect_app_launcher;
mod connect_docker_card;
mod connect_hub;
mod connect_runtime_card;
mod controls_actions;
#[cfg(not(target_arch = "wasm32"))]
mod controls_launchers;
mod controls_runtime;
mod detail_actions;
mod detail_body;
mod detail_body_search;
mod detail_diff;
mod detail_headers_msgs;
mod detail_publish;
mod detail_sticky;
mod detail_summary;
mod detail_timing;
mod error_actions;
mod facet_drawer;
mod facet_sidebar;
mod filter_autocomplete;
mod filter_diagnose;
mod filter_panel;
mod filter_tokens;
mod filtered_summary;
mod flow_cells;
mod flow_quick_rules;
mod flow_table;
mod font_settings;
mod footer_qr;
mod inline_mock;
mod json_tree;
mod kit;
mod lan_qr;
mod layout_render;
mod layout_settings;
mod layout_settings_editor;
mod list_columns;
mod llm_view;
mod machine_settings;
mod marker_modal;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_pair_qr;
mod mono_font;
mod more_menu;
mod more_menu_rows;
mod network_presets;
mod onboarding_card;
mod onboarding_checklist;
mod onboarding_strip;
mod pane_splitters;
mod preset_sync;
mod preview_cards;
mod profile_dock;
mod profile_dock_menus;
mod profile_io;
mod profile_store;
mod quick_rules;
mod redact_preview;
mod refresh_throttle;
mod reverse_settings;
mod row_projection;
mod rule_assist;
mod rule_badges;
mod rule_dry_run;
mod rule_groups;
mod rule_kind_menu;
mod rule_templates;
mod rules_panel;
mod scripts_editor;
mod scripts_list;
mod scripts_state;
#[cfg(target_arch = "wasm32")]
mod scripts_web;
mod scripts_window;
mod seq_dep_waterfall;
mod seq_panel;
mod seq_swimlane;
mod session_actions;
mod session_tabs;
mod settings_license;
mod settings_tabs;
mod settings_updates;
mod settings_window;
mod shortcut_bindings;
mod shortcuts_modal;
mod theme;
mod timeout_settings;
mod tls_failure_banner;
mod toast_overlay;
mod toolbar;
#[cfg(not(target_arch = "wasm32"))]
mod transparent_proxy_card;
mod tray;
mod watch_actions_ui;
mod watch_popover;
mod web_pagination;
mod web_poll;
mod web_poll_sync;
mod workspace_tick;

pub(crate) use self::a11y::*;
pub(crate) use self::about_modal::*;
pub(crate) use self::access_popover::*;
pub(crate) use self::action_run_modal::*;
pub(crate) use self::allow_denied_summary::*;
pub(crate) use self::app_icon::*;
pub(crate) use self::app_runtime::*;
pub use self::app_shell::App;
pub(crate) use self::appearance::*;
pub(crate) use self::break_bar::*;
#[cfg(not(target_arch = "wasm32"))]
pub use self::cli_state::apply_initial_window_options;
pub use self::cli_state::initial_window_size;
pub(crate) use self::cli_state::*;
pub(crate) use self::code_highlight::*;
pub(crate) use self::column_picker::*;
pub(crate) use self::command_palette::*;
pub(crate) use self::compose_box::*;
pub(crate) use self::compose_multipart::*;
pub(crate) use self::compose_state::*;
#[cfg(not(target_arch = "wasm32"))]
use self::connect_app_launcher::hub_app_launcher_section;
use self::connect_docker_card::hub_docker_section;
pub(crate) use self::connect_hub::*;
use self::connect_runtime_card::hub_runtime_env_section;
pub(crate) use self::controls_actions::*;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::controls_launchers::*;
pub(crate) use self::controls_runtime::*;
pub(crate) use self::detail_actions::*;
pub(crate) use self::detail_body::*;
pub(crate) use self::detail_body_search::*;
pub(crate) use self::detail_diff::*;
pub(crate) use self::detail_headers_msgs::*;
pub(crate) use self::detail_publish::*;
pub(crate) use self::detail_sticky::*;
pub(crate) use self::detail_summary::*;
pub(crate) use self::detail_timing::*;
pub(crate) use self::error_actions::*;
pub(crate) use self::facet_drawer::*;
pub(crate) use self::facet_sidebar::*;
pub(crate) use self::filter_autocomplete::*;
pub(crate) use self::filter_diagnose::*;
pub(crate) use self::filter_panel::*;
pub(crate) use self::filter_tokens::*;
pub(crate) use self::filtered_summary::*;
pub(crate) use self::flow_cells::*;
pub(crate) use self::flow_quick_rules::*;
pub(crate) use self::flow_table::*;
pub(crate) use self::font_settings::*;
pub(crate) use self::footer_qr::*;
pub(crate) use self::inline_mock::*;
pub(crate) use self::json_tree::*;
#[allow(unused_imports)]
pub(crate) use self::kit::*;
pub(crate) use self::lan_qr::*;
pub(crate) use self::layout_render::*;
pub(crate) use self::layout_settings::*;
pub(crate) use self::layout_settings_editor::*;
pub(crate) use self::list_columns::*;
pub(crate) use self::llm_view::*;
pub(crate) use self::machine_settings::*;
pub(crate) use self::marker_modal::*;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::mobile_pair_qr::*;
pub(crate) use self::mono_font::*;
pub(crate) use self::more_menu::*;
pub(crate) use self::more_menu_rows::*;
pub(crate) use self::network_presets::*;
pub(crate) use self::onboarding_card::*;
pub(crate) use self::onboarding_checklist::*;
pub(crate) use self::onboarding_strip::*;
pub(crate) use self::pane_splitters::*;
pub(crate) use self::preset_sync::*;
pub(crate) use self::preview_cards::*;
pub(crate) use self::profile_dock::*;
pub(crate) use self::profile_dock_menus::*;
pub(crate) use self::profile_io::*;
pub(crate) use self::profile_store::*;
pub(crate) use self::quick_rules::*;
pub(crate) use self::redact_preview::*;
pub(crate) use self::refresh_throttle::*;
pub(crate) use self::reverse_settings::*;
pub(crate) use self::row_projection::*;
pub(crate) use self::rule_assist::*;
pub(crate) use self::rule_badges::*;
pub(crate) use self::rule_dry_run::*;
pub(crate) use self::rule_groups::*;
pub(crate) use self::rule_kind_menu::*;
pub(crate) use self::rule_templates::*;
pub(crate) use self::rules_panel::*;
pub(crate) use self::scripts_editor::*;
pub(crate) use self::scripts_list::*;
pub(crate) use self::scripts_state::*;
pub(crate) use self::scripts_window::*;
pub(crate) use self::seq_dep_waterfall::*;
pub(crate) use self::seq_panel::*;
pub(crate) use self::seq_swimlane::*;
pub(crate) use self::session_actions::*;
pub(crate) use self::session_tabs::*;
pub(crate) use self::settings_license::*;
pub(crate) use self::settings_tabs::*;
pub(crate) use self::settings_updates::*;
pub(crate) use self::settings_window::*;
pub(crate) use self::shortcut_bindings::*;
pub(crate) use self::shortcuts_modal::*;
pub(crate) use self::theme::*;
pub(crate) use self::timeout_settings::*;
pub(crate) use self::tls_failure_banner::*;
pub(crate) use self::toast_overlay::*;
pub(crate) use self::toolbar::*;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::transparent_proxy_card::*;
#[cfg_attr(target_arch = "wasm32", allow(unused_imports))]
pub(crate) use self::tray::*;
use self::watch_actions_ui::*;
pub(crate) use self::watch_popover::*;
#[allow(unused_imports)]
pub(crate) use self::web_pagination::*;
#[allow(unused_imports)]
pub(crate) use self::web_poll::*;
pub(crate) use self::workspace_tick::install_workspace_tick;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_apple_design;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_license;
#[cfg(test)]
mod tests_nsh011;
#[cfg(test)]
mod tests_nsh012;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests_updates_polish;
#[cfg(test)]
mod tests_v05;
