#[allow(unused_imports)]
use super::*;

pub(super) enum OriginStream {
    Tcp(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl OriginStream {
    pub(super) fn into_tcp(self) -> Option<TcpStream> {
        match self {
            Self::Tcp(stream) => Some(stream),
            Self::Tls(_) => None,
        }
    }

    pub(super) fn set_nodelay(&self, nodelay: bool) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_nodelay(nodelay),
            Self::Tls(_) => Ok(()),
        }
    }
}

impl AsyncRead for OriginStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(&mut **stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for OriginStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => std::pin::Pin::new(&mut **stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => std::pin::Pin::new(&mut **stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => std::pin::Pin::new(&mut **stream).poll_shutdown(cx),
        }
    }
}

pub(super) fn pool_key_for_upstream(
    host: &str,
    port: u16,
    resolve: Option<&(String, Option<u16>)>,
    upstream: Option<&Upstream>,
) -> (String, u16) {
    if let Some((target_host, port_override)) = resolve {
        return (
            format!("{}@{target_host}", host.to_ascii_lowercase()),
            port_override.unwrap_or(port),
        );
    }
    match upstream {
        Some(up) => {
            let kind = match up.kind {
                UpstreamKind::Http => "http",
                UpstreamKind::Https => "https",
                UpstreamKind::Socks5 { remote_dns: false } => "socks5",
                UpstreamKind::Socks5 { remote_dns: true } => "socks5h",
            };
            let auth = up.auth_header.as_deref().unwrap_or("");
            let p = match up.kind {
                UpstreamKind::Http | UpstreamKind::Https => up.port,
                UpstreamKind::Socks5 { .. } => port,
            };
            (
                format!("up@{kind}@{auth}@{}:{}@{host}:{port}", up.host, up.port),
                p,
            )
        }
        None => (format!("direct@{host}"), port),
    }
}

pub(super) fn pool_key(host: &str, port: u16, hub: &Hub) -> (String, u16) {
    let resolve = hub.resolve_for_host(host);
    let upstream = if resolve.is_some() {
        None
    } else {
        hub.upstream_for(host, "/")
    };
    pool_key_for_upstream(host, port, resolve.as_ref(), upstream.as_ref())
}

pub(super) async fn dial(host: &str, port: u16, hub: &Hub, tunnel: bool) -> Result<OriginStream> {
    Ok(dial_timed(host, port, hub, tunnel).await?.0)
}

async fn dial_https_proxy_tls(
    tcp: TcpStream,
    proxy_host: &str,
    hub: &Hub,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let mut cfg = hub.default_client_config.clone();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = super::tls_mitm::server_name(proxy_host)?;
    tokio_rustls::TlsConnector::from(Arc::new(cfg))
        .connect(name, tcp)
        .await
        .context("HTTPS 上游代理 TLS 握手失败")
}

async fn connect_http_upstream<S>(
    stream: &mut S,
    host: &str,
    port: u16,
    upstream: &Upstream,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let connect_authority = format!("{}:{port}", display_host(host));
    let auth_line = upstream
        .auth_header
        .as_deref()
        .map(|auth| format!("Proxy-Authorization: {auth}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "CONNECT {connect_authority} HTTP/1.1\r\nHost: {connect_authority}\r\n{auth_line}\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    let (head, rest) = read_header_block(stream).await?;
    let text = String::from_utf8_lossy(&head);
    let ok = text.starts_with("HTTP/1.1 200") || text.starts_with("HTTP/1.0 200");
    if !ok {
        anyhow::bail!(
            "上游代理拒绝 CONNECT: {}",
            text.lines().next().unwrap_or("").trim()
        );
    }
    if !rest.is_empty() {
        anyhow::bail!("上游 CONNECT 响应带了多余字节");
    }
    Ok(())
}

async fn dial_via_upstream(
    host: &str,
    port: u16,
    hub: &Hub,
    upstream: &Upstream,
    tunnel: bool,
) -> Result<(OriginStream, crate::session::ConnInfo)> {
    let mut info = crate::session::ConnInfo::default();
    let tcp_start = Instant::now();
    let mut stream = TcpStream::connect((upstream.host.as_str(), upstream.port))
        .await
        .context("连接上游代理")?;
    stream.set_nodelay(true).ok();
    if let Ok(peer) = stream.peer_addr() {
        info.server_addr = peer.to_string();
    }
    let origin = match upstream.kind {
        UpstreamKind::Http => {
            if tunnel {
                connect_http_upstream(&mut stream, host, port, upstream).await?;
            }
            OriginStream::Tcp(stream)
        }
        UpstreamKind::Https => {
            let mut tls_stream = dial_https_proxy_tls(stream, &upstream.host, hub).await?;
            if tunnel {
                connect_http_upstream(&mut tls_stream, host, port, upstream).await?;
            }
            OriginStream::Tls(Box::new(tls_stream))
        }
        UpstreamKind::Socks5 { remote_dns } => {
            super::socks5::socks5_handshake(
                &mut stream,
                host,
                port,
                remote_dns,
                upstream.socks5_auth.as_ref(),
            )
            .await?;
            OriginStream::Tcp(stream)
        }
    };
    info.tcp_ms = Some(tcp_start.elapsed().as_millis() as u64);
    Ok((origin, info))
}

pub(super) async fn dial_timed(
    host: &str,
    port: u16,
    hub: &Hub,
    tunnel: bool,
) -> Result<(OriginStream, crate::session::ConnInfo)> {
    let upstream = hub.upstream_for(host, "/");
    dial_timed_with_upstream(host, port, hub, upstream.as_ref(), tunnel).await
}

pub(super) async fn dial_timed_with_upstream(
    host: &str,
    port: u16,
    hub: &Hub,
    upstream: Option<&Upstream>,
    tunnel: bool,
) -> Result<(OriginStream, crate::session::ConnInfo)> {
    let resolved = hub.resolve_for_host(host);
    if resolved.is_none()
        && let Some(upstream) = upstream
    {
        return dial_via_upstream(host, port, hub, upstream, tunnel).await;
    }
    let mut info = crate::session::ConnInfo::default();
    let (dial_host, dial_port) = match resolved {
        Some((target_host, port_override)) => (target_host, port_override.unwrap_or(port)),
        None => (host.to_string(), port),
    };
    let clean_host = dial_host.trim().trim_matches(|ch| ch == '[' || ch == ']');
    let stream = if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
        let tcp_start = Instant::now();
        let s = TcpStream::connect((ip, dial_port)).await?;
        info.tcp_ms = Some(tcp_start.elapsed().as_millis() as u64);
        s
    } else {
        let dns_start = Instant::now();
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((clean_host, dial_port))
            .await?
            .collect();
        info.dns_ms = Some(dns_start.elapsed().as_millis() as u64);
        if addrs.is_empty() {
            anyhow::bail!("主机名没有解析到地址");
        }
        let tcp_start = Instant::now();
        let s = TcpStream::connect(&addrs[..]).await?;
        info.tcp_ms = Some(tcp_start.elapsed().as_millis() as u64);
        s
    };
    if let Ok(peer) = stream.peer_addr() {
        info.server_addr = peer.to_string();
    }
    stream.set_nodelay(true).ok();
    Ok((OriginStream::Tcp(stream), info))
}

pub(super) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    let max_len = left.len().max(right.len());
    for idx in 0..max_len {
        let a = left.get(idx).copied().unwrap_or(0);
        let b = right.get(idx).copied().unwrap_or(0);
        diff |= (a ^ b) as usize;
    }
    diff == 0
}

pub fn verify_basic_auth(expected_user_pass: &str, header_value: &str) -> bool {
    let trimmed = header_value.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let Some(scheme) = parts.next() else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return false;
    }
    let token = parts.next().unwrap_or("").trim();
    if token.is_empty() || token.len() > 2048 {
        return false;
    }
    let Some(decoded) = crate::session::base64_decode(token) else {
        return false;
    };
    constant_time_eq(&decoded, expected_user_pass.as_bytes())
}

pub(super) fn decode_percent_userinfo(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[idx + 1] as char).to_digit(16),
                (bytes[idx + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn parse_upstream(text: &str) -> Option<Upstream> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (kind, rest, default_port) = if let Some((scheme, after)) = text.split_once("://") {
        match scheme.to_ascii_lowercase().as_str() {
            "http" => (UpstreamKind::Http, after, 8080),
            "https" => (UpstreamKind::Https, after, 443),
            "socks5" => (UpstreamKind::Socks5 { remote_dns: false }, after, 1080),
            "socks5h" => (UpstreamKind::Socks5 { remote_dns: true }, after, 1080),
            _ => return None,
        }
    } else {
        (UpstreamKind::Http, text, 80)
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.is_empty() || authority.contains('?') || authority.contains('#') {
        return None;
    }
    let (auth_header, socks5_auth, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, hp)) if !userinfo.is_empty() => {
            let (u, p) = userinfo.split_once(':').unwrap_or((userinfo, ""));
            let user = decode_percent_userinfo(u);
            let pass = decode_percent_userinfo(p);
            match kind {
                UpstreamKind::Http | UpstreamKind::Https => {
                    let creds = format!("{user}:{pass}");
                    let encoded = crate::session::base64_encode(creds.as_bytes());
                    (Some(format!("Basic {encoded}")), None, hp)
                }
                UpstreamKind::Socks5 { .. } => (None, Some((user, pass)), hp),
            }
        }
        Some((_, hp)) => (None, None, hp),
        None => (None, None, authority),
    };
    if !host_port.starts_with('[') && host_port.matches(':').count() > 1 {
        return None;
    }
    let (host, port) = split_host_port(host_port, default_port).ok()?;
    if host.is_empty() || port == 0 {
        return None;
    }
    Some(Upstream {
        kind,
        host,
        port,
        auth_header,
        socks5_auth,
    })
}

pub(super) fn origin_dial_rules(rules: &[rules::Rule]) -> Vec<&rules::Rule> {
    rules
        .iter()
        .filter(|r| {
            matches!(
                r,
                rules::Rule::ClientCert { .. }
                    | rules::Rule::Resolve { .. }
                    | rules::Rule::Upstream { .. }
            )
        })
        .collect()
}

pub(super) async fn read_client_request_body<S>(
    client: &mut S,
    headers: &[(String, String)],
    has_expect: bool,
    hub: &Hub,
    id: u64,
) -> Result<Vec<u8>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let req_encoding = header_value(headers, "content-encoding");
    if let Some(len) = content_length(headers) {
        if len == 0 {
            return Ok(Vec::new());
        }
        if has_expect {
            client.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
        }
        let raw = read_exact(client, len).await?;
        note_decoded(hub, id, Direction::Request, &raw, req_encoding.as_deref());
        return Ok(raw);
    }
    if is_chunked(headers) {
        if has_expect {
            client.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
        }
        let mut out = Vec::new();
        loop {
            let size_line = read_line(client).await?;
            let text = String::from_utf8_lossy(&size_line);
            let size =
                usize::from_str_radix(text.trim().split(';').next().unwrap_or("0").trim(), 16)
                    .unwrap_or(0);
            if size == 0 {
                let _ = read_line(client).await?;
                break;
            }
            if out.len().saturating_add(size) > 64 * 1024 * 1024 {
                anyhow::bail!("映射请求分块 body 超过 64 MB");
            }
            out.extend(read_exact(client, size).await?);
            let _ = read_exact(client, 2).await?;
        }
        note_decoded(hub, id, Direction::Request, &out, req_encoding.as_deref());
        return Ok(out);
    }
    Ok(Vec::new())
}

pub(super) async fn drain_request<S>(
    client: &mut S,
    headers: &[(String, String)],
    hub: &Hub,
    id: u64,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if header_has_expect_100_continue(headers) {
        return Ok(());
    }
    let mut sink = tokio::io::sink();
    let encoding = header_value(headers, "content-encoding");
    let _ = copy_message_body(
        client,
        &mut sink,
        headers,
        hub,
        id,
        Direction::Request,
        encoding,
        None,
        false,
    )
    .await?;
    Ok(())
}

pub(super) async fn discard_request<S>(client: &mut S, headers: &[(String, String)]) -> Result<()>
where
    S: AsyncRead + Unpin,
{
    if header_has_expect_100_continue(headers) {
        return Ok(());
    }
    if let Some(length) = content_length(headers) {
        let mut left = length;
        let mut buf = vec![0u8; 16 * 1024];
        while left > 0 {
            let want = left.min(buf.len());
            let n = client.read(&mut buf[..want]).await?;
            if n == 0 {
                break;
            }
            left -= n;
        }
    } else if is_chunked(headers) {
        let mut buf = Vec::new();
        loop {
            let size_line = read_line(client).await?;
            let text = String::from_utf8_lossy(&size_line);
            let size =
                usize::from_str_radix(text.trim().split(';').next().unwrap_or("0").trim(), 16)
                    .unwrap_or(0);
            if size == 0 {
                let _ = read_line(client).await?;
                break;
            }
            if buf.is_empty() {
                buf.resize(16 * 1024, 0);
            }
            let mut left = size;
            while left > 0 {
                let want = left.min(buf.len());
                let n = client.read(&mut buf[..want]).await?;
                if n == 0 {
                    return Ok(());
                }
                left -= n;
            }
            let _ = read_exact(client, 2).await?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn write_mapped_file<S>(
    client: &mut S,
    hub: &Hub,
    id: u64,
    file: Option<&std::path::Path>,
    status: u16,
    response_ops: &[rules::HeaderOp],
    cors: bool,
    throttle_bps: Option<u64>,
) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    let Some(file) = file else {
        let mut headers = vec![("Content-Length".to_string(), "0".to_string())];
        if cors {
            rules::ensure_cors(&mut headers);
        }
        rules::apply_header_ops(&mut headers, response_ops);
        return write_static(
            client,
            hub,
            id,
            status,
            reason_phrase(status),
            &headers,
            &[],
        )
        .await;
    };
    match std::fs::read(file) {
        Ok(body) => {
            let kind = file_type(file);
            let mut headers = vec![
                ("Content-Type".to_string(), kind.to_string()),
                ("Content-Length".to_string(), body.len().to_string()),
            ];
            if cors {
                rules::ensure_cors(&mut headers);
            }
            rules::apply_header_ops(&mut headers, response_ops);
            write_static_throttled(
                client,
                hub,
                id,
                status,
                reason_phrase(status),
                &headers,
                &body,
                throttle_bps,
            )
            .await
        }
        Err(err) => {
            let body = format!("map-local 读不到文件: {err}");
            hub.set_error(id, body.clone());
            write_static(
                client,
                hub,
                id,
                502,
                "Bad Gateway",
                &[("Content-Type".into(), "text/plain".into())],
                body.as_bytes(),
            )
            .await
        }
    }
}

pub(super) async fn write_static<S>(
    client: &mut S,
    hub: &Hub,
    id: u64,
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    write_static_throttled(client, hub, id, status, reason, headers, body, None).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn write_static_throttled<S>(
    client: &mut S,
    hub: &Hub,
    id: u64,
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &[u8],
    throttle_bps: Option<u64>,
) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    write_static_for_method(
        client,
        hub,
        id,
        status,
        reason,
        headers,
        body,
        throttle_bps,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn write_static_for_method<S>(
    client: &mut S,
    hub: &Hub,
    id: u64,
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &[u8],
    throttle_bps: Option<u64>,
    omit_body: bool,
) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("connection") {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    client.write_all(head.as_bytes()).await?;
    if !omit_body {
        write_all_throttled(client, body, throttle_bps).await?;
    }
    let mut recorded = headers.to_vec();
    if !recorded
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-length"))
    {
        recorded.push(("Content-Length".into(), body.len().to_string()));
    }
    hub.set_response(id, status, recorded, None);
    if !omit_body && !body.is_empty() {
        hub.record_chunk(id, Direction::Response, body.len() as u64, body, None);
    }
    hub.mark_finished(id);
    Ok(())
}

pub(super) struct TlsExchangeTarget<'a> {
    pub(super) method: &'a str,
    pub(super) host: &'a str,
    pub(super) port: u16,
    pub(super) path: &'a str,
    pub(super) headers: &'a [(String, String)],
    pub(super) body: &'a [u8],
}

pub(super) struct TlsExchangeOpts<'a> {
    pub(super) dial_override: Option<(&'a str, u16)>,
    pub(super) force_close_client: bool,
    pub(super) plan: &'a rules::Effect,
    pub(super) break_response: Option<&'a rules::BreakCondition>,
    pub(super) throttle_up_bps: Option<u64>,
    pub(super) throttle_down_bps: Option<u64>,
    pub(super) flow_now_ms: u64,
}

fn build_tls_outbound_request(target: &TlsExchangeTarget<'_>, websocket: bool) -> String {
    let mut outbound = format!("{} {} HTTP/1.1\r\n", target.method, target.path);
    let mut has_host = false;
    for (name, value) in target.headers {
        if name.eq_ignore_ascii_case("proxy-connection")
            || (!websocket
                && (name.eq_ignore_ascii_case("content-length")
                    || name.eq_ignore_ascii_case("transfer-encoding")))
            || (websocket && name.eq_ignore_ascii_case("sec-websocket-extensions"))
        {
            continue;
        }
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
        }
        outbound.push_str(name);
        outbound.push_str(": ");
        outbound.push_str(value);
        outbound.push_str("\r\n");
    }
    if !has_host {
        outbound.push_str(&format!(
            "Host: {}\r\n",
            display_authority(target.host, target.port, "https")
        ));
    }
    if websocket {
        outbound.push_str("\r\n");
    } else {
        outbound.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            target.body.len()
        ));
    }
    outbound
}

pub(super) async fn exchange_tls<S>(
    client: &mut S,
    hub: &Hub,
    id: u64,
    target: TlsExchangeTarget<'_>,
    opts: TlsExchangeOpts<'_>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let method = target.method;
    let host = target.host;
    let port = target.port;
    let path = target.path;
    let headers = target.headers;
    let body = target.body;
    let plan = opts.plan;
    let break_response = opts.break_response;
    let throttle_up_bps = opts.throttle_up_bps;
    let throttle_down_bps = opts.throttle_down_bps;
    let flow_now_ms = opts.flow_now_ms;
    let (dial_host, dial_port) = opts.dial_override.unwrap_or((host, port));
    let (mut origin, _, conn_info) =
        connect_origin_with_dial(host, dial_host, dial_port, &[b"http/1.1".to_vec()], hub).await?;
    hub.set_conn_info(id, conn_info);
    let websocket = header_is_websocket(headers);
    let outbound = build_tls_outbound_request(&target, websocket);
    origin.write_all(outbound.as_bytes()).await?;
    if !body.is_empty() {
        write_all_throttled(&mut origin, body, throttle_up_bps).await?;
        if !hub.has_request_bytes(id) {
            hub.add_transfer(id, Direction::Request, body.len() as u64);
        }
    }
    let resp_timeout = hub.response_header_timeout();
    let (mut resp_bytes, mut resp_rest) =
        read_header_block_with_timeout(&mut origin, resp_timeout).await?;
    let mut resp = parse_head(&resp_bytes)?;
    let (mut status, mut reason) = status_and_reason(&resp.start);
    let mut interim_count = 0;
    while (100..=199).contains(&status) && status != 101 {
        interim_count += 1;
        if interim_count > 16 {
            anyhow::bail!("过多 1xx 中间响应");
        }
        client.write_all(&resp_bytes).await?;
        let (next_bytes, next_rest) =
            read_header_block_prefixed_with_timeout(&mut origin, resp_rest, resp_timeout).await?;
        resp_bytes = next_bytes;
        resp_rest = next_rest;
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    if websocket {
        resp_bytes = strip_ws_extension(&resp_bytes);
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    let mut resp_headers = resp.headers.clone();
    if status == 101 && websocket {
        hub.set_response(id, status, resp_headers, None);
        hub.mark_protocol(id, Protocol::WebSocket);
        client.write_all(&resp_bytes).await?;
        let copied = copy_with_messages(client, &mut origin, hub, id, &resp_rest).await;
        hub.mark_finished(id);
        copied?;
        return Ok(());
    }
    if !plan.response_delay.is_zero() && !websocket {
        tokio::time::sleep(plan.response_delay).await;
    }
    let expanded_res = expand_header_ops_for_flow(
        &plan.response_headers,
        &crate::rule_vars::VarContext {
            method,
            host,
            target: path,
            headers: &resp_headers,
            body: &[],
            status: Some(status),
            now_ms: flow_now_ms,
        },
        false,
    );
    rules::apply_header_ops(&mut resp_headers, &expanded_res);
    if plan.cors {
        rules::ensure_cors(&mut resp_headers);
    }
    hub.set_response(id, status, resp_headers.clone(), None);
    let has_resp_hooks = plan.hooks.iter().any(|h| h.phase.runs_response())
        || hub.has_response_interceptors(host, path);
    let no_resp_body = response_has_no_body(method, status);
    let mut origin = Prefixed {
        prefix: resp_rest,
        pos: 0,
        inner: origin,
    };
    let resp_cap = hub.limits().body_cap;
    if break_response.is_none()
        && !hub.is_memory_pressure_active()
        && (has_resp_hooks
            || (!no_resp_body
                && (!plan.response_replaces.is_empty() || !plan.response_json_ops.is_empty())))
    {
        let buffered_resp = if no_resp_body {
            Some((Vec::new(), Vec::new()))
        } else if let Some(len) = content_length(&resp_headers) {
            if len > resp_cap {
                hub.append_comment(id, "[rule skipped: body > 1MB]");
                None
            } else {
                Some((read_exact(&mut origin, len).await?, Vec::new()))
            }
        } else if is_chunked(&resp_headers) {
            match read_chunked_limited(&mut origin, resp_cap).await? {
                LimitedRead::Whole {
                    bytes: raw,
                    trailers,
                } => Some((raw, trailers)),
                LimitedRead::Overflow { wire_prefix } => {
                    origin.rewind(wire_prefix);
                    hub.append_comment(id, "[rule skipped: body > 1MB]");
                    None
                }
            }
        } else {
            match read_eof_limited(&mut origin, resp_cap).await? {
                LimitedRead::Whole {
                    bytes: raw,
                    trailers,
                } => Some((raw, trailers)),
                LimitedRead::Overflow { wire_prefix } => {
                    origin.rewind(wire_prefix);
                    hub.append_comment(id, "[rule skipped: body > 1MB]");
                    None
                }
            }
        };
        if let Some((raw, trailers)) = buffered_resp {
            let encoding = header_value(&resp_headers, "content-encoding");
            let mut next_body = if !raw.is_empty() {
                rewrite_body(
                    hub,
                    id,
                    &raw,
                    encoding.as_deref(),
                    &plan.response_replaces,
                    &plan.response_json_ops,
                    Some((method, host, path, &resp_headers, Some(status), flow_now_ms)),
                )
            } else {
                None
            };
            if has_resp_hooks {
                let flow_url = format!("https://{}{path}", display_authority(host, port, "https"));
                let (mutated_body, head_changed) = apply_response_hooks(
                    hub,
                    id,
                    &plan.hooks,
                    method,
                    &flow_url,
                    &raw,
                    encoding.as_deref(),
                    next_body,
                    &mut status,
                    &mut resp_headers,
                )
                .await;
                next_body = mutated_body;
                if head_changed {
                    reason = reason_phrase(status).to_string();
                }
            }
            if let Some(next) = next_body {
                resp_headers.retain(|(name, _)| {
                    !name.eq_ignore_ascii_case("content-encoding")
                        && !name.eq_ignore_ascii_case("transfer-encoding")
                        && !name.eq_ignore_ascii_case("content-length")
                });
                resp_headers.push(("Content-Length".into(), next.len().to_string()));
                hub.replace_response(id, status, resp_headers.clone(), next.clone());
                if !trailers.is_empty() {
                    hub.record_trailers(id, trailers.clone());
                }
                if !next.is_empty() {
                    hub.add_transfer(id, Direction::Response, next.len() as u64);
                }
                write_bytes_with_trailers(
                    client,
                    status,
                    &reason,
                    &wire_response_headers(&resp_headers, status, opts.force_close_client),
                    &next,
                    &trailers,
                    throttle_down_bps,
                )
                .await?;
                hub.mark_finished(id);
                return Ok(());
            }
            resp_headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("transfer-encoding")
                    && !name.eq_ignore_ascii_case("content-length")
            });
            if trailers.is_empty() {
                resp_headers.push(("Content-Length".into(), raw.len().to_string()));
            }
            hub.replace_response_head(id, status, resp_headers.clone());
            if !trailers.is_empty() {
                hub.record_trailers(id, trailers.clone());
            }
            write_bytes_with_trailers(
                client,
                status,
                &reason,
                &wire_response_headers(&resp_headers, status, opts.force_close_client),
                &raw,
                &trailers,
                throttle_down_bps,
            )
            .await?;
            note_decoded(hub, id, Direction::Response, &raw, encoding.as_deref());
            hub.mark_finished(id);
            return Ok(());
        }
    }
    if let Some(cond) = break_response
        && cond.matches_headers(&resp_headers)
    {
        match read_capped_body_with_trailers(&mut origin, &resp_headers, resp_cap, no_resp_body)
            .await
        {
            Ok(Some((resp_body, trailers))) => {
                let encoding = header_value(&resp_headers, "content-encoding");
                let decoded = if !resp_body.is_empty() {
                    note_decoded(
                        hub,
                        id,
                        Direction::Response,
                        &resp_body,
                        encoding.as_deref(),
                    )
                } else {
                    Vec::new()
                };
                let body_matched = if cond.needs_body() {
                    cond.matches_body(&decoded)
                } else {
                    true
                };
                if !body_matched {
                    if !trailers.is_empty() {
                        hub.record_trailers(id, trailers.clone());
                    }
                    write_bytes_with_trailers(
                        client,
                        status,
                        reason_phrase(status),
                        &wire_response_headers(&resp_headers, status, opts.force_close_client),
                        &resp_body,
                        &trailers,
                        throttle_down_bps,
                    )
                    .await?;
                    hub.mark_finished(id);
                    return Ok(());
                }
                let decision = hub.wait_break(id, BreakSide::Response).await;
                if decision.drop {
                    hub.clear_response(id);
                    hub.set_error(id, "断点丢弃");
                    hub.mark_finished(id);
                    let _ = client.shutdown().await;
                    return Ok(());
                }
                let mut next_headers = decision.headers.unwrap_or(resp_headers);
                let replaced_body = decision.body.is_some();
                let had_original_body = !resp_body.is_empty();
                let next_body = decision.body.unwrap_or(resp_body);
                if replaced_body {
                    next_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
                }
                if let Some(code) = decision.status {
                    status = code;
                }
                let reason = reason_phrase(status);
                let active_trailers = if replaced_body { Vec::new() } else { trailers };
                if replaced_body {
                    hub.replace_response(id, status, next_headers.clone(), next_body.clone());
                    if !had_original_body && !next_body.is_empty() {
                        hub.add_transfer(id, Direction::Response, next_body.len() as u64);
                    }
                } else {
                    hub.replace_response_head(id, status, next_headers.clone());
                    if !active_trailers.is_empty() {
                        hub.record_trailers(id, active_trailers.clone());
                    }
                }
                write_bytes_with_trailers(
                    client,
                    status,
                    reason,
                    &wire_response_headers(&next_headers, status, opts.force_close_client),
                    &next_body,
                    &active_trailers,
                    throttle_down_bps,
                )
                .await?;
                hub.mark_finished(id);
                return Ok(());
            }
            Ok(None) => {
                hub.set_error(id, "响应断点跳过，body 超过 1 MB");
            }
            Err(err) => {
                let text = format!("响应断点读 body 失败: {err}");
                hub.set_error(id, text.clone());
                write_static(
                    client,
                    hub,
                    id,
                    502,
                    "Bad Gateway",
                    &[("Content-Type".into(), "text/plain".into())],
                    text.as_bytes(),
                )
                .await?;
                return Ok(());
            }
        }
    }
    let head = render_response_head(
        status,
        &reason,
        &wire_response_headers(&resp_headers, status, opts.force_close_client),
    );
    client.write_all(head.as_bytes()).await?;
    let _ = copy_message_body(
        &mut origin,
        client,
        &resp_headers,
        hub,
        id,
        Direction::Response,
        header_value(&resp_headers, "content-encoding"),
        throttle_down_bps,
        no_resp_body,
    )
    .await?;
    hub.mark_finished(id);
    Ok(())
}
