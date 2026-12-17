//! Flow detail inspector reusing shared `zniff_ui` widgets (`summary_timing_bar`,
//! `rule_badges_strip`, `json_tree_panel`, `body_search_view`, `llm_stream_panel`,
//! `ui_readonly_code_editor`) plus single-flow Replay / Edit & Resend modal.

use std::sync::Arc;
use std::time::Duration;

use nsh_core::EllipsizeMode;
use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::llm_stream;
use zniff_core::present;
use zniff_core::session::Flow;
use zniff_ui::appearance::scaled_px;
use zniff_ui::body_search::{BodySearchSignals, body_search_view};
use zniff_ui::context::{set_clipboard, tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::detail_cards::{card_count_badge, detail_filter_group};
use zniff_ui::detail_timing::summary_timing_bar;
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::json_tree::{JsonBody, json_tree_panel, update_json_body_signal};
use zniff_ui::kit::{
    ButtonVariant, CodeEditorOpts, ControlSize, RADIUS_MD, SegmentedTone, ui_button, ui_col,
    ui_group_label, ui_modal, ui_modal_footer, ui_modal_header, ui_pick, ui_readonly_code_editor,
    ui_row, ui_row_between, ui_segmented_tabs_track, ui_sliding_indicator, ui_text_input,
    ui_text_input_sized, ui_tracked_tab,
};
use zniff_ui::llm_view::{LlmCopyKind, llm_stream_panel};
use zniff_ui::primitives::{HeaderLine, section_title};
use zniff_ui::rule_badges::rule_badges_strip;
use zniff_ui::theme::{
    accent_blue_border, accent_blue_soft, accent_blue_text, bg_chrome, bg_code, bg_control,
    border_control, border_strong, border_subtle, fg_muted, fg_primary,
};

use crate::replay::{execute_http_direct, execute_via_nsh_fetch};
use crate::state::{DetailSection, FlowDetailSnapshot, MobileAppState};
use crate::ui_helpers::{
    mobile_kv_row, mobile_outline_button, mobile_page_scroll_body, mobile_primary_button,
    mobile_section_card, mobile_status_pill, status_pill_colors,
};

/// Main detail inspector view rendered inside Phone `nav_page()` or Tablet right column.
pub fn detail_inspector_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let flow_sig = state.detail_flow;

    when(
        move || flow_sig.with(Option::is_some),
        move || {
            let st = state.clone();
            ui_col()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(detail_section_tabs(st.clone(), langs))
                .child(detail_body_scroll(st.clone(), langs))
                .child(detail_bottom_actions(st.clone(), langs))
                .child(replay_modal_overlay(st))
        },
    )
    .otherwise(move || {
        view()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                text(tr(
                    "从左侧列表选择一条请求查看详情",
                    "Select a captured flow to inspect",
                ))
                .text_size(move || scaled_px(14.0))
                .text_color(fg_muted()),
            )
    })
}

fn detail_section_tabs(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let section = state.detail_section;
    let r_over = element_ref();
    let r_hdr = element_ref();
    let r_body = element_ref();
    let r_msg = element_ref();
    let r_llm = element_ref();

    let target_ref = move || match section.get() {
        DetailSection::Overview => Some(r_over),
        DetailSection::Headers => Some(r_hdr),
        DetailSection::Body => Some(r_body),
        DetailSection::Messages => Some(r_msg),
        DetailSection::Llm => Some(r_llm),
    };

    let mk_tab = move |sec: DetailSection, r: ElementRef, zh: &'static str, en: &'static str| {
        ui_tracked_tab(
            r,
            move || section.get() == sec,
            move || section.set(sec),
            text(tr(zh, en))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(move || scaled_px(12.5))
                .text_color(move || {
                    let _ = langs.get();
                    if section.get() == sec {
                        fg_primary()
                    } else {
                        fg_muted()
                    }
                }),
        )
        .flex_1()
        .min_w(px(0.0))
        .items_stretch()
    };

    view().w_full().px_3().py_2().child(
        ui_segmented_tabs_track(tr_opt("详情视图切换", "Detail Sections"))
            .w_full()
            .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
            .child(mk_tab(DetailSection::Overview, r_over, "概览", "Overview"))
            .child(mk_tab(DetailSection::Headers, r_hdr, "头部", "Headers"))
            .child(mk_tab(DetailSection::Body, r_body, "正文", "Body"))
            .child(mk_tab(DetailSection::Messages, r_msg, "消息", "Messages"))
            .child(mk_tab(DetailSection::Llm, r_llm, "LLM", "LLM")),
    )
}

fn detail_body_scroll(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let section = state.detail_section;
    mobile_page_scroll_body(dynamic(move || match section.get() {
        DetailSection::Overview => overview_panel(state.clone(), langs).into_element(),
        DetailSection::Headers => headers_panel(state.clone()).into_element(),
        DetailSection::Body => body_panel(state.clone()).into_element(),
        DetailSection::Messages => messages_panel(state.clone()).into_element(),
        DetailSection::Llm => llm_panel(state.clone()).into_element(),
    }))
}

fn overview_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let timing_sig = signal(present::TimingBreakdown::default());
    let hits_sig = signal(Vec::new());
    let summary_sig = signal(String::new());
    let gql_sig = signal(String::new());

    effect(move || {
        flow_sig.with(|opt| {
            if let Some(snap) = opt {
                let f = &snap.0;
                let timing = present::flow_timing_breakdown(f);
                let hits = f.rule_hits.clone();
                let summary = f.rule_hit.clone();
                let op =
                    present::graphql_operation_label(&f.path, &f.request_body).unwrap_or_default();
                untracked(|| {
                    timing_sig.set(timing);
                    hits_sig.set(hits);
                    summary_sig.set(summary);
                    gql_sig.set(op);
                });
            }
        });
    });

    let jump_rules = state;
    ui_col()
        .w_full()
        .gap_3()
        .child(overview_summary_card(flow_sig, langs))
        .child(mobile_section_card().child(summary_timing_bar(timing_sig)))
        .child(when(
            move || {
                !hits_sig.with(Vec::is_empty)
                    || !summary_sig.with(String::is_empty)
                    || !gql_sig.with(String::is_empty)
            },
            move || {
                let jump = jump_rules.clone();
                mobile_section_card()
                    .child(section_title(tr("命中的规则", "Matched Rules")))
                    .child(rule_badges_strip(
                        hits_sig,
                        summary_sig,
                        gql_sig,
                        move |_| jump.switch_tab(crate::state::MobileTab::Rules),
                    ))
            },
        ))
}

fn overview_summary_card(
    flow_sig: Signal<Option<FlowDetailSnapshot>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    mobile_section_card()
        .child(
            ui_row_between()
                .w_full()
                .gap_2()
                .child(
                    mono(move || {
                        SharedString::from(flow_sig.with(|opt| {
                            opt.as_ref().map_or(String::new(), |snap| {
                                format!("{} {}", snap.0.method, snap.0.host)
                            })
                        }))
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(fg_primary()),
                )
                .child(overview_status_pill(flow_sig)),
        )
        .child(mobile_kv_row("URL", move || {
            SharedString::from(flow_sig.with(|opt| {
                opt.as_ref()
                    .map_or(String::new(), |snap| snap.0.url.clone())
            }))
        }))
        .child(mobile_kv_row(tr("协议", "Protocol"), move || {
            let lang = ui_lang(langs);
            SharedString::from(flow_sig.with(|opt| {
                opt.as_ref().map_or(String::new(), |snap| {
                    snap.0.protocol.label_in(lang).to_string()
                })
            }))
        }))
        .child(mobile_kv_row(tr("耗时", "Elapsed"), move || {
            SharedString::from(flow_sig.with(|opt| {
                opt.as_ref()
                    .and_then(|snap| Flow::elapsed_ms(&snap.0))
                    .map_or_else(|| "-".to_string(), |ms| format!("{ms} ms"))
            }))
        }))
}

fn overview_status_pill(flow_sig: Signal<Option<FlowDetailSnapshot>>) -> impl IntoElement {
    mobile_status_pill(
        move || {
            SharedString::from(flow_sig.with(|opt| {
                match opt {
                    Some(snap) => snap
                        .0
                        .status
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    None => "-".to_string(),
                }
            }))
        },
        move || {
            flow_sig.with(|opt| match opt {
                Some(snap) => {
                    status_pill_colors(
                        snap.0.status,
                        snap.0.error.is_some(),
                        snap.0.is_tunnel_passthrough(),
                    )
                    .0
                }
                None => fg_muted(),
            })
        },
        move || {
            flow_sig.with(|opt| match opt {
                Some(snap) => {
                    status_pill_colors(
                        snap.0.status,
                        snap.0.error.is_some(),
                        snap.0.is_tunnel_passthrough(),
                    )
                    .1
                }
                None => zniff_ui::theme::bg_control(),
            })
        },
    )
}

fn headers_panel(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    ui_col()
        .w_full()
        .gap_3()
        .child(header_list_card(
            tr("请求头", "Request Headers"),
            move || {
                flow_sig.with(|opt| {
                    opt.as_ref()
                        .map(|snap| snap.0.request_headers.clone())
                        .unwrap_or_default()
                })
            },
        ))
        .child(header_list_card(
            tr("响应头", "Response Headers"),
            move || {
                flow_sig.with(|opt| {
                    opt.as_ref()
                        .map(|snap| snap.0.response_headers.clone())
                        .unwrap_or_default()
                })
            },
        ))
}

fn header_list_card(
    title: impl IntoReactive<SharedString>,
    items_fn: impl Fn() -> Vec<(String, String)> + Copy + 'static,
) -> impl IntoElement {
    mobile_section_card()
        .child(
            ui_row_between()
                .w_full()
                .gap_2()
                .child(section_title(title))
                .child(card_count_badge(move || {
                    SharedString::from(items_fn().len().to_string())
                })),
        )
        .child(
            when(
                move || !items_fn().is_empty(),
                move || {
                    ui_col().w_full().gap_1p5().child(each(
                        move || items_fn().into_iter().enumerate().collect::<Vec<_>>(),
                        |(idx, (k, v))| format!("{idx}:{k}:{v}"),
                        move |entry, _| {
                            let (idx, (k, v)) = entry.get_untracked();
                            let row = view().w_full().child(mobile_kv_row(k, v));
                            if idx > 0 {
                                row.pt_1p5().border_t_1().border_color(border_subtle())
                            } else {
                                row
                            }
                        },
                    ))
                },
            )
            .otherwise(move || {
                text(tr("无", "None"))
                    .text_size(move || scaled_px(12.0))
                    .text_color(fg_muted())
            }),
        )
}

fn body_panel(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let side = state.body_side;
    let search = state.body_search;

    let body_sig = signal(String::new());
    let hex_sig = signal(Vec::new());
    let form_sig = signal(Vec::<HeaderLine>::new());
    let json_sig = signal(None::<JsonBody>);
    let lang_sig = signal(Some(SharedString::from("txt")));

    bind_body_signals(
        flow_sig, side, body_sig, hex_sig, form_sig, json_sig, lang_sig,
    );

    let search_signals = BodySearchSignals {
        search,
        body: body_sig,
        hex: hex_sig,
        form: form_sig,
        json: json_sig,
        tree_flag: signal(true),
        pane_width: state.window_width,
    };

    ui_col()
        .w_full()
        .gap_3()
        .child(body_toolbar_row(side, search_signals))
        .child(body_content_pane(
            state, body_sig, json_sig, lang_sig, search,
        ))
}

fn bind_body_signals(
    flow_sig: Signal<Option<FlowDetailSnapshot>>,
    side: Signal<u8>,
    body_sig: Signal<String>,
    hex_sig: Signal<Vec<u8>>,
    form_sig: Signal<Vec<HeaderLine>>,
    json_sig: Signal<Option<JsonBody>>,
    lang_sig: Signal<Option<SharedString>>,
) {
    effect(move || {
        let is_res = side.get() != 0;
        flow_sig.with(|opt| {
            untracked(|| {
                let Some(snap) = opt else {
                    body_sig.set(String::new());
                    json_sig.set(None);
                    return;
                };
                let f = &snap.0;
                let (raw, headers) = if is_res {
                    (&f.response_body, &f.response_headers)
                } else {
                    (&f.request_body, &f.request_headers)
                };
                let ct = present::content_type(headers);
                let txt = String::from_utf8_lossy(raw);
                let pretty = present::pretty_body(ct, &txt);
                let lang = present::editor_language(ct, &pretty).unwrap_or("txt");
                lang_sig.set(Some(SharedString::from(lang)));
                body_sig.set(pretty);
                hex_sig.set(Vec::new());
                form_sig.set(Vec::new());
                update_json_body_signal(json_sig, f.id, ct, raw, false);
            });
        });
    });
}

fn body_toolbar_row(side: Signal<u8>, search_signals: BodySearchSignals) -> impl IntoElement {
    ui_row_between()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            detail_filter_group(
                side,
                &[(0, "请求正文", "Request"), (1, "响应正文", "Response")],
            )
            .accessibility_label(tr_opt("正文方向", "Body side")),
        )
        .child(body_search_view(
            search_signals,
            || false,
            computed(|| false),
            || {},
        ))
}

fn body_content_pane(
    state: MobileAppState,
    body_sig: Signal<String>,
    json_sig: Signal<Option<JsonBody>>,
    lang_sig: Signal<Option<SharedString>>,
    search: Signal<String>,
) -> impl IntoElement {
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
        view()
            .w_full()
            .h(px(280.0))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(border_subtle())
            .bg(bg_code())
            .overflow_hidden()
            .child(ui_readonly_code_editor(
                move || Some(SharedString::from(body_sig.get())),
                move || lang_sig.get(),
                CodeEditorOpts {
                    read_only: true,
                    line_numbers: false,
                    folding: false,
                    soft_wrap: true,
                    font_size: 12.5,
                    line_height: 18.0,
                },
            ))
    })
}

fn messages_panel(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    mobile_section_card()
        .child(section_title(tr(
            "WebSocket / SSE 消息帧",
            "WS / SSE Messages",
        )))
        .child(each(
            move || {
                flow_sig.with(|opt| {
                    opt.as_ref()
                        .map(|snap| {
                            snap.0
                                .messages
                                .iter()
                                .cloned()
                                .enumerate()
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
            },
            |(idx, m)| format!("{idx}:{}", m.kind),
            move |entry, _| {
                let (_, m) = entry.get_untracked();
                mobile_kv_row(format!("{:?} · {}", m.direction, m.kind), m.text)
            },
        ))
}

fn llm_panel(state: MobileAppState) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let summary_sig = signal(None::<llm_stream::LlmStreamSummary>);

    effect(move || {
        flow_sig.with(|opt| {
            let parsed = opt.as_ref().and_then(|snap| {
                let f = &snap.0;
                let ttfb = f.response_at.and_then(|t| t.duration_since(f.started).ok());
                let total = f.finished_at.and_then(|t| t.duration_since(f.started).ok());
                llm_stream::parse_llm_sse_body(&f.response_headers, &f.response_body, ttfb, total)
            });
            untracked(|| summary_sig.set(parsed));
        });
    });

    let copy_state = state;
    when(
        move || summary_sig.with(Option::is_some),
        move || {
            let st = copy_state.clone();
            llm_stream_panel(summary_sig, move |kind: LlmCopyKind, text| {
                set_clipboard(text);
                let label = match kind {
                    LlmCopyKind::Thinking => "Copied thinking",
                    LlmCopyKind::Message => "Copied output",
                    LlmCopyKind::ToolArgs => "Copied tool args",
                };
                st.notify_raw(label.to_string(), false);
            })
        },
    )
    .otherwise(move || {
        mobile_section_card().child(
            text(tr(
                "当前请求未检测到 LLM 流式事件",
                "No LLM stream events detected in this flow",
            ))
            .text_size(move || scaled_px(13.0))
            .text_color(fg_muted()),
        )
    })
}

fn detail_bottom_actions(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let flow_sig = state.detail_flow;
    let pin_state = state.clone();
    let curl_state = state.clone();
    let replay_state = state.clone();
    let har_state = state;
    let is_pinned = move || flow_sig.with(|o| o.as_ref().is_some_and(|snap| snap.0.pinned));
    let insets = safe_area();

    ui_row()
        .w_full()
        .flex_wrap()
        .px_3()
        .pt_2p5()
        .pb(px(insets.bottom.0.max(12.0)))
        .gap_2()
        .border_t_1()
        .border_color(border_strong())
        .bg(bg_chrome())
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .border_color(move || ui_pick(is_pinned(), accent_blue_border(), border_control()))
                .bg(move || ui_pick(is_pinned(), accent_blue_soft(), bg_control()))
                .on_press(move || {
                    if let Some(id) = flow_sig.with_untracked(|o| o.as_ref().map(|snap| snap.0.id))
                    {
                        pin_state.store.borrow_mut().toggle_pin(id);
                        pin_state.refresh_rows_from_store();
                        if let Some(updated) = pin_state.store.borrow().flow_detail(id) {
                            pin_state
                                .detail_flow
                                .set(Some(FlowDetailSnapshot(Arc::new(updated))));
                        }
                    }
                })
                .child(glyph_px(
                    13.0,
                    move || ui_pick(is_pinned(), Glyph::StarFilled, Glyph::Star),
                    move || color(ui_pick(is_pinned(), accent_blue_text(), fg_muted())),
                ))
                .child(
                    text(move || match (is_pinned(), ui_lang(langs)) {
                        (true, Lang::Zh) => SharedString::from("已星标"),
                        (true, Lang::En) => SharedString::from("Pinned"),
                        (false, Lang::Zh) => SharedString::from("星标"),
                        (false, Lang::En) => SharedString::from("Pin"),
                    })
                    .text_size(move || scaled_px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || ui_pick(is_pinned(), accent_blue_text(), fg_primary())),
                ),
        )
        .child(mobile_outline_button(
            tr("复制 cURL", "Copy cURL"),
            move || {
                if let Some(id) = flow_sig.with_untracked(|o| o.as_ref().map(|snap| snap.0.id))
                    && let Some(cmd) = curl_state.store.borrow().curl_command(id)
                {
                    set_clipboard(cmd);
                    curl_state.notify("已复制 cURL", "Copied cURL", false);
                }
            },
        ))
        .child(mobile_outline_button(tr("导出 HAR", "HAR"), move || {
            har_state.export_har_via_host();
        }))
        .child(
            mobile_primary_button(tr("编辑并重放", "Edit & Resend"), move || {
                if let Some(id) = flow_sig.with_untracked(|o| o.as_ref().map(|snap| snap.0.id)) {
                    replay_state.open_replay_for_flow(id);
                }
            })
            .flex_1()
            .min_w(px(110.0)),
        )
}

fn replay_modal_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.replay_open;
    let send_state = state.clone();
    let body_state = state;

    ui_modal(
        move || open.get(),
        tr_opt("编辑并重放请求", "Edit & Resend Request"),
        move || open.set(false),
    )
    .escape_when(nsh_core::keymap::When::Auto)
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
    let draft = state.replay_draft;
    let result = state.replay_result;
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
                        .child(ui_text_input(
                            move || draft.with(|d| d.method.clone()),
                            tr("HTTP 方法", "Method"),
                            "GET",
                            move |next| draft.update(|d| d.method = next.to_string()),
                        )),
                )
                .child(
                    ui_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(ui_group_label(tr("请求 URL", "URL")))
                        .child(ui_text_input(
                            move || draft.with(|d| d.url.clone()),
                            tr("请求 URL", "URL"),
                            "https://api.vicanso.dev/...",
                            move |next| draft.update(|d| d.url = next.to_string()),
                        )),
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
                .child(ui_text_input_sized(
                    move || draft.with(|d| d.headers_text.clone()),
                    tr("请求头", "Headers"),
                    "Accept: application/json",
                    84.0,
                    true,
                    move |next| draft.update(|d| d.headers_text = next.to_string()),
                )),
        )
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(ui_group_label(tr("请求正文", "Body")))
                .child(ui_text_input_sized(
                    move || draft.with(|d| d.body_text.clone()),
                    tr("请求体", "Body"),
                    "{}",
                    96.0,
                    true,
                    move |next| draft.update(|d| d.body_text = next.to_string()),
                )),
        )
        .child(when(
            move || result.with(Option::is_some),
            move || {
                mobile_section_card().child(
                    mono(move || {
                        result.with(|opt| match opt {
                            Some(Ok(ok)) => SharedString::from(format!(
                                "HTTP {} {} ({}ms)\n{}",
                                ok.status,
                                ok.status_text,
                                ok.elapsed_ms,
                                ok.body_preview()
                            )),
                            Some(Err(err)) => SharedString::from(format!("Error: {err}")),
                            None => SharedString::default(),
                        })
                    })
                    .text_size(move || scaled_px(12.0))
                    .text_color(fg_primary()),
                )
            },
        ))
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
