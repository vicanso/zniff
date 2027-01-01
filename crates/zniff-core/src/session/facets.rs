//! Aggregate session statistics, domain/client-app facets, and client OS classification.

use rustc_hash::FxHashMap;

use super::{Flow, Session, contains_ascii_ignore_case};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FilteredStats {
    pub total_count: usize,
    pub s2xx: usize,
    pub s3xx: usize,
    pub s4xx: usize,
    pub s5xx: usize,
    pub failed: usize,
    pub pending: usize,
    pub total_req_bytes: usize,
    pub total_res_bytes: usize,
    pub total_bytes: usize,
    pub avg_elapsed_ms: Option<u64>,
    pub max_elapsed: Option<(u64, u64, String)>,
}

impl FilteredStats {
    pub fn from_flows<'a>(flows: impl IntoIterator<Item = &'a Flow>) -> Self {
        let mut stats = Self::default();
        let mut elapsed_sum_ms: u128 = 0;
        let mut elapsed_count: u64 = 0;
        for flow in flows {
            if flow.is_marker() {
                continue;
            }
            stats.total_count += 1;
            match flow.status {
                Some(200..=299) => stats.s2xx += 1,
                Some(300..=399) => stats.s3xx += 1,
                Some(400..=499) => stats.s4xx += 1,
                Some(500..=599) => stats.s5xx += 1,
                Some(_) => {
                    if flow.error.is_some() {
                        stats.failed += 1;
                    } else if flow.finished_at.is_none() {
                        stats.pending += 1;
                    }
                }
                None => {
                    if flow.is_failed() {
                        stats.failed += 1;
                    } else if flow.finished_at.is_none() {
                        stats.pending += 1;
                    }
                }
            }
            let req = flow.req_bytes();
            let res = flow.res_bytes();
            stats.total_req_bytes = stats.total_req_bytes.saturating_add(req);
            stats.total_res_bytes = stats.total_res_bytes.saturating_add(res);
            stats.total_bytes = stats.total_bytes.saturating_add(flow.transfer_bytes());
            if let Some(ms) = flow.elapsed_ms() {
                elapsed_sum_ms += u128::from(ms);
                elapsed_count += 1;
                let replace = stats
                    .max_elapsed
                    .as_ref()
                    .is_none_or(|(_, max_ms, _)| ms > *max_ms);
                if replace {
                    stats.max_elapsed = Some((flow.id, ms, flow.display_target()));
                }
            }
        }
        if elapsed_count > 0 {
            stats.avg_elapsed_ms = Some((elapsed_sum_ms / u128::from(elapsed_count)) as u64);
        }
        stats
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FacetKind {
    #[default]
    Domain,
    App,
    Mobile,
    Desktop,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FacetEntry {
    pub label: String,
    pub token: String,
    pub kind: FacetKind,
    pub count: usize,
    pub error_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionFacets {
    pub domains: Vec<FacetEntry>,
    pub apps: Vec<FacetEntry>,
}

struct AppProbeState<'a> {
    has_os_hint: bool,
    last_probed_ua: Option<&'a str>,
}

fn update_app_facet_probe<'a>(
    entry: &mut FacetEntry,
    probe: &mut AppProbeState<'a>,
    bare_loopback: bool,
    headers: &'a [(String, String)],
) {
    if bare_loopback || !matches!(entry.kind, FacetKind::Desktop | FacetKind::Mobile) {
        return;
    }
    let need_kind = entry.kind == FacetKind::Desktop;
    let need_hint = !probe.has_os_hint;
    if !need_kind && !need_hint {
        return;
    }
    let ua = request_user_agent(headers);
    if probe.last_probed_ua == Some(ua) {
        return;
    }
    probe.last_probed_ua = Some(ua);
    if need_kind && is_mobile_user_agent(ua) {
        entry.kind = FacetKind::Mobile;
    }
    if need_hint && let Some(hint) = infer_client_os_hint(ua) {
        entry.label = format!("{} · {hint}", entry.label);
        probe.has_os_hint = true;
    }
}

#[derive(Default)]
struct DomainFacetAcc<'a> {
    domains: Vec<FacetEntry>,
    idx_by_token: FxHashMap<String, usize>,
    raw_host_cache: FxHashMap<&'a str, Option<usize>>,
}

#[derive(Default)]
struct AppFacetAcc<'a> {
    apps: Vec<FacetEntry>,
    probes: Vec<AppProbeState<'a>>,
    idx_by_token: FxHashMap<String, usize>,
    raw_app_cache: FxHashMap<&'a str, Option<(usize, bool)>>,
}

fn record_domain_facet<'a>(acc: &mut DomainFacetAcc<'a>, raw_host: &'a str, is_err: bool) {
    if raw_host.is_empty() {
        return;
    }
    let idx = if let Some(cached) = acc.raw_host_cache.get(raw_host) {
        let Some(idx) = *cached else {
            return;
        };
        idx
    } else {
        let host = raw_host.trim();
        if host.is_empty() {
            acc.raw_host_cache.insert(raw_host, None);
            return;
        }
        let key = host.to_ascii_lowercase();
        let idx = if let Some(&existing_idx) = acc.idx_by_token.get(&key) {
            existing_idx
        } else {
            let new_idx = acc.domains.len();
            acc.domains.push(FacetEntry {
                label: host.to_string(),
                token: key.clone(),
                kind: FacetKind::Domain,
                count: 0,
                error_count: 0,
            });
            acc.idx_by_token.insert(key, new_idx);
            new_idx
        };
        acc.raw_host_cache.insert(raw_host, Some(idx));
        idx
    };
    let entry = &mut acc.domains[idx];
    entry.count += 1;
    if is_err {
        entry.error_count += 1;
    }
}

fn record_app_facet<'a>(acc: &mut AppFacetAcc<'a>, flow: &'a Flow, is_err: bool) {
    let raw_client = flow.client_ip.as_str();
    if raw_client.is_empty() {
        return;
    }
    let (idx, bare_loopback) = if let Some(cached) = acc.raw_app_cache.get(raw_client) {
        let Some(pair) = *cached else {
            return;
        };
        pair
    } else {
        let Some((label, token)) = extract_client_app_facet(raw_client) else {
            acc.raw_app_cache.insert(raw_client, None);
            return;
        };
        let trimmed = raw_client.trim();
        let bare_loopback = is_bare_loopback_ip(trimmed);
        let initial_kind = if trimmed.starts_with("中继 ") {
            FacetKind::Relay
        } else if extract_enclosed_proc(trimmed).is_some() {
            FacetKind::App
        } else {
            FacetKind::Desktop
        };
        let key = token.to_ascii_lowercase();
        let idx = if let Some(&existing_idx) = acc.idx_by_token.get(&key) {
            existing_idx
        } else {
            let new_idx = acc.apps.len();
            let has_os_hint = label.contains(" · ");
            acc.apps.push(FacetEntry {
                label,
                token,
                kind: initial_kind,
                count: 0,
                error_count: 0,
            });
            acc.probes.push(AppProbeState {
                has_os_hint,
                last_probed_ua: None,
            });
            acc.idx_by_token.insert(key, new_idx);
            new_idx
        };
        acc.raw_app_cache
            .insert(raw_client, Some((idx, bare_loopback)));
        (idx, bare_loopback)
    };
    let entry = &mut acc.apps[idx];
    update_app_facet_probe(
        entry,
        &mut acc.probes[idx],
        bare_loopback,
        &flow.request_headers,
    );
    entry.count += 1;
    if is_err {
        entry.error_count += 1;
    }
}

fn sort_and_truncate_facets(mut items: Vec<FacetEntry>, cap: usize) -> Vec<FacetEntry> {
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.token.cmp(&b.token)));
    items.truncate(cap);
    items
}

impl SessionFacets {
    pub fn from_flows<'a>(flows: impl IntoIterator<Item = &'a Flow>) -> Self {
        const FACET_CAP: usize = 64;
        let mut domain_acc = DomainFacetAcc::default();
        let mut app_acc = AppFacetAcc::default();
        for flow in flows {
            if flow.is_marker() {
                continue;
            }
            let is_err = flow.is_failed() || flow.status.is_some_and(|code| code >= 400);
            record_domain_facet(&mut domain_acc, flow.host.as_str(), is_err);
            record_app_facet(&mut app_acc, flow, is_err);
        }
        Self {
            domains: sort_and_truncate_facets(domain_acc.domains, FACET_CAP),
            apps: sort_and_truncate_facets(app_acc.apps, FACET_CAP),
        }
    }
}

/// First 8 hex characters of a share id. The list badge and the source label use it.
pub fn relay_short(id: &str) -> String {
    id.chars()
        .filter(|ch| ch.is_ascii_hexdigit())
        .take(8)
        .collect()
}

/// Stored on `client_ip` so search and the app facet can see which share a row came from.
pub fn relay_label(id: &str) -> String {
    format!("中继 {}", relay_short(id))
}

/// Formats a client/source label for display in the requested UI language.
pub fn format_client_label(raw: &str, lang: crate::i18n::Lang) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    if lang == crate::i18n::Lang::En
        && let Some(short) = trimmed.strip_prefix("中继 ")
    {
        return format!("Relay {short}");
    }
    trimmed.to_string()
}

pub fn is_bare_loopback_ip(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed == "[::1]"
        || trimmed.eq_ignore_ascii_case("localhost")
}

fn request_user_agent(request_headers: &[(String, String)]) -> &str {
    request_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

pub fn infer_client_os_hint(ua: &str) -> Option<&'static str> {
    if ua.is_empty() {
        return None;
    }
    if contains_ascii_ignore_case(ua, "harmonyos") {
        return Some("HarmonyOS");
    }
    if contains_ascii_ignore_case(ua, "ipad") {
        return Some("iPadOS");
    }
    if contains_ascii_ignore_case(ua, "iphone") || contains_ascii_ignore_case(ua, "ipod") {
        return Some("iOS");
    }
    if contains_ascii_ignore_case(ua, "android") || contains_ascii_ignore_case(ua, "dalvik") {
        return Some("Android");
    }
    if contains_ascii_ignore_case(ua, "macintosh")
        || contains_ascii_ignore_case(ua, "mac os x")
        || contains_ascii_ignore_case(ua, "darwin/")
    {
        return Some("macOS");
    }
    if contains_ascii_ignore_case(ua, "windows nt")
        || contains_ascii_ignore_case(ua, "win64")
        || contains_ascii_ignore_case(ua, "win32")
    {
        return Some("Windows");
    }
    if contains_ascii_ignore_case(ua, "linux") {
        return Some("Linux");
    }
    None
}

pub fn strip_subprocess_suffix(raw: &str) -> &str {
    let mut name = raw.trim();
    if name.ends_with(')')
        && let Some(idx) = name.rfind(" Helper (")
    {
        let candidate = name[..idx].trim();
        if !candidate.is_empty() {
            return candidate;
        }
    }
    for suffix in [
        " Helper (Renderer)",
        " Helper (GPU)",
        " Helper (Plugin)",
        " Helper (Alerts)",
        " Helper (Networking)",
        " Helper",
        " Networking",
        " Web Content",
        " Graphics and Media",
        ".exe",
        ".EXE",
    ] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim();
            break;
        }
    }
    if name.is_empty() { raw.trim() } else { name }
}

pub fn is_mobile_user_agent(ua: &str) -> bool {
    if ua.is_empty() {
        return false;
    }
    contains_ascii_ignore_case(ua, "iphone")
        || contains_ascii_ignore_case(ua, "ipad")
        || contains_ascii_ignore_case(ua, "ipod")
        || contains_ascii_ignore_case(ua, "android")
        || contains_ascii_ignore_case(ua, "harmonyos")
        || contains_ascii_ignore_case(ua, "mobile")
        || contains_ascii_ignore_case(ua, "dalvik")
        || contains_ascii_ignore_case(ua, "okhttp")
        || contains_ascii_ignore_case(ua, "alamofire")
}

fn extract_enclosed_proc(raw: &str) -> Option<&str> {
    let rest = raw.strip_suffix(')')?;
    let idx = rest.find(" (").map(|i| i + 1).or_else(|| rest.find('('))?;
    let proc_part = rest[idx + 1..].trim();
    if proc_part.is_empty() {
        None
    } else {
        Some(proc_part)
    }
}

pub fn classify_client_facet_kind(
    client_ip: &str,
    request_headers: &[(String, String)],
) -> FacetKind {
    let raw = client_ip.trim();
    if raw.starts_with("中继 ") {
        return FacetKind::Relay;
    }
    if extract_enclosed_proc(raw).is_some() {
        return FacetKind::App;
    }
    if is_bare_loopback_ip(raw) {
        return FacetKind::Desktop;
    }
    let ua = request_user_agent(request_headers);
    if is_mobile_user_agent(ua) {
        FacetKind::Mobile
    } else {
        FacetKind::Desktop
    }
}

pub fn extract_client_app_facet(client_ip: &str) -> Option<(String, String)> {
    let raw = client_ip.trim();
    if raw.is_empty() || raw == "—" {
        return None;
    }
    let label = if let Some(proc_part) = extract_enclosed_proc(raw) {
        let proc_name = strip_subprocess_suffix(proc_part);
        if proc_name.is_empty() { raw } else { proc_name }
    } else {
        raw
    };
    let token = if label.as_bytes().iter().any(u8::is_ascii_whitespace) {
        let mut out = String::with_capacity(label.len());
        for part in label.split_whitespace() {
            if !out.is_empty() {
                out.push('_');
            }
            out.push_str(part);
        }
        out
    } else {
        label.to_string()
    };
    if token.is_empty() {
        None
    } else {
        Some((label.to_string(), token))
    }
}

impl Session {
    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn facets(&self) -> SessionFacets {
        self.facets_matching("")
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn facets_matching(&self, filter: &str) -> SessionFacets {
        if filter.trim().is_empty() {
            return SessionFacets::from_flows(&self.flows);
        }
        let matched = self.plan_filter(filter).finish();
        SessionFacets::from_flows(matched.iter().filter_map(|(id, _)| self.get(*id)))
    }

    #[cfg(test)]
    pub fn filtered_stats(&self, filter: &str) -> FilteredStats {
        super::filter::session_filtered_stats(self, filter)
    }
}
