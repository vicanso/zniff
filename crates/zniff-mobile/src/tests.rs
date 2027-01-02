use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{Direction, FlowDraft, Protocol, RuleHit};

use crate::ca_manager::{
    CaStatusKind, build_export_p12_command, build_install_command, import_p12_into_dir,
    load_ca_snapshot, preview_p12_bytes,
};
use crate::host_bridge::{
    BridgeRuleGroup, DesktopBridgeTarget, DiscoveredDesktop, HostBridge, HostCommand, HostEvent,
    MdnsDiscoverPayload, MobileCaptureMode, MobileDnsMode, MockHostBridge, ShareExportHarPayload,
    VpnClearRingPayload, VpnReloadRulesPayload, VpnSetModePayload, VpnStartPayload, decode_base64,
};
use crate::replay::{ReplayDraft, execute_http_direct};
use crate::session_store::MobileSessionStore;
use crate::sync_client::{
    IncrementalFlowPusher, PairingUri, exchange_pair_token, filter_mobile_compatible_rules,
    pull_rules,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zniff-mobile-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn write_sample_ring_flow(
    sink: &RingLogSink,
    host: &str,
    path: &str,
    status: u16,
    req_body: &[u8],
    res_body: &[u8],
) -> u64 {
    let url = format!("https://{host}{path}");
    let id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: "POST".to_string(),
                    host: host.to_string(),
                    path: path.to_string(),
                    url,
                    request_headers: vec![("content-type".into(), "application/json".into())],
                },
                Some("127.0.0.1 (iOS)"),
                SystemTime::now(),
            ),
        )
        .expect("create ring flow");
    let _ = sink.append_body_chunk(
        id,
        Direction::Request,
        req_body.len() as u64,
        req_body,
        65536,
        true,
    );
    sink.append_flow_updated(
        id,
        &RingFlowUpdate {
            response: Some(RingResponseHead {
                status,
                response_at: SystemTime::now(),
                headers: vec![("content-type".into(), "application/json".into())],
                protocol: Some(Protocol::Http2),
            }),
            rule_hits_set: Some((
                "header".to_string(),
                vec![RuleHit {
                    group_name: Some("mobile".to_string()),
                    line_no: 1,
                    verb: "header".to_string(),
                }],
            )),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    )
    .expect("update ring flow");
    let _ = sink.append_body_chunk(
        id,
        Direction::Response,
        res_body.len() as u64,
        res_body,
        65536,
        true,
    );
    id
}

#[test]
fn host_bridge_command_and_event_json_roundtrip() {
    let cmds = vec![
        HostCommand::VpnStart(VpnStartPayload {
            mode: MobileCaptureMode::DesktopBridge,
            ring_dir: "/tmp/ring".into(),
            ca_dir: "/tmp/ca".into(),
            allow_hosts: "*.vicanso.dev".into(),
            rules_text: "api.vicanso.dev status=200".into(),
            bypass_text: "*".into(),
            dns_mode: MobileDnsMode::FakeDns,
            drop_quic_on_fakedns: true,
            bridge: Some(DesktopBridgeTarget {
                endpoint_url: "http://127.0.0.1:8877".into(),
                device_token: "dev-tok".into(),
                desktop_id: "desk-1".into(),
                desktop_name: "Mac Studio".into(),
                proxy_port: 8877,
            }),
        }),
        HostCommand::VpnStop,
        HostCommand::VpnStatus,
        HostCommand::VpnSetMode(VpnSetModePayload {
            mode: MobileCaptureMode::LocalMitm,
            bridge: None,
        }),
        HostCommand::VpnReloadRules(VpnReloadRulesPayload {
            rules_text: "*.vicanso.dev cors".into(),
            groups: vec![BridgeRuleGroup {
                name: "cors".into(),
                enabled: true,
                rules: "*.vicanso.dev cors".into(),
            }],
            bypass_text: "only: api.vicanso.dev".into(),
        }),
        HostCommand::VpnClearRing(VpnClearRingPayload {
            ring_dir: "/tmp/ring".into(),
        }),
        HostCommand::CaInstall(crate::host_bridge::CaInstallPayload {
            ca_name: "zniff CA".into(),
            pem: "PEM".into(),
            cert_der_base64: "REVSUg==".into(),
            sha256_fingerprint: "AA:BB".into(),
            mobileconfig_xml: Some("<plist/>".into()),
        }),
        HostCommand::CaImportP12(crate::host_bridge::CaImportP12Payload {
            password: "secret".into(),
            p12_base64: None,
        }),
        HostCommand::CaExportP12(crate::host_bridge::CaExportP12Payload {
            filename: "zniff-ca.p12".into(),
            p12_base64: "MII=".into(),
        }),
        HostCommand::SyncScanQr,
        HostCommand::SyncMdnsDiscover(MdnsDiscoverPayload { timeout_ms: 1500 }),
        HostCommand::ShareExportHar(ShareExportHarPayload {
            filename: "capture.har".into(),
            har_json: "{}".into(),
        }),
        HostCommand::BillingStatus,
        HostCommand::BillingPurchase(crate::host_bridge::BillingPurchasePayload {
            product_id: "zniff_pro_yearly".into(),
        }),
        HostCommand::BillingRestore,
    ];

    let mock = MockHostBridge::new();
    for cmd in &cmds {
        let json = serde_json::to_value(cmd).expect("serialize command");
        let parsed: HostCommand = serde_json::from_value(json).expect("deserialize command");
        assert_eq!(&parsed, cmd);
        assert!(!cmd.method().is_empty());
        mock.post(cmd.clone());
    }
    assert_eq!(mock.take_commands().len(), cmds.len());

    let ev = HostEvent::MdnsDiscovered {
        peers: vec![DiscoveredDesktop {
            id: "d1".into(),
            name: "DevBook".into(),
            host: "192.168.1.4".into(),
            port: 8877,
            pair_uri: Some("zniff://pair?v=1&hosts=192.168.1.4&port=8877&token=abc".into()),
        }],
    };
    let val = serde_json::to_value(&ev).expect("serialize event");
    let decoded = HostEvent::from_channel("sync.mdns_discovered", &val["payload"])
        .expect("decode from channel");
    assert_eq!(decoded, ev);

    let har_ev = HostEvent::HarImported {
        filename: "capture.har".into(),
        har_json: r#"{"log":{"entries":[]}}"#.into(),
    };
    let har_val = serde_json::to_value(&har_ev).expect("serialize har event");
    let har_decoded = HostEvent::from_channel("share.har_imported", &har_val["payload"])
        .expect("decode har event");
    assert_eq!(har_decoded, har_ev);

    let bill_ev = HostEvent::BillingUpdated {
        channel: "play".into(),
        billing_supported: true,
        active: true,
        product_id: "zniff_pro_lifetime".into(),
        formatted_price_yearly: "$19.99".into(),
        formatted_price_lifetime: "$49.99".into(),
    };
    let bill_val = serde_json::to_value(&bill_ev).expect("serialize billing event");
    let bill_decoded = HostEvent::from_channel("billing.updated", &bill_val["payload"])
        .expect("decode billing event");
    assert_eq!(bill_decoded, bill_ev);
}

#[test]
fn ca_manager_p12_export_preview_import_and_mobileconfig_roundtrip() {
    let dir_a = TempDirGuard::new("ca-a");
    let dir_b = TempDirGuard::new("ca-b");

    let snap_a = load_ca_snapshot(&dir_a.0);
    assert!(snap_a.loaded);
    assert!(!snap_a.fingerprint_sha256.is_empty());

    let install_cmd = build_install_command(&dir_a.0, Lang::En).expect("install payload");
    match install_cmd {
        HostCommand::CaInstall(payload) => {
            assert_eq!(payload.sha256_fingerprint, snap_a.fingerprint_sha256);
            assert!(
                payload
                    .mobileconfig_xml
                    .as_deref()
                    .unwrap_or("")
                    .contains("zniff")
            );
        }
        other => panic!("unexpected command {other:?}"),
    }

    assert!(build_export_p12_command(&dir_a.0, "12").is_err());
    let export_cmd = build_export_p12_command(&dir_a.0, "pass1234").expect("export p12");
    let p12_bytes = match export_cmd {
        HostCommand::CaExportP12(payload) => decode_base64(&payload.p12_base64).expect("b64"),
        other => panic!("unexpected command {other:?}"),
    };

    let preview = preview_p12_bytes(&p12_bytes, "pass1234").expect("preview p12");
    assert_eq!(preview.sha256_fingerprint, snap_a.fingerprint_sha256);

    let snap_b = import_p12_into_dir(&dir_b.0, &p12_bytes, "pass1234").expect("import p12");
    assert_eq!(snap_b.fingerprint_sha256, snap_a.fingerprint_sha256);
    assert_ne!(snap_b.trust_status, CaStatusKind::Trusted);
}

#[test]
fn ring_log_tailer_recovers_filters_exports_har_and_respects_clear_floor() {
    let dir = TempDirGuard::new("ring");
    let cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(cfg.clone()).expect("open ring sink");

    let id1 = write_sample_ring_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/users",
        200,
        br#"{"user":"alice"}"#,
        br#"{"ok":true,"items":[1,2]}"#,
    );
    let id2 = write_sample_ring_flow(
        &sink,
        "auth.vicanso.dev",
        "/v1/login",
        502,
        b"bad",
        b"gateway error",
    );

    // Reopening from cold start recovers both un-cleared flows automatically.
    let mut store = MobileSessionStore::open(&cfg.dir);
    let all = store.matching_rows("");
    assert_eq!(all.len(), 2);

    let errs = store.matching_rows("status:5xx");
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].id, id2);
    assert_eq!(errs[0].host, "auth.vicanso.dev");

    let body_match = store.matching_rows("body:alice");
    assert_eq!(body_match.len(), 1);
    assert_eq!(body_match[0].id, id1);

    let curl = store.curl_command(id1).expect("curl");
    assert!(curl.contains("api.vicanso.dev"));
    let har_json = store.export_har("host:api.vicanso.dev");
    assert!(har_json.contains("api.vicanso.dev"));
    assert!(!har_json.contains("auth.vicanso.dev"));

    // Clear resets active flows and sets floor against old epoch items.
    store.clear();
    assert!(store.matching_rows("").is_empty());
    let poll = store.poll();
    assert_eq!(poll.total_flows, 0);

    // A brand-new ring entry in the same session still tails incrementally after floor.
    let id3 = write_sample_ring_flow(&sink, "cdn.vicanso.dev", "/app.js", 200, b"", b"ok");
    let poll2 = store.poll();
    assert_eq!(poll2.total_flows, 1);
    assert_eq!(store.matching_rows("")[0].id, id3);
}

#[test]
fn pairing_uri_and_mobile_rule_compatibility_filtering() {
    let uri = PairingUri::parse(
        "zniff://pair?v=1&hosts=192.168.1.5,%3A%3A1&port=8877&proxy_port=8880&id=mac1&name=My%20Mac&token=tok_xyz&fp=ABCD",
    )
    .expect("parse uri");
    assert_eq!(uri.hosts, vec!["192.168.1.5", "::1"]);
    assert_eq!(uri.control_port, 8877);
    assert_eq!(uri.proxy_port, 8880);
    assert_eq!(uri.desktop_name, "My Mac");
    assert_eq!(
        uri.candidate_base_urls(),
        vec!["http://192.168.1.5:8877", "http://[::1]:8877"]
    );
    assert!(PairingUri::parse("https://bad").is_err());
    assert!(PairingUri::parse("zniff://pair?v=1&port=8877").is_err());

    let desktop_rules = "\
map-local api.vicanso.dev /Users/dev/mock.json
cors *.vicanso.dev
break auth.vicanso.dev
header api.vicanso.dev res set X-Test 1
webhook pay.vicanso.dev http://127.0.0.1:9000/hook";
    let (kept, skipped) = filter_mobile_compatible_rules(desktop_rules);
    assert!(kept.contains("cors *.vicanso.dev"));
    assert!(kept.contains("header api.vicanso.dev res set X-Test 1"));
    assert!(!kept.contains("map-local"));
    assert!(!kept.contains("127.0.0.1:9000"));
    assert_eq!(skipped.len(), 3);
}

#[test]
fn sync_pair_push_pull_and_direct_replay_against_local_loopback() {
    let dir = TempDirGuard::new("sync-replay");
    let cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(cfg.clone()).expect("sink");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/items", 200, b"req", b"res");
    let store = MobileSessionStore::open(&cfg.dir);
    let flows = store.all_flows();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt");

    rt.block_on(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut sock, _) = listener.accept().await.expect("accept");
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp = if req.starts_with("POST /api/pair/exchange") {
                    r#"{"device_id":"ios-1","device_token":"dtok-99","desktop_id":"d1","desktop_name":"Mac","proxy_port":8877}"#
                } else if req.starts_with("POST /sync/flows") {
                    assert!(req.contains("Authorization: Bearer dtok-99"));
                    assert!(req.contains("api.vicanso.dev"));
                    r#"{"accepted":1}"#
                } else if req.starts_with("GET /sync/rules") {
                    r#"{"rules_text":"map-local api.vicanso.dev /tmp/a.json\ncors api.vicanso.dev","groups":[]}"#
                } else {
                    assert!(req.starts_with("POST /replay-echo"));
                    r#"{"echoed":true}"#
                };
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp.len(),
                    resp
                );
                sock.write_all(wire.as_bytes()).await.expect("write");
            }
        });

        let uri = PairingUri::parse(&format!(
            "zniff://pair?v=1&hosts=127.0.0.1&port={port}&token=one-time"
        ))
        .expect("uri");
        let paired = exchange_pair_token(&uri, "iPhone Test", "ios")
            .await
            .expect("exchange");
        assert_eq!(paired.device_token, "dtok-99");

        let mut pusher = IncrementalFlowPusher::default();
        assert_eq!(
            pusher.push_pending(&paired, &flows, "iPhone").await.expect("push 1"),
            1
        );
        // Same rev is not re-sent incrementally.
        assert_eq!(
            pusher.push_pending(&paired, &flows, "iPhone").await.expect("push 2"),
            0
        );

        let rules_doc = pull_rules(&paired).await.expect("pull rules");
        assert!(rules_doc.rules.contains("cors api.vicanso.dev"));
        assert_eq!(rules_doc.skipped_rules.len(), 1);

        let mut draft = ReplayDraft::from_flow(&flows[0]);
        draft.url = format!("http://127.0.0.1:{port}/replay-echo");
        let outcome = execute_http_direct(
            &draft.method,
            &draft.url,
            &draft.parsed_headers(),
            draft.body_text.as_bytes(),
            Duration::from_secs(3),
        )
        .await
        .expect("replay ok");
        assert_eq!(outcome.status, 200);
        assert!(outcome.body_preview().contains("echoed"));

        server.await.expect("server join");
    });
}

#[test]
fn preview_workspace_seeds_demo_flows_and_handles_bridge_commands() {
    let dir = TempDirGuard::new("preview-seed");
    let (ring_dir, ca_dir) = crate::preview::seed_preview_workspace(&dir.0, true);
    assert!(ca_dir.join("ca.crt").exists());

    let store = MobileSessionStore::open(&ring_dir);
    let rows = store.matching_rows("");
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().any(|r| r.host == "api.vicanso.dev"));
    assert!(rows.iter().any(|r| r.host == "llm.vicanso.dev"));

    let bridge = crate::preview::PreviewHostBridge::new();
    bridge.post(HostCommand::VpnStart(VpnStartPayload {
        mode: MobileCaptureMode::LocalMitm,
        ring_dir: ring_dir.to_string_lossy().into_owned(),
        ca_dir: ca_dir.to_string_lossy().into_owned(),
        allow_hosts: String::new(),
        rules_text: String::new(),
        bypass_text: String::new(),
        dns_mode: MobileDnsMode::FakeDns,
        drop_quic_on_fakedns: true,
        bridge: None,
    }));
    bridge.post(HostCommand::SyncMdnsDiscover(MdnsDiscoverPayload {
        timeout_ms: 1000,
    }));
    bridge.post(HostCommand::VpnStop);

    let events = bridge.drain_events();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[0],
        HostEvent::VpnStateChanged { active: true, .. }
    ));
    assert!(matches!(
        &events[1],
        HostEvent::MdnsDiscovered { peers } if peers.len() == 1
    ));
    assert!(matches!(
        &events[2],
        HostEvent::VpnStateChanged { active: false, .. }
    ));
}

#[test]
fn dedup_discovered_peers_collapses_mdns_duplicate_ids_and_prefers_hotspot_ip() {
    let peers = vec![
        DiscoveredDesktop {
            id: "TreeXies-MacBook-Pro".into(),
            name: "TreeXies-MacBook-Pro".into(),
            host: "172.20.10.2".into(),
            port: 8877,
            pair_uri: None,
        },
        DiscoveredDesktop {
            id: "de914c49-uuid".into(),
            name: "TreeXies-MacBook-Pro".into(),
            host: "192.168.64.1".into(),
            port: 8877,
            pair_uri: None,
        },
        DiscoveredDesktop {
            id: "de914c49-uuid".into(),
            name: "TreeXies-MacBook-Pro".into(),
            host: "172.20.10.2".into(),
            port: 8877,
            pair_uri: None,
        },
        DiscoveredDesktop {
            id: "de914c49-uuid".into(),
            name: "TreeXies-MacBook-Pro".into(),
            host: "198.18.0.1".into(),
            port: 8877,
            pair_uri: None,
        },
    ];
    let deduped = crate::sync_client::dedup_discovered_peers(peers);
    assert_eq!(deduped.len(), 1);
    assert_eq!(deduped[0].id, "de914c49-uuid");
    assert_eq!(deduped[0].host, "172.20.10.2");
}
