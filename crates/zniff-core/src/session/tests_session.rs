use std::time::{Duration, SystemTime};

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
fn body_cap_marks_truncation() {
    let mut session = Session::default();
    let id = session.open(draft("a.test"));
    let chunk = vec![1u8; BODY_CAP];
    assert!(!session.append_body(id, Direction::Response, &chunk));
    assert!(session.append_body(id, Direction::Response, &[2]));
    let flow = session.get(id).unwrap();
    assert_eq!(flow.response_body.len(), BODY_CAP);
    assert!(flow.response_truncated);
    assert_eq!(flow.response_body[0], 1);
}

#[test]
fn session_cap_drops_oldest() {
    let mut session = Session::default();
    let first = session.open(draft("old.test"));
    let _ = session.append_body(first, Direction::Response, &vec![7u8; BODY_CAP]);
    let mut opened = 1u64;
    while session.get(first).is_some() && opened < 400 {
        let id = session.open(draft("new.test"));
        session.append_body(id, Direction::Response, &vec![8u8; BODY_CAP]);
        opened += 1;
    }
    assert!(session.get(first).is_none());
    assert!(session.dropped() >= 1);
    assert!(session.memory_bytes() <= SESSION_CAP);
}

#[test]
fn clear_drops_flows_and_the_dropped_count() {
    let mut session = Session::default();
    let id = session.open(draft("a.test"));
    session.append_body(id, Direction::Response, b"hi");
    session.clear();
    assert!(session.get(id).is_none());
    assert_eq!(session.memory_bytes(), 0);
    assert_eq!(session.dropped(), 0);
    assert!(session.ids_matching("").is_empty());
}

#[test]
fn timing_and_transfer_bytes() {
    let mut session = Session::default();
    let id = session.open(draft("a.test"));
    assert!(session.ttfb(id).is_none());
    session.add_transfer(id, Direction::Request, 12);
    session.set_response(id, 200, Vec::new(), None);
    session.add_transfer(id, Direction::Response, 40);
    session.mark_finished(id);
    assert!(session.ttfb(id).is_some());
    assert!(session.duration(id).is_some());
    let flow = session.get(id).unwrap();
    assert_eq!(flow.request_bytes, 12);
    assert_eq!(flow.response_bytes, 40);
    session.mark_finished(id);
    let again = session.duration(id);
    assert_eq!(again, session.duration(id));
}

#[test]
fn cached_views_and_details_preserve_metadata_and_track_server_rev() {
    let mut session = Session::default();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_millis(1_000);
    let t_res = t0 + Duration::from_millis(35);
    let view_v1 = CachedFlowView {
        id: 7,
        rev: 10,
        protocol: Protocol::WebSocket,
        method: "GET".into(),
        host: "ws.example.com".into(),
        path: "/live".into(),
        url: "wss://ws.example.com/live".into(),
        client_ip: "127.0.0.1 (Browser)".into(),
        conn_info: ConnInfo {
            dns_ms: Some(4),
            tcp_ms: Some(11),
            tls_ms: Some(18),
            reused: false,
            server_addr: "93.184.216.34:443".into(),
            tls_version: "TLSv1.3".into(),
            client_cert: String::new(),
            dialed_before_start: true,
        },
        status: Some(101),
        error: None,
        started: t0,
        response_at: Some(t_res),
        finished_at: None,
        request_bytes: 0,
        response_bytes: 64,
        pinned: false,
        color: None,
        rule_hit: "header".into(),
        rule_hits: Vec::new(),
        comment: "stream".into(),
        relay_source: None,
        grpc_status: None,
        is_grpc: false,
    };
    session.replace_cached_views(vec![view_v1.clone()]);
    session.set_cached_total(Some(42));
    assert_eq!(session.len(), 42);
    assert!(session.cached_needs_detail(7));

    session.fill_cached_detail(CachedFlowDetail {
        id: 7,
        rev: 10,
        request_headers: vec![("Upgrade".into(), "websocket".into())],
        response_headers: vec![("Upgrade".into(), "websocket".into())],
        response_trailers: Vec::new(),
        request_body: vec![0xff, 0x00, 0xfe],
        response_body: vec![0x89, 0x50, 0x4e, 0x47],
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: Some("bad req gzip".into()),
        response_encoding_error: Some("bad res br".into()),
        request_expired: Some(32768),
        response_expired: Some(65536),
        messages: vec![Message {
            direction: Direction::Response,
            kind: "文本".into(),
            text: "hello".into(),
        }],
        messages_truncated: true,
    });
    assert!(!session.cached_needs_detail(7));

    let flow = session.get(7).unwrap();
    assert_eq!(flow.rule_hit, "header");
    assert_eq!(flow.response_at, Some(t_res));
    assert_eq!(flow.conn_info.tls_version, "TLSv1.3");
    assert_eq!(flow.request_body, vec![0xff, 0x00, 0xfe]);
    assert_eq!(flow.response_body, vec![0x89, 0x50, 0x4e, 0x47]);
    assert_eq!(flow.request_encoding_error(), Some("bad req gzip"));
    assert_eq!(flow.response_encoding_error(), Some("bad res br"));
    assert_eq!(flow.request_expired(), Some(32768));
    assert_eq!(flow.response_expired(), Some(65536));
    assert!(flow.messages_truncated);

    // When server rev advances (e.g. new WS frame), cached_needs_detail becomes true again.
    let rev_before = flow.rev;
    let mut view_v2 = view_v1;
    view_v2.rev = 11;
    session.replace_cached_views(vec![view_v2]);
    assert!(session.get(7).unwrap().rev > rev_before);
    assert!(session.cached_needs_detail(7));
}

#[test]
fn cached_detail_loading_flags_and_stale_revs_behave_cleanly() {
    let mut session = Session::default();
    let local_id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "local.test".into(),
        path: "/".into(),
        url: "http://local.test/".into(),
        request_headers: vec![],
    });
    let local_flow = session.get(local_id).unwrap();
    assert!(!local_flow.detail_unloaded());
    assert!(!local_flow.detail_pending());
    assert!(!session.drop_cached_flow(local_id));
    assert!(session.get(local_id).is_some());

    let t0 = SystemTime::UNIX_EPOCH + Duration::from_millis(2_000);
    let blank_view = CachedFlowView {
        id: 9,
        rev: 5,
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "empty.test".into(),
        path: "/ping".into(),
        url: "http://empty.test/ping".into(),
        client_ip: String::new(),
        conn_info: ConnInfo::default(),
        status: Some(204),
        error: None,
        started: t0,
        response_at: Some(t0 + Duration::from_millis(2)),
        finished_at: Some(t0 + Duration::from_millis(3)),
        request_bytes: 0,
        response_bytes: 0,
        pinned: false,
        color: None,
        rule_hit: String::new(),
        rule_hits: Vec::new(),
        comment: String::new(),
        relay_source: None,
        grpc_status: None,
        is_grpc: false,
    };
    session.replace_cached_views(vec![blank_view.clone()]);
    assert!(session.get(9).unwrap().detail_unloaded());
    assert!(session.get(9).unwrap().detail_pending());

    // Advancing server summary rev before an older detail arrives keeps detail_pending true.
    let mut newer_view = blank_view;
    newer_view.rev = 8;
    session.replace_cached_views(vec![newer_view]);
    let rev_before_old_detail = session.get(9).unwrap().rev;
    session.fill_cached_detail(CachedFlowDetail {
        id: 9,
        rev: 5,
        request_headers: vec![],
        response_headers: vec![],
        response_trailers: vec![],
        request_body: vec![],
        response_body: vec![],
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: None,
        response_encoding_error: None,
        request_expired: None,
        response_expired: None,
        messages: vec![],
        messages_truncated: false,
    });
    let after_old = session.get(9).unwrap();
    assert!(!after_old.detail_unloaded());
    assert!(after_old.detail_pending());
    assert!(after_old.rev > rev_before_old_detail);

    // Matching rev clears pending even when headers and bodies remain empty.
    let rev_before_final_detail = after_old.rev;
    session.fill_cached_detail(CachedFlowDetail {
        id: 9,
        rev: 8,
        request_headers: vec![],
        response_headers: vec![],
        response_trailers: vec![],
        request_body: vec![],
        response_body: vec![],
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: None,
        response_encoding_error: None,
        request_expired: None,
        response_expired: None,
        messages: vec![],
        messages_truncated: false,
    });
    let after_final = session.get(9).unwrap();
    assert!(!after_final.detail_unloaded());
    assert!(!after_final.detail_pending());
    assert!(after_final.rev > rev_before_final_detail);

    assert!(session.drop_cached_flow(9));
    assert!(session.get(9).is_none());
}

#[test]
fn base64_roundtrip_handles_binary_and_whitespace() {
    for sample in [
        &[][..],
        &[0x00],
        &[0xff, 0xfe],
        &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff],
    ] {
        let encoded = base64_encode(sample);
        assert_eq!(base64_decode(&encoded).as_deref(), Some(sample));
    }
    assert_eq!(
        base64_decode("  aGVs\r\nbG8= \n").as_deref(),
        Some(&b"hello"[..])
    );
    assert!(base64_decode("bad!char").is_none());
}

#[test]
fn clear_response_marks_dropped_response_breakpoint_as_failed() {
    let mut session = Session::default();
    let id = session.open(draft("drop.test"));
    session.set_client_ip(id, "127.0.0.1 (curl)");
    session.set_response(
        id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        Some(Protocol::Http2),
    );
    session.append_body(id, Direction::Response, b"{\"ok\":true}");

    // Simulate response breakpoint drop: clear response, set error, finish.
    session.clear_response(id);
    session.set_error(id, "断点丢弃");
    session.mark_finished(id);

    let flow = session.get(id).unwrap();
    assert_eq!(flow.status, None);
    assert_eq!(flow.error.as_deref(), Some("断点丢弃"));
    assert!(flow.response_headers.is_empty());
    assert!(flow.response_body.is_empty());

    assert_eq!(session.ids_matching("失败"), vec![id]);
    assert!(session.ids_matching("-status:err").is_empty());

    let stats = session.filtered_stats("");
    assert_eq!(stats.s2xx, 0);
    assert_eq!(stats.failed, 1);

    let facets = session.facets();
    assert_eq!(facets.domains[0].error_count, 1);
    assert_eq!(facets.apps[0].error_count, 1);
}

#[test]
fn clear_with_undo_stash_restore_and_merge_without_id_collisions() {
    let mut session = Session::default();
    let t0 = crate::clock::now();
    let a = session.open(draft("a.example"));
    session.replace_response(a, 200, Vec::new(), b"alpha".to_vec());
    let b = session.open(draft("b.example"));
    session.replace_response(b, 201, Vec::new(), b"beta".to_vec());
    let bytes_before = session.bytes;

    assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 2);
    assert_eq!(session.len(), 0);
    assert_eq!(session.bytes, 0);
    assert_eq!(
        session.has_clear_undo_at(t0 + Duration::from_secs(1)),
        Some(2)
    );

    // Clearing an already-empty session within TTL is a no-op and preserves stash.
    assert_eq!(
        session.clear_with_undo_at(t0 + Duration::from_secs(1), CLEAR_UNDO_TTL),
        0
    );
    assert_eq!(
        session.has_clear_undo_at(t0 + Duration::from_secs(2)),
        Some(2)
    );

    // New traffic arrives while the undo toast is visible.
    let c = session.open(draft("c.example"));
    assert!(c > b);
    session.replace_response(c, 202, Vec::new(), b"gamma".to_vec());

    // Restore within 5s merges old flows before new flows with no ID collisions.
    assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(3)), 2);
    assert_eq!(session.len(), 3);
    let ids: Vec<u64> = session.flows.iter().map(|flow| flow.id).collect();
    assert_eq!(ids, vec![a, b, c]);
    assert_eq!(session.get(a).unwrap().host, "a.example");
    assert_eq!(session.get(b).unwrap().host, "b.example");
    assert_eq!(session.get(c).unwrap().host, "c.example");
    assert!(session.bytes >= bytes_before);
    assert_eq!(session.has_clear_undo_at(t0 + Duration::from_secs(3)), None);
    // Second undo is a no-op.
    assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(3)), 0);
}

#[test]
fn clear_with_undo_remaps_colliding_ids_on_restore() {
    let mut session = Session::default();
    let t0 = crate::clock::now();
    let a = session.open(draft("old.example"));
    assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);

    // Simulate a colliding ID (e.g. from cached web view sync).
    session.next_id = a - 1;
    let colliding = session.open(draft("new.example"));
    assert_eq!(colliding, a);

    assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(1)), 1);
    assert_eq!(session.len(), 2);
    let hosts: Vec<&str> = session
        .flows
        .iter()
        .map(|flow| flow.host.as_str())
        .collect();
    assert_eq!(hosts, vec!["old.example", "new.example"]);
    assert_ne!(session.flows[0].id, session.flows[1].id);
}

#[test]
fn clear_with_undo_expires_and_drops_on_ttl_or_next_clear() {
    let mut session = Session::default();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    session.open(draft("first.example"));
    assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);

    // Before 5s: not expired.
    assert!(!session.expire_clear_undo_at(t0 + Duration::from_secs(4)));
    assert_eq!(
        session.has_clear_undo_at(t0 + Duration::from_secs(4)),
        Some(1)
    );

    // At 5s: expires and drops stash.
    assert!(session.expire_clear_undo_at(t0 + CLEAR_UNDO_TTL));
    assert_eq!(session.has_clear_undo_at(t0 + CLEAR_UNDO_TTL), None);
    assert_eq!(session.undo_clear_at(t0 + CLEAR_UNDO_TTL), 0);

    // Next non-empty clear replaces previous stash.
    session.open(draft("second.example"));
    assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);
    let third = session.open(draft("third.example"));
    assert_eq!(
        session.clear_with_undo_at(t0 + Duration::from_secs(1), CLEAR_UNDO_TTL),
        1
    );
    assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(2)), 1);
    assert_eq!(session.len(), 1);
    assert_eq!(session.get(third).unwrap().host, "third.example");

    // Hard clear drops stash immediately.
    assert_eq!(session.clear_with_undo_at(t0, CLEAR_UNDO_TTL), 1);
    session.clear();
    assert_eq!(session.undo_clear_at(t0 + Duration::from_secs(1)), 0);
}

#[test]
fn session_markers_insert_rename_remove_stats_and_mark_filter() {
    let mut s = Session::default();
    let make_draft = |path: &str| FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.test".into(),
        path: path.into(),
        url: format!("https://api.test{path}"),
        request_headers: vec![],
    };
    let f0 = s.open(make_draft("/init"));
    let m1 = s.add_marker("  Start login test  ");
    let f1 = s.open(make_draft("/login"));
    s.set_response(f1, 200, vec![], None);
    let f2 = s.open(make_draft("/me"));
    s.set_response(f2, 500, vec![], None);
    let m2 = s.add_marker("Checkout flow");
    let f3 = s.open(make_draft("/order"));
    s.set_response(f3, 201, vec![], None);

    assert!(s.get(m1).unwrap().is_marker());
    assert_eq!(s.get(m1).unwrap().path, "Start login test");
    assert_eq!(s.flows_in_marker_section(m1), 2);
    assert_eq!(s.flows_in_marker_section(m2), 1);
    assert_eq!(s.active_marker_for(f0), None);
    assert_eq!(s.active_marker_for(m1), Some("Start login test"));
    assert_eq!(s.active_marker_for(f2), Some("Start login test"));
    assert_eq!(s.active_marker_for(f3), Some("Checkout flow"));

    // Empty filter shows all flows and markers in chronological order.
    assert_eq!(s.ids_matching(""), vec![f0, m1, f1, f2, m2, f3]);
    // `mark:` shows only marker rows; `-mark:` hides marker rows.
    assert_eq!(s.ids_matching("mark:"), vec![m1, m2]);
    assert_eq!(s.ids_matching("-mark:"), vec![f0, f1, f2, f3]);
    // `mark:<text>` shows matching marker and flows in its section.
    assert_eq!(s.ids_matching("mark:login"), vec![m1, f1, f2]);
    assert_eq!(s.ids_matching("mark:checkout"), vec![m2, f3]);
    assert_eq!(
        s.ids_matching("mark:login|checkout"),
        vec![m1, f1, f2, m2, f3]
    );
    // Combined with status filter.
    assert_eq!(s.ids_matching("mark:login status:5xx"), vec![f2]);
    // Negated `mark:<text>` excludes matching marker and its section.
    assert_eq!(s.ids_matching("-mark:login"), vec![f0, m2, f3]);
    // Stats and facets ignore marker rows.
    let stats = s.filtered_stats("");
    assert_eq!(stats.total_count, 4);
    assert_eq!(stats.s2xx, 2);
    assert_eq!(stats.s5xx, 1);
    assert_eq!(stats.pending, 1);
    let facets = s.facets();
    assert_eq!(facets.domains.len(), 1);
    assert_eq!(facets.domains[0].count, 4);

    // Rename and remove markers.
    assert!(s.rename_marker(m1, "Auth phase"));
    assert_eq!(s.ids_matching("mark:auth"), vec![m1, f1, f2]);
    assert!(!s.rename_marker(f1, "nope"));
    assert!(!s.remove_marker(f1));
    assert!(s.remove_marker(m2));
    assert_eq!(s.ids_matching("mark:"), vec![m1]);
}

#[test]
fn clear_unpinned_is_undoable_and_preserves_pinned() {
    let mut s = Session::default();
    let make_draft = |path: &str| FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.test".into(),
        path: path.into(),
        url: format!("https://api.test{path}"),
        request_headers: vec![],
    };
    let f1 = s.open(make_draft("/u1"));
    let p1 = s.open(make_draft("/p1"));
    assert!(s.set_pinned(p1, true));
    let f2 = s.open(make_draft("/u2"));
    let p2 = s.open(make_draft("/p2"));
    assert!(s.set_pinned(p2, true));
    let f3 = s.open(make_draft("/u3"));

    let base = crate::clock::now();
    assert_eq!(
        s.clear_unpinned_with_undo_at(base, Duration::from_secs(5)),
        3
    );
    assert_eq!(s.ids_matching(""), vec![p1, p2]);
    assert!(s.get(f1).is_none() && s.get(f2).is_none() && s.get(f3).is_none());

    let f4 = s.open(make_draft("/new"));
    assert_eq!(s.ids_matching(""), vec![p1, p2, f4]);

    // Clearing when only pinned flows exist returns 0? No, f4 is unpinned so test empty-unpinned separately.
    assert_eq!(s.undo_clear_at(base + Duration::from_secs(2)), 3);
    assert_eq!(s.ids_matching(""), vec![f1, p1, f2, p2, f3, f4]);

    // Expired undo drops unpinned stash cleanly while keeping pinned flows intact.
    assert_eq!(
        s.clear_unpinned_with_undo_at(base + Duration::from_secs(10), Duration::from_secs(5)),
        4
    );
    assert_eq!(
        s.clear_unpinned_with_undo_at(base + Duration::from_secs(11), Duration::from_secs(5)),
        0
    );
    assert_eq!(s.undo_clear_at(base + Duration::from_secs(20)), 0);
    assert_eq!(s.ids_matching(""), vec![p1, p2]);
}

#[test]
fn lazy_conn_info_and_cold_metadata_shrink_flow_footprint() {
    assert!(
        std::mem::size_of::<Flow>() <= 512,
        "Flow size grew unexpectedly: {} bytes",
        std::mem::size_of::<Flow>()
    );
    assert_eq!(
        std::mem::size_of::<LazyConnInfo>(),
        std::mem::size_of::<usize>()
    );
    assert_eq!(
        std::mem::size_of::<Option<Box<FlowCold>>>(),
        std::mem::size_of::<usize>()
    );

    let empty: LazyConnInfo = ConnInfo::default().into();
    assert!(empty.0.is_none());
    assert_eq!(empty, ConnInfo::default());

    let dialed_only: LazyConnInfo = ConnInfo {
        dialed_before_start: true,
        ..Default::default()
    }
    .into();
    assert!(dialed_only.0.is_some());
    assert!(dialed_only.dialed_before_start);

    let mut lazy = LazyConnInfo::default();
    let _ = &mut *lazy;
    assert!(lazy.0.is_some());
    assert_eq!(lazy, LazyConnInfo::default());
    assert!(lazy.clone().0.is_none());

    let mut session = Session::default();
    let id = session.open(draft("api.vicanso.dev"));
    session.set_conn_info(
        id,
        ConnInfo {
            tls_version: "TLSv1.3".into(),
            ..Default::default()
        },
    );
    session.replace_request(id, Vec::new(), Vec::new());
    session.clear_response(id);

    let flow = session.flows.back_mut().unwrap();
    assert!(flow.cold.is_none());
    assert_eq!(flow.conn_info.tls_version, "TLSv1.3");

    flow.set_request_expired(Some(42));
    flow.set_relay_source(Some("share-1".into()));
    assert!(flow.cold.is_some());
    assert_eq!(flow.request_expired(), Some(42));
    assert_eq!(flow.relay_source(), Some("share-1"));

    flow.set_request_expired(None);
    flow.set_relay_source(None);
    assert!(flow.cold.is_none());
}

#[test]
fn configurable_body_cap_clamps_and_captures_up_to_16mb() {
    let mut session = Session::default();
    assert_eq!(session.body_cap(), BODY_CAP);

    session.set_body_cap(0);
    assert_eq!(session.body_cap(), BODY_CAP);
    session.set_body_cap(32 * BODY_CAP);
    assert_eq!(session.body_cap(), MAX_BODY_CAP);

    session.set_body_cap(4 * BODY_CAP);
    assert_eq!(session.body_cap(), 4 * BODY_CAP);

    let big_2_5mb = vec![b'z'; 2 * BODY_CAP + 512 * 1024];
    let id = session.open(draft("api.vicanso.dev"));
    assert!(!session.append_body(id, Direction::Response, &big_2_5mb));
    let flow = session.get(id).unwrap();
    assert_eq!(flow.response_body.len(), big_2_5mb.len());
    assert!(!flow.response_truncated);

    // Next 2 MB hits the 4 MB ceiling and marks truncation.
    let extra = vec![b'y'; 2 * BODY_CAP];
    assert!(session.append_body(id, Direction::Response, &extra));
    let flow = session.get(id).unwrap();
    assert_eq!(flow.response_body.len(), 4 * BODY_CAP);
    assert!(flow.response_truncated);
}

#[test]
fn flow_color_is_unbounded_by_pin_cap_and_parses_bilingual_names() {
    assert_eq!(FlowColor::parse("Red"), Some(FlowColor::Red));
    assert_eq!(FlowColor::parse("红"), Some(FlowColor::Red));
    assert_eq!(FlowColor::parse("红色"), Some(FlowColor::Red));
    assert_eq!(FlowColor::parse("橙色"), Some(FlowColor::Orange));
    assert_eq!(FlowColor::parse("黄色"), Some(FlowColor::Yellow));
    assert_eq!(FlowColor::parse("绿色"), Some(FlowColor::Green));
    assert_eq!(FlowColor::parse("蓝色"), Some(FlowColor::Blue));
    assert_eq!(FlowColor::parse("紫色"), Some(FlowColor::Purple));
    assert_eq!(FlowColor::parse("unknown"), None);

    let mut session = Session::default();
    let mut ids = Vec::new();
    for idx in 0..(PIN_CAP + 8) {
        let id = session.open(draft(&format!("s{idx}.vicanso.dev")));
        let color = FlowColor::ALL[idx % FlowColor::ALL.len()];
        assert!(session.set_flow_color(id, Some(color)));
        ids.push((id, color));
    }
    for (id, color) in &ids {
        let flow = session.get(*id).unwrap();
        assert_eq!(flow.flow_color(), Some(*color));
        assert_eq!(flow.color(), Some(color.as_str()));
        assert!(!flow.pinned);
    }

    // Chinese / mixed-case color strings normalize cleanly; clearing collapses color.
    let first = ids[0].0;
    assert!(session.set_color(first, Some(" 紫色 ".into())));
    assert_eq!(session.get(first).unwrap().color(), Some("purple"));
    assert_eq!(
        session.get(first).unwrap().flow_color(),
        Some(FlowColor::Purple)
    );
    assert!(session.set_flow_color(first, None));
    assert_eq!(session.get(first).unwrap().color(), None);
    assert_eq!(session.get(first).unwrap().flow_color(), None);
}

#[test]
fn cached_view_pagination_merges_older_pages_and_tracks_session_epoch() {
    let view_row = |id: u64, rev: u64, status: Option<u16>| CachedFlowView {
        id,
        rev,
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: format!("/v1/{id}"),
        url: format!("https://api.vicanso.dev/v1/{id}"),
        client_ip: String::new(),
        conn_info: ConnInfo::default(),
        status,
        error: None,
        started: SystemTime::UNIX_EPOCH + Duration::from_millis(id * 100),
        response_at: None,
        finished_at: None,
        request_bytes: 0,
        response_bytes: 0,
        pinned: false,
        color: None,
        rule_hit: String::new(),
        rule_hits: Vec::new(),
        comment: String::new(),
        relay_source: None,
        grpc_status: None,
        is_grpc: false,
    };

    let mut cached = Session::default();
    cached.replace_cached_views(vec![view_row(3, 1, Some(200)), view_row(4, 1, None)]);
    cached.fill_cached_detail(CachedFlowDetail {
        id: 3,
        rev: 1,
        request_headers: vec![("Host".into(), "api.vicanso.dev".into())],
        response_headers: Vec::new(),
        response_trailers: Vec::new(),
        request_body: b"req-3".to_vec(),
        response_body: Vec::new(),
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: None,
        response_encoding_error: None,
        request_expired: None,
        response_expired: None,
        messages: Vec::new(),
        messages_truncated: false,
    });

    // Load older page (1, 2) -> prepends before (3, 4) while preserving detail on 3.
    cached.merge_older_cached_views(vec![view_row(1, 1, Some(200)), view_row(2, 1, Some(200))]);
    let ids: Vec<u64> = cached.iter().map(|f| f.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);
    assert_eq!(cached.first_flow_id(), Some(1));
    assert_eq!(cached.get(3).unwrap().request_body, b"req-3");

    // Live tail poll updates row 4 and appends row 5 while retaining older rows (1, 2, 3).
    cached.apply_tail_cached_views(
        vec![view_row(4, 2, Some(201)), view_row(5, 1, Some(200))],
        true,
    );
    let ids_after: Vec<u64> = cached.iter().map(|f| f.id).collect();
    assert_eq!(ids_after, vec![1, 2, 3, 4, 5]);
    assert_eq!(cached.get(4).unwrap().status, Some(201));
    assert_eq!(cached.get(3).unwrap().request_body, b"req-3");

    // Session epoch bumps on clear / clear_with_undo / undo_clear.
    let mut live = Session::default();
    let e0 = live.session_epoch();
    let a = live.open(draft("api.vicanso.dev"));
    assert_eq!(live.session_epoch(), e0);
    assert_eq!(live.clear_with_undo(), 1);
    assert!(live.session_epoch() > e0);
    let e1 = live.session_epoch();
    assert_eq!(live.undo_clear(), 1);
    assert!(live.session_epoch() > e1);
    assert_eq!(live.ids_matching(""), vec![a]);
    let e2 = live.session_epoch();
    live.clear();
    assert!(live.session_epoch() > e2);
}
