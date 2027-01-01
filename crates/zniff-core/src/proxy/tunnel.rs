//! Non-HTTP TCP and TLS passthrough tunnel detection, wire tracking, and bounded
//! 4 KB per-direction payload sampling without protocol decoding.

#[allow(unused_imports)]
use super::*;

use crate::session::{TUNNEL_NOTICE_NON_HTTP_TLS, TUNNEL_SAMPLE_CAP};

const DECRYPTED_PEEK_MAX: usize = 64;
const PLAIN_PEEK_STEP_TIMEOUT: Duration = Duration::from_millis(200);
const DECRYPTED_IDLE_TIMEOUT: Duration = Duration::from_millis(800);
const RELAY_BUF_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Http1Prefix {
    Http1,
    NeedMore,
    NotHttp1,
}

pub(super) struct ObservedTunnelSpec<'a> {
    pub method: &'a str,
    pub display_host: &'a str,
    pub dial_host: &'a str,
    pub port: u16,
    pub notice: &'a str,
    pub sample_cap: usize,
}

pub(super) enum DecryptedPeek<S> {
    Eof,
    Http1(Prefixed<S>),
    NonHttp { stream: S, initial: Vec<u8> },
}

pub(super) fn is_standard_https_port(port: u16) -> bool {
    matches!(port, 443 | 8443)
}

pub(super) fn client_hello_probe_timeout(port: u16, connect_timeout: Duration) -> Duration {
    if is_standard_https_port(port) {
        connect_timeout
    } else {
        Duration::from_secs(1)
    }
}

pub(super) fn is_http_alpn(proto: &[u8]) -> bool {
    proto.eq_ignore_ascii_case(b"http/1.1")
        || proto.eq_ignore_ascii_case(b"h2")
        || proto.eq_ignore_ascii_case(b"http/1.0")
}

pub(super) fn is_non_http_alpn_only(alpn: &[Vec<u8>]) -> bool {
    !alpn.is_empty() && !alpn.iter().any(|proto| is_http_alpn(proto))
}

pub(super) fn tunnel_notice_non_http_alpn(alpn: &[Vec<u8>]) -> String {
    let mut names = Vec::new();
    for raw in alpn.iter().take(3) {
        let clean: String = raw
            .iter()
            .copied()
            .filter(|&b| b.is_ascii_graphic() && !matches!(b, b'(' | b')'))
            .map(char::from)
            .collect();
        if !clean.is_empty() && !names.contains(&clean) {
            names.push(clean);
        }
    }
    let label = if names.is_empty() {
        "unknown".to_string()
    } else {
        names.join(", ")
    };
    format!("非 HTTP ALPN（{label}），已改为隧道")
}

fn classify_http1_prefix(buf: &[u8]) -> Http1Prefix {
    const METHODS: &[&[u8]] = &[
        b"GET ",
        b"POST ",
        b"PUT ",
        b"DELETE ",
        b"HEAD ",
        b"OPTIONS ",
        b"PATCH ",
        b"CONNECT ",
        b"TRACE ",
        b"PROPFIND ",
        b"PROPPATCH ",
        b"MKCOL ",
        b"COPY ",
        b"MOVE ",
        b"LOCK ",
        b"UNLOCK ",
        b"REPORT ",
    ];
    if buf.is_empty() {
        return Http1Prefix::NeedMore;
    }
    if METHODS.iter().any(|prefix| buf.starts_with(prefix)) {
        return Http1Prefix::Http1;
    }
    if METHODS
        .iter()
        .any(|prefix| buf.len() < prefix.len() && prefix.starts_with(buf))
    {
        return Http1Prefix::NeedMore;
    }
    Http1Prefix::NotHttp1
}

/// For `NotTls` connections, reads a short bounded follow-up chunk only when
/// initial bytes are a strict prefix of an HTTP/1.1 method (e.g. split `"G"` + `"ET /"`).
pub(super) async fn ensure_http1_or_raw<S>(client: &mut S, raw: &mut Vec<u8>) -> Result<bool>
where
    S: AsyncRead + Unpin,
{
    while classify_http1_prefix(raw) == Http1Prefix::NeedMore && raw.len() < DECRYPTED_PEEK_MAX {
        let mut chunk = [0u8; 64];
        let rem = DECRYPTED_PEEK_MAX - raw.len();
        match timeout(PLAIN_PEEK_STEP_TIMEOUT, client.read(&mut chunk[..rem])).await {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(n)) => raw.extend_from_slice(&chunk[..n]),
            Ok(Err(err)) => return Err(err.into()),
        }
    }
    Ok(classify_http1_prefix(raw) == Http1Prefix::Http1)
}

/// Peeks decrypted TLS client bytes to distinguish HTTP/1.1 from custom binary TLS payloads.
pub(super) async fn peek_decrypted_http1<S>(mut stream: S, port: u16) -> Result<DecryptedPeek<S>>
where
    S: AsyncRead + Unpin,
{
    let mut buf = Vec::with_capacity(DECRYPTED_PEEK_MAX);
    while buf.len() < DECRYPTED_PEEK_MAX {
        match classify_http1_prefix(&buf) {
            Http1Prefix::Http1 => {
                return Ok(DecryptedPeek::Http1(Prefixed {
                    prefix: buf,
                    pos: 0,
                    inner: stream,
                }));
            }
            Http1Prefix::NotHttp1 => {
                return Ok(DecryptedPeek::NonHttp {
                    stream,
                    initial: buf,
                });
            }
            Http1Prefix::NeedMore => {}
        }
        let mut chunk = [0u8; 64];
        let rem = DECRYPTED_PEEK_MAX - buf.len();
        match timeout(DECRYPTED_IDLE_TIMEOUT, stream.read(&mut chunk[..rem])).await {
            Ok(Ok(0)) => {
                if buf.is_empty() {
                    return Ok(DecryptedPeek::Eof);
                }
                break;
            }
            Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
            Ok(Err(err)) => {
                if buf.is_empty() {
                    return Err(err.into());
                }
                return Ok(DecryptedPeek::NonHttp {
                    stream,
                    initial: buf,
                });
            }
            Err(_) => {
                // Idle TLS preconnect sockets on standard HTTPS ports stay HTTP/1.1.
                if buf.is_empty() && is_standard_https_port(port) {
                    return Ok(DecryptedPeek::Http1(Prefixed {
                        prefix: Vec::new(),
                        pos: 0,
                        inner: stream,
                    }));
                }
                return Ok(DecryptedPeek::NonHttp {
                    stream,
                    initial: buf,
                });
            }
        }
    }
    if classify_http1_prefix(&buf) == Http1Prefix::Http1 {
        Ok(DecryptedPeek::Http1(Prefixed {
            prefix: buf,
            pos: 0,
            inner: stream,
        }))
    } else {
        Ok(DecryptedPeek::NonHttp {
            stream,
            initial: buf,
        })
    }
}

fn open_observed_tunnel(
    hub: &Hub,
    method: &str,
    host: &str,
    port: u16,
    notice: &str,
    conn_info: Option<crate::session::ConnInfo>,
) -> u64 {
    let authority = format!("{}:{port}", display_host(host));
    let id = hub.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: method.into(),
        host: host.to_string(),
        path: format!(":{port}"),
        url: authority,
        request_headers: Vec::new(),
    });
    if let Some(info) = conn_info {
        hub.set_conn_info(id, info);
    }
    hub.set_tunnel_notice(id, notice);
    id
}

pub(super) async fn run_observed_dialed_tunnel<S>(
    client: S,
    initial: Vec<u8>,
    spec: ObservedTunnelSpec<'_>,
    hub: Arc<Hub>,
) -> Result<(u64, u64)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let id = open_observed_tunnel(
        &hub,
        spec.method,
        spec.display_host,
        spec.port,
        spec.notice,
        None,
    );
    if hub.resolve_for_host(spec.dial_host).is_none() {
        hub.note_upstream_hit(id, spec.dial_host, "/");
    }
    let (origin, conn_info) = match timeout(
        hub.connect_timeout(),
        dial_timed(spec.dial_host, spec.port, &hub, true),
    )
    .await
    {
        Ok(Ok(res)) => res,
        Ok(Err(err)) => {
            hub.set_error(id, format!("隧道连接源站失败: {err}"));
            return Err(err);
        }
        Err(_) => {
            hub.set_error(id, "隧道连接源站失败: 连接源站超时");
            return Err(anyhow!("隧道连接源站超时"));
        }
    };
    origin.set_nodelay(true).ok();
    hub.set_conn_info(id, conn_info);
    relay_observed_streams(client, origin, initial, id, spec.sample_cap, &hub).await
}

pub(super) async fn relay_observed_decrypted_tls<C, O>(
    client: C,
    origin: O,
    initial: Vec<u8>,
    host: &str,
    port: u16,
    conn_info: crate::session::ConnInfo,
    hub: Arc<Hub>,
) -> Result<()>
where
    C: AsyncRead + AsyncWrite + Unpin,
    O: AsyncRead + AsyncWrite + Unpin,
{
    let id = open_observed_tunnel(
        &hub,
        "TLS",
        host,
        port,
        TUNNEL_NOTICE_NON_HTTP_TLS,
        Some(conn_info),
    );
    let _ = relay_observed_streams(client, origin, initial, id, TUNNEL_SAMPLE_CAP, &hub).await?;
    Ok(())
}

fn is_benign_tunnel_close(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
    )
}

async fn pump_half<R, W>(
    reader: &mut R,
    writer: &mut W,
    id: u64,
    direction: Direction,
    sample_cap: usize,
    hub: &Hub,
) -> io::Result<u64>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut total = 0_u64;
    let mut buf = [0u8; RELAY_BUF_BYTES];
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) => {
                let _ = writer.shutdown().await;
                return Ok(total);
            }
            Ok(n) => n,
            Err(err) if is_benign_tunnel_close(&err) => {
                let _ = writer.shutdown().await;
                return Ok(total);
            }
            Err(err) => return Err(err),
        };
        match writer.write_all(&buf[..n]).await {
            Ok(()) => {}
            Err(err) if is_benign_tunnel_close(&err) => return Ok(total),
            Err(err) => return Err(err),
        }
        total = total.saturating_add(n as u64);
        hub.record_tunnel_chunk(id, direction, &buf[..n], sample_cap);
        match writer.flush().await {
            Ok(()) => {}
            Err(err) if is_benign_tunnel_close(&err) => return Ok(total),
            Err(err) => return Err(err),
        }
    }
}

async fn relay_observed_streams<C, O>(
    client: C,
    mut origin: O,
    initial: Vec<u8>,
    id: u64,
    sample_cap: usize,
    hub: &Hub,
) -> Result<(u64, u64)>
where
    C: AsyncRead + AsyncWrite + Unpin,
    O: AsyncRead + AsyncWrite + Unpin,
{
    let initial_len = initial.len() as u64;
    if !initial.is_empty() {
        let write_res = async {
            origin.write_all(&initial).await?;
            origin.flush().await
        }
        .await;
        if let Err(err) = write_res {
            hub.record_tunnel_chunk(id, Direction::Request, &initial, sample_cap);
            hub.mark_finished(id);
            return Err(err.into());
        }
        hub.record_tunnel_chunk(id, Direction::Request, &initial, sample_cap);
    }
    let (mut client_r, mut client_w) = tokio::io::split(client);
    let (mut origin_r, mut origin_w) = tokio::io::split(origin);
    let res = tokio::try_join!(
        pump_half(
            &mut client_r,
            &mut origin_w,
            id,
            Direction::Request,
            sample_cap,
            hub,
        ),
        pump_half(
            &mut origin_r,
            &mut client_w,
            id,
            Direction::Response,
            sample_cap,
            hub,
        ),
    );
    hub.mark_finished(id);
    let (from_client, from_origin) = res?;
    Ok((initial_len.saturating_add(from_client), from_origin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http1_prefix_and_alpn_classifiers_cover_split_methods_and_non_http_alpns() {
        assert_eq!(classify_http1_prefix(b""), Http1Prefix::NeedMore);
        assert_eq!(classify_http1_prefix(b"G"), Http1Prefix::NeedMore);
        assert_eq!(classify_http1_prefix(b"GET"), Http1Prefix::NeedMore);
        assert_eq!(classify_http1_prefix(b"PROPF"), Http1Prefix::NeedMore);
        assert_eq!(classify_http1_prefix(b"GET "), Http1Prefix::Http1);
        assert_eq!(classify_http1_prefix(b"POST /x"), Http1Prefix::Http1);
        assert_eq!(classify_http1_prefix(b"PROPFIND /"), Http1Prefix::Http1);
        assert_eq!(
            classify_http1_prefix(b"\x00\x01PING"),
            Http1Prefix::NotHttp1
        );
        assert_eq!(classify_http1_prefix(b"SSH-2.0"), Http1Prefix::NotHttp1);

        assert!(!is_non_http_alpn_only(&[]));
        assert!(!is_non_http_alpn_only(&[
            b"h2".to_vec(),
            b"http/1.1".to_vec()
        ]));
        assert!(is_non_http_alpn_only(&[b"mqtt".to_vec()]));
        assert_eq!(
            tunnel_notice_non_http_alpn(&[b"mqtt".to_vec(), b"custom/1".to_vec()]),
            "非 HTTP ALPN（mqtt, custom/1），已改为隧道"
        );
        assert_eq!(
            crate::i18n::localize_error(
                crate::i18n::Lang::En,
                &tunnel_notice_non_http_alpn(&[b"mqtt".to_vec()])
            ),
            "Non-HTTP ALPN (mqtt), tunneled instead"
        );
    }

    #[test]
    fn peek_decrypted_http1_handles_split_http_raw_binary_and_port_idle() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // 1. Split HTTP/1.1 request ("P" + "OST /v1") resolves as Http1 without losing bytes.
            let (mut cw, mut sr) = tokio::io::duplex(128);
            tokio::spawn(async move {
                cw.write_all(b"P").await.unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
                cw.write_all(b"OST /v1 HTTP/1.1\r\n\r\n").await.unwrap();
            });
            match peek_decrypted_http1(&mut sr, 443).await.unwrap() {
                DecryptedPeek::Http1(mut prefixed) => {
                    let mut out = Vec::new();
                    prefixed.read_to_end(&mut out).await.unwrap();
                    assert_eq!(out, b"POST /v1 HTTP/1.1\r\n\r\n");
                }
                _ => panic!("expected Http1"),
            }

            // 2. Non-HTTP binary packet resolves immediately as NonHttp with full prefix preserved.
            let (mut cw2, mut sr2) = tokio::io::duplex(128);
            tokio::spawn(async move {
                cw2.write_all(&[0x10, 0x20, 0x00, 0x04, b'T', b'E', b'S', b'T'])
                    .await
                    .unwrap();
            });
            match peek_decrypted_http1(&mut sr2, 443).await.unwrap() {
                DecryptedPeek::NonHttp { initial, .. } => {
                    assert_eq!(
                        initial,
                        vec![0x10, 0x20, 0x00, 0x04, b'T', b'E', b'S', b'T']
                    );
                }
                _ => panic!("expected NonHttp"),
            }

            // 3. Port 443 idle stays Http1, whereas non-443/8443 idle switches to NonHttp.
            let (_cw3, sr3) = tokio::io::duplex(64);
            assert!(matches!(
                peek_decrypted_http1(sr3, 443).await.unwrap(),
                DecryptedPeek::Http1(_)
            ));
            let (_cw4, sr4) = tokio::io::duplex(64);
            assert!(matches!(
                peek_decrypted_http1(sr4, 9000).await.unwrap(),
                DecryptedPeek::NonHttp { initial, .. } if initial.is_empty()
            ));
        });
    }
}
