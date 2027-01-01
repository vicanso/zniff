use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::super::client::{PushEvent, delete_share, push_export, put_keep_alive, spawn_push};
use super::super::server::{Relay, parse_head, read_header, read_upload};
use super::super::{MAX_BODY, MAX_TTL, SLOT_CAP, normalize_base};
use super::{content_length, flows_json, future_expires, raw_exchange, sample_id};
use crate::proxy::{HubDesktopExt, ShareExport};

#[tokio::test]
async fn relay_put_auth_ttl_and_gzip_negotiation() {
    let relay = Relay::start("127.0.0.1:0".parse().unwrap(), "test-token").unwrap();
    let addr = relay.addr();
    let id = sample_id(1);
    let expires = future_expires(120);
    let document = flows_json("relay.example", expires + 10 * 365 * 24 * 3600, true);
    let put = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
        document.len()
    );
    let (status, _, _) = raw_exchange(addr, &put).await;
    assert_eq!(status, 204);

    let open = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
        document.len()
    );
    let (status, _, body) = raw_exchange(addr, &open).await;
    assert_eq!(status, 401);
    assert!(
        !body
            .windows(b"test-token".len())
            .any(|window| window == b"test-token")
    );

    let wrong = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer other\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    assert_eq!(raw_exchange(addr, &wrong).await.0, 401);

    let get = format!(
        "GET /s/{id}/flows.json?since=3 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    );
    let (status, head, body) = raw_exchange(addr, &get).await;
    assert_eq!(status, 200, "{head}");
    assert!(!head.to_ascii_lowercase().contains("content-encoding"));
    assert!(
        head.to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    assert!(head.to_ascii_lowercase().contains("connection: close"));
    assert_eq!(content_length(&head), body.len());
    let text = String::from_utf8(body).unwrap();
    assert!(text.contains("relay.example"), "{text}");
    assert!(text.contains("\"incremental\":false"), "{text}");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let stored = value["expires"].as_u64().unwrap();
    let now = future_expires(0);
    assert!(stored <= now + MAX_TTL.as_secs());
    assert!(stored + 5 >= now + MAX_TTL.as_secs());

    let gzip_get = format!(
        "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: deflate, gzip\r\nConnection: close\r\n\r\n"
    );
    let (status, head, packed) = raw_exchange(addr, &gzip_get).await;
    assert_eq!(status, 200);
    assert!(head.to_ascii_lowercase().contains("content-encoding: gzip"));
    assert_eq!(content_length(&head), packed.len());
    assert_eq!(&packed[..2], &[0x1f, 0x8b]);
    let mut decoder = flate2::read::GzDecoder::new(packed.as_slice());
    let mut inflated = String::new();
    std::io::Read::read_to_string(&mut decoder, &mut inflated).unwrap();
    assert_eq!(inflated, text);

    let identity = format!(
        "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip;q=0, identity\r\nConnection: close\r\n\r\n"
    );
    let (_, identity_head, identity_body) = raw_exchange(addr, &identity).await;
    assert!(
        !identity_head
            .to_ascii_lowercase()
            .contains("content-encoding")
    );
    assert_eq!(identity_body, text.as_bytes());

    let page = format!(
        "GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nAccept-Language: en\r\nConnection: close\r\n\r\n"
    );
    let (status, head, body) = raw_exchange(addr, &page).await;
    assert_eq!(status, 200);
    assert!(!head.to_ascii_lowercase().contains("content-encoding"));
    let html = String::from_utf8(body).unwrap();
    assert!(html.starts_with("<!DOCTYPE html") || html.contains("<html"));
    assert!(html.contains("zniff share"));
    assert!(html.contains(&format!("/s/{id}/flows.json")));
    assert!(html.contains("relay.example"));

    let zh_page = format!(
        "GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAccept-Language: zh-CN\r\nConnection: close\r\n\r\n"
    );
    let html = String::from_utf8(raw_exchange(addr, &zh_page).await.2).unwrap();
    assert!(html.contains("zniff 分享"));
    drop(relay);
}

#[tokio::test]
async fn relay_bodies_proxy_rejection_delete_and_slot_cap() {
    let relay = Relay::start("127.0.0.1:0".parse().unwrap(), "test-token").unwrap();
    let addr = relay.addr();
    let id = sample_id(1);
    let document = flows_json("relay.example", future_expires(120), false);
    let put = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
        document.len()
    );
    assert_eq!(raw_exchange(addr, &put).await.0, 204);

    let flow_body = r#"{"id":1,"response_body":"n"}"#;
    let early = sample_id(2);
    let early_put = format!(
        "PUT /s/{early}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
        flow_body.len()
    );
    assert_eq!(raw_exchange(addr, &early_put).await.0, 409);

    let body_put = format!(
        "PUT /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{flow_body}",
        flow_body.len()
    );
    assert_eq!(raw_exchange(addr, &body_put).await.0, 204);
    let body_get = format!(
        "GET /s/{id}/flows/1.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
    );
    let (status, head, body) = raw_exchange(addr, &body_get).await;
    assert_eq!(status, 200);
    assert!(!head.to_ascii_lowercase().contains("content-encoding"));
    assert_eq!(body, flow_body.as_bytes());

    let missing_body =
        format!("GET /s/{id}/flows/9.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let (status, _, body) = raw_exchange(addr, &missing_body).await;
    assert_eq!(status, 404);
    assert_eq!(body, b"{}");

    let install = format!("GET /zniff HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let (status, _, body) = raw_exchange(addr, &install).await;
    assert_eq!(status, 404);
    assert!(
        !body
            .windows(b"zniff CA".len())
            .any(|window| window == b"zniff CA")
    );
    assert_eq!(
        raw_exchange(
            addr,
            "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        403
    );
    assert_eq!(
        raw_exchange(
            addr,
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nConnection: close\r\n\r\n"
        )
        .await
        .0,
        403
    );

    let huge = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(raw_exchange(addr, &huge).await.0, 413);
    let stale = flows_json("old.example", 1, false);
    let stale_put = format!(
        "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stale}",
        stale.len()
    );
    assert_eq!(raw_exchange(addr, &stale_put).await.0, 400);

    let unauth_del =
        format!("DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    assert_eq!(raw_exchange(addr, &unauth_del).await.0, 401);
    let del = format!(
        "DELETE /s/{id} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(raw_exchange(addr, &del).await.0, 204);
    let gone = format!("GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let (status, _, body) = raw_exchange(addr, &gone).await;
    assert_eq!(status, 404);
    let page = String::from_utf8_lossy(&body);
    assert!(page.contains("分享已结束") || page.contains("Share ended"));
    assert_eq!(raw_exchange(addr, &del).await.0, 204);

    for index in 0..SLOT_CAP {
        let slot = sample_id(100 + index as u32);
        let document = flows_json("cap.example", future_expires(30), false);
        let message = format!(
            "PUT /s/{slot}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
            document.len()
        );
        assert_eq!(raw_exchange(addr, &message).await.0, 204, "{index}");
    }
    let overflow = sample_id(1000);
    let document = flows_json("cap.example", future_expires(30), false);
    let message = format!(
        "PUT /s/{overflow}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{document}",
        document.len()
    );
    assert_eq!(raw_exchange(addr, &message).await.0, 429);
    drop(relay);
}

#[tokio::test]
async fn capture_push_follows_the_session_and_deletes_on_stop() {
    let relay = Relay::start("127.0.0.1:0".parse().unwrap(), "push-token").unwrap();
    let addr = relay.addr();
    let dir = std::env::temp_dir().join(format!("zniff-relay-push-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
    let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
    hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "push.example".into(),
        path: "/one".into(),
        url: "http://push.example/one".into(),
        request_headers: vec![("Accept".into(), "text/plain".into())],
    });
    let (id, _) = hub.begin_share(Duration::from_secs(60), "");
    let base = normalize_base(&format!("http://{addr}")).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&events);
    let handle = spawn_push(
        Arc::clone(&hub),
        id.clone(),
        base,
        "push-token".into(),
        move |event| {
            let label = match event {
                PushEvent::Connected => "up".into(),
                PushEvent::Failed(err) => format!("down {err}"),
            };
            seen.lock().unwrap().push(label);
        },
    );
    let get =
        format!("GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let mut saw = false;
    for _ in 0..30 {
        let (status, _, body) = raw_exchange(addr, &get).await;
        if status == 200
            && body
                .windows(b"push.example".len())
                .any(|window| window == b"push.example")
        {
            saw = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw, "first snapshot was not pushed");

    hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "second.example".into(),
        path: "/two".into(),
        url: "http://second.example/two".into(),
        request_headers: Vec::new(),
    });
    let mut saw_second = false;
    for _ in 0..40 {
        let (status, _, body) = raw_exchange(addr, &get).await;
        if status == 200
            && body
                .windows(b"second.example".len())
                .any(|window| window == b"second.example")
        {
            saw_second = true;
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("\"incremental\":false"), "{text}");
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw_second, "later flow was not pushed");
    assert!(
        events.lock().unwrap().is_empty(),
        "a healthy push should not change the status: {:?}",
        events.lock().unwrap()
    );

    handle.stop();
    hub.end_share();
    let mut gone = false;
    for _ in 0..40 {
        if raw_exchange(addr, &get).await.0 == 404 {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "stop did not delete the relay share");
    let _ = std::fs::remove_dir_all(&dir);
    drop(relay);
}

#[tokio::test]
async fn prefixed_relay_round_trip() {
    let relay = Relay::start_with_options(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        "tok",
        "",
        "/zniff-relay",
    )
    .unwrap();
    let addr = relay.addr();
    let base = normalize_base(&format!("http://{addr}/zniff-relay")).unwrap();
    let id = sample_id(11);
    let export = ShareExport {
        rev: 1,
        document: flows_json("prefixed.example", future_expires(600), false),
        bodies: Vec::new(),
    };
    let mut last_rev = None;
    let mut pushed_bodies = HashSet::new();
    let mut conn = None;
    push_export(
        &base,
        "tok",
        &id,
        &export,
        &mut last_rev,
        &mut pushed_bodies,
        &mut conn,
    )
    .await
    .unwrap();

    for path in ["/health", "/zniff-relay/health"] {
        let (status, _, body) = raw_exchange(
            addr,
            &format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200, "{path}");
        assert_eq!(body, b"ok", "{path}");
    }

    let (status, _, html) = raw_exchange(
        addr,
        &format!("GET /zniff-relay/s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    let html_str = String::from_utf8_lossy(&html);
    assert!(
        html_str.contains(&format!("/zniff-relay/s/{id}/flows.json")),
        "{html_str}"
    );

    let (status, _, json_body) = raw_exchange(
        addr,
        &format!(
            "GET /zniff-relay/s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&json_body).contains("prefixed.example"));

    let (status, _, _) = raw_exchange(
        addr,
        &format!("GET /s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 404);

    delete_share(&base, "tok", &id).await.unwrap();
    let (status, _, _) = raw_exchange(
        addr,
        &format!("GET /zniff-relay/s/{id} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 404);
    drop(relay);
}

#[tokio::test]
async fn push_export_reuses_keep_alive_connection_and_reconnects_when_closed() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let reqs = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);
    let reqs_srv = Arc::clone(&reqs);
    let srv = tokio::spawn(async move {
        let (mut s1, _) = listener.accept().await.unwrap();
        accepts_srv.fetch_add(1, Ordering::Relaxed);
        for _ in 0..3 {
            let mut pend = Vec::new();
            let (hbytes, rest) = read_header(&mut s1, &mut pend).await.unwrap();
            pend = rest;
            let head = parse_head(&hbytes).unwrap();
            assert!(read_upload(&mut s1, &head, &mut pend).await.is_ok());
            reqs_srv.fetch_add(1, Ordering::Relaxed);
            s1.write_all(
                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
            )
            .await
            .unwrap();
        }
        drop(s1);

        let (mut s2, _) = listener.accept().await.unwrap();
        accepts_srv.fetch_add(1, Ordering::Relaxed);
        let mut pend = Vec::new();
        let (hbytes, rest) = read_header(&mut s2, &mut pend).await.unwrap();
        pend = rest;
        let head = parse_head(&hbytes).unwrap();
        assert!(read_upload(&mut s2, &head, &mut pend).await.is_ok());
        reqs_srv.fetch_add(1, Ordering::Relaxed);
        s2.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    });

    let base = normalize_base(&format!("http://{addr}")).unwrap();
    let id = sample_id(42);
    let export1 = ShareExport {
        rev: 1,
        document: flows_json("api.vicanso.dev", future_expires(600), false),
        bodies: vec![(1, "{}".into()), (2, "{}".into())],
    };
    let mut last_rev = None;
    let mut pushed_bodies = HashSet::new();
    let mut conn = None;
    push_export(
        &base,
        "tok",
        &id,
        &export1,
        &mut last_rev,
        &mut pushed_bodies,
        &mut conn,
    )
    .await
    .unwrap();
    assert!(conn.is_some());
    assert_eq!(accepts.load(Ordering::Relaxed), 1);
    assert_eq!(reqs.load(Ordering::Relaxed), 3);

    let export2 = ShareExport {
        rev: 2,
        document: flows_json("api.vicanso.dev", future_expires(600), false),
        bodies: Vec::new(),
    };
    push_export(
        &base,
        "tok",
        &id,
        &export2,
        &mut last_rev,
        &mut pushed_bodies,
        &mut conn,
    )
    .await
    .unwrap();
    assert!(conn.is_none());
    assert_eq!(accepts.load(Ordering::Relaxed), 2);
    assert_eq!(reqs.load(Ordering::Relaxed), 4);
    srv.await.unwrap();
}

#[tokio::test]
async fn relay_slot_caches_lazy_gzip_and_resets_on_new_put() {
    let relay = Relay::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), "tok").unwrap();
    let addr = relay.addr();
    let base = normalize_base(&format!("http://{addr}")).unwrap();
    let id = sample_id(43);
    let doc1 = flows_json("cdn.vicanso.dev", future_expires(600), false);
    let mut last_rev = None;
    let mut pushed = HashSet::new();
    let mut conn = None;
    push_export(
        &base,
        "tok",
        &id,
        &ShareExport {
            rev: 1,
            document: doc1,
            bodies: Vec::new(),
        },
        &mut last_rev,
        &mut pushed,
        &mut conn,
    )
    .await
    .unwrap();

    for _ in 0..2 {
        let (status, head, gz_body) = raw_exchange(
            addr,
            &format!(
                "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
            ),
        )
        .await;
        assert_eq!(status, 200);
        assert!(head.to_ascii_lowercase().contains("content-encoding: gzip"));
        let mut dec = flate2::read::GzDecoder::new(gz_body.as_slice());
        let mut plain = String::new();
        std::io::Read::read_to_string(&mut dec, &mut plain).unwrap();
        assert!(plain.contains("cdn.vicanso.dev"));
    }

    let doc2 = flows_json("updated.vicanso.dev", future_expires(600), false);
    push_export(
        &base,
        "tok",
        &id,
        &ShareExport {
            rev: 2,
            document: doc2,
            bodies: Vec::new(),
        },
        &mut last_rev,
        &mut pushed,
        &mut conn,
    )
    .await
    .unwrap();
    let (status, _, gz_body2) = raw_exchange(
        addr,
        &format!(
            "GET /s/{id}/flows.json HTTP/1.1\r\nHost: {addr}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    let mut dec2 = flate2::read::GzDecoder::new(gz_body2.as_slice());
    let mut plain2 = String::new();
    std::io::Read::read_to_string(&mut dec2, &mut plain2).unwrap();
    assert!(plain2.contains("updated.vicanso.dev"));
    assert!(!plain2.contains("cdn.vicanso.dev"));
}

#[tokio::test]
async fn relay_keep_alive_closes_on_401_and_413() {
    let dir = std::env::temp_dir().join(format!("zniff-relay-ka-err-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
    let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
    let sync = hub.mobile_sync();
    let relay = Relay::start_with_mobile_sync(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        "tok",
        "",
        "",
        hub,
        sync,
    )
    .unwrap();
    let addr = relay.addr();

    let mut s_401 = TcpStream::connect(addr).await.unwrap();
    s_401
        .write_all(
            b"POST /sync/flows HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer wrong\r\nContent-Length: 64\r\nConnection: keep-alive\r\n\r\n",
        )
        .await
        .unwrap();
    let mut buf_401 = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), s_401.read_to_end(&mut buf_401))
        .await
        .unwrap()
        .unwrap();
    let head_401 = String::from_utf8_lossy(&buf_401);
    assert!(head_401.starts_with("HTTP/1.1 401"), "{head_401}");
    assert!(
        head_401.to_ascii_lowercase().contains("connection: close"),
        "{head_401}"
    );

    let id = sample_id(44);
    let mut s_413 = TcpStream::connect(addr).await.unwrap();
    s_413
        .write_all(
            format!(
                "PUT /s/{id}/flows.json HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                MAX_BODY + 1
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut buf_413 = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), s_413.read_to_end(&mut buf_413))
        .await
        .unwrap()
        .unwrap();
    let head_413 = String::from_utf8_lossy(&buf_413);
    assert!(head_413.starts_with("HTTP/1.1 413"), "{head_413}");
    assert!(
        head_413.to_ascii_lowercase().contains("connection: close"),
        "{head_413}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn put_keep_alive_drops_chunked_and_non_2xx_client_conns() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    let mock_srv = tokio::spawn(async move {
        let (mut c1, _) = listener.accept().await.unwrap();
        let mut p1 = Vec::new();
        let (hb1, rest1) = read_header(&mut c1, &mut p1).await.unwrap();
        p1 = rest1;
        let h1 = parse_head(&hb1).unwrap();
        assert!(read_upload(&mut c1, &h1, &mut p1).await.is_ok());
        c1.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n2\r\nok\r\n0\r\n\r\n",
        )
        .await
        .unwrap();

        let (mut c2, _) = listener.accept().await.unwrap();
        let mut p2 = Vec::new();
        let (hb2, rest2) = read_header(&mut c2, &mut p2).await.unwrap();
        p2 = rest2;
        let h2 = parse_head(&hb2).unwrap();
        assert!(read_upload(&mut c2, &h2, &mut p2).await.is_ok());
        c2.write_all(
            b"HTTP/1.1 500 Server Error\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
        )
        .await
        .unwrap();

        let (mut c3, _) = listener.accept().await.unwrap();
        let mut p3 = Vec::new();
        let (hb3, rest3) = read_header(&mut c3, &mut p3).await.unwrap();
        p3 = rest3;
        let h3 = parse_head(&hb3).unwrap();
        assert!(read_upload(&mut c3, &h3, &mut p3).await.is_ok());
        c3.write_all(
            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
        )
        .await
        .unwrap();
    });

    let base = normalize_base(&format!("http://{mock_addr}")).unwrap();
    let mut conn = None;
    put_keep_alive(
        &base,
        "tok",
        "/s/a/flows.json",
        b"{}",
        "application/json",
        &mut conn,
    )
    .await
    .unwrap();
    assert!(conn.is_none(), "chunked response must drop cached conn");

    let err = put_keep_alive(
        &base,
        "tok",
        "/s/a/flows.json",
        b"{}",
        "application/json",
        &mut conn,
    )
    .await
    .unwrap_err();
    assert_eq!(err.status, 500);
    assert!(conn.is_none(), "non-2xx response must drop cached conn");

    put_keep_alive(
        &base,
        "tok",
        "/s/a/flows.json",
        b"{}",
        "application/json",
        &mut conn,
    )
    .await
    .unwrap();
    assert!(conn.is_some());
    mock_srv.await.unwrap();
}
