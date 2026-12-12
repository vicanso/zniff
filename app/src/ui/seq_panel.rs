#[allow(unused_imports)]
use super::*;

fn candidate_from_row(row: &RowLine, flow: Option<&crate::session::Flow>) -> SeqCandidate {
    if let Some(f) = flow {
        SeqCandidate {
            id: row.id,
            method: f.method.clone(),
            host: present::resolve_flow_host(f),
            path: present::resolve_flow_target(f, true),
            status: f.status,
            failed: f.error.is_some() && f.status.is_none(),
            elapsed: present::format_elapsed(f.started, f.finished_at),
            comment: f.comment.clone(),
            checked: true,
        }
    } else {
        SeqCandidate {
            id: row.id,
            method: row.method.to_string(),
            host: row.host.to_string(),
            path: row.path.to_string(),
            status: row.status,
            failed: row.failed,
            elapsed: row.elapsed.to_string(),
            comment: row.comment.clone(),
            checked: true,
        }
    }
}

pub(crate) fn begin_sequence_diagram(
    controls: &Controls,
    rows: Signal<Vec<Arc<RowLine>>>,
    seq_builder: SeqBuilder,
    compose: Compose,
    selected: Signal<Option<u64>>,
    shown_phase: Signal<Phase>,
) {
    let current_rows = rows.get();
    if current_rows.is_empty() {
        return;
    }
    let mut candidates: Vec<SeqCandidate> = with_active_session(controls, |session| {
        current_rows
            .into_iter()
            .map(|r| candidate_from_row(&r, session.get(r.id)))
            .collect()
    });
    candidates.sort_by_key(|c| c.id);
    seq_builder.resume_ids.set(Vec::new());
    reset_compose(compose);
    selected.set(None);
    shown_phase.set(Phase::Empty);
    seq_builder.redact_open.set(false);
    seq_builder.items.set(candidates);
    seq_builder.hover_bar.set(None);
    refresh_seq_diagram(controls, seq_builder);
    seq_builder.open.set(true);
}

pub(crate) fn resume_sequence_diagram(
    controls: &Controls,
    rows: Signal<Vec<Arc<RowLine>>>,
    seq_builder: SeqBuilder,
    compose: Compose,
    selected: Signal<Option<u64>>,
    shown_phase: Signal<Phase>,
) {
    let saved_ids: std::collections::HashSet<u64> = seq_builder
        .resume_ids
        .with_untracked(|ids| ids.iter().copied().collect());
    let saved_mode = seq_builder.resume_view_mode.get_untracked();
    begin_sequence_diagram(controls, rows, seq_builder, compose, selected, shown_phase);
    if !saved_ids.is_empty() {
        seq_builder.items.update(|items| {
            if items.iter().any(|item| saved_ids.contains(&item.id)) {
                for item in items {
                    item.checked = saved_ids.contains(&item.id);
                }
            }
        });
        seq_builder.view_mode.set(saved_mode);
        refresh_seq_diagram(controls, seq_builder);
    }
}

pub(crate) fn seq_source_kind_chip(
    source_flowchart: Signal<bool>,
    target_flowchart: bool,
    label: &'static str,
) -> impl IntoElement {
    let is_active = move || source_flowchart.get() == target_flowchart;
    style_seg_pill(button().selected(is_active).px_2(), is_active, 20.0)
        .accessibility_label(Some(SharedString::from(label)))
        .on_press(move |_: &()| source_flowchart.set(target_flowchart))
        .child(
            ui_mono_xs(label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || ui_pick(is_active(), fg_primary(), fg_muted())),
        )
}

pub(crate) fn seq_mermaid_source_view(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let editor_opts = CodeEditorOpts {
        line_numbers: true,
        line_height: 18.0,
        ..CodeEditorOpts::readonly_preview()
    };
    seq_preview_frame(seq_builder)
        .relative()
        .child(ui_readonly_code_editor(
            move || SharedString::from(active_seq_mermaid(seq_builder)),
            "plaintext",
            editor_opts,
        ))
        .child(when(
            move || !active_seq_mermaid(seq_builder).is_empty(),
            move || {
                let controls = controls.clone();
                seq_row(6.0)
                    .absolute()
                    .top(px(6.0))
                    .right(px(8.0))
                    .child(when(
                        move || {
                            seq_builder
                                .diagram
                                .with(|d| !d.flowchart_mermaid.is_empty())
                        },
                        move || {
                            seq_row(2.0)
                                .h(px(24.0))
                                .px(px(2.0))
                                .rounded(px(RADIUS_SM))
                                .border_1()
                                .border_color(border_control())
                                .bg(bg_control())
                                .children([
                                    seq_source_kind_chip(
                                        seq_builder.source_flowchart,
                                        false,
                                        "sequenceDiagram",
                                    ),
                                    seq_source_kind_chip(
                                        seq_builder.source_flowchart,
                                        true,
                                        "flowchart TD",
                                    ),
                                ])
                        },
                    ))
                    .child(
                        ui_button(ButtonVariant::Outline, ControlSize::Xs)
                            .bg(bg_card())
                            .accessibility_label(tr_opt("复制", "Copy"))
                            .on_press(move || {
                                set_clipboard(active_seq_mermaid(seq_builder));
                                set_status(&controls, StatusMsg::CopiedMermaid);
                            })
                            .child(
                                compact_control_text(tr("复制", "Copy"), TEXT_XS)
                                    .text_color(fg_secondary()),
                            ),
                    )
            },
        ))
}

/// Checkbox rows for the sequence diagram. Virtualized: only rows near viewport exist.
pub(crate) fn seq_candidate_list(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
) -> impl IntoElement {
    list(
        move || seq_builder.items.with(Vec::len),
        move |at| seq_candidate_row(seq_builder, controls.clone(), at),
    )
    .keys(move || {
        seq_builder
            .items
            .with(|items| items.iter().map(|i| i.id).collect::<Vec<_>>())
    })
    .estimated_item_size(px(32.0))
    .size_full()
}

fn seq_candidate_checkbox(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
    at: Position,
    item: Memo<SeqCandidate>,
) -> nsh_base::CheckboxElement {
    seq_interactive_row(
        checkbox()
            .checked(move || item.with(|i| i.checked))
            .w_full()
            .h(px(32.0))
            .px_2p5()
            .gap_2()
            .flex_row()
            .items_center()
            .bg(move || seq_row_stripe(at.index(), false))
            .border_t(move || px_if(at.index() > 0, 1.0))
            .border_t_color(border_subtle()),
    )
    .on_change(move |next: &bool| {
        let idx = at.index();
        seq_builder.items.update(|items| {
            if let Some(target) = items.get_mut(idx) {
                target.checked = *next;
            }
        });
        refresh_seq_diagram(&controls, seq_builder);
    })
    .indicator_style(|s| {
        s.w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(border_control())
            .bg(bg_card())
            .items_center()
            .justify_center()
            .checked(|c| c.border_color(accent_blue()).bg(accent_blue()))
    })
    .indicator(when(
        move || item.with(|i| i.checked),
        || glyph_px(10.0, || Glyph::Check, || color(fg_on_accent())),
    ))
}

fn checked_flow_count(seq_builder: SeqBuilder) -> usize {
    seq_builder
        .items
        .with(|items| items.iter().filter(|i| i.checked).count())
}

fn is_flowchart_mode(seq_builder: SeqBuilder) -> bool {
    let m = seq_builder.view_mode.get();
    m == 2 || (m == 3 && seq_builder.source_flowchart.get())
}

pub(crate) fn seq_candidate_row(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
    at: Position,
) -> impl IntoElement {
    let item = computed(move || {
        seq_builder
            .items
            .with(|items| items.get(at.index()).cloned())
            .unwrap_or_default()
    });
    seq_candidate_checkbox(seq_builder, controls, at, item)
        .child(seq_flow_id_label(
            move || item.with(|i| format!("#{}", i.id)),
            Some(36.0),
        ))
        .child(seq_method_badge(
            move || item.with(|i| i.method.clone()),
            Some(44.0),
        ))
        .child(
            seq_mono_ellip(
                move || item.with(|i| seq_candidate_target(i, seq_builder.include_query.get())),
                EllipsizeMode::Middle,
                TEXT_SM,
            )
            .flex_1()
            .text_color(fg_primary()),
        )
        .child(when(
            move || item.with(|i| !i.comment.is_empty()),
            move || {
                seq_comment_chip(
                    move || item.with(|i| format!("# {}", i.comment)),
                    140.0,
                    1.0,
                )
            },
        ))
        .child(seq_status_cell(
            move || item.with(|i| (i.status, i.failed)),
            Some(32.0),
        ))
        .child(
            seq_mono_xs(move || item.with(|i| i.elapsed.clone()))
                .min_w(px(52.0))
                .text_right()
                .flex_shrink_0()
                .text_color(fg_muted()),
        )
}

fn seq_panel_header(seq_builder: SeqBuilder) -> impl IntoElement {
    let langs = ui_langs();
    ui_row_between()
        .flex_wrap()
        .px_3p5()
        .py_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(
            seq_row(8.0)
                .child(section_title(tr("生成时序图", "Sequence diagram")))
                .child(ui_badge(
                    move || -> SharedString {
                        let (cs, ts) = (
                            present::format_thousands(checked_flow_count(seq_builder) as u64),
                            present::format_thousands(seq_builder.items.with(Vec::len) as u64),
                        );
                        match ui_lang(langs) {
                            Lang::Zh => format!("已选 {cs} / {ts}").into(),
                            Lang::En => format!("{cs} / {ts} selected").into(),
                        }
                    },
                    BadgeTone::Accent,
                )),
        )
        .child(detail_button(tr("关闭", "Close"), move || {
            seq_builder.resume_ids.set(Vec::new());
            close_sequence_diagram(seq_builder);
        }))
}

fn seq_candidate_toolbar(seq_builder: SeqBuilder, controls: Arc<Controls>) -> impl IntoElement {
    let (c_sel, c_opt) = (controls.clone(), controls);
    let sel_btns = [
        ("全选", "Select all", Some(true)),
        ("全不选", "Clear", Some(false)),
        ("反选", "Invert", None),
    ]
    .into_iter()
    .map(move |(zh, en, next_state)| {
        let ctrl = c_sel.clone();
        detail_button(tr(zh, en), move || {
            seq_builder.items.update(|items| {
                for item in items {
                    item.checked = next_state.unwrap_or(!item.checked);
                }
            });
            refresh_seq_diagram(&ctrl, seq_builder);
        })
    });
    let opt_btns = [
        ("含响应", "Responses", seq_builder.include_response),
        ("含查询参数", "Query string", seq_builder.include_query),
    ]
    .into_iter()
    .map(move |(zh, en, sig)| {
        let ctrl = c_opt.clone();
        seq_option_toggle(sig, zh, en, move || {
            refresh_seq_diagram(&ctrl, seq_builder);
        })
    });
    ui_row_between()
        .flex_wrap()
        .child(seq_row(6.0).children(sel_btns))
        .child(seq_row(6.0).children(opt_btns))
}

fn copy_seq_output(controls: &Controls, seq_builder: SeqBuilder, markdown: bool) {
    let count = checked_flow_count(seq_builder);
    if count == 0 {
        return;
    }
    let _ = refresh_seq_diagram(controls, seq_builder);
    let mermaid = active_seq_mermaid(seq_builder);
    if markdown {
        set_clipboard(present::mermaid_markdown_block(&mermaid));
        set_status(controls, StatusMsg::CopiedMermaidMarkdown);
    } else {
        set_clipboard(mermaid);
        set_status(controls, StatusMsg::SequenceGenerated { count });
    }
}

fn seq_export_and_tabs_bar(seq_builder: SeqBuilder, controls: Arc<Controls>) -> impl IntoElement {
    let (c_mermaid, c_md) = (controls.clone(), controls);
    let langs = ui_langs();
    let has_checked = move || checked_flow_count(seq_builder) > 0;
    let tab_refs = [
        (0_u8, "瀑布图", "Waterfall", element_ref()),
        (1_u8, "时序图", "Sequence", element_ref()),
        (2_u8, "依赖图", "Dependency", element_ref()),
        (3_u8, "源码", "Mermaid", element_ref()),
    ];
    let target_ref = move || {
        let cur = seq_builder.view_mode.get();
        tab_refs
            .iter()
            .find(|(idx, ..)| *idx == cur)
            .map(|(_, _, _, r)| *r)
    };
    let mode_tabs = tab_refs.into_iter().map(move |(target, zh, en, item_ref)| {
        seq_mode_tab(
            item_ref,
            seq_builder.view_mode,
            seq_builder.source_flowchart,
            target,
            zh,
            en,
        )
    });

    ui_row_between()
        .flex_wrap()
        .child(
            seq_row(6.0)
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .h(move || scaled_px(CONTROL_H))
                        .px_3()
                        .disabled(move || !has_checked())
                        .on_press(move || copy_seq_output(&c_mermaid, seq_builder, false))
                        .child(
                            control_text(move || {
                                let (zh, en) = ui_pick(
                                    is_flowchart_mode(seq_builder),
                                    ("复制 Mermaid（流程图）", "Copy Mermaid (Flowchart)"),
                                    ("复制 Mermaid（时序图）", "Copy Mermaid (Sequence)"),
                                );
                                t(ui_lang(langs), zh, en)
                            })
                            .text_color(fg_on_accent()),
                        ),
                )
                .child(seq_action_button(
                    tr("复制 Markdown", "Copy Markdown"),
                    has_checked,
                    move || copy_seq_output(&c_md, seq_builder, true),
                )),
        )
        .child(
            ui_segmented_tabs_track(tr_opt("时序视图", "Sequence view"))
                .child(ui_sliding_indicator(target_ref, SegmentedTone::Card))
                .children(mode_tabs),
        )
}

fn seq_preview_cap_banner(seq_builder: SeqBuilder) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || checked_flow_count(seq_builder) > SEQ_PREVIEW_CAP,
        move || {
            ui_banner(
                BadgeTone::Warn,
                seq_row(8.0)
                    .w_full()
                    .child(glyph_px(13.0, || Glyph::Alert, || color(status_warn_fg())))
                    .child(
                        text(move || {
                            let checked =
                                present::format_thousands(checked_flow_count(seq_builder) as u64);
                            match (ui_lang(langs), is_flowchart_mode(seq_builder)) {
                                (Lang::Zh, true) => format!("依赖图 / 流程图仅覆盖最近 {SEQ_PREVIEW_CAP} 条；切回「时序图」可复制全部 {checked} 条"),
                                (Lang::En, true) => format!("Dependency / Flowchart covers newest {SEQ_PREVIEW_CAP} flows; switch to Sequence to copy all {checked}"),
                                (Lang::Zh, false) => format!("仅预览最近 {SEQ_PREVIEW_CAP} 条；复制 Mermaid / Markdown 仍包含全部 {checked} 条"),
                                (Lang::En, false) => format!("Previewing newest {SEQ_PREVIEW_CAP} flows; Copy Mermaid / Markdown still includes all {checked}"),
                            }
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .tabular_nums()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(status_warn_fg()),
                    ),
            )
            .py_1p5()
            .border_color(status_warn_fg())
        },
    )
}

pub(crate) fn sequence_diagram_panel(
    seq_builder: SeqBuilder,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    let (list_ctrl, bar_ctrl, src_ctrl) = (controls.clone(), controls.clone(), controls);
    ui_card()
        .p(px(0.0))
        .gap(px(0.0))
        .border_color(border_strong())
        .overflow_hidden()
        .child(seq_panel_header(seq_builder))
        .child(
            ui_col()
                .w_full()
                .p_3p5()
                .gap_3()
                .child(seq_candidate_toolbar(seq_builder, bar_ctrl.clone()))
                .child(
                    view()
                        .w_full()
                        .h(move || {
                            let max_rows = seq_candidate_max_rows(window().height.0);
                            px(seq_builder.items.with(Vec::len).clamp(1, max_rows) as f32 * 32.0)
                        })
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(border_subtle())
                        .bg(bg_code())
                        .overflow_hidden()
                        .child(seq_candidate_list(seq_builder, list_ctrl)),
                )
                .child(seq_export_and_tabs_bar(seq_builder, bar_ctrl))
                .child(seq_preview_cap_banner(seq_builder))
                .child(dynamic(move || match seq_builder.view_mode.get() {
                    0 => seq_waterfall_view(seq_builder, selected, compose).into_element(),
                    1 => seq_swimlane_view(seq_builder, selected, compose).into_element(),
                    2 => seq_dependency_view(seq_builder, selected, compose).into_element(),
                    _ => seq_mermaid_source_view(seq_builder, src_ctrl.clone()).into_element(),
                })),
        )
}
