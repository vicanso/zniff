//! End-to-end integration tests for Step 3A:
//! mobile pairing, 4-way credential isolation, incremental flow/body sync,
//! bidirectional rule/preset sync filtering, and VPN desktop bridge.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::ca::Ca;
use crate::desktop_hub::{HubDesktopExt, new_hub};
use crate::mobile_sync::PairExchangeRequest;

pub(super) struct PairedDeviceCreds {
    pub(super) device_id: String,
    pub(super) device_token: String,
}
use crate::proxy::{Hub, listen, parse_head, spawn_test_serve};
use crate::session::base64_encode;

mod pairing;
mod sync_bridge;

pub(super) struct TempDirGuard(pub(super) PathBuf);

impl TempDirGuard {
    pub(super) fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("zniff-{prefix}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) async fn setup_hub_and_proxy(
    prefix: &str,
) -> (TempDirGuard, Arc<Ca>, Arc<Hub>, SocketAddr) {
    let dir = TempDirGuard::new(prefix);
    let ca = Arc::new(Ca::open(&dir.0).unwrap());
    let hub = Arc::new(new_hub(Arc::clone(&ca)).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    spawn_test_serve(proxy, Arc::clone(&hub));
    (dir, ca, hub, proxy_addr)
}

pub(super) fn pair_device_sync(
    hub: &Hub,
    ca: &Ca,
    proxy_port: u16,
    device_name: &str,
    platform: &str,
) -> PairedDeviceCreds {
    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_port,
        proxy_port,
        ca,
        Duration::from_secs(60),
    );
    let dev = sync
        .exchange_pairing(
            PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: device_name.into(),
                platform: platform.into(),
                ..Default::default()
            },
            ca,
            proxy_port,
            proxy_port,
        )
        .unwrap();
    PairedDeviceCreds {
        device_id: dev.device_id,
        device_token: dev.device_token,
    }
}

pub(super) async fn spawn_plain_echo_upstream(
    content_type: &'static str,
    body: &'static [u8],
) -> SocketAddr {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = upstream.accept().await {
            let mut buf = [0_u8; 2048];
            let _ = s.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.write_all(body).await;
        }
    });
    addr
}

pub(super) async fn raw_http_req(
    addr: SocketAddr,
    req: &[u8],
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(req).await.unwrap();
    let mut raw = Vec::new();
    timeout(Duration::from_secs(3), sock.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = parse_head(&raw[..split]).expect("parse HTTP response head");
    let status: u16 = head
        .start
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("HTTP response status code");
    let body = raw[split + 4..].to_vec();
    (status, head.headers, body)
}

pub(super) async fn http_json_call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, Value) {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    let mut wire = req.into_bytes();
    wire.extend_from_slice(body);
    let (status, _, resp_body) = raw_http_req(addr, &wire).await;
    let val = serde_json::from_slice::<Value>(&resp_body)
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&resp_body).to_string() }));
    (status, val)
}

pub(super) fn basic_auth(cred: &str) -> String {
    format!("Basic {}", base64_encode(cred.as_bytes()))
}
