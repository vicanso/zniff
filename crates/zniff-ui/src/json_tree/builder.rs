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
    update_json_body_signal_with(sig, flow_id, content_type, body, skip, None);
}

/// Updates `sig` for `(flow_id, content_type, body)`, reusing `pre_parsed`
/// when the caller already parsed JSON/MessagePack on the same body.
pub fn update_json_body_signal_with(
    sig: Signal<Option<JsonBody>>,
    flow_id: u64,
    content_type: Option<&str>,
    body: &[u8],
    skip: bool,
    pre_parsed: Option<Option<serde_json::Value>>,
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
    let parsed = match pre_parsed {
        Some(v) => v,
        None => present::parse_json_body(content_type, body),
    };
    let next = parsed.map(|value| JsonBody {
        flow_id,
        body_hash,
        value: Arc::new(value),
    });
    if sig.with_untracked(|cur| *cur != next) {
        sig.set(next);
    }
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

fn format_array_index(mut idx: usize, buf: &mut [u8; 24]) -> &str {
    buf[23] = b']';
    let mut pos = 23;
    loop {
        pos -= 1;
        buf[pos] = b'0' + (idx % 10) as u8;
        idx /= 10;
        if idx == 0 {
            break;
        }
    }
    pos -= 1;
    buf[pos] = b'[';
    std::str::from_utf8(&buf[pos..]).unwrap_or("[]")
}

fn for_each_child(
    parent_id: &str,
    val: &serde_json::Value,
    mut visit: impl FnMut(String, &str, bool, &serde_json::Value) -> bool,
) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if !visit(
                    format!("{parent_id}/{}", escape_json_pointer(k)),
                    k.as_str(),
                    false,
                    child,
                ) {
                    break;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            let mut idx_buf = [0u8; 24];
            for (idx, child) in arr.iter().enumerate() {
                let label = format_array_index(idx, &mut idx_buf);
                if !visit(format!("{parent_id}/{idx}"), label, true, child) {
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
            if let Some(item) = self.build_node(child_id, key, is_index, child, &SearchQuery::Empty)
            {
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
        query: &SearchQuery<'_>,
    ) -> Vec<TreeItem> {
        let mut children = Vec::new();
        let mut truncated = false;
        for_each_child(parent_id, val, |child_id, key, is_index, child| {
            if let Some(item) = self.build_node(child_id, key, is_index, child, query) {
                children.push(item);
            } else if self.remaining == 0
                && !truncated
                && walk_matches(key, child, query, &mut 0, true)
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
        key: &str,
        is_index: bool,
        val: &serde_json::Value,
        query: &SearchQuery<'_>,
    ) -> Option<TreeItem> {
        let filtering = !query.is_empty();
        let self_matches = !filtering || node_self_matches(key, val, query);
        let Some((kind, len)) = container_kind(val) else {
            return (self_matches && self.remaining > 0)
                .then(|| self.finish_leaf(&id, key, is_index, val));
        };
        let mut children = if filtering {
            self.filtered_children(&id, val, query)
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
        let id_s = self.record(&id, key, is_index, kind, Default::default());
        Some(TreeItem::new(id_s, format!("{key} ({len})")).children(children))
    }
}

enum SearchQuery<'a> {
    Empty,
    Ascii { bytes: &'a [u8], lower: String },
    Unicode(String),
}

impl<'a> SearchQuery<'a> {
    fn new(query: &'a str) -> Self {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            Self::Empty
        } else if trimmed.is_ascii() {
            Self::Ascii {
                bytes: trimmed.as_bytes(),
                lower: trimmed.to_ascii_lowercase(),
            }
        } else {
            Self::Unicode(trimmed.to_lowercase())
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    fn matches_str(&self, haystack: &str) -> bool {
        match self {
            Self::Empty => true,
            Self::Ascii { bytes, lower } => {
                if haystack.is_ascii() {
                    present::find_bytes_ascii_ignore_case(haystack.as_bytes(), bytes, 0).is_some()
                } else {
                    haystack.to_lowercase().contains(lower.as_str())
                }
            }
            Self::Unicode(lower) => haystack.to_lowercase().contains(lower.as_str()),
        }
    }

    fn matches_ascii_literal(&self, literal: &str) -> bool {
        match self {
            Self::Empty => true,
            Self::Ascii { bytes, .. } => {
                present::find_bytes_ascii_ignore_case(literal.as_bytes(), bytes, 0).is_some()
            }
            Self::Unicode(_) => false,
        }
    }
}

fn node_matches_number(n: &serde_json::Number, query: &SearchQuery<'_>) -> bool {
    use std::io::{Cursor, Write as _};
    let mut buf = [0u8; 64];
    let mut cursor = Cursor::new(&mut buf[..]);
    if write!(cursor, "{n}").is_ok() {
        let len = cursor.position() as usize;
        if let Ok(text) = std::str::from_utf8(&buf[..len]) {
            return query.matches_ascii_literal(text);
        }
    }
    query.matches_ascii_literal(&n.to_string())
}

fn node_self_matches(key: &str, val: &serde_json::Value, query: &SearchQuery<'_>) -> bool {
    if query.matches_str(key) {
        return true;
    }
    match val {
        serde_json::Value::String(s) => query.matches_str(s),
        serde_json::Value::Number(n) => node_matches_number(n, query),
        serde_json::Value::Bool(b) => {
            query.matches_ascii_literal(if *b { "true" } else { "false" })
        }
        serde_json::Value::Null => query.matches_ascii_literal("null"),
        serde_json::Value::Object(map) if map.is_empty() => query.matches_ascii_literal("{}"),
        serde_json::Value::Array(arr) if arr.is_empty() => query.matches_ascii_literal("[]"),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => false,
    }
}

fn walk_matches(
    key: &str,
    val: &serde_json::Value,
    query: &SearchQuery<'_>,
    hits: &mut usize,
    stop_first: bool,
) -> bool {
    if node_self_matches(key, val, query) {
        *hits += 1;
        if stop_first {
            return true;
        }
    }
    match val {
        serde_json::Value::Object(map) => {
            for (k, child) in map {
                if walk_matches(k, child, query, hits, stop_first) && stop_first {
                    return true;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            let mut idx_buf = [0u8; 24];
            for (idx, child) in arr.iter().enumerate() {
                let label = format_array_index(idx, &mut idx_buf);
                if walk_matches(label, child, query, hits, stop_first) && stop_first {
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
    let parsed_query = SearchQuery::new(query);
    let root = JSON_ROOT_ID.to_string();
    let item = ctx.build_node(root, JSON_ROOT_ID, false, value, &parsed_query);
    if parsed_query.is_empty() && item.as_ref().is_some_and(|it| !it.children.is_empty()) {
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
    let parsed_query = SearchQuery::new(query);
    if parsed_query.is_empty() {
        return 0;
    }
    let mut hits = 0usize;
    walk_matches(JSON_ROOT_ID, &jb.value, &parsed_query, &mut hits, false);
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

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::{Runtime, create_root};

    #[test]
    fn json_tree_zero_alloc_search_and_pre_parsed_signal_update() {
        let doc = serde_json::json!({
            "host": "api.vicanso.dev",
            "ports": [80, 443, -12],
            "flags": { "ok": true, "empty": {}, "list": [] },
            "note": "Café"
        });
        let jb = JsonBody {
            flow_id: 1,
            body_hash: 7,
            value: Arc::new(doc.clone()),
        };
        assert_eq!(json_tree_search_hits(&jb, "VICANSO"), 1);
        assert_eq!(json_tree_search_hits(&jb, "443"), 1);
        assert_eq!(json_tree_search_hits(&jb, "[2]"), 1);
        assert_eq!(json_tree_search_hits(&jb, "TRUE"), 1);
        assert_eq!(json_tree_search_hits(&jb, "CAFÉ"), 1);

        let tree = build_json_tree_view(&doc, "[1]");
        assert_eq!(tree.items.len(), 1);
        assert_eq!(json_tree_search_hits(&jb, "no_such_key"), 0);

        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (owner, ()) = create_root(|| {
            let sig = signal(None);
            // Supply pre_parsed directly; even if raw bytes aren't JSON, it reuses pre_parsed.
            update_json_body_signal_with(
                sig,
                9,
                Some("application/json"),
                b"not-re-parsed",
                false,
                Some(Some(serde_json::json!({"cached": true}))),
            );
            let stored = sig.get_untracked().expect("stored");
            assert_eq!(stored.value.as_ref(), &serde_json::json!({"cached": true}));
            // Same (flow_id, ct, bytes) keeps the exact same Arc without re-parsing.
            let prev_arc = Arc::clone(&stored.value);
            update_json_body_signal_with(
                sig,
                9,
                Some("application/json"),
                b"not-re-parsed",
                false,
                Some(Some(serde_json::json!({"different": false}))),
            );
            assert!(Arc::ptr_eq(&sig.get_untracked().unwrap().value, &prev_arc));
        });
        owner.dispose();
    }
}
