#[allow(unused_imports)]
use super::*;

pub(super) fn seq_bar_color(failed: bool, status: Option<u16>) -> AdaptiveColor {
    if failed || status.is_some_and(|c| c >= 400) {
        status_err_fg()
    } else if status.is_some_and(|c| (300..400).contains(&c)) {
        status_warn_fg()
    } else if status.is_some() {
        status_ok_fg()
    } else {
        accent_blue()
    }
}

pub(super) fn format_host_target(host: &str, path: &str) -> String {
    if host.is_empty() {
        path.to_string()
    } else if path.starts_with('/') || path.starts_with(':') {
        format!("{host}{path}")
    } else {
        format!("{host}/{path}")
    }
}

pub(super) fn wf_max_ms(d: &present::SequenceDiagramData, floor: f64) -> f64 {
    d.bars.iter().map(|b| b.end_ms).fold(floor, f64::max)
}

pub(super) fn seq_row(gap: f32) -> View {
    ui_row().gap(px(gap))
}

pub(super) fn seq_pill(
    pad_y: f32,
    bg: impl IntoReactive<AdaptiveColor>,
    child: impl IntoElement,
) -> View {
    view()
        .px_1p5()
        .py(px(pad_y))
        .rounded(px(RADIUS_SM))
        .bg(bg)
        .child(child)
}

pub(super) fn seq_mono_ellip(
    val: impl IntoReactive<SharedString>,
    mode: EllipsizeMode,
    size: f32,
) -> Text {
    mono(val)
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(mode)
        .text_size(px(size))
}

pub(super) fn seq_mono_xs(val: impl IntoReactive<SharedString>) -> Text {
    ui_mono_xs(val).tabular_nums()
}

pub(super) fn seq_interactive_row<E: Styled + ComponentBuilder>(el: E) -> E {
    el.hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
}

pub(super) fn px_if(cond: bool, val: f32) -> Points {
    px(ui_pick(cond, val, 0.0))
}

pub(super) fn seq_text_ellip(val: impl IntoReactive<SharedString>) -> Text {
    ui_xs(val)
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
}

pub(super) fn seq_row_stripe(idx: usize, hovered: bool) -> AdaptiveColor {
    ui_pick(
        hovered,
        bg_control_hover(),
        ui_pick(idx % 2 == 1, bg_code(), bg_card()),
    )
}

pub(super) fn seq_diagram_shell<E: IntoElement + 'static>(
    frame: View,
    is_empty: impl Fn() -> bool + Copy + 'static,
    body: impl Fn() -> E + 'static,
) -> View {
    frame
        .child(when(is_empty, seq_empty_placeholder))
        .child(when(move || !is_empty(), body))
}

pub(super) fn seq_preview_frame(seq_builder: SeqBuilder) -> View {
    view()
        .w_full()
        .h(move || {
            px(seq_preview_height(
                window().height.0,
                seq_builder.items.with(Vec::len),
            ))
        })
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .overflow_hidden()
}

pub(super) fn bind_viewport_width(v: View, viewport_w: Signal<f32>) -> View {
    v.on_layout(move |bounds: &Bounds<Points>| {
        let w = bounds.size.width.0;
        if (w - viewport_w.get_untracked()).abs() > 1.0 {
            viewport_w.set(w);
        }
    })
}

pub(super) fn seq_empty_placeholder() -> impl IntoElement {
    view().size_full().items_center().justify_center().child(
        text(tr("请勾选至少一条流量", "Select at least one flow"))
            .text_size(px(TEXT_SM))
            .text_color(fg_muted()),
    )
}

pub(super) fn seq_subview_header(h: f32, left: impl IntoElement, right: impl IntoElement) -> View {
    ui_row_between()
        .h(px(h))
        .px_3()
        .flex_shrink_0()
        .border_b_1()
        .border_b_color(border_subtle())
        .bg(bg_card())
        .child(left)
        .child(right)
}

pub(super) fn seq_flow_id_label(id: impl Fn() -> String + 'static, min_w: Option<f32>) -> Text {
    let t = seq_mono_xs(id).flex_shrink_0().text_color(fg_muted());
    match min_w {
        Some(w) => t.min_w(px(w)),
        None => t,
    }
}

pub(super) fn seq_method_badge(
    method: impl Fn() -> String + Copy + 'static,
    min_w: Option<f32>,
) -> View {
    let v = view()
        .px(px(if min_w.is_some() { 5.0 } else { 4.5 }))
        .py(px(1.0))
        .rounded(px(RADIUS_SM))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(move || method_bg(&method()))
        .child(
            mono(method)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(move || method_fg(&method())),
        );
    match min_w {
        Some(w) => v.min_w(px(w)),
        None => v,
    }
}

pub(super) fn seq_status_cell(
    state: impl Fn() -> (Option<u16>, bool) + Copy + 'static,
    min_w: Option<f32>,
) -> Text {
    let t = seq_mono_xs(move || {
        let (s, f) = state();
        list_status(s, f)
    })
    .flex_shrink_0()
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(move || {
        let (s, f) = state();
        http_status_fg(s, f)
    });
    match min_w {
        Some(w) => t.min_w(px(w)).text_right(),
        None => t,
    }
}

pub(super) fn seq_comment_chip(
    comment: impl Fn() -> String + 'static,
    max_w: f32,
    pad_y: f32,
) -> View {
    seq_pill(
        pad_y,
        accent_blue_soft(),
        text(comment)
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(accent_blue_text()),
    )
    .max_w(px(max_w))
    .flex_shrink_0()
}

fn seg_pill_colors(active: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if active {
        (bg_card(), bg_card(), border_control())
    } else {
        (bg_control(), bg_control_hover(), bg_control())
    }
}

pub(super) fn style_seg_pill<E: Styled + ComponentBuilder>(
    el: E,
    active: impl Fn() -> bool + Copy + 'static,
    h: f32,
) -> E {
    el.h(px(h))
        .rounded(px(RADIUS_SM))
        .bg(move || seg_pill_colors(active()).0)
        .hover(move |s| s.bg(move || seg_pill_colors(active()).1))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .border_1()
        .border_color(move || seg_pill_colors(active()).2)
        .flex_row()
        .items_center()
}

pub(crate) fn refresh_seq_diagram(controls: &Controls, seq_builder: SeqBuilder) -> String {
    let (include_res, include_query) = (
        seq_builder.include_response.get(),
        seq_builder.include_query.get(),
    );
    let data = with_active_session(controls, |session| {
        seq_builder.items.update(|items| {
            for item in items.iter_mut() {
                if let Some(f) = session.get(item.id) {
                    item.method = f.method.clone();
                    item.host = present::resolve_flow_host(f);
                    item.path = present::resolve_flow_target(f, true);
                    item.status = f.status;
                    item.failed = f.error.is_some() && f.status.is_none();
                    item.elapsed = present::format_elapsed(f.started, f.finished_at);
                    item.comment = f.comment.clone();
                }
            }
        });
        let mut checked_ids: Vec<u64> = seq_builder
            .items
            .with(|items| items.iter().filter(|i| i.checked).map(|i| i.id).collect());
        checked_ids.sort_unstable();
        let preview_ids = &checked_ids[checked_ids.len().saturating_sub(SEQ_PREVIEW_CAP)..];
        let hydrated: Vec<crate::session::Flow> = preview_ids
            .iter()
            .filter_map(|id| session.hydrated(*id))
            .collect();
        let flow_refs: Vec<&crate::session::Flow> = hydrated.iter().collect();
        let mut data = present::build_sequence_diagram_data(&flow_refs, include_res, include_query);
        if checked_ids.len() > preview_ids.len() {
            let all: Vec<&crate::session::Flow> = checked_ids
                .iter()
                .filter_map(|id| session.get(*id))
                .collect();
            data.mermaid = present::build_sequence_mermaid(&all, include_res, include_query);
        }
        data
    });
    let mermaid = data.mermaid.clone();
    seq_builder.diagram.set(data);
    seq_builder.output.set(mermaid.clone());
    crate::session::trim_memory();
    mermaid
}

pub(crate) fn seq_candidate_target(item: &SeqCandidate, include_query: bool) -> String {
    let path = if include_query {
        item.path.as_str()
    } else {
        item.path.split(['?', '#']).next().unwrap_or(&item.path)
    };
    format_host_target(&item.host, if path.is_empty() { "/" } else { path })
}

pub(crate) fn seq_action_button(
    label: impl IntoReactive<SharedString>,
    enabled: impl Fn() -> bool + 'static + Clone,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let (enabled_off, enabled_text) = (enabled.clone(), enabled);
    ui_button(ButtonVariant::Outline, ControlSize::Sm)
        .h(px(CONTROL_H))
        .bg(bg_control())
        .disabled(move || !enabled_off())
        .on_press(on_press)
        .child(
            control_text(label)
                .text_color(move || ui_pick(enabled_text(), fg_secondary(), fg_muted())),
        )
}

fn opt_toggle_colors(on: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    if on {
        (
            accent_blue_border(),
            accent_blue_soft(),
            accent_blue(),
            accent_blue_text(),
        )
    } else {
        (border_control(), bg_control(), fg_muted(), fg_secondary())
    }
}

pub(crate) fn seq_option_toggle(
    on: Signal<bool>,
    zh: &'static str,
    en: &'static str,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    ui_toggle_button(ControlSize::Sm, move || on.get())
        .h(px(CONTROL_H))
        .gap_1p5()
        .border_color(move || opt_toggle_colors(on.get()).0)
        .bg(move || opt_toggle_colors(on.get()).1)
        .accessibility_label(tr_opt(zh, en))
        .on_press(move || {
            on.set(!on.get());
            on_toggle();
        })
        .child(ui_status_dot(move || opt_toggle_colors(on.get()).2))
        .child(control_text(tr(zh, en)).text_color(move || opt_toggle_colors(on.get()).3))
}

pub(crate) fn jump_to_seq_flow(
    flow_id: u64,
    selected: Signal<Option<u64>>,
    compose: Compose,
    seq_builder: SeqBuilder,
) {
    if flow_id == 0 {
        return;
    }
    let checked_ids: Vec<u64> = seq_builder
        .items
        .with_untracked(|items| items.iter().filter(|i| i.checked).map(|i| i.id).collect());
    if !checked_ids.is_empty() {
        seq_builder.resume_ids.set(checked_ids);
        seq_builder
            .resume_view_mode
            .set(seq_builder.view_mode.get_untracked());
    }
    reset_compose(compose);
    close_sequence_diagram(seq_builder);
    selected.set(Some(flow_id));
}

pub(crate) fn select_seq_mermaid_text<'a>(
    view_mode: u8,
    source_flowchart: bool,
    sequence_mermaid: &'a str,
    flowchart_mermaid: &'a str,
) -> &'a str {
    let want_flowchart = view_mode == 2 || (view_mode == 3 && source_flowchart);
    if want_flowchart && !flowchart_mermaid.is_empty() {
        flowchart_mermaid
    } else {
        sequence_mermaid
    }
}

pub(crate) fn active_seq_mermaid(seq_builder: SeqBuilder) -> String {
    let (mode, flow, text) = (
        seq_builder.view_mode.get(),
        seq_builder.source_flowchart.get(),
        seq_builder.output.get(),
    );
    seq_builder
        .diagram
        .with(|d| select_seq_mermaid_text(mode, flow, &text, &d.flowchart_mermaid).to_string())
}

pub(crate) fn seq_mode_tab(
    mode: Signal<u8>,
    source_flowchart: Signal<bool>,
    target: u8,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    let is_active = move || mode.get() == target;
    style_seg_pill(tab().selected(is_active).px_2p5(), is_active, 24.0)
        .on_press(move |_: &()| {
            if target == 2 {
                source_flowchart.set(true);
            } else if target == 0 || target == 1 {
                source_flowchart.set(false);
            }
            mode.set(target);
        })
        .child(
            text(tr(zh, en))
                .number_of_lines(1)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || ui_pick(is_active(), fg_primary(), fg_muted())),
        )
}

pub(crate) fn swimlane_pill_width(host: &str) -> f32 {
    ((host.chars().count() + 4) as f32 * 7.2 + 28.0).clamp(136.0, 280.0)
}

pub(crate) fn swimlane_layout(
    diagram: &present::SequenceDiagramData,
    viewport_w: f32,
) -> (Vec<f32>, f32) {
    let hosts_len = diagram.hosts.len();
    let x0 = 58.0_f32;
    if hosts_len == 0 {
        let w = viewport_w.max(520.0);
        return (vec![x0, (w - 80.0).max(280.0)], w);
    }
    let mut xs = Vec::with_capacity(hosts_len + 1);
    xs.push(x0);
    let mut prev_half = 46.0_f32;
    for (i, host) in diagram.hosts.iter().enumerate() {
        let half = swimlane_pill_width(host) * 0.5;
        let min_gap = (prev_half + half + 32.0).max(180.0);
        let max_step_span = diagram
            .steps
            .iter()
            .filter(|s| s.host_idx == i)
            .map(|s| {
                let note_w = if s.note.is_empty() {
                    0.0
                } else {
                    (s.note.chars().count().min(24) as f32 * 6.8 + 22.0).min(150.0)
                };
                (74.0 + s.label.chars().count() as f32 * 7.0 + note_w).clamp(240.0, 760.0)
            })
            .fold(240.0_f32, f32::max);
        xs.push((xs.last().copied().unwrap_or(x0) + min_gap).max(x0 + max_step_span));
        prev_half = half;
    }
    let content_w = xs.last().copied().unwrap_or(x0) + (prev_half + 28.0).max(96.0);
    let total_w = content_w.max(viewport_w.max(520.0));
    if total_w > content_w {
        let per_lane = (total_w - content_w).min(240.0 * hosts_len as f32) / hosts_len as f32;
        for (idx, x) in xs.iter_mut().enumerate().skip(1) {
            *x += per_lane * idx as f32;
        }
    }
    (xs, total_w)
}

pub(crate) fn seq_candidate_max_rows(window_h: f32) -> usize {
    let win_h = if window_h > 0.0 { window_h } else { 760.0 };
    if win_h < 620.0 {
        3
    } else if win_h < 740.0 {
        5
    } else {
        7
    }
}

pub(crate) fn seq_preview_height(window_h: f32, candidate_count: usize) -> f32 {
    let win_h = if window_h > 0.0 { window_h } else { 760.0 };
    let candidate_h = candidate_count.clamp(1, seq_candidate_max_rows(win_h)) as f32 * 32.0;
    (win_h - (276.0 + candidate_h)).clamp(180.0, 960.0)
}

pub(crate) const SEQ_SWIMLANE_STEP_H: f32 = 42.0;

fn step_tone_color(s: &present::SequenceStep, req: AdaptiveColor) -> AdaptiveColor {
    if s.is_error {
        status_err_fg()
    } else if s.is_request {
        req
    } else {
        status_ok_fg()
    }
}

fn dashed_arrow_svg(x_from: f32, x_to: f32, y: f32) -> String {
    use std::fmt::Write;
    let dir = if x_to >= x_from { 1.0_f32 } else { -1.0_f32 };
    let span = (x_to - x_from).abs();
    let (mut cur, mut segs) = (0.0_f32, String::new());
    while cur < span {
        let next = (cur + 6.0).min(span);
        let _ = write!(
            segs,
            "M{:.1} {y:.1} L{:.1} {y:.1} ",
            x_from + dir * cur,
            x_from + dir * next
        );
        cur += 10.0;
    }
    segs
}

fn swimlane_lane_pill(accent: bool) -> View {
    let (bc, bg) = ui_pick(
        accent,
        (accent_blue_border(), accent_blue_soft()),
        (border_control(), bg_control()),
    );
    seq_row(4.0)
        .justify_center()
        .absolute()
        .top(px(8.0))
        .h(px(26.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(bc)
        .bg(bg)
}

fn swimlane_header_bar(seq_builder: SeqBuilder, layout: Memo<(Vec<f32>, f32)>) -> impl IntoElement {
    let client_pill = swimlane_lane_pill(true)
        .left(move || {
            px((layout.with(|(xs, _)| xs.first().copied().unwrap_or(58.0)) - 38.0).max(8.0))
        })
        .w(px(76.0))
        .child(
            mono(tr("客户端", "Client"))
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::BOLD)
                .text_color(accent_blue_text()),
        );
    view()
        .w_full()
        .h(px(42.0))
        .flex_shrink_0()
        .relative()
        .border_b_1()
        .border_b_color(border_subtle())
        .bg(bg_card())
        .child(client_pill)
        .child(each(
            move || {
                seq_builder
                    .diagram
                    .with(|d| d.hosts.iter().cloned().enumerate().collect::<Vec<_>>())
            },
            |(idx, _)| *idx,
            move |pair, _| {
                swimlane_lane_pill(false)
                    .left(move || {
                        let (idx, host) = pair.with(Clone::clone);
                        let x = layout.with(|(xs, _)| xs.get(idx + 1).copied().unwrap_or(300.0));
                        px((x - swimlane_pill_width(&host) * 0.5).max(8.0))
                    })
                    .w(move || pair.with(|(_, host)| px(swimlane_pill_width(host))))
                    .px_2p5()
                    .overflow_hidden()
                    .child(
                        seq_mono_xs(move || format!("H{}", pair.with(|(i, _)| i + 1)))
                            .flex_shrink_0()
                            .font_weight(FontWeight::BOLD)
                            .text_color(accent_blue_text()),
                    )
                    .child(
                        seq_mono_ellip(
                            move || pair.with(|(_, host)| host.clone()),
                            EllipsizeMode::Middle,
                            TEXT_XS,
                        )
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                    )
            },
        ))
}

pub(crate) fn seq_swimlane_view(
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    let layout = seq_builder.layout;
    bind_viewport_width(seq_preview_frame(seq_builder), seq_builder.viewport_w)
        .child(when(
            move || seq_builder.diagram.with(|d| d.steps.is_empty()),
            seq_empty_placeholder,
        ))
        .child(when(
            move || seq_builder.diagram.with(|d| !d.steps.is_empty()),
            move || {
                scroll().horizontal().size_full().child(
                    uncull_nested_scroll(view())
                        .h_full()
                        .w(move || layout.with(|(_, total_w)| px(*total_w)))
                        .child(swimlane_header_bar(seq_builder, layout))
                        .child(
                            virtual_list(
                                move || seq_builder.diagram.with(|d| d.steps.len()),
                                move |at| {
                                    seq_swimlane_row(seq_builder, layout, selected, compose, at)
                                },
                            )
                            .keys(move || {
                                seq_builder.diagram.with(|d| {
                                    d.steps
                                        .iter()
                                        .map(|s| (s.step_no, s.flow_id, s.is_request))
                                        .collect::<Vec<_>>()
                                })
                            })
                            .estimated_item_size(px(SEQ_SWIMLANE_STEP_H))
                            .flex_1()
                            .w_full(),
                        ),
                )
            },
        ))
}

fn paint_swimlane_canvas(
    step: Memo<present::SequenceStep>,
    layout: Memo<(Vec<f32>, f32)>,
) -> Painter {
    step.with(|s| {
        layout.with(|(xs, _)| {
            let mut p = Painter::new();
            for (k, &x) in xs.iter().enumerate() {
                let line = format!("M{x:.1} 0 L{x:.1} {SEQ_SWIMLANE_STEP_H:.1}");
                p = p
                    .line_width(1.0)
                    .stroke_color(color(border_control()))
                    .stroke_svg(&line);
                if k == 0 || s.active_hosts.get(k - 1).copied().unwrap_or(false) {
                    p = p
                        .line_width(3.6)
                        .stroke_color(color(accent_blue()))
                        .stroke_svg(&line);
                }
            }
            let x_client = xs.first().copied().unwrap_or(58.0);
            let x_host = xs.get(s.host_idx + 1).copied().unwrap_or(x_client + 280.0);
            let (x_from, x_to) = if s.is_request {
                (x_client + 3.0, x_host - 3.0)
            } else {
                (x_host - 3.0, x_client + 3.0)
            };
            let (y_arrow, stroke) = (29.0_f32, color(step_tone_color(s, accent_blue())));
            if s.is_request {
                p = p.line_width(1.6).stroke_color(stroke).stroke_svg(&format!(
                    "M{x_from:.1} {y_arrow:.1} L{x_to:.1} {y_arrow:.1}"
                ));
            } else {
                let segs = dashed_arrow_svg(x_from, x_to, y_arrow);
                if !segs.is_empty() {
                    p = p.line_width(1.5).stroke_color(stroke).stroke_svg(&segs);
                }
            }
            let ax = x_to - if x_to >= x_from { 6.0 } else { -6.0 };
            p.line_width(1.6).stroke_color(stroke).stroke_svg(&format!(
                "M{ax:.1} {:.1} L{x_to:.1} {y_arrow:.1} L{ax:.1} {:.1}",
                y_arrow - 3.4,
                y_arrow + 3.4
            ))
        })
    })
}

fn swimlane_step_overlay(
    step: Memo<present::SequenceStep>,
    layout: Memo<(Vec<f32>, f32)>,
) -> impl IntoElement {
    seq_row(4.0)
        .absolute()
        .left(move || px(layout.with(|(xs, _)| xs.first().copied().unwrap_or(58.0)) + 8.0))
        .top(px(5.0))
        .max_w(move || {
            let host_idx = step.with(|s| s.host_idx);
            layout.with(|(xs, _)| {
                let x0 = xs.first().copied().unwrap_or(58.0);
                let x_host = xs.get(host_idx + 1).copied().unwrap_or(x0 + 280.0);
                px((x_host - x0 - 16.0).max(160.0))
            })
        })
        .overflow_hidden()
        .child(ui_badge(
            move || SharedString::from(step.with(|s| s.step_no.to_string())),
            BadgeTone::Neutral,
        ))
        .child(
            seq_pill(
                0.5,
                bg_card(),
                seq_mono_ellip(
                    move || step.with(|s| s.label.clone()),
                    EllipsizeMode::Middle,
                    TEXT_XS,
                )
                .max_w(move || {
                    step.with(|s| {
                        layout.with(|(xs, _)| {
                            let x0 = xs.first().copied().unwrap_or(58.0);
                            let x_host = xs.get(s.host_idx + 1).copied().unwrap_or(x0 + 280.0);
                            let reserve = if s.note.is_empty() { 56.0 } else { 180.0 };
                            px((x_host - x0 - reserve).max(120.0))
                        })
                    })
                })
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || step.with(|s| step_tone_color(s, fg_primary()))),
            )
            .min_w(px(0.0))
            .overflow_hidden(),
        )
        .child(when(
            move || step.with(|s| !s.note.is_empty()),
            move || seq_comment_chip(move || step.with(|s| format!("# {}", s.note)), 140.0, 0.5),
        ))
}

pub(crate) fn seq_swimlane_row(
    seq_builder: SeqBuilder,
    layout: Memo<(Vec<f32>, f32)>,
    selected: Signal<Option<u64>>,
    compose: Compose,
    at: Position,
) -> impl IntoElement {
    let step = computed(move || {
        seq_builder
            .diagram
            .with(|d| d.steps.get(at.index()).cloned())
            .unwrap_or_default()
    });
    seq_interactive_row(
        button()
            .w(move || layout.with(|(_, total_w)| px(*total_w)))
            .h(px(SEQ_SWIMLANE_STEP_H))
            .relative(),
    )
    .on_press(move |_: &()| {
        jump_to_seq_flow(step.with(|s| s.flow_id), selected, compose, seq_builder);
    })
    .child(canvas(move || paint_swimlane_canvas(step, layout)).size_full())
    .child(swimlane_step_overlay(step, layout))
}
