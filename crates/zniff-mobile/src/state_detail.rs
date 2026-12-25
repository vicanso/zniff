//! Detail inspector state transitions, lazy body/LLM sync, and polling refresh for `MobileAppState`.

use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::{llm_stream, present};
use zniff_ui::json_tree::update_json_body_signal;

use crate::state::{DetailSection, FlowDetailSnapshot, MobileAppState, MobileRoute};

fn has_sse_content_type(headers: &[(String, String)]) -> bool {
    present::content_type(headers).is_some_and(|ct| {
        present::find_bytes_ascii_ignore_case(ct.as_bytes(), b"event-stream", 0).is_some()
    })
}

impl MobileAppState {
    pub(crate) fn clear_detail_body_signals(&self) {
        let d = self.detail_derived;
        d.body_empty.set(true);
        d.body_lang.set(Some(SharedString::from("txt")));
        d.body_text.set(String::new());
        d.body_hex.set(Vec::new());
        d.body_form.set(Vec::new());
        d.body_json.set(None);
    }

    pub(crate) fn clear_detail_state(&self) {
        self.detail_flow.set(None);
        self.detail_flow_dirty.set(false);
        self.detail_needs_hydration.set(false);
        self.detail_body_dirty.set(false);
        self.detail_llm_dirty.set(false);
        self.sync_detail_inspector_with(true);
        self.clear_detail_body_signals();
    }

    fn sync_detail_flow(&self, next: Option<FlowDetailSnapshot>, sync_body: bool, parse_llm: bool) {
        let has_messages = next
            .as_ref()
            .is_some_and(|snap| !snap.0.messages.is_empty());
        self.detail_flow.set(next);
        self.sync_detail_inspector_with(parse_llm);
        if sync_body {
            self.sync_detail_body();
            self.detail_body_dirty.set(false);
        } else {
            self.detail_body_dirty.set(true);
        }
        let has_llm = self
            .detail_derived
            .llm_summary
            .with_untracked(Option::is_some);
        let cur_sec = self.detail_section.get_untracked();
        if (cur_sec == DetailSection::Messages && !has_messages)
            || (cur_sec == DetailSection::Llm && !has_llm && !self.detail_llm_dirty.get())
        {
            self.detail_section.set(DetailSection::Overview);
        }
    }

    /// Synchronizes overview & LLM derived signals directly from `detail_flow` (zero `effect`).
    pub fn sync_detail_inspector(&self) {
        self.sync_detail_inspector_with(true);
    }

    fn sync_detail_inspector_with(&self, parse_llm: bool) {
        let d = self.detail_derived;
        let (timing, hits, summary, gql, llm) = self.detail_flow.with_untracked(|opt| match opt {
            Some(snap) => {
                let f = &snap.0;
                let llm = if parse_llm {
                    let ttfb = f.response_at.and_then(|t| t.duration_since(f.started).ok());
                    let total = f.finished_at.and_then(|t| t.duration_since(f.started).ok());
                    Some(llm_stream::parse_llm_sse_body(
                        &f.response_headers,
                        &f.response_body,
                        ttfb,
                        total,
                    ))
                } else {
                    None
                };
                (
                    present::flow_timing_breakdown(f),
                    f.rule_hits.clone(),
                    f.rule_hit.clone(),
                    present::graphql_operation_label(&f.path, &f.request_body).unwrap_or_default(),
                    llm,
                )
            }
            None => (
                present::TimingBreakdown::default(),
                Vec::new(),
                String::new(),
                String::new(),
                if parse_llm { Some(None) } else { None },
            ),
        });
        d.timing.set(timing);
        d.rule_hits.set(hits);
        d.rule_hit_summary.set(summary);
        d.graphql_op.set(gql);
        if let Some(parsed_llm) = llm {
            d.llm_summary.set(parsed_llm);
            self.detail_llm_dirty.set(false);
        } else {
            self.detail_llm_dirty.set(true);
        }
    }

    /// Synchronizes body editor / JSON tree derived signals directly from `detail_flow` & `body_side`.
    pub fn sync_detail_body(&self) {
        let d = self.detail_derived;
        let is_res = self.body_side.get_untracked() != 0;
        self.detail_flow.with_untracked(|opt| {
            let Some(snap) = opt else {
                self.clear_detail_body_signals();
                return;
            };
            let f = &snap.0;
            let (raw, headers) = if is_res {
                (&f.response_body, &f.response_headers)
            } else {
                (&f.request_body, &f.request_headers)
            };
            let ct = present::content_type(headers);
            match std::str::from_utf8(raw) {
                Ok(txt) => {
                    let pretty = present::pretty_body(ct, txt);
                    let empty = raw.is_empty() && pretty.trim().is_empty();
                    let lang = present::editor_language(ct, &pretty).unwrap_or("txt");
                    d.body_empty.set(empty);
                    d.body_lang.set(Some(SharedString::from(lang)));
                    d.body_text.set(pretty);
                    d.body_hex.set(Vec::new());
                }
                Err(_) => {
                    if let Some(decoded) = present::pretty_binary_body(ct, raw) {
                        let lang = present::editor_language(ct, &decoded).unwrap_or("json");
                        d.body_empty.set(false);
                        d.body_lang.set(Some(SharedString::from(lang)));
                        d.body_text.set(decoded);
                        d.body_hex.set(Vec::new());
                    } else {
                        d.body_empty.set(raw.is_empty());
                        d.body_lang.set(Some(SharedString::from("txt")));
                        d.body_text.set(String::new());
                        d.body_hex.set(raw[..raw.len().min(65_536)].to_vec());
                    }
                }
            }
            d.body_form.set(Vec::new());
            update_json_body_signal(d.body_json, f.id, ct, raw, false);
        });
    }

    /// Switches detail inspector section and lazily hydrates/parses Body or LLM on demand.
    pub fn set_detail_section(&self, sec: DetailSection) {
        if self.detail_section.get_untracked() != sec {
            self.detail_section.set(sec);
        }
        let _ = self.ensure_detail_synced_for_section(sec);
    }

    pub(crate) fn refresh_detail_if_dirty(&self) {
        if self.detail_flow_dirty.get() {
            let sec = self.detail_section.get_untracked();
            let _ = self.ensure_detail_synced_for_section(sec);
        }
    }

    fn ensure_detail_synced_for_section(&self, sec: DetailSection) -> bool {
        let need_heavy = matches!(sec, DetailSection::Body | DetailSection::Llm);
        if self.detail_flow_dirty.get() || (self.detail_needs_hydration.get() && need_heavy) {
            if let Some(sel) = self.selected_flow_id.get_untracked()
                && let Some(updated) = if need_heavy {
                    self.store.borrow().flow_detail(sel)
                } else {
                    self.store.borrow().flow_meta_detail(sel)
                }
            {
                let parse_llm = sec == DetailSection::Llm
                    || (sec == DetailSection::Overview && updated.finished_at.is_some());
                self.detail_flow_dirty.set(false);
                self.detail_needs_hydration.set(!need_heavy);
                self.sync_detail_flow(
                    Some(FlowDetailSnapshot(Arc::new(updated))),
                    sec == DetailSection::Body,
                    parse_llm,
                );
                return sec == DetailSection::Body;
            }
            self.detail_flow_dirty.set(false);
        }
        let mut synced_body = false;
        if sec == DetailSection::Body && self.detail_body_dirty.replace(false) {
            self.sync_detail_body();
            synced_body = true;
        }
        if sec == DetailSection::Llm && self.detail_llm_dirty.replace(false) {
            self.sync_detail_inspector_with(true);
        }
        synced_body
    }

    /// Updates `body_side` (`0` = Request, `1` = Response) and refreshes derived body signals.
    pub fn set_body_side(&self, side: u8) {
        self.body_side.set(side);
        if !self.ensure_detail_synced_for_section(DetailSection::Body) {
            self.sync_detail_body();
        }
    }

    /// Toggles pin status on the selected flow and refreshes both list and inspector snapshots.
    pub fn toggle_selected_pin(&self) {
        let Some(id) = self
            .detail_flow
            .with_untracked(|o| o.as_ref().map(|snap| snap.0.id))
        else {
            return;
        };
        let pinned = self.store.borrow_mut().toggle_pin(id);
        let new_rev = self.store.borrow().flow_rev(id);
        self.refresh_rows_from_store();
        self.detail_flow.update(|opt| {
            if let Some(snap) = opt {
                let flow = Arc::make_mut(&mut snap.0);
                flow.pinned = pinned;
                if let Some(rev) = new_rev {
                    flow.rev = rev;
                }
            }
        });
    }

    /// Single state transition for selecting a flow (`A -> B` reset vs `A -> A'` refresh).
    pub fn select_flow(&self, flow_id: u64, push_route_on_phone: bool) {
        let prev_id = self.selected_flow_id.get_untracked();
        let hydrated = self
            .store
            .borrow()
            .flow_detail(flow_id)
            .map(|f| FlowDetailSnapshot(Arc::new(f)));
        self.selected_flow_id.set(Some(flow_id));

        if prev_id != Some(flow_id) {
            self.detail_section.set(DetailSection::Overview);
            self.body_side.set(1);
            self.body_search.set(String::new());
            self.replay_open.set(false);
            self.replay_result.set(None);
            self.replay_running.set(false);
            self.detail_derived.llm_summary.set(None);
            self.clear_detail_body_signals();
        }
        self.detail_flow_dirty.set(false);
        self.detail_needs_hydration.set(false);
        let sync_body = self.detail_section.get_untracked() == DetailSection::Body;
        self.sync_detail_flow(hydrated, sync_body, true);

        if push_route_on_phone && !self.is_tablet_split_untracked() {
            self.routes.update(|stack| {
                if !matches!(stack.last(), Some(MobileRoute::FlowDetail(id)) if *id == flow_id) {
                    if stack.len() > 1 {
                        stack.truncate(1);
                    }
                    stack.push(MobileRoute::FlowDetail(flow_id));
                }
            });
        }
    }

    pub(crate) fn refresh_selected_flow_on_poll(&self, sel: u64) {
        if !self.is_detail_visible() {
            self.detail_flow_dirty.set(true);
            self.detail_body_dirty.set(true);
            self.detail_llm_dirty.set(true);
            return;
        }
        let sec = self.detail_section.get_untracked();
        if sec == DetailSection::Body || sec == DetailSection::Llm {
            if let Some(updated) = self.store.borrow().flow_detail(sel) {
                self.detail_flow_dirty.set(false);
                self.detail_needs_hydration.set(false);
                self.sync_detail_flow(
                    Some(FlowDetailSnapshot(Arc::new(updated))),
                    sec == DetailSection::Body,
                    sec == DetailSection::Llm,
                );
            }
            return;
        }
        let meta = self.store.borrow().flow_meta_detail(sel);
        if let Some(meta) = meta {
            let need_finished_llm = sec == DetailSection::Overview
                && meta.finished_at.is_some()
                && has_sse_content_type(&meta.response_headers);
            if need_finished_llm && self.store.borrow().ring_spilled(sel).1 {
                if let Some(updated) = self.store.borrow().flow_detail(sel) {
                    self.detail_flow_dirty.set(false);
                    self.detail_needs_hydration.set(false);
                    self.sync_detail_flow(Some(FlowDetailSnapshot(Arc::new(updated))), false, true);
                }
                return;
            }
            self.detail_flow_dirty.set(false);
            self.detail_needs_hydration.set(true);
            self.sync_detail_flow(
                Some(FlowDetailSnapshot(Arc::new(meta))),
                false,
                need_finished_llm,
            );
        }
    }
}
