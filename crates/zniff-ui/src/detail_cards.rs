use nsh_base::{
    ButtonElement, CollapsibleElement, Input, RadioGroupElement, button, collapsible, progress,
};
use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;

use crate::a11y::apply_focus_ring;
use crate::appearance::scaled_px;
use crate::context::{tr, tr_opt, ui_langs};
use crate::font::mono;
use crate::kit::{
    ButtonVariant, ControlSize, MOTION_INSTANT_MS, RADIUS_LG, RADIUS_SM, SegmentedTone, TEXT_SM,
    TEXT_XS, UI_WEIGHT_MEDIUM, control_height_px, motion_ms, ui_button, ui_col, ui_pick,
    ui_pulse_animation, ui_rotating_chevron, ui_row, ui_row_between, ui_segmented_radio_track,
    ui_sliding_indicator, ui_text_input, ui_tracked_radio, ui_xs,
};
use crate::primitives::{HeaderLine, muted_line};
use crate::theme::{
    accent_blue, accent_blue_active, accent_blue_border, accent_blue_hover, accent_blue_soft,
    accent_blue_soft_hover, accent_blue_text, bg_card, bg_code, bg_control, bg_control_active,
    bg_control_hover, border_control, border_subtle, fg_muted, fg_on_accent, fg_primary,
    fg_secondary,
};

pub fn card_folded(folded: Signal<u8>, bit: u8) -> bool {
    folded.get() & bit != 0
}

pub fn toggle_card(folded: Signal<u8>, bit: u8) {
    folded.set(folded.get() ^ bit);
}

pub fn fold_mark(folded: Signal<u8>, bit: u8) -> impl IntoElement {
    ui_rotating_chevron(
        13.0,
        move || !card_folded(folded, bit),
        || color(fg_muted()),
    )
}

pub fn card_count_badge(count: impl IntoReactive<SharedString>) -> View {
    view()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(RADIUS_SM))
        .bg(bg_control())
        .child(
            crate::kit::ui_mono_xs(count)
                .tabular_nums()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_muted()),
        )
}

pub fn card_fold_button(
    folded: Signal<u8>,
    bit: u8,
    label: impl Fn() -> Option<SharedString> + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap_1p5()
        .px_1()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(label)
        .expanded(move || Some(!card_folded(folded, bit)))
        .on_press(move |_: &()| on_press())
        .child(fold_mark(folded, bit))
}

pub fn detail_card_header_bar(folded: Signal<u8>, bit: u8) -> View {
    ui_row_between()
        .flex_shrink_0()
        .px_3p5()
        .py_2()
        .border_b(move || px(if card_folded(folded, bit) { 0.0 } else { 1.0 }))
        .border_b_color(border_subtle())
}

pub fn detail_card_box() -> View {
    view()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_card())
        .shadow_xs()
        .overflow_hidden()
}

pub fn detail_card_shell(
    folded: Signal<u8>,
    bit: u8,
    header: impl IntoElement,
    content: impl IntoElement,
) -> CollapsibleElement {
    collapsible()
        .open(move || !card_folded(folded, bit))
        .reveal(true)
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_card())
        .shadow_xs()
        .overflow_hidden()
        .content(view().w_full().child(content))
        .child(header)
}

pub fn detail_filter_group(
    state: Signal<u8>,
    items: &[(u8, &'static str, &'static str)],
) -> RadioGroupElement {
    detail_filter_group_on(state, items, |_| {})
}

pub fn detail_filter_group_on(
    state: Signal<u8>,
    items: &[(u8, &'static str, &'static str)],
    on_change: impl Fn(u8) + Clone + 'static,
) -> RadioGroupElement {
    let refs: Vec<(u8, &'static str, &'static str, ElementRef)> = items
        .iter()
        .map(|&(val, zh, en)| (val, zh, en, element_ref()))
        .collect();
    let ref_lookup = refs
        .iter()
        .map(|&(val, _, _, r)| (val, r))
        .collect::<Vec<_>>();
    let target_ref = move || {
        let cur = state.get();
        ref_lookup
            .iter()
            .find(|(val, _)| *val == cur)
            .map(|(_, r)| *r)
    };
    let mut row = ui_segmented_radio_track(None)
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent));
    for (val, zh, en, item_ref) in refs {
        let checked = move || state.get() == val;
        let on_sel = on_change.clone();
        row = row.child(ui_tracked_radio(
            item_ref,
            checked,
            tr_opt(zh, en),
            move || {
                state.set(val);
                on_sel(val);
            },
            ui_xs(tr(zh, en))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(checked(), accent_blue_text(), fg_secondary())),
        ));
    }
    row
}

pub fn kv_key_width(pane_w: f32) -> f32 {
    if pane_w > 0.0 {
        (pane_w * 0.32).round().clamp(108.0, 176.0)
    } else {
        176.0
    }
}

pub fn kv_key_cell(pane_width: Signal<f32>, label: impl IntoReactive<SharedString>) -> Text {
    mono(label)
        .w(move || px(kv_key_width(pane_width.get())))
        .flex_shrink_0()
        .select_text()
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || scaled_px(TEXT_SM))
        .font_weight(UI_WEIGHT_MEDIUM)
        .text_color(fg_muted())
}

pub fn kv_value_cell(line: ReadSignal<HeaderLine>) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .gap_1()
        .child(
            mono(move || line.with(|l| l.value.clone()))
                .select_text()
                .text_size(move || scaled_px(TEXT_SM))
                .text_color(fg_primary()),
        )
        .child(when(
            move || line.with(|l| l.hint.is_some()),
            move || {
                view()
                    .px_2()
                    .py_1()
                    .rounded(px(RADIUS_SM))
                    .bg(bg_control())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        mono(move || line.with(|l| l.hint.clone().unwrap_or_default()))
                            .select_text()
                            .text_size(move || scaled_px(TEXT_XS))
                            .text_color(fg_secondary()),
                    )
            },
        ))
}

fn pulse_if_motion(v: View, ms: f32) -> View {
    v.style_with(move |s| {
        if reduce_motion() {
            s
        } else {
            s.animation(ui_pulse_animation(ms))
        }
    })
}

pub fn detail_loading_row() -> impl IntoElement {
    ui_row()
        .px_3p5()
        .py_2p5()
        .gap_2()
        .child(pulse_if_motion(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(RADIUS_SM))
                .flex_shrink_0()
                .bg(accent_blue()),
            1200.0,
        ))
        .child(muted_line(tr("加载中…", "Loading…")))
}

pub fn detail_loading_box() -> impl IntoElement {
    let skel = |w| {
        pulse_if_motion(
            view()
                .w(relative(w))
                .h(px(8.0))
                .rounded(px(RADIUS_SM))
                .bg(bg_control()),
            1500.0,
        )
    };
    ui_col()
        .w_full()
        .bg(bg_code())
        .px_3p5()
        .py_3()
        .gap_2p5()
        .child(
            ui_row()
                .gap_2p5()
                .child(
                    progress()
                        .indeterminate(true)
                        .accessibility_label(move || SharedString::from(tr("加载中", "Loading")()))
                        .w(px(120.0))
                        .track_style(|s| {
                            s.w_full()
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(bg_control())
                                .overflow_hidden()
                        })
                        .indicator_style(|s| {
                            let s = s
                                .w(relative(0.42))
                                .h_full()
                                .rounded(px(2.0))
                                .bg(accent_blue());
                            if reduce_motion() {
                                s
                            } else {
                                s.animation(ui_pulse_animation(1100.0))
                            }
                        }),
                )
                .child(muted_line(tr("加载中…", "Loading…"))),
        )
        .child(ui_col().gap_1p5().child(skel(0.68)).child(skel(0.42)))
}

pub fn chip_palette(
    accent_fill: bool,
) -> (
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
) {
    if accent_fill {
        (
            accent_blue(),
            bg_card(),
            accent_blue_hover(),
            accent_blue_active(),
            fg_on_accent(),
        )
    } else {
        (
            accent_blue_soft(),
            bg_control(),
            accent_blue_soft_hover(),
            bg_control_active(),
            accent_blue_text(),
        )
    }
}

pub fn detail_search_input(
    search: Signal<String>,
    a11y: impl IntoReactive<SharedString> + 'static,
) -> Input {
    ui_text_input(
        search,
        a11y,
        tr("搜索…", "Search…"),
        move |val: &str| search.set(val.to_string()),
    )
    .h(move || control_height_px(ControlSize::Xs))
    .border_color(move || {
        if search.get().trim().is_empty() {
            border_control()
        } else {
            accent_blue_border()
        }
    })
    .text_size(move || scaled_px(TEXT_XS))
}

pub fn detail_search_clear_chip(
    on_press: impl Fn() + 'static,
    count_fn: impl Fn() -> usize + 'static,
) -> View {
    let langs = ui_langs();
    let tip = move || match crate::context::ui_lang(langs) {
        zniff_core::i18n::Lang::Zh => "点击清空搜索".to_string(),
        zniff_core::i18n::Lang::En => "Click to clear search".to_string(),
    };
    view()
        .tooltip(crate::kit::ui_tooltip_disabled(
            || crate::kit::current_density().is_touch(),
            tip,
        ))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .px_1p5()
                .bg(accent_blue_soft())
                .hover(|style| style.bg(accent_blue_soft_hover()))
                .active(|style| style.bg(bg_control_active()))
                .border_color(accent_blue_border())
                .accessibility_label(tr_opt("清空搜索", "Clear search"))
                .on_press(on_press)
                .child(
                    mono(move || {
                        format!(
                            "{} ×",
                            zniff_core::present::format_thousands(count_fn() as u64)
                        )
                    })
                    .number_of_lines(1)
                    .text_size(move || {
                        scaled_px(if crate::kit::current_density().is_touch() {
                            12.5
                        } else {
                            TEXT_XS
                        })
                    })
                    .tabular_nums()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_blue_text()),
                ),
        )
}
