use super::*;

#[tokio::test]
async fn https_follows_origin_alpn_and_records_the_body() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("snoop-mitm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let server_config = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let _ = tls.read(&mut buf).await.unwrap();
        let body = b"mitm-ok";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
            body.len()
        );
        tls.write_all(resp.as_bytes()).await.unwrap();
        tls.write_all(body).await.unwrap();
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut tls = connect_mitm(
        proxy_addr,
        origin_addr,
        &ca,
        vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    )
    .await;
    assert_eq!(
        tls.get_ref().1.alpn_protocol(),
        Some(b"http/1.1".as_slice())
    );

    let req = format!(
        "GET /hi HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        origin_addr.ip()
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), tls.read_to_end(&mut resp))
        .await
        .expect("读响应超时")
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("mitm-ok"), "{text}");

    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.response_body, b"mitm-ok");
    assert_eq!(flow.protocol, Protocol::Http11);
    assert_eq!(flow.method, "GET");
    assert!(flow.url.contains("/hi"), "{}", flow.url);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bypass_tunnels_tls_without_a_leaf() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-bypass-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_bypass("127.0.0.1");
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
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
        let body = b"tunnel-ok";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        tls.write_all(resp.as_bytes()).await.unwrap();
        tls.write_all(body).await.unwrap();
        tls.shutdown().await.unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
    tcp.write_all(connect.as_bytes()).await.unwrap();
    read_http_head(&mut tcp).await;
    let mut roots = RootCertStore::empty();
    roots.add(origin_ca.der().clone()).unwrap();
    let client_config = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(client_config));
    let mut tls = timeout(
        Duration::from_secs(5),
        connector.connect(ServerName::IpAddress(origin_addr.ip().into()), tcp),
    )
    .await
    .expect("客户端 TLS 超时")
    .expect("直通后应使用源站证书");
    tls.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    let read = timeout(Duration::from_secs(5), tls.read_to_end(&mut resp))
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("tunnel-ok"), "{read:?} {text}");
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.protocol, Protocol::Tunnel);
    let reason = flow.error.unwrap_or_default();
    assert!(reason.contains("直通"), "{reason}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_h1_redials_on_the_same_client_connection_when_origin_closes_idle() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-h1-redial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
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
    let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_bg = accepts.clone();
    let (first_closed_tx, first_closed_rx) = tokio::sync::oneshot::channel::<()>();
    let first_closed_tx = Arc::new(Mutex::new(Some(first_closed_tx)));
    let first_closed_bg = first_closed_tx.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            let n = accepts_bg.fetch_add(1, Ordering::SeqCst) + 1;
            let acceptor = acceptor.clone();
            let closed_tx = first_closed_bg.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(sock).await.unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = tls.read(&mut buf).await.unwrap();
                let body = format!("h1-origin-{n}");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\n\r\n{body}",
                    body.len()
                );
                tls.write_all(resp.as_bytes()).await.unwrap();
                tls.shutdown().await.ok();
                drop(tls);
                if n == 1
                    && let Some(tx) = closed_tx.lock().unwrap().take()
                {
                    let _ = tx.send(());
                }
            });
        }
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client_tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
    client_tcp.write_all(connect.as_bytes()).await.unwrap();
    let mut head = [0u8; 128];
    let n = client_tcp.read(&mut head).await.unwrap();
    assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 200"));

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let tls = connector
        .connect(server_name("127.0.0.1").unwrap(), client_tcp)
        .await
        .unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });

    // First request on the client TLS connection
    let req1 = Request::builder()
        .method(Method::GET)
        .uri("/first")
        .header("Host", origin_addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let res1 = sender.send_request(req1).await.unwrap();
    assert_eq!(res1.status(), StatusCode::OK);
    let body1 = res1.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body1[..], b"h1-origin-1");

    // Wait deterministically for the first origin connection handler to close cleanly
    timeout(Duration::from_secs(2), first_closed_rx)
        .await
        .expect("first origin close timed out")
        .unwrap();

    // Second request reuses the SAME client-to-proxy TLS connection; proxy redials origin
    sender.ready().await.unwrap();
    let req2 = Request::builder()
        .method(Method::GET)
        .uri("/second")
        .header("Host", origin_addr.to_string())
        .body(Full::new(Bytes::new()))
        .unwrap();
    let res2 = sender.send_request(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    let body2 = res2.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body2[..], b"h1-origin-2");
    assert_eq!(accepts.load(Ordering::SeqCst), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_mitm_legacy_tls12_cbc_only_origin_succeeds_instead_of_tunneling() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mitm-cbc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let mut hub = Hub::new(ca.clone()).unwrap();

    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let origin_ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let leaf_key = super::legacy_tls::test_rsa_key_pair();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let cbc_suite = super::legacy_tls::TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA;
    let mut server_config = rustls::ServerConfig::builder_with_provider(
        super::legacy_tls::cbc_only_provider_for_tests(cbc_suite),
    )
    .with_protocol_versions(&[&rustls::version::TLS12])
    .unwrap()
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
        let mut served = 0usize;
        while served < 1 {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            let Ok(mut tls) = acceptor.accept(sock).await else {
                continue;
            };
            assert_eq!(tls.get_ref().1.negotiated_cipher_suite(), Some(cbc_suite));
            assert_ne!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
            let mut buf = vec![0u8; 4096];
            let _ = tls.read(&mut buf).await.unwrap();
            tls.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nlegacy-mitm-ok",
            )
            .await
            .unwrap();
            served += 1;
        }
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
    tcp.write_all(connect.as_bytes()).await.unwrap();
    let (head, rest) = read_header_block(&mut tcp).await.unwrap();
    assert!(
        String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"),
        "{rest:?}"
    );

    let mut client_roots = RootCertStore::empty();
    client_roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(client_roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let mut tls = timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_cfg))
            .connect(ServerName::IpAddress(origin_addr.ip().into()), tcp),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        tls.get_ref().1.alpn_protocol(),
        Some(b"http/1.1".as_slice())
    );

    let req = format!(
        "GET /legacy HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        origin_addr.ip()
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), tls.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.contains("legacy-mitm-ok"), "{resp_text}");

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Http11);
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.conn_info.tls_version, "TLS 1.2");
    assert!(flow.error.is_none(), "{:?}", flow.error);

    let _ = std::fs::remove_dir_all(&dir);
}

fn assert_nss_keylog_entries(keylog_path: &std::path::Path, min_handshakes: usize) {
    let contents = std::fs::read_to_string(keylog_path).unwrap();
    let mut client_randoms = std::collections::HashSet::new();
    for line in contents.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts.len(), 3, "invalid NSS keylog line: {line}");
        assert_eq!(
            parts[1].len(),
            64,
            "client_random must be 32-byte hex: {line}"
        );
        assert!(
            parts[1].chars().all(|c| c.is_ascii_hexdigit()),
            "non-hex client_random: {line}"
        );
        assert!(
            !parts[2].is_empty() && parts[2].chars().all(|c| c.is_ascii_hexdigit()),
            "non-hex secret: {line}"
        );
        client_randoms.insert(parts[1].to_string());
    }
    assert!(
        client_randoms.len() >= min_handshakes,
        "expected >= {min_handshakes} distinct TLS handshakes logged, got {contents}"
    );
}

#[tokio::test]
async fn ssl_keylog_file_captures_live_mitm_and_upstream_secrets_and_respects_lock() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-mitm-keylog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let keylog_path = dir.join("keys").join("zniff-sslkeylog.log");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_ssl_keylog_path(&keylog_path.display().to_string())
        .unwrap();
    let hub = Arc::new(hub);

    let server_config = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let mut tls = acceptor.accept(sock).await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = tls.read(&mut buf).await.unwrap();
                let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                let _ = tls.write_all(resp).await;
            });
        }
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let stop_hub = hub.clone();
    let server_task = tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((client, _)) = proxy.accept().await else {
                break;
            };
            let h = stop_hub.clone();
            tokio::spawn(async move {
                let _ = handle_conn(client, h).await;
            });
        }
    });

    // First HTTPS MITM request while SSLKEYLOGFILE is enabled.
    let mut tls1 = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    let req = b"GET /keylog HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n";
    tls1.write_all(req).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), tls1.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&resp).contains("ok"));

    // Both client<->proxy MITM handshake and proxy<->origin upstream handshake log secrets.
    assert_nss_keylog_entries(&keylog_path, 2);

    // Disable logging and verify second connection appends nothing.
    hub.set_ssl_keylog_path("").unwrap();
    let len_before_disable = std::fs::read_to_string(&keylog_path).unwrap().len();
    let mut tls2 = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls2.write_all(req).await.unwrap();
    let mut resp2 = Vec::new();
    timeout(Duration::from_secs(5), tls2.read_to_end(&mut resp2))
        .await
        .unwrap()
        .unwrap();
    let len_after_disable = std::fs::read_to_string(&keylog_path).unwrap().len();
    assert_eq!(len_before_disable, len_after_disable);

    // CLI/env locked keylog refuses runtime edits.
    hub.configure_ssl_keylog(&keylog_path.display().to_string(), true)
        .unwrap();
    assert!(hub.ssl_keylog_locked());
    assert!(hub.set_ssl_keylog_path("").is_err());
    assert_eq!(hub.ssl_keylog_path(), keylog_path.display().to_string());

    drop(server_task);
    let _ = std::fs::remove_dir_all(&dir);
}
