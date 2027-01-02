//! Operator console for a headless zniff, including the Docker image.
//!
//! The browser talks only to this HTTP server. The capture proxy is a second
//! socket (`listen_port`, default 8877) and is bound only after the console
//! starts capture. This server never accepts CONNECT and never forwards.

use std::io::{ErrorKind, Result};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use self::http::{encode, header, read_header_buffered, redirect, text, wait_shutdown};
use self::routes::route;
use crate::proxy::{Capture, Hub, HubDesktopExt};

mod cli;
mod http;
mod hub_ops;
mod routes;
mod state_export;
mod static_assets;

#[allow(unused_imports)]
pub use self::cli::{RelayListen, WebSettings, cli_settings, run_cli};

#[cfg(test)]
mod tests;

pub(in crate::web) const WEB_DEFAULT_PORT: u16 = 8080;
const HEADER_CAP: usize = 16 * 1024;
pub(in crate::web) const BODY_CAP: usize = 8 * 1024;
/// Rules, HAR, and replay bodies. The small cap still applies to capture and clear.
pub(in crate::web) const HUB_BODY_CAP: usize = 1024 * 1024;
pub(in crate::web) const LIST_CAP: usize = 2000;
pub(in crate::web) const PREVIEW_CAP: usize = 256 * 1024;
pub(in crate::web) const MAX_STATE_WAIT_MS: u64 = 8_000;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(15);
pub(in crate::web) const LAN_CACHE_TTL: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
pub(in crate::web) const SYSTEM_WEB_ROOT: &str = "/usr/share/zniff/web";
/// Default relay port for `zniff --web --relay`.
pub const RELAY_DEFAULT_PORT: u16 = 8879;
/// Console credential when `--web-auth` is absent.
pub const WEB_AUTH_ENV: &str = "ZNIFF_WEB_AUTH";
/// URL path prefix for `zniff --web`.
pub const WEB_PREFIX_ENV: &str = "ZNIFF_WEB_PREFIX";
/// Wait before answering a console request with a missing or wrong credential.
const AUTH_DENY_DELAY: Duration = Duration::from_millis(300);

pub struct WebServer {
    addr: SocketAddr,
    shutdown: tokio::sync::watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WebServer {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(
        web_bind: SocketAddr,
        hub: Arc<Hub>,
        capture_ip: IpAddr,
        capture_port: u16,
    ) -> Result<Self> {
        Self::start_with(web_bind, hub, capture_ip, capture_port, None)
    }

    #[cfg(test)]
    pub(crate) fn start_with_web_auth(
        web_bind: SocketAddr,
        hub: Arc<Hub>,
        capture_ip: IpAddr,
        capture_port: u16,
        web_auth: String,
    ) -> Result<Self> {
        Self::start_with_prefs(
            web_bind,
            hub,
            capture_ip,
            capture_port,
            None,
            WebPrefs {
                web_auth,
                ..WebPrefs::default()
            },
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::web) fn start_with(
        web_bind: SocketAddr,
        hub: Arc<Hub>,
        capture_ip: IpAddr,
        capture_port: u16,
        web_root: Option<PathBuf>,
    ) -> Result<Self> {
        Self::start_with_prefs(
            web_bind,
            hub,
            capture_ip,
            capture_port,
            web_root,
            WebPrefs::default(),
        )
    }

    pub(in crate::web) fn start_with_prefs(
        web_bind: SocketAddr,
        hub: Arc<Hub>,
        capture_ip: IpAddr,
        capture_port: u16,
        web_root: Option<PathBuf>,
        prefs: WebPrefs,
    ) -> Result<Self> {
        Self::start_with_runtime(
            web_bind,
            hub,
            capture_ip,
            capture_port,
            web_root,
            prefs,
            None,
        )
    }

    pub(in crate::web) fn start_with_runtime(
        web_bind: SocketAddr,
        hub: Arc<Hub>,
        capture_ip: IpAddr,
        capture_port: u16,
        web_root: Option<PathBuf>,
        prefs: WebPrefs,
        initial_reverse: Option<crate::web_reverse_api::ReverseSlotState>,
    ) -> Result<Self> {
        if capture_port == 0 {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                "capture port is 0",
            ));
        }
        let listener = std::net::TcpListener::bind(web_bind)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let web_root = web_root.and_then(|root| root.canonicalize().ok());
        let (shutdown, mut shutdown_rx) = tokio::sync::watch::channel(false);
        let thread = std::thread::Builder::new()
            .name("zniff-web".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        log::error!("web runtime: {err}");
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(listener) => listener,
                        Err(err) => {
                            log::error!("web listen: {err}");
                            return;
                        }
                    };
                    hub.set_mobile_presets(&prefs.saved_profiles);
                    let slot = Arc::new(Mutex::new(Slot {
                        hub,
                        capture: None,
                        capture_ip,
                        capture_port,
                        web_port: addr.port(),
                        error: String::new(),
                        relay_push: None,
                        reverse: initial_reverse.unwrap_or_default(),
                        web_root,
                        prefs,
                        prefs_rev: 0,
                        lan_cache: None,
                    }));
                    loop {
                        if *shutdown_rx.borrow_and_update() {
                            break;
                        }
                        tokio::select! {
                            _ = wait_shutdown(&mut shutdown_rx) => break,
                            accepted = listener.accept() => {
                                match accepted {
                                    Ok((socket, _)) => {
                                        let slot = Arc::clone(&slot);
                                        tokio::spawn(async move {
                                            if let Err(err) = serve_one(socket, slot).await {
                                                log::debug!("web connection: {err}");
                                            }
                                        });
                                    }
                                    Err(err) => {
                                        log::debug!("web accept: {err}");
                                        tokio::time::sleep(Duration::from_millis(20)).await;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(capture) = lock(&slot).capture.take() {
                        capture.stop();
                    }
                    lock(&slot).reverse.stop();
                    if let Some(handle) = lock(&slot).relay_push.take() {
                        handle.stop();
                    }
                    lock(&slot).hub.stop_mobile_mdns();
                });
            })?;
        Ok(Self {
            addr,
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
pub(in crate::web) struct WebPrefs {
    pub(in crate::web) config_dir: Option<PathBuf>,
    pub(in crate::web) dev_mode: bool,
    pub(in crate::web) active_profile: String,
    pub(in crate::web) filter: String,
    pub(in crate::web) saved_profiles: Vec<crate::config::SavedProfile>,
    pub(in crate::web) profile_history: Vec<crate::config::SavedProfile>,
    pub(in crate::web) watch_rules: Vec<crate::config::WatchRule>,
    pub(in crate::web) redact_export: bool,
    pub(in crate::web) redact_strict: bool,
    pub(in crate::web) redact_fields: String,
    pub(in crate::web) relay_url: String,
    pub(in crate::web) update_mirror_url: String,
    pub(in crate::web) trial_started_at: u64,
    pub(in crate::web) license_key: String,
    pub(in crate::web) license_pubkey: [u8; 32],
    pub(in crate::web) commercial_enabled: bool,
    /// `user:pass` every console request must send as HTTP Basic. Empty: open.
    pub(in crate::web) web_auth: String,
    /// Normalized URL path prefix (empty or `/...`).
    pub(in crate::web) web_prefix: String,
    /// Refuse to start capture (`--web --relay --no-capture`).
    pub(in crate::web) no_capture: bool,
}

impl Default for WebPrefs {
    fn default() -> Self {
        Self {
            config_dir: None,
            dev_mode: false,
            active_profile: String::new(),
            filter: String::new(),
            saved_profiles: Vec::new(),
            profile_history: Vec::new(),
            watch_rules: Vec::new(),
            redact_export: false,
            redact_strict: false,
            redact_fields: String::new(),
            relay_url: String::new(),
            update_mirror_url: String::new(),
            trial_started_at: 0,
            license_key: String::new(),
            license_pubkey: [0u8; 32],
            commercial_enabled: crate::license::is_commercial_build(),
            web_auth: String::new(),
            web_prefix: String::new(),
            no_capture: false,
        }
    }
}

impl WebPrefs {
    pub(in crate::web) fn from_loaded(
        loaded: &crate::config::Config,
        config_dir: PathBuf,
        dev_mode: bool,
    ) -> Self {
        Self {
            config_dir: Some(config_dir),
            dev_mode,
            active_profile: loaded.active_profile.clone(),
            filter: loaded.filter.clone(),
            saved_profiles: loaded.saved_profiles.clone(),
            profile_history: loaded.profile_history.clone(),
            watch_rules: loaded.watch_rules.clone(),
            redact_export: loaded.redact_export,
            redact_strict: loaded.redact_strict,
            redact_fields: loaded.redact_fields.clone(),
            relay_url: loaded.relay_url.clone(),
            update_mirror_url: loaded.update_mirror_url.clone(),
            trial_started_at: loaded.trial_started_at,
            license_key: loaded.license_key.clone(),
            license_pubkey: crate::license::default_public_key(),
            commercial_enabled: crate::license::is_commercial_build(),
            web_auth: String::new(),
            web_prefix: String::new(),
            no_capture: false,
        }
    }

    #[cfg(test)]
    pub(in crate::web) fn with_license_pubkey(mut self, pubkey: [u8; 32]) -> Self {
        self.license_pubkey = pubkey;
        self
    }

    #[cfg(test)]
    pub(in crate::web) fn with_commercial_enabled(mut self, enabled: bool) -> Self {
        self.commercial_enabled = enabled;
        self
    }
}

pub(in crate::web) struct CachedLanInfo {
    pub(in crate::web) fetched_at: Instant,
    pub(in crate::web) lan_addrs: Vec<state_export::LanAddrBody>,
    pub(in crate::web) routed_v4: Option<String>,
}

pub(in crate::web) struct Slot {
    pub(in crate::web) hub: Arc<Hub>,
    pub(in crate::web) capture: Option<Capture>,
    pub(in crate::web) capture_ip: IpAddr,
    pub(in crate::web) capture_port: u16,
    pub(in crate::web) web_port: u16,
    pub(in crate::web) error: String,
    pub(in crate::web) relay_push: Option<crate::relay::PushHandle>,
    pub(in crate::web) reverse: crate::web_reverse_api::ReverseSlotState,
    /// Pre-canonicalized packaged nsh page root. `None` keeps the small HTML console.
    pub(in crate::web) web_root: Option<PathBuf>,
    pub(in crate::web) prefs: WebPrefs,
    pub(in crate::web) prefs_rev: u64,
    pub(in crate::web) lan_cache: Option<CachedLanInfo>,
}

pub(in crate::web) struct Head {
    pub(in crate::web) method: String,
    pub(in crate::web) target: String,
    pub(in crate::web) http_11: bool,
    pub(in crate::web) headers: Vec<(String, String)>,
}

pub(in crate::web) struct Reply {
    pub(in crate::web) status: u16,
    pub(in crate::web) reason: &'static str,
    pub(in crate::web) content_type: std::borrow::Cow<'static, str>,
    pub(in crate::web) attachment: Option<String>,
    pub(in crate::web) location: Option<String>,
    pub(in crate::web) encoding: Option<&'static str>,
    pub(in crate::web) vary_encoding: bool,
    pub(in crate::web) cache_control: &'static str,
    pub(in crate::web) body: Vec<u8>,
}

async fn serve_one(mut socket: TcpStream, slot: Arc<Mutex<Slot>>) -> Result<()> {
    let mut pending = Vec::new();
    let mut first = true;
    loop {
        let Some(head_bytes) = read_header_buffered(&mut socket, &mut pending, first).await? else {
            break;
        };
        first = false;
        let (is_head, reply, keep_alive) = match http::parse_head(&head_bytes) {
            Ok(head) if is_health_request(&slot, &head) => {
                let keep_alive =
                    head.http_11 && !connection_has_close(&head) && !request_has_body(&head);
                (
                    head.method.eq_ignore_ascii_case("HEAD"),
                    text(200, "OK", "ok"),
                    keep_alive,
                )
            }
            Ok(head)
                if !head.method.eq_ignore_ascii_case("CONNECT")
                    && !head.target.contains("://")
                    && (head.method.eq_ignore_ascii_case("GET")
                        || head.method.eq_ignore_ascii_case("HEAD"))
                    && prefix_exact_match(&slot, &head.target).is_some() =>
            {
                let loc = prefix_exact_match(&slot, &head.target).unwrap_or_default();
                let keep_alive =
                    head.http_11 && !connection_has_close(&head) && !request_has_body(&head);
                (
                    head.method.eq_ignore_ascii_case("HEAD"),
                    redirect(loc),
                    keep_alive,
                )
            }
            Ok(head)
                if !is_mobile_sync_route(&slot, &head) && !console_authorized(&slot, &head) =>
            {
                tokio::time::sleep(AUTH_DENY_DELAY).await;
                let _ = tokio::time::timeout(IO_TIMEOUT, socket.write_all(CONSOLE_CHALLENGE)).await;
                return Ok(());
            }
            Ok(head) => {
                let is_head = head.method.eq_ignore_ascii_case("HEAD");
                let want_keep = head.http_11 && !connection_has_close(&head);
                let (reply, framed_cleanly) = route(&mut socket, &head, &mut pending, &slot).await;
                (is_head, reply, want_keep && framed_cleanly)
            }
            Err(_) => (false, text(400, "Bad Request", "bad request"), false),
        };
        let bytes = encode(&reply, is_head, keep_alive);
        let written = tokio::time::timeout(WRITE_TIMEOUT, socket.write_all(&bytes)).await;
        if !matches!(written, Ok(Ok(()))) || !keep_alive {
            break;
        }
    }
    Ok(())
}

fn connection_has_close(head: &Head) -> bool {
    head.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("connection")
            && value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("close"))
    })
}

pub(in crate::web) fn request_has_body(head: &Head) -> bool {
    header(head, "transfer-encoding").is_some()
        || header(head, "content-length").is_some_and(|raw| raw.trim() != "0")
}

const CONSOLE_CHALLENGE: &[u8] = b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"zniff web\", charset=\"UTF-8\"\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 23\r\nConnection: close\r\nCache-Control: no-store\r\n\r\nauthentication required";

fn is_health_request(slot: &Mutex<Slot>, head: &Head) -> bool {
    if !(head.method.eq_ignore_ascii_case("GET") || head.method.eq_ignore_ascii_case("HEAD")) {
        return false;
    }
    let path = head.target.split('?').next().unwrap_or("/");
    if path == "/health" {
        return true;
    }
    let web_prefix = lock(slot).prefs.web_prefix.clone();
    !web_prefix.is_empty() && path == format!("{web_prefix}/health")
}

fn is_mobile_sync_route(slot: &Mutex<Slot>, head: &Head) -> bool {
    let prefix = lock(slot).prefs.web_prefix.clone();
    crate::web_mobile_sync::is_mobile_sync_path(&prefix, &head.target)
}

pub(in crate::web) fn web_pair_ctx(slot: &Slot) -> crate::web_mobile_sync::WebPairCtx {
    crate::web_mobile_sync::WebPairCtx {
        hub: Arc::clone(&slot.hub),
        capture_ip: slot.capture_ip,
        capture_port: slot.capture_port,
        active_capture_port: slot.capture.as_ref().map(|c| c.addr.port()),
        web_port: slot.web_port,
        config_dir: slot.prefs.config_dir.clone(),
        dev_mode: slot.prefs.dev_mode,
    }
}

fn prefix_exact_match(slot: &Mutex<Slot>, target: &str) -> Option<String> {
    let web_prefix = lock(slot).prefs.web_prefix.clone();
    if web_prefix.is_empty() {
        return None;
    }
    let (path, query) = target
        .split_once('?')
        .map_or((target, None), |(p, q)| (p, Some(q)));
    if path != web_prefix {
        return None;
    }
    Some(match query {
        Some(q) => format!("{web_prefix}/?{q}"),
        None => format!("{web_prefix}/"),
    })
}

/// Open when `--web-auth` is not set. Otherwise every request, pages and
/// `/api` alike, must carry `Authorization: Basic` for that `user:pass`.
fn console_authorized(slot: &Mutex<Slot>, head: &Head) -> bool {
    let expected = lock(slot).prefs.web_auth.clone();
    if expected.is_empty() {
        return true;
    }
    head.headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .any(|(_, value)| crate::proxy::verify_basic_auth(&expected, value))
}

pub(in crate::web) fn lock(slot: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(|err| err.into_inner())
}

pub(in crate::web) fn parse_port(text: &str) -> std::result::Result<u16, String> {
    crate::present::parse_port(text).ok_or_else(|| "端口无效".to_string())
}

pub(in crate::web) fn parse_bind(text: &str) -> std::result::Result<IpAddr, String> {
    text.parse()
        .map_err(|_| "监听地址要写成 0.0.0.0 或 127.0.0.1".to_string())
}
