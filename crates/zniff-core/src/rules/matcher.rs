//! Host/path/op pattern matching and safe `map-local` / `map-remote` target resolution.

use std::path::{Path, PathBuf};

/// Builds a single-token rule pattern from a domain input (which may already
/// include a path, or multiple domains separated by `|` / `,` / spaces) and an
/// optional path-prefix input (multiple prefixes separated by `|` / `,` / spaces).
pub fn combine_rule_pattern(host_input: &str, path_input: &str) -> String {
    let host_trimmed = host_input.trim();
    let path_trimmed = path_input.trim();
    if path_trimmed.is_empty()
        && host_trimmed.contains('/')
        && !host_trimmed.contains(char::is_whitespace)
    {
        return host_trimmed.to_string();
    }
    let hosts: Vec<String> = host_trimmed
        .split(|ch: char| ch == '|' || ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.trim_end_matches('/').to_string())
        .collect();
    let paths: Vec<String> = path_trimmed
        .split(|ch: char| ch == '|' || ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            if part.starts_with('/') {
                part.to_string()
            } else {
                format!("/{part}")
            }
        })
        .collect();
    // An empty scope matches every host and every path. `*` is all hosts;
    // a missing path is `/`, which already matches every path.
    if hosts.is_empty() && paths.is_empty() {
        return "*".to_string();
    }
    let host_part = if hosts.is_empty() {
        "*".to_string()
    } else {
        hosts.join("|")
    };
    if paths.is_empty() {
        host_part
    } else {
        format!("{host_part}{}", paths.join("|"))
    }
}

pub fn split_pattern(pattern: &str) -> (String, String) {
    let pattern = pattern.trim();
    if let Some((host, path)) = pattern.split_once('/') {
        let path = if path.is_empty() {
            "/".to_string()
        } else {
            format!("/{path}")
        };
        (normalize_host_list(host), path)
    } else {
        (normalize_host_list(pattern), "/".to_string())
    }
}

fn normalize_host_list(rule: &str) -> String {
    rule.split(['|', ','])
        .map(normalize_host)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("|")
}

fn normalize_host_slice(host: &str) -> &str {
    host.trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.')
}

pub fn host_matches(rule: &str, host: &str) -> bool {
    let host = normalize_host_slice(host);
    let host_bytes = host.as_bytes();
    rule.split(['|', ','])
        .map(normalize_host_slice)
        .filter(|part| !part.is_empty())
        .any(|part| {
            if part == "*" {
                true
            } else if let Some(rest) = part.strip_prefix("*.") {
                let rest_bytes = rest.as_bytes();
                host_bytes.len() > rest_bytes.len()
                    && host_bytes[host_bytes.len() - rest_bytes.len() - 1] == b'.'
                    && host_bytes[host_bytes.len() - rest_bytes.len()..]
                        .eq_ignore_ascii_case(rest_bytes)
            } else {
                part.eq_ignore_ascii_case(host)
            }
        })
}

pub fn path_matches(prefix: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path).as_bytes();
    prefix
        .split(['|', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| {
            let pb = part.as_bytes();
            let core = if pb.first() == Some(&b'/') {
                &pb[1..]
            } else {
                pb
            };
            if core.is_empty() {
                return true;
            }
            let mut end = core.len();
            while end > 0 && core[end - 1] == b'/' {
                end -= 1;
            }
            let trimmed_core = &core[..end];
            if trimmed_core.is_empty() {
                return path == b"//" || path.is_empty() || path.starts_with(b"/");
            }
            path.first() == Some(&b'/') && {
                let rest = &path[1..];
                rest == core
                    || rest == trimmed_core
                    || (rest.len() > trimmed_core.len()
                        && rest.starts_with(trimmed_core)
                        && rest[trimmed_core.len()] == b'/')
            }
        })
}

fn normalize_host(host: &str) -> String {
    normalize_host_slice(host).to_ascii_lowercase()
}

pub fn op_matches(pattern: &str, ops: &[String]) -> bool {
    if ops.is_empty() {
        return false;
    }
    pattern
        .split(['|', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(|part| ops.iter().any(|op| wildcard_matches(part, op)))
}

fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    if p == b"*" {
        return true;
    }
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            match_ti = ti;
        } else if pi < p.len() && t[ti].eq_ignore_ascii_case(&p[pi]) {
            ti += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// `host` plus the path, without the query. Both must be one token.
pub fn request_pattern(host: &str, path: &str) -> Option<String> {
    let host = host.trim();
    let path = path.split('?').next().unwrap_or(path).trim();
    if host.is_empty() || host.contains(char::is_whitespace) || path.contains(char::is_whitespace) {
        return None;
    }
    if path.is_empty() || !path.starts_with('/') {
        return None;
    }
    Some(format!("{host}{path}"))
}

#[derive(Debug)]
pub enum MapLocalError {
    NotFound(std::io::Error),
    Io(std::io::Error),
    Traversal,
}

impl MapLocalError {
    pub fn message(&self) -> String {
        match self {
            Self::NotFound(err) | Self::Io(err) => format!("map-local 读不到文件: {err}"),
            Self::Traversal => "map-local 拒绝越界路径: 请求路径超出映射目录".to_string(),
        }
    }
}

/// Resolves a `map-local` file or directory target against the matched `path_prefix`
/// and incoming `req_path` (which may include a `?query` string).
///
/// - When `file` is `None`, returns `Ok(None)` (status-only response with empty body).
/// - When `file` is a regular file, returns `Ok(Some(file))`.
/// - When `file` is a directory, strips the matched `path_prefix` and `?query`,
///   percent-decodes relative segments, defaults `/` or a subdirectory to `index.html`,
///   and verifies via `canonicalize` that the resolved path stays inside the directory root.
pub fn resolve_map_local_target(
    file: Option<&Path>,
    path_prefix: &str,
    req_path: &str,
) -> Result<Option<PathBuf>, MapLocalError> {
    let Some(base) = file else {
        return Ok(None);
    };
    let meta = match std::fs::metadata(base) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(base).is_ok() {
                return Err(MapLocalError::Io(err));
            }
            return Err(MapLocalError::NotFound(err));
        }
        Err(err) => return Err(MapLocalError::Io(err)),
    };
    if !meta.is_dir() {
        return Ok(Some(base.to_path_buf()));
    }
    let canonical_root = std::fs::canonicalize(base).map_err(MapLocalError::Io)?;
    let clean_path = req_path.split(['?', '#']).next().unwrap_or(req_path);
    let suffix = matched_route_suffix(path_prefix, clean_path);
    if suffix.contains('\\') || suffix.contains('\0') {
        return Err(MapLocalError::Traversal);
    }
    let cur = resolve_dir_subpath(&canonical_root, suffix)?;
    pick_map_local_candidate(&canonical_root, &cur, suffix).map(Some)
}

fn resolve_dir_subpath(canonical_root: &Path, suffix: &str) -> Result<PathBuf, MapLocalError> {
    let mut cur = canonical_root.to_path_buf();
    for raw_seg in suffix.split('/') {
        if raw_seg.is_empty() || raw_seg == "." {
            continue;
        }
        if raw_seg == ".." {
            return Err(MapLocalError::Traversal);
        }
        let seg = percent_decode_segment(raw_seg).ok_or(MapLocalError::Traversal)?;
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('/') || seg.contains('\\') || seg.contains('\0') {
            return Err(MapLocalError::Traversal);
        }
        let mut comps = Path::new(&seg).components();
        if !matches!(comps.next(), Some(std::path::Component::Normal(_))) || comps.next().is_some()
        {
            return Err(MapLocalError::Traversal);
        }
        let next = cur.join(&seg);
        if std::fs::symlink_metadata(&next).is_ok() {
            let canon = std::fs::canonicalize(&next).map_err(|_| MapLocalError::Traversal)?;
            if !canon.starts_with(canonical_root) {
                return Err(MapLocalError::Traversal);
            }
        }
        cur = next;
    }
    Ok(cur)
}

fn pick_map_local_candidate(
    canonical_root: &Path,
    cur: &Path,
    suffix: &str,
) -> Result<PathBuf, MapLocalError> {
    let with_json_ext = |path: &Path| -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".json");
        PathBuf::from(os)
    };
    let candidates: Vec<PathBuf> = if cur == canonical_root || suffix.ends_with('/') || cur.is_dir()
    {
        let mut list = vec![cur.join("index.html"), cur.join("index.json")];
        if cur != canonical_root && !suffix.ends_with('/') && cur.extension().is_none() {
            list.push(with_json_ext(cur));
        }
        list
    } else if cur.extension().is_none() {
        vec![cur.to_path_buf(), with_json_ext(cur)]
    } else {
        vec![cur.to_path_buf()]
    };

    let mut last_not_found: Option<std::io::Error> = None;
    for candidate in candidates {
        let meta = match std::fs::symlink_metadata(&candidate) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                last_not_found = Some(err);
                continue;
            }
            Err(err) => return Err(MapLocalError::Io(err)),
        };
        let canon_file = std::fs::canonicalize(&candidate).map_err(|err| {
            if meta.file_type().is_symlink() {
                MapLocalError::Traversal
            } else {
                MapLocalError::Io(err)
            }
        })?;
        if !canon_file.starts_with(canonical_root) {
            return Err(MapLocalError::Traversal);
        }
        if !canon_file.is_file() {
            last_not_found = Some(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "resolved path is not a regular file",
            ));
            continue;
        }
        return Ok(canon_file);
    }
    Err(MapLocalError::NotFound(last_not_found.unwrap_or_else(
        || std::io::Error::new(std::io::ErrorKind::NotFound, "mock target not found"),
    )))
}

pub fn matched_route_suffix<'a>(prefix: &str, clean_path: &'a str) -> &'a str {
    let mut best_len: Option<usize> = None;
    for part in prefix
        .split(['|', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let p = if part.starts_with('/') {
            part.to_string()
        } else {
            format!("/{part}")
        };
        if p == "/" {
            best_len = Some(best_len.unwrap_or(0));
            continue;
        }
        let trimmed = p.trim_end_matches('/');
        if clean_path == trimmed || clean_path.starts_with(&format!("{trimmed}/")) {
            let len = trimmed.len();
            if best_len.is_none_or(|cur| len > cur) {
                best_len = Some(len);
            }
        }
    }
    let cut = best_len.unwrap_or(0).min(clean_path.len());
    &clean_path[cut..]
}

pub fn map_remote_path(dest_url_path: &str, path_prefix: &str, req_path: &str) -> String {
    let clean_req = req_path.split(['?', '#']).next().unwrap_or(req_path);
    let req_query = req_path.split_once('?').map(|(_, q)| q);
    let suffix = matched_route_suffix(path_prefix, clean_req);

    let (dest_path, dest_query) = dest_url_path.split_once('?').unwrap_or((dest_url_path, ""));

    let clean_dest = dest_path.trim_end_matches('/');
    let combined_path = if suffix.is_empty() {
        if clean_dest.is_empty() {
            "/".to_string()
        } else {
            dest_path.to_string()
        }
    } else if suffix.starts_with('/') {
        if clean_dest.is_empty() {
            suffix.to_string()
        } else {
            format!("{clean_dest}{suffix}")
        }
    } else if clean_dest.is_empty() {
        format!("/{suffix}")
    } else {
        format!("{clean_dest}/{suffix}")
    };

    let query_part = match (dest_query.is_empty(), req_query.filter(|q| !q.is_empty())) {
        (true, None) => None,
        (false, None) => Some(dest_query.to_string()),
        (true, Some(rq)) => Some(rq.to_string()),
        (false, Some(rq)) => Some(format!("{dest_query}&{rq}")),
    };

    if let Some(query) = query_part {
        format!("{combined_path}?{query}")
    } else {
        combined_path
    }
}

fn percent_decode_segment(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            if idx + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[idx + 1] as char).to_digit(16)? as u8;
            let lo = (bytes[idx + 2] as char).to_digit(16)? as u8;
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}
