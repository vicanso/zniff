//! Offline HAR auto-responder cache with bounded LRU storage and sequential per-request cursors.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::VecDeque;
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;

use crate::session::Protocol;

#[cfg(not(target_arch = "wasm32"))]
const HAR_CACHE_CAP: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarReplayResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarReplayError {
    NotFound(String),
    InvalidHar(String),
    Io(String),
}

impl HarReplayError {
    pub fn message(&self) -> String {
        match self {
            Self::NotFound(err) => format!("replay-har 读不到文件: {err}"),
            Self::InvalidHar(err) => format!("replay-har 解析 HAR 失败: {err}"),
            Self::Io(err) => format!("replay-har 读取失败: {err}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ReplayCursorKey {
    Exact(String, String, String),
    PathOnly(String, String, String),
}

#[derive(Debug, Clone)]
pub struct HarReplayIndex {
    entries: Vec<HarReplayResponse>,
    exact_map: HashMap<(String, String, String), Vec<usize>>,
    path_map: HashMap<(String, String, String), Vec<usize>>,
    cursors: HashMap<ReplayCursorKey, usize>,
}

impl HarReplayIndex {
    pub fn from_imported(items: Vec<crate::har::Imported>) -> Self {
        let mut entries = Vec::new();
        let mut exact_map: HashMap<(String, String, String), Vec<usize>> = HashMap::new();
        let mut path_map: HashMap<(String, String, String), Vec<usize>> = HashMap::new();

        for item in items {
            if item.protocol == Protocol::Marker {
                continue;
            }
            let Some(status) = item.status.filter(|&s| s > 0) else {
                continue;
            };
            let method = normalize_method(&item.method);
            let host = normalize_host(&item.host);
            if method.is_empty() || host.is_empty() {
                continue;
            }
            let full_path = normalize_path(&item.path);
            let base_path = strip_query(&full_path).to_string();
            let headers = filter_replay_headers(item.response_headers);
            let idx = entries.len();
            entries.push(HarReplayResponse {
                status,
                headers,
                body: item.response_body,
            });
            exact_map
                .entry((method.clone(), host.clone(), full_path))
                .or_default()
                .push(idx);
            path_map
                .entry((method, host, base_path))
                .or_default()
                .push(idx);
        }

        Self {
            entries,
            exact_map,
            path_map,
            cursors: HashMap::new(),
        }
    }

    pub fn next_match(
        &mut self,
        method: &str,
        host: &str,
        path: &str,
    ) -> Option<HarReplayResponse> {
        let norm_method = normalize_method(method);
        let norm_host = normalize_host(host);
        let full_path = normalize_path(path);

        if let Some(indices) =
            self.exact_map
                .get(&(norm_method.clone(), norm_host.clone(), full_path.clone()))
            && !indices.is_empty()
        {
            let key = ReplayCursorKey::Exact(norm_method, norm_host, full_path);
            return Some(Self::advance_cursor(
                &mut self.cursors,
                &self.entries,
                &key,
                indices,
            ));
        }

        let base_path = strip_query(&full_path).to_string();
        let indices = self
            .path_map
            .get(&(norm_method.clone(), norm_host.clone(), base_path.clone()))
            .filter(|list| !list.is_empty())?;
        let key = ReplayCursorKey::PathOnly(norm_method, norm_host, base_path);
        Some(Self::advance_cursor(
            &mut self.cursors,
            &self.entries,
            &key,
            indices,
        ))
    }

    fn advance_cursor(
        cursors: &mut HashMap<ReplayCursorKey, usize>,
        entries: &[HarReplayResponse],
        key: &ReplayCursorKey,
        indices: &[usize],
    ) -> HarReplayResponse {
        let cursor = cursors.get(key).copied().unwrap_or(0) % indices.len();
        let entry_idx = indices[cursor];
        cursors.insert(key.clone(), (cursor + 1) % indices.len());
        entries[entry_idx].clone()
    }

    pub fn reset_cursors(&mut self) {
        self.cursors.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    modified: Option<SystemTime>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
struct CachedHarFile {
    path: PathBuf,
    fingerprint: FileFingerprint,
    index: HarReplayIndex,
}

#[derive(Debug, Default)]
pub struct HarReplayCache {
    #[cfg(not(target_arch = "wasm32"))]
    lru: VecDeque<CachedHarFile>,
}

impl HarReplayCache {
    pub fn reset_cursors(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        for item in &mut self.lru {
            item.index.reset_cursors();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn resolve(
        &mut self,
        file: &Path,
        method: &str,
        host: &str,
        path: &str,
    ) -> Result<Option<HarReplayResponse>, HarReplayError> {
        let meta = std::fs::metadata(file).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HarReplayError::NotFound(err.to_string())
            } else {
                HarReplayError::Io(err.to_string())
            }
        })?;
        let fingerprint = FileFingerprint {
            modified: meta.modified().ok(),
            len: meta.len(),
        };

        if let Some(pos) = self.lru.iter().position(|item| item.path == file) {
            if self.lru[pos].fingerprint == fingerprint {
                let mut item = self.lru.remove(pos).expect("valid index");
                let hit = item.index.next_match(method, host, path);
                self.lru.push_back(item);
                return Ok(hit);
            }
            self.lru.remove(pos);
        }

        let bytes = std::fs::read(file).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                HarReplayError::NotFound(err.to_string())
            } else {
                HarReplayError::Io(err.to_string())
            }
        })?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|err| HarReplayError::InvalidHar(err.to_string()))?;
        if !value
            .get("log")
            .and_then(|log| log.get("entries"))
            .is_some_and(serde_json::Value::is_array)
        {
            return Err(HarReplayError::InvalidHar(
                "missing log.entries array".into(),
            ));
        }
        let mut index = HarReplayIndex::from_imported(crate::har::import_har(&value));
        let hit = index.next_match(method, host, path);
        if self.lru.len() >= HAR_CACHE_CAP {
            self.lru.pop_front();
        }
        self.lru.push_back(CachedHarFile {
            path: file.to_path_buf(),
            fingerprint,
            index,
        });
        Ok(hit)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn resolve(
        &mut self,
        _file: &Path,
        _method: &str,
        _host: &str,
        _path: &str,
    ) -> Result<Option<HarReplayResponse>, HarReplayError> {
        Err(HarReplayError::Io("unavailable on wasm32".into()))
    }
}

fn normalize_method(method: &str) -> String {
    method.trim().to_ascii_uppercase()
}

fn normalize_host(host: &str) -> String {
    let trimmed = host.trim();
    let without_port = if let Some(after_open) = trimmed.strip_prefix('[') {
        after_open
            .split_once(']')
            .map(|(ipv6, _)| ipv6)
            .unwrap_or(trimmed)
    } else {
        trimmed.split(':').next().unwrap_or(trimmed)
    };
    without_port.trim_end_matches('.').to_ascii_lowercase()
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    let with_slash = if trimmed.is_empty() {
        "/".to_string()
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };
    with_slash
        .strip_suffix('?')
        .map(ToString::to_string)
        .unwrap_or(with_slash)
}

fn strip_query(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

fn filter_replay_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    headers
        .into_iter()
        .filter(|(name, _)| {
            let lower = name.trim().to_ascii_lowercase();
            !lower.is_empty()
                && !lower.starts_with(':')
                && !matches!(
                    lower.as_str(),
                    "content-length"
                        | "transfer-encoding"
                        | "content-encoding"
                        | "connection"
                        | "keep-alive"
                        | "proxy-connection"
                        | "upgrade"
                        | "te"
                        | "trailer"
                )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::har::export_har_with_redact;
    use crate::redact::RedactOptions;
    use crate::session::{Direction, FlowDraft, Session};

    fn sample_replay_har_doc() -> serde_json::Value {
        let mut s = Session::default();
        let _m = s.add_marker("ignored-marker");

        let g1 = s.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/items?page=1".into(),
            url: "https://api.vicanso.dev/v1/items?page=1".into(),
            request_headers: Vec::new(),
        });
        s.set_response(
            g1,
            200,
            vec![
                ("Content-Type".into(), "application/json".into()),
                ("Transfer-Encoding".into(), "chunked".into()),
                ("Content-Encoding".into(), "gzip".into()),
                (":status".into(), "200".into()),
            ],
            Some(Protocol::Http2),
        );
        s.append_body(g1, Direction::Response, br#"{"call":1}"#);

        let g2 = s.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/items?page=1".into(),
            url: "https://api.vicanso.dev/v1/items?page=1".into(),
            request_headers: Vec::new(),
        });
        s.set_response(
            g2,
            201,
            vec![("Content-Type".into(), "application/json".into())],
            Some(Protocol::Http2),
        );
        s.append_body(g2, Direction::Response, br#"{"call":2}"#);

        let p1 = s.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/items".into(),
            url: "https://api.vicanso.dev/v1/items".into(),
            request_headers: Vec::new(),
        });
        s.set_response(
            p1,
            202,
            vec![("Content-Type".into(), "application/json".into())],
            Some(Protocol::Http11),
        );
        s.append_body(p1, Direction::Response, br#"{"created":true}"#);

        let flows: Vec<_> = s.iter().cloned().collect();
        export_har_with_redact(&flows, &RedactOptions::default())
    }

    #[test]
    fn exact_match_cursor_cycles_and_query_strips_to_host_path_fallback() {
        let doc = sample_replay_har_doc();
        let mut idx = HarReplayIndex::from_imported(crate::har::import_har(&doc));

        let r1 = idx
            .next_match("get", "API.VICANSO.DEV:443", "/v1/items?page=1")
            .expect("call 1");
        assert_eq!(r1.status, 200);
        assert_eq!(r1.body, br#"{"call":1}"#);
        assert_eq!(
            r1.headers,
            vec![("Content-Type".to_string(), "application/json".to_string())]
        );

        let r2 = idx
            .next_match("GET", "api.vicanso.dev", "/v1/items?page=1")
            .expect("call 2");
        assert_eq!(r2.status, 201);
        assert_eq!(r2.body, br#"{"call":2}"#);

        let r3 = idx
            .next_match("GET", "api.vicanso.dev", "/v1/items?page=1")
            .expect("call 3 cycles");
        assert_eq!(r3.status, 200);
        assert_eq!(r3.body, br#"{"call":1}"#);

        let q_fallback1 = idx
            .next_match("GET", "api.vicanso.dev", "/v1/items?other=9")
            .expect("query-strip fallback 1");
        assert_eq!(q_fallback1.body, br#"{"call":1}"#);

        let post = idx
            .next_match("POST", "api.vicanso.dev", "/v1/items?token=abc")
            .expect("POST ignores unmatched query");
        assert_eq!(post.status, 202);
        assert_eq!(post.body, br#"{"created":true}"#);

        assert!(
            idx.next_match("DELETE", "api.vicanso.dev", "/v1/items")
                .is_none()
        );
    }

    #[test]
    fn cache_reloads_on_file_change_and_caps_lru_size() {
        let dir = std::env::temp_dir().join(format!("zniff-har-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("missing.har");
        let mut cache = HarReplayCache::default();
        assert!(matches!(
            cache.resolve(&missing, "GET", "api.vicanso.dev", "/v1"),
            Err(HarReplayError::NotFound(_))
        ));

        let invalid = dir.join("bad.har");
        std::fs::write(&invalid, br#"{"bad":true}"#).unwrap();
        assert!(matches!(
            cache.resolve(&invalid, "GET", "api.vicanso.dev", "/v1"),
            Err(HarReplayError::InvalidHar(_))
        ));

        let file = dir.join("session.har");
        let doc1 = sample_replay_har_doc();
        std::fs::write(&file, serde_json::to_vec(&doc1).unwrap()).unwrap();
        let hit1 = cache
            .resolve(&file, "GET", "api.vicanso.dev", "/v1/items?page=1")
            .unwrap()
            .unwrap();
        assert_eq!(hit1.status, 200);

        let mut doc2 = doc1.clone();
        doc2["log"]["entries"][1]["response"]["status"] = serde_json::json!(209);
        doc2["log"]["entries"][1]["response"]["content"]["text"] = serde_json::json!("updated   ");
        std::fs::write(&file, serde_json::to_vec_pretty(&doc2).unwrap()).unwrap();
        let hit2 = cache
            .resolve(&file, "GET", "api.vicanso.dev", "/v1/items?page=1")
            .unwrap()
            .unwrap();
        assert_eq!(hit2.status, 209);
        assert_eq!(hit2.body, b"updated   ");

        for i in 0..=HAR_CACHE_CAP + 2 {
            let p = dir.join(format!("lru-{i}.har"));
            std::fs::write(&p, serde_json::to_vec(&doc1).unwrap()).unwrap();
            assert!(
                cache
                    .resolve(&p, "GET", "api.vicanso.dev", "/v1/items")
                    .is_ok()
            );
        }
        assert!(cache.lru.len() <= HAR_CACHE_CAP);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
