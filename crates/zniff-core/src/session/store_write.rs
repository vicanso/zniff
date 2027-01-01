//! Flow capture mutations, markers, clear/undo snapshots, and memory trimming on [`Session`].

use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

use super::spill::MAX_BODY_CAP;
use super::{
    CLEAR_UNDO_TTL, ClearUndoSnapshot, ConnInfo, Direction, Flow, FlowDraft, LazyConnInfo,
    MAX_RULE_HITS, Message, Protocol, RuleHit, Session, headers_size,
};

impl Session {
    pub fn open(&mut self, draft: FlowDraft) -> u64 {
        let now = crate::clock::now();
        self.spill.gc(now);
        self.expire_clear_undo_at(now);
        self.next_id += 1;
        self.next_rev += 1;
        let id = self.next_id;
        let rev = self.next_rev;
        let headers_size = headers_size(&draft.request_headers);
        let flow = Flow {
            id,
            protocol: draft.protocol,
            method: draft.method,
            host: draft.host,
            path: draft.path,
            url: draft.url,
            client_ip: String::new(),
            conn_info: LazyConnInfo::default(),
            status: None,
            error: None,
            request_headers: draft.request_headers,
            response_headers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_spill: None,
            response_spill: None,
            request_truncated: false,
            response_truncated: false,
            started: now,
            response_at: None,
            finished_at: None,
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev,
            cold: None,
            accounted: headers_size,
        };
        self.bytes += headers_size;
        self.push_flow(flow);
        self.evict(id);
        id
    }

    pub fn add_marker(&mut self, label: impl Into<String>) -> u64 {
        self.add_marker_at(label, crate::clock::now())
    }

    pub fn add_marker_at(&mut self, label: impl Into<String>, started: SystemTime) -> u64 {
        let now = crate::clock::now();
        self.spill.gc(now);
        self.expire_clear_undo_at(now);
        self.next_id += 1;
        self.next_rev += 1;
        let id = self.next_id;
        let rev = self.next_rev;
        let label = label.into().trim().to_string();
        let flow = Flow {
            id,
            protocol: Protocol::Marker,
            method: "MARK".to_string(),
            host: String::new(),
            path: label,
            url: String::new(),
            client_ip: String::new(),
            conn_info: LazyConnInfo::default(),
            status: None,
            error: None,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_spill: None,
            response_spill: None,
            request_truncated: false,
            response_truncated: false,
            started,
            response_at: None,
            finished_at: Some(started),
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev,
            cold: None,
            accounted: 0,
        };
        self.push_flow(flow);
        id
    }

    pub fn remove_marker(&mut self, id: u64) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_marker() {
            return false;
        }
        self.flows.remove(idx);
        self.marker_count = self.marker_count.saturating_sub(1);
        self.id_index.clear();
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.next_rev += 1;
        true
    }

    pub fn rename_marker(&mut self, id: u64, label: impl Into<String>) -> bool {
        let trimmed = label.into().trim().to_string();
        if trimmed.is_empty() {
            return false;
        }
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_marker() {
            return false;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let flow = &mut self.flows[idx];
        flow.path = trimmed;
        flow.rev = rev;
        true
    }

    pub fn set_client_ip(&mut self, id: u64, client_ip: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.client_ip = client_ip.into();
            flow.rev = rev;
        }
    }

    pub fn set_conn_info(&mut self, id: u64, conn_info: ConnInfo) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if !conn_info.client_cert.is_empty()
                && !flow.rule_hit.split_whitespace().any(|t| t == "client-cert")
            {
                if flow.rule_hit.is_empty() {
                    flow.rule_hit = "client-cert".to_string();
                } else {
                    flow.rule_hit.push_str(" client-cert");
                }
            }
            if !conn_info.client_cert.is_empty()
                && !flow.rule_hits.iter().any(|h| h.verb == "client-cert")
                && flow.rule_hits.len() < MAX_RULE_HITS
            {
                flow.rule_hits.push(RuleHit {
                    group_name: None,
                    line_no: 0,
                    verb: "client-cert".to_string(),
                });
            }
            flow.conn_info = conn_info.into();
            flow.rev = rev;
        }
    }

    pub fn set_response(
        &mut self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    ) {
        let extra = headers_size(&headers);
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.status = Some(status);
        if flow.response_at.is_none() {
            flow.response_at = Some(crate::clock::now());
        }
        flow.response_headers = headers;
        if let Some(protocol) = protocol {
            flow.protocol = protocol;
        }
        flow.rev = rev;
        flow.accounted += extra;
        self.bytes += extra;
        self.evict(id);
    }

    pub fn set_response_trailers(&mut self, id: u64, trailers: Vec<(String, String)>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(flow.response_trailers());
        let new_size = headers_size(&trailers);
        flow.set_response_trailers(trailers);
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old) + new_size;
        self.bytes = self.bytes.saturating_sub(old) + new_size;
        self.evict(id);
    }

    pub fn set_error(&mut self, id: u64, error: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.error = Some(error.into());
            if flow.finished_at.is_none() {
                flow.finished_at = Some(crate::clock::now());
            }
            flow.rev = rev;
        }
    }

    /// Attaches an informational notice (e.g. active TCP/TLS passthrough reason)
    /// without marking the connection finished.
    pub fn set_tunnel_notice(&mut self, id: u64, notice: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.error = Some(notice.into());
            flow.rev = rev;
        }
    }

    pub fn add_transfer(&mut self, id: u64, direction: Direction, bytes: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        match direction {
            Direction::Request => flow.request_bytes = flow.request_bytes.saturating_add(bytes),
            Direction::Response => flow.response_bytes = flow.response_bytes.saturating_add(bytes),
        }
        flow.rev = rev;
    }

    pub fn add_message(
        &mut self,
        id: u64,
        direction: Direction,
        kind: impl Into<String>,
        text: impl Into<String>,
    ) {
        const COUNT_CAP: usize = 200;
        const BYTE_CAP: usize = 256 * 1024;
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.rev = rev;
        if flow.messages_truncated || flow.messages.len() >= COUNT_CAP {
            flow.messages_truncated = true;
            return;
        }
        let used: usize = flow.messages.iter().map(|message| message.text.len()).sum();
        if used >= BYTE_CAP {
            flow.messages_truncated = true;
            return;
        }
        let mut text = text.into();
        let room = BYTE_CAP - used;
        if text.len() > room {
            let end = text.floor_char_boundary(room);
            text.truncate(end);
            flow.messages_truncated = true;
        }
        flow.messages.push(Message {
            direction,
            kind: kind.into(),
            text,
        });
    }

    pub fn retarget(&mut self, id: u64, host: String, path: String, url: String) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.host = host;
            flow.path = path;
            flow.url = url;
            flow.rev = rev;
        }
    }

    pub fn mark_messages_truncated(&mut self, id: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.messages_truncated = true;
            flow.rev = rev;
        }
    }

    pub fn replace_request(&mut self, id: u64, headers: Vec<(String, String)>, body: Vec<u8>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.request_headers) + flow.request_body.len();
        let new_size = headers_size(&headers) + body.len();
        flow.request_headers = headers;
        flow.request_body = body;
        flow.request_spill = None;
        flow.set_request_expired(None);
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old) + new_size;
        self.bytes = self.bytes.saturating_sub(old) + new_size;
        self.spill_flow_if_needed(id, crate::clock::now());
    }

    pub fn replace_response(
        &mut self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.response_headers) + flow.response_body.len();
        let new_size = headers_size(&headers) + body.len();
        flow.status = Some(status);
        flow.response_headers = headers;
        flow.response_body = body;
        flow.response_spill = None;
        flow.set_response_expired(None);
        flow.response_truncated = false;
        if flow.response_at.is_none() {
            flow.response_at = Some(crate::clock::now());
        }
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old) + new_size;
        self.bytes = self.bytes.saturating_sub(old) + new_size;
        self.spill_flow_if_needed(id, crate::clock::now());
        self.evict(id);
    }

    pub fn clear_response(&mut self, id: u64) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let old = headers_size(&flow.response_headers)
            + headers_size(flow.response_trailers())
            + flow.response_body.len();
        flow.status = None;
        flow.response_at = None;
        flow.response_headers.clear();
        flow.set_response_trailers(Vec::new());
        flow.response_body.clear();
        flow.response_spill = None;
        flow.set_response_expired(None);
        flow.response_truncated = false;
        flow.set_response_encoding_error(None);
        flow.response_bytes = 0;
        flow.rev = rev;
        flow.accounted = flow.accounted.saturating_sub(old);
        self.bytes = self.bytes.saturating_sub(old);
    }

    pub fn set_started(&mut self, id: u64, started: SystemTime) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.started = started;
            flow.rev = rev;
        }
    }

    /// Restores timing and wire sizes after an import. `None` byte counts fall
    /// back to the stored body length. Timestamps overwrite the ones `set_response`
    /// and `mark_finished` just wrote.
    pub fn restore_imported(
        &mut self,
        id: u64,
        response_at: Option<SystemTime>,
        finished_at: Option<SystemTime>,
        request_bytes: Option<u64>,
        response_bytes: Option<u64>,
    ) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        if let Some(at) = response_at {
            flow.response_at = Some(at);
        }
        if let Some(at) = finished_at {
            flow.finished_at = Some(at);
        }
        let req_len = flow
            .request_spill
            .map(|sref| sref.len as u64)
            .unwrap_or(flow.request_body.len() as u64);
        let res_len = flow
            .response_spill
            .map(|sref| sref.len as u64)
            .unwrap_or(flow.response_body.len() as u64);
        flow.request_bytes = request_bytes.unwrap_or(req_len);
        flow.response_bytes = response_bytes.unwrap_or(res_len);
        flow.rev = rev;
    }

    pub fn clear(&mut self) {
        self.next_rev += 1;
        self.clear_undo = None;
        self.flows.clear();
        self.flows.shrink_to_fit();
        self.ids_unsorted = false;
        self.id_index.clear();
        self.marker_count = 0;
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.spill.clear();
        self.bytes = 0;
        self.dropped = 0;
        self.cached_total = None;
        trim_memory();
    }

    /// Clears all flows into a temporary 5-second undo slot.
    /// Returns the number of flows stashed (`0` if the session was already empty).
    pub fn clear_with_undo(&mut self) -> usize {
        self.clear_with_undo_at(crate::clock::now(), CLEAR_UNDO_TTL)
    }

    pub fn clear_with_undo_at(&mut self, now: SystemTime, ttl: Duration) -> usize {
        let count = self.flows.len();
        if count == 0 {
            self.expire_clear_undo_at(now);
            return 0;
        }
        self.clear_undo = None;
        self.next_rev += 1;
        self.bytes = 0;
        self.ids_unsorted = false;
        self.id_index.clear();
        self.marker_count = 0;
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.session_epoch = self.session_epoch.wrapping_add(1);
        let snapshot = ClearUndoSnapshot {
            flows: std::mem::take(&mut self.flows),
            dropped: std::mem::take(&mut self.dropped),
            cached_total: self.cached_total.take(),
            expires_at: now + ttl,
        };
        self.clear_undo = Some(snapshot);
        count
    }

    /// Restores stashed flows if still within the undo window, merging with any
    /// new flows that arrived after clear without ID collisions.
    pub fn undo_clear(&mut self) -> usize {
        self.undo_clear_at(crate::clock::now())
    }

    pub fn undo_clear_at(&mut self, now: SystemTime) -> usize {
        let Some(mut snapshot) = self.clear_undo.take() else {
            return 0;
        };
        if now >= snapshot.expires_at {
            if self.flows.is_empty() {
                self.spill.clear();
            }
            trim_memory();
            return 0;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        let restored = if self.flows.is_empty() {
            let count = snapshot.flows.len();
            for flow in &mut snapshot.flows {
                self.next_id = self.next_id.max(flow.id);
                flow.rev = rev;
            }
            self.flows = snapshot.flows;
            count
        } else {
            self.ensure_id_index_if_unsorted();
            let mut merged = VecDeque::with_capacity(snapshot.flows.len() + self.flows.len());
            let mut remapped = false;
            let count = snapshot.flows.len();
            for mut flow in snapshot.flows {
                if self.index_of(flow.id).is_some() {
                    self.next_id += 1;
                    flow.id = self.next_id;
                    remapped = true;
                } else {
                    self.next_id = self.next_id.max(flow.id);
                }
                flow.rev = rev;
                merged.push_back(flow);
            }
            if !remapped
                && is_strictly_ascending_flows(&merged)
                && is_strictly_ascending_flows(&self.flows)
            {
                self.flows = merge_ascending_flows(merged, std::mem::take(&mut self.flows));
            } else {
                merged.extend(self.flows.drain(..));
                self.flows = merged;
            }
            count
        };
        self.recompute_bookkeeping();
        self.session_epoch = self.session_epoch.wrapping_add(1);
        self.dropped = self.dropped.saturating_add(snapshot.dropped);
        if let Some(old_total) = snapshot.cached_total {
            self.cached_total = Some(old_total.saturating_add(self.cached_total.unwrap_or(0)));
        }
        restored
    }

    /// Drops the stashed undo snapshot once its deadline has passed.
    pub fn expire_clear_undo(&mut self) -> bool {
        self.expire_clear_undo_at(crate::clock::now())
    }

    pub fn expire_clear_undo_at(&mut self, now: SystemTime) -> bool {
        let expired = self
            .clear_undo
            .as_ref()
            .is_some_and(|snapshot| now >= snapshot.expires_at);
        if !expired {
            return false;
        }
        self.clear_undo = None;
        if self.flows.is_empty() {
            self.spill.clear();
        }
        trim_memory();
        true
    }

    #[cfg(test)]
    pub fn has_clear_undo_at(&self, now: SystemTime) -> Option<usize> {
        self.clear_undo
            .as_ref()
            .filter(|snapshot| now < snapshot.expires_at)
            .map(|snapshot| snapshot.flows.len())
    }

    /// Removes all unpinned flows while keeping pinned flows intact.
    /// Cleared unpinned flows remain recoverable via [`Self::undo_clear`] during `CLEAR_UNDO_TTL`.
    /// Returns the number of flows removed.
    pub fn clear_unpinned(&mut self) -> usize {
        self.clear_unpinned_with_undo_at(crate::clock::now(), CLEAR_UNDO_TTL)
    }

    pub fn clear_unpinned_with_undo_at(&mut self, now: SystemTime, ttl: Duration) -> usize {
        if self.flows.is_empty() {
            self.expire_clear_undo_at(now);
            return 0;
        }
        let mut stashed_flows = VecDeque::new();
        let mut kept_flows = VecDeque::with_capacity(self.flows.len());
        for flow in self.flows.drain(..) {
            if flow.pinned {
                kept_flows.push_back(flow);
            } else {
                stashed_flows.push_back(flow);
            }
        }
        self.flows = kept_flows;
        let removed = stashed_flows.len();
        if removed == 0 {
            self.expire_clear_undo_at(now);
            return 0;
        }
        self.clear_undo = None;
        self.next_rev += 1;
        self.flows.shrink_to_fit();
        self.recompute_bookkeeping();
        self.session_epoch = self.session_epoch.wrapping_add(1);
        let dropped = std::mem::take(&mut self.dropped);
        let stashed_total = self.cached_total.map(|total| {
            let kept = total.saturating_sub(removed);
            self.cached_total = Some(kept);
            removed
        });
        self.clear_undo = Some(ClearUndoSnapshot {
            flows: stashed_flows,
            dropped,
            cached_total: stashed_total,
            expires_at: now + ttl,
        });
        trim_memory();
        removed
    }

    pub fn set_comment(&mut self, id: u64, comment: impl Into<String>) -> bool {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return false;
        };
        flow.comment = comment.into().trim().to_string();
        flow.rev = rev;
        true
    }

    pub fn set_color(&mut self, id: u64, color: Option<String>) -> bool {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return false;
        };
        flow.set_color(color);
        flow.rev = rev;
        true
    }

    pub fn set_flow_color(&mut self, id: u64, color: Option<super::FlowColor>) -> bool {
        self.set_color(id, color.map(|c| c.as_str().to_string()))
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn set_rule_hit(&mut self, id: u64, hit: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.rule_hit = hit.into();
            flow.rev = rev;
        }
    }

    pub fn set_rule_hit_details(
        &mut self,
        id: u64,
        hit: impl Into<String>,
        mut hits: Vec<RuleHit>,
    ) {
        hits.truncate(MAX_RULE_HITS);
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.rule_hit = hit.into();
            flow.rule_hits = hits;
            flow.rev = rev;
        }
    }

    pub fn append_rule_hit(&mut self, id: u64, rule_hit: RuleHit) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if !rule_hit.verb.is_empty()
                && !flow
                    .rule_hit
                    .split_whitespace()
                    .any(|token| token == rule_hit.verb)
            {
                if flow.rule_hit.is_empty() {
                    flow.rule_hit = rule_hit.verb.clone();
                } else {
                    flow.rule_hit.push(' ');
                    flow.rule_hit.push_str(&rule_hit.verb);
                }
            }
            if !flow.rule_hits.contains(&rule_hit) && flow.rule_hits.len() < MAX_RULE_HITS {
                flow.rule_hits.push(rule_hit);
            }
            flow.rev = rev;
        }
    }

    pub fn set_protocol(&mut self, id: u64, protocol: Protocol) {
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            flow.protocol = protocol;
            flow.rev = rev;
        }
    }

    pub fn set_encoding_error(&mut self, id: u64, direction: Direction, error: impl Into<String>) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        flow.rev = rev;
        let err = Some(error.into());
        match direction {
            Direction::Request => flow.set_request_encoding_error(err),
            Direction::Response => flow.set_response_encoding_error(err),
        }
    }

    /// Appends decompressed bytes. Returns whether this direction is now truncated.
    pub fn append_body(&mut self, id: u64, direction: Direction, data: &[u8]) -> bool {
        self.append_body_capped(id, direction, data, self.body_cap)
    }

    /// Appends captured bytes up to `cap` bytes without marking `truncated` when `cap == 0`.
    pub fn append_body_capped(
        &mut self,
        id: u64,
        direction: Direction,
        data: &[u8],
        cap: usize,
    ) -> bool {
        let cap = cap.min(MAX_BODY_CAP);
        if cap == 0 {
            return false;
        }
        if data.is_empty() {
            return self
                .get(id)
                .map(|flow| match direction {
                    Direction::Request => flow.request_truncated,
                    Direction::Response => flow.response_truncated,
                })
                .unwrap_or(false);
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return false;
        };
        flow.rev = rev;
        let (buf, truncated) = match direction {
            Direction::Request => (&mut flow.request_body, &mut flow.request_truncated),
            Direction::Response => (&mut flow.response_body, &mut flow.response_truncated),
        };
        if *truncated || buf.len() >= cap {
            *truncated = true;
            return true;
        }
        let room = cap - buf.len();
        let take = room.min(data.len());
        buf.extend_from_slice(&data[..take]);
        let overflow = take < data.len();
        if overflow {
            *truncated = true;
        }
        let added = take;
        flow.accounted += added;
        let truncated_now = *truncated;
        self.bytes += added;
        self.evict(id);
        truncated_now
    }

    /// Marks `direction`'s body as truncated when a streaming decoder hit the active byte cap.
    pub fn mark_body_truncated(&mut self, id: u64, direction: Direction) {
        self.next_rev += 1;
        let rev = self.next_rev;
        let Some(flow) = self.get_mut_touch(id) else {
            return;
        };
        let truncated = match direction {
            Direction::Request => &mut flow.request_truncated,
            Direction::Response => &mut flow.response_truncated,
        };
        if !*truncated {
            *truncated = true;
            flow.rev = rev;
        }
    }

    pub fn set_method(&mut self, id: u64, method: impl Into<String>) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        let next = method.into().trim().to_ascii_uppercase();
        if next.is_empty() || self.flows[idx].method == next {
            return false;
        }
        self.next_rev += 1;
        let rev = self.next_rev;
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let flow = &mut self.flows[idx];
        flow.method = next;
        flow.rev = rev;
        true
    }
}

pub(super) fn is_strictly_ascending_flows(flows: &VecDeque<Flow>) -> bool {
    let mut prev: Option<u64> = None;
    for flow in flows {
        if prev.is_some_and(|p| flow.id <= p) {
            return false;
        }
        prev = Some(flow.id);
    }
    true
}

fn merge_ascending_flows(mut left: VecDeque<Flow>, mut right: VecDeque<Flow>) -> VecDeque<Flow> {
    let mut out = VecDeque::with_capacity(left.len() + right.len());
    while let (Some(l), Some(r)) = (left.front(), right.front()) {
        if l.id <= r.id {
            out.push_back(left.pop_front().unwrap());
        } else {
            out.push_back(right.pop_front().unwrap());
        }
    }
    out.extend(left);
    out.extend(right);
    out
}

/// Hints to the OS allocator to release freed and purgeable pages back to the kernel.
pub fn trim_memory() {
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize);
        }
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0);
    }
}
