//! Lightweight mobile TUN packet engine (`smoltcp` + `zniff-core` MITM/RingLog + DesktopBridge + FFI/JNI).

pub mod config;
pub mod dns;
pub mod ffi;
pub mod jni_bridge;
pub mod memory;
pub mod packet;
pub mod router;
pub mod stack;
pub mod tun_fd;
pub mod udp;

use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};
use arc_swap::ArcSwapOption;
use tokio::sync::{Notify, mpsc, watch};
use zniff_core::ca::Ca;
use zniff_core::proxy::{FlowSink, Hub, ProxyLimits, RingLogFlowSink};
use zniff_core::ring_log::{RingLogConfig, RingLogSink};

pub use config::{
    BridgeAuthMode, CaptureMode, DesktopBridgeConfig, DnsConfig, DnsMode, MemoryThresholds,
    RulesReloadPayload, TunConfig, TunStats,
};
use dns::DnsMapper;
use memory::{MemoryMonitor, TunStatsCounters};
use router::RouterContext;
use stack::{OutboundHub, PacketCallbackFn, StackDriverConfig, run_stack_loop};
use udp::UdpRelay;

const INBOUND_CHANNEL_CAP: usize = 1024;

struct RunningState {
    shutdown_tx: watch::Sender<bool>,
    udp_relay: Arc<UdpRelay>,
    worker_thread: Option<JoinHandle<()>>,
}

/// Core userspace TUN interception & forwarding engine for mobile VPN extensions.
pub struct TunEngine {
    cfg: TunConfig,
    ca: Arc<Ca>,
    ring: Arc<RingLogSink>,
    hub: Arc<Hub>,
    dns: Arc<DnsMapper>,
    mode: Arc<RwLock<CaptureMode>>,
    memory: Arc<MemoryMonitor>,
    stats: Arc<TunStatsCounters>,
    outbound: Arc<OutboundHub>,
    inbound_tx: ArcSwapOption<mpsc::Sender<Vec<u8>>>,
    running: Mutex<Option<RunningState>>,
}

impl TunEngine {
    /// Initializes CA, cross-process `RingLogSink`, mobile-profile `Hub`, DNS mapper, and memory monitor.
    pub fn new(config: TunConfig) -> Result<Self> {
        let cfg = config.sanitized();
        let ca = Arc::new(Ca::open_in_dir(&cfg.ca_dir).context("open mobile zniff CA")?);
        let ring_cfg = RingLogConfig {
            dir: cfg.ring_dir.clone(),
            segment_size: cfg.ring_segment_size,
            max_total_size: cfg.ring_max_total_size,
            inline_body_threshold: cfg.ring_inline_threshold,
            max_body_bytes: zniff_core::session::BODY_CAP,
        };
        let ring = Arc::new(RingLogSink::open(ring_cfg).context("open capture ring log")?);
        let sink: Arc<dyn FlowSink> = Arc::new(RingLogFlowSink::new(Arc::clone(&ring)));

        let mut limits = ProxyLimits::mobile_extension();
        limits.memory_pressure_threshold_bytes = None;
        let mut hub_mut = Hub::with_limits_and_sink(Arc::clone(&ca), limits, sink)?;
        for der in &cfg.extra_root_certs_der {
            hub_mut.add_trust_anchor_der(der);
        }
        let hub = Arc::new(hub_mut);
        let memory = Arc::new(MemoryMonitor::new(cfg.memory));

        apply_initial_hub_settings(&hub, &cfg)?;

        let stats = Arc::new(TunStatsCounters::default());
        let outbound = Arc::new(OutboundHub::new(cfg.outbound_queue_cap, Arc::clone(&stats)));
        let dns = Arc::new(DnsMapper::new(cfg.dns.clone()));
        let mode = Arc::new(RwLock::new(cfg.mode.clone()));

        Ok(Self {
            cfg,
            ca,
            ring,
            hub,
            dns,
            mode,
            memory,
            stats,
            outbound,
            inbound_tx: ArcSwapOption::empty(),
            running: Mutex::new(None),
        })
    }

    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    pub fn ca(&self) -> &Arc<Ca> {
        &self.ca
    }

    pub fn ring(&self) -> &Arc<RingLogSink> {
        &self.ring
    }

    pub fn dns(&self) -> &Arc<DnsMapper> {
        &self.dns
    }

    pub fn set_packet_callback(&self, cb: Option<PacketCallbackFn>, ctx: *mut c_void) {
        self.outbound.set_callback(cb, ctx);
    }

    /// Starts the engine using a dedicated lightweight Tokio runtime thread (1-2 workers).
    pub fn start(&self) -> Result<()> {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Ok(());
        }
        let worker_threads = self.cfg.worker_threads;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_CHANNEL_CAP);
        let stack_notify = Arc::new(Notify::new());

        let driver_parts = self.build_driver_parts(Arc::clone(&stack_notify));
        let thread = std::thread::Builder::new()
            .name("zniff-tun-rt".to_string())
            .spawn(move || {
                let runtime_res = if worker_threads <= 1 {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                } else {
                    tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(worker_threads)
                        .enable_all()
                        .build()
                };
                let runtime = match runtime_res {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!("tokio runtime: {err}")));
                        return;
                    }
                };
                let handle = runtime.handle().clone();
                let (cfg, udp_relay) = driver_parts(handle);
                let _ = ready_tx.send(Ok(udp_relay));
                runtime.block_on(run_stack_loop(cfg, inbound_rx, shutdown_rx));
            })
            .context("spawn zniff-tun runtime thread")?;

        let udp_relay = ready_rx.recv().context("runtime startup aborted")??;
        self.inbound_tx.store(Some(Arc::new(inbound_tx)));
        *guard = Some(RunningState {
            shutdown_tx,
            udp_relay,
            worker_thread: Some(thread),
        });
        Ok(())
    }

    /// Spawns the `smoltcp` packet loop onto an existing Tokio runtime handle (ideal for async callers/tests).
    pub fn spawn_on(&self, handle: &tokio::runtime::Handle) -> Result<()> {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Ok(());
        }
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_CHANNEL_CAP);
        let stack_notify = Arc::new(Notify::new());
        let builder = self.build_driver_parts(stack_notify);
        let (cfg, udp_relay) = builder(handle.clone());
        handle.spawn(run_stack_loop(cfg, inbound_rx, shutdown_rx));
        self.inbound_tx.store(Some(Arc::new(inbound_tx)));
        *guard = Some(RunningState {
            shutdown_tx,
            udp_relay,
            worker_thread: None,
        });
        Ok(())
    }

    /// Starts the engine and attaches a Unix TUN file descriptor for kernel-to-user packet I/O.
    #[cfg(unix)]
    pub fn start_fd(&self, tun_fd: i32, take_ownership: bool, has_pi_header: bool) -> Result<()> {
        let owned = tun_fd::prepare_tun_fd(tun_fd, take_ownership)?;
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            bail!("engine already running");
        }
        let worker_threads = self.cfg.worker_threads;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_CHANNEL_CAP);
        let stack_notify = Arc::new(Notify::new());
        let mtu = self.cfg.mtu;
        let outbound = Arc::clone(&self.outbound);
        let stats = Arc::clone(&self.stats);
        let fd_inbound = inbound_tx.clone();
        let builder = self.build_driver_parts(stack_notify);

        let thread = std::thread::Builder::new()
            .name("zniff-tun-fd-rt".to_string())
            .spawn(move || {
                let runtime_res = if worker_threads <= 1 {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                } else {
                    tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(worker_threads)
                        .enable_all()
                        .build()
                };
                let runtime = match runtime_res {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = ready_tx.send(Err(anyhow::anyhow!("tokio runtime: {err}")));
                        return;
                    }
                };
                let handle = runtime.handle().clone();
                let (cfg, udp_relay) = builder(handle.clone());
                let fd_shutdown = shutdown_rx.clone();
                handle.spawn(tun_fd::run_tun_fd_loop(
                    owned,
                    mtu,
                    has_pi_header,
                    fd_inbound,
                    outbound,
                    stats,
                    fd_shutdown,
                ));
                let _ = ready_tx.send(Ok(udp_relay));
                runtime.block_on(run_stack_loop(cfg, inbound_rx, shutdown_rx));
            })
            .context("spawn zniff-tun fd runtime thread")?;

        let udp_relay = ready_rx.recv().context("fd runtime startup aborted")??;
        self.inbound_tx.store(Some(Arc::new(inbound_tx)));
        *guard = Some(RunningState {
            shutdown_tx,
            udp_relay,
            worker_thread: Some(thread),
        });
        Ok(())
    }

    fn build_driver_parts(
        &self,
        stack_notify: Arc<Notify>,
    ) -> impl FnOnce(tokio::runtime::Handle) -> (StackDriverConfig, Arc<UdpRelay>) + 'static {
        let dns = Arc::clone(&self.dns);
        let outbound = Arc::clone(&self.outbound);
        let stats = Arc::clone(&self.stats);
        let memory = Arc::clone(&self.memory);
        let hub = Arc::clone(&self.hub);
        let mode = Arc::clone(&self.mode);
        let mtu = self.cfg.mtu;
        let tcp_buffer_bytes = self.cfg.tcp_buffer_bytes;
        let pressure_tcp_buffer_bytes = self.cfg.pressure_tcp_buffer_bytes;
        let client_label = self.cfg.client_label.clone();

        move |runtime| {
            let udp_relay = Arc::new(UdpRelay::new(
                Arc::clone(&dns),
                Arc::clone(&outbound),
                Arc::clone(&stats),
                Arc::clone(&memory),
                runtime.clone(),
            ));
            let router_ctx = Arc::new(RouterContext {
                hub,
                mode,
                memory,
                stats,
            });
            let cfg = StackDriverConfig {
                mtu,
                tcp_buffer_bytes,
                pressure_tcp_buffer_bytes,
                client_label,
                dns,
                udp_relay: Arc::clone(&udp_relay),
                outbound,
                router_ctx,
                runtime,
                stack_notify,
            };
            (cfg, udp_relay)
        }
    }

    /// Stops the packet loop, drains active UDP NAT sessions, and joins the worker thread if owned.
    pub fn stop(&self) {
        self.inbound_tx.store(None);
        let state = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut st) = state {
            let _ = st.shutdown_tx.send(true);
            st.udp_relay.clear();
            if let Some(thread) = st.worker_thread.take() {
                let _ = thread.join();
            }
        }
        self.outbound.clear();
    }

    /// Pushes one raw L3 IPv4/IPv6 packet from the platform TUN device into the engine.
    pub fn push_packet(&self, packet: &[u8]) -> Result<()> {
        if packet.is_empty() {
            return Ok(());
        }
        let guard = self.inbound_tx.load();
        let Some(tx) = guard.as_deref() else {
            bail!("zniff-tun engine is not running");
        };
        self.stats.packets_in.fetch_add(1, Ordering::Relaxed);
        self.stats
            .bytes_in
            .fetch_add(packet.len() as u64, Ordering::Relaxed);
        if tx.try_send(packet.to_vec()).is_err() {
            self.stats.dropped_packets.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Pushes an owned raw L3 IPv4/IPv6 packet into the engine without cloning its byte buffer.
    pub fn push_owned_packet(&self, packet: Vec<u8>) -> Result<()> {
        if packet.is_empty() {
            return Ok(());
        }
        let guard = self.inbound_tx.load();
        let Some(tx) = guard.as_deref() else {
            bail!("zniff-tun engine is not running");
        };
        self.stats.packets_in.fetch_add(1, Ordering::Relaxed);
        self.stats
            .bytes_in
            .fetch_add(packet.len() as u64, Ordering::Relaxed);
        if tx.try_send(packet).is_err() {
            self.stats.dropped_packets.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Pops the next queued outbound L3 IP packet when not using a synchronous callback.
    pub fn pop_packet(&self) -> Option<Vec<u8>> {
        self.outbound.try_pop()
    }

    /// Copies the next queued outbound IP packet directly into a caller-owned FFI buffer.
    pub(crate) fn peek_pop_packet_or_copy(
        &self,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> Option<i32> {
        let cap = if out_buf.is_null() { 0 } else { out_cap };
        match self.outbound.try_pop_fitting(cap)? {
            Ok(pkt) => {
                // SAFETY: Non-null `out_len` validated by FFI caller; `out_buf` has >= `pkt.len()`.
                unsafe {
                    *out_len = pkt.len();
                    std::ptr::copy_nonoverlapping(pkt.as_ptr(), out_buf, pkt.len());
                }
                Some(ffi::ZNIFF_TUN_OK)
            }
            Err(needed) => {
                // SAFETY: Non-null `out_len` validated by FFI caller.
                unsafe { *out_len = needed };
                Some(ffi::ZNIFF_TUN_ERR_BUFFER_TOO_SMALL)
            }
        }
    }

    /// Hot-reloads declarative rules, rule groups, bypass, or allow-hosts without dropping active TCP streams.
    pub fn reload_rules(&self, payload: &str) -> Result<()> {
        let trimmed = payload.trim();
        if trimmed.starts_with('{') {
            let parsed: RulesReloadPayload =
                serde_json::from_str(trimmed).context("invalid RulesReloadPayload JSON")?;
            if let Some(groups) = parsed.rule_groups {
                self.hub.set_rule_groups(&groups);
            }
            if let Some(text) = parsed.rules_text {
                self.hub.set_rules(&text);
            }
            if let Some(enabled) = parsed.rules_enabled {
                self.hub.set_rules_enabled(enabled);
            }
            if let Some(bypass) = parsed.bypass_text {
                self.hub.set_bypass(&bypass);
            }
            if let Some(allow) = parsed.allow_hosts_text {
                self.hub
                    .set_allow_hosts(&allow)
                    .map_err(|e| anyhow::anyhow!(e))?;
            }
            return Ok(());
        }
        self.hub.set_rules(payload);
        Ok(())
    }

    /// Switches routing mode at runtime (`LocalMitm` vs `DesktopBridge`).
    pub fn set_mode(&self, mode: CaptureMode) -> Result<()> {
        if let CaptureMode::DesktopBridge(ref cfg) = mode
            && cfg.normalized_endpoint().is_empty()
        {
            bail!("desktop_bridge endpoint cannot be empty");
        }
        *self.mode.write().unwrap_or_else(|e| e.into_inner()) = mode;
        Ok(())
    }

    /// Parses JSON `CaptureMode` and switches routing mode at runtime.
    pub fn set_mode_json(&self, mode_json: &str) -> Result<()> {
        let mode: CaptureMode =
            serde_json::from_str(mode_json).context("invalid CaptureMode JSON")?;
        self.set_mode(mode)
    }

    /// Clears captured flows by advancing the cross-process ring log epoch.
    pub fn clear_ring(&self) -> Result<()> {
        let _ = self.ring.clear()?;
        Ok(())
    }

    /// Reports OS available memory and process RSS; returns `true` if memory-pressure mode is active.
    pub fn report_memory_pressure(&self, available_bytes: u64, rss_bytes: u64) -> bool {
        self.report_memory_pressure_opt(Some(available_bytes), Some(rss_bytes))
    }

    /// Reports optional available/RSS memory measurements; returns `true` if pressure is active.
    pub fn report_memory_pressure_opt(
        &self,
        available_bytes: Option<u64>,
        rss_bytes: Option<u64>,
    ) -> bool {
        self.memory.report(available_bytes, rss_bytes, &self.hub)
    }

    /// Returns current packet, TCP/UDP, DNS/FakeDNS, memory, and ring-log counters.
    pub fn stats(&self) -> TunStats {
        self.stats
            .snapshot(&self.memory, self.ring.epoch(), self.ring.total_bytes())
    }
}

impl Drop for TunEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn apply_initial_hub_settings(hub: &Hub, cfg: &TunConfig) -> Result<()> {
    hub.configure_allow_hosts(&cfg.allow_hosts_text, cfg.allow_hosts_strict, false);
    if !cfg.bypass_text.is_empty() {
        hub.set_bypass(&cfg.bypass_text);
    }
    if !cfg.rule_groups.is_empty() {
        hub.set_rule_groups(&cfg.rule_groups);
    }
    if !cfg.rules_text.is_empty() {
        hub.set_rules(&cfg.rules_text);
    }
    hub.set_rules_enabled(cfg.rules_enabled);
    if !cfg.upstream_proxy.is_empty() {
        hub.set_upstream(&cfg.upstream_proxy);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    static LIB_TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

    fn temp_engine_cfg() -> (PathBuf, TunConfig) {
        let seq = LIB_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("zniff-tun-lib-test-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = TunConfig::new(dir.join("ca"), dir.join("ring"));
        (dir, cfg)
    }

    #[tokio::test]
    async fn memory_pressure_driven_without_probe_and_push_owned_packet() {
        let (dir, cfg) = temp_engine_cfg();
        let engine = TunEngine::new(cfg).unwrap();
        assert!(!engine.hub().is_memory_pressure_active());
        assert!(engine.push_owned_packet(vec![1, 2, 3]).is_err());

        // MemoryMonitor drives Hub's pressure flag directly even with threshold probe removed.
        assert!(engine.report_memory_pressure(4 * 1024 * 1024, 96 * 1024 * 1024));
        assert!(engine.hub().is_memory_pressure_active());

        engine.spawn_on(&tokio::runtime::Handle::current()).unwrap();
        engine
            .push_owned_packet(vec![0x45, 0x00, 0x00, 0x14])
            .unwrap();
        assert_eq!(engine.stats().packets_in, 1);

        engine.stop();
        assert!(
            engine
                .push_owned_packet(vec![0x45, 0x00, 0x00, 0x14])
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
