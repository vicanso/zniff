//! Wall clock for code that also runs in the browser.
//!
//! On `wasm32-unknown-unknown`, `SystemTime::now`, `SystemTime::elapsed`, and
//! `Instant::now` panic (`time not implemented on this platform`). Hosts on
//! `wasm32` register `Date.now()` milliseconds via [`set_wasm_unix_ms`].

use std::time::{Duration, SystemTime};

#[cfg(target_arch = "wasm32")]
static WASM_UNIX_MS: std::sync::OnceLock<fn() -> f64> = std::sync::OnceLock::new();

/// Registers the wall-clock millisecond provider used on `wasm32-unknown-unknown`.
#[cfg(target_arch = "wasm32")]
pub fn set_wasm_unix_ms(provider: fn() -> f64) {
    let _ = WASM_UNIX_MS.set(provider);
}

/// Current wall time. On native this is `SystemTime::now`.
pub fn now() -> SystemTime {
    #[cfg(not(target_arch = "wasm32"))]
    {
        SystemTime::now()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let ms = WASM_UNIX_MS.get().map_or(0.0, |provider| provider());
        let ms = if ms.is_finite() && ms > 0.0 {
            ms as u64
        } else {
            0
        };
        SystemTime::UNIX_EPOCH + Duration::from_millis(ms)
    }
}

/// Time since `at`. On native this matches `at.elapsed().unwrap_or_default()`.
pub fn elapsed(at: SystemTime) -> Duration {
    now().duration_since(at).unwrap_or_default()
}
