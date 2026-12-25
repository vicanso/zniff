#![allow(dead_code)]

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConnection, RootCertStore};
use smoltcp::iface::{Config as IfaceConfig, Interface, PollResult, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{self, SocketBuffer, State};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, Ipv4Address};
use zniff_tun::TunEngine;
use zniff_tun::packet::{InboundPacket, build_udp_ip_packet, inspect_ip_packet};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn temp_dir(label: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("zniff-tun-test-{label}-{pid}-{seq}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn build_dns_query_payload(tx_id: u16, domain: &str, qtype: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&tx_id.to_be_bytes());
    out.extend_from_slice(&0x0100u16.to_be_bytes()); // standard query, RD=1
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for label in domain.trim_end_matches('.').split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // IN
    out
}

pub fn parse_first_dns_a_answer(resp: &[u8]) -> Option<Ipv4Addr> {
    if resp.len() < 12 {
        return None;
    }
    let ancount = u16::from_be_bytes([resp[6], resp[7]]);
    if ancount == 0 {
        return None;
    }
    // Skip 12-byte header and QNAME + QTYPE(2) + QCLASS(2)
    let mut pos = 12;
    while pos < resp.len() {
        let len = resp[pos];
        if len == 0 {
            pos += 1;
            break;
        }
        pos += 1 + usize::from(len);
    }
    pos += 4;
    if pos + 16 > resp.len() {
        return None;
    }
    // Expect name ptr (2) + type(2) + class(2) + ttl(4) + rdlen(2) + ipv4(4)
    let rtype = u16::from_be_bytes([resp[pos + 2], resp[pos + 3]]);
    let rdlen = u16::from_be_bytes([resp[pos + 10], resp[pos + 11]]);
    if rtype == 1 && rdlen == 4 {
        Some(Ipv4Addr::new(
            resp[pos + 12],
            resp[pos + 13],
            resp[pos + 14],
            resp[pos + 15],
        ))
    } else {
        None
    }
}

pub struct LoopbackDevice {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}

impl LoopbackDevice {
    fn new() -> Self {
        Self {
            rx: VecDeque::new(),
            tx: VecDeque::new(),
        }
    }
}

pub struct LoopRx(Vec<u8>);

impl RxToken for LoopRx {
    fn consume<R, F>(mut self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&mut self.0)
    }
}

pub struct LoopTx<'a>(&'a mut VecDeque<Vec<u8>>);

impl TxToken for LoopTx<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let r = f(&mut buf);
        self.0.push_back(buf);
        r
    }
}

impl Device for LoopbackDevice {
    type RxToken<'a>
        = LoopRx
    where
        Self: 'a;
    type TxToken<'a>
        = LoopTx<'a>
    where
        Self: 'a;

    fn receive(&mut self, _ts: SmolInstant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let pkt = self.rx.pop_front()?;
        Some((LoopRx(pkt), LoopTx(&mut self.tx)))
    }

    fn transmit(&mut self, _ts: SmolInstant) -> Option<Self::TxToken<'_>> {
        Some(LoopTx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = 1500;
        caps.checksum = ChecksumCapabilities::default();
        caps
    }
}

pub struct VirtualTunClient {
    start: Instant,
    device: LoopbackDevice,
    iface: Interface,
    client_ip: Ipv4Addr,
    next_port: u16,
}

impl VirtualTunClient {
    pub fn new() -> Self {
        let start = Instant::now();
        let mut device = LoopbackDevice::new();
        let mut cfg = IfaceConfig::new(HardwareAddress::Ip);
        cfg.random_seed = 0x1122_3344_5566_7788;
        let mut iface = Interface::new(cfg, &mut device, SmolInstant::from_millis(0));
        let client_ip = Ipv4Addr::new(10, 0, 0, 2);
        let gw_ip = Ipv4Address::new(10, 0, 0, 1);
        iface.update_ip_addrs(|addrs| {
            let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(client_ip), 24));
        });
        let _ = iface.routes_mut().add_default_ipv4_route(gw_ip);
        Self {
            start,
            device,
            iface,
            client_ip,
            next_port: 41000,
        }
    }

    fn now(&self) -> SmolInstant {
        SmolInstant::from_micros(self.start.elapsed().as_micros() as i64)
    }

    fn alloc_port(&mut self) -> u16 {
        let p = self.next_port;
        self.next_port = self.next_port.wrapping_add(1).max(41000);
        p
    }

    pub async fn dns_query_a(
        &mut self,
        engine: &TunEngine,
        domain: &str,
        dns_server: SocketAddr,
    ) -> Ipv4Addr {
        let src = SocketAddr::new(IpAddr::V4(self.client_ip), self.alloc_port());
        let query = build_dns_query_payload(0x4242, domain, 1);
        let pkt = build_udp_ip_packet(src, dns_server, &query).unwrap();
        engine.push_packet(&pkt).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            while let Some(out) = engine.pop_packet() {
                if let Some(InboundPacket::Udp { payload, .. }) = inspect_ip_packet(&out)
                    && let Some(ip) = parse_first_dns_a_answer(payload)
                {
                    return ip;
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("timed out waiting for DNS reply for {domain}");
    }

    pub async fn tcp_exchange(
        &mut self,
        engine: &TunEngine,
        dst: SocketAddr,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut sockets = SocketSet::new(vec![]);
        let mut sock = tcp::Socket::new(
            SocketBuffer::new(vec![0u8; 32 * 1024]),
            SocketBuffer::new(vec![0u8; 32 * 1024]),
        );
        sock.set_nagle_enabled(false);
        sock.set_ack_delay(None);
        let local_port = self.alloc_port();
        let remote = (
            match dst.ip() {
                IpAddr::V4(v4) => IpAddress::Ipv4(v4),
                IpAddr::V6(v6) => IpAddress::Ipv6(v6),
            },
            dst.port(),
        );
        sock.connect(self.iface.context(), remote, local_port)
            .unwrap();
        let handle = sockets.add(sock);

        let mut sent = 0usize;
        let mut received = Vec::new();
        let mut tmp = [0u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(5);

        while Instant::now() < deadline {
            self.step_engine_bridge(engine, &mut sockets);
            let s = sockets.get_mut::<tcp::Socket>(handle);
            if s.can_send() && sent < payload.len() {
                let n = s.send_slice(&payload[sent..]).unwrap();
                sent += n;
            }
            while s.can_recv() {
                let n = s.recv_slice(&mut tmp).unwrap();
                if n > 0 {
                    received.extend_from_slice(&tmp[..n]);
                }
            }
            if !s.may_recv()
                && !s.can_recv()
                && (!received.is_empty()
                    || matches!(
                        s.state(),
                        State::Closed | State::CloseWait | State::TimeWait
                    ))
            {
                break;
            }
            if s.state() == State::Closed {
                break;
            }
            self.step_engine_bridge(engine, &mut sockets);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        received
    }

    pub async fn tls_exchange(
        &mut self,
        engine: &TunEngine,
        dst: SocketAddr,
        sni_host: &str,
        ca_der: &[u8],
        http_request: &[u8],
    ) -> Vec<u8> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(ca_der.to_vec())).unwrap();
        let config = Arc::new(
            zniff_core::tls_provider::tls_client_config_builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let server_name = ServerName::try_from(sni_host.to_string()).unwrap();
        let mut tls = ClientConnection::new(config, server_name).unwrap();

        let mut sockets = SocketSet::new(vec![]);
        let mut sock = tcp::Socket::new(
            SocketBuffer::new(vec![0u8; 32 * 1024]),
            SocketBuffer::new(vec![0u8; 32 * 1024]),
        );
        sock.set_nagle_enabled(false);
        sock.set_ack_delay(None);
        let local_port = self.alloc_port();
        let remote = (
            match dst.ip() {
                IpAddr::V4(v4) => IpAddress::Ipv4(v4),
                IpAddr::V6(v6) => IpAddress::Ipv6(v6),
            },
            dst.port(),
        );
        sock.connect(self.iface.context(), remote, local_port)
            .unwrap();
        let handle = sockets.add(sock);

        let mut req_written = false;
        let mut plaintext_out = Vec::new();
        let mut tcp_rx_buf = [0u8; 8192];
        let mut tls_tx_buf = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(6);

        while Instant::now() < deadline {
            self.step_engine_bridge(engine, &mut sockets);
            let s = sockets.get_mut::<tcp::Socket>(handle);

            if s.is_active() && s.may_send() {
                if !tls.is_handshaking() && !req_written {
                    tls.writer().write_all(http_request).unwrap();
                    req_written = true;
                }
                while tls.wants_write() {
                    tls.write_tls(&mut tls_tx_buf).unwrap();
                }
                if !tls_tx_buf.is_empty() && s.can_send() {
                    let n = s.send_slice(&tls_tx_buf).unwrap();
                    tls_tx_buf.drain(..n);
                }
            }

            let mut got_bytes = false;
            while s.can_recv() {
                let n = s.recv_slice(&mut tcp_rx_buf).unwrap();
                if n > 0 {
                    got_bytes = true;
                    let mut cursor = std::io::Cursor::new(&tcp_rx_buf[..n]);
                    tls.read_tls(&mut cursor).unwrap();
                }
            }
            if got_bytes {
                let state = tls.process_new_packets().unwrap();
                if state.plaintext_bytes_to_read() > 0 {
                    let mut pt = vec![0u8; state.plaintext_bytes_to_read()];
                    let n = tls.reader().read(&mut pt).unwrap();
                    plaintext_out.extend_from_slice(&pt[..n]);
                }
                if state.peer_has_closed() {
                    break;
                }
            }
            if (!s.may_recv() && !s.can_recv() && req_written) || s.state() == State::Closed {
                break;
            }

            self.step_engine_bridge(engine, &mut sockets);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        plaintext_out
    }

    fn step_engine_bridge(&mut self, engine: &TunEngine, sockets: &mut SocketSet<'_>) {
        while let Some(pkt) = engine.pop_packet() {
            self.device.rx.push_back(pkt);
        }
        for _ in 0..4 {
            let res = self.iface.poll(self.now(), &mut self.device, sockets);
            while let Some(pkt) = self.device.tx.pop_front() {
                let _ = engine.push_packet(&pkt);
            }
            if res == PollResult::None {
                break;
            }
        }
    }
}
