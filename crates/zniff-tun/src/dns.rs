//! FakeDNS allocator and DNS response snooping for IP-to-hostname correlation.
//!
//! Ensures plain HTTP (`Host`-less or raw), non-SNI TLS, and `https://zniff.local/probe`
//! retain their real domain names across TUN even before L7 payload inspection.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::RwLock;

use crate::config::{DnsConfig, DnsMode};

const ZNIFF_PROBE_DOMAIN: &str = "zniff.local";
const ZNIFF_PROBE_V4: Ipv4Addr = Ipv4Addr::new(198, 18, 0, 1);
const ZNIFF_PROBE_V6: Ipv6Addr = Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1);

const DNS_TYPE_A: u16 = 1;
const DNS_TYPE_CNAME: u16 = 5;
const DNS_TYPE_AAAA: u16 = 28;
const DNS_TYPE_SVCB: u16 = 64;
const DNS_TYPE_HTTPS: u16 = 65;
const DNS_CLASS_IN: u16 = 1;

/// Action produced when inspecting an outbound DNS query UDP payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsQueryOutcome {
    /// FakeDNS synthesized an immediate DNS response packet.
    SyntheticReply(Vec<u8>),
    /// Query should be relayed to upstream DNS (and response snooped if `RelayAndSnoop`).
    RelayUpstream,
}

#[derive(Debug)]
struct DnsTableState {
    ip_to_domain: HashMap<IpAddr, String>,
    ip_order: VecDeque<IpAddr>,
    domain_to_v4: HashMap<String, Ipv4Addr>,
    domain_to_v6: HashMap<String, Ipv6Addr>,
    next_v4_offset: u32,
    next_v6_offset: u64,
    max_entries: usize,
}

impl DnsTableState {
    fn new(max_entries: usize) -> Self {
        let mut ip_to_domain = HashMap::new();
        ip_to_domain.insert(IpAddr::V4(ZNIFF_PROBE_V4), ZNIFF_PROBE_DOMAIN.to_string());
        ip_to_domain.insert(IpAddr::V6(ZNIFF_PROBE_V6), ZNIFF_PROBE_DOMAIN.to_string());
        let mut domain_to_v4 = HashMap::new();
        domain_to_v4.insert(ZNIFF_PROBE_DOMAIN.to_string(), ZNIFF_PROBE_V4);
        let mut domain_to_v6 = HashMap::new();
        domain_to_v6.insert(ZNIFF_PROBE_DOMAIN.to_string(), ZNIFF_PROBE_V6);
        Self {
            ip_to_domain,
            ip_order: VecDeque::new(),
            domain_to_v4,
            domain_to_v6,
            // Start at 198.18.0.2 (.0.1 reserved for zniff.local)
            next_v4_offset: 2,
            next_v6_offset: 2,
            max_entries: max_entries.max(64),
        }
    }

    fn insert_ip_mapping(&mut self, ip: IpAddr, domain: String) {
        if ip == IpAddr::V4(ZNIFF_PROBE_V4) || ip == IpAddr::V6(ZNIFF_PROBE_V6) {
            return;
        }
        if !self.ip_to_domain.contains_key(&ip) {
            while self.ip_order.len() >= self.max_entries {
                if let Some(evicted) = self.ip_order.pop_front()
                    && let Some(old_dom) = self.ip_to_domain.remove(&evicted)
                {
                    match evicted {
                        IpAddr::V4(v4) if self.domain_to_v4.get(&old_dom) == Some(&v4) => {
                            self.domain_to_v4.remove(&old_dom);
                        }
                        IpAddr::V6(v6) if self.domain_to_v6.get(&old_dom) == Some(&v6) => {
                            self.domain_to_v6.remove(&old_dom);
                        }
                        _ => {}
                    }
                }
            }
            self.ip_order.push_back(ip);
        }
        self.ip_to_domain.insert(ip, domain);
    }

    fn alloc_v4(&mut self, domain: &str) -> Ipv4Addr {
        if let Some(&ip) = self.domain_to_v4.get(domain) {
            return ip;
        }
        // 198.18.0.0/15 spans 131072 addresses; skip .0 and .255 host bytes for safety.
        let mut ip = next_bench_v4(&mut self.next_v4_offset);
        while ip == ZNIFF_PROBE_V4 {
            ip = next_bench_v4(&mut self.next_v4_offset);
        }
        self.domain_to_v4.insert(domain.to_string(), ip);
        self.insert_ip_mapping(IpAddr::V4(ip), domain.to_string());
        ip
    }

    fn alloc_v6(&mut self, domain: &str) -> Ipv6Addr {
        if let Some(&ip) = self.domain_to_v6.get(domain) {
            return ip;
        }
        let suffix = self.next_v6_offset;
        self.next_v6_offset = self.next_v6_offset.wrapping_add(1).max(2);
        let seg_e = ((suffix >> 48) & 0xffff) as u16;
        let seg_f = ((suffix >> 32) & 0xffff) as u16;
        let seg_g = ((suffix >> 16) & 0xffff) as u16;
        let seg_h = (suffix & 0xffff) as u16;
        let ip = Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, seg_e, seg_f, seg_g, seg_h);
        self.domain_to_v6.insert(domain.to_string(), ip);
        self.insert_ip_mapping(IpAddr::V6(ip), domain.to_string());
        ip
    }
}

fn next_bench_v4(cursor: &mut u32) -> Ipv4Addr {
    loop {
        let off = *cursor;
        *cursor = cursor.wrapping_add(1);
        if *cursor >= (1 << 17) - 1 {
            *cursor = 2;
        }
        let host = off & 0xff;
        if host == 0 || host == 255 {
            continue;
        }
        let base = u32::from(Ipv4Addr::new(198, 18, 0, 0));
        return Ipv4Addr::from(base + off);
    }
}

/// Thread-safe FakeDNS and DNS-response snoop table.
pub struct DnsMapper {
    config: DnsConfig,
    state: RwLock<DnsTableState>,
}

impl DnsMapper {
    pub fn new(config: DnsConfig) -> Self {
        let max_entries = config.max_entries;
        Self {
            config,
            state: RwLock::new(DnsTableState::new(max_entries)),
        }
    }

    pub fn config(&self) -> &DnsConfig {
        &self.config
    }

    /// Returns whether `ip` belongs to zniff's FakeDNS virtual IP pools (`198.18.0.0/15` or `fd7a:115c:a1e0::/64`).
    pub fn is_fake_ip(ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v4) => {
                let oct = v4.octets();
                oct[0] == 198 && (oct[1] == 18 || oct[1] == 19)
            }
            IpAddr::V6(v6) => {
                let seg = v6.segments();
                seg[0] == 0xfd7a && seg[1] == 0x115c && seg[2] == 0xa1e0 && seg[3] == 0
            }
        }
    }

    /// Looks up the hostname associated with `ip` (from FakeDNS or snooped real DNS).
    pub fn lookup_ip(&self, ip: IpAddr) -> Option<String> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .ip_to_domain
            .get(&ip)
            .cloned()
    }

    /// Handles an outbound UDP:53 DNS query payload according to `DnsConfig`.
    pub fn handle_query(&self, query_bytes: &[u8]) -> DnsQueryOutcome {
        if self.config.mode == DnsMode::Passthrough {
            return DnsQueryOutcome::RelayUpstream;
        }
        let Some(q) = parse_dns_question(query_bytes) else {
            return DnsQueryOutcome::RelayUpstream;
        };
        if self.config.mode == DnsMode::RelayAndSnoop {
            // Even in RelayAndSnoop mode, resolve zniff.local locally so the TLS probe works offline.
            if q.domain == ZNIFF_PROBE_DOMAIN {
                return self.synthesize_reply(query_bytes, &q);
            }
            return DnsQueryOutcome::RelayUpstream;
        }
        // FakeDNS mode:
        match q.qtype {
            DNS_TYPE_A | DNS_TYPE_AAAA | DNS_TYPE_HTTPS | DNS_TYPE_SVCB => {
                self.synthesize_reply(query_bytes, &q)
            }
            _ => DnsQueryOutcome::RelayUpstream,
        }
    }

    fn synthesize_reply(&self, query_bytes: &[u8], q: &ParsedQuestion) -> DnsQueryOutcome {
        match q.qtype {
            DNS_TYPE_A => {
                let ip = self
                    .state
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .alloc_v4(&q.domain);
                DnsQueryOutcome::SyntheticReply(build_dns_answer_v4(
                    query_bytes,
                    q,
                    ip,
                    self.config.ttl_secs,
                ))
            }
            DNS_TYPE_AAAA => {
                let ip = self
                    .state
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .alloc_v6(&q.domain);
                DnsQueryOutcome::SyntheticReply(build_dns_answer_v6(
                    query_bytes,
                    q,
                    ip,
                    self.config.ttl_secs,
                ))
            }
            // Empty NODATA reply prevents HTTPS/SVCB real-IP hints from bypassing FakeDNS.
            DNS_TYPE_HTTPS | DNS_TYPE_SVCB => {
                DnsQueryOutcome::SyntheticReply(build_dns_nodata(query_bytes, q))
            }
            _ => DnsQueryOutcome::RelayUpstream,
        }
    }

    /// Inspects an upstream DNS response payload and records `A`/`AAAA` IP-to-domain mappings.
    pub fn snoop_response(&self, resp_bytes: &[u8]) {
        if self.config.mode == DnsMode::Passthrough {
            return;
        }
        if resp_bytes.len() < 12 {
            return;
        }
        let qdcount = u16::from_be_bytes([resp_bytes[4], resp_bytes[5]]);
        let ancount = u16::from_be_bytes([resp_bytes[6], resp_bytes[7]]);
        if qdcount == 0 || ancount == 0 {
            return;
        }
        let Some((question_domain, mut off)) = parse_name_offset(resp_bytes, 12) else {
            return;
        };
        off = off.saturating_add(4); // QTYPE + QCLASS
        if off > resp_bytes.len() {
            return;
        }
        let ancount = ancount as usize;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut active_domain = normalize_domain(&question_domain);
        for _ in 0..ancount {
            let Some((rr_name, after_name)) = parse_name_offset(resp_bytes, off) else {
                break;
            };
            if after_name + 10 > resp_bytes.len() {
                break;
            }
            let rtype = u16::from_be_bytes([resp_bytes[after_name], resp_bytes[after_name + 1]]);
            let rclass =
                u16::from_be_bytes([resp_bytes[after_name + 2], resp_bytes[after_name + 3]]);
            let rdlen = u16::from_be_bytes([resp_bytes[after_name + 8], resp_bytes[after_name + 9]])
                as usize;
            let rdata_start = after_name + 10;
            let Some(rdata_end) = rdata_start.checked_add(rdlen) else {
                break;
            };
            if rdata_end > resp_bytes.len() {
                break;
            }
            off = rdata_end;
            if rclass != DNS_CLASS_IN {
                continue;
            }
            let rr_norm = normalize_domain(&rr_name);
            let target_domain = if rr_norm.is_empty() {
                active_domain.clone()
            } else {
                rr_norm
            };
            match rtype {
                DNS_TYPE_CNAME => {
                    if let Some((cname, _)) = parse_name_offset(resp_bytes, rdata_start) {
                        let c = normalize_domain(&cname);
                        if !c.is_empty() {
                            active_domain = c;
                        }
                    }
                }
                DNS_TYPE_A if rdlen == 4 => {
                    let ip = Ipv4Addr::new(
                        resp_bytes[rdata_start],
                        resp_bytes[rdata_start + 1],
                        resp_bytes[rdata_start + 2],
                        resp_bytes[rdata_start + 3],
                    );
                    guard.insert_ip_mapping(IpAddr::V4(ip), target_domain.clone());
                }
                DNS_TYPE_AAAA if rdlen == 16 => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&resp_bytes[rdata_start..rdata_end]);
                    let ip = Ipv6Addr::from(octets);
                    guard.insert_ip_mapping(IpAddr::V6(ip), target_domain.clone());
                }
                _ => {}
            }
        }
    }
}

#[derive(Debug)]
struct ParsedQuestion {
    domain: String,
    qtype: u16,
    qclass: u16,
    question_end: usize,
}

fn parse_dns_question(bytes: &[u8]) -> Option<ParsedQuestion> {
    if bytes.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    let qdcount = u16::from_be_bytes([bytes[4], bytes[5]]);
    // QR must be 0 (query), opcode 0 (standard query), qdcount >= 1
    if (flags & 0x8000) != 0 || (flags & 0x7800) != 0 || qdcount == 0 {
        return None;
    }
    let (raw_name, off) = parse_name_offset(bytes, 12)?;
    if off + 4 > bytes.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([bytes[off], bytes[off + 1]]);
    let qclass = u16::from_be_bytes([bytes[off + 2], bytes[off + 3]]);
    if qclass != DNS_CLASS_IN {
        return None;
    }
    let domain = normalize_domain(&raw_name);
    if domain.is_empty() {
        return None;
    }
    Some(ParsedQuestion {
        domain,
        qtype,
        qclass,
        question_end: off + 4,
    })
}

fn normalize_domain(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn parse_name_offset(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut jumped = false;
    let mut end_after_first_ptr = 0;
    for _ in 0..32 {
        let &len_byte = packet.get(pos)?;
        if len_byte == 0 {
            let next = if jumped { end_after_first_ptr } else { pos + 1 };
            return Some((labels.join("."), next));
        }
        if (len_byte & 0xC0) == 0xC0 {
            let b2 = *packet.get(pos + 1)?;
            let ptr = ((usize::from(len_byte & 0x3F)) << 8) | usize::from(b2);
            if ptr >= packet.len() {
                return None;
            }
            if !jumped {
                end_after_first_ptr = pos + 2;
                jumped = true;
            }
            pos = ptr;
            continue;
        }
        if (len_byte & 0xC0) != 0 {
            return None;
        }
        let label_len = usize::from(len_byte);
        let label_start = pos + 1;
        let label_end = label_start.checked_add(label_len)?;
        let label_bytes = packet.get(label_start..label_end)?;
        labels.push(String::from_utf8_lossy(label_bytes).into_owned());
        pos = label_end;
    }
    None
}

fn build_dns_header_and_question(query: &[u8], q: &ParsedQuestion, ancount: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(q.question_end + 32);
    out.extend_from_slice(&query[0..2]); // Transaction ID
    let rd = u16::from_be_bytes([query[2], query[3]]) & 0x0100;
    let resp_flags: u16 = 0x8000 | 0x0080 | rd; // QR=1, RA=1, preserve RD
    out.extend_from_slice(&resp_flags.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    out.extend_from_slice(&ancount.to_be_bytes()); // ANCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    out.extend_from_slice(&query[12..q.question_end]);
    out
}

fn build_dns_nodata(query: &[u8], q: &ParsedQuestion) -> Vec<u8> {
    build_dns_header_and_question(query, q, 0)
}

fn build_dns_answer_v4(query: &[u8], q: &ParsedQuestion, ip: Ipv4Addr, ttl: u32) -> Vec<u8> {
    let mut out = build_dns_header_and_question(query, q, 1);
    out.extend_from_slice(&[0xC0, 0x0C]); // Name pointer to offset 12
    out.extend_from_slice(&DNS_TYPE_A.to_be_bytes());
    out.extend_from_slice(&q.qclass.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&ip.octets());
    out
}

fn build_dns_answer_v6(query: &[u8], q: &ParsedQuestion, ip: Ipv6Addr, ttl: u32) -> Vec<u8> {
    let mut out = build_dns_header_and_question(query, q, 1);
    out.extend_from_slice(&[0xC0, 0x0C]);
    out.extend_from_slice(&DNS_TYPE_AAAA.to_be_bytes());
    out.extend_from_slice(&q.qclass.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(&ip.octets());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn craft_query(domain: &str, qtype: u16) -> Vec<u8> {
        let mut buf = vec![0xAB, 0xCD, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in domain.split('.') {
            buf.push(label.len() as u8);
            buf.extend_from_slice(label.as_bytes());
        }
        buf.push(0);
        buf.extend_from_slice(&qtype.to_be_bytes());
        buf.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
        buf
    }

    #[test]
    fn fakedns_allocates_v4_v6_and_nodata_for_https_rr() {
        let mapper = DnsMapper::new(DnsConfig::default());
        let DnsQueryOutcome::SyntheticReply(v4_reply) =
            mapper.handle_query(&craft_query("api.vicanso.dev", DNS_TYPE_A))
        else {
            panic!("expected v4 FakeDNS reply");
        };
        let ip4 = Ipv4Addr::new(
            v4_reply[v4_reply.len() - 4],
            v4_reply[v4_reply.len() - 3],
            v4_reply[v4_reply.len() - 2],
            v4_reply[v4_reply.len() - 1],
        );
        assert!(DnsMapper::is_fake_ip(IpAddr::V4(ip4)));
        assert_eq!(
            mapper.lookup_ip(IpAddr::V4(ip4)).as_deref(),
            Some("api.vicanso.dev")
        );

        let DnsQueryOutcome::SyntheticReply(v6_reply) =
            mapper.handle_query(&craft_query("api.vicanso.dev", DNS_TYPE_AAAA))
        else {
            panic!("expected v6 FakeDNS reply");
        };
        let mut oct = [0u8; 16];
        oct.copy_from_slice(&v6_reply[v6_reply.len() - 16..]);
        let ip6 = Ipv6Addr::from(oct);
        assert!(DnsMapper::is_fake_ip(IpAddr::V6(ip6)));
        assert_eq!(
            mapper.lookup_ip(IpAddr::V6(ip6)).as_deref(),
            Some("api.vicanso.dev")
        );

        let DnsQueryOutcome::SyntheticReply(https_reply) =
            mapper.handle_query(&craft_query("api.vicanso.dev", DNS_TYPE_HTTPS))
        else {
            panic!("expected NODATA reply for HTTPS RR");
        };
        assert_eq!(u16::from_be_bytes([https_reply[6], https_reply[7]]), 0);
    }

    #[test]
    fn fakedns_eviction_bounds_memory_while_preserving_probe() {
        let mapper = DnsMapper::new(DnsConfig {
            max_entries: 64,
            ..DnsConfig::default()
        });
        for i in 0..80 {
            let domain = format!("h{i}.vicanso.dev");
            let _ = mapper.handle_query(&craft_query(&domain, DNS_TYPE_A));
        }
        assert_eq!(
            mapper.lookup_ip(IpAddr::V4(ZNIFF_PROBE_V4)).as_deref(),
            Some("zniff.local")
        );
    }
}
