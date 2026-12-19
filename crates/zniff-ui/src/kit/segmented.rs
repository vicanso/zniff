//! Segmented controls and sidebar navigation tracks with critically damped sliding selection pills
//! built on `nsh_base::{tabs, radio_group}` and `ElementRef::follow`.

#[allow(unused_imports)]
use crate::prelude::*;

use nsh_core::LayoutTransition;
use nsh_core::element::IntoProp;

use super::tokens::{
    ControlSize, MOTION_PRESS_MS, PRESS_SCALE, RADIUS_MD, RADIUS_SM, apple_spring_snappy,
    control_height_px, current_density, motion_ms, touch_hit_slop,
};

/// Visual tone for a [`ui_sliding_indicator`] selection highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentedTone {
    /// Elevated card surface (`bg_card()` + hairline border + subtle shadow) for neutral segmented bars.
    Card,
    /// Soft accent tint (`accent_blue_soft()` + accent border) for filter/mode segmented tracks.
    Accent,
    /// Borderless accent tint (`accent_blue_soft()`, `RADIUS_MD`) for macOS-style sidebar navigation.
    Nav,
}

/// Absolutely positioned highlight pill that tracks `target()` using strictly critically damped
/// (`damping = 1.0`, zero overshoot) `apple_spring_snappy()` layout motion.
///
/// Cross-axis insets match the enclosing container padding (`Card`/`Accent`: `2px` top/bottom for
/// horizontal segmented tracks; `Nav`: `10px` left/right for `settings_sidebar` `.p_2p5()`), because
/// `View::follow` only spans the parent's main axis.
///
/// Must be mounted as the **first** child of the enclosing track container so interactive items paint above it.
pub fn ui_sliding_indicator(
    target: impl Fn() -> Option<ElementRef> + 'static,
    tone: SegmentedTone,
) -> View {
    let target = computed(target);
    let base = view()
        .absolute()
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .follow(move || target.get())
        .style_when(move || target.with(Option::is_none), |s| s.hidden())
        .follow_transition(move || {
            (!reduce_motion()).then_some(LayoutTransition::spring(apple_spring_snappy()))
        });
    match tone {
        SegmentedTone::Card => base
            .top(px(2.0))
            .bottom(px(2.0))
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(border_control())
            .bg(bg_card())
            .shadow_2xs()
            .style_with(|s| {
                if current_density().is_touch() {
                    s.rounded_full()
                        .border(px(0.0))
                        .bg(bg_segmented_thumb_touch())
                        .shadow_xs()
                } else {
                    s
                }
            }),
        SegmentedTone::Accent => base
            .top(px(2.0))
            .bottom(px(2.0))
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(accent_blue_border())
            .bg(accent_blue_soft())
            .style_with(|s| {
                if current_density().is_touch() {
                    s.rounded_full().border(px(0.0))
                } else {
                    s
                }
            }),
        SegmentedTone::Nav => base
            .left(px(10.0))
            .right(px(10.0))
            .rounded(px(RADIUS_MD))
            .bg(accent_blue_soft()),
    }
}

/// Recessed segmented horizontal container built on `nsh_base::tabs()`.
pub fn ui_segmented_tabs_track<A, Ma>(a11y_label: A) -> nsh_base::TabsElement
where
    A: IntoProp<Option<SharedString>, Ma>,
{
    tabs()
        .orientation(Axis::Horizontal)
        .accessibility_label(a11y_label)
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(move || {
            if current_density().is_touch() {
                control_height_px(ControlSize::Sm)
            } else {
                px(control_height_px(ControlSize::Xs).0 + 4.0)
            }
        })
        .p(px(2.0))
        .gap(px(1.0))
        .bg(move || {
            if current_density().is_touch() {
                bg_segmented_track_touch()
            } else {
                bg_control()
            }
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full().border(px(0.0))
            } else {
                s.rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(border_subtle())
                    .overflow_hidden()
            }
        })
}

/// Recessed segmented horizontal container built on `nsh_base::radio_group()`.
pub fn ui_segmented_radio_track<A, Ma>(a11y_label: A) -> nsh_base::RadioGroupElement
where
    A: IntoProp<Option<SharedString>, Ma>,
{
    radio_group()
        .axis(Some(Axis::Horizontal))
        .accessibility_label(a11y_label)
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(move || {
            if current_density().is_touch() {
                control_height_px(ControlSize::Sm)
            } else {
                px(control_height_px(ControlSize::Xs).0 + 4.0)
            }
        })
        .p(px(2.0))
        .gap(px(1.0))
        .bg(move || {
            if current_density().is_touch() {
                bg_segmented_track_touch()
            } else {
                bg_control()
            }
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full().border(px(0.0))
            } else {
                s.rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(border_subtle())
                    .overflow_hidden()
            }
        })
}

fn segmented_item_height_pt() -> f32 {
    if current_density().is_touch() {
        (control_height_px(ControlSize::Sm).0 - 4.0).max(24.0)
    } else {
        scaled_px(ControlSize::Xs.height() - 2.0).0
    }
}

/// Transparent foreground tab styled to float cleanly over [`ui_sliding_indicator`].
pub fn ui_tracked_tab(
    item_ref: ElementRef,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
    content: impl IntoElement,
) -> nsh_base::TabElement {
    tab()
        .selected(selected)
        .hit_slop(|| touch_hit_slop((control_height_px(ControlSize::Sm).0 - 4.0).max(24.0), None))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full()
            } else {
                s
            }
        })
        .bg(AdaptiveColor::TRANSPARENT)
        .hover(move |s| {
            s.bg(move || {
                if selected() || current_density().is_touch() {
                    AdaptiveColor::TRANSPARENT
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
        .on_press(move |_: &()| on_press())
        .child(
            view()
                .element_ref(&item_ref)
                .h(move || px(segmented_item_height_pt()))
                .style_with(|s| {
                    if current_density().is_touch() {
                        s.px_3()
                    } else {
                        s.px_1p5()
                    }
                })
                .flex_row()
                .items_center()
                .justify_center()
                .child(content),
        )
}

/// Transparent foreground radio option styled to float cleanly over [`ui_sliding_indicator`].
pub fn ui_tracked_radio<A, Ma>(
    item_ref: ElementRef,
    checked: impl Fn() -> bool + Copy + 'static,
    a11y_label: A,
    on_select: impl Fn() + 'static,
    content: impl IntoElement,
) -> nsh_base::RadioElement
where
    A: IntoProp<Option<SharedString>, Ma>,
{
    radio()
        .checked(checked)
        .hit_slop(|| touch_hit_slop((control_height_px(ControlSize::Sm).0 - 4.0).max(24.0), None))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full()
            } else {
                s
            }
        })
        .bg(AdaptiveColor::TRANSPARENT)
        .hover(move |s| {
            s.bg(move || {
                if checked() || current_density().is_touch() {
                    AdaptiveColor::TRANSPARENT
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
        .accessibility_label(a11y_label)
        .on_change(move |next: &bool| {
            if *next {
                on_select();
            }
        })
        .child(
            view()
                .element_ref(&item_ref)
                .h(move || px(segmented_item_height_pt()))
                .style_with(|s| {
                    if current_density().is_touch() {
                        s.px_3()
                    } else {
                        s.px_1p5()
                    }
                })
                .flex_row()
                .items_center()
                .justify_center()
                .child(content),
        )
}
