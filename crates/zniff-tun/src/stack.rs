//! `smoltcp` userspace TCP/IP stack driver and async `TunTcpStream` adapter.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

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
    callback: Mutex<Option<RegisteredCallback>>,
    stats: Arc<TunStatsCounters>,
    notify: Notify,
}

impl OutboundHub {
    pub fn new(queue_cap: usize, stats: Arc<TunStatsCounters>) -> Self {
        Self {
            queue_cap: queue_cap.max(64),
            queue: Mutex::new(VecDeque::new()),
            callback: Mutex::new(None),
            stats,
            notify: Notify::new(),
        }
    }

    /// Registers or clears the synchronous outbound packet callback.
    pub fn set_callback(&self, func: Option<PacketCallbackFn>, ctx: *mut c_void) {
        let mut guard = self.callback.lock().unwrap_or_else(|e| e.into_inner());
        *guard = func.map(|f| RegisteredCallback {
            func: f,
            ctx: ctx as usize,
        });
    }

    /// Emits a single outbound L3 IP packet to the callback or bounded queue.
    pub fn emit(&self, packet: Vec<u8>) {
        self.stats.packets_out.fetch_add(1, Ordering::Relaxed);
        self.stats
            .bytes_out
            .fetch_add(packet.len() as u64, Ordering::Relaxed);

        let cb = *self.callback.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cb) = cb {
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
}

impl TcpPipeShared {
    fn new(capacity: usize, stack_notify: Arc<Notify>) -> Self {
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
        }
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
        guard.stack_notify.notify_one();
        Poll::Ready(Ok(take))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.stack_notify.notify_one();
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.egress_eof = true;
        guard.stack_notify.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TunTcpStream {
    fn drop(&mut self) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.egress_eof {
            guard.egress_eof = true;
            guard.stack_notify.notify_one();
        }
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
    close_issued: bool,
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

        let delay = iface
            .poll_delay(now, &sockets)
            .map(|d| {
                std::time::Duration::from_micros(d.total_micros())
                    .min(std::time::Duration::from_millis(250))
            })
            .unwrap_or_else(|| std::time::Duration::from_millis(250));

        tokio::select! {
            maybe_pkt = rx.recv() => {
                if let Some(pkt) = maybe_pkt {
                    process_single_packet(&cfg, pkt, &mut device, &mut iface, &mut sockets, &mut active_tcp, smol_now(start));
                } else {
                    break;
                }
            }
            _ = cfg.stack_notify.notified() => {}
            _ = tokio::time::sleep(delay) => {}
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
    let shared = Arc::new(Mutex::new(TcpPipeShared::new(
        buf_size,
        Arc::clone(&cfg.stack_notify),
    )));
    active_tcp.insert(
        tuple,
        ActiveTcpEntry {
            handle,
            shared: Arc::clone(&shared),
            close_issued: false,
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

fn pump_tcp_sockets(
    sockets: &mut SocketSet<'_>,
    active_tcp: &mut HashMap<FlowTuple, ActiveTcpEntry>,
) {
    let mut scratch = [0u8; 8192];
    for entry in active_tcp.values_mut() {
        let socket = sockets.get_mut::<tcp::Socket>(entry.handle);
        let mut pipe = entry.shared.lock().unwrap_or_else(|e| e.into_inner());
        let mut woke_reader = false;
        let mut woke_writer = false;

        while socket.can_recv() {
            let free = pipe.ingress_free();
            if free == 0 {
                pipe.need_rx_notify = true;
                break;
            }
            let want = free.min(scratch.len());
            match socket.recv_slice(&mut scratch[..want]) {
                Ok(n) if n > 0 => {
                    pipe.ingress.extend(&scratch[..n]);
                    pipe.need_rx_notify = false;
                    woke_reader = true;
                }
                _ => break,
            }
        }

        let handshake_done = !matches!(
            socket.state(),
            State::Listen | State::SynReceived | State::SynSent
        );
        if handshake_done && !socket.can_recv() && !socket.may_recv() && !pipe.ingress_eof {
            pipe.ingress_eof = true;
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

        if socket.state() == State::Closed {
            if !pipe.ingress_eof {
                pipe.ingress_eof = true;
                woke_reader = true;
            }
            if !pipe.egress_eof {
                pipe.reset = true;
                woke_writer = true;
            }
        }

        if woke_reader && let Some(w) = pipe.reader_waker.take() {
            w.wake();
        }
        if woke_writer && let Some(w) = pipe.writer_waker.take() {
            w.wake();
        }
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
