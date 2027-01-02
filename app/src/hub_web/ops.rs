use super::*;

impl Hub {
    pub fn set_upstream(&self, text: &str) {
        *self
            .upstream_text
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = text.to_string();
        post_op(json!({"op": "set_upstream", "text": text}));
    }

    pub fn set_timeouts(&self, timeouts: crate::config::ProxyTimeouts) {
        let next = timeouts.sanitized();
        post_op(json!({"op": "set_timeouts", "timeouts": next}));
    }

    pub fn set_max_body_mb(&self, mb: u8) -> u8 {
        let next = crate::config::clamp_max_body_mb(mb);
        self.max_body_mb.store(next, Ordering::Release);
        self.session
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .set_body_cap(crate::config::max_body_cap_bytes(next));
        post_op(json!({"op": "set_max_body_mb", "max_body_mb": next}));
        next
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

    /// Configures `SSLKEYLOGFILE` destination and lock state locally in wasm/test state.
    pub fn configure_ssl_keylog(
        &self,
        path: &str,
        locked: bool,
    ) -> std::result::Result<(), String> {
        *self
            .ssl_keylog_path
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = path.trim().to_string();
        self.ssl_keylog_locked.store(locked, Ordering::Relaxed);
        Ok(())
    }

    /// Updates `SSLKEYLOGFILE` path on the server unless locked by CLI flags or env.
    pub fn set_ssl_keylog_path(&self, path: &str) -> std::result::Result<(), String> {
        if self.ssl_keylog_locked.load(Ordering::Relaxed) {
            return Err("TLS 密钥日志路径已由启动参数或环境变量锁定".to_string());
        }
        let trimmed = path.trim().to_string();
        *self
            .ssl_keylog_path
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = trimmed.clone();
        post_op(json!({"op": "set_ssl_keylog_path", "path": trimmed}));
        Ok(())
    }

    /// Returns the cached `SSLKEYLOGFILE` path.
    pub fn ssl_keylog_path(&self) -> String {
        self.ssl_keylog_path
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Returns whether `SSLKEYLOGFILE` editing is locked.
    pub fn ssl_keylog_locked(&self) -> bool {
        self.ssl_keylog_locked.load(Ordering::Relaxed)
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

    pub fn set_color(&self, id: u64, color: Option<crate::session::FlowColor>) -> bool {
        let raw = color.map(|c| c.as_str().to_string());
        let ok = self.with_session(|session| session.set_color(id, raw));
        if ok {
            self.bump();
            post_op(json!({
                "op": "color",
                "id": id,
                "color": color.map(crate::session::FlowColor::as_str),
            }));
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

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn dispatch_watch_webhook(&self, url: &str, payload: serde_json::Value) {
        if let Some(normalized) = crate::rules::parse_loopback_watch_webhook_url(url) {
            post_op(json!({
                "op": "watch_webhook",
                "url": normalized,
                "payload": payload,
            }));
        }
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
        self.reset_older_pages();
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
            self.reset_older_pages();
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
            self.reset_older_pages();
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
        self.reset_older_pages();
        let count = value
            .get("log")
            .and_then(|log| log.get("entries"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        post_op(json!({"op": "import_har", "value": value}));
        count
    }

    pub fn restore_flows(&self, flows: Vec<crate::session::Flow>) -> usize {
        let value =
            crate::har::export_har_with_redact(&flows, &crate::redact::RedactOptions::default());
        self.import_har(&value)
    }

    pub fn clear_unpinned(&self) -> usize {
        self.reset_older_pages();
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
        if flow.relay_source().is_some() {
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
}

pub(super) fn encode_body_fields(bytes: Option<&[u8]>) -> (Option<String>, Option<String>) {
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
    if before.update_mirror_url != after.update_mirror_url {
        post_op(json!({
            "op": "set_update_mirror",
            "text": after.update_mirror_url,
        }));
    }
    if before.watch_rules != after.watch_rules {
        post_op(json!({
            "op": "set_watch_rules",
            "rules": after.watch_rules,
        }));
    }
}

fn web_base_slot() -> &'static Mutex<String> {
    static BASE: Mutex<String> = Mutex::new(String::new());
    &BASE
}

static WEB_LAN_ADDRS: Mutex<Vec<crate::lan_addrs::LanAddr>> = Mutex::new(Vec::new());
static WEB_ROUTED_V4: Mutex<Option<std::net::Ipv4Addr>> = Mutex::new(None);
static WEB_LAN_REV: AtomicU64 = AtomicU64::new(0);

pub(super) fn update_server_lan(
    addrs: Vec<crate::lan_addrs::LanAddr>,
    routed: Option<std::net::Ipv4Addr>,
) -> bool {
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

pub fn server_lan_addrs() -> Vec<crate::lan_addrs::LanAddr> {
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
static POLL_WAKE: AtomicBool = AtomicBool::new(false);

pub fn notify_poll_wake() {
    POLL_WAKE.store(true, Ordering::Release);
}

pub fn take_poll_wake() -> bool {
    POLL_WAKE.swap(false, Ordering::AcqRel)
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

pub(super) fn post_op(value: Value) {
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

pub(super) fn spawn_result<F>(body: Value, on_done: F)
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

pub(super) fn spawn_batch<F>(body: Value, on_done: F)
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

pub(super) async fn post_json(bytes: Vec<u8>) -> anyhow::Result<Value> {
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
