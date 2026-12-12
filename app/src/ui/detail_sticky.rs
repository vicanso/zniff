//! Sticky frosted inspector bar pinned at the top of `detail_pane` when viewing a flow.

#[allow(unused_imports)]
use super::*;

/// Context signal shared between `detail_pane`'s sticky bar and `ready_detail`'s top spacer.
#[derive(Clone, Copy)]
pub(crate) struct DetailStickyHeight(pub(crate) Signal<f32>);

/// Props for [`detail_sticky_bar`].
#[derive(Clone)]
pub(crate) struct DetailStickyProps {
    pub(crate) shown: Shown,
    pub(crate) controls: Arc<Controls>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) paused: Signal<Option<(u64, BreakSide)>>,
    pub(crate) compose: Compose,
    pub(crate) filter: Signal<String>,
    pub(crate) baseline: Signal<Option<u64>>,
    pub(crate) profiles: ProfileSignals,
    pub(crate) sticky_h: Signal<f32>,
}

fn sticky_actions_row(props: &DetailStickyProps) -> impl IntoElement {
    let c = &props.controls;
    ui_row()
        .flex_shrink_0()
        .flex_wrap()
        .gap_2()
        .child(diagram_resume_btn(
            props.shown,
            c.clone(),
            props.selected,
            props.compose,
        ))
        .child(summary_primary_actions(
            props.shown,
            c.clone(),
            props.selected,
        ))
        .child(inline_mock_trigger_button(
            props.shown,
            c.clone(),
            props.selected,
            props.compose,
        ))
        .child(detail_actions(
            props.shown,
            c.clone(),
            props.selected,
            props.paused,
            props.compose,
            props.filter,
            props.profiles,
            props.baseline,
        ))
}

fn sticky_url_preview(url: Signal<String>, color_fg: AdaptiveColor) -> Text {
    apply_type_role(
        mono(move || SharedString::from(url.get()))
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Middle),
        TypeRole::Mono,
    )
    .text_color(color_fg)
}

/// Pinned frosted bar rendering flow status badges, URL preview, and primary inspector actions
/// while scrollable cards glide beneath it. Collapses to a single compact line in `TopBottom`.
pub(crate) fn detail_sticky_bar(props: DetailStickyProps) -> impl IntoElement {
    let is_compact = move || props.profiles.layout_mode.get() == config::LayoutMode::TopBottom;
    let sticky_h = props.sticky_h;
    let p_compact = props.clone();
    let p_split = props;

    let body = when(is_compact, move || {
        ui_row()
            .w_full()
            .gap_2()
            .px_3p5()
            .py_1p5()
            .child(summary_left_badges(
                p_compact.shown,
                p_compact.controls.clone(),
                p_compact.profiles,
            ))
            .child(sticky_url_preview(p_compact.shown.url, fg_secondary()).flex_1())
            .child(sticky_actions_row(&p_compact))
    })
    .otherwise(move || {
        let url = p_split.shown.url;
        ui_col()
            .w_full()
            .gap_1()
            .px_3p5()
            .py_2()
            .child(
                ui_row()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .child(summary_left_badges(
                        p_split.shown,
                        p_split.controls.clone(),
                        p_split.profiles,
                    ))
                    .child(view().flex_1())
                    .child(sticky_actions_row(&p_split)),
            )
            .child(when(
                move || !url.with(String::is_empty),
                move || sticky_url_preview(url, fg_muted()).w_full(),
            ))
    });

    apply_floating_surface(
        view()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .z_index(20)
            .border_b_1()
            .on_layout(move |b: &Bounds<Points>| {
                let h = b.size.height.0;
                if h > 0.0 && (h - sticky_h.get_untracked()).abs() > 0.5 {
                    sticky_h.set(h);
                }
            })
            .child(body),
        MaterialTier::StickyBar,
        false,
    )
}
