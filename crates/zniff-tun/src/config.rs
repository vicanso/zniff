//! Configuration, routing modes, memory thresholds, and runtime telemetry types.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zniff_core::config::RuleGroup;
use zniff_core::ring_log::{
    DEFAULT_INLINE_BODY_THRESHOLD, DEFAULT_MAX_TOTAL_SIZE, DEFAULT_SEGMENT_SIZE,
};

pub const DEFAULT_TUN_MTU: usize = 1500;
pub const DEFAULT_TCP_BUFFER_BYTES: usize = 16 * 1024;
pub const DEFAULT_PRESSURE_TCP_BUFFER_BYTES: usize = 4 * 1024;
pub const DEFAULT_RSS_HIGH_BYTES: u64 = 32 * 1024 * 1024;
pub const DEFAULT_RSS_LOW_BYTES: u64 = 24 * 1024 * 1024;
pub const DEFAULT_MIN_AVAILABLE_BYTES: u64 = 15 * 1024 * 1024;
pub const DEFAULT_RECOVER_AVAILABLE_BYTES: u64 = 20 * 1024 * 1024;
pub const DEFAULT_MAX_TCP_FLOWS: usize = 256;
pub const DEFAULT_MAX_UDP_SESSIONS: usize = 256;
pub const DEFAULT_DNS_TTL_SECS: u32 = 5;
pub const DEFAULT_DNS_CACHE_MAX_ENTRIES: usize = 4096;
pub const DEFAULT_OUTBOUND_QUEUE_CAP: usize = 2048;

fn default_mtu() -> usize {
    DEFAULT_TUN_MTU
}

fn default_tcp_buf() -> usize {
    DEFAULT_TCP_BUFFER_BYTES
}

fn default_pressure_tcp_buf() -> usize {
    DEFAULT_PRESSURE_TCP_BUFFER_BYTES
}

fn default_ring_segment_size() -> u64 {
    DEFAULT_SEGMENT_SIZE
}

fn default_ring_max_total_size() -> u64 {
    DEFAULT_MAX_TOTAL_SIZE
}

fn default_ring_inline_threshold() -> usize {
    DEFAULT_INLINE_BODY_THRESHOLD
}

fn default_worker_threads() -> usize {
    1
}

fn default_outbound_queue_cap() -> usize {
    DEFAULT_OUTBOUND_QUEUE_CAP
}

/// Authentication scheme used when tunneling to a paired desktop bridge proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BridgeAuthMode {
    #[default]
    Bearer,
    Basic,
}

/// Configuration for tunneling TUN flows to a paired desktop `zniff` proxy/bridge endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopBridgeConfig {
    pub endpoint: String,
    pub token: String,
    #[serde(default)]
    pub device_label: String,
    #[serde(default)]
    pub auth_mode: BridgeAuthMode,
}

impl DesktopBridgeConfig {
    /// Normalizes `endpoint` by stripping an optional `http://` prefix and trailing slashes.
    pub fn normalized_endpoint(&self) -> String {
        let trimmed = self.endpoint.trim();
        let without_scheme = trimmed
            .strip_prefix("http://")
            .or_else(|| trimmed.strip_prefix("HTTP://"))
            .unwrap_or(trimmed);
        without_scheme.trim_end_matches('/').to_string()
    }

    /// Sanitizes `device_label` to prevent HTTP header injection.
    pub fn sanitized_device_label(&self) -> String {
        self.device_label
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(128)
            .collect::<String>()
            .trim()
            .to_string()
    }
}

/// Active routing mode for intercepted TUN TCP flows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CaptureMode {
    #[default]
    LocalMitm,
    DesktopBridge(DesktopBridgeConfig),
}

/// DNS handling strategy inside `zniff-tun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DnsMode {
    /// Answers `A`/`AAAA` queries with synthetic FakeDNS IPs (`198.18.0.0/15`, `fd7a:115c:a1e0::/48`).
    #[default]
    FakeDns,
    /// Relays queries to `upstream_dns` and snoops `A`/`AAAA` answers into the IP-to-domain table.
    RelayAndSnoop,
    /// Forwards UDP:53 verbatim like any other UDP flow without DNS parsing.
    Passthrough,
}

fn default_upstream_dns() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 53))
}

fn default_dns_ttl() -> u32 {
    DEFAULT_DNS_TTL_SECS
}

fn default_dns_max_entries() -> usize {
    DEFAULT_DNS_CACHE_MAX_ENTRIES
}

/// DNS & FakeDNS configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfig {
    #[serde(default)]
    pub mode: DnsMode,
    #[serde(default = "default_upstream_dns")]
    pub upstream_dns: SocketAddr,
    #[serde(default = "default_dns_ttl")]
    pub ttl_secs: u32,
    #[serde(default = "default_dns_max_entries")]
    pub max_entries: usize,
    /// Rejects outbound UDP:443 QUIC packets with ICMP Port Unreachable in `FakeDns` and
    /// `RelayAndSnoop` modes so clients fall back to HTTPS over TCP.
    #[serde(default)]
    pub drop_quic_on_fakedns: bool,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            mode: DnsMode::FakeDns,
            upstream_dns: default_upstream_dns(),
            ttl_secs: DEFAULT_DNS_TTL_SECS,
            max_entries: DEFAULT_DNS_CACHE_MAX_ENTRIES,
            drop_quic_on_fakedns: false,
        }
    }
}

/// Hysteresis thresholds for iOS/Android VPN extension memory-pressure self-protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryThresholds {
    pub rss_high_bytes: u64,
    pub rss_low_bytes: u64,
    pub min_available_bytes: u64,
    pub recover_available_bytes: u64,
    pub max_tcp_flows: usize,
    pub max_udp_sessions: usize,
}

impl Default for MemoryThresholds {
    fn default() -> Self {
        Self {
            rss_high_bytes: DEFAULT_RSS_HIGH_BYTES,
            rss_low_bytes: DEFAULT_RSS_LOW_BYTES,
            min_available_bytes: DEFAULT_MIN_AVAILABLE_BYTES,
            recover_available_bytes: DEFAULT_RECOVER_AVAILABLE_BYTES,
            max_tcp_flows: DEFAULT_MAX_TCP_FLOWS,
            max_udp_sessions: DEFAULT_MAX_UDP_SESSIONS,
        }
    }
}

impl MemoryThresholds {
    /// Returns sanitized thresholds ensuring low <= high and recover >= min_available.
    pub fn sanitized(&self) -> Self {
        let rss_high = self.rss_high_bytes.max(1024 * 1024);
        let rss_low = self.rss_low_bytes.min(rss_high);
        let min_avail = self.min_available_bytes;
        let recover_avail = self.recover_available_bytes.max(min_avail);
        Self {
            rss_high_bytes: rss_high,
            rss_low_bytes: rss_low,
            min_available_bytes: min_avail,
            recover_available_bytes: recover_avail,
            max_tcp_flows: self.max_tcp_flows.max(8),
            max_udp_sessions: self.max_udp_sessions.max(8),
        }
    }
}

/// Top-level configuration for creating a [`crate::TunEngine`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunConfig {
    pub ca_dir: PathBuf,
    pub ring_dir: PathBuf,
    #[serde(default)]
    pub mode: CaptureMode,
    #[serde(default)]
    pub client_label: String,
    #[serde(default = "default_mtu")]
    pub mtu: usize,
    #[serde(default = "default_tcp_buf")]
    pub tcp_buffer_bytes: usize,
    #[serde(default = "default_pressure_tcp_buf")]
    pub pressure_tcp_buffer_bytes: usize,
    #[serde(default = "default_ring_segment_size")]
    pub ring_segment_size: u64,
    #[serde(default = "default_ring_max_total_size")]
    pub ring_max_total_size: u64,
    #[serde(default = "default_ring_inline_threshold")]
    pub ring_inline_threshold: usize,
    #[serde(default)]
    pub rules_text: String,
    #[serde(default)]
    pub rule_groups: Vec<RuleGroup>,
    #[serde(default = "default_true")]
    pub rules_enabled: bool,
    #[serde(default)]
    pub bypass_text: String,
    #[serde(default)]
    pub allow_hosts_text: String,
    #[serde(default)]
    pub allow_hosts_strict: bool,
    #[serde(default)]
    pub upstream_proxy: String,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub memory: MemoryThresholds,
    #[serde(default = "default_worker_threads")]
    pub worker_threads: usize,
    #[serde(default = "default_outbound_queue_cap")]
    pub outbound_queue_cap: usize,
    #[serde(skip)]
    pub extra_root_certs_der: Vec<Vec<u8>>,
}

fn default_true() -> bool {
    true
}

impl TunConfig {
    /// Creates a [`TunConfig`] with mobile-extension defaults for `ca_dir` and `ring_dir`.
    pub fn new(ca_dir: impl Into<PathBuf>, ring_dir: impl Into<PathBuf>) -> Self {
        Self {
            ca_dir: ca_dir.into(),
            ring_dir: ring_dir.into(),
            mode: CaptureMode::LocalMitm,
            client_label: String::new(),
            mtu: DEFAULT_TUN_MTU,
            tcp_buffer_bytes: DEFAULT_TCP_BUFFER_BYTES,
            pressure_tcp_buffer_bytes: DEFAULT_PRESSURE_TCP_BUFFER_BYTES,
            ring_segment_size: DEFAULT_SEGMENT_SIZE,
            ring_max_total_size: DEFAULT_MAX_TOTAL_SIZE,
            ring_inline_threshold: DEFAULT_INLINE_BODY_THRESHOLD,
            rules_text: String::new(),
            rule_groups: Vec::new(),
            rules_enabled: true,
            bypass_text: String::new(),
            allow_hosts_text: String::new(),
            allow_hosts_strict: false,
            upstream_proxy: String::new(),
            dns: DnsConfig::default(),
            memory: MemoryThresholds::default(),
            worker_threads: 1,
            outbound_queue_cap: DEFAULT_OUTBOUND_QUEUE_CAP,
            extra_root_certs_der: Vec::new(),
        }
    }

    /// Clamps operational bounds to safe minimums/maximums for mobile extensions.
    pub fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.mtu = self.mtu.clamp(576, 9000);
        out.tcp_buffer_bytes = self.tcp_buffer_bytes.clamp(4 * 1024, 256 * 1024);
        out.pressure_tcp_buffer_bytes = self
            .pressure_tcp_buffer_bytes
            .clamp(2 * 1024, out.tcp_buffer_bytes);
        out.worker_threads = self.worker_threads.clamp(1, 2);
        out.outbound_queue_cap = self.outbound_queue_cap.clamp(64, 16_384);
        out.memory = self.memory.sanitized();
        out.dns.ttl_secs = self.dns.ttl_secs.clamp(1, 300);
        out.dns.max_entries = self.dns.max_entries.clamp(64, 16_384);
        out
    }
}

/// Hot-reload payload accepted by `reload_rules` / `zniff_tun_reload_rules`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RulesReloadPayload {
    #[serde(default)]
    pub rules_text: Option<String>,
    #[serde(default)]
    pub rule_groups: Option<Vec<RuleGroup>>,
    #[serde(default)]
    pub rules_enabled: Option<bool>,
    #[serde(default)]
    pub bypass_text: Option<String>,
    #[serde(default)]
    pub allow_hosts_text: Option<String>,
}

/// Runtime packet, flow, memory, and ring-log statistics.
///
/// Layout is C-ABI compatible (`#[repr(C)]`) for direct exposure through `zniff_tun_stats`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunStats {
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub tcp_active: u64,
    pub tcp_total: u64,
    pub udp_active: u64,
    pub udp_total: u64,
    pub dns_queries: u64,
    pub fakedns_hits: u64,
    pub mitm_flows: u64,
    pub bridge_flows: u64,
    pub pressure_passthroughs: u64,
    pub dropped_packets: u64,
    pub memory_pressure_active: u8,
    pub _reserved: [u8; 7],
    pub last_rss_bytes: u64,
    pub last_available_bytes: u64,
    pub ring_epoch: u64,
    pub ring_total_bytes: u64,
}

/// Formats `host` and `port` as an authority string (`[v6]:port` or `host:port`).
pub(crate) fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Formats a client label from source IP and optional configured device/app label.
pub(crate) fn format_client_label(src_ip: IpAddr, configured_label: &str) -> String {
    let trimmed = configured_label.trim();
    if trimmed.is_empty() {
        src_ip.to_string()
    } else {
        format!("{src_ip} ({trimmed})")
    }
}
