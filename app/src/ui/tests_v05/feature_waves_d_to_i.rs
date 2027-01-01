use super::*;
use nsh_core::ViewKind;
use std::cell::Cell;
#[component]
fn UxPolishHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let (appearance, _) = provide_base_contexts(lang);
    let controls = make_controls("d-polish");
    let eff_filter = signal("status:404".to_string());
    let diagnosis = signal(EmptyFilterDiagnosis {
        total_flows: 5,
        blocking_tokens: vec!["status:404".into()],
        combined_mismatch: false,
        both_filters_active: false,
        primary_empty: false,
        secondary_empty: false,
    });
    let filter_val = signal("status:bogus".to_string());
    let shortcuts_open = signal(true);

    seed_http_flow(&controls, "undo.example.com", "/v1/a", 200, b"{}");
    let cleared = controls.hub.clear_session_with_undo();
    assert_eq!(cleared, 1);
    let toast_manager = stored(ToastManager::<u64, StatusMsg>::new(ToastMotion::sonner()));
    let initial_toasts = toast_manager.with(|m| {
        m.push(
            1_u64,
            StatusMsg::ClearedFlows { count: cleared },
            ToastOptions::timeout(Some(Duration::from_millis(5000))),
            nsh_core::time::now(),
        );
        m.visible(3)
            .map(|(id, data, status)| (*id, data.clone(), status))
            .collect::<Vec<_>>()
    });
    let toast_shown = signal(initial_toasts);
    let hub_for_check = controls.hub.clone();

    view()
        .w(px(900.0))
        .h(px(720.0))
        .flex_col()
        .gap_2()
        .child(list_empty(make_empty_filter_state(
            eff_filter,
            eff_filter,
            signal(true),
            signal(String::new()),
            diagnosis,
            signal(true),
        )))
        .child(filter_assist_input(
            filter_val,
            tr("过滤流量", "Filter traffic"),
            28.0,
            24.0,
            element_ref(),
        ))
        .child(filter_syntax_error_strip(filter_val))
        .child(menu_theme_row(controls.clone()))
        .child(menu_zoom_row(controls.clone()))
        .child(text(move || {
            let toast_ending = toast_shown.with(|items| {
                items
                    .iter()
                    .all(|(_, _, st)| *st == ToastTransitionStatus::Ending)
            });
            let flow_count = hub_for_check.with_session(|s| s.len());
            format!(
                "THEME:{:?} ZOOM:{} SHORTCUTS:{} UNDO_OK:{}:{}",
                appearance.theme_mode.get(),
                appearance.ui_zoom.get(),
                shortcuts_open.get(),
                toast_ending,
                flow_count
            )
        }))
        .child(shortcuts_modal(shortcuts_open))
        .child(toast_overlay(
            toast_shown,
            signal(1_u64),
            ToastStackState::new(),
            toast_manager,
            controls,
        ))
}

#[test]
fn d1_d2_d4_d5_d6_d8_ux_polish_features_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<UxPolishHarness>(Size::new(px(900.0), px(720.0)));
        assert!(tree.has_text_containing("status:404"));
        assert!(
            tree.has_text_containing("status:bogus")
                || tree.has_text_containing(t(lang, "状态码", "status"))
        );
        assert!(tree.has_text(t(lang, "快捷键速查", "Keyboard Shortcuts")));
        assert!(tree.press_text(&mut core, t(lang, "关闭", "Close")));
        assert!(tree.has_text_containing("SHORTCUTS:false"));

        assert!(tree.has_text(t(lang, "撤销", "Undo")));
        assert!(tree.press_text(&mut core, t(lang, "撤销", "Undo")));
        assert!(tree.has_text_containing("UNDO_OK:true:1"));

        assert!(tree.press_text(&mut core, t(lang, "深色", "Dark")));
        assert!(tree.has_text_containing("THEME:Dark"));
        assert!(tree.press_text(&mut core, "+"));
        assert!(tree.has_text_containing("ZOOM:110"));
        assert!(tree.has_text("110%"));
        assert!(tree.press_text(&mut core, "110%"));
        assert!(tree.has_text_containing("ZOOM:100"));
    }
}

// ---------------------------------------------------------------------------
// 6. E1 + E3 + E4 + E5 + E6 + E10 + I3: Core v0.5 workflow UI components
// ---------------------------------------------------------------------------

#[component]
fn V05ComponentsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("e-v05");
    let flow_id = seed_http_flow(
        &controls,
        "api.example.com",
        "/v1/items",
        200,
        br#"{"items":[1,2]}"#,
    );
    let profiles = make_profiles();
    let compose = make_compose();
    let selected = signal(Some(flow_id));
    let shown = make_shown("https://api.example.com/v1/items", Some(200), "");
    let target = RuleEditTarget::from_profiles(profiles);
    profiles.marker_modal_open.set(true);
    profiles.watch_open.set(true);
    let watch_rules = signal(vec![config::WatchRule {
        name: "Errors".into(),
        filter: "status:5xx".into(),
        enabled: true,
        ..Default::default()
    }]);
    let watch_eval = signal(crate::watch::WatchEvaluation {
        total_hits: 2,
        active_rules: 1,
        rules: vec![crate::watch::WatchRuleState {
            name: "Errors".into(),
            filter: "status:5xx".into(),
            enabled: true,
            hit_count: 2,
            recent_ids: vec![flow_id],
        }],
        new_alerts: Vec::new(),
        actions: Vec::new(),
    });
    let count_controls = controls.clone();
    view()
        .w(px(960.0))
        .h(px(760.0))
        .flex_col()
        .gap_2()
        .child(inline_mock_trigger_button(
            shown,
            controls.clone(),
            selected,
            compose,
        ))
        .child(when(
            move || compose.inline_mock.open.get(),
            move || inline_mock_box(compose, controls.clone(), profiles),
        ))
        .child(toolbar_network_preset_popover(
            profiles,
            count_controls.clone(),
        ))
        .child(rule_templates_menu(
            target,
            count_controls.clone(),
            make_rule_draft(),
            signal(false),
        ))
        .child(watch_popover(WatchPopoverProps {
            open: profiles.watch_open,
            rules: watch_rules,
            eval: watch_eval,
            effective_filter: profiles.filter,
            list_filter: signal(String::new()),
            selected,
            active_tab: signal(LIVE_TAB_ID),
            baseline: signal(None),
            primary_filter: profiles.filter,
            filter_enabled: profiles.filter_enabled,
            controls: count_controls.clone(),
        }))
        .child(marker_modal(
            profiles.marker_modal_open,
            count_controls.clone(),
        ))
        .child(text(move || {
            let markers = count_controls
                .hub
                .with_session(|s| s.iter().filter(|f| f.is_marker()).count());
            let _ = profiles.marker_modal_open.get();
            format!(
                "RULES:{} MARKERS:{markers} MOCK_OPEN:{}",
                profiles.rules.get(),
                compose.inline_mock.open.get()
            )
        }))
}

#[tokio::test]
async fn e1_e3_e4_e5_e6_v05_interactive_components_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<V05ComponentsHarness>(Size::new(px(960.0), px(760.0)));

        let preset_chip = t(lang, "开始测试", "Start test");
        assert!(tree.has_text(preset_chip) && tree.press_text(&mut core, preset_chip));
        assert!(tree.has_text_containing("MARKERS:1"));

        assert!(tree.press_text(&mut core, "Mock"));
        assert!(tree.has_text_containing("MOCK_OPEN:true"));
        assert!(tree.has_text(t(lang, "内联 Mock 响应", "Inline Mock Response")));

        assert!(tree.press_text(&mut core, t(lang, "+ 添加规则", "+ Add rule")));
        let cors_label = t(lang, "开发期 CORS", "Dev CORS");
        assert!(tree.has_text(cors_label) && tree.press_text(&mut core, cors_label));
        assert!(tree.has_text_containing("RULES:cors *"));
        assert!(tree.has_text_containing("Errors"));
    }
}

#[test]
fn e3_network_presets_apply_and_clear_managed_group_zh_en() {
    #[component]
    fn NetworkPresetHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("e3-net");
        let profiles = make_profiles();
        let step = signal(0_u8);
        let step_controls = controls.clone();

        view()
            .w(px(500.0))
            .h(px(300.0))
            .flex_col()
            .gap_2()
            .child(toolbar_network_preset_popover(profiles, controls))
            .child(
                view()
                    .on_press(move || {
                        let next = step.get() + 1;
                        step.set(next);
                        let preset = match next {
                            1 => NetworkPreset::Offline,
                            2 => NetworkPreset::Slow3g,
                            _ => NetworkPreset::None,
                        };
                        apply_network_preset(profiles, &step_controls, preset);
                    })
                    .child(text("STEP_NET")),
            )
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<NetworkPresetHarness>(Size::new(px(500.0), px(300.0)));

        // Step 1: Offline preset renders badge.
        assert!(tree.press_text(&mut core, "STEP_NET"));
        assert!(tree.has_text(t(lang, "离线", "Offline")));

        // Step 2: Slow 3G preset renders badge.
        assert!(tree.press_text(&mut core, "STEP_NET"));
        assert!(tree.has_text(t(lang, "弱网", "Slow 3G")));

        // Step 3: Reset to None hides badge cleanly.
        assert!(tree.press_text(&mut core, "STEP_NET"));
        assert!(!tree.has_text(t(lang, "弱网", "Slow 3G")));
    }
}

#[component]
fn SessionTabsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("e10-tabs");
    let live_id = seed_http_flow(
        &controls,
        "live.example.com",
        "/v1/a",
        200,
        br#"{"env":"live"}"#,
    );

    let mut imported_sess = session::Session::default();
    let imp_id = imported_sess.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "prod.example.com".into(),
        path: "/v1/a".into(),
        url: "https://prod.example.com/v1/a".into(),
        request_headers: vec![("Host".into(), "prod.example.com".into())],
    });
    imported_sess.set_response(
        imp_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        Some(session::Protocol::Http11),
    );
    imported_sess.append_body(imp_id, Direction::Response, br#"{"env":"prod"}"#);
    imported_sess.mark_finished(imp_id);
    let tab_id = controls
        .session_tabs
        .lock()
        .unwrap()
        .open_session("prod.har".into(), imported_sess)
        .expect("open imported tab");

    let live_snap = controls
        .hub
        .with_session(|s| s.get(live_id).cloned().expect("live flow"));
    controls
        .session_tabs
        .lock()
        .unwrap()
        .set_baseline_ref(LIVE_TAB_ID, live_snap);

    let tabs = signal(session_tab_summaries(&controls, 1));
    let active_tab = signal(tab_id);
    provide_context(SessionTabBarProps {
        controls: controls.clone(),
        tabs,
        active_tab,
        selected: signal(None),
        baseline: signal(baseline_id_for_active_tab(&controls)),
        compose: make_compose(),
        seq_builder: make_seq_builder(),
    });

    view()
        .w(px(700.0))
        .h(px(120.0))
        .flex_col()
        .child(session_tab_bar())
        .child(
            button()
                .on_press({
                    let controls = controls.clone();
                    move |_: &()| tabs.set(session_tab_summaries(&controls, 1))
                })
                .child(text("btn_sync_tabs")),
        )
        .child(text(move || {
            let base_host = resolve_baseline_flow(&controls, None, None)
                .map(|f| f.host)
                .unwrap_or_default();
            format!(
                "ACTIVE:{} TABS:{} BASE:{base_host}",
                active_tab.get(),
                tabs.with(Vec::len)
            )
        }))
}

#[test]
fn e10_session_tabs_switch_close_and_cross_tab_baseline_diff_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<SessionTabsHarness>(Size::new(px(700.0), px(120.0)));

        assert!(tree.has_text_containing(t(lang, "实时会话 (1)", "Live (1)")));
        assert!(tree.has_text_containing("prod.har (1)"));
        assert!(tree.has_text(t(lang, "只读", "RO")));
        assert!(tree.has_text_containing("ACTIVE:1 TABS:2 BASE:live.example.com"));

        assert!(tree.press_matching(&mut core, |s| s.contains(t(lang, "实时会话", "Live"))));
        assert!(tree.has_text_containing("ACTIVE:0 TABS:2 BASE:live.example.com"));

        let ro_label_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| {
                tree.texts
                    .get(id)
                    .is_some_and(|s| s == t(lang, "只读", "RO"))
            })
            .expect("RO badge");
        let mut pill_id = ro_label_id;
        for _ in 0..3 {
            pill_id = tree.parent[&pill_id];
        }
        let close_wrapper_id = *tree.children[&pill_id].last().expect("close sibling");
        let close_btn_id = tree.children[&close_wrapper_id][0];
        tree.press_node(&mut core, close_btn_id);
        assert!(tree.press_text(&mut core, "btn_sync_tabs"));
        assert!(tree.has_text_containing("ACTIVE:0 TABS:1 BASE:live.example.com"));
        assert!(!tree.has_text_containing("prod.har (1)"));
    }
}

#[test]
fn i3_onboarding_card_loads_sample_har_traffic_zh_en() {
    #[component]
    fn SampleHarOnboardingHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("i3-sample");
        let profiles = make_profiles();
        let props = OnboardingProps {
            controls: controls.clone(),
            running: signal(true),
            listen: signal("127.0.0.1:8877".into()),
            ca_ui: make_ca_signals(false),
            use_system_proxy: signal(false),
            adb_count: signal(0),
            flow_total: signal(0),
            onboarding_traffic: signal(OnboardingTraffic::default()),
            compose: make_compose(),
            selected: signal(None),
            profiles,
            install_ca: Rc::new(|| {}),
            toggle_system_proxy: Rc::new(|| {}),
            qr_open: signal(false),
            pending_qr: signal(false),
        };
        let pane_w = signal(560.0_f32);
        let rev = signal(0_u64);
        let count_controls = controls;

        view()
            .w(px(640.0))
            .h(px(760.0))
            .flex_col()
            .child(onboarding_card(props, pane_w))
            .child(
                view()
                    .on_press(move || rev.set(rev.get() + 1))
                    .child(text(move || {
                        let _ = rev.get();
                        let count = count_controls.hub.with_session(|s| s.len());
                        format!("SAMPLE_FLOWS:{count}")
                    })),
            )
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount::<SampleHarOnboardingHarness>(Size::new(px(640.0), px(760.0)));

        let tile_label = t(lang, "加载示例流量", "Load Sample Traffic");
        assert!(
            tree.has_text(tile_label),
            "I3 sample HAR tile missing in {lang:?}"
        );
        assert!(tree.has_text("SAMPLE_FLOWS:0"));

        assert!(tree.press_text(&mut core, tile_label));
        // Refresh counter text node.
        assert!(tree.press_matching(&mut core, |s| s.starts_with("SAMPLE_FLOWS:")));
        assert!(
            !tree.has_text("SAMPLE_FLOWS:0"),
            "I3 clicking Load Sample Traffic should import demo flows in {lang:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 7. allow_hosts denied summary: unlocked (+Allow visible) vs CLI-locked (read-only)
// ---------------------------------------------------------------------------

#[test]
fn allow_hosts_denied_summary_unlocked_and_locked_zh_en() {
    #[component]
    fn AllowDeniedHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        let locked = TEST_LOCKED.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("allow-denied");
        let denied = signal(allow_hosts::AllowDeniedSummary {
            total: 3,
            hosts: vec![
                ("blocked.example.com".into(), 2),
                ("other.example.com".into(), 1),
            ],
        });
        let allow_hosts_sig = signal("api.example.com".to_string());
        let locked_sig = signal(locked);

        view()
            .w(px(420.0))
            .h(px(260.0))
            .flex_col()
            .gap_2()
            .child(allow_denied_summary_section(
                denied,
                allow_hosts_sig,
                locked_sig,
                controls,
            ))
            .child(text(move || format!("ALLOW:{}", allow_hosts_sig.get())))
    }

    let _data_dir_guard = lock_shared_data_dir();
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        TEST_LOCKED.set(false);
        let (mut core, mut tree) = mount::<AllowDeniedHarness>(Size::new(px(420.0), px(260.0)));

        assert!(tree.has_text(t(lang, "已拦截 3 次请求", "3 requests denied")));
        assert!(tree.has_text("blocked.example.com"));
        assert!(tree.has_text("×2"));
        assert!(tree.has_text(t(lang, "+ 允许", "+ Allow")));

        assert!(tree.press_text(&mut core, t(lang, "+ 允许", "+ Allow")));
        assert!(
            tree.has_text_containing("blocked.example.com")
                && tree.has_text_containing("ALLOW:api.example.com"),
            "unlocked +Allow should append host to allow_hosts"
        );
        assert_eq!(
            saved_config().allow_hosts,
            "api.example.com\nblocked.example.com"
        );
        assert!(!ca::data_dir().join("config.toml").exists());
        assert!(ca::data_dir().starts_with(std::env::temp_dir()));

        assert!(tree.press_text(&mut core, t(lang, "清零", "Reset")));
        assert!(!tree.has_text(t(lang, "已拦截 3 次请求", "3 requests denied")));

        // CLI-locked mode: read-only, +Allow must NOT render.
        TEST_LOCKED.set(true);
        let (_core_locked, tree_locked) =
            mount::<AllowDeniedHarness>(Size::new(px(420.0), px(260.0)));
        assert!(tree_locked.has_text(t(lang, "已拦截 3 次请求", "3 requests denied")));
        assert!(tree_locked.has_text("blocked.example.com"));
        assert!(
            !tree_locked.has_text(t(lang, "+ 允许", "+ Allow")),
            "CLI-locked mode must hide +Allow button in {lang:?}"
        );
    }
}

#[test]
fn allow_denied_summary_formats_thousands() {
    #[component]
    fn LargeAllowDeniedHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("allow-denied-large");
        let denied = signal(allow_hosts::AllowDeniedSummary {
            total: 1545,
            hosts: vec![("localhost".into(), 1435), ("www.google.com".into(), 44)],
        });
        view()
            .w(px(420.0))
            .h(px(220.0))
            .child(allow_denied_summary_section(
                denied,
                signal("api.example.com".to_string()),
                signal(false),
                controls,
            ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (_core, tree) = mount::<LargeAllowDeniedHarness>(Size::new(px(420.0), px(220.0)));
        assert!(tree.has_text(t(lang, "已拦截 1,545 次请求", "1,545 requests denied")));
        assert!(tree.has_text("×1,435"));
        assert!(tree.has_text("×44"));
    }
}

#[test]
fn preset_sync_bar_surfaces_unsaved_state_and_opens_presets_zh_en() {
    #[component]
    fn SyncHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("preset-sync-bar");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        profiles.saved.set(vec![config::SavedProfile {
            name: "test".into(),
            filter: "host:api.example.com".into(),
            bypass_hosts: String::new(),
            rules: String::new(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        }]);
        profiles.name.set("test".into());
        profiles.filter.set("host:api.example.com".into());
        profiles.filter_panel_open.set(true);
        let step = signal(0_u8);

        view()
            .w(px(1200.0))
            .h(px(760.0))
            .flex_col()
            .child(
                view()
                    .w_full()
                    .h(px(42.0))
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(saved_filter_menu(profiles, controls.clone(), draft))
                    .child(rules_menu_popover(profiles, controls.clone(), draft))
                    .child(preset_pill_popover(profiles, controls, draft)),
            )
            .child(
                view()
                    .on_press(move || {
                        let next = step.get() + 1;
                        step.set(next);
                        match next {
                            1 => {
                                profiles.filter.set("host:api.example.com path:/v2".into());
                            }
                            2 => {
                                profiles.filter_panel_open.set(false);
                                profiles.panel_open.set(true);
                            }
                            _ => {
                                profiles.panel_open.set(false);
                                profiles.filter_panel_open.set(true);
                                profiles.name.set(String::new());
                            }
                        }
                    })
                    .child(text("SYNC_STEP")),
            )
            .child(text(move || {
                format!(
                    "OPEN:f={},r={},p={}",
                    profiles.filter_panel_open.get(),
                    profiles.panel_open.get(),
                    profiles.preset_panel_open.get()
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<SyncHarness>(Size::new(px(1200.0), px(760.0)));

        // Step 0: Active preset "test" is clean; sync footer stays hidden.
        assert!(!tree.has_text(t(lang, "更新预设", "Update preset")));
        assert!(!tree.has_text(t(lang, "存为预设…", "Save as preset…")));

        // Step 1: Modify filter -> Filter popover surfaces unsaved changed field, Discard, and Update button.
        assert!(tree.press_text(&mut core, "SYNC_STEP"));
        assert!(tree.has_text(t(
            lang,
            "预设「test」未保存：过滤",
            "Preset \"test\" unsaved: Filter",
        )));
        assert!(tree.has_text(t(lang, "丢弃", "Discard")));
        assert!(tree.has_text(t(lang, "更新预设", "Update preset")));

        // Step 2: Open Rules popover -> same quick-update bar & Discard button appear inside Rules popover.
        assert!(tree.press_text(&mut core, "SYNC_STEP"));
        assert!(tree.has_text(t(lang, "直通与上游", "Bypass & Proxy")));
        assert!(tree.has_text(t(lang, "丢弃", "Discard")));
        assert!(tree.has_text(t(lang, "更新预设", "Update preset")));

        // Step 3: Clear preset name with active filter -> shows "Save as preset…" without Discard; clicking opens Presets.
        assert!(tree.press_text(&mut core, "SYNC_STEP"));
        assert!(tree.has_text(t(lang, "存为预设…", "Save as preset…")));
        assert!(!tree.has_text(t(lang, "丢弃", "Discard")));
        assert!(tree.press_text(&mut core, t(lang, "存为预设…", "Save as preset…")));
        assert!(tree.has_text("OPEN:f=false,r=false,p=true"));
    }
}

#[test]
fn title_bar_sidebar_toggle_only_renders_in_split_mode_zh_en() {
    #[component]
    fn SidebarToggleHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("sidebar-toggle");
        let profiles = make_profiles();
        let step = signal(0_u8);

        view()
            .w(px(320.0))
            .h(px(80.0))
            .flex_row()
            .items_center()
            .child(toolbar_sidebar_toggle(
                profiles.layout_mode,
                profiles.sidebar_collapsed,
                controls,
            ))
            .child(
                view()
                    .on_press(move || {
                        let next = step.get() + 1;
                        step.set(next);
                        match next {
                            1 => profiles.sidebar_collapsed.set(true),
                            2 => profiles.layout_mode.set(config::LayoutMode::TopBottom),
                            _ => {
                                profiles.layout_mode.set(config::LayoutMode::Split);
                                profiles.sidebar_collapsed.set(false);
                            }
                        }
                    })
                    .child(text("SIDEBAR_STEP")),
            )
            .child(text(move || {
                format!(
                    "MODE:{:?}:{}",
                    profiles.layout_mode.get(),
                    profiles.sidebar_collapsed.get()
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<SidebarToggleHarness>(Size::new(px(320.0), px(80.0)));
        let canvas_count = |t: &HeadlessTree| {
            t.kinds
                .values()
                .filter(|k| matches!(k, ViewKind::Canvas))
                .count()
        };

        assert!(tree.has_text("MODE:Split:false"));
        assert_eq!(canvas_count(&tree), 1);

        assert!(tree.press_text(&mut core, "SIDEBAR_STEP"));
        assert!(tree.has_text("MODE:Split:true"));
        assert_eq!(canvas_count(&tree), 1);

        assert!(tree.press_text(&mut core, "SIDEBAR_STEP"));
        assert!(tree.has_text("MODE:TopBottom:true"));
        assert_eq!(canvas_count(&tree), 0);

        assert!(tree.press_text(&mut core, "SIDEBAR_STEP"));
        assert!(tree.has_text("MODE:Split:false"));
        assert_eq!(canvas_count(&tree), 1);
    }
}
