//! In-memory capture session with a ring-segment temporary spill store for large bodies.
//!
//! Bodies are already decompressed by the proxy. The 1 MB cap is per
//! direction. Completed unpinned bodies larger than [`INLINE_BODY_CAP`] (16 KB)
//! spill to rotating temporary segment files so the 256 MB in-memory cap keeps
//! flow metadata and small payloads resident.

mod color;
mod facets;
mod filter;
mod filter_terms;
mod spill;
mod store_import;
mod store_read;
mod store_sync;
mod store_write;

#[cfg(test)]
mod tests_facets;
#[cfg(test)]
mod tests_filter;
#[cfg(test)]
mod tests_session;
#[cfg(test)]
mod tests_spill;

use rustc_hash::FxHashMap;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, SystemTime};

pub use color::FlowColor;
pub use facets::{
    FacetEntry, FacetKind, FilteredStats, SessionFacets, classify_client_facet_kind,
    extract_client_app_facet, format_client_label, infer_client_os_hint, is_bare_loopback_ip,
    is_mobile_user_agent, relay_label, relay_short, strip_subprocess_suffix,
};
pub use filter::FilterPlan;
pub use filter_terms::{combine_filters, normalize_filter_pipes, split_filter_words};
pub use spill::{
    BODY_CAP, BodyReadPlan, DeferredFlowHydration, FinishSpill, INLINE_BODY_CAP, MAX_BODY_CAP,
    MAX_CONFIGURABLE_BODY_MB, SESSION_CAP, SPILL_MAX_SEGMENTS, SPILL_SEGMENT_CAP,
    SPILL_SEGMENT_TTL, SpillIo, SpillRef, SpillWrite, body_cap_mb, clamp_body_cap,
};
pub use store_sync::{CachedFlowDetail, CachedFlowView, RelayDraft};
pub use store_write::trim_memory;

use spill::SpillStore;
use store_write::is_strictly_ascending_flows;

/// Pinned flows skip eviction. The cap keeps a pinned set from growing without a bound.
pub const PIN_CAP: usize = 32;
/// Same line as the warning color on a row: elapsed time from start to finish.
pub const SLOW_AFTER: Duration = Duration::from_secs(1);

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
pub struct LazyConnInfo(pub(in crate::session) Option<Box<ConnInfo>>);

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
pub(in crate::session) struct FlowCold {
    pub(in crate::session) request_expired: Option<usize>,
    pub(in crate::session) response_expired: Option<usize>,
    pub(in crate::session) request_encoding_error: Option<String>,
    pub(in crate::session) response_encoding_error: Option<String>,
    pub(in crate::session) response_trailers: Vec<(String, String)>,
    pub(in crate::session) color: Option<String>,
    pub(in crate::session) relay_source: Option<String>,
    pub(in crate::session) relay_remote_id: Option<u64>,
    pub(in crate::session) cached_server_rev: u64,
    pub(in crate::session) cached_detail_rev: Option<u64>,
    pub(in crate::session) cached_view: bool,
    pub(in crate::session) cached_grpc_status: Option<i32>,
    pub(in crate::session) cached_is_grpc: bool,
}

impl FlowCold {
    fn is_default(&self) -> bool {
        self.request_expired.is_none()
            && self.response_expired.is_none()
            && self.request_encoding_error.is_none()
            && self.response_encoding_error.is_none()
            && self.response_trailers.is_empty()
            && self.color.is_none()
            && self.relay_source.is_none()
            && self.relay_remote_id.is_none()
            && self.cached_server_rev == 0
            && self.cached_detail_rev.is_none()
            && !self.cached_view
            && self.cached_grpc_status.is_none()
            && !self.cached_is_grpc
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
    pub(in crate::session) cold: Option<Box<FlowCold>>,
    pub(in crate::session) accounted: usize,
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

    pub fn response_trailers(&self) -> &[(String, String)] {
        self.cold
            .as_deref()
            .map_or(&[], |c| c.response_trailers.as_slice())
    }

    pub fn set_response_trailers(&mut self, trailers: Vec<(String, String)>) {
        if trailers.is_empty() && self.cold.is_none() {
            return;
        }
        let cold = self.cold.get_or_insert_with(Box::default);
        cold.response_trailers = trailers;
        self.collapse_cold_if_default();
    }

    pub fn color(&self) -> Option<&str> {
        self.cold.as_deref().and_then(|c| c.color.as_deref())
    }

    pub fn flow_color(&self) -> Option<FlowColor> {
        self.color().and_then(FlowColor::parse)
    }

    pub fn set_color(&mut self, value: Option<String>) {
        let clean = value
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| {
                FlowColor::parse(&s)
                    .map(|c| c.as_str().to_string())
                    .unwrap_or(s)
            });
        self.set_cold_option(clean, |c| &mut c.color);
    }

    pub fn set_flow_color(&mut self, color: Option<FlowColor>) {
        self.set_color(color.map(|c| c.as_str().to_string()));
    }

    pub fn cached_grpc_status(&self) -> Option<i32> {
        self.cold.as_deref().and_then(|c| c.cached_grpc_status)
    }

    pub(in crate::session) fn set_cached_grpc_status(&mut self, status: Option<i32>) {
        self.set_cold_option(status, |c| &mut c.cached_grpc_status);
    }

    pub fn cached_is_grpc(&self) -> bool {
        self.cold.as_deref().is_some_and(|c| c.cached_is_grpc)
    }

    pub(in crate::session) fn set_cached_is_grpc(&mut self, is_grpc: bool) {
        if !is_grpc && self.cold.is_none() {
            return;
        }
        let cold = self.cold.get_or_insert_with(Box::default);
        cold.cached_is_grpc = is_grpc;
        self.collapse_cold_if_default();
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

    pub(in crate::session) fn is_cached_view(&self) -> bool {
        self.cold.as_deref().is_some_and(|c| c.cached_view)
    }

    pub(in crate::session) fn cached_server_rev(&self) -> u64 {
        self.cold.as_deref().map_or(0, |c| c.cached_server_rev)
    }

    pub(in crate::session) fn set_cached_server_rev(&mut self, rev: u64) {
        if rev == 0 && self.cold.is_none() {
            return;
        }
        let cold = self.cold.get_or_insert_with(Box::default);
        cold.cached_server_rev = rev;
        self.collapse_cold_if_default();
    }

    pub(in crate::session) fn cached_detail_rev(&self) -> Option<u64> {
        self.cold.as_deref().and_then(|c| c.cached_detail_rev)
    }

    pub(in crate::session) fn set_cached_detail_rev(&mut self, rev: Option<u64>) {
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

#[derive(Debug, Clone)]
pub struct FlowDraft {
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub request_headers: Vec<(String, String)>,
}

/// How long cleared flows remain recoverable in the temporary undo slot.
pub const CLEAR_UNDO_TTL: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(in crate::session) struct ClearUndoSnapshot {
    pub(in crate::session) flows: VecDeque<Flow>,
    pub(in crate::session) dropped: u64,
    pub(in crate::session) cached_total: Option<usize>,
    pub(in crate::session) expires_at: SystemTime,
}

#[derive(Debug)]
pub struct Session {
    pub(in crate::session) flows: VecDeque<Flow>,
    pub(in crate::session) ids_unsorted: bool,
    pub(in crate::session) id_index: FxHashMap<u64, usize>,
    pub(in crate::session) prefix_epoch: u64,
    pub(in crate::session) session_epoch: u64,
    pub(in crate::session) marker_count: usize,
    pub(in crate::session) spill: SpillStore,
    pub(in crate::session) bytes: usize,
    pub(in crate::session) dropped: u64,
    pub(in crate::session) next_id: u64,
    pub(in crate::session) next_rev: u64,
    pub(in crate::session) cached_total: Option<usize>,
    pub(in crate::session) clear_undo: Option<ClearUndoSnapshot>,
    pub(in crate::session) body_cap: usize,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            flows: VecDeque::new(),
            ids_unsorted: false,
            id_index: FxHashMap::default(),
            prefix_epoch: 0,
            session_epoch: 1,
            marker_count: 0,
            spill: SpillStore::default(),
            bytes: 0,
            dropped: 0,
            next_id: 0,
            next_rev: 0,
            cached_total: None,
            clear_undo: None,
            body_cap: BODY_CAP,
        }
    }
}

impl Session {
    pub(in crate::session) const TAIL_MUTATION_WINDOW: usize = 8;

    pub fn body_cap(&self) -> usize {
        self.body_cap
    }

    pub fn set_body_cap(&mut self, cap: usize) {
        self.body_cap = clamp_body_cap(cap);
    }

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

    pub fn session_epoch(&self) -> u64 {
        self.session_epoch
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn cached_len(&self) -> usize {
        self.flows.len()
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn first_flow_id(&self) -> Option<u64> {
        self.flows.front().map(|f| f.id)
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
    pub(in crate::session) fn index_of(&self, id: u64) -> Option<usize> {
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

    pub(in crate::session) fn ensure_id_index_if_unsorted(&mut self) {
        if self.ids_unsorted && self.id_index.len() != self.flows.len() {
            self.id_index.clear();
            self.id_index.reserve(self.flows.len());
            for (idx, flow) in self.flows.iter().enumerate() {
                self.id_index.insert(flow.id, idx);
            }
        }
    }

    pub(in crate::session) fn get_mut_touch(&mut self, id: u64) -> Option<&mut Flow> {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(id)?;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        Some(&mut self.flows[idx])
    }

    pub(in crate::session) fn push_flow(&mut self, flow: Flow) {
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

    pub(in crate::session) fn recompute_bookkeeping(&mut self) {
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

    /// Drops the given flow IDs from the session without touching any external store.
    pub fn remove_ids(&mut self, ids: &[u64]) {
        self.drop_ids(ids);
    }

    pub(in crate::session) fn drop_ids(&mut self, ids: &[u64]) {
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

    pub(in crate::session) fn evict(&mut self, keep: u64) {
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

pub(in crate::session) fn headers_size(headers: &[(String, String)]) -> usize {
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
pub(in crate::session) fn contains_bytes_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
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
