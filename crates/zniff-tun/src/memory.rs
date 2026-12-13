//! Memory-pressure hysteresis monitor and runtime counters for mobile VPN extensions.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use zniff_core::proxy::Hub;

use crate::config::{MemoryThresholds, TunStats};

/// Lock-free telemetry counters updated by packet ingress, stack, UDP relay, and router.
#[derive(Debug, Default)]
pub struct TunStatsCounters {
    pub packets_in: AtomicU64,
    pub packets_out: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub tcp_active: AtomicUsize,
    pub tcp_total: AtomicU64,
    pub udp_active: AtomicUsize,
    pub udp_total: AtomicU64,
    pub dns_queries: AtomicU64,
    pub fakedns_hits: AtomicU64,
    pub mitm_flows: AtomicU64,
    pub bridge_flows: AtomicU64,
    pub pressure_passthroughs: AtomicU64,
    pub dropped_packets: AtomicU64,
}

impl TunStatsCounters {
    pub fn snapshot(
        &self,
        memory: &MemoryMonitor,
        ring_epoch: u64,
        ring_total_bytes: u64,
    ) -> TunStats {
        TunStats {
            packets_in: self.packets_in.load(Ordering::Relaxed),
            packets_out: self.packets_out.load(Ordering::Relaxed),
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
            tcp_active: self.tcp_active.load(Ordering::Relaxed) as u64,
            tcp_total: self.tcp_total.load(Ordering::Relaxed),
            udp_active: self.udp_active.load(Ordering::Relaxed) as u64,
            udp_total: self.udp_total.load(Ordering::Relaxed),
            dns_queries: self.dns_queries.load(Ordering::Relaxed),
            fakedns_hits: self.fakedns_hits.load(Ordering::Relaxed),
            mitm_flows: self.mitm_flows.load(Ordering::Relaxed),
            bridge_flows: self.bridge_flows.load(Ordering::Relaxed),
            pressure_passthroughs: self.pressure_passthroughs.load(Ordering::Relaxed),
            dropped_packets: self.dropped_packets.load(Ordering::Relaxed),
            memory_pressure_active: u8::from(memory.is_active()),
            _reserved: [0; 7],
            last_rss_bytes: memory.last_rss_bytes(),
            last_available_bytes: memory.last_available_bytes(),
            ring_epoch,
            ring_total_bytes,
        }
    }
}

/// Evaluates available Jetsam headroom and RSS footprint against [`MemoryThresholds`].
#[derive(Debug)]
pub struct MemoryMonitor {
    thresholds: MemoryThresholds,
    active: AtomicBool,
    explicit_override: AtomicBool,
    has_rss: AtomicBool,
    has_available: AtomicBool,
    last_rss_bytes: AtomicU64,
    last_available_bytes: AtomicU64,
}

impl MemoryMonitor {
    pub fn new(thresholds: MemoryThresholds) -> Self {
        Self {
            thresholds: thresholds.sanitized(),
            active: AtomicBool::new(false),
            explicit_override: AtomicBool::new(false),
            has_rss: AtomicBool::new(false),
            has_available: AtomicBool::new(false),
            last_rss_bytes: AtomicU64::new(0),
            last_available_bytes: AtomicU64::new(u64::MAX),
        }
    }

    pub fn thresholds(&self) -> MemoryThresholds {
        self.thresholds
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire) || self.explicit_override.load(Ordering::Acquire)
    }

    pub fn last_rss_bytes(&self) -> u64 {
        self.last_rss_bytes.load(Ordering::Relaxed)
    }

    pub fn last_available_bytes(&self) -> u64 {
        self.last_available_bytes.load(Ordering::Relaxed)
    }

    /// Returns the active TCP flow ceiling (tightened when pressure is active).
    pub fn effective_max_tcp_flows(&self) -> usize {
        if self.is_active() {
            (self.thresholds.max_tcp_flows / 2).max(16)
        } else {
            self.thresholds.max_tcp_flows
        }
    }

    /// Returns the active UDP NAT session ceiling (tightened when pressure is active).
    pub fn effective_max_udp_sessions(&self) -> usize {
        if self.is_active() {
            (self.thresholds.max_udp_sessions / 2).max(8)
        } else {
            self.thresholds.max_udp_sessions
        }
    }

    /// Explicitly forces or clears OS memory-warning degradation and syncs `hub`.
    pub fn set_explicit_pressure(&self, active: bool, hub: &Hub) -> bool {
        self.explicit_override.store(active, Ordering::Release);
        let effective = self.is_active();
        hub.set_memory_pressure(effective);
        effective
    }

    /// Reports observed available memory and/or resident RSS bytes, updating pressure state.
    pub fn report(&self, available_bytes: Option<u64>, rss_bytes: Option<u64>, hub: &Hub) -> bool {
        if let Some(avail) = available_bytes {
            self.last_available_bytes.store(avail, Ordering::Relaxed);
            self.has_available.store(true, Ordering::Release);
        }
        if let Some(rss) = rss_bytes {
            self.last_rss_bytes.store(rss, Ordering::Relaxed);
            self.has_rss.store(true, Ordering::Release);
        }

        if self.explicit_override.load(Ordering::Acquire) {
            self.active.store(true, Ordering::Release);
            hub.set_memory_pressure(true);
            return true;
        }

        let cur_active = self.active.load(Ordering::Acquire);
        let avail_val = self
            .has_available
            .load(Ordering::Acquire)
            .then(|| self.last_available_bytes.load(Ordering::Relaxed));
        let rss_val = self
            .has_rss
            .load(Ordering::Acquire)
            .then(|| self.last_rss_bytes.load(Ordering::Relaxed));

        let next_active = if !cur_active {
            let rss_tripped = rss_val.is_some_and(|r| r >= self.thresholds.rss_high_bytes);
            let avail_tripped = avail_val.is_some_and(|a| a < self.thresholds.min_available_bytes);
            rss_tripped || avail_tripped
        } else {
            let rss_safe = rss_val.is_none_or(|r| r < self.thresholds.rss_low_bytes);
            let avail_safe = avail_val.is_none_or(|a| a >= self.thresholds.recover_available_bytes);
            !(rss_safe && avail_safe)
        };

        self.active.store(next_active, Ordering::Release);
        hub.set_memory_pressure(next_active);
        next_active
    }
}
