use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

async fn spawn_http_echo_on(bind_addr: &str, body_tag: &'static str) -> SocketAddr {
    let listener = TcpListener::bind(bind_addr).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let raw = read_h1_message(&mut sock).await;
                let text = String::from_utf8_lossy(&raw);
                let first_line = text.lines().next().unwrap_or("");
                let resp_body = format!("{body_tag}:{first_line}");
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(resp_body.as_bytes()).await;
            });
        }
    });
    addr
}

async fn spawn_tls_echo_on(
    bind_addr: &str,
    hosts: &[&str],
    body_tag: &'static str,
) -> (SocketAddr, rcgen::Certificate) {
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(hosts);
    let tls_cfg = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = TcpListener::bind(bind_addr).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(sock).await {
                    let req = read_h1_message(&mut tls).await;
                    let text = String::from_utf8_lossy(&req);
                    let first_line = text.lines().next().unwrap_or("");
                    let resp_body = format!("{body_tag}:{first_line}");
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = tls.write_all(head.as_bytes()).await;
                    let _ = tls.write_all(resp_body.as_bytes()).await;
                }
            });
        }
    });
    (addr, origin_ca)
}

async fn tls_over_connected_stream(
    ca: &Ca,
    stream: TcpStream,
    server_name: ServerName<'static>,
    req: &[u8],
) -> String {
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let mut tls = TlsConnector::from(Arc::new(client_cfg))
        .connect(server_name, stream)
        .await
        .unwrap();
    tls.write_all(req).await.unwrap();
    tls.flush().await.unwrap();
    let resp = read_h1_message(&mut tls).await;
    String::from_utf8_lossy(&resp).into_owned()
}

async fn socks5_connect_raw(
    proxy_addr: SocketAddr,
    atyp: u8,
    addr_bytes: &[u8],
    port: u16,
    auth: Option<(&str, &str)>,
) -> std::result::Result<TcpStream, u8> {
    let mut stream = TcpStream::connect(proxy_addr).await.unwrap();
    let greeting: &[u8] = if auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream.write_all(greeting).await.unwrap();
    let mut method_reply = [0_u8; 2];
    stream.read_exact(&mut method_reply).await.unwrap();
    assert_eq!(method_reply[0], 0x05);
    match method_reply[1] {
        0x00 => assert!(auth.is_none()),
        0x02 => {
            let (user, pass) = auth.expect("server requested auth");
            let mut msg = vec![0x01, user.len() as u8];
            msg.extend_from_slice(user.as_bytes());
            msg.push(pass.len() as u8);
            msg.extend_from_slice(pass.as_bytes());
            stream.write_all(&msg).await.unwrap();
            let mut auth_reply = [0_u8; 2];
            stream.read_exact(&mut auth_reply).await.unwrap();
            if auth_reply != [0x01, 0x00] {
                return Err(0xFE);
            }
        }
        other => return Err(other),
    }

    let mut req = vec![0x05, 0x01, 0x00, atyp];
    if atyp == 0x03 {
        req.push(addr_bytes.len() as u8);
    }
    req.extend_from_slice(addr_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await.unwrap();

    let mut rep = [0_u8; 4];
    stream.read_exact(&mut rep).await.unwrap();
    let tail_len = match rep[3] {
        0x01 => 6,
        0x04 => 18,
        0x03 => {
            let mut len = [0_u8; 1];
            stream.read_exact(&mut len).await.unwrap();
            len[0] as usize + 2
        }
        other => panic!("unexpected reply atyp {other:#x}"),
    };
    let mut tail = vec![0_u8; tail_len];
    stream.read_exact(&mut tail).await.unwrap();
    if rep[1] != 0x00 {
        return Err(rep[1]);
    }
    Ok(stream)
}

#[tokio::test]
async fn socks5_inbound_domain_https_mitm_and_plain_http() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-s5in-dom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let plain_addr = spawn_http_echo_on("127.0.0.1:0", "plain-socks5").await;
    let (tls_addr, origin_ca) =
        spawn_tls_echo_on("127.0.0.1:0", &["api.vicanso.dev"], "tls-socks5").await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    hub.set_rules(&format!(
        "resolve api.vicanso.dev {}\nresolve test.vicanso.dev {}",
        tls_addr, plain_addr
    ));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // 1. HTTPS MITM via inbound SOCKS5 domain target (uses zniff's RFC 1928 client).
    let mut socks_tls = TcpStream::connect(proxy_addr).await.unwrap();
    super::socks5::socks5_handshake(&mut socks_tls, "api.vicanso.dev", 443, true, None)
        .await
        .unwrap();
    let tls_resp = tls_over_connected_stream(
        &ca,
        socks_tls,
        ServerName::try_from("api.vicanso.dev".to_string()).unwrap(),
        b"GET /v1/socks HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        tls_resp.contains("tls-socks5:") && tls_resp.contains("/v1/socks"),
        "{tls_resp}"
    );

    // 2. Plain HTTP over inbound SOCKS5.
    let mut socks_plain = TcpStream::connect(proxy_addr).await.unwrap();
    super::socks5::socks5_handshake(&mut socks_plain, "test.vicanso.dev", 80, true, None)
        .await
        .unwrap();
    socks_plain
        .write_all(
            b"POST /plain-post HTTP/1.1\r\nHost: test.vicanso.dev\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload",
        )
        .await
        .unwrap();
    let plain_resp = read_h1_message(&mut socks_plain).await;
    let plain_text = String::from_utf8_lossy(&plain_resp);
    assert!(
        plain_text.contains("plain-socks5:POST /plain-post"),
        "{plain_text}"
    );

    // 3. Verify standard HTTP proxy request on the SAME port remains intact.
    let http_resp = send_proxy_http_raw(
        proxy_addr,
        b"GET http://test.vicanso.dev/direct-http HTTP/1.1\r\nHost: test.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        http_resp.contains("plain-socks5:GET /direct-http"),
        "{http_resp}"
    );

    let flows = hydrated_flows(&hub);
    assert_eq!(flows.len(), 3);
    assert!(
        flows
            .iter()
            .any(|f| f.url == "https://api.vicanso.dev/v1/socks" && f.status == Some(200))
    );
    assert!(flows.iter().any(|f| {
        f.url == "http://test.vicanso.dev/plain-post" && f.request_body == b"payload"
    }));
    assert!(
        flows
            .iter()
            .any(|f| f.url == "http://test.vicanso.dev/direct-http")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn socks5_inbound_ipv4_and_ipv6_targets() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-s5in-ip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (v4_tls_addr, v4_ca) = spawn_tls_echo_on("127.0.0.1:0", &["127.0.0.1"], "v4-tls").await;
    let v4_plain_addr = spawn_http_echo_on("127.0.0.1:0", "v4-plain").await;
    let (v6_tls_addr, v6_ca) = spawn_tls_echo_on("[::1]:0", &["::1"], "v6-tls").await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(v4_ca.der().clone());
    hub.add_trust_anchor(v6_ca.der().clone());
    let hub = Arc::new(hub);

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // IPv4 ATYP=0x01 HTTPS MITM.
    let v4_sock = socks5_connect_raw(
        proxy_addr,
        0x01,
        &Ipv4Addr::LOCALHOST.octets(),
        v4_tls_addr.port(),
        None,
    )
    .await
    .unwrap();
    let v4_tls_req = format!(
        "GET /v4-tls HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        v4_tls_addr.port()
    );
    let v4_tls_resp = tls_over_connected_stream(
        &ca,
        v4_sock,
        ServerName::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST).into()),
        v4_tls_req.as_bytes(),
    )
    .await;
    assert!(
        v4_tls_resp.contains("v4-tls:") && v4_tls_resp.contains("/v4-tls"),
        "{v4_tls_resp}"
    );

    // IPv4 ATYP=0x01 plain HTTP.
    let mut v4_plain = socks5_connect_raw(
        proxy_addr,
        0x01,
        &Ipv4Addr::LOCALHOST.octets(),
        v4_plain_addr.port(),
        None,
    )
    .await
    .unwrap();
    let v4_http_req = format!(
        "GET /v4-plain HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        v4_plain_addr.port()
    );
    v4_plain.write_all(v4_http_req.as_bytes()).await.unwrap();
    let v4_http_resp = String::from_utf8_lossy(&read_h1_message(&mut v4_plain).await).into_owned();
    assert!(
        v4_http_resp.contains("v4-plain:GET /v4-plain"),
        "{v4_http_resp}"
    );

    // IPv6 ATYP=0x04 HTTPS MITM.
    let v6_sock = socks5_connect_raw(
        proxy_addr,
        0x04,
        &Ipv6Addr::LOCALHOST.octets(),
        v6_tls_addr.port(),
        None,
    )
    .await
    .unwrap();
    let v6_tls_req = format!(
        "GET /v6-tls HTTP/1.1\r\nHost: [::1]:{}\r\nConnection: close\r\n\r\n",
        v6_tls_addr.port()
    );
    let v6_tls_resp = tls_over_connected_stream(
        &ca,
        v6_sock,
        ServerName::IpAddress(IpAddr::V6(Ipv6Addr::LOCALHOST).into()),
        v6_tls_req.as_bytes(),
    )
    .await;
    assert!(
        v6_tls_resp.contains("v6-tls:") && v6_tls_resp.contains("/v6-tls"),
        "{v6_tls_resp}"
    );

    let flows = hydrated_flows(&hub);
    assert!(flows.iter().any(|f| f.host == "::1" && f.path == "/v6-tls"));
    assert!(
        flows
            .iter()
            .any(|f| f.host == "127.0.0.1" && f.path == "/v4-tls")
    );
    assert!(
        flows
            .iter()
            .any(|f| f.host == "127.0.0.1" && f.path == "/v4-plain")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn socks5_inbound_rfc1929_auth_and_allow_hosts_enforcement() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-s5in-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (tls_addr, origin_ca) =
        spawn_tls_echo_on("127.0.0.1:0", &["api.vicanso.dev"], "auth-ok").await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    hub.set_proxy_auth("suser:s@pass:1");
    hub.set_allow_hosts("api.vicanso.dev").unwrap();
    hub.set_rules(&format!("resolve api.vicanso.dev {tls_addr}"));

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    // 1. Client without 0x02 auth support is rejected with 0xFF.
    assert_eq!(
        socks5_connect_raw(proxy_addr, 0x03, b"api.vicanso.dev", 443, None)
            .await
            .unwrap_err(),
        0xFF
    );

    // 2. Wrong RFC 1929 password is rejected (0x01 auth failure).
    assert_eq!(
        socks5_connect_raw(
            proxy_addr,
            0x03,
            b"api.vicanso.dev",
            443,
            Some(("suser", "wrong")),
        )
        .await
        .unwrap_err(),
        0xFE
    );

    // 3. Disallowed host fails with SOCKS5 reply 0x02 and increments allow_denied.
    assert_eq!(
        socks5_connect_raw(
            proxy_addr,
            0x03,
            b"blocked.vicanso.dev",
            443,
            Some(("suser", "s@pass:1")),
        )
        .await
        .unwrap_err(),
        0x02
    );
    let denied = hub.allow_denied_summary();
    assert_eq!(denied.total, 1);
    assert_eq!(denied.hosts, vec![("blocked.vicanso.dev".into(), 1)]);

    // 4. Correct auth + allowed domain completes full HTTPS MITM.
    let mut authed = TcpStream::connect(proxy_addr).await.unwrap();
    let creds = ("suser".to_string(), "s@pass:1".to_string());
    super::socks5::socks5_handshake(&mut authed, "api.vicanso.dev", 443, true, Some(&creds))
        .await
        .unwrap();
    let resp = tls_over_connected_stream(
        &ca,
        authed,
        ServerName::try_from("api.vicanso.dev".to_string()).unwrap(),
        b"GET /authed HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        resp.contains("auth-ok:") && resp.contains("/authed"),
        "{resp}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
