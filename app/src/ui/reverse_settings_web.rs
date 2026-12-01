//! Browser-console (`/api/reverse`) async HTTP client for `wasm32` targets.

#[allow(unused_imports)]
use super::*;

use serde_json::Value;

use crate::reverse_proxy::ReverseRuntimeStatus;

fn extract_error(raw: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| fallback.to_string())
}

pub(super) async fn fetch_reverse_status() -> Result<ReverseRuntimeStatus, String> {
    let req = nsh_core::prelude::HttpRequest::get("api/reverse");
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str::<ReverseRuntimeStatus>(&text).map_err(|e| e.to_string())
}

pub(super) async fn post_reverse_op(body: Value) -> Result<ReverseRuntimeStatus, String> {
    let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let req = nsh_core::prelude::HttpRequest::post("api/reverse", bytes)
        .header("content-type", "application/json");
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str::<ReverseRuntimeStatus>(&text).map_err(|e| e.to_string())
}
