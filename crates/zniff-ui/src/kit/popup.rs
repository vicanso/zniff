//! Reusable popover, menu, menu-row, and trigger-pill primitives built on `nsh_base::{popover, menu}`.
//!
//! Example (`popover`):
//! ```ignore
//! ui_popover(open, Placement::Top, Align::End)
//!     .trigger(ui_footer_trigger_pill(move || open.get()).child(control_text(...)))
//!     .child(panel)
//! ```
//! Example (`menu`):
//! ```ignore
//! ui_menu(open, Placement::Bottom, Align::End)
//!     .trigger(trigger_view)
//!     .child(ui_menu_scroll_body(208.0, items))
//! ```

use std::rc::Rc;

#[allow(unused_imports)]
use crate::prelude::*;
use crate::primitives::control_text;

use super::material::InsideModalSurface;
use super::surface::{
    bind_escape_while, bind_popover_dismiss_with, ui_popup_ending_style_for,
    ui_popup_starting_style_for, ui_popup_style_for,
};
use super::tokens::{
    ControlSize, MOTION_PRESS_MS, PRESS_SCALE, RADIUS_MD, RADIUS_SM, TEXT_XS, TRACKING_CAPTION,
    apply_touch_control_chrome, control_height_chrome_px, control_height_px, motion_ms,
    touch_hit_slop,
};

/// Controlled `nsh_base::popover()` with popup chrome, animations, Esc & outside-input dismiss.
pub fn ui_popover(
    open: Signal<bool>,
    placement: Placement,
    align: Align,
) -> nsh_base::PopoverElement {
    ui_popover_with(open, placement, align, |_| {})
}

/// Controlled `nsh_base::popover()` with an extra callback on `OpenChange(next, _)`.
pub fn ui_popover_with(
    open: Signal<bool>,
    placement: Placement,
    align: Align,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::PopoverElement {
    let on_toggle = Rc::new(on_toggle);
    let on_escape = Rc::clone(&on_toggle);
    bind_popover_dismiss_with(open, move || on_escape(false));
    let nested = use_context::<InsideModalSurface>().is_some();
    popover()
        .open(move || Some(open.get()))
        .popup_style(move |s| ui_popup_style_for(s, placement, align, nested))
        .popup_starting_style(move |s| ui_popup_starting_style_for(s, placement, align))
        .popup_ending_style(move |s| ui_popup_ending_style_for(s, placement, align))
        .placement(placement)
        .align(align)
        .offset(px(6.0))
        .margin(px(8.0))
        .on_open_change(move |event: &nsh_base::PopoverEvent| {
            if let nsh_base::PopoverEvent::OpenChange(next, _) = event {
                on_toggle(*next);
                open.set(*next);
            }
        })
}

/// Controlled `nsh_base::menu()` with popup chrome, animations, and `When::Always` Escape handling.
pub fn ui_menu(open: Signal<bool>, placement: Placement, align: Align) -> nsh_base::MenuElement {
    ui_menu_with(open, placement, align, |_| {})
}

/// Controlled `nsh_base::menu()` with an extra callback on `OpenChange(next, _)`.
pub fn ui_menu_with(
    open: Signal<bool>,
    placement: Placement,
    align: Align,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::MenuElement {
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Always,
        move || open.set(false),
    );
    let nested = use_context::<InsideModalSurface>().is_some();
    menu()
        .open(move || Some(open.get()))
        .popup_style(move |s| ui_popup_style_for(s, placement, align, nested))
        .popup_starting_style(move |s| ui_popup_starting_style_for(s, placement, align))
        .popup_ending_style(move |s| ui_popup_ending_style_for(s, placement, align))
        .placement(placement)
        .align(align)
        .offset(px(6.0))
        .margin(px(8.0))
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(next, _) = event {
                on_toggle(*next);
                open.set(*next);
            }
        })
}

/// Bounded auto-height scroll frame for `menu()` / `popover()` item lists.
pub fn ui_menu_scroll_body(width: f32, content: impl IntoElement) -> View {
    view()
        .w(px(width))
        .max_w(move || px((window().width.0 - 16.0).max(160.0)))
        .max_h(move || px((window().height.0 - 96.0).max(160.0)))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 98.0).max(158.0)))
                .child(content),
        )
}

/// Shared base styling for an interactive `nsh_base::menu_item()` row.
pub fn ui_menu_item_base() -> nsh_base::MenuItemElement {
    menu_item()
        .h(move || control_height_px(ControlSize::Md))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .flex_row()
        .items_center()
        .hover(|style| style.bg(bg_control_hover()))
        .active(|style| {
            style.bg(bg_control_active()).scale(move || {
                if reduce_motion() {
                    1.0_f32
                } else {
                    PRESS_SCALE
                }
            })
        })
        .transition()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
}

/// Uppercase/muted section label inside dropdown menus (`More`, `Detail`, `Profile`).
pub fn ui_menu_group_label(zh: &'static str, en: &'static str) -> View {
    view().px_2p5().pt_1().pb_0p5().child(
        text(tr(zh, en))
            .number_of_lines(1)
            .text_size(move || scaled_px(TEXT_XS))
            .letter_spacing(px(TRACKING_CAPTION))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg_muted()),
    )
}

/// 1px horizontal separator inside a menu list.
pub fn ui_menu_divider() -> nsh_base::MenuSeparatorElement {
    menu_separator()
        .w_full()
        .h(px(1.0))
        .my_0p5()
        .bg(border_subtle())
}

/// Standard menu action row with leading icon and label.
pub fn ui_menu_action(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    ui_menu_item_base()
        .on_select(on_select)
        .child(glyph(move || icon, || color(fg_secondary())))
        .child(control_text(label).text_color(fg_secondary()))
}

/// Menu action row with leading icon, expanding label, and right-aligned tabular monospace metadata.
pub fn ui_menu_action_meta(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    meta: impl Fn() -> SharedString + 'static,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    ui_menu_item_base()
        .on_select(on_select)
        .child(glyph(move || icon, || color(fg_secondary())))
        .child(control_text(label).flex_1().text_color(fg_secondary()))
        .child(
            mono(meta)
                .tabular_nums()
                .flex_shrink_0()
                .number_of_lines(1)
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_muted()),
        )
}

/// Menu action row with dynamic `enabled` state, dimmed colors, and right-aligned metadata.
pub fn ui_menu_action_enabled(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    meta: impl Fn() -> SharedString + 'static,
    enabled: impl Fn() -> bool + 'static + Clone,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let (e_off, e_run, e_h, e_a, e_s, e_i, e_t) = (
        enabled.clone(),
        enabled.clone(),
        enabled.clone(),
        enabled.clone(),
        enabled.clone(),
        enabled.clone(),
        enabled,
    );
    menu_item()
        .disabled(move || !e_off())
        .disabled_style(|s| s.opacity(0.45))
        .on_select(move || {
            if e_run() {
                on_select();
            }
        })
        .h(move || control_height_px(ControlSize::Md))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .flex_row()
        .items_center()
        .hover(move |s| {
            let eh = e_h.clone();
            s.bg(move || {
                if eh() {
                    bg_control_hover()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
        })
        .active(move |s| {
            let ea = e_a.clone();
            let es = e_s.clone();
            s.bg(move || {
                if ea() {
                    bg_control_active()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
            .scale(move || {
                if es() && !reduce_motion() {
                    PRESS_SCALE
                } else {
                    1.0_f32
                }
            })
        })
        .transition()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .child(glyph(
            move || icon,
            move || color(if e_i() { fg_secondary() } else { fg_muted() }),
        ))
        .child(
            control_text(label)
                .flex_1()
                .text_color(move || if e_t() { fg_secondary() } else { fg_muted() }),
        )
        .child(
            mono(meta)
                .tabular_nums()
                .flex_shrink_0()
                .number_of_lines(1)
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_muted()),
        )
}

/// Non-interactive menu row container holding a leading icon, label, and inline right-side pills.
pub fn ui_menu_inline_row(icon: Glyph, label: impl IntoReactive<SharedString>) -> View {
    view()
        .h(move || control_height_px(ControlSize::Md))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .flex_row()
        .items_center()
        .child(glyph(move || icon, || color(fg_secondary())))
        .child(control_text(label).flex_1().text_color(fg_secondary()))
}

/// Small 6px circular status indicator dot used inside trigger pills and badges.
pub fn ui_status_dot(color_fn: impl Fn() -> AdaptiveColor + 'static) -> View {
    view().w(px(6.0)).h(px(6.0)).rounded_full().bg(color_fn)
}

fn style_trigger_pill(
    v: View,
    active: impl Fn() -> bool + Copy + 'static,
    rest_border: AdaptiveColor,
    rest_bg: AdaptiveColor,
) -> View {
    v.role(AccessibilityRole::Button)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .border_1()
        .border_color(move || {
            if active() {
                accent_blue_border()
            } else {
                rest_border
            }
        })
        .bg(move || {
            if active() {
                accent_blue_soft()
            } else {
                rest_bg
            }
        })
        .hover(move |s| {
            s.bg(move || {
                if active() {
                    accent_blue_soft_hover()
                } else {
                    bg_control_hover()
                }
            })
        })
        .active(|s| {
            s.bg(bg_control_active()).scale(move || {
                if reduce_motion() {
                    1.0_f32
                } else {
                    PRESS_SCALE
                }
            })
        })
        .transition()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
}

/// Compact footer trigger `View` for `popover().trigger(...)` / `menu().trigger(...)` hosts.
pub fn ui_footer_trigger_pill(active: impl Fn() -> bool + Copy + 'static) -> View {
    style_trigger_pill(
        view()
            .h(move || control_height_chrome_px(ControlSize::Xs))
            .hit_slop(|| touch_hit_slop(control_height_chrome_px(ControlSize::Xs).0, None))
            .px(px(ControlSize::Xs.padding_x()))
            .gap(px(ControlSize::Xs.gap()))
            .rounded(px(RADIUS_SM))
            .style_with(move |s| apply_touch_control_chrome(s, ControlSize::Xs, true)),
        active,
        AdaptiveColor::TRANSPARENT,
        AdaptiveColor::TRANSPARENT,
    )
}

/// Desktop title-bar trigger `View` opting out of `window_drag` for `popover().trigger(...)`.
pub fn ui_toolbar_trigger(active: impl Fn() -> bool + Copy + 'static) -> View {
    style_trigger_pill(
        view()
            .window_drag(false)
            .h(move || control_height_chrome_px(ControlSize::Sm))
            .hit_slop(|| touch_hit_slop(control_height_chrome_px(ControlSize::Sm).0, None))
            .px_2()
            .gap_1()
            .justify_center()
            .rounded(px(RADIUS_MD))
            .style_with(move |s| apply_touch_control_chrome(s, ControlSize::Sm, true)),
        active,
        AdaptiveColor::TRANSPARENT,
        AdaptiveColor::TRANSPARENT,
    )
}

/// Framed bordered control-height trigger `View` for dropdown menus inside popovers and docks.
pub fn ui_control_trigger(active: impl Fn() -> bool + Copy + 'static) -> View {
    style_trigger_pill(
        view()
            .h(move || control_height_px(ControlSize::Sm))
            .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Sm).0, None))
            .px_2p5()
            .gap_1p5()
            .rounded(px(RADIUS_MD))
            .style_with(move |s| apply_touch_control_chrome(s, ControlSize::Sm, true)),
        active,
        border_control(),
        bg_control(),
    )
}

/// Compact pill button for inline menu rows that closes `open` before running `on_press`.
pub fn ui_action_pill(
    open: Signal<bool>,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    super::button::ui_chip_button(
        ControlSize::Xs,
        || false,
        label,
        move || {
            open.set(false);
            on_press();
        },
    )
}

pub fn ui_pick<T>(on: bool, yes: T, no: T) -> T {
    if on { yes } else { no }
}

pub fn ui_sm_text(label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || scaled_px(TEXT_SM))
        .font_weight(UI_WEIGHT_MEDIUM)
}

/// Responsive scroll-bounded popup wrapper for menus and anchored docks.
pub fn ui_scroll_popup(
    width: f32,
    max_h: Option<f32>,
    h_inset: f32,
    v_inset: f32,
    content: impl IntoElement,
) -> View {
    let min_w = if max_h.is_some() { 220.0 } else { 180.0 };
    view()
        .w(px(width))
        .max_w(move || px((window().width.0 - h_inset).clamp(min_w, width.max(min_w))))
        .max_h(move || {
            let avail = window().height.0 - v_inset;
            px(match max_h {
                Some(cap) => avail.clamp(140.0, cap),
                None => avail.max(180.0),
            })
        })
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || {
                    let avail = window().height.0 - v_inset - 2.0;
                    px(match max_h {
                        Some(cap) => avail.clamp(138.0, cap - 2.0),
                        None => avail.max(178.0),
                    })
                })
                .child(content),
        )
}
