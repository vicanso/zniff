//! End-to-end integration tests for Step 3A:
//! mobile pairing, 4-way credential isolation, incremental flow/body sync,
//! bidirectional rule/preset sync filtering, and VPN desktop bridge.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::ca::Ca;
use crate::config::{RuleGroup, SavedProfile};
use crate::desktop_hub::{HubDesktopExt, new_hub};
use crate::mobile_sync::{
    MobileSyncManager, PairExchangeResponse, PairingPayload, SyncBodyUpload, SyncFlowAck,
    SyncFlowBatch, SyncFlowDelta, SyncRulesApplyResult, SyncRulesExport, SyncRulesUpdate,
    ca_fingerprint_colon, ca_fingerprint_hex, filter_portable_rules,
};
use crate::proxy::{Hub, listen, parse_head, spawn_test_serve};
use crate::relay::{
    Relay, normalize_base, pull_sync_rules, push_sync_body, push_sync_flows_ndjson, push_sync_rules,
};
use crate::session::base64_encode;
use crate::web::WebServer;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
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

async fn setup_hub_and_proxy(prefix: &str) -> (TempDirGuard, Arc<Ca>, Arc<Hub>, SocketAddr) {
    let dir = TempDirGuard::new(prefix);
    let ca = Arc::new(Ca::open(&dir.0).unwrap());
    let hub = Arc::new(new_hub(Arc::clone(&ca)).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    spawn_test_serve(proxy, Arc::clone(&hub));
    (dir, ca, hub, proxy_addr)
}

async fn raw_http_req(addr: SocketAddr, req: &[u8]) -> (u16, Vec<(String, String)>, Vec<u8>) {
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

async fn http_json_call(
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

fn basic_auth(cred: &str) -> String {
    format!("Basic {}", base64_encode(cred.as_bytes()))
}

#[test]
fn pairing_payload_uri_roundtrip_and_no_secret_leak() {
    let dir = TempDirGuard::new("pair-uri");
    let ca = Arc::new(Ca::open(&dir.0).unwrap());
    let sync = MobileSyncManager::new(ca.dir().to_path_buf());

    let payload = sync.begin_pairing(
        vec!["192.168.10.22".into(), "10.0.0.5".into()],
        8877,
        8080,
        &ca,
        Duration::from_secs(300),
    );
    let expected_fp = ca_fingerprint_hex(&ca);
    assert_eq!(expected_fp.len(), 64);
    assert_eq!(payload.ca_fingerprint, expected_fp);
    assert!(ca_fingerprint_colon(&ca).contains(':'));
    assert!(payload.pair_token.starts_with("znf_pair_"));

    let uri = payload.to_uri();
    assert!(uri.starts_with("zniff://pair?"));
    assert!(!uri.contains("BEGIN PRIVATE KEY"));
    assert!(!uri.contains("ca.key"));

    let parsed = PairingPayload::from_uri(&uri).expect("parse zniff://pair URI");
    assert_eq!(parsed, payload);

    let json_text = serde_json::to_string(&payload).unwrap();
    assert!(!json_text.contains("BEGIN PRIVATE KEY"));
    assert!(!json_text.contains("web_auth"));
    assert!(!json_text.contains("proxy_auth"));
    assert!(!json_text.contains("relay_token"));
}

#[tokio::test]
async fn pair_exchange_single_use_expiry_persistence_and_revocation() {
    let (dir, ca, hub, proxy_addr) = setup_hub_and_proxy("pair-ex").await;
    let sync = hub.mobile_sync();

    // Invalid pair_token -> 401.
    let (status, bad) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        br#"{"pair_token":"znf_pair_wrong","device_name":"iPhone 16","platform":"ios"}"#,
    )
    .await;
    assert_eq!(status, 401, "{bad}");
    assert_eq!(bad["code"], "invalid");

    // Expired pair_token -> 401.
    let expired = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_millis(1),
    );
    tokio::time::sleep(Duration::from_millis(15)).await;
    let (status, exp_res) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "pair_token": expired.pair_token,
            "device_name": "iPhone 16",
            "platform": "ios",
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(status, 401, "{exp_res}");
    assert_eq!(exp_res["code"], "expired");

    // Valid one-time pair_token -> 200 with device_token + device_label.
    let active = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(120),
    );
    let body = serde_json::to_vec(&json!({
        "pair_token": active.pair_token,
        "device_name": "iPhone 16",
        "platform": "ios",
    }))
    .unwrap();
    let (status, ok_val) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(status, 200, "{ok_val}");
    let exchanged: PairExchangeResponse = serde_json::from_value(ok_val).unwrap();
    assert!(exchanged.ok);
    assert!(exchanged.device_token.starts_with("znf_dev_"));
    assert_eq!(exchanged.device_label, "iPhone 16 · 协同");
    assert_eq!(exchanged.ca_fingerprint, ca_fingerprint_hex(&ca));
    assert_eq!(sync.list_devices().len(), 1);
    assert!(sync.active_pairing().is_none());

    // Single-use replay -> 401 used.
    let (status, replay_val) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(status, 401, "{replay_val}");
    assert_eq!(replay_val["code"], "used");

    // Registry stores only SHA-256 hash on disk, never plaintext device_token, and survives reload.
    let store_path = dir.0.join(if crate::config::is_dev_mode() {
        "mobile-sync.dev.json"
    } else {
        "mobile-sync.json"
    });
    let on_disk = std::fs::read_to_string(&store_path).unwrap();
    assert!(!on_disk.contains(&exchanged.device_token));
    let reloaded = MobileSyncManager::new(ca.dir().to_path_buf());
    assert_eq!(
        reloaded
            .authenticate_raw_token(&exchanged.device_token)
            .unwrap()
            .device_id,
        exchanged.device_id
    );

    // Bearer access works before revocation and returns 401 immediately after revocation.
    let auth = format!("Bearer {}", exchanged.device_token);
    let (status, _) = http_json_call(
        proxy_addr,
        "GET",
        "/sync/rules",
        &[("Authorization", auth.as_str())],
        &[],
    )
    .await;
    assert_eq!(status, 200);

    assert!(sync.revoke_device(&exchanged.device_id));
    assert!(sync.list_devices().is_empty());
    let (status, _) = http_json_call(
        proxy_addr,
        "GET",
        "/sync/rules",
        &[("Authorization", auth.as_str())],
        &[],
    )
    .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn four_way_auth_isolation_between_web_proxy_relay_and_sync() {
    let (_dir, _ca, hub, proxy_addr) = setup_hub_and_proxy("auth-iso").await;
    hub.set_proxy_auth("proxyuser:proxypass");
    let relay_tok = "relay-only-secret";
    hub.set_relay_ingress(true, relay_tok);
    let (share_id, _) = hub.begin_share(Duration::from_secs(120), "");

    let view_auth = "viewer:viewpass";
    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        relay_tok,
        view_auth,
        "",
        Arc::clone(&hub),
        hub.mobile_sync(),
    )
    .unwrap();
    let relay_addr = relay.addr();

    let web_auth = "admin:adminpass";
    let web = WebServer::start_with_web_auth(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
        web_auth.to_string(),
    )
    .unwrap();
    let web_addr = web.addr();

    // Console endpoints require web_auth and reject missing auth; begin pair via web_auth.
    let (status, _) = http_json_call(web_addr, "GET", "/api/pair", &[], &[]).await;
    assert_eq!(status, 401);
    let web_basic = basic_auth(web_auth);
    let (status, pair_resp) = http_json_call(
        web_addr,
        "POST",
        "/api/pair",
        &[("Authorization", web_basic.as_str())],
        br#"{"ttl_secs":120}"#,
    )
    .await;
    assert_eq!(status, 200, "{pair_resp}");
    let pair_token = pair_resp["pairing"]["pair_token"]
        .as_str()
        .unwrap()
        .to_string();

    // Mobile exchanges pair_token on WebServer WITHOUT web_auth -> receives device_token.
    let (status, ex_val) = http_json_call(
        web_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "pair_token": pair_token,
            "device_name": "Pixel 9",
            "platform": "android",
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(status, 200, "{ex_val}");
    let device_token = ex_val["device_token"].as_str().unwrap().to_string();
    let device_bearer = format!("Bearer {device_token}");

    // 1. device_token CANNOT unlock web_auth endpoints.
    for path in ["/api/state", "/api/flows", "/api/pair"] {
        let (st, _) = http_json_call(
            web_addr,
            "GET",
            path,
            &[("Authorization", device_bearer.as_str())],
            &[],
        )
        .await;
        assert_eq!(st, 401, "device_token must be rejected on {path}");
    }

    // 2. device_token CANNOT push to relay share slot (which expects relay_token).
    let relay_put_path = format!("/s/{share_id}/flows.json");
    let (st, _) = http_json_call(
        relay_addr,
        "PUT",
        &relay_put_path,
        &[("Authorization", device_bearer.as_str())],
        br#"{"flows":[]}"#,
    )
    .await;
    assert_eq!(st, 401, "device_token must be rejected on relay PUT");
    let (st, _) = http_json_call(
        proxy_addr,
        "PUT",
        &relay_put_path,
        &[("Authorization", device_bearer.as_str())],
        br#"{"flows":[]}"#,
    )
    .await;
    assert_eq!(
        st, 401,
        "device_token must be rejected on desktop relay PUT"
    );

    // 3. web_auth, proxy_auth, relay_token, and view_auth are ALL rejected on /sync/*.
    let proxy_basic = basic_auth("proxyuser:proxypass");
    let view_basic = basic_auth(view_auth);
    let relay_bearer = format!("Bearer {relay_tok}");
    for wrong_auth in [
        web_basic.as_str(),
        proxy_basic.as_str(),
        view_basic.as_str(),
        relay_bearer.as_str(),
    ] {
        for addr in [web_addr, proxy_addr, relay_addr] {
            let (st, _) = http_json_call(
                addr,
                "GET",
                "/sync/rules",
                &[("Authorization", wrong_auth)],
                &[],
            )
            .await;
            assert_eq!(
                st, 401,
                "foreign auth must be rejected on /sync/rules ({addr})"
            );
        }
    }

    // 4. device_token succeeds on /sync/rules across WebServer, capture port, and Relay.
    for addr in [web_addr, proxy_addr, relay_addr] {
        let (st, val) = http_json_call(
            addr,
            "GET",
            "/sync/rules",
            &[("Authorization", device_bearer.as_str())],
            &[],
        )
        .await;
        assert_eq!(st, 200, "device_token must work on {addr}: {val}");
    }
    drop(web);
    drop(relay);
}

#[tokio::test]
async fn incremental_flow_push_ndjson_body_callback_and_relay_delta() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("inc-flows").await;
    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(60),
    );
    let device = sync
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: "iPhone 16".into(),
                platform: "ios".into(),
                ..Default::default()
            },
            &ca,
            proxy_addr.port(),
            proxy_addr.port(),
        )
        .unwrap();

    let requested_bodies = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let cb_log = Arc::clone(&requested_bodies);
    sync.set_body_request_callback(Arc::new(move |dev_id, remote_id| {
        cb_log.lock().unwrap().push((dev_id.to_string(), remote_id));
    }));

    let web = WebServer::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
    )
    .unwrap();
    let web_addr = web.addr();

    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        "relay-sec",
        "",
        "",
        Arc::clone(&hub),
        Arc::clone(&sync),
    )
    .unwrap();
    let relay_base = normalize_base(&format!("http://{}", relay.addr())).unwrap();

    // Push 2 flows via NDJSON directly to Relay /sync/flows.
    let deltas = vec![
        SyncFlowDelta {
            id: 101,
            protocol: "HTTP/2".into(),
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            request_bytes: 18,
            response_bytes: 21,
            request_body_deferred: true,
            response_body_deferred: true,
            app: Some("ShopApp".into()),
            ..Default::default()
        },
        SyncFlowDelta {
            id: 102,
            protocol: "HTTP/1.1".into(),
            method: "GET".into(),
            host: "cdn.vicanso.dev".into(),
            path: "/app.js".into(),
            url: "https://cdn.vicanso.dev/app.js".into(),
            status: Some(200),
            finished: Some(true),
            total_ms: Some(17),
            response_body: Some("console.log('vicanso');".into()),
            ..Default::default()
        },
    ];
    let ack1: SyncFlowAck = push_sync_flows_ndjson(&relay_base, &device.device_token, &deltas)
        .await
        .unwrap();
    assert_eq!(ack1.created, 2);
    assert_eq!(ack1.updated, 0);
    assert_eq!(ack1.device_label, "iPhone 16 · 协同");
    let local_101 = ack1.local_ids[0];
    let local_102 = ack1.local_ids[1];

    hub.with_session(|session| {
        assert_eq!(session.len(), 2);
        let f1 = session.get(local_101).unwrap();
        assert_eq!(f1.host, "api.vicanso.dev");
        assert_eq!(f1.client_ip, "iPhone 16 · 协同 · ShopApp");
        let f2 = session.get(local_102).unwrap();
        assert_eq!(f2.client_ip, "iPhone 16 · 协同");
        assert_eq!(f2.response_body, b"console.log('vicanso');");
    });

    // Incremental update via WebServer POST /sync/flows JSON batch updates #101 in place + adds #103.
    let auth = format!("Bearer {}", device.device_token);
    let batch2 = SyncFlowBatch {
        reset: false,
        device_label: None,
        flows: vec![
            SyncFlowDelta {
                id: 101,
                status: Some(201),
                finished: Some(true),
                ttfb_ms: Some(12),
                total_ms: Some(35),
                request_bytes: 18,
                response_bytes: 21,
                ..Default::default()
            },
            SyncFlowDelta {
                id: 103,
                protocol: "WebSocket".into(),
                method: "GET".into(),
                host: "ws.vicanso.dev".into(),
                path: "/feed".into(),
                url: "https://ws.vicanso.dev/feed".into(),
                status: Some(101),
                ..Default::default()
            },
        ],
    };
    let (status, ack2_val) = http_json_call(
        web_addr,
        "POST",
        "/sync/flows",
        &[
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
        ],
        &serde_json::to_vec(&batch2).unwrap(),
    )
    .await;
    assert_eq!(status, 200, "{ack2_val}");
    let ack2: SyncFlowAck = serde_json::from_value(ack2_val).unwrap();
    assert_eq!(ack2.updated, 1);
    assert_eq!(ack2.created, 1);
    assert_eq!(ack2.local_ids[0], local_101);
    hub.with_session(|session| {
        assert_eq!(session.len(), 3);
        let updated = session.get(local_101).unwrap();
        assert_eq!(updated.status, Some(201));
    });

    // Opening flow detail on WebServer triggers deferred body callback & queues want_bodies.
    let (status, _) = http_json_call(
        web_addr,
        "GET",
        &format!("/api/flows/{local_101}"),
        &[],
        &[],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        requested_bodies.lock().unwrap().as_slice(),
        &[(device.device_id.clone(), 101)]
    );

    let (status, pending_val) = http_json_call(
        proxy_addr,
        "GET",
        "/sync/body",
        &[("Authorization", auth.as_str())],
        &[],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(pending_val["pending_remote_ids"], json!([101]));

    // Mobile pushes deferred body via Relay client helper; flow detail then carries full body.
    let local_id = push_sync_body(
        &relay_base,
        &device.device_token,
        &SyncBodyUpload {
            remote_id: 101,
            request_body: Some(r#"{"sku":"zniff-pro"}"#.into()),
            response_body: Some(r#"{"order_id":"ord_99"}"#.into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(local_id, local_101);

    let (status, detail) = http_json_call(
        web_addr,
        "GET",
        &format!("/api/flows/{local_101}"),
        &[],
        &[],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(detail["request_body"], r#"{"sku":"zniff-pro"}"#);
    assert_eq!(detail["response_body"], r#"{"order_id":"ord_99"}"#);

    // Also verify PUT /s/{id}/flows.ndjson merges incremental deltas into the relay share slot.
    let (share_id, _) = hub.begin_share(Duration::from_secs(60), "");
    let exp1 = hub.share_export(&share_id).unwrap();
    let put_path = format!("/s/{share_id}/flows.json");
    let (st, _) = http_json_call(
        relay.addr(),
        "PUT",
        &put_path,
        &[("Authorization", "Bearer relay-sec")],
        exp1.document.as_bytes(),
    )
    .await;
    assert_eq!(st, 204);
    let ndjson_path = format!("/s/{share_id}/flows.ndjson");
    let ndjson_line = serde_json::to_vec(&SyncFlowDelta {
        id: 999,
        protocol: "HTTP/2".into(),
        method: "GET".into(),
        host: "delta.vicanso.dev".into(),
        path: "/stream".into(),
        url: "https://delta.vicanso.dev/stream".into(),
        status: Some(200),
        finished: Some(true),
        ..Default::default()
    })
    .unwrap();
    let (st, _) = http_json_call(
        relay.addr(),
        "PUT",
        &ndjson_path,
        &[("Authorization", "Bearer relay-sec")],
        &ndjson_line,
    )
    .await;
    assert_eq!(st, 204);
    let (st, flows_doc) = http_json_call(
        relay.addr(),
        "GET",
        &format!("/s/{share_id}/flows.json"),
        &[],
        &[],
    )
    .await;
    assert_eq!(st, 200);
    assert!(
        flows_doc["flows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["host"] == "delta.vicanso.dev"),
        "expected merged NDJSON delta flow in /s/{share_id}/flows.json: {flows_doc}"
    );
    drop(web);
    drop(relay);
}

#[tokio::test]
async fn bidirectional_rule_sync_filters_desktop_only_rules_with_warnings() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("rule-sync").await;
    let desktop_rules = "\
map-local api.vicanso.dev/v1/health status=200
map-local static.vicanso.dev/cfg /tmp/zniff-local-secret.json
webhook events.vicanso.dev http://127.0.0.1:9999/hook
break api.vicanso.dev/v1/pay
delay slow.vicanso.dev 40ms";
    hub.set_rules(desktop_rules);
    hub.set_rule_groups(&[RuleGroup {
        name: "vicanso-group".into(),
        enabled: true,
        rules: "header api.vicanso.dev res set X-Vicanso 1\nmap-local cdn.vicanso.dev /tmp/cdn.js"
            .into(),
    }]);
    hub.set_mobile_presets(&[SavedProfile {
        name: "Vicanso QA".into(),
        filter: "host:vicanso.dev".into(),
        bypass_hosts: "*.internal.vicanso.dev".into(),
        rules: "block ads.vicanso.dev\nwebhook log.vicanso.dev http://127.0.0.1:9001/cb".into(),
        upstream_proxy: String::new(),
        rules_enabled: true,
        breaks_enabled: true,
        show_tunnel_failures: false,
    }]);

    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(60),
    );
    let device = sync
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: "iPad Pro".into(),
                platform: "ios".into(),
                ..Default::default()
            },
            &ca,
            proxy_addr.port(),
            proxy_addr.port(),
        )
        .unwrap();

    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        "relay-rules-tok",
        "",
        "",
        Arc::clone(&hub),
        Arc::clone(&sync),
    )
    .unwrap();
    let base = normalize_base(&format!("http://{}", relay.addr())).unwrap();

    // GET /sync/rules exports portable rules + structured warnings for desktop-only lines.
    let exported: SyncRulesExport = pull_sync_rules(&base, &device.device_token).await.unwrap();
    assert!(exported.ok);
    assert!(exported.rules.contains("api.vicanso.dev/v1/health"));
    assert!(exported.rules.contains("slow.vicanso.dev"));
    assert!(!exported.rules.contains("/tmp/zniff-local-secret.json"));
    assert!(!exported.rules.contains("webhook"));
    assert!(!exported.rules.contains("break api.vicanso.dev"));
    assert!(exported.skipped_rules.iter().any(|w| w.scope == "workspace"
        && w.verb == "map-local"
        && w.reason == "host_filesystem_path"));
    assert!(
        exported.skipped_rules.iter().any(|w| w.scope == "workspace"
            && w.verb == "webhook"
            && w.reason == "loopback_webhook")
    );
    assert!(
        exported.skipped_rules.iter().any(|w| w.scope == "workspace"
            && w.verb == "break"
            && w.reason == "desktop_breakpoint")
    );
    assert_eq!(exported.rule_groups.len(), 1);
    assert!(!exported.rule_groups[0].rules.contains("/tmp/cdn.js"));
    assert_eq!(exported.presets.len(), 1);
    assert!(!exported.presets[0].rules.contains("webhook"));

    // PUT /sync/rules applies portable mobile rules while filtering unsupported rules and
    // preserving desktop-only lines when preserve_desktop_only=true.
    let update = SyncRulesUpdate {
        rules: Some(
            "map-remote mobile.vicanso.dev/ping https://pong.vicanso.dev/ping\nmap-local bad.vicanso.dev /etc/passwd"
                .into(),
        ),
        rule_groups: None,
        presets: Some(vec![SavedProfile {
            name: "Mobile Sync Preset".into(),
            filter: String::new(),
            bypass_hosts: String::new(),
            rules: "map-local edge.vicanso.dev status=418".into(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        }]),
        bypass_hosts: Some("*.bypass.vicanso.dev".into()),
        rules_enabled: Some(true),
        preserve_desktop_only: true,
    };
    let applied: SyncRulesApplyResult = push_sync_rules(&base, &device.device_token, &update)
        .await
        .unwrap();
    assert!(applied.ok);
    assert!(applied.rules.contains("mobile.vicanso.dev/ping"));
    assert!(applied.rules.contains("map-local static.vicanso.dev/cfg"));
    assert!(!applied.rules.contains("/etc/passwd"));
    assert_eq!(applied.presets_count, 1);
    assert!(
        applied.skipped_rules.iter().any(|w| w.scope == "workspace"
            && w.verb == "map-local"
            && w.raw.contains("/etc/passwd"))
    );

    let (portable, warnings) = filter_portable_rules(desktop_rules, "test", None, false);
    assert!(!portable.contains("webhook"));
    assert_eq!(warnings.len(), 3);
    drop(relay);
}

#[tokio::test]
async fn vpn_desktop_bridge_enforces_token_allow_hosts_rules_and_tags_flows() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("bridge-vpn").await;
    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(60),
    );
    let device = sync
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: "iPhone 16".into(),
                platform: "ios".into(),
                ..Default::default()
            },
            &ca,
            proxy_addr.port(),
            proxy_addr.port(),
        )
        .unwrap();

    // Start local upstream server on 127.0.0.1:0 so zero external network traffic is needed.
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = upstream.accept().await {
            let mut buf = [0_u8; 2048];
            let _ = s.read(&mut buf).await;
            let body = b"from-vicanso-upstream";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.write_all(body).await;
        }
    });

    let mock_path = _dir.0.join("bridge-mock.json");
    std::fs::write(&mock_path, br#"{"bridged":true}"#).unwrap();

    hub.set_allow_hosts("*.vicanso.dev\n-blocked.vicanso.dev")
        .unwrap();
    hub.set_rules(&format!(
        "map-local api.vicanso.dev/mock {}\nheader api.vicanso.dev/mock res set X-Bridge-Rule hit",
        mock_path.display()
    ));
    hub.set_rules_enabled(true);

    // 1. Missing or invalid bridge token -> 401.
    let (st, _, _) = raw_http_req(
        proxy_addr,
        b"GET http://api.vicanso.dev/mock HTTP/1.1\r\nHost: api.vicanso.dev\r\nX-Zniff-Bridge-Token: znf_dev_bad\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st, 401);

    // 2. Denied host outside allow_hosts -> 403 and recorded in allow_denied_summary.
    let connect_denied = format!(
        "CONNECT blocked.vicanso.dev:443 HTTP/1.1\r\nHost: blocked.vicanso.dev:443\r\nProxy-Authorization: Bearer {}\r\n\r\n",
        device.device_token
    );
    let (st, _, _) = raw_http_req(proxy_addr, connect_denied.as_bytes()).await;
    assert_eq!(st, 403);
    assert!(
        hub.allow_denied_summary()
            .hosts
            .iter()
            .any(|(h, _)| h == "blocked.vicanso.dev")
    );

    // 3. Allowed *.vicanso.dev plain-HTTP bridge executes desktop rule & tags flow with device_label.
    let plain_req = format!(
        "GET http://api.vicanso.dev/mock HTTP/1.1\r\nHost: api.vicanso.dev\r\nX-Zniff-Bridge-Token: {}\r\nConnection: close\r\n\r\n",
        device.device_token
    );
    let (st, hdrs, resp_body) = raw_http_req(proxy_addr, plain_req.as_bytes()).await;
    assert_eq!(st, 200);
    assert_eq!(resp_body, br#"{"bridged":true}"#);
    assert!(
        hdrs.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("x-bridge-rule") && v == "hit")
    );

    // 4. CONNECT bridge tunnel to allowed 127.0.0.1 upstream passes through MITM/plain_http and tags client_ip.
    hub.set_allow_hosts("*.vicanso.dev\n127.0.0.1").unwrap();
    let mut tunnel = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_ok = format!(
        "CONNECT {upstream_addr} HTTP/1.1\r\nHost: {upstream_addr}\r\nProxy-Authorization: Bearer {}\r\n\r\n",
        device.device_token
    );
    tunnel.write_all(connect_ok.as_bytes()).await.unwrap();
    let mut head_buf = [0_u8; 256];
    let n = tunnel.read(&mut head_buf).await.unwrap();
    let head_str = String::from_utf8_lossy(&head_buf[..n]);
    assert!(head_str.starts_with("HTTP/1.1 200"), "{head_str}");

    let inner_req =
        format!("GET /hello HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n");
    tunnel.write_all(inner_req.as_bytes()).await.unwrap();
    let mut tun_body = Vec::new();
    timeout(Duration::from_secs(3), tunnel.read_to_end(&mut tun_body))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&tun_body).contains("from-vicanso-upstream"),
        "{}",
        String::from_utf8_lossy(&tun_body)
    );

    // Give capture worker a brief moment to commit flow completion into Session.
    tokio::time::sleep(Duration::from_millis(40)).await;
    hub.with_session(|session| {
        let tagged = session
            .iter()
            .filter(|f| f.client_ip.contains("iPhone 16 · 协同"))
            .count();
        assert!(
            tagged >= 2,
            "expected >= 2 bridged flows tagged with device_label, got {tagged}"
        );
    });
}

#[tokio::test]
async fn web_hub_pairing_ops_and_state_runtime_visibility() {
    let (_dir, _ca, hub, proxy_addr) = setup_hub_and_proxy("web-hub-pair").await;
    let web = WebServer::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
    )
    .unwrap();
    let web_addr = web.addr();

    let (st, begin_val) = http_json_call(
        web_addr,
        "POST",
        "/api/hub",
        &[("Content-Type", "application/json")],
        br#"{"op":"begin_mobile_pairing","value":{"ttl_secs":180}}"#,
    )
    .await;
    assert_eq!(st, 200, "{begin_val}");
    let pair_token = begin_val["pairing"]["pair_token"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        begin_val["pair_uri"]
            .as_str()
            .unwrap()
            .starts_with("zniff://pair?")
    );
    assert_eq!(begin_val["paired_devices_count"], 0);

    let (st, ex_val) = http_json_call(
        web_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "pair_token": pair_token,
            "device_name": "Galaxy S25",
            "platform": "android",
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(st, 200, "{ex_val}");
    let dev_id = ex_val["device_id"].as_str().unwrap().to_string();

    let (st, state_val) = http_json_call(web_addr, "GET", "/api/state", &[], &[]).await;
    assert_eq!(st, 200);
    assert_eq!(state_val["paired_devices_count"], 1);
    assert_eq!(
        state_val["paired_devices"][0]["device_label"],
        "Galaxy S25 · 协同"
    );

    let (st, rev_val) = http_json_call(
        web_addr,
        "POST",
        "/api/hub",
        &[("Content-Type", "application/json")],
        serde_json::to_vec(&json!({
            "op": "revoke_mobile_device",
            "value": { "device_id": dev_id },
        }))
        .unwrap()
        .as_slice(),
    )
    .await;
    assert_eq!(st, 200, "{rev_val}");
    assert_eq!(rev_val["paired_devices_count"], 0);
    drop(web);
}

#[tokio::test]
async fn vpn_desktop_bridge_triggers_desktop_breakpoint() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("bridge-break").await;
    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(60),
    );
    let device = sync
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: "iPhone 16".into(),
                platform: "ios".into(),
                ..Default::default()
            },
            &ca,
            proxy_addr.port(),
            proxy_addr.port(),
        )
        .unwrap();

    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = upstream.accept().await {
            let mut buf = [0_u8; 2048];
            let _ = s.read(&mut buf).await;
            let body = br#"{"default":true}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.write_all(body).await;
        }
    });

    hub.set_allow_hosts("127.0.0.1").unwrap();
    hub.set_rules("break-res 127.0.0.1/paused");
    hub.set_rules_enabled(true);
    hub.set_breaks_enabled(true);

    let req = format!(
        "GET http://{upstream_addr}/paused HTTP/1.1\r\nHost: {upstream_addr}\r\nX-Zniff-Bridge-Token: {}\r\nConnection: close\r\n\r\n",
        device.device_token
    );
    let req_task = tokio::spawn(async move { raw_http_req(proxy_addr, req.as_bytes()).await });

    let mut paused = false;
    for _ in 0..40 {
        if !hub.paused_queue().is_empty() {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(paused, "bridged flow did not pause at desktop breakpoint");

    hub.resolve_break(crate::proxy::BreakDecision {
        drop: false,
        headers: Some(vec![("X-Resumed".into(), "mobile-bridge".into())]),
        body: Some(br#"{"resumed":true}"#.to_vec()),
        status: Some(202),
    });
    let (st, hdrs, body) = req_task.await.unwrap();
    assert_eq!(st, 202);
    assert_eq!(body, br#"{"resumed":true}"#);
    assert!(
        hdrs.iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("x-resumed") && v == "mobile-bridge")
    );
}

#[tokio::test]
async fn pair_exchange_via_six_digit_pin_lockout_and_single_use() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("pair-pin").await;
    let sync = hub.mobile_sync();

    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(300),
    );
    assert_eq!(pair.pair_code.len(), 6);
    assert!(pair.pair_code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(pair.formatted_pair_code().len(), 7);

    // Non-6-digit PIN -> 400 bad_request without burning attempts.
    let bad_fmt_body = br#"{"pair_code":"12ab","device_name":"iPhone 16e","platform":"ios"}"#;
    let (st, bad_fmt) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        bad_fmt_body,
    )
    .await;
    assert_eq!(st, 400, "{bad_fmt}");
    assert_eq!(bad_fmt["code"], "bad_request");

    // Exhaust MAX_PAIR_CODE_ATTEMPTS (5) wrong tries -> burns the pending slot.
    let wrong_pin = if pair.pair_code == "000000" {
        "999999"
    } else {
        "000000"
    };
    let wrong_payload = serde_json::to_vec(&json!({
        "pair_code": wrong_pin,
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    for attempt in 1..=5 {
        let (st, err) = http_json_call(
            proxy_addr,
            "POST",
            "/api/pair/exchange",
            &[("Content-Type", "application/json")],
            &wrong_payload,
        )
        .await;
        assert_eq!(st, 401, "attempt {attempt}: {err}");
        assert_eq!(err["code"], "invalid");
    }
    assert!(
        sync.active_pairing().is_none(),
        "locked pairing should clear active_pairing"
    );

    // Even the original valid PIN must now fail after brute-force lockout.
    let original_req = serde_json::to_vec(&json!({
        "pair_code": pair.pair_code,
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    let (st, locked_err) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &original_req,
    )
    .await;
    assert_eq!(st, 401, "{locked_err}");
    assert_eq!(locked_err["code"], "invalid");

    // Fresh pairing succeeds using space-formatted PIN ("XXX YYY") and is single-use.
    let fresh = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(300),
    );
    let spaced_pin_req = serde_json::to_vec(&json!({
        "pair_code": fresh.formatted_pair_code(),
        "device_name": "iPhone 16e",
        "platform": "ios",
    }))
    .unwrap();
    let (st, ok) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &spaced_pin_req,
    )
    .await;
    assert_eq!(st, 200, "{ok}");
    assert_eq!(ok["ok"], true);
    assert!(
        ok["device_token"]
            .as_str()
            .is_some_and(|s| s.starts_with("znf_dev_"))
    );

    // Reusing the same PIN fails as `used`.
    let (st, used_err) = http_json_call(
        proxy_addr,
        "POST",
        "/api/pair/exchange",
        &[("Content-Type", "application/json")],
        &spaced_pin_req,
    )
    .await;
    assert_eq!(st, 401, "{used_err}");
    assert_eq!(used_err["code"], "used");
}

#[tokio::test]
async fn sync_flows_preserves_historical_timestamps_and_classifies_memory_pressure_notice() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("sync-ts-notice").await;
    let sync = hub.mobile_sync();
    let pair = sync.begin_pairing(
        vec!["127.0.0.1".into()],
        proxy_addr.port(),
        proxy_addr.port(),
        &ca,
        Duration::from_secs(60),
    );
    let device = sync
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: pair.pair_token,
                device_name: "iPhone 16e".into(),
                platform: "ios".into(),
                ..Default::default()
            },
            &ca,
            proxy_addr.port(),
            proxy_addr.port(),
        )
        .unwrap();

    let started_ms = 1_700_000_000_000_u64;
    let response_ms = started_ms + 35;
    let finished_ms = started_ms + 140;
    let body_bytes = br#"{"service":"vicanso.dev","ok":true}"#;
    let batch_json = serde_json::to_vec(&json!({
        "flows": [
            {
                "remote_id": 101,
                "rev": 1,
                "protocol": "HTTPS",
                "method": "GET",
                "host": "api.vicanso.dev",
                "path": "/v1/health",
                "url": "https://api.vicanso.dev/v1/health",
                "status": 200,
                "request_headers": [["accept", "application/json"]],
                "response_headers": [["content-type", "application/json"]],
                "response_body_b64": base64_encode(body_bytes),
                "request_bytes": 64,
                "response_bytes": body_bytes.len(),
                "started_ms": started_ms,
                "response_ms": response_ms,
                "finished_ms": finished_ms,
                "finished": true,
                "device_label": "iPhone 16e",
                "rule_hit": "",
                "comment": ""
            },
            {
                "remote_id": 102,
                "rev": 1,
                "protocol": "Tunnel",
                "method": "CONNECT",
                "host": "stream.vicanso.dev:443",
                "path": "",
                "url": "stream.vicanso.dev:443",
                "error": "内存压力降级，已改为隧道",
                "request_bytes": 1024,
                "response_bytes": 2048,
                "started_ms": started_ms + 500,
                "finished_ms": started_ms + 750,
                "finished": true,
                "device_label": "iPhone 16e",
                "rule_hit": "",
                "comment": ""
            }
        ]
    }))
    .unwrap();

    let auth = format!("Bearer {}", device.device_token);
    let (st, ack) = http_json_call(
        proxy_addr,
        "POST",
        "/sync/flows",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
        ],
        &batch_json,
    )
    .await;
    assert_eq!(st, 200, "{ack}");
    assert_eq!(ack["accepted"], 2);

    hub.with_session(|session| {
        let flows = session.flows();
        let http_flow = flows
            .iter()
            .find(|f| f.host == "api.vicanso.dev")
            .expect("synced http flow");
        assert_eq!(
            http_flow.started,
            UNIX_EPOCH + Duration::from_millis(started_ms)
        );
        assert_eq!(
            http_flow.response_at,
            Some(UNIX_EPOCH + Duration::from_millis(response_ms))
        );
        assert_eq!(
            http_flow.finished_at,
            Some(UNIX_EPOCH + Duration::from_millis(finished_ms))
        );
        assert_eq!(http_flow.response_body, body_bytes);

        let notice_flow = flows
            .iter()
            .find(|f| f.host == "stream.vicanso.dev:443")
            .expect("synced memory pressure flow");
        assert!(notice_flow.is_tunnel_passthrough());
        assert!(!notice_flow.is_failed());
    });
}
