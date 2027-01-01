//! Inbound RFC 1928 / RFC 1929 SOCKS5 server sharing zniff's capture listener.

#[allow(unused_imports)]
use super::*;

const SOCKS5_VERSION: u8 = 0x05;
const AUTH_NONE: u8 = 0x00;
const AUTH_USER_PASS: u8 = 0x02;
const AUTH_NO_ACCEPTABLE: u8 = 0xFF;
const USERPASS_VERSION: u8 = 0x01;
const USERPASS_OK: u8 = 0x00;
const USERPASS_FAIL: u8 = 0x01;

const CMD_CONNECT: u8 = 0x01;
const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;

const REP_SUCCEEDED: u8 = 0x00;
const REP_GENERAL_FAILURE: u8 = 0x01;
const REP_NOT_ALLOWED: u8 = 0x02;
const REP_CMD_NOT_SUPPORTED: u8 = 0x07;
const REP_ATYP_NOT_SUPPORTED: u8 = 0x08;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Socks5Target {
    host: String,
    port: u16,
}

/// Handles an inbound SOCKS5 connection after `handle_conn_inner` consumed the
/// leading `0x05` version byte, then delegates the established stream to `mitm_connect`.
pub(super) async fn handle_socks5_inbound(mut socket: TcpStream, hub: Arc<Hub>) -> Result<()> {
    let local_addr = socket.local_addr().ok();
    let target = timeout(
        hub.connect_timeout(),
        handshake_socks5_stream(&mut socket, true, local_addr, &hub),
    )
    .await
    .map_err(|_| anyhow!("SOCKS5 握手超时"))??;
    mitm_connect(socket, &target.host, target.port, hub).await
}

async fn handshake_socks5_stream<S>(
    stream: &mut S,
    version_consumed: bool,
    bound_addr: Option<SocketAddr>,
    hub: &Hub,
) -> Result<Socks5Target>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    negotiate_inbound_method(stream, version_consumed, hub).await?;
    let target = read_connect_request(stream).await?;
    if !is_tls_probe_host(&target.host) && !hub.host_allowed(&target.host) {
        hub.record_allow_denied(&target.host);
        let _ = send_reply(stream, REP_NOT_ALLOWED, bound_addr).await;
        anyhow::bail!("主机不在允许名单中: {}", target.host);
    }
    send_reply(stream, REP_SUCCEEDED, bound_addr).await?;
    Ok(target)
}

async fn negotiate_inbound_method<S>(
    stream: &mut S,
    version_consumed: bool,
    hub: &Hub,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if !version_consumed {
        let mut ver = [0_u8; 1];
        stream
            .read_exact(&mut ver)
            .await
            .context("读取 SOCKS5 版本失败")?;
        if ver[0] != SOCKS5_VERSION {
            anyhow::bail!("无效的 SOCKS5 版本号: {:#x}", ver[0]);
        }
    }
    let mut nmethods = [0_u8; 1];
    stream
        .read_exact(&mut nmethods)
        .await
        .context("读取 SOCKS5 认证方式数量失败")?;
    if nmethods[0] == 0 {
        let _ = stream
            .write_all(&[SOCKS5_VERSION, AUTH_NO_ACCEPTABLE])
            .await;
        let _ = stream.flush().await;
        anyhow::bail!("SOCKS5 客户端未提供认证方式");
    }
    let mut methods = vec![0_u8; nmethods[0] as usize];
    stream
        .read_exact(&mut methods)
        .await
        .context("读取 SOCKS5 认证方式列表失败")?;

    if hub.requires_proxy_auth() {
        if !methods.contains(&AUTH_USER_PASS) {
            let _ = stream
                .write_all(&[SOCKS5_VERSION, AUTH_NO_ACCEPTABLE])
                .await;
            let _ = stream.flush().await;
            anyhow::bail!("SOCKS5 客户端未提供用户名密码认证");
        }
        stream
            .write_all(&[SOCKS5_VERSION, AUTH_USER_PASS])
            .await
            .context("发送 SOCKS5 认证方式选择失败")?;
        stream.flush().await?;
        authenticate_user_pass(stream, hub).await
    } else {
        if !methods.contains(&AUTH_NONE) {
            let _ = stream
                .write_all(&[SOCKS5_VERSION, AUTH_NO_ACCEPTABLE])
                .await;
            let _ = stream.flush().await;
            anyhow::bail!("SOCKS5 客户端未提供无认证方式");
        }
        stream
            .write_all(&[SOCKS5_VERSION, AUTH_NONE])
            .await
            .context("发送 SOCKS5 无认证响应失败")?;
        stream.flush().await?;
        Ok(())
    }
}

async fn authenticate_user_pass<S>(stream: &mut S, hub: &Hub) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut head = [0_u8; 2];
    stream
        .read_exact(&mut head)
        .await
        .context("读取 SOCKS5 用户名密码认证头失败")?;
    if head[0] != USERPASS_VERSION {
        let _ = stream.write_all(&[USERPASS_VERSION, USERPASS_FAIL]).await;
        let _ = stream.flush().await;
        anyhow::bail!("SOCKS5 认证子协议版本无效: {:#x}", head[0]);
    }
    let mut user = vec![0_u8; head[1] as usize];
    stream
        .read_exact(&mut user)
        .await
        .context("读取 SOCKS5 用户名失败")?;
    let mut plen = [0_u8; 1];
    stream
        .read_exact(&mut plen)
        .await
        .context("读取 SOCKS5 密码长度失败")?;
    let mut pass = vec![0_u8; plen[0] as usize];
    stream
        .read_exact(&mut pass)
        .await
        .context("读取 SOCKS5 密码失败")?;

    if !hub.verify_proxy_user_pass(&user, &pass) {
        let _ = stream.write_all(&[USERPASS_VERSION, USERPASS_FAIL]).await;
        let _ = stream.flush().await;
        anyhow::bail!("SOCKS5 用户名或密码认证失败");
    }
    stream
        .write_all(&[USERPASS_VERSION, USERPASS_OK])
        .await
        .context("发送 SOCKS5 认证成功响应失败")?;
    stream.flush().await?;
    Ok(())
}

async fn read_connect_request<S>(stream: &mut S) -> Result<Socks5Target>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut req = [0_u8; 4];
    stream
        .read_exact(&mut req)
        .await
        .context("读取 SOCKS5 CONNECT 请求头失败")?;
    if req[0] != SOCKS5_VERSION {
        let _ = send_reply(stream, REP_GENERAL_FAILURE, None).await;
        anyhow::bail!("SOCKS5 请求版本号无效: {:#x}", req[0]);
    }
    if req[1] != CMD_CONNECT {
        let _ = send_reply(stream, REP_CMD_NOT_SUPPORTED, None).await;
        anyhow::bail!("不支持的 SOCKS5 命令: {:#x}", req[1]);
    }
    let host = match req[3] {
        ATYP_IPV4 => {
            let mut ip = [0_u8; 4];
            stream
                .read_exact(&mut ip)
                .await
                .context("读取 SOCKS5 IPv4 目标地址失败")?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        ATYP_DOMAIN => parse_domain_target(stream).await?,
        ATYP_IPV6 => {
            let mut ip = [0_u8; 16];
            stream
                .read_exact(&mut ip)
                .await
                .context("读取 SOCKS5 IPv6 目标地址失败")?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        other => {
            let _ = send_reply(stream, REP_ATYP_NOT_SUPPORTED, None).await;
            anyhow::bail!("不支持的 SOCKS5 地址类型: {other:#x}");
        }
    };
    let mut port_be = [0_u8; 2];
    stream
        .read_exact(&mut port_be)
        .await
        .context("读取 SOCKS5 目标端口失败")?;
    let port = u16::from_be_bytes(port_be);
    if port == 0 {
        let _ = send_reply(stream, REP_GENERAL_FAILURE, None).await;
        anyhow::bail!("SOCKS5 目标端口不能为 0");
    }
    Ok(Socks5Target { host, port })
}

async fn parse_domain_target<S>(stream: &mut S) -> Result<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut len = [0_u8; 1];
    stream
        .read_exact(&mut len)
        .await
        .context("读取 SOCKS5 目标域名长度失败")?;
    if len[0] == 0 {
        let _ = send_reply(stream, REP_ATYP_NOT_SUPPORTED, None).await;
        anyhow::bail!("SOCKS5 目标域名为空");
    }
    let mut domain = vec![0_u8; len[0] as usize];
    stream
        .read_exact(&mut domain)
        .await
        .context("读取 SOCKS5 目标域名失败")?;
    let Ok(raw) = String::from_utf8(domain) else {
        let _ = send_reply(stream, REP_GENERAL_FAILURE, None).await;
        anyhow::bail!("SOCKS5 目标域名不是有效的 UTF-8");
    };
    let clean = raw.trim_matches(|ch| ch == '[' || ch == ']');
    if clean.is_empty() || clean.bytes().any(|b| b <= b' ' || b == 0x7f) {
        let _ = send_reply(stream, REP_GENERAL_FAILURE, None).await;
        anyhow::bail!("SOCKS5 目标域名包含非法字符");
    }
    Ok(clean.to_string())
}

async fn send_reply<S>(stream: &mut S, rep: u8, bound_addr: Option<SocketAddr>) -> Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(22);
    buf.extend_from_slice(&[SOCKS5_VERSION, rep, 0x00]);
    if rep == REP_SUCCEEDED
        && let Some(addr) = bound_addr
    {
        match addr.ip() {
            std::net::IpAddr::V4(v4) => {
                buf.push(ATYP_IPV4);
                buf.extend_from_slice(&v4.octets());
            }
            std::net::IpAddr::V6(v6) => {
                buf.push(ATYP_IPV6);
                buf.extend_from_slice(&v6.octets());
            }
        }
        buf.extend_from_slice(&addr.port().to_be_bytes());
    } else {
        buf.push(ATYP_IPV4);
        buf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    }
    stream
        .write_all(&buf)
        .await
        .context("发送 SOCKS5 响应失败")?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn test_hub(label: &str) -> (std::path::PathBuf, Arc<Hub>) {
        let dir = std::env::temp_dir().join(format!("zniff-s5in-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        (dir, Arc::new(Hub::new(ca).unwrap()))
    }

    #[tokio::test]
    async fn greeting_rejects_bad_version_and_mismatched_auth_methods() {
        let (dir, hub) = test_hub("auth");
        // Non-SOCKS5 version fails before reply when version is read here.
        let (mut client, mut server) = tokio::io::duplex(64);
        client.write_all(&[0x04, 0x01, 0x00]).await.unwrap();
        let err = handshake_socks5_stream(&mut server, false, None, &hub)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("版本号"), "{err}");

        // Auth required: client offering only No-Auth gets 0xFF.
        hub.set_proxy_auth("alice:s@cret");
        let (mut client, mut server) = tokio::io::duplex(64);
        client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        assert!(
            handshake_socks5_stream(&mut server, false, None, &hub)
                .await
                .is_err()
        );
        let mut reply = [0_u8; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [0x05, 0xFF]);

        // Wrong password gets RFC 1929 failure [0x01, 0x01].
        let (mut client, mut server) = tokio::io::duplex(128);
        let task = tokio::spawn(async move {
            handshake_socks5_stream(&mut server, false, None, &hub)
                .await
                .unwrap_err()
        });
        client.write_all(&[0x05, 0x02, 0x00, 0x02]).await.unwrap();
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, [0x05, 0x02]);
        client.write_all(b"\x01\x05alice\x05wrong").await.unwrap();
        let mut auth_reply = [0_u8; 2];
        client.read_exact(&mut auth_reply).await.unwrap();
        assert_eq!(auth_reply, [0x01, 0x01]);
        let err = task.await.unwrap();
        assert!(err.to_string().contains("认证失败"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn parses_ipv4_domain_ipv6_and_rejects_unsupported_cmd_and_allow_hosts() {
        let (dir, hub) = test_hub("targets");

        // Unsupported BIND (0x02) -> reply 0x07.
        let (mut client, mut server) = tokio::io::duplex(64);
        client
            .write_all(&[
                0x05, 0x01, 0x00, 0x05, 0x02, 0x00, 0x01, 127, 0, 0, 1, 0, 80,
            ])
            .await
            .unwrap();
        assert!(
            handshake_socks5_stream(&mut server, false, None, &hub)
                .await
                .is_err()
        );
        let mut greeting = [0_u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [0x05, 0x00]);
        let mut rep = [0_u8; 10];
        client.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep, [0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);

        // IPv6 ATYP=0x04 with bound IPv6 address returns 22-byte reply.
        let bound_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8877);
        let (mut client, mut server) = tokio::io::duplex(128);
        let mut req = vec![0x05, 0x01, 0x00, 0x05, 0x01, 0x00, 0x04];
        req.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        req.extend_from_slice(&8443_u16.to_be_bytes());
        client.write_all(&req).await.unwrap();
        let target = handshake_socks5_stream(&mut server, false, Some(bound_v6), &hub)
            .await
            .unwrap();
        assert_eq!(
            target,
            Socks5Target {
                host: "::1".into(),
                port: 8443
            }
        );
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [0x05, 0x00]);
        let mut rep_v6 = [0_u8; 22];
        client.read_exact(&mut rep_v6).await.unwrap();
        assert_eq!(&rep_v6[..4], &[0x05, 0x00, 0x00, 0x04]);
        assert_eq!(&rep_v6[4..20], &Ipv6Addr::LOCALHOST.octets());
        assert_eq!(u16::from_be_bytes([rep_v6[20], rep_v6[21]]), 8877);

        // Domain ATYP=0x03 rejected by allow_hosts -> reply 0x02 + allow_denied recorded.
        hub.set_allow_hosts("allowed.vicanso.dev").unwrap();
        let bound_v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8877);
        let (mut client, mut server) = tokio::io::duplex(128);
        let mut req = vec![0x05, 0x01, 0x00, 0x05, 0x01, 0x00, 0x03, 18];
        req.extend_from_slice(b"denied.vicanso.dev");
        req.extend_from_slice(&443_u16.to_be_bytes());
        client.write_all(&req).await.unwrap();
        assert!(
            handshake_socks5_stream(&mut server, false, Some(bound_v4), &hub)
                .await
                .is_err()
        );
        client.read_exact(&mut greeting).await.unwrap();
        client.read_exact(&mut rep).await.unwrap();
        assert_eq!(rep, [0x05, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        let denied = hub.allow_denied_summary();
        assert_eq!(denied.total, 1);
        assert_eq!(denied.hosts, vec![("denied.vicanso.dev".into(), 1)]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
