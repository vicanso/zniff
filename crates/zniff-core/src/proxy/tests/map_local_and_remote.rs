use super::*;

#[tokio::test]
async fn map_local_answers_without_dialing() {
    let dir = std::env::temp_dir().join(format!("zniff-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let file = dir.join("body.txt");
    std::fs::write(&file, b"from-file").unwrap();
    hub.set_rules(&format!("map-local 127.0.0.1/hi {}", file.display()));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"GET http://127.0.0.1:9/hi HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("200"), "{text}");
    assert!(text.contains("from-file"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn map_local_status_and_cors_preflight() {
    let dir = std::env::temp_dir().join(format!("zniff-mock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let file = dir.join("body.txt");
    std::fs::write(&file, b"nope").unwrap();
    hub.set_rules(&format!(
            "map-local 127.0.0.1/hi {} status=429\ncors 127.0.0.1\nheader 127.0.0.1 res set X-Zniff yes\n",
            file.display()
        ));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"GET http://127.0.0.1:9/hi HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("429"), "{text}");
    assert!(text.to_ascii_lowercase().contains("x-zniff: yes"), "{text}");
    assert!(
        text.to_ascii_lowercase()
            .contains("access-control-allow-origin: *"),
        "{text}"
    );

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"OPTIONS http://127.0.0.1:9/other HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("204"), "{text}");
    assert!(
        text.to_ascii_lowercase()
            .contains("access-control-allow-origin: *"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_map_local_answers_from_the_file() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-https-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let file = dir.join("body.txt");
    std::fs::write(&file, b"from-file").unwrap();
    hub.set_rules(&format!("map-local 127.0.0.1/hi {}", file.display()));
    let hub = Arc::new(hub);
    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let (origin_addr, seen_rx) = spawn_tls_sink(server);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let mut tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls.write_all(b"GET /hi HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp = read_h1_message(&mut tls).await;
    drop(tls);
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("200"), "{text}");
    assert!(text.contains("from-file"), "{text}");
    let seen = timeout(Duration::from_secs(3), seen_rx)
        .await
        .expect("timed out waiting for sink close")
        .unwrap();
    assert!(seen.is_empty(), "map local 仍把请求送到了源站");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_map_remote_fetches_the_other_origin() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-https-remote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let remote = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_addr = remote.local_addr().unwrap();
    hub.set_rules(&format!(
        "map-remote 127.0.0.1/hi http://{remote_addr}/landed"
    ));
    let hub = Arc::new(hub);
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = remote.accept().await.unwrap();
        let req = read_h1_message(&mut sock).await;
        *seen_task.lock().unwrap() = String::from_utf8_lossy(&req).into_owned();
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nremote-ok",
        )
        .await
        .unwrap();
    });
    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let (origin_addr, _) = spawn_tls_sink(server);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let mut tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls.write_all(b"GET /hi HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp = read_h1_message(&mut tls).await;
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("remote-ok"), "{text}");
    let remote_text = seen.lock().unwrap().clone();
    assert!(remote_text.contains("/landed"), "{remote_text}");
    let flow = hub.with_session(|session| session.get(1).cloned()).unwrap();
    assert!(flow.url.contains("/landed"), "{}", flow.url);
    assert_eq!(flow.response_body, b"remote-ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_map_remote_preserves_subpath_query_host_and_origin_form() {
    crate::tls_provider::install_default_crypto_provider();
    let dir =
        std::env::temp_dir().join(format!("zniff-https-remote-subpath-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());

    let remote = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_addr = remote.local_addr().unwrap();
    hub.set_rules(&format!("map-remote 127.0.0.1/api http://{remote_addr}/v2"));
    let hub = Arc::new(hub);
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = remote.accept().await.unwrap();
        let req = read_h1_message(&mut sock).await;
        *seen_task.lock().unwrap() = String::from_utf8_lossy(&req).into_owned();
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nremote-ok",
        )
        .await
        .unwrap();
    });

    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let (origin_addr, _) = spawn_tls_sink(server);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls.write_all(
        b"GET /api/users?id=1 HTTP/1.1\r\nHost: client-custom.test\r\nConnection: close\r\n\r\n",
    )
    .await
    .unwrap();
    let resp = read_h1_message(&mut tls).await;
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("remote-ok"), "{text}");

    let remote_text = seen.lock().unwrap().clone();
    // 1. Verify origin-form request line (NOT absolute-form "GET http://...")
    assert!(
        remote_text.starts_with("GET /v2/users?id=1 HTTP/1.1\r\n"),
        "Expected origin-form request line, got: {remote_text}"
    );
    // 2. Verify Host header was rewritten to destination authority
    assert!(
        remote_text
            .to_ascii_lowercase()
            .contains(&format!("host: {remote_addr}\r\n")),
        "Expected rewritten Host header {remote_addr}, got: {remote_text}"
    );
    // 3. Verify original Host was NOT forwarded
    assert!(
        !remote_text.contains("client-custom.test"),
        "Original Host leaked: {remote_text}"
    );

    let flow = hub.with_session(|session| session.get(1).cloned()).unwrap();
    assert_eq!(flow.url, format!("http://{remote_addr}/v2/users?id=1"));
    assert_eq!(flow.path, "/v2/users?id=1");
    assert_eq!(flow.host, "127.0.0.1");
    assert_eq!(flow.response_body, b"remote-ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_map_remote_preserves_subpath_query_and_rewrites_host() {
    let dir = std::env::temp_dir().join(format!("zniff-plain-remote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Hub::new(ca.clone()).unwrap();

    let remote = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote_addr = remote.local_addr().unwrap();
    hub.set_rules(&format!("map-remote fake.test/api http://{remote_addr}/v2"));
    let hub = Arc::new(hub);
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = remote.accept().await.unwrap();
        let req = read_h1_message(&mut sock).await;
        *seen_task.lock().unwrap() = String::from_utf8_lossy(&req).into_owned();
        sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\nplain-remote-ok",
        )
        .await
        .unwrap();
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
            .write_all(
                b"GET http://fake.test/api/users?id=1 HTTP/1.1\r\nHost: fake.test\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
    let resp = read_h1_message(&mut client).await;
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("plain-remote-ok"), "{text}");

    let remote_text = seen.lock().unwrap().clone();
    assert!(
        remote_text.starts_with("GET /v2/users?id=1 HTTP/1.1\r\n"),
        "Expected origin-form request line, got: {remote_text}"
    );
    assert!(
        remote_text
            .to_ascii_lowercase()
            .contains(&format!("host: {remote_addr}\r\n")),
        "Expected rewritten Host header, got: {remote_text}"
    );
    assert!(
        !remote_text.contains("fake.test"),
        "Original Host leaked: {remote_text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_map_local_answers_from_the_file() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-map-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let file = dir.join("body.txt");
    std::fs::write(&file, b"from-h2-file").unwrap();
    hub.set_rules(&format!("map-local 127.0.0.1/hi {}", file.display()));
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
    let (status, body) = h2_get(&ca, proxy_addr, origin_addr, "/hi").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&body[..], b"from-h2-file");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_map_local_directory_serves_assets_and_falls_back_to_upstream() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-mapdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dist = dir.join("dist");
    std::fs::create_dir_all(dist.join("js")).unwrap();
    std::fs::write(dist.join("index.html"), b"<html>index</html>").unwrap();
    std::fs::write(dist.join("js/app.js"), b"export const v = 1;").unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(&format!(
        "map-local 127.0.0.1/assets \"{}\" fallback",
        dist.display()
    ));
    let hub = Arc::new(hub);

    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;

    // 1. Existing local asset is served from disk without hitting upstream handler
    let (status, body) = h2_send(&mut sender, "/assets/js/app.js?v=42").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&body[..], b"export const v = 1;");

    // 2. Directory root defaults to index.html
    let (status, body) = h2_send(&mut sender, "/assets/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&body[..], b"<html>index</html>");

    // 3. Missing file falls back to upstream when `fallback` is enabled
    let (status, body) = h2_send(&mut sender, "/assets/js/remote-only.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&body[..], b"h2-/assets/js/remote-only.js");
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 1);

    // 4. Directory traversal is blocked with 502 even when `fallback` is enabled
    let (status, _body) = h2_send(&mut sender, "/assets/%2e%2e/ca.crt").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 4);
    assert!(
        flows[0].response_headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("content-type") && v.starts_with("application/javascript")
        }),
        "expected application/javascript Content-Type on .js asset"
    );
    assert!(flows[2].comment.contains("map-local(fallback)"));
    assert!(
        flows[3]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("拒绝越界路径"))
    );

    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_tls_json_103_origin(
    server: rustls::ServerConfig,
) -> (std::net::SocketAddr, Arc<Mutex<Vec<(String, Vec<u8>)>>>) {
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let tls_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_addr = tls_origin.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
    let seen_bg = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = tls_origin.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let seen_bg = seen_bg.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(sock).await.unwrap();
                let (head_bytes, mut rest) = read_header_block(&mut tls).await.unwrap();
                let head = parse_head(&head_bytes).unwrap();
                let len = content_length(&head.headers).unwrap_or(0);
                while rest.len() < len {
                    let mut chunk = vec![0u8; len - rest.len()];
                    let n = tls.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    rest.extend_from_slice(&chunk[..n]);
                }
                seen_bg
                    .lock()
                    .unwrap()
                    .push((head.start.clone(), rest[..len].to_vec()));
                tls.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </app.js>; rel=preload\r\n\r\n")
                    .await
                    .unwrap();
                let resp_body = br#"{"ok":false,"src":"origin"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                tls.write_all(resp.as_bytes()).await.unwrap();
                tls.write_all(resp_body).await.unwrap();
                let _ = tls.shutdown().await;
            });
        }
    });
    (tls_addr, seen)
}

#[tokio::test]
async fn map_remote_http_and_https_preserve_post_body_and_apply_req_res_rules() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-map-remote-post-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());

    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let (tls_addr, seen) = spawn_tls_json_103_origin(server).await;

    hub.set_rules(&format!(
        "map-remote api.example.test/v1 https://{tls_addr}/mapped\n\
         query api.example.test set env prod\n\
         json api.example.test req set /msg \"from-rule\"\n\
         header api.example.test res set X-Mapped-Res applied\n\
         cors api.example.test\n\
         json api.example.test res set /ok true\n\
         map-remote 127.0.0.1/v2 https://{tls_addr}/mapped2\n\
         query 127.0.0.1/v2 set env h2\n\
         json 127.0.0.1/v2 req set /msg \"from-h2\"\n\
         header 127.0.0.1/v2 res set X-Mapped-Res h2-ok\n\
         json 127.0.0.1/v2 res set /ok true\n"
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let payload = br#"{"msg":"orig","keep":1}"#;
    let req = format!(
        "POST http://api.example.test/v1/submit HTTP/1.1\r\nHost: api.example.test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client.write_all(req.as_bytes()).await.unwrap();
    client.write_all(payload).await.unwrap();
    let mut raw_resp = Vec::new();
    client.read_to_end(&mut raw_resp).await.unwrap();
    let text = String::from_utf8_lossy(&raw_resp);
    assert!(text.contains("HTTP/1.1 200 OK"), "{text}");
    assert!(
        text.to_ascii_lowercase().contains("x-mapped-res: applied"),
        "{text}"
    );
    assert!(
        text.to_ascii_lowercase()
            .contains("access-control-allow-origin: *"),
        "{text}"
    );
    assert!(text.ends_with(r#"{"ok":true,"src":"origin"}"#), "{text}");

    let dummy_server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (dummy_addr, _) = spawn_h2_origin(dummy_server).await;
    let mut h2_sender = h2_client(&ca, proxy_addr, dummy_addr).await;
    let h2_req = Request::builder()
        .method(Method::POST)
        .uri("/v2/items")
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from_static(br#"{"msg":"h2-orig"}"#)))
        .unwrap();
    let h2_res = h2_sender.send_request(h2_req).await.unwrap();
    assert_eq!(h2_res.status(), StatusCode::OK);
    assert_eq!(
        h2_res
            .headers()
            .get("x-mapped-res")
            .and_then(|v| v.to_str().ok()),
        Some("h2-ok")
    );
    let h2_body = h2_res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&h2_body[..], br#"{"ok":true,"src":"origin"}"#);

    let captured = seen.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].0, "POST /mapped/submit?env=prod HTTP/1.1");
    assert_eq!(captured[0].1, br#"{"msg":"from-rule","keep":1}"#);
    assert_eq!(captured[1].0, "POST /mapped2/items?env=h2 HTTP/1.1");
    assert_eq!(captured[1].1, br#"{"msg":"from-h2"}"#);
    let _ = std::fs::remove_dir_all(&dir);
}

fn assert_map_local_http_flows(
    hub: &Hub,
    json_payload: &[u8],
    js_payload: &[u8],
    html_payload: &[u8],
) {
    let flows = hydrated_flows(hub);
    assert_eq!(flows.len(), 9);
    for (idx, expected_status, payload) in [
        (0usize, 202u16, json_payload),
        (1, 200, js_payload),
        (2, 200, html_payload),
    ] {
        assert_eq!(
            (
                flows[idx].status,
                flows[idx].response_bytes,
                flows[idx].res_bytes(),
                flows[idx].response_body.as_slice()
            ),
            (
                Some(expected_status),
                payload.len() as u64,
                payload.len(),
                payload
            )
        );
    }
    for (idx, expected_status) in [(3, 204), (4, 204), (5, 403)] {
        assert_eq!(flows[idx].status, Some(expected_status));
        assert_eq!(flows[idx].response_bytes, 0);
        assert_eq!(flows[idx].res_bytes(), 0);
    }
    assert_eq!(flows[6].status, Some(502));
    assert!(flows[6].response_bytes > 0);
    assert_eq!(flows[6].response_bytes, flows[6].response_body.len() as u64);
    assert_eq!(flows[7].method, "HEAD");
    assert_eq!(flows[7].response_bytes, 0);
    assert!(flows[7].response_body.is_empty());
    assert_eq!(flows[8].method, "GET");
    assert!(flows[8].response_bytes > 0);
    assert_eq!(flows[8].response_bytes, flows[8].response_body.len() as u64);
}

#[tokio::test]
async fn map_local_http_file_and_static_dir_record_response_bytes() {
    let dir =
        std::env::temp_dir().join(format!("zniff-map-local-http-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dist = dir.join("dist");
    std::fs::create_dir_all(dist.join("js")).unwrap();
    let json_payload = br#"{"mock":true,"source":"map-local","n":42}"#;
    assert_eq!(json_payload.len(), 41);
    let js_payload = b"export const version = 42;\n";
    let html_payload = b"<h1>static.vicanso.dev</h1>";
    let json_file = dir.join("map-target.json");
    std::fs::write(&json_file, json_payload).unwrap();
    std::fs::write(dist.join("js/app.js"), js_payload).unwrap();
    std::fs::write(dist.join("index.html"), html_payload).unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(&format!(
        "map-local api.vicanso.dev/api/map-target \"{}\" status=202\n\
         map-local api.vicanso.dev/api/empty status=204\n\
         map-local static.vicanso.dev/assets \"{}\"\n\
         cors api.vicanso.dev\n\
         block api.vicanso.dev/api/blocked 403\n",
        json_file.display(),
        dist.display(),
    ));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let requests: &[(&[u8], &str)] = &[
        (
            b"GET http://api.vicanso.dev/api/map-target HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 202",
        ),
        (
            b"GET http://static.vicanso.dev/assets/js/app.js HTTP/1.1\r\nHost: static.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200",
        ),
        (
            b"GET http://static.vicanso.dev/assets/ HTTP/1.1\r\nHost: static.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200",
        ),
        (
            b"GET http://api.vicanso.dev/api/empty HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 204",
        ),
        (
            b"OPTIONS http://api.vicanso.dev/api/cors HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 204",
        ),
        (
            b"GET http://api.vicanso.dev/api/blocked HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 403",
        ),
        (
            b"GET http://static.vicanso.dev/assets/missing.js HTTP/1.1\r\nHost: static.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 502",
        ),
        (
            b"HEAD /zniff HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200",
        ),
        (
            b"GET /zniff HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200",
        ),
    ];
    for (req, prefix) in requests {
        let resp = send_proxy_http_raw(proxy_addr, req).await;
        assert!(resp.starts_with(prefix), "{resp}");
    }

    assert_map_local_http_flows(&hub, json_payload, js_payload, html_payload);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn map_local_https_file_and_static_dir_record_response_bytes() {
    crate::tls_provider::install_default_crypto_provider();
    let dir =
        std::env::temp_dir().join(format!("zniff-map-local-https-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dist = dir.join("dist");
    std::fs::create_dir_all(dist.join("js")).unwrap();
    let json_payload = br#"{"mock":true,"source":"map-local","n":42}"#;
    assert_eq!(json_payload.len(), 41);
    let js_payload = b"export const version = 42;\n";
    let json_file = dir.join("map-target.json");
    std::fs::write(&json_file, json_payload).unwrap();
    std::fs::write(dist.join("js/app.js"), js_payload).unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["api.vicanso.dev"]);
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
        while let Ok((sock, _)) = origin.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(sock).await {
                    let mut buf = [0_u8; 256];
                    let _ = tls.read(&mut buf).await;
                }
            });
        }
    });

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(&format!(
        "resolve api.vicanso.dev {origin_addr}\n\
         map-local api.vicanso.dev/api/map-target \"{}\" status=202\n\
         map-local api.vicanso.dev/assets \"{}\"\n\
         cors api.vicanso.dev\n",
        json_file.display(),
        dist.display(),
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let cases: &[(&[u8], &str)] = &[
        (
            b"GET /api/map-target HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 202",
        ),
        (
            b"GET /assets/js/app.js HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200",
        ),
        (
            b"GET /assets/missing.js HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 502",
        ),
        (
            b"OPTIONS /api/cors HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 204",
        ),
    ];
    for (req, prefix) in cases {
        let resp = send_proxy_https_h1(proxy_addr, &ca, "api.vicanso.dev", req).await;
        assert!(resp.starts_with(prefix), "{resp}");
    }

    let flows = hydrated_flows(&hub);
    assert_eq!(flows.len(), 4);
    assert_eq!(
        (
            flows[0].status,
            flows[0].response_bytes,
            flows[0].res_bytes(),
            flows[0].response_body.as_slice()
        ),
        (Some(202), 41, 41, json_payload.as_slice())
    );
    assert_eq!(
        (
            flows[1].status,
            flows[1].response_bytes,
            flows[1].res_bytes(),
            flows[1].response_body.as_slice()
        ),
        (
            Some(200),
            js_payload.len() as u64,
            js_payload.len(),
            js_payload.as_slice()
        )
    );
    assert_eq!(flows[2].status, Some(502));
    assert!(flows[2].response_bytes > 0);
    assert_eq!(flows[2].response_bytes, flows[2].response_body.len() as u64);
    assert_eq!(flows[3].status, Some(204));
    assert_eq!(flows[3].response_bytes, 0);
    assert_eq!(flows[3].res_bytes(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}
