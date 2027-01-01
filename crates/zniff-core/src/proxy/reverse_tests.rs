use super::*;
use std::sync::atomic::AtomicUsize;

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let n = TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "zniff-reverse-test-{tag}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

async fn read_http_exchange(addr: SocketAddr, req: &str) -> String {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    timeout(Duration::from_secs(5), sock.read_to_end(&mut buf))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn reverse_http_routes_root_and_zniff_without_hijack_and_sets_forwarded_headers() {
    let dir = temp_dir("http");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = upstream.local_addr().unwrap();
    let captured_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
    let rec = Arc::clone(&captured_reqs);
    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut s, _) = upstream.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            rec.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).into_owned());
            let body = "origin-root-ok";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: keep-alive\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
        }
    });

    hub.set_reverse_routes(&format!("vicanso.dev -> http://{up_addr}"));
    let rev = ReverseCapture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();

    let r1 = read_http_exchange(
        rev.addr,
        "GET / HTTP/1.1\r\nHost: vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(r1.starts_with("HTTP/1.1 200 OK\r\n"), "{r1}");
    assert!(r1.contains("\r\nConnection: close\r\n"), "{r1}");
    assert!(r1.ends_with("origin-root-ok"), "{r1}");

    let r2 = read_http_exchange(
        rev.addr,
        "GET /zniff HTTP/1.1\r\nHost: vicanso.dev\r\nX-Forwarded-Proto: https\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n",
    )
    .await;
    assert!(r2.ends_with("origin-root-ok"), "{r2}");
    assert!(
        r2.to_ascii_lowercase().contains("connection: close"),
        "{r2}"
    );

    let seen = captured_reqs.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].starts_with("GET / HTTP/1.1\r\n"), "{}", seen[0]);
    assert!(
        seen[0].contains(&format!("Host: {up_addr}\r\n")),
        "{}",
        seen[0]
    );
    assert!(
        seen[0].contains("X-Forwarded-Proto: http\r\n"),
        "{}",
        seen[0]
    );
    assert!(
        seen[0].contains("X-Forwarded-For: 127.0.0.1\r\n"),
        "{}",
        seen[0]
    );

    assert!(
        seen[1].starts_with("GET /zniff HTTP/1.1\r\n"),
        "{}",
        seen[1]
    );
    assert!(
        seen[1]
            .to_ascii_lowercase()
            .contains("x-forwarded-proto: https"),
        "{}",
        seen[1]
    );
    assert!(
        seen[1].contains("X-Forwarded-For: 203.0.113.9, 127.0.0.1\r\n"),
        "{}",
        seen[1]
    );

    let flow_count = hub.with_session(|s| s.len());
    assert_eq!(flow_count, 2);

    rev.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reverse_preserve_host_https_and_wss_with_rules_pipeline() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = temp_dir("https");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let mut hub = Hub::new(ca).unwrap();

    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let origin_ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    let mut server_cfg = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        for idx in 0..2 {
            let (sock, _) = origin.accept().await.unwrap();
            let mut tls = acceptor.accept(sock).await.unwrap();
            let (_, srv_conn) = tls.get_ref();
            assert_eq!(srv_conn.server_name(), Some("api.vicanso.dev"));
            let mut buf = vec![0u8; 4096];
            let n = tls.read(&mut buf).await.unwrap();
            let req_str = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req_str.contains("Host: api.vicanso.dev\r\n"), "{req_str}");
            if idx == 0 {
                let body = "upstream-payload";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: keep-alive\r\n\r\n{body}",
                    body.len()
                );
                tls.write_all(resp.as_bytes()).await.unwrap();
            } else {
                tls.write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
                )
                .await
                .unwrap();
                tls.write_all(&[0x81, 0x03, b'w', b's', b'!'])
                    .await
                    .unwrap();
            }
        }
    });

    hub.set_reverse_routes(&format!(
        "api.vicanso.dev -> https://127.0.0.1:{origin_port} preserve-host"
    ));
    hub.set_rules(
        "header api.vicanso.dev res set x-zniff-reverse ok\nreplace api.vicanso.dev res upstream -> rewritten",
    );
    let rev = ReverseCapture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();

    let r1 = read_http_exchange(
        rev.addr,
        "GET /v1/me HTTP/1.1\r\nHost: api.vicanso.dev\r\n\r\n",
    )
    .await;
    assert!(r1.starts_with("HTTP/1.1 200 OK\r\n"), "{r1}");
    assert!(r1.contains("x-zniff-reverse: ok\r\n"), "{r1}");
    assert!(r1.contains("Connection: close\r\n"), "{r1}");
    assert!(r1.ends_with("rewritten-payload"), "{r1}");

    // Second request: WebSocket Upgrade -> HTTPS upstream 101 + frame capture.
    let mut ws = TcpStream::connect(rev.addr).await.unwrap();
    ws.write_all(
        b"GET /ws HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    )
    .await
    .unwrap();
    let mut head_buf = Vec::new();
    let mut byte = [0u8; 1];
    while !head_buf.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), ws.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        head_buf.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&head_buf).contains("101"));
    let mut frame = [0u8; 5];
    timeout(Duration::from_secs(5), ws.read_exact(&mut frame))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&frame, &[0x81, 0x03, b'w', b's', b'!']);

    hub.with_session(|s| {
        let f1 = s.get(1).expect("https reverse flow");
        assert_eq!(f1.host, "api.vicanso.dev");
        assert_eq!(f1.url, "https://api.vicanso.dev/v1/me");
        let f2 = s.get(2).expect("wss reverse flow");
        assert_eq!(f2.protocol, Protocol::WebSocket);
        assert_eq!(f2.messages.len(), 1);
        assert_eq!(f2.messages[0].text, "ws!");
    });

    rev.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reverse_guardrails_and_map_remote_clears_dial_override() {
    let dir = temp_dir("guards");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);

    let mapped_up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mapped_addr = mapped_up.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut s, _) = mapped_up.accept().await.unwrap();
        let mut buf = vec![0u8; 2048];
        let _ = s.read(&mut buf).await.unwrap();
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nmapped-ok")
            .await
            .unwrap();
    });

    hub.set_reverse_routes(&format!(
        "api.vicanso.dev -> http://127.0.0.1:{dead_port} preserve-host"
    ));
    let rev = ReverseCapture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();

    // 1. Unmatched host -> 502 Bad Gateway.
    let r_unmatched = read_http_exchange(
        rev.addr,
        "GET / HTTP/1.1\r\nHost: unknown.vicanso.dev\r\n\r\n",
    )
    .await;
    assert!(
        r_unmatched.starts_with("HTTP/1.1 502 Bad Gateway\r\n"),
        "{r_unmatched}"
    );

    // 2. CONNECT rejected -> 405 Method Not Allowed.
    let r_connect = read_http_exchange(
        rev.addr,
        "CONNECT api.vicanso.dev:443 HTTP/1.1\r\nHost: api.vicanso.dev:443\r\n\r\n",
    )
    .await;
    assert!(
        r_connect.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
        "{r_connect}"
    );

    // 3. allow_hosts blocks disallowed dial host -> 403 Forbidden.
    hub.configure_allow_hosts("only.vicanso.dev", true, false);
    let r_forbidden =
        read_http_exchange(rev.addr, "GET / HTTP/1.1\r\nHost: api.vicanso.dev\r\n\r\n").await;
    assert!(
        r_forbidden.starts_with("HTTP/1.1 403 Forbidden\r\n"),
        "{r_forbidden}"
    );
    assert_eq!(hub.allow_denied_summary().total, 1);

    // 4. Re-allow 127.0.0.1 and verify map-remote clears dial_override (dead_port -> mapped_addr).
    hub.configure_allow_hosts("", false, false);
    hub.set_rules(&format!("map-remote api.vicanso.dev http://{mapped_addr}"));
    let r_mapped = read_http_exchange(
        rev.addr,
        "GET /hello HTTP/1.1\r\nHost: api.vicanso.dev\r\n\r\n",
    )
    .await;
    assert!(r_mapped.ends_with("mapped-ok"), "{r_mapped}");

    rev.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reverse_https_legacy_tls12_cbc_only_upstream_succeeds_and_caches_fallback() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = temp_dir("legacy-cbc");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let mut hub = Hub::new(ca).unwrap();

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

    let cbc_suite = super::legacy_tls::TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256;
    let mut server_cfg = rustls::ServerConfig::builder_with_provider(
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
    server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_bg = Arc::clone(&accepts);
    let large_body = "Z".repeat(36 * 1024);
    let large_clone = large_body.clone();
    tokio::spawn(async move {
        let mut served = 0usize;
        while served < 2 {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            accepts_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let Ok(mut tls) = acceptor.accept(sock).await else {
                continue;
            };
            assert_eq!(tls.get_ref().1.negotiated_cipher_suite(), Some(cbc_suite));
            let mut buf = vec![0u8; 4096];
            let n = tls.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.starts_with("GET /large ") {
                large_clone.as_str()
            } else {
                "legacy-cbc-ok"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tls.write_all(resp.as_bytes()).await.unwrap();
            served += 1;
        }
    });

    hub.set_reverse_routes(&format!("* -> https://127.0.0.1:{origin_port}"));
    let rev = ReverseCapture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();

    let r1 = read_http_exchange(rev.addr, "GET /first HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(r1.starts_with("HTTP/1.1 200 OK\r\n"), "{r1}");
    assert!(r1.ends_with("legacy-cbc-ok"), "{r1}");
    assert!(hub.is_legacy_tls_host("127.0.0.1", origin_port));

    let r2 = read_http_exchange(rev.addr, "GET /large HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(r2.starts_with("HTTP/1.1 200 OK\r\n"), "{r2}");
    assert!(r2.ends_with(&large_body), "len={}", r2.len());

    // Req 1 = 1 failed AEAD probe + 1 successful CBC retry; Req 2 = 1 cached CBC attempt.
    assert_eq!(accepts.load(std::sync::atomic::Ordering::SeqCst), 3);

    hub.with_session(|s| {
        for id in [1, 2] {
            let flow = s.get(id).expect("recorded reverse cbc flow");
            assert_eq!(flow.status, Some(200));
            assert_eq!(flow.conn_info.tls_version, "TLS 1.2");
            assert!(flow.error.is_none(), "{:?}", flow.error);
        }
    });

    rev.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reverse_https_tls_failure_returns_502_with_diagnostic_guess() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = temp_dir("reverse-tls-502");
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let origin_cert = leaf_params.self_signed(&leaf_key).unwrap();
    let server_cfg = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    tokio::spawn(async move {
        if let Ok((sock, _)) = origin.accept().await {
            let _ = acceptor.accept(sock).await;
        }
    });

    hub.set_reverse_routes(&format!("* -> https://127.0.0.1:{origin_port}"));
    let rev = ReverseCapture::spawn(Arc::clone(&hub), "127.0.0.1:0".parse().unwrap()).unwrap();
    let resp = read_http_exchange(rev.addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
    assert!(resp.starts_with("HTTP/1.1 502 Bad Gateway\r\n"), "{resp}");
    assert!(resp.contains("源站 TLS。猜测："), "{resp}");
    assert!(resp.contains("根证书"), "{resp}");

    rev.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
