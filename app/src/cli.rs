//! Headless CLI argument handling (`--help`, `--version`, `--web`, `--relay`, `--mcp`)
//! and global process runtime flag overrides shared between CLI and Desktop builds.

use crate::{ca, config, mcp, present, relay, web};

/// Builds `--help` / `--version` CLI output when present in `args`.
pub fn cli_info_output(args: &[String]) -> Option<String> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Some(format!(
            concat!(
                "zniff {}\n",
                "\n",
                "Usage:\n",
                "  zniff [--data-dir <dir>] [--proxy-auth <user:pass>]         Open desktop window\n",
                "  zniff --web [--web-bind <ip>] [--web-port <port>] [--web-prefix <path>]\n",
                "              [--web-auth <user:pass>] [--bind <ip>] [-p|--port <port>]\n",
                "              [--reverse <route>]... [--reverse-port <port>] [--reverse-bind <ip>]\n",
                "              [--data-dir <dir>] [--proxy-auth <user:pass>]\n",
                "              [--relay --token <secret> [--relay-bind <ip>] [--relay-port <port>]\n",
                "               [--relay-prefix <path>] [--view-auth <user:pass>] [--no-capture]]\n",
                "  zniff --relay --token <secret> [--prefix <path>] [--view-auth <user:pass>]\n",
                "              [--bind <ip>] [-p|--port <port>] [--data-dir <dir>]\n",
                "  zniff --mcp [-p|--port <port>] [--data-dir <dir>]\n",
                "\n",
                "Options:\n",
                "  --data-dir <dir>         Override CA & config directory (env: ZNIFF_DATA_DIR)\n",
                "  --proxy-auth <user:pass> Require HTTP Basic / SOCKS5 auth on capture port (env: ZNIFF_PROXY_AUTH)\n",
                "  --allow-hosts <hosts>    Restrict proxied domains, comma/line separated (env: ZNIFF_ALLOW_HOSTS)\n",
                "  --strict-allow-hosts     Deny all proxied domains when allow_hosts is empty (env: ZNIFF_STRICT_ALLOW_HOSTS)\n",
                "  --ssl-keylog <path>      Append TLS session keys in NSS SSLKEYLOGFILE format (env: ZNIFF_SSLKEYLOGFILE)\n",
                "  --web-prefix <path>      URL path prefix for --web console (env: ZNIFF_WEB_PREFIX)\n",
                "  --web-auth <user:pass>   Require Basic auth on the --web console\n",
                "                           (env: ZNIFF_WEB_AUTH, config: web_auth)\n",
                "  --reverse <route>        Enable plain-HTTP reverse proxy MITM route (repeatable;\n",
                "                           e.g. 'vicanso.dev -> https://origin.vicanso.dev preserve-host';\n",
                "                           env: ZNIFF_REVERSE)\n",
                "  --reverse-port <port>    Reverse proxy port next to --web (default 8880,\n",
                "                           env: ZNIFF_REVERSE_PORT)\n",
                "  --reverse-bind <ip>      Reverse proxy bind address (default 127.0.0.1,\n",
                "                           env: ZNIFF_REVERSE_BIND)\n",
                "  --relay-port <port>      Relay port next to --web (default 8879, bind 0.0.0.0)\n",
                "  --relay-prefix <path>    URL path prefix for relay (--prefix on standalone --relay,\n",
                "                           env: ZNIFF_RELAY_PREFIX)\n",
                "  --no-capture             With --web --relay or --web --reverse: never open forward capture port\n",
                "  --view-auth <user:pass>  Require Basic auth to view relay share pages\n",
                "                           (env: ZNIFF_RELAY_VIEW_AUTH, config: relay_view_auth)\n",
                "  -V, --version            Print version and exit\n",
                "  -h, --help               Print help and exit"
            ),
            env!("CARGO_PKG_VERSION"),
        ));
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        return Some(format!("zniff {}", env!("CARGO_PKG_VERSION")));
    }
    None
}

/// Applies `--data-dir`, `--proxy-auth`, `--allow-hosts`, and `--strict-allow-hosts` overrides.
pub(crate) fn apply_global_cli_flags(args: &[String]) -> std::result::Result<(), String> {
    let take_val = |idx: &mut usize, flag: &str, trim: bool, err: &str| {
        let arg = args[*idx].as_str();
        let raw = if let Some(v) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
            v
        } else if arg == flag {
            *idx += 1;
            args.get(*idx)
                .map(String::as_str)
                .ok_or_else(|| err.to_string())?
        } else {
            return Ok(None);
        };
        let val = if trim { raw.trim() } else { raw };
        (!trim || !val.is_empty())
            .then_some(Some(val))
            .ok_or_else(|| err.to_string())
    };
    let mut idx = 0;
    while idx < args.len() {
        if let Some(v) = take_val(
            &mut idx,
            "--data-dir",
            true,
            "缺少数据目录路径 (--data-dir)",
        )? {
            ca::set_data_dir_override(v);
        } else if let Some(v) = take_val(
            &mut idx,
            "--proxy-auth",
            false,
            "缺少代理认证参数 (--proxy-auth <user:pass>)",
        )? {
            config::set_proxy_auth_override(v);
        } else if let Some(v) = take_val(
            &mut idx,
            "--allow-hosts",
            true,
            "缺少允许域名列表 (--allow-hosts <hosts>)",
        )? {
            config::set_allow_hosts_override(v);
        } else if let Some(v) = take_val(
            &mut idx,
            "--ssl-keylog",
            true,
            "缺少 TLS 密钥日志路径 (--ssl-keylog <path>)",
        )? {
            config::set_ssl_keylog_override(v);
        } else {
            let arg = args[idx].as_str();
            if arg == "--strict-allow-hosts" {
                config::set_strict_allow_hosts_override(true);
            } else if matches!(arg, "--reverse" | "--reverse-port" | "--reverse-bind") {
                idx += 1;
            }
        }
        idx += 1;
    }
    Ok(())
}

/// Applies global CLI runtime flags from `std::env::args()` without failing startup on malformed flags.
pub fn apply_runtime_cli_flags_best_effort() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = apply_global_cli_flags(&args);
}

fn parse_mcp_port(args: &[String], default_port: u16) -> u16 {
    let mut port = default_port;
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = args[idx].as_str();
        if let Some(raw) = arg.strip_prefix("--port=").or_else(|| {
            matches!(arg, "--port" | "-p")
                .then(|| {
                    idx += 1;
                    args.get(idx).map(String::as_str)
                })
                .flatten()
        }) {
            if let Some(parsed) = present::parse_port(raw) {
                port = parsed;
            }
        } else if matches!(
            arg,
            "--data-dir"
                | "--proxy-auth"
                | "--allow-hosts"
                | "--ssl-keylog"
                | "--reverse"
                | "--reverse-port"
                | "--reverse-bind"
        ) {
            idx += 1;
        } else if arg == "--strict-allow-hosts" {
            // Standalone boolean global flag without value.
        }
        idx += 1;
    }
    port
}

/// Headless modes exit before the desktop window. `--web` serves the operator
/// console and leaves the capture port closed. `--relay` and `--mcp` are separate.
pub fn maybe_run_cli_mode() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(info) = cli_info_output(&args) {
        println!("{info}");
        return Some(0);
    }
    if let Err(err) = apply_global_cli_flags(&args) {
        eprintln!("{err}");
        return Some(2);
    }
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let (web, relay_mode, mcp) = (has("--web"), has("--relay"), has("--mcp"));
    if has("--no-capture") && !web {
        eprintln!("--no-capture 只用于 zniff --web --relay 或 zniff --web --reverse");
        return Some(2);
    }
    if mcp && (web || relay_mode) {
        eprintln!("zniff --mcp 不能和 --web 或 --relay 一起用");
        return Some(2);
    }
    let saved = config::load_mode(&ca::data_dir(), config::is_dev_mode());
    if web {
        return Some(web::run_cli(&args, saved.listen_port));
    }
    if relay_mode {
        return Some(relay::run_cli(
            &args,
            saved.listen_port,
            &saved.relay_token,
            &saved.relay_view_auth,
        ));
    }
    mcp.then(|| mcp::run_stdio_bridge(parse_mcp_port(&args, saved.listen_port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_help_documents_ssl_keylog_and_validates_flag_values() {
        let help = cli_info_output(&["--help".to_string()]).expect("help text");
        assert!(help.contains("--ssl-keylog <path>"), "{help}");
        assert!(help.contains("ZNIFF_SSLKEYLOGFILE"), "{help}");

        assert!(apply_global_cli_flags(&["--ssl-keylog".to_string()]).is_err());
        assert!(apply_global_cli_flags(&["--ssl-keylog=".to_string()]).is_err());
        assert!(apply_global_cli_flags(&["--ssl-keylog=   ".to_string()]).is_err());
    }
}
