//! Detail inspector state transitions, lazy body/LLM sync, and polling refresh for `MobileAppState`.

use std::borrow::Cow;
use std::sync::Arc;

use nsh_core::prelude::*;
use zniff_core::{llm_stream, present, session};
use zniff_ui::json_tree::update_json_body_signal;
use zniff_ui::primitives::HeaderLine;

use crate::state::{DetailSection, FlowDetailSnapshot, MobileAppState, MobileRoute};

fn has_sse_content_type(headers: &[(String, String)]) -> bool {
    present::content_type(headers).is_some_and(|ct| {
        present::find_bytes_ascii_ignore_case(ct.as_bytes(), b"event-stream", 0).is_some()
    })
}

fn build_body_form(ct: Option<&str>, raw: &[u8]) -> Vec<HeaderLine> {
    let pairs = present::multipart_pairs(ct, raw).or_else(|| {
        std::str::from_utf8(raw)
            .ok()
            .filter(|t| present::is_form(ct, t))
            .map(present::form_pairs)
    });
    let Some(pairs) = pairs else {
        return Vec::new();
    };
    pairs
        .into_iter()
        .enumerate()
        .map(|(idx, (name, value))| HeaderLine {
            key: idx as u32,
            hint: present::annotate_value(&name, &value),
            name,
            value,
        })
        .collect()
}

fn build_body_image_preview(
    ct: Option<&str>,
    raw: &[u8],
    truncated: bool,
) -> (Option<SharedString>, Option<String>) {
    if truncated || raw.is_empty() {
        return (None, None);
    }
    let Some(ext) = ct.and_then(present::image_extension) else {
        return (None, None);
    };
    if ext == "svg" {
        return (None, None);
    }
    let (label, mime, bytes): (&str, &str, Cow<'_, [u8]>) = match ext {
        "png" => ("PNG", "image/png", Cow::Borrowed(raw)),
        "jpg" => ("JPEG", "image/jpeg", Cow::Borrowed(raw)),
        "webp" => ("WEBP", "image/webp", Cow::Borrowed(raw)),
        "gif" => ("GIF", "image/gif", Cow::Borrowed(raw)),
        "ico" => {
            if let Some(png) = present::ico_to_png(raw) {
                ("ICO", "image/png", Cow::Owned(png))
            } else {
                match present::sniff_raster_extension(raw) {
                    Some("png") => ("PNG", "image/png", Cow::Borrowed(raw)),
                    Some("jpg") => ("JPEG", "image/jpeg", Cow::Borrowed(raw)),
                    Some("webp") => ("WEBP", "image/webp", Cow::Borrowed(raw)),
                    Some("gif") => ("GIF", "image/gif", Cow::Borrowed(raw)),
                    _ => return (None, None),
                }
            }
        }
        _ => return (None, None),
    };
    let size_str = present::bytes(raw.len());
    let meta = match present::image_pixel_size(raw) {
        Some((w, h)) => format!("{label} · {w}×{h} · {size_str}"),
        None => format!("{label} · {size_str}"),
    };
    let uri = format!("data:{mime};base64,{}", session::base64_encode(&bytes));
    (Some(SharedString::from(uri)), Some(meta))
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
        d.body_image_uri.set(None);
        d.body_image_meta.set(None);
    }

    pub(crate) fn clear_detail_state(&self) {
        self.detail_flow.set(None);
        self.detail_flow_dirty.set(false);
        self.detail_needs_hydration.set(false);
        self.detail_body_dirty.set(false);
        self.detail_llm_dirty.set(false);
        self.set_body_raw_mode(false);
        self.detail_derived.query_params.set(Vec::new());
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
        let (timing, hits, summary, gql, query_params, llm) =
            self.detail_flow.with_untracked(|opt| match opt {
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
                    let query_source = if f.url.is_empty() { &f.path } else { &f.url };
                    (
                        present::flow_timing_breakdown(f),
                        f.rule_hits.clone(),
                        f.rule_hit.clone(),
                        present::graphql_operation_label(&f.path, &f.request_body)
                            .unwrap_or_default(),
                        present::query_pairs(query_source),
                        llm,
                    )
                }
                None => (
                    present::TimingBreakdown::default(),
                    Vec::new(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                    if parse_llm { Some(None) } else { None },
                ),
            });
        d.timing.set(timing);
        d.rule_hits.set(hits);
        d.rule_hit_summary.set(summary);
        d.graphql_op.set(gql);
        d.query_params.set(query_params);
        if let Some(parsed_llm) = llm {
            d.llm_summary.set(parsed_llm);
            self.detail_llm_dirty.set(false);
        } else {
            self.detail_llm_dirty.set(true);
        }
    }

    /// Synchronizes body editor, form KV, inline image, and JSON tree signals directly from `detail_flow` & `body_side`.
    pub fn sync_detail_body(&self) {
        let d = self.detail_derived;
        let is_res = self.body_side.get_untracked() != 0;
        self.detail_flow.with_untracked(|opt| {
            let Some(snap) = opt else {
                self.clear_detail_body_signals();
                return;
            };
            let f = &snap.0;
            let (raw, headers, truncated) = if is_res {
                (&f.response_body, &f.response_headers, f.response_truncated)
            } else {
                (&f.request_body, &f.request_headers, f.request_truncated)
            };
            let ct = present::content_type(headers);
            let form = build_body_form(ct, raw);
            let form_empty = form.is_empty();
            let (img_uri, img_meta) = build_body_image_preview(ct, raw, truncated);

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
            d.body_form.set(form);
            d.body_image_uri.set(img_uri);
            d.body_image_meta.set(img_meta);
            update_json_body_signal(d.body_json, f.id, ct, raw, !form_empty);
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

    /// Single transition point keeping `body_raw_mode` and `body_tree_mode` strictly inverse.
    pub fn set_body_raw_mode(&self, raw: bool) {
        self.body_raw_mode.set(raw);
        self.body_tree_mode.set(!raw);
    }

    /// Updates `body_side` (`0` = Request, `1` = Response), resets raw toggle, and refreshes derived body signals.
    pub fn set_body_side(&self, side: u8) {
        self.set_body_raw_mode(false);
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
        let _ = self.toggle_flow_pin(id);
    }

    /// Single state transition for selecting a flow (`A -> B` reset vs `A -> A'` refresh).
    pub fn select_flow(&self, flow_id: u64, push_route_on_phone: bool) {
        if self
            .store
            .borrow()
            .flow_meta_detail(flow_id)
            .is_some_and(|f| f.is_marker())
        {
            return;
        }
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
            self.set_body_raw_mode(false);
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
