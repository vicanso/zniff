//! iOS-style grouped list, inset rows, chips, search trigger, and status code primitives for `Density::Touch`.

#[allow(unused_imports)]
use crate::prelude::*;

use nsh_core::element::Reactive;

use super::surface::style_switch_parts;
use super::tokens::{
    ButtonVariant, ControlSize, MOTION_INSTANT_MS, MOTION_PRESS_MS, RADIUS_GROUP_TOUCH, RADIUS_SM,
    TOUCH_ROW_MIN_PT, TOUCH_SEARCH_H, TypeRole, apply_type_role, motion_ms, touch_hit_slop,
};

/// Color tone for [`ui_action_row`] labels and leading glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowTone {
    Default,
    Accent,
    Destructive,
}

impl RowTone {
    fn color(self) -> AdaptiveColor {
        match self {
            Self::Default => fg_primary(),
            Self::Accent => accent_blue_text(),
            Self::Destructive => status_err_fg(),
        }
    }
}

/// Trailing accessory slot for [`ui_action_row`].
#[derive(Clone)]
pub enum RowTrailing {
    None,
    Chevron,
    Busy(Rc<dyn Fn() -> bool>),
    Value(Reactive<SharedString>),
}

impl RowTrailing {
    /// Builds a reactive trailing value label from any `IntoReactive<SharedString>`.
    pub fn value(label: impl IntoReactive<SharedString>) -> Self {
        Self::Value(label.into_reactive())
    }
}

/// Semantic tone for [`ui_status_code`] in flow lists and detail overviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Ok,
    Redirect,
    ClientErr,
    ServerErr,
    Failed,
    Pending,
}

/// Maps HTTP status / error / tunnel state to [`StatusTone`].
pub fn status_tone_for(status: Option<u16>, has_error: bool, is_tunnel: bool) -> StatusTone {
    if has_error && !is_tunnel {
        return StatusTone::Failed;
    }
    match status {
        Some(s) if s >= 500 => StatusTone::ServerErr,
        Some(s) if s >= 400 => StatusTone::ClientErr,
        Some(s) if (300..400).contains(&s) => StatusTone::Redirect,
        Some(s) if (200..300).contains(&s) => StatusTone::Ok,
        _ => StatusTone::Pending,
    }
}

fn status_tone_colors(tone: StatusTone) -> (AdaptiveColor, AdaptiveColor) {
    match tone {
        StatusTone::Ok | StatusTone::Redirect => (status_ok_fg(), AdaptiveColor::TRANSPARENT),
        StatusTone::ClientErr => (status_warn_fg(), status_warn_bg()),
        StatusTone::ServerErr | StatusTone::Failed => (status_err_fg(), status_err_bg()),
        StatusTone::Pending => (fg_secondary(), AdaptiveColor::TRANSPARENT),
    }
}

fn status_tone_has_pill(tone: StatusTone) -> bool {
    matches!(
        tone,
        StatusTone::ClientErr | StatusTone::ServerErr | StatusTone::Failed
    )
}

/// Convenience converter wrapping any `IntoReactive<SharedString>` for [`ui_group_section`].
pub fn ui_group_text(label: impl IntoReactive<SharedString>) -> Option<Reactive<SharedString>> {
    Some(label.into_reactive())
}

/// Top-level vertical column spacing grouped list sections cleanly (`24pt` section gap).
pub fn ui_grouped_page_column() -> View {
    ui_col().w_full().gap_6().pt_2()
}

/// Wraps a grouped card/inset-list with optional outside header and footnote caption.
pub fn ui_group_section(
    header: Option<Reactive<SharedString>>,
    footer: Option<Reactive<SharedString>>,
    body: impl IntoElement,
) -> View {
    let mut col = ui_col().w_full().gap_1p5();
    if let Some(hdr) = header {
        col = col.child(view().w_full().px_4().child(ui_group_header(hdr)));
    }
    col = col.child(body);
    if let Some(ftr) = footer {
        col = col.child(
            view().w_full().px_4().child(
                apply_type_role(text(ftr), TypeRole::Caption)
                    .text_color(fg_muted())
                    .w_full(),
            ),
        );
    }
    col
}

/// Section header bar pairing a muted [`ui_group_header`] title with a trailing action control.
/// Leaves overflow unclipped so `28pt` capsule header buttons retain full `44pt` touch hit-slop.
pub fn ui_section_header_row(
    title: impl IntoReactive<SharedString>,
    trailing: impl IntoElement,
) -> View {
    ui_row_between()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            ui_group_header(title)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail),
        )
        .child(trailing)
}

/// Wraps a grouped card/inset-list with an action-equipped section header and optional footnote.
pub fn ui_group_section_with_action(
    header: impl IntoReactive<SharedString>,
    trailing: impl IntoElement,
    footer: Option<Reactive<SharedString>>,
    body: impl IntoElement,
) -> View {
    let mut col = ui_col()
        .w_full()
        .gap_1p5()
        .child(
            view()
                .w_full()
                .px_4()
                .child(ui_section_header_row(header, trailing)),
        )
        .child(body);
    if let Some(ftr) = footer {
        col = col.child(
            view().w_full().px_4().child(
                apply_type_role(text(ftr), TypeRole::Caption)
                    .text_color(fg_muted())
                    .w_full(),
            ),
        );
    }
    col
}

/// Hairline `0.5pt` row divider inset `16pt` from the leading edge.
pub fn ui_list_separator() -> View {
    view().h(px(0.5)).ml_4().bg(separator_hairline())
}

/// Borderless rounded inset group (`touch_grouped_cell_bg()`, `14pt` radius) with `0.5pt` row hairlines.
pub fn ui_inset_group(rows: Vec<AnyElement>) -> View {
    let mut container = view()
        .w_full()
        .flex_col()
        .rounded(px(RADIUS_GROUP_TOUCH))
        .bg(touch_grouped_cell_bg())
        .overflow_hidden();
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            container = container.child(ui_list_separator());
        }
        container = container.child(row);
    }
    container
}

/// Single-line grouped value row (`44pt` min height, left Body title, right-aligned custom trailing).
pub fn ui_value_slot_row(
    title: impl IntoReactive<SharedString>,
    trailing: impl IntoElement,
) -> View {
    ui_row_between()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_3()
        .items_center()
        .child(
            apply_type_role(text(title), TypeRole::Body)
                .flex_shrink_0()
                .text_color(fg_primary()),
        )
        .child(trailing)
}

/// Standard grouped key/value row (`44pt` min height, right-aligned `fg_muted()` single-line ellipsis).
pub fn ui_value_row(
    title: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    ui_value_slot_row(
        title,
        apply_type_role(text(value), TypeRole::Body)
            .flex_1()
            .min_w(px(0.0))
            .text_right()
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_color(fg_muted()),
    )
}

/// Grouped key/value row with right-aligned monospace value (`<= 2` lines).
pub fn ui_value_row_mono(
    title: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    ui_value_slot_row(
        title,
        apply_type_role(mono(value), TypeRole::Mono)
            .flex_1()
            .min_w(px(0.0))
            .text_right()
            .number_of_lines(2)
            .text_overflow(EllipsizeMode::Tail)
            .text_color(fg_muted()),
    )
}

/// Vertical stacked key/value row with selectable multiline monospace value.
pub fn ui_stacked_row(
    title: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    ui_col()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_0p5()
        .child(apply_type_role(text(title), TypeRole::Caption).text_color(fg_muted()))
        .child(
            ui_selectable_text(apply_type_role(mono(value), TypeRole::Mono))
                .w_full()
                .text_color(fg_primary()),
        )
}

/// Vertical stacked key/value row clamping the selectable monospace value to `max_lines`.
pub fn ui_stacked_row_clamped(
    title: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
    max_lines: u32,
) -> View {
    ui_col()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_0p5()
        .child(apply_type_role(text(title), TypeRole::Caption).text_color(fg_muted()))
        .child(
            ui_selectable_text(apply_type_role(mono(value), TypeRole::Mono))
                .w_full()
                .number_of_lines(max_lines)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(fg_primary()),
        )
}

/// Stacked HTTP header row (`Caption` monospace bold name over selectable `Mono` value).
pub fn ui_stacked_mono_key_row(
    name: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    ui_col()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_0p5()
        .child(
            apply_type_role(mono(name), TypeRole::Caption)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_muted()),
        )
        .child(
            ui_selectable_text(apply_type_role(mono(value), TypeRole::Mono))
                .w_full()
                .text_color(fg_primary()),
        )
}

fn build_row_busy_indicator() -> impl IntoElement {
    progress()
        .indeterminate(true)
        .accessibility_label(tr_opt("处理中", "Working"))
        .w(px(28.0))
        .track_style(|s| {
            s.w_full()
                .h(px(4.0))
                .rounded_full()
                .bg(bg_control())
                .overflow_hidden()
        })
        .indicator_style(|s| {
            let s = s
                .w(relative(0.45))
                .h_full()
                .rounded_full()
                .bg(accent_blue());
            if reduce_motion() {
                s
            } else {
                s.animation(ui_pulse_animation(1100.0))
            }
        })
}

/// Full-width tappable grouped action row (`44pt` min height, press highlight without scale).
pub fn ui_action_row(
    label: impl IntoReactive<SharedString>,
    tone: RowTone,
    leading: Option<Glyph>,
    trailing: RowTrailing,
) -> nsh_base::ButtonElement {
    let busy_check = match &trailing {
        RowTrailing::Busy(is_busy) => Some(Rc::clone(is_busy)),
        _ => None,
    };
    let fg = tone.color();
    let mut btn = button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_2p5()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(touch_cell_pressed_bg())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .disabled_style(|s| s.opacity(0.45));

    if let Some(busy) = busy_check {
        btn = btn.disabled(move || busy());
    }

    let mut left = ui_row().flex_1().min_w(px(0.0)).gap_2p5().items_center();
    if let Some(glyph_kind) = leading {
        left = left.child(glyph_px(16.0, move || glyph_kind, move || color(fg)));
    }
    left = left.child(
        apply_type_role(text(label), TypeRole::Body)
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_color(fg),
    );
    btn = btn.child(left);

    match trailing {
        RowTrailing::None => btn,
        RowTrailing::Chevron => {
            btn.child(glyph_px(14.0, || Glyph::ChevronRight, || color(fg_muted())))
        }
        RowTrailing::Busy(is_busy) => btn.child(when(move || is_busy(), build_row_busy_indicator)),
        RowTrailing::Value(val) => btn.child(
            apply_type_role(text(val), TypeRole::Body)
                .flex_shrink_0()
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(fg_muted()),
        ),
    }
}

/// Compact `28pt` capsule chip with `44pt` touch `hit_slop` and optional leading checkmark when selected.
pub fn ui_chip(
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + Copy + 'static,
    mono_font: bool,
) -> nsh_base::ButtonElement {
    let label_txt = if mono_font {
        mono(label).text_size(move || scaled_px(13.0))
    } else {
        text(label).text_size(move || scaled_px(13.0))
    }
    .number_of_lines(1)
    .text_overflow(EllipsizeMode::Tail)
    .font_weight(UI_WEIGHT_MEDIUM)
    .text_color(move || ui_pick(selected(), accent_blue_text(), fg_primary()));

    button()
        .selected(selected)
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
        .px_3()
        .gap_1p5()
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(move || ui_pick(selected(), accent_blue_soft(), touch_control_bg()))
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .child(when(selected, || {
            glyph_px(12.0, || Glyph::Check, || color(accent_blue_text()))
        }))
        .child(label_txt)
}

/// Compact `28pt` capsule chip with a leading accent glyph and `44pt` touch `hit_slop`.
pub fn ui_icon_chip(
    glyph_kind: Glyph,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
        .px_3()
        .gap_1p5()
        .rounded_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(touch_control_bg())
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_press(on_press)
        .child(glyph_px(
            12.0,
            move || glyph_kind,
            || color(accent_blue_text()),
        ))
        .child(
            text(label)
                .text_size(move || scaled_px(13.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg_primary()),
        )
}

/// Borderless `36pt` search capsule trigger with sibling clear icon button (`44pt` hit-slop each).
pub fn ui_search_trigger(
    label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + Copy + 'static,
    on_open: impl Fn() + 'static,
    on_clear: impl Fn() + 'static,
) -> View {
    let rx = label.into_reactive();
    let rx_mono = rx.clone();
    let rx_plain = rx;

    let open_btn = button()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .hit_slop(|| touch_hit_slop(scaled_px(TOUCH_SEARCH_H).0, None))
        .px_3()
        .gap_2()
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_start()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| on_open())
        .child(glyph_px(
            15.0,
            || Glyph::Search,
            move || color(ui_pick(active(), accent_blue_text(), fg_muted())),
        ))
        .child(
            when(active, move || {
                let r = rx_mono.clone();
                mono(r)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_size(move || scaled_px(14.0))
                    .text_color(accent_blue_text())
            })
            .otherwise(move || {
                let r = rx_plain.clone();
                apply_type_role(text(r), TypeRole::Body)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(fg_muted())
            }),
        );

    ui_row()
        .w_full()
        .h(move || scaled_px(TOUCH_SEARCH_H))
        .rounded_full()
        .bg(bg_control())
        .items_center()
        .child(open_btn)
        .child(when(active, {
            let on_clear = Rc::new(on_clear);
            move || {
                let cb = Rc::clone(&on_clear);
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .mr_1()
                    .accessibility_label(tr_opt("清除过滤", "Clear filter"))
                    .on_press(move || cb())
                    .child(glyph_px(12.0, || Glyph::Close, || color(fg_secondary())))
            }
        }))
}

/// Grouped iOS row combining a tappable label/detail button (`on_open_detail`) with a
/// sibling `51×31pt` Touch toggle switch (`on_toggle`), keeping interactive controls unnested.
pub fn ui_tappable_switch_row(
    title: impl IntoReactive<SharedString> + Clone + 'static,
    subtitle: impl IntoReactive<SharedString>,
    mono_subtitle: bool,
    checked: impl Fn() -> bool + 'static,
    on_open_detail: impl Fn() + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> View {
    let title_rx = title.into_reactive();
    let a11y_title = title_rx.clone();
    let sub = if mono_subtitle {
        apply_type_role(crate::font::mono(subtitle), TypeRole::Mono)
    } else {
        apply_type_role(text(subtitle), TypeRole::Caption)
    }
    .w_full()
    .number_of_lines(2)
    .text_overflow(EllipsizeMode::Tail)
    .text_color(fg_muted());

    let detail_btn = button()
        .flex_1()
        .min_w(px(0.0))
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .pl_4()
        .pr_2()
        .py_2p5()
        .gap_2()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(touch_cell_pressed_bg())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| on_open_detail())
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(
                    apply_type_role(text(title_rx), TypeRole::Body)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_primary()),
                )
                .child(sub),
        )
        .child(glyph_px(13.0, || Glyph::ChevronRight, || color(fg_muted())));

    let sw = style_switch_parts(
        switch()
            .hit_slop(|| touch_hit_slop(31.0, Some(51.0)))
            .focus_visible(apply_focus_ring)
            .accessibility_label(move || Some(a11y_title.get()))
            .checked(checked)
            .on_change(move |next: &bool| on_toggle(*next)),
        true,
    );

    ui_row()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .items_center()
        .child(detail_btn)
        .child(
            view()
                .pr_4()
                .py_2()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(sw),
        )
}

/// Monospace tabular HTTP status code (`Ok`/`Redirect` text-only; errors get subtle tinted capsule).
pub fn ui_status_code(
    label: impl IntoReactive<SharedString>,
    tone: impl Fn() -> StatusTone + Copy + 'static,
) -> View {
    ui_row()
        .h(move || scaled_px(20.0))
        .px(move || {
            px(if status_tone_has_pill(tone()) {
                6.0
            } else {
                0.0
            })
        })
        .rounded(px(RADIUS_SM))
        .bg(move || status_tone_colors(tone()).1)
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            mono(label)
                .text_size(move || scaled_px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(move || status_tone_colors(tone()).0),
        )
}
