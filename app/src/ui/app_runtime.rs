//! Process-lifetime root runtime, tray close/reopen window lifecycle, and list/detail projection.

#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct AppRuntime {
    pub(crate) controls: Arc<Controls>,
    pub(crate) langs: Signal<Option<Lang>>,
    pub(crate) show_tray: Signal<bool>,
    pub(crate) minimize_to_tray: Signal<bool>,
    pub(crate) main_open: Signal<bool>,
    pub(crate) show_non_http: Signal<bool>,
    pub(crate) filter: Signal<String>,
    pub(crate) filter_enabled: Signal<bool>,
    pub(crate) list_filter: Signal<String>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) baseline: Signal<Option<u64>>,
    pub(crate) sort: Signal<Option<ListSort>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) main_win: Signal<Option<nsh_core::element::desktop::WindowRef>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) last_placement: Stored<Option<nsh_core::desktop::WindowPlacement>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) has_mounted_once: Stored<bool>,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) use_system_proxy: Signal<bool>,
    pub(crate) about_open: Signal<bool>,
    pub(crate) settings_open: Signal<bool>,
    pub(crate) scripts_open: Signal<bool>,
    pub(crate) watch_rules: Signal<Vec<config::WatchRule>>,
    pub(crate) watch_eval: Signal<crate::watch::WatchEvaluation>,
    pub(crate) watch_tracker: Stored<crate::watch::WatchTracker>,
    pub(crate) seen_watch_rules: Stored<Vec<config::WatchRule>>,
    pub(crate) seen_watch_gen: Stored<u64>,
    pub(crate) spill_gc_at: Stored<SystemTime>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) update_probe_at: Stored<SystemTime>,
    pub(crate) tray_clear_rev: Signal<u64>,
    pub(crate) cached_active_layout: Stored<Option<(String, crate::layout_spec::LayoutSpec)>>,
}

pub(crate) fn sync_eq<T: PartialEq + Copy + 'static>(sig: Signal<T>, next: T) {
    if sig.get_untracked() != next {
        sig.set(next);
    }
}

pub(crate) fn sync_val<T: PartialEq + Clone + 'static>(sig: Signal<T>, next: T) {
    if sig.with_untracked(|cur| cur != &next) {
        sig.set(next);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn init_desktop_startup_tasks(initial_cfg: &config::Config, controls: &Arc<Controls>) {
    let exit_controls = controls.clone();
    cleanup(move || {
        #[cfg(not(test))]
        {
            shutdown_capture_for_exit(&exit_controls);
            crate::cleanup_desktop_runtime();
        }
        #[cfg(test)]
        let _ = &exit_controls;
    });
    std::thread::spawn(updater::sweep_installer_mounts);
    if updater::auto_check_due(clock::now()) {
        auto_check_update(controls.clone());
    }
    if initial_cfg.capturing {
        let controls_boot = controls.clone();
        crate::startup_metrics::mark_auto_capture_start();
        std::thread::spawn(move || {
            start_capture(&controls_boot);
            crate::startup_metrics::mark_auto_capture_finish(lock_bool(&controls_boot.running));
        });
    }
}

/// Initializes process-lifetime contexts, `Controls`/`Hub`, startup tasks, and root tray signals once.
pub(crate) fn init_app_runtime(initial_cfg: &config::Config) -> AppRuntime {
    let langs = signal(load_lang_pref());
    provide_context(langs);
    hydrate_web_local_prefs();
    sync_eq(langs, load_lang_pref());
    let ui_cfg = saved_config();
    provide_appearance_prefs(
        ui_cfg.theme_mode,
        ui_cfg.ui_zoom,
        ui_cfg.reduce_transparency,
    );
    provide_font_prefs(
        ui_cfg.font_preset,
        ui_cfg.ui_font.clone(),
        ui_cfg.mono_font.clone(),
        ui_cfg.system_mono_font,
    );

    let controls = open_controls();
    #[cfg(not(target_arch = "wasm32"))]
    init_desktop_startup_tasks(initial_cfg, &controls);
    if let Some(err) = lock_config_error(&controls) {
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!(
            "zniff: 配置文件 {} 格式错误，已使用默认配置（原文件已保留）: {err}",
            lock_string(&controls.config_path)
        );
        set_status(&controls, StatusMsg::ConfigBroken { err });
    }

    let now = clock::now();
    AppRuntime {
        running: signal(lock_bool(&controls.running)),
        listen: signal(lock_string(&controls.listen)),
        use_system_proxy: signal(lock_bool(&controls.use_system_proxy)),
        controls,
        langs,
        show_tray: signal(initial_cfg.show_tray),
        minimize_to_tray: signal(initial_cfg.minimize_to_tray),
        main_open: signal(true),
        show_non_http: signal(ui_cfg.show_non_http),
        filter: signal(ui_cfg.filter),
        filter_enabled: signal(true),
        list_filter: signal(String::new()),
        selected: signal(None),
        baseline: signal(None),
        sort: signal(None),
        #[cfg(not(target_arch = "wasm32"))]
        main_win: signal(None),
        #[cfg(not(target_arch = "wasm32"))]
        last_placement: stored(None),
        #[cfg(not(target_arch = "wasm32"))]
        has_mounted_once: stored(false),
        about_open: signal(false),
        settings_open: signal(false),
        scripts_open: signal(false),
        watch_rules: signal(ui_cfg.watch_rules),
        watch_eval: signal(crate::watch::WatchEvaluation::default()),
        watch_tracker: stored(crate::watch::WatchTracker::default()),
        seen_watch_rules: stored(Vec::new()),
        seen_watch_gen: stored(u64::MAX),
        spill_gc_at: stored(now),
        #[cfg(not(target_arch = "wasm32"))]
        update_probe_at: stored(now),
        tray_clear_rev: signal(0),
        cached_active_layout: stored(None),
    }
}

/// Shows or recreates the main window when triggered from the system tray, Dock reopen, or menu bar.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn reveal_main_window(
    main_win: Signal<Option<nsh_core::element::desktop::WindowRef>>,
    main_open: Signal<bool>,
) {
    if !main_open.get_untracked() {
        main_open.set(true);
    } else if let Some(win) = main_win.get_untracked() {
        win.show();
        win.focus();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn capture_placement_snapshot(
    state: Option<nsh_core::desktop::WindowState>,
) -> Option<(nsh_core::desktop::WindowPlacement, WindowPlacementSnapshot)> {
    let st = state?;
    let b = st.placement.bounds;
    if !(b.size.width.0.is_finite()
        && b.size.height.0.is_finite()
        && b.size.width.0 > 0.0
        && b.size.height.0 > 0.0
        && b.origin.x.0.is_finite()
        && b.origin.y.0.is_finite())
    {
        return None;
    }
    let mode = match st.placement.mode {
        nsh_core::desktop::WindowMode::Maximized => "maximized",
        nsh_core::desktop::WindowMode::FullScreen => "fullscreen",
        nsh_core::desktop::WindowMode::Normal => "",
    }
    .to_string();
    Some((
        st.placement,
        WindowPlacementSnapshot {
            width: config::clamp_window_width(b.size.width.0.round() as u32),
            height: config::clamp_window_height(b.size.height.0.round() as u32),
            x: Some(b.origin.x.0.round() as i32),
            y: Some(b.origin.y.0.round() as i32),
            display_id: st.display.map(|id| config::format_window_display_id(id.0)),
            mode,
        },
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn schedule_tray_memory_trim() {
    crate::session::trim_memory();
    set_timeout(Duration::from_millis(50), crate::session::trim_memory);
}

/// Clears runtime flow selection and diff baseline signals cleanly.
pub(crate) fn clear_runtime_selection(rt: &AppRuntime) {
    rt.selected.set(None);
    rt.baseline.set(None);
}

#[derive(Clone)]
pub(crate) struct WorkspaceInitialSnapshot {
    pub(crate) rows: Vec<Arc<RowLine>>,
    pub(crate) hidden_non_http: usize,
    pub(crate) filtered_stats: session::FilteredStats,
    pub(crate) empty_diagnosis: EmptyFilterDiagnosis,
    pub(crate) facets: session::SessionFacets,
    pub(crate) filter_catalog: FilterSuggestionsCatalog,
    pub(crate) flow_total: usize,
    pub(crate) memory: String,
    pub(crate) dropped: u64,
    pub(crate) onboarding_traffic: OnboardingTraffic,
    pub(crate) tls_failure_burst: TlsFailureBurst,
    pub(crate) session_tabs: Vec<TabSummary>,
    pub(crate) active_tab: u64,
    pub(crate) tabs_ver: u64,
    pub(crate) live_count: usize,
    pub(crate) generation: u64,
    pub(crate) selected: Option<u64>,
    pub(crate) baseline: Option<u64>,
    pub(crate) paused: Option<(u64, BreakSide)>,
    pub(crate) paused_count: usize,
    pub(crate) paused_queue: Vec<(u64, BreakSide)>,
    pub(crate) allow_denied: allow_hosts::AllowDeniedSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DetailStamp {
    pub(crate) active_tab: u64,
    pub(crate) selected: Option<u64>,
    pub(crate) selected_rev: Option<u64>,
    pub(crate) baseline_key: Option<(u64, u64)>,
    pub(crate) baseline_rev: Option<u64>,
    pub(crate) pretty: bool,
    pub(crate) lang: Lang,
    pub(crate) selected_flags: (bool, bool),
    pub(crate) baseline_flags: (bool, bool),
    pub(crate) diff_scope: u8,
    pub(crate) preview_rev: u64,
}

fn flow_stamp_part(flow: Option<&session::Flow>) -> (Option<u64>, bool, (bool, bool)) {
    match flow {
        Some(f) => (
            Some(f.rev),
            f.finished_at.is_some(),
            (f.detail_unloaded(), f.detail_pending()),
        ),
        None => (None, true, (false, false)),
    }
}

/// Computes the change-detection stamp for the detail pane and whether `selected_now` is finished.
pub(crate) fn compute_detail_stamp(
    controls: &Controls,
    active_tab_now: u64,
    selected_now: Option<u64>,
    baseline_now: Option<u64>,
    pretty_now: bool,
    lang_now: Lang,
    diff_scope_now: u8,
) -> (DetailStamp, bool) {
    let baseline_key =
        baseline_key_for_controls(controls).or_else(|| baseline_now.map(|id| (active_tab_now, id)));
    let (selected_rev, selected_done, selected_flags) = match selected_now {
        Some(id) => with_active_session(controls, |s| flow_stamp_part(s.get(id))),
        None => (None, true, (false, false)),
    };
    let (baseline_rev, _, baseline_flags) = match baseline_key {
        Some((tab_id, base_id)) if tab_id == LIVE_TAB_ID => controls
            .hub
            .with_session(|s| flow_stamp_part(s.get(base_id))),
        Some((_, base_id)) => (Some(base_id), true, (false, false)),
        None => (None, true, (false, false)),
    };
    (
        DetailStamp {
            active_tab: active_tab_now,
            selected: selected_now,
            selected_rev,
            baseline_key,
            baseline_rev,
            pretty: pretty_now,
            lang: lang_now,
            selected_flags,
            baseline_flags,
            diff_scope: diff_scope_now,
            preview_rev: controls.hub.preview_rev(),
        },
        selected_done,
    )
}

fn validate_selection_and_baseline(rt: &AppRuntime) -> (Option<u64>, Option<u64>) {
    let controls = &rt.controls;
    let selected = rt
        .selected
        .get_untracked()
        .filter(|id| with_active_session(controls, |s| s.get(*id).is_some()));
    if rt.selected.get_untracked() != selected {
        untracked(|| rt.selected.set(selected));
    }
    let baseline = baseline_id_for_active_tab(controls).or_else(|| {
        rt.baseline
            .get_untracked()
            .filter(|id| with_active_session(controls, |s| s.get(*id).is_some()))
    });
    if rt.baseline.get_untracked() != baseline {
        untracked(|| rt.baseline.set(baseline));
    }
    (selected, baseline)
}

struct VisibleFlows<'a> {
    pairs: Vec<(u64, Option<SystemTime>)>,
    flows: Vec<&'a session::Flow>,
    hidden: usize,
}

fn resolve_visible_flows(
    session: &session::Session,
    raw_matched: Vec<(u64, Option<SystemTime>)>,
    show_non_http: bool,
    collect_flows: bool,
) -> VisibleFlows<'_> {
    if show_non_http {
        let flows = if collect_flows {
            resolve_flows_for_pairs(session, &raw_matched, true)
        } else {
            Vec::new()
        };
        return VisibleFlows {
            pairs: raw_matched,
            flows,
            hidden: 0,
        };
    }
    let mut pairs = Vec::with_capacity(raw_matched.len());
    let mut flows = if collect_flows {
        Vec::with_capacity(raw_matched.len())
    } else {
        Vec::new()
    };
    let mut hidden = 0_usize;
    let mut prev_started: Option<SystemTime> = None;
    let mut cursor = session
        .is_prefix_cacheable()
        .then(|| FlowCursor::new(session));
    for (id, _) in raw_matched {
        let flow = match cursor.as_mut() {
            Some(cur) => cur.next_flow(id),
            None => session.get(id),
        };
        let Some(flow) = flow else {
            continue;
        };
        if flow.is_non_http_tunnel() {
            hidden += 1;
        } else {
            pairs.push((id, prev_started));
            prev_started = Some(flow.started);
            if collect_flows {
                flows.push(flow);
            }
        }
    }
    VisibleFlows {
        pairs,
        flows,
        hidden,
    }
}

pub(super) fn resolve_flows_for_pairs<'a>(
    session: &'a session::Session,
    pairs: &[(u64, Option<SystemTime>)],
    show_non_http: bool,
) -> Vec<&'a session::Flow> {
    let mut flows = Vec::with_capacity(pairs.len());
    let mut cursor = session
        .is_prefix_cacheable()
        .then(|| FlowCursor::new(session));
    for &(id, _) in pairs {
        let flow = match cursor.as_mut() {
            Some(cur) => cur.next_flow(id),
            None => session.get(id),
        };
        let Some(flow) = flow else {
            continue;
        };
        if show_non_http || !flow.is_non_http_tunnel() {
            flows.push(flow);
        }
    }
    flows
}

/// Filters non-HTTP (`TCP`/`TLS`) tunnel flows out of `raw_matched` when `show_non_http` is false,
/// recomputing each visible row's previous-start timestamp and returning `(visible, hidden_count)`.
#[cfg(test)]
pub(crate) fn apply_non_http_visibility(
    session: &session::Session,
    raw_matched: Vec<(u64, Option<SystemTime>)>,
    show_non_http: bool,
) -> (Vec<(u64, Option<SystemTime>)>, usize) {
    let out = resolve_visible_flows(session, raw_matched, show_non_http, false);
    (out.pairs, out.hidden)
}

/// Single state transition for toggling non-HTTP (`TCP`/`TLS`) tunnel visibility in the list.
/// When hiding non-HTTP tunnels while one is selected, clears selection back to summary.
pub(crate) fn set_show_non_http(
    show_non_http: Signal<bool>,
    selected: Signal<Option<u64>>,
    controls: &Arc<Controls>,
    next: bool,
) {
    if show_non_http.get_untracked() == next {
        return;
    }
    show_non_http.set(next);
    if !next
        && let Some(sel_id) = selected.get_untracked()
        && with_active_session(controls, |s| {
            s.get(sel_id).is_some_and(session::Flow::is_non_http_tunnel)
        })
    {
        selected.set(None);
    }
    save_config_or_notify(controls, PrefName::List, |cfg| cfg.show_non_http = next);
}

pub(super) struct ProjectedList {
    pub(super) rows: Vec<Arc<RowLine>>,
    pub(super) hidden_non_http: usize,
    pub(super) stats: Option<session::FilteredStats>,
    pub(super) facets: Option<session::SessionFacets>,
    pub(super) filter_catalog: Option<FilterSuggestionsCatalog>,
    pub(super) flow_total: usize,
    pub(super) memory: String,
    pub(super) dropped: u64,
    pub(super) empty_diagnosis: EmptyFilterDiagnosis,
    pub(super) onboarding: OnboardingTraffic,
    pub(super) tls_burst: TlsFailureBurst,
}

pub(super) fn project_runtime_list(
    rt: &AppRuntime,
    eff: &str,
    view: (Lang, EffectivePathDisplay),
    flags: (bool, bool, bool),
    cache: &mut RowCache,
) -> ProjectedList {
    let ((lang, path_display), (run_sec, want_stats, facets_ids)) = (view, flags);
    let (filter, filter_on, list_filter) = (
        rt.filter.get_untracked(),
        rt.filter_enabled.get_untracked(),
        rt.list_filter.get_untracked(),
    );
    let (show_non_http, sort) = (rt.show_non_http.get_untracked(), rt.sort.get_untracked());
    let primary = if filter_on { filter.as_str() } else { "" };
    let matched = active_matching_ids(&rt.controls, eff);
    let facet_ids = (run_sec && facets_ids && primary != eff)
        .then(|| active_matching_ids(&rt.controls, primary));
    let (mut proj, diag_plan) = with_active_session(&rt.controls, |s| {
        let vis = resolve_visible_flows(s, matched, show_non_http, run_sec);
        let facet_flows_buf = facet_ids.map(|ids| resolve_flows_for_pairs(s, &ids, show_non_http));
        let f_flows = facet_flows_buf.as_deref().unwrap_or(&vis.flows);
        let facets = run_sec.then(|| session::SessionFacets::from_flows(f_flows.iter().copied()));
        let catalog = facets
            .as_ref()
            .map(|f| FilterSuggestionsCatalog::from_flows(f_flows.iter().copied(), f));
        let diag =
            (vis.pairs.is_empty() && vis.hidden == 0 && !s.is_empty() && !eff.trim().is_empty())
                .then(|| plan_empty_filter_diagnosis(s, &filter, filter_on, &list_filter));
        let proj = ProjectedList {
            rows: project_rows(s, &vis.pairs, lang, sort, path_display, cache),
            hidden_non_http: vis.hidden,
            stats: (want_stats && run_sec)
                .then(|| session::FilteredStats::from_flows(vis.flows.iter().copied())),
            facets,
            filter_catalog: catalog,
            flow_total: s.len(),
            memory: format_bytes(s.memory_bytes()),
            dropped: s.dropped(),
            empty_diagnosis: EmptyFilterDiagnosis::default(),
            onboarding: OnboardingTraffic::default(),
            tls_burst: TlsFailureBurst::default(),
        };
        (proj, diag)
    });
    proj.empty_diagnosis = diag_plan
        .map(FilterDiagnosisPlan::finish)
        .unwrap_or_default();
    let now = clock::now();
    (proj.onboarding, proj.tls_burst) = rt.controls.hub.with_session(|live| {
        (
            OnboardingTraffic::from_session(live),
            TlsFailureBurst::from_session(live, now),
        )
    });
    proj
}

/// Synchronously projects initial list rows, facets, stats, tabs, and selection state when mounting `app_workspace`.
pub(crate) fn compute_workspace_initial_snapshot(
    rt: &AppRuntime,
    columns: ListColumns,
    lang: Lang,
    cache: &mut RowCache,
) -> WorkspaceInitialSnapshot {
    let controls = &rt.controls;
    let active_tab = active_tab_id(controls);
    let tabs_ver = session_tabs_version(controls);
    let live_count = controls.hub.with_session(|s| s.len());
    let generation = controls.hub.generation();
    let session_tabs = session_tab_summaries(controls, live_count);
    let (selected, baseline) = validate_selection_and_baseline(rt);
    let filter_now = rt.filter.get_untracked();
    let eff = session::combine_filters(
        if rt.filter_enabled.get_untracked() {
            &filter_now
        } else {
            ""
        },
        &rt.list_filter.get_untracked(),
    );
    let proj = project_runtime_list(
        rt,
        &eff,
        (lang, effective_path_display(columns, &eff)),
        (true, true, true),
        cache,
    );
    WorkspaceInitialSnapshot {
        rows: proj.rows,
        hidden_non_http: proj.hidden_non_http,
        filtered_stats: proj.stats.unwrap_or_default(),
        empty_diagnosis: proj.empty_diagnosis,
        facets: proj.facets.unwrap_or_default(),
        filter_catalog: proj.filter_catalog.unwrap_or_default(),
        flow_total: proj.flow_total,
        memory: proj.memory,
        dropped: proj.dropped,
        onboarding_traffic: proj.onboarding,
        tls_failure_burst: proj.tls_burst,
        session_tabs,
        active_tab,
        tabs_ver,
        live_count,
        generation,
        selected,
        baseline,
        paused: controls.hub.paused(),
        paused_count: controls.hub.paused_queue_len(),
        paused_queue: controls.hub.paused_queue(),
        allow_denied: controls.hub.allow_denied_summary(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn reset_closed_main_window(rt: &AppRuntime) {
    remember_filter(&rt.controls, &rt.filter.get_untracked());
    rt.settings_open.set(false);
    rt.scripts_open.set(false);
    rt.about_open.set(false);
    rt.main_win.set(None);
    crate::script_worker::shutdown_script_worker();
    schedule_tray_memory_trim();
}

/// Closes and unmounts the main window to minimize to tray while keeping background capture & tray alive.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn close_main_window_to_tray(rt: &AppRuntime) {
    let win_state = rt
        .main_win
        .get_untracked()
        .and_then(|win| win.state())
        .or_else(nsh_core::element::desktop::window_state);
    if let Some((placement, snapshot)) = capture_placement_snapshot(win_state) {
        rt.last_placement.replace(Some(placement));
        remember_window_placement(&rt.controls, &snapshot);
    }
    rt.main_open.set(false);
    reset_closed_main_window(rt);
}

/// Handles `desktop::window().on_open_change` on the root main window.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_main_window_open_change(rt: &AppRuntime, open: bool) {
    if !open {
        reset_closed_main_window(rt);
    }
    rt.main_open.set(open);
}

/// Evaluates watch rules against the live session without dropping or duplicating alerts across close/reopen.
pub(crate) fn run_watch_evaluation(rt: &AppRuntime, generation: u64) {
    let rules = rt.watch_rules.get_untracked();
    if generation == rt.seen_watch_gen.get() && rt.seen_watch_rules.with(|prev| prev == &rules) {
        return;
    }
    rt.seen_watch_gen.replace(generation);
    rt.seen_watch_rules.replace(rules.clone());
    let prepared = rt
        .controls
        .hub
        .with_session(|s| crate::watch::WatchTracker::prepare(&rules, s));
    let finished = prepared.finish();
    let eval = rt.watch_tracker.with(|t| {
        t.apply(finished, |id| {
            rt.controls.hub.with_session(|s| {
                s.get(id)
                    .map(crate::watch::format_alert_target)
                    .unwrap_or_else(|| format!("#{id}"))
            })
        })
    });
    if !eval.actions.is_empty() {
        let hub = &rt.controls.hub;
        crate::watch::apply_watch_actions(hub, &eval.actions, |url, payload| {
            #[cfg(not(target_arch = "wasm32"))]
            crate::webhook::spawn_watch_webhook(url.to_string(), payload);
            #[cfg(target_arch = "wasm32")]
            hub.dispatch_watch_webhook(url, payload);
        });
    }
    for alert in &eval.new_alerts {
        set_status(
            &rt.controls,
            StatusMsg::WatchAlert {
                rule: alert.rule_name.clone(),
                target: alert.target.clone(),
                count: alert.new_count,
            },
        );
    }
    rt.watch_eval.set(eval);
}

/// Lightweight maintenance pass run only while the main window is closed to tray.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run_background_maintenance(rt: &AppRuntime) {
    if rt.main_open.get_untracked() {
        return;
    }
    rt.controls.hub.expire_clear_undo();
    sync_eq(rt.running, lock_bool(&rt.controls.running));
    sync_val(rt.listen, lock_string(&rt.controls.listen));
    sync_eq(
        rt.use_system_proxy,
        lock_bool(&rt.controls.use_system_proxy),
    );
    let now = clock::now();
    if clock::elapsed(rt.spill_gc_at.get()) >= Duration::from_secs(15) {
        rt.spill_gc_at.replace(now);
        rt.controls.hub.with_session(|s| s.gc_spill(now));
    }
    if !rt.watch_rules.with_untracked(Vec::is_empty) {
        run_watch_evaluation(rt, rt.controls.hub.generation());
    }
    if clock::elapsed(rt.update_probe_at.get()) >= Duration::from_secs(3600) {
        rt.update_probe_at.replace(now);
        if updater::auto_check_due(now) {
            auto_check_update(rt.controls.clone());
        }
    }
}

/// Installs the low-frequency background timer owned by `App()` so tray state, spill GC, and watch alerts
/// keep running with minimal CPU/memory while the main window is closed.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install_background_maintenance(rt: &AppRuntime) {
    let rt_tick = rt.clone();
    set_interval(Duration::from_millis(500), move || {
        run_background_maintenance(&rt_tick)
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn install_desktop_tray_and_menu(rt: &AppRuntime) {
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
