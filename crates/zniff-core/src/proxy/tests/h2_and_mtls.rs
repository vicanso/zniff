use super::*;

#[tokio::test]
async fn https_follows_h2_when_the_origin_selects_it() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("snoop-h2-{}", std::process::id()));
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
    server_config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let tls = acceptor.accept(sock).await.unwrap();
        let service = hyper::service::service_fn(|_req: Request<Incoming>| async move {
            Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
                Bytes::from_static(b"h2-ok"),
            )))
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        if let Err(err) = handle_conn(socket_from(proxy).await, hub_serve).await {
            log::debug!("测试连接: {err:#}");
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
    client_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let tls = timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::IpAddress(origin_addr.ip().into()), tcp),
    )
    .await
    .expect("客户端 TLS 超时")
    .expect("客户端 TLS");
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));

    let (mut sender, connection) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, http_body_util::Full<Bytes>>(TokioIo::new(tls))
        .await
        .expect("客户端 HTTP/2");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let req = Request::builder()
        .uri("/hi")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();
    let response = timeout(Duration::from_secs(5), sender.send_request(req))
        .await
        .expect("HTTP/2 响应超时")
        .expect("HTTP/2 响应");
    assert_eq!(response.status(), StatusCode::OK);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(&body[..], b"h2-ok");

    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.protocol, Protocol::Http2);
    assert_eq!(flow.method, "GET");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.response_body, b"h2-ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_sender_cache_reuses_the_origin_connection() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());
    let first = h2_get(&ca, proxy_addr, origin_addr, "/a").await;
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(&first.1[..], b"h2-/a");
    let second = h2_get(&ca, proxy_addr, origin_addr, "/b").await;
    assert_eq!(second.0, StatusCode::OK);
    assert_eq!(&second.1[..], b"h2-/b");
    tokio::task::yield_now().await;
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_sender_cache_misses_after_idle() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-idle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());
    let first = h2_get(&ca, proxy_addr, origin_addr, "/a").await;
    assert_eq!(first.0, StatusCode::OK);
    hub.expire_h2_cache();
    let second = h2_get(&ca, proxy_addr, origin_addr, "/b").await;
    assert_eq!(second.0, StatusCode::OK);
    assert_eq!(&second.1[..], b"h2-/b");
    tokio::task::yield_now().await;
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_lane_redials_on_the_same_client_connection() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-redial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());
    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;
    let first = h2_send(&mut sender, "/a").await;
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(&first.1[..], b"h2-/a");
    hub.refresh_h2
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let second = h2_send(&mut sender, "/b").await;
    assert_eq!(second.0, StatusCode::OK);
    assert_eq!(&second.1[..], b"h2-/b");
    tokio::task::yield_now().await;
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_upstream_mtls_authenticates_with_client_cert_rule() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mtls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();

    // Issue a client certificate signed by `origin_ca`
    let mut ca_params = rcgen::CertificateParams::default();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let client_ca_key = rcgen::KeyPair::generate().unwrap();
    let client_ca = ca_params.self_signed(&client_ca_key).unwrap();
    let client_issuer = rcgen::Issuer::new(ca_params, client_ca_key);
    let client_key = rcgen::KeyPair::generate().unwrap();
    let mut client_params = rcgen::CertificateParams::default();
    client_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth];
    let client_cert = client_params
        .signed_by(&client_key, &client_issuer)
        .unwrap();

    let client_cert_path = dir.join("client.crt");
    let client_key_path = dir.join("client.key");
    std::fs::write(&client_cert_path, client_cert.pem()).unwrap();
    std::fs::write(&client_key_path, client_key.serialize_pem()).unwrap();

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(&format!(
        "client-cert 127.0.0.1 {} {}",
        client_cert_path.display(),
        client_key_path.display()
    ));
    let hub = Arc::new(hub);

    // Configure an origin server that requires client certificate authentication
    let mut client_roots = RootCertStore::empty();
    client_roots.add(client_ca.der().clone()).unwrap();
    let verifier = crate::tls_provider::webpki_client_verifier_builder(Arc::new(client_roots))
        .build()
        .unwrap();
    let cert_der = rustls::pki_types::CertificateDer::from(origin_leaf.der().to_vec());
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
    );
    let mut server_cfg = crate::tls_provider::tls_server_config_builder()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    server_cfg.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let tls = acceptor.accept(sock).await.unwrap();
        let peer_certs = tls.get_ref().1.peer_certificates();
        assert!(peer_certs.is_some_and(|c| !c.is_empty()));
        let service = hyper::service::service_fn(move |_req: Request<Incoming>| async move {
            Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
                Bytes::from_static(b"mtls-verified"),
            )))
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let (status, body) = h2_get(&ca, proxy_addr, origin_addr, "/mtls-check").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&body[..], b"mtls-verified");
    let flow = hub
        .with_session(|session| session.flows().into_iter().next())
        .unwrap();
    assert_eq!(flow.rule_hit, "client-cert");
    assert_eq!(
        flow.conn_info.client_cert,
        client_cert_path.display().to_string()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

async fn assert_dir_cert_badssl_400(ca: &Arc<Ca>, enc_pem: &std::path::Path) {
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub2 = Hub::new(ca.clone()).unwrap();
    hub2.add_trust_anchor(origin_ca.der().clone());
    let hub2 = Arc::new(hub2);

    let cert_der = rustls::pki_types::CertificateDer::from(origin_leaf.der().to_vec());
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
    );
    let mut server_cfg = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    server_cfg.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));
    let origin400 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin400_addr = origin400.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin400.accept().await.unwrap();
        let tls = acceptor.accept(sock).await.unwrap();
        let service = hyper::service::service_fn(move |_req: Request<Incoming>| async move {
            let mut res = Response::new(http_body_util::Full::new(Bytes::from_static(
                b"No required SSL certificate was sent",
            )));
            *res.status_mut() = StatusCode::BAD_REQUEST;
            Ok::<_, std::convert::Infallible>(res)
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });

    let proxy2 = listen().await.unwrap();
    let proxy2_addr = proxy2.local_addr().unwrap();
    serve_one(proxy2, hub2.clone());
    let (status3, _) = h2_get(ca, proxy2_addr, origin400_addr, "/badssl").await;
    assert_eq!(status3, StatusCode::BAD_REQUEST);
    let flow3 = hub2
        .with_session(|session| session.flows().into_iter().next())
        .unwrap();
    assert_eq!(flow3.rule_hit, "client-cert");
    assert_eq!(flow3.conn_info.client_cert, enc_pem.display().to_string());
}

#[tokio::test]
async fn https_mtls_broken_or_mismatched_client_cert_fails_closed_with_502_and_paths() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mtls-failclosed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());

    let cert_a_key = rcgen::KeyPair::generate().unwrap();
    let cert_a = rcgen::CertificateParams::default()
        .self_signed(&cert_a_key)
        .unwrap();
    let wrong_key = rcgen::KeyPair::generate().unwrap();

    let cert_path = dir.join("client-a.crt");
    let wrong_key_path = dir.join("wrong-b.key");
    std::fs::write(&cert_path, cert_a.pem()).unwrap();
    std::fs::write(&wrong_key_path, wrong_key.serialize_pem()).unwrap();

    let hub = Hub::new(ca.clone()).unwrap();
    hub.set_rules(&format!(
        "client-cert 127.0.0.1 {} {}",
        cert_path.display(),
        wrong_key_path.display()
    ));
    let hub = Arc::new(hub);

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let origin_accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_bg = origin_accepts.clone();
    tokio::spawn(async move {
        if origin.accept().await.is_ok() {
            accepts_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let (status, body) = h2_get(&ca, proxy_addr, origin_addr, "/secure-api").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let body_text = String::from_utf8_lossy(&body);
    assert!(body_text.contains("客户端证书加载失败:"), "{body_text}");
    assert!(
        body_text.contains(&cert_path.display().to_string()),
        "{body_text}"
    );
    assert!(
        body_text.contains(&wrong_key_path.display().to_string()),
        "{body_text}"
    );
    assert!(!body_text.contains("已改为隧道"), "{body_text}");
    assert_eq!(origin_accepts.load(std::sync::atomic::Ordering::SeqCst), 0);

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 1);
    assert_eq!(flows[0].status, Some(502));
    assert_eq!(flows[0].rule_hit, "client-cert");
    let err_msg = flows[0].error.as_deref().unwrap_or_default();
    assert!(err_msg.starts_with("客户端证书加载失败:"), "{err_msg}");
    assert!(err_msg.contains("cert="), "{err_msg}");
    assert!(err_msg.contains("key="), "{err_msg}");
    assert!(!err_msg.contains("已改为隧道"), "{err_msg}");

    hub.set_rules("");
    let cert_dir = dir.join("client-certs");
    std::fs::create_dir_all(&cert_dir).unwrap();
    let enc_pem = cert_dir.join("127.0.0.1.pem");
    std::fs::write(
        &enc_pem,
        format!(
            "{}-----BEGIN ENCRYPTED PRIVATE KEY-----\nZm9v\n-----END ENCRYPTED PRIVATE KEY-----\n",
            cert_a.pem()
        ),
    )
    .unwrap();

    let (status2, body2) = h2_get(&ca, proxy_addr, origin_addr, "/dir-cert").await;
    assert_eq!(status2, StatusCode::BAD_GATEWAY);
    let body2_text = String::from_utf8_lossy(&body2);
    assert!(body2_text.contains("ENCRYPTED PRIVATE KEY"), "{body2_text}");
    assert_eq!(origin_accepts.load(std::sync::atomic::Ordering::SeqCst), 0);

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 2);
    assert_eq!(flows[1].status, Some(502));
    assert_eq!(flows[1].rule_hit, "client-cert");

    std::fs::write(
        &enc_pem,
        format!("{}{}", cert_a.pem(), cert_a_key.serialize_pem()),
    )
    .unwrap();
    assert_dir_cert_badssl_400(&ca, &enc_pem).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_records_conn_info_and_marks_subsequent_streams_reused() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-conninfo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (origin_addr, _accepts) = spawn_h2_origin(server).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;
    let (status1, _) = h2_send(&mut sender, "/first").await;
    assert_eq!(status1, StatusCode::OK);
    let (status2, _) = h2_send(&mut sender, "/second").await;
    assert_eq!(status2, StatusCode::OK);

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 2);
    assert!(!flows[0].conn_info.reused);
    assert!(flows[0].conn_info.tcp_ms.is_some());
    assert!(flows[0].conn_info.tls_ms.is_some());
    assert_eq!(flows[0].conn_info.server_addr, origin_addr.to_string());
    assert!(flows[0].conn_info.tls_version.starts_with("TLS 1."));

    assert!(flows[1].conn_info.reused);
    assert!(flows[1].conn_info.tcp_ms.is_none());
    assert!(flows[1].conn_info.tls_ms.is_none());
    assert_eq!(flows[1].conn_info.server_addr, origin_addr.to_string());
    assert_eq!(
        flows[1].conn_info.tls_version,
        flows[0].conn_info.tls_version
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h2_streaming_without_content_length_applies_replace_and_json_rules() {
    struct ChunksBody(std::collections::VecDeque<Bytes>);
    impl Body for ChunksBody {
        type Data = Bytes;
        type Error = std::convert::Infallible;
        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(self.0.pop_front().map(|b| Ok(Frame::data(b))))
        }
    }

    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-stream-json-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(
        "replace 127.0.0.1/stream req alpha -> beta\n\
             json 127.0.0.1/stream req set /patched true\n\
             replace 127.0.0.1/stream res pending -> done\n\
             json 127.0.0.1/stream res set /count 7\n",
    );
    let hub = Arc::new(hub);

    let server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let tls = acceptor.accept(sock).await.unwrap();
        let service = hyper::service::service_fn(move |req: Request<Incoming>| async move {
            let req_bytes = req.into_body().collect().await.unwrap().to_bytes();
            let req_json: serde_json::Value = serde_json::from_slice(&req_bytes).unwrap();
            assert_eq!(req_json["tag"], "beta");
            assert_eq!(req_json["patched"], true);
            let res_chunks = std::collections::VecDeque::from([
                Bytes::from_static(br#"{"state":"pending","#),
                Bytes::from_static(br#""count":0}"#),
            ]);
            Ok::<_, std::convert::Infallible>(
                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(ChunksBody(res_chunks))
                    .unwrap(),
            )
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(tls), service)
            .await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"h2".to_vec()]).await;
    let (mut sender, connection) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, ChunksBody>(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let req_chunks = std::collections::VecDeque::from([
        Bytes::from_static(br#"{"tag":"alpha","#),
        Bytes::from_static(br#""patched":false}"#),
    ]);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/stream")
        .header("content-type", "application/json")
        .body(ChunksBody(req_chunks))
        .unwrap();
    let res = timeout(Duration::from_secs(5), sender.send_request(req))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res_bytes = res.into_body().collect().await.unwrap().to_bytes();
    let res_json: serde_json::Value = serde_json::from_slice(&res_bytes).unwrap();
    assert_eq!(res_json["state"], "done");
    assert_eq!(res_json["count"], 7);

    let _ = std::fs::remove_dir_all(&dir);
}

struct GrpcFrameWithTrailersBody {
    data: Option<Bytes>,
    trailers: Option<http::HeaderMap>,
}

impl Body for GrpcFrameWithTrailersBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if let Some(chunk) = self.data.take() {
            return Poll::Ready(Some(Ok(Frame::data(chunk))));
        }
        if let Some(t) = self.trailers.take() {
            return Poll::Ready(Some(Ok(Frame::trailers(t))));
        }
        Poll::Ready(None)
    }

    fn is_end_stream(&self) -> bool {
        self.data.is_none() && self.trailers.is_none()
    }
}

async fn spawn_h2_grpc_trailers_origin(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
) -> std::net::SocketAddr {
    let server = origin_tls_config(origin_ca, origin_leaf, leaf_key, vec![b"h2".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((sock, _)) = origin.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let tls = acceptor.accept(sock).await.unwrap();
                let service =
                    hyper::service::service_fn(move |req: Request<Incoming>| async move {
                        assert_eq!(
                            req.headers()
                                .get(http::header::TE)
                                .and_then(|v| v.to_str().ok()),
                            Some("trailers")
                        );
                        let req_bytes = req.into_body().collect().await.unwrap().to_bytes();
                        assert!(!req_bytes.is_empty());
                        let mut trailers = http::HeaderMap::new();
                        trailers.insert("grpc-status", "7".parse().unwrap());
                        trailers.insert("grpc-message", "permission%20denied%21".parse().unwrap());
                        let mut payload = Vec::new();
                        payload.push(0);
                        let msg = b"\x0a\x05hello";
                        payload.extend_from_slice(&(msg.len() as u32).to_be_bytes());
                        payload.extend_from_slice(msg);
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "application/grpc")
                                .body(GrpcFrameWithTrailersBody {
                                    data: Some(Bytes::from(payload)),
                                    trailers: Some(trailers),
                                })
                                .unwrap(),
                        )
                    });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    origin_addr
}

#[tokio::test]
async fn h2_grpc_response_trailers_roundtrip_and_te_trailers_forwarding() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h2-grpc-trailers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    // Also exercise rule-buffered response path on second request (`/buffered`).
    hub.set_rules("header-res 127.0.0.1/buffered set x-buffered yes\nreplace 127.0.0.1/buffered res foo -> bar");
    let hub = Arc::new(hub);

    let origin_addr = spawn_h2_grpc_trailers_origin(&origin_ca, &origin_leaf, &leaf_key).await;
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sender = h2_client(&ca, proxy_addr, origin_addr).await;
    for path in ["/vicanso.Greeter/SayHello", "/buffered"] {
        let mut req_frame = vec![0_u8, 0, 0, 0, 5];
        req_frame.extend_from_slice(b"world");
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header("content-type", "application/grpc")
            .header(http::header::TE, "trailers")
            .body(http_body_util::Full::new(Bytes::from(req_frame)))
            .unwrap();
        let res = timeout(Duration::from_secs(5), sender.send_request(req))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let collected = res.into_body().collect().await.unwrap();
        let client_trailers = collected
            .trailers()
            .expect("client must receive H2 trailers");
        assert_eq!(
            client_trailers
                .get("grpc-status")
                .and_then(|v| v.to_str().ok()),
            Some("7")
        );
        assert_eq!(
            client_trailers
                .get("grpc-message")
                .and_then(|v| v.to_str().ok()),
            Some("permission%20denied%21")
        );
    }

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 2);
    for flow in flows {
        assert_eq!(crate::grpc::grpc_status(&flow), Some(7));
        assert_eq!(
            crate::grpc::grpc_message(&flow).as_deref(),
            Some("permission denied!")
        );
        assert!(!flow.response_trailers().is_empty());
    }

    let _ = std::fs::remove_dir_all(&dir);
}
