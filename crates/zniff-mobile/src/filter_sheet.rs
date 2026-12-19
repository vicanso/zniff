//! Capture filter, saved expressions, quick presets & hosts bottom sheet (`nsh_base::sheet`).
//!
//! ## Motion Inventory
//! - Sheet detent presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Reset / Apply header actions: `MOTION_PRESS_MS` ease-out opacity feedback (`ui_touch_sheet_action`).
//! - Saved, quick preset & host facet chips: `MOTION_PRESS_MS` ease-out selection transition.

use nsh_base::{SheetDetent, SheetEvent, button, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::a11y::apply_focus_ring;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::filter_autocomplete::{filter_assist_input, filter_syntax_error_inline};
use zniff_ui::filter_tokens::{
    ERR_ALIASES, JSON_ALIASES, PIN_ALIASES, QuickFilterPreset, SLOW_ALIASES, filter_has_token,
    host_facet_active, toggle_filter_chip, toggle_host_facet,
};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ControlSize, MOTION_INSTANT_MS, MOTION_PRESS_MS, RADIUS_SHEET_TOUCH, TypeRole,
    UI_WEIGHT_MEDIUM, apply_type_role, bind_escape_while, control_height_px, motion_ms,
    provide_sheet_surface, touch_control_bg, touch_hit_slop, touch_keyboard_bottom_pad,
    touch_sheet_bg, ui_chip, ui_col, ui_group_header, ui_icon_chip, ui_pick, ui_row,
    ui_row_between, ui_section_header_row, ui_touch_sheet_action, ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_text, backdrop_scrim, bg_control_active, border_divider,
    fg_muted, fg_primary,
};

use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;

/// Expanded mobile filter chips under `Quick Presets` (keeps `QUICK_FILTER_PRESETS` 4 core tokens first).
pub(crate) const MOBILE_QUICK_FILTER_PRESETS: &[QuickFilterPreset] = &[
    QuickFilterPreset {
        zh: "JSON",
        en: "JSON",
        token: "type:json",
        aliases: JSON_ALIASES,
    },
    QuickFilterPreset {
        zh: "出错",
        en: "Errors",
        token: "status:4xx|5xx|err",
        aliases: ERR_ALIASES,
    },
    QuickFilterPreset {
        zh: "5xx",
        en: "5xx",
        token: "status:5xx",
        aliases: &["status:5xx"],
    },
    QuickFilterPreset {
        zh: "4xx",
        en: "4xx",
        token: "status:4xx",
        aliases: &["status:4xx"],
    },
    QuickFilterPreset {
        zh: "慢请求",
        en: "Slow",
        token: "slow:",
        aliases: SLOW_ALIASES,
    },
    QuickFilterPreset {
        zh: "星标",
        en: "Starred",
        token: "pin:",
        aliases: PIN_ALIASES,
    },
    QuickFilterPreset {
        zh: "命中规则",
        en: "Rule Hit",
        token: "rule:",
        aliases: &["rule:"],
    },
];

/// Portable HTTP method and content-type filter chips shown in the mobile filter sheet.
pub(crate) const MOBILE_TYPE_FILTER_PRESETS: &[QuickFilterPreset] = &[
    QuickFilterPreset {
        zh: "GET",
        en: "GET",
        token: "method:GET",
        aliases: &["method:get"],
    },
    QuickFilterPreset {
        zh: "POST",
        en: "POST",
        token: "method:POST",
        aliases: &["method:post"],
    },
    QuickFilterPreset {
        zh: "PUT / DELETE",
        en: "PUT / DELETE",
        token: "method:PUT|DELETE",
        aliases: &["method:put|delete", "method:put,delete"],
    },
    QuickFilterPreset {
        zh: "WS / SSE",
        en: "WS / SSE",
        token: "type:ws|sse",
        aliases: &["type:ws|sse", "ct:ws|sse", "type:ws,sse"],
    },
    QuickFilterPreset {
        zh: "HTML",
        en: "HTML",
        token: "type:html",
        aliases: &["type:html", "ct:html"],
    },
    QuickFilterPreset {
        zh: "图片",
        en: "Image",
        token: "type:image",
        aliases: &["type:image", "ct:image"],
    },
    QuickFilterPreset {
        zh: "排除静态资源",
        en: "No Assets",
        token: "-type:image|css|js",
        aliases: &["-type:image|css|js", "-ct:image|css|js"],
    },
];

/// Bottom sheet allowing syntax filter editing, saved filters, quick presets, and top host facets.
pub fn filter_bottom_sheet(state: MobileAppState) -> impl IntoElement {
    let open = state.filter_sheet_open;
    let esc_editing = state.filter_saved_editing;
    let change_editing = state.filter_saved_editing;
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(
        move || open.get(),
        When::Always,
        move || {
            esc_editing.set(false);
            open.set(false);
        },
    );

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Medium, SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("过滤", "Filter"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整过滤面板高度", "Resize filter sheet"))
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
            if let SheetEvent::OpenChange(next, _) = ev {
                if !*next {
                    change_editing.set(false);
                }
                open.set(*next);
            }
        })
        .child(dynamic(move || {
            let st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(filter_sheet_top_bar(st.clone()))
                    .child(filter_sheet_scroll_content(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn filter_sheet_top_bar(state: MobileAppState) -> impl IntoElement {
    let draft = state.filter_draft;
    let reset_state = state.clone();
    let apply_state = state;
    let is_empty = move || draft.with(|s| s.trim().is_empty());
    let reset_btn = ui_touch_sheet_action(tr("重置", "Reset"), false, is_empty, move || {
        reset_state.reset_filter_draft();
    });
    let apply_btn = ui_touch_sheet_action(
        tr("应用", "Apply"),
        true,
        || false,
        move || {
            apply_state.apply_filter_draft();
        },
    );
    ui_touch_sheet_header(
        tr("过滤", "Filter"),
        Some(reset_btn.into_element()),
        Some(apply_btn.into_element()),
    )
}

fn filter_sheet_scroll_content(state: MobileAppState) -> impl IntoElement {
    let draft = state.filter_draft;
    let facets_sig = state.facets;
    let langs = ui_langs();

    scroll()
        .w_full()
        .max_h(move || px((window().height.0 * 0.78).max(240.0)))
        .child(uncull_nested_scroll(
            ui_col()
                .w_full()
                .px_4()
                .pt_2()
                .pb(move || touch_keyboard_bottom_pad(24.0))
                .gap_5()
                .child(filter_input_block(state.clone(), langs))
                .child(saved_filters_section(state))
                .child(filter_preset_group(
                    tr("快捷条件", "Quick Presets"),
                    MOBILE_QUICK_FILTER_PRESETS,
                    draft,
                ))
                .child(filter_preset_group(
                    tr("方法与类型", "Method & Type"),
                    MOBILE_TYPE_FILTER_PRESETS,
                    draft,
                ))
                .child(host_facets_section(draft, facets_sig)),
        ))
}

fn filter_input_block(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let draft = state.filter_draft;
    let save_st = state;

    let save_toggle = when(
        move || !draft.with(|s| s.trim().is_empty()),
        move || {
            let check_st = save_st.clone();
            let press_st = save_st.clone();
            let is_saved = computed(move || check_st.is_draft_filter_saved());
            let saved = move || is_saved.get();
            button()
                .test_id("filter-save-toggle")
                .selected(saved)
                .h(move || control_height_px(ControlSize::Xs))
                .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
                .px_3()
                .gap_1p5()
                .rounded_full()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .bg(move || ui_pick(saved(), accent_blue_soft(), touch_control_bg()))
                .active(|s| {
                    s.bg(bg_control_active())
                        .duration(move || motion_ms(MOTION_PRESS_MS))
                })
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .on_press(move || press_st.toggle_save_filter_draft())
                .child(glyph_px(
                    12.0,
                    move || ui_pick(saved(), Glyph::StarFilled, Glyph::Star),
                    || color(accent_blue_text()),
                ))
                .child(
                    text(move || {
                        let lang = ui_lang(langs);
                        SharedString::from(if saved() {
                            t(lang, "已保存", "Saved")
                        } else {
                            t(lang, "保存条件", "Save Filter")
                        })
                    })
                    .text_size(move || scaled_px(13.0))
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || ui_pick(saved(), accent_blue_text(), fg_primary())),
                )
        },
    );

    ui_col()
        .w_full()
        .gap_1p5()
        .child(filter_assist_input(
            draft,
            tr(
                "host:api.vicanso.dev status:5xx",
                "host:api.vicanso.dev status:5xx",
            ),
            46.0,
            14.0,
            element_ref(),
        ))
        .child(filter_syntax_error_inline(draft))
        .child(
            ui_row_between()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    apply_type_role(
                        text(tr(
                            "支持 host: status: method: body: rule: mute: 组合",
                            "Combine host: status: method: body: rule: mute:",
                        )),
                        TypeRole::Caption,
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .text_color(fg_muted()),
                )
                .child(save_toggle),
        )
}

fn saved_filters_section(state: MobileAppState) -> impl IntoElement {
    let saved_sig = state.saved_filters;
    let edit_sig = state.filter_saved_editing;
    let draft_sig = state.filter_draft;
    let langs = ui_langs();

    when(
        move || !saved_sig.with(Vec::is_empty),
        move || {
            let list_state = state.clone();
            let edit_btn = button()
                .test_id("filter-saved-edit")
                .h(move || control_height_px(ControlSize::Xs))
                .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
                .px_2()
                .rounded_full()
                .bg(AdaptiveColor::TRANSPARENT)
                .active(|s| {
                    s.opacity(0.55_f32)
                        .duration(move || motion_ms(MOTION_PRESS_MS))
                })
                .transition_opacity()
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .focus_visible(apply_focus_ring)
                .items_center()
                .justify_center()
                .on_press(move || edit_sig.update(|v| *v = !*v))
                .child(
                    apply_type_role(
                        text(move || {
                            let lang = ui_lang(langs);
                            SharedString::from(if edit_sig.get() {
                                t(lang, "完成", "Done")
                            } else {
                                t(lang, "编辑", "Edit")
                            })
                        }),
                        TypeRole::Caption,
                    )
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_blue_text()),
                );

            ui_col()
                .w_full()
                .gap_2()
                .child(ui_section_header_row(tr("已保存", "Saved"), edit_btn))
                .child(ui_row().w_full().flex_wrap().gap_2().child(each(
                    move || saved_sig.get(),
                    |expr| expr.clone(),
                    move |item, _| {
                        let expr = item.get_untracked();
                        let expr_tap = expr.clone();
                        let expr_del = expr.clone();
                        let st_tap = list_state.clone();
                        let st_del = list_state.clone();
                        let expr_active = expr.clone();
                        let is_selected = computed(move || {
                            draft_sig.with(|d| d.trim().eq_ignore_ascii_case(&expr_active))
                        });
                        when(
                            move || edit_sig.get(),
                            move || {
                                let cb_st = st_del.clone();
                                let val = expr_del.clone();
                                ui_icon_chip(Glyph::Close, expr.clone(), move || {
                                    cb_st.select_or_remove_saved_filter(&val);
                                })
                                .accessibility_label(Some(
                                    SharedString::from(format!("Remove {}", expr_del)),
                                ))
                            },
                        )
                        .otherwise(move || {
                            let cb_st = st_tap.clone();
                            let val = expr_tap.clone();
                            ui_chip(expr_tap.clone(), move || is_selected.get(), true).on_press(
                                move || {
                                    cb_st.select_or_remove_saved_filter(&val);
                                },
                            )
                        })
                    },
                )))
        },
    )
}

fn filter_preset_group(
    title: impl IntoReactive<SharedString>,
    presets: &'static [QuickFilterPreset],
    draft: Signal<String>,
) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_2()
        .child(ui_group_header(title))
        .child(
            ui_row()
                .w_full()
                .flex_wrap()
                .gap_2()
                .children(presets.iter().copied().map(move |p| {
                    let is_selected =
                        computed(move || draft.with(|f| filter_has_token(f, p.aliases)));
                    ui_chip(tr(p.zh, p.en), move || is_selected.get(), false).on_press(move || {
                        draft.update(|f| *f = toggle_filter_chip(f, p.token, p.aliases));
                    })
                })),
        )
}

fn host_facets_section(
    draft: Signal<String>,
    facets: Signal<zniff_core::session::SessionFacets>,
) -> impl IntoElement {
    when(
        move || facets.with(|f| !f.domains.is_empty()),
        move || {
            ui_col()
                .w_full()
                .gap_2()
                .child(ui_group_header(tr("域名", "Hosts")))
                .child(ui_row().w_full().flex_wrap().gap_2().child(each(
                    move || facets.with(|f| f.domains.iter().take(12).cloned().collect::<Vec<_>>()),
                    |entry| entry.token.clone(),
                    move |item, _| {
                        let entry = item.get_untracked();
                        let host_active = entry.label.clone();
                        let toggle_host = entry.label.clone();
                        let label = format!("{} · {}", entry.label, entry.count);
                        let is_selected =
                            computed(move || draft.with(|f| host_facet_active(f, &host_active)));
                        ui_chip(label, move || is_selected.get(), true).on_press(move || {
                            draft.update(|f| {
                                *f = toggle_host_facet(f, &toggle_host);
                            });
                        })
                    },
                )))
        },
    )
}
