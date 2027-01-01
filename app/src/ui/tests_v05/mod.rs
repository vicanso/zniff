//! Headless UI functional tests for v0.4.x & v0.5.x features in both Zh and En.

use super::*;

mod harness;
pub(super) use harness::*;

mod a11y_settings_and_tray;
mod compose_multipart;
mod connect_app_launcher;
mod connect_docker;
mod connect_runtime;
mod detail_and_resize;
mod feature_waves_a_to_c;
mod feature_waves_d_to_i;
mod graphql_inspector;
mod inspect_cards_and_stamps;
mod json_diff_ui;
mod layout_host_and_tsx;
mod nsh_controls_and_escape;
mod replay_har_ui;
mod row_colors;
mod rules_and_quick_add;
mod tray_reopen_and_layout_perf;
use inspect_cards_and_stamps::wait_preview_rev_gt;
mod reverse_proxy_and_selection;
mod scripts_window_and_jose;
mod session_save_restore;
mod ssl_keylog_and_pcap;
mod tunnels_and_transparent;
mod watch_actions;
mod web_pagination;
