use super::*;
use crate::proxy::ReplayOverride;
use crate::proxy::replay::replay_once;
use std::sync::atomic::AtomicUsize;

fn uri_path(target: &str) -> &str {
    if let Some((_, rest)) = target.split_once("://") {
        rest.find('/').map_or("/", |idx| &rest[idx..])
    } else {
        target
    }
}

async fn spawn_tagged_plain_origin(
    tag: &'static str,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    let task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                if let Ok(n) = sock.read(&mut buf).await
                    && n > 0
                {
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let target = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let path = uri_path(target);
                    let body = format!("{tag}:{path}");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });
        }
    });
    (addr, hits, task)
}

async fn spawn_tagged_tls_origin(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let server = origin_tls_config(origin_ca, origin_leaf, leaf_key, vec![b"http/1.1".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(sock).await else {
                    return;
                };
                while let Ok((head_bytes, rest)) = read_header_block(&mut tls).await {
                    let head = parse_head(&head_bytes).unwrap();
                    let target = head.start.split_whitespace().nth(1).unwrap_or("/");
                    let path = uri_path(target);
                    if let Some(len) = content_length(&head.headers) {
                        let missing = len.saturating_sub(rest.len());
                        if missing > 0 {
                            let _ = read_exact(&mut tls, missing).await;
                        }
                    }
                    let body = format!("tls-ok:{path}");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if tls.write_all(resp.as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = tls.flush().await;
                }
            });
        }
    });
    (addr, task)
}

async fn serve_mock_http_proxy_stream<S>(
    mut client: S,
    expected_auth: Option<String>,
    plain_origin: SocketAddr,
    tls_origin: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Ok((head_bytes, rest)) = read_header_block(&mut client).await else {
        return;
    };
    let head = parse_head(&head_bytes).unwrap();
    if let Some(exp) = expected_auth.as_deref() {
        let ok = head
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("proxy-authorization") && v == exp);
        if !ok {
            let _ = client
                .write_all(b"HTTP/1.1 407 Proxy Auth Required\r\nContent-Length: 0\r\n\r\n")
                .await;
            return;
        }
    }
    seen.lock().unwrap().push(head.start.clone());
    if head.start.starts_with("CONNECT ") {
        let Ok(mut out) = TcpStream::connect(tls_origin).await else {
            return;
        };
        if client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut out).await;
    } else {
        let Ok(mut out) = TcpStream::connect(plain_origin).await else {
            return;
        };
        let mut forwarded = head_bytes;
        forwarded.extend_from_slice(&rest);
        if out.write_all(&forwarded).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut out).await;
    }
}

async fn spawn_mock_http_proxy(
    expected_auth: Option<String>,
    plain_origin: SocketAddr,
    tls_origin: SocketAddr,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen);
    let task = tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let auth = expected_auth.clone();
            let seen = Arc::clone(&seen_bg);
            tokio::spawn(serve_mock_http_proxy_stream(
                sock,
                auth,
                plain_origin,
                tls_origin,
                seen,
            ));
        }
    });
    (addr, seen, task)
}

async fn spawn_mock_https_proxy(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
    plain_origin: SocketAddr,
    tls_origin: SocketAddr,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
) {
    let server = origin_tls_config(origin_ca, origin_leaf, leaf_key, vec![b"http/1.1".to_vec()]);
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen);
    let task = tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let seen = Arc::clone(&seen_bg);
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(sock).await else {
                    return;
                };
                serve_mock_http_proxy_stream(tls, None, plain_origin, tls_origin, seen).await;
            });
        }
    });
    (addr, seen, task)
}

async fn spawn_mock_socks5_domain_proxy(
    user: &str,
    pass: &str,
    tls_origin: SocketAddr,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<(u8, String, u16, bool)>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen);
    let auth = (user.to_string(), pass.to_string());
    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let auth = auth.clone();
            let seen = Arc::clone(&seen_bg);
            tokio::spawn(async move {
                let mut hdr = [0_u8; 2];
                if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 0x05 {
                    return;
                }
                let mut methods = vec![0_u8; hdr[1] as usize];
                if client.read_exact(&mut methods).await.is_err() || !methods.contains(&0x02) {
                    return;
                }
                let _ = client.write_all(&[0x05, 0x02]).await;
                let mut u_hdr = [0_u8; 2];
                if client.read_exact(&mut u_hdr).await.is_err() {
                    return;
                }
                let mut uname = vec![0_u8; u_hdr[1] as usize];
                let _ = client.read_exact(&mut uname).await;
                let mut plen = [0_u8; 1];
                let _ = client.read_exact(&mut plen).await;
                let mut pwd = vec![0_u8; plen[0] as usize];
                let _ = client.read_exact(&mut pwd).await;
                if uname != auth.0.as_bytes() || pwd != auth.1.as_bytes() {
                    let _ = client.write_all(&[0x01, 0x01]).await;
                    return;
                }
                let _ = client.write_all(&[0x01, 0x00]).await;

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
                        let mut dom = vec![0_u8; len[0] as usize];
                        let _ = client.read_exact(&mut dom).await;
                        String::from_utf8_lossy(&dom).into_owned()
                    }
                    _ => return,
                };
                let mut port_be = [0_u8; 2];
                let _ = client.read_exact(&mut port_be).await;
                let dest_port = u16::from_be_bytes(port_be);
                seen.lock().unwrap().push((atyp, dest, dest_port, true));

                let Ok(mut out) = TcpStream::connect(tls_origin).await else {
                    let _ = client
                        .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                        .await;
                    return;
                };
                let _ = client
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut out).await;
            });
        }
    });
    (addr, seen, task)
}

fn basic_header(user: &str, pass: &str) -> String {
    format!(
        "Basic {}",
        crate::session::base64_encode(format!("{user}:{pass}").as_bytes())
    )
}

type SocksLog = Arc<Mutex<Vec<(u8, String, u16, bool)>>>;

struct MultiProxyHarness {
    hub: Arc<Hub>,
    proxy_addr: SocketAddr,
    plain_origin_port: u16,
    plain_hits: Arc<AtomicUsize>,
    global_addr: SocketAddr,
    global_seen: Arc<Mutex<Vec<String>>>,
    host_http_seen: Arc<Mutex<Vec<String>>>,
    host_https_seen: Arc<Mutex<Vec<String>>>,
    socks_seen: SocksLog,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

async fn spawn_multi_proxy_harness(dir: &std::path::Path) -> MultiProxyHarness {
    let ca = Arc::new(Ca::open(dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&[
        "127.0.0.1",
        "a.vicanso.dev",
        "s.vicanso.dev",
        "tls.vicanso.dev",
        "c.vicanso.dev",
    ]);
    let (plain_origin, plain_hits, t1) = spawn_tagged_plain_origin("plain").await;
    let (tls_origin, t2) = spawn_tagged_tls_origin(&origin_ca, &origin_leaf, &leaf_key).await;
    let (global_addr, global_seen, t3) = spawn_mock_http_proxy(
        Some(basic_header("guser", "gpass")),
        plain_origin,
        tls_origin,
    )
    .await;
    let (host_http_addr, host_http_seen, t4) = spawn_mock_http_proxy(
        Some(basic_header("huser", "hpass")),
        plain_origin,
        tls_origin,
    )
    .await;
    let (host_https_addr, host_https_seen, t5) = spawn_mock_https_proxy(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        plain_origin,
        tls_origin,
    )
    .await;
    let (socks_addr, socks_seen, t6) =
        spawn_mock_socks5_domain_proxy("suser", "spass", tls_origin).await;

    let mut hub = Hub::new(ca).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_upstream(&format!("http://guser:gpass@{global_addr}"));
    hub.set_rules(&format!(
        "upstream a.vicanso.dev http://huser:hpass@{host_http_addr}\n\
         upstream s.vicanso.dev socks5h://suser:spass@{socks_addr}\n\
         upstream tls.vicanso.dev https://{host_https_addr}\n\
         upstream b.vicanso.dev direct\n\
         upstream 127.0.0.1 direct"
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    MultiProxyHarness {
        hub,
        proxy_addr,
        plain_origin_port: plain_origin.port(),
        plain_hits,
        global_addr,
        global_seen,
        host_http_seen,
        host_https_seen,
        socks_seen,
        tasks: vec![t1, t2, t3, t4, t5, t6],
    }
}

#[tokio::test]
async fn per_host_upstream_routes_http_socks5_https_and_direct_bypass() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-upstream-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let h = spawn_multi_proxy_harness(&dir).await;
    let (hub, proxy_addr) = (&h.hub, h.proxy_addr);

    assert!(hub.upstream_for("b.vicanso.dev", "/").is_none());
    assert_eq!(
        hub.upstream_for("c.vicanso.dev", "/").unwrap().port,
        h.global_addr.port()
    );

    let resp_a = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "a.vicanso.dev",
        b"GET /route-a HTTP/1.1\r\nHost: a.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp_a.contains("tls-ok:/route-a"), "{resp_a}");
    assert_eq!(h.host_http_seen.lock().unwrap().len(), 1);
    assert_eq!(h.global_seen.lock().unwrap().len(), 0);

    let resp_s = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "s.vicanso.dev",
        b"GET /route-s HTTP/1.1\r\nHost: s.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp_s.contains("tls-ok:/route-s"), "{resp_s}");
    assert_eq!(
        h.socks_seen.lock().unwrap().as_slice(),
        &[(0x03, "s.vicanso.dev".to_string(), 443, true)]
    );
    assert_eq!(h.global_seen.lock().unwrap().len(), 0);

    let resp_tls = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "tls.vicanso.dev",
        b"GET /route-tls HTTP/1.1\r\nHost: tls.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp_tls.contains("tls-ok:/route-tls"), "{resp_tls}");
    assert_eq!(h.host_https_seen.lock().unwrap().len(), 1);
    assert_eq!(h.global_seen.lock().unwrap().len(), 0);

    let direct_req = format!(
        "GET http://127.0.0.1:{}/direct-bypass HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        h.plain_origin_port, h.plain_origin_port
    );
    let resp_b = send_proxy_http_raw(proxy_addr, direct_req.as_bytes()).await;
    assert!(resp_b.contains("plain:/direct-bypass"), "{resp_b}");
    assert_eq!(h.plain_hits.load(Ordering::SeqCst), 1);
    assert_eq!(h.global_seen.lock().unwrap().len(), 0);

    let resp_c = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "c.vicanso.dev",
        b"GET /global-fallback HTTP/1.1\r\nHost: c.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp_c.contains("tls-ok:/global-fallback"), "{resp_c}");
    assert_eq!(h.global_seen.lock().unwrap().len(), 1);

    let flows = hydrated_flows(hub);
    assert!(
        flows
            .iter()
            .filter(|f| matches!(
                f.host.as_str(),
                "a.vicanso.dev" | "s.vicanso.dev" | "tls.vicanso.dev" | "127.0.0.1"
            ))
            .all(|f| f.rule_hits.iter().any(|h| h.verb == "upstream")),
        "expected upstream RuleHit on matched flows: {flows:?}"
    );
    let flow_c = flows.iter().find(|f| f.host == "c.vicanso.dev").unwrap();
    assert!(
        flow_c.rule_hits.iter().all(|h| h.verb != "upstream"),
        "fallback flow c.vicanso.dev must not record upstream RuleHit: {flow_c:?}"
    );

    for t in h.tasks {
        t.abort();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_pool_isolates_upstream_rules_from_global_and_direct() {
    let dir = std::env::temp_dir().join(format!("zniff-pool-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (direct_origin, direct_hits, t1) = spawn_tagged_plain_origin("direct").await;
    let (proxy_origin, proxy_origin_hits, t2) = spawn_tagged_plain_origin("via-global").await;
    let (global_addr, global_seen, t3) =
        spawn_mock_http_proxy(None, proxy_origin, proxy_origin).await;

    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_upstream(&format!("http://{global_addr}"));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mk_req = |path: &str| {
        format!(
            "GET http://127.0.0.1:{}{path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            direct_origin.port(),
            direct_origin.port()
        )
    };

    let r1 = send_proxy_http_raw(proxy_addr, mk_req("/one").as_bytes()).await;
    assert!(r1.contains("via-global:/one"), "{r1}");
    assert_eq!(global_seen.lock().unwrap().len(), 1);
    assert_eq!(direct_hits.load(Ordering::SeqCst), 0);

    hub.set_rules("upstream 127.0.0.1 direct");
    let r2 = send_proxy_http_raw(proxy_addr, mk_req("/two").as_bytes()).await;
    assert!(r2.contains("direct:/two"), "{r2}");
    assert_eq!(direct_hits.load(Ordering::SeqCst), 1);
    assert_eq!(global_seen.lock().unwrap().len(), 1);

    hub.set_rules("");
    let r3 = send_proxy_http_raw(proxy_addr, mk_req("/three").as_bytes()).await;
    assert!(r3.contains("via-global:/three"), "{r3}");
    assert_eq!(global_seen.lock().unwrap().len(), 2);
    assert_eq!(proxy_origin_hits.load(Ordering::SeqCst), 2);
    assert_eq!(direct_hits.load(Ordering::SeqCst), 1);

    for t in [t1, t2, t3] {
        t.abort();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn https_mitm_per_path_and_op_upstream_override_and_replay() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-path-op-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) =
        test_origin_cert_for_hosts(&["127.0.0.1", "a.vicanso.dev"]);
    let (plain_origin, _plain_hits, t1) = spawn_tagged_plain_origin("plain").await;
    let (tls_origin, t2) = spawn_tagged_tls_origin(&origin_ca, &origin_leaf, &leaf_key).await;

    let (global_addr, global_seen, t3) =
        spawn_mock_http_proxy(None, plain_origin, tls_origin).await;
    let (socks_addr, socks_seen, t4) =
        spawn_mock_socks5_domain_proxy("suser", "spass", tls_origin).await;
    let (https_addr, https_seen, t5) = spawn_mock_https_proxy(
        &origin_ca,
        &origin_leaf,
        &leaf_key,
        plain_origin,
        tls_origin,
    )
    .await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_upstream(&format!("http://{global_addr}"));
    hub.set_rules(&format!(
        "upstream a.vicanso.dev/special socks5h://suser:spass@{socks_addr}\n\
         upstream a.vicanso.dev/graphql https://{https_addr} op=SpecialOp"
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(b"CONNECT a.vicanso.dev:443 HTTP/1.1\r\nHost: a.vicanso.dev:443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut sock).await;
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let mut tls = TlsConnector::from(Arc::new(client_cfg))
        .connect(
            ServerName::try_from("a.vicanso.dev".to_string()).unwrap(),
            sock,
        )
        .await
        .unwrap();

    tls.write_all(b"GET /normal HTTP/1.1\r\nHost: a.vicanso.dev\r\n\r\n")
        .await
        .unwrap();
    let r1 = String::from_utf8_lossy(&read_h1_message(&mut tls).await).into_owned();
    assert!(r1.contains("tls-ok:/normal"), "{r1}");
    assert_eq!(global_seen.lock().unwrap().len(), 1);
    assert!(socks_seen.lock().unwrap().is_empty());

    tls.write_all(b"GET /special HTTP/1.1\r\nHost: a.vicanso.dev\r\n\r\n")
        .await
        .unwrap();
    let r2 = String::from_utf8_lossy(&read_h1_message(&mut tls).await).into_owned();
    assert!(r2.contains("tls-ok:/special"), "{r2}");
    assert_eq!(socks_seen.lock().unwrap().len(), 1);
    assert_eq!(global_seen.lock().unwrap().len(), 1);

    let gql_body = br#"{"operationName":"SpecialOp"}"#;
    let gql_req = format!(
        "POST /graphql HTTP/1.1\r\nHost: a.vicanso.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        gql_body.len()
    );
    tls.write_all(gql_req.as_bytes()).await.unwrap();
    tls.write_all(gql_body).await.unwrap();
    let r3 = String::from_utf8_lossy(&read_h1_message(&mut tls).await).into_owned();
    assert!(r3.contains("tls-ok:/graphql"), "{r3}");
    assert_eq!(https_seen.lock().unwrap().len(), 1);

    let special_flow = hub.with_session(|s| {
        s.flows()
            .into_iter()
            .find(|f| f.path == "/special")
            .and_then(|f| s.hydrated(f.id))
            .unwrap()
    });
    let replayed_id = replay_once(hub.clone(), Some(special_flow), ReplayOverride::default())
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if hub.with_session(|s| s.get(replayed_id).and_then(|f| f.status)) == Some(200) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "replay timed out");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert_eq!(socks_seen.lock().unwrap().len(), 2);

    for t in [t1, t2, t3, t4, t5] {
        t.abort();
    }
    let _ = std::fs::remove_dir_all(&dir);
}
