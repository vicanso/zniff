//! Edge-to-edge full-bleed 2-line flow list row with indented `0.5pt` hairline divider.
//!
//! ## Motion Inventory
//! - Row press highlight: `MOTION_PRESS_MS` ease-out background switch to `bg_cell_pressed()`,
//!   with zero scale jump; selected tint (`accent_blue_soft()`) applies only in Tablet SplitView.

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, ControlSize, FLOW_ROW_MIN_PT, MOTION_PRESS_MS, TypeRole,
    apply_touch_micro, apply_type_role, control_height_px, motion_ms, status_tone_for,
    touch_hit_slop, ui_col, ui_icon_button, ui_row, ui_row_between, ui_status_code, ui_tone_badge,
};
use zniff_ui::rule_badges::rule_glyph_for_verb;
use zniff_ui::theme::{
    accent_blue_soft, accent_blue_text, bg_cell_pressed, fg_muted, fg_primary, fg_secondary,
    method_fg, separator_hairline, status_err_fg, status_warn_fg,
};

const METHOD_GAP_PT: f32 = 8.0;

fn method_lane_w() -> Points {
    scaled_px(40.0)
}

fn rule_hit_glyph_color(glyph: Glyph) -> AdaptiveColor {
    match glyph {
        Glyph::RuleBlock => status_err_fg(),
        Glyph::RuleBreak | Glyph::RuleTiming => status_warn_fg(),
        _ => accent_blue_text(),
    }
}

fn rule_hit_primary_glyph(rule_hit: &str) -> Glyph {
    for ch in rule_hit.chars() {
        match ch {
            '⏸' => return Glyph::RuleBreak,
            '⛔' => return Glyph::RuleBlock,
            '↪' => return Glyph::RuleMap,
            '✎' => return Glyph::RuleRewrite,
            '⏱' => return Glyph::RuleTiming,
            _ => {}
        }
    }
    let verb = rule_hit
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or(rule_hit)
        .trim();
    rule_glyph_for_verb(verb)
}

use crate::session_store::MobileFlowRow;
use crate::ui_helpers::status_badge_label;

/// Full-bleed mobile flow row (60pt min height) with trailing `⋯` quick actions, or
/// a crisp non-navigable divider row when `row.is_marker` is true.
pub fn mobile_flow_row(
    row: Memo<MobileFlowRow>,
    is_last: impl Fn() -> bool + Clone + 'static,
    selected_on_tablet: impl Fn() -> bool + Clone + 'static,
    on_select: impl Fn(u64) + Clone + 'static,
    on_actions: impl Fn(MobileFlowRow) + Clone + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let is_last_div = is_last;

    ui_col()
        .w_full()
        .child(
            when(
                move || row.with(|r| r.is_marker),
                move || marker_divider_row(row),
            )
            .otherwise(move || {
                non_marker_flow_row(
                    row,
                    langs,
                    selected_on_tablet.clone(),
                    on_select.clone(),
                    on_actions.clone(),
                )
            }),
        )
        .child(when(
            move || !is_last_div() && !row.with(|r| r.is_marker),
            || {
                view()
                    .w_full()
                    .h(px(0.5))
                    .ml(move || px(16.0 + method_lane_w().0 + METHOD_GAP_PT))
                    .bg(separator_hairline())
            },
        ))
}

fn marker_divider_row(row: Memo<MobileFlowRow>) -> impl IntoElement {
    ui_row()
        .w_full()
        .min_h(move || scaled_px(32.0))
        .px_4()
        .py_1p5()
        .gap_2()
        .items_center()
        .test_id("flow-marker-row")
        .child(
            view()
                .flex_1()
                .min_w(px(12.0))
                .h(px(0.5))
                .bg(separator_hairline()),
        )
        .child(
            apply_touch_micro(mono(move || {
                row.with(|r| {
                    SharedString::from(format!("── {} · {} ──", r.marker_label, r.started_hms))
                })
            }))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .tabular_nums()
            .text_color(fg_muted()),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(12.0))
                .h(px(0.5))
                .bg(separator_hairline()),
        )
}

fn non_marker_flow_row(
    row: Memo<MobileFlowRow>,
    langs: Signal<Option<Lang>>,
    selected_on_tablet: impl Fn() -> bool + Clone + 'static,
    on_select: impl Fn(u64) + 'static,
    on_actions: impl Fn(MobileFlowRow) + 'static,
) -> impl IntoElement {
    let sel_prop = selected_on_tablet.clone();
    let sel_bg = selected_on_tablet;

    ui_row()
        .w_full()
        .min_h(move || scaled_px(FLOW_ROW_MIN_PT))
        .items_center()
        .bg(move || {
            if sel_bg() {
                accent_blue_soft()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .child(
            nsh_base::button()
                .flex_1()
                .min_w(px(0.0))
                .min_h(move || scaled_px(FLOW_ROW_MIN_PT))
                .pl_4()
                .pr_1p5()
                .py_2p5()
                .gap_1()
                .flex_col()
                .items_stretch()
                .justify_center()
                .selected(sel_prop)
                .active(|s| s.bg(bg_cell_pressed()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .accessibility_label(move || {
                    let r = row.get();
                    Some(SharedString::from(format!(
                        "{} {} {} {}",
                        r.method,
                        status_badge_label(&r),
                        r.host,
                        r.path
                    )))
                })
                .on_press(move || {
                    let id = row.with_untracked(|r| r.id);
                    on_select(id);
                })
                .child(row_line_one(row, langs))
                .child(row_line_two(row)),
        )
        .child(
            view()
                .pr_3()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .test_id("flow-row-more")
                        .accessibility_label(tr_opt("更多操作", "Flow actions"))
                        .hit_slop(move || {
                            let h = control_height_px(ControlSize::Xs).0;
                            touch_hit_slop(h, Some(h))
                        })
                        .on_press(move || {
                            let snap = row.get_untracked();
                            on_actions(snap);
                        })
                        .child(glyph_px(15.0, || Glyph::Ellipsis, || color(fg_muted()))),
                ),
        )
}

fn row_line_one(row: Memo<MobileFlowRow>, langs: Signal<Option<Lang>>) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(METHOD_GAP_PT))
                .items_center()
                .child(
                    view().w(method_lane_w()).flex_shrink_0().child(
                        apply_touch_micro(mono(move || {
                            SharedString::from(row.with(|r| r.method.clone()))
                        }))
                        .number_of_lines(1)
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || row.with(|r| method_fg(&r.method))),
                    ),
                )
                .child(
                    apply_type_role(
                        text(move || {
                            SharedString::from(row.with(|r| {
                                if r.host.is_empty() {
                                    r.protocol.label_in(ui_lang(langs)).to_string()
                                } else {
                                    r.host.clone()
                                }
                            }))
                        }),
                        TypeRole::Label,
                    )
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(fg_primary()),
                ),
        )
        .child(
            ui_row()
                .gap_1p5()
                .flex_shrink_0()
                .items_center()
                .child(when(
                    move || row.with(|r| r.pinned),
                    move || glyph_px(14.0, || Glyph::StarFilled, || color(status_warn_fg())),
                ))
                .child(when(
                    move || row.with(|r| !r.rule_hit.is_empty()),
                    move || {
                        let primary_glyph =
                            computed(move || row.with(|r| rule_hit_primary_glyph(&r.rule_hit)));
                        glyph_px(
                            14.0,
                            move || primary_glyph.get(),
                            move || color(rule_hit_glyph_color(primary_glyph.get())),
                        )
                    },
                ))
                .child(when(
                    move || row.with(|r| r.has_llm),
                    move || ui_tone_badge("LLM", || BadgeTone::Accent),
                ))
                .child(ui_status_code(
                    move || SharedString::from(row.with(status_badge_label)),
                    move || row.with(|r| status_tone_for(r.status, r.error.is_some(), r.is_tunnel)),
                )),
        )
}

fn row_line_two(row: Memo<MobileFlowRow>) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .pl(move || px(method_lane_w().0 + METHOD_GAP_PT))
        .gap_2()
        .items_center()
        .child(
            apply_type_role(
                mono(move || {
                    SharedString::from(row.with(|r| {
                        if r.path.is_empty() {
                            "/".to_string()
                        } else {
                            r.path.clone()
                        }
                    }))
                }),
                TypeRole::Mono,
            )
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_color(fg_secondary()),
        )
        .child(
            apply_touch_micro(mono(move || {
                row.with(|r| {
                    let size = present::bytes(r.total_bytes as usize);
                    let hms = &r.started_hms;
                    match r.elapsed_ms {
                        Some(ms) => SharedString::from(format!("{hms} · {ms}ms · {size}")),
                        None => SharedString::from(format!("{hms} · {size}")),
                    }
                })
            }))
            .flex_shrink_0()
            .tabular_nums()
            .text_color(fg_muted()),
        )
}
