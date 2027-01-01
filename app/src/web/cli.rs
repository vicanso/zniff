use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use super::static_assets::packaged_web_root;
use super::{
    RELAY_DEFAULT_PORT, WEB_AUTH_ENV, WEB_DEFAULT_PORT, WEB_PREFIX_ENV, WebPrefs, WebServer,
    parse_bind, parse_port,
};
use crate::ca::Ca;
use crate::proxy::{Hub, HubDesktopExt, new_desktop_hub};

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

#[derive(Default)]
struct CliParseState {
    web_port: Option<u16>,
    web_bind: Option<IpAddr>,
    capture_port: Option<u16>,
    capture_bind: Option<IpAddr>,
    no_capture: bool,
    web_prefix: Option<String>,
    web_auth: Option<String>,
    relay: bool,
    relay_port: Option<u16>,
    relay_bind: Option<IpAddr>,
    relay_prefix: Option<String>,
    token: Option<String>,
    view_auth: Option<String>,
    reverse_routes: Vec<String>,
    reverse_port: Option<u16>,
    reverse_bind: Option<IpAddr>,
}

fn next_arg<'a>(
    args: &'a [String],
    index: &mut usize,
    missing_msg: &str,
) -> std::result::Result<&'a str, String> {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .ok_or_else(|| missing_msg.to_string())
}

fn consume_web_and_capture_arg(
    state: &mut CliParseState,
    args: &[String],
    index: &mut usize,
) -> std::result::Result<bool, String> {
    let arg = args[*index].as_str();
    if let Some(rest) = arg.strip_prefix("--web-port=") {
        state.web_port = Some(parse_port(rest)?);
    } else if arg == "--web-port" {
        state.web_port = Some(parse_port(next_arg(args, index, "缺少网页端口")?)?);
    } else if let Some(rest) = arg.strip_prefix("--web-bind=") {
        state.web_bind = Some(parse_bind(rest)?);
    } else if arg == "--web-bind" {
        state.web_bind = Some(parse_bind(next_arg(args, index, "缺少网页地址")?)?);
    } else if let Some(rest) = arg.strip_prefix("--web-prefix=") {
        state.web_prefix = Some(crate::relay::normalize_web_prefix(rest, "--web-prefix")?);
    } else if arg == "--web-prefix" {
        let next = next_arg(args, index, "缺少网页路径前缀 (--web-prefix </path>)")?;
        state.web_prefix = Some(crate::relay::normalize_web_prefix(next, "--web-prefix")?);
    } else if let Some(rest) = arg.strip_prefix("--port=") {
        state.capture_port = Some(parse_port(rest)?);
    } else if arg == "--port" || arg == "-p" {
        state.capture_port = Some(parse_port(next_arg(args, index, "缺少抓包端口")?)?);
    } else if let Some(rest) = arg.strip_prefix("--bind=") {
        state.capture_bind = Some(parse_bind(rest)?);
    } else if arg == "--bind" {
        state.capture_bind = Some(parse_bind(next_arg(args, index, "缺少抓包地址")?)?);
    } else if let Some(rest) = arg.strip_prefix("--web-auth=") {
        state.web_auth = Some(rest.to_string());
    } else if arg == "--web-auth" {
        let next = next_arg(args, index, "缺少操作台认证 (--web-auth <user:pass>)")?;
        state.web_auth = Some(next.to_string());
    } else if arg == "--data-dir"
        || arg == "--proxy-auth"
        || arg == "--allow-hosts"
        || arg == "--ssl-keylog"
    {
        *index += 1;
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn consume_relay_and_reverse_arg(
    state: &mut CliParseState,
    args: &[String],
    index: &mut usize,
) -> std::result::Result<(), String> {
    let arg = args[*index].as_str();
    if arg == "--relay" {
        state.relay = true;
    } else if arg == "--no-capture" {
        state.no_capture = true;
    } else if let Some(rest) = arg.strip_prefix("--relay-port=") {
        state.relay_port = Some(parse_port(rest)?);
    } else if arg == "--relay-port" {
        state.relay_port = Some(parse_port(next_arg(args, index, "缺少中继端口")?)?);
    } else if let Some(rest) = arg.strip_prefix("--relay-bind=") {
        state.relay_bind = Some(parse_bind(rest)?);
    } else if arg == "--relay-bind" {
        state.relay_bind = Some(parse_bind(next_arg(args, index, "缺少中继地址")?)?);
    } else if let Some(rest) = arg.strip_prefix("--relay-prefix=") {
        state.relay_prefix = Some(crate::relay::normalize_relay_prefix(
            rest,
            "--relay-prefix",
        )?);
    } else if arg == "--relay-prefix" {
        let next = next_arg(args, index, "缺少中继路径前缀 (--relay-prefix </path>)")?;
        state.relay_prefix = Some(crate::relay::normalize_relay_prefix(
            next,
            "--relay-prefix",
        )?);
    } else if let Some(rest) = arg.strip_prefix("--token=") {
        state.token = Some(rest.to_string());
    } else if arg == "--token" {
        state.token = Some(next_arg(args, index, "缺少中转密钥")?.to_string());
    } else if let Some(rest) = arg.strip_prefix("--view-auth=") {
        state.view_auth = Some(rest.to_string());
    } else if arg == "--view-auth" {
        let next = next_arg(args, index, "缺少观看认证 (--view-auth <user:pass>)")?;
        state.view_auth = Some(next.to_string());
    } else if let Some(rest) = arg.strip_prefix("--reverse=") {
        state.reverse_routes.push(rest.to_string());
    } else if arg == "--reverse" {
        let next = next_arg(
            args,
            index,
            "缺少反向代理路由 (--reverse <url 或 host=url>)",
        )?;
        state.reverse_routes.push(next.to_string());
    } else if let Some(rest) = arg.strip_prefix("--reverse-port=") {
        state.reverse_port = Some(parse_port(rest)?);
    } else if arg == "--reverse-port" {
        let next = next_arg(args, index, "缺少反向代理端口 (--reverse-port <port>)")?;
        state.reverse_port = Some(parse_port(next)?);
    } else if let Some(rest) = arg.strip_prefix("--reverse-bind=") {
        state.reverse_bind = Some(parse_bind(rest)?);
    } else if arg == "--reverse-bind" {
        let next = next_arg(args, index, "缺少反向代理监听地址 (--reverse-bind <ip>)")?;
        state.reverse_bind = Some(parse_bind(next)?);
    }
    Ok(())
}

fn validate_cli_state(
    state: CliParseState,
    config_port: u16,
) -> std::result::Result<WebSettings, String> {
    let web_port = state.web_port.unwrap_or(WEB_DEFAULT_PORT);
    let capture_port = state.capture_port.unwrap_or(config_port);
    if !state.relay
        && (state.relay_port.is_some()
            || state.relay_bind.is_some()
            || state.relay_prefix.is_some()
            || state.view_auth.is_some())
    {
        return Err(
            "--relay-port、--relay-bind、--relay-prefix、--view-auth 要和 --relay 一起用"
                .to_string(),
        );
    }
    if state.no_capture && !state.relay && state.reverse_routes.is_empty() {
        return Err(
            "--no-capture 只用于中继或反向代理：zniff --web --relay --no-capture 或 zniff --web --reverse <url> --no-capture"
                .to_string(),
        );
    }
    if web_port == capture_port && !state.no_capture {
        return Err(format!("网页端口和抓包端口都是 {web_port}，请换一个"));
    }
    let relay = state.relay.then(|| RelayListen {
        bind: state
            .relay_bind
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        port: state.relay_port.unwrap_or(RELAY_DEFAULT_PORT),
        token: state.token,
        view_auth: state.view_auth,
        prefix: state.relay_prefix,
    });
    if let Some(relay) = &relay {
        if relay.port == web_port {
            return Err(format!("中继端口和网页端口都是 {web_port}，请换一个"));
        }
        if !state.no_capture && relay.port == capture_port {
            return Err(format!("中继端口和抓包端口都是 {capture_port}，请换一个"));
        }
    }
    if !state.reverse_routes.is_empty() {
        let _ = crate::web_reverse_api::parse_reverse_cli_routes(&state.reverse_routes)?;
    }
    if !state.reverse_routes.is_empty() || state.reverse_port.is_some() {
        let r_port = state
            .reverse_port
            .unwrap_or(crate::reverse_proxy::REVERSE_DEFAULT_PORT);
        if r_port == web_port {
            return Err(format!("反向代理端口和网页端口都是 {web_port}，请换一个"));
        }
        if !state.no_capture && r_port == capture_port {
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
        web_bind: state.web_bind.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        web_port,
        capture_bind: state
            .capture_bind
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        capture_port,
        no_capture: state.no_capture,
        web_prefix: state.web_prefix,
        web_auth: state.web_auth,
        relay,
        reverse_routes: state.reverse_routes,
        reverse_port: state.reverse_port,
        reverse_bind: state.reverse_bind,
    })
}

/// `--web` flags. `config_port` is the capture port when `--port` is omitted.
/// Parsing does not open any socket. `--relay` adds a relay listener on
/// `--relay-port` (default 8879); the three ports must differ.
pub fn cli_settings(args: &[String], config_port: u16) -> std::result::Result<WebSettings, String> {
    let mut state = CliParseState::default();
    let mut index = 0;
    while index < args.len() {
        if !consume_web_and_capture_arg(&mut state, args, &mut index)? {
            consume_relay_and_reverse_arg(&mut state, args, &mut index)?;
        }
        index += 1;
    }
    validate_cli_state(state, config_port)
}

fn load_config_into_hub(hub: &Hub, data_dir: &Path, dev_mode: bool) -> crate::config::Config {
    let (loaded, config_err) = crate::config::load_mode_ext(data_dir, dev_mode);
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
        let cfg_path = crate::config::config_path_for(data_dir, dev_mode);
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
    hub.set_max_body_mb(loaded.max_body_mb);
    let allow = crate::config::runtime_allow_hosts(&loaded.allow_hosts);
    hub.configure_allow_hosts(&allow.text, allow.strict, allow.locked);
    let keylog = crate::config::runtime_ssl_keylog(&loaded.ssl_keylog_path);
    if let Err(err) = hub.configure_ssl_keylog(&keylog.path, keylog.locked) {
        eprintln!("zniff: 无法启用 TLS 密钥日志 ({}): {err}", keylog.path);
    }
    hub.set_proxy_auth(&crate::config::runtime_proxy_auth(&loaded.proxy_auth));
    hub.set_rules_enabled(loaded.rules_enabled);
    hub.set_breaks_enabled(loaded.breaks_enabled);
    hub.set_show_tunnel_failures(loaded.show_tunnel_failures);
    hub.set_relay_ingress(loaded.relay_accept, &loaded.relay_token);
    loaded
}

fn print_startup_notices(
    server: &WebServer,
    settings: &WebSettings,
    web_prefix: &str,
    web_auth: &str,
    hub: &Hub,
) {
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
    let loaded = load_config_into_hub(&hub, &data_dir, dev_mode);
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
    let server = match WebServer::start_with_runtime(
        settings.web_addr(),
        hub.clone(),
        settings.capture_bind,
        settings.capture_port,
        web_root,
        prefs,
        Some(reverse_slot),
    ) {
        Ok(server) => server,
        Err(err) => {
            eprintln!("zniff web 没有绑上 {}: {err}", settings.web_addr());
            return 1;
        }
    };
    print_startup_notices(&server, &settings, &web_prefix, &web_auth, &hub);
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
pub(super) fn start_relay(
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
