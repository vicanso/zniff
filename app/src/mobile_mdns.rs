//! Pure mDNS/DNS-SD (`_zniff._tcp.local.`) responder and guarded UDP broadcaster.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(test)]
pub use crate::mobile_mdns_wire::build_query_packet;
use crate::mobile_mdns_wire::{
    DNS_TYPE_A, DNS_TYPE_ANY, DNS_TYPE_PTR, DNS_TYPE_SRV, DNS_TYPE_TXT, DNSSD_ENUM_NAME,
    MdnsRecord, normalize_fqdn, push_a_rr, push_header, push_ptr_rr, push_srv_rr, push_txt_rr,
    sanitize_dns_label, sanitize_host_label, sanitize_txt_value, short_id,
};
pub use crate::mobile_mdns_wire::{
    MDNS_DEFAULT_TTL, MDNS_SERVICE_TYPE, MdnsPacket, MdnsRData, decode_mdns_packet,
};

pub const MDNS_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;

const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(30);
const RECV_POLL_INTERVAL: Duration = Duration::from_millis(120);

/// Service metadata advertised via `_zniff._tcp.local.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsServiceInfo {
    pub instance_id: String,
    pub device_name: String,
    pub port: u16,
    pub ips: Vec<Ipv4Addr>,
}

impl MdnsServiceInfo {
    /// Returns the DNS-SD instance label sanitized to <= 63 UTF-8 bytes without dots.
    pub fn instance_label(&self) -> String {
        let base = if self.device_name.trim().is_empty() {
            format!("zniff-{}", short_id(&self.instance_id))
        } else {
            self.device_name.trim().to_string()
        };
        sanitize_dns_label(&base, "zniff")
    }

    /// Returns the full DNS-SD service instance FQDN (`<label>._zniff._tcp.local.`).
    pub fn instance_fqdn(&self) -> String {
        format!("{}.{MDNS_SERVICE_TYPE}", self.instance_label())
    }

    /// Returns the `.local.` hostname targeted by the SRV and A records.
    pub fn host_fqdn(&self) -> String {
        let suffix = short_id(&self.instance_id);
        let raw = format!("zniff-{suffix}");
        format!("{}.local.", sanitize_host_label(&raw, "zniff"))
    }

    /// Returns the `key=value` TXT entries (`id`, `name`, `port`, `v=1`).
    pub fn txt_pairs(&self) -> Vec<(String, String)> {
        let clean_name = sanitize_txt_value(&self.device_name, "zniff");
        let clean_id = sanitize_txt_value(&self.instance_id, "unknown");
        vec![
            ("id".to_string(), clean_id),
            ("name".to_string(), clean_name),
            ("port".to_string(), self.port.to_string()),
            ("v".to_string(), "1".to_string()),
        ]
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredService {
    pub instance_fqdn: String,
    pub host_fqdn: String,
    pub port: u16,
    pub ttl: u32,
    pub ips: Vec<Ipv4Addr>,
    pub instance_id: String,
    pub device_name: String,
    pub version: String,
    pub txt: Vec<(String, String)>,
}

/// Builds an unsolicited mDNS announcement (`TTL = ttl`) for `_zniff._tcp.local.`.
pub fn build_announcement_packet(info: &MdnsServiceInfo, ttl: u32) -> Vec<u8> {
    let instance = info.instance_fqdn();
    let host = info.host_fqdn();
    let txt = info.txt_pairs();
    let ips: Vec<Ipv4Addr> = info.ips.iter().copied().take(8).collect();
    let an_count = (3 + ips.len()) as u16;
    let mut out = Vec::with_capacity(256);
    push_header(&mut out, 0, 0x8400, [0, an_count, 0, 0]);
    push_ptr_rr(&mut out, MDNS_SERVICE_TYPE, &instance, ttl);
    push_srv_rr(&mut out, &instance, &host, info.port, ttl);
    push_txt_rr(&mut out, &instance, &txt, ttl);
    for ip in ips {
        push_a_rr(&mut out, &host, ip, ttl);
    }
    out
}

/// Builds a goodbye mDNS announcement (`TTL = 0`) withdrawing the service.
pub fn build_goodbye_packet(info: &MdnsServiceInfo) -> Vec<u8> {
    build_announcement_packet(info, 0)
}

/// Responds to an incoming mDNS query packet when any question targets `_zniff._tcp.local.`,
/// `_services._dns-sd._udp.local.`, our instance FQDN, or our `.local.` host.
pub fn handle_mdns_query(query_bytes: &[u8], info: &MdnsServiceInfo) -> Option<Vec<u8>> {
    let pkt = decode_mdns_packet(query_bytes).ok()?;
    if (pkt.flags & 0x8000) != 0 || pkt.questions.is_empty() {
        return None;
    }
    let instance = info.instance_fqdn();
    let host = info.host_fqdn();
    let mut include_enum = false;
    let mut include_service = false;
    let mut include_host_only = false;
    for q in &pkt.questions {
        let qname = normalize_fqdn(&q.name);
        if qname == DNSSD_ENUM_NAME && matches!(q.qtype, DNS_TYPE_PTR | DNS_TYPE_ANY) {
            include_enum = true;
        } else if (qname == MDNS_SERVICE_TYPE || qname == normalize_fqdn(&instance))
            && matches!(
                q.qtype,
                DNS_TYPE_PTR | DNS_TYPE_SRV | DNS_TYPE_TXT | DNS_TYPE_ANY
            )
        {
            include_service = true;
        } else if qname == normalize_fqdn(&host) && matches!(q.qtype, DNS_TYPE_A | DNS_TYPE_ANY) {
            include_host_only = true;
        }
    }
    if !include_enum && !include_service && !include_host_only {
        return None;
    }
    if include_service && !include_enum {
        return Some(build_announcement_packet(info, MDNS_DEFAULT_TTL));
    }
    let ips: Vec<Ipv4Addr> = info.ips.iter().copied().take(8).collect();
    let mut an_count = 0_u16;
    let mut body = Vec::with_capacity(256);
    if include_enum {
        push_ptr_rr(
            &mut body,
            DNSSD_ENUM_NAME,
            MDNS_SERVICE_TYPE,
            MDNS_DEFAULT_TTL,
        );
        an_count += 1;
    }
    if include_service {
        push_ptr_rr(&mut body, MDNS_SERVICE_TYPE, &instance, MDNS_DEFAULT_TTL);
        push_srv_rr(&mut body, &instance, &host, info.port, MDNS_DEFAULT_TTL);
        push_txt_rr(&mut body, &instance, &info.txt_pairs(), MDNS_DEFAULT_TTL);
        an_count += 3;
    }
    if include_service || include_host_only {
        for ip in ips {
            push_a_rr(&mut body, &host, ip, MDNS_DEFAULT_TTL);
            an_count += 1;
        }
    }
    let mut out = Vec::with_capacity(12 + body.len());
    push_header(&mut out, 0, 0x8400, [0, an_count, 0, 0]);
    out.extend_from_slice(&body);
    Some(out)
}

/// Extracts `_zniff._tcp.local.` service advertisements from a decoded packet.
#[cfg_attr(not(test), allow(dead_code))]
pub fn discover_announcements(pkt: &MdnsPacket) -> Vec<DiscoveredService> {
    let all: Vec<&MdnsRecord> = pkt.answers.iter().chain(pkt.additionals.iter()).collect();
    let mut out = Vec::new();
    for rr in &all {
        if normalize_fqdn(&rr.name) != MDNS_SERVICE_TYPE {
            continue;
        }
        let MdnsRData::Ptr(instance_fqdn) = &rr.rdata else {
            continue;
        };
        let norm_inst = normalize_fqdn(instance_fqdn);
        let Some((port, host_fqdn)) = all.iter().find_map(|cand| {
            if normalize_fqdn(&cand.name) == norm_inst
                && let MdnsRData::Srv { port, target, .. } = &cand.rdata
            {
                Some((*port, target.clone()))
            } else {
                None
            }
        }) else {
            continue;
        };
        let txt = all
            .iter()
            .find_map(|cand| {
                if normalize_fqdn(&cand.name) == norm_inst
                    && let MdnsRData::Txt(pairs) = &cand.rdata
                {
                    Some(pairs.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let norm_host = normalize_fqdn(&host_fqdn);
        let ips: Vec<Ipv4Addr> = all
            .iter()
            .filter_map(|cand| {
                if normalize_fqdn(&cand.name) == norm_host
                    && let MdnsRData::A(ip) = cand.rdata
                {
                    Some(ip)
                } else {
                    None
                }
            })
            .collect();
        let lookup = |key: &str| {
            txt.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        out.push(DiscoveredService {
            instance_fqdn: instance_fqdn.clone(),
            host_fqdn,
            port,
            ttl: rr.ttl,
            ips,
            instance_id: lookup("id"),
            device_name: lookup("name"),
            version: lookup("v"),
            txt,
        });
    }
    out
}

/// Guarded background UDP mDNS/DNS-SD broadcaster and query responder.
pub struct MdnsAdvertiser {
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    info: Arc<Mutex<MdnsServiceInfo>>,
    last_error: Arc<Mutex<Option<String>>>,
    #[cfg_attr(not(test), allow(dead_code))]
    bound_addr: Option<SocketAddr>,
    thread: Option<JoinHandle<()>>,
}

impl MdnsAdvertiser {
    /// Starts advertising `_zniff._tcp.local.` on `224.0.0.251:5353`.
    /// Falls back gracefully if binding port `5353` or multicast fails.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub fn start(info: MdnsServiceInfo) -> Self {
        let multicast_target = SocketAddr::new(IpAddr::V4(MDNS_MULTICAST_V4), MDNS_PORT);
        let bind_primary = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), MDNS_PORT);
        match Self::start_on(
            bind_primary,
            multicast_target,
            info.clone(),
            Some(MDNS_MULTICAST_V4),
        ) {
            Ok(adv) => adv,
            Err(primary_err) => {
                let bind_fallback = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
                match Self::start_on(bind_fallback, multicast_target, info.clone(), None) {
                    Ok(adv) => adv,
                    Err(fallback_err) => Self::inactive(
                        info,
                        format!("mDNS disabled ({primary_err}; fallback: {fallback_err})"),
                    ),
                }
            }
        }
    }

    /// Starts an mDNS advertiser bound to `bind_addr` targeting `target_addr` (useful for tests).
    pub fn start_on(
        bind_addr: SocketAddr,
        target_addr: SocketAddr,
        info: MdnsServiceInfo,
        multicast_group: Option<Ipv4Addr>,
    ) -> std::io::Result<Self> {
        let socket = bind_mdns_udp(bind_addr, multicast_group)?;
        let bound_addr = socket.local_addr().ok();
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(true));
        let info_slot = Arc::new(Mutex::new(info));
        let last_error = Arc::new(Mutex::new(None));
        let stop_bg = Arc::clone(&stop);
        let active_bg = Arc::clone(&active);
        let info_bg = Arc::clone(&info_slot);
        let err_bg = Arc::clone(&last_error);
        let handle = std::thread::Builder::new()
            .name("zniff-mdns".to_string())
            .spawn(move || {
                run_mdns_loop(socket, target_addr, stop_bg, active_bg, info_bg, err_bg);
            })?;
        Ok(Self {
            stop,
            active,
            info: info_slot,
            last_error,
            bound_addr,
            thread: Some(handle),
        })
    }

    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    fn inactive(info: MdnsServiceInfo, err: String) -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(true)),
            active: Arc::new(AtomicBool::new(false)),
            info: Arc::new(Mutex::new(info)),
            last_error: Arc::new(Mutex::new(Some(err))),
            bound_addr: None,
            thread: None,
        }
    }

    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub fn update(&self, next: MdnsServiceInfo) {
        *self.info.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.bound_addr
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.active.store(false, Ordering::Relaxed);
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn bind_mdns_udp(
    bind_addr: SocketAddr,
    multicast_group: Option<Ipv4Addr>,
) -> std::io::Result<UdpSocket> {
    let socket = bind_reusable_udp(bind_addr)?;
    socket.set_nonblocking(true)?;
    let _ = socket.set_multicast_ttl_v4(255);
    let _ = socket.set_multicast_loop_v4(true);
    if let Some(group) = multicast_group {
        let _ = socket.join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED);
    }
    Ok(socket)
}

#[cfg(unix)]
fn bind_reusable_udp(bind_addr: SocketAddr) -> std::io::Result<UdpSocket> {
    use std::os::unix::io::FromRawFd;

    let SocketAddr::V4(v4) = bind_addr else {
        return UdpSocket::bind(bind_addr);
    };
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let yes: libc::c_int = 1;
    unsafe {
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&raw const yes).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "linux"
        ))]
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEPORT,
            (&raw const yes).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
    let raw_addr = libc::sockaddr_in {
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
        sin_family: libc::AF_INET as libc::sa_family_t,
        sin_port: v4.port().to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from_ne_bytes(v4.ip().octets()),
        },
        sin_zero: [0; 8],
    };
    let rc = unsafe {
        libc::bind(
            fd,
            (&raw const raw_addr).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(err);
    }
    Ok(unsafe { UdpSocket::from_raw_fd(fd) })
}

#[cfg(not(unix))]
fn bind_reusable_udp(bind_addr: SocketAddr) -> std::io::Result<UdpSocket> {
    UdpSocket::bind(bind_addr)
}

fn run_mdns_loop(
    socket: UdpSocket,
    target_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    info: Arc<Mutex<MdnsServiceInfo>>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    let mut last_sent = Instant::now() - ANNOUNCE_INTERVAL;
    let mut last_snapshot: Option<MdnsServiceInfo> = None;
    let mut buf = [0_u8; 2048];
    while !stop.load(Ordering::Relaxed) {
        let current = info.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if last_snapshot.as_ref() != Some(&current) || last_sent.elapsed() >= ANNOUNCE_INTERVAL {
            let pkt = build_announcement_packet(&current, MDNS_DEFAULT_TTL);
            if let Err(err) = socket.send_to(&pkt, target_addr) {
                *last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err.to_string());
            }
            last_sent = Instant::now();
            last_snapshot = Some(current.clone());
        }
        match socket.recv_from(&mut buf) {
            Ok((n, src)) => {
                if let Some(reply) = handle_mdns_query(&buf[..n], &current) {
                    let dest = if src.port() == MDNS_PORT {
                        target_addr
                    } else {
                        src
                    };
                    let _ = socket.send_to(&reply, dest);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(RECV_POLL_INTERVAL);
            }
            Err(_) => {
                std::thread::sleep(RECV_POLL_INTERVAL);
            }
        }
    }
    let current = info.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let goodbye = build_goodbye_packet(&current);
    let _ = socket.send_to(&goodbye, target_addr);
    active.store(false, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info() -> MdnsServiceInfo {
        MdnsServiceInfo {
            instance_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            device_name: "MacBook Pro".into(),
            port: 8877,
            ips: vec![Ipv4Addr::new(192, 168, 1, 24)],
        }
    }

    #[test]
    fn announcement_roundtrip_encodes_txt_srv_ptr_and_a() {
        let info = sample_info();
        let pkt_bytes = build_announcement_packet(&info, MDNS_DEFAULT_TTL);
        let decoded = decode_mdns_packet(&pkt_bytes).expect("decode packet");
        let services = discover_announcements(&decoded);
        assert_eq!(services.len(), 1);
        let svc = &services[0];
        assert_eq!(svc.port, 8877);
        assert_eq!(svc.ttl, MDNS_DEFAULT_TTL);
        assert_eq!(svc.ips, vec![Ipv4Addr::new(192, 168, 1, 24)]);
        assert_eq!(svc.instance_id, info.instance_id);
        assert_eq!(svc.device_name, "MacBook Pro");
        assert_eq!(svc.version, "1");
        assert!(svc.instance_fqdn.ends_with(MDNS_SERVICE_TYPE));
        assert_eq!(
            svc.txt,
            vec![
                ("id".into(), info.instance_id),
                ("name".into(), "MacBook Pro".into()),
                ("port".into(), "8877".into()),
                ("v".into(), "1".into()),
            ]
        );
    }

    #[test]
    fn goodbye_packet_sets_zero_ttl_and_query_responder_replies() {
        let info = sample_info();
        let bye = build_goodbye_packet(&info);
        let bye_decoded = decode_mdns_packet(&bye).unwrap();
        let services = discover_announcements(&bye_decoded);
        assert_eq!(services[0].ttl, 0);

        let ptr_query = build_query_packet(MDNS_SERVICE_TYPE, DNS_TYPE_PTR);
        let resp = handle_mdns_query(&ptr_query, &info).expect("PTR response");
        let resp_decoded = decode_mdns_packet(&resp).unwrap();
        assert_eq!(discover_announcements(&resp_decoded).len(), 1);

        let enum_query = build_query_packet(DNSSD_ENUM_NAME, DNS_TYPE_PTR);
        let enum_resp = handle_mdns_query(&enum_query, &info).expect("DNS-SD enum response");
        let enum_decoded = decode_mdns_packet(&enum_resp).unwrap();
        assert!(enum_decoded.answers.iter().any(|r| {
            r.name == DNSSD_ENUM_NAME
                && matches!(&r.rdata, MdnsRData::Ptr(target) if target == MDNS_SERVICE_TYPE)
        }));

        let unrelated = build_query_packet("_http._tcp.local.", DNS_TYPE_PTR);
        assert!(handle_mdns_query(&unrelated, &info).is_none());
    }

    #[test]
    fn decoder_rejects_cyclic_compression_pointer() {
        // Header (12 bytes) + 1 question pointing back to offset 12.
        let mut pkt = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        pkt.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1]);
        assert!(decode_mdns_packet(&pkt).is_err());
    }

    #[test]
    fn advertiser_broadcasts_and_answers_queries_on_loopback_udp() {
        let info = sample_info();
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let recv_addr = receiver.local_addr().unwrap();
        let adv = MdnsAdvertiser::start_on(
            "127.0.0.1:0".parse().unwrap(),
            recv_addr,
            info.clone(),
            None,
        )
        .unwrap();
        assert!(adv.is_active());
        let adv_addr = adv.bound_addr().unwrap();

        let mut buf = [0_u8; 2048];
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        let decoded = decode_mdns_packet(&buf[..n]).unwrap();
        let services = discover_announcements(&decoded);
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].port, 8877);

        let query = build_query_packet(MDNS_SERVICE_TYPE, DNS_TYPE_PTR);
        receiver.send_to(&query, adv_addr).unwrap();
        let (n2, _) = receiver.recv_from(&mut buf).unwrap();
        let qresp = decode_mdns_packet(&buf[..n2]).unwrap();
        assert_eq!(
            discover_announcements(&qresp)[0].instance_id,
            info.instance_id
        );

        adv.stop();
        let (n3, _) = receiver.recv_from(&mut buf).unwrap();
        let bye = decode_mdns_packet(&buf[..n3]).unwrap();
        assert_eq!(discover_announcements(&bye)[0].ttl, 0);
    }
}
