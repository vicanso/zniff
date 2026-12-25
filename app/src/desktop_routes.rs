//! Desktop-specific proxy local routes (`/mcp`, `/s/{id}` share & relay, and rich `/zniff` guide).

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::time::timeout;
use zniff_core::proxy::{
    Hub, INSTALL_PAGE_STYLE, IO_TIMEOUT, LocalRouteContext, LocalRouteDispatch, Prefixed,
    accepts_gzip, gzip_bytes, header_value, is_chunked, is_loopback_host, read_capped_body,
    write_static_for_method, write_untracked, write_untracked_encoded_for_method,
};
use zniff_core::session::{Direction, FlowDraft, Message, Protocol, RelayDraft};

use crate::desktop_hub::DesktopProxyHooks;
use crate::mobile_sync::{MAX_SYNC_BATCH_BYTES, MAX_SYNC_BODY_BYTES};
use crate::mobile_sync_bridge::{
    bridge_request_kind, handle_pair_exchange_http, handle_sync_body_get_http,
    handle_sync_body_post_with_device, handle_sync_flows_with_device, handle_sync_rules_get_http,
    handle_sync_rules_put_with_device, serve_bridge,
};
use crate::share::SharePath;

pub(crate) enum DesktopLocalRoute {
    Install,
    Share(String, SharePath),
    Relay(String, SharePath, RelayVerb),
    Mcp,
    PairExchange,
    SyncFlows,
    SyncBodyGet,
    SyncBodyPut,
    SyncRulesGet,
    SyncRulesPut,
    SyncMethodNotAllowed,
}

pub(crate) enum RelayVerb {
    Put,
    Delete,
}

pub(crate) fn desktop_local_route_for(
    method: &str,
    target: &str,
    self_target: bool,
) -> Option<DesktopLocalRoute> {
    let no_frag = target.split('#').next().unwrap_or(target);
    let (origin_form, path_and_query) = if let Some(rest) = no_frag
        .strip_prefix("http://")
        .or_else(|| no_frag.strip_prefix("https://"))
    {
        let pq = match rest.find('/') {
            Some(index) => &rest[index..],
            None => "/",
        };
        (false, pq)
    } else if no_frag.starts_with('/') {
        (true, no_frag)
    } else {
        return None;
    };
    let path = path_and_query.split('?').next().unwrap_or(path_and_query);
    let direct = origin_form || self_target;
    if direct && (path == "/mcp" || path == "/mcp/") {
        return Some(DesktopLocalRoute::Mcp);
    }
    if direct && path == "/api/pair/exchange" {
        return Some(if method.eq_ignore_ascii_case("POST") {
            DesktopLocalRoute::PairExchange
        } else {
            DesktopLocalRoute::SyncMethodNotAllowed
        });
    }
    if direct && path == "/sync/flows" {
        return Some(
            if method.eq_ignore_ascii_case("POST") || method.eq_ignore_ascii_case("PUT") {
                DesktopLocalRoute::SyncFlows
            } else {
                DesktopLocalRoute::SyncMethodNotAllowed
            },
        );
    }
    if direct && path == "/sync/body" {
        return Some(
            if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
                DesktopLocalRoute::SyncBodyGet
            } else if method.eq_ignore_ascii_case("POST") || method.eq_ignore_ascii_case("PUT") {
                DesktopLocalRoute::SyncBodyPut
            } else {
                DesktopLocalRoute::SyncMethodNotAllowed
            },
        );
    }
    if direct && path == "/sync/rules" {
        return Some(
            if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
                DesktopLocalRoute::SyncRulesGet
            } else if method.eq_ignore_ascii_case("PUT") {
                DesktopLocalRoute::SyncRulesPut
            } else {
                DesktopLocalRoute::SyncMethodNotAllowed
            },
        );
    }
    if direct
        && (method.eq_ignore_ascii_case("PUT") || method.eq_ignore_ascii_case("DELETE"))
        && let Some((id, kind)) = crate::share::parse_share_path(path_and_query)
    {
        let verb = if method.eq_ignore_ascii_case("DELETE") {
            RelayVerb::Delete
        } else {
            RelayVerb::Put
        };
        return Some(DesktopLocalRoute::Relay(id, kind, verb));
    }
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
        return None;
    }
    if path == "/zniff" || path == "/zniff/" || (direct && path == "/") {
        return Some(DesktopLocalRoute::Install);
    }
    if direct && let Some((id, kind)) = crate::share::parse_share_path(path_and_query) {
        return Some(DesktopLocalRoute::Share(id, kind));
    }
    None
}

pub(crate) async fn handle_desktop_local_route(
    hooks: &DesktopProxyHooks,
    hub: &Arc<Hub>,
    mut socket: TcpStream,
    rest: Vec<u8>,
    ctx: LocalRouteContext<'_>,
) -> LocalRouteDispatch {
    if let Some(bridge_kind) = bridge_request_kind(ctx.method, ctx.target, ctx.headers) {
        let sync = hooks.mobile_sync();
        let res = serve_bridge(&mut socket, rest, hub, &sync, &ctx, bridge_kind).await;
        return LocalRouteDispatch::Handled(res);
    }
    let Some(route) = desktop_local_route_for(ctx.method, ctx.target, ctx.self_target) else {
        return LocalRouteDispatch::Pass(socket, rest);
    };
    let res = match route {
        DesktopLocalRoute::Mcp => serve_mcp(&mut socket, rest, Arc::clone(hub), &ctx).await,
        DesktopLocalRoute::PairExchange
        | DesktopLocalRoute::SyncFlows
        | DesktopLocalRoute::SyncBodyGet
        | DesktopLocalRoute::SyncBodyPut
        | DesktopLocalRoute::SyncRulesGet
        | DesktopLocalRoute::SyncRulesPut
        | DesktopLocalRoute::SyncMethodNotAllowed => {
            serve_mobile_sync_route(&mut socket, rest, hooks, hub, &ctx, route).await
        }
        DesktopLocalRoute::Relay(id, kind, verb) => {
            serve_relay(
                &mut socket,
                rest,
                hooks,
                hub,
                &ctx,
                RelayTarget {
                    id: &id,
                    kind,
                    verb,
                },
            )
            .await
        }
        DesktopLocalRoute::Share(id, kind) => {
            serve_share(&mut socket, hooks, hub, &ctx, &id, kind).await
        }
        DesktopLocalRoute::Install => serve_install_page(&mut socket, hub, &ctx).await,
    };
    LocalRouteDispatch::Handled(res)
}

async fn serve_mobile_sync_route(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    hooks: &DesktopProxyHooks,
    hub: &Hub,
    ctx: &LocalRouteContext<'_>,
    route: DesktopLocalRoute,
) -> Result<()> {
    let sync = hooks.mobile_sync();
    let auth = header_value(ctx.headers, "authorization");
    let is_head = ctx.method.eq_ignore_ascii_case("HEAD");
    let proxy_port = ctx.local_addr.map(|a| a.port()).unwrap_or(0);
    let (status, reason, body) = match route {
        DesktopLocalRoute::SyncMethodNotAllowed => (
            405,
            "Method Not Allowed",
            br#"{"ok":false,"error":"method not allowed"}"#.to_vec(),
        ),
        DesktopLocalRoute::SyncBodyGet => handle_sync_body_get_http(&sync, auth.as_deref()),
        DesktopLocalRoute::SyncRulesGet => handle_sync_rules_get_http(hub, &sync, auth.as_deref()),
        DesktopLocalRoute::PairExchange => {
            match read_sync_http_body(socket, rest, ctx.headers, 64 * 1024).await {
                Ok(bytes) => handle_pair_exchange_http(hub, &sync, &bytes, proxy_port, proxy_port),
                Err(reply) => reply,
            }
        }
        DesktopLocalRoute::SyncFlows
        | DesktopLocalRoute::SyncBodyPut
        | DesktopLocalRoute::SyncRulesPut => {
            if let Some(device) = sync.authenticate_bearer(auth.as_deref()) {
                let cap = match route {
                    DesktopLocalRoute::SyncFlows => MAX_SYNC_BATCH_BYTES,
                    DesktopLocalRoute::SyncBodyPut => MAX_SYNC_BODY_BYTES,
                    _ => 1024 * 1024,
                };
                match read_sync_http_body(socket, rest, ctx.headers, cap).await {
                    Ok(bytes) => match route {
                        DesktopLocalRoute::SyncFlows => {
                            handle_sync_flows_with_device(hub, &sync, &device, &bytes)
                        }
                        DesktopLocalRoute::SyncBodyPut => {
                            handle_sync_body_post_with_device(hub, &sync, &device, &bytes)
                        }
                        _ => handle_sync_rules_put_with_device(hub, &sync, &device, &bytes),
                    },
                    Err(reply) => reply,
                }
            } else {
                (
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                )
            }
        }
        _ => (
            404,
            "Not Found",
            br#"{"ok":false,"error":"not found"}"#.to_vec(),
        ),
    };
    write_untracked_encoded_for_method(
        socket,
        status,
        reason,
        "application/json; charset=utf-8",
        None,
        &body,
        is_head,
    )
    .await
}

async fn read_sync_http_body(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    headers: &[(String, String)],
    cap: usize,
) -> std::result::Result<Vec<u8>, (u16, &'static str, Vec<u8>)> {
    if !is_chunked(headers) && header_value(headers, "content-length").is_none() {
        return Err((
            411,
            "Length Required",
            br#"{"ok":false,"error":"content-length required"}"#.to_vec(),
        ));
    }
    let mut reader = Prefixed {
        prefix: rest,
        pos: 0,
        inner: socket,
    };
    match timeout(
        IO_TIMEOUT,
        read_capped_body(&mut reader, headers, cap, false),
    )
    .await
    {
        Ok(Ok(Some(bytes))) => Ok(bytes),
        Ok(Ok(None)) => Err((
            413,
            "Content Too Large",
            br#"{"ok":false,"error":"body exceeds limit"}"#.to_vec(),
        )),
        _ => Err((
            400,
            "Bad Request",
            br#"{"ok":false,"error":"failed to read request body"}"#.to_vec(),
        )),
    }
}

async fn serve_mcp(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    hub: Arc<Hub>,
    ctx: &LocalRouteContext<'_>,
) -> Result<()> {
    let is_loopback = socket.peer_addr().is_ok_and(|peer| peer.ip().is_loopback());
    if !is_loopback {
        return write_untracked(
            socket,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            b"MCP endpoint is restricted to loopback (127.0.0.1 / ::1).",
        )
        .await;
    }
    if ctx.method.eq_ignore_ascii_case("OPTIONS") {
        return write_untracked(
            socket,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            b"CORS preflight requests are forbidden.",
        )
        .await;
    }
    if ctx
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("origin"))
    {
        return write_untracked(
            socket,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            b"Cross-origin requests are forbidden on MCP endpoint.",
        )
        .await;
    }
    let host_valid = header_value(ctx.headers, "host")
        .as_deref()
        .map(is_loopback_host)
        .unwrap_or(false);
    if !host_valid {
        return write_untracked(
            socket,
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            b"MCP endpoint requires loopback Host header (127.0.0.1, localhost, [::1]).",
        )
        .await;
    }
    if !ctx.method.eq_ignore_ascii_case("POST") {
        return write_untracked(
            socket,
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            b"Use POST /mcp with JSON-RPC 2.0 payload.",
        )
        .await;
    }
    let is_json = header_value(ctx.headers, "content-type")
        .as_deref()
        .map(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false);
    if !is_json {
        return write_untracked(
            socket,
            415,
            "Unsupported Media Type",
            "text/plain; charset=utf-8",
            b"MCP endpoint requires Content-Type: application/json.",
        )
        .await;
    }
    let mut reader = Prefixed {
        prefix: rest,
        pos: 0,
        inner: socket,
    };
    let body = match timeout(
        IO_TIMEOUT,
        read_capped_body(&mut reader, ctx.headers, crate::session::BODY_CAP, false),
    )
    .await
    {
        Ok(Ok(Some(bytes))) => bytes,
        _ => {
            return write_untracked(
                reader.inner,
                400,
                "Bad Request",
                "application/json; charset=utf-8",
                br#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Failed to read request body"}}"#,
            )
            .await;
        }
    };
    let socket = reader.inner;
    match crate::mcp::handle_http_jsonrpc(hub, &body).await {
        Some(reply) => {
            write_untracked(socket, 200, "OK", "application/json; charset=utf-8", &reply).await
        }
        None => write_untracked(socket, 202, "Accepted", "text/plain", b"").await,
    }
}

struct RelayTarget<'a> {
    id: &'a str,
    kind: SharePath,
    verb: RelayVerb,
}

async fn serve_relay(
    socket: &mut TcpStream,
    rest: Vec<u8>,
    hooks: &DesktopProxyHooks,
    hub: &Hub,
    ctx: &LocalRouteContext<'_>,
    target: RelayTarget<'_>,
) -> Result<()> {
    let RelayTarget { id, kind, verb } = target;
    if !hooks.relay_accepts() {
        return write_untracked(
            socket,
            404,
            "Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
        )
        .await;
    }
    let authorization = header_value(ctx.headers, "authorization");
    if matches!(verb, RelayVerb::Delete) {
        if !hooks.relay_authorized(authorization.as_deref()) {
            return write_untracked(
                socket,
                401,
                "Unauthorized",
                "text/plain; charset=utf-8",
                b"unauthorized",
            )
            .await;
        }
        return match kind {
            SharePath::Page => {
                hooks.delete_inbound(hub, id);
                write_untracked(socket, 204, "No Content", "text/plain; charset=utf-8", b"").await
            }
            _ => {
                write_untracked(
                    socket,
                    405,
                    "Method Not Allowed",
                    "text/plain; charset=utf-8",
                    b"delete the share url",
                )
                .await
            }
        };
    }
    let body = match read_relay_body(socket, ctx.headers, &rest).await {
        Ok(body) => body,
        Err(status) => {
            return write_untracked(
                socket,
                status.status,
                status.reason,
                "text/plain; charset=utf-8",
                status.message.as_bytes(),
            )
            .await;
        }
    };
    if !hooks.relay_authorized(authorization.as_deref()) {
        return write_untracked(
            socket,
            401,
            "Unauthorized",
            "text/plain; charset=utf-8",
            b"unauthorized",
        )
        .await;
    }
    let result = match kind {
        SharePath::Data { .. } => hooks.put_inbound_flows(hub, id, &body),
        SharePath::FlowBody(flow_id) => hooks.put_inbound_body(hub, id, flow_id, &body),
        SharePath::Page => Err(crate::relay::RelayStatus {
            status: 405,
            reason: "Method Not Allowed",
            message: "upload flows.json",
        }),
    };
    match result {
        Ok(()) => {
            write_untracked(socket, 204, "No Content", "text/plain; charset=utf-8", b"").await
        }
        Err(status) => {
            write_untracked(
                socket,
                status.status,
                status.reason,
                "text/plain; charset=utf-8",
                status.message.as_bytes(),
            )
            .await
        }
    }
}

async fn read_relay_body(
    socket: &mut TcpStream,
    headers: &[(String, String)],
    rest: &[u8],
) -> Result<Vec<u8>, crate::relay::RelayStatus> {
    if is_chunked(headers) {
        return Err(crate::relay::RelayStatus {
            status: 411,
            reason: "Length Required",
            message: "chunked bodies are not accepted",
        });
    }
    let Some(raw) = header_value(headers, "content-length") else {
        return Err(crate::relay::RelayStatus {
            status: 411,
            reason: "Length Required",
            message: "content-length required",
        });
    };
    let len: usize = match raw.parse() {
        Ok(len) => len,
        Err(_) => {
            return Err(crate::relay::RelayStatus {
                status: 400,
                reason: "Bad Request",
                message: "bad content-length",
            });
        }
    };
    if len > crate::relay::MAX_BODY {
        return Err(crate::relay::RelayStatus {
            status: 413,
            reason: "Content Too Large",
            message: "body is too large",
        });
    }
    let mut body = Vec::with_capacity(len);
    let take = rest.len().min(len);
    body.extend_from_slice(&rest[..take]);
    while body.len() < len {
        let mut buf = [0_u8; 8192];
        let read = match timeout(Duration::from_secs(5), socket.read(&mut buf)).await {
            Ok(Ok(0)) => {
                return Err(crate::relay::RelayStatus {
                    status: 400,
                    reason: "Bad Request",
                    message: "body ended early",
                });
            }
            Ok(Ok(count)) => count,
            Ok(Err(_)) | Err(_) => {
                return Err(crate::relay::RelayStatus {
                    status: 400,
                    reason: "Bad Request",
                    message: "body read failed",
                });
            }
        };
        let need = len - body.len();
        body.extend_from_slice(&buf[..read.min(need)]);
    }
    Ok(body)
}

pub(crate) fn relay_drafts(doc: &crate::share::InboundShare) -> Vec<RelayDraft> {
    doc.flows
        .iter()
        .map(|flow| RelayDraft {
            remote_id: flow.id,
            protocol: protocol_from_label(&flow.protocol),
            method: flow.method.clone(),
            host: flow.host.clone(),
            path: flow.path.clone(),
            url: flow.url.clone(),
            status: flow.status,
            error: flow.error.clone(),
            request_headers: flow.request_headers.clone(),
            response_headers: flow.response_headers.clone(),
            request_body: flow.request_body.as_bytes().to_vec(),
            response_body: flow.response_body.as_bytes().to_vec(),
            request_bytes: flow.request_bytes,
            response_bytes: flow.response_bytes,
            ttfb: flow.ttfb_ms.map(millis),
            total: flow.total_ms.map(millis),
            comment: flow.comment.clone(),
            rule_hit: flow.rule_hit.clone(),
            messages: shared_messages(&flow.messages),
        })
        .collect()
}

fn millis(ms: u128) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
}

fn protocol_from_label(label: &str) -> Protocol {
    if label.eq_ignore_ascii_case("HTTP/2") {
        Protocol::Http2
    } else if label.eq_ignore_ascii_case("WebSocket") {
        Protocol::WebSocket
    } else if label == "隧道" || label.eq_ignore_ascii_case("Tunnel") {
        Protocol::Tunnel
    } else {
        Protocol::Http11
    }
}

pub(crate) fn shared_messages(lines: &[String]) -> Vec<Message> {
    lines
        .iter()
        .filter_map(|line| {
            let (direction, rest) = if let Some(rest) = line.strip_prefix("→ ") {
                (Direction::Request, rest)
            } else {
                let rest = line.strip_prefix("← ")?;
                (Direction::Response, rest)
            };
            let (kind, text) = rest.split_once(' ').unwrap_or((rest, ""));
            Some(Message {
                direction,
                kind: kind.to_string(),
                text: text.to_string(),
            })
        })
        .collect()
}

async fn serve_share(
    socket: &mut TcpStream,
    hooks: &DesktopProxyHooks,
    hub: &Hub,
    ctx: &LocalRouteContext<'_>,
    id: &str,
    kind: SharePath,
) -> Result<()> {
    let is_head = ctx.method.eq_ignore_ascii_case("HEAD");
    let zh = crate::share::prefers_zh(header_value(ctx.headers, "accept-language").as_deref());
    match kind {
        SharePath::Data { since } => {
            let Some(json) = hooks
                .share_document_since(hub, id, since)
                .or_else(|| hooks.inbound_document(hub, id))
            else {
                let body = crate::share::expired_page(zh);
                return write_untracked_encoded_for_method(
                    socket,
                    404,
                    "Not Found",
                    "text/html; charset=utf-8",
                    None,
                    body.as_bytes(),
                    is_head,
                )
                .await;
            };
            let raw = json.into_bytes();
            let accept = header_value(ctx.headers, "accept-encoding");
            let (encoding, body) = if accepts_gzip(accept.as_deref()) {
                match gzip_bytes(&raw) {
                    Some(compressed) => (Some("gzip"), compressed),
                    None => (None, raw),
                }
            } else {
                (None, raw)
            };
            write_untracked_encoded_for_method(
                socket,
                200,
                "OK",
                "application/json; charset=utf-8",
                encoding,
                &body,
                is_head,
            )
            .await
        }
        SharePath::FlowBody(flow_id) => {
            let stored = hooks
                .share_flow_body(hub, id, flow_id)
                .map(String::into_bytes)
                .or_else(|| hooks.inbound_body(hub, id, flow_id));
            let Some(json) = stored else {
                return write_untracked_encoded_for_method(
                    socket,
                    404,
                    "Not Found",
                    "application/json; charset=utf-8",
                    None,
                    b"{}",
                    is_head,
                )
                .await;
            };
            write_untracked_encoded_for_method(
                socket,
                200,
                "OK",
                "application/json; charset=utf-8",
                None,
                &json,
                is_head,
            )
            .await
        }
        SharePath::Page => {
            let Some(json) = hooks
                .share_document_since(hub, id, None)
                .or_else(|| hooks.inbound_document(hub, id))
            else {
                let body = crate::share::expired_page(zh);
                return write_untracked_encoded_for_method(
                    socket,
                    404,
                    "Not Found",
                    "text/html; charset=utf-8",
                    None,
                    body.as_bytes(),
                    is_head,
                )
                .await;
            };
            let live = format!("/s/{id}/flows.json");
            let body = crate::share::page(&json, &live, zh);
            write_untracked_encoded_for_method(
                socket,
                200,
                "OK",
                "text/html; charset=utf-8",
                None,
                body.as_bytes(),
                is_head,
            )
            .await
        }
    }
}

fn build_install_page(zh: bool) -> String {
    let ios_checklist = crate::ios_guide::install_page_ios_checklist(zh);
    let ios_style = crate::ios_guide::IOS_CHECKLIST_STYLE;
    let ios_script = crate::ios_guide::IOS_PROBE_SCRIPT;
    let android_section = crate::android_guide::install_page_android_section(zh);
    let copy_script = crate::android_guide::INSTALL_PAGE_COPY_SCRIPT;
    if zh {
        format!(
            r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<link rel="icon" href="data:,">
<title>安装 zniff 根证书</title>
<style>
{INSTALL_PAGE_STYLE}
{ios_style}
</style>
</head>
<body>
<main>
  <h1>安装 zniff 根证书</h1>
  <p>手机和电脑在同一局域网。先下载证书，再按系统步骤信任它。</p>
  <a class="btn" href="/zniff-ca.crt">下载根证书</a>
  <h2>iPhone / iPad</h2>
  <ol>
    <li>用 <strong>Safari</strong> 打开本页，点上面的「下载根证书」并允许下载描述文件（微信或第三方浏览器无法唤起描述文件安装）。</li>
    <li>打开「设置」→「已下载描述文件」（或「设置」→「通用」→「VPN 与设备管理」），安装 zniff CA。</li>
    <li>安装完成后，才会在「设置」→「通用」→「关于本机」→「证书信任设置」里看到 zniff CA，打开它的完全信任。</li>
  </ol>
{ios_checklist}
  <h2>Android</h2>
  <ol>
    <li>点下载，保存 <code>zniff-ca.crt</code>。</li>
    <li>打开「设置」→「安全」→「加密与凭据」→「安装证书」→「CA 证书」。</li>
  </ol>
{android_section}
  <p class="note">装好后，把手机 Wi-Fi 的代理指到这台电脑的地址和端口（或自动代理 PAC URL <code>/proxy.pac</code>），才能抓到手机的 HTTP(S)。</p>
</main>
{copy_script}
{ios_script}
</body>
</html>
"#
        )
    } else {
        format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<link rel="icon" href="data:,">
<title>Install the zniff root certificate</title>
<style>
{INSTALL_PAGE_STYLE}
{ios_style}
</style>
</head>
<body>
<main>
  <h1>Install the zniff root certificate</h1>
  <p>Keep the phone and the computer on the same network. Download the certificate, then trust it.</p>
  <a class="btn" href="/zniff-ca.crt">Download the root certificate</a>
  <h2>iPhone / iPad</h2>
  <ol>
    <li>Open this page in <strong>Safari</strong>, tap Download the root certificate above, and allow the configuration profile (other browsers only save the file).</li>
    <li>Open Settings → Profile Downloaded (or Settings → General → VPN &amp; Device Management) and install zniff CA.</li>
    <li>Once installed, zniff CA appears in Settings → General → About → Certificate Trust Settings. Enable full trust for it.</li>
  </ol>
{ios_checklist}
  <h2>Android</h2>
  <ol>
    <li>Tap the download and save <code>zniff-ca.crt</code>.</li>
    <li>Open Settings → Security → Encryption &amp; credentials → Install a certificate → CA certificate.</li>
  </ol>
{android_section}
  <p class="note">After it is installed, point the phone's Wi-Fi HTTP proxy (or Auto Proxy PAC URL <code>/proxy.pac</code>) at this computer's address and port to capture HTTP(S).</p>
</main>
{copy_script}
{ios_script}
</body>
</html>
"#
        )
    }
}

pub(crate) fn install_page_for(accept_language: Option<&str>) -> &'static str {
    static PAGE_ZH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static PAGE_EN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let primary = accept_language
        .unwrap_or("")
        .split(',')
        .next()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    if primary.is_empty() || primary.to_ascii_lowercase().starts_with("zh") {
        PAGE_ZH.get_or_init(|| build_install_page(true)).as_str()
    } else {
        PAGE_EN.get_or_init(|| build_install_page(false)).as_str()
    }
}

async fn serve_install_page(
    socket: &mut TcpStream,
    hub: &Hub,
    ctx: &LocalRouteContext<'_>,
) -> Result<()> {
    let method = ctx.method.to_string();
    let is_head = method.eq_ignore_ascii_case("HEAD");
    let host = header_value(ctx.headers, "host").unwrap_or_else(|| "zniff".into());
    let id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method,
        host: host.clone(),
        path: "/zniff".into(),
        url: format!("http://{host}/zniff"),
        request_headers: ctx.headers.to_vec(),
    });
    let body = install_page_for(header_value(ctx.headers, "accept-language").as_deref()).as_bytes();
    write_static_for_method(
        socket,
        hub,
        id,
        200,
        "OK",
        &[("Content-Type".into(), "text/html; charset=utf-8".into())],
        body,
        None,
        is_head,
    )
    .await
}
