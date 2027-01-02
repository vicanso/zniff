use std::time::{SystemTime, UNIX_EPOCH};

use super::format::share_body;
use super::*;
use crate::session::Direction;

#[test]
fn share_paths_accept_only_the_id() {
    let id = "550e8400-e29b-41d4-a716-446655440000";
    assert!(valid_id(id));
    assert_eq!(
        parse_share_path(&format!("/s/{id}")),
        Some((id.into(), SharePath::Page))
    );
    assert_eq!(
        parse_share_path(&format!("/s/{id}/flows.json")),
        Some((id.into(), SharePath::Data { since: None }))
    );
    assert_eq!(
        parse_share_path(&format!("/s/{id}/flows.json?since=42")),
        Some((id.into(), SharePath::Data { since: Some(42) }))
    );
    assert_eq!(
        parse_share_path(&format!("/s/{id}/flows/7.json")),
        Some((id.into(), SharePath::FlowBody(7)))
    );
    assert!(parse_share_path("/s/not-a-uuid").is_none());
    assert!(parse_share_path("/zniff").is_none());
    assert!(parse_share_path(&format!("http://example.com/s/{id}")).is_none());
}

#[test]
fn grant_ends_at_the_deadline() {
    let share = LiveShare {
        id: "550e8400-e29b-41d4-a716-446655440000".into(),
        expires: UNIX_EPOCH + std::time::Duration::from_secs(100),
        filter: "header:cookie".into(),
        redact: RedactOptions::default(),
    };
    assert!(grant_ok(
        &share,
        &share.id,
        UNIX_EPOCH + std::time::Duration::from_secs(99)
    ));
    assert!(!grant_ok(
        &share,
        &share.id,
        UNIX_EPOCH + std::time::Duration::from_secs(100)
    ));
    assert!(!grant_ok(&share, "other", UNIX_EPOCH));
}

#[test]
fn page_escapes_a_script_in_the_body() {
    let json = document_from_body("</script><script>alert(1)</script>");
    let html = page(&json, "", true);
    assert!(!html.contains("</script><script>"), "{html}");
    assert!(html.contains("\\u003c"));
}

fn document_from_body(body: &str) -> String {
    let doc = ShareDoc {
        expires: 0,
        filter: String::new(),
        redacted: false,
        omitted: 0,
        rev: 1,
        incremental: false,
        ids: vec![1],
        flows: vec![ShareFlow {
            id: 1,
            method: "GET".into(),
            status: Some(200),
            protocol: "HTTP/1.1".into(),
            host: "example.test".into(),
            path: "/".into(),
            url: "http://example.test/".into(),
            started: "00:00:00.000".into(),
            gap: "0 ms".into(),
            elapsed: "10 ms".into(),
            size: "12 B".into(),
            response_bytes: 12,
            ttfb_ms: Some(4),
            total_ms: Some(10),
            request_headers: vec![("Cookie".into(), "<script>".into())],
            response_body: body.into(),
            ..ShareFlow::default()
        }],
    };
    serde_json::to_string(&doc).unwrap()
}

#[test]
fn redact_sse_event_stream_sanitizes_data_before_extracting_messages() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http2,
        method: "GET".into(),
        host: "stream.example.com".into(),
        path: "/v1/events".into(),
        url: "https://stream.example.com/v1/events".into(),
        request_headers: vec![],
    });
    session.set_response(
        id,
        200,
        vec![(
            "Content-Type".into(),
            "text/event-stream; charset=utf-8".into(),
        )],
        None,
    );
    let sse_raw = concat!(
        "event: auth\n",
        "id: 1\n",
        "data: {\"access_token\":\"tok_live_123\",\"user\":\"alice\"}\n\n",
        "event: redirect\n",
        "data: https://app.example.com/cb?api_key=key_999&ok=1\n\n",
        "event: multiline\n",
        "data: {\n",
        "data:   \"secret\": \"multi_sec\",\n",
        "data:   \"step\": 2\n",
        "data: }\n\n",
        "data: [DONE]\n\n"
    );
    session.append_body(id, Direction::Response, sse_raw.as_bytes());
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "");
    let (sanitized, rep) = redact_flow(&flow, &opts);
    assert_eq!(rep.redacted_body_fields, 3);
    assert!(!rep.unsanitizable_res_body);

    let body_text = std::str::from_utf8(&sanitized.response_body).unwrap();
    assert!(!body_text.contains("tok_live_123"), "{body_text}");
    assert!(!body_text.contains("key_999"), "{body_text}");
    assert!(!body_text.contains("multi_sec"), "{body_text}");
    assert!(body_text.contains("data: [DONE]"), "{body_text}");

    let doc_json = document_with_redact(std::slice::from_ref(&flow), SystemTime::now(), "", &opts);
    assert!(!doc_json.contains("tok_live_123"), "{doc_json}");
    assert!(!doc_json.contains("key_999"), "{doc_json}");
    assert!(!doc_json.contains("multi_sec"), "{doc_json}");
    let parsed_doc: InboundShare = parse_inbound_share(doc_json.as_bytes()).unwrap();
    assert_eq!(parsed_doc.flows.len(), 1);
    assert!(
        parsed_doc.flows[0]
            .messages
            .iter()
            .any(|m| m.contains("[REDACTED]") && m.contains("alice")),
        "messages: {:?}",
        parsed_doc.flows[0].messages
    );

    let body_doc = flow_body_document_with_redact(&flow, &opts);
    assert!(!body_doc.contains("tok_live_123"), "{body_doc}");
    assert!(!body_doc.contains("multi_sec"), "{body_doc}");

    let (sanitized2, rep2) = redact_flow(&sanitized, &opts);
    assert_eq!(rep2.total_redacted(), 0);
    assert_eq!(sanitized2.response_body, sanitized.response_body);
}

#[test]
fn share_page_js_supports_note_graphql_op_messages_body_and_comment_search() {
    let html = page("{\"flows\":[]}", "", false);
    assert!(html.contains("function extractGraphqlOps(flow) {"));
    assert!(html.contains("tok.startsWith(\"note:\") || tok.startsWith(\"comment:\")"));
    assert!(html.contains(
        "tok.startsWith(\"op:\") || tok.startsWith(\"gql:\") || tok.startsWith(\"operation:\")"
    ));
    assert!(html.contains("flow.messages || []"));
    assert!(html.contains("host.includes(p) || path.includes(p) || comment.includes(p)"));
}

#[test]
fn share_document_includes_rich_parity_fields_and_stays_inbound_compatible() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::WebSocket,
        method: "POST".into(),
        host: "api.example.com".into(),
        path: "/graphql".into(),
        url: "https://api.example.com/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    session.set_client_ip(id, "127.0.0.1 (curl)");
    session.set_conn_info(
        id,
        crate::session::ConnInfo {
            dns_ms: Some(12),
            tcp_ms: Some(18),
            tls_ms: Some(25),
            reused: false,
            server_addr: "93.184.216.34:443".into(),
            tls_version: "TLSv1.3".into(),
            client_cert: String::new(),
            dialed_before_start: false,
        },
    );
    session.set_comment(id, "checkout step");
    session.set_rule_hit(id, "map-local 200");
    session.append_body(
        id,
        Direction::Request,
        br#"{"operationName":"GetUserProfile","query":"query GetUserProfile($id: ID!) { user(id: $id) { id } }","variables":{"id":"42"}}"#,
    );
    session.set_response(
        id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    session.append_body(id, Direction::Response, br#"{"data":{"user":{"id":"42"}}}"#);
    for idx in 0..205 {
        let dir = if idx % 2 == 0 {
            Direction::Request
        } else {
            Direction::Response
        };
        let kind = match idx % 3 {
            0 => "文本",
            1 => "二进制",
            _ => "Ping",
        };
        session.add_message(id, dir, kind, format!("frame-{idx}"));
    }
    session.mark_finished(id);

    let mut flow = session.hydrated(id).unwrap();
    flow.pinned = true;
    flow.set_flow_color(Some(crate::session::FlowColor::Green));
    flow.response_at = Some(flow.started + std::time::Duration::from_millis(90));
    flow.finished_at = Some(flow.started + std::time::Duration::from_millis(120));

    let doc_str = document_with_redact(
        std::slice::from_ref(&flow),
        SystemTime::now(),
        "",
        &RedactOptions::default(),
    );
    let doc_val: serde_json::Value = serde_json::from_str(&doc_str).unwrap();
    let f = &doc_val["flows"][0];
    assert_eq!(f["client_ip"], "127.0.0.1 (curl)");
    assert_eq!(f["pinned"], true);
    assert_eq!(f["color"], "green");
    assert_eq!(f["graphql_op"], "GetUserProfile");
    assert_eq!(f["request_body_kind"], "graphql");
    assert_eq!(f["response_body_kind"], "json");
    assert_eq!(f["conn_info"]["reused"], false);
    assert_eq!(f["conn_info"]["tls_version"], "TLSv1.3");
    assert_eq!(f["conn_info"]["server_addr"], "93.184.216.34:443");
    assert_eq!(f["conn_info"]["dns_ms"], 12);
    assert_eq!(f["conn_info"]["tcp_ms"], 18);
    assert_eq!(f["conn_info"]["tls_ms"], 25);
    assert_eq!(f["conn_info"]["wait_ms"], 35);
    assert_eq!(f["conn_info"]["download_ms"], 30);
    assert_eq!(f["messages"].as_array().unwrap().len(), 200);
    assert_eq!(f["message_items"].as_array().unwrap().len(), 200);
    assert_eq!(f["messages_truncated"], true);
    assert_eq!(f["message_items"][0]["dir"], "up");
    assert_eq!(f["message_items"][0]["kind"], "text");
    assert_eq!(f["message_items"][1]["dir"], "down");
    assert_eq!(f["message_items"][1]["kind"], "binary");
    assert_eq!(f["message_items"][2]["kind"], "control");

    let inbound = parse_inbound_share(doc_str.as_bytes()).expect("valid InboundShare");
    assert_eq!(inbound.flows.len(), 1);
    let html = page(&doc_str, "", false);
    assert!(html.contains("\"color\":\"green\""));
    assert!(html.contains("hl-${flowColor}"));
    assert!(html.contains("color-dot c-"));
    assert_eq!(inbound.flows[0].messages.len(), 200);

    let body_str = flow_body_document_with_redact(&flow, &RedactOptions::default());
    let inbound_body = parse_inbound_body(body_str.as_bytes()).expect("valid InboundBody");
    assert_eq!(inbound_body.messages.len(), 200);
    assert!(inbound_body.request_body.contains("GetUserProfile"));
}

fn seed_share_codec_test_flows() -> Vec<Flow> {
    let mut session = crate::session::Session::default();

    let f_msgpack = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "rpc.example.com".into(),
        path: "/login".into(),
        url: "https://rpc.example.com/login".into(),
        request_headers: vec![(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        )],
    });
    session.append_body(
        f_msgpack,
        Direction::Request,
        b"user=alice&password=super_secret_pw",
    );
    let mp_bytes: &[u8] = &[
        0x82, 0xa2, b'o', b'k', 0xc3, 0xac, b'a', b'c', b'c', b'e', b's', b's', b'_', b't', b'o',
        b'k', b'e', b'n', 0xad, b'm', b'p', b'_', b's', b'e', b'c', b'r', b'e', b't', b'_', b'1',
        b'2', b'3',
    ];
    session.set_response(
        f_msgpack,
        200,
        vec![("Content-Type".into(), "application/x-msgpack".into())],
        None,
    );
    session.append_body(f_msgpack, Direction::Response, mp_bytes);
    session.mark_finished(f_msgpack);

    let f_pb = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http2,
        method: "POST".into(),
        host: "grpc.example.com".into(),
        path: "/pkg.Svc/Call".into(),
        url: "https://grpc.example.com/pkg.Svc/Call".into(),
        request_headers: vec![("Content-Type".into(), "application/grpc".into())],
    });
    let grpc_frame: &[u8] = &[
        0x00, 0x00, 0x00, 0x00, 0x07, 0x0a, 0x05, b'h', b'e', b'l', b'l', b'o',
    ];
    session.set_response(
        f_pb,
        200,
        vec![("Content-Type".into(), "application/grpc+proto".into())],
        None,
    );
    session.append_body(f_pb, Direction::Response, grpc_frame);
    session.mark_finished(f_pb);

    let f_png = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "cdn.example.com".into(),
        path: "/dot.png".into(),
        url: "https://cdn.example.com/dot.png".into(),
        request_headers: vec![],
    });
    let mut png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x08,
    ];
    png_bytes.extend_from_slice(&[0u8; 12]);
    session.set_response(
        f_png,
        200,
        vec![("Content-Type".into(), "image/png".into())],
        None,
    );
    session.append_body(f_png, Direction::Response, &png_bytes);
    session.mark_finished(f_png);

    let f_svg = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "cdn.example.com".into(),
        path: "/xss.svg".into(),
        url: "https://cdn.example.com/xss.svg".into(),
        request_headers: vec![],
    });
    session.set_response(
        f_svg,
        200,
        vec![("Content-Type".into(), "image/svg+xml".into())],
        None,
    );
    session.append_body(
        f_svg,
        Direction::Response,
        br#"<svg onload="alert(1)"></svg>"#,
    );
    session.mark_finished(f_svg);

    [f_msgpack, f_pb, f_png, f_svg]
        .into_iter()
        .map(|id| session.hydrated(id).unwrap())
        .collect()
}

#[test]
fn share_flow_decodes_protobuf_msgpack_form_hex_and_safe_images_with_redaction() {
    let flows = seed_share_codec_test_flows();

    let redact = RedactOptions::new(true, "");
    let doc_str = document_with_redact(&flows, SystemTime::now(), "", &redact);
    let v: serde_json::Value = serde_json::from_str(&doc_str).unwrap();

    let j_mp = &v["flows"][0];
    assert_eq!(j_mp["request_body_kind"], "form");
    let form_rows = j_mp["request_form_rows"].as_array().unwrap();
    assert!(form_rows.iter().any(|r| r[0] == "user" && r[1] == "alice"));
    assert!(
        form_rows
            .iter()
            .any(|r| r[0] == "password" && r[1] == "[REDACTED]")
    );
    assert_eq!(j_mp["response_body_kind"], "msgpack");
    let mp_pretty = j_mp["response_body_pretty"].as_str().unwrap();
    assert!(mp_pretty.contains("\"ok\": true"), "{mp_pretty}");
    assert!(mp_pretty.contains("[REDACTED]"), "{mp_pretty}");
    assert!(!mp_pretty.contains("mp_secret_123"), "{mp_pretty}");

    let j_pb = &v["flows"][1];
    assert_eq!(j_pb["response_body_kind"], "protobuf");
    assert!(
        j_pb["response_body_pretty"]
            .as_str()
            .unwrap()
            .contains("hello")
    );
    assert!(!j_pb["response_hex_b64"].as_str().unwrap().is_empty());

    let j_png = &v["flows"][2];
    assert_eq!(j_png["response_body_kind"], "image");
    assert!(
        j_png["response_image_data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert_eq!(j_png["response_image_dims"], serde_json::json!([16, 8]));

    let j_svg = &v["flows"][3];
    assert!(j_svg.get("response_image_data_url").is_none());

    let strict = RedactOptions::new(true, "@strict");
    let strict_str = document_with_redact(&flows, SystemTime::now(), "", &strict);
    let sv: serde_json::Value = serde_json::from_str(&strict_str).unwrap();
    assert!(sv["flows"][2].get("response_image_data_url").is_none());
    assert!(sv["flows"][2].get("response_hex_b64").is_none());
    assert!(!strict_str.contains("mp_secret_123"));
}

#[test]
fn share_spilled_and_evicted_bodies_serialize_cleanly() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "spill.example.com".into(),
        path: "/upload".into(),
        url: "https://spill.example.com/upload".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    let big_json = format!("{{\"payload\":\"{}\"}}", "a".repeat(24 * 1024));
    session.append_body(id, Direction::Request, big_json.as_bytes());
    session.set_response(id, 200, vec![], None);
    session.mark_finished(id);

    let raw_flow = session.get(id).unwrap().clone();
    assert!(raw_flow.request_spill.is_some());
    let lazy_doc = document_since_with_redact(
        std::slice::from_ref(&raw_flow),
        SystemTime::now(),
        "",
        1,
        None,
        &RedactOptions::default(),
    );
    let lv: serde_json::Value = serde_json::from_str(&lazy_doc).unwrap();
    assert_eq!(lv["flows"][0]["request_body_spilled"], true);
    assert_eq!(lv["flows"][0]["request_body"], "");

    let hydrated = session.hydrated(id).unwrap();
    let body_doc = flow_body_document_with_redact(&hydrated, &RedactOptions::default());
    let bv: serde_json::Value = serde_json::from_str(&body_doc).unwrap();
    assert!(
        bv["request_body_pretty"]
            .as_str()
            .unwrap()
            .contains("\"payload\"")
    );
    assert_eq!(bv["request_raw_len"], big_json.len());
    assert!(!bv["request_hex_b64"].as_str().unwrap().is_empty());

    let mut evicted = raw_flow;
    evicted.set_request_expired(Some(big_json.len()));
    let ev_doc = document_since_with_redact(
        &[evicted],
        SystemTime::now(),
        "",
        2,
        None,
        &RedactOptions::default(),
    );
    let ev: serde_json::Value = serde_json::from_str(&ev_doc).unwrap();
    assert_eq!(ev["flows"][0]["request_body_spilled"], false);
    assert_eq!(ev["flows"][0]["request_expired"], big_json.len());
    assert!(
        ev["flows"][0]["request_body"]
            .as_str()
            .unwrap()
            .contains("reclaimed")
    );
}

#[test]
fn share_page_html_has_parity_controls_and_strict_sandbox_iframe() {
    let html_zh = export_html(&[], "", &RedactOptions::default(), true);
    assert!(html_zh.contains("lang=\"zh-CN\""));
    assert!(html_zh.contains("viewport-fit=cover"));
    assert!(html_zh.contains("safe-area-inset"));
    assert!(html_zh.contains("--fg-muted: #98989d"));
    assert!(html_zh.contains("--fg-muted: #6e6e73"));
    assert!(html_zh.contains("backdrop-filter: blur(20px) saturate(180%)"));
    assert!(html_zh.contains("prefers-reduced-transparency: reduce"));
    assert!(html_zh.contains("prefers-contrast: more"));
    assert!(html_zh.contains("initTouchSheetGestures"));
    assert!(html_zh.contains("id=\"theme-seg\""));
    assert!(html_zh.contains("id=\"lang-seg\""));
    assert!(html_zh.contains("id=\"summary-btn\""));
    assert!(html_zh.contains("id=\"seq-top-btn\""));
    assert!(html_zh.contains("id=\"sub-filter-input\""));
    assert!(html_zh.contains("id=\"merge-sub-btn\""));
    assert!(html_zh.contains("id=\"facet-btn\""));
    assert!(html_zh.contains("id=\"col-btn\""));
    assert!(html_zh.contains("function buildFetch(flow)"));
    assert!(html_zh.contains("function buildPythonRequests(flow)"));
    assert!(html_zh.contains("function buildRustReqwest(flow)"));
    assert!(html_zh.contains("function buildGoHttp(flow)"));
    assert!(html_zh.contains("function buildTsInterface(flow)"));
    assert!(html_zh.contains("function buildRustStruct(flow)"));
    assert!(html_zh.contains("function annotateValue(rawVal)"));
    assert!(html_zh.contains("function formatHexDump(b64, cols)"));
    assert!(html_zh.contains("sandbox=\"\" referrerpolicy=\"no-referrer\""));
    assert!(!html_zh.contains("allow-scripts"));
    assert!(!html_zh.contains("allow-same-origin"));

    let html_en = page(
        "{\"flows\":[]}",
        "/s/550e8400-e29b-41d4-a716-446655440000/flows.json",
        false,
    );
    assert!(html_en.contains("lang=\"en\""));
    assert!(html_en.contains("const DEFAULT_ZH = false;"));
}

#[test]
fn share_page_js_uses_rev_incremental_ids_protocol_and_rust_keyword_escapes() {
    let html = page(
        "{\"flows\":[]}",
        "/s/550e8400-e29b-41d4-a716-446655440000/flows.json",
        true,
    );
    assert!(html.contains("function applyShareUpdate(prevData, next)"));
    assert!(html.contains("function matchHeaderTerm(allH, raw)"));
    assert!(html.contains("splitPair(\"=\", false) || splitPair(\":\", true)"));
    assert!(html.contains("return hn === name && (!val || hv.includes(val));"));
    assert!(html.contains("token: \"status:4xx|5xx|err\""));
    assert!(html.contains("label: tr(\"出错\", \"Errors\")"));
    assert!(html.contains("state.data.rev"));
    assert!(html.contains("${LIVE}${sep}since=${curRev}"));
    assert!(html.contains("next.incremental"));
    assert!(html.contains("Array.isArray(next.ids)"));
    assert!(html.contains("if (upd.changed) renderAll();"));
    assert!(!html.contains("state.data.seq"));
    assert!(!html.contains("next.seq"));
    assert!(html.contains("id=\"table-colgroup\""));
    assert!(html.contains("const RUST_KEYWORDS = new Set("));
    assert!(html.contains("ident = `r#${ident}`"));
    assert!(html.contains("onlyHostFilter(flow.host)"));
    assert!(html.contains(".code-viewer.hex-dump"));
    assert!(html.contains("w >= 980 ? 32 : 16"));
    assert!(html.contains("prefers-reduced-motion: reduce"));
    assert!(html.contains("execCommand"));
    assert!(html.contains("100dvh"));
}

#[test]
fn html_export_renders_session_marker_rows() {
    let mut session = crate::session::Session::default();
    let m_id = session.add_marker("Start login");
    let flows = vec![session.get(m_id).unwrap().clone()];
    let html = export_html(&flows, "", &RedactOptions::default(), false);
    assert!(html.contains("\"is_marker\":true"));
    assert!(html.contains("Start login"));
    assert!(html.contains("class=\"marker-row\""));
}

#[test]
fn share_body_single_pass_and_page_escaping_behave_accurately() {
    let valid = "你好".repeat(BODY_CHARS + 5);
    let clipped = share_body(valid.as_bytes(), false);
    assert!(clipped.ends_with("\n…"));
    assert_eq!(
        clipped.strip_suffix("\n…").unwrap().chars().count(),
        BODY_CHARS
    );

    let mut mostly_invalid = vec![0xffu8; 100];
    mostly_invalid[..4].copy_from_slice(b"test");
    assert_eq!(share_body(&mostly_invalid, false), "[100 bytes]");

    let (_, pretty, kind, parsed) = super::format::share_body_bundle(
        br#"{"query":"query Viewer { ok }"}"#,
        false,
        None,
        Some("application/json"),
        None,
    );
    assert_eq!(kind, "graphql");
    assert!(parsed.is_some());
    assert!(pretty.contains("Viewer"));

    let escaped = page(
        r#"{"xss":"</script>\u2028"}"#.replace("\\u2028", "\u{2028}").as_str(),
        r#"/s/id/flows.json"a\<b"#,
        false,
    );
    assert!(escaped.contains("\\u003c/script>\\u2028"));
    assert!(escaped.contains("/s/id/flows.json\\\"a\\\\b"));
}
