//! State helpers for composing requests/responses, resetting inspector state, and closing sequence views.

#[allow(unused_imports)]
use super::*;

pub(crate) fn current_ui_lang_or_en() -> Lang {
    if nsh_core::prelude::try_os().is_some() {
        ui_lang(ui_langs())
    } else {
        Lang::En
    }
}

pub(crate) fn apply_url_edit(compose: Compose, text: &str) {
    if looks_like_curl(text)
        && let Some(parsed) = present::parse_curl(text)
    {
        apply_parsed_curl(compose, parsed);
        return;
    }
    compose.url.set(text.to_string());
}

fn apply_parsed_curl(compose: Compose, parsed: present::CurlRequest) {
    if parsed.form_parts.is_empty() {
        set_compose_draft(
            compose,
            parsed.method,
            parsed.url,
            header_text(&parsed.headers),
            parsed.body,
        );
        return;
    }
    compose.method.set(parsed.method);
    compose.url.set(parsed.url);
    compose.headers.set(header_text(&parsed.headers));
    compose.body.set(parsed.body);
    let rows = parsed
        .form_parts
        .iter()
        .map(ComposeMultipartRow::from_curl)
        .collect();
    compose.multipart_parts.set(rows);
    compose.body_mode.set(ComposeBodyMode::Multipart);
    compose.multipart_error.set(String::new());
}

pub(crate) fn looks_like_curl(text: &str) -> bool {
    let text = text.trim_start();
    text == "curl"
        || text.starts_with("curl ")
        || text.starts_with("curl\t")
        || text.starts_with("curl\n")
        || text.starts_with("curl\r")
}

pub(crate) fn parse_status_code(text: &str) -> Option<u16> {
    let code = text.split_whitespace().next()?.parse::<u16>().ok()?;
    (100..600).contains(&code).then_some(code)
}

pub(crate) fn edited_status(compose: Compose) -> Option<u16> {
    compose
        .response
        .get()
        .then(|| parse_status_code(&compose.status.get()))
        .flatten()
}

pub(super) fn set_compose_draft(
    compose: Compose,
    method: String,
    url: String,
    headers: String,
    body: String,
) {
    compose.method.set(method);
    compose.url.set(url);
    compose.headers.set(headers);
    compose.body.set(body);
    compose.body_mode.set(ComposeBodyMode::Raw);
    compose.multipart_parts.set(Vec::new());
    compose.multipart_error.set(String::new());
}

pub(crate) fn clear_compose_draft(compose: Compose) {
    set_compose_draft(
        compose,
        "GET".to_string(),
        String::new(),
        String::new(),
        String::new(),
    );
    compose.draft_saved.set((
        "GET".to_string(),
        String::new(),
        String::new(),
        String::new(),
    ));
    compose
        .multipart_draft_saved
        .set((ComposeBodyMode::Raw, Vec::new()));
}

pub(crate) fn sync_compose_new_draft(compose: Compose, selected_id: Option<u64>) {
    if compose.composing.get() && !compose.response.get() && selected_id.is_none() {
        let draft = (
            compose.method.get(),
            compose.url.get(),
            compose.headers.get(),
            compose.body.get(),
        );
        let mp_draft = (compose.body_mode.get(), compose.multipart_parts.get());
        untracked(|| {
            compose.draft_saved.set(draft);
            compose.multipart_draft_saved.set(mp_draft);
        });
    }
}

pub(crate) fn switch_compose_body_mode(compose: Compose, next: ComposeBodyMode) {
    if compose.body_mode.get_untracked() == next {
        return;
    }
    compose.multipart_error.set(String::new());
    if next == ComposeBodyMode::Multipart && compose.multipart_parts.with_untracked(Vec::is_empty) {
        compose
            .multipart_parts
            .set(vec![ComposeMultipartRow::new_text()]);
    }
    compose.body_mode.set(next);
}

pub(crate) fn add_multipart_part(compose: Compose) {
    compose.multipart_error.set(String::new());
    compose
        .multipart_parts
        .update(|rows| rows.push(ComposeMultipartRow::new_text()));
}

pub(crate) fn remove_multipart_part(compose: Compose, row_id: u64) {
    compose.multipart_error.set(String::new());
    compose
        .multipart_parts
        .update(|rows| rows.retain(|row| row.id != row_id));
}

pub(crate) fn update_multipart_part(
    compose: Compose,
    row_id: u64,
    mutate: impl FnOnce(&mut ComposeMultipartRow),
) {
    compose.multipart_error.set(String::new());
    compose.multipart_parts.update(|rows| {
        if let Some(row) = rows.iter_mut().find(|r| r.id == row_id) {
            mutate(row);
        }
    });
}

pub(crate) struct ComposeSubmission {
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    pub(crate) headers_text: String,
    pub(crate) history_body: String,
}

pub(crate) fn build_compose_payload(
    compose: Compose,
    lang: Lang,
) -> Result<ComposeSubmission, String> {
    let parsed_headers = parse_header_text(&compose.headers.get());
    if !compose.response.get() && compose.body_mode.get() == ComposeBodyMode::Multipart {
        let parts: Vec<multipart_build::MultipartPart> = compose
            .multipart_parts
            .with(|rows| rows.iter().map(ComposeMultipartRow::to_core_part).collect());
        let built = multipart_build::build_multipart_body(&parts).map_err(|err| {
            let msg = err.message(lang);
            compose.multipart_error.set(msg.clone());
            msg
        })?;
        let headers =
            multipart_build::apply_multipart_content_type(parsed_headers, &built.content_type);
        let headers_text = header_text(&headers);
        compose.headers.set(headers_text.clone());
        compose.multipart_error.set(String::new());
        let history_body = if built.body.len() <= 64 * 1024 {
            std::str::from_utf8(&built.body)
                .map(str::to_string)
                .unwrap_or_default()
        } else {
            String::new()
        };
        return Ok(ComposeSubmission {
            headers,
            body: built.body,
            headers_text,
            history_body,
        });
    }
    let headers_text = compose.headers.get();
    let body_str = compose.body.get();
    compose.multipart_error.set(String::new());
    Ok(ComposeSubmission {
        headers: parsed_headers,
        body: body_str.clone().into_bytes(),
        headers_text,
        history_body: body_str,
    })
}

fn restore_or_reset_new_draft(compose: Compose) {
    let (m, u, h, b) = compose.draft_saved.get();
    let (mode, parts) = compose.multipart_draft_saved.get();
    if !(m.trim().is_empty() && u.trim().is_empty() && h.trim().is_empty() && b.trim().is_empty())
        || mode == ComposeBodyMode::Multipart
        || !parts.is_empty()
    {
        let method = if m.trim().is_empty() {
            "GET".to_string()
        } else {
            m
        };
        set_compose_draft(compose, method, u, h, b);
        compose.body_mode.set(mode);
        compose.multipart_parts.set(parts);
    } else {
        set_compose_draft(
            compose,
            "GET".to_string(),
            String::new(),
            String::new(),
            String::new(),
        );
    }
    compose.response.set(false);
    compose.paused_id.set(None);
    compose.status.set(String::new());
    compose.composing.set(true);
}

pub(crate) fn begin_new_request(compose: Compose, selected: Signal<Option<u64>>) {
    selected.set(None);
    restore_or_reset_new_draft(compose);
}

pub(crate) fn begin_compose(controls: &Controls, id: Option<u64>, compose: Compose) {
    compose.inline_mock.close();
    if refuse_relay(controls, id) {
        return;
    }
    if id.is_none() {
        restore_or_reset_new_draft(compose);
        return;
    }
    let Some(flow) = selected_flow(controls, id) else {
        set_status(controls, StatusMsg::NeedSelection);
        return;
    };
    controls.hub.touch_break();
    let paused = controls.hub.paused();
    let response = paused.is_some_and(|(pid, side)| id == Some(pid) && side == BreakSide::Response);
    let is_paused = paused.is_some_and(|(pid, _)| id == Some(pid));
    compose.response.set(response);
    compose.paused_id.set(if is_paused { id } else { None });
    let (headers, body, status) = if response {
        (
            header_text(&flow.response_headers),
            String::from_utf8_lossy(&flow.response_body).into_owned(),
            flow.status.map(|c| c.to_string()).unwrap_or_default(),
        )
    } else {
        (
            header_text(&flow.request_headers),
            String::from_utf8_lossy(&flow.request_body).into_owned(),
            String::new(),
        )
    };
    set_compose_draft(compose, flow.method, flow.url, headers, body);
    compose.status.set(status);
    compose.composing.set(true);
}

pub(crate) fn header_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn reset_compose(compose: Compose) {
    compose.composing.set(false);
    compose.response.set(false);
    compose.paused_id.set(None);
    set_compose_draft(
        compose,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    compose.status.set(String::new());
    compose.inline_mock.close();
}

pub(crate) fn clear_shown(shown: Shown) {
    shown.phase.set(Phase::Empty);
    shown.method.set(String::new());
    shown.url.set(String::new());
    shown.protocol.set(String::new());
    shown.rules.set(String::new());
    shown.rule_hits.set(Vec::new());
    shown.gql_badge.set(String::new());
    shown.graphql_info.set(None);
    shown.graphql_folded.set(false);
    shown.status.set(None);
    shown.grpc_status.set(None);
    shown.grpc_message.set(String::new());
    shown.error.set(String::new());
    shown.request_headers.set(Vec::new());
    shown.response_headers.set(Vec::new());
    shown.response_trailers.set(Vec::new());
    shown.request_body.set(String::new());
    shown.response_body.set(String::new());
    shown.request_body_bytes.set(0);
    shown.response_body_bytes.set(0);
    shown.request_hex.set(Vec::new());
    shown.response_hex.set(Vec::new());
    shown.request_language.set(String::new());
    shown.response_language.set(String::new());
    shown.request_doc.set(None);
    shown.response_doc.set(None);
    shown.request_doc_source.set(None);
    shown.response_doc_source.set(None);
    shown.req_doc_preview.set(false);
    shown.res_doc_preview.set(false);
    shown.request_json.set(None);
    shown.response_json.set(None);
    let tree_default = shown.default_json_tree.get() && shown.pretty.get();
    shown.req_json_tree.set(tree_default);
    shown.res_json_tree.set(tree_default);
    shown.request_form.set(Vec::new());
    shown.request_note.set(String::new());
    shown.response_note.set(String::new());
    shown.inspect_overview_cards.set(Vec::new());
    shown.inspect_req_cards.set(Vec::new());
    shown.inspect_res_cards.set(Vec::new());
    shown.req_search.set(String::new());
    shown.res_search.set(String::new());
    reset_body_offsets(shown);
    shown.request_window.set(TextWindow::default());
    shown.response_window.set(TextWindow::default());
    shown.request_full_text.set(None);
    shown.response_full_text.set(None);
    shown.metrics.set(String::new());
    shown.timing_bar.set(present::TimingBreakdown::default());
    shown.query.set(Vec::new());
    shown.preview.set(String::new());
    shown.preview_w.set(0.0);
    shown.preview_h.set(0.0);
    shown.image_caption.set(String::new());
    shown.messages.set(Vec::new());
    shown.llm_stream.set(None);
    shown.msg_llm_view.set(true);
    shown.diff.set(String::new());
    shown.diff_old.set(String::new());
    shown.diff_new.set(String::new());
    shown.diff_baseline_label.set(String::new());
    shown.pinned.set(false);
    shown.is_marker.set(false);
    shown.relay.set(String::new());
    shown.comment.set(String::new());
    shown.editing_comment.set(false);
    shown.repeating.set(false);
    shown.req_headers_loading.set(false);
    shown.res_headers_loading.set(false);
    shown.req_body_loading.set(false);
    shown.res_body_loading.set(false);
    shown.messages_loading.set(false);
    shown.diff_loading.set(false);
    shown.ws.clear();
}

/// Only hides the panels. The panel's views and memos are still mounted until
/// the next frame, so clearing their data here would make them read signals
/// that are being torn down. [`release_sequence_data`] frees the data later.
pub(crate) fn close_sequence_diagram(seq_builder: SeqBuilder) {
    seq_builder.open.set(false);
    seq_builder.redact_open.set(false);
}

/// Frees the sequence-diagram data once both panels are closed. Runs from the
/// periodic tick, after the closed panels have been unmounted.
pub(crate) fn release_sequence_data(seq_builder: SeqBuilder) {
    if seq_builder.open.get_untracked() || seq_builder.redact_open.get_untracked() {
        return;
    }
    let has_data = seq_builder.items.with_untracked(|items| !items.is_empty())
        || seq_builder
            .diagram
            .with_untracked(|d| !d.steps.is_empty() || !d.bars.is_empty());
    if !has_data {
        return;
    }
    seq_builder.hover_bar.set(None);
    seq_builder.source_flowchart.set(false);
    seq_builder.items.set(Vec::new());
    seq_builder.output.set(String::new());
    seq_builder
        .diagram
        .set(present::SequenceDiagramData::default());
    seq_builder.redact_flow_id.set(None);
    crate::session::trim_memory();
}
