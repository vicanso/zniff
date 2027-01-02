use super::*;

/// Ask configured release mirror (falling back to GitHub Releases) for the latest release
/// plus any intermediate release notes between `version()` and the latest release,
/// also returning the latest release's `published_at` timestamp.
/// Blocking — call on a background thread.
pub fn check_with_skipped_meta() -> (UpdateCheck, Option<String>) {
    let mirror = effective_mirror_url();
    check_with_skipped_using_meta(mirror.as_deref(), LATEST_URL, LIST_URL)
}

#[cfg(test)]
pub(crate) fn check_with_skipped_using(
    mirror: Option<&str>,
    fallback_latest: &str,
    fallback_list: &str,
) -> UpdateCheck {
    check_with_skipped_using_meta(mirror, fallback_latest, fallback_list).0
}

fn check_with_skipped_using_meta(
    mirror: Option<&str>,
    fallback_latest: &str,
    fallback_list: &str,
) -> (UpdateCheck, Option<String>) {
    let (latest_ver, latest_notes, from_mirror, published_at) =
        match check_latest_with_bases(mirror, fallback_latest) {
            (UpdateCheck::Newer { version, notes }, from_mirror, published_at) => {
                (version, notes, from_mirror, published_at)
            }
            (other, _, published_at) => return (other, published_at),
        };
    let list_body = fetch_release_list(mirror.filter(|_| from_mirror), fallback_list);
    let notes = match list_body {
        Ok(list) => notes_through(&list, version(), &latest_ver, &latest_notes),
        Err(err) => {
            log::warn!("release list unavailable ({err}); showing latest notes only");
            latest_notes
        }
    };
    (
        UpdateCheck::Newer {
            version: latest_ver,
            notes,
        },
        published_at,
    )
}

fn check_latest_with_bases(
    mirror: Option<&str>,
    fallback_latest: &str,
) -> (UpdateCheck, bool, Option<String>) {
    if let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let base = m.trim_end_matches('/');
        for url in [
            format!("{base}/latest.json"),
            format!("{base}/releases/latest"),
        ] {
            match parse_latest_release(&url) {
                Ok((res, pub_at)) => return (res, true, pub_at),
                Err(err) => log::warn!("mirror update check failed at {url}: {err}"),
            }
        }
    }
    match parse_latest_release(fallback_latest) {
        Ok((res, pub_at)) => (res, false, pub_at),
        Err(err) => (UpdateCheck::Failed(err), false, None),
    }
}

fn parse_latest_release(url: &str) -> Result<(UpdateCheck, Option<String>), String> {
    let body = fetch_text(url, Some("application/vnd.github+json"))?;
    let Some(tag) = json_str_field(&body, "tag_name").filter(|t| !t.trim().is_empty()) else {
        return Err("no tag_name in response".into());
    };
    let notes = release_body(&body);
    let published_at = json_str_field(&body, "published_at")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let check = if is_newer(&tag, version()) {
        UpdateCheck::Newer {
            version: tag,
            notes,
        }
    } else {
        UpdateCheck::UpToDate
    };
    Ok((check, published_at))
}

fn fetch_release_list(mirror: Option<&str>, fallback_list: &str) -> Result<String, String> {
    if let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let base = m.trim_end_matches('/');
        for url in [
            format!("{base}/releases.json"),
            format!("{base}/releases?per_page={HISTORY_PAGE}"),
        ] {
            if let Ok(list) = fetch_json_array(&url) {
                return Ok(list);
            }
        }
    }
    let sep = if fallback_list.contains('?') {
        '&'
    } else {
        '?'
    };
    fetch_json_array(&format!("{fallback_list}{sep}per_page={HISTORY_PAGE}"))
}

fn fetch_json_array(url: &str) -> Result<String, String> {
    let body = fetch_text(url, Some("application/vnd.github+json"))?;
    if !body.trim_start().starts_with('[') {
        return Err("release list is not a JSON array".into());
    }
    Ok(body)
}

fn release_body(release: &str) -> String {
    json_str_field(release, "body")
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

pub(super) fn notes_through(list: &str, current: &str, latest: &str, latest_notes: &str) -> String {
    let mut skipped: Vec<(String, String)> = json_objects(list)
        .into_iter()
        .filter_map(|release| {
            let tag = json_str_field(release, "tag_name")?;
            (is_newer(&tag, current) && is_newer(latest, &tag))
                .then(|| (tag, release_body(release)))
        })
        .filter(|(_, body)| !body.trim().is_empty())
        .collect();
    if skipped.is_empty() {
        return latest_notes.to_string();
    }
    skipped.sort_by(|(a, _), (b, _)| is_newer(b, a).cmp(&is_newer(a, b)));
    skipped.dedup_by(|(a, _), (b, _)| a == b);
    let headed = |tag: &str, body: &str| {
        let body = body.trim();
        let number = tag.trim_start_matches('v');
        let opens_named = body
            .lines()
            .next()
            .is_some_and(|line| line.starts_with('#') && line.contains(number));
        if opens_named {
            body.to_string()
        } else {
            format!("## {tag}\n\n{body}")
        }
    };
    let mut parts = Vec::with_capacity(skipped.len() + 1);
    if !latest_notes.trim().is_empty() {
        parts.push(headed(latest, latest_notes));
    }
    parts.extend(skipped.iter().map(|(tag, body)| headed(tag, body)));
    parts.join("\n\n")
}

fn json_objects(array: &str) -> Vec<&str> {
    let mut objects = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    for (at, c) in array.char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = at;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    objects.push(&array[start..=at]);
                }
            }
            _ => {}
        }
    }
    objects
}

pub(super) fn json_str_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut search = 0;
    loop {
        let rel = json[search..].find(&needle)?;
        let after = search + rel + needle.len();
        let rest = json[after..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            if rest.starts_with("null") {
                return Some(String::new());
            }
            if let Some(rest) = rest.strip_prefix('"') {
                return unescape_json_string(rest);
            }
        }
        search = after;
    }
}

fn unescape_json_string(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() != 4 {
                        return None;
                    }
                    let cp = u32::from_str_radix(&hex, 16).ok()?;
                    out.push(char::from_u32(cp)?);
                }
                _ => return None,
            },
            other => out.push(other),
        }
    }
    None
}

// ---- Silent periodic check (update-check.toml) -------------------------

pub(super) const AUTO_CHECK_EVERY: Duration = Duration::from_secs(2 * 24 * 60 * 60);

fn auto_check_path(dir: &Path) -> PathBuf {
    let file_name = if config::is_dev_mode() {
        "update-check.dev.toml"
    } else {
        "update-check.toml"
    };
    dir.join(file_name)
}

#[derive(Default)]
pub(super) struct CheckFile {
    pub(super) checked_unix: u64,
    pub(super) latest: Option<String>,
    pub(super) ignored: Option<String>,
    pub(super) notes: Option<String>,
    pub(super) published_at: Option<String>,
}

fn read_check_in(dir: &Path) -> CheckFile {
    let doc = fs::read_to_string(auto_check_path(dir))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok());
    let Some(doc) = doc else {
        return CheckFile::default();
    };
    let get = |k: &str| doc.get(k).and_then(toml::Value::as_str).map(str::to_string);
    CheckFile {
        checked_unix: doc
            .get("checked_unix")
            .and_then(toml::Value::as_integer)
            .unwrap_or(0)
            .max(0) as u64,
        latest: get("latest"),
        ignored: get("ignored"),
        notes: get("notes"),
        published_at: get("published_at"),
    }
}

pub(super) fn write_check_in(dir: &Path, file: &CheckFile) {
    let mut table = toml::Table::new();
    table.insert(
        "checked_unix".into(),
        toml::Value::Integer(file.checked_unix.min(i64::MAX as u64) as i64),
    );
    if let Some(v) = &file.latest {
        table.insert("latest".into(), toml::Value::String(v.clone()));
    }
    if let Some(v) = &file.ignored {
        table.insert("ignored".into(), toml::Value::String(v.clone()));
    }
    if let Some(v) = &file.notes {
        table.insert("notes".into(), toml::Value::String(v.clone()));
    }
    if let Some(v) = &file.published_at {
        table.insert("published_at".into(), toml::Value::String(v.clone()));
    }
    let out = toml::to_string(&table)
        .unwrap_or_else(|_| format!("checked_unix = {}\n", file.checked_unix));
    let _ = fs::create_dir_all(dir);
    let _ = fs::write(auto_check_path(dir), out);
}

pub fn auto_check_due(now: SystemTime) -> bool {
    auto_check_due_in(&ca::data_dir(), now)
}

pub(super) fn auto_check_due_in(dir: &Path, now: SystemTime) -> bool {
    let file = read_check_in(dir);
    if file.latest.is_some() && file.notes.is_none() {
        return true;
    }
    let checked = UNIX_EPOCH + Duration::from_secs(file.checked_unix);
    now.duration_since(checked)
        .map_or(true, |age| age >= AUTO_CHECK_EVERY)
}

pub fn record_outcome_with_meta(
    now: SystemTime,
    outcome: &UpdateCheck,
    published_at: Option<&str>,
) {
    record_outcome_in_with_meta(&ca::data_dir(), now, outcome, published_at);
}

#[cfg(test)]
pub(super) fn record_outcome_in(dir: &Path, now: SystemTime, outcome: &UpdateCheck) {
    record_outcome_in_with_meta(dir, now, outcome, None);
}

fn record_outcome_in_with_meta(
    dir: &Path,
    now: SystemTime,
    outcome: &UpdateCheck,
    published_at: Option<&str>,
) {
    let mut file = read_check_in(dir);
    file.checked_unix = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match outcome {
        UpdateCheck::Newer { version, notes } => {
            file.latest = Some(version.clone());
            file.notes = Some(notes.trim().to_string());
            file.published_at = published_at
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        UpdateCheck::UpToDate => {
            file.latest = None;
            file.notes = None;
            file.published_at = None;
        }
        UpdateCheck::Failed(_) => {}
    }
    write_check_in(dir, &file);
}

pub fn ignore(version: &str) {
    ignore_in(&ca::data_dir(), version);
}

pub(super) fn ignore_in(dir: &Path, version: &str) {
    let mut file = read_check_in(dir);
    file.ignored = Some(version.to_string());
    write_check_in(dir, &file);
}

pub fn ignored() -> Option<String> {
    ignored_in(&ca::data_dir(), version())
}

pub(super) fn ignored_in(dir: &Path, current: &str) -> Option<String> {
    let marked = read_check_in(dir).ignored?;
    is_newer(&marked, current).then_some(marked)
}

pub fn unignore() {
    unignore_in(&ca::data_dir());
}

pub(super) fn unignore_in(dir: &Path) {
    let mut file = read_check_in(dir);
    file.ignored = None;
    write_check_in(dir, &file);
}

pub fn nudge() -> Option<String> {
    nudge_in(&ca::data_dir(), version())
}

pub(super) fn nudge_in(dir: &Path, current: &str) -> Option<String> {
    let file = read_check_in(dir);
    let latest = file.latest?;
    if file.ignored.as_deref() == Some(latest.as_str()) {
        return None;
    }
    is_newer(&latest, current).then_some(latest)
}

pub fn nudge_notes() -> Option<String> {
    nudge_notes_in(&ca::data_dir(), version())
}

pub fn nudge_published_at() -> Option<String> {
    let file = read_check_in(&ca::data_dir());
    let latest = file.latest?;
    if file.ignored.as_deref() == Some(latest.as_str()) || !is_newer(&latest, version()) {
        return None;
    }
    file.published_at.filter(|s| !s.trim().is_empty())
}

pub(super) fn nudge_notes_in(dir: &Path, current: &str) -> Option<String> {
    let file = read_check_in(dir);
    let latest = file.latest?;
    if file.ignored.as_deref() == Some(latest.as_str()) || !is_newer(&latest, current) {
        return None;
    }
    file.notes.filter(|n| !n.trim().is_empty())
}

/// `v0.1.2` vs `0.1.1` — numeric segment compare, missing segments are zero.
pub fn is_newer(remote_tag: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|seg| {
                seg.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (remote, local) = (parse(remote_tag), parse(current));
    for i in 0..remote.len().max(local.len()) {
        let r = remote.get(i).copied().unwrap_or(0);
        let l = local.get(i).copied().unwrap_or(0);
        if r != l {
            return r > l;
        }
    }
    false
}
