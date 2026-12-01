//! Owned hook stage payloads and legacy M2->M3/M4 bridge adapters (delegating
//! core QuickJS boundary conversions to [`crate::script_action`]).

use rquickjs::{Ctx, Object, Value};

use crate::hook_params::extract_body_or_structured;
use crate::hook_spec::{PreviewCardNode, validate_preview_cards};
pub(crate) use crate::script_action::headers_to_js;
use crate::script_action::{
    clean_nonempty, optional_str_prop, parse_request_mutation_core, parse_response_mutation_core,
    parse_short_circuit_core, parse_view_prop,
};
use crate::script_worker::format_js_err;

#[derive(Debug, Clone)]
pub(crate) struct HookRequestInputOwned {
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
pub(crate) struct HookResponseInputOwned {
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
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct HookPreviewInputOwned {
    pub flow_id: u64,
    pub is_response: bool,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub req_headers: Vec<(String, String)>,
    pub req_body: Vec<u8>,
    pub res_headers: Vec<(String, String)>,
    pub res_body: Vec<u8>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum ScriptRequestAction {
    Pass {
        comment: Option<String>,
        view: Vec<PreviewCardNode>,
    },
    Mutate {
        method: Option<String>,
        path: Option<String>,
        headers: Option<Vec<(String, String)>>,
        body: Option<Vec<u8>>,
        comment: Option<String>,
        view: Vec<PreviewCardNode>,
    },
    RespondWith {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        comment: Option<String>,
        view: Vec<PreviewCardNode>,
        res_view: Vec<PreviewCardNode>,
    },
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ScriptResponseAction {
    pub status: Option<u16>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
    pub comment: Option<String>,
    pub view: Vec<PreviewCardNode>,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ScriptPreviewSide {
    pub body: Option<Vec<u8>>,
    pub content_type: Option<String>,
    pub note: Option<String>,
    pub view: Vec<PreviewCardNode>,
}

#[derive(Debug, Clone, Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ScriptPreviewAction {
    pub side: ScriptPreviewSide,
    pub cards: Vec<PreviewCardNode>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScriptRunReport {
    pub hook_id: String,
    pub summary: String,
    pub cards: Vec<PreviewCardNode>,
    pub duration_ms: u64,
}

fn parse_preview_cards<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
) -> Result<Vec<PreviewCardNode>, String> {
    let mut nodes = parse_view_prop(cx, obj, "view")?;
    for extra in parse_view_prop(cx, obj, "cards")? {
        if nodes.last() != Some(&extra) {
            nodes.push(extra);
        }
    }
    if !nodes.is_empty() {
        validate_preview_cards(&nodes)?;
    }
    Ok(nodes)
}

pub(crate) fn parse_request_action<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    input_path: &str,
    input_headers: &[(String, String)],
) -> Result<ScriptRequestAction, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptRequestAction::Pass {
            comment: None,
            view: Vec::new(),
        });
    }
    let Some(obj) = val.into_object() else {
        return Err("onRequest must return an object or void".to_string());
    };
    let comment = optional_str_prop(cx, &obj, "comment")?.and_then(clean_nonempty);
    let view = parse_preview_cards(cx, &obj)?;
    if let Some(sc) = parse_short_circuit_core(cx, &obj)? {
        let res_view = parse_preview_cards(cx, &sc.rw_obj)?;
        return Ok(ScriptRequestAction::RespondWith {
            status: sc.status,
            headers: sc.headers,
            body: sc.body,
            comment,
            view,
            res_view,
        });
    }
    let m = parse_request_mutation_core(cx, &obj, input_path, input_headers)?;
    if m.method.is_none() && m.path.is_none() && m.headers.is_none() && m.body.is_none() {
        Ok(ScriptRequestAction::Pass { comment, view })
    } else {
        Ok(ScriptRequestAction::Mutate {
            method: m.method,
            path: m.path,
            headers: m.headers,
            body: m.body,
            comment,
            view,
        })
    }
}

pub(crate) fn parse_response_action<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    input_headers: &[(String, String)],
) -> Result<ScriptResponseAction, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptResponseAction {
            status: None,
            headers: None,
            body: None,
            comment: None,
            view: Vec::new(),
        });
    }
    let Some(obj) = val.into_object() else {
        return Err("onResponse must return an object or void".to_string());
    };
    let m = parse_response_mutation_core(cx, &obj, input_headers)?;
    let comment = optional_str_prop(cx, &obj, "comment")?.and_then(clean_nonempty);
    let view = parse_preview_cards(cx, &obj)?;
    Ok(ScriptResponseAction {
        status: m.status,
        headers: m.headers,
        body: m.body,
        comment,
        view,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
fn parse_preview_side_obj<'js>(
    cx: &Ctx<'js>,
    obj: &Object<'js>,
    allow_view: bool,
) -> Result<ScriptPreviewSide, String> {
    let mut ct = optional_str_prop(cx, obj, "contentType")?.and_then(clean_nonempty);
    let note = optional_str_prop(cx, obj, "note")?
        .or(optional_str_prop(cx, obj, "comment")?)
        .and_then(clean_nonempty);
    let extracted = extract_body_or_structured(cx, obj, true)?;
    let body = match extracted {
        Some(ext) => {
            if ct.is_none() {
                ct = ext.expected_ct_prefix.map(str::to_string);
            }
            Some(ext.bytes)
        }
        None => None,
    };
    let view = if allow_view {
        parse_preview_cards(cx, obj)?
    } else {
        Vec::new()
    };
    Ok(ScriptPreviewSide {
        body,
        content_type: ct,
        note,
        view,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_preview_action<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    is_response: bool,
) -> Result<ScriptPreviewAction, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptPreviewAction::default());
    }
    let Some(obj) = val.into_object() else {
        return Err("onPreview must return an object or void".to_string());
    };
    let cards = parse_preview_cards(cx, &obj)?;
    let side_key = if is_response { "res" } else { "req" };
    let side_val: Value<'js> = obj.get(side_key).map_err(|e| format_js_err(cx, e))?;
    let side = if let Some(side_obj) = side_val.into_object() {
        parse_preview_side_obj(cx, &side_obj, true)?
    } else {
        parse_preview_side_obj(cx, &obj, false)?
    };
    Ok(ScriptPreviewAction { side, cards })
}

pub(crate) fn parse_run_report<'js>(
    cx: &Ctx<'js>,
    val: Value<'js>,
    hook_id: String,
    duration_ms: u64,
) -> Result<ScriptRunReport, String> {
    if val.is_undefined() || val.is_null() {
        return Ok(ScriptRunReport {
            hook_id,
            summary: String::new(),
            cards: Vec::new(),
            duration_ms,
        });
    }
    if let Some(s) = val.as_string() {
        let summary = s.to_string().map_err(|e| format_js_err(cx, e))?;
        return Ok(ScriptRunReport {
            hook_id,
            summary,
            cards: Vec::new(),
            duration_ms,
        });
    }
    let Some(obj) = val.into_object() else {
        return Err("onRun must return an object, string, or void".to_string());
    };
    let summary = optional_str_prop(cx, &obj, "summary")?.unwrap_or_default();
    let cards = parse_preview_cards(cx, &obj)?;
    Ok(ScriptRunReport {
        hook_id,
        summary,
        cards,
        duration_ms,
    })
}
