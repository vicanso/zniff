//! Browser-console (`/api/scripts`) async HTTP client for `wasm32` targets.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::script_spec::{
    ScriptActionReport, ScriptEntry, ScriptInitStatus, ScriptValidationResult,
};

#[derive(Deserialize)]
pub(super) struct ScriptsPayload {
    pub(super) init_status: ScriptInitStatus,
    pub(super) scripts: Vec<ScriptEntry>,
    #[serde(default)]
    pub(super) default_template: String,
}

#[derive(Deserialize)]
pub(super) struct SaveScriptPayload {
    pub(super) init_status: ScriptInitStatus,
    pub(super) scripts: Vec<ScriptEntry>,
    pub(super) validation: Option<ScriptValidationResult>,
}

pub(super) struct SaveScriptWebReq<'a> {
    pub(super) id: &'a str,
    pub(super) prev_id: Option<&'a str>,
    pub(super) file_name: &'a str,
    pub(super) enabled: bool,
    pub(super) vars: &'a BTreeMap<String, String>,
    pub(super) source: &'a str,
}

pub(super) fn sync_web_hub_scripts(hub: &crate::proxy::Hub, entries: &[ScriptEntry]) {
    let value = json!({ "scripts": entries });
    hub.apply_scripts_snapshot(&value);
}

fn extract_error(raw: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| fallback.to_string())
}

async fn post_scripts(body: Value) -> Result<Value, String> {
    let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let req = nsh_core::prelude::HttpRequest::post("api/scripts", bytes)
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

pub(super) async fn fetch_scripts() -> Result<ScriptsPayload, String> {
    let req = nsh_core::prelude::HttpRequest::get("api/scripts");
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str::<ScriptsPayload>(&text).map_err(|e| e.to_string())
}

pub(super) async fn init_scripts_dir() -> Result<ScriptInitStatus, String> {
    let val = post_scripts(json!({ "op": "init" })).await?;
    serde_json::from_value(val.get("init_status").cloned().unwrap_or(Value::Null))
        .map_err(|e| e.to_string())
}

pub(super) async fn validate_script(source: &str) -> Result<ScriptValidationResult, String> {
    let val = post_scripts(json!({ "op": "validate", "source": source })).await?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

pub(super) async fn save_script(req: SaveScriptWebReq<'_>) -> Result<SaveScriptPayload, String> {
    let val = post_scripts(json!({
        "op": "save",
        "id": req.id,
        "prev_id": req.prev_id,
        "file_name": req.file_name,
        "enabled": req.enabled,
        "vars": req.vars,
        "source": req.source,
    }))
    .await?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

pub(super) async fn toggle_script(
    id: &str,
    enabled: bool,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    let val = post_scripts(json!({
        "op": "toggle",
        "id": id,
        "enabled": enabled,
    }))
    .await?;
    parse_status_and_scripts(&val)
}

pub(super) async fn delete_script(
    id: &str,
    file_name: &str,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    let val = post_scripts(json!({
        "op": "delete",
        "id": id,
        "file_name": file_name,
        "delete_file": true,
    }))
    .await?;
    parse_status_and_scripts(&val)
}

pub(super) async fn reset_circuit(
    file_name: &str,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    let val = post_scripts(json!({
        "op": "reset_circuit",
        "file_name": file_name,
    }))
    .await?;
    parse_status_and_scripts(&val)
}

pub(super) async fn run_script(
    id: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<ActionRunModalData, String> {
    let val = post_scripts(json!({
        "op": "run",
        "id": id,
        "filter": filter,
        "selected_id": selected_id,
    }))
    .await?;
    let report: ScriptActionReport =
        serde_json::from_value(val.get("report").cloned().unwrap_or(Value::Null))
            .map_err(|e| e.to_string())?;
    Ok(ActionRunModalData::from(report))
}

fn parse_status_and_scripts(val: &Value) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    let status: ScriptInitStatus =
        serde_json::from_value(val.get("init_status").cloned().unwrap_or(Value::Null))
            .map_err(|e| e.to_string())?;
    let scripts: Vec<ScriptEntry> =
        serde_json::from_value(val.get("scripts").cloned().unwrap_or(Value::Null))
            .map_err(|e| e.to_string())?;
    Ok((status, scripts))
}
