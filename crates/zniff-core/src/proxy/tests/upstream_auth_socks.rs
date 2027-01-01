use super::*;

#[tokio::test]
async fn upstream_proxy_receives_absolute_form() {
    let dir = std::env::temp_dir().join(format!("zniff-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = upstream.accept().await.unwrap();
        let mut buf = vec![0u8; 2048];
        let n = timeout(Duration::from_secs(5), sock.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8_lossy(&buf[..n]);
        assert!(text.starts_with("GET http://example.test/hi "), "{text}");
        let body = b"via-upstream";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.write_all(body).await.unwrap();
    });
    hub.set_upstream(&format!("127.0.0.1:{}", upstream_addr.port()));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let hub_serve = hub.clone();
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub_serve).await;
    });
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let req =
        "GET http://example.test/hi HTTP/1.1\r\nHost: example.test\r\nConnection: close\r\n\r\n";
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&resp).contains("via-upstream"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn switching_upstream_invalidates_pools_and_https_h1_preserves_header_case() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-pool-inval-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);

    // Part A: H2 origin + dynamic upstream CONNECT proxy
    let h2_server = origin_tls_config(&origin_ca, &origin_leaf, &leaf_key, vec![b"h2".to_vec()]);
    let (h2_origin_addr, _origin_accepts) = spawn_h2_origin(h2_server).await;

    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let upstream_hits = Arc::new(AtomicU64::new(0));
    let upstream_hits_bg = upstream_hits.clone();
    tokio::spawn(async move {
        while let Ok((mut client_sock, _)) = upstream.accept().await {
            upstream_hits_bg.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let (head_bytes, _) = read_header_block(&mut client_sock).await.unwrap();
                let head = parse_head(&head_bytes).unwrap();
                let target = head.start.split_whitespace().nth(1).unwrap();
                let mut out = TcpStream::connect(target).await.unwrap();
                client_sock
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client_sock, &mut out).await;
            });
        }
    });

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sender = h2_client(&ca, proxy_addr, h2_origin_addr).await;
    let (st1, _) = h2_send(&mut sender, "/direct").await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(upstream_hits.load(Ordering::SeqCst), 0);

    // Dynamically switch upstream proxy while `sender` (`H2Lane`) and `h2_pool` are live!
    hub.set_upstream(&upstream_addr.to_string());
    let (st2, _) = h2_send(&mut sender, "/via-upstream").await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(
        upstream_hits.load(Ordering::SeqCst),
        1,
        "live H2 lane must redial through the new upstream proxy immediately"
    );
    hub.set_upstream("");

    // Part B: HTTPS HTTP/1.1 preserves non-Title-Case response headers (e.g. ETag, x-custom-ID)
    let h1_server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let h1_acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(h1_server));
    let h1_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h1_origin_addr = h1_origin.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = h1_origin.accept().await.unwrap();
        let mut tls = h1_acceptor.accept(sock).await.unwrap();
        let _ = read_header_block(&mut tls).await.unwrap();
        tls.write_all(
                b"HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nx-custom-ID: 42\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi",
            )
            .await
            .unwrap();
        let _ = tls.shutdown().await;
    });

    let mut tls_client =
        connect_mitm(proxy_addr, h1_origin_addr, &ca, vec![b"http/1.1".to_vec()]).await;
    tls_client
        .write_all(b"GET /case HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let (raw_head, _) = read_header_block(&mut tls_client).await.unwrap();
    let head_str = String::from_utf8_lossy(&raw_head);
    assert!(head_str.contains("ETag: \"v1\"\r\n"), "{head_str}");
    assert!(head_str.contains("x-custom-ID: 42\r\n"), "{head_str}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_upstream_supports_optional_scheme_and_basic_auth() {
    assert_eq!(
        parse_upstream("127.0.0.1:7890"),
        Some(Upstream {
            kind: UpstreamKind::Http,
            host: "127.0.0.1".into(),
            port: 7890,
            auth_header: None,
            socks5_auth: None,
            ntlm_creds: None,
        })
    );
    let expected_auth = format!(
        "Basic {}",
        crate::session::base64_encode(b"alice:p@ss:word")
    );
    assert_eq!(
        parse_upstream("http://alice:p%40ss:word@127.0.0.1:7890/"),
        Some(Upstream {
            kind: UpstreamKind::Http,
            host: "127.0.0.1".into(),
            port: 7890,
            auth_header: Some(expected_auth.clone()),
            socks5_auth: None,
            ntlm_creds: Some(NtlmCredentials::parse("alice", "p@ss:word")),
        })
    );
    assert_eq!(
        parse_upstream("alice:p@ss:word@[::1]:7890"),
        Some(Upstream {
            kind: UpstreamKind::Http,
            host: "::1".into(),
            port: 7890,
            auth_header: Some(expected_auth),
            socks5_auth: None,
            ntlm_creds: Some(NtlmCredentials::parse("alice", "p@ss:word")),
        })
    );
    assert_eq!(
        parse_upstream("socks5://127.0.0.1"),
        Some(Upstream {
            kind: UpstreamKind::Socks5 { remote_dns: false },
            host: "127.0.0.1".into(),
            port: 1080,
            auth_header: None,
            socks5_auth: None,
            ntlm_creds: None,
        })
    );
    assert_eq!(
        parse_upstream("socks5h://suser:s%40pass@127.0.0.1:1088"),
        Some(Upstream {
            kind: UpstreamKind::Socks5 { remote_dns: true },
            host: "127.0.0.1".into(),
            port: 1088,
            auth_header: None,
            socks5_auth: Some(("suser".into(), "s@pass".into())),
            ntlm_creds: None,
        })
    );
    assert!(matches!(
        parse_upstream("https://huser:h%40pass@proxy.vicanso.dev:8443"),
        Some(Upstream {
            kind: UpstreamKind::Https,
            ref host,
            port: 8443,
            auth_header: Some(_),
            socks5_auth: None,
            ntlm_creds: Some(_),
        }) if host == "proxy.vicanso.dev"
    ));
    assert!(matches!(
        parse_upstream("https://proxy.vicanso.dev"),
        Some(Upstream {
            kind: UpstreamKind::Https,
            ref host,
            port: 443,
            auth_header: None,
            socks5_auth: None,
            ntlm_creds: None,
        }) if host == "proxy.vicanso.dev"
    ));
    assert_eq!(
        parse_upstream(r"ntlm://CORP\alice:p%40ss@proxy.vicanso.dev:8080"),
        Some(Upstream {
            kind: UpstreamKind::Ntlm,
            host: "proxy.vicanso.dev".into(),
            port: 8080,
            auth_header: None,
            socks5_auth: None,
            ntlm_creds: Some(NtlmCredentials::parse(r"CORP\alice", "p@ss")),
        })
    );
    assert_eq!(
        parse_upstream("ntlm://alice@corp.vicanso.dev:secret@proxy.vicanso.dev"),
        Some(Upstream {
            kind: UpstreamKind::Ntlm,
            host: "proxy.vicanso.dev".into(),
            port: 8080,
            auth_header: None,
            socks5_auth: None,
            ntlm_creds: Some(NtlmCredentials::parse("alice@corp.vicanso.dev", "secret")),
        })
    );
    assert_eq!(parse_upstream("ftp://127.0.0.1:21"), None);
    assert_eq!(parse_upstream(""), None);
}

async fn spawn_proxy_auth_origins(
    tls_server: rustls::ServerConfig,
) -> (SocketAddr, Arc<Mutex<Vec<String>>>, SocketAddr) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen_headers.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let Ok((head_bytes, _)) = read_header_block(&mut sock).await else {
                break;
            };
            seen_clone
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head_bytes).into_owned());
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
        }
    });

    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_server));
    let tls_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_origin_addr = tls_origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((sock, _)) = tls_origin.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(sock).await {
                    let _ = read_header_block(&mut tls).await;
                    let _ = tls
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\ntls-ok",
                        )
                        .await;
                }
            });
        }
    });

    (origin_addr, seen_headers, tls_origin_addr)
}

async fn assert_authed_https_connect_via_proxy(
    proxy_addr: SocketAddr,
    ca: &Ca,
    tls_origin_addr: SocketAddr,
    valid_client: &str,
) {
    let mut s = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req = format!(
        "CONNECT {tls_origin_addr} HTTP/1.1\r\nHost: {tls_origin_addr}\r\nProxy-Authorization: Basic {valid_client}\r\n\r\n"
    );
    s.write_all(connect_req.as_bytes()).await.unwrap();
    let (head, rest) = read_header_block(&mut s).await.unwrap();
    let text = String::from_utf8_lossy(&head);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(rest.is_empty());

    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let mut tls = connector
        .connect(server_name("127.0.0.1").unwrap(), s)
        .await
        .unwrap();
    let inner_req =
        format!("GET /secure HTTP/1.1\r\nHost: {tls_origin_addr}\r\nConnection: close\r\n\r\n");
    tls.write_all(inner_req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    tls.read_to_end(&mut resp).await.unwrap();
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.starts_with("HTTP/1.1 200"), "{resp_text}");
    assert!(resp_text.ends_with("\r\n\r\ntls-ok"), "{resp_text}");
}

#[tokio::test]
async fn proxy_auth_enforces_407_exempts_local_routes_and_chains_authenticated_upstream() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-proxy-auth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert();
    let tls_server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let (origin_addr, seen_headers, tls_origin_addr) = spawn_proxy_auth_origins(tls_server).await;

    let mut upstream_hub = Hub::new(ca.clone()).unwrap();
    upstream_hub.add_trust_anchor(origin_ca.der().clone());
    upstream_hub.set_proxy_auth("upuser:up@pass");
    let upstream_capture =
        Capture::spawn(Arc::new(upstream_hub), "127.0.0.1:0".parse().unwrap()).unwrap();
    let upstream_addr = upstream_capture.addr;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_proxy_auth("client:s3cr3t");
    hub.set_upstream(&format!("http://upuser:up%40pass@{upstream_addr}"));
    let hub = Arc::new(hub);
    let capture = Capture::spawn(hub.clone(), "127.0.0.1:0".parse().unwrap()).unwrap();
    let proxy_addr = capture.addr;

    let req1 = format!(
        "GET http://{origin_addr}/denied HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let resp1 = send_proxy_http_raw(proxy_addr, req1.as_bytes()).await;
    assert!(resp1.starts_with("HTTP/1.1 407"), "{resp1}");
    assert!(
        resp1
            .to_ascii_lowercase()
            .contains("proxy-authenticate: basic realm=\"zniff\""),
        "{resp1}"
    );

    let wrong = crate::session::base64_encode(b"client:wrong");
    let req2 = format!(
        "CONNECT {tls_origin_addr} HTTP/1.1\r\nHost: {tls_origin_addr}\r\nProxy-Authorization: Basic {wrong}\r\n\r\n"
    );
    let resp2 = send_proxy_http_raw(proxy_addr, req2.as_bytes()).await;
    assert!(resp2.starts_with("HTTP/1.1 407"), "{resp2}");
    assert_eq!(hub.with_session(|s| s.len()), 0);

    for route in ["/zniff-ca.crt", "/zniff"] {
        let req =
            format!("GET {route} HTTP/1.1\r\nHost: {proxy_addr}\r\nConnection: close\r\n\r\n");
        let text = send_proxy_http_raw(proxy_addr, req.as_bytes()).await;
        assert!(text.starts_with("HTTP/1.1 200"), "{route} -> {text}");
    }

    let valid_client = crate::session::base64_encode(b"client:s3cr3t");
    let req4 = format!(
        "GET http://{origin_addr}/authed HTTP/1.1\r\nHost: {origin_addr}\r\nProxy-Authorization: Basic {valid_client}\r\nConnection: close\r\n\r\n"
    );
    let text4 = send_proxy_http_raw(proxy_addr, req4.as_bytes()).await;
    assert!(text4.starts_with("HTTP/1.1 200"), "{text4}");
    assert!(text4.ends_with("\r\n\r\nok"), "{text4}");
    let origin_req_head = seen_headers.lock().unwrap()[0].to_ascii_lowercase();
    assert!(
        !origin_req_head.contains("proxy-authorization"),
        "{origin_req_head}"
    );
    let recorded = hub.with_session(|s| s.get(1).cloned()).unwrap();
    assert!(
        recorded
            .request_headers
            .iter()
            .all(|(k, _)| !k.eq_ignore_ascii_case("proxy-authorization"))
    );

    let replayed_id = replay_once(hub.clone(), Some(recorded), ReplayOverride::default())
        .await
        .unwrap();
    assert_eq!(
        hub.with_session(|s| s.get(replayed_id).cloned())
            .unwrap()
            .status,
        Some(200)
    );

    assert_authed_https_connect_via_proxy(proxy_addr, &ca, tls_origin_addr, &valid_client).await;

    capture.stop();
    upstream_capture.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

type SocksConnectRecord = (u8, String, u16, bool);

async fn spawn_socks5_test_origins(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<String>>>,
    SocketAddr,
    Vec<tokio::task::JoinHandle<()>>,
) {
    let plain_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let plain_addr = plain_origin.local_addr().unwrap();
    let seen_plain: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_plain_bg = Arc::clone(&seen_plain);
    let plain_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = plain_origin.accept().await {
            let seen_plain_bg = Arc::clone(&seen_plain_bg);
            tokio::spawn(async move {
                let raw = read_h1_message(&mut sock).await;
                seen_plain_bg
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&raw).into_owned());
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\nhttp-via-socks5",
                    )
                    .await;
            });
        }
    });

    let tls_cfg = origin_tls_config(origin_ca, origin_leaf, leaf_key, vec![b"http/1.1".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let tls_origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_addr = tls_origin.local_addr().unwrap();
    let tls_task = tokio::spawn(async move {
        while let Ok((sock, _)) = tls_origin.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(sock).await {
                    let _ = read_header_block(&mut tls).await;
                    let _ = tls
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 16\r\nConnection: close\r\n\r\ntls-via-socks5h!",
                        )
                        .await;
                }
            });
        }
    });

    (plain_addr, seen_plain, tls_addr, vec![plain_task, tls_task])
}

async fn handle_mock_socks5_conn(
    mut client: TcpStream,
    expected_auth: Option<(String, String)>,
    seen_connects: Arc<Mutex<Vec<SocksConnectRecord>>>,
    tls_addr: SocketAddr,
) {
    let mut hdr = [0_u8; 2];
    if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 0x05 {
        return;
    }
    let mut methods = vec![0_u8; hdr[1] as usize];
    if client.read_exact(&mut methods).await.is_err() {
        return;
    }
    let used_auth = if let Some((exp_u, exp_p)) = expected_auth {
        if !methods.contains(&0x02) {
            let _ = client.write_all(&[0x05, 0xFF]).await;
            return;
        }
        let _ = client.write_all(&[0x05, 0x02]).await;
        let mut u_hdr = [0_u8; 2];
        if client.read_exact(&mut u_hdr).await.is_err() {
            return;
        }
        let mut user = vec![0_u8; u_hdr[1] as usize];
        let _ = client.read_exact(&mut user).await;
        let mut plen = [0_u8; 1];
        let _ = client.read_exact(&mut plen).await;
        let mut pass = vec![0_u8; plen[0] as usize];
        let _ = client.read_exact(&mut pass).await;
        if user != exp_u.as_bytes() || pass != exp_p.as_bytes() {
            let _ = client.write_all(&[0x01, 0x01]).await;
            return;
        }
        let _ = client.write_all(&[0x01, 0x00]).await;
        true
    } else {
        let _ = client.write_all(&[0x05, 0x00]).await;
        false
    };

    let mut req = [0_u8; 4];
    if client.read_exact(&mut req).await.is_err() || req[1] != 0x01 {
        return;
    }
    let atyp = req[3];
    let dest = match atyp {
        0x01 => {
            let mut ip = [0_u8; 4];
            let _ = client.read_exact(&mut ip).await;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            let mut len = [0_u8; 1];
            let _ = client.read_exact(&mut len).await;
            let mut domain = vec![0_u8; len[0] as usize];
            let _ = client.read_exact(&mut domain).await;
            String::from_utf8_lossy(&domain).into_owned()
        }
        _ => return,
    };
    let mut port_be = [0_u8; 2];
    if client.read_exact(&mut port_be).await.is_err() {
        return;
    }
    let dest_port = u16::from_be_bytes(port_be);
    seen_connects
        .lock()
        .unwrap()
        .push((atyp, dest.clone(), dest_port, used_auth));

    let forward_addr = if atyp == 0x03 && dest == "api.vicanso.dev" {
        tls_addr
    } else {
        SocketAddr::new(dest.parse().unwrap(), dest_port)
    };
    let Ok(mut upstream) = TcpStream::connect(forward_addr).await else {
        let _ = client
            .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await;
        return;
    };
    let _ = client
        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
        .await;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

#[tokio::test]
async fn socks5_and_socks5h_upstream_plain_http_https_and_auth() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-socks5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["api.vicanso.dev"]);
    let (plain_addr, seen_plain, tls_addr, mut tasks) =
        spawn_socks5_test_origins(&origin_ca, &origin_leaf, &leaf_key).await;

    let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks_addr = socks_listener.local_addr().unwrap();
    let expected_auth: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let seen_connects: Arc<Mutex<Vec<SocksConnectRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let expected_bg = Arc::clone(&expected_auth);
    let connects_bg = Arc::clone(&seen_connects);
    tasks.push(tokio::spawn(async move {
        while let Ok((client, _)) = socks_listener.accept().await {
            let auth = expected_bg.lock().unwrap().clone();
            let connects = Arc::clone(&connects_bg);
            tokio::spawn(handle_mock_socks5_conn(client, auth, connects, tls_addr));
        }
    }));

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    hub.set_upstream(&format!("socks5://{socks_addr}"));
    let req1 = format!(
        "GET http://127.0.0.1:{}/plain HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        plain_addr.port(),
        plain_addr.port()
    );
    let resp1_text = send_proxy_http_raw(proxy_addr, req1.as_bytes()).await;
    assert!(resp1_text.contains("http-via-socks5"), "{resp1_text}");
    let plain_req = seen_plain.lock().unwrap()[0].clone();
    assert!(
        plain_req.starts_with("GET /plain HTTP/1.1\r\n"),
        "{plain_req}"
    );
    assert!(
        !plain_req
            .to_ascii_lowercase()
            .contains("proxy-authorization"),
        "{plain_req}"
    );
    assert_eq!(seen_connects.lock().unwrap()[0].0, 0x01);

    *expected_auth.lock().unwrap() = Some(("suser".into(), "s@pass".into()));
    hub.set_upstream(&format!("socks5h://suser:s%40pass@{socks_addr}"));
    let resp2_text = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "api.vicanso.dev",
        b"GET /tls HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp2_text.contains("tls-via-socks5h!"), "{resp2_text}");
    let last_conn = seen_connects.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last_conn, (0x03, "api.vicanso.dev".into(), 443, true));

    hub.set_upstream(&format!("socks5://suser:wrong@{socks_addr}"));
    let resp3 = send_proxy_http_raw(proxy_addr, req1.as_bytes()).await;
    assert!(
        resp3.is_empty(),
        "expected closed socket on SOCKS5 auth error"
    );
    let err3 = hub
        .with_session(|s| s.get(3).and_then(|f| f.error.clone()))
        .expect("expected failed flow error recorded");
    assert!(err3.contains("SOCKS5"), "{err3}");

    for task in tasks {
        task.abort();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
