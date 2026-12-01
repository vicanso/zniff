//! Web console `/api/reverse` HTTP handlers and runtime slot state for reverse proxy MITM mode.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::proxy::{Hub, ReverseCapture};
use crate::reverse_proxy::{
    REVERSE_BIND_ENV, REVERSE_DEFAULT_PORT, REVERSE_ENV, REVERSE_PORT_ENV, ReverseProxyConfig,
    ReverseRuntimeStatus, format_reverse_errors, join_reverse_entries, parse_reverse_routes,
    split_env_reverse_entries,
};

/// Live reverse proxy listener state held inside `web::Slot`.
pub(crate) struct ReverseSlotState {
    pub(crate) capture: Option<ReverseCapture>,
    pub(crate) bind_ip: IpAddr,
    pub(crate) port: u16,
    pub(crate) listen_all: bool,
    pub(crate) error: String,
}

impl Default for ReverseSlotState {
    fn default() -> Self {
        Self::new(IpAddr::V4(Ipv4Addr::LOCALHOST), REVERSE_DEFAULT_PORT, false)
    }
}

impl ReverseSlotState {
    pub(crate) fn new(bind_ip: IpAddr, port: u16, listen_all: bool) -> Self {
        let port = if port == 0 {
            REVERSE_DEFAULT_PORT
        } else {
            port
        };
        Self {
            capture: None,
            bind_ip,
            port,
            listen_all,
            error: String::new(),
        }
    }

    pub(crate) fn status(&self, hub: &Hub) -> ReverseRuntimeStatus {
        let listen = self
            .capture
            .as_ref()
            .map(|c| c.addr.to_string())
            .unwrap_or_default();
        ReverseRuntimeStatus {
            running: self.capture.is_some(),
            listen,
            port: self.port,
            listen_all: self.listen_all,
            bind_ip: self.bind_ip.to_string(),
            routes: hub.reverse_routes_text(),
            route_count: hub.reverse_route_count(),
            error: self.error.clone(),
        }
    }

    pub(crate) fn stop(&mut self) {
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
    }
}

/// Config persistence coordinates passed from `web::Slot` without exposing `Slot`.
pub(crate) struct ReversePersistCtx {
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) dev_mode: bool,
}

fn persist_reverse_config(
    persist: &ReversePersistCtx,
    next: ReverseProxyConfig,
) -> Result<(), String> {
    let Some(dir) = persist.config_dir.as_ref() else {
        return Ok(());
    };
    crate::config::update_mode(dir, persist.dev_mode, move |cfg| {
        cfg.reverse_proxy = next;
    })
    .map_err(|err| format!("保存反向代理配置失败: {err}"))
}

fn apply_optional_edits(
    state: &mut ReverseSlotState,
    hub: &Hub,
    persist: &ReversePersistCtx,
    value: &Value,
) -> std::result::Result<(), (u16, &'static str, Value)> {
    let has_routes = value.get("routes").is_some();
    let has_port = value.get("port").is_some();
    let has_listen_all = value.get("listen_all").is_some();
    if !has_routes && !has_port && !has_listen_all {
        return Ok(());
    }

    let next_routes = match value.get("routes") {
        Some(raw) => {
            let Some(text) = raw.as_str() else {
                return Err((
                    400,
                    "Bad Request",
                    json!({ "error": "routes 必须是字符串" }),
                ));
            };
            let parsed = parse_reverse_routes(text);
            if !parsed.errors.is_empty() {
                return Err((
                    400,
                    "Bad Request",
                    json!({
                        "error": format!("反向代理路由格式错误: {}", format_reverse_errors(&parsed.errors)),
                        "errors": parsed.errors,
                    }),
                ));
            }
            Some(text.to_string())
        }
        None => None,
    };

    let next_port = match value.get("port") {
        Some(raw) => {
            let parsed = raw
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p > 0);
            let Some(port) = parsed else {
                return Err((
                    400,
                    "Bad Request",
                    json!({ "error": "反向代理端口无效，请输入 1–65535" }),
                ));
            };
            Some(port)
        }
        None => None,
    };

    let next_listen_all = match value.get("listen_all") {
        Some(raw) => {
            let Some(flag) = raw.as_bool() else {
                return Err((
                    400,
                    "Bad Request",
                    json!({ "error": "listen_all 必须是布尔值" }),
                ));
            };
            Some(flag)
        }
        None => None,
    };

    if let Some(routes_text) = next_routes {
        hub.set_reverse_routes(&routes_text);
    }
    if let Some(port) = next_port {
        state.port = port;
    }
    if let Some(listen_all) = next_listen_all {
        if listen_all != state.listen_all || state.bind_ip.is_unspecified() != listen_all {
            state.bind_ip = if listen_all {
                IpAddr::V4(Ipv4Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            };
        }
        state.listen_all = listen_all;
    }

    let snapshot = ReverseProxyConfig {
        port: state.port,
        listen_all: state.listen_all,
        routes: hub.reverse_routes_text(),
    }
    .sanitized();
    if let Err(err) = persist_reverse_config(persist, snapshot) {
        return Err((500, "Internal Server Error", json!({ "error": err })));
    }
    Ok(())
}

fn spawn_or_conflict(
    state: &mut ReverseSlotState,
    hub: &Arc<Hub>,
    active_capture_port: Option<u16>,
) -> (u16, &'static str, Value) {
    if hub.reverse_route_count() == 0 {
        let msg = "请至少配置一条有效的反向代理路由再启动".to_string();
        state.error = msg.clone();
        hub.touch();
        return (
            400,
            "Bad Request",
            json!({ "error": msg, "status": state.status(hub) }),
        );
    }
    if active_capture_port == Some(state.port) {
        let msg = format!("反向代理端口 {} 已被抓包代理占用，请换一个端口", state.port);
        state.error = msg.clone();
        hub.touch();
        return (
            409,
            "Conflict",
            json!({ "error": msg, "status": state.status(hub) }),
        );
    }
    let addr = SocketAddr::new(state.bind_ip, state.port);
    match ReverseCapture::spawn(Arc::clone(hub), addr) {
        Ok(capture) => {
            state.capture = Some(capture);
            state.error.clear();
            hub.touch();
            (200, "OK", json!(state.status(hub)))
        }
        Err(err) => {
            let msg = format!("{err:#}");
            state.error = msg.clone();
            hub.touch();
            (
                409,
                "Conflict",
                json!({ "error": msg, "status": state.status(hub) }),
            )
        }
    }
}

/// Handles `GET /api/reverse`.
pub(crate) fn web_reverse_get(state: &ReverseSlotState, hub: &Hub) -> (u16, &'static str, Value) {
    (200, "OK", json!(state.status(hub)))
}

/// Handles `POST /api/reverse` (`save`, `start`, `stop`, `restart`).
pub(crate) fn web_reverse_post(
    state: &mut ReverseSlotState,
    hub: &Arc<Hub>,
    persist: &ReversePersistCtx,
    active_capture_port: Option<u16>,
    value: Value,
) -> (u16, &'static str, Value) {
    let op = value.get("op").and_then(Value::as_str).unwrap_or("");
    if !matches!(op, "save" | "start" | "stop" | "restart") {
        return (
            400,
            "Bad Request",
            json!({ "error": "unknown /api/reverse op" }),
        );
    }
    if let Err(err_reply) = apply_optional_edits(state, hub, persist, &value) {
        return err_reply;
    }
    match op {
        "save" => {
            state.error.clear();
            hub.touch();
            (200, "OK", json!(state.status(hub)))
        }
        "start" => {
            if state.capture.is_some() {
                state.error.clear();
                return (200, "OK", json!(state.status(hub)));
            }
            spawn_or_conflict(state, hub, active_capture_port)
        }
        "stop" => {
            state.stop();
            state.error.clear();
            hub.touch();
            (200, "OK", json!(state.status(hub)))
        }
        "restart" => {
            state.stop();
            spawn_or_conflict(state, hub, active_capture_port)
        }
        _ => unreachable!(),
    }
}

/// Validates and joins `--reverse` CLI entries, failing fast on syntax errors.
pub(crate) fn parse_reverse_cli_routes(entries: &[String]) -> std::result::Result<String, String> {
    let joined = join_reverse_entries(entries);
    let parsed = parse_reverse_routes(&joined);
    if !parsed.errors.is_empty() {
        return Err(format!(
            "反向代理路由格式错误: {}",
            format_reverse_errors(&parsed.errors)
        ));
    }
    if parsed.routes.is_empty() {
        return Err("反向代理路由为空 (--reverse)".to_string());
    }
    Ok(joined)
}

/// Resolves `CLI > ZNIFF_REVERSE* env > config.toml` and auto-starts reverse proxy when configured via CLI/env.
pub(crate) fn init_reverse_for_web_cli(
    cli_entries: &[String],
    cli_port: Option<u16>,
    cli_bind: Option<IpAddr>,
    blocked_ports: &[u16],
    loaded: &crate::config::Config,
    hub: &Arc<Hub>,
) -> std::result::Result<ReverseSlotState, i32> {
    let env_raw = std::env::var(REVERSE_ENV).unwrap_or_default();
    let env_entries = split_env_reverse_entries(&env_raw);
    let (routes_text, auto_start) = if !cli_entries.is_empty() {
        (join_reverse_entries(cli_entries), true)
    } else if !env_entries.is_empty() {
        match parse_reverse_cli_routes(&env_entries) {
            Ok(joined) => (joined, true),
            Err(msg) => {
                eprintln!("{REVERSE_ENV} {msg}");
                return Err(2);
            }
        }
    } else {
        (loaded.reverse_proxy.routes.clone(), false)
    };

    let env_port = match std::env::var(REVERSE_PORT_ENV) {
        Ok(raw) if !raw.trim().is_empty() => match crate::present::parse_port(raw.trim()) {
            Some(p) => Some(p),
            None => {
                eprintln!("{REVERSE_PORT_ENV} 端口无效: {raw}");
                return Err(2);
            }
        },
        _ => None,
    };
    let port = cli_port.or(env_port).unwrap_or(loaded.reverse_proxy.port);

    let env_bind = match std::env::var(REVERSE_BIND_ENV) {
        Ok(raw) if !raw.trim().is_empty() => match raw.trim().parse::<IpAddr>() {
            Ok(ip) => Some(ip),
            Err(_) => {
                eprintln!("{REVERSE_BIND_ENV} 监听地址无效: {raw}");
                return Err(2);
            }
        },
        _ => None,
    };
    let explicit_bind = cli_bind.or(env_bind);
    let bind = explicit_bind.unwrap_or({
        if loaded.reverse_proxy.listen_all {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        }
    });
    let listen_all = bind.is_unspecified();

    if (auto_start || cli_port.is_some() || env_port.is_some()) && blocked_ports.contains(&port) {
        eprintln!("反向代理端口 {port} 与网页/抓包/中继端口冲突，请换一个 (--reverse-port)");
        return Err(2);
    }

    hub.set_reverse_routes(&routes_text);
    let mut slot = ReverseSlotState::new(bind, port, listen_all);
    if auto_start {
        if hub.reverse_route_count() == 0 {
            eprintln!("反向代理路由为空，无法启动 (--reverse)");
            return Err(2);
        }
        let addr = SocketAddr::new(bind, port);
        match ReverseCapture::spawn(Arc::clone(hub), addr) {
            Ok(cap) => {
                println!(
                    "zniff reverse proxy listening on http://{} ({} 条路由)",
                    cap.addr,
                    hub.reverse_route_count()
                );
                println!(
                    "前置 Nginx 示例: proxy_pass http://{}; proxy_set_header Host $host;",
                    cap.addr
                );
                slot.capture = Some(cap);
            }
            Err(err) => {
                eprintln!("zniff reverse 没有绑上 {addr}: {err:#}");
                return Err(1);
            }
        }
    }
    Ok(slot)
}
