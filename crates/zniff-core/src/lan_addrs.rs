//! Cross-platform LAN IPv4 discovery and ranking shared by the server,
//! `wasm32` web state client, and desktop QR/share views.

use std::net::Ipv4Addr;

/// Non-loopback IPv4 interface address discovered on the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanAddr {
    pub name: String,
    pub ip: Ipv4Addr,
}

/// Picks the preferred LAN interface from `addrs`, preserving `previous` when still present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanLinkKind {
    UsbTether,
    WiredOrWifi,
    Bridge,
    Other,
    VirtualOrTunnel,
}

pub fn is_ios_usb_hotspot_v4(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [172, 20, 10, d] if (d & 0xf0) == 0 && d != 0 && d != 15)
}

pub fn is_usb_interface_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    ["usb", "rndis", "ncm", "appleusb"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

pub fn is_macos_usb_sharing_v4(name: &str, ip: Ipv4Addr) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("bridge") && matches!(ip.octets(), [192, 168, 2, 1..=254])
}

pub fn is_android_usb_tether_v4(name: &str, ip: Ipv4Addr) -> bool {
    !tunnel_name(name)
        && usable_v4(ip)
        && !fake_ip(ip)
        && (is_usb_interface_name(name) || matches!(ip.octets(), [192, 168, 42, 1..=254]))
}

pub fn is_usb_tether_v4(name: &str, ip: Ipv4Addr) -> bool {
    if tunnel_name(name) || !usable_v4(ip) || fake_ip(ip) {
        return false;
    }
    is_ios_usb_hotspot_v4(ip)
        || is_macos_usb_sharing_v4(name, ip)
        || is_android_usb_tether_v4(name, ip)
}

pub fn is_usb_tether_host(host: &str) -> bool {
    let Ok(ip) = host.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    usable_v4(ip)
        && !fake_ip(ip)
        && (is_ios_usb_hotspot_v4(ip)
            || matches!(
                ip.octets(),
                [192, 168, 2, 1..=254] | [192, 168, 42, 1..=254]
            ))
}

pub fn classify_lan_addr(addr: &LanAddr) -> LanLinkKind {
    if tunnel_name(&addr.name) || fake_ip(addr.ip) || !usable_v4(addr.ip) {
        return LanLinkKind::VirtualOrTunnel;
    }
    if is_usb_tether_v4(&addr.name, addr.ip) {
        return LanLinkKind::UsbTether;
    }
    let name = addr.name.trim().to_ascii_lowercase();
    if ["en", "eth", "wlan", "wl"]
        .iter()
        .any(|p| name.starts_with(p))
    {
        LanLinkKind::WiredOrWifi
    } else if name.starts_with("bridge") {
        LanLinkKind::Bridge
    } else {
        LanLinkKind::Other
    }
}

pub fn is_active_phone_tether_v4(name: &str, ip: Ipv4Addr) -> bool {
    !tunnel_name(name)
        && usable_v4(ip)
        && !fake_ip(ip)
        && (is_ios_usb_hotspot_v4(ip) || is_android_usb_tether_v4(name, ip))
}

pub fn is_active_phone_tether_addr(addr: &LanAddr) -> bool {
    is_active_phone_tether_v4(&addr.name, addr.ip)
}

pub fn is_usb_tether_addr(addr: &LanAddr) -> bool {
    classify_lan_addr(addr) == LanLinkKind::UsbTether
}

pub fn order_usb_first_hosts(hosts: &[String]) -> Vec<String> {
    let mut active_phone = Vec::new();
    let mut macos_bridge = Vec::new();
    let mut other = Vec::new();
    for raw in hosts {
        let host = raw.trim();
        if host.is_empty()
            || active_phone
                .iter()
                .any(|existing: &String| existing == host)
            || macos_bridge
                .iter()
                .any(|existing: &String| existing == host)
            || other.iter().any(|existing: &String| existing == host)
        {
            continue;
        }
        if let Ok(ip) = host.parse::<Ipv4Addr>() {
            if fake_ip(ip) {
                continue;
            }
            if usable_v4(ip)
                && (is_ios_usb_hotspot_v4(ip) || matches!(ip.octets(), [192, 168, 42, 1..=254]))
            {
                active_phone.push(host.to_string());
                continue;
            }
            if usable_v4(ip) && matches!(ip.octets(), [192, 168, 2, 1..=254]) {
                macos_bridge.push(host.to_string());
                continue;
            }
        }
        other.push(host.to_string());
    }
    active_phone.extend(macos_bridge);
    active_phone.extend(other);
    active_phone
}

pub fn choose_lan(addrs: &[LanAddr], routed: Option<Ipv4Addr>, previous: &str) -> Option<LanAddr> {
    if let Some(found) = addrs.iter().find(|addr| addr.ip.to_string() == previous) {
        let stale_bridge_vs_hotspot = is_macos_usb_sharing_v4(&found.name, found.ip)
            && addrs.iter().any(is_active_phone_tether_addr);
        if !stale_bridge_vs_hotspot {
            return Some(found.clone());
        }
    }
    if let Some(found) =
        addrs
            .iter()
            .filter(|addr| is_usb_tether_addr(addr))
            .min_by(|left, right| {
                (!is_active_phone_tether_addr(left))
                    .cmp(&(!is_active_phone_tether_addr(right)))
                    .then(left.name.cmp(&right.name))
                    .then(left.ip.octets().cmp(&right.ip.octets()))
            })
    {
        return Some(found.clone());
    }
    if let Some(ip) = routed
        && let Some(found) = addrs
            .iter()
            .find(|addr| addr.ip == ip && lan_rank(addr) < 9)
    {
        return Some(found.clone());
    }
    if let Some(found) = addrs
        .iter()
        .filter(|addr| lan_rank(addr) < 9)
        .min_by(|left, right| {
            lan_rank(left)
                .cmp(&lan_rank(right))
                .then(left.name.cmp(&right.name))
                .then(left.ip.octets().cmp(&right.ip.octets()))
        })
    {
        return Some(found.clone());
    }
    addrs.first().cloned().or_else(|| {
        routed
            .filter(|ip| usable_v4(*ip) && !fake_ip(*ip))
            .map(|ip| LanAddr {
                name: String::new(),
                ip,
            })
    })
}

pub fn lan_rank(addr: &LanAddr) -> u8 {
    match classify_lan_addr(addr) {
        LanLinkKind::UsbTether => 0,
        LanLinkKind::WiredOrWifi => 1,
        LanLinkKind::Bridge => 2,
        LanLinkKind::Other => 5,
        LanLinkKind::VirtualOrTunnel => 9,
    }
}

pub fn tunnel_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["utun", "tun", "tap", "tailscale", "wg"]
        .iter()
        .any(|p| name.starts_with(p))
}

pub fn fake_ip(ip: Ipv4Addr) -> bool {
    let [first, second, _, _] = ip.octets();
    first == 198 && (second == 18 || second == 19)
}

pub fn usable_v4(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_multicast()
}

/// IPv4 of the interface the OS would use to reach the public internet.
#[cfg(not(target_arch = "wasm32"))]
pub fn routed_v4() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("1.1.1.1:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if usable_v4(ip) => Some(ip),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn lan_addrs() -> Vec<LanAddr> {
    let mut addrs = list_v4_addrs();
    addrs.sort_by(|left, right| {
        lan_rank(left)
            .cmp(&lan_rank(right))
            .then(left.name.cmp(&right.name))
            .then(left.ip.octets().cmp(&right.ip.octets()))
    });
    addrs
}

#[cfg(unix)]
pub fn list_v4_addrs() -> Vec<LanAddr> {
    let mut out = Vec::new();
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cursor = head;
        while !cursor.is_null() {
            let ifa = &*cursor;
            cursor = ifa.ifa_next;
            if ifa.ifa_addr.is_null() {
                continue;
            }
            let flags = ifa.ifa_flags as u32;
            let up = libc::IFF_UP as u32;
            let loopback = libc::IFF_LOOPBACK as u32;
            if flags & up == 0 || flags & loopback != 0 {
                continue;
            }
            if i32::from((*ifa.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr));
            if !usable_v4(ip) || out.iter().any(|addr| addr.ip == ip) {
                continue;
            }
            let name = if ifa.ifa_name.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(ifa.ifa_name)
                    .to_string_lossy()
                    .into_owned()
            };
            out.push(LanAddr { name, ip });
        }
        libc::freeifaddrs(head);
    }
    out
}

#[cfg(windows)]
pub fn list_v4_addrs() -> Vec<LanAddr> {
    use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersInfo, IP_ADAPTER_INFO};

    let mut out = Vec::new();
    unsafe {
        let mut size = 16 * 1024u32;
        let mut buf;
        loop {
            buf = vec![0u8; size as usize];
            let result = GetAdaptersInfo(buf.as_mut_ptr() as *mut IP_ADAPTER_INFO, &mut size);
            if result == 0 {
                break;
            }
            if result != ERROR_BUFFER_OVERFLOW || size > 1024 * 1024 {
                return out;
            }
        }
        let mut cursor = buf.as_ptr() as *const IP_ADAPTER_INFO;
        while !cursor.is_null() {
            let adapter = &*cursor;
            let name = c_array_to_string(&adapter.Description);
            let mut address = &adapter.IpAddressList
                as *const windows_sys::Win32::NetworkManagement::IpHelper::IP_ADDR_STRING;
            while !address.is_null() {
                let item = &*address;
                let text = c_array_to_string(&item.IpAddress.String);
                if let Ok(ip) = text.parse::<Ipv4Addr>()
                    && usable_v4(ip)
                    && !out.iter().any(|addr| addr.ip == ip)
                {
                    out.push(LanAddr {
                        name: name.clone(),
                        ip,
                    });
                }
                address = item.Next;
            }
            cursor = adapter.Next;
        }
    }
    out
}

#[cfg(windows)]
pub fn c_array_to_string(bytes: &[i8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let raw = bytes[..end]
        .iter()
        .map(|byte| *byte as u8)
        .collect::<Vec<_>>();
    String::from_utf8_lossy(&raw).into_owned()
}

#[cfg(all(not(target_arch = "wasm32"), not(any(unix, windows))))]
pub fn list_v4_addrs() -> Vec<LanAddr> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(name: &str, octets: [u8; 4]) -> LanAddr {
        LanAddr {
            name: name.to_string(),
            ip: Ipv4Addr::from(octets),
        }
    }

    #[test]
    fn usb_classifier_identifies_ios_macos_and_android_and_excludes_vmnet() {
        assert_eq!(
            classify_lan_addr(&addr("en12", [172, 20, 10, 2])),
            LanLinkKind::UsbTether
        );
        assert!(is_ios_usb_hotspot_v4(Ipv4Addr::new(172, 20, 10, 14)));
        assert!(!is_ios_usb_hotspot_v4(Ipv4Addr::new(172, 20, 10, 15)));
        assert!(!is_ios_usb_hotspot_v4(Ipv4Addr::new(172, 20, 10, 16)));

        assert_eq!(
            classify_lan_addr(&addr("bridge101", [192, 168, 2, 1])),
            LanLinkKind::UsbTether
        );
        // macOS vmnet / Virtualization bridge100 must remain non-USB Bridge
        assert_eq!(
            classify_lan_addr(&addr("bridge100", [192, 168, 64, 1])),
            LanLinkKind::Bridge
        );
        assert!(!is_usb_tether_host("192.168.64.1"));

        assert_eq!(
            classify_lan_addr(&addr("usb0", [10, 0, 0, 5])),
            LanLinkKind::UsbTether
        );
        assert_eq!(
            classify_lan_addr(&addr("rndis0", [192, 168, 42, 129])),
            LanLinkKind::UsbTether
        );
        assert_eq!(
            classify_lan_addr(&addr("utun4", [172, 20, 10, 2])),
            LanLinkKind::VirtualOrTunnel
        );
    }

    #[test]
    fn choose_lan_prefers_usb_over_routed_wifi_when_no_previous() {
        let wifi = addr("en0", [10, 49, 81, 83]);
        let usb = addr("en12", [172, 20, 10, 2]);
        let vm = addr("bridge100", [192, 168, 64, 1]);
        let picked = choose_lan(&[wifi.clone(), vm, usb.clone()], Some(wifi.ip), "");
        assert_eq!(picked, Some(usb.clone()));

        // Explicit previous still wins when present
        let kept = choose_lan(&[wifi.clone(), usb], Some(wifi.ip), "10.49.81.83");
        assert_eq!(kept, Some(wifi));
    }

    #[test]
    fn order_usb_first_hosts_deduplicates_and_promotes_usb_ips() {
        let ordered = order_usb_first_hosts(&[
            " 10.49.81.83 ".to_string(),
            "192.168.2.1".to_string(),
            "198.18.0.1".to_string(),
            "192.168.64.1".to_string(),
            "172.20.10.2".to_string(),
            "172.20.10.2".to_string(),
            String::new(),
        ]);
        assert_eq!(
            ordered,
            vec!["172.20.10.2", "192.168.2.1", "10.49.81.83", "192.168.64.1"]
        );
    }

    #[test]
    fn choose_lan_promotes_active_hotspot_over_idle_macos_bridge() {
        let bridge = addr("bridge101", [192, 168, 2, 1]);
        let hotspot = addr("en0", [172, 20, 10, 2]);
        let picked = choose_lan(
            &[bridge.clone(), hotspot.clone()],
            Some(hotspot.ip),
            "192.168.2.1",
        );
        assert_eq!(picked, Some(hotspot));
    }
}
