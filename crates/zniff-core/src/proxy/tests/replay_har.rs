use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn spawn_http_spy_origin(body: &'static [u8]) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = timeout(Duration::from_secs(2), sock.read(&mut buf)).await;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(reply.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });
    (addr, hits)
}

async fn send_plain_via_proxy(proxy_addr: std::net::SocketAddr, host: &str, path: &str) -> String {
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req =
        format!("GET http://{host}{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&resp).into_owned()
}

fn build_vicanso_replay_har_file(path: &std::path::Path) {
    let mut s = Session::default();
    let f1 = s.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/orders?page=1".into(),
        url: "https://api.vicanso.dev/v1/orders?page=1".into(),
        request_headers: Vec::new(),
    });
    s.set_response(
        f1,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        Some(Protocol::Http11),
    );
    s.append_body(f1, Direction::Response, br#"{"state":"old","step":1}"#);

    let f2 = s.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/orders?page=1".into(),
        url: "https://api.vicanso.dev/v1/orders?page=1".into(),
        request_headers: Vec::new(),
    });
    s.set_response(
        f2,
        201,
        vec![("Content-Type".into(), "application/json".into())],
        Some(Protocol::Http11),
    );
    s.append_body(f2, Direction::Response, br#"{"state":"old","step":2}"#);

    let f_hit = s.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/hit".into(),
        url: "https://api.vicanso.dev/hit".into(),
        request_headers: Vec::new(),
    });
    s.set_response(
        f_hit,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        Some(Protocol::Http2),
    );
    s.append_body(f_hit, Direction::Response, br#"{"ver":"v1"}"#);

    let flows: Vec<_> = s.iter().cloned().collect();
    let har = crate::har::export_har_with_redact(&flows, &crate::redact::RedactOptions::default());
    std::fs::write(path, serde_json::to_vec_pretty(&har).unwrap()).unwrap();
}

#[tokio::test]
async fn plain_http_replay_har_cycles_cursor_strips_query_applies_modifiers_and_returns_404() {
    let dir = std::env::temp_dir().join(format!("zniff-proxy-rhar-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let har_file = dir.join("replay.har");
    build_vicanso_replay_har_file(&har_file);
    let (origin_addr, origin_hits) = spawn_http_spy_origin(b"from-origin").await;

    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(&format!(
        "resolve api.vicanso.dev 127.0.0.1 {}\n\
         replay-har api.vicanso.dev \"{}\"\n\
         replace api.vicanso.dev res \"old\" -> \"new\"\n\
         json api.vicanso.dev res set /patched true\n\
         header api.vicanso.dev res set X-Replay yes\n\
         cors api.vicanso.dev\n\
         delay api.vicanso.dev res 5ms\n",
        origin_addr.port(),
        har_file.display()
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // Sequential cursor cycling on exact match + modifiers (`replace`, `json`, `header`, `cors`, `delay`).
    let r1 = send_plain_via_proxy(proxy_addr, "api.vicanso.dev", "/v1/orders?page=1").await;
    assert!(r1.starts_with("HTTP/1.1 200"), "{r1}");
    assert!(r1.contains("X-Replay: yes"), "{r1}");
    assert!(r1.contains("Access-Control-Allow-Origin: *"), "{r1}");
    assert!(r1.contains("\"state\":\"new\""), "{r1}");
    assert!(r1.contains("\"step\":1"), "{r1}");
    assert!(r1.contains("\"patched\":true"), "{r1}");

    let r2 = send_plain_via_proxy(proxy_addr, "api.vicanso.dev", "/v1/orders?page=1").await;
    assert!(r2.starts_with("HTTP/1.1 201"), "{r2}");
    assert!(r2.contains("\"step\":2"), "{r2}");

    let r3 = send_plain_via_proxy(proxy_addr, "api.vicanso.dev", "/v1/orders?page=1").await;
    assert!(r3.starts_with("HTTP/1.1 200"), "{r3}");
    assert!(r3.contains("\"step\":1"), "{r3}");

    // `host+path` query-stripping fallback matches `/v1/orders` despite different query.
    let q_fb = send_plain_via_proxy(proxy_addr, "api.vicanso.dev", "/v1/orders?other=42").await;
    assert!(q_fb.starts_with("HTTP/1.1 200"), "{q_fb}");
    assert!(q_fb.contains("\"step\":1"), "{q_fb}");

    // Non-fallback unmatched route returns 404 without dialing origin.
    let miss = send_plain_via_proxy(proxy_addr, "api.vicanso.dev", "/v1/unknown").await;
    assert!(miss.starts_with("HTTP/1.1 404"), "{miss}");
    assert_eq!(origin_hits.load(Ordering::SeqCst), 0);

    hub.with_session(|s| {
        let f = s.iter().next().expect("recorded flow");
        assert!(f.rule_hits.iter().any(|h| h.verb == "replay-har"));
    });
    let _ = std::fs::remove_dir_all(&dir);
}

fn test_vicanso_origin_cert() -> (rcgen::Certificate, rcgen::Certificate, rcgen::KeyPair) {
    let origin_ca_key = rcgen::KeyPair::generate().unwrap();
    let mut origin_ca_params = rcgen::CertificateParams::default();
    origin_ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let mut origin_name = rcgen::DistinguishedName::new();
    origin_name.push(rcgen::DnType::CommonName, "vicanso-origin-test");
    origin_ca_params.distinguished_name = origin_name;
    origin_ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    let origin_ca = origin_ca_params.self_signed(&origin_ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&origin_ca_params, &origin_ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    (origin_ca, origin_leaf, leaf_key)
}

async fn connect_vicanso_mitm(
    proxy_addr: std::net::SocketAddr,
    ca: &Ca,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    tcp.write_all(b"CONNECT api.vicanso.dev:443 HTTP/1.1\r\nHost: api.vicanso.dev:443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut tcp).await;
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_config = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_config.alpn_protocols = vec![b"h2".to_vec()];
    timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::try_from("api.vicanso.dev").unwrap(), tcp),
    )
    .await
    .expect("vicanso MITM TLS timeout")
    .expect("vicanso MITM TLS")
}

async fn spawn_h2_counting_origin(
    server: rustls::ServerConfig,
) -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let req_hits = Arc::new(AtomicUsize::new(0));
    let req_hits_task = req_hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let req_hits_conn = req_hits_task.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(sock).await else {
                    return;
                };
                let service = hyper::service::service_fn(move |req: Request<Incoming>| {
                    req_hits_conn.fetch_add(1, Ordering::SeqCst);
                    let body = format!("h2-{}", req.uri().path());
                    async move {
                        Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
                            Bytes::from(body),
                        )))
                    }
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    (origin_addr, req_hits)
}

#[tokio::test]
async fn https_mitm_replay_har_fallback_passes_through_unmatched_and_applies_modifiers() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-proxy-rhar-https-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let har_file = dir.join("mitm-replay.har");
    build_vicanso_replay_har_file(&har_file);

    let (origin_ca, origin_leaf, leaf_key) = test_vicanso_origin_cert();
    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, req_hits) = spawn_h2_counting_origin(server).await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(&format!(
        "resolve api.vicanso.dev 127.0.0.1 {}\n\
         replay-har api.vicanso.dev \"{}\" fallback\n\
         replace api.vicanso.dev res \"v1\" -> \"v2\"\n\
         json api.vicanso.dev res set /mitm true\n\
         header api.vicanso.dev res set X-Mitm-Har ok\n\
         cors api.vicanso.dev\n",
        origin_addr.port(),
        har_file.display()
    ));
    let hub = Arc::new(hub);

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let tls = connect_vicanso_mitm(proxy_addr, &ca).await;
    let (mut sender, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, http_body_util::Full<Bytes>>(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let hit_req = Request::builder()
        .uri("https://api.vicanso.dev/hit")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();
    let hit_res = timeout(Duration::from_secs(5), sender.send_request(hit_req))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hit_res.status(), StatusCode::OK);
    assert_eq!(hit_res.headers().get("x-mitm-har").unwrap(), "ok");
    assert_eq!(
        hit_res
            .headers()
            .get("access-control-allow-origin")
            .unwrap(),
        "*"
    );
    let hit_body = hit_res.into_body().collect().await.unwrap().to_bytes();
    let hit_text = String::from_utf8_lossy(&hit_body);
    assert!(hit_text.contains("\"ver\":\"v2\""), "{hit_text}");
    assert!(hit_text.contains("\"mitm\":true"), "{hit_text}");
    assert_eq!(req_hits.load(Ordering::SeqCst), 0);

    let miss_req = Request::builder()
        .uri("https://api.vicanso.dev/live-only")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();
    let miss_res = timeout(Duration::from_secs(5), sender.send_request(miss_req))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(miss_res.status(), StatusCode::OK);
    let miss_body = miss_res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&miss_body[..], b"h2-/live-only");
    assert_eq!(req_hits.load(Ordering::SeqCst), 1);

    hub.with_session(|s| {
        let flows: Vec<_> = s.iter().collect();
        assert_eq!(flows.len(), 2);
        assert!(flows[1].comment.contains("replay-har(fallback)"));
    });
    let _ = std::fs::remove_dir_all(&dir);
}
