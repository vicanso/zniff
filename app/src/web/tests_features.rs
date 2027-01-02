use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::cli::cli_settings;
use super::super::http::page;
use super::super::routes::set_capture;
use super::super::state_export::{
    cached_lan_info, export_collection_reply, export_html_reply, export_openapi_reply, unix_millis,
};
use super::super::{Slot, WebPrefs, WebServer};
use super::{args, body_of, exchange, post, reserve_port};
use crate::ca::Ca;
use crate::proxy::new_desktop_hub;
use crate::session::{self, Direction};

const LAYOUT_TEST_SCRIPT: &str = r#"
import { Layout, Row, Col, Pane } from "zniff/layout";
export default (ctx: LayoutContext) => (
  <Layout name="Web QA" footer="top">
    {ctx.width < 900 ? (
      <Col>
        <Pane name="flow_list" size="50%" />
        <Pane name="detail" size="1fr" />
      </Col>
    ) : (
      <Row>
        <Pane name="flow_list" size="45%" />
        <Pane name="detail" size="1fr" />
      </Row>
    )}
  </Layout>
);
"#;

async fn spawn_mock_echo_upstream(tag: &'static str) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = vec![0u8; 1024];
            let _ = s.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{tag}",
                tag.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });
    addr
}

#[tokio::test]
async fn web_state_long_poll_waits_when_idle_and_wakes_immediately_on_change() {
    let dir = std::env::temp_dir().join(format!("zniff-web-longpoll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
    )
    .unwrap();
    let addr = server.addr();

    let (status, seed_resp) = exchange(
        addr,
        "GET /api/state?lite=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let seed_json: Value = serde_json::from_str(body_of(&seed_resp)).unwrap();
    let gen0 = seed_json["generation"].as_u64().unwrap();
    let rev0 = seed_json["session_rev"].as_u64().unwrap();

    let idle_start = std::time::Instant::now();
    let (status, idle_resp) = exchange(
        addr,
        &format!(
            "GET /api/state?lite=1&since_gen={gen0}&since_rev={rev0}&wait_ms=150 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    let idle_elapsed = idle_start.elapsed();
    assert_eq!(status, 200);
    assert!(
        idle_elapsed >= Duration::from_millis(80),
        "expected long-poll idle wait >= 80ms, got {idle_elapsed:?}"
    );
    let idle_json: Value = serde_json::from_str(body_of(&idle_resp)).unwrap();
    assert_eq!(idle_json["generation"].as_u64(), Some(gen0));
    assert_eq!(idle_json["session_rev"].as_u64(), Some(rev0));

    let base_receivers = hub.state_receiver_count();
    let req = format!(
        "GET /api/state?lite=1&since_gen={gen0}&since_rev={rev0}&wait_ms=5000 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    );
    let req_task = tokio::spawn(async move { exchange(addr, &req).await });
    let wait_enter_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while hub.state_receiver_count() <= base_receivers
        && std::time::Instant::now() < wait_enter_deadline
    {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(
        hub.state_receiver_count() > base_receivers,
        "long-poll request did not register state watcher in time"
    );
    let wake_start = std::time::Instant::now();
    hub.with_session(|session| {
        session.open(crate::session::FlowDraft {
            method: "GET".into(),
            url: "http://example.com/wake".into(),
            host: "example.com".into(),
            path: "/wake".into(),
            protocol: crate::session::Protocol::Http11,
            request_headers: Vec::new(),
        });
    });
    let (status, wake_resp) = tokio::time::timeout(Duration::from_secs(4), req_task)
        .await
        .expect("long-poll wakeup timed out")
        .unwrap();
    let wake_elapsed = wake_start.elapsed();
    assert_eq!(status, 200);
    assert!(
        wake_elapsed < Duration::from_secs(3),
        "expected long-poll wakeup well below 3000ms, got {wake_elapsed:?}"
    );
    let wake_json: Value = serde_json::from_str(body_of(&wake_resp)).unwrap();
    assert!(wake_json["session_rev"].as_u64().unwrap() > rev0);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_save_inline_mock_writes_body_file_and_exposes_lan_addrs() {
    let dir = std::env::temp_dir().join(format!("zniff-web-mock-lan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let capture_port = reserve_port();
    let prefs = WebPrefs {
        config_dir: Some(dir.clone()),
        ..WebPrefs::default()
    };
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub.clone(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port,
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();

    let (status, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert!(state["lan_addrs"].is_array());

    let body_bytes = br#"{"mocked":true,"service":"api.vicanso.dev"}"#;
    let payload = json!({
        "op": "save_inline_mock",
        "host": "api.vicanso.dev",
        "path": "/v1/hello",
        "flow_id": 42,
        "status": 201,
        "headers": [["Content-Type", "application/json"], ["X-Test", "ok"]],
        "original_headers": [["Content-Type", "application/json"]],
        "body_b64": session::base64_encode(body_bytes),
    });
    let (status, raw_mock) = post(web, "/api/hub", &payload.to_string()).await;
    assert_eq!(status, 200, "{raw_mock}");
    let mock_resp: Value = serde_json::from_str(body_of(&raw_mock)).unwrap();
    let mock_path = mock_resp["mock_path"].as_str().unwrap();
    assert_eq!(std::fs::read(mock_path).unwrap(), body_bytes);
    let rules = mock_resp["rules"].as_str().unwrap();
    assert!(rules.contains("map-local api.vicanso.dev/v1/hello"));
    let expected_token = crate::rules::quote_rule_token(mock_path);
    assert!(
        rules.contains(&expected_token),
        "rules={rules:?} expected={expected_token:?}"
    );
    assert!(
        hub.rules_text().contains(&expected_token),
        "hub_rules={:?} expected={expected_token:?}",
        hub.rules_text()
    );
    assert!(hub.rules_enabled());

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_layouts_api_saves_evaluates_and_deletes_tsx_layouts() {
    let dir = std::env::temp_dir().join(format!(
        "zniff-web-layouts-api-{}-{}",
        std::process::id(),
        unix_millis(SystemTime::now())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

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
    let web = server.addr();

    let (status, raw_get) = exchange(
        web,
        "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{raw_get}");
    let listed: Value = serde_json::from_str(body_of(&raw_get)).unwrap();
    assert_eq!(listed["layouts"].as_array().unwrap().len(), 0);
    assert!(
        listed["default_template"]
            .as_str()
            .unwrap()
            .contains("<Layout")
    );
    assert!(dir.join("layouts").join("zniff-layout.d.ts").exists());

    let eval_req = json!({
        "op": "eval",
        "source": LAYOUT_TEST_SCRIPT,
        "width": 1200,
        "height": 800,
        "target": "web",
    });
    let (status, raw_eval) = post(web, "/api/layouts", &eval_req.to_string()).await;
    assert_eq!(status, 200, "{raw_eval}");
    let eval_val: Value = serde_json::from_str(body_of(&raw_eval)).unwrap();
    assert_eq!(eval_val["ok"], Value::Bool(true), "{eval_val}");
    assert_eq!(eval_val["spec"]["name"], "Web QA");
    assert_eq!(eval_val["spec"]["footer"], "top");

    let bad_eval = json!({
        "op": "eval",
        "source": "export default () => (<Layout><Row></Layout>);",
    });
    let (status, raw_bad) = post(web, "/api/layouts", &bad_eval.to_string()).await;
    assert_eq!(status, 200, "{raw_bad}");
    let bad_val: Value = serde_json::from_str(body_of(&raw_bad)).unwrap();
    assert_eq!(bad_val["ok"], Value::Bool(false), "{bad_val}");
    assert!(!bad_val["error"].as_str().unwrap().is_empty());

    let save_bad_id = json!({
        "op": "save",
        "id": "../escape",
        "source": LAYOUT_TEST_SCRIPT,
    });
    assert_eq!(
        post(web, "/api/layouts", &save_bad_id.to_string()).await.0,
        400
    );

    let save_req = json!({
        "op": "save",
        "id": "web_qa",
        "source": LAYOUT_TEST_SCRIPT,
        "width": 1200,
        "height": 800,
        "target": "web",
    });
    let (status, raw_save) = post(web, "/api/layouts", &save_req.to_string()).await;
    assert_eq!(status, 200, "{raw_save}");
    let save_val: Value = serde_json::from_str(body_of(&raw_save)).unwrap();
    assert_eq!(save_val["layout"]["id"], "web_qa");

    let (status, raw_get2) = exchange(
        web,
        "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{raw_get2}");
    let listed2: Value = serde_json::from_str(body_of(&raw_get2)).unwrap();
    assert_eq!(listed2["layouts"].as_array().unwrap().len(), 1);
    assert_eq!(listed2["layouts"][0]["label"], "Web QA");

    let del_req = json!({ "op": "delete", "id": "web_qa" });
    assert_eq!(post(web, "/api/layouts", &del_req.to_string()).await.0, 200);
    let (status, raw_get3) = exchange(
        web,
        "GET /api/layouts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{raw_get3}");
    let listed3: Value = serde_json::from_str(body_of(&raw_get3)).unwrap();
    assert_eq!(listed3["layouts"].as_array().unwrap().len(), 0);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn emergency_web_console_script_uses_valid_javascript_function_syntax() {
    let html_zh = page(true);
    let html_en = page(false);
    assert!(html_zh.contains("async function load(id)"));
    assert!(html_en.contains("async function load(id)"));
    assert!(!html_zh.contains("async fn "));
    assert!(!html_en.contains("async fn "));
}

#[test]
fn web_reverse_cli_flags_and_port_clashes() {
    let ok = cli_settings(
        &args(&[
            "--web",
            "--no-capture",
            "--reverse",
            "vicanso.dev -> https://origin.vicanso.dev",
            "--reverse=api.vicanso.dev=http://127.0.0.1:9000 preserve-host",
            "--reverse-port",
            "8891",
            "--reverse-bind=0.0.0.0",
        ]),
        8877,
    )
    .unwrap();
    assert!(ok.no_capture);
    assert_eq!(ok.reverse_routes.len(), 2);
    assert_eq!(ok.reverse_port, Some(8891));
    assert_eq!(ok.reverse_bind, Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));

    let refused_flags = [
        &["--web", "--reverse", "vicanso.dev -> ftp://bad.vicanso.dev"][..],
        &[
            "--web",
            "--reverse",
            "https://origin.vicanso.dev",
            "--reverse-port",
            "8080",
        ][..],
        &[
            "--web",
            "--reverse",
            "https://origin.vicanso.dev",
            "--reverse-port",
            "8877",
        ][..],
        &[
            "--web",
            "--relay",
            "--reverse",
            "https://origin.vicanso.dev",
            "--reverse-port",
            "8879",
        ][..],
    ];
    for flags in refused_flags {
        assert!(cli_settings(&args(flags), 8877).is_err(), "{flags:?}");
    }
}

#[tokio::test]
async fn web_reverse_api_crud_hot_reload_and_live_capture() {
    let dir = std::env::temp_dir().join(format!("zniff-web-reverse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let rev_port = reserve_port();

    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        WebPrefs {
            config_dir: Some(dir.clone()),
            ..WebPrefs::default()
        },
    )
    .unwrap();
    let web = server.addr();

    let (status, raw_get) = exchange(
        web,
        "GET /api/reverse HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200, "{raw_get}");
    let v_get: Value = serde_json::from_str(body_of(&raw_get)).unwrap();
    assert_eq!(v_get["running"], false);
    assert_eq!(v_get["route_count"], 0);

    assert_eq!(
        post(
            web,
            "/api/reverse",
            &json!({"op":"save","port":0}).to_string()
        )
        .await
        .0,
        400
    );
    assert_eq!(
        post(
            web,
            "/api/reverse",
            &json!({"op":"save","routes":"vicanso.dev -> ftp://bad"}).to_string()
        )
        .await
        .0,
        400
    );
    assert_eq!(
        post(web, "/api/reverse", &json!({"op":"start"}).to_string())
            .await
            .0,
        400
    );

    let up_a = spawn_mock_echo_upstream("from-a").await;
    let up_b = spawn_mock_echo_upstream("from-b").await;

    let (status, raw_start) = post(
        web,
        "/api/reverse",
        &json!({
            "op": "start",
            "port": rev_port,
            "listen_all": false,
            "routes": format!("vicanso.dev -> http://{up_a}"),
        })
        .to_string(),
    )
    .await;
    assert_eq!(status, 200, "{raw_start}");
    let v_start: Value = serde_json::from_str(body_of(&raw_start)).unwrap();
    assert_eq!(v_start["running"], true);
    let rev_addr: SocketAddr = v_start["listen"].as_str().unwrap().parse().unwrap();

    let (s1, rep1) = exchange(rev_addr, "GET /one HTTP/1.1\r\nHost: vicanso.dev\r\n\r\n").await;
    assert_eq!(s1, 200);
    assert_eq!(body_of(&rep1), "from-a");

    let (status, raw_save) = post(
        web,
        "/api/reverse",
        &json!({
            "op": "save",
            "port": rev_port,
            "listen_all": false,
            "routes": format!("vicanso.dev -> http://{up_b}"),
        })
        .to_string(),
    )
    .await;
    assert_eq!(status, 200, "{raw_save}");
    let (s2, rep2) = exchange(rev_addr, "GET /two HTTP/1.1\r\nHost: vicanso.dev\r\n\r\n").await;
    assert_eq!(s2, 200);
    assert_eq!(body_of(&rep2), "from-b");

    let (status, raw_flows) = exchange(
        web,
        "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        raw_flows.contains("/one") && raw_flows.contains("/two"),
        "{raw_flows}"
    );

    let (status, raw_stop) = post(web, "/api/reverse", &json!({"op":"stop"}).to_string()).await;
    assert_eq!(status, 200, "{raw_stop}");
    let v_stop: Value = serde_json::from_str(body_of(&raw_stop)).unwrap();
    assert_eq!(v_stop["running"], false);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_hub_sets_and_persists_proxy_timeouts() {
    let dir = std::env::temp_dir().join(format!("zniff-web-timeouts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        WebPrefs {
            config_dir: Some(dir.clone()),
            ..WebPrefs::default()
        },
    )
    .unwrap();
    let web = server.addr();

    let (status, raw) = post(
        web,
        "/api/hub",
        &json!({
            "op": "set_timeouts",
            "timeouts": {
                "connect_secs": 35,
                "response_header_secs": 12,
                "idle_secs": 90,
                "relay_secs": 15
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(status, 200, "{raw}");
    let expected = crate::config::ProxyTimeouts {
        connect_secs: 35,
        response_header_secs: 12,
        idle_secs: 90,
        relay_secs: 15,
    };
    assert_eq!(hub.timeouts(), expected);
    assert_eq!(crate::config::load(&dir).timeouts, expected);

    let (s_state, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(s_state, 200);
    let body: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(body["prefs"]["timeouts"]["connect_secs"], 35);
    assert_eq!(body["prefs"]["timeouts"]["response_header_secs"], 12);
    assert_eq!(body["prefs"]["timeouts"]["idle_secs"], 90);
    assert_eq!(body["prefs"]["timeouts"]["relay_secs"], 15);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_hub_sets_and_persists_max_body_mb() {
    let dir = std::env::temp_dir().join(format!("zniff-web-body-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        WebPrefs {
            config_dir: Some(dir.clone()),
            ..WebPrefs::default()
        },
    )
    .unwrap();
    let web = server.addr();

    let (status, raw) = post(
        web,
        "/api/hub",
        &json!({ "op": "set_max_body_mb", "max_body_mb": 4 }).to_string(),
    )
    .await;
    assert_eq!(status, 200, "{raw}");
    assert_eq!(hub.max_body_mb(), 4);
    assert_eq!(hub.body_cap(), 4 * 1024 * 1024);
    assert_eq!(hub.request_buffer_cap(), 4 * 1024 * 1024);
    assert_eq!(crate::config::load(&dir).max_body_mb, 4);

    let (s_state, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(s_state, 200);
    let body: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(body["prefs"]["max_body_mb"], 4);

    let (status_hi, _) = post(
        web,
        "/api/hub",
        &json!({ "op": "set_max_body_mb", "max_body_mb": 99 }).to_string(),
    )
    .await;
    assert_eq!(status_hi, 200);
    assert_eq!(hub.max_body_mb(), 16);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_spilled_exports_detail_and_lan_cache_work_outside_session_lock() {
    let dir = std::env::temp_dir().join(format!("zniff-web-spill-exp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let big_req = format!(r#"{{"payload":"{}"}}"#, "r".repeat(20 * 1024));
    let big_res = format!(r#"{{"result":"{}"}}"#, "s".repeat(20 * 1024));
    let id = hub.with_session(|s| {
        let id = s.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/items".into(),
            url: "https://api.vicanso.dev/items".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        s.append_body(id, Direction::Request, big_req.as_bytes());
        s.set_response(
            id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        s.append_body(id, Direction::Response, big_res.as_bytes());
        s.mark_finished(id);
        id
    });

    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
    )
    .unwrap();
    let addr = server.addr();

    let (s_det, raw_det) = exchange(
        addr,
        &format!("GET /api/flows/{id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(s_det, 200);
    let det: Value = serde_json::from_str(body_of(&raw_det)).unwrap();
    assert!(det["request_body"].as_str().unwrap().contains("rrrrrr"));
    assert!(det["response_body"].as_str().unwrap().contains("ssssss"));

    let redact = crate::share::RedactOptions::default();
    let col = export_collection_reply(
        &hub,
        "host:api.vicanso.dev",
        &redact,
        crate::collections::CollectionFormat::Postman,
    );
    assert_eq!(col.status, 200);
    let col_str = String::from_utf8(col.body).unwrap();
    assert!(col_str.contains("rrrrrr"), "{col_str}");

    let oa = export_openapi_reply(&hub, "host:api.vicanso.dev", &redact, false);
    assert_eq!(oa.status, 200);
    let oa_str = String::from_utf8(oa.body).unwrap();
    assert!(oa_str.contains("/items"), "{oa_str}");
    assert!(oa_str.contains("\"result\""), "{oa_str}");

    let html = export_html_reply(&hub, "host:api.vicanso.dev", &redact, false);
    assert_eq!(html.status, 200);
    let html_str = String::from_utf8(html.body).unwrap();
    assert!(html_str.contains("api.vicanso.dev"));

    let mut slot = Slot {
        hub,
        capture: None,
        capture_ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        capture_port: reserve_port(),
        web_port: addr.port(),
        error: String::new(),
        relay_push: None,
        reverse: Default::default(),
        web_root: None,
        prefs: WebPrefs::default(),
        prefs_rev: 0,
        lan_cache: None,
    };
    let _ = cached_lan_info(&mut slot);
    let t0 = slot.lan_cache.as_ref().unwrap().fetched_at;
    let _ = cached_lan_info(&mut slot);
    assert_eq!(slot.lan_cache.as_ref().unwrap().fetched_at, t0);
    let _ = set_capture(&mut slot, true, None, None);
    assert!(slot.lan_cache.is_some());
    let _ = set_capture(&mut slot, false, None, None);
    assert!(slot.lan_cache.is_some());

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_color_op_sets_clears_rejects_invalid_and_filters_flows() {
    let dir = std::env::temp_dir().join(format!("zniff-web-color-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let (id1, id2) = hub.with_session(|s| {
        let f1 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/orders".into(),
            url: "https://api.vicanso.dev/orders".into(),
            request_headers: Vec::new(),
        });
        let f2 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "POST".into(),
            host: "cdn.vicanso.dev".into(),
            path: "/assets".into(),
            url: "https://cdn.vicanso.dev/assets".into(),
            request_headers: Vec::new(),
        });
        s.set_response(f1, 200, Vec::new(), None);
        s.set_response(f2, 201, Vec::new(), None);
        s.mark_finished(f1);
        s.mark_finished(f2);
        (f1, f2)
    });

    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
    )
    .unwrap();
    let addr = server.addr();

    let (st1, _) = post(
        addr,
        "/api/hub",
        &json!({"op": "color", "id": id1, "color": "orange"}).to_string(),
    )
    .await;
    assert_eq!(st1, 200);

    let (st2, _) = post(
        addr,
        "/api/hub",
        &json!({"op": "color", "id": id2, "color": "紫色"}).to_string(),
    )
    .await;
    assert_eq!(st2, 200);

    let (st_bad, _) = post(
        addr,
        "/api/hub",
        &json!({"op": "color", "id": id1, "color": "magenta"}).to_string(),
    )
    .await;
    assert_eq!(st_bad, 400);

    let (st_all, raw_all) = exchange(
        addr,
        "GET /api/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_all, 200);
    let body_all: Value = serde_json::from_str(body_of(&raw_all)).unwrap();
    assert_eq!(body_all["flows"][0]["color"], "orange");
    assert_eq!(body_all["flows"][1]["color"], "purple");

    let (st_filt, raw_filt) = exchange(
        addr,
        "GET /api/flows?filter=color:orange HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(st_filt, 200);
    let body_filt: Value = serde_json::from_str(body_of(&raw_filt)).unwrap();
    assert_eq!(body_filt["flows"].as_array().unwrap().len(), 1);
    assert_eq!(body_filt["flows"][0]["id"], id1);

    let (st_clr, _) = post(
        addr,
        "/api/hub",
        &json!({"op": "color", "id": id1, "color": null}).to_string(),
    )
    .await;
    assert_eq!(st_clr, 200);
    assert_eq!(
        hub.with_session(|s| s.get(id1).and_then(|f| f.flow_color())),
        None
    );

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_exports_pcap_with_filter_and_redaction() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = std::env::temp_dir().join(format!("zniff-web-pcap-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());

    // Record two flows into Session so /api/export.pcap can test filtering and redaction.
    hub.with_session(|session| {
        let f1 = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/orders?token=secret-token".into(),
            url: "https://api.vicanso.dev/orders?token=secret-token".into(),
            request_headers: vec![
                ("Host".into(), "api.vicanso.dev".into()),
                ("Authorization".into(), "Bearer super-secret-jwt".into()),
            ],
        });
        session.set_response(
            f1,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(f1, crate::session::Direction::Response, br#"{"ok":true}"#);

        let f2 = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "test.vicanso.dev".into(),
            path: "/health".into(),
            url: "https://test.vicanso.dev/health".into(),
            request_headers: vec![("Host".into(), "test.vicanso.dev".into())],
        });
        session.set_response(f2, 204, vec![], None);
    });

    let server = WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        hub,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
    )
    .unwrap();
    let web = server.addr();

    let mut socket = tokio::net::TcpStream::connect(web).await.unwrap();
    socket
        .write_all(
            b"GET /api/export.pcap?filter=api.vicanso.dev&redact=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    let mut raw_resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut raw_resp))
        .await
        .unwrap()
        .unwrap();
    let split = raw_resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let hdr = String::from_utf8_lossy(&raw_resp[..split]);
    assert!(hdr.starts_with("HTTP/1.1 200"), "{hdr}");
    let body = &raw_resp[split + 4..];
    assert!(
        hdr.contains("Content-Type: application/vnd.tcpdump.pcap"),
        "{hdr}"
    );
    assert!(hdr.contains(".pcap\""), "{hdr}");
    assert!(body.len() > 24);
    assert_eq!(
        u32::from_le_bytes(body[0..4].try_into().unwrap()),
        crate::pcap::PCAP_MAGIC_LE
    );
    assert_eq!(
        u32::from_le_bytes(body[20..24].try_into().unwrap()),
        crate::pcap::LINKTYPE_RAW
    );
    assert!(body.windows(15).any(|w| w == b"api.vicanso.dev"));
    assert!(!body.windows(16).any(|w| w == b"test.vicanso.dev"));
    assert!(!body.windows(16).any(|w| w == b"super-secret-jwt"));
    assert!(!body.windows(12).any(|w| w == b"secret-token"));
    assert!(body.windows(10).any(|w| w == b"[REDACTED]"));

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_updates_ssl_keylog_path_and_enforces_lock() {
    let dir = std::env::temp_dir().join(format!("zniff-web-keylog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let initial_cfg = crate::config::Config::default_for(false);
    let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false);
    let server = WebServer::start_with_prefs(
        "127.0.0.1:0".parse().unwrap(),
        hub.clone(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        reserve_port(),
        None,
        prefs,
    )
    .unwrap();
    let web = server.addr();

    let keylog_path = dir.join("web.keys");
    let (status, _) = post(
        web,
        "/api/hub",
        &json!({
            "op": "set_ssl_keylog_path",
            "path": format!(" {} ", keylog_path.display())
        })
        .to_string(),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(hub.ssl_keylog_path(), keylog_path.display().to_string());
    let persisted = crate::config::load_mode(&dir, false);
    assert_eq!(persisted.ssl_keylog_path, keylog_path.display().to_string());

    // Invalid directory path returns 400 and preserves previous path.
    let (status_bad, _) = post(
        web,
        "/api/hub",
        &json!({
            "op": "set_ssl_keylog_path",
            "path": dir.display().to_string()
        })
        .to_string(),
    )
    .await;
    assert_eq!(status_bad, 400);
    assert_eq!(hub.ssl_keylog_path(), keylog_path.display().to_string());

    let (status_hub, raw_hub) = exchange(
        web,
        "GET /api/hub HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status_hub, 200);
    let hub_json: Value = serde_json::from_str(body_of(&raw_hub)).unwrap();
    assert_eq!(
        hub_json["ssl_keylog_path"],
        keylog_path.display().to_string()
    );
    assert_eq!(hub_json["ssl_keylog_locked"], false);

    hub.configure_ssl_keylog(&keylog_path.display().to_string(), true)
        .unwrap();
    let (status_locked, _) = post(
        web,
        "/api/hub",
        &json!({"op": "set_ssl_keylog_path", "path": ""}).to_string(),
    )
    .await;
    assert_eq!(status_locked, 403);
    let (_, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    let state_json: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(
        state_json["prefs"]["ssl_keylog_path"],
        keylog_path.display().to_string()
    );
    assert_eq!(state_json["prefs"]["ssl_keylog_locked"], true);

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_updates_mirror_url_validates_exposes_state_and_clears() {
    let dir = std::env::temp_dir().join(format!("zniff-web-mirror-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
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

    // Invalid http:// remote mirror returns 400 and leaves prefs empty.
    let (status_bad, _) = post(
        web,
        "/api/hub",
        &json!({"op": "set_update_mirror", "text": "http://remote.vicanso.dev"}).to_string(),
    )
    .await;
    assert_eq!(status_bad, 400);

    // Valid https:// mirror normalizes trailing slash, updates /api/state, and persists to config.
    let (status_ok, raw_ok) = post(
        web,
        "/api/hub",
        &json!({"op": "set_update_mirror", "text": "https://mirror.vicanso.dev/releases/"})
            .to_string(),
    )
    .await;
    assert_eq!(status_ok, 200);
    let ok_json: Value = serde_json::from_str(body_of(&raw_ok)).unwrap();
    assert_eq!(
        ok_json["prefs"]["update_mirror_url"],
        "https://mirror.vicanso.dev/releases"
    );

    let (_, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    let state_json: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(
        state_json["prefs"]["update_mirror_url"],
        "https://mirror.vicanso.dev/releases"
    );
    assert_eq!(
        crate::config::load_mode(&dir, false).update_mirror_url,
        "https://mirror.vicanso.dev/releases"
    );

    // Empty clears persisted mirror cleanly.
    let (status_clear, _) = post(
        web,
        "/api/hub",
        &json!({"op": "set_update_mirror", "text": ""}).to_string(),
    )
    .await;
    assert_eq!(status_clear, 200);
    assert_eq!(crate::config::load_mode(&dir, false).update_mirror_url, "");

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_license_activate_deactivate_and_state_roundtrip() {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pubkey: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();

    let dir = std::env::temp_dir().join(format!("zniff-web-license-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let mut initial_cfg = crate::config::Config::default_for(false);
    initial_cfg.trial_started_at = 1; // Expired trial -> Free Edition
    let prefs = WebPrefs::from_loaded(&initial_cfg, dir.clone(), false)
        .with_license_pubkey(pubkey)
        .with_commercial_enabled(true);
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

    let (_, raw_initial) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    let state0: Value = serde_json::from_str(body_of(&raw_initial)).unwrap();
    assert_eq!(state0["commercial_enabled"], true);
    assert_eq!(state0["license"]["tier"], "Free");
    assert_eq!(state0["license"]["trial_days_left"], 0);

    // Invalid key returns 400 and keeps Free tier.
    let (bad_status, _) = post(
        web,
        "/api/hub",
        &json!({"op": "activate_license", "text": "ZNIFF1.invalid.sig"}).to_string(),
    )
    .await;
    assert_eq!(bad_status, 400);

    // Valid ephemeral Ed25519 token activates ProLicensed, exposes claims, and persists to disk.
    let now = crate::license::clock_unix_secs();
    let claims = crate::license::LicenseClaims {
        license_id: "LIC-WEB-VICANSO".into(),
        email: "web@vicanso.dev".into(),
        plan: crate::license::LicensePlan::ProLifetime,
        issued_at: now.saturating_sub(60),
        expires_at: None,
        updates_until: Some(now.saturating_add(365 * 86_400)),
        seats: 2,
    };
    let token = crate::license::sign_test_token(&claims, &kp);
    let (ok_status, raw_ok) = post(
        web,
        "/api/hub",
        &json!({"op": "activate_license", "text": token}).to_string(),
    )
    .await;
    assert_eq!(ok_status, 200);
    let ok_json: Value = serde_json::from_str(body_of(&raw_ok)).unwrap();
    assert_eq!(ok_json["license"]["tier"], "ProLicensed");
    assert_eq!(ok_json["license"]["claims"]["email"], "web@vicanso.dev");
    assert_eq!(crate::config::load_mode(&dir, false).license_key, token);

    let (_, raw_state1) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    let state1: Value = serde_json::from_str(body_of(&raw_state1)).unwrap();
    assert_eq!(state1["license"]["tier"], "ProLicensed");

    // Deactivation clears persisted key and reverts to Free.
    let (deact_status, raw_deact) = post(
        web,
        "/api/hub",
        &json!({"op": "deactivate_license"}).to_string(),
    )
    .await;
    assert_eq!(deact_status, 200);
    let deact_json: Value = serde_json::from_str(body_of(&raw_deact)).unwrap();
    assert_eq!(deact_json["license"]["tier"], "Free");
    assert_eq!(crate::config::load_mode(&dir, false).license_key, "");

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_default_free_mode_returns_unrestricted_license_even_with_expired_trial() {
    let dir = std::env::temp_dir().join(format!("zniff-web-free-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());
    let mut initial_cfg = crate::config::Config::default_for(false);
    initial_cfg.trial_started_at = 1;
    let prefs =
        WebPrefs::from_loaded(&initial_cfg, dir.clone(), false).with_commercial_enabled(false);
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

    let (status, raw_state) = exchange(
        web,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
    assert_eq!(state["commercial_enabled"], false);
    assert_eq!(state["license"]["tier"], "ProLicensed");
    assert_eq!(state["license"]["trial_days_left"], 0);
    assert!(state["license"]["claims"].is_null());

    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
