//! Interface-bound TCP dialer that bypasses active VPN / `utun` interfaces on Apple targets.
//!
//! When an iOS device hosts Personal Hotspot (`bridge100`, `172.20.10.1/28`), iOS scopes that
//! subnet to `bridge100` while keeping Cellular (`pdp_ip0`) as the primary default route. Even when
//! `NEPacketTunnelProvider` excludes `172.20.10.0/28`, unscoped sockets follow the primary route
//! (`utun` or `pdp_ip0`). Binding IPv4 sockets via `IP_BOUND_IF` to the matching physical or bridge
//! interface ensures direct local-link delivery with `ZniffPacketTunnel` either ON or OFF.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use tokio::net::{TcpSocket, TcpStream};

use crate::lan_addrs::{LanAddr, fake_ip, lan_rank};
#[cfg(unix)]
use crate::lan_addrs::{tunnel_name, usable_v4};

/// Non-tunnel IPv4 network interface discovered on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalInterfaceV4 {
    pub name: String,
    pub index: u32,
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub is_cellular: bool,
}

impl PhysicalInterfaceV4 {
    fn prefix_len(&self) -> u32 {
        u32::from(self.netmask).count_ones()
    }

    fn matches_subnet(&self, target: Ipv4Addr) -> bool {
        let mask = u32::from(self.netmask);
        mask != 0 && (u32::from(self.ip) & mask) == (u32::from(target) & mask)
    }

    fn rank(&self) -> u8 {
        lan_rank(&LanAddr {
            name: self.name.clone(),
            ip: self.ip,
        })
    }
}

/// Picks the best non-tunnel interface to bind an outbound IPv4 socket toward `target`.
pub fn select_interface_for_target_v4(
    target: Ipv4Addr,
    ifaces: &[PhysicalInterfaceV4],
    has_active_tunnel: bool,
) -> Option<PhysicalInterfaceV4> {
    if target.is_loopback() || target.is_unspecified() || fake_ip(target) {
        return None;
    }

    if let Some(best_on_link) = ifaces
        .iter()
        .filter(|iface| {
            !iface.is_cellular && !iface.ip.is_link_local() && iface.matches_subnet(target)
        })
        .max_by(|left, right| {
            left.prefix_len()
                .cmp(&right.prefix_len())
                .then_with(|| right.rank().cmp(&left.rank()))
                .then_with(|| right.index.cmp(&left.index))
        })
    {
        return Some(best_on_link.clone());
    }

    if !has_active_tunnel {
        return None;
    }

    ifaces
        .iter()
        .filter(|iface| !iface.is_cellular && !iface.ip.is_link_local())
        .min_by(|left, right| {
            left.rank()
                .cmp(&right.rank())
                .then(left.index.cmp(&right.index))
        })
        .or_else(|| ifaces.iter().min_by_key(|iface| iface.index))
        .cloned()
}

#[cfg(unix)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
fn is_tunnel_or_vpn_iface(name: &str) -> bool {
    if tunnel_name(name) {
        return true;
    }
    let lower = name.trim().to_ascii_lowercase();
    ["ppp", "ipsec"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

#[cfg(unix)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
fn is_cellular_iface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    ["pdp_ip", "rmnet", "ccmni"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

#[cfg(unix)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
fn probe_interfaces_v4() -> (Vec<PhysicalInterfaceV4>, bool) {
    let mut ifaces = Vec::new();
    let mut has_active_tunnel = false;
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return (ifaces, false);
        }
        let mut cursor = head;
        while !cursor.is_null() {
            let ifa = &*cursor;
            cursor = ifa.ifa_next;
            let flags = ifa.ifa_flags as u32;
            let up = libc::IFF_UP as u32;
            let loopback = libc::IFF_LOOPBACK as u32;
            if flags & up == 0 || flags & loopback != 0 || ifa.ifa_name.is_null() {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name)
                .to_string_lossy()
                .into_owned();
            if is_tunnel_or_vpn_iface(&name) {
                has_active_tunnel = true;
                continue;
            }
            if ifa.ifa_addr.is_null() || i32::from((*ifa.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr));
            if !usable_v4(ip) || fake_ip(ip) {
                continue;
            }
            let index = libc::if_nametoindex(ifa.ifa_name);
            if index == 0 {
                continue;
            }
            let netmask = if !ifa.ifa_netmask.is_null()
                && i32::from((*ifa.ifa_netmask).sa_family) == libc::AF_INET
            {
                let nm = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                Ipv4Addr::from(u32::from_be(nm.sin_addr.s_addr))
            } else {
                Ipv4Addr::UNSPECIFIED
            };
            ifaces.push(PhysicalInterfaceV4 {
                is_cellular: is_cellular_iface(&name),
                name,
                index,
                ip,
                netmask,
            });
        }
        libc::freeifaddrs(head);
    }
    (ifaces, has_active_tunnel)
}

#[cfg(target_vendor = "apple")]
const IFACE_V4_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(target_vendor = "apple")]
struct CachedIfacesV4 {
    captured_at: std::time::Instant,
    ifaces: Vec<PhysicalInterfaceV4>,
    has_active_tunnel: bool,
}

#[cfg(target_vendor = "apple")]
fn iface_v4_cache() -> &'static std::sync::Mutex<Option<CachedIfacesV4>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedIfacesV4>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(target_vendor = "apple")]
fn invalidate_interface_cache_v4() {
    if let Ok(mut guard) = iface_v4_cache().lock() {
        *guard = None;
    }
}

#[cfg(target_vendor = "apple")]
fn pick_bound_interface_with_probe(
    target: Ipv4Addr,
    cache: &std::sync::Mutex<Option<CachedIfacesV4>>,
    ttl: std::time::Duration,
    probe: impl FnOnce() -> (Vec<PhysicalInterfaceV4>, bool),
) -> Option<PhysicalInterfaceV4> {
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.as_ref()
        && cached.captured_at.elapsed() < ttl
    {
        return select_interface_for_target_v4(target, &cached.ifaces, cached.has_active_tunnel);
    }
    let (ifaces, has_active_tunnel) = probe();
    let picked = select_interface_for_target_v4(target, &ifaces, has_active_tunnel);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(CachedIfacesV4 {
            captured_at: std::time::Instant::now(),
            ifaces,
            has_active_tunnel,
        });
    }
    picked
}

#[cfg(target_vendor = "apple")]
fn pick_bound_interface_v4(target: Ipv4Addr) -> Option<PhysicalInterfaceV4> {
    pick_bound_interface_with_probe(
        target,
        iface_v4_cache(),
        IFACE_V4_CACHE_TTL,
        probe_interfaces_v4,
    )
}

#[cfg(target_vendor = "apple")]
fn is_iface_invalidation_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NetworkUnreachable | std::io::ErrorKind::AddrNotAvailable
    ) || err
        .raw_os_error()
        .is_some_and(|code| code == libc::ENETUNREACH || code == libc::EADDRNOTAVAIL)
}

#[cfg(target_vendor = "apple")]
fn bind_socket_v4_to_if(socket: &TcpSocket, if_index: u32) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let idx = if_index as libc::c_uint;
    let rc = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_BOUND_IF,
            (&idx as *const libc::c_uint).cast::<libc::c_void>(),
            std::mem::size_of::<libc::c_uint>() as libc::socklen_t,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

async fn connect_v4(ip: Ipv4Addr, port: u16) -> std::io::Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    #[cfg(target_vendor = "apple")]
    let bound_if = pick_bound_interface_v4(ip);
    #[cfg(target_vendor = "apple")]
    if let Some(ref iface) = bound_if
        && let Err(err) = bind_socket_v4_to_if(&socket, iface.index)
    {
        if is_iface_invalidation_error(&err) {
            invalidate_interface_cache_v4();
        }
        return Err(err);
    }
    let stream = match socket.connect(SocketAddr::new(IpAddr::V4(ip), port)).await {
        Ok(stream) => stream,
        Err(err) => {
            #[cfg(target_vendor = "apple")]
            if bound_if.is_some() && is_iface_invalidation_error(&err) {
                invalidate_interface_cache_v4();
            }
            return Err(err);
        }
    };
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Connects a TCP stream to `(host, port)`, binding to the physical/bridge interface on Apple
/// targets whenever `host` matches a local subnet or an active VPN tunnel would otherwise hijack it.
pub async fn connect_tcp_bypassing_tun(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let trimmed = host.trim();
    let clean = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);

    if let Ok(ip) = clean.parse::<Ipv4Addr>() {
        return connect_v4(ip, port).await;
    }
    if let Ok(ip6) = clean.parse::<Ipv6Addr>() {
        let stream = TcpStream::connect((ip6, port)).await?;
        let _ = stream.set_nodelay(true);
        return Ok(stream);
    }

    let addrs = tokio::net::lookup_host((clean, port)).await?;
    let mut last_err = None;
    for addr in addrs {
        let res = match addr {
            SocketAddr::V4(v4) => connect_v4(*v4.ip(), v4.port()).await,
            SocketAddr::V6(v6) => TcpStream::connect(v6).await,
        };
        match res {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no addresses resolved for {clean}:{port}"),
        )
    }))
}

fn split_authority_host_port(authority: &str) -> std::io::Result<(&str, u16)> {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((host, port_part)) = rest.split_once("]:")
    {
        let port = port_part.parse::<u16>().map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("invalid port: {e}"),
            )
        })?;
        return Ok((host, port));
    }
    let (host, port_part) = trimmed.rsplit_once(':').ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("missing port in authority '{trimmed}'"),
        )
    })?;
    let port = port_part.parse::<u16>().map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid port: {e}"),
        )
    })?;
    Ok((host, port))
}

/// Parses `[host]:port` or `host:port` and dials via `connect_tcp_bypassing_tun`.
pub async fn connect_tcp_addr_bypassing_tun(authority: &str) -> std::io::Result<TcpStream> {
    let (host, port) = split_authority_host_port(authority)?;
    connect_tcp_bypassing_tun(host, port).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn iface(
        name: &str,
        index: u32,
        ip: [u8; 4],
        mask: [u8; 4],
        is_cellular: bool,
    ) -> PhysicalInterfaceV4 {
        PhysicalInterfaceV4 {
            name: name.to_string(),
            index,
            ip: Ipv4Addr::from(ip),
            netmask: Ipv4Addr::from(mask),
            is_cellular,
        }
    }

    #[test]
    fn selects_iphone_hotspot_bridge100_for_172_20_10_2_over_cellular_and_tunnel() {
        let ifaces = vec![
            iface("pdp_ip0", 5, [10, 120, 4, 8], [255, 255, 255, 255], true),
            iface(
                "bridge100",
                14,
                [172, 20, 10, 1],
                [255, 255, 255, 240],
                false,
            ),
        ];
        let picked = select_interface_for_target_v4(Ipv4Addr::new(172, 20, 10, 2), &ifaces, true);
        assert_eq!(picked.as_ref().map(|i| i.index), Some(14));
        assert_eq!(picked.as_ref().map(|i| i.name.as_str()), Some("bridge100"));
    }

    #[test]
    fn unmatched_target_falls_back_to_physical_when_tunnel_active_and_skips_loopback() {
        let ifaces = vec![
            iface("pdp_ip0", 5, [10, 120, 4, 8], [255, 255, 255, 255], true),
            iface("en0", 11, [192, 168, 1, 22], [255, 255, 255, 0], false),
            iface(
                "bridge100",
                14,
                [172, 20, 10, 1],
                [255, 255, 255, 240],
                false,
            ),
        ];
        // Non-on-link candidate while tunnel is active still binds off-utun (en0 LAN beats cellular/bridge).
        let off_link =
            select_interface_for_target_v4(Ipv4Addr::new(192, 168, 64, 1), &ifaces, true);
        assert!(off_link.is_some());

        // Without active tunnel, unmatched non-on-link targets leave OS routing unchanged.
        assert!(
            select_interface_for_target_v4(Ipv4Addr::new(192, 168, 64, 1), &ifaces, false)
                .is_none()
        );

        // Loopback never binds to a physical interface.
        assert!(select_interface_for_target_v4(Ipv4Addr::LOCALHOST, &ifaces, true).is_none());
        assert!(
            select_interface_for_target_v4(Ipv4Addr::new(127, 0, 0, 2), &ifaces, true).is_none()
        );
    }

    #[test]
    fn connect_tcp_addr_bypassing_tun_connects_loopback() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let accept = tokio::spawn(async move { listener.accept().await.is_ok() });
            let _stream = connect_tcp_addr_bypassing_tun(&format!("127.0.0.1:{port}"))
                .await
                .expect("loopback connect should succeed");
            assert!(accept.await.unwrap());
        });
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn apple_interface_probe_cache_hits_and_invalidates() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cache = std::sync::Mutex::new(None);
        let probes = AtomicUsize::new(0);
        let sample = vec![iface(
            "en0",
            11,
            [192, 168, 1, 22],
            [255, 255, 255, 0],
            false,
        )];
        let target = Ipv4Addr::new(192, 168, 1, 99);

        let first = pick_bound_interface_with_probe(
            target,
            &cache,
            std::time::Duration::from_secs(2),
            || {
                probes.fetch_add(1, Ordering::Relaxed);
                (sample.clone(), false)
            },
        );
        assert_eq!(first.as_ref().map(|i| i.index), Some(11));
        assert_eq!(probes.load(Ordering::Relaxed), 1);

        // Warm cache within TTL must not re-run interface probing.
        let second = pick_bound_interface_with_probe(
            target,
            &cache,
            std::time::Duration::from_secs(2),
            || {
                probes.fetch_add(1, Ordering::Relaxed);
                (Vec::new(), false)
            },
        );
        assert_eq!(second.as_ref().map(|i| i.index), Some(11));
        assert_eq!(probes.load(Ordering::Relaxed), 1);

        // Clearing cache or expired TTL triggers a fresh probe.
        *cache.lock().unwrap() = None;
        let third = pick_bound_interface_with_probe(
            target,
            &cache,
            std::time::Duration::from_secs(2),
            || {
                probes.fetch_add(1, Ordering::Relaxed);
                (sample.clone(), false)
            },
        );
        assert_eq!(third.as_ref().map(|i| i.index), Some(11));
        assert_eq!(probes.load(Ordering::Relaxed), 2);
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn apple_interface_cache_invalidation_errors() {
        let net_unreach = std::io::Error::from_raw_os_error(libc::ENETUNREACH);
        let addr_na = std::io::Error::from_raw_os_error(libc::EADDRNOTAVAIL);
        let refused = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused");
        assert!(is_iface_invalidation_error(&net_unreach));
        assert!(is_iface_invalidation_error(&addr_na));
        assert!(!is_iface_invalidation_error(&refused));
    }
}
