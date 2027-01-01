//! HTTP proxy: CONNECT with protocol following, and plain HTTP.
//!
//! The origin is contacted directly, never through the system proxy. A side
//! copy of each body is decompressed and capped; forwarding does not wait
//! for the UI.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, Method, Request, Response, StatusCode, Uri, Version};
use http_body::Body;
use http_body::Frame;
use http_body_util::BodyExt;
#[cfg(test)]
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::upgrade::Upgraded;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::RootCertStore;
use rustls::client::ClientConfig;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::allow_hosts::AllowHostRules;
use crate::bypass::BypassRules;
use crate::ca::Ca;
use crate::client_hello::{ReadHello, read_client_hello_with_timeout};
use crate::decompress::Decoder;
use crate::rules::{self, Action, Rule};
use crate::session::{
    Direction, FlowDraft, Protocol, Session, TUNNEL_NOTICE_BYPASS, TUNNEL_NOTICE_NOT_TLS,
    TUNNEL_NOTICE_SERVER_FIRST, TUNNEL_SAMPLE_CAP,
};
use crate::ws::{self, FrameFeed};

pub const IO_TIMEOUT: Duration = Duration::from_secs(20);
/// Drop a cached origin HTTP/2 connection before a typical server idle timeout.
#[cfg(test)]
const H2_IDLE: Duration = Duration::from_secs(45);
const H2_POOL_CAP: usize = 128;
const HTTP1_POOL_CAP: usize = 128;
const MAX_BUFFERED_REQUEST_BODY: usize = 64 * 1024 * 1024;
/// Default memory-pressure threshold for mobile NetworkExtension (35 MB).
#[allow(dead_code)]
pub const MOBILE_MEMORY_PRESSURE_THRESHOLD_BYTES: usize = 35 * 1024 * 1024;
/// Default upstream connection pool cap for mobile NetworkExtension.
#[allow(dead_code)]
pub const MOBILE_POOL_CAP: usize = 16;
/// Default buffered request body limit for mobile NetworkExtension (1 MB).
#[allow(dead_code)]
pub const MOBILE_MAX_BUFFERED_REQUEST_BODY: usize = 1024 * 1024;
/// Tunnel notice attached when memory pressure triggers passthrough degradation.
pub const TUNNEL_NOTICE_MEMORY_PRESSURE: &str = "内存压力降级，已改为隧道";
/// List refreshes follow `generation`. Streaming body chunks bump it at most this often.
const BODY_UI_TOUCH: Duration = Duration::from_millis(100);

/// Execution environment profile governing proxy memory and connection-pool budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    #[default]
    Desktop,
    #[allow(dead_code)]
    MobileExtension,
}

/// Configurable resource limits applied by [`Hub`] and proxy forwarding paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyLimits {
    pub profile: RuntimeProfile,
    pub session_cap: usize,
    pub max_buffered_request_body: usize,
    pub h2_pool_cap: usize,
    pub http1_pool_cap: usize,
    pub body_cap: usize,
    pub memory_pressure_threshold_bytes: Option<usize>,
}

impl Default for ProxyLimits {
    fn default() -> Self {
        Self::desktop()
    }
}

impl ProxyLimits {
    /// Returns exact desktop defaults preserving existing `SESSION_CAP` and pool behavior.
    pub const fn desktop() -> Self {
        Self {
            profile: RuntimeProfile::Desktop,
            session_cap: crate::session::SESSION_CAP,
            max_buffered_request_body: MAX_BUFFERED_REQUEST_BODY,
            h2_pool_cap: H2_POOL_CAP,
            http1_pool_cap: HTTP1_POOL_CAP,
            body_cap: crate::session::BODY_CAP,
            memory_pressure_threshold_bytes: None,
        }
    }

    /// Returns low-memory limits tuned for iOS/Android VPN extensions (< 50 MB Jetsam ceiling).
    #[allow(dead_code)]
    pub const fn mobile_extension() -> Self {
        Self {
            profile: RuntimeProfile::MobileExtension,
            session_cap: 0,
            max_buffered_request_body: MOBILE_MAX_BUFFERED_REQUEST_BODY,
            h2_pool_cap: MOBILE_POOL_CAP,
            http1_pool_cap: MOBILE_POOL_CAP,
            body_cap: crate::session::BODY_CAP,
            memory_pressure_threshold_bytes: Some(MOBILE_MEMORY_PRESSURE_THRESHOLD_BYTES),
        }
    }

    /// Returns default limits for the given [`RuntimeProfile`].
    #[allow(dead_code)]
    pub const fn for_profile(profile: RuntimeProfile) -> Self {
        match profile {
            RuntimeProfile::Desktop => Self::desktop(),
            RuntimeProfile::MobileExtension => Self::mobile_extension(),
        }
    }

    /// Effective per-direction request buffering cap before streaming through.
    pub const fn effective_request_buffer_cap(&self) -> usize {
        if self.body_cap < self.max_buffered_request_body {
            self.body_cap
        } else {
            self.max_buffered_request_body
        }
    }
}

/// Optional callback returning current process resident memory in bytes (or `None` when unavailable).
#[allow(dead_code)]
pub type MemoryPressureHook = Arc<dyn Fn() -> Option<usize> + Send + Sync>;

fn body_clock_ms() -> u64 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    START
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
/// Maximum number of concurrent flows waiting in the breakpoint FIFO queue.
pub const BREAK_QUEUE_CAP: usize = 8;

tokio::task_local! {
    static CLIENT_CTX: Arc<ClientConnCtx>;
}

struct ClientConnCtx {
    label: Mutex<String>,
    opened_ids: Mutex<Vec<u64>>,
    locked: AtomicBool,
}

fn current_client_ctx() -> Option<Arc<ClientConnCtx>> {
    CLIENT_CTX.try_with(Arc::clone).ok()
}

type H2Sender = hyper::client::conn::http2::SendRequest<RecordingBody<Incoming>>;

mod flow_sink;
pub mod hooks;
mod hub;
mod hub_session;
mod hyper_forward;
mod hyper_helpers;
mod hyper_resp;
mod legacy_tls;
pub mod local_routes;
pub mod ntlm;
mod plain_http;
mod plain_http_req;
mod plain_http_resp;
mod replay;
mod reverse;
mod ring_flow_sink;
mod socks5;
mod socks5_inbound;
mod tls_diagnostics;
mod tls_lanes;
mod tls_mitm;
mod tunnel;
mod upstream_io;
mod wire;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use self::flow_sink::{FlowSink, SessionFlowSink};
pub use self::hooks::{
    LocalRouteContext, LocalRouteDispatch, ProxyHooks, RequestHookInput, RequestHookMutation,
    RequestHookOutcome, ResponseHookInput, ResponseHookMutation, SyntheticHookResponse,
    split_url_host_path,
};
pub use self::hub::{BreakDecision, BreakSide, Hub, ReplayOverride, Upstream, UpstreamKind};
use self::hub::{BreakSlot, PooledH2};
use self::hyper_forward::*;
use self::hyper_helpers::*;
use self::hyper_resp::*;
use self::local_routes::*;
pub use self::local_routes::{
    INSTALL_PAGE_STYLE, accepts_gzip, gzip_bytes, head_method, install_page_for, is_loopback_host,
    is_tls_probe_host, parse_http_url, targets_self, write_untracked,
    write_untracked_encoded_for_method,
};
pub use self::ntlm::NtlmCredentials;
use self::plain_http::*;
use self::plain_http_req::*;
use self::plain_http_resp::*;
pub use self::replay::replay_batch;
pub use self::replay::replay_once;
pub use self::reverse::ReverseCapture;
#[allow(unused_imports)]
pub use self::ring_flow_sink::RingLogFlowSink;
use self::tls_diagnostics::*;
use self::tls_lanes::*;
use self::tls_mitm::*;
use self::upstream_io::*;
pub use self::upstream_io::{verify_basic_auth, write_static_for_method};
use self::wire::*;
pub use self::wire::{
    Head, Prefixed, header_value, is_chunked, parse_head, read_capped_body,
    read_header_block_with_timeout, request_target, split_host_port,
};

fn local_app_cache() -> &'static Mutex<rustc_hash::FxHashMap<u16, (String, Instant)>> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Mutex<rustc_hash::FxHashMap<u16, (String, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(rustc_hash::FxHashMap::default()))
}

fn cached_local_app(port: u16) -> Option<String> {
    let mut guard = local_app_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((app, at)) = guard.get(&port)
        && at.elapsed() < Duration::from_secs(15)
    {
        return (!app.is_empty()).then(|| app.clone());
    }
    if guard.len() > 256 {
        guard.retain(|_, (_, at)| at.elapsed() < Duration::from_secs(15));
    }
    None
}

fn store_cached_local_app(port: u16, app: String) {
    if app.is_empty() {
        return;
    }
    let mut guard = local_app_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(port, (app, Instant::now()));
}

/// Handles an already-accepted bidirectional transport stream (e.g. from `zniff-tun`)
/// directly through zniff's TLS/HTTP MITM, bypass, allow-hosts, and tunnel pipeline
/// without an HTTP proxy `CONNECT` prelude.
pub async fn mitm_stream<S>(
    client: S,
    host: &str,
    port: u16,
    client_label: Option<&str>,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let ctx = Arc::new(ClientConnCtx {
        label: Mutex::new(client_label.unwrap_or_default().to_string()),
        opened_ids: Mutex::new(Vec::new()),
        locked: AtomicBool::new(true),
    });
    CLIENT_CTX
        .scope(ctx, tls_mitm::mitm_connect(client, host, port, hub))
        .await
}

pub async fn serve(listener: TcpListener, hub: Arc<Hub>, mut shutdown: watch::Receiver<bool>) {
    log::info!(
        "代理监听 {}",
        listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_default()
    );
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else { continue };
                let hub = hub.clone();
                tokio::spawn(async move {
                    if let Err(err) = handle_conn(socket, hub).await {
                        log::debug!("连接结束: {err:#}");
                    }
                });
            }
        }
    }
}

pub struct Capture {
    pub addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    pub fn spawn(hub: Arc<Hub>, addr: SocketAddr) -> Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (shutdown, shutdown_rx) = watch::channel(false);
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            runtime.block_on(async move {
                let listener = match TcpListener::bind(addr).await {
                    Ok(listener) => listener,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        return;
                    }
                };
                let addr = match listener.local_addr() {
                    Ok(addr) => addr,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        return;
                    }
                };
                let _ = tx.send(Ok(addr));
                serve(listener, hub, shutdown_rx).await;
            });
        });
        let addr = rx.recv().context("代理线程没有回报端口")??;
        Ok(Self {
            addr,
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Binds on the caller's runtime and returns the listener. Tests and the
/// capture thread use this directly.
pub async fn listen() -> Result<TcpListener> {
    Ok(TcpListener::bind("127.0.0.1:0").await?)
}

pub fn spawn_test_serve(listener: TcpListener, hub: Arc<Hub>) {
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let hub = Arc::clone(&hub);
            tokio::spawn(async move {
                let _ = handle_conn(socket, hub).await;
            });
        }
    });
}

fn sanitize_source_app(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(128)
        .collect::<String>()
        .trim()
        .to_string()
}

async fn handle_conn(socket: TcpStream, hub: Arc<Hub>) -> Result<()> {
    with_client_ctx(socket, &hub, handle_conn_inner).await
}

pub(super) async fn with_client_ctx<F, Fut>(socket: TcpStream, hub: &Arc<Hub>, f: F) -> Result<()>
where
    F: FnOnce(TcpStream, Arc<Hub>) -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    let peer = socket.peer_addr().ok();
    let base_ip = peer
        .map(|addr| addr.ip().to_canonical().to_string())
        .unwrap_or_default();
    let mut initial_label = base_ip.clone();
    let mut lookup_port = None;
    let has_hooks = hub.hooks().is_some();
    if has_hooks
        && let Some(addr) = peer
        && addr.ip().is_loopback()
    {
        if let Some(app) = cached_local_app(addr.port()) {
            initial_label = format!("{base_ip} ({app})");
        } else {
            lookup_port = Some(addr.port());
            // Hold off on populating bare loopback IP while async process lookup is in flight
            // so the Apps sidebar does not flash a transient `127.0.0.1` row on every request.
            if !crate::is_test_isolation() {
                initial_label.clear();
            }
        }
    }
    let ctx = Arc::new(ClientConnCtx {
        label: Mutex::new(initial_label),
        opened_ids: Mutex::new(Vec::new()),
        locked: AtomicBool::new(false),
    });
    if !crate::is_test_isolation()
        && let Some(port) = lookup_port
        && let Some(hooks) = hub.hooks()
    {
        let ctx_bg = Arc::clone(&ctx);
        let hub_bg = Arc::clone(hub);
        let ip_bg = base_ip;
        tokio::task::spawn_blocking(move || {
            let resolved = match hooks.resolve_local_process(port) {
                Some(app) => {
                    store_cached_local_app(port, app.clone());
                    format!("{ip_bg} ({app})")
                }
                None => ip_bg,
            };
            if ctx_bg.locked.load(Ordering::Acquire) {
                return;
            }
            *ctx_bg.label.lock().unwrap_or_else(|e| e.into_inner()) = resolved.clone();
            let ids = ctx_bg
                .opened_ids
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if !ids.is_empty() {
                hub_bg.set_client_ip_batch(&ids, &resolved);
            }
        });
    } else {
        let _ = lookup_port;
    }
    CLIENT_CTX.scope(ctx, f(socket, Arc::clone(hub))).await
}

async fn handle_conn_inner(mut socket: TcpStream, hub: Arc<Hub>) -> Result<()> {
    socket.set_nodelay(true).ok();
    let mut first = [0_u8; 1];
    let n = timeout(hub.connect_timeout(), socket.read(&mut first))
        .await
        .context("读请求头超时")??;
    if n == 0 {
        anyhow::bail!("连接在请求头结束前关闭");
    }
    if first[0] == 0x05 {
        return socks5_inbound::handle_socks5_inbound(socket, hub).await;
    }
    let local_addr = socket.local_addr().ok();
    let peer_addr = socket.peer_addr().ok();
    let (head_bytes, mut rest) = read_header_block_prefixed_with_timeout(
        &mut socket,
        vec![first[0]],
        Some(hub.connect_timeout()),
    )
    .await?;
    let head = parse_head(&head_bytes)?;
    let mut parts = head.start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let self_target = targets_self(local_addr, &head, &method, &target);
    if let Some(hooks) = hub.hooks() {
        match hooks
            .handle_local_route(
                &hub,
                socket,
                rest,
                LocalRouteContext {
                    method: &method,
                    target: &target,
                    self_target,
                    local_addr,
                    start: &head.start,
                    headers: &head.headers,
                },
            )
            .await
        {
            LocalRouteDispatch::Handled(result) => return result,
            LocalRouteDispatch::Pass(s, r) => {
                socket = s;
                rest = r;
            }
        }
    }
    match local_route_for(&method, &target, self_target) {
        Some(LocalRoute::Cert) => return serve_ca_cert(&mut socket, &hub, &head).await,
        Some(LocalRoute::Install) => return serve_install_page(&mut socket, &hub, &head).await,
        Some(LocalRoute::Pac) => return serve_pac(&mut socket, local_addr, &hub, &head).await,
        Some(LocalRoute::Favicon) => {
            return write_untracked(&mut socket, 204, "No Content", "image/x-icon", b"").await;
        }
        None if self_target => {
            return write_untracked_encoded_for_method(
                &mut socket,
                404,
                "Not Found",
                "text/plain; charset=utf-8",
                None,
                b"Not Found",
                method.eq_ignore_ascii_case("HEAD"),
            )
            .await;
        }
        None => {}
    }
    if !hub.proxy_auth_ok(&head.headers) {
        return write_proxy_auth_required(&mut socket, method.eq_ignore_ascii_case("HEAD")).await;
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(&target, 443)?;
        if !is_tls_probe_host(&host) && !hub.host_allowed(&host) {
            hub.record_allow_denied(&host);
            return write_host_not_allowed(&mut socket, &host, false).await;
        }
        if let Some(peer) = peer_addr
            && peer.ip().is_loopback()
            && let Some(raw_app) = header_value(&head.headers, "x-zniff-source-app")
        {
            let app = sanitize_source_app(&raw_app);
            if !app.is_empty()
                && let Some(ctx) = current_client_ctx()
            {
                let base_ip = peer.ip().to_canonical().to_string();
                let resolved = format!("{base_ip} ({app})");
                ctx.locked.store(true, Ordering::Release);
                *ctx.label.lock().unwrap_or_else(|e| e.into_inner()) = resolved;
            }
        }
        socket
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        let reader = Prefixed {
            prefix: rest,
            pos: 0,
            inner: socket,
        };
        mitm_connect(reader, &host, port, hub).await
    } else {
        let mut reader = Prefixed {
            prefix: rest,
            pos: 0,
            inner: socket,
        };
        plain_http(&mut reader, &head, hub).await
    }
}
