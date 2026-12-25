//! Unified split-tree workspace renderer driven by [`crate::layout_spec::LayoutSpec`].

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use nsh_base::{ResizeHandleContext, h_resizable, resizable_panel, v_resizable};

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

#[derive(Clone)]
struct CustomContainerCtx<'a> {
    slot_sizes: Memo<BTreeMap<String, LayoutSize>>,
    flow_slot_width: Option<Signal<f32>>,
    host: &'a WorkspaceLayoutHost,
}

fn custom_container_view(
    axis: Axis,
    workspace_ref: Option<ElementRef>,
    node_path: &str,
    children: &[LayoutNode],
    ctx: &CustomContainerCtx<'_>,
) -> View {
    let container_extent = signal(0.0_f32);
    let any_fixed_sibling = children
        .iter()
        .any(|c| matches!(c.size(), LayoutSize::Px(_) | LayoutSize::Percent(_)));
    let handle_a11y = ui_pick(
        axis == Axis::Horizontal,
        tr_opt("调整分栏宽度", "Resize pane width"),
        tr_opt("调整分栏高度", "Resize pane height"),
    );

    let mut group = if axis == Axis::Horizontal {
        h_resizable()
    } else {
        v_resizable()
    }
    .size_full()
    .min_w(px(0.0))
    .min_h(px(0.0))
    .handle_accessibility_label(handle_a11y)
    .render_handle(custom_resize_handle);

    for (idx, child) in children.iter().enumerate() {
        let child_path = format!("{node_path}[{idx}]");
        group = group.child(build_custom_panel(
            child,
            &child_path,
            any_fixed_sibling,
            container_extent,
            ctx,
        ));
    }

    let mut outer = view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let extent = if axis == Axis::Horizontal {
                bounds.size.width.0
            } else {
                bounds.size.height.0
            };
            if extent > 0.0 && (extent - container_extent.get_untracked()).abs() > 1.0 {
                container_extent.set(extent);
            }
        });
    if let Some(ws_ref) = workspace_ref {
        outer = outer.element_ref(&ws_ref);
    }
    outer.child(group)
}

fn render_custom_node(
    workspace_ref: Option<ElementRef>,
    node: &LayoutNode,
    node_path: &str,
    ctx: &CustomContainerCtx<'_>,
) -> View {
    match node {
        LayoutNode::Row { children, .. } => {
            custom_container_view(Axis::Horizontal, workspace_ref, node_path, children, ctx)
        }
        LayoutNode::Col { children, .. } => {
            custom_container_view(Axis::Vertical, workspace_ref, node_path, children, ctx)
        }
        LayoutNode::Pane { module, .. } => {
            let mut v = view()
                .flex_1()
                .size_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .flex_col()
                .child(ctx.host.modules.build(*module));
            if let Some(ws_ref) = workspace_ref {
                v = v.element_ref(&ws_ref);
            }
            if *module == ViewModule::FlowList
                && let Some(width_sig) = ctx.flow_slot_width
            {
                v = v.on_layout(move |bounds: &Bounds<Points>| {
                    let w = bounds.size.width.0;
                    if w > 0.0 && (w - width_sig.get_untracked()).abs() > 1.0 {
                        width_sig.set(w);
                    }
                });
            }
            v
        }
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
    let ctx = CustomContainerCtx {
        slot_sizes,
        flow_slot_width,
        host,
    };
    render_custom_node(Some(host.workspace_ref), root, "root", &ctx)
}

fn build_custom_panel(
    child: &LayoutNode,
    child_path: &str,
    any_fixed_sibling: bool,
    container_extent: Signal<f32>,
    ctx: &CustomContainerCtx<'_>,
) -> nsh_base::ResizablePanelElement {
    let is_sidebar = matches!(
        child,
        LayoutNode::Pane {
            module: ViewModule::Sidebar,
            ..
        }
    );
    let fallback_size = child.size();
    let slot_sizes = ctx.slot_sizes;
    let sidebar_collapsed = ctx.host.profiles.sidebar_collapsed;
    let path_for_size = child_path.to_string();
    let path_for_min = child_path.to_string();
    let path_for_save = child_path.to_string();
    let pane_overrides = ctx.host.pane_overrides;
    let spec_size = computed(move || {
        slot_sizes.with(|map| map.get(&path_for_min).copied().unwrap_or(fallback_size))
    });
    let on_save = Rc::clone(&ctx.host.on_save_pane_size);

    resizable_panel()
        .visible(move || {
            !is_sidebar || !sidebar_effectively_collapsed(sidebar_collapsed.get(), window().width.0)
        })
        .min_size(move || {
            let base = match spec_size.get() {
                LayoutSize::Px(v) if v > 0.0 => v.min(MIN_CUSTOM_PANE_PX),
                _ => MIN_CUSTOM_PANE_PX,
            };
            px(base)
        })
        .size(move || {
            if let Some(saved_px) = pane_overrides.with(|m| m.get(&path_for_size).copied()) {
                return Some(px(saved_px as f32));
            }
            match spec_size.get() {
                LayoutSize::Px(v) => Some(px(v.max(1.0))),
                LayoutSize::Percent(p) => {
                    let extent = container_extent.get();
                    (extent > 0.0).then(|| {
                        let min_px = MIN_CUSTOM_PANE_PX.min(extent);
                        px((extent * (p / 100.0).clamp(0.01, 0.99)).max(min_px))
                    })
                }
                LayoutSize::Fr(_) | LayoutSize::Auto => None,
            }
        })
        .on_resize(move |sz: &Points| {
            let spec = spec_size.get_untracked();
            if matches!(spec, LayoutSize::Fr(_) | LayoutSize::Auto) && any_fixed_sibling {
                return;
            }
            let clamped = config::clamp_layout_pane_size(sz.0.round() as u32);
            (on_save)(path_for_save.clone(), clamped);
        })
        .child(
            view()
                .size_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(render_custom_node(None, child, child_path, ctx)),
        )
}

fn custom_resize_handle(ctx: &ResizeHandleContext) -> View {
    let thickness = match ctx.state {
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => 3.5,
        ResizeHandleState::Hovered => 2.0,
        ResizeHandleState::Idle => 1.0,
    };
    let col = match ctx.state {
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => accent_blue(),
        ResizeHandleState::Hovered => accent_blue_border(),
        ResizeHandleState::Idle => border_strong(),
    };
    let line = match ctx.axis {
        Axis::Horizontal => view().w(px(thickness)).h_full(),
        Axis::Vertical => view().w_full().h(px(thickness)),
    };
    view()
        .size_full()
        .items_center()
        .justify_center()
        .child(line.bg(col))
}

/// Synchronizes active custom layout evaluation and debounced resize recalculation on window changes.
pub(crate) fn install_layout_resize_effect(
    layout_ui: LayoutUiState,
    layout_mode: Signal<config::LayoutMode>,
    saved_active_layout: String,
) {
    let bounds0 = window();
    let seen_spec = stored((saved_active_layout, layout_mode.get_untracked(), 0_u64));
    let seen_size = stored((
        (bounds0.width.0.max(320.0) / 20.0).round() as i32,
        (bounds0.height.0.max(240.0) / 20.0).round() as i32,
    ));
    let booted = stored(false);
    let target = if cfg!(target_arch = "wasm32") {
        crate::layout_spec::LayoutTarget::Web
    } else {
        crate::layout_spec::LayoutTarget::Desktop
    };
    effect(move || {
        let bounds = window();
        let (w, h) = (bounds.width.0.max(320.0), bounds.height.0.max(240.0));
        let id = layout_ui.active_id.get();
        let mode = layout_mode.get();
        let rev = layout_ui.reload_rev.get();
        let ctx = crate::layout_spec::LayoutContext {
            width: w,
            height: h,
            target,
        };
        let spec_key = (id.clone(), mode, rev);
        let size_key = ((w / 20.0).round() as i32, (h / 20.0).round() as i32);
        if !booted.replace(true) {
            seen_spec.replace(spec_key);
            seen_size.replace(size_key);
            if !id.is_empty()
                && ((w - config::WINDOW_WIDTH_DEFAULT as f32).abs() > 20.0
                    || (h - config::WINDOW_HEIGHT_DEFAULT as f32).abs() > 20.0)
            {
                untracked(|| schedule_debounced_layout_resize(layout_ui, ctx));
            }
            return;
        }
        if seen_spec.with(|cur| *cur != spec_key) {
            seen_spec.replace(spec_key);
            seen_size.replace(size_key);
            untracked(|| evaluate_active_layout(layout_ui, mode, ctx));
        } else if seen_size.with(|cur| *cur != size_key) {
            seen_size.replace(size_key);
            if !id.is_empty() {
                untracked(|| schedule_debounced_layout_resize(layout_ui, ctx));
            }
        }
    });
}
