use super::*;
use crate::session::{Direction, FlowDraft, Session};

#[test]
fn http2_versions_from_chrome_stay_http2() {
    assert_eq!(protocol_from("HTTP/2"), Protocol::Http2);
    assert_eq!(protocol_from("h2"), Protocol::Http2);
    assert_eq!(protocol_from("http/2.0"), Protocol::Http2);
    assert_eq!(protocol_from("HTTP/2.0"), Protocol::Http2);
    assert_eq!(protocol_from("HTTP/1.1"), Protocol::Http11);
}

#[test]
fn round_trip_keeps_method_url_and_json_body() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "example.com".into(),
        path: "/v1?q=1".into(),
        url: "https://example.com/v1?q=1".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    session.append_body(id, Direction::Request, br#"{"a":1}"#);
    session.set_response(
        id,
        201,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    session.append_body(id, Direction::Response, br#"{"ok":true}"#);
    let mut flow = session.get(id).unwrap().clone();
    flow.response_at = Some(flow.started);
    let har = export_har(&[flow]);
    let imported = import_har(&har);
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].method, "POST");
    assert_eq!(imported[0].url, "https://example.com/v1?q=1");
    assert_eq!(imported[0].status, Some(201));
    assert_eq!(imported[0].request_body, br#"{"a":1}"#);
    assert_eq!(imported[0].response_body, br#"{"ok":true}"#);
    assert_eq!(
        imported[0].request_bytes,
        Some(imported[0].request_body.len() as u64)
    );
    assert_eq!(
        imported[0].response_bytes,
        Some(imported[0].response_body.len() as u64)
    );
    assert_eq!(imported[0].response_at, Some(imported[0].started));
    assert_eq!(imported[0].finished_at, Some(imported[0].started));
}

#[test]
fn import_reads_timings_and_body_size() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "example.com".into(),
        path: "/".into(),
        url: "http://example.com/".into(),
        request_headers: Vec::new(),
    });
    session.append_body(id, Direction::Request, b"hi");
    session.append_body(id, Direction::Response, b"ok");
    let mut flow = session.get(id).unwrap().clone();
    flow.response_at = Some(flow.started + Duration::from_millis(15));
    flow.finished_at = Some(flow.started + Duration::from_millis(40));
    flow.comment = "my-flow-note".into();
    let mut har = export_har(&[flow]);
    har["log"]["entries"][0]["request"]["bodySize"] = json!(18);
    har["log"]["entries"][0]["response"]["bodySize"] = json!(4);
    let imported = import_har(&har);
    assert_eq!(imported.len(), 1);
    let started = imported[0].started;
    assert_eq!(
        imported[0]
            .response_at
            .unwrap()
            .duration_since(started)
            .unwrap(),
        Duration::from_millis(15)
    );
    assert_eq!(
        imported[0]
            .finished_at
            .unwrap()
            .duration_since(started)
            .unwrap(),
        Duration::from_millis(40)
    );
    assert_eq!(imported[0].request_bytes, Some(18));
    assert_eq!(imported[0].response_bytes, Some(4));
    assert_eq!(imported[0].request_body, b"hi");
    assert_eq!(imported[0].comment.as_deref(), Some("my-flow-note"));
}

#[test]
fn round_trip_preserves_conn_info_and_phase_timings() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/items".into(),
        url: "https://api.example.com/items".into(),
        request_headers: Vec::new(),
    });
    session.set_conn_info(
        id,
        ConnInfo {
            dns_ms: Some(12),
            tcp_ms: Some(25),
            tls_ms: Some(48),
            reused: false,
            server_addr: "93.184.216.34:443".into(),
            tls_version: "TLS 1.3".into(),
            client_cert: "/certs/client.pem".into(),
            dialed_before_start: true,
        },
    );
    let flow = session.get(id).unwrap().clone();
    let har = export_har(std::slice::from_ref(&flow));
    assert_eq!(har["log"]["entries"][0]["timings"]["dns"], json!(12));
    assert_eq!(har["log"]["entries"][0]["timings"]["connect"], json!(25));
    assert_eq!(har["log"]["entries"][0]["timings"]["ssl"], json!(48));
    assert_eq!(
        har["log"]["entries"][0]["serverIPAddress"],
        json!("93.184.216.34")
    );
    let imported = import_har(&har);
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].conn_info, flow.conn_info);
}

#[test]
fn iso_utc_and_parse_iso_preserve_milliseconds_and_timezones() {
    let ts = UNIX_EPOCH + Duration::from_millis(1_731_295_205_789);
    let formatted = iso_utc(ts);
    assert!(formatted.ends_with(".789Z"), "got {formatted}");
    assert_eq!(parse_iso(&formatted), Some(ts));

    // Same instant expressed in +08:00, -05:00, and +0530
    let utc = parse_iso("2026-11-11T03:20:05.250Z").unwrap();
    let cst = parse_iso("2026-11-11T11:20:05.25+08:00").unwrap();
    let est = parse_iso("2026-11-10T22:20:05.250000-05:00").unwrap();
    let ist = parse_iso("2026-11-11T08:50:05.250+0530").unwrap();
    assert_eq!(cst, utc);
    assert_eq!(est, utc);
    assert_eq!(ist, utc);

    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "example.com".into(),
        path: "/".into(),
        url: "https://example.com/".into(),
        request_headers: Vec::new(),
    });
    let mut flow = session.get(id).unwrap().clone();
    flow.response_at = Some(flow.started);
    let har = export_har(&[flow]);
    assert_eq!(
        har["log"]["creator"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn b64_decode_skips_ascii_whitespace_and_split_url_handles_ipv6() {
    let raw: Vec<u8> = (0u8..96).collect();
    let encoded = crate::session::base64_encode(&raw);
    let wrapped = format!(
        "  {}\r\n\t{}\n {}  ",
        &encoded[..40],
        &encoded[40..80],
        &encoded[80..]
    );
    assert_eq!(
        crate::session::base64_decode(&wrapped).unwrap_or_default(),
        raw
    );

    assert_eq!(
        split_url("https://[::1]:8080/v1/items?a=1"),
        ("::1".into(), "/v1/items?a=1".into())
    );
    assert_eq!(
        split_url("http://user:pw@[2001:db8::1]:9090"),
        ("2001:db8::1".into(), "/".into())
    );
    assert_eq!(
        split_url("https://[fe80::1]?ping=1"),
        ("fe80::1".into(), "/?ping=1".into())
    );
}

#[test]
fn websocket_messages_round_trip_losslessly_across_all_opcodes() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::WebSocket,
        method: "GET".into(),
        host: "ws.example.com".into(),
        path: "/realtime".into(),
        url: "wss://ws.example.com/realtime".into(),
        request_headers: vec![
            ("Upgrade".into(), "websocket".into()),
            ("Connection".into(), "Upgrade".into()),
        ],
    });
    session.set_response(
        id,
        101,
        vec![("Upgrade".into(), "websocket".into())],
        Some(Protocol::WebSocket),
    );
    session.add_message(id, Direction::Request, "文本", r#"{"sub":"ticker"}"#);
    session.add_message(id, Direction::Response, "二进制", "deadbeef");
    session.add_message(id, Direction::Request, "Ping", "hb");
    session.add_message(id, Direction::Response, "Pong", "hb");
    session.add_message(id, Direction::Response, "关闭", "1000 normal closure");

    let mut flow = session.get(id).unwrap().clone();
    let started_ms = UNIX_EPOCH + Duration::from_millis(1_731_295_200_125);
    let response_ms = started_ms + Duration::from_millis(25);
    flow.started = started_ms;
    flow.response_at = Some(response_ms);
    flow.finished_at = Some(started_ms + Duration::from_millis(900));

    let har = export_har(std::slice::from_ref(&flow));
    let ws_arr = har["log"]["entries"][0]["_webSocketMessages"]
        .as_array()
        .expect("_webSocketMessages emitted");
    assert_eq!(ws_arr.len(), 5);
    assert_eq!(ws_arr[0]["type"], json!("send"));
    assert_eq!(ws_arr[0]["opcode"], json!(1));
    assert_eq!(ws_arr[0]["data"], json!(r#"{"sub":"ticker"}"#));
    assert_eq!(ws_arr[0]["time"], json!(1_731_295_200.15));
    assert_eq!(ws_arr[1]["type"], json!("receive"));
    assert_eq!(ws_arr[1]["opcode"], json!(2));
    assert_eq!(ws_arr[2]["opcode"], json!(9));
    assert_eq!(ws_arr[3]["opcode"], json!(10));
    assert_eq!(ws_arr[4]["opcode"], json!(8));

    let imported = import_har(&har);
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].protocol, Protocol::WebSocket);
    assert_eq!(imported[0].status, Some(101));
    assert_eq!(imported[0].messages, flow.messages);
    assert!(!imported[0].messages_truncated);
    assert_eq!(imported[0].message_times, vec![Some(response_ms); 5]);
}

#[test]
fn import_chrome_devtools_websocket_har_caps_at_200_and_marks_ws_protocol() {
    // 1. Chrome DevTools `_webSocketMessages` on a 101 entry + over-200 cap check
    let mut raw_msgs = Vec::with_capacity(205);
    for idx in 0..205u64 {
        let opcode = match idx {
            0 => 1,
            1 => 2,
            2 => 9,
            3 => 10,
            4 => 99, // unknown opcode falls back to "文本"
            204 => 8,
            _ => 1,
        };
        raw_msgs.push(json!({
            "type": if idx % 2 == 0 { "send" } else { "receive" },
            "time": 1_731_295_300.0 + (idx as f64) * 0.010,
            "opcode": opcode,
            "data": format!("frame-{idx}"),
        }));
    }
    let chrome_har = json!({
        "log": {
            "version": "1.2",
            "entries": [
                {
                    "startedDateTime": "2024-11-11T03:21:40.000Z",
                    "time": 5,
                    "request": {
                        "method": "GET",
                        "url": "https://chat.example.com/socket",
                        "httpVersion": "http/1.1",
                        "headers": []
                    },
                    "response": {
                        "status": 101,
                        "statusText": "Switching Protocols",
                        "httpVersion": "http/1.1",
                        "headers": [],
                        "content": { "size": 0, "mimeType": "x-unknown" }
                    },
                    "_webSocketMessages": raw_msgs
                },
                {
                    "startedDateTime": "2024-11-11T03:21:41.000Z",
                    "time": 2,
                    "request": {
                        "method": "GET",
                        "url": "ws://local.example.com:9000/feed",
                        "httpVersion": "HTTP/1.1",
                        "headers": []
                    },
                    "response": {
                        "status": 0,
                        "statusText": "",
                        "httpVersion": "HTTP/1.1",
                        "headers": [],
                        "content": { "size": 0, "mimeType": "" }
                    }
                }
            ]
        }
    });

    let imported = import_har(&chrome_har);
    assert_eq!(imported.len(), 2);

    let first = &imported[0];
    assert_eq!(first.protocol, Protocol::WebSocket);
    assert_eq!(first.messages.len(), 200);
    assert!(first.messages_truncated);
    assert_eq!(
        first.messages[0],
        Message {
            direction: Direction::Request,
            kind: "文本".into(),
            text: "frame-0".into(),
        }
    );
    assert_eq!(
        first.messages[1],
        Message {
            direction: Direction::Response,
            kind: "二进制".into(),
            text: "frame-1".into(),
        }
    );
    assert_eq!(first.messages[2].kind, "Ping");
    assert_eq!(first.messages[3].kind, "Pong");
    assert_eq!(first.messages[4].kind, "文本");
    assert_eq!(
        first.message_times[1],
        Some(UNIX_EPOCH + Duration::from_millis(1_731_295_300_010))
    );
    // Latest frame time (idx=204 -> +2040ms) extends finished_at past the 5ms handshake time
    assert_eq!(
        first.finished_at,
        Some(UNIX_EPOCH + Duration::from_millis(1_731_295_302_040))
    );

    // Entry with `ws://` scheme and status 0 (no `_webSocketMessages` yet) is also marked WebSocket
    assert_eq!(imported[1].protocol, Protocol::WebSocket);
}

#[test]
fn exports_zniff_rules_extension_when_rule_hits_present() {
    let mut session = Session::default();
    let id_hit = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/v1/items".into(),
        url: "https://api.example.com/v1/items".into(),
        request_headers: vec![],
    });
    session.set_rule_hit_details(
        id_hit,
        "header map-local",
        vec![
            crate::session::RuleHit {
                group_name: None,
                line_no: 2,
                verb: "header".into(),
            },
            crate::session::RuleHit {
                group_name: Some("mock-api".into()),
                line_no: 4,
                verb: "map-local".into(),
            },
        ],
    );
    let id_plain = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.example.com".into(),
        path: "/v1/plain".into(),
        url: "https://api.example.com/v1/plain".into(),
        request_headers: vec![],
    });

    let flows = vec![
        session.get(id_hit).unwrap().clone(),
        session.get(id_plain).unwrap().clone(),
    ];
    let exported = export_har(&flows);
    let entries = exported["log"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let rules = entries[0]["_zniffRules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(
        rules[0],
        json!({ "group": null, "line": 2, "verb": "header" })
    );
    assert_eq!(
        rules[1],
        json!({ "group": "mock-api", "line": 4, "verb": "map-local" })
    );
    assert!(entries[1].get("_zniffRules").is_none());
}

#[test]
fn har_round_trips_session_markers() {
    let mut session = crate::session::Session::default();
    let m_id = session.add_marker("开始测登录");
    let f_id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "api.example.com".into(),
        path: "/login".into(),
        url: "https://api.example.com/login".into(),
        request_headers: vec![],
    });
    let flows = vec![
        session.get(m_id).unwrap().clone(),
        session.get(f_id).unwrap().clone(),
    ];
    let exported = export_har(&flows);
    let markers = exported["log"]["_zniffMarkers"].as_array().unwrap();
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0]["label"], "开始测登录");
    let entries = exported["log"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["_zniffMarker"], true);
    assert_eq!(entries[0]["_zniffMarkerLabel"], "开始测登录");

    let imported = import_har(&exported);
    assert_eq!(imported.len(), 2);
    assert_eq!(imported[0].protocol, Protocol::Marker);
    assert_eq!(imported[0].method, "MARK");
    assert_eq!(imported[0].path, "开始测登录");
    assert_eq!(imported[1].protocol, Protocol::Http11);
    assert_eq!(imported[1].path, "/login");
}

#[test]
fn import_ignores_normal_http_status_text_and_round_trips_explicit_error() {
    let doc = json!({
        "log": {
            "version": "1.2",
            "entries": [
                {
                    "startedDateTime": "2026-01-01T00:00:00.000Z",
                    "time": 12,
                    "request": {
                        "method": "GET",
                        "url": "https://api.vicanso.dev/ok",
                        "httpVersion": "HTTP/2",
                        "headers": []
                    },
                    "response": {
                        "status": 200,
                        "statusText": "OK",
                        "httpVersion": "HTTP/2",
                        "headers": [],
                        "content": { "size": 2, "mimeType": "application/json", "text": "{}" }
                    }
                },
                {
                    "startedDateTime": "2026-01-01T00:00:01.000Z",
                    "time": 18,
                    "request": {
                        "method": "GET",
                        "url": "https://api.vicanso.dev/unauth",
                        "httpVersion": "HTTP/1.1",
                        "headers": []
                    },
                    "response": {
                        "status": 401,
                        "statusText": "Unauthorized",
                        "httpVersion": "HTTP/1.1",
                        "headers": [],
                        "content": { "size": 0, "mimeType": "application/json", "text": "" }
                    }
                },
                {
                    "startedDateTime": "2026-01-01T00:00:02.000Z",
                    "time": 25,
                    "request": {
                        "method": "CONNECT",
                        "url": "https://pinned.vicanso.dev/v1/telemetry",
                        "httpVersion": "HTTP/1.1",
                        "headers": []
                    },
                    "response": {
                        "status": 0,
                        "statusText": "证书被拒绝。猜测：该客户端多半做了证书钉扎。",
                        "httpVersion": "HTTP/1.1",
                        "headers": [],
                        "content": { "size": 0, "mimeType": "text/plain", "text": "" }
                    }
                }
            ]
        }
    });
    let imported = import_har(&doc);
    assert_eq!(imported.len(), 3);
    assert_eq!(imported[0].status, Some(200));
    assert_eq!(imported[0].error, None);
    assert_eq!(imported[1].status, Some(401));
    assert_eq!(imported[1].error, None);
    assert_eq!(imported[2].status, None);
    assert!(
        imported[2]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("证书被拒绝")
    );

    // Round-trip a flow with both HTTP status and explicit proxy error via `_error`.
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/partial".into(),
        url: "https://api.vicanso.dev/partial".into(),
        request_headers: vec![],
    });
    session.set_response(id, 200, vec![], None);
    session.set_error(id, "upstream reset mid-stream");
    let exported = export_har(&[session.get(id).unwrap().clone()]);
    assert_eq!(
        exported["log"]["entries"][0]["_error"],
        "upstream reset mid-stream"
    );
    let reimported = import_har(&exported);
    assert_eq!(reimported[0].status, Some(200));
    assert_eq!(
        reimported[0].error.as_deref(),
        Some("upstream reset mid-stream")
    );
}

#[test]
fn exports_and_imports_response_trailers_and_grpc_extensions() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "grpc.vicanso.dev".into(),
        path: "/vicanso.Auth/Verify".into(),
        url: "https://grpc.vicanso.dev/vicanso.Auth/Verify".into(),
        request_headers: vec![("content-type".into(), "application/grpc".into())],
    });
    session.replace_response(
        id,
        200,
        vec![("content-type".into(), "application/grpc".into())],
        Vec::new(),
    );
    session.set_response_trailers(
        id,
        vec![
            ("grpc-status".into(), "16".into()),
            ("grpc-message".into(), "token%20expired".into()),
        ],
    );
    let flow = session.get(id).unwrap().clone();
    let har = export_har(&[flow]);
    let entry = &har["log"]["entries"][0];
    assert_eq!(entry["_grpcStatus"], 16);
    assert_eq!(entry["_grpcStatusName"], "UNAUTHENTICATED");
    assert_eq!(entry["_grpcMessage"], "token expired");
    assert_eq!(entry["response"]["_trailers"][0]["name"], "grpc-status");
    assert_eq!(entry["response"]["_trailers"][0]["value"], "16");

    let reimported = import_har(&har);
    assert_eq!(reimported.len(), 1);
    assert_eq!(
        reimported[0].response_trailers,
        vec![
            ("grpc-status".into(), "16".into()),
            ("grpc-message".into(), "token%20expired".into()),
        ]
    );
}
