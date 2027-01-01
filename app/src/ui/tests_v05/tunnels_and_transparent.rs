use super::*;
use std::cell::Cell;
#[derive(Clone)]
struct TpHarnessState {
    controls: Arc<Controls>,
}

thread_local! {
    static TP_HARNESS: RefCell<Option<TpHarnessState>> = const { RefCell::new(None) };
}

#[component]
fn TpCardHarness() -> impl IntoElement {
    let lang = TEST_LANG.get();
    provide_base_contexts(lang);
    let controls = make_controls("tp-empty-targets");
    let tp_status = signal(crate::transparent_proxy::TransparentProxyStatus {
        embedded: true,
        in_applications: true,
        state: crate::transparent_proxy::TpState::Idle,
        active: false,
        error: String::new(),
        passwordless_ready: false,
        setcap_command: String::new(),
    });
    let tp_apps = signal(vec![
        crate::transparent_proxy::RunningApp {
            name: "Firefox".into(),
            bundle_id: "org.mozilla.firefox".into(),
            exec_name: "firefox".into(),
        },
        crate::transparent_proxy::RunningApp {
            name: "curl".into(),
            bundle_id: String::new(),
            exec_name: "curl".into(),
        },
    ]);
    let open_popover = signal(true);
    TP_HARNESS.with(|slot| {
        *slot.borrow_mut() = Some(TpHarnessState {
            controls: controls.clone(),
        });
    });

    let set_running_sig = tp_status;
    view()
        .w(px(520.0))
        .h(px(640.0))
        .flex_col()
        .child(
            button()
                .on_press(move |_: &()| {
                    set_running_sig.update(|st| {
                        st.state = crate::transparent_proxy::TpState::Running;
                        st.active = true;
                    });
                })
                .child(text("SET_RUNNING")),
        )
        .child(text(move || {
            format!("TP_ON={}", tp_status.with(|s| s.is_on_or_starting()))
        }))
        .child(transparent_proxy_card(
            controls,
            tp_status,
            tp_apps,
            open_popover,
        ))
}

struct TpEmptyTargetsLabels {
    start_btn: &'static str,
    stop_btn: &'static str,
    scope_lbl: &'static str,
    sel_apps: &'static str,
    all_apps: &'static str,
    idle_sub: &'static str,
    prompt_sub: &'static str,
    prompt_banner: &'static str,
    run_ok_sub: &'static str,
    run_idle_sub: &'static str,
    run_idle_banner: &'static str,
}

impl TpEmptyTargetsLabels {
    fn for_lang(lang: Lang) -> Self {
        match lang {
            Lang::Zh => Self {
                start_btn: "开启",
                stop_btn: "停止",
                scope_lbl: "拦截范围",
                sel_apps: "指定应用",
                all_apps: "全部应用",
                idle_sub: "按应用直连抓包，不改系统代理",
                prompt_sub: "请先选择目标应用或切为「全部应用」",
                prompt_banner: "再点击「开启」",
                run_ok_sub: "运行中 · 不改系统代理",
                run_idle_sub: "运行中 · 未选择应用（暂不拦截）",
                run_idle_banner: "暂不会拦截流量",
            },
            Lang::En => Self {
                start_btn: "Start",
                stop_btn: "Stop",
                scope_lbl: "Capture Scope",
                sel_apps: "Selected Apps",
                all_apps: "All Apps",
                idle_sub: "Per-app capture, no OS proxy",
                prompt_sub: "Select target apps or switch to All Apps",
                prompt_banner: "then click Start",
                run_ok_sub: "Running · No OS proxy change",
                run_idle_sub: "Running · No app selected (idle)",
                run_idle_banner: "no traffic is intercepted yet",
            },
        }
    }
}

#[test]
fn transparent_proxy_empty_targets_blocks_start_expands_and_warns_when_cleared_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<TpCardHarness>(Size::new(px(520.0), px(640.0)));
        let st = TP_HARNESS
            .with(|slot| slot.borrow().clone())
            .expect("tp harness");
        let lbl = TpEmptyTargetsLabels::for_lang(lang);

        // Initial collapsed idle state with no targets shows normal idle subtitle & no warning.
        assert!(tree.has_text("TP_ON=false"));
        assert!(tree.has_text(lbl.idle_sub));
        assert!(!tree.has_text(lbl.scope_lbl));
        assert!(!tree.has_text_containing(lbl.prompt_banner));

        // 1. Clicking Start with empty targets blocks helper startup, auto-expands card, and prompts user.
        assert!(tree.press_text(&mut core, lbl.start_btn));
        assert!(matches!(
            *st.controls.status.lock().unwrap(),
            StatusMsg::TransparentProxyNeedsTargets
        ));
        assert!(tree.has_text("TP_ON=false"));
        assert!(tree.has_text(lbl.scope_lbl));
        assert!(tree.has_text("Firefox"));
        assert!(tree.has_text(lbl.prompt_sub));
        assert!(tree.has_text_containing(lbl.prompt_banner));

        // 2. A -> B: selecting a target chip persists config and clears the pre-start warning.
        assert!(tree.press_text(&mut core, "Firefox"));
        assert_eq!(saved_config().tp_targets, "Firefox");
        assert!(tree.has_text(lbl.idle_sub));
        assert!(!tree.has_text(lbl.prompt_sub));
        assert!(!tree.has_text_containing(lbl.prompt_banner));

        // 3. B -> C: transition to Running, then clear targets while running -> stays Running with warning.
        assert!(tree.press_text(&mut core, "SET_RUNNING"));
        assert!(tree.has_text("TP_ON=true"));
        assert!(tree.has_text(lbl.stop_btn));
        assert!(tree.has_text(lbl.run_ok_sub));
        assert!(!tree.has_text_containing(lbl.run_idle_banner));

        assert!(tree.press_text(&mut core, "Firefox"));
        assert_eq!(saved_config().tp_targets, "");
        assert!(tree.has_text("TP_ON=true"));
        assert!(tree.has_text(lbl.stop_btn));
        assert!(tree.has_text(lbl.run_idle_sub));
        assert!(tree.has_text_containing(lbl.run_idle_banner));

        // 4. C -> D: switching to All Apps clears warning; switching back to Selected Apps restores warning.
        assert!(tree.press_text(&mut core, lbl.all_apps));
        assert!(saved_config().tp_capture_all);
        assert!(tree.has_text(lbl.run_ok_sub));
        assert!(!tree.has_text_containing(lbl.run_idle_banner));

        assert!(tree.press_text(&mut core, lbl.sel_apps));
        assert!(!saved_config().tp_capture_all);
        assert!(tree.has_text(lbl.run_idle_sub));
        assert!(tree.has_text_containing(lbl.run_idle_banner));
    }
}

#[derive(Clone)]
struct TunnelDetailState {
    controls: Arc<Controls>,
    id_tls: u64,
    id_http: u64,
}

thread_local! {
    static TUNNEL_DETAIL_ST: std::cell::RefCell<Option<TunnelDetailState>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn TunnelDetailHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = TUNNEL_DETAIL_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let profiles = make_profiles();
    let selected = signal(None::<u64>);
    let paused = signal(None::<(u64, crate::proxy::BreakSide)>);
    let compose = make_compose();
    let baseline = signal(None::<u64>);
    let folded = signal(0_u8);
    let shown = make_shown("", None, "");
    let c_tls = st.controls.clone();
    let c_http = st.controls.clone();
    let id_tls = st.id_tls;
    let id_http = st.id_http;
    view()
        .w(px(900.0))
        .h(px(860.0))
        .flex_col()
        .gap_2()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_tls));
                            publish_detail_for_controls(&shown, &c_tls, Some(id_tls), lang, None);
                        })
                        .child(text("LOAD_TLS")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_http));
                            publish_detail_for_controls(&shown, &c_http, Some(id_http), lang, None);
                        })
                        .child(text("LOAD_HTTP")),
                ),
        )
        .child(scroll().w_full().flex_1().child(ready_detail(
            shown,
            st.controls,
            selected,
            paused,
            compose,
            profiles.filter,
            baseline,
            folded,
            profiles,
        )))
}

fn seed_tunnel_detail_flows(controls: &Controls) -> (u64, u64) {
    controls.hub.with_session(|s| {
        let id_tls = s.open(session::FlowDraft {
            protocol: session::Protocol::Tunnel,
            method: "TLS".into(),
            host: "tls.vicanso.dev".into(),
            path: ":8443".into(),
            url: "tls.vicanso.dev:8443".into(),
            request_headers: vec![],
        });
        let sample = vec![b'Q'; session::TUNNEL_SAMPLE_CAP + 256];
        assert!(s.append_body_capped(
            id_tls,
            session::Direction::Request,
            &sample,
            session::TUNNEL_SAMPLE_CAP,
        ));
        assert!(s.append_body_capped(
            id_tls,
            session::Direction::Response,
            &sample,
            session::TUNNEL_SAMPLE_CAP,
        ));
        s.add_transfer(id_tls, session::Direction::Request, 6000);
        s.add_transfer(id_tls, session::Direction::Response, 6000);
        s.set_tunnel_notice(id_tls, session::TUNNEL_NOTICE_NON_HTTP_TLS);
        s.mark_finished(id_tls);

        let id_http = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/ok".into(),
            url: "https://api.vicanso.dev/ok".into(),
            request_headers: vec![],
        });
        s.set_response(
            id_http,
            200,
            vec![("content-type".into(), "application/json".into())],
            None,
        );
        s.append_body(id_http, session::Direction::Request, b"{\"req\":1}");
        s.append_body(id_http, session::Direction::Response, b"{\"ok\":true}");
        s.mark_finished(id_http);
        (id_tls, id_http)
    })
}

#[tokio::test]
async fn tunnel_detail_switches_cleanly_with_http_and_bypass_action_works() {
    let controls = make_controls("tunnel-detail");
    let (id_tls, id_http) = seed_tunnel_detail_flows(&controls);

    for lang in [Lang::Zh, Lang::En] {
        reset_test_config();
        controls.hub.set_bypass("");
        TEST_LANG.set(lang);
        TUNNEL_DETAIL_ST.with(|slot| {
            *slot.borrow_mut() = Some(TunnelDetailState {
                controls: controls.clone(),
                id_tls,
                id_http,
            });
        });
        let (mut core, mut tree) = mount::<TunnelDetailHarness>(Size::new(px(900.0), px(860.0)));
        let sample_note = t(
            lang,
            "仅采样前 4 KB 原始首包（未解析协议），完整转发仍继续。",
            "Sampled only the first 4 KB raw payload (not parsed); full tunnel forwarding continued.",
        );
        let notice = localize_error(lang, session::TUNNEL_NOTICE_NON_HTTP_TLS);
        let status_lbl = t(lang, "隧道", "TUNNEL");
        assert!(tree.press_text(&mut core, "LOAD_TLS"));
        assert!(tree.has_text("TLS") && tree.has_text(status_lbl) && !tree.has_text("ERR"));
        assert!(
            tree.has_text(&notice)
                && tree.has_text(sample_note)
                && !tree.has_text_containing("1 MB")
        );
        assert!(tree.press_text(&mut core, ErrorAction::BypassTls.label(lang, false)));
        assert!(controls.hub.bypass_text().contains("tls.vicanso.dev"));
        assert!(tree.has_text(ErrorAction::BypassTls.label(lang, true)));

        assert!(tree.press_text(&mut core, "LOAD_HTTP"));
        assert!(
            tree.has_text("200")
                && !tree.has_text(status_lbl)
                && !tree.has_text(&notice)
                && !tree.has_text(sample_note)
        );
        assert!(!tree.has_text(ErrorAction::BypassTls.label(lang, true)));

        assert!(tree.press_text(&mut core, "LOAD_TLS"));
        assert!(
            tree.has_text(status_lbl)
                && tree.has_text(sample_note)
                && tree.has_text(ErrorAction::BypassTls.label(lang, true))
        );
    }
}

#[derive(Clone)]
struct ToggleState {
    controls: Arc<Controls>,
    id_http: u64,
    id_tls: std::rc::Rc<Cell<Option<u64>>>,
}

thread_local! {
    static NON_HTTP_ST: std::cell::RefCell<Option<ToggleState>> =
        const { std::cell::RefCell::new(None) };
}

fn seed_non_http_tunnel_pair(controls: &Controls) -> u64 {
    controls.hub.with_session(|s| {
        let id_tcp = s.open(session::FlowDraft {
            protocol: session::Protocol::Tunnel,
            method: "TCP".into(),
            host: "tcp.vicanso.dev".into(),
            path: ":9000".into(),
            url: "tcp.vicanso.dev:9000".into(),
            request_headers: vec![],
        });
        s.set_tunnel_notice(id_tcp, session::TUNNEL_NOTICE_NOT_TLS);
        s.mark_finished(id_tcp);

        let id_tls = s.open(session::FlowDraft {
            protocol: session::Protocol::Tunnel,
            method: "TLS".into(),
            host: "tls.vicanso.dev".into(),
            path: ":8443".into(),
            url: "tls.vicanso.dev:8443".into(),
            request_headers: vec![],
        });
        s.set_tunnel_notice(id_tls, session::TUNNEL_NOTICE_NON_HTTP_TLS);
        s.mark_finished(id_tls);
        id_tls
    })
}

struct NonHttpSyncSignals {
    lang: Lang,
    controls: Arc<Controls>,
    show_non_http: Signal<bool>,
    hidden_non_http: Signal<usize>,
    effective_filter: Signal<String>,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    rows: Signal<Vec<Arc<RowLine>>>,
    facets: Signal<session::SessionFacets>,
    sync_rev: Signal<u64>,
}

fn bind_non_http_sync_effect(s: NonHttpSyncSignals) {
    let row_cache = Rc::new(RefCell::new(RowCache::new(s.lang)));
    effect(move || {
        let _ = s.sync_rev.get();
        let show = s.show_non_http.get();
        let eff = s.effective_filter.get();
        let cols = s.columns.get_untracked();
        let sort_now = s.sort.get_untracked();
        let path_display = effective_path_display(cols, &eff);
        let mut cache = row_cache.borrow_mut();
        let (next_rows, next_hidden, next_facets) = s.controls.hub.with_session(|sess| {
            let raw = sess.matching_with_previous_start(&eff);
            let (visible, hidden) = apply_non_http_visibility(sess, raw, show);
            let lines = project_rows(sess, &visible, s.lang, sort_now, path_display, &mut cache);
            let next_facets = session::SessionFacets::from_flows(
                visible.iter().filter_map(|(id, _)| sess.get(*id)),
            );
            (lines, hidden, next_facets)
        });
        s.rows.set(next_rows);
        s.hidden_non_http.set(next_hidden);
        s.facets.set(next_facets);
    });
}

struct NonHttpBarProps {
    seed_controls: Arc<Controls>,
    id_tls_cell: std::rc::Rc<Cell<Option<u64>>>,
    id_http: u64,
    sync_rev: Signal<u64>,
    show_non_http: Signal<bool>,
    hidden_non_http: Signal<usize>,
    selected: Signal<Option<u64>>,
    list_filter: Signal<String>,
    rows: Signal<Vec<Arc<RowLine>>>,
}

fn non_http_harness_bar(p: NonHttpBarProps) -> impl IntoElement {
    let id_tls_btn = p.id_tls_cell.clone();
    view()
        .flex_row()
        .gap_2()
        .child(
            button()
                .on_press(move |_: &()| {
                    p.id_tls_cell
                        .set(Some(seed_non_http_tunnel_pair(&p.seed_controls)));
                    p.sync_rev.update(|v| *v += 1);
                })
                .child(text("SEED_NON_HTTP")),
        )
        .child(
            button()
                .on_press(move |_: &()| p.selected.set(id_tls_btn.get()))
                .child(text("SEL_TLS")),
        )
        .child(
            button()
                .on_press(move |_: &()| p.selected.set(Some(p.id_http)))
                .child(text("SEL_HTTP")),
        )
        .child(
            button()
                .on_press(move |_: &()| p.list_filter.set("method:TCP".into()))
                .child(text("FILTER_TCP")),
        )
        .child(text(move || {
            format!(
                "STATE|show={}|rows={}|hidden={}|sel={:?}",
                p.show_non_http.get(),
                p.rows.with(Vec::len),
                p.hidden_non_http.get(),
                p.selected.get(),
            )
        }))
}

#[component]
fn NonHttpToggleHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = NON_HTTP_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let saved = saved_config();
    let mut profiles = make_profiles();
    let show_non_http = signal(saved.show_non_http);
    let hidden_non_http = signal(0_usize);
    profiles.show_non_http = show_non_http;
    profiles.hidden_non_http = hidden_non_http;
    let selected = signal(None::<u64>);
    let compose = make_compose();
    let seq_builder = make_seq_builder();
    let baseline = signal(None::<u64>);
    let sort = signal(None::<ListSort>);
    let columns = signal(ListColumns::from_config(&saved));
    let list_filter = signal(String::new());
    let effective_filter = signal(String::new());
    effect(move || effective_filter.set(list_filter.get()));
    let rows = signal(Vec::<Arc<RowLine>>::new());
    let facets = signal(session::SessionFacets::default());
    let _ = provide_popover_dismiss();
    provide_context(profiles);
    provide_context(SessionTabBarProps {
        tabs: signal(vec![TabSummary {
            id: LIVE_TAB_ID,
            name: "Live".into(),
            count: 3,
            read_only: false,
            has_source_har: false,
        }]),
        active_tab: signal(LIVE_TAB_ID),
        controls: st.controls.clone(),
        selected,
        baseline,
        compose,
        seq_builder,
    });

    let sync_rev = signal(0_u64);
    bind_non_http_sync_effect(NonHttpSyncSignals {
        lang,
        controls: st.controls.clone(),
        show_non_http,
        hidden_non_http,
        effective_filter,
        columns,
        sort,
        rows,
        facets,
        sync_rev,
    });

    view()
        .w(px(760.0))
        .h(px(640.0))
        .flex_col()
        .child(non_http_harness_bar(NonHttpBarProps {
            seed_controls: st.controls.clone(),
            id_tls_cell: st.id_tls,
            id_http: st.id_http,
            sync_rev,
            show_non_http,
            hidden_non_http,
            selected,
            list_filter,
            rows,
        }))
        .child(flow_list(
            rows,
            facets,
            signal(false),
            selected,
            signal(None::<(u64, crate::proxy::BreakSide)>),
            compose,
            EmptyFilterState {
                non_http: Some(NonHttpEmptyHint {
                    hidden: hidden_non_http,
                    on_show: Rc::new({
                        let c = st.controls.clone();
                        move || set_show_non_http(show_non_http, selected, &c, true)
                    }),
                }),
                ..make_empty_filter_state(
                    effective_filter,
                    profiles.filter,
                    profiles.filter_enabled,
                    list_filter,
                    signal(EmptyFilterDiagnosis::default()),
                    signal(false),
                )
            },
            profiles,
            columns,
            sort,
            st.controls,
            make_shown("", None, ""),
            baseline,
            element_ref(),
            Rc::new(|| {}),
        ))
}

fn seed_single_http_ok(tag: &str) -> (Arc<Controls>, u64) {
    let controls = make_controls(tag);
    let id_http = controls.hub.with_session(|s| {
        let id = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/ok".into(),
            url: "https://api.vicanso.dev/ok".into(),
            request_headers: vec![],
        });
        s.set_response(id, 200, vec![], None);
        s.mark_finished(id);
        id
    });
    (controls, id_http)
}

#[tokio::test]
async fn non_http_visibility_toggle_hides_by_default_and_toggles_cleanly_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        let tag = if lang == Lang::Zh {
            "non-http-zh"
        } else {
            "non-http-en"
        };
        let (controls, id_http) = seed_single_http_ok(tag);
        reset_test_config();
        TEST_LANG.set(lang);
        NON_HTTP_ST.with(|slot| {
            *slot.borrow_mut() = Some(ToggleState {
                controls,
                id_http,
                id_tls: std::rc::Rc::new(Cell::new(None)),
            });
        });
        let (mut core, mut tree) = mount::<NonHttpToggleHarness>(Size::new(px(760.0), px(640.0)));
        let toggle_lbl = t(lang, "非 HTTP", "Non-HTTP");
        let cols_trigger = t(lang, "列", "Columns");
        let cols_row_lbl = t(lang, "显示非 HTTP（TCP/TLS）", "Show non-HTTP (TCP/TLS)");
        let show_empty_btn = match lang {
            Lang::Zh => "显示非 HTTP（1）",
            Lang::En => "Show Non-HTTP (1)",
        };
        let hidden_filter_hint = match lang {
            Lang::Zh => "有 1 条匹配的非 HTTP（TCP/TLS）连接当前被开关隐藏",
            Lang::En => "1 matching non-HTTP (TCP/TLS) connections are hidden by the toggle",
        };

        // 1. Progressive disclosure: with 0 non-HTTP flows and switch OFF, header pill stays hidden.
        assert!(tree.has_text("STATE|show=false|rows=1|hidden=0|sel=None"));
        assert!(!tree.has_text(toggle_lbl));
        assert!(!saved_config().show_non_http);

        // 2. Always accessible via Columns menu: open menu, enable toggle, close menu -> header pill shows.
        assert!(tree.press_label(&mut core, cols_trigger));
        assert!(tree.has_text(cols_row_lbl));
        assert!(tree.press_text(&mut core, cols_row_lbl));
        assert!(tree.has_text("STATE|show=true|rows=1|hidden=0|sel=None"));
        assert!(saved_config().show_non_http);
        let _ = tree.press_escape(&mut core, false);
        assert!(tree.has_text(toggle_lbl));

        // Clicking header pill OFF when hidden == 0 hides the header pill again cleanly.
        assert!(tree.press_text(&mut core, toggle_lbl));
        assert!(tree.has_text("STATE|show=false|rows=1|hidden=0|sel=None"));
        assert!(!tree.has_text(toggle_lbl));
        assert!(!saved_config().show_non_http);

        // 3. Capturing non-HTTP flows auto-surfaces the header pill with hidden count `2`.
        assert!(tree.press_text(&mut core, "SEED_NON_HTTP"));
        let id_tls = NON_HTTP_ST
            .with(|slot| slot.borrow().as_ref().unwrap().id_tls.get())
            .unwrap();
        assert!(tree.has_text("STATE|show=false|rows=1|hidden=2|sel=None"));
        assert!(tree.has_text(toggle_lbl) && tree.has_text("2"));

        // 4. Toggle ON reveals all 3 rows; selecting TLS then hiding resets `selected` to None.
        assert!(tree.press_text(&mut core, toggle_lbl));
        assert!(tree.has_text("STATE|show=true|rows=3|hidden=0|sel=None"));
        assert!(saved_config().show_non_http);

        assert!(tree.press_text(&mut core, "SEL_TLS"));
        assert!(tree.has_text(&format!(
            "STATE|show=true|rows=3|hidden=0|sel=Some({id_tls})"
        )));
        assert!(tree.press_text(&mut core, toggle_lbl));
        assert!(tree.has_text("STATE|show=false|rows=1|hidden=2|sel=None"));
        assert!(tree.has_text("2"));
        assert!(!saved_config().show_non_http);

        // 5. Hiding while HTTP is selected preserves `selected`; filter empty state reveals button.
        assert!(tree.press_text(&mut core, toggle_lbl));
        assert!(tree.press_text(&mut core, "SEL_HTTP"));
        assert!(tree.press_text(&mut core, toggle_lbl));
        assert!(tree.has_text(&format!(
            "STATE|show=false|rows=1|hidden=2|sel=Some({id_http})"
        )));

        assert!(tree.press_text(&mut core, "FILTER_TCP"));
        assert!(tree.has_text(&format!(
            "STATE|show=false|rows=0|hidden=1|sel=Some({id_http})"
        )));
        assert!(tree.has_text(hidden_filter_hint));
        assert!(tree.press_text(&mut core, show_empty_btn));
        assert!(tree.has_text(&format!(
            "STATE|show=true|rows=1|hidden=0|sel=Some({id_http})"
        )));
        assert!(saved_config().show_non_http);
    }
}

#[test]
fn non_http_visibility_empty_state_button_reacts_with_active_filter_zh_en() {
    #[component]
    fn EmptyStateFilterReactiveHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let eff_filter = signal("host:tcp.vicanso.dev".to_string());
        let main_filter = signal("host:tcp.vicanso.dev".to_string());
        let filter_enabled = signal(true);
        let list_filter = signal(String::new());
        let diagnosis = signal(EmptyFilterDiagnosis::default());
        let hidden = signal(0_usize);
        let show_clicks = signal(0_usize);

        view()
            .w(px(640.0))
            .h(px(420.0))
            .flex_col()
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(
                        button()
                            .on_press(move |_: &()| hidden.set(2))
                            .child(text("SET_HIDDEN_2")),
                    )
                    .child(
                        button()
                            .on_press(move |_: &()| hidden.set(0))
                            .child(text("SET_HIDDEN_0")),
                    )
                    .child(text(move || {
                        format!(
                            "EMPTY|filter={}|hidden={}|clicks={}",
                            eff_filter.get(),
                            hidden.get(),
                            show_clicks.get()
                        )
                    })),
            )
            .child(list_empty(EmptyFilterState {
                non_http: Some(NonHttpEmptyHint {
                    hidden,
                    on_show: Rc::new(move || show_clicks.update(|n| *n += 1)),
                }),
                ..make_empty_filter_state(
                    eff_filter,
                    main_filter,
                    filter_enabled,
                    list_filter,
                    diagnosis,
                    signal(true),
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount::<EmptyStateFilterReactiveHarness>(Size::new(px(640.0), px(420.0)));
        let clear_lbl = t(lang, "清空过滤", "Clear filter");
        let show_btn_2 = match lang {
            Lang::Zh => "显示非 HTTP（2）",
            Lang::En => "Show Non-HTTP (2)",
        };
        let show_prefix = t(lang, "显示非 HTTP", "Show Non-HTTP");

        // Dirty initial state: non-empty filter is ALREADY active while hidden == 0.
        assert!(tree.has_text("EMPTY|filter=host:tcp.vicanso.dev|hidden=0|clicks=0"));
        assert!(tree.has_text(clear_lbl));
        assert!(!tree.has_text_containing(show_prefix));

        // 0 -> 2 while filter stays active: button dynamically appears and handles clicks.
        assert!(tree.press_text(&mut core, "SET_HIDDEN_2"));
        assert!(tree.has_text("EMPTY|filter=host:tcp.vicanso.dev|hidden=2|clicks=0"));
        assert!(
            tree.has_text(show_btn_2),
            "expected '{show_btn_2}' in {lang:?}; texts={:?}",
            tree.all_live_texts()
        );
        assert!(tree.press_text(&mut core, show_btn_2));
        assert!(tree.has_text("EMPTY|filter=host:tcp.vicanso.dev|hidden=2|clicks=1"));

        // 2 -> 0 while filter stays active: button hides cleanly while Clear filter remains.
        assert!(tree.press_text(&mut core, "SET_HIDDEN_0"));
        assert!(tree.has_text("EMPTY|filter=host:tcp.vicanso.dev|hidden=0|clicks=1"));
        assert!(!tree.has_text_containing(show_prefix));
        assert!(tree.has_text(clear_lbl));
    }
}

fn seed_onboarding_passthrough_tunnels(controls: &Controls) {
    controls.hub.with_session(|s| {
        for (method, host, port, notice) in [
            (
                "TCP",
                "tcp.vicanso.dev",
                9000,
                session::TUNNEL_NOTICE_NOT_TLS,
            ),
            (
                "TLS",
                "tls.vicanso.dev",
                8443,
                session::TUNNEL_NOTICE_NON_HTTP_TLS,
            ),
            (
                "CONNECT",
                "bypass.vicanso.dev",
                443,
                session::TUNNEL_NOTICE_BYPASS,
            ),
        ] {
            let id = s.open(session::FlowDraft {
                protocol: session::Protocol::Tunnel,
                method: method.into(),
                host: host.into(),
                path: format!(":{port}"),
                url: format!("{host}:{port}"),
                request_headers: vec![],
            });
            s.set_tunnel_notice(id, notice);
        }
    });
}

#[test]
fn onboarding_checklist_ignores_non_http_passthrough_tunnels_until_tls_error_zh_en() {
    #[component]
    fn OnboardingTunnelHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("onboarding-tunnel-ui");
        let profiles = make_profiles();
        let traffic = signal(OnboardingTraffic::default());
        let c_http = controls.clone();
        let c_pass = controls.clone();
        let c_fail = controls.clone();
        let sync_traffic = move |c: &Controls| {
            traffic.set(
                c.hub
                    .with_session(|s| OnboardingTraffic::from_flows(s.iter())),
            );
        };

        view()
            .w(px(640.0))
            .h(px(560.0))
            .flex_col()
            .gap_2()
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                c_http.hub.with_session(|s| {
                                    s.open(session::FlowDraft {
                                        protocol: session::Protocol::Http11,
                                        method: "GET".into(),
                                        host: "api.vicanso.dev".into(),
                                        path: "/ok".into(),
                                        url: "http://api.vicanso.dev/ok".into(),
                                        request_headers: vec![],
                                    });
                                });
                                sync_traffic(&c_http);
                            })
                            .child(text("ADD_HTTP")),
                    )
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                seed_onboarding_passthrough_tunnels(&c_pass);
                                sync_traffic(&c_pass);
                            })
                            .child(text("ADD_PASSTHROUGH")),
                    )
                    .child(
                        button()
                            .on_press(move |_: &()| {
                                c_fail.hub.with_session(|s| {
                                    let id = s.open(session::FlowDraft {
                                        protocol: session::Protocol::Tunnel,
                                        method: "CONNECT".into(),
                                        host: "pinned.vicanso.dev".into(),
                                        path: ":443".into(),
                                        url: "https://pinned.vicanso.dev:443".into(),
                                        request_headers: vec![],
                                    });
                                    s.set_error(id, "client TLS handshake failed: unknown ca");
                                });
                                sync_traffic(&c_fail);
                            })
                            .child(text("ADD_TLS_FAIL")),
                    ),
            )
            .child(onboarding_checklist(&OnboardingProps {
                controls,
                running: signal(true),
                listen: signal("127.0.0.1:8877".into()),
                ca_ui: make_ca_signals(false),
                use_system_proxy: signal(false),
                adb_count: signal(0),
                flow_total: signal(1),
                onboarding_traffic: traffic,
                compose: make_compose(),
                selected: signal(None),
                profiles,
                install_ca: Rc::new(|| {}),
                toggle_system_proxy: Rc::new(|| {}),
                qr_open: signal(false),
                pending_qr: signal(false),
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount::<OnboardingTunnelHarness>(Size::new(px(640.0), px(560.0)));
        let tls_warn = t(lang, "检测到 TLS 握手失败", "TLS handshake error");
        assert!(tree.press_text(&mut core, "ADD_HTTP"));
        assert!(!tree.has_text_containing(tls_warn));
        assert!(tree.press_text(&mut core, "ADD_PASSTHROUGH"));
        assert!(!tree.has_text_containing(tls_warn));
        assert!(tree.press_text(&mut core, "ADD_TLS_FAIL"));
        assert!(tree.has_text_containing(tls_warn));
    }
}
