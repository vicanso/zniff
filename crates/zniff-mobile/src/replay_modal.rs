//! Single-flow Edit & Resend bottom sheet (`nsh_base::sheet`, grouped form sections).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Cancel / Send actions: `MOTION_PRESS_MS` ease-out opacity feedback (`ui_touch_sheet_action`).
//! - Method chips: `MOTION_PRESS_MS` ease-out selection tint + `PRESS_SCALE`.

use std::time::Duration;

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, TypeRole, apply_type_role, bind_escape_while, provide_sheet_surface,
    touch_keyboard_bottom_pad, touch_sheet_bg, ui_cell_text_input, ui_cell_text_input_sized,
    ui_chip, ui_col, ui_group_section, ui_group_text, ui_grouped_page_column, ui_inset_group,
    ui_selectable_text, ui_touch_sheet_action, ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{backdrop_scrim, border_divider, fg_primary};

use crate::replay::{execute_http_direct, execute_via_nsh_fetch};
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;

const REPLAY_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];

pub fn replay_modal_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.replay_open;
    let send_state = state.clone();
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(move || open.get(), When::Auto, move || open.set(false));

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("编辑并重放", "Edit & Resend"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整重放面板", "Resize replay sheet"))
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
            let s_st = send_state.clone();
            let b_st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(replay_sheet_top_bar(s_st, open))
                    .child(replay_sheet_scroll_body(b_st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn replay_sheet_top_bar(state: MobileAppState, open: Signal<bool>) -> impl IntoElement {
    let draft = state.replay_draft;
    let running = state.replay_running;
    let langs = ui_langs();
    let send_disabled = move || running.get() || draft.with(|d| d.url.trim().is_empty());

    let cancel_btn = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || {
            open.set(false);
        },
    );
    let send_btn = ui_touch_sheet_action(
        move || match (running.get(), ui_lang(langs)) {
            (true, Lang::Zh) => SharedString::from("发送中…"),
            (true, Lang::En) => SharedString::from("Sending…"),
            (false, Lang::Zh) => SharedString::from("发送"),
            (false, Lang::En) => SharedString::from("Send"),
        },
        true,
        send_disabled,
        move || trigger_replay_send(state.clone()),
    );

    ui_touch_sheet_header(
        tr("编辑并重放", "Edit & Resend"),
        Some(cancel_btn.into_element()),
        Some(send_btn.into_element()),
    )
}

fn replay_sheet_scroll_body(state: MobileAppState) -> impl IntoElement {
    let draft = state.replay_draft;
    let result = state.replay_result;
    let langs = ui_langs();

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
                        .child(replay_request_group(draft))
                        .child(replay_headers_group(draft))
                        .child(replay_body_group(draft))
                        .child(replay_result_group(result, langs)),
                ),
        ))
}

fn replay_request_group(draft: Signal<crate::replay::ReplayDraft>) -> impl IntoElement {
    let method_row = scroll().horizontal().w_full().child(
        view()
            .flex_row()
            .px_4()
            .py_2p5()
            .gap_2()
            .items_center()
            .children(REPLAY_METHODS.iter().copied().map(move |m| {
                ui_chip(
                    m,
                    move || draft.with(|d| d.method.eq_ignore_ascii_case(m)),
                    true,
                )
                .on_press(move || {
                    draft.update(|d| d.method = m.to_string());
                })
            })),
    );

    let url_row = ui_cell_text_input(
        move || draft.with(|d| d.url.clone()),
        tr("请求 URL", "URL"),
        "https://api.vicanso.dev/...",
        move |next| draft.update(|d| d.url = next.to_string()),
    )
    .style_with(|s| {
        s.font_family(move || {
            nsh_base::theme()
                .font_mono
                .clone()
                .unwrap_or_else(|| "Menlo".into())
        })
    });

    ui_group_section(
        ui_group_text(tr("请求", "Request")),
        None,
        ui_inset_group(vec![method_row.into_element(), url_row.into_element()]),
    )
}

fn replay_headers_group(draft: Signal<crate::replay::ReplayDraft>) -> impl IntoElement {
    ui_group_section(
        ui_group_text(tr("请求头（每行 Key: Value）", "Headers")),
        None,
        ui_inset_group(vec![
            ui_cell_text_input_sized(
                move || draft.with(|d| d.headers_text.clone()),
                tr("请求头", "Headers"),
                "Accept: application/json",
                120.0,
                true,
                move |next| draft.update(|d| d.headers_text = next.to_string()),
            )
            .style_with(|s| {
                s.font_family(move || {
                    nsh_base::theme()
                        .font_mono
                        .clone()
                        .unwrap_or_else(|| "Menlo".into())
                })
            })
            .into_element(),
        ]),
    )
}

fn replay_body_group(draft: Signal<crate::replay::ReplayDraft>) -> impl IntoElement {
    ui_group_section(
        ui_group_text(tr("请求正文", "Body")),
        None,
        ui_inset_group(vec![
            ui_cell_text_input_sized(
                move || draft.with(|d| d.body_text.clone()),
                tr("请求体", "Body"),
                "{}",
                160.0,
                true,
                move |next| draft.update(|d| d.body_text = next.to_string()),
            )
            .style_with(|s| {
                s.font_family(move || {
                    nsh_base::theme()
                        .font_mono
                        .clone()
                        .unwrap_or_else(|| "Menlo".into())
                })
            })
            .into_element(),
        ]),
    )
}

fn replay_result_group(
    result: Signal<Option<Result<crate::replay::ReplayOutcome, String>>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    when(
        move || result.with(Option::is_some),
        move || {
            ui_group_section(
                ui_group_text(tr("响应结果", "Response")),
                None,
                ui_inset_group(vec![
                    ui_col()
                        .w_full()
                        .px_4()
                        .py_3()
                        .child(
                            ui_selectable_text(apply_type_role(
                                mono(move || {
                                    let lang = ui_lang(langs);
                                    result.with(|opt| match opt {
                                        Some(Ok(ok)) => SharedString::from(format!(
                                            "HTTP {} {} ({}ms)\n{}",
                                            ok.status,
                                            ok.status_text,
                                            ok.elapsed_ms,
                                            ok.body_preview()
                                        )),
                                        Some(Err(err)) => match lang {
                                            Lang::Zh => {
                                                SharedString::from(format!("请求失败：{err}"))
                                            }
                                            Lang::En => SharedString::from(format!("Error: {err}")),
                                        },
                                        None => SharedString::default(),
                                    })
                                }),
                                TypeRole::Mono,
                            ))
                            .text_color(fg_primary()),
                        )
                        .into_element(),
                ]),
            )
        },
    )
}

fn trigger_replay_send(state: MobileAppState) {
    if state.replay_running.get_untracked() {
        return;
    }
    let current = state.replay_draft.get_untracked();
    if current.url.trim().is_empty() {
        return;
    }
    state.replay_running.set(true);
    state.replay_result.set(None);
    spawn(async move {
        let res = if current.url.trim().starts_with("http://") {
            let hdrs = current.parsed_headers();
            execute_http_direct(
                &current.method,
                &current.url,
                &hdrs,
                current.body_text.as_bytes(),
                Duration::from_secs(10),
            )
            .await
        } else {
            execute_via_nsh_fetch(&current).await
        };
        state.replay_result.set(Some(res));
        state.replay_running.set(false);
    });
}
