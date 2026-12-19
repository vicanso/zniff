//! Process-lifetime root runtime, tray close/reopen window lifecycle, workspace tick sync, and list/detail projection.

use super::app_shell::Ws;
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

struct Debounce<T> {
    val: T,
    since: Option<SystemTime>,
    ms: u64,
}

impl<T: PartialEq + Clone> Debounce<T> {
    fn new(val: T, since: Option<SystemTime>, ms: u64) -> Self {
        Self { val, since, ms }
    }

    fn poll(&mut self, next: &T) -> Option<T> {
        if &self.val != next {
            self.val = next.clone();
            self.since = Some(clock::now());
            None
        } else if self
            .since
            .is_some_and(|at| clock::elapsed(at) >= Duration::from_millis(self.ms))
        {
            self.since = None;
            Some(self.val.clone())
        } else {
            None
        }
    }

    fn poll_with(&mut self, same: impl FnOnce(&T) -> bool, make: impl FnOnce() -> T) -> Option<T> {
        if !same(&self.val) {
            self.val = make();
            self.since = Some(clock::now());
            None
        } else if self
            .since
            .is_some_and(|at| clock::elapsed(at) >= Duration::from_millis(self.ms))
        {
            self.since = None;
            Some(self.val.clone())
        } else {
            None
        }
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

/// Filters non-HTTP (`TCP`/`TLS`) tunnel flows out of `raw_matched` when `show_non_http` is false,
/// recomputing each visible row's previous-start timestamp and returning `(visible, hidden_count)`.
pub(crate) fn apply_non_http_visibility(
    session: &session::Session,
    raw_matched: Vec<(u64, Option<SystemTime>)>,
    show_non_http: bool,
) -> (Vec<(u64, Option<SystemTime>)>, usize) {
    if show_non_http {
        return (raw_matched, 0);
    }
    let mut visible = Vec::with_capacity(raw_matched.len());
    let mut hidden = 0_usize;
    let mut prev_started: Option<SystemTime> = None;
    for (id, _) in raw_matched {
        let Some(flow) = session.get(id) else {
            continue;
        };
        if flow.is_non_http_tunnel() {
            hidden += 1;
        } else {
            visible.push((id, prev_started));
            prev_started = Some(flow.started);
        }
    }
    (visible, hidden)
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

struct ProjectedList {
    rows: Vec<Arc<RowLine>>,
    hidden_non_http: usize,
    stats: Option<session::FilteredStats>,
    facets: Option<session::SessionFacets>,
    filter_catalog: Option<FilterSuggestionsCatalog>,
    flow_total: usize,
    memory: String,
    dropped: u64,
    empty_diagnosis: EmptyFilterDiagnosis,
    onboarding: OnboardingTraffic,
    tls_burst: TlsFailureBurst,
}

fn project_runtime_list(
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
        let (vis, hidden) = apply_non_http_visibility(s, matched, show_non_http);
        let vis_f = facet_ids.map(|ids| apply_non_http_visibility(s, ids, show_non_http).0);
        let f_ids = vis_f.as_ref().unwrap_or(&vis);
        let facets = run_sec.then(|| {
            session::SessionFacets::from_flows(f_ids.iter().filter_map(|(id, _)| s.get(*id)))
        });
        let catalog = facets.as_ref().map(|f| {
            FilterSuggestionsCatalog::from_flows(f_ids.iter().filter_map(|(id, _)| s.get(*id)), f)
        });
        let diag = (vis.is_empty() && hidden == 0 && !s.is_empty() && !eff.trim().is_empty())
            .then(|| plan_empty_filter_diagnosis(s, &filter, filter_on, &list_filter));
        let proj = ProjectedList {
            rows: project_rows(s, &vis, lang, sort, path_display, cache),
            hidden_non_http: hidden,
            stats: (want_stats && run_sec).then(|| {
                session::FilteredStats::from_flows(vis.iter().filter_map(|(id, _)| s.get(*id)))
            }),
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

type HistorySnap = (String, String, String, String, bool, bool, bool);
type ListKey = (
    String,
    String,
    bool,
    Lang,
    Option<ListSort>,
    EffectivePathDisplay,
);

struct TickSync {
    filter_db: Debounce<String>,
    history_db: Debounce<HistorySnap>,
    win_db: Debounce<WindowPlacementSnapshot>,
    #[cfg(not(target_arch = "wasm32"))]
    saved_display_id: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    display_checked: bool,
    #[cfg(not(target_arch = "wasm32"))]
    tp_probe_at: Cell<SystemTime>,
    seen_gen: u64,
    list_key: ListKey,
    seen_selected: Option<u64>,
    detail_top_left: bool,
    seen_detail: DetailStamp,
    seen_tabs_ver: u64,
    seen_tab: u64,
    seen_live_count: usize,
    seen_listen: String,
    #[cfg(not(target_arch = "wasm32"))]
    lan_hotplug_at: SystemTime,
    #[cfg(target_arch = "wasm32")]
    seen_lan_rev: u64,
    seen_paused: Option<(u64, BreakSide)>,
    seen_facets_open: bool,
    detail_hold: SystemTime,
    seen_rules_rev: u64,
    seen_denied_gen: u64,
    toast_ids: [Option<u64>; 2],
    row_cache: RowCache,
    throttle: RefreshThrottle,
}

fn history_snap(rt: &AppRuntime, ws: Ws) -> HistorySnap {
    let p = ws.profiles;
    (
        rt.filter.get_untracked(),
        p.bypass.get_untracked(),
        p.rules.get_untracked(),
        p.upstream.get_untracked(),
        p.rules_on.get_untracked(),
        p.breaks_on.get_untracked(),
        p.show_tunnels.get_untracked(),
    )
}

fn history_snap_eq(rt: &AppRuntime, ws: Ws, cur: &HistorySnap) -> bool {
    let p = ws.profiles;
    p.rules_on.get_untracked() == cur.4
        && p.breaks_on.get_untracked() == cur.5
        && p.show_tunnels.get_untracked() == cur.6
        && rt.filter.with_untracked(|s| s == &cur.0)
        && p.bypass.with_untracked(|s| s == &cur.1)
        && p.rules.with_untracked(|s| s == &cur.2)
        && p.upstream.with_untracked(|s| s == &cur.3)
}

fn init_tick_sync(
    rt: &AppRuntime,
    saved: &config::Config,
    ws: Ws,
    snap: &WorkspaceInitialSnapshot,
    row_cache: RowCache,
) -> TickSync {
    let lang = ui_lang(rt.langs);
    let (seen_detail, _) = compute_detail_stamp(
        &rt.controls,
        snap.active_tab,
        snap.selected,
        snap.baseline,
        ws.shown.pretty.get_untracked(),
        lang,
        ws.shown.diff_scope.get_untracked(),
    );
    if snap.selected.is_some() {
        publish_detail_for_controls(&ws.shown, &rt.controls, snap.selected, lang, snap.baseline);
    }
    let eff = ws.effective_filter.get_untracked();
    let list_key = (
        eff.clone(),
        rt.filter.get_untracked(),
        rt.show_non_http.get_untracked(),
        lang,
        rt.sort.get_untracked(),
        effective_path_display(ws.columns.get_untracked(), &eff),
    );
    let win_snap = WindowPlacementSnapshot {
        width: saved.window_width,
        height: saved.window_height,
        x: saved.window_x,
        y: saved.window_y,
        display_id: saved.window_display_id.clone(),
        mode: saved.window_mode.clone(),
    };
    TickSync {
        filter_db: Debounce::new(rt.filter.get_untracked(), None, 500),
        history_db: Debounce::new(history_snap(rt, ws), Some(clock::now()), 1200),
        win_db: Debounce::new(win_snap, None, 500),
        #[cfg(not(target_arch = "wasm32"))]
        saved_display_id: saved
            .window_display_id
            .as_deref()
            .and_then(config::parse_window_display_id),
        #[cfg(not(target_arch = "wasm32"))]
        display_checked: false,
        #[cfg(not(target_arch = "wasm32"))]
        tp_probe_at: Cell::new(clock::now()),
        seen_gen: snap.generation,
        list_key,
        seen_selected: snap.selected,
        detail_top_left: false,
        seen_detail,
        seen_tabs_ver: snap.tabs_ver,
        seen_tab: snap.active_tab,
        seen_live_count: snap.live_count,
        seen_listen: String::new(),
        #[cfg(not(target_arch = "wasm32"))]
        lan_hotplug_at: clock::now(),
        #[cfg(target_arch = "wasm32")]
        seen_lan_rev: u64::MAX,
        seen_paused: None,
        seen_facets_open: false,
        detail_hold: SystemTime::UNIX_EPOCH,
        seen_rules_rev: rt.controls.hub.rules_revision(),
        seen_denied_gen: snap.generation,
        toast_ids: [None; 2],
        row_cache,
        throttle: RefreshThrottle::default(),
    }
}

fn tick_controls_and_ca(
    rt: &AppRuntime,
    ws: Ws,
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] sync: &mut TickSync,
    pane_px: &Cell<f32>,
) {
    let controls = &rt.controls;
    let width = pane_px.get();
    if width > 0.0 && (width - ws.shown.pane_width.get_untracked()).abs() > 1.0 {
        ws.shown.pane_width.set(width);
    }
    sync_val(ws.share_id, controls.hub.share_id().unwrap_or_default());
    sync_val(ws.update_state, lock_update_state(controls));
    #[cfg(not(target_arch = "wasm32"))]
    if clock::elapsed(rt.update_probe_at.get()) >= Duration::from_secs(3600) {
        rt.update_probe_at.replace(clock::now());
        if updater::auto_check_due(clock::now()) {
            auto_check_update(controls.clone());
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(err) = proxy::take_save_error() {
            set_status(controls, StatusMsg::WebConfigUnsaved(err));
        }
        for err in proxy::drain_web_op_errors() {
            set_status(controls, StatusMsg::WebOpFailed(err));
        }
    }
    let cfg_err = current_config_error(controls);
    if ws.config_broken.with_untracked(|cur| cur != &cfg_err) {
        if cfg_err.is_some() {
            ws.config_broken_dismissed.set(false);
        }
        ws.config_broken.set(cfg_err);
    }
    let status_now = lock_status(controls);
    sync_val(ws.status, status_now.clone());
    let running_now = lock_bool(&controls.running);
    sync_eq(rt.running, running_now);
    #[cfg(not(target_arch = "wasm32"))]
    {
        sync_eq(ws.adb_count, launcher::configured_adb_count());
        let tp = crate::transparent_proxy::cached_status();
        sync_eq(ws.tp_active, tp.is_on_or_starting());
        sync_val(ws.tp_status, tp.clone());
        sync_val(ws.tp_apps, crate::transparent_proxy::cached_running_apps());
        if tp.embedded
            && matches!(
                tp.state,
                crate::transparent_proxy::TpState::NeedsApproval
                    | crate::transparent_proxy::TpState::Starting
                    | crate::transparent_proxy::TpState::Stopping
            )
        {
            poll_transparent_proxy_if_pending(&sync.tp_probe_at);
        }
    }
    if ws.pending_qr.get_untracked() {
        if running_now
            || matches!(
                status_now,
                StatusMsg::BindFailed { .. } | StatusMsg::CaUnavailable(_)
            )
        {
            ws.pending_qr.set(false);
        }
        if running_now {
            ws.qr_open.set(true);
        }
    } else if !running_now && ws.qr_open.get_untracked() {
        ws.qr_open.set(false);
    }
}

fn tick_rules_paused_and_lan(rt: &AppRuntime, ws: Ws, sync: &mut TickSync) {
    let controls = &rt.controls;
    let listen_now = lock_string(&controls.listen);
    sync_val(rt.listen, listen_now.clone());
    sync_eq(ws.ca_ui.status, lock_ca_status(controls));
    sync_val(ws.ca_ui.active_external, lock_active_external_ca(controls));
    sync_val(ws.ca_ui.detected_external, lock_external_cas(controls));
    sync_eq(rt.use_system_proxy, lock_bool(&controls.use_system_proxy));
    let rev = controls.hub.rules_revision();
    if rev != sync.seen_rules_rev {
        sync.seen_rules_rev = rev;
        sync_val(ws.profiles.rules, controls.hub.rules_text());
        let groups = controls.hub.rule_groups();
        if ws.profiles.rule_groups.with_untracked(|c| c != &groups) {
            if let Some(ed) = ws.profiles.editing_group.get_untracked()
                && !groups.iter().any(|g| g.name.eq_ignore_ascii_case(&ed))
            {
                ws.profiles.editing_group.set(None);
            }
            ws.profiles.rule_groups.set(groups);
        }
    }
    let paused_now = controls.hub.paused();
    sync_eq(ws.paused, paused_now);
    sync_eq(ws.paused_count, controls.hub.paused_queue_len());
    sync_val(ws.paused_queue, controls.hub.paused_queue());
    if paused_now != sync.seen_paused {
        let prev = std::mem::replace(&mut sync.seen_paused, paused_now);
        if let Some((pid, side)) = paused_now {
            if rt.selected.get_untracked().is_none() {
                rt.selected.set(Some(pid));
            }
            if ws.compose.composing.get_untracked()
                && rt.selected.get_untracked() == Some(pid)
                && ws.compose.response.get_untracked() != matches!(side, BreakSide::Response)
            {
                begin_compose(controls, Some(pid), ws.compose);
            }
        } else if let Some((pid, pside)) = prev
            && ws.compose.composing.get_untracked()
            && (ws.compose.response.get_untracked()
                || (pside == BreakSide::Request && rt.selected.get_untracked() == Some(pid)))
        {
            reset_compose(ws.compose);
        }
    }
    #[cfg(target_arch = "wasm32")]
    let lan_changed = {
        let r = proxy::lan_revision();
        std::mem::replace(&mut sync.seen_lan_rev, r) != r && is_listening_lan(&listen_now)
    };
    #[cfg(not(target_arch = "wasm32"))]
    let lan_changed = false;
    if listen_now != sync.seen_listen || lan_changed {
        sync.seen_listen = listen_now.clone();
        publish_lan(
            &listen_now,
            &ws.lan_choice.get_untracked(),
            ws.lan_addrs,
            ws.lan_choice,
            ws.lan_url,
            ws.qr_path,
        );
    }
    let gen_now = controls.hub.generation();
    if gen_now != sync.seen_denied_gen {
        sync.seen_denied_gen = gen_now;
        sync_val(
            ws.profiles.allow_denied,
            controls.hub.allow_denied_summary(),
        );
    }
}

fn tick_debounced_saves(rt: &AppRuntime, ws: Ws, sync: &mut TickSync) {
    if let Some(settled) = sync.filter_db.poll_with(
        |cur| rt.filter.with_untracked(|s| s == cur),
        || rt.filter.get_untracked(),
    ) {
        remember_filter(&rt.controls, &settled);
    }
    if let Some(h) = sync
        .history_db
        .poll_with(|cur| history_snap_eq(rt, ws, cur), || history_snap(rt, ws))
    {
        record_profile_history(
            &ws.profiles.name.get_untracked(),
            &h.0,
            &h.1,
            &h.2,
            &h.3,
            h.4,
            h.5,
            h.6,
            ws.profiles.history,
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    poll_lan_hotplug_if_due(
        &mut sync.lan_hotplug_at,
        &rt.listen.get_untracked(),
        ws.qr_open.get_untracked(),
        &rt.controls,
        LanHotplugSignals {
            addrs: ws.lan_addrs,
            choice: ws.lan_choice,
            url: ws.lan_url,
            qr_path: ws.qr_path,
        },
    );
    #[cfg(not(target_arch = "wasm32"))]
    let desktop_snap = {
        let st = nsh_core::element::desktop::window_state();
        if !sync.display_checked && st.is_some() {
            let displays = nsh_core::element::desktop::displays();
            if !displays.is_empty() {
                sync.display_checked = true;
                if let Some(id) = sync.saved_display_id
                    && !displays.iter().any(|d| d.id.0 == id)
                {
                    nsh_core::element::desktop::current_window().center(None);
                }
            }
        }
        capture_placement_snapshot(st).map(|(p, snap)| {
            rt.last_placement.replace(Some(p));
            snap
        })
    };
    #[cfg(target_arch = "wasm32")]
    let desktop_snap: Option<WindowPlacementSnapshot> = None;
    let win_now = desktop_snap.or_else(|| {
        let sz = window();
        (sz.width.0.is_finite() && sz.height.0.is_finite() && sz.width.0 > 0.0 && sz.height.0 > 0.0)
            .then(|| WindowPlacementSnapshot {
                width: config::clamp_window_width(sz.width.0.round() as u32),
                height: config::clamp_window_height(sz.height.0.round() as u32),
                ..sync.win_db.val.clone()
            })
    });
    if let Some(w) = win_now
        && let Some(settled) = sync.win_db.poll(&w)
    {
        remember_window_placement(&rt.controls, &settled);
    }
}

fn tick_tabs_and_replay(rt: &AppRuntime, ws: Ws, sync: &mut TickSync) -> (bool, bool) {
    let controls = &rt.controls;
    release_sequence_data(ws.seq_builder);
    let spill_expired = if clock::elapsed(rt.spill_gc_at.get()) >= Duration::from_secs(15) {
        let now = clock::now();
        rt.spill_gc_at.replace(now);
        controls.hub.with_session(|s| s.gc_spill(now))
    } else {
        false
    };
    let tab_now = active_tab_id(controls);
    let tab_switched = tab_now != sync.seen_tab;
    if tab_switched {
        let was_synced = ws.active_tab.get_untracked() == tab_now;
        sync.seen_tab = tab_now;
        ws.active_tab.set(tab_now);
        sync.row_cache.clear();
        if !was_synced && rt.selected.get_untracked().is_some() {
            rt.selected.set(None);
        }
        rt.baseline.set(baseline_id_for_active_tab(controls));
    }
    let (tabs_ver, live_count) = (
        session_tabs_version(controls),
        controls.hub.with_session(|s| s.len()),
    );
    if tabs_ver != sync.seen_tabs_ver || live_count != sync.seen_live_count {
        sync.seen_tabs_ver = tabs_ver;
        sync.seen_live_count = live_count;
        sync_val(ws.session_tabs, session_tab_summaries(controls, live_count));
    }
    if let Some((src, rep)) = take_pending_replay_diff(controls) {
        if apply_replay_auto_diff(
            &controls.hub,
            src,
            rep,
            rt.selected,
            rt.baseline,
            ws.folded,
            ws.compose,
        ) {
            if let Some(flow) = controls.hub.with_session(|s| s.hydrated(src)) {
                controls
                    .session_tabs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_baseline_ref(LIVE_TAB_ID, flow);
            }
        } else {
            queue_pending_replay_diff(controls, src, rep);
        }
    }
    if let Some(modal) = controls
        .pending_action_run
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        ws.action_run_open.set(Some(modal));
    }
    (tab_switched, spill_expired)
}

fn apply_list_projection(ws: Ws, proj: ProjectedList) {
    if let Some(cat) = proj.filter_catalog {
        sync_val(ws.filter_catalog, cat);
    }
    sync_val(ws.empty_diagnosis, proj.empty_diagnosis);
    sync_eq(ws.flow_total, proj.flow_total);
    sync_eq(ws.profiles.hidden_non_http, proj.hidden_non_http);
    sync_eq(ws.onboarding_traffic, proj.onboarding);
    if proj.flow_total == 0 && ws.tls_banner_dismissed.get_untracked() {
        ws.tls_banner_dismissed.set(false);
    }
    sync_eq(ws.tls_failure_burst, proj.tls_burst);
    if let Some(f) = proj.facets {
        sync_val(ws.facets, f);
    }
    let had_rows = ws.rows.with_untracked(|cur| !cur.is_empty());
    if !ws.rows.with_untracked(|cur| same_row_arcs(cur, &proj.rows)) {
        ws.rows.set(proj.rows);
    }
    if had_rows && proj.flow_total == 0 {
        crate::session::trim_memory();
    }
    if let Some(st) = proj.stats {
        sync_val(ws.filtered_stats, st);
    }
    sync_val(ws.memory, proj.memory);
    sync_eq(ws.dropped, proj.dropped);
}

fn tick_list_projection(
    rt: &AppRuntime,
    ws: Ws,
    sync: &mut TickSync,
    tab_switched: bool,
    spill_expired: bool,
) {
    let generation = rt.controls.hub.generation();
    run_watch_evaluation(rt, generation);
    let eff = ws.effective_filter.get_untracked();
    let (lang_now, show_non_http) = (ui_lang(rt.langs), rt.show_non_http.get_untracked());
    let path_disp = effective_path_display(ws.columns.get_untracked(), &eff);
    let next_key = (
        eff.clone(),
        rt.filter.get_untracked(),
        show_non_http,
        lang_now,
        rt.sort.get_untracked(),
        path_disp,
    );
    let facets_open = ws.facets_open.get_untracked();
    let facets_opened = facets_open && !std::mem::replace(&mut sync.seen_facets_open, facets_open);
    let interactive = next_key != sync.list_key || spill_expired || facets_opened || tab_switched;
    let gen_changed = sync.seen_tab == LIVE_TAB_ID && generation != sync.seen_gen;
    let refresh = sync.throttle.decide(
        clock::now(),
        ws.flow_total.get_untracked(),
        interactive,
        gen_changed,
    );
    let want_stats = rt.selected.get_untracked().is_none();
    if refresh.run_list {
        sync.seen_gen = generation;
        sync.list_key = next_key;
        let split_or_facets =
            facets_open || ws.profiles.layout_mode.get_untracked() == config::LayoutMode::Split;
        let proj = project_runtime_list(
            rt,
            &eff,
            (lang_now, path_disp),
            (refresh.run_secondary, want_stats, split_or_facets),
            &mut sync.row_cache,
        );
        apply_list_projection(ws, proj);
    } else if want_stats && sync.seen_selected.is_some() {
        let matched = active_matching_ids(&rt.controls, &eff);
        let st = with_active_session(&rt.controls, |s| {
            let (vis, _) = apply_non_http_visibility(s, matched, show_non_http);
            session::FilteredStats::from_flows(vis.iter().filter_map(|(id, _)| s.get(*id)))
        });
        sync_val(ws.filtered_stats, st);
    }
}

fn tick_detail_pane(rt: &AppRuntime, ws: Ws, sync: &mut TickSync, spill_expired: bool) {
    let selected_now = rt.selected.get_untracked();
    let sh = ws.shown;
    if selected_now != sync.seen_selected {
        sync.seen_selected = selected_now;
        sh.req_doc_preview.set(false);
        sh.res_doc_preview.set(false);
        sh.editing_comment.set(false);
        sh.repeating.set(false);
        let tree_on = sh.default_json_tree.get_untracked() && sh.pretty.get_untracked();
        sh.req_json_tree.set(tree_on);
        sh.res_json_tree.set(tree_on);
        sh.req_search.set(String::new());
        sh.res_search.set(String::new());
        sh.msg_search.set(String::new());
        sh.msg_dir.set(0);
        sh.msg_kind.set(0);
        ws.detail_scroll.scroll_to_offset(px(0.0), false);
        sync.detail_top_left = true;
    } else if sync.detail_top_left {
        ws.detail_scroll.scroll_to_offset(px(0.0), false);
        sync.detail_top_left = false;
    }
    let (baseline_now, lang_now) = (rt.baseline.get_untracked(), ui_lang(rt.langs));
    let (stamp, done) = compute_detail_stamp(
        &rt.controls,
        sync.seen_tab,
        selected_now,
        baseline_now,
        sh.pretty.get_untracked(),
        lang_now,
        sh.diff_scope.get_untracked(),
    );
    if stamp != sync.seen_detail || spill_expired {
        let prev = sync.seen_detail;
        let mut cmp = prev;
        cmp.selected_rev = stamp.selected_rev;
        cmp.baseline_rev = stamp.baseline_rev;
        if !(selected_now.is_some() && !done)
            || cmp != stamp
            || spill_expired
            || clock::elapsed(sync.detail_hold) >= Duration::from_millis(200)
        {
            sync.seen_detail = stamp;
            sync.detail_hold = clock::now();
            if (prev.active_tab, prev.selected, prev.pretty)
                != (stamp.active_tab, stamp.selected, stamp.pretty)
            {
                reset_body_offsets(sh);
            }
            publish_detail_for_controls(&sh, &rt.controls, selected_now, lang_now, baseline_now);
        }
    }
}

pub(crate) fn install_workspace_tick(
    rt: &AppRuntime,
    saved: &config::Config,
    ws: Ws,
    snap: &WorkspaceInitialSnapshot,
    row_cache: RowCache,
    pane_px: Rc<Cell<f32>>,
) {
    let sync = Rc::new(RefCell::new(init_tick_sync(rt, saved, ws, snap, row_cache)));
    let rt_tick = rt.clone();
    set_interval(Duration::from_millis(16), move || {
        tick_layout_async_tasks(
            ws.layout_ui,
            ws.profiles.layout_mode.get_untracked(),
            clock::now(),
        );
        rt_tick.controls.hub.expire_clear_undo();
        let mut s = sync.borrow_mut();
        super::toast_overlay::tick_toasts(&rt_tick.controls, ws, &mut s.toast_ids);
        tick_controls_and_ca(&rt_tick, ws, &mut s, &pane_px);
        tick_rules_paused_and_lan(&rt_tick, ws, &mut s);
        tick_debounced_saves(&rt_tick, ws, &mut s);
        let (tab_switched, spill_expired) = tick_tabs_and_replay(&rt_tick, ws, &mut s);
        tick_list_projection(&rt_tick, ws, &mut s, tab_switched, spill_expired);
        tick_detail_pane(&rt_tick, ws, &mut s, spill_expired);
    });
}
