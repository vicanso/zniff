//! HAR/`Imported` import and live-tab snapshot restoration helpers on [`Session`].

use std::time::SystemTime;

use super::{Direction, Flow, FlowDraft, MAX_RULE_HITS, Message, Protocol, RuleHit, Session};

struct RestoredFlowMeta {
    client_ip: String,
    response_trailers: Vec<(String, String)>,
    response_at: Option<SystemTime>,
    finished_at: Option<SystemTime>,
    request_bytes: Option<u64>,
    response_bytes: Option<u64>,
    pinned: bool,
    comment: Option<String>,
    color: Option<String>,
    conn_info: super::ConnInfo,
    rule_hit: String,
    rule_hits: Vec<RuleHit>,
    messages: Vec<Message>,
    messages_truncated: bool,
}

fn join_unique_verbs(hits: &[RuleHit]) -> String {
    let mut verbs: Vec<&str> = Vec::new();
    for hit in hits.iter().take(MAX_RULE_HITS) {
        if !hit.verb.is_empty() && !verbs.contains(&hit.verb.as_str()) {
            verbs.push(&hit.verb);
        }
    }
    verbs.join(" ")
}

impl Session {
    /// Imports one parsed HAR/`Imported` record into the session, restoring all Zniff metadata.
    pub fn import_flow(&mut self, item: crate::har::Imported) -> u64 {
        if item.protocol == Protocol::Marker {
            return self.import_marker_with_meta(
                item.path,
                item.started,
                item.pinned,
                item.comment,
                item.color,
            );
        }
        let id = self.open(FlowDraft {
            protocol: item.protocol,
            method: item.method,
            host: item.host,
            path: item.path,
            url: item.url,
            request_headers: item.request_headers,
        });
        self.set_started(id, item.started);
        if let Some(status) = item.status {
            self.set_response(id, status, item.response_headers, Some(item.protocol));
        }
        if !item.request_body.is_empty() {
            self.append_body(id, Direction::Request, &item.request_body);
        }
        if !item.response_body.is_empty() {
            self.append_body(id, Direction::Response, &item.response_body);
        }
        if let Some(error) = item.error {
            self.set_error(id, error);
        }
        self.mark_finished(id);
        let rule_hit = join_unique_verbs(&item.rule_hits);
        self.apply_restored_meta(
            id,
            RestoredFlowMeta {
                client_ip: item.client_ip,
                response_trailers: item.response_trailers,
                response_at: item.response_at,
                finished_at: item.finished_at,
                request_bytes: item.request_bytes,
                response_bytes: item.response_bytes,
                pinned: item.pinned,
                comment: item.comment,
                color: item.color,
                conn_info: item.conn_info,
                rule_hit,
                rule_hits: item.rule_hits,
                messages: item.messages,
                messages_truncated: item.messages_truncated,
            },
        );
        id
    }

    pub fn import_flows(&mut self, items: Vec<crate::har::Imported>) -> usize {
        let count = items.len();
        for item in items {
            let _ = self.import_flow(item);
        }
        if count > 0 {
            self.session_epoch = self.session_epoch.wrapping_add(1);
        }
        count
    }

    /// Restores hydrated flow snapshots (e.g. from an imported session tab) into this session,
    /// allocating fresh monotonic IDs while keeping pins, comments, colors, markers, rules, trailers,
    /// connection metadata, and WebSocket messages intact.
    pub fn restore_flow_snapshots(&mut self, flows: Vec<Flow>) -> usize {
        let count = flows.len();
        for flow in flows {
            let _ = self.restore_flow_snapshot(flow);
        }
        if count > 0 {
            self.session_epoch = self.session_epoch.wrapping_add(1);
        }
        count
    }

    fn restore_flow_snapshot(&mut self, flow: Flow) -> u64 {
        if flow.is_marker() {
            let comment = (!flow.comment.is_empty()).then_some(flow.comment.clone());
            let color = flow.color().map(str::to_string);
            return self.import_marker_with_meta(
                flow.path,
                flow.started,
                flow.pinned,
                comment,
                color,
            );
        }
        let color = flow.color().map(str::to_string);
        let response_trailers = flow.response_trailers().to_vec();
        let comment = (!flow.comment.is_empty()).then_some(flow.comment);
        let id = self.open(FlowDraft {
            protocol: flow.protocol,
            method: flow.method,
            host: flow.host,
            path: flow.path,
            url: flow.url,
            request_headers: flow.request_headers,
        });
        self.set_started(id, flow.started);
        if let Some(status) = flow.status {
            self.set_response(id, status, flow.response_headers, Some(flow.protocol));
        }
        if !flow.request_body.is_empty() {
            self.append_body(id, Direction::Request, &flow.request_body);
        }
        if flow.request_truncated {
            self.mark_body_truncated(id, Direction::Request);
        }
        if !flow.response_body.is_empty() {
            self.append_body(id, Direction::Response, &flow.response_body);
        }
        if flow.response_truncated {
            self.mark_body_truncated(id, Direction::Response);
        }
        if let Some(error) = flow.error {
            self.set_error(id, error);
        }
        self.mark_finished(id);
        self.apply_restored_meta(
            id,
            RestoredFlowMeta {
                client_ip: flow.client_ip,
                response_trailers,
                response_at: flow.response_at,
                finished_at: flow.finished_at,
                request_bytes: Some(flow.request_bytes),
                response_bytes: Some(flow.response_bytes),
                pinned: flow.pinned,
                comment,
                color,
                conn_info: (*flow.conn_info).clone(),
                rule_hit: flow.rule_hit,
                rule_hits: flow.rule_hits,
                messages: flow.messages,
                messages_truncated: flow.messages_truncated,
            },
        );
        id
    }

    fn import_marker_with_meta(
        &mut self,
        label: String,
        started: SystemTime,
        pinned: bool,
        comment: Option<String>,
        color: Option<String>,
    ) -> u64 {
        let id = self.add_marker_at(label, started);
        if pinned {
            let _ = self.set_pinned(id, true);
        }
        if let Some(comment) = comment {
            let _ = self.set_comment(id, comment);
        }
        if color.is_some() {
            let _ = self.set_color(id, color);
        }
        id
    }

    fn apply_restored_meta(&mut self, id: u64, meta: RestoredFlowMeta) {
        self.restore_imported(
            id,
            meta.response_at,
            meta.finished_at,
            meta.request_bytes,
            meta.response_bytes,
        );
        if !meta.client_ip.is_empty() {
            self.set_client_ip(id, meta.client_ip);
        }
        if !meta.response_trailers.is_empty() {
            self.set_response_trailers(id, meta.response_trailers);
        }
        if let Some(comment) = meta.comment {
            let _ = self.set_comment(id, comment);
        }
        if meta.color.is_some() {
            let _ = self.set_color(id, meta.color);
        }
        if !meta.conn_info.is_empty() || meta.conn_info.dialed_before_start {
            self.set_conn_info(id, meta.conn_info);
        }
        if !meta.rule_hits.is_empty() || !meta.rule_hit.is_empty() {
            self.set_rule_hit_details(id, meta.rule_hit, meta.rule_hits);
        }
        for msg in meta.messages {
            self.add_message(id, msg.direction, msg.kind, msg.text);
        }
        if meta.messages_truncated {
            self.mark_messages_truncated(id);
        }
        if meta.pinned {
            let _ = self.set_pinned(id, true);
        }
    }
}
