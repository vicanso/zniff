use super::*;
use crate::proxy::ReplayOverride;
use crate::proxy::ntlm::{NtlmHttpScheme, encode_utf16le, hmac_md5, ntowfv2, parse_challenge};
use crate::proxy::replay::replay_once;
use std::sync::atomic::AtomicUsize;

#[derive(Clone, Copy)]
enum MockNtlmMode {
    NtlmOnly,
    NegotiateFromBasic,
}

#[derive(Clone)]
struct MockNtlmExpect {
    creds: NtlmCredentials,
    mode: MockNtlmMode,
    chunked_407: bool,
}

fn build_server_challenge_t2(server_challenge: [u8; 8]) -> (Vec<u8>, Vec<u8>) {
    let mut av = Vec::new();
    let dom = encode_utf16le("CORP");
    av.extend_from_slice(&2_u16.to_le_bytes());
    av.extend_from_slice(&(dom.len() as u16).to_le_bytes());
    av.extend_from_slice(&dom);
    let srv = encode_utf16le("PROXY");
    av.extend_from_slice(&1_u16.to_le_bytes());
    av.extend_from_slice(&(srv.len() as u16).to_le_bytes());
    av.extend_from_slice(&srv);
    // MsvAvTimestamp
    av.extend_from_slice(&7_u16.to_le_bytes());
    av.extend_from_slice(&8_u16.to_le_bytes());
    av.extend_from_slice(&0x01d9_1234_5678_9abc_u64.to_le_bytes());
    av.extend_from_slice(&[0_u8; 4]);

    let mut t2 = vec![0_u8; 48];
    t2[..8].copy_from_slice(b"NTLMSSP\0");
    t2[8..12].copy_from_slice(&2_u32.to_le_bytes());
    let flags: u32 = 0x0088_8205;
    t2[20..24].copy_from_slice(&flags.to_le_bytes());
    t2[24..32].copy_from_slice(&server_challenge);
    t2[40..42].copy_from_slice(&(av.len() as u16).to_le_bytes());
    t2[42..44].copy_from_slice(&(av.len() as u16).to_le_bytes());
    t2[44..48].copy_from_slice(&48_u32.to_le_bytes());
    t2.extend_from_slice(&av);
    (t2, av)
}

fn read_sec_slice(msg: &[u8], off: usize) -> Option<&[u8]> {
    let len = usize::from(u16::from_le_bytes([*msg.get(off)?, *msg.get(off + 1)?]));
    let ptr = u32::from_le_bytes([
        *msg.get(off + 4)?,
        *msg.get(off + 5)?,
        *msg.get(off + 6)?,
        *msg.get(off + 7)?,
    ]) as usize;
    msg.get(ptr..ptr.checked_add(len)?)
}

fn verify_type3_token(
    token_b64: &str,
    server_challenge: [u8; 8],
    t2_bytes: &[u8],
    expected: &NtlmCredentials,
) -> bool {
    let Some(msg) = crate::session::base64_decode(token_b64.trim()) else {
        return false;
    };
    if msg.len() < 64 || &msg[..12] != b"NTLMSSP\0\x03\0\0\0" {
        return false;
    }
    let Some(nt_resp) = read_sec_slice(&msg, 20) else {
        return false;
    };
    let Some(dom) = read_sec_slice(&msg, 28) else {
        return false;
    };
    let Some(usr) = read_sec_slice(&msg, 36) else {
        return false;
    };
    if dom != encode_utf16le(&expected.domain) || usr != encode_utf16le(&expected.user) {
        return false;
    }
    if nt_resp.len() < 16 + 28 {
        return false;
    }
    let _parsed_t2 = parse_challenge(t2_bytes).unwrap();
    let key = ntowfv2(&expected.password, &expected.user, &expected.domain);
    let mut input = Vec::with_capacity(8 + nt_resp.len() - 16);
    input.extend_from_slice(&server_challenge);
    input.extend_from_slice(&nt_resp[16..]);
    hmac_md5(&key, &input) == nt_resp[..16]
}

async fn write_407_response(
    client: &mut TcpStream,
    scheme: NtlmHttpScheme,
    token: Option<&str>,
    chunked: bool,
) -> bool {
    let auth_val = match token {
        Some(t) => format!("{} {t}", scheme.as_str()),
        None => scheme.as_str().to_string(),
    };
    let resp = if chunked {
        format!(
            "HTTP/1.1 407 Proxy Auth Required\r\nProxy-Authenticate: {auth_val}\r\nTransfer-Encoding: chunked\r\n\r\n7\r\nneed-t2\r\n0\r\n\r\n"
        )
    } else {
        let body = "proxy-auth-required";
        format!(
            "HTTP/1.1 407 Proxy Auth Required\r\nProxy-Authenticate: {auth_val}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    client.write_all(resp.as_bytes()).await.is_ok()
}

async fn read_request_and_body(
    stream: &mut TcpStream,
    pending: &mut Vec<u8>,
) -> Option<(Head, Vec<u8>)> {
    let mut buf = std::mem::take(pending);
    let mut tmp = [0_u8; 2048];
    let split = loop {
        if let Some(pos) = memchr::memmem::find(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let rest = buf.split_off(split);
    let head = parse_head(&buf).ok()?;
    let mut body = rest;
    if let Some(len) = content_length(&head.headers) {
        while body.len() < len {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        *pending = body.split_off(len);
    } else {
        *pending = body.split_off(0);
    }
    Some((head, body))
}

fn ntlm_header_token(headers: &[(String, String)], scheme: NtlmHttpScheme) -> Option<String> {
    let prefix = format!("{} ", scheme.as_str());
    headers.iter().find_map(|(k, v)| {
        if k.eq_ignore_ascii_case("proxy-authorization")
            && v.len() > prefix.len()
            && v[..prefix.len()].eq_ignore_ascii_case(&prefix)
        {
            Some(v[prefix.len()..].trim().to_string())
        } else {
            None
        }
    })
}

async fn handle_mock_ntlm_conn(
    mut client: TcpStream,
    expect: MockNtlmExpect,
    tls_origin: SocketAddr,
    plain_hits: Arc<AtomicUsize>,
    handshakes: Arc<AtomicUsize>,
) {
    let server_challenge = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
    let (t2_bytes, _) = build_server_challenge_t2(server_challenge);
    let t2_b64 = crate::session::base64_encode(&t2_bytes);
    let scheme = match expect.mode {
        MockNtlmMode::NtlmOnly => NtlmHttpScheme::Ntlm,
        MockNtlmMode::NegotiateFromBasic => NtlmHttpScheme::Negotiate,
    };
    let mut authed = false;
    let mut pending = Vec::new();

    while let Some((head, body)) = read_request_and_body(&mut client, &mut pending).await {
        if !authed {
            let token_opt = ntlm_header_token(&head.headers, scheme);
            match token_opt {
                Some(tok)
                    if crate::session::base64_decode(&tok)
                        .is_some_and(|b| b.len() >= 12 && &b[..12] == b"NTLMSSP\0\x01\0\0\0") =>
                {
                    if !write_407_response(&mut client, scheme, Some(&t2_b64), expect.chunked_407)
                        .await
                    {
                        return;
                    }
                    continue;
                }
                Some(tok)
                    if crate::session::base64_decode(&tok)
                        .is_some_and(|b| b.len() >= 12 && &b[..12] == b"NTLMSSP\0\x03\0\0\0") =>
                {
                    if !verify_type3_token(&tok, server_challenge, &t2_bytes, &expect.creds) {
                        let _ = write_407_response(&mut client, scheme, None, false).await;
                        return;
                    }
                    authed = true;
                    handshakes.fetch_add(1, Ordering::SeqCst);
                }
                _ => {
                    if !write_407_response(&mut client, scheme, None, expect.chunked_407).await {
                        return;
                    }
                    continue;
                }
            }
        }

        if head.start.starts_with("CONNECT ") {
            let Ok(mut out) = TcpStream::connect(tls_origin).await else {
                return;
            };
            let _ = client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await;
            let _ = tokio::io::copy_bidirectional(&mut client, &mut out).await;
            return;
        }
        plain_hits.fetch_add(1, Ordering::SeqCst);
        let target = head.start.split_whitespace().nth(1).unwrap_or("/");
        let path = target
            .split_once("://")
            .and_then(|(_, r)| r.find('/').map(|i| &r[i..]))
            .unwrap_or(target);
        let resp_body = format!("ntlm-plain:{path}:{}", String::from_utf8_lossy(&body));
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{resp_body}",
            resp_body.len()
        );
        if client.write_all(resp.as_bytes()).await.is_err() {
            return;
        }
    }
}

async fn spawn_mock_ntlm_proxy(
    expect: MockNtlmExpect,
    tls_origin: SocketAddr,
) -> (
    SocketAddr,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let plain_hits = Arc::new(AtomicUsize::new(0));
    let handshakes = Arc::new(AtomicUsize::new(0));
    let (ph, hs) = (Arc::clone(&plain_hits), Arc::clone(&handshakes));
    let task = tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let exp = expect.clone();
            let (ph, hs) = (Arc::clone(&ph), Arc::clone(&hs));
            tokio::spawn(handle_mock_ntlm_conn(sock, exp, tls_origin, ph, hs));
        }
    });
    (addr, plain_hits, handshakes, task)
}

async fn spawn_ntlm_tls_origin(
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
                if let Ok((head_bytes, _)) = read_header_block(&mut tls).await {
                    let head = parse_head(&head_bytes).unwrap();
                    let target = head.start.split_whitespace().nth(1).unwrap_or("/");
                    let path = target
                        .split_once("://")
                        .and_then(|(_, r)| r.find('/').map(|i| &r[i..]))
                        .unwrap_or(target);
                    let body = format!("ntlm-tls:{path}");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                }
            });
        }
    });
    (addr, task)
}

#[tokio::test]
async fn ntlm_scheme_connect_https_mitm_and_bad_password_rejection() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-ntlm-connect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["api.vicanso.dev"]);
    let (tls_origin, t1) = spawn_ntlm_tls_origin(&origin_ca, &origin_leaf, &leaf_key).await;
    let (ntlm_addr, _plain, handshakes, t2) = spawn_mock_ntlm_proxy(
        MockNtlmExpect {
            creds: NtlmCredentials::parse(r"CORP\alice", "s3cr3t"),
            mode: MockNtlmMode::NtlmOnly,
            chunked_407: true,
        },
        tls_origin,
    )
    .await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_upstream(&format!(r"ntlm://CORP\alice:s3cr3t@{ntlm_addr}"));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let resp = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "api.vicanso.dev",
        b"GET /secure HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(resp.contains("ntlm-tls:/secure"), "{resp}");
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);

    // Wrong NTLM password should fail during MITM origin CONNECT cleanly.
    hub.set_upstream(&format!(r"ntlm://CORP\alice:wrongpass@{ntlm_addr}"));
    let mut bad_sock = TcpStream::connect(proxy_addr).await.unwrap();
    bad_sock
        .write_all(b"CONNECT api.vicanso.dev:443 HTTP/1.1\r\nHost: api.vicanso.dev:443\r\n\r\n")
        .await
        .unwrap();
    read_http_head(&mut bad_sock).await;
    let mut roots = RootCertStore::empty();
    roots.add(hub.ca.cert_der()).unwrap();
    let mut bad_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    bad_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let bad_res = TlsConnector::from(Arc::new(bad_cfg))
        .connect(
            ServerName::try_from("api.vicanso.dev".to_string()).unwrap(),
            bad_sock,
        )
        .await;
    assert!(
        bad_res.is_err(),
        "expected origin 407 NTLM failure to abort MITM TLS"
    );
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);

    t1.abort();
    t2.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn http_scheme_407_negotiate_upgrade_works_for_connect_and_plain_post() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("zniff-ntlm-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (origin_ca, origin_leaf, leaf_key) = test_origin_cert_for_hosts(&["test.vicanso.dev"]);
    let (tls_origin, t1) = spawn_ntlm_tls_origin(&origin_ca, &origin_leaf, &leaf_key).await;
    let (ntlm_addr, plain_hits, handshakes, t2) = spawn_mock_ntlm_proxy(
        MockNtlmExpect {
            creds: NtlmCredentials::parse("alice@corp.vicanso.dev", "p@ss"),
            mode: MockNtlmMode::NegotiateFromBasic,
            chunked_407: false,
        },
        tls_origin,
    )
    .await;

    let mut hub = Hub::new(ca.clone()).unwrap();
    hub.add_trust_anchor(origin_ca.der().clone());
    hub.set_upstream(&format!(
        "http://alice%40corp.vicanso.dev:p%40ss@{ntlm_addr}"
    ));
    let hub = Arc::new(hub);
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let tls_resp = send_proxy_https_h1(
        proxy_addr,
        &hub.ca,
        "test.vicanso.dev",
        b"GET /neg-tls HTTP/1.1\r\nHost: test.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(tls_resp.contains("ntlm-tls:/neg-tls"), "{tls_resp}");

    // Send HTTP/1.1 POST without `Connection: close` so `407 Negotiate` upgrades, replays body, and parks socket.
    let mut c1 = TcpStream::connect(proxy_addr).await.unwrap();
    c1.write_all(
        b"POST http://test.vicanso.dev/neg-post HTTP/1.1\r\nHost: test.vicanso.dev\r\nContent-Length: 9\r\n\r\npayload=1",
    )
    .await
    .unwrap();
    let post_resp = String::from_utf8_lossy(&read_h1_message(&mut c1).await).into_owned();
    assert!(
        post_resp.contains("ntlm-plain:/neg-post:payload=1"),
        "{post_resp}"
    );
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while hub.pool_len_for_test().await == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Follow-up GET on a second client connection reuses the pooled NTLM-authenticated upstream socket.
    let get_resp = send_proxy_http_raw(
        proxy_addr,
        b"GET http://test.vicanso.dev/neg-get HTTP/1.1\r\nHost: test.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(get_resp.contains("ntlm-plain:/neg-get:"), "{get_resp}");
    assert_eq!(plain_hits.load(Ordering::SeqCst), 2);
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);

    t1.abort();
    t2.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plain_http_ntlm_keep_alive_rule_and_replay() {
    let dir = std::env::temp_dir().join(format!("zniff-ntlm-plain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(Ca::open(&dir).unwrap());
    let (ntlm_addr, plain_hits, handshakes, t1) = spawn_mock_ntlm_proxy(
        MockNtlmExpect {
            creds: NtlmCredentials::parse(r"CORP\bob", "s3cr3t"),
            mode: MockNtlmMode::NtlmOnly,
            chunked_407: false,
        },
        SocketAddr::from(([127, 0, 0, 1], 1)),
    )
    .await;

    let hub = Arc::new(Hub::new(ca).unwrap());
    hub.set_rules(&format!(
        r#"upstream api.vicanso.dev ntlm://CORP\bob:s3cr3t@{ntlm_addr}"#
    ));
    let proxy = listen().await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    serve_proxy(proxy, hub.clone());

    let mut c1 = TcpStream::connect(proxy_addr).await.unwrap();
    c1.write_all(b"GET http://api.vicanso.dev/first HTTP/1.1\r\nHost: api.vicanso.dev\r\n\r\n")
        .await
        .unwrap();
    let r1 = String::from_utf8_lossy(&read_h1_message(&mut c1).await).into_owned();
    assert!(r1.contains("ntlm-plain:/first:"), "{r1}");
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);
    let pool_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while hub.pool_len_for_test().await == 0 && tokio::time::Instant::now() < pool_deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Second request reuses keep-alive pooled upstream connection without re-running Type 1/Type 2/Type 3.
    let r2 = send_proxy_http_raw(
        proxy_addr,
        b"POST http://api.vicanso.dev/second HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
    )
    .await;
    assert!(r2.contains("ntlm-plain:/second:hello"), "{r2}");
    assert_eq!(handshakes.load(Ordering::SeqCst), 1);
    assert_eq!(plain_hits.load(Ordering::SeqCst), 2);

    let flow = hydrated_flows(&hub)
        .into_iter()
        .find(|f| f.path == "/second")
        .unwrap();
    assert!(flow.rule_hits.iter().any(|h| h.verb == "upstream"));

    let replayed_id = replay_once(hub.clone(), Some(flow), ReplayOverride::default())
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
    assert_eq!(handshakes.load(Ordering::SeqCst), 2);
    assert_eq!(plain_hits.load(Ordering::SeqCst), 3);

    t1.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
