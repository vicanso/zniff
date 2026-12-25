//! Integration tests verifying desktop Hub extensions (`local_proc`, `/mcp`, `/s/{id}` share/relay, `/zniff` guide).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::ca::Ca;
use crate::desktop_hub::{HubDesktopExt, SharePoll, new_hub};
use crate::desktop_routes::{
    DesktopLocalRoute, RelayVerb, desktop_local_route_for, install_page_for,
};
use crate::proxy::{Hub, ReplayOverride, listen, parse_head, spawn_test_serve};
use crate::session::{Direction, FlowDraft, Protocol};
use crate::share::SharePath;

fn serve_proxy(proxy: TcpListener, hub: Arc<Hub>) {
    spawn_test_serve(proxy, hub);
}

fn content_length(headers: &[(String, String)]) -> Option<usize> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, val)| val.trim().parse().ok())
}

#[test]
fn desktop_local_routes_cover_share_and_relay_paths() {
    let id = "550e8400-e29b-41d4-a716-446655440000";
    assert!(matches!(
        desktop_local_route_for("GET", &format!("/s/{id}"), false),
        Some(DesktopLocalRoute::Share(_, SharePath::Page))
    ));
    assert!(desktop_local_route_for("GET", &format!("http://example.com/s/{id}"), false).is_none());
    assert!(matches!(
        desktop_local_route_for("GET", &format!("http://127.0.0.1:8877/s/{id}"), true),
        Some(DesktopLocalRoute::Share(_, SharePath::Page))
    ));
    assert!(
        desktop_local_route_for(
            "PUT",
            &format!("http://example.com/s/{id}/flows.json"),
            false
        )
        .is_none()
    );
    assert!(matches!(
        desktop_local_route_for("PUT", &format!("/s/{id}/flows.json"), false),
        Some(DesktopLocalRoute::Relay(
            _,
            SharePath::Data { .. },
            RelayVerb::Put
        ))
    ));
    assert!(matches!(
        desktop_local_route_for("DELETE", &format!("/s/{id}"), false),
        Some(DesktopLocalRoute::Relay(
            _,
            SharePath::Page,
            RelayVerb::Delete
        ))
    ));
    assert!(matches!(
        desktop_local_route_for("POST", "/mcp", false),
        Some(DesktopLocalRoute::Mcp)
    ));
}

#[tokio::test]
async fn head_share_route_omits_wire_body_and_sets_content_length() {
    let dir = std::env::temp_dir().join(format!("zniff-head-share-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let (share_id, _) = hub.begin_share(Duration::from_secs(60), "");

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "HEAD /s/{share_id} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        proxy_addr.port()
    );
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    timeout(Duration::from_secs(2), sock.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("header")
        + 4;
    let head = parse_head(&raw[..split]).unwrap();
    assert!(head.start.starts_with("HTTP/1.1 200 OK"), "{}", head.start);
    assert!(content_length(&head.headers).unwrap_or(0) > 0);
    assert!(raw[split..].is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn share_export_tracks_revision_and_returns_unchanged() {
    let dir = std::env::temp_dir().join(format!("zniff-share-poll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let (share_id, _) = hub.begin_share(Duration::from_secs(60), "");
    let flow_id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "share.vicanso.dev".into(),
        path: "/".into(),
        url: "http://share.vicanso.dev/".into(),
        request_headers: Vec::new(),
    });
    hub.mark_finished(flow_id);
    let first = hub.share_export_if_changed(&share_id, None, &HashSet::new());
    let rev = match first {
        SharePoll::Ready(exp) => exp.rev,
        other => panic!("expected Ready, got {other:?}"),
    };
    assert_eq!(
        hub.share_export_if_changed(&share_id, Some(rev), &HashSet::new()),
        SharePoll::Unchanged
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn local_mcp_security_checks() {
    zniff_core::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mcp-sec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let payload = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

    // 1. Foreign Host (DNS-rebinding attempt) -> 403 Forbidden
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: attacker.example:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        proxy_addr.port(),
        payload.len()
    );
    let mut full_req = req.into_bytes();
    full_req.extend_from_slice(payload);
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(&full_req).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "Foreign Host must be rejected with 403: {text}"
    );

    // 2. Cross-origin request with Origin header -> 403 Forbidden
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://attacker.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        proxy_addr.port(),
        payload.len()
    );
    let mut full_req = req.into_bytes();
    full_req.extend_from_slice(payload);
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(&full_req).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "Request with Origin must be rejected with 403: {text}"
    );

    // 3. Non-JSON Content-Type (CORS simple request with text/plain) -> 415 Unsupported Media Type
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        proxy_addr.port(),
        payload.len()
    );
    let mut full_req = req.into_bytes();
    full_req.extend_from_slice(payload);
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(&full_req).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 415 Unsupported Media Type\r\n"),
        "Non-JSON Content-Type must be rejected with 415: {text}"
    );

    // 4. CORS preflight OPTIONS request -> 403 Forbidden
    let req = format!(
        "OPTIONS /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://attacker.example\r\nAccess-Control-Request-Method: POST\r\nConnection: close\r\n\r\n",
        proxy_addr.port()
    );
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "CORS preflight OPTIONS must be rejected with 403: {text}"
    );

    // 5. Valid loopback request with localhost -> 200 OK
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        proxy_addr.port(),
        payload.len()
    );
    let mut full_req = req.into_bytes();
    full_req.extend_from_slice(payload);
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(&full_req).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 200 OK\r\n"),
        "Valid localhost request must succeed: {text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_page_follows_accept_language() {
    assert!(install_page_for(None).contains("安装 zniff"));
    assert!(install_page_for(Some("")).contains("安装 zniff"));
    assert!(install_page_for(Some("zh-CN,en;q=0.8")).contains("安装 zniff"));
    assert!(install_page_for(Some("en-US,en;q=0.9")).contains("Install the zniff"));
    assert!(install_page_for(Some("fr")).contains("Install the zniff"));
}

#[test]
fn install_page_includes_android_network_security_config_guidance() {
    for (lang, expect_heading, expect_copy) in [
        (Some("zh-CN"), "Android 7+ 应用抓包配置", "复制 XML"),
        (Some("en-US"), "Android 7+ app capture setup", "Copy XML"),
    ] {
        let html = install_page_for(lang);
        assert!(
            html.contains(expect_heading),
            "missing Android heading for {lang:?}"
        );
        assert!(
            html.contains(expect_copy),
            "missing copy button for {lang:?}"
        );
        assert!(html.contains("res/xml/network_security_config.xml"));
        assert!(html.contains("&lt;network-security-config&gt;"));
        assert!(html.contains("&lt;debug-overrides&gt;"));
        assert!(html.contains("&lt;certificates src=&quot;user&quot; /&gt;"));
        assert!(
            html.contains("android:networkSecurityConfig=&quot;@xml/network_security_config&quot;")
        );
        assert!(html.contains("subject_hash_old"));
        assert!(html.contains("data-copy=\"nsc-xml\""));
    }
}

#[test]
fn install_page_includes_ios_verification_checklist_and_probe() {
    for (lang, expect_heading, expect_step) in [
        (
            Some("zh-CN"),
            "iOS 证书生效分步检测",
            "已在「证书信任设置」开启完全信任",
        ),
        (
            Some("en-US"),
            "iOS Certificate Verification",
            "Full Trust enabled in Certificate Trust Settings",
        ),
    ] {
        let html = install_page_for(lang);
        assert!(html.contains(expect_heading));
        assert!(html.contains(expect_step));
        assert!(html.contains("https://zniff.local/probe"));
        assert!(html.contains("id=\"step-profile\""));
        assert!(html.contains("id=\"step-trust\""));
        assert!(html.contains("id=\"ios-probe-btn\""));
        assert!(html.contains("prefers-color-scheme: light"));
        assert!(html.contains("prefers-reduced-motion: reduce"));
        assert!(html.contains("viewport-fit=cover"));
        assert!(html.contains("safe-area-inset"));
    }
}

#[tokio::test]
async fn relay_accept_puts_shares_in_the_session() {
    let dir = std::env::temp_dir().join(format!("zniff-relay-in-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let proxy = listen().await.unwrap();
    let addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let id = "550e8400-e29b-41d4-a716-446655440000";
    let other = "550e8400-e29b-41d4-a716-446655440001";
    let missing = "550e8400-e29b-41d4-a716-446655440002";
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let alpha = inbound_doc("alpha.test", 7, "ready", false, expires);
    let beta = inbound_doc("beta.test", 8, "beta", false, expires);

    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "secret", &alpha),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(hub.with_session(|session| session.flows().len()), 0);

    hub.set_relay_ingress(true, "a b");
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "a b", &alpha),
    )
    .await;
    assert_eq!(status, 401);
    hub.set_relay_token("secret");
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "nope", &alpha),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(hub.with_session(|session| session.flows().len()), 0);

    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "secret", &alpha),
    )
    .await;
    assert_eq!(status, 204);
    let (local_id, host, label) = hub.with_session(|session| {
        let flow = session.flows().into_iter().next().unwrap();
        (flow.id, flow.host.clone(), flow.client_ip.clone())
    });
    assert_eq!(host, "alpha.test");
    assert_eq!(label, "中继 550e8400");
    let flow = hub
        .with_session(|session| session.get(local_id).cloned())
        .unwrap();
    assert_eq!(flow.relay_source.as_deref(), Some(id));
    assert_eq!(flow.relay_remote_id, Some(7));
    assert_eq!(flow.response_body, b"ready");
    assert!(flow.comment.is_empty());
    assert_eq!(flow.messages.len(), 1);
    assert!(hub.with_session(|session| session.flows_matching("550e8400").len()) == 1);

    let (status, page) = relay_exchange(
        addr,
        &format!("GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(page.contains("alpha.test"), "{page}");
    let (status, flows) = relay_exchange(
        addr,
        &format!(
            "GET /s/{id}/flows.json?since=1 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(flows.contains("\"incremental\":false"), "{flows}");
    assert!(!flows.contains("\"incremental\":true"), "{flows}");

    let packed = raw_exchange(
            addr,
            &format!(
                "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    let packed_text = String::from_utf8_lossy(&packed);
    assert!(
        packed_text.contains("Content-Encoding: gzip"),
        "{packed_text}"
    );
    assert!(
        packed.windows(2).any(|pair| pair == [0x1f, 0x8b]),
        "gzip magic missing"
    );

    let (status, _) = relay_exchange(
            addr,
            &format!(
                "PUT http://{addr}/s/{other}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{beta}",
                beta.len()
            ),
        )
        .await;
    assert_eq!(status, 204);
    let hosts = hub.with_session(|session| {
        session
            .flows()
            .into_iter()
            .map(|flow| flow.host)
            .collect::<Vec<_>>()
    });
    assert!(hosts.contains(&"alpha.test".to_string()), "{hosts:?}");
    assert!(hosts.contains(&"beta.test".to_string()), "{hosts:?}");

    assert!(hub.with_session(|session| session.set_pinned(local_id, true)));
    let gamma = inbound_doc("gamma.test", 7, "gamma", false, expires);
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "secret", &gamma),
    )
    .await;
    assert_eq!(status, 204);
    let updated = hub
        .with_session(|session| session.get(local_id).cloned())
        .unwrap();
    assert_eq!(updated.host, "gamma.test");
    assert!(updated.pinned);
    assert!(
        hub.with_session(|session| { session.flows().iter().any(|flow| flow.host == "beta.test") })
    );

    let (tx, rx) = std::sync::mpsc::channel();
    hub.replay_later(local_id, ReplayOverride::default(), move |result| {
        let _ = tx.send(result.err().map(|err| err.to_string()).unwrap_or_default());
    });
    let err = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(err.contains("中继"), "{err}");
    let (tx, rx) = std::sync::mpsc::channel();
    hub.replay_batch_later(
        local_id,
        2,
        1,
        0,
        ReplayOverride::default(),
        move |result| {
            let _ = tx.send(result.err().map(|err| err.to_string()).unwrap_or_default());
        },
    );
    let err = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(err.contains("中继"), "{err}");

    let spilled = inbound_doc("gamma.test", 7, "hello", true, expires);
    relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "secret", &spilled),
    )
    .await;
    assert!(hub.with_session(|session| session.get(local_id).unwrap().response_body.is_empty()));
    let flow_body =
        r#"{"id":7,"request_body":"ping","response_body":"hello","messages":["← text pong"]}"#;
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{missing}/flows/7.json"), "secret", flow_body),
    )
    .await;
    assert_eq!(status, 409);
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows/7.json"), "secret", flow_body),
    )
    .await;
    assert_eq!(status, 204);
    let filled = hub
        .with_session(|session| session.get(local_id).cloned())
        .unwrap();
    assert_eq!(filled.response_body, b"hello");
    assert_eq!(filled.id, local_id);
    let (status, body_page) = relay_exchange(
        addr,
        &format!("GET /s/{id}/flows/7.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body_page.contains("hello"), "{body_page}");

    let (status, _) = relay_exchange(
            addr,
            &format!(
                "DELETE /s/{other} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer nope\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 401);
    assert!(
        hub.with_session(|session| session.flows().iter().any(|flow| flow.host == "beta.test"))
    );
    let (status, _) = relay_exchange(
            addr,
            &format!(
                "DELETE /s/{other} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 204);
    assert!(
        hub.with_session(|session| session.flows().iter().all(|flow| flow.host != "beta.test"))
    );
    assert!(hub.with_session(|session| session.get(local_id).is_some()));

    let local = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "local.test".into(),
        path: "/mine".into(),
        url: "http://local.test/mine".into(),
        request_headers: Vec::new(),
    });
    let (status, _) = relay_exchange(
            addr,
            &format!(
                "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 204);
    assert!(hub.with_session(|session| session.get(local_id).is_none()));
    assert!(hub.with_session(|session| session.get(local).is_some()));
    let (status, _) = relay_exchange(
            addr,
            &format!(
                "DELETE /s/{missing} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 204);

    let (status, text) = relay_exchange(
            addr,
            &format!(
                "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 411, "{text}");
    let (status, text) = relay_exchange(
            addr,
            &format!(
                "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer secret\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
    assert_eq!(status, 413, "{text}");

    hub.set_relay_accept(false);
    let (status, _) = relay_exchange(
        addr,
        &relay_put(&format!("/s/{id}/flows.json"), "secret", &alpha),
    )
    .await;
    assert_eq!(status, 404);
    assert!(hub.with_session(|session| session.get(local).is_some()));
    assert_eq!(hub.with_session(|session| session.flows().len()), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

fn inbound_doc(host: &str, remote_id: u64, body: &str, spilled: bool, expires: u64) -> String {
    let flag = if spilled { "true" } else { "false" };
    let response = if spilled { "" } else { body };
    format!(
        r#"{{"expires":{expires},"filter":"host:{host}","omitted":0,"rev":3,"incremental":true,"ids":[{remote_id}],"flows":[{{"id":{remote_id},"method":"POST","status":201,"protocol":"HTTP/1.1","host":"{host}","path":"/inbox","url":"http://{host}/inbox","request_headers":[["Accept","text/plain"]],"response_headers":[["Content-Type","text/plain"]],"request_body":"ping","response_body":"{response}","request_body_spilled":false,"response_body_spilled":{flag},"request_bytes":4,"response_bytes":5,"ttfb_ms":8,"total_ms":20,"comment":"","rule_hit":"","messages":["→ text hi"]}}]}}"#
    )
}

fn relay_put(path: &str, token: &str, body: &str) -> String {
    format!(
        "PUT {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn relay_exchange(addr: SocketAddr, request: &str) -> (u16, String) {
    let bytes = raw_exchange(addr, request).await;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    (status, text)
}

async fn raw_exchange(addr: SocketAddr, request: &str) -> Vec<u8> {
    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(request.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    resp
}

#[test]
fn share_document_keeps_only_the_frozen_filter() {
    let dir = std::env::temp_dir().join(format!("zniff-share-filter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = new_hub(ca).unwrap();
    hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "a.test".into(),
        path: "/secret".into(),
        url: "http://a.test/secret".into(),
        request_headers: vec![("Cookie".into(), "session=1".into())],
    });
    hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "b.test".into(),
        path: "/other".into(),
        url: "http://b.test/other".into(),
        request_headers: vec![("Accept".into(), "text/plain".into())],
    });
    hub.begin_share(Duration::from_secs(60), "header:cookie");
    let id = hub.share_id().expect("share id");
    let json = hub.share_document(&id).expect("document");
    assert!(json.contains("http://a.test/secret"), "{json}");
    assert!(!json.contains("http://b.test/other"), "{json}");
    assert!(json.contains("header:cookie"), "{json}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn share_flows_json_is_gzipped_only_when_the_client_accepts_it() {
    let dir = std::env::temp_dir().join(format!("zniff-share-gzip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let flow_id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "share.example".into(),
        path: "/items".into(),
        url: "http://share.example/items".into(),
        request_headers: vec![("Accept".into(), "application/json".into())],
    });
    hub.set_response_for_test(
        flow_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(flow_id, Direction::Response, b"{\"n\":1}");
    hub.mark_finished(flow_id);
    hub.begin_share(Duration::from_secs(60), "");
    let id = hub.share_id().expect("share id");
    let before = hub.with_session(|session| session.flows().len());

    let proxy = listen().await.unwrap();
    let addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let plain_req =
        format!("GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let (plain_head, plain_body) = read_closed_http(addr, &plain_req).await;
    assert!(plain_head.starts_with("HTTP/1.1 200"), "{plain_head}");
    assert!(
        header_field(&plain_head, "content-encoding").is_none(),
        "{plain_head}"
    );
    assert_eq!(
        header_field(&plain_head, "content-length"),
        Some(plain_body.len().to_string()).as_deref()
    );
    assert_eq!(header_field(&plain_head, "cache-control"), Some("no-store"));
    assert!(
        plain_head
            .to_ascii_lowercase()
            .contains("connection: close")
    );
    assert!(
        plain_body
            .windows(b"share.example".len())
            .any(|w| w == b"share.example")
    );

    let gzip_req = format!(
        "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: deflate, gzip\r\nConnection: close\r\n\r\n"
    );
    let (gzip_head, gzip_body) = read_closed_http(addr, &gzip_req).await;
    assert!(gzip_head.starts_with("HTTP/1.1 200"), "{gzip_head}");
    assert_eq!(header_field(&gzip_head, "content-encoding"), Some("gzip"));
    assert_eq!(
        header_field(&gzip_head, "content-length"),
        Some(gzip_body.len().to_string()).as_deref(),
        "{gzip_head}"
    );
    assert_eq!(
        header_field(&gzip_head, "content-type"),
        Some("application/json; charset=utf-8")
    );
    assert!(gzip_body.starts_with(&[0x1f, 0x8b]), "{gzip_body:?}");
    assert_ne!(gzip_body, plain_body);
    let mut decoder = flate2::read::GzDecoder::new(gzip_body.as_slice());
    let mut inflated = Vec::new();
    std::io::Read::read_to_end(&mut decoder, &mut inflated).unwrap();
    assert_eq!(inflated, plain_body);

    let refused = format!(
        "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip;q=0, identity\r\nConnection: close\r\n\r\n"
    );
    let (refused_head, refused_body) = read_closed_http(addr, &refused).await;
    assert!(
        header_field(&refused_head, "content-encoding").is_none(),
        "{refused_head}"
    );
    assert_eq!(refused_body, plain_body);

    let page_req = format!(
        "GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
    );
    let (page_head, page_body) = read_closed_http(addr, &page_req).await;
    assert!(page_head.starts_with("HTTP/1.1 200"), "{page_head}");
    assert!(
        header_field(&page_head, "content-encoding").is_none(),
        "{page_head}"
    );
    assert!(page_body.starts_with(b"<!DOCTYPE html") || page_body.starts_with(b"<html"));

    let one_req = format!(
        "GET /s/{id}/flows/{flow_id}.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
    );
    let (one_head, one_body) = read_closed_http(addr, &one_req).await;
    assert!(one_head.starts_with("HTTP/1.1 200"), "{one_head}");
    assert!(
        header_field(&one_head, "content-encoding").is_none(),
        "{one_head}"
    );
    let one_text = String::from_utf8_lossy(&one_body);
    assert!(one_text.contains("response_body"), "{one_text}");
    assert!(one_text.contains('n'), "{one_text}");

    assert_eq!(hub.with_session(|session| session.flows().len()), before);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn read_closed_http(addr: std::net::SocketAddr, request: &str) -> (String, Vec<u8>) {
    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    let split = raw
        .windows(4)
        .position(|mark| mark == b"\r\n\r\n")
        .expect("http header");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = raw[split + 4..].to_vec();
    (head, body)
}

fn header_field<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then_some(value.trim())
    })
}

#[test]
fn share_document_supports_incremental_since_and_lazy_spilled_body() {
    let dir = std::env::temp_dir().join(format!("zniff-share-inc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = new_hub(ca).unwrap();
    let f1 = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "a.test".into(),
        path: "/big".into(),
        url: "http://a.test/big".into(),
        request_headers: Vec::new(),
    });
    hub.set_response_for_test(f1, 200, vec![("Content-Type".into(), "text/plain".into())]);
    let big_payload = "x".repeat(20 * 1024);
    hub.append_body_bytes_for_test(f1, Direction::Response, big_payload.as_bytes());
    hub.mark_finished(f1);

    let f2 = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "b.test".into(),
        path: "/hidden".into(),
        url: "http://b.test/hidden".into(),
        request_headers: Vec::new(),
    });
    hub.set_response_for_test(f2, 200, Vec::new());
    hub.append_body_bytes_for_test(f2, Direction::Response, b"secret-b");
    hub.mark_finished(f2);

    hub.begin_share(Duration::from_secs(60), "host:a.test");
    let share_id = hub.share_id().expect("share id");

    // Initial snapshot: spilled body (>16KB) is NOT embedded in flows.json
    let snap_str = hub
        .share_document_since(&share_id, None)
        .expect("initial snapshot");
    let snap: serde_json::Value = serde_json::from_str(&snap_str).unwrap();
    let rev1 = snap["rev"].as_u64().unwrap();
    assert!(rev1 > 0);
    assert_eq!(snap["incremental"], false);
    assert_eq!(snap["ids"], serde_json::json!([f1]));
    assert_eq!(snap["flows"].as_array().unwrap().len(), 1);
    assert_eq!(snap["flows"][0]["response_body_spilled"], true);
    assert_eq!(snap["flows"][0]["response_body"], "");

    // Polling with since=rev1 when nothing changed returns empty flows
    let unchanged_str = hub
        .share_document_since(&share_id, Some(rev1))
        .expect("unchanged poll");
    let unchanged: serde_json::Value = serde_json::from_str(&unchanged_str).unwrap();
    assert_eq!(unchanged["incremental"], true);
    assert_eq!(unchanged["rev"], rev1);
    assert_eq!(unchanged["ids"], serde_json::json!([f1]));
    assert!(unchanged["flows"].as_array().unwrap().is_empty());

    // Clicking flow f1 fetches its spilled body on demand; f2 (filtered out) is rejected
    let body_str = hub
        .share_flow_body(&share_id, f1)
        .expect("lazy body for matching flow");
    let body_doc: serde_json::Value = serde_json::from_str(&body_str).unwrap();
    assert_eq!(body_doc["id"], f1);
    assert!(
        body_doc["response_body"]
            .as_str()
            .unwrap()
            .starts_with("xxxx")
    );
    assert!(hub.share_flow_body(&share_id, f2).is_none());

    // Adding a new matching flow f3: incremental poll since=rev1 returns ONLY f3
    let f3 = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "a.test".into(),
        path: "/small".into(),
        url: "http://a.test/small".into(),
        request_headers: Vec::new(),
    });
    let delta_str = hub
        .share_document_since(&share_id, Some(rev1))
        .expect("delta poll");
    let delta: serde_json::Value = serde_json::from_str(&delta_str).unwrap();
    assert_eq!(delta["incremental"], true);
    assert!(delta["rev"].as_u64().unwrap() > rev1);
    assert_eq!(delta["ids"], serde_json::json!([f1, f3]));
    assert_eq!(delta["flows"].as_array().unwrap().len(), 1);
    assert_eq!(delta["flows"][0]["id"], f3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn local_mcp_endpoint_serves_jsonrpc_without_recording_flow() {
    zniff_core::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mcp-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let payload = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        proxy_addr.port(),
        payload.len()
    );
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(req.as_bytes()).await.unwrap();
    sock.write_all(payload).await.unwrap();
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
    let (_, body) = text.split_once("\r\n\r\n").unwrap();
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(json["id"], 1);
    assert!(json["result"]["tools"].is_array());
    // MCP calls must not pollute the captured flow session
    assert_eq!(hub.with_session(|session| session.len()), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

async fn read_h1_message(reader: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = timeout(Duration::from_secs(5), reader.read(&mut byte))
            .await
            .expect("read timeout")
            .expect("read err");
        assert_ne!(n, 0, "closed early");
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        assert!(buf.len() < 16 * 1024, "header too long");
    }
    let head = String::from_utf8_lossy(&buf);
    let len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    if len > 0 {
        let mut body = vec![0u8; len];
        timeout(Duration::from_secs(5), reader.read_exact(&mut body))
            .await
            .expect("body timeout")
            .expect("body err");
        buf.extend_from_slice(&body);
    }
    buf
}

#[tokio::test]
async fn plain_http_webhook_mutates_request_and_response() {
    let dir = std::env::temp_dir().join(format!("zniff-webhook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(new_hub(ca).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen_origin = Arc::new(std::sync::Mutex::new(String::new()));
    let seen_origin_clone = Arc::clone(&seen_origin);
    let origin_task = tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let raw = read_h1_message(&mut sock).await;
        *seen_origin_clone.lock().unwrap() = String::from_utf8_lossy(&raw).into_owned();
        let res_body = r#"{"cipher":"secret-raw"}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            res_body.len(),
            res_body
        );
        sock.write_all(reply.as_bytes()).await.unwrap();
    });

    let hook_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_addr = hook_listener.local_addr().unwrap();
    let hook_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = hook_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let raw = read_h1_message(&mut sock).await;
                let (_, body) = raw
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|idx| (&raw[..idx], &raw[idx + 4..]))
                    .unwrap_or((&raw, &[]));
                let req_json: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
                let resp_json = if req_json["phase"] == "request" {
                    serde_json::json!({
                        "path": "/v2/decrypted",
                        "headers": [["X-Hooked-Req", "1"]],
                        "body_utf8": "{\"plainReq\":true}",
                        "comment": "req-hooked"
                    })
                } else {
                    serde_json::json!({
                        "status": 202,
                        "headers": {"X-Hooked-Res": "yes", "Content-Type": "application/json"},
                        "body_utf8": "{\"decryptedRes\":true}",
                        "comment": "res-hooked"
                    })
                };
                let out = resp_json.to_string();
                let http_resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    out.len(),
                    out
                );
                let _ = sock.write_all(http_resp.as_bytes()).await;
            });
        }
    });

    let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead_listener.local_addr().unwrap();
    drop(dead_listener);

    hub.set_rules(&format!(
        "resolve api.vicanso.dev {origin_addr}\n\
             webhook api.vicanso.dev/v1 http://{hook_addr}/hook both\n\
             webhook api.vicanso.dev/v2 http://{dead_addr}/dead res timeout=300ms"
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req_body = br#"{"cipherReq":1}"#;
    let req = format!(
        "POST http://api.vicanso.dev/v1/encrypt HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        req_body.len()
    );
    client.write_all(req.as_bytes()).await.unwrap();
    client.write_all(req_body).await.unwrap();
    let resp = read_h1_message(&mut client).await;
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.starts_with("HTTP/1.1 202 "), "{resp_text}");
    assert!(
        resp_text.to_ascii_lowercase().contains("x-hooked-res: yes"),
        "{resp_text}"
    );
    assert!(resp_text.contains("{\"decryptedRes\":true}"), "{resp_text}");

    let upstream = seen_origin.lock().unwrap().clone();
    assert!(
        upstream.starts_with("POST /v2/decrypted HTTP/1.1\r\n"),
        "{upstream}"
    );
    assert!(
        upstream.to_ascii_lowercase().contains("x-hooked-req: 1"),
        "{upstream}"
    );
    assert!(upstream.contains("{\"plainReq\":true}"), "{upstream}");

    let flow = hub
        .with_session(|s| s.get(1).cloned())
        .expect("flow recorded");
    assert!(flow.rule_hit.contains("webhook"));
    assert!(flow.comment.contains("req-hooked"));
    assert!(flow.comment.contains("res-hooked"));

    // Verify fail-open behavior when a response hook points to a closed local port.
    let origin2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin2_addr = origin2.local_addr().unwrap();
    let origin2_task = tokio::spawn(async move {
        let (mut sock, _) = origin2.accept().await.unwrap();
        let _ = read_h1_message(&mut sock).await;
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .await
            .unwrap();
    });
    hub.set_rules(&format!(
        "resolve api.vicanso.dev {origin2_addr}\n\
             webhook api.vicanso.dev/v2 http://{dead_addr}/dead res timeout=300ms"
    ));
    let mut client2 = TcpStream::connect(proxy_addr).await.unwrap();
    client2
        .write_all(b"GET http://api.vicanso.dev/v2/open HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp2 = read_h1_message(&mut client2).await;
    let resp2_text = String::from_utf8_lossy(&resp2);
    assert!(resp2_text.starts_with("HTTP/1.1 200 OK"), "{resp2_text}");
    assert!(resp2_text.ends_with("hello"), "{resp2_text}");
    let flow2 = hub
        .with_session(|s| s.get(2).cloned())
        .expect("flow2 recorded");
    assert!(
        flow2.comment.contains("[webhook failed:"),
        "{}",
        flow2.comment
    );

    origin_task.abort();
    origin2_task.abort();
    hook_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn desktop_hub_put_inbound_flows_and_body_single_pass_validation() {
    let dir = std::env::temp_dir().join(format!("zniff-hub-inbound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
    let hooks_arc = hub.hooks().unwrap();
    let hooks = hooks_arc
        .as_any()
        .downcast_ref::<crate::desktop_hub::DesktopProxyHooks>()
        .unwrap();

    let id = "11111111-1111-4111-8111-111111111111";
    let exp = crate::clock::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600;
    let doc = format!(
        r#"{{"expires":{exp},"filter":"","omitted":0,"rev":1,"incremental":true,"ids":[7],"flows":[{{"id":7,"method":"GET","host":"api.vicanso.dev","path":"/ping","url":"https://api.vicanso.dev/ping","status":200,"request_body_spilled":true,"response_body_spilled":true}}]}}"#
    );
    assert!(hooks.put_inbound_flows(&hub, id, doc.as_bytes()).is_ok());
    let stored = hooks.inbound_document(&hub, id).unwrap();
    assert!(stored.contains("\"incremental\":false"), "{stored}");

    let body_doc = br#"{"request_body":"{\"q\":1}","response_body":"pong","messages":[]}"#;
    assert!(hooks.put_inbound_body(&hub, id, 7, body_doc).is_ok());
    assert!(hooks.inbound_body(&hub, id, 7).is_some());

    assert_eq!(
        hooks.put_inbound_flows(&hub, id, b"[]").unwrap_err().status,
        400
    );
    assert_eq!(
        hooks
            .put_inbound_flows(&hub, id, br#"{"expires":1,"flows":[]}"#)
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        hooks
            .put_inbound_body(&hub, id, 7, b"not-json")
            .unwrap_err()
            .status,
        400
    );

    let _ = std::fs::remove_dir_all(&dir);
}
