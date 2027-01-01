//! Owned ADR-0001 script runtime payloads and strict QuickJS boundary parsers
//! (`onRequest`, `onResponse`, whole-flow `inspect`, and `onAction`).

use rquickjs::{Ctx, FromJs, Object, Result as JsResult, Value};

use crate::hook_codec_crypto::extract_bytes_arg;
use crate::hook_params::{
    ExtractedHookBody, apply_query_mutation, apply_set_headers, ensure_default_content_type,
    extract_body_or_structured,
};
use crate::hook_view_spec::{PreviewCardNode, validate_preview_cards};
use crate::script_spec::{ScriptActionReport, ScriptInspectResult};
use crate::script_worker::{PACKET_MAX_OUTPUT_BYTES, format_js_err};
use crate::session::body_cap_mb;

pub(crate) const MAX_SCRIPT_HEADERS: usize = 512;

#[derive(Debug, Clone)]
pub(crate) struct ScriptRequestInput {
    pub flow_id: u64,
    pub method: String,
    pub scheme: String,
    pub host: String,
    pub url: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScriptResponseInput {
    pub flow_id: u64,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScriptInspectInput {
    pub flow_id: u64,
    pub protocol: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub elapsed_ms: Option<u64>,
    pub req_headers: Vec<(String, String)>,
    pub req_body: Vec<u8>,
    pub res_headers: Vec<(String, String)>,
    pub res_body: Vec<u8>,
}

/// Pure `Interceptor` request outcome (traffic mutation + optional comment; never returns views).
#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ScriptRequestOutcome {
    Pass {
        comment: Option<String>,
    },
    Mutate {
        method: Option<String>,
        path: Option<String>,
        headers: Option<Vec<(String, String)>>,
        body: Option<Vec<u8>>,
        comment: Option<String>,
    },
    RespondWith {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        comment: Option<String>,
    },
}

/// Pure `Interceptor` response outcome (traffic mutation + optional comment; never returns views).
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ScriptResponseOutcome {
    pub status: Option<u16>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
    pub comment: Option<String>,
}

pub(crate) fn headers_to_js<'js>(
    cx: &Ctx<'js>,
    headers: &[(String, String)],
) -> JsResult<rquickjs::Array<'js>> {
    let arr = rquickjs::Array::new(cx.clone())?;
    for (idx, (k, v)) in headers.iter().enumerate() {
        let pair = rquickjs::Array::new(cx.clone())?;
        pair.set(0, k.as_str())?;
        pair.set(1, v.as_str())?;
        arr.set(idx, pair)?;
    }
    Ok(arr)
}

pub(crate) fn js_to_headers<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
) -> Result<Vec<(String, String)>, String> {
    if val.is_array() {
        let arr = rquickjs::Array::from_value(val).map_err(|e| format_js_err(cx, e))?;
        let mut out = Vec::with_capacity(arr.len().min(MAX_SCRIPT_HEADERS));
        for item in arr.iter::<Value<'js>>().take(MAX_SCRIPT_HEADERS) {
            let item = item.map_err(|e| format_js_err(cx, e))?;
            let pair = rquickjs::Array::from_value(item)
                .map_err(|_| "header entry must be [name, value]".to_string())?;
            let name = pair
                .get::<String>(0)
                .map_err(|_| "header name must be string".to_string())?;
            let value = pair
                .get::<String>(1)
                .map_err(|_| "header value must be string".to_string())?;
            if !name.trim().is_empty() {
                out.push((name, value));
            }
        }
        return Ok(out);
    }
    if let Some(obj) = val.as_object() {
        let mut out = Vec::new();
        for prop in obj.props::<String, Value<'js>>().take(MAX_SCRIPT_HEADERS) {
            let (name, v) = prop.map_err(|e| format_js_err(cx, e))?;
            if v.is_null() || v.is_undefined() {
                continue;
            }
            let text = if let Some(s) = v.as_string() {
                s.to_string().map_err(|e| format_js_err(cx, e))?
            } else {
                String::from_js(cx, v).map_err(|e| format_js_err(cx, e))?
            };
            if !name.trim().is_empty() {
                out.push((name, text));
            }
        }
        return Ok(out);
    }
    Err("headers must be [[name, value]] array or object".to_string())
}

pub(crate) fn extract_script_body<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    allow_json_obj: bool,
) -> Result<(Vec<u8>, bool), String> {
    let body_cap = crate::hook_bridge::active_body_cap();
    let cap_mb = body_cap_mb(body_cap);
    if let Some(s) = val.as_string() {
        let text = s.to_string().map_err(|e| format_js_err(cx, e))?;
        if text.len() > body_cap {
            return Err(format!("script body exceeds {cap_mb} MB limit"));
        }
        return Ok((text.into_bytes(), false));
    }
    if val.is_object() {
        if let Ok(bytes) = extract_bytes_arg(cx, val.clone()) {
            if bytes.len() > body_cap {
                return Err(format!("script binary body exceeds {cap_mb} MB limit"));
            }
            return Ok((bytes, false));
        }
        if allow_json_obj {
            let json = cx
                .json_stringify(val)
                .map_err(|e| format_js_err(cx, e))?
                .map(|s| s.to_string())
                .transpose()
                .map_err(|e| format_js_err(cx, e))?
                .ok_or_else(|| "cannot JSON-serialize script body".to_string())?;
            if json.len() > body_cap {
                return Err(format!("script JSON body exceeds {cap_mb} MB limit"));
            }
            return Ok((json.into_bytes(), true));
        }
    }
    Err("script body must be Uint8Array, ArrayBuffer, or string".to_string())
}

pub(crate) fn optional_str_prop<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
) -> Result<Option<String>, String> {
    let val: Value<'js> = obj.get(key).map_err(|e| format_js_err(cx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let s = String::from_js(cx, val).map_err(|e| format_js_err(cx, e))?;
    Ok(Some(s))
}

pub(crate) fn clean_nonempty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn collect_view_json_nodes(
    val: serde_json::Value,
    out: &mut Vec<PreviewCardNode>,
) -> Result<(), String> {
    match val {
        serde_json::Value::Null | serde_json::Value::Bool(false) => Ok(()),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_view_json_nodes(item, out)?;
            }
            Ok(())
        }
        other => {
            let node: PreviewCardNode =
                serde_json::from_value(other).map_err(|e| format!("invalid view IR: {e}"))?;
            out.push(node);
            Ok(())
        }
    }
}

pub(crate) fn parse_view_prop<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
) -> Result<Vec<PreviewCardNode>, String> {
    let val: Value<'js> = obj.get(key).map_err(|e| format_js_err(cx, e))?;
    if val.is_undefined() || val.is_null() || val.as_bool() == Some(false) {
        return Ok(Vec::new());
    }
    let Some(json_str) = cx
        .json_stringify(val)
        .map_err(|e| format_js_err(cx, e))?
        .map(|s| s.to_string())
        .transpose()
        .map_err(|e| format_js_err(cx, e))?
    else {
        return Ok(Vec::new());
    };
    if json_str.len() > PACKET_MAX_OUTPUT_BYTES {
        return Err("script view exceeds IR size budget".to_string());
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&json_str).map_err(|e| format!("invalid view IR: {e}"))?;
    let mut nodes = Vec::new();
    collect_view_json_nodes(parsed, &mut nodes)?;
    if !nodes.is_empty() {
        validate_preview_cards(&nodes)?;
    }
    Ok(nodes)
}

pub(crate) fn resolve_headers_update<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    base_headers: &[(String, String)],
    structured: Option<&ExtractedHookBody>,
) -> Result<Option<Vec<(String, String)>>, String> {
    let hdr_val: Value<'js> = obj.get("headers").map_err(|e| format_js_err(cx, e))?;
    let has_headers = !hdr_val.is_undefined() && !hdr_val.is_null();
    let mut next = if has_headers {
        js_to_headers(cx, hdr_val)?
    } else {
        base_headers.to_vec()
    };
    let explicit_hdr_ct = has_headers
        && next
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));

    let set_val: Value<'js> = obj.get("setHeaders").map_err(|e| format_js_err(cx, e))?;
    let has_set_headers = !set_val.is_undefined() && !set_val.is_null();
    let explicit_set_ct = if has_set_headers {
        let (patched, touched_ct) = apply_set_headers(cx, &next, set_val)?;
        next = patched;
        touched_ct
    } else {
        false
    };

    if let Some(ExtractedHookBody {
        default_content_type: Some(ct),
        expected_ct_prefix: Some(prefix),
        ..
    }) = structured
        && !explicit_hdr_ct
        && !explicit_set_ct
    {
        ensure_default_content_type(&mut next, ct, prefix);
    }

    if has_headers || (has_set_headers && next != base_headers) || next != base_headers {
        Ok(Some(next))
    } else {
        Ok(None)
    }
}

pub(crate) struct ParsedShortCircuit {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub(crate) fn parse_short_circuit_core<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
) -> Result<Option<ParsedShortCircuit>, String> {
    let rw_val: Value<'js> = obj.get("respondWith").map_err(|e| format_js_err(cx, e))?;
    if rw_val.is_undefined() || rw_val.is_null() {
        return Ok(None);
    }
    let Some(rw) = rw_val.into_object() else {
        return Err("respondWith must be an object".to_string());
    };
    let status_opt: Option<u32> = rw.get("status").ok();
    let status = status_opt
        .and_then(|s| u16::try_from(s).ok())
        .filter(|s| (100..600).contains(s))
        .ok_or_else(|| "respondWith.status must be 100..599".to_string())?;
    let extracted = extract_body_or_structured(cx, &rw, true)?;
    let headers = resolve_headers_update(cx, &rw, &[], extracted.as_ref())?.unwrap_or_default();
    let body = extracted.map_or_else(Vec::new, |b| b.bytes);
    Ok(Some(ParsedShortCircuit {
        status,
        headers,
        body,
    }))
}

pub(crate) struct ParsedRequestMutation {
    pub method: Option<String>,
    pub path: Option<String>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

pub(crate) fn parse_request_mutation_core<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    input_path: &str,
    input_headers: &[(String, String)],
) -> Result<ParsedRequestMutation, String> {
    let method = optional_str_prop(cx, obj, "method")?.and_then(|m| {
        let trimmed = m.trim().to_ascii_uppercase();
        (!trimmed.is_empty()).then_some(trimmed)
    });
    let mut path = optional_str_prop(cx, obj, "path")?.filter(|p| p.starts_with('/'));
    let query_val: Value<'js> = obj.get("query").map_err(|e| format_js_err(cx, e))?;
    if !query_val.is_undefined() && !query_val.is_null() {
        let base = path.as_deref().unwrap_or(input_path);
        let patched = apply_query_mutation(cx, base, query_val)?;
        if patched != input_path {
            path = Some(patched);
        }
    }
    let extracted = extract_body_or_structured(cx, obj, false)?;
    let headers = resolve_headers_update(cx, obj, input_headers, extracted.as_ref())?;
    let body = extracted.map(|b| b.bytes);
    Ok(ParsedRequestMutation {
        method,
        path,
        headers,
        body,
    })
}

pub(crate) struct ParsedResponseMutation {
    pub status: Option<u16>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

pub(crate) fn parse_response_mutation_core<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    input_headers: &[(String, String)],
) -> Result<ParsedResponseMutation, String> {
    let status_val: Value<'js> = obj.get("status").map_err(|e| format_js_err(cx, e))?;
    let status = if status_val.is_undefined() || status_val.is_null() {
        None
    } else {
        let code = u32::from_js(cx, status_val).map_err(|e| format_js_err(cx, e))?;
        let parsed = u16::try_from(code)
            .ok()
            .filter(|s| (100..600).contains(s))
            .ok_or_else(|| "response status must be 100..599".to_string())?;
        Some(parsed)
    };
    let extracted = extract_body_or_structured(cx, obj, false)?;
    let headers = resolve_headers_update(cx, obj, input_headers, extracted.as_ref())?;
    let body = extracted.map(|b| b.bytes);
    Ok(ParsedResponseMutation {
        status,
        headers,
        body,
    })
}

/// Parses pure `onRequest(ctx)` output (traffic mutation + optional comment only).
pub(crate) fn parse_script_request_outcome<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    input_path: &str,
    input_headers: &[(String, String)],
) -> Result<ScriptRequestOutcome, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptRequestOutcome::Pass { comment: None });
    }
    let Some(obj) = val.into_object() else {
        return Err("onRequest must return an object or void".to_string());
    };
    let comment = optional_str_prop(cx, &obj, "comment")?.and_then(clean_nonempty);
    if let Some(sc) = parse_short_circuit_core(cx, &obj)? {
        return Ok(ScriptRequestOutcome::RespondWith {
            status: sc.status,
            headers: sc.headers,
            body: sc.body,
            comment,
        });
    }
    let m = parse_request_mutation_core(cx, &obj, input_path, input_headers)?;
    if m.method.is_none() && m.path.is_none() && m.headers.is_none() && m.body.is_none() {
        Ok(ScriptRequestOutcome::Pass { comment })
    } else {
        Ok(ScriptRequestOutcome::Mutate {
            method: m.method,
            path: m.path,
            headers: m.headers,
            body: m.body,
            comment,
        })
    }
}

/// Parses pure `onResponse(ctx)` output (traffic mutation + optional comment only).
pub(crate) fn parse_script_response_outcome<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    input_headers: &[(String, String)],
) -> Result<ScriptResponseOutcome, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptResponseOutcome::default());
    }
    let Some(obj) = val.into_object() else {
        return Err("onResponse must return an object or void".to_string());
    };
    let m = parse_response_mutation_core(cx, &obj, input_headers)?;
    let comment = optional_str_prop(cx, &obj, "comment")?.and_then(clean_nonempty);
    Ok(ScriptResponseOutcome {
        status: m.status,
        headers: m.headers,
        body: m.body,
        comment,
    })
}

fn parse_inspect_slot<'js>(
    cx: &Ctx<'js>,
    root: &Object<'js>,
    slot_name: &str,
) -> Result<Vec<PreviewCardNode>, String> {
    let val: Value<'js> = root.get(slot_name).map_err(|e| format_js_err(cx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(Vec::new());
    }
    if val.is_array() {
        return Err(format!(
            "inspect slot `{slot_name}` must be an object `{{ view }}`"
        ));
    }
    let Some(slot_obj) = val.into_object() else {
        return Err(format!(
            "inspect slot `{slot_name}` must be an object `{{ view }}`"
        ));
    };
    let type_tag: Value<'js> = slot_obj.get("type").map_err(|e| format_js_err(cx, e))?;
    let view_val: Value<'js> = slot_obj.get("view").map_err(|e| format_js_err(cx, e))?;
    if type_tag.is_string() && view_val.is_undefined() {
        return Err(format!(
            "inspect slot `{slot_name}` must be `{{ view: ... }}`, not a raw JSX node"
        ));
    }
    // Strict ADR-0001: only `view` is read on inspect slots; never accept legacy `cards` alias.
    parse_view_prop(cx, &slot_obj, "view")
}

/// Parses whole-flow `inspect(ctx)` output (`{ overview?, request?, response? }` using `view` only).
pub(crate) fn parse_script_inspect_result<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
) -> Result<ScriptInspectResult, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptInspectResult::default());
    }
    if val.is_array() {
        return Err("inspect must return `{ overview?, request?, response? }` or void".to_string());
    }
    let Some(obj) = val.into_object() else {
        return Err("inspect must return `{ overview?, request?, response? }` or void".to_string());
    };
    let result = ScriptInspectResult {
        overview: parse_inspect_slot(cx, &obj, "overview")?,
        request: parse_inspect_slot(cx, &obj, "request")?,
        response: parse_inspect_slot(cx, &obj, "response")?,
    };
    if result.estimated_bytes() > PACKET_MAX_OUTPUT_BYTES {
        return Err("inspect result exceeds IR size budget".to_string());
    }
    Ok(result)
}

/// Parses `onAction(ctx)` output (`{ summary?, view? }` only; never accepts `cards`).
pub(crate) fn parse_script_action_report<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    script_id: String,
    duration_ms: u64,
) -> Result<ScriptActionReport, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptActionReport {
            script_id,
            summary: String::new(),
            view: Vec::new(),
            duration_ms,
        });
    }
    if let Some(s) = val.as_string() {
        let summary = s.to_string().map_err(|e| format_js_err(cx, e))?;
        return Ok(ScriptActionReport {
            script_id,
            summary,
            view: Vec::new(),
            duration_ms,
        });
    }
    let Some(obj) = val.into_object() else {
        return Err("onAction must return an object, string, or void".to_string());
    };
    let summary = optional_str_prop(cx, &obj, "summary")?.unwrap_or_default();
    let view = parse_view_prop(cx, &obj, "view")?;
    Ok(ScriptActionReport {
        script_id,
        summary,
        view,
        duration_ms,
    })
}
