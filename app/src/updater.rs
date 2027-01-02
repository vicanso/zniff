//! Check GitHub Releases for a newer version, download, verify against
//! `SHA256SUMS`, install in place, and relaunch.
//!
//! Follows the same design as `zstats.app`:
//! - Silent periodic check every two days (`AUTO_CHECK_EVERY`), persisted in
//!   `update-check.toml` inside the user data directory.
//! - Direct GitHub Releases check and download (`REACH_TIMEOUT` = 10s), with
//!   automatic retry on transient asset transfer failures.
//! - SHA-256 verification against the release's `SHA256SUMS` before touching
//!   the standing install.
//! - On macOS, mounts the DMG silently (`hdiutil attach -nobrowse -noverify -plist`),
//!   verifies `CFBundleIdentifier`, renames the running `.app` bundle aside into
//!   `$TMPDIR`, copies the new bundle in place with `/usr/bin/ditto`, detaches
//!   the volume, and spawns a detached shell to reopen the bundle as soon as
//!   this process exits. Any obstacle (running via bare `cargo run` or an
//!   unwritable `/Applications`) falls back to opening the DMG in Finder.
//! - On Linux, unpacks the release `.tar.gz`, swaps the binary in place,
//!   and spawns a detached shell to relaunch the new binary.
//! - On Windows, stages and verifies the release `.zip` (supporting
//!   `nsh package` and legacy archive layouts) next to the running binary,
//!   validates the unpacked `PE32+` header and architecture, atomically swaps
//!   the binary alongside its bundle siblings, and relaunches directly with
//!   `NSH_RESTART_AFTER`.

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::process;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Command;
#[cfg(target_os = "macos")]
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::Request;
use hyper_util::rt::TokioIo;
use ring::digest::{Context as Sha256Context, SHA256};
use rustls::RootCertStore;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::{ca, config};

#[path = "updater_check.rs"]
mod check;
#[path = "updater_install.rs"]
mod install;
#[cfg(any(target_os = "windows", test))]
#[path = "updater_windows.rs"]
mod windows_install;
#[cfg(any(target_os = "windows", test))]
#[path = "updater_zip.rs"]
mod zip_extract;

#[allow(unused_imports)]
pub use check::{
    auto_check_due, check_with_skipped_meta, ignore, ignored, is_newer, nudge, nudge_notes,
    nudge_published_at, record_outcome_with_meta, unignore,
};
#[cfg(target_os = "macos")]
#[allow(unused_imports)]
pub use install::running_bundle;
#[allow(unused_imports)]
pub use install::{install, relaunch, sweep_installer_mounts};

const LATEST_URL: &str = "https://api.github.com/repos/vicanso/zniff/releases/latest";
const LIST_URL: &str = "https://api.github.com/repos/vicanso/zniff/releases";
const DOWNLOAD_BASE_URL: &str = "https://github.com/vicanso/zniff/releases/download";

const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const REACH_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const DOWNLOAD_RETRIES: usize = 3;
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_REDIRECTS: usize = 8;
const HISTORY_PAGE: usize = 30;
const CHECKSUMS_NAME: &str = "SHA256SUMS";

pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64" | "x86_64") => Some("zniff-macos-universal.dmg"),
        ("linux", "x86_64") => Some("zniff-linux-x86_64.tar.gz"),
        ("linux", "aarch64") => Some("zniff-linux-aarch64.tar.gz"),
        ("windows", "x86_64") => Some("zniff-windows-x86_64.zip"),
        ("windows", "aarch64") => Some("zniff-windows-aarch64.zip"),
        _ => None,
    }
}

pub fn asset_name() -> Option<&'static str> {
    asset_name_for(env::consts::OS, env::consts::ARCH)
}

fn release_download_url_from(base: &str, tag: &str, name: &str) -> String {
    format!("{}/{tag}/{name}", base.trim_end_matches('/'))
}

#[cfg(test)]
fn release_download_url(tag: &str, name: &str) -> String {
    release_download_url_from(DOWNLOAD_BASE_URL, tag, name)
}

fn effective_mirror_url() -> Option<String> {
    let cfg = config::load_mode(&ca::data_dir(), config::is_dev_mode());
    config::effective_update_mirror_url(&cfg.update_mirror_url)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate,
    Newer { version: String, notes: String },
    Failed(String),
}

/// What [`install`] did with the verified download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The fresh build was put in place of the running one; a relaunch
    /// completes the update.
    Replaced,
    /// The image was handed to the OS for the classic drag — no bundle
    /// to replace, or the in-place copy could not proceed.
    #[allow(dead_code)]
    OpenedForDrag,
}

// ---- HTTP(S) client with redirect & optional upstream proxy -------------

struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_url(raw: &str) -> Result<ParsedUrl, String> {
    let trimmed = raw.trim();
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("unsupported URL scheme: {trimmed}"));
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_port)| host_port);
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, after) = bracketed
            .split_once(']')
            .ok_or_else(|| format!("malformed IPv6 host in {trimmed}"))?;
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| format!("invalid port in {trimmed}"))?
        } else if https {
            443
        } else {
            80
        };
        (h.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| format!("invalid port in {trimmed}"))?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), if https { 443 } else { 80 })
    };
    if host.is_empty() {
        return Err(format!("empty host in {trimmed}"));
    }
    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query: path_and_query.to_string(),
    })
}

fn resolve_redirect(base: &ParsedUrl, location: &str) -> String {
    let loc = location.trim();
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return loc.to_string();
    }
    let scheme = if base.https { "https" } else { "http" };
    let default_port = if base.https { 443 } else { 80 };
    let port_part = if base.port == default_port {
        String::new()
    } else {
        format!(":{}", base.port)
    };
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    if loc.starts_with('/') {
        format!("{scheme}://{}{port_part}{loc}", base.host)
    } else {
        format!("{scheme}://{}{port_part}/{loc}", base.host)
    }
}

fn decode_userinfo(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[idx + 1] as char).to_digit(16),
                (bytes[idx + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            idx += 3;
            continue;
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_upstream_proxy_with_auth(
    raw: &str,
    listen_port: u16,
) -> Option<(String, u16, Option<String>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let rest = if raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("http://") {
        &raw[7..]
    } else if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case("https://") {
        &raw[8..]
    } else if raw.contains("://") {
        return None;
    } else {
        raw
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let (auth_header, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, h)) => {
            let auth = if userinfo.is_empty() {
                None
            } else {
                let (u, p) = userinfo.split_once(':').unwrap_or((userinfo, ""));
                let creds = format!("{}:{}", decode_userinfo(u), decode_userinfo(p));
                Some(format!(
                    "Basic {}",
                    crate::session::base64_encode(creds.as_bytes())
                ))
            };
            (auth, h)
        }
        None => (None, authority),
    };
    let (host, port_str) = if let Some(after_open) = host_port.strip_prefix('[') {
        let (ipv6, after_close) = after_open.split_once(']')?;
        let port_str = after_close.strip_prefix(':')?;
        (ipv6, port_str)
    } else {
        let (h, p) = host_port.rsplit_once(':')?;
        if h.contains(':') {
            return None;
        }
        (h, p)
    };
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 || host.is_empty() {
        return None;
    }
    // Never loop through zniff's own listening port.
    if (host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost"))
        && port == listen_port
    {
        return None;
    }
    Some((host.to_string(), port, auth_header))
}

#[cfg(test)]
fn parse_upstream_proxy(raw: &str, listen_port: u16) -> Option<(String, u16)> {
    parse_upstream_proxy_with_auth(raw, listen_port).map(|(h, p, _)| (h, p))
}

fn resolve_updater_proxy(
    configured: &str,
    listen_port: u16,
    env_candidates: &[Option<&str>],
) -> Option<(String, u16, Option<String>)> {
    if let Some(proxy) = parse_upstream_proxy_with_auth(configured, listen_port) {
        return Some(proxy);
    }
    for candidate in env_candidates.iter().flatten() {
        if let Some(proxy) = parse_upstream_proxy_with_auth(candidate, listen_port) {
            return Some(proxy);
        }
    }
    None
}

fn configured_upstream_proxy() -> Option<(String, u16, Option<String>)> {
    let cfg = config::load_mode(&ca::data_dir(), config::is_dev_mode());
    let https_upper = env::var("HTTPS_PROXY").ok();
    let https_lower = env::var("https_proxy").ok();
    let all_upper = env::var("ALL_PROXY").ok();
    let all_lower = env::var("all_proxy").ok();
    resolve_updater_proxy(
        &cfg.upstream_proxy,
        cfg.listen_port,
        &[
            https_upper.as_deref(),
            https_lower.as_deref(),
            all_upper.as_deref(),
            all_lower.as_deref(),
        ],
    )
}

async fn open_tcp_to(host: &str, port: u16) -> Result<TcpStream, String> {
    let is_loopback =
        host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost");
    if !is_loopback && let Some((proxy_host, proxy_port, proxy_auth)) = configured_upstream_proxy()
    {
        let proxy_label = if proxy_host.contains(':') {
            format!("[{proxy_host}]:{proxy_port}")
        } else {
            format!("{proxy_host}:{proxy_port}")
        };
        let mut stream = TcpStream::connect((proxy_host.as_str(), proxy_port))
            .await
            .map_err(|e| format!("upstream proxy {proxy_label}: {e}"))?;
        let _ = stream.set_nodelay(true);
        let auth_line = proxy_auth
            .as_deref()
            .map(|auth| format!("Proxy-Authorization: {auth}\r\n"))
            .unwrap_or_default();
        let connect_req = format!(
            "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n{auth_line}Proxy-Connection: Keep-Alive\r\n\r\n"
        );
        stream
            .write_all(connect_req.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("upstream proxy closed during CONNECT".into());
            }
            buf.push(byte[0]);
            if buf.len() > 8192 {
                return Err("upstream proxy CONNECT header too large".into());
            }
        }
        let status_line = String::from_utf8_lossy(&buf);
        let ok = status_line
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .is_some_and(|code| code == "200");
        if !ok {
            return Err(format!(
                "upstream proxy CONNECT failed: {}",
                status_line.lines().next().unwrap_or_default()
            ));
        }
        Ok(stream)
    } else {
        let stream = TcpStream::connect((host, port))
            .await
            .map_err(|e| e.to_string())?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

fn tls_connector() -> TlsConnector {
    static CONNECTOR: std::sync::OnceLock<TlsConnector> = std::sync::OnceLock::new();
    CONNECTOR
        .get_or_init(|| {
            zniff_core::tls_provider::install_default_crypto_provider();
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let mut config = zniff_core::tls_provider::tls_client_config_builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            TlsConnector::from(std::sync::Arc::new(config))
        })
        .clone()
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut out = err.to_string();
    let mut cur = err.source();
    while let Some(src) = cur {
        out.push_str(": ");
        out.push_str(&src.to_string());
        cur = src.source();
    }
    out
}

async fn fetch_url_streaming(
    initial_url: &str,
    accept: Option<&str>,
    reach_timeout: Duration,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let connector = tls_connector();
    let mut current_url = initial_url.to_string();

    for _hop in 0..=MAX_REDIRECTS {
        let parsed = parse_url(&current_url)?;
        let host_header =
            if (parsed.https && parsed.port == 443) || (!parsed.https && parsed.port == 80) {
                parsed.host.clone()
            } else {
                format!("{}:{}", parsed.host, parsed.port)
            };

        let tcp = timeout(reach_timeout, open_tcp_to(&parsed.host, parsed.port))
            .await
            .map_err(|_| format!("connect timeout reaching {}", parsed.host))??;

        let mut req_builder = Request::builder()
            .method("GET")
            .uri(&parsed.path_and_query)
            .header("Host", &host_header)
            .header("User-Agent", format!("zniff/{}", version()));
        if let Some(acc) = accept {
            req_builder = req_builder.header("Accept", acc);
        }
        let req = req_builder
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;

        let response = if parsed.https {
            let server_name = ServerName::try_from(parsed.host.clone())
                .map_err(|_| format!("invalid TLS server name: {}", parsed.host))?;
            let tls = timeout(reach_timeout, connector.connect(server_name, tcp))
                .await
                .map_err(|_| format!("TLS handshake timeout with {}", parsed.host))?
                .map_err(|e| format!("TLS error with {}: {e}", parsed.host))?;
            let (mut sender, conn) = timeout(
                reach_timeout,
                hyper::client::conn::http1::handshake(TokioIo::new(tls)),
            )
            .await
            .map_err(|_| "HTTP handshake timeout".to_string())?
            .map_err(|e| format_error_chain(&e))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            timeout(reach_timeout, sender.send_request(req))
                .await
                .map_err(|_| format!("response timeout from {}", parsed.host))?
                .map_err(|e| format_error_chain(&e))?
        } else {
            let (mut sender, conn) = timeout(
                reach_timeout,
                hyper::client::conn::http1::handshake(TokioIo::new(tcp)),
            )
            .await
            .map_err(|_| "HTTP handshake timeout".to_string())?
            .map_err(|e| format_error_chain(&e))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            timeout(reach_timeout, sender.send_request(req))
                .await
                .map_err(|_| format!("response timeout from {}", parsed.host))?
                .map_err(|e| format_error_chain(&e))?
        };

        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("redirect ({status}) without Location header"))?;
            current_url = resolve_redirect(&parsed, loc);
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status} from {}", parsed.host));
        }

        let total = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let mut body = response.into_body();
        let mut out = Vec::with_capacity(total.min(16 * 1024 * 1024) as usize);
        on_progress(0, total);
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| format_error_chain(&e))?;
            if let Ok(chunk) = frame.into_data() {
                out.extend_from_slice(&chunk);
                if out.len() as u64 > MAX_DOWNLOAD {
                    return Err("download exceeded the size cap".into());
                }
                on_progress(out.len() as u64, total);
            }
        }
        if total > 0 && (out.len() as u64) < total {
            return Err(format!(
                "truncated response body: received {} of {total} bytes",
                out.len()
            ));
        }
        return Ok(out);
    }

    Err("too many HTTP redirects".into())
}

fn fetch_bytes_blocking(
    url: &str,
    accept: Option<&str>,
    reach_timeout: Duration,
    total_timeout: Duration,
    on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        timeout(
            total_timeout,
            fetch_url_streaming(url, accept, reach_timeout, on_progress),
        )
        .await
        .map_err(|_| "request timed out".to_string())?
    })
}

fn fetch_text(url: &str, accept: Option<&str>) -> Result<String, String> {
    let bytes = fetch_bytes_blocking(url, accept, FETCH_TIMEOUT, FETCH_TIMEOUT, |_, _| {})?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

fn fetch_asset_bytes_from_url(
    url: &str,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    for attempt in 1..=DOWNLOAD_RETRIES {
        match fetch_bytes_blocking(url, None, REACH_TIMEOUT, DOWNLOAD_TIMEOUT, &mut on_progress) {
            Ok(bytes) => return Ok(bytes),
            Err(err) => {
                let not_found = err.starts_with("HTTP 404 ");
                last_err = err;
                if not_found {
                    break;
                }
                if attempt < DOWNLOAD_RETRIES {
                    std::thread::sleep(Duration::from_millis(300 * attempt as u64));
                }
            }
        }
    }
    Err(last_err)
}

/// Download `tag`'s release asset for this platform/arch and verify its SHA-256
/// against `SHA256SUMS`. Tries the configured release mirror before falling back to GitHub.
/// Blocking — run on a background thread.
pub fn download(tag: &str, on_progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let Some(asset) = asset_name() else {
        return Err(format!(
            "no release build for {}/{}",
            env::consts::OS,
            env::consts::ARCH
        ));
    };
    let mirror = effective_mirror_url();
    download_using(
        tag,
        asset,
        &env::temp_dir(),
        mirror.as_deref(),
        DOWNLOAD_BASE_URL,
        on_progress,
    )
}

pub(crate) fn download_using(
    tag: &str,
    asset: &str,
    dest_dir: &Path,
    mirror: Option<&str>,
    fallback_download_base: &str,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let (bytes, active_base) =
        download_asset_with_fallback(tag, asset, mirror, fallback_download_base, &mut on_progress)?;
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let path = dest_dir.join(format!("{tag}-{asset}"));
    fs::write(&path, &bytes).map_err(|e| e.to_string())?;

    let checksums = fetch_checksums_from_base(&active_base, tag);
    verify_downloaded_asset(&path, asset, checksums.as_deref())?;
    Ok(path)
}

fn download_asset_with_fallback(
    tag: &str,
    asset: &str,
    mirror: Option<&str>,
    fallback_download_base: &str,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<(Vec<u8>, String), String> {
    if let Some(m) = mirror.map(str::trim).filter(|s| !s.is_empty()) {
        let mirror_base = format!("{}/download", m.trim_end_matches('/'));
        let mirror_url = release_download_url_from(&mirror_base, tag, asset);
        match fetch_asset_bytes_from_url(&mirror_url, &mut *on_progress) {
            Ok(bytes) => return Ok((bytes, mirror_base)),
            Err(err) => {
                log::warn!(
                    "update mirror asset download failed ({err}); falling back to GitHub Releases"
                );
            }
        }
    }
    let fallback_url = release_download_url_from(fallback_download_base, tag, asset);
    let bytes = fetch_asset_bytes_from_url(&fallback_url, on_progress)?;
    Ok((bytes, fallback_download_base.to_string()))
}

fn fetch_checksums_from_base(base: &str, tag: &str) -> Option<String> {
    let url = release_download_url_from(base, tag, CHECKSUMS_NAME);
    let bytes = fetch_asset_bytes_from_url(&url, |_, _| {}).ok()?;
    String::from_utf8(bytes).ok()
}

fn verify_downloaded_asset(
    path: &Path,
    asset: &str,
    checksums_text: Option<&str>,
) -> Result<(), String> {
    let Some(text) = checksums_text else {
        let _ = fs::remove_file(path);
        return Err("the release carries no SHA256SUMS; not installing unverified bytes".into());
    };
    let Some(expected) = parse_checksum_line(text, asset) else {
        let _ = fs::remove_file(path);
        return Err(format!(
            "SHA256SUMS has no SHA-256 entry for {asset}; not installing unverified bytes"
        ));
    };
    let Some(got) = file_sha256(path) else {
        let _ = fs::remove_file(path);
        return Err("could not verify the download (could not hash it)".into());
    };
    if !got.eq_ignore_ascii_case(&expected) {
        let _ = fs::remove_file(path);
        return Err(format!("checksum mismatch: expected {expected}, got {got}"));
    }
    Ok(())
}

fn parse_checksum_line(text: &str, asset: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let trimmed = line.trim();
        let (hash, rest) = trimmed.split_once(char::is_whitespace)?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let name = rest.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.strip_prefix("./").unwrap_or(name);
        (name == asset).then(|| hash.to_string())
    })
}

fn file_sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut ctx = Sha256Context::new(&SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let digest = ctx.finish();
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        out.push_str(&format!("{byte:02x}"));
    }
    Some(out)
}

#[cfg(test)]
#[path = "updater_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "updater_mirror_tests.rs"]
mod mirror_tests;

#[cfg(test)]
#[path = "updater_windows_tests.rs"]
mod windows_tests;
