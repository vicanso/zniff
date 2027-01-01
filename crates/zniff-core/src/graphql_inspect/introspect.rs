use serde_json::Value;

use super::{GraphqlIntrospectionSummary, GraphqlIntrospectionType};
use crate::present::body_fmt::parse_json_body;
use crate::present::content_type;

const MAX_INTROSPECTION_TYPES: usize = 128;

fn collect_named_strings(arr: Option<&Vec<Value>>) -> Vec<String> {
    arr.into_iter()
        .flatten()
        .filter_map(|item| item.get("name").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn is_builtin_scalar(name: &str) -> bool {
    matches!(name, "String" | "Int" | "Float" | "Boolean" | "ID")
}

/// Parses a `__schema` GraphQL Introspection JSON response into root fields and custom domain types.
pub fn parse_introspection_response(
    res_headers: &[(String, String)],
    res_body: &[u8],
) -> Option<GraphqlIntrospectionSummary> {
    memchr::memmem::find(res_body, b"__schema")?;
    let val = parse_json_body(content_type(res_headers), res_body)?;
    let schema = val
        .get("data")
        .and_then(|d| d.get("__schema"))
        .or_else(|| val.get("__schema"))?
        .as_object()?;

    let query_type = schema
        .get("queryType")
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mutation_type = schema
        .get("mutationType")
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let subscription_type = schema
        .get("subscriptionType")
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let types_arr = schema.get("types").and_then(Value::as_array)?;
    let mut query_fields = Vec::new();
    let mut mutation_fields = Vec::new();
    let mut subscription_fields = Vec::new();
    let mut custom_types = Vec::new();
    let mut total_types = 0usize;

    for ty in types_arr {
        let Some(name) = ty.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.starts_with("__") {
            continue;
        }
        let kind = ty
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("OBJECT")
            .to_string();
        let fields = collect_named_strings(ty.get("fields").and_then(Value::as_array))
            .into_iter()
            .chain(collect_named_strings(
                ty.get("inputFields").and_then(Value::as_array),
            ))
            .chain(collect_named_strings(
                ty.get("enumValues").and_then(Value::as_array),
            ))
            .chain(collect_named_strings(
                ty.get("possibleTypes").and_then(Value::as_array),
            ))
            .collect::<Vec<_>>();

        if Some(name) == query_type.as_deref() {
            query_fields = fields;
            continue;
        }
        if Some(name) == mutation_type.as_deref() {
            mutation_fields = fields;
            continue;
        }
        if Some(name) == subscription_type.as_deref() {
            subscription_fields = fields;
            continue;
        }
        if is_builtin_scalar(name) {
            continue;
        }
        total_types += 1;
        if custom_types.len() < MAX_INTROSPECTION_TYPES {
            custom_types.push(GraphqlIntrospectionType {
                name: name.to_string(),
                kind,
                fields,
            });
        }
    }

    Some(GraphqlIntrospectionSummary {
        query_type,
        mutation_type,
        subscription_type,
        query_fields,
        mutation_fields,
        subscription_fields,
        custom_types,
        total_types,
    })
}
