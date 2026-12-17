//! Single-flow Edit & Resend modal extracted from `detail_page.rs`.

use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    ui_col, ui_group_label, ui_modal, ui_modal_footer, ui_modal_header, ui_row, ui_text_input,
    ui_text_input_sized,
};
use zniff_ui::theme::{fg_muted, fg_primary};

use crate::replay::{execute_http_direct, execute_via_nsh_fetch};
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::{mobile_outline_button, mobile_primary_button, mobile_section_card};

pub fn replay_modal_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.replay_open;
    let send_state = state.clone();
    let body_state = state;

    ui_modal(
        move || open.get(),
        tr_opt("编辑并重放请求", "Edit & Resend Request"),
        move || open.set(false),
    )
    .escape_when(nsh_core::keymap::When::Always)
    .width(320.0, 560.0)
    .header(move || {
        ui_modal_header(
            tr("编辑并重放请求", "Edit & Resend"),
            None,
            move || open.set(false),
        )
        .into_element()
    })
    .footer(move || replay_modal_footer(send_state.clone(), open))
    .render(move || replay_modal_body(body_state.clone()))
}

fn replay_modal_footer(state: MobileAppState, open: Signal<bool>) -> AnyElement {
    let running = state.replay_running;
    let langs = ui_langs();
    ui_modal_footer(
        Some(
            text(tr("单条请求重放", "Single-flow replay"))
                .text_size(move || scaled_px(12.0))
                .text_color(fg_muted())
                .into_element(),
        ),
        ui_row()
            .gap_2()
            .child(mobile_outline_button(tr("取消", "Cancel"), move || {
                open.set(false);
            }))
            .child(mobile_primary_button(
                move || {
                    let lang = ui_lang(langs);
                    match (running.get(), lang) {
                        (true, Lang::Zh) => SharedString::from("发送中…"),
                        (true, Lang::En) => SharedString::from("Sending…"),
                        (false, Lang::Zh) => SharedString::from("发送请求"),
                        (false, Lang::En) => SharedString::from("Send"),
                    }
                },
                move || trigger_replay_send(state.clone()),
            )),
    )
    .into_element()
}

fn replay_modal_body(state: MobileAppState) -> AnyElement {
    let open = state.replay_open;
    let draft = state.replay_draft;
    let result = state.replay_result;
    let toast_state = state;
    let langs = ui_langs();

    ui_col()
        .w_full()
        .p_4()
        .gap_3()
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .items_end()
                .child(
                    ui_col()
                        .w(px(96.0))
                        .gap_1()
                        .flex_shrink_0()
                        .child(ui_group_label(tr("方法", "Method")))
                        .child(
                            ui_text_input(
                                move || draft.with(|d| d.method.clone()),
                                tr("HTTP 方法", "Method"),
                                "GET",
                                move |next| draft.update(|d| d.method = next.to_string()),
                            )
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    open.set(false);
                                }
                            }),
                        ),
                )
                .child(
                    ui_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(ui_group_label(tr("请求 URL", "URL")))
                        .child(
                            ui_text_input(
                                move || draft.with(|d| d.url.clone()),
                                tr("请求 URL", "URL"),
                                "https://api.vicanso.dev/...",
                                move |next| draft.update(|d| d.url = next.to_string()),
                            )
                            .on_key_press(move |key: &str| {
                                if key == "Escape" {
                                    open.set(false);
                                }
                            }),
                        ),
                ),
        )
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr(
                    "请求头（每行 Key: Value）",
                    "Headers (one per line)",
                )))
                .child(
                    ui_text_input_sized(
                        move || draft.with(|d| d.headers_text.clone()),
                        tr("请求头", "Headers"),
                        "Accept: application/json",
                        84.0,
                        true,
                        move |next| draft.update(|d| d.headers_text = next.to_string()),
                    )
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            open.set(false);
                        }
                    }),
                ),
        )
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr("请求正文", "Body")))
                .child(
                    ui_text_input_sized(
                        move || draft.with(|d| d.body_text.clone()),
                        tr("请求体", "Body"),
                        "{}",
                        96.0,
                        true,
                        move |next| draft.update(|d| d.body_text = next.to_string()),
                    )
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            open.set(false);
                        }
                    }),
                ),
        )
        .child(when(
            move || result.with(Option::is_some),
            move || {
                mobile_section_card().child(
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
                                Lang::Zh => SharedString::from(format!("请求失败：{err}")),
                                Lang::En => SharedString::from(format!("Error: {err}")),
                            },
                            None => SharedString::default(),
                        })
                    })
                    .text_size(move || scaled_px(12.0))
                    .text_color(fg_primary()),
                )
            },
        ))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
        .into_element()
}

fn trigger_replay_send(state: MobileAppState) {
    if state.replay_running.get_untracked() {
        return;
    }
    let current = state.replay_draft.get_untracked();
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
