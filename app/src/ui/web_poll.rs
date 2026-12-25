#[allow(unused_imports)]
use super::*;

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

#[cfg(target_arch = "wasm32")]
#[derive(Clone, PartialEq, Eq)]
struct WebPollSnapshot {
    capturing: bool,
    gen_num: u64,
    rev_num: u64,
    prefs_rev: u64,
    paused_len: usize,
    share_id: String,
    relay_accept: bool,
}

#[cfg(target_arch = "wasm32")]
struct WebPollUi {
    port_text: Signal<String>,
    listen_all: Signal<bool>,
    profiles: ProfileSignals,
    seq_builder: SeqBuilder,
    web_disconnected: Signal<Option<String>>,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct WebServerSyncState {
    prefs_rev: u64,
    bypass: String,
    rules: String,
    rule_groups: Vec<config::RuleGroup>,
    upstream: String,
    filter: String,
    relay_url: String,
    timeouts: config::ProxyTimeouts,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct WebPollState {
    seeded: bool,
    seen_error: String,
    last_snap: Option<WebPollSnapshot>,
    idle_streak: u32,
    consecutive_failures: u32,
    server_sync: WebServerSyncState,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct WebFlowsSync {
    seeded: bool,
    last_stamp: Option<(u64, u64)>,
    last_synced: Option<(u64, u64, String)>,
    in_flight: Option<(u64, u64, String)>,
    seq: u64,
}

#[cfg(target_arch = "wasm32")]
struct WebPollCursor<'a> {
    filter: &'a str,
    picked: Option<u64>,
    baseline: Option<u64>,
}

#[cfg(target_arch = "wasm32")]
fn json_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(serde_json::Value::as_str)
}

#[cfg(target_arch = "wasm32")]
fn json_bool(value: &serde_json::Value, key: &str) -> Option<bool> {
    value.get(key).and_then(serde_json::Value::as_bool)
}

#[cfg(target_arch = "wasm32")]
fn json_u64(value: &serde_json::Value, key: &str) -> Option<u64> {
    value.get(key).and_then(serde_json::Value::as_u64)
}

#[cfg(target_arch = "wasm32")]
fn json_typed<T: serde::de::DeserializeOwned>(value: &serde_json::Value, key: &str) -> Option<T> {
    value
        .get(key)
        .and_then(|v| serde_json::from_value::<T>(v.clone()).ok())
}

#[cfg(target_arch = "wasm32")]
fn set_sig_if_diff<T: PartialEq + 'static>(sig: Signal<T>, value: T) {
    if sig.with_untracked(|cur| *cur != value) {
        sig.set(value);
    }
}

#[cfg(target_arch = "wasm32")]
fn sync_bool_sig(prefs: &serde_json::Value, key: &str, sig: Signal<bool>) {
    if let Some(on) = json_bool(prefs, key) {
        set_sig_if_diff(sig, on);
    }
}

#[cfg(target_arch = "wasm32")]
fn sync_str_sig(prefs: &serde_json::Value, key: &str, sig: Signal<String>) {
    if let Some(text) = json_str(prefs, key)
        && sig.get_untracked() != text
    {
        sig.set(text.to_string());
    }
}

#[cfg(target_arch = "wasm32")]
fn apply_port_and_lan(
    controls: &Controls,
    ui: &WebPollUi,
    value: &serde_json::Value,
    only_if_diff: bool,
) {
    if let Some(port) = json_port(value)
        && (!only_if_diff || lock_port(&controls.listen_port) != port)
    {
        set_port(&controls.listen_port, port);
        ui.port_text.set(port.to_string());
    }
    if let Some(all) = json_bool(value, "listen_all")
        && (!only_if_diff || lock_bool(&controls.listen_all) != all)
    {
        set_bool(&controls.listen_all, all);
        ui.listen_all.set(all);
    }
}

#[cfg(target_arch = "wasm32")]
fn apply_live_prefs_snapshot(
    controls: &Controls,
    prefs: &serde_json::Value,
    ui: &WebPollUi,
    seeded: bool,
) -> bool {
    let mut relay_accept = ui.profiles.relay_accept.get_untracked();
    if let Some(on) = json_bool(prefs, "relay_accept") {
        relay_accept = on;
        set_sig_if_diff(ui.profiles.relay_accept, on);
    }
    if seeded {
        for (key, sig) in [
            ("rules_enabled", ui.profiles.rules_on),
            ("breaks_enabled", ui.profiles.breaks_on),
            ("show_tunnels", ui.profiles.show_tunnels),
        ] {
            sync_bool_sig(prefs, key, sig);
        }
    }
    sync_str_sig(prefs, "proxy_auth", ui.profiles.proxy_auth);
    sync_str_sig(prefs, "allow_hosts", ui.profiles.allow_hosts);
    sync_bool_sig(prefs, "allow_hosts_strict", ui.profiles.allow_hosts_strict);
    sync_bool_sig(prefs, "allow_hosts_locked", ui.profiles.allow_hosts_locked);
    let cfg_err = json_str(prefs, "config_error")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    lock_set(&controls.config_error, cfg_err);
    if let Some(cfg_path) = json_str(prefs, "config_path") {
        lock_set(&controls.config_path, cfg_path.to_string());
    }
    relay_accept
}

#[cfg(target_arch = "wasm32")]
fn apply_web_state_snapshot(
    controls: &Controls,
    ui: &WebPollUi,
    state: &mut WebPollState,
    value: &serde_json::Value,
) -> Option<WebPollSnapshot> {
    let gen_num = json_u64(value, "generation")?;
    let rev_num = json_u64(value, "session_rev")?;
    let prefs_rev = json_u64(value, "prefs_rev").unwrap_or(0);
    controls.hub.apply_state(value);
    if state.seeded {
        apply_port_and_lan(controls, ui, value, true);
    }
    let relay_accept = value
        .get("prefs")
        .map(|prefs| apply_live_prefs_snapshot(controls, prefs, ui, state.seeded))
        .unwrap_or_else(|| ui.profiles.relay_accept.get_untracked());
    if !state.seeded {
        state.seeded = true;
        apply_port_and_lan(controls, ui, value, false);
        if let Some(prefs) = value.get("prefs") {
            seed_web_prefs(controls, prefs, ui.profiles, ui.seq_builder);
            state.server_sync = capture_server_sync(prefs, prefs_rev);
        }
    } else if prefs_rev != state.server_sync.prefs_rev
        && let Some(prefs) = value.get("prefs").filter(|p| p.get("rules").is_some())
    {
        sync_changed_server_prefs(controls, prefs, prefs_rev, ui, &mut state.server_sync);
    }
    let capturing = json_bool(value, "capturing").unwrap_or(false);
    set_bool(&controls.running, capturing);
    lock_set(
        &controls.listen,
        json_str(value, "listen").unwrap_or("").to_string(),
    );
    let error = json_str(value, "error").unwrap_or("");
    if !error.is_empty() && error != state.seen_error.as_str() {
        state.seen_error = error.to_string();
        set_status(
            controls,
            StatusMsg::BindFailed {
                port: json_port(value).unwrap_or(0),
                err: error.to_string(),
            },
        );
    } else if error.is_empty() {
        state.seen_error.clear();
    }
    let paused_len = value
        .get("paused_queue")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    let share_id = json_str(value, "share_id").unwrap_or("").to_string();
    Some(WebPollSnapshot {
        capturing,
        gen_num,
        rev_num,
        prefs_rev,
        paused_len,
        share_id,
        relay_accept,
    })
}

#[cfg(target_arch = "wasm32")]
fn capture_server_sync(prefs: &serde_json::Value, prefs_rev: u64) -> WebServerSyncState {
    let str_or = |k| json_str(prefs, k).unwrap_or("").to_string();
    WebServerSyncState {
        prefs_rev,
        bypass: str_or("bypass"),
        rules: str_or("rules"),
        rule_groups: json_typed::<Vec<config::RuleGroup>>(prefs, "rule_groups")
            .map(config::sanitize_rule_groups)
            .unwrap_or_default(),
        upstream: str_or("upstream"),
        filter: str_or("filter"),
        relay_url: str_or("relay_url"),
        timeouts: json_typed::<config::ProxyTimeouts>(prefs, "timeouts")
            .map(config::ProxyTimeouts::sanitized)
            .unwrap_or_default(),
    }
}

#[cfg(target_arch = "wasm32")]
fn pull_str_pref(
    prefs: &serde_json::Value,
    key: &str,
    sig: Signal<String>,
    prev: &mut String,
    cfg_dst: &mut String,
) -> bool {
    let Some(text) = json_str(prefs, key) else {
        return false;
    };
    if text == prev.as_str() {
        return false;
    }
    if sig.get_untracked() == *prev {
        sig.set(text.to_string());
    }
    *cfg_dst = text.to_string();
    *prev = text.to_string();
    true
}

#[cfg(target_arch = "wasm32")]
fn sync_typed_list<T: serde::de::DeserializeOwned + Clone + 'static>(
    prefs: &serde_json::Value,
    key: &str,
    sig: Signal<Vec<T>>,
    dst: &mut Vec<T>,
) {
    if let Some(items) = json_typed::<Vec<T>>(prefs, key) {
        *dst = items.clone();
        sig.set(items);
    }
}

#[cfg(target_arch = "wasm32")]
fn sync_changed_server_prefs(
    controls: &Controls,
    prefs: &serde_json::Value,
    prefs_rev: u64,
    ui: &WebPollUi,
    sync: &mut WebServerSyncState,
) {
    let mut cfg = lock_get(web_config_slot());
    pull_str_pref(
        prefs,
        "bypass",
        ui.profiles.bypass,
        &mut sync.bypass,
        &mut cfg.bypass_hosts,
    );
    pull_str_pref(
        prefs,
        "rules",
        ui.profiles.rules,
        &mut sync.rules,
        &mut cfg.rules,
    );
    if let Some(items) = json_typed::<Vec<config::RuleGroup>>(prefs, "rule_groups") {
        let clean = config::sanitize_rule_groups(items);
        if clean != sync.rule_groups {
            if ui.profiles.rule_groups.get_untracked() == sync.rule_groups {
                ui.profiles.rule_groups.set(clean.clone());
            }
            cfg.rule_groups = clean.clone();
            sync.rule_groups = clean;
        }
    }
    pull_str_pref(
        prefs,
        "upstream",
        ui.profiles.upstream,
        &mut sync.upstream,
        &mut cfg.upstream_proxy,
    );
    pull_str_pref(
        prefs,
        "filter",
        ui.profiles.filter,
        &mut sync.filter,
        &mut cfg.filter,
    );
    if pull_str_pref(
        prefs,
        "relay_url",
        ui.profiles.relay_url,
        &mut sync.relay_url,
        &mut cfg.relay_url,
    ) {
        lock_set(&controls.relay_url, sync.relay_url.clone());
    }
    if let Some(next) =
        json_typed::<config::ProxyTimeouts>(prefs, "timeouts").map(config::ProxyTimeouts::sanitized)
        && next != sync.timeouts
    {
        sync.timeouts = next;
        cfg.timeouts = next;
        ui.profiles.timeouts.set(next);
    }
    sync_typed_list(
        prefs,
        "saved_profiles",
        ui.profiles.saved,
        &mut cfg.saved_profiles,
    );
    sync_typed_list(
        prefs,
        "profile_history",
        ui.profiles.history,
        &mut cfg.profile_history,
    );
    sync.prefs_rev = prefs_rev;
    lock_set(web_config_slot(), cfg);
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
    let flows_url = if trimmed_filter.is_empty() {
        "api/flows".to_string()
    } else {
        format!(
            "api/flows?filter={}",
            url_encode_query_component(&trimmed_filter)
        )
    };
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
    controls.hub.apply_flows(payload);
    flows_sync.borrow_mut().last_synced = desired_sync;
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
    let flows_sync = Rc::new(RefCell::new(WebFlowsSync::default()));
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

#[cfg(target_arch = "wasm32")]
fn seed_str(prefs: &serde_json::Value, key: &str, sig: Signal<String>, cfg_dst: &mut String) {
    if let Some(text) = json_str(prefs, key) {
        *cfg_dst = text.to_string();
        sig.set(text.to_string());
    }
}

#[cfg(target_arch = "wasm32")]
fn seed_bool(prefs: &serde_json::Value, key: &str, sig: Signal<bool>, cfg_dst: &mut bool) {
    if let Some(on) = json_bool(prefs, key) {
        *cfg_dst = on;
        sig.set(on);
    }
}

#[cfg(target_arch = "wasm32")]
fn seed_web_profiles_and_redaction(
    controls: &Controls,
    prefs: &serde_json::Value,
    profiles: ProfileSignals,
    seq_builder: SeqBuilder,
    cfg: &mut config::Config,
) {
    sync_typed_list(
        prefs,
        "saved_profiles",
        profiles.saved,
        &mut cfg.saved_profiles,
    );
    sync_typed_list(
        prefs,
        "profile_history",
        profiles.history,
        &mut cfg.profile_history,
    );
    if let Some(active) = json_str(prefs, "active_profile") {
        cfg.active_profile = active.to_string();
        let initial_name = if !active.trim().is_empty() {
            active.to_string()
        } else {
            matched_saved_profile(
                &cfg.saved_profiles,
                &cfg.filter,
                &cfg.bypass_hosts,
                &cfg.rules,
                &cfg.upstream_proxy,
            )
            .unwrap_or_default()
        };
        profiles.name.set(initial_name);
    }
    sync_bool_sig(prefs, "allow_hosts_strict", profiles.allow_hosts_strict);
    sync_bool_sig(prefs, "allow_hosts_locked", profiles.allow_hosts_locked);
    if let Some(url) = json_str(prefs, "relay_url") {
        cfg.relay_url = url.to_string();
        profiles.relay_url.set(url.to_string());
        lock_set(&controls.relay_url, url.to_string());
    }
    if let Some(timeouts) =
        json_typed::<config::ProxyTimeouts>(prefs, "timeouts").map(config::ProxyTimeouts::sanitized)
    {
        cfg.timeouts = timeouts;
        profiles.timeouts.set(timeouts);
    }
    seed_bool(
        prefs,
        "redact_export",
        seq_builder.redact_export,
        &mut cfg.redact_export,
    );
    set_bool(&controls.redact_export, cfg.redact_export);
    seed_bool(
        prefs,
        "redact_strict",
        seq_builder.redact_strict,
        &mut cfg.redact_strict,
    );
    set_bool(&controls.redact_strict, cfg.redact_strict);
    if let Some(fields) = json_str(prefs, "redact_fields") {
        cfg.redact_fields = fields.to_string();
        seq_builder.redact_fields.set(fields.to_string());
        lock_set(&controls.redact_fields, fields.to_string());
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn seed_web_prefs(
    controls: &Controls,
    prefs: &serde_json::Value,
    profiles: ProfileSignals,
    seq_builder: SeqBuilder,
) {
    let mut cfg = lock_get(web_config_slot());
    for (key, sig, dst) in [
        ("bypass", profiles.bypass, &mut cfg.bypass_hosts),
        ("rules", profiles.rules, &mut cfg.rules),
        ("upstream", profiles.upstream, &mut cfg.upstream_proxy),
        ("filter", profiles.filter, &mut cfg.filter),
        ("proxy_auth", profiles.proxy_auth, &mut cfg.proxy_auth),
        ("allow_hosts", profiles.allow_hosts, &mut cfg.allow_hosts),
    ] {
        seed_str(prefs, key, sig, dst);
    }
    if let Some(items) = json_typed::<Vec<config::RuleGroup>>(prefs, "rule_groups") {
        let clean = config::sanitize_rule_groups(items);
        cfg.rule_groups = clean.clone();
        profiles.rule_groups.set(clean);
    }
    for (key, sig, dst) in [
        ("rules_enabled", profiles.rules_on, &mut cfg.rules_enabled),
        (
            "breaks_enabled",
            profiles.breaks_on,
            &mut cfg.breaks_enabled,
        ),
        (
            "show_tunnels",
            profiles.show_tunnels,
            &mut cfg.show_tunnel_failures,
        ),
        ("relay_accept", profiles.relay_accept, &mut cfg.relay_accept),
    ] {
        seed_bool(prefs, key, sig, dst);
    }
    seed_web_profiles_and_redaction(controls, prefs, profiles, seq_builder, &mut cfg);
    lock_set(web_config_slot(), cfg);
}

#[cfg(target_arch = "wasm32")]
fn spawn_web_capture(
    controls: Arc<Controls>,
    stop_first: bool,
    on: bool,
    listen_all: bool,
    port: u16,
) {
    spawn(async move {
        if stop_first {
            let stop_req = HttpRequest::post("api/capture", b"{\"on\":false}".to_vec())
                .header("content-type", "application/json");
            let _ = fetch(stop_req).await;
        }
        let body = if on {
            serde_json::json!({"on": true, "listen_all": listen_all, "port": port})
                .to_string()
                .into_bytes()
        } else {
            b"{\"on\":false}".to_vec()
        };
        let req = HttpRequest::post("api/capture", body).header("content-type", "application/json");
        match fetch(req).await {
            Ok(response) => {
                let value: serde_json::Value =
                    serde_json::from_str(&response.text()).unwrap_or(serde_json::json!({}));
                apply_capture_state(&controls, &value, response.ok());
                proxy::notify_poll_wake();
            }
            Err(err) => set_status(&controls, StatusMsg::BindFailed { port, err }),
        }
    });
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn toggle_capture(controls: Arc<Controls>) {
    let running = lock_bool(&controls.running);
    let listen_all = lock_bool(&controls.listen_all);
    let port = lock_port(&controls.listen_port);
    spawn_web_capture(controls, false, !running, listen_all, port);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn restart_capture(controls: Arc<Controls>) {
    let stop_first = lock_bool(&controls.running);
    let listen_all = lock_bool(&controls.listen_all);
    let port = lock_port(&controls.listen_port);
    spawn_web_capture(controls, stop_first, true, listen_all, port);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn switch_to_lan(controls: Arc<Controls>) {
    set_bool(&controls.listen_all, true);
    let stop_first = lock_bool(&controls.running);
    let port = lock_port(&controls.listen_port);
    spawn_web_capture(controls, stop_first, true, true, port);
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

#[cfg(target_arch = "wasm32")]
pub(crate) fn json_port(value: &serde_json::Value) -> Option<u16> {
    json_u64(value, "listen_port").and_then(|port| u16::try_from(port).ok())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn apply_capture_state(controls: &Controls, value: &serde_json::Value, http_ok: bool) {
    let capturing = json_bool(value, "capturing").unwrap_or(false);
    let port = json_port(value);
    let error = json_str(value, "error").unwrap_or("");
    set_bool(&controls.running, capturing);
    lock_set(
        &controls.listen,
        json_str(value, "listen").unwrap_or("").to_string(),
    );
    if let Some(port) = port {
        set_port(&controls.listen_port, port);
    }
    if let Some(all) = json_bool(value, "listen_all") {
        set_bool(&controls.listen_all, all);
    }
    if capturing {
        set_status(
            controls,
            StatusMsg::Listening {
                port: port.unwrap_or(0),
                via_system_proxy: false,
            },
        );
    } else if !http_ok || !error.is_empty() {
        let err = if error.is_empty() {
            let lang = load_lang_pref().unwrap_or_else(|| lang_from_tag(locale().as_str()));
            t(lang, "没有开始", "not started").to_string()
        } else {
            error.to_string()
        };
        set_status(
            controls,
            StatusMsg::BindFailed {
                port: port.unwrap_or(0),
                err,
            },
        );
    } else {
        set_status(controls, StatusMsg::Stopped);
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn web_config_slot() -> &'static Mutex<config::Config> {
    static SLOT: std::sync::OnceLock<Mutex<config::Config>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(config::Config::default_for(false)))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn saved_config() -> config::Config {
    lock_get(web_config_slot())
}

#[cfg(target_arch = "wasm32")]
const WEB_LOCAL_PREFS_KEY: &str = "zniff.web.local_prefs.v1";

#[cfg(target_arch = "wasm32")]
macro_rules! define_web_local_prefs {
    (
        copy: { $($field:ident : $ty:ty),* $(,)? },
        map: { $($mfield:ident : $mty:ty => $mfn:expr),* $(,)? }
    ) => {
        #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Eq)]
        #[serde(default)]
        struct WebLocalPrefs {
            language: Option<String>,
            font_preset: Option<config::FontPreset>,
            $($field: Option<$ty>,)*
            $($mfield: Option<$mty>,)*
        }

        impl WebLocalPrefs {
            fn differs(before: &config::Config, after: &config::Config) -> bool {
                before.language != after.language
                    || before.font_preset != after.font_preset
                    $(|| before.$field != after.$field)*
                    $(|| before.$mfield != after.$mfield)*
            }

            fn from_config(cfg: &config::Config) -> Self {
                Self {
                    language: cfg.language.clone(),
                    font_preset: Some(cfg.font_preset),
                    $($field: Some(cfg.$field.clone()),)*
                    $($mfield: Some(cfg.$mfield.clone()),)*
                }
            }

            fn apply_to(self, cfg: &mut config::Config) {
                $(if let Some(v) = self.$field { cfg.$field = v; })*
                $(if let Some(v) = self.$mfield { cfg.$mfield = ($mfn)(v); })*
                if let Some(v) = self.language {
                    cfg.language = Some(v);
                }
                if let Some(v) = self.font_preset {
                    cfg.font_preset = v;
                } else if cfg.system_mono_font && cfg.ui_font.is_empty() && cfg.mono_font.is_empty() {
                    cfg.font_preset = config::FontPreset::System;
                }
            }
        }
    };
}

#[cfg(target_arch = "wasm32")]
define_web_local_prefs!(
    copy: {
        theme_mode: config::ThemeMode,
        reduce_transparency: bool,
        layout_mode: config::LayoutMode,
        sidebar_collapsed: bool,
        list_width: u32,
        list_height: u32,
        system_mono_font: bool,
        default_pretty: bool,
        default_json_tree: bool,
        show_non_http: bool,
        onboarding_strip_dismissed: bool,
        show_gap: bool,
        show_elapsed: bool,
        show_host: bool,
        show_client_ip: bool,
        show_size: bool,
        show_full_url: bool,
        folded_cards: Vec<String>,
        column_widths: std::collections::HashMap<String, u32>,
        column_widths_top_bottom: std::collections::HashMap<String, u32>,
        column_order: Vec<String>,
        watch_rules: Vec<config::WatchRule>,
    },
    map: {
        ui_zoom: u16 => config::clamp_ui_zoom,
        active_layout: String => |v: String| config::sanitize_layout_id_pref(&v),
        layout_pane_sizes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u32>> => config::sanitize_layout_pane_sizes,
        sidebar_width: u32 => config::clamp_sidebar_width,
        ui_font: String => |v: String| config::sanitize_font_family(&v),
        mono_font: String => |v: String| config::sanitize_font_family(&v),
        compose_history: Vec<config::ComposeHistoryItem> => config::sanitize_compose_history,
    }
);

#[cfg(target_arch = "wasm32")]
pub(crate) fn hydrate_web_local_prefs() {
    let Some(raw) = nsh_core::storage::Storage::get_item(WEB_LOCAL_PREFS_KEY) else {
        return;
    };
    let Ok(parsed) = serde_json::from_str::<WebLocalPrefs>(&raw) else {
        return;
    };
    lock_with(web_config_slot(), |cfg| parsed.apply_to(cfg));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn hydrate_web_local_prefs() {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn save_config(change: impl FnOnce(&mut config::Config)) -> std::io::Result<()> {
    let (before, after) = lock_with(web_config_slot(), |cfg| {
        let before = cfg.clone();
        change(cfg);
        (before, cfg.clone())
    });
    if WebLocalPrefs::differs(&before, &after)
        && let Ok(json) = serde_json::to_string(&WebLocalPrefs::from_config(&after))
    {
        let _ = nsh_core::storage::Storage::set_item(WEB_LOCAL_PREFS_KEY, json);
    }
    proxy::sync_web_config_diff(&before, &after);
    Ok(())
}
