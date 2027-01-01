use super::*;

#[test]
fn forward_errors_include_a_guess() {
    let dead = anyhow::Error::msg("connection was not ready").context("HTTP/2 上游");
    let text = super::explain_flow_error(&dead);
    assert!(text.starts_with("HTTP/2 上游。猜测："), "{text}");
    assert!(text.contains("重新连接"), "{text}");

    let reset = anyhow::Error::from(std::io::Error::new(
        std::io::ErrorKind::ConnectionReset,
        "connection reset",
    ))
    .context("HTTP/2 上游");
    assert!(super::explain_flow_error(&reset).contains("重置"));

    let timeout = anyhow::Error::msg("deadline has elapsed").context("连接源站超时");
    assert!(super::explain_flow_error(&timeout).contains("时限"));

    let clear = anyhow::Error::msg("编辑后的 URL 不能重放");
    assert_eq!(super::explain_flow_error(&clear), "编辑后的 URL 不能重放");

    let h1 = anyhow::Error::msg("upstream").context("上游 HTTP/1.1 没有返回");
    assert!(super::explain_flow_error(&h1).contains("没有把响应"));

    let closed = anyhow::Error::msg("gone").context("上游 HTTP/1.1 已经关闭");
    assert!(super::explain_flow_error(&closed).contains("HTTP/1.1 连接已经结束"));

    let mapped = anyhow::Error::msg("gone").context("映射连接未就绪");
    assert!(super::explain_flow_error(&mapped).contains("转发规则"));

    let kept = anyhow::Error::msg("证书被拒绝。猜测：客户端不信任 zniff CA。");
    assert_eq!(super::explain_flow_error(&kept), kept.to_string());
}

#[test]
fn client_tls_reason_guesses_pinning_or_an_untrusted_ca() {
    let reset = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset");
    assert!(super::client_tls_reason(&reset, "www.google.com").contains("证书钉扎"));
    assert!(super::client_tls_reason(&reset, "api.example.com").contains("zniff CA"));
    let alert = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::AlertReceived(rustls::AlertDescription::UnknownCA),
    );
    assert!(super::client_tls_reason(&alert, "api.example.com").contains("不信任 zniff CA"));
    assert!(!super::likely_pinned("notgoogle.com"));
    assert!(super::likely_pinned("mail.google.com"));
}

#[test]
fn origin_tls_reason_names_the_certificate_or_handshake() {
    let unknown = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
    );
    let unknown = anyhow::Error::from(unknown).context("源站 TLS");
    assert_eq!(
        super::origin_tls_reason(&unknown),
        "源站证书不在内置根证书里，已改为隧道"
    );

    let alert = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::AlertReceived(rustls::AlertDescription::HandshakeFailure),
    );
    let alert = anyhow::Error::from(alert).context("源站 TLS");
    assert_eq!(
        super::origin_tls_reason(&alert),
        "源站中止握手（HandshakeFailure），已改为隧道"
    );

    let reset = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "connection reset");
    let reset = anyhow::Error::from(reset).context("源站 TLS");
    assert_eq!(
        super::origin_tls_reason(&reset),
        "源站 TLS 失败，已改为隧道: connection reset"
    );
}

#[test]
fn origin_tls_reason_differentiates_client_cert_and_preserves_context() {
    // 1. Encrypted key error preservation
    let encrypted_root = anyhow::anyhow!(
        "私钥已加密（ENCRYPTED PRIVATE KEY），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl pkcs8 -in encrypted.key -out decrypted.key）"
    );
    let err = encrypted_root
        .context("解析私钥 /var/certs/badssl.key")
        .context("读取客户端证书 /var/certs/badssl.crt")
        .context("加载源站 mTLS 客户端证书 (client.badssl.com)");

    let reason = super::origin_tls_reason(&err);
    assert!(
        reason.starts_with("客户端证书加载失败: "),
        "must have client cert failure prefix: {reason}"
    );
    assert!(
        reason.contains("client.badssl.com"),
        "must preserve host: {reason}"
    );
    assert!(
        reason.contains("/var/certs/badssl.crt"),
        "must preserve cert path: {reason}"
    );
    assert!(
        reason.contains("/var/certs/badssl.key"),
        "must preserve key path: {reason}"
    );
    assert!(
        reason.contains("ENCRYPTED PRIVATE KEY"),
        "must preserve encrypted key hint: {reason}"
    );
    assert!(
        reason.contains("openssl pkcs8 -in encrypted.key -out decrypted.key"),
        "must preserve openssl remediation command: {reason}"
    );
    assert!(
        !reason.contains("源站 TLS 失败"),
        "must NOT be labeled as origin TLS failure: {reason}"
    );

    // 2. Client auth key mismatch preservation
    let mismatch = rustls::Error::InconsistentKeys(rustls::InconsistentKeys::Unknown);
    let err = anyhow::Error::from(mismatch).context(
            "配置源站 mTLS 客户端证书 (client.badssl.com, cert=/var/certs/badssl.crt, key=/var/certs/badssl.key)",
        );
    let reason = super::origin_tls_reason(&err);
    assert!(
        reason.starts_with("客户端证书加载失败: "),
        "must have client cert failure prefix: {reason}"
    );
    assert!(
        reason.contains("client.badssl.com"),
        "must preserve host: {reason}"
    );
    assert!(
        reason.contains("/var/certs/badssl.crt") && reason.contains("/var/certs/badssl.key"),
        "must preserve cert and key paths on KeyMismatch: {reason}"
    );
    assert!(
        reason.contains("KeyMismatch") || reason.contains("keys may not be consistent"),
        "must preserve mismatch details: {reason}"
    );
    assert!(
        !reason.contains("源站 TLS 失败"),
        "must NOT be labeled as origin TLS failure: {reason}"
    );

    // 3. File not found preservation
    let io_err = std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "No such file or directory (os error 2)",
    );
    let err = anyhow::Error::from(io_err)
        .context("读取私钥文件 /var/certs/missing.key")
        .context("读取客户端证书 /var/certs/missing.crt")
        .context("加载源站 mTLS 客户端证书 (api.internal.net)");
    let reason = super::origin_tls_reason(&err);
    assert!(
        reason.starts_with("客户端证书加载失败: "),
        "must have client cert failure prefix: {reason}"
    );
    assert!(
        reason.contains("api.internal.net"),
        "must preserve host: {reason}"
    );
    assert!(
        reason.contains("/var/certs/missing.key"),
        "must preserve missing file: {reason}"
    );
    assert!(
        reason.contains("No such file or directory"),
        "must preserve io error: {reason}"
    );
}

#[tokio::test]
async fn client_cert_loading_failure_records_clear_reason() {
    let dir = std::env::temp_dir().join(format!("zniff-mtls-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let client_certs_dir = dir.join("client-certs");
    std::fs::create_dir_all(&client_certs_dir).unwrap();

    let (_, cert, _) = test_origin_cert();
    std::fs::write(client_certs_dir.join("mtls.badssl.com.crt"), cert.pem()).unwrap();
    std::fs::write(
        client_certs_dir.join("mtls.badssl.com.key"),
        "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIF\n-----END ENCRYPTED PRIVATE KEY-----\n",
    )
    .unwrap();

    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let res = hub.client_config_for_host("mtls.badssl.com", &[b"http/1.1".to_vec()]);
    assert!(res.is_err());
    let err = res.unwrap_err();
    let reason = super::origin_tls_reason(&err);

    assert!(reason.starts_with("客户端证书加载失败: "));
    assert!(reason.contains("mtls.badssl.com"));
    assert!(reason.contains("mtls.badssl.com.crt"));
    assert!(reason.contains("mtls.badssl.com.key"));
    assert!(reason.contains("ENCRYPTED PRIVATE KEY"));
    assert!(reason.contains("openssl pkcs8 -in encrypted.key -out decrypted.key"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_is_loopback_host() {
    assert!(super::is_loopback_host("localhost"));
    assert!(super::is_loopback_host("localhost:8877"));
    assert!(super::is_loopback_host("LOCALHOST:8877"));
    assert!(super::is_loopback_host("127.0.0.1"));
    assert!(super::is_loopback_host("127.0.0.1:8877"));
    assert!(super::is_loopback_host("127.0.0.2:8877"));
    assert!(super::is_loopback_host("[::1]"));
    assert!(super::is_loopback_host("[::1]:8877"));
    assert!(super::is_loopback_host("::1"));

    assert!(!super::is_loopback_host(""));
    assert!(!super::is_loopback_host("attacker.example"));
    assert!(!super::is_loopback_host("attacker.example:8877"));
    assert!(!super::is_loopback_host("192.168.1.10:8877"));
    assert!(!super::is_loopback_host("0.0.0.0:8877"));
    assert!(!super::is_loopback_host("evil.localhost:8877"));
    assert!(!super::is_loopback_host("localhost.evil.com:8877"));
}

#[tokio::test]
async fn tls_probe_endpoint_verifies_ca_trust_and_bypasses_allow_hosts() {
    let dir = std::env::temp_dir().join(format!(
        "zniff-tls-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca.clone()).unwrap());
    // Even when allow_hosts restricts proxied domains, zniff.local probe must work.
    hub.set_allow_hosts("only.example.com").unwrap();

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let (tx, rx) = watch::channel(false);
    let server = tokio::spawn(serve(proxy, hub.clone(), rx));

    // Build a rustls client trusting our test CA.
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(b"CONNECT zniff.local:443 HTTP/1.1\r\nHost: zniff.local:443\r\n\r\n")
        .await
        .unwrap();
    let mut resp_buf = [0_u8; 256];
    let n = sock.read(&mut resp_buf).await.unwrap();
    let connect_reply = String::from_utf8_lossy(&resp_buf[..n]);
    assert!(
        connect_reply.starts_with("HTTP/1.1 200"),
        "expected 200 Connection Established, got: {connect_reply}"
    );

    let connector = TlsConnector::from(Arc::new(client_cfg));
    let name = ServerName::try_from("zniff.local".to_string()).unwrap();
    let mut tls = connector.connect(name, sock).await.unwrap();
    tls.write_all(b"GET /probe HTTP/1.1\r\nHost: zniff.local\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out);
    assert!(text.starts_with("HTTP/1.1 200 OK\r\n"), "got: {text}");
    assert!(text.contains("Access-Control-Allow-Origin: *"));
    assert!(text.contains(r#"{"ok":true,"host":"zniff.local","tls":"trusted"}"#));
    assert_eq!(
        hub.with_session(|session| session.len()),
        0,
        "probe should stay untracked"
    );

    // A client without our CA in its trust store must fail TLS verification.
    let empty_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    let mut sock2 = TcpStream::connect(proxy_addr).await.unwrap();
    sock2
        .write_all(b"CONNECT zniff.local:443 HTTP/1.1\r\nHost: zniff.local:443\r\n\r\n")
        .await
        .unwrap();
    let _ = sock2.read(&mut resp_buf).await.unwrap();
    let untrusted = TlsConnector::from(Arc::new(empty_cfg))
        .connect(
            ServerName::try_from("zniff.local".to_string()).unwrap(),
            sock2,
        )
        .await;
    assert!(
        untrusted.is_err(),
        "untrusted CA client must fail TLS probe"
    );

    let _ = tx.send(true);
    let _ = server.await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn local_routes_leave_proxied_roots_alone() {
    assert!(matches!(
        local_route("GET", "/zniff"),
        Some(LocalRoute::Install)
    ));
    assert!(matches!(local_route("GET", "/"), Some(LocalRoute::Install)));
    assert!(matches!(
        local_route("GET", "http://192.168.1.8:8877/zniff"),
        Some(LocalRoute::Install)
    ));
    assert!(local_route("GET", "http://example.com/").is_none());
    assert!(local_route("GET", "http://example.com/index").is_none());
    assert!(matches!(
        local_route("GET", "http://127.0.0.1/zniff-ca.crt"),
        Some(LocalRoute::Cert)
    ));
    assert!(matches!(
        local_route("GET", "/favicon.ico"),
        Some(LocalRoute::Favicon)
    ));
    assert!(local_route("GET", "http://example.com/favicon.ico").is_none());
    assert!(matches!(
        local_route_for("GET", "http://127.0.0.1:8877/favicon.ico", true),
        Some(LocalRoute::Favicon)
    ));
    assert!(local_route("POST", "/zniff").is_none());
    assert!(local_route("CONNECT", "example.com:443").is_none());
}

#[tokio::test]
async fn favicon_and_self_targeted_requests_do_not_loop_or_record() {
    let dir = std::env::temp_dir().join(format!("zniff-self-loop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req =
        format!("GET /favicon.ico HTTP/1.1\r\nHost: {proxy_addr}\r\nConnection: close\r\n\r\n");
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 204"), "{text}");

    let mut client2 = TcpStream::connect(proxy_addr).await.unwrap();
    let req2 = format!(
        "GET http://{proxy_addr}/unknown-local-path HTTP/1.1\r\nHost: {proxy_addr}\r\nConnection: close\r\n\r\n"
    );
    client2.write_all(req2.as_bytes()).await.unwrap();
    let mut resp2 = Vec::new();
    timeout(Duration::from_secs(5), client2.read_to_end(&mut resp2))
        .await
        .unwrap()
        .unwrap();
    let text2 = String::from_utf8_lossy(&resp2);
    assert!(text2.starts_with("HTTP/1.1 404"), "{text2}");

    assert_eq!(hub.with_session(|session| session.flows().len()), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gzip_is_offered_only_when_the_coding_is_accepted() {
    assert!(!accepts_gzip(None));
    assert!(!accepts_gzip(Some("")));
    assert!(!accepts_gzip(Some("identity")));
    assert!(!accepts_gzip(Some("*")));
    assert!(!accepts_gzip(Some("gzip;q=0")));
    assert!(!accepts_gzip(Some("deflate, gzip;q=0.0")));
    assert!(!accepts_gzip(Some("gzip;q=nope")));
    assert!(accepts_gzip(Some("gzip")));
    assert!(accepts_gzip(Some("GZIP")));
    assert!(accepts_gzip(Some("deflate, gzip")));
    assert!(accepts_gzip(Some("br, gzip;q=0.5")));
    let packed = gzip_bytes(b"{\"ok\":true}").expect("gzip");
    assert!(packed.starts_with(&[0x1f, 0x8b]));
    let mut decoder = flate2::read::GzDecoder::new(packed.as_slice());
    let mut plain = Vec::new();
    std::io::Read::read_to_end(&mut decoder, &mut plain).unwrap();
    assert_eq!(plain, b"{\"ok\":true}");
}

#[tokio::test]
async fn install_page_links_to_the_certificate() {
    let dir = std::env::temp_dir().join(format!("zniff-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"GET /zniff HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("200"), "{text}");
    assert!(text.contains("text/html"), "{text}");
    assert!(text.contains("href=\"/zniff-ca.crt\""), "{text}");
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.path, "/zniff");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ca_cert_route_returns_the_pem() {
    let dir = std::env::temp_dir().join(format!("zniff-ca-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let pem = std::fs::read(ca.cert_path()).unwrap();
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client
        .write_all(b"GET http://127.0.0.1/zniff-ca.crt HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.contains("200"), "{text}");
    assert!(text.contains("application/x-x509-ca-cert"), "{text}");
    assert!(
        resp.windows(pem.len())
            .any(|window| window == pem.as_slice())
    );
    let flow = hub
        .with_session(|session| session.get(1).cloned())
        .expect("flow");
    assert_eq!(flow.path, "/zniff-ca.crt");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn splits_connect_authority() {
    assert_eq!(
        split_host_port("example.com:443", 80).unwrap(),
        ("example.com".into(), 443)
    );
    assert_eq!(
        split_host_port("[::1]:8443", 443).unwrap(),
        ("::1".into(), 8443)
    );
}

#[test]
fn strip_ws_extension_drops_only_that_header() {
    let raw = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Extensions: permessage-deflate\r\nConnection: Upgrade\r\n\r\n";
    let text = String::from_utf8(strip_ws_extension(raw)).unwrap();
    assert!(
        !text
            .to_ascii_lowercase()
            .contains("sec-websocket-extensions")
    );
    assert!(text.contains("Upgrade: websocket"));
    assert!(text.contains("Connection: Upgrade"));
    assert!(text.ends_with("\r\n\r\n"));
}

#[tokio::test]
async fn head_local_routes_preserve_method_and_omit_wire_body() {
    let dir = std::env::temp_dir().join(format!("zniff-head-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    for path in ["/zniff".to_string(), "/zniff-ca.crt".to_string()] {
        let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
        let req = format!(
            "HEAD {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            proxy_addr.port()
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        timeout(Duration::from_secs(2), sock.read_to_end(&mut raw))
            .await
            .unwrap()
            .unwrap();
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("header terminator")
            + 4;
        let head = parse_head(&raw[..split]).unwrap();
        assert!(
            head.start.starts_with("HTTP/1.1 200 OK"),
            "unexpected status for {path}: {}",
            head.start
        );
        let declared_len = content_length(&head.headers).expect("Content-Length present");
        assert!(
            declared_len > 0,
            "Content-Length should reflect resource size for {path}"
        );
        assert!(
            raw[split..].is_empty(),
            "HEAD {path} must not write response body bytes on the wire (got {} bytes)",
            raw[split..].len()
        );
    }

    let flows = hub.with_session(|s| s.flows());
    assert_eq!(flows.len(), 2);
    assert_eq!(flows[0].method, "HEAD");
    assert_eq!(flows[0].path, "/zniff");
    assert!(flows[0].response_body.is_empty());
    assert_eq!(flows[1].method, "HEAD");
    assert_eq!(flows[1].path, "/zniff-ca.crt");
    assert!(flows[1].response_body.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pac_route_serves_dynamic_script_without_proxy_auth() {
    let dir = std::env::temp_dir().join(format!("zniff-pac-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_proxy_auth("admin:secret");
    hub.set_bypass("*.internal.vicanso.dev, direct.vicanso.dev");

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "GET /proxy.pac HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        proxy_addr.port()
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let resp = read_h1_message(&mut client).await;
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
    assert!(
        text.to_ascii_lowercase()
            .contains("content-type: application/x-ns-proxy-autoconfig"),
        "{text}"
    );
    assert!(text.contains("function FindProxyForURL"), "{text}");
    assert!(
        text.contains(&format!("PROXY 127.0.0.1:{}; DIRECT", proxy_addr.port())),
        "{text}"
    );
    assert!(
        text.contains("dnsDomainIs(h, \".internal.vicanso.dev\")"),
        "{text}"
    );
    assert!(text.contains("h === \"direct.vicanso.dev\""), "{text}");

    let mut head_client = TcpStream::connect(proxy_addr).await.unwrap();
    let head_req = format!(
        "HEAD /zniff.pac HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        proxy_addr.port()
    );
    head_client.write_all(head_req.as_bytes()).await.unwrap();
    let (head_bytes, rest) = read_header_block(&mut head_client).await.unwrap();
    let head_text = String::from_utf8_lossy(&head_bytes);
    assert!(head_text.starts_with("HTTP/1.1 200 OK"), "{head_text}");
    assert!(rest.is_empty());

    // /proxy.pac and /zniff.pac are untracked local routes
    assert_eq!(hub.with_session(|s| s.len()), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
