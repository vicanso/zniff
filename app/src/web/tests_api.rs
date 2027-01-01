use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::super::http::header_end;
use super::super::hub_ops::override_from;
use super::super::{WebPrefs, WebServer};
use super::{body_of, exchange, post, refused, reserve_port};
use crate::ca::Ca;
use crate::proxy::{Hub, new_desktop_hub};
use crate::session::{self, Direction, Protocol, RelayDraft};

async fn spawn_hello_origin() -> SocketAddr {
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0_u8; 4096];
        let _ = sock.read(&mut buf).await;
        let body = b"hello-web";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(resp.as_bytes()).await;
        let _ = sock.write_all(body).await;
    });
    origin_addr
}

#[tokio::test]
async fn console_stays_up_and_proxies_only_while_started() {
    let dir = std::env::temp_dir().join(format!("zniff-web-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub.clone(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let web = server.addr();
    let capture = SocketAddr::from((Ipv4Addr::LOCALHOST, capture_port));

    let (status, page) = exchange(
        web,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(page.contains("开始"), "{page}");
    assert!(page.contains("api/capture"), "{page}");
    assert!(!page.contains("zniff-ca.crt"), "{page}");
    let (status, english) = exchange(
        web,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept-Language: en\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(english.contains("Start"), "{english}");

    let (status, state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(state.contains("\"capturing\":false"), "{state}");
    assert!(refused(capture).await);

    assert_eq!(
        exchange(
            web,
            "CONNECT beta.test:443 HTTP/1.1\r\nHost: beta.test:443\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        403
    );
    assert_eq!(
        exchange(
            web,
            "GET http://beta.test/secret HTTP/1.1\r\nHost: beta.test\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        403
    );
    let (status, text) = exchange(
        web,
        "POST /api/capture HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 411, "{text}");
    assert_eq!(hub.with_session(|session| session.len()), 0);
    let (status, empty) = exchange(
        web,
        "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{empty}");
    let empty_json: Value = serde_json::from_str(body_of(&empty)).unwrap();
    assert_eq!(empty_json["total"], 0, "{empty}");
    assert_eq!(empty_json["flows"].as_array().map(Vec::len), Some(0));

    let (status, started) = post(web, "/api/capture", r#"{"on":true}"#).await;
    assert_eq!(status, 200, "{started}");
    assert!(started.contains("\"capturing\":true"), "{started}");
    assert!(started.contains(&capture.to_string()), "{started}");

    let origin_addr = spawn_hello_origin().await;
    let (status, proxied) = exchange(
        capture,
        &format!(
            "GET http://{origin_addr}/hi HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200, "{proxied}");
    assert!(proxied.contains("hello-web"), "{proxied}");

    let (status, flows) = exchange(
        web,
        "GET /api/flows?filter=path:/hi HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{flows}");
    let listed: Value = serde_json::from_str(body_of(&flows)).unwrap();
    assert_eq!(listed["total"], 1, "{flows}");
    let id = listed["flows"][0]["id"].as_u64().unwrap();
    let (status, detail) = exchange(
        web,
        &format!("GET /api/flows/{id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200, "{detail}");
    assert!(body_of(&detail).contains("hello-web"), "{detail}");

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn console_lists_relayed_flows_and_toggles_capture_cleanly() {
    let dir = std::env::temp_dir().join(format!("zniff-web-toggle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub.clone(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let web = server.addr();
    let capture = SocketAddr::from((Ipv4Addr::LOCALHOST, capture_port));

    let (status, started) = post(web, "/api/capture", r#"{"on":true}"#).await;
    assert_eq!(status, 200, "{started}");
    assert!(started.contains("\"capturing\":true"));

    let (status, install) = exchange(
        capture,
        "GET /zniff HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{install}");
    assert!(install.contains("zniff-ca.crt"), "{install}");

    let share = "550e8400-e29b-41d4-a716-446655440000";
    hub.with_session(|session| {
        session.sync_relay_share(
            share,
            vec![RelayDraft {
                remote_id: 3,
                protocol: Protocol::Http11,
                method: "GET".into(),
                host: "beta.test".into(),
                path: "/relayed".into(),
                url: "http://beta.test/relayed".into(),
                status: Some(200),
                error: None,
                request_headers: Vec::new(),
                response_headers: Vec::new(),
                request_body: Vec::new(),
                response_body: b"from-relay".to_vec(),
                request_bytes: 0,
                response_bytes: 10,
                ttfb: None,
                total: Some(Duration::from_millis(4)),
                comment: String::new(),
                rule_hit: String::new(),
                messages: Vec::new(),
            }],
        );
    });
    let (status, relayed) = exchange(
        web,
        "GET /api/flows?filter=host:beta.test HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{relayed}");
    assert!(body_of(&relayed).contains("550e8400"), "{relayed}");

    let (status, cleared) = post(web, "/api/clear", "{}").await;
    assert_eq!(status, 200, "{cleared}");
    assert!(cleared.contains("\"flows\":0"), "{cleared}");
    assert!(cleared.contains("\"capturing\":true"), "{cleared}");

    let (status, stopped) = post(web, "/api/capture", r#"{"on":false}"#).await;
    assert_eq!(status, 200, "{stopped}");
    assert!(stopped.contains("\"capturing\":false"), "{stopped}");
    assert!(refused(capture).await);
    assert_eq!(
        exchange(
            web,
            "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        200
    );

    let (status, again) = post(web, "/api/capture", r#"{"on":true}"#).await;
    assert_eq!(status, 200, "{again}");
    assert!(again.contains("\"capturing\":true"), "{again}");
    drop(server);
    assert!(refused(capture).await);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn capture_bind_failure_leaves_the_console_up() {
    let dir = std::env::temp_dir().join(format!("zniff-web-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        port,
    )
    .unwrap();
    let (status, body) = post(server.addr(), "/api/capture", r#"{"on":true}"#).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("\"capturing\":false"), "{body}");
    assert!(body.contains("\"error\":"), "{body}");
    assert!(!body.contains("\"error\":\"\""), "{body}");
    let (status, page) = exchange(
        server.addr(),
        "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{page}");
    drop(held);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn hub_set_rules_stays_on_the_server_and_capture_stays_closed() {
    let dir = std::env::temp_dir().join(format!("zniff-web-hub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let capture = SocketAddr::from((Ipv4Addr::LOCALHOST, capture_port));
    let (status, body) = post(
        server.addr(),
        "/api/hub",
        r#"{"op":"set_rules","text":"delay example.test / 1ms"}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("delay example.test / 1ms"), "{body}");
    assert!(body.contains("\"capturing\":false"), "{body}");
    assert!(refused(capture).await);
    let (status, state) = exchange(
        server.addr(),
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert!(
        body_of(&state).contains("delay example.test / 1ms"),
        "{state}"
    );
    let (status, unknown) = post(server.addr(), "/api/hub", r#"{"op":"nope"}"#).await;
    assert_eq!(status, 400, "{unknown}");
    drop(server);
    assert!(refused(capture).await);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn hub_set_rules_reports_save_error_when_config_is_broken() {
    let dir = std::env::temp_dir().join(format!("zniff-web-broken-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let broken_toml = "listen_port = 8883\nrules = \"\"\"\nheader 127.0.0.1/echo req set X-Win \"C:\\Users\\me\\a.json\"\n\"\"\"\n";
    let cfg_path = crate::config::config_path_for(&dir, false);
    std::fs::write(&cfg_path, broken_toml).unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let prefs = WebPrefs {
        config_dir: Some(dir.clone()),
        dev_mode: false,
        ..WebPrefs::default()
    };
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
        None,
        prefs,
    )
    .unwrap();

    let (status, body) = post(
        server.addr(),
        "/api/hub",
        r#"{"op":"set_rules","text":"cors test.example.com"}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("cors test.example.com"), "{body}");
    assert!(body.contains("\"save_error\":"), "{body}");
    assert!(
        body.contains("\"warning\":\"Failed to persist config to disk:"),
        "{body}"
    );
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), broken_toml);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

fn seed_parity_flows(hub: &Arc<Hub>, raw_req: &[u8], raw_res: &[u8]) -> u64 {
    hub.with_session(|session| {
        let id = session.open(session::FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "img.example.test".into(),
            path: "/icon.png".into(),
            url: "https://img.example.test/icon.png".into(),
            request_headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        });
        session.set_conn_info(
            id,
            session::ConnInfo {
                dns_ms: Some(3),
                tcp_ms: Some(9),
                tls_ms: Some(14),
                reused: false,
                server_addr: "93.184.216.34:443".into(),
                tls_version: "TLSv1.3".into(),
                client_cert: String::new(),
                dialed_before_start: true,
            },
        );
        session.set_rule_hit_details(
            id,
            "header",
            vec![session::RuleHit {
                group_name: Some("api".into()),
                line_no: 2,
                verb: "header".into(),
            }],
        );
        session.append_body(id, Direction::Request, raw_req);
        session.set_response(
            id,
            200,
            vec![("Content-Type".into(), "image/png".into())],
            Some(Protocol::Http2),
        );
        session.append_body(id, Direction::Response, raw_res);
        session.set_encoding_error(id, Direction::Response, "trailing garbage");
        session.mark_finished(id);
        let other = session.open(session::FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "other.example.test".into(),
            path: "/ping".into(),
            url: "http://other.example.test/ping".into(),
            request_headers: vec![("Authorization".into(), "Bearer top-secret".into())],
        });
        session.set_response(other, 204, Vec::new(), None);
        session.mark_finished(other);
        id
    })
}

#[tokio::test]
async fn binary_bodies_and_filtered_flow_lists_roundtrip() {
    let dir = std::env::temp_dir().join(format!("zniff-web-bin-detail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let raw_req = vec![0x00, 0xff, 0x89, b'R', b'E', b'Q'];
    let raw_res = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00];
    let flow_id = seed_parity_flows(&hub, &raw_req, &raw_res);

    let initial_cfg = crate::config::Config::default_for(false);
    let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();

    let (status, list_raw) = exchange(
        web,
        "GET /api/flows?filter=host:img.example.test HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{list_raw}");
    let listed: Value = serde_json::from_str(body_of(&list_raw)).unwrap();
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["session_total"], 2);
    assert_eq!(listed["flows"][0]["rule_hit"], "header");
    assert_eq!(
        listed["flows"][0]["rule_hits"],
        json!([{ "group": "api", "line": 2, "verb": "header" }])
    );
    assert!(listed["flows"][0]["response_ms"].as_u64().is_some());
    assert_eq!(listed["flows"][0]["conn_info"]["tls_version"], "TLSv1.3");
    assert_eq!(listed["flows"][0]["conn_info"]["dns_ms"], 3);

    let (status, detail_raw) = exchange(
        web,
        &format!(
            "GET /api/flows/{flow_id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200, "{detail_raw}");
    let detail: Value = serde_json::from_str(body_of(&detail_raw)).unwrap();
    assert_eq!(detail["request_binary"], true);
    assert_eq!(detail["response_binary"], true);
    assert_eq!(
        session::base64_decode(detail["request_body_b64"].as_str().unwrap()).unwrap(),
        raw_req
    );
    assert_eq!(
        session::base64_decode(detail["response_body_b64"].as_str().unwrap()).unwrap(),
        raw_res
    );
    assert_eq!(detail["response_encoding_error"], "trailing garbage");

    let b64_payload = session::base64_encode(&raw_res);
    let parsed_override = override_from(&json!({
        "method": "POST",
        "url": "http://127.0.0.1:9/bin",
        "body_b64": b64_payload,
    }));
    assert_eq!(parsed_override.body.as_deref(), Some(raw_res.as_slice()));

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn profile_prefs_sync_and_redacted_exports_roundtrip() {
    let dir = std::env::temp_dir().join(format!("zniff-web-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let raw_req = vec![0x00, 0xff, 0x89, b'R', b'E', b'Q'];
    let raw_res = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00];
    let _flow_id = seed_parity_flows(&hub, &raw_req, &raw_res);

    let initial_cfg = crate::config::Config::default_for(false);
    let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();

    let sync_req = json!({
        "op": "sync_profiles",
        "active_profile": "Staging",
        "saved_profiles": [{
            "name": "Staging",
            "filter": "host:img.example.test",
            "bypass_hosts": "internal.local",
            "rules": "delay img.example.test / 5ms",
            "upstream_proxy": "",
            "rules_enabled": true,
            "breaks_enabled": false,
            "show_tunnel_failures": true
        }]
    })
    .to_string();
    assert_eq!(post(web, "/api/hub", &sync_req).await.0, 200);
    let (status, selected_state) = post(
        web,
        "/api/hub",
        r#"{"op":"select_profile","name":"staging"}"#,
    )
    .await;
    assert_eq!(status, 200, "{selected_state}");
    let state_json: Value = serde_json::from_str(body_of(&selected_state)).unwrap();
    assert_eq!(state_json["prefs"]["active_profile"], "Staging");
    assert_eq!(state_json["prefs"]["filter"], "host:img.example.test");
    assert_eq!(state_json["prefs"]["breaks_enabled"], false);
    assert_eq!(state_json["prefs"]["show_tunnels"], true);

    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_redact","on":true,"fields":"x-extra"}"#
        )
        .await
        .0,
        200
    );

    let persisted = crate::config::load_mode(&dir, false);
    assert_eq!(persisted.active_profile, "Staging");
    assert_eq!(persisted.saved_profiles.len(), 1);
    assert!(persisted.redact_export);

    for (path, expect) in [
        ("/api/export.har", "\"entries\""),
        ("/api/export.html?zh=0", "<html"),
        ("/api/export.openapi.json", "\"openapi\": \"3.0.3\""),
        ("/api/export.openapi.yaml", "openapi: 3.0.3"),
        (
            "/api/export.postman",
            "schema.getpostman.com/json/collection/v2.1.0",
        ),
        ("/api/export.bruno", "meta {"),
        ("/api/export.http", "### #"),
    ] {
        let (status, resp) = exchange(
            web,
            &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200, "{path}: {resp}");
        assert!(!resp.contains("top-secret"), "{path}: {resp}");
        assert!(resp.contains(expect), "{path}: {resp}");
    }

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

fn seed_spilled_and_binary_flows(hub: &Arc<Hub>) -> (u64, u64, String, Vec<u8>) {
    let large_padding = "x".repeat(20 * 1024);
    let json_payload = format!(r#"{{"access_token":"tok_download_123","pad":"{large_padding}"}}"#);
    let bin_payload: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff];

    let (json_id, bin_id) = hub.with_session(|session| {
        let j_id = session.open(session::FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.example.test".into(),
            path: "/v1/token".into(),
            url: "https://api.example.test/v1/token".into(),
            request_headers: Vec::new(),
        });
        session.set_response(
            j_id,
            200,
            vec![(
                "Content-Type".into(),
                "application/json; charset=utf-8".into(),
            )],
            None,
        );
        session.append_body(j_id, Direction::Response, json_payload.as_bytes());
        session.mark_finished(j_id);

        let b_id = session.open(session::FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "cdn.example.test".into(),
            path: "/logo".into(),
            url: "https://cdn.example.test/logo".into(),
            request_headers: Vec::new(),
        });
        session.set_response(b_id, 200, Vec::new(), None);
        session.append_body(b_id, Direction::Response, &bin_payload);
        session.mark_finished(b_id);
        (j_id, b_id)
    });
    (json_id, bin_id, json_payload, bin_payload)
}

#[tokio::test]
async fn flow_body_download_reads_spilled_bytes_and_respects_redaction() {
    let dir = std::env::temp_dir().join(format!(
        "zniff-web-body-{}-{}",
        std::process::id(),
        crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let (json_id, bin_id, json_payload, bin_payload) = seed_spilled_and_binary_flows(&hub);

    let initial_cfg = crate::config::Config::default_for(false);
    let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();

    let (status, resp_raw) = exchange(
        web,
        &format!(
            "GET /api/flows/{json_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200, "{resp_raw}");
    assert!(resp_raw.contains("Content-Type: application/json; charset=utf-8\r\n"));
    assert!(resp_raw.contains(&format!(
        "Content-Disposition: attachment; filename=\"flow-{json_id}.json\"\r\n"
    )));
    assert_eq!(body_of(&resp_raw), json_payload);

    let mut sock = TcpStream::connect(web).await.unwrap();
    sock.write_all(
        format!(
            "GET /api/flows/{bin_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut raw_bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), sock.read_to_end(&mut raw_bytes))
        .await
        .unwrap()
        .unwrap();
    let sep = header_end(&raw_bytes).unwrap();
    let head_str = std::str::from_utf8(&raw_bytes[..sep]).unwrap();
    assert!(head_str.contains("Content-Type: application/octet-stream\r\n"));
    assert!(head_str.contains(&format!(
        "Content-Disposition: attachment; filename=\"flow-{bin_id}.bin\"\r\n"
    )));
    assert_eq!(&raw_bytes[sep..], bin_payload.as_slice());

    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_redact","on":true,"strict":true,"fields":""}"#
        )
        .await
        .0,
        200
    );

    let (status, redacted_json_resp) = exchange(
        web,
        &format!(
            "GET /api/flows/{json_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(!body_of(&redacted_json_resp).contains("tok_download_123"));
    assert!(body_of(&redacted_json_resp).contains("[REDACTED]"));

    let (status, strict_bin_resp) = exchange(
        web,
        &format!(
            "GET /api/flows/{bin_id}/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        body_of(&strict_bin_resp).as_bytes(),
        crate::share::STRICT_REDACTED_BODY
    );
    assert_eq!(
        exchange(
            web,
            "GET /api/flows/999999/body HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        404
    );

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_hub_sets_and_exposes_proxy_auth() {
    let dir = std::env::temp_dir().join(format!("zniff-web-proxy-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub.clone(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let web = server.addr();

    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_proxy_auth","text":"  admin:pass123  "}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(hub.proxy_auth_text(), "admin:pass123");

    let (status, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(state["prefs"]["proxy_auth"], "admin:pass123");

    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_allow_hosts","text":"  api.vicanso.dev\n*.staging.vicanso.dev  "}"#,
        )
        .await
        .0,
        200
    );
    assert_eq!(
        hub.allow_hosts_text(),
        "api.vicanso.dev\n*.staging.vicanso.dev"
    );

    hub.configure_allow_hosts("locked.vicanso.dev", true, true);
    let (status, locked_body) =
        post(web, "/api/hub", r#"{"op":"set_allow_hosts","text":"*"}"#).await;
    assert_eq!(status, 403, "{locked_body}");
    assert_eq!(hub.allow_hosts_text(), "locked.vicanso.dev");

    hub.record_allow_denied("blocked.vicanso.dev");
    hub.record_allow_denied("blocked.vicanso.dev");
    hub.record_allow_denied("other.vicanso.dev");

    let (status, raw_hub) = exchange(
        web,
        "GET /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let hub_status: Value = serde_json::from_str(body_of(&raw_hub)).unwrap();
    assert_eq!(hub_status["allow_hosts"], "locked.vicanso.dev");
    assert_eq!(hub_status["allow_hosts_locked"], true);
    assert_eq!(hub_status["allow_denied_total"], 3);
    assert_eq!(
        hub_status["allow_denied_hosts"],
        json!([["blocked.vicanso.dev", 2], ["other.vicanso.dev", 1]])
    );

    let (status, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(state["prefs"]["allow_hosts"], "locked.vicanso.dev");
    assert_eq!(state["prefs"]["allow_hosts_strict"], true);
    assert_eq!(state["prefs"]["allow_hosts_locked"], true);
    assert_eq!(state["allow_denied_total"], 3);
    assert_eq!(
        state["allow_denied_hosts"],
        json!([["blocked.vicanso.dev", 2], ["other.vicanso.dev", 1]])
    );

    assert_eq!(
        post(web, "/api/hub", r#"{"op":"reset_allow_denied"}"#)
            .await
            .0,
        200
    );
    assert_eq!(hub.allow_denied_summary().total, 0);
    let (status, raw_hub_after) = exchange(
        web,
        "GET /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let hub_after: Value = serde_json::from_str(body_of(&raw_hub_after)).unwrap();
    assert_eq!(hub_after["allow_denied_total"], 0);
    assert_eq!(hub_after["allow_denied_hosts"], json!([]));

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_state_lite_omits_static_prefs_and_keeps_runtime_fields() {
    let dir = std::env::temp_dir().join(format!("zniff-web-state-lite-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let web = server.addr();

    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_bypass","text":"localhost\nexample.com"}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        post(
            web,
            "/api/hub",
            r#"{"op":"set_rules","text":"map-local https://a.test/x status=200 body=ok"}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        post(web, "/api/hub", r#"{"op":"set_proxy_auth","text":"u:p"}"#)
            .await
            .0,
        200
    );

    let (status, raw_full) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let full: Value = serde_json::from_str(body_of(&raw_full)).unwrap();
    assert_eq!(full["prefs"]["bypass"], "localhost\nexample.com");
    assert!(full["prefs"].get("rules").is_some());
    assert!(full["prefs"].get("saved_profiles").is_some());
    assert!(full["prefs"].get("profile_history").is_some());

    let (status, raw_lite) = exchange(
        web,
        "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let lite: Value = serde_json::from_str(body_of(&raw_lite)).unwrap();
    assert_eq!(lite["capturing"], false);
    assert!(lite.get("listen_port").is_some());
    assert!(lite.get("generation").is_some());
    assert!(lite.get("session_rev").is_some());
    assert_eq!(lite["error"], "");
    assert_eq!(lite["share_id"], "");
    assert!(lite["paused_queue"].is_array());
    assert_eq!(lite["prefs"]["proxy_auth"], "u:p");
    assert!(lite["prefs"].get("allow_hosts").is_some());
    assert!(lite["prefs"].get("allow_hosts_strict").is_some());
    assert!(lite["prefs"].get("allow_hosts_locked").is_some());
    assert!(lite["prefs"].get("rules_enabled").is_some());
    assert!(lite["prefs"].get("breaks_enabled").is_some());
    assert!(lite["prefs"].get("show_tunnels").is_some());
    assert!(lite["prefs"].get("relay_accept").is_some());
    assert!(lite["prefs"].get("rules").is_none());
    assert!(lite["prefs"].get("bypass").is_none());
    assert!(lite["prefs"].get("upstream").is_none());
    assert!(lite["prefs"].get("saved_profiles").is_none());
    assert!(lite["prefs"].get("profile_history").is_none());
    assert!(lite["prefs"].get("filter").is_none());

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_flows_and_detail_expose_grpc_status_message_and_response_trailers() {
    let dir = std::env::temp_dir().join(format!("zniff-web-grpc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
    let hub = Arc::new(crate::proxy::Hub::new(ca).unwrap());
    let id = hub.with_session(|s| {
        let id = s.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "POST".into(),
            host: "grpc.vicanso.dev".into(),
            path: "/vicanso.Order/Get".into(),
            url: "https://grpc.vicanso.dev/vicanso.Order/Get".into(),
            request_headers: vec![("content-type".into(), "application/grpc".into())],
        });
        s.replace_response(
            id,
            200,
            vec![("content-type".into(), "application/grpc".into())],
            Vec::new(),
        );
        s.set_response_trailers(
            id,
            vec![
                ("grpc-status".into(), "5".into()),
                ("grpc-message".into(), "order%20missing".into()),
            ],
        );
        s.mark_finished(id);
        id
    });

    let capture_port = reserve_port();
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
    )
    .unwrap();
    let web = server.addr();

    let (status, raw_list) = exchange(
        web,
        "GET /api/flows?filter=grpc%3Anot_found HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let list_json: Value = serde_json::from_str(body_of(&raw_list)).unwrap();
    assert_eq!(list_json["flows"][0]["id"], id);
    assert_eq!(list_json["flows"][0]["grpc_status"], 5);
    assert_eq!(list_json["flows"][0]["grpc_message"], "order missing");
    assert_eq!(list_json["flows"][0]["is_grpc"], true);

    let req_detail =
        format!("GET /api/flows/{id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let (status, raw_detail) = exchange(web, &req_detail).await;
    assert_eq!(status, 200);
    let detail_json: Value = serde_json::from_str(body_of(&raw_detail)).unwrap();
    assert_eq!(detail_json["grpc_status"], 5);
    assert_eq!(detail_json["grpc_message"], "order missing");
    assert_eq!(detail_json["response_trailers"][0][0], "grpc-status");
    assert_eq!(detail_json["response_trailers"][0][1], "5");

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_live_ws_test_proxy(
    hub: &Arc<crate::proxy::Hub>,
) -> (
    crate::proxy::Capture,
    tokio::net::TcpStream,
    tokio::sync::oneshot::Receiver<Vec<u8>>,
    u64,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let (origin_rx_tx, origin_rx_rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let _ = sock.read(&mut b).await.unwrap();
            head.push(b[0]);
        }
        sock.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = [0u8; 64];
        let n = sock.read(&mut buf).await.unwrap();
        let _ = origin_rx_tx.send(buf[..n].to_vec());
        let mut hold = [0u8; 8];
        let _ = sock.read(&mut hold).await;
    });

    let proxy =
        crate::proxy::Capture::spawn(Arc::clone(hub), "127.0.0.1:0".parse().unwrap()).unwrap();
    let mut client = TcpStream::connect(proxy.addr).await.unwrap();
    let upgrade_req = format!(
        "GET http://{origin_addr}/ws HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    client.write_all(upgrade_req.as_bytes()).await.unwrap();
    let mut resp_head = Vec::new();
    let mut b = [0u8; 1];
    while !resp_head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut b).await.unwrap();
        resp_head.push(b[0]);
    }
    assert!(String::from_utf8_lossy(&resp_head).contains("101"));
    while hub.active_ws_ids().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let ws_id = hub.active_ws_ids()[0];
    (proxy, client, origin_rx_rx, ws_id)
}

#[tokio::test]
async fn web_state_and_hub_expose_active_ws_ids_and_inject_live_ws_frames() {
    use tokio::io::AsyncReadExt;

    let dir = std::env::temp_dir().join(format!("zniff-web-ws-send-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
    let hub = Arc::new(crate::proxy::Hub::new(ca).unwrap());
    let (proxy, mut client, origin_rx_rx, ws_id) = spawn_live_ws_test_proxy(&hub).await;

    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy.addr.port(),
    )
    .unwrap();
    let web = server.addr();

    let (status, raw_state) = exchange(
        web,
        "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let state_json: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(state_json["active_ws_ids"], json!([ws_id]));

    let post_hub = |body: Value| {
        let payload = serde_json::to_string(&body).unwrap();
        format!(
            "POST /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        )
    };
    let (status1, _) = exchange(
        web,
        &post_hub(json!({
            "op": "ws_send",
            "id": ws_id,
            "direction": "to_server",
            "opcode": "text",
            "data": "hello-web"
        })),
    )
    .await;
    assert_eq!(status1, 200);
    let origin_bytes = origin_rx_rx.await.unwrap();
    assert_eq!(
        crate::ws::FrameFeed::default().push(&origin_bytes)[0].payload,
        b"hello-web"
    );

    let (status2, _) = exchange(
        web,
        &post_hub(json!({
            "op": "ws_send",
            "id": ws_id,
            "direction": "to_client",
            "opcode": "binary",
            "hex": "deadbeef"
        })),
    )
    .await;
    assert_eq!(status2, 200);
    let mut client_frame = [0u8; 6];
    client.read_exact(&mut client_frame).await.unwrap();
    assert_eq!(client_frame, [0x82, 0x04, 0xde, 0xad, 0xbe, 0xef]);

    let (status3, _) = exchange(
        web,
        &post_hub(json!({
            "op": "ws_send",
            "id": ws_id,
            "direction": "to_server",
            "opcode": "binary",
            "hex": "abc"
        })),
    )
    .await;
    assert_eq!(status3, 400);

    drop(client);
    drop(server);
    proxy.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
