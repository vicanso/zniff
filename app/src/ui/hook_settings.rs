//! Reactive state, directory initialization status, and native/wasm32 CRUD
//! actions for in-app TSX Script Hooks (`[[script_hooks]]` + `<data_dir>/hooks`).

#[allow(unused_imports)]
use super::*;

use crate::hook_spec::{
    DEFAULT_HOOK_TIMEOUT_MS, HookInitStatus, HookStage, HookValidationResult, MAX_HOOK_TIMEOUT_MS,
    MIN_HOOK_TIMEOUT_MS, ScriptHookConfig, ScriptHookEntry, default_script_hook_template,
    format_hook_vars_text, parse_hook_vars_text, sanitize_hook_id,
};

#[cfg(target_arch = "wasm32")]
#[path = "hook_settings_web.rs"]
mod web_api;

const HOOK_DELETE_CONFIRM_MS: u64 = 3_500;
const HOOK_COPY_BADGE_MS: u64 = 1_800;

/// Shared reactive state for `<data_dir>/hooks` status, hook list, and TSX script editor.
#[derive(Clone, Copy)]
pub(crate) struct HookUiState {
    pub(crate) init_status: Signal<HookInitStatus>,
    pub(crate) hooks: Signal<Vec<ScriptHookEntry>>,
    pub(crate) loaded: Signal<bool>,
    pub(crate) busy: Signal<bool>,
    pub(crate) editor_open: Signal<bool>,
    pub(crate) editing_original_id: Signal<Option<String>>,
    pub(crate) editing_original_file: Signal<Option<String>>,
    pub(crate) draft_id: Signal<String>,
    pub(crate) draft_name: Signal<String>,
    pub(crate) draft_timeout_ms: Signal<String>,
    pub(crate) draft_stage_req: Signal<bool>,
    pub(crate) draft_stage_res: Signal<bool>,
    pub(crate) draft_stage_preview: Signal<bool>,
    pub(crate) draft_stage_run: Signal<bool>,
    pub(crate) draft_vars_text: Signal<String>,
    pub(crate) draft_source: Signal<String>,
    pub(crate) validation_status: Signal<Option<HookValidationResult>>,
    pub(crate) action_error: Signal<Option<String>>,
    pub(crate) delete_confirm: Signal<Option<(String, SystemTime)>>,
    pub(crate) copy_path_done: Signal<bool>,
    pub(crate) reload_rev: Signal<u64>,
}

/// Initializes reactive UI state for the Script Hooks tab (zero disk/VM work at mount).
pub(crate) fn init_hook_ui_state() -> HookUiState {
    HookUiState {
        init_status: signal(HookInitStatus::default()),
        hooks: signal(Vec::new()),
        loaded: signal(false),
        busy: signal(false),
        editor_open: signal(false),
        editing_original_id: signal(None),
        editing_original_file: signal(None),
        draft_id: signal("custom-hook".to_string()),
        draft_name: signal(String::new()),
        draft_timeout_ms: signal(DEFAULT_HOOK_TIMEOUT_MS.to_string()),
        draft_stage_req: signal(true),
        draft_stage_res: signal(false),
        draft_stage_preview: signal(true),
        draft_stage_run: signal(false),
        draft_vars_text: signal(String::new()),
        draft_source: signal(default_script_hook_template("custom-hook")),
        validation_status: signal(None),
        action_error: signal(None),
        delete_confirm: signal(None),
        copy_path_done: signal(false),
        reload_rev: signal(0),
    }
}

fn next_new_hook_id(hooks: &[ScriptHookEntry]) -> String {
    let base = "custom-hook";
    if !hooks.iter().any(|h| h.id.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    let mut n = 2_usize;
    loop {
        let candidate = format!("{base}-{n}");
        if !hooks.iter().any(|h| h.id.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
        n += 1;
    }
}

/// Single state-transition helper opening the inline hook editor for an existing hook or a new draft.
/// Resets all transient editor-local state (`delete_confirm`, `validation_status`, `action_error`).
pub(crate) fn open_hook_in_editor(state: HookUiState, existing: Option<&ScriptHookEntry>) {
    state.delete_confirm.set(None);
    state.validation_status.set(None);
    state.action_error.set(None);

    match existing {
        Some(entry) => {
            state.editing_original_id.set(Some(entry.id.clone()));
            state
                .editing_original_file
                .set(Some(entry.file_name.clone()));
            state.draft_id.set(entry.id.clone());
            state.draft_name.set(entry.name.clone());
            state.draft_timeout_ms.set(entry.timeout_ms.to_string());
            apply_draft_stages(state, &entry.stages);
            state
                .draft_vars_text
                .set(format_hook_vars_text(&entry.vars));
            let source = if entry.source.is_empty() && !entry.has_file {
                default_script_hook_template(&entry.id)
            } else {
                entry.source.clone()
            };
            state.draft_source.set(source);
        }
        None => {
            let new_id = state.hooks.with_untracked(|list| next_new_hook_id(list));
            state.editing_original_id.set(None);
            state.editing_original_file.set(None);
            state.draft_id.set(new_id.clone());
            state.draft_name.set(new_id.clone());
            state
                .draft_timeout_ms
                .set(DEFAULT_HOOK_TIMEOUT_MS.to_string());
            apply_draft_stages(state, &[HookStage::Request, HookStage::Preview]);
            state.draft_vars_text.set(String::new());
            state
                .draft_source
                .set(default_script_hook_template(&new_id));
        }
    }
    state.editor_open.set(true);
}

/// Closes the inline hook editor and clears transient confirmations/errors.
pub(crate) fn close_hook_editor(state: HookUiState) {
    state.delete_confirm.set(None);
    state.action_error.set(None);
    state.validation_status.set(None);
    state.editor_open.set(false);
}

pub(crate) fn checked_draft_stages(state: HookUiState) -> Vec<HookStage> {
    let mut out = Vec::new();
    if state.draft_stage_req.get_untracked() {
        out.push(HookStage::Request);
    }
    if state.draft_stage_res.get_untracked() {
        out.push(HookStage::Response);
    }
    if state.draft_stage_preview.get_untracked() {
        out.push(HookStage::Preview);
    }
    if state.draft_stage_run.get_untracked() {
        out.push(HookStage::Run);
    }
    out
}

/// Single state-transition helper syncing all four stage checkbox signals at once.
pub(crate) fn apply_draft_stages(state: HookUiState, stages: &[HookStage]) {
    state
        .draft_stage_req
        .set(stages.contains(&HookStage::Request));
    state
        .draft_stage_res
        .set(stages.contains(&HookStage::Response));
    state
        .draft_stage_preview
        .set(stages.contains(&HookStage::Preview));
    state.draft_stage_run.set(stages.contains(&HookStage::Run));
}

pub(crate) fn script_hook_count(hooks: &[ScriptHookEntry]) -> usize {
    hooks.len()
}

pub(crate) fn trigger_copy_hooks_dir(state: HookUiState) {
    let path = state.init_status.with_untracked(|s| s.dir_path.clone());
    if path.is_empty() {
        return;
    }
    set_clipboard(path);
    state.copy_path_done.set(true);
    set_timeout(Duration::from_millis(HOOK_COPY_BADGE_MS), move || {
        state.copy_path_done.set(false);
    });
}

fn parse_draft_payload(
    state: HookUiState,
) -> Result<(ScriptHookConfig, Option<String>, String, String), String> {
    let id = sanitize_hook_id(&state.draft_id.get_untracked())?;
    let timeout_raw = state.draft_timeout_ms.get_untracked();
    let timeout_ms = timeout_raw
        .trim()
        .parse::<u64>()
        .map_err(|_| {
            t(
                ui_lang(ui_langs()),
                "超时时间必须是整数（10–10000 ms）",
                "Timeout must be an integer (10–10000 ms)",
            )
            .to_string()
        })?
        .clamp(MIN_HOOK_TIMEOUT_MS, MAX_HOOK_TIMEOUT_MS);
    let vars = parse_hook_vars_text(&state.draft_vars_text.get_untracked())?;
    let source = state.draft_source.get_untracked();
    if source.trim().is_empty() {
        return Err(t(
            ui_lang(ui_langs()),
            "脚本代码不能为空",
            "Hook script cannot be empty",
        )
        .to_string());
    }
    let raw_name = state.draft_name.get_untracked();
    let name = if raw_name.trim().is_empty() {
        id.clone()
    } else {
        raw_name.trim().to_string()
    };
    let prev_file = state.editing_original_file.get_untracked();
    let ext = if prev_file
        .as_deref()
        .is_some_and(|f| f.ends_with(".ts") && !f.ends_with(".tsx"))
    {
        "ts"
    } else {
        "tsx"
    };
    let script = format!("{id}.{ext}");
    let cfg = ScriptHookConfig {
        id,
        name,
        script,
        stages: checked_draft_stages(state),
        timeout_ms,
        vars,
    };
    let prev_id = state.editing_original_id.get_untracked();
    Ok((cfg, prev_id, prev_file.unwrap_or_default(), source))
}

/// Ensures Hook UI state is populated when opening the Script Hooks tab.
pub(crate) fn ensure_hooks_loaded(state: HookUiState, controls: &Controls) {
    if !state.loaded.get_untracked() {
        refresh_hooks_state(state, controls);
    }
}

/// Refreshes `init_status` and merged hook entries from disk (desktop) or `/api/hooks` (wasm32).
pub(crate) fn refresh_hooks_state(state: HookUiState, controls: &Controls) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir();
        let configured = controls.hub.script_hooks();
        state
            .init_status
            .set(crate::hook_store::inspect_hook_init_status(dir));
        state.hooks.set(crate::hook_store::list_script_hook_entries(
            dir,
            &configured,
        ));
        state.loaded.set(true);
        state.reload_rev.update(|v| *v = v.wrapping_add(1));
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = controls;
        let hub = Arc::clone(&controls.hub);
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::fetch_hooks().await {
                Ok(payload) => {
                    web_api::sync_web_hub_hooks(&hub, &payload.hooks);
                    state.init_status.set(payload.init_status);
                    state.hooks.set(payload.hooks);
                    state.loaded.set(true);
                    state.action_error.set(None);
                    state.reload_rev.update(|v| *v = v.wrapping_add(1));
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Explicitly initializes `<data_dir>/hooks` and writes `zniff-hook.d.ts`, updating status UI live.
pub(crate) fn initialize_hooks_dir_action(state: HookUiState, controls: Arc<Controls>) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        match crate::hook_runtime::ensure_hook_types(&dir) {
            Ok(dts) => {
                let hooks_path = dts
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| dts.display().to_string());
                set_clipboard(hooks_path.clone());
                refresh_hooks_state(state, &controls);
                set_status(
                    &controls,
                    StatusMsg::ScriptHooksInitialized { path: hooks_path },
                );
            }
            Err(err) => {
                let msg = err.to_string();
                state.action_error.set(Some(msg.clone()));
                set_status(&controls, StatusMsg::ScriptHookFailed(msg));
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::init_hooks().await {
                Ok(status) => {
                    let path = status.dir_path.clone();
                    state.init_status.set(status);
                    if !path.is_empty() {
                        set_clipboard(path.clone());
                    }
                    set_status(&controls, StatusMsg::ScriptHooksInitialized { path });
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Validates TSX syntax and QuickJS stage exports for the current editor draft.
pub(crate) fn validate_draft_hook(state: HookUiState) {
    state.action_error.set(None);
    let source = state.draft_source.get_untracked();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let res = crate::hook_store::validate_script_hook_source(&source);
        if res.ok && !res.exported_stages.is_empty() {
            apply_draft_stages(state, &res.exported_stages);
        }
        state.validation_status.set(Some(res));
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::validate_hook(&source).await {
                Ok(res) => {
                    if res.ok && !res.exported_stages.is_empty() {
                        apply_draft_stages(state, &res.exported_stages);
                    }
                    state.validation_status.set(Some(res));
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Validates, writes `.tsx`, updates `[[script_hooks]]`, persists config, and refreshes UI state.
pub(crate) fn save_draft_hook(state: HookUiState, controls: Arc<Controls>) {
    state.delete_confirm.set(None);
    state.action_error.set(None);
    let (cfg, prev_id, prev_file, source) = match parse_draft_payload(state) {
        Ok(parts) => parts,
        Err(err) => {
            state.action_error.set(Some(err));
            return;
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut cfg = cfg;
        let validation = crate::hook_store::validate_script_hook_source(&source);
        let ok = validation.ok;
        if ok {
            cfg.stages = crate::hook_spec::sync_stages_with_exports(
                &cfg.stages,
                &validation.exported_stages,
            );
            apply_draft_stages(state, &cfg.stages);
        }
        state.validation_status.set(Some(validation));
        if !ok {
            return;
        }
        let dir = controls.hub.ca.dir().to_path_buf();
        if let Err(err) = crate::hook_store::save_script_hook_file(&dir, &cfg.script, &source) {
            state.action_error.set(Some(err));
            return;
        }
        let current = controls.hub.script_hooks();
        let next =
            crate::hook_spec::upsert_script_hook_config(&current, cfg.clone(), prev_id.as_deref());
        if !prev_file.is_empty()
            && !prev_file.eq_ignore_ascii_case(&cfg.script)
            && !next
                .iter()
                .any(|c| c.script.eq_ignore_ascii_case(&prev_file))
        {
            let _ = crate::hook_store::delete_script_hook_file(&dir, &prev_file);
        }
        controls.hub.set_script_hooks(&next);
        // TEMP(M1->M5 bridge): persist into `[[scripts]]` until M5 Scripts window replaces `hook_settings`.
        let for_cfg = crate::hook_spec::to_script_configs(&next);
        save_config_or_notify(&controls, PrefName::Rules, move |c| {
            c.scripts = for_cfg;
        });
        state.editing_original_id.set(Some(cfg.id));
        state.editing_original_file.set(Some(cfg.script));
        refresh_hooks_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = prev_file;
        let hub = Arc::clone(&controls.hub);
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::save_hook(&cfg, prev_id.as_deref(), &source).await {
                Ok(res) => {
                    web_api::sync_web_hub_hooks(&hub, &res.hooks);
                    state.init_status.set(res.init_status);
                    state.hooks.set(res.hooks);
                    if let Some(val) = res.validation.as_ref()
                        && val.ok
                        && !val.exported_stages.is_empty()
                    {
                        apply_draft_stages(state, &val.exported_stages);
                    }
                    state.validation_status.set(res.validation);
                    state.editing_original_id.set(Some(cfg.id));
                    state.editing_original_file.set(Some(cfg.script));
                    state.reload_rev.update(|v| *v = v.wrapping_add(1));
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Requires two clicks within 3.5 seconds before deleting a hook config and its `.tsx` script.
pub(crate) fn trigger_delete_hook(
    state: HookUiState,
    id: &str,
    file_name: &str,
    controls: Arc<Controls>,
) {
    let now = clock::now();
    let confirmed = state.delete_confirm.with_untracked(
        |slot| matches!(slot, Some((target, until)) if target == id && now <= *until),
    );
    if !confirmed {
        let arm_until = now + Duration::from_millis(HOOK_DELETE_CONFIRM_MS);
        let armed_id = id.to_string();
        state
            .delete_confirm
            .set(Some((armed_id.clone(), arm_until)));
        set_timeout(Duration::from_millis(HOOK_DELETE_CONFIRM_MS), move || {
            state.delete_confirm.update(|slot| {
                if let Some((cur_id, cur_until)) = slot
                    && *cur_id == armed_id
                    && *cur_until <= clock::now()
                {
                    *slot = None;
                }
            });
        });
        return;
    }
    state.delete_confirm.set(None);
    state.action_error.set(None);

    let editing_this = state
        .editing_original_id
        .with_untracked(|cur| cur.as_deref() == Some(id));

    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        let next = crate::hook_spec::remove_script_hook_config(&controls.hub.script_hooks(), id);
        if let Err(err) = crate::hook_store::delete_script_hook_file(&dir, file_name) {
            state.action_error.set(Some(err));
            return;
        }
        controls.hub.set_script_hooks(&next);
        // TEMP(M1->M5 bridge): persist into `[[scripts]]` until M5 Scripts window replaces `hook_settings`.
        let for_cfg = crate::hook_spec::to_script_configs(&next);
        save_config_or_notify(&controls, PrefName::Rules, move |c| {
            c.scripts = for_cfg;
        });
        if editing_this {
            close_hook_editor(state);
        }
        refresh_hooks_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let id = id.to_string();
        let file_name = file_name.to_string();
        let hub = Arc::clone(&controls.hub);
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::delete_hook(&id, &file_name).await {
                Ok((init_status, hooks)) => {
                    web_api::sync_web_hub_hooks(&hub, &hooks);
                    state.init_status.set(init_status);
                    state.hooks.set(hooks);
                    if editing_this {
                        close_hook_editor(state);
                    }
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Clears the 3-strike timeout circuit breaker for one hook script.
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
pub(crate) fn reset_hook_circuit_action(
    state: HookUiState,
    file_name: &str,
    controls: Arc<Controls>,
) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        if let Err(err) = crate::hook_store::reset_hook_circuit_for_file(&dir, file_name) {
            state.action_error.set(Some(err));
            return;
        }
        refresh_hooks_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let file_name = file_name.to_string();
        state.busy.set(true);
        spawn_detached(async move {
            match web_api::reset_circuit(&file_name).await {
                Ok(hooks) => state.hooks.set(hooks),
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Runs an `onRun` script hook asynchronously and populates `controls.pending_hook_run`.
pub(crate) fn launch_run_script_hook(
    controls: Arc<Controls>,
    hook_id: String,
    filter: String,
    selected: Option<u64>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let configured = controls.hub.script_hooks();
        let res = crate::hook_runtime::eval_run_hook_blocking(
            controls.hub.ca.dir(),
            &configured,
            controls.hub.hook_session_host(),
            &hook_id,
            &filter,
            selected,
        );
        finish_hook_run_result(
            &controls,
            res.map(|r| HookRunModalData {
                hook_id: r.hook_id,
                summary: r.summary,
                cards: r.cards,
                duration_ms: r.duration_ms,
            }),
        );
    });
    #[cfg(target_arch = "wasm32")]
    spawn_detached(async move {
        let res = web_api::run_hook(&hook_id, &filter, selected).await;
        finish_hook_run_result(&controls, res);
    });
}

fn finish_hook_run_result(controls: &Controls, res: Result<HookRunModalData, String>) {
    match res {
        Ok(modal) => {
            let id = modal.hook_id.clone();
            let summary = modal.summary.clone();
            if !modal.cards.is_empty() {
                *controls
                    .pending_hook_run
                    .lock()
                    .unwrap_or_else(|err| err.into_inner()) = Some(modal);
            }
            set_status(controls, StatusMsg::ScriptHookCompleted { id, summary });
        }
        Err(err) => {
            set_status(controls, StatusMsg::ScriptHookFailed(err));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_hooks_folder(controls: &Controls) {
    #[cfg(not(test))]
    {
        let data_dir = controls.hub.ca.dir().to_path_buf();
        let dir = crate::hook_runtime::hooks_dir(&data_dir);
        let _ = crate::hook_runtime::ensure_hook_types(&data_dir);
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&dir).spawn();
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
            #[cfg(target_os = "windows")]
            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
        });
    }
    #[cfg(test)]
    let _ = controls;
}
