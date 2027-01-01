#![allow(dead_code)]

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use crate::protocol::HelperConfig;

const FLOW_TTL: Duration = Duration::from_secs(120);
const MAX_REDIRECT_ENTRIES: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IpFamily {
    V4,
    V6,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrigDst {
    pub family: IpFamily,
    pub src_addr: [u8; 16],
    pub dst_addr: [u8; 16],
    pub dst_port: u16,
    pub pid: u32,
    pub process_name: String,
    pub bridge_port: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetFilter {
    pub capture_all: bool,
    pub targets: Vec<String>,
    pub zniff_pid: u32,
    pub helper_pid: u32,
    pub block_quic: bool,
}

impl TargetFilter {
    pub fn from_config(cfg: &HelperConfig, helper_pid: u32) -> Self {
        Self {
            capture_all: cfg.capture_all,
            targets: cfg
                .targets
                .iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
            zniff_pid: cfg.zniff_pid,
            helper_pid,
            block_quic: cfg.block_quic,
        }
    }

    pub fn matches_process(&self, pid: u32, process_name: &str) -> bool {
        if pid == 0 || pid == self.zniff_pid || pid == self.helper_pid {
            return false;
        }
        if is_excluded_system_process(process_name) {
            return false;
        }
        if self.capture_all {
            return true;
        }
        if self.targets.is_empty() {
            return false;
        }
        let pid_str = pid.to_string();
        let norm_proc = normalize_exe_name(process_name);
        self.targets.iter().any(|target| {
            if target == &pid_str {
                return true;
            }
            process_name.eq_ignore_ascii_case(target)
                || norm_proc.eq_ignore_ascii_case(normalize_exe_name(target))
        })
    }
}

pub fn normalize_exe_name(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    base.strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base)
}

pub fn is_excluded_system_process(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "" | "zniff"
            | "zniff.exe"
            | "zniff-win-helper"
            | "zniff-win-helper.exe"
            | "system"
            | "idle"
            | "registry"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "services.exe"
            | "lsass.exe"
            | "svchost.exe"
            | "fontdrvhost.exe"
            | "dwm.exe"
            | "windivert"
    )
}

/// Returns `true` for non-routable / loopback / link-local / multicast IPv4 targets
/// that transparent proxying must never hijack (host-byte-order `ip`).
pub const fn is_bypassed_ipv4(ip_host_order: u32) -> bool {
    let first = (ip_host_order >> 24) as u8;
    let second = ((ip_host_order >> 16) & 0xff) as u8;
    first == 0 || first == 127 || (first == 169 && second == 254) || first >= 224
}

/// Returns `true` for unspecified (`::`), loopback (`::1`), link-local (`fe80::/10`),
/// multicast (`ff00::/8`), or bypassed IPv4-mapped (`::ffff:a.b.c.d`) addresses.
pub const fn is_bypassed_ipv6(octets: &[u8; 16]) -> bool {
    let is_zero_prefix = octets[0] == 0
        && octets[1] == 0
        && octets[2] == 0
        && octets[3] == 0
        && octets[4] == 0
        && octets[5] == 0
        && octets[6] == 0
        && octets[7] == 0
        && octets[8] == 0
        && octets[9] == 0;

    if is_zero_prefix && octets[10] == 0 && octets[11] == 0 {
        let tail = u32::from_be_bytes([octets[12], octets[13], octets[14], octets[15]]);
        return tail == 0 || tail == 1;
    }

    if is_zero_prefix && octets[10] == 0xff && octets[11] == 0xff {
        let v4 = u32::from_be_bytes([octets[12], octets[13], octets[14], octets[15]]);
        return is_bypassed_ipv4(v4);
    }

    let first = octets[0];
    let second = octets[1];
    first == 0xff || (first == 0xfe && (second & 0xc0) == 0x80)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RedirectKey {
    family: IpFamily,
    src_port: u16,
}

#[derive(Clone, Debug)]
struct RedirectEntry {
    orig: OrigDst,
    last_seen: Instant,
}

/// Thread-safe NAT table mapping ephemeral outbound source ports to original
/// destination endpoints and source process identity.
#[derive(Default)]
pub struct RedirectTable {
    entries: Mutex<HashMap<RedirectKey, RedirectEntry>>,
}

impl RedirectTable {
    pub fn record(&self, src_port: u16, orig: OrigDst) {
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_REDIRECT_ENTRIES {
            guard.retain(|_, entry| now.duration_since(entry.last_seen) < FLOW_TTL);
        }
        guard.insert(
            RedirectKey {
                family: orig.family,
                src_port,
            },
            RedirectEntry {
                orig,
                last_seen: now,
            },
        );
    }

    pub fn lookup(&self, family: IpFamily, src_port: u16) -> Option<OrigDst> {
        let now = Instant::now();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let key = RedirectKey { family, src_port };
        let entry = guard.get_mut(&key)?;
        if now.duration_since(entry.last_seen) >= FLOW_TTL {
            guard.remove(&key);
            return None;
        }
        entry.last_seen = now;
        Some(entry.orig.clone())
    }

    pub fn remove(&self, family: IpFamily, src_port: u16) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&RedirectKey { family, src_port });
    }
}

pub fn format_orig_authority(orig: &OrigDst) -> String {
    match orig.family {
        IpFamily::V6 => {
            let ip = IpAddr::V6(Ipv6Addr::from(orig.dst_addr));
            format!("[{ip}]:{}", orig.dst_port)
        }
        IpFamily::V4 => {
            let ip = IpAddr::V4(Ipv4Addr::new(
                orig.dst_addr[0],
                orig.dst_addr[1],
                orig.dst_addr[2],
                orig.dst_addr[3],
            ));
            format!("{ip}:{}", orig.dst_port)
        }
    }
}

fn internet_checksum_fold(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn sum_words(mut sum: u32, data: &[u8]) -> u32 {
    let (chunks, rem) = data.as_chunks::<2>();
    for pair in chunks {
        sum += u16::from_be_bytes(*pair) as u32;
    }
    if let [last] = rem {
        sum += ((*last as u16) << 8) as u32;
    }
    sum
}

/// Computes RFC 791 IPv4 header checksum with the checksum field zeroed.
pub fn ipv4_header_checksum(header: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for (idx, pair) in header.as_chunks::<2>().0.iter().enumerate() {
        if idx == 5 {
            continue;
        }
        sum += u16::from_be_bytes(*pair) as u32;
    }
    internet_checksum_fold(sum)
}

/// Computes TCP checksum over an IPv4 pseudo-header and TCP segment.
pub fn tcp_checksum_v4(src: [u8; 4], dst: [u8; 4], tcp_segment: &[u8]) -> u16 {
    let mut sum = sum_words(0, &src);
    sum = sum_words(sum, &dst);
    sum += 6u32;
    sum += tcp_segment.len() as u32;
    let (chunks, rem) = tcp_segment.as_chunks::<2>();
    for (idx, pair) in chunks.iter().enumerate() {
        if idx == 8 {
            continue;
        }
        sum += u16::from_be_bytes(*pair) as u32;
    }
    if let [last] = rem {
        sum += ((*last as u16) << 8) as u32;
    }
    internet_checksum_fold(sum)
}

/// Computes TCP checksum over an IPv6 pseudo-header and TCP segment.
pub fn tcp_checksum_v6(src: [u8; 16], dst: [u8; 16], tcp_segment: &[u8]) -> u16 {
    let mut sum = sum_words(0, &src);
    sum = sum_words(sum, &dst);
    let tcp_len = tcp_segment.len() as u32;
    sum += (tcp_len >> 16) + (tcp_len & 0xffff);
    sum += 6u32;
    let (chunks, rem) = tcp_segment.as_chunks::<2>();
    for (idx, pair) in chunks.iter().enumerate() {
        if idx == 8 {
            continue;
        }
        sum += u16::from_be_bytes(*pair) as u32;
    }
    if let [last] = rem {
        sum += ((*last as u16) << 8) as u32;
    }
    internet_checksum_fold(sum)
}

/// Rewrites source/destination IPv4 addresses and TCP ports in place and refreshes
/// both IPv4 header and TCP checksums.
pub fn rewrite_ipv4_tcp_addresses(
    pkt: &mut [u8],
    new_src: [u8; 4],
    new_src_port: u16,
    new_dst: [u8; 4],
    new_dst_port: u16,
) -> Result<()> {
    if pkt.len() < 20 || (pkt[0] >> 4) != 4 || pkt[9] != 6 {
        bail!("not an IPv4 TCP packet");
    }
    let ihl = ((pkt[0] & 0x0f) as usize) * 4;
    if ihl < 20 || pkt.len() < ihl + 20 {
        bail!("truncated IPv4 TCP header");
    }
    pkt[12..16].copy_from_slice(&new_src);
    pkt[16..20].copy_from_slice(&new_dst);
    let ip_cksum = ipv4_header_checksum(&pkt[..ihl]);
    pkt[10..12].copy_from_slice(&ip_cksum.to_be_bytes());

    let tcp = &mut pkt[ihl..];
    tcp[0..2].copy_from_slice(&new_src_port.to_be_bytes());
    tcp[2..4].copy_from_slice(&new_dst_port.to_be_bytes());
    let tcp_cksum = tcp_checksum_v4(new_src, new_dst, tcp);
    tcp[16..18].copy_from_slice(&tcp_cksum.to_be_bytes());
    Ok(())
}

/// Rewrites source/destination IPv6 addresses and TCP ports in place and refreshes
/// the TCP checksum (assumes standard 40-byte fixed IPv6 header).
pub fn rewrite_ipv6_tcp_addresses(
    pkt: &mut [u8],
    new_src: [u8; 16],
    new_src_port: u16,
    new_dst: [u8; 16],
    new_dst_port: u16,
) -> Result<()> {
    if pkt.len() < 60 || (pkt[0] >> 4) != 6 || pkt[6] != 6 {
        bail!("not a plain IPv6 TCP packet");
    }
    pkt[8..24].copy_from_slice(&new_src);
    pkt[24..40].copy_from_slice(&new_dst);
    let tcp = &mut pkt[40..];
    tcp[0..2].copy_from_slice(&new_src_port.to_be_bytes());
    tcp[2..4].copy_from_slice(&new_dst_port.to_be_bytes());
    let tcp_cksum = tcp_checksum_v6(new_src, new_dst, tcp);
    tcp[16..18].copy_from_slice(&tcp_cksum.to_be_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_filter_matches_exe_stem_case_and_pid_while_excluding_zniff_and_system() {
        let cfg = HelperConfig {
            proxy_port: 8877,
            proxy_auth: String::new(),
            capture_all: false,
            targets: vec!["Chrome".into(), "4242".into()],
            block_quic: true,
            zniff_pid: 100,
        };
        let filter = TargetFilter::from_config(&cfg, 101);
        assert!(!filter.matches_process(100, "zniff.exe"));
        assert!(!filter.matches_process(101, "zniff-win-helper.exe"));
        assert!(!filter.matches_process(4, "System"));
        assert!(!filter.matches_process(800, "svchost.exe"));
        assert!(filter.matches_process(
            2222,
            r"C:\Program Files\Google\Chrome\Application\chrome.exe"
        ));
        assert!(filter.matches_process(4242, "custom.exe"));
        assert!(!filter.matches_process(3333, "firefox.exe"));

        let all = TargetFilter::from_config(
            &HelperConfig {
                capture_all: true,
                targets: vec![],
                ..cfg
            },
            101,
        );
        assert!(all.matches_process(3333, "firefox.exe"));
        assert!(!all.matches_process(800, "lsass.exe"));
    }

    #[test]
    fn bypass_filters_cover_loopback_link_local_multicast_and_mapped_v6() {
        assert!(is_bypassed_ipv4(u32::from_be_bytes([127, 0, 0, 1])));
        assert!(is_bypassed_ipv4(u32::from_be_bytes([169, 254, 1, 1])));
        assert!(is_bypassed_ipv4(u32::from_be_bytes([224, 0, 0, 251])));
        assert!(!is_bypassed_ipv4(u32::from_be_bytes([93, 184, 216, 34])));

        assert!(is_bypassed_ipv6(&Ipv6Addr::LOCALHOST.octets()));
        assert!(is_bypassed_ipv6(&[
            0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1
        ]));
        let mapped_loopback = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 127, 0, 0, 1];
        assert!(is_bypassed_ipv6(&mapped_loopback));
        let public_v6 = [
            0x26, 0x06, 0x47, 0, 0x47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11,
        ];
        assert!(!is_bypassed_ipv6(&public_v6));
    }

    #[test]
    fn ipv4_and_ipv6_tcp_nat_recomputes_valid_checksums() {
        let mut v4 = vec![0u8; 44];
        v4[0] = 0x45;
        let total = (v4.len() as u16).to_be_bytes();
        v4[2..4].copy_from_slice(&total);
        v4[8] = 64;
        v4[9] = 6;
        v4[20 + 12] = 0x50;
        v4[40..44].copy_from_slice(b"TEST");

        rewrite_ipv4_tcp_addresses(&mut v4, [127, 0, 0, 1], 51234, [127, 0, 0, 1], 49000).unwrap();
        assert_eq!(&v4[12..16], &[127, 0, 0, 1]);
        assert_eq!(u16::from_be_bytes([v4[22], v4[23]]), 49000);
        // Verify checksum fields match recomputed checksums over modified headers.
        assert_eq!(
            u16::from_be_bytes([v4[10], v4[11]]),
            ipv4_header_checksum(&v4[..20])
        );
        assert_eq!(
            u16::from_be_bytes([v4[36], v4[37]]),
            tcp_checksum_v4([127, 0, 0, 1], [127, 0, 0, 1], &v4[20..])
        );

        let mut v6 = vec![0u8; 64];
        v6[0] = 0x60;
        v6[4..6].copy_from_slice(&24u16.to_be_bytes());
        v6[6] = 6;
        v6[7] = 64;
        v6[40 + 12] = 0x50;
        v6[60..64].copy_from_slice(b"V6IO");

        let lo6 = Ipv6Addr::LOCALHOST.octets();
        rewrite_ipv6_tcp_addresses(&mut v6, lo6, 51235, lo6, 49001).unwrap();
        assert_eq!(u16::from_be_bytes([v6[42], v6[43]]), 49001);
        assert_eq!(
            u16::from_be_bytes([v6[56], v6[57]]),
            tcp_checksum_v6(lo6, lo6, &v6[40..])
        );
    }
}
