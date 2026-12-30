//! Styled interactive button primitives built on `nsh_base::button`.

#[allow(unused_imports)]
use crate::prelude::*;
use crate::primitives::compact_control_text;

use super::tokens::{
    ButtonVariant, ControlSize, MOTION_INSTANT_MS, MOTION_PRESS_MS, PRESS_SCALE, PRESS_SCALE_ICON,
    RADIUS_SM, apply_touch_control_chrome, apply_touch_icon_chrome, apply_touch_row_chrome,
    control_height_px, control_text_px, current_density, motion_ms, touch_hit_slop,
};

fn active_press_scale(scale: f32) -> f32 {
    if reduce_motion() { 1.0 } else { scale }
}

fn button_variant_colors(
    variant: ButtonVariant,
) -> (
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    Option<AdaptiveColor>,
) {
    match variant {
        ButtonVariant::Primary => (
            accent_blue(),
            accent_blue_hover(),
            accent_blue_active(),
            None,
        ),
        ButtonVariant::Secondary => (bg_control(), bg_control_hover(), bg_control_active(), None),
        ButtonVariant::Outline => (
            bg_card(),
            bg_control_hover(),
            bg_control_active(),
            Some(border_control()),
        ),
        ButtonVariant::Ghost => (
            AdaptiveColor::TRANSPARENT,
            bg_control_hover(),
            bg_control_active(),
            None,
        ),
        ButtonVariant::Danger => (
            danger_button_bg(),
            danger_button_hover(),
            danger_button_active(),
            None,
        ),
    }
}

fn style_variant_button(
    base: nsh_base::ButtonElement,
    variant: ButtonVariant,
    press_scale: f32,
) -> nsh_base::ButtonElement {
    let (bg, hover_bg, active_bg, border) = button_variant_colors(variant);
    let is_outline = variant == ButtonVariant::Outline;
    let base = if let Some(border_col) = border {
        base.border(move || {
            px(if current_density().is_touch() {
                0.0
            } else {
                1.0
            })
        })
        .border_color(border_col)
    } else {
        base
    };
    let base = if matches!(
        variant,
        ButtonVariant::Primary | ButtonVariant::Danger | ButtonVariant::Outline
    ) {
        base.style_with(|s| {
            if current_density().is_touch() {
                s.shadow_none()
            } else {
                s.shadow_2xs()
            }
        })
    } else {
        base
    };
    base.bg(move || {
        if is_outline && current_density().is_touch() {
            bg_control()
        } else {
            bg
        }
    })
    .hover(move |s| s.bg(hover_bg))
    .active(move |s| {
        s.bg(active_bg)
            .duration(move || motion_ms(MOTION_PRESS_MS))
            .scale(move || active_press_scale(press_scale))
    })
}

/// Wraps a title-bar interactive control so presses do not trigger window dragging.
pub fn no_drag(child: impl IntoElement) -> View {
    view().window_drag(false).flex_shrink_0().child(child)
}

/// Standard semantic button styled strictly from theme tokens and `ControlSize`.
/// Uses the desktop default arrow cursor (non-link actions never set `Cursor::Pointer`).
pub fn ui_button(variant: ButtonVariant, size: ControlSize) -> nsh_base::ButtonElement {
    let base = nsh_base::button()
        .h(move || control_height_px(size))
        .hit_slop(move || touch_hit_slop(control_height_px(size).0, None))
        .px(px(size.padding_x()))
        .gap(px(size.gap()))
        .rounded(px(size.radius()))
        .style_with(move |s| apply_touch_control_chrome(s, size, true))
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .focus_visible(apply_focus_ring)
        .disabled_style(|s| s.opacity(0.45));

    style_variant_button(base, variant, PRESS_SCALE)
}

/// Square icon-only button whose dimensions lock to `size.height()` (and hit-slop `>= 44pt` on touch).
pub fn ui_icon_button(variant: ButtonVariant, size: ControlSize) -> nsh_base::ButtonElement {
    let base = nsh_base::button()
        .w(move || control_height_px(size))
        .h(move || control_height_px(size))
        .hit_slop(move || {
            let h = control_height_px(size).0;
            touch_hit_slop(h, Some(h))
        })
        .rounded(px(size.radius()))
        .style_with(move |s| apply_touch_icon_chrome(s, size))
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .focus_visible(apply_focus_ring)
        .disabled_style(|s| s.opacity(0.45));

    style_variant_button(base, variant, PRESS_SCALE_ICON)
}

/// Ghost button at rest that switches to accent tint when active or owning an open popup.
pub fn ui_toggle_button(
    size: ControlSize,
    active: impl Fn() -> bool + Copy + 'static,
) -> nsh_base::ButtonElement {
    nsh_base::button()
        .selected(active)
        .h(move || control_height_px(size))
        .hit_slop(move || touch_hit_slop(control_height_px(size).0, None))
        .px(px(size.padding_x()))
        .gap(px(size.gap()))
        .rounded(px(size.radius()))
        .style_with(move |s| apply_touch_control_chrome(s, size, true))
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .border(move || {
            px(if current_density().is_touch() {
                0.0
            } else {
                1.0
            })
        })
        .border_color(move || {
            if active() {
                accent_blue_border()
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .bg(move || {
            if active() {
                accent_blue_soft()
            } else {
                AdaptiveColor::TRANSPARENT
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
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .scale(move || active_press_scale(PRESS_SCALE))
        })
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .focus_visible(apply_focus_ring)
        .disabled_style(|s| s.opacity(0.45))
}

/// Compact pill-shaped `nsh_base::radio()` option for exclusive single-choice `radio_group()` rows.
pub fn ui_radio_pill(
    label: impl IntoReactive<SharedString>,
    checked: impl Fn() -> bool + 'static + Copy,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    radio()
        .checked(checked)
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(move || touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
        .px_2()
        .rounded(px(RADIUS_SM))
        .style_with(move |s| apply_touch_control_chrome(s, ControlSize::Xs, true))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .border(move || {
            px(if current_density().is_touch() {
                0.0
            } else {
                1.0
            })
        })
        .border_color(move || {
            if checked() {
                accent_blue_border()
            } else {
                border_control()
            }
        })
        .bg(move || {
            if checked() {
                accent_blue_soft()
            } else {
                bg_control()
            }
        })
        .hover(|style| {
            style.bg(move || {
                if checked() {
                    accent_blue_soft_hover()
                } else {
                    bg_control_hover()
                }
            })
        })
        .active(|style| {
            style
                .bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .scale(move || active_press_scale(PRESS_SCALE))
        })
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_change(move |next: &bool| {
            if *next {
                on_select();
            }
        })
        .child(
            compact_control_text(label, ControlSize::Xs.text_size())
                .text_size(move || control_text_px(ControlSize::Xs))
                .text_color(move || {
                    if checked() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

const COPY_FEEDBACK_MS: u64 = 1800;
const CONFIRM_TIMEOUT_MS: u64 = 3500;

pub(super) fn toggle_palette(
    on: bool,
    rest_border: AdaptiveColor,
    rest_bg: AdaptiveColor,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if on {
        (
            accent_blue_border(),
            accent_blue_soft(),
            accent_blue_soft_hover(),
            accent_blue_text(),
        )
    } else {
        (rest_border, rest_bg, bg_control_hover(), fg_secondary())
    }
}

fn danger_palette(armed: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if armed {
        (status_err_fg(), status_err_bg(), status_err_fg())
    } else if current_density().is_touch() {
        (AdaptiveColor::TRANSPARENT, bg_control(), fg_secondary())
    } else {
        (border_control(), bg_card(), fg_secondary())
    }
}

/// Compact `ControlSize::Xs` pill button with active accent tint and keyboard focus ring.
pub fn ui_pill_button(
    label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + 'static + Copy,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_chip_button(ControlSize::Xs, active, label, on_press)
}

/// Toggleable chip/pill button parameterized by [`ControlSize`].
pub fn ui_chip_button(
    size: ControlSize,
    active: impl Fn() -> bool + 'static + Copy,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .selected(active)
        .h(move || control_height_px(size))
        .hit_slop(move || touch_hit_slop(control_height_px(size).0, None))
        .px(px(size.padding_x()))
        .gap(px(size.gap()))
        .rounded(px(size.radius()))
        .style_with(move |s| apply_touch_control_chrome(s, size, true))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .border(move || {
            px(if current_density().is_touch() {
                0.0
            } else {
                1.0
            })
        })
        .border_color(move || toggle_palette(active(), border_control(), bg_control()).0)
        .bg(move || toggle_palette(active(), border_control(), bg_control()).1)
        .hover(move |s| s.bg(move || toggle_palette(active(), border_control(), bg_control()).2))
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .scale(move || active_press_scale(PRESS_SCALE))
        })
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| on_press())
        .child(
            compact_control_text(label, size.text_size())
                .text_size(move || control_text_px(size))
                .text_color(move || toggle_palette(active(), border_control(), bg_control()).3),
        )
}

/// Full-width selectable row button for lists, settings navigation, and popovers.
pub fn ui_row_button(
    selected: impl Fn() -> bool + 'static + Copy,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let rest_b = AdaptiveColor::TRANSPARENT;
    let rest_bg = AdaptiveColor::TRANSPARENT;
    button()
        .selected(selected)
        .w_full()
        .px_2p5()
        .py_1p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .style_with(apply_touch_row_chrome)
        .flex_row()
        .items_center()
        .justify_between()
        .border_1()
        .border_color(move || toggle_palette(selected(), rest_b, rest_bg).0)
        .bg(move || toggle_palette(selected(), rest_b, rest_bg).1)
        .hover(move |s| s.bg(move || toggle_palette(selected(), rest_b, rest_bg).2))
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .scale(move || active_press_scale(PRESS_SCALE))
        })
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| on_press())
}

/// Copy action button bound to an external `done` signal (`✓ 已复制` / `✓ Copied`).
pub fn ui_copy_button(
    size: ControlSize,
    variant: ButtonVariant,
    done: Signal<bool>,
    label_zh: &'static str,
    label_en: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_button(variant, size)
        .accessibility_label(tr_opt(label_zh, label_en))
        .on_press(on_press)
        .child(
            compact_control_text(
                move || -> SharedString {
                    let (zh, en) = if done.get() {
                        ("✓ 已复制", "✓ Copied")
                    } else {
                        (label_zh, label_en)
                    };
                    t(ui_lang(langs), zh, en).into()
                },
                size.text_size(),
            )
            .text_size(move || control_text_px(size))
            .text_color(move || {
                if done.get() {
                    status_ok_fg()
                } else {
                    fg_secondary()
                }
            }),
        )
}

/// Self-managed copy button calling `set_clipboard(get_text())` with 1.8s `✓` feedback.
pub fn ui_timed_copy_button(
    size: ControlSize,
    variant: ButtonVariant,
    label_zh: &'static str,
    label_en: &'static str,
    get_text: impl Fn() -> String + 'static,
) -> impl IntoElement {
    let done = signal(false);
    let timer = stored(None::<Spawned<()>>);
    ui_copy_button(size, variant, done, label_zh, label_en, move || {
        set_clipboard(get_text());
        done.set(true);
        timer.replace(Some(set_timeout(
            Duration::from_millis(COPY_FEEDBACK_MS),
            move || done.set(false),
        )));
    })
}

/// Destructive 2-step confirmation button driven by an external `armed` predicate.
pub fn ui_confirm_danger_button(
    size: ControlSize,
    armed: impl Fn() -> bool + Copy + 'static,
    idle_label: impl IntoReactive<SharedString>,
    confirm_label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let idle_rx = idle_label.into_reactive();
    let confirm_rx = confirm_label.into_reactive();
    ui_button(ButtonVariant::Outline, size)
        .border_color(move || danger_palette(armed()).0)
        .bg(move || danger_palette(armed()).1)
        .on_press(on_press)
        .child(
            compact_control_text(
                move || {
                    if armed() {
                        confirm_rx.get()
                    } else {
                        idle_rx.get()
                    }
                },
                size.text_size(),
            )
            .text_size(move || control_text_px(size))
            .text_color(move || danger_palette(armed()).2),
        )
}

/// Self-managed 2-step timed destructive button (3.5s confirmation window, `wasm32`-safe).
pub fn ui_timed_confirm_danger_button(
    size: ControlSize,
    idle_label: impl IntoReactive<SharedString>,
    confirm_label: impl IntoReactive<SharedString>,
    on_confirm: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let confirm = signal(false);
    let timer = stored(None::<Spawned<()>>);
    ui_confirm_danger_button(
        size,
        move || confirm.get(),
        idle_label,
        confirm_label,
        move || {
            if confirm.get_untracked() {
                timer.replace(None);
                confirm.set(false);
                on_confirm();
            } else {
                confirm.set(true);
                timer.replace(Some(set_timeout(
                    Duration::from_millis(CONFIRM_TIMEOUT_MS),
                    move || confirm.set(false),
                )));
            }
        },
    )
}
