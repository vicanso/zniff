//! Thread-safe, runtime-reconfigurable NSS `SSLKEYLOGFILE` writer for `rustls`.

#[cfg(not(target_arch = "wasm32"))]
use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::{File, OpenOptions};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
use anyhow::{Context, Result};

/// Normalizes a configured `SSLKEYLOGFILE` path, returning `None` when blank.
pub fn normalize_keylog_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Formats one NSS Key Log line (`<LABEL> <client_random_hex> <secret_hex>\n`).
pub fn format_nss_keylog_line(label: &str, client_random: &[u8], secret: &[u8]) -> String {
    let cap = label.len() + 3 + client_random.len() * 2 + secret.len() * 2;
    let mut out = String::with_capacity(cap);
    out.push_str(label);
    out.push(' ');
    push_hex_lower(&mut out, client_random);
    out.push(' ');
    push_hex_lower(&mut out, secret);
    out.push('\n');
    out
}

fn push_hex_lower(dst: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in bytes {
        dst.push(HEX[(b >> 4) as usize] as char);
        dst.push(HEX[(b & 0x0f) as usize] as char);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct KeyLogState {
    path: Option<PathBuf>,
    file: Option<File>,
}

/// Dynamic [`rustls::KeyLog`] sink shared by MITM server configs and upstream client configs.
///
/// The enabled flag is checked lock-free via [`AtomicBool`], so disabled sessions
/// add zero mutex or I/O overhead on TLS handshakes. Updating the target path
/// flushes/drops the previous handle and immediately switches subsequent TLS
/// handshakes (including already-cached `ServerConfig` / `ClientConfig` instances).
#[cfg(not(target_arch = "wasm32"))]
pub struct TlsKeyLogger {
    enabled: AtomicBool,
    state: Mutex<KeyLogState>,
}

#[cfg(not(target_arch = "wasm32"))]
impl fmt::Debug for TlsKeyLogger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsKeyLogger")
            .field("enabled", &self.is_enabled())
            .field("path", &self.path())
            .finish()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TlsKeyLogger {
    /// Creates an initially disabled key logger.
    pub fn new_disabled() -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(false),
            state: Mutex::new(KeyLogState::default()),
        })
    }

    /// Creates a key logger configured with an optional initial file path.
    pub fn with_path(path: Option<PathBuf>) -> Result<Arc<Self>> {
        let logger = Self::new_disabled();
        logger.set_path(path)?;
        Ok(logger)
    }

    /// Returns whether key logging is currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Returns the active keylog file path, if configured.
    pub fn path(&self) -> Option<PathBuf> {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .path
            .clone()
    }

    /// Returns the active keylog file path as a UTF-8 string (empty when disabled).
    pub fn path_string(&self) -> String {
        self.path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Updates or disables the active `SSLKEYLOGFILE` destination at runtime.
    ///
    /// When `path` is `Some`, opens (or creates) the file eagerly so invalid or
    /// unwritable paths fail fast before mutating active logging state.
    pub fn set_path(&self, path: Option<PathBuf>) -> Result<()> {
        let normalized = path.and_then(|p| {
            let text = p.to_string_lossy();
            normalize_keylog_path(&text).map(PathBuf::from)
        });
        let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        if guard.path == normalized {
            if let Some(ref existing) = normalized
                && guard.file.is_none()
            {
                guard.file = Some(open_keylog_append(existing)?);
            }
            self.enabled.store(normalized.is_some(), Ordering::Release);
            return Ok(());
        }
        match normalized {
            None => {
                guard.file = None;
                guard.path = None;
                self.enabled.store(false, Ordering::Release);
                Ok(())
            }
            Some(next_path) => {
                let next_file = open_keylog_append(&next_path)?;
                guard.file = Some(next_file);
                guard.path = Some(next_path);
                self.enabled.store(true, Ordering::Release);
                Ok(())
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_keylog_append(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建 TLS 密钥日志目录 {}", parent.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("打开 TLS 密钥日志文件 {}", path.display()))
}

#[cfg(not(target_arch = "wasm32"))]
impl rustls::KeyLog for TlsKeyLogger {
    fn will_log(&self, _label: &str) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    fn log(&self, label: &str, client_random: &[u8], secret: &[u8]) {
        if !self.will_log(label) {
            return;
        }
        let line = format_nss_keylog_line(label, client_random, secret);
        let mut guard = self.state.lock().unwrap_or_else(|err| err.into_inner());
        let Some(path) = guard.path.clone() else {
            return;
        };
        if guard.file.is_none() {
            match open_keylog_append(&path) {
                Ok(file) => guard.file = Some(file),
                Err(_) => return,
            }
        }
        if let Some(file) = guard.file.as_mut() {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_nss_keylog_lines_in_lowercase_hex() {
        let line = format_nss_keylog_line("CLIENT_RANDOM", &[0x0a, 0xff], &[0x12, 0x34, 0xbc]);
        assert_eq!(line, "CLIENT_RANDOM 0aff 1234bc\n");
    }

    #[test]
    fn normalizes_blank_and_whitespace_paths() {
        assert_eq!(normalize_keylog_path(""), None);
        assert_eq!(normalize_keylog_path("   \n\t "), None);
        assert_eq!(
            normalize_keylog_path("  /tmp/zniff.keys  "),
            Some("/tmp/zniff.keys".into())
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn key_logger_switches_paths_and_disables_cleanly_at_runtime() {
        use rustls::KeyLog;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "zniff-tls-keylog-unit-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path_a = root.join("nested").join("keys-a.log");
        let path_b = root.join("keys-b.log");

        let logger = TlsKeyLogger::new_disabled();
        assert!(!logger.will_log("CLIENT_RANDOM"));
        logger.log("CLIENT_RANDOM", &[1, 2], &[3, 4]);
        assert!(!path_a.exists());

        logger.set_path(Some(path_a.clone())).unwrap();
        assert!(logger.will_log("CLIENT_HANDSHAKE_TRAFFIC_SECRET"));
        logger.log("CLIENT_HANDSHAKE_TRAFFIC_SECRET", &[0xaa], &[0xbb]);

        // Unwritable directory path fails cleanly without clobbering active logging.
        let err = logger.set_path(Some(root.clone()));
        assert!(err.is_err());
        assert_eq!(logger.path().as_deref(), Some(path_a.as_path()));
        logger.log("SERVER_HANDSHAKE_TRAFFIC_SECRET", &[0xcc], &[0xdd]);

        logger.set_path(Some(path_b.clone())).unwrap();
        logger.log("CLIENT_TRAFFIC_SECRET_0", &[0x01], &[0x02]);

        logger.set_path(None).unwrap();
        assert!(!logger.will_log("CLIENT_RANDOM"));
        logger.log("SERVER_TRAFFIC_SECRET_0", &[0x03], &[0x04]);

        let text_a = std::fs::read_to_string(&path_a).unwrap();
        let text_b = std::fs::read_to_string(&path_b).unwrap();
        assert_eq!(
            text_a,
            "CLIENT_HANDSHAKE_TRAFFIC_SECRET aa bb\nSERVER_HANDSHAKE_TRAFFIC_SECRET cc dd\n"
        );
        assert_eq!(text_b, "CLIENT_TRAFFIC_SECRET_0 01 02\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
