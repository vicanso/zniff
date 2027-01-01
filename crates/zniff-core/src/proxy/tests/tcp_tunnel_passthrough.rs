use super::*;

#[tokio::test]
async fn connect_with_plain_http_and_source_app_header_records_flow_and_app_label() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-tp-connect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let _ = read_header_block(&mut sock).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                )
                .await;
        }
    });

    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut s = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req = format!(
        "CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\nX-Zniff-Source-App: Safari\r\n\r\n"
    );
    s.write_all(connect_req.as_bytes()).await.unwrap();
    let (connect_head, _) = read_header_block(&mut s).await.unwrap();
    let connect_text = String::from_utf8_lossy(&connect_head);
    assert!(
        connect_text.starts_with("HTTP/1.1 200 Connection Established"),
        "{connect_text}"
    );

    let inner_req =
        format!("GET /tp-plain HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n");
    s.write_all(inner_req.as_bytes()).await.unwrap();
    let resp = read_h1_message(&mut s).await;
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.starts_with("HTTP/1.1 200 OK"), "{resp_text}");
    assert!(resp_text.ends_with("hello"), "{resp_text}");

    let flows = hub.with_session(|session| session.flows());
    assert_eq!(flows.len(), 1);
    let flow = &flows[0];
    assert_eq!(flow.method, "GET");
    assert_eq!(flow.path, "/tp-plain");
    assert_eq!(flow.status, Some(200));
    assert_eq!(flow.client_ip, "127.0.0.1 (Safari)");
    assert_eq!(flow.response_body, b"hello");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_binary_tcp_connect_passthrough_samples_4kb_and_tracks_bytes() {
    let dir = std::env::temp_dir().join(format!("zniff-tcp-plain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let req_payload = vec![0x55_u8; 6000];
    let res_payload = vec![0xAA_u8; 6000];
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let expected_req = req_payload.clone();
    let reply = res_payload.clone();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut got = vec![0_u8; expected_req.len()];
        sock.read_exact(&mut got).await.unwrap();
        assert_eq!(got, expected_req);
        sock.write_all(&reply).await.unwrap();
        sock.flush().await.unwrap();
        let _ = sock.shutdown().await;
    });

    hub.set_rules(&format!("resolve tcp.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"CONNECT tcp.vicanso.dev:9000 HTTP/1.1\r\nHost: tcp.vicanso.dev:9000\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut client).await;

    client.write_all(&req_payload).await.unwrap();
    client.flush().await.unwrap();
    let _ = client.shutdown().await;
    let mut got_res = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut got_res))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got_res, res_payload);

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Tunnel);
    assert_eq!(flow.method, "TCP");
    assert_eq!(flow.host, "tcp.vicanso.dev");
    assert_eq!(flow.path, ":9000");
    assert!(flow.status.is_none());
    assert!(flow.is_tunnel_passthrough());
    assert!(!flow.is_failed());
    assert_eq!(flow.request_bytes, 6000);
    assert_eq!(flow.response_bytes, 6000);
    assert_eq!(flow.request_body.len(), TUNNEL_SAMPLE_CAP);
    assert_eq!(flow.request_body, req_payload[..TUNNEL_SAMPLE_CAP]);
    assert_eq!(flow.response_body.len(), TUNNEL_SAMPLE_CAP);
    assert_eq!(flow.response_body, res_payload[..TUNNEL_SAMPLE_CAP]);
    assert!(flow.request_truncated);
    assert!(flow.response_truncated);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn server_speaks_first_tcp_on_non_https_port_falls_back_after_idle_probe() {
    let dir = std::env::temp_dir().join(format!("zniff-tcp-srvfirst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        sock.write_all(b"220 custom.vicanso.dev READY\r\n")
            .await
            .unwrap();
        sock.flush().await.unwrap();
        let mut req = [0_u8; 13];
        sock.read_exact(&mut req).await.unwrap();
        assert_eq!(&req, b"HELO client\r\n");
        sock.write_all(b"250 OK\r\n").await.unwrap();
        sock.flush().await.unwrap();
        let _ = sock.shutdown().await;
    });

    hub.set_rules(&format!("resolve smtp.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"CONNECT smtp.vicanso.dev:2525 HTTP/1.1\r\nHost: smtp.vicanso.dev:2525\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut client).await;

    let mut greeting = [0_u8; 30];
    timeout(Duration::from_secs(5), client.read_exact(&mut greeting))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&greeting, b"220 custom.vicanso.dev READY\r\n");
    client.write_all(b"HELO client\r\n").await.unwrap();
    client.flush().await.unwrap();
    let _ = client.shutdown().await;
    let mut rest = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut rest))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&rest, b"250 OK\r\n");

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Tunnel);
    assert_eq!(flow.method, "TCP");
    assert_eq!(flow.host, "smtp.vicanso.dev");
    assert_eq!(flow.path, ":2525");
    assert_eq!(flow.error.as_deref(), Some(TUNNEL_NOTICE_SERVER_FIRST));
    assert!(!flow.is_failed());
    assert_eq!(flow.request_body, b"HELO client\r\n");
    assert_eq!(
        flow.response_body,
        b"220 custom.vicanso.dev READY\r\n250 OK\r\n"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn tls_non_http_alpn_passthrough_preserves_end_to_end_tls_without_body_sample() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-tls-alpn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["mqtt.vicanso.dev"]);
    let mut server_config = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    server_config.alpn_protocols = vec![b"mqtt".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut req = [0_u8; 16];
        tls.read_exact(&mut req).await.unwrap();
        assert_eq!(req, [0x24; 16]);
        tls.write_all(&[0x42; 16]).await.unwrap();
        tls.flush().await.unwrap();
        let _ = tls.shutdown().await;
    });

    hub.set_rules(&format!("resolve mqtt.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(
        b"CONNECT mqtt.vicanso.dev:8883 HTTP/1.1\r\nHost: mqtt.vicanso.dev:8883\r\n\r\n",
    )
    .await
    .unwrap();
    read_http_head(&mut sock).await;

    // Trust origin_ca directly (NOT zniff CA), proving true un-decrypted passthrough.
    let mut roots = RootCertStore::empty();
    roots.add(origin_ca.der().clone()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"mqtt".to_vec()];
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let mut tls = connector
        .connect(ServerName::try_from("mqtt.vicanso.dev").unwrap(), sock)
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"mqtt".as_slice()));
    tls.write_all(&[0x24; 16]).await.unwrap();
    tls.flush().await.unwrap();
    let mut reply = [0_u8; 16];
    timeout(Duration::from_secs(5), tls.read_exact(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, [0x42; 16]);
    let _ = tls.shutdown().await;

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Tunnel);
    assert_eq!(flow.method, "TLS");
    assert_eq!(
        flow.error.as_deref(),
        Some("非 HTTP ALPN（mqtt），已改为隧道")
    );
    assert!(!flow.is_failed());
    assert!(flow.request_bytes > 0);
    assert!(flow.response_bytes > 0);
    assert!(flow.request_body.is_empty());
    assert!(flow.response_body.is_empty());
    assert!(!flow.request_truncated);
    assert!(!flow.response_truncated);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn decrypted_tls_non_http_payload_relays_with_4kb_sample_and_tls_metadata() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-tls-decoded-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let mut hub = Hub::new(ca.clone()).unwrap();

    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["tls.vicanso.dev"]);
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

    let req_payload: Vec<u8> = [0x01_u8, 0x02].repeat(2500);
    let res_payload: Vec<u8> = [0x03_u8, 0x04].repeat(2500);
    let expected_req = req_payload.clone();
    let reply = res_payload.clone();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut got = vec![0_u8; expected_req.len()];
        tls.read_exact(&mut got).await.unwrap();
        assert_eq!(got, expected_req);
        tls.write_all(&reply).await.unwrap();
        tls.flush().await.unwrap();
        let _ = tls.shutdown().await;
    });

    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    hub.set_rules(&format!("resolve tls.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(b"CONNECT tls.vicanso.dev:8443 HTTP/1.1\r\nHost: tls.vicanso.dev:8443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut sock).await;

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let mut tls = connector
        .connect(ServerName::try_from("tls.vicanso.dev").unwrap(), sock)
        .await
        .unwrap();
    tls.write_all(&req_payload).await.unwrap();
    tls.flush().await.unwrap();
    let mut got_res = vec![0_u8; res_payload.len()];
    timeout(Duration::from_secs(5), tls.read_exact(&mut got_res))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got_res, res_payload);
    let _ = tls.shutdown().await;

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Tunnel);
    assert_eq!(flow.method, "TLS");
    assert_eq!(
        flow.error.as_deref(),
        Some(crate::session::TUNNEL_NOTICE_NON_HTTP_TLS)
    );
    assert!(!flow.is_failed());
    assert!(!flow.conn_info.tls_version.is_empty());
    assert_eq!(flow.request_bytes, 5000);
    assert_eq!(flow.response_bytes, 5000);
    assert_eq!(flow.request_body.len(), TUNNEL_SAMPLE_CAP);
    assert_eq!(flow.request_body, req_payload[..TUNNEL_SAMPLE_CAP]);
    assert_eq!(flow.response_body.len(), TUNNEL_SAMPLE_CAP);
    assert_eq!(flow.response_body, res_payload[..TUNNEL_SAMPLE_CAP]);
    assert!(flow.request_truncated);
    assert!(flow.response_truncated);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn fragmented_http1_over_tls_stays_http11_not_tunnel() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-tls-split-h1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let mut hub = Hub::new(ca.clone()).unwrap();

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
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let raw = read_h1_message(&mut tls).await;
        let raw_text = String::from_utf8_lossy(&raw);
        assert!(
            raw_text.starts_with("GET ") && raw_text.contains("/split HTTP/1.1"),
            "{raw_text}"
        );
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nsplit-ok")
            .await
            .unwrap();
        tls.flush().await.unwrap();
        let _ = tls.shutdown().await;
    });

    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    hub.set_rules(&format!("resolve api.vicanso.dev {origin_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(b"CONNECT api.vicanso.dev:443 HTTP/1.1\r\nHost: api.vicanso.dev:443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut sock).await;

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let mut tls = connector
        .connect(ServerName::try_from("api.vicanso.dev").unwrap(), sock)
        .await
        .unwrap();
    tls.write_all(b"G").await.unwrap();
    tls.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    tls.write_all(b"ET /split HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    tls.flush().await.unwrap();

    let mut out = Vec::new();
    timeout(Duration::from_secs(5), tls.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out).contains("split-ok"),
        "{}",
        String::from_utf8_lossy(&out)
    );

    let flow = wait_first_finished_flow(&hub).await;
    assert_eq!(flow.protocol, Protocol::Http11);
    assert_eq!(flow.method, "GET");
    assert_eq!(flow.status, Some(200));
    assert!(flow.error.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
