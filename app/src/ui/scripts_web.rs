//! Browser-console (`/api/scripts`) async HTTP client for `wasm32` targets.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use serde::{Deserialize, de::DeserializeOwned};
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

#[derive(Deserialize)]
struct CatalogPayload {
    init_status: ScriptInitStatus,
    scripts: Vec<ScriptEntry>,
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
    hub.apply_scripts_snapshot(&json!({ "scripts": entries }));
}

fn extract_error(raw: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| fallback.to_string())
}

async fn fetch_json<T: DeserializeOwned>(req: nsh_core::prelude::HttpRequest) -> Result<T, String> {
    let resp = nsh_core::prelude::fetch(req)
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text();
    if !resp.ok() {
        return Err(extract_error(&text, &format!("HTTP {}", resp.head.status)));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

async fn post_scripts<T: DeserializeOwned>(body: Value) -> Result<T, String> {
    let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    fetch_json(
        nsh_core::prelude::HttpRequest::post("api/scripts", bytes)
            .header("content-type", "application/json"),
    )
    .await
}

async fn post_catalog(body: Value) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    let reply: CatalogPayload = post_scripts(body).await?;
    Ok((reply.init_status, reply.scripts))
}

pub(super) async fn fetch_scripts() -> Result<ScriptsPayload, String> {
    fetch_json(nsh_core::prelude::HttpRequest::get("api/scripts")).await
}

pub(super) async fn init_scripts_dir() -> Result<ScriptInitStatus, String> {
    let val: Value = post_scripts(json!({ "op": "init" })).await?;
    serde_json::from_value(val.get("init_status").cloned().unwrap_or(Value::Null))
        .map_err(|e| e.to_string())
}

pub(super) async fn validate_script(source: &str) -> Result<ScriptValidationResult, String> {
    post_scripts(json!({ "op": "validate", "source": source })).await
}

pub(super) async fn save_script(req: SaveScriptWebReq<'_>) -> Result<SaveScriptPayload, String> {
    post_scripts(json!({
        "op": "save",
        "id": req.id,
        "prev_id": req.prev_id,
        "file_name": req.file_name,
        "enabled": req.enabled,
        "vars": req.vars,
        "source": req.source,
    }))
    .await
}

pub(super) async fn toggle_script(
    id: &str,
    enabled: bool,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    post_catalog(json!({ "op": "toggle", "id": id, "enabled": enabled })).await
}

pub(super) async fn delete_script(
    id: &str,
    file_name: &str,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    post_catalog(json!({
        "op": "delete",
        "id": id,
        "file_name": file_name,
        "delete_file": true,
    }))
    .await
}

pub(super) async fn reset_circuit(
    file_name: &str,
) -> Result<(ScriptInitStatus, Vec<ScriptEntry>), String> {
    post_catalog(json!({ "op": "reset_circuit", "file_name": file_name })).await
}

pub(super) async fn run_script(
    id: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<ActionRunModalData, String> {
    let val: Value = post_scripts(json!({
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
