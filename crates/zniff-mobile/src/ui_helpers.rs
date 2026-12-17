//! Reusable mobile L2/L3 UI building blocks delegating to `zniff_ui` under [`Density::Touch`].

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ControlSize, MOTION_FAST_MS, RADIUS_MD, RADIUS_SM, TOUCH_TARGET_MIN_PT, TypeRole,
    apply_type_role, motion_ms, ui_row, ui_row_between,
};
pub use zniff_ui::kit::{
    ui_kv_text_row as mobile_kv_row, ui_section_card as mobile_section_card,
    ui_status_pill as mobile_status_pill,
};
pub use zniff_ui::primitives::{
    http_status_badge_label, short_protocol_badge, uncull_nested_scroll,
};
use zniff_ui::theme::{
    accent_blue, accent_blue_border, accent_blue_soft, accent_blue_text, bg_card, bg_chrome,
    bg_control, border_strong, border_subtle, fg_muted, fg_on_accent, fg_primary,
    http_status_pill_palette, method_bg, method_fg,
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

/// Renders a compact 2-row flow list card enforcing mobile touch height (`>= 56pt`) and ellipsis.
pub fn mobile_flow_row_card(
    row: ReadSignal<MobileFlowRow>,
    selected: impl Fn() -> bool + Copy + 'static,
    on_select: impl Fn(u64) + Clone + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let click_cb = on_select.clone();
    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT + 12.0))
        .px_3()
        .py_2()
        .gap_1()
        .flex_col()
        .items_stretch()
        .justify_center()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || {
            if selected() {
                accent_blue_border()
            } else {
                border_subtle()
            }
        })
        .bg(move || {
            if selected() {
                accent_blue_soft()
            } else {
                bg_card()
            }
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_FAST_MS))
        .accessibility_label(move || {
            let r = row.get();
            Some(SharedString::from(format!(
                "{} {} {} {}",
                r.method,
                status_badge_label(&r),
                r.host,
                r.path
            )))
        })
        .on_press(move || {
            let id = row.with_untracked(|r| r.id);
            click_cb(id);
        })
        .child(flow_row_line_one(row, langs))
        .child(flow_row_line_two(row, langs))
}

fn flow_row_line_one(
    row: ReadSignal<MobileFlowRow>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .gap_2()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_2()
                .child(
                    view()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(RADIUS_SM))
                        .bg(move || row.with(|r| method_bg(&r.method)))
                        .flex_shrink_0()
                        .child(
                            mono(move || SharedString::from(row.with(|r| r.method.clone())))
                                .text_size(move || scaled_px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(move || row.with(|r| method_fg(&r.method))),
                        ),
                )
                .child(
                    text(move || {
                        SharedString::from(row.with(|r| {
                            if r.host.is_empty() {
                                r.protocol.label_in(ui_lang(langs)).to_string()
                            } else {
                                r.host.clone()
                            }
                        }))
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .apply_type_role(TypeRole::Label)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg_primary()),
                ),
        )
        .child(
            ui_row()
                .gap_1p5()
                .flex_shrink_0()
                .child(when(
                    move || row.with(|r| r.pinned),
                    move || glyph_px(12.0, || Glyph::StarFilled, || color(accent_blue_text())),
                ))
                .child(when(
                    move || row.with(|r| r.has_llm),
                    move || mobile_status_pill("LLM", accent_blue_text, accent_blue_soft),
                ))
                .child(when(
                    move || row.with(|r| !r.rule_hit.is_empty()),
                    move || glyph_px(12.0, || Glyph::RuleRewrite, || color(accent_blue_text())),
                ))
                .child(mobile_status_pill(
                    move || SharedString::from(row.with(status_badge_label)),
                    move || {
                        row.with(|r| status_pill_colors(r.status, r.error.is_some(), r.is_tunnel).0)
                    },
                    move || {
                        row.with(|r| status_pill_colors(r.status, r.error.is_some(), r.is_tunnel).1)
                    },
                )),
        )
}

fn flow_row_line_two(
    row: ReadSignal<MobileFlowRow>,
    _langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .gap_2()
        .child(
            mono(move || {
                SharedString::from(row.with(|r| {
                    if r.path.is_empty() {
                        "/".to_string()
                    } else {
                        r.path.clone()
                    }
                }))
            })
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(move || scaled_px(11.5))
            .text_color(fg_muted()),
        )
        .child(
            mono(move || {
                row.with(|r| {
                    let size = present::bytes(r.total_bytes as usize);
                    match r.elapsed_ms {
                        Some(ms) => SharedString::from(format!("{ms}ms · {size}")),
                        None => SharedString::from(size),
                    }
                })
            })
            .flex_shrink_0()
            .tabular_nums()
            .text_size(move || scaled_px(11.0))
            .text_color(fg_muted()),
        )
}

trait ApplyTypeRoleExt: Sized {
    fn apply_type_role(self, role: TypeRole) -> Self;
}

impl ApplyTypeRoleExt for Text {
    fn apply_type_role(self, role: TypeRole) -> Self {
        apply_type_role(self, role)
    }
}

/// Mobile desktop-preview header rendered by [`nsh_base::nav_page`]`::header(...)`
/// (shown automatically on Desktop / Web / headless, skipped natively on iOS / Android).
pub fn mobile_nav_header(
    title: impl IntoReactive<SharedString>,
    on_back: Option<std::rc::Rc<dyn Fn()>>,
    right_slot: Option<AnyElement>,
) -> impl IntoElement {
    let insets = safe_area();
    ui_row_between()
        .w_full()
        .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT + 8.0))
        .pt(px(insets.top.0))
        .px_3()
        .gap_2()
        .border_b_1()
        .border_color(border_strong())
        .bg(bg_chrome())
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_2()
                .child(when(
                    {
                        let has_back = on_back.is_some();
                        move || has_back
                    },
                    move || {
                        let back = on_back.clone();
                        nsh_base::button()
                            .min_w(move || scaled_px(TOUCH_TARGET_MIN_PT))
                            .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT))
                            .px_2p5()
                            .rounded(px(RADIUS_MD))
                            .bg(bg_control())
                            .on_press(move || {
                                if let Some(cb) = &back {
                                    cb();
                                }
                            })
                            .child(
                                text(tr("返回", "Back"))
                                    .text_size(move || scaled_px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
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
        .children(right_slot)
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

/// Primary CTA touch button using `zniff_ui::kit::ui_button` (`Density::Touch` enforces `>= 44pt`).
pub fn mobile_primary_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(zniff_ui::kit::ButtonVariant::Primary, ControlSize::Xs)
        .style_with(|s| s.px_3p5())
        .on_press(on_press)
        .child(
            text(label)
                .text_size(move || scaled_px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_on_accent()),
        )
}

/// Secondary outline touch button using `zniff_ui::kit::ui_button` (`Density::Touch` enforces `>= 44pt`).
pub fn mobile_outline_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    zniff_ui::kit::ui_button(zniff_ui::kit::ButtonVariant::Outline, ControlSize::Xs)
        .style_with(|s| s.px_3())
        .on_press(on_press)
        .child(
            text(label)
                .text_size(move || scaled_px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg_primary()),
        )
}

/// Helper creating a scrollable content column padded from horizontal safe area with unculled child scope.
pub fn mobile_page_scroll_body(content: impl IntoElement) -> Scroll {
    let insets = safe_area();
    scroll()
        .flex_1()
        .w_full()
        .px(px(insets.left.0.max(insets.right.0).max(12.0)))
        .py_3()
        .child(uncull_nested_scroll(view().w_full().child(content)))
}

/// Root-tab scrollable body adding bottom clearance for the floating bottom `UITabBar` on phones.
pub fn mobile_tab_scroll_body(
    is_tablet_split: impl Fn() -> bool + 'static,
    content: impl IntoElement,
) -> Scroll {
    let insets = safe_area();
    scroll()
        .flex_1()
        .w_full()
        .px(px(insets.left.0.max(insets.right.0).max(12.0)))
        .child(uncull_nested_scroll(
            view()
                .w_full()
                .pt_3()
                .pb(move || px(mobile_tab_bottom_clearance(is_tablet_split())))
                .child(content),
        ))
}

/// Highlights an active pill button with accent tint.
pub fn active_pill_bg(active: bool) -> AdaptiveColor {
    if active { accent_blue() } else { bg_control() }
}
