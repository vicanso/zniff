#[allow(unused_imports)]
use super::*;

pub(crate) fn mono(content: impl IntoReactive<SharedString>) -> Text {
    text(content).font_family(move || theme().font_mono.clone().unwrap_or_else(|| "Menlo".into()))
}

pub(crate) fn list_status(status: Option<u16>, failed: bool) -> String {
    match status {
        Some(code) => code.to_string(),
        None if failed => "ERR".to_string(),
        None => "—".to_string(),
    }
}

pub(crate) fn list_status_for_row(row: &RowLine, lang: Lang) -> String {
    if row.is_marker {
        return String::new();
    }
    if row.tunnel_open {
        return t(lang, "隧道…", "TUNNEL…").to_string();
    }
    if row.tunnel_passthrough {
        return t(lang, "隧道", "TUNNEL").to_string();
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

pub(crate) struct CachedRow {
    pub(crate) rev: u64,
    pub(crate) prev: Option<SystemTime>,
    pub(crate) stamp: u64,
    pub(crate) line: Arc<RowLine>,
}

pub(crate) struct RowCache {
    pub(crate) lang: Lang,
    pub(crate) stamp: u64,
    pub(crate) rows: HashMap<u64, CachedRow>,
}

impl RowCache {
    pub(crate) fn new(lang: Lang) -> Self {
        Self {
            lang,
            stamp: 0,
            rows: HashMap::new(),
        }
    }
}

pub(crate) fn same_row_arcs(current: &[Arc<RowLine>], next: &[Arc<RowLine>]) -> bool {
    current.len() == next.len()
        && current
            .iter()
            .zip(next)
            .all(|(left, right)| Arc::ptr_eq(left, right))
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
        cache.rows.clear();
        cache.lang = lang;
    }
    cache.stamp = cache.stamp.wrapping_add(1);
    if cache.stamp == 0 {
        cache.rows.clear();
        cache.stamp = 1;
    }
    let stamp = cache.stamp;
    let mut lines = Vec::with_capacity(matched.len());
    for (id, previous) in matched {
        let Some(flow) = session.get(*id) else {
            continue;
        };
        if let Some(hit) = cache.rows.get_mut(id)
            && hit.rev == flow.rev
            && hit.prev == *previous
        {
            hit.stamp = stamp;
            lines.push(Arc::clone(&hit.line));
            continue;
        }
        let is_marker = flow.is_marker();
        let failed = !is_marker && flow.is_failed();
        let tunnel_passthrough = !is_marker && flow.is_tunnel_passthrough();
        let tunnel_open = tunnel_passthrough && flow.finished_at.is_none();
        let size_bytes = if is_marker {
            0
        } else if flow.protocol == session::Protocol::Tunnel {
            flow.transfer_bytes() as u64
        } else {
            flow.response_bytes
        };
        let gap_nanos = previous
            .and_then(|prev| flow.started.duration_since(prev).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let elapsed_nanos = if is_marker {
            None
        } else {
            flow.finished_at
                .and_then(|fin| fin.duration_since(flow.started).ok())
                .map(|duration| duration.as_nanos())
        };
        let line = Arc::new(RowLine {
            id: *id,
            method: flow.method.clone(),
            status: flow.status,
            time: if is_marker {
                present::format_clock(flow.started)
            } else {
                present::format_gap(*previous, flow.started)
            },
            gap_nanos,
            clock: present::format_clock(flow.started),
            elapsed: if is_marker {
                String::new()
            } else {
                present::format_elapsed(flow.started, flow.finished_at)
            },
            elapsed_nanos,
            elapsed_slow: !is_marker
                && flow.finished_at.is_some()
                && present::is_slow(flow.started, flow.finished_at, clock::now()),
            host: flow.host.clone(),
            client_ip: if is_marker {
                String::new()
            } else {
                session::format_client_label(&flow.client_ip, lang)
            },
            path: if is_marker {
                flow.path.clone()
            } else {
                list_path(&flow.path, flow.error.as_deref(), failed, lang)
            },
            host_path: if is_marker {
                flow.path.clone()
            } else {
                list_host_path(&flow.host, &flow.path, flow.error.as_deref(), failed, lang)
            },
            url: if is_marker {
                flow.path.clone()
            } else {
                list_url(&flow.url, &flow.path, flow.error.as_deref(), failed, lang)
            },
            comment: flow.comment.clone(),
            protocol: flow.protocol.label_in(lang).to_string(),
            size: if is_marker {
                String::new()
            } else {
                format_bytes(size_bytes as usize)
            },
            size_bytes,
            failed,
            tunnel_passthrough,
            tunnel_open,
            pinned: flow.pinned,
            is_marker,
            rule_marker: rule_marker_for_flow(&flow.rule_hits, &flow.rule_hit),
            rule_summary: rule_hover_summary(&flow.rule_hits, &flow.rule_hit),
            relay_short: flow
                .relay_source
                .as_deref()
                .map(session::relay_short)
                .unwrap_or_default(),
        });
        cache.rows.insert(
            *id,
            CachedRow {
                rev: flow.rev,
                prev: *previous,
                stamp,
                line: Arc::clone(&line),
            },
        );
        lines.push(line);
    }
    if cache.rows.len() > lines.len() {
        cache.rows.retain(|_, row| row.stamp == stamp);
    }
    if let Some(sort) = sort {
        if sort.column != ListColumn::Id {
            lines.retain(|row| !row.is_marker);
        }
        sort_row_lines(&mut lines, sort, path_display);
    }
    lines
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
