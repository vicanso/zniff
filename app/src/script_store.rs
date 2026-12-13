//! Native filesystem storage, initialization status inspection (`<data_dir>/scripts`
//! + `legacy_hooks_present`), and QuickJS metadata/role validation for ADR-0001 scripts.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use serde::Deserialize;

use crate::layout_tsx::{CompiledScriptProgram, MAX_LAYOUT_SCRIPT_BYTES};
#[cfg(test)]
use crate::proxy::HubDesktopExt;
use crate::script_spec::{
    ScriptConfig, ScriptEntry, ScriptExports, ScriptInitStatus, ScriptMeta, ScriptRole,
    ScriptSummary, ScriptValidationResult, ZNIFF_SCRIPT_DTS, sanitize_script_file,
    sanitize_script_id, transpile_script_tsx,
};
use crate::script_worker::{
    ByteBoundedLru, PACKET_MEM_LIMIT_BYTES, WarmLayoutVm, format_js_err, is_circuit_tripped,
    note_warm_eval, reset_script_circuit, run_vm_task_blocking,
};

const VALIDATION_TIMEOUT_MS: u64 = 200;
const METADATA_CACHE_MAX_BYTES: usize = 512 * 1024;
const METADATA_CACHE_MAX_ENTRIES: usize = 64;
const COMPILED_CACHE_MAX_BYTES: usize = 1024 * 1024;
const COMPILED_CACHE_MAX_ENTRIES: usize = 32;

#[derive(Clone)]
struct CachedScriptMeta {
    meta: ScriptMeta,
    exports: ScriptExports,
    roles: Vec<ScriptRole>,
    error: Option<String>,
}

static SCRIPT_META_CACHE: OnceLock<Mutex<ByteBoundedLru<String, CachedScriptMeta>>> =
    OnceLock::new();
static SCRIPT_COMPILED_CACHE: OnceLock<Mutex<ByteBoundedLru<String, Arc<CompiledScriptProgram>>>> =
    OnceLock::new();

fn metadata_cache() -> &'static Mutex<ByteBoundedLru<String, CachedScriptMeta>> {
    SCRIPT_META_CACHE.get_or_init(|| {
        Mutex::new(ByteBoundedLru::new(
            METADATA_CACHE_MAX_BYTES,
            METADATA_CACHE_MAX_ENTRIES,
        ))
    })
}

fn compiled_cache() -> &'static Mutex<ByteBoundedLru<String, Arc<CompiledScriptProgram>>> {
    SCRIPT_COMPILED_CACHE.get_or_init(|| {
        Mutex::new(ByteBoundedLru::new(
            COMPILED_CACHE_MAX_BYTES,
            COMPILED_CACHE_MAX_ENTRIES,
        ))
    })
}

fn clear_metadata_and_compiled_caches() {
    metadata_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    compiled_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

pub(crate) fn clear_script_metadata_cache() {
    clear_metadata_and_compiled_caches();
    crate::script_inspect::clear_inspect_cache();
}

pub(crate) fn clear_script_metadata_cache_for_dir(data_dir: &Path) {
    clear_metadata_and_compiled_caches();
    crate::script_inspect::clear_inspect_cache_for_dir(data_dir);
}

/// Returns `<data_dir>/scripts`.
pub fn scripts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("scripts")
}

/// Returns legacy `<data_dir>/hooks` (read-only migration check only).
pub fn legacy_hooks_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("hooks")
}

/// Returns true if `<data_dir>/hooks/` exists and is non-empty (ignoring `.DS_Store`).
/// Never modifies or auto-migrates `<data_dir>/hooks/`.
pub fn has_legacy_hooks(data_dir: &Path) -> bool {
    let dir = legacy_hooks_dir(data_dir);
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy() != ".DS_Store")
}

/// Ensures `<data_dir>/scripts/zniff-script.d.ts` exists and stays in sync.
pub fn ensure_script_types(data_dir: &Path) -> std::io::Result<PathBuf> {
    let dir = scripts_dir(data_dir);
    fs::create_dir_all(&dir)?;
    let dts = dir.join("zniff-script.d.ts");
    let current = fs::read_to_string(&dts)
        .map(|text| text == ZNIFF_SCRIPT_DTS)
        .unwrap_or(false);
    if !current {
        fs::write(&dts, ZNIFF_SCRIPT_DTS)?;
    }
    Ok(dts)
}

pub(crate) fn script_circuit_key(script_path: &Path) -> String {
    // Normalize Windows vs forward separators so `scripts_dir().join(...)` matches joined literals.
    let normalized = script_path.to_string_lossy().replace('\\', "/");
    format!("script:{normalized}")
}

fn scan_disk_script_files(dir: &Path) -> Vec<String> {
    let mut files: Vec<String> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "zniff-script.d.ts" || (!name.ends_with(".tsx") && !name.ends_with(".ts")) {
                return None;
            }
            sanitize_script_file(&name).ok()
        })
        .collect();
    files.sort();
    files.dedup();
    files
}

/// Inspects `<data_dir>/scripts`, `zniff-script.d.ts`, and `legacy_hooks_present`.
/// Zero QuickJS VM allocations occur here.
pub fn inspect_script_init_status(data_dir: &Path) -> ScriptInitStatus {
    let dir = scripts_dir(data_dir);
    let dir_exists = dir.is_dir();
    let dts_path = dir.join("zniff-script.d.ts");
    let dts_exists = dts_path.is_file();
    let dts_up_to_date = dts_exists
        && fs::read_to_string(&dts_path)
            .map(|text| text == ZNIFF_SCRIPT_DTS)
            .unwrap_or(false);
    let script_count = if dir_exists {
        scan_disk_script_files(&dir).len()
    } else {
        0
    };
    ScriptInitStatus {
        dir_path: dir.display().to_string(),
        dir_exists,
        dts_exists,
        dts_up_to_date,
        script_count,
        legacy_hooks_present: has_legacy_hooks(data_dir),
    }
}

/// Lists configured `[[scripts]]` merged with discovered `<data_dir>/scripts/*.tsx|*.ts`.
pub fn list_script_summaries(data_dir: &Path, configured: &[ScriptConfig]) -> Vec<ScriptSummary> {
    collect_script_records(data_dir, configured, false)
        .iter()
        .map(ScriptEntry::to_summary)
        .collect()
}

/// Lists merged `[[scripts]]` and disk scripts with extracted metadata, roles, and source code.
pub fn list_script_entries(data_dir: &Path, configured: &[ScriptConfig]) -> Vec<ScriptEntry> {
    collect_script_records(data_dir, configured, true)
}

#[derive(Default)]
struct InspectedDiskScript {
    meta: ScriptMeta,
    exports: ScriptExports,
    roles: Vec<ScriptRole>,
    error: Option<String>,
    source: String,
}

fn collect_script_records(
    data_dir: &Path,
    configured: &[ScriptConfig],
    include_source: bool,
) -> Vec<ScriptEntry> {
    let dir = scripts_dir(data_dir);
    let disk_files = scan_disk_script_files(&dir);
    let mut out = Vec::new();

    for cfg in configured {
        let file_name = resolve_file_for_id(&dir, &cfg.id);
        let path = dir.join(&file_name);
        let has_file = path.is_file();
        let disk = read_and_inspect_disk_script(&path, has_file, include_source);
        out.push(ScriptEntry {
            id: cfg.id.clone(),
            file_name,
            configured: true,
            enabled: cfg.enabled,
            has_file,
            meta: disk.meta,
            roles: disk.roles,
            exports: disk.exports,
            vars: cfg.vars.clone(),
            circuit_tripped: is_circuit_tripped(&script_circuit_key(&path)),
            meta_error: disk.error,
            source: disk.source,
        });
    }

    for file in disk_files {
        let id = file
            .strip_suffix(".tsx")
            .or_else(|| file.strip_suffix(".ts"))
            .unwrap_or(&file)
            .to_string();
        if out.iter().any(|item| item.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        let path = dir.join(&file);
        let disk = read_and_inspect_disk_script(&path, true, include_source);
        out.push(ScriptEntry {
            id,
            file_name: file,
            configured: false,
            enabled: true,
            has_file: true,
            meta: disk.meta,
            roles: disk.roles,
            exports: disk.exports,
            vars: BTreeMap::new(),
            circuit_tripped: is_circuit_tripped(&script_circuit_key(&path)),
            meta_error: disk.error,
            source: disk.source,
        });
    }

    out
}

fn resolve_file_for_id(dir: &Path, id: &str) -> String {
    let tsx = format!("{id}.tsx");
    let ts = format!("{id}.ts");
    if dir.join(&tsx).is_file() || !dir.join(&ts).is_file() {
        tsx
    } else {
        ts
    }
}

fn read_bounded_script_source(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|err| format!("unreadable script: {err}"))?;
    if meta.len() > MAX_LAYOUT_SCRIPT_BYTES as u64 {
        return Err(format!(
            "script exceeds size limit ({MAX_LAYOUT_SCRIPT_BYTES} bytes)"
        ));
    }
    fs::read_to_string(path).map_err(|err| format!("failed to read script: {err}"))
}

fn lookup_cached_meta(cache_key: Option<&str>) -> Option<CachedScriptMeta> {
    let key = cache_key?;
    metadata_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key.to_string())
        .cloned()
}

fn inspect_or_cache_meta(cache_key: Option<String>, source: &str) -> CachedScriptMeta {
    if let Some(hit) = lookup_cached_meta(cache_key.as_deref()) {
        return hit;
    }
    let cached = match inspect_script_metadata(source) {
        Ok((meta, exports, roles)) => CachedScriptMeta {
            meta,
            exports,
            roles,
            error: None,
        },
        Err(err) => CachedScriptMeta {
            meta: ScriptMeta::default(),
            exports: ScriptExports::default(),
            roles: Vec::new(),
            error: Some(err),
        },
    };
    if let Some(key) = cache_key {
        let approx_bytes = key.len() + 128;
        metadata_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, cached.clone(), approx_bytes);
    }
    cached
}

fn read_and_inspect_disk_script(
    path: &Path,
    has_file: bool,
    include_source: bool,
) -> InspectedDiskScript {
    if !has_file {
        return InspectedDiskScript::default();
    }
    let cache_key = disk_cache_key(path);
    if !include_source && let Some(hit) = lookup_cached_meta(cache_key.as_deref()) {
        return InspectedDiskScript {
            meta: hit.meta,
            exports: hit.exports,
            roles: hit.roles,
            error: hit.error,
            source: String::new(),
        };
    }
    let source = match read_bounded_script_source(path) {
        Ok(src) => src,
        Err(err) => {
            return InspectedDiskScript {
                error: Some(err),
                ..Default::default()
            };
        }
    };
    let cached = inspect_or_cache_meta(cache_key, &source);
    InspectedDiskScript {
        meta: cached.meta,
        exports: cached.exports,
        roles: cached.roles,
        error: cached.error,
        source: if include_source {
            source
        } else {
            String::new()
        },
    }
}

fn disk_cache_key(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(format!("{}:{}:{mtime_nanos}", path.display(), meta.len()))
}

/// Resolved script target ready for runtime execution.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedScript {
    pub circuit_key: String,
    pub script_id: String,
    pub script_path: PathBuf,
    pub meta: ScriptMeta,
    pub exports: ScriptExports,
    pub vars: BTreeMap<String, String>,
}

/// Loads and transpiles a `<data_dir>/scripts/*.tsx|*.ts` file, reusing a bounded compile cache.
pub(crate) fn load_and_compile_script_cached(
    path: &Path,
) -> Result<Arc<CompiledScriptProgram>, String> {
    let cache_key = disk_cache_key(path);
    if let Some(key) = cache_key.as_ref()
        && let Some(hit) = compiled_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    {
        return Ok(hit);
    }
    let source = read_bounded_script_source(path)?;
    let arc = Arc::new(transpile_script_tsx(&source)?);
    if let Some(key) = cache_key {
        let approx_bytes = key.len().saturating_add(arc.js.len());
        compiled_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::clone(&arc), approx_bytes);
    }
    Ok(arc)
}

/// Resolves a single `<data_dir>/scripts/*.tsx|*.ts` script by ID or filename (`@id` / `id.tsx`).
pub(crate) fn resolve_script_by_id(
    data_dir: &Path,
    configured: &[ScriptConfig],
    id_or_file: &str,
) -> Result<ResolvedScript, String> {
    let dir = scripts_dir(data_dir);
    let trimmed = id_or_file
        .trim()
        .strip_prefix('@')
        .unwrap_or(id_or_file.trim());
    let clean_id = sanitize_script_id(trimmed)?;
    let matched = configured
        .iter()
        .find(|cfg| cfg.id.eq_ignore_ascii_case(&clean_id));
    let target_id = matched.map_or(clean_id.as_str(), |cfg| cfg.id.as_str());
    let file_name = if trimmed.ends_with(".tsx") || trimmed.ends_with(".ts") {
        sanitize_script_file(trimmed)?
    } else {
        resolve_file_for_id(&dir, target_id)
    };
    let path = dir.join(&file_name);
    if !path.is_file() {
        return Err(format!("script `{target_id}` not found in scripts/"));
    }
    let disk = read_and_inspect_disk_script(&path, true, false);
    if let Some(err) = disk.error {
        return Err(err);
    }
    Ok(ResolvedScript {
        circuit_key: script_circuit_key(&path),
        script_id: target_id.to_string(),
        script_path: path,
        meta: disk.meta,
        exports: disk.exports,
        vars: matched.map(|cfg| cfg.vars.clone()).unwrap_or_default(),
    })
}

/// Returns enabled `<data_dir>/scripts` scripts exporting `role` whose `meta.match` matches `(host, path)`.
/// Performs zero QuickJS VM calls when `scripts/` is missing/empty or entries are disabled.
pub(crate) fn matching_scripts(
    data_dir: &Path,
    configured: &[ScriptConfig],
    role: ScriptRole,
    host: &str,
    path: &str,
) -> Vec<ResolvedScript> {
    let dir = scripts_dir(data_dir);
    let disk_files = scan_disk_script_files(&dir);
    if disk_files.is_empty() {
        return Vec::new();
    }

    let mut seen_ids: Vec<String> = Vec::with_capacity(configured.len());
    let mut out = Vec::new();
    let mut push_if_matches = |id: &str, file_name: &str, vars: BTreeMap<String, String>| {
        let script_path = dir.join(file_name);
        if !script_path.is_file() {
            return;
        }
        let disk = read_and_inspect_disk_script(&script_path, true, false);
        if disk.error.is_none()
            && disk.roles.contains(&role)
            && disk.meta.matches_location(host, path)
        {
            out.push(ResolvedScript {
                circuit_key: script_circuit_key(&script_path),
                script_id: id.to_string(),
                script_path,
                meta: disk.meta,
                exports: disk.exports,
                vars,
            });
        }
    };

    for cfg in configured {
        seen_ids.push(cfg.id.clone());
        if !cfg.enabled {
            continue;
        }
        let file_name = resolve_file_for_id(&dir, &cfg.id);
        push_if_matches(&cfg.id, &file_name, cfg.vars.clone());
    }
    for file in disk_files {
        let id = file
            .strip_suffix(".tsx")
            .or_else(|| file.strip_suffix(".ts"))
            .unwrap_or(&file);
        if seen_ids.iter().any(|seen| seen.eq_ignore_ascii_case(id)) {
            continue;
        }
        push_if_matches(id, &file, BTreeMap::new());
    }
    out
}

/// Fast-path check for whether live proxy traffic needs body buffering for `onRequest` / `onResponse`.
pub(crate) fn has_matching_interceptors(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: &str,
    path: &str,
    is_response: bool,
) -> bool {
    matching_scripts(data_dir, configured, ScriptRole::Interceptor, host, path)
        .into_iter()
        .any(|script| {
            if is_response {
                script.exports.on_response
            } else {
                script.exports.on_request
            }
        })
}

/// Hashes matched script IDs, `vars`, file size/mtime, and circuit state for cache invalidation.
pub(crate) fn scripts_fingerprint(scripts: &[ResolvedScript]) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    scripts.len().hash(&mut hasher);
    for script in scripts {
        script.script_id.hash(&mut hasher);
        script.vars.hash(&mut hasher);
        is_circuit_tripped(&script.circuit_key).hash(&mut hasher);
        if let Ok(meta) = fs::metadata(&script.script_path) {
            meta.len().hash(&mut hasher);
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            mtime_nanos.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Writes `<data_dir>/scripts/<file_name>`, syncing `zniff-script.d.ts` and clearing circuit/cache.
pub fn save_script_file(data_dir: &Path, file_name: &str, source: &str) -> Result<String, String> {
    if source.len() > MAX_LAYOUT_SCRIPT_BYTES {
        return Err(format!(
            "script exceeds size limit ({MAX_LAYOUT_SCRIPT_BYTES} bytes)"
        ));
    }
    let clean_file = sanitize_script_file(file_name)?;
    ensure_script_types(data_dir)
        .map_err(|err| format!("failed to prepare scripts directory: {err}"))?;
    let path = scripts_dir(data_dir).join(&clean_file);
    fs::write(&path, source).map_err(|err| format!("failed to write `{clean_file}`: {err}"))?;
    reset_script_circuit(&script_circuit_key(&path));
    clear_script_metadata_cache_for_dir(data_dir);
    Ok(clean_file)
}

/// Deletes `<data_dir>/scripts/<file_name>` if present and resets its circuit breaker/cache.
pub fn delete_script_file(data_dir: &Path, file_name: &str) -> Result<(), String> {
    let clean_file = sanitize_script_file(file_name)?;
    let path = scripts_dir(data_dir).join(&clean_file);
    if path.exists() {
        fs::remove_file(&path).map_err(|err| format!("failed to delete `{clean_file}`: {err}"))?;
    }
    reset_script_circuit(&script_circuit_key(&path));
    clear_script_metadata_cache_for_dir(data_dir);
    Ok(())
}

/// Resets the timeout circuit breaker for `<data_dir>/scripts/<file_name>`.
pub fn reset_script_circuit_for_file(data_dir: &Path, file_name: &str) -> Result<(), String> {
    let clean_file = sanitize_script_file(file_name)?;
    let path = scripts_dir(data_dir).join(clean_file);
    reset_script_circuit(&script_circuit_key(&path));
    Ok(())
}

/// Extracts and validates `export const meta` and inferred role exports from script source.
pub fn inspect_script_metadata(
    source: &str,
) -> Result<(ScriptMeta, ScriptExports, Vec<ScriptRole>), String> {
    let compiled = transpile_script_tsx(source)?;
    let probe = run_vm_task_blocking(VALIDATION_TIMEOUT_MS, move |vm_slot, _| {
        eval_script_probe(vm_slot, &compiled)
    })?;
    let meta = ScriptMeta::parse_json_value(&probe.meta)?;
    let roles = probe.exports.roles();
    Ok((meta, probe.exports, roles))
}

/// Transpiles and validates script syntax, `export const meta`, and exported role functions in QuickJS.
pub fn validate_script_source(source: &str) -> ScriptValidationResult {
    let compiled = match transpile_script_tsx(source) {
        Ok(c) => c,
        Err(err) => {
            return ScriptValidationResult {
                ok: false,
                error: Some(err),
                ..Default::default()
            };
        }
    };

    let eval_res = run_vm_task_blocking(VALIDATION_TIMEOUT_MS, move |vm_slot, _| {
        eval_script_probe(vm_slot, &compiled)
    });

    let probe = match eval_res {
        Ok(p) => p,
        Err(err) => {
            return ScriptValidationResult {
                ok: false,
                error: Some(err),
                ..Default::default()
            };
        }
    };

    let meta = match ScriptMeta::parse_json_value(&probe.meta) {
        Ok(m) => m,
        Err(err) => {
            return ScriptValidationResult {
                ok: false,
                error: Some(err),
                ..Default::default()
            };
        }
    };

    let roles = probe.exports.roles();
    let mut warnings = Vec::new();
    if probe.exports.is_empty() {
        warnings.push(
            "No role function exported (export onRequest, onResponse, inspect, or onAction)"
                .to_string(),
        );
    }
    if (probe.exports.on_request || probe.exports.on_response || probe.exports.inspect)
        && meta.match_patterns.is_empty()
    {
        warnings.push(
            "meta.match is empty; Interceptor and Inspector will not match flows until match is configured"
                .to_string(),
        );
    }

    ScriptValidationResult {
        ok: true,
        meta,
        roles,
        exports: probe.exports,
        error: None,
        warnings,
    }
}

#[derive(Debug, Deserialize)]
struct ScriptProbePayload {
    #[serde(default)]
    meta: serde_json::Value,
    #[serde(default)]
    exports: ScriptExports,
}

fn eval_script_probe(
    vm_slot: &mut Option<WarmLayoutVm>,
    compiled: &CompiledScriptProgram,
) -> Result<ScriptProbePayload, String> {
    if vm_slot.is_none() {
        *vm_slot = Some(WarmLayoutVm::new()?);
    } else {
        note_warm_eval();
    }
    let vm = vm_slot
        .as_ref()
        .ok_or_else(|| "script VM unavailable".to_string())?;

    let exported_list: Vec<&str> = compiled.exported_names.iter().map(String::as_str).collect();
    let exported_json = serde_json::to_string(&exported_list)
        .map_err(|err| format!("failed to serialize export list: {err}"))?;
    let probe = build_script_probe_js(&compiled.js, &exported_json);

    let (res, timed_out) = vm.with_budget(PACKET_MEM_LIMIT_BYTES, VALIDATION_TIMEOUT_MS, |cx| {
        cx.with(|cx| {
            cx.eval::<String, _>(probe.as_str())
                .map_err(|err| format_js_err(&cx, err))
        })
    });
    if timed_out || !vm.maintain_memory() {
        *vm_slot = None;
    }
    let json = res?;
    serde_json::from_str::<ScriptProbePayload>(&json)
        .map_err(|err| format!("invalid script probe result: {err}"))
}

fn build_script_probe_js(transpiled: &str, exported_json: &str) -> String {
    format!(
        "(() => {{\n\
         \"use strict\";\n\
         globalThis.__zniff_script_default = undefined;\n\
         globalThis.__zniff_script_exports = undefined;\n\
         try {{\n\
           {transpiled}\n\
           const __exported = new Set({exported_json});\n\
           const __exp = globalThis.__zniff_script_exports;\n\
           const __def = globalThis.__zniff_script_default;\n\
           const __lookup = (name, hasLocal, localVal) => {{\n\
             if (__exp && Object.prototype.hasOwnProperty.call(__exp, name)) {{\n\
               return {{ present: true, value: __exp[name] }};\n\
             }}\n\
             if (__exported.has(name) && hasLocal) {{\n\
               return {{ present: true, value: localVal }};\n\
             }}\n\
             if (__def && typeof __def === \"object\" && Object.prototype.hasOwnProperty.call(__def, name)) {{\n\
               return {{ present: true, value: __def[name] }};\n\
             }}\n\
             if (typeof __def === \"function\" && __def.name === name) {{\n\
               return {{ present: true, value: __def }};\n\
             }}\n\
             return {{ present: false, value: undefined }};\n\
           }};\n\
           const __metaEntry = __lookup(\"meta\", typeof meta !== \"undefined\", typeof meta !== \"undefined\" ? meta : undefined);\n\
           let __metaOut = null;\n\
           if (__metaEntry.present && __metaEntry.value !== undefined && __metaEntry.value !== null) {{\n\
             const __m = __metaEntry.value;\n\
             if (typeof __m !== \"object\" || Array.isArray(__m)) {{\n\
               throw new Error(\"`export const meta` must be a plain object\");\n\
             }}\n\
             if (Object.prototype.hasOwnProperty.call(__m, \"timeoutMs\") && __m.timeoutMs !== undefined && __m.timeoutMs !== null) {{\n\
               if (typeof __m.timeoutMs !== \"number\" || !Number.isFinite(__m.timeoutMs)) {{\n\
                 throw new Error(\"`meta.timeoutMs` must be a finite number\");\n\
               }}\n\
             }}\n\
             __metaOut = __m;\n\
           }}\n\
           const __checkFn = (name, hasLocal, localVal) => {{\n\
             const entry = __lookup(name, hasLocal, localVal);\n\
             if (!entry.present || entry.value === undefined) return false;\n\
             if (typeof entry.value !== \"function\") {{\n\
               throw new Error(\"exported `\" + name + \"` must be a function\");\n\
             }}\n\
             return true;\n\
           }};\n\
           const __exports = {{\n\
             onRequest: __checkFn(\"onRequest\", typeof onRequest !== \"undefined\", typeof onRequest !== \"undefined\" ? onRequest : undefined),\n\
             onResponse: __checkFn(\"onResponse\", typeof onResponse !== \"undefined\", typeof onResponse !== \"undefined\" ? onResponse : undefined),\n\
             inspect: __checkFn(\"inspect\", typeof inspect !== \"undefined\", typeof inspect !== \"undefined\" ? inspect : undefined),\n\
             onAction: __checkFn(\"onAction\", typeof onAction !== \"undefined\", typeof onAction !== \"undefined\" ? onAction : undefined),\n\
           }};\n\
           return JSON.stringify({{ meta: __metaOut, exports: __exports }});\n\
         }} finally {{\n\
           globalThis.__zniff_script_default = undefined;\n\
           globalThis.__zniff_script_exports = undefined;\n\
         }}\n\
         }})()"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_spec::default_script_template;

    struct TempScriptsDir {
        path: PathBuf,
    }

    impl TempScriptsDir {
        fn new(tag: &str) -> Self {
            let nanos = crate::clock::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "zniff-script-store-{tag}-{}-{nanos}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempScriptsDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn init_status_tracks_scripts_dir_dts_and_legacy_hooks_without_modifying_hooks() {
        let dir = TempScriptsDir::new("status");
        let initial = inspect_script_init_status(&dir.path);
        assert!(!initial.dir_exists);
        assert!(!initial.dts_exists);
        assert!(!initial.legacy_hooks_present);
        assert!(!initial.is_initialized());

        // Empty legacy hooks/ directory does not flag legacy_hooks_present.
        let hooks_path = legacy_hooks_dir(&dir.path);
        fs::create_dir_all(&hooks_path).unwrap();
        assert!(!inspect_script_init_status(&dir.path).legacy_hooks_present);

        // Non-empty hooks/ directory flags legacy_hooks_present and remains untouched.
        let legacy_file = hooks_path.join("old-hook.tsx");
        fs::write(&legacy_file, "export function onPreview() {}").unwrap();
        let with_legacy = inspect_script_init_status(&dir.path);
        assert!(with_legacy.legacy_hooks_present);
        assert!(!with_legacy.dir_exists);

        // Outdated zniff-script.d.ts -> needs_dts_sync.
        let scripts_path = scripts_dir(&dir.path);
        fs::create_dir_all(&scripts_path).unwrap();
        fs::write(scripts_path.join("zniff-script.d.ts"), "// outdated").unwrap();
        let outdated = inspect_script_init_status(&dir.path);
        assert!(outdated.dir_exists);
        assert!(outdated.dts_exists);
        assert!(!outdated.dts_up_to_date);
        assert!(outdated.needs_dts_sync());
        assert!(outdated.legacy_hooks_present);

        ensure_script_types(&dir.path).unwrap();
        let ready = inspect_script_init_status(&dir.path);
        assert!(ready.is_initialized());
        assert!(!ready.needs_dts_sync());
        assert_eq!(ready.script_count, 0);
        assert!(ready.legacy_hooks_present);
        assert_eq!(
            fs::read_to_string(&legacy_file).unwrap(),
            "export function onPreview() {}"
        );
    }

    #[test]
    fn validate_script_extracts_meta_and_infers_roles_strictly_from_exports() {
        let starter = default_script_template("orders");
        let res = validate_script_source(&starter);
        assert!(res.ok, "{:?}", res.error);
        assert_eq!(res.meta.name.as_deref(), Some("orders"));
        assert_eq!(res.meta.match_patterns, vec!["*.vicanso.dev"]);
        assert_eq!(res.meta.timeout_ms, Some(80));
        assert_eq!(
            res.roles,
            vec![ScriptRole::Interceptor, ScriptRole::Inspector]
        );
        assert!(res.exports.on_request);
        assert!(!res.exports.on_response);
        assert!(res.exports.inspect);
        assert!(!res.exports.on_action);

        // Multi-pattern meta + all three roles + private unexported helper ignored.
        let multi = r#"
import type { ScriptMeta, RequestContext, ResponseContext, InspectContext, ActionContext } from "zniff/script";

const HOST_A = "api.vicanso.dev/v1";
const meta_shadow = { name: "Shadow" };
function onRequest() {}

export const meta: ScriptMeta = {
  name: "Vicanso Full",
  match: [HOST_A, "*.vicanso.dev/auth"],
  timeoutMs: 250,
};

export function onResponse(ctx: ResponseContext) {
  return { setHeaders: { "X-Tag": "ok" } };
}
export function inspect(ctx: InspectContext) {
  return {};
}
export function onAction(ctx: ActionContext) {
  return { summary: "done" };
}
"#;
        let parsed = validate_script_source(multi);
        assert!(parsed.ok, "{:?}", parsed.error);
        assert_eq!(parsed.meta.name.as_deref(), Some("Vicanso Full"));
        assert_eq!(
            parsed.meta.match_patterns,
            vec!["api.vicanso.dev/v1", "*.vicanso.dev/auth"]
        );
        assert_eq!(parsed.meta.timeout_ms, Some(250));
        assert_eq!(
            parsed.roles,
            vec![
                ScriptRole::Interceptor,
                ScriptRole::Inspector,
                ScriptRole::Action,
            ]
        );
        assert!(!parsed.exports.on_request);
        assert!(parsed.exports.on_response);

        // Unexported `meta` and unexported role functions are ignored.
        let unexported = r#"
const meta = { name: "Private", match: "api.vicanso.dev" };
function inspect() { return {}; }
export function onAction() { return { summary: "ok" }; }
"#;
        let unexp_res = validate_script_source(unexported);
        assert!(unexp_res.ok, "{:?}", unexp_res.error);
        assert_eq!(unexp_res.meta, ScriptMeta::default());
        assert_eq!(unexp_res.roles, vec![ScriptRole::Action]);
        assert!(unexp_res.warnings.is_empty());

        // Invalid meta shapes fail cleanly.
        assert!(!validate_script_source(r#"export const meta = { match: "/missing-host" };"#).ok);
        assert!(!validate_script_source(r#"export const meta = { timeoutMs: NaN };"#).ok);
        assert!(!validate_script_source(r#"export const onRequest = 123;"#).ok);
    }

    #[test]
    fn save_list_and_delete_script_entries_preserve_enabled_and_vars() {
        let dir = TempScriptsDir::new("crud");
        let src = r#"
import type { ScriptMeta, InspectContext } from "zniff/script";
export const meta: ScriptMeta = {
  name: "Vicanso Auth",
  match: "api.vicanso.dev/auth",
  timeoutMs: 150,
};
export function inspect(ctx: InspectContext) {
  return {};
}
"#;
        let saved = save_script_file(&dir.path, "auth.tsx", src).unwrap();
        assert_eq!(saved, "auth.tsx");
        assert!(scripts_dir(&dir.path).join("zniff-script.d.ts").is_file());

        let cfg = ScriptConfig {
            id: "auth".into(),
            enabled: false,
            vars: BTreeMap::from([("env".into(), "staging".into())]),
        };
        let entries = list_script_entries(&dir.path, std::slice::from_ref(&cfg));
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].enabled);
        assert_eq!(entries[0].meta.name.as_deref(), Some("Vicanso Auth"));
        assert_eq!(entries[0].meta.match_patterns, vec!["api.vicanso.dev/auth"]);
        assert_eq!(entries[0].roles, vec![ScriptRole::Inspector]);
        assert_eq!(
            entries[0].vars.get("env").map(String::as_str),
            Some("staging")
        );

        let summaries = list_script_summaries(&dir.path, std::slice::from_ref(&cfg));
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "auth");
        assert!(!summaries[0].enabled);
        assert_eq!(summaries[0].roles, vec![ScriptRole::Inspector]);

        let ca = std::sync::Arc::new(crate::ca::Ca::open(&dir.path).unwrap());
        let hub = crate::proxy::new_desktop_hub(ca).unwrap();
        hub.set_scripts(std::slice::from_ref(&cfg));
        assert_eq!(hub.scripts(), vec![cfg]);

        let key = script_circuit_key(&scripts_dir(&dir.path).join("auth.tsx"));
        for _ in 0..3 {
            crate::script_worker::record_hook_eval_outcome(&key, true);
        }
        assert!(crate::script_worker::is_circuit_tripped(&key));
        reset_script_circuit_for_file(&dir.path, "auth.tsx").unwrap();
        assert!(!crate::script_worker::is_circuit_tripped(&key));

        delete_script_file(&dir.path, "auth.tsx").unwrap();
        assert!(list_script_entries(&dir.path, &[]).is_empty());
    }

    #[test]
    fn quickjs_enrich_ctx_provides_case_insensitive_header_lookup() {
        let rt = rquickjs::Runtime::new().unwrap();
        let cx = rquickjs::Context::full(&rt).unwrap();
        cx.with(|cx| {
            crate::hook_bridge::install_zniff_globals(&cx).unwrap();
            cx.eval::<(), _>(crate::script_worker::SANDBOX_PRELUDE)
                .unwrap();
            cx.eval::<(), _>(crate::hook_view_spec::HOOK_VIEW_JS_PRELUDE)
                .unwrap();
            let out: String = cx
                .eval(
                    r#"(() => {
                        const ctx = {
                          req: { headers: [["X-Request-Id", "abc-123"]], body: new Uint8Array(0) },
                          res: { headers: [["Content-Type", "application/json"]], body: new Uint8Array(0) },
                        };
                        __zniff_enrich_ctx(ctx);
                        return JSON.stringify([
                          ctx.req.header("x-request-id"),
                          ctx.res.header("CONTENT-TYPE"),
                          ctx.res.header("missing"),
                        ]);
                    })()"#,
                )
                .unwrap();
            assert_eq!(out, r#"["abc-123","application/json",null]"#);
        });
    }

    #[test]
    fn matching_scripts_respects_enabled_and_roles_without_waking_vm_on_empty() {
        let _gate = crate::script_worker::test_gate::write_permit();
        let dir = TempScriptsDir::new("matching");
        let init_before = crate::script_worker::vm_init_count();
        assert!(
            matching_scripts(
                &dir.path,
                &[],
                ScriptRole::Interceptor,
                "api.vicanso.dev",
                "/v1/orders"
            )
            .is_empty()
        );
        assert!(!has_matching_interceptors(
            &dir.path,
            &[],
            "api.vicanso.dev",
            "/v1/orders",
            false
        ));
        assert_eq!(crate::script_worker::vm_init_count(), init_before);

        save_script_file(&dir.path, "orders.tsx", &default_script_template("orders")).unwrap();
        let enabled_cfg = vec![ScriptConfig {
            id: "orders".into(),
            enabled: true,
            vars: BTreeMap::from([("env".into(), "staging".into())]),
        }];
        let req_hits = matching_scripts(
            &dir.path,
            &enabled_cfg,
            ScriptRole::Interceptor,
            "api.vicanso.dev",
            "/v1/orders",
        );
        assert_eq!(req_hits.len(), 1);
        assert_eq!(
            req_hits[0].vars.get("env").map(String::as_str),
            Some("staging")
        );
        assert!(has_matching_interceptors(
            &dir.path,
            &enabled_cfg,
            "api.vicanso.dev",
            "/v1/orders",
            false
        ));
        assert!(!has_matching_interceptors(
            &dir.path,
            &enabled_cfg,
            "api.vicanso.dev",
            "/v1/orders",
            true
        ));
        assert!(
            matching_scripts(
                &dir.path,
                &enabled_cfg,
                ScriptRole::Interceptor,
                "cdn.other.test",
                "/v1/orders"
            )
            .is_empty()
        );

        let disabled_cfg = vec![ScriptConfig {
            id: "orders".into(),
            enabled: false,
            vars: BTreeMap::new(),
        }];
        assert!(
            matching_scripts(
                &dir.path,
                &disabled_cfg,
                ScriptRole::Interceptor,
                "api.vicanso.dev",
                "/v1/orders"
            )
            .is_empty()
        );
        assert!(
            matching_scripts(
                &dir.path,
                &disabled_cfg,
                ScriptRole::Inspector,
                "api.vicanso.dev",
                "/v1/orders"
            )
            .is_empty()
        );
        let resolved = resolve_script_by_id(&dir.path, &enabled_cfg, "orders").unwrap();
        assert_eq!(resolved.script_id, "orders");
        assert!(load_and_compile_script_cached(&resolved.script_path).is_ok());
    }

    #[test]
    fn script_circuit_key_normalizes_windows_and_posix_separators() {
        assert_eq!(
            script_circuit_key(Path::new(r"C:\tmp\scripts\orders.tsx")),
            script_circuit_key(Path::new("C:/tmp/scripts/orders.tsx"))
        );
    }
}
