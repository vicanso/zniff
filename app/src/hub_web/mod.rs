//! Web-view stand-in for [`crate::proxy::Hub`].
//!
//! The browser does not capture. Mutations are posted to the server process,
//! which is the only place `Capture` listens. Reads use a session cache that
//! the view fills from `/api/state` and `/api/flows`.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use serde_json::{Value, json};

use crate::ca::Ca;
use crate::session::{
    CachedFlowDetail, CachedFlowView, ConnInfo, Direction, Message, Protocol, Session,
};

mod ops;
mod wire;

#[allow(unused_imports)]
pub use self::ops::{
    delete_web_layout, drain_web_op_errors, eval_web_layout, fetch_web_layouts, lan_revision,
    note_web_state_url, notify_poll_wake, parse_non_loopback_host, resolve_web_api_url,
    save_web_layout, server_lan_addrs, server_routed_v4, sync_web_config_diff, take_poll_wake,
    take_save_error, web_base_host,
};
#[allow(unused_imports)]
pub use self::wire::{ApiFlowView, ApiFlowsPayload, WebLayoutEntry, WebLayoutsPayload};

use self::ops::{post_op, update_server_lan};
use self::wire::{parse_detail, parse_paused, view_from_api};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakSide {
    Request,
    Response,
}

#[derive(Debug, Clone)]
pub struct BreakDecision {
    pub drop: bool,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
    pub status: Option<u16>,
}

#[derive(Debug, Default, Clone)]
pub struct ReplayOverride {
    pub method: Option<String>,
    pub url: Option<String>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

/// Present so the view can name it. The browser never binds the capture port.
pub struct Capture {
    pub addr: SocketAddr,
}

#[allow(dead_code)]
pub(crate) fn new_desktop_hub(ca: Arc<Ca>) -> anyhow::Result<Hub> {
    Hub::new(ca)
}

#[allow(dead_code)]
pub(crate) trait HubDesktopExt {}
impl HubDesktopExt for Hub {}

impl Capture {
    pub fn stop(self) {}
}

pub struct Hub {
    session: Mutex<Session>,
    generation: AtomicU64,
    preview_rev: AtomicU64,
    pub ca: Arc<Ca>,
    bypass_text: Mutex<String>,
    rules_text: Mutex<String>,
    rule_groups: Mutex<Vec<crate::config::RuleGroup>>,
    scripts: Mutex<Vec<crate::script_spec::ScriptConfig>>,
    script_summaries: Mutex<Vec<crate::script_spec::ScriptSummary>>,
    inspect_results: Mutex<HashMap<u64, crate::script_spec::ScriptInspectResult>>,
    rules_rev: AtomicU64,
    upstream_text: Mutex<String>,
    proxy_auth: Mutex<String>,
    allow_hosts: Mutex<String>,
    allow_hosts_strict: AtomicBool,
    allow_hosts_locked: AtomicBool,
    ssl_keylog_path: Mutex<String>,
    ssl_keylog_locked: AtomicBool,
    allow_denied: Mutex<crate::allow_hosts::AllowDeniedSummary>,
    rules_on: AtomicBool,
    breaks_on: AtomicBool,
    show_tunnels: AtomicBool,
    paused_queue: Mutex<Vec<(u64, BreakSide)>>,
    active_ws_ids: Mutex<Vec<u64>>,
    in_flight_details: Mutex<HashSet<u64>>,
    pagination: Mutex<crate::ui::WebFlowsPagination>,
    share_id: Mutex<Option<String>>,
    relay_accept: AtomicBool,
    relay_token: Mutex<String>,
    max_body_mb: AtomicU8,
}

impl Hub {
    pub fn new(ca: Arc<Ca>) -> anyhow::Result<Self> {
        zniff_core::clock::set_wasm_unix_ms(nsh_core::time::unix_ms);
        Ok(Self {
            session: Mutex::new(Session::default()),
            generation: AtomicU64::new(1),
            preview_rev: AtomicU64::new(0),
            ca,
            bypass_text: Mutex::new(String::new()),
            rules_text: Mutex::new(String::new()),
            rule_groups: Mutex::new(Vec::new()),
            scripts: Mutex::new(Vec::new()),
            script_summaries: Mutex::new(Vec::new()),
            inspect_results: Mutex::new(HashMap::new()),
            rules_rev: AtomicU64::new(0),
            upstream_text: Mutex::new(String::new()),
            proxy_auth: Mutex::new(String::new()),
            allow_hosts: Mutex::new(String::new()),
            allow_hosts_strict: AtomicBool::new(false),
            allow_hosts_locked: AtomicBool::new(false),
            ssl_keylog_path: Mutex::new(String::new()),
            ssl_keylog_locked: AtomicBool::new(false),
            allow_denied: Mutex::new(crate::allow_hosts::AllowDeniedSummary::default()),
            rules_on: AtomicBool::new(true),
            breaks_on: AtomicBool::new(true),
            show_tunnels: AtomicBool::new(false),
            paused_queue: Mutex::new(Vec::new()),
            active_ws_ids: Mutex::new(Vec::new()),
            in_flight_details: Mutex::new(HashSet::new()),
            pagination: Mutex::new(crate::ui::WebFlowsPagination::default()),
            share_id: Mutex::new(None),
            relay_accept: AtomicBool::new(false),
            relay_token: Mutex::new(String::new()),
            max_body_mb: AtomicU8::new(crate::config::DEFAULT_MAX_BODY_MB),
        })
    }

    pub fn max_body_mb(&self) -> u8 {
        crate::config::clamp_max_body_mb(self.max_body_mb.load(Ordering::Acquire))
    }

    #[allow(dead_code)]
    pub fn body_cap(&self) -> usize {
        crate::config::max_body_cap_bytes(self.max_body_mb())
    }

    fn apply_state_prefs(&self, prefs: &Value) -> bool {
        let mut changed = false;
        if let Some(accept) = prefs.get("relay_accept").and_then(Value::as_bool)
            && self.relay_accept.swap(accept, Ordering::Relaxed) != accept
        {
            changed = true;
        }
        if let Some(mb) = prefs.get("max_body_mb").and_then(Value::as_u64) {
            let next = crate::config::clamp_max_body_mb(mb.clamp(1, u64::from(u8::MAX)) as u8);
            if self.max_body_mb.swap(next, Ordering::AcqRel) != next {
                self.session
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .set_body_cap(crate::config::max_body_cap_bytes(next));
                changed = true;
            }
        }
        if let Some(auth) = prefs.get("proxy_auth").and_then(Value::as_str) {
            let next = auth.trim().to_string();
            let mut guard = self
                .proxy_auth
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(hosts) = prefs.get("allow_hosts").and_then(Value::as_str) {
            let next = hosts.trim().to_string();
            let mut guard = self
                .allow_hosts
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(strict) = prefs.get("allow_hosts_strict").and_then(Value::as_bool)
            && self.allow_hosts_strict.swap(strict, Ordering::Relaxed) != strict
        {
            changed = true;
        }
        if let Some(locked) = prefs.get("allow_hosts_locked").and_then(Value::as_bool)
            && self.allow_hosts_locked.swap(locked, Ordering::Relaxed) != locked
        {
            changed = true;
        }
        if let Some(path) = prefs.get("ssl_keylog_path").and_then(Value::as_str) {
            let mut guard = self
                .ssl_keylog_path
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != path {
                *guard = path.to_string();
                changed = true;
            }
        }
        if let Some(locked) = prefs.get("ssl_keylog_locked").and_then(Value::as_bool)
            && self.ssl_keylog_locked.swap(locked, Ordering::Relaxed) != locked
        {
            changed = true;
        }
        if let Some(raw_groups) = prefs.get("rule_groups")
            && let Ok(groups) =
                serde_json::from_value::<Vec<crate::config::RuleGroup>>(raw_groups.clone())
        {
            let next = crate::config::sanitize_rule_groups(groups);
            let mut guard = self
                .rule_groups
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                self.rules_rev.fetch_add(1, Ordering::Relaxed);
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
                changed = true;
            }
        }
        if let Some(raw_scripts) = prefs.get("scripts")
            && let Ok(parsed) =
                serde_json::from_value::<Vec<crate::script_spec::ScriptConfig>>(raw_scripts.clone())
        {
            let next = crate::script_spec::sanitize_scripts(parsed);
            let mut guard = self.scripts.lock().unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                self.rules_rev.fetch_add(1, Ordering::Relaxed);
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
                changed = true;
            }
        }
        if let Some(raw_summaries) = prefs.get("script_summaries")
            && let Ok(next) = serde_json::from_value::<Vec<crate::script_spec::ScriptSummary>>(
                raw_summaries.clone(),
            )
        {
            let mut guard = self
                .script_summaries
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
                changed = true;
            }
        }
        changed
    }

    pub fn apply_state(&self, value: &Value) {
        let mut changed = false;
        if let Some(id) = value.get("share_id").and_then(Value::as_str) {
            let next = (!id.is_empty()).then(|| id.to_string());
            let mut guard = self.share_id.lock().unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(queue) = value.get("paused_queue").and_then(Value::as_array) {
            let next: Vec<(u64, BreakSide)> = queue.iter().filter_map(parse_paused).collect();
            let mut guard = self
                .paused_queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(raw_ws) = value.get("active_ws_ids").and_then(Value::as_array) {
            let mut next: Vec<u64> = raw_ws.iter().filter_map(Value::as_u64).collect();
            next.sort_unstable();
            next.dedup();
            let mut guard = self
                .active_ws_ids
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(flows) = value.get("flows").and_then(Value::as_u64) {
            let total_changed = self.with_session(|session| {
                let rev_before = session.rev();
                session.set_cached_total(Some(flows as usize));
                session.rev() != rev_before
            });
            if flows == 0 {
                self.pagination
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .reset_for_clear();
            }
            if total_changed {
                changed = true;
            }
        }
        if let Some(epoch) = value.get("session_epoch").and_then(Value::as_u64) {
            self.pagination
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .observe_server_epoch(epoch);
        }
        if let Some(prefs) = value.get("prefs") {
            changed |= self.apply_state_prefs(prefs);
        }
        if let Some(total) = value.get("allow_denied_total").and_then(Value::as_u64) {
            let hosts: Vec<(String, u64)> = value
                .get("allow_denied_hosts")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let arr = item.as_array()?;
                            let host = arr.first()?.as_str()?.to_string();
                            let count = arr.get(1)?.as_u64()?;
                            Some((host, count))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let next = crate::allow_hosts::AllowDeniedSummary { total, hosts };
            let mut guard = self
                .allow_denied
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            if *guard != next {
                *guard = next;
                changed = true;
            }
        }
        if let Some(raw_addrs) = value.get("lan_addrs").and_then(Value::as_array) {
            let parsed_addrs: Vec<crate::lan_addrs::LanAddr> = raw_addrs
                .iter()
                .filter_map(|item| {
                    let ip_str = item.get("ip").and_then(Value::as_str)?;
                    let ip = ip_str.parse::<std::net::Ipv4Addr>().ok()?;
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some(crate::lan_addrs::LanAddr { name, ip })
                })
                .collect();
            let parsed_routed = value
                .get("routed_v4")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok());
            if update_server_lan(parsed_addrs, parsed_routed) {
                changed = true;
            }
        }
        if changed {
            self.bump();
        }
    }

    pub fn pagination_snapshot(&self) -> crate::ui::WebPaginationSnapshot {
        self.pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .snapshot()
    }

    pub fn begin_loading_older(&self) -> Option<(u64, String, Option<u64>)> {
        let next = self
            .pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .begin_loading_older();
        if next.is_some() {
            self.bump();
        }
        next
    }

    pub fn cancel_loading_older(&self) {
        self.pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .cancel_loading_older();
        self.bump();
    }

    pub fn reset_older_pages(&self) {
        self.pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .reset_for_clear();
        self.bump();
    }

    pub fn apply_flows(&self, payload: ApiFlowsPayload) {
        self.apply_flows_for_filter("", payload);
    }

    pub fn apply_flows_for_filter(&self, filter: &str, payload: ApiFlowsPayload) {
        let Some(flows) = payload.flows else {
            return;
        };
        let row_count = flows.len();
        let meta = crate::ui::WebPageMeta {
            total_matching: payload
                .total_matching
                .or(payload.total)
                .unwrap_or(row_count as u64) as usize,
            session_total: payload
                .session_total
                .or(payload.total_matching)
                .or(payload.total)
                .map(|count| count as usize),
            session_epoch: payload.session_epoch,
            has_more_older: payload
                .has_more_older
                .unwrap_or_else(|| payload.omitted.is_some_and(|o| o > 0)),
            oldest_id: payload.oldest_id,
        };
        let rows = flows
            .into_iter()
            .filter_map(view_from_api)
            .collect::<Vec<_>>();
        let mut pag = self
            .pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        self.with_session(|session| {
            pag.apply_tail_page(session, filter, rows, meta);
        });
        drop(pag);
        self.bump();
    }

    pub fn apply_older_flows(
        &self,
        expected_filter: &str,
        expected_epoch: Option<u64>,
        payload: ApiFlowsPayload,
    ) -> bool {
        let Some(flows) = payload.flows else {
            self.cancel_loading_older();
            return false;
        };
        let row_count = flows.len();
        let meta = crate::ui::WebPageMeta {
            total_matching: payload
                .total_matching
                .or(payload.total)
                .unwrap_or(row_count as u64) as usize,
            session_total: payload
                .session_total
                .or(payload.total_matching)
                .or(payload.total)
                .map(|count| count as usize),
            session_epoch: payload.session_epoch,
            has_more_older: payload
                .has_more_older
                .unwrap_or_else(|| payload.omitted.is_some_and(|o| o > 0)),
            oldest_id: payload.oldest_id,
        };
        let rows = flows
            .into_iter()
            .filter_map(view_from_api)
            .collect::<Vec<_>>();
        let mut pag = self
            .pagination
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let ok = self.with_session(|session| {
            pag.apply_older_page(session, expected_filter, expected_epoch, rows, meta)
        });
        drop(pag);
        self.bump();
        ok
    }

    pub fn fill_detail(&self, value: &Value) -> Option<u64> {
        let detail = parse_detail(value)?;
        let rev = self.with_session(|session| session.fill_cached_detail(detail))?;
        if let Some(id) = value.get("id").and_then(Value::as_u64) {
            let mut preview_changed = false;
            if let Some(inspect_val) = value.get("inspect")
                && let Ok(parsed) = serde_json::from_value::<crate::script_spec::ScriptInspectResult>(
                    inspect_val.clone(),
                )
            {
                let mut guard = self
                    .inspect_results
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if parsed.is_empty() {
                    if guard.remove(&id).is_some() {
                        preview_changed = true;
                    }
                } else {
                    if guard.get(&id) != Some(&parsed) {
                        preview_changed = true;
                    }
                    if guard.len() >= 256 && !guard.contains_key(&id) {
                        guard.clear();
                    }
                    guard.insert(id, parsed);
                }
            }
            if preview_changed {
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
            }
        }
        self.bump();
        Some(rev)
    }

    pub fn begin_detail_fetch(&self, id: u64) -> bool {
        self.in_flight_details
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(id)
    }

    pub fn end_detail_fetch(&self, id: u64) {
        self.in_flight_details
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&id);
    }

    pub fn drop_cached_flow(&self, id: u64) -> bool {
        let dropped = self.with_session(|session| session.drop_cached_flow(id));
        if dropped {
            let removed_inspect = self
                .inspect_results
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .remove(&id)
                .is_some();
            if removed_inspect {
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
            }
            self.bump();
        }
        dropped
    }

    pub fn share_id(&self) -> Option<String> {
        self.share_id
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn paused(&self) -> Option<(u64, BreakSide)> {
        self.paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .first()
            .copied()
    }

    pub fn paused_queue_len(&self) -> usize {
        self.paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .len()
    }

    pub fn paused_queue(&self) -> Vec<(u64, BreakSide)> {
        self.paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn paused_remaining_secs(&self) -> Option<u64> {
        None
    }

    pub fn active_ws_ids(&self) -> Vec<u64> {
        self.active_ws_ids
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn is_ws_active(&self, id: u64) -> bool {
        self.active_ws_ids
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .binary_search(&id)
            .is_ok()
    }

    pub fn inject_ws_frame(
        &self,
        flow_id: u64,
        direction: Direction,
        opcode: u8,
        payload: Vec<u8>,
    ) -> anyhow::Result<()> {
        crate::ws::validate_frame_input(opcode, &payload).map_err(|e| anyhow!(e))?;
        if !self.is_ws_active(flow_id) {
            return Err(anyhow!("WebSocket 未连接或已关闭"));
        }
        let dir_str = match direction {
            Direction::Request => "to_server",
            Direction::Response => "to_client",
        };
        let mut op = json!({
            "op": "ws_send",
            "id": flow_id,
            "direction": dir_str,
            "opcode": opcode,
        });
        if opcode == crate::ws::OP_TEXT
            && let Ok(text) = std::str::from_utf8(&payload)
        {
            op["data"] = json!(text);
        } else {
            op["hex"] = json!(crate::ws::encode_hex(&payload));
        }
        post_op(op);
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    pub fn with_session<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        let mut session = self.session.lock().unwrap_or_else(|err| err.into_inner());
        f(&mut session)
    }

    pub fn matching_ids(&self, filter: &str) -> (Vec<(u64, Option<SystemTime>)>, u64) {
        let (plan, rev) = self.with_session(|session| (session.plan_filter(filter), session.rev()));
        (plan.finish(), rev)
    }

    pub fn set_bypass(&self, text: &str) {
        *self
            .bypass_text
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = text.to_string();
        post_op(json!({"op": "set_bypass", "text": text}));
    }

    pub fn set_rules(&self, text: &str) {
        *self
            .rules_text
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = text.to_string();
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        post_op(json!({"op": "set_rules", "text": text}));
    }

    pub fn set_rule_groups(&self, groups: &[crate::config::RuleGroup]) {
        let next = crate::config::sanitize_rule_groups(groups.to_vec());
        *self
            .rule_groups
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = next.clone();
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        post_op(json!({"op": "set_rule_groups", "groups": next}));
    }

    pub fn rule_groups(&self) -> Vec<crate::config::RuleGroup> {
        self.rule_groups
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn set_scripts(&self, scripts: &[crate::script_spec::ScriptConfig]) {
        *self.scripts.lock().unwrap_or_else(|err| err.into_inner()) =
            crate::script_spec::sanitize_scripts(scripts.to_vec());
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
    }

    pub fn scripts(&self) -> Vec<crate::script_spec::ScriptConfig> {
        self.scripts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    #[allow(dead_code)]
    pub fn set_script_summaries(&self, summaries: &[crate::script_spec::ScriptSummary]) {
        let mut guard = self
            .script_summaries
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if *guard != summaries {
            *guard = summaries.to_vec();
            drop(guard);
            self.preview_rev.fetch_add(1, Ordering::AcqRel);
            self.bump();
        }
    }

    #[allow(dead_code)]
    pub fn script_summaries(&self) -> Vec<crate::script_spec::ScriptSummary> {
        self.script_summaries
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Updates cached `scripts` and `script_summaries` immediately from `/api/scripts` JSON (`wasm32`).
    #[allow(dead_code)]
    pub fn apply_scripts_snapshot(&self, value: &Value) {
        let Some(raw_scripts) = value.get("scripts") else {
            return;
        };
        let Ok(entries) =
            serde_json::from_value::<Vec<crate::script_spec::ScriptEntry>>(raw_scripts.clone())
        else {
            return;
        };
        let configs: Vec<crate::script_spec::ScriptConfig> = entries
            .iter()
            .filter(|entry| entry.configured)
            .map(|entry| crate::script_spec::ScriptConfig {
                id: entry.id.clone(),
                enabled: entry.enabled,
                vars: entry.vars.clone(),
            })
            .collect();
        let summaries: Vec<crate::script_spec::ScriptSummary> = entries
            .iter()
            .map(crate::script_spec::ScriptEntry::to_summary)
            .collect();
        self.set_scripts(&configs);
        self.set_script_summaries(&summaries);
    }

    pub(super) fn clear_cached_detail_views(&self) -> bool {
        let mut guard = self
            .inspect_results
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let had = !guard.is_empty();
        guard.clear();
        had
    }

    /// Returns cached whole-flow `inspect(ctx)` slots fetched via `/api/flows/{id}` (`wasm32` UI parity).
    pub(crate) fn inspect_flow_scripts(
        &self,
        flow: &crate::session::Flow,
    ) -> Option<crate::script_spec::ScriptInspectLookup> {
        self.inspect_results
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(&flow.id)
            .filter(|res| !res.is_empty())
            .cloned()
            .map(crate::script_spec::ScriptInspectLookup::Ready)
    }

    pub fn effective_rules_count(&self) -> usize {
        let combined =
            crate::rules::combine_effective_rules_text(&self.rule_groups(), &self.rules_text());
        crate::rules::parse_rules(&combined).len()
    }

    pub fn rules_revision(&self) -> u64 {
        self.rules_rev.load(Ordering::Relaxed)
    }

    pub fn preview_rev(&self) -> u64 {
        self.preview_rev.load(Ordering::Acquire)
    }

    pub fn rules_text(&self) -> String {
        self.rules_text
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn set_rules_enabled(&self, enabled: bool) {
        if self.rules_on.swap(enabled, Ordering::Relaxed) != enabled {
            self.preview_rev.fetch_add(1, Ordering::AcqRel);
        }
        post_op(json!({"op": "set_rules_enabled", "on": enabled}));
    }

    pub fn set_breaks_enabled(&self, enabled: bool) {
        self.breaks_on.store(enabled, Ordering::Relaxed);
        post_op(json!({"op": "set_breaks_enabled", "on": enabled}));
    }

    pub fn set_show_tunnel_failures(&self, show: bool) {
        self.show_tunnels.store(show, Ordering::Relaxed);
        post_op(json!({"op": "set_show_tunnel_failures", "on": show}));
    }

    pub(super) fn bump(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}
