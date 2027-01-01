use std::io::{ErrorKind, Result};

use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use super::{HEADER_CAP, Head, IO_TIMEOUT, KEEP_ALIVE_TIMEOUT, Reply};

pub(super) fn page(zh: bool) -> String {
    let dict = if zh {
        r#"{"start":"开始","stop":"停止","clear":"清空","closed":"抓包端口未打开","listening":"正在抓包","filter":"过滤","empty":"没有流量","detail":"选择一条流量"}"#
    } else {
        r#"{"start":"Start","stop":"Stop","clear":"Clear","closed":"Capture port is closed","listening":"Capturing","filter":"Filter","empty":"No flows","detail":"Select a flow"}"#
    };
    PAGE.replace("/*DICT*/", dict)
}

const PAGE: &str = include_str!("fallback.html");

pub(super) fn html(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("text/html; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn text(status: u16, reason: &'static str, message: &str) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("text/plain; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: message.as_bytes().to_vec(),
    }
}

pub(super) fn redirect(location: String) -> Reply {
    Reply {
        status: 302,
        reason: "Found",
        content_type: std::borrow::Cow::Borrowed("text/plain; charset=utf-8"),
        attachment: None,
        location: Some(location),
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: Vec::new(),
    }
}

pub(super) fn json_reply(status: u16, reason: &'static str, value: &Value) -> Reply {
    raw_json_reply(
        status,
        reason,
        serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
    )
}

pub(super) fn raw_json_reply(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: std::borrow::Cow::Borrowed("application/json; charset=utf-8"),
        attachment: None,
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn encode(reply: &Reply, is_head: bool, keep_alive: bool) -> Vec<u8> {
    let disposition = reply
        .attachment
        .as_deref()
        .map(|name| format!("Content-Disposition: attachment; filename=\"{name}\"\r\n"))
        .unwrap_or_default();
    let location = reply
        .location
        .as_deref()
        .map(|loc| format!("Location: {loc}\r\n"))
        .unwrap_or_default();
    let encoding = reply
        .encoding
        .map(|enc| format!("Content-Encoding: {enc}\r\n"))
        .unwrap_or_default();
    let vary = if reply.vary_encoding {
        "Vary: Accept-Encoding\r\n"
    } else {
        ""
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{location}{disposition}{encoding}{vary}Content-Length: {len}\r\nConnection: {connection}\r\nCache-Control: {cache_control}\r\n\r\n",
        status = reply.status,
        reason = reply.reason,
        content_type = reply.content_type,
        len = reply.body.len(),
        cache_control = reply.cache_control,
    );
    let mut bytes = head.into_bytes();
    if !is_head {
        bytes.extend_from_slice(&reply.body);
    }
    bytes
}

pub(super) fn header<'a>(head: &'a Head, name: &str) -> Option<&'a str> {
    head.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

pub(super) fn query_value_opt(target: &str, key: &str) -> Option<String> {
    let query = target.split_once('?').map(|(_, query)| query)?;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name == key {
            return Some(decode(value));
        }
    }
    None
}

pub(super) fn query_value(target: &str, key: &str) -> String {
    query_value_opt(target, key).unwrap_or_default()
}

fn decode(value: &str) -> String {
    let value = value.replace('+', " ");
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn parse_head(bytes: &[u8]) -> std::result::Result<Head, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("").trim();
    if start.is_empty() {
        return Err(());
    }
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let http_11 = parts
        .next()
        .is_some_and(|version| version.eq_ignore_ascii_case("HTTP/1.1"));
    if method.is_empty() {
        return Err(());
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(Head {
        method,
        target,
        http_11,
        headers,
    })
}

pub(super) async fn read_header_buffered(
    socket: &mut TcpStream,
    pending: &mut Vec<u8>,
    first_request: bool,
) -> Result<Option<Vec<u8>>> {
    let mut tmp = [0_u8; 4096];
    loop {
        if let Some(end) = header_end(pending) {
            let head_bytes: Vec<u8> = pending.drain(..end).collect();
            return Ok(Some(head_bytes));
        }
        if pending.len() > HEADER_CAP {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "header too large",
            ));
        }
        let wait = if !first_request && pending.is_empty() {
            KEEP_ALIVE_TIMEOUT
        } else {
            IO_TIMEOUT
        };
        let count = match tokio::time::timeout(wait, socket.read(&mut tmp)).await {
            Ok(Ok(count)) => count,
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                if !first_request && pending.is_empty() {
                    return Ok(None);
                }
                return Err(std::io::Error::new(ErrorKind::TimedOut, "header timeout"));
            }
        };
        if count == 0 {
            if !first_request && pending.is_empty() {
                return Ok(None);
            }
            return Err(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "header ended",
            ));
        }
        pending.extend_from_slice(&tmp[..count]);
    }
}

pub(super) fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

pub(super) async fn read_body(
    socket: &mut TcpStream,
    head: &Head,
    pending: &mut Vec<u8>,
    cap: usize,
) -> std::result::Result<Vec<u8>, Box<Reply>> {
    if head.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    }) {
        return Err(Box::new(text(
            411,
            "Length Required",
            "chunked bodies are not accepted",
        )));
    }
    let Some(raw) = header(head, "content-length") else {
        return Err(Box::new(text(
            411,
            "Length Required",
            "content-length required",
        )));
    };
    let len: usize = match raw.parse() {
        Ok(len) => len,
        Err(_) => return Err(Box::new(text(400, "Bad Request", "bad content-length"))),
    };
    if len > cap {
        return Err(Box::new(text(
            413,
            "Content Too Large",
            "body is too large",
        )));
    }
    let mut body = Vec::with_capacity(len);
    let take = pending.len().min(len);
    body.extend(pending.drain(..take));
    let mut buf = [0_u8; 8192];
    while body.len() < len {
        let read = match tokio::time::timeout(IO_TIMEOUT, socket.read(&mut buf)).await {
            Ok(Ok(0)) => return Err(Box::new(text(400, "Bad Request", "body ended early"))),
            Ok(Ok(count)) => count,
            _ => return Err(Box::new(text(400, "Bad Request", "body read failed"))),
        };
        let need = (len - body.len()).min(read);
        body.extend_from_slice(&buf[..need]);
        if read > need {
            pending.extend_from_slice(&buf[need..read]);
        }
    }
    Ok(body)
}

pub(super) async fn wait_shutdown(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}
