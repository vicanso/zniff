//! Sandboxed QuickJS execution runtime for ADR-0001 `<data_dir>/scripts/*.tsx|*.ts`
//! across the three script roles:
//! - `Interceptor` (`onRequest` / `onResponse`)
//! - `Inspector` (single-pass whole-flow `inspect`)
//! - `Action` (on-demand `onAction`)

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use rquickjs::{Context, Ctx, Object, Result as JsResult, TypedArray, Value};

use crate::hook_bridge::{HookCallGuard, HookSessionHost};
use crate::hook_params::query_to_js;
use crate::hook_view_spec::{HookViewAction, PreviewCardNode, PreviewTone};
use crate::layout_tsx::CompiledScriptProgram;
use crate::present;
use crate::script_action::{
    ScriptInspectInput, ScriptRequestInput, ScriptRequestOutcome, ScriptResponseInput,
    ScriptResponseOutcome, headers_to_js, parse_script_action_report, parse_script_inspect_result,
    parse_script_request_outcome, parse_script_response_outcome,
};
use crate::script_spec::{
    DEFAULT_OFFLINE_SCRIPT_TIMEOUT_MS, DEFAULT_SCRIPT_TIMEOUT_MS, ScriptActionReport, ScriptConfig,
    ScriptInspectResult, ScriptRole,
};
use crate::script_store::{
    ResolvedScript, load_and_compile_script_cached, matching_scripts, resolve_script_by_id,
};
use crate::script_worker::{
    PACKET_MEM_LIMIT_BYTES, WarmLayoutVm, format_js_err, is_circuit_tripped, note_warm_eval,
    record_hook_eval_outcome, run_vm_task_async, run_vm_task_blocking,
};

fn exec_script_on_vm<R>(
    vm_slot: &mut Option<WarmLayoutVm>,
    host: Option<HookSessionHost>,
    resolved: &ResolvedScript,
    role: ScriptRole,
    timeout_ms: u64,
    run: impl FnOnce(&Context, &CompiledScriptProgram) -> Result<R, String>,
) -> Result<R, String> {
    if is_circuit_tripped(&resolved.circuit_key) {
        return Err(format!(
            "circuit breaker tripped for script `{}`",
            resolved.script_id
        ));
    }
    let compiled = load_and_compile_script_cached(&resolved.script_path)?;
    if vm_slot.is_none() {
        *vm_slot = Some(WarmLayoutVm::new()?);
    } else {
        note_warm_eval();
    }
    let vm = vm_slot
        .as_ref()
        .ok_or_else(|| "script VM unavailable".to_string())?;

    let _guard = HookCallGuard::enter_script(host, role);
    let (res, timed_out) =
        vm.with_budget(PACKET_MEM_LIMIT_BYTES, timeout_ms, |cx| run(cx, &compiled));
    drop(_guard);

    if timed_out || !vm.maintain_memory() {
        *vm_slot = None;
    }
    if record_hook_eval_outcome(&resolved.circuit_key, timed_out) {
        return Err(format!(
            "circuit breaker tripped for script `{}` (>{timeout_ms} ms)",
            resolved.script_id
        ));
    }
    res
}

fn call_exported_script_fn<'js, FBuild, FParse, R>(
    cx: &Ctx<'js>,
    compiled: &CompiledScriptProgram,
    fn_name: &str,
    vars: &BTreeMap<String, String>,
    build_input: FBuild,
    parse_result: FParse,
) -> Result<R, String>
where
    FBuild: FnOnce(&Ctx<'js>, &Object<'js>) -> JsResult<()>,
    FParse: FnOnce(&Ctx<'js>, Value<'js>) -> Result<R, String>,
{
    let input = Object::new(cx.clone()).map_err(|e| format_js_err(cx, e))?;
    let vars_obj = Object::new(cx.clone()).map_err(|e| format_js_err(cx, e))?;
    for (k, v) in vars {
        vars_obj
            .set(k.as_str(), v.as_str())
            .map_err(|e| format_js_err(cx, e))?;
    }
    input
        .set("vars", vars_obj)
        .map_err(|e| format_js_err(cx, e))?;
    build_input(cx, &input).map_err(|e| format_js_err(cx, e))?;

    cx.globals()
        .set("__zniff_script_input", input)
        .map_err(|e| format_js_err(cx, e))?;

    let exported: Vec<&str> = compiled.exported_names.iter().map(String::as_str).collect();
    let exported_json = serde_json::to_string(&exported)
        .map_err(|err| format!("failed to serialize export list: {err}"))?;
    let js_body = compiled.js.as_str();
    let wrapped = format!(
        "(() => {{\n\
         \"use strict\";\n\
         globalThis.__zniff_script_default = undefined;\n\
         globalThis.__zniff_script_exports = undefined;\n\
         const __in = globalThis.__zniff_script_input;\n\
         globalThis.__zniff_script_input = undefined;\n\
         try {{\n\
           {js_body}\n\
           const __exported = new Set({exported_json});\n\
           const __exp = globalThis.__zniff_script_exports;\n\
           const __def = globalThis.__zniff_script_default;\n\
           let __fn = undefined;\n\
           if (__exp && typeof __exp[\"{fn_name}\"] === \"function\") __fn = __exp[\"{fn_name}\"];\n\
           else if (__exported.has(\"{fn_name}\") && typeof {fn_name} === \"function\") __fn = {fn_name};\n\
           else if (__def && typeof __def === \"object\" && typeof __def[\"{fn_name}\"] === \"function\") __fn = __def[\"{fn_name}\"];\n\
           else if (typeof __def === \"function\" && __def.name === \"{fn_name}\") __fn = __def;\n\
           if (!__fn) return undefined;\n\
           if (typeof __zniff_enrich_ctx === \"function\") __zniff_enrich_ctx(__in);\n\
           if (__in && typeof __in === \"object\") {{\n\
             if (__in.vars) Object.freeze(__in.vars);\n\
             Object.freeze(__in);\n\
           }}\n\
           return __fn(__in);\n\
         }} finally {{\n\
           globalThis.__zniff_script_default = undefined;\n\
           globalThis.__zniff_script_exports = undefined;\n\
           globalThis.__zniff_script_input = undefined;\n\
         }}\n\
         }})()"
    );

    let out_val = cx
        .eval::<Value<'js>, _>(wrapped.as_str())
        .map_err(|err| format_js_err(cx, err))?;
    parse_result(cx, out_val)
}

fn build_inspect_js_input<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    input: &ScriptInspectInput,
) -> JsResult<()> {
    let req_side = Object::new(cx.clone())?;
    req_side.set("headers", headers_to_js(cx, &input.req_headers)?)?;
    req_side.set(
        "body",
        TypedArray::<u8>::new_copy(cx.clone(), &input.req_body)?,
    )?;
    req_side.set(
        "contentType",
        present::content_type(&input.req_headers).map(str::to_string),
    )?;

    let res_side = Object::new(cx.clone())?;
    res_side.set("status", input.status.map(u16::into) as Option<u32>)?;
    res_side.set("headers", headers_to_js(cx, &input.res_headers)?)?;
    res_side.set(
        "body",
        TypedArray::<u8>::new_copy(cx.clone(), &input.res_body)?,
    )?;
    res_side.set(
        "contentType",
        present::content_type(&input.res_headers).map(str::to_string),
    )?;

    obj.set("id", input.flow_id as f64)?;
    obj.set("protocol", input.protocol.as_str())?;
    obj.set("method", input.method.as_str())?;
    obj.set("url", input.url.as_str())?;
    obj.set("host", input.host.as_str())?;
    obj.set("path", input.path.as_str())?;
    obj.set("query", query_to_js(cx, &input.path)?)?;
    obj.set("status", input.status.map(u16::into) as Option<u32>)?;
    obj.set("error", input.error.as_deref())?;
    obj.set("elapsedMs", input.elapsed_ms.map(|ms| ms as f64))?;
    obj.set("req", req_side)?;
    obj.set("res", res_side)?;
    Ok(())
}

/// Evaluates an `Interceptor` script's `onRequest(ctx)` export asynchronously without blocking Tokio.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn eval_request_script_async(
    host: HookSessionHost,
    resolved: ResolvedScript,
    input: ScriptRequestInput,
) -> Result<ScriptRequestOutcome, String> {
    if !resolved.exports.on_request {
        return Ok(ScriptRequestOutcome::Pass { comment: None });
    }
    let timeout_ms = resolved
        .meta
        .effective_timeout_ms(DEFAULT_SCRIPT_TIMEOUT_MS);
    run_vm_task_async(timeout_ms, move |vm_slot, _| {
        exec_script_on_vm(
            vm_slot,
            Some(host),
            &resolved,
            ScriptRole::Interceptor,
            timeout_ms,
            |cx, compiled| {
                cx.with(|cx| {
                    call_exported_script_fn(
                        &cx,
                        compiled,
                        "onRequest",
                        &resolved.vars,
                        |cx, obj| {
                            obj.set("id", input.flow_id as f64)?;
                            obj.set("method", input.method.as_str())?;
                            obj.set("scheme", input.scheme.as_str())?;
                            obj.set("host", input.host.as_str())?;
                            obj.set("url", input.url.as_str())?;
                            obj.set("path", input.path.as_str())?;
                            obj.set("query", query_to_js(cx, &input.path)?)?;
                            obj.set("headers", headers_to_js(cx, &input.headers)?)?;
                            obj.set("body", TypedArray::<u8>::new_copy(cx.clone(), &input.body)?)?;
                            Ok(())
                        },
                        |cx, val| {
                            parse_script_request_outcome(cx, val, &input.path, &input.headers)
                        },
                    )
                })
            },
        )
    })
    .await
}

/// Evaluates an `Interceptor` script's `onResponse(ctx)` export asynchronously without blocking Tokio.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn eval_response_script_async(
    host: HookSessionHost,
    resolved: ResolvedScript,
    input: ScriptResponseInput,
) -> Result<ScriptResponseOutcome, String> {
    if !resolved.exports.on_response {
        return Ok(ScriptResponseOutcome::default());
    }
    let timeout_ms = resolved
        .meta
        .effective_timeout_ms(DEFAULT_SCRIPT_TIMEOUT_MS);
    run_vm_task_async(timeout_ms, move |vm_slot, _| {
        exec_script_on_vm(
            vm_slot,
            Some(host),
            &resolved,
            ScriptRole::Interceptor,
            timeout_ms,
            |cx, compiled| {
                cx.with(|cx| {
                    call_exported_script_fn(
                        &cx,
                        compiled,
                        "onResponse",
                        &resolved.vars,
                        |cx, obj| {
                            obj.set("id", input.flow_id as f64)?;
                            obj.set("method", input.method.as_str())?;
                            obj.set("host", input.host.as_str())?;
                            obj.set("path", input.path.as_str())?;
                            obj.set("url", input.url.as_str())?;
                            obj.set("query", query_to_js(cx, &input.path)?)?;
                            obj.set("status", input.status as u32)?;
                            obj.set("headers", headers_to_js(cx, &input.headers)?)?;
                            obj.set("body", TypedArray::<u8>::new_copy(cx.clone(), &input.body)?)?;
                            Ok(())
                        },
                        |cx, val| parse_script_response_outcome(cx, val, &input.headers),
                    )
                })
            },
        )
    })
    .await
}

/// Evaluates a single `Inspector` script's whole-flow `inspect(ctx)` ONCE per flow.
pub(crate) async fn eval_inspect_script_async(
    host: HookSessionHost,
    resolved: ResolvedScript,
    input: Arc<ScriptInspectInput>,
) -> Result<ScriptInspectResult, String> {
    if !resolved.exports.inspect {
        return Ok(ScriptInspectResult::default());
    }
    let timeout_ms = resolved
        .meta
        .effective_timeout_ms(DEFAULT_OFFLINE_SCRIPT_TIMEOUT_MS);
    run_vm_task_async(timeout_ms, move |vm_slot, _| {
        exec_script_on_vm(
            vm_slot,
            Some(host),
            &resolved,
            ScriptRole::Inspector,
            timeout_ms,
            |cx, compiled| {
                cx.with(|cx| {
                    call_exported_script_fn(
                        &cx,
                        compiled,
                        "inspect",
                        &resolved.vars,
                        |cx, obj| build_inspect_js_input(cx, obj, &input),
                        parse_script_inspect_result,
                    )
                })
            },
        )
    })
    .await
}

fn inspect_error_node(script_id: &str, err: String) -> PreviewCardNode {
    PreviewCardNode::Section {
        title: format!("Script error ({script_id})"),
        children: vec![PreviewCardNode::Callout {
            tone: PreviewTone::Danger,
            title: Some("inspect failed".to_string()),
            text: err,
            children: Vec::new(),
            action: HookViewAction::default(),
        }],
        action: HookViewAction::default(),
    }
}

/// Runs every matching enabled `Inspector` script ONCE for a flow and merges `{ overview, request, response }`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn eval_matching_inspectors_async(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: HookSessionHost,
    input: ScriptInspectInput,
) -> ScriptInspectResult {
    let matches = matching_scripts(
        data_dir,
        configured,
        ScriptRole::Inspector,
        &input.host,
        &input.path,
    );
    if matches.is_empty() {
        return ScriptInspectResult::default();
    }
    let shared_input = Arc::new(input);
    let mut combined = ScriptInspectResult::default();
    for script in matches {
        let id = script.script_id.clone();
        match eval_inspect_script_async(host.clone(), script, Arc::clone(&shared_input)).await {
            Ok(part) => combined.merge_from(part),
            Err(err) => {
                combined.overview.push(inspect_error_node(&id, err));
            }
        }
    }
    combined
}

struct ActionJobArgs {
    host: HookSessionHost,
    resolved: ResolvedScript,
    filter: String,
    selected_id: Option<u64>,
    timeout_ms: u64,
}

fn prepare_action_job(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: HookSessionHost,
    id_or_file: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<ActionJobArgs, String> {
    let resolved = resolve_script_by_id(data_dir, configured, id_or_file)?;
    if !resolved.exports.on_action {
        return Err(format!(
            "script `{}` does not export `onAction`",
            resolved.script_id
        ));
    }
    let timeout_ms = resolved
        .meta
        .effective_timeout_ms(DEFAULT_OFFLINE_SCRIPT_TIMEOUT_MS);
    Ok(ActionJobArgs {
        host,
        resolved,
        filter: filter.to_string(),
        selected_id,
        timeout_ms,
    })
}

fn execute_action_job(
    vm_slot: &mut Option<WarmLayoutVm>,
    args: ActionJobArgs,
) -> Result<ScriptActionReport, String> {
    let started = Instant::now();
    let script_id = args.resolved.script_id.clone();
    let mut report = exec_script_on_vm(
        vm_slot,
        Some(args.host),
        &args.resolved,
        ScriptRole::Action,
        args.timeout_ms,
        |cx, compiled| {
            cx.with(|cx| {
                call_exported_script_fn(
                    &cx,
                    compiled,
                    "onAction",
                    &args.resolved.vars,
                    |_, obj| {
                        obj.set("filter", args.filter.as_str())?;
                        obj.set("selectedId", args.selected_id.map(|id| id as f64))?;
                        Ok(())
                    },
                    |cx, val| parse_script_action_report(cx, val, script_id.clone(), 0),
                )
            })
        },
    )?;
    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// Evaluates an `Action` script's `onAction(ctx)` export asynchronously without blocking Tokio.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn eval_action_script_async(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: HookSessionHost,
    id_or_file: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<ScriptActionReport, String> {
    let args = prepare_action_job(data_dir, configured, host, id_or_file, filter, selected_id)?;
    let wait_ms = args.timeout_ms;
    run_vm_task_async(wait_ms, move |vm_slot, _| execute_action_job(vm_slot, args)).await
}

/// Synchronous wrapper around `onAction(ctx)` for desktop UI command/action threads.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn eval_action_script_blocking(
    data_dir: &Path,
    configured: &[ScriptConfig],
    host: HookSessionHost,
    id_or_file: &str,
    filter: &str,
    selected_id: Option<u64>,
) -> Result<ScriptActionReport, String> {
    let args = prepare_action_job(data_dir, configured, host, id_or_file, filter, selected_id)?;
    let wait_ms = args.timeout_ms;
    run_vm_task_blocking(wait_ms, move |vm_slot, _| execute_action_job(vm_slot, args))
}

#[cfg(test)]
#[path = "script_runtime_tests.rs"]
mod tests;
