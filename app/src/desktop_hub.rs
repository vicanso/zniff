//! Desktop `Hub` extension hooks and state (`local_proc`, scripts/webhooks, live share, relay).

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use tokio::net::TcpStream;
use zniff_core::ca::Ca;
use zniff_core::config::ProxyTimeouts;
use zniff_core::proxy::{
    Hub, LocalRouteContext, LocalRouteDispatch, ProxyHooks, RequestHookInput, RequestHookOutcome,
    ResponseHookInput, ResponseHookMutation,
};
use zniff_core::session::{Direction, Flow, SpillRef};

use crate::desktop_routes::{handle_desktop_local_route, relay_drafts, shared_messages};
use crate::hook_bridge::HookSessionHost;
use crate::script_action::ScriptInspectInput;
use crate::script_inspect::{
    InspectFlowTarget, clear_inspect_cache_for_dir, inspect_flow_async, inspect_flow_lookup,
};
use crate::script_spec::{
    ScriptConfig, ScriptInspectLookup, ScriptInspectResult, sanitize_scripts,
};
use crate::script_store::{
    ResolvedScript, has_matching_interceptors, invalidate_script_registry_for_dir,
    matching_interceptors,
};
use crate::share::{LiveShare, RedactOptions};

struct InboundShare {
    document: Vec<u8>,
    bodies: HashMap<u64, Vec<u8>>,
    expires: SystemTime,
}

/// One snapshot the capture process pushes to a relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShareExport {
    pub rev: u64,
    pub document: String,
    pub bodies: Vec<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SharePoll {
    Ended,
    Unchanged,
    Ready(ShareExport),
}

#[cfg(test)]
pub(crate) fn spilled_flow_ids(document: &str) -> Vec<u64> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(document) else {
        return Vec::new();
    };
    let Some(flows) = value.get("flows").and_then(|item| item.as_array()) else {
        return Vec::new();
    };
    flows
        .iter()
        .filter_map(|flow| {
            let request = flow
                .get("request_body_spilled")
                .and_then(|item| item.as_bool())
                .unwrap_or(false);
            let response = flow
                .get("response_body_spilled")
                .and_then(|item| item.as_bool())
                .unwrap_or(false);
            if request || response {
                flow.get("id").and_then(|item| item.as_u64())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) struct DesktopProxyHooks {
    ca_dir: PathBuf,
    scripts: Mutex<Arc<[ScriptConfig]>>,
    share: Mutex<Option<LiveShare>>,
    relay_accept: AtomicBool,
    relay_token: Mutex<String>,
    relay_in: Mutex<HashMap<String, InboundShare>>,
    mobile_sync: Arc<crate::mobile_sync::MobileSyncManager>,
}

impl DesktopProxyHooks {
    fn new(ca_dir: PathBuf) -> Self {
        let mobile_sync = Arc::new(crate::mobile_sync::MobileSyncManager::new(ca_dir.clone()));
        Self {
            ca_dir,
            scripts: Mutex::new(Arc::from([])),
            share: Mutex::new(None),
            relay_accept: AtomicBool::new(false),
            relay_token: Mutex::new(String::new()),
            relay_in: Mutex::new(HashMap::new()),
            mobile_sync,
        }
    }

    pub(crate) fn mobile_sync(&self) -> Arc<crate::mobile_sync::MobileSyncManager> {
        Arc::clone(&self.mobile_sync)
    }

    pub(crate) fn scripts_snap(&self) -> Arc<[ScriptConfig]> {
        Arc::clone(&self.scripts.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn relay_accepts(&self) -> bool {
        self.relay_accept.load(Ordering::Relaxed)
    }

    pub(crate) fn relay_authorized(&self, authorization: Option<&str>) -> bool {
        let expected = self
            .relay_token
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        crate::relay::bearer_ok(&expected, authorization)
    }

    pub(crate) fn share_document_since(
        &self,
        hub: &Hub,
        id: &str,
        since: Option<u64>,
    ) -> Option<String> {
        let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
        let share = slot.as_ref()?;
        let now = SystemTime::now();
        if !crate::share::grant_ok(share, id, now) {
            if share.id == id {
                *slot = None;
            }
            return None;
        }
        let expires = share.expires;
        let filter = share.filter.clone();
        let redact = share.redact.clone();
        drop(slot);
        let (plan, rev) = hub.with_session(|session| (session.plan_filter(&filter), session.rev()));
        let matched = plan.finish();
        let omitted = matched.len().saturating_sub(crate::share::FLOW_CAP);
        let window_ids = &matched[omitted..];
        let flows = hub.with_session(|session| {
            window_ids
                .iter()
                .filter_map(|(id, _)| session.get(*id).cloned())
                .collect::<Vec<_>>()
        });
        Some(
            crate::share::document_window_with_redact(
                omitted, &flows, expires, &filter, rev, since, &redact,
            )
            .2,
        )
    }

    pub(crate) fn share_flow_body(&self, hub: &Hub, id: &str, flow_id: u64) -> Option<String> {
        let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
        let share = slot.as_ref()?;
        let now = SystemTime::now();
        if !crate::share::grant_ok(share, id, now) {
            if share.id == id {
                *slot = None;
            }
            return None;
        }
        let filter = share.filter.clone();
        let redact = share.redact.clone();
        drop(slot);
        let flow = hub.with_session(|session| session.hydrated_matching(flow_id, &filter))?;
        Some(crate::share::flow_body_document_with_redact(&flow, &redact))
    }

    pub(crate) fn put_inbound_flows(
        &self,
        hub: &Hub,
        id: &str,
        body: &[u8],
    ) -> std::result::Result<(), crate::relay::RelayStatus> {
        if body.len() > crate::relay::MAX_BODY {
            return Err(crate::relay::RelayStatus {
                status: 413,
                reason: "Content Too Large",
                message: "body is too large",
            });
        }
        let now = SystemTime::now();
        let parsed = crate::share::parse_inbound_share(body).ok_or(crate::relay::RelayStatus {
            status: 400,
            reason: "Bad Request",
            message: "flows.json must be a JSON object",
        })?;
        let expires =
            crate::relay::slot_deadline(parsed.expires, now).ok_or(crate::relay::RelayStatus {
                status: 400,
                reason: "Bad Request",
                message: "share is already expired",
            })?;
        let clamped_secs = expires
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let document = patch_inbound_share_document(body, clamped_secs);
        self.gc_inbound(hub, now);
        {
            let mut slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
            if !slots.contains_key(id) && slots.len() >= crate::relay::SLOT_CAP {
                return Err(crate::relay::RelayStatus {
                    status: 429,
                    reason: "Too Many Requests",
                    message: "too many shares",
                });
            }
            match slots.get_mut(id) {
                Some(slot) => {
                    slot.document = document;
                    slot.expires = expires;
                }
                None => {
                    slots.insert(
                        id.to_string(),
                        InboundShare {
                            document,
                            bodies: HashMap::new(),
                            expires,
                        },
                    );
                }
            }
        }
        let drafts = relay_drafts(&parsed);
        hub.with_session(|session| session.sync_relay_share(id, drafts));
        hub.touch();
        Ok(())
    }

    pub(crate) fn put_inbound_body(
        &self,
        hub: &Hub,
        id: &str,
        flow_id: u64,
        body: &[u8],
    ) -> std::result::Result<(), crate::relay::RelayStatus> {
        if body.is_empty() || body.len() > crate::relay::MAX_BODY {
            return Err(crate::relay::RelayStatus {
                status: 413,
                reason: "Content Too Large",
                message: "body is too large",
            });
        }
        let parsed = crate::share::parse_inbound_body(body).ok_or(crate::relay::RelayStatus {
            status: 400,
            reason: "Bad Request",
            message: "flow body must be JSON",
        })?;
        let now = SystemTime::now();
        self.gc_inbound(hub, now);
        {
            let mut slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
            let Some(slot) = slots.get_mut(id) else {
                return Err(crate::relay::RelayStatus {
                    status: 409,
                    reason: "Conflict",
                    message: "upload flows.json first",
                });
            };
            slot.bodies.insert(flow_id, body.to_vec());
        }
        let messages = shared_messages(&parsed.messages);
        hub.with_session(|session| {
            session.apply_relay_body(
                id,
                flow_id,
                parsed.request_body.into_bytes(),
                parsed.response_body.into_bytes(),
                messages,
            );
        });
        hub.touch();
        Ok(())
    }

    pub(crate) fn delete_inbound(&self, hub: &Hub, id: &str) {
        self.relay_in
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(id);
        hub.with_session(|session| {
            session.drop_relay_source(id);
        });
        hub.touch();
    }

    fn gc_inbound(&self, hub: &Hub, now: SystemTime) {
        let expired: Vec<String> = {
            let mut slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
            let expired: Vec<String> = slots
                .iter()
                .filter(|(_, slot)| now >= slot.expires)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &expired {
                slots.remove(id);
            }
            expired
        };
        if expired.is_empty() {
            return;
        }
        hub.with_session(|session| {
            for id in &expired {
                session.drop_relay_source(id);
            }
        });
        hub.touch();
    }

    pub(crate) fn inbound_document(&self, hub: &Hub, id: &str) -> Option<String> {
        let now = SystemTime::now();
        self.gc_inbound(hub, now);
        let slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
        let slot = slots.get(id)?;
        if now >= slot.expires {
            return None;
        }
        Some(String::from_utf8_lossy(&slot.document).into_owned())
    }

    pub(crate) fn inbound_body(&self, hub: &Hub, id: &str, flow_id: u64) -> Option<Vec<u8>> {
        let now = SystemTime::now();
        self.gc_inbound(hub, now);
        let slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
        let slot = slots.get(id)?;
        if now >= slot.expires {
            return None;
        }
        slot.bodies.get(&flow_id).cloned()
    }
}

fn patch_inbound_share_document(body: &[u8], clamped_secs: u64) -> Vec<u8> {
    let Some(brace_pos) = body.iter().position(|&b| b == b'{') else {
        return body.to_vec();
    };
    let (mut patches, saw_incremental) =
        collect_inbound_share_patches(body, brace_pos + 1, clamped_secs);
    if !saw_incremental {
        let next = body[brace_pos + 1..]
            .iter()
            .find(|b| !b.is_ascii_whitespace())
            .copied();
        let insert = if next == Some(b'}') {
            "\"incremental\":false".to_string()
        } else {
            "\"incremental\":false,".to_string()
        };
        patches.push((brace_pos + 1, brace_pos + 1, insert));
    }
    if patches.is_empty() {
        return body.to_vec();
    }
    patches.sort_by_key(|(start, _, _)| *start);
    let mut out = Vec::with_capacity(body.len() + 32);
    let mut cursor = 0_usize;
    for (start, end, repl) in patches {
        out.extend_from_slice(&body[cursor..start]);
        out.extend_from_slice(repl.as_bytes());
        cursor = end;
    }
    out.extend_from_slice(&body[cursor..]);
    out
}

fn collect_inbound_share_patches(
    body: &[u8],
    mut i: usize,
    clamped_secs: u64,
) -> (Vec<(usize, usize, String)>, bool) {
    let mut patches = Vec::new();
    let mut saw_incremental = false;
    let mut expect_key = true;
    while i < body.len() {
        let b = body[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'}' {
            break;
        }
        if b == b',' {
            expect_key = true;
            i += 1;
            continue;
        }
        if expect_key && b == b'"' {
            expect_key = false;
            let kstart = i + 1;
            let kend = scan_json_string_end(body, i);
            let key = &body[kstart..kend.saturating_sub(1)];
            i = kend;
            while i < body.len() && body[i].is_ascii_whitespace() {
                i += 1;
            }
            if body.get(i) != Some(&b':') {
                continue;
            }
            i += 1;
            while i < body.len() && body[i].is_ascii_whitespace() {
                i += 1;
            }
            let vstart = i;
            let vend = scan_json_value_end(body, i);
            if key == b"incremental" {
                saw_incremental = true;
                if body[vstart..vend].trim_ascii() != b"false" {
                    patches.push((vstart, vend, "false".to_string()));
                }
            } else if key == b"expires" {
                let raw_val = std::str::from_utf8(body[vstart..vend].trim_ascii()).ok();
                if raw_val.and_then(|s| s.parse::<u64>().ok()) != Some(clamped_secs) {
                    patches.push((vstart, vend, clamped_secs.to_string()));
                }
            }
            i = vend;
            continue;
        }
        i = scan_json_value_end(body, i);
    }
    (patches, saw_incremental)
}

fn scan_json_string_end(bytes: &[u8], open_quote: usize) -> usize {
    let mut i = open_quote + 1;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_json_value_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b',' if depth == 0 => return i,
            b if depth == 0 && b.is_ascii_whitespace() => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

impl ProxyHooks for DesktopProxyHooks {
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }

    fn resolve_local_process(&self, port: u16) -> Option<String> {
        crate::local_proc::resolve_local_process_name(port)
    }

    fn has_request_interceptors(&self, host: &str, path: &str) -> bool {
        let scripts = self.scripts_snap();
        has_matching_interceptors(&self.ca_dir, &scripts, host, path, false)
    }

    fn has_response_interceptors(&self, host: &str, path: &str) -> bool {
        let scripts = self.scripts_snap();
        has_matching_interceptors(&self.ca_dir, &scripts, host, path, true)
    }

    fn run_request_hooks<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        input: RequestHookInput<'a>,
    ) -> Pin<Box<dyn Future<Output = Option<RequestHookOutcome>> + Send + 'a>> {
        Box::pin(async move {
            crate::webhook::run_request_hooks(
                hub,
                input.flow_id,
                input.specs,
                input.method,
                input.scheme,
                input.host,
                input.authority,
                input.path,
                input.headers,
                input.body,
            )
            .await
        })
    }

    fn run_response_hooks<'a>(
        &'a self,
        hub: &'a Hub,
        input: ResponseHookInput<'a>,
    ) -> Pin<Box<dyn Future<Output = Option<ResponseHookMutation>> + Send + 'a>> {
        Box::pin(async move {
            crate::webhook::run_response_hooks(
                hub,
                input.flow_id,
                input.specs,
                input.method,
                input.url,
                input.status,
                input.headers,
                input.body,
            )
            .await
        })
    }

    fn handle_local_route<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        socket: TcpStream,
        rest: Vec<u8>,
        ctx: LocalRouteContext<'a>,
    ) -> Pin<Box<dyn Future<Output = LocalRouteDispatch> + Send + 'a>> {
        Box::pin(handle_desktop_local_route(self, hub, socket, rest, ctx))
    }

    fn on_timeouts_changed(&self, timeouts: ProxyTimeouts) {
        crate::relay::set_io_timeout(timeouts.relay_secs);
    }

    fn on_session_cleared(&self, ca_dir: &Path) {
        clear_inspect_cache_for_dir(ca_dir);
    }
}

/// Attaches [`DesktopProxyHooks`] to an existing [`Hub`] and returns it.
pub(crate) fn with_desktop_hooks(hub: Hub) -> Hub {
    let hooks = Arc::new(DesktopProxyHooks::new(hub.ca.dir().to_path_buf()));
    hub.set_hooks(hooks);
    hub
}

/// Builds a desktop [`Hub`] wired with `local_proc`, scripts/webhooks, share, relay, and `/mcp`.
pub(crate) fn new_hub(ca: Arc<Ca>) -> Result<Hub> {
    Hub::new(ca).map(with_desktop_hooks)
}

fn with_hooks<R>(hub: &Hub, f: impl FnOnce(&DesktopProxyHooks) -> R) -> R {
    if let Some(existing) = hub.hooks()
        && let Some(desktop) = existing.as_any().downcast_ref::<DesktopProxyHooks>()
    {
        return f(desktop);
    }
    let created = Arc::new(DesktopProxyHooks::new(hub.ca.dir().to_path_buf()));
    hub.set_hooks(created);
    let existing = hub.hooks().expect("desktop hooks installed");
    let desktop = existing
        .as_any()
        .downcast_ref::<DesktopProxyHooks>()
        .expect("desktop hooks type");
    f(desktop)
}

pub(crate) trait HubDesktopExt {
    fn set_scripts(&self, scripts: &[ScriptConfig]);
    fn scripts(&self) -> Vec<ScriptConfig>;
    fn matching_interceptors(
        &self,
        host: &str,
        path: &str,
        is_response: bool,
    ) -> Vec<ResolvedScript>;
    fn hook_session_host(&self) -> HookSessionHost;
    fn inspect_flow_scripts(&self, flow: &Flow) -> Option<ScriptInspectLookup>;
    fn inspect_flow_for_web(
        &self,
        flow: &Flow,
    ) -> impl Future<Output = Option<ScriptInspectResult>> + Send;
    fn set_relay_ingress(&self, accept: bool, token: &str);
    fn set_relay_token(&self, token: &str);
    fn set_relay_accept(&self, accept: bool);
    fn relay_accepts(&self) -> bool;
    fn relay_token_ready(&self) -> bool;
    #[cfg(test)]
    fn begin_share(&self, ttl: Duration, filter: &str) -> (String, SystemTime);
    fn begin_share_with_redact(
        &self,
        ttl: Duration,
        filter: &str,
        redact: RedactOptions,
    ) -> (String, SystemTime);
    fn end_share(&self);
    fn share_id(&self) -> Option<String>;
    #[cfg(test)]
    fn share_document(&self, id: &str) -> Option<String>;
    #[cfg(test)]
    fn share_document_since(&self, id: &str, since: Option<u64>) -> Option<String>;
    #[cfg(test)]
    fn share_flow_body(&self, id: &str, flow_id: u64) -> Option<String>;
    fn share_export_if_changed(
        &self,
        id: &str,
        synced_rev: Option<u64>,
        pushed_bodies: &HashSet<u64>,
    ) -> SharePoll;
    #[allow(dead_code)]
    fn share_export(&self, id: &str) -> Option<ShareExport>;
    fn mobile_sync(&self) -> Arc<crate::mobile_sync::MobileSyncManager>;
    fn set_mobile_presets(&self, presets: &[crate::config::SavedProfile]);
    #[allow(dead_code)]
    fn request_mobile_body(&self, local_id: u64) -> Option<(String, u64)>;
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    fn ensure_mobile_mdns(&self, listen: &str, ips: &[std::net::Ipv4Addr]);
    fn stop_mobile_mdns(&self);
}

fn flow_inspect_wire_hash(flow: &Flow) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    flow.id.hash(&mut hasher);
    flow.protocol.label().hash(&mut hasher);
    flow.method.hash(&mut hasher);
    flow.url.hash(&mut hasher);
    flow.host.hash(&mut hasher);
    flow.path.hash(&mut hasher);
    flow.status.hash(&mut hasher);
    flow.error.hash(&mut hasher);
    flow.finished_at.is_some().hash(&mut hasher);
    flow.request_headers.hash(&mut hasher);
    flow.request_bytes.hash(&mut hasher);
    flow.request_body.hash(&mut hasher);
    flow.request_spill
        .map(|s| (s.segment_id, s.offset, s.len))
        .hash(&mut hasher);
    flow.response_headers.hash(&mut hasher);
    flow.response_bytes.hash(&mut hasher);
    flow.response_body.hash(&mut hasher);
    flow.response_spill
        .map(|s| (s.segment_id, s.offset, s.len))
        .hash(&mut hasher);
    hasher.finish()
}

fn hydrate_inspect_input(hub: &Hub, flow: &Flow) -> ScriptInspectInput {
    let read_side = |inline: &[u8], spill: Option<SpillRef>, dir: Direction| {
        if !inline.is_empty() || spill.is_none() {
            return inline.to_vec();
        }
        let plan = hub.with_session(|s| s.plan_body_read(flow.id, dir));
        plan.map_or_else(Vec::new, |p| p.finish())
    };
    let req_body = read_side(&flow.request_body, flow.request_spill, Direction::Request);
    let res_body = read_side(
        &flow.response_body,
        flow.response_spill,
        Direction::Response,
    );
    ScriptInspectInput {
        flow_id: flow.id,
        protocol: flow.protocol.label().to_string(),
        method: flow.method.clone(),
        host: flow.host.clone(),
        path: flow.path.clone(),
        url: flow.url.clone(),
        status: flow.status,
        error: flow.error.clone(),
        elapsed_ms: flow.elapsed_ms(),
        req_headers: flow.request_headers.clone(),
        req_body,
        res_headers: flow.response_headers.clone(),
        res_body,
    }
}

impl HubDesktopExt for Hub {
    fn set_scripts(&self, scripts: &[ScriptConfig]) {
        let sanitized: Arc<[ScriptConfig]> = Arc::from(sanitize_scripts(scripts.to_vec()));
        with_hooks(self, |desktop| {
            *desktop.scripts.lock().unwrap_or_else(|e| e.into_inner()) = sanitized;
        });
        invalidate_script_registry_for_dir(self.ca.dir());
        clear_inspect_cache_for_dir(self.ca.dir());
        self.bump_script_revisions();
    }

    fn scripts(&self) -> Vec<ScriptConfig> {
        with_hooks(self, |desktop| desktop.scripts_snap().to_vec())
    }

    fn matching_interceptors(
        &self,
        host: &str,
        path: &str,
        is_response: bool,
    ) -> Vec<ResolvedScript> {
        let scripts = with_hooks(self, |desktop| desktop.scripts_snap());
        matching_interceptors(self.ca.dir(), &scripts, host, path, is_response)
    }

    fn hook_session_host(&self) -> HookSessionHost {
        HookSessionHost::new(
            Arc::clone(self.session_arc()),
            Arc::clone(self.generation_arc()),
            self.state_tx().clone(),
        )
    }

    fn inspect_flow_scripts(&self, flow: &Flow) -> Option<ScriptInspectLookup> {
        let scripts = with_hooks(self, |desktop| desktop.scripts_snap());
        let target = InspectFlowTarget {
            flow_id: flow.id,
            host: &flow.host,
            path: &flow.path,
        };
        let gen_arc = Arc::clone(self.generation_arc());
        let preview_rev_arc = Arc::clone(self.preview_rev_arc());
        let tx = self.state_tx().clone();
        inspect_flow_lookup(
            self.ca.dir(),
            &scripts,
            self.hook_session_host(),
            target,
            || flow_inspect_wire_hash(flow),
            || hydrate_inspect_input(self, flow),
            move || {
                preview_rev_arc.fetch_add(1, Ordering::AcqRel);
                gen_arc.fetch_add(1, Ordering::Relaxed);
                tx.send_modify(|v| *v = v.wrapping_add(1));
            },
        )
    }

    async fn inspect_flow_for_web(&self, flow: &Flow) -> Option<ScriptInspectResult> {
        let scripts = with_hooks(self, |desktop| desktop.scripts_snap());
        let target = InspectFlowTarget {
            flow_id: flow.id,
            host: &flow.host,
            path: &flow.path,
        };
        inspect_flow_async(
            self.ca.dir(),
            &scripts,
            self.hook_session_host(),
            target,
            || flow_inspect_wire_hash(flow),
            || hydrate_inspect_input(self, flow),
        )
        .await
    }

    fn set_relay_ingress(&self, accept: bool, token: &str) {
        self.set_relay_token(token);
        self.set_relay_accept(accept);
    }

    fn set_relay_token(&self, token: &str) {
        with_hooks(self, |desktop| {
            *desktop
                .relay_token
                .lock()
                .unwrap_or_else(|err| err.into_inner()) = crate::relay::usable_token(token);
        });
    }

    fn set_relay_accept(&self, accept: bool) {
        with_hooks(self, |desktop| {
            desktop.relay_accept.store(accept, Ordering::Relaxed);
        });
    }

    fn relay_accepts(&self) -> bool {
        with_hooks(self, |desktop| desktop.relay_accepts())
    }

    fn relay_token_ready(&self) -> bool {
        with_hooks(self, |desktop| {
            !desktop
                .relay_token
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .is_empty()
        })
    }

    #[cfg(test)]
    fn begin_share(&self, ttl: Duration, filter: &str) -> (String, SystemTime) {
        self.begin_share_with_redact(ttl, filter, RedactOptions::default())
    }

    fn begin_share_with_redact(
        &self,
        ttl: Duration,
        filter: &str,
        redact: RedactOptions,
    ) -> (String, SystemTime) {
        let id = crate::share::new_id();
        let expires = SystemTime::now() + ttl;
        with_hooks(self, |desktop| {
            *desktop.share.lock().unwrap_or_else(|err| err.into_inner()) = Some(LiveShare {
                id: id.clone(),
                expires,
                filter: filter.to_string(),
                redact,
            });
        });
        (id, expires)
    }

    fn end_share(&self) {
        with_hooks(self, |desktop| {
            *desktop.share.lock().unwrap_or_else(|err| err.into_inner()) = None;
        });
    }

    fn share_id(&self) -> Option<String> {
        with_hooks(self, |desktop| {
            let mut slot = desktop.share.lock().unwrap_or_else(|err| err.into_inner());
            let share = slot.as_ref()?;
            if SystemTime::now() < share.expires {
                return Some(share.id.clone());
            }
            *slot = None;
            None
        })
    }

    #[cfg(test)]
    fn share_document(&self, id: &str) -> Option<String> {
        with_hooks(self, |desktop| desktop.share_document_since(self, id, None))
    }

    #[cfg(test)]
    fn share_document_since(&self, id: &str, since: Option<u64>) -> Option<String> {
        with_hooks(self, |desktop| {
            desktop.share_document_since(self, id, since)
        })
    }

    #[cfg(test)]
    fn share_flow_body(&self, id: &str, flow_id: u64) -> Option<String> {
        with_hooks(self, |desktop| desktop.share_flow_body(self, id, flow_id))
    }

    fn share_export_if_changed(
        &self,
        id: &str,
        synced_rev: Option<u64>,
        pushed_bodies: &HashSet<u64>,
    ) -> SharePoll {
        with_hooks(self, |desktop| {
            let (expires, filter, redact) = {
                let mut slot = desktop.share.lock().unwrap_or_else(|err| err.into_inner());
                let Some(share) = slot.as_ref() else {
                    return SharePoll::Ended;
                };
                let now = SystemTime::now();
                if !crate::share::grant_ok(share, id, now) {
                    if share.id == id {
                        *slot = None;
                    }
                    return SharePoll::Ended;
                }
                (share.expires, share.filter.clone(), share.redact.clone())
            };
            let current_rev = self.with_session(|session| session.rev());
            if synced_rev == Some(current_rev) {
                return SharePoll::Unchanged;
            }
            let (plan, session_rev) =
                self.with_session(|session| (session.plan_filter(&filter), session.rev()));
            let matched = plan.finish();
            let omitted = matched.len().saturating_sub(crate::share::FLOW_CAP);
            let window_ids = &matched[omitted..];
            let flows = self.with_session(|session| {
                window_ids
                    .iter()
                    .filter_map(|(id, _)| session.get(*id).cloned())
                    .collect::<Vec<_>>()
            });
            let (rev, spilled_ids, document) = crate::share::document_window_with_redact(
                omitted,
                &flows,
                expires,
                &filter,
                session_rev,
                None,
                &redact,
            );
            let mut bodies = Vec::new();
            for flow_id in spilled_ids {
                if pushed_bodies.contains(&flow_id) {
                    continue;
                }
                if let Some(body) = desktop.share_flow_body(self, id, flow_id) {
                    bodies.push((flow_id, body));
                }
            }
            SharePoll::Ready(ShareExport {
                rev,
                document,
                bodies,
            })
        })
    }

    fn share_export(&self, id: &str) -> Option<ShareExport> {
        match self.share_export_if_changed(id, None, &HashSet::new()) {
            SharePoll::Ready(export) => Some(export),
            SharePoll::Ended | SharePoll::Unchanged => None,
        }
    }

    fn mobile_sync(&self) -> Arc<crate::mobile_sync::MobileSyncManager> {
        with_hooks(self, |desktop| desktop.mobile_sync())
    }

    fn set_mobile_presets(&self, presets: &[crate::config::SavedProfile]) {
        with_hooks(self, |desktop| desktop.mobile_sync.set_presets(presets));
    }

    fn request_mobile_body(&self, local_id: u64) -> Option<(String, u64)> {
        with_hooks(self, |desktop| {
            desktop.mobile_sync.request_body_for_local_flow(local_id)
        })
    }

    fn ensure_mobile_mdns(&self, listen: &str, ips: &[std::net::Ipv4Addr]) {
        with_hooks(self, |desktop| {
            desktop.mobile_sync.ensure_mdns_for_listen(listen, ips);
        });
    }

    fn stop_mobile_mdns(&self) {
        with_hooks(self, |desktop| desktop.mobile_sync.stop_mdns());
    }
}
