//! Adaptive mobile navigation-bar header actions & native alert confirmation helpers.
//!
//! Uses UIKit `HeaderItem`s + `UIMenu` (`header_right_items`) on iOS / Mac Catalyst,
//! topbar toolbar slots on Android, and inline fallback buttons in `.header(...)` for
//! desktop preview and headless UI tests.

use std::cell::Cell;
use std::rc::Rc;

use nsh_base::{MenuButtonItem, SheetEvent, alert_dialog, menu_button, sheet};
use nsh_core::element::desktop::MenuItem;
use nsh_core::element::header::HeaderItem;
use nsh_core::keymap::When;
use nsh_core::platform::{Idiom, Os};
use nsh_core::prelude::*;
use zniff_core::i18n::t;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, RADIUS_SHEET_TOUCH, RowTone, RowTrailing, TOUCH_TARGET_MIN_PT,
    TypeRole, apply_type_role, bind_escape_while, control_height_px, provide_sheet_surface,
    touch_hit_slop, touch_sheet_bg, ui_action_row, ui_button, ui_col, ui_icon_button,
    ui_inset_group, ui_menu, ui_menu_item_base, ui_menu_scroll_body, ui_row,
};
use zniff_ui::theme::{
    accent_blue_text, backdrop_scrim, bg_control, bg_control_hover, border_divider, fg_muted,
    fg_primary, fg_secondary, status_err_fg, status_warn_fg,
};

use crate::state::{MobileAppState, PendingMenuSheet};

/// A single option inside a native navigation-bar overflow menu or action sheet.
#[derive(Clone)]
pub struct MobileMenuEntry {
    pub label: SharedString,
    pub sf_symbol: Option<&'static str>,
    pub glyph: Option<Glyph>,
    pub checked: bool,
    pub destructive: bool,
    pub close_on_select: bool,
    pub on_select: Rc<dyn Fn()>,
}

impl MobileMenuEntry {
    pub fn new(label: impl Into<SharedString>, on_select: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            sf_symbol: None,
            glyph: None,
            checked: false,
            destructive: false,
            close_on_select: true,
            on_select: Rc::new(on_select),
        }
    }

    pub fn symbol(mut self, sf_symbol: &'static str, glyph: Glyph) -> Self {
        self.sf_symbol = Some(sf_symbol);
        self.glyph = Some(glyph);
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = close;
        self
    }
}

/// Platform-neutral navigation-bar trailing button specification.
#[derive(Clone)]
pub enum MobileHeaderButton {
    Symbol {
        key: &'static str,
        sf_symbol: &'static str,
        glyph: Glyph,
        label: SharedString,
        active: bool,
        on_press: Rc<dyn Fn()>,
    },
    Text {
        key: &'static str,
        label: SharedString,
        disabled: bool,
        on_press: Rc<dyn Fn()>,
    },
    Menu {
        key: &'static str,
        sf_symbol: &'static str,
        glyph: Glyph,
        label: SharedString,
        items: Vec<MobileMenuEntry>,
    },
}

/// Converts [`MobileHeaderButton`] specs into UIKit native [`HeaderItem`]s.
///
/// On `Idiom::Phone` (`UIMenu` attached natively to the `UIBarButtonItem`); on
/// non-Phone UIKit hosts (`Idiom::Pad` / Mac Catalyst), opens an NSH action sheet so
/// AppKit-bridged `NSMenu`s never isolate touch/automation events from the app window.
pub fn native_header_items(
    state: &MobileAppState,
    buttons: Vec<MobileHeaderButton>,
) -> Vec<HeaderItem> {
    let use_menu_sheet = !matches!(idiom(), Idiom::Phone);
    // UIKit `rightBarButtonItems` places index 0 on the far trailing (rightmost) edge,
    // so reverse the visual left-to-right order to keep native and fallback bars consistent.
    buttons
        .into_iter()
        .rev()
        .map(|btn| native_header_item(state, use_menu_sheet, btn))
        .collect()
}

fn native_header_item(
    state: &MobileAppState,
    use_menu_sheet: bool,
    btn: MobileHeaderButton,
) -> HeaderItem {
    match btn {
        MobileHeaderButton::Symbol {
            key,
            sf_symbol,
            label,
            on_press,
            ..
        } => HeaderItem::symbol(sf_symbol)
            .key(key)
            .label(label.as_ref())
            .on_press(move || on_press()),
        MobileHeaderButton::Text {
            key,
            label,
            disabled,
            on_press,
        } => HeaderItem::new(label.as_ref())
            .key(key)
            .disabled(disabled)
            .on_press(move || {
                if !disabled {
                    on_press();
                }
            }),
        MobileHeaderButton::Menu {
            key,
            sf_symbol,
            label,
            items,
            ..
        } if use_menu_sheet => {
            let st = state.clone();
            let title = label.clone();
            HeaderItem::symbol(sf_symbol)
                .key(key)
                .label(label.as_ref())
                .on_press(move || {
                    st.pending_menu_sheet.set(Some(PendingMenuSheet {
                        tag: Rc::new(()),
                        title: title.clone(),
                        items: items.clone(),
                    }));
                })
        }
        MobileHeaderButton::Menu {
            key,
            sf_symbol,
            label,
            items,
            ..
        } => {
            let menu_items = items.into_iter().map(|entry| {
                let cb = entry.on_select;
                let mut item = MenuItem::new(entry.label.as_ref())
                    .destructive(entry.destructive)
                    .on_select(move || cb());
                if entry.checked {
                    item = item.checked(true);
                }
                if let Some(sym) = entry.sf_symbol {
                    item = item.symbol(sym);
                }
                item
            });
            HeaderItem::symbol(sf_symbol)
                .key(key)
                .label(label.as_ref())
                .menu(menu_items)
        }
    }
}

/// Renders trailing header actions as NSH buttons / menus (used by Android toolbar & fallback header).
pub fn fallback_header_buttons(buttons: impl Fn() -> Vec<MobileHeaderButton> + 'static) -> View {
    view().child(dynamic(move || {
        let entries = buttons();
        ui_row()
            .items_center()
            .gap_1p5()
            .children(entries.into_iter().map(render_fallback_header_button))
            .into_element()
    }))
}

fn render_fallback_header_button(btn: MobileHeaderButton) -> AnyElement {
    match btn {
        MobileHeaderButton::Symbol {
            key,
            glyph: g,
            label,
            active,
            on_press,
            ..
        } => {
            let cb = on_press;
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .test_id(key)
                .accessibility_label(Some(label))
                .on_press(move || cb())
                .child(glyph_px(
                    16.0,
                    move || g,
                    move || {
                        color(if active {
                            if key == "detail-pin" {
                                status_warn_fg()
                            } else {
                                accent_blue_text()
                            }
                        } else {
                            fg_secondary()
                        })
                    },
                ))
                .into_element()
        }
        MobileHeaderButton::Text {
            key,
            label,
            disabled,
            on_press,
        } => {
            let cb = on_press;
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .test_id(key)
                .disabled(disabled)
                .on_press(move || {
                    if !disabled {
                        cb();
                    }
                })
                .child(
                    apply_type_role(text(label), TypeRole::Label)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if disabled {
                            fg_muted()
                        } else {
                            accent_blue_text()
                        }),
                )
                .into_element()
        }
        MobileHeaderButton::Menu {
            key,
            glyph: g,
            label,
            items,
            ..
        } => render_fallback_header_menu(key, g, label, items).into_element(),
    }
}

fn render_native_menu_button(
    key: &'static str,
    glyph_kind: Glyph,
    label: SharedString,
    items: Vec<MobileMenuEntry>,
) -> AnyElement {
    let callbacks: Rc<Vec<Rc<dyn Fn()>>> =
        Rc::new(items.iter().map(|e| Rc::clone(&e.on_select)).collect());
    let menu_items: Vec<MenuButtonItem> = items
        .into_iter()
        .enumerate()
        .map(|(idx, entry)| {
            let mut item = MenuButtonItem::new(idx.to_string(), entry.label)
                .destructive(entry.destructive)
                .close_on_select(entry.close_on_select);
            if let Some(sym) = entry.sf_symbol {
                item = item.icon(sym);
            }
            if entry.checked {
                item = item.checked(true);
            }
            item
        })
        .collect();
    menu_button()
        .test_id(key)
        .accessibility_label(label)
        .items(menu_items)
        .on_select(move |id: &SharedString| {
            if let Ok(idx) = id.parse::<usize>()
                && let Some(cb) = callbacks.get(idx)
            {
                cb();
            }
        })
        .w(move || scaled_px(TOUCH_TARGET_MIN_PT))
        .h(move || control_height_px(ControlSize::Xs).max(scaled_px(TOUCH_TARGET_MIN_PT)))
        .items_center()
        .justify_center()
        .child(
            view()
                .w(move || control_height_px(ControlSize::Xs))
                .h(move || control_height_px(ControlSize::Xs))
                .rounded_full()
                .items_center()
                .justify_center()
                .bg(bg_control())
                .hover(|s| s.bg(bg_control_hover()))
                .child(glyph_px(16.0, move || glyph_kind, || color(fg_secondary()))),
        )
        .into_element()
}

fn render_desktop_fallback_menu(
    key: &'static str,
    glyph_kind: Glyph,
    label: SharedString,
    items: Vec<MobileMenuEntry>,
) -> AnyElement {
    let open = signal(false);
    let trigger = view()
        .role(AccessibilityRole::Button)
        .test_id(key)
        .label(label)
        .w(move || control_height_px(ControlSize::Xs))
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(|| {
            touch_hit_slop(
                control_height_px(ControlSize::Xs).0,
                Some(TOUCH_TARGET_MIN_PT),
            )
        })
        .rounded_full()
        .items_center()
        .justify_center()
        .bg(bg_control())
        .hover(|s| s.bg(bg_control_hover()))
        .child(glyph_px(16.0, move || glyph_kind, || color(fg_secondary())));

    let list = view()
        .w_full()
        .p_1()
        .gap_0p5()
        .children(items.into_iter().map(move |entry| {
            let cb = entry.on_select;
            let destructive = entry.destructive;
            let row = ui_menu_item_base()
                .close_on_select(entry.close_on_select)
                .checked(entry.checked.then_some(true))
                .on_select(move || cb());
            let row = if let Some(g) = entry.glyph {
                row.child(glyph_px(
                    15.0,
                    move || g,
                    move || {
                        color(if destructive {
                            status_err_fg()
                        } else {
                            fg_secondary()
                        })
                    },
                ))
            } else {
                row
            };
            let row = row.child(
                apply_type_role(text(entry.label), TypeRole::Body)
                    .flex_1()
                    .min_w(px(0.0))
                    .text_color(if destructive {
                        status_err_fg()
                    } else {
                        fg_primary()
                    }),
            );
            if entry.checked {
                row.child(glyph_px(
                    14.0,
                    || Glyph::Check,
                    || color(accent_blue_text()),
                ))
            } else {
                row
            }
        }));

    ui_menu(open, Placement::Bottom, Align::End)
        .trigger(trigger)
        .child(ui_menu_scroll_body(220.0, list))
        .into_element()
}

fn render_fallback_header_menu(
    key: &'static str,
    glyph_kind: Glyph,
    label: SharedString,
    items: Vec<MobileMenuEntry>,
) -> AnyElement {
    if matches!(os(), Os::Ios | Os::Android) {
        render_native_menu_button(key, glyph_kind, label, items)
    } else {
        render_desktop_fallback_menu(key, glyph_kind, label, items)
    }
}

fn build_menu_sheet_body(content_state: MobileAppState) -> AnyElement {
    let Some(menu) = content_state.pending_menu_sheet.get() else {
        return view().into_element();
    };
    provide_sheet_surface();
    let menu_tag = Rc::clone(&menu.tag);
    let action_rows: Vec<AnyElement> = menu
        .items
        .into_iter()
        .map(|entry| {
            let st = content_state.clone();
            let tag = Rc::clone(&menu_tag);
            let cb = entry.on_select;
            let close_on_select = entry.close_on_select;
            let tone = if entry.destructive {
                RowTone::Destructive
            } else {
                RowTone::Default
            };
            let mut row = ui_action_row(entry.label, tone, entry.glyph, RowTrailing::None)
                .on_press(move || {
                    cb();
                    if close_on_select
                        && st.pending_menu_sheet.with_untracked(|cur| {
                            cur.as_ref().is_some_and(|s| Rc::ptr_eq(&s.tag, &tag))
                        })
                    {
                        st.pending_menu_sheet.set(None);
                    }
                });
            if entry.checked {
                row = row.child(glyph_px(
                    16.0,
                    || Glyph::Check,
                    || color(accent_blue_text()),
                ));
            }
            row.into_element()
        })
        .collect();
    let cancel_state = content_state.clone();
    let cancel_group = ui_inset_group(vec![
        ui_action_row(
            tr("取消", "Cancel"),
            RowTone::Accent,
            None,
            RowTrailing::None,
        )
        .on_press(move || cancel_state.pending_menu_sheet.set(None))
        .into_element(),
    ]);
    let bottom_pad = safe_area().bottom.0.max(16.0);
    ui_col()
        .w_full()
        .px_4()
        .pt_2()
        .pb(px(bottom_pad))
        .gap_3()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 * 0.65).max(200.0)))
                .child(ui_inset_group(action_rows)),
        )
        .child(cancel_group)
        .into_element()
}

/// Content-sized action sheet for header overflow actions and pickers on non-Phone UIKit hosts.
pub fn mobile_menu_sheet_host(state: MobileAppState) -> impl IntoElement {
    let sheet_state = state.clone();
    let esc_state = state.clone();
    bind_escape_while(
        move || esc_state.pending_menu_sheet.with(Option::is_some),
        When::Always,
        move || state.pending_menu_sheet.set(None),
    );

    let close_state = sheet_state.clone();
    let content_state = sheet_state.clone();
    let title_state = sheet_state.clone();

    sheet()
        .open(move || Some(sheet_state.pending_menu_sheet.with(Option::is_some)))
        .side(Placement::Bottom)
        .auto_focus(false)
        .accessibility_label(move || {
            title_state
                .pending_menu_sheet
                .with(|opt| opt.as_ref().map(|s| s.title.clone()))
        })
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("关闭菜单", "Dismiss actions"))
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
            if let SheetEvent::OpenChange(false, _) = ev {
                close_state.pending_menu_sheet.set(None);
            }
        })
        .child(dynamic(move || {
            build_menu_sheet_body(content_state.clone())
        }))
}

/// Presents native confirmation for a destructive action via [`nsh_base::alert_dialog()`]
/// and runs `on_confirm` only when approved.
pub fn confirm_destructive(
    state: &MobileAppState,
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    action_label: impl Into<SharedString>,
    on_confirm: impl FnOnce() + 'static,
) {
    if state.pending_menu_sheet.with_untracked(Option::is_some) {
        state.pending_menu_sheet.set(None);
    }
    let cancel_label = t(ui_lang(state.langs), "取消", "Cancel");
    let once = Cell::new(Some(Box::new(on_confirm) as Box<dyn FnOnce()>));
    let answer = alert_dialog()
        .title(title)
        .description(message)
        .cancel("cancel", cancel_label)
        .destructive("confirm", action_label)
        .show();
    state.set_active_alert_closer(answer.closer());
    let clear_state = state.clone();
    state.root_owner.run(move || {
        spawn(async move {
            let confirmed = answer
                .await
                .is_ok_and(|res| res.action.as_deref() == Some("confirm"));
            clear_state.set_active_alert_closer(None);
            if confirmed && let Some(cb) = once.take() {
                cb();
            }
        });
    });
}
