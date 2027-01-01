//! Pure-Rust synthetic `LINKTYPE_RAW` (`101`) PCAP writer for captured flows.
//!
//! Synthesizes valid IPv4/IPv6 + TCP packets (3-way handshake, MSS-segmented
//! HTTP/WebSocket/tunnel payloads, and FIN teardown) with RFC 1071 checksums
//! while honoring export redaction options. Zero external dependencies; clean on `wasm32`.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::redact::{RedactOptions, redact_flow};
use crate::session::{Direction, Flow, Message, Protocol};

/// Standard little-endian libpcap magic number (`0xa1b2c3d4`).
pub const PCAP_MAGIC_LE: u32 = 0xa1b2_c3d4;
/// Raw IPv4/IPv6 link-layer header type (`LINKTYPE_RAW = 101`).
pub const LINKTYPE_RAW: u32 = 101;
/// Maximum TCP payload segment size emitted per packet.
pub const TCP_MSS: usize = 1460;

const PCAP_VERSION_MAJOR: u16 = 2;
const PCAP_VERSION_MINOR: u16 = 4;
const PCAP_SNAPLEN: u32 = 65_535;
const IP_PROTO_TCP: u8 = 6;
const TCP_FIN: u8 = 0x01;
const TCP_SYN: u8 = 0x02;
const TCP_PSH: u8 = 0x08;
const TCP_ACK: u8 = 0x10;
const TCP_WINDOW: u16 = 65_535;

#[derive(Clone, Copy)]
enum Endpoints {
    V4 {
        client: Ipv4Addr,
        server: Ipv4Addr,
        sport: u16,
        dport: u16,
    },
    V6 {
        client: Ipv6Addr,
        server: Ipv6Addr,
        sport: u16,
        dport: u16,
    },
}

struct StreamWriter<'a> {
    out: &'a mut Vec<u8>,
    endpoints: Endpoints,
    cli_seq: u32,
    srv_seq: u32,
    ip_id: u16,
    cur_us: u64,
}

impl<'a> StreamWriter<'a> {
    fn new(out: &'a mut Vec<u8>, endpoints: Endpoints, flow_id: u64, start_us: u64) -> Self {
        let seed = flow_id as u32;
        Self {
            out,
            endpoints,
            cli_seq: seed.wrapping_mul(2_654_435_761) ^ 0x1020_3040,
            srv_seq: seed.wrapping_mul(2_246_822_519) ^ 0x5060_7080,
            ip_id: ((flow_id & 0xffff) as u16).wrapping_mul(17).max(1),
            cur_us: start_us,
        }
    }

    fn advance_to(&mut self, ts_us: u64) {
        self.cur_us = self.cur_us.max(ts_us);
    }

    fn step(&mut self, delta_us: u64) {
        self.cur_us = self.cur_us.saturating_add(delta_us);
    }

    fn emit_segment(&mut self, from_client: bool, flags: u8, payload: &[u8]) {
        let (seq, ack) = if from_client {
            (self.cli_seq, self.srv_seq)
        } else {
            (self.srv_seq, self.cli_seq)
        };
        let ip_id = self.ip_id;
        self.ip_id = self.ip_id.wrapping_add(1);

        let tcp_len = 20 + payload.len();
        let raw_packet = match self.endpoints {
            Endpoints::V4 {
                client,
                server,
                sport,
                dport,
            } => {
                let (src, dst, sp, dp) = if from_client {
                    (client, server, sport, dport)
                } else {
                    (server, client, dport, sport)
                };
                build_ipv4_tcp_packet(
                    src,
                    dst,
                    sp,
                    dp,
                    ip_id,
                    TcpSegment {
                        seq,
                        ack,
                        flags,
                        payload,
                    },
                )
            }
            Endpoints::V6 {
                client,
                server,
                sport,
                dport,
            } => {
                let (src, dst, sp, dp) = if from_client {
                    (client, server, sport, dport)
                } else {
                    (server, client, dport, sport)
                };
                build_ipv6_tcp_packet(
                    src,
                    dst,
                    sp,
                    dp,
                    TcpSegment {
                        seq,
                        ack,
                        flags,
                        payload,
                    },
                )
            }
        };

        let ts_sec = (self.cur_us / 1_000_000).min(u64::from(u32::MAX)) as u32;
        let ts_usec = (self.cur_us % 1_000_000) as u32;
        let len = raw_packet.len() as u32;
        self.out.extend_from_slice(&ts_sec.to_le_bytes());
        self.out.extend_from_slice(&ts_usec.to_le_bytes());
        self.out.extend_from_slice(&len.to_le_bytes());
        self.out.extend_from_slice(&len.to_le_bytes());
        self.out.extend_from_slice(&raw_packet);

        let consumed = (payload.len() as u32) + u32::from((flags & (TCP_SYN | TCP_FIN)) != 0);
        debug_assert_eq!(tcp_len, 20 + payload.len());
        if from_client {
            self.cli_seq = self.cli_seq.wrapping_add(consumed);
        } else {
            self.srv_seq = self.srv_seq.wrapping_add(consumed);
        }
    }

    fn emit_handshake(&mut self) {
        self.emit_segment(true, TCP_SYN, &[]);
        self.step(500);
        self.emit_segment(false, TCP_SYN | TCP_ACK, &[]);
        self.step(500);
        self.emit_segment(true, TCP_ACK, &[]);
    }

    fn emit_data_stream(&mut self, from_client: bool, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let total_chunks = data.len().div_ceil(TCP_MSS);
        for (idx, chunk) in data.chunks(TCP_MSS).enumerate() {
            self.step(10);
            let is_last = idx + 1 == total_chunks;
            let flags = if is_last { TCP_ACK | TCP_PSH } else { TCP_ACK };
            self.emit_segment(from_client, flags, chunk);
        }
        self.step(20);
        self.emit_segment(!from_client, TCP_ACK, &[]);
    }

    fn emit_fin_teardown(&mut self, end_us: Option<u64>) {
        if let Some(ts) = end_us {
            self.advance_to(ts.saturating_add(1));
        } else {
            self.step(100);
        }
        self.emit_segment(true, TCP_FIN | TCP_ACK, &[]);
        self.step(100);
        self.emit_segment(false, TCP_FIN | TCP_ACK, &[]);
        self.step(100);
        self.emit_segment(true, TCP_ACK, &[]);
    }
}

/// Exports `flows` into a standard little-endian `LINKTYPE_RAW` PCAP capture buffer.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn export_pcap(flows: &[Flow]) -> Vec<u8> {
    export_pcap_with_redact(flows, &RedactOptions::default())
}

/// Exports `flows` into a standard little-endian `LINKTYPE_RAW` PCAP capture buffer,
/// applying `redact` rules before reconstructing wire payloads.
pub fn export_pcap_with_redact(flows: &[Flow], redact: &RedactOptions) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + flows.len().saturating_mul(512));
    write_pcap_global_header(&mut out);

    for raw_flow in flows {
        if raw_flow.is_marker() {
            continue;
        }
        let flow: Cow<'_, Flow> = if redact.enabled {
            Cow::Owned(redact_flow(raw_flow, redact).0)
        } else {
            Cow::Borrowed(raw_flow)
        };
        write_flow_packets(&mut out, &flow);
    }

    out
}

fn write_pcap_global_header(out: &mut Vec<u8>) {
    out.extend_from_slice(&PCAP_MAGIC_LE.to_le_bytes());
    out.extend_from_slice(&PCAP_VERSION_MAJOR.to_le_bytes());
    out.extend_from_slice(&PCAP_VERSION_MINOR.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&PCAP_SNAPLEN.to_le_bytes());
    out.extend_from_slice(&LINKTYPE_RAW.to_le_bytes());
}

fn write_flow_packets(out: &mut Vec<u8>, flow: &Flow) {
    let endpoints = resolve_endpoints(flow);
    let mut writer = StreamWriter::new(out, endpoints, flow.id, unix_micros(flow.started));
    writer.emit_handshake();

    if flow.protocol == Protocol::Tunnel || flow.is_non_http_tunnel() {
        writer.emit_data_stream(true, &flow.request_body);
        if let Some(res_at) = flow.response_at {
            writer.advance_to(unix_micros(res_at).saturating_add(1));
        }
        writer.emit_data_stream(false, &flow.response_body);
    } else {
        let req_wire = build_http_request_wire(flow);
        writer.emit_data_stream(true, &req_wire);

        if let Some(res_at) = flow.response_at {
            writer.advance_to(unix_micros(res_at).saturating_add(1));
        }
        if let Some(res_wire) = build_http_response_wire(flow) {
            writer.emit_data_stream(false, &res_wire);
        }

        for msg in &flow.messages {
            let ws_frame = build_ws_wire_frame(msg);
            let from_client = msg.direction == Direction::Request;
            writer.emit_data_stream(from_client, &ws_frame);
        }
    }

    writer.emit_fin_teardown(flow.finished_at.map(unix_micros));
}

fn resolve_endpoints(flow: &Flow) -> Endpoints {
    let (cli_ip, cli_port_opt) = parse_endpoint_ip_port(&flow.client_ip);
    let (srv_addr_ip, srv_addr_port) = parse_endpoint_ip_port(&flow.conn_info.server_addr);
    let (host_ip, host_port) = parse_endpoint_ip_port(&flow.host);
    let srv_ip = srv_addr_ip.or(host_ip);

    let sport = cli_port_opt
        .filter(|&p| p != 0)
        .unwrap_or_else(|| 20_000 + ((flow.id % 40_000) as u16));
    let dport = srv_addr_port
        .or(host_port)
        .filter(|&p| p != 0)
        .unwrap_or_else(|| default_port_for_flow(flow));

    let use_v6 = matches!(cli_ip, Some(IpAddr::V6(_))) || matches!(srv_ip, Some(IpAddr::V6(_)));
    if use_v6 {
        let client = match cli_ip {
            Some(IpAddr::V6(v6)) => v6,
            Some(IpAddr::V4(v4)) => v4.to_ipv6_mapped(),
            None => Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2),
        };
        let server = match srv_ip {
            Some(IpAddr::V6(v6)) => v6,
            Some(IpAddr::V4(v4)) => v4.to_ipv6_mapped(),
            None => synthetic_ipv6_for_host(&flow.host),
        };
        Endpoints::V6 {
            client,
            server,
            sport,
            dport,
        }
    } else {
        let client = match cli_ip {
            Some(IpAddr::V4(v4)) if !v4.is_unspecified() => v4,
            _ => Ipv4Addr::new(10, 0, 0, 2),
        };
        let server = match srv_ip {
            Some(IpAddr::V4(v4)) if !v4.is_unspecified() => v4,
            _ => synthetic_ipv4_for_host(&flow.host),
        };
        Endpoints::V4 {
            client,
            server,
            sport,
            dport,
        }
    }
}

fn parse_endpoint_ip_port(raw: &str) -> (Option<IpAddr>, Option<u16>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None);
    }
    if let Ok(sa) = trimmed.parse::<SocketAddr>() {
        return (Some(sa.ip()), Some(sa.port()));
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return (Some(ip), None);
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<IpAddr>()
    {
        return (Some(ip), None);
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host.parse::<IpAddr>().ok(), Some(port));
    }
    (None, None)
}

fn default_port_for_flow(flow: &Flow) -> u16 {
    if let Some(rest) = flow
        .url
        .strip_prefix("https://")
        .or_else(|| flow.url.strip_prefix("http://"))
        .or_else(|| flow.url.strip_prefix("wss://"))
        .or_else(|| flow.url.strip_prefix("ws://"))
    {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if let (_, Some(port)) = parse_endpoint_ip_port(authority)
            && port != 0
        {
            return port;
        }
    }
    if flow.url.starts_with("https://")
        || flow.url.starts_with("wss://")
        || flow.method.eq_ignore_ascii_case("CONNECT")
        || flow.method.eq_ignore_ascii_case("TLS")
    {
        443
    } else {
        80
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn synthetic_ipv4_for_host(host: &str) -> Ipv4Addr {
    let lower = host.trim().to_ascii_lowercase();
    let h = fnv1a_32(lower.as_bytes());
    let octet3 = ((h >> 8) & 0xff) as u8;
    let octet4 = ((h & 0xff) as u8).clamp(1, 254);
    Ipv4Addr::new(198, 18, octet3, octet4)
}

fn synthetic_ipv6_for_host(host: &str) -> Ipv6Addr {
    let lower = host.trim().to_ascii_lowercase();
    let h = fnv1a_32(lower.as_bytes());
    Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, (h >> 16) as u16, (h as u16).max(1))
}

fn unix_micros(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

fn sanitize_header_text(raw: &str) -> String {
    if !raw.contains(['\r', '\n']) {
        return raw.to_string();
    }
    raw.chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect::<String>()
}

fn build_http_request_wire(flow: &Flow) -> Vec<u8> {
    let method = if flow.method.trim().is_empty() {
        "GET"
    } else {
        flow.method.trim()
    };
    let target = if method.eq_ignore_ascii_case("CONNECT") {
        if flow.host.trim().is_empty() {
            flow.path.as_str()
        } else {
            flow.host.trim()
        }
    } else if flow.path.is_empty() {
        "/"
    } else {
        flow.path.as_str()
    };

    let mut head = format!(
        "{} {} HTTP/1.1\r\n",
        sanitize_header_text(method),
        sanitize_header_text(target)
    );
    let mut has_host = false;
    for (name, val) in &flow.request_headers {
        let lower = name.trim().to_ascii_lowercase();
        if lower.is_empty()
            || lower.starts_with(':')
            || matches!(
                lower.as_str(),
                "content-length" | "transfer-encoding" | "content-encoding"
            )
        {
            continue;
        }
        if lower == "host" {
            has_host = true;
        }
        head.push_str(&sanitize_header_text(name.trim()));
        head.push_str(": ");
        head.push_str(&sanitize_header_text(val));
        head.push_str("\r\n");
    }
    if !has_host && !flow.host.trim().is_empty() {
        head.push_str("Host: ");
        head.push_str(&sanitize_header_text(flow.host.trim()));
        head.push_str("\r\n");
    }
    if !flow.request_body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", flow.request_body.len()));
    }
    head.push_str("\r\n");

    let mut wire = head.into_bytes();
    wire.extend_from_slice(&flow.request_body);
    wire
}

fn build_http_response_wire(flow: &Flow) -> Option<Vec<u8>> {
    let status = flow.status?;
    let reason = if flow.protocol == Protocol::WebSocket && status == 101 {
        "Switching Protocols"
    } else {
        http_reason_phrase(status)
    };
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, val) in &flow.response_headers {
        let lower = name.trim().to_ascii_lowercase();
        if lower.is_empty()
            || lower.starts_with(':')
            || matches!(
                lower.as_str(),
                "content-length" | "transfer-encoding" | "content-encoding"
            )
        {
            continue;
        }
        head.push_str(&sanitize_header_text(name.trim()));
        head.push_str(": ");
        head.push_str(&sanitize_header_text(val));
        head.push_str("\r\n");
    }
    let body = &flow.response_body;
    let bodyless =
        flow.method.eq_ignore_ascii_case("HEAD") || matches!(status, 100..=199 | 204 | 304);
    if !body.is_empty() || !bodyless {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");

    let mut wire = head.into_bytes();
    wire.extend_from_slice(body);
    Some(wire)
}

fn build_ws_wire_frame(msg: &Message) -> Vec<u8> {
    let opcode: u8 = match msg.kind.as_str() {
        "二进制" | "binary" => 0x2,
        "关闭" | "close" => 0x8,
        "续帧" | "continuation" => 0x0,
        _ => 0x1,
    };
    let payload = msg.text.as_bytes();
    let masked = msg.direction == Direction::Request;
    let mask_bit: u8 = if masked { 0x80 } else { 0x00 };
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x80 | opcode);
    if payload.len() < 126 {
        frame.push(mask_bit | (payload.len() as u8));
    } else if payload.len() <= u16::MAX as usize {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    if masked {
        // Zero masking key preserves UTF-8 payload directly while conforming to RFC 6455.
        frame.extend_from_slice(&[0, 0, 0, 0]);
    }
    frame.extend_from_slice(payload);
    frame
}

fn http_reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Unknown",
    }
}

#[derive(Clone, Copy)]
struct TcpSegment<'a> {
    seq: u32,
    ack: u32,
    flags: u8,
    payload: &'a [u8],
}

fn build_ipv4_tcp_packet(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    sport: u16,
    dport: u16,
    ip_id: u16,
    seg: TcpSegment<'_>,
) -> Vec<u8> {
    let tcp_len = 20 + seg.payload.len();
    let total_len = (20 + tcp_len) as u16;
    let mut pkt = Vec::with_capacity(total_len as usize);

    pkt.push(0x45);
    pkt.push(0x00);
    pkt.extend_from_slice(&total_len.to_be_bytes());
    pkt.extend_from_slice(&ip_id.to_be_bytes());
    pkt.extend_from_slice(&0x4000u16.to_be_bytes());
    pkt.push(64);
    pkt.push(IP_PROTO_TCP);
    pkt.extend_from_slice(&[0, 0]);
    pkt.extend_from_slice(&src.octets());
    pkt.extend_from_slice(&dst.octets());

    let ip_sum = ones_complement_checksum(&[&pkt[..20]]);
    pkt[10..12].copy_from_slice(&ip_sum.to_be_bytes());

    let tcp_start = pkt.len();
    push_tcp_header(&mut pkt, sport, dport, seg.seq, seg.ack, seg.flags);
    pkt.extend_from_slice(seg.payload);

    let mut pseudo = [0u8; 12];
    pseudo[0..4].copy_from_slice(&src.octets());
    pseudo[4..8].copy_from_slice(&dst.octets());
    pseudo[9] = IP_PROTO_TCP;
    pseudo[10..12].copy_from_slice(&(tcp_len as u16).to_be_bytes());

    let tcp_sum = ones_complement_checksum(&[&pseudo, &pkt[tcp_start..]]);
    pkt[tcp_start + 16..tcp_start + 18].copy_from_slice(&tcp_sum.to_be_bytes());
    pkt
}

fn build_ipv6_tcp_packet(
    src: Ipv6Addr,
    dst: Ipv6Addr,
    sport: u16,
    dport: u16,
    seg: TcpSegment<'_>,
) -> Vec<u8> {
    let tcp_len = 20 + seg.payload.len();
    let mut pkt = Vec::with_capacity(40 + tcp_len);

    pkt.extend_from_slice(&0x6000_0000u32.to_be_bytes());
    pkt.extend_from_slice(&(tcp_len as u16).to_be_bytes());
    pkt.push(IP_PROTO_TCP);
    pkt.push(64);
    pkt.extend_from_slice(&src.octets());
    pkt.extend_from_slice(&dst.octets());

    let tcp_start = pkt.len();
    push_tcp_header(&mut pkt, sport, dport, seg.seq, seg.ack, seg.flags);
    pkt.extend_from_slice(seg.payload);

    let mut pseudo = [0u8; 40];
    pseudo[0..16].copy_from_slice(&src.octets());
    pseudo[16..32].copy_from_slice(&dst.octets());
    pseudo[32..36].copy_from_slice(&(tcp_len as u32).to_be_bytes());
    pseudo[39] = IP_PROTO_TCP;

    let tcp_sum = ones_complement_checksum(&[&pseudo, &pkt[tcp_start..]]);
    pkt[tcp_start + 16..tcp_start + 18].copy_from_slice(&tcp_sum.to_be_bytes());
    pkt
}

fn push_tcp_header(dst: &mut Vec<u8>, sport: u16, dport: u16, seq: u32, ack: u32, flags: u8) {
    dst.extend_from_slice(&sport.to_be_bytes());
    dst.extend_from_slice(&dport.to_be_bytes());
    dst.extend_from_slice(&seq.to_be_bytes());
    dst.extend_from_slice(&ack.to_be_bytes());
    dst.push(0x50);
    dst.push(flags);
    dst.extend_from_slice(&TCP_WINDOW.to_be_bytes());
    dst.extend_from_slice(&[0, 0]);
    dst.extend_from_slice(&0u16.to_be_bytes());
}

/// Computes an RFC 1071 16-bit ones' complement Internet checksum across slices.
pub fn ones_complement_checksum(slices: &[&[u8]]) -> u16 {
    let mut sum: u32 = 0;
    let mut carry_byte: Option<u8> = None;

    for &slice in slices {
        let mut iter = slice.iter().copied();
        if let Some(hi) = carry_byte.take()
            && let Some(lo) = iter.next()
        {
            sum = sum.wrapping_add(u32::from(u16::from_be_bytes([hi, lo])));
        } else if carry_byte.is_none() {
            // No carry byte carried across from the previous slice.
        } else {
            // Previous carry remains when current slice was empty.
            continue;
        }
        while let Some(hi) = iter.next() {
            if let Some(lo) = iter.next() {
                sum = sum.wrapping_add(u32::from(u16::from_be_bytes([hi, lo])));
            } else {
                carry_byte = Some(hi);
            }
        }
    }
    if let Some(last) = carry_byte {
        sum = sum.wrapping_add(u32::from(u16::from_be_bytes([last, 0])));
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{ConnInfo, FlowDraft, LazyConnInfo, Message, Session};
    use std::time::Duration;

    fn sample_http_flow(id: u64, req_body: Vec<u8>, res_body: Vec<u8>) -> Flow {
        let mut session = Session::default();
        let fid = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders?token=secret-tok".into(),
            url: "https://api.vicanso.dev/v1/orders?token=secret-tok".into(),
            request_headers: vec![
                ("Host".into(), "api.vicanso.dev".into()),
                ("Authorization".into(), "Bearer super-secret".into()),
                ("Content-Encoding".into(), "gzip".into()),
                ("Transfer-Encoding".into(), "chunked".into()),
            ],
        });
        let mut flow = session.get(fid).unwrap().clone();
        flow.id = id;
        flow.client_ip = "127.0.0.1".into();
        flow.conn_info = LazyConnInfo::from(ConnInfo {
            server_addr: "203.0.113.10:443".into(),
            ..Default::default()
        });
        flow.status = Some(200);
        flow.response_headers = vec![
            ("Content-Type".into(), "application/json".into()),
            ("Content-Encoding".into(), "br".into()),
            ("Set-Cookie".into(), "sid=abc123; HttpOnly".into()),
        ];
        flow.request_body = req_body;
        flow.response_body = res_body;
        flow.started = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        flow.response_at =
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000) + Duration::from_millis(25));
        flow.finished_at =
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000) + Duration::from_millis(50));
        flow
    }

    fn parse_pcap_packets(bytes: &[u8]) -> Vec<&[u8]> {
        assert!(bytes.len() >= 24);
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            PCAP_MAGIC_LE
        );
        assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(bytes[6..8].try_into().unwrap()), 4);
        assert_eq!(
            u32::from_le_bytes(bytes[20..24].try_into().unwrap()),
            LINKTYPE_RAW
        );

        let mut packets = Vec::new();
        let mut off = 24;
        while off < bytes.len() {
            let incl_len =
                u32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap()) as usize;
            let orig_len =
                u32::from_le_bytes(bytes[off + 12..off + 16].try_into().unwrap()) as usize;
            assert_eq!(incl_len, orig_len);
            let pkt = &bytes[off + 16..off + 16 + incl_len];
            packets.push(pkt);
            off += 16 + incl_len;
        }
        assert_eq!(off, bytes.len());
        packets
    }

    fn verify_ipv4_packet_checksums(pkt: &[u8]) {
        assert_eq!(pkt[0] >> 4, 4);
        assert_eq!(ones_complement_checksum(&[&pkt[..20]]), 0);
        let tcp_len = (pkt.len() - 20) as u16;
        let mut pseudo = [0u8; 12];
        pseudo[0..4].copy_from_slice(&pkt[12..16]);
        pseudo[4..8].copy_from_slice(&pkt[16..20]);
        pseudo[9] = IP_PROTO_TCP;
        pseudo[10..12].copy_from_slice(&tcp_len.to_be_bytes());
        assert_eq!(ones_complement_checksum(&[&pseudo, &pkt[20..]]), 0);
    }

    fn verify_ipv6_packet_checksums(pkt: &[u8]) {
        assert_eq!(pkt[0] >> 4, 6);
        let payload_len = u16::from_be_bytes(pkt[4..6].try_into().unwrap()) as usize;
        assert_eq!(payload_len, pkt.len() - 40);
        assert_eq!(pkt[6], IP_PROTO_TCP);
        let mut pseudo = [0u8; 40];
        pseudo[0..16].copy_from_slice(&pkt[8..24]);
        pseudo[16..32].copy_from_slice(&pkt[24..40]);
        pseudo[32..36].copy_from_slice(&(payload_len as u32).to_be_bytes());
        pseudo[39] = IP_PROTO_TCP;
        assert_eq!(ones_complement_checksum(&[&pseudo, &pkt[40..]]), 0);
    }

    #[test]
    fn exports_valid_ipv4_pcap_with_handshake_mss_segmentation_and_fin() {
        let req = vec![b'a'; 3_500];
        let res = vec![b'z'; 3_100];
        let flow = sample_http_flow(7, req.clone(), res.clone());
        let pcap = export_pcap(&[flow]);
        let packets = parse_pcap_packets(&pcap);
        assert!(packets.len() >= 10);

        for pkt in &packets {
            verify_ipv4_packet_checksums(pkt);
            assert!(pkt.len() - 40 <= TCP_MSS);
        }

        // First 3 packets: SYN, SYN-ACK, ACK.
        assert_eq!(packets[0][33], TCP_SYN);
        assert_eq!(packets[1][33], TCP_SYN | TCP_ACK);
        assert_eq!(packets[2][33], TCP_ACK);
        // Last 3 packets: FIN-ACK, FIN-ACK, ACK.
        let n = packets.len();
        assert_eq!(packets[n - 3][33], TCP_FIN | TCP_ACK);
        assert_eq!(packets[n - 2][33], TCP_FIN | TCP_ACK);
        assert_eq!(packets[n - 1][33], TCP_ACK);

        let stream_text: Vec<u8> = packets
            .iter()
            .flat_map(|p| p[40..].iter().copied())
            .collect();
        let text = String::from_utf8_lossy(&stream_text);
        assert!(text.contains("POST /v1/orders?token=secret-tok HTTP/1.1\r\n"));
        assert!(text.contains("Authorization: Bearer super-secret\r\n"));
        assert!(text.contains("Content-Length: 3500\r\n"));
        assert!(text.contains("HTTP/1.1 200 OK\r\n"));
        assert!(!text.contains("Content-Encoding:"));
        assert!(!text.contains("Transfer-Encoding:"));
    }

    #[test]
    fn exports_valid_ipv6_packets_and_websocket_frames() {
        let mut flow = sample_http_flow(9, Vec::new(), Vec::new());
        flow.protocol = Protocol::WebSocket;
        flow.method = "GET".into();
        flow.status = Some(101);
        flow.client_ip = "::1".into();
        flow.conn_info = LazyConnInfo::from(ConnInfo {
            server_addr: "[2001:db8::42]:8443".into(),
            ..Default::default()
        });
        flow.messages.push(Message {
            direction: Direction::Request,
            kind: "文本".into(),
            text: "hello-ws".into(),
        });

        let pcap = export_pcap(&[flow]);
        let packets = parse_pcap_packets(&pcap);
        assert!(packets.len() >= 8);
        for pkt in &packets {
            verify_ipv6_packet_checksums(pkt);
        }
        let dport = u16::from_be_bytes(packets[0][42..44].try_into().unwrap());
        assert_eq!(dport, 8443);
        let payload_bytes: Vec<u8> = packets
            .iter()
            .flat_map(|p| p[60..].iter().copied())
            .collect();
        assert!(String::from_utf8_lossy(&payload_bytes).contains("101 Switching Protocols"));
        assert!(payload_bytes.windows(8).any(|w| w == b"hello-ws"));
    }

    #[test]
    fn redacts_headers_query_and_body_before_writing_pcap() {
        let flow = sample_http_flow(
            11,
            br#"{"password":"top-secret-pw"}"#.to_vec(),
            br#"{"apiKey":"leak-xyz"}"#.to_vec(),
        );
        let opts = RedactOptions::new(true, "");
        let pcap = export_pcap_with_redact(&[flow], &opts);
        let packets = parse_pcap_packets(&pcap);
        for pkt in &packets {
            verify_ipv4_packet_checksums(pkt);
        }
        let wire: Vec<u8> = packets
            .iter()
            .flat_map(|p| p[40..].iter().copied())
            .collect();
        let text = String::from_utf8_lossy(&wire);
        assert!(!text.contains("super-secret"));
        assert!(!text.contains("secret-tok"));
        assert!(!text.contains("top-secret-pw"));
        assert!(!text.contains("leak-xyz"));
        assert!(!text.contains("abc123"));
        assert!(text.contains("[REDACTED]"));
    }

    #[test]
    fn ignores_markers_and_handles_odd_length_tunnel_payloads() {
        let mut marker = sample_http_flow(1, Vec::new(), Vec::new());
        marker.protocol = Protocol::Marker;

        let mut tunnel = sample_http_flow(2, b"odd!".to_vec(), b"xyz".to_vec());
        tunnel.protocol = Protocol::Tunnel;
        tunnel.method = "TLS".into();
        tunnel.status = None;
        tunnel.request_headers.clear();
        tunnel.response_headers.clear();

        let pcap = export_pcap(&[marker, tunnel]);
        let packets = parse_pcap_packets(&pcap);
        for pkt in &packets {
            verify_ipv4_packet_checksums(pkt);
        }
        let wire: Vec<u8> = packets
            .iter()
            .flat_map(|p| p[40..].iter().copied())
            .collect();
        assert!(!String::from_utf8_lossy(&wire).contains("HTTP/1.1"));
        assert!(wire.windows(4).any(|w| w == b"odd!"));
        assert!(wire.windows(3).any(|w| w == b"xyz"));
    }
}
