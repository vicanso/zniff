//! Bounded cache and lazy background runner for whole-flow `inspect(ctx)` scripts.
//!
//! Design invariants:
//! - Runs independently of `rules_enabled` (read-only on live, offline, and imported HAR flows).
//! - Zero VM/thread work when `<data_dir>/scripts/` has no matching enabled `Inspector` scripts.
//! - Cache key tracks wire metadata + matched script fingerprints (not comments/pins) to prevent loops.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::hook_bridge::HookSessionHost;
use crate::script_action::ScriptInspectInput;
use crate::script_runtime::{eval_resolved_inspectors_async, eval_resolved_inspectors_on_vm};
use crate::script_spec::{ScriptConfig, ScriptInspectLookup, ScriptInspectResult, ScriptRole};
use crate::script_store::{matching_scripts, scripts_fingerprint};
use crate::script_worker::{ByteBoundedLru, spawn_vm_task};

const INSPECT_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const INSPECT_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
struct InspectCacheKey {
    data_dir: PathBuf,
    dir_epoch: u64,
    flow_id: u64,
    wire_hash: u64,
    scripts_hash: u64,
}

#[derive(Clone)]
enum InspectCacheEntry {
    Pending,
    Ready(ScriptInspectResult),
}

struct InspectCacheStore {
    global_epoch: AtomicU64,
    dir_epochs: Mutex<HashMap<PathBuf, u64>>,
    lru: Mutex<ByteBoundedLru<InspectCacheKey, InspectCacheEntry>>,
}

impl InspectCacheStore {
    fn new() -> Self {
        Self {
            global_epoch: AtomicU64::new(1),
            dir_epochs: Mutex::new(HashMap::new()),
            lru: Mutex::new(ByteBoundedLru::new(
                INSPECT_CACHE_MAX_BYTES,
                INSPECT_CACHE_MAX_ENTRIES,
            )),
        }
    }

    fn epoch(&self) -> u64 {
        self.global_epoch.load(Ordering::Acquire)
    }

    fn dir_epoch_for(&self, data_dir: &Path) -> u64 {
        self.dir_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(data_dir)
            .copied()
            .unwrap_or(1)
    }

    fn key_for(
        &self,
        data_dir: &Path,
        target: &InspectFlowTarget<'_>,
        wire_hash: u64,
        scripts_hash: u64,
    ) -> InspectCacheKey {
        InspectCacheKey {
            data_dir: data_dir.to_path_buf(),
            dir_epoch: self.dir_epoch_for(data_dir),
            flow_id: target.flow_id,
            wire_hash,
            scripts_hash,
        }
    }

    fn clear_all(&self) {
        self.global_epoch.fetch_add(1, Ordering::AcqRel);
        self.lru.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn clear_for_dir(&self, data_dir: &Path) {
        let mut epochs = self.dir_epochs.lock().unwrap_or_else(|e| e.into_inner());
        let next = epochs.get(data_dir).copied().unwrap_or(1).saturating_add(1);
        epochs.insert(data_dir.to_path_buf(), next);
    }

    fn get_or_mark_pending(&self, key: &InspectCacheKey) -> Option<ScriptInspectLookup> {
        let mut cache = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(key) {
            return Some(match entry {
                InspectCacheEntry::Pending => ScriptInspectLookup::Pending,
                InspectCacheEntry::Ready(res) => ScriptInspectLookup::Ready(res.clone()),
            });
        }
        cache.insert(key.clone(), InspectCacheEntry::Pending, 128);
        None
    }

    fn get_ready(&self, key: &InspectCacheKey) -> Option<ScriptInspectResult> {
        let mut cache = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        match cache.get(key) {
            Some(InspectCacheEntry::Ready(res)) => Some(res.clone()),
            _ => None,
        }
    }

    fn clear_pending(&self, key: &InspectCacheKey) {
        let mut cache = self.lru.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(cache.get(key), Some(InspectCacheEntry::Pending)) {
            cache.remove(key);
        }
    }

    fn store_ready(&self, epoch_at_start: u64, key: InspectCacheKey, res: ScriptInspectResult) {
        if self.epoch() != epoch_at_start || self.dir_epoch_for(&key.data_dir) != key.dir_epoch {
            return;
        }
        let bytes = res.estimated_bytes().saturating_add(128);
        self.lru.lock().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            InspectCacheEntry::Ready(res),
            bytes,
        );
    }
}

static INSPECT_STORE: OnceLock<InspectCacheStore> = OnceLock::new();

fn inspect_store() -> &'static InspectCacheStore {
    INSPECT_STORE.get_or_init(InspectCacheStore::new)
}

/// Clears cached whole-flow `inspect(ctx)` results and bumps epoch so in-flight runs won't poison cache.
pub(crate) fn clear_inspect_cache() {
    inspect_store().clear_all();
}

/// Invalidates cached and in-flight `inspect(ctx)` entries for `data_dir` without disturbing other directories.
pub(crate) fn clear_inspect_cache_for_dir(data_dir: &Path) {
    inspect_store().clear_for_dir(data_dir);
}

/// Flow identification inputs for `inspect(ctx)` caching.
pub(crate) struct InspectFlowTarget<'a> {
    pub flow_id: u64,
    pub host: &'a str,
    pub path: &'a str,
}

/// Looks up cached whole-flow `inspect(ctx)` slots or spawns a background inspect pass on `zniff-script-worker`.
/// Returns `None` immediately (zero VM/thread/wire-hash cost) when no enabled `Inspector` matches `(host, path)`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn inspect_flow_lookup(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host_session: HookSessionHost,
    target: InspectFlowTarget<'_>,
    compute_wire_hash: impl FnOnce() -> u64,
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

    let store = inspect_store();
    let key = store.key_for(
        data_dir,
        &target,
        compute_wire_hash(),
        scripts_fingerprint(&matches),
    );
    if let Some(hit) = store.get_or_mark_pending(&key) {
        return Some(hit);
    }

    let epoch_at_start = store.epoch();
    let input = build_input();
    let task_key = key.clone();
    if spawn_vm_task(move |vm_slot, _| {
        let res = eval_resolved_inspectors_on_vm(vm_slot, matches, host_session, &input);
        inspect_store().store_ready(epoch_at_start, task_key, res);
        on_done();
    })
    .is_err()
    {
        store.clear_pending(&key);
        return None;
    }
    Some(ScriptInspectLookup::Pending)
}

/// Resolves cached or fresh whole-flow `inspect(ctx)` slots asynchronously (for `/api/flows/{id}`).
/// Returns `None` immediately (zero wire-hash cost) when no enabled `Inspector` matches `(host, path)`.
pub(crate) async fn inspect_flow_async(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host_session: HookSessionHost,
    target: InspectFlowTarget<'_>,
    compute_wire_hash: impl FnOnce() -> u64,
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

    let store = inspect_store();
    let key = store.key_for(
        data_dir,
        &target,
        compute_wire_hash(),
        scripts_fingerprint(&matches),
    );
    if let Some(hit) = store.get_ready(&key) {
        return Some(hit);
    }

    let epoch_at_start = store.epoch();
    let input = build_input();
    let res = eval_resolved_inspectors_async(matches, host_session, input).await;
    store.store_ready(epoch_at_start, key, res.clone());
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_spec::{PreviewCardNode, PreviewTone};

    fn sample_res(text: &str) -> ScriptInspectResult {
        ScriptInspectResult {
            overview: vec![PreviewCardNode::Badge {
                text: text.to_string(),
                tone: PreviewTone::Ok,
                action: Default::default(),
            }],
            ..ScriptInspectResult::default()
        }
    }

    #[test]
    fn clear_inspect_cache_for_dir_isolates_directories_and_in_flight_writes() {
        let store = InspectCacheStore::new();
        let dir_a = std::env::temp_dir().join("zniff-inspect-isolation-a");
        let dir_b = std::env::temp_dir().join("zniff-inspect-isolation-b");
        let target = InspectFlowTarget {
            flow_id: 1,
            host: "api.vicanso.dev",
            path: "/v1/me",
        };
        let target_inflight = InspectFlowTarget {
            flow_id: 2,
            host: "api.vicanso.dev",
            path: "/v1/me",
        };
        let epoch_global = store.epoch();
        let key_a_v1 = store.key_for(&dir_a, &target, 10, 20);
        let key_a_inflight = store.key_for(&dir_a, &target_inflight, 11, 20);
        let key_b = store.key_for(&dir_b, &target, 10, 20);

        store.store_ready(epoch_global, key_a_v1, sample_res("a1"));
        store.store_ready(epoch_global, key_b.clone(), sample_res("b1"));
        store.clear_for_dir(&dir_a);

        // Stale in-flight write for `dir_a` must not land after `clear_for_dir`.
        store.store_ready(epoch_global, key_a_inflight.clone(), sample_res("stale-a2"));

        let key_a_v2 = store.key_for(&dir_a, &target, 10, 20);
        assert!(store.get_ready(&key_a_v2).is_none());
        assert!(store.get_ready(&key_a_inflight).is_none());
        assert!(store.get_ready(&key_b).is_some());

        // `clear_all()` invalidates all directories and rejects pre-clear writes.
        store.clear_all();
        store.store_ready(epoch_global, key_b.clone(), sample_res("stale-b1"));
        assert!(store.get_ready(&key_b).is_none());
    }

    #[test]
    fn inspect_flow_lookup_skips_wire_hash_and_worker_when_no_inspector_matches() {
        let _gate = crate::script_worker::test_gate::read_permit();
        let dir =
            std::env::temp_dir().join(format!("zniff-inspect-zero-match-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ca = std::sync::Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = crate::proxy::new_desktop_hub(ca).unwrap();
        use crate::proxy::HubDesktopExt;

        let hash_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let input_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hash_flag = std::sync::Arc::clone(&hash_called);
        let input_flag = std::sync::Arc::clone(&input_called);
        let lookup = inspect_flow_lookup(
            &dir,
            &[],
            hub.hook_session_host(),
            InspectFlowTarget {
                flow_id: 1,
                host: "api.vicanso.dev",
                path: "/v1/orders",
            },
            move || {
                hash_flag.store(true, Ordering::SeqCst);
                123
            },
            move || {
                input_flag.store(true, Ordering::SeqCst);
                ScriptInspectInput {
                    flow_id: 1,
                    protocol: "HTTP/1.1".into(),
                    method: "GET".into(),
                    host: "api.vicanso.dev".into(),
                    path: "/v1/orders".into(),
                    url: "https://api.vicanso.dev/v1/orders".into(),
                    status: Some(200),
                    error: None,
                    elapsed_ms: Some(1),
                    req_headers: vec![],
                    req_body: vec![],
                    res_headers: vec![],
                    res_body: vec![],
                }
            },
            || {},
        );
        assert!(lookup.is_none());
        assert!(!hash_called.load(Ordering::SeqCst));
        assert!(!input_called.load(Ordering::SeqCst));

        // When a matching Inspector exists, it dispatches onto `zniff-script-worker` and notifies `on_done`.
        crate::script_store::save_script_file(
            &dir,
            "insp.tsx",
            r#"
import { Badge } from "zniff/script";
export const meta = { match: "api.vicanso.dev" };
export function inspect() {
  return { overview: { view: <Badge tone="ok">WORKER_OK</Badge> } };
}
"#,
        )
        .unwrap();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_flag = std::sync::Arc::clone(&done);
        let first = inspect_flow_lookup(
            &dir,
            &[],
            hub.hook_session_host(),
            InspectFlowTarget {
                flow_id: 2,
                host: "api.vicanso.dev",
                path: "/v1/orders",
            },
            || 777,
            || ScriptInspectInput {
                flow_id: 2,
                protocol: "HTTP/1.1".into(),
                method: "GET".into(),
                host: "api.vicanso.dev".into(),
                path: "/v1/orders".into(),
                url: "https://api.vicanso.dev/v1/orders".into(),
                status: Some(200),
                error: None,
                elapsed_ms: Some(1),
                req_headers: vec![],
                req_body: vec![],
                res_headers: vec![],
                res_body: vec![],
            },
            move || {
                done_flag.store(true, Ordering::SeqCst);
            },
        );
        assert!(matches!(first, Some(ScriptInspectLookup::Pending)));
        for _ in 0..100 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(done.load(Ordering::SeqCst));
        let ready = inspect_flow_lookup(
            &dir,
            &[],
            hub.hook_session_host(),
            InspectFlowTarget {
                flow_id: 2,
                host: "api.vicanso.dev",
                path: "/v1/orders",
            },
            || 777,
            || unreachable!("cache hit must not re-hydrate input"),
            || {},
        );
        assert!(matches!(
            ready,
            Some(ScriptInspectLookup::Ready(res)) if res.overview.len() == 1
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
