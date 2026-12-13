use crate::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub const JSON_ROOT_ID: &str = "$";
pub const MAX_JSON_TREE_NODES: usize = 20_000;
pub(super) const MAX_TREE_ROWS: usize = 13;
const MAX_PREVIEW_CHARS: usize = 320;
const TRUNCATED_PREFIX: &str = "__truncated:";

#[derive(Clone)]
pub struct JsonBody {
    pub flow_id: u64,
    pub body_hash: u64,
    pub value: Arc<serde_json::Value>,
}

impl PartialEq for JsonBody {
    fn eq(&self, other: &Self) -> bool {
        self.flow_id == other.flow_id
            && self.body_hash == other.body_hash
            && Arc::ptr_eq(&self.value, &other.value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonNodeKind {
    Object(usize),
    Array(usize),
    EmptyObject,
    EmptyArray,
    Str,
    Num,
    Literal,
    Truncated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonNodeMeta {
    pub key: SharedString,
    pub is_index: bool,
    pub kind: JsonNodeKind,
    pub preview: SharedString,
}

pub struct JsonTreeView {
    pub items: Vec<TreeItem>,
    pub meta: HashMap<SharedString, JsonNodeMeta>,
    pub auto_expand_ids: Vec<SharedString>,
}

struct BuildCtx {
    meta: HashMap<SharedString, JsonNodeMeta>,
    auto_expand_ids: Vec<SharedString>,
    remaining: usize,
}

pub fn update_json_body_signal(
    sig: Signal<Option<JsonBody>>,
    flow_id: u64,
    content_type: Option<&str>,
    body: &[u8],
    skip: bool,
) {
    if skip || body.is_empty() {
        if sig.with_untracked(Option::is_some) {
            sig.set(None);
        }
        return;
    }
    let mut hasher = DefaultHasher::new();
    content_type.hash(&mut hasher);
    body.hash(&mut hasher);
    let body_hash = hasher.finish();
    let unchanged = sig.with_untracked(|prev| {
        prev.as_ref()
            .is_some_and(|p| p.flow_id == flow_id && p.body_hash == body_hash)
    });
    if unchanged {
        return;
    }
    sig.set(
        present::parse_json_body(content_type, body).map(|value| JsonBody {
            flow_id,
            body_hash,
            value: Arc::new(value),
        }),
    );
}

fn escape_json_pointer(token: &str) -> String {
    if !token.contains(['~', '/']) {
        return token.to_string();
    }
    token.replace('~', "~0").replace('/', "~1")
}

pub fn copy_json_node_value(root: &serde_json::Value, id: &str) -> Option<String> {
    if id.starts_with(TRUNCATED_PREFIX) {
        return None;
    }
    let target = root.pointer(id.strip_prefix(JSON_ROOT_ID)?)?;
    match target {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(_) | serde_json::Value::Bool(_) | serde_json::Value::Null => {
            Some(target.to_string())
        }
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            serde_json::to_string_pretty(target).ok()
        }
    }
}

fn format_string_preview(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len().min(MAX_PREVIEW_CHARS) + 4);
    out.push('"');
    for (count, ch) in s.chars().enumerate() {
        if count >= MAX_PREVIEW_CHARS {
            out.push('…');
            break;
        }
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn scalar_kind_and_preview(val: &serde_json::Value) -> (JsonNodeKind, SharedString) {
    match val {
        serde_json::Value::String(s) => (JsonNodeKind::Str, format_string_preview(s).into()),
        serde_json::Value::Number(n) => (JsonNodeKind::Num, n.to_string().into()),
        serde_json::Value::Bool(b) => (
            JsonNodeKind::Literal,
            if *b { "true" } else { "false" }.into(),
        ),
        serde_json::Value::Null => (JsonNodeKind::Literal, "null".into()),
        serde_json::Value::Object(_) => (JsonNodeKind::EmptyObject, "{}".into()),
        serde_json::Value::Array(_) => (JsonNodeKind::EmptyArray, "[]".into()),
    }
}

fn container_kind(val: &serde_json::Value) -> Option<(JsonNodeKind, usize)> {
    match val {
        serde_json::Value::Object(m) if !m.is_empty() => {
            Some((JsonNodeKind::Object(m.len()), m.len()))
        }
        serde_json::Value::Array(a) if !a.is_empty() => {
            Some((JsonNodeKind::Array(a.len()), a.len()))
        }
        _ => None,
    }
}

fn for_each_child(
    parent_id: &str,
    val: &serde_json::Value,
    mut visit: impl FnMut(String, String, bool, &serde_json::Value) -> bool,
) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if !visit(
                    format!("{parent_id}/{}", escape_json_pointer(k)),
                    k.clone(),
                    false,
                    child,
                ) {
                    break;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for (idx, child) in arr.iter().enumerate() {
                if !visit(
                    format!("{parent_id}/{idx}"),
                    format!("[{idx}]"),
                    true,
                    child,
                ) {
                    break;
                }
            }
        }
        _ => {}
    }
}

impl BuildCtx {
    fn record(
        &mut self,
        id: &str,
        key: &str,
        is_index: bool,
        kind: JsonNodeKind,
        preview: SharedString,
    ) -> SharedString {
        let id_s = SharedString::from(id.to_owned());
        let meta = JsonNodeMeta {
            key: SharedString::from(key.to_owned()),
            is_index,
            kind,
            preview,
        };
        self.meta.insert(id_s.clone(), meta);
        id_s
    }

    fn truncated_item(&mut self, parent_id: &str) -> TreeItem {
        let id = self.record(
            &format!("{TRUNCATED_PREFIX}{parent_id}"),
            "",
            false,
            JsonNodeKind::Truncated,
            Default::default(),
        );
        TreeItem::new(id, "…").disabled(true)
    }

    fn finish_leaf(
        &mut self,
        id: &str,
        key: &str,
        is_index: bool,
        val: &serde_json::Value,
    ) -> TreeItem {
        self.remaining -= 1;
        let (kind, preview) = scalar_kind_and_preview(val);
        let id_s = self.record(id, key, is_index, kind, preview.clone());
        TreeItem::new(id_s, format!("{key}: {preview}"))
    }

    fn unfiltered_children(&mut self, parent_id: &str, val: &serde_json::Value) -> Vec<TreeItem> {
        let mut children = Vec::new();
        for_each_child(parent_id, val, |child_id, key, is_index, child| {
            if self.remaining == 0 {
                children.push(self.truncated_item(parent_id));
                return false;
            }
            if let Some(item) = self.build_node(child_id, key, is_index, child, "") {
                children.push(item);
            }
            true
        });
        children
    }

    fn filtered_children(
        &mut self,
        parent_id: &str,
        val: &serde_json::Value,
        q_lower: &str,
    ) -> Vec<TreeItem> {
        let mut children = Vec::new();
        let mut truncated = false;
        for_each_child(parent_id, val, |child_id, key, is_index, child| {
            if let Some(item) = self.build_node(child_id, key.clone(), is_index, child, q_lower) {
                children.push(item);
            } else if self.remaining == 0
                && !truncated
                && walk_matches(&key, child, q_lower, &mut 0, true)
            {
                truncated = true;
            }
            true
        });
        if truncated {
            children.push(self.truncated_item(parent_id));
        }
        children
    }

    fn build_node(
        &mut self,
        id: String,
        key: String,
        is_index: bool,
        val: &serde_json::Value,
        q_lower: &str,
    ) -> Option<TreeItem> {
        let filtering = !q_lower.is_empty();
        let self_matches = !filtering || node_self_matches(&key, val, q_lower);
        let Some((kind, len)) = container_kind(val) else {
            return (self_matches && self.remaining > 0)
                .then(|| self.finish_leaf(&id, &key, is_index, val));
        };
        let mut children = if filtering {
            self.filtered_children(&id, val, q_lower)
        } else {
            if self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            self.unfiltered_children(&id, val)
        };
        if filtering {
            let has_desc = !children.is_empty();
            if (!has_desc && !self_matches) || self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            if has_desc {
                self.auto_expand_ids.push(SharedString::from(id.clone()));
            } else {
                children = self.unfiltered_children(&id, val);
            }
        }
        let id_s = self.record(&id, &key, is_index, kind, Default::default());
        Some(TreeItem::new(id_s, format!("{key} ({len})")).children(children))
    }
}

fn node_self_matches(key: &str, val: &serde_json::Value, q_lower: &str) -> bool {
    if key.to_lowercase().contains(q_lower) {
        return true;
    }
    match val {
        serde_json::Value::String(s) => s.to_lowercase().contains(q_lower),
        serde_json::Value::Number(n) => n.to_string().to_lowercase().contains(q_lower),
        serde_json::Value::Bool(b) => (if *b { "true" } else { "false" }).contains(q_lower),
        serde_json::Value::Null => "null".contains(q_lower),
        serde_json::Value::Object(map) if map.is_empty() => "{}".contains(q_lower),
        serde_json::Value::Array(arr) if arr.is_empty() => "[]".contains(q_lower),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => false,
    }
}

fn walk_matches(
    key: &str,
    val: &serde_json::Value,
    q_lower: &str,
    hits: &mut usize,
    stop_first: bool,
) -> bool {
    if node_self_matches(key, val, q_lower) {
        *hits += 1;
        if stop_first {
            return true;
        }
    }
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if walk_matches(k, child, q_lower, hits, stop_first) && stop_first {
                    return true;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for (idx, child) in arr.iter().enumerate() {
                if walk_matches(&format!("[{idx}]"), child, q_lower, hits, stop_first) && stop_first
                {
                    return true;
                }
            }
        }
        _ => {}
    }
    false
}

pub fn build_json_tree_with_limit(
    value: &serde_json::Value,
    query: &str,
    limit: usize,
) -> JsonTreeView {
    let mut ctx = BuildCtx {
        meta: HashMap::new(),
        auto_expand_ids: Vec::new(),
        remaining: limit.max(1),
    };
    let q_lower = query.trim().to_lowercase();
    let root = JSON_ROOT_ID.to_string();
    let item = ctx.build_node(root.clone(), root, false, value, &q_lower);
    if q_lower.is_empty() && item.as_ref().is_some_and(|it| !it.children.is_empty()) {
        ctx.auto_expand_ids.push(SharedString::from(JSON_ROOT_ID));
    }
    JsonTreeView {
        items: item.into_iter().collect(),
        meta: ctx.meta,
        auto_expand_ids: ctx.auto_expand_ids,
    }
}

pub fn build_json_tree_view(value: &serde_json::Value, query: &str) -> JsonTreeView {
    build_json_tree_with_limit(value, query, MAX_JSON_TREE_NODES)
}

pub fn json_tree_search_hits(jb: &JsonBody, query: &str) -> usize {
    let q_lower = query.trim().to_lowercase();
    if q_lower.is_empty() {
        return 0;
    }
    let mut hits = 0usize;
    walk_matches(JSON_ROOT_ID, &jb.value, &q_lower, &mut hits, false);
    hits
}

pub fn visible_tree_row_count(items: &[TreeItem], expanded: &[SharedString]) -> usize {
    let mut count = 0usize;
    for item in items {
        count += 1;
        if count > MAX_TREE_ROWS {
            return count;
        }
        if !item.children.is_empty() && expanded.iter().any(|id| id == &item.id) {
            count += visible_tree_row_count(&item.children, expanded);
            if count > MAX_TREE_ROWS {
                return count;
            }
        }
    }
    count
}
