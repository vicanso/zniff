//! Single-session mobile ring log tailer backed by [`RingLogReader`] and
//! projected into [`zniff_core::session::Session`] for Filter DSL, Facets, cURL, and HAR export.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use zniff_core::har;
use zniff_core::present;
use zniff_core::ring_log::{RingFlow, RingLogConfig, RingLogReader};
use zniff_core::session::{
    Direction, Flow, FlowDraft, Protocol, Session, SessionFacets, is_tunnel_notice,
};

/// Compact 2-row capture list projection bound by virtualized [`nsh_core::prelude::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileFlowRow {
    pub id: u64,
    pub protocol: Protocol,
    pub method: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub host: String,
    pub path: String,
    pub url: String,
    pub elapsed_ms: Option<u64>,
    pub total_bytes: u64,
    pub pinned: bool,
    pub rule_hit: String,
    pub client_label: String,
    pub is_tunnel: bool,
    pub has_llm: bool,
}

impl MobileFlowRow {
    pub fn from_flow(flow: &Flow) -> Self {
        let is_tunnel = flow.is_tunnel_passthrough() || flow.is_non_http_tunnel();
        let has_llm = present::content_type(&flow.response_headers)
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("event-stream"));
        Self {
            id: flow.id,
            protocol: flow.protocol,
            method: flow.method.clone(),
            status: flow.status,
            error: flow.error.clone(),
            host: flow.host.clone(),
            path: flow.path.clone(),
            url: flow.url.clone(),
            elapsed_ms: flow.elapsed_ms(),
            total_bytes: flow.request_bytes.saturating_add(flow.response_bytes),
            pinned: flow.pinned,
            rule_hit: flow.rule_hit.clone(),
            client_label: flow.client_ip.clone(),
            is_tunnel,
            has_llm,
        }
    }
}

/// Summary metrics for an active tailing cycle.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TailPollSummary {
    pub epoch: u64,
    pub epoch_reset: bool,
    pub frames_applied: usize,
    pub total_flows: usize,
}

/// Owns the mobile [`RingLogReader`] and keeps a single-session [`Session`] projection in sync.
///
/// Recovers any un-cleared ring entries on open, incrementally tails new frames without
/// re-parsing older entries, and resets cleanly on epoch bump / manual Clear.
pub struct MobileSessionStore {
    ring_dir: PathBuf,
    reader: Option<RingLogReader>,
    session: Session,
    ring_to_session: HashMap<u64, u64>,
    session_to_ring: HashMap<u64, u64>,
    seen_revs: HashMap<u64, u64>,
    cleared_floor: Option<(u64, u64)>,
}

impl MobileSessionStore {
    /// Opens (or prepares lazy open for) the single active ring directory.
    pub fn open(ring_dir: impl Into<PathBuf>) -> Self {
        let ring_dir = ring_dir.into();
        let mut store = Self {
            ring_dir: ring_dir.clone(),
            reader: None,
            session: Session::default(),
            ring_to_session: HashMap::new(),
            session_to_ring: HashMap::new(),
            seen_revs: HashMap::new(),
            cleared_floor: None,
        };
        let _ = store.ensure_reader();
        let _ = store.poll();
        store
    }

    pub fn ring_dir(&self) -> &PathBuf {
        &self.ring_dir
    }

    pub fn epoch(&self) -> u64 {
        self.reader.as_ref().map_or(0, RingLogReader::epoch)
    }

    pub fn rev(&self) -> u64 {
        self.reader.as_ref().map_or(0, RingLogReader::rev)
    }

    /// Re-opens the ring reader if needed and applies any newly appended ring frames.
    pub fn poll(&mut self) -> TailPollSummary {
        if !self.ensure_reader() {
            return TailPollSummary::default();
        }
        let Some(reader) = self.reader.as_mut() else {
            return TailPollSummary::default();
        };
        match reader.poll() {
            Ok(res) => {
                if res.epoch_reset {
                    self.reset_projection();
                    self.cleared_floor = None;
                    self.sync_all_from_reader();
                } else {
                    for ring_id in &res.updated_flow_ids {
                        self.sync_single_from_reader(*ring_id);
                    }
                }
                TailPollSummary {
                    epoch: res.epoch,
                    epoch_reset: res.epoch_reset,
                    frames_applied: res.frames_applied,
                    total_flows: self.session.non_marker_len(),
                }
            }
            Err(_) => TailPollSummary::default(),
        }
    }

    /// Manually clears the active mobile session view and sets an epoch floor so pre-clear
    /// entries are not resurrected until a new capture epoch begins.
    pub fn clear(&mut self) {
        let epoch = self.epoch();
        let max_id = self.ring_to_session.keys().copied().max().unwrap_or(0);
        self.cleared_floor = Some((epoch, max_id));
        self.reset_projection();
    }

    /// Returns matching 2-row flow cards, reusing [`Session::plan_filter`] DSL semantics.
    pub fn matching_rows(&self, filter: &str) -> Vec<MobileFlowRow> {
        let plan = self.session.plan_filter(filter).finish();
        let mut rows = Vec::with_capacity(plan.len());
        for (sid, _) in plan {
            if let Some(flow) = self.session.get(sid) {
                let mut row = MobileFlowRow::from_flow(flow);
                if let Some(&ring_id) = self.session_to_ring.get(&sid) {
                    row.id = ring_id;
                }
                rows.push(row);
            }
        }
        rows
    }

    /// Returns the total count of non-marker flows currently held in the mirrored session.
    pub fn total_flow_count(&self) -> usize {
        self.session.non_marker_len()
    }

    /// Computes filter autocomplete suggestions from all live flows & facets in the session.
    pub fn filter_catalog(&self) -> zniff_ui::filter_autocomplete::FilterSuggestionsCatalog {
        let facets = self.session.facets_matching("");
        let flows = self.session.flows();
        zniff_ui::filter_autocomplete::FilterSuggestionsCatalog::from_flows(flows.iter(), &facets)
    }

    /// Computes live host/app/protocol/status facets for the mobile Filter sheet.
    pub fn facets(&self, filter: &str) -> SessionFacets {
        self.session.facets_matching(filter)
    }

    /// Hydrates full [`Flow`] details (request/response bodies & headers) for detail view / replay.
    pub fn flow_detail(&self, ring_id: u64) -> Option<Flow> {
        let sid = *self.ring_to_session.get(&ring_id)?;
        let mut flow = self.session.hydrated(sid)?;
        if let Some(hydrated_ring) = self.reader.as_ref().and_then(|r| r.hydrated(ring_id)) {
            if flow.request_body.is_empty() && !hydrated_ring.request_body.is_empty() {
                flow.request_body = hydrated_ring.request_body;
            }
            if flow.response_body.is_empty() && !hydrated_ring.response_body.is_empty() {
                flow.response_body = hydrated_ring.response_body;
            }
        }
        flow.id = ring_id;
        Some(flow)
    }

    /// Toggles pin status on a single flow in the local session mirror.
    pub fn toggle_pin(&mut self, ring_id: u64) -> bool {
        let Some(&sid) = self.ring_to_session.get(&ring_id) else {
            return false;
        };
        let next = !self.session.get(sid).is_some_and(|f| f.pinned);
        self.session.set_pinned(sid, next);
        next
    }

    /// Returns all hydrated flows currently in the mirrored session (for incremental sync push).
    pub fn all_flows(&self) -> Vec<Flow> {
        let mut out = self.session.flows();
        for flow in &mut out {
            if let Some(&ring_id) = self.session_to_ring.get(&flow.id) {
                flow.id = ring_id;
            }
        }
        out
    }

    /// Generates a cURL command string for the specified flow.
    pub fn curl_command(&self, ring_id: u64) -> Option<String> {
        let flow = self.flow_detail(ring_id)?;
        Some(present::curl_command(&flow))
    }

    /// Exports all flows matching `filter` as a pretty-printed HAR 1.2 JSON document.
    pub fn export_har(&self, filter: &str) -> String {
        let plan = self.session.plan_filter(filter).finish();
        let flows: Vec<Flow> = plan
            .into_iter()
            .filter_map(|(sid, _)| self.session.hydrated(sid))
            .collect();
        let value =
            har::export_har_with_redact(&flows, &zniff_core::redact::RedactOptions::default());
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    }

    fn ensure_reader(&mut self) -> bool {
        if self.reader.is_some() {
            return true;
        }
        let Ok(reader) = RingLogReader::open(RingLogConfig::new(&self.ring_dir)) else {
            return false;
        };
        self.reader = Some(reader);
        true
    }

    fn reset_projection(&mut self) {
        self.session.clear();
        self.ring_to_session.clear();
        self.session_to_ring.clear();
        self.seen_revs.clear();
    }

    fn sync_all_from_reader(&mut self) {
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        let ids = reader.flow_ids();
        for ring_id in ids {
            self.sync_single_from_reader(ring_id);
        }
    }

    fn sync_single_from_reader(&mut self, ring_id: u64) {
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        let Some(rf) = reader.hydrated(ring_id) else {
            return;
        };
        if let Some((floor_epoch, floor_id)) = self.cleared_floor
            && rf.epoch == floor_epoch
            && rf.id <= floor_id
        {
            return;
        }
        if self.seen_revs.get(&rf.id).copied() == Some(rf.rev) {
            return;
        }
        self.upsert_ring_flow(&rf);
    }

    fn upsert_ring_flow(&mut self, rf: &RingFlow) {
        let sid = match self.ring_to_session.get(&rf.id).copied() {
            Some(existing) => existing,
            None => {
                let sid = self.session.open(FlowDraft {
                    protocol: rf.protocol,
                    method: rf.method.clone(),
                    host: rf.host.clone(),
                    path: rf.path.clone(),
                    url: rf.url.clone(),
                    request_headers: rf.request_headers.clone(),
                });
                self.session.set_started(sid, rf.started);
                self.ring_to_session.insert(rf.id, sid);
                self.session_to_ring.insert(sid, rf.id);
                sid
            }
        };

        self.apply_flow_fields(sid, rf);
        self.seen_revs.insert(rf.id, rf.rev);
    }

    fn apply_flow_fields(&mut self, sid: u64, rf: &RingFlow) {
        self.session.set_protocol(sid, rf.protocol);
        self.session.set_method(sid, rf.method.clone());
        self.session
            .retarget(sid, rf.host.clone(), rf.path.clone(), rf.url.clone());
        if !rf.client_ip.is_empty() {
            self.session.set_client_ip(sid, rf.client_ip.clone());
        }
        if !rf.conn_info.is_empty() {
            self.session.set_conn_info(sid, rf.conn_info.clone());
        }
        self.session
            .replace_request(sid, rf.request_headers.clone(), rf.request_body.clone());
        if let Some(status) = rf.status {
            self.session
                .set_response(sid, status, rf.response_headers.clone(), Some(rf.protocol));
            self.session.replace_response(
                sid,
                status,
                rf.response_headers.clone(),
                rf.response_body.clone(),
            );
        } else {
            self.session.clear_response(sid);
        }
        self.apply_flow_status_and_meta(sid, rf);
    }

    fn apply_flow_status_and_meta(&mut self, sid: u64, rf: &RingFlow) {
        if let Some(err) = &rf.error {
            if is_tunnel_notice(err) && rf.finished_at.is_none() {
                self.session.set_tunnel_notice(sid, err.clone());
            } else {
                self.session.set_error(sid, err.clone());
            }
        }
        if let Some(err) = &rf.request_encoding_error {
            self.session
                .set_encoding_error(sid, Direction::Request, err.clone());
        }
        if let Some(err) = &rf.response_encoding_error {
            self.session
                .set_encoding_error(sid, Direction::Response, err.clone());
        }
        let existing_msgs = self.session.get(sid).map_or(0, |f| f.messages.len());
        for msg in rf.messages.iter().skip(existing_msgs) {
            self.session
                .add_message(sid, msg.direction, msg.kind.clone(), msg.text.clone());
        }
        if rf.messages_truncated {
            self.session.mark_messages_truncated(sid);
        }
        self.session
            .set_rule_hit_details(sid, rf.rule_hit.clone(), rf.rule_hits.clone());
        self.session.set_comment(sid, rf.comment.clone());
        self.session.set_pinned(sid, rf.pinned);
        self.session.restore_imported(
            sid,
            rf.response_at,
            rf.finished_at,
            Some(rf.request_bytes),
            Some(rf.response_bytes),
        );
        if let Some(finished) = rf.finished_at {
            let _: SystemTime = finished;
            self.session.mark_finished_at(sid, finished);
            self.session.restore_imported(
                sid,
                rf.response_at,
                Some(finished),
                Some(rf.request_bytes),
                Some(rf.response_bytes),
            );
        }
    }
}
