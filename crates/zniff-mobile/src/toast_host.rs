//! Mobile Toast overlay hosts anchored at the top safe area for both root tabs and active modals.

use nsh_base::{Anchor, ToastTransitionStatus, toast_stack};
use nsh_core::prelude::*;
use zniff_ui::context::tr_opt;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, TypeRole, apply_type_role, ui_icon_button, ui_pick, ui_row,
    ui_toast_card,
};
use zniff_ui::theme::{fg_muted, fg_primary, status_err_fg, status_ok_fg};

use crate::state::MobileAppState;

/// Root-level toast stack shown near the top bar when no `Sheet` or `Dialog` modal owns the top window layer.
pub fn mobile_root_toast_host(state: MobileAppState) -> impl IntoElement {
    let toasts = state.toasts;
    let filter_open = state.filter_sheet_open;
    let replay_open = state.replay_open;
    let p12_open = state.p12_sheet_open;
    let group_open = state.rule_group_sheet.open;
    let examples_open = state.rule_group_sheet.examples_open;
    let disclosure_open = state.vpn_disclosure_open;
    let guard_open = state.ca_guard_open;
    let bypass_open = state.bypass_sheet_open;
    let quick_rule_open = state.quick_rule.open;
    let top_inset = safe_area().top.0;
    toast_host_layer(
        state,
        move || {
            !filter_open.get()
                && !replay_open.get()
                && !p12_open.get()
                && !group_open.get()
                && !examples_open.get()
                && !disclosure_open.get()
                && !guard_open.get()
                && !bypass_open.get()
                && !quick_rule_open.get()
                && !toasts.with(Vec::is_empty)
        },
        top_inset + 52.0,
    )
}

/// Modal-scoped toast stack rendered inside an active `sheet()` or `ui_modal()` (`Tag::Modal`)
/// so toasts remain visible above `UISheetPresentationController` / dialog backdrops.
pub fn mobile_modal_toast_host(
    state: MobileAppState,
    modal_open: impl Fn() -> bool + 'static,
) -> impl IntoElement {
    let toasts = state.toasts;
    let top_inset = safe_area().top.0;
    toast_host_layer(
        state,
        move || modal_open() && !toasts.with(Vec::is_empty),
        top_inset + 14.0,
    )
}

fn toast_host_layer(
    state: MobileAppState,
    active: impl Fn() -> bool + 'static,
    top_pad: f32,
) -> impl IntoElement {
    when(active, move || {
        let expanded_sig = state.toast_expanded;
        cleanup(move || {
            let _ = expanded_sig.try_set(false);
        });
        let toasts = state.toasts;
        let card_state = state.clone();
        overlay()
            .inset_0()
            .flex_col()
            .items_center()
            .justify_start()
            .pt(px(top_pad))
            .px_3()
            .pointer_events(PointerEvents::None)
            .child(
                toast_stack()
                    .placement(Anchor::TopCenter)
                    .close_on_escape(false)
                    .w(move || px((window().width.0 - 24.0).clamp(240.0, 366.0)))
                    .max_w(move || px((window().width.0 - 24.0).max(220.0)))
                    .pointer_events(PointerEvents::Auto)
                    .on_expanded_change(move |expanded: &bool| expanded_sig.set(*expanded))
                    .child(each(
                        move || toasts.get(),
                        |item| item.id,
                        move |entry, _| toast_item_card(card_state.clone(), entry),
                    )),
            )
    })
}

fn toast_item_card(
    state: MobileAppState,
    entry: ReadSignal<crate::state::MobileToastItem>,
) -> impl IntoElement {
    let item = entry.get_untracked();
    let toast_id = item.id;
    let is_err = item.is_error;
    let dismiss_state = state.clone();
    let btn_state = state;

    ui_toast_card(
        move || is_err,
        move || {
            dismiss_state.dismiss_toast(toast_id);
        },
    )
    .transition_status(move || {
        entry.with(|cur| {
            if cur.id == toast_id {
                cur.status
            } else {
                ToastTransitionStatus::Ending
            }
        })
    })
    .accessibility_label(Some(SharedString::from(item.message.clone())))
    .child(
        ui_row()
            .w_full()
            .pl_3p5()
            .pr_1p5()
            .py_1p5()
            .gap_2()
            .child(glyph_px(
                16.0,
                move || ui_pick(is_err, Glyph::Alert, Glyph::Check),
                move || color(ui_pick(is_err, status_err_fg(), status_ok_fg())),
            ))
            .child(
                apply_type_role(text(item.message), TypeRole::Label)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(3)
                    .text_color(if is_err {
                        status_err_fg()
                    } else {
                        fg_primary()
                    }),
            )
            .child(
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .accessibility_label(tr_opt("关闭通知", "Dismiss notification"))
                    .on_press(move || {
                        btn_state.dismiss_toast(toast_id);
                    })
                    .child(glyph_px(12.0, || Glyph::Close, || color(fg_muted()))),
            ),
    )
}
