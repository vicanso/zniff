#[allow(unused_imports)]
use super::*;

#[cfg(target_arch = "wasm32")]
#[derive(Clone, PartialEq, Eq)]
pub(super) struct WebPollSnapshot {
    pub(super) capturing: bool,
    pub(super) gen_num: u64,
    pub(super) rev_num: u64,
    pub(super) prefs_rev: u64,
    pub(super) paused_len: usize,
    pub(super) active_ws_ids: Vec<u64>,
    pub(super) share_id: String,
    pub(super) relay_accept: bool,
}

#[cfg(target_arch = "wasm32")]
pub(super) struct WebPollUi {
    pub(super) port_text: Signal<String>,
    pub(super) listen_all: Signal<bool>,
    pub(super) profiles: ProfileSignals,
    pub(super) seq_builder: SeqBuilder,
    pub(super) web_disconnected: Signal<Option<String>>,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct WebServerSyncState {
    pub(super) prefs_rev: u64,
    pub(super) bypass: String,
    pub(super) rules: String,
    pub(super) rule_groups: Vec<config::RuleGroup>,
    pub(super) upstream: String,
    pub(super) filter: String,
    pub(super) relay_url: String,
    pub(super) update_mirror_url: String,
    pub(super) watch_rules: Vec<config::WatchRule>,
    pub(super) timeouts: config::ProxyTimeouts,
    pub(super) max_body_mb: u8,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct WebPollState {
    pub(super) seeded: bool,
    pub(super) seen_error: String,
    pub(super) last_snap: Option<WebPollSnapshot>,
    pub(super) idle_streak: u32,
    pub(super) consecutive_failures: u32,
    pub(super) server_sync: WebServerSyncState,
}

#[cfg(target_arch = "wasm32")]
pub(super) fn json_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(serde_json::Value::as_str)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn json_bool(value: &serde_json::Value, key: &str) -> Option<bool> {
    value.get(key).and_then(serde_json::Value::as_bool)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn json_u64(value: &serde_json::Value, key: &str) -> Option<u64> {
    value.get(key).and_then(serde_json::Value::as_u64)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn json_typed<T: serde::de::DeserializeOwned>(
    value: &serde_json::Value,
    key: &str,
) -> Option<T> {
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
    sync_str_sig(prefs, "ssl_keylog_path", ui.profiles.ssl_keylog_path);
    sync_bool_sig(prefs, "ssl_keylog_locked", ui.profiles.ssl_keylog_locked);
    sync_str_sig(prefs, "update_mirror_url", ui.profiles.update_mirror_url);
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
pub(super) fn apply_web_state_snapshot(
    controls: &Controls,
    ui: &WebPollUi,
    state: &mut WebPollState,
    value: &serde_json::Value,
) -> Option<WebPollSnapshot> {
    let gen_num = json_u64(value, "generation")?;
    let rev_num = json_u64(value, "session_rev")?;
    let prefs_rev = json_u64(value, "prefs_rev").unwrap_or(0);
    controls.hub.apply_state(value);
    if let Some(commercial) = json_bool(value, "commercial_enabled") {
        set_bool(&controls.commercial_enabled, commercial);
        set_sig_if_diff(ui.profiles.commercial_enabled, commercial);
    }
    if let Some(lic_val) = value.get("license")
        && let Ok(summary) = serde_json::from_value::<license::LicenseSummary>(lic_val.clone())
    {
        lock_set(&controls.license, summary.clone());
        set_sig_if_diff(ui.profiles.license, summary);
    }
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
    let mut active_ws_ids: Vec<u64> = value
        .get("active_ws_ids")
        .and_then(serde_json::Value::as_array)
        .map(|items| items.iter().filter_map(serde_json::Value::as_u64).collect())
        .unwrap_or_default();
    active_ws_ids.sort_unstable();
    active_ws_ids.dedup();
    let share_id = json_str(value, "share_id").unwrap_or("").to_string();
    Some(WebPollSnapshot {
        capturing,
        gen_num,
        rev_num,
        prefs_rev,
        paused_len,
        active_ws_ids,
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
        update_mirror_url: str_or("update_mirror_url"),
        watch_rules: json_typed::<Vec<config::WatchRule>>(prefs, "watch_rules")
            .map(config::sanitize_watch_rules)
            .unwrap_or_default(),
        timeouts: json_typed::<config::ProxyTimeouts>(prefs, "timeouts")
            .map(config::ProxyTimeouts::sanitized)
            .unwrap_or_default(),
        max_body_mb: json_u64(prefs, "max_body_mb")
            .map(|v| config::clamp_max_body_mb(v.clamp(1, u64::from(u8::MAX)) as u8))
            .unwrap_or(config::DEFAULT_MAX_BODY_MB),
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
    if pull_str_pref(
        prefs,
        "update_mirror_url",
        ui.profiles.update_mirror_url,
        &mut sync.update_mirror_url,
        &mut cfg.update_mirror_url,
    ) {
        lock_set(&controls.update_mirror_url, sync.update_mirror_url.clone());
    }
    if let Some(items) = json_typed::<Vec<config::WatchRule>>(prefs, "watch_rules") {
        let clean = config::sanitize_watch_rules(items);
        if clean != sync.watch_rules {
            if ui.profiles.watch_rules.get_untracked() == sync.watch_rules {
                ui.profiles.watch_rules.set(clean.clone());
            }
            cfg.watch_rules = clean.clone();
            sync.watch_rules = clean;
        }
    }
    if let Some(next) =
        json_typed::<config::ProxyTimeouts>(prefs, "timeouts").map(config::ProxyTimeouts::sanitized)
        && next != sync.timeouts
    {
        sync.timeouts = next;
        cfg.timeouts = next;
        ui.profiles.timeouts.set(next);
    }
    if let Some(raw_mb) = json_u64(prefs, "max_body_mb") {
        let next = config::clamp_max_body_mb(raw_mb.clamp(1, u64::from(u8::MAX)) as u8);
        if next != sync.max_body_mb {
            sync.max_body_mb = next;
            cfg.max_body_mb = next;
            ui.profiles.max_body_mb.set(next);
        }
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
    if let Some(keylog) = json_str(prefs, "ssl_keylog_path") {
        cfg.ssl_keylog_path = keylog.to_string();
        profiles.ssl_keylog_path.set(keylog.to_string());
    }
    sync_bool_sig(prefs, "ssl_keylog_locked", profiles.ssl_keylog_locked);
    if let Some(url) = json_str(prefs, "relay_url") {
        cfg.relay_url = url.to_string();
        profiles.relay_url.set(url.to_string());
        lock_set(&controls.relay_url, url.to_string());
    }
    if let Some(mirror) = json_str(prefs, "update_mirror_url") {
        cfg.update_mirror_url = mirror.to_string();
        profiles.update_mirror_url.set(mirror.to_string());
        lock_set(&controls.update_mirror_url, mirror.to_string());
    }
    if let Some(items) = json_typed::<Vec<config::WatchRule>>(prefs, "watch_rules") {
        let clean = config::sanitize_watch_rules(items);
        cfg.watch_rules = clean.clone();
        profiles.watch_rules.set(clean);
    }
    if let Some(timeouts) =
        json_typed::<config::ProxyTimeouts>(prefs, "timeouts").map(config::ProxyTimeouts::sanitized)
    {
        cfg.timeouts = timeouts;
        profiles.timeouts.set(timeouts);
    }
    if let Some(raw_mb) = json_u64(prefs, "max_body_mb") {
        let mb = config::clamp_max_body_mb(raw_mb.clamp(1, u64::from(u8::MAX)) as u8);
        cfg.max_body_mb = mb;
        profiles.max_body_mb.set(mb);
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
