//! Reusable mobile L2/L3 UI building blocks delegating to `zniff_ui` under [`Density::Touch`].

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::tr;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, TypeRole, apply_type_role, touch_keyboard_bottom_pad, ui_col,
    ui_row, ui_row_between,
};
pub use zniff_ui::kit::{
    ui_kv_text_row as mobile_kv_row, ui_section_card as mobile_section_card,
    ui_status_pill as mobile_status_pill,
};
pub use zniff_ui::primitives::{
    http_status_badge_label, short_protocol_badge, uncull_nested_scroll,
};
use zniff_ui::theme::{
    accent_blue, accent_blue_text, bg_control, bg_grouped, bg_plain, fg_on_accent, fg_primary,
    http_status_pill_palette, separator_hairline,
};

use crate::session_store::MobileFlowRow;

/// Formats status pill palette `(fg, bg)` from HTTP status or connection state.
pub fn status_pill_colors(
    status: Option<u16>,
    has_error: bool,
    is_tunnel: bool,
) -> (AdaptiveColor, AdaptiveColor) {
    http_status_pill_palette(status, has_error, is_tunnel)
}

/// Formats status badge string for a compact flow card.
pub fn status_badge_label(row: &MobileFlowRow) -> String {
    http_status_badge_label(row.status, row.error.is_some(), row.is_tunnel)
}

/// Mobile desktop-preview header rendered by [`nsh_base::nav_page`]`::header(...)`
/// (shown automatically on Desktop / Web / headless, skipped natively on iOS / Android).
pub fn mobile_nav_header(
    title: impl IntoReactive<SharedString>,
    on_back: Option<std::rc::Rc<dyn Fn()>>,
    right_slot: Option<AnyElement>,
) -> impl IntoElement {
    let insets = safe_area();
    ui_col()
        .w_full()
        .bg(bg_plain())
        .child(
            ui_row_between()
                .w_full()
                .min_h(move || scaled_px(44.0))
                .pt(px(insets.top.0))
                .px_3()
                .gap_2()
                .child(
                    ui_row()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1p5()
                        .child(when(
                            {
                                let has_back = on_back.is_some();
                                move || has_back
                            },
                            move || {
                                let back = on_back.clone();
                                zniff_ui::kit::ui_button(ButtonVariant::Ghost, ControlSize::Sm)
                                    .on_press(move || {
                                        if let Some(cb) = &back {
                                            cb();
                                        }
                                    })
                                    .child(
                                        apply_type_role(
                                            text(tr("‹ 返回", "‹ Back")),
                                            TypeRole::Label,
                                        )
                                        .text_color(accent_blue_text()),
                                    )
                            },
                        ))
                        .child(apply_type_role(
                            text(title)
                                .flex_1()
                                .min_w(px(0.0))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Tail)
                                .text_color(fg_primary()),
                            TypeRole::Title,
                        )),
                )
                .children(right_slot),
        )
        .child(view().w_full().h(px(0.5)).bg(separator_hairline()))
}

/// Clearance added below root-tab scrollable content so the bottom-most item scrolls cleanly
/// above the iOS floating Liquid Glass `UITabBar` capsule (`49pt` bar + bottom safe area).
pub const MOBILE_TAB_BAR_CLEARANCE_PT: f32 = 96.0;

/// Computes bottom scroll clearance for root tabs (`16pt` on split tablet, `>= 96pt` on phone).
pub fn mobile_tab_bottom_clearance(is_tablet_split: bool) -> f32 {
    if is_tablet_split {
        16.0
    } else {
        safe_area().bottom.0.max(MOBILE_TAB_BAR_CLEARANCE_PT)
    }
}

/// Medium primary CTA touch button (`ControlSize::Sm` = 34pt capsule drawn, >= 44pt hitbox).
pub fn mobile_primary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(ButtonVariant::Primary, ControlSize::Sm)
        .on_press(on_press)
        .child(
            apply_type_role(text(label), TypeRole::Label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_on_accent()),
        )
}

/// Secondary touch capsule button (`ControlSize::Sm` = 34pt capsule drawn, >= 44pt hitbox).
pub fn mobile_outline_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(ButtonVariant::Secondary, ControlSize::Sm)
        .on_press(on_press)
        .child(
            apply_type_role(text(label), TypeRole::Label)
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg_primary()),
        )
}

/// Full-width primary hero CTA button (`ControlSize::Md` = 44pt capsule).
pub fn mobile_cta_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(ButtonVariant::Primary, ControlSize::Md)
        .w_full()
        .on_press(on_press)
        .child(
            apply_type_role(text(label), TypeRole::Label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_on_accent()),
        )
}

/// Full-width primary hero CTA button with leading glyph (`ControlSize::Md` = 44pt capsule).
pub fn mobile_cta_icon_button(
    glyph_kind: Glyph,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(ButtonVariant::Primary, ControlSize::Md)
        .w_full()
        .on_press(on_press)
        .child(glyph_px(18.0, move || glyph_kind, || color(fg_on_accent())))
        .child(
            apply_type_role(text(label), TypeRole::Label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_on_accent()),
        )
}

/// Scrollable detail/subpage column padded on the inner node so full-width children aren't clipped.
pub fn mobile_page_scroll_body(content: impl IntoElement) -> Scroll {
    scroll()
        .flex_1()
        .w_full()
        .bg(bg_grouped())
        .child(uncull_nested_scroll(
            view()
                .w_full()
                .px(move || {
                    let insets = safe_area();
                    px(insets.left.0.max(insets.right.0).max(16.0))
                })
                .pt_2()
                .pb(move || touch_keyboard_bottom_pad(16.0))
                .child(ui_col().w_full().child(content)),
        ))
}

/// Root-tab scrollable body adding bottom clearance for the floating bottom `UITabBar` on phones.
pub fn mobile_tab_scroll_body(
    is_tablet_split: impl Fn() -> bool + 'static,
    content: impl IntoElement,
) -> Scroll {
    scroll()
        .flex_1()
        .w_full()
        .bg(bg_grouped())
        .child(uncull_nested_scroll(
            view()
                .w_full()
                .px(move || {
                    let insets = safe_area();
                    px(insets.left.0.max(insets.right.0).max(16.0))
                })
                .pt_1()
                .pb(move || {
                    let base = mobile_tab_bottom_clearance(is_tablet_split());
                    let kb = keyboard_height().0;
                    px(if kb > 0.0 { kb + 16.0 } else { base })
                })
                .child(ui_col().w_full().child(content)),
        ))
}

/// Highlights an active pill button with accent tint.
pub fn active_pill_bg(active: bool) -> AdaptiveColor {
    if active { accent_blue() } else { bg_control() }
}
