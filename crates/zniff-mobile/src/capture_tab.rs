//! Capture tab: streamlined toolbar, full-bleed 2-line flow list with pull-to-refresh,
//! filter & facets sheet, and state-aware empty states.

use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{FLOW_ROW_MIN_PT, TypeRole, apply_type_role, ui_col};
use zniff_ui::theme::{bg_plain, fg_muted, fg_primary};

use crate::ca_onboarding::ca_setup_banner_view;
use crate::capture_toolbar::capture_toolbar_view;
use crate::filter_sheet::filter_bottom_sheet;
use crate::flow_row::mobile_flow_row;
use crate::state::MobileAppState;
use crate::ui_helpers::{
    mobile_outline_button, mobile_primary_button, mobile_tab_bottom_clearance,
};

/// Main Capture workspace rendered both inside Phone Tab 1 and Tablet Master Sidebar.
pub fn capture_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(bg_plain())
        .flex_col()
        .child(capture_toolbar_view(state.clone(), langs))
        .child(ca_setup_banner_view(state.clone(), langs))
        .child(capture_flow_list(state.clone()))
        .child(filter_bottom_sheet(state))
}

fn capture_flow_list(state: MobileAppState) -> impl IntoElement {
    let flows_sig = state.flows;
    let total_sig = state.total_flows;
    let filter_sig = state.filter;
    let selected_sig = state.selected_flow_id;
    let capturing_sig = state.capturing;
    let refreshing = signal(false);

    let split_state = state.clone();
    let tablet_check_state = state.clone();
    let refresh_state = state.clone();
    let clear_filter_state = state.clone();
    let start_state = state.clone();
    let load_sample_state = state.clone();
    let menu_state = state.clone();
    let select_state = state;
    let langs = ui_langs();

    list(
        move || flows_sig.with(Vec::len),
        move |at| {
            let row_memo = computed(move || {
                let idx = at.index();
                flows_sig.with(|list| list.get(idx).cloned().unwrap_or_else(placeholder_row))
            });
            let is_last = move || flows_sig.with(|list| at.index() + 1 >= list.len());
            let tablet_state = tablet_check_state.clone();
            let st = select_state.clone();
            let menu_st = menu_state.clone();
            mobile_flow_row(
                row_memo,
                is_last,
                move || {
                    tablet_state.is_tablet_split()
                        && selected_sig.get() == Some(row_memo.with(|r| r.id))
                },
                move |flow_id| st.select_flow(flow_id, true),
                move |row_snap| menu_st.open_flow_actions_sheet(&row_snap),
            )
        },
    )
    .key_at(move |idx| flows_sig.with(|list| list.get(idx).map_or(idx as u64, |r| r.id)))
    .estimated_item_size(px(FLOW_ROW_MIN_PT))
    .content_padding_x(px(0.0))
    .content_padding_top(px(0.0))
    .content_padding_bottom(move || px(mobile_tab_bottom_clearance(split_state.is_tablet_split())))
    .row_gap(px(0.0))
    .refreshing(move || refreshing.get())
    .on_refresh(move |_: &()| {
        refreshing.set(true);
        refresh_state.poll_ring();
        set_timeout(Duration::from_millis(280), move || {
            refreshing.set(false);
        });
    })
    .empty(capture_empty_state(
        langs,
        total_sig,
        filter_sig,
        capturing_sig,
        start_state,
        load_sample_state,
        clear_filter_state,
    ))
    .flex_1()
    .min_h(px(0.0))
    .w_full()
}

fn capture_empty_state(
    langs: Signal<Option<Lang>>,
    total_sig: Signal<usize>,
    filter_sig: Signal<String>,
    capturing_sig: Signal<bool>,
    start_state: MobileAppState,
    load_sample_state: MobileAppState,
    clear_filter_state: MobileAppState,
) -> impl IntoElement {
    let has_filter_zero = move || total_sig.get() > 0 && !filter_sig.with(|f| f.trim().is_empty());

    ui_col()
        .w_full()
        .flex_1()
        .items_center()
        .justify_center()
        .p_6()
        .gap_3()
        .child(glyph_px(
            32.0,
            move || {
                if has_filter_zero() {
                    Glyph::Search
                } else {
                    Glyph::Globe
                }
            },
            || color(fg_muted()),
        ))
        .child(
            apply_type_role(
                text(
                    move || match (has_filter_zero(), capturing_sig.get(), ui_lang(langs)) {
                        (true, _, Lang::Zh) => SharedString::from("无匹配当前过滤条件的请求"),
                        (true, _, Lang::En) => SharedString::from("No flows match current filter"),
                        (false, true, Lang::Zh) => SharedString::from("等待请求…"),
                        (false, true, Lang::En) => SharedString::from("Waiting for traffic…"),
                        (false, false, Lang::Zh) => SharedString::from("暂无抓包记录"),
                        (false, false, Lang::En) => SharedString::from("No captured flows yet"),
                    },
                ),
                TypeRole::Heading,
            )
            .text_color(fg_primary()),
        )
        .child(
            apply_type_role(
                text(move || {
                    let f = filter_sig.get();
                    match (has_filter_zero(), capturing_sig.get(), ui_lang(langs)) {
                        (true, _, Lang::Zh) => SharedString::from(format!(
                            "当前过滤：{f}（共有 {} 条未显示）",
                            total_sig.get()
                        )),
                        (true, _, Lang::En) => SharedString::from(format!(
                            "Active filter: {f} ({} total flows captured)",
                            total_sig.get()
                        )),
                        (false, true, Lang::Zh) => {
                            SharedString::from("发出 HTTP(S) 请求后将实时显示在这里")
                        }
                        (false, true, Lang::En) => {
                            SharedString::from("New HTTP(S) traffic will appear here live")
                        }
                        (false, false, Lang::Zh) => {
                            SharedString::from("点击「开始抓包」启动本地 VPN 并捕获流量")
                        }
                        (false, false, Lang::En) => SharedString::from(
                            "Tap Start to capture HTTP(S) traffic on this device",
                        ),
                    }
                }),
                TypeRole::Caption,
            )
            .text_color(fg_muted()),
        )
        .child(when(has_filter_zero, move || {
            let st = clear_filter_state.clone();
            mobile_outline_button(tr("清除过滤", "Clear Filter"), move || {
                st.clear_filter_and_close_sheet();
            })
        }))
        .child(when(
            move || !has_filter_zero() && !capturing_sig.get(),
            move || {
                let st = start_state.clone();
                mobile_primary_button(tr("开始抓包", "Start"), move || {
                    st.toggle_vpn_capture();
                })
            },
        ))
        .child(when(
            move || !has_filter_zero() && !capturing_sig.get(),
            move || {
                let st = load_sample_state.clone();
                mobile_outline_button(tr("载入示例会话", "Load Sample Session"), move || {
                    st.load_sample_session();
                })
                .test_id("capture-load-sample")
            },
        ))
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
        started_hms: "00:00:00".to_string(),
        is_marker: false,
        marker_label: String::new(),
    }
}
