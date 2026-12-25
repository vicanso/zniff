//! Live-share relay.
//!
//! The capturing zniff pushes snapshots to another zniff that both people can
//! reach. `zniff --relay` is the headless listener: it stores the latest
//! document and serves `/s/{id}`. It does not capture and it does not record.
//! A normal zniff accepts the same uploads on its capture port when relay
//! receive is on, and copies those flows into the session list.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::proxy::{Hub, HubDesktopExt, ShareExport, SharePoll};

/// Largest accepted upload. A share is at most 400 flows with clipped bodies.
pub(crate) const MAX_BODY: usize = 32 * 1024 * 1024;
/// Same ceiling as the longest share in the menu.
const MAX_TTL: Duration = Duration::from_secs(8 * 3600);
pub(crate) const SLOT_CAP: usize = 32;
static RELAY_IO_TIMEOUT_SECS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(crate::config::DEFAULT_RELAY_TIMEOUT_SECS);

pub fn set_io_timeout(secs: u64) {
    let clamped = secs.clamp(1, crate::config::MAX_RELAY_TIMEOUT_SECS);
    RELAY_IO_TIMEOUT_SECS.store(clamped, Ordering::Relaxed);
}

fn io_timeout() -> Duration {
    Duration::from_secs(RELAY_IO_TIMEOUT_SECS.load(Ordering::Relaxed))
}
const PUSH_TICK: Duration = Duration::from_millis(100);
const PUSH_TICKS: u32 = 10;
/// Wait before answering a viewer with a missing or wrong credential.
const VIEW_DENY_DELAY: Duration = Duration::from_millis(300);
const VIEW_CHALLENGE: &str = "WWW-Authenticate: Basic realm=\"zniff relay\", charset=\"UTF-8\"\r\n";
/// Viewer credential for `zniff --relay` when `--view-auth` is absent.
pub const VIEW_AUTH_ENV: &str = "ZNIFF_RELAY_VIEW_AUTH";
/// URL path prefix for `zniff --relay` / `zniff --web --relay`.
pub const PREFIX_ENV: &str = "ZNIFF_RELAY_PREFIX";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayBase {
    pub origin: String,
    pub prefix: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl RelayBase {
    pub fn share_url(&self, id: &str) -> String {
        format!("{}{}/s/{id}", self.origin, self.prefix)
    }
}

pub fn normalize_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return Ok(String::new());
    }
    if trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("{flag} 路径前缀格式无效"));
    }
    let inner = trimmed.trim_matches('/');
    if inner.is_empty()
        || inner
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("{flag} 路径前缀格式无效"));
    }
    let prefix = format!("/{inner}");
    if prefix == "/health" || prefix.starts_with("/health/") {
        return Err(format!("{flag} 不能使用 /health"));
    }
    Ok(prefix)
}

pub fn normalize_relay_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let prefix = normalize_prefix(raw, flag)?;
    if prefix == "/s" || prefix.starts_with("/s/") || prefix.ends_with("/s") {
        return Err(format!("{flag} 不能使用 /s"));
    }
    Ok(prefix)
}

pub fn normalize_web_prefix(raw: &str, flag: &str) -> Result<String, String> {
    let prefix = normalize_prefix(raw, flag)?;
    if prefix == "/api" || prefix.starts_with("/api/") {
        return Err(format!("{flag} 不能使用 /api"));
    }
    Ok(prefix)
}

pub fn resolve_prefix(
    cli: Option<&str>,
    env: Option<&str>,
    flag: &str,
    is_relay: bool,
) -> Result<String, String> {
    let picked = [cli, env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or("");
    if picked.is_empty() {
        return Ok(String::new());
    }
    if is_relay {
        normalize_relay_prefix(picked, flag)
    } else {
        normalize_web_prefix(picked, flag)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareRouteError {
    BadUrl,
    EmptyToken,
}

#[derive(Debug)]
pub enum ShareRoute {
    Local { base: String, local_only: bool },
    Relay(RelayBase),
}

/// Empty `relay_url` keeps the link on this computer. A filled-in address
/// must be `http(s)://host[:port][/prefix]`, with a one-word token.
pub fn share_route(
    relay_url: &str,
    relay_token: &str,
    local_base: &str,
    local_only: bool,
) -> Result<ShareRoute, ShareRouteError> {
    if relay_url.trim().is_empty() {
        return Ok(ShareRoute::Local {
            base: local_base.to_string(),
            local_only,
        });
    }
    let base = normalize_base(relay_url).ok_or(ShareRouteError::BadUrl)?;
    if usable_token(relay_token).is_empty() {
        return Err(ShareRouteError::EmptyToken);
    }
    Ok(ShareRoute::Relay(base))
}

/// A one-word secret. Blank and any ASCII whitespace mean "no token".
pub(crate) fn usable_token(raw: &str) -> String {
    let token = raw.trim();
    if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        String::new()
    } else {
        token.to_string()
    }
}

pub(crate) struct RelayStatus {
    pub status: u16,
    pub reason: &'static str,
    pub message: &'static str,
}

pub(crate) fn bearer_ok(expected: &str, authorization: Option<&str>) -> bool {
    authorization.is_some_and(|value| tokens_equal(expected, value))
}

pub fn normalize_base(raw: &str) -> Option<RelayBase> {
    let raw = raw.trim();
    let (tls, rest) = strip_ignore_case(raw, "https://")
        .map(|rest| (true, rest))
        .or_else(|| strip_ignore_case(raw, "http://").map(|rest| (false, rest)))?;
    if rest.is_empty()
        || rest.contains('?')
        || rest.contains('#')
        || rest.contains('@')
        || rest.contains('\\')
        || rest
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return None;
    }
    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return None;
    }
    let prefix = normalize_relay_prefix(raw_path, "relay_url").ok()?;
    let default_port = if tls { 443 } else { 80 };
    let (host, port) = split_host_port(authority, default_port)?;
    let origin = if host.contains(':') {
        format!("{}://[{host}]:{port}", if tls { "https" } else { "http" })
    } else {
        format!("{}://{host}:{port}", if tls { "https" } else { "http" })
    };
    Some(RelayBase {
        origin,
        prefix,
        host,
        port,
        tls,
    })
}

#[derive(Debug)]
pub struct CliSettings {
    pub bind: IpAddr,
    pub port: u16,
    pub token: String,
    /// `--view-auth` as typed. [`resolve_view_auth`] adds env and config.
    pub view_auth: Option<String>,
    /// Normalized `--prefix` / `--relay-prefix` when passed.
    pub prefix: Option<String>,
}

impl CliSettings {
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.port)
    }
}

/// `--relay` flags. `config_port` and `config_token` fill in anything the
/// command line leaves out. An empty token is an error: the listener would
/// otherwise accept uploads from anyone who can open the port.
pub fn cli_settings(
    args: &[String],
    config_port: u16,
    config_token: &str,
) -> Result<CliSettings, String> {
    let mut port = None;
    let mut token = None;
    let mut bind = None;
    let mut view_auth = None;
    let mut prefix = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(rest) = arg.strip_prefix("--port=") {
            port = Some(parse_cli_port(rest)?);
        } else if arg == "--port" || arg == "-p" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少端口".to_string())?;
            port = Some(parse_cli_port(next)?);
        } else if let Some(rest) = arg.strip_prefix("--token=") {
            token = Some(rest.to_string());
        } else if arg == "--token" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少密钥".to_string())?;
            token = Some((*next).clone());
        } else if let Some(rest) = arg.strip_prefix("--bind=") {
            bind = Some(parse_bind(rest)?);
        } else if arg == "--bind" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少监听地址".to_string())?;
            bind = Some(parse_bind(next)?);
        } else if let Some(rest) = arg.strip_prefix("--prefix=") {
            prefix = Some(normalize_relay_prefix(rest, "--prefix")?);
        } else if arg == "--prefix" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少路径前缀 (--prefix </path>)".to_string())?;
            prefix = Some(normalize_relay_prefix(next, "--prefix")?);
        } else if let Some(rest) = arg.strip_prefix("--relay-prefix=") {
            prefix = Some(normalize_relay_prefix(rest, "--relay-prefix")?);
        } else if arg == "--relay-prefix" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少路径前缀 (--relay-prefix </path>)".to_string())?;
            prefix = Some(normalize_relay_prefix(next, "--relay-prefix")?);
        } else if let Some(rest) = arg.strip_prefix("--view-auth=") {
            view_auth = Some(rest.to_string());
        } else if arg == "--view-auth" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少观看认证 (--view-auth <user:pass>)".to_string())?;
            view_auth = Some((*next).clone());
        } else if arg == "--data-dir" || arg == "--proxy-auth" {
            index += 1;
        }
        index += 1;
    }
    let port = port.unwrap_or(config_port);
    if port == 0 {
        return Err("端口无效".to_string());
    }
    let token = token.unwrap_or_else(|| config_token.trim().to_string());
    let token = token.trim().to_string();
    if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(
            "需要中转密钥。用法: zniff --relay --token <secret> [--port N] [--bind 0.0.0.0]"
                .to_string(),
        );
    }
    Ok(CliSettings {
        bind: bind.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        port,
        token,
        view_auth,
        prefix,
    })
}

/// Picks the viewer credential: `--view-auth`, then [`VIEW_AUTH_ENV`], then
/// `relay_view_auth` in `config.toml`. Blank values fall through. The result is
/// empty (pages stay open) or a checked `user:pass`.
pub fn resolve_view_auth(
    cli: Option<&str>,
    env: Option<&str>,
    saved: &str,
) -> Result<String, String> {
    resolve_basic_credential(cli, env, saved, "--view-auth")
}

/// Shared by `--view-auth` and `--web-auth`: first non-blank of command line,
/// environment, config. Empty means "no check"; anything else must be a
/// `user:pass` with a non-empty user and no control characters.
pub fn resolve_basic_credential(
    cli: Option<&str>,
    env: Option<&str>,
    saved: &str,
    flag: &str,
) -> Result<String, String> {
    let picked = [cli, env, Some(saved)]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or("");
    if picked.is_empty() {
        return Ok(String::new());
    }
    let valid = picked
        .split_once(':')
        .is_some_and(|(user, _)| !user.is_empty())
        && !picked.chars().any(char::is_control);
    if valid {
        Ok(picked.to_string())
    } else {
        Err(format!("{flag} 的格式应为 user:pass，用户名不能为空"))
    }
}

/// Startup line about viewer auth, shared by `--relay` and `--web --relay`.
pub fn print_view_auth_notice(view_auth: &str) {
    if view_auth.is_empty() {
        println!("未设置观看认证 (--view-auth / {VIEW_AUTH_ENV})，拿到链接即可查看分享页");
    } else {
        println!(
            "分享页需要 HTTP Basic 观看认证。Basic 在 HTTP 上是明文，公网部署请在前面加 HTTPS 反向代理"
        );
    }
}

pub fn run_cli(
    args: &[String],
    config_port: u16,
    config_token: &str,
    config_view_auth: &str,
) -> i32 {
    let settings = match cli_settings(args, config_port, config_token) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let env_view_auth = std::env::var(VIEW_AUTH_ENV).ok();
    let view_auth = match resolve_view_auth(
        settings.view_auth.as_deref(),
        env_view_auth.as_deref(),
        config_view_auth,
    ) {
        Ok(view_auth) => view_auth,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let env_prefix = std::env::var(PREFIX_ENV).ok();
    let prefix = match resolve_prefix(
        settings.prefix.as_deref(),
        env_prefix.as_deref(),
        "--prefix",
        true,
    ) {
        Ok(prefix) => prefix,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let relay =
        match Relay::start_with_options(settings.addr(), &settings.token, &view_auth, &prefix) {
            Ok(relay) => relay,
            Err(err) => {
                eprintln!("zniff relay 没有绑上 {}: {err}", settings.addr());
                return 1;
            }
        };
    println!("zniff relay listening on http://{}{}", relay.addr(), prefix);
    print_view_auth_notice(&view_auth);
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        runtime.block_on(async {
            let _ = tokio::signal::ctrl_c().await;
        });
    }
    drop(relay);
    0
}

pub struct Relay {
    addr: SocketAddr,
    shutdown: tokio::sync::watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    #[cfg(test)]
    pub fn start(bind: SocketAddr, token: &str) -> std::io::Result<Self> {
        Self::start_with_view_auth(bind, token, "")
    }

    /// Same as [`Relay::start`], but `GET`/`HEAD` need HTTP Basic `view_auth`
    /// when it is not empty. Uploads and deletes still use the bearer token.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_with_view_auth(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
    ) -> std::io::Result<Self> {
        Self::start_with_options(bind, token, view_auth, "")
    }

    /// Starts the relay listener with optional viewer Basic auth and URL subpath prefix.
    pub fn start_with_options(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
    ) -> std::io::Result<Self> {
        Self::start_inner(bind, token, view_auth, prefix, None)
    }

    /// Starts the relay listener with an attached mobile sync target (`/sync/*` authenticated
    /// exclusively by paired `device_token`, isolated from `relay_token` and `view_auth`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_with_mobile_sync(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
        hub: Arc<Hub>,
        sync: Arc<crate::mobile_sync::MobileSyncManager>,
    ) -> std::io::Result<Self> {
        Self::start_inner(bind, token, view_auth, prefix, Some((hub, sync)))
    }

    fn start_inner(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
        sync_target: Option<(Arc<Hub>, Arc<crate::mobile_sync::MobileSyncManager>)>,
    ) -> std::io::Result<Self> {
        let prefix = normalize_relay_prefix(prefix, "--relay-prefix")
            .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg))?;
        let view_auth = view_auth.to_string();
        let listener = std::net::TcpListener::bind(bind)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (shutdown, mut shutdown_rx) = tokio::sync::watch::channel(false);
        let token = token.to_string();
        let thread = std::thread::Builder::new()
            .name("zniff-relay".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        log::error!("relay runtime: {err}");
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(listener) => listener,
                        Err(err) => {
                            log::error!("relay listen: {err}");
                            return;
                        }
                    };
                    let state = Arc::new(Mutex::new(State {
                        token,
                        view_auth,
                        prefix,
                        slots: HashMap::new(),
                        sync_target,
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
                                        let state = Arc::clone(&state);
                                        tokio::spawn(async move {
                                            if let Err(err) = serve_one(socket, state).await {
                                                log::debug!("relay connection: {err}");
                                            }
                                        });
                                    }
                                    Err(err) => {
                                        log::debug!("relay accept: {err}");
                                        tokio::time::sleep(Duration::from_millis(20)).await;
                                    }
                                }
                            }
                        }
                    }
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

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub enum PushEvent {
    Connected,
    Failed(String),
}

#[derive(Clone)]
pub struct PushHandle {
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl PushHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Signals stop, then waits until the push thread has finished its DELETE.
    pub fn stop_and_wait(&self, timeout: Duration) {
        self.stop();
        let started = std::time::Instant::now();
        while !self.finished.load(Ordering::Relaxed) && started.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Pushes the live share until [`PushHandle::stop`] or the local share ends,
/// then asks the relay to delete it.
pub fn spawn_push(
    hub: Arc<Hub>,
    id: String,
    base: RelayBase,
    token: String,
    on_event: impl Fn(PushEvent) + Send + Sync + 'static,
) -> PushHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let done = Arc::clone(&finished);
    let on_event = Arc::new(on_event);
    let spawned = std::thread::Builder::new()
        .name("zniff-relay-push".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    on_event(PushEvent::Failed(err.to_string()));
                    done.store(true, Ordering::Relaxed);
                    return;
                }
            };
            runtime.block_on(push_loop(hub, id, base, token, flag, on_event));
            done.store(true, Ordering::Relaxed);
        });
    if spawned.is_err() {
        finished.store(true, Ordering::Relaxed);
    }
    PushHandle { stop, finished }
}

fn remembered_push() -> &'static Mutex<Option<PushHandle>> {
    static SLOT: Mutex<Option<PushHandle>> = Mutex::new(None);
    &SLOT
}

/// Keeps the latest push so process exit can still delete the remote share.
pub fn remember_push(handle: PushHandle) {
    let mut slot = remembered_push()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if let Some(previous) = slot.replace(handle) {
        previous.stop();
    }
}

/// Stops the remembered push and waits briefly for its DELETE.
pub fn shutdown_relay_push() {
    let handle = remembered_push()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take();
    if let Some(handle) = handle {
        handle.stop_and_wait(Duration::from_secs(3));
    }
}

struct RelayConn {
    io: Io,
    buf: Vec<u8>,
}

async fn push_loop(
    hub: Arc<Hub>,
    id: String,
    base: RelayBase,
    token: String,
    stop: Arc<AtomicBool>,
    on_event: Arc<dyn Fn(PushEvent) + Send + Sync>,
) {
    let mut synced_rev: Option<u64> = None;
    let mut last_rev = None;
    let mut pushed_bodies = HashSet::new();
    let mut failing = false;
    let mut conn: Option<RelayConn> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match hub.share_export_if_changed(&id, synced_rev, &pushed_bodies) {
            SharePoll::Ended => break,
            SharePoll::Unchanged => {}
            SharePoll::Ready(export) => {
                match push_export(
                    &base,
                    &token,
                    &id,
                    &export,
                    &mut last_rev,
                    &mut pushed_bodies,
                    &mut conn,
                )
                .await
                {
                    Ok(()) => {
                        synced_rev = Some(export.rev);
                        if failing {
                            failing = false;
                            on_event(PushEvent::Connected);
                        }
                    }
                    Err(err) => {
                        synced_rev = None;
                        if !failing {
                            failing = true;
                            on_event(PushEvent::Failed(err.to_string()));
                        }
                    }
                }
            }
        }
        for _ in 0..PUSH_TICKS {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(PUSH_TICK).await;
        }
    }
    let _ = delete_share(&base, &token, &id).await;
}

async fn push_export(
    base: &RelayBase,
    token: &str,
    id: &str,
    export: &ShareExport,
    last_rev: &mut Option<u64>,
    pushed_bodies: &mut HashSet<u64>,
    conn: &mut Option<RelayConn>,
) -> Result<(), PushError> {
    if *last_rev != Some(export.rev) {
        put_keep_alive(
            base,
            token,
            &format!("{}/s/{id}/flows.json", base.prefix),
            export.document.as_bytes(),
            "application/json",
            conn,
        )
        .await?;
        *last_rev = Some(export.rev);
    }
    for (flow_id, body) in &export.bodies {
        if pushed_bodies.contains(flow_id) {
            continue;
        }
        if let Err(err) = put_keep_alive(
            base,
            token,
            &format!("{}/s/{id}/flows/{flow_id}.json", base.prefix),
            body.as_bytes(),
            "application/json",
            conn,
        )
        .await
        {
            if err.status == 409 {
                *last_rev = None;
            }
            return Err(err);
        }
        pushed_bodies.insert(*flow_id);
    }
    Ok(())
}

async fn delete_share(base: &RelayBase, token: &str, id: &str) -> Result<(), PushError> {
    request(
        base,
        "DELETE",
        &format!("{}/s/{id}", base.prefix),
        token,
        &[],
    )
    .await?;
    Ok(())
}

struct State {
    token: String,
    /// `user:pass` viewers must send as HTTP Basic. Empty leaves pages open.
    view_auth: String,
    prefix: String,
    slots: HashMap<String, Slot>,
    sync_target: Option<(Arc<Hub>, Arc<crate::mobile_sync::MobileSyncManager>)>,
}

struct Slot {
    flows: Arc<[u8]>,
    flows_gzip: Option<Arc<[u8]>>,
    bodies: HashMap<u64, Vec<u8>>,
    expires: SystemTime,
}

struct Head {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

enum ReplyBody {
    Owned(Vec<u8>),
    Shared(Arc<[u8]>),
}

impl ReplyBody {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }

    fn len(&self) -> usize {
        self.as_slice().len()
    }
}

struct Reply {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    encoding: Option<&'static str>,
    /// Adds `WWW-Authenticate: Basic` so the browser shows its sign-in box.
    challenge: bool,
    body: ReplyBody,
}

impl From<Vec<u8>> for ReplyBody {
    fn from(value: Vec<u8>) -> Self {
        Self::Owned(value)
    }
}

impl From<Arc<[u8]>> for ReplyBody {
    fn from(value: Arc<[u8]>) -> Self {
        Self::Shared(value)
    }
}

#[derive(Debug)]
struct PushError {
    status: u16,
    message: String,
}

impl std::fmt::Display for PushError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.status == 0 {
            write!(formatter, "{}", self.message)
        } else {
            write!(formatter, "HTTP {}", self.status)
        }
    }
}

async fn serve_one(mut socket: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut pending = Vec::new();
    loop {
        let (head_bytes, rest) = match read_header(&mut socket, &mut pending).await {
            Ok(pair) => pair,
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(err) => return Err(err),
        };
        pending = rest;
        let (is_head, keep_alive, reply) = match parse_head(&head_bytes) {
            Ok(head) => {
                let wants_ka = wants_keep_alive(&head);
                let is_head = head.method.eq_ignore_ascii_case("HEAD");
                let taken = std::mem::take(&mut pending);
                let (reply, leftover) = dispatch(&mut socket, &head, taken, &state).await;
                pending = leftover;
                (is_head, wants_ka && reply.status < 400, reply)
            }
            Err(_) => (false, false, plain(400, "Bad Request", "bad request")),
        };
        let head_out = encode_head(&reply, keep_alive);
        if tokio::time::timeout(io_timeout(), socket.write_all(&head_out))
            .await
            .is_err()
        {
            return Ok(());
        }
        if !is_head
            && !reply.body.as_slice().is_empty()
            && tokio::time::timeout(io_timeout(), socket.write_all(reply.body.as_slice()))
                .await
                .is_err()
        {
            return Ok(());
        }
        if !keep_alive {
            return Ok(());
        }
    }
}

fn wants_keep_alive(head: &Head) -> bool {
    header(head, "connection").is_some_and(|val| {
        val.split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("keep-alive"))
    })
}

async fn dispatch(
    socket: &mut TcpStream,
    head: &Head,
    mut rest: Vec<u8>,
    state: &Mutex<State>,
) -> (Reply, Vec<u8>) {
    if head.method.eq_ignore_ascii_case("CONNECT") || head.target.contains("://") {
        return (plain(403, "Forbidden", "relay does not proxy"), rest);
    }
    let prefix = lock(state).prefix.clone();
    let path = head.target.split('?').next().unwrap_or("/");
    if (path == "/health" || (!prefix.is_empty() && path == format!("{prefix}/health")))
        && (head.method.eq_ignore_ascii_case("GET") || head.method.eq_ignore_ascii_case("HEAD"))
    {
        return (plain(200, "OK", "ok"), rest);
    }
    let effective_target: std::borrow::Cow<'_, str> = if prefix.is_empty() {
        std::borrow::Cow::Borrowed(head.target.as_str())
    } else if let Some(stripped) = head.target.strip_prefix(&prefix)
        && stripped.starts_with('/')
    {
        std::borrow::Cow::Borrowed(stripped)
    } else {
        return (plain(404, "Not Found", "not found"), rest);
    };
    let effective_path = effective_target.split('?').next().unwrap_or("/");
    if matches!(effective_path, "/sync/flows" | "/sync/body" | "/sync/rules") {
        let reply = dispatch_mobile_sync(socket, head, &mut rest, state, effective_path).await;
        return (reply, rest);
    }
    if let Some(id) = parse_ndjson_share_id(effective_path)
        && (head.method.eq_ignore_ascii_case("PUT") || head.method.eq_ignore_ascii_case("POST"))
    {
        let body = match read_upload(socket, head, &mut rest).await {
            Ok(body) => body,
            Err(reply) => return (reply, rest),
        };
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        return (put_flows_ndjson(state, id, &body), rest);
    }
    let Some((id, kind)) = crate::share::parse_share_path(&effective_target) else {
        return (plain(404, "Not Found", "not found"), rest);
    };
    let zh = crate::share::prefers_zh(header(head, "accept-language"));
    let method = head.method.as_str();
    if method.eq_ignore_ascii_case("PUT") {
        let body = match read_upload(socket, head, &mut rest).await {
            Ok(body) => body,
            Err(reply) => return (reply, rest),
        };
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Data { .. } => put_flows(state, id, &body),
            crate::share::SharePath::FlowBody(flow_id) => put_body(state, id, flow_id, &body),
            crate::share::SharePath::Page => plain(405, "Method Not Allowed", "upload flows.json"),
        };
        return (reply, rest);
    }
    if method.eq_ignore_ascii_case("DELETE") {
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Page => {
                let mut state = lock(state);
                state.slots.remove(&id);
                plain(204, "No Content", "")
            }
            _ => plain(405, "Method Not Allowed", "delete the share url"),
        };
        return (reply, rest);
    }
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        if !viewer_authorized(state, head) {
            tokio::time::sleep(VIEW_DENY_DELAY).await;
            return (view_challenge(), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Page => get_page(state, &id, zh),
            crate::share::SharePath::Data { .. } => {
                get_flows(state, &id, zh, header(head, "accept-encoding"))
            }
            crate::share::SharePath::FlowBody(flow_id) => get_body(state, &id, flow_id),
        };
        return (reply, rest);
    }
    (plain(405, "Method Not Allowed", "method not allowed"), rest)
}

fn parse_ndjson_share_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/s/")?;
    let id = rest.strip_suffix("/flows.ndjson")?;
    crate::share::valid_id(id).then(|| id.to_string())
}

fn json_sync_reply(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: "application/json; charset=utf-8",
        encoding: None,
        challenge: false,
        body: body.into(),
    }
}

async fn dispatch_mobile_sync(
    socket: &mut TcpStream,
    head: &Head,
    rest: &mut Vec<u8>,
    state: &Mutex<State>,
    path: &str,
) -> Reply {
    let Some((hub, sync)) = lock(state).sync_target.clone() else {
        return plain(404, "Not Found", "sync not enabled");
    };
    let auth = header(head, "authorization").map(ToOwned::to_owned);
    let method = head.method.as_str();
    match (path, method.to_ascii_uppercase().as_str()) {
        ("/sync/body", "GET" | "HEAD") => {
            let (s, r, b) =
                crate::mobile_sync_bridge::handle_sync_body_get_http(&sync, auth.as_deref());
            json_sync_reply(s, r, b)
        }
        ("/sync/rules", "GET" | "HEAD") => {
            let (s, r, b) =
                crate::mobile_sync_bridge::handle_sync_rules_get_http(&hub, &sync, auth.as_deref());
            json_sync_reply(s, r, b)
        }
        ("/sync/flows", "POST" | "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_flows_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        ("/sync/body", "POST" | "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_body_post_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        ("/sync/rules", "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_rules_put_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        _ => json_sync_reply(
            405,
            "Method Not Allowed",
            br#"{"ok":false,"error":"method not allowed"}"#.to_vec(),
        ),
    }
}

fn put_flows_ndjson(state: &Mutex<State>, id: String, body: &[u8]) -> Reply {
    let batch = match crate::mobile_sync::parse_sync_flow_batch(body) {
        Ok(b) => b,
        Err(err) => return plain(err.status, err.reason, &err.message),
    };
    let now = SystemTime::now();
    let expires = now + Duration::from_secs(3600);
    let exp_secs = expires
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut state = lock(state);
    gc(&mut state.slots, now);
    if !state.slots.contains_key(&id) && state.slots.len() >= SLOT_CAP {
        return plain(429, "Too Many Requests", "too many shares");
    }
    let mut doc: serde_json::Value = state
        .slots
        .get(&id)
        .and_then(|s| serde_json::from_slice(&s.flows).ok())
        .unwrap_or_else(|| {
            serde_json::json!({
                "expires": exp_secs,
                "filter": "",
                "omitted": 0,
                "rev": 0,
                "incremental": true,
                "ids": [],
                "flows": []
            })
        });
    let next_rev = doc.get("rev").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    let mut existing: Vec<serde_json::Value> = doc
        .get("flows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if batch.reset {
        existing.clear();
    }
    for delta in batch.flows {
        let entry = serde_json::to_value(&delta).unwrap_or(serde_json::Value::Null);
        if let Some(slot) = existing
            .iter_mut()
            .find(|item| item.get("id").and_then(|v| v.as_u64()) == Some(delta.id))
        {
            *slot = entry;
        } else {
            existing.push(entry);
        }
    }
    if existing.len() > crate::share::FLOW_CAP {
        let drop_n = existing.len() - crate::share::FLOW_CAP;
        existing.drain(..drop_n);
    }
    let ids: Vec<u64> = existing
        .iter()
        .filter_map(|item| item.get("id").and_then(|v| v.as_u64()))
        .collect();
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("expires".into(), serde_json::Value::from(exp_secs));
        obj.insert("rev".into(), serde_json::Value::from(next_rev));
        obj.insert("incremental".into(), serde_json::Value::Bool(true));
        obj.insert("ids".into(), serde_json::Value::from(ids));
        obj.insert("flows".into(), serde_json::Value::Array(existing));
    }
    let bytes: Arc<[u8]> = Arc::from(serde_json::to_vec(&doc).unwrap_or_default());
    match state.slots.get_mut(&id) {
        Some(slot) => {
            slot.flows = bytes;
            slot.flows_gzip = None;
            slot.expires = expires;
        }
        None => {
            state.slots.insert(
                id,
                Slot {
                    flows: bytes,
                    flows_gzip: None,
                    bodies: HashMap::new(),
                    expires,
                },
            );
        }
    }
    plain(204, "No Content", "")
}

async fn read_upload(
    socket: &mut TcpStream,
    head: &Head,
    rest: &mut Vec<u8>,
) -> Result<Vec<u8>, Reply> {
    if header(head, "transfer-encoding").is_some_and(|value| {
        value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    }) {
        return Err(plain(
            411,
            "Length Required",
            "chunked bodies are not accepted",
        ));
    }
    let Some(raw_len) = header(head, "content-length") else {
        return Err(plain(411, "Length Required", "content-length required"));
    };
    let len: usize = match raw_len.parse() {
        Ok(len) => len,
        Err(_) => return Err(plain(400, "Bad Request", "bad content-length")),
    };
    if len > MAX_BODY {
        return Err(plain(413, "Content Too Large", "body is too large"));
    }
    let mut body = Vec::with_capacity(len);
    let take = rest.len().min(len);
    body.extend_from_slice(&rest[..take]);
    rest.drain(..take);
    while body.len() < len {
        let mut buf = [0_u8; 8192];
        let read = match tokio::time::timeout(io_timeout(), socket.read(&mut buf)).await {
            Ok(Ok(0)) => return Err(plain(400, "Bad Request", "body ended early")),
            Ok(Ok(count)) => count,
            Ok(Err(_)) | Err(_) => return Err(plain(400, "Bad Request", "body read failed")),
        };
        let need = len - body.len();
        let consumed = read.min(need);
        body.extend_from_slice(&buf[..consumed]);
        if read > consumed {
            rest.extend_from_slice(&buf[consumed..read]);
        }
    }
    Ok(body)
}

fn put_flows(state: &Mutex<State>, id: String, body: &[u8]) -> Reply {
    let now = SystemTime::now();
    let (bytes, expires) = match prepare_flows(body, now) {
        Ok(pair) => pair,
        Err(status) => return plain(status.status, status.reason, status.message),
    };
    let bytes: Arc<[u8]> = Arc::from(bytes);
    let mut state = lock(state);
    gc(&mut state.slots, now);
    if !state.slots.contains_key(&id) && state.slots.len() >= SLOT_CAP {
        return plain(429, "Too Many Requests", "too many shares");
    }
    match state.slots.get_mut(&id) {
        Some(slot) => {
            slot.flows = bytes;
            slot.flows_gzip = None;
            slot.expires = expires;
        }
        None => {
            state.slots.insert(
                id,
                Slot {
                    flows: bytes,
                    flows_gzip: None,
                    bodies: HashMap::new(),
                    expires,
                },
            );
        }
    }
    plain(204, "No Content", "")
}

fn put_body(state: &Mutex<State>, id: String, flow_id: u64, body: &[u8]) -> Reply {
    if body.is_empty() || body.len() > MAX_BODY {
        return plain(413, "Content Too Large", "body is too large");
    }
    if serde_json::from_slice::<serde_json::Value>(body).is_err() {
        return plain(400, "Bad Request", "flow body must be JSON");
    }
    let now = SystemTime::now();
    let mut state = lock(state);
    gc(&mut state.slots, now);
    let Some(slot) = state.slots.get_mut(&id) else {
        return plain(409, "Conflict", "upload flows.json first");
    };
    slot.bodies.insert(flow_id, body.to_vec());
    plain(204, "No Content", "")
}

fn get_page(state: &Mutex<State>, id: &str, zh: bool) -> Reply {
    let now = SystemTime::now();
    let (flows, prefix) = {
        let mut state = lock(state);
        gc(&mut state.slots, now);
        let Some(slot) = state.slots.get(id) else {
            return expired(zh);
        };
        (Arc::clone(&slot.flows), state.prefix.clone())
    };
    let json = String::from_utf8_lossy(&flows);
    let live = format!("{}/s/{id}/flows.json", prefix);
    let html = crate::share::page(&json, &live, zh);
    Reply {
        status: 200,
        reason: "OK",
        content_type: "text/html; charset=utf-8",
        encoding: None,
        challenge: false,
        body: html.into_bytes().into(),
    }
}

fn get_flows(state: &Mutex<State>, id: &str, zh: bool, accept_encoding: Option<&str>) -> Reply {
    let now = SystemTime::now();
    let wants_gzip = accepts_gzip(accept_encoding);
    let (bytes, cached_gzip) = {
        let mut state = lock(state);
        gc(&mut state.slots, now);
        match state.slots.get(id) {
            Some(slot) => (
                Arc::clone(&slot.flows),
                if wants_gzip {
                    slot.flows_gzip.as_ref().map(Arc::clone)
                } else {
                    None
                },
            ),
            None => return expired(zh),
        }
    };
    if let Some(packed) = cached_gzip {
        return Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: Some("gzip"),
            challenge: false,
            body: packed.into(),
        };
    }
    if wants_gzip && let Some(packed) = gzip_bytes(&bytes) {
        let packed: Arc<[u8]> = Arc::from(packed);
        let mut state = lock(state);
        if let Some(slot) = state.slots.get_mut(id)
            && Arc::ptr_eq(&slot.flows, &bytes)
        {
            slot.flows_gzip = Some(Arc::clone(&packed));
        }
        return Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: Some("gzip"),
            challenge: false,
            body: packed.into(),
        };
    }
    Reply {
        status: 200,
        reason: "OK",
        content_type: "application/json; charset=utf-8",
        encoding: None,
        challenge: false,
        body: bytes.into(),
    }
}

fn get_body(state: &Mutex<State>, id: &str, flow_id: u64) -> Reply {
    let now = SystemTime::now();
    let mut state = lock(state);
    gc(&mut state.slots, now);
    let body = state
        .slots
        .get(id)
        .and_then(|slot| slot.bodies.get(&flow_id))
        .cloned();
    match body {
        Some(body) => Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: None,
            challenge: false,
            body: body.into(),
        },
        None => Reply {
            status: 404,
            reason: "Not Found",
            content_type: "application/json; charset=utf-8",
            encoding: None,
            challenge: false,
            body: b"{}".to_vec().into(),
        },
    }
}

pub(crate) fn prepare_flows(
    body: &[u8],
    now: SystemTime,
) -> Result<(Vec<u8>, SystemTime), RelayStatus> {
    if body.len() > MAX_BODY {
        return Err(reject(413, "Content Too Large", "body is too large"));
    }
    let mut value: serde_json::Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => {
            return Err(reject(
                400,
                "Bad Request",
                "flows.json must be a JSON object",
            ));
        }
    };
    let Some(obj) = value.as_object_mut() else {
        return Err(reject(
            400,
            "Bad Request",
            "flows.json must be a JSON object",
        ));
    };
    obj.insert("incremental".to_string(), serde_json::Value::Bool(false));
    let expires = obj
        .get("expires")
        .and_then(|item| item.as_u64())
        .unwrap_or(0);
    let Some(when) = slot_deadline(expires, now) else {
        return Err(reject(400, "Bad Request", "share is already expired"));
    };
    let secs = when
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    obj.insert("expires".to_string(), serde_json::Value::from(secs));
    match serde_json::to_vec(&value) {
        Ok(bytes) => Ok((bytes, when)),
        Err(_) => Err(reject(
            400,
            "Bad Request",
            "flows.json must be a JSON object",
        )),
    }
}

fn reject(status: u16, reason: &'static str, message: &'static str) -> RelayStatus {
    RelayStatus {
        status,
        reason,
        message,
    }
}

pub(crate) fn slot_deadline(expires_secs: u64, now: SystemTime) -> Option<SystemTime> {
    if expires_secs == 0 {
        return None;
    }
    let when = UNIX_EPOCH + Duration::from_secs(expires_secs);
    let cap = now + MAX_TTL;
    let when = if when > cap { cap } else { when };
    if when <= now { None } else { Some(when) }
}

fn gc(slots: &mut HashMap<String, Slot>, now: SystemTime) {
    slots.retain(|_, slot| now < slot.expires);
}

fn authorized(state: &Mutex<State>, head: &Head) -> bool {
    let expected = lock(state).token.clone();
    bearer_ok(&expected, header(head, "authorization"))
}

/// Open when no viewer credential is set. Otherwise the request must carry
/// `Authorization: Basic` for exactly that `user:pass`.
fn viewer_authorized(state: &Mutex<State>, head: &Head) -> bool {
    let expected = lock(state).view_auth.clone();
    if expected.is_empty() {
        return true;
    }
    head.headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .any(|(_, value)| crate::proxy::verify_basic_auth(&expected, value))
}

fn view_challenge() -> Reply {
    Reply {
        status: 401,
        reason: "Unauthorized",
        content_type: "text/plain; charset=utf-8",
        encoding: None,
        challenge: true,
        body: b"authentication required".to_vec().into(),
    }
}

fn tokens_equal(expected: &str, header_value: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(got) = presented_token(header_value) else {
        return false;
    };
    let left = expected.as_bytes();
    let right = got.as_bytes();
    let mut diff = left.len() ^ right.len();
    let width = left.len().max(right.len());
    for index in 0..width {
        let x = left.get(index).copied().unwrap_or(0);
        let y = right.get(index).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn presented_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let mut parts = value.splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let rest = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() {
        Some(rest)
    } else {
        None
    }
}

fn expired(zh: bool) -> Reply {
    Reply {
        status: 404,
        reason: "Not Found",
        content_type: "text/html; charset=utf-8",
        encoding: None,
        challenge: false,
        body: crate::share::expired_page(zh).into_bytes().into(),
    }
}

fn plain(status: u16, reason: &'static str, message: &str) -> Reply {
    Reply {
        status,
        reason,
        content_type: "text/plain; charset=utf-8",
        encoding: None,
        challenge: false,
        body: message.as_bytes().to_vec().into(),
    }
}

fn encode_head(reply: &Reply, keep_alive: bool) -> Vec<u8> {
    let encoding = match reply.encoding {
        Some(value) => format!("Content-Encoding: {value}\r\n"),
        None => String::new(),
    };
    let challenge = if reply.challenge { VIEW_CHALLENGE } else { "" };
    let conn = if keep_alive { "keep-alive" } else { "close" };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{encoding}{challenge}Content-Length: {len}\r\nConnection: {conn}\r\nCache-Control: no-store\r\n\r\n",
        status = reply.status,
        reason = reply.reason,
        content_type = reply.content_type,
        len = reply.body.len(),
    )
    .into_bytes()
}

fn header<'a>(head: &'a Head, name: &str) -> Option<&'a str> {
    head.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_head(bytes: &[u8]) -> Result<Head, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("").trim();
    if start.is_empty() {
        return Err(());
    }
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    if method.is_empty() {
        return Err(());
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(Head {
        method,
        target,
        headers,
    })
}

async fn read_header(
    socket: &mut TcpStream,
    pending: &mut Vec<u8>,
) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = std::mem::take(pending);
    let mut tmp = [0_u8; 2048];
    loop {
        if let Some(end) = header_end(&buf) {
            let rest = buf.split_off(end);
            return Ok((buf, rest));
        }
        if buf.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "header too large",
            ));
        }
        let count = tokio::time::timeout(io_timeout(), socket.read(&mut tmp))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "header timeout"))??;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "header ended",
            ));
        }
        buf.extend_from_slice(&tmp[..count]);
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

async fn wait_shutdown(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|err| err.into_inner())
}

async fn put_keep_alive(
    base: &RelayBase,
    token: &str,
    path: &str,
    body: &[u8],
    content_type: &str,
    conn: &mut Option<RelayConn>,
) -> Result<(), PushError> {
    let host = host_header(&base.host, base.port);
    let head = format!(
        "PUT {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: keep-alive\r\n\r\n",
        len = body.len(),
    );
    let mut message = Vec::with_capacity(head.len() + body.len());
    message.extend_from_slice(head.as_bytes());
    message.extend_from_slice(body);

    let mut had_cached = conn.is_some();
    for attempt in 0..2 {
        let mut active = match conn.take() {
            Some(existing) => existing,
            None => {
                had_cached = false;
                RelayConn {
                    io: connect(base).await?,
                    buf: Vec::new(),
                }
            }
        };
        match exchange_keep_alive(&mut active, &message).await {
            Ok((status, keep_open)) => {
                if keep_open && (200..300).contains(&status) {
                    *conn = Some(active);
                }
                return if (200..300).contains(&status) {
                    Ok(())
                } else {
                    Err(PushError {
                        status,
                        message: String::new(),
                    })
                };
            }
            Err(err) if attempt == 0 && had_cached => {
                had_cached = false;
                log::debug!("relay keep-alive reconnect after stale connection: {err}");
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("keep-alive retry loop returns on second attempt")
}

async fn request(
    base: &RelayBase,
    method: &str,
    path: &str,
    token: &str,
    body: &[u8],
) -> Result<u16, PushError> {
    request_with_type(base, method, path, token, body, "application/octet-stream").await
}

async fn request_with_type(
    base: &RelayBase,
    method: &str,
    path: &str,
    token: &str,
    body: &[u8],
    content_type: &str,
) -> Result<u16, PushError> {
    let host = host_header(&base.host, base.port);
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        len = body.len(),
    );
    let mut message = head.into_bytes();
    message.extend_from_slice(body);
    let stream = connect(base).await?;
    exchange(stream, &message).await
}

fn default_tls_connector() -> &'static tokio_rustls::TlsConnector {
    static CONNECTOR: std::sync::OnceLock<tokio_rustls::TlsConnector> = std::sync::OnceLock::new();
    CONNECTOR.get_or_init(|| {
        zniff_core::tls_provider::install_default_crypto_provider();
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = zniff_core::tls_provider::tls_client_config_builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tokio_rustls::TlsConnector::from(Arc::new(config))
    })
}

async fn connect(base: &RelayBase) -> Result<Io, PushError> {
    let tcp = tokio::time::timeout(
        io_timeout(),
        TcpStream::connect((base.host.as_str(), base.port)),
    )
    .await
    .map_err(|_| network_error("timed out"))?
    .map_err(|err| network_error(&err.to_string()))?;
    let _ = tcp.set_nodelay(true);
    if !base.tls {
        return Ok(Io::Plain(tcp));
    }
    let name = server_name(&base.host)?;
    let tls = tokio::time::timeout(io_timeout(), default_tls_connector().connect(name, tcp))
        .await
        .map_err(|_| network_error("tls timed out"))?
        .map_err(|err| network_error(&err.to_string()))?;
    Ok(Io::Tls(Box::new(tls)))
}

fn server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>, PushError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        Ok(rustls::pki_types::ServerName::IpAddress(ip.into()))
    } else {
        rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| network_error("bad relay host"))
    }
}

fn network_error(message: &str) -> PushError {
    PushError {
        status: 0,
        message: message.to_string(),
    }
}

enum Io {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for Io {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Io {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

async fn exchange_keep_alive(
    conn: &mut RelayConn,
    message: &[u8],
) -> Result<(u16, bool), PushError> {
    tokio::time::timeout(io_timeout(), conn.io.write_all(message))
        .await
        .map_err(|_| network_error("timed out"))?
        .map_err(|err| network_error(&err.to_string()))?;
    let mut tmp = [0_u8; 4096];
    let hend = loop {
        if let Some(hend) = header_end(&conn.buf) {
            break hend;
        }
        if conn.buf.len() > 64 * 1024 {
            return Err(network_error("response header too large"));
        }
        let count = tokio::time::timeout(io_timeout(), conn.io.read(&mut tmp))
            .await
            .map_err(|_| network_error("timed out"))?
            .map_err(|err| network_error(&err.to_string()))?;
        if count == 0 {
            return Err(network_error("connection closed before headers"));
        }
        conn.buf.extend_from_slice(&tmp[..count]);
    };
    let (status, content_len, server_closes, has_transfer_encoding) = {
        let head_text = String::from_utf8_lossy(&conn.buf[..hend]);
        let start = head_text.lines().next().unwrap_or("");
        let status = start
            .split_whitespace()
            .nth(1)
            .and_then(|part| part.parse().ok())
            .ok_or_else(|| network_error("bad response"))?;
        let mut content_len: Option<usize> = None;
        let mut server_closes = false;
        let mut has_transfer_encoding = false;
        for line in head_text.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse::<usize>().ok();
                } else if k.eq_ignore_ascii_case("connection") {
                    server_closes = v
                        .split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case("close"));
                } else if k.eq_ignore_ascii_case("transfer-encoding") {
                    has_transfer_encoding = true;
                }
            }
        }
        (status, content_len, server_closes, has_transfer_encoding)
    };
    let is_bodyless = status == 204 || status == 304 || (100..200).contains(&status);
    if server_closes && content_len.is_none() && !is_bodyless {
        while conn.buf.len() < MAX_BODY {
            let count = tokio::time::timeout(io_timeout(), conn.io.read(&mut tmp))
                .await
                .map_err(|_| network_error("timed out"))?
                .map_err(|err| network_error(&err.to_string()))?;
            if count == 0 {
                break;
            }
            conn.buf.extend_from_slice(&tmp[..count]);
        }
        conn.buf.clear();
        return Ok((status, false));
    }
    if has_transfer_encoding || (content_len.is_none() && !is_bodyless) {
        conn.buf.clear();
        return Ok((status, false));
    }
    let total_end = hend + content_len.unwrap_or(0);
    while conn.buf.len() < total_end {
        let count = tokio::time::timeout(io_timeout(), conn.io.read(&mut tmp))
            .await
            .map_err(|_| network_error("timed out"))?
            .map_err(|err| network_error(&err.to_string()))?;
        if count == 0 {
            conn.buf.clear();
            return Err(network_error("body ended early"));
        }
        conn.buf.extend_from_slice(&tmp[..count]);
    }
    conn.buf.drain(..total_end);
    Ok((status, !server_closes))
}

async fn exchange(socket: Io, message: &[u8]) -> Result<u16, PushError> {
    let (status, _) = exchange_with_body(socket, message).await?;
    Ok(status)
}

async fn exchange_with_body(mut socket: Io, message: &[u8]) -> Result<(u16, Vec<u8>), PushError> {
    tokio::time::timeout(io_timeout(), socket.write_all(message))
        .await
        .map_err(|_| network_error("timed out"))?
        .map_err(|err| network_error(&err.to_string()))?;
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 4096];
    let mut expected_end: Option<usize> = None;
    loop {
        if let Some(end) = expected_end
            && buf.len() >= end
        {
            break;
        }
        if expected_end.is_none()
            && let Some(hend) = header_end(&buf)
        {
            let head_text = String::from_utf8_lossy(&buf[..hend]);
            let cl = head_text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            expected_end = Some(hend + cl);
            if buf.len() >= hend + cl {
                break;
            }
        }
        let count = tokio::time::timeout(io_timeout(), socket.read(&mut tmp))
            .await
            .map_err(|_| network_error("timed out"))?
            .map_err(|err| network_error(&err.to_string()))?;
        if count == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..count]);
        if buf.len() > MAX_BODY {
            break;
        }
    }
    let split = header_end(&buf).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..split]);
    let start = text.lines().next().unwrap_or("");
    let status = start
        .split_whitespace()
        .nth(1)
        .and_then(|part| part.parse().ok())
        .ok_or_else(|| network_error("bad response"))?;
    let body = buf[split..].to_vec();
    Ok((status, body))
}

#[cfg_attr(not(test), allow(dead_code))]
pub async fn push_sync_flows_ndjson(
    base: &RelayBase,
    device_token: &str,
    items: &[crate::mobile_sync::SyncFlowDelta],
) -> Result<crate::mobile_sync::SyncFlowAck, String> {
    let payload = crate::mobile_sync::encode_sync_flows_ndjson(items).map_err(|e| e.message)?;
    let (status, body) = sync_http_call(
        base,
        "POST",
        &format!("{}/sync/flows", base.prefix),
        device_token,
        &payload,
        "application/x-ndjson",
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
    }
    serde_json::from_slice(&body).map_err(|err| err.to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
pub async fn push_sync_body(
    base: &RelayBase,
    device_token: &str,
    upload: &crate::mobile_sync::SyncBodyUpload,
) -> Result<u64, String> {
    let payload = serde_json::to_vec(upload).map_err(|err| err.to_string())?;
    let (status, body) = sync_http_call(
        base,
        "POST",
        &format!("{}/sync/body", base.prefix),
        device_token,
        &payload,
        "application/json",
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
    }
    let val: serde_json::Value = serde_json::from_slice(&body).map_err(|err| err.to_string())?;
    val.get("local_id")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing local_id".to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
pub async fn pull_sync_rules(
    base: &RelayBase,
    device_token: &str,
) -> Result<crate::mobile_sync::SyncRulesExport, String> {
    let (status, body) = sync_http_call(
        base,
        "GET",
        &format!("{}/sync/rules", base.prefix),
        device_token,
        &[],
        "application/json",
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
    }
    serde_json::from_slice(&body).map_err(|err| err.to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
pub async fn push_sync_rules(
    base: &RelayBase,
    device_token: &str,
    update: &crate::mobile_sync::SyncRulesUpdate,
) -> Result<crate::mobile_sync::SyncRulesApplyResult, String> {
    let payload = serde_json::to_vec(update).map_err(|err| err.to_string())?;
    let (status, body) = sync_http_call(
        base,
        "PUT",
        &format!("{}/sync/rules", base.prefix),
        device_token,
        &payload,
        "application/json",
    )
    .await?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
    }
    serde_json::from_slice(&body).map_err(|err| err.to_string())
}

#[cfg_attr(not(test), allow(dead_code))]
async fn sync_http_call(
    base: &RelayBase,
    method: &str,
    path: &str,
    token: &str,
    body: &[u8],
    content_type: &str,
) -> Result<(u16, Vec<u8>), String> {
    let host = host_header(&base.host, base.port);
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        len = body.len(),
    );
    let mut message = head.into_bytes();
    message.extend_from_slice(body);
    let stream = connect(base).await.map_err(|err| err.to_string())?;
    exchange_with_body(stream, &message)
        .await
        .map_err(|err| err.to_string())
}

fn accepts_gzip(header: Option<&str>) -> bool {
    let Some(header) = header else {
        return false;
    };
    for part in header.split(',') {
        let mut bits = part.split(';');
        let coding = bits.next().unwrap_or("").trim();
        if !coding.eq_ignore_ascii_case("gzip") {
            continue;
        }
        let mut quality = 1.0_f32;
        for param in bits {
            let Some(value) = param.trim().strip_prefix("q=").or_else(|| {
                let trimmed = param.trim();
                trimmed
                    .get(..2)
                    .filter(|prefix| prefix.eq_ignore_ascii_case("q="))
                    .map(|_| &trimmed[2..])
            }) else {
                continue;
            };
            quality = value.trim().parse().unwrap_or(0.0);
        }
        return quality > 0.0;
    }
    false
}

fn gzip_bytes(body: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(body).ok()?;
    encoder.finish().ok()
}

fn host_header(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn strip_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}

fn split_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = port.trim_start_matches(':');
        let port = if port.is_empty() {
            default_port
        } else {
            port.parse().ok()?
        };
        return Some((host.to_string(), port));
    }
    if authority.matches(':').count() > 1 {
        return None;
    }
    if let Some((host, port)) = authority.rsplit_once(':')
        && !host.is_empty()
        && let Ok(port) = port.parse::<u16>()
    {
        return Some((host.to_string(), port));
    }
    if authority.is_empty() {
        return None;
    }
    Some((authority.to_string(), default_port))
}

fn parse_cli_port(text: &str) -> Result<u16, String> {
    crate::present::parse_port(text).ok_or_else(|| "端口无效".to_string())
}

fn parse_bind(text: &str) -> Result<IpAddr, String> {
    text.parse()
        .map_err(|_| "监听地址要写成 0.0.0.0 或 127.0.0.1".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_id(index: u32) -> String {
        format!("{index:08x}-1111-4111-8111-111111111111")
    }

    fn future_expires(extra: u64) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_add(extra)
    }

    fn flows_json(host: &str, expires: u64, incremental: bool) -> String {
        format!(
            r#"{{"expires":{expires},"filter":"","omitted":0,"rev":7,"incremental":{incremental},"ids":[1],"flows":[{{"id":1,"host":"{host}","request_body_spilled":false,"response_body_spilled":false}}]}}"#
        )
    }

    async fn raw_exchange(addr: SocketAddr, message: &str) -> (u16, String, Vec<u8>) {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket.write_all(message.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let end = header_end(&buf).unwrap();
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head, buf[end..].to_vec())
    }

    #[test]
    fn addresses_and_cli_flags() {
        assert!(normalize_base("https://relay.example").is_some_and(|base| {
            base.tls && base.port == 443 && base.origin == "https://relay.example:443"
        }));
        let base = normalize_base("HTTP://10.1.2.3:9090/").unwrap();
        assert!(!base.tls);
        assert_eq!(base.origin, "http://10.1.2.3:9090");
        assert_eq!(
            normalize_base("http://[::1]:9").unwrap().share_url("abc"),
            "http://[::1]:9/s/abc"
        );
        let prefixed = normalize_base("https://relay.example/zniff-relay/").unwrap();
        assert_eq!(prefixed.origin, "https://relay.example:443");
        assert_eq!(prefixed.prefix, "/zniff-relay");
        assert_eq!(
            prefixed.share_url("abc"),
            "https://relay.example:443/zniff-relay/s/abc"
        );
        assert!(normalize_base("10.1.2.3:9").is_none());
        assert!(normalize_base("http://10.1.2.3:9/s/x").is_none());
        assert!(normalize_base("http://10.1.2.3:9/s").is_none());
        assert!(normalize_base("http://10.1.2.3:9/health").is_none());
        assert!(normalize_base("http://user:secret@10.1.2.3:9").is_none());

        let with_prefix = cli_settings(
            &[
                "--relay".into(),
                "--token".into(),
                "tok".into(),
                "--prefix".into(),
                "zniff-relay/".into(),
            ],
            8877,
            "",
        )
        .unwrap();
        assert_eq!(with_prefix.prefix.as_deref(), Some("/zniff-relay"));
        let with_relay_prefix = cli_settings(
            &[
                "--relay".into(),
                "--token".into(),
                "tok".into(),
                "--relay-prefix=/ops/relay".into(),
            ],
            8877,
            "",
        )
        .unwrap();
        assert_eq!(with_relay_prefix.prefix.as_deref(), Some("/ops/relay"));
        assert!(
            cli_settings(
                &[
                    "--relay".into(),
                    "--token".into(),
                    "tok".into(),
                    "--prefix".into(),
                    "/s".into(),
                ],
                8877,
                "",
            )
            .is_err()
        );

        assert!(matches!(
            share_route("", "", "http://127.0.0.1:1", true),
            Ok(ShareRoute::Local {
                local_only: true,
                ..
            })
        ));
        assert_eq!(
            share_route("http://10.0.0.1:9", "", "http://127.0.0.1:1", false).unwrap_err(),
            ShareRouteError::EmptyToken
        );
        assert_eq!(
            share_route("not a url", "secret", "http://127.0.0.1:1", false).unwrap_err(),
            ShareRouteError::BadUrl
        );
        match share_route("http://10.0.0.1:9", "secret", "http://127.0.0.1:1", true).unwrap() {
            ShareRoute::Relay(base) => assert_eq!(base.share_url("id"), "http://10.0.0.1:9/s/id"),
            ShareRoute::Local { .. } => panic!("relay"),
        }

        let missing = cli_settings(&["--relay".into()], 8877, "").unwrap_err();
        assert!(missing.contains("--token"));
        let spaced = cli_settings(&["--relay".into()], 8877, "has space").unwrap_err();
        assert!(spaced.contains("--token"));
        let settings = cli_settings(
            &[
                "--relay".into(),
                "--token".into(),
                "s3cret".into(),
                "--bind".into(),
                "127.0.0.1".into(),
                "--port".into(),
                "9".into(),
            ],
            8877,
            "ignored",
        )
        .unwrap();
        assert_eq!(settings.port, 9);
        assert!(settings.bind.is_loopback());
        assert_eq!(settings.token, "s3cret");
        assert_eq!(settings.addr(), "127.0.0.1:9".parse().unwrap());
        let from_config = cli_settings(&["--relay".into()], 8878, "from-config").unwrap();
        assert_eq!(from_config.port, 8878);
        assert_eq!(from_config.token, "from-config");
        assert!(from_config.bind.is_unspecified());
        assert!(cli_settings(&["--relay".into(), "--port".into(), "0".into()], 1, "t").is_err());

        let now = SystemTime::now();
        let now_secs = now.duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert!(slot_deadline(0, now).is_none());
        assert!(slot_deadline(now_secs.saturating_sub(5), now).is_none());
        let capped = slot_deadline(now_secs + 10 * 365 * 24 * 3600, now).unwrap();
        let left = capped.duration_since(now).unwrap();
        assert!(left <= MAX_TTL);
        assert!(left + Duration::from_secs(2) >= MAX_TTL);
    }

    #[test]
    fn spilled_ids_follow_the_flags() {
        let json = r#"{"flows":[
            {"id":3,"request_body_spilled":true,"response_body_spilled":false},
            {"id":4,"request_body_spilled":false,"response_body_spilled":true},
            {"id":5,"request_body_spilled":false,"response_body_spilled":false}
        ]}"#;
        assert_eq!(crate::proxy::spilled_flow_ids(json), vec![3, 4]);
    }

    #[test]
    fn view_auth_flag_env_and_config_resolve_in_order() {
        let settings = cli_settings(
            &["--relay".into(), "--view-auth".into(), "ann:pw".into()],
            8877,
            "t",
        )
        .unwrap();
        assert_eq!(settings.view_auth.as_deref(), Some("ann:pw"));
        let inline =
            cli_settings(&["--relay".into(), "--view-auth=bo:pw".into()], 8877, "t").unwrap();
        assert_eq!(inline.view_auth.as_deref(), Some("bo:pw"));
        assert!(cli_settings(&["--relay".into(), "--view-auth".into()], 8877, "t").is_err());
        assert_eq!(
            cli_settings(&["--relay".into()], 8877, "t")
                .unwrap()
                .view_auth,
            None
        );

        assert_eq!(
            resolve_view_auth(Some("cli:1"), Some("env:2"), "cfg:3").unwrap(),
            "cli:1"
        );
        assert_eq!(
            resolve_view_auth(None, Some(" env:2 "), "cfg:3").unwrap(),
            "env:2"
        );
        assert_eq!(
            resolve_view_auth(Some(""), Some(""), "cfg:3").unwrap(),
            "cfg:3"
        );
        assert_eq!(resolve_view_auth(None, None, "").unwrap(), "");
        assert_eq!(resolve_view_auth(None, None, "u:").unwrap(), "u:");
        assert_eq!(
            resolve_view_auth(None, None, "u:p:with colon").unwrap(),
            "u:p:with colon"
        );
        assert!(resolve_view_auth(Some("nocolon"), None, "").is_err());
        assert!(resolve_view_auth(Some(":pw"), None, "").is_err());
        assert!(resolve_view_auth(Some("u:p\nx"), None, "").is_err());
    }

    #[tokio::test]
    async fn view_auth_guards_pages_but_not_uploads() {
        let relay =
            Relay::start_with_view_auth("127.0.0.1:0".parse().unwrap(), "up-token", "ann:s3cr3t")
                .unwrap();
        let addr = relay.addr();
        let id = sample_id(7);
        let document = flows_json("guarded.example", future_expires(600), false);
        let put = |auth: &str| {
            format!(
                "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
                document.len()
            )
        };
        let good = format!("Basic {}", crate::session::base64_encode(b"ann:s3cr3t"));
        let wrong = format!("Basic {}", crate::session::base64_encode(b"ann:nope"));

        let (status, _, body) = raw_exchange(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"ok");
        let (status, _, body) = raw_exchange(
            addr,
            &format!("HEAD /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200);
        assert!(body.is_empty());

        let (status, _, _) = raw_exchange(addr, &put(&good)).await;
        assert_eq!(status, 401, "viewer credential must not upload");
        let (status, _, _) = raw_exchange(addr, &put("Bearer up-token")).await;
        assert_eq!(status, 204);
        let flow_body = r#"{"id":1}"#;
        let body_put = format!(
            "PUT /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer up-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
            flow_body.len()
        );
        assert_eq!(raw_exchange(addr, &body_put).await.0, 204);

        let paths = [
            format!("/s/{id}"),
            format!("/s/{id}/flows.json"),
            format!("/s/{id}/flows/1.json"),
            format!("/s/{}", sample_id(8)),
        ];
        for path in &paths {
            for auth in ["", &wrong, "Bearer up-token"] {
                let header = if auth.is_empty() {
                    String::new()
                } else {
                    format!("Authorization: {auth}\r\n")
                };
                let started = std::time::Instant::now();
                let (status, head, _) = raw_exchange(
                    addr,
                    &format!(
                        "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{header}Connection: close\r\n\r\n"
                    ),
                )
                .await;
                assert_eq!(status, 401, "{path} with {auth:?}");
                assert!(
                    head.contains("WWW-Authenticate: Basic realm=\"zniff relay\""),
                    "{head}"
                );
                assert!(started.elapsed() >= Duration::from_millis(250));
            }
        }

        let get = |path: &str| {
            format!(
                "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"
            )
        };
        let (status, head, body) = raw_exchange(addr, &get(&paths[0])).await;
        assert_eq!(status, 200);
        assert!(!head.contains("WWW-Authenticate"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains(&format!("/s/{id}/flows.json")));
        let (status, _, body) = raw_exchange(addr, &get(&paths[1])).await;
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&body).contains("guarded.example"));
        assert_eq!(raw_exchange(addr, &get(&paths[2])).await.0, 200);
        assert_eq!(raw_exchange(addr, &get(&paths[3])).await.0, 404);

        let delete = format!(
            "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(raw_exchange(addr, &delete).await.0, 401);
    }

    #[tokio::test]
    async fn relay_serves_pushed_shares_and_refuses_proxying() {
        let relay = Relay::start("127.0.0.1:0".parse().unwrap(), "test-token").unwrap();
        let addr = relay.addr();
        let id = sample_id(1);
        let expires = future_expires(120);
        let document = flows_json("relay.example", expires + 10 * 365 * 24 * 3600, true);
        let put = format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        );
        let (status, _, _) = raw_exchange(addr, &put).await;
        assert_eq!(status, 204);

        let open = format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        );
        let (status, _, body) = raw_exchange(addr, &open).await;
        assert_eq!(status, 401);
        assert!(
            !body
                .windows(b"test-token".len())
                .any(|window| window == b"test-token")
        );

        let wrong = format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer other\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        assert_eq!(raw_exchange(addr, &wrong).await.0, 401);

        let get = format!(
            "GET /s/{id}/flows.json?since=3 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        );
        let (status, head, body) = raw_exchange(addr, &get).await;
        assert_eq!(status, 200, "{head}");
        assert!(!head.to_ascii_lowercase().contains("content-encoding"));
        assert!(
            head.to_ascii_lowercase()
                .contains("cache-control: no-store")
        );
        assert!(head.to_ascii_lowercase().contains("connection: close"));
        let length = content_length(&head);
        assert_eq!(length, body.len());
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains("relay.example"), "{text}");
        assert!(text.contains("\"incremental\":false"), "{text}");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let stored = value["expires"].as_u64().unwrap();
        let now = future_expires(0);
        assert!(stored <= now + MAX_TTL.as_secs());
        assert!(stored + 5 >= now + MAX_TTL.as_secs());

        let gzip_get = format!(
            "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: deflate, gzip\r\nConnection: close\r\n\r\n"
        );
        let (status, head, packed) = raw_exchange(addr, &gzip_get).await;
        assert_eq!(status, 200);
        assert!(head.to_ascii_lowercase().contains("content-encoding: gzip"));
        assert_eq!(content_length(&head), packed.len());
        assert_eq!(&packed[..2], &[0x1f, 0x8b]);
        let mut decoder = flate2::read::GzDecoder::new(packed.as_slice());
        let mut inflated = String::new();
        std::io::Read::read_to_string(&mut decoder, &mut inflated).unwrap();
        assert_eq!(inflated, text);

        let identity = format!(
            "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip;q=0, identity\r\nConnection: close\r\n\r\n"
        );
        let (_, identity_head, identity_body) = raw_exchange(addr, &identity).await;
        assert!(
            !identity_head
                .to_ascii_lowercase()
                .contains("content-encoding")
        );
        assert_eq!(identity_body, text.as_bytes());

        let page = format!(
            "GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nAccept-Language: en\r\nConnection: close\r\n\r\n"
        );
        let (status, head, body) = raw_exchange(addr, &page).await;
        assert_eq!(status, 200);
        assert!(!head.to_ascii_lowercase().contains("content-encoding"));
        let html = String::from_utf8(body).unwrap();
        assert!(html.starts_with("<!DOCTYPE html") || html.contains("<html"));
        assert!(html.contains("zniff share"));
        assert!(html.contains(&format!("/s/{id}/flows.json")));
        assert!(html.contains("relay.example"));

        let zh_page = format!(
            "GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAccept-Language: zh-CN\r\nConnection: close\r\n\r\n"
        );
        let html = String::from_utf8(raw_exchange(addr, &zh_page).await.2).unwrap();
        assert!(html.contains("zniff 分享"));

        let flow_body = r#"{"id":1,"response_body":"n"}"#;
        let early = sample_id(2);
        let early_put = format!(
            "PUT /s/{early}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
            flow_body.len()
        );
        assert_eq!(raw_exchange(addr, &early_put).await.0, 409);

        let body_put = format!(
            "PUT /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
            flow_body.len()
        );
        assert_eq!(raw_exchange(addr, &body_put).await.0, 204);
        let body_get = format!(
            "GET /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
        );
        let (status, head, body) = raw_exchange(addr, &body_get).await;
        assert_eq!(status, 200);
        assert!(!head.to_ascii_lowercase().contains("content-encoding"));
        assert_eq!(body, flow_body.as_bytes());

        let missing_body = format!(
            "GET /s/{id}/flows/9.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        );
        let (status, _, body) = raw_exchange(addr, &missing_body).await;
        assert_eq!(status, 404);
        assert_eq!(body, b"{}");

        let install = format!("GET /zniff HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        let (status, _, body) = raw_exchange(addr, &install).await;
        assert_eq!(status, 404);
        assert!(
            !body
                .windows(b"zniff CA".len())
                .any(|window| window == b"zniff CA")
        );

        assert_eq!(
            raw_exchange(
                addr,
                "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n"
            )
            .await
            .0,
            403
        );
        assert_eq!(
            raw_exchange(
                addr,
                "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nConnection: close\r\n\r\n"
            )
            .await
            .0,
            403
        );

        let huge = format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(raw_exchange(addr, &huge).await.0, 413);

        let stale = flows_json("old.example", 1, false);
        let stale_put = format!(
            "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stale}",
            stale.len()
        );
        assert_eq!(raw_exchange(addr, &stale_put).await.0, 400);

        let removed =
            format!("DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        assert_eq!(raw_exchange(addr, &removed).await.0, 401);
        let removed = format!(
            "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(raw_exchange(addr, &removed).await.0, 204);
        let gone = format!("GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        let (status, _, body) = raw_exchange(addr, &gone).await;
        assert_eq!(status, 404);
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("分享已结束") || page.contains("Share ended"));
        let again = format!(
            "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(raw_exchange(addr, &again).await.0, 204);

        for index in 0..SLOT_CAP {
            let slot = sample_id(100 + index as u32);
            let document = flows_json("cap.example", future_expires(30), false);
            let message = format!(
                "PUT /s/{slot}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
                document.len()
            );
            assert_eq!(raw_exchange(addr, &message).await.0, 204, "{index}");
        }
        let overflow = sample_id(1000);
        let document = flows_json("cap.example", future_expires(30), false);
        let message = format!(
            "PUT /s/{overflow}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        );
        assert_eq!(raw_exchange(addr, &message).await.0, 429);
        drop(relay);
    }

    #[tokio::test]
    async fn capture_push_follows_the_session_and_deletes_on_stop() {
        let relay = Relay::start("127.0.0.1:0".parse().unwrap(), "push-token").unwrap();
        let addr = relay.addr();
        let dir = std::env::temp_dir().join(format!("zniff-relay-push-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
        hub.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "push.example".into(),
            path: "/one".into(),
            url: "http://push.example/one".into(),
            request_headers: vec![("Accept".into(), "text/plain".into())],
        });
        let (id, _) = hub.begin_share(Duration::from_secs(60), "");
        let base = normalize_base(&format!("http://{addr}")).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&events);
        let handle = spawn_push(
            Arc::clone(&hub),
            id.clone(),
            base,
            "push-token".into(),
            move |event| {
                let label = match event {
                    PushEvent::Connected => "up".into(),
                    PushEvent::Failed(err) => format!("down {err}"),
                };
                seen.lock().unwrap().push(label);
            },
        );
        let get =
            format!("GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        let mut saw = false;
        for _ in 0..30 {
            let (status, _, body) = raw_exchange(addr, &get).await;
            if status == 200
                && body
                    .windows(b"push.example".len())
                    .any(|window| window == b"push.example")
            {
                saw = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(saw, "first snapshot was not pushed");

        hub.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "POST".into(),
            host: "second.example".into(),
            path: "/two".into(),
            url: "http://second.example/two".into(),
            request_headers: Vec::new(),
        });
        let mut saw_second = false;
        for _ in 0..40 {
            let (status, _, body) = raw_exchange(addr, &get).await;
            if status == 200
                && body
                    .windows(b"second.example".len())
                    .any(|window| window == b"second.example")
            {
                saw_second = true;
                let text = String::from_utf8_lossy(&body);
                assert!(text.contains("\"incremental\":false"), "{text}");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(saw_second, "later flow was not pushed");
        assert!(
            events.lock().unwrap().is_empty(),
            "a healthy push should not change the status: {:?}",
            events.lock().unwrap()
        );

        handle.stop();
        hub.end_share();
        let mut gone = false;
        for _ in 0..40 {
            if raw_exchange(addr, &get).await.0 == 404 {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(gone, "stop did not delete the relay share");
        let _ = std::fs::remove_dir_all(&dir);
        drop(relay);
    }

    #[tokio::test]
    async fn prefixed_relay_round_trip() {
        let relay = Relay::start_with_options(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            "tok",
            "",
            "/zniff-relay",
        )
        .unwrap();
        let addr = relay.addr();
        let base = normalize_base(&format!("http://{addr}/zniff-relay")).unwrap();
        let id = sample_id(11);
        let export = ShareExport {
            rev: 1,
            document: flows_json("prefixed.example", future_expires(600), false),
            bodies: Vec::new(),
        };
        let mut last_rev = None;
        let mut pushed_bodies = HashSet::new();
        let mut conn = None;
        push_export(
            &base,
            "tok",
            &id,
            &export,
            &mut last_rev,
            &mut pushed_bodies,
            &mut conn,
        )
        .await
        .unwrap();

        for path in ["/health", "/zniff-relay/health"] {
            let (status, _, body) = raw_exchange(
                addr,
                &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
            )
            .await;
            assert_eq!(status, 200, "{path}");
            assert_eq!(body, b"ok", "{path}");
        }

        let (status, _, html) = raw_exchange(
            addr,
            &format!(
                "GET /zniff-relay/s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        let html_str = String::from_utf8_lossy(&html);
        assert!(
            html_str.contains(&format!("/zniff-relay/s/{id}/flows.json")),
            "{html_str}"
        );

        let (status, _, json_body) = raw_exchange(
            addr,
            &format!(
                "GET /zniff-relay/s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&json_body).contains("prefixed.example"));

        let (status, _, _) = raw_exchange(
            addr,
            &format!("GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 404);

        delete_share(&base, "tok", &id).await.unwrap();
        let (status, _, _) = raw_exchange(
            addr,
            &format!(
                "GET /zniff-relay/s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 404);
        drop(relay);
    }

    fn content_length(head: &str) -> usize {
        head.lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap()
    }

    #[tokio::test]
    async fn push_export_reuses_keep_alive_connection_and_reconnects_when_closed() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let reqs = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);
        let reqs_srv = Arc::clone(&reqs);
        let srv = tokio::spawn(async move {
            // Connection #1 handles first batch (3 PUTs), then closes early after header of batch #2.
            let (mut s1, _) = listener.accept().await.unwrap();
            accepts_srv.fetch_add(1, Ordering::Relaxed);
            for _ in 0..3 {
                let mut pend = Vec::new();
                let (hbytes, rest) = read_header(&mut s1, &mut pend).await.unwrap();
                pend = rest;
                let head = parse_head(&hbytes).unwrap();
                assert!(read_upload(&mut s1, &head, &mut pend).await.is_ok());
                reqs_srv.fetch_add(1, Ordering::Relaxed);
                s1.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
                )
                .await
                .unwrap();
            }
            drop(s1);

            // Connection #2 serves retry transparently when s1 turns stale.
            let (mut s2, _) = listener.accept().await.unwrap();
            accepts_srv.fetch_add(1, Ordering::Relaxed);
            let mut pend = Vec::new();
            let (hbytes, rest) = read_header(&mut s2, &mut pend).await.unwrap();
            pend = rest;
            let head = parse_head(&hbytes).unwrap();
            assert!(read_upload(&mut s2, &head, &mut pend).await.is_ok());
            reqs_srv.fetch_add(1, Ordering::Relaxed);
            s2.write_all(
                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        });

        let base = normalize_base(&format!("http://{addr}")).unwrap();
        let id = sample_id(42);
        let export1 = ShareExport {
            rev: 1,
            document: flows_json("api.vicanso.dev", future_expires(600), false),
            bodies: vec![(1, "{}".into()), (2, "{}".into())],
        };
        let mut last_rev = None;
        let mut pushed_bodies = HashSet::new();
        let mut conn = None;
        push_export(
            &base,
            "tok",
            &id,
            &export1,
            &mut last_rev,
            &mut pushed_bodies,
            &mut conn,
        )
        .await
        .unwrap();
        assert!(conn.is_some());
        assert_eq!(accepts.load(Ordering::Relaxed), 1);
        assert_eq!(reqs.load(Ordering::Relaxed), 3);

        let export2 = ShareExport {
            rev: 2,
            document: flows_json("api.vicanso.dev", future_expires(600), false),
            bodies: Vec::new(),
        };
        push_export(
            &base,
            "tok",
            &id,
            &export2,
            &mut last_rev,
            &mut pushed_bodies,
            &mut conn,
        )
        .await
        .unwrap();
        assert!(conn.is_none());
        assert_eq!(accepts.load(Ordering::Relaxed), 2);
        assert_eq!(reqs.load(Ordering::Relaxed), 4);
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn relay_slot_caches_lazy_gzip_and_resets_on_new_put() {
        let relay = Relay::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), "tok").unwrap();
        let addr = relay.addr();
        let base = normalize_base(&format!("http://{addr}")).unwrap();
        let id = sample_id(43);
        let doc1 = flows_json("cdn.vicanso.dev", future_expires(600), false);
        let mut last_rev = None;
        let mut pushed = HashSet::new();
        let mut conn = None;
        push_export(
            &base,
            "tok",
            &id,
            &ShareExport {
                rev: 1,
                document: doc1,
                bodies: Vec::new(),
            },
            &mut last_rev,
            &mut pushed,
            &mut conn,
        )
        .await
        .unwrap();

        for _ in 0..2 {
            let (status, head, gz_body) = raw_exchange(
                addr,
                &format!(
                    "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            assert_eq!(status, 200);
            assert!(head.to_ascii_lowercase().contains("content-encoding: gzip"));
            let mut dec = flate2::read::GzDecoder::new(gz_body.as_slice());
            let mut plain = String::new();
            std::io::Read::read_to_string(&mut dec, &mut plain).unwrap();
            assert!(plain.contains("cdn.vicanso.dev"));
        }

        // Uploading a new revision must invalidate cached flows_gzip.
        let doc2 = flows_json("updated.vicanso.dev", future_expires(600), false);
        push_export(
            &base,
            "tok",
            &id,
            &ShareExport {
                rev: 2,
                document: doc2,
                bodies: Vec::new(),
            },
            &mut last_rev,
            &mut pushed,
            &mut conn,
        )
        .await
        .unwrap();
        let (status, _, gz_body2) = raw_exchange(
            addr,
            &format!(
                "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        let mut dec2 = flate2::read::GzDecoder::new(gz_body2.as_slice());
        let mut plain2 = String::new();
        std::io::Read::read_to_string(&mut dec2, &mut plain2).unwrap();
        assert!(plain2.contains("updated.vicanso.dev"));
        assert!(!plain2.contains("cdn.vicanso.dev"));
    }

    #[tokio::test]
    async fn relay_keep_alive_closes_on_4xx_and_drops_chunked_or_unbounded_client_conns() {
        let dir = std::env::temp_dir().join(format!("zniff-relay-ka-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
        let sync = hub.mobile_sync();
        let relay = Relay::start_with_mobile_sync(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            "tok",
            "",
            "",
            hub,
            sync,
        )
        .unwrap();
        let addr = relay.addr();

        // 1. Real relay server: 401 on /sync/flows before read_upload and 413 Content Too Large must force Connection: close.
        let mut s_401 = TcpStream::connect(addr).await.unwrap();
        s_401
            .write_all(
                b"POST /sync/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer wrong\r\nContent-Length: 64\r\nConnection: keep-alive\r\n\r\n",
            )
            .await
            .unwrap();
        let mut buf_401 = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), s_401.read_to_end(&mut buf_401))
            .await
            .unwrap()
            .unwrap();
        let head_401 = String::from_utf8_lossy(&buf_401);
        assert!(head_401.starts_with("HTTP/1.1 401"), "{head_401}");
        assert!(
            head_401.to_ascii_lowercase().contains("connection: close"),
            "{head_401}"
        );

        let id = sample_id(44);
        let mut s_413 = TcpStream::connect(addr).await.unwrap();
        s_413
            .write_all(
                format!(
                    "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                    MAX_BODY + 1
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut buf_413 = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), s_413.read_to_end(&mut buf_413))
            .await
            .unwrap()
            .unwrap();
        let head_413 = String::from_utf8_lossy(&buf_413);
        assert!(head_413.starts_with("HTTP/1.1 413"), "{head_413}");
        assert!(
            head_413.to_ascii_lowercase().contains("connection: close"),
            "{head_413}"
        );

        // 2. Client `put_keep_alive` must drop conn on Transfer-Encoding / unknown-length / 4xx and use clean socket next time.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = listener.local_addr().unwrap();
        let mock_srv = tokio::spawn(async move {
            // Conn #1 returns Transfer-Encoding: chunked without Content-Length; client must NOT reuse Conn #1.
            let (mut c1, _) = listener.accept().await.unwrap();
            let mut p1 = Vec::new();
            let (hb1, rest1) = read_header(&mut c1, &mut p1).await.unwrap();
            p1 = rest1;
            let h1 = parse_head(&hb1).unwrap();
            assert!(read_upload(&mut c1, &h1, &mut p1).await.is_ok());
            c1.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n2\r\nok\r\n0\r\n\r\n",
            )
            .await
            .unwrap();

            // Conn #2 returns 500 with Content-Length: 0 + keep-alive; client must NOT retain non-2xx conn.
            let (mut c2, _) = listener.accept().await.unwrap();
            let mut p2 = Vec::new();
            let (hb2, rest2) = read_header(&mut c2, &mut p2).await.unwrap();
            p2 = rest2;
            let h2 = parse_head(&hb2).unwrap();
            assert!(read_upload(&mut c2, &h2, &mut p2).await.is_ok());
            c2.write_all(
                b"HTTP/1.1 500 Server Error\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
            )
            .await
            .unwrap();

            // Conn #3 returns clean 204 keep-alive.
            let (mut c3, _) = listener.accept().await.unwrap();
            let mut p3 = Vec::new();
            let (hb3, rest3) = read_header(&mut c3, &mut p3).await.unwrap();
            p3 = rest3;
            let h3 = parse_head(&hb3).unwrap();
            assert!(read_upload(&mut c3, &h3, &mut p3).await.is_ok());
            c3.write_all(
                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
            )
            .await
            .unwrap();
        });

        let base = normalize_base(&format!("http://{mock_addr}")).unwrap();
        let mut conn = None;
        put_keep_alive(
            &base,
            "tok",
            "/s/a/flows.json",
            b"{}",
            "application/json",
            &mut conn,
        )
        .await
        .unwrap();
        assert!(conn.is_none(), "chunked response must drop cached conn");

        let err = put_keep_alive(
            &base,
            "tok",
            "/s/a/flows.json",
            b"{}",
            "application/json",
            &mut conn,
        )
        .await
        .unwrap_err();
        assert_eq!(err.status, 500);
        assert!(conn.is_none(), "non-2xx response must drop cached conn");

        put_keep_alive(
            &base,
            "tok",
            "/s/a/flows.json",
            b"{}",
            "application/json",
            &mut conn,
        )
        .await
        .unwrap();
        assert!(conn.is_some());
        mock_srv.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
