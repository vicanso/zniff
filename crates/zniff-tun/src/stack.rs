//! `smoltcp` userspace TCP/IP stack driver and async `TunTcpStream` adapter.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use arc_swap::ArcSwapOption;

use smoltcp::iface::{Config as IfaceConfig, Interface, PollResult, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{self, SocketBuffer, State};
use smoltcp::time::{Duration as SmolDuration, Instant as SmolInstant};
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, Ipv4Address, Ipv6Address};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{Notify, mpsc, watch};

use crate::dns::DnsMapper;
use crate::memory::TunStatsCounters;
use crate::packet::{FlowTuple, InboundPacket, inspect_ip_packet, to_smol_ip};
use crate::router::{RouterContext, TcpFlowMeta, handle_tcp_flow};
use crate::udp::UdpRelay;

const TIME_WAIT_LINGER: std::time::Duration = std::time::Duration::from_secs(2);
const SOCKET_IDLE_TIMEOUT_SECS: u64 = 30;
const EGRESS_FLAG_DATA: u8 = 1 << 0;
const EGRESS_FLAG_EOF: u8 = 1 << 1;

/// C-ABI compatible outbound packet callback signature.
pub type PacketCallbackFn = unsafe extern "C" fn(ctx: *mut c_void, data: *const u8, len: usize);

#[derive(Clone, Copy)]
struct RegisteredCallback {
    func: PacketCallbackFn,
    ctx: usize,
}

/// Outbound TUN packet sink supporting both C callback push and bounded queue pull (`pop_packet`).
pub struct OutboundHub {
    queue_cap: usize,
    queue: Mutex<VecDeque<Vec<u8>>>,
    callback: ArcSwapOption<RegisteredCallback>,
    stats: Arc<TunStatsCounters>,
    notify: Notify,
}

impl OutboundHub {
    pub fn new(queue_cap: usize, stats: Arc<TunStatsCounters>) -> Self {
        Self {
            queue_cap: queue_cap.max(64),
            queue: Mutex::new(VecDeque::new()),
            callback: ArcSwapOption::empty(),
            stats,
            notify: Notify::new(),
        }
    }

    /// Registers or clears the synchronous outbound packet callback.
    pub fn set_callback(&self, func: Option<PacketCallbackFn>, ctx: *mut c_void) {
        self.callback.store(func.map(|f| {
            Arc::new(RegisteredCallback {
                func: f,
                ctx: ctx as usize,
            })
        }));
    }

    /// Emits a single outbound L3 IP packet to the callback or bounded queue.
    pub fn emit(&self, packet: Vec<u8>) {
        self.stats.packets_out.fetch_add(1, Ordering::Relaxed);
        self.stats
            .bytes_out
            .fetch_add(packet.len() as u64, Ordering::Relaxed);

        if let Some(cb) = self.callback.load().as_ref().map(|arc| **arc) {
            // SAFETY: Caller registered valid callback/context pair via FFI until stop/destroy.
            unsafe {
                (cb.func)(cb.ctx as *mut c_void, packet.as_ptr(), packet.len());
            }
            return;
        }

        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= self.queue_cap {
            q.pop_front();
            self.stats.dropped_packets.fetch_add(1, Ordering::Relaxed);
        }
        q.push_back(packet);
        drop(q);
        self.notify.notify_one();
    }

    /// Pops the next queued outbound IP packet without blocking.
    pub fn try_pop(&self) -> Option<Vec<u8>> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }

    /// Pops the next queued outbound IP packet only if its length fits within `max_len`.
    /// Returns `Some(Err(required_len))` without dropping the packet if `max_len` is too small.
    pub fn try_pop_fitting(&self, max_len: usize) -> Option<Result<Vec<u8>, usize>> {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let front_len = q.front()?.len();
        if front_len > max_len {
            return Some(Err(front_len));
        }
        q.pop_front().map(Ok)
    }

    /// Waits asynchronously for the next queued outbound IP packet (used by `tun_fd` writer and tests).
    pub async fn pop_async(&self, shutdown: &mut watch::Receiver<bool>) -> Option<Vec<u8>> {
        loop {
            if let Some(pkt) = self.try_pop() {
                return Some(pkt);
            }
            if *shutdown.borrow() {
                return None;
            }
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        return self.try_pop();
                    }
                }
            }
        }
    }

    pub fn clear(&self) {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

struct TcpPipeShared {
    ingress: VecDeque<u8>,
    egress: VecDeque<u8>,
    ingress_eof: bool,
    egress_eof: bool,
    reset: bool,
    need_rx_notify: bool,
    capacity: usize,
    reader_waker: Option<Waker>,
    writer_waker: Option<Waker>,
    stack_notify: Arc<Notify>,
    egress_flags: Arc<AtomicU8>,
}

impl TcpPipeShared {
    fn new(capacity: usize, stack_notify: Arc<Notify>, egress_flags: Arc<AtomicU8>) -> Self {
        Self {
            ingress: VecDeque::new(),
            egress: VecDeque::new(),
            ingress_eof: false,
            egress_eof: false,
            reset: false,
            need_rx_notify: false,
            capacity: capacity.max(1024),
            reader_waker: None,
            writer_waker: None,
            stack_notify,
            egress_flags,
        }
    }

    fn clear_egress_and_shrink(&mut self) {
        self.egress.clear();
        self.egress.shrink_to_fit();
        self.egress_flags.store(0, Ordering::Release);
    }

    fn refresh_egress_flags(&self, close_issued: bool) {
        let mut flags = 0u8;
        if !self.egress.is_empty() {
            flags |= EGRESS_FLAG_DATA;
        }
        if self.egress_eof && !close_issued {
            flags |= EGRESS_FLAG_EOF;
        }
        self.egress_flags.store(flags, Ordering::Release);
    }

    fn ingress_free(&self) -> usize {
        self.capacity.saturating_sub(self.ingress.len())
    }

    fn egress_free(&self) -> usize {
        self.capacity.saturating_sub(self.egress.len())
    }
}

/// Async bidirectional TCP stream backed by a `smoltcp` socket inside [`StackDriver`].
pub struct TunTcpStream {
    shared: Arc<Mutex<TcpPipeShared>>,
}

impl AsyncRead for TunTcpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.ingress.is_empty() {
            let want = buf.remaining().min(guard.ingress.len());
            let (first, second) = guard.ingress.as_slices();
            let n1 = want.min(first.len());
            buf.put_slice(&first[..n1]);
            let rem = want - n1;
            if rem > 0 {
                buf.put_slice(&second[..rem]);
            }
            guard.ingress.drain(..want);
            if guard.ingress.is_empty() && (guard.ingress_eof || guard.reset) {
                guard.ingress.shrink_to_fit();
            }
            if guard.need_rx_notify && guard.ingress_free() > 0 {
                guard.need_rx_notify = false;
                guard.stack_notify.notify_one();
            }
            return Poll::Ready(Ok(()));
        }
        if guard.ingress_eof {
            return Poll::Ready(Ok(()));
        }
        if guard.reset {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "TCP connection reset",
            )));
        }
        guard.reader_waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl AsyncWrite for TunTcpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if guard.reset {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "TCP connection reset",
            )));
        }
        if guard.egress_eof {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "write after shutdown",
            )));
        }
        let free = guard.egress_free();
        if free == 0 {
            guard.writer_waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let take = free.min(buf.len());
        guard.egress.extend(&buf[..take]);
        guard
            .egress_flags
            .fetch_or(EGRESS_FLAG_DATA, Ordering::Release);
        guard.stack_notify.notify_one();
        Poll::Ready(Ok(take))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.egress.is_empty() {
            guard.stack_notify.notify_one();
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.egress_eof = true;
        guard
            .egress_flags
            .fetch_or(EGRESS_FLAG_EOF, Ordering::Release);
        guard.stack_notify.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TunTcpStream {
    fn drop(&mut self) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.egress_eof {
            guard.egress_eof = true;
            guard
                .egress_flags
                .fetch_or(EGRESS_FLAG_EOF, Ordering::Release);
            guard.stack_notify.notify_one();
        }
        guard.ingress.clear();
        guard.ingress.shrink_to_fit();
    }
}

struct TunDevice {
    mtu: usize,
    rx_queue: VecDeque<Vec<u8>>,
    tx_queue: VecDeque<Vec<u8>>,
}

impl TunDevice {
    fn new(mtu: usize) -> Self {
        Self {
            mtu,
            rx_queue: VecDeque::new(),
            tx_queue: VecDeque::new(),
        }
    }
}

struct TunRxToken(Vec<u8>);

impl RxToken for TunRxToken {
    fn consume<R, F>(mut self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&mut self.0)
    }
}

struct TunTxToken<'a>(&'a mut VecDeque<Vec<u8>>);

impl TxToken for TunTxToken<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let res = f(&mut buf);
        self.0.push_back(buf);
        res
    }
}

impl Device for TunDevice {
    type RxToken<'a>
        = TunRxToken
    where
        Self: 'a;
    type TxToken<'a>
        = TunTxToken<'a>
    where
        Self: 'a;

    fn receive(
        &mut self,
        _timestamp: SmolInstant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let pkt = self.rx_queue.pop_front()?;
        Some((TunRxToken(pkt), TunTxToken(&mut self.tx_queue)))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        Some(TunTxToken(&mut self.tx_queue))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps.checksum = ChecksumCapabilities::default();
        caps
    }
}

struct ActiveTcpEntry {
    handle: SocketHandle,
    shared: Arc<Mutex<TcpPipeShared>>,
    egress_flags: Arc<AtomicU8>,
    close_issued: bool,
    ingress_eof_sent: bool,
    terminated: bool,
    time_wait_since: Option<Instant>,
}

/// Parameters needed to construct and run the `smoltcp` stack event loop.
pub struct StackDriverConfig {
    pub mtu: usize,
    pub tcp_buffer_bytes: usize,
    pub pressure_tcp_buffer_bytes: usize,
    pub client_label: String,
    pub dns: Arc<DnsMapper>,
    pub udp_relay: Arc<UdpRelay>,
    pub outbound: Arc<OutboundHub>,
    pub router_ctx: Arc<RouterContext>,
    pub runtime: tokio::runtime::Handle,
    pub stack_notify: Arc<Notify>,
}

/// Runs the `smoltcp` TCP/IP stack event loop until `shutdown` becomes `true`.
pub async fn run_stack_loop(
    cfg: StackDriverConfig,
    mut rx: mpsc::Receiver<Vec<u8>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let start = Instant::now();
    let mut device = TunDevice::new(cfg.mtu);
    let mut iface = build_interface(&mut device, smol_now(start));
    let mut sockets = SocketSet::new(vec![]);
    let mut active_tcp: HashMap<FlowTuple, ActiveTcpEntry> = HashMap::new();

    loop {
        if *shutdown.borrow() {
            break;
        }
        let now = smol_now(start);
        drain_inbound_packets(
            &cfg,
            &mut rx,
            &mut device,
            &mut iface,
            &mut sockets,
            &mut active_tcp,
            now,
        );
        pump_tcp_sockets(&mut sockets, &mut active_tcp);

        for _ in 0..4 {
            let res = iface.poll(now, &mut device, &mut sockets);
            pump_tcp_sockets(&mut sockets, &mut active_tcp);
            if res == PollResult::None {
                break;
            }
        }

        flush_device_tx(&mut device, &cfg.outbound);
        reap_finished_sockets(&mut sockets, &mut active_tcp, &cfg.router_ctx.stats);

        let delay =
            compute_stack_sleep_delay(iface.poll_delay(now, &sockets), &active_tcp, Instant::now());
        let sleep_fut = async {
            match delay {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            maybe_pkt = rx.recv() => {
                if let Some(pkt) = maybe_pkt {
                    process_single_packet(&cfg, pkt, &mut device, &mut iface, &mut sockets, &mut active_tcp, smol_now(start));
                } else {
                    break;
                }
            }
            _ = cfg.stack_notify.notified() => {}
            _ = sleep_fut => {}
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    for (_, entry) in active_tcp.drain() {
        let mut guard = entry.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.reset = true;
        if let Some(w) = guard.reader_waker.take() {
            w.wake();
        }
        if let Some(w) = guard.writer_waker.take() {
            w.wake();
        }
    }
    cfg.router_ctx.stats.tcp_active.store(0, Ordering::Relaxed);
}

fn smol_now(start: Instant) -> SmolInstant {
    let micros = start.elapsed().as_micros().min(i64::MAX as u128) as i64;
    SmolInstant::from_micros(micros)
}

fn build_interface(device: &mut TunDevice, now: SmolInstant) -> Interface {
    let mut config = IfaceConfig::new(HardwareAddress::Ip);
    config.random_seed = 0x5A4E_4946_465F_5455;
    let mut iface = Interface::new(config, device, now);
    let v4_gw = Ipv4Address::new(10, 0, 0, 1);
    let v6_gw = Ipv6Address::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0xffff);
    iface.update_ip_addrs(|addrs| {
        let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(v4_gw), 24));
        let _ = addrs.push(IpCidr::new(IpAddress::Ipv6(v6_gw), 64));
    });
    let _ = iface.routes_mut().add_default_ipv4_route(v4_gw);
    let _ = iface.routes_mut().add_default_ipv6_route(v6_gw);
    iface.set_any_ip(true);
    iface
}

fn drain_inbound_packets(
    cfg: &StackDriverConfig,
    rx: &mut mpsc::Receiver<Vec<u8>>,
    device: &mut TunDevice,
    iface: &mut Interface,
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
    now: SmolInstant,
) {
    for _ in 0..64 {
        let Ok(pkt) = rx.try_recv() else { break };
        process_single_packet(cfg, pkt, device, iface, sockets, active_tcp, now);
    }
}

fn process_single_packet(
    cfg: &StackDriverConfig,
    pkt: Vec<u8>,
    device: &mut TunDevice,
    iface: &mut Interface,
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
    now: SmolInstant,
) {
    match inspect_ip_packet(&pkt) {
        Some(InboundPacket::Udp { tuple, payload, .. }) => {
            cfg.udp_relay.handle_packet(tuple, payload, &pkt);
        }
        Some(InboundPacket::Tcp { tuple, is_pure_syn }) => {
            if is_pure_syn {
                ensure_tcp_listener(cfg, tuple, sockets, active_tcp);
            }
            device.rx_queue.push_back(pkt);
            let _ = iface.poll_ingress_single(now, device, sockets);
        }
        Some(InboundPacket::OtherIp) => {
            device.rx_queue.push_back(pkt);
            let _ = iface.poll_ingress_single(now, device, sockets);
        }
        None => {
            cfg.router_ctx
                .stats
                .dropped_packets
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn ensure_tcp_listener(
    cfg: &StackDriverConfig,
    tuple: FlowTuple,
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
) {
    if let Some(existing) = active_tcp.get(&tuple) {
        let state = sockets.get::<tcp::Socket>(existing.handle).state();
        let recyclable = matches!(
            state,
            State::Closed | State::TimeWait | State::Closing | State::LastAck
        );
        if !recyclable {
            return;
        }
        if let Some(old) = active_tcp.remove(&tuple) {
            sockets.get_mut::<tcp::Socket>(old.handle).abort();
            sockets.remove(old.handle);
            cfg.router_ctx
                .stats
                .tcp_active
                .fetch_sub(1, Ordering::Relaxed);
        }
    }

    let cap = cfg.router_ctx.memory.effective_max_tcp_flows();
    if active_tcp.len() >= cap {
        cfg.router_ctx
            .stats
            .dropped_packets
            .fetch_add(1, Ordering::Relaxed);
        return;
    }

    let buf_size = if cfg.router_ctx.memory.is_active() {
        cfg.pressure_tcp_buffer_bytes
    } else {
        cfg.tcp_buffer_bytes
    };
    let mut socket = tcp::Socket::new(
        SocketBuffer::new(vec![0u8; buf_size]),
        SocketBuffer::new(vec![0u8; buf_size]),
    );
    socket.set_nagle_enabled(false);
    socket.set_ack_delay(None);
    socket.set_timeout(Some(SmolDuration::from_secs(SOCKET_IDLE_TIMEOUT_SECS)));

    if socket
        .listen((to_smol_ip(tuple.dst.ip()), tuple.dst.port()))
        .is_err()
    {
        return;
    }

    let handle = sockets.add(socket);
    let egress_flags = Arc::new(AtomicU8::new(0));
    let shared = Arc::new(Mutex::new(TcpPipeShared::new(
        buf_size,
        Arc::clone(&cfg.stack_notify),
        Arc::clone(&egress_flags),
    )));
    active_tcp.insert(
        tuple,
        ActiveTcpEntry {
            handle,
            shared: Arc::clone(&shared),
            egress_flags,
            close_issued: false,
            ingress_eof_sent: false,
            terminated: false,
            time_wait_since: None,
        },
    );
    cfg.router_ctx
        .stats
        .tcp_active
        .fetch_add(1, Ordering::Relaxed);
    cfg.router_ctx
        .stats
        .tcp_total
        .fetch_add(1, Ordering::Relaxed);

    let resolved_host = cfg.dns.lookup_ip(tuple.dst.ip());
    let meta = TcpFlowMeta {
        src_addr: tuple.src,
        dst_addr: tuple.dst,
        resolved_host,
        client_label: cfg.client_label.clone(),
    };
    let stream = TunTcpStream { shared };
    let router_ctx = Arc::clone(&cfg.router_ctx);
    cfg.runtime.spawn(handle_tcp_flow(stream, meta, router_ctx));
}

fn compute_stack_sleep_delay(
    poll_delay: Option<SmolDuration>,
    active_tcp: &HashMap<FlowTuple, ActiveTcpEntry>,
    wall_now: Instant,
) -> Option<std::time::Duration> {
    let mut best = poll_delay.map(|d| std::time::Duration::from_micros(d.total_micros()));
    for entry in active_tcp.values() {
        if let Some(since) = entry.time_wait_since {
            let remaining =
                TIME_WAIT_LINGER.saturating_sub(wall_now.saturating_duration_since(since));
            best = Some(match best {
                Some(cur) => cur.min(remaining),
                None => remaining,
            });
        }
    }
    best
}

fn pump_tcp_sockets(
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
) {
    for entry in active_tcp.values_mut() {
        let socket = sockets.get_mut::<tcp::Socket>(entry.handle);
        pump_single_tcp_entry(entry, socket);
    }
}

fn drain_socket_rx_into_pipe(
    socket: &mut tcp::Socket<'_>,
    pipe: &mut TcpPipeShared,
) -> (bool, bool) {
    let mut woke_reader = false;
    let mut drained_all = true;
    while socket.can_recv() {
        let free = pipe.ingress_free();
        if free == 0 {
            pipe.need_rx_notify = true;
            drained_all = false;
            break;
        }
        match socket.recv(|chunk| {
            let take = chunk.len().min(free);
            if take > 0 {
                pipe.ingress.extend(&chunk[..take]);
            }
            (take, take)
        }) {
            Ok(n) if n > 0 => {
                pipe.need_rx_notify = false;
                woke_reader = true;
            }
            _ => break,
        }
    }
    (woke_reader, drained_all)
}

fn pump_single_tcp_entry(entry: &mut ActiveTcpEntry, socket: &mut tcp::Socket<'_>) {
    if entry.terminated {
        return;
    }
    let state = socket.state();
    if state == State::TimeWait && entry.time_wait_since.is_some() && !socket.can_recv() {
        return;
    }
    let can_recv = socket.can_recv();
    let can_send = socket.can_send();
    let handshake_done = !matches!(state, State::Listen | State::SynReceived | State::SynSent);
    let may_need_eof = handshake_done && !can_recv && !socket.may_recv() && !entry.ingress_eof_sent;
    let egress_flags = entry.egress_flags.load(Ordering::Acquire);
    let need_send = can_send && (egress_flags & EGRESS_FLAG_DATA) != 0;
    let need_close = !entry.close_issued
        && (egress_flags & (EGRESS_FLAG_DATA | EGRESS_FLAG_EOF)) == EGRESS_FLAG_EOF;
    let entering_terminal = matches!(state, State::Closed | State::TimeWait);
    if !can_recv && !need_send && !need_close && !may_need_eof && !entering_terminal {
        return;
    }

    let mut pipe = entry.shared.lock().unwrap_or_else(|e| e.into_inner());
    let (mut woke_reader, drained_all_rx) = drain_socket_rx_into_pipe(socket, &mut pipe);
    let mut woke_writer = false;
    if handshake_done && !socket.can_recv() && !socket.may_recv() && !pipe.ingress_eof {
        pipe.ingress_eof = true;
        entry.ingress_eof_sent = true;
        woke_reader = true;
    }
    while socket.can_send() && !pipe.egress.is_empty() {
        let (first, _) = pipe.egress.as_slices();
        match socket.send_slice(first) {
            Ok(n) if n > 0 => {
                pipe.egress.drain(..n);
                woke_writer = true;
            }
            _ => break,
        }
    }
    if pipe.egress_eof && pipe.egress.is_empty() && !entry.close_issued {
        socket.close();
        entry.close_issued = true;
    }
    if entering_terminal {
        if !pipe.ingress_eof {
            pipe.ingress_eof = true;
            entry.ingress_eof_sent = true;
            woke_reader = true;
        }
        if !pipe.egress_eof {
            pipe.reset = true;
            woke_writer = true;
        }
        pipe.clear_egress_and_shrink();
        if pipe.ingress.is_empty() || Arc::strong_count(&entry.shared) == 1 {
            pipe.ingress.clear();
            pipe.ingress.shrink_to_fit();
        }
        if drained_all_rx && !socket.can_recv() {
            entry.terminated = true;
        }
    } else {
        pipe.refresh_egress_flags(entry.close_issued);
    }
    if woke_reader && let Some(w) = pipe.reader_waker.take() {
        w.wake();
    }
    if woke_writer && let Some(w) = pipe.writer_waker.take() {
        w.wake();
    }
}

fn flush_device_tx(device: &mut TunDevice, outbound: &OutboundHub) {
    while let Some(pkt) = device.tx_queue.pop_front() {
        outbound.emit(pkt);
    }
}

fn reap_finished_sockets(
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
    stats: &TunStatsCounters,
) {
    let now = Instant::now();
    let mut to_remove = Vec::new();
    for (&tuple, entry) in active_tcp.iter_mut() {
        let state = sockets.get::<tcp::Socket>(entry.handle).state();
        match state {
            State::Closed => to_remove.push(tuple),
            State::TimeWait => {
                let since = *entry.time_wait_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= TIME_WAIT_LINGER {
                    to_remove.push(tuple);
                }
            }
            _ => {}
        }
    }
    for tuple in to_remove {
        if let Some(entry) = active_tcp.remove(&tuple) {
            sockets.remove(entry.handle);
            stats.tcp_active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::task::{Context, Poll};
    use tokio::io::AsyncWrite;

    unsafe extern "C" fn collect_cb(ctx: *mut c_void, data: *const u8, len: usize) {
        let sink = unsafe { &*(ctx as *const Mutex<Vec<Vec<u8>>>) };
        let slice = unsafe { std::slice::from_raw_parts(data, len) };
        sink.lock().unwrap().push(slice.to_vec());
    }

    #[test]
    fn compute_stack_sleep_delay_idle_and_time_wait() {
        let mut active_tcp = HashMap::new();
        let now = Instant::now();
        assert_eq!(compute_stack_sleep_delay(None, &active_tcp, now), None);
        assert_eq!(
            compute_stack_sleep_delay(Some(SmolDuration::from_millis(750)), &active_tcp, now),
            Some(std::time::Duration::from_millis(750))
        );

        let notify = Arc::new(Notify::new());
        let egress_flags = Arc::new(AtomicU8::new(0));
        let mut sockets = SocketSet::new(vec![]);
        let handle = sockets.add(tcp::Socket::new(
            SocketBuffer::new(vec![0; 64]),
            SocketBuffer::new(vec![0; 64]),
        ));
        let tuple = FlowTuple {
            src: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)), 1234),
            dst: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443),
        };
        active_tcp.insert(
            tuple,
            ActiveTcpEntry {
                handle,
                shared: Arc::new(Mutex::new(TcpPipeShared::new(1024, notify, egress_flags))),
                egress_flags: Arc::new(AtomicU8::new(0)),
                close_issued: true,
                ingress_eof_sent: true,
                terminated: true,
                time_wait_since: Some(now - std::time::Duration::from_millis(1500)),
            },
        );
        let remaining = compute_stack_sleep_delay(None, &active_tcp, now).unwrap();
        assert!(remaining <= std::time::Duration::from_millis(550));
    }

    #[test]
    fn outbound_hub_callback_invoked_lock_free_without_queuing() {
        let stats = Arc::new(TunStatsCounters::default());
        let hub = OutboundHub::new(64, Arc::clone(&stats));
        let captured: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
        let ctx_ptr = (&captured as *const Mutex<Vec<Vec<u8>>>) as *mut c_void;

        hub.set_callback(Some(collect_cb), ctx_ptr);
        hub.emit(vec![4, 5, 6]);
        assert!(hub.try_pop().is_none());
        assert_eq!(captured.lock().unwrap().as_slice(), &[vec![4, 5, 6]]);

        hub.set_callback(None, std::ptr::null_mut());
        hub.emit(vec![7, 8]);
        assert_eq!(hub.try_pop(), Some(vec![7, 8]));
        assert_eq!(stats.packets_out.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn tcp_pipe_shrinks_buffers_and_poll_flush_skips_empty_notify() {
        let notify = Arc::new(Notify::new());
        let egress_flags = Arc::new(AtomicU8::new(0));
        let shared = Arc::new(Mutex::new(TcpPipeShared::new(
            4096,
            Arc::clone(&notify),
            Arc::clone(&egress_flags),
        )));
        {
            let mut g = shared.lock().unwrap();
            g.ingress.extend(vec![1u8; 4096]);
            g.ingress.clear();
            g.egress.extend(vec![2u8; 4096]);
            g.egress.clear();
        }
        let mut stream = TunTcpStream {
            shared: Arc::clone(&shared),
        };
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(matches!(
            Pin::new(&mut stream).poll_flush(&mut cx),
            Poll::Ready(Ok(()))
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), notify.notified())
                .await
                .is_err(),
            "empty poll_flush must not wake the stack loop"
        );

        assert!(matches!(
            Pin::new(&mut stream).poll_write(&mut cx, b"hi"),
            Poll::Ready(Ok(2))
        ));
        assert!(matches!(
            Pin::new(&mut stream).poll_flush(&mut cx),
            Poll::Ready(Ok(()))
        ));
        assert_ne!(egress_flags.load(Ordering::Acquire) & EGRESS_FLAG_DATA, 0);

        {
            let mut g = shared.lock().unwrap();
            g.clear_egress_and_shrink();
            assert_eq!(g.egress.capacity(), 0);
            assert_eq!(egress_flags.load(Ordering::Acquire), 0);
        }
        drop(stream);
        assert_eq!(shared.lock().unwrap().ingress.capacity(), 0);
    }
}
