//! FlowSink abstraction and Hub constructors decoupled from in-memory Session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use anyhow::Result;
use rustls::RootCertStore;
use tokio::sync::watch;

use super::hub::HubConfigSnap;
use super::{Hub, MemoryPressureHook, ProxyLimits, legacy_tls};
use crate::ca::Ca;
use crate::session::{ConnInfo, Direction, FlowDraft, Protocol, RuleHit, Session};

/// Abstract sink receiving proxy flow lifecycle, metadata, and body events.
#[allow(dead_code)]
pub trait FlowSink: Send + Sync {
    /// Opens a new flow record and returns its assigned flow ID.
    fn open(&self, draft: FlowDraft, client_ip: Option<&str>) -> u64;

    /// Updates the resolved client IP / source app label for `id`.
    fn set_client_ip(&self, id: u64, client_ip: &str);

    /// Updates origin connection timings, server address, and TLS metadata.
    fn set_conn_info(&self, id: u64, conn_info: ConnInfo);

    /// Records HTTP response status, headers, and optional negotiated protocol.
    fn set_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    );

    /// Clears response status, headers, and body (e.g. response breakpoint drop).
    fn clear_response(&self, id: u64);

    /// Records HTTP response trailers (e.g. HTTP/2 `grpc-status` or HTTP/1.1 chunked trailers).
    fn set_response_trailers(&self, id: u64, trailers: Vec<(String, String)>);

    /// Marks `id` failed with `error`.
    fn set_error(&self, id: u64, error: &str);

    /// Sets `error` only when neither `error` nor `status` is set yet; returns true if set.
    fn set_error_if_unset(&self, id: u64, error: &str) -> bool;

    /// Attaches an informational tunnel notice without marking `id` finished.
    fn set_tunnel_notice(&self, id: u64, notice: &str);

    /// Records wire byte counts, decoded payload slice, and optional decode error.
    fn record_chunk(
        &self,
        id: u64,
        direction: Direction,
        wire: u64,
        decoded: &[u8],
        encoding_error: Option<&str>,
    );

    /// Marks `direction` body truncated when upstream decoding stopped at the active cap.
    fn mark_body_truncated(&self, _id: u64, _direction: Direction) {}

    /// Records raw tunnel wire bytes and an optional bounded payload sample.
    fn record_tunnel_chunk(&self, id: u64, direction: Direction, data: &[u8], sample_cap: usize);

    /// Marks `id` finished, recording completion timestamp and flushing buffered spill.
    fn mark_finished(&self, id: u64);

    /// Updates protocol (e.g. WebSocket upgrade or HTTP/2).
    fn set_protocol(&self, id: u64, protocol: Protocol);

    /// Updates request HTTP method.
    fn set_method(&self, id: u64, method: &str) -> bool;

    /// Updates target host, path, and URL (e.g. map-remote / query rewrite).
    fn retarget(&self, id: u64, host: &str, path: &str, url: &str);

    /// Replaces request headers and optionally replaces the request body (`None` keeps existing body).
    fn replace_request(&self, id: u64, headers: Vec<(String, String)>, body: Option<Vec<u8>>);

    /// Replaces response status/headers and optionally replaces the response body (`None` keeps existing body).
    fn replace_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    );

    /// Appends one WebSocket or SSE message frame.
    fn add_message(&self, id: u64, direction: Direction, kind: &str, text: &str);

    /// Sets attributed rule hits on `id`.
    fn set_rule_hits(&self, id: u64, hit: &str, details: &[RuleHit]);

    /// Appends one attributed rule hit if not already present.
    fn append_rule_hit(&self, id: u64, hit: &RuleHit);

    /// Sets user/system comment on `id`.
    fn set_comment(&self, id: u64, comment: &str) -> bool;

    /// Appends a diagnostic note to `id`'s comment if not already present.
    fn append_comment(&self, id: u64, note: &str) -> bool;

    /// Pins or unpins `id`.
    fn set_pinned(&self, id: u64, pinned: bool) -> bool;

    /// Sets or clears highlight color tag on `id`.
    fn set_color(&self, _id: u64, _color: Option<&str>) -> bool {
        false
    }

    /// Returns true when `id` has recorded non-zero request wire bytes.
    fn has_request_bytes(&self, id: u64) -> bool;

    /// Returns inline request body bytes when retained in memory by this sink.
    fn request_body_snapshot(&self, id: u64) -> Option<Vec<u8>>;

    /// Clears captured flows (for ring logs, advances epoch and removes old segments).
    fn clear(&self);

    /// Updates per-direction body capture cap (`1 MB..=16 MB`) when supported by the sink.
    fn set_body_cap(&self, _cap: usize) {}
}

/// Desktop [`FlowSink`] backed by an in-memory [`Session`] and spill store.
pub struct SessionFlowSink {
    session: Arc<Mutex<Session>>,
    body_cap: AtomicUsize,
}

impl SessionFlowSink {
    /// Wraps `session` as a [`FlowSink`] enforcing `body_cap` per direction.
    pub fn new(session: Arc<Mutex<Session>>, body_cap: usize) -> Self {
        Self {
            session,
            body_cap: AtomicUsize::new(body_cap),
        }
    }

    #[allow(dead_code)]
    pub fn session(&self) -> &Arc<Mutex<Session>> {
        &self.session
    }
}

impl FlowSink for SessionFlowSink {
    fn open(&self, draft: FlowDraft, client_ip: Option<&str>) -> u64 {
        session_open(&self.session, draft, client_ip)
    }

    fn set_client_ip(&self, id: u64, client_ip: &str) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_client_ip(id, client_ip);
    }

    fn set_conn_info(&self, id: u64, conn_info: ConnInfo) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_conn_info(id, conn_info);
    }

    fn set_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    ) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_response(id, status, headers, protocol);
    }

    fn clear_response(&self, id: u64) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_response(id);
    }

    fn set_response_trailers(&self, id: u64, trailers: Vec<(String, String)>) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_response_trailers(id, trailers);
    }

    fn set_error(&self, id: u64, error: &str) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_error(id, error);
    }

    fn set_error_if_unset(&self, id: u64, error: &str) -> bool {
        session_set_error_if_unset(&self.session, id, error)
    }

    fn set_tunnel_notice(&self, id: u64, notice: &str) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_tunnel_notice(id, notice);
    }

    fn record_chunk(
        &self,
        id: u64,
        direction: Direction,
        wire: u64,
        decoded: &[u8],
        encoding_error: Option<&str>,
    ) {
        session_record_chunk(
            &self.session,
            self.body_cap.load(Ordering::Acquire),
            id,
            direction,
            wire,
            decoded,
            encoding_error,
        );
    }

    fn record_tunnel_chunk(&self, id: u64, direction: Direction, data: &[u8], sample_cap: usize) {
        session_record_tunnel_chunk(
            &self.session,
            self.body_cap.load(Ordering::Acquire),
            id,
            direction,
            data,
            sample_cap,
        );
    }

    fn set_body_cap(&self, cap: usize) {
        let clamped = crate::session::clamp_body_cap(cap);
        self.body_cap.store(clamped, Ordering::Release);
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_body_cap(clamped);
    }

    fn mark_body_truncated(&self, id: u64, direction: Direction) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_body_truncated(id, direction);
    }

    fn mark_finished(&self, id: u64) {
        session_mark_finished(&self.session, id);
    }

    fn set_protocol(&self, id: u64, protocol: Protocol) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_protocol(id, protocol);
    }

    fn set_method(&self, id: u64, method: &str) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_method(id, method)
    }

    fn retarget(&self, id: u64, host: &str, path: &str, url: &str) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retarget(id, host.to_string(), path.to_string(), url.to_string());
    }

    fn replace_request(&self, id: u64, headers: Vec<(String, String)>, body: Option<Vec<u8>>) {
        session_replace_request(&self.session, id, headers, body);
    }

    fn replace_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) {
        session_replace_response(&self.session, id, status, headers, body);
    }

    fn add_message(&self, id: u64, direction: Direction, kind: &str, text: &str) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_message(id, direction, kind, text);
    }

    fn set_rule_hits(&self, id: u64, hit: &str, details: &[RuleHit]) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_rule_hit_details(id, hit, details.to_vec());
    }

    fn append_rule_hit(&self, id: u64, hit: &RuleHit) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .append_rule_hit(id, hit.clone());
    }

    fn set_comment(&self, id: u64, comment: &str) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_comment(id, comment)
    }

    fn append_comment(&self, id: u64, note: &str) -> bool {
        session_append_comment(&self.session, id, note)
    }

    fn set_pinned(&self, id: u64, pinned: bool) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_pinned(id, pinned)
    }

    fn set_color(&self, id: u64, color: Option<&str>) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_color(id, color.map(str::to_string))
    }

    fn has_request_bytes(&self, id: u64) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|flow| flow.request_bytes > 0)
    }

    fn request_body_snapshot(&self, id: u64) -> Option<Vec<u8>> {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|flow| flow.request_body.clone())
    }

    fn clear(&self) {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

impl FlowSink for Mutex<Session> {
    fn open(&self, draft: FlowDraft, client_ip: Option<&str>) -> u64 {
        session_open(self, draft, client_ip)
    }

    fn set_client_ip(&self, id: u64, client_ip: &str) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_client_ip(id, client_ip);
    }

    fn set_conn_info(&self, id: u64, conn_info: ConnInfo) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_conn_info(id, conn_info);
    }

    fn set_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    ) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_response(id, status, headers, protocol);
    }

    fn clear_response(&self, id: u64) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_response(id);
    }

    fn set_response_trailers(&self, id: u64, trailers: Vec<(String, String)>) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_response_trailers(id, trailers);
    }

    fn set_error(&self, id: u64, error: &str) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_error(id, error);
    }

    fn set_error_if_unset(&self, id: u64, error: &str) -> bool {
        session_set_error_if_unset(self, id, error)
    }

    fn set_tunnel_notice(&self, id: u64, notice: &str) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_tunnel_notice(id, notice);
    }

    fn record_chunk(
        &self,
        id: u64,
        direction: Direction,
        wire: u64,
        decoded: &[u8],
        encoding_error: Option<&str>,
    ) {
        let cap = self.lock().unwrap_or_else(|e| e.into_inner()).body_cap();
        session_record_chunk(self, cap, id, direction, wire, decoded, encoding_error);
    }

    fn record_tunnel_chunk(&self, id: u64, direction: Direction, data: &[u8], sample_cap: usize) {
        let cap = self.lock().unwrap_or_else(|e| e.into_inner()).body_cap();
        session_record_tunnel_chunk(self, cap, id, direction, data, sample_cap);
    }

    fn set_body_cap(&self, cap: usize) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_body_cap(cap);
    }

    fn mark_body_truncated(&self, id: u64, direction: Direction) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_body_truncated(id, direction);
    }

    fn mark_finished(&self, id: u64) {
        session_mark_finished(self, id);
    }

    fn set_protocol(&self, id: u64, protocol: Protocol) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_protocol(id, protocol);
    }

    fn set_method(&self, id: u64, method: &str) -> bool {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_method(id, method)
    }

    fn retarget(&self, id: u64, host: &str, path: &str, url: &str) {
        self.lock().unwrap_or_else(|e| e.into_inner()).retarget(
            id,
            host.to_string(),
            path.to_string(),
            url.to_string(),
        );
    }

    fn replace_request(&self, id: u64, headers: Vec<(String, String)>, body: Option<Vec<u8>>) {
        session_replace_request(self, id, headers, body);
    }

    fn replace_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) {
        session_replace_response(self, id, status, headers, body);
    }

    fn add_message(&self, id: u64, direction: Direction, kind: &str, text: &str) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .add_message(id, direction, kind, text);
    }

    fn set_rule_hits(&self, id: u64, hit: &str, details: &[RuleHit]) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_rule_hit_details(id, hit, details.to_vec());
    }

    fn append_rule_hit(&self, id: u64, hit: &RuleHit) {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .append_rule_hit(id, hit.clone());
    }

    fn set_comment(&self, id: u64, comment: &str) -> bool {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_comment(id, comment)
    }

    fn append_comment(&self, id: u64, note: &str) -> bool {
        session_append_comment(self, id, note)
    }

    fn set_pinned(&self, id: u64, pinned: bool) -> bool {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_pinned(id, pinned)
    }

    fn set_color(&self, id: u64, color: Option<&str>) -> bool {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_color(id, color.map(str::to_string))
    }

    fn has_request_bytes(&self, id: u64) -> bool {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|flow| flow.request_bytes > 0)
    }

    fn request_body_snapshot(&self, id: u64) -> Option<Vec<u8>> {
        self.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|flow| flow.request_body.clone())
    }

    fn clear(&self) {
        self.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

fn session_open(session: &Mutex<Session>, draft: FlowDraft, client_ip: Option<&str>) -> u64 {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    let id = guard.open(draft);
    if let Some(ip) = client_ip
        && !ip.is_empty()
    {
        guard.set_client_ip(id, ip);
    }
    id
}

fn session_set_error_if_unset(session: &Mutex<Session>, id: u64, error: &str) -> bool {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    let unset = guard
        .get(id)
        .is_some_and(|flow| flow.error.is_none() && flow.status.is_none());
    if unset {
        guard.set_error(id, error);
    }
    unset
}

fn session_record_chunk(
    session: &Mutex<Session>,
    body_cap: usize,
    id: u64,
    direction: Direction,
    wire: u64,
    decoded: &[u8],
    encoding_error: Option<&str>,
) {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    if wire > 0 {
        guard.add_transfer(id, direction, wire);
    }
    if !decoded.is_empty() {
        guard.append_body_capped(id, direction, decoded, body_cap);
    }
    if let Some(error) = encoding_error {
        guard.set_encoding_error(id, direction, error);
    }
}

fn session_record_tunnel_chunk(
    session: &Mutex<Session>,
    body_cap: usize,
    id: u64,
    direction: Direction,
    data: &[u8],
    sample_cap: usize,
) {
    let cap = sample_cap.min(body_cap);
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    guard.add_transfer(id, direction, data.len() as u64);
    if cap > 0 {
        guard.append_body_capped(id, direction, data, cap);
    }
}

fn session_mark_finished(session: &Mutex<Session>, id: u64) {
    let flushed = {
        let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
        guard.begin_finish(id, SystemTime::now())
    }
    .flush();
    if !flushed.is_empty() {
        session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .commit_finish(id, flushed);
    }
}

fn session_replace_request(
    session: &Mutex<Session>,
    id: u64,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
) {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    let next_body = match body {
        Some(bytes) => bytes,
        None => guard
            .get(id)
            .map(|flow| flow.request_body.clone())
            .unwrap_or_default(),
    };
    guard.replace_request(id, headers, next_body);
}

fn session_replace_response(
    session: &Mutex<Session>,
    id: u64,
    status: u16,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
) {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    let next_body = match body {
        Some(bytes) => bytes,
        None => guard
            .get(id)
            .map(|flow| flow.response_body.clone())
            .unwrap_or_default(),
    };
    guard.replace_response(id, status, headers, next_body);
}

fn session_append_comment(session: &Mutex<Session>, id: u64, note: &str) -> bool {
    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
    let Some(flow) = guard.get(id) else {
        return false;
    };
    if flow.comment.contains(note) {
        return false;
    }
    let next = if flow.comment.is_empty() {
        note.to_string()
    } else {
        format!("{} {note}", flow.comment)
    };
    guard.set_comment(id, next)
}

impl Hub {
    /// Creates a desktop [`Hub`] backed by an in-memory [`Session`] and [`ProxyLimits::desktop`].
    pub fn new(ca: Arc<Ca>) -> Result<Self> {
        let limits = ProxyLimits::desktop();
        let session = Arc::new(Mutex::new(Session::default()));
        let sink: Arc<dyn FlowSink> =
            Arc::new(SessionFlowSink::new(Arc::clone(&session), limits.body_cap));
        Self::build_with_parts(ca, limits, session, sink)
    }

    /// Creates a [`Hub`] configured with explicit [`ProxyLimits`] and [`FlowSink`].
    #[allow(dead_code)]
    pub fn with_limits_and_sink(
        ca: Arc<Ca>,
        limits: ProxyLimits,
        sink: Arc<dyn FlowSink>,
    ) -> Result<Self> {
        let session = Arc::new(Mutex::new(Session::default()));
        Self::build_with_parts(ca, limits, session, sink)
    }

    fn build_with_parts(
        ca: Arc<Ca>,
        limits: ProxyLimits,
        session: Arc<Mutex<Session>>,
        flow_sink: Arc<dyn FlowSink>,
    ) -> Result<Self> {
        crate::tls_provider::install_default_crypto_provider();
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let key_log = Arc::clone(ca.key_logger());
        let key_log_dyn: Arc<dyn rustls::KeyLog> = Arc::clone(&key_log) as Arc<dyn rustls::KeyLog>;
        let default_client_config =
            legacy_tls::build_client_config(&roots, false, Arc::clone(&key_log_dyn));
        let legacy_client_config = legacy_tls::build_client_config(&roots, true, key_log_dyn);
        let (state_tx, _) = watch::channel(0_u64);
        let cfg_init = HubConfigSnap::default();
        Ok(Self {
            session,
            flow_sink,
            limits,
            body_cap: AtomicUsize::new(limits.body_cap),
            memory_pressure: AtomicBool::new(false),
            pressure_tripped: AtomicBool::new(false),
            memory_pressure_hook: arc_swap::ArcSwapOption::from(None),
            generation: Arc::new(AtomicU64::new(1)),
            preview_rev: Arc::new(AtomicU64::new(0)),
            state_tx,
            body_touch_ms: AtomicU64::new(0),
            ca,
            roots,
            key_log,
            default_client_config,
            legacy_client_config,
            has_legacy_tls_hosts: AtomicBool::new(false),
            legacy_tls_hosts: Mutex::new(std::collections::VecDeque::new()),
            cfg_snap: arc_swap::ArcSwap::from_pointee(cfg_init.clone()),
            cfg_write: Mutex::new(cfg_init),
            rules_rev: AtomicU64::new(0),
            apply_rules: AtomicBool::new(true),
            apply_breaks: AtomicBool::new(true),
            show_tunnel_failures: AtomicBool::new(false),
            allow_hosts_strict: AtomicBool::new(false),
            allow_hosts_locked: AtomicBool::new(false),
            ssl_keylog_locked: AtomicBool::new(false),
            allow_denied: Mutex::new(crate::allow_hosts::DeniedHostStats::default()),
            pool: tokio::sync::Mutex::new(HashMap::new()),
            h2_pool: Mutex::new(HashMap::new()),
            h2_generation: AtomicU64::new(1),
            origin_epoch: AtomicU64::new(1),
            #[cfg(test)]
            refresh_h2: AtomicBool::new(false),
            break_queue: Mutex::new(std::collections::VecDeque::new()),
            ws_channels: Mutex::new(HashMap::new()),
            har_replay: Mutex::new(crate::har_replay::HarReplayCache::default()),
            hooks: arc_swap::ArcSwapOption::from(None),
        })
    }

    /// Returns the active [`ProxyLimits`] governing memory and connection pooling.
    pub fn limits(&self) -> ProxyLimits {
        let mut limits = self.limits;
        limits.body_cap = self.body_cap();
        limits
    }

    /// Returns the active per-direction body capture/rewrite cap in bytes.
    pub fn body_cap(&self) -> usize {
        self.body_cap.load(Ordering::Acquire)
    }

    /// Returns the active per-direction body capture/rewrite cap in MiB (`1..=16`).
    pub fn max_body_mb(&self) -> u8 {
        crate::session::body_cap_mb(self.body_cap()) as u8
    }

    /// Updates per-direction body capture/rewrite cap (`1 MB..=16 MB` on Desktop;
    /// pinned at `1 MB` on `MobileExtension` for iOS Jetsam safety).
    pub fn set_body_cap(&self, cap: usize) -> usize {
        if self.limits.profile == super::RuntimeProfile::MobileExtension {
            return self.limits.body_cap;
        }
        let next = crate::session::clamp_body_cap(cap);
        self.body_cap.store(next, Ordering::Release);
        self.flow_sink.set_body_cap(next);
        self.with_session(|session| session.set_body_cap(next));
        self.touch();
        next
    }

    /// Updates per-direction body cap from a MiB setting (`1..=16`).
    pub fn set_max_body_mb(&self, mb: u8) -> u8 {
        let bytes = crate::config::max_body_cap_bytes(mb);
        crate::session::body_cap_mb(self.set_body_cap(bytes)) as u8
    }

    /// Effective per-direction request buffering cap before streaming through.
    pub fn request_buffer_cap(&self) -> usize {
        self.limits().effective_request_buffer_cap()
    }

    /// Explicitly activates or clears memory-pressure passthrough degradation.
    #[allow(dead_code)]
    pub fn set_memory_pressure(&self, active: bool) {
        let prev = self.memory_pressure.swap(active, Ordering::AcqRel);
        if active && !prev {
            self.invalidate_origin_pools();
            crate::session::trim_memory();
        }
    }

    /// Installs an optional RSS bytes probe evaluated against `limits.memory_pressure_threshold_bytes`.
    #[allow(dead_code)]
    pub fn set_memory_pressure_probe(&self, probe: Option<MemoryPressureHook>) {
        self.memory_pressure_hook.store(probe.map(Arc::new));
    }

    /// Returns true when explicit memory pressure is active or RSS exceeds the configured threshold.
    pub fn is_memory_pressure_active(&self) -> bool {
        if self.memory_pressure.load(Ordering::Acquire) {
            return true;
        }
        let Some(threshold) = self.limits.memory_pressure_threshold_bytes else {
            return false;
        };
        let probe = self.memory_pressure_hook.load();
        if let Some(hook) = probe.as_deref()
            && let Some(rss) = hook()
        {
            if rss >= threshold {
                if !self.pressure_tripped.swap(true, Ordering::AcqRel) {
                    self.invalidate_origin_pools();
                    crate::session::trim_memory();
                }
                return true;
            }
            self.pressure_tripped.store(false, Ordering::Release);
        }
        false
    }
}
