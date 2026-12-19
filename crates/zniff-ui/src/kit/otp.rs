//! 6-digit numeric OTP / pairing PIN input styled with zniff tokens over `nsh_base::otp_input`.

use nsh_base::{OtpInputCompleteEvent, OtpInputValidationType, otp_input};
use nsh_core::element::IntoProp;

#[allow(unused_imports)]
use crate::prelude::*;

use super::tokens::{RADIUS_MD, current_density, safe_scaled_px};
use super::touch_sheet::touch_grouped_cell_bg;

/// Styled 6-digit numeric PIN input grouped as `3 + 3` with numeric keypad & auto-complete callback.
pub fn ui_otp_input<M>(
    value: impl Fn() -> String + 'static,
    a11y_label: impl IntoProp<Option<SharedString>, M>,
    disabled: impl Fn() -> bool + 'static,
    invalid: impl Fn() -> bool + 'static,
    on_change: impl Fn(&str) + 'static,
    on_complete: impl Fn(&str) + 'static,
) -> impl IntoElement {
    let invalid = Rc::new(invalid);
    otp_input()
        .relative()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_3()
        .length(6)
        .groups(2)
        .validation_type(OtpInputValidationType::Numeric)
        .value(move || Some(SharedString::from(value())))
        .disabled(disabled)
        .accessibility_label(a11y_label)
        .group_style(|s| s.flex_row().items_center().gap_1p5())
        .cell_style(move |s| {
            let touch = current_density().is_touch();
            let (w, h, font_pt) = if touch {
                (44.0, 52.0, 22.0)
            } else {
                (38.0, 44.0, 19.0)
            };
            s.w(safe_scaled_px(w))
                .h(safe_scaled_px(h))
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_MD))
                .bg(touch_grouped_cell_bg())
                .border_1()
                .border_color(if invalid() {
                    status_err_fg()
                } else {
                    border_strong()
                })
                .text_size(safe_scaled_px(font_pt))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_primary())
        })
        .caret_style(|s| {
            s.w(px(2.0))
                .h(safe_scaled_px(22.0))
                .rounded_full()
                .bg(accent_blue())
        })
        .on_change(move |v: &SharedString| on_change(v.as_ref()))
        .on_complete(move |ev: &OtpInputCompleteEvent| on_complete(ev.value.as_ref()))
}
