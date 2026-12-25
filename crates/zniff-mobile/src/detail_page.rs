//! Flow detail inspector: dynamic segmented bar (Overview/Headers/Body + Messages/LLM when applicable),
//! grouped detail sub-panels, single full-width Replay CTA bar, and Replay bottom sheet.
//!
//! ## Motion Inventory
//! - Detail section segmented tabs: critically damped sliding indicator (`ui_sliding_indicator`)
//!   with semibold/medium font weight and color emphasis transitions.
//! - Primary Edit & Resend CTA: `MOTION_PRESS_MS` ease-out press feedback.

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_langs};
use zniff_ui::kit::{
    SegmentedTone, TypeRole, UI_WEIGHT_MEDIUM, apply_type_role, ui_col, ui_scroll_edge_fade,
    ui_segmented_tabs_track, ui_sliding_indicator, ui_tracked_tab,
};
use zniff_ui::theme::{bg_grouped, fg_muted, fg_primary};

use crate::detail_panels::{body_panel, headers_panel, llm_panel, messages_panel, overview_panel};
use crate::replay_modal::replay_modal_overlay;
use crate::state::{DetailSection, MobileAppState};
use crate::ui_helpers::{mobile_cta_button, mobile_page_scroll_body};

/// Main detail inspector view rendered inside Phone `nav_page()` or Tablet right column.
pub fn detail_inspector_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let flow_sig = state.detail_flow;

    when(
        move || flow_sig.with(Option::is_some),
        move || {
            let st = state.clone();
            ui_col()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bg(bg_grouped())
                .child(detail_section_tabs(st.clone(), langs))
                .child(
                    view()
                        .relative()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(detail_body_scroll(st.clone(), langs))
                        .child(ui_scroll_edge_fade(
                            false,
                            bg_grouped(),
                            AdaptiveColor::TRANSPARENT,
                            12.0,
                        )),
                )
                .child(detail_bottom_actions(st.clone()))
                .child(replay_modal_overlay(st))
        },
    )
    .otherwise(move || {
        view()
            .flex_1()
            .w_full()
            .bg(bg_grouped())
            .items_center()
            .justify_center()
            .p_6()
            .child(
                apply_type_role(
                    text(tr(
                        "从左侧列表选择一条请求查看详情",
                        "Select a captured flow to inspect",
                    )),
                    TypeRole::Body,
                )
                .text_color(fg_muted()),
            )
    })
}

fn detail_section_tabs(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let section = state.detail_section;
    let flow_sig = state.detail_flow;
    let llm_sig = state.detail_derived.llm_summary;
    let r_over = element_ref();
    let r_hdr = element_ref();
    let r_body = element_ref();
    let r_msg = element_ref();
    let r_llm = element_ref();

    let has_messages =
        move || flow_sig.with(|opt| opt.as_ref().is_some_and(|snap| !snap.0.messages.is_empty()));
    let has_llm = move || llm_sig.with(Option::is_some);

    let target_ref = move || match section.get() {
        DetailSection::Overview => Some(r_over),
        DetailSection::Headers => Some(r_hdr),
        DetailSection::Body => Some(r_body),
        DetailSection::Messages => has_messages().then_some(r_msg),
        DetailSection::Llm => has_llm().then_some(r_llm),
    };

    let tab_state = state;
    let mk_tab = move |sec: DetailSection, r: ElementRef, zh: &'static str, en: &'static str| {
        let click_state = tab_state.clone();
        ui_tracked_tab(
            r,
            move || section.get() == sec,
            move || click_state.set_detail_section(sec),
            apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                .text_size(move || scaled_px(13.5))
                .style_with(move |s| {
                    s.font_weight(if section.get() == sec {
                        FontWeight::SEMIBOLD
                    } else {
                        UI_WEIGHT_MEDIUM
                    })
                })
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(move || {
                    let _ = langs.get();
                    if section.get() == sec {
                        fg_primary()
                    } else {
                        fg_muted()
                    }
                }),
        )
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    let mk_msg = mk_tab.clone();
    let mk_llm = mk_tab.clone();
    view().w_full().bg(bg_grouped()).px_4().py_2().child(
        ui_segmented_tabs_track(tr_opt("详情视图切换", "Detail Sections"))
            .w_full()
            .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
            .child(mk_tab(DetailSection::Overview, r_over, "概览", "Overview"))
            .child(mk_tab(DetailSection::Headers, r_hdr, "头部", "Headers"))
            .child(mk_tab(DetailSection::Body, r_body, "正文", "Body"))
            .child(when(has_messages, move || {
                mk_msg(DetailSection::Messages, r_msg, "消息", "Messages")
            }))
            .child(when(has_llm, move || {
                mk_llm(DetailSection::Llm, r_llm, "LLM", "LLM")
            })),
    )
}

fn detail_body_scroll(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let section = state.detail_section;
    mobile_page_scroll_body(dynamic(move || match section.get() {
        DetailSection::Overview => overview_panel(state.clone(), langs).into_element(),
        DetailSection::Headers => headers_panel(state.clone(), langs).into_element(),
        DetailSection::Body => body_panel(state.clone(), langs).into_element(),
        DetailSection::Messages => messages_panel(state.clone()).into_element(),
        DetailSection::Llm => llm_panel(state.clone()).into_element(),
    }))
}

fn detail_bottom_actions(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let can_replay = move || {
        flow_sig.with(|opt| {
            opt.as_ref().is_some_and(|snap| {
                !snap.0.is_marker()
                    && !snap.0.is_tunnel_passthrough()
                    && !snap.0.is_non_http_tunnel()
            })
        })
    };

    when(can_replay, move || {
        let st = state.clone();
        let insets = safe_area();

        view()
            .w_full()
            .bg(bg_grouped())
            .px_4()
            .pt_2()
            .pb(px(insets.bottom.0.max(12.0)))
            .child(mobile_cta_button(
                tr("编辑并重放", "Edit & Resend"),
                move || {
                    if let Some(id) = flow_sig.with_untracked(|o| o.as_ref().map(|snap| snap.0.id))
                    {
                        st.open_replay_for_flow(id);
                    }
                },
            ))
    })
}
