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
            let scope = shown.diff_scope.get();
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
            && flow.request_expired.is_none()
            && flow.request_encoding_error.is_none(),
    );
    sync_if_changed(
        shown.res_body_loading,
        pending
            && flow.res_bytes() > 0
            && flow.response_body.is_empty()
            && flow.response_expired.is_none()
            && flow.response_encoding_error.is_none(),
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
            flow.response_expired,
            flow.response_encoding_error.as_deref(),
            &flow.response_headers,
        )
    } else {
        (
            &flow.request_body,
            flow.req_bytes(),
            flow.request_truncated,
            flow.request_expired,
            flow.request_encoding_error.as_deref(),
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
    let mut presented = display_body(
        body_bytes,
        !is_tunnel && truncated,
        expired,
        encoding_error,
        effective_type,
        pretty,
        lang,
        offset,
    );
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

fn publish_summary_and_messages(shown: &Shown, flow: session::Flow, lang: Lang) {
    let pretty = shown.pretty.get();
    let ttfb = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok());
    let total = flow
        .finished_at
        .and_then(|at| at.duration_since(flow.started).ok());
    sync_if_changed(shown.messages, message_lines(&flow, lang));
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
    sync_if_changed(shown.error, flow.error.unwrap_or_default());
    sync_if_changed(
        shown.request_headers,
        header_lines(&flow.request_headers, pretty),
    );
    sync_if_changed(
        shown.response_headers,
        header_lines(&flow.response_headers, pretty),
    );
    sync_if_changed(shown.pinned, flow.pinned);
    sync_if_changed(
        shown.relay,
        flow.relay_source
            .as_deref()
            .map(session::relay_short)
            .unwrap_or_default(),
    );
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
    publish_loading_and_diff(shown, &flow, base_state, lang);
    publish_bodies_and_images(shown, hub, id, &flow, lang);
    publish_summary_and_messages(shown, flow, lang);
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

pub(crate) fn message_lines(flow: &crate::session::Flow, lang: Lang) -> Vec<HeaderLine> {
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn display_body(
    body: &[u8],
    truncated: bool,
    expired: Option<usize>,
    encoding_error: Option<&str>,
    content_type: Option<&str>,
    pretty: bool,
    lang: Lang,
    offset: usize,
) -> BodyText {
    let mut presented = body_text(body, truncated, expired, encoding_error, lang, offset);
    if pretty {
        let (decoded, maybe_val) = present::pretty_binary_body_with_json(content_type, body);
        if let Some(decoded) = decoded {
            presented.hex.clear();
            presented.note = present::without_hex_cap_note(&presented.note);
            presented.text = decoded;
            presented.full_text = None;
            presented.parsed_json = Some(maybe_val);
            presented.window = TextWindow {
                offset: 0,
                end: body.len(),
                total: body.len(),
            };
            return presented;
        }
        if std::str::from_utf8(body).is_ok() {
            presented.hex.clear();
        }
        apply_pretty(&mut presented, body, content_type, lang, offset);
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

pub(crate) fn body_text(
    body: &[u8],
    truncated: bool,
    expired: Option<usize>,
    encoding_error: Option<&str>,
    lang: Lang,
    offset: usize,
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
        append_note_line(
            &mut note,
            t(
                lang,
                "body 已超过 1 MB，记录被截断，转发仍继续。",
                "The body passed 1 MB. The record is truncated; forwarding continued.",
            ),
        );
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
mod tests {
    use super::*;
    use nsh_core::element::{Runtime, create_root};

    fn blank_shown() -> Shown {
        Shown {
            phase: signal(Phase::Empty),
            method: signal(String::new()),
            url: signal(String::new()),
            protocol: signal(String::new()),
            rules: signal(String::new()),
            rule_hits: signal(Vec::new()),
            gql_badge: signal(String::new()),
            status: signal(None),
            error: signal(String::new()),
            request_headers: signal(Vec::new()),
            response_headers: signal(Vec::new()),
            request_body: signal(String::new()),
            response_body: signal(String::new()),
            request_body_bytes: signal(0),
            response_body_bytes: signal(0),
            request_hex: signal(Vec::new()),
            response_hex: signal(Vec::new()),
            pane_width: signal(0.0),
            request_language: signal(String::new()),
            response_language: signal(String::new()),
            request_doc: signal(None),
            response_doc: signal(None),
            request_doc_source: signal(None),
            response_doc_source: signal(None),
            req_doc_preview: signal(false),
            res_doc_preview: signal(false),
            request_json: signal(None),
            response_json: signal(None),
            req_json_tree: signal(false),
            res_json_tree: signal(false),
            request_form: signal(Vec::new()),
            request_note: signal(String::new()),
            response_note: signal(String::new()),
            inspect_overview_cards: signal(Vec::new()),
            inspect_req_cards: signal(Vec::new()),
            inspect_res_cards: signal(Vec::new()),
            metrics: signal(String::new()),
            timing_bar: signal(present::TimingBreakdown::default()),
            query: signal(Vec::new()),
            preview: signal(String::new()),
            preview_w: signal(0.0),
            preview_h: signal(0.0),
            image_caption: signal(String::new()),
            pretty: signal(true),
            default_json_tree: signal(false),
            messages: signal(Vec::new()),
            llm_stream: signal(None),
            msg_llm_view: signal(true),
            diff: signal(String::new()),
            diff_old: signal(String::new()),
            diff_new: signal(String::new()),
            diff_baseline_label: signal(String::new()),
            diff_scope: signal(0_u8),
            pinned: signal(false),
            is_marker: signal(false),
            comment: signal(String::new()),
            editing_comment: signal(false),
            repeating: signal(false),
            repeat_count: signal("1".into()),
            repeat_interval: signal("0".into()),
            repeat_concurrency: signal("1".into()),
            req_search: signal(String::new()),
            res_search: signal(String::new()),
            msg_search: signal(String::new()),
            msg_dir: signal(0),
            msg_kind: signal(0),
            relay: signal(String::new()),
            request_offset: signal(0),
            response_offset: signal(0),
            request_window: signal(TextWindow::default()),
            response_window: signal(TextWindow::default()),
            request_full_text: signal(None),
            response_full_text: signal(None),
            req_headers_loading: signal(false),
            res_headers_loading: signal(false),
            req_body_loading: signal(false),
            res_body_loading: signal(false),
            messages_loading: signal(false),
            diff_loading: signal(false),
        }
    }

    #[test]
    fn detail_publish_metrics_fall_back_to_req_and_res_bytes_for_synthetic_spilled_and_tunnel() {
        let dir =
            std::env::temp_dir().join(format!("zniff-detail-publish-bytes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(crate::ca::Ca::open(&dir).expect("ca"));
        let hub = Arc::new(new_desktop_hub(ca).expect("hub"));

        // 1. Flow with bodies only (wire request_bytes/response_bytes == 0, e.g. imported/synthetic).
        let id_inline = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/api/map-target".into(),
            url: "http://api.vicanso.dev/api/map-target".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        let req_payload = br#"{"hello":"ok"}"#;
        let res_payload = br#"{"mock":true,"source":"map-local","n":42}"#;
        assert_eq!(req_payload.len(), 14);
        assert_eq!(res_payload.len(), 41);
        hub.set_response_for_test(
            id_inline,
            202,
            vec![("Content-Type".into(), "application/json".into())],
        );
        hub.append_body_bytes_for_test(id_inline, session::Direction::Request, req_payload);
        hub.append_body_bytes_for_test(id_inline, session::Direction::Response, res_payload);
        hub.mark_finished(id_inline);

        // 2. Spilled response (> 16 KB) with wire response_bytes == 0.
        let id_spilled = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "static.vicanso.dev".into(),
            path: "/assets/bundle.js".into(),
            url: "http://static.vicanso.dev/assets/bundle.js".into(),
            request_headers: Vec::new(),
        });
        let spilled_payload = vec![b's'; 20 * 1024];
        hub.set_response_for_test(id_spilled, 200, Vec::new());
        hub.append_body_bytes_for_test(id_spilled, session::Direction::Response, &spilled_payload);
        hub.mark_finished(id_spilled);
        hub.with_session(|s| {
            let f = s.get(id_spilled).unwrap();
            assert_eq!(f.response_bytes, 0);
            assert!(f.response_spill.is_some());
        });

        // 3. Compressed HTTP flow preserves wire bytes in metrics while body bytes shows decoded len.
        let id_wire = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/api/gzip".into(),
            url: "http://api.vicanso.dev/api/gzip".into(),
            request_headers: Vec::new(),
        });
        hub.with_session(|s| {
            s.set_response(id_wire, 200, Vec::new(), None);
            s.add_transfer(id_wire, session::Direction::Response, 200);
            s.append_body(id_wire, session::Direction::Response, &vec![b'g'; 1000]);
        });
        hub.mark_finished(id_wire);

        // 4. Non-HTTP tunnel with 4 KB sampled bodies and larger wire counters keeps full wire sizes.
        let id_tunnel = hub.open(session::FlowDraft {
            protocol: session::Protocol::Tunnel,
            method: "TCP".into(),
            host: "tcp.vicanso.dev".into(),
            path: "tcp.vicanso.dev:9000".into(),
            url: "tcp://tcp.vicanso.dev:9000".into(),
            request_headers: Vec::new(),
        });
        hub.with_session(|s| {
            s.add_transfer(id_tunnel, session::Direction::Request, 5200);
            s.add_transfer(id_tunnel, session::Direction::Response, 5400);
            s.append_body_capped(
                id_tunnel,
                session::Direction::Request,
                &vec![b'q'; 5200],
                session::TUNNEL_SAMPLE_CAP,
            );
            s.append_body_capped(
                id_tunnel,
                session::Direction::Response,
                &vec![b'r'; 5400],
                session::TUNNEL_SAMPLE_CAP,
            );
        });
        hub.mark_finished(id_tunnel);

        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let hub_run = Arc::clone(&hub);
        let (owner, ()) = create_root(move || {
            let shown = blank_shown();

            publish_detail(&shown, &hub_run, Some(id_inline), Lang::Zh, None);
            let metrics = shown.metrics.get();
            assert!(metrics.contains("请求 14 B"), "{metrics}");
            assert!(metrics.contains("响应 41 B"), "{metrics}");
            assert_eq!(shown.response_body_bytes.get(), 41);

            publish_detail(&shown, &hub_run, Some(id_spilled), Lang::Zh, None);
            let metrics = shown.metrics.get();
            assert!(metrics.contains("响应 20.0 KB"), "{metrics}");
            assert_eq!(shown.response_body_bytes.get(), 20 * 1024);

            publish_detail(&shown, &hub_run, Some(id_wire), Lang::Zh, None);
            let metrics = shown.metrics.get();
            assert!(metrics.contains("响应 200 B"), "{metrics}");
            assert_eq!(shown.response_body_bytes.get(), 1000);

            publish_detail(&shown, &hub_run, Some(id_tunnel), Lang::Zh, None);
            let metrics = shown.metrics.get();
            assert!(metrics.contains("请求 5.1 KB"), "{metrics}");
            assert!(metrics.contains("响应 5.3 KB"), "{metrics}");
        });
        owner.dispose();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detail_publish_caches_paged_text_and_defers_doc_until_preview() {
        let dir =
            std::env::temp_dir().join(format!("zniff-detail-publish-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(crate::ca::Ca::open(&dir).expect("ca"));
        let hub = Arc::new(new_desktop_hub(ca).expect("hub"));

        let big_json = format!(
            "{{\"pad\":\"{}\",\"needle\":\"vicanso.dev\"}}",
            "x".repeat(BODY_DISPLAY_CAP)
        );
        let id_big = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/big".into(),
            url: "https://api.vicanso.dev/big".into(),
            request_headers: Vec::new(),
        });
        hub.set_response_for_test(
            id_big,
            200,
            vec![("content-type".into(), "application/json".into())],
        );
        hub.append_body_bytes_for_test(id_big, session::Direction::Response, big_json.as_bytes());
        hub.mark_finished(id_big);

        let id_html = hub.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "test.vicanso.dev".into(),
            path: "/doc".into(),
            url: "https://test.vicanso.dev/doc".into(),
            request_headers: Vec::new(),
        });
        hub.set_response_for_test(
            id_html,
            200,
            vec![("content-type".into(), "text/html".into())],
        );
        hub.append_body_bytes_for_test(
            id_html,
            session::Direction::Response,
            b"<h1>Hello Vicanso</h1><p>World</p>",
        );
        hub.mark_finished(id_html);

        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let hub_run = Arc::clone(&hub);
        let (owner, ()) = create_root(move || {
            let shown = blank_shown();
            publish_detail(&shown, &hub_run, Some(id_big), Lang::En, None);
            assert!(shown.response_full_text.with(Option::is_some));
            assert!(shown.response_json.with(Option::is_some));
            assert!(
                find_next_body_match_page(shown, true, "vicanso.dev")
                    .is_some_and(|off| off >= BODY_DISPLAY_CAP)
            );

            // HTML doc parsing stays skipped while res_doc_preview is false, but doc_source is cached.
            publish_detail(&shown, &hub_run, Some(id_html), Lang::En, None);
            assert!(shown.response_doc_source.with(Option::is_some));
            assert!(shown.response_doc.with(Option::is_none));
            assert!(shown.response_full_text.with(Option::is_none));

            // Enabling preview flag parses doc on publish.
            shown.res_doc_preview.set(true);
            publish_detail(&shown, &hub_run, Some(id_html), Lang::En, None);
            assert!(shown.response_doc.with(Option::is_some));
        });
        owner.dispose();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
