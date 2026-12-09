#[allow(unused_imports)]
use super::*;

type RedactPreviewData = (
    Option<(u64, String, String)>,
    String,
    String,
    redact::RedactReport,
);

pub(crate) fn begin_redact_preview(
    _controls: &Controls,
    rows: Signal<Vec<Arc<RowLine>>>,
    seq_builder: SeqBuilder,
    compose: Compose,
    selected: Signal<Option<u64>>,
    shown_phase: Signal<Phase>,
) {
    let pick = selected
        .get()
        .or_else(|| rows.with(|list| list.last().map(|r| r.id)));
    seq_builder.redact_flow_id.set(pick);
    reset_compose(compose);
    selected.set(None);
    shown_phase.set(Phase::Empty);
    seq_builder.open.set(false);
    seq_builder.redact_open.set(true);
}

fn compute_preview_pair(
    controls: &Controls,
    seq_builder: SeqBuilder,
    rows: Signal<Vec<Arc<RowLine>>>,
    langs: Signal<Option<Lang>>,
) -> RedactPreviewData {
    let empty = || {
        (
            None,
            String::new(),
            String::new(),
            redact::RedactReport::default(),
        )
    };
    let fallback_id = rows.with(|list| list.last().map(|r| r.id));
    let Some(id) = seq_builder.redact_flow_id.get().or(fallback_id) else {
        return empty();
    };
    let Some(flow) = with_active_session(controls, |session| {
        session.hydrated(id).or_else(|| {
            fallback_id
                .filter(|&last_id| last_id != id)
                .and_then(|last_id| session.hydrated(last_id))
        })
    }) else {
        return empty();
    };
    let opts = redact::RedactOptions::new(true, &seq_builder.redact_fields.get())
        .with_strict(seq_builder.redact_strict.get());
    let (before, after, report) =
        redact::format_redact_preview(&flow, &opts, ui_lang(langs) == Lang::Zh);
    (
        Some((flow.id, flow.method, flow.url)),
        before,
        after,
        report,
    )
}

fn redact_toggle_colors(
    active: bool,
    ok_tone: bool,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match (active, ok_tone) {
        (true, true) => (
            status_ok_fg(),
            status_ok_bg(),
            status_ok_bg_hover(),
            status_ok_fg(),
        ),
        (true, false) => (
            accent_blue_border(),
            accent_blue_soft(),
            accent_blue_soft_hover(),
            accent_blue_text(),
        ),
        (false, _) => (
            border_control(),
            bg_control(),
            bg_control_hover(),
            fg_secondary(),
        ),
    }
}

fn save_redact_flag(
    controls: &Arc<Controls>,
    sig: Signal<bool>,
    lock_fn: impl Fn(&Controls) -> &std::sync::Mutex<bool>,
    cfg_fn: impl FnOnce(&mut config::Config, bool) + Send + 'static,
) {
    let next = !sig.get();
    sig.set(next);
    *lock_fn(controls).lock().unwrap_or_else(|e| e.into_inner()) = next;
    save_config_or_notify(controls, PrefName::Redact, move |cfg| cfg_fn(cfg, next));
}

fn redact_toggle_pill(
    sig: Signal<bool>,
    ok_tone: bool,
    a11y: Option<(&'static str, &'static str)>,
    label: impl IntoReactive<SharedString>,
    on_toggle: impl Fn() + 'static,
) -> nsh_base::ToggleElement {
    let pressed = move || sig.get();
    let pill = toggle()
        .pressed(pressed)
        .h(px(24.0))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || redact_toggle_colors(pressed(), ok_tone).0)
        .bg(move || redact_toggle_colors(pressed(), ok_tone).1)
        .hover(move |s| s.bg(move || redact_toggle_colors(pressed(), ok_tone).2))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .flex_row()
        .items_center()
        .on_change(move |_: &bool| on_toggle())
        .child(
            text(label)
                .number_of_lines(1)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || redact_toggle_colors(pressed(), ok_tone).3),
        );
    match a11y {
        Some((zh, en)) => pill.accessibility_label(tr_opt(zh, en)),
        None => pill,
    }
}

fn redact_header_toggles(
    seq_builder: SeqBuilder,
    controls: &Arc<Controls>,
    langs: Signal<Option<Lang>>,
) -> View {
    let (c_exp, c_str) = (controls.clone(), controls.clone());
    let export_pill = redact_toggle_pill(
        seq_builder.redact_export,
        true,
        None,
        move || -> SharedString {
            let lang = ui_lang(langs);
            if seq_builder.redact_export.get() {
                t(lang, "脱敏：已开启", "Redaction: ON").into()
            } else {
                t(
                    lang,
                    "脱敏：已关闭（点击开启）",
                    "Redaction: OFF (click to enable)",
                )
                .into()
            }
        },
        move || {
            save_redact_flag(
                &c_exp,
                seq_builder.redact_export,
                |c| &c.redact_export,
                |cfg, v| cfg.redact_export = v,
            );
        },
    );
    let strict_pill = view()
        .tooltip(label_tip(
            "开启后将无法按字段脱敏的非结构化或二进制正文替换为占位文本",
            "Replace unstructured or binary bodies with a placeholder when redacting",
        ))
        .child(redact_toggle_pill(
            seq_builder.redact_strict,
            false,
            Some(("严格遮罩", "Strict mask")),
            tr("严格遮罩", "Strict mask"),
            move || {
                save_redact_flag(
                    &c_str,
                    seq_builder.redact_strict,
                    |c| &c.redact_strict,
                    |cfg, v| cfg.redact_strict = v,
                );
            },
        ));
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(section_title(tr(
            "导出与分享脱敏设置",
            "Export & share redaction",
        )))
        .child(export_pill)
        .child(strict_pill)
}

fn redact_header_bar(
    seq_builder: SeqBuilder,
    controls: &Arc<Controls>,
    filter: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> View {
    let (c_har, c_html) = (controls.clone(), controls.clone());
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3p5()
        .py_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(redact_header_toggles(seq_builder, controls, langs))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(seq_action_button(
                    tr("导出 HAR", "Export HAR"),
                    || true,
                    move || {
                        export_har_file(c_har.clone(), &filter.get());
                    },
                ))
                .child(seq_action_button(
                    tr("导出 HTML", "Export HTML"),
                    || true,
                    move || {
                        export_html_file(c_html.clone(), &filter.get(), ui_lang(langs) == Lang::Zh);
                    },
                ))
                .child(seq_action_button(
                    tr("关闭", "Close"),
                    || true,
                    move || {
                        seq_builder.redact_open.set(false);
                    },
                )),
        )
}

fn redact_fields_input(seq_builder: SeqBuilder, controls: Arc<Controls>) -> View {
    let fields_save_timer = Rc::new(RefCell::new(None));
    view()
        .gap_1()
        .child(
            text(tr(
                "附加敏感字段或请求头名（逗号或空格分隔）",
                "Extra sensitive field or header names (comma or space separated)",
            ))
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg_secondary()),
        )
        .child(
            ui_text_input(
                seq_builder.redact_fields,
                tr("自定义脱敏字段", "Custom redaction fields"),
                tr(
                    "例如: x-custom-token, phone, id_card",
                    "e.g. x-custom-token, phone, card_number",
                ),
                move |val| {
                    let text_val = val.to_string();
                    seq_builder.redact_fields.set(text_val.clone());
                    *controls
                        .redact_fields
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = text_val.clone();
                    let save_controls = controls.clone();
                    fields_save_timer.replace(Some(set_timeout(
                        Duration::from_millis(500),
                        move || {
                            save_config_or_notify(&save_controls, PrefName::Redact, |cfg| {
                                cfg.redact_fields = text_val
                            });
                        },
                    )));
                },
            )
            .h(px(30.0)),
        )
}

fn redact_warn_badge(
    preview_pair: Memo<RedactPreviewData>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    when(
        move || {
            preview_pair.with(|(m, _, _, r)| {
                m.is_some() && (r.has_unsanitizable_body() || r.has_strict_masked_body())
            })
        },
        move || {
            view()
                .px_2()
                .py_0p5()
                .rounded(px(RADIUS_SM))
                .bg(status_warn_bg())
                .border_1()
                .border_color(status_warn_fg())
                .flex_row()
                .items_center()
                .gap_1()
                .child(glyph_px(12.0, || Glyph::Alert, || color(status_warn_fg())))
                .child(
                    text(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if preview_pair.with(|(_, _, _, r)| r.has_strict_masked_body()) {
                            t(
                                lang,
                                "严格模式已遮罩非结构化/二进制正文",
                                "Unstructured/binary body masked by strict mode",
                            )
                            .into()
                        } else {
                            t(
                                lang,
                                "含非结构化/二进制正文（无法按字段脱敏）",
                                "Body format cannot be structurally sanitized",
                            )
                            .into()
                        }
                    })
                    .number_of_lines(1)
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(status_warn_fg()),
                )
        },
    )
}

fn redact_preview_summary(
    preview_pair: Memo<RedactPreviewData>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    mono(move || {
        let lang = ui_lang(langs);
        preview_pair.with(|(meta, _, _, r)| {
            let Some((id, method, url)) = meta else {
                return t(
                    lang,
                    "脱敏预览（当前列表暂无流量）",
                    "Redaction preview (no flows in current list)",
                )
                .into();
            };
            match lang {
                Lang::Zh => format!(
                    "预览 #{id} {method} {url} · 脱敏头 {} · 参数 {} · 正文字段 {}",
                    r.redacted_headers, r.redacted_query_params, r.redacted_body_fields
                ),
                Lang::En => format!(
                    "Preview #{id} {method} {url} · headers {} · query {} · body fields {}",
                    r.redacted_headers, r.redacted_query_params, r.redacted_body_fields
                ),
            }
        })
    })
    .tabular_nums()
    .flex_1()
    .min_w(px(160.0))
    .number_of_lines(1)
    .text_overflow(EllipsizeMode::Middle)
    .text_size(px(TEXT_XS))
    .text_color(fg_secondary())
}

fn redact_preview_diff_card(
    preview_pair: Memo<RedactPreviewData>,
    langs: Signal<Option<Lang>>,
) -> View {
    view()
        .mt_1()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_b_color(border_subtle())
                .child(redact_preview_summary(preview_pair, langs))
                .child(redact_warn_badge(preview_pair, langs)),
        )
        .child(
            when(move || preview_pair.with(|(m, _, _, _)| m.is_some()), move || {
                guard_culled_pointer_events(view())
                    .h(move || px((window().height.0 - 300.0).clamp(180.0, 480.0)))
                    .overflow_hidden()
                    .child(
                        diff_view()
                            .old_value(move || preview_pair.with(|(_, b, _, _)| SharedString::from(b.clone())))
                            .new_value(move || preview_pair.with(|(_, _, a, _)| SharedString::from(a.clone())))
                            .layout(DiffLayout::Unified)
                            .language("plaintext")
                            .soft_wrap(true)
                            .select_line_on_press(true)
                            .font_size(move || scaled_px(12.0))
                            .line_height(move || scaled_px(18.0))
                            .size_full(),
                    )
            })
            .otherwise(move || {
                view().w_full().px_4().py_6().items_center().justify_center().child(
                    text(tr(
                        "当前列表中暂无可预览的流量，请先捕获或选择一条请求。",
                        "No flow available for redaction preview yet — capture or select a flow first.",
                    ))
                    .text_size(px(TEXT_SM))
                    .text_color(fg_muted()),
                )
            }),
        )
}

pub(crate) fn redact_preview_panel(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filter: Signal<String>,
) -> impl IntoElement {
    let preview_controls = controls.clone();
    let langs = ui_langs();
    let preview_pair =
        computed(move || compute_preview_pair(&preview_controls, seq_builder, rows, langs));

    ui_card()
        .p_0()
        .gap_0()
        .border_color(border_strong())
        .overflow_hidden()
        .child(redact_header_bar(seq_builder, &controls, filter, langs))
        .child(
            view()
                .p_3p5()
                .gap_2p5()
                .child(when(move || !seq_builder.redact_export.get(), move || {
                    ui_banner(
                        BadgeTone::Warn,
                        view()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(glyph_px(13.0, || Glyph::Alert, || color(status_warn_fg())))
                            .child(
                                text(tr(
                                    "导出脱敏当前已关闭：直接导出 HAR/HTML 将包含原始明文；下方仅为开启脱敏后的模拟对比。",
                                    "Export redaction is currently OFF — HAR/HTML exports will include raw values; preview below simulates redaction ON.",
                                ))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(TEXT_SM))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(status_warn_fg()),
                            ),
                    )
                    .border_color(status_warn_fg())
                }))
                .child(
                    text(tr(
                        "默认脱敏：Authorization、Proxy-Authorization、Cookie、Set-Cookie、X-Api-Key，以及 URL 查询参数、JSON 和表单中的 password、token、access_token、secret、api_key、session_id、jwt 等字段。仅作用于导出的 HAR/HTML 与实时分享副本，不改动抓包记录或重放数据。",
                        "Defaults: Authorization, Proxy-Authorization, Cookie, Set-Cookie, X-Api-Key, plus password, token, access_token, secret, api_key, session_id, jwt in query/JSON/form. Sanitizes exported/shared copies only without modifying captured flows or replay data.",
                    ))
                    .text_size(px(TEXT_SM))
                    .text_color(fg_muted()),
                )
                .child(redact_fields_input(seq_builder, controls))
                .child(redact_preview_diff_card(preview_pair, langs)),
        )
}
