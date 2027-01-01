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
    pub(super) upstream: Option<Upstream>,
    pub(super) upstream_text: Arc<str>,
    pub(super) reverse_routes: Arc<[crate::reverse_proxy::ReverseRoute]>,
    pub(super) reverse_routes_text: Arc<str>,
    pub(super) proxy_auth: Arc<str>,
    pub(super) proxy_auth_expected: Option<Arc<str>>,
    pub(super) allow_hosts: Arc<AllowHostRules>,
    pub(super) allow_hosts_text: Arc<str>,
    pub(super) has_origin_dial_rules: bool,
    pub(super) has_op_rules: bool,
    pub(super) has_req_body_rules: bool,
    pub(super) has_ws_replace_rules: bool,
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
            upstream: self.upstream.clone(),
            upstream_text: Arc::clone(&self.upstream_text),
            reverse_routes: Arc::clone(&self.reverse_routes),
            reverse_routes_text: Arc::clone(&self.reverse_routes_text),
            proxy_auth: Arc::clone(&self.proxy_auth),
            proxy_auth_expected: self.proxy_auth_expected.clone(),
            allow_hosts: Arc::clone(&self.allow_hosts),
            allow_hosts_text: Arc::clone(&self.allow_hosts_text),
            has_origin_dial_rules: self.has_origin_dial_rules,
            has_op_rules: self.has_op_rules,
            has_req_body_rules: self.has_req_body_rules,
            has_ws_replace_rules: self.has_ws_replace_rules,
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
            upstream: None,
            upstream_text: Arc::from(""),
            reverse_routes: Arc::from([]),
            reverse_routes_text: Arc::from(""),
            proxy_auth: Arc::from(""),
            proxy_auth_expected: None,
            allow_hosts: Arc::new(AllowHostRules::default()),
            allow_hosts_text: Arc::from(""),
            has_origin_dial_rules: false,
            has_op_rules: false,
            has_req_body_rules: false,
            has_ws_replace_rules: false,
            timeouts: crate::config::ProxyTimeouts::default(),
        }
    }
}

pub struct Hub {
    pub(super) session: Arc<Mutex<Session>>,
    pub(super) flow_sink: Arc<dyn FlowSink>,
    pub(super) limits: ProxyLimits,
    pub(super) body_cap: std::sync::atomic::AtomicUsize,
    pub(super) memory_pressure: AtomicBool,
    pub(super) pressure_tripped: AtomicBool,
    pub(super) memory_pressure_hook: arc_swap::ArcSwapOption<MemoryPressureHook>,
    pub(super) generation: Arc<AtomicU64>,
    pub(super) preview_rev: Arc<AtomicU64>,
    pub(super) state_tx: watch::Sender<u64>,
    /// Milliseconds since [`body_clock`] of the last streaming UI bump.
    pub(super) body_touch_ms: AtomicU64,
    pub ca: Arc<Ca>,
    pub(super) roots: RootCertStore,
    pub(super) key_log: Arc<crate::tls_keylog::TlsKeyLogger>,
    pub(super) default_client_config: ClientConfig,
    pub(super) legacy_client_config: ClientConfig,
    pub(super) has_legacy_tls_hosts: AtomicBool,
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
    pub(super) ssl_keylog_locked: AtomicBool,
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
    pub(super) ws_channels: Mutex<HashMap<u64, super::ws_relay::WsChannelEntry>>,
    pub(super) har_replay: Mutex<crate::har_replay::HarReplayCache>,
    pub(super) hooks: arc_swap::ArcSwapOption<Arc<dyn ProxyHooks>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpstreamKind {
    Http,
    Https,
    Ntlm,
    Socks5 { remote_dns: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub kind: UpstreamKind,
    pub host: String,
    pub port: u16,
    pub auth_header: Option<String>,
    pub socks5_auth: Option<(String, String)>,
    pub ntlm_creds: Option<super::ntlm::NtlmCredentials>,
}

impl Upstream {
    pub fn is_http_proxy(&self) -> bool {
        matches!(
            self.kind,
            UpstreamKind::Http | UpstreamKind::Https | UpstreamKind::Ntlm
        )
    }

    pub(super) fn auth_key_tag(&self) -> String {
        if let Some(auth) = self.auth_header.as_deref() {
            return auth.to_string();
        }
        if let Some(creds) = self.ntlm_creds.as_ref() {
            let digest = super::ntlm::ntowfv2(&creds.password, &creds.user, &creds.domain);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            return format!("ntlm:{}\\{}:{hex}", creds.domain, creds.user);
        }
        String::new()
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
    /// Attaches host extension hooks (`local_proc`, webhooks/scripts, desktop routes).
    pub fn set_hooks(&self, hooks: Arc<dyn ProxyHooks>) {
        self.hooks.store(Some(Arc::new(hooks)));
    }

    /// Returns installed host extension hooks, if any.
    pub fn hooks(&self) -> Option<Arc<dyn ProxyHooks>> {
        self.hooks.load().as_deref().map(Arc::clone)
    }

    pub fn session_arc(&self) -> &Arc<Mutex<Session>> {
        &self.session
    }

    pub fn generation_arc(&self) -> &Arc<AtomicU64> {
        &self.generation
    }

    pub fn preview_rev_arc(&self) -> &Arc<AtomicU64> {
        &self.preview_rev
    }

    pub fn state_tx(&self) -> &watch::Sender<u64> {
        &self.state_tx
    }

    pub fn bump_script_revisions(&self) {
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
    }

    pub fn rules_snapshot(&self) -> Arc<[Rule]> {
        Arc::clone(&self.cfg_snap.load().rules)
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
                rules::Rule::ClientCert { .. }
                    | rules::Rule::Resolve { .. }
                    | rules::Rule::Upstream { .. }
            )
        });
        snap.has_op_rules = next_rules.iter().any(|r| r.op().is_some());
        snap.has_req_body_rules = next_rules.iter().any(rule_uses_request_body);
        snap.has_ws_replace_rules = next_rules
            .iter()
            .any(|r| matches!(r, rules::Rule::WsReplace { .. }));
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
        self.har_replay
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .reset_cursors();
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
        self.har_replay
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .reset_cursors();
        self.rules_rev.fetch_add(1, Ordering::Relaxed);
        self.preview_rev.fetch_add(1, Ordering::AcqRel);
        if origin_rules_changed {
            self.invalidate_origin_pools();
        }
    }

    pub(super) fn resolve_har_replay(
        &self,
        file: &std::path::Path,
        method: &str,
        host: &str,
        path: &str,
    ) -> std::result::Result<
        Option<crate::har_replay::HarReplayResponse>,
        crate::har_replay::HarReplayError,
    > {
        self.har_replay
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .resolve(file, method, host, path)
    }

    pub fn rule_groups(&self) -> Vec<crate::config::RuleGroup> {
        self.cfg_snap.load().rule_groups.to_vec()
    }

    pub fn effective_rules_count(&self) -> usize {
        self.cfg_snap.load().rules.len()
    }

    pub fn rules_revision(&self) -> u64 {
        self.rules_rev.load(Ordering::Relaxed)
    }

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
        if let Some(hooks) = self.hooks() {
            hooks.on_timeouts_changed(next);
        }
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

    pub(super) fn upstream_for(&self, host: &str, path: &str) -> Option<Upstream> {
        let ctx = rules::ReqMatchCtx::from_ops(host, path, &[]);
        self.upstream_for_req(&ctx)
    }

    pub(super) fn upstream_for_req(&self, ctx: &rules::ReqMatchCtx<'_>) -> Option<Upstream> {
        if self.resolve_for_host(ctx.host).is_some() {
            return None;
        }
        let snap = self.cfg_snap.load();
        if self.apply_rules.load(Ordering::Relaxed)
            && let Some(target) = rules::custom_upstream_with_req(&snap.rules, ctx)
        {
            return match target {
                rules::UpstreamTarget::Direct => None,
                rules::UpstreamTarget::Proxy(url) => parse_upstream(&url),
            };
        }
        snap.upstream.clone()
    }

    pub(super) fn upstream_for_host(&self, host: &str) -> Option<Upstream> {
        self.upstream_for(host, "/")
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

    /// Configures `SSLKEYLOGFILE` destination and lock state at startup or from tests.
    pub fn configure_ssl_keylog(
        &self,
        path: &str,
        locked: bool,
    ) -> std::result::Result<(), String> {
        let next = crate::tls_keylog::normalize_keylog_path(path).map(std::path::PathBuf::from);
        self.key_log
            .set_path(next)
            .map_err(|err| format!("{err:#}"))?;
        self.ssl_keylog_locked.store(locked, Ordering::Relaxed);
        self.state_tx.send_modify(|v| *v = v.wrapping_add(1));
        Ok(())
    }

    /// Updates the runtime `SSLKEYLOGFILE` destination unless locked by CLI or env.
    pub fn set_ssl_keylog_path(&self, path: &str) -> std::result::Result<(), String> {
        if self.ssl_keylog_locked.load(Ordering::Relaxed) {
            return Err("TLS 密钥日志路径已由启动参数或环境变量锁定".to_string());
        }
        let next = crate::tls_keylog::normalize_keylog_path(path).map(std::path::PathBuf::from);
        self.key_log
            .set_path(next)
            .map_err(|err| format!("{err:#}"))?;
        self.state_tx.send_modify(|v| *v = v.wrapping_add(1));
        Ok(())
    }

    /// Returns the active `SSLKEYLOGFILE` path (empty when disabled).
    pub fn ssl_keylog_path(&self) -> String {
        self.key_log.path_string()
    }

    /// Returns whether `SSLKEYLOGFILE` editing is locked by startup CLI/env overrides.
    pub fn ssl_keylog_locked(&self) -> bool {
        self.ssl_keylog_locked.load(Ordering::Relaxed)
    }

    /// Returns whether the current policy denies every proxied host.
    pub fn allow_hosts_denies_all(&self) -> bool {
        self.cfg_snap.load().allow_hosts.denies_all()
    }

    /// Checks whether `host` is permitted by the active allow-list policy.
    pub fn host_allowed(&self, host: &str) -> bool {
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

    pub(super) fn requires_proxy_auth(&self) -> bool {
        self.cfg_snap.load().proxy_auth_expected.is_some()
    }

    pub(super) fn verify_proxy_user_pass(&self, user: &[u8], pass: &[u8]) -> bool {
        let snap = self.cfg_snap.load();
        let Some(expected) = snap.proxy_auth_expected.as_deref() else {
            return true;
        };
        let (exp_user, exp_pass) = expected.split_once(':').unwrap_or((expected, ""));
        constant_time_eq(user, exp_user.as_bytes()) & constant_time_eq(pass, exp_pass.as_bytes())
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
        self.hooks()
            .is_some_and(|hooks| hooks.has_request_interceptors(host, path))
    }

    pub fn has_response_interceptors(&self, host: &str, path: &str) -> bool {
        if !self.rules_enabled() {
            return false;
        }
        self.hooks()
            .is_some_and(|hooks| hooks.has_response_interceptors(host, path))
    }

    pub(super) async fn run_request_hooks(
        self: &Arc<Self>,
        input: RequestHookInput<'_>,
    ) -> Option<RequestHookOutcome> {
        let hooks = self.hooks()?;
        hooks.run_request_hooks(self, input).await
    }

    pub(super) async fn run_response_hooks(
        &self,
        input: ResponseHookInput<'_>,
    ) -> Option<ResponseHookMutation> {
        let hooks = self.hooks()?;
        hooks.run_response_hooks(self, input).await
    }

    pub fn has_op_rules(&self) -> bool {
        self.apply_rules.load(Ordering::Relaxed) && self.cfg_snap.load().has_op_rules
    }

    pub(super) fn has_active_rules(&self) -> bool {
        self.apply_rules.load(Ordering::Relaxed) && !self.cfg_snap.load().rules.is_empty()
    }

    pub(super) fn needs_request_body_buffer(&self, host: &str, path: &str) -> bool {
        if self.is_memory_pressure_active() || !self.apply_rules.load(Ordering::Relaxed) {
            return false;
        }
        let snap = self.cfg_snap.load();
        let rule_needs = snap.has_req_body_rules
            && snap
                .rules
                .iter()
                .any(|rule| rule_uses_request_body(rule) && rule.matches_location(host, path));
        rule_needs || self.has_request_interceptors(host, path)
    }

    pub(super) fn has_req_body_break(&self, host: &str, path: &str) -> bool {
        if !self.apply_rules.load(Ordering::Relaxed) || !self.apply_breaks.load(Ordering::Relaxed) {
            return false;
        }
        rules::has_request_body_break(&self.cfg_snap.load().rules, host, path)
    }

    pub(super) fn has_req_body_cond(&self, host: &str, path: &str) -> bool {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return false;
        }
        rules::has_request_body_cond(&self.cfg_snap.load().rules, host, path)
    }

    #[cfg(test)]
    pub(super) fn plan(&self, host: &str, path: &str) -> rules::Effect {
        self.plan_with_ops(host, path, &[])
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn plan_with_ops(&self, host: &str, path: &str, ops: &[String]) -> rules::Effect {
        self.plan_with_req(&rules::ReqMatchCtx::from_ops(host, path, ops))
    }

    pub(super) fn plan_with_req(&self, ctx: &rules::ReqMatchCtx<'_>) -> rules::Effect {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return rules::Effect::default();
        }
        let snap = self.cfg_snap.load();
        let effect = rules::effect_with_req(&snap.rules, ctx);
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
        if !self.has_legacy_tls_hosts.load(Ordering::Acquire) {
            return false;
        }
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
        self.has_legacy_tls_hosts.store(true, Ordering::Release);
    }

    #[cfg(test)]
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
                    Arc::clone(&self.key_log) as Arc<dyn rustls::KeyLog>,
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
        self.note_rules_with_req(id, &rules::ReqMatchCtx::from_ops(host, path, ops));
    }

    pub(super) fn note_rules_with_req(&self, id: u64, ctx: &rules::ReqMatchCtx<'_>) {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.cfg_snap.load();
        let include_breaks = self.apply_breaks.load(Ordering::Relaxed);
        let (hit, details) =
            rules::hit_details_with_req(&snap.attributed_rules, ctx, include_breaks);
        if !hit.is_empty() || !details.is_empty() {
            self.flow_sink.set_rule_hits(id, &hit, &details);
            self.touch();
        }
    }

    pub(super) fn note_resolve_hit(&self, id: u64, host: &str) {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.cfg_snap.load();
        if let Some(hit) = rules::matching_resolve_hit(&snap.attributed_rules, host) {
            self.flow_sink.append_rule_hit(id, &hit);
            self.touch();
        }
    }

    pub(super) fn note_upstream_hit(&self, id: u64, host: &str, path: &str) {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.cfg_snap.load();
        if let Some(hit) = rules::matching_upstream_hit(&snap.attributed_rules, host, path) {
            self.flow_sink.append_rule_hit(id, &hit);
            self.touch();
        }
    }
}

fn rule_uses_request_body(rule: &Rule) -> bool {
    let has_var = |s: &str| s.contains("{{") && s.contains("req.body");
    fn json_has_var(val: &serde_json::Value) -> bool {
        match val {
            serde_json::Value::String(s) => s.contains("{{") && s.contains("req.body"),
            serde_json::Value::Array(items) => items.iter().any(json_has_var),
            serde_json::Value::Object(map) => map.values().any(json_has_var),
            _ => false,
        }
    }
    if rule.op().is_some()
        || rule.req_cond().is_some_and(rules::ReqCond::needs_body)
        || matches!(
            rule,
            Rule::Hook {
                phase,
                mode: rules::HookMode::Mutate,
                ..
            } if phase.runs_request()
        )
    {
        return true;
    }
    match rule {
        Rule::Header {
            response: false,
            name,
            value,
            ..
        } => has_var(name) || has_var(value),
        Rule::Query { name, value, .. } => has_var(name) || has_var(value),
        Rule::Replace {
            response: false,
            from,
            to,
            ..
        } => has_var(from) || has_var(to),
        Rule::Json {
            response: false,
            json_path,
            value,
            ..
        } => has_var(json_path) || json_has_var(value),
        _ => false,
    }
}
