//! Bounded cache and lazy background runner for whole-flow `inspect(ctx)` scripts.
//!
//! Design invariants:
//! - Runs independently of `rules_enabled` (read-only on live, offline, and imported HAR flows).
//! - Zero VM/thread work when `<data_dir>/scripts/` has no matching enabled `Inspector` scripts.
//! - Cache key tracks wire metadata + matched script fingerprints (not comments/pins) to prevent loops.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::hook_bridge::HookSessionHost;
use crate::script_action::ScriptInspectInput;
use crate::script_runtime::eval_resolved_inspectors_async;
use crate::script_spec::{ScriptConfig, ScriptInspectLookup, ScriptInspectResult, ScriptRole};
use crate::script_store::{matching_scripts, scripts_fingerprint};
use crate::script_worker::ByteBoundedLru;

const INSPECT_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const INSPECT_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Clone, PartialEq, Eq)]
struct InspectCacheKey {
    data_dir: PathBuf,
    flow_id: u64,
    wire_hash: u64,
    scripts_hash: u64,
}

#[derive(Clone)]
enum InspectCacheEntry {
    Pending,
    Ready(ScriptInspectResult),
}

static INSPECT_CACHE: OnceLock<Mutex<ByteBoundedLru<InspectCacheKey, InspectCacheEntry>>> =
    OnceLock::new();
static INSPECT_CACHE_EPOCH: AtomicU64 = AtomicU64::new(1);

fn inspect_cache() -> &'static Mutex<ByteBoundedLru<InspectCacheKey, InspectCacheEntry>> {
    INSPECT_CACHE.get_or_init(|| {
        Mutex::new(ByteBoundedLru::new(
            INSPECT_CACHE_MAX_BYTES,
            INSPECT_CACHE_MAX_ENTRIES,
        ))
    })
}

fn inspect_runtime() -> Option<&'static tokio::runtime::Runtime> {
    static RT: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("zniff-script-inspect")
            .enable_all()
            .build()
            .ok()
    })
    .as_ref()
}

/// Clears cached whole-flow `inspect(ctx)` results and bumps epoch so in-flight runs won't poison cache.
pub(crate) fn clear_inspect_cache() {
    INSPECT_CACHE_EPOCH.fetch_add(1, Ordering::AcqRel);
    inspect_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Flow identification and wire fingerprint inputs for `inspect(ctx)` caching.
pub(crate) struct InspectFlowTarget<'a> {
    pub flow_id: u64,
    pub wire_hash: u64,
    pub host: &'a str,
    pub path: &'a str,
}

fn store_ready_inspect(epoch_at_start: u64, key: InspectCacheKey, res: ScriptInspectResult) {
    if INSPECT_CACHE_EPOCH.load(Ordering::Acquire) != epoch_at_start {
        return;
    }
    let bytes = res.estimated_bytes().saturating_add(128);
    inspect_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, InspectCacheEntry::Ready(res), bytes);
}

/// Looks up cached whole-flow `inspect(ctx)` slots or spawns a background inspect pass for desktop UI.
/// Returns `None` immediately (zero VM/thread cost) when no enabled `Inspector` matches `(host, path)`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn inspect_flow_lookup(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host_session: HookSessionHost,
    target: InspectFlowTarget<'_>,
    build_input: impl FnOnce() -> ScriptInspectInput,
    on_done: impl FnOnce() + Send + 'static,
) -> Option<ScriptInspectLookup> {
    let matches = matching_scripts(
        data_dir,
        configured,
        ScriptRole::Inspector,
        target.host,
        target.path,
    );
    if matches.is_empty() {
        return None;
    }

    let key = InspectCacheKey {
        data_dir: data_dir.to_path_buf(),
        flow_id: target.flow_id,
        wire_hash: target.wire_hash,
        scripts_hash: scripts_fingerprint(&matches),
    };
    {
        let mut cache = inspect_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&key) {
            return Some(match entry {
                InspectCacheEntry::Pending => ScriptInspectLookup::Pending,
                InspectCacheEntry::Ready(res) => ScriptInspectLookup::Ready(res.clone()),
            });
        }
        cache.insert(key.clone(), InspectCacheEntry::Pending, 128);
    }

    let Some(rt) = inspect_runtime() else {
        inspect_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                key,
                InspectCacheEntry::Ready(ScriptInspectResult::default()),
                128,
            );
        return Some(ScriptInspectLookup::Ready(ScriptInspectResult::default()));
    };

    let epoch_at_start = INSPECT_CACHE_EPOCH.load(Ordering::Acquire);
    let input = build_input();
    rt.spawn(async move {
        let res = eval_resolved_inspectors_async(matches, host_session, input).await;
        store_ready_inspect(epoch_at_start, key, res);
        on_done();
    });
    Some(ScriptInspectLookup::Pending)
}

/// Resolves cached or fresh whole-flow `inspect(ctx)` slots asynchronously (for `/api/flows/{id}`).
/// Returns `None` immediately when no enabled `Inspector` matches `(host, path)`.
pub(crate) async fn inspect_flow_async(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host_session: HookSessionHost,
    target: InspectFlowTarget<'_>,
    build_input: impl FnOnce() -> ScriptInspectInput,
) -> Option<ScriptInspectResult> {
    let matches = matching_scripts(
        data_dir,
        configured,
        ScriptRole::Inspector,
        target.host,
        target.path,
    );
    if matches.is_empty() {
        return None;
    }

    let key = InspectCacheKey {
        data_dir: data_dir.to_path_buf(),
        flow_id: target.flow_id,
        wire_hash: target.wire_hash,
        scripts_hash: scripts_fingerprint(&matches),
    };
    {
        let mut cache = inspect_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(InspectCacheEntry::Ready(res)) = cache.get(&key) {
            return Some(res.clone());
        }
    }

    let epoch_at_start = INSPECT_CACHE_EPOCH.load(Ordering::Acquire);
    let input = build_input();
    let res = eval_resolved_inspectors_async(matches, host_session, input).await;
    store_ready_inspect(epoch_at_start, key, res.clone());
    Some(res)
}
