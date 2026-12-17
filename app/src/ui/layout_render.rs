//! Unified split-tree workspace renderer driven by [`crate::layout_spec::LayoutSpec`].

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use nsh_core::element::StyleRefinement;

use crate::layout_spec::{LayoutNode, LayoutSize, LayoutSpec, LayoutTopology, ViewModule};

const MIN_CUSTOM_PANE_PX: f32 = 120.0;

/// Context flag telling `detail_pane` whether `summary` is mounted independently.
#[derive(Clone, Copy)]
pub(crate) struct StandaloneSummaryContext(pub(crate) Signal<bool>);

/// Context injected into `flow_list` when placed inside a custom `LayoutSpec` slot.
#[derive(Clone, Copy)]
pub(crate) struct FlowListSlotSizing {
    pub(crate) slot_width: Signal<f32>,
}

/// Marker context telling `facet_sidebar` to fill its slot and omit its built-in handle.
#[derive(Clone, Copy)]
pub(crate) struct SidebarSlotSizing;

/// Named UI builders registered by `app_workspace` for each [`ViewModule`].
#[derive(Clone)]
pub(crate) struct WorkspaceModules {
    pub(crate) sidebar: Rc<dyn Fn() -> AnyElement>,
    pub(crate) flow_list: Rc<dyn Fn() -> AnyElement>,
    pub(crate) detail: Rc<dyn Fn() -> AnyElement>,
    pub(crate) summary: Rc<dyn Fn() -> AnyElement>,
}

impl WorkspaceModules {
    /// Instantiates the view element for `module`.
    pub(crate) fn build(&self, module: ViewModule) -> AnyElement {
        match module {
            ViewModule::Sidebar => (self.sidebar)(),
            ViewModule::FlowList => (self.flow_list)(),
            ViewModule::Detail => (self.detail)(),
            ViewModule::Summary => (self.summary)(),
        }
    }
}

/// Shared host state needed by [`render_workspace_layout`] across built-in and custom trees.
#[derive(Clone)]
pub(crate) struct WorkspaceLayoutHost {
    pub(crate) workspace_ref: ElementRef,
    pub(crate) profiles: ProfileSignals,
    pub(crate) list_width: Signal<f32>,
    pub(crate) controls: Arc<Controls>,
    pub(crate) modules: WorkspaceModules,
    pub(crate) pane_overrides: Signal<BTreeMap<String, u32>>,
    pub(crate) on_save_pane_size: Rc<dyn Fn(String, u32)>,
}

#[derive(Clone, Copy)]
struct SlotTrack {
    measured: Signal<f32>,
    drag_px: Signal<Option<f32>>,
    slot_width: Option<Signal<f32>>,
    is_sidebar: bool,
    spec_size: Memo<LayoutSize>,
}

/// Standalone scrollable card pane for `ViewModule::Summary`.
pub(crate) fn summary_pane(
    stats: Signal<session::FilteredStats>,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    seq_builder: SeqBuilder,
    compose: Compose,
    shown_phase: Signal<Phase>,
) -> View {
    let empty_summary = move || {
        ui_card()
            .p_3p5()
            .gap_1p5()
            .border_color(border_strong())
            .child(
                ui_sm_text(tr(
                    "当前列表暂无统计数据",
                    "No filtered traffic summary yet",
                ))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_primary()),
            )
            .child(ui_muted_xs(tr(
                "捕获或加载请求后，将在此处展示状态分布与生成时序图入口。",
                "Status metrics and the sequence diagram entry appear once flows are visible.",
            )))
    };

    view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(bg_canvas())
        .child(
            scroll()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .bg(bg_canvas())
                .child(
                    uncull_nested_scroll(view()).w_full().p_3().child(
                        when(
                            move || stats.with(|s| s.total_count > 0),
                            move || {
                                let c = controls.clone();
                                filtered_summary_card(stats, selected, move || {
                                    begin_sequence_diagram(
                                        &c,
                                        rows,
                                        seq_builder,
                                        compose,
                                        selected,
                                        shown_phase,
                                    );
                                })
                            },
                        )
                        .otherwise(empty_summary),
                    ),
                ),
        )
}

/// Renders the active [`LayoutSpec`], rebuilding only when its structural topology changes.
/// Pure pane-size updates flow reactively through `slot_sizes` without remounting heavy panes.
pub(crate) fn render_workspace_layout(spec: Signal<LayoutSpec>, host: WorkspaceLayoutHost) -> View {
    let topology = computed(move || spec.with(LayoutSpec::topology));
    let slot_sizes = computed(move || spec.with(LayoutSpec::slot_sizes));
    ui_col()
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || match topology.get() {
            LayoutTopology::BuiltinSplit => render_builtin_layout(&host, false).into_element(),
            LayoutTopology::BuiltinTopBottom => render_builtin_layout(&host, true).into_element(),
            _ => {
                let current = spec.get_untracked();
                render_custom_root(&current.root, slot_sizes, &host).into_element()
            }
        }))
}

fn render_builtin_layout(host: &WorkspaceLayoutHost, top_bottom: bool) -> View {
    let mut root = view()
        .element_ref(&host.workspace_ref)
        .flex_1()
        .min_h(px(0.0));
    if top_bottom {
        root = root.flex_col();
    } else {
        let sidebar_collapsed = host.profiles.sidebar_collapsed;
        let build_sidebar = Rc::clone(&host.modules.sidebar);
        root = root.flex_row().child(when(
            move || !sidebar_effectively_collapsed(sidebar_collapsed.get(), window().width.0),
            move || (build_sidebar)(),
        ));
    }
    root.child((host.modules.flow_list)())
        .child(pane_splitter(
            host.list_width,
            host.profiles.list_height,
            host.profiles.layout_mode,
            host.profiles.sidebar_width,
            host.profiles.sidebar_collapsed,
            host.controls.clone(),
        ))
        .child((host.modules.detail)())
}

fn render_custom_node_view(
    base: View,
    node: &LayoutNode,
    node_path: &str,
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    flow_slot_width: Option<Signal<f32>>,
    host: &WorkspaceLayoutHost,
) -> View {
    match node {
        LayoutNode::Row { children, .. } => populate_custom_container(
            base.flex_row(),
            Axis::Horizontal,
            node_path,
            children,
            slot_sizes,
            flow_slot_width,
            host,
        ),
        LayoutNode::Col { children, .. } => populate_custom_container(
            base.flex_col(),
            Axis::Vertical,
            node_path,
            children,
            slot_sizes,
            flow_slot_width,
            host,
        ),
        LayoutNode::Pane { module, .. } => base.flex_col().child(host.modules.build(*module)),
    }
}

fn render_custom_root(
    root: &LayoutNode,
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    host: &WorkspaceLayoutHost,
) -> View {
    if root.contains_module(ViewModule::Sidebar) {
        provide_context(SidebarSlotSizing);
    }
    let flow_slot_width = root
        .contains_module(ViewModule::FlowList)
        .then(|| signal(0.0_f32));
    if let Some(slot_width) = flow_slot_width {
        provide_context(FlowListSlotSizing { slot_width });
    }
    let mut base = view()
        .element_ref(&host.workspace_ref)
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0));
    if matches!(
        root,
        LayoutNode::Pane {
            module: ViewModule::FlowList,
            ..
        }
    ) && let Some(width_sig) = flow_slot_width
    {
        base = base.on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if w > 0.0 && (w - width_sig.get_untracked()).abs() > 1.0 {
                width_sig.set(w);
            }
        });
    }
    render_custom_node_view(base, root, "root", slot_sizes, flow_slot_width, host)
}

fn render_custom_child(
    node: &LayoutNode,
    parent_axis: Axis,
    node_path: &str,
    track: SlotTrack,
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    flow_slot_width: Option<Signal<f32>>,
    host: &WorkspaceLayoutHost,
) -> View {
    let base = view().min_w(px(0.0)).min_h(px(0.0));
    let inner = render_custom_node_view(base, node, node_path, slot_sizes, flow_slot_width, host);
    let (measured, slot_width) = (track.measured, track.slot_width);
    apply_slot_layout(inner, parent_axis, track.spec_size, track.drag_px).on_layout(
        move |bounds: &Bounds<Points>| {
            let extent = ui_pick(
                parent_axis == Axis::Horizontal,
                bounds.size.width.0,
                bounds.size.height.0,
            );
            if extent > 0.0 && (extent - measured.get_untracked()).abs() > 1.0 {
                measured.set(extent);
            }
            if let Some(w_sig) = slot_width {
                let w = bounds.size.width.0;
                if w > 0.0 && (w - w_sig.get_untracked()).abs() > 1.0 {
                    w_sig.set(w);
                }
            }
        },
    )
}

fn build_slot_tracks(
    parent_path: &str,
    children: &[LayoutNode],
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    flow_slot_width: Option<Signal<f32>>,
    host: &WorkspaceLayoutHost,
) -> Vec<(String, SlotTrack)> {
    let tracks: Vec<(String, SlotTrack)> = children
        .iter()
        .enumerate()
        .map(|(idx, child)| {
            let child_path = format!("{parent_path}[{idx}]");
            let init_drag = host
                .pane_overrides
                .with_untracked(|map| map.get(&child_path).copied().map(|v| v as f32));
            let fallback_size = child.size();
            let lookup_path = child_path.clone();
            let track = SlotTrack {
                measured: signal(0.0_f32),
                drag_px: signal(init_drag),
                slot_width: matches!(
                    child,
                    LayoutNode::Pane {
                        module: ViewModule::FlowList,
                        ..
                    }
                )
                .then_some(flow_slot_width)
                .flatten(),
                is_sidebar: matches!(
                    child,
                    LayoutNode::Pane {
                        module: ViewModule::Sidebar,
                        ..
                    }
                ),
                spec_size: computed(move || {
                    slot_sizes.with(|map| map.get(&lookup_path).copied().unwrap_or(fallback_size))
                }),
            };
            (child_path, track)
        })
        .collect();

    let pane_overrides = host.pane_overrides;
    let sync: Vec<(String, Signal<Option<f32>>)> =
        tracks.iter().map(|(p, t)| (p.clone(), t.drag_px)).collect();
    effect(move || {
        pane_overrides.with(|map| {
            untracked(|| {
                for (path, drag_px) in &sync {
                    let expected = map.get(path).copied().map(|v| v as f32);
                    if drag_px.get_untracked() != expected {
                        drag_px.set(expected);
                    }
                }
            });
        });
    });
    tracks
}

fn maybe_sidebar_gated(
    gated: bool,
    collapsed: Signal<bool>,
    build: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    if !gated {
        return build();
    }
    when(
        move || !sidebar_effectively_collapsed(collapsed.get(), window().width.0),
        build,
    )
    .into_element()
}

fn populate_custom_container(
    mut container: View,
    axis: Axis,
    parent_path: &str,
    children: &[LayoutNode],
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    flow_slot_width: Option<Signal<f32>>,
    host: &WorkspaceLayoutHost,
) -> View {
    let tracks = build_slot_tracks(parent_path, children, slot_sizes, flow_slot_width, host);
    let sidebar_collapsed = host.profiles.sidebar_collapsed;

    for (idx, child) in children.iter().enumerate() {
        let (child_path, track) = (&tracks[idx].0, tracks[idx].1);
        if idx > 0 {
            let (prev_path, prev) = (&tracks[idx - 1].0, tracks[idx - 1].1);
            let (leading_path, trailing_path) = (prev_path.clone(), child_path.clone());
            let on_save = Rc::clone(&host.on_save_pane_size);
            container = container.child(maybe_sidebar_gated(
                prev.is_sidebar || track.is_sidebar,
                sidebar_collapsed,
                move || {
                    custom_splitter(
                        axis,
                        prev,
                        leading_path.clone(),
                        track,
                        trailing_path.clone(),
                        Rc::clone(&on_save),
                    )
                    .into_element()
                },
            ));
        }
        let (child_c, path_c, host_c) = (child.clone(), child_path.clone(), host.clone());
        container = container.child(maybe_sidebar_gated(
            track.is_sidebar,
            sidebar_collapsed,
            move || {
                render_custom_child(
                    &child_c,
                    axis,
                    &path_c,
                    track,
                    slot_sizes,
                    flow_slot_width,
                    &host_c,
                )
                .into_element()
            },
        ));
    }
    container
}

fn axis_fixed(s: StyleRefinement, axis: Axis, len: Length) -> StyleRefinement {
    let s = s.flex_grow(0.0).flex_shrink(0.0).basis(len);
    match axis {
        Axis::Horizontal => s.w(len),
        Axis::Vertical => s.h(len),
    }
}

fn apply_slot_layout(
    slot: View,
    axis: Axis,
    spec_size: Memo<LayoutSize>,
    drag_override: Signal<Option<f32>>,
) -> View {
    let cross = if axis == Axis::Horizontal {
        slot.h_full()
    } else {
        slot.w_full()
    };
    cross
        .min_w(px(0.0))
        .min_h(px(0.0))
        .overflow_hidden()
        .style_with(move |s| {
            if let Some(px_val) = drag_override.get() {
                return axis_fixed(s, axis, Length::from(px(px_val)));
            }
            match spec_size.get() {
                LayoutSize::Px(v) => axis_fixed(s, axis, Length::from(px(v))),
                LayoutSize::Percent(p) => axis_fixed(
                    s,
                    axis,
                    Length::from(relative((p / 100.0).clamp(0.01, 1.0))),
                ),
                LayoutSize::Fr(f) => s.flex_grow(f).flex_shrink(1.0).basis(px(0.0)),
                LayoutSize::Auto => s.flex_1(),
            }
        })
}

fn splitter_drag_next(
    resize_trailing: Signal<bool>,
    origin: Signal<f32>,
    max_extent: Signal<f32>,
    offset: f32,
) -> (bool, f32) {
    let trail_mode = resize_trailing.get_untracked();
    let delta = ui_pick(trail_mode, -offset, offset);
    (
        trail_mode,
        (origin.get() + delta).clamp(MIN_CUSTOM_PANE_PX, max_extent.get()),
    )
}

fn custom_splitter(
    axis: Axis,
    leading: SlotTrack,
    leading_path: String,
    trailing: SlotTrack,
    trailing_path: String,
    on_save: Rc<dyn Fn(String, u32)>,
) -> impl IntoElement {
    let (resize_trailing, origin, max_extent, state) = (
        signal(false),
        signal(0.0_f32),
        signal(MIN_CUSTOM_PANE_PX),
        signal(ResizeHandleState::Idle),
    );
    let a11y = ui_pick(
        axis == Axis::Horizontal,
        tr_opt("调整分栏宽度", "Resize pane width"),
        tr_opt("调整分栏高度", "Resize pane height"),
    );
    let handle = resize_handle()
        .axis(axis)
        .accessibility_label(a11y)
        .on_state_change(move |next: &ResizeHandleState| state.set(*next))
        .on_drag_start(move || {
            let lead_px = leading.measured.get_untracked().max(MIN_CUSTOM_PANE_PX);
            let trail_px = trailing.measured.get_untracked().max(MIN_CUSTOM_PANE_PX);
            let trail_mode = is_fixed_size(trailing.spec_size.get_untracked())
                && !is_fixed_size(leading.spec_size.get_untracked());
            resize_trailing.set(trail_mode);
            max_extent.set((lead_px + trail_px - MIN_CUSTOM_PANE_PX).max(MIN_CUSTOM_PANE_PX));
            origin.set(ui_pick(trail_mode, trail_px, lead_px));
        })
        .on_drag_move(move |offset: &Points| {
            let (trail_mode, next) =
                splitter_drag_next(resize_trailing, origin, max_extent, offset.0);
            ui_pick(trail_mode, trailing.drag_px, leading.drag_px).set(Some(next));
        })
        .on_drag_end(move |offset: &Points| {
            let (trail_mode, next) =
                splitter_drag_next(resize_trailing, origin, max_extent, offset.0);
            let clamped = config::clamp_layout_pane_size(next.round() as u32);
            ui_pick(trail_mode, trailing.drag_px, leading.drag_px).set(Some(clamped as f32));
            let path = if trail_mode {
                &trailing_path
            } else {
                &leading_path
            };
            (on_save)(path.clone(), clamped);
        })
        .child(splitter_indicator(axis, state, 3.0));

    let shell = view().relative().z_index(10).flex_shrink_0();
    match axis {
        Axis::Horizontal => shell.w(px(1.0)).self_stretch().child(handle),
        Axis::Vertical => shell.w_full().h(px(1.0)).child(handle),
    }
}

const fn is_fixed_size(size: LayoutSize) -> bool {
    matches!(size, LayoutSize::Px(_) | LayoutSize::Percent(_))
}
