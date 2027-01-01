use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::header_end;

pub(super) fn sample_id(index: u32) -> String {
    format!("{index:08x}-1111-4111-8111-111111111111")
}

pub(super) fn future_expires(extra: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_add(extra)
}

pub(super) fn flows_json(host: &str, expires: u64, incremental: bool) -> String {
    format!(
        r#"{{"expires":{expires},"filter":"","omitted":0,"rev":7,"incremental":{incremental},"ids":[1],"flows":[{{"id":1,"host":"{host}","request_body_spilled":false,"response_body_spilled":false}}]}}"#
    )
}

pub(super) async fn raw_exchange(addr: SocketAddr, message: &str) -> (u16, String, Vec<u8>) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    socket.write_all(message.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let end = header_end(&buf).unwrap();
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, head, buf[end..].to_vec())
}

pub(super) fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .unwrap()
}

#[path = "tests_cli.rs"]
mod cli;

#[path = "tests_net.rs"]
mod net;
