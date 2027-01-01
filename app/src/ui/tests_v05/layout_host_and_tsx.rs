use super::*;
use nsh_core::{EventKind, NodeId, ViewKind};
use std::cell::Cell;
struct LayoutHostFixture {
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    standalone_summary: Signal<bool>,
    workspace_host: WorkspaceLayoutHost,
}

struct LayoutHostSpec {
    tag: &'static str,
    url: &'static str,
    tab_count: usize,
    flow_count: usize,
    filtered_stats: session::FilteredStats,
}

fn make_onboarding_props(
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    compose: Compose,
    selected: Signal<Option<u64>>,
    flow_count: usize,
) -> OnboardingProps {
    OnboardingProps {
        controls,
        running: signal(false),
        listen: signal("127.0.0.1:8877".into()),
        ca_ui: make_ca_signals(false),
        use_system_proxy: signal(false),
        adb_count: signal(0),
        flow_total: signal(flow_count),
        onboarding_traffic: signal(OnboardingTraffic {
            total_flows: flow_count,
            has_decrypted_https: false,
            has_tls_error: false,
        }),
        compose,
        selected,
        profiles,
        install_ca: Rc::new(|| {}),
        toggle_system_proxy: Rc::new(|| {}),
        qr_open: signal(false),
        pending_qr: signal(false),
    }
}

struct LayoutModulesSpec {
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    compose: Compose,
    seq_builder: SeqBuilder,
    shown: Shown,
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    facets: Signal<session::SessionFacets>,
    facets_open: Signal<bool>,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    list_filter: Signal<String>,
    effective_filter: Signal<String>,
    empty_diagnosis: Signal<EmptyFilterDiagnosis>,
    filter_focus: ElementRef,
    detail_scroll: ElementRef,
    pane_px: Rc<Cell<f32>>,
    filtered_stats: Signal<session::FilteredStats>,
    onboarding: OnboardingProps,
}

fn make_layout_modules(s: LayoutModulesSpec) -> WorkspaceModules {
    WorkspaceModules {
        sidebar: Rc::new(move || {
            facet_sidebar(
                s.facets,
                s.list_filter,
                s.profiles.sidebar_width,
                s.profiles.sidebar_collapsed,
            )
            .into_element()
        }),
        flow_list: Rc::new({
            let c = s.controls.clone();
            move || {
                flow_list(
                    s.rows,
                    s.facets,
                    s.facets_open,
                    s.selected,
                    s.paused,
                    s.compose,
                    make_empty_filter_state(
                        s.effective_filter,
                        s.profiles.filter,
                        s.profiles.filter_enabled,
                        s.list_filter,
                        s.empty_diagnosis,
                        signal(false),
                    ),
                    s.profiles,
                    s.columns,
                    s.sort,
                    c.clone(),
                    s.shown,
                    s.baseline,
                    s.filter_focus,
                    Rc::new(|| {}),
                )
                .into_element()
            }
        }),
        detail: Rc::new({
            let c = s.controls.clone();
            let onb = s.onboarding.clone();
            move || {
                detail_pane(
                    s.shown,
                    c.clone(),
                    s.selected,
                    s.paused,
                    s.compose,
                    s.seq_builder,
                    s.rows,
                    s.list_filter,
                    s.effective_filter,
                    s.baseline,
                    s.folded,
                    Rc::clone(&s.pane_px),
                    s.filtered_stats,
                    s.detail_scroll,
                    s.profiles.layout_mode,
                    onb.clone(),
                )
                .into_element()
            }
        }),
        summary: Rc::new({
            let c = s.controls.clone();
            move || {
                view()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(text("STANDALONE_SUMMARY_SLOT"))
                    .child(summary_pane(
                        s.filtered_stats,
                        s.selected,
                        c.clone(),
                        s.rows,
                        s.seq_builder,
                        s.compose,
                        s.shown.phase,
                    ))
                    .into_element()
            }
        }),
    }
}

fn setup_layout_host_fixture<T>(
    spec: LayoutHostSpec,
    init_layout: impl FnOnce(
        ProfileSignals,
        Arc<Controls>,
        Signal<bool>,
    ) -> (
        Signal<std::collections::BTreeMap<String, u32>>,
        Rc<dyn Fn(String, u32)>,
        T,
    ),
) -> (LayoutHostFixture, T) {
    let controls = make_controls(spec.tag);
    let profiles = make_profiles();
    let compose = make_compose();
    let seq_builder = make_seq_builder();
    let shown = make_shown(spec.url, None, "");
    shown.phase.set(Phase::Empty);
    let rows = signal(Vec::<Arc<RowLine>>::new());
    let selected = signal(None::<u64>);
    let paused = signal(None::<(u64, BreakSide)>);
    let baseline = signal(None::<u64>);
    let folded = signal(0_u8);
    let facets = signal(session::SessionFacets::default());
    let facets_open = signal(false);
    let columns = signal(ListColumns::from_config(&config::Config::default()));
    let sort = signal(None::<ListSort>);
    let list_filter = signal(String::new());
    let effective_filter = signal(String::new());
    let empty_diagnosis = signal(EmptyFilterDiagnosis::default());
    let filter_focus = element_ref();
    let detail_scroll = element_ref();
    let workspace_ref = element_ref();
    let pane_px = Rc::new(Cell::new(500.0_f32));
    let filtered_stats = signal(spec.filtered_stats);
    let standalone_summary = signal(false);

    provide_context(profiles);
    provide_context(StandaloneSummaryContext(standalone_summary));
    provide_context(SessionTabBarProps {
        controls: controls.clone(),
        tabs: signal(session_tab_summaries(&controls, spec.tab_count)),
        active_tab: signal(LIVE_TAB_ID),
        selected,
        baseline,
        compose,
        seq_builder,
    });
    provide_context(seq_builder);
    provide_context(DiagramResumeRows(rows));

    let (pane_overrides, on_save_pane_size, extra) =
        init_layout(profiles, controls.clone(), standalone_summary);

    let onboarding = make_onboarding_props(
        controls.clone(),
        profiles,
        compose,
        selected,
        spec.flow_count,
    );
    let workspace_host = WorkspaceLayoutHost {
        workspace_ref,
        profiles,
        list_width: profiles.list_width,
        controls: controls.clone(),
        pane_overrides,
        on_save_pane_size,
        modules: make_layout_modules(LayoutModulesSpec {
            controls: controls.clone(),
            profiles,
            compose,
            seq_builder,
            shown,
            rows,
            selected,
            paused,
            baseline,
            folded,
            facets,
            facets_open,
            columns,
            sort,
            list_filter,
            effective_filter,
            empty_diagnosis,
            filter_focus,
            detail_scroll,
            pane_px,
            filtered_stats,
            onboarding,
        }),
    };
    (
        LayoutHostFixture {
            controls,
            profiles,
            standalone_summary,
            workspace_host,
        },
        extra,
    )
}

fn custom_top_layout_spec() -> crate::layout_spec::LayoutSpec {
    use crate::layout_spec::{FooterDock, LayoutNode, LayoutSize, LayoutSpec, ViewModule};
    LayoutSpec {
        name: "custom-top".into(),
        footer: FooterDock::Top,
        root: LayoutNode::row(vec![
            LayoutNode::pane(ViewModule::Detail, LayoutSize::Fr(1.0)),
            LayoutNode::col(vec![
                LayoutNode::pane(ViewModule::FlowList, LayoutSize::Fr(1.0)),
                LayoutNode::pane(ViewModule::Summary, LayoutSize::Px(140.0)),
            ]),
            LayoutNode::pane(ViewModule::Sidebar, LayoutSize::Px(220.0)),
        ]),
    }
}

#[component]
fn LayoutRenderHarness() -> impl IntoElement {
    use crate::layout_spec::{FooterDock, LayoutNode, LayoutSize, LayoutSpec, ViewModule};

    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (
        LayoutHostFixture {
            controls: _controls,
            profiles,
            standalone_summary,
            workspace_host,
        },
        (),
    ) = setup_layout_host_fixture(
        LayoutHostSpec {
            tag: "layout-render",
            url: "https://api.vicanso.dev/v1/health",
            tab_count: 3,
            flow_count: 3,
            filtered_stats: session::FilteredStats {
                total_count: 3,
                s2xx: 3,
                total_req_bytes: 120,
                total_res_bytes: 480,
                total_bytes: 600,
                avg_elapsed_ms: Some(42),
                ..Default::default()
            },
        },
        |_, _, _| {
            (
                signal(std::collections::BTreeMap::new()),
                Rc::new(|_, _| {}),
                (),
            )
        },
    );
    let active_layout = signal(LayoutSpec::builtin_split());
    let set_spec = move |spec: LayoutSpec| {
        standalone_summary.set(spec.has_standalone_summary());
        active_layout.set(spec);
    };

    view()
        .w(px(1200.0))
        .h(px(760.0))
        .flex_col()
        .child(
            view()
                .flex_row()
                .child(
                    button()
                        .on_press(move |_: &()| set_spec(custom_top_layout_spec()))
                        .child(text("TO_CUSTOM_TOP")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            set_spec(LayoutSpec {
                                name: "list-only".into(),
                                footer: FooterDock::Hidden,
                                root: LayoutNode::row(vec![LayoutNode::pane(
                                    ViewModule::FlowList,
                                    LayoutSize::Fr(1.0),
                                )]),
                            });
                        })
                        .child(text("TO_LIST_ONLY")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            profiles.layout_mode.set(config::LayoutMode::TopBottom);
                            set_spec(LayoutSpec::builtin_top_bottom());
                        })
                        .child(text("TO_TOP_BOTTOM")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            profiles.layout_mode.set(config::LayoutMode::Split);
                            set_spec(LayoutSpec::builtin_split());
                        })
                        .child(text("TO_SPLIT")),
                ),
        )
        .child(when(
            move || active_layout.with(|s| s.footer) == FooterDock::Top,
            move || view().child(text("FOOTER_TOP_SLOT")),
        ))
        .child(render_workspace_layout(active_layout, workspace_host))
        .child(when(
            move || active_layout.with(|s| s.footer) == FooterDock::Bottom,
            move || view().child(text("FOOTER_BOTTOM_SLOT")),
        ))
}

#[test]
fn layout_render_switches_builtin_and_custom_trees_with_standalone_summary_and_footer_dock() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (apps_title, summary_title, empty_detail_title, clear_label) = match lang {
            Lang::Zh => ("应用 / 来源", "当前列表统计", "还没有选择", "清空会话"),
            Lang::En => (
                "Apps",
                "Filtered summary",
                "Nothing selected",
                "Clear session",
            ),
        };
        let (mut core, mut tree) =
            mount_desktop::<LayoutRenderHarness>(Size::new(px(1200.0), px(760.0)));

        let count_summary = |tree: &HeadlessTree| -> usize {
            tree.all_live_texts()
                .iter()
                .filter(|t| t.as_str() == summary_title)
                .count()
        };
        let has_flow_list = |tree: &HeadlessTree| -> bool {
            tree.labels
                .values()
                .any(|label| label.as_deref() == Some(clear_label))
        };

        // 1. Initial built-in Split: sidebar, flow_list, detail, inline summary, bottom footer.
        assert!(
            tree.has_text(apps_title),
            "step1 missing apps_title={apps_title}; live_texts={:?}",
            tree.all_live_texts()
        );
        assert!(has_flow_list(&tree));
        assert!(tree.has_text(empty_detail_title));
        assert!(!tree.has_text("STANDALONE_SUMMARY_SLOT"));
        assert_eq!(count_summary(&tree), 1);
        assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));
        assert!(!tree.has_text("FOOTER_TOP_SLOT"));

        // 2. Custom nested tree with standalone Summary + FooterDock::Top (no duplicate summary).
        assert!(tree.press_text(&mut core, "TO_CUSTOM_TOP"));
        assert!(
            tree.has_text(apps_title),
            "step2 missing apps_title={apps_title}; live_texts={:?}",
            tree.all_live_texts()
        );
        assert!(has_flow_list(&tree));
        assert!(
            tree.has_text(empty_detail_title),
            "step2 missing detail; live_texts={:?}",
            tree.all_live_texts()
        );
        assert!(tree.has_text("STANDALONE_SUMMARY_SLOT"));
        assert_eq!(count_summary(&tree), 1);
        assert!(tree.has_text("FOOTER_TOP_SLOT"));
        assert!(!tree.has_text("FOOTER_BOTTOM_SLOT"));

        // 3. List-only tree + FooterDock::Hidden unmounts sidebar, detail, summary, and footer.
        assert!(tree.press_text(&mut core, "TO_LIST_ONLY"));
        assert!(has_flow_list(&tree));
        assert!(!tree.has_text(apps_title));
        assert!(!tree.has_text(empty_detail_title));
        assert!(!tree.has_text("STANDALONE_SUMMARY_SLOT"));
        assert_eq!(count_summary(&tree), 0);
        assert!(!tree.has_text("FOOTER_TOP_SLOT"));
        assert!(!tree.has_text("FOOTER_BOTTOM_SLOT"));

        // 4. Built-in Top/Bottom and back to Split restore cleanly.
        assert!(tree.press_text(&mut core, "TO_TOP_BOTTOM"));
        assert!(has_flow_list(&tree));
        assert!(tree.has_text(empty_detail_title));
        assert!(!tree.has_text(apps_title));
        assert_eq!(count_summary(&tree), 1);
        assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));

        assert!(tree.press_text(&mut core, "TO_SPLIT"));
        assert!(
            tree.has_text(apps_title),
            "step5 missing apps_title={apps_title}; live_texts={:?}",
            tree.all_live_texts()
        );
        assert!(has_flow_list(&tree));
        assert!(tree.has_text(empty_detail_title));
        assert_eq!(count_summary(&tree), 1);
        assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));
    }
}

struct TempLayoutDirGuard(std::path::PathBuf);

impl Drop for TempLayoutDirGuard {
    fn drop(&mut self) {
        set_test_layout_data_dir(None);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct TsxLayoutLabels {
    switcher_lbl: &'static str,
    split_lbl: &'static str,
    tb_lbl: &'static str,
    collapse_lbl: &'static str,
    expand_lbl: &'static str,
    custom_menu_lbl: &'static str,
    id_lbl: &'static str,
    new_lbl: &'static str,
    validate_lbl: &'static str,
    save_lbl: &'static str,
    del_lbl: &'static str,
    confirm_del_lbl: &'static str,
    fallback_lbl: &'static str,
    err_prefix: &'static str,
}

impl TsxLayoutLabels {
    fn for_lang(lang: Lang) -> Self {
        match lang {
            Lang::Zh => Self {
                switcher_lbl: "更多",
                split_lbl: "左右分栏",
                tb_lbl: "上下分栏",
                collapse_lbl: "收起域名与应用栏",
                expand_lbl: "展开域名与应用栏",
                custom_menu_lbl: "自定义布局…",
                id_lbl: "布局 ID",
                new_lbl: "新建",
                validate_lbl: "校验",
                save_lbl: "保存并应用",
                del_lbl: "删除",
                confirm_del_lbl: "再次点击确认删除",
                fallback_lbl: "切回默认",
                err_prefix: "自定义布局出错",
            },
            Lang::En => Self {
                switcher_lbl: "More",
                split_lbl: "Left / Right split",
                tb_lbl: "Top / Bottom split",
                collapse_lbl: "Collapse Domains & Apps sidebar",
                expand_lbl: "Expand Domains & Apps sidebar",
                custom_menu_lbl: "Custom layouts…",
                id_lbl: "Layout ID",
                new_lbl: "New",
                validate_lbl: "Validate",
                save_lbl: "Save & Apply",
                del_lbl: "Delete",
                confirm_del_lbl: "Confirm delete",
                fallback_lbl: "Use built-in",
                err_prefix: "Custom layout error",
            },
        }
    }

    fn has_sidebar_toggle(&self, tree: &HeadlessTree) -> bool {
        tree.labels.values().any(|l| {
            matches!(
                l.as_deref(),
                Some(lbl) if lbl == self.collapse_lbl || lbl == self.expand_lbl
            )
        })
    }
}

fn custom_tsx_toolbar(
    profiles: ProfileSignals,
    layout_ui: LayoutUiState,
    draft_controls: Arc<Controls>,
    minimal_tsx: &'static str,
) -> impl IntoElement {
    let more_open = signal(false);
    view()
        .flex_row()
        .gap_1()
        .child(toolbar_sidebar_toggle(
            profiles.layout_mode,
            profiles.sidebar_collapsed,
            draft_controls.clone(),
        ))
        .child(
            more_popover(more_open)
                .trigger(more_trigger(
                    signal(ca::CaStatus::Trusted),
                    signal(false),
                    signal(UpdateState::default()),
                    more_open,
                ))
                .child(ui_scroll_popup(
                    304.0,
                    None,
                    16.0,
                    68.0,
                    menu_layout_section(more_open, profiles, draft_controls),
                )),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    layout_ui.draft_source.set(minimal_tsx.to_string());
                    validate_draft_layout(layout_ui, current_layout_context());
                })
                .child(text("FILL_MINIMAL_TSX")),
        )
}

#[component]
fn CustomTsxLayoutHarness() -> impl IntoElement {
    const MINIMAL_TSX: &str = r#"import { Layout, Row, Pane } from "zniff/layout";
export default () => (
  <Layout name="Minimal QA" footer="bottom">
    <Row>
      <Pane name="flow_list" size="42%" />
      <Pane name="detail" size="1fr" />
    </Row>
  </Layout>
);
"#;
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (
        LayoutHostFixture {
            controls,
            profiles,
            standalone_summary: _,
            workspace_host,
        },
        (layout_ui, active_layout),
    ) = setup_layout_host_fixture(
        LayoutHostSpec {
            tag: "tsx-layout",
            url: "https://api.vicanso.dev/v1/items",
            tab_count: 1,
            flow_count: 0,
            filtered_stats: session::FilteredStats::default(),
        },
        |profiles, controls, standalone_summary| {
            let layout_ui = init_layout_ui_state(
                "",
                &std::collections::BTreeMap::new(),
                profiles.layout_mode.get_untracked(),
            );
            let active_layout = layout_ui.active_spec;
            standalone_summary.set(active_layout.get_untracked().has_standalone_summary());
            effect(move || {
                let id = layout_ui.active_id.get();
                let mode = profiles.layout_mode.get();
                let rev = layout_ui.reload_rev.get();
                let _ = (id, mode, rev);
                evaluate_active_layout(layout_ui, mode, current_layout_context());
                standalone_summary
                    .set(active_layout.with_untracked(|s| s.has_standalone_summary()));
            });
            provide_context(layout_ui);
            let controls_pane = controls;
            (
                layout_ui.active_pane_overrides,
                Rc::new(move |path, px_val| {
                    save_pane_size_override(layout_ui, path, px_val, &controls_pane);
                }),
                (layout_ui, active_layout),
            )
        },
    );

    let draft_controls = controls.clone();
    view()
        .w(px(1200.0))
        .h(px(760.0))
        .flex_col()
        .child(custom_tsx_toolbar(
            profiles,
            layout_ui,
            draft_controls.clone(),
            MINIMAL_TSX,
        ))
        .child(text(move || {
            format!("ACTIVE_ID|{}", layout_ui.active_id.get())
        }))
        .child(layout_error_banner(
            layout_ui,
            profiles,
            draft_controls.clone(),
        ))
        .child(when(
            move || active_layout.with(|s| s.footer) == crate::layout_spec::FooterDock::Top,
            move || view().child(text("FOOTER_TOP_SLOT")),
        ))
        .child(render_workspace_layout(active_layout, workspace_host))
        .child(when(
            move || active_layout.with(|s| s.footer) == crate::layout_spec::FooterDock::Bottom,
            move || view().child(text("FOOTER_BOTTOM_SLOT")),
        ))
        .child(settings_custom_layouts_section(
            layout_ui,
            profiles.layout_mode,
            draft_controls,
        ))
}

fn write_test_layout_fixtures() -> (std::path::PathBuf, TempLayoutDirGuard) {
    let dir = std::env::temp_dir().join(format!(
        "zniff-v05-tsx-layout-{}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let layouts_dir = dir.join("layouts");
    std::fs::create_dir_all(&layouts_dir).unwrap();
    let guard = TempLayoutDirGuard(dir.clone());
    std::fs::write(
        layouts_dir.join("focus.tsx"),
        r#"import { Layout, Row, Col, Pane } from "zniff/layout";
export default () => (
  <Layout name="Focus QA" footer="top">
    <Row>
      <Pane name="sidebar" size={220} />
      <Col>
        <Pane name="flow_list" size="1fr" />
        <Pane name="summary" size={140} />
      </Col>
      <Pane name="detail" size="48%" />
    </Row>
  </Layout>
);
"#,
    )
    .unwrap();
    std::fs::write(
        layouts_dir.join("broken.tsx"),
        "export default () => (<Layout><Row></Layout>);",
    )
    .unwrap();
    set_test_layout_data_dir(Some(dir));
    (layouts_dir, guard)
}

fn find_layout_labels(tree: &HeadlessTree, exact: &str) -> Vec<NodeId> {
    tree.live_node_ids()
        .into_iter()
        .filter(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(exact))
        .collect()
}

fn assert_custom_layout_switching(
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    tree: &mut HeadlessTree,
    labels: &TsxLayoutLabels,
) {
    // Initial built-in split shows sidebar toggle and bottom footer.
    assert!(labels.has_sidebar_toggle(tree));
    assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));
    assert!(!tree.has_text("STANDALONE_SUMMARY_SLOT"));

    // 1. Open More popover and switch to pre-populated `focus.tsx` (`Focus QA`).
    assert!(tree.press_label(core, labels.switcher_lbl));
    assert!(
        tree.labels
            .values()
            .any(|l| l.as_deref() == Some(labels.custom_menu_lbl))
    );
    let focus_id = *find_layout_labels(tree, "Focus QA")
        .last()
        .expect("Focus QA menu item inside More popover");
    assert!(tree.press_node(core, focus_id));
    assert!(find_layout_labels(tree, labels.tb_lbl).is_empty());
    assert!(tree.has_text("ACTIVE_ID|focus"));
    assert!(labels.has_sidebar_toggle(tree));
    assert!(tree.has_text("STANDALONE_SUMMARY_SLOT"));
    assert!(tree.has_text("FOOTER_TOP_SLOT"));
    assert!(!tree.has_text("FOOTER_BOTTOM_SLOT"));

    // Switching from custom TSX layout back to built-in `Top / Bottom` resets `active_id`.
    assert!(tree.press_label(core, labels.switcher_lbl));
    assert!(tree.press_label(core, labels.tb_lbl));
    assert!(find_layout_labels(tree, labels.tb_lbl).is_empty());
    assert!(tree.has_text("ACTIVE_ID|"));
    assert!(!labels.has_sidebar_toggle(tree));
    assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));

    // Restore built-in `Split` before re-selecting `Focus QA` so fallback restores sidebar.
    assert!(tree.press_label(core, labels.switcher_lbl));
    assert!(tree.press_label(core, labels.split_lbl));
    assert!(find_layout_labels(tree, labels.split_lbl).is_empty());
    assert!(tree.has_text("ACTIVE_ID|"));
    assert!(labels.has_sidebar_toggle(tree));

    assert!(tree.press_label(core, labels.switcher_lbl));
    let focus_id = *find_layout_labels(tree, "Focus QA")
        .last()
        .expect("Focus QA menu item inside More popover");
    assert!(tree.press_node(core, focus_id));
    assert!(tree.has_text("ACTIVE_ID|focus"));
}

fn assert_custom_layout_editor_and_fallback(
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    tree: &mut HeadlessTree,
    layouts_dir: &std::path::Path,
    labels: &TsxLayoutLabels,
) {
    // 2. Open editor via Settings "New", type `minimal` ID, load `minimal.tsx` without sidebar, validate + save.
    assert!(tree.press_text(core, labels.new_lbl));
    let input_id = tree
        .live_node_ids()
        .into_iter()
        .find(|id| {
            tree.kinds.get(id) == Some(&ViewKind::Input)
                && tree.labels.get(id).and_then(|l| l.as_deref()) == Some(labels.id_lbl)
        })
        .expect("layout id input mounted");
    tree.set_input_text(core, input_id, EventKind::ChangeText, "minimal", 1);
    assert!(tree.press_text(core, "FILL_MINIMAL_TSX"));
    assert!(tree.press_text(core, labels.validate_lbl));
    assert!(tree.has_text_containing("Minimal QA"));
    assert!(tree.press_text(core, labels.save_lbl));

    assert!(layouts_dir.join("minimal.tsx").exists());
    assert!(layouts_dir.join("zniff-layout.d.ts").exists());
    assert!(
        !labels.has_sidebar_toggle(tree),
        "minimal layout has no sidebar"
    );
    assert!(tree.has_text("FOOTER_BOTTOM_SLOT"));

    // 3. Switch to `broken.tsx` via More popover -> falls back to built-in Split + banner -> Use built-in clears it.
    assert!(tree.press_label(core, labels.switcher_lbl));
    let broken_id = *find_layout_labels(tree, "broken")
        .last()
        .expect("broken menu item inside More popover");
    assert!(tree.press_node(core, broken_id));
    assert!(find_layout_labels(tree, labels.tb_lbl).is_empty());
    assert!(
        tree.has_text_containing(labels.err_prefix),
        "expected error banner `{}`; texts={:?}",
        labels.err_prefix,
        tree.all_live_texts()
    );
    assert!(labels.has_sidebar_toggle(tree));
    assert!(tree.press_text(core, labels.fallback_lbl));
    assert!(!tree.has_text_containing(labels.err_prefix));

    // 4. Two-click 3.5s delete confirmation for `minimal`: first click arms without deleting, second deletes.
    assert!(tree.has_text("Minimal QA"));
    assert!(tree.press_text(core, labels.del_lbl));
    assert!(tree.has_text(labels.confirm_del_lbl));
    assert!(layouts_dir.join("minimal.tsx").exists());
    assert!(tree.press_text(core, labels.confirm_del_lbl));
    assert!(!layouts_dir.join("minimal.tsx").exists());
}

#[test]
fn custom_tsx_layout_switch_editor_save_and_error_fallback_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (layouts_dir, _guard) = write_test_layout_fixtures();
        let labels = TsxLayoutLabels::for_lang(lang);
        let (mut core, mut tree) =
            mount_desktop::<CustomTsxLayoutHarness>(Size::new(px(1200.0), px(760.0)));

        assert_custom_layout_switching(&mut core, &mut tree, &labels);
        assert_custom_layout_editor_and_fallback(&mut core, &mut tree, &layouts_dir, &labels);
    }
}
