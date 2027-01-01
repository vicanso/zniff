use super::*;

#[tokio::test]
async fn response_break_can_replace_status_and_body() {
    let dir = std::env::temp_dir().join(format!("zniff-break-res-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 2048];
        let _ = sock.read(&mut buf).await.unwrap();
        let body = b"orig";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
    });
    hub.set_rules("break-res 127.0.0.1/hi");
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let hub_wait = hub.clone();
    let waiter = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait.paused_id() == Some(1) {
                assert_eq!(
                    hub_wait.paused().map(|(_, side)| side),
                    Some(BreakSide::Response)
                );
                hub_wait.resolve_break(BreakDecision {
                    drop: false,
                    headers: None,
                    body: Some(b"edited".to_vec()),
                    status: Some(201),
                });
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("响应断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/hi HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    waiter.await.unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("201"), "{text}");
    assert!(text.contains("edited"), "{text}");
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(201));
    assert_eq!(flow.response_body, b"edited");
    assert!(flow.finished_at.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_response_break_can_replace_status_and_marks_finished() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-https-break-res-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let mut server_config = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut buf = vec![0u8; 1024];
        let _ = tls.read(&mut buf).await.unwrap();
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\norig")
            .await
            .unwrap();
        let _ = tls.shutdown().await;
    });

    hub.set_rules("break-res 127.0.0.1/hi");
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });

    let hub_wait = hub.clone();
    let waiter = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait.paused_id() == Some(1) {
                hub_wait.touch_break();
                assert_eq!(
                    hub_wait.paused().map(|(_, side)| side),
                    Some(BreakSide::Response)
                );
                hub_wait.resolve_break(BreakDecision {
                    drop: false,
                    headers: None,
                    body: None,
                    status: Some(201),
                });
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("HTTPS 响应断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
    tcp.write_all(connect.as_bytes()).await.unwrap();
    read_http_head(&mut tcp).await;

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_config = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let mut tls = timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::IpAddress(origin_addr.ip().into()), tcp),
    )
    .await
    .expect("客户端 TLS 超时")
    .expect("客户端 TLS");

    let req = format!(
        "GET /hi HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        origin_addr.ip()
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), tls.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    waiter.await.unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("201"), "{text}");
    assert!(text.contains("orig"), "{text}");
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(201));
    assert_eq!(flow.response_body, b"orig");
    assert!(flow.finished_at.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn breakpoint_drop_closes_client_connection_and_marks_failed() {
    let dir = std::env::temp_dir().join(format!("zniff-break-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = origin.accept().await {
            let _ = read_header_block(&mut sock).await;
            let _ = sock
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                    )
                    .await;
        }
    });
    hub.set_rules("break 127.0.0.1/hold\nbreak-res 127.0.0.1/hold-res");
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    // 1. Request breakpoint drop
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"GET http://127.0.0.1:9/hold HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n")
        .await
        .unwrap();
    let hub_wait = hub.clone();
    let waiter = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait.paused_id() == Some(1) {
                hub_wait.resolve_break(BreakDecision {
                    drop: true,
                    headers: None,
                    body: None,
                    status: None,
                });
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let mut resp = Vec::new();
    let _ = timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap();
    waiter.await.unwrap();
    assert!(
        resp.is_empty(),
        "dropped request breakpoint must not write HTTP 204: {:?}",
        String::from_utf8_lossy(&resp)
    );

    // 2. Response breakpoint drop (origin returned 200 OK, drop clears status -> None)
    let mut client2 = TcpStream::connect(proxy_addr).await.unwrap();
    client2
            .write_all(
                format!(
                    "GET http://{origin_addr}/hold-res HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    let hub_wait2 = hub.clone();
    let waiter2 = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait2.paused_id() == Some(2) {
                hub_wait2.resolve_break(BreakDecision {
                    drop: true,
                    headers: None,
                    body: None,
                    status: None,
                });
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("响应断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let mut resp2 = Vec::new();
    let _ = timeout(Duration::from_secs(5), client2.read_to_end(&mut resp2))
        .await
        .unwrap();
    waiter2.await.unwrap();
    assert!(
        resp2.is_empty(),
        "dropped response breakpoint must not write HTTP 204: {:?}",
        String::from_utf8_lossy(&resp2)
    );

    hub.with_session(|session| {
        for fid in [1u64, 2u64] {
            let flow = session.get(fid).expect("flow");
            assert_eq!(flow.status, None);
            assert_eq!(flow.error.as_deref(), Some("断点丢弃"));
            assert!(flow.finished_at.is_some());
        }
        assert_eq!(session.ids_matching("失败"), vec![1, 2]);
        let stats = session.filtered_stats("");
        assert_eq!(stats.s2xx, 0);
        assert_eq!(stats.failed, 2);
        let facets = session.facets();
        assert_eq!(facets.domains[0].error_count, 2);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_break_continue_rewrites_the_request() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-https-break-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules("break 127.0.0.1/hold");
    let hub = Arc::new(hub);
    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let req = read_h1_message(&mut tls).await;
        *seen_task.lock().unwrap() = String::from_utf8_lossy(&req).into_owned();
        tls.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\ncontinued",
        )
        .await
        .unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let hub_wait = hub.clone();
    let waiter = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait.paused_id() == Some(1) {
                assert!(hub_wait.resolve_break(BreakDecision {
                    drop: false,
                    headers: Some(vec![
                        ("Host".into(), "127.0.0.1".into()),
                        ("X-Edit".into(), "yes".into()),
                        ("Content-Length".into(), "99".into()),
                    ]),
                    body: Some(b"abcdef".to_vec()),
                    status: None,
                }));
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let mut tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls.write_all(b"POST /hold HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 8\r\nConnection: close\r\n\r\noriginal")
            .await
            .unwrap();
    let resp = read_h1_message(&mut tls).await;
    waiter.await.unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("continued"), "{text}");
    let origin_text = seen.lock().unwrap().clone();
    assert!(origin_text.contains("x-edit: yes"), "{origin_text}");
    assert!(origin_text.contains("Content-Length: 6"), "{origin_text}");
    assert!(origin_text.ends_with("abcdef"), "{origin_text}");
    assert!(!origin_text.contains("original"), "{origin_text}");
    let flow = hub.with_session(|session| session.get(1).cloned()).unwrap();
    assert_eq!(flow.request_body, b"abcdef");
    assert_eq!(flow.response_body, b"continued");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_break_drop_does_not_reach_the_origin() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-break-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules("break 127.0.0.1/hold");
    let hub = Arc::new(hub);
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_task = hits.clone();
    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let Ok(tls) = acceptor.accept(sock).await else {
            return;
        };
        let hits_task = hits_task.clone();
        let service = hyper::service::service_fn(move |_req: Request<Incoming>| {
            hits_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
                    Bytes::from_static(b"origin"),
                )))
            }
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let hub_wait = hub.clone();
    let waiter = tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if hub_wait.paused_id().is_some() {
                assert!(hub_wait.resolve_break(BreakDecision {
                    drop: true,
                    headers: None,
                    body: None,
                    status: None,
                }));
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("断点没有暂停");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;
    let req = Request::builder()
        .method(Method::GET)
        .uri("/hold")
        .body(Full::new(Bytes::new()))
        .unwrap();
    let res = sender.send_request(req).await;
    waiter.await.unwrap();
    assert!(res.is_err(), "expected H2 stream reset on breakpoint drop");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    let flow = hub
        .with_session(|session| session.flows().into_iter().next())
        .unwrap();
    assert_eq!(flow.status, None);
    assert_eq!(flow.error.as_deref(), Some("断点丢弃"));
    assert!(flow.finished_at.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn breakpoint_fifo_queue_and_local_app_cache_work() {
    let dir = std::env::temp_dir().join(format!("zniff-break-q-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let h1 = hub.clone();
    let w1 = tokio::spawn(async move { h1.wait_break(10, BreakSide::Request).await });
    wait_paused_len(&hub, 1).await;
    let h2 = hub.clone();
    let w2 = tokio::spawn(async move { h2.wait_break(20, BreakSide::Response).await });
    wait_paused_len(&hub, 2).await;
    let h3 = hub.clone();
    let w3 = tokio::spawn(async move { h3.wait_break(30, BreakSide::Request).await });
    wait_paused_len(&hub, 3).await;
    assert_eq!(hub.paused(), Some((10, BreakSide::Request)));

    assert!(hub.resolve_break(BreakDecision {
        drop: true,
        headers: None,
        body: None,
        status: None,
    }));
    let d1 = w1.await.unwrap();
    assert!(d1.drop);

    assert_eq!(hub.paused_queue_len(), 2);
    assert_eq!(hub.paused(), Some((20, BreakSide::Response)));

    assert_eq!(hub.resolve_all_breaks(), 2);
    assert_eq!(hub.paused_queue_len(), 0);
    let d2 = w2.await.unwrap();
    let d3 = w3.await.unwrap();
    assert!(!d2.drop);
    assert!(!d3.drop);

    store_cached_local_app(65431, "curl".into());
    assert_eq!(cached_local_app(65431).as_deref(), Some("curl"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn promote_break_selects_that_slot_without_releasing_the_others() {
    let dir = std::env::temp_dir().join(format!("zniff-break-promote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let h1 = hub.clone();
    let w1 = tokio::spawn(async move { h1.wait_break(10, BreakSide::Request).await });
    wait_paused_len(&hub, 1).await;
    let h2 = hub.clone();
    let w2 = tokio::spawn(async move { h2.wait_break(20, BreakSide::Response).await });
    wait_paused_len(&hub, 2).await;
    let h3 = hub.clone();
    let mut w3 = tokio::spawn(async move { h3.wait_break(30, BreakSide::Request).await });
    wait_paused_len(&hub, 3).await;
    assert_eq!(
        hub.paused_queue(),
        vec![
            (10, BreakSide::Request),
            (20, BreakSide::Response),
            (30, BreakSide::Request),
        ]
    );
    assert!(hub.promote_break(30));
    assert_eq!(hub.paused(), Some((30, BreakSide::Request)));
    assert_eq!(
        hub.paused_queue(),
        vec![
            (30, BreakSide::Request),
            (10, BreakSide::Request),
            (20, BreakSide::Response),
        ]
    );
    assert!(!hub.promote_break(99));
    assert_eq!(hub.paused_queue_len(), 3);
    assert!(hub.promote_break(30));
    assert_eq!(hub.paused_queue()[0], (30, BreakSide::Request));

    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !w1.is_finished(),
        "promoting another slot released the first"
    );
    assert!(!w2.is_finished());

    assert!(hub.resolve_break(BreakDecision {
        drop: true,
        headers: None,
        body: None,
        status: None,
    }));
    let dropped = timeout(Duration::from_secs(2), &mut w3)
        .await
        .expect("promoted break did not finish")
        .unwrap();
    assert!(dropped.drop);
    assert_eq!(hub.paused(), Some((10, BreakSide::Request)));
    assert_eq!(hub.paused_queue_len(), 2);

    assert_eq!(hub.resolve_all_breaks(), 2);
    let kept_first = w1.await.unwrap();
    let kept_second = w2.await.unwrap();
    assert!(!kept_first.drop);
    assert!(!kept_second.drop);
    assert!(hub.paused_queue().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
