//! UDP transparent NAT relay with DNS/FakeDNS interception and bounded session table.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use crate::config::DnsMode;
use crate::dns::{DnsMapper, DnsQueryOutcome};
use crate::memory::{MemoryMonitor, TunStatsCounters};
use crate::packet::{FlowTuple, build_icmp_port_unreachable, build_udp_ip_packet};
use crate::stack::OutboundHub;

const UDP_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const UDP_SESSION_QUEUE_CAP: usize = 64;
const UDP_RECV_BUF_BYTES: usize = 4096;

#[derive(Clone)]
struct UdpSessionHandle {
    tx: mpsc::Sender<Vec<u8>>,
}

struct UdpRelayState {
    sessions: HashMap<FlowTuple, UdpSessionHandle>,
    order: VecDeque<FlowTuple>,
}

/// Bounded UDP NAT relay handling DNS/FakeDNS and general UDP passthrough over TUN.
pub struct UdpRelay {
    dns: Arc<DnsMapper>,
    outbound: Arc<OutboundHub>,
    stats: Arc<TunStatsCounters>,
    memory: Arc<MemoryMonitor>,
    runtime: tokio::runtime::Handle,
    state: Arc<Mutex<UdpRelayState>>,
}

impl UdpRelay {
    pub fn new(
        dns: Arc<DnsMapper>,
        outbound: Arc<OutboundHub>,
        stats: Arc<TunStatsCounters>,
        memory: Arc<MemoryMonitor>,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            dns,
            outbound,
            stats,
            memory,
            runtime,
            state: Arc::new(Mutex::new(UdpRelayState {
                sessions: HashMap::new(),
                order: VecDeque::new(),
            })),
        }
    }

    /// Processes an incoming UDP packet extracted from TUN.
    pub fn handle_packet(&self, tuple: FlowTuple, payload: &[u8], orig_ip_packet: &[u8]) {
        if tuple.dst.port() == 53 && self.dns.config().mode != DnsMode::Passthrough {
            self.stats.dns_queries.fetch_add(1, Ordering::Relaxed);
            match self.dns.handle_query(payload) {
                DnsQueryOutcome::SyntheticReply(reply) => {
                    self.stats.fakedns_hits.fetch_add(1, Ordering::Relaxed);
                    if let Some(pkt) = build_udp_ip_packet(tuple.dst, tuple.src, &reply) {
                        self.outbound.emit(pkt);
                    }
                    return;
                }
                DnsQueryOutcome::RelayUpstream => {
                    self.forward_datagram(
                        tuple,
                        Some(self.dns.config().upstream_dns),
                        None,
                        true,
                        payload.to_vec(),
                    );
                    return;
                }
            }
        }

        if DnsMapper::is_fake_ip(tuple.dst.ip()) {
            if tuple.dst.port() == 443 && self.dns.config().drop_quic_on_fakedns {
                if let Some(icmp) =
                    build_icmp_port_unreachable(tuple.dst.ip(), tuple.src.ip(), orig_ip_packet)
                {
                    self.outbound.emit(icmp);
                }
                return;
            }
            if let Some(domain) = self.dns.lookup_ip(tuple.dst.ip()) {
                self.forward_datagram(tuple, None, Some(domain), false, payload.to_vec());
                return;
            }
            // Unknown FakeDNS address has no upstream target; reject with ICMP unreachable.
            if let Some(icmp) =
                build_icmp_port_unreachable(tuple.dst.ip(), tuple.src.ip(), orig_ip_packet)
            {
                self.outbound.emit(icmp);
            }
            return;
        }

        self.forward_datagram(tuple, Some(tuple.dst), None, false, payload.to_vec());
    }

    fn forward_datagram(
        &self,
        tuple: FlowTuple,
        direct_target: Option<SocketAddr>,
        fakedns_domain: Option<Arc<str>>,
        snoop_dns: bool,
        payload: Vec<u8>,
    ) {
        let sender = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.sessions.get(&tuple) {
                existing.tx.clone()
            } else {
                let cap = self.memory.effective_max_udp_sessions();
                while guard.sessions.len() >= cap {
                    let Some(oldest) = guard.order.pop_front() else {
                        break;
                    };
                    if guard.sessions.remove(&oldest).is_some() {
                        self.stats.udp_active.fetch_sub(1, Ordering::Relaxed);
                    }
                }
                let (tx, rx) = mpsc::channel(UDP_SESSION_QUEUE_CAP);
                guard
                    .sessions
                    .insert(tuple, UdpSessionHandle { tx: tx.clone() });
                guard.order.push_back(tuple);
                self.stats.udp_active.fetch_add(1, Ordering::Relaxed);
                self.stats.udp_total.fetch_add(1, Ordering::Relaxed);
                self.spawn_nat_task(tuple, direct_target, fakedns_domain, snoop_dns, rx);
                tx
            }
        };

        if sender.try_send(payload).is_err() {
            self.stats.dropped_packets.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn spawn_nat_task(
        &self,
        tuple: FlowTuple,
        direct_target: Option<SocketAddr>,
        fakedns_domain: Option<Arc<str>>,
        snoop_dns: bool,
        rx: mpsc::Receiver<Vec<u8>>,
    ) {
        let ctx = UdpNatTaskCtx {
            tuple,
            direct_target,
            fakedns_domain,
            snoop_dns,
            dns: Arc::clone(&self.dns),
            outbound: Arc::clone(&self.outbound),
            stats: Arc::clone(&self.stats),
            state: Arc::clone(&self.state),
        };
        self.runtime.spawn(run_udp_nat_session(ctx, rx));
    }

    /// Drops all active UDP relay sessions (used on engine stop).
    pub fn clear(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cleared = guard.sessions.len();
        guard.sessions.clear();
        guard.order.clear();
        if cleared > 0 {
            self.stats.udp_active.store(0, Ordering::Relaxed);
        }
    }
}

struct UdpNatTaskCtx {
    tuple: FlowTuple,
    direct_target: Option<SocketAddr>,
    fakedns_domain: Option<Arc<str>>,
    snoop_dns: bool,
    dns: Arc<DnsMapper>,
    outbound: Arc<OutboundHub>,
    stats: Arc<TunStatsCounters>,
    state: Arc<Mutex<UdpRelayState>>,
}

async fn resolve_udp_target(
    tuple: FlowTuple,
    direct_target: Option<SocketAddr>,
    fakedns_domain: Option<&str>,
) -> Option<SocketAddr> {
    if let Some(addr) = direct_target {
        return Some(addr);
    }
    let domain = fakedns_domain?;
    let mut addrs = tokio::net::lookup_host((domain, tuple.dst.port()))
        .await
        .ok()?;
    addrs.next()
}

async fn bind_matching_udp(target: SocketAddr) -> std::io::Result<UdpSocket> {
    let bind_ip = match target {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    let sock = UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await?;
    sock.connect(target).await?;
    Ok(sock)
}

async fn run_udp_nat_session(ctx: UdpNatTaskCtx, mut rx: mpsc::Receiver<Vec<u8>>) {
    let target =
        resolve_udp_target(ctx.tuple, ctx.direct_target, ctx.fakedns_domain.as_deref()).await;
    if let Some(target_addr) = target
        && let Ok(socket) = bind_matching_udp(target_addr).await
    {
        pump_udp_nat_loop(&ctx, &socket, &mut rx).await;
    }

    let mut guard = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if guard.sessions.remove(&ctx.tuple).is_some() {
        guard.order.retain(|item| *item != ctx.tuple);
        ctx.stats.udp_active.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn pump_udp_nat_loop(
    ctx: &UdpNatTaskCtx,
    socket: &UdpSocket,
    rx: &mut mpsc::Receiver<Vec<u8>>,
) {
    let mut buf = [0u8; UDP_RECV_BUF_BYTES];
    let idle = tokio::time::sleep(UDP_IDLE_TIMEOUT);
    tokio::pin!(idle);

    loop {
        tokio::select! {
            _ = &mut idle => break,
            maybe_pkt = rx.recv() => {
                let Some(pkt) = maybe_pkt else { break };
                idle.as_mut().reset(tokio::time::Instant::now() + UDP_IDLE_TIMEOUT);
                if socket.send(&pkt).await.is_err() {
                    break;
                }
            }
            recv_res = socket.recv(&mut buf) => {
                let Ok(len) = recv_res else { break };
                idle.as_mut().reset(tokio::time::Instant::now() + UDP_IDLE_TIMEOUT);
                let payload = &buf[..len];
                if ctx.snoop_dns {
                    ctx.dns.snoop_response(payload);
                }
                if let Some(ip_pkt) = build_udp_ip_packet(ctx.tuple.dst, ctx.tuple.src, payload) {
                    ctx.outbound.emit(ip_pkt);
                }
            }
        }
    }
}
