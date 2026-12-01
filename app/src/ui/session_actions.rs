#[allow(unused_imports)]
use super::*;

/// Clears live session flows and resets tab baseline without requiring workspace UI signals.
pub(crate) fn clear_captured_session(controls: &Controls) -> bool {
    if guard_read_only_tab(controls) {
        return false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::script_worker::clear_script_caches();
    let cleared = controls.hub.clear_session_with_undo();
    clear_pending_replay_diff(controls);
    controls
        .session_tabs
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clear_baseline_for_tab(LIVE_TAB_ID);
    if cleared > 0 {
        set_status(controls, StatusMsg::ClearedFlows { count: cleared });
    } else {
        crate::session::trim_memory();
    }
    true
}

pub(crate) fn clear_captured(
    controls: &Controls,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    compose: Compose,
    seq_builder: SeqBuilder,
    shown: Shown,
) {
    if !clear_captured_session(controls) {
        return;
    }
    selected.set(None);
    baseline.set(None);
    reset_compose(compose);
    close_sequence_diagram(seq_builder);
    clear_shown(shown);
}

pub(crate) fn undo_clear_captured(controls: &Controls) -> usize {
    let restored = controls.hub.undo_clear_session();
    if restored > 0 {
        set_status(controls, StatusMsg::ClearUndone { count: restored });
    }
    restored
}

pub(crate) fn clear_unpinned_captured(
    controls: &Controls,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    compose: Compose,
    seq_builder: SeqBuilder,
    shown: Shown,
) {
    if guard_read_only_tab(controls) {
        return;
    }
    let cleared = controls.hub.clear_unpinned();
    if let Some(id) = selected.get()
        && controls
            .hub
            .with_session(|session| session.get(id).is_none())
    {
        selected.set(None);
        reset_compose(compose);
        clear_shown(shown);
    }
    if let Some(id) = baseline.get()
        && controls
            .hub
            .with_session(|session| session.get(id).is_none())
    {
        controls
            .session_tabs
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear_baseline_for_tab(LIVE_TAB_ID);
        baseline.set(None);
    }
    if seq_builder.open.get() {
        let remaining_empty = controls.hub.with_session(|session| {
            seq_builder
                .items
                .update(|items| items.retain(|item| session.get(item.id).is_some()));
            seq_builder.items.with(Vec::is_empty)
        });
        if remaining_empty {
            close_sequence_diagram(seq_builder);
        } else {
            refresh_seq_diagram(controls, seq_builder);
        }
    }
    if cleared > 0 {
        set_status(controls, StatusMsg::ClearedFlows { count: cleared });
    }
    crate::session::trim_memory();
}

pub(crate) fn save_flow_comment(controls: &Controls, id: Option<u64>, shown: Shown) {
    if guard_read_only_tab(controls) {
        shown.editing_comment.set(false);
        return;
    }
    let Some(id) = id else {
        shown.editing_comment.set(false);
        return;
    };
    let clean = shown.comment.get().trim().to_string();
    shown.comment.set(clean.clone());
    shown.editing_comment.set(false);
    let _ = controls.hub.set_comment(id, &clean);
}

/// Next id in the filtered list. `delta` is `-1` for up and `1` for down.
/// An empty list stays unselected. With nothing selected, down takes the
/// first row and up the last. Either end clamps. An id that is not in the
/// list is treated as no selection.
pub(crate) fn neighbor_by<T>(
    items: &[T],
    id_of: impl Fn(&T) -> u64,
    selected: Option<u64>,
    delta: i32,
) -> Option<u64> {
    if items.is_empty() {
        return None;
    }
    let end_id = || {
        if delta < 0 {
            id_of(&items[items.len() - 1])
        } else {
            id_of(&items[0])
        }
    };
    let Some(current) = selected else {
        return Some(end_id());
    };
    let Some(index) = items.iter().position(|item| id_of(item) == current) else {
        return Some(end_id());
    };
    let last = items.len() as i64 - 1;
    let next = (index as i64 + i64::from(delta)).clamp(0, last) as usize;
    Some(id_of(&items[next]))
}

#[cfg(test)]
pub(crate) fn neighbor(ids: &[u64], selected: Option<u64>, delta: i32) -> Option<u64> {
    neighbor_by(ids, |id| *id, selected, delta)
}

pub(crate) fn step_selected(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    compose: Compose,
    delta: i32,
) {
    let next = rows.with(|rows| neighbor_by(rows, |row| row.id, selected.get(), delta));
    if selected.get() != next {
        reset_compose(compose);
        selected.set(next);
    }
}

pub(crate) fn queue_pending_replay_diff(controls: &Controls, source_id: u64, replayed_id: u64) {
    if source_id == replayed_id {
        return;
    }
    *controls
        .pending_replay_diff
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some((source_id, replayed_id));
}

pub(crate) fn clear_pending_replay_diff(controls: &Controls) {
    *controls
        .pending_replay_diff
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = None;
}

pub(crate) fn take_pending_replay_diff(controls: &Controls) -> Option<(u64, u64)> {
    controls
        .pending_replay_diff
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplayDiffPlan {
    Apply,
    WaitForSync,
    Drop,
}

pub(crate) fn plan_replay_auto_diff(hub: &Hub, source_id: u64, replayed_id: u64) -> ReplayDiffPlan {
    if source_id == replayed_id {
        return ReplayDiffPlan::Drop;
    }
    let (has_source, has_replayed) = hub.with_session(|session| {
        (
            session.get(source_id).is_some(),
            session.get(replayed_id).is_some(),
        )
    });
    if !has_source {
        ReplayDiffPlan::Drop
    } else if !has_replayed {
        ReplayDiffPlan::WaitForSync
    } else {
        ReplayDiffPlan::Apply
    }
}

pub(crate) fn unfold_diff_bits(bits: u8) -> u8 {
    bits & !FOLD_DIFF
}

/// Applies a completed replay's auto-diff state: sets `source_id` as baseline,
/// selects `replayed_id`, unfolds the line-level diff card, and closes compose.
/// Returns `false` if `source_id` still exists but `replayed_id` has not synced
/// into the local session yet (e.g. pending a Wasm poll cycle), so the caller
/// can keep it queued for the next tick.
pub(crate) fn apply_replay_auto_diff(
    hub: &Hub,
    source_id: u64,
    replayed_id: u64,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    compose: Compose,
) -> bool {
    match plan_replay_auto_diff(hub, source_id, replayed_id) {
        ReplayDiffPlan::Drop => true,
        ReplayDiffPlan::WaitForSync => false,
        ReplayDiffPlan::Apply => {
            baseline.set(Some(source_id));
            selected.set(Some(replayed_id));
            folded.update(|bits| *bits = unfold_diff_bits(*bits));
            if compose.composing.get_untracked() || compose.inline_mock.open.get_untracked() {
                reset_compose(compose);
            }
            true
        }
    }
}

pub(crate) fn replay_flow(controls: &Arc<Controls>, id: Option<u64>, edit: ReplayOverride) {
    let hub = controls.hub.clone();
    let Some(id) = id else {
        if edit.url.as_deref().is_some_and(|u| !u.trim().is_empty()) {
            let controls = Arc::clone(controls);
            hub.send_composed_later(edit, move |result| match result {
                Ok(new_id) => set_status(&controls, StatusMsg::Replayed(new_id)),
                Err(err) => set_status(&controls, StatusMsg::ReplayFailed(format!("{err:#}"))),
            });
        } else {
            set_status(controls, StatusMsg::NeedSelection);
        }
        return;
    };
    if guard_read_only_tab(controls) {
        return;
    }
    if refuse_relay(controls, Some(id)) {
        return;
    }
    let controls = Arc::clone(controls);
    hub.replay_later(id, edit, move |result| match result {
        Ok(new_id) => {
            queue_pending_replay_diff(&controls, id, new_id);
            set_status(&controls, StatusMsg::Replayed(new_id));
        }
        Err(err) => set_status(&controls, StatusMsg::ReplayFailed(format!("{err:#}"))),
    });
}

pub(crate) fn repeat_flow_batch(controls: &Arc<Controls>, id: Option<u64>, shown: Shown) {
    let Some(id) = id else {
        shown.repeating.set(false);
        set_status(controls, StatusMsg::NeedSelection);
        return;
    };
    let count = present::parse_repeat_count(&shown.repeat_count.get());
    let interval_ms = present::parse_repeat_interval_ms(&shown.repeat_interval.get());
    let concurrency = present::parse_repeat_concurrency(&shown.repeat_concurrency.get());
    shown.repeat_count.set(count.to_string());
    shown.repeat_interval.set(interval_ms.to_string());
    shown.repeat_concurrency.set(concurrency.to_string());
    shown.repeating.set(false);
    if guard_read_only_tab(controls) {
        return;
    }
    if refuse_relay(controls, Some(id)) {
        return;
    }
    let hub = controls.hub.clone();
    let controls = Arc::clone(controls);
    hub.replay_batch_later(
        id,
        count,
        concurrency,
        interval_ms,
        ReplayOverride::default(),
        move |result| match result {
            Ok(ids) => set_status(
                &controls,
                StatusMsg::Repeated {
                    id,
                    count: ids.len() as u32,
                },
            ),
            Err(err) => set_status(&controls, StatusMsg::ReplayFailed(format!("{err:#}"))),
        },
    );
}

pub(crate) fn parse_header_text(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn unix_secs_now() -> u64 {
    clock::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(not(target_arch = "wasm32"))]
fn matched_hydrated_flows(controls: &Controls, filter: &str) -> Vec<session::Flow> {
    let matched = active_matching_ids(controls, filter);
    with_active_session(controls, |session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| session.hydrated(id))
            .collect::<Vec<_>>()
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_export_save(
    controls: Arc<Controls>,
    dialog: nsh_core::file_dialog::SaveDialog,
    bytes: Vec<u8>,
) {
    spawn_detached(async move {
        match pick_save_path_after_paint(dialog).await {
            DialogOutcome::Picked(path) => {
                if let Err(err) = write_export_file(&path, &bytes) {
                    set_status(&controls, StatusMsg::ExportFailed(err.to_string()));
                    return;
                }
                let text = path.display().to_string();
                set_clipboard(text.clone());
                set_status(&controls, StatusMsg::Exported(text));
            }
            DialogOutcome::Cancelled => set_status(&controls, StatusMsg::ExportCancelled),
            DialogOutcome::Busy => {}
            DialogOutcome::Failed(err) => set_status(&controls, StatusMsg::ExportFailed(err)),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_har_file(controls: Arc<Controls>, filter: &str) {
    let redact = redact_options(&controls);
    let value = if is_active_tab_read_only(&controls) {
        let flows = matched_hydrated_flows(&controls, filter);
        crate::har::export_har_with_redact(&flows, &redact)
    } else {
        controls
            .hub
            .export_har_matching_with_redact(filter, &redact)
    };
    let bytes = match serde_json::to_vec_pretty(&value) {
        Ok(bytes) => bytes,
        Err(err) => {
            set_status(&controls, StatusMsg::ExportFailed(err.to_string()));
            return;
        }
    };
    let secs = unix_secs_now();
    let dialog = save_dialog_with_default_dir()
        .file_name(format!("zniff-{secs}.har"))
        .filter(nsh_core::file_dialog::FileFilter::new("HAR", ["har"]));
    spawn_export_save(controls, dialog, bytes);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_diagnostics_file(controls: Arc<Controls>) {
    let secs = unix_secs_now();
    let cfg = saved_config();
    let ca_status_str = match lock_ca_status(&controls) {
        ca::CaStatus::Trusted => "trusted",
        ca::CaStatus::InstalledUntrusted => "installed_untrusted",
        ca::CaStatus::NotInstalled => "not_installed",
    };
    let active_external_ca = lock_active_external_ca(&controls).map(|ext| ext.tool_name);
    let detected_external_cas = lock_external_cas(&controls)
        .into_iter()
        .map(|ext| ext.tool_name)
        .collect();
    let capturing = *controls
        .running
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let listen_addr = lock_string(&controls.listen);
    let use_system_proxy = lock_bool(&controls.use_system_proxy);
    let config_load_error = current_config_error(&controls);

    let bundle = controls.hub.with_session(|session| {
        crate::diagnostics::build_diagnostics_bundle(crate::diagnostics::DiagnosticsInput {
            generated_at_unix_secs: secs,
            dev_mode: config::is_dev_mode(),
            capturing,
            listen_addr,
            use_system_proxy,
            config_load_error,
            startup: None,
            ca: crate::diagnostics::CaDiagnostics {
                status: ca_status_str.to_string(),
                active_external_ca,
                detected_external_cas,
            },
            config: &cfg,
            session,
        })
    });
    let json = match bundle.to_pretty_json() {
        Ok(json) => json,
        Err(err) => {
            set_status(&controls, StatusMsg::ExportFailed(err.to_string()));
            return;
        }
    };
    let dialog = save_dialog_with_default_dir()
        .file_name(format!("zniff-diagnostics-{secs}.json"))
        .filter(nsh_core::file_dialog::FileFilter::new("JSON", ["json"]));
    spawn_export_save(controls, dialog, json.into_bytes());
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_diagnostics_file(controls: Arc<Controls>) {
    let secs = clock::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let cfg = saved_config();
    let capturing = *controls
        .running
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let listen_addr = lock_string(&controls.listen);
    let config_load_error = current_config_error(&controls);
    let bundle = controls.hub.with_session(|session| {
        crate::diagnostics::build_diagnostics_bundle(crate::diagnostics::DiagnosticsInput {
            generated_at_unix_secs: secs,
            dev_mode: false,
            capturing,
            listen_addr,
            use_system_proxy: false,
            config_load_error,
            startup: None,
            ca: crate::diagnostics::CaDiagnostics {
                status: "server_managed".to_string(),
                active_external_ca: None,
                detected_external_cas: vec![],
            },
            config: &cfg,
            session,
        })
    });
    match bundle.to_pretty_json() {
        Ok(json) => {
            set_clipboard(json);
            set_status(&controls, StatusMsg::CopiedDiagnostics);
        }
        Err(err) => set_status(&controls, StatusMsg::ExportFailed(err.to_string())),
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_response_web(controls: Arc<Controls>, id: Option<u64>) {
    let Some(id) = id else {
        set_status(&controls, StatusMsg::NeedSelection);
        return;
    };
    let rel = format!("api/flows/{id}/body");
    spawn_detached(async move {
        let Some(url) = proxy::resolve_web_api_url(&rel).await else {
            set_status(
                &controls,
                StatusMsg::ExportFailed("open_url blocked".into()),
            );
            return;
        };
        if open_url(url).await {
            set_status(&controls, StatusMsg::Saved(format!("flow-{id}")));
        } else {
            set_status(
                &controls,
                StatusMsg::ExportFailed("open_url blocked".into()),
            );
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn export_filter_query(controls: &Controls, filter: &str) -> String {
    let redact_on = lock_bool(&controls.redact_export);
    let redact_strict = lock_bool(&controls.redact_strict);
    let redact_fields = lock_string(&controls.redact_fields);
    format!(
        "filter={}&redact={}&redact_strict={}&redact_fields={}",
        url_encode_query_component(filter.trim()),
        if redact_on { "1" } else { "0" },
        if redact_strict { "1" } else { "0" },
        url_encode_query_component(&redact_fields),
    )
}

#[cfg(target_arch = "wasm32")]
fn web_export_download(controls: Arc<Controls>, rel: String, exported_name: &'static str) {
    spawn_detached(async move {
        let Some(url) = proxy::resolve_web_api_url(&rel).await else {
            set_status(
                &controls,
                StatusMsg::ExportFailed("open_url blocked".into()),
            );
            return;
        };
        if open_url(url).await {
            set_status(&controls, StatusMsg::Exported(exported_name.into()));
        } else {
            set_status(
                &controls,
                StatusMsg::ExportFailed("open_url blocked".into()),
            );
        }
    });
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_har_file(controls: Arc<Controls>, filter: &str) {
    let rel = format!("api/export.har?{}", export_filter_query(&controls, filter));
    web_export_download(controls, rel, "zniff.har");
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_html_file(controls: Arc<Controls>, filter: &str, zh: bool) {
    let flows = matched_hydrated_flows(&controls, filter);
    let redact = redact_options(&controls);
    let json = share::document_with_redact(&flows, clock::now(), filter, &redact);
    let html = share::page(&json, "", zh);
    let secs = unix_secs_now();
    let dialog = save_dialog_with_default_dir()
        .file_name(format!("zniff-{secs}.html"))
        .filter(nsh_core::file_dialog::FileFilter::new(
            "HTML",
            ["html", "htm"],
        ));
    spawn_export_save(controls, dialog, html.into_bytes());
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_html_file(controls: Arc<Controls>, filter: &str, zh: bool) {
    let rel = format!(
        "api/export.html?{}&lang={}",
        export_filter_query(&controls, filter),
        if zh { "zh" } else { "en" },
    );
    web_export_download(controls, rel, "zniff.html");
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_openapi_file(controls: Arc<Controls>, filter: &str, yaml: bool) {
    let flows = matched_hydrated_flows(&controls, filter);
    let redact = redact_options(&controls);
    let (body, ext, label, exts): (String, &str, &str, &[&str]) = if yaml {
        (
            openapi::build_openapi_yaml(&flows, &redact),
            "yaml",
            "OpenAPI YAML",
            &["yaml", "yml"],
        )
    } else {
        (
            openapi::build_openapi_json(&flows, &redact),
            "json",
            "OpenAPI JSON",
            &["json"],
        )
    };
    let secs = unix_secs_now();
    let dialog = save_dialog_with_default_dir()
        .file_name(format!("zniff-{secs}.openapi.{ext}"))
        .filter(nsh_core::file_dialog::FileFilter::new(
            label,
            exts.iter().copied(),
        ));
    spawn_export_save(controls, dialog, body.into_bytes());
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_openapi_file(controls: Arc<Controls>, filter: &str, yaml: bool) {
    let (endpoint, name) = if yaml {
        ("api/export.openapi.yaml", "zniff.openapi.yaml")
    } else {
        ("api/export.openapi.json", "zniff.openapi.json")
    };
    let rel = format!("{endpoint}?{}", export_filter_query(&controls, filter));
    web_export_download(controls, rel, name);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_collection_file(
    controls: Arc<Controls>,
    filter: &str,
    format: collections::CollectionFormat,
) {
    let flows = matched_hydrated_flows(&controls, filter);
    let redact = redact_options(&controls);
    let body = collections::build_collection(&flows, &redact, format);
    let secs = unix_secs_now();
    let dialog = save_dialog_with_default_dir()
        .file_name(format!("zniff-{secs}.{}", format.file_suffix()))
        .filter(nsh_core::file_dialog::FileFilter::new(
            format.filter_label(),
            format.filter_extensions().iter().copied(),
        ));
    spawn_export_save(controls, dialog, body.into_bytes());
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn export_collection_file(
    controls: Arc<Controls>,
    filter: &str,
    format: collections::CollectionFormat,
) {
    let rel = format!(
        "{}?{}",
        format.web_endpoint(),
        export_filter_query(&controls, filter)
    );
    web_export_download(controls, rel, format.web_filename());
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn copy_openapi_yaml(controls: &Controls, filter: &str) {
    let flows = matched_hydrated_flows(controls, filter);
    let redact = redact_options(controls);
    let doc = openapi::build_openapi_value(&flows, &redact);
    let (paths, operations) = openapi::count_openapi_operations(&doc);
    let yaml = openapi::json_value_to_yaml(&doc);
    set_clipboard(yaml);
    set_status(controls, StatusMsg::CopiedOpenApi { paths, operations });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_mock_dir(controls: Arc<Controls>, filter: &str, rules_text: Signal<String>) {
    let flows = matched_hydrated_flows(&controls, filter);
    if !flows.iter().any(|f| {
        f.protocol != session::Protocol::Tunnel
            && !f.method.eq_ignore_ascii_case("CONNECT")
            && f.status.is_some()
            && (f.url.starts_with("http://") || f.url.starts_with("https://"))
    }) {
        set_status(&controls, StatusMsg::EmptyResponse);
        return;
    }
    let redact = redact_options(&controls);
    let secs = unix_secs_now();
    let dialog = save_dialog_with_default_dir().file_name(format!("zniff-mock-{secs}"));
    spawn_detached(async move {
        match pick_save_path_after_paint(dialog).await {
            DialogOutcome::Picked(path) => {
                let summary = match mock_gen::export_mock_directory(&flows, &path, &redact) {
                    Ok(summary) => summary,
                    Err(err) => {
                        set_status(&controls, StatusMsg::ExportFailed(err.to_string()));
                        return;
                    }
                };
                let next = mock_gen::append_mock_rules(&rules_text.get(), &summary.host_rules);
                rules_text.set(next.clone());
                controls.hub.set_rules(&next);
                if !save_config_or_notify(&controls, PrefName::Rules, |config| config.rules = next)
                {
                    return;
                }
                set_clipboard(summary.root_dir.display().to_string());
                set_status(
                    &controls,
                    StatusMsg::MockExported {
                        files: summary.file_count,
                        hosts: summary.host_rules.len(),
                    },
                );
            }
            DialogOutcome::Cancelled => set_status(&controls, StatusMsg::ExportCancelled),
            DialogOutcome::Busy => {}
            DialogOutcome::Failed(err) => set_status(&controls, StatusMsg::ExportFailed(err)),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn begin_share(
    controls: &Arc<Controls>,
    minutes: u64,
    filter: &str,
    share_id: Signal<String>,
) {
    if !lock_bool(&controls.running) {
        set_status(controls, StatusMsg::ShareNeedsCapture);
        return;
    }
    let (local_base, local_only) = share_base(controls);
    let relay_url = lock_string(&controls.relay_url);
    let relay_token = lock_string(&controls.relay_token);
    let route = match relay::share_route(&relay_url, &relay_token, &local_base, local_only) {
        Ok(route) => route,
        Err(relay::ShareRouteError::BadUrl) => {
            set_status(controls, StatusMsg::RelayBadUrl);
            return;
        }
        Err(relay::ShareRouteError::EmptyToken) => {
            set_status(controls, StatusMsg::RelayNeedToken);
            return;
        }
    };
    stop_relay_push(controls);
    let redact = redact_options(controls);
    let (id, _expires) = controls.hub.begin_share_with_redact(
        Duration::from_secs(minutes.saturating_mul(60)),
        filter,
        redact,
    );
    let (url, via_relay, local_only) = match route {
        relay::ShareRoute::Local { base, local_only } => {
            (format!("{base}/s/{id}"), false, local_only)
        }
        relay::ShareRoute::Relay(base) => {
            let url = base.share_url(&id);
            let status_controls = Arc::clone(controls);
            let shown = url.clone();
            let handle = relay::spawn_push(
                Arc::clone(&controls.hub),
                id.clone(),
                base,
                relay_token.trim().to_string(),
                move |event| match event {
                    relay::PushEvent::Failed(err) => {
                        set_status(&status_controls, StatusMsg::RelayPushFailed(err));
                    }
                    relay::PushEvent::Connected => {
                        set_status(&status_controls, StatusMsg::RelayConnected(shown.clone()));
                    }
                },
            );
            relay::remember_push(handle.clone());
            *controls
                .relay_push
                .lock()
                .unwrap_or_else(|err| err.into_inner()) = Some(handle);
            (url, true, false)
        }
    };
    share_id.set(id);
    set_clipboard(url.clone());
    set_status(
        controls,
        StatusMsg::Shared {
            url,
            minutes,
            local_only,
            relay: via_relay,
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn stop_relay_push(controls: &Controls) {
    if let Some(handle) = controls
        .relay_push
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
    {
        handle.stop();
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn begin_share(
    controls: &Arc<Controls>,
    minutes: u64,
    filter: &str,
    share_id: Signal<String>,
) {
    if !lock_bool(&controls.running) {
        set_status(controls, StatusMsg::ShareNeedsCapture);
        return;
    }
    let redact_opts = redact::RedactOptions::new(
        lock_bool(&controls.redact_export),
        &lock_string(&controls.redact_fields),
    )
    .with_strict(lock_bool(&controls.redact_strict));
    let body = serde_json::json!({
        "op": "begin_share",
        "minutes": minutes,
        "filter": filter,
        "redact": redact_opts.enabled,
        "redact_strict": redact_opts.strict,
        "redact_fields": redact_opts.to_wire_fields(),
        "relay_url": lock_string(&controls.relay_url),
        "relay_token": lock_string(&controls.relay_token),
    })
    .to_string()
    .into_bytes();
    let controls = Arc::clone(controls);
    spawn(async move {
        let request = HttpRequest::post("api/hub", body).header("content-type", "application/json");
        let Ok(response) = fetch(request).await else {
            set_status(&controls, StatusMsg::RelayPushFailed("没有连上".into()));
            return;
        };
        let value: serde_json::Value =
            serde_json::from_str(&response.text()).unwrap_or(serde_json::json!({}));
        if let Some(err) = value.get("error").and_then(serde_json::Value::as_str) {
            let message = if err.contains("口令") {
                StatusMsg::RelayNeedToken
            } else if err.contains("地址") {
                StatusMsg::RelayBadUrl
            } else if err.contains("开始") {
                StatusMsg::ShareNeedsCapture
            } else {
                StatusMsg::RelayPushFailed(err.to_string())
            };
            set_status(&controls, message);
            return;
        }
        let Some(url) = value.get("url").and_then(serde_json::Value::as_str) else {
            set_status(&controls, StatusMsg::RelayPushFailed("没有分享地址".into()));
            return;
        };
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        share_id.set(id);
        set_clipboard(url.to_string());
        let local_only = value
            .get("local_only")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(|| url.contains("127.0.0.1"));
        let relay = value
            .get("relay")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        set_status(
            &controls,
            StatusMsg::Shared {
                url: url.to_string(),
                minutes,
                local_only,
                relay,
            },
        );
    });
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn end_share(controls: &Controls, share_id: Signal<String>) {
    controls.hub.end_share();
    share_id.set(String::new());
    set_status(controls, StatusMsg::ShareStopped);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn end_share(controls: &Controls, share_id: Signal<String>) {
    stop_relay_push(controls);
    controls.hub.end_share();
    share_id.set(String::new());
    set_status(controls, StatusMsg::ShareStopped);
}

/// Address other people can open. `local_only` when the listener is not on every interface.
pub(crate) fn share_base(controls: &Controls) -> (String, bool) {
    let port = lock_port(&controls.listen_port);
    if lock_bool(&controls.listen_all) {
        if let Some(ip) = choose_lan(&lan_addrs(), routed_v4(), "").map(|addr| addr.ip) {
            return (format!("http://{ip}:{port}"), false);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(host) = proxy::web_base_host() {
            return (format!("http://{host}:{port}"), false);
        }
    }
    (format!("http://127.0.0.1:{port}"), true)
}

pub(crate) fn apply_saved_prefs(hub: &Hub) {
    let saved = saved_config();
    hub.set_bypass(&saved.bypass_hosts);
    hub.set_rules(&saved.rules);
    hub.set_rule_groups(&saved.rule_groups);
    hub.set_script_hooks(&saved.script_hooks);
    #[cfg(not(target_arch = "wasm32"))]
    hub.set_reverse_routes(&saved.reverse_proxy.routes);
    hub.set_upstream(&saved.upstream_proxy);
    hub.set_proxy_auth(&config::runtime_proxy_auth(&saved.proxy_auth));
    let allow = config::runtime_allow_hosts(&saved.allow_hosts);
    hub.configure_allow_hosts(&allow.text, allow.strict, allow.locked);
    hub.set_rules_enabled(saved.rules_enabled);
    hub.set_breaks_enabled(saved.breaks_enabled);
    hub.set_show_tunnel_failures(saved.show_tunnel_failures);
    hub.set_relay_ingress(saved.relay_accept, &saved.relay_token);
}

pub(crate) fn refuse_relay(controls: &Controls, id: Option<u64>) -> bool {
    let Some(id) = id else {
        return false;
    };
    let locked = controls.hub.with_session(|session| {
        session
            .get(id)
            .is_some_and(|flow| flow.relay_source.is_some())
    });
    if locked {
        set_status(controls, StatusMsg::RelayViewOnly);
    }
    locked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_auto_diff_plan_handles_apply_wait_and_cleared_session() {
        let dir = std::env::temp_dir().join(format!("zniff-e2-autodiff-{}", std::process::id()));
        let ca = Arc::new(Ca::open(&dir).expect("ca"));
        let hub = Hub::new(ca).expect("hub");
        let _ = std::fs::remove_dir_all(&dir);

        let src_id = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.example.com".into(),
            path: "/v1/items".into(),
            url: "https://api.example.com/v1/items".into(),
            request_headers: Vec::new(),
        });
        let replay_id = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.example.com".into(),
            path: "/v1/items".into(),
            url: "https://api.example.com/v1/items".into(),
            request_headers: Vec::new(),
        });

        assert_eq!(
            plan_replay_auto_diff(&hub, src_id, src_id),
            ReplayDiffPlan::Drop
        );
        assert_eq!(
            plan_replay_auto_diff(&hub, src_id, replay_id + 999),
            ReplayDiffPlan::WaitForSync
        );
        assert_eq!(
            plan_replay_auto_diff(&hub, src_id, replay_id),
            ReplayDiffPlan::Apply
        );
        assert_eq!(unfold_diff_bits(FOLD_DIFF | FOLD_QUERY), FOLD_QUERY);

        hub.clear_session();
        assert_eq!(
            plan_replay_auto_diff(&hub, src_id, replay_id),
            ReplayDiffPlan::Drop
        );
    }
}
