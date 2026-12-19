//! Desktop 6-digit PIN pairing bottom sheet (`nsh_base::sheet` + `ui_otp_input`).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Header Cancel / Pair actions: `MOTION_PRESS_MS` ease-out opacity feedback (`ui_touch_sheet_action`).

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::EllipsizeMode;
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    BadgeTone, RADIUS_LG, RADIUS_SHEET_TOUCH, TypeRole, apply_touch_micro, apply_type_role,
    bind_escape_while, provide_sheet_surface, touch_grouped_cell_bg, touch_keyboard_bottom_pad,
    touch_sheet_bg, ui_badge, ui_col, ui_otp_input, ui_row_between, ui_touch_sheet_action,
    ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{backdrop_scrim, border_divider, fg_muted, fg_primary, status_err_fg};

use crate::host_bridge::DiscoveredDesktop;
use crate::state::MobileAppState;
use crate::sync_client::{
    PairedDesktop, exchange_pair_code_with_peer, localize_sync_error, normalize_six_digit_code,
};
use crate::toast_host::mobile_modal_toast_host;

/// Reactive state slice backing the 6-digit PIN pairing sheet.
#[derive(Clone, Copy)]
pub struct PinPairSheetSignals {
    pub open: Signal<bool>,
    pub peer: Signal<Option<DiscoveredDesktop>>,
    pub draft: Signal<String>,
    pub error: Signal<Option<String>>,
    pub submitting: Signal<bool>,
}

impl PinPairSheetSignals {
    pub fn new() -> Self {
        Self {
            open: signal(false),
            peer: signal(None),
            draft: signal(String::new()),
            error: signal(None),
            submitting: signal(false),
        }
    }
}

impl Default for PinPairSheetSignals {
    fn default() -> Self {
        Self::new()
    }
}

fn same_peer_identity(a: &DiscoveredDesktop, b: &DiscoveredDesktop) -> bool {
    a.id == b.id && a.host == b.host && a.port == b.port
}

impl MobileAppState {
    /// Opens the PIN pairing sheet for `peer`, preserving typed draft across `A -> A'` refreshes
    /// and resetting draft/error cleanly on `A -> B` switches or fresh opens.
    pub fn open_pin_pair_sheet(&self, peer: DiscoveredDesktop) {
        let keep_existing = self.pin_pair_sheet.open.get_untracked()
            && self
                .pin_pair_sheet
                .peer
                .with_untracked(|cur| cur.as_ref().is_some_and(|p| same_peer_identity(p, &peer)));
        self.pin_pair_sheet.peer.set(Some(peer));
        if !keep_existing {
            self.pin_pair_sheet.draft.set(String::new());
            self.pin_pair_sheet.error.set(None);
            self.pin_pair_sheet.submitting.set(false);
            self.pin_pair_sheet.open.set(true);
        }
    }

    /// Dismisses the PIN pairing sheet and resets all transient input/error state.
    pub fn close_pin_pair_sheet(&self) {
        self.pin_pair_sheet.open.set(false);
        self.pin_pair_sheet.submitting.set(false);
        self.pin_pair_sheet.error.set(None);
        self.pin_pair_sheet.draft.set(String::new());
        self.pin_pair_sheet.peer.set(None);
    }

    /// Updates the 6-digit numeric PIN draft and clears stale inline error feedback when edited.
    pub fn set_pin_pair_draft(&self, raw: &str) {
        let clean: String = raw.chars().filter(char::is_ascii_digit).take(6).collect();
        if self.pin_pair_sheet.draft.get_untracked() != clean {
            self.pin_pair_sheet.draft.set(clean);
            self.pin_pair_sheet.error.set(None);
        }
    }

    /// Submits the entered 6-digit PIN to the selected mDNS desktop peer's `/api/pair/exchange`.
    pub fn submit_pin_pair(&self) {
        if self.pin_pair_sheet.submitting.get_untracked() || self.sync_busy.get_untracked() {
            return;
        }
        let Some(peer) = self.pin_pair_sheet.peer.get_untracked() else {
            return;
        };
        let raw = self.pin_pair_sheet.draft.get_untracked();
        let Some(pin) = normalize_six_digit_code(&raw) else {
            let msg = localize_sync_error("pin bad_request", self.lang());
            self.pin_pair_sheet.error.set(Some(msg));
            return;
        };
        self.pin_pair_sheet.error.set(None);
        self.pin_pair_sheet.submitting.set(true);
        self.sync_busy.set(true);
        let st = self.clone();
        let device_name = format!("zniff-mobile ({})", std::env::consts::OS);
        let platform = std::env::consts::OS.to_string();
        spawn(async move {
            let res = exchange_pair_code_with_peer(&peer, &pin, &device_name, &platform).await;
            st.finish_pin_pair_submit(res);
        });
    }

    fn finish_pin_pair_submit(&self, res: Result<PairedDesktop, String>) {
        self.pin_pair_sheet.submitting.set(false);
        self.sync_busy.set(false);
        match res {
            Ok(paired) => {
                let is_usb = paired.is_usb_direct();
                let desktop_name = paired.desktop_name.clone();
                self.update_paired_desktop(Some(paired));
                self.close_pin_pair_sheet();
                if is_usb {
                    self.notify(
                        &format!("已通过 USB 直连配对 {desktop_name}"),
                        &format!("Paired via USB Direct with {desktop_name}"),
                        false,
                    );
                } else {
                    self.notify("桌面配对成功", "Paired with desktop", false);
                }
            }
            Err(err) => {
                if matches!(err.as_str(), "pin locked" | "pin expired" | "pin used") {
                    self.pin_pair_sheet.draft.set(String::new());
                }
                let detail = localize_sync_error(&err, self.lang());
                self.pin_pair_sheet.error.set(Some(detail.clone()));
                self.notify(
                    &format!("配对失败：{detail}"),
                    &format!("Pair failed: {detail}"),
                    true,
                );
            }
        }
    }
}

/// Bottom sheet overlay prompting for the desktop's 6-digit PIN when pairing via Search Network.
pub fn pin_pair_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.pin_pair_sheet.open;
    let esc_state = state.clone();
    let change_state = state.clone();
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(
        move || open.get(),
        When::Auto,
        move || {
            esc_state.close_pin_pair_sheet();
        },
    );

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Medium])
        .auto_focus(false)
        .accessibility_label(tr_opt("输入配对码", "Enter Pairing PIN"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整配对面板高度", "Resize pairing sheet"))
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
                change_state.close_pin_pair_sheet();
            }
        })
        .child(dynamic(move || {
            let st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(pin_pair_sheet_top_bar(st.clone()))
                    .child(pin_pair_sheet_body(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn pin_pair_sheet_top_bar(state: MobileAppState) -> impl IntoElement {
    let draft = state.pin_pair_sheet.draft;
    let submitting = state.pin_pair_sheet.submitting;
    let cancel_state = state.clone();
    let submit_state = state;

    let cancel_btn = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        move || submitting.get(),
        move || cancel_state.close_pin_pair_sheet(),
    );
    let pair_btn = ui_touch_sheet_action(
        tr("配对", "Pair"),
        true,
        move || submitting.get() || draft.with(|d| d.len() != 6),
        move || submit_state.submit_pin_pair(),
    );
    ui_touch_sheet_header(
        tr("输入 6 位配对码", "Enter 6-Digit PIN"),
        Some(cancel_btn.into_element()),
        Some(pair_btn.into_element()),
    )
}

fn pin_pair_sheet_body(state: MobileAppState) -> impl IntoElement {
    let peer_sig = state.pin_pair_sheet.peer;
    let draft_sig = state.pin_pair_sheet.draft;
    let error_sig = state.pin_pair_sheet.error;
    let submitting_sig = state.pin_pair_sheet.submitting;
    let langs = ui_langs();
    let change_state = state.clone();
    let complete_state = state;

    scroll()
        .w_full()
        .max_h(move || px((window().height.0 * 0.72).max(240.0)))
        .child(uncull_nested_scroll(
            ui_col()
                .w_full()
                .px_4()
                .pt_3()
                .gap_4()
                .pb(move || touch_keyboard_bottom_pad(24.0))
                .child(pin_pair_peer_card(peer_sig, langs))
                .child(
                    apply_type_role(
                        text(tr(
                            "请在桌面端右下角「连接手机 → 协同配对」中查看 6 位数字配对码",
                            "Look at the 6-digit PIN under Connect Mobile → Pair Device on desktop",
                        )),
                        TypeRole::Body,
                    )
                    .text_color(fg_muted()),
                )
                .child(view().w_full().py_1().items_center().child(ui_otp_input(
                    move || draft_sig.get(),
                    tr_opt("6 位数字配对码", "6-digit pairing PIN"),
                    move || submitting_sig.get(),
                    move || error_sig.with(Option::is_some),
                    move |next| change_state.set_pin_pair_draft(next),
                    move |next| {
                        complete_state.set_pin_pair_draft(next);
                        complete_state.submit_pin_pair();
                    },
                )))
                .child(when(
                    move || submitting_sig.get(),
                    move || {
                        view().w_full().items_center().child(
                            apply_type_role(
                                text(tr("正在验证配对码…", "Verifying pairing PIN…")),
                                TypeRole::Caption,
                            )
                            .text_color(fg_muted()),
                        )
                    },
                ))
                .child(when(
                    move || error_sig.with(Option::is_some),
                    move || {
                        view().w_full().items_center().child(
                            apply_type_role(
                                text(move || error_sig.get().unwrap_or_default()),
                                TypeRole::Caption,
                            )
                            .text_color(status_err_fg()),
                        )
                    },
                )),
        ))
}

fn pin_pair_peer_card(
    peer_sig: Signal<Option<DiscoveredDesktop>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let is_usb = move || {
        peer_sig.with(|opt| {
            opt.as_ref()
                .is_some_and(|p| zniff_core::lan_addrs::is_usb_tether_host(&p.host))
        })
    };
    let name_text = move || -> SharedString {
        peer_sig
            .with(|opt| match opt.as_ref() {
                Some(p) if !p.name.is_empty() => p.name.clone(),
                _ => t(ui_lang(langs), "桌面端", "Desktop").to_string(),
            })
            .into()
    };
    let endpoint_text = move || -> SharedString {
        peer_sig
            .with(|opt| {
                opt.as_ref()
                    .map(|p| format!("{}:{}", p.host, p.port))
                    .unwrap_or_default()
            })
            .into()
    };
    ui_col()
        .w_full()
        .px_3()
        .py_2p5()
        .gap_1()
        .rounded(px(RADIUS_LG))
        .bg(touch_grouped_cell_bg())
        .child(
            ui_row_between()
                .gap_2()
                .child(
                    apply_type_role(text(name_text), TypeRole::Heading)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(move || scaled_px(TypeRole::Heading.touch_font_size_pt()))
                        .text_color(fg_primary()),
                )
                .child(when(is_usb, move || {
                    ui_badge(tr("USB 直连", "USB Direct"), BadgeTone::Ok).flex_shrink_0()
                })),
        )
        .child(
            apply_touch_micro(mono(endpoint_text))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_color(fg_muted()),
        )
}
