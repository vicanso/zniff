//! Shared HTTP dispatch for `/api/pair/exchange`, `/sync/*`, and the VPN Desktop Bridge endpoint.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, copy_bidirectional};
use tokio::net::TcpStream;
use zniff_core::proxy::{
    Hub, IO_TIMEOUT, LocalRouteContext, Prefixed, header_value, parse_http_url,
    read_header_block_with_timeout, split_host_port, write_untracked,
};
use zniff_core::session::base64_encode;

use crate::mobile_sync::{
    MobileSyncManager, PairExchangeRequest, PairedDevicePublic, SyncBodyUpload, SyncRulesUpdate,
    parse_bearer_token, parse_sync_flow_batch,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeRequestKind {
    ExplicitEndpoint,
    ConnectTunnel,
    PlainHttpProxy,
}

/// Detects whether an inbound capture-port request targets the mobile VPN bridge.
pub fn bridge_request_kind(
    method: &str,
    target: &str,
    headers: &[(String, String)],
) -> Option<BridgeRequestKind> {
    let path = target.split('?').next().unwrap_or(target);
    if path == "/sync/bridge" || path.starts_with("/sync/bridge/") {
        return Some(BridgeRequestKind::ExplicitEndpoint);
    }
    let has_bridge_hdr = header_value(headers, "x-zniff-bridge-token").is_some()
        || has_bearer_header(headers, "proxy-authorization");
    if method.eq_ignore_ascii_case("CONNECT")
        && (has_bridge_hdr || has_bearer_header(headers, "authorization"))
    {
        return Some(BridgeRequestKind::ConnectTunnel);
    }
    if target.starts_with("http://") && has_bridge_hdr {
        return Some(BridgeRequestKind::PlainHttpProxy);
    }
    None
}

fn has_bearer_header(headers: &[(String, String)], name: &str) -> bool {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .any(|(_, v)| parse_bearer_token(v).is_some())
}

fn extract_bridge_token(headers: &[(String, String)]) -> Option<&str> {
    if let Some((_, val)) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-zniff-bridge-token"))
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    for header_name in ["proxy-authorization", "authorization"] {
        for (k, v) in headers {
            if k.eq_ignore_ascii_case(header_name)
                && let Some(tok) = parse_bearer_token(v)
            {
                return Some(tok);
            }
        }
    }
    None
}

pub fn json_bytes(val: &Value) -> Vec<u8> {
    serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec())
}

pub fn handle_pair_exchange_http(
    hub: &Hub,
    sync: &MobileSyncManager,
    body: &[u8],
    proxy_port: u16,
    control_port: u16,
) -> (u16, &'static str, Vec<u8>) {
    let Ok(req) = serde_json::from_slice::<PairExchangeRequest>(body) else {
        return (
            400,
            "Bad Request",
            json_bytes(&json!({"ok": false, "error": "invalid JSON", "code": "bad_request"})),
        );
    };
    match sync.exchange_pairing(req, &hub.ca, proxy_port, control_port) {
        Ok(resp) => (
            200,
            "OK",
            serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec()),
        ),
        Err(err) => {
            let (status, reason) = err.status();
            (
                status,
                reason,
                json_bytes(&json!({"ok": false, "error": err.message, "code": err.code()})),
            )
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn handle_sync_flows_http(
    hub: &Hub,
    sync: &MobileSyncManager,
    auth_header: Option<&str>,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Some(device) = sync.authenticate_bearer(auth_header) else {
        return unauthorized_json("unauthorized device token");
    };
    handle_sync_flows_with_device(hub, sync, &device, body)
}

pub fn handle_sync_flows_with_device(
    hub: &Hub,
    sync: &MobileSyncManager,
    device: &PairedDevicePublic,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let batch = match parse_sync_flow_batch(body) {
        Ok(batch) => batch,
        Err(err) => {
            return (
                err.status,
                err.reason,
                json_bytes(&json!({"ok": false, "error": err.message})),
            );
        }
    };
    let ack = sync.apply_flow_batch(hub, device, batch);
    (
        200,
        "OK",
        serde_json::to_vec(&ack).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn handle_sync_body_post_http(
    hub: &Hub,
    sync: &MobileSyncManager,
    auth_header: Option<&str>,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Some(device) = sync.authenticate_bearer(auth_header) else {
        return unauthorized_json("unauthorized device token");
    };
    handle_sync_body_post_with_device(hub, sync, &device, body)
}

pub fn handle_sync_body_post_with_device(
    hub: &Hub,
    sync: &MobileSyncManager,
    device: &PairedDevicePublic,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Ok(upload) = serde_json::from_slice::<SyncBodyUpload>(body) else {
        return (
            400,
            "Bad Request",
            json_bytes(&json!({"ok": false, "error": "invalid JSON body payload"})),
        );
    };
    match sync.apply_body_upload(hub, device, upload) {
        Ok(local_id) => (
            200,
            "OK",
            json_bytes(&json!({"ok": true, "local_id": local_id})),
        ),
        Err(err) => (
            err.status,
            err.reason,
            json_bytes(&json!({"ok": false, "error": err.message})),
        ),
    }
}

pub fn handle_sync_body_get_http(
    sync: &MobileSyncManager,
    auth_header: Option<&str>,
) -> (u16, &'static str, Vec<u8>) {
    let Some(device) = sync.authenticate_bearer(auth_header) else {
        return unauthorized_json("unauthorized device token");
    };
    let pending = sync.pending_bodies(&device.device_id);
    (
        200,
        "OK",
        json_bytes(&json!({"ok": true, "pending_remote_ids": pending})),
    )
}

pub fn handle_sync_rules_get_http(
    hub: &Hub,
    sync: &MobileSyncManager,
    auth_header: Option<&str>,
) -> (u16, &'static str, Vec<u8>) {
    if sync.authenticate_bearer(auth_header).is_none() {
        return unauthorized_json("unauthorized device token");
    }
    let exported = sync.export_rules(hub);
    (
        200,
        "OK",
        serde_json::to_vec(&exported).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

pub fn handle_sync_rules_put_with_device(
    hub: &Hub,
    sync: &MobileSyncManager,
    _device: &PairedDevicePublic,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Ok(update) = serde_json::from_slice::<SyncRulesUpdate>(body) else {
        return (
            400,
            "Bad Request",
            json_bytes(&json!({"ok": false, "error": "invalid JSON rules payload"})),
        );
    };
    let applied = sync.apply_rules_update(hub, update);
    (
        200,
        "OK",
        serde_json::to_vec(&applied).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

fn unauthorized_json(message: &str) -> (u16, &'static str, Vec<u8>) {
    (
        401,
        "Unauthorized",
        json_bytes(&json!({"ok": false, "error": message})),
    )
}

/// Serves an authenticated mobile VPN bridge tunnel or plain-HTTP request through the
/// desktop proxy listener so flows inherit breakpoints, TSX scripts, MCP, and `allow_hosts`.
pub async fn serve_bridge(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    hub: &Arc<Hub>,
    sync: &MobileSyncManager,
    ctx: &LocalRouteContext<'_>,
    kind: BridgeRequestKind,
) -> Result<()> {
    let Some(token) = extract_bridge_token(ctx.headers) else {
        return write_untracked(
            socket,
            401,
            "Unauthorized",
            "application/json; charset=utf-8",
            br#"{"ok":false,"error":"bridge device_token required"}"#,
        )
        .await;
    };
    let Some(device) = sync.authenticate_raw_token(token) else {
        return write_untracked(
            socket,
            401,
            "Unauthorized",
            "application/json; charset=utf-8",
            br#"{"ok":false,"error":"invalid or revoked bridge device_token"}"#,
        )
        .await;
    };
    let target = match parse_bridge_target(ctx, kind) {
        Ok(t) => t,
        Err(msg) => {
            return write_untracked(
                socket,
                400,
                "Bad Request",
                "application/json; charset=utf-8",
                &json_bytes(&json!({"ok": false, "error": msg})),
            )
            .await;
        }
    };
    if !is_tls_probe_host(&target.host) && !host_allowed_in_hub(hub, &target.host) {
        hub.record_allow_denied(&target.host);
        let msg = format!("zniff: host not allowed: {}", clean_host(&target.host));
        return write_untracked(
            socket,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            msg.as_bytes(),
        )
        .await;
    }
    let Some(dial_addr) = loopback_dial_addr(ctx.local_addr) else {
        return write_untracked(
            socket,
            502,
            "Bad Gateway",
            "text/plain; charset=utf-8",
            b"bridge listener address unavailable",
        )
        .await;
    };
    forward_via_local_mitm(socket, rest, hub, &device, &target, ctx, dial_addr).await
}

struct BridgeTarget {
    host: String,
    port: u16,
    plain_path: Option<String>,
}

fn validate_target_host(host: &str) -> std::result::Result<(), &'static str> {
    if host.is_empty() || host.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err("invalid target host");
    }
    Ok(())
}

fn parse_bridge_target(
    ctx: &LocalRouteContext<'_>,
    kind: BridgeRequestKind,
) -> std::result::Result<BridgeTarget, &'static str> {
    match kind {
        BridgeRequestKind::ConnectTunnel => {
            let (host, port) =
                split_host_port(ctx.target, 443).map_err(|_| "invalid CONNECT target")?;
            validate_target_host(&host)?;
            Ok(BridgeTarget {
                host,
                port,
                plain_path: None,
            })
        }
        BridgeRequestKind::PlainHttpProxy => {
            let (_, host, port, path) =
                parse_http_url(ctx.target).ok_or("invalid HTTP proxy URL")?;
            validate_target_host(&host)?;
            Ok(BridgeTarget {
                host,
                port,
                plain_path: Some(path),
            })
        }
        BridgeRequestKind::ExplicitEndpoint => {
            let raw = header_value(ctx.headers, "x-zniff-target")
                .or_else(|| query_param(ctx.target, "target"))
                .or_else(|| {
                    (!ctx.self_target)
                        .then(|| header_value(ctx.headers, "host"))
                        .flatten()
                })
                .unwrap_or_default();
            if raw.trim().is_empty() {
                return Err("missing bridge target (X-Zniff-Target or ?target=host:port)");
            }
            let (host, port) = split_host_port(raw.trim(), 443).map_err(|_| "bad target")?;
            validate_target_host(&host)?;
            Ok(BridgeTarget {
                host,
                port,
                plain_path: None,
            })
        }
    }
}

async fn forward_via_local_mitm(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    hub: &Hub,
    device: &PairedDevicePublic,
    target: &BridgeTarget,
    ctx: &LocalRouteContext<'_>,
    dial_addr: SocketAddr,
) -> Result<()> {
    let mut inner = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect(dial_addr))
        .await
        .context("bridge local connect timeout")?
        .context("bridge local connect")?;
    inner.set_nodelay(true).ok();
    let authority = format_authority(&target.host, target.port);
    let mut connect_req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nX-Zniff-Source-App: {}\r\n",
        device.device_label
    );
    if let Some(auth_header) = internal_proxy_auth_header(hub) {
        connect_req.push_str(&format!("Proxy-Authorization: {auth_header}\r\n"));
    }
    connect_req.push_str("\r\n");
    inner.write_all(connect_req.as_bytes()).await?;
    let (resp_head, inner_rest) =
        read_header_block_with_timeout(&mut inner, Some(IO_TIMEOUT)).await?;
    let resp_line = String::from_utf8_lossy(&resp_head);
    if !resp_line.starts_with("HTTP/1.1 200") && !resp_line.starts_with("HTTP/1.0 200") {
        return write_untracked(
            socket,
            502,
            "Bad Gateway",
            "text/plain; charset=utf-8",
            b"bridge tunnel setup rejected",
        )
        .await;
    }
    if let Some(ref plain_path) = target.plain_path {
        let forwarded_head =
            build_sanitized_plain_request(ctx.method, plain_path, &authority, ctx.headers);
        inner.write_all(forwarded_head.as_bytes()).await?;
    } else {
        socket
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
    }
    let mut outer = Prefixed {
        prefix: rest,
        pos: 0,
        inner: socket,
    };
    let mut inner_prefixed = Prefixed {
        prefix: inner_rest,
        pos: 0,
        inner,
    };
    let _ = copy_bidirectional(&mut outer, &mut inner_prefixed).await;
    Ok(())
}

fn build_sanitized_plain_request(
    method: &str,
    path: &str,
    authority: &str,
    headers: &[(String, String)],
) -> String {
    let mut out = format!("{method} {path} HTTP/1.1\r\n");
    let mut saw_host = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("proxy-authorization")
            || k.eq_ignore_ascii_case("proxy-connection")
            || k.eq_ignore_ascii_case("x-zniff-bridge-token")
            || k.eq_ignore_ascii_case("x-zniff-device-id")
            || k.eq_ignore_ascii_case("x-zniff-target")
        {
            continue;
        }
        if k.eq_ignore_ascii_case("host") {
            saw_host = true;
        }
        out.push_str(k);
        out.push_str(": ");
        out.push_str(v);
        out.push_str("\r\n");
    }
    if !saw_host {
        out.push_str("Host: ");
        out.push_str(authority);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out
}

fn internal_proxy_auth_header(hub: &Hub) -> Option<String> {
    let raw = hub.proxy_auth_text();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let cred = if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:")
    };
    Some(format!("Basic {}", base64_encode(cred.as_bytes())))
}

fn host_allowed_in_hub(hub: &Hub, host: &str) -> bool {
    hub.host_allowed(host)
}

fn is_tls_probe_host(host: &str) -> bool {
    host.trim()
        .trim_end_matches('.')
        .eq_ignore_ascii_case("zniff.local")
}

fn clean_host(host: &str) -> String {
    host.trim()
        .chars()
        .filter(|ch| !ch.is_control() && !ch.is_whitespace())
        .collect()
}

fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn loopback_dial_addr(local_addr: Option<SocketAddr>) -> Option<SocketAddr> {
    let addr = local_addr?;
    let ip = match addr.ip() {
        IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        other => other,
    };
    Some(SocketAddr::new(ip, addr.port()))
}

fn query_param(target: &str, key: &str) -> Option<String> {
    let query = target.split_once('?')?.1;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key && !v.trim().is_empty() {
            return Some(v.trim().to_string());
        }
    }
    None
}
