//! Web-view stand-in for [`crate::proxy::Hub`].
//!
//! The browser does not capture. Mutations are posted to the server process,
//! which is the only place `Capture` listens. Reads use a session cache that
//! the view fills from `/api/state` and `/api/flows`.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use serde_json::{Value, json};

use crate::ca::Ca;
use crate::session::{
    CachedFlowDetail, CachedFlowView, ConnInfo, Direction, Message, Protocol, Session,
};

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
    // TEMP(M1->M3/M4 bridge)
    script_hooks: Mutex<Vec<crate::hook_spec::ScriptHookConfig>>,
    inspect_results: Mutex<HashMap<u64, crate::script_spec::ScriptInspectResult>>,
    rules_rev: AtomicU64,
    upstream_text: Mutex<String>,
    proxy_auth: Mutex<String>,
    allow_hosts: Mutex<String>,
    allow_hosts_strict: AtomicBool,
    allow_hosts_locked: AtomicBool,
    allow_denied: Mutex<crate::allow_hosts::AllowDeniedSummary>,
    rules_on: AtomicBool,
    breaks_on: AtomicBool,
    show_tunnels: AtomicBool,
    paused_queue: Mutex<Vec<(u64, BreakSide)>>,
    in_flight_details: Mutex<HashSet<u64>>,
    share_id: Mutex<Option<String>>,
    relay_accept: AtomicBool,
    relay_token: Mutex<String>,
}

impl Hub {
    pub fn new(ca: Arc<Ca>) -> anyhow::Result<Self> {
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
            script_hooks: Mutex::new(Vec::new()),
            inspect_results: Mutex::new(HashMap::new()),
            rules_rev: AtomicU64::new(0),
            upstream_text: Mutex::new(String::new()),
            proxy_auth: Mutex::new(String::new()),
            allow_hosts: Mutex::new(String::new()),
            allow_hosts_strict: AtomicBool::new(false),
            allow_hosts_locked: AtomicBool::new(false),
            allow_denied: Mutex::new(crate::allow_hosts::AllowDeniedSummary::default()),
            rules_on: AtomicBool::new(true),
            breaks_on: AtomicBool::new(true),
            show_tunnels: AtomicBool::new(false),
            paused_queue: Mutex::new(Vec::new()),
            in_flight_details: Mutex::new(HashSet::new()),
            share_id: Mutex::new(None),
            relay_accept: AtomicBool::new(false),
            relay_token: Mutex::new(String::new()),
        })
    }

    pub fn apply_state(&self, value: &Value) {
        let mut changed = false;
        if let Some(id) = value.get("share_id").and_then(Value::as_str) {
            let next = if id.is_empty() {
                None
            } else {
                Some(id.to_string())
            };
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
        if let Some(flows) = value.get("flows").and_then(Value::as_u64) {
            let total_changed = self.with_session(|session| {
                let rev_before = session.rev();
                session.set_cached_total(Some(flows as usize));
                session.rev() != rev_before
            });
            if total_changed {
                changed = true;
            }
        }
        if let Some(accept) = value
            .get("prefs")
            .and_then(|prefs| prefs.get("relay_accept"))
            .and_then(Value::as_bool)
            && self.relay_accept.swap(accept, Ordering::Relaxed) != accept
        {
            changed = true;
        }
        if let Some(auth) = value
            .get("prefs")
            .and_then(|prefs| prefs.get("proxy_auth"))
            .and_then(Value::as_str)
        {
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
        if let Some(prefs) = value.get("prefs") {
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
        }
        if let Some(raw_groups) = value
            .get("prefs")
            .and_then(|prefs| prefs.get("rule_groups"))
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
        if let Some(raw_scripts) = value.get("prefs").and_then(|prefs| prefs.get("scripts"))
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
        if let Some(raw_summaries) = value
            .get("prefs")
            .and_then(|prefs| prefs.get("script_summaries"))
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
            let parsed_addrs: Vec<crate::ui::LanAddr> = raw_addrs
                .iter()
                .filter_map(|item| {
                    let ip_str = item.get("ip").and_then(Value::as_str)?;
                    let ip = ip_str.parse::<std::net::Ipv4Addr>().ok()?;
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some(crate::ui::LanAddr { name, ip })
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

    pub fn apply_flows(&self, value: &Value) {
        let Some(flows) = value.get("flows").and_then(Value::as_array) else {
            return;
        };
        let session_total = value
            .get("session_total")
            .or_else(|| value.get("total"))
            .and_then(Value::as_u64)
            .map(|count| count as usize);
        let rows = flows.iter().filter_map(parse_view).collect::<Vec<_>>();
        self.with_session(|session| {
            session.replace_cached_views(rows);
            if let Some(total) = session_total {
                session.set_cached_total(Some(total));
            }
        });
        self.bump();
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

    // TEMP(M1->M3/M4 bridge)
    pub fn set_script_hooks(&self, hooks: &[crate::hook_spec::ScriptHookConfig]) {
        *self
            .script_hooks
            .lock()
            .unwrap_or_else(|err| err.into_inner()) =
            crate::hook_spec::sanitize_script_hooks(hooks.to_vec());
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
    }

    pub fn script_hooks(&self) -> Vec<crate::hook_spec::ScriptHookConfig> {
        self.script_hooks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn clear_cached_detail_views(&self) -> bool {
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

    pub fn set_upstream(&self, text: &str) {
        *self
            .upstream_text
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = text.to_string();
        post_op(json!({"op": "set_upstream", "text": text}));
    }

    pub fn set_proxy_auth(&self, auth: &str) {
        let trimmed = auth.trim().to_string();
        *self
            .proxy_auth
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = trimmed.clone();
        post_op(json!({"op": "set_proxy_auth", "text": trimmed}));
    }

    pub fn proxy_auth_text(&self) -> String {
        self.proxy_auth
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Configures allow-hosts state locally when seeding from runtime or tests.
    pub fn configure_allow_hosts(&self, text: &str, strict: bool, locked: bool) {
        *self
            .allow_hosts
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = text.trim().to_string();
        self.allow_hosts_strict.store(strict, Ordering::Relaxed);
        self.allow_hosts_locked.store(locked, Ordering::Relaxed);
    }

    /// Updates allow-hosts on the server unless locked by CLI flags or environment variables.
    pub fn set_allow_hosts(&self, text: &str) -> std::result::Result<(), String> {
        if self.allow_hosts_locked.load(Ordering::Relaxed) {
            return Err("允许域名已由启动参数或环境变量锁定".to_string());
        }
        let trimmed = text.trim().to_string();
        *self
            .allow_hosts
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = trimmed.clone();
        post_op(json!({"op": "set_allow_hosts", "text": trimmed}));
        Ok(())
    }

    /// Returns the cached allow-hosts text.
    pub fn allow_hosts_text(&self) -> String {
        self.allow_hosts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Returns whether strict deny-by-default host mode is active.
    pub fn allow_hosts_strict(&self) -> bool {
        self.allow_hosts_strict.load(Ordering::Relaxed)
    }

    /// Returns whether allow-hosts editing is locked.
    pub fn allow_hosts_locked(&self) -> bool {
        self.allow_hosts_locked.load(Ordering::Relaxed)
    }

    /// Returns whether every proxied host is currently denied.
    pub fn allow_hosts_denies_all(&self) -> bool {
        crate::allow_hosts::AllowHostRules::parse(
            &self.allow_hosts_text(),
            self.allow_hosts_strict(),
        )
        .denies_all()
    }

    /// Returns the cached `allow_hosts` denial summary synced from the server.
    pub fn allow_denied_summary(&self) -> crate::allow_hosts::AllowDeniedSummary {
        self.allow_denied
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Resets the `allow_hosts` denial summary locally and on the server.
    pub fn reset_allow_denied(&self) {
        {
            let mut guard = self
                .allow_denied
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.total = 0;
            guard.hosts.clear();
        }
        self.bump();
        post_op(json!({"op": "reset_allow_denied"}));
    }

    pub fn set_relay_ingress(&self, accept: bool, token: &str) {
        self.set_relay_token(token);
        self.set_relay_accept(accept);
    }

    pub fn set_relay_token(&self, token: &str) {
        *self
            .relay_token
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = token.trim().to_string();
        post_op(json!({"op": "set_relay_token", "text": token.trim()}));
    }

    pub fn set_relay_accept(&self, accept: bool) {
        self.relay_accept.store(accept, Ordering::Relaxed);
        post_op(json!({"op": "set_relay_accept", "on": accept}));
    }

    pub fn relay_accepts(&self) -> bool {
        self.relay_accept.load(Ordering::Relaxed)
    }

    pub fn relay_token_ready(&self) -> bool {
        !self
            .relay_token
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .is_empty()
    }

    pub fn set_pinned(&self, id: u64, pinned: bool) -> bool {
        let ok = self.with_session(|session| session.set_pinned(id, pinned));
        if ok {
            self.bump();
            post_op(json!({"op": "set_pinned", "id": id, "on": pinned}));
        }
        ok
    }

    pub fn set_comment(&self, id: u64, comment: impl Into<String>) -> bool {
        let comment = comment.into();
        let ok = self.with_session(|session| session.set_comment(id, comment.clone()));
        if ok {
            self.bump();
            post_op(json!({"op": "set_comment", "id": id, "text": comment}));
        }
        ok
    }

    pub fn resolve_break(&self, decision: BreakDecision) -> bool {
        let mut queue = self
            .paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if queue.is_empty() {
            return false;
        }
        queue.remove(0);
        drop(queue);
        self.bump();
        let (body_utf8, body_b64) = encode_body_fields(decision.body.as_deref());
        post_op(json!({
            "op": "resolve_break",
            "drop": decision.drop,
            "status": decision.status,
            "headers": decision.headers,
            "body": body_utf8,
            "body_b64": body_b64,
        }));
        true
    }

    pub fn resolve_all_breaks(&self) -> usize {
        let count = self
            .paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .drain(..)
            .count();
        if count > 0 {
            self.bump();
            post_op(json!({"op": "resolve_all_breaks"}));
        }
        count
    }

    pub fn promote_break(&self, id: u64) -> bool {
        let mut queue = self
            .paused_queue
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let Some(index) = queue.iter().position(|(slot, _)| *slot == id) else {
            return false;
        };
        let item = queue.remove(index);
        queue.insert(0, item);
        drop(queue);
        self.bump();
        post_op(json!({"op": "promote_break", "id": id}));
        true
    }

    pub fn touch_break(&self) {
        post_op(json!({"op": "touch_break"}));
    }

    pub fn clear_session(&self) {
        self.with_session(|session| session.clear());
        if self.clear_cached_detail_views() {
            self.preview_rev.fetch_add(1, Ordering::AcqRel);
        }
        self.in_flight_details
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        self.bump();
        post_op(json!({"op": "clear"}));
    }

    pub fn clear_session_with_undo(&self) -> usize {
        let cleared = self.with_session(|session| session.clear_with_undo());
        if cleared > 0 {
            if self.clear_cached_detail_views() {
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
            }
            self.in_flight_details
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clear();
            self.bump();
            post_op(json!({"op": "clear_undoable"}));
        }
        cleared
    }

    pub fn undo_clear_session(&self) -> usize {
        let restored = self.with_session(|session| session.undo_clear());
        if restored > 0 {
            self.bump();
        }
        post_op(json!({"op": "undo_clear"}));
        restored
    }

    pub fn expire_clear_undo(&self) -> bool {
        let expired = self.with_session(|session| session.expire_clear_undo());
        if expired {
            post_op(json!({"op": "expire_clear_undo"}));
        }
        expired
    }

    pub fn import_har(&self, value: &Value) -> usize {
        let count = value
            .get("log")
            .and_then(|log| log.get("entries"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        post_op(json!({"op": "import_har", "value": value}));
        count
    }

    pub fn clear_unpinned(&self) -> usize {
        let (removed, keep) = self.with_session(|session| {
            let removed = session.clear_unpinned();
            let keep: Option<HashSet<u64>> =
                (removed > 0).then(|| session.iter().map(|f| f.id).collect());
            (removed, keep)
        });
        if let Some(keep) = keep {
            let inspect_changed = {
                let mut guard = self
                    .inspect_results
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                let before = guard.len();
                guard.retain(|id, _| keep.contains(id));
                guard.len() != before
            };
            if inspect_changed {
                self.preview_rev.fetch_add(1, Ordering::AcqRel);
            }
            self.bump();
            post_op(json!({"op": "clear_unpinned"}));
        }
        removed
    }

    pub fn add_marker(&self, label: impl Into<String>) -> u64 {
        let label = label.into();
        post_op(json!({"op": "add_marker", "text": label}));
        self.bump();
        0
    }

    pub fn remove_marker(&self, id: u64) -> bool {
        let removed = self.with_session(|session| session.remove_marker(id));
        if removed {
            self.bump();
        }
        post_op(json!({"op": "remove_marker", "id": id}));
        removed
    }

    pub fn rename_marker(&self, id: u64, label: impl Into<String>) -> bool {
        let label = label.into();
        let renamed = self.with_session(|session| session.rename_marker(id, label.clone()));
        if renamed {
            self.bump();
        }
        post_op(json!({"op": "rename_marker", "id": id, "text": label}));
        renamed
    }

    pub fn begin_share_with_redact(
        &self,
        ttl: Duration,
        filter: &str,
        redact: crate::redact::RedactOptions,
    ) -> (String, SystemTime) {
        let _ = (ttl, filter, redact);
        (String::new(), crate::clock::now())
    }

    pub fn end_share(&self) {
        *self.share_id.lock().unwrap_or_else(|err| err.into_inner()) = None;
        self.bump();
        post_op(json!({"op": "end_share"}));
    }

    pub fn replay_later<F>(self: &Arc<Self>, id: u64, edit: ReplayOverride, on_done: F)
    where
        F: FnOnce(anyhow::Result<u64>) + Send + 'static,
    {
        if let Err(err) = self.replay_guard(Some(id)) {
            on_done(Err(err));
            return;
        }
        let (body_utf8, body_b64) = encode_body_fields(edit.body.as_deref());
        let body = json!({
            "op": "replay",
            "id": id,
            "method": edit.method,
            "url": edit.url,
            "headers": edit.headers,
            "body": body_utf8,
            "body_b64": body_b64,
        });
        spawn_result(body, on_done);
    }

    pub fn replay_batch_later<F>(
        self: &Arc<Self>,
        id: u64,
        count: u32,
        concurrency: u32,
        interval_ms: u64,
        edit: ReplayOverride,
        on_done: F,
    ) where
        F: FnOnce(anyhow::Result<Vec<u64>>) + Send + 'static,
    {
        if let Err(err) = self.replay_guard(Some(id)) {
            on_done(Err(err));
            return;
        }
        let (body_utf8, body_b64) = encode_body_fields(edit.body.as_deref());
        let body = json!({
            "op": "replay_batch",
            "id": id,
            "count": count,
            "concurrency": concurrency,
            "interval_ms": interval_ms,
            "method": edit.method,
            "url": edit.url,
            "headers": edit.headers,
            "body": body_utf8,
            "body_b64": body_b64,
        });
        spawn_batch(body, on_done);
    }

    pub fn send_composed_later<F>(self: &Arc<Self>, edit: ReplayOverride, on_done: F)
    where
        F: FnOnce(anyhow::Result<u64>) + Send + 'static,
    {
        let (body_utf8, body_b64) = encode_body_fields(edit.body.as_deref());
        let body = json!({
            "op": "send_composed",
            "method": edit.method,
            "url": edit.url,
            "headers": edit.headers,
            "body": body_utf8,
            "body_b64": body_b64,
        });
        spawn_result(body, on_done);
    }

    fn replay_guard(&self, id: Option<u64>) -> anyhow::Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        let flow = self.with_session(|session| session.hydrated(id));
        let Some(flow) = flow else {
            return Err(anyhow!("没有这条记录"));
        };
        if flow.is_marker() {
            return Err(anyhow!("会话标记不能重放"));
        }
        if flow.protocol == Protocol::Tunnel || flow.method.eq_ignore_ascii_case("CONNECT") {
            return Err(anyhow!("隧道不能重放"));
        }
        if flow.relay_source.is_some() {
            return Err(anyhow!("中继流量只能查看"));
        }
        Ok(())
    }

    pub fn apply_saved_inline_mock(&self, next_rules: &str) {
        *self
            .rules_text
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = next_rules.to_string();
        self.rules_on.store(true, Ordering::Relaxed);
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        self.bump();
    }

    pub async fn save_inline_mock_remote(
        &self,
        payload: Value,
    ) -> anyhow::Result<(String, String)> {
        let bytes = serde_json::to_vec(&payload)?;
        let response = post_json(bytes).await?;
        let next_rules = response
            .get("rules")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing rules in save_inline_mock response"))?
            .to_string();
        let mock_path = response
            .get("mock_path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        self.apply_saved_inline_mock(&next_rules);
        Ok((next_rules, mock_path))
    }

    fn bump(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

fn encode_body_fields(bytes: Option<&[u8]>) -> (Option<String>, Option<String>) {
    let Some(bytes) = bytes else {
        return (None, None);
    };
    let utf8 = std::str::from_utf8(bytes).ok().map(str::to_string);
    let b64 = Some(crate::session::base64_encode(bytes));
    (utf8, b64)
}

pub fn sync_web_config_diff(before: &crate::config::Config, after: &crate::config::Config) {
    if before.saved_profiles != after.saved_profiles
        || before.profile_history != after.profile_history
        || before.active_profile != after.active_profile
    {
        post_op(json!({
            "op": "sync_profiles",
            "saved_profiles": after.saved_profiles,
            "profile_history": after.profile_history,
            "active_profile": after.active_profile,
        }));
    }
    if before.filter != after.filter {
        post_op(json!({
            "op": "set_filter",
            "text": after.filter,
        }));
    }
    if before.redact_export != after.redact_export
        || before.redact_strict != after.redact_strict
        || before.redact_fields != after.redact_fields
    {
        post_op(json!({
            "op": "set_redact",
            "on": after.redact_export,
            "strict": after.redact_strict,
            "fields": after.redact_fields,
        }));
    }
    if before.relay_url != after.relay_url {
        post_op(json!({
            "op": "set_relay_url",
            "text": after.relay_url,
        }));
    }
}

fn web_base_slot() -> &'static Mutex<String> {
    static BASE: Mutex<String> = Mutex::new(String::new());
    &BASE
}

static WEB_LAN_ADDRS: Mutex<Vec<crate::ui::LanAddr>> = Mutex::new(Vec::new());
static WEB_ROUTED_V4: Mutex<Option<std::net::Ipv4Addr>> = Mutex::new(None);
static WEB_LAN_REV: AtomicU64 = AtomicU64::new(0);

fn update_server_lan(addrs: Vec<crate::ui::LanAddr>, routed: Option<std::net::Ipv4Addr>) -> bool {
    let mut changed = false;
    {
        let mut guard = WEB_LAN_ADDRS.lock().unwrap_or_else(|err| err.into_inner());
        if *guard != addrs {
            *guard = addrs;
            changed = true;
        }
    }
    {
        let mut guard = WEB_ROUTED_V4.lock().unwrap_or_else(|err| err.into_inner());
        if *guard != routed {
            *guard = routed;
            changed = true;
        }
    }
    if changed {
        WEB_LAN_REV.fetch_add(1, Ordering::Relaxed);
    }
    changed
}

pub fn server_lan_addrs() -> Vec<crate::ui::LanAddr> {
    WEB_LAN_ADDRS
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
}

pub fn server_routed_v4() -> Option<std::net::Ipv4Addr> {
    *WEB_ROUTED_V4.lock().unwrap_or_else(|err| err.into_inner())
}

pub fn lan_revision() -> u64 {
    WEB_LAN_REV.load(Ordering::Relaxed)
}

pub fn parse_non_loopback_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(inner) = authority.strip_prefix('[') {
        let end = inner.find(']')?;
        let raw = &inner[..end];
        if raw.is_empty() {
            return None;
        }
        format!("[{raw}]")
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    let bare = host.trim_matches(['[', ']']);
    if bare.is_empty()
        || bare.eq_ignore_ascii_case("localhost")
        || bare == "127.0.0.1"
        || bare == "::1"
    {
        None
    } else {
        Some(host)
    }
}

pub fn web_base_host() -> Option<String> {
    let guard = web_base_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    parse_non_loopback_host(guard.as_str())
}

pub fn note_web_state_url(final_url: &str) {
    let clean = final_url.split(['?', '#']).next().unwrap_or("");
    if let Some(base) = clean.strip_suffix("api/state")
        && (base.starts_with("http://") || base.starts_with("https://"))
        && base.ends_with('/')
    {
        let mut guard = web_base_slot()
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if guard.as_str() != base {
            *guard = base.to_string();
            WEB_LAN_REV.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub async fn resolve_web_api_url(rel_path: &str) -> Option<String> {
    let rel = rel_path.trim_start_matches('/');
    {
        let guard = web_base_slot()
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if !guard.is_empty() {
            return Some(format!("{}{rel}", guard.as_str()));
        }
    }
    if let Some(page) = nsh_core::prelude::app_url().await {
        let clean = page.split(['?', '#']).next().unwrap_or("");
        if clean.starts_with("http://") || clean.starts_with("https://") {
            let base = match clean.rfind('/') {
                Some(idx) if idx > "https://".len() => &clean[..=idx],
                _ => return Some(format!("{clean}/{rel}")),
            };
            return Some(format!("{base}{rel}"));
        }
    }
    None
}

static LAST_SAVE_ERROR: Mutex<Option<String>> = Mutex::new(None);
static POLL_WAKE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn notify_poll_wake() {
    POLL_WAKE.store(true, std::sync::atomic::Ordering::Release);
}

pub fn take_poll_wake() -> bool {
    POLL_WAKE.swap(false, std::sync::atomic::Ordering::AcqRel)
}

static WEB_OP_ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn push_web_op_error(msg: impl Into<String>) {
    let text = msg.into();
    if text.trim().is_empty() {
        return;
    }
    let mut guard = WEB_OP_ERRORS.lock().unwrap_or_else(|err| err.into_inner());
    if guard.len() >= 8 {
        guard.remove(0);
    }
    guard.push(text);
}

pub fn drain_web_op_errors() -> Vec<String> {
    std::mem::take(&mut *WEB_OP_ERRORS.lock().unwrap_or_else(|err| err.into_inner()))
}

pub fn take_save_error() -> Option<String> {
    LAST_SAVE_ERROR
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
}

fn spawn_detached<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    nsh_core::prelude::Owner::detached().run(|| {
        nsh_core::prelude::spawn(future);
    });
}

fn post_op(value: Value) {
    let Ok(body) = serde_json::to_vec(&value) else {
        push_web_op_error("请求没有编码");
        return;
    };
    spawn_detached(async move {
        let request = nsh_core::prelude::HttpRequest::post("api/hub", body)
            .header("content-type", "application/json");
        match nsh_core::prelude::fetch(request).await {
            Ok(response) => {
                notify_poll_wake();
                let body_text = response.text();
                let parsed = serde_json::from_str::<Value>(&body_text).ok();
                if !response.ok() {
                    let fallback = match response.head.status {
                        401 => "未授权 (401)".to_string(),
                        403 => "禁止访问 (403)".to_string(),
                        code => format!("HTTP {code}"),
                    };
                    let err = parsed
                        .as_ref()
                        .and_then(|v| v.get("error").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or(fallback);
                    push_web_op_error(err);
                    return;
                }
                if let Some(err) = parsed
                    .as_ref()
                    .and_then(|v| v.get("save_error").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    *LAST_SAVE_ERROR
                        .lock()
                        .unwrap_or_else(|err| err.into_inner()) = Some(err.to_string());
                }
            }
            Err(_) => {
                push_web_op_error("没有连上");
            }
        }
    });
}

fn spawn_result<F>(body: Value, on_done: F)
where
    F: FnOnce(anyhow::Result<u64>) + Send + 'static,
{
    let Ok(bytes) = serde_json::to_vec(&body) else {
        on_done(Err(anyhow!("请求没有编码")));
        return;
    };
    spawn_detached(async move {
        on_done(post_id(bytes).await);
    });
}

fn spawn_batch<F>(body: Value, on_done: F)
where
    F: FnOnce(anyhow::Result<Vec<u64>>) + Send + 'static,
{
    let Ok(bytes) = serde_json::to_vec(&body) else {
        on_done(Err(anyhow!("请求没有编码")));
        return;
    };
    spawn_detached(async move {
        on_done(post_ids(bytes).await);
    });
}

async fn post_id(bytes: Vec<u8>) -> anyhow::Result<u64> {
    let value = post_json(bytes).await?;
    let id = value.get("id").and_then(Value::as_u64);
    id.ok_or_else(|| anyhow!(json_error(&value, "重放失败")))
}

async fn post_ids(bytes: Vec<u8>) -> anyhow::Result<Vec<u64>> {
    let value = post_json(bytes).await?;
    value
        .get("ids")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_u64).collect())
        .ok_or_else(|| anyhow!(json_error(&value, "重放失败")))
}

async fn post_json(bytes: Vec<u8>) -> anyhow::Result<Value> {
    let request = nsh_core::prelude::HttpRequest::post("api/hub", bytes)
        .header("content-type", "application/json");
    let response = nsh_core::prelude::fetch(request)
        .await
        .map_err(|err| anyhow!(err))?;
    notify_poll_wake();
    let value: Value = serde_json::from_str(&response.text()).unwrap_or(json!({}));
    if !response.ok() {
        return Err(anyhow!(json_error(&value, "请求失败")));
    }
    Ok(value)
}

fn json_error(value: &Value, fallback: &str) -> String {
    value
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

fn parse_paused(value: &Value) -> Option<(u64, BreakSide)> {
    let id = value.get("id").and_then(Value::as_u64)?;
    let side = match value.get("side").and_then(Value::as_str).unwrap_or("") {
        "response" => BreakSide::Response,
        _ => BreakSide::Request,
    };
    Some((id, side))
}

fn parse_conn_info(value: Option<&Value>) -> ConnInfo {
    let Some(obj) = value else {
        return ConnInfo::default();
    };
    ConnInfo {
        dns_ms: obj.get("dns_ms").and_then(Value::as_u64),
        tcp_ms: obj.get("tcp_ms").and_then(Value::as_u64),
        tls_ms: obj.get("tls_ms").and_then(Value::as_u64),
        reused: obj.get("reused").and_then(Value::as_bool).unwrap_or(false),
        server_addr: text_field(obj, "server_addr"),
        tls_version: text_field(obj, "tls_version"),
        client_cert: text_field(obj, "client_cert"),
        dialed_before_start: obj
            .get("dialed_before_start")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn parse_view(value: &Value) -> Option<CachedFlowView> {
    Some(CachedFlowView {
        id: value.get("id").and_then(Value::as_u64)?,
        rev: value.get("rev").and_then(Value::as_u64).unwrap_or(0),
        protocol: Protocol::from_label(value.get("protocol").and_then(Value::as_str).unwrap_or("")),
        method: text_field(value, "method"),
        host: text_field(value, "host"),
        path: text_field(value, "path"),
        url: text_field(value, "url"),
        client_ip: text_field(value, "client_ip"),
        conn_info: parse_conn_info(value.get("conn_info")),
        status: value
            .get("status")
            .and_then(Value::as_u64)
            .map(|code| code as u16),
        error: value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
        started: millis_time(value.get("started_ms").and_then(Value::as_u64).unwrap_or(0)),
        response_at: value
            .get("response_ms")
            .and_then(Value::as_u64)
            .map(millis_time),
        finished_at: value
            .get("finished_ms")
            .and_then(Value::as_u64)
            .map(millis_time),
        request_bytes: value
            .get("request_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        response_bytes: value
            .get("response_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        pinned: value
            .get("pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        rule_hit: text_field(value, "rule_hit"),
        rule_hits: parse_rule_hits(value.get("rule_hits")),
        comment: text_field(value, "comment"),
        relay_source: value
            .get("relay_source")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
    })
}

fn parse_rule_hits(value: Option<&Value>) -> Vec<crate::session::RuleHit> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.iter().take(crate::session::MAX_RULE_HITS) {
        let Some(verb) = item.get("verb").and_then(Value::as_str) else {
            continue;
        };
        if verb.is_empty() {
            continue;
        }
        let group_name = item
            .get("group")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let line_no = item.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
        out.push(crate::session::RuleHit {
            group_name,
            line_no,
            verb: verb.to_string(),
        });
    }
    out
}

fn body_field(value: &Value, text_key: &str, b64_key: &str) -> Vec<u8> {
    if let Some(b64) = value.get(b64_key).and_then(Value::as_str)
        && let Some(bytes) = crate::session::base64_decode(b64)
    {
        return bytes;
    }
    text_field(value, text_key).into_bytes()
}

fn parse_detail(value: &Value) -> Option<CachedFlowDetail> {
    Some(CachedFlowDetail {
        id: value.get("id").and_then(Value::as_u64)?,
        rev: value.get("rev").and_then(Value::as_u64).unwrap_or(0),
        request_headers: pairs(value.get("request_headers")),
        response_headers: pairs(value.get("response_headers")),
        request_body: body_field(value, "request_body", "request_body_b64"),
        response_body: body_field(value, "response_body", "response_body_b64"),
        request_truncated: value
            .get("request_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        response_truncated: value
            .get("response_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        request_encoding_error: value
            .get("request_encoding_error")
            .and_then(Value::as_str)
            .map(str::to_string),
        response_encoding_error: value
            .get("response_encoding_error")
            .and_then(Value::as_str)
            .map(str::to_string),
        request_expired: value
            .get("request_expired")
            .and_then(Value::as_u64)
            .map(|len| len as usize),
        response_expired: value
            .get("response_expired")
            .and_then(Value::as_u64)
            .map(|len| len as usize),
        messages: value
            .get("messages")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(parse_message).collect())
            .unwrap_or_default(),
        messages_truncated: value
            .get("messages_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_message(value: &Value) -> Option<Message> {
    let direction = match value.get("direction").and_then(Value::as_str).unwrap_or("") {
        "response" => Direction::Response,
        _ => Direction::Request,
    };
    Some(Message {
        direction,
        kind: text_field(value, "kind"),
        text: text_field(value, "text"),
    })
}

fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let pair = item.as_array()?;
                    Some((
                        pair.first()
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        pair.get(1)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn millis_time(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(millis)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WebLayoutEntry {
    pub id: String,
    pub label: String,
    pub file_name: String,
    pub source: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct WebLayoutsPayload {
    pub layouts: Vec<WebLayoutEntry>,
    pub default_template: String,
}

async fn post_layouts_json(payload: Value) -> anyhow::Result<Value> {
    let bytes = serde_json::to_vec(&payload)?;
    let request = nsh_core::prelude::HttpRequest::post("api/layouts", bytes)
        .header("content-type", "application/json");
    let response = nsh_core::prelude::fetch(request)
        .await
        .map_err(|err| anyhow!(err))?;
    let value: Value = serde_json::from_str(&response.text()).unwrap_or(json!({}));
    if !response.ok() {
        return Err(anyhow!(json_error(&value, "布局请求失败")));
    }
    Ok(value)
}

pub async fn fetch_web_layouts() -> anyhow::Result<WebLayoutsPayload> {
    let request = nsh_core::prelude::HttpRequest::get("api/layouts");
    let response = nsh_core::prelude::fetch(request)
        .await
        .map_err(|err| anyhow!(err))?;
    if !response.ok() {
        return Err(anyhow!("加载布局失败 (HTTP {})", response.head.status));
    }
    serde_json::from_str::<WebLayoutsPayload>(&response.text()).map_err(|err| anyhow!(err))
}

pub async fn eval_web_layout(
    source: &str,
    ctx: crate::layout_spec::LayoutContext,
) -> anyhow::Result<crate::layout_spec::LayoutSpec> {
    let target = match ctx.target {
        crate::layout_spec::LayoutTarget::Desktop => "desktop",
        crate::layout_spec::LayoutTarget::Web => "web",
    };
    let value = post_layouts_json(json!({
        "op": "eval",
        "source": source,
        "width": ctx.width,
        "height": ctx.height,
        "target": target,
    }))
    .await?;
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("布局脚本校验失败");
        return Err(anyhow!(err.to_string()));
    }
    let spec_val = value.get("spec").cloned().unwrap_or(Value::Null);
    let spec: crate::layout_spec::LayoutSpec =
        serde_json::from_value(spec_val).map_err(|err| anyhow!(err))?;
    spec.validate().map_err(|err| anyhow!(err))?;
    Ok(spec)
}

pub async fn save_web_layout(
    id: &str,
    source: &str,
    ctx: crate::layout_spec::LayoutContext,
) -> anyhow::Result<WebLayoutEntry> {
    let target = match ctx.target {
        crate::layout_spec::LayoutTarget::Desktop => "desktop",
        crate::layout_spec::LayoutTarget::Web => "web",
    };
    let value = post_layouts_json(json!({
        "op": "save",
        "id": id,
        "source": source,
        "width": ctx.width,
        "height": ctx.height,
        "target": target,
    }))
    .await?;
    let entry_val = value.get("layout").cloned().unwrap_or(Value::Null);
    serde_json::from_value(entry_val).map_err(|err| anyhow!(err))
}

pub async fn delete_web_layout(id: &str) -> anyhow::Result<()> {
    let _ = post_layouts_json(json!({
        "op": "delete",
        "id": id,
    }))
    .await?;
    Ok(())
}
