use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::host_bridge::{BridgeRuleGroup, DiscoveredDesktop, MobileCaptureMode};
use crate::mobile_prefs::{MobilePrefs, load_mobile_prefs, save_mobile_prefs};
use crate::sync_client::{
    INLINE_SYNC_BODY_CAP, IncrementalFlowPusher, PairExchangeResponse, PairedDesktop, PairingUri,
    SyncFlowPushItem, SyncRulesDocument, exchange_pair_code_with_peer, exchange_pair_token,
    localize_sync_error, normalize_six_digit_code, pull_rules, pull_rules_smart, push_rules,
};

#[test]
fn parses_step3a_desktop_pairing_uri_with_ips_ctrl_port_and_bridge_target() {
    // Exact Step 3A URI format emitted by `app/src/mobile_sync.rs::PairingPayload::to_uri()`.
    let raw = "zniff://pair?v=1&id=desk-uuid-1&name=MacBook%20Pro&ips=192.168.1.42,10.0.0.8&port=8877&ctrl=8080&token=pair-123&fp=SHA256FP&exp=1999999999";
    let uri = PairingUri::parse(raw).expect("parse desktop URI");

    assert_eq!(uri.version, 1);
    assert_eq!(uri.desktop_id, "desk-uuid-1");
    assert_eq!(uri.desktop_name, "MacBook Pro");
    assert_eq!(uri.hosts, vec!["192.168.1.42", "10.0.0.8"]);
    assert_eq!(uri.proxy_port, 8877);
    assert_eq!(uri.control_port, 8080);
    assert_eq!(uri.pair_token, "pair-123");
    assert_eq!(uri.ca_fingerprint, "SHA256FP");
    assert_eq!(uri.expires_at, Some(1_999_999_999));
    assert_eq!(
        uri.candidate_base_urls(),
        vec!["http://192.168.1.42:8080", "http://10.0.0.8:8080"]
    );
}

#[test]
fn step3a_pair_exchange_sync_rules_and_bridge_port_separation_roundtrip() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt");

    rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let ctrl_port = listener.local_addr().expect("addr").port();
        let proxy_port = 8877_u16;

        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp = if req.starts_with("POST /api/pair/exchange") {
                    format!(
                        r#"{{"ok":true,"device_id":"dev-1","device_name":"iPhone 16","device_label":"iPhone 16 · 协同","device_token":"dtok-step3a","instance_id":"inst-mac-1","desktop_name":"Studio Mac","proxy_port":{proxy_port},"sync_port":{ctrl_port},"control_port":{ctrl_port},"ca_fingerprint":"AA:BB:CC"}}"#
                    )
                } else if req.starts_with("GET /sync/rules") {
                    r#"{"ok":true,"rules_revision":4,"rules_enabled":true,"bypass_hosts":"","rules":"cors api.vicanso.dev\nmap-local api.vicanso.dev /tmp/x.json","rule_groups":[{"name":"Mobile","enabled":true,"rules":"header api.vicanso.dev res set X-Env qa"}],"presets":[],"skipped_rules":[{"scope":"workspace","group":null,"line":2,"verb":"map-local","reason":"host filesystem","raw":"map-local api.vicanso.dev /tmp/x.json"}]}"#.to_string()
                } else {
                    assert!(req.starts_with("PUT /sync/rules"));
                    let body_part = req.split("\r\n\r\n").nth(1).unwrap_or("");
                    let parsed_req: serde_json::Value =
                        serde_json::from_str(body_part).expect("valid PUT /sync/rules JSON");
                    assert_eq!(parsed_req["rules"], "cors *.vicanso.dev");
                    assert_eq!(parsed_req["rule_groups"][0]["name"], "qa");
                    r#"{"ok":true,"rules_revision":5,"rules_enabled":true,"rules":"cors *.vicanso.dev","rule_groups_count":1,"presets_count":0,"skipped_rules":[]}"#.to_string()
                };
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp.len(),
                    resp
                );
                sock.write_all(wire.as_bytes()).await.expect("write");
            }
        });

        let raw_uri = format!(
            "zniff://pair?v=1&id=inst-mac-1&name=Studio%20Mac&ips=127.0.0.1&port={proxy_port}&ctrl={ctrl_port}&token=tok-step3a&fp=AA%3ABB%3ACC&exp=1999999999"
        );
        let uri = PairingUri::parse(&raw_uri).expect("parse step3a uri");
        assert_eq!(uri.control_port, ctrl_port);
        assert_eq!(uri.proxy_port, proxy_port);

        let paired = exchange_pair_token(&uri, "iPhone 16", "ios")
            .await
            .expect("exchange");
        assert_eq!(paired.desktop_id, "inst-mac-1");
        assert_eq!(paired.control_port, ctrl_port);
        assert_eq!(paired.proxy_port, proxy_port);
        assert_eq!(paired.base_url, format!("http://127.0.0.1:{ctrl_port}"));
        // Desktop Bridge MUST target `proxy_port` (8877), NOT `control_port` (`ctrl_port`).
        assert_eq!(
            paired.to_bridge_target().endpoint_url,
            format!("http://127.0.0.1:{proxy_port}")
        );

        let exported = pull_rules(&paired).await.expect("GET /sync/rules");
        assert_eq!(exported.rules_revision, 4);
        assert!(exported.rules.contains("cors api.vicanso.dev"));
        assert!(!exported.rules.contains("map-local"));
        assert_eq!(exported.rule_groups.len(), 1);
        assert_eq!(exported.rule_groups[0].name, "Mobile");
        assert!(!exported.skipped_rules.is_empty());
        assert_eq!(exported.skipped_rules[0].line, 2);
        assert_eq!(exported.skipped_rules[0].verb, "map-local");

        let pushed = push_rules(
            &paired,
            "cors *.vicanso.dev",
            &[BridgeRuleGroup {
                name: "qa".into(),
                enabled: true,
                rules: "cors *.vicanso.dev".into(),
            }],
        )
        .await
        .expect("PUT /sync/rules");
        assert!(pushed.ok);
        assert_eq!(pushed.rules_revision, 5);

        server.await.expect("server join");
    });

    // Direct deserialization guard for exact Desktop Step 3A payloads.
    let ex: PairExchangeResponse = serde_json::from_str(
        r#"{"ok":true,"device_id":"d","device_name":"iPhone","device_label":"iPhone","device_token":"tok","instance_id":"inst-1","desktop_name":"Mac","proxy_port":8877,"sync_port":8080,"control_port":8080,"ca_fingerprint":"FP"}"#,
    )
    .expect("PairExchangeResponse");
    assert_eq!(ex.desktop_id, "inst-1");
    assert_eq!(ex.control_port, Some(8080));

    let doc: SyncRulesDocument = serde_json::from_str(
        r#"{"ok":true,"rules_revision":2,"rules_enabled":true,"bypass_hosts":"*.local","rules":"cors api.vicanso.dev","rule_groups":[],"presets":[],"skipped_rules":[{"scope":"group","group":"G1","line":3,"verb":"webhook","reason":"loopback","raw":"webhook api.vicanso.dev http://127.0.0.1:9000"}]}"#,
    )
    .expect("SyncRulesExport");
    assert_eq!(doc.rules, "cors api.vicanso.dev");
    assert_eq!(doc.skipped_rules[0].scope, "group");
    assert_eq!(doc.skipped_rules[0].group.as_deref(), Some("G1"));
    assert_eq!(doc.skipped_rules[0].line, 3);
}

#[test]
fn happy_eyeballs_bypasses_blackhole_host_fast_and_sends_single_pair_token() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            accepts_srv.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("POST /api/pair/exchange HTTP/1.1"));
            assert!(req.contains("tok-single-use"));

            let body = format!(
                r#"{{"ok":true,"device_id":"dev-he","device_name":"iPhone Air","device_label":"iPhone Air","device_token":"tok-dev-he","instance_id":"desk-he","desktop_name":"MacBook","proxy_port":8877,"sync_port":{port},"control_port":{port},"ca_fingerprint":"DEADBEAF","candidate_hosts":["127.0.0.2","127.0.0.1"]}}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            let _ = sock.shutdown().await;
        });

        let raw = format!(
            "zniff://pair?v=1&hosts=127.0.0.2,127.0.0.1&port=8877&ctrl={port}&id=desk-he&name=MacBook&token=tok-single-use&fp=DEADBEAF"
        );
        let uri = PairingUri::parse(&raw).expect("parse pair URI");
        let started = Instant::now();
        let paired = exchange_pair_token(&uri, "iPhone Air", "ios")
            .await
            .expect("Happy Eyeballs pairing should bypass unreachable loopback host");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(800),
            "expected <800ms Happy Eyeballs bypass, got {elapsed:?}"
        );
        assert_eq!(accepts.load(Ordering::SeqCst), 1);
        assert_eq!(paired.host, "127.0.0.1");
        assert_eq!(paired.base_url, format!("http://127.0.0.1:{port}"));
        assert_eq!(
            paired.candidate_hosts,
            vec!["127.0.0.1".to_string(), "127.0.0.2".to_string()]
        );

        server.await.expect("server join");
    });
}

#[test]
fn pull_rules_smart_failover_updates_active_host_and_prefs_persist_roundtrip() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /sync/rules HTTP/1.1"));
            assert!(req.contains("Authorization: Bearer dev-tok-failover"));

            let body = r#"{"ok":true,"rules_revision":7,"rules_enabled":true,"bypass_hosts":"","rules":"https://api.vicanso.dev -> block","rule_groups":[],"presets":[],"skipped_rules":[]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            let _ = sock.shutdown().await;
        });

        let paired = PairedDesktop {
            desktop_id: "desk-fo".into(),
            desktop_name: "MacBook Pro".into(),
            host: "127.0.0.2".into(),
            control_port: port,
            base_url: format!("http://127.0.0.2:{port}"),
            proxy_port: 8877,
            device_id: "dev-fo".into(),
            device_token: "dev-tok-failover".into(),
            ca_fingerprint: "FP".into(),
            mode: MobileCaptureMode::DesktopBridge,
            candidate_hosts: vec!["127.0.0.2".into(), "127.0.0.1".into()],
        };

        let started = Instant::now();
        let (doc, promoted) = pull_rules_smart(&paired)
            .await
            .expect("pull_rules_smart failover should succeed via 127.0.0.1");
        assert!(started.elapsed() < Duration::from_millis(800));
        assert!(doc.rules.contains("api.vicanso.dev"));

        let updated = promoted.expect("promoted host expected when failing over");
        assert_eq!(updated.host, "127.0.0.1");
        assert_eq!(updated.base_url, format!("http://127.0.0.1:{port}"));
        assert_eq!(updated.mode, MobileCaptureMode::DesktopBridge);

        let dir = std::env::temp_dir().join(format!(
            "zniff-mobile-paired-prefs-{}-{}",
            std::process::id(),
            port
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let prefs = MobilePrefs {
            paired: Some(updated),
            ..Default::default()
        };
        save_mobile_prefs(&dir, &prefs).expect("save paired mobile prefs");
        let reloaded = load_mobile_prefs(&dir);
        let loaded = reloaded.paired.expect("paired desktop restored from prefs");
        assert_eq!(loaded.host, "127.0.0.1");
        assert_eq!(loaded.base_url, format!("http://127.0.0.1:{port}"));
        assert_eq!(
            loaded.candidate_hosts,
            vec!["127.0.0.1".to_string(), "127.0.0.2".to_string()]
        );
        // Persisted capture mode normalizes back to LocalMitm on fresh launch.
        assert_eq!(loaded.mode, MobileCaptureMode::LocalMitm);
        let _ = std::fs::remove_dir_all(&dir);

        server.await.expect("server join");
    });
}

#[test]
fn sync_flow_push_item_includes_timestamps_headers_inline_and_deferred_bodies() {
    use std::time::UNIX_EPOCH;
    use zniff_core::session::{ConnInfo, FlowDraft, Protocol, Session, base64_encode};

    let mut session = Session::default();
    let started_ms = 1_700_000_123_456_u64;
    let started = UNIX_EPOCH + Duration::from_millis(started_ms);
    let response_at = started + Duration::from_millis(42);
    let finished_at = started + Duration::from_millis(128);

    let id_small = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/items".into(),
        url: "https://api.vicanso.dev/v1/items".into(),
        request_headers: vec![("content-type".into(), "application/json".into())],
    });
    session.set_started(id_small, started);
    session.replace_request(
        id_small,
        vec![("content-type".into(), "application/json".into())],
        b"{\"q\":1}".to_vec(),
    );
    session.set_response(
        id_small,
        201,
        vec![("content-type".into(), "application/json".into())],
        None,
    );
    session.replace_response(
        id_small,
        201,
        vec![("content-type".into(), "application/json".into())],
        b"{\"created\":true}".to_vec(),
    );
    session.set_conn_info(
        id_small,
        ConnInfo {
            dns_ms: Some(4),
            tcp_ms: Some(9),
            tls_ms: Some(15),
            reused: false,
            server_addr: "198.51.100.10:443".into(),
            tls_version: "TLSv1.3".into(),
            ..Default::default()
        },
    );
    session.restore_imported(
        id_small,
        Some(response_at),
        Some(finished_at),
        Some(64),
        Some(128),
    );

    let flow_small = session.get(id_small).expect("small flow");
    let item_small = SyncFlowPushItem::from_flow(flow_small, "iPhone");
    assert_eq!(item_small.started_ms, Some(started_ms));
    assert_eq!(item_small.response_ms, Some(started_ms + 42));
    assert_eq!(item_small.finished_ms, Some(started_ms + 128));
    assert_eq!(item_small.finished, Some(true));
    assert_eq!(
        item_small.request_body_b64.as_deref(),
        Some(base64_encode(b"{\"q\":1}").as_str())
    );
    assert_eq!(
        item_small.response_body_b64.as_deref(),
        Some(base64_encode(b"{\"created\":true}").as_str())
    );
    assert!(!item_small.request_body_deferred);
    assert!(!item_small.response_body_deferred);
    assert_eq!(item_small.request_headers.len(), 1);
    assert_eq!(item_small.response_headers.len(), 1);
    assert_eq!(
        item_small.conn_info.as_ref().and_then(|ci| ci.tls_ms),
        Some(15)
    );

    let id_large = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "cdn.vicanso.dev".into(),
        path: "/blob.bin".into(),
        url: "https://cdn.vicanso.dev/blob.bin".into(),
        request_headers: vec![],
    });
    let oversized = vec![b'x'; INLINE_SYNC_BODY_CAP + 1];
    session.replace_response(id_large, 200, vec![], oversized);
    let flow_large = session.get(id_large).expect("large flow");
    let item_large = SyncFlowPushItem::from_flow(flow_large, "iPhone");
    assert!(item_large.response_body_b64.is_none());
    assert!(item_large.response_body_deferred);
}

#[test]
fn incremental_flow_pusher_seed_baseline_skips_history_for_auto_push_only() {
    use zniff_core::session::{FlowDraft, Protocol, Session};

    let mut session = Session::default();
    let id_old = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "old.vicanso.dev".into(),
        path: "/".into(),
        url: "https://old.vicanso.dev/".into(),
        request_headers: vec![],
    });
    let mut pusher = IncrementalFlowPusher::default();
    let initial = session.flows();
    pusher.seed_baseline(&initial);

    // Auto-push skips historical baseline flows, while manual Push Flows can still push them.
    assert!(pusher.pending_auto_batch(&initial, "iPhone").is_empty());
    assert_eq!(pusher.pending_batch(&initial, "iPhone").len(), 1);

    // Updating the historical flow or capturing a new flow makes it eligible for auto-push.
    session.set_response(id_old, 200, vec![], None);
    let id_new = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/live".into(),
        url: "https://api.vicanso.dev/live".into(),
        request_headers: vec![],
    });
    let updated = session.flows();
    let auto_batch = pusher.pending_auto_batch(&updated, "iPhone");
    assert_eq!(auto_batch.len(), 2);
    assert!(auto_batch.iter().any(|(id, _, _)| *id == id_old));
    assert!(auto_batch.iter().any(|(id, _, _)| *id == id_new));
}

#[test]
fn exchange_pair_code_with_peer_roundtrips_and_localizes_lockout() {
    use zniff_core::i18n::Lang;

    assert_eq!(
        normalize_six_digit_code("123 456").as_deref(),
        Some("123456")
    );
    assert_eq!(
        normalize_six_digit_code("123-456").as_deref(),
        Some("123456")
    );
    assert_eq!(normalize_six_digit_code("12a456"), None);
    assert_eq!(
        localize_sync_error("pin locked", Lang::Zh),
        "尝试次数过多，请先在桌面端刷新配对码"
    );

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt");
    rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let captured_req = Arc::new(std::sync::Mutex::new(String::new()));
        let req_copy = Arc::clone(&captured_req);
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut buf = [0_u8; 4096];
                let n = sock.read(&mut buf).await.expect("read");
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                if attempt == 0 {
                    *req_copy.lock().expect("lock") = raw;
                    let body = serde_json::to_string(&PairExchangeResponse {
                        ok: true,
                        device_id: "dev-pin-1".into(),
                        device_name: "iPhone 16e".into(),
                        device_label: "iPhone 16e".into(),
                        device_token: "znf_dev_pin_tok".into(),
                        desktop_id: "desk-pin-1".into(),
                        desktop_name: "MacBook Pro".into(),
                        proxy_port: Some(port),
                        sync_port: Some(port),
                        control_port: Some(port),
                        ca_fingerprint: "FP123".into(),
                        candidate_hosts: vec!["127.0.0.1".into()],
                    })
                    .unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                } else {
                    let body = r#"{"ok":false,"error":"too many failed pair_code attempts; refresh pairing code","code":"invalid"}"#;
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                }
                let _ = sock.shutdown().await;
            }
        });

        let peer = DiscoveredDesktop {
            id: "desk-pin-1".into(),
            name: "MacBook Pro".into(),
            host: "127.0.0.1".into(),
            port,
            pair_uri: None,
        };
        let paired = exchange_pair_code_with_peer(&peer, "123 456", "iPhone 16e", "ios")
            .await
            .expect("pin exchange ok");
        assert_eq!(paired.device_token, "znf_dev_pin_tok");
        assert_eq!(paired.desktop_id, "desk-pin-1");
        assert!(
            captured_req
                .lock()
                .expect("lock")
                .contains("\"pair_code\":\"123456\"")
        );

        let err = exchange_pair_code_with_peer(&peer, "000000", "iPhone 16e", "ios")
            .await
            .expect_err("locked attempt should fail");
        assert_eq!(err, "pin locked");
        server.await.expect("server join");
    });
}
