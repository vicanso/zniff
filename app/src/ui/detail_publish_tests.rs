use super::*;
use nsh_core::element::{Runtime, create_root};

fn blank_shown() -> Shown {
    Shown {
        phase: signal(Phase::Empty),
        method: signal(String::new()),
        url: signal(String::new()),
        protocol: signal(String::new()),
        rules: signal(String::new()),
        rule_hits: signal(Vec::new()),
        gql_badge: signal(String::new()),
        status: signal(None),
        error: signal(String::new()),
        request_headers: signal(Vec::new()),
        response_headers: signal(Vec::new()),
        request_body: signal(String::new()),
        response_body: signal(String::new()),
        request_body_bytes: signal(0),
        response_body_bytes: signal(0),
        request_hex: signal(Vec::new()),
        response_hex: signal(Vec::new()),
        pane_width: signal(0.0),
        request_language: signal(String::new()),
        response_language: signal(String::new()),
        request_doc: signal(None),
        response_doc: signal(None),
        request_doc_source: signal(None),
        response_doc_source: signal(None),
        req_doc_preview: signal(false),
        res_doc_preview: signal(false),
        request_json: signal(None),
        response_json: signal(None),
        req_json_tree: signal(false),
        res_json_tree: signal(false),
        request_form: signal(Vec::new()),
        request_note: signal(String::new()),
        response_note: signal(String::new()),
        inspect_overview_cards: signal(Vec::new()),
        inspect_req_cards: signal(Vec::new()),
        inspect_res_cards: signal(Vec::new()),
        metrics: signal(String::new()),
        timing_bar: signal(present::TimingBreakdown::default()),
        query: signal(Vec::new()),
        preview: signal(String::new()),
        preview_w: signal(0.0),
        preview_h: signal(0.0),
        image_caption: signal(String::new()),
        pretty: signal(true),
        default_json_tree: signal(false),
        messages: signal(Vec::new()),
        llm_stream: signal(None),
        msg_llm_view: signal(true),
        diff: signal(String::new()),
        diff_old: signal(String::new()),
        diff_new: signal(String::new()),
        diff_baseline_label: signal(String::new()),
        diff_scope: signal(0_u8),
        pinned: signal(false),
        is_marker: signal(false),
        comment: signal(String::new()),
        editing_comment: signal(false),
        repeating: signal(false),
        repeat_count: signal("1".into()),
        repeat_interval: signal("0".into()),
        repeat_concurrency: signal("1".into()),
        req_search: signal(String::new()),
        res_search: signal(String::new()),
        msg_search: signal(String::new()),
        msg_dir: signal(0),
        msg_kind: signal(0),
        relay: signal(String::new()),
        request_offset: signal(0),
        response_offset: signal(0),
        request_window: signal(TextWindow::default()),
        response_window: signal(TextWindow::default()),
        request_full_text: signal(None),
        response_full_text: signal(None),
        req_headers_loading: signal(false),
        res_headers_loading: signal(false),
        req_body_loading: signal(false),
        res_body_loading: signal(false),
        messages_loading: signal(false),
        diff_loading: signal(false),
    }
}

fn seed_metrics_test_flows(hub: &Hub) -> (u64, u64, u64, u64) {
    // 1. Flow with bodies only (wire request_bytes/response_bytes == 0, e.g. imported/synthetic).
    let id_inline = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/api/map-target".into(),
        url: "http://api.vicanso.dev/api/map-target".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    let req_payload = br#"{"hello":"ok"}"#;
    let res_payload = br#"{"mock":true,"source":"map-local","n":42}"#;
    assert_eq!(req_payload.len(), 14);
    assert_eq!(res_payload.len(), 41);
    hub.set_response_for_test(
        id_inline,
        202,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(id_inline, session::Direction::Request, req_payload);
    hub.append_body_bytes_for_test(id_inline, session::Direction::Response, res_payload);
    hub.mark_finished(id_inline);

    // 2. Spilled response (> 16 KB) with wire response_bytes == 0.
    let id_spilled = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "static.vicanso.dev".into(),
        path: "/assets/bundle.js".into(),
        url: "http://static.vicanso.dev/assets/bundle.js".into(),
        request_headers: Vec::new(),
    });
    let spilled_payload = vec![b's'; 20 * 1024];
    hub.set_response_for_test(id_spilled, 200, Vec::new());
    hub.append_body_bytes_for_test(id_spilled, session::Direction::Response, &spilled_payload);
    hub.mark_finished(id_spilled);
    hub.with_session(|s| {
        let f = s.get(id_spilled).unwrap();
        assert_eq!(f.response_bytes, 0);
        assert!(f.response_spill.is_some());
    });

    // 3. Compressed HTTP flow preserves wire bytes in metrics while body bytes shows decoded len.
    let id_wire = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/api/gzip".into(),
        url: "http://api.vicanso.dev/api/gzip".into(),
        request_headers: Vec::new(),
    });
    hub.with_session(|s| {
        s.set_response(id_wire, 200, Vec::new(), None);
        s.add_transfer(id_wire, session::Direction::Response, 200);
        s.append_body(id_wire, session::Direction::Response, &vec![b'g'; 1000]);
    });
    hub.mark_finished(id_wire);

    // 4. Non-HTTP tunnel with 4 KB sampled bodies and larger wire counters keeps full wire sizes.
    let id_tunnel = hub.open(session::FlowDraft {
        protocol: session::Protocol::Tunnel,
        method: "TCP".into(),
        host: "tcp.vicanso.dev".into(),
        path: "tcp.vicanso.dev:9000".into(),
        url: "tcp://tcp.vicanso.dev:9000".into(),
        request_headers: Vec::new(),
    });
    hub.with_session(|s| {
        s.add_transfer(id_tunnel, session::Direction::Request, 5200);
        s.add_transfer(id_tunnel, session::Direction::Response, 5400);
        s.append_body_capped(
            id_tunnel,
            session::Direction::Request,
            &vec![b'q'; 5200],
            session::TUNNEL_SAMPLE_CAP,
        );
        s.append_body_capped(
            id_tunnel,
            session::Direction::Response,
            &vec![b'r'; 5400],
            session::TUNNEL_SAMPLE_CAP,
        );
    });
    hub.mark_finished(id_tunnel);
    (id_inline, id_spilled, id_wire, id_tunnel)
}

#[test]
fn detail_publish_metrics_fall_back_to_req_and_res_bytes_for_synthetic_spilled_and_tunnel() {
    let dir =
        std::env::temp_dir().join(format!("zniff-detail-publish-bytes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).expect("ca"));
    let hub = Arc::new(new_desktop_hub(ca).expect("hub"));
    let (id_inline, id_spilled, id_wire, id_tunnel) = seed_metrics_test_flows(&hub);

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let hub_run = Arc::clone(&hub);
    let (owner, ()) = create_root(move || {
        let shown = blank_shown();

        publish_detail(&shown, &hub_run, Some(id_inline), Lang::Zh, None);
        let metrics = shown.metrics.get();
        assert!(metrics.contains("请求 14 B"), "{metrics}");
        assert!(metrics.contains("响应 41 B"), "{metrics}");
        assert_eq!(shown.response_body_bytes.get(), 41);

        publish_detail(&shown, &hub_run, Some(id_spilled), Lang::Zh, None);
        let metrics = shown.metrics.get();
        assert!(metrics.contains("响应 20.0 KB"), "{metrics}");
        assert_eq!(shown.response_body_bytes.get(), 20 * 1024);

        publish_detail(&shown, &hub_run, Some(id_wire), Lang::Zh, None);
        let metrics = shown.metrics.get();
        assert!(metrics.contains("响应 200 B"), "{metrics}");
        assert_eq!(shown.response_body_bytes.get(), 1000);

        publish_detail(&shown, &hub_run, Some(id_tunnel), Lang::Zh, None);
        let metrics = shown.metrics.get();
        assert!(metrics.contains("请求 5.1 KB"), "{metrics}");
        assert!(metrics.contains("响应 5.3 KB"), "{metrics}");
    });
    owner.dispose();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detail_publish_caches_paged_text_and_defers_doc_until_preview() {
    let dir =
        std::env::temp_dir().join(format!("zniff-detail-publish-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).expect("ca"));
    let hub = Arc::new(new_desktop_hub(ca).expect("hub"));

    let big_json = format!(
        "{{\"pad\":\"{}\",\"needle\":\"vicanso.dev\"}}",
        "x".repeat(BODY_DISPLAY_CAP)
    );
    let id_big = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/big".into(),
        url: "https://api.vicanso.dev/big".into(),
        request_headers: Vec::new(),
    });
    hub.set_response_for_test(
        id_big,
        200,
        vec![("content-type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(id_big, session::Direction::Response, big_json.as_bytes());
    hub.mark_finished(id_big);

    let id_html = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "test.vicanso.dev".into(),
        path: "/doc".into(),
        url: "https://test.vicanso.dev/doc".into(),
        request_headers: Vec::new(),
    });
    hub.set_response_for_test(
        id_html,
        200,
        vec![("content-type".into(), "text/html".into())],
    );
    hub.append_body_bytes_for_test(
        id_html,
        session::Direction::Response,
        b"<h1>Hello Vicanso</h1><p>World</p>",
    );
    hub.mark_finished(id_html);

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let hub_run = Arc::clone(&hub);
    let (owner, ()) = create_root(move || {
        let shown = blank_shown();
        publish_detail(&shown, &hub_run, Some(id_big), Lang::En, None);
        assert!(shown.response_full_text.with(Option::is_some));
        assert!(shown.response_json.with(Option::is_some));
        assert!(
            find_next_body_match_page(shown, true, "vicanso.dev")
                .is_some_and(|off| off >= BODY_DISPLAY_CAP)
        );

        // HTML doc parsing stays skipped while res_doc_preview is false, but doc_source is cached.
        publish_detail(&shown, &hub_run, Some(id_html), Lang::En, None);
        assert!(shown.response_doc_source.with(Option::is_some));
        assert!(shown.response_doc.with(Option::is_none));
        assert!(shown.response_full_text.with(Option::is_none));

        // Enabling preview flag parses doc on publish.
        shown.res_doc_preview.set(true);
        publish_detail(&shown, &hub_run, Some(id_html), Lang::En, None);
        assert!(shown.response_doc.with(Option::is_some));
    });
    owner.dispose();
    let _ = std::fs::remove_dir_all(&dir);
}
