//! Operator console for a headless zniff, including the Docker image.
//!
//! The browser talks only to this HTTP server. The capture proxy is a second
//! socket (`listen_port`, default 8877) and is bound only after the console
//! starts capture. This server never accepts CONNECT and never forwards.

use std::io::{ErrorKind, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::ca::Ca;
use crate::proxy::{
    BreakDecision, BreakSide, Capture, Hub, HubDesktopExt, ReplayOverride, new_desktop_hub,
};
use crate::session::{self, Direction, Flow};
use crate::share::prefers_zh;

const WEB_DEFAULT_PORT: u16 = 8080;
const HEADER_CAP: usize = 16 * 1024;
const BODY_CAP: usize = 8 * 1024;
/// Rules, HAR, and replay bodies. The small cap still applies to capture and clear.
const HUB_BODY_CAP: usize = 1024 * 1024;
const LIST_CAP: usize = 400;
const PREVIEW_CAP: usize = 256 * 1024;
const MAX_STATE_WAIT_MS: u64 = 8_000;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(15);
const LAN_CACHE_TTL: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const SYSTEM_WEB_ROOT: &str = "/usr/share/zniff/web";
/// Default relay port for `zniff --web --relay`.
pub const RELAY_DEFAULT_PORT: u16 = 8879;
/// Console credential when `--web-auth` is absent.
pub const WEB_AUTH_ENV: &str = "ZNIFF_WEB_AUTH";
/// URL path prefix for `zniff --web`.
pub const WEB_PREFIX_ENV: &str = "ZNIFF_WEB_PREFIX";
/// Wait before answering a console request with a missing or wrong credential.
const AUTH_DENY_DELAY: Duration = Duration::from_millis(300);

pub struct WebSettings {
    pub web_bind: IpAddr,
    pub web_port: u16,
    pub capture_bind: IpAddr,
    pub capture_port: u16,
    /// `--no-capture`: the console may never open the capture port.
    pub no_capture: bool,
    /// Normalized `--web-prefix` when passed.
    pub web_prefix: Option<String>,
    /// `--web-auth` as typed. [`crate::relay::resolve_basic_credential`] adds env and config.
    pub web_auth: Option<String>,
    /// Present with `--relay`: a relay listener in the same process.
    pub relay: Option<RelayListen>,
    /// Repeatable `--reverse <route>` entries for immediate reverse-proxy MITM startup.
    pub reverse_routes: Vec<String>,
    /// `--reverse-port <port>` override.
    pub reverse_port: Option<u16>,
    /// `--reverse-bind <ip>` override.
    pub reverse_bind: Option<IpAddr>,
}

/// Relay listener started next to the console by `zniff --web --relay`.
pub struct RelayListen {
    pub bind: IpAddr,
    pub port: u16,
    /// `--token` as typed. Falls back to `relay_token` in `config.toml`.
    pub token: Option<String>,
    /// `--view-auth` as typed.
    pub view_auth: Option<String>,
    /// Normalized `--relay-prefix` when passed.
    pub prefix: Option<String>,
}

impl RelayListen {
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::new(self.bind, self.port)
    }
}

impl WebSettings {
    pub fn web_addr(&self) -> SocketAddr {
        SocketAddr::new(self.web_bind, self.web_port)
    }
}

/// `--web` flags. `config_port` is the capture port when `--port` is omitted.
/// Parsing does not open any socket. `--relay` adds a relay listener on
/// `--relay-port` (default 8879); the three ports must differ.
pub fn cli_settings(args: &[String], config_port: u16) -> std::result::Result<WebSettings, String> {
    let mut web_port = None;
    let mut web_bind = None;
    let mut capture_port = None;
    let mut capture_bind = None;
    let mut no_capture = false;
    let mut web_prefix = None;
    let mut web_auth = None;
    let mut relay = false;
    let mut relay_port = None;
    let mut relay_bind = None;
    let mut relay_prefix = None;
    let mut token = None;
    let mut view_auth = None;
    let mut reverse_routes: Vec<String> = Vec::new();
    let mut reverse_port: Option<u16> = None;
    let mut reverse_bind: Option<IpAddr> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(rest) = arg.strip_prefix("--web-port=") {
            web_port = Some(parse_port(rest)?);
        } else if arg == "--web-port" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少网页端口".to_string())?;
            web_port = Some(parse_port(next)?);
        } else if let Some(rest) = arg.strip_prefix("--web-bind=") {
            web_bind = Some(parse_bind(rest)?);
        } else if arg == "--web-bind" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少网页地址".to_string())?;
            web_bind = Some(parse_bind(next)?);
        } else if let Some(rest) = arg.strip_prefix("--web-prefix=") {
            web_prefix = Some(crate::relay::normalize_web_prefix(rest, "--web-prefix")?);
        } else if arg == "--web-prefix" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少网页路径前缀 (--web-prefix </path>)".to_string())?;
            web_prefix = Some(crate::relay::normalize_web_prefix(next, "--web-prefix")?);
        } else if let Some(rest) = arg.strip_prefix("--port=") {
            capture_port = Some(parse_port(rest)?);
        } else if arg == "--port" || arg == "-p" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少抓包端口".to_string())?;
            capture_port = Some(parse_port(next)?);
        } else if let Some(rest) = arg.strip_prefix("--bind=") {
            capture_bind = Some(parse_bind(rest)?);
        } else if arg == "--bind" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少抓包地址".to_string())?;
            capture_bind = Some(parse_bind(next)?);
        } else if arg == "--relay" {
            relay = true;
        } else if arg == "--no-capture" {
            no_capture = true;
        } else if let Some(rest) = arg.strip_prefix("--relay-port=") {
            relay_port = Some(parse_port(rest)?);
        } else if arg == "--relay-port" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少中继端口".to_string())?;
            relay_port = Some(parse_port(next)?);
        } else if let Some(rest) = arg.strip_prefix("--relay-bind=") {
            relay_bind = Some(parse_bind(rest)?);
        } else if arg == "--relay-bind" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少中继地址".to_string())?;
            relay_bind = Some(parse_bind(next)?);
        } else if let Some(rest) = arg.strip_prefix("--relay-prefix=") {
            relay_prefix = Some(crate::relay::normalize_relay_prefix(
                rest,
                "--relay-prefix",
            )?);
        } else if arg == "--relay-prefix" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少中继路径前缀 (--relay-prefix </path>)".to_string())?;
            relay_prefix = Some(crate::relay::normalize_relay_prefix(
                next,
                "--relay-prefix",
            )?);
        } else if let Some(rest) = arg.strip_prefix("--token=") {
            token = Some(rest.to_string());
        } else if arg == "--token" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少中转密钥".to_string())?;
            token = Some(next.clone());
        } else if let Some(rest) = arg.strip_prefix("--view-auth=") {
            view_auth = Some(rest.to_string());
        } else if arg == "--view-auth" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少观看认证 (--view-auth <user:pass>)".to_string())?;
            view_auth = Some(next.clone());
        } else if let Some(rest) = arg.strip_prefix("--web-auth=") {
            web_auth = Some(rest.to_string());
        } else if arg == "--web-auth" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少操作台认证 (--web-auth <user:pass>)".to_string())?;
            web_auth = Some(next.clone());
        } else if let Some(rest) = arg.strip_prefix("--reverse=") {
            reverse_routes.push(rest.to_string());
        } else if arg == "--reverse" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少反向代理路由 (--reverse <url 或 host=url>)".to_string())?;
            reverse_routes.push(next.clone());
        } else if let Some(rest) = arg.strip_prefix("--reverse-port=") {
            reverse_port = Some(parse_port(rest)?);
        } else if arg == "--reverse-port" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少反向代理端口 (--reverse-port <port>)".to_string())?;
            reverse_port = Some(parse_port(next)?);
        } else if let Some(rest) = arg.strip_prefix("--reverse-bind=") {
            reverse_bind = Some(parse_bind(rest)?);
        } else if arg == "--reverse-bind" {
            index += 1;
            let next = args
                .get(index)
                .ok_or_else(|| "缺少反向代理监听地址 (--reverse-bind <ip>)".to_string())?;
            reverse_bind = Some(parse_bind(next)?);
        } else if arg == "--data-dir" || arg == "--proxy-auth" {
            index += 1;
        }
        index += 1;
    }
    let web_port = web_port.unwrap_or(WEB_DEFAULT_PORT);
    let capture_port = capture_port.unwrap_or(config_port);
    if !relay
        && (relay_port.is_some()
            || relay_bind.is_some()
            || relay_prefix.is_some()
            || view_auth.is_some())
    {
        return Err(
            "--relay-port、--relay-bind、--relay-prefix、--view-auth 要和 --relay 一起用"
                .to_string(),
        );
    }
    if no_capture && !relay && reverse_routes.is_empty() {
        return Err(
            "--no-capture 只用于中继或反向代理：zniff --web --relay --no-capture 或 zniff --web --reverse <url> --no-capture"
                .to_string(),
        );
    }
    if web_port == capture_port && !no_capture {
        return Err(format!("网页端口和抓包端口都是 {web_port}，请换一个"));
    }
    let relay = relay.then(|| RelayListen {
        bind: relay_bind.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        port: relay_port.unwrap_or(RELAY_DEFAULT_PORT),
        token,
        view_auth,
        prefix: relay_prefix,
    });
    if let Some(relay) = &relay {
        if relay.port == web_port {
            return Err(format!("中继端口和网页端口都是 {web_port}，请换一个"));
        }
        if !no_capture && relay.port == capture_port {
            return Err(format!("中继端口和抓包端口都是 {capture_port}，请换一个"));
        }
    }
    if !reverse_routes.is_empty() {
        let _ = crate::web_reverse_api::parse_reverse_cli_routes(&reverse_routes)?;
    }
    if !reverse_routes.is_empty() || reverse_port.is_some() {
        let r_port = reverse_port.unwrap_or(crate::reverse_proxy::REVERSE_DEFAULT_PORT);
        if r_port == web_port {
            return Err(format!("反向代理端口和网页端口都是 {web_port}，请换一个"));
        }
        if !no_capture && r_port == capture_port {
            return Err(format!(
                "反向代理端口和抓包端口都是 {capture_port}，请换一个"
            ));
        }
        if let Some(relay) = &relay
            && relay.port == r_port
        {
            return Err(format!("反向代理端口和中继端口都是 {r_port}，请换一个"));
        }
    }
    Ok(WebSettings {
        web_bind: web_bind.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        web_port,
        capture_bind: capture_bind.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        capture_port,
        no_capture,
        web_prefix,
        web_auth,
        relay,
        reverse_routes,
        reverse_port,
        reverse_bind,
    })
}

/// Serves the console until Ctrl-C. Capture stays closed until the page starts it.
/// Does not change the system proxy and does not read `capturing` from config.
pub fn run_cli(args: &[String], config_port: u16) -> i32 {
    let settings = match cli_settings(args, config_port) {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let ca = match Ca::open_default() {
        Ok(ca) => Arc::new(ca),
        Err(err) => {
            eprintln!("zniff web 没有打开证书: {err:#}");
            return 1;
        }
    };
    let hub = match new_desktop_hub(ca) {
        Ok(hub) => Arc::new(hub),
        Err(err) => {
            eprintln!("zniff web 没有准备好: {err:#}");
            return 1;
        }
    };
    // The server process applies saved rules. It does not write `capturing`
    // and it does not change the system proxy. Tests call `WebServer::start`
    // directly and do not load this file.
    let dev_mode = crate::config::is_dev_mode();
    let data_dir = crate::ca::data_dir();
    let (loaded, config_err) = crate::config::load_mode_ext(&data_dir, dev_mode);
    if !loaded.external_ca.is_empty() {
        match crate::external_ca::load_trusted_candidate(&loaded.external_ca) {
            Ok(ext) => {
                if let Err(err) = hub.ca.switch_to_external(ext) {
                    eprintln!(
                        "zniff web: 复用外部证书 {} 失败，已使用内置证书: {err:#}",
                        loaded.external_ca
                    );
                }
            }
            Err(err) => {
                eprintln!(
                    "zniff web: 外部证书 {} 不可用，已使用内置证书: {err:#}",
                    loaded.external_ca
                );
            }
        }
    }
    if let Some(err) = &config_err {
        let cfg_path = crate::config::config_path_for(&data_dir, dev_mode);
        eprintln!(
            "zniff web: 配置文件 {} 格式错误，已使用默认配置（原文件已保留）: {err}",
            cfg_path.display()
        );
    }
    hub.set_bypass(&loaded.bypass_hosts);
    hub.set_rules(&loaded.rules);
    hub.set_rule_groups(&loaded.rule_groups);
    hub.set_scripts(&loaded.scripts);
    hub.set_upstream(&loaded.upstream_proxy);
    hub.set_timeouts(loaded.timeouts);
    let allow = crate::config::runtime_allow_hosts(&loaded.allow_hosts);
    hub.configure_allow_hosts(&allow.text, allow.strict, allow.locked);
    hub.set_proxy_auth(&crate::config::runtime_proxy_auth(&loaded.proxy_auth));
    hub.set_rules_enabled(loaded.rules_enabled);
    hub.set_breaks_enabled(loaded.breaks_enabled);
    hub.set_show_tunnel_failures(loaded.show_tunnel_failures);
    hub.set_relay_ingress(loaded.relay_accept, &loaded.relay_token);
    let env_web_auth = std::env::var(WEB_AUTH_ENV).ok();
    let web_auth = match crate::relay::resolve_basic_credential(
        settings.web_auth.as_deref(),
        env_web_auth.as_deref(),
        &loaded.web_auth,
        "--web-auth",
    ) {
        Ok(web_auth) => web_auth,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let env_web_prefix = std::env::var(WEB_PREFIX_ENV).ok();
    let web_prefix = match crate::relay::resolve_prefix(
        settings.web_prefix.as_deref(),
        env_web_prefix.as_deref(),
        "--web-prefix",
        false,
    ) {
        Ok(prefix) => prefix,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let relay = match &settings.relay {
        Some(listen) => match start_relay(listen, &loaded) {
            Ok(relay) => Some(relay),
            Err(code) => return code,
        },
        None => None,
    };
    let mut blocked_ports = vec![settings.web_port];
    if !settings.no_capture {
        blocked_ports.push(settings.capture_port);
    }
    if let Some(ref r) = relay {
        blocked_ports.push(r.addr().port());
    }
    let reverse_slot = match crate::web_reverse_api::init_reverse_for_web_cli(
        &settings.reverse_routes,
        settings.reverse_port,
        settings.reverse_bind,
        &blocked_ports,
        &loaded,
        &hub,
    ) {
        Ok(slot) => slot,
        Err(code) => return code,
    };
    let mut prefs = WebPrefs::from_loaded(&loaded, data_dir, dev_mode);
    prefs.web_auth = web_auth.clone();
    prefs.web_prefix = web_prefix.clone();
    prefs.no_capture = settings.no_capture;
    let web_root = packaged_web_root();
    match &web_root {
        Some(dir) => println!("界面目录 {}", dir.display()),
        None => eprintln!("没有共用界面，这次是简易操作台。在仓库根目录运行 make web-ui。"),
    }
    let started = WebServer::start_with_runtime(
        settings.web_addr(),
        hub.clone(),
        settings.capture_bind,
        settings.capture_port,
        web_root,
        prefs,
        Some(reverse_slot),
    );
    let server = match started {
        Ok(server) => server,
        Err(err) => {
            eprintln!("zniff web 没有绑上 {}: {err}", settings.web_addr());
            return 1;
        }
    };
    if web_prefix.is_empty() {
        println!("zniff web listening on http://{}", server.addr());
    } else {
        println!(
            "zniff web listening on http://{}{}/",
            server.addr(),
            web_prefix
        );
    }
    if settings.no_capture {
        println!("已禁用正向抓包 (--no-capture)：这个进程不会打开抓包端口");
    } else {
        println!("抓包端口 {} 在页面里开始之后才打开", settings.capture_port);
        if hub.allow_hosts_denies_all() {
            eprintln!(
                "警告：严格域名限制已开启且未配置允许域名，所有代理请求均将返回 403；请设置 --allow-hosts / {} 或在控制台底栏「安全」中配置（全部放行可填 *）",
                crate::config::ALLOW_HOSTS_ENV,
            );
        }
    }
    if web_auth.is_empty() {
        if !settings.web_bind.is_loopback() {
            eprintln!(
                "警告：操作台绑在 {} 但没有设置 --web-auth / {WEB_AUTH_ENV}，能连上这个端口的人都能看抓到的正文、改规则和重放",
                settings.web_addr()
            );
        }
    } else {
        println!(
            "操作台需要 HTTP Basic 认证。Basic 在 HTTP 上是明文，公网部署请在前面加 HTTPS 反向代理"
        );
    }
    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        runtime.block_on(async {
            let _ = tokio::signal::ctrl_c().await;
        });
    }
    drop(server);
    drop(relay);
    0
}

/// Starts the `--web --relay` listener. Errors are printed; the `Err` value is
/// the exit code.
fn start_relay(
    listen: &RelayListen,
    loaded: &crate::config::Config,
) -> std::result::Result<crate::relay::Relay, i32> {
    let token = crate::relay::usable_token(
        listen
            .token
            .as_deref()
            .unwrap_or(loaded.relay_token.as_str()),
    );
    if token.is_empty() {
        eprintln!(
            "需要中转密钥。用法: zniff --web --relay --token <secret> [--relay-port N] [--view-auth <user:pass>]"
        );
        return Err(2);
    }
    let env_view_auth = std::env::var(crate::relay::VIEW_AUTH_ENV).ok();
    let view_auth = crate::relay::resolve_view_auth(
        listen.view_auth.as_deref(),
        env_view_auth.as_deref(),
        &loaded.relay_view_auth,
    )
    .map_err(|message| {
        eprintln!("{message}");
        2
    })?;
    let env_prefix = std::env::var(crate::relay::PREFIX_ENV).ok();
    let relay_prefix = crate::relay::resolve_prefix(
        listen.prefix.as_deref(),
        env_prefix.as_deref(),
        "--relay-prefix",
        true,
    )
    .map_err(|message| {
        eprintln!("{message}");
        2
    })?;
    let relay =
        crate::relay::Relay::start_with_options(listen.addr(), &token, &view_auth, &relay_prefix)
            .map_err(|err| {
            eprintln!("zniff relay 没有绑上 {}: {err}", listen.addr());
            1
        })?;
    println!(
        "zniff relay listening on http://{}{}",
        relay.addr(),
        relay_prefix
    );
    crate::relay::print_view_auth_notice(&view_auth);
    Ok(relay)
}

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
    fn start_with(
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

    fn start_with_prefs(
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

    fn start_with_runtime(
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

#[derive(Clone, Default)]
struct WebPrefs {
    config_dir: Option<PathBuf>,
    dev_mode: bool,
    active_profile: String,
    filter: String,
    saved_profiles: Vec<crate::config::SavedProfile>,
    profile_history: Vec<crate::config::SavedProfile>,
    redact_export: bool,
    redact_strict: bool,
    redact_fields: String,
    relay_url: String,
    /// `user:pass` every console request must send as HTTP Basic. Empty: open.
    web_auth: String,
    /// Normalized URL path prefix (empty or `/...`).
    web_prefix: String,
    /// Refuse to start capture (`--web --relay --no-capture`).
    no_capture: bool,
}

impl WebPrefs {
    fn from_loaded(loaded: &crate::config::Config, config_dir: PathBuf, dev_mode: bool) -> Self {
        Self {
            config_dir: Some(config_dir),
            dev_mode,
            active_profile: loaded.active_profile.clone(),
            filter: loaded.filter.clone(),
            saved_profiles: loaded.saved_profiles.clone(),
            profile_history: loaded.profile_history.clone(),
            redact_export: loaded.redact_export,
            redact_strict: loaded.redact_strict,
            redact_fields: loaded.redact_fields.clone(),
            relay_url: loaded.relay_url.clone(),
            web_auth: String::new(),
            web_prefix: String::new(),
            no_capture: false,
        }
    }
}

struct CachedLanInfo {
    fetched_at: Instant,
    lan_addrs: Vec<LanAddrBody>,
    routed_v4: Option<String>,
}

struct Slot {
    hub: Arc<Hub>,
    capture: Option<Capture>,
    capture_ip: IpAddr,
    capture_port: u16,
    web_port: u16,
    error: String,
    relay_push: Option<crate::relay::PushHandle>,
    reverse: crate::web_reverse_api::ReverseSlotState,
    /// Pre-canonicalized packaged nsh page root. `None` keeps the small HTML console.
    web_root: Option<PathBuf>,
    prefs: WebPrefs,
    prefs_rev: u64,
    lan_cache: Option<CachedLanInfo>,
}

#[derive(Serialize)]
struct StateRuntime {
    capturing: bool,
    listen: String,
    listen_port: u16,
    listen_all: bool,
    flows: usize,
    error: String,
    share_id: String,
    generation: u64,
    session_rev: u64,
    prefs_rev: u64,
    paused: Option<PausedBody>,
    paused_queue: Vec<PausedBody>,
    allow_denied_total: u64,
    allow_denied_hosts: Vec<(String, u64)>,
    lan_addrs: Vec<LanAddrBody>,
    routed_v4: Option<String>,
    paired_devices_count: usize,
    paired_devices: Vec<crate::mobile_sync::PairedDevicePublic>,
}

#[derive(Clone, Serialize)]
struct LanAddrBody {
    name: String,
    ip: String,
}

#[derive(Serialize)]
struct StateBody {
    #[serde(flatten)]
    runtime: StateRuntime,
    prefs: PrefsBody,
}

#[derive(Serialize)]
struct StateLiteBody {
    #[serde(flatten)]
    runtime: StateRuntime,
    prefs: PrefsLiteBody,
}

#[derive(Serialize)]
struct PausedBody {
    id: u64,
    side: &'static str,
}

#[derive(Serialize)]
struct PrefsBody {
    bypass: String,
    rules: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rule_groups: Vec<crate::config::RuleGroup>,
    scripts: Vec<crate::script_spec::ScriptConfig>,
    script_summaries: Vec<crate::script_spec::ScriptSummary>,
    upstream: String,
    proxy_auth: String,
    allow_hosts: String,
    allow_hosts_strict: bool,
    allow_hosts_locked: bool,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnels: bool,
    relay_accept: bool,
    relay_url: String,
    timeouts: crate::config::ProxyTimeouts,
    active_profile: String,
    filter: String,
    saved_profiles: Vec<crate::config::SavedProfile>,
    profile_history: Vec<crate::config::SavedProfile>,
    redact_export: bool,
    redact_strict: bool,
    redact_fields: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_error: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    config_path: String,
}

#[derive(Serialize)]
struct PrefsLiteBody {
    proxy_auth: String,
    allow_hosts: String,
    allow_hosts_strict: bool,
    allow_hosts_locked: bool,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnels: bool,
    relay_accept: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_error: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    config_path: String,
}

struct Head {
    method: String,
    target: String,
    http_11: bool,
    headers: Vec<(String, String)>,
}

struct Reply {
    status: u16,
    reason: &'static str,
    content_type: std::borrow::Cow<'static, str>,
    attachment: Option<String>,
    location: Option<String>,
    encoding: Option<&'static str>,
    vary_encoding: bool,
    cache_control: &'static str,
    body: Vec<u8>,
}

async fn serve_one(mut socket: TcpStream, slot: Arc<Mutex<Slot>>) -> Result<()> {
    let mut pending = Vec::new();
    let mut first = true;
    loop {
        let Some(head_bytes) = read_header_buffered(&mut socket, &mut pending, first).await? else {
            break;
        };
        first = false;
        let (is_head, reply, keep_alive) = match parse_head(&head_bytes) {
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

fn request_has_body(head: &Head) -> bool {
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

fn web_pair_ctx(slot: &Slot) -> crate::web_mobile_sync::WebPairCtx {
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

async fn route(
    socket: &mut TcpStream,
    head: &Head,
    pending: &mut Vec<u8>,
    slot: &Mutex<Slot>,
) -> (Reply, bool) {
    if head.method.eq_ignore_ascii_case("CONNECT") || head.target.contains("://") {
        return (text(403, "Forbidden", "web server does not proxy"), false);
    }
    let clean_nobody = !request_has_body(head);
    let raw_path = head.target.split('?').next().unwrap_or("/");
    let (web_root, web_prefix) = {
        let guard = lock(slot);
        (guard.web_root.clone(), guard.prefs.web_prefix.clone())
    };
    let path = if web_prefix.is_empty() {
        raw_path
    } else if let Some(rest_path) = raw_path.strip_prefix(web_prefix.as_str())
        && rest_path.starts_with('/')
    {
        rest_path
    } else {
        return (text(404, "Not Found", "not found"), clean_nobody);
    };
    let method = head.method.as_str();
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        if path == "/" {
            if let Some(file) =
                static_reply(path, web_root.as_deref(), header(head, "accept-encoding"))
            {
                return (file, clean_nobody);
            }
            let zh = prefers_zh(header(head, "accept-language"));
            return (html(200, "OK", page(zh).into_bytes()), clean_nobody);
        }
        if path == "/api/state" {
            let lite = matches!(query_value(&head.target, "lite").as_str(), "1" | "true");
            let since_gen =
                query_value_opt(&head.target, "since_gen").and_then(|raw| raw.parse::<u64>().ok());
            let since_rev =
                query_value_opt(&head.target, "since_rev").and_then(|raw| raw.parse::<u64>().ok());
            let wait_ms = query_value_opt(&head.target, "wait_ms")
                .and_then(|raw| raw.parse::<u64>().ok())
                .unwrap_or(if since_gen.is_some() && since_rev.is_some() {
                    MAX_STATE_WAIT_MS
                } else {
                    0
                })
                .min(MAX_STATE_WAIT_MS);
            if method.eq_ignore_ascii_case("GET")
                && let (Some(sg), Some(sr)) = (since_gen, since_rev)
                && wait_ms > 0
            {
                let mut rx = {
                    let guard = lock(slot);
                    guard.hub.subscribe_state()
                };
                let _ = tokio::time::timeout(Duration::from_millis(wait_ms), async {
                    loop {
                        {
                            let guard = lock(slot);
                            let cur_gen = guard.hub.generation();
                            let cur_rev = guard.hub.with_session(|s| s.rev());
                            if cur_gen != sg || cur_rev != sr {
                                break;
                            }
                        }
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                })
                .await;
            }
            let mut slot = lock(slot);
            let value = if lite {
                state_lite_value(&mut slot)
            } else {
                state_value(&mut slot)
            };
            return (json_reply(200, "OK", &value), clean_nobody);
        }
        if path == "/api/hub" {
            let slot = lock(slot);
            let denied = slot.hub.allow_denied_summary();
            let payload = json!({
                "generation": slot.hub.generation(),
                "allow_hosts": slot.hub.allow_hosts_text(),
                "allow_hosts_strict": slot.hub.allow_hosts_strict(),
                "allow_hosts_locked": slot.hub.allow_hosts_locked(),
                "allow_denied_total": denied.total,
                "allow_denied_hosts": denied.hosts,
            });
            return (json_reply(200, "OK", &payload), clean_nobody);
        }
        if path == "/api/flows" {
            let filter = query_value(&head.target, "filter");
            let hub = Arc::clone(&lock(slot).hub);
            return (
                json_reply(200, "OK", &flow_list(&hub, &filter)),
                clean_nobody,
            );
        }
        if path == "/api/export.har" {
            let filter = query_value(&head.target, "filter");
            let (hub, redact) = {
                let guard = lock(slot);
                (
                    Arc::clone(&guard.hub),
                    redact_options_for_target(&guard.prefs, &head.target),
                )
            };
            return (export_har_reply(&hub, &filter, &redact), clean_nobody);
        }
        if path == "/api/export.openapi.json" || path == "/api/export.openapi.yaml" {
            let filter = query_value(&head.target, "filter");
            let yaml = path.ends_with(".yaml");
            let (hub, redact) = {
                let guard = lock(slot);
                (
                    Arc::clone(&guard.hub),
                    redact_options_for_target(&guard.prefs, &head.target),
                )
            };
            return (
                export_openapi_reply(&hub, &filter, &redact, yaml),
                clean_nobody,
            );
        }
        if let Some(format) = match path {
            "/api/export.postman" => Some(crate::collections::CollectionFormat::Postman),
            "/api/export.bruno" => Some(crate::collections::CollectionFormat::Bruno),
            "/api/export.http" => Some(crate::collections::CollectionFormat::Http),
            _ => None,
        } {
            let filter = query_value(&head.target, "filter");
            let (hub, redact) = {
                let guard = lock(slot);
                (
                    Arc::clone(&guard.hub),
                    redact_options_for_target(&guard.prefs, &head.target),
                )
            };
            return (
                export_collection_reply(&hub, &filter, &redact, format),
                clean_nobody,
            );
        }
        if path == "/api/export.html" {
            let filter = query_value(&head.target, "filter");
            let zh_override = query_value(&head.target, "zh");
            let lang_override = query_value(&head.target, "lang");
            let zh = match (zh_override.as_str(), lang_override.as_str()) {
                ("1" | "true", _) | (_, "zh") => true,
                ("0" | "false", _) | (_, "en") => false,
                _ => prefers_zh(header(head, "accept-language")),
            };
            let (hub, redact) = {
                let guard = lock(slot);
                (
                    Arc::clone(&guard.hub),
                    redact_options_for_target(&guard.prefs, &head.target),
                )
            };
            return (export_html_reply(&hub, &filter, &redact, zh), clean_nobody);
        }
        if let Some(rest_flow) = path.strip_prefix("/api/flows/") {
            if let Some(id_str) = rest_flow.strip_suffix("/body")
                && let Ok(id) = id_str.parse::<u64>()
            {
                let (hub, redact) = {
                    let guard = lock(slot);
                    (
                        Arc::clone(&guard.hub),
                        redact_options_for_target(&guard.prefs, &head.target),
                    )
                };
                return (flow_body_reply(&hub, id, &redact), clean_nobody);
            }
            if let Ok(id) = rest_flow.parse::<u64>() {
                let hub = Arc::clone(&lock(slot).hub);
                crate::web_mobile_sync::request_deferred_mobile_body_if_missing(&hub, id);
                let reply = match flow_detail(&hub, id).await {
                    Some(value) => json_reply(200, "OK", &value),
                    None => json_reply(404, "Not Found", &json!({"error": "not found"})),
                };
                return (reply, clean_nobody);
            }
        }
        if let Some((status, reason, body)) = crate::web_mobile_sync::route_get(
            &lock(slot).hub.clone(),
            path,
            header(head, "authorization"),
        ) {
            return (raw_json_reply(status, reason, body), clean_nobody);
        }
        if path == "/api/layouts" {
            return (web_layouts_get(slot), clean_nobody);
        }
        if path == "/api/scripts" {
            let (status, reason, value) =
                crate::web_scripts_api::web_scripts_get(web_scripts_ctx(slot));
            return (json_reply(status, reason, &value), clean_nobody);
        }
        if path == "/api/reverse" {
            let guard = lock(slot);
            let (status, reason, value) =
                crate::web_reverse_api::web_reverse_get(&guard.reverse, &guard.hub);
            return (json_reply(status, reason, &value), clean_nobody);
        }
        if let Some(file) = static_reply(path, web_root.as_deref(), header(head, "accept-encoding"))
        {
            return (file, clean_nobody);
        }
        return (text(404, "Not Found", "not found"), clean_nobody);
    }
    if method.eq_ignore_ascii_case("POST") {
        let authed_device = if crate::web_mobile_sync::requires_bearer_precheck(path) {
            let sync = lock(slot).hub.mobile_sync();
            let Some(device) = sync.authenticate_bearer(header(head, "authorization")) else {
                return (
                    raw_json_reply(
                        401,
                        "Unauthorized",
                        br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                    ),
                    false,
                );
            };
            Some(device)
        } else {
            None
        };
        let cap = if let Some(sync_cap) = crate::web_mobile_sync::post_body_cap(path) {
            sync_cap
        } else if path == "/api/hub"
            || path == "/api/layouts"
            || path == "/api/scripts"
            || path == "/api/reverse"
        {
            HUB_BODY_CAP
        } else {
            BODY_CAP
        };
        let body = match read_body(socket, head, pending, cap).await {
            Ok(body) => body,
            Err(reply) => return (*reply, false),
        };
        if path == "/api/capture" {
            let value = match serde_json::from_slice::<Value>(&body) {
                Ok(value) => value,
                Err(_) => return (text(400, "Bad Request", "need JSON"), true),
            };
            let Some(on) = value.get("on").and_then(Value::as_bool) else {
                return (text(400, "Bad Request", "need {\"on\":true|false}"), true);
            };
            let listen_all = value.get("listen_all").and_then(Value::as_bool);
            let port = match value.get("port") {
                None | Some(Value::Null) => None,
                Some(value) => match value.as_u64().and_then(|port| u16::try_from(port).ok()) {
                    Some(port) => Some(port),
                    None => return (text(400, "Bad Request", "bad port"), true),
                },
            };
            let (status, value) = {
                let mut slot = lock(slot);
                let (status, body) = set_capture(&mut slot, on, listen_all, port);
                (status, state_value_from(&body))
            };
            let reason = match status {
                200 => "OK",
                400 => "Bad Request",
                403 => "Forbidden",
                _ => "Conflict",
            };
            return (json_reply(status, reason, &value), true);
        }
        if path == "/api/clear" {
            lock(slot).hub.clear_session();
            return (json_reply(200, "OK", &state_value(&mut lock(slot))), true);
        }
        if path == "/api/hub" {
            let value = match serde_json::from_slice::<Value>(&body) {
                Ok(value) => value,
                Err(_) => return (text(400, "Bad Request", "need JSON"), true),
            };
            return (hub_dispatch(slot, head, value).await, true);
        }
        if path == "/api/layouts" {
            let value = match serde_json::from_slice::<Value>(&body) {
                Ok(value) => value,
                Err(_) => return (text(400, "Bad Request", "need JSON"), true),
            };
            return (web_layouts_post(slot, value).await, true);
        }
        if path == "/api/scripts" {
            let value = match serde_json::from_slice::<Value>(&body) {
                Ok(value) => value,
                Err(_) => return (text(400, "Bad Request", "need JSON"), true),
            };
            let op_name = value
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let ctx = web_scripts_ctx(slot);
            let (status, reason, reply_val) =
                crate::web_scripts_api::web_scripts_post(ctx, value).await;
            if status == 200
                && matches!(
                    op_name.as_str(),
                    "save" | "toggle" | "delete" | "reset_circuit"
                )
            {
                let mut guard = lock(slot);
                guard.prefs_rev = guard.prefs_rev.wrapping_add(1);
                guard.hub.touch();
            }
            return (json_reply(status, reason, &reply_val), true);
        }
        if path == "/api/reverse" {
            let value = match serde_json::from_slice::<Value>(&body) {
                Ok(value) => value,
                Err(_) => return (text(400, "Bad Request", "need JSON"), true),
            };
            let (status, reason, reply_val) = {
                let mut guard = lock(slot);
                let persist = crate::web_reverse_api::ReversePersistCtx {
                    config_dir: guard.prefs.config_dir.clone(),
                    dev_mode: guard.prefs.dev_mode,
                };
                let active_capture_port = guard.capture.as_ref().map(|c| c.addr.port());
                let hub = Arc::clone(&guard.hub);
                crate::web_reverse_api::web_reverse_post(
                    &mut guard.reverse,
                    &hub,
                    &persist,
                    active_capture_port,
                    value,
                )
            };
            return (json_reply(status, reason, &reply_val), true);
        }
        let ctx = web_pair_ctx(&lock(slot));
        if let Some((status, reason, reply_bytes, _)) = crate::web_mobile_sync::route_post(
            &ctx,
            path,
            header(head, "host"),
            header(head, "authorization"),
            authed_device.as_ref(),
            &body,
        ) {
            return (raw_json_reply(status, reason, reply_bytes), true);
        }
        return (text(404, "Not Found", "not found"), true);
    }
    if method.eq_ignore_ascii_case("PUT") && path == "/sync/rules" {
        return route_mobile_sync_put(socket, head, pending, slot).await;
    }
    (text(405, "Method Not Allowed", "method not allowed"), false)
}

async fn route_mobile_sync_put(
    socket: &mut TcpStream,
    head: &Head,
    pending: &mut Vec<u8>,
    slot: &Mutex<Slot>,
) -> (Reply, bool) {
    let sync = lock(slot).hub.mobile_sync();
    let auth = header(head, "authorization");
    let Some(device) = sync.authenticate_bearer(auth) else {
        return (
            raw_json_reply(
                401,
                "Unauthorized",
                br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
            ),
            false,
        );
    };
    let body = match read_body(socket, head, pending, HUB_BODY_CAP).await {
        Ok(body) => body,
        Err(reply) => return (*reply, false),
    };
    let ctx = web_pair_ctx(&lock(slot));
    let (status, reason, reply_bytes, next_presets) =
        crate::web_mobile_sync::apply_sync_rules_put(&ctx, &device, &body);
    if let Some(presets) = next_presets {
        let mut guard = lock(slot);
        guard.prefs.saved_profiles = presets;
        guard.prefs_rev = guard.prefs_rev.wrapping_add(1);
    }
    (raw_json_reply(status, reason, reply_bytes), true)
}

fn set_capture(
    slot: &mut Slot,
    on: bool,
    listen_all: Option<bool>,
    port: Option<u16>,
) -> (u16, StateBody) {
    if on {
        if slot.prefs.no_capture {
            slot.error = "这个进程已禁用正向抓包 (--no-capture)，不能开始抓包".to_string();
            slot.hub.touch();
            return (403, state_of(slot));
        }
        if slot.capture.is_some() {
            // Already listening. A new address applies on the next start.
            slot.error.clear();
            return (200, state_of(slot));
        }
        if let Some(0) = port {
            slot.error = "端口无效".to_string();
            slot.hub.touch();
            return (400, state_of(slot));
        }
        let next_port = port.unwrap_or(slot.capture_port);
        if slot.reverse.capture.is_some() && next_port == slot.reverse.port {
            slot.error = format!("抓包端口 {next_port} 已被反向代理占用，请换一个端口");
            slot.hub.touch();
            return (409, state_of(slot));
        }
        if let Some(port) = port {
            slot.capture_port = port;
        }
        if let Some(all) = listen_all {
            slot.capture_ip = if all {
                IpAddr::V4(Ipv4Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            };
        }
        let addr = SocketAddr::new(slot.capture_ip, slot.capture_port);
        match Capture::spawn(Arc::clone(&slot.hub), addr) {
            Ok(capture) => {
                slot.lan_cache = None;
                let (lan_addrs, _) = cached_lan_info(slot);
                let ips: Vec<Ipv4Addr> = lan_addrs
                    .iter()
                    .filter_map(|item| item.ip.parse().ok())
                    .collect();
                let listen_str = capture.addr.to_string();
                slot.capture = Some(capture);
                slot.hub.ensure_mobile_mdns(&listen_str, &ips);
                slot.error.clear();
                slot.hub.touch();
                (200, state_of(slot))
            }
            Err(err) => {
                slot.error = format!("{err:#}");
                slot.hub.touch();
                (409, state_of(slot))
            }
        }
    } else {
        if let Some(capture) = slot.capture.take() {
            capture.stop();
        }
        slot.lan_cache = None;
        slot.hub.stop_mobile_mdns();
        if let Some(handle) = slot.relay_push.take() {
            handle.stop();
        }
        slot.hub.end_share();
        slot.error.clear();
        slot.hub.touch();
        (200, state_of(slot))
    }
}

fn cached_lan_info(slot: &mut Slot) -> (Vec<LanAddrBody>, Option<String>) {
    let fresh = slot
        .lan_cache
        .as_ref()
        .is_some_and(|cached| cached.fetched_at.elapsed() < LAN_CACHE_TTL);
    if !fresh {
        let lan_addrs = crate::lan_addrs::lan_addrs()
            .into_iter()
            .map(|addr| LanAddrBody {
                name: addr.name,
                ip: addr.ip.to_string(),
            })
            .collect();
        let routed_v4 = crate::lan_addrs::routed_v4().map(|ip| ip.to_string());
        slot.lan_cache = Some(CachedLanInfo {
            fetched_at: Instant::now(),
            lan_addrs,
            routed_v4,
        });
    }
    let cached = slot.lan_cache.as_ref().expect("lan_cache populated");
    (cached.lan_addrs.clone(), cached.routed_v4.clone())
}

fn state_runtime(slot: &mut Slot) -> StateRuntime {
    let listen = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.to_string())
        .unwrap_or_default();
    let listen_port = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.port())
        .unwrap_or(slot.capture_port);
    let (flows, session_rev) = slot
        .hub
        .with_session(|session| (session.len(), session.rev()));
    let queue = slot.hub.paused_queue();
    let denied = slot.hub.allow_denied_summary();
    let paired_devices = slot.hub.mobile_sync().list_devices();
    let (lan_addrs, routed_v4) = cached_lan_info(slot);
    StateRuntime {
        capturing: slot.capture.is_some(),
        listen,
        listen_port,
        listen_all: slot.capture_ip.is_unspecified(),
        flows,
        error: slot.error.clone(),
        share_id: slot.hub.share_id().unwrap_or_default(),
        generation: slot.hub.generation(),
        session_rev,
        prefs_rev: slot.prefs_rev,
        paused: queue.first().map(|(id, side)| PausedBody {
            id: *id,
            side: break_side_name(*side),
        }),
        paused_queue: queue
            .iter()
            .map(|(id, side)| PausedBody {
                id: *id,
                side: break_side_name(*side),
            })
            .collect(),
        allow_denied_total: denied.total,
        allow_denied_hosts: denied.hosts,
        lan_addrs,
        routed_v4,
        paired_devices_count: paired_devices.len(),
        paired_devices,
    }
}

fn config_status(slot: &Slot) -> (Option<String>, String) {
    let config_error = slot
        .prefs
        .config_dir
        .as_ref()
        .and_then(|dir| crate::config::last_load_error_for(dir, slot.prefs.dev_mode));
    let config_path = slot
        .prefs
        .config_dir
        .as_ref()
        .map(|dir| {
            crate::config::config_path_for(dir, slot.prefs.dev_mode)
                .display()
                .to_string()
        })
        .unwrap_or_default();
    (config_error, config_path)
}

fn state_of(slot: &mut Slot) -> StateBody {
    let (config_error, config_path) = config_status(slot);
    let scripts = slot.hub.scripts();
    let scripts_dir_root = slot
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(|| slot.hub.ca.dir().to_path_buf());
    let script_summaries = crate::script_store::list_script_summaries(&scripts_dir_root, &scripts);
    StateBody {
        runtime: state_runtime(slot),
        prefs: PrefsBody {
            bypass: slot.hub.bypass_text(),
            rules: slot.hub.rules_text(),
            rule_groups: slot.hub.rule_groups(),
            scripts,
            script_summaries,
            upstream: slot.hub.upstream_text(),
            proxy_auth: slot.hub.proxy_auth_text(),
            allow_hosts: slot.hub.allow_hosts_text(),
            allow_hosts_strict: slot.hub.allow_hosts_strict(),
            allow_hosts_locked: slot.hub.allow_hosts_locked(),
            rules_enabled: slot.hub.rules_enabled(),
            breaks_enabled: slot.hub.breaks_enabled(),
            show_tunnels: slot.hub.tunnel_failures_shown(),
            relay_accept: slot.hub.relay_accepts(),
            relay_url: slot.prefs.relay_url.clone(),
            timeouts: slot.hub.timeouts(),
            active_profile: slot.prefs.active_profile.clone(),
            filter: slot.prefs.filter.clone(),
            saved_profiles: slot.prefs.saved_profiles.clone(),
            profile_history: slot.prefs.profile_history.clone(),
            redact_export: slot.prefs.redact_export,
            redact_strict: slot.prefs.redact_strict,
            redact_fields: slot.prefs.redact_fields.clone(),
            config_error,
            config_path,
        },
    }
}

fn break_side_name(side: BreakSide) -> &'static str {
    match side {
        BreakSide::Response => "response",
        BreakSide::Request => "request",
    }
}

fn state_value(slot: &mut Slot) -> Value {
    state_value_from(&state_of(slot))
}

fn state_value_from(body: &StateBody) -> Value {
    serde_json::to_value(body).unwrap_or(json!({}))
}

fn state_lite_value(slot: &mut Slot) -> Value {
    let (config_error, config_path) = config_status(slot);
    let body = StateLiteBody {
        runtime: state_runtime(slot),
        prefs: PrefsLiteBody {
            proxy_auth: slot.hub.proxy_auth_text(),
            allow_hosts: slot.hub.allow_hosts_text(),
            allow_hosts_strict: slot.hub.allow_hosts_strict(),
            allow_hosts_locked: slot.hub.allow_hosts_locked(),
            rules_enabled: slot.hub.rules_enabled(),
            breaks_enabled: slot.hub.breaks_enabled(),
            show_tunnels: slot.hub.tunnel_failures_shown(),
            relay_accept: slot.hub.relay_accepts(),
            config_error,
            config_path,
        },
    };
    serde_json::to_value(&body).unwrap_or(json!({}))
}

fn flow_list(hub: &Hub, filter: &str) -> Value {
    // `finish` reads spilled bodies and must not run under the session lock.
    let plan = hub.with_session(|session| session.plan_filter(filter));
    let matched = plan.finish();
    let total = matched.len();
    let start = total.saturating_sub(LIST_CAP);
    let window = &matched[start..];
    let (session_total, rows) = hub.with_session(|session| {
        let rows = window
            .iter()
            .filter_map(|(id, _)| session.get(*id).map(flow_summary))
            .collect::<Vec<_>>();
        (session.len(), rows)
    });
    json!({
        "total": total,
        "session_total": session_total,
        "omitted": start,
        "flows": rows,
    })
}

fn conn_info_json(conn: &session::ConnInfo) -> Value {
    json!({
        "dns_ms": conn.dns_ms,
        "tcp_ms": conn.tcp_ms,
        "tls_ms": conn.tls_ms,
        "reused": conn.reused,
        "server_addr": conn.server_addr,
        "tls_version": conn.tls_version,
        "client_cert": conn.client_cert,
        "dialed_before_start": conn.dialed_before_start,
    })
}

fn rule_hits_json(hits: &[crate::session::RuleHit]) -> Value {
    Value::Array(
        hits.iter()
            .map(|hit| {
                json!({
                    "group": hit.group_name,
                    "line": hit.line_no,
                    "verb": hit.verb,
                })
            })
            .collect(),
    )
}

fn flow_summary(flow: &Flow) -> Value {
    json!({
        "id": flow.id,
        "method": flow.method,
        "host": flow.host,
        "path": flow.path,
        "status": flow.status,
        "error": flow.error,
        "protocol": flow.protocol.label(),
        "client_ip": flow.client_ip,
        "conn_info": conn_info_json(&flow.conn_info),
        "response_bytes": flow.res_bytes() as u64,
        "relay": flow.relay_source().map(session::relay_short).unwrap_or_default(),
        "rev": flow.rev,
        "relay_source": flow.relay_source(),
        "url": flow.url,
        "pinned": flow.pinned,
        "rule_hit": flow.rule_hit,
        "rule_hits": rule_hits_json(&flow.rule_hits),
        "comment": flow.comment,
        "started_ms": unix_millis(flow.started),
        "response_ms": flow.response_at.map(unix_millis),
        "finished_ms": flow.finished_at.map(unix_millis),
        "request_bytes": flow.req_bytes() as u64,
    })
}

fn unix_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

async fn flow_detail(hub: &Hub, id: u64) -> Option<Value> {
    let deferred = hub.with_session(|session| session.deferred_hydration(id))?;
    let flow = deferred.hydrate();
    let (request_body, request_body_b64, request_truncated, request_binary) =
        preview(&flow.request_body);
    let (response_body, response_body_b64, response_truncated, response_binary) =
        preview(&flow.response_body);
    let mut detail = json!({
        "id": flow.id,
        "rev": flow.rev,
        "method": flow.method,
        "url": flow.url,
        "host": flow.host,
        "path": flow.path,
        "status": flow.status,
        "error": flow.error,
        "protocol": flow.protocol.label(),
        "client_ip": flow.client_ip,
        "conn_info": conn_info_json(&flow.conn_info),
        "rule_hit": flow.rule_hit,
        "rule_hits": rule_hits_json(&flow.rule_hits),
        "relay": flow.relay_source().map(session::relay_short).unwrap_or_default(),
        "request_headers": pairs(&flow.request_headers),
        "response_headers": pairs(&flow.response_headers),
        "request_body": request_body,
        "request_body_b64": request_body_b64,
        "request_truncated": request_truncated || flow.request_truncated,
        "request_binary": request_binary,
        "request_encoding_error": flow.request_encoding_error(),
        "request_expired": flow.request_expired(),
        "response_body": response_body,
        "response_body_b64": response_body_b64,
        "response_truncated": response_truncated || flow.response_truncated,
        "response_binary": response_binary,
        "response_encoding_error": flow.response_encoding_error(),
        "response_expired": flow.response_expired(),
        "messages_truncated": flow.messages_truncated,
        "messages": flow.messages.iter().map(|message| json!({
            "direction": match message.direction {
                Direction::Response => "response",
                Direction::Request => "request",
            },
            "kind": message.kind,
            "text": message.text,
        })).collect::<Vec<_>>(),
    });
    let inspect = hub.inspect_flow_for_web(&flow).await.unwrap_or_default();
    if let Some(obj) = detail.as_object_mut() {
        obj.insert(
            "inspect".to_string(),
            json!({
                "overview": inspect.overview,
                "request": inspect.request,
                "response": inspect.response,
            }),
        );
    }
    Some(detail)
}

fn redact_options_for_target(prefs: &WebPrefs, target: &str) -> crate::share::RedactOptions {
    let enabled = match query_value_opt(target, "redact").as_deref() {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => prefs.redact_export,
    };
    let strict_override = match query_value_opt(target, "redact_strict").as_deref() {
        Some("1" | "true") => Some(true),
        Some("0" | "false") => Some(false),
        _ => None,
    };
    let fields =
        query_value_opt(target, "redact_fields").unwrap_or_else(|| prefs.redact_fields.clone());
    let mut opts = crate::share::RedactOptions::new(enabled, &fields);
    if let Some(strict) = strict_override {
        opts.strict = strict;
    } else if prefs.redact_strict {
        opts.strict = true;
    }
    opts
}

fn body_extension_for_mime(content_type: &str) -> &'static str {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "application/json" | "text/json" => "json",
        "text/html" | "application/xhtml+xml" => "html",
        "application/xml" | "text/xml" => "xml",
        "text/plain" | "text/event-stream" => "txt",
        "text/csv" => "csv",
        "text/css" => "css",
        "text/javascript" | "application/javascript" | "application/x-javascript" => "js",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "application/pdf" => "pdf",
        "application/wasm" => "wasm",
        "application/zip" => "zip",
        _ if mime.ends_with("+json") => "json",
        _ if mime.ends_with("+xml") => "xml",
        _ if mime.starts_with("text/") => "txt",
        _ => "bin",
    }
}

fn flow_body_reply(hub: &Hub, id: u64, redact: &crate::share::RedactOptions) -> Reply {
    let Some(mut flow) = hub.with_session(|session| session.hydrated(id)) else {
        return json_reply(404, "Not Found", &json!({"error": "not found"}));
    };
    if redact.enabled {
        let (sanitized, _) = crate::share::redact_flow(&flow, redact);
        flow = sanitized;
    }
    let raw_ct = crate::present::content_type(&flow.response_headers)
        .unwrap_or("")
        .replace(['\r', '\n'], "")
        .trim()
        .to_string();
    let content_type = if raw_ct.is_empty() {
        std::borrow::Cow::Borrowed("application/octet-stream")
    } else {
        std::borrow::Cow::Owned(raw_ct)
    };
    let ext = body_extension_for_mime(&content_type);
    Reply {
        status: 200,
        reason: "OK",
        content_type,
        attachment: Some(format!("flow-{id}.{ext}")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: flow.response_body,
    }
}

fn export_har_reply(hub: &Hub, filter: &str, redact: &crate::share::RedactOptions) -> Reply {
    let value = hub.export_har_matching_with_redact(filter, redact);
    let body = serde_json::to_vec_pretty(&value).unwrap_or_else(|_| b"{}".to_vec());
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed("application/json; charset=utf-8"),
        attachment: Some(format!("zniff-{secs}.har")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

fn export_openapi_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    yaml: bool,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let plans = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| session.deferred_hydration(id))
            .collect::<Vec<_>>()
    });
    let flows: Vec<_> = plans
        .into_iter()
        .map(crate::session::DeferredFlowHydration::hydrate)
        .collect();
    let (body, content_type, ext) = if yaml {
        (
            crate::openapi::build_openapi_yaml(&flows, redact).into_bytes(),
            "application/yaml; charset=utf-8",
            "yaml",
        )
    } else {
        (
            crate::openapi::build_openapi_json(&flows, redact).into_bytes(),
            "application/json; charset=utf-8",
            "json",
        )
    };
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed(content_type),
        attachment: Some(format!("zniff-{secs}.openapi.{ext}")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

fn export_collection_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    format: crate::collections::CollectionFormat,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let plans = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| {
                let flow = session.get(id)?;
                if flow.protocol == crate::session::Protocol::Tunnel
                    || flow.method.eq_ignore_ascii_case("CONNECT")
                    || (!flow.url.starts_with("http://") && !flow.url.starts_with("https://"))
                {
                    return None;
                }
                let flow = flow.clone();
                let req_plan = (flow.request_body.is_empty() && flow.request_spill.is_some())
                    .then(|| session.plan_body_read(id, Direction::Request))
                    .flatten();
                Some((flow, req_plan))
            })
            .collect::<Vec<_>>()
    });
    let flows: Vec<_> = plans
        .into_iter()
        .map(|(mut flow, req_plan)| {
            if let Some(plan) = req_plan {
                let bytes = plan.finish();
                if bytes.is_empty() {
                    if let Some(sref) = flow.request_spill {
                        flow.set_request_expired(Some(sref.len as usize));
                    }
                } else {
                    flow.request_body = bytes;
                }
            }
            flow
        })
        .collect();
    let body = crate::collections::build_collection(&flows, redact, format).into_bytes();
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed(format.content_type()),
        attachment: Some(format!("zniff-{secs}.{}", format.file_suffix())),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

fn export_html_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    zh: bool,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let omitted = matched.len().saturating_sub(crate::share::FLOW_CAP);
    let plans = hub.with_session(|session| {
        matched[omitted..]
            .iter()
            .filter_map(|(id, _)| session.deferred_hydration(*id))
            .collect::<Vec<_>>()
    });
    let window_flows: Vec<_> = plans
        .into_iter()
        .map(crate::session::DeferredFlowHydration::hydrate)
        .collect();
    let (_, _, doc) = crate::share::document_window_with_redact(
        omitted,
        &window_flows,
        crate::clock::now(),
        filter,
        0,
        None,
        redact,
    );
    let page_html = crate::share::page(&doc, "", zh);
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed("text/html; charset=utf-8"),
        attachment: Some(format!("zniff-{secs}.html")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: page_html.into_bytes(),
    }
}

fn pairs(headers: &[(String, String)]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|(name, value)| json!([name, value]))
            .collect(),
    )
}

fn preview(bytes: &[u8]) -> (String, Option<String>, bool, bool) {
    let truncated = bytes.len() > PREVIEW_CAP;
    let slice = if truncated {
        &bytes[..PREVIEW_CAP]
    } else {
        bytes
    };
    match std::str::from_utf8(slice) {
        Ok(valid) => (valid.to_string(), None, truncated, false),
        Err(err) if truncated && err.error_len().is_none() => {
            let valid = &slice[..err.valid_up_to()];
            (
                String::from_utf8_lossy(valid).into_owned(),
                None,
                true,
                false,
            )
        }
        Err(_) => (
            String::from_utf8_lossy(slice).into_owned(),
            Some(session::base64_encode(slice)),
            truncated,
            true,
        ),
    }
}

fn web_layouts_data_dir(slot: &Mutex<Slot>) -> PathBuf {
    lock(slot)
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(crate::ca::data_dir)
}

fn web_scripts_ctx(slot: &Mutex<Slot>) -> crate::web_scripts_api::WebScriptsCtx {
    let guard = lock(slot);
    let dir = guard
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(|| guard.hub.ca.dir().to_path_buf());
    crate::web_scripts_api::WebScriptsCtx {
        dir,
        hub: Arc::clone(&guard.hub),
        config_dir: guard.prefs.config_dir.clone(),
        dev_mode: guard.prefs.dev_mode,
    }
}

fn parse_web_layout_context(value: &Value) -> crate::layout_spec::LayoutContext {
    let width = value
        .get("width")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(1280.0);
    let height = value
        .get("height")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(760.0);
    let target = match value.get("target").and_then(Value::as_str).unwrap_or("web") {
        "desktop" => crate::layout_spec::LayoutTarget::Desktop,
        _ => crate::layout_spec::LayoutTarget::Web,
    };
    crate::layout_spec::LayoutContext {
        width,
        height,
        target,
    }
}

fn web_layouts_get(slot: &Mutex<Slot>) -> Reply {
    let dir = web_layouts_data_dir(slot);
    let _ = crate::layout_runtime::ensure_layout_types(&dir);
    let layouts = crate::layout_runtime::list_custom_layouts(&dir);
    json_reply(
        200,
        "OK",
        &json!({
            "layouts": layouts,
            "default_template": crate::layout_runtime::default_custom_layout_template("custom"),
        }),
    )
}

async fn web_layouts_post(slot: &Mutex<Slot>, value: Value) -> Reply {
    let dir = web_layouts_data_dir(slot);
    let op = value.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "eval" => {
            let source = value
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let ctx = parse_web_layout_context(&value);
            match crate::script_worker::eval_layout_async(None, source, ctx).await {
                Ok(spec) => json_reply(200, "OK", &json!({ "ok": true, "spec": spec })),
                Err(err) => json_reply(200, "OK", &json!({ "ok": false, "error": err })),
            }
        }
        "save" => {
            let id = value.get("id").and_then(Value::as_str).unwrap_or("");
            let source = value.get("source").and_then(Value::as_str).unwrap_or("");
            if source.trim().is_empty() {
                return json_reply(
                    400,
                    "Bad Request",
                    &json!({ "error": "layout script is empty" }),
                );
            }
            let ctx = parse_web_layout_context(&value);
            if let Err(err) = crate::script_worker::eval_layout_async(
                Some(id.to_string()),
                source.to_string(),
                ctx,
            )
            .await
            {
                return json_reply(400, "Bad Request", &json!({ "error": err }));
            }
            match crate::layout_runtime::save_custom_layout(&dir, id, source) {
                Ok(entry) => json_reply(200, "OK", &json!({ "ok": true, "layout": entry })),
                Err(err) => json_reply(400, "Bad Request", &json!({ "error": err })),
            }
        }
        "delete" => {
            let id = value.get("id").and_then(Value::as_str).unwrap_or("");
            match crate::layout_runtime::delete_custom_layout(&dir, id) {
                Ok(()) => json_reply(200, "OK", &json!({ "ok": true })),
                Err(err) => json_reply(400, "Bad Request", &json!({ "error": err })),
            }
        }
        _ => json_reply(
            400,
            "Bad Request",
            &json!({ "error": "unknown /api/layouts op" }),
        ),
    }
}

fn page(zh: bool) -> String {
    let dict = if zh {
        r#"{"start":"开始","stop":"停止","clear":"清空","closed":"抓包端口未打开","listening":"正在抓包","filter":"过滤","empty":"没有流量","detail":"选择一条流量"}"#
    } else {
        r#"{"start":"Start","stop":"Stop","clear":"Clear","closed":"Capture port is closed","listening":"Capturing","filter":"Filter","empty":"No flows","detail":"Select a flow"}"#
    };
    PAGE.replace("/*DICT*/", dict)
}

const PAGE: &str = r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>zniff</title>
<style>
  :root { color-scheme: dark; }
  body { margin: 0; background: #0d1017; color: #f1f5f9; font: 15px/1.45 -apple-system, BlinkMacSystemFont, sans-serif; }
  header, main { padding: 0.8rem 1rem; }
  header { display: flex; gap: 0.6rem; align-items: center; background: #131822; border-bottom: 1px solid #222938; }
  h1 { font-size: 1.05rem; margin: 0 0.4rem 0 0; }
  button { border: 0; border-radius: 8px; padding: 0.45rem 0.8rem; font-weight: 650; color: #fff; background: #2563eb; cursor: pointer; }
  button.stop { background: #dc2626; }
  button.quiet { background: #1c2331; color: #cbd5e1; }
  #state { color: #cbd5e1; }
  input { flex: 1; min-width: 8rem; background: #0f131b; color: #f1f5f9; border: 1px solid #2b3448; border-radius: 8px; padding: 0.4rem 0.55rem; }
  main { display: grid; grid-template-columns: minmax(16rem, 1.1fr) minmax(16rem, 1fr); gap: 0.8rem; }
  section { background: #131822; border: 1px solid #222938; border-radius: 10px; overflow: auto; max-height: calc(100vh - 6.5rem); }
  table { width: 100%; border-collapse: collapse; }
  th, td { text-align: left; padding: 0.35rem 0.5rem; border-bottom: 1px solid #19202e; font-size: 13px; }
  td.mono, th { font-family: "JetBrains Mono", "JetBrains Mono NL", ui-monospace, Menlo, monospace; }
  tr { cursor: pointer; }
  tr:hover, tr.on { background: #172554; }
  pre { margin: 0; padding: 0.8rem; white-space: pre-wrap; word-break: break-word; font: 12.5px/1.45 "JetBrains Mono", "JetBrains Mono NL", ui-monospace, Menlo, monospace; }
  @media (max-width: 800px) { main { grid-template-columns: 1fr; } }
</style>
</head>
<body>
<header>
  <h1>zniff</h1>
  <button id="toggle" type="button"></button>
  <button id="clear" class="quiet" type="button"></button>
  <input id="filter" type="text" autocomplete="off">
  <span id="state"></span>
</header>
<main>
  <section><table><tbody id="rows"></tbody></table></section>
  <section><pre id="detail"></pre></section>
</main>
<script>
const I = /*DICT*/;
const stateEl = document.querySelector("#state");
const rowsEl = document.querySelector("#rows");
const detailEl = document.querySelector("#detail");
const filterEl = document.querySelector("#filter");
const toggle = document.querySelector("#toggle");
const clearBtn = document.querySelector("#clear");
filterEl.placeholder = I.filter;
clearBtn.textContent = I.clear;
detailEl.textContent = I.detail;
let selected = null;
function cell(row, text, mono) {
  const td = document.createElement("td");
  if (mono) td.className = "mono";
  td.textContent = text;
  row.appendChild(td);
}
function paint(flows) {
  rowsEl.replaceChildren();
  if (!flows.length) {
    const tr = document.createElement("tr");
    cell(tr, I.empty, false);
    rowsEl.appendChild(tr);
    return;
  }
  for (const flow of flows) {
    const tr = document.createElement("tr");
    if (flow.id === selected) tr.className = "on";
    cell(tr, flow.method || "", true);
    cell(tr, flow.status == null ? (flow.error ? "ERR" : "—") : String(flow.status), true);
    cell(tr, flow.host || "", true);
    cell(tr, flow.path || "", true);
    cell(tr, flow.relay ? ("relay " + flow.relay) : "", true);
    tr.onclick = () => { selected = flow.id; load(flow.id); };
    rowsEl.appendChild(tr);
  }
}
async function load(id) {
  const res = await fetch("api/flows/" + id);
  if (!res.ok) { detailEl.textContent = I.detail; return; }
  const flow = await res.json();
  const lines = [
    flow.method + " " + (flow.url || flow.path || ""),
    "status " + (flow.status == null ? "—" : flow.status),
    flow.relay ? ("relay " + flow.relay) : "",
    "",
    flow.request_body || "",
    "",
    flow.response_body || ""
  ];
  detailEl.textContent = lines.filter((line, index) => line !== "" || index > 2).join("\n");
}
let pollTimer = 0;
let lastFlowStamp = "";
let lastCapturing = false;
let polling = false;
let queued = false;
function schedulePoll(capturing) {
  clearTimeout(pollTimer);
  if (document.hidden) return;
  pollTimer = setTimeout(tick, capturing ? 1000 : 3000);
}
async function tick() {
  if (polling) { queued = true; return; }
  polling = true;
  clearTimeout(pollTimer);
  try {
    const state = await fetch("api/state?lite=1").then((res) => res.json());
    lastCapturing = !!state.capturing;
    toggle.textContent = state.capturing ? I.stop : I.start;
    toggle.className = state.capturing ? "stop" : "";
    toggle.dataset.on = state.capturing ? "0" : "1";
    stateEl.textContent = (state.capturing ? (I.listening + " " + state.listen) : (I.closed + " " + state.listen_port)) + (state.error ? (" — " + state.error) : "");
    const filter = filterEl.value || "";
    const stamp = String(state.generation || 0) + ":" + String(state.session_rev || 0) + ":" + filter;
    if (stamp !== lastFlowStamp) {
      const list = await fetch("api/flows?filter=" + encodeURIComponent(filter)).then((res) => res.json());
      paint(list.flows || []);
      lastFlowStamp = stamp;
    }
  } finally {
    polling = false;
    if (queued) {
      queued = false;
      tick();
    } else {
      schedulePoll(lastCapturing);
    }
  }
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    clearTimeout(pollTimer);
  } else {
    tick();
  }
});
toggle.onclick = async () => {
  await fetch("api/capture", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ on: toggle.dataset.on === "1" })
  });
  await tick();
};
clearBtn.onclick = async () => {
  await fetch("api/clear", { method: "POST" });
  selected = null;
  detailEl.textContent = I.detail;
  await tick();
};
filterEl.oninput = () => { tick(); };
tick();
</script>
</body>
</html>
"##;

fn html(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("text/html; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

fn text(status: u16, reason: &'static str, message: &str) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("text/plain; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: message.as_bytes().to_vec(),
    }
}

fn redirect(location: String) -> Reply {
    Reply {
        status: 302,
        reason: "Found",
        content_type: std::borrow::Cow::Borrowed("text/plain; charset=utf-8"),
        attachment: None,
        location: Some(location),
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: Vec::new(),
    }
}

fn json_reply(status: u16, reason: &'static str, value: &Value) -> Reply {
    raw_json_reply(
        status,
        reason,
        serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

fn raw_json_reply(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("application/json; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

fn encode(reply: &Reply, is_head: bool, keep_alive: bool) -> Vec<u8> {
    let disposition = reply
        .attachment
        .as_deref()
        .map(|name| format!("Content-Disposition: attachment; filename=\"{name}\"\r\n"))
        .unwrap_or_default();
    let location = reply
        .location
        .as_deref()
        .map(|loc| format!("Location: {loc}\r\n"))
        .unwrap_or_default();
    let encoding = reply
        .encoding
        .map(|enc| format!("Content-Encoding: {enc}\r\n"))
        .unwrap_or_default();
    let vary = if reply.vary_encoding {
        "Vary: Accept-Encoding\r\n"
    } else {
        ""
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{location}{disposition}{encoding}{vary}Content-Length: {len}\r\nConnection: {connection}\r\nCache-Control: {cache_control}\r\n\r\n",
        status = reply.status,
        reason = reply.reason,
        content_type = reply.content_type,
        len = reply.body.len(),
        cache_control = reply.cache_control,
    );
    let mut bytes = head.into_bytes();
    if !is_head {
        bytes.extend_from_slice(&reply.body);
    }
    bytes
}

fn header<'a>(head: &'a Head, name: &str) -> Option<&'a str> {
    head.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn query_value_opt(target: &str, key: &str) -> Option<String> {
    let query = target.split_once('?').map(|(_, query)| query)?;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(decode(value));
        }
    }
    None
}

fn query_value(target: &str, key: &str) -> String {
    query_value_opt(target, key).unwrap_or_default()
}

fn decode(value: &str) -> String {
    let value = value.replace('+', " ");
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_head(bytes: &[u8]) -> std::result::Result<Head, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("").trim();
    if start.is_empty() {
        return Err(());
    }
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let http_11 = parts
        .next()
        .is_some_and(|version| version.eq_ignore_ascii_case("HTTP/1.1"));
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
        http_11,
        headers,
    })
}

async fn read_header_buffered(
    socket: &mut TcpStream,
    pending: &mut Vec<u8>,
    first_request: bool,
) -> Result<Option<Vec<u8>>> {
    let mut tmp = [0_u8; 4096];
    loop {
        if let Some(end) = header_end(pending) {
            let head_bytes: Vec<u8> = pending.drain(..end).collect();
            return Ok(Some(head_bytes));
        }
        if pending.len() > HEADER_CAP {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "header too large",
            ));
        }
        let wait = if !first_request && pending.is_empty() {
            KEEP_ALIVE_TIMEOUT
        } else {
            IO_TIMEOUT
        };
        let count = match tokio::time::timeout(wait, socket.read(&mut tmp)).await {
            Ok(Ok(count)) => count,
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                if !first_request && pending.is_empty() {
                    return Ok(None);
                }
                return Err(std::io::Error::new(ErrorKind::TimedOut, "header timeout"));
            }
        };
        if count == 0 {
            if !first_request && pending.is_empty() {
                return Ok(None);
            }
            return Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "header ended",
            ));
        }
        pending.extend_from_slice(&tmp[..count]);
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

async fn read_body(
    socket: &mut TcpStream,
    head: &Head,
    pending: &mut Vec<u8>,
    cap: usize,
) -> std::result::Result<Vec<u8>, Box<Reply>> {
    if head.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    }) {
        return Err(Box::new(text(
            411,
            "Length Required",
            "chunked bodies are not accepted",
        )));
    }
    let Some(raw) = header(head, "content-length") else {
        return Err(Box::new(text(
            411,
            "Length Required",
            "content-length required",
        )));
    };
    let len: usize = match raw.parse() {
        Ok(len) => len,
        Err(_) => return Err(Box::new(text(400, "Bad Request", "bad content-length"))),
    };
    if len > cap {
        return Err(Box::new(text(
            413,
            "Content Too Large",
            "body is too large",
        )));
    }
    let mut body = Vec::with_capacity(len);
    let take = pending.len().min(len);
    body.extend(pending.drain(..take));
    let mut buf = [0_u8; 8192];
    while body.len() < len {
        let read = match tokio::time::timeout(IO_TIMEOUT, socket.read(&mut buf)).await {
            Ok(Ok(0)) => return Err(Box::new(text(400, "Bad Request", "body ended early"))),
            Ok(Ok(count)) => count,
            _ => return Err(Box::new(text(400, "Bad Request", "body read failed"))),
        };
        let need = (len - body.len()).min(read);
        body.extend_from_slice(&buf[..need]);
        if read > need {
            pending.extend_from_slice(&buf[need..read]);
        }
    }
    Ok(body)
}

async fn wait_shutdown(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

fn lock(slot: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(|err| err.into_inner())
}

fn parse_port(text: &str) -> std::result::Result<u16, String> {
    crate::present::parse_port(text).ok_or_else(|| "端口无效".to_string())
}

fn parse_bind(text: &str) -> std::result::Result<IpAddr, String> {
    text.parse()
        .map_err(|_| "监听地址要写成 0.0.0.0 或 127.0.0.1".to_string())
}

/// Directory of the packaged nsh page. `ZNIFF_WEB_ROOT` wins. Otherwise look
/// for `app/.nsh/web` from the repo root, `.nsh/web` when the cwd is `app/`,
/// or the baked system directory (`/usr/share/zniff/web`).
fn packaged_web_root() -> Option<PathBuf> {
    let env = std::env::var_os("ZNIFF_WEB_ROOT").map(PathBuf::from);
    let cwd = std::env::current_dir().ok();
    choose_web_root_with_fallback(
        env.as_deref(),
        cwd.as_deref(),
        Some(Path::new(SYSTEM_WEB_ROOT)),
    )
}

#[cfg(test)]
fn choose_web_root(env: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    choose_web_root_with_fallback(env, cwd, None)
}

fn choose_web_root_with_fallback(
    env: Option<&Path>,
    cwd: Option<&Path>,
    system: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = env.filter(|dir| dir.join("index.html").is_file()) {
        return Some(dir.to_path_buf());
    }
    if let Some(cwd) = cwd {
        for rel in ["app/.nsh/web", ".nsh/web"] {
            let dir = cwd.join(rel);
            if dir.join("index.html").is_file() {
                return Some(dir);
            }
        }
    }
    if let Some(dir) = system.filter(|dir| dir.join("index.html").is_file()) {
        return Some(dir.to_path_buf());
    }
    None
}

fn accepts_encoding(header_val: Option<&str>, token: &str) -> bool {
    let Some(header_val) = header_val else {
        return false;
    };
    header_val.split(',').any(|item| {
        let mut parts = item.split(';');
        let Some(name) = parts.next() else {
            return false;
        };
        if !name.trim().eq_ignore_ascii_case(token) {
            return false;
        }
        for param in parts {
            let param = param.trim();
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
            {
                return matches!(v.trim().parse::<f32>(), Ok(q) if q > 0.0);
            }
        }
        true
    })
}

fn compressed_sidecar(full_canon: &Path, root_canon: &Path, ext: &str) -> Option<PathBuf> {
    let mut os = full_canon.as_os_str().to_os_string();
    os.push(ext);
    let sidecar = PathBuf::from(os).canonicalize().ok()?;
    if sidecar.starts_with(root_canon) && sidecar.is_file() {
        Some(sidecar)
    } else {
        None
    }
}

/// The packaged nsh page. `None` keeps the hand-written console, so tests do
/// not serve a developer package that happens to sit on disk.
fn static_reply(path: &str, root: Option<&Path>, accept_encoding: Option<&str>) -> Option<Reply> {
    let root_canon = root?;
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.split(['/', '\\']).any(|part| part == "..") {
        return Some(text(400, "Bad Request", "bad path"));
    }
    let full_canon = root_canon.join(rel).canonicalize().ok()?;
    if !full_canon.starts_with(root_canon) || !full_canon.is_file() {
        return Some(text(403, "Forbidden", "bad path"));
    }
    let content_type = std::borrow::Cow::Borrowed(static_mime(&full_canon));
    let mut encoding = None;
    let mut vary_encoding = false;
    let mut read_path = full_canon.clone();
    if !rel.ends_with(".br") && !rel.ends_with(".gz") {
        let br_path = compressed_sidecar(&full_canon, root_canon, ".br");
        let gz_path = compressed_sidecar(&full_canon, root_canon, ".gz");
        vary_encoding = br_path.is_some() || gz_path.is_some();
        if accepts_encoding(accept_encoding, "br")
            && let Some(path) = br_path
        {
            encoding = Some("br");
            read_path = path;
        } else if accepts_encoding(accept_encoding, "gzip")
            && let Some(path) = gz_path
        {
            encoding = Some("gzip");
            read_path = path;
        }
    }
    let bytes = std::fs::read(&read_path).ok()?;
    Some(Reply {
        status: 200,
        reason: "OK",
        content_type,
        attachment: None,
        location: None,
        encoding,
        vary_encoding,
        cache_control: static_cache_control(rel),
        body: bytes,
    })
}

fn static_cache_control(rel: &str) -> &'static str {
    let is_hashed_hex = |s: &str| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = rel.split('/');
    let file_name = parts.next_back().unwrap_or("");
    if parts.any(|dir| dir.strip_prefix("browser.").is_some_and(is_hashed_hex)) {
        return "public, max-age=31536000, immutable";
    }
    let trimmed = file_name
        .strip_suffix(".br")
        .or_else(|| file_name.strip_suffix(".gz"))
        .unwrap_or(file_name);
    let segments: Vec<&str> = trimmed.split('.').collect();
    if segments.len() >= 3
        && let Some(ext) = segments.last().copied()
        && matches!(
            ext,
            "wasm" | "js" | "css" | "bin" | "ttf" | "woff2" | "png" | "svg" | "ico"
        )
        && is_hashed_hex(segments[segments.len() - 2])
    {
        return "public, max-age=31536000, immutable";
    }
    "no-store"
}

fn static_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

async fn hub_dispatch(slot: &Mutex<Slot>, head: &Head, value: Value) -> Reply {
    let op = value
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if matches!(op.as_str(), "replay" | "replay_batch" | "send_composed") {
        let hub = Arc::clone(&lock(slot).hub);
        return replay_dispatch(hub, &op, &value).await;
    }
    let mut guard = lock(slot);
    if op == "begin_share" {
        return begin_share_op(&mut guard, head, &value);
    }
    sync_hub_op(&mut guard, &op, &value)
}

fn persist_slot_config(
    slot: &Slot,
    change: impl FnOnce(&mut crate::config::Config),
) -> Option<String> {
    let dir = slot.prefs.config_dir.as_ref()?;
    match crate::config::update_mode(dir, slot.prefs.dev_mode, change) {
        Ok(()) => None,
        Err(err) => {
            eprintln!("zniff: config save failed: {err}");
            Some(err.to_string())
        }
    }
}

fn save_inline_mock_op(
    slot: &mut Slot,
    value: &Value,
    save_error: &mut Option<String>,
) -> std::result::Result<(String, String), Box<Reply>> {
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let path = value.get("path").and_then(Value::as_str).unwrap_or("");
    let flow_id = json_id(value).unwrap_or(0);
    let status = value
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|c| u16::try_from(c).ok())
        .filter(|c| (100..600).contains(c))
        .ok_or_else(|| {
            Box::new(json_reply(
                400,
                "Bad Request",
                &json!({"error": "invalid status"}),
            ))
        })?;
    let edited_headers = json_headers(value.get("headers")).unwrap_or_default();
    let original_headers = json_headers(value.get("original_headers")).unwrap_or_default();
    let body_bytes = json_body(value).unwrap_or_default();
    let base_dir = slot
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(crate::ca::data_dir);
    let input = crate::inline_mock_io::InlineMockSaveInput {
        host,
        path,
        flow_id,
        status,
        edited_headers: &edited_headers,
        original_headers: &original_headers,
        body_bytes: &body_bytes,
    };
    let (target, next_rules) =
        crate::inline_mock_io::persist_inline_mock_files(&base_dir, &slot.hub.rules_text(), &input)
            .map_err(|err| {
                Box::new(json_reply(
                    500,
                    "Internal Server Error",
                    &json!({"error": err.to_string()}),
                ))
            })?;
    slot.hub.set_rules(&next_rules);
    slot.hub.set_rules_enabled(true);
    *save_error = persist_slot_config(slot, |cfg| {
        cfg.rules = next_rules.clone();
        cfg.rules_enabled = true;
    });
    Ok((target.display().to_string(), next_rules))
}

fn sync_hub_op(slot: &mut Slot, op: &str, value: &Value) -> Reply {
    let mut save_error = None;
    let mut mock_meta: Option<(String, String)> = None;
    let mut pair_meta: Option<crate::mobile_sync::PairingPayload> = None;
    match op {
        "set_bypass" => {
            let text = json_text(value);
            slot.hub.set_bypass(&text);
            save_error = persist_slot_config(slot, |cfg| cfg.bypass_hosts = text);
        }
        "set_rules" => {
            let text = json_text(value);
            slot.hub.set_rules(&text);
            save_error = persist_slot_config(slot, |cfg| cfg.rules = text);
        }
        "set_rule_groups" => {
            let Some(raw_groups) = value.get("groups") else {
                return json_reply(400, "Bad Request", &json!({"error": "need groups"}));
            };
            let Ok(groups) =
                serde_json::from_value::<Vec<crate::config::RuleGroup>>(raw_groups.clone())
            else {
                return json_reply(400, "Bad Request", &json!({"error": "invalid groups"}));
            };
            let groups = crate::config::sanitize_rule_groups(groups);
            slot.hub.set_rule_groups(&groups);
            save_error = persist_slot_config(slot, |cfg| cfg.rule_groups = groups);
        }
        "set_upstream" => {
            let text = json_text(value);
            slot.hub.set_upstream(&text);
            save_error = persist_slot_config(slot, |cfg| cfg.upstream_proxy = text);
        }
        "set_timeouts" => {
            let parsed = value
                .get("timeouts")
                .cloned()
                .and_then(|v| serde_json::from_value::<crate::config::ProxyTimeouts>(v).ok())
                .unwrap_or_else(|| slot.hub.timeouts())
                .sanitized();
            slot.hub.set_timeouts(parsed);
            save_error = persist_slot_config(slot, |cfg| cfg.timeouts = parsed);
        }
        "set_proxy_auth" => {
            let text = json_text(value);
            slot.hub.set_proxy_auth(&text);
            let trimmed = text.trim().to_string();
            save_error = persist_slot_config(slot, |cfg| cfg.proxy_auth = trimmed);
        }
        "set_allow_hosts" => {
            let text = json_text(value);
            if let Err(err) = slot.hub.set_allow_hosts(&text) {
                return json_reply(403, "Forbidden", &json!({"error": err}));
            }
            let trimmed = slot.hub.allow_hosts_text();
            save_error = persist_slot_config(slot, |cfg| cfg.allow_hosts = trimmed);
        }
        "reset_allow_denied" => {
            slot.hub.reset_allow_denied();
        }
        "set_relay_token" => {
            let text = json_text(value);
            slot.hub.set_relay_token(&text);
            let trimmed = text.trim().to_string();
            save_error = persist_slot_config(slot, |cfg| cfg.relay_token = trimmed);
        }
        "set_relay_url" => {
            let text = json_text(value).trim().to_string();
            slot.prefs.relay_url = text.clone();
            save_error = persist_slot_config(slot, |cfg| cfg.relay_url = text);
        }
        "set_filter" => {
            let text = json_text(value);
            slot.prefs.filter = text.clone();
            save_error = persist_slot_config(slot, |cfg| cfg.filter = text);
        }
        "set_active_profile" => {
            let name = json_text(value).trim().to_string();
            slot.prefs.active_profile = name.clone();
            save_error = persist_slot_config(slot, |cfg| cfg.active_profile = name);
        }
        "select_profile" => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = name.trim();
            if let Some(found) = slot
                .prefs
                .saved_profiles
                .iter()
                .find(|item| item.name.eq_ignore_ascii_case(trimmed))
                .cloned()
            {
                slot.prefs.active_profile = found.name.clone();
                slot.prefs.filter = found.filter.clone();
                slot.hub.set_bypass(&found.bypass_hosts);
                slot.hub.set_rules(&found.rules);
                slot.hub.set_upstream(&found.upstream_proxy);
                slot.hub.set_rules_enabled(found.rules_enabled);
                slot.hub.set_breaks_enabled(found.breaks_enabled);
                slot.hub
                    .set_show_tunnel_failures(found.show_tunnel_failures);
                save_error = persist_slot_config(slot, |cfg| {
                    cfg.active_profile = found.name;
                    cfg.filter = found.filter;
                    cfg.bypass_hosts = found.bypass_hosts;
                    cfg.rules = found.rules;
                    cfg.upstream_proxy = found.upstream_proxy;
                    cfg.rules_enabled = found.rules_enabled;
                    cfg.breaks_enabled = found.breaks_enabled;
                    cfg.show_tunnel_failures = found.show_tunnel_failures;
                });
            } else if trimmed.is_empty() {
                slot.prefs.active_profile.clear();
                save_error = persist_slot_config(slot, |cfg| cfg.active_profile.clear());
            } else {
                return json_reply(404, "Not Found", &json!({"error": "profile not found"}));
            }
        }
        "delete_profile" => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = name.trim();
            slot.prefs
                .saved_profiles
                .retain(|item| !item.name.eq_ignore_ascii_case(trimmed));
            if slot.prefs.active_profile.eq_ignore_ascii_case(trimmed) {
                slot.prefs.active_profile.clear();
            }
            let saved_next = slot.prefs.saved_profiles.clone();
            slot.hub.set_mobile_presets(&saved_next);
            let active_next = slot.prefs.active_profile.clone();
            save_error = persist_slot_config(slot, |cfg| {
                cfg.saved_profiles = saved_next;
                cfg.active_profile = active_next;
            });
        }
        "sync_profiles" => {
            if let Some(raw_saved) = value.get("saved_profiles")
                && let Ok(mut saved) =
                    serde_json::from_value::<Vec<crate::config::SavedProfile>>(raw_saved.clone())
            {
                saved.truncate(16);
                slot.prefs.saved_profiles = saved;
            }
            if let Some(raw_hist) = value.get("profile_history")
                && let Ok(mut hist) =
                    serde_json::from_value::<Vec<crate::config::SavedProfile>>(raw_hist.clone())
            {
                hist.truncate(10);
                slot.prefs.profile_history = hist;
            }
            if let Some(active) = value.get("active_profile").and_then(Value::as_str) {
                slot.prefs.active_profile = active.trim().to_string();
            }
            let saved_next = slot.prefs.saved_profiles.clone();
            slot.hub.set_mobile_presets(&saved_next);
            let hist_next = slot.prefs.profile_history.clone();
            let active_next = slot.prefs.active_profile.clone();
            save_error = persist_slot_config(slot, |cfg| {
                cfg.saved_profiles = saved_next;
                cfg.profile_history = hist_next;
                cfg.active_profile = active_next;
            });
        }
        "set_redact" => {
            if let Some(on) = json_flag(value) {
                slot.prefs.redact_export = on;
            }
            if let Some(strict) = value.get("strict").and_then(Value::as_bool) {
                slot.prefs.redact_strict = strict;
            }
            if let Some(fields) = value
                .get("fields")
                .or_else(|| value.get("text"))
                .and_then(Value::as_str)
            {
                slot.prefs.redact_fields = fields.to_string();
            }
            let on = slot.prefs.redact_export;
            let strict = slot.prefs.redact_strict;
            let fields = slot.prefs.redact_fields.clone();
            save_error = persist_slot_config(slot, |cfg| {
                cfg.redact_export = on;
                cfg.redact_strict = strict;
                cfg.redact_fields = fields;
            });
        }
        "set_rules_enabled" => {
            let Some(on) = json_flag(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need on"}));
            };
            slot.hub.set_rules_enabled(on);
            save_error = persist_slot_config(slot, |cfg| cfg.rules_enabled = on);
        }
        "set_breaks_enabled" => {
            let Some(on) = json_flag(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need on"}));
            };
            slot.hub.set_breaks_enabled(on);
            save_error = persist_slot_config(slot, |cfg| cfg.breaks_enabled = on);
        }
        "set_show_tunnel_failures" => {
            let Some(on) = json_flag(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need on"}));
            };
            slot.hub.set_show_tunnel_failures(on);
            save_error = persist_slot_config(slot, |cfg| cfg.show_tunnel_failures = on);
        }
        "set_relay_accept" => {
            let Some(on) = json_flag(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need on"}));
            };
            slot.hub.set_relay_accept(on);
            save_error = persist_slot_config(slot, |cfg| cfg.relay_accept = on);
        }
        "reset_broken_config" => {
            if let Some(dir) = &slot.prefs.config_dir {
                let mut current = crate::config::Config::default_for(slot.prefs.dev_mode);
                current.listen_port = slot.capture_port;
                current.listen_all = slot.capture_ip.is_unspecified();
                current.bypass_hosts = slot.hub.bypass_text();
                current.rules = slot.hub.rules_text();
                current.rule_groups = slot.hub.rule_groups();
                current.upstream_proxy = slot.hub.upstream_text();
                current.proxy_auth = slot.hub.proxy_auth_text();
                current.rules_enabled = slot.hub.rules_enabled();
                current.breaks_enabled = slot.hub.breaks_enabled();
                current.show_tunnel_failures = slot.hub.tunnel_failures_shown();
                current.relay_accept = slot.hub.relay_accepts();
                current.relay_url = slot.prefs.relay_url.clone();
                current.active_profile = slot.prefs.active_profile.clone();
                current.filter = slot.prefs.filter.clone();
                current.saved_profiles = slot.prefs.saved_profiles.clone();
                current.profile_history = slot.prefs.profile_history.clone();
                current.redact_export = slot.prefs.redact_export;
                current.redact_strict = slot.prefs.redact_strict;
                current.redact_fields = slot.prefs.redact_fields.clone();
                match crate::config::backup_and_reset_mode(dir, slot.prefs.dev_mode, &current) {
                    Ok(backup) => {
                        return json_reply(
                            200,
                            "OK",
                            &json!({"ok": true, "backup": backup.display().to_string()}),
                        );
                    }
                    Err(err) => {
                        return json_reply(
                            500,
                            "Internal Server Error",
                            &json!({"error": err.to_string()}),
                        );
                    }
                }
            }
        }
        "set_pinned" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            let Some(on) = json_flag(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need on"}));
            };
            slot.hub.set_pinned(id, on);
        }
        "set_comment" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            slot.hub.set_comment(id, json_text(value));
        }
        "clear" => slot.hub.clear_session(),
        "clear_undoable" => {
            slot.hub.clear_session_with_undo();
        }
        "undo_clear" => {
            slot.hub.undo_clear_session();
        }
        "expire_clear_undo" => {
            slot.hub.expire_clear_undo();
        }
        "clear_unpinned" => {
            slot.hub.clear_unpinned();
        }
        "add_marker" => {
            slot.hub.add_marker(json_text(value));
        }
        "remove_marker" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            slot.hub.remove_marker(id);
        }
        "rename_marker" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            slot.hub.rename_marker(id, json_text(value));
        }
        "resolve_break" => {
            slot.hub.resolve_break(BreakDecision {
                drop: value.get("drop").and_then(Value::as_bool).unwrap_or(false),
                headers: json_headers(value.get("headers")),
                body: json_body(value),
                status: value
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|code| u16::try_from(code).ok()),
            });
        }
        "resolve_all_breaks" => {
            slot.hub.resolve_all_breaks();
        }
        "promote_break" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            slot.hub.promote_break(id);
        }
        "touch_break" => slot.hub.touch_break(),
        "end_share" => {
            if let Some(handle) = slot.relay_push.take() {
                handle.stop();
            }
            slot.hub.end_share();
        }
        "import_har" => {
            let document = value.get("value").unwrap_or(&Value::Null);
            slot.hub.import_har(document);
        }
        "save_inline_mock" => match save_inline_mock_op(slot, value, &mut save_error) {
            Ok(meta) => mock_meta = Some(meta),
            Err(reply) => return *reply,
        },
        "begin_mobile_pairing" => {
            let ttl_secs = value
                .get("ttl_secs")
                .or_else(|| value.get("value").and_then(|v| v.get("ttl_secs")))
                .and_then(Value::as_u64);
            let ctx = web_pair_ctx(slot);
            pair_meta = Some(crate::web_mobile_sync::begin_pairing_payload(
                &ctx, None, ttl_secs,
            ));
        }
        "revoke_mobile_device" => {
            let id = value
                .get("device_id")
                .or_else(|| value.get("value").and_then(|v| v.get("device_id")))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return json_reply(400, "Bad Request", &json!({"error": "need device_id"}));
            }
            let _ = slot.hub.mobile_sync().revoke_device(trimmed);
        }
        _ => return json_reply(400, "Bad Request", &json!({"error": "unknown op"})),
    }
    if matches!(
        op,
        "set_rule_groups"
            | "set_timeouts"
            | "set_relay_accept"
            | "set_relay_token"
            | "set_relay_url"
            | "set_filter"
            | "set_active_profile"
            | "select_profile"
            | "delete_profile"
            | "sync_profiles"
            | "set_redact"
            | "save_inline_mock"
            | "begin_mobile_pairing"
            | "revoke_mobile_device"
    ) {
        slot.hub.touch();
    }
    if matches!(
        op,
        "set_bypass"
            | "set_rules"
            | "set_rule_groups"
            | "set_upstream"
            | "set_timeouts"
            | "set_proxy_auth"
            | "set_allow_hosts"
            | "set_relay_token"
            | "set_relay_url"
            | "set_filter"
            | "set_active_profile"
            | "select_profile"
            | "delete_profile"
            | "sync_profiles"
            | "set_redact"
            | "set_rules_enabled"
            | "set_breaks_enabled"
            | "set_show_tunnel_failures"
            | "set_relay_accept"
            | "reset_broken_config"
            | "save_inline_mock"
    ) {
        slot.prefs_rev = slot.prefs_rev.wrapping_add(1);
    }
    let mut body = state_value(slot);
    if let Some((mock_path, rules)) = mock_meta
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("mock_path".to_string(), json!(mock_path));
        obj.insert("rules".to_string(), json!(rules));
    }
    if let Some(payload) = pair_meta
        && let Some(obj) = body.as_object_mut()
    {
        let uri = payload.to_uri();
        obj.insert("pairing".to_string(), json!(payload));
        obj.insert("pair_uri".to_string(), json!(uri));
    }
    if let Some(err) = save_error
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert(
            "warning".to_string(),
            json!(format!("Failed to persist config to disk: {err}")),
        );
        obj.insert("save_error".to_string(), json!(err));
    }
    json_reply(200, "OK", &body)
}

fn begin_share_op(slot: &mut Slot, head: &Head, value: &Value) -> Reply {
    if slot.capture.is_none() {
        return json_reply(409, "Conflict", &json!({"error": "需要先开始抓包"}));
    }
    let minutes = value
        .get("minutes")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 480);
    let filter = value.get("filter").and_then(Value::as_str).unwrap_or("");
    let strict = value
        .get("redact_strict")
        .and_then(Value::as_bool)
        .unwrap_or(slot.prefs.redact_strict);
    let redact = crate::share::RedactOptions::new(
        value
            .get("redact")
            .and_then(Value::as_bool)
            .unwrap_or(slot.prefs.redact_export),
        value
            .get("redact_fields")
            .and_then(Value::as_str)
            .unwrap_or(&slot.prefs.redact_fields),
    )
    .with_strict(strict);
    let relay_url = value.get("relay_url").and_then(Value::as_str).unwrap_or("");
    let relay_token = value
        .get("relay_token")
        .and_then(Value::as_str)
        .unwrap_or("");
    let port = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.port())
        .unwrap_or(slot.capture_port);
    let host = share_host(header(head, "host").unwrap_or(""));
    let local_base = format!("http://{host}:{port}");
    let local_only = !slot.capture_ip.is_unspecified();
    let route = match crate::relay::share_route(relay_url, relay_token, &local_base, local_only) {
        Ok(route) => route,
        Err(crate::relay::ShareRouteError::BadUrl) => {
            return json_reply(400, "Bad Request", &json!({"error": "中继地址无效"}));
        }
        Err(crate::relay::ShareRouteError::EmptyToken) => {
            return json_reply(400, "Bad Request", &json!({"error": "中继需要口令"}));
        }
    };
    if let Some(handle) = slot.relay_push.take() {
        handle.stop();
    }
    let (id, _expires) = slot.hub.begin_share_with_redact(
        Duration::from_secs(minutes.saturating_mul(60)),
        filter,
        redact,
    );
    let is_relay = matches!(&route, crate::relay::ShareRoute::Relay(_));
    let url = match route {
        crate::relay::ShareRoute::Local { base, .. } => format!("{base}/s/{id}"),
        crate::relay::ShareRoute::Relay(base) => {
            let url = base.share_url(&id);
            let handle = crate::relay::spawn_push(
                Arc::clone(&slot.hub),
                id.clone(),
                base,
                relay_token.trim().to_string(),
                |_| {},
            );
            crate::relay::remember_push(handle.clone());
            slot.relay_push = Some(handle);
            url
        }
    };
    json_reply(
        200,
        "OK",
        &json!({
            "ok": true,
            "id": id,
            "url": url,
            "relay": is_relay,
            "local_only": local_only && !is_relay,
        }),
    )
}

fn share_host(raw: &str) -> String {
    let host = if let Some(inner) = raw.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        raw.split(':').next().unwrap_or("")
    };
    if host.is_empty() || host == "0.0.0.0" {
        "127.0.0.1".to_string()
    } else {
        host.to_string()
    }
}

async fn replay_dispatch(hub: Arc<Hub>, op: &str, value: &Value) -> Reply {
    let (tx, rx) = tokio::sync::oneshot::channel();
    match op {
        "replay" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            let edit = override_from(value);
            hub.replay_later(id, edit, move |result| {
                let _ = tx.send(match result {
                    Ok(id) => json!({"id": id}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        "replay_batch" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            let count = json_u32(value, "count", 1);
            let concurrency = json_u32(value, "concurrency", 1);
            let interval_ms = value
                .get("interval_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let edit = override_from(value);
            hub.replay_batch_later(id, count, concurrency, interval_ms, edit, move |result| {
                let _ = tx.send(match result {
                    Ok(ids) => json!({"ids": ids}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        "send_composed" => {
            let edit = override_from(value);
            hub.send_composed_later(edit, move |result| {
                let _ = tx.send(match result {
                    Ok(id) => json!({"id": id}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        _ => return json_reply(400, "Bad Request", &json!({"error": "unknown op"})),
    }
    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(value)) => json_reply(200, "OK", &value),
        _ => json_reply(200, "OK", &json!({"error": "重放超时"})),
    }
}

fn override_from(value: &Value) -> ReplayOverride {
    ReplayOverride {
        method: value
            .get("method")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        url: value
            .get("url")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        headers: json_headers(value.get("headers")),
        body: json_body(value),
    }
}

fn json_body(value: &Value) -> Option<Vec<u8>> {
    if let Some(b64) = value.get("body_b64").and_then(Value::as_str)
        && let Some(bytes) = session::base64_decode(b64)
    {
        return Some(bytes);
    }
    value
        .get("body")
        .and_then(Value::as_str)
        .map(|text| text.as_bytes().to_vec())
}

fn json_text(value: &Value) -> String {
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn json_flag(value: &Value) -> Option<bool> {
    value.get("on").and_then(Value::as_bool)
}

fn json_id(value: &Value) -> Option<u64> {
    value.get("id").and_then(Value::as_u64)
}

fn json_u32(value: &Value, key: &str, default: u32) -> u32 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
        .unwrap_or(default)
}

fn json_headers(value: Option<&Value>) -> Option<Vec<(String, String)>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let pair = item.as_array()?;
                Some((
                    pair.first()?.as_str()?.to_string(),
                    pair.get(1)?.as_str()?.to_string(),
                ))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Protocol, RelayDraft};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    #[test]
    fn web_settings_keep_capture_closed_until_a_later_start() {
        let settings = cli_settings(&args(&["--web"]), 8877).unwrap();
        assert_eq!(settings.web_port, 8080);
        assert_eq!(settings.web_bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(settings.capture_port, 8877);
        assert_eq!(settings.capture_bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        let docker = cli_settings(
            &args(&[
                "--web",
                "--web-bind",
                "0.0.0.0",
                "--bind",
                "0.0.0.0",
                "--port",
                "8877",
            ]),
            9,
        )
        .unwrap();
        assert_eq!(docker.web_bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(docker.capture_bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(docker.capture_port, 8877);
        assert!(cli_settings(&args(&["--web", "--port", "0"]), 8877).is_err());
        assert!(cli_settings(&args(&["--web", "--web-port", "0"]), 8877).is_err());
    }

    #[test]
    fn web_relay_flags_pick_modes_and_refuse_clashing_ports() {
        let plain = cli_settings(&args(&["--web"]), 8877).unwrap();
        assert!(plain.relay.is_none());
        assert!(!plain.no_capture);
        assert_eq!(plain.web_auth, None);

        let both = cli_settings(
            &args(&["--web", "--relay", "--token", "t1", "--web-auth=op:pw"]),
            8877,
        )
        .unwrap();
        let relay = both.relay.as_ref().unwrap();
        assert_eq!(relay.port, RELAY_DEFAULT_PORT);
        assert_eq!(relay.bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(relay.token.as_deref(), Some("t1"));
        assert_eq!(relay.view_auth, None);
        assert_eq!(both.web_auth.as_deref(), Some("op:pw"));
        assert!(!both.no_capture);

        let only = cli_settings(
            &args(&[
                "--web",
                "--relay",
                "--no-capture",
                "--relay-port",
                "9100",
                "--relay-bind=127.0.0.1",
                "--view-auth",
                "v:pw",
            ]),
            8877,
        )
        .unwrap();
        assert!(only.no_capture);
        let relay = only.relay.as_ref().unwrap();
        assert_eq!(
            relay.addr(),
            "127.0.0.1:9100".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(relay.view_auth.as_deref(), Some("v:pw"));

        let refused = [
            &["--web", "--no-capture"][..],
            &["--web", "--relay-port", "9100"][..],
            &["--web", "--view-auth", "v:pw"][..],
            &["--web", "--web-port", "8877"][..],
            &["--web", "--relay", "--relay-port", "8080"][..],
            &["--web", "--relay", "--relay-port", "8877"][..],
            &["--web", "--relay", "--relay-port", "0"][..],
            &["--web", "--web-auth"][..],
        ];
        for flags in refused {
            assert!(cli_settings(&args(flags), 8877).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn web_relay_listener_needs_a_token_and_honours_view_auth() {
        let mut loaded = crate::config::Config::default();
        let listen = |token: Option<&str>, view: Option<&str>| RelayListen {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            token: token.map(str::to_string),
            view_auth: view.map(str::to_string),
            prefix: None,
        };
        assert_eq!(start_relay(&listen(None, None), &loaded).err(), Some(2));
        assert_eq!(
            start_relay(&listen(Some("a b"), None), &loaded).err(),
            Some(2)
        );
        assert_eq!(
            start_relay(&listen(Some("t"), Some("nocolon")), &loaded).err(),
            Some(2)
        );
        loaded.relay_token = "from-config".into();
        assert!(start_relay(&listen(None, Some("v:pw")), &loaded).is_ok());
    }

    #[tokio::test]
    async fn web_relay_mode_serves_shares_behind_view_auth() {
        let loaded = crate::config::Config::default();
        let relay = start_relay(
            &RelayListen {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 0,
                token: Some("up".into()),
                view_auth: Some("v:pw".into()),
                prefix: None,
            },
            &loaded,
        )
        .unwrap();
        let addr = relay.addr();
        let id = "0000000a-1111-4111-8111-111111111111";
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 600;
        let document = format!(
            r#"{{"expires":{expires},"filter":"","omitted":0,"rev":1,"incremental":false,"ids":[1],"flows":[{{"id":1,"host":"web-relay.example","request_body_spilled":false,"response_body_spilled":false}}]}}"#
        );
        let (status, _) = exchange(
            addr,
            &format!(
                "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer up\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
                document.len()
            ),
        )
        .await;
        assert_eq!(status, 204);
        let (status, open) = exchange(
            addr,
            &format!("GET /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 401);
        assert!(open.contains("WWW-Authenticate: Basic"), "{open}");
        let basic = crate::session::base64_encode(b"v:pw");
        let (status, body) = exchange(
            addr,
            &format!(
                "GET /s/{id}/flows.json HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {basic}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert!(body.contains("web-relay.example"), "{body}");
    }

    #[tokio::test]
    async fn console_auth_and_no_capture_guard_the_web_port() {
        let dir = std::env::temp_dir().join(format!("zniff-web-auth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let prefs = WebPrefs {
            web_auth: "op:s3cr3t".into(),
            no_capture: true,
            ..WebPrefs::default()
        };
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
            None,
            prefs,
        )
        .unwrap();
        let web = server.addr();
        let (status, reply) = exchange(
            web,
            "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{reply}");
        assert_eq!(body_of(&reply), "ok");
        let (status, reply) = exchange(
            web,
            "HEAD /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{reply}");
        assert!(body_of(&reply).is_empty(), "{reply}");
        let good = format!("Basic {}", crate::session::base64_encode(b"op:s3cr3t"));
        let wrong = format!("Basic {}", crate::session::base64_encode(b"op:nope"));
        for path in ["/", "/api/state", "/api/flows", "/index.wasm"] {
            for auth in ["", wrong.as_str(), "Bearer op:s3cr3t"] {
                let header = if auth.is_empty() {
                    String::new()
                } else {
                    format!("Authorization: {auth}\r\n")
                };
                let started = std::time::Instant::now();
                let (status, reply) = exchange(
                    web,
                    &format!("GET {path} HTTP/1.1\r\nHost: x\r\n{header}Connection: close\r\n\r\n"),
                )
                .await;
                assert_eq!(status, 401, "{path} {auth:?}");
                assert!(
                    reply.contains("WWW-Authenticate: Basic realm=\"zniff web\""),
                    "{reply}"
                );
                assert!(started.elapsed() >= Duration::from_millis(250));
            }
        }
        let body = r#"{"on":true}"#;
        let unauth = format!(
            "POST /api/capture HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(exchange(web, &unauth).await.0, 401);

        let (status, page) = exchange(
            web,
            &format!(
                "GET / HTTP/1.1\r\nHost: x\r\nAuthorization: {good}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200, "{page}");
        let start = format!(
            "POST /api/capture HTTP/1.1\r\nHost: x\r\nAuthorization: {good}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (status, reply) = exchange(web, &start).await;
        assert_eq!(status, 403, "{reply}");
        assert!(body_of(&reply).contains("--no-capture"), "{reply}");
        assert!(body_of(&reply).contains("\"capturing\":false"), "{reply}");
        assert!(
            std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, capture_port)).is_err(),
            "capture port must stay closed"
        );
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choose_web_root_uses_env_then_repo_then_app_dir() {
        let root = std::env::temp_dir().join(format!("zniff-web-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let env_dir = root.join("env");
        let repo = root.join("repo");
        let app = root.join("appdir");
        let sys_dir = root.join("sys");
        let empty = root.join("empty");
        std::fs::create_dir_all(&env_dir).unwrap();
        std::fs::create_dir_all(repo.join("app/.nsh/web")).unwrap();
        std::fs::create_dir_all(app.join(".nsh/web")).unwrap();
        std::fs::create_dir_all(&sys_dir).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(env_dir.join("index.html"), b"e").unwrap();
        std::fs::write(repo.join("app/.nsh/web/index.html"), b"r").unwrap();
        std::fs::write(app.join(".nsh/web/index.html"), b"a").unwrap();
        std::fs::write(sys_dir.join("index.html"), b"s").unwrap();
        assert_eq!(
            choose_web_root(Some(&env_dir), Some(&repo)).unwrap(),
            env_dir
        );
        assert_eq!(
            choose_web_root(Some(&empty), Some(&repo)).unwrap(),
            repo.join("app/.nsh/web")
        );
        assert_eq!(
            choose_web_root(None, Some(&app)).unwrap(),
            app.join(".nsh/web")
        );
        assert!(choose_web_root(None, Some(&root)).is_none());
        assert_eq!(
            choose_web_root_with_fallback(None, Some(&empty), Some(&sys_dir)).unwrap(),
            sys_dir
        );
        assert_eq!(
            choose_web_root_with_fallback(Some(&empty), Some(&repo), Some(&sys_dir)).unwrap(),
            repo.join("app/.nsh/web")
        );
        assert_eq!(
            choose_web_root_with_fallback(Some(&env_dir), Some(&repo), Some(&sys_dir)).unwrap(),
            env_dir
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn packaged_root_replaces_the_small_console() {
        let dir = std::env::temp_dir().join(format!("zniff-web-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), b"<!doctype html>shared-ui").unwrap();
        std::fs::write(dir.join("app.wasm"), b"raw-wasm").unwrap();
        std::fs::write(dir.join("app.wasm.br"), b"br-wasm").unwrap();
        std::fs::write(dir.join("app.wasm.gz"), b"gz-wasm").unwrap();
        let ca_dir = dir.join("ca");
        std::fs::create_dir_all(&ca_dir).unwrap();
        let ca = Arc::new(Ca::open(&ca_dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let server = WebServer::start_with(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            Some(dir.clone()),
        )
        .unwrap();
        let (status, page) = exchange(
            server.addr(),
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(page.contains("shared-ui"), "{page}");
        assert!(!page.contains("开始"), "{page}");

        let (status, br_reply) = exchange(
            server.addr(),
            "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip, br\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            br_reply.contains("Content-Type: application/wasm\r\n"),
            "{br_reply}"
        );
        assert!(br_reply.contains("Content-Encoding: br\r\n"), "{br_reply}");
        assert!(br_reply.contains("Vary: Accept-Encoding\r\n"), "{br_reply}");
        assert_eq!(body_of(&br_reply), "br-wasm");

        let (status, gz_reply) = exchange(
            server.addr(),
            "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Encoding: gzip, br;q=0\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            gz_reply.contains("Content-Type: application/wasm\r\n"),
            "{gz_reply}"
        );
        assert!(
            gz_reply.contains("Content-Encoding: gzip\r\n"),
            "{gz_reply}"
        );
        assert!(gz_reply.contains("Vary: Accept-Encoding\r\n"), "{gz_reply}");
        assert_eq!(body_of(&gz_reply), "gz-wasm");

        let (status, raw_reply) = exchange(
            server.addr(),
            "GET /app.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            raw_reply.contains("Content-Type: application/wasm\r\n"),
            "{raw_reply}"
        );
        assert!(!raw_reply.contains("Content-Encoding:"), "{raw_reply}");
        assert!(
            raw_reply.contains("Vary: Accept-Encoding\r\n"),
            "{raw_reply}"
        );
        assert_eq!(body_of(&raw_reply), "raw-wasm");

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn console_stays_up_and_capture_port_opens_only_while_started() {
        let dir = std::env::temp_dir().join(format!("zniff-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            hub.clone(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
        )
        .unwrap();
        let web = server.addr();
        let capture = SocketAddr::from((Ipv4Addr::LOCALHOST, capture_port));

        let (status, page) = exchange(
            web,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(page.contains("开始"), "{page}");
        assert!(page.contains("api/capture"), "{page}");
        assert!(!page.contains("zniff-ca.crt"), "{page}");
        let (status, english) = exchange(
            web,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Language: en\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(english.contains("Start"), "{english}");

        let (status, state) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(state.contains("\"capturing\":false"), "{state}");
        assert!(refused(capture).await);

        let (status, _) = exchange(
            web,
            "CONNECT beta.test:443 HTTP/1.1\r\nHost: beta.test:443\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 403);
        let (status, _) = exchange(
            web,
            "GET http://beta.test/secret HTTP/1.1\r\nHost: beta.test\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 403);
        let (status, text) = exchange(
            web,
            "POST /api/capture HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 411, "{text}");
        assert_eq!(hub.with_session(|session| session.len()), 0);
        let (status, empty) = exchange(
            web,
            "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{empty}");
        let empty_json: Value = serde_json::from_str(body_of(&empty)).unwrap();
        assert_eq!(empty_json["total"], 0, "{empty}");
        assert_eq!(
            empty_json["flows"].as_array().map(Vec::len),
            Some(0),
            "{empty}"
        );

        let (status, started) = post(web, "/api/capture", r#"{"on":true}"#).await;
        assert_eq!(status, 200, "{started}");
        assert!(started.contains("\"capturing\":true"), "{started}");
        assert!(started.contains(&capture.to_string()), "{started}");

        let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = origin.accept().await.unwrap();
            let mut buf = vec![0_u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = b"hello-web";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.write_all(body).await;
        });
        let (status, proxied) = exchange(
            capture,
            &format!(
                "GET http://{origin_addr}/hi HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200, "{proxied}");
        assert!(proxied.contains("hello-web"), "{proxied}");

        let (status, flows) = exchange(
            web,
            "GET /api/flows?filter=path:/hi HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{flows}");
        let listed: Value = serde_json::from_str(body_of(&flows)).unwrap();
        assert_eq!(listed["total"], 1, "{flows}");
        let id = listed["flows"][0]["id"].as_u64().unwrap();
        assert_eq!(listed["flows"][0]["path"], "/hi");
        let (status, detail) = exchange(
            web,
            &format!(
                "GET /api/flows/{id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200, "{detail}");
        assert!(body_of(&detail).contains("hello-web"), "{detail}");

        let (status, install) = exchange(
            capture,
            "GET /zniff HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{install}");
        assert!(install.contains("zniff-ca.crt"), "{install}");

        let share = "550e8400-e29b-41d4-a716-446655440000";
        hub.with_session(|session| {
            session.sync_relay_share(
                share,
                vec![RelayDraft {
                    remote_id: 3,
                    protocol: Protocol::Http11,
                    method: "GET".into(),
                    host: "beta.test".into(),
                    path: "/relayed".into(),
                    url: "http://beta.test/relayed".into(),
                    status: Some(200),
                    error: None,
                    request_headers: Vec::new(),
                    response_headers: Vec::new(),
                    request_body: Vec::new(),
                    response_body: b"from-relay".to_vec(),
                    request_bytes: 0,
                    response_bytes: 10,
                    ttfb: None,
                    total: Some(Duration::from_millis(4)),
                    comment: String::new(),
                    rule_hit: String::new(),
                    messages: Vec::new(),
                }],
            );
        });
        let (status, relayed) = exchange(
            web,
            "GET /api/flows?filter=host:beta.test HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{relayed}");
        assert!(body_of(&relayed).contains("550e8400"), "{relayed}");
        assert!(!body_of(&relayed).contains("/hi"), "{relayed}");

        let (status, cleared) = post(web, "/api/clear", "{}").await;
        assert_eq!(status, 200, "{cleared}");
        assert!(cleared.contains("\"flows\":0"), "{cleared}");
        assert!(cleared.contains("\"capturing\":true"), "{cleared}");

        let (status, stopped) = post(web, "/api/capture", r#"{"on":false}"#).await;
        assert_eq!(status, 200, "{stopped}");
        assert!(stopped.contains("\"capturing\":false"), "{stopped}");
        assert!(refused(capture).await);
        let (status, _) = exchange(
            web,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);

        let (status, again) = post(web, "/api/capture", r#"{"on":true}"#).await;
        assert_eq!(status, 200, "{again}");
        assert!(again.contains("\"capturing\":true"), "{again}");
        drop(server);
        assert!(refused(capture).await);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn capture_bind_failure_leaves_the_console_up() {
        let dir = std::env::temp_dir().join(format!("zniff-web-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            port,
        )
        .unwrap();
        let (status, body) = post(server.addr(), "/api/capture", r#"{"on":true}"#).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("\"capturing\":false"), "{body}");
        assert!(body.contains("\"error\":"), "{body}");
        assert!(!body.contains("\"error\":\"\""), "{body}");
        let (status, page) = exchange(
            server.addr(),
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{page}");
        drop(held);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn hub_set_rules_stays_on_the_server_and_capture_stays_closed() {
        let dir = std::env::temp_dir().join(format!("zniff-web-hub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
        )
        .unwrap();
        let capture = SocketAddr::from((Ipv4Addr::LOCALHOST, capture_port));
        let (status, body) = post(
            server.addr(),
            "/api/hub",
            r#"{"op":"set_rules","text":"delay example.test / 1ms"}"#,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("delay example.test / 1ms"), "{body}");
        assert!(body.contains("\"capturing\":false"), "{body}");
        assert!(refused(capture).await);
        let (status, state) = exchange(
            server.addr(),
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{state}");
        assert!(
            body_of(&state).contains("delay example.test / 1ms"),
            "{state}"
        );
        let (status, unknown) = post(server.addr(), "/api/hub", r#"{"op":"nope"}"#).await;
        assert_eq!(status, 400, "{unknown}");
        drop(server);
        assert!(refused(capture).await);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn hub_set_rules_reports_save_error_when_config_is_broken() {
        let dir = std::env::temp_dir().join(format!("zniff-web-broken-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let broken_toml = "listen_port = 8883\nrules = \"\"\"\nheader 127.0.0.1/echo req set X-Win \"C:\\Users\\me\\a.json\"\n\"\"\"\n";
        let cfg_path = crate::config::config_path_for(&dir, false);
        std::fs::write(&cfg_path, broken_toml).unwrap();

        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let prefs = WebPrefs {
            config_dir: Some(dir.clone()),
            dev_mode: false,
            ..WebPrefs::default()
        };
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
            None,
            prefs,
        )
        .unwrap();

        let (status, body) = post(
            server.addr(),
            "/api/hub",
            r#"{"op":"set_rules","text":"cors test.example.com"}"#,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("cors test.example.com"), "{body}");
        assert!(body.contains("\"save_error\":"), "{body}");
        assert!(
            body.contains("\"warning\":\"Failed to persist config to disk:"),
            "{body}"
        );
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), broken_toml);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn binary_bodies_metadata_exports_and_profile_prefs_roundtrip() {
        let dir = std::env::temp_dir().join(format!("zniff-web-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());

        let raw_req = vec![0x00, 0xff, 0x89, b'R', b'E', b'Q'];
        let raw_res = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00];
        let flow_id = hub.with_session(|session| {
            let id = session.open(session::FlowDraft {
                protocol: Protocol::Http2,
                method: "POST".into(),
                host: "img.example.test".into(),
                path: "/icon.png".into(),
                url: "https://img.example.test/icon.png".into(),
                request_headers: vec![("Content-Type".into(), "application/octet-stream".into())],
            });
            session.set_conn_info(
                id,
                session::ConnInfo {
                    dns_ms: Some(3),
                    tcp_ms: Some(9),
                    tls_ms: Some(14),
                    reused: false,
                    server_addr: "93.184.216.34:443".into(),
                    tls_version: "TLSv1.3".into(),
                    client_cert: String::new(),
                    dialed_before_start: true,
                },
            );
            session.set_rule_hit_details(
                id,
                "header",
                vec![session::RuleHit {
                    group_name: Some("api".into()),
                    line_no: 2,
                    verb: "header".into(),
                }],
            );
            session.append_body(id, Direction::Request, &raw_req);
            session.set_response(
                id,
                200,
                vec![("Content-Type".into(), "image/png".into())],
                Some(Protocol::Http2),
            );
            session.append_body(id, Direction::Response, &raw_res);
            session.set_encoding_error(id, Direction::Response, "trailing garbage");
            session.mark_finished(id);
            let other = session.open(session::FlowDraft {
                protocol: Protocol::Http11,
                method: "GET".into(),
                host: "other.example.test".into(),
                path: "/ping".into(),
                url: "http://other.example.test/ping".into(),
                request_headers: vec![("Authorization".into(), "Bearer top-secret".into())],
            });
            session.set_response(other, 204, Vec::new(), None);
            session.mark_finished(other);
            id
        });

        let initial_cfg = crate::config::Config::default_for(false);
        let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub.clone(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            None,
            prefs,
        )
        .unwrap();
        let web = server.addr();

        // Filtered `/api/flows` returns matched `total = 1` AND full `session_total = 2`,
        // plus `rule_hit`, `response_ms`, and `conn_info`.
        let (status, list_raw) = exchange(
            web,
            "GET /api/flows?filter=host:img.example.test HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{list_raw}");
        let listed: Value = serde_json::from_str(body_of(&list_raw)).unwrap();
        assert_eq!(listed["total"], 1);
        assert_eq!(listed["session_total"], 2);
        assert_eq!(listed["flows"][0]["rule_hit"], "header");
        assert_eq!(
            listed["flows"][0]["rule_hits"],
            json!([{ "group": "api", "line": 2, "verb": "header" }])
        );
        assert!(listed["flows"][0]["response_ms"].as_u64().is_some());
        assert_eq!(listed["flows"][0]["conn_info"]["tls_version"], "TLSv1.3");
        assert_eq!(listed["flows"][0]["conn_info"]["dns_ms"], 3);

        // `/api/flows/{id}` preserves exact binary bytes via base64 and surfaces encoding error.
        let (status, detail_raw) = exchange(
            web,
            &format!(
                "GET /api/flows/{flow_id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200, "{detail_raw}");
        let detail: Value = serde_json::from_str(body_of(&detail_raw)).unwrap();
        assert_eq!(detail["request_binary"], true);
        assert_eq!(detail["response_binary"], true);
        assert_eq!(
            session::base64_decode(detail["request_body_b64"].as_str().unwrap()).unwrap(),
            raw_req
        );
        assert_eq!(
            session::base64_decode(detail["response_body_b64"].as_str().unwrap()).unwrap(),
            raw_res
        );
        assert_eq!(detail["response_encoding_error"], "trailing garbage");

        // `override_from` decodes binary `body_b64` losslessly.
        let b64_payload = session::base64_encode(&raw_res);
        let parsed_override = override_from(&json!({
            "method": "POST",
            "url": "http://127.0.0.1:9/bin",
            "body_b64": b64_payload,
        }));
        assert_eq!(parsed_override.body.as_deref(), Some(raw_res.as_slice()));

        // Profile sync, select, redact, and HAR/HTML export endpoints.
        let sync_req = json!({
            "op": "sync_profiles",
            "active_profile": "Staging",
            "saved_profiles": [{
                "name": "Staging",
                "filter": "host:img.example.test",
                "bypass_hosts": "internal.local",
                "rules": "delay img.example.test / 5ms",
                "upstream_proxy": "",
                "rules_enabled": true,
                "breaks_enabled": false,
                "show_tunnel_failures": true
            }]
        })
        .to_string();
        let (status, _) = post(web, "/api/hub", &sync_req).await;
        assert_eq!(status, 200);
        let (status, selected_state) = post(
            web,
            "/api/hub",
            r#"{"op":"select_profile","name":"staging"}"#,
        )
        .await;
        assert_eq!(status, 200, "{selected_state}");
        let state_json: Value = serde_json::from_str(body_of(&selected_state)).unwrap();
        assert_eq!(state_json["prefs"]["active_profile"], "Staging");
        assert_eq!(state_json["prefs"]["filter"], "host:img.example.test");
        assert_eq!(state_json["prefs"]["breaks_enabled"], false);
        assert_eq!(state_json["prefs"]["show_tunnels"], true);

        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_redact","on":true,"fields":"x-extra"}"#,
        )
        .await;
        assert_eq!(status, 200);

        let persisted = crate::config::load_mode(&dir, false);
        assert_eq!(persisted.active_profile, "Staging");
        assert_eq!(persisted.saved_profiles.len(), 1);
        assert!(persisted.redact_export);

        let (status, har_resp) = exchange(
            web,
            "GET /api/export.har HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(!har_resp.contains("top-secret"), "{har_resp}");
        assert!(har_resp.contains("\"entries\""), "{har_resp}");

        let (status, html_resp) = exchange(
            web,
            "GET /api/export.html?zh=0 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(!html_resp.contains("top-secret"), "{html_resp}");

        let (status, oa_resp) = exchange(
            web,
            "GET /api/export.openapi.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(oa_resp.contains("\"openapi\": \"3.0.3\""), "{oa_resp}");
        let (status, oa_yaml_resp) = exchange(
            web,
            "GET /api/export.openapi.yaml HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(oa_yaml_resp.contains("openapi: 3.0.3"), "{oa_yaml_resp}");
        assert!(!oa_resp.contains("top-secret"), "{oa_resp}");

        let (status, postman_resp) = exchange(
            web,
            "GET /api/export.postman HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            postman_resp.contains("schema.getpostman.com/json/collection/v2.1.0"),
            "{postman_resp}"
        );
        assert!(!postman_resp.contains("top-secret"), "{postman_resp}");

        let (status, bruno_resp) = exchange(
            web,
            "GET /api/export.bruno HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(bruno_resp.contains("meta {"), "{bruno_resp}");
        assert!(!bruno_resp.contains("top-secret"), "{bruno_resp}");

        let (status, http_resp) = exchange(
            web,
            "GET /api/export.http HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(http_resp.contains("### #"), "{http_resp}");
        assert!(!http_resp.contains("top-secret"), "{http_resp}");

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn flow_body_download_reads_spilled_bytes_and_respects_redaction() {
        let dir = std::env::temp_dir().join(format!(
            "zniff-web-body-{}-{}",
            std::process::id(),
            crate::clock::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        // > 16 KB so `mark_finished` spills the unpinned response body to disk.
        let large_padding = "x".repeat(20 * 1024);
        let json_payload =
            format!(r#"{{"access_token":"tok_download_123","pad":"{large_padding}"}}"#);
        let bin_payload: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff];

        let (json_id, bin_id) = hub.with_session(|session| {
            let j_id = session.open(session::FlowDraft {
                protocol: Protocol::Http11,
                method: "GET".into(),
                host: "api.example.test".into(),
                path: "/v1/token".into(),
                url: "https://api.example.test/v1/token".into(),
                request_headers: Vec::new(),
            });
            session.set_response(
                j_id,
                200,
                vec![(
                    "Content-Type".into(),
                    "application/json; charset=utf-8".into(),
                )],
                None,
            );
            session.append_body(j_id, Direction::Response, json_payload.as_bytes());
            session.mark_finished(j_id);

            let b_id = session.open(session::FlowDraft {
                protocol: Protocol::Http11,
                method: "GET".into(),
                host: "cdn.example.test".into(),
                path: "/logo".into(),
                url: "https://cdn.example.test/logo".into(),
                request_headers: Vec::new(),
            });
            session.set_response(b_id, 200, Vec::new(), None);
            session.append_body(b_id, Direction::Response, &bin_payload);
            session.mark_finished(b_id);
            (j_id, b_id)
        });

        let initial_cfg = crate::config::Config::default_for(false);
        let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            None,
            prefs,
        )
        .unwrap();
        let web = server.addr();

        // 1. Spilled JSON body downloads intact with Content-Type and .json filename when redaction is off.
        let (status, resp_raw) = exchange(
            web,
            &format!(
                "GET /api/flows/{json_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200, "{resp_raw}");
        assert!(
            resp_raw.contains("Content-Type: application/json; charset=utf-8\r\n"),
            "{resp_raw}"
        );
        assert!(
            resp_raw.contains(&format!(
                "Content-Disposition: attachment; filename=\"flow-{json_id}.json\"\r\n"
            )),
            "{resp_raw}"
        );
        assert_eq!(body_of(&resp_raw), json_payload);

        // 2. Binary body without Content-Type falls back to application/octet-stream + .bin.
        let mut sock = TcpStream::connect(web).await.unwrap();
        sock.write_all(
            format!(
                "GET /api/flows/{bin_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut raw_bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), sock.read_to_end(&mut raw_bytes))
            .await
            .unwrap()
            .unwrap();
        let sep = header_end(&raw_bytes).unwrap();
        let head_str = std::str::from_utf8(&raw_bytes[..sep]).unwrap();
        assert!(head_str.contains("Content-Type: application/octet-stream\r\n"));
        assert!(head_str.contains(&format!(
            "Content-Disposition: attachment; filename=\"flow-{bin_id}.bin\"\r\n"
        )));
        assert_eq!(&raw_bytes[sep..], bin_payload.as_slice());

        // 3. Enabling redact_export + redact_strict sanitizes JSON and masks binary bodies.
        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_redact","on":true,"strict":true,"fields":""}"#,
        )
        .await;
        assert_eq!(status, 200);

        let (status, redacted_json_resp) = exchange(
            web,
            &format!(
                "GET /api/flows/{json_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert!(!body_of(&redacted_json_resp).contains("tok_download_123"));
        assert!(body_of(&redacted_json_resp).contains("[REDACTED]"));

        let (status, strict_bin_resp) = exchange(
            web,
            &format!(
                "GET /api/flows/{bin_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            body_of(&strict_bin_resp).as_bytes(),
            crate::share::STRICT_REDACTED_BODY
        );

        // 4. Unknown flow returns 404.
        let (status, _) = exchange(
            web,
            "GET /api/flows/999999/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 404);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_hub_sets_and_exposes_proxy_auth() {
        let dir = std::env::temp_dir().join(format!("zniff-web-auth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            hub.clone(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
        )
        .unwrap();
        let web = server.addr();

        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_proxy_auth","text":"  admin:pass123  "}"#,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(hub.proxy_auth_text(), "admin:pass123");

        let (status, raw_state) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
        assert_eq!(state["prefs"]["proxy_auth"], "admin:pass123");

        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_allow_hosts","text":"  api.vicanso.dev\n*.staging.vicanso.dev  "}"#,
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(
            hub.allow_hosts_text(),
            "api.vicanso.dev\n*.staging.vicanso.dev"
        );

        hub.configure_allow_hosts("locked.vicanso.dev", true, true);
        let (status, locked_body) =
            post(web, "/api/hub", r#"{"op":"set_allow_hosts","text":"*"}"#).await;
        assert_eq!(status, 403, "{locked_body}");
        assert_eq!(hub.allow_hosts_text(), "locked.vicanso.dev");

        hub.record_allow_denied("blocked.vicanso.dev");
        hub.record_allow_denied("blocked.vicanso.dev");
        hub.record_allow_denied("other.vicanso.dev");

        let (status, raw_hub) = exchange(
            web,
            "GET /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let hub_status: Value = serde_json::from_str(body_of(&raw_hub)).unwrap();
        assert_eq!(hub_status["allow_hosts"], "locked.vicanso.dev");
        assert_eq!(hub_status["allow_hosts_locked"], true);
        assert_eq!(hub_status["allow_denied_total"], 3);
        assert_eq!(
            hub_status["allow_denied_hosts"],
            json!([["blocked.vicanso.dev", 2], ["other.vicanso.dev", 1]])
        );

        let (status, raw_state) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
        assert_eq!(state["prefs"]["allow_hosts"], "locked.vicanso.dev");
        assert_eq!(state["prefs"]["allow_hosts_strict"], true);
        assert_eq!(state["prefs"]["allow_hosts_locked"], true);
        assert_eq!(state["allow_denied_total"], 3);
        assert_eq!(
            state["allow_denied_hosts"],
            json!([["blocked.vicanso.dev", 2], ["other.vicanso.dev", 1]])
        );

        let (status, _) = post(web, "/api/hub", r#"{"op":"reset_allow_denied"}"#).await;
        assert_eq!(status, 200);
        assert_eq!(hub.allow_denied_summary().total, 0);
        let (status, raw_hub_after) = exchange(
            web,
            "GET /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let hub_after: Value = serde_json::from_str(body_of(&raw_hub_after)).unwrap();
        assert_eq!(hub_after["allow_denied_total"], 0);
        assert_eq!(hub_after["allow_denied_hosts"], json!([]));

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_state_lite_omits_static_prefs_and_keeps_runtime_fields() {
        let dir = std::env::temp_dir().join(format!("zniff-web-state-lite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            hub.clone(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
        )
        .unwrap();
        let web = server.addr();

        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_bypass","text":"localhost\nexample.com"}"#,
        )
        .await;
        assert_eq!(status, 200);
        let (status, _) = post(
            web,
            "/api/hub",
            r#"{"op":"set_rules","text":"map-local https://a.test/x status=200 body=ok"}"#,
        )
        .await;
        assert_eq!(status, 200);
        let (status, _) = post(web, "/api/hub", r#"{"op":"set_proxy_auth","text":"u:p"}"#).await;
        assert_eq!(status, 200);

        let (status, raw_full) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let full: Value = serde_json::from_str(body_of(&raw_full)).unwrap();
        assert_eq!(full["prefs"]["bypass"], "localhost\nexample.com");
        assert!(full["prefs"].get("rules").is_some());
        assert!(full["prefs"].get("saved_profiles").is_some());
        assert!(full["prefs"].get("profile_history").is_some());

        let (status, raw_lite) = exchange(
            web,
            "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let lite: Value = serde_json::from_str(body_of(&raw_lite)).unwrap();
        assert_eq!(lite["capturing"], false);
        assert!(lite.get("listen_port").is_some());
        assert!(lite.get("generation").is_some());
        assert!(lite.get("session_rev").is_some());
        assert_eq!(lite["error"], "");
        assert_eq!(lite["share_id"], "");
        assert!(lite["paused_queue"].is_array());
        assert_eq!(lite["prefs"]["proxy_auth"], "u:p");
        assert!(lite["prefs"].get("allow_hosts").is_some());
        assert!(lite["prefs"].get("allow_hosts_strict").is_some());
        assert!(lite["prefs"].get("allow_hosts_locked").is_some());
        assert!(lite["prefs"].get("rules_enabled").is_some());
        assert!(lite["prefs"].get("breaks_enabled").is_some());
        assert!(lite["prefs"].get("show_tunnels").is_some());
        assert!(lite["prefs"].get("relay_accept").is_some());
        assert!(lite["prefs"].get("rules").is_none());
        assert!(lite["prefs"].get("bypass").is_none());
        assert!(lite["prefs"].get("upstream").is_none());
        assert!(lite["prefs"].get("saved_profiles").is_none());
        assert!(lite["prefs"].get("profile_history").is_none());
        assert!(lite["prefs"].get("filter").is_none());

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_settings_parses_web_and_relay_prefixes() {
        let parsed = cli_settings(
            &[
                "--web".into(),
                "--web-prefix".into(),
                "zniff/".into(),
                "--relay".into(),
                "--token".into(),
                "t".into(),
                "--relay-prefix=/ops/relay/".into(),
            ],
            8877,
        )
        .unwrap();
        assert_eq!(parsed.web_prefix.as_deref(), Some("/zniff"));
        assert_eq!(
            parsed.relay.as_ref().and_then(|r| r.prefix.as_deref()),
            Some("/ops/relay")
        );

        assert!(
            cli_settings(
                &["--web".into(), "--web-prefix".into(), "/api".into()],
                8877
            )
            .is_err()
        );
        assert!(
            cli_settings(
                &["--web".into(), "--relay-prefix".into(), "/r".into()],
                8877
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn web_prefix_routes_redirect_assets_api_and_health() {
        let dir = std::env::temp_dir().join(format!("zniff-web-prefix-{}", std::process::id()));
        let web_root = dir.join("www");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&web_root).unwrap();
        std::fs::write(web_root.join("index.html"), b"<html>zniff-wasm</html>").unwrap();
        std::fs::write(web_root.join("nsh.test.wasm"), b"wasmbytes").unwrap();

        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let prefs = WebPrefs {
            web_auth: "ops:secret".into(),
            web_prefix: "/zniff".into(),
            ..WebPrefs::default()
        };
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
            Some(web_root),
            prefs,
        )
        .unwrap();
        let web = server.addr();

        for path in ["/health", "/zniff/health"] {
            let (status, resp) = exchange(
                web,
                &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
            )
            .await;
            assert_eq!(status, 200, "{path}: {resp}");
            assert_eq!(body_of(&resp), "ok", "{path}");
        }

        let (status, redir) = exchange(
            web,
            "GET /zniff HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 302, "{redir}");
        assert!(redir.contains("Location: /zniff/\r\n"), "{redir}");

        let (status, redir_q) = exchange(
            web,
            "GET /zniff?x=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 302, "{redir_q}");
        assert!(redir_q.contains("Location: /zniff/?x=1\r\n"), "{redir_q}");

        let (status, unauth) = exchange(
            web,
            "GET /zniff/ HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 401, "{unauth}");

        let auth = crate::session::base64_encode(b"ops:secret");
        let (status, index_resp) = exchange(
            web,
            &format!(
                "GET /zniff/ HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body_of(&index_resp), "<html>zniff-wasm</html>");

        let (status, wasm_resp) = exchange(
            web,
            &format!(
                "GET /zniff/nsh.test.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            wasm_resp.contains("Content-Type: application/wasm"),
            "{wasm_resp}"
        );
        assert_eq!(body_of(&wasm_resp), "wasmbytes");

        let (status, state_resp) = exchange(
            web,
            &format!(
                "GET /zniff/api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        let state: Value = serde_json::from_str(body_of(&state_resp)).unwrap();
        assert_eq!(state["capturing"], false);

        for outside in ["/", "/api/state", "/zniff-other/"] {
            let (status, resp) = exchange(
                web,
                &format!(
                    "GET {outside} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Basic {auth}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            assert_eq!(status, 404, "{outside}: {resp}");
        }

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_supports_keep_alive_and_immutable_static_cache_headers() {
        let dir = std::env::temp_dir().join(format!("zniff-web-p0-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let web_root = dir.join("web");
        let chunk_dir = web_root.join("browser.bddb1349e4");
        std::fs::create_dir_all(&chunk_dir).unwrap();
        std::fs::write(web_root.join("index.html"), "<html>ok</html>").unwrap();
        std::fs::write(web_root.join("nsh.a5967f7600.wasm"), b"\x00asm").unwrap();
        std::fs::write(chunk_dir.join("chunk.js"), b"export const x = 1;").unwrap();

        let ca_dir = dir.join("ca");
        std::fs::create_dir_all(&ca_dir).unwrap();
        let ca = Arc::new(Ca::open(&ca_dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let server = WebServer::start_with(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            Some(web_root),
        )
        .unwrap();
        let addr = server.addr();

        let mut sock = TcpStream::connect(addr).await.unwrap();
        sock.write_all(
            b"GET /nsh.a5967f7600.wasm HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n\
              GET /browser.bddb1349e4/chunk.js HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n\
              GET /index.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), sock.read_to_end(&mut raw))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&raw);
        let responses: Vec<&str> = text.split("HTTP/1.1 ").skip(1).collect();
        assert_eq!(responses.len(), 3, "expected 3 keep-alive replies: {text}");
        assert!(
            responses[0].contains("Connection: keep-alive\r\n")
                && responses[0].contains("Cache-Control: public, max-age=31536000, immutable\r\n"),
            "wasm reply: {}",
            responses[0]
        );
        assert!(
            responses[1].contains("Connection: keep-alive\r\n")
                && responses[1].contains("Cache-Control: public, max-age=31536000, immutable\r\n"),
            "chunk reply: {}",
            responses[1]
        );
        assert!(
            responses[2].contains("Connection: close\r\n")
                && responses[2].contains("Cache-Control: no-store\r\n"),
            "index reply: {}",
            responses[2]
        );

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn static_cache_and_mime_cover_hashed_fonts_and_icons() {
        assert_eq!(
            static_cache_control("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            static_cache_control("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf.br"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            static_cache_control("icons/192.a1b2c3d4e5.png"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(static_cache_control("manifest.webmanifest"), "no-store");
        assert_eq!(static_cache_control("index.html"), "no-store");

        assert_eq!(
            static_mime(Path::new("fonts/JetBrainsMonoNL-Regular.a1b2c3d4e5.ttf")),
            "font/ttf"
        );
        assert_eq!(static_mime(Path::new("font.woff2")), "font/woff2");
        assert_eq!(static_mime(Path::new("favicon.ico")), "image/x-icon");
        assert_eq!(
            static_mime(Path::new("icons/192.a1b2c3d4e5.png")),
            "image/png"
        );
    }

    #[cfg(unix)]
    #[test]
    fn postprocess_web_injects_boot_progress_and_is_idempotent() {
        let dir =
            std::env::temp_dir().join(format!("zniff-postprocess-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("icons")).unwrap();
        std::fs::write(dir.join("nsh.cccccccccc.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        std::fs::write(dir.join("icons/180.dddddddddd.png"), b"png").unwrap();
        std::fs::write(
            dir.join("nsh-page.aaaaaaaaaa.css"),
            b"html, body { margin: 0; }\n.spinner { width: 22px; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("nsh-start.bbbbbbbbbb.js"),
            concat!(
                "const app = {};\n",
                "let player;\n",
                "try {\n",
                "  const { createPlayer } = await import(url(app.runtime));\n",
                "  player = await createPlayer(null, {\n",
                "    wasm: take(app.wasm),\n",
                "  });\n",
                "} catch (err) {}\n",
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("index.html"),
            concat!(
                "<!doctype html><html><head>",
                "<meta name=\"theme-color\" content=\"#ffffff\" media=\"(prefers-color-scheme: light)\">",
                "<meta name=\"theme-color\" content=\"#000000\" media=\"(prefers-color-scheme: dark)\">",
                "<link rel=\"stylesheet\" href=\"nsh-page.aaaaaaaaaa.css\">",
                "</head><body>",
                "<div id=\"status\" role=\"status\" aria-live=\"polite\"><div class=\"spinner\" aria-label=\"Loading\"></div></div>",
                "<script type=\"application/json\" id=\"nsh-app\">{\"id\":\"dev.zniff.app\",\"wasm\":\"nsh.cccccccccc.wasm\",\"runtime\":\"./nsh.0000000000.js\"}</script>",
                "<script type=\"module\" src=\"nsh-start.bbbbbbbbbb.js\"></script>",
                "</body></html>\n",
            ),
        )
        .unwrap();

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let script = repo_root.join("scripts/postprocess-web.sh");
        let fonts = repo_root.join("app/assets/fonts");
        let run = || {
            std::process::Command::new("sh")
                .args([&script, &dir, &fonts])
                .output()
                .unwrap()
        };
        let first = run();
        assert!(
            first.status.success(),
            "first postprocess run failed: {}",
            String::from_utf8_lossy(&first.stderr)
        );
        let find_one = |prefix: &str, ext: &str| {
            std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                .find(|name| name.starts_with(prefix) && name.ends_with(ext))
                .unwrap_or_else(|| panic!("missing {prefix}*{ext}"))
        };
        let wasm_name = find_one("nsh.", ".wasm");
        let css_name = find_one("nsh-page.", ".css");
        let js_name = find_one("nsh-start.", ".js");
        assert_ne!(css_name, "nsh-page.aaaaaaaaaa.css");
        assert_ne!(js_name, "nsh-start.bbbbbbbbbb.js");

        let wasm_len = std::fs::metadata(dir.join(&wasm_name)).unwrap().len();
        let html_1 = std::fs::read(dir.join("index.html")).unwrap();
        let css_1 = std::fs::read(dir.join(&css_name)).unwrap();
        let js_1 = std::fs::read(dir.join(&js_name)).unwrap();
        let html_text = std::str::from_utf8(&html_1).unwrap();
        assert!(html_text.contains(&format!("\"wasmBytes\":{wasm_len},")));
        assert!(html_text.contains("class=\"zniff-boot\""));
        assert!(html_text.contains("role=\"progressbar\""));
        assert!(html_text.contains(&css_name) && html_text.contains(&js_name));
        assert!(dir.join("index.html.gz").is_file());

        let second = run();
        assert!(
            second.status.success(),
            "second postprocess run failed: {}",
            String::from_utf8_lossy(&second.stderr)
        );
        assert_eq!(std::fs::read(dir.join("index.html")).unwrap(), html_1);
        assert_eq!(std::fs::read(dir.join(&css_name)).unwrap(), css_1);
        assert_eq!(std::fs::read(dir.join(&js_name)).unwrap(), js_1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn reserve_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn refused(addr: SocketAddr) -> bool {
        !matches!(
            tokio::time::timeout(Duration::from_secs(1), TcpStream::connect(addr)).await,
            Ok(Ok(_))
        )
    }

    async fn post(addr: SocketAddr, path: &str, body: &str) -> (u16, String) {
        exchange(
            addr,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await
    }

    async fn exchange(addr: SocketAddr, request: &str) -> (u16, String) {
        let mut socket = TcpStream::connect(addr).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        (status, text)
    }

    fn body_of(response: &str) -> &str {
        response
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or("")
    }

    #[tokio::test]
    async fn web_state_long_poll_waits_when_idle_and_wakes_immediately_on_change() {
        let dir = std::env::temp_dir().join(format!("zniff-web-longpoll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
        )
        .unwrap();
        let addr = server.addr();

        // 1. Seed initial generation and session_rev immediately.
        let (status, seed_resp) = exchange(
            addr,
            "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let seed_json: Value = serde_json::from_str(body_of(&seed_resp)).unwrap();
        let gen0 = seed_json["generation"].as_u64().unwrap();
        let rev0 = seed_json["session_rev"].as_u64().unwrap();

        // 2. When unchanged, GET waits roughly wait_ms and returns 200 with unchanged counters.
        let idle_start = std::time::Instant::now();
        let (status, idle_resp) = exchange(
            addr,
            &format!(
                "GET /api/state?lite=1&since_gen={gen0}&since_rev={rev0}&wait_ms=150 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        let idle_elapsed = idle_start.elapsed();
        assert_eq!(status, 200);
        assert!(
            idle_elapsed >= Duration::from_millis(80),
            "expected long-poll idle wait >= 80ms, got {idle_elapsed:?}"
        );
        let idle_json: Value = serde_json::from_str(body_of(&idle_resp)).unwrap();
        assert_eq!(idle_json["generation"].as_u64(), Some(gen0));
        assert_eq!(idle_json["session_rev"].as_u64(), Some(rev0));

        // 3. When state changes while waiting, GET wakes up well before the 5000ms deadline.
        let base_receivers = hub.state_receiver_count();
        let req = format!(
            "GET /api/state?lite=1&since_gen={gen0}&since_rev={rev0}&wait_ms=5000 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        );
        let req_task = tokio::spawn(async move { exchange(addr, &req).await });
        let wait_enter_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while hub.state_receiver_count() <= base_receivers
            && std::time::Instant::now() < wait_enter_deadline
        {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            hub.state_receiver_count() > base_receivers,
            "long-poll request did not register state watcher in time"
        );
        let wake_start = std::time::Instant::now();
        hub.with_session(|session| {
            session.open(crate::session::FlowDraft {
                method: "GET".into(),
                url: "http://example.com/wake".into(),
                host: "example.com".into(),
                path: "/wake".into(),
                protocol: crate::session::Protocol::Http11,
                request_headers: Vec::new(),
            });
        });
        let (status, wake_resp) = tokio::time::timeout(Duration::from_secs(4), req_task)
            .await
            .expect("long-poll wakeup timed out")
            .unwrap();
        let wake_elapsed = wake_start.elapsed();
        assert_eq!(status, 200);
        assert!(
            wake_elapsed < Duration::from_secs(3),
            "expected long-poll wakeup well below 3000ms, got {wake_elapsed:?}"
        );
        let wake_json: Value = serde_json::from_str(body_of(&wake_resp)).unwrap();
        assert!(wake_json["session_rev"].as_u64().unwrap() > rev0);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_save_inline_mock_writes_body_file_and_exposes_lan_addrs() {
        let dir = std::env::temp_dir().join(format!("zniff-web-mock-lan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let prefs = WebPrefs {
            config_dir: Some(dir.clone()),
            ..WebPrefs::default()
        };
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub.clone(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
            None,
            prefs,
        )
        .unwrap();
        let web = server.addr();

        let (status, raw_state) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
        assert!(state["lan_addrs"].is_array());

        let body_bytes = br#"{"mocked":true,"service":"api.vicanso.dev"}"#;
        let payload = json!({
            "op": "save_inline_mock",
            "host": "api.vicanso.dev",
            "path": "/v1/hello",
            "flow_id": 42,
            "status": 201,
            "headers": [["Content-Type", "application/json"], ["X-Test", "ok"]],
            "original_headers": [["Content-Type", "application/json"]],
            "body_b64": session::base64_encode(body_bytes),
        });
        let (status, raw_mock) = post(web, "/api/hub", &payload.to_string()).await;
        assert_eq!(status, 200, "{raw_mock}");
        let mock_resp: Value = serde_json::from_str(body_of(&raw_mock)).unwrap();
        let mock_path = mock_resp["mock_path"].as_str().unwrap();
        assert_eq!(std::fs::read(mock_path).unwrap(), body_bytes);
        let rules = mock_resp["rules"].as_str().unwrap();
        assert!(rules.contains("map-local api.vicanso.dev/v1/hello"));
        let expected_token = crate::rules::quote_rule_token(mock_path);
        assert!(
            rules.contains(&expected_token),
            "rules={rules:?} expected={expected_token:?}"
        );
        assert!(
            hub.rules_text().contains(&expected_token),
            "hub_rules={:?} expected={expected_token:?}",
            hub.rules_text()
        );
        assert!(hub.rules_enabled());

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_layouts_api_saves_evaluates_and_deletes_tsx_layouts() {
        let dir = std::env::temp_dir().join(format!(
            "zniff-web-layouts-api-{}-{}",
            std::process::id(),
            unix_millis(SystemTime::now())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let capture_port = reserve_port();
        let prefs = WebPrefs {
            config_dir: Some(dir.clone()),
            dev_mode: false,
            ..WebPrefs::default()
        };
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            hub,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port,
            None,
            prefs,
        )
        .unwrap();
        let web = server.addr();

        // Initially empty, generates zniff-layout.d.ts and returns default_template.
        let (status, raw_get) = exchange(
            web,
            "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{raw_get}");
        let listed: Value = serde_json::from_str(body_of(&raw_get)).unwrap();
        assert_eq!(listed["layouts"].as_array().unwrap().len(), 0);
        assert!(
            listed["default_template"]
                .as_str()
                .unwrap()
                .contains("<Layout")
        );
        assert!(dir.join("layouts").join("zniff-layout.d.ts").exists());

        // Evaluate valid TSX for web target.
        let script = r#"
import { Layout, Row, Col, Pane } from "zniff/layout";
export default (ctx: LayoutContext) => (
  <Layout name="Web QA" footer="top">
    {ctx.width < 900 ? (
      <Col>
        <Pane name="flow_list" size="50%" />
        <Pane name="detail" size="1fr" />
      </Col>
    ) : (
      <Row>
        <Pane name="flow_list" size="45%" />
        <Pane name="detail" size="1fr" />
      </Row>
    )}
  </Layout>
);
"#;
        let eval_req = json!({
            "op": "eval",
            "source": script,
            "width": 1200,
            "height": 800,
            "target": "web",
        });
        let (status, raw_eval) = post(web, "/api/layouts", &eval_req.to_string()).await;
        assert_eq!(status, 200, "{raw_eval}");
        let eval_val: Value = serde_json::from_str(body_of(&raw_eval)).unwrap();
        assert_eq!(eval_val["ok"], Value::Bool(true), "{eval_val}");
        assert_eq!(eval_val["spec"]["name"], "Web QA");
        assert_eq!(eval_val["spec"]["footer"], "top");

        // Invalid syntax returns ok=false with error message.
        let bad_eval = json!({
            "op": "eval",
            "source": "export default () => (<Layout><Row></Layout>);",
        });
        let (status, raw_bad) = post(web, "/api/layouts", &bad_eval.to_string()).await;
        assert_eq!(status, 200, "{raw_bad}");
        let bad_val: Value = serde_json::from_str(body_of(&raw_bad)).unwrap();
        assert_eq!(bad_val["ok"], Value::Bool(false), "{bad_val}");
        assert!(!bad_val["error"].as_str().unwrap().is_empty());

        // Reject invalid ID / path traversal cleanly.
        let save_bad_id = json!({
            "op": "save",
            "id": "../escape",
            "source": script,
        });
        let (status, _) = post(web, "/api/layouts", &save_bad_id.to_string()).await;
        assert_eq!(status, 400);

        // Save valid custom layout and list it back.
        let save_req = json!({
            "op": "save",
            "id": "web_qa",
            "source": script,
            "width": 1200,
            "height": 800,
            "target": "web",
        });
        let (status, raw_save) = post(web, "/api/layouts", &save_req.to_string()).await;
        assert_eq!(status, 200, "{raw_save}");
        let save_val: Value = serde_json::from_str(body_of(&raw_save)).unwrap();
        assert_eq!(save_val["layout"]["id"], "web_qa");

        let (status, raw_get2) = exchange(
            web,
            "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{raw_get2}");
        let listed2: Value = serde_json::from_str(body_of(&raw_get2)).unwrap();
        assert_eq!(listed2["layouts"].as_array().unwrap().len(), 1);
        assert_eq!(listed2["layouts"][0]["label"], "Web QA");

        // Delete and confirm removal.
        let del_req = json!({ "op": "delete", "id": "web_qa" });
        let (status, raw_del) = post(web, "/api/layouts", &del_req.to_string()).await;
        assert_eq!(status, 200, "{raw_del}");
        let (status, raw_get3) = exchange(
            web,
            "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{raw_get3}");
        let listed3: Value = serde_json::from_str(body_of(&raw_get3)).unwrap();
        assert_eq!(listed3["layouts"].as_array().unwrap().len(), 0);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn emergency_web_console_script_uses_valid_javascript_function_syntax() {
        let html_zh = page(true);
        let html_en = page(false);
        assert!(html_zh.contains("async function load(id)"));
        assert!(html_en.contains("async function load(id)"));
        assert!(!html_zh.contains("async fn "));
        assert!(!html_en.contains("async fn "));
    }

    #[test]
    fn web_reverse_cli_flags_and_port_clashes() {
        let ok = cli_settings(
            &args(&[
                "--web",
                "--no-capture",
                "--reverse",
                "vicanso.dev -> https://origin.vicanso.dev",
                "--reverse=api.vicanso.dev=http://127.0.0.1:9000 preserve-host",
                "--reverse-port",
                "8891",
                "--reverse-bind=0.0.0.0",
            ]),
            8877,
        )
        .unwrap();
        assert!(ok.no_capture);
        assert_eq!(ok.reverse_routes.len(), 2);
        assert_eq!(ok.reverse_port, Some(8891));
        assert_eq!(ok.reverse_bind, Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));

        let refused = [
            &["--web", "--reverse", "vicanso.dev -> ftp://bad.vicanso.dev"][..],
            &[
                "--web",
                "--reverse",
                "https://origin.vicanso.dev",
                "--reverse-port",
                "8080",
            ][..],
            &[
                "--web",
                "--reverse",
                "https://origin.vicanso.dev",
                "--reverse-port",
                "8877",
            ][..],
            &[
                "--web",
                "--relay",
                "--reverse",
                "https://origin.vicanso.dev",
                "--reverse-port",
                "8879",
            ][..],
        ];
        for flags in refused {
            assert!(cli_settings(&args(flags), 8877).is_err(), "{flags:?}");
        }
    }

    #[tokio::test]
    async fn web_reverse_api_crud_hot_reload_and_live_capture() {
        let dir = std::env::temp_dir().join(format!("zniff-web-reverse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let rev_port = reserve_port();

        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            None,
            WebPrefs {
                config_dir: Some(dir.clone()),
                ..WebPrefs::default()
            },
        )
        .unwrap();
        let web = server.addr();

        // 1. Initial GET shows stopped state and 0 routes.
        let (status, raw_get) = exchange(
            web,
            "GET /api/reverse HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200, "{raw_get}");
        let v_get: Value = serde_json::from_str(body_of(&raw_get)).unwrap();
        assert_eq!(v_get["running"], false);
        assert_eq!(v_get["route_count"], 0);

        // 2. Reject invalid port & bad syntax & empty start.
        let (status, _) = post(
            web,
            "/api/reverse",
            &json!({"op":"save","port":0}).to_string(),
        )
        .await;
        assert_eq!(status, 400);
        let (status, _) = post(
            web,
            "/api/reverse",
            &json!({"op":"save","routes":"vicanso.dev -> ftp://bad"}).to_string(),
        )
        .await;
        assert_eq!(status, 400);
        let (status, _) = post(web, "/api/reverse", &json!({"op":"start"}).to_string()).await;
        assert_eq!(status, 400);

        // Spawn two mock upstreams so we can verify hot-reload without restarting listener.
        async fn spawn_echo(tag: &'static str) -> SocketAddr {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    let mut buf = vec![0u8; 1024];
                    let _ = s.read(&mut buf).await.unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{tag}",
                        tag.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                }
            });
            addr
        }
        let up_a = spawn_echo("from-a").await;
        let up_b = spawn_echo("from-b").await;

        // 3. Start reverse proxy with route to up_a.
        let (status, raw_start) = post(
            web,
            "/api/reverse",
            &json!({
                "op": "start",
                "port": rev_port,
                "listen_all": false,
                "routes": format!("vicanso.dev -> http://{up_a}"),
            })
            .to_string(),
        )
        .await;
        assert_eq!(status, 200, "{raw_start}");
        let v_start: Value = serde_json::from_str(body_of(&raw_start)).unwrap();
        assert_eq!(v_start["running"], true);
        let rev_addr: SocketAddr = v_start["listen"].as_str().unwrap().parse().unwrap();

        let (s1, rep1) = exchange(rev_addr, "GET /one HTTP/1.1\r\nHost: vicanso.dev\r\n\r\n").await;
        assert_eq!(s1, 200);
        assert_eq!(body_of(&rep1), "from-a");

        // 4. Hot-reload route via `save` WITHOUT restarting listener.
        let (status, raw_save) = post(
            web,
            "/api/reverse",
            &json!({
                "op": "save",
                "port": rev_port,
                "listen_all": false,
                "routes": format!("vicanso.dev -> http://{up_b}"),
            })
            .to_string(),
        )
        .await;
        assert_eq!(status, 200, "{raw_save}");
        let (s2, rep2) = exchange(rev_addr, "GET /two HTTP/1.1\r\nHost: vicanso.dev\r\n\r\n").await;
        assert_eq!(s2, 200);
        assert_eq!(body_of(&rep2), "from-b");

        // 5. Verify both reverse flows are recorded in Hub & exposed over /api/flows.
        let (status, raw_flows) = exchange(
            web,
            "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            raw_flows.contains("/one") && raw_flows.contains("/two"),
            "{raw_flows}"
        );

        // 6. Stop cleanly.
        let (status, raw_stop) = post(web, "/api/reverse", &json!({"op":"stop"}).to_string()).await;
        assert_eq!(status, 200, "{raw_stop}");
        let v_stop: Value = serde_json::from_str(body_of(&raw_stop)).unwrap();
        assert_eq!(v_stop["running"], false);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_hub_sets_and_persists_proxy_timeouts() {
        let dir = std::env::temp_dir().join(format!("zniff-web-timeouts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let server = WebServer::start_with_prefs(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
            None,
            WebPrefs {
                config_dir: Some(dir.clone()),
                ..WebPrefs::default()
            },
        )
        .unwrap();
        let web = server.addr();

        let (status, raw) = post(
            web,
            "/api/hub",
            &json!({
                "op": "set_timeouts",
                "timeouts": {
                    "connect_secs": 35,
                    "response_header_secs": 12,
                    "idle_secs": 90,
                    "relay_secs": 15
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(status, 200, "{raw}");
        let expected = crate::config::ProxyTimeouts {
            connect_secs: 35,
            response_header_secs: 12,
            idle_secs: 90,
            relay_secs: 15,
        };
        assert_eq!(hub.timeouts(), expected);
        assert_eq!(crate::config::load(&dir).timeouts, expected);

        let (s_state, raw_state) = exchange(
            web,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(s_state, 200);
        let body: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
        assert_eq!(body["prefs"]["timeouts"]["connect_secs"], 35);
        assert_eq!(body["prefs"]["timeouts"]["response_header_secs"], 12);
        assert_eq!(body["prefs"]["timeouts"]["idle_secs"], 90);
        assert_eq!(body["prefs"]["timeouts"]["relay_secs"], 15);

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_spilled_exports_detail_and_lan_cache_work_outside_session_lock() {
        let dir = std::env::temp_dir().join(format!("zniff-web-spill-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca).unwrap());
        let big_req = format!(r#"{{"payload":"{}"}}"#, "r".repeat(20 * 1024));
        let big_res = format!(r#"{{"result":"{}"}}"#, "s".repeat(20 * 1024));
        let id = hub.with_session(|s| {
            let id = s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Http2,
                method: "POST".into(),
                host: "api.vicanso.dev".into(),
                path: "/items".into(),
                url: "https://api.vicanso.dev/items".into(),
                request_headers: vec![("Content-Type".into(), "application/json".into())],
            });
            s.append_body(id, Direction::Request, big_req.as_bytes());
            s.set_response(
                id,
                200,
                vec![("Content-Type".into(), "application/json".into())],
                None,
            );
            s.append_body(id, Direction::Response, big_res.as_bytes());
            s.mark_finished(id);
            id
        });

        let server = WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
        )
        .unwrap();
        let addr = server.addr();

        let (s_det, raw_det) = exchange(
            addr,
            &format!(
                "GET /api/flows/{id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(s_det, 200);
        let det: Value = serde_json::from_str(body_of(&raw_det)).unwrap();
        assert!(det["request_body"].as_str().unwrap().contains("rrrrrr"));
        assert!(det["response_body"].as_str().unwrap().contains("ssssss"));

        let redact = crate::share::RedactOptions::default();
        let col = export_collection_reply(
            &hub,
            "host:api.vicanso.dev",
            &redact,
            crate::collections::CollectionFormat::Postman,
        );
        assert_eq!(col.status, 200);
        let col_str = String::from_utf8(col.body).unwrap();
        assert!(col_str.contains("rrrrrr"), "{col_str}");

        let oa = export_openapi_reply(&hub, "host:api.vicanso.dev", &redact, false);
        assert_eq!(oa.status, 200);
        let oa_str = String::from_utf8(oa.body).unwrap();
        assert!(oa_str.contains("/items"), "{oa_str}");
        assert!(oa_str.contains("\"result\""), "{oa_str}");

        let html = export_html_reply(&hub, "host:api.vicanso.dev", &redact, false);
        assert_eq!(html.status, 200);
        let html_str = String::from_utf8(html.body).unwrap();
        assert!(html_str.contains("api.vicanso.dev"));

        let mut slot = Slot {
            hub,
            capture: None,
            capture_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
            capture_port: reserve_port(),
            web_port: addr.port(),
            error: String::new(),
            relay_push: None,
            reverse: Default::default(),
            web_root: None,
            prefs: WebPrefs::default(),
            prefs_rev: 0,
            lan_cache: None,
        };
        let _ = cached_lan_info(&mut slot);
        let t0 = slot.lan_cache.as_ref().unwrap().fetched_at;
        let _ = cached_lan_info(&mut slot);
        assert_eq!(slot.lan_cache.as_ref().unwrap().fetched_at, t0);
        let _ = set_capture(&mut slot, true, None, None);
        assert!(slot.lan_cache.is_some());
        let _ = set_capture(&mut slot, false, None, None);
        assert!(slot.lan_cache.is_some());

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
