//! Relay snapshot ingestion and WebAssembly cached view/detail synchronization.

use rustc_hash::FxHashMap;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, SystemTime};

use super::facets::relay_label;
use super::{
    ConnInfo, Flow, FlowCold, FlowDraft, LazyConnInfo, Message, Protocol, RuleHit, Session,
    headers_size,
};

/// One shared flow, already decoded from a relay `flows.json` snapshot.
#[derive(Debug, Clone)]
pub struct RelayDraft {
    pub remote_id: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub ttfb: Option<Duration>,
    pub total: Option<Duration>,
    pub comment: String,
    pub rule_hit: String,
    pub messages: Vec<Message>,
}

/// One list row cached by the web view. Desktop capture does not build these.
#[derive(Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub struct CachedFlowView {
    pub id: u64,
    pub rev: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub client_ip: String,
    pub conn_info: ConnInfo,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub started: SystemTime,
    pub response_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub pinned: bool,
    pub color: Option<String>,
    pub rule_hit: String,
    pub rule_hits: Vec<RuleHit>,
    pub comment: String,
    pub relay_source: Option<String>,
    pub grpc_status: Option<i32>,
    pub is_grpc: bool,
}

/// Headers and bodies for one cached row. A later summary keeps them.
#[derive(Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub struct CachedFlowDetail {
    pub id: u64,
    pub rev: u64,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub response_trailers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_truncated: bool,
    pub response_truncated: bool,
    pub request_encoding_error: Option<String>,
    pub response_encoding_error: Option<String>,
    pub request_expired: Option<usize>,
    pub response_expired: Option<usize>,
    pub messages: Vec<Message>,
    pub messages_truncated: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn blank_cached_flow(id: u64) -> Flow {
    Flow {
        id,
        protocol: Protocol::Http11,
        method: String::new(),
        host: String::new(),
        path: String::new(),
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
        started: SystemTime::UNIX_EPOCH,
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
        rev: 0,
        cold: Some(Box::new(FlowCold {
            cached_view: true,
            ..Default::default()
        })),
        accounted: 0,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn same_cached_view(flow: &Flow, row: &CachedFlowView) -> bool {
    flow.cached_server_rev() == row.rev
        && flow.protocol == row.protocol
        && flow.method == row.method
        && flow.host == row.host
        && flow.path == row.path
        && flow.url == row.url
        && flow.client_ip == row.client_ip
        && flow.conn_info == row.conn_info
        && flow.status == row.status
        && flow.error == row.error
        && flow.started == row.started
        && flow.response_at == row.response_at
        && flow.finished_at == row.finished_at
        && flow.request_bytes == row.request_bytes
        && flow.response_bytes == row.response_bytes
        && flow.pinned == row.pinned
        && flow.color() == row.color.as_deref()
        && flow.rule_hit == row.rule_hit
        && flow.rule_hits == row.rule_hits
        && flow.comment == row.comment
        && flow.relay_source() == row.relay_source.as_deref()
        && flow.cached_grpc_status() == row.grpc_status
        && flow.cached_is_grpc() == row.is_grpc
}

impl Session {
    /// Drops every row that arrived from `source`, including pinned ones.
    pub fn drop_relay_source(&mut self, source: &str) -> usize {
        let doomed: Vec<u64> = self
            .flows
            .iter()
            .filter(|flow| flow.relay_source() == Some(source))
            .map(|flow| flow.id)
            .collect();
        let count = doomed.len();
        self.drop_ids(&doomed);
        count
    }

    /// Replaces the rows for one share. A remote id that is already present keeps
    /// its local id. Rows from other shares and from this computer stay.
    pub fn sync_relay_share(&mut self, source: &str, drafts: Vec<RelayDraft>) {
        let incoming: HashSet<u64> = drafts.iter().map(|draft| draft.remote_id).collect();
        let doomed: Vec<u64> = self
            .flows
            .iter()
            .filter(|flow| {
                flow.relay_source() == Some(source)
                    && flow
                        .relay_remote_id()
                        .is_some_and(|remote| !incoming.contains(&remote))
            })
            .map(|flow| flow.id)
            .collect();
        self.drop_ids(&doomed);
        let label = relay_label(source);
        for draft in drafts {
            let remote_id = draft.remote_id;
            if let Some(id) = self.relay_local_id(source, remote_id) {
                self.write_relay_flow(id, source, &label, draft);
            } else {
                let id = self.open(FlowDraft {
                    protocol: draft.protocol,
                    method: if draft.method.is_empty() {
                        "GET".to_string()
                    } else {
                        draft.method.clone()
                    },
                    host: draft.host.clone(),
                    path: if draft.path.is_empty() {
                        "/".to_string()
                    } else {
                        draft.path.clone()
                    },
                    url: draft.url.clone(),
                    request_headers: Vec::new(),
                });
                self.write_relay_flow(id, source, &label, draft);
            }
        }
        self.evict(u64::MAX);
    }

    /// Fills a row after `PUT /s/{id}/flows/{remote_id}.json`. Missing rows are
    /// left alone; the stored share document still serves the page.
    pub fn apply_relay_body(
        &mut self,
        source: &str,
        remote_id: u64,
        request: Vec<u8>,
        response: Vec<u8>,
        messages: Vec<Message>,
    ) -> bool {
        let Some(id) = self.relay_local_id(source, remote_id) else {
            return false;
        };
        let Some(flow) = self.get(id) else {
            return false;
        };
        let request_headers = flow.request_headers.clone();
        let response_headers = flow.response_headers.clone();
        let status = flow.status.unwrap_or(200);
        self.replace_request(id, request_headers, request);
        self.replace_response(id, status, response_headers, response);
        if !messages.is_empty() {
            if let Some(flow) = self.get_mut_touch(id) {
                flow.messages.clear();
                flow.messages_truncated = false;
            }
            for message in messages {
                self.add_message(id, message.direction, message.kind, message.text);
            }
        }
        true
    }

    fn relay_local_id(&self, source: &str, remote_id: u64) -> Option<u64> {
        self.flows.iter().find_map(|flow| {
            (flow.relay_source() == Some(source) && flow.relay_remote_id() == Some(remote_id))
                .then_some(flow.id)
        })
    }

    fn write_relay_flow(&mut self, id: u64, source: &str, label: &str, draft: RelayDraft) {
        self.next_rev += 1;
        let rev = self.next_rev;
        {
            let Some(flow) = self.get_mut_touch(id) else {
                return;
            };
            let old = headers_size(&flow.request_headers)
                + flow.request_body.len()
                + headers_size(&flow.response_headers)
                + flow.response_body.len();
            let started = flow.started;
            flow.protocol = draft.protocol;
            flow.method = if draft.method.is_empty() {
                "GET".to_string()
            } else {
                draft.method
            };
            flow.host = draft.host;
            flow.path = if draft.path.is_empty() {
                "/".to_string()
            } else {
                draft.path
            };
            flow.url = if draft.url.is_empty() {
                if flow.host.is_empty() {
                    flow.path.clone()
                } else {
                    format!("http://{}{}", flow.host, flow.path)
                }
            } else {
                draft.url
            };
            flow.client_ip = label.to_string();
            flow.set_relay_source(Some(source.to_string()));
            flow.set_relay_remote_id(Some(draft.remote_id));
            flow.status = draft.status;
            flow.error = draft.error.filter(|text| !text.is_empty());
            flow.request_headers = draft.request_headers;
            flow.response_headers = draft.response_headers;
            flow.request_body = draft.request_body;
            flow.response_body = draft.response_body;
            flow.request_spill = None;
            flow.response_spill = None;
            flow.set_request_expired(None);
            flow.set_response_expired(None);
            flow.request_truncated = false;
            flow.response_truncated = false;
            flow.request_bytes = draft.request_bytes;
            flow.response_bytes = draft.response_bytes;
            flow.comment = draft.comment;
            flow.rule_hit = draft.rule_hit;
            flow.messages.clear();
            flow.messages_truncated = false;
            let mut used = 0usize;
            for message in draft.messages {
                if flow.messages.len() >= 200 || used >= 256 * 1024 {
                    flow.messages_truncated = true;
                    break;
                }
                used += message.text.len();
                flow.messages.push(message);
            }
            flow.response_at = draft.ttfb.map(|delta| started + delta);
            flow.finished_at = Some(started + draft.total.unwrap_or_default());
            flow.rev = rev;
            let new_size = headers_size(&flow.request_headers)
                + flow.request_body.len()
                + headers_size(&flow.response_headers)
                + flow.response_body.len();
            flow.accounted = flow.accounted.saturating_sub(old) + new_size;
            self.bytes = self.bytes.saturating_sub(old) + new_size;
        }
        self.spill_flow_if_needed(id, crate::clock::now());
    }

    /// Applies a cached summary row into a reused or blank `Flow`.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    fn upsert_cached_row(
        next_rev: &mut u64,
        old_by_id: &mut FxHashMap<u64, Flow>,
        row: CachedFlowView,
    ) -> (Flow, bool) {
        let mut flow = old_by_id
            .remove(&row.id)
            .unwrap_or_else(|| blank_cached_flow(row.id));
        let changed = !same_cached_view(&flow, &row);
        if changed {
            *next_rev += 1;
            flow.rev = *next_rev;
        }
        flow.set_cached_server_rev(row.rev);
        flow.protocol = row.protocol;
        flow.method = row.method;
        flow.host = row.host;
        flow.path = row.path;
        flow.url = row.url;
        flow.client_ip = row.client_ip;
        flow.conn_info = row.conn_info.into();
        flow.status = row.status;
        flow.error = row.error;
        flow.started = row.started;
        flow.response_at = row.response_at;
        flow.finished_at = row.finished_at;
        flow.request_bytes = row.request_bytes;
        flow.response_bytes = row.response_bytes;
        flow.pinned = row.pinned;
        flow.set_color(row.color);
        flow.rule_hit = row.rule_hit;
        flow.rule_hits = row.rule_hits;
        flow.comment = row.comment;
        flow.set_relay_source(row.relay_source);
        flow.set_cached_grpc_status(row.grpc_status);
        flow.set_cached_is_grpc(row.is_grpc);
        (flow, changed)
    }

    /// Replaces the rows the web view is showing. A summary does not erase a
    /// body already filled for that id. Desktop capture does not call this.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn replace_cached_views(&mut self, rows: Vec<CachedFlowView>) {
        self.apply_tail_cached_views(rows, false);
    }

    /// Applies the newest tail page while optionally keeping already-fetched older pages (`id < min(tail)`).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn apply_tail_cached_views(&mut self, tail: Vec<CachedFlowView>, retain_older: bool) {
        if retain_older && tail.is_empty() {
            self.apply_tail_cached_views(tail, false);
            return;
        }
        let tail_floor = retain_older
            .then(|| tail.iter().map(|r| r.id).min())
            .flatten();
        let old_ids: Vec<u64> = self.flows.iter().map(|f| f.id).collect();
        let mut retained_older = Vec::new();
        let mut old_by_id: FxHashMap<u64, Flow> = FxHashMap::default();
        for flow in self.flows.drain(..) {
            if let Some(floor) = tail_floor
                && flow.id < floor
            {
                retained_older.push(flow);
            } else {
                old_by_id.insert(flow.id, flow);
            }
        }
        let mut next = VecDeque::with_capacity(retained_older.len() + tail.len());
        next.extend(retained_older);
        let mut max_id = next.back().map_or(0, |f| f.id);
        let mut any_rev_changed = false;
        let mut next_rev = self.next_rev;
        for row in tail {
            max_id = max_id.max(row.id);
            let (flow, changed) = Self::upsert_cached_row(&mut next_rev, &mut old_by_id, row);
            any_rev_changed |= changed;
            next.push_back(flow);
        }
        self.next_rev = next_rev;
        let order_same =
            old_ids.len() == next.len() && old_ids.iter().zip(&next).all(|(a, b)| *a == b.id);
        if !order_same {
            self.next_rev += 1;
        }
        self.flows = next;
        let prev_epoch = self.prefix_epoch;
        self.recompute_bookkeeping();
        if order_same && !any_rev_changed {
            self.prefix_epoch = prev_epoch;
        }
        self.next_id = self.next_id.max(max_id.saturating_add(1));
    }

    /// Prepends an older cursor page (`before_id`) ahead of current rows, preserving hydrated details.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn merge_older_cached_views(&mut self, older: Vec<CachedFlowView>) {
        if older.is_empty() {
            return;
        }
        let existing_order: Vec<u64> = self.flows.iter().map(|f| f.id).collect();
        let mut old_by_id: FxHashMap<u64, Flow> = FxHashMap::default();
        old_by_id.reserve(self.flows.len());
        for flow in self.flows.drain(..) {
            old_by_id.insert(flow.id, flow);
        }
        let mut next = VecDeque::with_capacity(older.len() + existing_order.len());
        let mut max_id = 0_u64;
        let mut next_rev = self.next_rev;
        for row in older {
            max_id = max_id.max(row.id);
            let (flow, _) = Self::upsert_cached_row(&mut next_rev, &mut old_by_id, row);
            next.push_back(flow);
        }
        self.next_rev = next_rev;
        for id in existing_order {
            if let Some(flow) = old_by_id.remove(&id) {
                max_id = max_id.max(flow.id);
                next.push_back(flow);
            }
        }
        self.next_rev += 1;
        self.flows = next;
        self.recompute_bookkeeping();
        self.next_id = self.next_id.max(max_id.saturating_add(1));
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn set_cached_total(&mut self, total: Option<usize>) {
        if self.cached_total != total {
            self.cached_total = total;
            self.next_rev += 1;
        }
    }

    /// Removes a stale web-cache entry after the server returns `404`.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn drop_cached_flow(&mut self, id: u64) -> bool {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return false;
        };
        if !self.flows[idx].is_cached_view() {
            return false;
        }
        let was_marker = self.flows[idx].is_marker();
        self.flows.remove(idx);
        if was_marker {
            self.marker_count = self.marker_count.saturating_sub(1);
        }
        self.id_index.clear();
        self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        self.next_rev += 1;
        true
    }

    /// Stores one detail payload. Advances `rev` when payload or pending state changes.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn fill_cached_detail(&mut self, detail: CachedFlowDetail) -> Option<u64> {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(detail.id)?;
        let detail_changed;
        {
            let flow = &mut self.flows[idx];
            if detail.rev > 0
                && flow
                    .cached_detail_rev()
                    .is_some_and(|prev| detail.rev < prev)
            {
                return Some(flow.rev);
            }
            let same = flow.request_headers == detail.request_headers
                && flow.response_headers == detail.response_headers
                && flow.response_trailers() == detail.response_trailers.as_slice()
                && flow.request_body == detail.request_body
                && flow.response_body == detail.response_body
                && flow.request_truncated == detail.request_truncated
                && flow.response_truncated == detail.response_truncated
                && flow.request_encoding_error() == detail.request_encoding_error.as_deref()
                && flow.response_encoding_error() == detail.response_encoding_error.as_deref()
                && flow.request_expired() == detail.request_expired
                && flow.response_expired() == detail.response_expired
                && flow.messages == detail.messages
                && flow.messages_truncated == detail.messages_truncated;
            let was_unloaded = flow.detail_unloaded();
            let was_pending = flow.detail_pending();
            if detail.rev > 0 {
                let next_server_rev = flow.cached_server_rev().max(detail.rev);
                flow.set_cached_server_rev(next_server_rev);
                flow.set_cached_detail_rev(Some(detail.rev));
            } else {
                let server_rev = flow.cached_server_rev();
                flow.set_cached_detail_rev(Some(server_rev));
            }
            let now_unloaded = flow.detail_unloaded();
            let now_pending = flow.detail_pending();
            if !same {
                flow.request_headers = detail.request_headers;
                flow.response_headers = detail.response_headers;
                flow.set_response_trailers(detail.response_trailers);
                flow.request_body = detail.request_body;
                flow.response_body = detail.response_body;
                flow.request_truncated = detail.request_truncated;
                flow.response_truncated = detail.response_truncated;
                flow.set_request_encoding_error(detail.request_encoding_error);
                flow.set_response_encoding_error(detail.response_encoding_error);
                flow.set_request_expired(detail.request_expired);
                flow.set_response_expired(detail.response_expired);
                flow.messages = detail.messages;
                flow.messages_truncated = detail.messages_truncated;
            }
            detail_changed = !same || was_pending != now_pending || was_unloaded != now_unloaded;
        }
        if detail_changed {
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            self.flows[idx].rev = rev;
        }
        Some(self.flows[idx].rev)
    }
}
