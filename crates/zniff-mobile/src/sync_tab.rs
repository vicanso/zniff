//! Sync tab: desktop pairing hero, LAN discovery, manual URI pairing,
//! paired Desktop Bridge switch, bidirectional sync actions, and Allow-Hosts summary.
//!
//! ## Motion Inventory
//! - Discovery spinner / busy bars: 60fps `ui_pulse_animation` sweep; static under `reduce_motion()`.
//! - Grouped action rows & peer items: `MOTION_PRESS_MS` ease-out press highlight without scale.

use std::rc::Rc;

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::allow_hosts;
use zniff_core::i18n::{Lang, t};
use zniff_ui::allow_denied_summary::allow_denied_summary_view;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, ControlSize, RADIUS_GROUP_TOUCH, RADIUS_HERO_TOUCH, RowTone,
    RowTrailing, TOUCH_ROW_MIN_PT, TypeRole, apply_touch_micro, apply_type_role,
    touch_grouped_cell_bg, ui_action_row, ui_badge, ui_button, ui_cell_text_input, ui_col,
    ui_group_section, ui_group_text, ui_grouped_page_column, ui_inset_group, ui_row,
    ui_switch_row_subtitle, ui_value_row, ui_value_row_mono,
};
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_text, bg_cell_pressed, fg_muted, fg_on_accent, fg_primary,
    status_warn_bg,
};

use crate::header_actions::confirm_destructive;
use crate::host_bridge::{DiscoveredDesktop, HostCommand, MobileCaptureMode};
use crate::pin_pair_sheet::pin_pair_sheet_overlay;
use crate::state::MobileAppState;
use crate::sync_client::{
    PairingUri, SYNC_PUSH_CHUNK_SIZE, SyncFlowPushItem, exchange_pair_token, localize_sync_error,
    pull_rules_smart, push_rules_smart, send_flow_batch_smart,
};
use crate::ui_helpers::{mobile_cta_icon_button, mobile_tab_scroll_body};

pub fn sync_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let paired = state.paired;
    let split_state = state.clone();
    let unpaired_state = state.clone();
    let paired_state = state.clone();
    let allow_reset_state = state.clone();
    let allow_add_state = state.clone();
    let denied_summary = state.denied_summary;
    let allow_hosts_locked = state.allow_hosts_locked;

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(mobile_tab_scroll_body(
            move || split_state.is_tablet_split(),
            ui_grouped_page_column()
                .child(when(
                    move || paired.with(Option::is_none),
                    move || unpaired_sections(unpaired_state.clone()),
                ))
                .child(when(
                    move || paired.with(Option::is_some),
                    move || paired_sections(paired_state.clone(), langs),
                ))
                .child(allow_denied_summary_view(
                    denied_summary,
                    allow_hosts_locked,
                    move || {
                        allow_reset_state
                            .denied_summary
                            .set(allow_hosts::AllowDeniedSummary::default());
                    },
                    move |host| {
                        allow_add_state.allow_hosts_text.update(|prev| {
                            *prev = allow_hosts::append_allow_host(prev, &host);
                        });
                        allow_add_state.persist_prefs();
                        allow_add_state.notify("已加入 Allow Hosts", "Added to Allow Hosts", false);
                    },
                )),
        ))
        .child(pin_pair_sheet_overlay(state))
}

fn unpaired_sections(state: MobileAppState) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_6()
        .child(unpaired_hero_card(state.clone()))
        .child(lan_discovery_section(state.clone()))
        .child(manual_pair_section(state))
}

fn unpaired_hero_card(state: MobileAppState) -> impl IntoElement {
    let scan_state = state;
    let hero = view()
        .w_full()
        .p_5()
        .flex_col()
        .items_center()
        .gap_3()
        .child(
            view()
                .w(px(56.0))
                .h(px(56.0))
                .rounded_full()
                .bg(accent_blue_soft())
                .items_center()
                .justify_center()
                .child(glyph_px(
                    28.0,
                    || Glyph::DeviceDesktop,
                    || color(accent_blue_text()),
                )),
        )
        .child(
            apply_type_role(
                text(tr("连接桌面 zniff", "Connect to zniff Desktop")),
                TypeRole::Heading,
            )
            .text_center()
            .text_color(fg_primary()),
        )
        .child(
            apply_type_role(
                text(tr(
                    "在桌面端 zniff 打开「连接手机」生成二维码，或通过下方局域网自动发现与手动配对接入。",
                    "Open zniff Desktop → Connect on your computer, then scan the QR code or pick a desktop below.",
                )),
                TypeRole::Caption,
            )
            .text_center()
            .text_color(fg_muted()),
        )
        .child(mobile_cta_icon_button(
            Glyph::QrCode,
            tr("扫码配对", "Scan QR Code"),
            move || scan_state.host.post(HostCommand::SyncScanQr),
        ));

    ui_group_section(
        None,
        None,
        view()
            .w_full()
            .rounded(px(RADIUS_HERO_TOUCH))
            .bg(touch_grouped_cell_bg())
            .overflow_hidden()
            .child(hero),
    )
}

fn lan_discovery_section(state: MobileAppState) -> impl IntoElement {
    let peers_sig = state.discovered_peers;
    let discovering = state.mdns_discovering;

    ui_group_section(
        ui_group_text(tr("局域网内的桌面", "Desktops on This Network")),
        None,
        dynamic(move || {
            let discover_state = state.clone();
            let search_row = ui_action_row(
                tr("搜索局域网", "Search Network"),
                RowTone::Accent,
                Some(Glyph::Search),
                RowTrailing::Busy(Rc::new(move || discovering.get())),
            )
            .on_press(move || discover_state.request_mdns_discovery())
            .into_element();

            let mut peers = peers_sig.get();
            peers.sort_by_key(|p| !zniff_core::lan_addrs::is_usb_tether_host(&p.host));
            let mut rows = vec![search_row];
            for peer in peers {
                rows.push(discovered_peer_row(state.clone(), peer).into_element());
            }
            ui_inset_group(rows).into_element()
        }),
    )
}

fn discovered_peer_row(state: MobileAppState, peer: DiscoveredDesktop) -> impl IntoElement {
    let langs = ui_langs();
    let endpoint = format!("{}:{}", peer.host, peer.port);
    let pair_uri = peer.pair_uri.clone();
    let has_pair_uri = pair_uri.is_some();
    let peer_for_sheet = peer.clone();
    let is_usb = zniff_core::lan_addrs::is_usb_tether_host(&peer.host);

    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_3()
        .flex_row()
        .items_center()
        .justify_between()
        .active(|s| s.bg(bg_cell_pressed()))
        .on_press(move || {
            if let Some(uri) = &pair_uri {
                if state.sync_busy.get_untracked() {
                    return;
                }
                state.pair_input.set(uri.clone());
                trigger_pair_exchange(state.clone());
            } else {
                state.open_pin_pair_sheet(peer_for_sheet.clone());
            }
        })
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(
                    apply_type_role(text(peer.name), TypeRole::Body)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_primary()),
                )
                .child(
                    apply_touch_micro(mono(endpoint))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_muted()),
                ),
        )
        .child(
            ui_row()
                .flex_shrink_0()
                .items_center()
                .gap_1p5()
                .child(when(
                    move || is_usb,
                    move || ui_badge(tr("USB 直连", "USB Direct"), BadgeTone::Ok).flex_shrink_0(),
                ))
                .child(
                    apply_type_role(
                        text(move || {
                            SharedString::from(if has_pair_uri {
                                t(ui_lang(langs), "连接", "Connect")
                            } else {
                                t(ui_lang(langs), "配对", "Pair")
                            })
                        }),
                        TypeRole::Label,
                    )
                    .flex_shrink_0()
                    .text_color(accent_blue_text()),
                ),
        )
}

fn manual_pair_section(state: MobileAppState) -> impl IntoElement {
    let input_sig = state.pair_input;
    let busy_sig = state.sync_busy;
    let connect_state = state;
    let disabled = move || busy_sig.get() || input_sig.with(|s| s.trim().is_empty());

    let uri_row = ui_row()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .items_center()
        .gap_2()
        .pr_3()
        .child(
            view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                ui_cell_text_input(
                    move || input_sig.get(),
                    tr("配对 URI", "Pairing URI"),
                    "zniff://pair?v=1&hosts=192.168.1.10&port=8877&token=...",
                    move |next| input_sig.set(next.to_string()),
                )
                .style_with(|s| {
                    s.font_family(move || {
                        nsh_base::theme()
                            .font_mono
                            .clone()
                            .unwrap_or_else(|| "Menlo".into())
                    })
                }),
            ),
        )
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .disabled(disabled)
                .on_press(move || trigger_pair_exchange(connect_state.clone()))
                .child(
                    apply_type_role(text(tr("连接", "Connect")), TypeRole::Label)
                        .text_color(fg_on_accent()),
                ),
        );

    ui_group_section(
        ui_group_text(tr("手动配对", "Pair Manually")),
        None,
        ui_inset_group(vec![uri_row.into_element()]),
    )
}

fn paired_sections(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let paired = state.paired;
    let busy = state.sync_busy;
    let warnings = state.sync_warnings;

    let mode_check = state.clone();
    let mode_toggle = state.clone();
    let push_flows_state = state.clone();
    let pull_rules_state = state.clone();
    let push_rules_state = state.clone();
    let auto_push_check = state.clone();
    let auto_push_toggle = state.clone();
    let unpair_state = state;

    let paired_info = ui_group_section(
        ui_group_text(tr("已配对桌面", "Paired Desktop")),
        None,
        ui_inset_group(vec![
            ui_value_row(tr("桌面实例", "Desktop"), move || {
                paired.with(|opt| {
                    SharedString::from(
                        opt.as_ref()
                            .map_or(String::new(), |p| p.desktop_name.clone()),
                    )
                })
            })
            .into_element(),
            ui_value_row_mono(tr("控制地址", "Control URL"), move || {
                paired.with(|opt| {
                    SharedString::from(opt.as_ref().map_or(String::new(), |p| p.base_url.clone()))
                })
            })
            .into_element(),
            ui_value_row(tr("连接链路", "Link"), move || {
                let lang = ui_lang(langs);
                paired.with(|opt| match opt {
                    Some(p) => {
                        let base = if p.is_usb_direct() {
                            t(lang, "USB 直连", "USB Direct")
                        } else {
                            t(lang, "局域网 / Wi-Fi", "Wi-Fi / LAN")
                        };
                        if p.candidate_hosts.len() > 1 {
                            let extra = match lang {
                                Lang::Zh => format!("{} 个候选", p.candidate_hosts.len()),
                                Lang::En => format!("{} hosts", p.candidate_hosts.len()),
                            };
                            SharedString::from(format!("{base}（{extra}）"))
                        } else {
                            SharedString::from(base)
                        }
                    }
                    None => SharedString::default(),
                })
            })
            .into_element(),
            ui_switch_row_subtitle(
                tr("桌面桥接抓包", "Desktop Bridge"),
                tr(
                    "开启后通过已配对桌面代理转发并抓包",
                    "Forward device traffic through paired desktop proxy",
                ),
                false,
                move || mode_check.capture_mode.get() == MobileCaptureMode::DesktopBridge,
                move |on| {
                    let next = if on {
                        MobileCaptureMode::DesktopBridge
                    } else {
                        MobileCaptureMode::LocalMitm
                    };
                    mode_toggle.switch_capture_mode(next);
                },
            )
            .into_element(),
            ui_switch_row_subtitle(
                tr("自动同步本地流量", "Auto-Push Local Flows"),
                tr(
                    "本地抓包新增记录时自动增量同步到已配对桌面",
                    "Automatically stream new local flows to paired desktop",
                ),
                false,
                move || auto_push_check.auto_push_flows.get(),
                move |on| auto_push_toggle.set_auto_push_flows(on),
            )
            .into_element(),
        ]),
    );

    let is_busy_rc: Rc<dyn Fn() -> bool> = Rc::new(move || busy.get());
    let sync_group = ui_group_section(
        ui_group_text(tr("同步", "Sync")),
        None,
        ui_inset_group(vec![
            ui_action_row(
                tr("推送增量流", "Push Flows"),
                RowTone::Accent,
                None,
                RowTrailing::Busy(Rc::clone(&is_busy_rc)),
            )
            .on_press(move || trigger_push_flows(push_flows_state.clone()))
            .into_element(),
            ui_action_row(
                tr("拉取桌面规则", "Pull Rules"),
                RowTone::Accent,
                None,
                RowTrailing::Busy(Rc::clone(&is_busy_rc)),
            )
            .on_press(move || trigger_pull_rules(pull_rules_state.clone()))
            .into_element(),
            ui_action_row(
                tr("推送规则", "Push Rules"),
                RowTone::Accent,
                None,
                RowTrailing::Busy(is_busy_rc),
            )
            .on_press(move || trigger_push_rules(push_rules_state.clone()))
            .into_element(),
        ]),
    );

    let unpair_group = ui_group_section(
        None,
        None,
        ui_inset_group(vec![
            ui_action_row(
                tr("解除配对", "Unpair"),
                RowTone::Destructive,
                None,
                RowTrailing::None,
            )
            .on_press(move || {
                let st = unpair_state.clone();
                let lang = ui_lang(langs);
                confirm_destructive(
                    &unpair_state,
                    t(lang, "解除与桌面的配对？", "Unpair desktop?"),
                    t(
                        lang,
                        "配对令牌和桌面桥接通道将被断开，可随时重新扫码配对。",
                        "The bridge session and pairing token will be cleared.",
                    ),
                    t(lang, "解除配对", "Unpair"),
                    move || {
                        st.update_paired_desktop(None);
                        st.switch_capture_mode(MobileCaptureMode::LocalMitm);
                        st.pusher.borrow_mut().reset();
                    },
                );
            })
            .into_element(),
        ]),
    );

    let warnings_banner = when(
        move || warnings.with(|w| !w.is_empty()),
        move || {
            view()
                .w_full()
                .px_4()
                .py_3()
                .rounded(px(RADIUS_GROUP_TOUCH))
                .bg(status_warn_bg())
                .child(ui_col().w_full().gap_1().child(each(
                    move || warnings.get(),
                    |w| format!("{}:{}:{}", w.scope, w.line, w.raw),
                    move |item, _| {
                        let w = item.get_untracked();
                        apply_touch_micro(mono(format!("L{}: {} ({})", w.line, w.raw, w.reason)))
                            .text_color(fg_muted())
                    },
                )))
        },
    );

    ui_col()
        .w_full()
        .gap_6()
        .child(paired_info)
        .child(sync_group)
        .child(warnings_banner)
        .child(unpair_group)
}

pub(crate) fn trigger_pair_exchange(state: MobileAppState) {
    let raw = state.pair_input.get_untracked();
    let lang = state.lang();
    let uri = match PairingUri::parse_in(&raw, lang) {
        Ok(u) => u,
        Err(err) => {
            state.notify_raw(err, true);
            return;
        }
    };
    state.sync_busy.set(true);
    let device_name = format!("zniff-mobile ({})", std::env::consts::OS);
    let platform = std::env::consts::OS.to_string();
    spawn(async move {
        match exchange_pair_token(&uri, &device_name, &platform).await {
            Ok(paired) => {
                let is_usb = paired.is_usb_direct();
                let desktop_name = paired.desktop_name.clone();
                state.update_paired_desktop(Some(paired));
                state.sync_busy.set(false);
                if is_usb {
                    state.notify(
                        &format!("已通过 USB 直连配对 {desktop_name}"),
                        &format!("Paired via USB Direct with {desktop_name}"),
                        false,
                    );
                } else {
                    state.notify("桌面配对成功", "Paired with desktop", false);
                }
            }
            Err(err) => {
                state.sync_busy.set(false);
                let detail = localize_sync_error(&err, state.lang());
                state.notify(
                    &format!("配对失败：{detail}"),
                    &format!("Pair failed: {detail}"),
                    true,
                );
            }
        }
    });
}

fn collect_pending_sync_items(
    state: &MobileAppState,
    auto_only: bool,
    limit: Option<usize>,
) -> (Vec<(u64, u64)>, Vec<SyncFlowPushItem>, bool) {
    let store = state.store.borrow();
    let pusher = state.pusher.borrow();
    let cap = limit.unwrap_or(0);
    let mut revs = Vec::with_capacity(cap);
    let mut items = Vec::with_capacity(cap);
    let mut has_more = false;
    for (ring_id, flow, req_spilled, res_spilled) in store.iter_sync_flows() {
        if flow.is_marker() {
            continue;
        }
        let eligible = if auto_only {
            pusher.needs_auto_push(ring_id, flow.rev)
        } else {
            pusher.needs_push(ring_id, flow.rev)
        };
        if !eligible {
            continue;
        }
        if limit.is_some_and(|max| items.len() >= max) {
            has_more = true;
            break;
        }
        revs.push((ring_id, flow.rev));
        items.push(SyncFlowPushItem::from_flow_with_spilled(
            ring_id,
            flow,
            req_spilled,
            res_spilled,
            "Mobile",
        ));
    }
    (revs, items, has_more)
}

fn trigger_push_flows(state: MobileAppState) {
    let Some(paired) = state.paired.get_untracked() else {
        state.notify("请先配对桌面端", "Pair a desktop first", true);
        return;
    };
    let (sent_revs, items, _) = collect_pending_sync_items(&state, false, None);
    if items.is_empty() {
        state.notify("暂无新增流需要推送", "No new flows to push", false);
        return;
    }
    state.sync_busy.set(true);
    spawn(async move {
        let res = send_flow_batch_smart(&paired, &items).await;
        if res.is_ok() {
            state.pusher.borrow_mut().mark_sent_revs(&sent_revs);
        }
        state.sync_busy.set(false);
        match res {
            Ok((n, promoted)) => {
                if let Some(updated) = promoted {
                    state.update_paired_desktop(Some(updated));
                }
                let en = if n == 1 {
                    "Pushed 1 flow".to_string()
                } else {
                    format!("Pushed {n} flows")
                };
                state.notify(&format!("已推送 {n} 条流量"), &en, false);
            }
            Err(err) => state.notify_raw(localize_sync_error(&err, state.lang()), true),
        }
    });
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) fn spawn_auto_push_if_needed(state: &MobileAppState) {
    if !state.auto_push_flows.get_untracked() {
        return;
    }
    if state.sync_busy.get_untracked() || state.auto_push_in_flight.get() {
        state.schedule_auto_push(std::time::Duration::from_millis(1000));
        return;
    }
    let Some(paired) = state.paired.get_untracked() else {
        return;
    };
    if paired.desktop_id == "mac-preview" {
        return;
    }
    let (sent_revs, items, has_more) =
        collect_pending_sync_items(state, true, Some(SYNC_PUSH_CHUNK_SIZE));
    if items.is_empty() {
        return;
    }
    state.auto_push_in_flight.set(true);
    let st = state.clone();
    spawn(async move {
        let res = send_flow_batch_smart(&paired, &items).await;
        st.auto_push_in_flight.set(false);
        match res {
            Ok((_, promoted)) => {
                st.pusher.borrow_mut().mark_sent_revs(&sent_revs);
                if let Some(updated) = promoted {
                    st.update_paired_desktop(Some(updated));
                }
                let still_more = has_more || {
                    let store = st.store.borrow();
                    let pusher = st.pusher.borrow();
                    store.iter_sync_flows().any(|(ring_id, flow, _, _)| {
                        !flow.is_marker() && pusher.needs_auto_push(ring_id, flow.rev)
                    })
                };
                if still_more {
                    st.schedule_auto_push(std::time::Duration::from_millis(500));
                }
            }
            Err(_) => {
                st.schedule_auto_push(std::time::Duration::from_secs(5));
            }
        }
    });
}

fn trigger_pull_rules(state: MobileAppState) {
    let Some(paired) = state.paired.get_untracked() else {
        state.notify("请先配对桌面端", "Pair a desktop first", true);
        return;
    };
    state.sync_busy.set(true);
    spawn(async move {
        match pull_rules_smart(&paired).await {
            Ok((doc, promoted)) => {
                if let Some(updated) = promoted {
                    state.update_paired_desktop(Some(updated));
                }
                state.rules_text.set(doc.rules);
                if !doc.rule_groups.is_empty() {
                    state.rule_groups.set(doc.rule_groups);
                }
                state.sync_warnings.set(doc.skipped_rules);
                state.reload_rules_on_vpn();
                state.sync_busy.set(false);
                state.notify("已同步桌面规则", "Pulled desktop rules", false);
            }
            Err(err) => {
                state.sync_busy.set(false);
                state.notify_raw(localize_sync_error(&err, state.lang()), true);
            }
        }
    });
}

fn trigger_push_rules(state: MobileAppState) {
    let Some(paired) = state.paired.get_untracked() else {
        state.notify("请先配对桌面端", "Pair a desktop first", true);
        return;
    };
    let rules_text = state.rules_text.get_untracked();
    let groups = state.rule_groups.get_untracked();
    state.sync_busy.set(true);
    spawn(async move {
        match push_rules_smart(&paired, &rules_text, &groups).await {
            Ok((doc, promoted)) => {
                if let Some(updated) = promoted {
                    state.update_paired_desktop(Some(updated));
                }
                state.sync_warnings.set(doc.skipped_rules);
                state.sync_busy.set(false);
                state.notify("已推送规则到桌面", "Pushed rules to desktop", false);
            }
            Err(err) => {
                state.sync_busy.set(false);
                state.notify_raw(localize_sync_error(&err, state.lang()), true);
            }
        }
    });
}
