//! Time, duration, byte-size, and per-flow timing breakdown formatters.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::i18n::{Lang, t};
use crate::session::Flow;

pub fn format_timing(
    started: SystemTime,
    ttfb: Option<Duration>,
    total: Option<Duration>,
    request_bytes: u64,
    response_bytes: u64,
    lang: Lang,
) -> String {
    let mut parts = vec![format_clock(started)];
    if let Some(ttfb) = ttfb {
        parts.push(format!("TTFB {}", format_duration(ttfb)));
    }
    if let Some(total) = total {
        parts.push(format!(
            "{} {}",
            t(lang, "耗时", "elapsed"),
            format_duration(total)
        ));
    } else {
        parts.push(t(lang, "进行中", "in progress").into());
    }
    parts.push(format!(
        "{} {}",
        t(lang, "请求", "request"),
        format_count(request_bytes)
    ));
    parts.push(format!(
        "{} {}",
        t(lang, "响应", "response"),
        format_count(response_bytes)
    ));
    parts.join(" · ")
}

pub fn is_slow(started: SystemTime, finished: Option<SystemTime>, now: SystemTime) -> bool {
    crate::session::is_slow(started, finished, now)
}

/// Formats a non-negative integer with ASCII thousands separators (`1545` -> `"1,545"`).
pub fn format_thousands(mut n: u64) -> String {
    if n < 1000 {
        return format_u128_suffix(n as u128, "");
    }
    let mut buf = [0u8; 28];
    let mut pos = buf.len();
    let mut group = 0u8;
    loop {
        if group == 3 {
            pos -= 1;
            buf[pos] = b',';
            group = 0;
        }
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        group += 1;
        if n == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[pos..])
        .unwrap_or_default()
        .to_owned()
}

/// Formats an exact byte count with thousands separators (`12698` -> `"12,698 B"`).
pub fn format_exact_bytes(bytes: u64) -> String {
    format!("{} B", format_thousands(bytes))
}

pub fn bytes(bytes: usize) -> String {
    format_count(bytes as u64)
}

#[inline(always)]
pub fn format_clock(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = duration.as_secs() as i64;
    let millis = duration.subsec_millis() as u16;
    let local = secs + local_offset_secs();
    let day = local.rem_euclid(86_400) as u32;
    let hour = (day / 3600) as u8;
    let minute = ((day % 3600) / 60) as u8;
    let second = (day % 60) as u8;
    let buf = [
        b'0' + hour / 10,
        b'0' + hour % 10,
        b':',
        b'0' + minute / 10,
        b'0' + minute % 10,
        b':',
        b'0' + second / 10,
        b'0' + second % 10,
        b'.',
        b'0' + (millis / 100) as u8,
        b'0' + ((millis / 10) % 10) as u8,
        b'0' + (millis % 10) as u8,
    ];
    std::str::from_utf8(&buf).unwrap_or_default().to_owned()
}

/// Gap from the previous arrival. The first flow, and a clock that steps
/// backwards, both read as `0 ms`.
pub fn format_gap(previous: Option<SystemTime>, started: SystemTime) -> String {
    let Some(previous) = previous else {
        return "0 ms".into();
    };
    match started.duration_since(previous) {
        Ok(duration) => format_delta(duration),
        Err(_) => "0 ms".into(),
    }
}

#[inline(always)]
fn format_u128_suffix(mut n: u128, suffix: &str) -> String {
    let mut buf = [0u8; 48];
    let mut pos = 40;
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let suffix_bytes = suffix.as_bytes();
    let end = 40 + suffix_bytes.len();
    buf[40..end].copy_from_slice(suffix_bytes);
    std::str::from_utf8(&buf[pos..end])
        .unwrap_or_default()
        .to_owned()
}

#[inline(always)]
fn format_tenths_suffix(tenths: u128, suffix: &str) -> String {
    let mut whole = tenths / 10;
    let frac = (tenths % 10) as u8;
    let mut buf = [0u8; 48];
    let mut pos = 40;
    loop {
        pos -= 1;
        buf[pos] = b'0' + (whole % 10) as u8;
        whole /= 10;
        if whole == 0 {
            break;
        }
    }
    buf[40] = b'.';
    buf[41] = b'0' + frac;
    let suffix_bytes = suffix.as_bytes();
    let end = 42 + suffix_bytes.len();
    buf[42..end].copy_from_slice(suffix_bytes);
    std::str::from_utf8(&buf[pos..end])
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn format_delta(duration: Duration) -> String {
    let ms = duration.as_millis();
    if ms < 1_000 {
        return format_u128_suffix(ms, " ms");
    }
    if ms < 60_000 {
        return format_seconds(ms);
    }
    if ms < 3_600_000 {
        // Tenths of a minute. 60_000 ms is `1.0 m`. From 10 minutes the fraction is dropped.
        let tenths = ms.saturating_add(3_000) / 6_000;
        if tenths < 100 {
            return format_tenths_suffix(tenths, " m");
        }
        return format_u128_suffix(tenths / 10, " m");
    }
    let tenths = ms / 360_000;
    if tenths < 100 {
        format_tenths_suffix(tenths, " h")
    } else {
        format_u128_suffix(tenths / 10, " h")
    }
}

pub(super) fn local_offset_secs() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        #[cfg(target_arch = "wasm32")]
        {
            0
        }
        #[cfg(all(unix, not(target_arch = "wasm32")))]
        {
            let now = unsafe { libc::time(std::ptr::null_mut()) };
            if now == -1 {
                return 0;
            }
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            if unsafe { libc::localtime_r(&raw const now, &raw mut tm) }.is_null() {
                return 0;
            }
            #[allow(clippy::unnecessary_cast)]
            {
                tm.tm_gmtoff as i64
            }
        }
        #[cfg(all(not(unix), not(target_arch = "wasm32")))]
        {
            let Ok(output) = crate::background_command("date").arg("+%z").output() else {
                return 0;
            };
            let text = String::from_utf8_lossy(&output.stdout);
            let text = text.trim();
            let (sign, rest) = match text.as_bytes().first() {
                Some(b'+') => (1, &text[1..]),
                Some(b'-') => (-1, &text[1..]),
                _ => return 0,
            };
            if rest.len() < 4 {
                return 0;
            }
            let hours: i64 = rest[..2].parse().unwrap_or(0);
            let minutes: i64 = rest[2..4].parse().unwrap_or(0);
            sign * (hours * 3600 + minutes * 60)
        }
    })
}

/// From the request start until the full response is stored. An unfinished
/// flow has no total yet.
pub fn format_elapsed(started: SystemTime, finished: Option<SystemTime>) -> String {
    let Some(finished) = finished else {
        return "—".into();
    };
    match finished.duration_since(started) {
        Ok(duration) => format_duration(duration),
        Err(_) => "—".into(),
    }
}

pub(super) fn format_duration(duration: Duration) -> String {
    let ms = duration.as_millis();
    if ms >= 1000 {
        format_seconds(ms)
    } else {
        format_u128_suffix(ms, " ms")
    }
}

/// One decimal second, half up. 1_240 ms is `1.2 s`, 1_250 ms is `1.3 s`.
fn format_seconds(ms: u128) -> String {
    let tenths = ms.saturating_add(50) / 100;
    format_tenths_suffix(tenths, " s")
}

pub(super) fn format_count(bytes: u64) -> String {
    if bytes < 1000 {
        return format_u128_suffix(bytes as u128, " B");
    }
    if bytes >= 1024 * 1024 {
        let mb = bytes as f64 / (1024.0 * 1024.0);
        if mb >= 99.95 {
            format!("{} MB", format_thousands(mb.round() as u64))
        } else {
            format!("{mb:.1} MB")
        }
    } else if bytes >= 1024 {
        let kb = bytes as f64 / 1024.0;
        if kb >= 99.95 {
            format!("{} KB", format_thousands(kb.round() as u64))
        } else {
            format!("{kb:.1} KB")
        }
    } else {
        format!("{} B", format_thousands(bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimingBreakdown {
    pub dns_ms: Option<u64>,
    pub tcp_ms: Option<u64>,
    pub tls_ms: Option<u64>,
    pub wait_ms: Option<u64>,
    pub download_ms: Option<u64>,
    pub total_ms: u64,
    pub reused: bool,
    pub server_addr: String,
    pub tls_version: String,
    pub client_cert: String,
}

impl TimingBreakdown {
    pub fn has_content(&self) -> bool {
        self.dns_ms.is_some()
            || self.tcp_ms.is_some()
            || self.tls_ms.is_some()
            || self.wait_ms.is_some()
            || self.download_ms.is_some()
            || self.reused
            || !self.server_addr.is_empty()
            || !self.tls_version.is_empty()
            || !self.client_cert.is_empty()
    }

    pub fn has_phases(&self) -> bool {
        self.dns_ms.is_some()
            || self.tcp_ms.is_some()
            || self.tls_ms.is_some()
            || self.wait_ms.is_some()
            || self.download_ms.is_some()
    }
}

pub fn flow_timing_breakdown(flow: &Flow) -> TimingBreakdown {
    let conn = &flow.conn_info;
    let handshake_ms = conn
        .dns_ms
        .unwrap_or(0)
        .saturating_add(conn.tcp_ms.unwrap_or(0))
        .saturating_add(conn.tls_ms.unwrap_or(0));
    let raw_wait = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok())
        .map(|d| d.as_millis() as u64);
    let wait_ms = if conn.dialed_before_start {
        raw_wait
    } else {
        raw_wait.map(|w| w.saturating_sub(handshake_ms))
    };
    let download_ms = match (flow.response_at, flow.finished_at) {
        (Some(r), Some(f)) => f.duration_since(r).ok().map(|d| d.as_millis() as u64),
        _ => None,
    };
    let total_ms = handshake_ms
        .saturating_add(wait_ms.unwrap_or(0))
        .saturating_add(download_ms.unwrap_or(0));
    TimingBreakdown {
        dns_ms: conn.dns_ms,
        tcp_ms: conn.tcp_ms,
        tls_ms: conn.tls_ms,
        wait_ms,
        download_ms,
        total_ms,
        reused: conn.reused,
        server_addr: conn.server_addr.clone(),
        tls_version: conn.tls_version.clone(),
        client_cert: conn.client_cert.clone(),
    }
}
