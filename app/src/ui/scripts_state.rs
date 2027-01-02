//! Reactive state, single selection transition, and native/wasm32 actions for `Scripts`.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use crate::script_spec::default_script_template;
#[cfg(not(target_arch = "wasm32"))]
use crate::script_spec::{
    ScriptConfig, remove_script_config, sanitize_scripts, set_script_enabled, upsert_script_config,
};
use crate::script_spec::{
    ScriptEntry, ScriptInitStatus, ScriptMeta, ScriptRole, ScriptValidationResult,
    format_script_vars_text, parse_script_vars_text, sanitize_script_id,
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
    #[cfg(not(target_arch = "wasm32"))]
    let starter = default_script_template("custom-script");
    #[cfg(target_arch = "wasm32")]
    let starter = String::new();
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

pub(super) fn role_badge_tone(role: ScriptRole) -> BadgeTone {
    match role {
        ScriptRole::Interceptor => BadgeTone::Accent,
        ScriptRole::Inspector => BadgeTone::Ok,
        ScriptRole::Action => BadgeTone::Warn,
    }
}

pub(super) fn script_ts_ext(file_name: &str) -> &'static str {
    if file_name.ends_with(".ts") && !file_name.ends_with(".tsx") {
        "ts"
    } else {
        "tsx"
    }
}

pub(super) fn is_selected_existing(state: ScriptsUiState, id: &str) -> bool {
    state
        .selected
        .with(|sel| matches!(sel, ScriptSelection::Existing(cur) if cur.eq_ignore_ascii_case(id)))
}

pub(super) fn is_script_enabled(state: ScriptsUiState, id: &str) -> bool {
    state
        .scripts
        .with(|list| find_entry_by_id(list, id).is_some_and(|item| item.enabled))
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
            state.draft_id.with(|id| id != clean_id)
                || state.draft_vars_text.with(|vars| vars != clean_vars)
                || state.draft_source.with(|src| src != clean_src)
        })
}

fn next_new_script_id(scripts: &[ScriptEntry]) -> String {
    let base = "custom-script";
    if !scripts.iter().any(|s| s.id.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    (2..100)
        .map(|n| format!("{base}-{n}"))
        .find(|cand| !scripts.iter().any(|s| s.id.eq_ignore_ascii_case(cand)))
        .unwrap_or_else(|| format!("{base}-new"))
}

fn build_starter_source(state: ScriptsUiState, id: &str) -> String {
    let tmpl = state.default_template.get_untracked();
    #[cfg(not(target_arch = "wasm32"))]
    if tmpl.trim().is_empty() || id != "custom-script" {
        return default_script_template(id);
    }
    #[cfg(target_arch = "wasm32")]
    if id != "custom-script" && !tmpl.trim().is_empty() {
        return tmpl.replace("custom-script", id);
    }
    tmpl
}

fn find_entry_by_id<'a>(scripts: &'a [ScriptEntry], id: &str) -> Option<&'a ScriptEntry> {
    scripts.iter().find(|item| item.id.eq_ignore_ascii_case(id))
}

fn populate_draft(state: ScriptsUiState, target: ScriptSelection, entry: Option<&ScriptEntry>) {
    let (mut orig_id, mut id, mut file_name, mut vars_text, mut source) = (
        None,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    let (mut enabled, mut meta, mut roles) = (true, ScriptMeta::default(), Vec::new());
    let selected = match (target, entry) {
        (ScriptSelection::Existing(_), Some(e)) => {
            orig_id = Some(e.id.clone());
            id = e.id.clone();
            file_name = e.file_name.clone();
            enabled = e.enabled;
            vars_text = format_script_vars_text(&e.vars);
            source = if e.has_file {
                e.source.clone()
            } else {
                build_starter_source(state, &e.id)
            };
            meta = e.meta.clone();
            roles = e.roles.clone();
            ScriptSelection::Existing(e.id.clone())
        }
        (ScriptSelection::NewDraft, _) => {
            id = state
                .scripts
                .with_untracked(|list| next_new_script_id(list));
            file_name = format!("{id}.tsx");
            source = build_starter_source(state, &id);
            ScriptSelection::NewDraft
        }
        _ => ScriptSelection::None,
    };
    state.selected.set(selected);
    state.editing_original_id.set(orig_id);
    state.draft_id.set(id.clone());
    state.draft_file_name.set(file_name);
    state.draft_enabled.set(enabled);
    state.draft_vars_text.set(vars_text.clone());
    state.draft_source.set(source.clone());
    state.clean_snapshot.set((id, vars_text, source));
    state.inferred_meta.set(meta);
    state.inferred_roles.set(roles);
}

fn selections_match(a: &ScriptSelection, b: &ScriptSelection) -> bool {
    match (a, b) {
        (ScriptSelection::None, ScriptSelection::None)
        | (ScriptSelection::NewDraft, ScriptSelection::NewDraft) => true,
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
    let same = selections_match(&state.selected.get_untracked(), &next);
    let scripts = state.scripts.get_untracked();

    if same && mode == SelectionMode::KeepDirtySame {
        if let ScriptSelection::Existing(ref id) = next
            && let Some(entry) = find_entry_by_id(&scripts, id)
        {
            state.draft_enabled.set(entry.enabled);
            state.inferred_meta.set(entry.meta.clone());
            state.inferred_roles.set(entry.roles.clone());
            if !is_draft_dirty(state) {
                populate_draft(state, next, Some(entry));
            }
        }
        return;
    }

    state.action_error.set(None);
    state.validation_status.set(None);
    state.delete_confirm.set(None);
    state.vars_open.set(false);
    state.editor_reset_rev.update(|v| *v = v.wrapping_add(1));

    let entry = match &next {
        ScriptSelection::Existing(id) => find_entry_by_id(&scripts, id),
        _ => None,
    };
    let open_editor = matches!(&next, ScriptSelection::NewDraft)
        || (matches!(&next, ScriptSelection::Existing(_)) && entry.is_some());
    state.web_pane_editor.set(open_editor);
    populate_draft(state, next, entry);
}

fn apply_scripts_catalog(
    state: ScriptsUiState,
    init_status: ScriptInitStatus,
    entries: Vec<ScriptEntry>,
) {
    state.init_status.set(init_status);
    state.scripts.set(entries.clone());
    state.loaded.set(true);

    let first = entries
        .first()
        .map(|f| ScriptSelection::Existing(f.id.clone()));
    let (next_sel, mode) = match (state.selected.get_untracked(), first) {
        (ScriptSelection::NewDraft, _) | (ScriptSelection::None, None) => return,
        (ScriptSelection::None, Some(sel)) => (sel, SelectionMode::KeepDirtySame),
        (ScriptSelection::Existing(id), _) if find_entry_by_id(&entries, &id).is_some() => {
            (ScriptSelection::Existing(id), SelectionMode::KeepDirtySame)
        }
        (ScriptSelection::Existing(_), f) => (
            f.unwrap_or(ScriptSelection::None),
            SelectionMode::ForceReload,
        ),
    };
    transition_script_selection(state, next_sel, mode);
}

pub(crate) fn open_scripts_window(
    profiles: ProfileSignals,
    state: Option<ScriptsUiState>,
    controls: &Controls,
) {
    if !require_pro_feature(controls, profiles, license::ProFeature::Scripts) {
        return;
    }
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

#[cfg(not(target_arch = "wasm32"))]
fn persist_native_and_refresh(
    state: ScriptsUiState,
    controls: &Controls,
    scripts: Vec<ScriptConfig>,
) {
    controls.hub.set_scripts(&scripts);
    if let Err(err) = save_config(move |cfg| cfg.scripts = scripts) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::Rules,
                err: err.to_string(),
            },
        );
    }
    refresh_scripts_state(state, controls);
}

#[cfg(target_arch = "wasm32")]
fn spawn_web_busy<T: 'static>(
    state: ScriptsUiState,
    fut: impl Future<Output = Result<T, String>> + 'static,
    on_ok: impl FnOnce(T) + 'static,
) {
    state.busy.set(true);
    spawn_detached(async move {
        match fut.await {
            Ok(val) => on_ok(val),
            Err(err) => state.action_error.set(Some(err)),
        }
        state.busy.set(false);
    });
}

#[cfg(target_arch = "wasm32")]
fn spawn_web_catalog_op(
    state: ScriptsUiState,
    controls: &Controls,
    fut: impl Future<Output = Result<(ScriptInitStatus, Vec<ScriptEntry>), String>> + 'static,
    after_sync: impl FnOnce() + 'static,
) {
    let hub = Arc::clone(&controls.hub);
    spawn_web_busy(state, fut, move |(status, entries)| {
        scripts_web::sync_web_hub_scripts(&hub, &entries);
        after_sync();
        apply_scripts_catalog(state, status, entries);
    });
}

pub(crate) fn refresh_scripts_state(state: ScriptsUiState, controls: &Controls) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = controls.hub.ca.dir();
        let configured = controls.hub.scripts();
        crate::script_store::invalidate_script_registry_for_dir(dir);
        let status = crate::script_store::inspect_script_init_status(dir);
        let entries = crate::script_store::list_script_entries(dir, &configured);
        apply_scripts_catalog(state, status, entries);
    }
    #[cfg(target_arch = "wasm32")]
    {
        if state.busy.get_untracked() {
            return;
        }
        let hub = Arc::clone(&controls.hub);
        spawn_web_busy(state, scripts_web::fetch_scripts(), move |payload| {
            if !payload.default_template.is_empty() {
                state.default_template.set(payload.default_template);
            }
            scripts_web::sync_web_hub_scripts(&hub, &payload.scripts);
            apply_scripts_catalog(state, payload.init_status, payload.scripts);
            state.action_error.set(None);
        });
    }
}

pub(crate) fn initialize_scripts_dir_action(state: ScriptsUiState, controls: Arc<Controls>) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    match crate::script_store::ensure_script_types(controls.hub.ca.dir()) {
        Ok(dts) => {
            let path = dts
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| dts.display().to_string());
            set_clipboard(path.clone());
            refresh_scripts_state(state, &controls);
            set_status(&controls, StatusMsg::ScriptsInitialized { path });
        }
        Err(err) => {
            let msg = err.to_string();
            state.action_error.set(Some(msg.clone()));
            set_status(&controls, StatusMsg::ScriptActionFailed(msg));
        }
    }
    #[cfg(target_arch = "wasm32")]
    spawn_web_busy(state, scripts_web::init_scripts_dir(), move |status| {
        let path = status.dir_path.clone();
        state.init_status.set(status);
        set_status(&controls, StatusMsg::ScriptsInitialized { path });
    });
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
    } else if lang == Lang::Zh {
        format!("✓ 编译通过 · 角色：{roles_str}")
    } else {
        format!("✓ Compiled · Roles: {roles_str}")
    };
    if res.warnings.is_empty() {
        (true, base)
    } else {
        (true, format!("{base} · {}", res.warnings.join("; ")))
    }
}

fn apply_validation_result(state: ScriptsUiState, res: &ScriptValidationResult, lang: Lang) {
    if res.ok {
        state.inferred_meta.set(res.meta.clone());
        state.inferred_roles.set(res.roles.clone());
    }
    state
        .validation_status
        .set(Some(format_validation_summary(res, lang)));
}

pub(crate) fn validate_draft_script(state: ScriptsUiState) {
    state.action_error.set(None);
    let source = state.draft_source.get_untracked();
    let lang = state_lang(state);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let res = crate::script_store::validate_script_source(&source);
        apply_validation_result(state, &res, lang);
    }
    #[cfg(target_arch = "wasm32")]
    spawn_web_busy(
        state,
        async move { scripts_web::validate_script(&source).await },
        move |res| {
            apply_validation_result(state, &res, lang);
        },
    );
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
    let id = sanitize_script_id(&state.draft_id.get_untracked())?;
    let source = state.draft_source.get_untracked();
    if source.trim().is_empty() {
        return Err(t(lang, "脚本源码不能为空", "Script source cannot be empty").to_string());
    }
    let vars = parse_script_vars_text(&state.draft_vars_text.get_untracked())?;
    let ext = script_ts_ext(&state.draft_file_name.get_untracked());
    Ok(ParsedSavePayload {
        file_name: format!("{id}.{ext}"),
        id,
        prev_id: state.editing_original_id.get_untracked(),
        enabled: state.draft_enabled.get_untracked(),
        vars,
        source,
    })
}

fn commit_saved_draft(state: ScriptsUiState, id: String, source: String) {
    state
        .clean_snapshot
        .set((id.clone(), state.draft_vars_text.get_untracked(), source));
    state.selected.set(ScriptSelection::Existing(id.clone()));
    state.editing_original_id.set(Some(id));
}

#[cfg(not(target_arch = "wasm32"))]
fn save_draft_native(
    state: ScriptsUiState,
    controls: &Controls,
    payload: ParsedSavePayload,
    lang: Lang,
) {
    let validation = crate::script_store::validate_script_source(&payload.source);
    state
        .validation_status
        .set(Some(format_validation_summary(&validation, lang)));
    if !validation.ok {
        state.action_error.set(validation.error);
        return;
    }
    let dir = controls.hub.ca.dir();
    let prev_file = payload.prev_id.as_deref().and_then(|old| {
        state
            .scripts
            .with_untracked(|cur| find_entry_by_id(cur, old).map(|e| e.file_name.clone()))
    });
    if let Err(err) =
        crate::script_store::save_script_file(dir, &payload.file_name, &payload.source)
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
        let _ = crate::script_store::delete_script_file(dir, &old_file);
    }
    state.inferred_meta.set(validation.meta);
    state.inferred_roles.set(validation.roles);
    commit_saved_draft(state, payload.id, payload.source);
    persist_native_and_refresh(state, controls, sanitize_scripts(next));
}

#[cfg(target_arch = "wasm32")]
fn save_draft_web(
    state: ScriptsUiState,
    controls: &Controls,
    payload: ParsedSavePayload,
    lang: Lang,
) {
    let hub = Arc::clone(&controls.hub);
    spawn_web_busy(
        state,
        async move {
            scripts_web::save_script(scripts_web::SaveScriptWebReq {
                id: &payload.id,
                prev_id: payload.prev_id.as_deref(),
                file_name: &payload.file_name,
                enabled: payload.enabled,
                vars: &payload.vars,
                source: &payload.source,
            })
            .await
            .map(|saved| (saved, payload.id, payload.source))
        },
        move |(saved, id, source)| {
            if let Some(v) = saved.validation.as_ref() {
                state
                    .validation_status
                    .set(Some(format_validation_summary(v, lang)));
            }
            scripts_web::sync_web_hub_scripts(&hub, &saved.scripts);
            commit_saved_draft(state, id, source);
            apply_scripts_catalog(state, saved.init_status, saved.scripts);
        },
    );
}

pub(crate) fn save_draft_script(state: ScriptsUiState, controls: Arc<Controls>) {
    let lang = state_lang(state);
    state.action_error.set(None);
    state.delete_confirm.set(None);
    let payload = match parse_draft_payload(state, lang) {
        Ok(p) => p,
        Err(err) => return state.action_error.set(Some(err)),
    };
    #[cfg(not(target_arch = "wasm32"))]
    save_draft_native(state, &controls, payload, lang);
    #[cfg(target_arch = "wasm32")]
    save_draft_web(state, &controls, payload, lang);
}

pub(crate) fn toggle_script_enabled_action(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    id: String,
    enabled: bool,
) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    persist_native_and_refresh(
        state,
        &controls,
        set_script_enabled(&controls.hub.scripts(), &id, enabled),
    );
    #[cfg(target_arch = "wasm32")]
    spawn_web_catalog_op(
        state,
        &controls,
        async move { scripts_web::toggle_script(&id, enabled).await },
        || {},
    );
}

fn arm_delete_confirm(state: ScriptsUiState, id: String) {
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
}

fn finish_delete_selection(state: ScriptsUiState, id: &str) {
    if matches!(state.editing_original_id.get_untracked().as_deref(), Some(cur) if cur == id) {
        transition_script_selection(state, ScriptSelection::None, SelectionMode::ForceReload);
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
        arm_delete_confirm(state, id);
        return;
    }
    state.delete_confirm.set(None);
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !file_name.trim().is_empty()
            && let Err(err) =
                crate::script_store::delete_script_file(controls.hub.ca.dir(), &file_name)
        {
            state.action_error.set(Some(err));
            return;
        }
        let next = remove_script_config(&controls.hub.scripts(), &id);
        finish_delete_selection(state, &id);
        persist_native_and_refresh(state, &controls, next);
    }
    #[cfg(target_arch = "wasm32")]
    spawn_web_catalog_op(
        state,
        &controls,
        {
            let id = id.clone();
            async move { scripts_web::delete_script(&id, &file_name).await }
        },
        move || finish_delete_selection(state, &id),
    );
}

pub(crate) fn reset_script_circuit_action(
    state: ScriptsUiState,
    controls: Arc<Controls>,
    file_name: String,
) {
    state.action_error.set(None);
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Err(err) =
            crate::script_store::reset_script_circuit_for_file(controls.hub.ca.dir(), &file_name)
        {
            state.action_error.set(Some(err));
            return;
        }
        crate::script_store::clear_script_metadata_cache_for_dir(controls.hub.ca.dir());
        controls.hub.bump_preview_rev();
        refresh_scripts_state(state, &controls);
    }
    #[cfg(target_arch = "wasm32")]
    spawn_web_catalog_op(
        state,
        &controls,
        async move { scripts_web::reset_circuit(&file_name).await },
        || {},
    );
}

/// Executes an `Action` script's `onAction(ctx)` export asynchronously and queues `pending_action_run`.
pub(crate) fn launch_run_script(
    controls: Arc<Controls>,
    profiles: Option<ProfileSignals>,
    script_id: String,
    filter: String,
    selected_id: Option<u64>,
) {
    if !require_pro_feature_opt(&controls, profiles, license::ProFeature::Scripts) {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let res = crate::script_runtime::eval_action_script_blocking(
            controls.hub.ca.dir(),
            &controls.hub.scripts(),
            controls.hub.hook_session_host(),
            &script_id,
            &filter,
            selected_id,
        );
        finish_action_run_result(&controls, res.map(ActionRunModalData::from));
    });
    #[cfg(target_arch = "wasm32")]
    spawn_detached(async move {
        let res = scripts_web::run_script(&script_id, &filter, selected_id).await;
        finish_action_run_result(&controls, res);
    });
}

fn finish_action_run_result(controls: &Controls, res: Result<ActionRunModalData, String>) {
    match res {
        Ok(modal) => {
            let (id, summary) = (modal.script_id.clone(), modal.summary.clone());
            if let Ok(mut pending) = controls.pending_action_run.lock() {
                *pending = Some(modal);
            }
            set_status(controls, StatusMsg::ScriptActionCompleted { id, summary });
        }
        Err(err) => set_status(controls, StatusMsg::ScriptActionFailed(err)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_scripts_folder(dir: std::path::PathBuf) {
    open_folder_in_system(dir);
}
