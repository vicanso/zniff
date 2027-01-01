#[allow(unused_imports)]
use super::*;

pub(crate) use super::web_poll_sync::*;

pub(crate) fn web_disconnected_banner(
    web_disconnected: Signal<Option<String>>,
) -> impl IntoElement {
    when(
        move || web_disconnected.get().is_some(),
        move || {
            let langs = ui_langs();
            view()
                .w_full()
                .min_h(px(32.0))
                .px_3()
                .py_1()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap_2()
                .bg(status_err_bg())
                .border_b_1()
                .border_b_color(status_err_fg())
                .child(glyph_px(13.0, || Glyph::Alert, || color(status_err_fg())))
                .child(
                    text(move || -> SharedString {
                        let (zh, en) = if web_disconnected.get().as_deref() == Some("auth") {
                            (
                                "操作台认证已失效或权限受限（HTTP 401/403），请重新验证或刷新页面。",
                                "Web console authorization failed (HTTP 401/403); re-authenticate or reload.",
                            )
                        } else {
                            (
                                "与 zniff Web 后端连接已断开，正在自动重连…（当前显示为上次同步的缓存数据）",
                                "Disconnected from zniff web backend, reconnecting… (showing last synced state)",
                            )
                        };
                        t(ui_lang(langs), zh, en).into()
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(TEXT_XS))
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(status_err_fg()),
                )
        },
    )
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const WEB_LONG_POLL_WAIT_MS: u64 = 8_000;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const WEB_ACTIVE_FLOOR_MS: u64 = 400;

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn build_web_state_url(
    seeded: bool,
    last_stamp: Option<(u64, u64)>,
    immediate: bool,
) -> String {
    if !seeded {
        return "api/state".to_string();
    }
    if !immediate && let Some((gen_num, rev_num)) = last_stamp {
        return format!(
            "api/state?lite=1&since_gen={gen_num}&since_rev={rev_num}&wait_ms={WEB_LONG_POLL_WAIT_MS}"
        );
    }
    "api/state?lite=1".to_string()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn web_poll_delay_ms(
    capturing: bool,
    state_changed: bool,
    fetch_ok: bool,
    idle_streak: u32,
) -> u64 {
    if !fetch_ok {
        match idle_streak {
            0 | 1 => 1_000,
            2 | 3 => 2_000,
            _ => 4_000,
        }
    } else if state_changed {
        WEB_ACTIVE_FLOOR_MS
    } else if capturing {
        500
    } else {
        1_500
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn url_encode_query_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const WEB_PAGE_SIZE: usize = 2000;

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct WebFlowsSync {
    seeded: bool,
    last_stamp: Option<(u64, u64)>,
    last_synced: Option<(u64, u64, String)>,
    in_flight: Option<(u64, u64, String)>,
    seq: u64,
    pagination: Option<WebPaginationSignals>,
}

#[cfg(target_arch = "wasm32")]
struct WebPollCursor<'a> {
    filter: &'a str,
    picked: Option<u64>,
    baseline: Option<u64>,
}

#[cfg(target_arch = "wasm32")]
async fn sync_web_flows_if_needed(
    controls: &Controls,
    effective_filter: Signal<String>,
    flows_sync: &Rc<RefCell<WebFlowsSync>>,
) {
    let (trimmed_filter, desired_sync, should_fetch, my_seq) = {
        let mut sync = flows_sync.borrow_mut();
        let trimmed_filter = effective_filter.get_untracked().trim().to_string();
        let desired_sync = sync
            .last_stamp
            .map(|(gen_num, rev_num)| (gen_num, rev_num, trimmed_filter.clone()));
        let already_synced = matches!(
            (&sync.last_synced, &desired_sync),
            (Some(prev), Some(next)) if prev == next
        );
        let already_in_flight = matches!(
            (&sync.in_flight, &desired_sync),
            (Some(cur), Some(next)) if cur == next
        );
        if already_synced || already_in_flight {
            (trimmed_filter, desired_sync, false, 0)
        } else {
            sync.seq = sync.seq.wrapping_add(1);
            sync.in_flight = desired_sync.clone();
            (trimmed_filter, desired_sync, true, sync.seq)
        }
    };
    if !should_fetch {
        return;
    }
    let flows_url = WebFlowsPagination::build_flows_url(&trimmed_filter, None, Some(WEB_PAGE_SIZE));
    let result = fetch(HttpRequest::get(flows_url)).await;
    {
        let mut sync = flows_sync.borrow_mut();
        if sync.seq == my_seq {
            sync.in_flight = None;
        }
    }
    let Ok(response) = result else {
        return;
    };
    let Ok(payload) = serde_json::from_str::<proxy::ApiFlowsPayload>(&response.text()) else {
        return;
    };
    let still_current = {
        let sync = flows_sync.borrow();
        sync.seq == my_seq && effective_filter.get_untracked().trim() == trimmed_filter.as_str()
    };
    if !still_current {
        return;
    }
    controls
        .hub
        .apply_flows_for_filter(&trimmed_filter, payload);
    if let Some(sigs) = flows_sync.borrow().pagination.as_ref() {
        sigs.sync_from(controls.hub.pagination_snapshot());
    }
    flows_sync.borrow_mut().last_synced = desired_sync;
}

#[cfg(target_arch = "wasm32")]
async fn fetch_older_web_flows(
    controls: Arc<Controls>,
    effective_filter: Signal<String>,
    pagination: WebPaginationSignals,
) {
    let Some((before_id, expected_filter, expected_epoch)) = controls.hub.begin_loading_older()
    else {
        return;
    };
    pagination.sync_from(controls.hub.pagination_snapshot());
    let url =
        WebFlowsPagination::build_flows_url(&expected_filter, Some(before_id), Some(WEB_PAGE_SIZE));
    let Ok(response) = fetch(HttpRequest::get(url)).await else {
        controls.hub.cancel_loading_older();
        pagination.sync_from(controls.hub.pagination_snapshot());
        return;
    };
    let Ok(payload) = serde_json::from_str::<proxy::ApiFlowsPayload>(&response.text()) else {
        controls.hub.cancel_loading_older();
        pagination.sync_from(controls.hub.pagination_snapshot());
        return;
    };
    let still_same_filter = effective_filter.get_untracked().trim() == expected_filter.as_str();
    if still_same_filter {
        let _ = controls
            .hub
            .apply_older_flows(&expected_filter, expected_epoch, payload);
    } else {
        controls.hub.cancel_loading_older();
    }
    pagination.sync_from(controls.hub.pagination_snapshot());
    proxy::notify_poll_wake();
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn provide_web_pagination_signals(
    controls: Arc<Controls>,
    effective_filter: Signal<String>,
) -> WebPaginationSignals {
    let holder: Rc<RefCell<Option<WebPaginationSignals>>> = Rc::new(RefCell::new(None));
    let cb_holder = Rc::clone(&holder);
    let sigs = WebPaginationSignals::new(Rc::new(move || {
        let Some(sigs) = cb_holder.borrow().clone() else {
            return;
        };
        let controls = controls.clone();
        spawn(fetch_older_web_flows(controls, effective_filter, sigs));
    }));
    *holder.borrow_mut() = Some(sigs.clone());
    provide_context(sigs.clone());
    sigs
}

#[cfg(target_arch = "wasm32")]
struct DetailFetchGuard<'a> {
    hub: &'a Hub,
    id: u64,
}

#[cfg(target_arch = "wasm32")]
impl Drop for DetailFetchGuard<'_> {
    fn drop(&mut self) {
        self.hub.end_detail_fetch(self.id);
    }
}

#[cfg(target_arch = "wasm32")]
async fn hydrate_selected_web_details(controls: &Controls, picked: Option<u64>, base: Option<u64>) {
    for maybe_id in [picked, if base != picked { base } else { None }] {
        let Some(id) = maybe_id else {
            continue;
        };
        for _ in 0..2 {
            let needs = controls
                .hub
                .with_session(|session| session.cached_needs_detail(id));
            if !needs || !controls.hub.begin_detail_fetch(id) {
                break;
            }
            let _guard = DetailFetchGuard {
                hub: &controls.hub,
                id,
            };
            let Ok(response) = fetch(HttpRequest::get(format!("api/flows/{id}"))).await else {
                break;
            };
            if response.ok() {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.text()) {
                    controls.hub.fill_detail(&value);
                } else {
                    break;
                }
            } else if response.status() == 404 {
                controls.hub.drop_cached_flow(id);
                proxy::notify_poll_wake();
                break;
            } else {
                break;
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn needs_selected_detail(controls: &Controls, picked: Option<u64>, base: Option<u64>) -> bool {
    [picked, if base != picked { base } else { None }]
        .into_iter()
        .flatten()
        .any(|id| {
            controls
                .hub
                .with_session(|session| session.cached_needs_detail(id))
        })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn start_web_detail_watch(
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
) {
    effect(move || {
        let picked = selected.get();
        let base = baseline.get();
        if needs_selected_detail(&controls, picked, base) {
            let controls = controls.clone();
            spawn(async move {
                hydrate_selected_web_details(&controls, picked, base).await;
            });
        }
    });
}

#[cfg(target_arch = "wasm32")]
async fn wait_next_web_poll(
    controls: &Controls,
    effective_filter: Signal<String>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    web_bg: Signal<bool>,
    cursor: &WebPollCursor<'_>,
    delay_ms: u64,
) -> bool {
    const SLICE_MS: u64 = 150;
    let mut elapsed = 0u64;
    loop {
        if web_bg.get_untracked() {
            return false;
        }
        if proxy::take_poll_wake() {
            return true;
        }
        if elapsed >= delay_ms {
            return false;
        }
        let step = (delay_ms - elapsed).min(SLICE_MS);
        timer(Duration::from_millis(step)).await;
        elapsed += step;
        if effective_filter.get_untracked().trim() != cursor.filter {
            return true;
        }
        let (cur_picked, cur_baseline) = (selected.get_untracked(), baseline.get_untracked());
        if (cur_picked != cursor.picked || cur_baseline != cursor.baseline)
            && needs_selected_detail(controls, cur_picked, cur_baseline)
        {
            return true;
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn bind_web_filter_sync(
    controls: Arc<Controls>,
    effective_filter: Signal<String>,
    flows_sync: Rc<RefCell<WebFlowsSync>>,
    web_bg: Signal<bool>,
) {
    let seen_filter = Rc::new(RefCell::new(None::<String>));
    effect(move || {
        let cur_filter = effective_filter.get().trim().to_string();
        let first = seen_filter.borrow().is_none();
        let changed = seen_filter.borrow().as_deref() != Some(cur_filter.as_str());
        *seen_filter.borrow_mut() = Some(cur_filter);
        if first || !changed || !flows_sync.borrow().seeded || web_bg.get_untracked() {
            return;
        }
        controls.hub.reset_older_pages();
        if let Some(sigs) = flows_sync.borrow().pagination.as_ref() {
            sigs.sync_from(controls.hub.pagination_snapshot());
        }
        let controls = controls.clone();
        let flows_sync = flows_sync.clone();
        spawn(async move {
            sync_web_flows_if_needed(&controls, effective_filter, &flows_sync).await;
        });
    });
}

#[cfg(target_arch = "wasm32")]
fn update_web_conn_status(
    state: &mut WebPollState,
    web_disconnected: Signal<Option<String>>,
    fetch_ok: bool,
    auth_denied: bool,
) {
    if fetch_ok {
        state.consecutive_failures = 0;
        if web_disconnected.get_untracked().is_some() {
            web_disconnected.set(None);
        }
        return;
    }
    state.consecutive_failures = state.consecutive_failures.saturating_add(1);
    let next = if auth_denied {
        Some("auth")
    } else if state.consecutive_failures >= 2 {
        Some("offline")
    } else {
        None
    };
    if let Some(tag) = next
        && web_disconnected.get_untracked().as_deref() != Some(tag)
    {
        web_disconnected.set(Some(tag.to_string()));
    }
}

#[cfg(target_arch = "wasm32")]
async fn poll_web_state_once(
    controls: &Controls,
    ui: &WebPollUi,
    state: &mut WebPollState,
    immediate: bool,
) -> (bool, bool) {
    let last_stamp = state.last_snap.as_ref().map(|s| (s.gen_num, s.rev_num));
    let need_full_prefs = state
        .last_snap
        .as_ref()
        .is_some_and(|s| s.prefs_rev != state.server_sync.prefs_rev);
    let url = if state.seeded && need_full_prefs {
        "api/state".to_string()
    } else {
        build_web_state_url(state.seeded, last_stamp, immediate)
    };
    let mut next_snap = None;
    let mut fetch_ok = false;
    let mut auth_denied = false;
    if let Ok(response) = fetch(HttpRequest::get(url)).await {
        proxy::note_web_state_url(&response.head.url);
        if response.ok() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&response.text()) {
                fetch_ok = true;
                next_snap = apply_web_state_snapshot(controls, ui, state, &value);
            }
        } else if matches!(response.head.status, 401 | 403) {
            auth_denied = true;
        }
    }
    update_web_conn_status(state, ui.web_disconnected, fetch_ok, auth_denied);
    let state_changed = match (&state.last_snap, &next_snap) {
        (Some(prev), Some(next)) => prev != next,
        (None, Some(_)) => true,
        _ => false,
    };
    if let Some(snap) = next_snap {
        state.last_snap = Some(snap);
    }
    if fetch_ok && state_changed {
        state.idle_streak = 0;
    } else {
        state.idle_streak = state.idle_streak.saturating_add(1);
    }
    (fetch_ok, state_changed)
}

/// The browser does not capture. This loop copies the server process into the
/// same signals the desktop tick already reads, using 8s long-polling while in
/// foreground and pausing completely while the tab is hidden (`Background`).
#[cfg(target_arch = "wasm32")]
async fn run_web_poll_loop(
    controls: Arc<Controls>,
    ui: WebPollUi,
    flows_sync: Rc<RefCell<WebFlowsSync>>,
    effective_filter: Signal<String>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    web_bg: Signal<bool>,
) {
    let mut state = WebPollState::default();
    let mut immediate = false;
    loop {
        if state.seeded && web_bg.get_untracked() {
            while web_bg.get_untracked() {
                timer(Duration::from_millis(200)).await;
            }
            let _ = proxy::take_poll_wake();
            immediate = true;
        }
        immediate |= proxy::take_poll_wake();
        let (fetch_ok, state_changed) =
            poll_web_state_once(&controls, &ui, &mut state, std::mem::take(&mut immediate)).await;
        {
            let mut sync = flows_sync.borrow_mut();
            sync.seeded = state.seeded;
            sync.last_stamp = state.last_snap.as_ref().map(|s| (s.gen_num, s.rev_num));
            if let Some(sigs) = sync.pagination.as_ref() {
                sigs.sync_from(controls.hub.pagination_snapshot());
            }
        }
        let trimmed_filter = effective_filter.get_untracked().trim().to_string();
        if fetch_ok {
            sync_web_flows_if_needed(&controls, effective_filter, &flows_sync).await;
        }
        let (picked, base) = (selected.get_untracked(), baseline.get_untracked());
        hydrate_selected_web_details(&controls, picked, base).await;
        let capturing = state.last_snap.as_ref().is_some_and(|s| s.capturing);
        let delay_ms = web_poll_delay_ms(capturing, state_changed, fetch_ok, state.idle_streak);
        let cursor = WebPollCursor {
            filter: &trimmed_filter,
            picked,
            baseline: base,
        };
        if wait_next_web_poll(
            &controls,
            effective_filter,
            selected,
            baseline,
            web_bg,
            &cursor,
            delay_ms,
        )
        .await
        {
            state.idle_streak = 0;
            immediate = true;
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_web_poll(
    controls: Arc<Controls>,
    port_text: Signal<String>,
    listen_all: Signal<bool>,
    profiles: ProfileSignals,
    effective_filter: Signal<String>,
    seq_builder: SeqBuilder,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    web_bg: Signal<bool>,
    web_disconnected: Signal<Option<String>>,
) {
    let flows_sync = Rc::new(RefCell::new(WebFlowsSync {
        pagination: Some(provide_web_pagination_signals(
            controls.clone(),
            effective_filter,
        )),
        ..Default::default()
    }));
    bind_web_filter_sync(
        controls.clone(),
        effective_filter,
        flows_sync.clone(),
        web_bg,
    );
    let ui = WebPollUi {
        port_text,
        listen_all,
        profiles,
        seq_builder,
        web_disconnected,
    };
    spawn(run_web_poll_loop(
        controls,
        ui,
        flows_sync,
        effective_filter,
        selected,
        baseline,
        web_bg,
    ));
}
