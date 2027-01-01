//! Canonical order-independent JSON tree walker and structural path diff
//! (`$.path.to.field`, `$.items[0]...`) for diff views and MCP `diff_flows`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::i18n::{Lang, t};
use crate::present::body_fmt::parse_json_body;
use crate::present::content_type;
use crate::session::Flow;

/// Maximum JSON leaf entries collected per side before truncating.
pub const MAX_JSON_DIFF_LEAVES: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonLeaf {
    pub path: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonLeafSet {
    pub leaves: Vec<JsonLeaf>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonDiffKind {
    Add,
    Remove,
    Change,
}

impl JsonDiffKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Remove => "remove",
            Self::Change => "change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPathChange {
    pub kind: JsonDiffKind,
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonDiffMode {
    Empty,
    JsonPaths,
    NonJsonMismatch,
    NonJson,
}

impl JsonDiffMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::JsonPaths => "json_paths",
            Self::NonJsonMismatch => "non_json_mismatch",
            Self::NonJson => "non_json",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonBodyDiff {
    pub mode: JsonDiffMode,
    pub changed: bool,
    pub base_is_json: bool,
    pub target_is_json: bool,
    pub truncated: bool,
    pub notice: Option<String>,
    pub added: usize,
    pub removed: usize,
    pub mutated: usize,
    pub unchanged: usize,
    pub changes: Vec<JsonPathChange>,
    pub before_lines: Vec<String>,
    pub after_lines: Vec<String>,
}

fn append_key_path(parent: &str, key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    if bare {
        format!("{parent}.{key}")
    } else {
        let quoted = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        format!("{parent}[{quoted}]")
    }
}

/// Walks a JSON value in deterministic sorted-key order up to `max_leaves` leaves.
pub fn collect_json_leaves(value: &Value, max_leaves: usize) -> JsonLeafSet {
    let mut leaves = Vec::new();
    let mut truncated = false;
    let mut stack: Vec<(String, &Value)> = vec![("$".to_string(), value)];

    while let Some((path, node)) = stack.pop() {
        match node {
            Value::Object(map) if !map.is_empty() => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                for (key, child) in entries.into_iter().rev() {
                    stack.push((append_key_path(&path, key), child));
                }
            }
            Value::Array(items) if !items.is_empty() => {
                for (idx, child) in items.iter().enumerate().rev() {
                    stack.push((format!("{path}[{idx}]"), child));
                }
            }
            Value::Object(_) => {
                if leaves.len() >= max_leaves {
                    truncated = true;
                    break;
                }
                leaves.push(JsonLeaf {
                    path,
                    value: "{}".to_string(),
                });
            }
            Value::Array(_) => {
                if leaves.len() >= max_leaves {
                    truncated = true;
                    break;
                }
                leaves.push(JsonLeaf {
                    path,
                    value: "[]".to_string(),
                });
            }
            primitive => {
                if leaves.len() >= max_leaves {
                    truncated = true;
                    break;
                }
                let repr = serde_json::to_string(primitive).unwrap_or_default();
                leaves.push(JsonLeaf { path, value: repr });
            }
        }
    }

    JsonLeafSet { leaves, truncated }
}

fn format_leaf_lines(set: &JsonLeafSet, lang: Option<Lang>) -> Vec<String> {
    let mut lines: Vec<String> = set
        .leaves
        .iter()
        .map(|leaf| format!("{} = {}", leaf.path, leaf.value))
        .collect();
    if set.truncated {
        let note = match lang {
            Some(l) => t(
                l,
                "<已截断：超过 5000 个 JSON 叶子节点>",
                "<truncated: exceeded 5000 JSON leaves>",
            )
            .to_string(),
            None => format!("<truncated: exceeded {MAX_JSON_DIFF_LEAVES} JSON leaves>"),
        };
        lines.push(note);
    }
    lines
}

/// Formats one body as canonical order-independent JSON path lines, handling empty or non-JSON payloads cleanly.
pub fn canonical_body_snapshot(ct: Option<&str>, body: &[u8], lang: Lang) -> String {
    if body.is_empty() {
        return t(lang, "<空>", "<empty>").to_string();
    }
    if let Some(value) = parse_json_body(ct, body) {
        let set = collect_json_leaves(&value, MAX_JSON_DIFF_LEAVES);
        return format_leaf_lines(&set, Some(lang)).join("\n");
    }
    match std::str::from_utf8(body) {
        Ok(text) => {
            let header = if matches!(lang, Lang::Zh) {
                format!("<非 JSON 文本: {} 字节>", body.len())
            } else {
                format!("<non-JSON text: {} bytes>", body.len())
            };
            format!("{header}\n{text}")
        }
        Err(_) => {
            if matches!(lang, Lang::Zh) {
                format!("<非 JSON 二进制: {} 字节>", body.len())
            } else {
                format!("<non-JSON binary: {} bytes>", body.len())
            }
        }
    }
}

/// Formats request and response bodies of a flow in canonical JSON path form for scope `3`.
pub fn flow_json_paths_snapshot(flow: &Flow, lang: Lang) -> String {
    let req_ct = content_type(&flow.request_headers);
    let res_ct = content_type(&flow.response_headers);
    let req_title = t(lang, "请求正文", "Request body");
    let res_title = t(lang, "响应正文", "Response body");
    let req_body = canonical_body_snapshot(req_ct, &flow.request_body, lang);
    let res_body = canonical_body_snapshot(res_ct, &flow.response_body, lang);
    format!("{req_title}\n{req_body}\n\n{res_title}\n{res_body}")
}

#[derive(Debug, PartialEq, Eq)]
enum PathSeg<'a> {
    Root,
    Key(&'a str),
    Index(usize),
}

fn parse_path_segments(path: &str) -> Vec<PathSeg<'_>> {
    let mut out = Vec::new();
    let bytes = path.as_bytes();
    let mut i = 0;
    if bytes.first() == Some(&b'$') {
        out.push(PathSeg::Root);
        i = 1;
    }
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                out.push(PathSeg::Key(&path[start..i]));
            }
            b'[' => {
                i += 1;
                let start = i;
                let mut in_quotes = bytes.get(i) == Some(&b'"');
                if in_quotes {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                        } else if bytes[i] == b'"' {
                            i += 1;
                            in_quotes = false;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    while i < bytes.len() && bytes[i] != b']' {
                        i += 1;
                    }
                    out.push(PathSeg::Key(&path[start..i]));
                } else {
                    while i < bytes.len() && bytes[i] != b']' {
                        i += 1;
                    }
                    let token = &path[start..i];
                    if let Ok(idx) = token.parse::<usize>() {
                        out.push(PathSeg::Index(idx));
                    } else {
                        out.push(PathSeg::Key(token));
                    }
                }
                let _ = in_quotes;
                if i < bytes.len() && bytes[i] == b']' {
                    i += 1;
                }
            }
            _ => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                out.push(PathSeg::Key(&path[start..i]));
            }
        }
    }
    out
}

fn cmp_json_path(a: &str, b: &str) -> Ordering {
    let segs_a = parse_path_segments(a);
    let segs_b = parse_path_segments(b);
    for (sa, sb) in segs_a.iter().zip(segs_b.iter()) {
        let ord = match (sa, sb) {
            (PathSeg::Root, PathSeg::Root) => Ordering::Equal,
            (PathSeg::Index(ia), PathSeg::Index(ib)) => ia.cmp(ib),
            (PathSeg::Key(ka), PathSeg::Key(kb)) => ka.cmp(kb),
            (PathSeg::Index(_), PathSeg::Key(_)) => Ordering::Less,
            (PathSeg::Key(_), PathSeg::Index(_)) => Ordering::Greater,
            (PathSeg::Root, _) => Ordering::Less,
            (_, PathSeg::Root) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    segs_a.len().cmp(&segs_b.len())
}

fn diff_leaf_sets(before: &JsonLeafSet, after: &JsonLeafSet) -> JsonBodyDiff {
    let after_map: HashMap<&str, &str> = after
        .leaves
        .iter()
        .map(|l| (l.path.as_str(), l.value.as_str()))
        .collect();
    let mut seen_after: HashSet<&str> = HashSet::new();
    let mut changes = Vec::new();
    let mut removed = 0usize;
    let mut mutated = 0usize;
    let mut unchanged = 0usize;

    for leaf in &before.leaves {
        match after_map.get(leaf.path.as_str()) {
            Some(&after_val) if after_val == leaf.value => {
                unchanged += 1;
                seen_after.insert(leaf.path.as_str());
            }
            Some(&after_val) => {
                mutated += 1;
                seen_after.insert(leaf.path.as_str());
                changes.push(JsonPathChange {
                    kind: JsonDiffKind::Change,
                    path: leaf.path.clone(),
                    before: Some(leaf.value.clone()),
                    after: Some(after_val.to_string()),
                });
            }
            None => {
                removed += 1;
                changes.push(JsonPathChange {
                    kind: JsonDiffKind::Remove,
                    path: leaf.path.clone(),
                    before: Some(leaf.value.clone()),
                    after: None,
                });
            }
        }
    }

    let mut added = 0usize;
    for leaf in &after.leaves {
        if !seen_after.contains(leaf.path.as_str()) {
            added += 1;
            changes.push(JsonPathChange {
                kind: JsonDiffKind::Add,
                path: leaf.path.clone(),
                before: None,
                after: Some(leaf.value.clone()),
            });
        }
    }
    changes.sort_by(|a, b| cmp_json_path(&a.path, &b.path));

    let truncated = before.truncated || after.truncated;
    let notice =
        truncated.then(|| format!("Truncated at {MAX_JSON_DIFF_LEAVES} JSON leaves per side"));
    JsonBodyDiff {
        mode: JsonDiffMode::JsonPaths,
        changed: !changes.is_empty(),
        base_is_json: !before.leaves.is_empty(),
        target_is_json: !after.leaves.is_empty(),
        truncated,
        notice,
        added,
        removed,
        mutated,
        unchanged,
        changes,
        before_lines: format_leaf_lines(before, None),
        after_lines: format_leaf_lines(after, None),
    }
}

/// Computes an order-independent structural JSON path diff between two `serde_json::Value` trees.
pub fn diff_json_values(before: &Value, after: &Value) -> JsonBodyDiff {
    let before_set = collect_json_leaves(before, MAX_JSON_DIFF_LEAVES);
    let after_set = collect_json_leaves(after, MAX_JSON_DIFF_LEAVES);
    diff_leaf_sets(&before_set, &after_set)
}

fn non_json_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return vec!["<empty>".to_string()];
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(_) => vec![format!("<non-JSON binary: {} bytes>", bytes.len())],
    }
}

/// Compares two body byte slices structurally by JSON paths when JSON, with clear handling for empty/non-JSON sides.
pub fn diff_json_bodies(
    before_ct: Option<&str>,
    before: &[u8],
    after_ct: Option<&str>,
    after: &[u8],
) -> JsonBodyDiff {
    if before.is_empty() && after.is_empty() {
        return JsonBodyDiff {
            mode: JsonDiffMode::Empty,
            changed: false,
            base_is_json: false,
            target_is_json: false,
            truncated: false,
            notice: Some("Both bodies are empty".to_string()),
            added: 0,
            removed: 0,
            mutated: 0,
            unchanged: 0,
            changes: Vec::new(),
            before_lines: Vec::new(),
            after_lines: Vec::new(),
        };
    }

    let before_json = parse_json_body(before_ct, before);
    let after_json = parse_json_body(after_ct, after);

    match (before_json, after_json) {
        (Some(b), Some(a)) => diff_json_values(&b, &a),
        (None, Some(a)) if before.is_empty() => {
            let empty_set = JsonLeafSet {
                leaves: Vec::new(),
                truncated: false,
            };
            let after_set = collect_json_leaves(&a, MAX_JSON_DIFF_LEAVES);
            let mut out = diff_leaf_sets(&empty_set, &after_set);
            out.before_lines = vec!["<empty>".to_string()];
            if out.notice.is_none() {
                out.notice = Some("Baseline body is empty; target parsed as JSON".to_string());
            }
            out
        }
        (Some(b), None) if after.is_empty() => {
            let before_set = collect_json_leaves(&b, MAX_JSON_DIFF_LEAVES);
            let empty_set = JsonLeafSet {
                leaves: Vec::new(),
                truncated: false,
            };
            let mut out = diff_leaf_sets(&before_set, &empty_set);
            out.after_lines = vec!["<empty>".to_string()];
            if out.notice.is_none() {
                out.notice = Some("Target body is empty; baseline parsed as JSON".to_string());
            }
            out
        }
        (Some(b), None) => {
            let before_set = collect_json_leaves(&b, MAX_JSON_DIFF_LEAVES);
            JsonBodyDiff {
                mode: JsonDiffMode::NonJsonMismatch,
                changed: true,
                base_is_json: true,
                target_is_json: false,
                truncated: before_set.truncated,
                notice: Some(
                    "Target body is non-JSON; structural JSON diff unavailable".to_string(),
                ),
                added: 0,
                removed: 0,
                mutated: 0,
                unchanged: 0,
                changes: Vec::new(),
                before_lines: format_leaf_lines(&before_set, None),
                after_lines: non_json_lines(after),
            }
        }
        (None, Some(a)) => {
            let after_set = collect_json_leaves(&a, MAX_JSON_DIFF_LEAVES);
            JsonBodyDiff {
                mode: JsonDiffMode::NonJsonMismatch,
                changed: true,
                base_is_json: false,
                target_is_json: true,
                truncated: after_set.truncated,
                notice: Some(
                    "Baseline body is non-JSON; structural JSON diff unavailable".to_string(),
                ),
                added: 0,
                removed: 0,
                mutated: 0,
                unchanged: 0,
                changes: Vec::new(),
                before_lines: non_json_lines(before),
                after_lines: format_leaf_lines(&after_set, None),
            }
        }
        (None, None) => JsonBodyDiff {
            mode: JsonDiffMode::NonJson,
            changed: before != after,
            base_is_json: false,
            target_is_json: false,
            truncated: false,
            notice: Some("Neither body is valid JSON".to_string()),
            added: 0,
            removed: 0,
            mutated: 0,
            unchanged: 0,
            changes: Vec::new(),
            before_lines: non_json_lines(before),
            after_lines: non_json_lines(after),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Direction, FlowDraft, Protocol, Session};
    use serde_json::json;

    #[test]
    fn reordered_object_keys_produce_zero_diff_and_identical_snapshots() {
        let a = json!({
            "zeta": 1,
            "nested": { "second": "b", "first": "a" },
            "items": [{ "y": true, "x": null }]
        });
        let b = json!({
            "items": [{ "x": null, "y": true }],
            "nested": { "first": "a", "second": "b" },
            "zeta": 1
        });
        let diff = diff_json_values(&a, &b);
        assert!(!diff.changed);
        assert!(diff.changes.is_empty());
        assert_eq!(diff.unchanged, 5);
        assert_eq!(diff.before_lines, diff.after_lines);

        let mut session = Session::default();
        let id1 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/reordered".into(),
            url: "https://api.vicanso.dev/v1/reordered".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.append_body(id1, Direction::Request, a.to_string().as_bytes());
        session.set_response(
            id1,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(id1, Direction::Response, br#"{"b":2,"a":1}"#);

        let id2 = session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/reordered".into(),
            url: "https://api.vicanso.dev/v1/reordered".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.append_body(id2, Direction::Request, b.to_string().as_bytes());
        session.set_response(
            id2,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        session.append_body(id2, Direction::Response, br#"{"a":1,"b":2}"#);

        let f1 = session.get(id1).unwrap();
        let f2 = session.get(id2).unwrap();
        assert_eq!(
            flow_json_paths_snapshot(f1, Lang::En),
            flow_json_paths_snapshot(f2, Lang::En)
        );
    }

    #[test]
    fn nested_additions_deletions_type_mutations_and_numeric_array_order_pinpointed() {
        let mut items_a: Vec<Value> = (0..12).map(|i| json!({ "n": i })).collect();
        let mut items_b = items_a.clone();
        items_a[2]["tag"] = json!("old");
        items_b[2]["tag"] = json!(200);
        items_b[10]["extra"] = json!(true);
        items_b.push(json!({ "n": 12 }));

        let a = json!({
            "meta": { "drop_me": "bye", "empty": {}, "count": 1 },
            "items": items_a,
            "with.dot": "v1"
        });
        let b = json!({
            "meta": { "added": [1], "empty": [], "count": "1" },
            "items": items_b,
            "with.dot": "v1"
        });

        let diff = diff_json_values(&a, &b);
        assert!(diff.changed);
        assert_eq!(diff.added, 3); // $.items[10].extra, $.items[12].n, $.meta.added[0]
        assert_eq!(diff.removed, 1); // $.meta.drop_me
        assert_eq!(diff.mutated, 3); // $.items[2].tag, $.meta.count, $.meta.empty
        assert!(diff.changes.iter().any(|c| {
            c.kind == JsonDiffKind::Change
                && c.path == "$.items[2].tag"
                && c.before.as_deref() == Some("\"old\"")
                && c.after.as_deref() == Some("200")
        }));
        assert!(diff.changes.iter().any(|c| {
            c.kind == JsonDiffKind::Change
                && c.path == "$.meta.count"
                && c.before.as_deref() == Some("1")
                && c.after.as_deref() == Some("\"1\"")
        }));
        assert!(diff.changes.iter().any(|c| {
            c.kind == JsonDiffKind::Change
                && c.path == "$.meta.empty"
                && c.before.as_deref() == Some("{}")
                && c.after.as_deref() == Some("[]")
        }));
        assert!(
            diff.changes
                .iter()
                .any(|c| { c.kind == JsonDiffKind::Remove && c.path == "$.meta.drop_me" })
        );
        assert!(diff.changes.iter().any(|c| {
            c.kind == JsonDiffKind::Add
                && c.path == "$.items[12].n"
                && c.after.as_deref() == Some("12")
        }));

        let idx_2 = diff
            .changes
            .iter()
            .position(|c| c.path == "$.items[2].tag")
            .unwrap();
        let idx_10 = diff
            .changes
            .iter()
            .position(|c| c.path == "$.items[10].extra")
            .unwrap();
        assert!(idx_2 < idx_10, "numeric index [2] must sort before [10]");
        assert!(
            diff.before_lines
                .iter()
                .any(|l| l == r#"$["with.dot"] = "v1""#)
        );
    }

    #[test]
    fn bypasses_200_line_cutoff_and_caps_at_5000_leaves_with_notice() {
        let mut big_a = serde_json::Map::new();
        let mut big_b = serde_json::Map::new();
        for i in 0..320 {
            let k = format!("k_{i:04}");
            big_a.insert(k.clone(), json!(i));
            big_b.insert(k, json!(if i == 275 { 9999 } else { i }));
        }
        let diff_320 = diff_json_values(&Value::Object(big_a), &Value::Object(big_b));
        assert!(!diff_320.truncated);
        assert_eq!(diff_320.unchanged, 319);
        assert_eq!(diff_320.changes.len(), 1);
        assert_eq!(diff_320.changes[0].path, "$.k_0275");

        let mut huge_a = serde_json::Map::new();
        let mut huge_b = serde_json::Map::new();
        for i in 0..5150 {
            let k = format!("f_{i:04}");
            huge_a.insert(k.clone(), json!(i));
            huge_b.insert(k, json!(i));
        }
        let huge_val_a = Value::Object(huge_a);
        let huge_val_b = Value::Object(huge_b);
        let diff_huge = diff_json_values(&huge_val_a, &huge_val_b);
        assert!(diff_huge.truncated);
        assert!(
            diff_huge
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("5000"))
        );
        assert_eq!(diff_huge.unchanged, MAX_JSON_DIFF_LEAVES);
        assert_eq!(diff_huge.before_lines.len(), MAX_JSON_DIFF_LEAVES + 1);

        let bytes = huge_val_a.to_string().into_bytes();
        let zh_snap = canonical_body_snapshot(Some("application/json"), &bytes, Lang::Zh);
        let en_snap = canonical_body_snapshot(Some("application/json"), &bytes, Lang::En);
        assert!(zh_snap.contains("5000"));
        assert!(en_snap.contains("exceeded 5000 JSON leaves"));
    }

    #[test]
    fn non_json_and_empty_bodies_handled_clearly() {
        let empty_vs_empty = diff_json_bodies(None, b"", None, b"");
        assert_eq!(empty_vs_empty.mode, JsonDiffMode::Empty);
        assert!(!empty_vs_empty.changed);

        let empty_vs_json = diff_json_bodies(None, b"", Some("application/json"), br#"{"a":1}"#);
        assert_eq!(empty_vs_json.mode, JsonDiffMode::JsonPaths);
        assert!(empty_vs_json.changed);
        assert_eq!(empty_vs_json.added, 1);
        assert_eq!(empty_vs_json.changes[0].path, "$.a");

        let json_vs_html = diff_json_bodies(
            Some("application/json"),
            br#"{"ok":true}"#,
            Some("text/html"),
            b"<html>502</html>",
        );
        assert_eq!(json_vs_html.mode, JsonDiffMode::NonJsonMismatch);
        assert!(json_vs_html.changed);
        assert!(json_vs_html.base_is_json && !json_vs_html.target_is_json);
        assert!(json_vs_html.notice.unwrap().contains("non-JSON"));

        let bin_snap = canonical_body_snapshot(
            Some("application/octet-stream"),
            &[0xff, 0x00, 0xfe],
            Lang::Zh,
        );
        assert!(bin_snap.contains("非 JSON 二进制: 3 字节"));
    }
}
