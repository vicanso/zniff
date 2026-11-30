#[allow(unused_imports)]
use super::*;

fn prepend_body_note(note: &mut String, extra: &str) {
    if extra.is_empty() {
        return;
    }
    if note.is_empty() {
        *note = extra.to_string();
    } else {
        *note = format!("{extra} · {note}");
    }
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
struct PreviewHookOverride {
    body: Option<Vec<u8>>,
    content_type: Option<String>,
    note: Option<String>,
    overview_cards: Vec<crate::hook_spec::PreviewCardNode>,
    side_cards: Vec<crate::hook_spec::PreviewCardNode>,
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_preview_hook_override(
    hub: &Hub,
    flow: &session::Flow,
    is_response: bool,
    pretty: bool,
    lang: Lang,
) -> PreviewHookOverride {
    if !pretty {
        return PreviewHookOverride::default();
    }
    match hub.preview_hook_body(flow, is_response) {
        Some(crate::webhook::PreviewLookup::Ready(Some(res))) => {
            let label = match res.note {
                Some(ref detail) => format!(
                    "{} · {detail}",
                    t(lang, "hook 预览解码", "Decoded by hook preview")
                ),
                None => t(lang, "hook 预览解码", "Decoded by hook preview").to_string(),
            };
            let body = (!res.body.is_empty()).then_some(res.body);
            let note_out = if res.note.is_some() || body.is_some() {
                Some(label)
            } else {
                None
            };
            PreviewHookOverride {
                body,
                content_type: res.content_type,
                note: note_out,
                overview_cards: res.cards,
                side_cards: res.side_cards,
            }
        }
        Some(crate::webhook::PreviewLookup::Pending) => PreviewHookOverride {
            note: Some(
                t(
                    lang,
                    "正在执行 hook 预览解码…",
                    "Running hook preview decode…",
                )
                .to_string(),
            ),
            ..Default::default()
        },
        _ => {
            if let Some(decoded) = hub.decode_proto_body(flow, is_response) {
                let label = format!(
                    "{} · {}",
                    t(lang, ".proto 解码", "Decoded via .proto"),
                    decoded.message_name
                );
                return PreviewHookOverride {
                    body: Some(decoded.json_bytes),
                    content_type: Some("application/json".to_string()),
                    note: Some(label),
                    ..Default::default()
                };
            }
            PreviewHookOverride::default()
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn resolve_preview_hook_override(
    hub: &Hub,
    flow: &session::Flow,
    is_response: bool,
    pretty: bool,
    lang: Lang,
) -> PreviewHookOverride {
    if !pretty {
        return PreviewHookOverride::default();
    }
    let Some(ov) = hub.preview_overrides(flow.id) else {
        return PreviewHookOverride::default();
    };
    let overview_cards = if is_response { Vec::new() } else { ov.overview };
    let Some(side) = (if is_response { ov.res } else { ov.req }) else {
        return PreviewHookOverride {
            overview_cards,
            ..Default::default()
        };
    };
    let body = side.body_bytes().filter(|b| !b.is_empty());
    let note = if side.note.is_some() || body.is_some() {
        Some(match side.note {
            Some(ref detail) => format!(
                "{} · {detail}",
                t(lang, "hook 预览解码", "Decoded by hook preview")
            ),
            None => t(lang, "hook 预览解码", "Decoded by hook preview").to_string(),
        })
    } else {
        None
    };
    PreviewHookOverride {
        body,
        content_type: side.content_type,
        note,
        overview_cards,
        side_cards: side.cards,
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
    let flow = hub.with_session(|session| session.hydrated(id));
    let base_state = baseline
        .filter(|&base| base != id)
        .and_then(|base| hub.with_session(|session| session.hydrated(base)));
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
    let flow = with_active_session(controls, |session| session.hydrated(id));
    let base_state = resolve_baseline_flow(controls, Some(id), baseline);
    publish_detail_with_flows(shown, &controls.hub, id, flow, base_state, lang);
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
        shown.phase.set(Phase::Gone);
        return;
    };
    if flow.is_marker() {
        clear_shown(*shown);
        shown.is_marker.set(true);
        shown.method.set(flow.method);
        shown.url.set(flow.path);
        shown.protocol.set(flow.protocol.label_in(lang).to_string());
        shown.metrics.set(present::format_clock(flow.started));
        shown.pinned.set(flow.pinned);
        shown.phase.set(Phase::Ready);
        return;
    }
    shown.is_marker.set(false);
    let unloaded = flow.detail_unloaded();
    let pending = flow.detail_pending();
    let req_headers_loading = unloaded || (pending && flow.request_headers.is_empty());
    let res_headers_loading = pending
        && flow.response_headers.is_empty()
        && (flow.status.is_some() || flow.response_at.is_some() || flow.res_bytes() > 0);
    let req_body_loading = pending
        && flow.req_bytes() > 0
        && flow.request_body.is_empty()
        && flow.request_expired.is_none()
        && flow.request_encoding_error.is_none();
    let res_body_loading = pending
        && flow.res_bytes() > 0
        && flow.response_body.is_empty()
        && flow.response_expired.is_none()
        && flow.response_encoding_error.is_none();
    let messages_loading = unloaded && flow.protocol == session::Protocol::WebSocket;
    let diff_loading = base_state
        .as_ref()
        .is_some_and(|base| unloaded || base.detail_unloaded());
    let diff_baseline_label = match &base_state {
        Some(base) => {
            let target = if base.path.is_empty() {
                base.host.as_str()
            } else {
                base.path.as_str()
            };
            format!("#{} {} {target}", base.id, base.method)
        }
        None => String::new(),
    };
    let (diff_old, diff_new) = match base_state {
        Some(base) if !diff_loading => {
            let scope = shown.diff_scope.get();
            (
                present::flow_snapshot_scoped(&base, lang, scope),
                present::flow_snapshot_scoped(&flow, lang, scope),
            )
        }
        _ => (String::new(), String::new()),
    };
    let diff = if diff_old.is_empty() {
        String::new()
    } else {
        "1".to_string()
    };
    let messages = message_lines(&flow, lang);
    let pretty = shown.pretty.get();
    let request_type = present::content_type(&flow.request_headers);
    let response_type = present::content_type(&flow.response_headers);
    let req_ov = resolve_preview_hook_override(hub, &flow, false, pretty, lang);
    let res_ov = resolve_preview_hook_override(hub, &flow, true, pretty, lang);
    let live_views = hub.live_hook_views(flow.id);
    let mut combined_cards =
        crate::hook_view_store::merge_view_nodes(&live_views.overview, &req_ov.overview_cards);
    combined_cards =
        crate::hook_view_store::merge_view_nodes(&combined_cards, &res_ov.overview_cards);
    let req_hook_cards =
        crate::hook_view_store::merge_view_nodes(&live_views.req, &req_ov.side_cards);
    let res_hook_cards =
        crate::hook_view_store::merge_view_nodes(&live_views.res, &res_ov.side_cards);
    if shown.hook_cards.with(|cur| *cur != combined_cards) {
        shown.hook_cards.set(combined_cards);
    }
    if shown.req_hook_cards.with(|cur| *cur != req_hook_cards) {
        shown.req_hook_cards.set(req_hook_cards);
    }
    if shown.res_hook_cards.with(|cur| *cur != res_hook_cards) {
        shown.res_hook_cards.set(res_hook_cards);
    }
    let (req_preview_body, req_preview_ct, req_preview_note) =
        (req_ov.body, req_ov.content_type, req_ov.note);
    let (res_preview_body, res_preview_ct, res_preview_note) =
        (res_ov.body, res_ov.content_type, res_ov.note);
    let req_body_bytes = req_preview_body.as_deref().unwrap_or(&flow.request_body);
    let res_body_bytes = res_preview_body.as_deref().unwrap_or(&flow.response_body);
    let req_display_bytes = effective_body_bytes(
        req_body_bytes.len(),
        flow.req_bytes(),
        flow.request_truncated,
    );
    let res_display_bytes = effective_body_bytes(
        res_body_bytes.len(),
        flow.res_bytes(),
        flow.response_truncated,
    );
    let req_effective_type = req_preview_ct.as_deref().or(request_type);
    let res_effective_type = res_preview_ct.as_deref().or(response_type);
    let is_tunnel = flow.protocol == session::Protocol::Tunnel;
    let mut request = display_body(
        req_body_bytes,
        if is_tunnel {
            false
        } else {
            flow.request_truncated
        },
        flow.request_expired,
        flow.request_encoding_error.as_deref(),
        req_effective_type,
        pretty,
        lang,
        shown.request_offset.get(),
    );
    if let Some(extra) = req_preview_note {
        prepend_body_note(&mut request.note, &extra);
    }
    if is_tunnel && !req_body_bytes.is_empty() {
        prepend_body_note(
            &mut request.note,
            tunnel_sample_note(flow.request_truncated, lang),
        );
    }
    let mut response = display_body(
        res_body_bytes,
        if is_tunnel {
            false
        } else {
            flow.response_truncated
        },
        flow.response_expired,
        flow.response_encoding_error.as_deref(),
        res_effective_type,
        pretty,
        lang,
        shown.response_offset.get(),
    );
    if let Some(extra) = res_preview_note {
        prepend_body_note(&mut response.note, &extra);
    }
    if is_tunnel && !res_body_bytes.is_empty() {
        prepend_body_note(
            &mut response.note,
            tunnel_sample_note(flow.response_truncated, lang),
        );
    }
    let response_hex = response.hex;
    let request_window = request.window;
    let response_window = response.window;
    let preview = image_preview_path(id, &flow);
    let response = present::image_body(
        pretty,
        !preview.is_empty(),
        response.text,
        response.note,
        flow.response_body.len(),
        lang,
    );
    let ttfb = flow
        .response_at
        .and_then(|at| at.duration_since(flow.started).ok());
    let total = flow
        .finished_at
        .and_then(|at| at.duration_since(flow.started).ok());
    let llm_summary = crate::llm_stream::parse_llm_sse_body(
        &flow.response_headers,
        &flow.response_body,
        ttfb,
        total,
    );
    shown.metrics.set(present::format_timing(
        flow.started,
        ttfb,
        total,
        flow.req_bytes() as u64,
        flow.res_bytes() as u64,
        lang,
    ));
    shown.timing_bar.set(present::flow_timing_breakdown(&flow));
    shown.query.set(
        present::query_pairs(&flow.url)
            .into_iter()
            .enumerate()
            .map(|(index, (name, value))| {
                let hint = present::annotate_value(&name, &value);
                HeaderLine {
                    key: index as u32,
                    name,
                    value,
                    hint,
                }
            })
            .collect(),
    );
    shown.method.set(flow.method);
    shown.url.set(flow.url);
    shown.protocol.set(flow.protocol.label_in(lang).to_string());
    let mut badges = flow.rule_hit.clone();
    let gql_badge =
        if let Some(op_label) = present::graphql_operation_label(&flow.path, &flow.request_body) {
            let tag = format!("gql:{op_label}");
            if badges.is_empty() {
                badges = tag.clone();
            } else {
                badges.push(' ');
                badges.push_str(&tag);
            }
            tag
        } else {
            String::new()
        };
    shown.rules.set(badges);
    shown.rule_hits.set(flow.rule_hits.clone());
    shown.gql_badge.set(gql_badge);
    shown.status.set(flow.status);
    shown.error.set(flow.error.clone().unwrap_or_default());
    shown
        .request_headers
        .set(header_lines(&flow.request_headers, pretty));
    shown
        .response_headers
        .set(header_lines(&flow.response_headers, pretty));
    let form = if pretty {
        present::multipart_pairs(request_type, &flow.request_body)
            .or_else(|| {
                std::str::from_utf8(&flow.request_body)
                    .ok()
                    .filter(|text| present::is_form(request_type, text))
                    .map(present::form_pairs)
            })
            .map(|pairs| {
                pairs
                    .into_iter()
                    .enumerate()
                    .map(|(index, (name, value))| {
                        let hint = present::annotate_value(&name, &value);
                        HeaderLine {
                            key: index as u32,
                            name,
                            value,
                            hint,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    shown.request_form.set(form);
    shown
        .request_language
        .set(if shown.request_form.with(Vec::is_empty) {
            present::editor_language(req_effective_type, &request.text)
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        });
    shown.response_language.set(
        present::editor_language(res_effective_type, &response.text)
            .unwrap_or("")
            .to_string(),
    );
    shown.request_doc.set(present::parse_text_view_doc(
        req_effective_type,
        req_body_bytes,
    ));
    shown.response_doc.set(present::parse_text_view_doc(
        res_effective_type,
        res_body_bytes,
    ));
    let req_is_form = present::multipart_pairs(req_effective_type, req_body_bytes).is_some()
        || std::str::from_utf8(req_body_bytes)
            .ok()
            .is_some_and(|text| present::is_form(req_effective_type, text));
    update_json_body_signal(
        shown.request_json,
        id,
        req_effective_type,
        req_body_bytes,
        req_is_form,
    );
    update_json_body_signal(
        shown.response_json,
        id,
        res_effective_type,
        res_body_bytes,
        false,
    );
    shown
        .request_body
        .set(if shown.request_form.with(Vec::is_empty) {
            request.text
        } else {
            String::new()
        });
    shown
        .request_hex
        .set(if shown.request_form.with(Vec::is_empty) {
            request.hex
        } else {
            Vec::new()
        });
    shown.response_body.set(response.text);
    shown
        .response_hex
        .set(response_hex_for_view(pretty, &preview, response_hex));
    shown.request_body_bytes.set(req_display_bytes);
    shown.response_body_bytes.set(res_display_bytes);
    shown.request_note.set(request.note);
    shown.response_note.set(response.note);
    if shown.request_window.get_untracked() != request_window {
        shown.request_window.set(request_window);
    }
    if shown.response_window.get_untracked() != response_window {
        shown.response_window.set(response_window);
    }
    if shown.request_offset.get_untracked() != request_window.offset {
        shown.request_offset.set(request_window.offset);
    }
    if shown.response_offset.get_untracked() != response_window.offset {
        shown.response_offset.set(response_window.offset);
    }
    let (box_w, box_h) = present::image_pixel_size(&flow.response_body)
        .map(|(w, h)| present::preview_box(w, h))
        .unwrap_or((160, 160));
    shown.preview.set(preview);
    shown.preview_w.set(box_w as f32);
    shown.preview_h.set(box_h as f32);
    shown.image_caption.set(response.caption);
    shown.messages.set(messages);
    shown.llm_stream.set(llm_summary);
    shown.diff.set(diff);
    shown.diff_old.set(diff_old);
    shown.diff_new.set(diff_new);
    shown.diff_baseline_label.set(diff_baseline_label);
    shown.req_headers_loading.set(req_headers_loading);
    shown.res_headers_loading.set(res_headers_loading);
    shown.req_body_loading.set(req_body_loading);
    shown.res_body_loading.set(res_body_loading);
    shown.messages_loading.set(messages_loading);
    shown.diff_loading.set(diff_loading);
    shown.pinned.set(flow.pinned);
    shown.relay.set(
        flow.relay_source
            .as_deref()
            .map(session::relay_short)
            .unwrap_or_default(),
    );
    if !shown.editing_comment.get() {
        shown.comment.set(flow.comment);
    }
    shown.phase.set(Phase::Ready);
}

pub(crate) fn message_lines(flow: &crate::session::Flow, lang: Lang) -> Vec<HeaderLine> {
    if !flow.messages.is_empty() {
        let mut lines = flow
            .messages
            .iter()
            .enumerate()
            .map(|(index, message)| {
                let who = direction_name(lang, matches!(message.direction, Direction::Request));
                HeaderLine {
                    key: index as u32,
                    name: format!("{who} {}", ws_kind(lang, &message.kind)),
                    value: message.text.clone(),
                    hint: None,
                }
            })
            .collect::<Vec<_>>();
        if flow.messages_truncated {
            let key = lines.len() as u32;
            lines.push(HeaderLine {
                key,
                name: "…".into(),
                value: t(lang, "消息已截断", "Messages truncated").into(),
                hint: None,
            });
        }
        return lines;
    }
    let kind = present::content_type(&flow.response_headers).unwrap_or("");
    if !kind.to_ascii_lowercase().contains("event-stream") {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(&flow.response_body) else {
        return Vec::new();
    };
    // Same cap as WebSocket messages: each event is a view in the message card.
    const SSE_CAP: usize = 200;
    let events = present::sse_events(text);
    let truncated = events.len() > SSE_CAP;
    let mut lines: Vec<HeaderLine> = events
        .into_iter()
        .take(SSE_CAP)
        .enumerate()
        .map(|(index, event)| HeaderLine {
            key: index as u32,
            name: event.event,
            value: event.data,
            hint: None,
        })
        .collect();
    if truncated {
        let key = lines.len() as u32;
        lines.push(HeaderLine {
            key,
            name: "…".into(),
            value: t(lang, "消息已截断", "Messages truncated").into(),
            hint: None,
        });
    }
    lines
}

pub(crate) fn header_lines(headers: &[(String, String)], pretty: bool) -> Vec<HeaderLine> {
    let sorted;
    let headers = if pretty {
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
    for (name, value) in headers {
        if pretty && let Some(rows) = present::pretty_cookie_rows(name, value) {
            for (row_name, shown) in rows {
                let (raw_val, hint) = match shown.split_once('\n') {
                    Some((v, h)) => (v.to_string(), Some(h.to_string())),
                    None => (shown, None),
                };
                let key = lines.len() as u32;
                lines.push(HeaderLine {
                    key,
                    name: row_name,
                    value: raw_val,
                    hint,
                });
            }
            continue;
        }
        let key = lines.len() as u32;
        lines.push(HeaderLine {
            key,
            name: name.clone(),
            value: value.clone(),
            hint: present::annotate_value(name, value),
        });
    }
    lines
}

/// One page of a UTF-8 body in the detail pane. The record can be up to 1 MB.
pub(crate) const BODY_DISPLAY_CAP: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextWindow {
    pub(crate) offset: usize,
    pub(crate) end: usize,
    pub(crate) total: usize,
}

impl TextWindow {
    pub(crate) fn has_prev(self) -> bool {
        self.offset > 0
    }

    pub(crate) fn has_more(self) -> bool {
        self.end < self.total
    }
}

pub(crate) struct BodyText {
    pub(crate) text: String,
    pub(crate) note: String,
    /// Set for a binary body. The view breaks it into 16 or 32 byte rows.
    pub(crate) hex: Vec<u8>,
    pub(crate) window: TextWindow,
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
        if let Some(decoded) = present::pretty_binary_body(content_type, body) {
            presented.hex.clear();
            presented.note = present::without_hex_cap_note(&presented.note);
            presented.text = decoded;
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
    let pretty = present::pretty_body(content_type, text);
    let (window, slice) = window_text(&pretty, offset);
    presented.text = slice.to_string();
    let extra = if window.has_prev() || window.has_more() {
        Some(window_note(lang, window))
    } else {
        None
    };
    replace_window_note(&mut presented.note, extra);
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
            .map(|ch| start + ch.len_utf8())
            .unwrap_or(total);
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
    let mut kept = Vec::new();
    for line in note.lines() {
        if !line.is_empty() && !is_window_note_line(line) {
            kept.push(line.to_string());
        }
    }
    if let Some(extra) = extra {
        kept.push(extra);
    }
    *note = kept.join("\n");
}

pub(crate) fn body_text(
    body: &[u8],
    truncated: bool,
    expired: Option<usize>,
    encoding_error: Option<&str>,
    lang: Lang,
    offset: usize,
) -> BodyText {
    let mut note = String::new();
    let mut hex = Vec::new();
    if let Some(error) = encoding_error {
        note.push_str(t(
            lang,
            "解压失败，以下是原始字节。",
            "Decompression failed; showing the raw bytes. ",
        ));
        note.push_str(error);
    }
    if let Some(expired_bytes) = expired {
        if !note.is_empty() {
            note.push('\n');
        }
        let size = format_bytes(expired_bytes);
        note.push_str(&match lang {
            Lang::Zh => format!("大体积 body（{size}）已随临时分片过期或轮转回收。"),
            Lang::En => format!(
                "Large body ({size}) was reclaimed after temporary segment rotation or expiry."
            ),
        });
    }
    let mut window = TextWindow {
        offset: 0,
        end: body.len(),
        total: body.len(),
    };
    let text = if body.is_empty() {
        String::new()
    } else if let Ok(text) = std::str::from_utf8(body) {
        let (slice_window, slice) = window_text(text, offset);
        window = slice_window;
        if window.has_prev() || window.has_more() {
            if !note.is_empty() {
                note.push('\n');
            }
            note.push_str(&window_note(lang, window));
        }
        slice.to_string()
    } else {
        const HEX_CAP: usize = 4096;
        let shown = body.len().min(HEX_CAP);
        hex = body[..shown].to_vec();
        let out = hex_display_rows(&hex, 16);
        if body.len() > shown {
            if !note.is_empty() {
                note.push('\n');
            }
            let shown_str = present::format_thousands(shown as u64);
            let total_str = present::format_thousands(body.len() as u64);
            note.push_str(&match lang {
                Lang::Zh => format!("十六进制只显示前 {shown_str} 字节，共 {total_str} 字节。"),
                Lang::En => format!("Hex shows the first {shown_str} of {total_str} bytes."),
            });
        }
        out
    };
    if truncated {
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(t(
            lang,
            "body 已超过 1 MB，记录被截断，转发仍继续。",
            "The body passed 1 MB. The record is truncated; forwarding continued.",
        ));
    }
    BodyText {
        text,
        note,
        hex,
        window,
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
            req_doc_preview: signal(false),
            res_doc_preview: signal(false),
            request_json: signal(None),
            response_json: signal(None),
            req_json_tree: signal(false),
            res_json_tree: signal(false),
            request_form: signal(Vec::new()),
            request_note: signal(String::new()),
            response_note: signal(String::new()),
            hook_cards: signal(Vec::new()),
            req_hook_cards: signal(Vec::new()),
            res_hook_cards: signal(Vec::new()),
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
        let hub = Arc::new(Hub::new(ca).expect("hub"));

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
}
