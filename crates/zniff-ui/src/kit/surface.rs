//! Shared overlay surfaces, section headers, hairlines, and semantic badges.

#[allow(unused_imports)]
use crate::prelude::*;

use nsh_core::element::StyleRefinement;

use super::material::{
    InsideModalSurface, MaterialTier, apply_floating_surface, style_floating_material,
};
use super::tokens::{
    BadgeTone, ControlSize, Density, MOTION_EXIT_MS, MOTION_FAST_MS, MOTION_INSTANT_MS,
    MOTION_PRESS_MS, PRESS_SCALE_ICON, RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, TEXT_SM,
    TEXT_XS, TOUCH_ROW_MIN_PT, TypeRole, apple_spring_layout, apple_spring_smooth,
    apple_spring_snappy, apply_type_role, control_height_px, current_density, motion_ms,
    touch_hit_slop,
};

fn apple_ease_timing(duration_ms: f32) -> KeyframeTiming {
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = duration_ms;
    timing.easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);
    timing
}

fn apple_exit_timing(duration_ms: f32) -> KeyframeTiming {
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = duration_ms;
    timing.easing = Easing::Bezier(0.32, 0.0, 0.67, 1.0);
    timing
}

/// Motion handle provided by `ui_modal_shell` so `ui_modal_card` shares interruptible enter/exit state.
#[derive(Clone, Copy)]
pub struct ModalCardMotion(pub Motion);

pub(super) fn modal_backdrop_enter_spec() -> MotionSpec {
    MotionSpec::new(apple_ease_timing(MOTION_FAST_MS))
        .spring(apple_spring_snappy())
        .values(MotionChannel::Opacity, [0.0, 1.0])
}

pub(super) fn modal_backdrop_exit_spec() -> MotionSpec {
    MotionSpec::new(apple_exit_timing(MOTION_EXIT_MS))
        .spring(Spring::new(420.0))
        .values(MotionChannel::Opacity, [1.0, 0.0])
}

pub(super) fn modal_card_enter_spec() -> MotionSpec {
    let spec = MotionSpec::new(apple_ease_timing(MOTION_FAST_MS))
        .values(MotionChannel::Opacity, [0.0, 1.0]);
    if reduce_motion() {
        spec
    } else {
        spec.spring(apple_spring_smooth())
            .values(MotionChannel::Scale, [0.97, 1.0])
            .values(MotionChannel::TranslateY, [6.0, 0.0])
    }
}

pub(super) fn modal_card_exit_spec() -> MotionSpec {
    let spec = MotionSpec::new(apple_exit_timing(MOTION_EXIT_MS))
        .values(MotionChannel::Opacity, [1.0, 0.0]);
    if reduce_motion() {
        spec
    } else {
        spec.spring(Spring::new(420.0))
            .values(MotionChannel::Scale, [1.0, 0.97])
            .values(MotionChannel::TranslateY, [0.0, 6.0])
    }
}

/// Modal backdrop scrim driven by a caller-owned `Motion` handle (used by `ui_modal_shell`).
pub fn ui_modal_backdrop_with(fade: Motion, on_close: impl Fn() + 'static) -> View {
    view()
        .absolute()
        .inset_0()
        .bg(backdrop_scrim())
        .focusable(false)
        .accessibility_elements_hidden(true)
        .bind_motion(&fade)
        .on_press(on_close)
}

/// Modal backdrop scrim chrome paired inside `nsh_base::dialog()` that dismisses on press.
/// Hidden from assistive technology and keyboard focus so it never exposes an unnamed
/// `role="button"` backdrop node while keeping pointer click-to-dismiss active.
pub fn ui_modal_backdrop(on_close: impl Fn() + 'static) -> View {
    let fade = motion().entering(modal_backdrop_enter_spec());
    ui_modal_backdrop_with(fade, on_close)
}

/// Applies cross-platform accessible label and (on native targets) explicit `Textbox` role
/// to an `nsh_core::Input`. On `wasm32`, `nsh.js` renders a native `<input>`/`<textarea>`
/// inside the wrapper and projects `aria-label` onto the field; adding `role="textbox"` on
/// the outer wrapper would create nested textbox nodes.
pub fn ui_input_a11y(field: Input, label: impl IntoReactive<SharedString> + 'static) -> Input {
    let field = field.label(label);
    #[cfg(not(target_arch = "wasm32"))]
    let field = field.role(AccessibilityRole::Textbox);
    field
}

/// Modal card surface chrome hosted inside `nsh_base::dialog()`.
pub fn ui_modal_card() -> View {
    let reveal = match use_context::<ModalCardMotion>() {
        Some(ModalCardMotion(m)) => m,
        None => motion().entering(modal_card_enter_spec()),
    };
    apply_floating_surface(
        view()
            .flex_col()
            .overflow_hidden()
            .rounded(px(RADIUS_XL))
            .border_1()
            .shadow_2xl()
            .bind_motion(&reveal),
        MaterialTier::Modal,
        false,
    )
}

/// Shared accessible icon close button for modal dialog headers (`24pt` compact, `28pt` drawn + `44pt` hit-slop touch).
pub fn ui_modal_close_button(on_close: impl Fn() + 'static) -> impl IntoElement {
    let close_size = || {
        if current_density().is_touch() {
            control_height_px(ControlSize::Xs)
        } else {
            px(24.0)
        }
    };
    button()
        .w(close_size)
        .h(close_size)
        .hit_slop(|| {
            let h = control_height_px(ControlSize::Xs).0;
            touch_hit_slop(h, Some(h))
        })
        .rounded(px(RADIUS_MD))
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full().bg(bg_control())
            } else {
                s
            }
        })
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| {
            s.bg(bg_control_active())
                .duration(move || motion_ms(MOTION_PRESS_MS))
                .scale(move || {
                    if reduce_motion() {
                        1.0
                    } else {
                        PRESS_SCALE_ICON
                    }
                })
        })
        .transition()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt("关闭", "Close"))
        .on_press(move |_: &()| on_close())
        .child(glyph_px(12.0, || Glyph::Close, || color(fg_muted())))
}

/// Drawn geometry metrics for [`nsh_base::switch()`] track and thumb across [`Density`] tiers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SwitchMetrics {
    pub track_w: f32,
    pub track_h: f32,
    pub thumb: f32,
    pub pad: f32,
    pub travel: f32,
}

/// Returns switch track/thumb/travel dimensions in points (`28×16` Compact, `51×31` Touch UISwitch).
pub(crate) const fn switch_metrics(density: Density) -> SwitchMetrics {
    match density {
        Density::Compact => SwitchMetrics {
            track_w: 28.0,
            track_h: 16.0,
            thumb: 12.0,
            pad: 2.0,
            travel: 12.0,
        },
        Density::Touch => SwitchMetrics {
            track_w: 51.0,
            track_h: 31.0,
            thumb: 27.0,
            pad: 2.0,
            travel: 20.0,
        },
    }
}

/// Shared track and animated thumb styling for `nsh_base::switch()`.
///
/// When `touch_aware` is `true`, dimensions adapt reactively to [`current_density()`] (`51×31` on
/// Touch, `28×16` on Compact); otherwise stays locked to `28×16` Compact geometry.
pub(super) fn style_switch_parts(
    sw: nsh_base::SwitchElement,
    touch_aware: bool,
) -> nsh_base::SwitchElement {
    let metrics = move || {
        switch_metrics(if touch_aware {
            current_density()
        } else {
            Density::Compact
        })
    };
    let thumb = move |s: StyleRefinement| {
        s.w(move || px(metrics().thumb))
            .h(move || px(metrics().thumb))
            .rounded_full()
            .bg(switch_thumb())
            .shadow_xs()
            .checked(move |c| {
                c.translate_x(move || -> nsh_core::geometry::DefiniteLength {
                    px(metrics().travel).into()
                })
            })
            .transition_transform()
            .ease_spring(apple_spring_snappy())
    };
    sw.track_style(move |s| {
        s.w(move || px(metrics().track_w))
            .h(move || px(metrics().track_h))
            .p(move || px(metrics().pad))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .rounded_full()
            .bg(switch_track_off())
            .checked(|c| c.bg(accent_blue()))
            .transition_colors()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
    })
    .thumb_style(thumb)
}

fn switch_row_base(
    checked: impl Fn() -> bool + 'static,
    on_toggle: impl Fn(bool) + 'static,
) -> nsh_base::SwitchElement {
    style_switch_parts(
        switch()
            .w_full()
            .min_h(move || {
                if current_density().is_touch() {
                    scaled_px(TOUCH_ROW_MIN_PT)
                } else {
                    control_height_px(ControlSize::Md)
                }
            })
            .gap_2p5()
            .items_center()
            .style_with(|s| {
                if current_density().is_touch() {
                    s.flex_row_reverse()
                        .justify_between()
                        .px_4()
                        .py_2p5()
                        .rounded(px(0.0))
                } else {
                    s.flex_row().px_2p5().py_1().rounded(px(RADIUS_MD))
                }
            })
            .hover(|s| {
                s.bg(move || {
                    if current_density().is_touch() {
                        AdaptiveColor::TRANSPARENT
                    } else {
                        bg_control_hover()
                    }
                })
            })
            .active(|s| {
                s.bg(move || {
                    if current_density().is_touch() {
                        bg_cell_pressed()
                    } else {
                        bg_control_active()
                    }
                })
            })
            .transition_colors()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .focus_visible(apply_focus_ring)
            .checked(checked)
            .on_change(move |next: &bool| on_toggle(*next)),
        true,
    )
}

/// Full-width semantic toggle switch row built on `nsh_base::switch()`.
pub fn ui_switch_row(
    label: impl IntoReactive<SharedString>,
    checked: impl Fn() -> bool + 'static + Clone,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let checked_text = checked.clone();
    switch_row_base(checked, on_toggle).child(
        apply_type_role(text(label), TypeRole::Body)
            .flex_1()
            .min_w(px(0.0))
            .text_color(move || {
                if current_density().is_touch() || checked_text() {
                    fg_primary()
                } else {
                    fg_secondary()
                }
            }),
    )
}

/// Full-width toggle switch row with a muted secondary or monospace subtitle line.
pub fn ui_switch_row_subtitle(
    label: impl IntoReactive<SharedString>,
    subtitle: impl IntoReactive<SharedString>,
    mono_subtitle: bool,
    checked: impl Fn() -> bool + 'static + Clone,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let sub = if mono_subtitle {
        apply_type_role(crate::font::mono(subtitle), TypeRole::Mono)
    } else {
        apply_type_role(text(subtitle), TypeRole::Caption)
    }
    .text_color(fg_muted());
    switch_row_base(checked, on_toggle).child(
        ui_col()
            .flex_1()
            .min_w(px(0.0))
            .gap_0p5()
            .child(apply_type_role(text(label), TypeRole::Body).text_color(fg_primary()))
            .child(sub),
    )
}

fn apply_popup_origin(s: StyleRefinement, placement: Placement, align: Align) -> StyleRefinement {
    match (placement, align) {
        (Placement::Bottom, Align::Start) => s.origin_top_left(),
        (Placement::Bottom, Align::Center) => s.origin_top(),
        (Placement::Bottom, Align::End) => s.origin_top_right(),
        (Placement::Top, Align::Start) => s.origin_bottom_left(),
        (Placement::Top, Align::Center) => s.origin_bottom(),
        (Placement::Top, Align::End) => s.origin_bottom_right(),
        (Placement::Left, Align::Start) => s.origin_top_right(),
        (Placement::Left, Align::Center) => s.origin_right(),
        (Placement::Left, Align::End) => s.origin_bottom_right(),
        (Placement::Right, Align::Start) => s.origin_top_left(),
        (Placement::Right, Align::Center) => s.origin_left(),
        (Placement::Right, Align::End) => s.origin_bottom_left(),
    }
}

fn popup_entry_offset(placement: Placement) -> (f32, f32) {
    match placement {
        Placement::Bottom => (0.0, -5.0),
        Placement::Top => (0.0, 5.0),
        Placement::Left => (5.0, 0.0),
        Placement::Right => (-5.0, 0.0),
    }
}

/// Anchored popup container treatment honoring `(placement, align)`, `MaterialTier::Popover`,
/// and modal anti-stacking (`nested_in_modal`).
pub fn ui_popup_style_for(
    s: StyleRefinement,
    placement: Placement,
    align: Align,
    nested_in_modal: bool,
) -> StyleRefinement {
    let s = style_floating_material(s, MaterialTier::Popover, nested_in_modal)
        .rounded(px(RADIUS_LG))
        .border_1()
        .shadow_xl()
        .overflow_hidden()
        .transition()
        .ease_spring(apple_spring_snappy());
    apply_popup_origin(s, placement, align)
}

/// Edge-anchored starting style (`scale(0.96)` + `5pt` directional nudge toward trigger).
pub fn ui_popup_starting_style_for(
    s: StyleRefinement,
    placement: Placement,
    align: Align,
) -> StyleRefinement {
    if reduce_motion() {
        s
    } else {
        let (dx, dy) = popup_entry_offset(placement);
        apply_popup_origin(s, placement, align)
            .opacity(0.0_f32)
            .scale(0.96_f32)
            .translate_x(px(dx))
            .translate_y(px(dy))
    }
}

/// Edge-anchored fast symmetric exit style (`110ms` toward trigger).
pub fn ui_popup_ending_style_for(
    s: StyleRefinement,
    placement: Placement,
    align: Align,
) -> StyleRefinement {
    if reduce_motion() {
        s
    } else {
        let (dx, dy) = popup_entry_offset(placement);
        apply_popup_origin(s, placement, align)
            .opacity(0.0_f32)
            .scale(0.96_f32)
            .translate_x(px(dx))
            .translate_y(px(dy))
            .duration(motion_ms(MOTION_EXIT_MS))
            .ease_bezier(0.32, 0.0, 0.67, 1.0)
    }
}

/// Handle passed via context so toolbar/command actions can trigger scoped layout animation on the workspace container.
#[derive(Clone, Copy)]
pub struct SidebarLayoutRef(pub ElementRef);

impl SidebarLayoutRef {
    pub fn animate(self) {
        if !reduce_motion() {
            self.0
                .animate_layout(nsh_core::LayoutTransition::spring(apple_spring_layout()));
        }
    }
}

/// Smooth 60fps pulse keyframe animation shared by skeleton loaders and live status dots.
pub fn ui_pulse_animation(duration_ms: f32) -> KeyframeAnimation {
    KeyframeAnimation::new(Keyframes::Pulse)
        .duration(duration_ms)
        .easing([0.4, 0.0, 0.6, 1.0])
        .frame_rate(60.0)
}

/// Rotating disclosure chevron (`0°` collapsed → `90°` expanded) honoring reduced motion.
pub fn ui_rotating_chevron(
    size: f32,
    open: impl Fn() -> bool + Copy + 'static,
    fill: impl Fn() -> Hsla + Copy + 'static,
) -> View {
    view()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rotate(move || if open() { deg(90.0) } else { deg(0.0) })
        .transition_transform()
        .ease_spring(apple_spring_snappy())
        .child(glyph_px(size, || Glyph::ChevronRight, fill))
}

/// Shared surface for anchored tooltips.
pub fn ui_tooltip_surface(content: impl IntoElement) -> View {
    let nested = use_context::<InsideModalSurface>().is_some();
    apply_floating_surface(
        view()
            .max_w(px(420.0))
            .px_2p5()
            .py_1p5()
            .rounded(px(RADIUS_MD))
            .border_1()
            .shadow_sm()
            .child(content),
        MaterialTier::Tooltip,
        nested,
    )
}

/// Semantic section heading inside panels and popovers.
pub fn ui_section_header(title: impl IntoReactive<SharedString>) -> Text {
    apply_type_role(text(title), TypeRole::Heading).text_color(fg_primary())
}

/// Single 1px horizontal divider owned by the enclosing container.
pub fn ui_divider() -> View {
    view().w_full().h(px(1.0)).bg(border_subtle())
}

/// Semantic background and foreground colors for a [`BadgeTone`].
pub(super) fn badge_tone_colors(tone: BadgeTone) -> (AdaptiveColor, AdaptiveColor) {
    match tone {
        BadgeTone::Neutral => (bg_control(), fg_secondary()),
        BadgeTone::Accent => (accent_blue_soft(), accent_blue_text()),
        BadgeTone::Ok => (status_ok_bg(), status_ok_fg()),
        BadgeTone::Warn => (status_warn_bg(), status_warn_fg()),
        BadgeTone::Err => (status_err_bg(), status_err_fg()),
    }
}

/// Compact semantic badge with restrained neutral or status coloring.
pub fn ui_badge(label: impl IntoReactive<SharedString>, tone: BadgeTone) -> View {
    let (bg, fg) = badge_tone_colors(tone);
    view()
        .px_1p5()
        .py(px(1.0))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .bg(bg)
        .child(
            text(label)
                .number_of_lines(1)
                .text_size(move || scaled_px(TEXT_XS))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg),
        )
}

/// Broadcast handle that asks all mounted toolbar/footer popovers to close when focus enters an
/// outside native input/editor (whose mouse-down events AppKit consumes before `on_press_outside`).
#[derive(Clone, Copy)]
pub struct PopoverDismiss(Signal<u64>);

impl PopoverDismiss {
    /// Dismisses any currently open popover listening on this bus.
    pub fn dismiss(self) {
        self.0.update(|n| *n = n.wrapping_add(1));
    }
}

/// While `active` holds, Escape runs `on_escape`. Registered when it opens, so the
/// newest overlay wins over older ones and over the root-level Escape binding.
pub fn bind_escape_while(
    active: impl Fn() -> bool + 'static,
    when: nsh_core::keymap::When,
    on_escape: impl Fn() + Clone + 'static,
) {
    let active = computed(active);
    effect(move || {
        if !active.get() {
            return;
        }
        let on_escape = on_escape.clone();
        on_key_with(
            "escape",
            KeyOptions {
                when,
                ..KeyOptions::default()
            },
            move |_| on_escape(),
        );
    });
}

/// Provides the root-level [`PopoverDismiss`] bus to descendant UI components.
pub fn provide_popover_dismiss() -> PopoverDismiss {
    let handle = PopoverDismiss(signal(0));
    provide_context(handle);
    handle
}

/// Returns the root [`PopoverDismiss`] bus when mounted under [`App`], or `None` in isolated tests.
pub fn popover_dismiss_context() -> Option<PopoverDismiss> {
    use_context::<PopoverDismiss>()
}

/// Connects a popover's `open` signal to the outside-input dismiss bus and clears any previously
/// focused workspace input when opening so clicking back into that input triggers `on_focus_in`.
pub fn bind_popover_dismiss(open: Signal<bool>) {
    let was_open = Cell::new(open.get_untracked());
    effect(move || {
        let now = open.get();
        if now && !was_open.replace(true) {
            dismiss_keyboard();
        } else if !now {
            was_open.set(false);
        }
    });
    if let Some(PopoverDismiss(rev)) = popover_dismiss_context() {
        let seen = Cell::new(rev.get_untracked());
        effect(move || {
            let cur = rev.get();
            if cur != seen.replace(cur) && open.get_untracked() {
                untracked(|| open.set(false));
            }
        });
    }
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Always,
        move || open.set(false),
    );
}

/// Releases keyboard focus from any active `editor()` or native `input()` on
/// pointer-down (`TouchPhase::Start`) without installing a `Press` handler
/// (keeping text drag-selection slop at 3px and preserving the I-beam cursor).
///
/// Never wrap an `editor()` or `input()` inside this helper.
pub fn dismiss_keyboard_on_touch<T: Interactive>(el: T) -> T {
    el.on_touch(|e: &nsh_core::TouchEvent| {
        if e.phase == nsh_core::TouchPhase::Start {
            dismiss_keyboard();
        }
    })
}

/// Standalone selectable leaf `Text` (`select_text()` for cross-platform
/// selection including Windows 11, plus pointer-down keyboard dismissal so
/// focused `editor()` carets/shortcuts never hijack `Cmd+C`/`Ctrl+C`).
pub fn ui_selectable_text(t: Text) -> Text {
    dismiss_keyboard_on_touch(t.select_text())
}

/// Multi-text selectable container `View` with cross-line browser-like selection
/// and pointer-down / selection-change keyboard dismissal.
///
/// Put `.select_text()` on leaf `Text` children inside it; never wrap `editor()`,
/// `input()`, or action buttons inside it.
pub fn ui_selectable_area(v: View) -> View {
    dismiss_keyboard_on_touch(v.selectable(true)).on_text_selection_change(
        |e: &TextSelectionEvent| {
            if !e.text.is_empty() {
                dismiss_keyboard();
            }
        },
    )
}

pub fn ui_row() -> View {
    view().flex_row().items_center()
}

pub fn ui_row_between() -> View {
    ui_row().w_full().justify_between().gap_2()
}

pub fn ui_col() -> View {
    view().flex_col()
}

pub fn ui_xs(label: impl IntoReactive<SharedString>) -> Text {
    text(label).text_size(move || scaled_px(TEXT_XS))
}

pub fn ui_muted_xs(label: impl IntoReactive<SharedString>) -> Text {
    ui_xs(label).text_color(fg_muted())
}

pub fn ui_mono_xs(label: impl IntoReactive<SharedString>) -> Text {
    mono(label)
        .number_of_lines(1)
        .text_size(move || scaled_px(TEXT_XS))
}

/// Anchored tooltip shell tuned so macOS `PopupPanel` shadow + motion margins (`<= 18pt`
/// for `.shadow_sm()`) stay strictly inside `margin(20pt)` and never clamp against the
/// menu bar or Dock (which would shift `PopupHost` pointer coordinates and loop hover).
pub fn ui_tooltip_box(content: impl IntoElement) -> nsh_base::TooltipElement {
    tooltip()
        .placement(Placement::Bottom)
        .offset(px(6.0))
        .margin(px(20.0))
        .child(ui_tooltip_surface(content))
}

pub fn ui_tooltip(label: impl IntoReactive<SharedString>) -> nsh_base::TooltipElement {
    ui_tooltip_box(
        text(label)
            .text_size(move || scaled_px(TEXT_SM))
            .line_height(move || scaled_px(18.0))
            .text_color(fg_primary()),
    )
}

pub fn ui_tooltip_disabled(
    disabled: impl Fn() -> bool + 'static,
    label: impl IntoReactive<SharedString>,
) -> nsh_base::TooltipElement {
    ui_tooltip(label).disabled(disabled)
}

/// Section card surface adapting corner radius and padding for grouped settings and inspector blocks.
pub fn ui_section_card() -> View {
    super::controls::ui_card().gap_2()
}

/// Compact monospace status/protocol pill styled with reactive semantic colors.
pub fn ui_status_pill(
    label: impl IntoReactive<SharedString>,
    fg: impl Fn() -> AdaptiveColor + Copy + 'static,
    bg: impl Fn() -> AdaptiveColor + Copy + 'static,
) -> View {
    ui_row()
        .h(move || {
            scaled_px(if current_density().is_touch() {
                24.0
            } else {
                20.0
            })
        })
        .px_2()
        .rounded(px(RADIUS_SM))
        .bg(bg)
        .child(
            mono(label)
                .text_size(move || {
                    scaled_px(if current_density().is_touch() {
                        11.5
                    } else {
                        11.0
                    })
                })
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(fg),
        )
}

/// Key/value metadata row adapting row height cleanly across compact and touch densities.
pub fn ui_kv_text_row(
    key: impl IntoReactive<SharedString>,
    val: impl IntoReactive<SharedString>,
) -> View {
    ui_row_between()
        .w_full()
        .min_h(move || {
            scaled_px(if current_density().is_touch() {
                28.0
            } else {
                22.0
            })
        })
        .gap_2()
        .child(
            text(key)
                .text_size(move || {
                    scaled_px(if current_density().is_touch() {
                        12.5
                    } else {
                        TEXT_SM
                    })
                })
                .text_color(fg_muted()),
        )
        .child(
            mono(val)
                .flex_1()
                .min_w(px(0.0))
                .text_right()
                .number_of_lines(2)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(move || {
                    scaled_px(if current_density().is_touch() {
                        12.5
                    } else {
                        TEXT_SM
                    })
                })
                .text_color(fg_primary()),
        )
}
