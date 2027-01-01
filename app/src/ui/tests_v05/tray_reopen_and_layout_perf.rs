use super::*;
use std::cell::Cell;
type TrayIdTriplet = Rc<Cell<(u64, u64, u64)>>;

thread_local! {
    static REAL_FLOW_TEST_RT: std::cell::RefCell<Option<AppRuntime>> =
        const { std::cell::RefCell::new(None) };
    static REAL_FLOW_TEST_IDS: std::cell::RefCell<Option<TrayIdTriplet>> =
        const { std::cell::RefCell::new(None) };
}

fn record_real_flow_for(controls: &Controls, host: &str, path: &str) -> u64 {
    let id = controls.hub.with_session(|session| {
        let id = session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "GET".into(),
            host: host.into(),
            path: path.into(),
            url: format!("https://{host}{path}"),
            request_headers: Vec::new(),
        });
        session.set_response(
            id,
            200,
            vec![("content-type".into(), "application/json".into())],
            None,
        );
        session.mark_finished(id);
        id
    });
    controls.hub.touch();
    id
}

struct RealFlowTickTargets {
    columns: Signal<ListColumns>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filtered_stats: Signal<session::FilteredStats>,
    facets: Signal<session::SessionFacets>,
    session_tabs_sig: Signal<Vec<TabSummary>>,
    active_tab_sig: Signal<u64>,
}

fn real_flow_tick_button(
    lang: Lang,
    rt: AppRuntime,
    shown: Shown,
    profiles: ProfileSignals,
    targets: RealFlowTickTargets,
) -> impl IntoElement {
    let controls = rt.controls.clone();
    button()
        .on_press(move |_: &()| {
            let mut c = RowCache::new(lang);
            let next = compute_workspace_initial_snapshot(
                &rt,
                targets.columns.get_untracked(),
                lang,
                &mut c,
            );
            targets.rows.set(next.rows);
            profiles.hidden_non_http.set(next.hidden_non_http);
            targets.filtered_stats.set(next.filtered_stats);
            targets.facets.set(next.facets);
            targets.session_tabs_sig.set(next.session_tabs);
            targets.active_tab_sig.set(next.active_tab);
            if next.selected.is_some() {
                publish_detail_for_controls(&shown, &controls, next.selected, lang, next.baseline);
            }
        })
        .child(text("SIMULATE_SAME_SESSION_TICK"))
}

fn workspace_with_real_flow_list(rt: AppRuntime) -> impl IntoElement {
    let controls = rt.controls.clone();
    let lang = ui_lang(rt.langs);
    let saved = saved_config();
    let (filter, filter_enabled, list_filter) = (rt.filter, rt.filter_enabled, rt.list_filter);
    let initial_primary = if filter_enabled.get_untracked() {
        filter.get_untracked()
    } else {
        String::new()
    };
    let initial_effective =
        session::combine_filters(&initial_primary, &list_filter.get_untracked());
    let effective_filter = signal(initial_effective);
    effect(move || {
        let primary = if filter_enabled.get() {
            filter.get()
        } else {
            String::new()
        };
        effective_filter.set(session::combine_filters(&primary, &list_filter.get()));
    });
    let (selected, baseline, sort) = (rt.selected, rt.baseline, rt.sort);
    let columns = signal(ListColumns::from_config(&saved));
    let mut cache = RowCache::new(lang);
    let snap = compute_workspace_initial_snapshot(&rt, columns.get_untracked(), lang, &mut cache);
    let rows = signal(snap.rows);
    let filtered_stats = signal(snap.filtered_stats);
    let facets = signal(snap.facets);
    let session_tabs_sig = signal(snap.session_tabs);
    let active_tab_sig = signal(snap.active_tab);
    let shown = make_shown("", None, "");
    shown.phase.set(Phase::Empty);
    if snap.selected.is_some() {
        publish_detail_for_controls(&shown, &controls, snap.selected, lang, snap.baseline);
    } else {
        clear_shown(shown);
    }

    let mut profiles = make_profiles();
    profiles.filter = filter;
    profiles.filter_enabled = filter_enabled;
    profiles.show_non_http = rt.show_non_http;
    profiles.hidden_non_http = signal(snap.hidden_non_http);
    profiles.show_tray = rt.show_tray;
    profiles.minimize_to_tray = rt.minimize_to_tray;
    profiles.list_width = signal(660.0);
    let (compose, seq_builder) = (make_compose(), make_seq_builder());

    let _ = provide_popover_dismiss();
    provide_context(signal(snap.filter_catalog));
    provide_context(profiles);
    provide_context(SessionTabBarProps {
        tabs: session_tabs_sig,
        active_tab: active_tab_sig,
        controls: controls.clone(),
        selected,
        baseline,
        compose,
        seq_builder,
    });
    let tick_targets = RealFlowTickTargets {
        columns,
        rows,
        filtered_stats,
        facets,
        session_tabs_sig,
        active_tab_sig,
    };
    view()
        .flex_1()
        .w(px(1200.0))
        .h(px(760.0))
        .flex_col()
        .child(real_flow_tick_button(lang, rt, shown, profiles, tick_targets))
        .child(text(move || {
            format!(
                "DIRTY_STATE|filter={}|enabled={}|list={}|selected={:?}|sort={:?}|tab={}|total={}|shown_url={}",
                filter.get(),
                filter_enabled.get(),
                list_filter.get(),
                selected.get(),
                sort.get(),
                active_tab_sig.get(),
                filtered_stats.get().total_count,
                shown.url.get(),
            )
        }))
        .child(flow_list(
            rows,
            facets,
            signal(false),
            selected,
            signal(snap.paused),
            compose,
            make_empty_filter_state(
                effective_filter,
                filter,
                filter_enabled,
                list_filter,
                signal(snap.empty_diagnosis),
                signal(false),
            ),
            profiles,
            columns,
            sort,
            controls,
            shown,
            baseline,
            element_ref(),
            Rc::new(|| {}),
        ))
}

fn make_tray_test_runtime(
    lang: Lang,
    controls: Arc<Controls>,
    ui_cfg: config::Config,
) -> AppRuntime {
    let now = clock::now();
    AppRuntime {
        controls,
        langs: signal(Some(lang)),
        show_tray: signal(ui_cfg.show_tray),
        minimize_to_tray: signal(ui_cfg.minimize_to_tray),
        main_open: signal(true),
        show_non_http: signal(ui_cfg.show_non_http),
        filter: signal(ui_cfg.filter),
        filter_enabled: signal(true),
        list_filter: signal(String::new()),
        selected: signal(None),
        baseline: signal(None),
        sort: signal(None),
        main_win: signal(None),
        last_placement: stored(None),
        has_mounted_once: stored(false),
        running: signal(true),
        listen: signal("127.0.0.1:8877".into()),
        use_system_proxy: signal(false),
        about_open: signal(false),
        settings_open: signal(false),
        scripts_open: signal(false),
        watch_rules: signal(Vec::new()),
        watch_eval: signal(crate::watch::WatchEvaluation::default()),
        watch_tracker: stored(crate::watch::WatchTracker::default()),
        seen_watch_rules: stored(Vec::new()),
        seen_watch_gen: stored(u64::MAX),
        spill_gc_at: stored(now),
        update_probe_at: stored(now),
        tray_clear_rev: signal(0),
        cached_active_layout: stored(None),
    }
}

fn real_flow_tray_test_actions(rt: AppRuntime, id2: u64) -> impl IntoElement {
    let (rt_dirty, rt_pending, rt_show, rt_clear, rt_import, rt_evict) = (
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt,
    );
    view()
        .child(
            button()
                .on_press(move |_: &()| {
                    rt_dirty.filter_enabled.set(false);
                    rt_dirty.list_filter.set("vicanso".into());
                    rt_dirty.selected.set(Some(id2));
                    rt_dirty.sort.set(Some(ListSort {
                        column: ListColumn::Id,
                        desc: true,
                    }));
                })
                .child(text("APPLY_DIRTY_STATE")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    rt_pending.filter.set("host:sub.vicanso.dev".into());
                    close_main_window_to_tray(&rt_pending);
                })
                .child(text("CLOSE_WITH_PENDING_FILTER")),
        )
        .child(
            button()
                .on_press(move |_: &()| reveal_main_window(rt_show.main_win, rt_show.main_open))
                .child(text("TRAY_SHOW")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    if clear_captured_session(&rt_clear.controls) {
                        clear_runtime_selection(&rt_clear);
                        rt_clear
                            .tray_clear_rev
                            .set(rt_clear.tray_clear_rev.get_untracked().wrapping_add(1));
                    }
                })
                .child(text("TRAY_CLEAR")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    let (mut sess, _) = build_imported_session(Vec::new());
                    let imp_id = sess.open(crate::session::FlowDraft {
                        protocol: crate::session::Protocol::Http11,
                        method: "POST".into(),
                        host: "import.vicanso.dev".into(),
                        path: "/v1/imported-item".into(),
                        url: "https://import.vicanso.dev/v1/imported-item".into(),
                        request_headers: Vec::new(),
                    });
                    sess.set_response(imp_id, 201, Vec::new(), None);
                    sess.mark_finished(imp_id);
                    rt_import
                        .controls
                        .session_tabs
                        .lock()
                        .unwrap()
                        .open_session("vicanso-import.har".into(), sess)
                        .unwrap();
                    rt_import.selected.set(Some(imp_id));
                    rt_import.filter_enabled.set(false);
                    rt_import.list_filter.set(String::new());
                })
                .child(text("OPEN_IMPORTED_AND_SELECT")),
        )
        .child(
            button()
                .on_press(move |_: &()| rt_evict.selected.set(Some(999_999)))
                .child(text("SET_EVICTED_SELECTION")),
        )
}

#[component]
fn RealFlowListTrayHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("tray-real-flow-list");
    save_config(|cfg| {
        cfg.filter = "host:api.vicanso.dev".into();
        cfg.show_tray = true;
        cfg.minimize_to_tray = true;
    })
    .expect("save initial test config");

    let id1 = record_real_flow_for(&controls, "api.vicanso.dev", "/v1/before-api");
    let id2 = record_real_flow_for(&controls, "other.vicanso.dev", "/v1/before-other");
    REAL_FLOW_TEST_IDS
        .with(|slot| *slot.borrow_mut() = Some(Rc::new(Cell::new((id1, id2, 0_u64)))));

    let rt = make_tray_test_runtime(lang, controls, saved_config());
    REAL_FLOW_TEST_RT.with(|slot| *slot.borrow_mut() = Some(rt.clone()));
    let (rt_change, rt_close, rt_content, rt_actions, root_rt) =
        (rt.clone(), rt.clone(), rt.clone(), rt.clone(), rt);

    view()
        .w(px(1200.0))
        .h(px(760.0))
        .child(
            nsh_core::element::desktop::window()
                .id("main")
                .open(root_rt.main_open)
                .on_open_change(move |ev| on_main_window_open_change(&rt_change, ev.open))
                .on_close_press(move |_| close_main_window_to_tray(&rt_close))
                .content(move || {
                    rt_content
                        .main_win
                        .set(Some(nsh_core::element::desktop::current_window()));
                    workspace_with_real_flow_list(rt_content.clone())
                }),
        )
        .child(real_flow_tray_test_actions(rt_actions, id2))
        .child(text(move || {
            format!(
                "ROOT_VIS|open={}|selected={:?}",
                root_rt.main_open.get(),
                root_rt.selected.get()
            )
        }))
}

#[test]
fn tray_close_reopen_restores_real_flow_table_and_dirty_filter_state() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<RealFlowListTrayHarness>(Size::new(px(1200.0), px(760.0)));
        let rt = REAL_FLOW_TEST_RT.with(|s| s.borrow().clone()).expect("rt");
        let (_id1, id2, _) = REAL_FLOW_TEST_IDS
            .with(|s| s.borrow().clone())
            .expect("ids")
            .get();

        assert!(
            tree.has_text_containing("/v1/before-api")
                && !tree.has_text_containing("/v1/before-other")
        );
        assert!(
            tree.press_text(&mut core, "APPLY_DIRTY_STATE")
                && tree.press_text(&mut core, "SIMULATE_SAME_SESSION_TICK")
        );
        assert!(
            tree.has_text_containing("/v1/before-api")
                && tree.has_text_containing("/v1/before-other")
        );
        assert!(tree.has_text_containing(&format!(
            "DIRTY_STATE|filter=host:api.vicanso.dev|enabled=false|list=vicanso|selected=Some({id2})"
        )));

        tree.send_close_press(&mut core, "main window modal");
        assert!(tree.has_text_containing("ROOT_VIS|open=false"));
        assert!(
            !tree.has_text_containing("/v1/before-api")
                && !tree.has_text_containing("/v1/before-other")
        );

        let _id3 =
            record_real_flow_for(&rt.controls, "other.vicanso.dev", "/v1/while-closed-other");
        assert!(
            tree.press_text(&mut core, "TRAY_SHOW")
                && tree.has_text_containing("ROOT_VIS|open=true")
        );
        assert!(
            tree.has_text_containing("/v1/before-api")
                && tree.has_text_containing("/v1/while-closed-other")
        );
        assert!(tree.has_text_containing(&format!(
            "DIRTY_STATE|filter=host:api.vicanso.dev|enabled=false|list=vicanso|selected=Some({id2})|sort=Some(ListSort {{ column: Id, desc: true }})|tab=0|total=3|shown_url=https://other.vicanso.dev/v1/before-other"
        )));

        assert!(tree.press_text(&mut core, "SIMULATE_SAME_SESSION_TICK"));
        assert!(tree.has_text_containing(&format!(
            "DIRTY_STATE|filter=host:api.vicanso.dev|enabled=false|list=vicanso|selected=Some({id2})"
        )));
        assert!(tree.press_text(&mut core, "CLOSE_WITH_PENDING_FILTER"));
        assert_eq!(saved_config().filter, "host:sub.vicanso.dev");

        assert!(
            tree.press_text(&mut core, "TRAY_SHOW")
                && tree.press_text(&mut core, "OPEN_IMPORTED_AND_SELECT")
        );
        tree.send_close_press(&mut core, "reopened main window modal");
        assert!(tree.press_text(&mut core, "TRAY_SHOW"));
        assert!(
            tree.has_text_containing("/v1/imported-item")
                && tree
                    .has_text_containing("shown_url=https://import.vicanso.dev/v1/imported-item")
        );

        rt.controls
            .session_tabs
            .lock()
            .unwrap()
            .switch_to(LIVE_TAB_ID);
        assert!(
            tree.press_text(&mut core, "TRAY_CLEAR")
                && tree.press_text(&mut core, "SET_EVICTED_SELECTION")
        );
        tree.send_close_press(&mut core, "reopened main window modal 3");
        let _id4 = record_real_flow_for(&rt.controls, "sub.vicanso.dev", "/v1/fresh-after-clear");
        assert!(tree.press_text(&mut core, "TRAY_SHOW"));
        assert!(
            tree.has_text_containing("/v1/fresh-after-clear")
                && tree.has_text_containing("selected=None")
        );

        REAL_FLOW_TEST_RT.with(|s| *s.borrow_mut() = None);
        REAL_FLOW_TEST_IDS.with(|s| *s.borrow_mut() = None);
    }
}

#[test]
fn built_in_layout_skips_disk_scan_until_switcher_opened() {
    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            set_test_layout_data_dir(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "zniff-v05-lazy-layouts-{}-{}",
        std::process::id(),
        TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let layouts_dir = dir.join("layouts");
    std::fs::create_dir_all(&layouts_dir).unwrap();
    std::fs::write(
        layouts_dir.join("lazy_focus.tsx"),
        r#"import { Layout, Row, Pane } from "zniff/layout";
export default () => (
  <Layout name="Lazy Focus" footer="bottom">
    <Row>
      <Pane name="flow_list" size="45%" />
      <Pane name="detail" size="1fr" />
    </Row>
  </Layout>
);
"#,
    )
    .unwrap();
    let _guard = TempDirGuard(dir.clone());
    set_test_layout_data_dir(Some(dir));

    #[component]
    fn LazySwitcherHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let controls = make_controls("lazy-switcher");
        let profiles = make_profiles();
        let layout_ui = init_layout_ui_state(
            "",
            &std::collections::BTreeMap::new(),
            profiles.layout_mode.get_untracked(),
        );
        provide_context(profiles);
        provide_context(layout_ui);
        let _ = provide_popover_dismiss();
        let more_open = signal(false);
        view()
            .w(px(1200.0))
            .h(px(760.0))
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
                        menu_layout_section(more_open, profiles, controls),
                    )),
            )
            .child(text(move || {
                format!(
                    "LAZY_STATE|loaded={}|count={}",
                    layout_ui.layouts_loaded.get(),
                    layout_ui.custom_layouts.with(Vec::len),
                )
            }))
    }

    let (mut core, mut tree) = mount::<LazySwitcherHarness>(Size::new(px(1200.0), px(760.0)));

    // Built-in boot must NOT touch `zniff-layout.d.ts` or scan `layouts/`.
    assert!(!layouts_dir.join("zniff-layout.d.ts").exists());
    assert!(tree.has_text("LAZY_STATE|loaded=false|count=0"));

    // Opening the More popover lazily loads custom layouts and generates `.d.ts`.
    assert!(tree.press_label(&mut core, "More"));
    assert!(tree.has_text("LAZY_STATE|loaded=true|count=1"));
    assert!(layouts_dir.join("zniff-layout.d.ts").exists());
    assert!(tree.has_text("Lazy Focus"));
}

#[test]
fn custom_layout_size_only_change_preserves_mounted_flow_list_and_selection() {
    use crate::layout_spec::{FooterDock, LayoutNode, LayoutSize, LayoutSpec, ViewModule};

    thread_local! {
        static MOUNT_COUNT: Cell<u32> = const { Cell::new(0) };
    }
    MOUNT_COUNT.set(0);

    #[component]
    fn SizeOnlyPreserveHarness() -> impl IntoElement {
        provide_base_contexts(Lang::En);
        let controls = make_controls("size-only-preserve");
        let profiles = make_profiles();
        let selected = signal(Some(77_u64));
        let workspace_ref = element_ref();
        provide_context(SidebarLayoutRef(workspace_ref));

        let initial_spec = LayoutSpec {
            name: "Size Test".into(),
            footer: FooterDock::Bottom,
            root: LayoutNode::row(vec![
                LayoutNode::pane(ViewModule::FlowList, LayoutSize::Percent(45.0)),
                LayoutNode::pane(ViewModule::Detail, LayoutSize::Fr(1.0)),
            ]),
        };
        let active_spec = signal(initial_spec);
        let host = WorkspaceLayoutHost {
            workspace_ref,
            profiles,
            list_width: profiles.list_width,
            controls,
            pane_overrides: signal(std::collections::BTreeMap::new()),
            on_save_pane_size: Rc::new(|_, _| {}),
            modules: WorkspaceModules {
                sidebar: Rc::new(|| view().child(text("SIDEBAR")).into_element()),
                flow_list: Rc::new(move || {
                    MOUNT_COUNT.set(MOUNT_COUNT.get() + 1);
                    view()
                        .child(text("FLOW_LIST_MOUNTED"))
                        .child(text(move || format!("SEL={:?}", selected.get())))
                        .into_element()
                }),
                detail: Rc::new(|| view().child(text("DETAIL_PANE")).into_element()),
                summary: Rc::new(|| view().child(text("SUMMARY_PANE")).into_element()),
            },
        };

        view()
            .w(px(1200.0))
            .h(px(760.0))
            .flex_col()
            .child(
                button()
                    .on_press(move |_: &()| {
                        // A -> A': same Row topology, only percentage width changes.
                        active_spec.set(LayoutSpec {
                            name: "Size Test".into(),
                            footer: FooterDock::Bottom,
                            root: LayoutNode::row(vec![
                                LayoutNode::pane(ViewModule::FlowList, LayoutSize::Percent(58.0)),
                                LayoutNode::pane(ViewModule::Detail, LayoutSize::Fr(1.0)),
                            ]),
                        });
                    })
                    .child(text("RESIZE_PANE_ONLY")),
            )
            .child(
                button()
                    .on_press(move |_: &()| {
                        // A -> B: topology flips from Row to Col.
                        active_spec.set(LayoutSpec {
                            name: "Size Test".into(),
                            footer: FooterDock::Bottom,
                            root: LayoutNode::col(vec![
                                LayoutNode::pane(ViewModule::FlowList, LayoutSize::Percent(50.0)),
                                LayoutNode::pane(ViewModule::Detail, LayoutSize::Fr(1.0)),
                            ]),
                        });
                    })
                    .child(text("FLIP_TOPOLOGY_COL")),
            )
            .child(render_workspace_layout(active_spec, host))
    }

    let (mut core, mut tree) = mount::<SizeOnlyPreserveHarness>(Size::new(px(1200.0), px(760.0)));
    assert_eq!(MOUNT_COUNT.get(), 1);
    assert!(tree.has_text("FLOW_LIST_MOUNTED"));
    assert!(tree.has_text("SEL=Some(77)"));

    // Size-only change must NOT unmount/remount flow_list.
    assert!(tree.press_text(&mut core, "RESIZE_PANE_ONLY"));
    assert_eq!(
        MOUNT_COUNT.get(),
        1,
        "size-only layout change must preserve mounted flow_list without rebuild"
    );
    assert!(tree.has_text("SEL=Some(77)"));

    // Topology change rebuilds cleanly once while keeping shared selection intact.
    assert!(tree.press_text(&mut core, "FLIP_TOPOLOGY_COL"));
    assert_eq!(MOUNT_COUNT.get(), 2);
    assert!(tree.has_text("SEL=Some(77)"));
}
