use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::{
    http_json_call, pair_device_sync, raw_http_req, setup_hub_and_proxy, spawn_plain_echo_upstream,
};
use crate::config::{RuleGroup, SavedProfile};
use crate::desktop_hub::HubDesktopExt;
use crate::mobile_sync::{
    SyncBodyUpload, SyncFlowAck, SyncFlowBatch, SyncFlowDelta, SyncRulesApplyResult,
    SyncRulesExport, SyncRulesUpdate, filter_portable_rules,
};
use crate::proxy::Hub;
use crate::relay::{
    Relay, normalize_base, pull_sync_rules, push_sync_body, push_sync_flows_ndjson, push_sync_rules,
};
use crate::session::base64_encode;
use crate::web::WebServer;

async fn verify_ndjson_share_delta_merge(hub: &Arc<Hub>, relay_addr: SocketAddr) {
    let (share_id, _) = hub.begin_share(Duration::from_secs(60), "");
    let exp1 = hub.share_export(&share_id).unwrap();
    let put_path = format!("/s/{share_id}/flows.json");
    let (st, _) = http_json_call(
        relay_addr,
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
        relay_addr,
        "PUT",
        &ndjson_path,
        &[("Authorization", "Bearer relay-sec")],
        &ndjson_line,
    )
    .await;
    assert_eq!(st, 204);
    let (st, flows_doc) = http_json_call(
        relay_addr,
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
}

async fn verify_deferred_body_pull_and_upload(
    web_addr: SocketAddr,
    proxy_addr: SocketAddr,
    relay_base: &crate::relay::RelayBase,
    device_id: &str,
    device_token: &str,
    local_101: u64,
    requested_bodies: &Arc<Mutex<Vec<(String, u64)>>>,
) {
    let auth = format!("Bearer {device_token}");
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
        &[(device_id.to_string(), 101)]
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

    let local_id = push_sync_body(
        relay_base,
        device_token,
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
}

async fn push_and_verify_initial_ndjson_flows(
    relay_base: &crate::relay::RelayBase,
    device_token: &str,
    hub: &Arc<crate::proxy::Hub>,
) -> u64 {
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
    let ack1: SyncFlowAck = push_sync_flows_ndjson(relay_base, device_token, &deltas)
        .await
        .unwrap();
    assert_eq!((ack1.created, ack1.updated), (2, 0));
    assert_eq!(ack1.device_label, "iPhone 16 · 协同");
    let (local_101, local_102) = (ack1.local_ids[0], ack1.local_ids[1]);

    hub.with_session(|session| {
        assert_eq!(session.len(), 2);
        let f1 = session.get(local_101).unwrap();
        assert_eq!(f1.host, "api.vicanso.dev");
        assert_eq!(f1.client_ip, "iPhone 16 · 协同 · ShopApp");
        let f2 = session.get(local_102).unwrap();
        assert_eq!(f2.client_ip, "iPhone 16 · 协同");
        assert_eq!(f2.response_body, b"console.log('vicanso');");
    });
    local_101
}

#[tokio::test]
async fn incremental_flow_push_ndjson_body_callback_and_relay_delta() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("inc-flows").await;
    let sync = hub.mobile_sync();
    let device = pair_device_sync(&hub, &ca, proxy_addr.port(), "iPhone 16", "ios");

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

    let local_101 =
        push_and_verify_initial_ndjson_flows(&relay_base, &device.device_token, &hub).await;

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
    assert_eq!(
        (ack2.updated, ack2.created, ack2.local_ids[0]),
        (1, 1, local_101)
    );
    hub.with_session(|session| {
        assert_eq!(session.len(), 3);
        assert_eq!(session.get(local_101).unwrap().status, Some(201));
    });

    verify_deferred_body_pull_and_upload(
        web_addr,
        proxy_addr,
        &relay_base,
        &device.device_id,
        &device.device_token,
        local_101,
        &requested_bodies,
    )
    .await;
    verify_ndjson_share_delta_merge(&hub, relay.addr()).await;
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

    let device = pair_device_sync(&hub, &ca, proxy_addr.port(), "iPad Pro", "ios");
    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        "relay-rules-tok",
        "",
        "",
        Arc::clone(&hub),
        hub.mobile_sync(),
    )
    .unwrap();
    let base = normalize_base(&format!("http://{}", relay.addr())).unwrap();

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
    let device = pair_device_sync(&hub, &ca, proxy_addr.port(), "iPhone 16", "ios");
    let upstream_addr = spawn_plain_echo_upstream("text/plain", b"from-vicanso-upstream").await;

    let mock_path = _dir.0.join("bridge-mock.json");
    std::fs::write(&mock_path, br#"{"bridged":true}"#).unwrap();

    hub.set_allow_hosts("*.vicanso.dev\n-blocked.vicanso.dev")
        .unwrap();
    hub.set_rules(&format!(
        "map-local api.vicanso.dev/mock {}\nheader api.vicanso.dev/mock res set X-Bridge-Rule hit",
        mock_path.display()
    ));
    hub.set_rules_enabled(true);

    let (st, _, _) = raw_http_req(
        proxy_addr,
        b"GET http://api.vicanso.dev/mock HTTP/1.1\r\nHost: api.vicanso.dev\r\nX-Zniff-Bridge-Token: znf_dev_bad\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st, 401);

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
async fn vpn_desktop_bridge_triggers_desktop_breakpoint() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("bridge-break").await;
    let device = pair_device_sync(&hub, &ca, proxy_addr.port(), "iPhone 16", "ios");
    let upstream_addr = spawn_plain_echo_upstream("application/json", br#"{"default":true}"#).await;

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
async fn sync_flows_preserves_historical_timestamps_and_classifies_memory_pressure_notice() {
    let (_dir, ca, hub, proxy_addr) = setup_hub_and_proxy("sync-ts-notice").await;
    let device = pair_device_sync(&hub, &ca, proxy_addr.port(), "iPhone 16e", "ios");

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
