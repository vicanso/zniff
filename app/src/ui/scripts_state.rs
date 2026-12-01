//! Reactive state, single selection transition, and native/wasm32 actions for `Scripts`.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use crate::script_spec::{
    ScriptConfig, remove_script_config, sanitize_scripts, set_script_enabled, upsert_script_config,
};
use crate::script_spec::{
    ScriptEntry, ScriptInitStatus, ScriptMeta, ScriptRole, ScriptValidationResult,
    default_script_template, format_script_vars_text, parse_script_vars_text, sanitize_script_id,
};

const COPY_FEEDBACK_MS: u64 = 1800;
const DELETE_CONFIRM_MS: u64 = 3500;
static DELETE_CONFIRM_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum ScriptSelection {
    #[default]
    None,
    NewDraft,
    Existing(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionMode {
    KeepDirtySame,
    ForceReload,
}

#[derive(Clone, Copy)]
pub(crate) struct ScriptsUiState {
    pub(crate) loaded: Signal<bool>,
    pub(crate) init_status: Signal<ScriptInitStatus>,
    pub(crate) scripts: Signal<Vec<ScriptEntry>>,
    pub(crate) default_template: Signal<String>,
    pub(crate) selected: Signal<ScriptSelection>,
    pub(crate) editing_original_id: Signal<Option<String>>,
    pub(crate) draft_id: Signal<String>,
    pub(crate) draft_file_name: Signal<String>,
    pub(crate) draft_enabled: Signal<bool>,
    pub(crate) draft_vars_text: Signal<String>,
    pub(crate) draft_source: Signal<String>,
    pub(crate) clean_snapshot: Signal<(String, String, String)>,
    pub(crate) inferred_meta: Signal<ScriptMeta>,
    pub(crate) inferred_roles: Signal<Vec<ScriptRole>>,
    pub(crate) vars_open: Signal<bool>,
    pub(crate) editor_reset_rev: Signal<u64>,
    pub(crate) validation_status: Signal<Option<(bool, String)>>,
    pub(crate) action_error: Signal<Option<String>>,
    pub(crate) delete_confirm: Signal<Option<(String, u64)>>,
    pub(crate) copy_path_done: Signal<bool>,
    pub(crate) busy: Signal<bool>,
    pub(crate) web_pane_editor: Signal<bool>,
    pub(crate) langs: Option<Signal<Option<Lang>>>,
}

pub(crate) fn init_scripts_ui_state() -> ScriptsUiState {
    let starter = default_script_template("custom-script");
    ScriptsUiState {
        loaded: signal(false),
        init_status: signal(ScriptInitStatus::default()),
        scripts: signal(Vec::new()),
        default_template: signal(starter.clone()),
        selected: signal(ScriptSelection::None),
        editing_original_id: signal(None),
        draft_id: signal(String::new()),
        draft_file_name: signal(String::new()),
        draft_enabled: signal(true),
        draft_vars_text: signal(String::new()),
        draft_source: signal(starter),
        clean_snapshot: signal((String::new(), String::new(), String::new())),
        inferred_meta: signal(ScriptMeta::default()),
        inferred_roles: signal(Vec::new()),
        vars_open: signal(false),
        editor_reset_rev: signal(0),
        validation_status: signal(None),
        action_error: signal(None),
        delete_confirm: signal(None),
        copy_path_done: signal(false),
        busy: signal(false),
        web_pane_editor: signal(false),
        langs: use_context::<Signal<Option<Lang>>>(),
    }
}

fn state_lang(state: ScriptsUiState) -> Lang {
    state
        .langs
        .map(ui_lang)
        .unwrap_or_else(|| lang_from_tag(locale().as_str()))
}

pub(crate) fn script_role_label(role: ScriptRole) -> (&'static str, &'static str) {
    match role {
        ScriptRole::Interceptor => ("改包器", "Interceptor"),
        ScriptRole::Inspector => ("解析器", "Inspector"),
        ScriptRole::Action => ("动作", "Action"),
    }
}

/// Untracked dirty check for event handlers (`transition_script_selection`).
pub(crate) fn is_draft_dirty(state: ScriptsUiState) -> bool {
    if matches!(state.selected.get_untracked(), ScriptSelection::None) {
        return false;
    }
    let (clean_id, clean_vars, clean_src) = state.clean_snapshot.get_untracked();
    state.draft_id.get_untracked() != clean_id
        || state.draft_vars_text.get_untracked() != clean_vars
        || state.draft_source.get_untracked() != clean_src
}

/// Reactive dirty check that subscribes to `selected`, `clean_snapshot`, `draft_id`,
/// `draft_vars_text`, and `draft_source` for UI closures.
pub(crate) fn is_draft_dirty_tracked(state: ScriptsUiState) -> bool {
    if state
        .selected
        .with(|sel| matches!(sel, ScriptSelection::None))
    {
        return false;
    }
    state
        .clean_snapshot
        .with(|(clean_id, clean_vars, clean_src)| {
            let id_dirty = state.draft_id.with(|id| id != clean_id);
            let vars_dirty = state.draft_vars_text.with(|vars| vars != clean_vars);
            let src_dirty = state.draft_source.with(|src| src != clean_src);
            id_dirty || vars_dirty || src_dirty
        })
}

fn next_new_script_id(scripts: &[ScriptEntry]) -> String {
    let base = "custom-script";
    if !scripts.iter().any(|s| s.id.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    for n in 2..100 {
        let candidate = format!("{base}-{n}");
        if !scripts
            .iter()
            .any(|s| s.id.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    format!("{base}-new")
}

fn build_starter_source(state: ScriptsUiState, id: &str) -> String {
    let tmpl = state.default_template.get_untracked();
    if tmpl.trim().is_empty() || id != "custom-script" {
        default_script_template(id)
    } else {
        tmpl
    }
}

fn find_entry_by_id<'a>(scripts: &'a [ScriptEntry], id: &str) -> Option<&'a ScriptEntry> {
    scripts.iter().find(|item| item.id.eq_ignore_ascii_case(id))
}

fn populate_draft_from_entry(state: ScriptsUiState, entry: &ScriptEntry) {
    let vars_text = format_script_vars_text(&entry.vars);
    let source = if entry.has_file {
        entry.source.clone()
    } else {
        build_starter_source(state, &entry.id)
    };
    state
        .selected
        .set(ScriptSelection::Existing(entry.id.clone()));
    state.editing_original_id.set(Some(entry.id.clone()));
    state.draft_id.set(entry.id.clone());
    state.draft_file_name.set(entry.file_name.clone());
    state.draft_enabled.set(entry.enabled);
    state.draft_vars_text.set(vars_text.clone());
    state.draft_source.set(source.clone());
    state
        .clean_snapshot
        .set((entry.id.clone(), vars_text, source));
    state.inferred_meta.set(entry.meta.clone());
    state.inferred_roles.set(entry.roles.clone());
}

fn populate_new_draft(state: ScriptsUiState) {
    let new_id = state
        .scripts
        .with_untracked(|list| next_new_script_id(list));
    let source = build_starter_source(state, &new_id);
    state.selected.set(ScriptSelection::NewDraft);
    state.editing_original_id.set(None);
    state.draft_id.set(new_id.clone());
    state.draft_file_name.set(format!("{new_id}.tsx"));
    state.draft_enabled.set(true);
    state.draft_vars_text.set(String::new());
    state.draft_source.set(source.clone());
    state.clean_snapshot.set((new_id, String::new(), source));
    state.inferred_meta.set(ScriptMeta::default());
    state.inferred_roles.set(Vec::new());
}

fn clear_selection_draft(state: ScriptsUiState) {
    state.selected.set(ScriptSelection::None);
    state.editing_original_id.set(None);
    state.draft_id.set(String::new());
    state.draft_file_name.set(String::new());
    state.draft_enabled.set(true);
    state.draft_vars_text.set(String::new());
    state.draft_source.set(String::new());
    state
        .clean_snapshot
        .set((String::new(), String::new(), String::new()));
    state.inferred_meta.set(ScriptMeta::default());
    state.inferred_roles.set(Vec::new());
}

fn selections_match(a: &ScriptSelection, b: &ScriptSelection) -> bool {
    match (a, b) {
        (ScriptSelection::None, ScriptSelection::None) => true,
        (ScriptSelection::NewDraft, ScriptSelection::NewDraft) => true,
        (ScriptSelection::Existing(x), ScriptSelection::Existing(y)) => x.eq_ignore_ascii_case(y),
        _ => false,
    }
}

/// Single state-transition helper for `Scripts` selection changes (`A -> B`, `A -> A'`, `None`).
///
/// - Across `A -> B` (or `ForceReload`): resets draft fields, errors, validation banner, armed delete
///   confirm, `vars_open` (collapsed by default), and bumps `editor_reset_rev` while retaining dir/catalog.
/// - Across `A -> A'` (`KeepDirtySame`): preserves unsaved draft, `vars_open`, and editor scroll while
///   refreshing catalog badges (`enabled`, inferred `meta`/`roles`).
pub(crate) fn transition_script_selection(
    state: ScriptsUiState,
    next: ScriptSelection,
    mode: SelectionMode,
) {
    let cur = state.selected.get_untracked();
    let same = selections_match(&cur, &next);
    let dirty = is_draft_dirty(state);
    let scripts = state.scripts.get_untracked();

    if same && mode == SelectionMode::KeepDirtySame {
        if let ScriptSelection::Existing(ref id) = next
            && let Some(entry) = find_entry_by_id(&scripts, id)
        {
            state.draft_enabled.set(entry.enabled);
            state.inferred_meta.set(entry.meta.clone());
            state.inferred_roles.set(entry.roles.clone());
            if !dirty {
                populate_draft_from_entry(state, entry);
            }
        }
        return;
    }

    state.action_error.set(None);
    state.validation_status.set(None);
    state.delete_confirm.set(None);
    state.vars_open.set(false);
    state.editor_reset_rev.update(|v| *v = v.wrapping_add(1));
    state
        .web_pane_editor
        .set(!matches!(next, ScriptSelection::None));

    match next {
        ScriptSelection::None => clear_selection_draft(state),
        ScriptSelection::NewDraft => populate_new_draft(state),
        ScriptSelection::Existing(ref id) => {
            if let Some(entry) = find_entry_by_id(&scripts, id) {
                populate_draft_from_entry(state, entry);
            } else {
                clear_selection_draft(state);
                state.web_pane_editor.set(false);
            }
        }
    }
}

fn apply_scripts_catalog(
    state: ScriptsUiState,
    init_status: ScriptInitStatus,
    entries: Vec<ScriptEntry>,
) {
    state.init_status.set(init_status);
    state.scripts.set(entries.clone());
    state.loaded.set(true);

    let cur = state.selected.get_untracked();
    match cur {
        ScriptSelection::None => {
            if let Some(first) = entries.first() {
                transition_script_selection(
                    state,
                    ScriptSelection::Existing(first.id.clone()),
                    SelectionMode::KeepDirtySame,
                );
            }
        }
        ScriptSelection::NewDraft => {}
        ScriptSelection::Existing(ref id) => {
            if find_entry_by_id(&entries, id).is_some() {
                transition_script_selection(
                    state,
                    ScriptSelection::Existing(id.clone()),
                    SelectionMode::KeepDirtySame,
                );
            } else if let Some(first) = entries.first() {
                transition_script_selection(
                    state,
                    ScriptSelection::Existing(first.id.clone()),
                    SelectionMode::ForceReload,
                );
            } else {
                transition_script_selection(
                    state,
                    ScriptSelection::None,
                    SelectionMode::ForceReload,
                );
            }
        }
    }
}

pub(crate) fn open_scripts_window(
    profiles: ProfileSignals,
    state: Option<ScriptsUiState>,
    controls: &Controls,
) {
    profiles.scripts_open.set(true);
    if let Some(st) = state {
        refresh_scripts_state(st, controls);
    }
}

pub(crate) fn close_scripts_window(state: ScriptsUiState, profiles: ProfileSignals) {
    state.delete_confirm.set(None);
    state.action_error.set(None);
    profiles.scripts_open.set(false);
}

pub(crate) fn trigger_copy_scripts_dir(state: ScriptsUiState) {
    let path = state.init_status.with_untracked(|s| s.dir_path.clone());
    if path.is_empty() {
        return;
    }
    set_clipboard(path);
    state.copy_path_done.set(true);
    set_timeout(Duration::from_millis(COPY_FEEDBACK_MS), move || {
        state.copy_path_done.set(false);
    });
}

pub(crate) fn ensure_scripts_loaded(state: ScriptsUiState, controls: &Controls) {
    if !state.loaded.get_untracked() {
        refresh_scripts_state(state, controls);
    }
}

pub(crate) fn refresh_scripts_state(state: ScriptsUiState, controls: &Controls) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        let configured = controls.hub.scripts();
        let status = crate::script_store::inspect_script_init_status(&dir);
        let entries = crate::script_store::list_script_entries(&dir, &configured);
        apply_scripts_catalog(state, status, entries);
    }
    #[cfg(target_arch = "wasm32")]
    {
        if state.busy.get_untracked() {
            return;
        }
        state.busy.set(true);
        let hub = Arc::clone(&controls.hub);
        spawn_detached(async move {
            match scripts_web::fetch_scripts().await {
                Ok(payload) => {
                    if !payload.default_template.is_empty() {
                        state.default_template.set(payload.default_template);
                    }
                    scripts_web::sync_web_hub_scripts(&hub, &payload.scripts);
                    apply_scripts_catalog(state, payload.init_status, payload.scripts);
                    state.action_error.set(None);
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn initialize_scripts_dir_action(state: ScriptsUiState, controls: Arc<Controls>) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        match crate::script_store::ensure_script_types(&dir) {
            Ok(dts) => {
                let scripts_path = dts
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| dts.display().to_string());
                set_clipboard(scripts_path.clone());
                refresh_scripts_state(state, &controls);
                set_status(
                    &controls,
                    StatusMsg::ScriptsInitialized { path: scripts_path },
                );
            }
            Err(err) => {
                let msg = err.to_string();
                state.action_error.set(Some(msg.clone()));
                set_status(&controls, StatusMsg::ScriptActionFailed(msg));
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match scripts_web::init_scripts_dir().await {
                Ok(status) => {
                    let path = status.dir_path.clone();
                    state.init_status.set(status);
                    set_status(&controls, StatusMsg::ScriptsInitialized { path });
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn format_validation_summary(
    res: &ScriptValidationResult,
    lang: Lang,
) -> (bool, String) {
    if !res.ok {
        return (
            false,
            res.error
                .clone()
                .unwrap_or_else(|| t(lang, "脚本校验失败", "Validation failed").to_string()),
        );
    }
    let roles_str = res
        .roles
        .iter()
        .map(|r| {
            let (zh, en) = script_role_label(*r);
            t(lang, zh, en)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let base = if res.roles.is_empty() {
        t(
            lang,
            "✓ 编译通过（尚未检测到导出函数：onRequest / onResponse / inspect / onAction）",
            "✓ Compiled (no exported functions yet: onRequest / onResponse / inspect / onAction)",
        )
        .to_string()
    } else {
        match lang {
            Lang::Zh => format!("✓ 编译通过 · 角色：{roles_str}"),
            Lang::En => format!("✓ Compiled · Roles: {roles_str}"),
        }
    };
    if res.warnings.is_empty() {
        (true, base)
    } else {
        (true, format!("{base} · {}", res.warnings.join("; ")))
    }
}

pub(crate) fn validate_draft_script(state: ScriptsUiState) {
    state.action_error.set(None);
    let source = state.draft_source.get_untracked();
    let lang = state_lang(state);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let res = crate::script_store::validate_script_source(&source);
        if res.ok {
            state.inferred_meta.set(res.meta.clone());
            state.inferred_roles.set(res.roles.clone());
        }
        state
            .validation_status
            .set(Some(format_validation_summary(&res, lang)));
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        spawn_detached(async move {
            match scripts_web::validate_script(&source).await {
                Ok(res) => {
                    if res.ok {
                        state.inferred_meta.set(res.meta.clone());
                        state.inferred_roles.set(res.roles.clone());
                    }
                    state
                        .validation_status
                        .set(Some(format_validation_summary(&res, lang)));
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

struct ParsedSavePayload {
    id: String,
    prev_id: Option<String>,
    file_name: String,
    enabled: bool,
    vars: BTreeMap<String, String>,
    source: String,
}

fn parse_draft_payload(state: ScriptsUiState, lang: Lang) -> Result<ParsedSavePayload, String> {
    let raw_id = state.draft_id.get_untracked();
    let id = sanitize_script_id(&raw_id)?;
    let source = state.draft_source.get_untracked();
    if source.trim().is_empty() {
        return Err(t(lang, "脚本源码不能为空", "Script source cannot be empty").to_string());
    }
    let vars_raw = state.draft_vars_text.get_untracked();
    let vars = parse_script_vars_text(&vars_raw)?;
    let prev_id = state.editing_original_id.get_untracked();
    let existing_file = state.draft_file_name.get_untracked();
    let ext = if existing_file.ends_with(".ts") && !existing_file.ends_with(".tsx") {
        "ts"
    } else {
        "tsx"
    };
    let file_name = format!("{id}.{ext}");
    Ok(ParsedSavePayload {
        id,
        prev_id,
        file_name,
        enabled: state.draft_enabled.get_untracked(),
        vars,
        source,
    })
}

pub(crate) fn save_draft_script(state: ScriptsUiState, controls: Arc<Controls>) {
    let lang = state_lang(state);
    state.action_error.set(None);
    state.delete_confirm.set(None);
    let payload = match parse_draft_payload(state, lang) {
        Ok(p) => p,
        Err(err) => {
            state.action_error.set(Some(err));
            return;
        }
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        let validation = crate::script_store::validate_script_source(&payload.source);
        state
            .validation_status
            .set(Some(format_validation_summary(&validation, lang)));
        if !validation.ok {
            state.action_error.set(validation.error);
            return;
        }
        let dir = controls.hub.ca.dir().to_path_buf();
        let prev_file = payload.prev_id.as_deref().and_then(|old| {
            let cur = state.scripts.get_untracked();
            find_entry_by_id(&cur, old).map(|e| e.file_name.clone())
        });
        if let Err(err) =
            crate::script_store::save_script_file(&dir, &payload.file_name, &payload.source)
        {
            state.action_error.set(Some(err));
            return;
        }
        let next = upsert_script_config(
            &controls.hub.scripts(),
            ScriptConfig {
                id: payload.id.clone(),
                enabled: payload.enabled,
                vars: payload.vars,
            },
            payload.prev_id.as_deref(),
        );
        if let Some(old_file) = prev_file
            && !old_file.eq_ignore_ascii_case(&payload.file_name)
        {
            let _ = crate::script_store::delete_script_file(&dir, &old_file);
        }
        let clean = sanitize_scripts(next);
        controls.hub.set_scripts(&clean);
        let save_cfg = clean.clone();
        if let Err(err) = save_config(move |cfg| cfg.scripts = save_cfg) {
            set_status(
                &controls,
                StatusMsg::PrefUnsaved {
                    name: PrefName::Rules,
                    err: err.to_string(),
                },
            );
        }
        state.inferred_meta.set(validation.meta);
        state.inferred_roles.set(validation.roles);
        state.clean_snapshot.set((
            payload.id.clone(),
            state.draft_vars_text.get_untracked(),
            payload.source,
        ));
        state
            .selected
            .set(ScriptSelection::Existing(payload.id.clone()));
        state.editing_original_id.set(Some(payload.id));
        refresh_scripts_state(state, &controls);
    }

    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        let hub = Arc::clone(&controls.hub);
        spawn_detached(async move {
            let res = scripts_web::save_script(scripts_web::SaveScriptWebReq {
                id: &payload.id,
                prev_id: payload.prev_id.as_deref(),
                file_name: &payload.file_name,
                enabled: payload.enabled,
                vars: &payload.vars,
                source: &payload.source,
            })
            .await;
            match res {
                Ok(saved) => {
                    if let Some(v) = saved.validation.as_ref() {
                        state
                            .validation_status
                            .set(Some(format_validation_summary(v, lang)));
                    }
                    scripts_web::sync_web_hub_scripts(&hub, &saved.scripts);
                    state.clean_snapshot.set((
                        payload.id.clone(),
                        state.draft_vars_text.get_untracked(),
                        payload.source,
                    ));
                    state
                        .selected
                        .set(ScriptSelection::Existing(payload.id.clone()));
                    state.editing_original_id.set(Some(payload.id));
                    apply_scripts_catalog(state, saved.init_status, saved.scripts);
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn toggle_script_enabled_action(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    id: String,
    enabled: bool,
) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let next = set_script_enabled(&controls.hub.scripts(), &id, enabled);
        controls.hub.set_scripts(&next);
        let save_cfg = next.clone();
        if let Err(err) = save_config(move |cfg| cfg.scripts = save_cfg) {
            set_status(
                &controls,
                StatusMsg::PrefUnsaved {
                    name: PrefName::Rules,
                    err: err.to_string(),
                },
            );
        }
        refresh_scripts_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        let hub = Arc::clone(&controls.hub);
        spawn_detached(async move {
            match scripts_web::toggle_script(&id, enabled).await {
                Ok((status, entries)) => {
                    scripts_web::sync_web_hub_scripts(&hub, &entries);
                    apply_scripts_catalog(state, status, entries);
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn trigger_delete_script(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    id: String,
    file_name: String,
) {
    let armed = state
        .delete_confirm
        .with_untracked(|cur| cur.as_ref().is_some_and(|(cur_id, _)| cur_id == &id));
    if !armed {
        let token = DELETE_CONFIRM_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.delete_confirm.set(Some((id.clone(), token)));
        set_timeout(Duration::from_millis(DELETE_CONFIRM_MS), move || {
            state.delete_confirm.update(|cur| {
                if cur
                    .as_ref()
                    .is_some_and(|(cid, t)| cid == &id && *t == token)
                {
                    *cur = None;
                }
            });
        });
        return;
    }

    state.delete_confirm.set(None);
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        if !file_name.trim().is_empty()
            && let Err(err) = crate::script_store::delete_script_file(&dir, &file_name)
        {
            state.action_error.set(Some(err));
            return;
        }
        let next = remove_script_config(&controls.hub.scripts(), &id);
        controls.hub.set_scripts(&next);
        let save_cfg = next.clone();
        if let Err(err) = save_config(move |cfg| cfg.scripts = save_cfg) {
            set_status(
                &controls,
                StatusMsg::PrefUnsaved {
                    name: PrefName::Rules,
                    err: err.to_string(),
                },
            );
        }
        if matches!(state.editing_original_id.get_untracked().as_deref(), Some(cur) if cur == id) {
            transition_script_selection(state, ScriptSelection::None, SelectionMode::ForceReload);
        }
        refresh_scripts_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        let hub = Arc::clone(&controls.hub);
        spawn_detached(async move {
            match scripts_web::delete_script(&id, &file_name).await {
                Ok((status, entries)) => {
                    scripts_web::sync_web_hub_scripts(&hub, &entries);
                    if matches!(state.editing_original_id.get_untracked().as_deref(), Some(cur) if cur == id)
                    {
                        transition_script_selection(
                            state,
                            ScriptSelection::None,
                            SelectionMode::ForceReload,
                        );
                    }
                    apply_scripts_catalog(state, status, entries);
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

pub(crate) fn reset_script_circuit_action(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    file_name: String,
) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir().to_path_buf();
        if let Err(err) = crate::script_store::reset_script_circuit_for_file(&dir, &file_name) {
            state.action_error.set(Some(err));
            return;
        }
        crate::script_store::clear_script_metadata_cache();
        controls.hub.bump_preview_rev();
        refresh_scripts_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.busy.set(true);
        let hub = Arc::clone(&controls.hub);
        spawn_detached(async move {
            match scripts_web::reset_circuit(&file_name).await {
                Ok((status, entries)) => {
                    scripts_web::sync_web_hub_scripts(&hub, &entries);
                    apply_scripts_catalog(state, status, entries);
                }
                Err(err) => state.action_error.set(Some(err)),
            }
            state.busy.set(false);
        });
    }
}

/// Executes an `Action` script's `onAction(ctx)` export asynchronously and queues `pending_action_run`.
pub(crate) fn launch_run_script(
    controls: Arc<Controls>,
    script_id: String,
    filter: String,
    selected_id: Option<u64>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::spawn(move || {
            let dir = controls.hub.ca.dir().to_path_buf();
            let configured = controls.hub.scripts();
            let host = controls.hub.hook_session_host();
            let res = crate::script_runtime::eval_action_script_blocking(
                &dir,
                &configured,
                host,
                &script_id,
                &filter,
                selected_id,
            );
            finish_action_run_result(&controls, res.map(ActionRunModalData::from));
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        spawn_detached(async move {
            let res = scripts_web::run_script(&script_id, &filter, selected_id).await;
            finish_action_run_result(&controls, res);
        });
    }
}

fn finish_action_run_result(controls: &Controls, res: Result<ActionRunModalData, String>) {
    match res {
        Ok(modal) => {
            let id = modal.script_id.clone();
            let summary = modal.summary.clone();
            if let Ok(mut pending) = controls.pending_action_run.lock() {
                *pending = Some(modal);
            }
            set_status(controls, StatusMsg::ScriptActionCompleted { id, summary });
        }
        Err(err) => {
            set_status(controls, StatusMsg::ScriptActionFailed(err));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_scripts_folder(dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(&dir).spawn();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    });
}
