//! Browser-console (`/api/hooks`) async HTTP client for `wasm32` targets.

#[allow(unused_imports)]
use super::*;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::hook_spec::{HookInitStatus, HookValidationResult, ScriptHookConfig, ScriptHookEntry};

#[derive(Deserialize)]
pub(super) struct HooksPayload {
    pub(super) init_status: HookInitStatus,
    pub(super) hooks: Vec<ScriptHookEntry>,
}

#[derive(Deserialize)]
pub(super) struct SavePayload {
    pub(super) init_status: HookInitStatus,
    pub(super) hooks: Vec<ScriptHookEntry>,
    pub(super) validation: Option<HookValidationResult>,
}

pub(super) fn sync_web_hub_hooks(hub: &crate::proxy::Hub, entries: &[ScriptHookEntry]) {
    let configs: Vec<ScriptHookConfig> = entries
        .iter()
        .filter(|e| e.configured)
        .map(|e| ScriptHookConfig {
            id: e.id.clone(),
            name: e.name.clone(),
            script: e.file_name.clone(),
            stages: e.stages.clone(),
            timeout_ms: e.timeout_ms,
            vars: e.vars.clone(),
        })
        .collect();
    hub.set_script_hooks(&configs);
}

fn extract_error(raw: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| fallback.to_string())
}

async fn post_hooks(body: Value) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let req = nsh_core::prelude::HttpRequest::post("api/hooks", bytes)
        .header("content-type", "application/json");
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())
}

pub(super) async fn fetch_hooks() -> Result<HooksPayload, String> {
    let req = nsh_core::prelude::HttpRequest::get("api/hooks");
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str::<HooksPayload>(&text).map_err(|e| e.to_string())
}

pub(super) async fn init_hooks() -> Result<HookInitStatus, String> {
    let val = post_hooks(json!({ "op": "init" })).await?;
    serde_json::from_value(val.get("init_status").cloned().unwrap_or(Value::Null))
        .map_err(|e| e.to_string())
}

pub(super) async fn validate_hook(source: &str) -> Result<HookValidationResult, String> {
    let val = post_hooks(json!({ "op": "validate", "source": source })).await?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

pub(super) async fn save_hook(
    cfg: &ScriptHookConfig,
    prev_id: Option<&str>,
    source: &str,
) -> Result<SavePayload, String> {
    let val = post_hooks(json!({
        "op": "save",
        "id": cfg.id,
        "prev_id": prev_id,
        "name": cfg.name,
        "file_name": cfg.script,
        "stages": cfg.stages,
        "timeout_ms": cfg.timeout_ms,
        "vars": cfg.vars,
        "source": source,
    }))
    .await?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

pub(super) async fn delete_hook(
    id: &str,
    file_name: &str,
) -> Result<(HookInitStatus, Vec<ScriptHookEntry>), String> {
    let val = post_hooks(json!({
        "op": "delete",
        "id": id,
        "file_name": file_name,
        "delete_file": true,
    }))
    .await?;
    let status: HookInitStatus =
        serde_json::from_value(val.get("init_status").cloned().unwrap_or(Value::Null))
            .map_err(|e| e.to_string())?;
    let hooks: Vec<ScriptHookEntry> =
        serde_json::from_value(val.get("hooks").cloned().unwrap_or(Value::Null))
            .map_err(|e| e.to_string())?;
    Ok((status, hooks))
}

pub(super) async fn reset_circuit(file_name: &str) -> Result<Vec<ScriptHookEntry>, String> {
    let val = post_hooks(json!({ "op": "reset_circuit", "file_name": file_name })).await?;
    serde_json::from_value(val.get("hooks").cloned().unwrap_or(Value::Null))
        .map_err(|e| e.to_string())
}

pub(super) async fn run_hook(
    id: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<HookRunModalData, String> {
    let val = post_hooks(json!({
        "op": "run",
        "id": id,
        "filter": filter,
        "selected_id": selected_id,
    }))
    .await?;
    let report = val.get("report").cloned().unwrap_or(Value::Null);
    Ok(HookRunModalData {
        hook_id: report["hook_id"].as_str().unwrap_or(id).to_string(),
        summary: report["summary"].as_str().unwrap_or("").to_string(),
        cards: serde_json::from_value(report["cards"].clone()).unwrap_or_default(),
        duration_ms: report["duration_ms"].as_u64().unwrap_or(0),
    })
}
