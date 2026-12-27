//! Grouped detail inspector sub-panels (`Overview`, `Headers`, `Body`, `Messages`, `LLM`).
//!
//! ## Motion Inventory
//! - Request/Response body toggle: critically damped sliding indicator (`ui_sliding_indicator`)
//!   with semibold/medium font weight and color emphasis transitions.
//! - Body search bar & JSON tree node expand/collapse: `MOTION_PRESS_MS` ease-out interaction.

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::present;
use zniff_core::session::{Direction, Flow};
use zniff_ui::appearance::scaled_px;
use zniff_ui::body_search::{
    BodySearchSignals, body_search_empty_state, body_search_view, filtered_plain_body,
};
use zniff_ui::context::{set_clipboard, tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::detail_timing::summary_timing_bar;
use zniff_ui::icon::Glyph;
use zniff_ui::json_tree::json_tree_panel;
use zniff_ui::kit::{
    CodeEditorOpts, RADIUS_GROUP_TOUCH, RowTone, RowTrailing, SegmentedTone, TOUCH_ROW_MIN_PT,
    TypeRole, UI_WEIGHT_MEDIUM, apply_type_role, status_tone_for, ui_action_row, ui_col,
    ui_group_section, ui_group_text, ui_grouped_page_column, ui_inset_group, ui_pick,
    ui_readonly_code_editor, ui_segmented_radio_track, ui_sliding_indicator,
    ui_stacked_mono_key_row, ui_stacked_row, ui_stacked_row_clamped, ui_status_code,
    ui_tracked_radio, ui_value_row_mono, ui_value_slot_row,
};
use zniff_ui::llm_view::{LlmCopyKind, llm_stream_panel};
use zniff_ui::primitives::http_status_badge_label;
use zniff_ui::rule_badges::rule_badges_strip;
use zniff_ui::theme::{bg_grouped_cell, fg_muted, fg_primary};

use crate::state::{FlowDetailSnapshot, MobileAppState, MobileTab};

pub fn overview_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let derived = state.detail_derived;
    let timing_sig = derived.timing;
    let hits_sig = derived.rule_hits;
    let summary_sig = derived.rule_hit_summary;
    let gql_sig = derived.graphql_op;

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
    let url_row = ui_stacked_row_clamped(
        "URL",
        move || {
            SharedString::from(flow_sig.with(|opt| {
                opt.as_ref()
                    .map_or(String::new(), |snap| snap.0.url.clone())
            }))
        },
        4,
    );
    let protocol_row = ui_value_row_mono(tr("协议", "Protocol"), move || {
        let lang = ui_lang(langs);
        SharedString::from(flow_sig.with(|opt| {
            opt.as_ref().map_or(String::new(), |snap| {
                snap.0.protocol.label_in(lang).to_string()
            })
        }))
    });
    let elapsed_row = ui_value_row_mono(tr("耗时", "Elapsed"), move || {
        SharedString::from(flow_sig.with(|opt| {
            opt.as_ref()
                .and_then(|snap| Flow::elapsed_ms(&snap.0))
                .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"))
        }))
    });
    let size_row = ui_value_row_mono(tr("大小", "Size"), move || {
        SharedString::from(flow_sig.with(|opt| {
            opt.as_ref().map_or_else(
                || "-".to_string(),
                |snap| present::bytes(snap.0.transfer_bytes()),
            )
        }))
    });

    let jump_rules = state.clone();
    let tls_toggle_state = state;
    ui_grouped_page_column()
        .child(ui_group_section(
            None,
            None,
            ui_inset_group(vec![
                status_row.into_element(),
                url_row.into_element(),
                protocol_row.into_element(),
                elapsed_row.into_element(),
                size_row.into_element(),
            ]),
        ))
        .child(overview_tls_toggle_section(
            tls_toggle_state,
            flow_sig,
            langs,
        ))
        .child(ui_group_section(
            ui_group_text(tr("时序", "Timing")),
            None,
            ui_inset_group(vec![summary_timing_bar(timing_sig).into_element()]),
        ))
        .child(when(
            move || {
                !hits_sig.with(Vec::is_empty)
                    || !summary_sig.with(String::is_empty)
                    || !gql_sig.with(String::is_empty)
            },
            move || {
                let jump = jump_rules.clone();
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
                                    jump.pop_detail_route();
                                    jump.switch_tab(MobileTab::Rules);
                                },
                            ))
                            .into_element(),
                    ]),
                )
            },
        ))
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
                opt.as_ref().is_some_and(|snap| {
                    snap.0.error.is_some()
                        && !snap.0.host.is_empty()
                        && !snap.0.is_tunnel_passthrough()
                })
            })
    };
    let can_decrypt = move || {
        only_sig.get()
            && flow_sig.with(|opt| {
                opt.as_ref()
                    .is_some_and(|snap| !snap.0.host.is_empty() && snap.0.is_tunnel_passthrough())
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
                ui_group_section(
                    None,
                    None,
                    ui_inset_group(vec![
                        ui_action_row(
                            move || {
                                let host = flow_sig.with(|o| {
                                    o.as_ref().map_or(String::new(), |s| s.0.host.clone())
                                });
                                SharedString::from(match ui_lang(langs) {
                                    Lang::Zh => format!("加入 TLS 直通（不再解密 {host}）"),
                                    Lang::En => format!("Bypass TLS for {host}"),
                                })
                            },
                            RowTone::Accent,
                            Some(Glyph::Shield),
                            RowTrailing::None,
                        )
                        .test_id("detail-bypass-host")
                        .on_press(move || {
                            let host = flow_sig.with_untracked(|o| {
                                o.as_ref().map_or(String::new(), |s| s.0.host.clone())
                            });
                            st.append_bypass_host(&host);
                        })
                        .into_element(),
                    ]),
                )
            })
            .otherwise(move || {
                let st = d_st.clone();
                ui_group_section(
                    None,
                    None,
                    ui_inset_group(vec![
                        ui_action_row(
                            move || {
                                let host = flow_sig.with(|o| {
                                    o.as_ref().map_or(String::new(), |s| s.0.host.clone())
                                });
                                SharedString::from(match ui_lang(langs) {
                                    Lang::Zh => format!("加入 HTTPS 解密白名单（{host}）"),
                                    Lang::En => format!("Decrypt HTTPS for {host}"),
                                })
                            },
                            RowTone::Accent,
                            Some(Glyph::Shield),
                            RowTrailing::None,
                        )
                        .test_id("detail-decrypt-host")
                        .on_press(move || {
                            let host = flow_sig.with_untracked(|o| {
                                o.as_ref().map_or(String::new(), |s| s.0.host.clone())
                            });
                            st.append_decrypt_host(&host);
                        })
                        .into_element(),
                    ]),
                )
            })
        },
    )
}

pub fn headers_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    ui_grouped_page_column()
        .child(headers_group_section(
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
                        .map(|(k, v)| ui_stacked_mono_key_row(k, v).into_element())
                        .collect(),
                )
                .into_element()
            }
        }),
    )
}

pub fn body_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let derived = state.detail_derived;
    let side = state.body_side;
    let search = state.body_search;

    let search_signals = BodySearchSignals {
        search,
        body: derived.body_text,
        hex: derived.body_hex,
        form: derived.body_form,
        json: derived.body_json,
        tree_flag: signal(true),
        pane_width: state.window_width,
    };

    ui_col()
        .w_full()
        .gap_4()
        .child(body_side_segmented_bar(state.clone(), side, langs))
        .child(body_search_view(
            search_signals,
            || false,
            computed(|| false),
            || {},
        ))
        .child(body_content_pane(state, side, search, langs))
}

fn body_side_segmented_bar(
    state: MobileAppState,
    side: Signal<u8>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let req_ref = element_ref();
    let res_ref = element_ref();
    let target_ref = move || {
        if side.get() == 0 {
            Some(req_ref)
        } else {
            Some(res_ref)
        }
    };
    let mk_radio = move |value: u8, item_ref: ElementRef, zh: &'static str, en: &'static str| {
        let st = state.clone();
        ui_tracked_radio(
            item_ref,
            move || side.get() == value,
            tr_opt(zh, en),
            move || st.set_body_side(value),
            apply_type_role(text(tr(zh, en)), TypeRole::Caption)
                .text_size(move || scaled_px(13.5))
                .style_with(move |s| {
                    s.font_weight(if side.get() == value {
                        FontWeight::SEMIBOLD
                    } else {
                        UI_WEIGHT_MEDIUM
                    })
                })
                .number_of_lines(1)
                .text_color(move || {
                    let _ = langs.get();
                    ui_pick(side.get() == value, fg_primary(), fg_muted())
                }),
        )
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    ui_segmented_radio_track(tr_opt("正文方向", "Body side"))
        .w_full()
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
        .child(mk_radio(0, req_ref, "请求正文", "Request"))
        .child(mk_radio(1, res_ref, "响应正文", "Response"))
}

fn body_content_pane(
    state: MobileAppState,
    side: Signal<u8>,
    search: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let pane_w = state.window_width;
    let derived = state.detail_derived;
    let body_sig = derived.body_text;
    let body_empty = derived.body_empty;
    let json_sig = derived.body_json;
    let lang_sig = derived.body_lang;

    when(
        move || json_sig.with(Option::is_some),
        move || {
            let copy_state = state.clone();
            json_tree_panel(json_sig, search, move |copied| {
                set_clipboard(copied);
                copy_state.notify("已复制 JSON 值", "Copied JSON value", false);
            })
        },
    )
    .otherwise(move || {
        when(
            move || body_empty.get(),
            move || {
                ui_inset_group(vec![empty_cell_row(move || {
                    let lang = ui_lang(langs);
                    match (side.get() == 0, lang) {
                        (true, Lang::Zh) => SharedString::from("当前请求无请求正文"),
                        (true, Lang::En) => SharedString::from("No request body"),
                        (false, Lang::Zh) => SharedString::from("当前请求无响应正文"),
                        (false, Lang::En) => SharedString::from("No response body"),
                    }
                })])
            },
        )
        .otherwise(move || {
            let body_hex = derived.body_hex;
            let displayed = computed(move || {
                body_hex.with(|hex| {
                    filtered_plain_body(&body_sig.get(), hex, pane_w.get(), &search.get())
                })
            });
            when(
                move || !search.with(|q| q.trim().is_empty()) && displayed.with(String::is_empty),
                move || body_search_empty_state(search),
            )
            .otherwise(move || {
                view()
                    .w_full()
                    .h(move || px((window().height.0 * 0.5).max(280.0)))
                    .rounded(px(RADIUS_GROUP_TOUCH))
                    .bg(bg_grouped_cell())
                    .overflow_hidden()
                    .child(ui_readonly_code_editor(
                        move || Some(SharedString::from(displayed.get())),
                        move || {
                            if !search.with(|q| q.trim().is_empty())
                                || !body_hex.with(Vec::is_empty)
                            {
                                Some(SharedString::from("txt"))
                            } else {
                                lang_sig.get()
                            }
                        },
                        CodeEditorOpts {
                            read_only: true,
                            line_numbers: false,
                            folding: false,
                            soft_wrap: true,
                            font_size: 13.0,
                            line_height: 19.0,
                        },
                    ))
            })
        })
    })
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

fn empty_cell_row(label: impl IntoReactive<SharedString>) -> AnyElement {
    view()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_3()
        .items_center()
        .child(apply_type_role(text(label), TypeRole::Caption).text_color(fg_muted()))
        .into_element()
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
