//! Single-flow Edit & Resend bottom sheet (`nsh_base::sheet`, grouped form sections).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Cancel / Send actions: `MOTION_PRESS_MS` ease-out opacity feedback (`ui_touch_sheet_action`).
//! - Method chips: `MOTION_PRESS_MS` ease-out selection tint + `PRESS_SCALE`.

use nsh_base::{SheetDetent, SheetEvent, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_core::present;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{set_clipboard, tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::Glyph;
use zniff_ui::kit::{
    RADIUS_SHEET_TOUCH, StatusTone, TOUCH_ROW_MIN_PT, TypeRole, apply_type_role, bind_escape_while,
    provide_sheet_surface, status_tone_for, touch_keyboard_bottom_pad, touch_sheet_bg,
    ui_cell_text_input, ui_cell_text_input_sized, ui_chip, ui_col, ui_group_section, ui_group_text,
    ui_grouped_page_column, ui_icon_chip, ui_inset_group, ui_row, ui_row_between,
    ui_selectable_text, ui_status_code, ui_touch_sheet_action, ui_touch_sheet_header,
    ui_value_slot_row,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{backdrop_scrim, border_divider, fg_muted, fg_primary, status_err_fg};

use crate::replay::{ReplayOutcome, execute_mobile_replay};
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;
use crate::ui_helpers::{empty_cell_row, tappable_kv_row};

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
    let capturing = state.capturing;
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
                        .child(replay_request_group(draft, capturing, langs))
                        .child(replay_headers_group(draft))
                        .child(replay_body_group(draft))
                        .child(replay_result_group(state, langs)),
                ),
        ))
}

fn replay_request_group(
    draft: Signal<crate::replay::ReplayDraft>,
    capturing: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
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

    let footer = move || {
        let lang = ui_lang(langs);
        SharedString::from(if capturing.get() {
            t(
                lang,
                "抓包开启中：重放请求将经过当前规则并记录到列表",
                "Capture active: replay runs through active rules and logs to list",
            )
        } else {
            t(
                lang,
                "抓包未开启：请求将直连源站发送",
                "Capture off: request will be sent directly to origin",
            )
        })
    };

    ui_group_section(
        ui_group_text(tr("请求", "Request")),
        Some(footer.into_reactive()),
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

fn replay_result_group(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let result_sig = state.replay_result;
    when(
        move || result_sig.with(Option::is_some),
        move || {
            let st = state.clone();
            dynamic(move || match result_sig.get() {
                Some(Ok(outcome)) => replay_ok_sections(st.clone(), &outcome, langs).into_element(),
                Some(Err(err)) => replay_err_section(&err).into_element(),
                None => view().into_element(),
            })
        },
    )
}

fn replay_ok_sections(
    state: MobileAppState,
    outcome: &ReplayOutcome,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let mut col = ui_grouped_page_column()
        .pt_0()
        .child(replay_summary_group(state.clone(), outcome));
    if !outcome.headers.is_empty() {
        col = col.child(replay_response_headers_group(
            state,
            &outcome.headers,
            langs,
        ));
    }
    col.child(replay_response_body_group(outcome))
}

fn replay_summary_group(state: MobileAppState, outcome: &ReplayOutcome) -> impl IntoElement {
    let status_label = if outcome.status_text.trim().is_empty() {
        outcome.status.to_string()
    } else {
        format!("{} {}", outcome.status, outcome.status_text.trim())
    };
    let tone = status_tone_for(Some(outcome.status), false, false);
    let metrics = ui_row()
        .gap_2()
        .items_center()
        .child(
            apply_type_role(
                mono(format!("{} ms", outcome.elapsed_ms)),
                TypeRole::Caption,
            )
            .tabular_nums()
            .text_color(fg_muted()),
        )
        .child(apply_type_role(text("·"), TypeRole::Caption).text_color(fg_muted()))
        .child(
            apply_type_role(mono(present::bytes(outcome.body.len())), TypeRole::Caption)
                .tabular_nums()
                .text_color(fg_muted()),
        );

    let status_row = ui_row_between()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_3()
        .items_center()
        .child(ui_status_code(status_label, move || tone))
        .child(metrics);
    let mut rows = vec![status_row.into_element()];

    if !outcome.body.is_empty() {
        let copied_body = outcome.formatted_body();
        let cp_state = state;
        let copy_row = ui_row_between()
            .w_full()
            .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
            .px_4()
            .py_2()
            .items_center()
            .child(
                apply_type_role(text(tr("响应操作", "Response Actions")), TypeRole::Body)
                    .text_color(fg_primary()),
            )
            .child(
                ui_icon_chip(Glyph::Copy, tr("复制响应", "Copy Body"), move || {
                    set_clipboard(copied_body.clone());
                    cp_state.notify("已复制响应正文", "Copied response body", false);
                })
                .test_id("replay-copy-body"),
            );
        rows.push(copy_row.into_element());
    }

    ui_group_section(
        ui_group_text(tr("响应摘要", "Response Summary")),
        None,
        ui_inset_group(rows),
    )
}

fn replay_response_headers_group(
    state: MobileAppState,
    headers: &[(String, String)],
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let count = headers.len();
    let header_title = move || match ui_lang(langs) {
        Lang::Zh => SharedString::from(format!("响应头 · {count}")),
        Lang::En => SharedString::from(format!("Response Headers · {count}")),
    };
    let rows: Vec<AnyElement> = headers
        .iter()
        .map(|(k, v)| {
            let key_toast = k.clone();
            let val_copy = v.clone();
            let st = state.clone();
            tappable_kv_row(k.clone(), v.clone(), Some(3), true, move || {
                set_clipboard(val_copy.clone());
                st.notify(
                    &format!("已复制 {key_toast}"),
                    &format!("Copied {key_toast}"),
                    false,
                );
            })
        })
        .collect();
    ui_group_section(
        Some(header_title.into_reactive()),
        None,
        ui_inset_group(rows),
    )
}

fn replay_response_body_group(outcome: &ReplayOutcome) -> impl IntoElement {
    let row = if outcome.body.is_empty() {
        empty_cell_row(tr("无响应正文", "Empty response body"))
    } else {
        let formatted = outcome.formatted_body();
        ui_col()
            .w_full()
            .px_4()
            .py_3()
            .child(
                ui_selectable_text(apply_type_role(mono(formatted), TypeRole::Mono))
                    .w_full()
                    .text_color(fg_primary()),
            )
            .into_element()
    };
    ui_group_section(
        ui_group_text(tr("响应正文", "Response Body")),
        None,
        ui_inset_group(vec![row]),
    )
}

fn replay_err_section(err: &str) -> impl IntoElement {
    let header_row = ui_value_slot_row(
        tr("请求失败", "Request Failed"),
        ui_status_code("ERR", || StatusTone::Failed),
    );
    let err_row = ui_col().w_full().px_4().py_3().child(
        ui_selectable_text(apply_type_role(mono(err.to_string()), TypeRole::Mono))
            .w_full()
            .text_color(status_err_fg()),
    );
    ui_group_section(
        ui_group_text(tr("响应结果", "Response")),
        None,
        ui_inset_group(vec![header_row.into_element(), err_row.into_element()]),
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
        let res = execute_mobile_replay(&current).await;
        state.replay_result.set(Some(res));
        state.replay_running.set(false);
    });
}
