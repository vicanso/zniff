//! Capture tab: live VPN capture bar, compact 2-row flow list (`list()`),
//! filter/facets bottom [`nsh_base::sheet`], and HAR export / session reset actions.

use nsh_base::{SheetDetent, SheetEvent, sheet, toggle_group};
use nsh_core::EllipsizeMode;
use nsh_core::geometry::Axis;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::filter_autocomplete::{filter_assist_input, filter_syntax_error_inline};
use zniff_ui::filter_tokens::{
    QUICK_FILTER_PRESETS, filter_chip, host_facet_active, toggle_host_facet,
};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, ControlSize, ui_button, ui_col, ui_confirm_danger_button,
    ui_group_label, ui_icon_button, ui_modal_close_button, ui_row, ui_row_between, ui_tone_badge,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::{
    accent_blue, accent_blue_soft, accent_blue_text, backdrop_scrim, bg_card, bg_chrome,
    bg_control, border_control, border_divider, border_strong, border_subtle, danger_button_bg,
    fg_muted, fg_on_accent, fg_primary, fg_secondary, status_ok_bg, status_ok_fg,
};

use crate::host_bridge::MobileCaptureMode;
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::{
    mobile_flow_row_card, mobile_outline_button, mobile_primary_button, mobile_section_card,
    mobile_tab_bottom_clearance,
};

/// Main Capture workspace rendered both inside Phone Tab 1 and Tablet Master Sidebar.
pub fn capture_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(capture_header_bar(state.clone(), langs))
        .child(capture_flow_list(state.clone()))
        .child(filter_bottom_sheet(state))
}

fn capture_header_bar(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    view()
        .w_full()
        .p_3()
        .gap_2()
        .flex_col()
        .bg(bg_chrome())
        .border_b_1()
        .border_color(border_strong())
        .child(capture_top_status_row(state.clone(), langs))
        .child(capture_filter_actions_row(state, langs))
}

fn capture_top_status_row(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let toggle_state = state.clone();
    let count = computed(move || state.flows.with(Vec::len));
    let total_sig = state.total_flows;
    let filter_sig = state.filter;
    let capturing = state.capturing;
    let mode = state.capture_mode;

    ui_row_between()
        .w_full()
        .gap_2()
        .child(
            ui_row()
                .gap_2()
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Xs)
                        .style_with(|s| s.px_3p5())
                        .bg(move || {
                            if capturing.get() {
                                danger_button_bg()
                            } else {
                                accent_blue()
                            }
                        })
                        .on_press(move || toggle_state.toggle_vpn_capture())
                        .child(
                            text(move || match (capturing.get(), ui_lang(langs)) {
                                (true, Lang::Zh) => SharedString::from("停止抓包"),
                                (true, Lang::En) => SharedString::from("Stop VPN"),
                                (false, Lang::Zh) => SharedString::from("开始抓包"),
                                (false, Lang::En) => SharedString::from("Start VPN"),
                            })
                            .text_size(move || scaled_px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg_on_accent()),
                        ),
                )
                .child(ui_tone_badge(
                    move || match (mode.get(), ui_lang(langs)) {
                        (MobileCaptureMode::LocalMitm, Lang::Zh) => SharedString::from("本机抓包"),
                        (MobileCaptureMode::LocalMitm, Lang::En) => {
                            SharedString::from("Local MITM")
                        }
                        (MobileCaptureMode::DesktopBridge, Lang::Zh) => {
                            SharedString::from("桌面桥接")
                        }
                        (MobileCaptureMode::DesktopBridge, Lang::En) => {
                            SharedString::from("Bridge")
                        }
                    },
                    move || {
                        if mode.get() == MobileCaptureMode::DesktopBridge {
                            BadgeTone::Accent
                        } else {
                            BadgeTone::Neutral
                        }
                    },
                )),
        )
        .child(
            mono(move || {
                let matched = count.get();
                let total = total_sig.get();
                let filtered = !filter_sig.with(|f| f.trim().is_empty());
                let lang = ui_lang(langs);
                if filtered {
                    let m_str = present::format_thousands(matched as u64);
                    let t_str = present::format_thousands(total as u64);
                    match lang {
                        Lang::Zh => SharedString::from(format!("{m_str} / {t_str} 条流量")),
                        Lang::En => SharedString::from(format!("{m_str} / {t_str} flows")),
                    }
                } else {
                    let n = present::format_thousands(matched as u64);
                    match lang {
                        Lang::Zh => SharedString::from(format!("{n} 条流量")),
                        Lang::En => SharedString::from(if matched == 1 {
                            "1 flow".to_string()
                        } else {
                            format!("{n} flows")
                        }),
                    }
                }
            })
            .tabular_nums()
            .text_size(move || scaled_px(11.5))
            .text_color(fg_muted()),
        )
}

fn capture_filter_actions_row(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let filter_state = state.clone();
    let clear_filter_state = state.clone();
    let poll_state = state.clone();
    let clear_state = state;
    let filter_sig = filter_state.filter;
    let armed = clear_state.clear_confirm_armed;

    ui_row()
        .w_full()
        .gap_2()
        .child(capture_filter_trigger_btn(filter_state, filter_sig, langs))
        .child(when(
            move || !filter_sig.with(|f| f.trim().is_empty()),
            move || {
                let st = clear_filter_state.clone();
                ui_icon_button(ButtonVariant::Outline, ControlSize::Xs)
                    .accessibility_label(tr_opt("清除过滤", "Clear filter"))
                    .on_press(move || st.clear_filter_and_close_sheet())
                    .child(glyph_px(12.0, || Glyph::Close, || color(fg_secondary())))
            },
        ))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .on_press(move || poll_state.poll_ring())
                .child(
                    text(tr("刷新", "Poll"))
                        .text_size(move || scaled_px(12.5))
                        .text_color(fg_secondary()),
                ),
        )
        .child(capture_clear_btn(clear_state, armed))
}

fn capture_filter_trigger_btn(
    filter_state: MobileAppState,
    filter_sig: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_button(ButtonVariant::Outline, ControlSize::Xs)
        .flex_1()
        .min_w(px(0.0))
        .justify_start()
        .border_1()
        .border_color(move || {
            if filter_sig.with(|f| f.trim().is_empty()) {
                border_control()
            } else {
                accent_blue()
            }
        })
        .bg(move || {
            if filter_sig.with(|f| f.trim().is_empty()) {
                bg_control()
            } else {
                accent_blue_soft()
            }
        })
        .on_press(move || filter_state.open_filter_sheet())
        .child(glyph_px(
            13.0,
            || Glyph::Search,
            move || {
                color(if filter_sig.with(|f| f.trim().is_empty()) {
                    fg_muted()
                } else {
                    accent_blue_text()
                })
            },
        ))
        .child(
            text(move || {
                let f = filter_sig.get();
                if f.trim().is_empty() {
                    match ui_lang(langs) {
                        Lang::Zh => SharedString::from("过滤请求…（host: / status: / body:）"),
                        Lang::En => SharedString::from("Filter flows… (host: / status: / body:)"),
                    }
                } else {
                    match ui_lang(langs) {
                        Lang::Zh => SharedString::from(format!("过滤：{f}")),
                        Lang::En => SharedString::from(format!("Filter: {f}")),
                    }
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(move || scaled_px(12.5))
            .text_color(move || {
                if filter_sig.with(|f| f.trim().is_empty()) {
                    fg_muted()
                } else {
                    accent_blue_text()
                }
            }),
        )
}

fn capture_clear_btn(clear_state: MobileAppState, armed: Signal<bool>) -> impl IntoElement {
    ui_confirm_danger_button(
        ControlSize::Xs,
        move || armed.get(),
        tr("清空", "Clear"),
        tr("确认清空", "Confirm"),
        move || clear_state.trigger_clear_session(),
    )
}

fn capture_flow_list(state: MobileAppState) -> impl IntoElement {
    let flows_sig = state.flows;
    let total_sig = state.total_flows;
    let filter_sig = state.filter;
    let selected_sig = state.selected_flow_id;
    let split_state = state.clone();
    let clear_filter_state = state.clone();
    let select_state = state;
    let langs = ui_langs();

    list(
        move || flows_sig.with(Vec::len),
        move |at| {
            let row_memo = computed(move || {
                flows_sig.with(|list| {
                    list.get(at.index())
                        .cloned()
                        .unwrap_or_else(placeholder_row)
                })
            });
            let st = select_state.clone();
            mobile_flow_row_card(
                row_memo,
                move || selected_sig.get() == Some(row_memo.with(|r| r.id)),
                move |flow_id| st.select_flow(flow_id, true),
            )
        },
    )
    .key_at(move |idx| flows_sig.with(|list| list.get(idx).map_or(idx as u64, |r| r.id)))
    .estimated_item_size(px(74.0))
    .content_padding_x(px(12.0))
    .content_padding_top(px(12.0))
    .content_padding_bottom(move || px(mobile_tab_bottom_clearance(split_state.is_tablet_split())))
    .row_gap(px(8.0))
    .empty(
        view()
            .w_full()
            .p_6()
            .items_center()
            .justify_center()
            .gap_2p5()
            .child(
                text(move || {
                    let has_filter_zero =
                        total_sig.get() > 0 && !filter_sig.with(|f| f.trim().is_empty());
                    match (has_filter_zero, ui_lang(langs)) {
                        (true, Lang::Zh) => SharedString::from("无匹配当前过滤条件的请求"),
                        (true, Lang::En) => SharedString::from("No flows match current filter"),
                        (false, Lang::Zh) => SharedString::from("暂无抓包记录"),
                        (false, Lang::En) => SharedString::from("No captured flows yet"),
                    }
                })
                .text_size(move || scaled_px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg_primary()),
            )
            .child(
                text(move || {
                    let f = filter_sig.get();
                    let has_filter_zero = total_sig.get() > 0 && !f.trim().is_empty();
                    match (has_filter_zero, ui_lang(langs)) {
                        (true, Lang::Zh) => SharedString::from(format!(
                            "当前过滤：{f}（共有 {} 条未显示）",
                            total_sig.get()
                        )),
                        (true, Lang::En) => SharedString::from(format!(
                            "Active filter: {f} ({} total flows captured)",
                            total_sig.get()
                        )),
                        (false, Lang::Zh) => {
                            SharedString::from("点击「开始抓包」启动本地 VPN 并捕获流量")
                        }
                        (false, Lang::En) => SharedString::from(
                            "Tap Start VPN to begin capturing HTTP(S) traffic on this device",
                        ),
                    }
                })
                .text_size(move || scaled_px(12.5))
                .text_color(fg_muted()),
            )
            .child(when(
                move || total_sig.get() > 0 && !filter_sig.with(|f| f.trim().is_empty()),
                move || {
                    let st = clear_filter_state.clone();
                    mobile_outline_button(tr("清除过滤条件", "Clear Filter"), move || {
                        st.clear_filter_and_close_sheet();
                    })
                },
            )),
    )
    .flex_1()
    .min_h(px(0.0))
    .w_full()
}

fn filter_bottom_sheet(state: MobileAppState) -> impl IntoElement {
    let open = state.filter_sheet_open;
    let draft = state.filter_draft;
    let facets_sig = state.facets;
    let apply_state = state.clone();
    let clear_state = state.clone();
    let export_state = state.clone();
    let toast_state = state;

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Medium, SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("过滤表达式与快捷条件", "Filter & Facets"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(zniff_ui::kit::RADIUS_LG))
                .border_t_1()
                .border_color(border_strong())
                .bg(bg_card())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整过滤面板高度", "Resize filter sheet"))
        .grabber_style(|s| s.w_full().pt_2p5().pb_1().items_center().justify_center())
        .grabber_content(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded_full()
                .bg(border_divider()),
        )
        .close_on_swipe(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .footer(
            ui_row_between()
                .w_full()
                .px_4()
                .py_3()
                .gap_2()
                .bg(bg_chrome())
                .border_t_1()
                .border_color(border_subtle())
                .child(mobile_outline_button(tr("重置", "Reset"), move || {
                    clear_state.clear_filter_and_close_sheet();
                }))
                .child(
                    ui_row()
                        .gap_2()
                        .child(mobile_outline_button(
                            tr("导出 HAR", "Export HAR"),
                            move || export_state.export_har_via_host(),
                        ))
                        .child(mobile_primary_button(
                            tr("应用过滤", "Apply"),
                            move || {
                                apply_state.apply_filter_draft();
                            },
                        )),
                ),
        )
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 * 0.74).max(220.0)))
                .px_4()
                .pt_2()
                .pb_4()
                .child(
                    ui_col()
                        .w_full()
                        .gap_3()
                        .child(
                            ui_row_between()
                                .w_full()
                                .child(section_title(tr("过滤表达式与快捷条件", "Filter & Facets")))
                                .child(ui_modal_close_button(move || open.set(false))),
                        )
                        .child(
                            ui_col()
                                .w_full()
                                .gap_1()
                                .child(ui_group_label(tr("过滤表达式", "Filter Expression")))
                                .child(filter_assist_input(
                                    draft,
                                    tr(
                                        "输入过滤语法，如 host:api.vicanso.dev status:5xx",
                                        "Filter syntax, e.g. host:api.vicanso.dev status:5xx",
                                    ),
                                    46.0,
                                    36.0,
                                    element_ref(),
                                )),
                        )
                        .child(filter_syntax_error_inline(draft))
                        .child(quick_filter_chips_row(draft))
                        .child(top_host_facets_section(draft, facets_sig)),
                ),
        )
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn quick_filter_chips_row(draft: Signal<String>) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_1p5()
        .child(
            text(tr("常用快捷过滤", "Quick Presets"))
                .text_size(move || scaled_px(12.0))
                .text_color(fg_muted()),
        )
        .child(
            toggle_group()
                .axis(Some(Axis::Horizontal))
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .children(
                    QUICK_FILTER_PRESETS
                        .iter()
                        .copied()
                        .map(move |p| filter_chip(draft, p.zh, p.en, p.token, p.aliases)),
                ),
        )
}

fn top_host_facets_section(
    draft: Signal<String>,
    facets: Signal<zniff_core::session::SessionFacets>,
) -> impl IntoElement {
    when(
        move || facets.with(|f| !f.domains.is_empty()),
        move || {
            mobile_section_card()
                .child(
                    text(tr("按域名过滤", "Hosts"))
                        .text_size(move || scaled_px(12.0))
                        .text_color(fg_muted()),
                )
                .child(ui_row().flex_wrap().gap_1p5().child(each(
                    move || facets.with(|f| f.domains.iter().take(12).cloned().collect::<Vec<_>>()),
                    |entry| entry.token.clone(),
                    move |item, _| {
                        let entry = item.get_untracked();
                        let host = entry.label.clone();
                        let host_bg = host.clone();
                        let host_fg = host;
                        let label = format!("{} ({})", entry.label, entry.count);
                        let toggle_host = entry.label;
                        ui_button(ButtonVariant::Outline, ControlSize::Xs)
                            .bg(move || {
                                if draft.with(|f| host_facet_active(f, &host_bg)) {
                                    status_ok_bg()
                                } else {
                                    bg_control()
                                }
                            })
                            .on_press(move || {
                                draft.update(|f| {
                                    *f = toggle_host_facet(f, &toggle_host);
                                });
                            })
                            .child(text(label).text_size(move || scaled_px(12.0)).text_color(
                                move || {
                                    if draft.with(|f| host_facet_active(f, &host_fg)) {
                                        status_ok_fg()
                                    } else {
                                        fg_primary()
                                    }
                                },
                            ))
                    },
                )))
        },
    )
}

fn placeholder_row() -> crate::session_store::MobileFlowRow {
    crate::session_store::MobileFlowRow {
        id: 0,
        protocol: zniff_core::session::Protocol::Http11,
        method: "GET".to_string(),
        status: None,
        error: None,
        host: String::new(),
        path: String::new(),
        url: String::new(),
        elapsed_ms: None,
        total_bytes: 0,
        pinned: false,
        rule_hit: String::new(),
        client_label: String::new(),
        is_tunnel: false,
        has_llm: false,
    }
}
