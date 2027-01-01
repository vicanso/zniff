//! Zero-dependency GraphQL query AST/variables analyzer and `__schema` Introspection summary parser.

mod ast;
mod introspect;

use std::fmt::Write as _;

use serde_json::{Map, Value};

use self::ast::{parse_graphql_document, resolve_selections};
pub use self::introspect::parse_introspection_response;
use crate::i18n::{Lang, t};
use crate::present::body_fmt::{parse_json_body, query_pairs};
use crate::present::content_type;
use crate::session::{Flow, contains_ascii_ignore_case};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphqlOpKind {
    Query,
    Mutation,
    Subscription,
}

impl GraphqlOpKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Mutation => "mutation",
            Self::Subscription => "subscription",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "query" => Some(Self::Query),
            "mutation" => Some(Self::Mutation),
            "subscription" => Some(Self::Subscription),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlVariable {
    pub name: String,
    pub var_type: String,
    pub default_value: Option<String>,
    pub runtime_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlSelectionField {
    pub name: String,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlOperationInfo {
    pub kind: GraphqlOpKind,
    pub name: Option<String>,
    pub effective_name: String,
    pub variables: Vec<GraphqlVariable>,
    pub selections: Vec<GraphqlSelectionField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlIntrospectionType {
    pub name: String,
    pub kind: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphqlIntrospectionSummary {
    pub query_type: Option<String>,
    pub mutation_type: Option<String>,
    pub subscription_type: Option<String>,
    pub query_fields: Vec<String>,
    pub mutation_fields: Vec<String>,
    pub subscription_fields: Vec<String>,
    pub custom_types: Vec<GraphqlIntrospectionType>,
    pub total_types: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphqlInspection {
    pub operations: Vec<GraphqlOperationInfo>,
    pub is_batch: bool,
    pub introspection: Option<GraphqlIntrospectionSummary>,
}

impl GraphqlInspection {
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty() && self.introspection.is_none()
    }

    pub fn format_summary(&self, lang: Lang) -> String {
        let mut out = String::new();
        if self.is_batch {
            let _ = writeln!(
                out,
                "{} ({})",
                t(lang, "GraphQL 批量请求", "GraphQL Batch"),
                self.operations.len()
            );
        }
        for (idx, op) in self.operations.iter().enumerate() {
            if !out.is_empty() {
                out.push('\n');
            }
            if self.is_batch {
                let _ = write!(out, "#{} ", idx + 1);
            }
            let _ = writeln!(out, "{} {}", op.kind.as_str(), op.effective_name);
            for var in &op.variables {
                let _ = write!(out, "  ${}", var.name);
                if !var.var_type.is_empty() {
                    let _ = write!(out, ": {}", var.var_type);
                }
                if let Some(def) = &var.default_value {
                    let _ = write!(out, " = {def}");
                }
                if let Some(val) = &var.runtime_value {
                    let _ = write!(out, " -> {val}");
                }
                out.push('\n');
            }
            for sel in &op.selections {
                if sel.children.is_empty() {
                    let _ = writeln!(out, "  · {}", sel.name);
                } else {
                    let _ = writeln!(out, "  · {} {{ {} }}", sel.name, sel.children.join(", "));
                }
            }
        }
        if let Some(schema) = &self.introspection {
            if !out.is_empty() {
                out.push('\n');
            }
            let _ = writeln!(
                out,
                "__schema ({} {})",
                schema.total_types,
                t(lang, "个领域类型", "domain types")
            );
            for (label, list) in [
                ("Query", &schema.query_fields),
                ("Mutation", &schema.mutation_fields),
                ("Subscription", &schema.subscription_fields),
            ] {
                if !list.is_empty() {
                    let _ = writeln!(out, "  {label} ({}): {}", list.len(), list.join(", "));
                }
            }
            for ty in &schema.custom_types {
                let _ = writeln!(out, "  [{}] {}: {}", ty.kind, ty.name, ty.fields.join(", "));
            }
        }
        out.trim_end().to_string()
    }
}

fn merge_runtime_variables(vars: &mut Vec<GraphqlVariable>, runtime: Option<&Map<String, Value>>) {
    let Some(map) = runtime else {
        return;
    };
    for var in vars.iter_mut() {
        if let Some(val) = map.get(&var.name) {
            var.runtime_value = serde_json::to_string(val).ok();
        }
    }
    for (key, val) in map {
        if !vars.iter().any(|v| v.name == *key) {
            vars.push(GraphqlVariable {
                name: key.clone(),
                var_type: String::new(),
                default_value: None,
                runtime_value: serde_json::to_string(val).ok(),
            });
        }
    }
}

fn build_operation_info(
    query: Option<&str>,
    explicit_op: Option<&str>,
    runtime_vars: Option<&Map<String, Value>>,
) -> Option<GraphqlOperationInfo> {
    let op_name_opt = explicit_op
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(q) = query {
        let (ops, frags) = parse_graphql_document(q);
        let chosen = if let Some(ref want) = op_name_opt {
            ops.iter()
                .find(|op| op.name.as_deref() == Some(want.as_str()))
                .or_else(|| ops.first())
        } else {
            ops.first()
        };
        if let Some(op) = chosen {
            let name = op_name_opt.or_else(|| op.name.clone());
            let effective_name = name.clone().unwrap_or_else(|| "anonymous".to_string());
            let mut variables = op.variables.clone();
            merge_runtime_variables(&mut variables, runtime_vars);
            let selections = resolve_selections(&op.raw_selections, &frags);
            return Some(GraphqlOperationInfo {
                kind: op.kind,
                name,
                effective_name,
                variables,
                selections,
            });
        }
    }

    let op_name = op_name_opt?;
    let mut variables = Vec::new();
    merge_runtime_variables(&mut variables, runtime_vars);
    Some(GraphqlOperationInfo {
        kind: GraphqlOpKind::Query,
        name: Some(op_name.clone()),
        effective_name: op_name,
        variables,
        selections: Vec::new(),
    })
}

fn is_gql_envelope_map(map: &Map<String, Value>) -> bool {
    !map.is_empty()
        && map.keys().all(|k| {
            matches!(
                k.as_str(),
                "query" | "operationName" | "variables" | "extensions"
            )
        })
        && (map.get("query").and_then(Value::as_str).is_some()
            || map
                .get("operationName")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty()))
}

fn info_from_envelope_map(map: &Map<String, Value>) -> Option<GraphqlOperationInfo> {
    if !is_gql_envelope_map(map) {
        return None;
    }
    let query = map.get("query").and_then(Value::as_str);
    let op_name = map.get("operationName").and_then(Value::as_str);
    let runtime_vars = map.get("variables").and_then(Value::as_object);
    build_operation_info(query, op_name, runtime_vars)
}

/// Inspects a GraphQL HTTP request (JSON single, batch array, `application/graphql`, or GET query).
pub fn inspect_graphql_request(
    path: &str,
    req_headers: &[(String, String)],
    req_body: &[u8],
) -> (Vec<GraphqlOperationInfo>, bool) {
    let req_ct = content_type(req_headers);
    if !req_body.is_empty() {
        if let Some(val) = parse_json_body(req_ct, req_body) {
            match val {
                Value::Object(ref map) => {
                    if let Some(op) = info_from_envelope_map(map) {
                        return (vec![op], false);
                    }
                }
                Value::Array(ref arr) => {
                    let ops: Vec<GraphqlOperationInfo> = arr
                        .iter()
                        .filter_map(|item| item.as_object().and_then(info_from_envelope_map))
                        .collect();
                    if !ops.is_empty() {
                        return (ops, true);
                    }
                }
                _ => {}
            }
        } else if req_ct.is_some_and(|ct| ct.to_ascii_lowercase().contains("application/graphql"))
            && let Ok(text) = std::str::from_utf8(req_body)
            && let Some(op) = build_operation_info(Some(text), None, None)
        {
            return (vec![op], false);
        }
    }

    if let Some((_, raw_q)) = path.split_once('?')
        && (raw_q.contains('%')
            || contains_ascii_ignore_case(raw_q, "query")
            || contains_ascii_ignore_case(raw_q, "operationName"))
    {
        let pairs = query_pairs(path);
        let q = pairs
            .iter()
            .find(|(k, _)| k == "query")
            .map(|(_, v)| v.as_str());
        let op = pairs
            .iter()
            .find(|(k, _)| k == "operationName")
            .map(|(_, v)| v.as_str());
        let vars_val = pairs
            .iter()
            .find(|(k, _)| k == "variables")
            .and_then(|(_, v)| serde_json::from_str::<Value>(v).ok());
        let vars_map = vars_val.as_ref().and_then(Value::as_object);
        if let Some(info) = build_operation_info(q, op, vars_map) {
            return (vec![info], false);
        }
    }
    (Vec::new(), false)
}

/// Fast path extracting GraphQL operation kind(s) (`query`, `mutation`, `subscription`) for session filters.
pub fn graphql_operation_kinds(path: &str, req_body: &[u8]) -> Vec<GraphqlOpKind> {
    let has_body_hint = !req_body.is_empty()
        && (memchr::memmem::find(req_body, b"query").is_some()
            || memchr::memmem::find(req_body, b"mutation").is_some()
            || memchr::memmem::find(req_body, b"subscription").is_some()
            || memchr::memmem::find(req_body, b"operationName").is_some());
    let has_query_hint = path.split_once('?').is_some_and(|(_, raw)| {
        raw.contains('%')
            || contains_ascii_ignore_case(raw, "query")
            || contains_ascii_ignore_case(raw, "operationName")
    });
    if !has_body_hint && !has_query_hint {
        return Vec::new();
    }
    let ct_hint = if has_body_hint
        && let Ok(text) = std::str::from_utf8(req_body)
        && !text.trim_start().starts_with(['{', '['])
    {
        vec![("Content-Type".into(), "application/graphql".into())]
    } else {
        Vec::new()
    };
    let (ops, _) = inspect_graphql_request(path, &ct_hint, req_body);
    let mut kinds = Vec::new();
    for op in ops {
        if !kinds.contains(&op.kind) {
            kinds.push(op.kind);
        }
    }
    kinds
}

/// Inspects a full `Flow` for GraphQL request AST/variables and `__schema` introspection summary.
pub fn inspect_graphql_flow(flow: &Flow) -> Option<GraphqlInspection> {
    let (operations, is_batch) =
        inspect_graphql_request(&flow.path, &flow.request_headers, &flow.request_body);
    let introspection = parse_introspection_response(&flow.response_headers, &flow.response_body);
    let out = GraphqlInspection {
        operations,
        is_batch,
        introspection,
    };
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Direction, FlowDraft, Protocol, Session};
    use serde_json::json;

    #[test]
    fn analyzes_mutation_variables_defaults_runtime_and_fragment_selections() {
        let query = r#"
            # fetch user and order
            query UnusedOp { ok }
            mutation CreateOrder($input: OrderInput!, $limit: Int = 10, $tags: [String!]) {
                placed: createOrder(input: $input) {
                    ...OrderFields
                    customer { id email }
                }
                auditLog @include(if: true) { id actor }
            }
            fragment OrderFields on Order {
                orderId
                total
            }
        "#;
        let payload = json!({
            "operationName": "CreateOrder",
            "query": query,
            "variables": {
                "input": { "sku": "PRO-1", "qty": 2 },
                "tags": ["fast"]
            }
        });
        let (ops, is_batch) = inspect_graphql_request(
            "/graphql",
            &[("Content-Type".into(), "application/json".into())],
            payload.to_string().as_bytes(),
        );
        assert!(!is_batch);
        assert_eq!(ops.len(), 1);
        let op = &ops[0];
        assert_eq!(op.kind, GraphqlOpKind::Mutation);
        assert_eq!(op.effective_name, "CreateOrder");
        assert_eq!(op.variables.len(), 3);
        assert_eq!(op.variables[0].name, "input");
        assert_eq!(op.variables[0].var_type, "OrderInput!");
        assert_eq!(
            op.variables[0].runtime_value.as_deref(),
            Some(r#"{"sku":"PRO-1","qty":2}"#)
        );
        assert_eq!(op.variables[1].name, "limit");
        assert_eq!(op.variables[1].var_type, "Int");
        assert_eq!(op.variables[1].default_value.as_deref(), Some("10"));
        assert_eq!(op.variables[1].runtime_value, None);
        assert_eq!(op.variables[2].var_type, "[String!]");

        assert_eq!(op.selections[0].name, "placed: createOrder");
        assert_eq!(
            op.selections[0].children,
            vec!["orderId", "total", "customer"]
        );
        assert_eq!(op.selections[1].name, "auditLog");
        assert_eq!(op.selections[1].children, vec!["id", "actor"]);
    }

    #[test]
    fn analyzes_batch_subscription_get_query_and_shorthand_kinds() {
        let batch = json!([
            { "query": "{ viewer { id profile { avatar } } }" },
            {
                "query": "subscription OnOrderUpdate($id: ID!) { orderUpdated(id: $id) { status } }",
                "variables": { "id": "ord_9" }
            }
        ]);
        let raw = batch.to_string();
        let (ops, is_batch) = inspect_graphql_request("/graphql", &[], raw.as_bytes());
        assert!(is_batch);
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0].kind, GraphqlOpKind::Query);
        assert_eq!(ops[0].effective_name, "anonymous");
        assert_eq!(ops[0].selections[0].children, vec!["id", "profile"]);
        assert_eq!(ops[1].kind, GraphqlOpKind::Subscription);
        assert_eq!(ops[1].effective_name, "OnOrderUpdate");
        assert_eq!(
            ops[1].variables[0].runtime_value.as_deref(),
            Some("\"ord_9\"")
        );

        let kinds = graphql_operation_kinds("/graphql", raw.as_bytes());
        assert_eq!(
            kinds,
            vec![GraphqlOpKind::Query, GraphqlOpKind::Subscription]
        );

        let get_path = "/graphql?query=query%20Ping%20%7B%20health%20%7D&operationName=Ping";
        let (get_ops, _) = inspect_graphql_request(get_path, &[], b"");
        assert_eq!(get_ops.len(), 1);
        assert_eq!(get_ops[0].effective_name, "Ping");
        assert_eq!(
            graphql_operation_kinds(get_path, b""),
            vec![GraphqlOpKind::Query]
        );
    }

    #[test]
    fn parses_introspection_schema_summary_and_full_flow_summary() {
        let intro_resp = json!({
            "data": {
                "__schema": {
                    "queryType": { "name": "Query" },
                    "mutationType": { "name": "Mutation" },
                    "subscriptionType": { "name": "Subscription" },
                    "types": [
                        { "kind": "OBJECT", "name": "__Schema", "fields": [{ "name": "types" }] },
                        { "kind": "SCALAR", "name": "String" },
                        { "kind": "OBJECT", "name": "Query", "fields": [{ "name": "me" }, { "name": "orders" }] },
                        { "kind": "OBJECT", "name": "Mutation", "fields": [{ "name": "createOrder" }] },
                        { "kind": "OBJECT", "name": "Subscription", "fields": [{ "name": "orderUpdated" }] },
                        { "kind": "OBJECT", "name": "Order", "fields": [{ "name": "id" }, { "name": "total" }] },
                        { "kind": "INPUT_OBJECT", "name": "OrderInput", "inputFields": [{ "name": "sku" }] },
                        { "kind": "ENUM", "name": "OrderStatus", "enumValues": [{ "name": "PAID" }] }
                    ]
                }
            }
        });
        let mut s = Session::default();
        let id = s.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/graphql".into(),
            url: "https://api.vicanso.dev/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        s.append_body(
            id,
            Direction::Request,
            br#"{"operationName":"IntrospectionQuery","query":"query IntrospectionQuery { __schema { queryType { name } } }"}"#,
        );
        s.set_response(
            id,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        s.append_body(id, Direction::Response, intro_resp.to_string().as_bytes());
        let flow = s.get(id).unwrap();
        let inspected = inspect_graphql_flow(flow).expect("graphql inspection");
        let schema = inspected
            .introspection
            .as_ref()
            .expect("introspection summary");
        assert_eq!(schema.query_fields, vec!["me", "orders"]);
        assert_eq!(schema.mutation_fields, vec!["createOrder"]);
        assert_eq!(schema.subscription_fields, vec!["orderUpdated"]);
        assert_eq!(schema.total_types, 3);
        assert_eq!(schema.custom_types[0].name, "Order");
        assert_eq!(schema.custom_types[1].kind, "INPUT_OBJECT");
        assert_eq!(schema.custom_types[2].kind, "ENUM");

        let text = inspected.format_summary(Lang::En);
        assert!(text.contains("IntrospectionQuery"));
        assert!(text.contains("__schema (3 domain types)"));
        assert!(text.contains("[OBJECT] Order: id, total"));
    }
}
