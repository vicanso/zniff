#[allow(unused_imports)]
use super::*;

pub(crate) fn dep_kind_prefix(kind: present::DepKind, lang: Lang) -> &'static str {
    let (zh, en) = match kind {
        present::DepKind::Cookie => ("[Cookie] 依赖", "[Cookie]"),
        present::DepKind::Token => ("[Token] 依赖", "[Token]"),
        present::DepKind::Redirect => ("↪ 重定向依赖", "↪ Redirect"),
        present::DepKind::QueryParam => ("[Query] 参数依赖", "[Query]"),
        present::DepKind::BodyOrPath => ("[Data] 字段依赖", "[Data]"),
        present::DepKind::Sequential => ("[After] 时序后继", "[After]"),
    };
    t(lang, zh, en)
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct DepFlatRow {
    pub(crate) stage_no: usize,
    pub(crate) stage_bar_count: usize,
    pub(crate) stage_offset_label: String,
    pub(crate) stage_span_label: String,
    pub(crate) stage_has_hard_dep: bool,
    pub(crate) is_first_in_stage: bool,
    pub(crate) is_last_in_stage: bool,
    pub(crate) bar: present::WaterfallBar,
}

pub(crate) fn build_dep_flat_rows(d: &present::SequenceDiagramData) -> Vec<DepFlatRow> {
    let mut out = Vec::with_capacity(d.bars.len());
    for stage in &d.stages {
        let count = stage.bar_indices.len();
        let has_hard = stage.bar_indices.iter().any(|&idx| {
            d.bars
                .get(idx)
                .is_some_and(|b| b.deps.iter().any(|dep| dep.kind.is_hard()))
        });
        for (pos, &bar_idx) in stage.bar_indices.iter().enumerate() {
            let Some(bar) = d.bars.get(bar_idx).cloned() else {
                continue;
            };
            out.push(DepFlatRow {
                stage_no: stage.stage_no,
                stage_bar_count: count,
                stage_offset_label: stage.offset_label.clone(),
                stage_span_label: stage.span_label.clone(),
                stage_has_hard_dep: has_hard,
                is_first_in_stage: pos == 0,
                is_last_in_stage: pos + 1 == count,
                bar,
            });
        }
    }
    out
}

fn dep_summary_header(seq_builder: SeqBuilder, langs: Signal<Option<Lang>>) -> View {
    let summary = seq_text_ellip(move || {
        let lang = ui_lang(langs);
        seq_builder.diagram.with(|d| {
            let (stages, hard) = (d.stages.len(), d.hard_dep_count);
            let conc = d.stages.iter().filter(|s| s.bar_indices.len() > 1).count();
            match lang {
                Lang::Zh => {
                    format!("共 {stages} 个阶段 · {conc} 组并发 · 识别出 {hard} 处参数/Cookie 依赖")
                }
                Lang::En => {
                    format!("{stages} stages · {conc} concurrent groups · {hard} data dependencies")
                }
            }
        })
    })
    .tabular_nums()
    .flex_1()
    .font_weight(FontWeight::MEDIUM)
    .text_color(fg_secondary());
    let legend = seq_row(8.0)
        .child(ui_badge(
            tr("↪ 参数/Cookie 传递", "↪ Data flow"),
            BadgeTone::Accent,
        ))
        .child(ui_badge(
            tr("★ 关键路径", "★ Critical path"),
            BadgeTone::Warn,
        ));
    seq_subview_header(30.0, summary, legend)
}

pub(crate) fn seq_dependency_view(
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    let (langs, flat_rows) = (ui_langs(), seq_builder.flat_rows);
    seq_diagram_shell(
        seq_preview_frame(seq_builder),
        move || seq_builder.diagram.with(|d| d.stages.is_empty()),
        move || {
            view()
                .size_full()
                .child(dep_summary_header(seq_builder, langs))
                .child(
                    virtual_list(
                        move || flat_rows.with(Vec::len),
                        move |at| {
                            seq_dependency_row(seq_builder, flat_rows, selected, compose, langs, at)
                        },
                    )
                    .keys(move || {
                        flat_rows.with(|r| r.iter().map(|x| x.bar.flow_id).collect::<Vec<u64>>())
                    })
                    .estimated_item_size(px(56.0))
                    .content_padding(px(12.0))
                    .flex_1()
                    .w_full(),
                )
        },
    )
}

fn dep_badge_colors(hard: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if hard {
        (accent_blue_soft(), accent_blue_border(), accent_blue_text())
    } else {
        (bg_control(), border_subtle(), fg_secondary())
    }
}

pub(crate) fn seq_dep_badge(
    row: Memo<DepFlatRow>,
    langs: Signal<Option<Lang>>,
    slot: usize,
) -> impl IntoElement {
    let dep = computed(move || row.with(|r| r.bar.deps.get(slot).cloned()));
    let is_hard = move || dep.with(|d| d.as_ref().is_some_and(|d| d.kind.is_hard()));
    when(
        move || dep.with(Option::is_some),
        move || {
            seq_pill(
                1.5,
                move || dep_badge_colors(is_hard()).0,
                seq_mono_xs(move || {
                    dep.with(|d| {
                        d.as_ref().map_or_else(String::new, |d| {
                            format!(
                                "{} #{} · {}",
                                dep_kind_prefix(d.kind, ui_lang(langs)),
                                d.from_flow_id,
                                d.label
                            )
                        })
                    })
                })
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || dep_badge_colors(is_hard()).2),
            )
            .px_2()
            .border_1()
            .border_color(move || dep_badge_colors(is_hard()).1)
        },
    )
}

fn dep_stage_connector(row: Memo<DepFlatRow>, langs: Signal<Option<Lang>>) -> impl IntoElement {
    when(
        move || row.with(|r| r.is_first_in_stage && r.stage_no > 1),
        move || {
            seq_row(8.0)
                .w_full()
                .h(px(28.0))
                .justify_center()
                .child(
                    mono("↓")
                        .text_size(px(TEXT_MD))
                        .font_weight(FontWeight::BOLD)
                        .text_color(accent_blue_text()),
                )
                .child(
                    seq_pill(
                        1.5,
                        bg_card(),
                        text(move || {
                            row.with(|r| {
                                let st = r.stage_no;
                                match (r.stage_has_hard_dep, ui_lang(langs)) {
                                    (true, Lang::Zh) => {
                                        format!("携带前序阶段返回参数进入阶段 {st}")
                                    }
                                    (true, Lang::En) => {
                                        format!("Passes response data into Stage {st}")
                                    }
                                    (false, Lang::Zh) => {
                                        format!("等待阶段 {} 响应完成后触发", st.saturating_sub(1))
                                    }
                                    (false, Lang::En) => {
                                        format!(
                                            "Triggered after Stage {} completed",
                                            st.saturating_sub(1)
                                        )
                                    }
                                }
                            })
                        })
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                    )
                    .px_2()
                    .border_1()
                    .border_color(border_subtle()),
                )
        },
    )
}

fn dep_stage_header(row: Memo<DepFlatRow>, langs: Signal<Option<Lang>>) -> impl IntoElement {
    when(
        move || row.with(|r| r.is_first_in_stage),
        move || {
            ui_row_between()
                .h(px(26.0))
                .px_3()
                .rounded_t(px(RADIUS_MD))
                .border_1()
                .border_color(border_control())
                .border_b_color(border_subtle())
                .bg(bg_control())
                .child(
                    seq_row(8.0)
                        .child(
                            text(move || {
                                let no = row.with(|r| r.stage_no);
                                match ui_lang(langs) {
                                    Lang::Zh => format!("阶段 {no}"),
                                    Lang::En => format!("Stage {no}"),
                                }
                            })
                            .tabular_nums()
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg_primary()),
                        )
                        .child(ui_tone_badge(
                            move || -> SharedString {
                                let count = row.with(|r| r.stage_bar_count);
                                match (count > 1, ui_lang(langs)) {
                                    (true, Lang::Zh) => format!("并发 ×{count}").into(),
                                    (true, Lang::En) => format!("Concurrent ×{count}").into(),
                                    (false, Lang::Zh) => "串行单步".into(),
                                    (false, Lang::En) => "Sequential".into(),
                                }
                            },
                            move || {
                                ui_pick(
                                    row.with(|r| r.stage_bar_count > 1),
                                    BadgeTone::Accent,
                                    BadgeTone::Neutral,
                                )
                            },
                        )),
                )
                .child(
                    seq_mono_xs(move || {
                        row.with(|r| format!("[{}] · {}", r.stage_offset_label, r.stage_span_label))
                    })
                    .text_color(fg_muted()),
                )
        },
    )
}

fn dep_row_main_line(row: Memo<DepFlatRow>) -> impl IntoElement {
    seq_row(8.0)
        .w_full()
        .child(
            view()
                .w(px(3.0))
                .h(px(16.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(move || row.with(|r| seq_bar_color(r.bar.failed, r.bar.status))),
        )
        .child(seq_flow_id_label(
            move || row.with(|r| format!("#{}", r.bar.flow_id)),
            Some(36.0),
        ))
        .child(seq_method_badge(
            move || row.with(|r| r.bar.method.clone()),
            Some(44.0),
        ))
        .child(
            seq_mono_ellip(
                move || row.with(|r| format_host_target(&r.bar.host, &r.bar.target)),
                EllipsizeMode::Middle,
                TEXT_SM,
            )
            .flex_1()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg_primary()),
        )
        .child(when(
            move || row.with(|r| r.bar.on_critical_path),
            || ui_badge(tr("★ 关键路径", "★ Critical"), BadgeTone::Warn),
        ))
        .child(seq_status_cell(
            move || row.with(|r| (r.bar.status, r.bar.failed)),
            Some(32.0),
        ))
        .child(
            seq_mono_xs(move || {
                row.with(|r| {
                    let b = &r.bar;
                    if b.size_label.is_empty() {
                        format!("[{}] · {}", b.offset_label, b.duration_label)
                    } else {
                        format!(
                            "[{}] · {} · {}",
                            b.offset_label, b.duration_label, b.size_label
                        )
                    }
                })
            })
            .flex_shrink_0()
            .text_color(fg_muted()),
        )
}

fn dep_row_footer(row: Memo<DepFlatRow>, langs: Signal<Option<Lang>>) -> impl IntoElement {
    when(
        move || row.with(|r| !r.bar.deps.is_empty() || !r.bar.comment.is_empty()),
        move || {
            seq_row(6.0)
                .w_full()
                .pl_3()
                .flex_wrap()
                .children((0..4).map(move |slot| seq_dep_badge(row, langs, slot)))
                .child(when(
                    move || row.with(|r| r.bar.deps.len() > 4),
                    move || {
                        ui_badge(
                            move || {
                                SharedString::from(format!(
                                    "+{}",
                                    row.with(|r| r.bar.deps.len().saturating_sub(4))
                                ))
                            },
                            BadgeTone::Neutral,
                        )
                    },
                ))
                .child(when(
                    move || row.with(|r| !r.bar.comment.is_empty()),
                    move || {
                        seq_comment_chip(
                            move || row.with(|r| format!("# {}", r.bar.comment)),
                            200.0,
                            1.5,
                        )
                    },
                ))
        },
    )
}

pub(crate) fn seq_dependency_row(
    seq_builder: SeqBuilder,
    rows: Memo<Vec<DepFlatRow>>,
    selected: Signal<Option<u64>>,
    compose: Compose,
    langs: Signal<Option<Lang>>,
    at: Position,
) -> impl IntoElement {
    let row = computed(move || {
        rows.with(|r| r.get(at.index()).cloned())
            .unwrap_or_default()
    });
    view()
        .w_full()
        .child(dep_stage_connector(row, langs))
        .child(dep_stage_header(row, langs))
        .child(
            seq_interactive_row(
                button()
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_1p5()
                    .bg(bg_card())
                    .border_l_1()
                    .border_r_1()
                    .border_color(border_control())
                    .border_t(move || px_if(row.with(|r| !r.is_first_in_stage), 1.0))
                    .border_t_color(border_subtle())
                    .border_b(move || px_if(row.with(|r| r.is_last_in_stage), 1.0))
                    .border_b_color(border_control())
                    .rounded_b(move || px_if(row.with(|r| r.is_last_in_stage), RADIUS_MD)),
            )
            .on_press(move |_: &()| {
                jump_to_seq_flow(row.with(|r| r.bar.flow_id), selected, compose, seq_builder);
            })
            .child(dep_row_main_line(row))
            .child(dep_row_footer(row, langs)),
        )
}

const WF_RATIOS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

fn wf_x(pad_x: f32, w: f32, ms: f64, max_ms: f32) -> f32 {
    pad_x + (ms as f32 / max_ms) * w
}

pub(crate) const SEQ_WF_ROW_H: f32 = 30.0;

pub(crate) fn seq_wf_left_col_width(viewport_w: f32) -> f32 {
    if viewport_w > 0.0 {
        (viewport_w * 0.38).round().clamp(132.0, 260.0)
    } else {
        240.0
    }
}

fn wf_header_bar(seq_builder: SeqBuilder, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let title = seq_text_ellip(tr(
        "关键路径瀑布图（折线连接上下游依赖，垂直重叠代表同时并发）",
        "Critical-path waterfall (connectors show dependencies; vertical overlap shows concurrency)",
    ))
    .flex_1()
    .font_weight(FontWeight::MEDIUM)
    .text_color(fg_secondary());

    let hover_info = seq_mono_ellip(
        move || {
            let hovered = seq_builder.hover_bar.get();
            seq_builder.diagram.with(|d| {
                if let Some(idx) = hovered
                    && let Some(b) = d.bars.get(idx)
                {
                    let dep_note = b
                        .deps
                        .first()
                        .map(|dep| {
                            format!(
                                "{}{} ({})",
                                t(ui_lang(langs), " · 依赖 #", " · dep #"),
                                dep.from_flow_id,
                                dep.label
                            )
                        })
                        .unwrap_or_default();
                    return format!(
                        "#{} {} {} · [+{:.0}ms .. +{:.0}ms] ({}){dep_note}",
                        b.flow_id, b.method, b.target, b.start_ms, b.end_ms, b.duration_label
                    );
                }
                format!("0 ms .. {:.0} ms", wf_max_ms(d, 0.0))
            })
        },
        EllipsizeMode::Middle,
        TEXT_XS,
    )
    .tabular_nums()
    .max_w(relative(0.55))
    .text_right()
    .text_color(accent_blue_text());

    seq_subview_header(28.0, title, hover_info)
}

fn wf_ruler_bar(
    seq_builder: SeqBuilder,
    viewport_w: Signal<f32>,
    track_w: Signal<f32>,
) -> impl IntoElement {
    seq_row(0.0)
        .h(px(22.0))
        .w_full()
        .flex_shrink_0()
        .border_b_1()
        .border_b_color(border_subtle())
        .bg(bg_control())
        .child(
            seq_row(0.0)
                .w(move || px(seq_wf_left_col_width(viewport_w.get())))
                .h_full()
                .flex_shrink_0()
                .px_2p5()
                .border_r_1()
                .border_r_color(border_subtle())
                .child(
                    seq_text_ellip(tr("阶段 / 接口", "Stage / Endpoint"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_muted()),
                ),
        )
        .child(
            bind_viewport_width(
                seq_row(0.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .px_3()
                    .justify_between(),
                track_w,
            )
            .children(WF_RATIOS.into_iter().map(move |ratio| {
                seq_mono_xs(move || {
                    let tw = track_w.get();
                    if tw > 0.0 && tw < 220.0 && (ratio == 0.25 || ratio == 0.75) {
                        return String::new();
                    }
                    let ms = seq_builder.diagram.with(|d| wf_max_ms(d, 1.0)) * ratio as f64;
                    if ms >= 1000.0 {
                        format!("+{:.1}s", ms / 1000.0)
                    } else {
                        format!("+{ms:.0}ms")
                    }
                })
                .text_color(fg_muted())
            })),
        )
}

pub(crate) fn seq_waterfall_view(
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    let langs = ui_langs();
    let (track_w, viewport_w) = (seq_builder.track_w, seq_builder.viewport_w);
    seq_diagram_shell(
        bind_viewport_width(seq_preview_frame(seq_builder), viewport_w),
        move || seq_builder.diagram.with(|d| d.bars.is_empty()),
        move || {
            view()
                .size_full()
                .child(wf_header_bar(seq_builder, langs))
                .child(wf_ruler_bar(seq_builder, viewport_w, track_w))
                .child(
                    virtual_list(
                        move || seq_builder.diagram.with(|d| d.bars.len()),
                        move |at| seq_waterfall_row(seq_builder, track_w, selected, compose, at),
                    )
                    .keys(move || {
                        seq_builder
                            .diagram
                            .with(|d| d.bars.iter().map(|b| b.flow_id).collect::<Vec<u64>>())
                    })
                    .estimated_item_size(px(SEQ_WF_ROW_H))
                    .flex_1()
                    .w_full(),
                )
        },
    )
}

fn wf_left_column(
    bar_item: Memo<present::WaterfallBar>,
    viewport_w: Signal<f32>,
) -> impl IntoElement {
    seq_row(6.0)
        .w(move || px(seq_wf_left_col_width(viewport_w.get())))
        .h_full()
        .px_2p5()
        .flex_shrink_0()
        .border_r_1()
        .border_r_color(border_subtle())
        .child(
            ui_badge(
                move || SharedString::from(bar_item.with(|b| format!("S{}", b.stage))),
                BadgeTone::Neutral,
            )
            .px_1(),
        )
        .child(seq_flow_id_label(
            move || bar_item.with(|b| format!("#{}", b.flow_id)),
            None,
        ))
        .child(seq_method_badge(
            move || bar_item.with(|b| b.method.clone()),
            None,
        ))
        .child(
            seq_mono_ellip(
                move || bar_item.with(|b| b.target.clone()),
                EllipsizeMode::Middle,
                TEXT_XS,
            )
            .flex_1()
            .text_color(fg_primary()),
        )
        .child(seq_status_cell(
            move || bar_item.with(|b| (b.status, b.failed)),
            None,
        ))
}

fn paint_wf_connectors(
    mut p: Painter,
    bars: &[present::WaterfallBar],
    row_i: usize,
    pad_x: f32,
    w: f32,
    max_ms: f32,
) -> Painter {
    let y_mid = SEQ_WF_ROW_H * 0.5;
    for (target_idx, target_bar) in bars.iter().enumerate() {
        for dep in &target_bar.deps {
            let from_idx = dep.from_index;
            if from_idx >= target_idx || row_i < from_idx || row_i > target_idx {
                continue;
            }
            let Some(parent) = bars.get(from_idx) else {
                continue;
            };
            let x_parent_end = wf_x(pad_x, w, parent.end_ms, max_ms);
            let x_target_start = wf_x(pad_x, w, target_bar.start_ms, max_ms);
            let elbow_x = x_parent_end.min(x_target_start - 2.0).max(pad_x);
            let conn_color = color(if dep.kind.is_hard() {
                accent_blue()
            } else {
                status_warn_fg()
            });
            let lw = if dep.kind.is_hard() { 1.5 } else { 1.1 };
            let svg = if row_i == from_idx {
                format!(
                    "M{x_parent_end:.1} {y_mid:.1} L{elbow_x:.1} {y_mid:.1} L{elbow_x:.1} {SEQ_WF_ROW_H:.1}"
                )
            } else if row_i < target_idx {
                format!("M{elbow_x:.1} 0 L{elbow_x:.1} {SEQ_WF_ROW_H:.1}")
            } else {
                let ax = (x_target_start - 4.2).max(pad_x);
                p = p
                    .line_width(lw)
                    .stroke_color(conn_color)
                    .stroke_svg(&format!(
                        "M{elbow_x:.1} 0 L{elbow_x:.1} {y_mid:.1} L{x_target_start:.1} {y_mid:.1}"
                    ));
                format!(
                    "M{ax:.1} {:.1} L{x_target_start:.1} {y_mid:.1} L{ax:.1} {:.1}",
                    y_mid - 2.6,
                    y_mid + 2.6
                )
            };
            p = p
                .line_width(if row_i == target_idx { 1.4 } else { lw })
                .stroke_color(conn_color)
                .stroke_svg(&svg);
        }
    }
    p
}

fn paint_wf_row_canvas(seq_builder: SeqBuilder, row_i: usize, track_w: Signal<f32>) -> Painter {
    let w = (track_w.get() - 24.0).max(48.0);
    let pad_x = 12.0_f32;
    seq_builder.diagram.with(|d| {
        let max_ms = wf_max_ms(d, 1.0) as f32;
        let mut p = Painter::new();
        for ratio in WF_RATIOS {
            let gx = pad_x + ratio * w;
            p = p
                .line_width(1.0)
                .stroke_color(color(border_subtle()))
                .stroke_svg(&format!("M{gx:.1} 0 L{gx:.1} {SEQ_WF_ROW_H:.1}"));
        }
        p = paint_wf_connectors(p, &d.bars, row_i, pad_x, w, max_ms);
        if let Some(bar) = d.bars.get(row_i) {
            let x1 = wf_x(pad_x, w, bar.start_ms, max_ms);
            let bw = (wf_x(pad_x, w, bar.end_ms, max_ms) - x1).max(5.0);
            let rect_svg = format!(
                "M{x1:.1} 7.0 H{:.1} V{:.1} H{x1:.1} Z",
                x1 + bw,
                SEQ_WF_ROW_H - 7.0
            );
            p = p
                .fill_color(color(seq_bar_color(bar.failed, bar.status)))
                .fill_svg(&rect_svg);
            if bar.on_critical_path {
                p = p
                    .line_width(1.5)
                    .stroke_color(color(status_warn_fg()))
                    .stroke_svg(&rect_svg);
            }
        }
        p
    })
}

fn wf_duration_tag(
    seq_builder: SeqBuilder,
    bar_item: Memo<present::WaterfallBar>,
    track_w: Signal<f32>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    seq_pill(
        0.5,
        bg_card(),
        seq_mono_xs(move || {
            let lang = ui_lang(langs);
            bar_item.with(|b| match b.deps.first() {
                Some(dep) => {
                    let tag = ui_pick(
                        dep.kind.is_hard(),
                        t(lang, "依赖", "dep"),
                        t(lang, "后继", "after"),
                    );
                    format!("{} · {tag}#{}", b.duration_label, dep.from_flow_id)
                }
                None => b.duration_label.clone(),
            })
        })
        .number_of_lines(1)
        .text_color(fg_secondary()),
    )
    .absolute()
    .top(px(5.0))
    .left(move || {
        let w = (track_w.get() - 24.0).max(48.0);
        let max_ms = seq_builder.diagram.with(|d| wf_max_ms(d, 1.0)) as f32;
        bar_item.with(|b| {
            let x1 = wf_x(12.0, w, b.start_ms, max_ms);
            let after = x1.max(wf_x(12.0, w, b.end_ms, max_ms)) + 6.0;
            ui_pick(
                after + 104.0 < w + 12.0,
                px(after),
                px((x1 + 4.0).min((w - 72.0).max(14.0)).max(14.0)),
            )
        })
    })
}

pub(crate) fn seq_waterfall_row(
    seq_builder: SeqBuilder,
    track_w: Signal<f32>,
    selected: Signal<Option<u64>>,
    compose: Compose,
    at: Position,
) -> impl IntoElement {
    let (viewport_w, langs) = (seq_builder.viewport_w, ui_langs());
    let bar_item = computed(move || {
        seq_builder
            .diagram
            .with(|d| d.bars.get(at.index()).cloned())
            .unwrap_or_default()
    });
    seq_interactive_row(
        button()
            .w_full()
            .h(px(SEQ_WF_ROW_H))
            .flex_row()
            .items_center(),
    )
    .on_press(move |_: &()| {
        jump_to_seq_flow(bar_item.with(|b| b.flow_id), selected, compose, seq_builder);
    })
    .bg(move || seq_row_stripe(at.index(), seq_builder.hover_bar.get() == Some(at.index())))
    .border_t(move || px_if(at.index() > 0, 1.0))
    .border_t_color(border_subtle())
    .on_mouse_move(move |_: &MouseEvent| {
        if seq_builder.hover_bar.get_untracked() != Some(at.index()) {
            seq_builder.hover_bar.set(Some(at.index()));
        }
    })
    .on_mouse_leave(move |_: &MouseEvent| {
        if seq_builder.hover_bar.get() == Some(at.index()) {
            seq_builder.hover_bar.set(None);
        }
    })
    .child(wf_left_column(bar_item, viewport_w))
    .child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .overflow_hidden()
            .child(
                canvas(move || paint_wf_row_canvas(seq_builder, at.index(), track_w)).size_full(),
            )
            .child(wf_duration_tag(seq_builder, bar_item, track_w, langs)),
    )
}
