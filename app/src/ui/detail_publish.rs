#[allow(unused_imports)]
use super::*;

fn sync_if_changed<T: PartialEq + Clone + 'static>(sig: Signal<T>, next: T) {
    if sig.with_untracked(|cur| *cur != next) {
        sig.set(next);
    }
}

fn append_note_line(note: &mut String, extra: &str) {
    if !extra.is_empty() {
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(extra);
    }
}

fn prepend_body_note(note: &mut String, extra: &str) {
    if !extra.is_empty() {
        if note.is_empty() {
            *note = extra.to_string();
        } else {
            *note = format!("{extra} · {note}");
        }
    }
}

fn indexed_annotated_lines(pairs: Vec<(String, String)>) -> Vec<HeaderLine> {
    pairs
        .into_iter()
        .enumerate()
        .map(|(index, (name, value))| HeaderLine {
            key: index as u32,
            hint: present::annotate_value(&name, &value),
            name,
            value,
        })
        .collect()
}

fn tunnel_sample_note(truncated: bool, lang: Lang) -> &'static str {
    if truncated {
        t(
            lang,
            "仅采样前 4 KB 原始首包（未解析协议），完整转发仍继续。",
            "Sampled only the first 4 KB raw payload (not parsed); full tunnel forwarding continued.",
        )
    } else {
        t(
            lang,
            "原始透传首包采样（未解析协议）",
            "Raw tunnel payload sample (not parsed)",
        )
    }
}

pub(crate) fn effective_body_bytes(raw_len: usize, flow_bytes: usize, truncated: bool) -> usize {
    if raw_len > 0 && !truncated {
        raw_len
    } else {
        raw_len.max(flow_bytes)
    }
}

#[derive(Default)]
struct ProtoBodyOverride {
    body: Option<Vec<u8>>,
    content_type: Option<String>,
    note: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_proto_override(
    hub: &Hub,
    flow: &session::Flow,
    is_response: bool,
    pretty: bool,
    lang: Lang,
) -> ProtoBodyOverride {
    if !pretty {
        return ProtoBodyOverride::default();
    }
    if let Some(decoded) = hub.decode_proto_body(flow, is_response) {
        return ProtoBodyOverride {
            body: Some(decoded.json_bytes),
            content_type: Some("application/json".into()),
            note: Some(format!(
                "{} · {}",
                t(lang, ".proto 解码", "Decoded via .proto"),
                decoded.message_name
            )),
        };
    }
    ProtoBodyOverride::default()
}

#[cfg(target_arch = "wasm32")]
fn resolve_proto_override(
    _hub: &Hub,
    _flow: &session::Flow,
    _is_response: bool,
    _pretty: bool,
    _lang: Lang,
) -> ProtoBodyOverride {
    ProtoBodyOverride::default()
}

fn resolve_inspect_slots(
    hub: &Hub,
    flow: &session::Flow,
) -> crate::script_spec::ScriptInspectResult {
    match hub.inspect_flow_scripts(flow) {
        Some(crate::script_spec::ScriptInspectLookup::Ready(result)) => result,
        _ => crate::script_spec::ScriptInspectResult::default(),
    }
}

#[cfg(test)]
pub(crate) fn publish_detail(
    shown: &Shown,
    hub: &Hub,
    id: Option<u64>,
    lang: Lang,
    baseline: Option<u64>,
) {
    let Some(id) = id else {
        clear_shown(*shown);
        return;
    };
    let flow = hub
        .with_session(|s| s.deferred_hydration(id))
        .map(session::DeferredFlowHydration::hydrate);
    let base_state = baseline.filter(|&b| b != id).and_then(|b| {
        hub.with_session(|s| s.deferred_hydration(b))
            .map(session::DeferredFlowHydration::hydrate)
    });
    publish_detail_with_flows(shown, hub, id, flow, base_state, lang);
}

pub(crate) fn publish_detail_for_controls(
    shown: &Shown,
    controls: &Controls,
    id: Option<u64>,
    lang: Lang,
    baseline: Option<u64>,
) {
    let Some(id) = id else {
        clear_shown(*shown);
        return;
    };
    let flow = hydrated_active_flow(controls, id);
    let base_state = resolve_baseline_flow(controls, Some(id), baseline);
    publish_detail_with_flows(shown, &controls.hub, id, flow, base_state, lang);
}

fn sync_opt_reset<T: 'static>(sig: Signal<Option<T>>) {
    if sig.with_untracked(Option::is_some) {
        sig.set(None);
    }
}

fn update_doc_side(
    doc_sig: Signal<Option<nsh_base::text_view::Document>>,
    src_sig: Signal<Option<DocSource>>,
    preview_flag: Signal<bool>,
    ct: Option<&str>,
    bytes: &[u8],
) {
    let Some(text) = present::is_doc_preview_candidate(ct, bytes) else {
        sync_opt_reset(src_sig);
        sync_opt_reset(doc_sig);
        return;
    };
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ct.hash(&mut hasher);
    bytes.hash(&mut hasher);
    let body_hash = hasher.finish();
    let same_src =
        src_sig.with_untracked(|cur| cur.as_ref().is_some_and(|s| s.body_hash == body_hash));
    if !same_src {
        src_sig.set(Some(DocSource {
            body_hash,
            content_type: ct.map(str::to_string),
            text: Arc::from(text),
        }));
    }
    if preview_flag.get_untracked() {
        if !same_src || doc_sig.with_untracked(Option::is_none) {
            doc_sig.set(present::parse_text_view_doc(ct, bytes));
        }
    } else {
        sync_opt_reset(doc_sig);
    }
}

fn publish_marker_flow(shown: &Shown, flow: session::Flow, lang: Lang) {
    clear_shown(*shown);
    sync_if_changed(shown.is_marker, true);
    sync_if_changed(shown.method, flow.method);
    sync_if_changed(shown.url, flow.path);
    sync_if_changed(shown.protocol, flow.protocol.label_in(lang).to_string());
    sync_if_changed(shown.metrics, present::format_clock(flow.started));
    sync_if_changed(shown.pinned, flow.pinned);
    shown.ws.clear();
    sync_if_changed(shown.phase, Phase::Ready);
}

fn publish_loading_and_diff(
    shown: &Shown,
    flow: &session::Flow,
    base_state: Option<session::Flow>,
    lang: Lang,
) {
    let (unloaded, pending) = (flow.detail_unloaded(), flow.detail_pending());
    let diff_loading = base_state
        .as_ref()
        .is_some_and(|b| unloaded || b.detail_unloaded());
    let diff_baseline_label = base_state.as_ref().map_or_else(String::new, |b| {
        let target = if b.path.is_empty() {
            b.host.as_str()
        } else {
            b.path.as_str()
        };
        format!("#{} {} {target}", b.id, b.method)
    });
    let (diff_old, diff_new) = match base_state {
        Some(base) if !diff_loading => {
            let scope = shown.diff_scope.get_untracked();
            (
                present::flow_snapshot_scoped(&base, lang, scope),
                present::flow_snapshot_scoped(flow, lang, scope),
            )
        }
        _ => (String::new(), String::new()),
    };
    let diff_flag = if diff_old.is_empty() {
        String::new()
    } else {
        "1".into()
    };
    sync_if_changed(shown.diff, diff_flag);
    sync_if_changed(shown.diff_old, diff_old);
    sync_if_changed(shown.diff_new, diff_new);
    sync_if_changed(shown.diff_baseline_label, diff_baseline_label);
    sync_if_changed(
        shown.req_headers_loading,
        unloaded || (pending && flow.request_headers.is_empty()),
    );
    sync_if_changed(
        shown.res_headers_loading,
        pending
            && flow.response_headers.is_empty()
            && (flow.status.is_some() || flow.response_at.is_some() || flow.res_bytes() > 0),
    );
    sync_if_changed(
        shown.req_body_loading,
        pending
            && flow.req_bytes() > 0
            && flow.request_body.is_empty()
            && flow.request_expired().is_none()
            && flow.request_encoding_error().is_none(),
    );
    sync_if_changed(
        shown.res_body_loading,
        pending
            && flow.res_bytes() > 0
            && flow.response_body.is_empty()
            && flow.response_expired().is_none()
            && flow.response_encoding_error().is_none(),
    );
    sync_if_changed(
        shown.messages_loading,
        unloaded && flow.protocol == session::Protocol::WebSocket,
    );
    sync_if_changed(shown.diff_loading, diff_loading);
}

struct SideBodyView {
    presented: BodyText,
    ov_body: Option<Vec<u8>>,
    ov_ct: Option<String>,
    display_bytes: usize,
}

fn build_side_body_view(
    hub: &Hub,
    flow: &session::Flow,
    is_response: bool,
    pretty: bool,
    lang: Lang,
    offset: usize,
) -> SideBodyView {
    let (raw_body, flow_bytes, truncated, expired, encoding_error, headers) = if is_response {
        (
            &flow.response_body,
            flow.res_bytes(),
            flow.response_truncated,
            flow.response_expired(),
            flow.response_encoding_error(),
            &flow.response_headers,
        )
    } else {
        (
            &flow.request_body,
            flow.req_bytes(),
            flow.request_truncated,
            flow.request_expired(),
            flow.request_encoding_error(),
            &flow.request_headers,
        )
    };
    let ov = resolve_proto_override(hub, flow, is_response, pretty, lang);
    let body_bytes = ov.body.as_deref().unwrap_or(raw_body);
    let display_bytes = effective_body_bytes(body_bytes.len(), flow_bytes, truncated);
    let effective_type = ov
        .content_type
        .as_deref()
        .or(present::content_type(headers));
    let is_tunnel = flow.protocol == session::Protocol::Tunnel;
    let mut presented = display_body_with_cap(BodyDisplayInput {
        body: body_bytes,
        truncated: !is_tunnel && truncated,
        expired,
        encoding_error,
        content_type: effective_type,
        pretty,
        lang,
        offset,
        max_body_mb: hub.max_body_mb(),
    });
    if let Some(extra) = ov.note {
        prepend_body_note(&mut presented.note, &extra);
    }
    if is_tunnel && !body_bytes.is_empty() {
        prepend_body_note(&mut presented.note, tunnel_sample_note(truncated, lang));
    }
    SideBodyView {
        presented,
        ov_body: ov.body,
        ov_ct: ov.content_type,
        display_bytes,
    }
}

fn build_request_form(
    flow: &session::Flow,
    request_type: Option<&str>,
    pretty: bool,
) -> Vec<HeaderLine> {
    if !pretty {
        return Vec::new();
    }
    present::multipart_pairs(request_type, &flow.request_body)
        .or_else(|| {
            std::str::from_utf8(&flow.request_body)
                .ok()
                .filter(|t| present::is_form(request_type, t))
                .map(present::form_pairs)
        })
        .map(indexed_annotated_lines)
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn publish_side_syntax_and_json(
    shown: &Shown,
    id: u64,
    req_ct: Option<&str>,
    req_bytes: &[u8],
    req_parsed: Option<Option<serde_json::Value>>,
    res_ct: Option<&str>,
    res_bytes: &[u8],
    res_parsed: Option<Option<serde_json::Value>>,
) {
    update_doc_side(
        shown.request_doc,
        shown.request_doc_source,
        shown.req_doc_preview,
        req_ct,
        req_bytes,
    );
    update_doc_side(
        shown.response_doc,
        shown.response_doc_source,
        shown.res_doc_preview,
        res_ct,
        res_bytes,
    );
    let req_is_form = present::multipart_pairs(req_ct, req_bytes).is_some()
        || std::str::from_utf8(req_bytes)
            .ok()
            .is_some_and(|t| present::is_form(req_ct, t));
    update_json_body_signal_with(
        shown.request_json,
        id,
        req_ct,
        req_bytes,
        req_is_form,
        req_parsed,
    );
    update_json_body_signal_with(
        shown.response_json,
        id,
        res_ct,
        res_bytes,
        false,
        res_parsed,
    );
}

fn publish_bodies_and_images(shown: &Shown, hub: &Hub, id: u64, flow: &session::Flow, lang: Lang) {
    let pretty = shown.pretty.get();
    let (req_raw_ct, res_raw_ct) = (
        present::content_type(&flow.request_headers),
        present::content_type(&flow.response_headers),
    );
    let mut req_view =
        build_side_body_view(hub, flow, false, pretty, lang, shown.request_offset.get());
    let mut res_view =
        build_side_body_view(hub, flow, true, pretty, lang, shown.response_offset.get());
    let (req_bytes, res_bytes) = (
        req_view.ov_body.as_deref().unwrap_or(&flow.request_body),
        res_view.ov_body.as_deref().unwrap_or(&flow.response_body),
    );
    let (req_ct, res_ct) = (
        req_view.ov_ct.as_deref().or(req_raw_ct),
        res_view.ov_ct.as_deref().or(res_raw_ct),
    );
    let preview = image_preview_path(id, flow);
    let req_full = req_view.presented.full_text.take();
    let res_full = if pretty && !preview.is_empty() {
        None
    } else {
        res_view.presented.full_text.take()
    };
    let req_parsed = req_view.presented.parsed_json.take();
    let res_parsed = res_view.presented.parsed_json.take();
    let response = present::image_body(
        pretty,
        !preview.is_empty(),
        res_view.presented.text,
        res_view.presented.note,
        flow.response_body.len(),
        lang,
    );
    let form = build_request_form(flow, req_raw_ct, pretty);
    let form_empty = form.is_empty();
    sync_if_changed(shown.request_form, form);
    sync_if_changed(
        shown.request_language,
        if form_empty {
            present::editor_language(req_ct, &req_view.presented.text)
                .unwrap_or("")
                .into()
        } else {
            String::new()
        },
    );
    sync_if_changed(
        shown.response_language,
        present::editor_language(res_ct, &response.text)
            .unwrap_or("")
            .into(),
    );
    publish_side_syntax_and_json(
        shown, id, req_ct, req_bytes, req_parsed, res_ct, res_bytes, res_parsed,
    );

    let (req_w, res_w) = (req_view.presented.window, res_view.presented.window);
    sync_if_changed(
        shown.request_body,
        if form_empty {
            req_view.presented.text
        } else {
            String::new()
        },
    );
    sync_if_changed(
        shown.request_hex,
        if form_empty {
            req_view.presented.hex
        } else {
            Vec::new()
        },
    );
    sync_if_changed(shown.response_body, response.text);
    sync_if_changed(
        shown.response_hex,
        response_hex_for_view(pretty, &preview, res_view.presented.hex),
    );
    sync_if_changed(shown.request_body_bytes, req_view.display_bytes);
    sync_if_changed(shown.response_body_bytes, res_view.display_bytes);
    sync_if_changed(shown.request_note, req_view.presented.note);
    sync_if_changed(shown.response_note, response.note);
    sync_if_changed(shown.request_window, req_w);
    sync_if_changed(shown.response_window, res_w);
    sync_if_changed(shown.request_offset, req_w.offset);
    sync_if_changed(shown.response_offset, res_w.offset);
    sync_if_changed(
        shown.request_full_text,
        if form_empty { req_full } else { None },
    );
    sync_if_changed(shown.response_full_text, res_full);
    let (box_w, box_h) = present::image_pixel_size(&flow.response_body)
        .map(|(w, h)| present::preview_box(w, h))
        .unwrap_or((160, 160));
    sync_if_changed(shown.preview, preview);
    sync_if_changed(shown.preview_w, box_w as f32);
    sync_if_changed(shown.preview_h, box_h as f32);
    sync_if_changed(shown.image_caption, response.caption);
}

fn publish_summary_and_messages(
    shown: &Shown,
    proto_specs: &[crate::rules::ProtoSpec],
    flow: session::Flow,
    lang: Lang,
) {
    let pretty = shown.pretty.get();
    let ttfb = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok());
    let total = flow
        .finished_at
        .and_then(|at| at.duration_since(flow.started).ok());
    sync_if_changed(
        shown.messages,
        message_lines_with_proto(&flow, proto_specs, lang),
    );
    sync_if_changed(
        shown.llm_stream,
        crate::llm_stream::parse_llm_sse_body(
            &flow.response_headers,
            &flow.response_body,
            ttfb,
            total,
        ),
    );
    sync_if_changed(
        shown.metrics,
        present::format_timing(
            flow.started,
            ttfb,
            total,
            flow.req_bytes() as u64,
            flow.res_bytes() as u64,
            lang,
        ),
    );
    sync_if_changed(shown.timing_bar, present::flow_timing_breakdown(&flow));
    sync_if_changed(
        shown.query,
        indexed_annotated_lines(present::query_pairs(&flow.url)),
    );
    let grpc_status = zniff_core::grpc::grpc_status(&flow);
    let grpc_message = zniff_core::grpc::grpc_message(&flow).unwrap_or_default();
    let res_trailers = header_lines(flow.response_trailers(), pretty);
    let relay = flow
        .relay_source()
        .map(session::relay_short)
        .unwrap_or_default();
    let mut badges = flow.rule_hit;
    let gql_badge = present::graphql_operation_label(&flow.path, &flow.request_body).map_or_else(
        String::new,
        |op| {
            let tag = format!("gql:{op}");
            if !badges.is_empty() {
                badges.push(' ');
            }
            badges.push_str(&tag);
            tag
        },
    );
    sync_if_changed(shown.method, flow.method);
    sync_if_changed(shown.url, flow.url);
    sync_if_changed(shown.protocol, flow.protocol.label_in(lang).to_string());
    sync_if_changed(shown.rules, badges);
    sync_if_changed(shown.rule_hits, flow.rule_hits);
    sync_if_changed(shown.gql_badge, gql_badge);
    sync_if_changed(shown.status, flow.status);
    sync_if_changed(shown.grpc_status, grpc_status);
    sync_if_changed(shown.grpc_message, grpc_message);
    sync_if_changed(shown.error, flow.error.unwrap_or_default());
    sync_if_changed(
        shown.request_headers,
        header_lines(&flow.request_headers, pretty),
    );
    sync_if_changed(
        shown.response_headers,
        header_lines(&flow.response_headers, pretty),
    );
    sync_if_changed(shown.response_trailers, res_trailers);
    sync_if_changed(shown.pinned, flow.pinned);
    sync_if_changed(shown.relay, relay);
    if !shown.editing_comment.get() {
        sync_if_changed(shown.comment, flow.comment);
    }
}

fn publish_detail_with_flows(
    shown: &Shown,
    hub: &Hub,
    id: u64,
    snapshot: Option<session::Flow>,
    base_state: Option<session::Flow>,
    lang: Lang,
) {
    let Some(flow) = snapshot else {
        clear_shown(*shown);
        sync_if_changed(shown.phase, Phase::Gone);
        return;
    };
    if flow.is_marker() {
        publish_marker_flow(shown, flow, lang);
        return;
    }
    sync_if_changed(shown.is_marker, false);
    let inspect_slots = resolve_inspect_slots(hub, &flow);
    sync_if_changed(shown.inspect_overview_cards, inspect_slots.overview);
    sync_if_changed(shown.inspect_req_cards, inspect_slots.request);
    sync_if_changed(shown.inspect_res_cards, inspect_slots.response);
    sync_if_changed(
        shown.graphql_info,
        graphql_inspect::inspect_graphql_flow(&flow),
    );
    publish_loading_and_diff(shown, &flow, base_state, lang);
    publish_bodies_and_images(shown, hub, id, &flow, lang);
    sync_ws_state(shown, flow.id, hub.is_ws_active(flow.id));
    #[cfg(not(target_arch = "wasm32"))]
    let proto_specs = hub.proto_specs_for_flow(&flow);
    #[cfg(target_arch = "wasm32")]
    let proto_specs: Vec<crate::rules::ProtoSpec> = Vec::new();
    publish_summary_and_messages(shown, &proto_specs, flow, lang);
    sync_if_changed(shown.phase, Phase::Ready);
}

fn finish_message_lines(
    mut lines: Vec<HeaderLine>,
    truncated: bool,
    lang: Lang,
) -> Vec<HeaderLine> {
    if truncated {
        lines.push(HeaderLine {
            key: lines.len() as u32,
            name: "…".into(),
            value: t(lang, "消息已截断", "Messages truncated").into(),
            hint: None,
        });
    }
    lines
}

#[cfg(test)]
pub(crate) fn message_lines(flow: &crate::session::Flow, lang: Lang) -> Vec<HeaderLine> {
    message_lines_with_proto(flow, &[], lang)
}

fn message_lines_with_proto(
    flow: &crate::session::Flow,
    proto_specs: &[crate::rules::ProtoSpec],
    lang: Lang,
) -> Vec<HeaderLine> {
    if !flow.messages.is_empty() {
        let lines = flow
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| HeaderLine {
                key: i as u32,
                name: format!(
                    "{} {}",
                    direction_name(lang, matches!(m.direction, Direction::Request)),
                    ws_kind(lang, &m.kind)
                ),
                value: m.text.clone(),
                hint: None,
            })
            .collect();
        return finish_message_lines(lines, flow.messages_truncated, lang);
    }
    if zniff_core::grpc::is_grpc_flow(flow) {
        const GRPC_MSG_CAP: usize = 200;
        #[cfg(not(target_arch = "wasm32"))]
        let stream = zniff_core::grpc::decode_grpc_messages_with_proto(flow, proto_specs);
        #[cfg(target_arch = "wasm32")]
        let stream = {
            let _ = proto_specs;
            zniff_core::grpc::decode_grpc_messages(flow)
        };
        if !stream.messages.is_empty() {
            let truncated = stream.truncated || stream.messages.len() > GRPC_MSG_CAP;
            let lines = stream
                .messages
                .into_iter()
                .take(GRPC_MSG_CAP)
                .enumerate()
                .map(|(i, m)| HeaderLine {
                    key: i as u32,
                    name: m.label,
                    value: m.text,
                    hint: m.hint,
                })
                .collect();
            return finish_message_lines(lines, truncated, lang);
        }
    }
    let kind = present::content_type(&flow.response_headers).unwrap_or("");
    if !kind.to_ascii_lowercase().contains("event-stream") {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(&flow.response_body) else {
        return Vec::new();
    };
    const SSE_CAP: usize = 200;
    let events = present::sse_events(text);
    let truncated = events.len() > SSE_CAP;
    let lines = events
        .into_iter()
        .take(SSE_CAP)
        .enumerate()
        .map(|(i, e)| HeaderLine {
            key: i as u32,
            name: e.event,
            value: e.data,
            hint: None,
        })
        .collect();
    finish_message_lines(lines, truncated, lang)
}

pub(crate) fn header_lines(headers: &[(String, String)], pretty: bool) -> Vec<HeaderLine> {
    let sorted;
    let slice = if pretty {
        sorted = {
            let mut copy = headers.to_vec();
            present::sort_headers_pretty(&mut copy);
            copy
        };
        sorted.as_slice()
    } else {
        headers
    };
    let mut lines = Vec::new();
    for (name, value) in slice {
        if pretty && let Some(rows) = present::pretty_cookie_rows(name, value) {
            for (row_name, shown) in rows {
                let (raw_val, hint) = match shown.split_once('\n') {
                    Some((v, h)) => (v.to_string(), Some(h.to_string())),
                    None => (shown, None),
                };
                lines.push(HeaderLine {
                    key: lines.len() as u32,
                    name: row_name,
                    value: raw_val,
                    hint,
                });
            }
            continue;
        }
        lines.push(HeaderLine {
            key: lines.len() as u32,
            name: name.clone(),
            value: value.clone(),
            hint: present::annotate_value(name, value),
        });
    }
    lines
}

pub(crate) use zniff_ui::primitives::{BODY_DISPLAY_CAP, TextWindow};

pub(crate) struct BodyText {
    pub(crate) text: String,
    pub(crate) note: String,
    /// Set for a binary body. The view breaks it into 16 or 32 byte rows.
    pub(crate) hex: Vec<u8>,
    pub(crate) window: TextWindow,
    pub(crate) full_text: Option<Arc<str>>,
    pub(crate) parsed_json: Option<Option<serde_json::Value>>,
}

pub(crate) struct BodyDisplayInput<'a> {
    pub(crate) body: &'a [u8],
    pub(crate) truncated: bool,
    pub(crate) expired: Option<usize>,
    pub(crate) encoding_error: Option<&'a str>,
    pub(crate) content_type: Option<&'a str>,
    pub(crate) pretty: bool,
    pub(crate) lang: Lang,
    pub(crate) offset: usize,
    pub(crate) max_body_mb: u8,
}

pub(crate) fn display_body_with_cap(input: BodyDisplayInput<'_>) -> BodyText {
    let mut presented = body_text_with_cap(
        input.body,
        input.truncated,
        input.expired,
        input.encoding_error,
        input.lang,
        input.offset,
        input.max_body_mb,
    );
    if input.pretty {
        let (decoded, maybe_val) =
            present::pretty_binary_body_with_json(input.content_type, input.body);
        if let Some(decoded) = decoded {
            presented.hex.clear();
            presented.note = present::without_hex_cap_note(&presented.note);
            presented.text = decoded;
            presented.full_text = None;
            presented.parsed_json = Some(maybe_val);
            presented.window = TextWindow {
                offset: 0,
                end: input.body.len(),
                total: input.body.len(),
            };
            return presented;
        }
        if std::str::from_utf8(input.body).is_ok() {
            presented.hex.clear();
        }
        apply_pretty(
            &mut presented,
            input.body,
            input.content_type,
            input.lang,
            input.offset,
        );
    }
    presented
}

pub(crate) fn apply_pretty(
    presented: &mut BodyText,
    body: &[u8],
    content_type: Option<&str>,
    lang: Lang,
    offset: usize,
) {
    let Ok(text) = std::str::from_utf8(body) else {
        return;
    };
    let (pretty, parsed) = present::pretty_body_with_json(content_type, text);
    let (window, slice) = window_text(&pretty, offset);
    presented.text = slice.to_string();
    let extra = (window.has_prev() || window.has_more()).then(|| window_note(lang, window));
    replace_window_note(&mut presented.note, extra);
    presented.full_text =
        (window.has_prev() || window.has_more()).then(|| Arc::from(pretty.into_boxed_str()));
    presented.parsed_json = Some(parsed);
    presented.window = window;
}

pub(crate) fn window_text(text: &str, offset: usize) -> (TextWindow, &str) {
    let total = text.len();
    if total == 0 {
        return (TextWindow::default(), "");
    }
    let mut start = offset.min(total);
    if start == total {
        start = total.saturating_sub(BODY_DISPLAY_CAP);
    }
    if !text.is_char_boundary(start) {
        start = text.floor_char_boundary(start);
    }
    if start >= total {
        start = text.floor_char_boundary(
            total
                .saturating_sub(1)
                .min(total.saturating_sub(BODY_DISPLAY_CAP)),
        );
    }
    let mut end = start.saturating_add(BODY_DISPLAY_CAP).min(total);
    if end < total && !text.is_char_boundary(end) {
        end = text.floor_char_boundary(end);
    }
    if end <= start {
        end = text[start..]
            .chars()
            .next()
            .map_or(total, |ch| start + ch.len_utf8());
    }
    (
        TextWindow {
            offset: start,
            end,
            total,
        },
        &text[start..end],
    )
}

pub(crate) fn window_note(lang: Lang, window: TextWindow) -> String {
    if window.offset == 0 {
        let rest = window.total - window.end;
        return match lang {
            Lang::Zh => format!("界面只显示前 256KB，记录里还有 {rest} 字节。"),
            Lang::En => format!("Showing only the first 256 KB; {rest} more bytes are stored."),
        };
    }
    let start = window.offset + 1;
    match lang {
        Lang::Zh => format!(
            "界面显示第 {start}-{} 字节，共 {} 字节。",
            window.end, window.total
        ),
        Lang::En => format!("Showing bytes {start}-{} of {}.", window.end, window.total),
    }
}

pub(crate) fn is_window_note_line(line: &str) -> bool {
    line.starts_with("界面只显示前 ")
        || line.starts_with("界面显示第 ")
        || line.starts_with("Showing only the first ")
        || line.starts_with("Showing bytes ")
}

pub(crate) fn replace_window_note(note: &mut String, extra: Option<String>) {
    let mut kept: Vec<String> = note
        .lines()
        .filter(|l| !l.is_empty() && !is_window_note_line(l))
        .map(str::to_string)
        .collect();
    if let Some(extra) = extra {
        kept.push(extra);
    }
    *note = kept.join("\n");
}

fn hex_body_preview(body: &[u8], lang: Lang, note: &mut String) -> (String, Vec<u8>) {
    const HEX_CAP: usize = 4096;
    let shown = body.len().min(HEX_CAP);
    let hex = body[..shown].to_vec();
    if body.len() > shown {
        let (s_str, t_str) = (
            present::format_thousands(shown as u64),
            present::format_thousands(body.len() as u64),
        );
        append_note_line(
            note,
            &match lang {
                Lang::Zh => format!("十六进制只显示前 {s_str} 字节，共 {t_str} 字节。"),
                Lang::En => format!("Hex shows the first {s_str} of {t_str} bytes."),
            },
        );
    }
    (hex_display_rows(&hex, 16), hex)
}

#[cfg(test)]
pub(crate) fn body_text(
    body: &[u8],
    truncated: bool,
    expired: Option<usize>,
    encoding_error: Option<&str>,
    lang: Lang,
    offset: usize,
) -> BodyText {
    body_text_with_cap(
        body,
        truncated,
        expired,
        encoding_error,
        lang,
        offset,
        config::DEFAULT_MAX_BODY_MB,
    )
}

pub(crate) fn body_text_with_cap(
    body: &[u8],
    truncated: bool,
    expired: Option<usize>,
    encoding_error: Option<&str>,
    lang: Lang,
    offset: usize,
    max_body_mb: u8,
) -> BodyText {
    let mut note = encoding_error.map_or_else(String::new, |err| {
        format!(
            "{}{err}",
            t(
                lang,
                "解压失败，以下是原始字节。",
                "Decompression failed; showing the raw bytes. "
            )
        )
    });
    if let Some(expired_bytes) = expired {
        let size = format_bytes(expired_bytes);
        append_note_line(
            &mut note,
            &match lang {
                Lang::Zh => format!("大体积 body（{size}）已随临时分片过期或轮转回收。"),
                Lang::En => format!(
                    "Large body ({size}) was reclaimed after temporary segment rotation or expiry."
                ),
            },
        );
    }
    let (mut hex, mut window, mut full_text) = (
        Vec::new(),
        TextWindow {
            offset: 0,
            end: body.len(),
            total: body.len(),
        },
        None,
    );
    let text = if body.is_empty() {
        String::new()
    } else if let Ok(text) = std::str::from_utf8(body) {
        let (sw, slice) = window_text(text, offset);
        window = sw;
        if window.has_prev() || window.has_more() {
            append_note_line(&mut note, &window_note(lang, window));
            full_text = Some(Arc::from(text));
        }
        slice.to_string()
    } else {
        let (rows, slice_hex) = hex_body_preview(body, lang, &mut note);
        hex = slice_hex;
        rows
    };
    if truncated {
        let mb = config::clamp_max_body_mb(max_body_mb);
        let msg = match lang {
            Lang::Zh => format!("body 已超过 {mb} MB，记录被截断，转发仍继续。"),
            Lang::En => {
                format!("The body passed {mb} MB. The record is truncated; forwarding continued.")
            }
        };
        append_note_line(&mut note, &msg);
    }
    BodyText {
        text,
        note,
        hex,
        window,
        full_text,
        parsed_json: None,
    }
}

#[cfg(test)]
#[path = "detail_publish_tests.rs"]
mod tests;
