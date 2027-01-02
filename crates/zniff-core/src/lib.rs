//! Core proxy engine, CA/PKI helpers, capture ring log, session store, rules, and presenters.
//!
//! Shared across desktop, headless CLI/`--web`, `wasm32` web console, and future mobile targets,
//! with zero UI (`nsh-*`), QuickJS (`rquickjs`), or desktop-OS-specific dependencies.

pub mod allow_hosts;
#[cfg(not(target_arch = "wasm32"))]
pub mod bypass;
#[cfg(not(target_arch = "wasm32"))]
pub mod ca;
#[cfg(not(target_arch = "wasm32"))]
pub mod client_hello;
pub mod clock;
pub mod config;
pub mod copy_formats;
#[cfg(not(target_arch = "wasm32"))]
pub mod decompress;
#[cfg(not(target_arch = "wasm32"))]
pub mod direct_tcp;
#[cfg(not(target_arch = "wasm32"))]
pub mod external_ca;
pub mod graphql_inspect;
pub mod grpc;
pub mod har;
pub mod har_replay;
pub mod i18n;
pub mod json_diff;
pub mod lan_addrs;
pub mod license;
pub mod llm_stream;
pub mod multipart_build;
pub mod pcap;
pub mod present;
#[cfg(not(target_arch = "wasm32"))]
pub mod proto_schema;
#[cfg(not(target_arch = "wasm32"))]
pub mod proxy;
pub mod redact;
pub mod reverse_proxy;
#[cfg(not(target_arch = "wasm32"))]
pub mod ring_log;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ring_log_tests;
pub mod rule_templates;
pub mod rule_vars;
pub mod rules;
pub mod rules_cond;
pub mod rules_portable;
pub mod sample_har;
pub mod session;
pub mod tls_keylog;
#[cfg(not(target_arch = "wasm32"))]
pub mod tls_provider;
pub mod ws;

#[doc(hidden)]
#[inline]
pub const fn is_test_isolation() -> bool {
    cfg!(any(test, feature = "test-isolation"))
}

/// Windows `CreateProcessW` flag (`CREATE_NO_WINDOW`) suppressing console window flash.
#[cfg(not(target_arch = "wasm32"))]
pub const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Creates a `std::process::Command` configured to run without flashing a
/// console window on Windows (`CREATE_NO_WINDOW`).
#[cfg(not(target_arch = "wasm32"))]
pub fn background_command<S: AsRef<std::ffi::OsStr>>(program: S) -> std::process::Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(WINDOWS_CREATE_NO_WINDOW);
    }
    cmd
}
