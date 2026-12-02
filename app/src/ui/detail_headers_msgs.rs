#[allow(unused_imports)]
use super::*;

pub(crate) fn card_folded(folded: Signal<u8>, bit: u8) -> bool {
    folded.get() & bit != 0
}

pub(crate) fn toggle_card(folded: Signal<u8>, bit: u8) {
    folded.set(folded.get() ^ bit);
}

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

pub(crate) fn fold_mark(folded: Signal<u8>, bit: u8) -> impl IntoElement {
    ui_rotating_chevron(
        13.0,
        move || !card_folded(folded, bit),
        || color(fg_muted()),
    )
}

pub(crate) fn card_count_badge(count: impl IntoReactive<SharedString>) -> View {
    view()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(RADIUS_SM))
        .bg(bg_control())
        .child(
            ui_mono_xs(count)
                .tabular_nums()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_muted()),
        )
}

pub(crate) fn card_fold_button(
    folded: Signal<u8>,
    bit: u8,
    label: impl Fn() -> Option<SharedString> + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap_1p5()
        .px_1()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(label)
        .expanded(move || Some(!card_folded(folded, bit)))
        .on_press(move |_: &()| on_press())
        .child(fold_mark(folded, bit))
}

pub(crate) fn detail_card_header_bar(folded: Signal<u8>, bit: u8) -> View {
    ui_row_between()
        .flex_shrink_0()
        .px_3p5()
        .py_2()
        .border_b(move || px(if card_folded(folded, bit) { 0.0 } else { 1.0 }))
        .border_b_color(border_subtle())
}

pub(crate) fn detail_card_box() -> View {
    view()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .overflow_hidden()
}

pub(crate) fn detail_card_shell(
    folded: Signal<u8>,
    bit: u8,
    header: impl IntoElement,
    content: impl IntoElement,
) -> nsh_base::CollapsibleElement {
    // Keep `Prop::ComponentSlot("content")` on a plain `View` container, never directly on a reactive `If`/`Each`.
    collapsible()
        .open(move || !card_folded(folded, bit))
        .reveal(true)
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .overflow_hidden()
        .content(view().w_full().child(content))
        .child(header)
}

pub(crate) fn detail_segmented_group() -> nsh_base::RadioGroupElement {
    radio_group()
        .axis(Some(Axis::Horizontal))
        .flex_row()
        .items_center()
        .h(px(ControlSize::Xs.height()))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .overflow_hidden()
}

pub(crate) fn detail_filter_group(
    state: Signal<u8>,
    items: &[(u8, &'static str, &'static str)],
) -> nsh_base::RadioGroupElement {
    let mut row = detail_segmented_group();
    for &(val, zh, en) in items {
        row = row.child(msg_filter_chip(state, val, zh, en));
    }
    row
}

pub(crate) fn kv_key_width(pane_w: f32) -> f32 {
    if pane_w > 0.0 {
        (pane_w * 0.32).round().clamp(108.0, 176.0)
    } else {
        176.0
    }
}

pub(crate) fn kv_key_cell(pane_width: Signal<f32>, label: impl IntoReactive<SharedString>) -> Text {
    mono(label)
        .w(move || px(kv_key_width(pane_width.get())))
        .flex_shrink_0()
        .select_text()
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || scaled_px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg_muted())
}

pub(crate) fn kv_value_cell(line: ReadSignal<HeaderLine>) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .gap_1()
        .child(
            mono(move || line.with(|l| l.value.clone()))
                .select_text()
                .text_size(move || scaled_px(TEXT_SM))
                .text_color(fg_primary()),
        )
        .child(when(
            move || line.with(|l| l.hint.is_some()),
            move || {
                view()
                    .px_2()
                    .py_1()
                    .rounded(px(RADIUS_SM))
                    .bg(bg_control())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        mono(move || line.with(|l| l.hint.clone().unwrap_or_default()))
                            .select_text()
                            .text_size(move || scaled_px(TEXT_XS))
                            .text_color(fg_secondary()),
                    )
            },
        ))
}

fn pulse_if_motion(v: View, ms: f32) -> View {
    v.style_with(move |s| {
        if reduce_motion() {
            s
        } else {
            s.animation(ui_pulse_animation(ms))
        }
    })
}

pub(crate) fn detail_loading_row() -> impl IntoElement {
    ui_row()
        .px_3p5()
        .py_2p5()
        .gap_2()
        .child(pulse_if_motion(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(RADIUS_SM))
                .flex_shrink_0()
                .bg(accent_blue()),
            1200.0,
        ))
        .child(muted_line(tr("加载中…", "Loading…")))
}

pub(crate) fn detail_loading_box() -> impl IntoElement {
    let skel = |w| {
        pulse_if_motion(
            view()
                .w(relative(w))
                .h(px(8.0))
                .rounded(px(RADIUS_SM))
                .bg(bg_control()),
            1500.0,
        )
    };
    ui_col()
        .w_full()
        .bg(bg_code())
        .px_3p5()
        .py_3()
        .gap_2p5()
        .child(
            ui_row()
                .gap_2p5()
                .child(
                    progress()
                        .indeterminate(true)
                        .accessibility_label(move || SharedString::from(tr("加载中", "Loading")()))
                        .w(px(120.0))
                        .track_style(|s| {
                            s.w_full()
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(bg_control())
                                .overflow_hidden()
                        })
                        .indicator_style(|s| {
                            let s = s
                                .w(relative(0.42))
                                .h_full()
                                .rounded(px(2.0))
                                .bg(accent_blue());
                            if reduce_motion() {
                                s
                            } else {
                                s.animation(ui_pulse_animation(1100.0))
                            }
                        }),
                )
                .child(muted_line(tr("加载中…", "Loading…"))),
        )
        .child(ui_col().gap_1p5().child(skel(0.68)).child(skel(0.42)))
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

pub(crate) fn detail_kv_rows(
    lines: impl Fn() -> Vec<HeaderLine> + Copy + 'static,
    pane_width: Signal<f32>,
    hoverable: bool,
) -> impl IntoElement {
    ui_selectable_area(view().w_full()).child(each(
        lines,
        |l| l.key,
        move |line, index| {
            let mut row = view()
                .flex_row()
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
            row.child(kv_key_cell(pane_width, move || {
                line.with(|l| l.name.clone())
            }))
            .child(kv_value_cell(line))
        },
    ))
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

pub(crate) fn chip_palette(
    accent_fill: bool,
) -> (
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
    AdaptiveColor,
) {
    if accent_fill {
        (
            accent_blue(),
            bg_card(),
            accent_blue_hover(),
            accent_blue_active(),
            fg_on_accent(),
        )
    } else {
        (
            accent_blue_soft(),
            bg_control(),
            accent_blue_soft_hover(),
            bg_control_active(),
            accent_blue_text(),
        )
    }
}

pub(crate) fn segmented_chip(
    active: impl Fn() -> bool + Copy + 'static,
    accent_fill: bool,
    zh: &'static str,
    en: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let (on_bg, rest_bg, hov_on, act_on, fg_on) = chip_palette(accent_fill);
    radio()
        .checked(active)
        .h(px(ControlSize::Xs.height()))
        .px_2()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(move || if active() { on_bg } else { rest_bg })
        .hover(move |s| s.bg(move || if active() { hov_on } else { bg_control_hover() }))
        .active(move |s| {
            s.bg(move || {
                if active() {
                    act_on
                } else {
                    bg_control_active()
                }
            })
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt(zh, en))
        .on_change(move |next: &bool| {
            if *next {
                on_press();
            }
        })
        .child(
            ui_xs(tr(zh, en))
                .number_of_lines(1)
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || if active() { fg_on } else { fg_secondary() }),
        )
}

pub(crate) fn llm_mode_chip(
    current: Signal<bool>,
    target: bool,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    segmented_chip(
        move || current.get() == target,
        false,
        zh,
        en,
        move || current.set(target),
    )
}

pub(crate) fn msg_filter_chip(
    state: Signal<u8>,
    val: u8,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    segmented_chip(
        move || state.get() == val,
        true,
        zh,
        en,
        move || state.set(val),
    )
}

pub(crate) fn detail_search_input(
    search: Signal<String>,
    a11y: impl IntoReactive<SharedString> + 'static,
) -> Input {
    ui_text_input(
        search,
        a11y,
        tr("搜索…", "Search…"),
        move |val: &str| search.set(val.to_string()),
    )
    .h(px(ControlSize::Xs.height()))
    .border_color(move || {
        if search.get().trim().is_empty() {
            border_control()
        } else {
            accent_blue_border()
        }
    })
    .text_size(px(TEXT_XS))
}

pub(crate) fn detail_search_clear_chip(
    on_press: impl Fn() + 'static,
    count_fn: impl Fn() -> usize + 'static,
) -> View {
    view()
        .tooltip(label_tip("点击清空搜索", "Click to clear search"))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .px_1p5()
                .bg(accent_blue_soft())
                .hover(|style| style.bg(accent_blue_soft_hover()))
                .active(|style| style.bg(bg_control_active()))
                .border_color(accent_blue_border())
                .accessibility_label(tr_opt("清空搜索", "Clear search"))
                .on_press(on_press)
                .child(
                    ui_mono_xs(move || {
                        format!("{} ×", present::format_thousands(count_fn() as u64))
                    })
                    .tabular_nums()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_blue_text()),
                ),
        )
}

pub(crate) fn msg_search_box(
    search: Signal<String>,
    lines: Signal<Vec<HeaderLine>>,
    dir: Signal<u8>,
    kind: Signal<u8>,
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
                    move || {
                        filter_message_lines(&lines.get(), &search.get(), dir.get(), kind.get())
                            .len()
                    },
                )
            },
        ))
}

fn messages_content(shown: Shown, controls: Arc<Controls>) -> impl IntoElement {
    let filtered = move || {
        filter_message_lines(
            &shown.messages.get(),
            &shown.msg_search.get(),
            shown.msg_dir.get(),
            shown.msg_kind.get(),
        )
    };
    let is_llm = move || shown.llm_stream.with(Option::is_some) && shown.msg_llm_view.get();
    when(move || shown.messages_loading.get(), detail_loading_row).otherwise(move || {
        let ai_c = controls.clone();
        when(is_llm, move || {
            llm_stream_panel(shown.llm_stream, ai_c.clone())
        })
        .otherwise(move || {
            when(
                move || filtered().is_empty(),
                || view().px_3p5().py_2p5().child(muted_line(tr("无", "None"))),
            )
            .otherwise(move || detail_kv_rows(filtered, shown.pane_width, true))
        })
    })
}

fn messages_toolbar(shown: Shown, controls: Arc<Controls>) -> impl IntoElement {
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
            detail_segmented_group()
                .accessibility_label(tr_opt("消息视图", "Messages view"))
                .child(llm_mode_chip(msg_llm, true, "AI 聚合", "AI Stream"))
                .child(llm_mode_chip(msg_llm, false, "原始帧", "Raw"))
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
            move || msg_search_box(search, lines, dir, kind),
        ))
        .child(when(
            move || {
                !is_llm()
                    && filter_message_lines(&lines.get(), &search.get(), dir.get(), kind.get())
                        .iter()
                        .any(|l| l.name != "…")
            },
            move || {
                let c = controls.clone();
                detail_button(tr("复制全部", "Copy all"), move || {
                    let payload =
                        filter_message_lines(&lines.get(), &search.get(), dir.get(), kind.get())
                            .into_iter()
                            .filter(|l| l.name != "…")
                            .map(|l| format!("[{}]\n{}", l.name, l.value))
                            .collect::<Vec<_>>()
                            .join("\n\n");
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
                    let matched = filter_message_lines(
                        &shown.messages.get(),
                        &shown.msg_search.get(),
                        shown.msg_dir.get(),
                        shown.msg_kind.get(),
                    )
                    .len();
                    format!("{}/{total_str}", present::format_thousands(matched as u64))
                }
            })),
        )
        .child(when(
            move || !card_folded(folded, FOLD_MESSAGES) && !shown.messages_loading.get(),
            move || messages_toolbar(shown, bar_c.clone()),
        ));
    detail_card_shell(
        folded,
        FOLD_MESSAGES,
        header,
        messages_content(shown, controls),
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
