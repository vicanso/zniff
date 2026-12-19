//! Elevated sheet surface context, 16pt-spine sheet header bars, and keyboard-aware clearance for `Density::Touch`.

#[allow(unused_imports)]
use crate::prelude::*;

use super::tokens::{
    ControlSize, MOTION_PRESS_MS, TypeRole, apply_type_role, control_height_px, motion_ms,
};

/// Context marker provided inside Touch modal sheets (`Filter`, `Edit & Resend`, `.p12`, action sheets)
/// so descendant grouped cells and controls automatically step up to elevated dark-mode contrast tiers.
#[derive(Clone, Copy)]
pub struct InsideSheetSurface;

/// Marks the current subtree as hosted inside an elevated iOS modal sheet.
pub fn provide_sheet_surface() {
    provide_context(InsideSheetSurface);
}

/// Returns `true` when mounted inside an elevated Touch sheet subtree.
pub fn is_inside_sheet_surface() -> bool {
    use_context::<InsideSheetSurface>().is_some()
}

/// Background surface for elevated Touch modal sheets (`#f2f2f7` light / `#1c1c1e` dark).
pub fn touch_sheet_bg() -> AdaptiveColor {
    bg_grouped_elevated()
}

/// Context-aware grouped cell fill (`#2c2c2e` dark inside elevated sheets, `#1c1c1e` dark on base pages).
pub fn touch_grouped_cell_bg() -> AdaptiveColor {
    if is_inside_sheet_surface() {
        bg_grouped_cell_elevated()
    } else {
        bg_grouped_cell()
    }
}

/// Context-aware control/chip fill (`#3a3a3c` dark inside elevated sheets, `#28282b` dark on base pages).
pub fn touch_control_bg() -> AdaptiveColor {
    if is_inside_sheet_surface() {
        bg_control_elevated()
    } else {
        bg_control()
    }
}

/// Context-aware row press highlight fill matching the enclosing elevation tier.
pub fn touch_cell_pressed_bg() -> AdaptiveColor {
    if is_inside_sheet_surface() {
        bg_cell_pressed_elevated()
    } else {
        bg_cell_pressed()
    }
}

/// Reactive bottom padding expanding scrollable forms clear of the active software keyboard or home indicator.
pub fn touch_keyboard_bottom_pad(min_pad: f32) -> Points {
    let kb = keyboard_height().0;
    let base = safe_area().bottom.0.max(min_pad);
    px(if kb > 0.0 { kb + 16.0 } else { base })
}

/// Flush `16pt`-spine iOS sheet bar action (`Cancel`, `Reset`, `Apply`, `Send`) with expanded `>= 44pt` hit-slop.
pub fn ui_touch_sheet_action(
    label: impl IntoReactive<SharedString>,
    prominent: bool,
    disabled: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .h(move || control_height_px(ControlSize::Sm))
        .px_0()
        .hit_slop(|| EdgeInsets {
            top: px(5.0),
            bottom: px(5.0),
            left: px(12.0),
            right: px(12.0),
        })
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .disabled(disabled)
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.opacity(0.55_f32)
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_opacity()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .on_press(move || {
            if !disabled() {
                on_press();
            }
        })
        .child(
            apply_type_role(text(label), TypeRole::Body)
                .font_weight(if prominent {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(move || {
                    if disabled() {
                        fg_muted()
                    } else {
                        accent_blue_text()
                    }
                }),
        )
}

/// Standard `44pt` iOS sheet navigation header keeping leading/trailing buttons aligned to the `16pt` content spine
/// and centering the `Heading` title geometrically regardless of button widths.
pub fn ui_touch_sheet_header(
    title: impl IntoReactive<SharedString>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
) -> View {
    view()
        .w_full()
        .h(move || scaled_px(44.0))
        .px_4()
        .relative()
        .flex_row()
        .items_center()
        .justify_between()
        .child(leading.unwrap_or_else(|| view().into_element()))
        .child(trailing.unwrap_or_else(|| view().into_element()))
        .child(
            view()
                .absolute()
                .inset_0()
                .px(px(88.0))
                .pointer_events(PointerEvents::None)
                .items_center()
                .justify_center()
                .child(
                    apply_type_role(text(title), TypeRole::Heading)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_primary()),
                ),
        )
}
