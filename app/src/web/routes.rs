use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::TcpStream;

use super::http::{
    header, html, json_reply, page, query_value, query_value_opt, raw_json_reply, read_body, text,
};
use super::hub_ops::hub_dispatch;
use super::state_export::{
    StateBody, cached_lan_info, export_collection_reply, export_har_reply, export_html_reply,
    export_openapi_reply, export_pcap_reply, flow_body_reply, flow_detail, flow_list_paged,
    redact_options_for_target, state_lite_value, state_of, state_value, state_value_from,
};
use super::static_assets::static_reply;
use super::{
    BODY_CAP, HUB_BODY_CAP, Head, MAX_STATE_WAIT_MS, Reply, Slot, lock, request_has_body,
    web_pair_ctx,
};
use crate::proxy::{Capture, HubDesktopExt};
use crate::share::prefers_zh;

pub(super) async fn route(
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
        let reply = route_get(head, path, method, slot, web_root.as_deref()).await;
        return (reply, clean_nobody);
    }
    if method.eq_ignore_ascii_case("POST") {
        return route_post(socket, head, path, pending, slot).await;
    }
    if method.eq_ignore_ascii_case("PUT") && path == "/sync/rules" {
        return route_mobile_sync_put(socket, head, pending, slot).await;
    }
    (text(405, "Method Not Allowed", "method not allowed"), false)
}

async fn await_state_change(slot: &Mutex<Slot>, head: &Head, method: &str) {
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
}

async fn route_get_flows_or_export(head: &Head, path: &str, slot: &Mutex<Slot>) -> Option<Reply> {
    if path == "/api/flows" {
        let filter = query_value(&head.target, "filter");
        let before_id = query_value_opt(&head.target, "before_id")
            .and_then(|raw| raw.trim().parse::<u64>().ok());
        let limit =
            query_value_opt(&head.target, "limit").and_then(|raw| raw.trim().parse::<usize>().ok());
        let hub = Arc::clone(&lock(slot).hub);
        return Some(json_reply(
            200,
            "OK",
            &flow_list_paged(&hub, &filter, before_id, limit),
        ));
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
        return Some(export_har_reply(&hub, &filter, &redact));
    }
    if path == "/api/export.pcap" {
        let filter = query_value(&head.target, "filter");
        let (hub, redact) = {
            let guard = lock(slot);
            (
                Arc::clone(&guard.hub),
                redact_options_for_target(&guard.prefs, &head.target),
            )
        };
        return Some(export_pcap_reply(&hub, &filter, &redact));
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
        return Some(export_openapi_reply(&hub, &filter, &redact, yaml));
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
        return Some(export_collection_reply(&hub, &filter, &redact, format));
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
        return Some(export_html_reply(&hub, &filter, &redact, zh));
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
            return Some(flow_body_reply(&hub, id, &redact));
        }
        if let Ok(id) = rest_flow.parse::<u64>() {
            let hub = Arc::clone(&lock(slot).hub);
            crate::web_mobile_sync::request_deferred_mobile_body_if_missing(&hub, id);
            return Some(match flow_detail(&hub, id).await {
                Some(value) => json_reply(200, "OK", &value),
                None => json_reply(404, "Not Found", &json!({"error": "not found"})),
            });
        }
    }
    None
}

async fn route_get(
    head: &Head,
    path: &str,
    method: &str,
    slot: &Mutex<Slot>,
    web_root: Option<&Path>,
) -> Reply {
    if path == "/" {
        if let Some(file) = static_reply(path, web_root, header(head, "accept-encoding")) {
            return file;
        }
        let zh = prefers_zh(header(head, "accept-language"));
        return html(200, "OK", page(zh).into_bytes());
    }
    if path == "/api/state" {
        let lite = matches!(query_value(&head.target, "lite").as_str(), "1" | "true");
        await_state_change(slot, head, method).await;
        let mut slot = lock(slot);
        let value = if lite {
            state_lite_value(&mut slot)
        } else {
            state_value(&mut slot)
        };
        return json_reply(200, "OK", &value);
    }
    if path == "/api/hub" {
        let slot = lock(slot);
        let denied = slot.hub.allow_denied_summary();
        let payload = json!({
            "generation": slot.hub.generation(),
            "allow_hosts": slot.hub.allow_hosts_text(),
            "allow_hosts_strict": slot.hub.allow_hosts_strict(),
            "allow_hosts_locked": slot.hub.allow_hosts_locked(),
            "ssl_keylog_path": slot.hub.ssl_keylog_path(),
            "ssl_keylog_locked": slot.hub.ssl_keylog_locked(),
            "allow_denied_total": denied.total,
            "allow_denied_hosts": denied.hosts,
        });
        return json_reply(200, "OK", &payload);
    }
    if let Some(reply) = route_get_flows_or_export(head, path, slot).await {
        return reply;
    }
    if let Some((status, reason, body)) = crate::web_mobile_sync::route_get(
        &lock(slot).hub.clone(),
        path,
        header(head, "authorization"),
    ) {
        return raw_json_reply(status, reason, body);
    }
    if path == "/api/layouts" {
        return web_layouts_get(slot);
    }
    if path == "/api/scripts" {
        let (status, reason, value) =
            crate::web_scripts_api::web_scripts_get(web_scripts_ctx(slot));
        return json_reply(status, reason, &value);
    }
    if path == "/api/reverse" {
        let guard = lock(slot);
        let (status, reason, value) =
            crate::web_reverse_api::web_reverse_get(&guard.reverse, &guard.hub);
        return json_reply(status, reason, &value);
    }
    if let Some(file) = static_reply(path, web_root, header(head, "accept-encoding")) {
        return file;
    }
    text(404, "Not Found", "not found")
}

fn handle_capture_post(slot: &Mutex<Slot>, body: &[u8]) -> Reply {
    let value = match serde_json::from_slice::<Value>(body) {
        Ok(value) => value,
        Err(_) => return text(400, "Bad Request", "need JSON"),
    };
    let Some(on) = value.get("on").and_then(Value::as_bool) else {
        return text(400, "Bad Request", "need {\"on\":true|false}");
    };
    let listen_all = value.get("listen_all").and_then(Value::as_bool);
    let port = match value.get("port") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64().and_then(|port| u16::try_from(port).ok()) {
            Some(port) => Some(port),
            None => return text(400, "Bad Request", "bad port"),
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
    json_reply(status, reason, &value)
}

async fn route_post(
    socket: &mut TcpStream,
    head: &Head,
    path: &str,
    pending: &mut Vec<u8>,
    slot: &Mutex<Slot>,
) -> (Reply, bool) {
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
    } else if matches!(
        path,
        "/api/hub" | "/api/layouts" | "/api/scripts" | "/api/reverse"
    ) {
        HUB_BODY_CAP
    } else {
        BODY_CAP
    };
    let body = match read_body(socket, head, pending, cap).await {
        Ok(body) => body,
        Err(reply) => return (*reply, false),
    };
    if path == "/api/capture" {
        return (handle_capture_post(slot, &body), true);
    }
    if path == "/api/clear" {
        lock(slot).hub.clear_session();
        return (json_reply(200, "OK", &state_value(&mut lock(slot))), true);
    }
    if path == "/api/hub" {
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            return (text(400, "Bad Request", "need JSON"), true);
        };
        return (hub_dispatch(slot, head, value).await, true);
    }
    if path == "/api/layouts" {
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            return (text(400, "Bad Request", "need JSON"), true);
        };
        return (web_layouts_post(slot, value).await, true);
    }
    if path == "/api/scripts" {
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            return (text(400, "Bad Request", "need JSON"), true);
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
        let Ok(value) = serde_json::from_slice::<Value>(&body) else {
            return (text(400, "Bad Request", "need JSON"), true);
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
    (text(404, "Not Found", "not found"), true)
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

pub(super) fn set_capture(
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
