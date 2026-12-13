//! Panic-safe C-ABI exports matching `include/zniff_tun.h` for iOS `NEPacketTunnelProvider` & C hosts.

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use crate::TunEngine;
use crate::config::TunStats;
use crate::stack::PacketCallbackFn;

pub const ZNIFF_TUN_EMPTY: i32 = 1;
pub const ZNIFF_TUN_OK: i32 = 0;
pub const ZNIFF_TUN_ERR_NULL: i32 = -1;
pub const ZNIFF_TUN_ERR_UTF8: i32 = -2;
pub const ZNIFF_TUN_ERR_BUFFER_TOO_SMALL: i32 = -3;
pub const ZNIFF_TUN_ERR_INVALID: i32 = -4;
pub const ZNIFF_TUN_ERR_RUNTIME: i32 = -5;
pub const ZNIFF_TUN_ERR_PANIC: i32 = -6;

/// Opaque FFI handle owning a [`TunEngine`].
pub struct ZniffTunHandle {
    engine: TunEngine,
}

thread_local! {
    static LAST_FFI_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn set_last_error(msg: impl Into<String>) {
    let text = msg.into();
    LAST_FFI_ERROR.with(|slot| {
        *slot.borrow_mut() = text;
    });
}

fn read_c_str<'a>(ptr: *const c_char) -> Result<&'a str, i32> {
    if ptr.is_null() {
        set_last_error("null string pointer");
        return Err(ZNIFF_TUN_ERR_NULL);
    }
    // SAFETY: Non-null C string pointer provided by caller.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().map_err(|err| {
        set_last_error(format!("invalid UTF-8: {err}"));
        ZNIFF_TUN_ERR_UTF8
    })
}

fn borrow_handle<'a>(handle: *mut ZniffTunHandle) -> Result<&'a TunEngine, i32> {
    if handle.is_null() {
        set_last_error("null ZniffTunHandle");
        return Err(ZNIFF_TUN_ERR_NULL);
    }
    // SAFETY: Handle was returned by zniff_tun_create and not yet destroyed.
    Ok(unsafe { &(*handle).engine })
}

fn guard_ffi(f: impl FnOnce() -> i32) -> i32 {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(code) => code,
        Err(_) => {
            set_last_error("panic across zniff-tun FFI boundary");
            ZNIFF_TUN_ERR_PANIC
        }
    }
}

/// Creates a new [`ZniffTunHandle`] from a JSON-encoded [`crate::TunConfig`].
///
/// # Safety
/// `config_json` must be a valid NUL-terminated UTF-8 C string (or NULL, which returns NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_create(config_json: *const c_char) -> *mut ZniffTunHandle {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let json = match read_c_str(config_json) {
            Ok(s) => s,
            Err(_) => return ptr::null_mut(),
        };
        let cfg = match serde_json::from_str(json) {
            Ok(cfg) => cfg,
            Err(err) => {
                set_last_error(format!("invalid TunConfig JSON: {err}"));
                return ptr::null_mut();
            }
        };
        match TunEngine::new(cfg) {
            Ok(engine) => {
                set_last_error("");
                Box::into_raw(Box::new(ZniffTunHandle { engine }))
            }
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ptr::null_mut()
            }
        }
    }));
    res.unwrap_or_else(|_| {
        set_last_error("panic in zniff_tun_create");
        ptr::null_mut()
    })
}

/// Copies the last thread-local FFI error message into `out_buf`.
///
/// # Safety
/// `out_buf` must point to at least `out_cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_last_error(out_buf: *mut c_char, out_cap: usize) -> i32 {
    guard_ffi(|| {
        if out_buf.is_null() || out_cap == 0 {
            return ZNIFF_TUN_ERR_NULL;
        }
        LAST_FFI_ERROR.with(|slot| {
            let msg = slot.borrow();
            let bytes = msg.as_bytes();
            let copy_len = bytes.len().min(out_cap.saturating_sub(1));
            // SAFETY: Caller guaranteed `out_buf` has `out_cap` writable bytes.
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf.cast::<u8>(), copy_len);
                *out_buf.add(copy_len) = 0;
            }
            copy_len as i32
        })
    })
}

/// Registers or clears (`cb == None`) the synchronous outbound L3 IP packet callback.
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create`. `ctx` and `cb` must remain valid until cleared or `zniff_tun_stop`/`zniff_tun_destroy`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_set_packet_callback(
    handle: *mut ZniffTunHandle,
    cb: Option<PacketCallbackFn>,
    ctx: *mut c_void,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        engine.set_packet_callback(cb, ctx);
        ZNIFF_TUN_OK
    })
}

/// Starts the internal Tokio runtime and `smoltcp` packet loop.
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_start(handle: *mut ZniffTunHandle) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        match engine.start() {
            Ok(()) => ZNIFF_TUN_OK,
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ZNIFF_TUN_ERR_RUNTIME
            }
        }
    })
}

/// Starts the engine attached to a Unix TUN file descriptor.
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create` and `tun_fd` must be a valid open file descriptor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_start_fd(
    handle: *mut ZniffTunHandle,
    tun_fd: c_int,
    take_ownership: bool,
    has_pi_header: bool,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        #[cfg(unix)]
        {
            match engine.start_fd(tun_fd, take_ownership, has_pi_header) {
                Ok(()) => ZNIFF_TUN_OK,
                Err(err) => {
                    set_last_error(format!("{err:#}"));
                    ZNIFF_TUN_ERR_RUNTIME
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (engine, tun_fd, take_ownership, has_pi_header);
            set_last_error("start_fd is only supported on Unix platforms");
            ZNIFF_TUN_ERR_INVALID
        }
    })
}

/// Stops the packet loop and joins owned worker threads.
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_stop(handle: *mut ZniffTunHandle) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        engine.stop();
        ZNIFF_TUN_OK
    })
}

/// Pushes one raw L3 IP packet into the engine.
///
/// # Safety
/// `handle` must be live; when `len > 0`, `data` must point to at least `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_push_packet(
    handle: *mut ZniffTunHandle,
    data: *const u8,
    len: usize,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        if data.is_null() && len > 0 {
            set_last_error("null packet buffer");
            return ZNIFF_TUN_ERR_NULL;
        }
        let slice = if len == 0 {
            &[][..]
        } else {
            // SAFETY: Caller supplied valid `data` pointer of `len` bytes.
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        match engine.push_packet(slice) {
            Ok(()) => ZNIFF_TUN_OK,
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ZNIFF_TUN_ERR_RUNTIME
            }
        }
    })
}

/// Pops one outbound L3 IP packet when no callback is registered.
///
/// # Safety
/// `handle` and `out_len` must be valid; `out_buf` must point to at least `out_cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_pop_packet(
    handle: *mut ZniffTunHandle,
    out_buf: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        if out_len.is_null() {
            set_last_error("null out_len pointer");
            return ZNIFF_TUN_ERR_NULL;
        }
        let Some(pkt) = engine.peek_pop_packet_or_copy(out_buf, out_cap, out_len) else {
            // SAFETY: Non-null `out_len` checked above.
            unsafe { *out_len = 0 };
            return ZNIFF_TUN_EMPTY;
        };
        pkt
    })
}

/// Hot-reloads declarative rules, rule groups, bypass, or allow-hosts.
///
/// # Safety
/// `handle` must be live and `rules_payload` must be a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_reload_rules(
    handle: *mut ZniffTunHandle,
    rules_payload: *const c_char,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        let payload = match read_c_str(rules_payload) {
            Ok(s) => s,
            Err(code) => return code,
        };
        match engine.reload_rules(payload) {
            Ok(()) => ZNIFF_TUN_OK,
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ZNIFF_TUN_ERR_INVALID
            }
        }
    })
}

/// Switches routing mode at runtime from a JSON `CaptureMode` payload.
///
/// # Safety
/// `handle` must be live and `mode_json` must be a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_set_mode(
    handle: *mut ZniffTunHandle,
    mode_json: *const c_char,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        let json = match read_c_str(mode_json) {
            Ok(s) => s,
            Err(code) => return code,
        };
        match engine.set_mode_json(json) {
            Ok(()) => ZNIFF_TUN_OK,
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ZNIFF_TUN_ERR_INVALID
            }
        }
    })
}

/// Clears captured flows by advancing the cross-process ring log epoch.
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_clear_ring(handle: *mut ZniffTunHandle) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        match engine.clear_ring() {
            Ok(()) => ZNIFF_TUN_OK,
            Err(err) => {
                set_last_error(format!("{err:#}"));
                ZNIFF_TUN_ERR_RUNTIME
            }
        }
    })
}

/// Reports extension available memory (`UINT64_MAX` if unknown) and RSS (`0` if unknown).
///
/// # Safety
/// `handle` must be a live pointer from `zniff_tun_create`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_report_memory(
    handle: *mut ZniffTunHandle,
    available_bytes: u64,
    rss_bytes: u64,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        let avail = (available_bytes != u64::MAX).then_some(available_bytes);
        let rss = (rss_bytes > 0).then_some(rss_bytes);
        i32::from(engine.report_memory_pressure_opt(avail, rss))
    })
}

/// Populates `out_stats` with current runtime counters.
///
/// # Safety
/// `handle` and `out_stats` must be valid non-null pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_stats(
    handle: *mut ZniffTunHandle,
    out_stats: *mut TunStats,
) -> i32 {
    guard_ffi(|| {
        let engine = match borrow_handle(handle) {
            Ok(e) => e,
            Err(code) => return code,
        };
        if out_stats.is_null() {
            set_last_error("null out_stats pointer");
            return ZNIFF_TUN_ERR_NULL;
        }
        let snap = engine.stats();
        // SAFETY: Caller supplied valid non-null `out_stats`.
        unsafe { *out_stats = snap };
        ZNIFF_TUN_OK
    })
}

/// Stops and destroys `handle`. Safe to pass NULL.
///
/// # Safety
/// `handle` must be NULL or a pointer previously returned by `zniff_tun_create` and not yet destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zniff_tun_destroy(handle: *mut ZniffTunHandle) {
    if handle.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Handle came from Box::into_raw in zniff_tun_create and is destroyed once.
        let boxed = unsafe { Box::from_raw(handle) };
        boxed.engine.stop();
    }));
}
