#[allow(unused_imports)]
use super::*;

pub(super) struct PooledH2 {
    pub(super) sender: H2Sender,
    pub(super) used: Instant,
    pub(super) generation: u64,
    pub(super) conn_info: crate::session::ConnInfo,
    pub(super) first_used: Arc<AtomicBool>,
}

pub(super) type PlainPoolMap = HashMap<(String, u16), Vec<(u64, TcpStream)>>;

pub(super) struct HubConfigSnap {
    pub(super) bypass: Arc<BypassRules>,
    pub(super) bypass_text: Arc<str>,
    pub(super) rules: Arc<[Rule]>,
    pub(super) attributed_rules: Arc<[rules::AttributedRule]>,
    pub(super) rules_text: Arc<str>,
    pub(super) rule_groups: Arc<[crate::config::RuleGroup]>,
    pub(super) scripts: Arc<[crate::script_spec::ScriptConfig]>,
    pub(super) upstream: Option<Upstream>,
    pub(super) upstream_text: Arc<str>,
    pub(super) reverse_routes: Arc<[crate::reverse_proxy::ReverseRoute]>,
    pub(super) reverse_routes_text: Arc<str>,
    pub(super) proxy_auth: Arc<str>,
    pub(super) proxy_auth_expected: Option<Arc<str>>,
    pub(super) allow_hosts: Arc<AllowHostRules>,
    pub(super) allow_hosts_text: Arc<str>,
    pub(super) has_origin_dial_rules: bool,
    pub(super) timeouts: crate::config::ProxyTimeouts,
}

impl Clone for HubConfigSnap {
    fn clone(&self) -> Self {
        Self {
            bypass: Arc::clone(&self.bypass),
            bypass_text: Arc::clone(&self.bypass_text),
            rules: Arc::clone(&self.rules),
            attributed_rules: Arc::clone(&self.attributed_rules),
            rules_text: Arc::clone(&self.rules_text),
            rule_groups: Arc::clone(&self.rule_groups),
            scripts: Arc::clone(&self.scripts),
            upstream: self.upstream.clone(),
            upstream_text: Arc::clone(&self.upstream_text),
            reverse_routes: Arc::clone(&self.reverse_routes),
            reverse_routes_text: Arc::clone(&self.reverse_routes_text),
            proxy_auth: Arc::clone(&self.proxy_auth),
            proxy_auth_expected: self.proxy_auth_expected.clone(),
            allow_hosts: Arc::clone(&self.allow_hosts),
            allow_hosts_text: Arc::clone(&self.allow_hosts_text),
            has_origin_dial_rules: self.has_origin_dial_rules,
            timeouts: self.timeouts,
        }
    }
}

impl Default for HubConfigSnap {
    fn default() -> Self {
        Self {
            bypass: Arc::new(BypassRules::default()),
            bypass_text: Arc::from(""),
            rules: Arc::from([]),
            attributed_rules: Arc::from([]),
            rules_text: Arc::from(""),
            rule_groups: Arc::from([]),
            scripts: Arc::from([]),
            upstream: None,
            upstream_text: Arc::from(""),
            reverse_routes: Arc::from([]),
            reverse_routes_text: Arc::from(""),
            proxy_auth: Arc::from(""),
            proxy_auth_expected: None,
            allow_hosts: Arc::new(AllowHostRules::default()),
            allow_hosts_text: Arc::from(""),
            has_origin_dial_rules: false,
            timeouts: crate::config::ProxyTimeouts::default(),
        }
    }
}

pub struct Hub {
    pub(super) session: Arc<Mutex<Session>>,
    pub(super) generation: Arc<AtomicU64>,
    pub(super) preview_rev: Arc<AtomicU64>,
    pub(super) state_tx: watch::Sender<u64>,
    /// Milliseconds since [`body_clock`] of the last streaming UI bump.
    pub(super) body_touch_ms: AtomicU64,
    pub ca: Arc<Ca>,
    pub(super) roots: RootCertStore,
    pub(super) default_client_config: ClientConfig,
    pub(super) legacy_client_config: ClientConfig,
    pub(super) legacy_tls_hosts: Mutex<std::collections::VecDeque<(String, u16)>>,
    pub(super) cfg_snap: arc_swap::ArcSwap<HubConfigSnap>,
    pub(super) cfg_write: Mutex<HubConfigSnap>,
    pub(super) rules_rev: AtomicU64,
    /// Session-only. Off skips every rule without rewriting the text.
    pub(super) apply_rules: AtomicBool,
    /// Session-only. Off drops `break` and `break-res` and keeps the other rules.
    pub(super) apply_breaks: AtomicBool,
    /// Off by default. On records an origin TLS probe that fell back to a tunnel.
    pub(super) show_tunnel_failures: AtomicBool,
    pub(super) allow_hosts_strict: AtomicBool,
    pub(super) allow_hosts_locked: AtomicBool,
    pub(super) allow_denied: Mutex<crate::allow_hosts::DeniedHostStats>,
    /// Idle plaintext origin sockets, used only on the proxy runtime.
    pub(super) pool: tokio::sync::Mutex<PlainPoolMap>,
    /// Origin HTTP/2 senders. Each browser connection keeps its own lane.
    pub(super) h2_pool: Mutex<HashMap<(String, u16), PooledH2>>,
    pub(super) h2_generation: AtomicU64,
    pub(super) origin_epoch: AtomicU64,
    /// Test-only. The next send on a live browser connection dials again.
    #[cfg(test)]
    pub(super) refresh_h2: AtomicBool,
    pub(super) break_queue: Mutex<std::collections::VecDeque<BreakSlot>>,
    /// One live HTML share. A new call replaces the id.
    pub(super) share: Mutex<Option<crate::share::LiveShare>>,
    /// Off until the user turns on 「接收中继」. Uploads stay a 404 until then.
    pub(super) relay_accept: AtomicBool,
    pub(super) relay_token: Mutex<String>,
    /// Documents pushed by other zniff processes, keyed by share id.
    pub(super) relay_in: Mutex<HashMap<String, InboundShare>>,
}

pub(super) struct InboundShare {
    pub(super) document: Vec<u8>,
    pub(super) bodies: HashMap<u64, Vec<u8>>,
    pub(super) expires: std::time::SystemTime,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamKind {
    Http,
    Socks5 { remote_dns: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub kind: UpstreamKind,
    pub host: String,
    pub port: u16,
    pub auth_header: Option<String>,
    pub socks5_auth: Option<(String, String)>,
}

impl Upstream {
    pub fn is_http_proxy(&self) -> bool {
        matches!(self.kind, UpstreamKind::Http)
    }
}

pub(super) struct BreakSlot {
    pub(super) id: u64,
    pub(super) side: BreakSide,
    pub(super) touched: Instant,
    pub(super) reply: Option<tokio::sync::oneshot::Sender<BreakDecision>>,
}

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
    /// Replaces the response status. Ignored for a request break.
    pub status: Option<u16>,
}

/// Optional edits for one replay. Empty method or URL keeps the stored request.
#[derive(Debug, Default, Clone)]
pub struct ReplayOverride {
    pub method: Option<String>,
    pub url: Option<String>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

impl Hub {
    pub fn new(ca: Arc<Ca>) -> Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let default_client_config = legacy_tls::build_client_config(&roots, false);
        let legacy_client_config = legacy_tls::build_client_config(&roots, true);
        let (state_tx, _) = watch::channel(0_u64);
        let cfg_init = HubConfigSnap::default();
        Ok(Self {
            session: Arc::new(Mutex::new(Session::default())),
            generation: Arc::new(AtomicU64::new(1)),
            preview_rev: Arc::new(AtomicU64::new(0)),
            state_tx,
            body_touch_ms: AtomicU64::new(0),
            ca,
            roots,
            default_client_config,
            legacy_client_config,
            legacy_tls_hosts: Mutex::new(std::collections::VecDeque::new()),
            cfg_snap: arc_swap::ArcSwap::from_pointee(cfg_init.clone()),
            cfg_write: Mutex::new(cfg_init),
            rules_rev: AtomicU64::new(0),
            apply_rules: AtomicBool::new(true),
            apply_breaks: AtomicBool::new(true),
            show_tunnel_failures: AtomicBool::new(false),
            allow_hosts_strict: AtomicBool::new(false),
            allow_hosts_locked: AtomicBool::new(false),
            allow_denied: Mutex::new(crate::allow_hosts::DeniedHostStats::default()),
            pool: tokio::sync::Mutex::new(HashMap::new()),
            h2_pool: Mutex::new(HashMap::new()),
            h2_generation: AtomicU64::new(1),
            origin_epoch: AtomicU64::new(1),
            #[cfg(test)]
            refresh_h2: AtomicBool::new(false),
            break_queue: Mutex::new(std::collections::VecDeque::new()),
            share: Mutex::new(None),
            relay_accept: AtomicBool::new(false),
            relay_token: Mutex::new(String::new()),
            relay_in: Mutex::new(HashMap::new()),
        })
    }

    pub fn set_relay_ingress(&self, accept: bool, token: &str) {
        self.set_relay_token(token);
        self.relay_accept.store(accept, Ordering::Relaxed);
    }

    pub fn set_relay_token(&self, token: &str) {
        *self
            .relay_token
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = crate::relay::usable_token(token);
    }

    pub fn set_relay_accept(&self, accept: bool) {
        self.relay_accept.store(accept, Ordering::Relaxed);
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

    pub(super) fn relay_authorized(&self, authorization: Option<&str>) -> bool {
        let expected = self
            .relay_token
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        crate::relay::bearer_ok(&expected, authorization)
    }

    /// Replaces any previous link. The id is unguessable and dies at `ttl`.
    #[cfg(test)]
    pub fn begin_share(
        &self,
        ttl: std::time::Duration,
        filter: &str,
    ) -> (String, std::time::SystemTime) {
        self.begin_share_with_redact(ttl, filter, crate::share::RedactOptions::default())
    }

    pub fn begin_share_with_redact(
        &self,
        ttl: std::time::Duration,
        filter: &str,
        redact: crate::share::RedactOptions,
    ) -> (String, std::time::SystemTime) {
        let id = crate::share::new_id();
        let expires = std::time::SystemTime::now() + ttl;
        *self.share.lock().unwrap_or_else(|err| err.into_inner()) = Some(crate::share::LiveShare {
            id: id.clone(),
            expires,
            filter: filter.to_string(),
            redact,
        });
        (id, expires)
    }

    pub fn end_share(&self) {
        *self.share.lock().unwrap_or_else(|err| err.into_inner()) = None;
    }

    /// The current id while it is still before its deadline.
    pub fn share_id(&self) -> Option<String> {
        let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
        let share = slot.as_ref()?;
        if std::time::SystemTime::now() < share.expires {
            return Some(share.id.clone());
        }
        *slot = None;
        None
    }

    #[cfg(test)]
    pub(super) fn share_document(&self, id: &str) -> Option<String> {
        self.share_document_since(id, None)
    }

    pub(super) fn share_document_since(&self, id: &str, since: Option<u64>) -> Option<String> {
        let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
        let share = slot.as_ref()?;
        let now = std::time::SystemTime::now();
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
        let (plan, rev) =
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
        Some(
            crate::share::document_window_with_redact(
                omitted, &flows, expires, &filter, rev, since, &redact,
            )
            .2,
        )
    }

    pub(super) fn share_flow_body(&self, id: &str, flow_id: u64) -> Option<String> {
        let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
        let share = slot.as_ref()?;
        let now = std::time::SystemTime::now();
        if !crate::share::grant_ok(share, id, now) {
            if share.id == id {
                *slot = None;
            }
            return None;
        }
        let filter = share.filter.clone();
        let redact = share.redact.clone();
        drop(slot);
        let flow = self.with_session(|session| session.hydrated_matching(flow_id, &filter))?;
        Some(crate::share::flow_body_document_with_redact(&flow, &redact))
    }

    /// Full share document plus any spilled bodies not already pushed.
    /// Returns [`SharePoll::Unchanged`] with zero allocations or disk I/O
    /// whenever `session.rev()` matches `synced_rev`.
    pub(crate) fn share_export_if_changed(
        &self,
        id: &str,
        synced_rev: Option<u64>,
        pushed_bodies: &HashSet<u64>,
    ) -> SharePoll {
        let (expires, filter, redact) = {
            let mut slot = self.share.lock().unwrap_or_else(|err| err.into_inner());
            let Some(share) = slot.as_ref() else {
                return SharePoll::Ended;
            };
            let now = std::time::SystemTime::now();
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
            if let Some(body) = self.share_flow_body(id, flow_id) {
                bodies.push((flow_id, body));
            }
        }
        SharePoll::Ready(ShareExport {
            rev,
            document,
            bodies,
        })
    }

    /// Full share document plus any spilled bodies the page will ask for.
    /// `rev` is the document revision. A later call with the same `rev` has
    /// the same flow list.
    #[allow(dead_code)]
    pub(crate) fn share_export(&self, id: &str) -> Option<ShareExport> {
        match self.share_export_if_changed(id, None, &HashSet::new()) {
            SharePoll::Ready(export) => Some(export),
            SharePoll::Ended | SharePoll::Unchanged => None,
        }
    }

    pub(super) fn put_inbound_flows(
        &self,
        id: &str,
        body: &[u8],
    ) -> Result<(), crate::relay::RelayStatus> {
        let now = std::time::SystemTime::now();
        let (bytes, expires) = crate::relay::prepare_flows(body, now)?;
        let parsed =
            crate::share::parse_inbound_share(&bytes).ok_or(crate::relay::RelayStatus {
                status: 400,
                reason: "Bad Request",
                message: "flows.json must be a JSON object",
            })?;
        self.gc_inbound(now);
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
                    slot.document = bytes;
                    slot.expires = expires;
                }
                None => {
                    slots.insert(
                        id.to_string(),
                        InboundShare {
                            document: bytes,
                            bodies: HashMap::new(),
                            expires,
                        },
                    );
                }
            }
        }
        let drafts = relay_drafts(&parsed);
        self.with_session(|session| session.sync_relay_share(id, drafts));
        self.touch();
        Ok(())
    }

    pub(super) fn put_inbound_body(
        &self,
        id: &str,
        flow_id: u64,
        body: &[u8],
    ) -> Result<(), crate::relay::RelayStatus> {
        if body.is_empty() || body.len() > crate::relay::MAX_BODY {
            return Err(crate::relay::RelayStatus {
                status: 413,
                reason: "Content Too Large",
                message: "body is too large",
            });
        }
        if serde_json::from_slice::<serde_json::Value>(body).is_err() {
            return Err(crate::relay::RelayStatus {
                status: 400,
                reason: "Bad Request",
                message: "flow body must be JSON",
            });
        }
        let now = std::time::SystemTime::now();
        self.gc_inbound(now);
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
        if let Some(parsed) = crate::share::parse_inbound_body(body) {
            let messages = shared_messages(&parsed.messages);
            self.with_session(|session| {
                session.apply_relay_body(
                    id,
                    flow_id,
                    parsed.request_body.into_bytes(),
                    parsed.response_body.into_bytes(),
                    messages,
                );
            });
            self.touch();
        }
        Ok(())
    }

    pub(super) fn delete_inbound(&self, id: &str) {
        self.relay_in
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(id);
        self.with_session(|session| {
            session.drop_relay_source(id);
        });
        self.touch();
    }

    pub(super) fn gc_inbound(&self, now: std::time::SystemTime) {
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
        self.with_session(|session| {
            for id in &expired {
                session.drop_relay_source(id);
            }
        });
        self.touch();
    }

    pub(super) fn inbound_document(&self, id: &str) -> Option<String> {
        let now = std::time::SystemTime::now();
        self.gc_inbound(now);
        let slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
        let slot = slots.get(id)?;
        if now >= slot.expires {
            return None;
        }
        Some(String::from_utf8_lossy(&slot.document).into_owned())
    }

    pub(super) fn inbound_body(&self, id: &str, flow_id: u64) -> Option<Vec<u8>> {
        let now = std::time::SystemTime::now();
        self.gc_inbound(now);
        let slots = self.relay_in.lock().unwrap_or_else(|err| err.into_inner());
        let slot = slots.get(id)?;
        if now >= slot.expires {
            return None;
        }
        slot.bodies.get(&flow_id).cloned()
    }

    fn update_cfg<R>(&self, mutate: impl FnOnce(&mut HubConfigSnap) -> R) -> R {
        let mut guard = self.cfg_write.lock().unwrap_or_else(|err| err.into_inner());
        let out = mutate(&mut guard);
        self.cfg_snap.store(Arc::new(guard.clone()));
        out
    }

    pub fn set_bypass(&self, text: &str) {
        let bypass = Arc::new(BypassRules::parse(text));
        let bypass_text: Arc<str> = Arc::from(text);
        self.update_cfg(|snap| {
            snap.bypass_text = bypass_text;
            snap.bypass = bypass;
        });
    }

    pub fn bypass_text(&self) -> String {
        self.cfg_snap.load().bypass_text.to_string()
    }

    pub fn pac_script(&self, proxy_authority: &str) -> String {
        let snap = self.cfg_snap.load();
        snap.bypass
            .pac_script_with_allow_hosts(proxy_authority, &snap.allow_hosts)
    }

    fn rebuild_rules_locked(snap: &mut HubConfigSnap) -> bool {
        let attributed = rules::parse_rules_attributed(&snap.rule_groups, &snap.rules_text);
        let next_rules: Vec<Rule> = attributed.iter().map(|entry| entry.rule.clone()).collect();
        let origin_rules_changed = origin_dial_rules(&snap.rules) != origin_dial_rules(&next_rules);
        snap.has_origin_dial_rules = next_rules.iter().any(|r| {
            matches!(
                r,
                rules::Rule::ClientCert { .. } | rules::Rule::Resolve { .. }
            )
        });
        snap.rules = Arc::from(next_rules);
        snap.attributed_rules = Arc::from(attributed);
        origin_rules_changed
    }

    pub fn set_rules(&self, text: &str) {
        let next_text: Arc<str> = Arc::from(text);
        let origin_rules_changed = self.update_cfg(|snap| {
            snap.rules_text = next_text;
            Self::rebuild_rules_locked(snap)
        });
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        if origin_rules_changed {
            self.invalidate_origin_pools();
        }
    }

    pub fn set_rule_groups(&self, groups: &[crate::config::RuleGroup]) {
        let next_groups: Arc<[crate::config::RuleGroup]> =
            Arc::from(crate::config::sanitize_rule_groups(groups.to_vec()));
        let origin_rules_changed = self.update_cfg(|snap| {
            snap.rule_groups = next_groups;
            Self::rebuild_rules_locked(snap)
        });
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        if origin_rules_changed {
            self.invalidate_origin_pools();
        }
    }

    pub fn rule_groups(&self) -> Vec<crate::config::RuleGroup> {
        self.cfg_snap.load().rule_groups.to_vec()
    }

    pub fn set_scripts(&self, scripts: &[crate::script_spec::ScriptConfig]) {
        let sanitized: Arc<[crate::script_spec::ScriptConfig]> =
            Arc::from(crate::script_spec::sanitize_scripts(scripts.to_vec()));
        self.update_cfg(|snap| {
            snap.scripts = sanitized;
        });
        crate::script_inspect::clear_inspect_cache_for_dir(self.ca.dir());
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
    }

    pub fn scripts(&self) -> Vec<crate::script_spec::ScriptConfig> {
        self.cfg_snap.load().scripts.to_vec()
    }

    pub fn effective_rules_count(&self) -> usize {
        self.cfg_snap.load().rules.len()
    }

    pub fn rules_revision(&self) -> u64 {
        self.rules_rev.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub fn preview_rev(&self) -> u64 {
        self.preview_rev.load(Ordering::Acquire)
    }

    pub fn bump_preview_rev(&self) {
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        self.touch();
    }

    pub fn rules_text(&self) -> String {
        self.cfg_snap.load().rules_text.to_string()
    }

    pub fn set_rules_enabled(&self, enabled: bool) {
        let prev = self.apply_rules.swap(enabled, Ordering::Relaxed);
        if prev != enabled {
            self.preview_rev.fetch_add(1, Ordering::AcqRel);
            if self.cfg_snap.load().has_origin_dial_rules {
                self.invalidate_origin_pools();
            }
        }
    }

    pub fn rules_enabled(&self) -> bool {
        self.apply_rules.load(Ordering::Relaxed)
    }

    pub fn set_breaks_enabled(&self, enabled: bool) {
        self.apply_breaks.store(enabled, Ordering::Relaxed);
    }

    pub fn breaks_enabled(&self) -> bool {
        self.apply_breaks.load(Ordering::Relaxed)
    }

    pub fn set_show_tunnel_failures(&self, show: bool) {
        self.show_tunnel_failures.store(show, Ordering::Relaxed);
    }

    pub fn tunnel_failures_shown(&self) -> bool {
        self.show_tunnel_failures.load(Ordering::Relaxed)
    }

    pub fn set_upstream(&self, text: &str) {
        let upstream_text: Arc<str> = Arc::from(text);
        let next = parse_upstream(text);
        let changed = self.update_cfg(|snap| {
            let changed = snap.upstream != next;
            snap.upstream_text = upstream_text;
            snap.upstream = next;
            changed
        });
        if changed {
            self.invalidate_origin_pools();
        }
    }

    pub fn set_timeouts(&self, timeouts: crate::config::ProxyTimeouts) {
        let next = timeouts.sanitized();
        crate::relay::set_io_timeout(next.relay_secs);
        self.update_cfg(|snap| {
            snap.timeouts = next;
        });
    }

    pub fn timeouts(&self) -> crate::config::ProxyTimeouts {
        self.cfg_snap.load().timeouts
    }

    pub(super) fn connect_timeout(&self) -> Duration {
        self.cfg_snap.load().timeouts.connect_timeout()
    }

    pub(super) fn response_header_timeout(&self) -> Option<Duration> {
        self.cfg_snap.load().timeouts.response_header_timeout()
    }

    pub(super) fn idle_timeout(&self) -> Duration {
        self.cfg_snap.load().timeouts.idle_timeout()
    }

    pub(super) fn invalidate_origin_pools(&self) {
        self.origin_epoch.fetch_add(1, Ordering::AcqRel);
        self.h2_pool
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        if let Ok(mut pool) = self.pool.try_lock() {
            pool.clear();
        }
    }

    pub fn upstream_text(&self) -> String {
        self.cfg_snap.load().upstream_text.to_string()
    }

    pub(super) fn upstream(&self) -> Option<Upstream> {
        self.cfg_snap.load().upstream.clone()
    }

    /// Parses and installs reverse-proxy host routes, invalidating if needed and notifying waiters.
    pub fn set_reverse_routes(&self, text: &str) {
        let parsed = crate::reverse_proxy::parse_reverse_routes(text);
        let next_text: Arc<str> = Arc::from(text);
        let next_routes: Arc<[crate::reverse_proxy::ReverseRoute]> = Arc::from(parsed.routes);
        self.update_cfg(|snap| {
            snap.reverse_routes_text = next_text;
            snap.reverse_routes = next_routes;
        });
        self.touch();
    }

    pub fn reverse_routes_text(&self) -> String {
        self.cfg_snap.load().reverse_routes_text.to_string()
    }

    pub fn reverse_route_count(&self) -> usize {
        self.cfg_snap.load().reverse_routes.len()
    }

    pub(super) fn resolve_reverse_route(
        &self,
        raw_host: &str,
        req_path: &str,
    ) -> Option<crate::reverse_proxy::ResolvedReverseTarget> {
        crate::reverse_proxy::resolve_reverse_target(
            &self.cfg_snap.load().reverse_routes,
            raw_host,
            req_path,
        )
    }

    pub(super) fn resolve_for_host(&self, host: &str) -> Option<(String, Option<u16>)> {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return None;
        }
        rules::custom_resolve(&self.cfg_snap.load().rules, host)
    }

    pub(super) fn upstream_for_host(&self, host: &str) -> Option<Upstream> {
        if self.resolve_for_host(host).is_some() {
            None
        } else {
            self.upstream()
        }
    }

    pub fn set_proxy_auth(&self, auth: &str) {
        let trimmed = auth.trim();
        let proxy_auth: Arc<str> = Arc::from(trimmed);
        let expected = if trimmed.is_empty() {
            None
        } else if trimmed.contains(':') {
            Some(Arc::clone(&proxy_auth))
        } else {
            Some(Arc::from(format!("{trimmed}:")))
        };
        self.update_cfg(|snap| {
            snap.proxy_auth = proxy_auth;
            snap.proxy_auth_expected = expected;
        });
    }

    /// Configures host allow-list policy, strictness, and CLI/env lock state on startup.
    pub fn configure_allow_hosts(&self, text: &str, strict: bool, locked: bool) {
        let trimmed = text.trim();
        let allow_hosts_text: Arc<str> = Arc::from(trimmed);
        let allow_hosts = Arc::new(AllowHostRules::parse(trimmed, strict));
        self.allow_hosts_strict.store(strict, Ordering::Relaxed);
        self.allow_hosts_locked.store(locked, Ordering::Relaxed);
        self.update_cfg(|snap| {
            snap.allow_hosts_text = allow_hosts_text;
            snap.allow_hosts = allow_hosts;
        });
    }

    /// Updates editable allow-list rules unless locked by startup flags or environment variables.
    pub fn set_allow_hosts(&self, text: &str) -> std::result::Result<(), String> {
        if self.allow_hosts_locked.load(Ordering::Relaxed) {
            return Err("允许域名已由启动参数或环境变量锁定".to_string());
        }
        let trimmed = text.trim();
        let strict = self.allow_hosts_strict.load(Ordering::Relaxed);
        let allow_hosts_text: Arc<str> = Arc::from(trimmed);
        let allow_hosts = Arc::new(AllowHostRules::parse(trimmed, strict));
        self.update_cfg(|snap| {
            snap.allow_hosts_text = allow_hosts_text;
            snap.allow_hosts = allow_hosts;
        });
        Ok(())
    }

    /// Returns the raw configured allow-hosts text.
    pub fn allow_hosts_text(&self) -> String {
        self.cfg_snap.load().allow_hosts_text.to_string()
    }

    /// Returns whether strict deny-by-default host mode is enabled.
    pub fn allow_hosts_strict(&self) -> bool {
        self.allow_hosts_strict.load(Ordering::Relaxed)
    }

    /// Returns whether allow-hosts editing is locked by startup CLI flags or environment variables.
    pub fn allow_hosts_locked(&self) -> bool {
        self.allow_hosts_locked.load(Ordering::Relaxed)
    }

    /// Returns whether the current policy denies every proxied host.
    pub fn allow_hosts_denies_all(&self) -> bool {
        self.cfg_snap.load().allow_hosts.denies_all()
    }

    /// Checks whether `host` is permitted by the active allow-list policy.
    pub(super) fn host_allowed(&self, host: &str) -> bool {
        self.cfg_snap.load().allow_hosts.allows(host)
    }

    /// Records a request rejected by `allow_hosts` and wakes UI/web state observers.
    pub fn record_allow_denied(&self, host: &str) {
        self.allow_denied
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .record(host);
        self.touch();
    }

    /// Returns a bounded summary of requests rejected by `allow_hosts`.
    pub fn allow_denied_summary(&self) -> crate::allow_hosts::AllowDeniedSummary {
        self.allow_denied
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .summary()
    }

    /// Resets the `allow_hosts` denial summary counters.
    pub fn reset_allow_denied(&self) {
        let changed = self
            .allow_denied
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .reset();
        if changed {
            self.touch();
        }
    }

    pub fn proxy_auth_text(&self) -> String {
        self.cfg_snap.load().proxy_auth.to_string()
    }

    pub(super) fn proxy_auth_ok(&self, headers: &[(String, String)]) -> bool {
        let snap = self.cfg_snap.load();
        let Some(expected) = snap.proxy_auth_expected.as_deref() else {
            return true;
        };
        headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"))
            .any(|(_, value)| verify_basic_auth(expected, value))
    }

    pub(super) fn skips_tls(&self, host: &str) -> bool {
        self.cfg_snap.load().bypass.skips(host)
    }

    pub fn has_request_interceptors(&self, host: &str, path: &str) -> bool {
        if !self.rules_enabled() {
            return false;
        }
        let snap = self.cfg_snap.load();
        crate::script_store::has_matching_interceptors(
            self.ca.dir(),
            &snap.scripts,
            host,
            path,
            false,
        )
    }

    pub fn has_response_interceptors(&self, host: &str, path: &str) -> bool {
        if !self.rules_enabled() {
            return false;
        }
        let snap = self.cfg_snap.load();
        crate::script_store::has_matching_interceptors(
            self.ca.dir(),
            &snap.scripts,
            host,
            path,
            true,
        )
    }

    pub(super) fn needs_request_body_buffer(&self, host: &str, path: &str) -> bool {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return false;
        }
        let snap = self.cfg_snap.load();
        rules::has_op_rules(&snap.rules, host, path)
            || crate::rule_vars::rules_need_request_body(&snap.rules, host, path)
            || rules::has_request_hooks(&snap.rules, host, path)
            || rules::has_request_body_break(&snap.rules, host, path)
            || crate::script_store::has_matching_interceptors(
                self.ca.dir(),
                &snap.scripts,
                host,
                path,
                false,
            )
    }

    #[cfg(test)]
    pub(super) fn plan(&self, host: &str, path: &str) -> rules::Effect {
        self.plan_with_ops(host, path, &[])
    }

    pub(super) fn plan_with_ops(&self, host: &str, path: &str, ops: &[String]) -> rules::Effect {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return rules::Effect::default();
        }
        let snap = self.cfg_snap.load();
        let effect = rules::effect_with_ops(&snap.rules, host, path, ops);
        if self.apply_breaks.load(Ordering::Relaxed) {
            effect
        } else {
            rules::without_breaks(effect)
        }
    }

    pub(super) fn server_config_for_host(
        &self,
        host: &str,
        alpn: &[u8],
    ) -> Result<Arc<rustls::ServerConfig>> {
        let rule_cert = if self.apply_rules.load(Ordering::Relaxed) {
            rules::custom_cert(&self.cfg_snap.load().rules, host)
        } else {
            None
        };
        let custom_ref = rule_cert
            .as_ref()
            .map(|(cert, key)| (cert.as_path(), key.as_deref()));
        self.ca.server_config_with_custom(host, alpn, custom_ref)
    }

    pub(super) fn has_client_cert_for_host(&self, host: &str) -> bool {
        if self.apply_rules.load(Ordering::Relaxed)
            && rules::custom_client_cert(&self.cfg_snap.load().rules, host).is_some()
        {
            return true;
        }
        self.ca.has_client_cert_in_dir(host)
    }

    pub(super) fn is_legacy_tls_host(&self, host: &str, port: u16) -> bool {
        let key = (host.to_ascii_lowercase(), port);
        self.legacy_tls_hosts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .contains(&key)
    }

    pub(super) fn remember_legacy_tls_host(&self, host: &str, port: u16) {
        let key = (host.to_ascii_lowercase(), port);
        let mut cache = self
            .legacy_tls_hosts
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if cache.contains(&key) {
            return;
        }
        if cache.len() >= legacy_tls::LEGACY_TLS_HOST_CACHE_CAP {
            cache.pop_front();
        }
        cache.push_back(key);
    }

    pub(super) fn client_config_for_host(
        &self,
        host: &str,
        alpn: &[Vec<u8>],
    ) -> Result<(ClientConfig, Option<String>)> {
        self.client_config_for_host_with_legacy(host, alpn, false)
    }

    pub(super) fn client_config_for_host_with_legacy(
        &self,
        host: &str,
        alpn: &[Vec<u8>],
        legacy_cbc: bool,
    ) -> Result<(ClientConfig, Option<String>)> {
        let rule_cert = if self.apply_rules.load(Ordering::Relaxed) {
            rules::custom_client_cert(&self.cfg_snap.load().rules, host)
        } else {
            None
        };
        let custom_ref = rule_cert
            .as_ref()
            .map(|(cert, key)| (cert.as_path(), key.as_deref()));
        let identity = self
            .ca
            .client_identity_for_host(host, custom_ref)
            .with_context(|| format!("加载源站 mTLS 客户端证书 ({host})"))?;
        let mut presented_cert = None;
        let base = if legacy_cbc {
            &self.legacy_client_config
        } else {
            &self.default_client_config
        };
        let mut config = match identity {
            Some(id) => {
                let cert_display = id.cert_path.display().to_string();
                let key_display = id.key_path.as_ref().map(|p| p.display().to_string());
                let mut cfg = legacy_tls::build_client_config_with_auth(
                    &self.roots,
                    id.certs,
                    id.key,
                    legacy_cbc,
                )
                .with_context(|| match &key_display {
                    Some(kp) => {
                        format!("配置源站 mTLS 客户端证书 ({host}, cert={cert_display}, key={kp})")
                    }
                    None => {
                        format!("配置源站 mTLS 客户端证书 ({host}, pem={cert_display})")
                    }
                })?;
                cfg.resumption = base.resumption.clone();
                presented_cert = Some(cert_display);
                cfg
            }
            None => base.clone(),
        };
        config.alpn_protocols = if legacy_cbc {
            legacy_tls::legacy_cbc_alpn(alpn)
        } else {
            alpn.to_vec()
        };
        Ok((config, presented_cert))
    }

    #[cfg(test)]
    pub(super) fn note_rules(&self, id: u64, host: &str, path: &str) {
        self.note_rules_with_ops(id, host, path, &[]);
    }

    pub(super) fn note_rules_with_ops(&self, id: u64, host: &str, path: &str, ops: &[String]) {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.cfg_snap.load();
        let include_breaks = self.apply_breaks.load(Ordering::Relaxed);
        let (hit, details) =
            rules::hit_details_with_ops(&snap.attributed_rules, host, path, ops, include_breaks);
        if !hit.is_empty() || !details.is_empty() {
            self.with_session(|session| session.set_rule_hit_details(id, hit, details));
            self.touch();
        }
    }

    pub(super) fn note_resolve_hit(&self, id: u64, host: &str) {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.cfg_snap.load();
        if let Some(hit) = rules::matching_resolve_hit(&snap.attributed_rules, host) {
            self.with_session(|session| session.append_rule_hit(id, hit));
            self.touch();
        }
    }
}
