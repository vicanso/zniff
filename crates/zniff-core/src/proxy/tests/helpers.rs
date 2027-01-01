use super::*;

pub(super) async fn socket_from(listener: TcpListener) -> TcpStream {
    listener.accept().await.unwrap().0
}

pub(super) fn test_origin_cert() -> (rcgen::Certificate, rcgen::Certificate, rcgen::KeyPair) {
    let origin_ca_key = rcgen::KeyPair::generate().unwrap();
    let mut origin_ca_params = rcgen::CertificateParams::default();
    origin_ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let mut origin_name = rcgen::DistinguishedName::new();
    origin_name.push(rcgen::DnType::CommonName, "origin-test");
    origin_ca_params.distinguished_name = origin_name;
    origin_ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    let origin_ca = origin_ca_params.self_signed(&origin_ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&origin_ca_params, &origin_ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    (origin_ca, origin_leaf, leaf_key)
}

pub(super) async fn read_http_head(tcp: &mut TcpStream) {
    let mut header = Vec::new();
    let mut byte = [0u8; 1];
    while !header.ends_with(b"\r\n\r\n") {
        let n = timeout(Duration::from_secs(5), tcp.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0, "代理没有回 CONNECT 响应");
        header.push(byte[0]);
        assert!(header.len() < 1024, "CONNECT 响应过长");
    }
    let header_text = String::from_utf8_lossy(&header);
    assert!(header_text.starts_with("HTTP/1.1 200"), "{header_text}");
}

pub(super) fn serve_one(proxy: TcpListener, hub: Arc<Hub>) {
    tokio::spawn(async move {
        let (socket, _) = proxy.accept().await.unwrap();
        let _ = handle_conn(socket, hub).await;
    });
}

pub(super) fn serve_proxy(proxy: TcpListener, hub: Arc<Hub>) {
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = proxy.accept().await else {
                break;
            };
            let hub = hub.clone();
            tokio::spawn(async move {
                let _ = handle_conn(socket, hub).await;
            });
        }
    });
}

pub(super) fn origin_tls_config(
    origin_ca: &rcgen::Certificate,
    origin_leaf: &rcgen::Certificate,
    leaf_key: &rcgen::KeyPair,
    alpn: Vec<Vec<u8>>,
) -> rustls::ServerConfig {
    let mut server = crate::tls_provider::tls_server_config_builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![origin_leaf.der().clone(), origin_ca.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
        .unwrap();
    server.alpn_protocols = alpn;
    server
}

pub(super) fn spawn_tls_sink(
    server: rustls::ServerConfig,
) -> (
    std::net::SocketAddr,
    tokio::sync::oneshot::Receiver<Vec<u8>>,
) {
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let origin = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    origin.set_nonblocking(true).unwrap();
    let addr = origin.local_addr().unwrap();
    let origin = TcpListener::from_std(origin).unwrap();
    tokio::spawn(async move {
        let Ok((sock, _)) = origin.accept().await else {
            return;
        };
        let Ok(mut tls) = acceptor.accept(sock).await else {
            return;
        };
        let mut seen = Vec::new();
        let _ = timeout(Duration::from_secs(3), tls.read_to_end(&mut seen)).await;
        let _ = seen_tx.send(seen);
    });
    (addr, seen_rx)
}

pub(super) async fn connect_mitm(
    proxy_addr: std::net::SocketAddr,
    origin_addr: std::net::SocketAddr,
    ca: &Ca,
    alpn: Vec<Vec<u8>>,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {origin_addr} HTTP/1.1\r\nHost: {origin_addr}\r\n\r\n");
    tcp.write_all(connect.as_bytes()).await.unwrap();
    read_http_head(&mut tcp).await;
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_config = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_config.alpn_protocols = alpn;
    timeout(
        Duration::from_secs(5),
        TlsConnector::from(Arc::new(client_config))
            .connect(ServerName::IpAddress(origin_addr.ip().into()), tcp),
    )
    .await
    .expect("客户端 TLS 超时")
    .expect("客户端 TLS")
}

pub(super) async fn spawn_h2_origin(
    server: rustls::ServerConfig,
) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server));
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_task = accepts.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = origin.accept().await else {
                break;
            };
            accepts_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(sock).await else {
                    return;
                };
                let service = hyper::service::service_fn(|req: Request<Incoming>| async move {
                    let body = format!("h2-{}", req.uri().path());
                    Ok::<_, std::convert::Infallible>(Response::new(http_body_util::Full::new(
                        Bytes::from(body),
                    )))
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    (origin_addr, accepts)
}

pub(super) async fn h2_client(
    ca: &Ca,
    proxy_addr: std::net::SocketAddr,
    origin_addr: std::net::SocketAddr,
) -> hyper::client::conn::http2::SendRequest<http_body_util::Full<Bytes>> {
    let tls = connect_mitm(proxy_addr, origin_addr, ca, vec![b"h2".to_vec()]).await;
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
    let (sender, connection) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, http_body_util::Full<Bytes>>(TokioIo::new(tls))
        .await
        .expect("客户端 HTTP/2");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    sender
}

pub(super) async fn h2_send(
    sender: &mut hyper::client::conn::http2::SendRequest<http_body_util::Full<Bytes>>,
    path: &str,
) -> (StatusCode, Bytes) {
    let req = Request::builder()
        .uri(path)
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();
    let response = timeout(Duration::from_secs(5), sender.send_request(req))
        .await
        .expect("HTTP/2 响应超时")
        .expect("HTTP/2 响应");
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    (status, body)
}

pub(super) async fn h2_get(
    ca: &Ca,
    proxy_addr: std::net::SocketAddr,
    origin_addr: std::net::SocketAddr,
    path: &str,
) -> (StatusCode, Bytes) {
    let tls = connect_mitm(proxy_addr, origin_addr, ca, vec![b"h2".to_vec()]).await;
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
    let (mut sender, connection) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
        .handshake::<_, http_body_util::Full<Bytes>>(TokioIo::new(tls))
        .await
        .expect("客户端 HTTP/2");
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let req = Request::builder()
        .uri(path)
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();
    let response = timeout(Duration::from_secs(5), sender.send_request(req))
        .await
        .expect("HTTP/2 响应超时")
        .expect("HTTP/2 响应");
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    (status, body)
}

pub(super) async fn read_h1_message(reader: &mut (impl AsyncRead + Unpin)) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = timeout(Duration::from_secs(5), reader.read(&mut byte))
            .await
            .expect("读超时")
            .expect("读失败");
        assert_ne!(n, 0, "连接提前关闭");
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        assert!(buf.len() < 16 * 1024, "头过长");
    }
    let head = String::from_utf8_lossy(&buf);
    let len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    let start = buf.len();
    buf.resize(start + len, 0);
    if len > 0 {
        timeout(Duration::from_secs(5), reader.read_exact(&mut buf[start..]))
            .await
            .expect("读 body 超时")
            .unwrap();
    }
    buf
}

use bytes::Bytes;
use http_body::{Body, Frame};
use std::pin::Pin;
use std::task::Poll;

pub(super) struct ChunkThenEnd {
    pub(super) pending: std::collections::VecDeque<Bytes>,
}

impl Body for ChunkThenEnd {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if let Some(chunk) = self.pending.pop_front() {
            return Poll::Ready(Some(Ok(Frame::data(chunk))));
        }
        // The caller stops once `is_end_stream` is true and never polls `None`.
        Poll::Pending
    }

    fn is_end_stream(&self) -> bool {
        self.pending.is_empty()
    }
}

pub(super) struct AlreadyEnded;

impl Body for AlreadyEnded {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Poll::Pending
    }

    fn is_end_stream(&self) -> bool {
        true
    }
}

pub(super) fn open_recorded(hub: &Hub) -> u64 {
    hub.with_session(|session| {
        session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "GET".into(),
            host: "example.com".into(),
            path: "/".into(),
            url: "https://example.com/".into(),
            request_headers: Vec::new(),
        })
    })
}

pub(super) fn poll_once<B>(body: &mut RecordingBody<B>)
where
    B: Body<Data = Bytes> + Unpin,
{
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let _ = Pin::new(body).poll_frame(&mut cx);
}

pub(super) async fn wait_paused_len(hub: &Hub, want: usize) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while hub.paused_queue_len() < want && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(
        hub.paused_queue_len(),
        want,
        "timed out waiting for paused_queue_len == {want}"
    );
}

pub(super) fn test_origin_cert_for_hosts(
    hosts: &[&str],
) -> (rcgen::Certificate, rcgen::Certificate, rcgen::KeyPair) {
    let origin_ca_key = rcgen::KeyPair::generate().unwrap();
    let mut origin_ca_params = rcgen::CertificateParams::default();
    origin_ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let mut origin_name = rcgen::DistinguishedName::new();
    origin_name.push(rcgen::DnType::CommonName, "origin-test");
    origin_ca_params.distinguished_name = origin_name;
    origin_ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    let origin_ca = origin_ca_params.self_signed(&origin_ca_key).unwrap();
    let issuer = rcgen::Issuer::from_params(&origin_ca_params, &origin_ca_key);
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let sans: Vec<String> = hosts.iter().map(|h| (*h).to_string()).collect();
    let mut leaf_params = rcgen::CertificateParams::new(sans).unwrap();
    leaf_params.is_ca = rcgen::IsCa::NoCa;
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    let origin_leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
    (origin_ca, origin_leaf, leaf_key)
}

pub(super) async fn wait_first_finished_flow(hub: &Hub) -> crate::session::Flow {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(flow) = hub.with_session(|s| {
            s.flows()
                .into_iter()
                .find(|flow| flow.finished_at.is_some())
        }) {
            return flow;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for finished flow in session"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

pub(super) async fn send_proxy_http_raw(proxy_addr: SocketAddr, req: &[u8]) -> String {
    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    client.write_all(req).await.unwrap();
    let mut resp = Vec::new();
    timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&resp).into_owned()
}

pub(super) async fn send_proxy_https_h1(
    proxy_addr: SocketAddr,
    ca: &Ca,
    host: &str,
    req: &[u8],
) -> String {
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    let connect = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n");
    sock.write_all(connect.as_bytes()).await.unwrap();
    read_http_head(&mut sock).await;
    let mut roots = RootCertStore::empty();
    roots.add(ca.cert_der()).unwrap();
    let mut client_cfg = crate::tls_provider::tls_client_config_builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = TlsConnector::from(Arc::new(client_cfg));
    let mut tls = connector
        .connect(ServerName::try_from(host.to_string()).unwrap(), sock)
        .await
        .unwrap();
    tls.write_all(req).await.unwrap();
    tls.flush().await.unwrap();
    let resp = read_h1_message(&mut tls).await;
    String::from_utf8_lossy(&resp).into_owned()
}

pub(super) fn hydrated_flows(hub: &Hub) -> Vec<crate::session::Flow> {
    hub.with_session(|s| {
        s.flows()
            .into_iter()
            .filter_map(|f| s.hydrated(f.id))
            .collect()
    })
}
