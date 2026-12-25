//! Flow router dispatching assembled TCP streams to `LocalMitm` or `DesktopBridge`.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;
use zniff_core::client_hello::{ReadHello, read_client_hello_with_timeout};
use zniff_core::proxy::{Hub, read_header_block_with_timeout};
use zniff_core::session::base64_encode;

use crate::config::{
    BridgeAuthMode, CaptureMode, DesktopBridgeConfig, format_authority, format_client_label,
};
use crate::memory::{MemoryMonitor, TunStatsCounters};
use crate::stack::TunTcpStream;

const BRIDGE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BRIDGE_SNI_PEEK_TIMEOUT: Duration = Duration::from_millis(250);

/// Metadata collected for an accepted TUN TCP flow prior to L7 routing.
#[derive(Debug, Clone)]
pub struct TcpFlowMeta {
    pub src_addr: SocketAddr,
    pub dst_addr: SocketAddr,
    pub resolved_host: Option<Arc<str>>,
    pub client_label: String,
}

/// Shared routing dependencies passed to per-flow tasks.
pub struct RouterContext {
    pub hub: Arc<Hub>,
    pub mode: Arc<RwLock<CaptureMode>>,
    pub memory: Arc<MemoryMonitor>,
    pub stats: Arc<TunStatsCounters>,
}

/// Routes a single assembled TCP stream through either `LocalMitm` or `DesktopBridge`.
pub async fn handle_tcp_flow(stream: TunTcpStream, meta: TcpFlowMeta, ctx: Arc<RouterContext>) {
    let active_mode = ctx.mode.read().unwrap_or_else(|e| e.into_inner()).clone();
    let res = match active_mode {
        CaptureMode::LocalMitm => handle_local_mitm(stream, &meta, &ctx).await,
        CaptureMode::DesktopBridge(bridge) => {
            ctx.stats.bridge_flows.fetch_add(1, Ordering::Relaxed);
            handle_desktop_bridge(stream, &meta, &bridge).await
        }
    };
    if let Err(err) = res {
        log::debug!(
            "zniff-tun flow {} -> {} closed: {err:#}",
            meta.src_addr,
            meta.dst_addr
        );
    }
}

async fn handle_local_mitm(
    stream: TunTcpStream,
    meta: &TcpFlowMeta,
    ctx: &RouterContext,
) -> Result<()> {
    ctx.stats.mitm_flows.fetch_add(1, Ordering::Relaxed);
    if ctx.memory.is_active() {
        ctx.stats
            .pressure_passthroughs
            .fetch_add(1, Ordering::Relaxed);
    }
    let host_owned;
    let host: &str = match &meta.resolved_host {
        Some(domain) => domain.as_ref(),
        None => {
            host_owned = meta.dst_addr.ip().to_string();
            &host_owned
        }
    };
    let port = meta.dst_addr.port();
    let label = format_client_label(meta.src_addr.ip(), &meta.client_label);
    zniff_core::proxy::mitm_stream(stream, host, port, Some(&label), Arc::clone(&ctx.hub)).await
}

async fn handle_desktop_bridge(
    mut stream: TunTcpStream,
    meta: &TcpFlowMeta,
    bridge: &DesktopBridgeConfig,
) -> Result<()> {
    let port = meta.dst_addr.port();
    let (target_host, initial) = resolve_bridge_target(&mut stream, meta, port).await?;
    let authority = format_authority(&target_host, port);
    let endpoint = bridge.normalized_endpoint();
    if endpoint.is_empty() {
        bail!("desktop bridge endpoint is empty");
    }

    let mut upstream = timeout(
        BRIDGE_CONNECT_TIMEOUT,
        zniff_core::direct_tcp::connect_tcp_addr_bypassing_tun(&endpoint),
    )
    .await
    .context("desktop bridge connect timeout")?
    .with_context(|| format!("connect desktop bridge {endpoint}"))?;
    upstream.set_nodelay(true).ok();

    let connect_req = build_bridge_connect_request(&authority, bridge);
    upstream
        .write_all(connect_req.as_bytes())
        .await
        .context("write bridge CONNECT")?;

    let (head_bytes, rest) =
        read_header_block_with_timeout(&mut upstream, Some(BRIDGE_CONNECT_TIMEOUT))
            .await
            .context("read bridge CONNECT response")?;
    let status_line = String::from_utf8_lossy(&head_bytes)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if !status_line.starts_with("HTTP/1.1 200") && !status_line.starts_with("HTTP/1.0 200") {
        let _ = stream.shutdown().await;
        bail!("desktop bridge rejected CONNECT {authority}: {status_line}");
    }

    if !initial.is_empty() {
        upstream.write_all(&initial).await?;
    }
    if !rest.is_empty() {
        stream.write_all(&rest).await?;
    }
    tunnel_bidirectional(stream, upstream).await
}

async fn resolve_bridge_target<S: AsyncRead + Unpin>(
    stream: &mut S,
    meta: &TcpFlowMeta,
    port: u16,
) -> Result<(String, Vec<u8>)> {
    if let Some(domain) = &meta.resolved_host {
        return Ok((domain.to_string(), Vec::new()));
    }
    if matches!(port, 443 | 8443)
        && let Ok(hello) =
            read_client_hello_with_timeout(stream, BRIDGE_SNI_PEEK_TIMEOUT, BRIDGE_CONNECT_TIMEOUT)
                .await
    {
        return match hello {
            ReadHello::Hello(ch) => {
                let host = ch.sni.unwrap_or_else(|| meta.dst_addr.ip().to_string());
                Ok((host, ch.raw))
            }
            ReadHello::NotTls { raw } => Ok((meta.dst_addr.ip().to_string(), raw)),
            ReadHello::Idle => Ok((meta.dst_addr.ip().to_string(), Vec::new())),
        };
    }
    Ok((meta.dst_addr.ip().to_string(), Vec::new()))
}

fn build_bridge_connect_request(authority: &str, bridge: &DesktopBridgeConfig) -> String {
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    let token = bridge.token.trim();
    if !token.is_empty() {
        match bridge.auth_mode {
            BridgeAuthMode::Bearer => {
                req.push_str(&format!("Proxy-Authorization: Bearer {token}\r\n"));
                req.push_str(&format!("X-Zniff-Device-Token: {token}\r\n"));
            }
            BridgeAuthMode::Basic => {
                let creds = if token.contains(':') {
                    token.to_string()
                } else {
                    format!("{token}:")
                };
                let encoded = base64_encode(creds.as_bytes());
                req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
            }
        }
    }
    let label = bridge.sanitized_device_label();
    if !label.is_empty() {
        req.push_str(&format!("X-Zniff-Device-Label: {label}\r\n"));
    }
    req.push_str("Connection: keep-alive\r\n\r\n");
    req
}

async fn tunnel_bidirectional<A, B>(mut client: A, mut upstream: B) -> Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}
