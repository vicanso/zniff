use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{body_of, exchange, post, reserve_port};
use crate::ca::Ca;
use crate::proxy::new_desktop_hub;
use crate::web::{WebPrefs, WebServer};

fn temp_watch_dir() -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zniff-web-watch-{}-{nonce}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn spawn_loopback_hook_receiver() -> (SocketAddr, tokio::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(1);
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]);
                let len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + len {
                    let _ = tx.send(String::from_utf8_lossy(&buf).into_owned()).await;
                    break;
                }
            }
        }
        let _ = sock
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await;
    });
    (addr, rx)
}

#[tokio::test]
async fn web_hub_syncs_watch_rules_and_enforces_loopback_watch_webhooks() {
    let dir = temp_watch_dir();
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = new_desktop_hub(ca).unwrap();
    let (hook_addr, mut hook_rx) = spawn_loopback_hook_receiver().await;

    let prefs = WebPrefs::from_loaded(
        &crate::config::Config::default_for(false),
        dir.clone(),
        false,
    );
    let server = WebServer::start_with_prefs(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Arc::new(hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        prefs,
    )
    .unwrap();
    let addr = server.addr();

    let hook_url = format!("http://{hook_addr}/watch-callback");
    let (status, _) = post(
        addr,
        "/api/hub",
        &json!({
            "op": "set_watch_rules",
            "rules": [
                {
                    "name": "Payments 5xx",
                    "filter": "status:5xx host:pay.vicanso.dev",
                    "enabled": true,
                    "auto_pin": true,
                    "auto_color": "红色",
                    "auto_comment": " [oncall] ",
                    "webhook_url": hook_url,
                },
                {
                    "name": "Unsafe remote hook",
                    "filter": "host:auth.vicanso.dev",
                    "enabled": true,
                    "auto_pin": false,
                    "auto_color": "unknown",
                    "webhook_url": "https://evil.vicanso.dev/exfil",
                }
            ]
        })
        .to_string(),
    )
    .await;
    assert_eq!(status, 200);

    let (st_status, st_raw) = exchange(
        addr,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_status, 200);
    let state: Value = serde_json::from_str(body_of(&st_raw)).unwrap();
    let synced = state["prefs"]["watch_rules"].as_array().unwrap();
    assert_eq!(synced.len(), 2);
    assert_eq!(synced[0]["auto_pin"], true);
    assert_eq!(synced[0]["auto_color"], "red");
    assert_eq!(synced[0]["auto_comment"], "[oncall]");
    assert_eq!(synced[0]["webhook_url"], hook_url);
    assert!(synced[1].get("auto_color").is_none());
    assert!(synced[1].get("webhook_url").is_none());

    // Config file also persists sanitized watch_rules.
    let loaded = crate::config::load(&dir);
    assert_eq!(loaded.watch_rules.len(), 2);
    assert_eq!(loaded.watch_rules[0].auto_color.as_deref(), Some("red"));
    assert_eq!(loaded.watch_rules[1].webhook_url, "");

    // Non-loopback watch_webhook op is strictly rejected with 400.
    let (bad_status, _) = post(
        addr,
        "/api/hub",
        &json!({
            "op": "watch_webhook",
            "url": "https://evil.vicanso.dev/exfil",
            "payload": {"flow_id": 1}
        })
        .to_string(),
    )
    .await;
    assert_eq!(bad_status, 400);

    // Valid loopback watch_webhook op dispatches asynchronously to the 127.0.0.1:0 listener.
    let (ok_status, _) = post(
        addr,
        "/api/hub",
        &json!({
            "op": "watch_webhook",
            "url": hook_url,
            "payload": {
                "event": "watch.match",
                "rule": "Payments 5xx",
                "flow_id": 77,
                "url": "https://pay.vicanso.dev/checkout",
                "status": 502
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(ok_status, 200);

    let received = tokio::time::timeout(Duration::from_secs(3), hook_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(received.starts_with("POST /watch-callback HTTP/1.1\r\n"));
    assert!(received.contains("https://pay.vicanso.dev/checkout"));
    assert!(received.contains("\"status\":502"));

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
