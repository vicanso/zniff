#[allow(unused_imports)]
use super::*;

pub(crate) const SANDBOX_PRELUDE: &str = r#"
const __zniff_fragment = Symbol("fragment");
function __zniff_push_child(out, child) {
  if (child === null || child === undefined || typeof child === "boolean") return;
  if (Array.isArray(child)) {
    for (let i = 0; i < child.length; i++) __zniff_push_child(out, child[i]);
  } else {
    out.push(child);
  }
}
function pane(name, size) {
  const node = { type: "pane", name };
  if (size !== undefined && size !== null) node.size = size;
  return node;
}
function row(...args) {
  let size;
  let items = args;
  if (
    args.length > 0 &&
    args[0] &&
    typeof args[0] === "object" &&
    !Array.isArray(args[0]) &&
    typeof args[0].type !== "string" &&
    ("size" in args[0] || "children" in args[0])
  ) {
    size = args[0].size;
    items = args.slice(1);
  }
  const children = [];
  __zniff_push_child(children, items);
  const node = { type: "row", children };
  if (size !== undefined && size !== null) node.size = size;
  return node;
}
function col(...args) {
  let size;
  let items = args;
  if (
    args.length > 0 &&
    args[0] &&
    typeof args[0] === "object" &&
    !Array.isArray(args[0]) &&
    typeof args[0].type !== "string" &&
    ("size" in args[0] || "children" in args[0])
  ) {
    size = args[0].size;
    items = args.slice(1);
  }
  const children = [];
  __zniff_push_child(children, items);
  const node = { type: "col", children };
  if (size !== undefined && size !== null) node.size = size;
  return node;
}
function Layout(props) {
  const kids = [];
  __zniff_push_child(kids, props && props.children);
  if (kids.length !== 1) {
    throw new Error("<Layout> must contain exactly one root node (<Row>, <Col>, or <Pane>)");
  }
  const out = { root: kids[0] };
  if (props && typeof props.name === "string") out.name = props.name;
  if (props && typeof props.footer === "string") out.footer = props.footer;
  return out;
}
function Pane(props) {
  if (!props || typeof props.name !== "string") {
    throw new Error("<Pane> requires a string `name` prop");
  }
  const node = { type: "pane", name: props.name };
  if (props.size !== undefined && props.size !== null) node.size = props.size;
  return node;
}
function __zniff_text_children(children) {
  if (children === null || children === undefined || typeof children === "boolean") return "";
  if (Array.isArray(children)) {
    let out = "";
    for (let i = 0; i < children.length; i++) out += __zniff_text_children(children[i]);
    return out;
  }
  return String(children);
}
"#;

const SANDBOX_PRELUDE_LOCKDOWN: &str = r#"
(() => {
  const deny = (label) => function () {
    throw new TypeError(label + " is disabled inside zniff scripts");
  };
  const replace = (fn, value) => {
    Object.defineProperty(Object.getPrototypeOf(fn), "constructor", {
      value, writable: false, enumerable: false, configurable: false,
    });
  };
  const blocked = deny("the Function constructor");
  blocked.prototype = Function.prototype;
  replace(function () {}, blocked);
  replace(async function () {}, deny("the AsyncFunction constructor"));
  replace(function* () {}, deny("the GeneratorFunction constructor"));
  replace(async function* () {}, deny("the AsyncGeneratorFunction constructor"));
  Object.defineProperty(globalThis, "Function", { value: blocked, writable: false, configurable: false });
  delete globalThis.eval;
  const defineSlot = (name) => {
    let slot = undefined;
    Object.defineProperty(globalThis, name, {
      get() { return slot; },
      set(v) { slot = v; },
      enumerable: false,
      configurable: false,
    });
  };
  defineSlot("__zniff_layout_export");
  defineSlot("__zniff_hook_default");
  defineSlot("__zniff_hook_exports");
  defineSlot("__zniff_hook_input");
  defineSlot("__zniff_script_default");
  defineSlot("__zniff_script_exports");
  defineSlot("__zniff_script_input");
  if (globalThis.zniff && typeof globalThis.zniff === "object") {
    Object.freeze(globalThis.zniff.flows);
    Object.freeze(globalThis.zniff.codec);
    Object.freeze(globalThis.zniff.crypto);
    Object.freeze(globalThis.zniff);
  }
  for (const proto of [
    Object.prototype, Array.prototype, Function.prototype, String.prototype,
    Number.prototype, Boolean.prototype, RegExp.prototype, Map.prototype, Set.prototype,
  ]) {
    Object.freeze(proto);
  }
  Object.freeze(globalThis);
})();
"#;

#[derive(Debug)]
struct LruEntry<K, V> {
    hash: u64,
    key: K,
    value: V,
    byte_len: usize,
}

fn lru_key_hash<Q: Hash + ?Sized>(key: &Q) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// LRU cache strictly bounded by both aggregate byte length and entry count.
#[derive(Debug)]
pub struct ByteBoundedLru<K, V> {
    max_bytes: usize,
    max_entries: usize,
    total_bytes: usize,
    entries: Vec<LruEntry<K, V>>,
}

impl<K: Eq + Hash, V> ByteBoundedLru<K, V> {
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            max_bytes,
            max_entries: max_entries.max(1),
            total_bytes: 0,
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    pub fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let hash = lru_key_hash(key);
        let pos = self
            .entries
            .iter()
            .position(|entry| entry.hash == hash && entry.key.borrow() == key)?;
        if pos + 1 != self.entries.len() {
            let item = self.entries.remove(pos);
            self.entries.push(item);
        }
        self.entries.last().map(|entry| &entry.value)
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let hash = lru_key_hash(key);
        let pos = self
            .entries
            .iter()
            .position(|entry| entry.hash == hash && entry.key.borrow() == key)?;
        let entry = self.entries.remove(pos);
        self.total_bytes = self.total_bytes.saturating_sub(entry.byte_len);
        Some(entry.value)
    }

    pub fn insert(&mut self, key: K, value: V, byte_len: usize) -> bool {
        if byte_len > self.max_bytes {
            return false;
        }
        let hash = lru_key_hash(&key);
        if let Some(pos) = self
            .entries
            .iter()
            .position(|entry| entry.hash == hash && entry.key == key)
        {
            let old = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(old.byte_len);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(byte_len) > self.max_bytes)
        {
            let dropped = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(dropped.byte_len);
        }
        self.total_bytes = self.total_bytes.saturating_add(byte_len);
        self.entries.push(LruEntry {
            hash,
            key,
            value,
            byte_len,
        });
        true
    }
}

pub(super) fn format_js_error(cx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    CaughtError::from_error(cx, err).to_string()
}

pub(crate) struct WarmLayoutVm {
    rt: Runtime,
    ctx: Context,
    created_at: Instant,
    deadline_ns: Arc<AtomicU64>,
    timed_out: Arc<AtomicBool>,
}

impl WarmLayoutVm {
    pub(crate) fn new() -> Result<Self, String> {
        let rt = Runtime::new().map_err(|err| format!("failed to init QuickJS runtime: {err}"))?;
        rt.set_memory_limit(LAYOUT_MEM_LIMIT_BYTES);
        rt.set_max_stack_size(LAYOUT_STACK_LIMIT_BYTES);
        let created_at = Instant::now();
        let deadline_ns = Arc::new(AtomicU64::new(0));
        let timed_out = Arc::new(AtomicBool::new(false));
        let dl = Arc::clone(&deadline_ns);
        let to = Arc::clone(&timed_out);
        rt.set_interrupt_handler(Some(Box::new(move || {
            let limit = dl.load(Ordering::Relaxed);
            if limit == 0 {
                return false;
            }
            let elapsed = created_at.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            if elapsed >= limit {
                to.store(true, Ordering::Release);
                true
            } else {
                false
            }
        })));
        let ctx =
            Context::full(&rt).map_err(|err| format!("failed to create QuickJS context: {err}"))?;
        ctx.with(|cx| -> Result<(), String> {
            crate::hook_bridge::install_zniff_globals(&cx)
                .map_err(|err| format_js_error(&cx, err))?;
            cx.eval::<(), _>(SANDBOX_PRELUDE)
                .map_err(|err| format_js_error(&cx, err))?;
            cx.eval::<(), _>(crate::hook_view_spec::HOOK_VIEW_JS_PRELUDE)
                .map_err(|err| format_js_error(&cx, err))?;
            cx.eval::<(), _>(SANDBOX_PRELUDE_LOCKDOWN)
                .map_err(|err| format_js_error(&cx, err))
        })?;
        VM_INIT_COUNT.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            rt,
            ctx,
            created_at,
            deadline_ns,
            timed_out,
        })
    }

    pub(super) fn eval_transpiled(
        &self,
        transpiled: &str,
        ctx: LayoutContext,
    ) -> (Result<LayoutSpec, String>, bool) {
        let ctx_json = match serde_json::to_string(&ctx) {
            Ok(s) => s,
            Err(err) => return (Err(err.to_string()), false),
        };
        let timeout_ns = LAYOUT_TIMEOUT_MS.saturating_mul(1_000_000);
        let now_ns = self
            .created_at
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX - timeout_ns - 1)) as u64;
        self.timed_out.store(false, Ordering::Release);
        self.deadline_ns
            .store(now_ns.saturating_add(timeout_ns).max(1), Ordering::Release);

        let wrapped = format!(
            "(() => {{\n\
             \"use strict\";\n\
             globalThis.__zniff_layout_export = undefined;\n\
             {transpiled}\n\
             const __exp = globalThis.__zniff_layout_export;\n\
             globalThis.__zniff_layout_export = undefined;\n\
             if (__exp === undefined || __exp === null) throw new Error('layout script exported nothing');\n\
             const __ctx = Object.freeze({ctx_json});\n\
             const __res = typeof __exp === 'function' ? __exp(__ctx) : __exp;\n\
             if (!__res || typeof __res !== 'object') throw new Error('layout script must return a LayoutSpec object');\n\
             return JSON.stringify(__res);\n\
             }})()"
        );

        let eval_res = self.ctx.with(|cx| {
            cx.eval::<String, _>(wrapped.as_str())
                .map_err(|err| format_js_error(&cx, err))
        });
        self.deadline_ns.store(0, Ordering::Release);
        let did_timeout = self.timed_out.load(Ordering::Acquire);
        if did_timeout {
            return (
                Err(format!(
                    "layout script timed out after {LAYOUT_TIMEOUT_MS} ms"
                )),
                true,
            );
        }
        let parsed =
            eval_res.and_then(|json| LayoutSpec::parse_json(&json).map_err(|e| e.to_string()));
        (parsed, false)
    }

    pub(crate) fn maintain_memory(&self) -> bool {
        let usage = self.rt.memory_usage();
        if usage.memory_used_size > VM_GC_THRESHOLD_BYTES {
            self.rt.run_gc();
        }
        self.rt.memory_usage().memory_used_size <= VM_RECYCLE_THRESHOLD_BYTES
    }

    /// Runs a scoped JS evaluation inside the warm VM under a custom memory & wall-clock budget.
    pub(crate) fn with_budget<R>(
        &self,
        mem_limit: usize,
        timeout_ms: u64,
        f: impl FnOnce(&Context) -> Result<R, String>,
    ) -> (Result<R, String>, bool) {
        let clamped_ms = timeout_ms.clamp(
            crate::script_spec::MIN_SCRIPT_TIMEOUT_MS,
            crate::script_spec::MAX_SCRIPT_TIMEOUT_MS,
        );
        self.rt.set_memory_limit(mem_limit);
        let timeout_ns = clamped_ms.saturating_mul(1_000_000);
        let now_ns = self
            .created_at
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX - timeout_ns - 1)) as u64;
        self.timed_out.store(false, Ordering::Release);
        self.deadline_ns
            .store(now_ns.saturating_add(timeout_ns).max(1), Ordering::Release);

        let result = f(&self.ctx);

        self.deadline_ns.store(0, Ordering::Release);
        self.rt.set_memory_limit(LAYOUT_MEM_LIMIT_BYTES);
        let did_timeout = self.timed_out.load(Ordering::Acquire);
        if did_timeout {
            (Err(format!("script timed out after {clamped_ms} ms")), true)
        } else {
            (result, false)
        }
    }
}
