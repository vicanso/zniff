use std::time::Duration;

use super::*;

fn draft(host: &str) -> FlowDraft {
    FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: host.into(),
        path: "/".into(),
        url: format!("http://{host}/"),
        request_headers: vec![("Host".into(), host.into())],
    }
}

#[test]
fn filtered_stats_aggregates_status_bytes_and_latency() {
    let mut session = Session::default();
    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.test".into(),
        path: "/users".into(),
        url: "https://api.test/users".into(),
        request_headers: Vec::new(),
    });
    session.set_response(f1, 200, Vec::new(), None);
    session.append_body(f1, Direction::Request, b"1234");
    session.append_body(f1, Direction::Response, b"123456");
    session.add_transfer(f1, Direction::Request, 100);
    session.add_transfer(f1, Direction::Response, 300);
    session.mark_finished(f1);
    if let Some(flow) = session.get_mut_touch(f1) {
        flow.finished_at = Some(flow.started + Duration::from_millis(120));
    }

    let f2 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.test".into(),
        path: "/slow-checkout".into(),
        url: "https://api.test/slow-checkout".into(),
        request_headers: Vec::new(),
    });
    session.set_response(f2, 502, Vec::new(), None);
    session.add_transfer(f2, Direction::Request, 200);
    session.add_transfer(f2, Direction::Response, 400);
    session.mark_finished(f2);
    if let Some(flow) = session.get_mut_touch(f2) {
        flow.finished_at = Some(flow.started + Duration::from_millis(480));
    }

    let f3 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "cdn.test".into(),
        path: "/asset.js".into(),
        url: "https://cdn.test/asset.js".into(),
        request_headers: Vec::new(),
    });
    session.set_error(f3, "connection reset");
    if let Some(flow) = session.get_mut_touch(f3) {
        flow.finished_at = Some(flow.started + Duration::from_millis(300));
    }

    let f4 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.test".into(),
        path: "/pending".into(),
        url: "https://api.test/pending".into(),
        request_headers: Vec::new(),
    });
    let _ = f4;

    let all = session.filtered_stats("");
    assert_eq!(all.total_count, 4);
    assert_eq!(all.s2xx, 1);
    assert_eq!(all.s3xx, 0);
    assert_eq!(all.s4xx, 0);
    assert_eq!(all.s5xx, 1);
    assert_eq!(all.failed, 1);
    assert_eq!(all.pending, 1);
    assert_eq!(all.total_req_bytes, 300);
    assert_eq!(all.total_res_bytes, 700);
    assert_eq!(all.total_bytes, 1000);
    assert_eq!(all.avg_elapsed_ms, Some(300));
    assert_eq!(
        all.max_elapsed,
        Some((f2, 480, "api.test/slow-checkout".to_string()))
    );

    let filtered = session.filtered_stats("host:api.test 2xx");
    assert_eq!(filtered.total_count, 1);
    assert_eq!(filtered.s2xx, 1);
    assert_eq!(filtered.total_bytes, 400);
    assert_eq!(filtered.avg_elapsed_ms, Some(120));
    assert_eq!(
        filtered.max_elapsed,
        Some((f1, 120, "api.test/users".to_string()))
    );
}

#[test]
fn facets_aggregate_domains_and_apps_sorted_by_count() {
    let mut session = Session::default();
    let f1 = session.open(draft("api.example.com"));
    session.set_client_ip(f1, "127.0.0.1 (curl)");
    session.replace_response(f1, 200, Vec::new(), Vec::new());

    let f2 = session.open(draft("api.example.com"));
    session.set_client_ip(f2, "127.0.0.1 (Google Chrome)");
    session.replace_response(f2, 502, Vec::new(), Vec::new());

    let f3 = session.open(draft("cdn.example.com"));
    session.set_client_ip(f3, "127.0.0.1 (Google Chrome)");
    session.replace_response(f3, 200, Vec::new(), Vec::new());

    let facets = session.facets();
    assert_eq!(
        facets.domains,
        vec![
            FacetEntry {
                label: "api.example.com".into(),
                token: "api.example.com".into(),
                kind: FacetKind::Domain,
                count: 2,
                error_count: 1,
            },
            FacetEntry {
                label: "cdn.example.com".into(),
                token: "cdn.example.com".into(),
                kind: FacetKind::Domain,
                count: 1,
                error_count: 0,
            },
        ]
    );
    assert_eq!(
        facets.apps,
        vec![
            FacetEntry {
                label: "Google Chrome".into(),
                token: "Google_Chrome".into(),
                kind: FacetKind::App,
                count: 2,
                error_count: 1,
            },
            FacetEntry {
                label: "curl".into(),
                token: "curl".into(),
                kind: FacetKind::App,
                count: 1,
                error_count: 0,
            },
        ]
    );
    assert_eq!(session.ids_matching("app:Google_Chrome"), vec![f2, f3]);
    assert_eq!(session.ids_matching("app:curl"), vec![f1]);

    let filtered_facets = session.facets_matching("host:api.example.com");
    assert_eq!(filtered_facets.domains.len(), 1);
    assert_eq!(filtered_facets.domains[0].token, "api.example.com");
    assert_eq!(filtered_facets.domains[0].count, 2);
}

#[test]
fn client_facets_collapse_helpers_avoid_cfnetwork_false_positives_and_annotate_lan_os() {
    assert!(!is_mobile_user_agent(
        "ShopMac/1.0 CFNetwork/1568 Darwin/24.1.0"
    ));
    assert!(is_mobile_user_agent(
        "App/1.0 (iPhone; iOS 18.1) CFNetwork/1568"
    ));
    assert_eq!(
        classify_client_facet_kind(
            "127.0.0.1",
            &[("User-Agent".into(), "ShopApp/1.0 (iPhone; iOS 18.1)".into())]
        ),
        FacetKind::Desktop
    );

    let mut session = Session::default();
    let a = session.open(draft("api.test"));
    session.set_client_ip(a, "127.0.0.1 (Google Chrome Helper (Renderer))");
    session.replace_response(a, 200, Vec::new(), Vec::new());

    let b = session.open(draft("api.test"));
    session.set_client_ip(b, "127.0.0.1 (Google Chrome Helper)");
    session.replace_response(b, 500, Vec::new(), Vec::new());

    let mut mobile_draft = draft("api.test");
    mobile_draft.request_headers = vec![(
        "User-Agent".into(),
        "Shop/2.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)".into(),
    )];
    let c = session.open(mobile_draft);
    session.set_client_ip(c, "10.49.83.239");
    session.replace_response(c, 200, Vec::new(), Vec::new());

    let facets = session.facets();
    assert_eq!(facets.apps.len(), 2);
    assert_eq!(facets.apps[0].label, "Google Chrome");
    assert_eq!(facets.apps[0].token, "Google_Chrome");
    assert_eq!(facets.apps[0].count, 2);
    assert_eq!(facets.apps[0].error_count, 1);
    assert_eq!(facets.apps[1].label, "10.49.83.239 · iOS");
    assert_eq!(facets.apps[1].token, "10.49.83.239");
    assert_eq!(facets.apps[1].kind, FacetKind::Mobile);
    assert_eq!(
        strip_subprocess_suffix("Google Chrome Helper (Aperitif)"),
        "Google Chrome"
    );

    assert_eq!(
        format_client_label(&relay_label("deadbeef1234"), crate::i18n::Lang::En),
        "Relay deadbeef"
    );

    // Repeated unknown UA skips re-scanning while a later distinct mobile/OS UA still upgrades.
    let mut upgrade_session = Session::default();
    for _ in 0..4 {
        let mut f = draft("api.vicanso.dev");
        f.request_headers = vec![("User-Agent".into(), "zniff-bench/1.0".into())];
        let fid = upgrade_session.open(f);
        upgrade_session.set_client_ip(fid, "192.168.1.42");
    }
    let mut mob = draft("api.vicanso.dev");
    mob.request_headers = vec![("User-Agent".into(), "App/1.0 (Android 15)".into())];
    let mob_id = upgrade_session.open(mob);
    upgrade_session.set_client_ip(mob_id, "192.168.1.42");
    let upgraded = upgrade_session.facets();
    assert_eq!(upgraded.apps.len(), 1);
    assert_eq!(upgraded.apps[0].kind, FacetKind::Mobile);
    assert_eq!(upgraded.apps[0].label, "192.168.1.42 · Android");
    assert_eq!(upgraded.apps[0].count, 5);
}

#[test]
fn tunnel_passthrough_stats_facets_caps_and_method_filters() {
    let mut s = Session::default();
    let tcp = s.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "TCP".into(),
        host: "tcp.vicanso.dev".into(),
        path: "tcp.vicanso.dev:9000".into(),
        url: "tcp://tcp.vicanso.dev:9000".into(),
        request_headers: vec![],
    });
    assert!(s.append_body_capped(
        tcp,
        Direction::Request,
        &vec![b'a'; TUNNEL_SAMPLE_CAP + 512],
        TUNNEL_SAMPLE_CAP,
    ));
    assert!(s.append_body_capped(
        tcp,
        Direction::Response,
        &vec![b'b'; TUNNEL_SAMPLE_CAP + 128],
        TUNNEL_SAMPLE_CAP,
    ));
    s.add_transfer(tcp, Direction::Request, (TUNNEL_SAMPLE_CAP + 512) as u64);
    s.add_transfer(tcp, Direction::Response, (TUNNEL_SAMPLE_CAP + 128) as u64);
    s.set_tunnel_notice(tcp, TUNNEL_NOTICE_SERVER_FIRST);
    s.mark_finished(tcp);

    let tls_decoded = s.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "TLS".into(),
        host: "tls.vicanso.dev".into(),
        path: "tls.vicanso.dev:8443".into(),
        url: "tls://tls.vicanso.dev:8443".into(),
        request_headers: vec![],
    });
    assert!(!s.append_body_capped(tls_decoded, Direction::Request, b"ping", TUNNEL_SAMPLE_CAP));
    s.set_tunnel_notice(tls_decoded, TUNNEL_NOTICE_NON_HTTP_TLS);
    s.mark_finished(tls_decoded);

    let bypass = s.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "CONNECT".into(),
        host: "mqtt.vicanso.dev".into(),
        path: "mqtt.vicanso.dev:1883".into(),
        url: "mqtt.vicanso.dev:1883".into(),
        request_headers: vec![],
    });
    assert!(!s.append_body_capped(bypass, Direction::Request, b"ciphertext", 0));
    s.set_tunnel_notice(bypass, "非 HTTP ALPN（mqtt），已改为隧道");
    s.mark_finished(bypass);

    let broken = s.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "CONNECT".into(),
        host: "err.vicanso.dev".into(),
        path: "err.vicanso.dev:443".into(),
        url: "err.vicanso.dev:443".into(),
        request_headers: vec![],
    });
    s.set_error(broken, "connection refused");
    s.mark_finished(broken);

    let tcp_flow = s.get(tcp).unwrap();
    assert_eq!(tcp_flow.request_body.len(), TUNNEL_SAMPLE_CAP);
    assert_eq!(tcp_flow.response_body.len(), TUNNEL_SAMPLE_CAP);
    assert!(tcp_flow.request_truncated);
    assert!(tcp_flow.response_truncated);
    assert_eq!(tcp_flow.transfer_bytes(), TUNNEL_SAMPLE_CAP * 2 + 512 + 128);
    assert!(tcp_flow.is_tunnel_passthrough());
    assert!(tcp_flow.is_non_http_tunnel());
    assert!(!tcp_flow.is_failed());
    assert!(s.get(tls_decoded).unwrap().is_non_http_tunnel());

    let bypass_flow = s.get(bypass).unwrap();
    assert!(bypass_flow.request_body.is_empty());
    assert!(!bypass_flow.request_truncated);
    assert!(bypass_flow.is_tunnel_passthrough());
    assert!(!bypass_flow.is_non_http_tunnel());
    assert!(!bypass_flow.is_failed());

    assert!(is_decrypted_non_http_tls_notice(TUNNEL_NOTICE_NON_HTTP_TLS));
    assert!(!is_decrypted_non_http_tls_notice(
        TUNNEL_NOTICE_SERVER_FIRST
    ));
    assert!(is_tunnel_notice("非 HTTP ALPN（mqtt），已改为隧道"));
    assert!(is_tunnel_notice("内存压力降级，已改为隧道"));
    assert!(is_tunnel_notice("Downgraded to tunnel on memory pressure"));

    assert_eq!(s.ids_matching("method:TCP"), vec![tcp]);
    assert_eq!(s.ids_matching("method:TLS"), vec![tls_decoded]);
    assert_eq!(s.ids_matching("method:TCP,TLS"), vec![tcp, tls_decoded]);
    assert_eq!(s.ids_matching("-method:TCP,TLS"), vec![bypass, broken]);
    assert_eq!(s.ids_matching("status:fail"), vec![broken]);

    let stats = s.filtered_stats("");
    assert_eq!(stats.total_count, 4);
    assert_eq!(stats.failed, 1);

    let facets = s.facets();
    let domain_errs: usize = facets.domains.iter().map(|entry| entry.error_count).sum();
    assert_eq!(domain_errs, 1);
    assert_eq!(
        facets
            .domains
            .iter()
            .find(|entry| entry.label == "tcp.vicanso.dev")
            .map(|entry| (entry.count, entry.error_count)),
        Some((1, 0))
    );
}

#[test]
fn memory_pressure_notice_is_classified_as_tunnel_passthrough() {
    let mut s = Session::default();
    let mem_downgrade = s.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "CONNECT".into(),
        host: "stream.vicanso.dev".into(),
        path: "stream.vicanso.dev:443".into(),
        url: "stream.vicanso.dev:443".into(),
        request_headers: vec![],
    });
    s.set_tunnel_notice(mem_downgrade, "内存压力降级，已改为隧道");
    let mem_flow = s.get(mem_downgrade).expect("memory pressure flow");
    assert!(mem_flow.is_tunnel_passthrough());
    assert!(!mem_flow.is_failed());
}
