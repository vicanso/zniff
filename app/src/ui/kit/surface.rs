//! Shared overlay surfaces, section headers, hairlines, and semantic badges.

#[allow(unused_imports)]
use super::super::*;

use nsh_core::element::StyleRefinement;

use super::tokens::{
    BadgeTone, ControlSize, MOTION_EXIT_MS, MOTION_FAST_MS, MOTION_INSTANT_MS, MOTION_PRESS_MS,
    PRESS_SCALE_ICON, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_MD, TEXT_SM, TEXT_XS, motion_ms,
};

fn apple_ease_timing(duration_ms: f32) -> KeyframeTiming {
    let mut timing = KeyframeTiming::default();
    timing.duration_ms = duration_ms;
    timing.easing = Easing::Bezier(0.22, 1.0, 0.36, 1.0);
    timing
}

/// Modal backdrop scrim chrome paired inside `nsh_base::dialog()` that dismisses on press.
/// Hidden from assistive technology and keyboard focus so it never exposes an unnamed
/// `role="button"` backdrop node while keeping pointer click-to-dismiss active.
#[allow(dead_code)]
pub(crate) fn ui_modal_backdrop(on_close: impl Fn() + 'static) -> View {
    let fade = motion().entering(
        MotionSpec::new(apple_ease_timing(MOTION_FAST_MS))
            .values(MotionChannel::Opacity, [0.0, 1.0]),
    );
    view()
        .absolute()
        .inset_0()
        .bg(backdrop_scrim())
        .focusable(false)
        .accessibility_elements_hidden(true)
        .bind_motion(&fade)
        .on_press(on_close)
}

/// Applies cross-platform accessible label and (on native targets) explicit `Textbox` role
/// to an `nsh_core::Input`. On `wasm32`, `nsh.js` renders a native `<input>`/`<textarea>`
/// inside the wrapper and projects `aria-label` onto the field; adding `role="textbox"` on
/// the outer wrapper would create nested textbox nodes.
#[allow(dead_code)]
pub(crate) fn ui_input_a11y(
    field: Input,
    label: impl IntoReactive<SharedString> + 'static,
) -> Input {
    let field = field.label(label);
    #[cfg(not(target_arch = "wasm32"))]
    let field = field.role(AccessibilityRole::Textbox);
    field
}

/// Modal card surface chrome hosted inside `nsh_base::dialog()`.
#[allow(dead_code)]
pub(crate) fn ui_modal_card() -> View {
    let spec = MotionSpec::new(apple_ease_timing(MOTION_FAST_MS))
        .values(MotionChannel::Opacity, [0.0, 1.0]);
    let spec = if reduce_motion() {
        spec
    } else {
        spec.values(MotionChannel::Scale, [0.97, 1.0])
            .values(MotionChannel::TranslateY, [4.0, 0.0])
    };
    let reveal = motion().entering(spec);
    view()
        .flex_col()
        .overflow_hidden()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .shadow_lg()
        .bind_motion(&reveal)
}

/// Shared accessible icon close button for modal dialog headers.
#[allow(dead_code)]
pub(crate) fn ui_modal_close_button(on_close: impl Fn() + 'static) -> impl IntoElement {
    button()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(RADIUS_MD))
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

/// Shared `28x16` compact track and `12x12` animated thumb styling for `nsh_base::switch()`.
pub(super) fn style_compact_switch(sw: nsh_base::SwitchElement) -> nsh_base::SwitchElement {
    let thumb = |s: StyleRefinement| {
        s.w(px(12.0))
            .h(px(12.0))
            .rounded_full()
            .bg(switch_thumb())
            .checked(|c| c.translate_x(px(12.0)))
            .transition_transform()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
    };
    sw.track_style(|s| {
        s.w(px(28.0))
            .h(px(16.0))
            .p(px(2.0))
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

/// Full-width semantic toggle switch row built on `nsh_base::switch()`.
#[allow(dead_code)]
pub(crate) fn ui_switch_row(
    label: impl IntoReactive<SharedString>,
    checked: impl Fn() -> bool + 'static + Clone,
    on_toggle: impl Fn(bool) + 'static,
) -> impl IntoElement {
    let checked_text = checked.clone();
    style_compact_switch(
        switch()
            .w_full()
            .min_h(px(ControlSize::Md.height()))
            .px_2p5()
            .py_1()
            .gap_2p5()
            .rounded(px(RADIUS_MD))
            .flex_row()
            .items_center()
            .hover(|s| s.bg(bg_control_hover()))
            .active(|s| s.bg(bg_control_active()))
            .transition_colors()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_bezier(0.22, 1.0, 0.36, 1.0)
            .focus_visible(apply_focus_ring)
            .checked(checked)
            .on_change(move |next: &bool| on_toggle(*next)),
    )
    .child(
        text(label)
            .flex_1()
            .min_w(px(0.0))
            .text_size(px(TEXT_SM))
            .text_color(move || {
                if checked_text() {
                    fg_primary()
                } else {
                    fg_secondary()
                }
            }),
    )
}

/// Shared popup container treatment for every `Popover` and `Menu`.
#[allow(dead_code)]
pub(crate) fn ui_popup_style(s: StyleRefinement) -> StyleRefinement {
    s.rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .shadow_lg()
        .overflow_hidden()
        .transition()
        .duration(move || motion_ms(MOTION_FAST_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
}

/// Shared popup reveal starting state honoring reduced-motion preferences.
#[allow(dead_code)]
pub(crate) fn ui_popup_starting_style(s: StyleRefinement) -> StyleRefinement {
    if reduce_motion() {
        s
    } else {
        s.opacity(0.0).scale(0.97)
    }
}

/// Shared popup dismissal ending state (faster than entrance, no-op under reduced motion).
#[allow(dead_code)]
pub(crate) fn ui_popup_ending_style(s: StyleRefinement) -> StyleRefinement {
    if reduce_motion() {
        s
    } else {
        s.opacity(0.0)
            .scale(0.97)
            .duration(MOTION_EXIT_MS)
            .ease_bezier(0.32, 0.0, 0.67, 1.0)
    }
}

/// Handle passed via context so toolbar/command actions can trigger scoped layout animation on the workspace container.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct SidebarLayoutRef(pub(crate) ElementRef);

impl SidebarLayoutRef {
    #[allow(dead_code)]
    pub(crate) fn animate(self) {
        if !reduce_motion() {
            self.0.animate_layout(nsh_core::LayoutTransition::new(
                nsh_core::LayoutCurve::bezier(0.22, 1.0, 0.36, 1.0),
                MOTION_FAST_MS,
            ));
        }
    }
}

/// Smooth 60fps pulse keyframe animation shared by skeleton loaders and live status dots.
#[allow(dead_code)]
pub(crate) fn ui_pulse_animation(duration_ms: f32) -> KeyframeAnimation {
    KeyframeAnimation::new(Keyframes::Pulse)
        .duration(duration_ms)
        .easing([0.4, 0.0, 0.6, 1.0])
        .frame_rate(60.0)
}

/// Rotating disclosure chevron (`0°` collapsed → `90°` expanded) honoring reduced motion.
#[allow(dead_code)]
pub(crate) fn ui_rotating_chevron(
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
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .child(glyph_px(size, || Glyph::ChevronRight, fill))
}

/// Shared surface for anchored tooltips.
#[allow(dead_code)]
pub(crate) fn ui_tooltip_surface(content: impl IntoElement) -> View {
    view()
        .max_w(px(420.0))
        .px_2p5()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .bg(bg_card())
        .border_1()
        .border_color(border_strong())
        .shadow_md()
        .child(content)
}

/// Semantic section heading inside panels and popovers.
#[allow(dead_code)]
pub(crate) fn ui_section_header(title: impl IntoReactive<SharedString>) -> Text {
    text(title)
        .text_size(px(TEXT_MD))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg_primary())
}

/// Single 1px horizontal divider owned by the enclosing container.
#[allow(dead_code)]
pub(crate) fn ui_divider() -> View {
    view().w_full().h(px(1.0)).bg(border_strong())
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
#[allow(dead_code)]
pub(crate) fn ui_badge(label: impl IntoReactive<SharedString>, tone: BadgeTone) -> View {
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
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg),
        )
}

/// Broadcast handle that asks all mounted toolbar/footer popovers to close when focus enters an
/// outside native input/editor (whose mouse-down events AppKit consumes before `on_press_outside`).
#[derive(Clone, Copy)]
pub(crate) struct PopoverDismiss(Signal<u64>);

impl PopoverDismiss {
    /// Dismisses any currently open popover listening on this bus.
    pub(crate) fn dismiss(self) {
        self.0.update(|n| *n = n.wrapping_add(1));
    }
}

/// While `active` holds, Escape runs `on_escape`. Registered when it opens, so the
/// newest overlay wins over older ones and over the root-level Escape binding.
#[allow(dead_code)]
pub(crate) fn bind_escape_while(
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
#[allow(dead_code)]
pub(crate) fn provide_popover_dismiss() -> PopoverDismiss {
    let handle = PopoverDismiss(signal(0));
    provide_context(handle);
    handle
}

/// Returns the root [`PopoverDismiss`] bus when mounted under [`App`], or `None` in isolated tests.
pub(crate) fn popover_dismiss_context() -> Option<PopoverDismiss> {
    use_context::<PopoverDismiss>()
}

/// Connects a popover's `open` signal to the outside-input dismiss bus and clears any previously
/// focused workspace input when opening so clicking back into that input triggers `on_focus_in`.
pub(crate) fn bind_popover_dismiss(open: Signal<bool>) {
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
                open.set(false);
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
pub(crate) fn dismiss_keyboard_on_touch<T: Interactive>(el: T) -> T {
    el.on_touch(|e: &nsh_core::TouchEvent| {
        if e.phase == nsh_core::TouchPhase::Start {
            dismiss_keyboard();
        }
    })
}

/// Standalone selectable leaf `Text` (`select_text()` for cross-platform
/// selection including Windows 11, plus pointer-down keyboard dismissal so
/// focused `editor()` carets/shortcuts never hijack `Cmd+C`/`Ctrl+C`).
pub(crate) fn ui_selectable_text(t: Text) -> Text {
    dismiss_keyboard_on_touch(t.select_text())
}

/// Multi-text selectable container `View` with cross-line browser-like selection
/// and pointer-down / selection-change keyboard dismissal.
///
/// Put `.select_text()` on leaf `Text` children inside it; never wrap `editor()`,
/// `input()`, or action buttons inside it.
pub(crate) fn ui_selectable_area(v: View) -> View {
    dismiss_keyboard_on_touch(v.selectable(true)).on_text_selection_change(
        |e: &TextSelectionEvent| {
            if !e.text.is_empty() {
                dismiss_keyboard();
            }
        },
    )
}

#[allow(dead_code)]
pub(crate) fn ui_row() -> View {
    view().flex_row().items_center()
}

#[allow(dead_code)]
pub(crate) fn ui_row_between() -> View {
    ui_row().w_full().justify_between().gap_2()
}

#[allow(dead_code)]
pub(crate) fn ui_col() -> View {
    view().flex_col()
}

#[allow(dead_code)]
pub(crate) fn ui_xs(label: impl IntoReactive<SharedString>) -> Text {
    text(label).text_size(px(TEXT_XS))
}

#[allow(dead_code)]
pub(crate) fn ui_muted_xs(label: impl IntoReactive<SharedString>) -> Text {
    ui_xs(label).text_color(fg_muted())
}

#[allow(dead_code)]
pub(crate) fn ui_mono_xs(label: impl IntoReactive<SharedString>) -> Text {
    mono(label).number_of_lines(1).text_size(px(TEXT_XS))
}

#[allow(dead_code)]
pub(crate) fn ui_tooltip(label: impl IntoReactive<SharedString>) -> nsh_base::TooltipElement {
    tooltip().child(ui_tooltip_surface(
        text(label).text_size(px(TEXT_SM)).text_color(fg_primary()),
    ))
}

#[allow(dead_code)]
pub(crate) fn ui_tooltip_disabled(
    disabled: impl Fn() -> bool + 'static,
    label: impl IntoReactive<SharedString>,
) -> nsh_base::TooltipElement {
    ui_tooltip(label).disabled(disabled)
}

#[allow(dead_code)]
pub(crate) fn ui_save_pref(
    controls: &Controls,
    pref: PrefName,
    change: impl FnOnce(&mut config::Config),
) -> bool {
    save_config_or_notify(controls, pref, change)
}
