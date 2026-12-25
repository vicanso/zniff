//! In-memory capture session with a ring-segment temporary spill store for large bodies.
//!
//! Bodies are already decompressed by the proxy. The 1 MB cap is per
//! direction. Completed unpinned bodies larger than [`INLINE_BODY_CAP`] (16 KB)
//! spill to rotating temporary segment files so the 256 MB in-memory cap keeps
//! flow metadata and small payloads resident.

use rustc_hash::FxHashMap;
use std::collections::{HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, SystemTime};

pub const BODY_CAP: usize = 1024 * 1024;
pub const SESSION_CAP: usize = 256 * 1024 * 1024;
/// Bodies up to 16 KB stay inline in RAM; larger finished bodies spill to temporary segment files.
pub const INLINE_BODY_CAP: usize = 16 * 1024;
/// Each temporary spill segment file grows up to 64 MB before rolling to a new file.
pub const SPILL_SEGMENT_CAP: u64 = 64 * 1024 * 1024;
/// At most 8 segment files (512 MB total) are kept on disk; older segments are unlinked.
pub const SPILL_MAX_SEGMENTS: usize = 8;
/// Idle spill segment files older than 30 minutes are automatically unlinked.
pub const SPILL_SEGMENT_TTL: Duration = Duration::from_secs(30 * 60);
/// Pinned flows skip eviction. The cap keeps a pinned set from growing without a bound.
pub const PIN_CAP: usize = 32;
/// Same line as the warning color on a row: elapsed time from start to finish.
pub const SLOW_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpillRef {
    pub segment_id: u32,
    pub offset: u64,
    pub len: u32,
}

#[derive(Debug)]
struct SpillSegment {
    id: u32,
    path: PathBuf,
    file: Arc<File>,
    len: u64,
    last_write: SystemTime,
}

struct ReservedSpill {
    file: Arc<File>,
    offset: u64,
    len: u32,
    segment_id: u32,
}

pub struct SpillIo {
    file: Arc<File>,
    offset: u64,
    len: u32,
}

impl SpillIo {
    pub fn read(&self) -> Vec<u8> {
        self.try_read().unwrap_or_default()
    }

    pub fn try_read(&self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; self.len as usize];
        read_at(&self.file, &mut buf, self.offset).ok()?;
        Some(buf)
    }
}

/// Snapshot plan for hydrating one full [`Flow`] with spill `pread` performed outside the lock.
pub struct DeferredFlowHydration {
    flow: Flow,
    req_spill: Option<(SpillRef, SpillIo)>,
    res_spill: Option<(SpillRef, SpillIo)>,
}

impl DeferredFlowHydration {
    pub fn hydrate(mut self) -> Flow {
        if let Some((sref, io)) = self.req_spill {
            match io.try_read() {
                Some(bytes) => self.flow.request_body = bytes,
                None => self.flow.set_request_expired(Some(sref.len as usize)),
            }
        }
        if let Some((sref, io)) = self.res_spill {
            match io.try_read() {
                Some(bytes) => self.flow.response_body = bytes,
                None => self.flow.set_response_expired(Some(sref.len as usize)),
            }
        }
        self.flow
    }
}

/// Snapshot plan for reading one flow body without holding the [`Session`] lock during spill `pread`.
pub enum BodyReadPlan {
    Inline(Vec<u8>),
    Spill(SpillIo),
}

impl BodyReadPlan {
    pub fn finish(self) -> Vec<u8> {
        match self {
            Self::Inline(bytes) => bytes,
            Self::Spill(io) => io.read(),
        }
    }
}

#[derive(Debug)]
struct SpillStore {
    dir: PathBuf,
    dir_created: bool,
    segments: VecDeque<SpillSegment>,
    next_segment_id: u32,
    inline_cap: usize,
    segment_cap: u64,
    max_segments: usize,
    segment_ttl: Duration,
}

impl Default for SpillStore {
    fn default() -> Self {
        Self::with_limits(
            INLINE_BODY_CAP,
            SPILL_SEGMENT_CAP,
            SPILL_MAX_SEGMENTS,
            SPILL_SEGMENT_TTL,
        )
    }
}

fn host_pid() -> u32 {
    // `std::process::id` panics on wasm32 ("no pids on this platform").
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::process::id()
    }
}

fn spill_base_dir() -> PathBuf {
    // wasm32's `std::env::temp_dir` panics ("no filesystem on this platform").
    // The browser view never creates spill files, so a dummy path is enough.
    #[cfg(target_arch = "wasm32")]
    {
        PathBuf::from("zniff-spill")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::temp_dir().join("zniff-spill")
    }
}

/// Cleans up leftover spill directories from previous terminated processes.
fn sweep_orphan_spill_dirs(base: &Path, now: SystemTime, ttl: Duration) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    let my_prefix = format!("{}-", host_pid());
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with(&my_prefix) {
            continue;
        }
        let path = entry.path();
        // Empty orphan directories can always be removed immediately.
        if std::fs::remove_dir(&path).is_ok() {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= ttl);
        if expired {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

impl SpillStore {
    fn with_limits(
        inline_cap: usize,
        segment_cap: u64,
        max_segments: usize,
        segment_ttl: Duration,
    ) -> Self {
        static NEXT_STORE: AtomicUsize = AtomicUsize::new(1);
        let seq = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        let dir = spill_base_dir().join(format!("{}-{seq}", host_pid()));
        Self {
            dir,
            dir_created: false,
            segments: VecDeque::new(),
            next_segment_id: 0,
            inline_cap,
            segment_cap: segment_cap.max(1),
            max_segments: max_segments.max(1),
            segment_ttl,
        }
    }

    fn write(&mut self, data: &[u8], now: SystemTime) -> Option<SpillRef> {
        let reserved = self.reserve(data.len(), now)?;
        if write_at(&reserved.file, data, reserved.offset).is_err() {
            self.rewind_if_tail(reserved.segment_id, reserved.offset, reserved.len);
            return None;
        }
        Some(SpillRef {
            segment_id: reserved.segment_id,
            offset: reserved.offset,
            len: reserved.len,
        })
    }

    /// Bumps the segment length and returns a shared file handle. The caller writes
    /// at `offset` and [`Self::rewind_if_tail`] on failure. Length moves first so a
    /// later reservation cannot overlap this one.
    fn reserve(&mut self, nbytes: usize, now: SystemTime) -> Option<ReservedSpill> {
        if nbytes == 0 {
            return None;
        }
        let len = u32::try_from(nbytes).ok()?;
        self.ensure_tail(nbytes as u64, now)?;
        let seg = self.segments.back_mut()?;
        let offset = seg.len;
        let file = Arc::clone(&seg.file);
        let segment_id = seg.id;
        seg.len += nbytes as u64;
        seg.last_write = now;
        Some(ReservedSpill {
            file,
            offset,
            len,
            segment_id,
        })
    }

    fn rewind_if_tail(&mut self, segment_id: u32, offset: u64, len: u32) {
        let end = offset.saturating_add(u64::from(len));
        if let Some(seg) = self.segments.back_mut()
            && seg.id == segment_id
            && seg.len == end
        {
            seg.len = offset;
        }
    }

    fn ensure_tail(&mut self, extra: u64, now: SystemTime) -> Option<()> {
        self.gc(now);
        let need_roll = self
            .segments
            .back()
            .is_none_or(|seg| seg.len > 0 && seg.len.saturating_add(extra) > self.segment_cap);
        if !need_roll {
            return Some(());
        }
        static SWEEP_ONCE: Once = Once::new();
        SWEEP_ONCE.call_once(|| {
            sweep_orphan_spill_dirs(&spill_base_dir(), now, SPILL_SEGMENT_TTL);
        });
        if !self.dir_created {
            std::fs::create_dir_all(&self.dir).ok()?;
            self.dir_created = true;
        }
        self.next_segment_id = self.next_segment_id.wrapping_add(1).max(1);
        let id = self.next_segment_id;
        let path = self.dir.join(format!("seg-{id:06}.dat"));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .ok()?;
        // On Unix, unlink the segment file immediately while keeping its File
        // descriptor open. Positional pread/pwrite continue to work, and the OS
        // kernel automatically reclaims the disk blocks even on SIGKILL (`kill -9`).
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir(&self.dir);
            self.dir_created = false;
        }
        self.segments.push_back(SpillSegment {
            id,
            path,
            file: Arc::new(file),
            len: 0,
            last_write: now,
        });
        while self.segments.len() > self.max_segments {
            if let Some(old) = self.segments.pop_front() {
                let _ = std::fs::remove_file(&old.path);
            }
        }
        Some(())
    }

    fn read(&self, sref: SpillRef) -> Option<Vec<u8>> {
        let io = self.reader(sref)?;
        let mut buf = vec![0u8; sref.len as usize];
        read_at(&io.file, &mut buf, io.offset).ok()?;
        Some(buf)
    }

    /// Shared segment descriptor handle. `pread` does not need the session lock.
    fn reader(&self, sref: SpillRef) -> Option<SpillIo> {
        let seg = self.segments.iter().find(|seg| seg.id == sref.segment_id)?;
        Some(SpillIo {
            file: Arc::clone(&seg.file),
            offset: sref.offset,
            len: sref.len,
        })
    }

    fn gc(&mut self, now: SystemTime) -> bool {
        if self.segments.is_empty() {
            return false;
        }
        let before = self.segments.len();
        self.segments.retain(|seg| {
            let expired = now
                .duration_since(seg.last_write)
                .is_ok_and(|age| age >= self.segment_ttl);
            if expired {
                let _ = std::fs::remove_file(&seg.path);
                false
            } else {
                true
            }
        });
        self.segments.len() != before
    }

    fn clear(&mut self) {
        for seg in self.segments.drain(..) {
            let _ = std::fs::remove_file(&seg.path);
        }
        if self.dir_created {
            let _ = std::fs::remove_dir_all(&self.dir);
            self.dir_created = false;
        }
    }
}

impl Drop for SpillStore {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short spill read",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(data, offset)
}

#[cfg(not(any(unix, windows)))]
fn read_at(_file: &File, _buf: &mut [u8], _offset: u64) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "spill read",
    ))
}

#[cfg(not(any(unix, windows)))]
fn write_at(_file: &File, _data: &[u8], _offset: u64) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "spill write",
    ))
}

#[cfg(windows)]
fn write_at(file: &File, mut data: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "short spill write",
            ));
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

pub fn is_slow(started: SystemTime, finished: Option<SystemTime>, now: SystemTime) -> bool {
    let end = finished.unwrap_or(now);
    end.duration_since(started)
        .is_ok_and(|elapsed| elapsed >= SLOW_AFTER)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Http11,
    Http2,
    WebSocket,
    Tunnel,
    Marker,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        self.label_in(crate::i18n::Lang::Zh)
    }

    pub fn label_in(self, lang: crate::i18n::Lang) -> &'static str {
        match self {
            Self::Http11 => "HTTP/1.1",
            Self::Http2 => "HTTP/2",
            Self::WebSocket => "WebSocket",
            Self::Tunnel => crate::i18n::t(lang, "隧道", "Tunnel"),
            Self::Marker => crate::i18n::t(lang, "标记", "Marker"),
        }
    }

    /// Accepts the labels `label_in` writes, in either language.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn from_label(label: &str) -> Self {
        match label {
            "HTTP/2" => Self::Http2,
            "WebSocket" => Self::WebSocket,
            "隧道" | "Tunnel" => Self::Tunnel,
            "标记" | "Marker" => Self::Marker,
            _ => Self::Http11,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnInfo {
    pub dns_ms: Option<u64>,
    pub tcp_ms: Option<u64>,
    pub tls_ms: Option<u64>,
    pub reused: bool,
    pub server_addr: String,
    pub tls_version: String,
    /// Client certificate path presented to the origin during mTLS, if any.
    pub client_cert: String,
    /// True when DNS/TCP/TLS happened before `flow.started` (e.g. initial request on `mitm_connect` or HAR import).
    pub dialed_before_start: bool,
}

impl ConnInfo {
    pub fn as_reused(&self) -> Self {
        Self {
            dns_ms: None,
            tcp_ms: None,
            tls_ms: None,
            reused: true,
            server_addr: self.server_addr.clone(),
            tls_version: self.tls_version.clone(),
            client_cert: self.client_cert.clone(),
            dialed_before_start: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.dns_ms.is_none()
            && self.tcp_ms.is_none()
            && self.tls_ms.is_none()
            && !self.reused
            && self.server_addr.is_empty()
            && self.tls_version.is_empty()
            && self.client_cert.is_empty()
    }
}

static EMPTY_CONN_INFO: ConnInfo = ConnInfo {
    dns_ms: None,
    tcp_ms: None,
    tls_ms: None,
    reused: false,
    server_addr: String::new(),
    tls_version: String::new(),
    client_cert: String::new(),
    dialed_before_start: false,
};

/// Lazily boxed [`ConnInfo`] so local/empty flows pay only 8 bytes on [`Flow`] and 0 heap allocations.
#[derive(Debug, Default, Eq)]
pub struct LazyConnInfo(Option<Box<ConnInfo>>);

impl Clone for LazyConnInfo {
    fn clone(&self) -> Self {
        Self(
            self.0
                .as_ref()
                .filter(|info| !info.is_empty() || info.dialed_before_start)
                .cloned(),
        )
    }
}

impl std::ops::Deref for LazyConnInfo {
    type Target = ConnInfo;

    fn deref(&self) -> &Self::Target {
        self.0.as_deref().unwrap_or(&EMPTY_CONN_INFO)
    }
}

impl std::ops::DerefMut for LazyConnInfo {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.get_or_insert_with(Box::default)
    }
}

impl PartialEq for LazyConnInfo {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl PartialEq<ConnInfo> for LazyConnInfo {
    fn eq(&self, other: &ConnInfo) -> bool {
        **self == *other
    }
}

impl PartialEq<LazyConnInfo> for ConnInfo {
    fn eq(&self, other: &LazyConnInfo) -> bool {
        *self == **other
    }
}

impl From<ConnInfo> for LazyConnInfo {
    fn from(info: ConnInfo) -> Self {
        if info.is_empty() && !info.dialed_before_start {
            Self(None)
        } else {
            Self(Some(Box::new(info)))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FlowCold {
    request_expired: Option<usize>,
    response_expired: Option<usize>,
    request_encoding_error: Option<String>,
    response_encoding_error: Option<String>,
    relay_source: Option<String>,
    relay_remote_id: Option<u64>,
    cached_server_rev: u64,
    cached_detail_rev: Option<u64>,
    cached_view: bool,
}

impl FlowCold {
    fn is_default(&self) -> bool {
        self.request_expired.is_none()
            && self.response_expired.is_none()
            && self.request_encoding_error.is_none()
            && self.response_encoding_error.is_none()
            && self.relay_source.is_none()
            && self.relay_remote_id.is_none()
            && self.cached_server_rev == 0
            && self.cached_detail_rev.is_none()
            && !self.cached_view
    }
}

#[derive(Debug, Clone)]
pub struct Flow {
    #[allow(dead_code)]
    pub id: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub client_ip: String,
    pub conn_info: LazyConnInfo,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_spill: Option<SpillRef>,
    pub response_spill: Option<SpillRef>,
    pub request_truncated: bool,
    pub response_truncated: bool,
    /// When the request headers were recorded.
    pub started: SystemTime,
    /// When the response headers arrived. `None` until then.
    pub response_at: Option<SystemTime>,
    /// When the response body finished, or the flow failed.
    pub finished_at: Option<SystemTime>,
    /// On-the-wire request body bytes, before decompression.
    pub request_bytes: u64,
    /// On-the-wire response body bytes, before decompression.
    pub response_bytes: u64,
    /// WebSocket frames. They do not count toward the body or session caps.
    pub messages: Vec<Message>,
    pub messages_truncated: bool,
    /// Kept when the session cap drops older flows.
    pub pinned: bool,
    /// Rules that rewrote this flow, joined by spaces. Empty when none did.
    pub rule_hit: String,
    /// Attributed rule hits (capped at [`MAX_RULE_HITS`]; zero heap allocation when empty).
    pub rule_hits: Vec<RuleHit>,
    /// User-supplied note/comment attached to this flow.
    pub comment: String,
    /// Monotonic revision bumped whenever this flow is created or modified.
    pub rev: u64,
    cold: Option<Box<FlowCold>>,
    accounted: usize,
}

/// Maximum number of attributed rule hits stored per flow (ADR-19).
pub const MAX_RULE_HITS: usize = 8;

/// One rule line that matched and applied to a flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleHit {
    /// `None` for workspace rules, `Some(name)` for a named rule group.
    pub group_name: Option<String>,
    /// 1-based line number in that rule buffer (`0` when not backed by a rule line).
    pub line_no: usize,
    /// Rule verb, e.g. `replace`, `map-local`, `header`, `break`, `block`, `delay`.
    pub verb: String,
}

impl RuleHit {
    pub fn format_badge(&self) -> String {
        match (self.group_name.as_deref(), self.line_no) {
            (Some(group), line) if line > 0 => format!("[{group}] {} #{line}", self.verb),
            (Some(group), _) => format!("[{group}] {}", self.verb),
            (None, line) if line > 0 => format!("{} #{line}", self.verb),
            (None, _) => self.verb.clone(),
        }
    }
}

/// Maximum per-direction raw payload sample kept for plain TCP and decrypted TLS tunnels (4 KB).
pub const TUNNEL_SAMPLE_CAP: usize = 4 * 1024;
pub const TUNNEL_NOTICE_BYPASS: &str = "直通名单，未解密";
pub const TUNNEL_NOTICE_NOT_TLS: &str = "不是 TLS，已改为隧道";
pub const TUNNEL_NOTICE_SERVER_FIRST: &str = "服务端先发包或空闲建连，已改为隧道";
pub const TUNNEL_NOTICE_NON_HTTP_TLS: &str = "非 HTTP TLS 载荷，已改为隧道";

pub fn is_tunnel_notice(error: &str) -> bool {
    let trimmed = error.trim();
    const TUNNEL_HINTS: &[&str] = &[
        "直通名单，未解密",
        "bypass list, not decrypted",
        "不是 tls",
        "not tls",
        "服务端先发包或空闲建连",
        "server-speaks-first or idle tcp",
        "非 http alpn",
        "non-http alpn",
        "非 http tls 载荷",
        "non-http tls payload",
        "内存压力降级",
        "memory pressure",
    ];
    TUNNEL_HINTS
        .iter()
        .any(|needle| contains_ascii_ignore_case(trimmed, needle))
}

pub fn is_decrypted_non_http_tls_notice(error: &str) -> bool {
    let trimmed = error.trim();
    contains_ascii_ignore_case(trimmed, "非 http tls 载荷")
        || contains_ascii_ignore_case(trimmed, "non-http tls payload")
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilteredStats {
    pub total_count: usize,
    pub s2xx: usize,
    pub s3xx: usize,
    pub s4xx: usize,
    pub s5xx: usize,
    pub failed: usize,
    pub pending: usize,
    pub total_req_bytes: usize,
    pub total_res_bytes: usize,
    pub total_bytes: usize,
    pub avg_elapsed_ms: Option<u64>,
    pub max_elapsed: Option<(u64, u64, String)>,
}

impl FilteredStats {
    pub fn from_flows<'a>(flows: impl IntoIterator<Item = &'a Flow>) -> Self {
        let mut stats = Self::default();
        let mut elapsed_sum_ms: u128 = 0;
        let mut elapsed_count: u64 = 0;
        for flow in flows {
            if flow.is_marker() {
                continue;
            }
            stats.total_count += 1;
            match flow.status {
                Some(200..=299) => stats.s2xx += 1,
                Some(300..=399) => stats.s3xx += 1,
                Some(400..=499) => stats.s4xx += 1,
                Some(500..=599) => stats.s5xx += 1,
                Some(_) => {
                    if flow.error.is_some() {
                        stats.failed += 1;
                    } else if flow.finished_at.is_none() {
                        stats.pending += 1;
                    }
                }
                None => {
                    if flow.is_failed() {
                        stats.failed += 1;
                    } else if flow.finished_at.is_none() {
                        stats.pending += 1;
                    }
                }
            }
            let req = flow.req_bytes();
            let res = flow.res_bytes();
            stats.total_req_bytes = stats.total_req_bytes.saturating_add(req);
            stats.total_res_bytes = stats.total_res_bytes.saturating_add(res);
            stats.total_bytes = stats.total_bytes.saturating_add(flow.transfer_bytes());
            if let Some(ms) = flow.elapsed_ms() {
                elapsed_sum_ms += u128::from(ms);
                elapsed_count += 1;
                let replace = stats
                    .max_elapsed
                    .as_ref()
                    .is_none_or(|(_, max_ms, _)| ms > *max_ms);
                if replace {
                    stats.max_elapsed = Some((flow.id, ms, flow.display_target()));
                }
            }
        }
        if elapsed_count > 0 {
            stats.avg_elapsed_ms = Some((elapsed_sum_ms / u128::from(elapsed_count)) as u64);
        }
        stats
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FacetKind {
    #[default]
    Domain,
    App,
    Mobile,
    Desktop,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FacetEntry {
    pub label: String,
    pub token: String,
    pub kind: FacetKind,
    pub count: usize,
    pub error_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionFacets {
    pub domains: Vec<FacetEntry>,
    pub apps: Vec<FacetEntry>,
}

struct AppProbeState<'a> {
    has_os_hint: bool,
    last_probed_ua: Option<&'a str>,
}

fn update_app_facet_probe<'a>(
    entry: &mut FacetEntry,
    probe: &mut AppProbeState<'a>,
    bare_loopback: bool,
    headers: &'a [(String, String)],
) {
    if bare_loopback || !matches!(entry.kind, FacetKind::Desktop | FacetKind::Mobile) {
        return;
    }
    let need_kind = entry.kind == FacetKind::Desktop;
    let need_hint = !probe.has_os_hint;
    if !need_kind && !need_hint {
        return;
    }
    let ua = request_user_agent(headers);
    if probe.last_probed_ua == Some(ua) {
        return;
    }
    probe.last_probed_ua = Some(ua);
    if need_kind && is_mobile_user_agent(ua) {
        entry.kind = FacetKind::Mobile;
    }
    if need_hint && let Some(hint) = infer_client_os_hint(ua) {
        entry.label = format!("{} · {hint}", entry.label);
        probe.has_os_hint = true;
    }
}

impl SessionFacets {
    pub fn from_flows<'a>(flows: impl IntoIterator<Item = &'a Flow>) -> Self {
        const FACET_CAP: usize = 64;
        let iter = flows.into_iter();
        let mut domains: Vec<FacetEntry> = Vec::new();
        let mut domain_idx_by_token: FxHashMap<String, usize> = FxHashMap::default();
        let mut raw_host_cache: FxHashMap<&'a str, Option<usize>> = FxHashMap::default();
        let mut apps: Vec<FacetEntry> = Vec::new();
        let mut app_probes: Vec<AppProbeState<'a>> = Vec::new();
        let mut app_idx_by_token: FxHashMap<String, usize> = FxHashMap::default();
        let mut raw_app_cache: FxHashMap<&'a str, Option<(usize, bool)>> = FxHashMap::default();
        for flow in iter {
            if flow.is_marker() {
                continue;
            }
            let is_err = flow.is_failed() || flow.status.is_some_and(|code| code >= 400);
            let raw_host = flow.host.as_str();
            if !raw_host.is_empty() {
                if let Some(cached) = raw_host_cache.get(raw_host) {
                    if let Some(idx) = *cached {
                        let entry = &mut domains[idx];
                        entry.count += 1;
                        if is_err {
                            entry.error_count += 1;
                        }
                    }
                } else {
                    let host = raw_host.trim();
                    if host.is_empty() {
                        raw_host_cache.insert(raw_host, None);
                    } else {
                        let key = host.to_ascii_lowercase();
                        let idx = if let Some(&existing_idx) = domain_idx_by_token.get(&key) {
                            existing_idx
                        } else {
                            let new_idx = domains.len();
                            domains.push(FacetEntry {
                                label: host.to_string(),
                                token: key.clone(),
                                kind: FacetKind::Domain,
                                count: 0,
                                error_count: 0,
                            });
                            domain_idx_by_token.insert(key, new_idx);
                            new_idx
                        };
                        raw_host_cache.insert(raw_host, Some(idx));
                        let entry = &mut domains[idx];
                        entry.count += 1;
                        if is_err {
                            entry.error_count += 1;
                        }
                    }
                }
            }
            let raw_client = flow.client_ip.as_str();
            if raw_client.is_empty() {
                continue;
            }
            let (idx, bare_loopback) = if let Some(cached) = raw_app_cache.get(raw_client) {
                let Some(pair) = *cached else {
                    continue;
                };
                pair
            } else {
                let Some((label, token)) = extract_client_app_facet(raw_client) else {
                    raw_app_cache.insert(raw_client, None);
                    continue;
                };
                let trimmed = raw_client.trim();
                let bare_loopback = is_bare_loopback_ip(trimmed);
                let initial_kind = if trimmed.starts_with("中继 ") {
                    FacetKind::Relay
                } else if extract_enclosed_proc(trimmed).is_some() {
                    FacetKind::App
                } else {
                    FacetKind::Desktop
                };
                let key = token.to_ascii_lowercase();
                let idx = if let Some(&existing_idx) = app_idx_by_token.get(&key) {
                    existing_idx
                } else {
                    let new_idx = apps.len();
                    let has_os_hint = label.contains(" · ");
                    apps.push(FacetEntry {
                        label,
                        token,
                        kind: initial_kind,
                        count: 0,
                        error_count: 0,
                    });
                    app_probes.push(AppProbeState {
                        has_os_hint,
                        last_probed_ua: None,
                    });
                    app_idx_by_token.insert(key, new_idx);
                    new_idx
                };
                raw_app_cache.insert(raw_client, Some((idx, bare_loopback)));
                (idx, bare_loopback)
            };
            let entry = &mut apps[idx];
            update_app_facet_probe(
                entry,
                &mut app_probes[idx],
                bare_loopback,
                &flow.request_headers,
            );
            entry.count += 1;
            if is_err {
                entry.error_count += 1;
            }
        }
        let sort_facets = |mut items: Vec<FacetEntry>| -> Vec<FacetEntry> {
            items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.token.cmp(&b.token)));
            items.truncate(FACET_CAP);
            items
        };
        Self {
            domains: sort_facets(domains),
            apps: sort_facets(apps),
        }
    }
}

/// First 8 hex characters of a share id. The list badge and the source label use it.
pub fn relay_short(id: &str) -> String {
    id.chars()
        .filter(|ch| ch.is_ascii_hexdigit())
        .take(8)
        .collect()
}

/// Stored on `client_ip` so search and the app facet can see which share a row came from.
pub fn relay_label(id: &str) -> String {
    format!("中继 {}", relay_short(id))
}

/// Formats a client/source label for display in the requested UI language.
pub fn format_client_label(raw: &str, lang: crate::i18n::Lang) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    if lang == crate::i18n::Lang::En
        && let Some(short) = trimmed.strip_prefix("中继 ")
    {
        return format!("Relay {short}");
    }
    trimmed.to_string()
}

pub fn is_bare_loopback_ip(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed == "[::1]"
        || trimmed.eq_ignore_ascii_case("localhost")
}

fn request_user_agent(request_headers: &[(String, String)]) -> &str {
    request_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

pub fn infer_client_os_hint(ua: &str) -> Option<&'static str> {
    if ua.is_empty() {
        return None;
    }
    if contains_ascii_ignore_case(ua, "harmonyos") {
        return Some("HarmonyOS");
    }
    if contains_ascii_ignore_case(ua, "ipad") {
        return Some("iPadOS");
    }
    if contains_ascii_ignore_case(ua, "iphone") || contains_ascii_ignore_case(ua, "ipod") {
        return Some("iOS");
    }
    if contains_ascii_ignore_case(ua, "android") || contains_ascii_ignore_case(ua, "dalvik") {
        return Some("Android");
    }
    if contains_ascii_ignore_case(ua, "macintosh")
        || contains_ascii_ignore_case(ua, "mac os x")
        || contains_ascii_ignore_case(ua, "darwin/")
    {
        return Some("macOS");
    }
    if contains_ascii_ignore_case(ua, "windows nt")
        || contains_ascii_ignore_case(ua, "win64")
        || contains_ascii_ignore_case(ua, "win32")
    {
        return Some("Windows");
    }
    if contains_ascii_ignore_case(ua, "linux") {
        return Some("Linux");
    }
    None
}

pub fn strip_subprocess_suffix(raw: &str) -> &str {
    let mut name = raw.trim();
    if name.ends_with(')')
        && let Some(idx) = name.rfind(" Helper (")
    {
        let candidate = name[..idx].trim();
        if !candidate.is_empty() {
            return candidate;
        }
    }
    for suffix in [
        " Helper (Renderer)",
        " Helper (GPU)",
        " Helper (Plugin)",
        " Helper (Alerts)",
        " Helper (Networking)",
        " Helper",
        " Networking",
        " Web Content",
        " Graphics and Media",
        ".exe",
        ".EXE",
    ] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim();
            break;
        }
    }
    if name.is_empty() { raw.trim() } else { name }
}

pub fn is_mobile_user_agent(ua: &str) -> bool {
    if ua.is_empty() {
        return false;
    }
    contains_ascii_ignore_case(ua, "iphone")
        || contains_ascii_ignore_case(ua, "ipad")
        || contains_ascii_ignore_case(ua, "ipod")
        || contains_ascii_ignore_case(ua, "android")
        || contains_ascii_ignore_case(ua, "harmonyos")
        || contains_ascii_ignore_case(ua, "mobile")
        || contains_ascii_ignore_case(ua, "dalvik")
        || contains_ascii_ignore_case(ua, "okhttp")
        || contains_ascii_ignore_case(ua, "alamofire")
}

fn extract_enclosed_proc(raw: &str) -> Option<&str> {
    let rest = raw.strip_suffix(')')?;
    let idx = rest.find(" (").map(|i| i + 1).or_else(|| rest.find('('))?;
    let proc_part = rest[idx + 1..].trim();
    if proc_part.is_empty() {
        None
    } else {
        Some(proc_part)
    }
}

pub fn classify_client_facet_kind(
    client_ip: &str,
    request_headers: &[(String, String)],
) -> FacetKind {
    let raw = client_ip.trim();
    if raw.starts_with("中继 ") {
        return FacetKind::Relay;
    }
    if extract_enclosed_proc(raw).is_some() {
        return FacetKind::App;
    }
    if is_bare_loopback_ip(raw) {
        return FacetKind::Desktop;
    }
    let ua = request_user_agent(request_headers);
    if is_mobile_user_agent(ua) {
        FacetKind::Mobile
    } else {
        FacetKind::Desktop
    }
}

pub fn extract_client_app_facet(client_ip: &str) -> Option<(String, String)> {
    let raw = client_ip.trim();
    if raw.is_empty() || raw == "—" {
        return None;
    }
    let label = if let Some(proc_part) = extract_enclosed_proc(raw) {
        let proc_name = strip_subprocess_suffix(proc_part);
        if proc_name.is_empty() { raw } else { proc_name }
    } else {
        raw
    };
    let token = if label.as_bytes().iter().any(u8::is_ascii_whitespace) {
        let mut out = String::with_capacity(label.len());
        for part in label.split_whitespace() {
            if !out.is_empty() {
                out.push('_');
            }
            out.push_str(part);
        }
        out
    } else {
        label.to_string()
    };
    if token.is_empty() {
        None
    } else {
        Some((label.to_string(), token))
    }
}

impl Flow {
    pub fn is_marker(&self) -> bool {
        self.protocol == Protocol::Marker
    }

    pub fn is_tunnel_passthrough(&self) -> bool {
        self.protocol == Protocol::Tunnel
            && self.status.is_none()
            && self.error.as_deref().is_some_and(is_tunnel_notice)
    }

    /// Returns whether this flow is a non-HTTP custom TCP or non-HTTP TLS passthrough tunnel.
    pub fn is_non_http_tunnel(&self) -> bool {
        self.protocol == Protocol::Tunnel
            && (self.method.eq_ignore_ascii_case("TCP") || self.method.eq_ignore_ascii_case("TLS"))
    }

    pub fn is_failed(&self) -> bool {
        !self.is_marker()
            && self.status.is_none()
            && self.error.is_some()
            && !self.is_tunnel_passthrough()
    }
    pub fn req_bytes(&self) -> usize {
        if self.request_bytes > 0 {
            self.request_bytes as usize
        } else if let Some(sref) = self.request_spill {
            sref.len as usize
        } else if let Some(exp) = self.request_expired() {
            exp
        } else {
            self.request_body.len()
        }
    }

    pub fn res_bytes(&self) -> usize {
        if self.response_bytes > 0 {
            self.response_bytes as usize
        } else if let Some(sref) = self.response_spill {
            sref.len as usize
        } else if let Some(exp) = self.response_expired() {
            exp
        } else {
            self.response_body.len()
        }
    }

    pub fn transfer_bytes(&self) -> usize {
        self.req_bytes().saturating_add(self.res_bytes())
    }

    fn collapse_cold_if_default(&mut self) {
        if self.cold.as_deref().is_some_and(FlowCold::is_default) {
            self.cold = None;
        }
    }

    fn set_cold_option<T>(
        &mut self,
        value: Option<T>,
        field: impl FnOnce(&mut FlowCold) -> &mut Option<T>,
    ) {
        if value.is_none() && self.cold.is_none() {
            return;
        }
        let cold = self.cold.get_or_insert_with(Box::default);
        *field(cold) = value;
        self.collapse_cold_if_default();
    }

    pub fn request_expired(&self) -> Option<usize> {
        self.cold.as_deref().and_then(|c| c.request_expired)
    }

    pub fn set_request_expired(&mut self, value: Option<usize>) {
        self.set_cold_option(value, |c| &mut c.request_expired);
    }

    pub fn response_expired(&self) -> Option<usize> {
        self.cold.as_deref().and_then(|c| c.response_expired)
    }

    pub fn set_response_expired(&mut self, value: Option<usize>) {
        self.set_cold_option(value, |c| &mut c.response_expired);
    }

    pub fn request_encoding_error(&self) -> Option<&str> {
        self.cold
            .as_deref()
            .and_then(|c| c.request_encoding_error.as_deref())
    }

    pub fn set_request_encoding_error(&mut self, value: Option<String>) {
        self.set_cold_option(value, |c| &mut c.request_encoding_error);
    }

    pub fn response_encoding_error(&self) -> Option<&str> {
        self.cold
            .as_deref()
            .and_then(|c| c.response_encoding_error.as_deref())
    }

    pub fn set_response_encoding_error(&mut self, value: Option<String>) {
        self.set_cold_option(value, |c| &mut c.response_encoding_error);
    }

    pub fn relay_source(&self) -> Option<&str> {
        self.cold.as_deref().and_then(|c| c.relay_source.as_deref())
    }

    pub fn set_relay_source(&mut self, value: Option<String>) {
        self.set_cold_option(value, |c| &mut c.relay_source);
    }

    pub fn relay_remote_id(&self) -> Option<u64> {
        self.cold.as_deref().and_then(|c| c.relay_remote_id)
    }

    pub fn set_relay_remote_id(&mut self, value: Option<u64>) {
        self.set_cold_option(value, |c| &mut c.relay_remote_id);
    }

    fn is_cached_view(&self) -> bool {
        self.cold.as_deref().is_some_and(|c| c.cached_view)
    }

    fn cached_server_rev(&self) -> u64 {
        self.cold.as_deref().map_or(0, |c| c.cached_server_rev)
    }

    fn set_cached_server_rev(&mut self, rev: u64) {
        if rev == 0 && self.cold.is_none() {
            return;
        }
        let cold = self.cold.get_or_insert_with(Box::default);
        cold.cached_server_rev = rev;
        self.collapse_cold_if_default();
    }

    fn cached_detail_rev(&self) -> Option<u64> {
        self.cold.as_deref().and_then(|c| c.cached_detail_rev)
    }

    fn set_cached_detail_rev(&mut self, rev: Option<u64>) {
        self.set_cold_option(rev, |c| &mut c.cached_detail_rev);
    }

    pub fn detail_unloaded(&self) -> bool {
        self.is_cached_view() && self.cached_detail_rev().is_none()
    }

    pub fn detail_pending(&self) -> bool {
        self.is_cached_view()
            && self
                .cached_detail_rev()
                .is_none_or(|detail_rev| detail_rev < self.cached_server_rev())
    }

    pub fn elapsed_ms(&self) -> Option<u64> {
        self.finished_at?
            .duration_since(self.started)
            .ok()
            .map(|d| d.as_millis() as u64)
    }

    pub fn display_target(&self) -> String {
        if !self.path.is_empty() && self.path != "/" {
            if self.host.is_empty() {
                self.path.clone()
            } else if self.path.starts_with('/') || self.path.starts_with(':') {
                format!("{}{}", self.host, self.path)
            } else {
                format!("{}/{}", self.host, self.path)
            }
        } else if !self.url.is_empty() {
            self.url.clone()
        } else if !self.host.is_empty() {
            self.host.clone()
        } else {
            self.path.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub direction: Direction,
    pub kind: String,
    pub text: String,
}

/// One shared flow, already decoded from a relay `flows.json` snapshot.
#[derive(Debug, Clone)]
pub struct RelayDraft {
    pub remote_id: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub ttfb: Option<Duration>,
    pub total: Option<Duration>,
    pub comment: String,
    pub rule_hit: String,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone)]
pub struct FlowDraft {
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub request_headers: Vec<(String, String)>,
}

/// One list row cached by the web view. Desktop capture does not build these.
#[derive(Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub struct CachedFlowView {
    pub id: u64,
    pub rev: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub client_ip: String,
    pub conn_info: ConnInfo,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub started: SystemTime,
    pub response_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub pinned: bool,
    pub rule_hit: String,
    pub rule_hits: Vec<RuleHit>,
    pub comment: String,
    pub relay_source: Option<String>,
}

/// Headers and bodies for one cached row. A later summary keeps them.
#[derive(Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub struct CachedFlowDetail {
    pub id: u64,
    pub rev: u64,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_truncated: bool,
    pub response_truncated: bool,
    pub request_encoding_error: Option<String>,
    pub response_encoding_error: Option<String>,
    pub request_expired: Option<usize>,
    pub response_expired: Option<usize>,
    pub messages: Vec<Message>,
    pub messages_truncated: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn blank_cached_flow(id: u64) -> Flow {
    Flow {
        id,
        protocol: Protocol::Http11,
        method: String::new(),
        host: String::new(),
        path: String::new(),
        url: String::new(),
        client_ip: String::new(),
        conn_info: LazyConnInfo::default(),
        status: None,
        error: None,
        request_headers: Vec::new(),
        response_headers: Vec::new(),
        request_body: Vec::new(),
        response_body: Vec::new(),
        request_spill: None,
        response_spill: None,
        request_truncated: false,
        response_truncated: false,
        started: SystemTime::UNIX_EPOCH,
        response_at: None,
        finished_at: None,
        request_bytes: 0,
        response_bytes: 0,
        messages: Vec::new(),
        messages_truncated: false,
        pinned: false,
        rule_hit: String::new(),
        rule_hits: Vec::new(),
        comment: String::new(),
        rev: 0,
        cold: Some(Box::new(FlowCold {
            cached_view: true,
            ..Default::default()
        })),
        accounted: 0,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn same_cached_view(flow: &Flow, row: &CachedFlowView) -> bool {
    flow.cached_server_rev() == row.rev
        && flow.protocol == row.protocol
        && flow.method == row.method
        && flow.host == row.host
        && flow.path == row.path
        && flow.url == row.url
        && flow.client_ip == row.client_ip
        && flow.conn_info == row.conn_info
        && flow.status == row.status
        && flow.error == row.error
        && flow.started == row.started
        && flow.response_at == row.response_at
        && flow.finished_at == row.finished_at
        && flow.request_bytes == row.request_bytes
        && flow.response_bytes == row.response_bytes
        && flow.pinned == row.pinned
        && flow.rule_hit == row.rule_hit
        && flow.rule_hits == row.rule_hits
        && flow.comment == row.comment
        && flow.relay_source() == row.relay_source.as_deref()
}

/// How long cleared flows remain recoverable in the temporary undo slot.
pub const CLEAR_UNDO_TTL: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct ClearUndoSnapshot {
    flows: VecDeque<Flow>,
    dropped: u64,
    cached_total: Option<usize>,
    expires_at: SystemTime,
}

#[derive(Debug, Default)]
pub struct Session {
    flows: VecDeque<Flow>,
    ids_unsorted: bool,
    id_index: FxHashMap<u64, usize>,
    prefix_epoch: u64,
    marker_count: usize,
    spill: SpillStore,
    bytes: usize,
    dropped: u64,
    next_id: u64,
    next_rev: u64,
    cached_total: Option<usize>,
    clear_undo: Option<ClearUndoSnapshot>,
}

impl Session {
    const TAIL_MUTATION_WINDOW: usize = 8;

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn with_spill_limits(
        inline_cap: usize,
        segment_cap: u64,
        max_segments: usize,
        segment_ttl: Duration,
    ) -> Self {
        Self {
            spill: SpillStore::with_limits(inline_cap, segment_cap, max_segments, segment_ttl),
            ..Self::default()
        }
    }

    pub fn rev(&self) -> u64 {
        self.next_rev
    }

    pub fn prefix_epoch(&self) -> u64 {
        self.prefix_epoch
    }

    pub fn is_prefix_cacheable(&self) -> bool {
        !self.ids_unsorted
    }

    #[inline(always)]
    pub fn as_slices(&self) -> (&[Flow], &[Flow]) {
        self.flows.as_slices()
    }

    pub fn non_marker_len(&self) -> usize {
        self.flows.len().saturating_sub(self.marker_count)
    }

    #[inline(always)]
    fn index_of(&self, id: u64) -> Option<usize> {
        let len = self.flows.len();
        if len == 0 {
            return None;
        }
        if self.flows[len - 1].id == id {
            return Some(len - 1);
        }
        let back_check = len.min(4);
        for back in 1..back_check {
            let idx = len - 1 - back;
            if self.flows[idx].id == id {
                return Some(idx);
            }
        }
        if !self.ids_unsorted {
            let (front, back) = self.flows.as_slices();
            if let Some(last_front) = front.last() {
                if id <= last_front.id {
                    return front.binary_search_by_key(&id, |flow| flow.id).ok();
                }
                return back
                    .binary_search_by_key(&id, |flow| flow.id)
                    .ok()
                    .map(|i| front.len() + i);
            }
            return back.binary_search_by_key(&id, |flow| flow.id).ok();
        }
        if self.id_index.len() == len && !self.id_index.is_empty() {
            return self.id_index.get(&id).copied();
        }
        self.flows.iter().position(|flow| flow.id == id)
    }

    fn ensure_id_index_if_unsorted(&mut self) {
        if self.ids_unsorted && self.id_index.len() != self.flows.len() {
            self.id_index.clear();
            self.id_index.reserve(self.flows.len());
            for (idx, flow) in self.flows.iter().enumerate() {
                self.id_index.insert(flow.id, idx);
            }
        }
    }

    fn get_mut_touch(&mut self, id: u64) -> Option<&mut Flow> {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(id)?;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        Some(&mut self.flows[idx])
    }

    fn push_flow(&mut self, flow: Flow) {
        if flow.is_marker() {
            self.marker_count += 1;
        }
        let id = flow.id;
        let non_monotonic = self.flows.back().is_some_and(|last| last.id >= id);
        if non_monotonic {
            self.ids_unsorted = true;
            self.id_index.clear();
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        } else if self.ids_unsorted && !self.id_index.is_empty() {
            self.id_index.insert(id, self.flows.len());
        }
        self.flows.push_back(flow);
    }

    fn recompute_bookkeeping(&mut self) {
        self.bytes = 0;
        self.marker_count = 0;
        for flow in &self.flows {
            self.bytes += flow.accounted;
            if flow.is_marker() {
                self.marker_count += 1;
            }
        }
        self.ids_unsorted = !is_strictly_ascending_flows(&self.flows);
        self.id_index.clear();
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
    }

    pub fn open(&mut self, draft: FlowDraft) -> u64 {
        let now = crate::clock::now();
        self.spill.gc(now);
        self.expire_clear_undo_at(now);
        self.next_id += 1;
        self.next_rev += 1;
        let id = self.next_id;
        let rev = self.next_rev;
        let headers_size = headers_size(&draft.request_headers);
        let flow = Flow {
            id,
            protocol: draft.protocol,
            method: draft.method,
            host: draft.host,
            path: draft.path,
            url: draft.url,
            client_ip: String::new(),
            conn_info: LazyConnInfo::default(),
            status: None,
            error: None,
            request_headers: draft.request_headers,
            response_headers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_spill: None,
            response_spill: None,
            request_truncated: false,
            response_truncated: false,
            started: now,
            response_at: None,
            finished_at: None,
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev,
            cold: None,
            accounted: headers_size,
        };
        self.bytes += headers_size;
        self.push_flow(flow);
        self.evict(id);
        id
    }

    pub fn add_marker(&mut self, label: impl Into<String>) -> u64 {
        self.add_marker_at(label, crate::clock::now())
    }

    pub fn add_marker_at(&mut self, label: impl Into<String>, started: SystemTime) -> u64 {
        let now = crate::clock::now();
        self.spill.gc(now);
        self.expire_clear_undo_at(now);
        self.next_id += 1;
        self.next_rev += 1;
        let id = self.next_id;
        let rev = self.next_rev;
        let label = label.into().trim().to_string();
        let flow = Flow {
            id,
            protocol: Protocol::Marker,
            method: "MARK".to_string(),
            host: String::new(),
            path: label,
            url: String::new(),
            client_ip: String::new(),
            conn_info: LazyConnInfo::default(),
            status: None,
            error: None,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_spill: None,
            response_spill: None,
            request_truncated: false,
            response_truncated: false,
            started,
            response_at: None,
            finished_at: Some(started),
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev,
            cold: None,
            accounted: 0,
        };
        self.push_flow(flow);
        id
    }

    pub fn remove_marker(&mut self, id: u64) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_marker() {
            return false;
        }
        self.flows.remove(idx);
        self.marker_count = self.marker_count.saturating_sub(1);
        self.id_index.clear();
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.next_rev += 1;
        true
    }

    pub fn rename_marker(&mut self, id: u64, label: impl Into<String>) -> bool {
        let trimmed = label.into().trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_marker() {
            return false;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let flow = &mut self.flows[idx];
        flow.path = trimmed;
        flow.rev = rev;
        true
    }

    pub fn set_client_ip(&mut self, id: u64, client_ip: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.client_ip = client_ip.into();
            flow.rev = rev;
        }
    }

    pub fn set_conn_info(&mut self, id: u64, conn_info: ConnInfo) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if !conn_info.client_cert.is_empty()
                && !flow.rule_hit.split_whitespace().any(|t| t == "client-cert")
            {
                if flow.rule_hit.is_empty() {
                    flow.rule_hit = "client-cert".to_string();
                } else {
                    flow.rule_hit.push_str(" client-cert");
                }
            }
            if !conn_info.client_cert.is_empty()
                && !flow.rule_hits.iter().any(|h| h.verb == "client-cert")
                && flow.rule_hits.len() < MAX_RULE_HITS
            {
                flow.rule_hits.push(RuleHit {
                    group_name: None,
                    line_no: 0,
                    verb: "client-cert".to_string(),
                });
            }
            flow.conn_info = conn_info.into();
            flow.rev = rev;
        }
    }

    pub fn set_response(
        &mut self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    ) {
        let extra = headers_size(&headers);
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.status = Some(status);
        if flow.response_at.is_none() {
            flow.response_at = Some(crate::clock::now());
        }
        flow.response_headers = headers;
        if let Some(protocol) = protocol {
            flow.protocol = protocol;
        }
        flow.rev = rev;
        flow.accounted += extra;
        self.bytes += extra;
        self.evict(id);
    }

    pub fn set_error(&mut self, id: u64, error: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.error = Some(error.into());
            if flow.finished_at.is_none() {
                flow.finished_at = Some(crate::clock::now());
            }
            flow.rev = rev;
        }
    }

    /// Attaches an informational notice (e.g. active TCP/TLS passthrough reason)
    /// without marking the connection finished.
    pub fn set_tunnel_notice(&mut self, id: u64, notice: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.error = Some(notice.into());
            flow.rev = rev;
        }
    }

    pub fn add_transfer(&mut self, id: u64, direction: Direction, bytes: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        match direction {
            Direction::Request => flow.request_bytes = flow.request_bytes.saturating_add(bytes),
            Direction::Response => flow.response_bytes = flow.response_bytes.saturating_add(bytes),
        }
        flow.rev = rev;
    }

    pub fn add_message(
        &mut self,
        id: u64,
        direction: Direction,
        kind: impl Into<String>,
        text: impl Into<String>,
    ) {
        const COUNT_CAP: usize = 200;
        const BYTE_CAP: usize = 256 * 1024;
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.rev = rev;
        if flow.messages_truncated || flow.messages.len() >= COUNT_CAP {
            flow.messages_truncated = true;
            return;
        }
        let used: usize = flow.messages.iter().map(|message| message.text.len()).sum();
        if used >= BYTE_CAP {
            flow.messages_truncated = true;
            return;
        }
        let mut text = text.into();
        let room = BYTE_CAP - used;
        if text.len() > room {
            let end = text.floor_char_boundary(room);
            text.truncate(end);
            flow.messages_truncated = true;
        }
        flow.messages.push(Message {
            direction,
            kind: kind.into(),
            text,
        });
    }

    pub fn retarget(&mut self, id: u64, host: String, path: String, url: String) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.host = host;
            flow.path = path;
            flow.url = url;
            flow.rev = rev;
        }
    }

    pub fn mark_messages_truncated(&mut self, id: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.messages_truncated = true;
            flow.rev = rev;
        }
    }

    pub fn replace_request(&mut self, id: u64, headers: Vec<(String, String)>, body: Vec<u8>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.request_headers) + flow.request_body.len();
        let new_size = headers_size(&headers) + body.len();
        flow.request_headers = headers;
        flow.request_body = body;
        flow.request_spill = None;
        flow.set_request_expired(None);
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old) + new_size;
        self.bytes = self.bytes.saturating_sub(old) + new_size;
        self.spill_flow_if_needed(id, crate::clock::now());
    }

    pub fn replace_response(
        &mut self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.response_headers) + flow.response_body.len();
        let new_size = headers_size(&headers) + body.len();
        flow.status = Some(status);
        flow.response_headers = headers;
        flow.response_body = body;
        flow.response_spill = None;
        flow.set_response_expired(None);
        flow.response_truncated = false;
        if flow.response_at.is_none() {
            flow.response_at = Some(crate::clock::now());
        }
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old) + new_size;
        self.bytes = self.bytes.saturating_sub(old) + new_size;
        self.spill_flow_if_needed(id, crate::clock::now());
        self.evict(id);
    }

    pub fn clear_response(&mut self, id: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.response_headers) + flow.response_body.len();
        flow.status = None;
        flow.response_at = None;
        flow.response_headers.clear();
        flow.response_body.clear();
        flow.response_spill = None;
        flow.set_response_expired(None);
        flow.response_truncated = false;
        flow.set_response_encoding_error(None);
        flow.response_bytes = 0;
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old);
        self.bytes = self.bytes.saturating_sub(old);
    }

    /// Drops every row that arrived from `source`, including pinned ones.
    pub fn drop_relay_source(&mut self, source: &str) -> usize {
        let doomed: Vec<u64> = self
            .flows
            .iter()
            .filter(|flow| flow.relay_source() == Some(source))
            .map(|flow| flow.id)
            .collect();
        let count = doomed.len();
        self.drop_ids(&doomed);
        count
    }

    /// Replaces the rows for one share. A remote id that is already present keeps
    /// its local id. Rows from other shares and from this computer stay.
    pub fn sync_relay_share(&mut self, source: &str, drafts: Vec<RelayDraft>) {
        let incoming: HashSet<u64> = drafts.iter().map(|draft| draft.remote_id).collect();
        let doomed: Vec<u64> = self
            .flows
            .iter()
            .filter(|flow| {
                flow.relay_source() == Some(source)
                    && flow
                        .relay_remote_id()
                        .is_some_and(|remote| !incoming.contains(&remote))
            })
            .map(|flow| flow.id)
            .collect();
        self.drop_ids(&doomed);
        let label = relay_label(source);
        for draft in drafts {
            let remote_id = draft.remote_id;
            if let Some(id) = self.relay_local_id(source, remote_id) {
                self.write_relay_flow(id, source, &label, draft);
            } else {
                let id = self.open(FlowDraft {
                    protocol: draft.protocol,
                    method: if draft.method.is_empty() {
                        "GET".to_string()
                    } else {
                        draft.method.clone()
                    },
                    host: draft.host.clone(),
                    path: if draft.path.is_empty() {
                        "/".to_string()
                    } else {
                        draft.path.clone()
                    },
                    url: draft.url.clone(),
                    request_headers: Vec::new(),
                });
                self.write_relay_flow(id, source, &label, draft);
            }
        }
        self.evict(u64::MAX);
    }

    /// Fills a row after `PUT /s/{id}/flows/{remote_id}.json`. Missing rows are
    /// left alone; the stored share document still serves the page.
    pub fn apply_relay_body(
        &mut self,
        source: &str,
        remote_id: u64,
        request: Vec<u8>,
        response: Vec<u8>,
        messages: Vec<Message>,
    ) -> bool {
        let Some(id) = self.relay_local_id(source, remote_id) else {
            return false;
        };
        let Some(flow) = self.get(id) else {
            return false;
        };
        let request_headers = flow.request_headers.clone();
        let response_headers = flow.response_headers.clone();
        let status = flow.status.unwrap_or(200);
        self.replace_request(id, request_headers, request);
        self.replace_response(id, status, response_headers, response);
        if !messages.is_empty() {
            if let Some(flow) = self.get_mut_touch(id) {
                flow.messages.clear();
                flow.messages_truncated = false;
            }
            for message in messages {
                self.add_message(id, message.direction, message.kind, message.text);
            }
        }
        true
    }

    fn relay_local_id(&self, source: &str, remote_id: u64) -> Option<u64> {
        self.flows.iter().find_map(|flow| {
            (flow.relay_source() == Some(source) && flow.relay_remote_id() == Some(remote_id))
                .then_some(flow.id)
        })
    }

    fn drop_ids(&mut self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let drop_set: HashSet<u64> = ids.iter().copied().collect();
        let before = self.flows.len();
        self.flows.retain(|flow| {
            if drop_set.contains(&flow.id) {
                self.bytes = self.bytes.saturating_sub(flow.accounted);
                if flow.is_marker() {
                    self.marker_count = self.marker_count.saturating_sub(1);
                }
                false
            } else {
                true
            }
        });
        if self.flows.len() != before {
            self.id_index.clear();
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        self.next_rev += 1;
    }

    fn write_relay_flow(&mut self, id: u64, source: &str, label: &str, draft: RelayDraft) {
        self.next_rev += 1;
        let rev = self.next_rev;
        {
            let Some(flow) = self.get_mut_touch(id) else {
                return;
            };
            let old = headers_size(&flow.request_headers)
                + flow.request_body.len()
                + headers_size(&flow.response_headers)
                + flow.response_body.len();
            let started = flow.started;
            flow.protocol = draft.protocol;
            flow.method = if draft.method.is_empty() {
                "GET".to_string()
            } else {
                draft.method
            };
            flow.host = draft.host;
            flow.path = if draft.path.is_empty() {
                "/".to_string()
            } else {
                draft.path
            };
            flow.url = if draft.url.is_empty() {
                if flow.host.is_empty() {
                    flow.path.clone()
                } else {
                    format!("http://{}{}", flow.host, flow.path)
                }
            } else {
                draft.url
            };
            flow.client_ip = label.to_string();
            flow.set_relay_source(Some(source.to_string()));
            flow.set_relay_remote_id(Some(draft.remote_id));
            flow.status = draft.status;
            flow.error = draft.error.filter(|text| !text.is_empty());
            flow.request_headers = draft.request_headers;
            flow.response_headers = draft.response_headers;
            flow.request_body = draft.request_body;
            flow.response_body = draft.response_body;
            flow.request_spill = None;
            flow.response_spill = None;
            flow.set_request_expired(None);
            flow.set_response_expired(None);
            flow.request_truncated = false;
            flow.response_truncated = false;
            flow.request_bytes = draft.request_bytes;
            flow.response_bytes = draft.response_bytes;
            flow.comment = draft.comment;
            flow.rule_hit = draft.rule_hit;
            flow.messages.clear();
            flow.messages_truncated = false;
            let mut used = 0usize;
            for message in draft.messages {
                if flow.messages.len() >= 200 || used >= 256 * 1024 {
                    flow.messages_truncated = true;
                    break;
                }
                used += message.text.len();
                flow.messages.push(message);
            }
            flow.response_at = draft.ttfb.map(|delta| started + delta);
            flow.finished_at = Some(started + draft.total.unwrap_or_default());
            flow.rev = rev;
            let new_size = headers_size(&flow.request_headers)
                + flow.request_body.len()
                + headers_size(&flow.response_headers)
                + flow.response_body.len();
            flow.accounted = flow.accounted.saturating_sub(old) + new_size;
            self.bytes = self.bytes.saturating_sub(old) + new_size;
        }
        self.spill_flow_if_needed(id, crate::clock::now());
    }

    /// Pins until [`PIN_CAP`]. Returns false when the flow is missing or the cap is full.
    /// Pinned flows promote any spilled bodies back to inline memory so segment rotation
    /// cannot expire them.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        self.ensure_id_index_if_unsorted();
        if pinned {
            let count = self.flows.iter().filter(|flow| flow.pinned).count();
            let Some(idx) = self.index_of(id) else {
                return false;
            };
            if self.flows[idx].pinned {
                return true;
            }
            if count >= PIN_CAP {
                return false;
            }
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            let (req_spill, res_spill) = {
                let flow = &mut self.flows[idx];
                flow.pinned = true;
                flow.rev = rev;
                (flow.request_spill.take(), flow.response_spill.take())
            };
            let mut added = 0usize;
            if let Some(sref) = req_spill {
                match self.spill.read(sref) {
                    Some(bytes) => {
                        added += bytes.len();
                        self.flows[idx].request_body = bytes;
                    }
                    None => {
                        self.flows[idx].set_request_expired(Some(sref.len as usize));
                    }
                }
            }
            if let Some(sref) = res_spill {
                match self.spill.read(sref) {
                    Some(bytes) => {
                        added += bytes.len();
                        self.flows[idx].response_body = bytes;
                    }
                    None => {
                        self.flows[idx].set_response_expired(Some(sref.len as usize));
                    }
                }
            }
            if added > 0 {
                self.flows[idx].accounted += added;
                self.bytes += added;
            }
            true
        } else if let Some(idx) = self.index_of(id) {
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            let flow = &mut self.flows[idx];
            flow.pinned = false;
            flow.rev = rev;
            self.spill_flow_if_needed(id, crate::clock::now());
            true
        } else {
            false
        }
    }

    /// Spills inside the session lock. The proxy uses [`Session::begin_finish`] so
    /// the `pwrite` does not block other flows; tests keep this path.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_finished(&mut self, id: u64) {
        self.mark_finished_at(id, crate::clock::now());
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_finished_at(&mut self, id: u64, now: SystemTime) {
        self.spill.gc(now);
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if flow.finished_at.is_none() {
                flow.finished_at = Some(now);
            }
            flow.rev = rev;
        }
        self.spill_flow_if_needed(id, now);
    }

    /// Marks `id` finished and prepares oversized bodies so the caller can `pwrite`
    /// them without holding the session. Inline bodies remain readable in memory
    /// until [`Session::commit_finish`] succeeds on an unpinned flow.
    pub fn begin_finish(&mut self, id: u64, now: SystemTime) -> FinishSpill {
        self.spill.gc(now);
        self.next_rev += 1;
        let rev = self.next_rev;
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return FinishSpill { writes: Vec::new() };
        };
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let inline_cap = self.spill.inline_cap;
        let (request, response) = {
            let flow = &mut self.flows[idx];
            if flow.finished_at.is_none() {
                flow.finished_at = Some(now);
            }
            flow.rev = rev;
            if flow.pinned {
                return FinishSpill { writes: Vec::new() };
            }
            let request = (flow.request_spill.is_none() && flow.request_body.len() > inline_cap)
                .then(|| flow.request_body.clone());
            let response = (flow.response_spill.is_none() && flow.response_body.len() > inline_cap)
                .then(|| flow.response_body.clone());
            (request, response)
        };
        let mut writes = Vec::new();
        if let Some(data) = request
            && let Some(slot) = self.spill.reserve(data.len(), now)
        {
            writes.push(SpillWrite::from_reserved(slot, data, rev, true));
        }
        if let Some(data) = response
            && let Some(slot) = self.spill.reserve(data.len(), now)
        {
            writes.push(SpillWrite::from_reserved(slot, data, rev, false));
        }
        FinishSpill { writes }
    }

    /// Attaches spill refs after the out-of-lock write and drops inline copies only
    /// when the write succeeded and the flow was not pinned or rewritten in between.
    pub fn commit_finish(&mut self, id: u64, writes: Vec<(SpillWrite, bool)>) {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(id);
        let can_attach = idx.is_some_and(|i| !self.flows[i].pinned);
        for (write, ok) in writes.iter().rev() {
            let body_unchanged = idx.is_some_and(|i| spill_write_matches(&self.flows[i], write));
            if !*ok || !can_attach || !body_unchanged {
                self.spill
                    .rewind_if_tail(write.segment_id, write.offset, write.len);
            }
        }
        let Some(idx) = idx else {
            return;
        };
        if !can_attach {
            return;
        }
        for (write, ok) in writes {
            if !ok {
                continue;
            }
            let flow = &mut self.flows[idx];
            if !spill_write_matches(flow, &write) {
                continue;
            }
            let sref = SpillRef {
                segment_id: write.segment_id,
                offset: write.offset,
                len: write.len,
            };
            let freed = if write.request {
                let len = flow.request_body.len();
                flow.request_body = Vec::new();
                flow.request_spill = Some(sref);
                len
            } else {
                let len = flow.response_body.len();
                flow.response_body = Vec::new();
                flow.response_spill = Some(sref);
                len
            };
            flow.accounted = flow.accounted.saturating_sub(freed);
            self.bytes = self.bytes.saturating_sub(freed);
        }
    }

    /// Removes expired spill segments whose last write is older than [`SPILL_SEGMENT_TTL`].
    /// Returns `true` if any segment file was unlinked.
    pub fn gc_spill(&mut self, now: SystemTime) -> bool {
        self.spill.gc(now)
    }

    fn spill_flow_if_needed(&mut self, id: u64, now: SystemTime) {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return;
        };
        let inline_cap = self.spill.inline_cap;
        let (req_to_spill, res_to_spill) = {
            let flow = &self.flows[idx];
            if flow.pinned || flow.finished_at.is_none() {
                return;
            }
            (
                flow.request_spill.is_none() && flow.request_body.len() > inline_cap,
                flow.response_spill.is_none() && flow.response_body.len() > inline_cap,
            )
        };
        if req_to_spill {
            let body = self.flows[idx].request_body.clone();
            if let Some(sref) = self.spill.write(&body, now) {
                let flow = &mut self.flows[idx];
                let freed = flow.request_body.len();
                flow.request_body = Vec::new();
                flow.request_spill = Some(sref);
                flow.accounted = flow.accounted.saturating_sub(freed);
                self.bytes = self.bytes.saturating_sub(freed);
            }
        }
        if res_to_spill {
            let body = self.flows[idx].response_body.clone();
            if let Some(sref) = self.spill.write(&body, now) {
                let flow = &mut self.flows[idx];
                let freed = flow.response_body.len();
                flow.response_body = Vec::new();
                flow.response_spill = Some(sref);
                flow.accounted = flow.accounted.saturating_sub(freed);
                self.bytes = self.bytes.saturating_sub(freed);
            }
        }
    }

    pub fn set_started(&mut self, id: u64, started: SystemTime) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.started = started;
            flow.rev = rev;
        }
    }

    /// Restores timing and wire sizes after an import. `None` byte counts fall
    /// back to the stored body length. Timestamps overwrite the ones `set_response`
    /// and `mark_finished` just wrote.
    pub fn restore_imported(
        &mut self,
        id: u64,
        response_at: Option<SystemTime>,
        finished_at: Option<SystemTime>,
        request_bytes: Option<u64>,
        response_bytes: Option<u64>,
    ) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        if let Some(at) = response_at {
            flow.response_at = Some(at);
        }
        if let Some(at) = finished_at {
            flow.finished_at = Some(at);
        }
        let req_len = flow
            .request_spill
            .map(|sref| sref.len as u64)
            .unwrap_or(flow.request_body.len() as u64);
        let res_len = flow
            .response_spill
            .map(|sref| sref.len as u64)
            .unwrap_or(flow.response_body.len() as u64);
        flow.request_bytes = request_bytes.unwrap_or(req_len);
        flow.response_bytes = response_bytes.unwrap_or(res_len);
        flow.rev = rev;
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn flows(&self) -> Vec<Flow> {
        self.flows_matching("")
    }

    /// Flows that match `filter`, oldest first, with spilled bodies hydrated from disk.
    /// An empty filter is the whole session. Live callers plan outside the lock.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn flows_matching(&self, filter: &str) -> Vec<Flow> {
        self.matching_with_previous_start(filter)
            .into_iter()
            .filter_map(|(id, _)| self.hydrated(id))
            .collect()
    }

    /// Hydrates a single flow only if it matches `filter`.
    pub fn hydrated_matching(&self, id: u64, filter: &str) -> Option<Flow> {
        let flow = self.get(id)?;
        let query = FlowQuery::parse(filter);
        let active_marker = if query.needs_marker() {
            self.active_marker_for(id)
        } else {
            None
        };
        let mut now = None;
        if !query.matches(flow, active_marker, &self.spill, &mut now) {
            return None;
        }
        self.hydrated(id)
    }

    /// Returns the label of the active timeline marker for `target_id`
    /// (the marker itself if `target_id` is a marker, or the most recent preceding marker).
    pub fn active_marker_for(&self, target_id: u64) -> Option<&str> {
        let mut current: Option<&str> = None;
        for flow in &self.flows {
            if flow.is_marker() {
                current = Some(flow.path.as_str());
            }
            if flow.id == target_id {
                return current;
            }
        }
        None
    }

    /// Counts non-marker flows belonging to the timeline section started by marker `marker_id`.
    pub fn flows_in_marker_section(&self, marker_id: u64) -> usize {
        let mut inside = false;
        let mut count = 0usize;
        for flow in &self.flows {
            if flow.id == marker_id {
                if !flow.is_marker() {
                    return 0;
                }
                inside = true;
                continue;
            }
            if inside {
                if flow.is_marker() {
                    break;
                }
                count += 1;
            }
        }
        count
    }

    pub fn clear(&mut self) {
        self.next_rev += 1;
        self.clear_undo = None;
        self.flows.clear();
        self.flows.shrink_to_fit();
        self.ids_unsorted = false;
        self.id_index.clear();
        self.marker_count = 0;
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.spill.clear();
        self.bytes = 0;
        self.dropped = 0;
        self.cached_total = None;
        trim_memory();
    }

    /// Clears all flows into a temporary 5-second undo slot.
    /// Returns the number of flows stashed (`0` if the session was already empty).
    pub fn clear_with_undo(&mut self) -> usize {
        self.clear_with_undo_at(crate::clock::now(), CLEAR_UNDO_TTL)
    }

    pub fn clear_with_undo_at(&mut self, now: SystemTime, ttl: Duration) -> usize {
        let count = self.flows.len();
        if count == 0 {
            self.expire_clear_undo_at(now);
            return 0;
        }
        self.clear_undo = None;
        self.next_rev += 1;
        self.bytes = 0;
        self.ids_unsorted = false;
        self.id_index.clear();
        self.marker_count = 0;
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        let snapshot = ClearUndoSnapshot {
            flows: std::mem::take(&mut self.flows),
            dropped: std::mem::take(&mut self.dropped),
            cached_total: self.cached_total.take(),
            expires_at: now + ttl,
        };
        self.clear_undo = Some(snapshot);
        count
    }

    /// Restores stashed flows if still within the undo window, merging with any
    /// new flows that arrived after clear without ID collisions.
    pub fn undo_clear(&mut self) -> usize {
        self.undo_clear_at(crate::clock::now())
    }

    pub fn undo_clear_at(&mut self, now: SystemTime) -> usize {
        let Some(mut snapshot) = self.clear_undo.take() else {
            return 0;
        };
        if now >= snapshot.expires_at {
            if self.flows.is_empty() {
                self.spill.clear();
            }
            trim_memory();
            return 0;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        let restored = if self.flows.is_empty() {
            let count = snapshot.flows.len();
            for flow in &mut snapshot.flows {
                self.next_id = self.next_id.max(flow.id);
                flow.rev = rev;
            }
            self.flows = snapshot.flows;
            count
        } else {
            self.ensure_id_index_if_unsorted();
            let mut merged = VecDeque::with_capacity(snapshot.flows.len() + self.flows.len());
            let mut remapped = false;
            let count = snapshot.flows.len();
            for mut flow in snapshot.flows {
                if self.index_of(flow.id).is_some() {
                    self.next_id += 1;
                    flow.id = self.next_id;
                    remapped = true;
                } else {
                    self.next_id = self.next_id.max(flow.id);
                }
                flow.rev = rev;
                merged.push_back(flow);
            }
            if !remapped
                && is_strictly_ascending_flows(&merged)
                && is_strictly_ascending_flows(&self.flows)
            {
                self.flows = merge_ascending_flows(merged, std::mem::take(&mut self.flows));
            } else {
                merged.extend(self.flows.drain(..));
                self.flows = merged;
            }
            count
        };
        self.recompute_bookkeeping();
        self.dropped = self.dropped.saturating_add(snapshot.dropped);
        if let Some(old_total) = snapshot.cached_total {
            self.cached_total = Some(old_total.saturating_add(self.cached_total.unwrap_or(0)));
        }
        restored
    }

    /// Drops the stashed undo snapshot once its deadline has passed.
    pub fn expire_clear_undo(&mut self) -> bool {
        self.expire_clear_undo_at(crate::clock::now())
    }

    pub fn expire_clear_undo_at(&mut self, now: SystemTime) -> bool {
        let expired = self
            .clear_undo
            .as_ref()
            .is_some_and(|snapshot| now >= snapshot.expires_at);
        if !expired {
            return false;
        }
        self.clear_undo = None;
        if self.flows.is_empty() {
            self.spill.clear();
        }
        trim_memory();
        true
    }

    #[cfg(test)]
    pub fn has_clear_undo_at(&self, now: SystemTime) -> Option<usize> {
        self.clear_undo
            .as_ref()
            .filter(|snapshot| now < snapshot.expires_at)
            .map(|snapshot| snapshot.flows.len())
    }

    /// Removes all unpinned flows while keeping pinned flows intact.
    /// Cleared unpinned flows remain recoverable via [`Self::undo_clear`] during `CLEAR_UNDO_TTL`.
    /// Returns the number of flows removed.
    pub fn clear_unpinned(&mut self) -> usize {
        self.clear_unpinned_with_undo_at(crate::clock::now(), CLEAR_UNDO_TTL)
    }

    pub fn clear_unpinned_with_undo_at(&mut self, now: SystemTime, ttl: Duration) -> usize {
        if self.flows.is_empty() {
            self.expire_clear_undo_at(now);
            return 0;
        }
        let mut stashed_flows = VecDeque::new();
        let mut kept_flows = VecDeque::with_capacity(self.flows.len());
        for flow in self.flows.drain(..) {
            if flow.pinned {
                kept_flows.push_back(flow);
            } else {
                stashed_flows.push_back(flow);
            }
        }
        self.flows = kept_flows;
        let removed = stashed_flows.len();
        if removed == 0 {
            self.expire_clear_undo_at(now);
            return 0;
        }
        self.clear_undo = None;
        self.next_rev += 1;
        self.flows.shrink_to_fit();
        self.recompute_bookkeeping();
        let dropped = std::mem::take(&mut self.dropped);
        let stashed_total = self.cached_total.map(|total| {
            let kept = total.saturating_sub(removed);
            self.cached_total = Some(kept);
            removed
        });
        self.clear_undo = Some(ClearUndoSnapshot {
            flows: stashed_flows,
            dropped,
            cached_total: stashed_total,
            expires_at: now + ttl,
        });
        trim_memory();
        removed
    }
}

fn is_strictly_ascending_flows(flows: &VecDeque<Flow>) -> bool {
    let mut prev: Option<u64> = None;
    for flow in flows {
        if prev.is_some_and(|p| flow.id <= p) {
            return false;
        }
        prev = Some(flow.id);
    }
    true
}

fn merge_ascending_flows(mut left: VecDeque<Flow>, mut right: VecDeque<Flow>) -> VecDeque<Flow> {
    let mut out = VecDeque::with_capacity(left.len() + right.len());
    while let (Some(l), Some(r)) = (left.front(), right.front()) {
        if l.id <= r.id {
            out.push_back(left.pop_front().unwrap());
        } else {
            out.push_back(right.pop_front().unwrap());
        }
    }
    out.extend(left);
    out.extend(right);
    out
}

/// Hints to the OS allocator to release freed and purgeable pages back to the kernel.
pub fn trim_memory() {
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize);
        }
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0);
    }
}

impl Session {
    pub fn set_comment(&mut self, id: u64, comment: impl Into<String>) -> bool {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return false;
        };
        flow.comment = comment.into().trim().to_string();
        flow.rev = rev;
        true
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn set_rule_hit(&mut self, id: u64, hit: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.rule_hit = hit.into();
            flow.rev = rev;
        }
    }

    pub fn set_rule_hit_details(
        &mut self,
        id: u64,
        hit: impl Into<String>,
        mut hits: Vec<RuleHit>,
    ) {
        hits.truncate(MAX_RULE_HITS);
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.rule_hit = hit.into();
            flow.rule_hits = hits;
            flow.rev = rev;
        }
    }

    pub fn append_rule_hit(&mut self, id: u64, rule_hit: RuleHit) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if !rule_hit.verb.is_empty()
                && !flow
                    .rule_hit
                    .split_whitespace()
                    .any(|token| token == rule_hit.verb)
            {
                if flow.rule_hit.is_empty() {
                    flow.rule_hit = rule_hit.verb.clone();
                } else {
                    flow.rule_hit.push(' ');
                    flow.rule_hit.push_str(&rule_hit.verb);
                }
            }
            if !flow.rule_hits.contains(&rule_hit) && flow.rule_hits.len() < MAX_RULE_HITS {
                flow.rule_hits.push(rule_hit);
            }
            flow.rev = rev;
        }
    }

    #[cfg(test)]
    pub fn ttfb(&self, id: u64) -> Option<Duration> {
        let flow = self.get(id)?;
        flow.response_at?.duration_since(flow.started).ok()
    }

    #[cfg(test)]
    pub fn duration(&self, id: u64) -> Option<Duration> {
        let flow = self.get(id)?;
        flow.finished_at?.duration_since(flow.started).ok()
    }

    pub fn set_protocol(&mut self, id: u64, protocol: Protocol) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.protocol = protocol;
            flow.rev = rev;
        }
    }

    pub fn set_encoding_error(&mut self, id: u64, direction: Direction, error: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.rev = rev;
        let err = Some(error.into());
        match direction {
            Direction::Request => flow.set_request_encoding_error(err),
            Direction::Response => flow.set_response_encoding_error(err),
        }
    }

    /// Appends decompressed bytes. Returns whether this direction is now truncated.
    pub fn append_body(&mut self, id: u64, direction: Direction, data: &[u8]) -> bool {
        self.append_body_capped(id, direction, data, BODY_CAP)
    }

    /// Appends captured bytes up to `cap` bytes without marking `truncated` when `cap == 0`.
    pub fn append_body_capped(
        &mut self,
        id: u64,
        direction: Direction,
        data: &[u8],
        cap: usize,
    ) -> bool {
        let cap = cap.min(BODY_CAP);
        if cap == 0 {
            return false;
        }
        if data.is_empty() {
            return self
                .get(id)
                .map(|flow| match direction {
                    Direction::Request => flow.request_truncated,
                    Direction::Response => flow.response_truncated,
                })
                .unwrap_or(false);
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return false;
        };
        flow.rev = rev;
        let (buf, truncated) = match direction {
            Direction::Request => (&mut flow.request_body, &mut flow.request_truncated),
            Direction::Response => (&mut flow.response_body, &mut flow.response_truncated),
        };
        if *truncated || buf.len() >= cap {
            *truncated = true;
            return true;
        }
        let room = cap - buf.len();
        let take = room.min(data.len());
        buf.extend_from_slice(&data[..take]);
        let overflow = take < data.len();
        if overflow {
            *truncated = true;
        }
        let added = take;
        flow.accounted += added;
        let truncated_now = *truncated;
        self.bytes += added;
        self.evict(id);
        truncated_now
    }

    pub fn get(&self, id: u64) -> Option<&Flow> {
        let idx = self.index_of(id)?;
        self.flows.get(idx)
    }

    /// Prepares a [`Flow`] snapshot and open spill handles so disk `pread` can run outside the session lock.
    pub fn deferred_hydration(&self, id: u64) -> Option<DeferredFlowHydration> {
        let mut flow = self.get(id)?.clone();
        let req_spill = if let Some(sref) = flow.request_spill {
            match self.spill.reader(sref) {
                Some(io) => Some((sref, io)),
                None => {
                    flow.set_request_expired(Some(sref.len as usize));
                    None
                }
            }
        } else {
            None
        };
        let res_spill = if let Some(sref) = flow.response_spill {
            match self.spill.reader(sref) {
                Some(io) => Some((sref, io)),
                None => {
                    flow.set_response_expired(Some(sref.len as usize));
                    None
                }
            }
        } else {
            None
        };
        Some(DeferredFlowHydration {
            flow,
            req_spill,
            res_spill,
        })
    }

    /// Clones flow `id` and loads any spilled request/response bodies from the
    /// temporary segment store. If a segment was rotated or expired, sets
    /// `request_expired` / `response_expired` to the original byte length.
    pub fn hydrated(&self, id: u64) -> Option<Flow> {
        let mut flow = self.get(id)?.clone();
        if let Some(sref) = flow.request_spill {
            match self.spill.read(sref) {
                Some(bytes) => flow.request_body = bytes,
                None => flow.set_request_expired(Some(sref.len as usize)),
            }
        }
        if let Some(sref) = flow.response_spill {
            match self.spill.read(sref) {
                Some(bytes) => flow.response_body = bytes,
                None => flow.set_response_expired(Some(sref.len as usize)),
            }
        }
        Some(flow)
    }

    /// Clones inline bytes or prepares an unlocked spill descriptor for one flow direction.
    pub fn plan_body_read(&self, id: u64, direction: Direction) -> Option<BodyReadPlan> {
        let flow = self.get(id)?;
        if flow.is_marker() {
            return None;
        }
        let (inline, spill) = match direction {
            Direction::Request => (&flow.request_body, flow.request_spill),
            Direction::Response => (&flow.response_body, flow.response_spill),
        };
        if !inline.is_empty() {
            return Some(BodyReadPlan::Inline(inline.clone()));
        }
        if let Some(sref) = spill {
            return match self.spill.reader(sref) {
                Some(io) => Some(BodyReadPlan::Spill(io)),
                None => Some(BodyReadPlan::Inline(Vec::new())),
            };
        }
        Some(BodyReadPlan::Inline(Vec::new()))
    }

    pub fn set_method(&mut self, id: u64, method: impl Into<String>) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        let next = method.into().trim().to_ascii_uppercase();
        if next.is_empty() || self.flows[idx].method == next {
            return false;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let flow = &mut self.flows[idx];
        flow.method = next;
        flow.rev = rev;
        true
    }

    /// Replaces the rows the web view is showing. A summary does not erase a
    /// body already filled for that id. Desktop capture does not call this.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn replace_cached_views(&mut self, rows: Vec<CachedFlowView>) {
        let order_same = self.flows.len() == rows.len()
            && self.flows.iter().zip(&rows).all(|(f, r)| f.id == r.id);
        let mut old_by_id: FxHashMap<u64, Flow> = if self.flows.is_empty() {
            FxHashMap::default()
        } else {
            let mut map = FxHashMap::default();
            map.reserve(self.flows.len());
            for flow in self.flows.drain(..) {
                map.insert(flow.id, flow);
            }
            map
        };
        let mut next = VecDeque::with_capacity(rows.len());
        let mut max_id = 0_u64;
        let mut any_rev_changed = false;
        for row in rows {
            max_id = max_id.max(row.id);
            let mut flow = old_by_id
                .remove(&row.id)
                .unwrap_or_else(|| blank_cached_flow(row.id));
            if !same_cached_view(&flow, &row) {
                self.next_rev += 1;
                flow.rev = self.next_rev;
                any_rev_changed = true;
            }
            flow.set_cached_server_rev(row.rev);
            flow.protocol = row.protocol;
            flow.method = row.method;
            flow.host = row.host;
            flow.path = row.path;
            flow.url = row.url;
            flow.client_ip = row.client_ip;
            flow.conn_info = row.conn_info.into();
            flow.status = row.status;
            flow.error = row.error;
            flow.started = row.started;
            flow.response_at = row.response_at;
            flow.finished_at = row.finished_at;
            flow.request_bytes = row.request_bytes;
            flow.response_bytes = row.response_bytes;
            flow.pinned = row.pinned;
            flow.rule_hit = row.rule_hit;
            flow.rule_hits = row.rule_hits;
            flow.comment = row.comment;
            flow.set_relay_source(row.relay_source);
            next.push_back(flow);
        }
        if !order_same {
            self.next_rev += 1;
        }
        self.flows = next;
        let prev_epoch = self.prefix_epoch;
        self.recompute_bookkeeping();
        if order_same && !any_rev_changed {
            self.prefix_epoch = prev_epoch;
        }
        self.next_id = self.next_id.max(max_id.saturating_add(1));
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn set_cached_total(&mut self, total: Option<usize>) {
        if self.cached_total != total {
            self.cached_total = total;
            self.next_rev += 1;
        }
    }

    /// True when `id` is in the web cache and either has not loaded detail yet
    /// or its server `rev` advanced since the last [`Session::fill_cached_detail`].
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn cached_needs_detail(&self, id: u64) -> bool {
        self.get(id).is_some_and(Flow::detail_pending)
    }

    /// Removes a stale web-cache entry after the server returns `404`.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn drop_cached_flow(&mut self, id: u64) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_cached_view() {
            return false;
        }
        let was_marker = self.flows[idx].is_marker();
        self.flows.remove(idx);
        if was_marker {
            self.marker_count = self.marker_count.saturating_sub(1);
        }
        self.id_index.clear();
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.next_rev += 1;
        true
    }

    /// Stores one detail payload. Advances `rev` when payload or pending state changes.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn fill_cached_detail(&mut self, detail: CachedFlowDetail) -> Option<u64> {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(detail.id)?;
        let detail_changed;
        {
            let flow = &mut self.flows[idx];
            if detail.rev > 0
                && flow
                    .cached_detail_rev()
                    .is_some_and(|prev| detail.rev < prev)
            {
                return Some(flow.rev);
            }
            let same = flow.request_headers == detail.request_headers
                && flow.response_headers == detail.response_headers
                && flow.request_body == detail.request_body
                && flow.response_body == detail.response_body
                && flow.request_truncated == detail.request_truncated
                && flow.response_truncated == detail.response_truncated
                && flow.request_encoding_error() == detail.request_encoding_error.as_deref()
                && flow.response_encoding_error() == detail.response_encoding_error.as_deref()
                && flow.request_expired() == detail.request_expired
                && flow.response_expired() == detail.response_expired
                && flow.messages == detail.messages
                && flow.messages_truncated == detail.messages_truncated;
            let was_unloaded = flow.detail_unloaded();
            let was_pending = flow.detail_pending();
            if detail.rev > 0 {
                let next_server_rev = flow.cached_server_rev().max(detail.rev);
                flow.set_cached_server_rev(next_server_rev);
                flow.set_cached_detail_rev(Some(detail.rev));
            } else {
                let server_rev = flow.cached_server_rev();
                flow.set_cached_detail_rev(Some(server_rev));
            }
            let now_unloaded = flow.detail_unloaded();
            let now_pending = flow.detail_pending();
            if !same {
                flow.request_headers = detail.request_headers;
                flow.response_headers = detail.response_headers;
                flow.request_body = detail.request_body;
                flow.response_body = detail.response_body;
                flow.request_truncated = detail.request_truncated;
                flow.response_truncated = detail.response_truncated;
                flow.set_request_encoding_error(detail.request_encoding_error);
                flow.set_response_encoding_error(detail.response_encoding_error);
                flow.set_request_expired(detail.request_expired);
                flow.set_response_expired(detail.response_expired);
                flow.messages = detail.messages;
                flow.messages_truncated = detail.messages_truncated;
            }
            detail_changed = !same || was_pending != now_pending || was_unloaded != now_unloaded;
        }
        if detail_changed {
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            self.flows[idx].rev = rev;
        }
        Some(self.flows[idx].rev)
    }

    pub fn len(&self) -> usize {
        self.cached_total.unwrap_or(self.flows.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops the given flow IDs from the session without touching any external store.
    pub fn remove_ids(&mut self, ids: &[u64]) {
        self.drop_ids(ids);
    }

    /// Iterates flows directly from internal slices with zero disk hydration.
    pub fn iter_flows(&self) -> impl Iterator<Item = &Flow> {
        let (front, back) = self.flows.as_slices();
        front.iter().chain(back.iter())
    }

    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, Flow> {
        self.flows.iter()
    }

    pub fn memory_bytes(&self) -> usize {
        self.bytes
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn ids_matching(&self, filter: &str) -> Vec<u64> {
        self.matching_with_previous_start(filter)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// Splits a filter into metadata hits and spill probes. [`FilterPlan::finish`]
    /// reads spilled bodies without the session lock.
    pub fn plan_filter(&self, filter: &str) -> FilterPlan {
        self.plan_filter_after(filter, 0).0
    }

    /// Plans filtering strictly for flows with `id > after_id` and returns
    /// `(plan, safe_cursor_id)`, where `safe_cursor_id` stops right before the
    /// earliest still-in-flight flow so finished non-matching flows are not
    /// re-scanned on subsequent incremental waits.
    pub fn plan_filter_after(&self, filter: &str, after_id: u64) -> (FilterPlan, u64) {
        let start = if after_id == 0 || self.ids_unsorted {
            0
        } else {
            self.flows.partition_point(|flow| flow.id <= after_id)
        };
        let remaining = self.flows.len().saturating_sub(start);
        let mut safe_cursor = after_id;
        let mut saw_unfinished = self.ids_unsorted;
        let mut advance_cursor = |flow: &Flow| {
            if !saw_unfinished {
                if flow.is_marker() || flow.finished_at.is_some() || flow.error.is_some() {
                    safe_cursor = flow.id;
                } else {
                    saw_unfinished = true;
                }
            }
        };

        if filter.trim().is_empty() {
            let mut out = Vec::with_capacity(remaining);
            let mut previous = None;
            for flow in self.flows.range(start..) {
                advance_cursor(flow);
                if after_id > 0 && flow.id <= after_id {
                    continue;
                }
                out.push((flow.id, previous));
                previous = Some(flow.started);
            }
            return (FilterPlan(FilterPlanInner::ReadyOnly(out)), safe_cursor);
        }
        let query = FlowQuery::parse(filter);
        let need_body = query.needs_body();
        let need_op = query.needs_op();
        let mut current_marker: Option<&str> = if start > 0 && query.needs_marker() {
            self.flows
                .range(..start)
                .rev()
                .find(|flow| flow.is_marker())
                .map(|flow| flow.path.as_str())
        } else {
            None
        };
        if !need_body && !need_op {
            let mut out = Vec::new();
            let mut previous = None;
            let mut now = None;
            for flow in self.flows.range(start..) {
                advance_cursor(flow);
                if flow.is_marker() {
                    current_marker = Some(flow.path.as_str());
                }
                if after_id > 0 && flow.id <= after_id {
                    continue;
                }
                if query.matches_meta(flow, current_marker, &mut now) {
                    out.push((flow.id, previous));
                    previous = Some(flow.started);
                }
            }
            return (FilterPlan(FilterPlanInner::ReadyOnly(out)), safe_cursor);
        }
        let mut items = Vec::new();
        let mut now = None;
        for flow in self.flows.range(start..) {
            advance_cursor(flow);
            if flow.is_marker() {
                current_marker = Some(flow.path.as_str());
            }
            if after_id > 0 && flow.id <= after_id {
                continue;
            }
            if !query.matches_meta(flow, current_marker, &mut now) {
                continue;
            }
            self.push_deferred_filter_item(&query, need_body, need_op, flow, &mut items);
        }
        (
            FilterPlan(FilterPlanInner::Deferred { query, items }),
            safe_cursor,
        )
    }

    fn push_deferred_filter_item(
        &self,
        query: &FlowQuery,
        need_body: bool,
        need_op: bool,
        flow: &Flow,
        items: &mut Vec<PlanItem>,
    ) {
        let req_on_disk = flow.request_spill.is_some();
        let res_on_disk = need_body && flow.response_spill.is_some();
        if !req_on_disk && !res_on_disk {
            let req = flow.request_body.as_slice();
            let res = if need_body {
                flow.response_body.as_slice()
            } else {
                &[]
            };
            let messages = if need_body {
                flow.messages.as_slice()
            } else {
                &[]
            };
            if query.matches_payload(&flow.path, req, res, messages) {
                items.push(PlanItem::Ready {
                    id: flow.id,
                    started: flow.started,
                });
            }
            return;
        }
        let req = if req_on_disk {
            flow.request_spill
                .and_then(|sref| self.spill.reader(sref))
                .map(BodySource::File)
                .unwrap_or(BodySource::Empty)
        } else {
            BodySource::Memory(flow.request_body.clone())
        };
        let res = if res_on_disk {
            flow.response_spill
                .and_then(|sref| self.spill.reader(sref))
                .map(BodySource::File)
                .unwrap_or(BodySource::Empty)
        } else if need_body {
            BodySource::Memory(flow.response_body.clone())
        } else {
            BodySource::Empty
        };
        items.push(PlanItem::Probe {
            id: flow.id,
            started: flow.started,
            path: if need_op {
                flow.path.clone()
            } else {
                String::new()
            },
            req,
            res,
            messages: if need_body {
                flow.messages.clone()
            } else {
                Vec::new()
            },
        });
    }

    /// Matching ids, oldest first. The time is when the previous *visible*
    /// flow started. A row the filter hides does not count.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn matching_with_previous_start(&self, filter: &str) -> Vec<(u64, Option<SystemTime>)> {
        self.plan_filter(filter).finish()
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn facets(&self) -> SessionFacets {
        self.facets_matching("")
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn facets_matching(&self, filter: &str) -> SessionFacets {
        if filter.trim().is_empty() {
            return SessionFacets::from_flows(&self.flows);
        }
        let matched = self.plan_filter(filter).finish();
        SessionFacets::from_flows(matched.iter().filter_map(|(id, _)| self.get(*id)))
    }

    #[cfg(test)]
    pub fn filtered_stats(&self, filter: &str) -> FilteredStats {
        let query = FlowQuery::parse(filter);
        let mut current_marker: Option<&str> = None;
        let mut now = None;
        let matching: Vec<&Flow> = self
            .flows
            .iter()
            .filter(|flow| {
                if flow.is_marker() {
                    current_marker = Some(flow.path.as_str());
                }
                query.matches(flow, current_marker, &self.spill, &mut now)
            })
            .collect();
        FilteredStats::from_flows(matching)
    }

    fn evict(&mut self, keep: u64) {
        while self.bytes > SESSION_CAP && self.flows.len() > 1 {
            let removed = if self
                .flows
                .front()
                .is_some_and(|flow| flow.id != keep && !flow.pinned && !flow.is_marker())
            {
                self.flows.pop_front()
            } else {
                let Some(pos) = self
                    .flows
                    .iter()
                    .position(|flow| flow.id != keep && !flow.pinned && !flow.is_marker())
                else {
                    break;
                };
                self.flows.remove(pos)
            };
            if let Some(flow) = removed {
                self.bytes = self.bytes.saturating_sub(flow.accounted);
                self.dropped += 1;
                self.id_index.clear();
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            } else {
                break;
            }
        }
    }
}

fn spill_write_matches(flow: &Flow, write: &SpillWrite) -> bool {
    flow.rev == write.expected_rev
        && if write.request {
            flow.request_spill.is_none() && flow.request_body.len() == write.len as usize
        } else {
            flow.response_spill.is_none() && flow.response_body.len() == write.len as usize
        }
}

/// One body reserved under the session lock and written outside it.
pub struct SpillWrite {
    file: Arc<File>,
    offset: u64,
    len: u32,
    segment_id: u32,
    expected_rev: u64,
    data: Option<Vec<u8>>,
    request: bool,
}

impl SpillWrite {
    fn from_reserved(slot: ReservedSpill, data: Vec<u8>, expected_rev: u64, request: bool) -> Self {
        Self {
            file: slot.file,
            offset: slot.offset,
            len: slot.len,
            segment_id: slot.segment_id,
            expected_rev,
            data: Some(data),
            request,
        }
    }

    fn flush(&mut self) -> bool {
        let Some(data) = self.data.take() else {
            return false;
        };
        write_at(&self.file, &data, self.offset).is_ok()
    }
}

/// Bodies detached by [`Session::begin_finish`]. [`FinishSpill::flush`] does the `pwrite`.
pub struct FinishSpill {
    writes: Vec<SpillWrite>,
}

impl FinishSpill {
    pub fn flush(self) -> Vec<(SpillWrite, bool)> {
        self.writes
            .into_iter()
            .map(|mut write| {
                let ok = write.flush();
                (write, ok)
            })
            .collect()
    }
}

fn headers_size(headers: &[(String, String)]) -> usize {
    headers.iter().map(|(k, v)| k.len() + v.len()).sum()
}

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHABET[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn sextet(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut group = [0u8; 4];
    let mut group_len = 0usize;
    let mut saw_pad = false;
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return None;
        }
        group[group_len] = sextet(byte)?;
        group_len += 1;
        if group_len == 4 {
            let n = (u32::from(group[0]) << 18)
                | (u32::from(group[1]) << 12)
                | (u32::from(group[2]) << 6)
                | u32::from(group[3]);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
            out.push((n & 0xff) as u8);
            group_len = 0;
        }
    }
    match group_len {
        0 => {}
        1 => return None,
        2 => {
            let n = (u32::from(group[0]) << 18) | (u32::from(group[1]) << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        3 => {
            let n = (u32::from(group[0]) << 18)
                | (u32::from(group[1]) << 12)
                | (u32::from(group[2]) << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => unreachable!(),
    }
    Some(out)
}

#[inline(always)]
pub(crate) fn contains_ascii_ignore_case(haystack: &str, needle: &str) -> bool {
    contains_bytes_ascii_ignore_case(haystack.as_bytes(), needle.as_bytes())
}

#[inline(always)]
fn contains_bytes_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else {
        return true;
    };
    if needle.len() > haystack.len() {
        return false;
    }
    let last_start = haystack.len() - needle.len();
    let search_head = &haystack[..=last_start];
    let first_lo = first.to_ascii_lowercase();
    let first_up = first.to_ascii_uppercase();
    let mut offset = 0;
    if first_lo != first_up {
        while let Some(rel) = memchr::memchr2(first_lo, first_up, &search_head[offset..]) {
            let tail_start = offset + rel + 1;
            if haystack[tail_start..tail_start + rest.len()].eq_ignore_ascii_case(rest) {
                return true;
            }
            offset = tail_start;
        }
    } else {
        while let Some(rel) = memchr::memchr(first, &search_head[offset..]) {
            let tail_start = offset + rel + 1;
            if haystack[tail_start..tail_start + rest.len()].eq_ignore_ascii_case(rest) {
                return true;
            }
            offset = tail_start;
        }
    }
    false
}

fn starts_with_ignore_ascii(text: &str, prefix: &str) -> bool {
    let text = text.as_bytes();
    let prefix = prefix.as_bytes();
    text.len() >= prefix.len()
        && text
            .iter()
            .zip(prefix)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
}

/// `*.suffix` matches `suffix` or a host that ends in `.suffix`. The byte before
/// the suffix must be a dot, so `notexample.com` does not match `*.example.com`.
fn ends_with_dot_suffix(host: &str, suffix: &str) -> bool {
    let host = host.as_bytes();
    let suffix = suffix.as_bytes();
    if suffix.is_empty() || host.len() <= suffix.len() {
        return false;
    }
    let dot = host.len() - suffix.len() - 1;
    host[dot] == b'.'
        && host[dot + 1..]
            .iter()
            .zip(suffix)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
}

#[inline(always)]
fn bytes_contain(bytes: &[u8], keyword: &str) -> bool {
    contains_bytes_ascii_ignore_case(bytes, keyword.as_bytes())
}

fn body_group_matches(req: &[u8], res: &[u8], messages: &[Message], group: &[String]) -> bool {
    group.iter().any(|keyword| {
        bytes_contain(req, keyword)
            || bytes_contain(res, keyword)
            || messages.iter().any(|msg| {
                contains_ascii_ignore_case(&msg.text, keyword)
                    || contains_ascii_ignore_case(&msg.kind, keyword)
            })
    })
}

fn body_groups_match(req: &[u8], res: &[u8], messages: &[Message], groups: &[Vec<String>]) -> bool {
    if groups.is_empty() {
        return true;
    }
    groups
        .iter()
        .all(|group| body_group_matches(req, res, messages, group))
}

fn content_type_matches(flow: &Flow, kinds: &[String]) -> bool {
    flow.response_headers
        .iter()
        .chain(flow.request_headers.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .is_some_and(|(_, value)| {
            kinds
                .iter()
                .any(|kind| contains_ascii_ignore_case(value, kind))
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HeaderTerm {
    Pair { name: String, value: String },
    Keyword(String),
}

fn strip_matching_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(s)
}

fn is_header_name_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn split_header_pair(term: &str, sep: char, reject_url_slash: bool) -> Option<(&str, &str)> {
    let (raw_name, raw_val) = term.split_once(sep)?;
    let name = strip_matching_quotes(raw_name.trim());
    let value = strip_matching_quotes(raw_val.trim());
    if !is_header_name_token(name) || (reject_url_slash && value.starts_with("//")) {
        return None;
    }
    Some((name, value))
}

impl HeaderTerm {
    fn parse(raw: &str) -> Self {
        let term = strip_matching_quotes(raw.trim());
        // Prefer `=` over `:` so values containing colons (`x-real-ip=::1`, URLs) keep intact.
        if let Some((name, value)) =
            split_header_pair(term, '=', false).or_else(|| split_header_pair(term, ':', true))
        {
            return Self::Pair {
                name: name.to_string(),
                value: value.to_string(),
            };
        }
        Self::Keyword(term.to_string())
    }

    fn matches(&self, flow: &Flow) -> bool {
        let mut headers = flow
            .request_headers
            .iter()
            .chain(flow.response_headers.iter());
        match self {
            Self::Pair { name, value } => headers.any(|(h_name, h_val)| {
                h_name.eq_ignore_ascii_case(name)
                    && (value.is_empty() || contains_ascii_ignore_case(h_val, value))
            }),
            Self::Keyword(kw) => {
                !kw.is_empty()
                    && headers.any(|(h_name, h_val)| {
                        contains_ascii_ignore_case(h_name, kw)
                            || contains_ascii_ignore_case(h_val, kw)
                    })
            }
        }
    }
}

const METHODS: &[&str] = &[
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT", "TCP", "TLS",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum StatusMatch {
    Exact(u16),
    Class(u16),
    Failed,
}

impl StatusMatch {
    fn parse(token: &str) -> Option<Self> {
        let lower = token.trim().to_ascii_lowercase();
        if lower == "fail" || lower == "失败" || lower == "err" || lower == "error" {
            return Some(Self::Failed);
        }
        if let Some(class) = lower.strip_suffix("xx")
            && class.len() == 1
            && let Ok(digit) = class.parse::<u16>()
            && (1..6).contains(&digit)
        {
            return Some(Self::Class(digit));
        }
        if lower.len() == 3
            && lower.bytes().all(|byte| byte.is_ascii_digit())
            && let Ok(code) = lower.parse::<u16>()
        {
            return Some(Self::Exact(code));
        }
        None
    }

    fn matches(&self, flow: &Flow) -> bool {
        match self {
            Self::Failed => flow.is_failed(),
            Self::Exact(code) => flow.status == Some(*code),
            Self::Class(digit) => flow.status.is_some_and(|code| code / 100 == *digit),
        }
    }
}

/// Splits filter text on whitespace while preserving quoted segments (`"..."`).
pub fn split_filter_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if !in_quotes && ch.is_whitespace() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn split_or_terms(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in text.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if !in_quotes && (ch == '|' || ch == ',') {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_ascii_lowercase());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_ascii_lowercase());
    }
    parts
}

/// Combines a base setup filter and a secondary list filter into a two-stage
/// filter string (`\n`-separated) so the secondary filter narrows down the
/// results of the base filter.
pub fn combine_filters(base: &str, secondary: &str) -> String {
    let b = base.trim();
    let s = secondary.trim();
    match (b.is_empty(), s.is_empty()) {
        (true, true) => String::new(),
        (false, true) => b.to_string(),
        (true, false) => s.to_string(),
        (false, false) => format!("{b}\n{s}"),
    }
}

/// Joins `|` tokens separated by spaces (`a | b` -> `a|b`) so whitespace
/// splitting keeps an OR group together.
pub fn normalize_filter_pipes(filter: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut join_next = false;
    for raw in split_filter_words(filter) {
        if raw == "|" {
            join_next = true;
            continue;
        }
        if let Some(rest) = raw.strip_prefix('|') {
            if let Some(last) = tokens.last_mut() {
                last.push('|');
                last.push_str(rest);
            } else if !rest.is_empty() {
                tokens.push(rest.to_string());
            }
            join_next = raw.ends_with('|');
            continue;
        }
        if join_next {
            if let Some(last) = tokens.last_mut() {
                if !last.ends_with('|') {
                    last.push('|');
                }
                last.push_str(&raw);
            } else {
                tokens.push(raw);
            }
            join_next = tokens.last().is_some_and(|t| t.ends_with('|'));
            continue;
        }
        join_next = raw.ends_with('|');
        tokens.push(raw);
    }
    tokens.join(" ")
}

fn glob_ascii_ignore_case(text: &str, pattern: &str) -> bool {
    let t = text.as_bytes();
    let p = pattern.as_bytes();
    let (mut ti, mut pi) = (0, 0);
    let (mut star_pi, mut match_ti) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            match_ti = ti;
        } else if pi < p.len() && t[ti].eq_ignore_ascii_case(&p[pi]) {
            ti += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn host_matches(host: &str, pattern: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return !suffix.contains('*') && ends_with_dot_suffix(host, suffix);
    }
    if pattern.contains('*') {
        return glob_ascii_ignore_case(host, pattern);
    }
    host.eq_ignore_ascii_case(pattern)
}

fn path_prefix_matches(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return true;
    }
    if starts_with_ignore_ascii(path, prefix) {
        return true;
    }
    if prefix.starts_with('/') {
        return false;
    }
    path.strip_prefix('/')
        .is_some_and(|rest| starts_with_ignore_ascii(rest, prefix))
}

fn unquote_rule_segment(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner.replace("\\\"", "\"")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RuleTerm {
    AnyHit,
    LineIndex(usize),
    KindAndTarget { group: String, line_no: usize },
    Plain(String),
}

impl RuleTerm {
    fn parse(term: &str) -> Self {
        let clean = term.trim().trim_start_matches('#');
        if clean.is_empty() {
            return Self::AnyHit;
        }
        if let Ok(line_no) = clean.parse::<usize>() {
            return Self::LineIndex(line_no);
        }
        if let Some((group, line_part)) = clean.rsplit_once(':')
            && !group.is_empty()
            && let Ok(line_no) = line_part.trim_start_matches('#').parse::<usize>()
            && line_no > 0
        {
            return Self::KindAndTarget {
                group: unquote_rule_segment(group),
                line_no,
            };
        }
        Self::Plain(unquote_rule_segment(clean))
    }

    fn matches(&self, flow: &Flow) -> bool {
        match self {
            Self::AnyHit => !flow.rule_hits.is_empty() || !flow.rule_hit.is_empty(),
            Self::LineIndex(line_no) => {
                *line_no > 0 && flow.rule_hits.iter().any(|h| h.line_no == *line_no)
            }
            Self::KindAndTarget { group, line_no } => flow.rule_hits.iter().any(|h| {
                h.line_no == *line_no
                    && h.group_name
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(group))
            }),
            Self::Plain(target) => {
                flow.rule_hits.iter().any(|h| {
                    h.verb.eq_ignore_ascii_case(target)
                        || h.group_name
                            .as_deref()
                            .is_some_and(|g| g.eq_ignore_ascii_case(target))
                }) || flow
                    .rule_hit
                    .split_whitespace()
                    .any(|w| w.eq_ignore_ascii_case(target))
            }
        }
    }
}

fn comment_has_repeat_id(comment: &str, id_str: &str) -> bool {
    let bytes = comment.as_bytes();
    let tag = b"repeat:";
    let id = id_str.as_bytes();
    if id.is_empty() || bytes.len() < tag.len() + id.len() {
        return false;
    }
    let last = bytes.len() - tag.len() - id.len();
    for i in 0..=last {
        if !bytes[i..i + tag.len()]
            .iter()
            .zip(tag)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
        {
            continue;
        }
        let after = i + tag.len();
        if !bytes[after..after + id.len()]
            .iter()
            .zip(id)
            .all(|(hay, pat)| hay.to_ascii_lowercase() == *pat)
        {
            continue;
        }
        let end = after + id.len();
        if end == bytes.len() || !bytes[end].is_ascii_digit() {
            return true;
        }
    }
    false
}

fn u64_eq_digits(n: u64, digits: &str) -> bool {
    let digits = digits.as_bytes();
    if digits.is_empty() || !digits.iter().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let mut buf = [0u8; 20];
    let mut value = n;
    let mut index = buf.len();
    loop {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    digits == &buf[index..]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClientIpTerm {
    raw: String,
    spaced: Option<String>,
}

impl ClientIpTerm {
    fn parse(raw: String) -> Self {
        let spaced = raw.contains('_').then(|| raw.replace('_', " "));
        Self { raw, spaced }
    }

    fn matches(&self, client_ip: &str) -> bool {
        if client_ip.is_empty() {
            return false;
        }
        if contains_ascii_ignore_case(client_ip, &self.raw) {
            return true;
        }
        self.spaced
            .as_deref()
            .is_some_and(|spaced| contains_ascii_ignore_case(client_ip, spaced))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FlowQuery {
    stages: Vec<FlowStage>,
}

impl FlowQuery {
    fn parse(filter: &str) -> Self {
        let stages = filter
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(FlowStage::parse)
            .collect();
        Self { stages }
    }

    fn needs_body(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.bodies.is_empty() || !stage.neg_bodies.is_empty())
    }

    fn needs_op(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.ops.is_empty() || !stage.neg_ops.is_empty())
    }

    fn needs_marker(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.marks.is_empty() || !stage.neg_marks.is_empty())
    }

    #[inline(always)]
    fn matches_meta(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        now: &mut Option<SystemTime>,
    ) -> bool {
        self.stages
            .iter()
            .all(|stage| stage.matches_meta(flow, active_marker, now))
    }

    fn matches_payload(&self, path: &str, req: &[u8], res: &[u8], messages: &[Message]) -> bool {
        self.stages
            .iter()
            .all(|stage| stage.matches_payload(path, req, res, messages))
    }

    fn matches(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        spill: &SpillStore,
        now: &mut Option<SystemTime>,
    ) -> bool {
        if !self.matches_meta(flow, active_marker, now) {
            return false;
        }
        if !self.needs_body() && !self.needs_op() {
            return true;
        }
        let req_owned = flow.request_spill.and_then(|sref| spill.read(sref));
        let res_owned = flow.response_spill.and_then(|sref| spill.read(sref));
        let req = req_owned.as_deref().unwrap_or(&flow.request_body);
        let res = res_owned.as_deref().unwrap_or(&flow.response_body);
        self.matches_payload(&flow.path, req, res, &flow.messages)
    }
}

enum BodySource {
    Empty,
    Memory(Vec<u8>),
    File(SpillIo),
}

impl BodySource {
    fn read(&self) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Self::Empty => std::borrow::Cow::Borrowed(&[]),
            Self::Memory(bytes) => std::borrow::Cow::Borrowed(bytes),
            Self::File(io) => std::borrow::Cow::Owned(io.read()),
        }
    }
}

enum PlanItem {
    Ready {
        id: u64,
        started: SystemTime,
    },
    Probe {
        id: u64,
        started: SystemTime,
        path: String,
        req: BodySource,
        res: BodySource,
        messages: Vec<Message>,
    },
}

enum FilterPlanInner {
    ReadyOnly(Vec<(u64, Option<SystemTime>)>),
    Deferred {
        query: FlowQuery,
        items: Vec<PlanItem>,
    },
}

/// Metadata matches plus spill probes. [`FilterPlan::finish`] runs outside the session lock.
pub struct FilterPlan(FilterPlanInner);

impl FilterPlan {
    pub fn finish(self) -> Vec<(u64, Option<SystemTime>)> {
        match self.0 {
            FilterPlanInner::ReadyOnly(out) => out,
            FilterPlanInner::Deferred { query, items } => {
                let mut previous = None;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let (id, started, matched) = match item {
                        PlanItem::Ready { id, started } => (id, started, true),
                        PlanItem::Probe {
                            id,
                            started,
                            path,
                            req,
                            res,
                            messages,
                        } => {
                            let req = req.read();
                            let res = res.read();
                            let matched = query.matches_payload(&path, &req, &res, &messages);
                            (id, started, matched)
                        }
                    };
                    if !matched {
                        continue;
                    }
                    out.push((id, previous));
                    previous = Some(started);
                }
                out
            }
        }
    }
}

fn join_comma_or_tokens(normalized: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut join_next = false;
    for raw in split_filter_words(normalized) {
        if raw == "," {
            join_next = true;
            continue;
        }
        if let Some(rest) = raw.strip_prefix(',') {
            if let Some(last) = tokens.last_mut() {
                last.push(',');
                last.push_str(rest);
            } else if !rest.is_empty() {
                tokens.push(rest.to_string());
            }
            join_next = raw.ends_with(',');
            continue;
        }
        if join_next {
            if let Some(last) = tokens.last_mut() {
                if !last.ends_with(',') {
                    last.push(',');
                }
                last.push_str(&raw);
            } else {
                tokens.push(raw);
            }
            join_next = tokens.last().is_some_and(|t| t.ends_with(','));
            continue;
        }
        join_next = raw.ends_with(',');
        tokens.push(raw);
    }
    tokens
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FlowStage {
    texts: Vec<Vec<String>>,
    hosts: Vec<String>,
    neg_hosts: Vec<String>,
    client_ips: Vec<ClientIpTerm>,
    neg_client_ips: Vec<ClientIpTerm>,
    path_prefixes: Vec<String>,
    neg_path_prefixes: Vec<String>,
    excludes: Vec<String>,
    methods: Vec<String>,
    neg_methods: Vec<String>,
    statuses: Vec<StatusMatch>,
    neg_statuses: Vec<StatusMatch>,
    content_types: Vec<String>,
    neg_content_types: Vec<String>,
    bodies: Vec<Vec<String>>,
    neg_bodies: Vec<Vec<String>>,
    headers: Vec<Vec<HeaderTerm>>,
    neg_headers: Vec<Vec<HeaderTerm>>,
    comments: Vec<Vec<String>>,
    neg_comments: Vec<Vec<String>>,
    repeats: Vec<Vec<String>>,
    neg_repeats: Vec<Vec<String>>,
    ops: Vec<Vec<String>>,
    neg_ops: Vec<Vec<String>>,
    rules: Vec<Vec<RuleTerm>>,
    neg_rules: Vec<Vec<RuleTerm>>,
    marks: Vec<Vec<String>>,
    neg_marks: Vec<Vec<String>>,
    pinned_only: bool,
    unpinned_only: bool,
    slow_only: bool,
    neg_slow_only: bool,
}

fn flow_matches_mark_group(flow: &Flow, active_marker: Option<&str>, group: &[String]) -> bool {
    if group.is_empty() {
        return flow.is_marker();
    }
    let label = if flow.is_marker() {
        Some(flow.path.as_str())
    } else {
        active_marker
    };
    label.is_some_and(|text| {
        group
            .iter()
            .any(|keyword| contains_ascii_ignore_case(text, keyword))
    })
}

impl FlowStage {
    fn parse(filter: &str) -> Self {
        let normalized = normalize_filter_pipes(filter);
        let mut query = Self {
            texts: Vec::new(),
            hosts: Vec::new(),
            neg_hosts: Vec::new(),
            client_ips: Vec::new(),
            neg_client_ips: Vec::new(),
            path_prefixes: Vec::new(),
            neg_path_prefixes: Vec::new(),
            excludes: Vec::new(),
            methods: Vec::new(),
            neg_methods: Vec::new(),
            statuses: Vec::new(),
            neg_statuses: Vec::new(),
            content_types: Vec::new(),
            neg_content_types: Vec::new(),
            bodies: Vec::new(),
            neg_bodies: Vec::new(),
            headers: Vec::new(),
            neg_headers: Vec::new(),
            comments: Vec::new(),
            neg_comments: Vec::new(),
            repeats: Vec::new(),
            neg_repeats: Vec::new(),
            ops: Vec::new(),
            neg_ops: Vec::new(),
            rules: Vec::new(),
            neg_rules: Vec::new(),
            marks: Vec::new(),
            neg_marks: Vec::new(),
            pinned_only: false,
            unpinned_only: false,
            slow_only: false,
            neg_slow_only: false,
        };
        for token in join_comma_or_tokens(&normalized) {
            let lower = token.to_ascii_lowercase();
            if lower == "pin:" {
                query.pinned_only = true;
                continue;
            }
            if lower == "slow:" {
                query.slow_only = true;
                continue;
            }
            if let Some(keyword) = lower.strip_prefix("mute:") {
                query.excludes.extend(split_or_terms(keyword));
                continue;
            }
            if let Some(neg) = lower.strip_prefix('-') {
                if neg.is_empty() {
                    continue;
                }
                if neg == "pin:" {
                    query.unpinned_only = true;
                    continue;
                }
                if neg == "slow:" {
                    query.neg_slow_only = true;
                    continue;
                }
                if let Some(rest) = neg
                    .strip_prefix("host:")
                    .or_else(|| neg.strip_prefix("domain:"))
                {
                    query.neg_hosts.extend(split_or_terms(rest));
                    continue;
                }
                if let Some(rest) = neg
                    .strip_prefix("ip:")
                    .or_else(|| neg.strip_prefix("client:"))
                    .or_else(|| neg.strip_prefix("app:"))
                    .or_else(|| neg.strip_prefix("proc:"))
                {
                    query
                        .neg_client_ips
                        .extend(split_or_terms(rest).into_iter().map(ClientIpTerm::parse));
                    continue;
                }
                if let Some(rest) = neg
                    .strip_prefix("note:")
                    .or_else(|| neg.strip_prefix("comment:"))
                {
                    query.neg_comments.push(split_or_terms(rest));
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("repeat:") {
                    let raw_terms = split_or_terms(rest);
                    if raw_terms.is_empty() {
                        query.neg_repeats.push(Vec::new());
                    } else {
                        let group: Vec<String> = raw_terms
                            .into_iter()
                            .map(|term| term.trim_start_matches('#').to_string())
                            .filter(|term| !term.is_empty())
                            .collect();
                        if !group.is_empty() {
                            query.neg_repeats.push(group);
                        }
                    }
                    continue;
                }
                if let Some(rest) = neg
                    .strip_prefix("op:")
                    .or_else(|| neg.strip_prefix("gql:"))
                    .or_else(|| neg.strip_prefix("operation:"))
                {
                    query.neg_ops.push(split_or_terms(rest));
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("rule:") {
                    let group = split_or_terms(rest)
                        .into_iter()
                        .map(|term| RuleTerm::parse(&term))
                        .collect();
                    query.neg_rules.push(group);
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("mark:") {
                    query.neg_marks.push(split_or_terms(rest));
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("path:") {
                    query.neg_path_prefixes.extend(split_or_terms(rest));
                    continue;
                }
                if let Some(keyword) = neg.strip_prefix("body:") {
                    let group = split_or_terms(keyword);
                    if !group.is_empty() {
                        query.neg_bodies.push(group);
                    }
                    continue;
                }
                if let Some(keyword) = neg.strip_prefix("header:") {
                    let group: Vec<HeaderTerm> = split_or_terms(keyword)
                        .into_iter()
                        .map(|term| HeaderTerm::parse(&term))
                        .collect();
                    if !group.is_empty() {
                        query.neg_headers.push(group);
                    }
                    continue;
                }
                if let Some(kind) = neg
                    .strip_prefix("type:")
                    .or_else(|| neg.strip_prefix("ct:"))
                {
                    query.neg_content_types.extend(split_or_terms(kind));
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("method:") {
                    for item in split_or_terms(rest) {
                        let upper = item.to_ascii_uppercase();
                        if !query.neg_methods.contains(&upper) {
                            query.neg_methods.push(upper);
                        }
                    }
                    continue;
                }
                if let Some(rest) = neg.strip_prefix("status:") {
                    for item in split_or_terms(rest) {
                        if let Some(status) = StatusMatch::parse(&item)
                            && !query.neg_statuses.contains(&status)
                        {
                            query.neg_statuses.push(status);
                        }
                    }
                    continue;
                }
                if !neg.contains(':') {
                    query.excludes.extend(split_or_terms(neg));
                }
                continue;
            }
            if let Some(rest) = lower
                .strip_prefix("host:")
                .or_else(|| lower.strip_prefix("domain:"))
            {
                query.hosts.extend(split_or_terms(rest));
                continue;
            }
            if let Some(rest) = lower
                .strip_prefix("ip:")
                .or_else(|| lower.strip_prefix("client:"))
                .or_else(|| lower.strip_prefix("app:"))
                .or_else(|| lower.strip_prefix("proc:"))
            {
                query
                    .client_ips
                    .extend(split_or_terms(rest).into_iter().map(ClientIpTerm::parse));
                continue;
            }
            if let Some(rest) = lower
                .strip_prefix("note:")
                .or_else(|| lower.strip_prefix("comment:"))
            {
                let group = split_or_terms(rest);
                query.comments.push(group);
                continue;
            }
            if let Some(rest) = lower.strip_prefix("repeat:") {
                let group: Vec<String> = split_or_terms(rest)
                    .into_iter()
                    .map(|term| term.trim_start_matches('#').to_string())
                    .filter(|term| !term.is_empty())
                    .collect();
                query.repeats.push(group);
                continue;
            }
            if let Some(rest) = lower
                .strip_prefix("op:")
                .or_else(|| lower.strip_prefix("gql:"))
                .or_else(|| lower.strip_prefix("operation:"))
            {
                query.ops.push(split_or_terms(rest));
                continue;
            }
            if let Some(rest) = lower.strip_prefix("rule:") {
                let group = split_or_terms(rest)
                    .into_iter()
                    .map(|term| RuleTerm::parse(&term))
                    .collect();
                query.rules.push(group);
                continue;
            }
            if let Some(rest) = lower.strip_prefix("mark:") {
                query.marks.push(split_or_terms(rest));
                continue;
            }
            if let Some(rest) = lower.strip_prefix("path:") {
                query.path_prefixes.extend(split_or_terms(rest));
                continue;
            }
            if let Some(keyword) = lower.strip_prefix("body:") {
                let group = split_or_terms(keyword);
                if !group.is_empty() {
                    query.bodies.push(group);
                }
                continue;
            }
            if let Some(keyword) = lower.strip_prefix("header:") {
                let group: Vec<HeaderTerm> = split_or_terms(keyword)
                    .into_iter()
                    .map(|term| HeaderTerm::parse(&term))
                    .collect();
                if !group.is_empty() {
                    query.headers.push(group);
                }
                continue;
            }
            if let Some(kind) = lower
                .strip_prefix("type:")
                .or_else(|| lower.strip_prefix("ct:"))
            {
                query.content_types.extend(split_or_terms(kind));
                continue;
            }
            if let Some(rest) = lower.strip_prefix("method:") {
                for item in split_or_terms(rest) {
                    let upper = item.to_ascii_uppercase();
                    if !query.methods.contains(&upper) {
                        query.methods.push(upper);
                    }
                }
                continue;
            }
            if let Some(rest) = lower.strip_prefix("status:") {
                for item in split_or_terms(rest) {
                    if let Some(status) = StatusMatch::parse(&item)
                        && !query.statuses.contains(&status)
                    {
                        query.statuses.push(status);
                    }
                }
                continue;
            }
            let parts: Vec<&str> = token
                .split(['|', ','])
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect();
            if !parts.is_empty()
                && parts.iter().all(|part| {
                    METHODS
                        .iter()
                        .any(|method| method.eq_ignore_ascii_case(part))
                })
            {
                for part in parts {
                    let upper = part.to_ascii_uppercase();
                    if !query.methods.contains(&upper) {
                        query.methods.push(upper);
                    }
                }
                continue;
            }
            if !parts.is_empty() && parts.iter().all(|part| StatusMatch::parse(part).is_some()) {
                for part in parts {
                    if let Some(status) = StatusMatch::parse(part)
                        && !query.statuses.contains(&status)
                    {
                        query.statuses.push(status);
                    }
                }
                continue;
            }
            let group = split_or_terms(&lower);
            if !group.is_empty() {
                query.texts.push(group);
            }
        }
        query
    }

    fn matches_meta(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        now: &mut Option<SystemTime>,
    ) -> bool {
        if self.pinned_only && !flow.pinned {
            return false;
        }
        if self.unpinned_only && flow.pinned {
            return false;
        }
        if !self.statuses.is_empty() && !self.statuses.iter().any(|status| status.matches(flow)) {
            return false;
        }
        if self.neg_statuses.iter().any(|status| status.matches(flow)) {
            return false;
        }
        if !self.methods.is_empty()
            && !self
                .methods
                .iter()
                .any(|method| flow.method.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if self
            .neg_methods
            .iter()
            .any(|method| flow.method.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if self.slow_only || self.neg_slow_only {
            let end = flow
                .finished_at
                .unwrap_or_else(|| *now.get_or_insert_with(crate::clock::now));
            let slow = end
                .duration_since(flow.started)
                .is_ok_and(|elapsed| elapsed >= SLOW_AFTER);
            if (self.slow_only && !slow) || (self.neg_slow_only && slow) {
                return false;
            }
        }
        if !self.marks.is_empty()
            && !self
                .marks
                .iter()
                .all(|group| flow_matches_mark_group(flow, active_marker, group))
        {
            return false;
        }
        if self
            .neg_marks
            .iter()
            .any(|group| flow_matches_mark_group(flow, active_marker, group))
        {
            return false;
        }
        if !self.hosts.is_empty()
            && !self
                .hosts
                .iter()
                .any(|pattern| host_matches(&flow.host, pattern))
        {
            return false;
        }
        if self
            .neg_hosts
            .iter()
            .any(|pattern| host_matches(&flow.host, pattern))
        {
            return false;
        }
        if !self.path_prefixes.is_empty()
            && !self
                .path_prefixes
                .iter()
                .any(|prefix| path_prefix_matches(&flow.path, prefix))
        {
            return false;
        }
        if self
            .neg_path_prefixes
            .iter()
            .any(|prefix| path_prefix_matches(&flow.path, prefix))
        {
            return false;
        }
        if !self.client_ips.is_empty()
            && !self.client_ips.iter().any(|ip| ip.matches(&flow.client_ip))
        {
            return false;
        }
        if self
            .neg_client_ips
            .iter()
            .any(|ip| ip.matches(&flow.client_ip))
        {
            return false;
        }
        if !self.comments.is_empty()
            && !self.comments.iter().all(|group| {
                if group.is_empty() {
                    !flow.comment.is_empty()
                } else {
                    !flow.comment.is_empty()
                        && group
                            .iter()
                            .any(|keyword| contains_ascii_ignore_case(&flow.comment, keyword))
                }
            })
        {
            return false;
        }
        if self.neg_comments.iter().any(|group| {
            if group.is_empty() {
                !flow.comment.is_empty()
            } else {
                !flow.comment.is_empty()
                    && group
                        .iter()
                        .any(|keyword| contains_ascii_ignore_case(&flow.comment, keyword))
            }
        }) {
            return false;
        }
        if !self.repeats.is_empty()
            && !self.repeats.iter().all(|group| {
                if group.is_empty() {
                    contains_ascii_ignore_case(&flow.comment, "repeat:")
                } else {
                    group.iter().any(|target| {
                        u64_eq_digits(flow.id, target)
                            || comment_has_repeat_id(&flow.comment, target)
                    })
                }
            })
        {
            return false;
        }
        if self.neg_repeats.iter().any(|group| {
            if group.is_empty() {
                contains_ascii_ignore_case(&flow.comment, "repeat:")
            } else {
                group.iter().any(|target| {
                    u64_eq_digits(flow.id, target) || comment_has_repeat_id(&flow.comment, target)
                })
            }
        }) {
            return false;
        }
        if !self.rules.is_empty()
            && !self.rules.iter().all(|group| {
                if group.is_empty() {
                    !flow.rule_hits.is_empty() || !flow.rule_hit.is_empty()
                } else {
                    group.iter().any(|term| term.matches(flow))
                }
            })
        {
            return false;
        }
        if self.neg_rules.iter().any(|group| {
            if group.is_empty() {
                !flow.rule_hits.is_empty() || !flow.rule_hit.is_empty()
            } else {
                group.iter().any(|term| term.matches(flow))
            }
        }) {
            return false;
        }
        if self.excludes.iter().any(|text| {
            contains_ascii_ignore_case(&flow.host, text)
                || contains_ascii_ignore_case(&flow.path, text)
        }) {
            return false;
        }
        if !self.texts.iter().all(|group| {
            group.iter().any(|text| {
                contains_ascii_ignore_case(&flow.host, text)
                    || contains_ascii_ignore_case(&flow.path, text)
                    || (!flow.client_ip.is_empty()
                        && contains_ascii_ignore_case(&flow.client_ip, text))
                    || (!flow.comment.is_empty() && contains_ascii_ignore_case(&flow.comment, text))
            })
        }) {
            return false;
        }
        if !self.content_types.is_empty() && !content_type_matches(flow, &self.content_types) {
            return false;
        }
        if !self.neg_content_types.is_empty() && content_type_matches(flow, &self.neg_content_types)
        {
            return false;
        }
        if !self
            .headers
            .iter()
            .all(|group| group.iter().any(|term| term.matches(flow)))
        {
            return false;
        }
        !self
            .neg_headers
            .iter()
            .any(|group| group.iter().any(|term| term.matches(flow)))
    }

    fn matches_payload(&self, path: &str, req: &[u8], res: &[u8], messages: &[Message]) -> bool {
        if !self.ops.is_empty() || !self.neg_ops.is_empty() {
            let ops = crate::present::graphql_operations(path, req);
            if !self.ops.is_empty() {
                if ops.is_empty() {
                    return false;
                }
                if !self.ops.iter().all(|group| {
                    if group.is_empty() {
                        !ops.is_empty()
                    } else {
                        group.iter().any(|pat| crate::rules::op_matches(pat, &ops))
                    }
                }) {
                    return false;
                }
            }
            if self.neg_ops.iter().any(|group| {
                !ops.is_empty()
                    && (group.is_empty()
                        || group.iter().any(|pat| crate::rules::op_matches(pat, &ops)))
            }) {
                return false;
            }
        }
        if !body_groups_match(req, res, messages, &self.bodies) {
            return false;
        }
        !self
            .neg_bodies
            .iter()
            .any(|group| body_group_matches(req, res, messages, group))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(host: &str) -> FlowDraft {
        FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: host.into(),
            path: "/".into(),
            url: format!("http://{host}/"),
            request_headers: vec![("Host".into(), host.into())],
        }
    }

    #[test]
    fn body_cap_marks_truncation() {
        let mut session = Session::default();
        let id = session.open(draft("a.test"));
        let chunk = vec![1u8; BODY_CAP];
        assert!(!session.append_body(id, Direction::Response, &chunk));
        assert!(session.append_body(id, Direction::Response, &[2]));
        let flow = session.get(id).unwrap();
        assert_eq!(flow.response_body.len(), BODY_CAP);
        assert!(flow.response_truncated);
        assert_eq!(flow.response_body[0], 1);
    }

    #[test]
    fn session_cap_drops_oldest() {
        let mut session = Session::default();
        let first = session.open(draft("old.test"));
        let _ = session.append_body(first, Direction::Response, &vec![7u8; BODY_CAP]);
        let mut opened = 1u64;
        while session.get(first).is_some() && opened < 400 {
            let id = session.open(draft("new.test"));
            session.append_body(id, Direction::Response, &vec![8u8; BODY_CAP]);
            opened += 1;
        }
        assert!(session.get(first).is_none());
        assert!(session.dropped() >= 1);
        assert!(session.memory_bytes() <= SESSION_CAP);
    }

    #[test]
    fn gap_skips_the_hidden_neighbor() {
        let mut session = Session::default();
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut open = |host: &str, path: &str| {
            session.open(FlowDraft {
                protocol: Protocol::Http11,
                method: "GET".into(),
                host: host.into(),
                path: path.into(),
                url: format!("http://{host}{path}"),
                request_headers: vec![],
            })
        };
        let first = open("alpha.test", "/item");
        let hidden = open("beta.test", "/secret");
        let third = open("gamma.test", "/item");
        session.set_started(first, base);
        session.set_started(hidden, base + Duration::from_millis(45));
        session.set_started(third, base + Duration::from_millis(45 + 1_240));
        let rows = session.matching_with_previous_start("item");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, first);
        assert_eq!(rows[0].1, None);
        assert_eq!(rows[1].0, third);
        assert_eq!(rows[1].1, Some(base));
    }

    #[test]
    fn host_filter_is_a_substring() {
        let mut session = Session::default();
        let a = session.open(draft("api.example.com"));
        let _ = session.open(draft("other.test"));
        assert_eq!(session.ids_matching("EXAMPLE"), vec![a]);
        assert_eq!(session.ids_matching("").len(), 2);
    }

    #[test]
    fn clear_drops_flows_and_the_dropped_count() {
        let mut session = Session::default();
        let id = session.open(draft("a.test"));
        session.append_body(id, Direction::Response, b"hi");
        session.clear();
        assert!(session.get(id).is_none());
        assert_eq!(session.memory_bytes(), 0);
        assert_eq!(session.dropped(), 0);
        assert!(session.ids_matching("").is_empty());
    }

    #[test]
    fn timing_and_transfer_bytes() {
        let mut session = Session::default();
        let id = session.open(draft("a.test"));
        assert!(session.ttfb(id).is_none());
        session.add_transfer(id, Direction::Request, 12);
        session.set_response(id, 200, Vec::new(), None);
        session.add_transfer(id, Direction::Response, 40);
        session.mark_finished(id);
        assert!(session.ttfb(id).is_some());
        assert!(session.duration(id).is_some());
        let flow = session.get(id).unwrap();
        assert_eq!(flow.request_bytes, 12);
        assert_eq!(flow.response_bytes, 40);
        session.mark_finished(id);
        let again = session.duration(id);
        assert_eq!(again, session.duration(id));
    }

    #[test]
    fn filter_matches_method_status_path_and_type() {
        let mut session = Session::default();
        let mut get = draft("api.example.com");
        get.path = "/v1/users?q=1".into();
        let get_id = session.open(get);
        session.set_response(
            get_id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        let mut post = draft("other.test");
        post.method = "POST".into();
        post.path = "/v1/login".into();
        let post_id = session.open(post);
        session.set_response(post_id, 500, Vec::new(), None);
        let failed = session.open(draft("pin.test"));
        session.set_error(failed, "证书被拒绝");

        assert_eq!(session.ids_matching("GET"), vec![get_id, failed]);
        assert_eq!(session.ids_matching("POST /login"), vec![post_id]);
        assert_eq!(session.ids_matching("5xx"), vec![post_id]);
        assert_eq!(session.ids_matching("type:json"), vec![get_id]);
        assert_eq!(session.ids_matching("失败"), vec![failed]);
        assert_eq!(session.ids_matching("/v1"), vec![get_id, post_id]);
        assert_eq!(
            session
                .flows_matching("POST")
                .iter()
                .map(|flow| flow.id)
                .collect::<Vec<_>>(),
            vec![post_id]
        );
        assert_eq!(session.flows_matching("").len(), 3);
    }

    #[test]
    fn filter_matches_body_and_header_keywords() {
        let mut session = Session::default();
        let mut first = draft("api.example.com");
        first
            .request_headers
            .push(("X-Trace".into(), "alpha-1".into()));
        let id = session.open(first);
        session.append_body(id, Direction::Request, b"{\"code\":1001}");
        session.set_response(
            id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(id, Direction::Response, b"{\"msg\":\"nope\"}");
        let other = session.open(draft("other.test"));
        session.append_body(other, Direction::Response, b"hello");

        assert_eq!(session.ids_matching("body:1001"), vec![id]);
        assert_eq!(session.ids_matching("BODY:Nope"), vec![id]);
        assert_eq!(session.ids_matching("header:x-trace"), vec![id]);
        assert_eq!(session.ids_matching("header:alpha"), vec![id]);
        assert_eq!(session.ids_matching("header:json"), vec![id]);
        assert!(session.ids_matching("body:1001 header:missing").is_empty());
        assert_eq!(session.ids_matching("body:hello"), vec![other]);
        assert_eq!(session.ids_matching("body:1001 example"), vec![id]);
    }

    #[test]
    fn mute_and_pin_filter_and_pinned_flows_skip_eviction() {
        let mut session = Session::default();
        let noisy = session.open(draft("ads.example"));
        let kept = session.open(draft("api.example"));
        assert!(session.set_pinned(kept, true));
        assert_eq!(session.ids_matching("-ads.example"), vec![kept]);
        assert_eq!(session.ids_matching("mute:ads.example"), vec![kept]);
        assert_eq!(session.ids_matching("pin:"), vec![kept]);
        session.append_body(noisy, Direction::Response, &vec![1u8; BODY_CAP]);
        session.append_body(kept, Direction::Response, &vec![2u8; BODY_CAP]);
        let mut opened = 2u64;
        while session.get(noisy).is_some() && opened < 400 {
            let id = session.open(draft("new.test"));
            session.append_body(id, Direction::Response, &vec![3u8; BODY_CAP]);
            opened += 1;
        }
        assert!(session.get(noisy).is_none());
        assert!(session.get(kept).is_some());
        assert!(session.get(kept).unwrap().pinned);
    }

    #[test]
    fn slow_filter_matches_the_one_second_warning() {
        let mut session = Session::default();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let slow = session.open(draft("slow.test"));
        session.set_started(slow, now - Duration::from_secs(2));
        session.restore_imported(slow, None, Some(now), None, None);
        let fast = session.open(draft("fast.test"));
        session.set_started(fast, now - Duration::from_millis(200));
        session.restore_imported(fast, None, Some(now), None, None);
        let _ = fast;
        let edge = session.open(draft("edge.test"));
        session.set_started(edge, now);
        session.restore_imported(edge, None, Some(now + SLOW_AFTER), None, None);
        let young = session.open(draft("young.test"));
        session.set_started(young, crate::clock::now());
        let _ = young;
        let pending = session.open(draft("pending.test"));
        session.set_started(pending, crate::clock::now() - Duration::from_secs(2));

        assert_eq!(session.ids_matching("slow:"), vec![slow, edge, pending]);
        assert_eq!(session.ids_matching("SLOW: slow.test"), vec![slow]);
        assert!(session.ids_matching("slow: fast.test").is_empty());
        assert!(!is_slow(now, None, now + Duration::from_millis(200),));
        assert!(!is_slow(
            now,
            Some(now + Duration::from_millis(999)),
            now + Duration::from_secs(5),
        ));
    }

    #[test]
    fn filter_supports_domain_or_and_path_prefix_or() {
        let mut session = Session::default();
        let mut a = draft("api.example.com");
        a.path = "/v1/users/list".into();
        let id_a = session.open(a);
        session.set_response(id_a, 200, Vec::new(), None);

        let mut b = draft("cdn.other.org");
        b.method = "POST".into();
        b.path = "/auth/token".into();
        let id_b = session.open(b);
        session.set_response(id_b, 401, Vec::new(), None);

        let mut c = draft("sub.third.net");
        c.method = "DELETE".into();
        c.path = "/legacy/v1/users".into();
        let id_c = session.open(c);
        session.set_response(id_c, 502, Vec::new(), None);

        assert_eq!(
            session.ids_matching("host:*.example.com|*.other.org"),
            vec![id_a, id_b]
        );
        assert_eq!(
            session.ids_matching("host:*.example.com | *.third.net"),
            vec![id_a, id_c]
        );
        assert!(session.ids_matching("host:example.com").is_empty());
        assert_eq!(session.ids_matching("path:/v1|/auth"), vec![id_a, id_b]);
        assert_eq!(session.ids_matching("path:/v1 | /auth"), vec![id_a, id_b]);
        assert_eq!(session.ids_matching("GET|POST"), vec![id_a, id_b]);
        assert_eq!(session.ids_matching("2xx|5xx"), vec![id_a, id_c]);
        assert_eq!(session.ids_matching("mute:other.org|third.net"), vec![id_a]);
    }

    #[test]
    fn host_filter_uses_exact_and_wildcard_matching() {
        let mut session = Session::default();
        let id_root = session.open(draft("baidu.com"));
        let id_sub = session.open(draft("api.baidu.com"));
        let id_deep = session.open(draft("v2.api.baidu.com"));
        let id_fake = session.open(draft("fakebaidu.com"));

        assert_eq!(session.ids_matching("host:baidu.com"), vec![id_root]);
        assert_eq!(
            session.ids_matching("host:*.baidu.com"),
            vec![id_sub, id_deep]
        );
        assert_eq!(
            session.ids_matching("host:*baidu*"),
            vec![id_root, id_sub, id_deep, id_fake]
        );
        assert_eq!(session.ids_matching("host:api.*.com"), vec![id_sub]);
        assert_eq!(
            session.ids_matching("baidu"),
            vec![id_root, id_sub, id_deep, id_fake]
        );
        assert_eq!(
            session.ids_matching("-host:baidu.com"),
            vec![id_sub, id_deep, id_fake]
        );
    }

    #[test]
    fn large_bodies_spill_to_ring_segments_and_hydrate_or_expire() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        // inline_cap = 1024 B, segment_cap = 4096 B, max_segments = 2, ttl = 60s
        let mut session = Session::with_spill_limits(1024, 4096, 2, Duration::from_secs(60));

        // 1. Small body (<= 1024 B) stays inline in RAM.
        let small = session.open(draft("small.test"));
        session.append_body(small, Direction::Response, b"small-inline-json");
        session.mark_finished_at(small, now);
        assert!(session.get(small).unwrap().response_spill.is_none());
        assert_eq!(
            session.get(small).unwrap().response_body,
            b"small-inline-json"
        );

        // 2. Large body (> 1024 B) spills to segment #1 on mark_finished, freeing RAM.
        let first_large = session.open(draft("bundle1.test"));
        let mut payload1 = vec![b'a'; 3000];
        payload1.extend_from_slice(b"-needle-one");
        session.append_body(first_large, Direction::Response, &payload1);
        let ram_before = session.memory_bytes();
        assert!(ram_before >= payload1.len());
        session.mark_finished_at(first_large, now);
        assert!(session.memory_bytes() < ram_before - 2000);
        assert!(session.get(first_large).unwrap().response_body.is_empty());
        assert!(session.get(first_large).unwrap().response_spill.is_some());

        // Hydrated flow restores the full spilled payload and `body:` search still matches it.
        let hydrated1 = session.hydrated(first_large).unwrap();
        assert_eq!(hydrated1.response_body, payload1);
        assert_eq!(hydrated1.response_expired(), None);
        assert_eq!(session.ids_matching("body:needle-one"), vec![first_large]);

        // 3. Pinning promotes a spilled body back to inline memory so it survives rotation.
        let pinned_large = session.open(draft("pinned.test"));
        let payload_pin = vec![b'p'; 3000];
        session.append_body(pinned_large, Direction::Response, &payload_pin);
        session.mark_finished_at(pinned_large, now);
        assert!(session.get(pinned_large).unwrap().response_spill.is_some());
        assert!(session.set_pinned(pinned_large, true));
        assert!(session.get(pinned_large).unwrap().response_spill.is_none());
        assert_eq!(session.get(pinned_large).unwrap().response_body.len(), 3000);

        // 4. Write two more large bodies to force segment #1 out of the 2-segment ring.
        let second_large = session.open(draft("bundle2.test"));
        session.append_body(second_large, Direction::Response, &vec![b'b'; 3000]);
        session.mark_finished_at(second_large, now + Duration::from_secs(1));

        let third_large = session.open(draft("bundle3.test"));
        session.append_body(third_large, Direction::Response, &vec![b'c'; 3000]);
        session.mark_finished_at(third_large, now + Duration::from_secs(2));

        // `first_large` row and metadata remain in the session, while its spilled body is marked expired.
        let expired1 = session.hydrated(first_large).unwrap();
        assert_eq!(expired1.host, "bundle1.test");
        assert!(expired1.response_body.is_empty());
        assert_eq!(expired1.response_expired(), Some(payload1.len()));
        // Pinned flow and newer segments remain intact.
        assert_eq!(
            session.hydrated(pinned_large).unwrap().response_body,
            payload_pin
        );
        assert_eq!(
            session.hydrated(third_large).unwrap().response_body.len(),
            3000
        );

        // 5. Periodic TTL GC expires remaining segments after 60s.
        assert!(session.gc_spill(now + Duration::from_secs(120)));
        let expired3 = session.hydrated(third_large).unwrap();
        assert!(expired3.response_body.is_empty());
        assert_eq!(expired3.response_expired(), Some(3000));
        // Pinned flow is still in memory.
        assert_eq!(
            session.hydrated(pinned_large).unwrap().response_body,
            payload_pin
        );
    }

    #[test]
    fn orphan_spill_dirs_sweep_and_unix_segments_unlink_on_open() {
        assert_eq!(INLINE_BODY_CAP, 16 * 1024);
        let base = std::env::temp_dir().join(format!("zniff-spill-test-{}", std::process::id()));
        let empty_orphan = base.join("99999999-1");
        let stale_orphan = base.join("99999999-2");
        let own_dir = base.join(format!("{}-1", std::process::id()));
        std::fs::create_dir_all(&empty_orphan).unwrap();
        std::fs::create_dir_all(&stale_orphan).unwrap();
        std::fs::write(stale_orphan.join("seg-000001.dat"), b"stale").unwrap();
        std::fs::create_dir_all(&own_dir).unwrap();
        std::fs::write(own_dir.join("seg-000001.dat"), b"active").unwrap();

        let future = crate::clock::now() + Duration::from_secs(3600);
        sweep_orphan_spill_dirs(&base, future, Duration::from_secs(60));
        assert!(!empty_orphan.exists());
        assert!(!stale_orphan.exists());
        assert!(own_dir.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn comment_app_filter_and_clear_unpinned_work() {
        let mut session = Session::default();
        let a = session.open(draft("api.test"));
        let b = session.open(draft("cdn.test"));
        session.set_client_ip(a, "127.0.0.1 (curl)");
        session.set_client_ip(b, "127.0.0.1 (Safari)");
        session.set_comment(a, "login regression ticket-42");
        session.set_pinned(a, true);

        assert_eq!(session.ids_matching("app:curl"), vec![a]);
        assert_eq!(session.ids_matching("proc:safari"), vec![b]);
        assert_eq!(session.ids_matching("note:"), vec![a]);
        assert_eq!(session.ids_matching("note:ticket-42"), vec![a]);
        assert_eq!(session.ids_matching("comment:regression"), vec![a]);
        assert_eq!(session.ids_matching("ticket-42"), vec![a]);

        assert_eq!(session.clear_unpinned(), 1);
        assert_eq!(session.len(), 1);
        assert_eq!(session.ids_matching(""), vec![a]);
    }

    #[test]
    fn filtered_stats_aggregates_status_bytes_and_latency() {
        let mut session = Session::default();
        let f1 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: "/users".into(),
            url: "https://api.test/users".into(),
            request_headers: Vec::new(),
        });
        session.set_response(f1, 200, Vec::new(), None);
        session.append_body(f1, Direction::Request, b"1234");
        session.append_body(f1, Direction::Response, b"123456");
        session.add_transfer(f1, Direction::Request, 100);
        session.add_transfer(f1, Direction::Response, 300);
        session.mark_finished(f1);
        if let Some(flow) = session.get_mut_touch(f1) {
            flow.finished_at = Some(flow.started + Duration::from_millis(120));
        }

        let f2 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.test".into(),
            path: "/slow-checkout".into(),
            url: "https://api.test/slow-checkout".into(),
            request_headers: Vec::new(),
        });
        session.set_response(f2, 502, Vec::new(), None);
        session.add_transfer(f2, Direction::Request, 200);
        session.add_transfer(f2, Direction::Response, 400);
        session.mark_finished(f2);
        if let Some(flow) = session.get_mut_touch(f2) {
            flow.finished_at = Some(flow.started + Duration::from_millis(480));
        }

        let f3 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "cdn.test".into(),
            path: "/asset.js".into(),
            url: "https://cdn.test/asset.js".into(),
            request_headers: Vec::new(),
        });
        session.set_error(f3, "connection reset");
        if let Some(flow) = session.get_mut_touch(f3) {
            flow.finished_at = Some(flow.started + Duration::from_millis(300));
        }

        let f4 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: "/pending".into(),
            url: "https://api.test/pending".into(),
            request_headers: Vec::new(),
        });
        let _ = f4;

        let all = session.filtered_stats("");
        assert_eq!(all.total_count, 4);
        assert_eq!(all.s2xx, 1);
        assert_eq!(all.s3xx, 0);
        assert_eq!(all.s4xx, 0);
        assert_eq!(all.s5xx, 1);
        assert_eq!(all.failed, 1);
        assert_eq!(all.pending, 1);
        assert_eq!(all.total_req_bytes, 300);
        assert_eq!(all.total_res_bytes, 700);
        assert_eq!(all.total_bytes, 1000);
        assert_eq!(all.avg_elapsed_ms, Some(300));
        assert_eq!(
            all.max_elapsed,
            Some((f2, 480, "api.test/slow-checkout".to_string()))
        );

        let filtered = session.filtered_stats("host:api.test 2xx");
        assert_eq!(filtered.total_count, 1);
        assert_eq!(filtered.s2xx, 1);
        assert_eq!(filtered.total_bytes, 400);
        assert_eq!(filtered.avg_elapsed_ms, Some(120));
        assert_eq!(
            filtered.max_elapsed,
            Some((f1, 120, "api.test/users".to_string()))
        );
    }

    #[test]
    fn filter_matches_ws_messages_and_repeat_tags() {
        let mut session = Session::default();
        let f1 = session.open(draft("ws.test"));
        session.add_message(f1, Direction::Response, "文本", "order_created:9981");
        let f2 = session.open(draft("api.test"));
        session.set_comment(f2, "repeat:1 (1/3)");
        let f3 = session.open(draft("api.test"));
        session.set_comment(f3, "repeat:10 (1/2)");

        assert_eq!(session.ids_matching("body:order_created"), vec![f1]);
        assert_eq!(session.ids_matching("repeat:"), vec![f2, f3]);
        assert_eq!(session.ids_matching("repeat:1"), vec![f1, f2]);
        assert_eq!(session.ids_matching("repeat:#10"), vec![f3]);
    }

    #[test]
    fn filter_matches_graphql_operations() {
        let mut session = Session::default();
        let f1 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.test".into(),
            path: "/graphql".into(),
            url: "https://api.test/graphql".into(),
            request_headers: Vec::new(),
        });
        session.append_body(
            f1,
            Direction::Request,
            br#"{"operationName":"GetCart","query":"query GetCart { cart { id } }"}"#,
        );
        let f2 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.test".into(),
            path: "/graphql".into(),
            url: "https://api.test/graphql".into(),
            request_headers: Vec::new(),
        });
        session.append_body(
            f2,
            Direction::Request,
            br#"{"query":"mutation CheckoutOrder { checkout { id } }"}"#,
        );
        let f3 = session.open(draft("api.test"));

        assert_eq!(session.ids_matching("op:"), vec![f1, f2]);
        assert_eq!(session.ids_matching("op:GetCart"), vec![f1]);
        assert_eq!(session.ids_matching("gql:Checkout*"), vec![f2]);
        assert_eq!(
            session.ids_matching("op:GetCart|CheckoutOrder"),
            vec![f1, f2]
        );
        let _ = f3;
    }

    #[test]
    fn facets_aggregate_domains_and_apps_sorted_by_count() {
        let mut session = Session::default();
        let f1 = session.open(draft("api.example.com"));
        session.set_client_ip(f1, "127.0.0.1 (curl)");
        session.replace_response(f1, 200, Vec::new(), Vec::new());

        let f2 = session.open(draft("api.example.com"));
        session.set_client_ip(f2, "127.0.0.1 (Google Chrome)");
        session.replace_response(f2, 502, Vec::new(), Vec::new());

        let f3 = session.open(draft("cdn.example.com"));
        session.set_client_ip(f3, "127.0.0.1 (Google Chrome)");
        session.replace_response(f3, 200, Vec::new(), Vec::new());

        let facets = session.facets();
        assert_eq!(
            facets.domains,
            vec![
                FacetEntry {
                    label: "api.example.com".into(),
                    token: "api.example.com".into(),
                    kind: FacetKind::Domain,
                    count: 2,
                    error_count: 1,
                },
                FacetEntry {
                    label: "cdn.example.com".into(),
                    token: "cdn.example.com".into(),
                    kind: FacetKind::Domain,
                    count: 1,
                    error_count: 0,
                },
            ]
        );
        assert_eq!(
            facets.apps,
            vec![
                FacetEntry {
                    label: "Google Chrome".into(),
                    token: "Google_Chrome".into(),
                    kind: FacetKind::App,
                    count: 2,
                    error_count: 1,
                },
                FacetEntry {
                    label: "curl".into(),
                    token: "curl".into(),
                    kind: FacetKind::App,
                    count: 1,
                    error_count: 0,
                },
            ]
        );
        assert_eq!(session.ids_matching("app:Google_Chrome"), vec![f2, f3]);
        assert_eq!(session.ids_matching("app:curl"), vec![f1]);

        let filtered_facets = session.facets_matching("host:api.example.com");
        assert_eq!(filtered_facets.domains.len(), 1);
        assert_eq!(filtered_facets.domains[0].token, "api.example.com");
        assert_eq!(filtered_facets.domains[0].count, 2);
    }

    #[test]
    fn combine_filters_applies_secondary_filter_strictly_within_base_results() {
        let mut session = Session::default();
        let f1 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "a.example.com".into(),
            path: "/api/orders".into(),
            url: "https://a.example.com/api/orders".into(),
            request_headers: Vec::new(),
        });
        let f2 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "b.example.com".into(),
            path: "/api/users".into(),
            url: "https://b.example.com/api/users".into(),
            request_headers: Vec::new(),
        });
        let f3 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "c.example.com".into(),
            path: "/api/orders".into(),
            url: "https://c.example.com/api/orders".into(),
            request_headers: Vec::new(),
        });

        let base = "host:a.example.com|b.example.com path:/api";
        assert_eq!(session.ids_matching(base), vec![f1, f2]);

        // Secondary host filter narrows to `a.example.com`, does NOT union with `b.example.com`.
        let combined_a = combine_filters(base, "host:a.example.com");
        assert_eq!(session.ids_matching(&combined_a), vec![f1]);

        // Secondary host filter for `c.example.com` (excluded by base) returns empty.
        let combined_c = combine_filters(base, "host:c.example.com");
        assert!(session.ids_matching(&combined_c).is_empty());

        // Secondary path prefix filter narrows within base `path:/api`.
        let combined_orders = combine_filters(base, "path:/api/orders");
        assert_eq!(session.ids_matching(&combined_orders), vec![f1]);
        let _ = f3;
    }

    #[test]
    fn bidirectional_large_bodies_spill_and_hydrate_correctly() {
        let mut session = Session::with_spill_limits(1024, 64 * 1024, 4, Duration::from_secs(60));
        let id = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "storage.test".into(),
            path: "/upload".into(),
            url: "http://storage.test/upload".into(),
            request_headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        });

        // Request body: 2048 bytes (> 1024 limit) containing unique keyword
        let mut req_payload = vec![b'A'; 2048];
        req_payload[100..115].copy_from_slice(b"UNIQUE_REQ_MARK");
        assert!(!session.append_body(id, Direction::Request, &req_payload));

        session.set_response(
            id,
            200,
            vec![("Content-Type".into(), "text/plain".into())],
            None,
        );

        // Response body: 4096 bytes (> 1024 limit) containing unique keyword
        let mut res_payload = vec![b'B'; 4096];
        res_payload[200..215].copy_from_slice(b"UNIQUE_RES_MARK");
        assert!(!session.append_body(id, Direction::Response, &res_payload));

        // Before mark_finished, in-memory bodies are present and spill refs are None
        {
            let raw_flow = session.get(id).unwrap();
            assert_eq!(raw_flow.request_body.len(), 2048);
            assert_eq!(raw_flow.response_body.len(), 4096);
            assert!(raw_flow.request_spill.is_none());
            assert!(raw_flow.response_spill.is_none());
        }

        // Mark finished triggers spill of both request and response to segment file
        session.mark_finished(id);

        {
            let raw_flow = session.get(id).unwrap();
            // In-memory vectors should be freed
            assert!(raw_flow.request_body.is_empty());
            assert!(raw_flow.response_body.is_empty());
            assert!(raw_flow.request_spill.is_some());
            assert!(raw_flow.response_spill.is_some());
        }

        // Hydration reloads both bodies from disk
        let hydrated = session.hydrated(id).unwrap();
        assert_eq!(hydrated.request_body, req_payload);
        assert_eq!(hydrated.response_body, res_payload);

        // Body matching can search both request and response spilled content
        assert_eq!(session.ids_matching("body:UNIQUE_REQ_MARK"), vec![id]);
        assert_eq!(session.ids_matching("body:UNIQUE_RES_MARK"), vec![id]);
        assert!(session.ids_matching("body:NON_EXISTENT_MARK").is_empty());
    }

    #[test]
    fn composite_filters_and_negations_work_as_expected() {
        let mut session = Session::default();
        let f1 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "graphql.example.com".into(),
            path: "/graphql".into(),
            url: "https://graphql.example.com/graphql".into(),
            request_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Client-ID".into(), "MobileApp-v2".into()),
            ],
        });
        session.append_body(
            f1,
            Direction::Request,
            br#"{"operationName":"FetchUserProfile","query":"query FetchUserProfile { me { id name } }"}"#,
        );
        session.set_response(
            f1,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(
            f1,
            Direction::Response,
            br#"{"data":{"me":{"id":"42","name":"Alice"}}}"#,
        );
        session.mark_finished(f1);

        let f2 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "cdn.example.com".into(),
            path: "/assets/style.css".into(),
            url: "https://cdn.example.com/assets/style.css".into(),
            request_headers: vec![("X-Client-ID".into(), "WebApp".into())],
        });
        session.set_response(f2, 404, vec![], None);
        session.mark_finished(f2);

        // GraphQL op filter
        assert_eq!(session.ids_matching("op:FetchUserProfile"), vec![f1]);
        assert_eq!(session.ids_matching("gql:FetchUserProfile"), vec![f1]);
        assert!(session.ids_matching("op:NonExistent").is_empty());

        // Header filter (case-insensitive name and value)
        assert_eq!(session.ids_matching("header:x-client-id"), vec![f1, f2]);
        assert_eq!(session.ids_matching("header:mobileapp"), vec![f1]);

        // Negative term exclusion (-word or mute:word)
        assert_eq!(
            session.ids_matching("host:*.example.com -graphql"),
            vec![f2]
        );
        assert_eq!(
            session.ids_matching("host:*.example.com mute:cdn"),
            vec![f1]
        );

        // Method and status combinations
        assert_eq!(session.ids_matching("POST 200"), vec![f1]);
        assert_eq!(session.ids_matching("GET 4xx"), vec![f2]);
    }

    #[test]
    fn begin_finish_keeps_inline_body_readable_and_respects_concurrent_pin() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));

        // Case 1: concurrent read + filter during out-of-lock flush window sees full bodies,
        // and commit_finish subsequently spills & frees inline memory.
        let id = session.open(draft("race.test"));
        let mut req = vec![b'q'; 1500];
        req.extend_from_slice(b"-REQ_WINDOW");
        let mut res = vec![b's'; 2200];
        res.extend_from_slice(b"-RES_WINDOW");
        session.append_body(id, Direction::Request, &req);
        session.set_response(id, 200, Vec::new(), None);
        session.append_body(id, Direction::Response, &res);
        let mem_before = session.memory_bytes();

        let pending = session.begin_finish(id, now);
        // Before flush/commit: hydrated() and body: filter still see inline bytes!
        let during = session.hydrated(id).unwrap();
        assert_eq!(during.request_body, req);
        assert_eq!(during.response_body, res);
        assert_eq!(session.ids_matching("body:REQ_WINDOW"), vec![id]);
        assert_eq!(session.ids_matching("body:RES_WINDOW"), vec![id]);

        let written = pending.flush();
        session.commit_finish(id, written);
        assert!(session.get(id).unwrap().request_body.is_empty());
        assert!(session.get(id).unwrap().response_body.is_empty());
        assert!(session.get(id).unwrap().request_spill.is_some());
        assert!(session.get(id).unwrap().response_spill.is_some());
        assert!(session.memory_bytes() + req.len() + res.len() <= mem_before + 64);
        let after = session.hydrated(id).unwrap();
        assert_eq!(after.request_body, req);
        assert_eq!(after.response_body, res);

        // Case 2: pinning the flow between begin_finish and commit_finish keeps inline bytes
        // in RAM and does NOT attach SpillRef.
        let pinned_id = session.open(draft("pin-window.test"));
        let pin_body = vec![0xabu8; 1800];
        session.set_response(pinned_id, 200, Vec::new(), None);
        session.append_body(pinned_id, Direction::Response, &pin_body);
        let mem_pinned = session.memory_bytes();

        let pending_pin = session.begin_finish(pinned_id, now);
        assert!(session.set_pinned(pinned_id, true));
        let written_pin = pending_pin.flush();
        session.commit_finish(pinned_id, written_pin);

        let raw_pinned = session.get(pinned_id).unwrap();
        assert!(raw_pinned.pinned);
        assert_eq!(raw_pinned.response_body, pin_body);
        assert!(raw_pinned.response_spill.is_none());
        assert_eq!(session.memory_bytes(), mem_pinned);
    }

    #[test]
    fn finish_spill_drops_buffer_on_flush_and_commit_rejects_same_len_mutation() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));
        let id = session.open(draft("api.vicanso.dev"));
        let original = vec![b'a'; 1024];
        session.set_response(id, 200, Vec::new(), None);
        session.append_body(id, Direction::Response, &original);

        let pending = session.begin_finish(id, now);
        assert_eq!(pending.writes.len(), 1);
        assert!(pending.writes[0].data.is_some());
        let written = pending.flush();
        assert_eq!(written.len(), 1);
        assert!(written[0].1);
        assert!(written[0].0.data.is_none());

        // Case A: mutating the response body to a different payload of the exact same length
        // before commit_finish; the rev guard must reject the stale spill ref.
        let replacement = vec![b'b'; 1024];
        session.replace_response(id, 200, Vec::new(), replacement.clone());
        session.commit_finish(id, written);
        assert_eq!(session.hydrated(id).unwrap().response_body, replacement);

        // Case B: bumping rev while the reservation is still at segment tail rewinds the
        // tail reservation and leaves the inline body unspilled.
        let id2 = session.open(draft("api2.vicanso.dev"));
        let original2 = vec![b'c'; 1024];
        session.set_response(id2, 200, Vec::new(), None);
        session.append_body(id2, Direction::Response, &original2);
        let pending2 = session.begin_finish(id2, now);
        let tail_before = session.spill.segments.back().unwrap().len;
        let written2 = pending2.flush();
        assert!(session.set_comment(id2, "edited before commit"));
        session.commit_finish(id2, written2);
        let tail_after = session.spill.segments.back().unwrap().len;
        assert_eq!(tail_after, tail_before - 1024);
        let flow2 = session.get(id2).unwrap();
        assert_eq!(flow2.response_body, original2);
        assert!(flow2.response_spill.is_none());
    }

    #[test]
    fn bytes_contain_and_arc_spill_readers_handle_binary_and_dropped_segments() {
        assert!(bytes_contain(b"\xff\x00HelloWorld\xfe", "helloworld"));
        assert!(bytes_contain(b"\xff\x00HelloWorld\xfe", "HELLOWORLD"));
        assert!(bytes_contain(b"\xff\xe8\xae\xa2\xe5\x8d\x95\xfe", "订单"));
        assert!(bytes_contain(b"prefix-TOKEN", "token"));
        assert!(bytes_contain(b"T", "t"));
        assert!(bytes_contain(b"any", ""));
        assert!(!bytes_contain(b"\x80\x81\x82", "abc"));
        assert!(!bytes_contain(b"ab", "abc"));

        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut session = Session::with_spill_limits(256, 64 * 1024, 4, Duration::from_secs(60));
        let mut payload = vec![0xffu8; 512];
        payload.extend_from_slice(b"Binary_Needle_42");
        payload.extend_from_slice(&[0xfe, 0x00, 0x80]);

        let id = session.open(draft("bin.vicanso.dev"));
        session.set_response(id, 200, Vec::new(), None);
        session.append_body(id, Direction::Response, &payload);
        let written = session.begin_finish(id, now).flush();
        session.commit_finish(id, written);
        assert!(session.get(id).unwrap().response_spill.is_some());

        // Plan a filter and hold the SpillIo reader across session.clear(); Arc<File> keeps
        // the underlying descriptor valid until the out-of-lock read finishes.
        let plan = session.plan_filter("body:binary_needle_42");
        session.clear();
        assert_eq!(
            plan.finish()
                .into_iter()
                .map(|(fid, _)| fid)
                .collect::<Vec<_>>(),
            vec![id]
        );
    }

    #[test]
    fn cached_views_and_details_preserve_metadata_and_track_server_rev() {
        let mut session = Session::default();
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_millis(1_000);
        let t_res = t0 + Duration::from_millis(35);
        let view_v1 = CachedFlowView {
            id: 7,
            rev: 10,
            protocol: Protocol::WebSocket,
            method: "GET".into(),
            host: "ws.example.com".into(),
            path: "/live".into(),
            url: "wss://ws.example.com/live".into(),
            client_ip: "127.0.0.1 (Browser)".into(),
            conn_info: ConnInfo {
                dns_ms: Some(4),
                tcp_ms: Some(11),
                tls_ms: Some(18),
                reused: false,
                server_addr: "93.184.216.34:443".into(),
                tls_version: "TLSv1.3".into(),
                client_cert: String::new(),
                dialed_before_start: true,
            },
            status: Some(101),
            error: None,
            started: t0,
            response_at: Some(t_res),
            finished_at: None,
            request_bytes: 0,
            response_bytes: 64,
            pinned: false,
            rule_hit: "header".into(),
            rule_hits: Vec::new(),
            comment: "stream".into(),
            relay_source: None,
        };
        session.replace_cached_views(vec![view_v1.clone()]);
        session.set_cached_total(Some(42));
        assert_eq!(session.len(), 42);
        assert!(session.cached_needs_detail(7));

        session.fill_cached_detail(CachedFlowDetail {
            id: 7,
            rev: 10,
            request_headers: vec![("Upgrade".into(), "websocket".into())],
            response_headers: vec![("Upgrade".into(), "websocket".into())],
            request_body: vec![0xff, 0x00, 0xfe],
            response_body: vec![0x89, 0x50, 0x4e, 0x47],
            request_truncated: false,
            response_truncated: false,
            request_encoding_error: Some("bad req gzip".into()),
            response_encoding_error: Some("bad res br".into()),
            request_expired: Some(32768),
            response_expired: Some(65536),
            messages: vec![Message {
                direction: Direction::Response,
                kind: "文本".into(),
                text: "hello".into(),
            }],
            messages_truncated: true,
        });
        assert!(!session.cached_needs_detail(7));

        let flow = session.get(7).unwrap();
        assert_eq!(flow.rule_hit, "header");
        assert_eq!(flow.response_at, Some(t_res));
        assert_eq!(flow.conn_info.tls_version, "TLSv1.3");
        assert_eq!(flow.request_body, vec![0xff, 0x00, 0xfe]);
        assert_eq!(flow.response_body, vec![0x89, 0x50, 0x4e, 0x47]);
        assert_eq!(flow.request_encoding_error(), Some("bad req gzip"));
        assert_eq!(flow.response_encoding_error(), Some("bad res br"));
        assert_eq!(flow.request_expired(), Some(32768));
        assert_eq!(flow.response_expired(), Some(65536));
        assert!(flow.messages_truncated);

        // When server rev advances (e.g. new WS frame), cached_needs_detail becomes true again.
        let rev_before = flow.rev;
        let mut view_v2 = view_v1;
        view_v2.rev = 11;
        session.replace_cached_views(vec![view_v2]);
        assert!(session.get(7).unwrap().rev > rev_before);
        assert!(session.cached_needs_detail(7));
    }

    #[test]
    fn cached_detail_loading_flags_and_stale_revs_behave_cleanly() {
        let mut session = Session::default();
        let local_id = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "local.test".into(),
            path: "/".into(),
            url: "http://local.test/".into(),
            request_headers: vec![],
        });
        let local_flow = session.get(local_id).unwrap();
        assert!(!local_flow.detail_unloaded());
        assert!(!local_flow.detail_pending());
        assert!(!session.drop_cached_flow(local_id));
        assert!(session.get(local_id).is_some());

        let t0 = SystemTime::UNIX_EPOCH + Duration::from_millis(2_000);
        let blank_view = CachedFlowView {
            id: 9,
            rev: 5,
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "empty.test".into(),
            path: "/ping".into(),
            url: "http://empty.test/ping".into(),
            client_ip: String::new(),
            conn_info: ConnInfo::default(),
            status: Some(204),
            error: None,
            started: t0,
            response_at: Some(t0 + Duration::from_millis(2)),
            finished_at: Some(t0 + Duration::from_millis(3)),
            request_bytes: 0,
            response_bytes: 0,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            relay_source: None,
        };
        session.replace_cached_views(vec![blank_view.clone()]);
        assert!(session.get(9).unwrap().detail_unloaded());
        assert!(session.get(9).unwrap().detail_pending());

        // Advancing server summary rev before an older detail arrives keeps detail_pending true.
        let mut newer_view = blank_view;
        newer_view.rev = 8;
        session.replace_cached_views(vec![newer_view]);
        let rev_before_old_detail = session.get(9).unwrap().rev;
        session.fill_cached_detail(CachedFlowDetail {
            id: 9,
            rev: 5,
            request_headers: vec![],
            response_headers: vec![],
            request_body: vec![],
            response_body: vec![],
            request_truncated: false,
            response_truncated: false,
            request_encoding_error: None,
            response_encoding_error: None,
            request_expired: None,
            response_expired: None,
            messages: vec![],
            messages_truncated: false,
        });
        let after_old = session.get(9).unwrap();
        assert!(!after_old.detail_unloaded());
        assert!(after_old.detail_pending());
        assert!(after_old.rev > rev_before_old_detail);

        // Matching rev clears pending even when headers and bodies remain empty.
        let rev_before_final_detail = after_old.rev;
        session.fill_cached_detail(CachedFlowDetail {
            id: 9,
            rev: 8,
            request_headers: vec![],
            response_headers: vec![],
            request_body: vec![],
            response_body: vec![],
            request_truncated: false,
            response_truncated: false,
            request_encoding_error: None,
            response_encoding_error: None,
            request_expired: None,
            response_expired: None,
            messages: vec![],
            messages_truncated: false,
        });
        let after_final = session.get(9).unwrap();
        assert!(!after_final.detail_unloaded());
        assert!(!after_final.detail_pending());
        assert!(after_final.rev > rev_before_final_detail);

        assert!(session.drop_cached_flow(9));
        assert!(session.get(9).is_none());
    }

    #[test]
    fn base64_roundtrip_handles_binary_and_whitespace() {
        for sample in [
            &[][..],
            &[0x00],
            &[0xff, 0xfe],
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff],
        ] {
            let encoded = base64_encode(sample);
            assert_eq!(base64_decode(&encoded).as_deref(), Some(sample));
        }
        assert_eq!(
            base64_decode("  aGVs\r\nbG8= \n").as_deref(),
            Some(&b"hello"[..])
        );
        assert!(base64_decode("bad!char").is_none());
    }

    #[test]
    fn negative_keyed_filter_tokens_and_or_groups_work() {
        let mut session = Session::default();
        let now = crate::clock::now();

        let f1 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.alpha.com".into(),
            path: "/graphql".into(),
            url: "https://api.alpha.com/graphql".into(),
            request_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Trace".into(), "trace-alpha".into()),
            ],
        });
        session.set_client_ip(f1, "127.0.0.1 (Google Chrome)");
        session.append_body(
            f1,
            Direction::Request,
            br#"{"operationName":"IntrospectionQuery","query":"query IntrospectionQuery { __schema { queryType { name } } }"}"#,
        );
        session.set_response(
            f1,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(f1, Direction::Response, b"schema_payload_ok");
        session.set_pinned(f1, true);
        session.set_comment(f1, "noisy introspection");
        session.mark_finished_at(f1, now + Duration::from_millis(80));

        let f2 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "OPTIONS".into(),
            host: "sub.beta.org".into(),
            path: "/healthz/ping".into(),
            url: "https://sub.beta.org/healthz/ping".into(),
            request_headers: vec![("Origin".into(), "https://app.test".into())],
        });
        session.set_client_ip(f2, "10.0.0.8 (curl)");
        session.set_response(
            f2,
            204,
            vec![("Content-Type".into(), "text/plain".into())],
            None,
        );
        session.set_comment(f2, "repeat:1 (1/2)");
        session.mark_finished_at(f2, now + Duration::from_millis(1500));

        let f3 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "GET".into(),
            host: "cdn.gamma.net".into(),
            path: "/static/logo.png".into(),
            url: "https://cdn.gamma.net/static/logo.png".into(),
            request_headers: vec![("Accept".into(), "image/png".into())],
        });
        session.set_client_ip(f3, "127.0.0.1 (Safari)");
        session.set_response(
            f3,
            304,
            vec![
                ("Content-Type".into(), "image/png".into()),
                ("Cache-Control".into(), "max-age=3600".into()),
            ],
            None,
        );
        session.mark_finished_at(f3, now + Duration::from_millis(40));

        let f4 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.delta.io".into(),
            path: "/graphql".into(),
            url: "https://api.delta.io/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.set_client_ip(f4, "192.168.1.9 (MyApp)");
        session.append_body(
            f4,
            Direction::Request,
            br#"{"operationName":"CheckoutOrder","query":"mutation CheckoutOrder { checkout { id } }"}"#,
        );
        session.set_error(f4, "断点丢弃");
        session.add_message(f4, Direction::Response, "文本", "heartbeat_ping");

        // -host: / -domain: with wildcard and `|` / `, ` OR
        assert_eq!(
            session.ids_matching("-host:api.alpha.com|*.beta.org"),
            vec![f3, f4]
        );
        assert_eq!(
            session.ids_matching("-domain:cdn.gamma.net, *.beta.org"),
            vec![f1, f4]
        );

        // -path:
        assert_eq!(session.ids_matching("-path:/healthz|/static"), vec![f1, f4]);

        // -app: / -proc: / -ip: / -client:
        assert_eq!(
            session.ids_matching("-app:Google_Chrome|curl"),
            vec![f3, f4]
        );
        assert_eq!(
            session.ids_matching("-proc:safari -ip:10.0.0"),
            vec![f1, f4]
        );
        assert_eq!(session.ids_matching("-client:myapp"), vec![f1, f2, f3]);

        // -status: exact, class, err / fail / 失败
        assert_eq!(session.ids_matching("-status:204|3xx|err"), vec![f1]);
        assert_eq!(session.ids_matching("-status:fail,200"), vec![f2, f3]);
        assert_eq!(session.ids_matching("-status:失败"), vec![f1, f2, f3]);

        // -method:
        assert_eq!(session.ids_matching("-method:OPTIONS|GET"), vec![f1, f4]);

        // -type: / -ct:
        assert_eq!(session.ids_matching("-type:image|plain"), vec![f1, f4]);
        assert_eq!(session.ids_matching("-ct:json"), vec![f2, f3]);

        // -op: / -gql: / -operation:
        assert_eq!(
            session.ids_matching("-op:IntrospectionQuery"),
            vec![f2, f3, f4]
        );
        assert_eq!(session.ids_matching("op: -gql:Introspection*"), vec![f4]);
        assert_eq!(session.ids_matching("-operation:"), vec![f2, f3]);

        // -note: / -comment: and -repeat:
        assert_eq!(session.ids_matching("-note:"), vec![f3, f4]);
        assert_eq!(
            session.ids_matching("-comment:introspection|repeat"),
            vec![f3, f4]
        );
        assert_eq!(session.ids_matching("-repeat:"), vec![f1, f3, f4]);
        assert_eq!(session.ids_matching("-repeat:1"), vec![f3, f4]);

        // -pin: and -slow:
        assert_eq!(session.ids_matching("-pin:"), vec![f2, f3, f4]);
        assert_eq!(session.ids_matching("-slow:"), vec![f1, f3, f4]);

        // -header: and -body:
        assert_eq!(
            session.ids_matching("-header:x-trace|cache-control"),
            vec![f2, f4]
        );
        assert_eq!(
            session.ids_matching("-body:schema_payload|heartbeat_ping"),
            vec![f2, f3]
        );

        // Bare `-keyword` and `mute:` continue working identically alongside negative tokens.
        assert_eq!(
            session.ids_matching("-gamma mute:beta -status:err"),
            vec![f1]
        );
    }

    #[test]
    fn plan_filter_handles_spilled_negative_body_and_op_predicates() {
        let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));

        let make_gql_body = |op: &str, filler: u8| -> Vec<u8> {
            let pad = String::from_utf8(vec![filler; 1200]).unwrap();
            format!(
                r#"{{"operationName":"{op}","query":"query {op} {{ viewer {{ id }} }}","variables":{{"pad":"{pad}"}}}}"#
            )
            .into_bytes()
        };

        let g1 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "gql.test".into(),
            path: "/graphql".into(),
            url: "https://gql.test/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.append_body(
            g1,
            Direction::Request,
            &make_gql_body("IntrospectionQuery", b'x'),
        );
        let mut res1 = vec![b'a'; 1200];
        res1.extend_from_slice(b"-secret-token-alpha");
        session.append_body(g1, Direction::Response, &res1);
        session.mark_finished(g1);

        let g2 = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "gql.test".into(),
            path: "/graphql".into(),
            url: "https://gql.test/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.append_body(g2, Direction::Request, &make_gql_body("GetOrders", b'y'));
        let mut res2 = vec![b'b'; 1200];
        res2.extend_from_slice(b"-order-list-ok");
        session.append_body(g2, Direction::Response, &res2);
        session.mark_finished(g2);

        // Confirm both request and response bodies spilled to disk.
        assert!(session.get(g1).unwrap().request_spill.is_some());
        assert!(session.get(g1).unwrap().response_spill.is_some());
        assert!(session.get(g2).unwrap().request_spill.is_some());
        assert!(session.get(g2).unwrap().response_spill.is_some());

        let ids_no_introspection: Vec<u64> = session
            .plan_filter("-op:IntrospectionQuery")
            .finish()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids_no_introspection, vec![g2]);
        assert_eq!(
            session.filtered_stats("-op:IntrospectionQuery").total_count,
            1
        );

        let ids_no_secret: Vec<u64> = session
            .plan_filter("-body:secret-token-alpha")
            .finish()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids_no_secret, vec![g2]);
        assert_eq!(
            session
                .filtered_stats("-body:secret-token-alpha")
                .total_count,
            1
        );
    }

    #[test]
    fn clear_response_marks_dropped_response_breakpoint_as_failed() {
        let mut session = Session::default();
        let id = session.open(draft("drop.test"));
        session.set_client_ip(id, "127.0.0.1 (curl)");
        session.set_response(
            id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            Some(Protocol::Http2),
        );
        session.append_body(id, Direction::Response, b"{\"ok\":true}");

        // Simulate response breakpoint drop: clear response, set error, finish.
        session.clear_response(id);
        session.set_error(id, "断点丢弃");
        session.mark_finished(id);

        let flow = session.get(id).unwrap();
        assert_eq!(flow.status, None);
        assert_eq!(flow.error.as_deref(), Some("断点丢弃"));
        assert!(flow.response_headers.is_empty());
        assert!(flow.response_body.is_empty());

        assert_eq!(session.ids_matching("失败"), vec![id]);
        assert!(session.ids_matching("-status:err").is_empty());

        let stats = session.filtered_stats("");
        assert_eq!(stats.s2xx, 0);
        assert_eq!(stats.failed, 1);

        let facets = session.facets();
        assert_eq!(facets.domains[0].error_count, 1);
        assert_eq!(facets.apps[0].error_count, 1);
    }

    #[test]
    fn client_facets_collapse_helpers_avoid_cfnetwork_false_positives_and_annotate_lan_os() {
        assert!(!is_mobile_user_agent(
            "ShopMac/1.0 CFNetwork/1568 Darwin/24.1.0"
        ));
        assert!(is_mobile_user_agent(
            "App/1.0 (iPhone; iOS 18.1) CFNetwork/1568"
        ));
        assert_eq!(
            classify_client_facet_kind(
                "127.0.0.1",
                &[("User-Agent".into(), "ShopApp/1.0 (iPhone; iOS 18.1)".into())]
            ),
            FacetKind::Desktop
        );

        let mut session = Session::default();
        let a = session.open(draft("api.test"));
        session.set_client_ip(a, "127.0.0.1 (Google Chrome Helper (Renderer))");
        session.replace_response(a, 200, Vec::new(), Vec::new());

        let b = session.open(draft("api.test"));
        session.set_client_ip(b, "127.0.0.1 (Google Chrome Helper)");
        session.replace_response(b, 500, Vec::new(), Vec::new());

        let mut mobile_draft = draft("api.test");
        mobile_draft.request_headers = vec![(
            "User-Agent".into(),
            "Shop/2.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)".into(),
        )];
        let c = session.open(mobile_draft);
        session.set_client_ip(c, "10.49.83.239");
        session.replace_response(c, 200, Vec::new(), Vec::new());

        let facets = session.facets();
        assert_eq!(facets.apps.len(), 2);
        assert_eq!(facets.apps[0].label, "Google Chrome");
        assert_eq!(facets.apps[0].token, "Google_Chrome");
        assert_eq!(facets.apps[0].count, 2);
        assert_eq!(facets.apps[0].error_count, 1);
        assert_eq!(facets.apps[1].label, "10.49.83.239 · iOS");
        assert_eq!(facets.apps[1].token, "10.49.83.239");
        assert_eq!(facets.apps[1].kind, FacetKind::Mobile);
        assert_eq!(
            strip_subprocess_suffix("Google Chrome Helper (Aperitif)"),
            "Google Chrome"
        );

        assert_eq!(
            format_client_label(&relay_label("deadbeef1234"), crate::i18n::Lang::En),
            "Relay deadbeef"
        );

        // Repeated unknown UA skips re-scanning while a later distinct mobile/OS UA still upgrades.
        let mut upgrade_session = Session::default();
        for _ in 0..4 {
            let mut f = draft("api.vicanso.dev");
            f.request_headers = vec![("User-Agent".into(), "zniff-bench/1.0".into())];
            let fid = upgrade_session.open(f);
            upgrade_session.set_client_ip(fid, "192.168.1.42");
        }
        let mut mob = draft("api.vicanso.dev");
        mob.request_headers = vec![("User-Agent".into(), "App/1.0 (Android 15)".into())];
        let mob_id = upgrade_session.open(mob);
        upgrade_session.set_client_ip(mob_id, "192.168.1.42");
        let upgraded = upgrade_session.facets();
        assert_eq!(upgraded.apps.len(), 1);
        assert_eq!(upgraded.apps[0].kind, FacetKind::Mobile);
        assert_eq!(upgraded.apps[0].label, "192.168.1.42 · Android");
        assert_eq!(upgraded.apps[0].count, 5);
    }

    #[test]
    fn clear_with_undo_stash_restore_and_merge_without_id_collisions() {
        let mut session = Session::default();
        let t0 = crate::clock::now();
        let a = session.open(draft("a.example"));
        session.replace_response(a, 200, Vec::new(), b"alpha".to_vec());
        let b = session.open(draft("b.example"));
        session.replace_response(b, 201, Vec::new(), b"beta".to_vec());
        let bytes_before = session.bytes;

        assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 2);
        assert_eq!(session.len(), 0);
        assert_eq!(session.bytes, 0);
        assert_eq!(
            session.has_clear_undo_at(t0 + Duration::from_secs(1)),
            Some(2)
        );

        // Clearing an already-empty session within TTL is a no-op and preserves stash.
        assert_eq!(
            session.clear_with_undo_at(t0 + Duration::from_secs(1), CLEAR_UNDO_TTL),
            0
        );
        assert_eq!(
            session.has_clear_undo_at(t0 + Duration::from_secs(2)),
            Some(2)
        );

        // New traffic arrives while the undo toast is visible.
        let c = session.open(draft("c.example"));
        assert!(c > b);
        session.replace_response(c, 202, Vec::new(), b"gamma".to_vec());

        // Restore within 5s merges old flows before new flows with no ID collisions.
        assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(3)), 2);
        assert_eq!(session.len(), 3);
        let ids: Vec<u64> = session.flows.iter().map(|flow| flow.id).collect();
        assert_eq!(ids, vec![a, b, c]);
        assert_eq!(session.get(a).unwrap().host, "a.example");
        assert_eq!(session.get(b).unwrap().host, "b.example");
        assert_eq!(session.get(c).unwrap().host, "c.example");
        assert!(session.bytes >= bytes_before);
        assert_eq!(session.has_clear_undo_at(t0 + Duration::from_secs(3)), None);
        // Second undo is a no-op.
        assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(3)), 0);
    }

    #[test]
    fn clear_with_undo_remaps_colliding_ids_on_restore() {
        let mut session = Session::default();
        let t0 = crate::clock::now();
        let a = session.open(draft("old.example"));
        assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);

        // Simulate a colliding ID (e.g. from cached web view sync).
        session.next_id = a - 1;
        let colliding = session.open(draft("new.example"));
        assert_eq!(colliding, a);

        assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(1)), 1);
        assert_eq!(session.len(), 2);
        let hosts: Vec<&str> = session
            .flows
            .iter()
            .map(|flow| flow.host.as_str())
            .collect();
        assert_eq!(hosts, vec!["old.example", "new.example"]);
        assert_ne!(session.flows[0].id, session.flows[1].id);
    }

    #[test]
    fn clear_with_undo_expires_and_drops_on_ttl_or_next_clear() {
        let mut session = Session::default();
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        session.open(draft("first.example"));
        assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);

        // Before 5s: not expired.
        assert!(!session.expire_clear_undo_at(t0 + Duration::from_secs(4)));
        assert_eq!(
            session.has_clear_undo_at(t0 + Duration::from_secs(4)),
            Some(1)
        );

        // At 5s: expires and drops stash.
        assert!(session.expire_clear_undo_at(t0 + CLEAR_UNDO_TTL));
        assert_eq!(session.has_clear_undo_at(t0 + CLEAR_UNDO_TTL), None);
        assert_eq!(session.undo_clear_at(t0 + CLEAR_UNDO_TTL), 0);

        // Next non-empty clear replaces previous stash.
        session.open(draft("second.example"));
        assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);
        let third = session.open(draft("third.example"));
        assert_eq!(
            session.clear_with_undo_at(t0 + Duration::from_secs(1), CLEAR_UNDO_TTL),
            1
        );
        assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(2)), 1);
        assert_eq!(session.len(), 1);
        assert_eq!(session.get(third).unwrap().host, "third.example");

        // Hard clear drops stash immediately.
        assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);
        session.clear();
        assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(1)), 0);
    }

    #[test]
    fn filter_rule_token_matches_lines_groups_verbs_and_negation() {
        let mut s = Session::default();
        let make_draft = |path: &str| FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: path.into(),
            url: format!("https://api.test{path}"),
            request_headers: vec![],
        };
        let f1 = s.open(make_draft("/one"));
        let f2 = s.open(make_draft("/two"));
        let f3 = s.open(make_draft("/three"));
        let f4 = s.open(make_draft("/legacy"));

        s.set_rule_hit_details(
            f1,
            "replace header",
            vec![
                RuleHit {
                    group_name: None,
                    line_no: 2,
                    verb: "replace".into(),
                },
                RuleHit {
                    group_name: None,
                    line_no: 5,
                    verb: "header".into(),
                },
            ],
        );
        s.set_rule_hit_details(
            f2,
            "map-local",
            vec![RuleHit {
                group_name: Some("Mock".into()),
                line_no: 2,
                verb: "map-local".into(),
            }],
        );
        s.set_rule_hit(f4, "delay");

        assert_eq!(s.ids_matching("rule:"), vec![f1, f2, f4]);
        assert_eq!(s.ids_matching("-rule:"), vec![f3]);
        assert_eq!(s.ids_matching("rule:2"), vec![f1, f2]);
        assert_eq!(s.ids_matching("rule:#5"), vec![f1]);
        assert_eq!(s.ids_matching("rule:mock:2"), vec![f2]);
        assert_eq!(s.ids_matching("rule:replace"), vec![f1]);
        assert_eq!(s.ids_matching("rule:replace|delay"), vec![f1, f4]);
        assert_eq!(s.ids_matching("rule:mock"), vec![f2]);
        assert_eq!(s.ids_matching("-rule:replace"), vec![f2, f3, f4]);
        assert_eq!(s.ids_matching("-rule:mock:2"), vec![f1, f3, f4]);

        s.set_rule_hit_details(
            f3,
            "cors",
            vec![RuleHit {
                group_name: Some("Charles XML".into()),
                line_no: 4,
                verb: "cors".into(),
            }],
        );
        assert_eq!(s.ids_matching(r#"rule:"Charles XML":4"#), vec![f3]);
        assert_eq!(s.ids_matching(r#"rule:"Charles XML""#), vec![f3]);
        assert_eq!(s.ids_matching(r#"-rule:"Charles XML":4"#), vec![f1, f2, f4]);
    }

    #[test]
    fn session_markers_insert_rename_remove_stats_and_mark_filter() {
        let mut s = Session::default();
        let make_draft = |path: &str| FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: path.into(),
            url: format!("https://api.test{path}"),
            request_headers: vec![],
        };
        let f0 = s.open(make_draft("/init"));
        let m1 = s.add_marker("  Start login test  ");
        let f1 = s.open(make_draft("/login"));
        s.set_response(f1, 200, vec![], None);
        let f2 = s.open(make_draft("/me"));
        s.set_response(f2, 500, vec![], None);
        let m2 = s.add_marker("Checkout flow");
        let f3 = s.open(make_draft("/order"));
        s.set_response(f3, 201, vec![], None);

        assert!(s.get(m1).unwrap().is_marker());
        assert_eq!(s.get(m1).unwrap().path, "Start login test");
        assert_eq!(s.flows_in_marker_section(m1), 2);
        assert_eq!(s.flows_in_marker_section(m2), 1);
        assert_eq!(s.active_marker_for(f0), None);
        assert_eq!(s.active_marker_for(m1), Some("Start login test"));
        assert_eq!(s.active_marker_for(f2), Some("Start login test"));
        assert_eq!(s.active_marker_for(f3), Some("Checkout flow"));

        // Empty filter shows all flows and markers in chronological order.
        assert_eq!(s.ids_matching(""), vec![f0, m1, f1, f2, m2, f3]);
        // `mark:` shows only marker rows; `-mark:` hides marker rows.
        assert_eq!(s.ids_matching("mark:"), vec![m1, m2]);
        assert_eq!(s.ids_matching("-mark:"), vec![f0, f1, f2, f3]);
        // `mark:<text>` shows matching marker and flows in its section.
        assert_eq!(s.ids_matching("mark:login"), vec![m1, f1, f2]);
        assert_eq!(s.ids_matching("mark:checkout"), vec![m2, f3]);
        assert_eq!(
            s.ids_matching("mark:login|checkout"),
            vec![m1, f1, f2, m2, f3]
        );
        // Combined with status filter.
        assert_eq!(s.ids_matching("mark:login status:5xx"), vec![f2]);
        // Negated `mark:<text>` excludes matching marker and its section.
        assert_eq!(s.ids_matching("-mark:login"), vec![f0, m2, f3]);
        // Stats and facets ignore marker rows.
        let stats = s.filtered_stats("");
        assert_eq!(stats.total_count, 4);
        assert_eq!(stats.s2xx, 2);
        assert_eq!(stats.s5xx, 1);
        assert_eq!(stats.pending, 1);
        let facets = s.facets();
        assert_eq!(facets.domains.len(), 1);
        assert_eq!(facets.domains[0].count, 4);

        // Rename and remove markers.
        assert!(s.rename_marker(m1, "Auth phase"));
        assert_eq!(s.ids_matching("mark:auth"), vec![m1, f1, f2]);
        assert!(!s.rename_marker(f1, "nope"));
        assert!(!s.remove_marker(f1));
        assert!(s.remove_marker(m2));
        assert_eq!(s.ids_matching("mark:"), vec![m1]);
    }

    #[test]
    fn clear_unpinned_is_undoable_and_preserves_pinned() {
        let mut s = Session::default();
        let make_draft = |path: &str| FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: path.into(),
            url: format!("https://api.test{path}"),
            request_headers: vec![],
        };
        let f1 = s.open(make_draft("/u1"));
        let p1 = s.open(make_draft("/p1"));
        assert!(s.set_pinned(p1, true));
        let f2 = s.open(make_draft("/u2"));
        let p2 = s.open(make_draft("/p2"));
        assert!(s.set_pinned(p2, true));
        let f3 = s.open(make_draft("/u3"));

        let base = crate::clock::now();
        assert_eq!(
            s.clear_unpinned_with_undo_at(base, Duration::from_secs(5)),
            3
        );
        assert_eq!(s.ids_matching(""), vec![p1, p2]);
        assert!(s.get(f1).is_none() && s.get(f2).is_none() && s.get(f3).is_none());

        let f4 = s.open(make_draft("/new"));
        assert_eq!(s.ids_matching(""), vec![p1, p2, f4]);

        // Clearing when only pinned flows exist returns 0? No, f4 is unpinned so test empty-unpinned separately.
        assert_eq!(s.undo_clear_at(base + Duration::from_secs(2)), 3);
        assert_eq!(s.ids_matching(""), vec![f1, p1, f2, p2, f3, f4]);

        // Expired undo drops unpinned stash cleanly while keeping pinned flows intact.
        assert_eq!(
            s.clear_unpinned_with_undo_at(base + Duration::from_secs(10), Duration::from_secs(5)),
            4
        );
        assert_eq!(
            s.clear_unpinned_with_undo_at(base + Duration::from_secs(11), Duration::from_secs(5)),
            0
        );
        assert_eq!(s.undo_clear_at(base + Duration::from_secs(20)), 0);
        assert_eq!(s.ids_matching(""), vec![p1, p2]);
    }

    #[test]
    fn tunnel_passthrough_stats_facets_caps_and_method_filters() {
        let mut s = Session::default();
        let tcp = s.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "TCP".into(),
            host: "tcp.vicanso.dev".into(),
            path: "tcp.vicanso.dev:9000".into(),
            url: "tcp://tcp.vicanso.dev:9000".into(),
            request_headers: vec![],
        });
        assert!(s.append_body_capped(
            tcp,
            Direction::Request,
            &vec![b'a'; TUNNEL_SAMPLE_CAP + 512],
            TUNNEL_SAMPLE_CAP,
        ));
        assert!(s.append_body_capped(
            tcp,
            Direction::Response,
            &vec![b'b'; TUNNEL_SAMPLE_CAP + 128],
            TUNNEL_SAMPLE_CAP,
        ));
        s.add_transfer(tcp, Direction::Request, (TUNNEL_SAMPLE_CAP + 512) as u64);
        s.add_transfer(tcp, Direction::Response, (TUNNEL_SAMPLE_CAP + 128) as u64);
        s.set_tunnel_notice(tcp, TUNNEL_NOTICE_SERVER_FIRST);
        s.mark_finished(tcp);

        let tls_decoded = s.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "TLS".into(),
            host: "tls.vicanso.dev".into(),
            path: "tls.vicanso.dev:8443".into(),
            url: "tls://tls.vicanso.dev:8443".into(),
            request_headers: vec![],
        });
        assert!(!s.append_body_capped(tls_decoded, Direction::Request, b"ping", TUNNEL_SAMPLE_CAP));
        s.set_tunnel_notice(tls_decoded, TUNNEL_NOTICE_NON_HTTP_TLS);
        s.mark_finished(tls_decoded);

        let bypass = s.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "CONNECT".into(),
            host: "mqtt.vicanso.dev".into(),
            path: "mqtt.vicanso.dev:1883".into(),
            url: "mqtt.vicanso.dev:1883".into(),
            request_headers: vec![],
        });
        assert!(!s.append_body_capped(bypass, Direction::Request, b"ciphertext", 0));
        s.set_tunnel_notice(bypass, "非 HTTP ALPN（mqtt），已改为隧道");
        s.mark_finished(bypass);

        let broken = s.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "CONNECT".into(),
            host: "err.vicanso.dev".into(),
            path: "err.vicanso.dev:443".into(),
            url: "err.vicanso.dev:443".into(),
            request_headers: vec![],
        });
        s.set_error(broken, "connection refused");
        s.mark_finished(broken);

        let tcp_flow = s.get(tcp).unwrap();
        assert_eq!(tcp_flow.request_body.len(), TUNNEL_SAMPLE_CAP);
        assert_eq!(tcp_flow.response_body.len(), TUNNEL_SAMPLE_CAP);
        assert!(tcp_flow.request_truncated);
        assert!(tcp_flow.response_truncated);
        assert_eq!(tcp_flow.transfer_bytes(), TUNNEL_SAMPLE_CAP * 2 + 512 + 128);
        assert!(tcp_flow.is_tunnel_passthrough());
        assert!(tcp_flow.is_non_http_tunnel());
        assert!(!tcp_flow.is_failed());
        assert!(s.get(tls_decoded).unwrap().is_non_http_tunnel());

        let bypass_flow = s.get(bypass).unwrap();
        assert!(bypass_flow.request_body.is_empty());
        assert!(!bypass_flow.request_truncated);
        assert!(bypass_flow.is_tunnel_passthrough());
        assert!(!bypass_flow.is_non_http_tunnel());
        assert!(!bypass_flow.is_failed());

        assert!(is_decrypted_non_http_tls_notice(TUNNEL_NOTICE_NON_HTTP_TLS));
        assert!(!is_decrypted_non_http_tls_notice(
            TUNNEL_NOTICE_SERVER_FIRST
        ));
        assert!(is_tunnel_notice("非 HTTP ALPN（mqtt），已改为隧道"));
        assert!(is_tunnel_notice("内存压力降级，已改为隧道"));
        assert!(is_tunnel_notice("Downgraded to tunnel on memory pressure"));

        assert_eq!(s.ids_matching("method:TCP"), vec![tcp]);
        assert_eq!(s.ids_matching("method:TLS"), vec![tls_decoded]);
        assert_eq!(s.ids_matching("method:TCP,TLS"), vec![tcp, tls_decoded]);
        assert_eq!(s.ids_matching("-method:TCP,TLS"), vec![bypass, broken]);
        assert_eq!(s.ids_matching("status:fail"), vec![broken]);

        let stats = s.filtered_stats("");
        assert_eq!(stats.total_count, 4);
        assert_eq!(stats.failed, 1);

        let facets = s.facets();
        let domain_errs: usize = facets.domains.iter().map(|entry| entry.error_count).sum();
        assert_eq!(domain_errs, 1);
        assert_eq!(
            facets
                .domains
                .iter()
                .find(|entry| entry.label == "tcp.vicanso.dev")
                .map(|entry| (entry.count, entry.error_count)),
            Some((1, 0))
        );
    }

    #[test]
    fn memory_pressure_notice_is_classified_as_tunnel_passthrough() {
        let mut s = Session::default();
        let mem_downgrade = s.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "CONNECT".into(),
            host: "stream.vicanso.dev".into(),
            path: "stream.vicanso.dev:443".into(),
            url: "stream.vicanso.dev:443".into(),
            request_headers: vec![],
        });
        s.set_tunnel_notice(mem_downgrade, "内存压力降级，已改为隧道");
        let mem_flow = s.get(mem_downgrade).expect("memory pressure flow");
        assert!(mem_flow.is_tunnel_passthrough());
        assert!(!mem_flow.is_failed());
    }

    #[test]
    fn header_filter_supports_keyword_key_value_and_negation() {
        let mut session = Session::default();

        let mut d_a = draft("api.vicanso.dev");
        d_a.request_headers = vec![
            ("X-Real-Ip".into(), "10.1.225.22".into()),
            ("Origin".into(), "https://api.vicanso.dev".into()),
            ("Cookie".into(), "a=b; c=d".into()),
            ("Authorization".into(), "Bearer tok 1".into()),
        ];
        let a = session.open(d_a);
        session.set_response(
            a,
            200,
            vec![("X-Resp-Time".into(), "12:34:56".into())],
            None,
        );

        let mut d_b = draft("api.vicanso.dev");
        d_b.request_headers = vec![
            ("X-Real-Ip".into(), "10.0.0.1".into()),
            ("X-Forwarded-For".into(), "10.1.225.22".into()),
        ];
        let b = session.open(d_b);

        let mut d_c = draft("api.vicanso.dev");
        d_c.request_headers = vec![
            ("X-My-X-Real-Ip".into(), "10.1.225.22".into()),
            ("X-Real-Ip".into(), "::1".into()),
        ];
        let c = session.open(d_c);

        let mut d_d = draft("api.vicanso.dev");
        d_d.request_headers = vec![("Content-Type".into(), "application/json".into())];
        let d = session.open(d_d);

        // 1. Keyword matches any header name or value.
        assert_eq!(session.ids_matching("header:x-real-ip"), vec![a, b, c]);
        assert_eq!(session.ids_matching("header:10.1.225.22"), vec![a, b, c]);

        // 2 & 3. `=` and `:` bind exact header name + value substring on the same header.
        assert_eq!(
            session.ids_matching("header:x-real-ip=10.1.225.22"),
            vec![a]
        );
        assert_eq!(
            session.ids_matching("header:X-Real-Ip=10.1.225.22"),
            vec![a]
        );
        assert_eq!(
            session.ids_matching("header:x-real-ip:10.1.225.22"),
            vec![a]
        );

        // 4. Negation works for paired matches and presence checks.
        assert_eq!(
            session.ids_matching("-header:x-real-ip=10.1.225.22"),
            vec![b, c, d]
        );
        assert_eq!(
            session.ids_matching("-header:x-real-ip:10.1.225.22"),
            vec![b, c, d]
        );
        assert_eq!(session.ids_matching("header:x-real-ip="), vec![a, b, c]);
        assert_eq!(session.ids_matching("-header:x-real-ip="), vec![d]);

        // Colons/equals inside values, URLs, timestamps, quotes, response headers, and OR groups.
        assert_eq!(session.ids_matching("header:x-real-ip=::1"), vec![c]);
        assert_eq!(session.ids_matching("header:cookie=a=b"), vec![a]);
        assert_eq!(
            session.ids_matching("header:origin=https://api.vicanso.dev"),
            vec![a]
        );
        assert_eq!(
            session.ids_matching("header:https://api.vicanso.dev"),
            vec![a]
        );
        assert_eq!(session.ids_matching("header:12:34:56"), vec![a]);
        assert_eq!(session.ids_matching("header:x-resp-time=12:34:56"), vec![a]);
        assert_eq!(
            session.ids_matching("header:authorization=\"bearer tok 1\""),
            vec![a]
        );
        assert_eq!(
            session.ids_matching("header:x-real-ip=10.1.225.22|x-real-ip=10.0.0.1"),
            vec![a, b]
        );
    }

    #[test]
    fn plan_filter_after_handles_unsorted_ids_and_preserves_marker_context() {
        let mut session = Session::default();
        let now = crate::clock::now();
        let mk_flow = |id: u64, protocol: Protocol, method: &str, host: &str, path: &str| Flow {
            id,
            protocol,
            method: method.to_string(),
            host: host.to_string(),
            path: path.to_string(),
            url: if host.is_empty() {
                String::new()
            } else {
                format!("https://{host}{path}")
            },
            client_ip: String::new(),
            conn_info: LazyConnInfo::default(),
            status: (protocol != Protocol::Marker).then_some(200),
            error: None,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_spill: None,
            response_spill: None,
            request_truncated: false,
            response_truncated: false,
            started: now,
            response_at: None,
            finished_at: Some(now),
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev: id,
            cold: None,
            accounted: 0,
        };

        // Push non-monotonic IDs [10, 4 (marker), 20, 5] so `ids_unsorted == true`.
        session.push_flow(mk_flow(
            10,
            Protocol::Http2,
            "GET",
            "api.vicanso.dev",
            "/ten",
        ));
        session.push_flow(mk_flow(4, Protocol::Marker, "MARK", "", "phase-a"));
        session.push_flow(mk_flow(
            20,
            Protocol::Http2,
            "GET",
            "api.vicanso.dev",
            "/twenty",
        ));
        session.push_flow(mk_flow(
            5,
            Protocol::Http2,
            "GET",
            "api.vicanso.dev",
            "/five",
        ));
        assert!(session.ids_unsorted);

        let (plan_empty, cursor_empty) = session.plan_filter_after("", 5);
        let ids_empty: Vec<u64> = plan_empty.finish().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids_empty, vec![10, 20]);
        assert_eq!(cursor_empty, 5);

        let (plan_marked, cursor_marked) = session.plan_filter_after("mark:phase-a", 5);
        let ids_marked: Vec<u64> = plan_marked.finish().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids_marked, vec![20]);
        assert_eq!(cursor_marked, 5);

        let (plan_deferred, _) = session.plan_filter_after("host:api.vicanso.dev body:", 5);
        let ids_deferred: Vec<u64> = plan_deferred
            .finish()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids_deferred, vec![10, 20]);
    }

    #[test]
    fn lazy_conn_info_and_cold_metadata_shrink_flow_footprint() {
        assert!(
            std::mem::size_of::<Flow>() <= 512,
            "Flow size grew unexpectedly: {} bytes",
            std::mem::size_of::<Flow>()
        );
        assert_eq!(
            std::mem::size_of::<LazyConnInfo>(),
            std::mem::size_of::<usize>()
        );
        assert_eq!(
            std::mem::size_of::<Option<Box<FlowCold>>>(),
            std::mem::size_of::<usize>()
        );

        let empty: LazyConnInfo = ConnInfo::default().into();
        assert!(empty.0.is_none());
        assert_eq!(empty, ConnInfo::default());

        let dialed_only: LazyConnInfo = ConnInfo {
            dialed_before_start: true,
            ..Default::default()
        }
        .into();
        assert!(dialed_only.0.is_some());
        assert!(dialed_only.dialed_before_start);

        let mut lazy = LazyConnInfo::default();
        let _ = &mut *lazy;
        assert!(lazy.0.is_some());
        assert_eq!(lazy, LazyConnInfo::default());
        assert!(lazy.clone().0.is_none());

        let mut session = Session::default();
        let id = session.open(draft("api.vicanso.dev"));
        session.set_conn_info(
            id,
            ConnInfo {
                tls_version: "TLSv1.3".into(),
                ..Default::default()
            },
        );
        session.replace_request(id, Vec::new(), Vec::new());
        session.clear_response(id);

        let flow = session.flows.back_mut().unwrap();
        assert!(flow.cold.is_none());
        assert_eq!(flow.conn_info.tls_version, "TLSv1.3");

        flow.set_request_expired(Some(42));
        flow.set_relay_source(Some("share-1".into()));
        assert!(flow.cold.is_some());
        assert_eq!(flow.request_expired(), Some(42));
        assert_eq!(flow.relay_source(), Some("share-1"));

        flow.set_request_expired(None);
        flow.set_relay_source(None);
        assert!(flow.cold.is_none());
    }
}
