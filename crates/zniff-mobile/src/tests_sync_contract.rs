use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::host_bridge::BridgeRuleGroup;
use crate::sync_client::{
    PairExchangeResponse, PairingUri, SyncRulesDocument, exchange_pair_token, pull_rules,
    push_rules,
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
