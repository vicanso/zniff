use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use super::server::Relay;
use super::{PREFIX_ENV, VIEW_AUTH_ENV, normalize_relay_prefix, parse_bind_ip, resolve_prefix};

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
            bind = Some(parse_bind_ip(rest)?);
        } else if arg == "--bind" {
            index += 1;
            let next = args.get(index).ok_or_else(|| "缺少监听地址".to_string())?;
            bind = Some(parse_bind_ip(next)?);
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

fn parse_cli_port(text: &str) -> Result<u16, String> {
    crate::present::parse_port(text).ok_or_else(|| "端口无效".to_string())
}
