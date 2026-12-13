//! Web console `/api/scripts` HTTP endpoints for managing `<data_dir>/scripts`
//! initialization status (`legacy_hooks_present`), ADR-0001 metadata/role
//! validation, `[[scripts]]` persistence, toggling, and `onAction` execution.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::proxy::{Hub, HubDesktopExt};
use crate::script_runtime::{ScriptActionRunOpts, eval_action_script_with_opts_async};
use crate::script_spec::{
    ScriptConfig, default_script_template, parse_flow_ids_json, parse_script_vars_json,
    remove_script_config, sanitize_script_file, sanitize_script_id, sanitize_scripts,
    set_script_enabled, upsert_script_config,
};
use crate::script_store::{
    clear_script_metadata_cache_for_dir, delete_script_file, ensure_script_types,
    inspect_script_init_status, list_script_entries, reset_script_circuit_for_file,
    save_script_file, scripts_dir, validate_script_source,
};

/// Request context extracted from `web::Slot` for `/api/scripts` handlers.
pub(crate) struct WebScriptsCtx {
    pub(crate) dir: PathBuf,
    pub(crate) hub: Arc<Hub>,
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) dev_mode: bool,
}

fn persist_scripts(ctx: &WebScriptsCtx, next: Vec<ScriptConfig>) {
    if let Some(dir) = ctx.config_dir.as_ref()
        && let Err(err) = crate::config::update_mode(dir, ctx.dev_mode, move |cfg| {
            cfg.scripts = next;
        })
    {
        eprintln!("zniff: config save failed: {err}");
    }
}

fn scripts_snapshot_payload(ctx: &WebScriptsCtx) -> Value {
    let configured = ctx.hub.scripts();
    json!({
        "init_status": inspect_script_init_status(&ctx.dir),
        "scripts": list_script_entries(&ctx.dir, &configured),
        "default_template": default_script_template("custom-script"),
    })
}

/// Handles `GET /api/scripts` by returning directory status, merged script entries, and template.
pub(crate) fn web_scripts_get(ctx: WebScriptsCtx) -> (u16, &'static str, Value) {
    (200, "OK", scripts_snapshot_payload(&ctx))
}

/// Handles `POST /api/scripts` mutations (`init`, `validate`, `save`, `toggle`, `delete`, `reset_circuit`, `run`).
pub(crate) async fn web_scripts_post(
    ctx: WebScriptsCtx,
    value: Value,
) -> (u16, &'static str, Value) {
    let op = value.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "init" => handle_init_op(&ctx),
        "validate" => handle_validate_op(&value).await,
        "save" => handle_save_op(&ctx, &value).await,
        "toggle" => handle_toggle_op(&ctx, &value),
        "delete" => handle_delete_op(&ctx, &value),
        "reset_circuit" => handle_reset_circuit_op(&ctx, &value),
        "run" => handle_run_op(&ctx, &value).await,
        _ => (
            400,
            "Bad Request",
            json!({ "error": "unknown /api/scripts op" }),
        ),
    }
}

fn handle_init_op(ctx: &WebScriptsCtx) -> (u16, &'static str, Value) {
    if let Err(err) = ensure_script_types(&ctx.dir) {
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
            "init_status": inspect_script_init_status(&ctx.dir),
        }),
    )
}

async fn handle_validate_op(value: &Value) -> (u16, &'static str, Value) {
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match tokio::task::spawn_blocking(move || validate_script_source(&source)).await {
        Ok(validation) => (200, "OK", json!(validation)),
        Err(err) => (
            500,
            "Internal Server Error",
            json!({ "error": format!("validation task failed: {err}") }),
        ),
    }
}

struct SaveScriptArgs {
    id: String,
    prev_id: Option<String>,
    enabled: Option<bool>,
    vars: BTreeMap<String, String>,
    source: String,
    requested_file: String,
}

fn parse_save_args(
    value: &Value,
) -> std::result::Result<SaveScriptArgs, (u16, &'static str, Value)> {
    let raw_id = value.get("id").and_then(Value::as_str).unwrap_or("");
    let id =
        sanitize_script_id(raw_id).map_err(|err| (400, "Bad Request", json!({ "error": err })))?;
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if source.trim().is_empty() {
        return Err((
            400,
            "Bad Request",
            json!({ "error": "script source is empty" }),
        ));
    }
    let prev_id = value
        .get("prev_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let enabled = match value.get("enabled") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_bool() {
            Some(flag) => Some(flag),
            None => {
                return Err((
                    400,
                    "Bad Request",
                    json!({ "error": "`enabled` must be a boolean" }),
                ));
            }
        },
    };
    let vars = parse_script_vars_json(value.get("vars"))
        .map_err(|err| (400, "Bad Request", json!({ "error": err })))?
        .unwrap_or_default();
    Ok(SaveScriptArgs {
        id,
        prev_id,
        enabled,
        vars,
        source,
        requested_file: value
            .get("file_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

fn existing_script_file(dir: &std::path::Path, id: &str) -> Option<String> {
    let scripts_root = scripts_dir(dir);
    let tsx = format!("{id}.tsx");
    if scripts_root.join(&tsx).is_file() {
        return Some(tsx);
    }
    let ts = format!("{id}.ts");
    if scripts_root.join(&ts).is_file() {
        return Some(ts);
    }
    None
}

async fn handle_save_op(ctx: &WebScriptsCtx, value: &Value) -> (u16, &'static str, Value) {
    let args = match parse_save_args(value) {
        Ok(args) => args,
        Err(reply) => return reply,
    };
    let src_check = args.source.clone();
    let validation =
        match tokio::task::spawn_blocking(move || validate_script_source(&src_check)).await {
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

    let current = ctx.hub.scripts();
    let lookup_id = args.prev_id.as_deref().unwrap_or(&args.id);
    let prev_cfg = current
        .iter()
        .find(|c| c.id.eq_ignore_ascii_case(lookup_id));
    let prev_file = args
        .prev_id
        .as_deref()
        .and_then(|old| existing_script_file(&ctx.dir, old));
    let is_ts = (args.requested_file.ends_with(".ts") && !args.requested_file.ends_with(".tsx"))
        || prev_file.as_deref().is_some_and(|f| f.ends_with(".ts"));
    let target_file = format!("{}.{}", args.id, if is_ts { "ts" } else { "tsx" });
    if let Err(err) = save_script_file(&ctx.dir, &target_file, &args.source) {
        return (400, "Bad Request", json!({ "error": err }));
    }

    let enabled = args
        .enabled
        .unwrap_or_else(|| prev_cfg.is_none_or(|c| c.enabled));
    let next = upsert_script_config(
        &current,
        ScriptConfig {
            id: args.id,
            enabled,
            vars: args.vars,
        },
        args.prev_id.as_deref(),
    );
    if let Some(old_file) = prev_file
        && !old_file.eq_ignore_ascii_case(&target_file)
    {
        let _ = delete_script_file(&ctx.dir, &old_file);
    }
    let clean_next = sanitize_scripts(next);
    ctx.hub.set_scripts(&clean_next);
    persist_scripts(ctx, clean_next);

    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_script_init_status(&ctx.dir),
            "scripts": list_script_entries(&ctx.dir, &ctx.hub.scripts()),
            "validation": validation,
        }),
    )
}

fn handle_toggle_op(ctx: &WebScriptsCtx, value: &Value) -> (u16, &'static str, Value) {
    let raw_id = value.get("id").and_then(Value::as_str).unwrap_or("");
    let clean_id = match sanitize_script_id(raw_id) {
        Ok(id) => id,
        Err(err) => return (400, "Bad Request", json!({ "error": err })),
    };
    let Some(enabled) = value.get("enabled").and_then(Value::as_bool) else {
        return (
            400,
            "Bad Request",
            json!({ "error": "missing boolean `enabled` field" }),
        );
    };
    let current = ctx.hub.scripts();
    let known = current.iter().any(|c| c.id.eq_ignore_ascii_case(&clean_id))
        || existing_script_file(&ctx.dir, &clean_id).is_some();
    if !known {
        return (
            404,
            "Not Found",
            json!({ "error": format!("script `{clean_id}` not found") }),
        );
    }
    let next = set_script_enabled(&current, &clean_id, enabled);
    ctx.hub.set_scripts(&next);
    persist_scripts(ctx, next);
    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_script_init_status(&ctx.dir),
            "scripts": list_script_entries(&ctx.dir, &ctx.hub.scripts()),
        }),
    )
}

fn handle_delete_op(ctx: &WebScriptsCtx, value: &Value) -> (u16, &'static str, Value) {
    let raw_id = value.get("id").and_then(Value::as_str).unwrap_or("");
    let clean_id = match sanitize_script_id(raw_id) {
        Ok(id) => id,
        Err(err) => return (400, "Bad Request", json!({ "error": err })),
    };
    let delete_file = value
        .get("delete_file")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let target_file = match value.get("file_name").and_then(Value::as_str) {
        Some(raw_file) => match sanitize_script_file(raw_file) {
            Ok(f) => f,
            Err(err) => return (400, "Bad Request", json!({ "error": err })),
        },
        None => {
            existing_script_file(&ctx.dir, &clean_id).unwrap_or_else(|| format!("{clean_id}.tsx"))
        }
    };
    let current = ctx.hub.scripts();
    let next = remove_script_config(&current, &clean_id);
    if delete_file && let Err(err) = delete_script_file(&ctx.dir, &target_file) {
        return (400, "Bad Request", json!({ "error": err }));
    }
    ctx.hub.set_scripts(&next);
    persist_scripts(ctx, next);
    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_script_init_status(&ctx.dir),
            "scripts": list_script_entries(&ctx.dir, &ctx.hub.scripts()),
        }),
    )
}

fn handle_reset_circuit_op(ctx: &WebScriptsCtx, value: &Value) -> (u16, &'static str, Value) {
    let clean_file = if let Some(raw_file) = value.get("file_name").and_then(Value::as_str) {
        sanitize_script_file(raw_file)
    } else if let Some(raw_id) = value.get("id").and_then(Value::as_str) {
        sanitize_script_id(raw_id)
            .map(|id| existing_script_file(&ctx.dir, &id).unwrap_or_else(|| format!("{id}.tsx")))
    } else {
        Err("invalid script name".to_string())
    };
    let Ok(clean_file) = clean_file else {
        return (
            400,
            "Bad Request",
            json!({ "error": "invalid script name" }),
        );
    };
    if let Err(err) = reset_script_circuit_for_file(&ctx.dir, &clean_file) {
        return (400, "Bad Request", json!({ "error": err }));
    }
    clear_script_metadata_cache_for_dir(&ctx.dir);
    ctx.hub.bump_preview_rev();
    (
        200,
        "OK",
        json!({
            "ok": true,
            "init_status": inspect_script_init_status(&ctx.dir),
            "scripts": list_script_entries(&ctx.dir, &ctx.hub.scripts()),
        }),
    )
}

async fn handle_run_op(ctx: &WebScriptsCtx, value: &Value) -> (u16, &'static str, Value) {
    let id = value.get("id").and_then(Value::as_str).unwrap_or("").trim();
    if id.is_empty() {
        return (400, "Bad Request", json!({ "error": "missing script id" }));
    }
    let filter = value.get("filter").and_then(Value::as_str).unwrap_or("");
    let selected_id = value.get("selected_id").and_then(Value::as_u64);
    let flow_ids = match parse_flow_ids_json(value.get("flow_ids")) {
        Ok(ids) => ids,
        Err(err) => return (400, "Bad Request", json!({ "error": err })),
    };
    let vars = match parse_script_vars_json(value.get("vars")) {
        Ok(v) => v,
        Err(err) => return (400, "Bad Request", json!({ "error": err })),
    };
    let configured = ctx.hub.scripts();
    match eval_action_script_with_opts_async(
        &ctx.dir,
        &configured,
        ctx.hub.hook_session_host(),
        id,
        ScriptActionRunOpts {
            filter,
            selected_id,
            vars: vars.as_ref(),
            flow_ids: flow_ids.as_deref(),
        },
    )
    .await
    {
        Ok(report) => (200, "OK", json!({ "ok": true, "report": report })),
        Err(err) => (400, "Bad Request", json!({ "error": err })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct TempCleanup(PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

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
    async fn web_scripts_api_init_validate_save_toggle_run_circuit_and_delete_roundtrip() {
        let _gate = crate::script_worker::test_gate::read_permit();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "zniff-web-scripts-api-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempCleanup(dir.clone());

        // Legacy hooks/ stays untouched and surfaces legacy_hooks_present = true.
        let legacy_dir = dir.join("hooks");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(legacy_dir.join("old.tsx"), "// legacy").unwrap();

        let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
        let hub = Arc::new(crate::proxy::new_desktop_hub(ca).unwrap());
        let flow_id = hub.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            request_headers: vec![],
        });
        hub.mark_finished(flow_id);

        let server = crate::web::WebServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&hub),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            reserve_port(),
        )
        .unwrap();
        let addr = server.addr();

        // Starts uninitialized with legacy_hooks_present = true.
        let (status, raw) = exchange(
            addr,
            "GET /api/scripts HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let listed: Value = serde_json::from_str(body_of(&raw)).unwrap();
        assert_eq!(listed["init_status"]["dir_exists"], json!(false));
        assert_eq!(listed["init_status"]["dts_exists"], json!(false));
        assert_eq!(listed["init_status"]["legacy_hooks_present"], json!(true));
        assert!(
            listed["default_template"]
                .as_str()
                .unwrap()
                .contains("ScriptMeta")
        );

        // Explicit init creates scripts/zniff-script.d.ts without touching hooks/.
        let (status, init_res) = post_json(addr, "/api/scripts", &json!({ "op": "init" })).await;
        assert_eq!(status, 200, "{init_res}");
        assert_eq!(init_res["init_status"]["dir_exists"], json!(true));
        assert_eq!(init_res["init_status"]["dts_up_to_date"], json!(true));
        assert!(
            crate::script_store::scripts_dir(&dir)
                .join("zniff-script.d.ts")
                .is_file()
        );
        assert!(legacy_dir.join("old.tsx").is_file());

        // Validate reports syntax errors and extracts meta/roles cleanly.
        let (status, bad_val) = post_json(
            addr,
            "/api/scripts",
            &json!({ "op": "validate", "source": "export function broken(" }),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(bad_val["ok"], json!(false));

        let starter = default_script_template("orders");
        let (status, good_val) = post_json(
            addr,
            "/api/scripts",
            &json!({ "op": "validate", "source": starter }),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(good_val["ok"], json!(true));
        assert_eq!(good_val["meta"]["name"], json!("orders"));
        assert_eq!(good_val["meta"]["match"], json!(["*.vicanso.dev"]));
        assert_eq!(good_val["roles"], json!(["interceptor", "inspector"]));

        // Save writes scripts/orders.tsx and updates Hub + /api/state prefs.
        let action_source = r#"
import type { ActionContext, InspectContext, ScriptMeta } from "zniff/script";
import { Badge, Section } from "zniff/script";

export const meta: ScriptMeta = {
  name: "Orders Script",
  match: "api.vicanso.dev/v1",
  timeoutMs: 400,
};

export function inspect(ctx: InspectContext) {
  return {
    overview: { view: <Badge tone="ok">{ctx.host}</Badge> },
  };
}

export function onAction(ctx: ActionContext) {
  const ids = zniff.flows.ids(ctx.filter);
  return {
    summary: `orders:${ids.length}:${ctx.vars.env ?? "none"}`,
    view: <Section title="Orders Action"><Badge tone="accent">{String(ctx.selectedId ?? 0)}</Badge></Section>,
  };
}
"#;
        let (status, saved) = post_json(
            addr,
            "/api/scripts",
            &json!({
                "op": "save",
                "id": "orders",
                "enabled": true,
                "vars": { "env": "qa" },
                "source": action_source,
            }),
        )
        .await;
        assert_eq!(status, 200, "{saved}");
        assert_eq!(saved["scripts"].as_array().unwrap().len(), 1);
        assert_eq!(saved["scripts"][0]["roles"], json!(["inspector", "action"]));
        assert_eq!(hub.scripts().len(), 1);

        // Verify /api/state reflects prefs.scripts + prefs.script_summaries.
        let (status, raw_state) = exchange(
            addr,
            "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status, 200);
        let state_json: Value = serde_json::from_str(body_of(&raw_state)).unwrap();
        assert_eq!(state_json["prefs"]["scripts"][0]["id"], json!("orders"));
        assert_eq!(
            state_json["prefs"]["script_summaries"][0]["meta"]["name"],
            json!("Orders Script")
        );

        // Toggle updates enabled without rewriting source file.
        let orders_path = crate::script_store::scripts_dir(&dir).join("orders.tsx");
        let mtime_before = std::fs::metadata(&orders_path).unwrap().modified().unwrap();
        let (status, toggled) = post_json(
            addr,
            "/api/scripts",
            &json!({ "op": "toggle", "id": "orders", "enabled": false }),
        )
        .await;
        assert_eq!(status, 200, "{toggled}");
        assert_eq!(toggled["scripts"][0]["enabled"], json!(false));
        assert!(!hub.scripts()[0].enabled);
        let mtime_after = std::fs::metadata(&orders_path).unwrap().modified().unwrap();
        assert_eq!(mtime_before, mtime_after);

        // Run invokes onAction(ctx) and returns camelCase ScriptActionReport.
        let (status, ran) = post_json(
            addr,
            "/api/scripts",
            &json!({
                "op": "run",
                "id": "orders",
                "filter": "host:api.vicanso.dev",
                "selected_id": flow_id,
                "vars": { "env": "prod" }
            }),
        )
        .await;
        assert_eq!(status, 200, "{ran}");
        assert_eq!(ran["report"]["scriptId"], json!("orders"));
        assert_eq!(ran["report"]["summary"], json!("orders:1:prod"));
        assert_eq!(ran["report"]["view"][0]["title"], json!("Orders Action"));

        // Non-action script refuses run explicitly.
        let _ = post_json(
            addr,
            "/api/scripts",
            &json!({
                "op": "save",
                "id": "only-inspect",
                "source": r#"export const meta = { match: "*.vicanso.dev" }; export function inspect() { return {}; }"#,
            }),
        )
        .await;
        let (status, no_act) = post_json(
            addr,
            "/api/scripts",
            &json!({ "op": "run", "id": "only-inspect" }),
        )
        .await;
        assert_eq!(status, 400, "{no_act}");
        assert!(no_act["error"].as_str().unwrap().contains("onAction"));

        // Circuit reset clears tripped state cleanly.
        let ckey = crate::script_store::script_circuit_key(&orders_path);
        for _ in 0..3 {
            crate::script_worker::record_hook_eval_outcome(&ckey, true);
        }
        assert!(crate::script_worker::is_circuit_tripped(&ckey));
        let (status, reset_res) = post_json(
            addr,
            "/api/scripts",
            &json!({ "op": "reset_circuit", "id": "orders" }),
        )
        .await;
        assert_eq!(status, 200, "{reset_res}");
        assert!(!crate::script_worker::is_circuit_tripped(&ckey));

        // Delete removes config and file.
        for id in ["orders", "only-inspect"] {
            let (status, deleted) = post_json(
                addr,
                "/api/scripts",
                &json!({ "op": "delete", "id": id, "delete_file": true }),
            )
            .await;
            assert_eq!(status, 200, "{deleted}");
        }
        assert!(hub.scripts().is_empty());
        assert!(!orders_path.exists());

        drop(server);
    }
}
