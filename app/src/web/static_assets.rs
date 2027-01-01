use std::path::{Path, PathBuf};

use super::http::text;
use super::{Reply, SYSTEM_WEB_ROOT};

/// Directory of the packaged nsh page. `ZNIFF_WEB_ROOT` wins. Otherwise look
/// for `app/.nsh/web` from the repo root, `.nsh/web` when the cwd is `app/`,
/// or the baked system directory (`/usr/share/zniff/web`).
pub(super) fn packaged_web_root() -> Option<PathBuf> {
    let env = std::env::var_os("ZNIFF_WEB_ROOT").map(PathBuf::from);
    let cwd = std::env::current_dir().ok();
    choose_web_root_with_fallback(
        env.as_deref(),
        cwd.as_deref(),
        Some(Path::new(SYSTEM_WEB_ROOT)),
    )
}

#[cfg(test)]
pub(super) fn choose_web_root(env: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    choose_web_root_with_fallback(env, cwd, None)
}

pub(super) fn choose_web_root_with_fallback(
    env: Option<&Path>,
    cwd: Option<&Path>,
    system: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = env.filter(|dir| dir.join("index.html").is_file()) {
        return Some(dir.to_path_buf());
    }
    if let Some(cwd) = cwd {
        for rel in ["app/.nsh/web", ".nsh/web"] {
            let dir = cwd.join(rel);
            if dir.join("index.html").is_file() {
                return Some(dir);
            }
        }
    }
    if let Some(dir) = system.filter(|dir| dir.join("index.html").is_file()) {
        return Some(dir.to_path_buf());
    }
    None
}

fn accepts_encoding(header_val: Option<&str>, token: &str) -> bool {
    let Some(header_val) = header_val else {
        return false;
    };
    header_val.split(',').any(|item| {
        let mut parts = item.split(';');
        let Some(name) = parts.next() else {
            return false;
        };
        if !name.trim().eq_ignore_ascii_case(token) {
            return false;
        }
        for param in parts {
            let param = param.trim();
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("q")
            {
                return matches!(v.trim().parse::<f32>(), Ok(q) if q > 0.0);
            }
        }
        true
    })
}

fn compressed_sidecar(full_canon: &Path, root_canon: &Path, ext: &str) -> Option<PathBuf> {
    let mut os = full_canon.as_os_str().to_os_string();
    os.push(ext);
    let sidecar = PathBuf::from(os).canonicalize().ok()?;
    if sidecar.starts_with(root_canon) && sidecar.is_file() {
        Some(sidecar)
    } else {
        None
    }
}

/// The packaged nsh page. `None` keeps the hand-written console, so tests do
/// not serve a developer package that happens to sit on disk.
pub(super) fn static_reply(
    path: &str,
    root: Option<&Path>,
    accept_encoding: Option<&str>,
) -> Option<Reply> {
    let root_canon = root?;
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.split(['/', '\\']).any(|part| part == "..") {
        return Some(text(400, "Bad Request", "bad path"));
    }
    let full_canon = root_canon.join(rel).canonicalize().ok()?;
    if !full_canon.starts_with(root_canon) || !full_canon.is_file() {
        return Some(text(403, "Forbidden", "bad path"));
    }
    let content_type = std::borrow::Cow::Borrowed(static_mime(&full_canon));
    let mut encoding = None;
    let mut vary_encoding = false;
    let mut read_path = full_canon.clone();
    if !rel.ends_with(".br") && !rel.ends_with(".gz") {
        let br_path = compressed_sidecar(&full_canon, root_canon, ".br");
        let gz_path = compressed_sidecar(&full_canon, root_canon, ".gz");
        vary_encoding = br_path.is_some() || gz_path.is_some();
        if accepts_encoding(accept_encoding, "br")
            && let Some(path) = br_path
        {
            encoding = Some("br");
            read_path = path;
        } else if accepts_encoding(accept_encoding, "gzip")
            && let Some(path) = gz_path
        {
            encoding = Some("gzip");
            read_path = path;
        }
    }
    let bytes = std::fs::read(&read_path).ok()?;
    Some(Reply {
        status: 200,
        reason: "OK",
        content_type,
        attachment: None,
        location: None,
        encoding,
        vary_encoding,
        cache_control: static_cache_control(rel),
        body: bytes,
    })
}

pub(super) fn static_cache_control(rel: &str) -> &'static str {
    let is_hashed_hex = |s: &str| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = rel.split('/');
    let file_name = parts.next_back().unwrap_or("");
    if parts.any(|dir| dir.strip_prefix("browser.").is_some_and(is_hashed_hex)) {
        return "public, max-age=31536000, immutable";
    }
    let trimmed = file_name
        .strip_suffix(".br")
        .or_else(|| file_name.strip_suffix(".gz"))
        .unwrap_or(file_name);
    let segments: Vec<&str> = trimmed.split('.').collect();
    if segments.len() >= 3
        && let Some(ext) = segments.last().copied()
        && matches!(
            ext,
            "wasm" | "js" | "css" | "bin" | "ttf" | "woff2" | "png" | "svg" | "ico"
        )
        && is_hashed_hex(segments[segments.len() - 2])
    {
        return "public, max-age=31536000, immutable";
    }
    "no-store"
}

pub(super) fn static_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}
