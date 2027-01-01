use crate::prelude::*;

#[derive(Clone, Copy)]
pub struct DiffCardSignals {
    pub old_value: Signal<String>,
    pub new_value: Signal<String>,
    pub loading: Signal<bool>,
    pub scope: Signal<u8>,
    pub baseline_label: Signal<String>,
    pub current_id: Signal<Option<u64>>,
    pub folded: Signal<u8>,
}

fn diff_baseline_label(
    baseline_label: Signal<String>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || !baseline_label.with(String::is_empty),
        move || {
            ui_mono_xs(move || -> SharedString {
                let lang = ui_lang(langs);
                let base = baseline_label.get();
                let prefix = t(lang, "基准", "Baseline");
                match selected.get() {
                    Some(id) => {
                        format!("{prefix} {base} · {} #{id}", t(lang, "当前", "Current")).into()
                    }
                    None => format!("{prefix} {base}").into(),
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .text_overflow(EllipsizeMode::Tail)
            .text_color(fg_muted())
        },
    )
}

pub fn diff_ignore_ws_toggle(ignore_ws: Signal<bool>) -> impl IntoElement {
    let active = move || ignore_ws.get();
    let (on_bg, rest_bg, hov_on, act_on, fg_on) = chip_palette(true);
    toggle()
        .pressed(active)
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
        .px_2()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_MD))
        .style_with(|s| {
            if current_density().is_touch() {
                s.rounded_full().border(px(0.0)).px_3()
            } else {
                s.border_1()
            }
        })
        .border_color(move || ui_pick(active(), accent_blue_border(), border_control()))
        .bg(move || ui_pick(active(), on_bg, rest_bg))
        .hover(move |s| s.bg(move || ui_pick(active(), hov_on, bg_control_hover())))
        .active(move |s| s.bg(move || ui_pick(active(), act_on, bg_control_active())))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt("忽略空白", "Ignore whitespace"))
        .on_change(move |next: &bool| ignore_ws.set(*next))
        .child(
            ui_xs(tr("忽略空白", "Ignore whitespace"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(active(), fg_on, fg_secondary())),
        )
}

fn diff_card_controls(
    diff: DiffCardSignals,
    ignore_ws: Signal<bool>,
    on_clear_baseline: impl Fn() + Clone + 'static,
    on_scope_change: impl Fn(u8) + Clone + 'static,
) -> impl IntoElement {
    when(
        move || !card_folded(diff.folded, FOLD_DIFF),
        move || {
            let clear_cb = on_clear_baseline.clone();
            let scope_cb = on_scope_change.clone();
            ui_row()
                .flex_wrap()
                .gap_1p5()
                .child(
                    detail_filter_group_on(
                        diff.scope,
                        &[
                            (0, "全部", "All"),
                            (1, "仅正文", "Bodies"),
                            (2, "仅头部", "Headers"),
                            (3, "JSON 路径", "JSON Paths"),
                        ],
                        scope_cb,
                    )
                    .accessibility_label(tr_opt("对比范围", "Diff scope")),
                )
                .child(diff_ignore_ws_toggle(ignore_ws))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .accessibility_label(tr_opt("清除基准", "Clear baseline"))
                        .on_press(clear_cb)
                        .child(
                            control_text(tr("清除基准", "Clear baseline"))
                                .text_color(fg_secondary()),
                        ),
                )
        },
    )
}

pub fn diff_card_view(
    diff: DiffCardSignals,
    on_clear_baseline: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    diff_card_view_with_scope(diff, on_clear_baseline, |_| {})
}

pub fn diff_card_view_with_scope(
    diff: DiffCardSignals,
    on_clear_baseline: impl Fn() + Clone + 'static,
    on_scope_change: impl Fn(u8) + Clone + 'static,
) -> impl IntoElement {
    let ignore_ws = signal(false);
    let stats = computed(move || {
        let old = diff.old_value.get();
        let new = diff.new_value.get();
        if old.is_empty() && new.is_empty() {
            return nsh_base::DiffStats::default();
        }
        let mut opts = nsh_base::DiffStatsOptions::default();
        opts.ignore_whitespace = ignore_ws.get();
        nsh_base::DiffView::stats(old, new, Some(opts))
    });
    let header = detail_card_header_bar(diff.folded, FOLD_DIFF)
        .flex_wrap()
        .child(
            card_fold_button(
                diff.folded,
                FOLD_DIFF,
                tr_opt("对比", "Diff"),
                move || toggle_card(diff.folded, FOLD_DIFF),
            )
            .flex_1()
            .min_w(px(120.0))
            .child(section_title(tr("对比", "Diff")))
            .child(diff_baseline_label(diff.baseline_label, diff.current_id)),
        )
        .child(diff_card_controls(
            diff,
            ignore_ws,
            on_clear_baseline,
            on_scope_change,
        ));
    detail_card_box().child(header).child(when(
        move || !card_folded(diff.folded, FOLD_DIFF),
        move || {
            when(move || diff.loading.get(), detail_loading_box).otherwise(move || {
                view()
                    .bg(bg_code())
                    .h(px(320.0))
                    .flex_col()
                    .overflow_hidden()
                    .child(diff_legend_with_stats(stats))
                    .child(
                        guard_culled_pointer_events(view())
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_hidden()
                            .child(
                                diff_view()
                                    .old_value(move || SharedString::from(diff.old_value.get()))
                                    .new_value(move || SharedString::from(diff.new_value.get()))
                                    .ignore_whitespace(move || ignore_ws.get())
                                    .layout(DiffLayout::Unified)
                                    .language("plaintext")
                                    .soft_wrap(true)
                                    .select_line_on_press(true)
                                    .font_size(move || scaled_px(12.0))
                                    .line_height(move || scaled_px(18.0))
                                    .size_full(),
                            ),
                    )
            })
        },
    ))
}

/// Diff header strip pairing the baseline/current legend with live line counts from `DiffView::stats`.
pub fn diff_legend_with_stats(stats: Memo<nsh_base::DiffStats>) -> impl IntoElement {
    ui_row_between()
        .flex_shrink_0()
        .gap_3()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(
            ui_row()
                .gap_3()
                .child(diff_key(baseline_mark(), tr("基准", "Baseline")))
                .child(diff_key(diff_current_mark(), tr("当前", "Current"))),
        )
        .child(when(
            move || {
                let s = stats.get();
                s.added > 0 || s.deleted > 0
            },
            move || {
                ui_row()
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        ui_mono_xs(move || SharedString::from(format!("+{}", stats.get().added)))
                            .tabular_nums()
                            .text_color(status_ok_fg()),
                    )
                    .child(
                        ui_mono_xs(move || SharedString::from(format!("-{}", stats.get().deleted)))
                            .tabular_nums()
                            .text_color(status_err_fg()),
                    )
            },
        ))
}

pub fn diff_key(color: AdaptiveColor, label: impl Fn() -> String + 'static) -> impl IntoElement {
    ui_row()
        .gap_1()
        .child(
            view()
                .w(px(2.0))
                .h(px(12.0))
                .rounded(px(1.0))
                .flex_shrink_0()
                .bg(color),
        )
        .child(ui_muted_xs(label).number_of_lines(1))
}
