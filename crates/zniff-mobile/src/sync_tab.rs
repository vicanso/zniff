//! Sync tab: desktop pairing via `zniff://pair?...`, QR scan / mDNS discovery,
//! Desktop Bridge capture mode switching, incremental flow push, rule sync, and Allow-Hosts summary.

use nsh_core::prelude::*;
use zniff_core::allow_hosts;
use zniff_core::i18n::Lang;
use zniff_ui::allow_denied_summary::allow_denied_summary_view;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, ControlSize, ui_banner, ui_button, ui_col, ui_group_label, ui_row,
    ui_row_between, ui_switch_row, ui_text_input, ui_tone_badge,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::{accent_blue_text, fg_muted, fg_primary};

use crate::host_bridge::{HostCommand, MobileCaptureMode};
use crate::state::MobileAppState;
use crate::sync_client::{
    PairingUri, exchange_pair_token, localize_sync_error, pull_rules, push_rules, send_flow_batch,
};
use crate::ui_helpers::{
    mobile_kv_row, mobile_outline_button, mobile_primary_button, mobile_section_card,
    mobile_tab_scroll_body,
};

pub fn sync_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let split_state = state.clone();
    let allow_reset_state = state.clone();
    let allow_add_state = state.clone();

    mobile_tab_scroll_body(
        move || split_state.is_tablet_split(),
        ui_col()
            .w_full()
            .gap_3()
            .child(pairing_status_card(state.clone(), langs))
            .child(pair_connect_card(state.clone()))
            .child(mdns_peers_card(state.clone()))
            .child(sync_actions_card(state.clone()))
            .child(allow_denied_summary_view(
                state.denied_summary,
                state.allow_hosts_locked,
                move || {
                    allow_reset_state
                        .denied_summary
                        .set(allow_hosts::AllowDeniedSummary::default());
                },
                move |host| {
                    allow_add_state.allow_hosts_text.update(|prev| {
                        *prev = allow_hosts::append_allow_host(prev, &host);
                    });
                    allow_add_state.notify("已加入 Allow Hosts", "Added to Allow Hosts", false);
                },
            )),
    )
}

fn pairing_status_card(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let paired = state.paired;
    let mode_state = state.clone();
    let unpair_state = state;

    mobile_section_card()
        .child(
            ui_row_between()
                .w_full()
                .child(section_title(tr("桌面协同状态", "Desktop Collaboration")))
                .child(ui_tone_badge(
                    move || {
                        let lang = ui_lang(langs);
                        paired.with(|opt| match (opt, lang) {
                            (Some(_), Lang::Zh) => SharedString::from("已配对"),
                            (Some(_), Lang::En) => SharedString::from("Paired"),
                            (None, Lang::Zh) => SharedString::from("未配对"),
                            (None, Lang::En) => SharedString::from("Unpaired"),
                        })
                    },
                    move || {
                        if paired.with(Option::is_some) {
                            BadgeTone::Ok
                        } else {
                            BadgeTone::Neutral
                        }
                    },
                )),
        )
        .child(
            when(
                move || paired.with(Option::is_some),
                move || {
                    let mode_check = mode_state.clone();
                    let mode_toggle = mode_state.clone();
                    let unpair = unpair_state.clone();
                    ui_col()
                        .w_full()
                        .gap_2()
                        .child(mobile_kv_row(tr("桌面实例", "Desktop"), move || {
                            paired.with(|opt| {
                                SharedString::from(
                                    opt.as_ref()
                                        .map_or(String::new(), |p| p.desktop_name.clone()),
                                )
                            })
                        }))
                        .child(mobile_kv_row(
                            tr("控制地址", "Control URL"),
                            move || {
                                paired.with(|opt| {
                                    SharedString::from(
                                        opt.as_ref().map_or(String::new(), |p| p.base_url.clone()),
                                    )
                                })
                            },
                        ))
                        .child(ui_switch_row(
                            tr(
                                "VPN 桌面桥接模式（经桌面 proxy 抓包）",
                                "VPN Desktop Bridge Mode (forward via desktop)",
                            ),
                            move || {
                                mode_check.capture_mode.get() == MobileCaptureMode::DesktopBridge
                            },
                            move |on| {
                                let next = if on {
                                    MobileCaptureMode::DesktopBridge
                                } else {
                                    MobileCaptureMode::LocalMitm
                                };
                                mode_toggle.switch_capture_mode(next);
                            },
                        ))
                        .child(mobile_outline_button(
                            tr("解除配对", "Unpair"),
                            move || {
                                unpair.paired.set(None);
                                unpair.switch_capture_mode(MobileCaptureMode::LocalMitm);
                                unpair.pusher.borrow_mut().reset();
                            },
                        ))
                },
            )
            .otherwise(move || {
                text(tr(
                    "在桌面端 zniff 打开「连接手机」扫描二维码，或点击下方「局域网发现」快速配对。",
                    "Scan the pairing QR code in zniff Desktop → Connect, or tap Discover LAN below.",
                ))
                .text_size(move || scaled_px(12.0))
                .text_color(fg_muted())
            }),
        )
}

fn pair_connect_card(state: MobileAppState) -> impl IntoElement {
    let pair_btn_state = state.clone();
    let scan_state = state.clone();
    let discover_state = state.clone();

    mobile_section_card()
        .child(section_title(tr("配对桌面 zniff", "Pair With Desktop")))
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr(
                    "配对链接（zniff://pair）",
                    "Pairing URI (zniff://pair)",
                )))
                .child(ui_text_input(
                    move || state.pair_input.get(),
                    tr("配对 URI", "Pairing URI"),
                    "zniff://pair?v=1&hosts=192.168.1.10&port=8877&token=...",
                    move |next| state.pair_input.set(next.to_string()),
                )),
        )
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .child(
                    mobile_primary_button(tr("连接配对", "Pair Now"), move || {
                        trigger_pair_exchange(pair_btn_state.clone());
                    })
                    .flex_1(),
                )
                .child(
                    mobile_outline_button(tr("扫码配对", "Scan QR"), move || {
                        scan_state.host.post(HostCommand::SyncScanQr);
                    })
                    .flex_1(),
                )
                .child(
                    mobile_outline_button(tr("局域网发现", "Discover LAN"), move || {
                        discover_state.request_mdns_discovery()
                    })
                    .flex_1(),
                ),
        )
}

fn trigger_pair_exchange(state: MobileAppState) {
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
                state.paired.set(Some(paired));
                state.sync_busy.set(false);
                state.notify("桌面配对成功", "Paired with desktop", false);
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

fn mdns_peers_card(state: MobileAppState) -> impl IntoElement {
    let peers = state.discovered_peers;
    when(
        move || peers.with(|p| !p.is_empty()),
        move || {
            let outer_state = state.clone();
            mobile_section_card()
                .child(section_title(tr("发现的桌面设备", "Discovered Desktops")))
                .child(each(
                    move || peers.get(),
                    |p| p.id.clone(),
                    move |item, _| {
                        let peer = item.get_untracked();
                        let st = outer_state.clone();
                        let label = format!("{} ({}:{})", peer.name, peer.host, peer.port);
                        ui_button(ButtonVariant::Outline, ControlSize::Xs)
                            .w_full()
                            .justify_between()
                            .on_press(move || {
                                if let Some(uri) = &peer.pair_uri {
                                    st.pair_input.set(uri.clone());
                                } else {
                                    st.pair_input.set(format!(
                                        "zniff://pair?v=1&hosts={}&port={}&id={}&name={}",
                                        peer.host, peer.port, peer.id, peer.name
                                    ));
                                }
                            })
                            .child(
                                text(label)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .number_of_lines(1)
                                    .text_size(move || scaled_px(12.5))
                                    .text_color(fg_primary()),
                            )
                            .child(
                                text(tr("填入", "Use"))
                                    .flex_shrink_0()
                                    .text_size(move || scaled_px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(accent_blue_text()),
                            )
                    },
                ))
        },
    )
}

fn sync_actions_card(state: MobileAppState) -> impl IntoElement {
    let push_flows_state = state.clone();
    let pull_rules_state = state.clone();
    let push_rules_state = state.clone();
    let paired = state.paired;
    let busy = state.sync_busy;
    let warnings = state.sync_warnings;
    let disabled = move || paired.with(Option::is_none) || busy.get();

    mobile_section_card()
        .child(section_title(tr(
            "数据与规则双向同步",
            "Flows & Rules Sync",
        )))
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .child(
                    mobile_outline_button(tr("推送增量流", "Push Flows"), move || {
                        trigger_push_flows(push_flows_state.clone());
                    })
                    .flex_1()
                    .disabled(disabled),
                )
                .child(
                    mobile_outline_button(tr("拉取桌面规则", "Pull Rules"), move || {
                        trigger_pull_rules(pull_rules_state.clone());
                    })
                    .flex_1()
                    .disabled(disabled),
                )
                .child(
                    mobile_outline_button(tr("推送规则", "Push Rules"), move || {
                        trigger_push_rules(push_rules_state.clone());
                    })
                    .flex_1()
                    .disabled(disabled),
                ),
        )
        .child(when(
            move || paired.with(Option::is_none),
            move || {
                text(tr(
                    "配对桌面端后可双向同步流量与规则",
                    "Pair with zniff Desktop to sync flows and rules.",
                ))
                .text_size(move || scaled_px(11.5))
                .text_color(fg_muted())
            },
        ))
        .child(when(
            move || warnings.with(|w| !w.is_empty()),
            move || {
                ui_banner(
                    BadgeTone::Warn,
                    ui_col().w_full().gap_1().child(each(
                        move || warnings.get(),
                        |w| format!("{}:{}:{}", w.scope, w.line, w.raw),
                        move |item, _| {
                            let w = item.get_untracked();
                            mono(format!("L{}: {} ({})", w.line, w.raw, w.reason))
                                .text_size(move || scaled_px(11.5))
                                .text_color(fg_muted())
                        },
                    )),
                )
            },
        ))
}

fn trigger_push_flows(state: MobileAppState) {
    let Some(paired) = state.paired.get_untracked() else {
        state.notify("请先配对桌面端", "Pair a desktop first", true);
        return;
    };
    let flows = state.store.borrow().all_flows();
    let pending = state.pusher.borrow().pending_batch(&flows, "Mobile");
    if pending.is_empty() {
        state.notify("暂无新增流需要推送", "No new flows to push", false);
        return;
    }
    let items: Vec<_> = pending.iter().map(|(_, _, item)| item.clone()).collect();
    state.sync_busy.set(true);
    spawn(async move {
        let res = send_flow_batch(&paired, &items).await;
        if res.is_ok() {
            state.pusher.borrow_mut().mark_sent(&pending);
        }
        state.sync_busy.set(false);
        match res {
            Ok(n) => {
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

fn trigger_pull_rules(state: MobileAppState) {
    let Some(paired) = state.paired.get_untracked() else {
        state.notify("请先配对桌面端", "Pair a desktop first", true);
        return;
    };
    state.sync_busy.set(true);
    spawn(async move {
        match pull_rules(&paired).await {
            Ok(doc) => {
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
        match push_rules(&paired, &rules_text, &groups).await {
            Ok(doc) => {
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
