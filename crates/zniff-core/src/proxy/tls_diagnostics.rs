#[allow(unused_imports)]
use super::*;

pub(super) fn client_tls_reason(err: &io::Error, host: &str) -> String {
    if let Some(alert) = client_tls_alert(err) {
        return match alert {
            rustls::AlertDescription::UnknownCA
            | rustls::AlertDescription::BadCertificate
            | rustls::AlertDescription::CertificateUnknown
            | rustls::AlertDescription::CertificateExpired
            | rustls::AlertDescription::CertificateRevoked
            | rustls::AlertDescription::UnsupportedCertificate => {
                "证书被拒绝。猜测：客户端不信任 zniff CA，请安装并信任根证书。".into()
            }
            rustls::AlertDescription::HandshakeFailure
            | rustls::AlertDescription::InsufficientSecurity
            | rustls::AlertDescription::AccessDenied => pinned_guess(),
            _ => reset_guess(host),
        };
    }
    match err.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => reset_guess(host),
        _ => {
            let text = err.to_string();
            let lower = text.to_ascii_lowercase();
            if lower.contains("unknown_ca") || lower.contains("bad_certificate") {
                "证书被拒绝。猜测：客户端不信任 zniff CA，请安装并信任根证书。".into()
            } else if lower.contains("certificate")
                || lower.contains("alert")
                || lower.contains("close_notify")
            {
                reset_guess(host)
            } else {
                format!("客户端 TLS 失败: {text}")
            }
        }
    }
}

pub(super) fn client_tls_alert(err: &io::Error) -> Option<rustls::AlertDescription> {
    let tls = err.get_ref()?.downcast_ref::<rustls::Error>()?;
    match tls {
        rustls::Error::AlertReceived(alert) => Some(*alert),
        _ => None,
    }
}

/// Connection closed with no TLS alert. A pinned host is the usual case;
/// otherwise the CA is the first thing to check.
pub(super) fn reset_guess(host: &str) -> String {
    if likely_pinned(host) {
        pinned_guess()
    } else {
        "证书被拒绝。猜测：先确认系统已信任 zniff CA。若已信任，就是这个客户端自带证书库或做了钉扎，把主机加入直通名单。".into()
    }
}

pub(super) fn pinned_guess() -> String {
    "证书被拒绝。猜测：该客户端多半做了证书钉扎，不接受代理签发的证书。把主机加入直通名单。若还没安装 zniff CA，先安装。".into()
}

pub(super) fn likely_pinned(host: &str) -> bool {
    let host = host.trim().trim_matches(|ch| ch == '[' || ch == ']');
    let host = host.split('%').next().unwrap_or(host);
    const SUFFIXES: &[&str] = &[
        "google.com",
        "googleapis.com",
        "gstatic.com",
        "googleusercontent.com",
        "gvt1.com",
        "gvt2.com",
        "youtube.com",
        "ytimg.com",
        "ggpht.com",
        "apple.com",
        "icloud.com",
        "mzstatic.com",
        "cdn-apple.com",
        "microsoft.com",
        "live.com",
        "office.com",
        "office365.com",
        "windows.com",
        "windows.net",
        "facebook.com",
        "fbcdn.net",
        "instagram.com",
        "whatsapp.net",
        "whatsapp.com",
    ];
    SUFFIXES
        .iter()
        .any(|suffix| host.eq_ignore_ascii_case(suffix) || host_ends_with(host, suffix))
}

pub(super) fn host_ends_with(host: &str, suffix: &str) -> bool {
    host.len() > suffix.len()
        && host.as_bytes().get(host.len() - suffix.len() - 1) == Some(&b'.')
        && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Helper to distinguish local client certificate configuration / loading errors
/// from upstream TLS handshake rejections.
pub(super) fn is_client_cert_error(err: &anyhow::Error) -> bool {
    err.chain().any(|c| {
        let s = c.to_string();
        s.contains("客户端证书")
            || s.contains("mTLS")
            || s.contains("client certificate")
            || s.contains("client-cert")
    })
}

pub(super) fn client_cert_load_reason(err: &anyhow::Error) -> String {
    format!("客户端证书加载失败: {err:#}")
}

/// Short reason for a probe that never reached ServerHello. `{err}` alone is
/// only the `context("源站 TLS")` label, so the list would repeat that label.
pub(super) fn origin_tls_reason(err: &anyhow::Error) -> String {
    if is_client_cert_error(err) {
        return client_cert_load_reason(err);
    }
    if let Some(tls) = rustls_error(err) {
        return match tls {
            rustls::Error::InvalidCertificate(cert) => match cert {
                rustls::CertificateError::UnknownIssuer => "源站证书不在内置根证书里，已改为隧道",
                rustls::CertificateError::Expired
                | rustls::CertificateError::ExpiredContext { .. } => "源站证书已过期，已改为隧道",
                rustls::CertificateError::NotValidYet
                | rustls::CertificateError::NotValidYetContext { .. } => {
                    "源站证书还没到生效时间，已改为隧道"
                }
                rustls::CertificateError::NotValidForName
                | rustls::CertificateError::NotValidForNameContext { .. } => {
                    "源站证书域名对不上，已改为隧道"
                }
                rustls::CertificateError::Revoked => "源站证书已吊销，已改为隧道",
                _ => "源站证书无效，已改为隧道",
            }
            .to_string(),
            rustls::Error::AlertReceived(alert) => {
                format!("源站中止握手（{alert:?}），已改为隧道")
            }
            rustls::Error::NoApplicationProtocol => {
                "源站不接受客户端的协议，已改为隧道".to_string()
            }
            rustls::Error::NoCertificatesPresented => "源站没有给出证书，已改为隧道".to_string(),
            rustls::Error::PeerIncompatible(_) => {
                "源站 TLS 版本或算法不兼容，已改为隧道".to_string()
            }
            other => format!("源站 TLS 失败，已改为隧道: {other}"),
        };
    }
    for cause in err.chain().rev() {
        let text = cause.to_string();
        if text != "源站 TLS" && !text.is_empty() {
            return format!("源站 TLS 失败，已改为隧道: {text}");
        }
    }
    "源站 TLS 失败，已改为隧道".to_string()
}

/// The pink error box only showed the step name (`HTTP/2 上游`), because
/// `anyhow` prints the outer context. Append one inferred cause.
pub(super) fn explain_flow_error(err: &anyhow::Error) -> String {
    let label = err.to_string();
    if label.is_empty() || label.contains('。') || label.contains("猜测") {
        return label;
    }
    match flow_error_guess(err, &label) {
        Some(guess) => format!("{label}。猜测：{guess}"),
        None => label,
    }
}

pub(super) fn flow_error_guess(err: &anyhow::Error, label: &str) -> Option<&'static str> {
    let text = err
        .chain()
        .map(|cause| cause.to_string().to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let hyper = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<hyper::Error>());
    let io = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>());
    if is_flow_timeout(label, &text, hyper, io) {
        return Some(timeout_guess(label));
    }
    if hyper.is_some_and(|err| err.is_closed())
        || text.contains("channel closed")
        || text.contains("dispatch task is gone")
    {
        return Some("到源站的发送端已经结束，多半是上一条把连接关掉了。");
    }
    if text.contains("requires http/1.1") || text.contains("http_1_1_required") {
        return Some("源站要求改用 HTTP/1.1，不接受这条 HTTP/2。");
    }
    if text.contains("refused stream")
        || text.contains("connection error received")
        || text.contains("connection error detected")
        || text.contains("goaway")
    {
        return Some("源站拒绝继续在这条 HTTP/2 连接上接收请求。");
    }
    if is_flow_reset(&text, io) {
        return Some("源站或网络把连接重置了。");
    }
    if io.is_some_and(|err| err.kind() == std::io::ErrorKind::ConnectionRefused)
        || text.contains("connection refused")
    {
        return Some("源站端口没有服务在听。");
    }
    if hyper.is_some_and(|err| err.is_incomplete_message())
        || text.contains("connection closed before message completed")
    {
        return Some("对端在消息没收完时把连接关了。");
    }
    if text.contains("socks5") {
        if text.contains("认证") {
            return Some("上游 SOCKS5 代理认证失败，请检查用户名或密码。");
        }
        return Some("上游 SOCKS5 代理握手或转发失败，请检查代理地址、协议或网络连通性。");
    }
    if text.contains("nodename nor servname")
        || text.contains("name or service not known")
        || text.contains("failed to lookup")
        || text.contains("no such host")
        || text.contains("temporary failure in name resolution")
    {
        return Some("主机名没有解析到地址。");
    }
    if is_flow_canceled(label, &text, hyper) {
        return Some(canceled_guess(label));
    }
    if let Some(guess) = legacy_tls::tls_error_guess(err, label) {
        return Some(guess);
    }
    bare_step_guess(label)
}

pub(super) fn canceled_guess(label: &str) -> &'static str {
    if label.contains("HTTP/2") {
        "复用的 HTTP/2 连接已经关掉，请求还没送到源站。下一次会重新连接。"
    } else if label.contains("HTTP/1.1") {
        "到源站的 HTTP/1.1 连接已经结束，这条请求没送出去。"
    } else {
        "连接已经关掉，请求没送出去。"
    }
}

pub(super) fn is_flow_timeout(
    label: &str,
    text: &str,
    hyper: Option<&hyper::Error>,
    io: Option<&std::io::Error>,
) -> bool {
    label.contains("超时")
        || hyper.is_some_and(|err| err.is_timeout())
        || io.is_some_and(|err| err.kind() == std::io::ErrorKind::TimedOut)
        || text.contains("timed out")
        || text.contains("deadline has elapsed")
}

pub(super) fn timeout_guess(label: &str) -> &'static str {
    if label.contains("请求头") {
        "客户端迟迟没有把请求头发完。"
    } else if label.contains("源站") || label.contains("隧道") {
        "源站没有在时限内接受连接。可能是网络不通、地址解析慢，或源站没有响应。"
    } else {
        "这一步在时限内没有完成。"
    }
}

pub(super) fn is_flow_canceled(label: &str, text: &str, hyper: Option<&hyper::Error>) -> bool {
    hyper.is_some_and(|err| err.is_canceled())
        || text.contains("connection was not ready")
        || text.contains("operation was canceled")
        || label == "上游 HTTP/1.1 未就绪"
        || label == "上游 HTTP/1.1 已经关闭"
}

pub(super) fn is_flow_reset(text: &str, io: Option<&std::io::Error>) -> bool {
    io.is_some_and(|err| {
        matches!(
            err.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
        )
    }) || text.contains("connection reset")
        || text.contains("broken pipe")
        || text.contains("connection aborted")
}

pub(super) fn bare_step_guess(label: &str) -> Option<&'static str> {
    Some(match label {
        "HTTP/2 上游" => {
            "发往源站的 HTTP/2 请求失败，还没有状态码。常见是这条连接已经失效，或源站把流关掉了。"
        }
        "上游 HTTP/2" => "和源站建立 HTTP/2 失败。源站可能不接受这个协议，或刚连上就把连接关了。",
        "上游 HTTP/1.1" => "和源站的 HTTP/1.1 对话中断。",
        "上游 HTTP/1.1 没有返回" => "请求送出后，源站没有把响应交回来。",
        "客户端 HTTP/2" | "客户端 HTTP/1.1" => {
            "和客户端的连接中断。源站那边可能已经开始处理。"
        }
        "连接上游代理" => "配置里的上游代理没有接通。",
        "组装上游 URI" | "组装断点响应" | "组装映射请求" => {
            "改写后的地址或响应不是合法的 HTTP。"
        }
        "映射连接" | "映射连接未就绪" | "映射请求" => "按转发规则去连目标时失败。",
        "SNI" => "主机名不能当作 TLS 的服务器名。",
        _ => return None,
    })
}

pub(super) fn rustls_error(err: &anyhow::Error) -> Option<&rustls::Error> {
    for cause in err.chain() {
        if let Some(tls) = cause.downcast_ref::<rustls::Error>() {
            return Some(tls);
        }
        let Some(io_err) = cause.downcast_ref::<io::Error>() else {
            continue;
        };
        if let Some(tls) = io_err
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        {
            return Some(tls);
        }
    }
    None
}

pub(super) fn record_tunnel(hub: &Hub, host: &str, port: u16, reason: String) {
    let id = hub.open(FlowDraft {
        protocol: Protocol::Tunnel,
        method: "CONNECT".into(),
        host: host.to_string(),
        path: format!(":{port}"),
        url: format!("{host}:{port}"),
        request_headers: Vec::new(),
    });
    hub.set_error(id, reason);
    if hub.resolve_for_host(host).is_none() {
        hub.note_upstream_hit(id, host, "/");
    }
}

pub(super) fn record_note(hub: &Hub, host: &str, port: u16, protocol: Protocol, reason: String) {
    let id = hub.open(FlowDraft {
        protocol,
        method: "CONNECT".into(),
        host: host.to_string(),
        path: "/".into(),
        url: format!("https://{}:{port}", display_host(host)),
        request_headers: Vec::new(),
    });
    hub.set_error(id, reason);
}

pub(super) fn display_host(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

pub(super) fn display_authority(host: &str, port: u16, scheme: &str) -> String {
    let host = display_host(host);
    let default_port = if scheme == "https" { 443 } else { 80 };
    if port == default_port {
        host
    } else {
        format!("{host}:{port}")
    }
}
