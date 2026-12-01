//! Web console `/api/hooks` HTTP endpoints for managing `<data_dir>/hooks`
//! initialization status, script entries, QuickJS validation, and `onRun` triggers.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::hook_runtime::{ensure_hook_types, eval_run_hook_async};
use crate::hook_spec::{
    DEFAULT_HOOK_TIMEOUT_MS, HookStage, ScriptHookConfig, default_script_hook_template,
    remove_script_hook_config, sanitize_hook_id, sanitize_hook_script_file, sanitize_script_hooks,
    sync_stages_with_exports, upsert_script_hook_config,
};
use crate::hook_store::{
    delete_script_hook_file, inspect_hook_init_status, list_script_hook_entries,
    reset_hook_circuit_for_file, save_script_hook_file, validate_script_hook_source,
};
use crate::proxy::Hub;

/// Request context extracted from `web::Slot` for `/api/hooks` handlers.
pub(crate) struct WebHooksCtx {
    pub(crate) dir: PathBuf,
    pub(crate) hub: Arc<Hub>,
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) dev_mode: bool,
}

// TEMP(M1->M4 bridge): persist into `[[scripts]]` until `/api/scripts` lands in M4.
fn persist_script_hooks(ctx: &WebHooksCtx, next: Vec<ScriptHookConfig>) {
    let scripts = crate::hook_spec::to_script_configs(&next);
    if let Some(dir) = ctx.config_dir.as_ref()
        && let Err(err) = crate::config::update_mode(dir, ctx.dev_mode, move |cfg| {
            cfg.scripts = scripts;
        })
    {
        eprintln!("zniff: config save failed: {err}");
    }
}

fn hooks_snapshot_payload(ctx: &WebHooksCtx) -> Value {
    let configured = ctx.hub.script_hooks();
    json!({
        "init_status": inspect_hook_init_status(&ctx.dir),
        "hooks": list_script_hook_entries(&ctx.dir, &configured),
        "default_template": default_script_hook_template("custom-hook"),
    })
}

/// Handles `GET /api/hooks` by returning directory status, merged hook entries, and starter template.
pub(crate) fn web_hooks_get(ctx: WebHooksCtx) -> (u16, &'static str, Value) {
    (200, "OK", hooks_snapshot_payload(&ctx))
}

/// Handles `POST /api/hooks` mutations (`init`, `validate`, `save`, `delete`, `reset_circuit`, `run`).
pub(crate) async fn web_hooks_post(ctx: WebHooksCtx, value: Value) -> (u16, &'static str, Value) {
    let op = value.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "init" => handle_init_op(&ctx),
        "validate" => handle_validate_op(&value).await,
        "save" => handle_save_op(&ctx, &value).await,
        "delete" => handle_delete_op(&ctx, &value),
        "reset_circuit" => handle_reset_circuit_op(&ctx, &value),
        "run" => handle_run_op(&ctx, &value).await,
        _ => (
            400,
            "Bad Request",
            json!({ "error": "unknown /api/hooks op" }),
        ),
    }
}

fn handle_init_op(ctx: &WebHooksCtx) -> (u16, &'static str, Value) {
    if let Err(err) = ensure_hook_types(&ctx.dir) {
        return (
            500,
            "Internal Server Error",
            json!({ "error": err.to_string() }),
        );
    }
    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_hook_init_status(&ctx.dir),
        }),
    )
}

async fn handle_validate_op(value: &Value) -> (u16, &'static str, Value) {
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match tokio::task::spawn_blocking(move || validate_script_hook_source(&source)).await {
        Ok(validation) => (200, "OK", json!(validation)),
        Err(err) => (
            500,
            "Internal Server Error",
            json!({ "error": format!("validation task failed: {err}") }),
        ),
    }
}

struct SaveHookArgs {
    id: String,
    prev_id: Option<String>,
    name: String,
    stages: Vec<HookStage>,
    timeout_ms: u64,
    vars: BTreeMap<String, String>,
    source: String,
    requested_file: String,
}

fn parse_save_args(value: &Value) -> std::result::Result<SaveHookArgs, (u16, &'static str, Value)> {
    let raw_id = value.get("id").and_then(Value::as_str).unwrap_or("");
    let id =
        sanitize_hook_id(raw_id).map_err(|err| (400, "Bad Request", json!({ "error": err })))?;
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if source.trim().is_empty() {
        return Err((
            400,
            "Bad Request",
            json!({ "error": "hook script is empty" }),
        ));
    }
    let prev_id = value
        .get("prev_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    Ok(SaveHookArgs {
        id,
        prev_id,
        name,
        stages: value
            .get("stages")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
        timeout_ms: value
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_HOOK_TIMEOUT_MS),
        vars: value
            .get("vars")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
        source,
        requested_file: value
            .get("file_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

async fn handle_save_op(ctx: &WebHooksCtx, value: &Value) -> (u16, &'static str, Value) {
    let args = match parse_save_args(value) {
        Ok(args) => args,
        Err(reply) => return reply,
    };
    let src_check = args.source.clone();
    let validation =
        match tokio::task::spawn_blocking(move || validate_script_hook_source(&src_check)).await {
            Ok(v) => v,
            Err(err) => {
                return (
                    500,
                    "Internal Server Error",
                    json!({ "error": format!("validation task failed: {err}") }),
                );
            }
        };
    if !validation.ok {
        return (
            400,
            "Bad Request",
            json!({
                "error": validation.error.clone().unwrap_or_else(|| "script validation failed".into()),
                "validation": validation,
            }),
        );
    }

    let current = ctx.hub.script_hooks();
    let prev_file = args.prev_id.as_deref().and_then(|old| {
        current
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(old))
            .map(|c| c.script.clone())
    });
    let is_ts = (args.requested_file.ends_with(".ts") && !args.requested_file.ends_with(".tsx"))
        || prev_file.as_deref().is_some_and(|f| f.ends_with(".ts"));
    let target_file = format!("{}.{}", args.id, if is_ts { "ts" } else { "tsx" });
    if let Err(err) = save_script_hook_file(&ctx.dir, &target_file, &args.source) {
        return (400, "Bad Request", json!({ "error": err }));
    }

    let synced_stages = sync_stages_with_exports(&args.stages, &validation.exported_stages);
    let next = upsert_script_hook_config(
        &current,
        ScriptHookConfig {
            id: args.id,
            name: args.name,
            script: target_file.clone(),
            stages: synced_stages,
            timeout_ms: args.timeout_ms,
            vars: args.vars,
        },
        args.prev_id.as_deref(),
    );
    if let Some(old_file) = prev_file
        && !old_file.eq_ignore_ascii_case(&target_file)
        && !next
            .iter()
            .any(|c| c.script.eq_ignore_ascii_case(&old_file))
    {
        let _ = delete_script_hook_file(&ctx.dir, &old_file);
    }
    ctx.hub.set_script_hooks(&next);
    persist_script_hooks(ctx, sanitize_script_hooks(next));

    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_hook_init_status(&ctx.dir),
            "hooks": list_script_hook_entries(&ctx.dir, &ctx.hub.script_hooks()),
            "validation": validation,
        }),
    )
}

fn handle_delete_op(ctx: &WebHooksCtx, value: &Value) -> (u16, &'static str, Value) {
    let raw_id = value.get("id").and_then(Value::as_str).unwrap_or("");
    let clean_id = match sanitize_hook_id(raw_id) {
        Ok(id) => id,
        Err(err) => return (400, "Bad Request", json!({ "error": err })),
    };
    let delete_file = value
        .get("delete_file")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let current = ctx.hub.script_hooks();
    let target_file = value
        .get("file_name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            current
                .iter()
                .find(|c| c.id.eq_ignore_ascii_case(&clean_id))
                .map(|c| c.script.clone())
        })
        .unwrap_or_else(|| format!("{clean_id}.tsx"));
    let next = remove_script_hook_config(&current, &clean_id);
    if delete_file && let Err(err) = delete_script_hook_file(&ctx.dir, &target_file) {
        return (400, "Bad Request", json!({ "error": err }));
    }
    ctx.hub.set_script_hooks(&next);
    persist_script_hooks(ctx, next);
    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_hook_init_status(&ctx.dir),
            "hooks": list_script_hook_entries(&ctx.dir, &ctx.hub.script_hooks()),
        }),
    )
}

fn handle_reset_circuit_op(ctx: &WebHooksCtx, value: &Value) -> (u16, &'static str, Value) {
    let raw_file = value
        .get("file_name")
        .and_then(Value::as_str)
        .or_else(|| value.get("id").and_then(Value::as_str))
        .unwrap_or("");
    let Ok(clean_file) = sanitize_hook_script_file(raw_file) else {
        return (
            400,
            "Bad Request",
            json!({ "error": "invalid hook script name" }),
        );
    };
    if let Err(err) = reset_hook_circuit_for_file(&ctx.dir, &clean_file) {
        return (400, "Bad Request", json!({ "error": err }));
    }
    (
        200,
        "OK",
        json!({
            "ok": true,
            "hooks": list_script_hook_entries(&ctx.dir, &ctx.hub.script_hooks()),
        }),
    )
}

async fn handle_run_op(ctx: &WebHooksCtx, value: &Value) -> (u16, &'static str, Value) {
    let id = value.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if id.is_empty() {
        return (400, "Bad Request", json!({ "error": "missing hook id" }));
    }
    let filter = value
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let selected_id = value.get("selected_id").and_then(Value::as_u64);
    let configured = ctx.hub.script_hooks();
    match eval_run_hook_async(
        &ctx.dir,
        &configured,
        ctx.hub.hook_session_host(),
        id,
        &filter,
        selected_id,
    )
    .await
    {
        Ok(report) => (
            200,
            "OK",
            json!({
                "ok": true,
                "report": {
                    "hook_id": report.hook_id,
                    "summary": report.summary,
                    "cards": report.cards,
                    "duration_ms": report.duration_ms,
                }
            }),
        ),
        Err(err) => (400, "Bad Request", json!({ "error": err })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn reserve_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    async fn exchange(addr: SocketAddr, req: &str) -> (u16, String) {
        let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.unwrap();
        let raw = String::from_utf8_lossy(&buf).into_owned();
        let status = raw
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, raw)
    }

    fn body_of(raw: &str) -> &str {
        raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
    }

    async fn post_json(addr: SocketAddr, path: &str, body: &Value) -> (u16, Value) {
        let text = body.to_string();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        let (status, raw) = exchange(addr, &req).await;
        let val = serde_json::from_str(body_of(&raw)).unwrap_or(Value::Null);
        (status, val)
    }

    #[tokio::test]
    async fn web_hooks_api_init_validate_save_and_delete_roundtrip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "zniff-web-hooks-api-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = Arc::new(Hub::new(ca).unwrap());
        let server = crate::web::WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
        )
        .unwrap();
        let addr = server.addr();

        // Starts uninitialized.
        let (status, raw) = exchange(
            addr,
            "GET /api/hooks HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let listed: Value = serde_json::from_str(body_of(&raw)).unwrap();
        assert_eq!(listed["init_status"]["dir_exists"], json!(false));
        assert_eq!(listed["init_status"]["dts_exists"], json!(false));

        // Explicit init flips status.
        let (status, init_res) = post_json(addr, "/api/hooks", &json!({ "op": "init" })).await;
        assert_eq!(status, 200, "{init_res}");
        assert_eq!(init_res["init_status"]["dir_exists"], json!(true));
        assert_eq!(init_res["init_status"]["dts_up_to_date"], json!(true));

        // Validate catches errors cleanly and reports stages on success.
        let (status, bad_val) = post_json(
            addr,
            "/api/hooks",
            &json!({ "op": "validate", "source": "export function broken(" }),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(bad_val["ok"], json!(false));

        let starter = default_script_hook_template("orders");
        let (status, good_val) = post_json(
            addr,
            "/api/hooks",
            &json!({ "op": "validate", "source": starter }),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(good_val["ok"], json!(true));

        // Save creates file and updates Hub config.
        let (status, saved) = post_json(
            addr,
            "/api/hooks",
            &json!({
                "op": "save",
                "id": "orders",
                "name": "Orders",
                "stages": ["request", "preview"],
                "timeout_ms": 80,
                "vars": { "env": "qa" },
                "source": starter,
            }),
        )
        .await;
        assert_eq!(status, 200, "{saved}");
        assert_eq!(saved["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(hub.script_hooks().len(), 1);

        // Saving a preview-only script with stale ["request", "preview"] stages syncs to ["preview"].
        let (status, preview_saved) = post_json(
            addr,
            "/api/hooks",
            &json!({
                "op": "save",
                "id": "orders",
                "prev_id": "orders",
                "name": "Orders",
                "stages": ["request", "preview"],
                "timeout_ms": 80,
                "vars": { "env": "qa" },
                "source": "export function onPreview() { return {}; }",
            }),
        )
        .await;
        assert_eq!(status, 200, "{preview_saved}");
        assert_eq!(preview_saved["hooks"][0]["stages"], json!(["preview"]));
        assert_eq!(hub.script_hooks()[0].stages, vec![HookStage::Preview]);

        // Delete removes config + file.
        let (status, deleted) = post_json(
            addr,
            "/api/hooks",
            &json!({ "op": "delete", "id": "orders", "delete_file": true }),
        )
        .await;
        assert_eq!(status, 200, "{deleted}");
        assert!(deleted["hooks"].as_array().unwrap().is_empty());
        assert!(hub.script_hooks().is_empty());

        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
