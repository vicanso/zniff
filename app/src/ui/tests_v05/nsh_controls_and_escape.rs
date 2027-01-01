use super::*;
use std::cell::Cell;
#[tokio::test]
async fn popover_trigger_tooltips_stay_suppressed_while_open_and_single_escape_closes_zh_en() {
    #[component]
    fn PopoverEscapeHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        provide_popover_dismiss();
        let controls = make_controls("popover-esc");
        let profiles = make_profiles();
        let draft = make_rule_draft();

        view()
            .w(px(960.0))
            .h(px(640.0))
            .flex_row()
            .gap_2()
            .child(saved_filter_menu(profiles, controls.clone(), draft))
            .child(rules_menu_popover(profiles, controls.clone(), draft))
            .child(preset_pill_popover(profiles, controls, draft))
            .child(text(move || {
                format!(
                    "OPEN|{}|{}|{}",
                    profiles.filter_panel_open.get(),
                    profiles.panel_open.get(),
                    profiles.preset_panel_open.get(),
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        // nsh 0.8.0 disables keyboard-focus tooltips on macOS/iOS; pin Os::Linux
        // so keyboard-focus tooltip show/suppress semantics run deterministically on all hosts.
        let (mut core, mut tree) = mount_env::<PopoverEscapeHarness>(
            Size::new(px(960.0), px(640.0)),
            Some(nsh_core::element::Environment {
                os: nsh_core::platform::Os::Linux,
                idiom: nsh_core::platform::Idiom::Desktop,
                reduce_motion: true,
                ..Default::default()
            }),
        );
        let cases = [
            (
                t(lang, "过滤", "Filter"),
                t(lang, "流量过滤", "Traffic Filter"),
                t(lang, "视图流量过滤", "Traffic view filter"),
            ),
            (
                t(lang, "规则", "Rules"),
                t(lang, "直通与上游", "Bypass & Proxy"),
                t(
                    lang,
                    "规则、分组、直通与上游代理",
                    "Rules, groups, TLS bypass & upstream",
                ),
            ),
            (
                t(lang, "预设", "Presets"),
                t(lang, "新建预设", "New preset"),
                t(
                    lang,
                    "切换或保存配置预设（包含过滤与规则）",
                    "Switch or save presets (filter + rules)",
                ),
            ),
        ];

        for (trigger_label, open_marker, tip_substr) in cases {
            let trigger_text_id = tree
                .live_node_ids()
                .into_iter()
                .find(|id| tree.texts.get(id).is_some_and(|s| s == trigger_label))
                .unwrap_or_else(|| panic!("missing trigger {trigger_label} in {lang:?}"));
            let trigger_id = tree.parent[&trigger_text_id];

            // Keyboard focus while closed shows the trigger tooltip hint.
            core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
            core.set_states(trigger_id, nsh_core::tailwind::state::FOCUSED);
            tree.pump(&mut core);
            assert!(
                tree.has_text_containing(tip_substr),
                "closed trigger {trigger_label} tooltip should render on keyboard focus in {lang:?}"
            );

            // Opening the popover immediately hides/disables the trigger tooltip.
            assert!(tree.press_text(&mut core, trigger_label));
            assert!(tree.has_text(open_marker));
            assert!(!tree.has_text("OPEN|false|false|false"));
            assert!(
                !tree.has_text_containing(tip_substr),
                "trigger {trigger_label} tooltip must stay suppressed while open in {lang:?}"
            );

            // Re-focusing the trigger via keyboard while open must NOT surface the tooltip.
            core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
            core.set_states(trigger_id, nsh_core::tailwind::state::FOCUSED);
            tree.pump(&mut core);
            assert!(
                !tree.has_text_containing(tip_substr),
                "re-focused trigger {trigger_label} tooltip must remain disabled while open in {lang:?}"
            );

            // A single Escape keystroke flips the open signal and unmounts the popover immediately.
            assert!(tree.press_escape(&mut core, false));
            assert!(
                tree.has_text("OPEN|false|false|false"),
                "single Escape must close open signal for {trigger_label} in {lang:?}; texts={:?}",
                tree.all_live_texts()
            );
            assert!(
                !tree.has_text(open_marker),
                "single Escape must unmount open {trigger_label} popover in {lang:?}"
            );
        }
    }
}

#[test]
fn batch3_collapsible_headers_and_onboarding_disclosure_toggle_zh_en() {
    #[component]
    fn CollapsibleHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("b3-coll");
        let profiles = make_profiles();
        let folded = signal(0_u8);
        let headers = signal(vec![HeaderLine {
            key: 1,
            name: "x-trace-id".into(),
            value: "val-alpha".into(),
            hint: None,
        }]);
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
        let root = view()
            .w(px(640.0))
            .h(px(720.0))
            .flex_col()
            .gap_2()
            .child(header_section(HeaderSectionProps {
                zh: "响应头",
                en: "Response headers",
                lines: headers,
                loading: signal(false),
                pane_width: signal(520.0),
                folded,
                bit: FOLD_RES_HEADERS,
                controls,
            }))
            .child(text(move || format!("FOLDED:{}", folded.get())));
        #[cfg(not(target_arch = "wasm32"))]
        let root = root.child(onboarding_more_connection_disclosure(&props));
        root
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<CollapsibleHarness>(Size::new(px(640.0), px(720.0)));

        assert!(tree.has_text("FOLDED:0"));
        assert!(tree.has_text("val-alpha"));
        assert!(!tree.has_text(t(lang, "复制代理环境", "Copy Proxy Env")));

        // Toggle response headers collapsible closed & re-open.
        assert!(tree.press_text(&mut core, t(lang, "响应头", "Response headers")));
        assert!(tree.has_text(&format!("FOLDED:{FOLD_RES_HEADERS}")));
        assert!(
            !tree.has_text("val-alpha"),
            "collapsing header_section must unmount header lines in {lang:?}"
        );
        assert!(tree.press_text(&mut core, t(lang, "响应头", "Response headers")));
        assert!(tree.has_text("FOLDED:0"));
        assert!(tree.has_text("val-alpha"));

        // Toggle onboarding disclosure open & closed.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let toggle = t(lang, "更多连接方式", "More connection options");
            let utility = t(lang, "复制代理环境", "Copy Proxy Env");
            assert!(tree.press_text(&mut core, toggle));
            assert!(
                tree.has_text(utility),
                "opening onboarding disclosure must show utility strip in {lang:?}"
            );
            assert!(tree.press_text(&mut core, toggle));
            assert!(
                !tree.has_text(utility),
                "closing onboarding disclosure must hide utility strip in {lang:?}"
            );
        }
    }
}

#[test]
fn batch3_checkbox_redact_toggles_cleanly_zh_en() {
    #[component]
    fn CheckboxHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("b3-chk");
        let menu_open = signal(true);
        let rows = signal(Vec::new());
        let seq_builder = make_seq_builder();
        let compose = make_compose();
        let selected = signal(None);
        let shown_phase = signal(Phase::Empty);
        view()
            .w(px(360.0))
            .h(px(120.0))
            .flex_col()
            .child(menu_redact_row(
                menu_open,
                controls,
                rows,
                seq_builder,
                compose,
                selected,
                shown_phase,
            ))
            .child(text(move || {
                format!("REDACT:{}", seq_builder.redact_export.get())
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<CheckboxHarness>(Size::new(px(360.0), px(120.0)));
        tree.pump(&mut core);
        let label = t(lang, "导出/分享脱敏", "Redact exports");
        assert!(tree.has_text("REDACT:false"));
        assert!(tree.press_text(&mut core, label));
        assert!(
            tree.has_text("REDACT:true"),
            "pressing redact checkbox must check in {lang:?}"
        );
        assert!(tree.press_text(&mut core, label));
        assert!(
            tree.has_text("REDACT:false"),
            "pressing redact checkbox again must uncheck in {lang:?}"
        );
    }
}

#[test]
fn batch3_radio_groups_switch_layout_theme_and_language_cleanly() {
    #[component]
    fn RadioGroupHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        let (appearance, _) = provide_base_contexts(lang);
        let controls = make_controls("b3-radio");
        let profiles = make_profiles();
        let langs = ui_langs();
        view()
            .w(px(480.0))
            .h(px(240.0))
            .flex_col()
            .gap_1()
            .child(settings_layout_row(profiles.layout_mode, controls.clone()))
            .child(menu_theme_row(controls.clone()))
            .child(menu_lang_row(controls))
            .child(text(move || {
                format!(
                    "RADIO|{:?}|{:?}|{:?}",
                    profiles.layout_mode.get(),
                    appearance.theme_mode.get(),
                    langs.get()
                )
            }))
    }

    TEST_LANG.set(Lang::Zh);
    let (mut core, mut tree) = mount::<RadioGroupHarness>(Size::new(px(480.0), px(240.0)));
    tree.pump(&mut core);
    assert!(tree.has_text("RADIO|Split|System|Some(Zh)"));

    // Pressing already-selected radio stays idempotent; pressing sibling selects it exclusively.
    let _ = tree.press_text(&mut core, "左右分栏");
    assert!(tree.has_text("RADIO|Split|System|Some(Zh)"));
    assert!(tree.press_text(&mut core, "上下分栏"));
    assert!(tree.has_text("RADIO|TopBottom|System|Some(Zh)"));

    assert!(tree.press_text(&mut core, "深色"));
    assert!(tree.has_text("RADIO|TopBottom|Dark|Some(Zh)"));
    assert!(tree.press_text(&mut core, "浅色"));
    assert!(tree.has_text("RADIO|TopBottom|Light|Some(Zh)"));

    assert!(tree.press_text(&mut core, "EN"));
    assert!(tree.has_text("RADIO|TopBottom|Light|Some(En)"));
    assert!(tree.has_text("Top / Bottom"));
    assert!(tree.press_text(&mut core, "中文"));
    assert!(tree.has_text("RADIO|TopBottom|Light|Some(Zh)"));
}

#[test]
fn batch3_link_chip_handles_open_in_both_languages() {
    #[component]
    fn LinkHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("b3-link");
        let opened = signal(String::new());
        view()
            .w(px(360.0))
            .h(px(120.0))
            .flex_row()
            .gap_2()
            .child(about_link_chip(
                Glyph::DeviceDesktop,
                tr("官网", "Website"),
                "https://vicanso.dev",
                controls,
            ))
            .child(
                link()
                    .href("https://vicanso.dev")
                    .open_with(LinkOpenWith::App)
                    .on_open(move |href: &SharedString| opened.set(href.to_string()))
                    .child(text("LINK_OPEN_PROBE")),
            )
            .child(text(move || format!("OPENED:{}", opened.get())))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<LinkHarness>(Size::new(px(360.0), px(120.0)));
        tree.pump(&mut core);
        assert!(tree.has_text(t(lang, "官网", "Website")));
        assert!(tree.has_text("OPENED:"));
        assert!(tree.press_text(&mut core, "LINK_OPEN_PROBE"));
        assert!(
            tree.has_text("OPENED:https://vicanso.dev"),
            "nsh_base::link with LinkOpenWith::App must fire on_open with href in {lang:?}"
        );
    }
}

#[test]
fn facet_drawer_sheet_escape_closes_even_while_editing_zh_en() {
    use crate::session::{FacetEntry, FacetKind, SessionFacets};

    #[component]
    fn FacetSheetEscapeHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let facets = signal(SessionFacets {
            domains: vec![FacetEntry {
                label: "api.vicanso.dev".into(),
                token: "api.vicanso.dev".into(),
                kind: FacetKind::Domain,
                count: 1,
                error_count: 0,
            }],
            apps: vec![],
        });
        let facets_open = signal(false);
        let facet_tab = signal(0_u8);
        let filter = signal(String::new());
        on_key("escape", move |_| {
            if facets_open.get() {
                facets_open.set(false);
            }
        });
        view()
            .w(px(520.0))
            .h(px(640.0))
            .child(facet_quick_bar(facets, facets_open, facet_tab, filter))
            .child(facet_drawer_overlay(
                facets,
                facets_open,
                facet_tab,
                filter,
                move || facets_open.get(),
                || 360.0,
            ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<FacetSheetEscapeHarness>(Size::new(px(520.0), px(640.0)));
        let domains_btn = t(lang, "域名 (1)", "Domains (1)");

        assert!(!tree.has_text("api.vicanso.dev"));
        assert!(tree.press_text(&mut core, domains_btn));
        assert!(tree.has_text("api.vicanso.dev"));

        assert!(
            tree.press_escape(&mut core, true),
            "Escape while editing must still fire Sheet binding in {lang:?}"
        );
        assert!(
            !tree.has_text("api.vicanso.dev"),
            "Sheet must close on Escape even when editing in {lang:?}"
        );

        assert!(tree.press_text(&mut core, domains_btn));
        assert!(tree.has_text("api.vicanso.dev"));
        assert!(tree.press_escape(&mut core, false));
        assert!(
            !tree.has_text("api.vicanso.dev"),
            "Sheet must close on normal Escape in {lang:?}"
        );
    }
}

#[test]
fn rules_select_escape_closes_dropdown_before_parent_modal_zh_en() {
    #[component]
    fn SelectEscapeHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let panel_open = signal(true);
        let draft = make_rule_draft();
        draft.kind.set(6);
        on_key("escape", move |_| {
            if panel_open.get() {
                panel_open.set(false);
            }
        });
        view()
            .w(px(640.0))
            .h(px(640.0))
            .child(when(
                move || panel_open.get(),
                move || quick_kind_dropdown(draft),
            ))
            .child(text(move || format!("PANEL|{}", panel_open.get())))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<SelectEscapeHarness>(Size::new(px(640.0), px(640.0)));
        let (kind_zh, kind_en) = quick_kind(6).label();
        let trigger_label = match lang {
            Lang::Zh => kind_zh,
            Lang::En => kind_en,
        };
        let group_label = t(lang, "内容改写", "Content Rewrite");

        assert!(tree.has_text("PANEL|true"));
        assert!(!tree.has_text(group_label));
        assert!(tree.press_text(&mut core, trigger_label));
        assert!(
            tree.has_text(group_label),
            "Select dropdown must open on trigger press in {lang:?}"
        );

        // First Escape closes only the Select dropdown, leaving parent panel open.
        assert!(tree.press_escape(&mut core, false));
        assert!(
            !tree.has_text(group_label),
            "first Escape must close Select dropdown in {lang:?}"
        );
        assert!(
            tree.has_text("PANEL|true"),
            "first Escape must not close parent panel in {lang:?}"
        );

        // Second Escape falls through to the parent panel's Escape handler.
        assert!(tree.press_escape(&mut core, false));
        assert!(
            tree.has_text("PANEL|false"),
            "second Escape must close parent panel in {lang:?}"
        );
    }
}

#[test]
fn nested_overlay_escape_closes_innermost_first_zh_en() {
    #[component]
    fn NestedEscapeHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        provide_popover_dismiss();
        let root_count = signal(0_u32);
        let outer = signal(true);
        let inner = signal(true);
        on_key("escape", move |_| root_count.update(|n| *n += 1));
        bind_popover_dismiss(outer);
        bind_escape_while(
            move || inner.get(),
            nsh_core::keymap::When::Always,
            move || inner.set(false),
        );
        view()
            .w(px(640.0))
            .h(px(480.0))
            .child(
                button()
                    .on_press(move |_: &()| inner.set(true))
                    .child(text("REOPEN_INNER")),
            )
            .child(text(move || format!("ROOT|{}", root_count.get())))
            .child(text(move || {
                format!("OVERLAY|{}|{}", outer.get(), inner.get())
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<NestedEscapeHarness>(Size::new(px(640.0), px(480.0)));
        assert!(tree.has_text("ROOT|0"));
        assert!(tree.has_text("OVERLAY|true|true"));

        // (a) Editing: inner (When::Always) closes; outer (When::Auto) stays open.
        assert!(tree.press_escape(&mut core, true));
        assert!(tree.has_text("OVERLAY|true|false"));
        assert!(tree.has_text("ROOT|0"));

        // (b) Reopen inner, then non-editing Esc closes inner -> outer -> (c) root.
        assert!(tree.press_text(&mut core, "REOPEN_INNER"));
        assert!(tree.has_text("OVERLAY|true|true"));

        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text("OVERLAY|true|false"));
        assert!(tree.has_text("ROOT|0"));

        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text("OVERLAY|false|false"));
        assert!(tree.has_text("ROOT|0"));

        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text("ROOT|1"));
    }
}

#[test]
fn shortcuts_modal_escape_closes_via_own_binding_zh_en() {
    #[component]
    fn ShortcutsEscapeHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let open = signal(true);
        view()
            .w(px(800.0))
            .h(px(640.0))
            .child(shortcuts_modal(open))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<ShortcutsEscapeHarness>(Size::new(px(800.0), px(640.0)));
        let title = t(lang, "导航与视图", "Navigation & View");
        assert!(tree.has_text(title));

        assert!(tree.press_escape(&mut core, false));
        assert!(
            !tree.has_text(title),
            "shortcuts_modal must close on its own Escape binding in {lang:?}"
        );
    }
}

#[test]
fn quick_filter_chips_are_toggles_and_flip_filter_zh_en() {
    #[component]
    fn ToggleChipHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let filter = signal(String::new());
        view()
            .w(px(360.0))
            .h(px(120.0))
            .child(toggle_group().flex_row().gap_1p5().child(filter_chip(
                filter,
                "慢请求",
                "Slow",
                "slow:",
                SLOW_ALIASES,
            )))
            .child(text(move || format!("FILTER|{}", filter.get())))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ToggleChipHarness>(Size::new(px(360.0), px(120.0)));
        tree.pump(&mut core);
        let label = t(lang, "慢请求", "Slow");
        let text_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.texts.get(id).is_some_and(|s| s == label))
            .expect("chip label");
        let chip_id = tree.parent[&text_id];

        assert!(tree.has_text("FILTER|"));
        assert_eq!(
            tree.pressed.get(&chip_id),
            Some(&Some(nsh_core::Checked::False)),
            "initial toggle chip pressed state must be False in {lang:?}"
        );

        assert!(tree.press_text(&mut core, label));
        assert!(tree.has_text("FILTER|slow:"));
        assert_eq!(
            tree.pressed.get(&chip_id),
            Some(&Some(nsh_core::Checked::True)),
            "active toggle chip pressed state must be True in {lang:?}"
        );

        assert!(tree.press_text(&mut core, label));
        assert!(tree.has_text("FILTER|"));
        assert_eq!(
            tree.pressed.get(&chip_id),
            Some(&Some(nsh_core::Checked::False)),
            "deactivated toggle chip pressed state must return to False in {lang:?}"
        );
    }
}

#[component]
fn EscapeWhileEditingAndToastHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let _dismiss = provide_popover_dismiss();
    let controls = make_controls("esc-editing-toast");
    let profiles = make_profiles();
    let compose = make_compose();
    let seq_builder = make_seq_builder();
    let shown = make_shown("https://api.vicanso.dev/v1/health", Some(200), "");
    let rows = signal(Vec::new());
    let selected = signal(None::<u64>);
    let baseline = signal(None::<u64>);
    let filter = signal(String::new());
    let pretty = signal(true);
    let running = signal(false);
    let proxy_on = signal(false);
    let marker_open = signal(true);
    let palette_open = signal(false);
    let watch_open = signal(false);

    let toast_manager = stored(ToastManager::<u64, StatusMsg>::new(ToastMotion::sonner()));
    let initial_toasts = toast_manager.with(|m| {
        m.push(
            1_u64,
            StatusMsg::ClearedFlows { count: 1 },
            ToastOptions::timeout(Some(Duration::from_millis(5000))),
            nsh_core::time::now(),
        );
        m.visible(3)
            .map(|(id, data, status)| (*id, data.clone(), status))
            .collect::<Vec<_>>()
    });
    let toast_shown = signal(initial_toasts);

    view()
        .w(px(900.0))
        .h(px(640.0))
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(move |_: &()| watch_open.set(true))
                        .child(text("OPEN_WATCH")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| palette_open.set(true))
                        .child(text("OPEN_PALETTE")),
                ),
        )
        .child(text(move || {
            format!(
                "STATE|m={}|p={}|w={}",
                marker_open.get(),
                palette_open.get(),
                watch_open.get()
            )
        }))
        .child(watch_popover(WatchPopoverProps {
            open: watch_open,
            rules: signal(Vec::new()),
            eval: signal(crate::watch::WatchEvaluation::default()),
            effective_filter: filter,
            list_filter: signal(String::new()),
            selected,
            active_tab: signal(0_u64),
            baseline,
            primary_filter: signal(String::new()),
            filter_enabled: signal(true),
            controls: controls.clone(),
        }))
        .child(marker_modal(marker_open, controls.clone()))
        .child(command_palette_modal(
            palette_open,
            signal(false),
            element_ref(),
            controls.clone(),
            running,
            proxy_on,
            rows,
            filter,
            pretty,
            profiles,
            compose,
            seq_builder,
            selected,
            baseline,
            shown,
        ))
        .child(toast_overlay(
            toast_shown,
            signal(1_u64),
            ToastStackState::new(),
            toast_manager,
            controls,
        ))
}

#[test]
fn escape_closes_marker_command_palette_and_watch_while_editing_and_toast_visible() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<EscapeWhileEditingAndToastHarness>(Size::new(px(900.0), px(640.0)));

        assert!(tree.has_text("STATE|m=true|p=false|w=false"));
        assert!(tree.press_escape(&mut core, true));
        assert!(tree.has_text("STATE|m=false|p=false|w=false"));

        assert!(tree.press_text(&mut core, "OPEN_WATCH"));
        assert!(tree.has_text("STATE|m=false|p=false|w=true"));
        assert!(tree.press_escape(&mut core, true));
        assert!(tree.has_text("STATE|m=false|p=false|w=false"));

        assert!(tree.press_text(&mut core, "OPEN_WATCH"));
        assert!(tree.press_text(&mut core, "OPEN_PALETTE"));
        assert!(tree.has_text("STATE|m=false|p=true|w=false"));
        assert!(tree.press_escape(&mut core, true));
        assert!(tree.has_text("STATE|m=false|p=false|w=false"));
    }
}

#[test]
fn marker_modal_submit_and_detached_spawn_survive_immediate_modal_close() {
    #[component]
    fn MarkerSubmitHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("marker-submit");
        let open = signal(true);
        let attached_ran = signal(false);
        let detached_ran = signal(false);
        let hub_for_count = controls.hub.clone();
        let refresh = signal(0_u64);
        view()
            .w(px(720.0))
            .h(px(520.0))
            .flex_col()
            .child(marker_modal(open, controls))
            .child(when(
                move || !open.get(),
                move || {
                    view().child(
                        button()
                            .on_press(move |_: &()| {
                                refresh.update(|n| *n += 1);
                            })
                            .child(text("SYNC_COUNT")),
                    )
                },
            ))
            .child(when(
                move || !detached_ran.get(),
                move || {
                    let close_flag = signal(true);
                    when(
                        move || close_flag.get(),
                        move || {
                            button()
                                .on_press(move |_: &()| {
                                    // Attached spawn is cancelled when `close_flag.set(false)`
                                    // disposes this `when(...)` owner.
                                    nsh_core::prelude::spawn(async move {
                                        attached_ran.set(true);
                                    });
                                    // Detached spawn (`hub_web::spawn_detached`) survives disposal.
                                    nsh_core::prelude::Owner::detached().run(|| {
                                        nsh_core::prelude::spawn(async move {
                                            detached_ran.set(true);
                                        });
                                    });
                                    close_flag.set(false);
                                })
                                .child(text("RUN_DETACHED"))
                        },
                    )
                },
            ))
            .child(text(move || {
                let _ = refresh.get();
                let (count, last) = hub_for_count.with_session(|s| {
                    (
                        s.len(),
                        s.iter().last().map(|f| f.path.clone()).unwrap_or_default(),
                    )
                });
                format!(
                    "MARKERS|open={}|count={}|last={}|attached={}|detached={}",
                    open.get(),
                    count,
                    last,
                    attached_ran.get(),
                    detached_ran.get()
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<MarkerSubmitHarness>(Size::new(px(720.0), px(520.0)));

        assert!(tree.has_text("MARKERS|open=true|count=0|last=|attached=false|detached=false"));
        let submit_label = t(lang, "插入标记", "Add marker");
        assert!(tree.press_text(&mut core, submit_label));
        assert!(tree.press_text(&mut core, "SYNC_COUNT"));
        let expected_default = t(lang, "时间标记", "Marker");
        assert!(
            tree.has_text(&format!(
                "MARKERS|open=false|count=1|last={expected_default}|attached=false|detached=false"
            )),
            "clicking {submit_label} must add marker and close modal in {lang:?}"
        );

        assert!(tree.press_text(&mut core, "RUN_DETACHED"));
        core.run_component_tasks();
        tree.pump(&mut core);
        assert!(
            tree.has_text(&format!(
                "MARKERS|open=false|count=1|last={expected_default}|attached=false|detached=true"
            )),
            "attached spawn should cancel while detached spawn completes after when-owner disposal"
        );
    }
}
