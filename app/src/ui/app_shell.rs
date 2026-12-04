#[allow(unused_imports)]
use super::*;

#[cfg(not(target_arch = "wasm32"))]
fn install_desktop_tray_and_menu(rt: &AppRuntime) {
    use nsh_core::desktop::QuitMode;
    use nsh_core::element::desktop::{on_reopen, set_quit_mode};

    let (show_mode, min_mode) = (rt.show_tray, rt.minimize_to_tray);
    effect(move || {
        let mode = if show_mode.get() && min_mode.get() {
            QuitMode::Explicit
        } else {
            QuitMode::LastWindowClosed
        };
        set_quit_mode(mode);
    });
    let (main_win, main_open, tray_clear_rev) = (rt.main_win, rt.main_open, rt.tray_clear_rev);
    on_reopen(move || reveal_main_window(main_win, main_open));
    let (tray_controls, tray_rt) = (rt.controls.clone(), rt.clone());
    install_system_tray(TrayProps {
        controls: rt.controls.clone(),
        langs: rt.langs,
        show_tray: rt.show_tray,
        main_win,
        main_open,
        running: rt.running,
        listen: rt.listen,
        use_system_proxy: rt.use_system_proxy,
        on_clear: Rc::new(move || {
            if clear_captured_session(&tray_controls) {
                clear_runtime_selection(&tray_rt);
                tray_clear_rev.set(tray_clear_rev.get_untracked().wrapping_add(1));
            }
            reveal_main_window(main_win, main_open);
        }),
    });
    #[cfg(target_os = "macos")]
    install_macos_application_menu(rt.about_open, rt.settings_open, main_win, main_open);
    install_background_maintenance(rt);
}

fn base_main_window_attrs() -> nsh_core::desktop::WindowAttributes {
    let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
    title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
    title_bar.height = Some(px(TOOLBAR_H));
    let mut attrs = nsh_core::desktop::WindowAttributes::default();
    attrs.title_bar = Some(title_bar);
    attrs.min_size = Some(Some(Size {
        width: px(960.0),
        height: px(640.0),
    }));
    attrs
}

#[cfg(not(target_arch = "wasm32"))]
fn configure_desktop_window(
    mut win: nsh_core::element::desktop::Window,
    rt: &AppRuntime,
    cfg: &config::Config,
) -> nsh_core::element::desktop::Window {
    use nsh_core::desktop::{DisplayId, WindowMode, WindowPosition};

    if let Some(id) = cfg
        .window_display_id
        .as_deref()
        .and_then(config::parse_window_display_id)
    {
        win = win.display(DisplayId(id));
    }
    if let (Some(x), Some(y)) = (cfg.window_x, cfg.window_y) {
        win = win.default_position(WindowPosition::At(Point {
            x: px(x as f32),
            y: px(y as f32),
        }));
    }
    if let Some(mode) = match cfg.window_mode.as_str() {
        "maximized" => Some(WindowMode::Maximized),
        "fullscreen" => Some(WindowMode::FullScreen),
        _ => None,
    } {
        win = win.default_mode(mode);
    }
    let rt_close = rt.clone();
    win.on_close_press(move |_| {
        if rt_close.show_tray.get_untracked() && rt_close.minimize_to_tray.get_untracked() {
            close_main_window_to_tray(&rt_close);
        } else {
            rt_close
                .main_win
                .get_untracked()
                .unwrap_or_else(nsh_core::element::desktop::current_window)
                .close();
        }
    })
}

fn mount_main_window(rt: AppRuntime, initial_cfg: config::Config) -> impl IntoElement {
    let (show_tray, minimize_to_tray) = (rt.show_tray, rt.minimize_to_tray);
    let rt_change = rt.clone();
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut win = nsh_core::element::desktop::window()
        .id("main")
        .title("zniff")
        .default_size(Size {
            width: px(initial_cfg.window_width as f32),
            height: px(initial_cfg.window_height as f32),
        })
        .attributes(base_main_window_attrs())
        .attributes(move || {
            let mut attrs = nsh_core::desktop::WindowAttributes::default();
            attrs.close_on_press = Some(!(show_tray.get() && minimize_to_tray.get()));
            attrs
        })
        .open(rt.main_open)
        .on_open_change(move |ev| {
            #[cfg(not(target_arch = "wasm32"))]
            on_main_window_open_change(&rt_change, ev.open);
            #[cfg(target_arch = "wasm32")]
            rt_change.main_open.set(ev.open);
        });
    #[cfg(not(target_arch = "wasm32"))]
    {
        win = configure_desktop_window(win, &rt, &initial_cfg);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let win_mount_seq = Rc::new(Cell::new(0_u64));
    win.content(move || {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let seq = win_mount_seq.get().wrapping_add(1);
            win_mount_seq.set(seq);
            let cur = nsh_core::element::desktop::current_window();
            rt.main_win.set(Some(cur.clone()));
            if rt.has_mounted_once.replace(true) {
                if let Some(placement) = rt.last_placement.get() {
                    cur.set_placement(placement);
                }
                cur.focus();
            }
            let (seq_ref, win_sig) = (Rc::clone(&win_mount_seq), rt.main_win);
            cleanup(move || {
                if seq_ref.get() == seq {
                    win_sig.try_set(None);
                }
            });
        }
        app_workspace(rt.clone())
    })
}

/// The root view: owns process-lifetime runtime, tray lifecycle, and dynamically mounts/unmounts
/// the desktop window workspace.
#[component]
pub fn App() -> impl IntoElement {
    #[cfg(not(target_arch = "wasm32"))]
    crate::ensure_desktop_runtime_init();
    crate::startup_metrics::mark_app_mount();
    ensure_highlighters_registered();
    let initial_cfg = saved_config();
    let rt = init_app_runtime(&initial_cfg);
    #[cfg(not(target_arch = "wasm32"))]
    install_desktop_tray_and_menu(&rt);
    mount_main_window(rt, initial_cfg)
}

#[derive(Clone, Copy)]
pub(crate) struct Ws {
    pub(crate) ca_ui: CaSignals,
    pub(crate) profiles: ProfileSignals,
    pub(crate) shown: Shown,
    pub(crate) compose: Compose,
    pub(crate) seq_builder: SeqBuilder,
    pub(crate) layout_ui: LayoutUiState,
    pub(crate) scripts_ui: ScriptsUiState,
    pub(crate) effective_filter: Signal<String>,
    pub(crate) columns: Signal<ListColumns>,
    pub(crate) status: Signal<StatusMsg>,
    pub(crate) rows: Signal<Vec<Arc<RowLine>>>,
    pub(crate) memory: Signal<String>,
    pub(crate) dropped: Signal<u64>,
    pub(crate) filtered_stats: Signal<session::FilteredStats>,
    pub(crate) empty_diagnosis: Signal<EmptyFilterDiagnosis>,
    pub(crate) facets: Signal<session::SessionFacets>,
    pub(crate) filter_catalog: Signal<FilterSuggestionsCatalog>,
    pub(crate) facets_open: Signal<bool>,
    pub(crate) flow_total: Signal<usize>,
    pub(crate) session_tabs: Signal<Vec<TabSummary>>,
    pub(crate) active_tab: Signal<u64>,
    pub(crate) onboarding_traffic: Signal<OnboardingTraffic>,
    pub(crate) tls_failure_burst: Signal<TlsFailureBurst>,
    pub(crate) tls_banner_dismissed: Signal<bool>,
    pub(crate) port_text: Signal<String>,
    pub(crate) listen_all: Signal<bool>,
    pub(crate) web_disconnected: Signal<Option<String>>,
    pub(crate) paused: Signal<Option<(u64, BreakSide)>>,
    pub(crate) paused_count: Signal<usize>,
    pub(crate) paused_queue: Signal<Vec<(u64, BreakSide)>>,
    pub(crate) folded: Signal<u8>,
    pub(crate) lan_url: Signal<String>,
    pub(crate) lan_choice: Signal<String>,
    pub(crate) lan_addrs: Signal<Vec<LanAddr>>,
    pub(crate) qr_path: Signal<String>,
    pub(crate) qr_open: Signal<bool>,
    pub(crate) pending_qr: Signal<bool>,
    pub(crate) adb_count: Signal<usize>,
    pub(crate) tp_active: Signal<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) tp_status: Signal<crate::transparent_proxy::TransparentProxyStatus>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) tp_apps: Signal<Vec<crate::transparent_proxy::RunningApp>>,
    pub(crate) config_broken: Signal<Option<String>>,
    pub(crate) config_broken_dismissed: Signal<bool>,
    pub(crate) action_run_open: Signal<Option<ActionRunModalData>>,
    pub(crate) update_state: Signal<UpdateState>,
    pub(crate) share_id: Signal<String>,
    pub(crate) toast_shown: Signal<Vec<(u64, StatusMsg, ToastTransitionStatus)>>,
    pub(crate) toast_state: ToastStackState,
    pub(crate) toast_overlay_gen: Signal<u64>,
    pub(crate) toast_manager: Stored<ToastManager<u64, StatusMsg>>,
    pub(crate) palette_open: Signal<bool>,
    pub(crate) detail_scroll: ElementRef,
    pub(crate) workspace_ref: ElementRef,
    pub(crate) filter_focus: ElementRef,
    pub(crate) popover_dismiss: PopoverDismiss,
}

fn empty_s() -> Signal<String> {
    signal(String::new())
}

fn flag_f() -> Signal<bool> {
    signal(false)
}

fn tree_sig(saved: &config::Config) -> Signal<bool> {
    signal(saved.default_json_tree && saved.default_pretty)
}

fn init_shown(saved: &config::Config) -> Shown {
    Shown {
        phase: signal(Phase::Empty),
        method: empty_s(),
        url: empty_s(),
        protocol: empty_s(),
        rules: empty_s(),
        rule_hits: signal(Vec::new()),
        gql_badge: empty_s(),
        status: signal(None),
        error: empty_s(),
        request_headers: signal(Vec::new()),
        response_headers: signal(Vec::new()),
        request_body: empty_s(),
        response_body: empty_s(),
        request_body_bytes: signal(0),
        response_body_bytes: signal(0),
        request_hex: signal(Vec::new()),
        response_hex: signal(Vec::new()),
        pane_width: signal(0.0),
        request_language: empty_s(),
        response_language: empty_s(),
        request_doc: signal(None),
        response_doc: signal(None),
        req_doc_preview: flag_f(),
        res_doc_preview: flag_f(),
        request_json: signal(None),
        response_json: signal(None),
        req_json_tree: tree_sig(saved),
        res_json_tree: tree_sig(saved),
        request_form: signal(Vec::new()),
        request_note: empty_s(),
        response_note: empty_s(),
        inspect_overview_cards: signal(Vec::new()),
        inspect_req_cards: signal(Vec::new()),
        inspect_res_cards: signal(Vec::new()),
        metrics: empty_s(),
        timing_bar: signal(present::TimingBreakdown::default()),
        query: signal(Vec::new()),
        preview: empty_s(),
        preview_w: signal(0.0),
        preview_h: signal(0.0),
        image_caption: empty_s(),
        pretty: signal(saved.default_pretty),
        default_json_tree: signal(saved.default_json_tree),
        messages: signal(Vec::new()),
        llm_stream: signal(None),
        msg_llm_view: signal(true),
        diff: empty_s(),
        diff_old: empty_s(),
        diff_new: empty_s(),
        diff_baseline_label: empty_s(),
        diff_scope: signal(0_u8),
        pinned: flag_f(),
        is_marker: flag_f(),
        comment: empty_s(),
        editing_comment: flag_f(),
        repeating: flag_f(),
        repeat_count: signal(present::REPEAT_COUNT_DEFAULT.to_string()),
        repeat_interval: signal(present::REPEAT_INTERVAL_DEFAULT_MS.to_string()),
        repeat_concurrency: signal(present::REPEAT_CONCURRENCY_DEFAULT.to_string()),
        req_search: empty_s(),
        res_search: empty_s(),
        msg_search: empty_s(),
        msg_dir: signal(0),
        msg_kind: signal(0),
        relay: empty_s(),
        request_offset: signal(0),
        response_offset: signal(0),
        request_window: signal(TextWindow::default()),
        response_window: signal(TextWindow::default()),
        req_headers_loading: flag_f(),
        res_headers_loading: flag_f(),
        req_body_loading: flag_f(),
        res_body_loading: flag_f(),
        messages_loading: flag_f(),
        diff_loading: flag_f(),
    }
}

fn init_ws_subsystems(
    rt: &AppRuntime,
    saved: &config::Config,
    profiles: ProfileSignals,
    filter_catalog: Signal<FilterSuggestionsCatalog>,
) -> (
    ElementRef,
    LayoutUiState,
    ScriptsUiState,
    CaSignals,
    usize,
    String,
) {
    #[cfg(not(target_arch = "wasm32"))]
    refresh_transparent_proxy_state_async();
    #[cfg(not(target_arch = "wasm32"))]
    let adb_init = launcher::configured_adb_count();
    #[cfg(target_arch = "wasm32")]
    let adb_init = 0_usize;
    let controls = &rt.controls;
    rt.running.set(lock_bool(&controls.running));
    rt.listen.set(lock_string(&controls.listen));
    rt.use_system_proxy
        .set(lock_bool(&controls.use_system_proxy));
    let workspace_ref = element_ref();
    let layout_ui = init_layout_ui_state_cached(
        &saved.active_layout,
        &saved.layout_pane_sizes,
        profiles.layout_mode.get_untracked(),
        rt.cached_active_layout.get().as_ref(),
    );
    let scripts_ui = init_scripts_ui_state();
    provide_context(filter_catalog);
    provide_context(SidebarLayoutRef(workspace_ref));
    provide_context(profiles);
    provide_context(layout_ui);
    provide_context(scripts_ui);
    provide_context(init_reverse_ui_state());
    let ca_ui = CaSignals {
        status: signal(lock_ca_status(controls)),
        active_external: signal(lock_active_external_ca(controls)),
        detected_external: signal(lock_external_cas(controls)),
    };
    let initial_eff = session::combine_filters(
        if rt.filter_enabled.get_untracked() {
            &saved.filter
        } else {
            ""
        },
        &rt.list_filter.get_untracked(),
    );
    (
        workspace_ref,
        layout_ui,
        scripts_ui,
        ca_ui,
        adb_init,
        initial_eff,
    )
}

fn init_ws(
    rt: &AppRuntime,
    saved: &config::Config,
    columns: Signal<ListColumns>,
    snap: WorkspaceInitialSnapshot,
) -> Ws {
    let controls = &rt.controls;
    let shown = init_shown(saved);
    let profiles = ProfileSignals::from_runtime(rt, saved, &snap, shown.default_json_tree);
    let filter_catalog = signal(snap.filter_catalog);
    let (workspace_ref, layout_ui, scripts_ui, ca_ui, adb_init, initial_eff) =
        init_ws_subsystems(rt, saved, profiles, filter_catalog);
    Ws {
        ca_ui,
        profiles,
        shown,
        compose: Compose::from_config(saved),
        seq_builder: SeqBuilder::from_config(saved),
        layout_ui,
        scripts_ui,
        effective_filter: signal(initial_eff),
        columns,
        status: signal(lock_status(controls)),
        rows: signal(snap.rows),
        memory: signal(snap.memory),
        dropped: signal(snap.dropped),
        filtered_stats: signal(snap.filtered_stats),
        empty_diagnosis: signal(snap.empty_diagnosis),
        facets: signal(snap.facets),
        filter_catalog,
        facets_open: signal(false),
        flow_total: signal(snap.flow_total),
        session_tabs: signal(snap.session_tabs),
        active_tab: signal(snap.active_tab),
        onboarding_traffic: signal(snap.onboarding_traffic),
        tls_failure_burst: signal(snap.tls_failure_burst),
        tls_banner_dismissed: signal(false),
        port_text: signal(lock_port(&controls.listen_port).to_string()),
        listen_all: signal(lock_bool(&controls.listen_all)),
        web_disconnected: signal(None),
        paused: signal(snap.paused),
        paused_count: signal(snap.paused_count),
        paused_queue: signal(snap.paused_queue),
        folded: signal(folded_bits_from_config(&saved.folded_cards)),
        lan_url: signal(String::new()),
        lan_choice: signal(String::new()),
        lan_addrs: signal(Vec::new()),
        qr_path: signal(String::new()),
        qr_open: signal(false),
        pending_qr: signal(false),
        adb_count: signal(adb_init),
        tp_active: signal(false),
        #[cfg(not(target_arch = "wasm32"))]
        tp_status: signal(crate::transparent_proxy::cached_status()),
        #[cfg(not(target_arch = "wasm32"))]
        tp_apps: signal(crate::transparent_proxy::cached_running_apps()),
        config_broken: signal(lock_config_error(controls)),
        config_broken_dismissed: signal(false),
        action_run_open: signal(None),
        update_state: signal(lock_update_state(controls)),
        share_id: signal(String::new()),
        toast_shown: signal(Vec::new()),
        toast_state: ToastStackState::new(),
        toast_overlay_gen: signal(0),
        toast_manager: stored(ToastManager::new(ToastMotion::sonner())),
        palette_open: signal(false),
        detail_scroll: element_ref(),
        workspace_ref,
        filter_focus: element_ref(),
        popover_dismiss: provide_popover_dismiss(),
    }
}

#[cfg(target_arch = "wasm32")]
fn install_web_effects(rt: &AppRuntime, ws: Ws) {
    let web_bg = signal(lifecycle() == Lifecycle::Background);
    effect(move || {
        let bg = lifecycle() == Lifecycle::Background;
        if web_bg.get_untracked() != bg {
            web_bg.set(bg);
            if !bg {
                proxy::notify_poll_wake();
            }
        }
    });
    start_web_poll(
        rt.controls.clone(),
        ws.port_text,
        ws.listen_all,
        ws.profiles,
        ws.effective_filter,
        ws.seq_builder,
        rt.selected,
        rt.baseline,
        web_bg,
        ws.web_disconnected,
    );
    start_web_detail_watch(rt.controls.clone(), rt.selected, rt.baseline);
}

fn install_workspace_effects(rt: &AppRuntime, ws: Ws) {
    let (filter, filter_enabled, list_filter) = (rt.filter, rt.filter_enabled, rt.list_filter);
    let (selected, baseline) = (rt.selected, rt.baseline);
    effect(move || {
        let primary = if filter_enabled.get() {
            filter.get()
        } else {
            String::new()
        };
        ws.effective_filter
            .set(session::combine_filters(&primary, &list_filter.get()));
    });
    effect(move || {
        crate::startup_metrics::mark_first_frame();
        if ws.compose.composing.get() && !ws.compose.response.get() && selected.get().is_none() {
            ws.compose.draft_saved.set((
                ws.compose.method.get(),
                ws.compose.url.get(),
                ws.compose.headers.get(),
                ws.compose.body.get(),
            ));
        }
    });
    effect(move || {
        if selected.get().is_some() || ws.compose.composing.get() {
            close_sequence_diagram(ws.seq_builder);
        }
    });
    effect(move || {
        let active = ws.shown.default_json_tree.get() && untracked(|| ws.shown.pretty.get());
        ws.shown.req_json_tree.set(active);
        ws.shown.res_json_tree.set(active);
    });
    let rt_layout = rt.clone();
    effect(move || {
        let (id, spec) = (ws.layout_ui.active_id.get(), ws.layout_ui.active_spec.get());
        rt_layout
            .cached_active_layout
            .replace((!id.is_empty()).then_some((id, spec)));
    });
    let seen_tray_clear = stored(rt.tray_clear_rev.get_untracked());
    let tray_clear_rev = rt.tray_clear_rev;
    effect(move || {
        let rev = tray_clear_rev.get();
        if seen_tray_clear.replace(rev) != rev {
            selected.set(None);
            baseline.set(None);
            reset_compose(ws.compose);
            close_sequence_diagram(ws.seq_builder);
            clear_shown(ws.shown);
        }
    });
    #[cfg(target_arch = "wasm32")]
    install_web_effects(rt, ws);
}

fn handle_escape_key(ws: Ws, selected: Signal<Option<u64>>) {
    if ws.compose.composing.get() || ws.compose.inline_mock.open.get() {
        reset_compose(ws.compose);
    } else if ws.seq_builder.open.get() {
        close_sequence_diagram(ws.seq_builder);
    } else if ws.seq_builder.redact_open.get() {
        ws.seq_builder.redact_open.set(false);
    } else if ws.shown.repeating.get() {
        ws.shown.repeating.set(false);
    } else if ws.shown.editing_comment.get() {
        ws.shown.editing_comment.set(false);
    } else if selected.get().is_some() {
        selected.set(None);
    }
}

fn bind_workspace_keys(rt: &AppRuntime, ws: Ws) {
    let controls = &rt.controls;
    let (selected, baseline, paused) = (rt.selected, rt.baseline, ws.paused);
    let ak = || KeyOptions {
        when: nsh_core::keymap::When::Always,
        ..KeyOptions::default()
    };
    let rk = || KeyOptions {
        repeat: true,
        ..KeyOptions::default()
    };
    let toggle = |sig: Signal<bool>| sig.set(!sig.get());
    let zoom = config::UI_ZOOM_STEP as i16;
    on_key_with("up", rk(), move |_| {
        step_selected(ws.rows, selected, ws.compose, -1)
    });
    on_key_with("down", rk(), move |_| {
        step_selected(ws.rows, selected, ws.compose, 1)
    });
    let [c_clr, c_rep, c_mrk, c_sub, c1, c2, c3, c4] = std::array::from_fn(|_| controls.clone());
    on_key("mod+k", move |_| {
        clear_captured(
            &c_clr,
            selected,
            baseline,
            ws.compose,
            ws.seq_builder,
            ws.shown,
        );
    });
    on_key("mod+f", move |_| ws.filter_focus.focus());
    on_key("mod+r", move |_| {
        replay_flow(&c_rep, selected.get(), ReplayOverride::default())
    });
    on_key("mod+shift+m", move |_| {
        if !guard_read_only_tab(&c_mrk) {
            toggle(ws.profiles.marker_modal_open);
        }
    });
    on_key_with("mod+enter", ak(), move |_| {
        if ws.compose.composing.get() {
            submit_compose(&c_sub, ws.compose, selected, paused);
        } else if ws.compose.inline_mock.open.get() {
            save_inline_mock(&c_sub, ws.compose, ws.profiles);
        }
    });
    on_key_with("mod+,", ak(), move |_| toggle(ws.profiles.settings_open));
    on_key_with("mod+shift+p", ak(), move |_| toggle(ws.palette_open));
    on_key("shift+/", move |_| toggle(ws.profiles.shortcuts_open));
    on_key_with("mod+/", ak(), move |_| toggle(ws.profiles.shortcuts_open));
    on_key_with("mod+=", ak(), move |_| step_ui_zoom(&c1, zoom));
    on_key_with("mod+shift+=", ak(), move |_| step_ui_zoom(&c2, zoom));
    on_key_with("mod+-", ak(), move |_| step_ui_zoom(&c3, -zoom));
    on_key_with("mod+0", ak(), move |_| reset_ui_zoom(&c4));
    on_key("escape", move |_| handle_escape_key(ws, selected));
}

fn install_layout_resize_effect(ws: Ws, saved_active_layout: String) {
    let bounds0 = window();
    let seen_spec = stored((
        saved_active_layout,
        ws.profiles.layout_mode.get_untracked(),
        0_u64,
    ));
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
        let id = ws.layout_ui.active_id.get();
        let mode = ws.profiles.layout_mode.get();
        let rev = ws.layout_ui.reload_rev.get();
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
                schedule_debounced_layout_resize(ws.layout_ui, ctx);
            }
            return;
        }
        if seen_spec.with(|cur| *cur != spec_key) {
            seen_spec.replace(spec_key);
            seen_size.replace(size_key);
            evaluate_active_layout(ws.layout_ui, mode, ctx);
        } else if seen_size.with(|cur| *cur != size_key) {
            seen_size.replace(size_key);
            if !id.is_empty() {
                schedule_debounced_layout_resize(ws.layout_ui, ctx);
            }
        }
    });
}

fn provide_workspace_contexts(rt: &AppRuntime, ws: Ws, install_ca_cb: Rc<dyn Fn()>) {
    let active_layout = ws.layout_ui.active_spec;
    let standalone_summary = signal(active_layout.get_untracked().has_standalone_summary());
    effect(move || {
        sync_eq(
            standalone_summary,
            active_layout.with(|s| s.has_standalone_summary()),
        );
    });
    provide_context(StandaloneSummaryContext(standalone_summary));
    provide_context(TlsFailureBannerSignals {
        burst: ws.tls_failure_burst,
        dismissed: ws.tls_banner_dismissed,
        ca_status: ws.ca_ui.status,
        controls: rt.controls.clone(),
        selected: rt.selected,
        install_ca: install_ca_cb,
    });
    provide_context(SessionTabBarProps {
        tabs: ws.session_tabs,
        active_tab: ws.active_tab,
        controls: rt.controls.clone(),
        selected: rt.selected,
        baseline: rt.baseline,
        compose: ws.compose,
        seq_builder: ws.seq_builder,
    });
    provide_context(ws.seq_builder);
    provide_context(DiagramResumeRows(ws.rows));
}

fn build_flow_list_module(
    rt: &AppRuntime,
    ws: Ws,
    on_clear: Rc<dyn Fn()>,
) -> Rc<dyn Fn() -> AnyElement> {
    let controls = rt.controls.clone();
    let (selected, baseline, running) = (rt.selected, rt.baseline, rt.running);
    let (main_filter, filter_enabled, list_filter, sort) =
        (rt.filter, rt.filter_enabled, rt.list_filter, rt.sort);
    Rc::new(move || {
        let (c_nh, c_cp) = (controls.clone(), controls.clone());
        let empty_state = EmptyFilterState {
            effective_filter: ws.effective_filter,
            main_filter,
            filter_enabled,
            list_filter,
            diagnosis: ws.empty_diagnosis,
            running,
            non_http: Some(NonHttpEmptyHint {
                hidden: ws.profiles.hidden_non_http,
                on_show: Rc::new(move || {
                    set_show_non_http(ws.profiles.show_non_http, selected, &c_nh, true);
                }),
            }),
            on_clear_primary: Some(Rc::new(move || {
                save_config_or_notify(&c_cp, PrefName::Filter, |cfg| cfg.filter.clear());
            })),
        };
        flow_list(
            ws.rows,
            ws.facets,
            ws.facets_open,
            selected,
            ws.paused,
            ws.compose,
            empty_state,
            ws.profiles,
            ws.columns,
            sort,
            controls.clone(),
            ws.shown,
            baseline,
            ws.filter_focus,
            Rc::clone(&on_clear),
        )
        .into_element()
    })
}

fn build_workspace_modules(
    rt: &AppRuntime,
    ws: Ws,
    pane_px: Rc<Cell<f32>>,
    onboarding_base: OnboardingProps,
) -> WorkspaceModules {
    let controls = &rt.controls;
    let on_clear: Rc<dyn Fn()> = {
        let (c, sel, base) = (controls.clone(), rt.selected, rt.baseline);
        Rc::new(move || clear_captured(&c, sel, base, ws.compose, ws.seq_builder, ws.shown))
    };
    let (c_det, c_sum) = (controls.clone(), controls.clone());
    let (selected, baseline, list_filter) = (rt.selected, rt.baseline, rt.list_filter);
    WorkspaceModules {
        sidebar: Rc::new(move || {
            facet_sidebar(
                ws.facets,
                list_filter,
                ws.profiles.sidebar_width,
                ws.profiles.sidebar_collapsed,
            )
            .into_element()
        }),
        flow_list: build_flow_list_module(rt, ws, on_clear),
        detail: Rc::new(move || {
            detail_pane(
                ws.shown,
                c_det.clone(),
                selected,
                ws.paused,
                ws.compose,
                ws.seq_builder,
                ws.rows,
                list_filter,
                ws.effective_filter,
                baseline,
                ws.folded,
                Rc::clone(&pane_px),
                ws.filtered_stats,
                ws.detail_scroll,
                ws.profiles.layout_mode,
                onboarding_base.clone(),
            )
            .into_element()
        }),
        summary: Rc::new(move || {
            summary_pane(
                ws.filtered_stats,
                selected,
                c_sum.clone(),
                ws.rows,
                ws.seq_builder,
                ws.compose,
                ws.shown.phase,
            )
            .into_element()
        }),
    }
}

fn build_footer_fn(
    rt: &AppRuntime,
    ws: Ws,
    install_ca_cb: Rc<dyn Fn()>,
    toggle_sys_cb: Rc<dyn Fn()>,
) -> Rc<dyn Fn() -> AnyElement> {
    let controls = rt.controls.clone();
    let (running, listen, use_system_proxy, selected, baseline) = (
        rt.running,
        rt.listen,
        rt.use_system_proxy,
        rt.selected,
        rt.baseline,
    );
    let (primary_filter, list_filter, watch_rules, watch_eval) =
        (rt.filter, rt.list_filter, rt.watch_rules, rt.watch_eval);
    Rc::new(move || {
        footer(
            listen,
            running,
            ws.memory,
            ws.dropped,
            ws.port_text,
            ws.lan_url,
            ws.lan_choice,
            ws.lan_addrs,
            ws.qr_path,
            ws.listen_all,
            AccessControlProps {
                open: ws.profiles.access_open,
                proxy_auth: ws.profiles.proxy_auth,
                allow_hosts: ws.profiles.allow_hosts,
                allow_hosts_strict: ws.profiles.allow_hosts_strict,
                allow_hosts_locked: ws.profiles.allow_hosts_locked,
                allow_denied: ws.profiles.allow_denied,
                controls: controls.clone(),
            },
            ws.config_broken,
            ws.config_broken_dismissed,
            ConnectHubProps {
                controls: controls.clone(),
                running,
                listen,
                ca_ui: ws.ca_ui,
                use_system_proxy,
                adb_count: ws.adb_count,
                tp_active: ws.tp_active,
                #[cfg(not(target_arch = "wasm32"))]
                tp_status: ws.tp_status,
                #[cfg(not(target_arch = "wasm32"))]
                tp_apps: ws.tp_apps,
                selected,
                install_ca: Rc::clone(&install_ca_cb),
                toggle_system_proxy: Rc::clone(&toggle_sys_cb),
                qr_open: ws.qr_open,
                pending_qr: ws.pending_qr,
            },
            WatchPopoverProps {
                open: ws.profiles.watch_open,
                rules: watch_rules,
                eval: watch_eval,
                effective_filter: ws.effective_filter,
                list_filter,
                selected,
                active_tab: ws.active_tab,
                baseline,
                primary_filter,
                filter_enabled: ws.profiles.filter_enabled,
                controls: controls.clone(),
            },
            controls.clone(),
        )
        .into_element()
    })
}

fn workspace_body(
    rt: &AppRuntime,
    ws: Ws,
    pane_px: Rc<Cell<f32>>,
    saved_active_layout: String,
    install_ca_cb: Rc<dyn Fn()>,
    toggle_sys_cb: Rc<dyn Fn()>,
) -> impl IntoElement {
    let controls = &rt.controls;
    let active_layout = ws.layout_ui.active_spec;
    install_layout_resize_effect(ws, saved_active_layout);
    provide_workspace_contexts(rt, ws, Rc::clone(&install_ca_cb));
    let onboarding_base = OnboardingProps {
        controls: controls.clone(),
        running: rt.running,
        listen: rt.listen,
        ca_ui: ws.ca_ui,
        use_system_proxy: rt.use_system_proxy,
        adb_count: ws.adb_count,
        flow_total: ws.flow_total,
        onboarding_traffic: ws.onboarding_traffic,
        compose: ws.compose,
        selected: rt.selected,
        profiles: ws.profiles,
        install_ca: Rc::clone(&install_ca_cb),
        toggle_system_proxy: Rc::clone(&toggle_sys_cb),
        qr_open: ws.qr_open,
        pending_qr: ws.pending_qr,
    };
    let onboarding_strip_props = onboarding_base.clone();
    ws.workspace_ref
        .on_focus_in(move || ws.popover_dismiss.dismiss());
    let c_save_pane = controls.clone();
    let workspace_host = WorkspaceLayoutHost {
        workspace_ref: ws.workspace_ref,
        profiles: ws.profiles,
        list_width: ws.profiles.list_width,
        controls: c_save_pane.clone(),
        pane_overrides: ws.layout_ui.active_pane_overrides,
        on_save_pane_size: Rc::new(move |path, size| {
            save_pane_size_override(ws.layout_ui, path, size, &c_save_pane);
        }),
        modules: build_workspace_modules(rt, ws, pane_px, onboarding_base),
    };
    let footer_top = build_footer_fn(rt, ws, install_ca_cb, toggle_sys_cb);
    let footer_bottom = Rc::clone(&footer_top);
    view()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .child(when(
            move || active_layout.with(|s| s.footer) == crate::layout_spec::FooterDock::Top,
            move || footer_top(),
        ))
        .child(web_disconnected_banner(ws.web_disconnected))
        .child(layout_error_banner(
            ws.layout_ui,
            ws.profiles,
            controls.clone(),
        ))
        .child(onboarding_progress_strip(
            onboarding_strip_props,
            ws.shown.phase,
        ))
        .child(render_workspace_layout(active_layout, workspace_host))
        .child(when(
            move || active_layout.with(|s| s.footer) == crate::layout_spec::FooterDock::Bottom,
            move || footer_bottom(),
        ))
}

fn desktop_cb(controls: &Arc<Controls>, f: fn(Arc<Controls>)) -> Rc<dyn Fn()> {
    let c = controls.clone();
    Rc::new(move || {
        #[cfg(not(target_arch = "wasm32"))]
        f(c.clone());
        #[cfg(target_arch = "wasm32")]
        let _ = (&c, &f);
    })
}

fn attach_workspace_modals(root: View, rt: &AppRuntime, ws: Ws) -> View {
    let controls = &rt.controls;
    root.child(machine_settings_modal(ws.profiles, controls.clone()))
        .child(settings_window(SettingsWindowProps {
            profiles: ws.profiles,
            controls: controls.clone(),
            ca_ui: ws.ca_ui,
            running: rt.running,
            listen: rt.listen,
            proxy_on: rt.use_system_proxy,
            port_text: ws.port_text,
            listen_all: ws.listen_all,
            pretty: ws.shown.pretty,
            seq_builder: ws.seq_builder,
            rows: ws.rows,
            compose: ws.compose,
            selected: rt.selected,
            shown_phase: ws.shown.phase,
            update_state: ws.update_state,
            install_ca: desktop_cb(controls, install_ca),
            remove_ca: desktop_cb(controls, remove_ca),
            toggle_proxy: desktop_cb(controls, toggle_system_proxy),
        }))
        .child(about_modal(ws.profiles, ws.update_state, controls.clone()))
        .child(command_palette_modal(
            ws.palette_open,
            ws.profiles.shortcuts_open,
            ws.filter_focus,
            controls.clone(),
            rt.running,
            rt.use_system_proxy,
            ws.rows,
            ws.effective_filter,
            ws.shown.pretty,
            ws.profiles,
            ws.compose,
            ws.seq_builder,
            rt.selected,
            rt.baseline,
            ws.shown,
        ))
        .child(scripts_window(ScriptsWindowProps {
            profiles: ws.profiles,
            state: ws.scripts_ui,
            controls: controls.clone(),
            filter: ws.effective_filter,
            selected: rt.selected,
        }))
        .child(shortcuts_modal(ws.profiles.shortcuts_open))
        .child(action_run_modal(
            ws.action_run_open,
            rt.selected,
            ws.profiles,
        ))
        .child(marker_modal(
            ws.profiles.marker_modal_open,
            controls.clone(),
        ))
        .child(toast_overlay(
            ws.toast_shown,
            ws.toast_overlay_gen,
            ws.toast_state,
            ws.toast_manager,
            controls.clone(),
        ))
}

pub(crate) fn tick_toasts(controls: &Controls, ws: Ws, toast_ids: &mut [Option<u64>; 2]) {
    let pending = std::mem::take(
        &mut *controls
            .toast_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
    );
    let vis = |m: &mut ToastManager<u64, StatusMsg>| -> Vec<_> {
        m.visible(3)
            .map(|(id, data, st)| (*id, data.clone(), st))
            .collect()
    };
    if !pending.is_empty() {
        if ws.toast_shown.with_untracked(Vec::is_empty)
            && let Some((last_id, _)) = pending.last()
        {
            ws.toast_overlay_gen.set(*last_id);
        }
        let now = nsh_core::time::now();
        let next = ws.toast_manager.with(|m| {
            for (tid, msg) in pending {
                let (slot, ms) = match &msg {
                    StatusMsg::ClearedFlows { .. } => (Some(0usize), 5000),
                    StatusMsg::UiZoomChanged(_) => (Some(1usize), 1600),
                    StatusMsg::UpdateUpToDate(_)
                    | StatusMsg::UpdateAvailable(_)
                    | StatusMsg::UpdateCheckFailed(_) => (None, 4000),
                    _ => (None, 2800),
                };
                if let Some(i) = slot
                    && let Some(id) = toast_ids[i].replace(tid)
                {
                    m.dismiss(&id, now);
                }
                m.push(
                    tid,
                    msg,
                    ToastOptions::timeout(Some(Duration::from_millis(ms))),
                    now,
                );
            }
            vis(m)
        });
        ws.toast_shown.set(next);
    }
    let now = nsh_core::time::now();
    if let Some(next) = ws.toast_manager.with(|m| {
        m.advance(now, ws.toast_state.is_expanded())
            .changed
            .then(|| vis(m))
    }) {
        ws.toast_shown.set(next);
    }
}

fn build_toolbar_view(rt: &AppRuntime, ws: Ws) -> impl IntoElement {
    let c = &rt.controls;
    let [c_ca, c_rm, c_px, c_cu, c_ex, c_env, c_st] = std::array::from_fn(|_| c.clone());
    let (selected, baseline) = (rt.selected, rt.baseline);
    toolbar(
        ws.status,
        rt.running,
        ws.ca_ui,
        rt.use_system_proxy,
        move || install_ca(c_ca.clone()),
        move || remove_ca(c_rm.clone()),
        move || toggle_system_proxy(c_px.clone()),
        move || {
            clear_unpinned_captured(
                &c_cu,
                selected,
                baseline,
                ws.compose,
                ws.seq_builder,
                ws.shown,
            )
        },
        move || export_har_file(c_ex.clone(), &ws.effective_filter.get()),
        move || copy_proxy_env(&c_env),
        move || toggle_capture(c_st.clone()),
        c.clone(),
        ws.rows,
        ws.flow_total,
        ws.effective_filter,
        ws.shown.pretty,
        ws.shown.phase,
        ws.share_id,
        ws.profiles,
        ws.compose,
        ws.seq_builder,
        selected,
        ws.update_state,
    )
}

fn app_workspace(rt: AppRuntime) -> impl IntoElement {
    let saved = saved_config();
    let columns = signal(ListColumns::from_config(&saved));
    let mut row_cache = RowCache::new(ui_lang(rt.langs));
    let pane_px = Rc::new(Cell::new(0.0_f32));
    let snap = compute_workspace_initial_snapshot(
        &rt,
        columns.get_untracked(),
        ui_lang(rt.langs),
        &mut row_cache,
    );
    let ws = init_ws(&rt, &saved, columns, snap.clone());
    install_workspace_effects(&rt, ws);
    install_workspace_tick(&rt, &saved, ws, &snap, row_cache, Rc::clone(&pane_px));
    bind_workspace_keys(&rt, ws);

    let controls = &rt.controls;
    let [install_ca_cb, toggle_sys_cb] = [
        desktop_cb(controls, install_ca),
        desktop_cb(controls, toggle_system_proxy),
    ];
    let [c_drop, c_cfg, c_brk] = std::array::from_fn(|_| controls.clone());
    let (langs, selected, paused) = (rt.langs, rt.selected, ws.paused);
    let root = view()
        .flex_1()
        .bg(bg_canvas())
        .text_color(fg_primary())
        .on_file_drop(move |ev: &FileDropEvent| {
            import_dropped(&c_drop, ev, ui_lang(langs), ws.profiles)
        })
        .child(build_toolbar_view(&rt, ws))
        .child(when(
            move || ws.config_broken.get().is_some() && !ws.config_broken_dismissed.get(),
            move || {
                config_broken_bar(
                    ws.config_broken,
                    ws.config_broken_dismissed,
                    ws.profiles,
                    ws.port_text,
                    ws.listen_all,
                    c_cfg.clone(),
                )
            },
        ))
        .child(when(
            move || paused.get().is_some(),
            move || {
                break_bar(
                    paused,
                    ws.paused_count,
                    ws.paused_queue,
                    ws.compose,
                    selected,
                    c_brk.clone(),
                )
            },
        ))
        .child(workspace_body(
            &rt,
            ws,
            pane_px,
            saved.active_layout,
            install_ca_cb,
            toggle_sys_cb,
        ));
    attach_workspace_modals(root, &rt, ws)
}
