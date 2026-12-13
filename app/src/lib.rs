//! zniff: a desktop HTTP(S) capture app. The window is an nsh Rust view.
//! The proxy runs on its own tokio runtime in this process.

#![allow(clippy::too_many_arguments)]
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

mod ai_context;
mod allow_hosts;
mod android_guide;
#[cfg(not(target_arch = "wasm32"))]
mod bypass;
#[cfg(not(target_arch = "wasm32"))]
mod ca;
#[cfg(target_arch = "wasm32")]
#[path = "ca_web.rs"]
mod ca;
#[cfg(not(target_arch = "wasm32"))]
mod cli;
#[cfg(not(target_arch = "wasm32"))]
mod client_hello;
mod clock;
mod collections;
mod config;
mod copy_formats;
#[cfg(not(target_arch = "wasm32"))]
mod decompress;
mod diagnostics;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod external_ca;
#[cfg(not(target_arch = "wasm32"))]
mod har;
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
mod i18n;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod icon;
mod import_charles;
mod import_whistle;
mod inline_mock_io;
#[cfg(not(target_arch = "wasm32"))]
mod ios_guide;
mod lan_addrs;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod launcher;
mod layout_jsx;
#[cfg(not(target_arch = "wasm32"))]
mod layout_runtime;
mod layout_spec;
mod layout_tsx;
mod llm_stream;
#[cfg(not(target_arch = "wasm32"))]
mod local_proc;
#[cfg(not(target_arch = "wasm32"))]
mod mcp;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_resources;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_tools;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod mock_gen;
mod openapi;
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub mod perf_bench;
mod present;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod proto_schema;
#[cfg(not(target_arch = "wasm32"))]
mod proxy;
#[cfg(target_arch = "wasm32")]
#[path = "hub_web.rs"]
mod proxy;
mod redact;
#[cfg(not(target_arch = "wasm32"))]
mod relay;
mod reverse_proxy;
#[cfg(not(target_arch = "wasm32"))]
mod ring_log;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ring_log_tests;
mod rule_vars;
mod rules;
mod sample_har;
#[cfg(not(target_arch = "wasm32"))]
mod script_action;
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
mod session;
#[cfg(not(target_arch = "wasm32"))]
mod share;
mod startup_metrics;
#[cfg(not(target_arch = "wasm32"))]
mod sysproxy;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod transparent_proxy;
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(all(target_os = "linux", feature = "desktop")), allow(dead_code))]
mod transparent_proxy_linux;
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
mod ui;
#[cfg(not(target_arch = "wasm32"))]
mod updater;
mod watch;
#[cfg(not(target_arch = "wasm32"))]
mod web;
#[cfg(not(target_arch = "wasm32"))]
mod web_reverse_api;
#[cfg(not(target_arch = "wasm32"))]
mod web_scripts_api;
#[cfg(not(target_arch = "wasm32"))]
mod webhook;
#[cfg(not(target_arch = "wasm32"))]
mod ws;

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

/// Windows `CreateProcessW` flag (`CREATE_NO_WINDOW`) that suppresses
/// allocating a console window when a GUI app spawns console child processes.
#[cfg(all(not(target_arch = "wasm32"), any(target_os = "windows", test)))]
pub(crate) const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Creates a `std::process::Command` configured to run without flashing a
/// console window on Windows (`CREATE_NO_WINDOW`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn background_command<S: AsRef<std::ffi::OsStr>>(program: S) -> std::process::Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(WINDOWS_CREATE_NO_WINDOW);
    }
    cmd
}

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
        let _ = rustls::crypto::ring::default_provider().install_default();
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
    registry.register::<App>();
}
