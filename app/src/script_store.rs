//! Native filesystem storage, initialization status inspection (`<data_dir>/scripts`
//! + `legacy_hooks_present`), and QuickJS metadata/role validation for ADR-0001 scripts.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
const SCRIPT_REGISTRY_TTL: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(2)
};

#[derive(Clone)]
struct CachedScriptMeta {
    meta: ScriptMeta,
    exports: ScriptExports,
    roles: Vec<ScriptRole>,
    error: Option<String>,
}

#[derive(Clone)]
struct CachedDiskScript {
    id: String,
    file_name: String,
    script_path: PathBuf,
    circuit_key: String,
    file_len: u64,
    mtime_nanos: u128,
    meta: ScriptMeta,
    exports: ScriptExports,
    roles: Vec<ScriptRole>,
    error: Option<String>,
}

#[derive(Default, Clone)]
struct DirScriptRegistry {
    checked_at: Option<Instant>,
    dir_exists: bool,
    dir_mtime: Option<SystemTime>,
    entries: Vec<CachedDiskScript>,
}

static SCRIPT_META_CACHE: OnceLock<Mutex<ByteBoundedLru<String, CachedScriptMeta>>> =
    OnceLock::new();
static SCRIPT_COMPILED_CACHE: OnceLock<Mutex<ByteBoundedLru<String, Arc<CompiledScriptProgram>>>> =
    OnceLock::new();
static SCRIPT_REGISTRY_CACHE: OnceLock<RwLock<HashMap<PathBuf, DirScriptRegistry>>> =
    OnceLock::new();
static REGISTRY_EPOCH: AtomicU64 = AtomicU64::new(1);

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

fn registry_cache() -> &'static RwLock<HashMap<PathBuf, DirScriptRegistry>> {
    SCRIPT_REGISTRY_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(crate) fn invalidate_script_registry_for_dir(data_dir: &Path) {
    REGISTRY_EPOCH.fetch_add(1, Ordering::AcqRel);
    registry_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .remove(data_dir);
}

fn invalidate_all_script_registries() {
    REGISTRY_EPOCH.fetch_add(1, Ordering::AcqRel);
    registry_cache()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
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
    invalidate_all_script_registries();
    crate::script_inspect::clear_inspect_cache();
}

pub(crate) fn clear_script_metadata_cache_for_dir(data_dir: &Path) {
    clear_metadata_and_compiled_caches();
    invalidate_script_registry_for_dir(data_dir);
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
    invalidate_script_registry_for_dir(data_dir);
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
    with_script_registry(data_dir, SCRIPT_REGISTRY_TTL, |reg| {
        collect_script_records_from_registry(&scripts_dir(data_dir), reg, configured, false)
            .iter()
            .map(ScriptEntry::to_summary)
            .collect()
    })
}

/// Lists merged `[[scripts]]` and disk scripts with extracted metadata, roles, and source code.
pub fn list_script_entries(data_dir: &Path, configured: &[ScriptConfig]) -> Vec<ScriptEntry> {
    with_script_registry(data_dir, Duration::ZERO, |reg| {
        collect_script_records_from_registry(&scripts_dir(data_dir), reg, configured, true)
    })
}

#[derive(Default)]
struct InspectedDiskScript {
    meta: ScriptMeta,
    exports: ScriptExports,
    roles: Vec<ScriptRole>,
    error: Option<String>,
}

fn script_id_from_file(file_name: &str) -> String {
    file_name
        .strip_suffix(".tsx")
        .or_else(|| file_name.strip_suffix(".ts"))
        .unwrap_or(file_name)
        .to_string()
}

fn find_entry_for_configured<'a>(
    entries: &'a [CachedDiskScript],
    id: &str,
) -> Option<&'a CachedDiskScript> {
    entries
        .iter()
        .find(|e| e.id == id && e.file_name.ends_with(".tsx"))
        .or_else(|| {
            entries
                .iter()
                .find(|e| e.id == id && e.file_name.ends_with(".ts"))
        })
        .or_else(|| {
            if cfg!(any(target_os = "macos", target_os = "windows")) {
                entries
                    .iter()
                    .find(|e| e.id.eq_ignore_ascii_case(id) && e.file_name.ends_with(".tsx"))
                    .or_else(|| {
                        entries
                            .iter()
                            .find(|e| e.id.eq_ignore_ascii_case(id) && e.file_name.ends_with(".ts"))
                    })
            } else {
                None
            }
        })
}

fn build_entry_from_disk(
    id: String,
    file_name: String,
    configured: bool,
    enabled: bool,
    vars: BTreeMap<String, String>,
    disk: &CachedDiskScript,
    include_source: bool,
) -> ScriptEntry {
    let source = if include_source && disk.error.is_none() {
        read_bounded_script_source(&disk.script_path).unwrap_or_default()
    } else {
        String::new()
    };
    ScriptEntry {
        id,
        file_name,
        configured,
        enabled,
        has_file: true,
        meta: disk.meta.clone(),
        roles: disk.roles.clone(),
        exports: disk.exports,
        vars,
        circuit_tripped: is_circuit_tripped(&disk.circuit_key),
        meta_error: disk.error.clone(),
        source,
    }
}

fn collect_script_records_from_registry(
    dir: &Path,
    reg: &DirScriptRegistry,
    configured: &[ScriptConfig],
    include_source: bool,
) -> Vec<ScriptEntry> {
    let mut out = Vec::new();
    for cfg in configured {
        if let Some(disk) = find_entry_for_configured(&reg.entries, &cfg.id) {
            out.push(build_entry_from_disk(
                cfg.id.clone(),
                disk.file_name.clone(),
                true,
                cfg.enabled,
                cfg.vars.clone(),
                disk,
                include_source,
            ));
        } else {
            let file_name = format!("{}.tsx", cfg.id);
            let path = dir.join(&file_name);
            out.push(ScriptEntry {
                id: cfg.id.clone(),
                file_name,
                configured: true,
                enabled: cfg.enabled,
                has_file: false,
                meta: ScriptMeta::default(),
                roles: Vec::new(),
                exports: ScriptExports::default(),
                vars: cfg.vars.clone(),
                circuit_tripped: is_circuit_tripped(&script_circuit_key(&path)),
                meta_error: None,
                source: String::new(),
            });
        }
    }

    for disk in &reg.entries {
        if out
            .iter()
            .any(|item| item.id.eq_ignore_ascii_case(&disk.id))
        {
            continue;
        }
        out.push(build_entry_from_disk(
            disk.id.clone(),
            disk.file_name.clone(),
            false,
            true,
            BTreeMap::new(),
            disk,
            include_source,
        ));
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
        .get(key)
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

fn file_len_and_mtime(path: &Path) -> Option<(u64, u128)> {
    let meta = fs::metadata(path).ok()?;
    meta.is_file().then(|| {
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        (meta.len(), mtime_nanos)
    })
}

fn cache_key_for_meta(path: &Path, len: u64, mtime_nanos: u128) -> String {
    format!("{}:{len}:{mtime_nanos}", path.display())
}

fn read_and_inspect_disk_script(path: &Path) -> (InspectedDiskScript, u64, u128) {
    let (file_len, mtime_nanos) = file_len_and_mtime(path).unwrap_or((0, 0));
    let cache_key =
        (file_len > 0 || mtime_nanos > 0).then(|| cache_key_for_meta(path, file_len, mtime_nanos));
    if let Some(hit) = lookup_cached_meta(cache_key.as_deref()) {
        return (
            InspectedDiskScript {
                meta: hit.meta,
                exports: hit.exports,
                roles: hit.roles,
                error: hit.error,
            },
            file_len,
            mtime_nanos,
        );
    }
    let source = match read_bounded_script_source(path) {
        Ok(src) => src,
        Err(err) => {
            return (
                InspectedDiskScript {
                    error: Some(err),
                    ..Default::default()
                },
                file_len,
                mtime_nanos,
            );
        }
    };
    let cached = inspect_or_cache_meta(cache_key, &source);
    (
        InspectedDiskScript {
            meta: cached.meta,
            exports: cached.exports,
            roles: cached.roles,
            error: cached.error,
        },
        file_len,
        mtime_nanos,
    )
}

fn disk_cache_key(path: &Path) -> Option<String> {
    let (len, mtime_nanos) = file_len_and_mtime(path)?;
    Some(cache_key_for_meta(path, len, mtime_nanos))
}

fn build_cached_disk_script(
    dir: &Path,
    file_name: String,
    prev: Option<&CachedDiskScript>,
) -> Option<CachedDiskScript> {
    let script_path = dir.join(&file_name);
    let (file_len, mtime_nanos) = file_len_and_mtime(&script_path)?;
    if let Some(prev) = prev
        && prev.file_name == file_name
        && prev.file_len == file_len
        && prev.mtime_nanos == mtime_nanos
    {
        return Some(prev.clone());
    }
    let (disk, _, _) = read_and_inspect_disk_script(&script_path);
    Some(CachedDiskScript {
        id: script_id_from_file(&file_name),
        file_name,
        circuit_key: script_circuit_key(&script_path),
        script_path,
        file_len,
        mtime_nanos,
        meta: disk.meta,
        exports: disk.exports,
        roles: disk.roles,
        error: disk.error,
    })
}

fn try_refresh_unchanged_dir(
    dir: &Path,
    prev: &DirScriptRegistry,
    dir_mtime: Option<SystemTime>,
    now: Instant,
) -> Option<DirScriptRegistry> {
    if prev.entries.is_empty() {
        return Some(DirScriptRegistry {
            checked_at: Some(now),
            dir_exists: true,
            dir_mtime,
            entries: Vec::new(),
        });
    }
    let mut entries = Vec::with_capacity(prev.entries.len());
    for entry in &prev.entries {
        let updated = build_cached_disk_script(dir, entry.file_name.clone(), Some(entry))?;
        entries.push(updated);
    }
    Some(DirScriptRegistry {
        checked_at: Some(now),
        dir_exists: true,
        dir_mtime,
        entries,
    })
}

fn refresh_dir_registry(
    dir: &Path,
    prev: Option<&DirScriptRegistry>,
    ttl: Duration,
    now: Instant,
) -> DirScriptRegistry {
    let meta = fs::metadata(dir).ok();
    if !meta.as_ref().is_some_and(fs::Metadata::is_dir) {
        return DirScriptRegistry {
            checked_at: Some(now),
            dir_exists: false,
            dir_mtime: None,
            entries: Vec::new(),
        };
    }
    let dir_mtime = meta.and_then(|m| m.modified().ok());
    if !ttl.is_zero()
        && let Some(prev) = prev
        && prev.dir_exists
        && prev.dir_mtime.is_some()
        && prev.dir_mtime == dir_mtime
        && let Some(unchanged) = try_refresh_unchanged_dir(dir, prev, dir_mtime, now)
    {
        return unchanged;
    }

    let prev_entries = prev.map(|p| p.entries.as_slice()).unwrap_or(&[]);
    let entries = scan_disk_script_files(dir)
        .into_iter()
        .filter_map(|file_name| {
            let prev_entry = prev_entries.iter().find(|e| e.file_name == file_name);
            build_cached_disk_script(dir, file_name, prev_entry)
        })
        .collect();
    DirScriptRegistry {
        checked_at: Some(now),
        dir_exists: true,
        dir_mtime,
        entries,
    }
}

fn with_script_registry<R>(
    data_dir: &Path,
    ttl: Duration,
    f: impl FnOnce(&DirScriptRegistry) -> R,
) -> R {
    if !ttl.is_zero() {
        let guard = registry_cache().read().unwrap_or_else(|e| e.into_inner());
        if let Some(reg) = guard.get(data_dir)
            && reg.checked_at.is_some_and(|at| at.elapsed() < ttl)
        {
            return f(reg);
        }
    }
    let epoch_before = REGISTRY_EPOCH.load(Ordering::Acquire);
    let prev = registry_cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(data_dir)
        .cloned();
    let fresh = refresh_dir_registry(&scripts_dir(data_dir), prev.as_ref(), ttl, Instant::now());
    if REGISTRY_EPOCH.load(Ordering::Acquire) == epoch_before {
        registry_cache()
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(data_dir.to_path_buf(), fresh.clone());
    }
    f(&fresh)
}

/// Resolved script target ready for runtime execution.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedScript {
    pub circuit_key: String,
    pub script_id: String,
    pub script_path: PathBuf,
    pub file_len: u64,
    pub mtime_nanos: u128,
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
    let (disk, file_len, mtime_nanos) = read_and_inspect_disk_script(&path);
    if let Some(err) = disk.error {
        return Err(err);
    }
    Ok(ResolvedScript {
        circuit_key: script_circuit_key(&path),
        script_id: target_id.to_string(),
        script_path: path,
        file_len,
        mtime_nanos,
        meta: disk.meta,
        exports: disk.exports,
        vars: matched.map(|cfg| cfg.vars.clone()).unwrap_or_default(),
    })
}

fn visit_matching_scripts(
    reg: &DirScriptRegistry,
    configured: &[ScriptConfig],
    role: ScriptRole,
    host: &str,
    path: &str,
    mut on_match: impl FnMut(&str, &CachedDiskScript, &BTreeMap<String, String>) -> bool,
) {
    if reg.entries.is_empty() {
        return;
    }
    for cfg in configured {
        if !cfg.enabled {
            continue;
        }
        if let Some(disk) = find_entry_for_configured(&reg.entries, &cfg.id)
            && disk.error.is_none()
            && disk.roles.contains(&role)
            && disk.meta.matches_location(host, path)
            && !on_match(&cfg.id, disk, &cfg.vars)
        {
            return;
        }
    }
    let empty_vars = BTreeMap::new();
    for disk in &reg.entries {
        if configured
            .iter()
            .any(|cfg| cfg.id.eq_ignore_ascii_case(&disk.id))
        {
            continue;
        }
        if disk.error.is_none()
            && disk.roles.contains(&role)
            && disk.meta.matches_location(host, path)
            && !on_match(&disk.id, disk, &empty_vars)
        {
            return;
        }
    }
}

fn to_resolved_script(
    id: &str,
    disk: &CachedDiskScript,
    vars: &BTreeMap<String, String>,
) -> ResolvedScript {
    ResolvedScript {
        circuit_key: disk.circuit_key.clone(),
        script_id: id.to_string(),
        script_path: disk.script_path.clone(),
        file_len: disk.file_len,
        mtime_nanos: disk.mtime_nanos,
        meta: disk.meta.clone(),
        exports: disk.exports,
        vars: vars.clone(),
    }
}

fn matching_scripts_with_ttl(
    data_dir: &Path,
    configured: &[ScriptConfig],
    role: ScriptRole,
    host: &str,
    path: &str,
    ttl: Duration,
) -> Vec<ResolvedScript> {
    with_script_registry(data_dir, ttl, |reg| {
        let mut out = Vec::new();
        visit_matching_scripts(reg, configured, role, host, path, |id, disk, vars| {
            out.push(to_resolved_script(id, disk, vars));
            true
        });
        out
    })
}

/// Returns enabled `<data_dir>/scripts` scripts exporting `role` whose `meta.match` matches `(host, path)`.
/// Performs zero QuickJS VM calls and zero directory syscalls inside the cached registry window.
pub(crate) fn matching_scripts(
    data_dir: &Path,
    configured: &[ScriptConfig],
    role: ScriptRole,
    host: &str,
    path: &str,
) -> Vec<ResolvedScript> {
    matching_scripts_with_ttl(data_dir, configured, role, host, path, SCRIPT_REGISTRY_TTL)
}

/// Resolves enabled `Interceptor` scripts exporting `onRequest` or `onResponse` in one registry pass.
pub(crate) fn matching_interceptors(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: &str,
    path: &str,
    is_response: bool,
) -> Vec<ResolvedScript> {
    with_script_registry(data_dir, SCRIPT_REGISTRY_TTL, |reg| {
        let mut out = Vec::new();
        visit_matching_scripts(
            reg,
            configured,
            ScriptRole::Interceptor,
            host,
            path,
            |id, disk, vars| {
                let exported = if is_response {
                    disk.exports.on_response
                } else {
                    disk.exports.on_request
                };
                if exported {
                    out.push(to_resolved_script(id, disk, vars));
                }
                true
            },
        );
        out
    })
}

fn has_matching_interceptors_with_ttl(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: &str,
    path: &str,
    is_response: bool,
    ttl: Duration,
) -> bool {
    with_script_registry(data_dir, ttl, |reg| {
        let mut matched = false;
        visit_matching_scripts(
            reg,
            configured,
            ScriptRole::Interceptor,
            host,
            path,
            |_, disk, _| {
                let exported = if is_response {
                    disk.exports.on_response
                } else {
                    disk.exports.on_request
                };
                if exported {
                    matched = true;
                    false
                } else {
                    true
                }
            },
        );
        matched
    })
}

/// Fast-path check for whether live proxy traffic needs body buffering for `onRequest` / `onResponse`.
pub(crate) fn has_matching_interceptors(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: &str,
    path: &str,
    is_response: bool,
) -> bool {
    has_matching_interceptors_with_ttl(
        data_dir,
        configured,
        host,
        path,
        is_response,
        SCRIPT_REGISTRY_TTL,
    )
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
        script.file_len.hash(&mut hasher);
        script.mtime_nanos.hash(&mut hasher);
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
#[path = "script_store_tests.rs"]
mod tests;
