//! zniff: a desktop HTTP(S) capture app. The window is an nsh Rust view.
//! The proxy runs on its own tokio runtime in this process.

#![allow(clippy::too_many_arguments)]
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

mod ai_context;
pub use zniff_core::allow_hosts;
mod android_guide;
#[cfg(not(target_arch = "wasm32"))]
pub use zniff_core::bypass;
#[cfg(not(target_arch = "wasm32"))]
pub use zniff_core::ca;
#[cfg(target_arch = "wasm32")]
#[path = "ca_web.rs"]
mod ca;
#[cfg(not(target_arch = "wasm32"))]
mod cli;
#[cfg(not(target_arch = "wasm32"))]
pub use zniff_core::client_hello;
pub use zniff_core::clock;
mod collections;
mod config;
mod config_shortcuts;
pub use zniff_core::copy_formats;
#[cfg(not(target_arch = "wasm32"))]
pub use zniff_core::decompress;
#[cfg(not(target_arch = "wasm32"))]
mod desktop_hub;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod desktop_hub_tests;
#[cfg(not(target_arch = "wasm32"))]
mod desktop_routes;
mod diagnostics;
#[cfg_attr(
    not(any(feature = "desktop", target_arch = "wasm32")),
    allow(dead_code)
)]
mod docker_connect;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub use zniff_core::external_ca;
pub use zniff_core::graphql_inspect;
pub use zniff_core::har;
#[cfg(not(target_arch = "wasm32"))]
mod hook_bridge;
#[cfg(not(target_arch = "wasm32"))]
mod hook_codec;
#[cfg(not(target_arch = "wasm32"))]
mod hook_codec_crypto;
#[cfg(not(target_arch = "wasm32"))]
mod hook_crypto;
#[cfg(not(target_arch = "wasm32"))]
mod hook_crypto_algs;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod hook_e2e_tests;
#[cfg(not(target_arch = "wasm32"))]
mod hook_params;
mod hook_view_spec;
pub use zniff_core::i18n;
pub use zniff_core::json_diff;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod icon;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod import_charles;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod import_whistle;
mod inline_mock_io;
#[cfg(not(target_arch = "wasm32"))]
mod ios_guide;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod jvm_trust;
mod lan_addrs;
pub use zniff_core::license;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod launcher;
#[cfg(not(target_arch = "wasm32"))]
mod layout_jsx;
#[cfg(not(target_arch = "wasm32"))]
mod layout_runtime;
mod layout_spec;
#[cfg(not(target_arch = "wasm32"))]
mod layout_tsx;
pub use zniff_core::llm_stream;
pub use zniff_core::multipart_build;
pub use zniff_core::pcap;
pub use zniff_core::tls_keylog;
#[cfg(not(target_arch = "wasm32"))]
mod local_proc;
#[cfg(not(target_arch = "wasm32"))]
mod mcp;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_resources;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_tools;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_mdns;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_mdns_wire;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_sync;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_sync_bridge;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_sync_flows;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_sync_rules;
#[cfg(not(target_arch = "wasm32"))]
mod mobile_sync_store;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod mobile_sync_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
mod mock_gen;
mod openapi;
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub mod perf_bench;
mod present;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub use zniff_core::proto_schema;
#[cfg(not(target_arch = "wasm32"))]
mod proxy;
#[cfg(target_arch = "wasm32")]
#[path = "hub_web/mod.rs"]
mod proxy;
pub use zniff_core::redact;
#[cfg(not(target_arch = "wasm32"))]
mod relay;
pub use zniff_core::reverse_proxy;
#[cfg(not(target_arch = "wasm32"))]
pub use zniff_core::ring_log;
pub use zniff_core::rule_vars;
pub use zniff_core::rules;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod sample_har;
#[cfg(not(target_arch = "wasm32"))]
mod script_action;
#[cfg(not(target_arch = "wasm32"))]
mod script_dts;
#[cfg(not(target_arch = "wasm32"))]
mod script_inspect;
#[cfg(not(target_arch = "wasm32"))]
mod script_runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod script_sdk_tests;
mod script_spec;
#[cfg(not(target_arch = "wasm32"))]
mod script_store;
#[cfg(not(target_arch = "wasm32"))]
mod script_worker;
pub use zniff_core::session;
#[cfg(not(target_arch = "wasm32"))]
mod share;
mod startup_metrics;
#[cfg(not(target_arch = "wasm32"))]
mod sysproxy;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod transparent_proxy;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(test, all(target_os = "linux", feature = "desktop"))
))]
mod transparent_proxy_linux;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(test, all(target_os = "windows", feature = "desktop"))
))]
mod transparent_proxy_windows;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod ui;
#[cfg(not(target_arch = "wasm32"))]
mod updater;
mod watch;
#[cfg(not(target_arch = "wasm32"))]
mod web;
#[cfg(not(target_arch = "wasm32"))]
mod web_mobile_sync;
#[cfg(not(target_arch = "wasm32"))]
mod web_reverse_api;
#[cfg(not(target_arch = "wasm32"))]
mod web_scripts_api;
#[cfg(not(target_arch = "wasm32"))]
mod webhook;
pub use zniff_core::ws;

#[cfg(not(target_arch = "wasm32"))]
pub use ca::clear_ios_simulator_proxies;
#[cfg(not(target_arch = "wasm32"))]
pub use cli::{apply_runtime_cli_flags_best_effort, maybe_run_cli_mode};
#[cfg(not(target_arch = "wasm32"))]
pub use launcher::cleanup_on_exit as cleanup_launchers;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
use nsh_core::prelude::{Registry, native_module};
#[cfg(not(target_arch = "wasm32"))]
pub use relay::shutdown_relay_push;
pub use startup_metrics::mark_process_start;
#[cfg(not(target_arch = "wasm32"))]
pub use sysproxy::restore_if_dirty;
#[cfg(not(target_arch = "wasm32"))]
pub use transparent_proxy::cleanup_on_exit as cleanup_transparent_proxy;
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use ui::apply_initial_window_options;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
pub use ui::{App, initial_window_size};

#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use zniff_core::WINDOWS_CREATE_NO_WINDOW;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use zniff_core::background_command;

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
static DESKTOP_CLEANED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs idempotent desktop-process cleanup (system proxy restore, simulator/ADB/sysext cleanup,
/// and relay shutdown). No-ops in unit tests so test runs never touch the host machine.
#[cfg(not(target_arch = "wasm32"))]
pub fn cleanup_desktop_runtime() {
    #[cfg(not(test))]
    if !DESKTOP_CLEANED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        if let Err(err) = restore_if_dirty() {
            log::error!("退出时恢复系统代理失败: {err:#}");
        }
        clear_ios_simulator_proxies();
        cleanup_launchers();
        cleanup_transparent_proxy();
        shutdown_relay_push();
        script_worker::shutdown_script_worker();
    }
}

#[cfg(all(not(target_arch = "wasm32"), unix, not(test)))]
extern "C" fn atexit_cleanup_desktop_runtime() {
    cleanup_desktop_runtime();
}

/// Initializes process-wide desktop runtime state (startup timestamp, rustls crypto provider,
/// CLI flag overrides, logger, dirty proxy recovery, panic hook, and exit handler) idempotently.
/// Safe to invoke both from `app/src/main.rs` and from `nsh package` / `nsh run` generated runners.
#[cfg(not(target_arch = "wasm32"))]
pub fn ensure_desktop_runtime_init() {
    static DESKTOP_INIT: std::sync::Once = std::sync::Once::new();
    DESKTOP_INIT.call_once(|| {
        mark_process_start();
        zniff_core::tls_provider::install_default_crypto_provider();
        #[cfg(not(test))]
        {
            apply_runtime_cli_flags_best_effort();
            let _ = env_logger::try_init();
            if let Err(err) = restore_if_dirty() {
                log::error!("启动时恢复系统代理失败: {err:#}");
            }
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if let Err(err) = restore_if_dirty() {
                    eprintln!("panic 时恢复系统代理失败: {err:#}");
                }
                clear_ios_simulator_proxies();
                cleanup_launchers();
                cleanup_transparent_proxy();
                shutdown_relay_push();
                script_worker::shutdown_script_worker();
                DESKTOP_CLEANED.store(true, std::sync::atomic::Ordering::SeqCst);
                previous(info);
            }));
            #[cfg(unix)]
            unsafe {
                libc::atexit(atexit_cleanup_desktop_runtime);
            }
        }
    });
}

/// The app's UI set (`nsh.json` `"rust"`). The web package calls this entry
/// even though `rust_app!` also sets the root.
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
#[native_module("zniff/native")]
fn native(registry: &mut Registry) {
    #[cfg(target_arch = "wasm32")]
    zniff_core::clock::set_wasm_unix_ms(nsh_core::time::unix_ms);
    registry.register::<App>();
}
