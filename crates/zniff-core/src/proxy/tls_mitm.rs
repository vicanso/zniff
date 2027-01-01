#[allow(unused_imports)]
use super::*;

pub(super) struct TlsAcceptTarget<'a> {
    pub(super) host: &'a str,
    pub(super) port: u16,
    pub(super) selected: Vec<u8>,
    pub(super) conn_info: crate::session::ConnInfo,
}

async fn handle_idle_probe<S>(client: S, host: &str, port: u16, hub: Arc<Hub>) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if tunnel::is_standard_https_port(port) {
        record_tunnel(&hub, host, port, "读取 ClientHello 超时".into());
        return Err(anyhow!("读取 ClientHello 超时"));
    }
    if !is_tls_probe_host(host) && !hub.host_allowed(host) {
        hub.record_allow_denied(host);
        return Ok(());
    }
    tunnel::run_observed_dialed_tunnel(
        client,
        Vec::new(),
        tunnel::ObservedTunnelSpec {
            method: "TCP",
            display_host: host,
            dial_host: host,
            port,
            notice: TUNNEL_NOTICE_SERVER_FIRST,
            sample_cap: TUNNEL_SAMPLE_CAP,
        },
        hub,
    )
    .await
    .map(|_| ())
}

async fn handle_non_tls_probe<S>(
    mut client: S,
    mut raw: Vec<u8>,
    host: &str,
    port: u16,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if raw.is_empty() {
        return Ok(());
    }
    if tunnel::ensure_http1_or_raw(&mut client, &mut raw).await? {
        let mut prefixed = Prefixed {
            prefix: raw,
            pos: 0,
            inner: client,
        };
        let (head_bytes, rest) =
            read_header_block_with_timeout(&mut prefixed, Some(hub.connect_timeout())).await?;
        let mut head = parse_head(&head_bytes)?;
        if header_value(&head.headers, "host").is_none() {
            head.headers
                .push(("Host".to_string(), display_authority(host, port, "http")));
        }
        let mut rest_reader = Prefixed {
            prefix: rest,
            pos: 0,
            inner: prefixed.inner,
        };
        return plain_http_with_default_port(&mut rest_reader, &head, port, hub).await;
    }
    if !is_tls_probe_host(host) && !hub.host_allowed(host) {
        hub.record_allow_denied(host);
        return Ok(());
    }
    tunnel::run_observed_dialed_tunnel(
        client,
        raw,
        tunnel::ObservedTunnelSpec {
            method: "TCP",
            display_host: host,
            dial_host: host,
            port,
            notice: TUNNEL_NOTICE_NOT_TLS,
            sample_cap: TUNNEL_SAMPLE_CAP,
        },
        hub,
    )
    .await
    .map(|_| ())
}

async fn handle_origin_tls_failure<S>(
    mut client: S,
    client_hello: Vec<u8>,
    sni_host: &str,
    dial_host: &str,
    port: u16,
    err: anyhow::Error,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // The bytes still go through as a tunnel, so the site keeps
    // working and there is no decrypted request. The row is optional
    // only when the fallback tunnel actually carries traffic.
    let reason = origin_tls_reason(&err);
    log::debug!("源站 TLS 失败，改隧道 {sni_host}:{port}: {reason} ({err:#})");
    let is_client_cert = is_client_cert_error(&err);
    let recorded = hub.show_tunnel_failures.load(Ordering::Relaxed)
        || hub.has_client_cert_for_host(sni_host)
        || is_client_cert;
    if recorded {
        record_tunnel(&hub, sni_host, port, reason.clone());
    }
    let result = tunnel_after_hello(&mut client, client_hello, dial_host, port, &hub).await;
    if !recorded
        && !matches!(
            result,
            Ok((from_client, from_origin)) if from_client > 16 && from_origin > 0
        )
    {
        record_tunnel(&hub, sni_host, port, reason);
    }
    result.map(|_| ())
}

fn select_mitm_passthrough(
    hub: &Hub,
    sni_host: &str,
    alpn: &[Vec<u8>],
) -> Option<(&'static str, std::borrow::Cow<'static, str>)> {
    if hub.skips_tls(sni_host) {
        Some(("CONNECT", std::borrow::Cow::Borrowed(TUNNEL_NOTICE_BYPASS)))
    } else if hub.is_memory_pressure_active() {
        Some((
            "CONNECT",
            std::borrow::Cow::Borrowed(TUNNEL_NOTICE_MEMORY_PRESSURE),
        ))
    } else if tunnel::is_non_http_alpn_only(alpn) {
        Some((
            "TLS",
            std::borrow::Cow::Owned(tunnel::tunnel_notice_non_http_alpn(alpn)),
        ))
    } else {
        None
    }
}

async fn connect_and_intercept_mitm<S>(
    mut client: S,
    client_hello: Vec<u8>,
    sni_host: &str,
    dial_host: &str,
    port: u16,
    alpn: Vec<Vec<u8>>,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let allow_legacy = legacy_tls::allows_legacy_cbc_alpn(&alpn);
    let initial_legacy = allow_legacy && hub.is_legacy_tls_host(sni_host, port);
    let prefetched_cfg =
        match hub.client_config_for_host_with_legacy(sni_host, &alpn, initial_legacy) {
            Ok((cfg, cert)) => (Arc::new(cfg), cert),
            Err(err) => {
                return fail_client_cert_connect(
                    client,
                    client_hello,
                    sni_host,
                    port,
                    &alpn,
                    err,
                    hub,
                )
                .await;
            }
        };
    match timeout(
        hub.connect_timeout(),
        connect_origin_with_config(sni_host, port, &alpn, &hub, initial_legacy, prefetched_cfg),
    )
    .await
    {
        Ok(Ok((origin, selected, mut conn_info))) => {
            conn_info.dialed_before_start = true;
            intercept(
                client,
                client_hello,
                origin,
                TlsAcceptTarget {
                    host: sni_host,
                    port,
                    selected,
                    conn_info,
                },
                hub,
            )
            .await
        }
        Ok(Err(err)) => {
            handle_origin_tls_failure(client, client_hello, sni_host, dial_host, port, err, hub)
                .await
        }
        Err(_) => {
            record_tunnel(&hub, sni_host, port, "连接源站超时，已改为隧道".into());
            tunnel_after_hello(&mut client, client_hello, dial_host, port, &hub)
                .await
                .map(|_| ())
        }
    }
}

async fn dispatch_mitm_hello<S>(
    client: S,
    hello: crate::client_hello::ClientHello,
    host: &str,
    port: u16,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let sni_host = hello.sni.clone().unwrap_or_else(|| host.to_string());
    if is_tls_probe_host(&sni_host) {
        return serve_tls_probe(client, hello.raw, &sni_host, hub).await;
    }
    if !hub.host_allowed(&sni_host) {
        hub.record_allow_denied(&sni_host);
        return Ok(());
    }
    if let Some((method, notice)) = select_mitm_passthrough(&hub, &sni_host, &hello.alpn) {
        return tunnel::run_observed_dialed_tunnel(
            client,
            hello.raw,
            tunnel::ObservedTunnelSpec {
                method,
                display_host: &sni_host,
                dial_host: host,
                port,
                notice: &notice,
                sample_cap: 0,
            },
            hub,
        )
        .await
        .map(|_| ());
    }
    let offers_h2 = hello.alpn.iter().any(|proto| proto == b"h2");
    if offers_h2
        && let Some((mut sender, generation, conn_info, first_used)) =
            hub.cached_h2(&pool_key(&sni_host, port, &hub))
    {
        let ready = timeout(Duration::from_secs(2), sender.ready()).await;
        if matches!(ready, Ok(Ok(()))) {
            return intercept_h2_pooled(
                client,
                hello.raw,
                H2OriginConn {
                    sender,
                    generation,
                    conn_info,
                    first_used,
                },
                &sni_host,
                port,
                hub,
            )
            .await;
        }
        hub.drop_h2_generation(&pool_key(&sni_host, port, &hub), generation);
    }
    let alpn = if hello.alpn.is_empty() {
        vec![b"http/1.1".to_vec()]
    } else {
        hello.alpn
    };
    connect_and_intercept_mitm(client, hello.raw, &sni_host, host, port, alpn, hub).await
}

pub(super) async fn mitm_connect<S>(
    mut client: S,
    host: &str,
    port: u16,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let connect_limit = hub.connect_timeout();
    let probe_timeout = tunnel::client_hello_probe_timeout(port, connect_limit);
    let hello =
        match read_client_hello_with_timeout(&mut client, probe_timeout, connect_limit).await {
            Ok(hello) => hello,
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                record_tunnel(&hub, host, port, "读取 ClientHello 超时".into());
                return Err(err.into());
            }
            Err(err) => {
                record_tunnel(&hub, host, port, format!("读取 ClientHello 失败: {err}"));
                return Err(err.into());
            }
        };
    match hello {
        ReadHello::Hello(hello) => dispatch_mitm_hello(client, hello, host, port, hub).await,
        ReadHello::Idle => handle_idle_probe(client, host, port, hub).await,
        ReadHello::NotTls { raw } => handle_non_tls_probe(client, raw, host, port, hub).await,
    }
}

pub(super) async fn connect_origin(
    host: &str,
    port: u16,
    alpn: &[Vec<u8>],
    hub: &Hub,
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    connect_origin_with_dial(host, host, port, alpn, hub).await
}

struct OriginDialSpec<'a> {
    sni_host: &'a str,
    dial_host: &'a str,
    dial_port: u16,
    upstream: Option<&'a Upstream>,
}

pub(super) async fn connect_origin_with_upstream(
    host: &str,
    port: u16,
    alpn: &[Vec<u8>],
    hub: &Hub,
    upstream: Option<&Upstream>,
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    let allow_legacy = legacy_tls::allows_legacy_cbc_alpn(alpn);
    let initial_legacy = allow_legacy && hub.is_legacy_tls_host(host, port);
    let dial = OriginDialSpec {
        sni_host: host,
        dial_host: host,
        dial_port: port,
        upstream,
    };
    connect_origin_with_fallback(dial, alpn, hub, initial_legacy, None).await
}

async fn connect_origin_with_fallback(
    dial: OriginDialSpec<'_>,
    alpn: &[Vec<u8>],
    hub: &Hub,
    initial_legacy: bool,
    prefetched: Option<(Arc<rustls::ClientConfig>, Option<String>)>,
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    if initial_legacy {
        return connect_origin_once(&dial, alpn, hub, true, prefetched).await;
    }
    let allow_legacy = legacy_tls::allows_legacy_cbc_alpn(alpn);
    match connect_origin_once(&dial, alpn, hub, false, prefetched).await {
        Ok(ok) => Ok(ok),
        Err(err) if allow_legacy && legacy_tls::should_retry_with_legacy_cbc(&err) => {
            log::debug!(
                "源站拒绝 AEAD TLS 握手，尝试 TLS 1.2 CBC 回退 {}:{} ({err:#})",
                dial.sni_host,
                dial.dial_port
            );
            match connect_origin_once(&dial, alpn, hub, true, None).await {
                Ok((tls, selected, info)) => {
                    if legacy_tls::is_legacy_cbc_suite(tls.get_ref().1.negotiated_cipher_suite()) {
                        hub.remember_legacy_tls_host(dial.sni_host, dial.dial_port);
                    }
                    Ok((tls, selected, info))
                }
                Err(retry_err) if !legacy_tls::should_retry_with_legacy_cbc(&retry_err) => {
                    Err(retry_err)
                }
                Err(_) => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

async fn connect_origin_with_config(
    host: &str,
    port: u16,
    alpn: &[Vec<u8>],
    hub: &Hub,
    initial_legacy: bool,
    prefetched: (Arc<rustls::ClientConfig>, Option<String>),
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    let upstream = hub.upstream_for(host, "/");
    let dial = OriginDialSpec {
        sni_host: host,
        dial_host: host,
        dial_port: port,
        upstream: upstream.as_ref(),
    };
    connect_origin_with_fallback(dial, alpn, hub, initial_legacy, Some(prefetched)).await
}

pub(super) async fn connect_origin_with_dial(
    sni_host: &str,
    dial_host: &str,
    dial_port: u16,
    alpn: &[Vec<u8>],
    hub: &Hub,
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    let allow_legacy = legacy_tls::allows_legacy_cbc_alpn(alpn);
    let initial_legacy = allow_legacy && hub.is_legacy_tls_host(sni_host, dial_port);
    let upstream = hub.upstream_for(dial_host, "/");
    let dial = OriginDialSpec {
        sni_host,
        dial_host,
        dial_port,
        upstream: upstream.as_ref(),
    };
    connect_origin_with_fallback(dial, alpn, hub, initial_legacy, None).await
}

async fn connect_origin_once(
    dial: &OriginDialSpec<'_>,
    alpn: &[Vec<u8>],
    hub: &Hub,
    legacy_cbc: bool,
    prefetched: Option<(Arc<rustls::ClientConfig>, Option<String>)>,
) -> Result<(
    tokio_rustls::client::TlsStream<OriginStream>,
    Vec<u8>,
    crate::session::ConnInfo,
)> {
    let (config, presented_cert) = match prefetched {
        Some(pair) => pair,
        None => {
            let (cfg, cert) =
                hub.client_config_for_host_with_legacy(dial.sni_host, alpn, legacy_cbc)?;
            (Arc::new(cfg), cert)
        }
    };
    let (tcp, mut info) = timeout(
        hub.connect_timeout(),
        dial_timed_with_upstream(dial.dial_host, dial.dial_port, hub, dial.upstream, true),
    )
    .await
    .context("连接源站超时")??;
    tcp.set_nodelay(true).ok();
    if let Some(cert_path) = presented_cert {
        info.client_cert = cert_path;
    }
    let connector = TlsConnector::from(config);
    let name = server_name(dial.sni_host)?;
    let tls_start = Instant::now();
    let tls = connector.connect(name, tcp).await.context("源站 TLS")?;
    info.tls_ms = Some(tls_start.elapsed().as_millis() as u64);
    let conn = tls.get_ref().1;
    info.tls_version = match conn.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLS 1.3".to_string(),
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2".to_string(),
        Some(other) => format!("{other:?}"),
        None => String::new(),
    };
    let selected = conn
        .alpn_protocol()
        .map(|proto| proto.to_vec())
        .unwrap_or_else(|| b"http/1.1".to_vec());
    Ok((tls, selected, info))
}

async fn serve_client_cert_error_page<S>(
    client_tls: tokio_rustls::server::TlsStream<Prefixed<S>>,
    host: &str,
    port: u16,
    selected: &[u8],
    protocol: Protocol,
    reason: &str,
    hub: &Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let served = Arc::new(AtomicBool::new(false));
    let served_svc = served.clone();
    let host_owned = host.to_string();
    let reason_svc = reason.to_string();
    let hub_svc = hub.clone();
    let client_ctx = current_client_ctx();
    let service = hyper::service::service_fn(move |req: Request<Incoming>| {
        let served = served_svc.clone();
        let hub = hub_svc.clone();
        let host = host_owned.clone();
        let reason = reason_svc.clone();
        let client_ctx = client_ctx.clone();
        async move {
            served.store(true, Ordering::Relaxed);
            let fut = async move {
                let encoding = req
                    .headers()
                    .get(http::header::CONTENT_ENCODING)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string);
                let (parts, body) = req.into_parts();
                let path = parts
                    .uri
                    .path_and_query()
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_else(|| "/".into());
                let authority = display_authority(&host, port, "https");
                let id = hub.open(FlowDraft {
                    protocol,
                    method: parts.method.to_string(),
                    host: host.clone(),
                    path: path.clone(),
                    url: format!("https://{authority}{path}"),
                    request_headers: header_pairs(&parts.headers),
                });
                let _ = drain_and_record_request(&hub, id, body, encoding.as_deref()).await;
                hub.note_rules_with_ops(id, &host, &path, &[]);
                if hub.ca.has_client_cert_in_dir(&host) {
                    hub.append_rule_hit(
                        id,
                        crate::session::RuleHit {
                            group_name: None,
                            line_no: 0,
                            verb: "client-cert".to_string(),
                        },
                    );
                }
                hub.set_error(id, reason.clone());
                let body_msg = format!("zniff: {reason}\n");
                synthetic_response(
                    &hub,
                    id,
                    StatusCode::BAD_GATEWAY,
                    "text/plain; charset=utf-8",
                    body_msg.into_bytes(),
                )
            };
            let res = if let Some(ctx) = client_ctx {
                CLIENT_CTX.scope(ctx, fut).await
            } else {
                fut.await
            };
            res.map_err(|e| io::Error::other(e.to_string()))
        }
    });
    let serve_res = if selected == b"h2" {
        hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(client_tls), service)
            .await
            .map_err(|e| anyhow!(e))
    } else {
        hyper::server::conn::http1::Builder::new()
            .preserve_header_case(true)
            .serve_connection(TokioIo::new(client_tls), service)
            .await
            .map_err(|e| anyhow!(e))
    };
    if !served.load(Ordering::Relaxed) {
        record_note(hub, host, port, protocol, reason.to_string());
    }
    serve_res
}

pub(super) async fn fail_client_cert_connect<S>(
    client: S,
    client_hello: Vec<u8>,
    host: &str,
    port: u16,
    alpn: &[Vec<u8>],
    err: anyhow::Error,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let reason = client_cert_load_reason(&err);
    let selected = if alpn.iter().any(|proto| proto == b"h2") {
        b"h2".to_vec()
    } else {
        b"http/1.1".to_vec()
    };
    let protocol = if selected == b"h2" {
        Protocol::Http2
    } else {
        Protocol::Http11
    };
    let config = match hub.server_config_for_host(host, &selected) {
        Ok(cfg) => cfg,
        Err(_) => {
            record_note(&hub, host, port, protocol, reason.clone());
            return Err(anyhow!(reason));
        }
    };
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    let rewound = Prefixed {
        prefix: client_hello,
        pos: 0,
        inner: client,
    };
    let client_tls = match timeout(hub.connect_timeout(), acceptor.accept(rewound)).await {
        Ok(Ok(tls)) => tls,
        Ok(Err(_)) | Err(_) => {
            record_note(&hub, host, port, protocol, reason.clone());
            return Err(anyhow!(reason));
        }
    };
    serve_client_cert_error_page(client_tls, host, port, &selected, protocol, &reason, &hub).await
}

pub(super) async fn intercept<S>(
    client: S,
    client_hello: Vec<u8>,
    origin: tokio_rustls::client::TlsStream<OriginStream>,
    target: TlsAcceptTarget<'_>,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let config = hub
        .server_config_for_host(target.host, &target.selected)
        .context("叶子证书")?;
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    let rewound = Prefixed {
        prefix: client_hello,
        pos: 0,
        inner: client,
    };
    let client_tls = match timeout(hub.connect_timeout(), acceptor.accept(rewound)).await {
        Ok(Ok(tls)) => tls,
        Ok(Err(err)) => {
            let reason = client_tls_reason(&err, target.host);
            record_note(
                &hub,
                target.host,
                target.port,
                Protocol::Http11,
                reason.clone(),
            );
            return Err(anyhow!(reason));
        }
        Err(_) => {
            record_note(
                &hub,
                target.host,
                target.port,
                Protocol::Http11,
                "客户端 TLS 超时".into(),
            );
            return Err(anyhow!("客户端 TLS 超时"));
        }
    };
    let host = target.host.to_string();
    if target.selected == b"h2" {
        serve_h2(client_tls, origin, host, target.port, target.conn_info, hub).await
    } else {
        match tunnel::peek_decrypted_http1(client_tls, target.port).await? {
            tunnel::DecryptedPeek::Eof => Ok(()),
            tunnel::DecryptedPeek::Http1(prefixed) => {
                serve_h1(prefixed, origin, host, target.port, target.conn_info, hub).await
            }
            tunnel::DecryptedPeek::NonHttp { stream, initial } => {
                tunnel::relay_observed_decrypted_tls(
                    stream,
                    origin,
                    initial,
                    &host,
                    target.port,
                    target.conn_info,
                    hub,
                )
                .await
            }
        }
    }
}

pub(super) fn server_name(host: &str) -> Result<ServerName<'static>> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        Ok(ServerName::IpAddress(ip.into()))
    } else {
        ServerName::try_from(host.to_string()).context("SNI")
    }
}

pub(super) async fn tunnel_after_hello<S>(
    client: &mut S,
    hello: Vec<u8>,
    host: &str,
    port: u16,
    hub: &Hub,
) -> Result<(u64, u64)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut origin = timeout(hub.connect_timeout(), dial(host, port, hub, true))
        .await
        .context("隧道连接源站超时")??;
    origin.set_nodelay(true).ok();
    origin.write_all(&hello).await?;
    copy_bidirectional(client, &mut origin).await
}
