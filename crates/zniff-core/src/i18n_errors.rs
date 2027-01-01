//! Captured error translation helpers for display in the UI.

use super::Lang;

const EXACT_ERRORS: &[(&str, &str)] = &[
    ("直通名单，未解密", "Bypass list, not decrypted"),
    ("证书被拒绝", "Certificate rejected"),
    (
        "证书被拒绝。猜测：客户端不信任 zniff CA，请安装并信任根证书。",
        "Certificate rejected. Guess: the client does not trust the zniff CA. Install and trust the root.",
    ),
    (
        "证书被拒绝。猜测：该客户端多半做了证书钉扎，不接受代理签发的证书。把主机加入直通名单。若还没安装 zniff CA，先安装。",
        "Certificate rejected. Guess: the client likely pins certificates and will not accept the proxy leaf. Add the host to the bypass list. Install the zniff CA first if it is missing.",
    ),
    (
        "证书被拒绝。猜测：先确认系统已信任 zniff CA。若已信任，就是这个客户端自带证书库或做了钉扎，把主机加入直通名单。",
        "Certificate rejected. Guess: confirm the system trusts the zniff CA. If it does, this client has its own store or pins certificates. Add the host to the bypass list.",
    ),
    ("不是 TLS，已改为隧道", "Not TLS, tunneled instead"),
    (
        "服务端先发包或空闲建连，已改为隧道",
        "Server-speaks-first or idle TCP, tunneled instead",
    ),
    (
        "非 HTTP TLS 载荷，已改为隧道",
        "Non-HTTP TLS payload, tunneled instead",
    ),
    ("读取 ClientHello 超时", "Timed out reading ClientHello"),
    (
        "连接源站超时，已改为隧道",
        "Timed out connecting to the origin, tunneled instead",
    ),
    (
        "源站证书不在内置根证书里，已改为隧道",
        "Origin certificate is not signed by a built-in root, tunneled instead",
    ),
    (
        "源站证书已过期，已改为隧道",
        "Origin certificate has expired, tunneled instead",
    ),
    (
        "源站证书还没到生效时间，已改为隧道",
        "Origin certificate is not valid yet, tunneled instead",
    ),
    (
        "源站证书域名对不上，已改为隧道",
        "Origin certificate name does not match, tunneled instead",
    ),
    (
        "源站证书已吊销，已改为隧道",
        "Origin certificate is revoked, tunneled instead",
    ),
    (
        "源站证书无效，已改为隧道",
        "Origin certificate is invalid, tunneled instead",
    ),
    (
        "源站不接受客户端的协议，已改为隧道",
        "Origin rejected the client protocol, tunneled instead",
    ),
    (
        "源站没有给出证书，已改为隧道",
        "Origin presented no certificate, tunneled instead",
    ),
    (
        "源站 TLS 版本或算法不兼容，已改为隧道",
        "Origin TLS version or cipher is incompatible, tunneled instead",
    ),
    (
        "源站 TLS 失败，已改为隧道",
        "Origin TLS failed, tunneled instead",
    ),
    ("客户端 TLS 超时", "Client TLS timed out"),
    ("断点丢弃", "Dropped at the break"),
    ("没有这条记录", "Flow not found"),
    ("会话标记不能重放", "Markers cannot be replayed"),
    ("隧道不能重放", "Tunnel flows cannot be replayed"),
    ("中继流量只能查看", "Relay flows are read-only"),
    ("没有连上", "Could not connect to server"),
    ("没有分享地址", "No share URL returned"),
    ("请求失败", "Request failed"),
    ("重放失败", "Replay failed"),
    ("请求没有编码", "Request could not be encoded"),
    ("中继需要口令", "Relay requires a token"),
    ("中继地址无效", "Invalid relay address"),
    ("需要先开始抓包", "Start capturing first"),
    ("未授权 (401)", "Unauthorized (401)"),
    ("禁止访问 (403)", "Forbidden (403)"),
    (
        "允许域名已由启动参数或环境变量锁定",
        "Allowed hosts are locked by CLI flags or environment variables",
    ),
    (
        "当前构建未内嵌系统扩展",
        "This build does not include the embedded system extension",
    ),
    (
        "规则阻断 (连接已断开)",
        "Blocked by rule (connection dropped)",
    ),
    (
        "响应断点跳过，body 超过 1 MB",
        "Response break skipped, body is over 1 MB",
    ),
    ("消息已截断", "Messages truncated"),
    ("Hex 长度必须为偶数", "Hex payload length must be even"),
    ("非法 Hex 字符", "Invalid hex character"),
    (
        "WebSocket 未连接或已关闭",
        "WebSocket connection is closed or inactive",
    ),
    ("WebSocket 发送队列已满", "WebSocket send queue is full"),
    ("WebSocket 连接已关闭", "WebSocket connection closed"),
];

const ERROR_PREFIXES: &[(&str, &str)] = &[
    ("读取 ClientHello 失败: ", "Failed to read ClientHello: "),
    (
        "源站 TLS 失败，已改为隧道: ",
        "Origin TLS failed, tunneled instead: ",
    ),
    ("隧道连接源站失败: ", "Tunnel failed connecting to origin: "),
    ("源站中止握手（", "Origin aborted the handshake ("),
    ("客户端 TLS 失败: ", "Client TLS failed: "),
    (
        "响应断点读 body 失败: ",
        "Failed to read the body for a response break: ",
    ),
    (
        "目标域名未在允许列表中: ",
        "Target host is not in the allow-list: ",
    ),
];

pub fn localize_error(lang: Lang, text: &str) -> String {
    if lang == Lang::Zh || text.is_empty() {
        return text.to_string();
    }
    if let Some((_, en)) = EXACT_ERRORS.iter().find(|(zh, _)| *zh == text) {
        return (*en).to_string();
    }
    if let Some(translated) = localize_attached_guess(text) {
        return translated;
    }
    const CLIENT_CERT_PREFIX: &[(&str, &str)] = &[
        (
            "客户端证书加载失败: ",
            "Failed to load client certificate: ",
        ),
        (
            "客户端证书加载失败，已改为隧道: ",
            "Failed to load client certificate, tunneled instead: ",
        ),
    ];
    for (zh, en) in CLIENT_CERT_PREFIX {
        if let Some(rest) = text.strip_prefix(zh) {
            return format!("{en}{}", localize_client_cert_chain(rest));
        }
    }
    for (zh, en) in ERROR_PREFIXES {
        if let Some(rest) = text.strip_prefix(zh) {
            return format!("{en}{rest}");
        }
    }
    if let Some(alpn) = text
        .strip_prefix("非 HTTP ALPN（")
        .and_then(|s| s.strip_suffix("），已改为隧道"))
    {
        return format!("Non-HTTP ALPN ({alpn}), tunneled instead");
    }
    if let Some(mb) = text
        .strip_prefix("响应断点跳过，body 超过 ")
        .and_then(|s| s.strip_suffix(" MB"))
    {
        return format!("Response break skipped, body is over {mb} MB");
    }
    text.to_string()
}

fn localize_client_cert_chain(chain: &str) -> String {
    let normalized = chain
        .replace(
            "私钥已加密（ENCRYPTED PRIVATE KEY），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl pkcs8 -in encrypted.key -out decrypted.key）",
            "private key is encrypted (ENCRYPTED PRIVATE KEY), which zniff does not support; decrypt it first (e.g. openssl pkcs8 -in encrypted.key -out decrypted.key)",
        )
        .replace(
            "私钥已加密（Proc-Type: 4,ENCRYPTED），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl rsa -in encrypted.key -out decrypted.key）",
            "private key is encrypted (Proc-Type: 4,ENCRYPTED), which zniff does not support; decrypt it first (e.g. openssl rsa -in encrypted.key -out decrypted.key)",
        );
    normalized
        .split(": ")
        .map(localize_client_cert_segment)
        .collect::<Vec<_>>()
        .join(": ")
}

fn localize_client_cert_segment(seg: &str) -> String {
    if let Some(rest) = seg.strip_prefix("加载源站 mTLS 客户端证书 (") {
        return format!("loading origin mTLS client certificate ({rest}");
    }
    if let Some(rest) = seg.strip_prefix("配置源站 mTLS 客户端证书 (") {
        return format!("configuring origin mTLS client certificate ({rest}");
    }
    if let Some(rest) = seg.strip_prefix("读取客户端证书 ") {
        if let Some((cert_p, key_part)) = rest.split_once("（私钥 ")
            && let Some(key_p) = key_part.strip_suffix('）')
        {
            return format!("reading client certificate {cert_p} (key {key_p})");
        }
        return format!("reading client certificate {rest}");
    }
    if let Some(rest) = seg.strip_prefix("读取证书文件 ") {
        return format!("reading certificate file {rest}");
    }
    if let Some(rest) = seg.strip_prefix("解析证书链 ") {
        return format!("parsing certificate chain {rest}");
    }
    if let Some(rest) = seg.strip_prefix("证书文件 ")
        && let Some(path) = rest.strip_suffix(" 中未找到 CERTIFICATE")
    {
        return format!("no CERTIFICATE block found in {path}");
    }
    if let Some(rest) = seg.strip_prefix("读取私钥文件 ") {
        return format!("reading private key file {rest}");
    }
    if let Some(rest) = seg.strip_prefix("解析私钥 ") {
        return format!("parsing private key {rest}");
    }
    if let Some(rest) = seg.strip_prefix("解析合并 PEM 私钥 ") {
        return format!("parsing combined PEM private key {rest}");
    }
    match seg {
        "PEM 中未找到 CERTIFICATE 块" => "no CERTIFICATE block found in PEM".to_string(),
        "解析证书 PEM Base64" => "invalid Base64 in certificate PEM".to_string(),
        "解析私钥 PEM Base64" => "invalid Base64 in private key PEM".to_string(),
        "CA PEM 里有非法字符" => "invalid character in PEM Base64".to_string(),
        "PEM 中未找到私钥块（PRIVATE KEY / RSA PRIVATE KEY / EC PRIVATE KEY）" => {
            "no private key block found in PEM (expected PRIVATE KEY / RSA PRIVATE KEY / EC PRIVATE KEY)".to_string()
        }
        _ => seg.to_string(),
    }
}

/// `步骤名。猜测：原因`. Certificate guesses are already in the exact table.
fn localize_attached_guess(text: &str) -> Option<String> {
    let (head, guess) = text.split_once("。猜测：")?;
    let head_en = FLOW_STEP
        .iter()
        .find(|(zh, _)| *zh == head)
        .map(|(_, en)| *en);
    let guess_en = FLOW_GUESS
        .iter()
        .find(|(zh, _)| *zh == guess)
        .map(|(_, en)| *en);
    if head_en.is_none() && guess_en.is_none() {
        return None;
    }
    Some(format!(
        "{}. Guess: {}",
        head_en.unwrap_or(head),
        guess_en.unwrap_or(guess)
    ))
}

const FLOW_STEP: &[(&str, &str)] = &[
    ("HTTP/2 上游", "HTTP/2 upstream"),
    ("上游 HTTP/2", "Upstream HTTP/2"),
    ("上游 HTTP/1.1", "Upstream HTTP/1.1"),
    ("上游 HTTP/1.1 未就绪", "Upstream HTTP/1.1 was not ready"),
    (
        "上游 HTTP/1.1 已经关闭",
        "Upstream HTTP/1.1 was already closed",
    ),
    (
        "上游 HTTP/1.1 没有返回",
        "Upstream HTTP/1.1 returned nothing",
    ),
    ("客户端 HTTP/2", "Client HTTP/2"),
    ("客户端 HTTP/1.1", "Client HTTP/1.1"),
    ("连接源站超时", "Connecting to the origin timed out"),
    ("读请求头超时", "Reading request headers timed out"),
    ("连接上游代理", "Connecting to the upstream proxy"),
    ("组装上游 URI", "Building the upstream URI"),
    ("组装断点响应", "Building the break response"),
    ("组装映射请求", "Building the mapped request"),
    ("映射连接", "Map-remote connect"),
    ("映射连接未就绪", "Map-remote connect was not ready"),
    ("映射请求", "Map-remote request"),
    ("SNI", "SNI"),
];

const FLOW_GUESS: &[(&str, &str)] = &[
    (
        "复用的 HTTP/2 连接已经关掉，请求还没送到源站。下一次会重新连接。",
        "the reused HTTP/2 connection was already closed, so the request never reached the origin. The next request opens a new one.",
    ),
    (
        "到源站的 HTTP/1.1 连接已经结束，这条请求没送出去。",
        "the HTTP/1.1 connection to the origin was already finished, so this request was not sent.",
    ),
    (
        "连接已经关掉，请求没送出去。",
        "the connection was already closed, so the request was not sent.",
    ),
    (
        "到源站的发送端已经结束，多半是上一条把连接关掉了。",
        "the sender to the origin is already gone, usually because an earlier request closed it.",
    ),
    (
        "源站要求改用 HTTP/1.1，不接受这条 HTTP/2。",
        "the origin requires HTTP/1.1 and rejected this HTTP/2 request.",
    ),
    (
        "源站拒绝继续在这条 HTTP/2 连接上接收请求。",
        "the origin refused to take more requests on this HTTP/2 connection.",
    ),
    (
        "源站或网络把连接重置了。",
        "the origin or the network reset the connection.",
    ),
    (
        "源站端口没有服务在听。",
        "nothing is listening on the origin port.",
    ),
    (
        "对端在消息没收完时把连接关了。",
        "the peer closed the connection before the message finished.",
    ),
    ("主机名没有解析到地址。", "the hostname did not resolve."),
    (
        "源站没有在时限内接受连接。可能是网络不通、地址解析慢，或源站没有响应。",
        "the origin did not accept the connection in time. The network may be down, name lookup may be slow, or the origin did not answer.",
    ),
    (
        "客户端迟迟没有把请求头发完。",
        "the client did not finish sending the request headers.",
    ),
    (
        "这一步在时限内没有完成。",
        "this step did not finish in time.",
    ),
    (
        "发往源站的 HTTP/2 请求失败，还没有状态码。常见是这条连接已经失效，或源站把流关掉了。",
        "the HTTP/2 request to the origin failed before a status code. The connection was often already dead, or the origin closed the stream.",
    ),
    (
        "和源站建立 HTTP/2 失败。源站可能不接受这个协议，或刚连上就把连接关了。",
        "the HTTP/2 handshake with the origin failed. It may reject the protocol, or it closed the connection right away.",
    ),
    (
        "和源站的 HTTP/1.1 对话中断。",
        "the HTTP/1.1 exchange with the origin stopped.",
    ),
    (
        "请求送出后，源站没有把响应交回来。",
        "the request was sent, but the origin did not return a response.",
    ),
    (
        "和客户端的连接中断。源站那边可能已经开始处理。",
        "the client connection dropped. The origin may already have started handling the request.",
    ),
    (
        "配置里的上游代理没有接通。",
        "the configured upstream proxy did not connect.",
    ),
    (
        "改写后的地址或响应不是合法的 HTTP。",
        "the rewritten target or response is not valid HTTP.",
    ),
    (
        "按转发规则去连目标时失败。",
        "connecting to the map-remote target failed.",
    ),
    (
        "主机名不能当作 TLS 的服务器名。",
        "the hostname cannot be used as a TLS server name.",
    ),
];
