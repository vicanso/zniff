#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use crate::lan_addrs::{
    LanAddr, choose_lan, fake_ip, lan_addrs, lan_rank, routed_v4, tunnel_name, usable_v4,
};

pub(crate) fn load_listen_all() -> bool {
    saved_config().listen_all
}

pub(crate) fn store_listen_all(on: bool) -> std::io::Result<()> {
    save_config(|config| config.listen_all = on)
}

pub(crate) fn load_lang_pref() -> Option<Lang> {
    saved_config().language.as_deref().and_then(parse_pref)
}

pub(crate) fn store_lang_pref(lang: Option<Lang>) -> std::io::Result<()> {
    save_config(|config| config.language = config::language_name(lang))
}

pub(crate) fn is_listening_lan(listen: &str) -> bool {
    listen
        .rsplit_once(':')
        .is_some_and(|(host, _)| host == "0.0.0.0")
}

pub(crate) fn publish_lan(
    listen: &str,
    previous: &str,
    addrs_out: Signal<Vec<LanAddr>>,
    choice: Signal<String>,
    url_out: Signal<String>,
    qr_out: Signal<String>,
) {
    if !is_listening_lan(listen) {
        addrs_out.set(Vec::new());
        url_out.set(String::new());
        qr_out.set(String::new());
        return;
    }
    let addrs = lan_addrs();
    let chosen = choose_lan(&addrs, routed_v4(), previous);
    let ip = chosen.as_ref().map(|addr| addr.ip);
    addrs_out.set(addrs);
    choice.set(ip.map(|ip| ip.to_string()).unwrap_or_default());
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
    let mut url = cert_url(listen, ip);
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
    let mut qr = match ip {
        Some(ip) if !url.is_empty() => write_ca_qr(&url, ip).unwrap_or_default(),
        _ => String::new(),
    };
    #[cfg(target_arch = "wasm32")]
    if url.is_empty()
        && let Some((_, port)) = listen.rsplit_once(':')
        && let Ok(port_num) = port.parse::<u16>()
        && port_num > 0
        && let Some(host) = proxy::web_base_host()
    {
        url = format!("http://{host}:{port_num}/zniff");
        qr = write_ca_qr(&url, Ipv4Addr::LOCALHOST).unwrap_or_default();
    }
    url_out.set(url);
    qr_out.set(qr);
}

/// Returns the HTTP proxy base URL (`http://<host>:<port>`) suitable for pointing
/// clients at this zniff instance.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn client_proxy_url(controls: &Controls) -> String {
    let port = lock_port(&controls.listen_port);
    #[cfg(not(target_arch = "wasm32"))]
    {
        format!("http://127.0.0.1:{port}")
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(host) = proxy::web_base_host() {
            return format!("http://{host}:{port}");
        }
        if lock_bool(&controls.listen_all)
            && let Some(ip) = choose_lan(&lan_addrs(), routed_v4(), "").map(|a| a.ip)
        {
            return format!("http://{ip}:{port}");
        }
        format!("http://127.0.0.1:{port}")
    }
}

pub(crate) fn cert_url(listen: &str, ip: Option<Ipv4Addr>) -> String {
    if !is_listening_lan(listen) {
        return String::new();
    }
    let Some((_, port)) = listen.rsplit_once(':') else {
        return String::new();
    };
    let Some(ip) = ip else {
        return String::new();
    };
    let Ok(port) = port.parse::<u16>() else {
        return String::new();
    };
    if port == 0 {
        return String::new();
    }
    format!("http://{ip}:{port}/zniff")
}

pub(crate) fn write_ca_qr(text: &str, ip: Ipv4Addr) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let modules = code.width();
    let scale = 4u32;
    let quiet = 2u32;
    let side = (modules as u32 + quiet * 2) * scale;
    let mut raw = Vec::with_capacity(((side + 1) * side) as usize);
    for y in 0..side {
        raw.push(0);
        for x in 0..side {
            let mx = x / scale;
            let my = y / scale;
            let inside = mx >= quiet
                && my >= quiet
                && (mx - quiet) < modules as u32
                && (my - quiet) < modules as u32;
            let dark = inside
                && code[((mx - quiet) as usize, (my - quiet) as usize)] == qrcode::Color::Dark;
            raw.push(if dark { 0 } else { 255 });
        }
    }
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut zlib, &raw).ok()?;
    let compressed = zlib.finish().ok()?;
    let png = png_gray(&compressed, side, side);
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ip;
        Some(format!(
            "data:image/png;base64,{}",
            session::base64_encode(&png)
        ))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = ca::data_dir().join("preview");
        std::fs::create_dir_all(&dir).ok()?;
        let port = text.rsplit_once(':')?.1.split('/').next().unwrap_or("0");
        let path = dir.join(format!(
            "ca-qr-{}-{port}.png",
            ip.to_string().replace('.', "-")
        ));
        std::fs::write(&path, png).ok()?;
        Some(path.to_string_lossy().into_owned())
    }
}

pub(crate) fn png_gray(zlib_data: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 0, 0, 0, 0]);
    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    out.extend(present::png_chunk(b"IHDR", &ihdr));
    out.extend(present::png_chunk(b"IDAT", zlib_data));
    out.extend(present::png_chunk(b"IEND", &[]));
    out
}

pub(crate) fn format_bytes(bytes: usize) -> String {
    present::bytes(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct LanHotplugSignals {
    pub(crate) addrs: Signal<Vec<LanAddr>>,
    pub(crate) choice: Signal<String>,
    pub(crate) url: Signal<String>,
    pub(crate) qr_path: Signal<String>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll_lan_hotplug_if_due(
    last_probe: &mut std::time::SystemTime,
    listen: &str,
    qr_open: bool,
    controls: &std::sync::Arc<super::Controls>,
    signals: LanHotplugSignals,
) -> bool {
    if cfg!(test) {
        return false;
    }
    if crate::clock::elapsed(*last_probe) < std::time::Duration::from_secs(2) {
        return false;
    }
    *last_probe = crate::clock::now();
    let lan_active = is_listening_lan(listen);
    if !lan_active && !qr_open {
        return false;
    }
    let prev_addrs = signals.addrs.get_untracked();
    let prev_choice = signals.choice.get_untracked();
    let fresh_addrs = crate::lan_addrs::lan_addrs();
    let choice_still_present =
        !prev_choice.is_empty() && fresh_addrs.iter().any(|a| a.ip.to_string() == prev_choice);
    let newly_attached_usb = fresh_addrs.iter().any(|a| {
        crate::lan_addrs::is_usb_tether_addr(a) && !prev_addrs.iter().any(|p| p.ip == a.ip)
    });
    let active_phone_over_bridge = fresh_addrs
        .iter()
        .any(crate::lan_addrs::is_active_phone_tether_addr)
        && prev_choice
            .parse::<Ipv4Addr>()
            .ok()
            .and_then(|ip| fresh_addrs.iter().find(|a| a.ip == ip))
            .is_some_and(|a| crate::lan_addrs::is_macos_usb_sharing_v4(&a.name, a.ip));
    if fresh_addrs == prev_addrs
        && choice_still_present
        && !newly_attached_usb
        && !active_phone_over_bridge
    {
        return false;
    }
    let hint_previous = if newly_attached_usb || active_phone_over_bridge {
        String::new()
    } else {
        prev_choice
    };
    publish_lan(
        listen,
        &hint_previous,
        signals.addrs,
        signals.choice,
        signals.url,
        signals.qr_path,
    );
    if lan_active {
        let ipv4s: Vec<Ipv4Addr> = signals
            .addrs
            .get_untracked()
            .into_iter()
            .filter(|a| crate::lan_addrs::lan_rank(a) < 9)
            .map(|a| a.ip)
            .collect();
        controls.hub.ensure_mobile_mdns(listen, &ipv4s);
    }
    true
}
