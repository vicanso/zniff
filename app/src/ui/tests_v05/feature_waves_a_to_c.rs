use super::*;
use std::cell::Cell;
#[test]
fn a1_filter_rules_and_preset_popovers_mount_independently_zh_en() {
    #[component]
    fn A1Harness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("a1");
        let profiles = make_profiles();
        let draft = make_rule_draft();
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
                                profiles.panel_open.set(false);
                                profiles.preset_panel_open.set(false);
                                profiles.filter_panel_open.set(true);
                            }
                            2 => {
                                profiles.filter_panel_open.set(false);
                                profiles.preset_panel_open.set(false);
                                profiles.panel_open.set(true);
                            }
                            3 => {
                                profiles.filter_panel_open.set(false);
                                profiles.panel_open.set(false);
                                profiles.preset_panel_open.set(true);
                            }
                            _ => {
                                profiles.filter_panel_open.set(false);
                                profiles.panel_open.set(false);
                                profiles.preset_panel_open.set(false);
                            }
                        }
                    })
                    .child(text("STEP_A1")),
            )
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<A1Harness>(Size::new(px(1200.0), px(760.0)));

        // All 3 independent triggers render with localized labels.
        assert!(tree.has_text(t(lang, "过滤", "Filter")));
        assert!(tree.has_text(t(lang, "规则", "Rules")));
        assert!(tree.has_text(t(lang, "预设", "Presets")));

        // Step 1: Open Filter popover only.
        assert!(tree.press_text(&mut core, "STEP_A1"));
        assert!(
            tree.has_text_containing(t(lang, "域名", "Host")),
            "Filter panel should render in {lang:?}"
        );

        // Step 2: Switch to Rules popover only.
        assert!(tree.press_text(&mut core, "STEP_A1"));
        assert!(
            tree.has_text(t(lang, "直通与上游", "Bypass & Proxy")),
            "Rules panel should render in {lang:?}"
        );

        // Step 3: Switch to Preset pill popover only.
        assert!(tree.press_text(&mut core, "STEP_A1"));
        assert!(
            tree.has_text(t(lang, "配置预设", "Presets")) || tree.has_text(t(lang, "保存", "Save")),
            "Preset panel should render in {lang:?}"
        );

        // Step 4: Close all cleanly without disposed-signal panics.
        assert!(tree.press_text(&mut core, "STEP_A1"));
    }
}

// ---------------------------------------------------------------------------
// 2. A2 + A3: All 6 Settings tabs & slimmed More menu (Export / Tools / Help <= 6 items)
// ---------------------------------------------------------------------------

#[test]
fn a2_settings_all_six_tabs_render_and_switch_cleanly_zh_en() {
    thread_local! {
        static TEST_COMMERCIAL: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn SettingsHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("a2-settings");
        let profiles = make_profiles();
        let commercial = TEST_COMMERCIAL.with(Cell::get);
        *controls.commercial_enabled.lock().unwrap() = commercial;
        profiles.commercial_enabled.set(commercial);
        let props = SettingsWindowProps {
            profiles,
            controls,
            ca_ui: make_ca_signals(false),
            running: signal(false),
            listen: signal(String::new()),
            proxy_on: signal(false),
            port_text: signal("8877".into()),
            listen_all: signal(false),
            pretty: signal(true),
            seq_builder: make_seq_builder(),
            rows: signal(Vec::new()),
            compose: make_compose(),
            selected: signal(None),
            shown_phase: signal(Phase::Empty),
            update_state: signal(UpdateState::default()),
            install_ca: Rc::new(|| {}),
            remove_ca: Rc::new(|| {}),
            toggle_proxy: Rc::new(|| {}),
        };
        view()
            .w(px(740.0))
            .h(px(540.0))
            .child(settings_shell(props, false))
    }

    let base_tabs: &[(SettingsTab, &str, &str)] = &[
        (SettingsTab::General, "外观与语言", "Appearance & Language"),
        (
            SettingsTab::Certificate,
            "HTTPS 根证书",
            "HTTPS Root Certificate",
        ),
        (SettingsTab::Network, "监听地址", "Capture Listener"),
        (SettingsTab::Security, "代理认证", "Proxy auth"),
        (SettingsTab::Relay, "中继", "Relay"),
        (SettingsTab::Updates, "版本", "Version"),
    ];

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);

        // Default free build hides the License tab while all 6 core tabs switch cleanly.
        TEST_COMMERCIAL.set(false);
        let (mut core, mut tree) = mount::<SettingsHarness>(Size::new(px(740.0), px(540.0)));
        assert!(!tree.has_text(t(lang, "脚本勾子", "Script Hooks")));
        assert!(!tree.has_text(t(lang, "许可证", "License")));
        for &(tab, zh_marker, en_marker) in base_tabs {
            let (zh_lbl, en_lbl) = tab.label();
            let lbl = t(lang, zh_lbl, en_lbl);
            assert!(
                tree.press_text(&mut core, lbl),
                "should press settings tab {lbl} in {lang:?}"
            );
            let marker = t(lang, zh_marker, en_marker);
            assert!(
                tree.has_text_containing(marker),
                "settings tab {tab:?} should render '{marker}' in {lang:?}; got {:?}",
                tree.all_live_texts()
            );
        }

        // Commercial mode reveals the 7th License tab cleanly.
        TEST_COMMERCIAL.set(true);
        let (mut c_core, mut c_tree) = mount::<SettingsHarness>(Size::new(px(740.0), px(540.0)));
        let (zh_lic, en_lic) = SettingsTab::License.label();
        assert!(c_tree.press_text(&mut c_core, t(lang, zh_lic, en_lic)));
        assert!(c_tree.has_text_containing(t(lang, "当前授权", "License Status")));
    }
}

#[test]
fn a3_more_menu_has_three_groups_each_at_most_six_items_zh_en() {
    #[component]
    fn MoreMenuHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("a3-more");
        let profiles = make_profiles();
        let open = signal(true);
        view().w(px(360.0)).h(px(720.0)).child(more_menu(
            open,
            || {},
            || {},
            || {},
            controls,
            signal(Vec::new()),
            profiles.filter,
            signal(Phase::Empty),
            signal(String::new()),
            profiles,
            make_compose(),
            make_seq_builder(),
            signal(None),
            signal(UpdateState::default()),
        ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (_core, tree) = mount::<MoreMenuHarness>(Size::new(px(360.0), px(720.0)));

        let g1 = t(lang, "导出", "Export");
        let g2 = t(lang, "工具", "Tools");
        let g3 = t(lang, "帮助", "Help");
        assert!(tree.has_text(g1), "missing Export group in {lang:?}");
        assert!(tree.has_text(g2), "missing Tools group in {lang:?}");
        assert!(tree.has_text(g3), "missing Help group in {lang:?}");

        // Locate the items container (parent of the group label's wrapper view) and count rows per group.
        let g1_text_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.texts.get(id).is_some_and(|s| s == g1))
            .expect("group 1 label");
        let g1_wrapper = tree.parent[&g1_text_id];
        let items_container = tree.parent[&g1_wrapper];
        let children = &tree.children[&items_container];

        let mut counts = Vec::new();
        let mut current: Option<usize> = None;
        for &child in children {
            let child_texts = {
                let mut out = Vec::new();
                let mut stack = vec![child];
                while let Some(id) = stack.pop() {
                    if let Some(s) = tree.texts.get(&id) {
                        out.push(s.as_str());
                    }
                    if let Some(kids) = tree.children.get(&id) {
                        stack.extend(kids.iter().copied());
                    }
                }
                out
            };
            if child_texts.len() == 1
                && matches!(child_texts[0], s if s == g1 || s == g2 || s == g3)
            {
                if let Some(c) = current.replace(0) {
                    counts.push(c);
                }
            } else if !child_texts.is_empty()
                && let Some(c) = current.as_mut()
            {
                *c += 1;
            }
        }
        if let Some(c) = current {
            counts.push(c);
        }
        assert_eq!(counts.len(), 3, "expected 3 menu groups, got {counts:?}");
        for (idx, count) in counts.iter().enumerate() {
            assert!(
                *count <= 6,
                "More menu group {} has {} items (> 6) in {lang:?}",
                idx + 1,
                count
            );
        }
    }
}

#[test]
fn more_menu_clear_unstarred_requires_two_step_confirm_and_disables_when_empty_zh_en() {
    fn sample_unpinned_row(id: u64) -> Arc<RowLine> {
        Arc::new(RowLine {
            time: "00:00:00".into(),
            clock: String::new().into(),
            elapsed: "1ms".into(),
            elapsed_nanos: Some(1_000_000),
            size: "12B".into(),
            size_bytes: 12,
            ..make_row(id, "api.example.com", "/v1/ping")
        })
    }

    #[component]
    fn ClearGuardHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("more-clear-guard");
        let profiles = make_profiles();
        let open = signal(true);
        let rows = signal(Vec::<Arc<RowLine>>::new());
        let cleared = signal(0_usize);
        let add_row = rows;
        let check_cleared = cleared;

        view()
            .w(px(360.0))
            .h(px(760.0))
            .flex_col()
            .child(
                view()
                    .on_press(move || add_row.set(vec![sample_unpinned_row(1)]))
                    .child(text("SEED_UNPINNED")),
            )
            .child(text(move || {
                format!("CLEARED:{}:OPEN:{}", check_cleared.get(), open.get())
            }))
            .child(more_menu(
                open,
                || {},
                || {},
                move || cleared.update(|n| *n += 1),
                controls,
                rows,
                profiles.filter,
                signal(Phase::Empty),
                signal(String::new()),
                profiles,
                make_compose(),
                make_seq_builder(),
                signal(None),
                signal(UpdateState::default()),
            ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ClearGuardHarness>(Size::new(px(360.0), px(760.0)));
        let clear_label = t(lang, "清空未星标", "Clear unstarred");
        let confirm_label = t(lang, "再次点击确认清空", "Click again to clear");

        // Disabled when no unpinned flows exist: pressing does not arm confirm or clear.
        assert!(tree.press_text(&mut core, clear_label));
        assert!(!tree.has_text(confirm_label));
        assert!(tree.has_text("CLEARED:0:OPEN:true"));

        // Seed 1 unpinned row -> first click arms 2-step confirmation and keeps menu open.
        assert!(tree.press_text(&mut core, "SEED_UNPINNED"));
        assert!(tree.press_text(&mut core, clear_label));
        assert!(tree.has_text(confirm_label));
        assert!(tree.has_text("CLEARED:0:OPEN:true"));

        // Second click executes clear and dismisses menu.
        assert!(tree.press_text(&mut core, confirm_label));
        assert!(tree.has_text("CLEARED:1:OPEN:false"));
    }
}

// ---------------------------------------------------------------------------
// 3. B1 + B2 + B3: Detail rule hit badges, rule line hit counts, and dry-run preview
// ---------------------------------------------------------------------------

#[test]
fn b1_b2_b3_rule_badges_line_hits_and_dry_run_zh_en() {
    #[component]
    fn RuleInsightsHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        let (_, catalog) = provide_base_contexts(lang);
        let controls = make_controls("b1b2b3");
        seed_http_flow(
            &controls,
            "api.example.com",
            "/v1/orders",
            200,
            br#"{"id":1}"#,
        );
        let profiles = make_profiles();
        profiles
            .rules
            .set("map-local api.example.com/v1 status=201\ndelay nomatch.test 100ms".into());

        // Populate hit counts: line 1 has 2 hits, line 2 has 0 hits.
        let mut cat = FilterSuggestionsCatalog::default();
        cat.rule_line_hits.insert((None, 1), 2);
        catalog.set(cat);

        let shown = make_shown("https://api.example.com/v1/orders", Some(201), "");
        shown.rule_hits.set(vec![session::RuleHit {
            verb: "map-local".into(),
            group_name: None,
            line_no: 1,
        }]);

        let target = RuleEditTarget::from_profiles(profiles);
        let draft = make_rule_draft();
        let dry_draft = signal(Option::<String>::None);
        let step = signal(0_u8);

        view()
            .w(px(680.0))
            .h(px(480.0))
            .flex_col()
            .gap_2()
            .child(detail_rule_badges(shown, profiles, controls.clone()))
            .child(rule_line_strip(
                target,
                controls.clone(),
                draft,
                signal(false),
            ))
            .child(rule_dry_run_strip(target, controls, move || {
                dry_draft.get()
            }))
            .child(text(move || {
                format!(
                    "OPEN:{} FOCUS:{:?}",
                    profiles.panel_open.get(),
                    profiles.focused_rule_line.get()
                )
            }))
            .child(
                view()
                    .on_press(move || {
                        let next = step.get() + 1;
                        step.set(next);
                        if next == 1 {
                            // Switch dry-run draft to a 0-match rule.
                            dry_draft.set(Some("delay never-matches.invalid 50ms".into()));
                        } else {
                            dry_draft.set(None);
                        }
                    })
                    .child(text("TOGGLE_DRY_RUN")),
            )
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<RuleInsightsHarness>(Size::new(px(680.0), px(480.0)));

        // B1: Rule hit badge renders and clicking it opens rules panel focused on line 1.
        assert!(
            tree.has_text_containing("map-local"),
            "B1 badge missing in {lang:?}"
        );
        assert!(tree.press_matching(&mut core, |s| s.contains("map-local") && s.contains("#1")));
        assert!(
            tree.has_text_containing("OPEN:true FOCUS:Some((None, 1))"),
            "clicking B1 badge should focus line 1; texts={:?}",
            tree.all_live_texts()
        );

        // B2: Rule line strip renders line previews and hit count badge (×2 vs 0).
        assert!(tree.has_text_containing("#1 map-local api.example.com/v1"));
        assert!(tree.has_text_containing("#2 delay nomatch.test"));
        assert!(tree.has_text("×2"), "line 1 hit count '×2' should render");
        assert!(tree.has_text("0"), "line 2 hit count '0' should render");

        // B3: Dry-run matching case (while line 1 is active).
        assert!(
            tree.has_text_containing(t(lang, "1 / 1", "1 of 1")),
            "B3 matching dry-run should show 1/1 in {lang:?}; texts={:?}",
            tree.all_live_texts()
        );

        // Toggle comment on a rule line cleanly.
        assert!(tree.press_text(&mut core, "✓"));
        assert!(tree.has_text("#"), "comment toggle should flip ✓ to #");

        // B3: Dry-run 0-match warning case.
        assert!(tree.press_text(&mut core, "TOGGLE_DRY_RUN"));
        assert!(
            tree.has_text_containing(t(lang, "0 条命中", "0 matches")),
            "B3 zero-match dry-run warning should render in {lang:?}; texts={:?}",
            tree.all_live_texts()
        );
    }
}

// ---------------------------------------------------------------------------
// 4. C1 + C2 + C3: ERR repair actions, batch TLS failure banner, 4-step checklist
// ---------------------------------------------------------------------------

#[component]
fn RecoveryAndChecklistHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let ca_trusted = TEST_CA_TRUSTED.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("c1c2c3");
    let profiles = make_profiles();
    let shown = make_shown(
        "https://pinning.example.com/api",
        None,
        "client TLS handshake failed: unknown ca",
    );
    let ca_ui = make_ca_signals(ca_trusted);
    let selected = signal(None);
    provide_context(TlsFailureBannerSignals {
        burst: signal(TlsFailureBurst {
            failure_count: 4,
            distinct_hosts: 2,
            latest_flow_id: 9,
        }),
        dismissed: signal(false),
        ca_status: ca_ui.status,
        controls: controls.clone(),
        selected,
        install_ca: Rc::new(|| {}),
    });
    let onboarding_props = OnboardingProps {
        controls: controls.clone(),
        running: signal(true),
        listen: signal("127.0.0.1:8877".into()),
        ca_ui,
        use_system_proxy: signal(false),
        adb_count: signal(0),
        flow_total: signal(2),
        onboarding_traffic: signal(OnboardingTraffic {
            total_flows: 2,
            has_decrypted_https: ca_trusted,
            has_tls_error: !ca_trusted,
        }),
        compose: make_compose(),
        selected,
        profiles,
        install_ca: Rc::new(|| {}),
        toggle_system_proxy: Rc::new(|| {}),
        qr_open: signal(false),
        pending_qr: signal(false),
    };
    let mode = signal(0_u8);
    view()
        .w(px(640.0))
        .h(px(640.0))
        .flex_col()
        .gap_2()
        .child(tls_failure_banner_from_context())
        .child(error_summary_banner(shown, controls, profiles))
        .child(onboarding_checklist(&onboarding_props))
        .child(text(move || format!("BYPASS:{}", profiles.bypass.get())))
        .child(
            view()
                .on_press(move || {
                    let next = mode.get() + 1;
                    mode.set(next);
                    if next == 1 {
                        shown.status.set(None);
                        shown.error.set("connection refused".into());
                    } else {
                        shown.status.set(Some(407));
                        shown.error.set(String::new());
                    }
                })
                .child(text("NEXT_ERR_KIND")),
        )
}

#[test]
fn c1_c2_c3_error_actions_tls_banner_and_onboarding_checklist_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        for ca_trusted in [false, true] {
            TEST_LANG.set(lang);
            TEST_CA_TRUSTED.set(ca_trusted);
            let (mut core, mut tree) =
                mount::<RecoveryAndChecklistHarness>(Size::new(px(640.0), px(640.0)));

            assert!(tree.has_text_containing(t(
                lang,
                "检测到 4 次 TLS 握手失败",
                "Detected 4 TLS handshake failures"
            )));
            assert!(tree.has_text(t(lang, "加入直通", "Bypass TLS")));
            assert!(tree.press_text(&mut core, t(lang, "加入直通", "Bypass TLS")));
            assert!(tree.has_text_containing("BYPASS:pinning.example.com"));
            assert!(tree.has_text(t(lang, "已在直通名单", "In bypass list")));

            assert!(tree.press_text(&mut core, "NEXT_ERR_KIND"));
            assert!(tree.has_text(t(lang, "检查上游", "Check Upstream")));
            assert!(tree.has_text(t(lang, "添加 resolve", "Add resolve")));

            assert!(tree.press_text(&mut core, "NEXT_ERR_KIND"));
            assert!(tree.has_text(t(lang, "打开安全设置", "Open Security")));
            assert!(tree.has_text(t(lang, "手机扫码", "Mobile QR")));
            assert!(tree.has_text_containing(t(
                lang,
                if ca_trusted {
                    "无法由本机检测是否已信任"
                } else {
                    "客户端信任状态将在首条 HTTPS 时验证"
                },
                if ca_trusted {
                    "cannot be detected from host"
                } else {
                    "verified on first HTTPS"
                },
            )));
            assert!(tree.has_text_containing(if ca_trusted { "3/3" } else { "2/3" }));
        }
    }
}

// ---------------------------------------------------------------------------
// 5. D1 + D2 + D4 + D5 + D6–D8: Empty diag, autocomplete/syntax, shortcuts, toast, appearance
// ---------------------------------------------------------------------------
