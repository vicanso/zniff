//! CA PKCS#12 (.p12) import/export bottom sheet (`nsh_base::sheet`).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Cancel action & grouped action rows: `MOTION_PRESS_MS` ease-out press highlight without scale jump.

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::ca::MIN_P12_EXPORT_PASSWORD_LEN;
use zniff_ui::context::{tr, tr_opt};
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, RowTone, RowTrailing, TypeRole, apply_type_role, bind_escape_while,
    provide_sheet_surface, touch_keyboard_bottom_pad, touch_sheet_bg, ui_action_row,
    ui_cell_text_input, ui_col, ui_group_section, ui_group_text, ui_grouped_page_column,
    ui_inset_group, ui_touch_sheet_action, ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{backdrop_scrim, border_divider, status_err_fg};

use crate::ca_manager::{
    build_export_p12_command_in, import_p12_into_dir_in, request_host_p12_import,
};
use crate::host_bridge::decode_base64;
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;

/// Renders the PKCS#12 export & import sheet attached to Settings.
pub fn p12_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.p12_sheet_open;
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(move || open.get(), When::Auto, move || open.set(false));

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("证书 .p12", "Certificate .p12"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整证书面板", "Resize certificate sheet"))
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
            if let SheetEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(dynamic(move || {
            let b_st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(p12_sheet_top_bar(open))
                    .child(p12_sheet_scroll_body(b_st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn p12_sheet_top_bar(open: Signal<bool>) -> impl IntoElement {
    let cancel_btn = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || {
            open.set(false);
        },
    );
    ui_touch_sheet_header(
        tr("证书 .p12", "Certificate .p12"),
        Some(cancel_btn.into_element()),
        None,
    )
}

fn p12_sheet_scroll_body(state: MobileAppState) -> impl IntoElement {
    scroll()
        .w_full()
        .max_h(move || px((window().height.0 * 0.82).max(280.0)))
        .child(uncull_nested_scroll(
            view()
                .w_full()
                .px_4()
                .pt_2()
                .pb(move || touch_keyboard_bottom_pad(24.0))
                .child(
                    ui_grouped_page_column()
                        .child(p12_export_group(state.clone()))
                        .child(p12_base64_group(state)),
                ),
        ))
}

fn p12_export_group(state: MobileAppState) -> impl IntoElement {
    let pwd = state.p12_password;
    let export_s = state.clone();
    let host_s = state;

    let password_invalid = move || {
        let cur = pwd.get();
        !cur.is_empty() && cur.chars().count() < MIN_P12_EXPORT_PASSWORD_LEN
    };
    let export_disabled = move || pwd.with(|s| s.chars().count() < MIN_P12_EXPORT_PASSWORD_LEN);

    ui_col()
        .w_full()
        .gap_1p5()
        .child(ui_group_section(
            ui_group_text(tr(
                ".p12 保护口令（至少 6 位）",
                "PKCS#12 Password (>= 6 chars)",
            )),
            None,
            ui_inset_group(vec![
                ui_cell_text_input(
                    move || pwd.get(),
                    tr(".p12 保护密码", "PKCS#12 Password"),
                    tr("输入口令（至少 6 位）", "Password (>= 6 chars)"),
                    move |next| pwd.set(next.to_string()),
                )
                .masked(|| true)
                .into_element(),
                ui_action_row(
                    tr("导出 .p12", "Export .p12"),
                    RowTone::Accent,
                    None,
                    RowTrailing::None,
                )
                .disabled(export_disabled)
                .on_press(move || {
                    if export_disabled() {
                        return;
                    }
                    let pass = export_s.p12_password.get_untracked();
                    match build_export_p12_command_in(&export_s.ca_dir, &pass, export_s.lang()) {
                        Ok(cmd) => {
                            export_s.host.post(cmd);
                            export_s.notify("已生成 .p12 导出", "PKCS#12 bundle exported", false);
                        }
                        Err(err) => export_s.notify_raw(err, true),
                    }
                })
                .into_element(),
                p12_pick_file_row(host_s).into_element(),
            ]),
        ))
        .child(when(password_invalid, move || {
            view().w_full().px_4().child(
                apply_type_role(
                    text(tr(
                        "口令至少需要 6 个字符",
                        "Password must be at least 6 characters",
                    )),
                    TypeRole::Caption,
                )
                .text_color(status_err_fg()),
            )
        }))
}

fn p12_pick_file_row(state: MobileAppState) -> nsh_base::ButtonElement {
    ui_action_row(
        tr("从文件导入", "Pick .p12 File"),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .test_id("p12-pick-file")
    .on_press(move || {
        let st = state.clone();
        let pass = st.p12_password.get_untracked();
        let owner = st.root_owner;
        owner.run(move || {
            spawn(async move {
                match st.host.call(request_host_p12_import(pass)).await {
                    Ok(reply) => {
                        let trusted_override = reply.get("trusted").and_then(|v| v.as_bool());
                        st.finish_ca_p12_import(trusted_override).await;
                    }
                    Err(err) => st.notify_raw(err, true),
                }
            });
        });
    })
}

fn p12_base64_group(state: MobileAppState) -> impl IntoElement {
    let paste_b64 = state.p12_paste_b64;
    let b64_empty = move || paste_b64.with(|s| s.trim().is_empty());

    ui_group_section(
        ui_group_text(tr("Base64 导入", "Base64 Import")),
        None,
        ui_inset_group(vec![
            ui_cell_text_input(
                move || paste_b64.get(),
                tr("Base64 .p12 内容", "Base64 .p12 payload"),
                "MII...",
                move |next| paste_b64.set(next.to_string()),
            )
            .into_element(),
            ui_action_row(
                tr("导入", "Import"),
                RowTone::Accent,
                None,
                RowTrailing::None,
            )
            .test_id("p12-import-b64")
            .disabled(b64_empty)
            .on_press(move || {
                if b64_empty() {
                    return;
                }
                let raw = paste_b64.get_untracked();
                let pass = state.p12_password.get_untracked();
                let Some(bytes) = decode_base64(raw.trim()) else {
                    state.notify("Base64 解码失败", "Invalid base64 .p12 data", true);
                    return;
                };
                match import_p12_into_dir_in(&state.ca_dir, &bytes, &pass, state.lang()) {
                    Ok(_) => {
                        let st = state.clone();
                        let owner = st.root_owner;
                        owner.run(move || {
                            spawn(async move {
                                st.finish_ca_p12_import(None).await;
                            });
                        });
                    }
                    Err(err) => state.notify_raw(err, true),
                }
            })
            .into_element(),
        ]),
    )
}
