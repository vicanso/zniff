use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use crate::i18n::Lang;
use crate::session::{FlowDraft, Protocol, Session};

fn base64url_encode(bytes: &[u8]) -> String {
    crate::session::base64_encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .replace('=', "")
}

#[test]
fn flow_timing_breakdown_computes_phases_and_reused_state() {
    let mut f = sample_flow();
    f.conn_info = crate::session::ConnInfo {
        dns_ms: Some(10),
        tcp_ms: Some(20),
        tls_ms: Some(30),
        reused: false,
        server_addr: "93.184.216.34:443".into(),
        tls_version: "TLS 1.3".into(),
        client_cert: String::new(),
        dialed_before_start: false,
    }
    .into();
    f.response_at = Some(f.started + Duration::from_millis(100));
    f.finished_at = Some(f.started + Duration::from_millis(125));
    let tb = flow_timing_breakdown(&f);
    assert_eq!(tb.dns_ms, Some(10));
    assert_eq!(tb.tcp_ms, Some(20));
    assert_eq!(tb.tls_ms, Some(30));
    assert_eq!(tb.wait_ms, Some(40));
    assert_eq!(tb.download_ms, Some(25));
    assert_eq!(tb.total_ms, 125);
    assert!(!tb.reused);
    assert_eq!(tb.server_addr, "93.184.216.34:443");
    assert_eq!(tb.tls_version, "TLS 1.3");
}

#[test]
fn sse_splits_on_blank_lines() {
    let events = sse_events("event: tick\ndata: one\ndata: two\n\ndata: plain\n\n");
    assert_eq!(
        events,
        vec![
            SseEvent {
                event: "tick".into(),
                data: "one\ntwo".into(),
            },
            SseEvent {
                event: "message".into(),
                data: "plain".into(),
            },
        ]
    );
}

#[test]
fn pretty_headers_sort_without_changing_case() {
    let mut headers = vec![
        ("X-Trace".into(), "1".into()),
        ("accept".into(), "a".into()),
        ("Content-Type".into(), "b".into()),
        ("Accept".into(), "c".into()),
    ];
    sort_headers_pretty(&mut headers);
    assert_eq!(
        headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        vec!["accept", "Accept", "Content-Type", "X-Trace"]
    );
    assert_eq!(headers[0].1, "a");
    assert_eq!(headers[1].1, "c");
}

#[test]
fn pretty_cookie_splits_pairs_and_flags() {
    assert_eq!(
        cookie_pairs("session=abc; theme=dark; HttpOnly"),
        vec![
            ("session".into(), "abc".into()),
            ("theme".into(), "dark".into()),
            ("HttpOnly".into(), String::new()),
        ]
    );
    assert_eq!(
        cookie_pairs("id=a; Path=/; Secure"),
        vec![
            ("id".into(), "a".into()),
            ("Path".into(), "/".into()),
            ("Secure".into(), String::new()),
        ]
    );
    let payload = base64url_encode(br#"{"sub":"a"}"#);
    let header = base64url_encode(br#"{"alg":"none"}"#);
    let token = format!("{header}.{payload}.x");
    let rows = pretty_cookie_rows("Cookie", &format!("session={token}; theme=dark")).unwrap();
    assert_eq!(rows[0].0, "Cookie · session");
    assert!(rows[0].1.starts_with(&token));
    assert!(rows[0].1.contains("\"sub\": \"a\""));
    assert_eq!(rows[1].0, "Cookie · theme");
    assert_eq!(rows[1].1, "dark");
    assert!(pretty_cookie_rows("Accept", "text/plain").is_none());
    assert!(pretty_cookie_rows("Set-Cookie", "id=a; Path=/; HttpOnly").is_none());
    assert!(pretty_cookie_rows("Cookie", "   ").is_none());
}

#[test]
fn editor_language_follows_the_content_type() {
    assert_eq!(
        editor_language(Some("application/json; charset=utf-8"), "{\"a\":1}"),
        Some("json")
    );
    assert_eq!(editor_language(Some("text/html"), "<p>"), Some("html"));
    assert_eq!(
        editor_language(Some("text/markdown"), "# hi"),
        Some("markdown")
    );
    assert_eq!(editor_language(Some("text/xml"), "<a/>"), Some("xml"));
    let long = "a\n".repeat(50);
    assert_eq!(
        editor_language(Some("text/plain"), &long),
        Some("plaintext")
    );
    assert_eq!(editor_language(Some("image/png"), "not text"), None);
    assert_eq!(editor_language(Some("text/plain"), "short"), None);
    assert_eq!(
        editor_language(Some("text/plain"), "{\"a\":1}"),
        Some("json")
    );
    assert_eq!(editor_language(None, "[\n  1\n]"), Some("json"));
    assert_eq!(editor_language(Some("image/png"), "{\"a\":1}"), None);
    assert_eq!(editor_language(None, ""), None);
}

#[test]
fn gap_and_clock_keep_milliseconds() {
    let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert_eq!(format_elapsed(start, None), "—");
    assert_eq!(
        format_elapsed(start, Some(start + Duration::from_millis(45))),
        "45 ms"
    );
    assert_eq!(
        format_elapsed(start, Some(start + Duration::from_millis(1_000))),
        "1.0 s"
    );
    assert_eq!(
        format_elapsed(start, Some(start + Duration::from_millis(1_240))),
        "1.2 s"
    );
    assert_eq!(
        format_elapsed(start, Some(start + Duration::from_millis(1_250))),
        "1.3 s"
    );
    assert_eq!(format_gap(None, start), "0 ms");
    assert_eq!(
        format_gap(Some(start + Duration::from_secs(2)), start),
        "0 ms"
    );
    assert_eq!(
        format_gap(Some(start), start + Duration::from_millis(45)),
        "45 ms"
    );
    assert_eq!(
        format_gap(Some(start), start + Duration::from_millis(1_240)),
        "1.2 s"
    );
    assert_eq!(
        format_gap(Some(start), start + Duration::from_millis(10_500)),
        "10.5 s"
    );
    assert_eq!(
        format_gap(Some(start), start + Duration::from_millis(90_000)),
        "1.5 m"
    );
    let clock = format_clock(start + Duration::from_millis(123));
    assert!(clock.ends_with(".123"), "{clock}");
    assert_eq!(clock.len(), 12);
}

#[test]
fn types_jwt_and_diff() {
    let ts = typescript_interface(r#"{"user":{"id":1},"tags":["a"]}"#).unwrap();
    assert!(ts.contains("export interface Response"));
    assert!(ts.contains("user: User;"));
    assert!(ts.contains("tags: string[];"));
    let payload = base64url_encode(br#"{"sub":"a","exp":1700000000}"#);
    let header = base64url_encode(br#"{"alg":"none"}"#);
    let hint = annotate_value("Authorization", &format!("Bearer {header}.{payload}.x")).unwrap();
    assert!(hint.contains("\"sub\": \"a\""));
    assert!(hint.contains("2023-11-14 22:13:20 UTC"));
    let stamp = annotate_value("X-Time", "1700000000").unwrap();
    assert!(stamp.contains("2023-11-14 22:13:20 UTC"));
    let encoded = crate::session::base64_encode(b"hello-zniff");
    let decoded = annotate_value("X-Data", &encoded).unwrap();
    assert!(decoded.contains("hello-zniff"));
    let diff = line_diff("a\nb\nc", "a\nc\nd");
    assert!(
        diff.iter()
            .any(|line| line.kind == DiffKind::Remove && line.text == "b")
    );
    assert!(
        diff.iter()
            .any(|line| line.kind == DiffKind::Add && line.text == "d")
    );
}

#[test]
fn mermaid_sequence_diagram_deduplicates_hosts_and_sanitizes_messages() {
    let mut session = Session::default();
    let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

    let id1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/api/v1/items?page=1&filter=a;b#sec".into(),
        url: "https://api.example.com/api/v1/items?page=1&filter=a;b#sec".into(),
        request_headers: vec![],
    });
    session.set_response(id1, 200, vec![], None);
    session.add_transfer(id1, crate::session::Direction::Response, 1229);
    let _ = session.set_comment(id1, "Load list; step #1\nnext line");

    let id2 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "auth.example.com:8443".into(),
        path: "/oauth/token".into(),
        url: "https://auth.example.com:8443/oauth/token".into(),
        request_headers: vec![],
    });
    session.set_error(id2, "connection reset; peer #2");

    let id3 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/api/v1/stream".into(),
        url: "https://api.example.com/api/v1/stream".into(),
        request_headers: vec![],
    });

    let mut f1 = session.get(id1).unwrap().clone();
    f1.started = start;
    f1.finished_at = Some(start + Duration::from_millis(45));
    let mut f2 = session.get(id2).unwrap().clone();
    f2.started = start + Duration::from_millis(60);
    f2.finished_at = Some(start + Duration::from_millis(70));
    let mut f3 = session.get(id3).unwrap().clone();
    f3.started = start + Duration::from_millis(80);
    f3.finished_at = None;

    let flows = [&f1, &f2, &f3];
    let diagram = mermaid_sequence_diagram(&flows, true, false);
    assert!(diagram.starts_with(
        "sequenceDiagram\n    autonumber\n    participant C as Client\n    participant H1 as api.example.com\n    participant H2 as \"auth.example.com:8443\""
    ));
    // Deduplicated H1 (only 2 host participants total)
    assert!(!diagram.contains("participant H3"));
    // Sanitized comment note
    assert!(diagram.contains("Note over C,H1: Load list#59; step #35;1 next line"));
    // Stripped query string when include_query == false, with activation `+` and `[+0 ms]`
    assert!(diagram.contains("C->>+H1: GET /api/v1/items [+0 ms]\n"));
    assert!(!diagram.contains("page=1"));
    // Response arrow with deactivation `-`, status, elapsed time, and size
    assert!(diagram.contains("H1-->>-C: 200 OK (45 ms, 1.2 KB)"));
    // Failed request and error response arrows with sanitized error
    assert!(diagram.contains("C-x+H2: POST /oauth/token [+60 ms]"));
    assert!(diagram.contains("H2--x-C: ERR (connection reset#59; peer #35;2)"));
    // In-progress response arrow
    assert!(diagram.contains("C->>+H1: GET /api/v1/stream [+80 ms]\n    H1-->>-C: ..."));

    // With include_query == true and include_response == false
    let req_only = mermaid_sequence_diagram(&flows, false, true);
    assert!(req_only.contains("C->>H1: GET /api/v1/items?page=1&filter=a#59;b#35;sec [+0 ms]"));
    assert!(!req_only.contains("-->>"));
    assert!(!req_only.contains("--x"));

    let md = mermaid_markdown_block(&req_only);
    assert!(md.starts_with("```mermaid\nsequenceDiagram\n"));
    assert!(md.ends_with("\n```"));

    assert_sequence_concurrent_and_fallback(&mut session, &f1, start);
    assert_sequence_dependency_dag(&mut session, start);
}

fn assert_sequence_concurrent_and_fallback(
    session: &mut Session,
    f1: &crate::session::Flow,
    start: SystemTime,
) {
    // Concurrent overlapping requests: slow request starts at +0ms (500ms duration),
    // fast request on the same host starts at +2ms (48ms duration) and finishes first at +50ms!
    let mut slow = f1.clone();
    slow.id = 10;
    slow.path = "/api/v1/slow".into();
    slow.comment.clear();
    slow.started = start;
    slow.finished_at = Some(start + Duration::from_millis(500));
    let mut fast = f1.clone();
    fast.id = 11;
    fast.path = "/api/v1/fast".into();
    fast.comment.clear();
    fast.started = start + Duration::from_millis(2);
    fast.finished_at = Some(start + Duration::from_millis(50));
    let concurrent_data = build_sequence_diagram_data(&[&slow, &fast], true, false);
    assert_eq!(concurrent_data.hosts, vec!["api.example.com".to_string()]);
    assert_eq!(concurrent_data.steps.len(), 4);
    assert!(concurrent_data.steps[0].is_request);
    assert!(concurrent_data.steps[1].is_request);
    assert!(!concurrent_data.steps[2].is_request);
    assert!(!concurrent_data.steps[3].is_request);
    assert_eq!(concurrent_data.steps[1].active_hosts, vec![true]);
    assert_eq!(concurrent_data.bars.len(), 2);
    assert_eq!(concurrent_data.bars[0].start_ms, 0.0);
    assert_eq!(concurrent_data.bars[0].end_ms, 500.0);
    assert_eq!(concurrent_data.bars[1].start_ms, 2.0);
    assert_eq!(concurrent_data.bars[1].end_ms, 50.0);
    let concurrent = concurrent_data.mermaid;
    let idx_req_slow = concurrent
        .find("C->>+H1: GET /api/v1/slow [+0 ms]")
        .unwrap();
    let idx_req_fast = concurrent
        .find("C->>+H1: GET /api/v1/fast [+2 ms]")
        .unwrap();
    let idx_res_fast = concurrent
        .find("H1-->>-C: 200 OK /api/v1/fast (48 ms, 1.2 KB)")
        .unwrap();
    let idx_res_slow = concurrent
        .find("H1-->>-C: 200 OK /api/v1/slow (500 ms, 1.2 KB)")
        .unwrap();
    assert!(idx_req_slow < idx_req_fast);
    assert!(idx_req_fast < idx_res_fast);
    assert!(idx_res_fast < idx_res_slow);

    // Empty slice edge case
    let empty = mermaid_sequence_diagram(&[], true, false);
    assert_eq!(
        empty,
        "sequenceDiagram\n    autonumber\n    participant C as Client"
    );

    // Fallback host extraction from URL when flow.host is empty, and status without body/elapsed
    let id4 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "HEAD".into(),
        host: String::new(),
        path: String::new(),
        url: "https://[::1]:8443/healthz?probe=1".into(),
        request_headers: vec![],
    });
    session.set_response(id4, 204, vec![], None);
    let mut f4 = session.get(id4).unwrap().clone();
    f4.finished_at = None;
    let single = mermaid_sequence_diagram(&[&f4], true, false);
    assert!(single.contains("participant H1 as \"[::1]:8443\""));
    assert!(single.contains("C->>+H1: HEAD /healthz\n"));
    assert!(single.contains("H1-->>-C: 204 No Content"));

    // URL without slash before query string and relative path without leading slash
    let id5 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: String::new(),
        path: String::new(),
        url: "https://user:pass@search.example.com?q=rust".into(),
        request_headers: vec![],
    });
    let f5 = session.get(id5).unwrap().clone();
    assert_eq!(resolve_flow_host(&f5), "search.example.com");
    assert_eq!(resolve_flow_target(&f5, false), "/");
    assert_eq!(resolve_flow_target(&f5, true), "/?q=rust");
}

fn assert_sequence_dependency_dag(session: &mut Session, start: SystemTime) {
    // Automatic data dependency & stage DAG analysis (Cookie + Token + QueryParam + Stages)
    let dep_login_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "auth.example.com".into(),
        path: "/v1/login".into(),
        url: "https://auth.example.com/v1/login".into(),
        request_headers: vec![],
    });
    session.set_response(
        dep_login_id,
        200,
        vec![
            (
                "Set-Cookie".into(),
                "sid=sess_987654321; Path=/; HttpOnly".into(),
            ),
            ("Content-Type".into(), "application/json".into()),
        ],
        None,
    );
    session.append_body(
        dep_login_id,
        crate::session::Direction::Response,
        br#"{"access_token":"tok_abcdef123456","order_id":"ord_55667788"}"#,
    );
    let mut dep_login = session.get(dep_login_id).unwrap().clone();
    dep_login.started = start;
    dep_login.finished_at = Some(start + Duration::from_millis(40));

    let dep_profile_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/v1/profile".into(),
        url: "https://api.example.com/v1/profile".into(),
        request_headers: vec![
            ("Cookie".into(), "sid=sess_987654321".into()),
            ("Authorization".into(), "Bearer tok_abcdef123456".into()),
        ],
    });
    session.set_response(dep_profile_id, 200, vec![], None);
    let mut dep_profile = session.get(dep_profile_id).unwrap().clone();
    dep_profile.started = start + Duration::from_millis(50);
    dep_profile.finished_at = Some(start + Duration::from_millis(90));

    let dep_order_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/v1/orders?id=ord_55667788".into(),
        url: "https://api.example.com/v1/orders?id=ord_55667788".into(),
        request_headers: vec![("Authorization".into(), "Bearer tok_abcdef123456".into())],
    });
    session.set_response(dep_order_id, 200, vec![], None);
    let mut dep_order = session.get(dep_order_id).unwrap().clone();
    dep_order.started = start + Duration::from_millis(52);
    dep_order.finished_at = Some(start + Duration::from_millis(160));

    let dag = build_sequence_diagram_data(&[&dep_login, &dep_profile, &dep_order], true, true);
    assert_eq!(dag.stages.len(), 2);
    assert_eq!(dag.stages[0].bar_indices, vec![0]);
    assert_eq!(dag.stages[1].bar_indices, vec![1, 2]);
    assert!(
        dag.bars[1]
            .deps
            .iter()
            .any(|d| d.from_index == 0 && d.kind == DepKind::Cookie)
    );
    assert!(
        dag.bars[1]
            .deps
            .iter()
            .any(|d| d.from_index == 0 && d.kind == DepKind::Token)
    );
    assert!(
        dag.bars[2]
            .deps
            .iter()
            .any(|d| d.from_index == 0 && d.kind == DepKind::QueryParam)
    );
    // Critical path: login (#0, ends 40ms) -> order (#2, ends 160ms)
    assert!(dag.bars[0].on_critical_path);
    assert!(!dag.bars[1].on_critical_path);
    assert!(dag.bars[2].on_critical_path);
    assert!(dag.flowchart_mermaid.starts_with("flowchart TD\n"));
}

#[test]
fn flow_snapshot_scoped_filters_headers_and_bodies() {
    let mut f = sample_flow();
    f.response_headers.push(("X-Resp".into(), "pong".into()));
    f.response_body = br#"{"ok":true}"#.to_vec();

    let all = flow_snapshot(&f, Lang::En);
    assert!(all.contains("https://example.com/v1"));
    assert!(all.contains("X-Resp: pong"));
    assert!(all.contains(r#"{"a":1}"#));
    assert!(all.contains(r#"{"ok":true}"#));

    let bodies_only = flow_snapshot_scoped(&f, Lang::En, 1);
    assert!(!bodies_only.contains("https://example.com/v1"));
    assert!(!bodies_only.contains("X-Resp: pong"));
    assert!(bodies_only.contains(r#"{"a":1}"#));
    assert!(bodies_only.contains(r#"{"ok":true}"#));

    let headers_only = flow_snapshot_scoped(&f, Lang::En, 2);
    assert!(headers_only.contains("https://example.com/v1"));
    assert!(headers_only.contains("X-Resp: pong"));
    assert!(!headers_only.contains(r#"{"a":1}"#));
    assert!(!headers_only.contains(r#"{"ok":true}"#));

    let json_paths = flow_snapshot_scoped(&f, Lang::En, 3);
    assert!(!json_paths.contains("https://example.com/v1"));
    assert!(!json_paths.contains("X-Resp: pong"));
    assert!(json_paths.contains("$.a = 1"));
    assert!(json_paths.contains("$.ok = true"));
}
