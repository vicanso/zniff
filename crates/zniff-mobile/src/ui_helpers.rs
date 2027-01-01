//! Reusable mobile L2/L3 UI building blocks delegating to `zniff_ui` under [`Density::Touch`].

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::EllipsizeMode;
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::a11y::apply_focus_ring;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, MOTION_PRESS_MS, RADIUS_SHEET_TOUCH, RowTone, RowTrailing,
    TOUCH_ROW_MIN_PT, TypeRole, apply_type_role, bind_escape_while, motion_ms,
    provide_sheet_surface, touch_cell_pressed_bg, touch_hit_slop, touch_keyboard_bottom_pad,
    touch_sheet_bg, ui_action_row, ui_col, ui_group_section, ui_group_text, ui_inset_group, ui_row,
    ui_row_between, ui_touch_sheet_action, ui_touch_sheet_header, ui_value_row, ui_value_slot_row,
};
pub use zniff_ui::primitives::http_status_badge_label;
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{
    accent_blue, accent_blue_text, backdrop_scrim, bg_cell_pressed, bg_control, bg_grouped,
    bg_plain, border_divider, fg_muted, fg_on_accent, fg_primary, http_status_pill_palette,
    separator_hairline, status_ok_fg,
};

use crate::host_bridge::MobileCaptureMode;
use crate::session_store::MobileFlowRow;
use crate::state::{MobileAppState, MobileTab};
use crate::toast_host::mobile_modal_toast_host;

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

/// Scrollable body for large modal bottom sheets with keyboard-aware bottom clearance.
pub fn mobile_sheet_scroll_body(content: impl IntoElement) -> Scroll {
    scroll()
        .w_full()
        .max_h(move || {
            let insets = safe_area();
            px((window().height.0 - insets.top.0 - insets.bottom.0 - 96.0).max(220.0))
        })
        .child(uncull_nested_scroll(
            view()
                .w_full()
                .pb(move || touch_keyboard_bottom_pad(16.0))
                .child(content),
        ))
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

/// Tappable multi-line grouped option row (`>= 44pt`) with leading icon, title, subtitle, and chevron.
pub fn mobile_grouped_option_row(
    icon: Glyph,
    fg: AdaptiveColor,
    title: (&'static str, &'static str),
    subtitle: (&'static str, &'static str),
    id: &'static str,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_3()
        .gap_3()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(touch_cell_pressed_bg())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .test_id(id)
        .on_press(on_press)
        .child(glyph_px(17.0, move || icon, move || color(fg)))
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(
                    apply_type_role(text(tr(title.0, title.1)), TypeRole::Body)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg),
                )
                .child(
                    apply_type_role(text(tr(subtitle.0, subtitle.1)), TypeRole::Caption)
                        .text_color(fg_muted()),
                ),
        )
        .child(glyph_px(14.0, || Glyph::ChevronRight, || color(fg_muted())))
        .into_element()
}

/// Highlights an active pill button with accent tint.
pub fn active_pill_bg(active: bool) -> AdaptiveColor {
    if active { accent_blue() } else { bg_control() }
}

/// Configuration for [`mobile_large_sheet`].
pub struct MobileSheetChrome {
    pub title: (&'static str, &'static str),
    pub sheet_a11y: (&'static str, &'static str),
    pub grabber_a11y: (&'static str, &'static str),
    pub cancel_test_id: &'static str,
}

/// Shared `SheetDetent::Large` iOS-style bottom sheet with grabber, Esc/backdrop dismiss,
/// elevated `InsideSheetSurface`, top Cancel bar, and modal-scoped toast overlay.
pub fn mobile_large_sheet(
    state: MobileAppState,
    open: Signal<bool>,
    chrome: MobileSheetChrome,
    on_close: impl Fn() + 'static,
    build_body: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    let on_close = std::rc::Rc::new(on_close);
    let close_esc = std::rc::Rc::clone(&on_close);
    let close_ev = std::rc::Rc::clone(&on_close);
    let build_body = std::rc::Rc::new(build_body);
    let body_cb = std::rc::Rc::clone(&build_body);
    bind_escape_while(move || open.get(), When::Auto, move || close_esc());

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt(chrome.sheet_a11y.0, chrome.sheet_a11y.1))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt(chrome.grabber_a11y.0, chrome.grabber_a11y.1))
        .grabber_style(|s| s.w_full().pt_2().pb_1().items_center().justify_center())
        .grabber_content(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded_full()
                .bg(border_divider()),
        )
        .close_on_swipe(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev
                && !*next
            {
                close_ev();
            }
        })
        .child(dynamic(move || {
            let body = std::rc::Rc::clone(&body_cb);
            let close_btn = std::rc::Rc::clone(&on_close);
            untracked(move || {
                provide_sheet_surface();
                let cancel = ui_touch_sheet_action(
                    tr("取消", "Cancel"),
                    false,
                    || false,
                    move || close_btn(),
                )
                .test_id(chrome.cancel_test_id);
                ui_col()
                    .w_full()
                    .child(ui_touch_sheet_header(
                        tr(chrome.title.0, chrome.title.1),
                        Some(cancel.into_element()),
                        None,
                    ))
                    .child(body())
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(state, move || open.get()))
}

/// Muted placeholder row (`44pt` min height) inside grouped cards.
pub(crate) fn empty_cell_row(label: impl IntoReactive<SharedString>) -> AnyElement {
    view()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_3()
        .items_center()
        .child(apply_type_role(text(label), TypeRole::Caption).text_color(fg_muted()))
        .into_element()
}

/// Full-width tappable grouped key/value row with trailing copy icon and press highlight.
pub(crate) fn tappable_kv_row(
    title: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
    max_lines: Option<u32>,
    mono_title: bool,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let langs = ui_langs();
    let title_rx = title.into_reactive();
    let title_a11y = title_rx.clone();
    let title_el = if mono_title {
        apply_type_role(mono(title_rx), TypeRole::Caption).font_weight(FontWeight::SEMIBOLD)
    } else {
        apply_type_role(text(title_rx), TypeRole::Caption)
    }
    .text_color(fg_muted());

    let mut val_el = apply_type_role(mono(value), TypeRole::Mono)
        .w_full()
        .text_color(fg_primary());
    if let Some(lines) = max_lines {
        val_el = val_el
            .number_of_lines(lines)
            .text_overflow(EllipsizeMode::Tail);
    }

    nsh_base::button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_2()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(bg_cell_pressed())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .accessibility_label(move || {
            let key = title_a11y.get();
            Some(SharedString::from(match ui_lang(langs) {
                Lang::Zh => format!("复制 {key}"),
                Lang::En => format!("Copy {key}"),
            }))
        })
        .on_press(on_press)
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_0p5()
                .child(title_el)
                .child(val_el),
        )
        .child(glyph_px(13.0, || Glyph::Copy, || color(fg_muted())))
        .into_element()
}

/// Native grouped card explaining that TSX Scripts and interactive Breakpoints execute
/// via Desktop Bridge, reflecting live bridge state or offering a one-tap jump to `Sync`.
pub(crate) fn desktop_bridge_guidance_section(
    state: MobileAppState,
    action_test_id: &'static str,
    pop_detail: bool,
) -> impl IntoElement {
    let langs = ui_langs();
    let mode_sig = state.capture_mode;
    let paired_sig = state.paired;

    let footer = ui_group_text(move || -> SharedString {
        let lang = ui_lang(langs);
        if mode_sig.get() == MobileCaptureMode::DesktopBridge {
            t(
                lang,
                "当前流量经桌面桥接转发，TSX 脚本（Interceptor/Inspector/Action）与交互式断点均由桌面端执行。",
                "Traffic forwards over Desktop Bridge; TSX Scripts (Interceptor/Inspector/Action) and interactive Breakpoints run on the paired desktop.",
            )
            .into()
        } else {
            t(
                lang,
                "移动端本地不执行 QuickJS TSX 脚本且不挂起阻塞断点；前往「协同」配对并开启桌面桥接模式即可使用。",
                "Mobile does not run local QuickJS TSX scripts or blocking breakpoints. Pair and enable Desktop Bridge in Sync to use them.",
            )
            .into()
        }
    });

    ui_group_section(
        ui_group_text(tr("脚本与断点（桌面协同）", "Scripts & Breakpoints")),
        footer,
        dynamic(move || {
            let bridged = mode_sig.get() == MobileCaptureMode::DesktopBridge;
            let status_row = ui_value_slot_row(
                tr("TSX 脚本与断点", "Scripts & Breakpoints"),
                apply_type_role(
                    text(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if mode_sig.get() == MobileCaptureMode::DesktopBridge {
                            t(lang, "桌面桥接已开启", "Bridge Active").into()
                        } else {
                            t(lang, "需桌面桥接", "Bridge Mode").into()
                        }
                    }),
                    TypeRole::Body,
                )
                .flex_shrink_0()
                .number_of_lines(1)
                .text_color(move || {
                    if mode_sig.get() == MobileCaptureMode::DesktopBridge {
                        status_ok_fg()
                    } else {
                        fg_muted()
                    }
                }),
            )
            .into_element();

            let mut rows = vec![status_row];
            if bridged {
                if let Some(peer_label) = paired_sig.with(|opt| {
                    opt.as_ref().map(|p| {
                        if p.desktop_name.trim().is_empty() {
                            p.host.clone()
                        } else {
                            format!("{} ({})", p.desktop_name, p.host)
                        }
                    })
                }) {
                    rows.push(
                        ui_value_row(tr("已连接桌面", "Paired Desktop"), peer_label).into_element(),
                    );
                }
            } else {
                let jump = state.clone();
                rows.push(
                    ui_action_row(
                        tr("前往协同开启", "Open Sync"),
                        RowTone::Accent,
                        Some(Glyph::DeviceDesktop),
                        RowTrailing::Chevron,
                    )
                    .test_id(action_test_id)
                    .hit_slop(|| touch_hit_slop(TOUCH_ROW_MIN_PT, None))
                    .on_press(move || {
                        if pop_detail {
                            jump.pop_detail_route();
                        }
                        jump.switch_tab(MobileTab::Sync);
                    })
                    .into_element(),
                );
            }
            ui_inset_group(rows).into_element()
        }),
    )
}
