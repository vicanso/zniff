pub use zniff_core::lan_addrs::*;

#[cfg(target_arch = "wasm32")]
pub(crate) fn routed_v4() -> Option<std::net::Ipv4Addr> {
    crate::proxy::server_routed_v4()
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn lan_addrs() -> Vec<LanAddr> {
    let mut addrs = list_v4_addrs();
    if let Some(host) = crate::proxy::web_base_host()
        && let Ok(ip) = host.parse::<std::net::Ipv4Addr>()
        && usable_v4(ip)
        && !addrs.iter().any(|item| item.ip == ip)
    {
        addrs.insert(
            0,
            LanAddr {
                name: "web".to_string(),
                ip,
            },
        );
    }
    addrs.sort_by(|left, right| {
        lan_rank(left)
            .cmp(&lan_rank(right))
            .then(left.name.cmp(&right.name))
            .then(left.ip.octets().cmp(&right.ip.octets()))
    });
    addrs
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn list_v4_addrs() -> Vec<LanAddr> {
    crate::proxy::server_lan_addrs()
}
