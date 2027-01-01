#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::primitives::{
    card_count_badge, card_fold_button, card_folded, chip_palette, detail_card_box,
    detail_card_header_bar, detail_card_shell, detail_filter_group, detail_loading_box,
    detail_loading_row, detail_search_clear_chip, detail_search_input, fold_mark, kv_key_cell,
    kv_key_width, kv_value_cell, toggle_card,
};

pub(crate) const PERSISTED_FOLD_MASK: u8 = FOLD_REQ_HEADERS
    | FOLD_RES_HEADERS
    | FOLD_QUERY
    | FOLD_REQ_BODY
    | FOLD_RES_BODY
    | FOLD_MESSAGES;

const FOLD_CARDS: [(u8, &str); 6] = [
    (FOLD_REQ_HEADERS, "req_headers"),
    (FOLD_RES_HEADERS, "res_headers"),
    (FOLD_QUERY, "query"),
    (FOLD_REQ_BODY, "req_body"),
    (FOLD_RES_BODY, "res_body"),
    (FOLD_MESSAGES, "messages"),
];

const WS_DIR_FILTERS: [(u8, &str, &str); 3] = [
    (0, "全部", "All"),
    (1, "↑ 客户端", "↑ Client"),
    (2, "↓ 源站", "↓ Origin"),
];

const WS_KIND_FILTERS: [(u8, &str, &str); 4] = [
    (0, "全部", "All"),
    (1, "文本", "Text"),
    (2, "二进制", "Binary"),
    (3, "控制", "Control"),
];

pub(crate) fn folded_bits_from_config(cards: &[String]) -> u8 {
    cards.iter().fold(0_u8, |bits, card| {
        let key = card.trim().to_ascii_lowercase();
        bits | FOLD_CARDS
            .iter()
            .find(|(_, n)| *n == key)
            .map_or(0, |(b, _)| *b)
    })
}

pub(crate) fn folded_cards_from_bits(bits: u8) -> Vec<String> {
    FOLD_CARDS
        .iter()
        .filter(|(bit, _)| bits & *bit != 0)
        .map(|(_, name)| (*name).to_string())
        .collect()
}

pub(crate) fn toggle_card_bits(current: u8, bit: u8) -> (u8, Option<Vec<String>>) {
    let next = current ^ bit;
    (
        next,
        (bit & PERSISTED_FOLD_MASK != 0).then(|| folded_cards_from_bits(next)),
    )
}

pub(crate) fn toggle_card_and_persist(folded: Signal<u8>, bit: u8, controls: &Controls) {
    let (next, persisted) = toggle_card_bits(folded.get(), bit);
    folded.set(next);
    if let Some(cards) = persisted {
        ui_save_pref(controls, PrefName::Pretty, move |cfg| {
            cfg.folded_cards = cards
        });
    }
}

pub(crate) struct HeaderSectionProps {
    pub(crate) zh: &'static str,
    pub(crate) en: &'static str,
    pub(crate) lines: Signal<Vec<HeaderLine>>,
    pub(crate) loading: Signal<bool>,
    pub(crate) pane_width: Signal<f32>,
    pub(crate) folded: Signal<u8>,
    pub(crate) bit: u8,
    pub(crate) controls: Arc<Controls>,
}

fn format_header_lines_for_copy(lines: &[HeaderLine], is_query: bool) -> String {
    let sep = if is_query { "=" } else { ": " };
    lines
        .iter()
        .map(|l| format!("{}{sep}{}", l.name, l.value))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn row_copy_button(
    zh_label: &'static str,
    en_label: &'static str,
    zh_tip: &'static str,
    en_tip: &'static str,
    on_copy: impl Fn() + 'static,
) -> impl IntoElement {
    let copied = signal(false);
    let reset_job = stored(None::<Spawned<()>>);
    view()
        .flex_shrink_0()
        .tooltip(label_tip(zh_tip, en_tip))
        .child(
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .rounded(px(RADIUS_SM))
                .bg(move || {
                    if copied.get() {
                        status_ok_bg()
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .hover(move |s| {
                    s.bg(move || {
                        if copied.get() {
                            status_ok_bg()
                        } else {
                            bg_control_hover()
                        }
                    })
                })
                .accessibility_label(tr_opt(zh_label, en_label))
                .on_press(move || {
                    on_copy();
                    copied.set(true);
                    reset_job.replace(Some(set_timeout(Duration::from_millis(1400), move || {
                        copied.set(false)
                    })));
                })
                .child(
                    canvas(move || {
                        let (w, col, svg) = if copied.get() {
                            (1.5, status_ok_fg(), "M2.5 6.8 L5.2 9.4 L10.2 3.8")
                        } else {
                            (
                                1.3,
                                fg_secondary(),
                                "M4.5 4.5 H10.5 V11.0 H4.5 Z M2.5 8.5 H2.0 V2.0 H8.0 V3.0",
                            )
                        };
                        Painter::new()
                            .line_width(w)
                            .stroke_color(color(col))
                            .stroke_svg(svg)
                    })
                    .w(px(12.5))
                    .h(px(12.5)),
                ),
        )
}

#[derive(Clone, Copy)]
pub(crate) struct WsSendSignals {
    pub(crate) flow_id: Signal<Option<u64>>,
    pub(crate) active: Signal<bool>,
    pub(crate) dir: Signal<u8>,
    pub(crate) mode: Signal<u8>,
    pub(crate) text: Signal<String>,
    pub(crate) error: Signal<String>,
}

impl WsSendSignals {
    pub(crate) fn new() -> Self {
        Self {
            flow_id: signal(None),
            active: signal(false),
            dir: signal(0),
            mode: signal(0),
            text: signal(String::new()),
            error: signal(String::new()),
        }
    }

    pub(crate) fn clear(self) {
        self.flow_id.set(None);
        self.active.set(false);
        self.dir.set(0);
        self.mode.set(0);
        self.text.set(String::new());
        self.error.set(String::new());
    }
}

/// Synchronizes live WebSocket state on [`Shown`] without clearing the compose bar
/// during same-flow updates (`A -> A'`). Switches (`A -> B`) reset transient text/error.
pub(crate) fn sync_ws_state(shown: &Shown, flow_id: u64, active: bool) {
    if shown.ws.flow_id.get_untracked() != Some(flow_id) {
        shown.ws.flow_id.set(Some(flow_id));
        shown.ws.active.set(active);
        shown.ws.dir.set(0);
        shown.ws.mode.set(0);
        shown.ws.text.set(String::new());
        shown.ws.error.set(String::new());
    } else if shown.ws.active.get_untracked() != active {
        shown.ws.active.set(active);
    }
}

pub(crate) fn detail_kv_rows(
    lines: impl Fn() -> Vec<HeaderLine> + Copy + 'static,
    pane_width: Signal<f32>,
    hoverable: bool,
) -> impl IntoElement {
    detail_kv_rows_with_action(lines, pane_width, hoverable, None)
}

fn detail_kv_rows_with_action(
    lines: impl Fn() -> Vec<HeaderLine> + Copy + 'static,
    pane_width: Signal<f32>,
    hoverable: bool,
    ws_resend: Option<(WsSendSignals, Arc<Controls>)>,
) -> impl IntoElement {
    ui_selectable_area(view().w_full()).child(
        nsh_base::table()
            .w_full()
            .accessibility_label(tr_opt("键值详情表", "Key-value pairs"))
            .child(nsh_base::table_body().w_full().child(each(
                lines,
                |l| l.key,
                move |line, index| {
                    let mut row = nsh_base::table_row()
                        .w_full()
                        .items_start()
                        .gap_3()
                        .px_3p5()
                        .py_2()
                        .bg(move || {
                            if index.get() % 2 == 1 {
                                bg_code()
                            } else {
                                bg_card()
                            }
                        })
                        .border_t(move || if index.get() > 0 { px(1.0) } else { px(0.0) })
                        .border_t_color(border_subtle());
                    if hoverable {
                        row = row.hover(|s| s.bg(bg_control()));
                    }
                    let resend_opt = ws_resend.clone();
                    row.child(
                        nsh_base::table_cell()
                            .flex_shrink_0()
                            .child(kv_key_cell(pane_width, move || {
                                line.with(|l| l.name.clone())
                            })),
                    )
                    .child(
                        nsh_base::table_cell()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_start()
                            .justify_between()
                            .gap_2()
                            .child(view().flex_1().min_w(px(0.0)).child(kv_value_cell(line)))
                            .child(when(
                                move || {
                                    resend_opt.as_ref().is_some_and(|(ws, _)| {
                                        ws.active.get()
                                            && line.with(|l| {
                                                l.name != "…"
                                                    && crate::ws::parse_resend_payload(
                                                        &l.name, &l.value,
                                                    )
                                                    .is_some()
                                            })
                                    })
                                },
                                {
                                    let resend_pair = ws_resend.clone();
                                    move || {
                                        let (ws, c) =
                                            resend_pair.clone().expect("ws_resend guarded");
                                        ws_row_resend_button(ws, c, line)
                                    }
                                },
                            )),
                    )
                },
            ))),
    )
}

pub(crate) fn header_section(props: HeaderSectionProps) -> impl IntoElement {
    let HeaderSectionProps {
        zh,
        en,
        lines,
        loading,
        pane_width,
        folded,
        bit,
        controls,
    } = props;
    let is_query = bit == FOLD_QUERY;
    let fold_controls = controls.clone();
    let header = detail_card_header_bar(folded, bit)
        .child(
            card_fold_button(folded, bit, tr_opt(zh, en), move || {
                toggle_card_and_persist(folded, bit, &fold_controls)
            })
            .flex_1()
            .child(section_title(tr(zh, en)))
            .child(card_count_badge(move || {
                if loading.get() {
                    "…".into()
                } else {
                    present::format_thousands(lines.with(Vec::len) as u64)
                }
            })),
        )
        .child(when(
            move || !card_folded(folded, bit) && !loading.get() && !lines.with(Vec::is_empty),
            move || {
                let c = controls.clone();
                detail_button(tr("复制全部", "Copy all"), move || {
                    let payload = lines.with(|items| format_header_lines_for_copy(items, is_query));
                    if !payload.is_empty() {
                        set_clipboard(payload);
                        set_status(&c, StatusMsg::CopiedHeaders { zh, en });
                    }
                })
            },
        ));
    let content = when(move || loading.get(), detail_loading_row).otherwise(move || {
        when(
            move || lines.with(Vec::is_empty),
            || view().px_3p5().py_2p5().child(muted_line(tr("无", "None"))),
        )
        .otherwise(move || detail_kv_rows(move || lines.get(), pane_width, true))
    });
    detail_card_shell(folded, bit, header, content)
}

pub(crate) fn filter_message_lines(
    lines: &[HeaderLine],
    query: &str,
    dir: u8,
    kind: u8,
) -> Vec<HeaderLine> {
    if query.trim().is_empty() && dir == 0 && kind == 0 {
        return lines.to_vec();
    }
    lines
        .iter()
        .filter(|l| present::message_matches_filter(&l.name, &l.value, query, dir, kind))
        .cloned()
        .collect()
}

pub(crate) fn msg_search_box(
    search: Signal<String>,
    filtered_msgs: Memo<Vec<HeaderLine>>,
) -> impl IntoElement {
    ui_row()
        .gap_1()
        .child(
            detail_search_input(search, tr("搜索消息", "Search messages"))
                .w(px(120.0))
                .px_2(),
        )
        .child(when(
            move || !search.get().trim().is_empty(),
            move || {
                detail_search_clear_chip(
                    move || search.set(String::new()),
                    move || filtered_msgs.with(Vec::len),
                )
            },
        ))
}

fn submit_ws_send(ws: WsSendSignals, controls: &Controls, lang: Lang) {
    let Some(flow_id) = ws.flow_id.get_untracked() else {
        return;
    };
    let is_hex = ws.mode.get_untracked() == 1;
    let raw = ws.text.get_untracked();
    let payload = if is_hex {
        if raw.trim().is_empty() {
            ws.error.set(
                t(
                    lang,
                    "请输入 Hex 字节（如 deadbeef）",
                    "Enter hex bytes (e.g. deadbeef)",
                )
                .to_string(),
            );
            return;
        }
        match crate::ws::decode_hex(&raw) {
            Ok(bytes) => bytes,
            Err(err) => {
                ws.error
                    .set(crate::i18n::localize_error(lang, &err.to_string()));
                return;
            }
        }
    } else if raw.is_empty() {
        ws.error
            .set(t(lang, "请输入要发送的帧内容", "Enter a frame payload").to_string());
        return;
    } else {
        raw.into_bytes()
    };
    let direction = if ws.dir.get_untracked() == 1 {
        session::Direction::Response
    } else {
        session::Direction::Request
    };
    let opcode = if is_hex {
        crate::ws::OP_BINARY
    } else {
        crate::ws::OP_TEXT
    };
    match controls
        .hub
        .inject_ws_frame(flow_id, direction, opcode, payload)
    {
        Ok(()) => {
            ws.error.set(String::new());
            ws.text.set(String::new());
            set_status(controls, StatusMsg::WsFrameSent);
        }
        Err(err) => {
            let localized = crate::i18n::localize_error(lang, &err.to_string());
            ws.error.set(localized.clone());
            set_status(controls, StatusMsg::WsSendFailed(localized));
        }
    }
}

fn resend_ws_line(
    ws: WsSendSignals,
    controls: &Controls,
    line: ReadSignal<HeaderLine>,
    lang: Lang,
) {
    let Some(flow_id) = ws.flow_id.get_untracked() else {
        return;
    };
    let (name, value) = line.with_untracked(|l| (l.name.clone(), l.value.clone()));
    let Some((opcode, payload)) = crate::ws::parse_resend_payload(&name, &value) else {
        let msg = t(lang, "该消息已截断或不支持重发", "Message cannot be resent").to_string();
        ws.error.set(msg.clone());
        set_status(controls, StatusMsg::WsSendFailed(msg));
        return;
    };
    let direction = if present::is_ws_client_message(&name) {
        session::Direction::Request
    } else {
        session::Direction::Response
    };
    match controls
        .hub
        .inject_ws_frame(flow_id, direction, opcode, payload)
    {
        Ok(()) => {
            ws.error.set(String::new());
            set_status(controls, StatusMsg::WsFrameSent);
        }
        Err(err) => {
            let localized = crate::i18n::localize_error(lang, &err.to_string());
            ws.error.set(localized.clone());
            set_status(controls, StatusMsg::WsSendFailed(localized));
        }
    }
}

fn ws_row_resend_button(
    ws: WsSendSignals,
    controls: Arc<Controls>,
    line: ReadSignal<HeaderLine>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_shrink_0()
        .tooltip(label_tip("按原方向重发此帧", "Resend this frame"))
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .h(move || scaled_px(22.0))
                .px_1p5()
                .accessibility_label(tr_opt("重发", "Resend"))
                .on_press(move || resend_ws_line(ws, &controls, line, ui_lang(langs)))
                .child(
                    ui_xs(tr("重发", "Resend"))
                        .number_of_lines(1)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_secondary()),
                ),
        )
}

fn ws_live_badge() -> impl IntoElement {
    view()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .bg(status_ok_bg())
        .flex_row()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .child(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(status_ok_fg()),
        )
        .child(
            ui_xs(tr("实时连接中", "Live"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(status_ok_fg()),
        )
}

struct WsSegSpec {
    sig: Signal<u8>,
    a11y: (&'static str, &'static str),
    zero: (&'static str, &'static str),
    one: (&'static str, &'static str),
}

fn ws_segmented_pair(spec: WsSegSpec) -> impl IntoElement {
    let (r0, r1) = (element_ref(), element_ref());
    let target_ref = move || Some(if spec.sig.get() == 1 { r1 } else { r0 });
    let is0 = move || spec.sig.get() == 0;
    let is1 = move || spec.sig.get() == 1;
    ui_segmented_radio_track(tr_opt(spec.a11y.0, spec.a11y.1))
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
        .child(ui_tracked_radio(
            r0,
            is0,
            tr_opt(spec.zero.0, spec.zero.1),
            move || spec.sig.set(0),
            ui_xs(tr(spec.zero.0, spec.zero.1))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is0(), accent_blue_text(), fg_secondary())),
        ))
        .child(ui_tracked_radio(
            r1,
            is1,
            tr_opt(spec.one.0, spec.one.1),
            move || spec.sig.set(1),
            ui_xs(tr(spec.one.0, spec.one.1))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(is1(), accent_blue_text(), fg_secondary())),
        ))
}

fn ws_payload_input(ws: WsSendSignals, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    view().flex_1().min_w(px(140.0)).child(
        ui_text_input(
            move || ws.text.get(),
            move || SharedString::from(tr("WebSocket 发送内容", "WebSocket frame payload")()),
            move || {
                let l = ui_lang(langs);
                if ws.mode.get() == 1 {
                    t(l, "十六进制字节，如 deadbeef…", "Hex bytes, e.g. deadbeef…").to_string()
                } else {
                    t(l, "输入文本帧内容…", "Text frame payload…").to_string()
                }
            },
            move |next| {
                ws.text.set(next.to_string());
                if !ws.error.get_untracked().is_empty() {
                    ws.error.set(String::new());
                }
            },
        )
        .h(move || scaled_px(26.0))
        .text_size(move || scaled_px(12.0))
        .on_submit(move |_: &str| {
            submit_ws_send(ws, &controls, ui_lang(langs));
        }),
    )
}

fn ws_send_bar(ws: WsSendSignals, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let (c_in, c_btn) = (controls.clone(), controls);
    ui_col()
        .w_full()
        .px_3p5()
        .py_2()
        .gap_1p5()
        .bg(bg_code())
        .border_b_1()
        .border_b_color(border_subtle())
        .child(
            ui_row()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(ws_segmented_pair(WsSegSpec {
                    sig: ws.dir,
                    a11y: ("发送方向", "Send direction"),
                    zero: ("发往服务端", "To Server"),
                    one: ("发往客户端", "To Client"),
                }))
                .child(ws_segmented_pair(WsSegSpec {
                    sig: ws.mode,
                    a11y: ("负载格式", "Payload format"),
                    zero: ("文本", "Text"),
                    one: ("Hex", "Hex"),
                }))
                .child(ws_payload_input(ws, c_in))
                .child(
                    view()
                        .flex_shrink_0()
                        .tooltip(label_tip("发送 WebSocket 帧", "Send WebSocket frame"))
                        .child(
                            ui_button(ButtonVariant::Primary, ControlSize::Xs)
                                .h(move || scaled_px(26.0))
                                .px_2p5()
                                .accessibility_label(tr_opt("发送", "Send"))
                                .on_press(move || submit_ws_send(ws, &c_btn, ui_lang(langs)))
                                .child(
                                    compact_control_text(tr("发送", "Send"), TEXT_XS)
                                        .text_color(fg_on_accent()),
                                ),
                        ),
                ),
        )
        .child(when(
            move || !ws.error.get().is_empty(),
            move || {
                ui_xs(move || ws.error.get())
                    .text_color(status_err_fg())
                    .px_0p5()
            },
        ))
}

fn messages_content(
    shown: Shown,
    controls: Arc<Controls>,
    filtered_msgs: Memo<Vec<HeaderLine>>,
) -> impl IntoElement {
    let is_llm = move || shown.llm_stream.with(Option::is_some) && shown.msg_llm_view.get();
    when(move || shown.messages_loading.get(), detail_loading_row).otherwise(move || {
        let ai_c = controls.clone();
        let body_c = controls.clone();
        when(is_llm, move || {
            llm_stream_panel(shown.llm_stream, ai_c.clone())
        })
        .otherwise(move || {
            let send_c = body_c.clone();
            let row_c = body_c.clone();
            ui_col()
                .w_full()
                .child(when(
                    move || shown.ws.active.get(),
                    move || ws_send_bar(shown.ws, send_c.clone()),
                ))
                .child(
                    when(
                        move || filtered_msgs.with(Vec::is_empty),
                        || view().px_3p5().py_2p5().child(muted_line(tr("无", "None"))),
                    )
                    .otherwise(move || {
                        detail_kv_rows_with_action(
                            move || filtered_msgs.get(),
                            shown.pane_width,
                            true,
                            Some((shown.ws, row_c.clone())),
                        )
                    }),
                )
        })
    })
}

fn messages_toolbar(
    shown: Shown,
    controls: Arc<Controls>,
    filtered_msgs: Memo<Vec<HeaderLine>>,
) -> impl IntoElement {
    let (lines, search, dir, kind, msg_llm) = (
        shown.messages,
        shown.msg_search,
        shown.msg_dir,
        shown.msg_kind,
        shown.msg_llm_view,
    );
    let has_ws = move || lines.with(|items| items.iter().any(|l| present::is_ws_message(&l.name)));
    let has_llm = move || shown.llm_stream.with(Option::is_some);
    let is_llm = move || has_llm() && msg_llm.get();
    ui_row()
        .flex_wrap()
        .gap_1p5()
        .child(when(has_llm, move || {
            let (r_llm, r_raw) = (element_ref(), element_ref());
            let target_ref = move || Some(if msg_llm.get() { r_llm } else { r_raw });
            let llm_on = move || msg_llm.get();
            let raw_on = move || !msg_llm.get();
            ui_segmented_radio_track(tr_opt("消息视图", "Messages view"))
                .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
                .child(ui_tracked_radio(
                    r_llm,
                    llm_on,
                    tr_opt("AI 聚合", "AI Stream"),
                    move || msg_llm.set(true),
                    ui_xs(tr("AI 聚合", "AI Stream"))
                        .number_of_lines(1)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || ui_pick(llm_on(), accent_blue_text(), fg_secondary())),
                ))
                .child(ui_tracked_radio(
                    r_raw,
                    raw_on,
                    tr_opt("原始帧", "Raw"),
                    move || msg_llm.set(false),
                    ui_xs(tr("原始帧", "Raw"))
                        .number_of_lines(1)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || ui_pick(raw_on(), accent_blue_text(), fg_secondary())),
                ))
        }))
        .child(when(
            move || !is_llm() && has_ws(),
            move || {
                detail_filter_group(dir, &WS_DIR_FILTERS)
                    .accessibility_label(tr_opt("消息方向", "Message direction"))
            },
        ))
        .child(when(
            move || !is_llm() && has_ws(),
            move || {
                detail_filter_group(kind, &WS_KIND_FILTERS)
                    .accessibility_label(tr_opt("消息类型", "Message type"))
            },
        ))
        .child(when(
            move || !is_llm(),
            move || msg_search_box(search, filtered_msgs),
        ))
        .child(when(
            move || !is_llm() && filtered_msgs.with(|items| items.iter().any(|l| l.name != "…")),
            move || {
                let c = controls.clone();
                detail_button(tr("复制全部", "Copy all"), move || {
                    let payload = filtered_msgs.with(|items| {
                        items
                            .iter()
                            .filter(|l| l.name != "…")
                            .map(|l| format!("[{}]\n{}", l.name, l.value))
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    });
                    if !payload.is_empty() {
                        set_clipboard(payload);
                        set_status(&c, StatusMsg::CopiedMessage);
                    }
                })
            },
        ))
}

pub(crate) fn messages_section(
    shown: Shown,
    controls: Arc<Controls>,
    folded: Signal<u8>,
) -> impl IntoElement {
    let filtered_msgs = computed(move || {
        shown.messages.with(|lines| {
            shown
                .msg_search
                .with(|q| filter_message_lines(lines, q, shown.msg_dir.get(), shown.msg_kind.get()))
        })
    });
    let is_llm = move || shown.llm_stream.with(Option::is_some) && shown.msg_llm_view.get();
    let (fold_c, bar_c) = (controls.clone(), controls.clone());
    let header = detail_card_header_bar(folded, FOLD_MESSAGES)
        .flex_wrap()
        .child(
            card_fold_button(
                folded,
                FOLD_MESSAGES,
                tr_opt("消息", "Messages"),
                move || {
                    toggle_card_and_persist(folded, FOLD_MESSAGES, &fold_c);
                },
            )
            .child(section_title(tr("消息", "Messages")))
            .child(card_count_badge(move || {
                if shown.messages_loading.get() {
                    return "…".into();
                }
                let total_str = present::format_thousands(shown.messages.with(Vec::len) as u64);
                if is_llm()
                    || (shown.msg_search.get().trim().is_empty()
                        && shown.msg_dir.get() == 0
                        && shown.msg_kind.get() == 0)
                {
                    total_str
                } else {
                    let matched = filtered_msgs.with(Vec::len);
                    format!("{}/{total_str}", present::format_thousands(matched as u64))
                }
            }))
            .child(when(move || shown.ws.active.get(), ws_live_badge)),
        )
        .child(when(
            move || !card_folded(folded, FOLD_MESSAGES) && !shown.messages_loading.get(),
            move || messages_toolbar(shown, bar_c.clone(), filtered_msgs),
        ));
    detail_card_shell(
        folded,
        FOLD_MESSAGES,
        header,
        messages_content(shown, controls, filtered_msgs),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_header_lines_for_copy_supports_headers_and_query() {
        let lines = vec![
            HeaderLine {
                key: 1,
                name: "content-type".into(),
                value: "application/json".into(),
                hint: None,
            },
            HeaderLine {
                key: 2,
                name: "x-trace-id".into(),
                value: "abc-123".into(),
                hint: None,
            },
        ];
        assert_eq!(
            format_header_lines_for_copy(&lines, false),
            "content-type: application/json\nx-trace-id: abc-123"
        );
        assert_eq!(
            format_header_lines_for_copy(&lines, true),
            "content-type=application/json\nx-trace-id=abc-123"
        );
        assert_eq!(
            StatusMsg::CopiedHeaders {
                zh: "响应头",
                en: "Response headers"
            }
            .text(Lang::Zh),
            "已复制全部响应头"
        );
        assert_eq!(
            StatusMsg::CopiedHeaders {
                zh: "响应头",
                en: "Response headers"
            }
            .text(Lang::En),
            "Copied all response headers"
        );
    }
}
