//! Read, hydration, slice iteration, and filter planning methods on [`Session`].

use std::time::SystemTime;

#[cfg(test)]
use std::time::Duration;

use super::filter::{BodySource, FilterPlan, FlowQuery, PlanItem};
use super::spill::{BodyReadPlan, DeferredFlowHydration};
use super::{Direction, Flow, Session};

impl Session {
    pub fn len(&self) -> usize {
        self.cached_total.unwrap_or(self.flows.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterates flows directly from internal slices with zero disk hydration.
    pub fn iter_flows(&self) -> impl Iterator<Item = &Flow> {
        let (front, back) = self.flows.as_slices();
        front.iter().chain(back.iter())
    }

    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, Flow> {
        self.flows.iter()
    }

    pub fn memory_bytes(&self) -> usize {
        self.bytes
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    #[cfg(test)]
    pub fn ttfb(&self, id: u64) -> Option<Duration> {
        let flow = self.get(id)?;
        flow.response_at?.duration_since(flow.started).ok()
    }

    #[cfg(test)]
    pub fn duration(&self, id: u64) -> Option<Duration> {
        let flow = self.get(id)?;
        flow.finished_at?.duration_since(flow.started).ok()
    }

    pub fn get(&self, id: u64) -> Option<&Flow> {
        let idx = self.index_of(id)?;
        self.flows.get(idx)
    }

    /// Prepares a [`Flow`] snapshot and open spill handles so disk `pread` can run outside the session lock.
    pub fn deferred_hydration(&self, id: u64) -> Option<DeferredFlowHydration> {
        let mut flow = self.get(id)?.clone();
        let req_spill = if let Some(sref) = flow.request_spill {
            match self.spill.reader(sref) {
                Some(io) => Some((sref, io)),
                None => {
                    flow.set_request_expired(Some(sref.len as usize));
                    None
                }
            }
        } else {
            None
        };
        let res_spill = if let Some(sref) = flow.response_spill {
            match self.spill.reader(sref) {
                Some(io) => Some((sref, io)),
                None => {
                    flow.set_response_expired(Some(sref.len as usize));
                    None
                }
            }
        } else {
            None
        };
        Some(DeferredFlowHydration {
            flow,
            req_spill,
            res_spill,
        })
    }

    /// Clones flow `id` and loads any spilled request/response bodies from the
    /// temporary segment store. If a segment was rotated or expired, sets
    /// `request_expired` / `response_expired` to the original byte length.
    pub fn hydrated(&self, id: u64) -> Option<Flow> {
        let mut flow = self.get(id)?.clone();
        if let Some(sref) = flow.request_spill {
            match self.spill.read(sref) {
                Some(bytes) => flow.request_body = bytes,
                None => flow.set_request_expired(Some(sref.len as usize)),
            }
        }
        if let Some(sref) = flow.response_spill {
            match self.spill.read(sref) {
                Some(bytes) => flow.response_body = bytes,
                None => flow.set_response_expired(Some(sref.len as usize)),
            }
        }
        Some(flow)
    }

    /// Clones inline bytes or prepares an unlocked spill descriptor for one flow direction.
    pub fn plan_body_read(&self, id: u64, direction: Direction) -> Option<BodyReadPlan> {
        let flow = self.get(id)?;
        if flow.is_marker() {
            return None;
        }
        let (inline, spill) = match direction {
            Direction::Request => (&flow.request_body, flow.request_spill),
            Direction::Response => (&flow.response_body, flow.response_spill),
        };
        if !inline.is_empty() {
            return Some(BodyReadPlan::Inline(inline.clone()));
        }
        if let Some(sref) = spill {
            return match self.spill.reader(sref) {
                Some(io) => Some(BodyReadPlan::Spill(io)),
                None => Some(BodyReadPlan::Inline(Vec::new())),
            };
        }
        Some(BodyReadPlan::Inline(Vec::new()))
    }

    /// True when `id` is in the web cache and either has not loaded detail yet
    /// or its server `rev` advanced since the last [`Session::fill_cached_detail`].
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn cached_needs_detail(&self, id: u64) -> bool {
        self.get(id).is_some_and(Flow::detail_pending)
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn flows(&self) -> Vec<Flow> {
        self.flows_matching("")
    }

    /// Flows that match `filter`, oldest first, with spilled bodies hydrated from disk.
    /// An empty filter is the whole session. Live callers plan outside the lock.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn flows_matching(&self, filter: &str) -> Vec<Flow> {
        self.matching_with_previous_start(filter)
            .into_iter()
            .filter_map(|(id, _)| self.hydrated(id))
            .collect()
    }

    /// Hydrates a single flow only if it matches `filter`.
    pub fn hydrated_matching(&self, id: u64, filter: &str) -> Option<Flow> {
        let flow = self.get(id)?;
        let query = FlowQuery::parse(filter);
        let active_marker = if query.needs_marker() {
            self.active_marker_for(id)
        } else {
            None
        };
        let mut now = None;
        if !query.matches(flow, active_marker, &self.spill, &mut now) {
            return None;
        }
        self.hydrated(id)
    }

    /// Returns the label of the active timeline marker for `target_id`
    /// (the marker itself if `target_id` is a marker, or the most recent preceding marker).
    pub fn active_marker_for(&self, target_id: u64) -> Option<&str> {
        let mut current: Option<&str> = None;
        for flow in &self.flows {
            if flow.is_marker() {
                current = Some(flow.path.as_str());
            }
            if flow.id == target_id {
                return current;
            }
        }
        None
    }

    /// Counts non-marker flows belonging to the timeline section started by marker `marker_id`.
    pub fn flows_in_marker_section(&self, marker_id: u64) -> usize {
        let mut inside = false;
        let mut count = 0usize;
        for flow in &self.flows {
            if flow.id == marker_id {
                if !flow.is_marker() {
                    return 0;
                }
                inside = true;
                continue;
            }
            if inside {
                if flow.is_marker() {
                    break;
                }
                count += 1;
            }
        }
        count
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn ids_matching(&self, filter: &str) -> Vec<u64> {
        self.matching_with_previous_start(filter)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// Splits a filter into metadata hits and spill probes. [`FilterPlan::finish`]
    /// reads spilled bodies without the session lock.
    pub fn plan_filter(&self, filter: &str) -> FilterPlan {
        self.plan_filter_after(filter, 0).0
    }

    /// Plans filtering strictly for flows with `id > after_id` and returns
    /// `(plan, safe_cursor_id)`, where `safe_cursor_id` stops right before the
    /// earliest still-in-flight flow so finished non-matching flows are not
    /// re-scanned on subsequent incremental waits.
    pub fn plan_filter_after(&self, filter: &str, after_id: u64) -> (FilterPlan, u64) {
        let start = if after_id == 0 || self.ids_unsorted {
            0
        } else {
            self.flows.partition_point(|flow| flow.id <= after_id)
        };
        let remaining = self.flows.len().saturating_sub(start);
        let mut safe_cursor = after_id;
        let mut saw_unfinished = self.ids_unsorted;
        let mut advance_cursor = |flow: &Flow| {
            if !saw_unfinished {
                if flow.is_marker() || flow.finished_at.is_some() || flow.error.is_some() {
                    safe_cursor = flow.id;
                } else {
                    saw_unfinished = true;
                }
            }
        };

        if filter.trim().is_empty() {
            let mut out = Vec::with_capacity(remaining);
            let mut previous = None;
            for flow in self.flows.range(start..) {
                advance_cursor(flow);
                if after_id > 0 && flow.id <= after_id {
                    continue;
                }
                out.push((flow.id, previous));
                previous = Some(flow.started);
            }
            return (FilterPlan::ready_only(out), safe_cursor);
        }
        let query = FlowQuery::parse(filter);
        let need_body = query.needs_body();
        let need_op = query.needs_op();
        let mut current_marker: Option<&str> = if start > 0 && query.needs_marker() {
            self.flows
                .range(..start)
                .rev()
                .find(|flow| flow.is_marker())
                .map(|flow| flow.path.as_str())
        } else {
            None
        };
        if !need_body && !need_op {
            let mut out = Vec::new();
            let mut previous = None;
            let mut now = None;
            for flow in self.flows.range(start..) {
                advance_cursor(flow);
                if flow.is_marker() {
                    current_marker = Some(flow.path.as_str());
                }
                if after_id > 0 && flow.id <= after_id {
                    continue;
                }
                if query.matches_meta(flow, current_marker, &mut now) {
                    out.push((flow.id, previous));
                    previous = Some(flow.started);
                }
            }
            return (FilterPlan::ready_only(out), safe_cursor);
        }
        let mut items = Vec::new();
        let mut now = None;
        for flow in self.flows.range(start..) {
            advance_cursor(flow);
            if flow.is_marker() {
                current_marker = Some(flow.path.as_str());
            }
            if after_id > 0 && flow.id <= after_id {
                continue;
            }
            if !query.matches_meta(flow, current_marker, &mut now) {
                continue;
            }
            self.push_deferred_filter_item(&query, need_body, need_op, flow, &mut items);
        }
        (FilterPlan::deferred(query, items), safe_cursor)
    }

    fn push_deferred_filter_item(
        &self,
        query: &FlowQuery,
        need_body: bool,
        need_op: bool,
        flow: &Flow,
        items: &mut Vec<PlanItem>,
    ) {
        let req_on_disk = flow.request_spill.is_some();
        let res_on_disk = need_body && flow.response_spill.is_some();
        if !req_on_disk && !res_on_disk {
            let req = flow.request_body.as_slice();
            let res = if need_body {
                flow.response_body.as_slice()
            } else {
                &[]
            };
            let messages = if need_body {
                flow.messages.as_slice()
            } else {
                &[]
            };
            if query.matches_payload(&flow.path, req, res, messages) {
                items.push(PlanItem::Ready {
                    id: flow.id,
                    started: flow.started,
                });
            }
            return;
        }
        let req = if req_on_disk {
            flow.request_spill
                .and_then(|sref| self.spill.reader(sref))
                .map(BodySource::File)
                .unwrap_or(BodySource::Empty)
        } else {
            BodySource::Memory(flow.request_body.clone())
        };
        let res = if res_on_disk {
            flow.response_spill
                .and_then(|sref| self.spill.reader(sref))
                .map(BodySource::File)
                .unwrap_or(BodySource::Empty)
        } else if need_body {
            BodySource::Memory(flow.response_body.clone())
        } else {
            BodySource::Empty
        };
        items.push(PlanItem::Probe {
            id: flow.id,
            started: flow.started,
            path: if need_op {
                flow.path.clone()
            } else {
                String::new()
            },
            req,
            res,
            messages: if need_body {
                flow.messages.clone()
            } else {
                Vec::new()
            },
        });
    }

    /// Matching ids, oldest first. The time is when the previous *visible*
    /// flow started. A row the filter hides does not count.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn matching_with_previous_start(&self, filter: &str) -> Vec<(u64, Option<SystemTime>)> {
        self.plan_filter(filter).finish()
    }
}
