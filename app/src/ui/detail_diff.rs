#[allow(unused_imports)]
use super::*;

fn diff_baseline_label(shown: Shown, selected: Signal<Option<u64>>) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || !shown.diff_baseline_label.with(String::is_empty),
        move || {
            ui_mono_xs(move || -> SharedString {
                let lang = ui_lang(langs);
                let base = shown.diff_baseline_label.get();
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

fn diff_ignore_ws_toggle(ignore_ws: Signal<bool>) -> impl IntoElement {
    let active = move || ignore_ws.get();
    let (on_bg, rest_bg, hov_on, act_on, fg_on) = chip_palette(true);
    toggle()
        .pressed(active)
        .h(px(ControlSize::Xs.height()))
        .px_2()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .rounded(px(RADIUS_MD))
        .border_1()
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
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || ui_pick(active(), fg_on, fg_secondary())),
        )
}

fn diff_card_controls(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    ignore_ws: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || !card_folded(folded, FOLD_DIFF),
        move || {
            let c = controls.clone();
            ui_row()
                .flex_wrap()
                .gap_1p5()
                .child(
                    detail_filter_group(
                        shown.diff_scope,
                        &[
                            (0, "全部", "All"),
                            (1, "仅正文", "Bodies"),
                            (2, "仅头部", "Headers"),
                        ],
                    )
                    .accessibility_label(tr_opt("对比范围", "Diff scope")),
                )
                .child(diff_ignore_ws_toggle(ignore_ws))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .accessibility_label(tr_opt("清除基准", "Clear baseline"))
                        .on_press(move || {
                            c.session_tabs
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clear_baseline();
                            baseline.set(None);
                            set_status(&c, StatusMsg::BaselineCleared);
                            publish_detail_for_controls(
                                &shown,
                                &c,
                                selected.get_untracked(),
                                ui_lang(langs),
                                None,
                            );
                        })
                        .child(
                            control_text(tr("清除基准", "Clear baseline"))
                                .text_color(fg_secondary()),
                        ),
                )
        },
    )
}

pub(crate) fn diff_card(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
) -> impl IntoElement {
    let ignore_ws = signal(false);
    let header = detail_card_header_bar(folded, FOLD_DIFF)
        .flex_wrap()
        .child(
            card_fold_button(folded, FOLD_DIFF, tr_opt("对比", "Diff"), move || {
                toggle_card(folded, FOLD_DIFF)
            })
            .flex_1()
            .min_w(px(120.0))
            .child(section_title(tr("对比", "Diff")))
            .child(diff_baseline_label(shown, selected)),
        )
        .child(diff_card_controls(
            shown, controls, selected, baseline, folded, ignore_ws,
        ));
    detail_card_box().child(header).child(when(
        move || !card_folded(folded, FOLD_DIFF),
        move || {
            when(move || shown.diff_loading.get(), detail_loading_box).otherwise(move || {
                view()
                    .bg(bg_code())
                    .h(px(320.0))
                    .flex_col()
                    .overflow_hidden()
                    .child(diff_legend())
                    .child(
                        guard_culled_pointer_events(view())
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_hidden()
                            .child(
                                diff_view()
                                    .old_value(move || SharedString::from(shown.diff_old.get()))
                                    .new_value(move || SharedString::from(shown.diff_new.get()))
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

pub(crate) fn diff_legend() -> impl IntoElement {
    ui_row()
        .flex_shrink_0()
        .gap_3()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(diff_key(baseline_mark(), tr("基准", "Baseline")))
        .child(diff_key(diff_current_mark(), tr("当前", "Current")))
}

pub(crate) fn diff_key(
    color: AdaptiveColor,
    label: impl Fn() -> String + 'static,
) -> impl IntoElement {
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
