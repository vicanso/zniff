//! Grouped detail inspector sub-panels (`Overview`, `Headers`, `Body`, `Messages`, `LLM`).
//!
//! ## Motion Inventory
//! - Tap-to-copy KV rows: `MOTION_PRESS_MS` ease-out background switch (`bg_cell_pressed()`).

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_core::session::{Direction, Flow};
use zniff_ui::context::{set_clipboard, tr, ui_lang, ui_langs};
use zniff_ui::detail_timing::summary_timing_bar;
use zniff_ui::icon::Glyph;
use zniff_ui::kit::{
    RowTone, RowTrailing, status_tone_for, ui_action_row, ui_group_section, ui_group_text,
    ui_grouped_page_column, ui_inset_group, ui_stacked_row, ui_status_code, ui_value_row_mono,
    ui_value_slot_row,
};
use zniff_ui::llm_view::{LlmCopyKind, llm_stream_panel};
use zniff_ui::primitives::http_status_badge_label;
use zniff_ui::rule_badges::rule_badges_strip;

pub use crate::detail_body_mobile::body_panel;
use crate::state::{FlowDetailSnapshot, MobileAppState, MobileTab};
use crate::ui_helpers::{desktop_bridge_guidance_section, empty_cell_row, tappable_kv_row};

pub fn overview_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let d = state.detail_derived;
    let jump = state.clone();
    let bridge_st = state.clone();

    ui_grouped_page_column()
        .child(overview_summary_group(state.clone(), flow_sig, langs))
        .child(overview_query_params_section(
            state.clone(),
            d.query_params,
            langs,
        ))
        .child(overview_tls_toggle_section(state, flow_sig, langs))
        .child(ui_group_section(
            ui_group_text(tr("时序", "Timing")),
            None,
            ui_inset_group(vec![summary_timing_bar(d.timing).into_element()]),
        ))
        .child(overview_matched_rules_section(
            jump,
            d.rule_hits,
            d.rule_hit_summary,
            d.graphql_op,
        ))
        .child(desktop_bridge_guidance_section(
            bridge_st,
            "detail-bridge-open-sync",
            true,
        ))
}

fn overview_summary_group(
    state: MobileAppState,
    flow_sig: Signal<Option<FlowDetailSnapshot>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let status_row = ui_value_slot_row(
        tr("状态", "Status"),
        ui_status_code(
            move || SharedString::from(flow_status_label(flow_sig)),
            move || {
                flow_sig.with(|opt| match opt {
                    Some(snap) => status_tone_for(
                        snap.0.status,
                        snap.0.error.is_some(),
                        snap.0.is_tunnel_passthrough(),
                    ),
                    None => zniff_ui::kit::StatusTone::Pending,
                })
            },
        ),
    );
    let url_row = tappable_kv_row(
        "URL",
        move || {
            SharedString::from(
                flow_sig.with(|o| o.as_ref().map_or(String::new(), |s| s.0.url.clone())),
            )
        },
        Some(4),
        false,
        move || {
            let url =
                flow_sig.with_untracked(|o| o.as_ref().map_or(String::new(), |s| s.0.url.clone()));
            if !url.is_empty() {
                set_clipboard(url);
                state.notify("已复制 URL", "Copied URL", false);
            }
        },
    );
    let protocol_row = ui_value_row_mono(tr("协议", "Protocol"), move || {
        let lang = ui_lang(langs);
        SharedString::from(flow_sig.with(|o| {
            o.as_ref()
                .map_or(String::new(), |s| s.0.protocol.label_in(lang).to_string())
        }))
    });
    let elapsed_row = ui_value_row_mono(tr("耗时", "Elapsed"), move || {
        SharedString::from(flow_sig.with(|o| {
            o.as_ref()
                .and_then(|s| Flow::elapsed_ms(&s.0))
                .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"))
        }))
    });
    let size_row = ui_value_row_mono(tr("大小", "Size"), move || {
        SharedString::from(flow_sig.with(|o| {
            o.as_ref()
                .map_or_else(|| "-".to_string(), |s| present::bytes(s.0.transfer_bytes()))
        }))
    });

    ui_group_section(
        None,
        None,
        ui_inset_group(vec![
            status_row.into_element(),
            url_row,
            protocol_row.into_element(),
            elapsed_row.into_element(),
            size_row.into_element(),
        ]),
    )
}

fn overview_matched_rules_section(
    jump: MobileAppState,
    hits_sig: Signal<Vec<zniff_core::session::RuleHit>>,
    summary_sig: Signal<String>,
    gql_sig: Signal<String>,
) -> impl IntoElement {
    when(
        move || {
            !hits_sig.with(Vec::is_empty)
                || !summary_sig.with(String::is_empty)
                || !gql_sig.with(String::is_empty)
        },
        move || {
            let j = jump.clone();
            ui_group_section(
                ui_group_text(tr("命中的规则", "Matched Rules")),
                None,
                ui_inset_group(vec![
                    view()
                        .w_full()
                        .px_4()
                        .py_3()
                        .child(rule_badges_strip(
                            hits_sig,
                            summary_sig,
                            gql_sig,
                            move |_| {
                                j.pop_detail_route();
                                j.switch_tab(MobileTab::Rules);
                            },
                        ))
                        .into_element(),
                ]),
            )
        },
    )
}

fn overview_tls_toggle_section(
    state: MobileAppState,
    flow_sig: Signal<Option<FlowDetailSnapshot>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let only_sig = state.bypass_mode_only;
    let can_bypass = move || {
        !only_sig.get()
            && flow_sig.with(|opt| {
                opt.as_ref().is_some_and(|s| {
                    s.0.error.is_some() && !s.0.host.is_empty() && !s.0.is_tunnel_passthrough()
                })
            })
    };
    let can_decrypt = move || {
        only_sig.get()
            && flow_sig.with(|opt| {
                opt.as_ref()
                    .is_some_and(|s| !s.0.host.is_empty() && s.0.is_tunnel_passthrough())
            })
    };
    let bypass_st = state.clone();
    let decrypt_st = state;

    when(
        move || can_bypass() || can_decrypt(),
        move || {
            let b_st = bypass_st.clone();
            let d_st = decrypt_st.clone();
            when(can_bypass, move || {
                let st = b_st.clone();
                tls_scope_action_card(
                    "detail-bypass-host",
                    flow_sig,
                    langs,
                    ("加入 TLS 直通（不再解密", "Bypass TLS for"),
                    move |h| st.append_bypass_host(&h),
                )
            })
            .otherwise(move || {
                let st = d_st.clone();
                tls_scope_action_card(
                    "detail-decrypt-host",
                    flow_sig,
                    langs,
                    ("加入 HTTPS 解密白名单（", "Decrypt HTTPS for"),
                    move |h| st.append_decrypt_host(&h),
                )
            })
        },
    )
}

fn tls_scope_action_card(
    id: &'static str,
    flow_sig: Signal<Option<FlowDetailSnapshot>>,
    langs: Signal<Option<Lang>>,
    labels: (&'static str, &'static str),
    on_host: impl Fn(String) + 'static,
) -> impl IntoElement {
    ui_group_section(
        None,
        None,
        ui_inset_group(vec![
            ui_action_row(
                move || {
                    let host =
                        flow_sig.with(|o| o.as_ref().map_or(String::new(), |s| s.0.host.clone()));
                    let suffix = if labels.0.contains('（') { "）" } else { "" };
                    SharedString::from(match ui_lang(langs) {
                        Lang::Zh => format!("{} {host}{suffix}", labels.0).replace("（ ", "（"),
                        Lang::En => format!("{} {host}", labels.1),
                    })
                },
                RowTone::Accent,
                Some(Glyph::Shield),
                RowTrailing::None,
            )
            .test_id(id)
            .on_press(move || {
                let host = flow_sig
                    .with_untracked(|o| o.as_ref().map_or(String::new(), |s| s.0.host.clone()));
                on_host(host);
            })
            .into_element(),
        ]),
    )
}

fn overview_query_params_section(
    state: MobileAppState,
    query_sig: Signal<Vec<(String, String)>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    when(
        move || !query_sig.with(Vec::is_empty),
        move || {
            let list_st = state.clone();
            ui_group_section(
                Some(
                    (move || {
                        let count = query_sig.with(Vec::len);
                        match ui_lang(langs) {
                            Lang::Zh => SharedString::from(format!("Query 参数 · {count}")),
                            Lang::En => SharedString::from(format!("Query Params · {count}")),
                        }
                    })
                    .into_reactive(),
                ),
                None,
                dynamic(move || {
                    let params = query_sig.get();
                    ui_inset_group(
                        params
                            .into_iter()
                            .map(|(k, v)| {
                                let st = list_st.clone();
                                let k_toast = k.clone();
                                let v_copy = v.clone();
                                tappable_kv_row(k, v, None, true, move || {
                                    set_clipboard(v_copy.clone());
                                    st.notify(
                                        &format!("已复制 {k_toast}"),
                                        &format!("Copied {k_toast}"),
                                        false,
                                    );
                                })
                            })
                            .collect(),
                    )
                    .into_element()
                }),
            )
        },
    )
}

pub fn headers_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    ui_grouped_page_column()
        .child(headers_group_section(
            state.clone(),
            move || {
                let count = flow_sig
                    .with(|opt| opt.as_ref().map_or(0, |snap| snap.0.request_headers.len()));
                match ui_lang(langs) {
                    Lang::Zh => SharedString::from(format!("请求头 · {count}")),
                    Lang::En => SharedString::from(format!("Request Headers · {count}")),
                }
            },
            move || {
                flow_sig.with(|opt| {
                    opt.as_ref()
                        .map(|snap| snap.0.request_headers.clone())
                        .unwrap_or_default()
                })
            },
        ))
        .child(headers_group_section(
            state,
            move || {
                let count = flow_sig
                    .with(|opt| opt.as_ref().map_or(0, |snap| snap.0.response_headers.len()));
                match ui_lang(langs) {
                    Lang::Zh => SharedString::from(format!("响应头 · {count}")),
                    Lang::En => SharedString::from(format!("Response Headers · {count}")),
                }
            },
            move || {
                flow_sig.with(|opt| {
                    opt.as_ref()
                        .map(|snap| snap.0.response_headers.clone())
                        .unwrap_or_default()
                })
            },
        ))
}

fn headers_group_section(
    state: MobileAppState,
    title: impl Fn() -> SharedString + 'static,
    items_fn: impl Fn() -> Vec<(String, String)> + Copy + 'static,
) -> impl IntoElement {
    ui_group_section(
        Some(title.into_reactive()),
        None,
        dynamic(move || {
            let items = items_fn();
            if items.is_empty() {
                ui_inset_group(vec![empty_cell_row(tr("无", "None"))]).into_element()
            } else {
                ui_inset_group(
                    items
                        .into_iter()
                        .map(|(k, v)| {
                            let st = state.clone();
                            let k_toast = k.clone();
                            let v_copy = v.clone();
                            tappable_kv_row(k, v, None, true, move || {
                                set_clipboard(v_copy.clone());
                                st.notify(
                                    &format!("已复制 {k_toast}"),
                                    &format!("Copied {k_toast}"),
                                    false,
                                );
                            })
                        })
                        .collect(),
                )
                .into_element()
            }
        }),
    )
}

pub fn messages_panel(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let langs = ui_langs();
    ui_grouped_page_column().child(ui_group_section(
        ui_group_text(tr("WebSocket / SSE 消息帧", "WS / SSE Messages")),
        None,
        dynamic(move || {
            let messages = flow_sig.with(|opt| {
                opt.as_ref()
                    .map(|snap| snap.0.messages.clone())
                    .unwrap_or_default()
            });
            if messages.is_empty() {
                return ui_inset_group(vec![empty_cell_row(tr(
                    "当前请求无 WebSocket 或 SSE 消息帧",
                    "No WebSocket or SSE message frames in this flow",
                ))])
                .into_element();
            }
            let lang = ui_lang(langs);
            ui_inset_group(
                messages
                    .into_iter()
                    .map(|m| {
                        let dir_lbl = match (m.direction, lang) {
                            (Direction::Request, Lang::Zh) => "发送",
                            (Direction::Request, Lang::En) => "Out",
                            (Direction::Response, Lang::Zh) => "接收",
                            (Direction::Response, Lang::En) => "In",
                        };
                        ui_stacked_row(format!("{dir_lbl} · {}", m.kind), m.text).into_element()
                    })
                    .collect(),
            )
            .into_element()
        }),
    ))
}

pub fn llm_panel(state: MobileAppState) -> impl IntoElement {
    let summary_sig = state.detail_derived.llm_summary;
    let copy_state = state;
    ui_grouped_page_column().child(
        when(
            move || summary_sig.with(Option::is_some),
            move || {
                let st = copy_state.clone();
                llm_stream_panel(summary_sig, move |kind: LlmCopyKind, val| {
                    set_clipboard(val);
                    match kind {
                        LlmCopyKind::Thinking => {
                            st.notify("已复制思考过程", "Copied thinking", false)
                        }
                        LlmCopyKind::Message => st.notify("已复制模型输出", "Copied output", false),
                        LlmCopyKind::ToolArgs => {
                            st.notify("已复制工具参数", "Copied tool args", false)
                        }
                    }
                })
            },
        )
        .otherwise(move || {
            ui_inset_group(vec![empty_cell_row(tr(
                "当前请求未检测到 LLM 流式事件",
                "No LLM stream events detected in this flow",
            ))])
        }),
    )
}

fn flow_status_label(flow_sig: Signal<Option<FlowDetailSnapshot>>) -> String {
    flow_sig.with(|opt| match opt {
        Some(snap) => http_status_badge_label(
            snap.0.status,
            snap.0.error.is_some(),
            snap.0.is_tunnel_passthrough(),
        ),
        None => "-".to_string(),
    })
}
