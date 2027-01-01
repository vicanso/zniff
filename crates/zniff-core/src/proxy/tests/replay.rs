use super::*;
use crate::session::Flow;

#[test]
fn import_har_restores_timing_after_mark_finished() {
    let dir = std::env::temp_dir().join(format!("zniff-har-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Hub::new(ca).unwrap();
    let har = serde_json::json!({
        "log": {
            "entries": [{
                "startedDateTime": "2023-11-14T22:13:20.000Z",
                "time": 40,
                "request": {
                    "method": "POST",
                    "url": "http://example.com/v1",
                    "httpVersion": "HTTP/1.1",
                    "headers": [],
                    "bodySize": 18,
                    "postData": {"mimeType": "text/plain", "text": "hi"}
                },
                "response": {
                    "status": 200,
                    "httpVersion": "HTTP/1.1",
                    "headers": [],
                    "bodySize": 4,
                    "content": {"mimeType": "text/plain", "text": "ok"}
                },
                "timings": {"wait": 15, "receive": 25}
            }]
        }
    });
    assert_eq!(hub.import_har(&har), 1);
    let flow = hub.with_session(|session| session.get(1).cloned()).unwrap();
    assert_eq!(flow.request_body, b"hi");
    assert_eq!(flow.response_body, b"ok");
    assert_eq!(flow.request_bytes, 18);
    assert_eq!(flow.response_bytes, 4);
    let wait = flow
        .response_at
        .unwrap()
        .duration_since(flow.started)
        .unwrap();
    let total = flow
        .finished_at
        .unwrap()
        .duration_since(flow.started)
        .unwrap();
    assert_eq!(wait, Duration::from_millis(15));
    assert_eq!(total, Duration::from_millis(40));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn replay_override_recalculates_content_length_and_skips_rules() {
    let dir = std::env::temp_dir().join(format!("zniff-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let file = dir.join("mapped.txt");
    std::fs::write(&file, b"from-rule").unwrap();
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    hub.set_rules(&format!("map-local 127.0.0.1/new {}", file.display()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let req = read_h1_message(&mut sock).await;
        *seen_task.lock().unwrap() = req;
        sock.write_all(
            b"HTTP/1.1 201 Created\r\nContent-Length: 4\r\nConnection: close\r\n\r\nokay",
        )
        .await
        .unwrap();
    });
    let id = hub.with_session(|session| {
        session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "127.0.0.1".into(),
            path: "/old".into(),
            url: format!("http://{origin_addr}/old"),
            request_headers: vec![
                ("Host".into(), origin_addr.to_string()),
                ("Content-Length".into(), "1".into()),
                ("X-Old".into(), "keep".into()),
            ],
        })
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    hub.replay_later(
        id,
        ReplayOverride {
            method: Some("POST".into()),
            url: Some(format!("http://{origin_addr}/new?x=1")),
            headers: Some(vec![
                ("Content-Length".into(), "1".into()),
                ("X-Edit".into(), "yes".into()),
                ("Host".into(), "wrong.test".into()),
            ]),
            body: Some(b"abcdef".to_vec()),
        },
        move |result| {
            let _ = tx.send(result);
        },
    );
    let new_id = timeout(Duration::from_secs(5), rx)
        .await
        .expect("重放超时")
        .expect("重放任务中断")
        .expect("重放失败");
    let text = String::from_utf8(seen.lock().unwrap().clone()).unwrap();
    assert!(text.starts_with("POST /new?x=1 HTTP/1.1"), "{text}");
    assert!(text.contains("Content-Length: 6\r\n"), "{text}");
    assert!(!text.contains("Content-Length: 1"), "{text}");
    assert!(text.contains("X-Edit: yes"), "{text}");
    assert!(!text.contains("X-Old"), "{text}");
    assert!(
        !text.to_ascii_lowercase().contains("host: wrong.test"),
        "{text}"
    );
    assert!(text.ends_with("abcdef"), "{text}");
    let flow = hub
        .with_session(|session| session.get(new_id).cloned())
        .unwrap();
    assert_eq!(flow.method, "POST");
    assert!(flow.url.contains("/new?x=1"), "{}", flow.url);
    assert_eq!(flow.status, Some(201));
    assert_eq!(flow.request_body, b"abcdef");
    assert_eq!(flow.response_body, b"okay");
    let _ = std::fs::remove_dir_all(&dir);
}

async fn verify_flaky_and_concurrent_replay(hub: &Arc<Hub>, source_flow: &Flow, source_id: u64) {
    let flaky_origin = listen().await.unwrap();
    let flaky_addr = flaky_origin.local_addr().unwrap();
    tokio::spawn(async move {
        for seq in 1..=3u32 {
            let (mut socket, _) = flaky_origin.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await.unwrap();
            if seq == 2 {
                drop(socket);
                continue;
            }
            let body = format!("flaky-{seq}");
            let res = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(res.as_bytes()).await.unwrap();
        }
    });
    let mut flaky_source = source_flow.clone();
    flaky_source.host = flaky_addr.to_string();
    flaky_source.url = format!("http://{flaky_addr}/repeat-target");
    flaky_source.request_headers = vec![("Host".into(), flaky_addr.to_string())];
    let flaky_ids = replay_batch(
        hub.clone(),
        flaky_source,
        3,
        1,
        0,
        ReplayOverride::default(),
    )
    .await
    .unwrap();
    assert_eq!(flaky_ids.len(), 3);
    let first = hub
        .with_session(|session| session.get(flaky_ids[0]).cloned())
        .unwrap();
    let second = hub
        .with_session(|session| session.get(flaky_ids[1]).cloned())
        .unwrap();
    let third = hub
        .with_session(|session| session.get(flaky_ids[2]).cloned())
        .unwrap();
    assert_eq!(first.status, Some(200));
    assert_eq!(second.status, None);
    assert!(second.error.is_some());
    assert_eq!(third.status, Some(200));
    assert_eq!(String::from_utf8_lossy(&third.response_body), "flaky-3");

    let conc_origin = listen().await.unwrap();
    let conc_addr = conc_origin.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..4 {
            let (mut socket, _) = conc_origin.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();
                let body = "conc-ok";
                let res = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(res.as_bytes()).await.unwrap();
            });
        }
    });
    let mut conc_source = source_flow.clone();
    conc_source.host = conc_addr.to_string();
    conc_source.url = format!("http://{conc_addr}/repeat-conc");
    conc_source.request_headers = vec![("Host".into(), conc_addr.to_string())];
    conc_source.comment = "load-test".into();
    let conc_ids = replay_batch(hub.clone(), conc_source, 4, 3, 0, ReplayOverride::default())
        .await
        .unwrap();
    assert_eq!(conc_ids.len(), 4);
    for (idx, id) in conc_ids.iter().enumerate() {
        let flow = hub
            .with_session(|session| session.get(*id).cloned())
            .unwrap();
        assert_eq!(flow.status, Some(200));
        assert_eq!(
            flow.comment,
            format!("load-test · repeat:{source_id} ({}/4)", idx + 1)
        );
    }
}

#[tokio::test]
async fn replay_batch_repeats_sequentially_and_records_each_flow() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-repeat-batch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let origin = listen().await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        for seq in 1..=3u32 {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await.unwrap();
            let body = format!("hit-{seq}");
            let res = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(res.as_bytes()).await.unwrap();
        }
    });

    let source_id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: origin_addr.to_string(),
        path: "/repeat-target".into(),
        url: format!("http://{origin_addr}/repeat-target"),
        request_headers: vec![("Host".into(), origin_addr.to_string())],
    });
    hub.set_response(source_id, 200, Vec::new(), None);
    hub.mark_finished(source_id);
    let source_flow = hub
        .with_session(|session| session.hydrated(source_id))
        .unwrap();

    let ids = replay_batch(
        hub.clone(),
        source_flow.clone(),
        3,
        1,
        5,
        ReplayOverride::default(),
    )
    .await
    .unwrap();
    assert_eq!(ids.len(), 3);
    for (idx, id) in ids.iter().enumerate() {
        let flow = hub
            .with_session(|session| session.get(*id).cloned())
            .unwrap();
        assert_eq!(flow.status, Some(200));
        assert_eq!(
            String::from_utf8_lossy(&flow.response_body),
            format!("hit-{}", idx + 1)
        );
        assert!(
            flow.comment
                .contains(&format!("repeat:{source_id} ({}/3)", idx + 1))
        );
    }
    let repeat_filtered =
        hub.with_session(|session| session.flows_matching(&format!("repeat:{source_id}")));
    assert_eq!(repeat_filtered.len(), 4);

    verify_flaky_and_concurrent_replay(&hub, &source_flow, source_id).await;
    assert_eq!(throttle_sleep_duration(4096, Some(4096)).as_millis(), 1000);

    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_pure_h2_gzip_origin(
    server: rustls::ServerConfig,
) -> (std::net::SocketAddr, Arc<AtomicU64>) {
    use std::io::Write as _;

    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let hits = Arc::new(AtomicU64::new(0));
    let hits_bg = hits.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = origin.accept().await {
            let acceptor = acceptor.clone();
            let hits_bg = hits_bg.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(sock).await else {
                    return;
                };
                assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
                let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                    let hits_bg = hits_bg.clone();
                    async move {
                        let n = hits_bg.fetch_add(1, Ordering::SeqCst) + 1;
                        let method = req.method().to_string();
                        let pq = req
                            .uri()
                            .path_and_query()
                            .map(|p| p.as_str().to_string())
                            .unwrap_or_default();
                        let req_bytes = req.into_body().collect().await.unwrap().to_bytes();
                        let plain = serde_json::json!({
                            "hit": n,
                            "method": method,
                            "path": pq,
                            "req": String::from_utf8_lossy(&req_bytes),
                        })
                        .to_string();
                        let mut gz =
                            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                        gz.write_all(plain.as_bytes()).unwrap();
                        let compressed = gz.finish().unwrap();
                        let resp = Response::builder()
                            .status(StatusCode::CREATED)
                            .header("content-type", "application/json")
                            .header("content-encoding", "gzip")
                            .header("x-origin-proto", "h2")
                            .body(Full::new(Bytes::from(compressed)))
                            .unwrap();
                        Ok::<_, std::convert::Infallible>(resp)
                    }
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    (origin_addr, hits)
}

#[tokio::test]
async fn replay_batch_and_compose_support_pure_h2_origin_without_pooling() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, hits) = spawn_pure_h2_gzip_origin(server).await;

    let (tx_comp, rx_comp) = tokio::sync::oneshot::channel();
    hub.send_composed_later(
        ReplayOverride {
            method: Some("POST".into()),
            url: Some(format!(
                "https://127.0.0.1:{}/v2/compose",
                origin_addr.port()
            )),
            headers: Some(vec![("Content-Type".into(), "application/json".into())]),
            body: Some(br#"{"compose":1}"#.to_vec()),
        },
        move |res| {
            let _ = tx_comp.send(res);
        },
    );
    let composed_id = timeout(Duration::from_secs(5), rx_comp)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let composed = hub
        .with_session(|s| s.hydrated(composed_id))
        .expect("composed flow");
    assert_eq!(composed.protocol, Protocol::Http2);
    assert_eq!(composed.status, Some(201));
    assert!(composed.response_at.is_some());
    assert!(composed.finished_at.is_some());
    assert!(!composed.conn_info.server_addr.is_empty());
    assert!(!composed.conn_info.tls_version.is_empty());
    assert!(composed.conn_info.tcp_ms.is_some());
    assert!(composed.conn_info.tls_ms.is_some());
    let composed_body = String::from_utf8(composed.response_body.clone()).unwrap();
    assert!(
        composed_body.contains(r#""path":"/v2/compose""#),
        "{composed_body}"
    );
    assert!(
        composed_body.contains(r#"\"compose\":1"#),
        "{composed_body}"
    );

    let (tx_rep, rx_rep) = tokio::sync::oneshot::channel();
    hub.replay_later(composed_id, ReplayOverride::default(), move |res| {
        let _ = tx_rep.send(res);
    });
    let replay_id = timeout(Duration::from_secs(5), rx_rep)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let replayed = hub
        .with_session(|s| s.hydrated(replay_id))
        .expect("replayed flow");
    assert_eq!(replayed.protocol, Protocol::Http2);
    assert_eq!(replayed.status, Some(201));
    assert!(
        replayed
            .response_headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("x-origin-proto") && v == "h2")
    );

    let (tx_batch, rx_batch) = tokio::sync::oneshot::channel();
    hub.replay_batch_later(
        composed_id,
        2,
        2,
        0,
        ReplayOverride::default(),
        move |res| {
            let _ = tx_batch.send(res);
        },
    );
    let batch_ids = timeout(Duration::from_secs(5), rx_batch)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(batch_ids.len(), 2);
    for bid in batch_ids {
        let bflow = hub.with_session(|s| s.hydrated(bid)).unwrap();
        assert_eq!(bflow.protocol, Protocol::Http2);
        assert_eq!(bflow.status, Some(201));
    }
    assert!(
        hub.h2_pool.lock().unwrap().is_empty(),
        "replay H2 connections must not enter h2_pool"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    let _ = std::fs::remove_dir_all(&dir);
}
