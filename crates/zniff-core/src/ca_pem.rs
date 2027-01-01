//! CA data directory resolution, PEM/DER parsing, hostname probing, and cert directory lookup.

use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use rcgen::SanType;
use rustc_hash::FxHashSet;
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};

pub(super) const CA_NAME: &str = "zniff CA";
/// The previous product name. Still removed so an already-trusted root does not linger.
#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
pub(super) const LEGACY_CA_NAME: &str = "Snoop CA";

static DATA_DIR_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);
#[cfg(test)]
thread_local! {
    static TEST_MOBILE_DATA_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    Macos,
    Windows,
    Ios,
    Android,
    Linux,
}

#[allow(dead_code)]
pub const fn current_platform_kind() -> PlatformKind {
    #[cfg(target_os = "macos")]
    {
        PlatformKind::Macos
    }
    #[cfg(target_os = "windows")]
    {
        PlatformKind::Windows
    }
    #[cfg(target_os = "ios")]
    {
        PlatformKind::Ios
    }
    #[cfg(target_os = "android")]
    {
        PlatformKind::Android
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        PlatformKind::Linux
    }
}

/// Overrides [`data_dir`] for the current process (used by `--data-dir`).
pub fn set_data_dir_override(dir: impl Into<PathBuf>) {
    let path = dir.into();
    if !path.as_os_str().is_empty() {
        *DATA_DIR_OVERRIDE
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(path);
    }
}

#[cfg(test)]
pub(super) fn set_mobile_data_dir_inner(path: PathBuf) {
    if path.as_os_str().is_empty() {
        return;
    }
    TEST_MOBILE_DATA_DIR.with(|slot| {
        *slot.borrow_mut() = Some(path);
    });
}

#[cfg(test)]
fn get_mobile_data_dir() -> Option<PathBuf> {
    TEST_MOBILE_DATA_DIR.with(|slot| slot.borrow().clone())
}

#[cfg(test)]
pub fn clear_mobile_data_dir_for_test() {
    TEST_MOBILE_DATA_DIR.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

#[cfg(test)]
pub(super) fn resolve_custom_data_dir(
    override_dir: Option<&Path>,
    env_dir: Option<&str>,
) -> Option<PathBuf> {
    resolve_data_dir_with(override_dir, None, env_dir)
}

fn resolve_data_dir_with(
    override_dir: Option<&Path>,
    mobile_dir: Option<&Path>,
    env_dir: Option<&str>,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = mobile_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir.to_path_buf());
    }
    let trimmed = env_dir?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

pub fn default_platform_data_dir_for(
    kind: PlatformKind,
    home: Option<&str>,
    xdg_data_home: Option<&str>,
    appdata: Option<&str>,
) -> PathBuf {
    match kind {
        PlatformKind::Macos | PlatformKind::Ios => {
            let base = home.filter(|s| !s.is_empty()).unwrap_or(".");
            PathBuf::from(base).join("Library/Application Support/zniff")
        }
        PlatformKind::Windows => {
            let base = appdata.filter(|s| !s.is_empty()).unwrap_or(".");
            PathBuf::from(base).join("zniff")
        }
        PlatformKind::Android => {
            let base = home.filter(|s| !s.trim().is_empty()).unwrap_or(".");
            PathBuf::from(base).join("zniff")
        }
        PlatformKind::Linux => {
            if let Some(xdg) = xdg_data_home.filter(|s| !s.is_empty()) {
                return PathBuf::from(xdg).join("zniff");
            }
            let base = home.filter(|s| !s.is_empty()).unwrap_or(".");
            PathBuf::from(base).join(".local/share/zniff")
        }
    }
}

pub(super) fn default_platform_data_dir() -> PathBuf {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let home = std::env::var("HOME").ok();
        default_platform_data_dir_for(current_platform_kind(), home.as_deref(), None, None)
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var("APPDATA").ok();
        default_platform_data_dir_for(PlatformKind::Windows, None, None, appdata.as_deref())
    }
    #[cfg(target_os = "android")]
    {
        let home = std::env::var("HOME").ok();
        default_platform_data_dir_for(PlatformKind::Android, home.as_deref(), None, None)
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        let xdg = std::env::var("XDG_DATA_HOME").ok();
        let home = std::env::var("HOME").ok();
        default_platform_data_dir_for(PlatformKind::Linux, home.as_deref(), xdg.as_deref(), None)
    }
}

pub(super) fn default_data_dir() -> PathBuf {
    if crate::is_test_isolation() {
        static TEST_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        TEST_DATA_DIR
            .get_or_init(|| {
                std::env::temp_dir().join(format!("zniff-test-data-{}", std::process::id()))
            })
            .clone()
    } else {
        default_platform_data_dir()
    }
}

pub fn data_dir() -> PathBuf {
    let override_dir = DATA_DIR_OVERRIDE
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone();
    #[cfg(test)]
    let mobile_dir = get_mobile_data_dir();
    #[cfg(not(test))]
    let mobile_dir: Option<PathBuf> = None;
    let env_dir = std::env::var("ZNIFF_DATA_DIR").ok();
    resolve_data_dir_with(
        override_dir.as_deref(),
        mobile_dir.as_deref(),
        env_dir.as_deref(),
    )
    .unwrap_or_else(default_data_dir)
}

pub(super) fn normalize_ca_host(host: &str) -> String {
    host.trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

pub(super) fn san_for(host: &str) -> Result<SanType> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(SanType::IpAddress(ip));
    }
    let name = host
        .try_into()
        .map_err(|err| anyhow::anyhow!("主机名不能写入证书 {host}: {err}"))?;
    Ok(SanType::DnsName(name))
}

pub(super) fn ca_der_from_pem(pem: &str) -> Result<CertificateDer<'static>> {
    let mut certs = certs_from_pem(pem)?;
    if certs.is_empty() {
        anyhow::bail!("PEM 中未找到 CERTIFICATE 块");
    }
    Ok(certs.swap_remove(0))
}

pub(super) fn default_ca_common_name() -> String {
    format_ca_common_name(detect_short_hostname().as_deref())
}

pub(super) fn format_ca_common_name(host: Option<&str>) -> String {
    let Some(raw) = host else {
        return CA_NAME.to_string();
    };
    let cleaned: String = raw
        .trim()
        .trim_end_matches('.')
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '(' && *ch != ')')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return CA_NAME.to_string();
    }
    let short = &trimmed[..trimmed.floor_char_boundary(32)];
    format!("{CA_NAME} ({short})")
}

pub fn should_probe_hostname(kind: PlatformKind) -> bool {
    !matches!(kind, PlatformKind::Ios | PlatformKind::Android)
}

fn detect_short_hostname() -> Option<String> {
    if !should_probe_hostname(current_platform_kind()) {
        return None;
    }
    #[cfg(target_os = "linux")]
    if let Ok(name) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    #[cfg(all(unix, not(any(target_os = "ios", target_os = "android"))))]
    if let Ok(output) = std::process::Command::new("hostname").arg("-s").output()
        && output.status.success()
    {
        let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        std::env::var("HOSTNAME")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        None
    }
}

pub fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first_len, rest) = rest.split_first()?;
    let (len, rest) = if first_len & 0x80 == 0 {
        (first_len as usize, rest)
    } else {
        let count = (first_len & 0x7f) as usize;
        if count == 0 || count > std::mem::size_of::<usize>() || rest.len() < count {
            return None;
        }
        let mut len = 0usize;
        for &b in &rest[..count] {
            len = (len << 8) | (b as usize);
        }
        (len, &rest[count..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

pub fn extract_spki_der(cert_der: &[u8]) -> Option<&[u8]> {
    let (cert_tag, cert_body, _) = read_der_tlv(cert_der)?;
    if cert_tag != 0x30 {
        return None;
    }
    let (tbs_tag, mut tbs_rest, _) = read_der_tlv(cert_body)?;
    if tbs_tag != 0x30 {
        return None;
    }
    if let Some((0xa0, _, next)) = read_der_tlv(tbs_rest) {
        tbs_rest = next;
    }
    // Skip serialNumber, signature, issuer, validity, subject (5 TLVs).
    for _ in 0..5 {
        let (_, _, next) = read_der_tlv(tbs_rest)?;
        tbs_rest = next;
    }
    let spki_start = tbs_rest;
    let (spki_tag, _, after_spki) = read_der_tlv(spki_start)?;
    if spki_tag != 0x30 {
        return None;
    }
    Some(&spki_start[..spki_start.len() - after_spki.len()])
}

pub fn extract_ca_common_name(ca_der: &CertificateDer<'_>) -> Option<String> {
    let (cert_tag, cert_body, _) = read_der_tlv(ca_der.as_ref())?;
    if cert_tag != 0x30 {
        return None;
    }
    let (tbs_tag, mut tbs_rest, _) = read_der_tlv(cert_body)?;
    if tbs_tag != 0x30 {
        return None;
    }
    // Optional explicit [0] version
    if let Some((0xa0, _, next)) = read_der_tlv(tbs_rest) {
        tbs_rest = next;
    }
    // Skip serialNumber, signature, issuer, validity (4 TLVs)
    for _ in 0..4 {
        let (_, _, next) = read_der_tlv(tbs_rest)?;
        tbs_rest = next;
    }
    let (subj_tag, mut subj_rest, _) = read_der_tlv(tbs_rest)?;
    if subj_tag != 0x30 {
        return None;
    }
    // Walk RDN SEQUENCE -> SET (0x31) -> AttributeTypeAndValue SEQUENCE (0x30)
    while let Some((rdn_tag, mut rdn_rest, next_rdn)) = read_der_tlv(subj_rest) {
        subj_rest = next_rdn;
        if rdn_tag != 0x31 {
            continue;
        }
        while let Some((atv_tag, atv_body, next_atv)) = read_der_tlv(rdn_rest) {
            rdn_rest = next_atv;
            if atv_tag != 0x30 {
                continue;
            }
            let Some((oid_tag, oid_bytes, val_rest)) = read_der_tlv(atv_body) else {
                continue;
            };
            // OID 2.5.4.3 (id-at-commonName) = 0x55 0x04 0x03
            if oid_tag == 0x06 && oid_bytes == [0x55, 0x04, 0x03] {
                let (val_tag, val_bytes, _) = read_der_tlv(val_rest)?;
                // UTF8String (0x0c), PrintableString (0x13), T61String (0x14), IA5String (0x16)
                if matches!(val_tag, 0x0c | 0x13 | 0x14 | 0x16)
                    && let Ok(text) = std::str::from_utf8(val_bytes)
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

pub(super) fn scan_cert_dir_files(dir: &Path) -> FxHashSet<String> {
    let mut files = FxHashSet::default();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let is_file = entry
                .file_type()
                .ok()
                .is_some_and(|ft| ft.is_file() || (ft.is_symlink() && entry.path().is_file()));
            if is_file && let Some(name) = entry.file_name().to_str() {
                files.insert(name.to_string());
            }
        }
    }
    files
}

pub(super) fn lookup_custom_cert_in_set(
    certs_dir: &Path,
    files: &FxHashSet<String>,
    host: &str,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let lower = normalize_ca_host(host);
    if lower.is_empty() {
        return None;
    }
    let parent = lower
        .split_once('.')
        .map(|(_, p)| p)
        .filter(|p| !p.is_empty());
    let mut stems = [Some(lower.clone()), None, None];
    if let Some(p) = parent {
        stems[1] = Some(format!("_wildcard.{p}"));
        stems[2] = Some(format!("*.{p}"));
    }
    for stem in stems.into_iter().flatten() {
        let key_name = format!("{stem}.key");
        let has_key = files.contains(&key_name);
        for ext in ["crt", "pem"] {
            let cert_name = format!("{stem}.{ext}");
            if files.contains(&cert_name) {
                let cert_path = certs_dir.join(cert_name);
                if has_key {
                    return Some((cert_path, Some(certs_dir.join(key_name))));
                }
                if ext == "pem" {
                    return Some((cert_path, None));
                }
            }
        }
    }
    None
}

pub(super) fn load_custom_cert_pair(
    cert_path: &Path,
    key_path: Option<&Path>,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let cert_pem = fs::read_to_string(cert_path)
        .with_context(|| format!("读取证书文件 {}", cert_path.display()))?;
    let certs =
        certs_from_pem(&cert_pem).with_context(|| format!("解析证书链 {}", cert_path.display()))?;
    if certs.is_empty() {
        anyhow::bail!("证书文件 {} 中未找到 CERTIFICATE", cert_path.display());
    }
    let key = match key_path {
        Some(kp) => {
            let key_pem =
                fs::read_to_string(kp).with_context(|| format!("读取私钥文件 {}", kp.display()))?;
            key_from_pem(&key_pem).with_context(|| format!("解析私钥 {}", kp.display()))?
        }
        None => key_from_pem(&cert_pem)
            .with_context(|| format!("解析合并 PEM 私钥 {}", cert_path.display()))?,
    };
    Ok((certs, key))
}

pub fn certs_from_pem(pem: &str) -> Result<Vec<CertificateDer<'static>>> {
    let mut certs = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            inside = true;
            current.clear();
        } else if trimmed == "-----END CERTIFICATE-----" {
            if inside {
                let bytes = base64_decode::decode(&current).context("解析证书 PEM Base64")?;
                certs.push(CertificateDer::from(bytes));
                inside = false;
                current.clear();
            }
        } else if inside && !trimmed.starts_with('-') && !trimmed.is_empty() {
            current.push_str(trimmed);
        }
    }
    Ok(certs)
}

pub fn key_from_pem(pem: &str) -> Result<PrivateKeyDer<'static>> {
    let mut current = String::new();
    let mut kind: Option<&str> = None;
    let mut has_encrypted_pkcs8 = false;
    let mut has_legacy_encrypted = false;
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN ENCRYPTED PRIVATE KEY-----"
            || (trimmed.starts_with("-----BEGIN ") && trimmed.contains("ENCRYPTED PRIVATE KEY"))
        {
            has_encrypted_pkcs8 = true;
        }
        if kind.is_none() {
            kind = match trimmed {
                "-----BEGIN PRIVATE KEY-----" => Some("PKCS8"),
                "-----BEGIN RSA PRIVATE KEY-----" => Some("PKCS1"),
                "-----BEGIN EC PRIVATE KEY-----" => Some("SEC1"),
                _ => None,
            };
            if kind.is_some() {
                current.clear();
            }
        } else if trimmed.starts_with("-----END ") && trimmed.ends_with("PRIVATE KEY-----") {
            if has_legacy_encrypted {
                anyhow::bail!(
                    "私钥已加密（Proc-Type: 4,ENCRYPTED），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl rsa -in encrypted.key -out decrypted.key）"
                );
            }
            let bytes = base64_decode::decode(&current).context("解析私钥 PEM Base64")?;
            return Ok(match kind.unwrap_or("PKCS8") {
                "PKCS1" => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(bytes)),
                "SEC1" => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(bytes)),
                _ => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(bytes)),
            });
        } else if kind.is_some() && trimmed.starts_with("Proc-Type: 4,ENCRYPTED") {
            has_legacy_encrypted = true;
        } else if !trimmed.starts_with('-') && !trimmed.is_empty() {
            current.push_str(trimmed);
        }
    }
    if has_encrypted_pkcs8 {
        anyhow::bail!(
            "私钥已加密（ENCRYPTED PRIVATE KEY），zniff 暂不支持加密私钥；请先解密后再配置（例如：openssl pkcs8 -in encrypted.key -out decrypted.key）"
        );
    }
    anyhow::bail!("PEM 中未找到私钥块（PRIVATE KEY / RSA PRIVATE KEY / EC PRIVATE KEY）")
}

/// Tiny base64 decoder so the CA module does not take another dependency.
mod base64_decode {
    use anyhow::{Result, bail};

    pub fn decode(text: &str) -> Result<Vec<u8>> {
        fn val(byte: u8) -> Result<u8> {
            Ok(match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => bail!("CA PEM 里有非法字符"),
            })
        }
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
        let mut i = 0;
        while i + 4 <= bytes.len() {
            let (a, b, c, d) = (bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]);
            let av = val(a)?;
            let bv = val(b)?;
            out.push((av << 2) | (bv >> 4));
            if c != b'=' {
                let cv = val(c)?;
                out.push((bv << 4) | (cv >> 2));
                if d != b'=' {
                    let dv = val(d)?;
                    out.push((cv << 6) | dv);
                }
            }
            i += 4;
        }
        Ok(out)
    }
}

pub(super) fn write_secret(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    Ok(())
}
