use super::*;

#[test]
fn neighbor_steps_the_filtered_ids_and_clamps() {
    assert_eq!(super::neighbor(&[], None, 1), None);
    assert_eq!(super::neighbor(&[], Some(1), -1), None);
    assert_eq!(super::neighbor(&[2, 4, 9], None, 1), Some(2));
    assert_eq!(super::neighbor(&[2, 4, 9], None, -1), Some(9));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(4), 1), Some(9));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(4), -1), Some(2));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(2), -1), Some(2));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(9), 1), Some(9));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(7), 1), Some(2));
    assert_eq!(super::neighbor(&[2, 4, 9], Some(7), -1), Some(9));
}

#[test]
fn flow_count_shows_total_or_filtered_over_total() {
    assert_eq!(super::flow_count_text(0, 0, false), "0");
    assert_eq!(super::flow_count_text(4, 4, false), "4");
    assert_eq!(super::flow_count_text(2, 9, true), "2 / 9");
    assert_eq!(super::flow_count_text(1435, 12545, true), "1,435 / 12,545");
    assert_eq!(super::flow_count_text(0, 12545, false), "12,545");
}

#[test]
fn failed_rows_show_err_and_the_short_reason() {
    assert_eq!(super::list_status(Some(304), false), "304");
    assert_eq!(super::list_status(None, false), "—");
    assert_eq!(super::list_status(None, true), "ERR");
    assert_eq!(super::list_status(Some(502), true), "502");
    assert_eq!(
        super::list_path("/index", None, false, super::Lang::Zh),
        "/index"
    );
    assert_eq!(
        super::list_path("/get?env=staging&ts=1", None, false, super::Lang::Zh),
        "/get"
    );
    assert_eq!(
        super::list_url(
            "https://httpbin.org/get?env=staging&ts=1",
            "/get?env=staging&ts=1",
            None,
            false,
            super::Lang::Zh,
        ),
        "https://httpbin.org/get?env=staging&ts=1"
    );
    assert_eq!(
        super::list_url("", "/get?env=staging&ts=1", None, false, super::Lang::Zh),
        "/get?env=staging&ts=1"
    );
    assert_eq!(
        super::list_path("/", Some("证书被拒绝"), true, super::Lang::Zh),
        "/ · 证书被拒绝"
    );
    assert_eq!(
        super::list_path(":443", Some("证书被拒绝"), true, super::Lang::En),
        ":443 · Certificate rejected"
    );
    assert_eq!(
        super::list_host_path(
            "api.vicanso.dev",
            "/v1/fail?x=1",
            Some("证书被拒绝"),
            true,
            super::Lang::En
        ),
        "api.vicanso.dev/v1/fail · Certificate rejected"
    );
    assert_eq!(super::list_path("/", None, true, super::Lang::En), "/");
}

#[test]
fn parse_status_code_accepts_three_digit_codes_and_reason_phrases() {
    assert_eq!(super::parse_status_code("201"), Some(201));
    assert_eq!(super::parse_status_code(" 201 Created "), Some(201));
    assert_eq!(super::parse_status_code("99"), None);
    assert_eq!(super::parse_status_code("600"), None);
    assert_eq!(super::parse_status_code(""), None);
}

#[test]
fn should_reveal_selected_row_detects_out_of_viewport_rows() {
    let mut visible = DataTableRange::default();
    visible.start = 5;
    visible.end = 15;

    assert!(super::should_reveal_selected_row(0, visible));
    assert!(super::should_reveal_selected_row(4, visible));
    assert!(!super::should_reveal_selected_row(5, visible));
    assert!(!super::should_reveal_selected_row(10, visible));
    assert!(!super::should_reveal_selected_row(14, visible));
    assert!(super::should_reveal_selected_row(15, visible));
    assert!(super::should_reveal_selected_row(30, visible));

    // Empty / uninitialized range should always allow reveal.
    let empty = DataTableRange::default();
    assert!(super::should_reveal_selected_row(0, empty));
}

#[test]
fn keyboard_step_selected_auto_scrolls_row_into_viewport() {
    use crate::i18n::Lang;

    fn sample_rows(count: u64) -> Vec<Arc<super::RowLine>> {
        (1..=count)
            .map(|id| {
                Arc::new(super::RowLine {
                    client_ip: "—".into(),
                    protocol: "HTTP/2".into(),
                    ..super::tests_v05::make_row(id, "api.local", &format!("/item/{id}"))
                })
            })
            .collect()
    }

    #[component]
    fn FlowTableScrollHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        let rows = signal(sample_rows(30));
        let selected = signal(Some(30_u64));
        let baseline = signal(None::<u64>);
        let compose = super::tests_v05::make_compose();
        let columns = signal(super::ListColumns::from_config(
            &crate::config::Config::default(),
        ));
        let sort = signal(None::<super::ListSort>);
        let controls = make_test_controls("d3-scroll");
        let empty_state = super::tests_v05::make_empty_filter_state(
            signal(String::new()),
            signal(String::new()),
            signal(true),
            signal(String::new()),
            signal(super::EmptyFilterDiagnosis::default()),
            signal(false),
        );
        let table_layout = super::FlowTableLayout {
            mode: signal(crate::config::LayoutMode::Split),
            list_width: signal(crate::config::LIST_WIDTH_DEFAULT as f32),
            sidebar_width: signal(crate::config::SIDEBAR_WIDTH_DEFAULT as f32),
            sidebar_collapsed: signal(false),
            slot_width: None,
        };
        let picked = signal(None::<u64>);
        let menu_open = signal(false);
        let header_menu = signal(false);
        let menu_at = signal(Point::<Points>::default());

        let step = signal(0_u8);
        view()
            .w(px(640.0))
            .h(px(170.0))
            .on_press(move || {
                let next = step.get() + 1;
                step.set(next);
                match next {
                    1 => {
                        // Step up 25 times from row 30 to row 5 (well above the ~4-row bottom viewport).
                        for _ in 0..25 {
                            super::step_selected(rows, selected, compose, -1);
                        }
                    }
                    _ => {
                        // Step back down 20 times from row 5 to row 25 (well below the top viewport).
                        for _ in 0..20 {
                            super::step_selected(rows, selected, compose, 1);
                        }
                    }
                }
            })
            .child(super::flow_table(
                rows,
                selected,
                baseline,
                compose,
                columns,
                sort,
                controls,
                empty_state,
                table_layout,
                picked,
                menu_open,
                header_menu,
                menu_at,
            ))
    }

    let (mut core, mut tree) =
        mount_headless_component::<FlowTableScrollHarness>(Size::new(px(640.0), px(170.0)));
    assert!(
        tree.collect_live_texts(2)
            .iter()
            .any(|t| t.contains("/item/30")),
        "initial auto-follow viewport should render row 30"
    );

    // Step 1: navigate up to row 5 -> viewport auto-scrolls so /item/5 is rendered.
    tree.press_node(&mut core, 2);
    let after_up = tree.collect_live_texts(2);
    assert!(
        after_up.iter().any(|t| t.contains("/item/5")),
        "expected /item/5 in viewport after stepping up, got: {after_up:?}"
    );

    // Step 2: navigate back down to row 25 -> viewport auto-scrolls so /item/25 is rendered.
    tree.press_node(&mut core, 2);
    let after_down = tree.collect_live_texts(2);
    assert!(
        after_down.iter().any(|t| t.contains("/item/25")),
        "expected /item/25 in viewport after stepping down, got: {after_down:?}"
    );
}

#[test]
fn data_table_selection_clears_when_selected_becomes_none() {
    assert_eq!(
        super::table_selection_for_row(Some(2)).and_then(|s| s.row),
        Some(2)
    );
    let cleared = super::table_selection_for_row(None).expect("controlled empty selection");
    assert!(cleared.row.is_none());
    assert!(cleared.column.is_none());

    #[component]
    fn DataTableSelectionHarness() -> impl IntoElement {
        let selected_row = signal(Some(1_usize));
        let step = signal(0_u8);
        let readout = signal(String::new());
        let table = component_ref::<super::DataTable>();
        view()
            .w(px(320.0))
            .h(px(160.0))
            .on_press(move || {
                let cur = step.get();
                step.set(cur + 1);
                let sel_row = table
                    .api::<super::DataTableApi>()
                    .and_then(|api| api.selection())
                    .and_then(|sel| sel.row);
                match cur {
                    0 => {
                        readout.set(format!("before={sel_row:?}"));
                        selected_row.set(None);
                    }
                    _ => {
                        readout.set(format!("after={sel_row:?}"));
                    }
                }
            })
            .child(text(move || readout.get()))
            .child(
                super::data_table()
                    .component_ref(&table)
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .columns(|| {
                        let mut col = super::DataTableColumn::default();
                        col.key = "id".into();
                        col.width = Some(px(120.0));
                        vec![col]
                    })
                    .data(super::DataTableRows::default())
                    .row_count(|| Some(3))
                    .row_height(|| px(32.0))
                    .header_height(px(28.0))
                    .row_header(false)
                    .column_selectable(false)
                    .cell_selectable(false)
                    .selection(move || super::table_selection_for_row(selected_row.get()))
                    .render_cell(|cell: &super::DataTableCell| {
                        text(format!("row-{}", cell.row)).into_element()
                    }),
            )
    }

    let (mut core, mut tree) =
        mount_headless_component::<DataTableSelectionHarness>(Size::new(px(320.0), px(160.0)));

    tree.press_node(&mut core, 2);
    let before = tree.collect_live_texts(2);
    assert!(
        before.iter().any(|t| t == "before=Some(1)"),
        "expected initial table selection Some(1), got: {before:?}"
    );

    tree.press_node(&mut core, 2);
    let after = tree.collect_live_texts(2);
    assert!(
        after.iter().any(|t| t == "after=None"),
        "expected cleared table selection None, got: {after:?}"
    );
}

#[test]
fn apply_non_http_visibility_filters_only_tcp_and_tls_and_recomputes_gap() {
    use std::time::{Duration, UNIX_EPOCH};

    let mut session = crate::session::Session::default();
    let t1 = UNIX_EPOCH + Duration::from_secs(10);
    let t2 = UNIX_EPOCH + Duration::from_secs(20);
    let t3 = UNIX_EPOCH + Duration::from_secs(30);
    let t4 = UNIX_EPOCH + Duration::from_secs(40);

    let id_http = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/ok".into(),
        url: "https://api.vicanso.dev/ok".into(),
        request_headers: vec![],
    });
    session.set_started(id_http, t1);

    let id_tcp = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Tunnel,
        method: "TCP".into(),
        host: "tcp.vicanso.dev".into(),
        path: ":9000".into(),
        url: "tcp.vicanso.dev:9000".into(),
        request_headers: vec![],
    });
    session.set_started(id_tcp, t2);

    let id_tls = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Tunnel,
        method: "TLS".into(),
        host: "tls.vicanso.dev".into(),
        path: ":8443".into(),
        url: "tls.vicanso.dev:8443".into(),
        request_headers: vec![],
    });
    session.set_started(id_tls, t3);

    let id_bypass = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Tunnel,
        method: "CONNECT".into(),
        host: "bypass.vicanso.dev".into(),
        path: ":443".into(),
        url: "bypass.vicanso.dev:443".into(),
        request_headers: vec![],
    });
    session.set_started(id_bypass, t4);

    let raw = session.matching_with_previous_start("");
    assert_eq!(raw.len(), 4);

    let (hidden_list, hidden_count) =
        super::apply_non_http_visibility(&session, raw.clone(), false);
    assert_eq!(hidden_count, 2);
    assert_eq!(hidden_list, vec![(id_http, None), (id_bypass, Some(t1))]);

    let (shown_list, shown_hidden) = super::apply_non_http_visibility(&session, raw.clone(), true);
    assert_eq!(shown_hidden, 0);
    assert_eq!(shown_list, raw);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn project_runtime_list_single_pass_filters_non_http_and_keeps_primary_facets() {
    use super::tests_v05::TempCleanup;

    #[component]
    fn ProjSinglePassHarness() -> impl IntoElement {
        let _ctx = super::tests_v05::provide_base_contexts(Lang::En);
        let controls = make_test_controls("proj-single-pass");
        let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
        controls.hub.with_session(|s| {
            let h1 = s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Http11,
                method: "GET".into(),
                host: "api.vicanso.dev".into(),
                path: "/v1/ok".into(),
                url: "https://api.vicanso.dev/v1/ok".into(),
                request_headers: vec![("User-Agent".into(), "curl/8.0".into())],
            });
            s.set_response(h1, 200, vec![], Some(crate::session::Protocol::Http11));
            let _ = s.begin_finish(h1, crate::clock::now());

            let h2 = s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Http11,
                method: "POST".into(),
                host: "api.vicanso.dev".into(),
                path: "/v1/fail".into(),
                url: "https://api.vicanso.dev/v1/fail".into(),
                request_headers: vec![("User-Agent".into(), "curl/8.0".into())],
            });
            s.set_response(h2, 502, vec![], Some(crate::session::Protocol::Http11));
            let _ = s.begin_finish(h2, crate::clock::now());

            let t1 = s.open(crate::session::FlowDraft {
                protocol: crate::session::Protocol::Tunnel,
                method: "TCP".into(),
                host: "api.vicanso.dev".into(),
                path: "api.vicanso.dev:9000".into(),
                url: "tcp://api.vicanso.dev:9000".into(),
                request_headers: vec![],
            });
            let _ = s.begin_finish(t1, crate::clock::now());
        });

        let rt = AppRuntime {
            controls,
            langs: signal(Some(Lang::En)),
            show_tray: signal(false),
            minimize_to_tray: signal(false),
            main_open: signal(true),
            show_non_http: signal(false),
            filter: signal("host:api.vicanso.dev".to_string()),
            filter_enabled: signal(true),
            list_filter: signal("status:200".to_string()),
            selected: signal(None),
            baseline: signal(None),
            sort: signal(None),
            #[cfg(not(target_arch = "wasm32"))]
            main_win: signal(None),
            #[cfg(not(target_arch = "wasm32"))]
            last_placement: stored(None),
            #[cfg(not(target_arch = "wasm32"))]
            has_mounted_once: stored(false),
            running: signal(false),
            listen: signal(String::new()),
            use_system_proxy: signal(false),
            about_open: signal(false),
            settings_open: signal(false),
            scripts_open: signal(false),
            watch_rules: signal(Vec::new()),
            watch_eval: signal(crate::watch::WatchEvaluation::default()),
            watch_tracker: stored(crate::watch::WatchTracker::default()),
            seen_watch_rules: stored(Vec::new()),
            seen_watch_gen: stored(u64::MAX),
            spill_gc_at: stored(crate::clock::now()),
            #[cfg(not(target_arch = "wasm32"))]
            update_probe_at: stored(crate::clock::now()),
            tray_clear_rev: signal(0),
            cached_active_layout: stored(None),
        };
        let eff = crate::session::combine_filters("host:api.vicanso.dev", "status:200");
        let mut cache = RowCache::new(Lang::En);
        let proj = project_runtime_list(
            &rt,
            &eff,
            (Lang::En, EffectivePathDisplay::HostAndPath),
            (true, true, true),
            &mut cache,
        );
        assert_eq!(proj.rows.len(), 1);
        assert_eq!(proj.rows[0].status, Some(200));
        assert_eq!(proj.hidden_non_http, 0);
        let stats = proj.stats.expect("stats");
        assert_eq!(stats.total_count, 1);
        let facets = proj.facets.expect("facets");
        assert_eq!(facets.domains[0].count, 2);

        // Without secondary filter, the tunnel connection is counted in hidden_non_http.
        rt.list_filter.set(String::new());
        let proj_primary = project_runtime_list(
            &rt,
            "host:api.vicanso.dev",
            (Lang::En, EffectivePathDisplay::HostAndPath),
            (true, true, true),
            &mut cache,
        );
        assert_eq!(proj_primary.rows.len(), 2);
        assert_eq!(proj_primary.hidden_non_http, 1);
        assert_eq!(proj_primary.stats.expect("stats").total_count, 2);

        view().w(px(100.0)).h(px(40.0)).child(text("PROJ_OK"))
    }

    let (_core, tree) =
        mount_headless_component::<ProjSinglePassHarness>(Size::new(px(100.0), px(40.0)));
    assert!(tree.has_text("PROJ_OK"));
}

#[test]
fn sync_locked_val_skips_redundant_writes_on_unchanged_values() {
    use std::cell::Cell;
    use std::rc::Rc;

    #[component]
    fn SyncLockedHarness() -> impl IntoElement {
        let slot = Arc::new(Mutex::new("initial".to_string()));
        let sig = signal("initial".to_string());
        let writes = Rc::new(Cell::new(0_usize));
        let writes_obs = Rc::clone(&writes);
        let tracked = computed(move || {
            let val = sig.get();
            let n = writes_obs.get() + 1;
            writes_obs.set(n);
            format!("{val}:{n}")
        });
        let slot_same = Arc::clone(&slot);
        let slot_diff = slot;
        view()
            .w(px(200.0))
            .h(px(80.0))
            .flex_col()
            .child(text(move || tracked.get()))
            .child(
                button()
                    .accessibility_label(Some(SharedString::from("SYNC_SAME")))
                    .on_press(move || {
                        assert!(!sync_locked_val(&slot_same, sig));
                    }),
            )
            .child(
                button()
                    .accessibility_label(Some(SharedString::from("SYNC_DIFF")))
                    .on_press(move || {
                        *slot_diff.lock().unwrap() = "updated".to_string();
                        assert!(sync_locked_val(&slot_diff, sig));
                    }),
            )
    }

    let (mut core, mut tree) =
        mount_headless_component::<SyncLockedHarness>(Size::new(px(200.0), px(80.0)));
    assert!(tree.has_text("initial:1"));
    assert!(tree.press_label(&mut core, "SYNC_SAME"));
    assert!(tree.has_text("initial:1"));
    assert!(tree.press_label(&mut core, "SYNC_DIFF"));
    assert!(tree.has_text("updated:2"));
}
