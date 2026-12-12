//! Resizable workspace splitters separating sidebar, flow list, and detail panes,
//! with instant active feedback, double-click spring-reset, and threshold collapse hooks.

#[allow(unused_imports)]
use super::*;

const DOUBLE_CLICK_MS: u64 = 320;
const DOUBLE_CLICK_SLOP_PX: f32 = 2.0;

pub(crate) fn pane_splitter(
    width: Signal<f32>,
    height: Signal<f32>,
    layout_mode: Signal<config::LayoutMode>,
    sidebar_width: Signal<f32>,
    sidebar_collapsed: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (row_controls, col_controls) = (controls.clone(), controls);
    when(
        move || layout_mode.get() == config::LayoutMode::TopBottom,
        move || row_splitter(height, row_controls.clone()),
    )
    .otherwise(move || {
        column_splitter(
            width,
            layout_mode,
            sidebar_width,
            sidebar_collapsed,
            col_controls.clone(),
        )
    })
}

pub(crate) fn splitter_indicator(
    axis: Axis,
    state: Signal<ResizeHandleState>,
    active_thickness: f32,
) -> impl IntoElement {
    let thickness = move || {
        px(match state.get() {
            ResizeHandleState::Pressed | ResizeHandleState::Dragging => active_thickness.max(3.5),
            ResizeHandleState::Hovered => 2.0,
            ResizeHandleState::Idle => 1.0,
        })
    };
    let base = view()
        .transition_colors()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .bg(move || match state.get() {
            ResizeHandleState::Pressed | ResizeHandleState::Dragging => accent_blue(),
            ResizeHandleState::Hovered => accent_blue_border(),
            ResizeHandleState::Idle => border_strong(),
        });
    match axis {
        Axis::Vertical => base.w_full().h(thickness),
        Axis::Horizontal => base.w(thickness).h_full(),
    }
}

pub(super) fn axis_splitter(
    axis: Axis,
    a11y: impl Fn() -> Option<SharedString> + Copy + 'static,
    active_thickness: f32,
    value: Signal<f32>,
    default_value: f32,
    clamp: impl Fn(f32) -> f32 + Copy + 'static,
    on_commit: impl Fn(f32, f32) + 'static,
) -> nsh_base::ResizeHandleElement {
    let origin = signal(0.0_f32);
    let state = signal(ResizeHandleState::Idle);
    let last_tap = stored(None::<nsh_core::time::Instant>);
    let layout_ref = use_context::<SidebarLayoutRef>();
    resize_handle()
        .axis(axis)
        .accessibility_label(a11y)
        .on_state_change(move |next: &ResizeHandleState| state.set(*next))
        .on_drag_start(move || origin.set(clamp(value.get_untracked())))
        .on_drag_move(move |offset: &Points| value.set(clamp(origin.get() + offset.0)))
        .on_drag_end(move |offset: &Points| {
            let start = origin.get();
            let raw = start + offset.0;
            if offset.0.abs() < DOUBLE_CLICK_SLOP_PX {
                let now = nsh_core::time::now();
                let is_double = last_tap.with(|prev| {
                    prev.is_some_and(|t| {
                        now.saturating_duration_since(t) < Duration::from_millis(DOUBLE_CLICK_MS)
                    })
                });
                if is_double {
                    last_tap.replace(None);
                    if let Some(lr) = layout_ref {
                        lr.animate();
                    }
                    let reset = clamp(default_value);
                    value.set(reset);
                    on_commit(reset, start);
                    return;
                }
                last_tap.replace(Some(now));
            } else {
                last_tap.replace(None);
            }
            on_commit(raw, start);
        })
        .child(splitter_indicator(axis, state, active_thickness))
}

pub(crate) fn row_splitter(height: Signal<f32>, controls: Arc<Controls>) -> impl IntoElement {
    view()
        .relative()
        .z_index(10)
        .w_full()
        .h(px(1.0))
        .flex_shrink_0()
        .child(axis_splitter(
            Axis::Vertical,
            tr_opt("调整列表与详情高度", "Resize list and detail height"),
            3.5,
            height,
            320.0,
            |target| clamp_list_height_for_window(target, window().height.0),
            move |raw, _| {
                let next = clamp_list_height_for_window(raw, window().height.0);
                height.set(next);
                store_list_height(next, &controls);
            },
        ))
}

pub(crate) fn column_splitter(
    width: Signal<f32>,
    layout_mode: Signal<config::LayoutMode>,
    sidebar_width: Signal<f32>,
    sidebar_collapsed: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    view()
        .relative()
        .z_index(10)
        .w(px(1.0))
        .self_stretch()
        .flex_shrink_0()
        .child(axis_splitter(
            Axis::Horizontal,
            tr_opt("调整列表与详情宽度", "Resize list and detail width"),
            3.5,
            width,
            config::LIST_WIDTH_DEFAULT as f32,
            move |target| {
                let mode = layout_mode.get();
                let collapsed =
                    sidebar_effectively_collapsed(sidebar_collapsed.get(), window().width.0);
                let side = effective_sidebar_px(mode, sidebar_width.get(), collapsed);
                clamp_list_px_for_layout(target, window().width.0, mode, side)
            },
            move |raw, _| {
                let mode = layout_mode.get();
                let collapsed =
                    sidebar_effectively_collapsed(sidebar_collapsed.get(), window().width.0);
                let side = effective_sidebar_px(mode, sidebar_width.get(), collapsed);
                let next = clamp_list_px_for_layout(raw, window().width.0, mode, side);
                width.set(next);
                store_list_width(next, &controls);
            },
        ))
}

pub(crate) fn store_list_width(width: f32, controls: &Controls) {
    let stored = clamp_list_px(width).round() as u32;
    ui_save_pref(controls, PrefName::List, |config| {
        config.list_width = stored
    });
}

pub(crate) fn store_list_height(height: f32, controls: &Controls) {
    let stored = clamp_list_height(height).round() as u32;
    ui_save_pref(controls, PrefName::List, |config| {
        config.list_height = stored
    });
}
