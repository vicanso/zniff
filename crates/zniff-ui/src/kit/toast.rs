//! Shared toast surface primitives built on `nsh_base::toast()` and
//! NSH 0.10 semantic `AccessibilityRole::Alert` / `AccessibilityRole::Status` roles.

#[allow(unused_imports)]
use crate::prelude::*;

use super::material::{MaterialTier, use_solid_surface};
use super::tokens::{RADIUS_LG, apple_spring_momentum};
use crate::kit::ui_pick;

/// Styled `nsh_base::toast()` shell shared across Desktop, Web (`wasm32`), and Mobile.
///
/// Maps urgent error/warning notifications (`is_alert() == true`) to
/// `AccessibilityRole::Alert` and advisory updates to `AccessibilityRole::Status`,
/// wires right-swipe dismissal, applies `MaterialTier::Popover` surfaces, and
/// honors both `reduce_transparency()` and `reduce_motion()`.
pub fn ui_toast_card(
    is_alert: impl Fn() -> bool + Copy + 'static,
    on_dismiss: impl Fn() + 'static,
) -> nsh_base::ToastElement {
    let (enter_cls, exit_cls) = ui_pick(
        reduce_motion(),
        ("", ""),
        ("opacity-0 translate-y-2", "opacity-0 scale-95"),
    );
    toast()
        .role(move || {
            Some(if is_alert() {
                AccessibilityRole::Alert
            } else {
                AccessibilityRole::Status
            })
        })
        .swipe_direction(Some(nsh_base::SwipeDirection::Right))
        .on_dismiss_request(on_dismiss)
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(move || {
            if reduce_transparency() {
                border_high_contrast()
            } else {
                border_material()
            }
        })
        .bg(move || {
            if use_solid_surface(false) {
                MaterialTier::Popover.solid_bg()
            } else {
                MaterialTier::Popover.translucent_bg()
            }
        })
        .style_with(move |s| {
            if use_solid_surface(false) {
                s
            } else {
                s.backdrop_blur(px(MaterialTier::Popover.blur_radius()))
                    .backdrop_saturate(MaterialTier::Popover.saturate())
            }
        })
        .shadow_xl()
        .transition_all()
        .ease_spring(apple_spring_momentum())
        .starting_class(enter_cls)
        .ending_class(exit_cls)
}
