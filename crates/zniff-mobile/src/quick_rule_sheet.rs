//! Visual 1-tap "Create Rule for This Flow" modal bottom sheet (`nsh_base::sheet`).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Target scope / Rule kind / Sub-mode toggles: critically damped sliding indicator
//!   (`ui_sliding_indicator`) with semibold/medium font weight transitions; instant under `reduce_motion()`.
//! - Preset chips & top bar actions: `MOTION_PRESS_MS` ease-out highlight without layout jump.

use std::rc::Rc;

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, SegmentedTone, TOUCH_ROW_MIN_PT, TypeRole, UI_WEIGHT_MEDIUM,
    apply_type_role, bind_escape_while, provide_sheet_surface, touch_sheet_bg, ui_col,
    ui_group_section, ui_group_text, ui_grouped_page_column, ui_inset_group, ui_pick,
    ui_segmented_radio_track, ui_selectable_text, ui_sliding_indicator, ui_touch_sheet_action,
    ui_touch_sheet_header, ui_tracked_radio, ui_value_row_mono,
};
use zniff_ui::theme::{
    backdrop_scrim, border_divider, fg_muted, fg_primary, status_err_fg, status_ok_fg,
};

use crate::quick_rule_panels::quick_rule_params_section;
use crate::state::MobileAppState;
use crate::state_quick_rule::{QuickRuleKind, quick_rule_target};
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::mobile_sheet_scroll_body;

/// Renders the visual 1-tap rule builder bottom sheet attached to `mobile_root_shell`.
pub fn quick_rule_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.quick_rule.open;
    let esc_st = state.clone();
    let close_st = state.clone();
    let body_st = state.clone();
    let toast_st = state;

    bind_escape_while(
        move || open.get(),
        When::Auto,
        move || esc_st.close_quick_rule_sheet(),
    );

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("创建规则", "Create Rule"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整创建规则面板", "Resize create rule sheet"))
        .grabber_style(|s| s.w_full().pt_2().pb_1().items_center().justify_center())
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
            if let SheetEvent::OpenChange(next, _) = ev
                && !*next
            {
                close_st.close_quick_rule_sheet();
            }
        })
        .child(dynamic(move || {
            let st = body_st.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(quick_rule_top_bar(st.clone()))
                    .child(quick_rule_scroll_body(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_st, move || open.get()))
}

fn quick_rule_top_bar(state: MobileAppState) -> impl IntoElement {
    let cancel_st = state.clone();
    let preview_st = state.clone();
    let save_st = state;
    let can_save = computed(move || preview_st.generated_quick_rule_line().is_some());

    let cancel = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || cancel_st.close_quick_rule_sheet(),
    )
    .test_id("quick-rule-cancel");
    let save = ui_touch_sheet_action(
        tr("保存", "Save"),
        true,
        move || !can_save.get(),
        move || save_st.apply_quick_rule_sheet(),
    )
    .test_id("quick-rule-save");

    ui_touch_sheet_header(
        tr("创建规则", "Create Rule"),
        Some(cancel.into_element()),
        Some(save.into_element()),
    )
}

fn quick_rule_scroll_body(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    mobile_sheet_scroll_body(
        ui_grouped_page_column()
            .px_4()
            .pb_6()
            .child(quick_rule_target_section(state.clone(), langs))
            .child(quick_rule_kind_section(state.clone(), langs))
            .child(quick_rule_params_section(state.clone(), langs))
            .child(quick_rule_preview_section(state, langs)),
    )
}

pub(super) fn segmented_choice_track<T: Copy + PartialEq + 'static>(
    a11y_label: impl Fn() -> Option<SharedString> + Copy + 'static,
    langs: Signal<Option<Lang>>,
    selected: impl Fn() -> T + Copy + 'static,
    on_select: impl Fn(T) + 'static,
    options: Vec<(T, &'static str, &'static str, &'static str)>,
) -> impl IntoElement {
    let cb = Rc::new(on_select);
    let refs: Vec<(T, &'static str, &'static str, &'static str, ElementRef)> = options
        .into_iter()
        .map(|(val, zh, en, id)| (val, zh, en, id, element_ref()))
        .collect();
    let target_refs: Vec<(T, ElementRef)> =
        refs.iter().map(|(val, _, _, _, r)| (*val, *r)).collect();

    let mut track = ui_segmented_radio_track(a11y_label)
        .w_full()
        .child(ui_sliding_indicator(
            move || {
                let cur = selected();
                target_refs
                    .iter()
                    .find(|(val, _)| *val == cur)
                    .map(|(_, r)| *r)
            },
            SegmentedTone::Card,
        ));

    for (val, zh, en, id, item_ref) in refs {
        let on_pick = Rc::clone(&cb);
        track = track.child(
            ui_tracked_radio(
                item_ref,
                move || selected() == val,
                tr_opt(zh, en),
                move || on_pick(val),
                apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                    .text_size(move || scaled_px(13.0))
                    .style_with(move |s| {
                        s.font_weight(if selected() == val {
                            FontWeight::SEMIBOLD
                        } else {
                            UI_WEIGHT_MEDIUM
                        })
                    })
                    .number_of_lines(1)
                    .text_color(move || {
                        let _ = langs.get();
                        ui_pick(selected() == val, fg_primary(), fg_muted())
                    }),
            )
            .test_id(id)
            .flex_1()
            .min_w(px(0.0))
            .items_stretch(),
        );
    }
    track
}

fn quick_rule_target_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let host_sig = state.quick_rule.host;
    let path_sig = state.quick_rule.path;
    let match_path_sig = state.quick_rule.match_path_too;
    let set_st = state;

    let scope_track = segmented_choice_track(
        tr_opt("匹配范围", "Match Scope"),
        langs,
        move || match_path_sig.get(),
        move |next| set_st.set_quick_rule_match_path(next),
        vec![
            (false, "仅域名", "Host Only", "quick-rule-scope-host"),
            (true, "域名 + 路径", "Host + Path", "quick-rule-scope-path"),
        ],
    );

    let pattern_row = ui_value_row_mono(tr("匹配目标", "Target Pattern"), move || {
        SharedString::from(
            quick_rule_target(&host_sig.get(), &path_sig.get(), match_path_sig.get())
                .unwrap_or_else(|| "-".to_string()),
        )
    });

    ui_group_section(
        ui_group_text(tr("匹配目标", "Match Target")),
        None,
        ui_col()
            .w_full()
            .gap_2()
            .child(scope_track)
            .child(ui_inset_group(vec![pattern_row.into_element()])),
    )
}

fn quick_rule_kind_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let kind_sig = state.quick_rule.kind;
    let switch_st = state;

    ui_group_section(
        ui_group_text(tr("规则类型", "Rule Action")),
        None,
        segmented_choice_track(
            tr_opt("规则类型", "Rule Action"),
            langs,
            move || kind_sig.get(),
            move |next| switch_st.switch_quick_rule_kind(next),
            vec![
                (
                    QuickRuleKind::Delay,
                    "延迟",
                    "Delay",
                    "quick-rule-kind-delay",
                ),
                (
                    QuickRuleKind::Block,
                    "拦截",
                    "Block",
                    "quick-rule-kind-block",
                ),
                (
                    QuickRuleKind::Header,
                    "改头",
                    "Header",
                    "quick-rule-kind-header",
                ),
                (QuickRuleKind::Mock, "Mock", "Mock", "quick-rule-kind-mock"),
            ],
        ),
    )
}

fn quick_rule_preview_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let preview = computed(move || state.generated_quick_rule_line());
    let valid_text = move || {
        let _ = langs.get();
        preview.with(|opt| opt.clone().unwrap_or_else(|| "—".to_string()))
    };
    let footer = move || {
        let lang = ui_lang(langs);
        if preview.with(Option::is_some) {
            SharedString::from(t(
                lang,
                "语法已校验，点击右上角保存即可加入规则并生效。",
                "Syntax verified — tap Save to add and apply immediately.",
            ))
        } else {
            SharedString::from(t(
                lang,
                "请先补全有效规则参数。",
                "Complete valid rule parameters to preview and save.",
            ))
        }
    };

    ui_group_section(
        ui_group_text(tr("规则预览", "Rule Preview")),
        None,
        ui_col()
            .w_full()
            .gap_1p5()
            .child(ui_inset_group(vec![
                ui_col()
                    .w_full()
                    .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
                    .px_4()
                    .py_3()
                    .justify_center()
                    .child(
                        ui_selectable_text(apply_type_role(mono(valid_text), TypeRole::Mono))
                            .w_full()
                            .tabular_nums()
                            .text_color(move || {
                                ui_pick(preview.with(Option::is_some), fg_primary(), fg_muted())
                            }),
                    )
                    .into_element(),
            ]))
            .child(view().w_full().px_4().child(
                apply_type_role(text(footer), TypeRole::Caption).text_color(move || {
                    ui_pick(
                        preview.with(Option::is_some),
                        status_ok_fg(),
                        status_err_fg(),
                    )
                }),
            )),
    )
}
