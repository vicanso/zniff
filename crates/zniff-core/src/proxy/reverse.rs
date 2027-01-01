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
        if hub.set_error_if_unset(id, &msg) {
            let _ = write_plain_reply(&mut socket, 502, "Bad Gateway", &msg, omit_body).await;
        }
    }
    res
}

#[cfg(test)]
#[path = "reverse_tests.rs"]
mod tests;
