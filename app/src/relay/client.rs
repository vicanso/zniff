use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{MAX_BODY, RelayBase, header_end, host_header, io_timeout};
use crate::proxy::{Hub, HubDesktopExt, ShareExport, SharePoll};

const PUSH_TICK: Duration = Duration::from_millis(100);
const PUSH_TICKS: u32 = 10;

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

pub(super) struct RelayConn {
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

pub(super) async fn push_export(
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

pub(super) async fn delete_share(base: &RelayBase, token: &str, id: &str) -> Result<(), PushError> {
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

#[derive(Debug)]
pub(super) struct PushError {
    pub(super) status: u16,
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

pub(super) async fn put_keep_alive(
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
