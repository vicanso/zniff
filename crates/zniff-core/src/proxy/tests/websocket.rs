use super::*;

#[tokio::test]
async fn websocket_handshake_is_recorded_and_frames_are_not() {
    let dir = std::env::temp_dir().join(format!("snoop-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = sock.read(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf[..n]);
        assert!(text.contains("Upgrade: websocket"), "{text}");
        let resp =
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
        sock.write_all(resp.as_bytes()).await.unwrap();
        let mut frame = [0u8; 4];
        sock.read_exact(&mut frame).await.unwrap();
        assert_eq!(&frame, b"ping");
        sock.write_all(b"pong").await.unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/chat HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), client.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        header.push(byte[0]);
    }
    let header_text = String::from_utf8_lossy(&header);
    assert!(header_text.contains("101"), "{header_text}");
    client.write_all(b"ping").await.unwrap();
    let mut pong = [0u8; 4];
    timeout(Duration::from_secs(5), client.read_exact(&mut pong))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&pong, b"pong");
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.protocol, Protocol::WebSocket);
    assert_eq!(flow.status, Some(101));
    assert!(flow.response_body.is_empty(), "{:?}", flow.response_body);
    assert!(flow.request_body.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn websocket_text_frame_is_recorded_beside_the_handshake() {
    let dir = std::env::temp_dir().join(format!("zniff-ws-frame-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 1024];
        let _ = sock.read(&mut buf).await.unwrap();
        sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .await
                .unwrap();
        sock.write_all(&[0x81, 0x02, b'h', b'i']).await.unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/chat HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), client.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        header.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&header).contains("101"));
    let mut frame = [0u8; 4];
    timeout(Duration::from_secs(5), client.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x02, b'h', b'i']);
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.protocol, Protocol::WebSocket);
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.messages[0].kind, "文本");
    assert_eq!(flow.messages[0].text, "hi");
    assert!(flow.response_body.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_wss_echo_origin(server_config: rustls::ServerConfig) -> std::net::SocketAddr {
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_config));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut req_head = Vec::new();
        let mut byte = [0u8; 1];
        while !req_head.ends_with(b"\r\n\r\n") {
            let n = tls.read(&mut byte).await.unwrap();
            assert_ne!(n, 0);
            req_head.push(byte[0]);
        }
        tls.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await
        .unwrap();
        let mut client_frame = [0u8; 8];
        tls.read_exact(&mut client_frame).await.unwrap();
        let mask = [
            client_frame[2],
            client_frame[3],
            client_frame[4],
            client_frame[5],
        ];
        let payload = [client_frame[6] ^ mask[0], client_frame[7] ^ mask[1]];
        assert_eq!(&payload, b"ok");
        tls.write_all(&[0x81, 0x02, payload[0], payload[1]])
            .await
            .unwrap();
        let _ = tls.shutdown().await;
    });
    origin_addr
}

#[tokio::test]
async fn wss_websocket_echoes_and_records_frames() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-wss-{}", std::process::id()));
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
    let origin_addr = spawn_wss_echo_origin(server_config).await;

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut tls = connect_mitm(proxy_addr, origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    let req = format!(
        "GET /ws HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), tls.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        header.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&header);
    assert!(head.contains("101"), "{head}");

    let masked = [0x81, 0x82, 1, 2, 3, 4, b'o' ^ 1, b'k' ^ 2];
    tls.write_all(&masked).await.unwrap();

    let mut frame = [0u8; 4];
    timeout(Duration::from_secs(5), tls.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x02, b'o', b'k']);
    drop(tls);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = hub.with_session(|session| {
            session
                .get(1)
                .is_some_and(|flow| flow.messages.len() == 2 && flow.finished_at.is_some())
        });
        if done || std::time::Instant::now() > deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.protocol, Protocol::WebSocket);
    assert_eq!(flow.messages.len(), 2);
    assert_eq!(flow.messages[0].text, "ok");
    assert_eq!(flow.messages[1].text, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn websocket_extension_is_not_forwarded() {
    let dir = std::env::temp_dir().join(format!("zniff-ws-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen_task = seen.clone();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let req = read_h1_message(&mut sock).await;
        *seen_task.lock().unwrap() = String::from_utf8_lossy(&req).into_owned();
        sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Extensions: permessage-deflate\r\nConnection: Upgrade\r\n\r\n")
                .await
                .unwrap();
        sock.write_all(&[0x81, 0x05, b'p', b'l', b'a', b'i', b'n'])
            .await
            .unwrap();
    });
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/chat HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Extensions: permessage-deflate\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let header = read_h1_message(&mut client).await;
    let header_text = String::from_utf8_lossy(&header);
    assert!(header_text.contains("101"), "{header_text}");
    assert!(
        !header_text
            .to_ascii_lowercase()
            .contains("sec-websocket-extensions"),
        "{header_text}"
    );
    let mut frame = [0u8; 7];
    timeout(Duration::from_secs(5), client.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x05, b'p', b'l', b'a', b'i', b'n']);
    let origin_text = seen.lock().unwrap().clone();
    assert!(
        !origin_text
            .to_ascii_lowercase()
            .contains("sec-websocket-extensions"),
        "{origin_text}"
    );
    assert!(
        origin_text
            .to_ascii_lowercase()
            .contains("upgrade: websocket"),
        "{origin_text}"
    );
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.messages[0].text, "plain");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn copy_with_messages_records_initial_frame_before_writing_to_client() {
    let dir = std::env::temp_dir().join(format!("zniff-ws-init-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let id = hub.open(FlowDraft {
        protocol: Protocol::WebSocket,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/ws".into(),
        url: "ws://api.vicanso.dev/ws".into(),
        request_headers: Vec::new(),
    });

    let (mut client_proxy, mut client_peer) = tokio::io::duplex(64);
    let (mut origin_proxy, _origin_hold) = tokio::io::duplex(64);
    let hub_bg = Arc::clone(&hub);
    let copier = tokio::spawn(async move {
        let initial = [0x81, 0x03, b'w', b's', b'!'];
        let _ = super::wire::copy_with_messages(
            &mut client_proxy,
            &mut origin_proxy,
            &hub_bg,
            id,
            &initial,
        )
        .await;
    });

    let mut frame = [0u8; 5];
    timeout(Duration::from_secs(5), client_peer.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x03, b'w', b's', b'!']);

    // Assert immediately while origin is still open and copy_with_messages has not exited.
    let flow = hub.with_session(|s| s.get(id).cloned()).expect("ws flow");
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.messages[0].text, "ws!");

    drop(client_peer);
    drop(_origin_hold);
    let _ = copier.await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn websocket_coalesced_101_and_initial_frame_recorded_before_client_reads() {
    let dir = std::env::temp_dir().join(format!("zniff-ws-coal-http-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut buf = vec![0u8; 1024];
        let _ = sock.read(&mut buf).await.unwrap();
        let mut coalesced =
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"
                .to_vec();
        coalesced.extend_from_slice(&[0x81, 0x03, b'w', b's', b'!']);
        sock.write_all(&coalesced).await.unwrap();
        let _ = hold_rx.await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = Arc::clone(&hub);
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET http://{origin_addr}/chat HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), client.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        header.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&header).contains("101"));
    let mut frame = [0u8; 5];
    timeout(Duration::from_secs(5), client.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x03, b'w', b's', b'!']);

    let flow = hub.with_session(|s| s.get(1).cloned()).expect("flow");
    assert_eq!(flow.status, Some(101));
    assert_eq!(flow.protocol, Protocol::WebSocket);
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.messages[0].text, "ws!");

    let _ = hold_tx.send(());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn wss_coalesced_101_and_initial_frame_recorded_before_client_reads() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-ws-coal-wss-{}", std::process::id()));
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
    let (hold_tx, hold_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        let mut req_head = Vec::new();
        let mut byte = [0u8; 1];
        while !req_head.ends_with(b"\r\n\r\n") {
            let n = tls.read(&mut byte).await.unwrap();
            assert_ne!(n, 0);
            req_head.push(byte[0]);
        }
        let mut coalesced =
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"
                .to_vec();
        coalesced.extend_from_slice(&[0x81, 0x03, b'w', b's', b'!']);
        tls.write_all(&coalesced).await.unwrap();
        let _ = hold_rx.await;
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = Arc::clone(&hub);
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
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
    .unwrap()
    .unwrap();

    let req = format!(
        "GET /ws HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    tls.write_all(req.as_bytes()).await.unwrap();
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), tls.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        header.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&header).contains("101"));
    let mut frame = [0u8; 5];
    timeout(Duration::from_secs(5), tls.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x03, b'w', b's', b'!']);

    let flow = hub.with_session(|s| s.get(1).cloned()).expect("flow");
    assert_eq!(flow.status, Some(101));
    assert_eq!(flow.protocol, Protocol::WebSocket);
    assert_eq!(flow.messages.len(), 1);
    assert_eq!(flow.messages[0].text, "ws!");

    let _ = hold_tx.send(());
    let _ = std::fs::remove_dir_all(&dir);
}
