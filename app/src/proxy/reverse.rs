//! Dedicated plain HTTP/1.1 + WebSocket reverse proxy listener that feeds
//! inbound gateway/Nginx traffic through zniff's full MITM/rules/hooks pipeline.

#[allow(unused_imports)]
use super::*;

/// Dedicated reverse-proxy listener handle. Dropping stops the background listener cleanly.
pub struct ReverseCapture {
    pub addr: SocketAddr,
    shutdown: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ReverseCapture {
    pub fn spawn(hub: Arc<Hub>, addr: SocketAddr) -> Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (shutdown, shutdown_rx) = watch::channel(false);
        let thread = std::thread::Builder::new()
            .name("zniff-reverse".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = tx.send(Err(io::Error::other(err)));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match TcpListener::bind(addr).await {
                        Ok(listener) => listener,
                        Err(err) => {
                            let _ = tx.send(Err(err));
                            return;
                        }
                    };
                    let bound = match listener.local_addr() {
                        Ok(addr) => addr,
                        Err(err) => {
                            let _ = tx.send(Err(err));
                            return;
                        }
                    };
                    let _ = tx.send(Ok(bound));
                    serve_reverse(listener, hub, shutdown_rx).await;
                });
            })
            .context("启动反向代理监听线程失败")?;
        let bound_addr = rx.recv().context("反向代理线程未回报端口")??;
        Ok(Self {
            addr: bound_addr,
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn stop(mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ReverseCapture {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub async fn serve_reverse(
    listener: TcpListener,
    hub: Arc<Hub>,
    mut shutdown: watch::Receiver<bool>,
) {
    log::info!(
        "反向代理监听 {}",
        listener
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_default()
    );
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else { continue };
                let hub = hub.clone();
                tokio::spawn(async move {
                    if let Err(err) = handle_reverse_conn(socket, hub).await {
                        log::debug!("反向代理连接结束: {err:#}");
                    }
                });
            }
        }
    }
}

async fn write_plain_reply<S>(
    socket: &mut S,
    status: u16,
    reason: &str,
    body: &str,
    omit_body: bool,
) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    if !omit_body && !body.is_empty() {
        socket.write_all(body.as_bytes()).await?;
    }
    Ok(())
}

fn extract_host_and_path(head: &Head, raw_target: &str) -> (String, String) {
    let header_host = header_value(&head.headers, "host")
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    let lower = raw_target.to_ascii_lowercase();
    if (lower.starts_with("http://") || lower.starts_with("https://"))
        && let Some((scheme, uri_host, uri_port, uri_path)) = parse_http_url(raw_target)
    {
        let host = header_host.unwrap_or_else(|| display_authority(&uri_host, uri_port, scheme));
        return (host, uri_path);
    }
    let req_path = if raw_target.is_empty() || raw_target == "*" {
        "/".to_string()
    } else if raw_target.starts_with('/') {
        raw_target.to_string()
    } else {
        format!("/{raw_target}")
    };
    (header_host.unwrap_or_default(), req_path)
}

fn build_reverse_headers(
    inbound: &[(String, String)],
    host_header: &str,
    peer_ip: &str,
) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(inbound.len() + 3);
    let mut existing_xff: Option<String> = None;
    let mut has_xfp = false;
    for (name, value) in inbound {
        if name.eq_ignore_ascii_case("proxy-authorization")
            || name.eq_ignore_ascii_case("proxy-connection")
            || name.eq_ignore_ascii_case("host")
        {
            continue;
        }
        if name.eq_ignore_ascii_case("x-forwarded-for") {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                existing_xff = Some(match existing_xff {
                    Some(prev) => format!("{prev}, {trimmed}"),
                    None => trimmed.to_string(),
                });
            }
            continue;
        }
        if name.eq_ignore_ascii_case("x-forwarded-proto") {
            has_xfp = true;
        }
        out.push((name.clone(), value.clone()));
    }
    out.push(("Host".to_string(), host_header.to_string()));
    if !peer_ip.is_empty() {
        let next_xff = match existing_xff {
            Some(prev) => format!("{prev}, {peer_ip}"),
            None => peer_ip.to_string(),
        };
        out.push(("X-Forwarded-For".to_string(), next_xff));
    } else if let Some(prev) = existing_xff {
        out.push(("X-Forwarded-For".to_string(), prev));
    }
    if !has_xfp {
        out.push(("X-Forwarded-Proto".to_string(), "http".to_string()));
    }
    out
}

async fn handle_reverse_conn(socket: TcpStream, hub: Arc<Hub>) -> Result<()> {
    with_client_ctx(socket, &hub, handle_reverse_inner).await
}

async fn handle_reverse_inner(mut socket: TcpStream, hub: Arc<Hub>) -> Result<()> {
    socket.set_nodelay(true).ok();
    let peer_ip = socket
        .peer_addr()
        .ok()
        .map(|addr| addr.ip().to_canonical().to_string())
        .unwrap_or_default();
    let connect_limit = hub.connect_timeout();
    let (head_bytes, rest) = timeout(
        connect_limit,
        read_header_block_with_timeout(&mut socket, Some(connect_limit)),
    )
    .await
    .context("读取反向代理请求超时")??;
    let head = parse_head(&head_bytes)?;
    let mut parts = head.start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw_target = parts.next().unwrap_or("").to_string();
    let omit_body = method.eq_ignore_ascii_case("HEAD");
    if method.eq_ignore_ascii_case("CONNECT") {
        return write_plain_reply(
            &mut socket,
            405,
            "Method Not Allowed",
            "CONNECT is not allowed on the reverse proxy port",
            omit_body,
        )
        .await;
    }

    let (raw_host, req_path) = extract_host_and_path(&head, &raw_target);
    let Some(target) = hub.resolve_reverse_route(&raw_host, &req_path) else {
        let msg = format!("zniff reverse proxy: no route configured for Host \"{raw_host}\"");
        return write_plain_reply(&mut socket, 502, "Bad Gateway", &msg, omit_body).await;
    };
    if !hub.host_allowed(&target.dial_host) {
        hub.record_allow_denied(&target.dial_host);
        return write_host_not_allowed(&mut socket, &target.dial_host, omit_body).await;
    }

    let out_headers = build_reverse_headers(&head.headers, &target.host_header, &peer_ip);
    let authority = display_authority(&target.flow_host, target.flow_port, target.scheme);
    let id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: method.clone(),
        host: target.flow_host.clone(),
        path: target.path.clone(),
        url: format!("{}://{authority}{}", target.scheme, target.path),
        request_headers: out_headers.clone(),
    });

    let client: Prefixed<&mut dyn super::plain_http::AsyncStream> = Prefixed {
        prefix: rest,
        pos: 0,
        inner: &mut socket,
    };
    let res = plain_http_inner(
        client,
        &head,
        Arc::clone(&hub),
        id,
        PlainHttpReq {
            method,
            host: target.flow_host,
            port: target.flow_port,
            path: target.path,
            headers: out_headers,
            opts: PlainHttpOpts {
                initial_scheme: target.scheme,
                dial_override: target.dial_override,
                force_close_client: true,
            },
        },
    )
    .await;

    if let Err(ref err) = res {
        let msg = explain_flow_error(err);
        let no_response_sent = hub.with_session(|s| {
            s.get(id)
                .is_some_and(|flow| flow.error.is_none() && flow.status.is_none())
        });
        if no_response_sent {
            hub.set_error(id, msg.clone());
            let _ = write_plain_reply(&mut socket, 502, "Bad Gateway", &msg, omit_body).await;
        }
    }
    res
}

#[cfg(test)]
mod tests {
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
        let _ = rustls::crypto::ring::default_provider().install_default();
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
            rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()])
                .unwrap();
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
        hub.add_trust_anchor(origin_ca.der().clone());
        let hub = Arc::new(hub);

        let mut server_cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![origin_leaf.der().clone(), origin_ca.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
                ),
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
        let _ = rustls::crypto::ring::default_provider().install_default();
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
            rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()])
                .unwrap();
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

        let r1 =
            read_http_exchange(rev.addr, "GET /first HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
        assert!(r1.starts_with("HTTP/1.1 200 OK\r\n"), "{r1}");
        assert!(r1.ends_with("legacy-cbc-ok"), "{r1}");
        assert!(hub.is_legacy_tls_host("127.0.0.1", origin_port));

        let r2 =
            read_http_exchange(rev.addr, "GET /large HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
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
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = temp_dir("reverse-tls-502");
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(Hub::new(ca).unwrap());

        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()])
                .unwrap();
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let origin_cert = leaf_params.self_signed(&leaf_key).unwrap();
        let server_cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![origin_cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
                ),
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
}
