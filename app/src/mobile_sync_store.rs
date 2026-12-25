//! Persisted mobile device registry (`0600`), crypto token hashing, and pairing URI helpers.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zniff_core::ca::Ca;

use crate::mobile_sync::PairedDevicePublic;

const STORE_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PairedDeviceRecord {
    pub(crate) device_id: String,
    pub(crate) device_name: String,
    #[serde(default)]
    pub(crate) platform: String,
    pub(crate) token_hash: String,
    pub(crate) paired_at: u64,
    pub(crate) last_seen_at: u64,
}

impl PairedDeviceRecord {
    pub(crate) fn to_public(&self) -> PairedDevicePublic {
        PairedDevicePublic {
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            device_label: format_device_label(&self.device_name),
            platform: self.platform.clone(),
            paired_at: self.paired_at,
            last_seen_at: self.last_seen_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PersistedSyncStore {
    pub(crate) version: u32,
    pub(crate) instance_id: String,
    #[serde(default)]
    pub(crate) devices: Vec<PairedDeviceRecord>,
}

pub fn format_device_label(device_name: &str) -> String {
    let clean = sanitize_device_name(device_name);
    format!("{clean} · 协同")
}

pub(crate) fn sanitize_device_name(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|&c| !c.is_control() && c != '(' && c != ')')
        .take(64)
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "Mobile Device".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn sanitize_platform(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ios" | "ipados" => "ios".to_string(),
        "android" => "android".to_string(),
        other => other
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(16)
            .collect(),
    }
}

pub fn ca_fingerprint_hex(ca: &Ca) -> String {
    let der = ca.cert_der();
    let bytes = zniff_core::ca::cert_sha256_bytes(der.as_ref());
    hex_encode(&bytes)
}

#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn ca_fingerprint_colon(ca: &Ca) -> String {
    let der = ca.cert_der();
    zniff_core::ca::cert_sha256_fingerprint(der.as_ref())
}

pub fn desktop_device_name() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(name) = std::env::var("HOSTNAME")
            && !name.trim().is_empty()
        {
            return sanitize_device_name(&name);
        }
        #[cfg(unix)]
        if let Some(name) = unix_hostname() {
            return sanitize_device_name(&name);
        }
    }
    "zniff Desktop".to_string()
}

#[cfg(unix)]
fn unix_hostname() -> Option<String> {
    let mut buf = [0_u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..end]).trim().to_string();
    let short = text.split('.').next().unwrap_or(&text).trim();
    (!short.is_empty()).then(|| short.to_string())
}

pub(crate) fn default_candidate_ips() -> Vec<String> {
    let mut ips: Vec<String> = crate::lan_addrs::lan_addrs()
        .into_iter()
        .filter(|a| crate::lan_addrs::lan_rank(a) < 9)
        .map(|a| a.ip.to_string())
        .collect();
    if ips.is_empty() {
        ips.push(Ipv4Addr::LOCALHOST.to_string());
    }
    ips
}

pub(crate) fn store_path_for(ca_dir: &Path) -> PathBuf {
    let name = if crate::config::is_dev_mode() {
        "mobile-sync.dev.json"
    } else {
        "mobile-sync.json"
    };
    ca_dir.join(name)
}

pub(crate) fn load_or_init_store(path: &Path) -> PersistedSyncStore {
    if let Ok(bytes) = fs::read(path)
        && let Ok(parsed) = serde_json::from_slice::<PersistedSyncStore>(&bytes)
        && !parsed.instance_id.trim().is_empty()
    {
        return parsed;
    }
    PersistedSyncStore {
        version: STORE_VERSION,
        instance_id: new_uuid_v4(),
        devices: Vec::new(),
    }
}

pub(crate) fn save_store(path: &Path, store: &PersistedSyncStore) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(store)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    {
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn parse_bearer_token(header: &str) -> Option<&str> {
    let trimmed = header.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}

pub(crate) fn constant_time_str(left: &str, right: &str) -> bool {
    let l = left.as_bytes();
    let r = right.as_bytes();
    let mut diff = l.len() ^ r.len();
    let max = l.len().max(r.len());
    for idx in 0..max {
        let a = l.get(idx).copied().unwrap_or(0);
        let b = r.get(idx).copied().unwrap_or(0);
        diff |= usize::from(a ^ b);
    }
    diff == 0
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(digest(&SHA256, bytes).as_ref())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(crate) fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0_u8; num_bytes];
    if SystemRandom::new().fill(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            .to_le_bytes();
        for (idx, b) in bytes.iter_mut().enumerate() {
            *b = nanos[idx % nanos.len()];
        }
    }
    hex_encode(&bytes)
}

/// Generates a 6-digit numeric pairing PIN using cryptographic randomness without modulo bias.
pub(crate) fn random_six_digit_code() -> String {
    let rng = SystemRandom::new();
    let mut buf = [0_u8; 4];
    for _ in 0..64 {
        if rng.fill(&mut buf).is_ok() {
            let val = u32::from_le_bytes(buf);
            if val < 4_294_000_000 {
                return format!("{:06}", val % 1_000_000);
            }
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:06}", (nanos ^ (nanos >> 17)) % 1_000_000)
}

pub(crate) fn normalize_six_digit_pin(raw: &str) -> Option<String> {
    let digits: String = raw
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && *ch != '-')
        .collect();
    if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit()) {
        Some(digits)
    } else {
        None
    }
}

pub(crate) fn new_uuid_v4() -> String {
    let mut b = [0_u8; 16];
    let _ = SystemRandom::new().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

pub(crate) fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn pct_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn pct_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&raw[idx + 1..idx + 3], 16)
        {
            out.push(byte);
            idx += 3;
            continue;
        }
        out.push(if bytes[idx] == b'+' { b' ' } else { bytes[idx] });
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_or_init_store_keeps_missing_store_in_memory_until_saved() {
        let dir = std::env::temp_dir().join(format!(
            "zniff-sync-store-{}-{}",
            std::process::id(),
            new_uuid_v4()
        ));
        let path = dir.join("mobile-sync.json");

        let fresh = load_or_init_store(&path);
        assert_eq!(fresh.version, STORE_VERSION);
        assert!(!fresh.instance_id.is_empty());
        assert!(fresh.devices.is_empty());
        assert!(
            !path.exists(),
            "missing mobile-sync.json should not trigger startup fsync/write"
        );

        save_store(&path, &fresh).unwrap();
        assert!(path.is_file());
        let reloaded = load_or_init_store(&path);
        assert_eq!(reloaded.instance_id, fresh.instance_id);

        let _ = fs::remove_dir_all(&dir);
    }
}
