#[allow(unused_imports)]
use super::*;

pub(crate) fn list_status(status: Option<u16>, failed: bool) -> SharedString {
    match status {
        Some(200) => SharedString::new_static("200"),
        Some(201) => SharedString::new_static("201"),
        Some(202) => SharedString::new_static("202"),
        Some(204) => SharedString::new_static("204"),
        Some(206) => SharedString::new_static("206"),
        Some(301) => SharedString::new_static("301"),
        Some(302) => SharedString::new_static("302"),
        Some(304) => SharedString::new_static("304"),
        Some(307) => SharedString::new_static("307"),
        Some(308) => SharedString::new_static("308"),
        Some(400) => SharedString::new_static("400"),
        Some(401) => SharedString::new_static("401"),
        Some(403) => SharedString::new_static("403"),
        Some(404) => SharedString::new_static("404"),
        Some(409) => SharedString::new_static("409"),
        Some(422) => SharedString::new_static("422"),
        Some(429) => SharedString::new_static("429"),
        Some(500) => SharedString::new_static("500"),
        Some(502) => SharedString::new_static("502"),
        Some(503) => SharedString::new_static("503"),
        Some(504) => SharedString::new_static("504"),
        Some(code) => SharedString::from(code.to_string()),
        None if failed => SharedString::new_static("ERR"),
        None => SharedString::new_static("—"),
    }
}

pub(crate) fn list_status_for_row(row: &RowLine, lang: Lang) -> SharedString {
    if row.is_marker {
        return SharedString::new_static("");
    }
    if row.tunnel_open {
        return SharedString::new_static(t(lang, "隧道…", "TUNNEL…"));
    }
    if row.tunnel_passthrough {
        return SharedString::new_static(t(lang, "隧道", "TUNNEL"));
    }
    if let Some(code) = row.grpc_status {
        return SharedString::from(format!("gRPC {code}"));
    }
    list_status(row.status, row.failed)
}

fn format_failed_endpoint(endpoint: &str, error: Option<&str>, lang: Lang) -> String {
    let reason = localize_error(lang, error.unwrap_or(""));
    let reason = reason.trim();
    if endpoint.is_empty() {
        reason.to_string()
    } else if reason.is_empty() {
        endpoint.to_string()
    } else {
        format!("{endpoint} · {reason}")
    }
}

pub(crate) fn list_path(path: &str, error: Option<&str>, failed: bool, lang: Lang) -> String {
    let clean_path = path.split('?').next().unwrap_or(path);
    if failed {
        format_failed_endpoint(clean_path, error, lang)
    } else {
        clean_path.to_string()
    }
}

pub(crate) fn list_host_path(
    host: &str,
    path: &str,
    error: Option<&str>,
    failed: bool,
    lang: Lang,
) -> String {
    let clean_path = path.split('?').next().unwrap_or(path);
    let endpoint = if host.is_empty() {
        clean_path.to_string()
    } else if clean_path.is_empty() {
        host.to_string()
    } else if clean_path.starts_with('/') || clean_path.starts_with(':') {
        format!("{host}{clean_path}")
    } else if clean_path == host || clean_path.starts_with(&format!("{host}:")) {
        clean_path.to_string()
    } else {
        format!("{host}/{clean_path}")
    };
    if failed {
        format_failed_endpoint(&endpoint, error, lang)
    } else {
        endpoint
    }
}

pub(crate) fn list_url(
    url: &str,
    path: &str,
    error: Option<&str>,
    failed: bool,
    lang: Lang,
) -> String {
    let endpoint = if url.is_empty() { path } else { url };
    if failed {
        format_failed_endpoint(endpoint, error, lang)
    } else {
        endpoint.to_string()
    }
}

const FAST_MS_TABLE: [&str; 100] = [
    "0 ms", "1 ms", "2 ms", "3 ms", "4 ms", "5 ms", "6 ms", "7 ms", "8 ms", "9 ms", "10 ms",
    "11 ms", "12 ms", "13 ms", "14 ms", "15 ms", "16 ms", "17 ms", "18 ms", "19 ms", "20 ms",
    "21 ms", "22 ms", "23 ms", "24 ms", "25 ms", "26 ms", "27 ms", "28 ms", "29 ms", "30 ms",
    "31 ms", "32 ms", "33 ms", "34 ms", "35 ms", "36 ms", "37 ms", "38 ms", "39 ms", "40 ms",
    "41 ms", "42 ms", "43 ms", "44 ms", "45 ms", "46 ms", "47 ms", "48 ms", "49 ms", "50 ms",
    "51 ms", "52 ms", "53 ms", "54 ms", "55 ms", "56 ms", "57 ms", "58 ms", "59 ms", "60 ms",
    "61 ms", "62 ms", "63 ms", "64 ms", "65 ms", "66 ms", "67 ms", "68 ms", "69 ms", "70 ms",
    "71 ms", "72 ms", "73 ms", "74 ms", "75 ms", "76 ms", "77 ms", "78 ms", "79 ms", "80 ms",
    "81 ms", "82 ms", "83 ms", "84 ms", "85 ms", "86 ms", "87 ms", "88 ms", "89 ms", "90 ms",
    "91 ms", "92 ms", "93 ms", "94 ms", "95 ms", "96 ms", "97 ms", "98 ms", "99 ms",
];

#[inline(always)]
fn static_method_str(method: &str) -> SharedString {
    match method {
        "GET" => SharedString::new_static("GET"),
        "POST" => SharedString::new_static("POST"),
        "PUT" => SharedString::new_static("PUT"),
        "DELETE" => SharedString::new_static("DELETE"),
        "PATCH" => SharedString::new_static("PATCH"),
        "OPTIONS" => SharedString::new_static("OPTIONS"),
        "HEAD" => SharedString::new_static("HEAD"),
        "CONNECT" => SharedString::new_static("CONNECT"),
        "MARK" => SharedString::new_static("MARK"),
        "TCP" => SharedString::new_static("TCP"),
        "TLS" => SharedString::new_static("TLS"),
        _ => SharedString::from(method.to_owned()),
    }
}

#[inline(always)]
fn format_ms_or<F>(ns: u128, fallback: F) -> SharedString
where
    F: FnOnce() -> String,
{
    let ms = ns / 1_000_000;
    if ms < 100 {
        SharedString::new_static(FAST_MS_TABLE[ms as usize])
    } else {
        SharedString::from(fallback())
    }
}

#[derive(Default)]
struct RowInterner {
    hosts: rustc_hash::FxHashMap<String, SharedString>,
    clients: rustc_hash::FxHashMap<String, SharedString>,
    endpoints: rustc_hash::FxHashMap<String, SharedString>,
    host_paths: rustc_hash::FxHashMap<(usize, usize), SharedString>,
    sizes: rustc_hash::FxHashMap<u64, SharedString>,
    scratch: String,
}

impl RowInterner {
    fn clear(&mut self) {
        self.hosts.clear();
        self.clients.clear();
        self.endpoints.clear();
        self.host_paths.clear();
        self.sizes.clear();
    }

    #[inline(always)]
    fn intern(
        map: &mut rustc_hash::FxHashMap<String, SharedString>,
        cap: usize,
        value: &str,
    ) -> SharedString {
        Self::intern_tracked(map, cap, value).0
    }

    #[inline(always)]
    fn intern_tracked(
        map: &mut rustc_hash::FxHashMap<String, SharedString>,
        cap: usize,
        value: &str,
    ) -> (SharedString, bool) {
        if value.is_empty() {
            return (SharedString::new_static(""), true);
        }
        if let Some(hit) = map.get(value) {
            return (hit.clone(), true);
        }
        let shared = SharedString::from(value.to_owned());
        if map.len() < cap {
            map.insert(value.to_owned(), shared.clone());
            (shared, true)
        } else {
            (shared, false)
        }
    }

    #[inline(always)]
    fn host_tracked(&mut self, value: &str) -> (SharedString, bool) {
        Self::intern_tracked(&mut self.hosts, 512, value)
    }

    #[inline(always)]
    fn client(&mut self, raw: &str, lang: Lang) -> SharedString {
        if raw.is_empty() {
            return SharedString::new_static("—");
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return SharedString::new_static("—");
        }
        if let Some(hit) = self.clients.get(trimmed) {
            return hit.clone();
        }
        let label = session::format_client_label(trimmed, lang);
        let shared = SharedString::from(label);
        if self.clients.len() < 256 {
            self.clients.insert(trimmed.to_owned(), shared.clone());
        }
        shared
    }

    #[inline(always)]
    fn endpoint(&mut self, value: &str) -> SharedString {
        Self::intern(&mut self.endpoints, 4096, value)
    }

    #[inline(always)]
    fn endpoint_tracked(&mut self, value: &str) -> (SharedString, bool) {
        Self::intern_tracked(&mut self.endpoints, 4096, value)
    }

    #[inline(always)]
    fn join_host_path(
        &mut self,
        host: &SharedString,
        host_pinned: bool,
        path: &SharedString,
        path_pinned: bool,
    ) -> SharedString {
        if host_pinned && path_pinned {
            let key = (host.as_ptr() as usize, path.as_ptr() as usize);
            if let Some(hit) = self.host_paths.get(&key) {
                return hit.clone();
            }
            self.scratch.clear();
            self.scratch.push_str(host.as_str());
            self.scratch.push_str(path.as_str());
            let shared = SharedString::from(self.scratch.clone());
            if self.host_paths.len() < 4096 {
                self.host_paths.insert(key, shared.clone());
            }
            return shared;
        }
        self.scratch.clear();
        self.scratch.push_str(host.as_str());
        self.scratch.push_str(path.as_str());
        Self::intern(&mut self.endpoints, 4096, &self.scratch)
    }

    #[inline(always)]
    fn size(&mut self, bytes: u64) -> SharedString {
        if bytes == 0 {
            return SharedString::new_static("0 B");
        }
        if let Some(hit) = self.sizes.get(&bytes) {
            return hit.clone();
        }
        let shared = SharedString::from(format_bytes(bytes as usize));
        if self.sizes.len() < 512 {
            self.sizes.insert(bytes, shared.clone());
        }
        shared
    }
}

pub(crate) struct CachedRow {
    pub(crate) rev: u64,
    pub(crate) prev: Option<SystemTime>,
    pub(crate) stamp: u64,
    pub(crate) line: Arc<RowLine>,
}

pub(crate) struct RowCache {
    pub(crate) lang: Lang,
    pub(crate) stamp: u64,
    fallback_rows: rustc_hash::FxHashMap<u64, CachedRow>,
    interner: RowInterner,
    prefix_epoch: u64,
    prefix_path_display: Option<EffectivePathDisplay>,
    sorted_keys: Vec<(u64, Option<SystemTime>)>,
    sorted_revs: Vec<u64>,
    sorted_lines: Vec<Arc<RowLine>>,
}

impl RowCache {
    pub(crate) fn new(lang: Lang) -> Self {
        Self {
            lang,
            stamp: 0,
            fallback_rows: rustc_hash::FxHashMap::default(),
            interner: RowInterner::default(),
            prefix_epoch: 0,
            prefix_path_display: None,
            sorted_keys: Vec::new(),
            sorted_revs: Vec::new(),
            sorted_lines: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.fallback_rows.clear();
        self.sorted_keys.clear();
        self.sorted_revs.clear();
        self.sorted_lines.clear();
        self.prefix_epoch = 0;
    }
}

pub(crate) fn same_row_arcs(current: &[Arc<RowLine>], next: &[Arc<RowLine>]) -> bool {
    current.len() == next.len()
        && current
            .iter()
            .zip(next)
            .all(|(left, right)| Arc::ptr_eq(left, right))
}

pub(super) struct FlowCursor<'a> {
    first: &'a [session::Flow],
    second: &'a [session::Flow],
    idx: usize,
}

impl<'a> FlowCursor<'a> {
    #[inline(always)]
    pub(super) fn new(session: &'a session::Session) -> Self {
        let (first, second) = session.as_slices();
        Self {
            first,
            second,
            idx: 0,
        }
    }

    #[inline(always)]
    fn flow_at(&self, global_idx: usize) -> Option<&'a session::Flow> {
        if global_idx < self.first.len() {
            Some(&self.first[global_idx])
        } else {
            self.second.get(global_idx - self.first.len())
        }
    }

    #[inline(always)]
    pub(super) fn next_flow(&mut self, id: u64) -> Option<&'a session::Flow> {
        for _ in 0..8 {
            let flow = self.flow_at(self.idx)?;
            if flow.id == id {
                self.idx += 1;
                return Some(flow);
            }
            if flow.id > id {
                return None;
            }
            self.idx += 1;
        }
        self.seek_sparse(id)
    }

    #[cold]
    fn seek_sparse(&mut self, id: u64) -> Option<&'a session::Flow> {
        if self.idx < self.first.len() {
            let rem = &self.first[self.idx..];
            if rem.last().is_some_and(|flow| flow.id >= id) {
                let rel = rem.partition_point(|flow| flow.id < id);
                self.idx += rel;
                let flow = self.first.get(self.idx)?;
                if flow.id == id {
                    self.idx += 1;
                    return Some(flow);
                }
                return None;
            }
            self.idx = self.first.len();
        }
        let offset = self.idx.saturating_sub(self.first.len());
        let rem = self.second.get(offset..)?;
        let rel = rem.partition_point(|flow| flow.id < id);
        self.idx = self.first.len() + offset + rel;
        let flow = self.second.get(offset + rel)?;
        if flow.id == id {
            self.idx += 1;
            Some(flow)
        } else {
            None
        }
    }
}

#[inline(always)]
fn build_row_endpoints(
    flow: &session::Flow,
    is_marker: bool,
    failed: bool,
    lang: Lang,
    interner: &mut RowInterner,
) -> (SharedString, SharedString, SharedString, SharedString) {
    let (host_shared, host_pinned) = interner.host_tracked(&flow.host);
    let clean_path = match memchr::memchr(b'?', flow.path.as_bytes()) {
        Some(idx) => &flow.path[..idx],
        None => &flow.path,
    };
    let (path_str, path_pinned) = if is_marker {
        (interner.endpoint(&flow.path), false)
    } else if failed {
        (
            SharedString::from(list_path(&flow.path, flow.error.as_deref(), true, lang)),
            false,
        )
    } else {
        interner.endpoint_tracked(clean_path)
    };
    let host_path_str = if is_marker {
        path_str.clone()
    } else if !failed
        && !flow.host.is_empty()
        && (clean_path.starts_with('/') || clean_path.starts_with(':'))
    {
        interner.join_host_path(&host_shared, host_pinned, &path_str, path_pinned)
    } else {
        let formatted = list_host_path(&flow.host, &flow.path, flow.error.as_deref(), failed, lang);
        interner.endpoint(&formatted)
    };
    let url_str = if is_marker {
        path_str.clone()
    } else if failed {
        SharedString::from(list_url(
            &flow.url,
            &flow.path,
            flow.error.as_deref(),
            true,
            lang,
        ))
    } else {
        let raw = if flow.url.is_empty() {
            flow.path.as_str()
        } else {
            flow.url.as_str()
        };
        if raw == clean_path {
            path_str.clone()
        } else {
            interner.endpoint(raw)
        }
    };
    (host_shared, path_str, host_path_str, url_str)
}

#[inline(always)]
fn build_row_line(
    id: u64,
    flow: &session::Flow,
    previous: Option<SystemTime>,
    lang: Lang,
    interner: &mut RowInterner,
) -> Arc<RowLine> {
    let is_marker = flow.is_marker();
    let failed = !is_marker && flow.is_failed();
    let tunnel_passthrough = !is_marker && flow.is_tunnel_passthrough();
    let tunnel_open = tunnel_passthrough && flow.finished_at.is_none();
    let size_bytes = if is_marker {
        0
    } else if flow.protocol == session::Protocol::Tunnel {
        flow.transfer_bytes() as u64
    } else {
        flow.res_bytes() as u64
    };
    let gap_ns = previous
        .and_then(|prev| flow.started.duration_since(prev).ok())
        .map(|duration| duration.as_nanos());
    let gap_nanos = gap_ns.unwrap_or(0);
    let time = if is_marker {
        SharedString::from(present::format_clock(flow.started))
    } else if let Some(ns) = gap_ns {
        format_ms_or(ns, || present::format_gap(previous, flow.started))
    } else {
        SharedString::new_static("0 ms")
    };
    let elapsed_nanos = if is_marker {
        None
    } else {
        flow.finished_at
            .and_then(|fin| fin.duration_since(flow.started).ok())
            .map(|duration| duration.as_nanos())
    };
    let elapsed = if is_marker {
        SharedString::new_static("")
    } else if let Some(ns) = elapsed_nanos {
        format_ms_or(ns, || {
            present::format_elapsed(flow.started, flow.finished_at)
        })
    } else {
        SharedString::new_static("—")
    };
    let slow_threshold = session::SLOW_AFTER.as_nanos();
    let (host, path, host_path, url) = build_row_endpoints(flow, is_marker, failed, lang, interner);
    let (rule_marker, rule_summary) = if flow.rule_hits.is_empty() && flow.rule_hit.is_empty() {
        (String::new(), String::new())
    } else {
        (
            rule_marker_for_flow(&flow.rule_hits, &flow.rule_hit),
            rule_hover_summary(&flow.rule_hits, &flow.rule_hit),
        )
    };
    Arc::new(RowLine {
        id,
        id_str: if is_marker {
            SharedString::new_static("—")
        } else {
            SharedString::from(id.to_string())
        },
        method: static_method_str(&flow.method),
        status: flow.status,
        grpc_status: if is_marker {
            None
        } else {
            zniff_core::grpc::grpc_status(flow)
        },
        grpc_message: if is_marker {
            None
        } else {
            zniff_core::grpc::grpc_message(flow)
        },
        time,
        gap_nanos,
        clock: SharedString::new_static(""),
        clock_at: Some(flow.started),
        elapsed,
        elapsed_nanos,
        elapsed_slow: !is_marker && elapsed_nanos.is_some_and(|ns| ns >= slow_threshold),
        host,
        client_ip: if is_marker {
            SharedString::new_static("")
        } else {
            interner.client(&flow.client_ip, lang)
        },
        path,
        host_path,
        url,
        comment: flow.comment.clone(),
        protocol: SharedString::new_static(flow.protocol.label_in(lang)),
        size: if is_marker {
            SharedString::new_static("")
        } else {
            interner.size(size_bytes)
        },
        size_bytes,
        failed,
        tunnel_passthrough,
        tunnel_open,
        pinned: flow.pinned,
        color: flow.flow_color(),
        is_marker,
        rule_marker,
        rule_summary,
        relay_short: flow
            .relay_source()
            .map(session::relay_short)
            .unwrap_or_default(),
    })
}

fn find_sorted_cached(
    keys: &[(u64, Option<SystemTime>)],
    revs: &[u64],
    lines: &[Arc<RowLine>],
    idx: &mut usize,
    id: u64,
    previous: Option<SystemTime>,
    rev: u64,
) -> Option<Arc<RowLine>> {
    let len = keys.len();
    if *idx >= len {
        return None;
    }
    let mut cur_id = keys[*idx].0;
    if cur_id < id {
        let mut hops = 0usize;
        while *idx + 1 < len && cur_id < id && hops < 8 {
            *idx += 1;
            cur_id = keys[*idx].0;
            hops += 1;
        }
        if cur_id < id {
            *idx += keys[*idx..].partition_point(|&(k, _)| k < id);
            cur_id = keys.get(*idx).map_or(u64::MAX, |&(k, _)| k);
        }
    }
    if cur_id == id && keys[*idx].1 == previous && revs[*idx] == rev {
        let line = Arc::clone(&lines[*idx]);
        *idx += 1;
        Some(line)
    } else {
        None
    }
}

fn project_monotonic_tail(
    session: &session::Session,
    matched: &[(u64, Option<SystemTime>)],
    safe_prefix: usize,
    lang: Lang,
    cache: &mut RowCache,
) -> Option<Vec<Arc<RowLine>>> {
    let tail = &matched[safe_prefix..];
    let mut tail_keys = Vec::with_capacity(tail.len());
    let mut tail_revs = Vec::with_capacity(tail.len());
    let mut tail_lines = Vec::with_capacity(tail.len());
    let mut prev_id = cache.sorted_keys[safe_prefix - 1].0;
    let mut old_idx = safe_prefix;
    for &(id, previous) in tail {
        if id <= prev_id {
            return None;
        }
        prev_id = id;
        let flow = session.get(id)?;
        let line = find_sorted_cached(
            &cache.sorted_keys,
            &cache.sorted_revs,
            &cache.sorted_lines,
            &mut old_idx,
            id,
            previous,
            flow.rev,
        )
        .unwrap_or_else(|| build_row_line(id, flow, previous, lang, &mut cache.interner));
        tail_keys.push((id, previous));
        tail_revs.push(flow.rev);
        tail_lines.push(line);
    }
    let mut lines = Vec::with_capacity(matched.len());
    lines.extend_from_slice(&cache.sorted_lines[..safe_prefix]);
    lines.extend_from_slice(&tail_lines);
    cache.sorted_keys.truncate(safe_prefix);
    cache.sorted_keys.extend(tail_keys);
    cache.sorted_revs.truncate(safe_prefix);
    cache.sorted_revs.extend(tail_revs);
    cache.sorted_lines.truncate(safe_prefix);
    cache.sorted_lines.extend(tail_lines);
    Some(lines)
}

fn project_monotonic(
    session: &session::Session,
    matched: &[(u64, Option<SystemTime>)],
    lang: Lang,
    session_epoch: u64,
    path_display: EffectivePathDisplay,
    cache: &mut RowCache,
) -> Result<Vec<Arc<RowLine>>, ()> {
    let mut cursor = FlowCursor::new(session);
    let mut new_keys = Vec::with_capacity(matched.len());
    let mut new_revs = Vec::with_capacity(matched.len());
    let mut new_lines = Vec::with_capacity(matched.len());
    let mut old_idx = 0usize;
    let mut prev_id = None::<u64>;
    for &(id, previous) in matched {
        if prev_id.is_some_and(|prev| id <= prev) {
            return Err(());
        }
        prev_id = Some(id);
        let Some(flow) = cursor.next_flow(id) else {
            continue;
        };
        let line = find_sorted_cached(
            &cache.sorted_keys,
            &cache.sorted_revs,
            &cache.sorted_lines,
            &mut old_idx,
            id,
            previous,
            flow.rev,
        )
        .unwrap_or_else(|| build_row_line(id, flow, previous, lang, &mut cache.interner));
        new_keys.push((id, previous));
        new_revs.push(flow.rev);
        new_lines.push(line);
    }
    cache.fallback_rows.clear();
    let lines = new_lines.clone();
    if new_lines.len() == matched.len() {
        cache.prefix_epoch = session_epoch;
        cache.prefix_path_display = Some(path_display);
        cache.sorted_keys = new_keys;
        cache.sorted_revs = new_revs;
        cache.sorted_lines = new_lines;
    } else {
        cache.sorted_keys.clear();
        cache.sorted_revs.clear();
        cache.sorted_lines.clear();
        cache.prefix_epoch = 0;
    }
    Ok(lines)
}

fn project_rows_fallback(
    session: &session::Session,
    matched: &[(u64, Option<SystemTime>)],
    lang: Lang,
    sort: Option<ListSort>,
    path_display: EffectivePathDisplay,
    stamp: u64,
    cache: &mut RowCache,
) -> Vec<Arc<RowLine>> {
    if !session.is_prefix_cacheable() {
        cache.sorted_keys.clear();
        cache.sorted_revs.clear();
        cache.sorted_lines.clear();
        cache.prefix_epoch = 0;
    }
    if matched.len() > cache.fallback_rows.len() {
        cache
            .fallback_rows
            .reserve(matched.len() - cache.fallback_rows.len());
    }
    let mut lines = Vec::with_capacity(matched.len());
    for &(id, previous) in matched {
        let Some(flow) = session.get(id) else {
            continue;
        };
        if let Some(hit) = cache.fallback_rows.get_mut(&id)
            && hit.rev == flow.rev
            && hit.prev == previous
        {
            hit.stamp = stamp;
            lines.push(Arc::clone(&hit.line));
            continue;
        }
        let reused_sorted = cache
            .sorted_keys
            .binary_search_by_key(&id, |&(k, _)| k)
            .ok()
            .filter(|&pos| {
                cache.sorted_keys[pos].1 == previous && cache.sorted_revs[pos] == flow.rev
            })
            .map(|pos| Arc::clone(&cache.sorted_lines[pos]));
        let line = reused_sorted
            .unwrap_or_else(|| build_row_line(id, flow, previous, lang, &mut cache.interner));
        cache.fallback_rows.insert(
            id,
            CachedRow {
                rev: flow.rev,
                prev: previous,
                stamp,
                line: Arc::clone(&line),
            },
        );
        lines.push(line);
    }
    if cache.fallback_rows.len() > lines.len() {
        cache.fallback_rows.retain(|_, row| row.stamp == stamp);
    }
    if let Some(sort) = sort {
        if sort.column != ListColumn::Id {
            lines.retain(|row| !row.is_marker);
        }
        sort_row_lines(&mut lines, sort, path_display);
    }
    lines
}

pub(crate) fn project_rows(
    session: &session::Session,
    matched: &[(u64, Option<SystemTime>)],
    lang: Lang,
    sort: Option<ListSort>,
    path_display: EffectivePathDisplay,
    cache: &mut RowCache,
) -> Vec<Arc<RowLine>> {
    if cache.lang != lang {
        cache.clear();
        cache.interner.clear();
        cache.lang = lang;
    }
    cache.stamp = cache.stamp.wrapping_add(1);
    if cache.stamp == 0 {
        cache.fallback_rows.clear();
        cache.stamp = 1;
    }
    let stamp = cache.stamp;
    let session_epoch = session.prefix_epoch();
    if sort.is_none() && session.is_prefix_cacheable() {
        if cache.prefix_epoch == session_epoch
            && cache.prefix_path_display == Some(path_display)
            && cache.sorted_keys.len() >= 64
            && matched.len() >= cache.sorted_keys.len()
        {
            let safe_prefix = cache.sorted_keys.len() - 8;
            if matched[..safe_prefix] == cache.sorted_keys[..safe_prefix]
                && let Some(lines) =
                    project_monotonic_tail(session, matched, safe_prefix, lang, cache)
            {
                return lines;
            }
        }
        if let Ok(lines) =
            project_monotonic(session, matched, lang, session_epoch, path_display, cache)
        {
            return lines;
        }
    }
    project_rows_fallback(session, matched, lang, sort, path_display, stamp, cache)
}

pub(crate) fn sort_row_lines<T: std::borrow::Borrow<RowLine>>(
    rows: &mut [T],
    sort: ListSort,
    path_display: EffectivePathDisplay,
) {
    rows.sort_by(|a, b| {
        let a = a.borrow();
        let b = b.borrow();
        let primary = match sort.column {
            ListColumn::Id => a.id.cmp(&b.id),
            ListColumn::Method => cmp_ignore_ascii_case(&a.method, &b.method),
            ListColumn::Path => cmp_ignore_ascii_case(
                row_target_text(a, path_display),
                row_target_text(b, path_display),
            ),
            ListColumn::Status => status_sort_rank(a).cmp(&status_sort_rank(b)),
            ListColumn::Gap => a.gap_nanos.cmp(&b.gap_nanos),
            ListColumn::Elapsed => match (a.elapsed_nanos, b.elapsed_nanos) {
                (Some(da), Some(db)) => da.cmp(&db),
                (Some(_), None) => return std::cmp::Ordering::Less,
                (None, Some(_)) => return std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            },
            ListColumn::Size => a.size_bytes.cmp(&b.size_bytes),
            ListColumn::Protocol => cmp_ignore_ascii_case(&a.protocol, &b.protocol),
            ListColumn::Host => cmp_ignore_ascii_case(&a.host, &b.host),
            ListColumn::ClientIp => match (a.client_ip == "—", b.client_ip == "—") {
                (false, false) => cmp_ignore_ascii_case(&a.client_ip, &b.client_ip),
                (false, true) => return std::cmp::Ordering::Less,
                (true, false) => return std::cmp::Ordering::Greater,
                (true, true) => std::cmp::Ordering::Equal,
            },
        };
        let ordered = if sort.desc {
            primary.reverse()
        } else {
            primary
        };
        ordered.then_with(|| a.id.cmp(&b.id))
    });
}

pub(crate) fn cmp_ignore_ascii_case(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
        .then_with(|| a.cmp(b))
}

pub(crate) fn status_sort_rank(row: &RowLine) -> (u8, u16) {
    match (row.status, row.failed, row.tunnel_passthrough) {
        (Some(code), _, _) => (0, code),
        (None, true, _) => (1, u16::MAX),
        (None, false, true) => (2, u16::MAX),
        (None, false, false) => (3, u16::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_http(session: &mut session::Session, host: &str, path: &str) -> u64 {
        session.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: host.into(),
            path: path.into(),
            url: format!("http://{host}{path}"),
            request_headers: Vec::new(),
        })
    }

    #[test]
    fn row_projection_uses_res_bytes_fallback_for_inline_spilled_wire_and_tunnel() {
        let mut session = session::Session::with_spill_limits(
            64,
            1024 * 1024,
            2,
            std::time::Duration::from_secs(60),
        );

        // 1. Inline synthetic/imported response without wire response_bytes still reports body size.
        let inline_id = open_http(&mut session, "api.vicanso.dev", "/api/map-target");
        let inline_payload = br#"{"mock":true,"source":"map-local","n":42}"#;
        assert_eq!(inline_payload.len(), 41);
        session.set_response(inline_id, 202, Vec::new(), None);
        session.append_body(inline_id, session::Direction::Response, inline_payload);
        session.mark_finished(inline_id);
        assert_eq!(session.get(inline_id).unwrap().response_bytes, 0);

        // 2. Spilled response without wire response_bytes still reports spilled payload size.
        let spilled_id = open_http(&mut session, "static.vicanso.dev", "/assets/app.js");
        let spilled_payload = vec![b'x'; 2048];
        session.set_response(spilled_id, 200, Vec::new(), None);
        session.append_body(spilled_id, session::Direction::Response, &spilled_payload);
        session.mark_finished(spilled_id);
        let spilled_flow = session.get(spilled_id).unwrap();
        assert_eq!(spilled_flow.response_bytes, 0);
        assert!(spilled_flow.response_body.is_empty());
        assert!(spilled_flow.response_spill.is_some());

        // 3. Compressed HTTP response with wire response_bytes preserves wire size over decoded len.
        let wire_id = open_http(&mut session, "api.vicanso.dev", "/api/gzip");
        session.set_response(wire_id, 200, Vec::new(), None);
        session.add_transfer(wire_id, session::Direction::Response, 200);
        session.append_body(wire_id, session::Direction::Response, &vec![b'a'; 1000]);
        session.mark_finished(wire_id);

        // 4. Tunnel uses bidirectional transfer_bytes().
        let tunnel_id = session.open(session::FlowDraft {
            protocol: session::Protocol::Tunnel,
            method: "TCP".into(),
            host: "tcp.vicanso.dev".into(),
            path: "tcp.vicanso.dev:9000".into(),
            url: "tcp://tcp.vicanso.dev:9000".into(),
            request_headers: Vec::new(),
        });
        session.add_transfer(tunnel_id, session::Direction::Request, 5200);
        session.add_transfer(tunnel_id, session::Direction::Response, 5400);
        session.mark_finished(tunnel_id);

        // 5. Marker always reports 0 size and empty text.
        let marker_id = session.add_marker("checkpoint");

        let matched = vec![
            (inline_id, None),
            (spilled_id, None),
            (wire_id, None),
            (tunnel_id, None),
            (marker_id, None),
        ];
        let mut cache = RowCache::new(Lang::Zh);
        let rows = project_rows(
            &session,
            &matched,
            Lang::Zh,
            None,
            EffectivePathDisplay::PathOnly,
            &mut cache,
        );
        assert_eq!(rows.len(), 5);

        assert_eq!(rows[0].id_str, rows[0].id.to_string().as_str());
        assert_eq!(rows[0].size_bytes, 41);
        assert_eq!(rows[0].size, "41 B");

        assert_eq!(rows[1].size_bytes, 2048);
        assert_eq!(rows[1].size, "2.0 KB");

        assert_eq!(rows[2].size_bytes, 200);
        assert_eq!(rows[2].size, "200 B");

        assert_eq!(rows[3].size_bytes, 10_600);
        assert_eq!(rows[3].size, "10.4 KB");

        assert_eq!(rows[4].id_str, "—");
        assert_eq!(rows[4].size_bytes, 0);
        assert!(rows[4].size.is_empty());
    }

    #[test]
    fn list_status_returns_static_shared_strings_for_common_codes_and_labels() {
        for code in [
            200_u16, 201, 202, 204, 206, 301, 302, 304, 307, 308, 400, 401, 403, 404, 409, 422,
            429, 500, 502, 503, 504,
        ] {
            let a = list_status(Some(code), false);
            let b = list_status(Some(code), false);
            assert_eq!(a.as_ptr(), b.as_ptr(), "status {code} should be static");
        }
        assert_eq!(
            list_status(None, false).as_ptr(),
            list_status(None, false).as_ptr()
        );
        assert_eq!(
            list_status(None, true).as_ptr(),
            list_status(None, true).as_ptr()
        );
        assert_eq!(list_status(Some(418), false), "418");
    }
}
