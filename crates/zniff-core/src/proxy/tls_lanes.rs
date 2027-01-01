#[allow(unused_imports)]
use super::*;

pub(super) type H1Sender = hyper::client::conn::http1::SendRequest<RecordingBody<Incoming>>;

pub(super) struct H2OriginConn {
    pub(super) sender: H2Sender,
    pub(super) generation: u64,
    pub(super) conn_info: crate::session::ConnInfo,
    pub(super) first_used: Arc<AtomicBool>,
}

pub(super) async fn handshake_h1<O>(origin: O) -> Result<H1Sender>
where
    O: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = hyper::client::conn::http1::Builder::new()
        .preserve_header_case(true)
        .handshake::<_, RecordingBody<Incoming>>(TokioIo::new(origin))
        .await
        .context("上游 HTTP/1.1")?;
    tokio::spawn(async move {
        if let Err(err) = connection.with_upgrades().await {
            log::debug!("上游 HTTP/1.1 连接结束: {err}");
        }
    });
    Ok(sender)
}

pub(super) async fn dial_h1(
    host: &str,
    port: u16,
    hub: &Hub,
) -> Result<(H1Sender, crate::session::ConnInfo)> {
    let (origin, _, conn_info) = timeout(
        hub.connect_timeout(),
        connect_origin(host, port, &[b"http/1.1".to_vec()], hub),
    )
    .await
    .context("连接源站超时")??;
    let sender = handshake_h1(origin).await?;
    Ok((sender, conn_info))
}

fn spawn_h1_lane_worker(
    mut sender: H1Sender,
    mut conn_info: crate::session::ConnInfo,
    host: String,
    port: u16,
    hub: Arc<Hub>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<H1Job>,
) {
    let initial_epoch = hub.origin_epoch.load(Ordering::Acquire);
    tokio::spawn(async move {
        let mut first = true;
        let mut broken = false;
        let mut lane_epoch = initial_epoch;
        while let Some(job) = rx.recv().await {
            let result = async {
                let mut pending = Some(job.req);
                for attempt in 0..2 {
                    let Some(req) = pending.take() else {
                        break;
                    };
                    let epoch_now = hub.origin_epoch.load(Ordering::Acquire);
                    if broken
                        || lane_epoch != epoch_now
                        || sender.is_closed()
                        || sender.ready().await.is_err()
                    {
                        let (next_sender, next_info) = dial_h1(&host, port, &hub).await?;
                        sender = next_sender;
                        conn_info = next_info;
                        first = true;
                        broken = false;
                        lane_epoch = hub.origin_epoch.load(Ordering::Acquire);
                        sender.ready().await.context("上游 HTTP/1.1 未就绪")?;
                    }
                    let info = if first {
                        first = false;
                        conn_info.clone()
                    } else {
                        conn_info.as_reused()
                    };
                    match sender.try_send_request(req).await {
                        Ok(resp) => return Ok((resp, info)),
                        Err(mut err) => {
                            broken = true;
                            pending = err.take_message();
                            if attempt == 0 && pending.is_some() {
                                continue;
                            }
                            return Err(
                                anyhow::Error::from(err.into_error()).context("上游 HTTP/1.1")
                            );
                        }
                    }
                }
                Err(anyhow!("上游 HTTP/1.1 未就绪"))
            }
            .await;
            let _ = job.reply.send(result);
        }
    });
}

pub(super) async fn serve_h1<C, O>(
    client: C,
    origin: O,
    host: String,
    port: u16,
    conn_info: crate::session::ConnInfo,
    hub: Arc<Hub>,
) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    O: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let sender = handshake_h1(origin).await?;
    // hyper 1.12's HTTP/1 SendRequest is not Clone. One task owns it and
    // redials the origin if an idle keep-alive connection was closed upstream.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<H1Job>();
    spawn_h1_lane_worker(sender, conn_info, host.clone(), port, hub.clone(), rx);
    let shared = H1Client { tx };
    let client_ctx = current_client_ctx();
    let service = hyper::service::service_fn(move |req| {
        let mut sender = shared.clone();
        let hub = hub.clone();
        let host = host.clone();
        let client_ctx = client_ctx.clone();
        async move {
            let fut = forward_request(
                &mut sender,
                req,
                hub,
                &host,
                port,
                "https",
                Protocol::Http11,
            );
            let res = if let Some(ctx) = client_ctx {
                CLIENT_CTX.scope(ctx, fut).await
            } else {
                fut.await
            };
            res.map_err(|err| io::Error::other(err.to_string()))
        }
    });
    hyper::server::conn::http1::Builder::new()
        .preserve_header_case(true)
        .serve_connection(TokioIo::new(client), service)
        .with_upgrades()
        .await
        .context("客户端 HTTP/1.1")?;
    Ok(())
}

pub(super) async fn handshake_h2<O>(
    origin: O,
    host: &str,
    port: u16,
    conn_info: crate::session::ConnInfo,
    hub: &Arc<Hub>,
) -> Result<(H2Sender, u64, crate::session::ConnInfo, Arc<AtomicBool>)>
where
    O: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, RecordingBody<Incoming>>(TokioIo::new(origin))
        .await
        .context("上游 HTTP/2")?;
    let (generation, first_used) =
        hub.store_h2((host.to_string(), port), sender.clone(), conn_info.clone());
    let hub = hub.clone();
    let key = (host.to_string(), port);
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            log::debug!("上游 HTTP/2 连接结束: {err}");
        }
        hub.drop_h2_generation(&key, generation);
    });
    Ok((sender, generation, conn_info, first_used))
}

/// Dials the origin offering only `h2`. A server that picks another protocol
/// is an error: this path does not fall back to HTTP/1.1.
pub(super) async fn dial_h2(
    host: &str,
    port: u16,
    hub: &Arc<Hub>,
) -> Result<(H2Sender, u64, crate::session::ConnInfo, Arc<AtomicBool>)> {
    let (origin, selected, conn_info) = timeout(
        hub.connect_timeout(),
        connect_origin(host, port, &[b"h2".to_vec()], hub),
    )
    .await
    .context("连接源站超时")??;
    if selected != b"h2" {
        anyhow::bail!("源站没有选择 HTTP/2");
    }
    handshake_h2(origin, host, port, conn_info, hub).await
}

pub(super) async fn serve_h2<C, O>(
    client: C,
    origin: O,
    host: String,
    port: u16,
    conn_info: crate::session::ConnInfo,
    hub: Arc<Hub>,
) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    O: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, generation, conn_info, first_used) =
        handshake_h2(origin, &host, port, conn_info, &hub).await?;
    serve_h2_sender(
        client,
        H2OriginConn {
            sender,
            generation,
            conn_info,
            first_used,
        },
        host,
        port,
        hub,
        TokioExecutor::new(),
    )
    .await
}

pub(super) async fn intercept_h2_pooled<S>(
    client: S,
    client_hello: Vec<u8>,
    origin: H2OriginConn,
    host: &str,
    port: u16,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let config = hub
        .server_config_for_host(host, b"h2")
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
            let reason = client_tls_reason(&err, host);
            record_note(&hub, host, port, Protocol::Http2, reason.clone());
            return Err(anyhow!(reason));
        }
        Err(_) => {
            record_note(&hub, host, port, Protocol::Http2, "客户端 TLS 超时".into());
            return Err(anyhow!("客户端 TLS 超时"));
        }
    };
    serve_h2_sender(
        client_tls,
        origin,
        host.to_string(),
        port,
        hub,
        TokioExecutor::new(),
    )
    .await
}

pub(super) async fn serve_h2_sender<C>(
    client: C,
    origin: H2OriginConn,
    host: String,
    port: u16,
    hub: Arc<Hub>,
    executor: TokioExecutor,
) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let shared = H2Lane {
        lane: Arc::new(tokio::sync::Mutex::new(LaneInner {
            sender: origin.sender,
            last_ok: Instant::now(),
            broken: false,
            generation: origin.generation,
            origin_epoch: hub.origin_epoch.load(Ordering::Acquire),
            conn_info: origin.conn_info,
            first_used: origin.first_used,
        })),
        hub: hub.clone(),
        host: host.clone(),
        port,
    };
    let client_ctx = current_client_ctx();
    let service = hyper::service::service_fn(move |req| {
        let mut lane = shared.clone();
        let hub = lane.hub.clone();
        let host = lane.host.clone();
        let client_ctx = client_ctx.clone();
        async move {
            let fut = forward_request(&mut lane, req, hub, &host, port, "https", Protocol::Http2);
            let res = if let Some(ctx) = client_ctx {
                CLIENT_CTX.scope(ctx, fut).await
            } else {
                fut.await
            };
            res.map_err(|err| io::Error::other(err.to_string()))
        }
    });
    hyper::server::conn::http2::Builder::new(executor)
        .serve_connection(TokioIo::new(client), service)
        .await
        .context("客户端 HTTP/2")?;
    Ok(())
}
