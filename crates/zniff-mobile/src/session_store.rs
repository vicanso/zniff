//! Single-session mobile ring log tailer backed by [`RingLogReader`] and
//! projected into [`zniff_core::session::Session`] for Filter DSL, Facets, cURL, and HAR export.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use zniff_core::har;
use zniff_core::present;
use zniff_core::ring_log::{RingFlow, RingLogConfig, RingLogReader};
use zniff_core::session::{
    Direction, Flow, FlowDraft, INLINE_BODY_CAP, Protocol, Session, SessionFacets, is_tunnel_notice,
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
        let has_llm = present::content_type(&flow.response_headers).is_some_and(|ct| {
            present::find_bytes_ascii_ignore_case(ct.as_bytes(), b"event-stream", 0).is_some()
        });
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

#[derive(Default)]
struct MobileSessionProjection {
    session: Session,
    ring_to_session: HashMap<u64, u64>,
    session_to_ring: HashMap<u64, u64>,
    seen_revs: HashMap<u64, u64>,
    ring_spilled: HashMap<u64, (bool, bool)>,
    cleared_floor: Option<(u64, u64)>,
}

/// Owns the mobile [`RingLogReader`] and keeps a single-session [`Session`] projection in sync.
///
/// Recovers any un-cleared ring entries on open, incrementally tails new frames without
/// re-parsing older entries, and resets cleanly on epoch bump / manual Clear.
pub struct MobileSessionStore {
    ring_dir: PathBuf,
    reader: Option<RingLogReader>,
    proj: MobileSessionProjection,
}

impl MobileSessionStore {
    /// Opens (or prepares lazy open for) the single active ring directory.
    pub fn open(ring_dir: impl Into<PathBuf>) -> Self {
        let ring_dir = ring_dir.into();
        let mut store = Self {
            ring_dir: ring_dir.clone(),
            reader: None,
            proj: MobileSessionProjection::default(),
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
        let (poll_res, pruned) = match reader.poll() {
            Ok(res) => {
                let pruned = if res.epoch_reset {
                    Vec::new()
                } else {
                    reader.take_pruned_ids()
                };
                (Ok(res), pruned)
            }
            Err(err) => (Err(err), Vec::new()),
        };
        match poll_res {
            Ok(res) => {
                if res.epoch_reset {
                    self.proj.reset();
                    self.proj.cleared_floor = None;
                    self.sync_all_from_reader();
                } else {
                    self.proj.prune_ring_ids(&pruned);
                    for ring_id in &res.updated_flow_ids {
                        self.sync_single_from_reader(*ring_id);
                    }
                }
                TailPollSummary {
                    epoch: res.epoch,
                    epoch_reset: res.epoch_reset,
                    frames_applied: res.frames_applied,
                    total_flows: self.proj.session.non_marker_len(),
                }
            }
            Err(_) => TailPollSummary::default(),
        }
    }

    /// Manually clears the active mobile session view and sets an epoch floor so pre-clear
    /// entries are not resurrected until a new capture epoch begins.
    pub fn clear(&mut self) {
        let epoch = self.epoch();
        let max_id = self.proj.ring_to_session.keys().copied().max().unwrap_or(0);
        self.proj.cleared_floor = Some((epoch, max_id));
        self.proj.reset();
    }

    /// Returns matching 2-row flow cards, reusing [`Session::plan_filter`] DSL semantics.
    pub fn matching_rows(&self, filter: &str) -> Vec<MobileFlowRow> {
        let plan = self.proj.session.plan_filter(filter).finish();
        let mut rows = Vec::with_capacity(plan.len());
        for (sid, _) in plan {
            if let Some(flow) = self.proj.session.get(sid) {
                let mut row = MobileFlowRow::from_flow(flow);
                if let Some(&ring_id) = self.proj.session_to_ring.get(&sid) {
                    row.id = ring_id;
                }
                rows.push(row);
            }
        }
        rows
    }

    /// Returns the total count of non-marker flows currently held in the mirrored session.
    pub fn total_flow_count(&self) -> usize {
        self.proj.session.non_marker_len()
    }

    /// Computes filter autocomplete suggestions from all live flows & facets in the session.
    pub fn filter_catalog(&self) -> zniff_ui::filter_autocomplete::FilterSuggestionsCatalog {
        let facets = self.proj.session.facets_matching("");
        zniff_ui::filter_autocomplete::FilterSuggestionsCatalog::from_flows(
            self.proj.session.iter_flows(),
            &facets,
        )
    }

    /// Computes live host/app/protocol/status facets for the mobile Filter sheet.
    pub fn facets(&self, filter: &str) -> SessionFacets {
        self.proj.session.facets_matching(filter)
    }

    /// Returns the current mirrored session revision for `ring_id` without touching disk.
    pub fn flow_rev(&self, ring_id: u64) -> Option<u64> {
        let sid = *self.proj.ring_to_session.get(&ring_id)?;
        self.proj.session.get(sid).map(|f| f.rev)
    }

    /// Returns an unhydrated [`Flow`] snapshot (metadata + <=16 KB inline bodies) without disk I/O.
    pub fn flow_meta_detail(&self, ring_id: u64) -> Option<Flow> {
        let sid = *self.proj.ring_to_session.get(&ring_id)?;
        let mut flow = self.proj.session.get(sid)?.clone();
        flow.id = ring_id;
        Some(flow)
    }

    /// Hydrates full [`Flow`] details (request/response bodies & headers) for detail view / replay.
    pub fn flow_detail(&self, ring_id: u64) -> Option<Flow> {
        let sid = *self.proj.ring_to_session.get(&ring_id)?;
        self.hydrate_session_flow(sid, ring_id)
    }

    /// Iterates `(ring_id, &Flow)` over the mirrored session without cloning or disk hydration.
    pub fn iter_ring_flows(&self) -> impl Iterator<Item = (u64, &Flow)> {
        self.proj.session.iter_flows().filter_map(|flow| {
            let ring_id = self.proj.session_to_ring.get(&flow.id).copied()?;
            Some((ring_id, flow))
        })
    }

    /// Returns `(req_spilled, res_spilled)` tracked for `ring_id`.
    pub fn ring_spilled(&self, ring_id: u64) -> (bool, bool) {
        self.proj
            .ring_spilled
            .get(&ring_id)
            .copied()
            .unwrap_or((false, false))
    }

    /// Iterates `(ring_id, &Flow, req_spilled, res_spilled)` for zero-clone incremental sync checks.
    pub fn iter_sync_flows(&self) -> impl Iterator<Item = (u64, &Flow, bool, bool)> {
        self.proj.session.iter_flows().filter_map(|flow| {
            let ring_id = self.proj.session_to_ring.get(&flow.id).copied()?;
            let (req_spilled, res_spilled) = self
                .proj
                .ring_spilled
                .get(&ring_id)
                .copied()
                .unwrap_or((false, false));
            Some((ring_id, flow, req_spilled, res_spilled))
        })
    }

    /// Toggles pin status on a single flow in the local session mirror.
    pub fn toggle_pin(&mut self, ring_id: u64) -> bool {
        let Some(&sid) = self.proj.ring_to_session.get(&ring_id) else {
            return false;
        };
        let next = !self.proj.session.get(sid).is_some_and(|f| f.pinned);
        self.proj.session.set_pinned(sid, next);
        next
    }

    /// Returns all unhydrated flows currently in the mirrored session (for test helpers / bulk ops).
    pub fn all_flows(&self) -> Vec<Flow> {
        self.proj
            .session
            .iter_flows()
            .map(|flow| {
                let mut cloned = flow.clone();
                if let Some(&ring_id) = self.proj.session_to_ring.get(&flow.id) {
                    cloned.id = ring_id;
                }
                cloned
            })
            .collect()
    }

    /// Generates a cURL command string for the specified flow.
    pub fn curl_command(&self, ring_id: u64) -> Option<String> {
        let flow = self.flow_detail(ring_id)?;
        Some(present::curl_command(&flow))
    }

    /// Exports all flows matching `filter` as a pretty-printed HAR 1.2 JSON document.
    pub fn export_har(&self, filter: &str) -> String {
        let plan = self.proj.session.plan_filter(filter).finish();
        let flows: Vec<Flow> = plan
            .into_iter()
            .filter_map(|(sid, _)| {
                let ring_id = self.proj.session_to_ring.get(&sid).copied()?;
                self.hydrate_session_flow(sid, ring_id)
            })
            .collect();
        let value =
            har::export_har_with_redact(&flows, &zniff_core::redact::RedactOptions::default());
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    }

    fn hydrate_session_flow(&self, sid: u64, ring_id: u64) -> Option<Flow> {
        let mut flow = self.proj.session.get(sid)?.clone();
        if let Some(reader) = self.reader.as_ref()
            && let Some(rf) = reader.get(ring_id)
        {
            if rf.request_spilled {
                match reader.read_body(ring_id, Direction::Request) {
                    Ok(bytes) => flow.request_body = bytes,
                    Err(_) => flow.set_request_expired(Some(rf.request_body_len)),
                }
            } else if flow.request_body.is_empty() && !rf.request_body.is_empty() {
                flow.request_body = rf.request_body.clone();
            }
            if rf.response_spilled {
                match reader.read_body(ring_id, Direction::Response) {
                    Ok(bytes) => flow.response_body = bytes,
                    Err(_) => flow.set_response_expired(Some(rf.response_body_len)),
                }
            } else if flow.response_body.is_empty() && !rf.response_body.is_empty() {
                flow.response_body = rf.response_body.clone();
            }
        }
        flow.id = ring_id;
        Some(flow)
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

    fn sync_all_from_reader(&mut self) {
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        for rf in reader.flows() {
            self.proj.sync_ring_flow(rf);
        }
    }

    fn sync_single_from_reader(&mut self, ring_id: u64) {
        let Some(reader) = self.reader.as_ref() else {
            return;
        };
        let Some(rf) = reader.get(ring_id) else {
            return;
        };
        self.proj.sync_ring_flow(rf);
    }
}

impl MobileSessionProjection {
    fn reset(&mut self) {
        self.session.clear();
        self.ring_to_session.clear();
        self.session_to_ring.clear();
        self.seen_revs.clear();
        self.ring_spilled.clear();
    }

    fn prune_ring_ids(&mut self, pruned: &[u64]) {
        if pruned.is_empty() {
            return;
        }
        let mut sids = Vec::with_capacity(pruned.len());
        for &ring_id in pruned {
            if let Some(sid) = self.ring_to_session.remove(&ring_id) {
                self.session_to_ring.remove(&sid);
                sids.push(sid);
            }
            self.seen_revs.remove(&ring_id);
            self.ring_spilled.remove(&ring_id);
        }
        self.session.remove_ids(&sids);
    }

    fn sync_ring_flow(&mut self, rf: &RingFlow) {
        if let Some((floor_epoch, floor_id)) = self.cleared_floor
            && rf.epoch == floor_epoch
            && rf.id <= floor_id
        {
            return;
        }
        if self.seen_revs.get(&rf.id).copied() == Some(rf.rev) {
            return;
        }
        self.upsert_ring_flow(rf);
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
        let req_spilled = rf.request_spilled || rf.request_body.len() > INLINE_BODY_CAP;
        let res_spilled = rf.response_spilled || rf.response_body.len() > INLINE_BODY_CAP;
        if req_spilled || res_spilled {
            self.ring_spilled.insert(rf.id, (req_spilled, res_spilled));
        } else {
            self.ring_spilled.remove(&rf.id);
        }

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
        let req_inline = if req_spilled {
            Vec::new()
        } else {
            rf.request_body.clone()
        };
        self.session
            .replace_request(sid, rf.request_headers.clone(), req_inline);
        if let Some(status) = rf.status {
            let res_inline = if res_spilled {
                Vec::new()
            } else {
                rf.response_body.clone()
            };
            self.session
                .replace_response(sid, status, rf.response_headers.clone(), res_inline);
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
        let _: Option<SystemTime> = rf.finished_at;
        self.session.restore_imported(
            sid,
            rf.response_at,
            rf.finished_at,
            Some(rf.req_bytes() as u64),
            Some(rf.res_bytes() as u64),
        );
    }
}
