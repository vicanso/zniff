use super::*;
use nsh_core::{EventKind, EventPayload, NodeId, ViewKind};
use std::cell::Cell;
use std::collections::HashMap;
#[test]
fn narrow_split_layout_keeps_status_column_visible_without_overriding_user_widths() {
    let shown = ListColumns::from_config(&config::Config::default());

    // 780px Split layout (sidebar auto-collapses < 880px): list pane clamps to 440px.
    let list_w_780 = clamp_list_px_for_layout(
        config::LIST_WIDTH_DEFAULT as f32,
        780.0,
        config::LayoutMode::Split,
        0.0,
    );
    assert_eq!(list_w_780, 440.0);

    let cols = flow_table_columns_for_layout(shown, &HashMap::new(), false, list_w_780);
    let width_of = |key: &str| {
        cols.iter()
            .find(|c| !c.hidden && c.key.as_ref() == key)
            .and_then(|c| c.width)
            .map(|p| p.0)
            .unwrap_or(0.0)
    };
    let core_total = width_of("id") + width_of("method") + width_of("path") + width_of("status");
    assert_eq!(width_of("status"), 52.0);
    assert!(
        core_total <= list_w_780 - 8.0,
        "core columns ({core_total}px) must fit within 780px split pane ({list_w_780}px)"
    );
    assert!(width_of("path") >= 120.0 && width_of("path") < 300.0);

    // Wide 1280px Split pane keeps default path width (300px) intact.
    let wide_cols = flow_table_columns_for_layout(shown, &HashMap::new(), false, 660.0);
    let wide_path = wide_cols
        .iter()
        .find(|c| !c.hidden && c.key.as_ref() == "path")
        .and_then(|c| c.width)
        .map(|p| p.0);
    assert_eq!(wide_path, Some(300.0));

    // User-resized path width is respected and never auto-shrunk.
    let mut custom = HashMap::new();
    custom.insert("path".to_string(), 320_u32);
    let custom_cols = flow_table_columns_for_layout(shown, &custom, false, list_w_780);
    let custom_path = custom_cols
        .iter()
        .find(|c| !c.hidden && c.key.as_ref() == "path")
        .and_then(|c| c.width)
        .map(|p| p.0);
    assert_eq!(custom_path, Some(320.0));
}

#[test]
fn default_1200_split_layout_fits_elapsed_column_without_clipping() {
    let shown = ListColumns::from_config(&config::Config::default());
    let list_w_1200 = clamp_list_px_for_layout(
        config::LIST_WIDTH_DEFAULT as f32,
        1200.0,
        config::LayoutMode::Split,
        config::SIDEBAR_WIDTH_DEFAULT as f32,
    );
    assert_eq!(list_w_1200, 576.0);

    let cols = flow_table_columns_for_layout(shown, &HashMap::new(), false, list_w_1200);
    let width_of = |key: &str| {
        cols.iter()
            .find(|c| !c.hidden && c.key.as_ref() == key)
            .and_then(|c| c.width)
            .map(|p| p.0)
            .unwrap_or(0.0)
    };
    assert_eq!(width_of("path"), 280.0);
    assert_eq!(width_of("elapsed"), 54.0);
    let up_to_elapsed = width_of("id")
        + width_of("method")
        + width_of("path")
        + width_of("status")
        + width_of("gap")
        + width_of("elapsed");
    assert!(
        up_to_elapsed <= list_w_1200 - 8.0,
        "columns up to elapsed ({up_to_elapsed}px) must fit within 1200px split pane ({list_w_1200}px)"
    );
}

#[test]
fn zoomed_split_layout_scales_metric_columns_and_fits_elapsed_without_collision() {
    let shown = ListColumns::from_config(&config::Config::default());
    let width_of = |cols: &[DataTableColumn], key: &str| {
        cols.iter()
            .find(|c| !c.hidden && c.key.as_ref() == key)
            .and_then(|c| c.width)
            .map(|p| p.0)
            .unwrap_or(0.0)
    };

    let cols_120 = flow_table_columns_for_layout_scaled(shown, &HashMap::new(), false, 660.0, 1.2);
    assert_eq!(width_of(&cols_120, "gap"), 72.0);
    assert_eq!(width_of(&cols_120, "elapsed"), 65.0);
    let total_120: f32 = ["id", "method", "path", "status", "gap", "elapsed"]
        .into_iter()
        .map(|k| width_of(&cols_120, k))
        .sum();
    assert!(
        total_120 <= 660.0 - 8.0,
        "120% zoomed 1280px split columns ({total_120}px) must fit within 660px pane"
    );

    let list_w_1200 = clamp_list_px_for_layout(
        config::LIST_WIDTH_DEFAULT as f32,
        1200.0,
        config::LayoutMode::Split,
        config::SIDEBAR_WIDTH_DEFAULT as f32,
    );
    let cols_120_1200 =
        flow_table_columns_for_layout_scaled(shown, &HashMap::new(), false, list_w_1200, 1.2);
    let total_120_1200: f32 = ["id", "method", "path", "status", "gap", "elapsed"]
        .into_iter()
        .map(|k| width_of(&cols_120_1200, k))
        .sum();
    assert!(
        total_120_1200 <= list_w_1200 - 8.0,
        "120% zoomed 1200px split columns ({total_120_1200}px) must fit within {list_w_1200}px pane"
    );

    let cols_150 = flow_table_columns_for_layout_scaled(shown, &HashMap::new(), false, 660.0, 1.5);
    assert_eq!(width_of(&cols_150, "gap"), 90.0);
    assert_eq!(width_of(&cols_150, "elapsed"), 81.0);
}

#[component]
fn A11yControlsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("a11y-controls");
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
    let draft = make_rule_draft();
    let backdrop_closed = signal(false);
    let sample_val = signal(String::new());
    view()
        .w(px(900.0))
        .h(px(400.0))
        .flex_col()
        .gap_2()
        .child(
            ui_modal_backdrop(move || backdrop_closed.set(true))
                .child(text("BACKDROP_INNER_MARKER")),
        )
        .child(
            ui_input_a11y(input(), tr("测试域名输入", "Test host input"))
                .value(move || sample_val.get())
                .placeholder(tr("输入 api.vicanso.dev", "Enter api.vicanso.dev")),
        )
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
        .child(quick_kind_dropdown(draft))
        .child(text(move || {
            format!("BACKDROP_CLOSED|{}", backdrop_closed.get())
        }))
}

#[test]
fn a11y_backdrop_hidden_inputs_labeled_and_native_layout_and_kind_controls() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<A11yControlsHarness>(Size::new(px(900.0), px(400.0)));
        tree.pump(&mut core);

        let marker_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| {
                tree.texts
                    .get(id)
                    .is_some_and(|s| s == "BACKDROP_INNER_MARKER")
            })
            .expect("backdrop marker");
        let backdrop_id = tree.parent[&marker_id];
        assert_eq!(tree.elements_hidden.get(&backdrop_id), Some(&true));
        assert_eq!(tree.focusable.get(&backdrop_id), Some(&Some(false)));
        assert!(tree.press_text(&mut core, "BACKDROP_INNER_MARKER"));
        assert!(tree.has_text("BACKDROP_CLOSED|true"));

        let expected_input_label = t(lang, "测试域名输入", "Test host input");
        let input_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.kinds.get(id) == Some(&ViewKind::Input))
            .expect("input node");
        assert_eq!(
            tree.labels.get(&input_id).and_then(|l| l.as_deref()),
            Some(expected_input_label)
        );
        assert_eq!(tree.roles.get(&input_id), Some(&AccessibilityRole::Textbox));

        let kind_label = t(lang, "选择规则类型", "Select rule type");
        let combobox_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(kind_label))
            .expect("quick_kind_dropdown combobox");
        assert_eq!(
            tree.roles.get(&combobox_id),
            Some(&AccessibilityRole::Combobox)
        );

        assert!(tree.press_label(&mut core, t(lang, "更多", "More")));
        for (zh, en) in [
            ("左右分栏", "Left / Right split"),
            ("上下分栏", "Top / Bottom split"),
            ("自定义布局…", "Custom layouts…"),
        ] {
            let expected = t(lang, zh, en);
            let btn = tree
                .live_node_ids()
                .into_iter()
                .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(expected))
                .unwrap_or_else(|| panic!("layout button `{expected}`"));
            assert_eq!(tree.roles.get(&btn), Some(&AccessibilityRole::Button));
        }
    }
}

struct ConfigFileCleanup(std::path::PathBuf);

impl Drop for ConfigFileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(name) = self.0.file_name().and_then(|n| n.to_str()) {
            let _ = std::fs::remove_file(self.0.with_file_name(format!("{name}.broken")));
        }
    }
}

#[component]
fn ConfigBrokenBarHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("cfg-broken-bar");
    let cfg_dir = ca::data_dir();
    let dev = config::is_dev_mode();
    let cfg_path = config::config_path_for(&cfg_dir, dev);
    let _ = std::fs::create_dir_all(&cfg_dir);
    std::fs::write(&cfg_path, "listen_port = [broken toml\n").expect("write broken config");
    *controls.config_path.lock().unwrap() = cfg_path.display().to_string();
    *controls.config_error.lock().unwrap() = Some("invalid array syntax".to_string());

    let config_broken = signal(Some("invalid array syntax".to_string()));
    let config_broken_dismissed = signal(false);
    let profiles = make_profiles();
    let port_text = signal("8878".to_string());
    let listen_all = signal(false);
    let bar_controls = controls.clone();
    let check_controls = controls;

    view()
        .w(px(900.0))
        .h(px(240.0))
        .flex_col()
        .child(when(
            move || config_broken.get().is_some() && !config_broken_dismissed.get(),
            move || {
                config_broken_bar(
                    config_broken,
                    config_broken_dismissed,
                    profiles,
                    port_text,
                    listen_all,
                    bar_controls.clone(),
                )
            },
        ))
        .child(footer_config_error_button(
            config_broken,
            config_broken_dismissed,
        ))
        .child(text(move || {
            let ctrl_err = check_controls
                .config_error
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default();
            format!(
                "CFG_STATE|broken={}|dismissed={}|ctrl_err={}",
                config_broken.get().is_some(),
                config_broken_dismissed.get(),
                ctrl_err
            )
        }))
}

#[test]
fn config_broken_bar_dismiss_reopen_and_backup_reset_clears_error_zh_en() {
    let _data_dir_guard = lock_shared_data_dir();
    let cfg_cleanup = ConfigFileCleanup(config::config_path_for(
        &ca::data_dir(),
        config::is_dev_mode(),
    ));
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ConfigBrokenBarHarness>(Size::new(px(900.0), px(240.0)));
        tree.pump(&mut core);

        let reset_label = t(lang, "备份并重置", "Backup & reset");
        let footer_label = t(lang, "配置错误", "Config error");
        let dismiss_label = t(lang, "隐藏横幅", "Dismiss banner");

        // 1. Initial broken state shows both banner and footer indicator.
        assert!(tree.has_text(reset_label));
        assert!(tree.has_text(footer_label));
        assert!(
            tree.has_text("CFG_STATE|broken=true|dismissed=false|ctrl_err=invalid array syntax")
        );

        // 2. Dismiss hides banner while keeping footer reopen pill visible.
        assert!(tree.press_label(&mut core, dismiss_label));
        assert!(!tree.has_text(reset_label));
        assert!(tree.has_text(footer_label));
        assert!(
            tree.has_text("CFG_STATE|broken=true|dismissed=true|ctrl_err=invalid array syntax")
        );

        // 3. Clicking footer `Config error` / `配置错误` pill reopens banner.
        assert!(tree.press_text(&mut core, footer_label));
        assert!(tree.has_text(reset_label));
        assert!(
            tree.has_text("CFG_STATE|broken=true|dismissed=false|ctrl_err=invalid array syntax")
        );

        // 4. Clicking `Backup & reset` / `备份并重置` clears banner, footer pill, and error state.
        assert!(tree.press_text(&mut core, reset_label));
        assert!(!tree.has_text(reset_label));
        assert!(!tree.has_text(footer_label));
        assert!(tree.has_text("CFG_STATE|broken=false|dismissed=false|ctrl_err="));

        // Verify valid replacement config was written inside the isolated test data dir.
        let cfg_dir = ca::data_dir();
        let (_cfg, load_err) = config::load_mode_ext(&cfg_dir, config::is_dev_mode());
        assert!(
            load_err.is_none(),
            "reset config must parse cleanly in {lang:?}: {:?}",
            load_err
        );
    }
    drop(cfg_cleanup);
}

#[component]
fn FontSettingsHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let font = mono_font();
    let controls = make_controls("font-settings");
    view()
        .w(px(760.0))
        .h(px(720.0))
        .flex_col()
        .child(settings_font_section(controls))
        .child(text(move || {
            let current = theme();
            format!(
                "FONT_STATE|preset={}|ui={}|mono={}|sans_tok={}|mono_tok={}",
                font.preset.get().as_str(),
                font.ui_font.get(),
                font.mono_font.get(),
                current.font_sans.as_deref().unwrap_or("<none>"),
                current.font_mono.as_deref().unwrap_or("<none>"),
            )
        }))
}

#[test]
fn font_settings_preset_override_partial_preservation_blur_and_escape_zh_en() {
    let find_input_by_placeholder = |tree: &HeadlessTree, needle: &str| -> NodeId {
        tree.kinds
            .iter()
            .find_map(|(id, kind)| {
                (*kind == nsh_core::ViewKind::Input
                    && tree
                        .placeholders
                        .get(id)
                        .is_some_and(|p| p.contains(needle)))
                .then_some(*id)
            })
            .unwrap_or_else(|| panic!("missing input with placeholder `{needle}`"))
    };

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<FontSettingsHarness>(Size::new(px(760.0), px(720.0)));

        let customized_badge = t(lang, "已自定义", "Customized");
        let dev_pill = t(lang, "开发者", "Developer");
        let select_ui_label = t(lang, "选择界面字体", "Select UI font");
        let reset_label = t(lang, "恢复默认", "Reset");
        let ui_input_id = find_input_by_placeholder(&tree, "Inter");
        let mono_input_id = find_input_by_placeholder(&tree, "Fira Code");

        assert!(tree.has_text_containing("FONT_STATE|preset=default|ui=|mono=|sans_tok=<none>|"));
        assert!(!tree.has_text(customized_badge));

        let custom_ui = "Inter, PingFang SC, sans-serif";
        let custom_mono = "Fira Code, Menlo, monospace";
        tree.set_input_text(
            &mut core,
            ui_input_id,
            EventKind::SubmitEditing,
            custom_ui,
            1,
        );
        tree.set_input_text(
            &mut core,
            mono_input_id,
            EventKind::SubmitEditing,
            custom_mono,
            1,
        );
        assert!(tree.has_text(customized_badge));
        assert!(tree.has_text_containing(&format!(
            "ui={custom_ui}|mono={custom_mono}|sans_tok={custom_ui}|mono_tok={custom_mono}"
        )));

        tree.set_input_text(
            &mut core,
            mono_input_id,
            EventKind::ChangeText,
            "Cascadia Mono",
            2,
        );
        assert!(tree.press_text(&mut core, dev_pill));
        core.component_event(mono_input_id, EventKind::Blur, &EventPayload::None);
        tree.pump(&mut core);
        assert!(!tree.has_text(customized_badge));
        assert!(tree.has_text_containing("FONT_STATE|preset=developer|ui=|mono=|"));
        let saved_after_dev = saved_config();
        assert_eq!(saved_after_dev.font_preset, config::FontPreset::Developer);
        assert!(saved_after_dev.ui_font.is_empty() && saved_after_dev.mono_font.is_empty());

        tree.set_input_text(&mut core, ui_input_id, EventKind::ChangeText, "Georgia", 3);
        core.component_event(ui_input_id, EventKind::Blur, &EventPayload::None);
        tree.pump(&mut core);
        assert!(tree.has_text(customized_badge));
        assert!(tree.has_text_containing("FONT_STATE|preset=developer|ui=Georgia|mono=|"));
        assert!(tree.has_text_containing("sans_tok=Georgia, "));
        assert!(tree.has_text_containing("mono_tok=Fira Code, JetBrains Mono NL,"));

        assert!(tree.press_label(&mut core, select_ui_label));
        let dropdown_item = t(lang, "微软雅黑 UI", "Microsoft YaHei UI");
        assert!(tree.has_text(dropdown_item));
        assert!(tree.press_escape(&mut core, true) && !tree.has_text(dropdown_item));

        assert!(tree.press_text(&mut core, reset_label) && !tree.has_text(customized_badge));
        assert!(tree.has_text_containing("FONT_STATE|preset=default|ui=|mono=|sans_tok=<none>|"));
        let saved_reset = saved_config();
        assert_eq!(saved_reset.font_preset, config::FontPreset::Default);
        assert!(saved_reset.ui_font.is_empty() && saved_reset.mono_font.is_empty());
    }
}

type TrayCounterPair = (Rc<Cell<u32>>, Rc<Cell<u32>>);

thread_local! {
    static TRAY_TEST_CONTROLS: std::cell::RefCell<Option<Arc<Controls>>> =
        const { std::cell::RefCell::new(None) };
    static TRAY_TEST_COUNTERS: std::cell::RefCell<TrayCounterPair> =
        std::cell::RefCell::new((Rc::new(Cell::new(0)), Rc::new(Cell::new(0))));
}

fn tray_record_flow(controls: &Controls, path: &str) {
    controls.hub.with_session(|session| {
        session.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http2,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: path.into(),
            url: format!("https://api.vicanso.dev{path}"),
            request_headers: Vec::new(),
        });
    });
    controls.hub.touch();
}

fn tray_workspace_body(
    rt: AppRuntime,
    mounts: Rc<Cell<u32>>,
    disposals: Rc<Cell<u32>>,
) -> impl IntoElement {
    mounts.set(mounts.get() + 1);
    cleanup(move || disposals.set(disposals.get() + 1));

    let local_cleared = signal(0_u32);
    let seen_clear = stored(rt.tray_clear_rev.get_untracked());
    let clear_sig = rt.tray_clear_rev;
    effect(move || {
        let rev = clear_sig.get();
        if seen_clear.replace(rev) != rev {
            local_cleared.set(local_cleared.get_untracked() + 1);
        }
    });

    let open_modals_rt = rt.clone();
    let controls = rt.controls.clone();
    let (running, listen) = (rt.running, rt.listen);
    view()
        .flex_col()
        .child(
            button()
                .on_press(move |_: &()| {
                    open_modals_rt.settings_open.set(true);
                    open_modals_rt.about_open.set(true);
                })
                .child(text("OPEN_MODALS")),
        )
        .child(text(move || {
            let _ = (listen.get(), running.get());
            let paths: Vec<String> = controls
                .hub
                .with_session(|session| session.iter().map(|flow| flow.path.clone()).collect());
            format!(
                "WORKSPACE_LIVE|flows={}|paths={}|running={}|listen={}|cleared={}",
                paths.len(),
                paths.join(","),
                running.get(),
                listen.get(),
                local_cleared.get(),
            )
        }))
}

#[component]
fn TrayLifecycleHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("tray-lifecycle");
    *controls.running.lock().unwrap() = true;
    *controls.listen.lock().unwrap() = "127.0.0.1:8877".into();
    tray_record_flow(&controls, "/before-close");

    let (mounts, disposals) = TRAY_TEST_COUNTERS.with(|c| c.borrow().clone());
    let now = clock::now();
    let rt = AppRuntime {
        controls: controls.clone(),
        langs: signal(Some(lang)),
        show_tray: signal(true),
        minimize_to_tray: signal(true),
        main_open: signal(true),
        show_non_http: signal(false),
        filter: signal(String::new()),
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
    };
    TRAY_TEST_CONTROLS.with(|slot| *slot.borrow_mut() = Some(controls));
    let (rt_change, rt_close, rt_content, rt_maint, rt_show, rt_clear, rt_tray_close, root_rt) = (
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt.clone(),
        rt,
    );
    let (m_root, d_root) = (mounts.clone(), disposals.clone());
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
                    rt_content.main_win.set(Some(nsh_core::element::desktop::current_window()));
                    tray_workspace_body(rt_content.clone(), mounts.clone(), disposals.clone())
                }),
        )
        .child(button().on_press(move |_: &()| run_background_maintenance(&rt_maint)).child(text("DO_MAINTENANCE")))
        .child(button().on_press(move |_: &()| reveal_main_window(rt_show.main_win, rt_show.main_open)).child(text("TRAY_SHOW")))
        .child(
            button()
                .on_press(move |_: &()| {
                    if clear_captured_session(&rt_clear.controls) {
                        rt_clear.tray_clear_rev.set(rt_clear.tray_clear_rev.get_untracked().wrapping_add(1));
                    }
                })
                .child(text("TRAY_CLEAR")),
        )
        .child(button().on_press(move |_: &()| close_main_window_to_tray(&rt_tray_close)).child(text("TRAY_CLOSE")))
        .child(text(move || {
            format!(
                "ROOT_STATE|open={}|settings={}|about={}|mounts={}|disposals={}|running={}|listen={}",
                root_rt.main_open.get(),
                root_rt.settings_open.get(),
                root_rt.about_open.get(),
                m_root.get(),
                d_root.get(),
                root_rt.running.get(),
                root_rt.listen.get(),
            )
        }))
}

#[test]
fn tray_close_destroys_workspace_and_reopen_restores_session_and_live_state() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let mounts = Rc::new(Cell::new(0_u32));
        let disposals = Rc::new(Cell::new(0_u32));
        TRAY_TEST_COUNTERS.with(|c| *c.borrow_mut() = (mounts, disposals));
        let (mut core, mut tree) =
            mount_desktop::<TrayLifecycleHarness>(Size::new(px(1200.0), px(760.0)));

        assert!(tree.press_text(&mut core, "OPEN_MODALS"));
        assert!(tree.has_text("ROOT_STATE|open=true|settings=true|about=true|mounts=1|disposals=0|running=true|listen=127.0.0.1:8877"));
        assert!(tree.has_text("WORKSPACE_LIVE|flows=1|paths=/before-close|running=true|listen=127.0.0.1:8877|cleared=0"));
        let controls = TRAY_TEST_CONTROLS
            .with(|s| s.borrow().clone())
            .expect("controls");

        tree.send_close_press(&mut core, "main window Modal node");
        assert!(tree.has_text("ROOT_STATE|open=false|settings=false|about=false|mounts=1|disposals=1|running=true|listen=127.0.0.1:8877"));
        assert!(!tree.has_text_containing("WORKSPACE_LIVE|"));

        tray_record_flow(&controls, "/while-in-tray");
        *controls.listen.lock().unwrap() = "127.0.0.1:19999".into();
        assert!(tree.press_text(&mut core, "DO_MAINTENANCE"));
        assert!(tree.has_text("ROOT_STATE|open=false|settings=false|about=false|mounts=1|disposals=1|running=true|listen=127.0.0.1:19999"));

        assert!(tree.press_text(&mut core, "TRAY_SHOW"));
        assert!(tree.has_text("ROOT_STATE|open=true|settings=false|about=false|mounts=2|disposals=1|running=true|listen=127.0.0.1:19999"));
        assert!(tree.has_text("WORKSPACE_LIVE|flows=2|paths=/before-close,/while-in-tray|running=true|listen=127.0.0.1:19999|cleared=0"));

        assert!(tree.press_text(&mut core, "TRAY_CLEAR"));
        assert!(tree.has_text(
            "WORKSPACE_LIVE|flows=0|paths=|running=true|listen=127.0.0.1:19999|cleared=1"
        ));

        assert!(tree.press_text(&mut core, "TRAY_CLOSE"));
        assert!(tree.has_text("ROOT_STATE|open=false|settings=false|about=false|mounts=2|disposals=2|running=true|listen=127.0.0.1:19999"));
        tray_record_flow(&controls, "/after-clear");
        assert!(tree.press_text(&mut core, "TRAY_SHOW"));
        assert!(tree.has_text("ROOT_STATE|open=true|settings=false|about=false|mounts=3|disposals=2|running=true|listen=127.0.0.1:19999"));
        assert!(tree.has_text("WORKSPACE_LIVE|flows=1|paths=/after-clear|running=true|listen=127.0.0.1:19999|cleared=0"));

        TRAY_TEST_CONTROLS.with(|slot| *slot.borrow_mut() = None);
    }
}

#[component]
fn FlowTableHiddenColsHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let controls = make_controls("flow-table-hidden-cols");
    let rows = signal(vec![Arc::new(make_row(1, "api.vicanso.dev", "/v1/ping"))]);
    let columns = signal(ListColumns::from_config(&config::Config::default()));
    let empty_state = make_empty_filter_state(
        signal(String::new()),
        signal(String::new()),
        signal(true),
        signal(String::new()),
        signal(EmptyFilterDiagnosis::default()),
        signal(false),
    );
    let table_layout = FlowTableLayout {
        mode: signal(config::LayoutMode::TopBottom),
        list_width: signal(config::LIST_WIDTH_DEFAULT as f32),
        sidebar_width: signal(config::SIDEBAR_WIDTH_DEFAULT as f32),
        sidebar_collapsed: signal(false),
        slot_width: None,
    };
    view()
        .w(px(1100.0))
        .h(px(320.0))
        .flex_col()
        .child(
            button()
                .accessibility_label(Some(SharedString::from("TOGGLE_HOST_COL")))
                .on_press(move || columns.update(|c| *c = c.toggle(ListColumn::Host))),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("TOGGLE_STATUS_COL")))
                .on_press(move || columns.update(|c| *c = c.toggle(ListColumn::Status))),
        )
        .child(text(move || {
            format!("ORDER_REV={}", columns.get().order_rev)
        }))
        .child(flow_table(
            rows,
            signal(None::<u64>),
            signal(None::<u64>),
            make_compose(),
            columns,
            signal(None::<ListSort>),
            controls,
            empty_state,
            table_layout,
            signal(None::<u64>),
            signal(false),
            signal(false),
            signal(Point::<Points>::default()),
        ))
}

#[test]
fn flow_table_toggles_column_visibility_via_hidden_prop_without_remounting() {
    TEST_LANG.set(Lang::En);
    let (mut core, mut tree) =
        mount::<FlowTableHiddenColsHarness>(Size::new(px(1100.0), px(320.0)));
    tree.pump(&mut core);

    let table_container_id = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.children.get(id).is_some_and(|c| c.len() >= 4))
        .and_then(|root_v| tree.children[&root_v].get(3).copied())
        .expect("flow_table wrapper node");
    let table_root_before = tree.children[&table_container_id][0];

    assert!(tree.has_text("ORDER_REV=0") && tree.has_text("Status") && !tree.has_text("Host"));

    let toggle_host_id = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some("TOGGLE_HOST_COL"))
        .expect("toggle host button");
    tree.press_node(&mut core, toggle_host_id);
    assert!(tree.has_text("ORDER_REV=0") && tree.has_text("Host") && tree.has_text("Status"));
    assert_eq!(tree.children[&table_container_id][0], table_root_before);

    let toggle_status_id = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some("TOGGLE_STATUS_COL"))
        .expect("toggle status button");
    tree.press_node(&mut core, toggle_status_id);
    assert!(tree.has_text("ORDER_REV=0") && tree.has_text("Host") && !tree.has_text("Status"));
    assert_eq!(tree.children[&table_container_id][0], table_root_before);
}
