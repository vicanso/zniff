//! 16 ms workspace tick loop: controls sync, debounced saves, tab switching, list projection, and detail sync.

use super::app_shell::Ws;
#[allow(unused_imports)]
use super::*;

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
        self.poll_from(|cur| cur == next, |_| next.clone())
    }

    fn poll_with(&mut self, same: impl FnOnce(&T) -> bool, make: impl FnOnce() -> T) -> Option<T> {
        self.poll_from(same, |_| make())
    }

    fn poll_from(
        &mut self,
        same: impl FnOnce(&T) -> bool,
        make: impl FnOnce(&T) -> T,
    ) -> Option<T> {
        if !same(&self.val) {
            self.val = make(&self.val);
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
    #[cfg(not(target_arch = "wasm32"))]
    seen_tp_status_rev: u64,
    #[cfg(not(target_arch = "wasm32"))]
    seen_tp_apps_rev: u64,
    config_err_probe_at: SystemTime,
    win_probe_at: SystemTime,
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
        #[cfg(not(target_arch = "wasm32"))]
        seen_tp_status_rev: 0,
        #[cfg(not(target_arch = "wasm32"))]
        seen_tp_apps_rev: 0,
        config_err_probe_at: SystemTime::UNIX_EPOCH,
        win_probe_at: SystemTime::UNIX_EPOCH,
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

fn tick_controls_and_ca(rt: &AppRuntime, ws: Ws, sync: &mut TickSync, pane_px: &Cell<f32>) {
    let controls = &rt.controls;
    let width = pane_px.get();
    if width > 0.0 && (width - ws.shown.pane_width.get_untracked()).abs() > 1.0 {
        ws.shown.pane_width.set(width);
    }
    sync_val(ws.share_id, controls.hub.share_id().unwrap_or_default());
    sync_locked_val(&controls.update_state, ws.update_state);
    sync_eq(
        ws.profiles.commercial_enabled,
        lock_bool(&controls.commercial_enabled),
    );
    sync_locked_val(&controls.license, ws.profiles.license);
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
    sync_config_error(
        controls,
        ws.config_broken,
        ws.config_broken_dismissed,
        &mut sync.config_err_probe_at,
    );
    sync_locked_val(&controls.status, ws.status);
    let running_now = lock_bool(&controls.running);
    sync_eq(rt.running, running_now);
    #[cfg(not(target_arch = "wasm32"))]
    {
        sync_eq(ws.adb_count, launcher::configured_adb_count());
        let tp_rev = crate::transparent_proxy::status_revision();
        if tp_rev != sync.seen_tp_status_rev {
            sync.seen_tp_status_rev = tp_rev;
            let tp = crate::transparent_proxy::cached_status();
            sync_eq(ws.tp_active, tp.is_on_or_starting());
            sync_val(ws.tp_status, tp);
        }
        let apps_rev = crate::transparent_proxy::running_apps_revision();
        if apps_rev != sync.seen_tp_apps_rev {
            sync.seen_tp_apps_rev = apps_rev;
            sync_val(ws.tp_apps, crate::transparent_proxy::cached_running_apps());
        }
        let tp_pending = ws.tp_status.with_untracked(|tp| {
            tp.embedded
                && matches!(
                    tp.state,
                    crate::transparent_proxy::TpState::NeedsApproval
                        | crate::transparent_proxy::TpState::Starting
                        | crate::transparent_proxy::TpState::Stopping
                )
        });
        if tp_pending {
            poll_transparent_proxy_if_pending(&sync.tp_probe_at);
        }
    }
    if ws.pending_qr.get_untracked() {
        let qr_blocked = ws.status.with_untracked(|s| {
            matches!(
                s,
                StatusMsg::BindFailed { .. } | StatusMsg::CaUnavailable(_)
            )
        });
        if running_now || qr_blocked {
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
    sync_locked_val(&controls.listen, rt.listen);
    sync_eq(ws.ca_ui.status, lock_ca_status(controls));
    sync_locked_val(&controls.active_external_ca, ws.ca_ui.active_external);
    sync_locked_val(&controls.external_cas, ws.ca_ui.detected_external);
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
    if paused_now.is_some() {
        sync_eq(ws.paused_count, controls.hub.paused_queue_len());
        sync_val(ws.paused_queue, controls.hub.paused_queue());
    } else {
        sync_eq(ws.paused_count, 0);
        if ws.paused_queue.with_untracked(|q| !q.is_empty()) {
            ws.paused_queue.set(Vec::new());
        }
    }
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
        std::mem::replace(&mut sync.seen_lan_rev, r) != r
            && rt.listen.with_untracked(|l| is_listening_lan(l))
    };
    #[cfg(not(target_arch = "wasm32"))]
    let lan_changed = false;
    if rt.listen.with_untracked(|l| l != &sync.seen_listen) || lan_changed {
        let listen_now = rt.listen.get_untracked();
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
    rt.listen.with_untracked(|listen| {
        poll_lan_hotplug_if_due(
            &mut sync.lan_hotplug_at,
            listen,
            ws.qr_open.get_untracked(),
            &rt.controls,
            LanHotplugSignals {
                addrs: ws.lan_addrs,
                choice: ws.lan_choice,
                url: ws.lan_url,
                qr_path: ws.qr_path,
            },
        );
    });
    if clock::elapsed(sync.win_probe_at) >= Duration::from_millis(160) {
        sync.win_probe_at = clock::now();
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
        let settled = match desktop_snap {
            Some(w) => sync.win_db.poll(&w),
            None => {
                let sz = window();
                if sz.width.0.is_finite()
                    && sz.height.0.is_finite()
                    && sz.width.0 > 0.0
                    && sz.height.0 > 0.0
                {
                    let w = config::clamp_window_width(sz.width.0.round() as u32);
                    let h = config::clamp_window_height(sz.height.0.round() as u32);
                    sync.win_db.poll_from(
                        |cur| cur.width == w && cur.height == h,
                        |cur| WindowPlacementSnapshot {
                            width: w,
                            height: h,
                            ..cur.clone()
                        },
                    )
                } else {
                    None
                }
            }
        };
        if let Some(settled) = settled {
            remember_window_placement(&rt.controls, &settled);
        }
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
            let vis_flows = resolve_flows_for_pairs(s, &matched, show_non_http);
            session::FilteredStats::from_flows(vis_flows)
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
