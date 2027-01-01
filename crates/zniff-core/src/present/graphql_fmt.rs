//! GraphQL request detection, operation naming, and query formatting helpers.

use super::body_fmt::{contains_bytes_ascii_ignore_case, query_pairs};

/// Formats a GraphQL-over-JSON request payload (`{"query": "...", "variables": {...}}`)
/// into a readable multi-line GraphQL block followed by pretty-printed variables.
pub fn pretty_graphql_json(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    pretty_graphql_value(&value)
}

/// Formats an already-parsed GraphQL JSON request object when it contains a valid
/// GraphQL `query` and no non-GraphQL top-level keys.
pub fn pretty_graphql_value(value: &serde_json::Value) -> Option<String> {
    let map = value.as_object()?;
    let query = map.get("query")?.as_str()?.trim();
    if !looks_like_graphql_query(query) {
        return None;
    }
    let only_gql_keys = map.keys().all(|k| {
        matches!(
            k.as_str(),
            "query" | "operationName" | "variables" | "extensions"
        )
    });
    if !only_gql_keys {
        return None;
    }
    let mut out = String::new();
    if let Some(op) = map
        .get("operationName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str("# operationName: ");
        out.push_str(op);
        out.push('\n');
    }
    out.push_str(&format_graphql_query(query));
    if let Some(vars) = map.get("variables")
        && !vars.is_null()
        && vars.as_object().is_none_or(|o| !o.is_empty())
        && let Ok(pretty_vars) = serde_json::to_string_pretty(vars)
    {
        out.push_str("\n\n# variables\n");
        out.push_str(&pretty_vars);
    }
    if let Some(ext) = map.get("extensions")
        && !ext.is_null()
        && ext.as_object().is_none_or(|o| !o.is_empty())
        && let Ok(pretty_ext) = serde_json::to_string_pretty(ext)
    {
        out.push_str("\n\n# extensions\n");
        out.push_str(&pretty_ext);
    }
    Some(out)
}

fn may_contain_graphql_query(raw_query: &str) -> bool {
    let raw = raw_query.split('#').next().unwrap_or(raw_query).as_bytes();
    memchr::memchr(b'%', raw).is_some()
        || contains_bytes_ascii_ignore_case(raw, b"query")
        || contains_bytes_ascii_ignore_case(raw, b"operationName")
}

/// Extracts GraphQL operation name(s) from a request's URL query string (GET)
/// or JSON body (POST single object or batched array).
///
/// Order of precedence per operation:
/// 1. Explicit `operationName` field/query param when non-empty.
/// 2. Named `query <Name>`, `mutation <Name>`, or `subscription <Name>` in `query`.
/// 3. `"anonymous"` when `query` is a valid anonymous GraphQL selection set.
pub fn graphql_operations(path: &str, body: &[u8]) -> Vec<String> {
    graphql_operations_with_json(path, body, None)
}

pub fn graphql_operations_with_json(
    path: &str,
    body: &[u8],
    parsed_json: Option<&serde_json::Value>,
) -> Vec<String> {
    let mut out = Vec::new();
    let collect_from_val = |val: &serde_json::Value, out: &mut Vec<String>| match val {
        serde_json::Value::Object(map) => {
            if let Some(op) = graphql_op_from_map(map) {
                out.push(op);
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(map) = item.as_object()
                    && let Some(op) = graphql_op_from_map(map)
                    && !out.contains(&op)
                {
                    out.push(op);
                }
            }
        }
        _ => {}
    };
    if let Some(val) = parsed_json {
        collect_from_val(val, &mut out);
    } else if !body.is_empty()
        && (memchr::memmem::find(body, b"query").is_some()
            || memchr::memmem::find(body, b"operationName").is_some())
        && let Ok(text) = std::str::from_utf8(body)
    {
        let trimmed = text.trim();
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        {
            collect_from_val(&val, &mut out);
        }
    }
    if out.is_empty()
        && let Some((_, raw_query)) = path.split_once('?')
        && may_contain_graphql_query(raw_query)
    {
        let pairs = query_pairs(path);
        if let Some((_, op)) = pairs
            .iter()
            .find(|(k, v)| k == "operationName" && !v.trim().is_empty())
        {
            out.push(op.trim().to_string());
        } else if let Some((_, q)) = pairs.iter().find(|(k, _)| k == "query")
            && let Some(op) = infer_graphql_operation_from_query(q)
        {
            out.push(op);
        }
    }
    out
}

pub fn graphql_operation_label(path: &str, body: &[u8]) -> Option<String> {
    let ops = graphql_operations(path, body);
    (!ops.is_empty()).then(|| ops.join(", "))
}

pub fn graphql_operation_label_with_json(
    path: &str,
    body: &[u8],
    parsed_json: Option<&serde_json::Value>,
) -> Option<String> {
    let ops = graphql_operations_with_json(path, body, parsed_json);
    (!ops.is_empty()).then(|| ops.join(", "))
}

fn graphql_op_from_map(map: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let only_gql_keys = map.keys().all(|k| {
        matches!(
            k.as_str(),
            "query" | "operationName" | "variables" | "extensions"
        )
    });
    if !only_gql_keys {
        return None;
    }
    if let Some(op) = map
        .get("operationName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(op.to_string());
    }
    let query = map.get("query")?.as_str()?;
    infer_graphql_operation_from_query(query)
}

fn infer_graphql_operation_from_query(query: &str) -> Option<String> {
    let mut rest = query;
    loop {
        rest = rest.trim_start();
        if let Some(after_hash) = rest.strip_prefix('#') {
            rest = after_hash.split_once('\n').map_or("", |(_, tail)| tail);
        } else {
            break;
        }
    }
    for kw in ["query", "mutation", "subscription"] {
        if let Some(after_kw) = rest.strip_prefix(kw)
            && after_kw.starts_with(|c: char| c.is_whitespace() || c == '{' || c == '(')
        {
            let after_ws = after_kw.trim_start();
            let ident: String = after_ws
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !ident.is_empty()
                && ident
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            {
                return Some(ident);
            }
            if looks_like_graphql_query(rest) {
                return Some("anonymous".into());
            }
        }
    }
    looks_like_graphql_query(rest).then(|| "anonymous".into())
}

fn looks_like_graphql_query(query: &str) -> bool {
    let trimmed = query.trim_start();
    if !trimmed.contains('{') || !trimmed.contains('}') {
        return false;
    }
    trimmed.starts_with('{')
        || trimmed.starts_with('#')
        || ["query", "mutation", "subscription", "fragment"]
            .iter()
            .any(|kw| {
                trimmed.strip_prefix(kw).is_some_and(|rest| {
                    rest.starts_with(|c: char| c.is_whitespace() || c == '{' || c == '(')
                })
            })
}

struct GraphqlFormatter {
    out: String,
    depth: usize,
    paren_depth: usize,
    in_string: bool,
    escaped: bool,
    in_comment: bool,
    at_line_start: bool,
    pending_space: bool,
}

impl GraphqlFormatter {
    fn new() -> Self {
        Self {
            out: String::new(),
            depth: 0,
            paren_depth: 0,
            in_string: false,
            escaped: false,
            in_comment: false,
            at_line_start: true,
            pending_space: false,
        }
    }

    fn push_indent(&mut self) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
    }

    fn flush_prefix(&mut self) {
        if self.at_line_start {
            self.push_indent();
            self.at_line_start = false;
        } else if self.pending_space {
            self.out.push(' ');
            self.pending_space = false;
        }
    }

    fn step(&mut self, ch: char) {
        if self.in_comment {
            if ch == '\n' {
                self.in_comment = false;
                self.out.push('\n');
                self.at_line_start = true;
                self.pending_space = false;
            } else if ch != '\r' {
                self.out.push(ch);
            }
            return;
        }
        if self.in_string {
            self.flush_prefix();
            self.out.push(ch);
            if self.escaped {
                self.escaped = false;
            } else if ch == '\\' {
                self.escaped = true;
            } else if ch == '"' {
                self.in_string = false;
            }
            return;
        }
        self.step_normal(ch);
    }

    fn step_normal(&mut self, ch: char) {
        match ch {
            '"' => {
                self.flush_prefix();
                self.in_string = true;
                self.out.push('"');
            }
            '#' => {
                self.flush_prefix();
                self.in_comment = true;
                self.out.push('#');
            }
            '(' => {
                if self.at_line_start {
                    self.push_indent();
                    self.at_line_start = false;
                }
                self.pending_space = false;
                self.paren_depth += 1;
                self.out.push('(');
            }
            ')' => {
                self.paren_depth = self.paren_depth.saturating_sub(1);
                self.pending_space = false;
                self.out.push(')');
            }
            '{' if self.paren_depth == 0 => {
                if self.at_line_start {
                    self.push_indent();
                } else if !self.out.ends_with(' ') && !self.out.ends_with('\n') {
                    self.out.push(' ');
                }
                self.out.push_str("{\n");
                self.depth += 1;
                self.at_line_start = true;
                self.pending_space = false;
            }
            '}' if self.paren_depth == 0 => {
                self.depth = self.depth.saturating_sub(1);
                if !self.at_line_start {
                    self.out.push('\n');
                }
                self.push_indent();
                self.out.push_str("}\n");
                self.at_line_start = true;
                self.pending_space = false;
            }
            '\n' | ',' if self.paren_depth == 0 => {
                if !self.at_line_start {
                    self.out.push('\n');
                    self.at_line_start = true;
                }
                self.pending_space = false;
            }
            ',' => {
                self.out.push_str(", ");
                self.pending_space = false;
            }
            c if c.is_whitespace() => {
                if !self.at_line_start {
                    self.pending_space = true;
                }
            }
            c => {
                self.flush_prefix();
                self.out.push(c);
            }
        }
    }
}

fn format_graphql_query(query: &str) -> String {
    let mut fmt = GraphqlFormatter::new();
    for ch in query.chars() {
        fmt.step(ch);
    }
    fmt.out.trim().to_string()
}
