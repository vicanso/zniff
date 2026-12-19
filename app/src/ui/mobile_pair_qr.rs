//! Desktop-only mobile sync pairing QR panel, device list, and localhost -> LAN refresh helpers.

#[allow(unused_imports)]
use super::*;

use std::io::Write;
use std::path::Path;

use super::footer_qr::{QrPopoverProps, qr_local_only_notice};

#[derive(Clone, Copy)]
pub(crate) struct MobilePairUi {
    pub(crate) payload: Signal<Option<crate::mobile_sync::PairingPayload>>,
    pub(crate) qr_path: Signal<String>,
    pub(crate) devices: Signal<Vec<crate::mobile_sync::PairedDevicePublic>>,
}

fn ips_are_loopback_only(ips: &[String]) -> bool {
    !ips.is_empty() && ips.iter().all(|ip| ip == "127.0.0.1" || ip == "::1")
}

pub(crate) fn ensure_mobile_pairing(qr: &QrPopoverProps, pair_ui: MobilePairUi, force_new: bool) {
    let sync = qr.controls.hub.mobile_sync();
    pair_ui.devices.set(sync.list_devices());
    let listen_str = qr.listen.get_untracked();
    let lan_active = is_listening_lan(&listen_str);
    let chosen = qr.lan_choice.get_untracked();
    let proxy_port = listen_str
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or_else(|| lock_port(&qr.controls.listen_port));

    let mut raw_ips = Vec::new();
    if lan_active {
        if !cfg!(test) {
            let live_addrs: Vec<_> = crate::lan_addrs::lan_addrs()
                .into_iter()
                .filter(|addr| crate::lan_addrs::lan_rank(addr) < 9)
                .collect();
            if !chosen.is_empty() && live_addrs.iter().any(|a| a.ip.to_string() == chosen) {
                raw_ips.push(chosen.clone());
            }
            for addr in qr
                .lan_addrs
                .get_untracked()
                .into_iter()
                .filter(|addr| crate::lan_addrs::lan_rank(addr) < 9)
            {
                if live_addrs.is_empty() || live_addrs.iter().any(|a| a.ip == addr.ip) {
                    raw_ips.push(addr.ip.to_string());
                }
            }
            for addr in live_addrs {
                raw_ips.push(addr.ip.to_string());
            }
        } else {
            if !chosen.is_empty() {
                raw_ips.push(chosen.clone());
            }
            for addr in qr
                .lan_addrs
                .get_untracked()
                .into_iter()
                .filter(|addr| crate::lan_addrs::lan_rank(addr) < 9)
            {
                raw_ips.push(addr.ip.to_string());
            }
        }
    }
    if raw_ips.is_empty() {
        raw_ips.push("127.0.0.1".to_string());
    }
    let ips = crate::lan_addrs::order_usb_first_hosts(&raw_ips);
    let ipv4s: Vec<Ipv4Addr> = ips
        .iter()
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|ip| usable_v4(*ip) && !crate::lan_addrs::fake_ip(*ip))
        .collect();

    if !force_new && let Some(active) = sync.active_pairing() {
        let stale_loopback = lan_active && ips_are_loopback_only(&active.ips);
        let nic_changed = lan_active
            && !chosen.is_empty()
            && ips.contains(&chosen)
            && !active.ips.contains(&chosen);
        let ips_changed = active.ips != ips;
        let port_changed = active.proxy_port != proxy_port;
        if !stale_loopback && !nic_changed && !ips_changed && !port_changed {
            let existing_empty = pair_ui.qr_path.with_untracked(String::is_empty);
            if existing_empty || pair_ui.payload.get_untracked().as_ref() != Some(&active) {
                if let Some(path) = write_pair_qr_png(qr.controls.hub.ca.dir(), &active.to_uri()) {
                    pair_ui.qr_path.set(path);
                }
                pair_ui.payload.set(Some(active));
            }
            return;
        }
    }

    if !cfg!(test) && lan_active {
        qr.controls.hub.ensure_mobile_mdns(&listen_str, &ipv4s);
    }
    let payload = sync.begin_pairing(
        ips,
        proxy_port,
        0,
        &qr.controls.hub.ca,
        crate::mobile_sync::PAIR_TOKEN_TTL,
    );
    let uri = payload.to_uri();
    pair_ui
        .qr_path
        .set(write_pair_qr_png(qr.controls.hub.ca.dir(), &uri).unwrap_or_default());
    pair_ui.payload.set(Some(payload));
}

pub(crate) fn write_pair_qr_png(ca_dir: &Path, uri: &str) -> Option<String> {
    let code = qrcode::QrCode::new(uri.as_bytes()).ok()?;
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
    Write::write_all(&mut zlib, &raw).ok()?;
    let compressed = zlib.finish().ok()?;
    let png = png_gray(&compressed, side, side);

    let dir = ca_dir.join("preview");
    std::fs::create_dir_all(&dir).ok()?;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && name.starts_with("pair-qr-")
                && name.ends_with(".png")
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let mut hash = 0xcbf29ce484222325_u64;
    for b in uri.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let path = dir.join(format!("pair-qr-{hash:016x}.png"));
    std::fs::write(&path, png).ok()?;
    Some(path.to_string_lossy().into_owned())
}

pub(crate) fn qr_mode_switcher(qr: QrPopoverProps, pair_ui: MobilePairUi) -> impl IntoElement {
    let mode = qr.qr_mode;
    let cert_ref = element_ref();
    let pair_ref = element_ref();
    let switch_qr = qr;
    ui_segmented_tabs_track(tr_opt("扫码模式", "QR Mode"))
        .child(ui_sliding_indicator(
            move || Some(if mode.get() == 0 { cert_ref } else { pair_ref }),
            SegmentedTone::Card,
        ))
        .child(ui_tracked_tab(
            cert_ref,
            move || mode.get() == 0,
            move || mode.set(0),
            ui_xs(tr("安装证书", "Cert Install"))
                .text_color(move || ui_pick(mode.get() == 0, fg_primary(), fg_muted())),
        ))
        .child(ui_tracked_tab(
            pair_ref,
            move || mode.get() == 1,
            move || {
                mode.set(1);
                ensure_mobile_pairing(&switch_qr, pair_ui, false);
            },
            ui_xs(tr("协同配对", "Pair Device"))
                .text_color(move || ui_pick(mode.get() == 1, fg_primary(), fg_muted())),
        ))
}

pub(crate) fn qr_pair_body(qr: QrPopoverProps, pair_ui: MobilePairUi) -> impl IntoElement {
    let effect_qr = qr.clone();
    effect(move || {
        let _ = effect_qr.listen.get();
        let _ = effect_qr.lan_choice.get();
        let _ = effect_qr.lan_addrs.get();
        if effect_qr.qr_mode.get() == 1 {
            untracked(|| ensure_mobile_pairing(&effect_qr, pair_ui, false));
        }
    });
    let notice_controls = qr.controls.clone();
    let notice_listen = qr.listen;
    let notice_listen_all = qr.listen_all;
    ui_col()
        .w_full()
        .gap_2p5()
        .child(when(
            move || !is_listening_lan(&notice_listen.get()),
            move || qr_local_only_notice(notice_listen, notice_listen_all, notice_controls.clone()),
        ))
        .child(
            ui_row()
                .w_full()
                .flex_wrap()
                .items_start()
                .gap_3()
                .child(qr_pair_code_column(qr.clone(), pair_ui))
                .child(qr_pair_details_column(&qr, pair_ui)),
        )
        .child(qr_pair_devices_section(qr, pair_ui))
}

fn qr_pair_code_column(qr: QrPopoverProps, pair_ui: MobilePairUi) -> impl IntoElement {
    ui_col()
        .w(px(204.0))
        .flex_shrink_0()
        .items_center()
        .gap_1p5()
        .child(when(
            move || !pair_ui.qr_path.get().is_empty(),
            move || {
                view().p_2().rounded(px(RADIUS_MD)).bg(qr_surface()).child(
                    image(move || pair_ui.qr_path.get())
                        .w(px(168.0))
                        .h(px(168.0)),
                )
            },
        ))
        .child(
            ui_xs(tr("一次性配对码 · 5 分钟有效", "One-time code · 5m TTL"))
                .tabular_nums()
                .text_color(fg_muted()),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .on_press(move || ensure_mobile_pairing(&qr, pair_ui, true))
                .child(compact_control_text(
                    tr("刷新配对码", "Refresh Code"),
                    ControlSize::Xs.text_size(),
                )),
        )
}

fn qr_pair_details_column(qr: &QrPopoverProps, pair_ui: MobilePairUi) -> impl IntoElement {
    let langs = ui_langs();
    let fp_colon = crate::mobile_sync::ca_fingerprint_colon(&qr.controls.hub.ca);
    let fp_for_copy = fp_colon.clone();
    let pair_uri_line = move || -> String {
        pair_ui
            .payload
            .with(|p| p.as_ref().map(|v| v.to_uri()).unwrap_or_default())
    };
    let lan_addrs_sig = qr.lan_addrs;
    let has_usb = move || {
        let addr_usb =
            lan_addrs_sig.with(|addrs| addrs.iter().any(crate::lan_addrs::is_usb_tether_addr));
        let payload_usb = pair_ui.payload.with(|p| {
            p.as_ref().is_some_and(|info| {
                info.ips
                    .iter()
                    .any(|ip| crate::lan_addrs::is_usb_tether_host(ip))
            })
        });
        addr_usb || payload_usb
    };
    ui_col()
        .flex_1()
        .min_w(px(230.0))
        .gap_2()
        .child(
            ui_row()
                .w_full()
                .items_center()
                .gap_1p5()
                .child(
                    ui_xs(move || -> SharedString {
                        let lang = ui_lang(langs);
                        pair_ui.payload.with(|p| match p {
                            Some(info) => format!(
                                "{} · :{} · {}",
                                info.device_name,
                                info.proxy_port,
                                crate::mobile_mdns::MDNS_SERVICE_TYPE
                            )
                            .into(),
                            None => t(lang, "正在生成配对凭证…", "Generating pair payload…").into(),
                        })
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .tabular_nums()
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(fg_secondary()),
                )
                .child(when(has_usb, move || {
                    ui_badge(tr("USB 直连", "USB Direct"), BadgeTone::Ok).flex_shrink_0()
                })),
        )
        .child(qr_pair_pin_card(pair_ui))
        .child(qr_pair_copy_card(
            "配对 URI",
            "Pair URI",
            border_strong(),
            fg_primary(),
            pair_uri_line,
        ))
        .child(qr_pair_copy_card(
            "CA SHA-256 指纹",
            "CA SHA-256 Fingerprint",
            border_subtle(),
            fg_secondary(),
            move || fp_for_copy.clone(),
        ))
}

fn qr_pair_pin_card(pair_ui: MobilePairUi) -> impl IntoElement {
    let raw_pin = move || -> String {
        pair_ui
            .payload
            .with(|p| p.as_ref().map(|v| v.pair_code.clone()).unwrap_or_default())
    };
    let display_pin = move || -> SharedString {
        pair_ui
            .payload
            .with(|p| match p.as_ref() {
                Some(v) if !v.pair_code.is_empty() => v.formatted_pair_code(),
                _ => "------".to_string(),
            })
            .into()
    };
    ui_col()
        .w_full()
        .p_2()
        .gap_1()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .border_1()
        .border_color(border_strong())
        .child(
            ui_row_between()
                .child(ui_muted_xs(tr("6 位配对码", "6-Digit Pair PIN")))
                .child(ui_timed_copy_button(
                    ControlSize::Xs,
                    ButtonVariant::Ghost,
                    "复制",
                    "Copy",
                    raw_pin,
                )),
        )
        .child(ui_selectable_text(
            mono(display_pin)
                .font_weight(FontWeight::BOLD)
                .tabular_nums()
                .text_size(move || scaled_px(20.0))
                .text_color(fg_primary()),
        ))
}

fn qr_pair_copy_card(
    title_zh: &'static str,
    title_en: &'static str,
    border: AdaptiveColor,
    text_color: AdaptiveColor,
    get_text: impl Fn() -> String + 'static,
) -> impl IntoElement {
    let getter: Rc<dyn Fn() -> String> = Rc::new(get_text);
    let copy_getter = Rc::clone(&getter);
    ui_col()
        .w_full()
        .p_2()
        .gap_1()
        .rounded(px(RADIUS_MD))
        .bg(bg_code())
        .border_1()
        .border_color(border)
        .child(
            ui_row_between()
                .child(ui_muted_xs(tr(title_zh, title_en)))
                .child(ui_timed_copy_button(
                    ControlSize::Xs,
                    ButtonVariant::Ghost,
                    "复制",
                    "Copy",
                    move || copy_getter(),
                )),
        )
        .child(ui_selectable_text(
            mono(move || -> SharedString { getter().into() })
                .number_of_lines(2)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(px(TEXT_XS))
                .text_color(text_color),
        ))
}

fn qr_pair_devices_section(qr: QrPopoverProps, pair_ui: MobilePairUi) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_1p5()
        .pt_1()
        .border_t_1()
        .border_t_color(border_subtle())
        .child(
            ui_row_between()
                .child(
                    ui_xs(tr("已配对移动设备", "Paired Mobile Devices")).text_color(fg_secondary()),
                )
                .child(
                    ui_xs(move || -> SharedString {
                        pair_ui.devices.with(Vec::len).to_string().into()
                    })
                    .tabular_nums()
                    .text_color(fg_muted()),
                ),
        )
        .child(when(
            move || pair_ui.devices.with(Vec::is_empty),
            move || {
                muted_line(tr(
                    "暂无已配对设备，请用 zniff 移动端扫码完成配对。",
                    "No paired devices yet. Scan this QR with the zniff mobile app.",
                ))
            },
        ))
        .child(each(
            move || pair_ui.devices.get(),
            |dev| dev.device_id.clone(),
            move |dev_sig, _| {
                view()
                    .p_1p5()
                    .rounded(px(RADIUS_MD))
                    .bg(bg_code())
                    .child(paired_device_row(
                        qr.controls.clone(),
                        pair_ui.devices,
                        dev_sig,
                        "确认撤销？",
                        "Confirm?",
                    ))
            },
        ))
}
