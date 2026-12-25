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
use zniff_ui::context::{ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    BadgeTone, FLOW_ROW_MIN_PT, MOTION_PRESS_MS, TypeRole, apply_touch_micro, apply_type_role,
    motion_ms, status_tone_for, ui_col, ui_row, ui_row_between, ui_status_code, ui_tone_badge,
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

/// Full-bleed mobile flow row (60pt min height) with indented hairline divider below.
pub fn mobile_flow_row(
    row: Memo<MobileFlowRow>,
    is_last: impl Fn() -> bool + 'static,
    selected_on_tablet: impl Fn() -> bool + Clone + 'static,
    on_select: impl Fn(u64) + Clone + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let click_cb = on_select;
    let sel_prop = selected_on_tablet.clone();
    let sel_bg = selected_on_tablet;

    ui_col()
        .w_full()
        .child(
            nsh_base::button()
                .w_full()
                .min_h(move || scaled_px(FLOW_ROW_MIN_PT))
                .px_4()
                .py_2p5()
                .gap_1()
                .flex_col()
                .items_stretch()
                .justify_center()
                .selected(sel_prop)
                .bg(move || {
                    if sel_bg() {
                        accent_blue_soft()
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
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
                    click_cb(id);
                })
                .child(row_line_one(row, langs))
                .child(row_line_two(row)),
        )
        .child(when(
            move || !is_last(),
            || {
                view()
                    .w_full()
                    .h(px(0.5))
                    .ml(move || px(16.0 + method_lane_w().0 + METHOD_GAP_PT))
                    .bg(separator_hairline())
            },
        ))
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
                    match r.elapsed_ms {
                        Some(ms) => SharedString::from(format!("{ms}ms · {size}")),
                        None => SharedString::from(size),
                    }
                })
            }))
            .flex_shrink_0()
            .tabular_nums()
            .text_color(fg_muted()),
        )
}
