use super::*;

#[tokio::test]
async fn https_resolve_dials_custom_ip_preserving_sni_and_host() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-https-resolve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());

    let origin_ca_key = rcgen::KeyPair::generate().unwrap();
    let mut origin_ca_params = rcgen::CertificateParams::default();
    origin_ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let mut origin_name = rcgen::DistinguishedName::new();
    origin_name.push(rcgen::DnType::CommonName, "resolve-origin-ca");
    origin_ca_params.distinguished_name = origin_name;
    origin_ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    let origin_ca = origin_ca_params.self_signed(&origin_ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&origin_ca_params, &origin_ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["api.resolve.invalid".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    let server = origin_tls_config(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        vec![b"http/1.1".to_vec()],
    );
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let seen_sni = Arc::new(Mutex::new(None::<String>));
    let seen_req = Arc::new(Mutex::new(String::new()));
    let seen_sni_task = seen_sni.clone();
    let seen_req_task = seen_req.clone();
    tokio::spawn(async move {
        let (sock, _) = origin.accept().await.unwrap();
        let mut tls = acceptor.accept(sock).await.unwrap();
        *seen_sni_task.lock().unwrap() = tls.get_ref().1.server_name().map(str::to_string);
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if tls.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            req_buf.push(byte[0]);
        }
        *seen_req_task.lock().unwrap() = String::from_utf8_lossy(&req_buf).into_owned();
        tls.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nresolve-ok",
        )
        .await
        .unwrap();
        let _ = tls.shutdown().await;
    });

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_rules(&format!(
        "resolve api.resolve.invalid 127.0.0.1:{}",
        origin_addr.port()
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_one(proxy, hub.clone());

    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    tcp.write_all(
        b"CONNECT api.resolve.invalid:443 HTTP/1.1\r\nHost: api.resolve.invalid:443\r\n\r\n",
    )
    .await
    .unwrap();
    read_http_head(&mut tcp).await;
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let client_config = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let mut tls = timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_config)).connect(
            ServerName::try_from("api.resolve.invalid".to_string()).unwrap(),
            tcp,
        ),
    )
    .await
    .expect("客户端 TLS 超时")
    .expect("客户端 TLS");
    tls.write_all(b"GET /hello HTTP/1.1\r\nHost: api.resolve.invalid\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let resp = read_h1_message(&mut tls).await;
    let resp_text = String::from_utf8_lossy(&resp);
    assert!(resp_text.contains("resolve-ok"), "{resp_text}");
    assert_eq!(
        seen_sni.lock().unwrap().as_deref(),
        Some("api.resolve.invalid")
    );
    let req_text = seen_req.lock().unwrap().clone();
    assert!(
        req_text
            .to_ascii_lowercase()
            .contains("host: api.resolve.invalid"),
        "{req_text}"
    );

    let flow = hub.with_session(|s| s.get(1).cloned()).unwrap();
    assert_eq!(flow.host, "api.resolve.invalid");
    assert_eq!(flow.rule_hit, "resolve");
    assert_eq!(flow.conn_info.server_addr, origin_addr.to_string());
    let _ = std::fs::remove_dir_all(&dir);
}

async fn spawn_resolve_origin(
    seen: Arc<Mutex<String>>,
    reply: &'static str,
    keep_open: bool,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = origin.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut sock, _) = origin.accept().await.unwrap();
        let mut req_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            if sock.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            req_buf.push(byte[0]);
        }
        *seen.lock().unwrap() = String::from_utf8_lossy(&req_buf).into_owned();
        let conn_hdr = if keep_open {
            ""
        } else {
            "Connection: close\r\n"
        };
        let msg = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{conn_hdr}\r\n{reply}",
            reply.len()
        );
        sock.write_all(msg.as_bytes()).await.unwrap();
        if keep_open {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
    (addr, task)
}

#[tokio::test]
async fn http_resolve_switches_pooled_origin_and_bypasses_upstream() {
    let dir = std::env::temp_dir().join(format!("zniff-http-resolve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let hub = Arc::new(Hub::new(ca).unwrap());

    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let upstream_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let upstream_hits_task = upstream_hits.clone();
    let upstream_task = tokio::spawn(async move {
        while let Ok((_, _)) = upstream.accept().await {
            upstream_hits_task.fetch_add(1, Ordering::Relaxed);
        }
    });

    let seen1 = Arc::new(Mutex::new(String::new()));
    let (addr1, origin1_task) = spawn_resolve_origin(seen1.clone(), "origin1", true).await;
    let seen2 = Arc::new(Mutex::new(String::new()));
    let (addr2, _) = spawn_resolve_origin(seen2.clone(), "origin2", false).await;

    hub.set_upstream(&format!("http://upuser:uppass@{upstream_addr}"));
    hub.set_rules(&format!(
        "resolve app.resolve.invalid 127.0.0.1:{}",
        addr1.port()
    ));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut c1 = TcpStream::connect(proxy_addr).await.unwrap();
    c1.write_all(
        b"GET http://app.resolve.invalid/check HTTP/1.1\r\nHost: app.resolve.invalid\r\n\r\n",
    )
    .await
    .unwrap();
    let text1 = String::from_utf8_lossy(&read_h1_message(&mut c1).await).into_owned();
    assert!(text1.contains("origin1"), "{text1}");
    let req1 = seen1.lock().unwrap().clone();
    assert!(req1.starts_with("GET /check HTTP/1.1\r\n"), "{req1}");
    assert!(
        req1.to_ascii_lowercase()
            .contains("host: app.resolve.invalid"),
        "{req1}"
    );
    assert!(
        !req1.to_ascii_lowercase().contains("proxy-authorization:"),
        "{req1}"
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while hub.pool.lock().await.is_empty() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !hub.pool.lock().await.is_empty(),
        "first origin connection should park in pool"
    );

    hub.set_rules(&format!(
        "resolve app.resolve.invalid 127.0.0.1:{}",
        addr2.port()
    ));
    assert!(
        hub.pool.lock().await.is_empty(),
        "changing resolve rules must invalidate pool"
    );

    let text2 = send_proxy_http_raw(
        proxy_addr,
        b"GET http://app.resolve.invalid/check2 HTTP/1.1\r\nHost: app.resolve.invalid\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(text2.contains("origin2"), "{text2}");
    assert!(
        seen2
            .lock()
            .unwrap()
            .starts_with("GET /check2 HTTP/1.1\r\n")
    );
    assert_eq!(upstream_hits.load(Ordering::Relaxed), 0);

    let flow1 = hub.with_session(|s| s.get(1).cloned()).unwrap();
    let flow2 = hub.with_session(|s| s.get(2).cloned()).unwrap();
    assert_eq!(
        (flow1.rule_hit.as_str(), flow1.conn_info.server_addr.clone()),
        ("resolve", addr1.to_string())
    );
    assert_eq!(
        (flow2.rule_hit.as_str(), flow2.conn_info.server_addr.clone()),
        ("resolve", addr2.to_string())
    );

    upstream_task.abort();
    origin1_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

async fn assert_allow_hosts_strict_and_local_routes(
    proxy_addr: SocketAddr,
    origin_addr: SocketAddr,
    hub: &Hub,
    origin_hits: &std::sync::atomic::AtomicUsize,
) {
    hub.set_bypass("127.0.0.1");
    for req in [
        format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n"),
        format!(
            "GET http://{origin_addr}/blocked HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
        ),
    ] {
        let mut s = TcpStream::connect(proxy_addr).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let resp = read_h1_message(&mut s).await;
        assert!(
            String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 403 Forbidden"),
            "{}",
            String::from_utf8_lossy(&resp)
        );
    }
    assert_eq!(origin_hits.load(Ordering::Relaxed), 0);
    assert_eq!(hub.with_session(|s| s.len()), 0);
    let denied = hub.allow_denied_summary();
    assert_eq!(denied.total, 2);
    assert_eq!(denied.hosts, vec![("127.0.0.1".to_string(), 2)]);

    for route in ["/zniff-ca.crt", "/zniff", "/proxy.pac"] {
        let req =
            format!("GET {route} HTTP/1.1\r\nHost: {proxy_addr}\r\nConnection: close\r\n\r\n");
        let text = send_proxy_http_raw(proxy_addr, req.as_bytes()).await;
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{route}: {text}");
        if route == "/proxy.pac" {
            assert!(text.contains("return \"DIRECT\";\n}"), "{text}");
        }
    }
}

#[tokio::test]
async fn allow_hosts_enforces_connect_plain_http_map_remote_replay_and_exempts_local_routes() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-allow-hosts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let origin_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_clone = Arc::clone(&origin_hits);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            hits_clone.fetch_add(1, Ordering::Relaxed);
            let _ = read_header_block(&mut sock).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
        }
    });

    let hub = Arc::new(Hub::new(ca.clone()).unwrap());
    hub.configure_allow_hosts("", true, false);
    assert!(hub.allow_hosts_denies_all());

    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, Arc::clone(&hub));

    assert_allow_hosts_strict_and_local_routes(proxy_addr, origin_addr, &hub, &origin_hits).await;

    hub.configure_allow_hosts("127.0.0.1 allowed.vicanso.dev", true, false);
    assert!(!hub.allow_hosts_denies_all());
    let allowed_req = format!(
        "GET http://{origin_addr}/allowed HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let allowed_resp = send_proxy_http_raw(proxy_addr, allowed_req.as_bytes()).await;
    assert!(
        allowed_resp.starts_with("HTTP/1.1 200 OK"),
        "{allowed_resp}"
    );
    assert_eq!(origin_hits.load(Ordering::Relaxed), 1);

    hub.set_rules("map-remote 127.0.0.1/redirect http://blocked.vicanso.dev:9/target");
    let redir_req = format!(
        "GET http://{origin_addr}/redirect HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    let redir_resp = send_proxy_http_raw(proxy_addr, redir_req.as_bytes()).await;
    assert!(
        redir_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "{redir_resp}"
    );
    assert!(redir_resp.contains("blocked.vicanso.dev"), "{redir_resp}");
    assert_eq!(origin_hits.load(Ordering::Relaxed), 1);

    let replay_err = replay_once(
        Arc::clone(&hub),
        None,
        ReplayOverride {
            method: Some("GET".into()),
            url: Some("http://blocked.vicanso.dev/replay".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(
        replay_err.to_string().contains("blocked.vicanso.dev"),
        "{replay_err:#}"
    );
    let denied_after = hub.allow_denied_summary();
    assert_eq!(denied_after.total, 4);
    assert_eq!(
        denied_after.hosts,
        vec![
            ("127.0.0.1".to_string(), 2),
            ("blocked.vicanso.dev".to_string(), 2)
        ]
    );
    hub.reset_allow_denied();
    assert_eq!(hub.allow_denied_summary().total, 0);
    assert!(hub.allow_denied_summary().hosts.is_empty());

    hub.configure_allow_hosts("allowed.vicanso.dev", true, true);
    assert!(hub.allow_hosts_locked());
    assert!(hub.set_allow_hosts("*").is_err());
    assert_eq!(hub.allow_hosts_text(), "allowed.vicanso.dev");
    let _ = std::fs::remove_dir_all(&dir);
}
