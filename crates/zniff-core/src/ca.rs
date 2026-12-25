//! Root CA stored in the user data directory, and per-host leaf certificates.
//!
//! The root is installed into the current user's trust store and kept when
//! the app exits. The private key stays in that directory.

use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

#[path = "ca_mobile.rs"]
mod ca_mobile;
#[allow(unused_imports)]
pub use ca_mobile::*;

pub use crate::external_ca::ExternalCaSummary;
use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::ServerConfig;
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};

const CA_NAME: &str = "zniff CA";
/// The previous product name. Still removed so an already-trusted root does not linger.
#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
const LEGACY_CA_NAME: &str = "Snoop CA";

const MAX_CACHED_LEAVES: usize = 512;
const MAX_CACHED_CUSTOM_CERTS: usize = 64;
const CUSTOM_CERT_DIR_TTL: std::time::Duration = if cfg!(test) {
    std::time::Duration::ZERO
} else {
    std::time::Duration::from_secs(2)
};

#[derive(Default)]
struct DirCertCache {
    checked_at: Option<std::time::Instant>,
    dir_mtime: Option<std::time::SystemTime>,
    files: FxHashSet<String>,
}

struct CachedLeaf {
    base: ServerConfig,
    h1: Arc<ServerConfig>,
    h2: Arc<ServerConfig>,
    used_seq: AtomicU64,
}

struct CachedCustomCert {
    cert_path: PathBuf,
    key_path: Option<PathBuf>,
    cert_mtime: std::time::SystemTime,
    key_mtime: Option<std::time::SystemTime>,
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

struct ActiveRoot {
    ca_name: String,
    cert_path: PathBuf,
    issuer: Issuer<'static, KeyPair>,
    ca_der: CertificateDer<'static>,
    session_storage: Arc<dyn rustls::server::StoresServerSessions>,
    external: Option<ExternalCaSummary>,
}

pub struct Ca {
    dir: PathBuf,
    active: RwLock<ActiveRoot>,
    root_epoch: AtomicU64,
    /// Shared ECDSA P-256 keypair reused across MITM leaf certificates so
    /// per-host leaf generation avoids expensive CSPRNG/keypair generation
    /// inside or outside `leaves` lock.
    leaf_key: KeyPair,
    leaf_key_der: Vec<u8>,
    leaf_spki_der: Vec<u8>,
    leaf_seq: AtomicU64,
    leaves: RwLock<FxHashMap<String, CachedLeaf>>,
    custom_certs: Mutex<Vec<CachedCustomCert>>,
    server_cert_dir: RwLock<DirCertCache>,
    client_cert_dir: RwLock<DirCertCache>,
}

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
fn set_mobile_data_dir_inner(path: PathBuf) {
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
fn resolve_custom_data_dir(override_dir: Option<&Path>, env_dir: Option<&str>) -> Option<PathBuf> {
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

fn default_platform_data_dir() -> PathBuf {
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

fn default_data_dir() -> PathBuf {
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

pub struct ClientIdentity {
    pub certs: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
    pub cert_path: PathBuf,
    pub key_path: Option<PathBuf>,
}

impl Ca {
    /// Injects the mobile sandbox data directory (iOS App Group or Android `filesDir`).
    #[cfg(test)]
    pub fn set_mobile_data_dir(dir: impl Into<PathBuf>) {
        set_mobile_data_dir_inner(dir.into());
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&data_dir())
    }

    /// Opens or initializes a CA inside an explicit directory (e.g. mobile sandbox path).
    #[allow(dead_code)]
    pub fn open_in_dir(dir: impl AsRef<Path>) -> Result<Self> {
        Self::open(dir.as_ref())
    }

    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).with_context(|| format!("创建 {}", dir.display()))?;
        let cert_path = dir.join("ca.crt");
        let key_path = dir.join("ca.key");
        if cert_path.exists() && key_path.exists() {
            let cert_pem = fs::read_to_string(&cert_path)?;
            let key_pem = fs::read_to_string(&key_path)?;
            return Self::from_pem(dir.to_path_buf(), cert_pem, key_pem);
        }
        Self::generate(dir)
    }

    fn generate(dir: &Path) -> Result<Self> {
        let (cert_pem, key_pem) = generate_ca_pem_pair(dir)?;
        Self::from_pem(dir.to_path_buf(), cert_pem, key_pem)
    }

    fn from_pem(dir: PathBuf, cert_pem: String, key_pem: String) -> Result<Self> {
        crate::tls_provider::install_default_crypto_provider();
        let active = build_builtin_root(&dir, &cert_pem, &key_pem)?;
        let leaf_key = KeyPair::generate().context("生成叶子证书密钥")?;
        let leaf_key_der = leaf_key.serialize_der();
        let leaf_spki_der = CertificateParams::default()
            .self_signed(&leaf_key)
            .ok()
            .and_then(|cert| extract_spki_der(cert.der().as_ref()).map(ToOwned::to_owned))
            .unwrap_or_default();
        Ok(Self {
            dir,
            active: RwLock::new(active),
            root_epoch: AtomicU64::new(0),
            leaf_key,
            leaf_key_der,
            leaf_spki_der,
            leaf_seq: AtomicU64::new(0),
            leaves: RwLock::new(FxHashMap::default()),
            custom_certs: Mutex::new(Vec::new()),
            server_cert_dir: RwLock::new(DirCertCache::default()),
            client_cert_dir: RwLock::new(DirCertCache::default()),
        })
    }

    pub fn ca_name(&self) -> String {
        self.active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .ca_name
            .clone()
    }

    pub fn cert_path(&self) -> PathBuf {
        self.active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .cert_path
            .clone()
    }

    pub fn is_external(&self) -> bool {
        self.active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .external
            .is_some()
    }

    pub fn external_source(&self) -> Option<ExternalCaSummary> {
        self.active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .external
            .clone()
    }

    /// Hot-switches leaf signing to a verified external CA, writing only its public cert to disk.
    pub fn switch_to_external(&self, loaded: crate::external_ca::LoadedExternalCa) -> Result<()> {
        let cert_path = self.dir.join("external-ca.crt");
        fs::write(&cert_path, loaded.cert_only_pem.as_bytes())
            .with_context(|| format!("写入外部证书公开文件 {}", cert_path.display()))?;
        let next = ActiveRoot {
            ca_name: loaded.summary.ca_name.clone(),
            cert_path,
            issuer: loaded.issuer,
            ca_der: loaded.ca_der,
            session_storage: rustls::server::ServerSessionMemoryCache::new(64),
            external: Some(loaded.summary),
        };
        self.replace_active_root(next);
        Ok(())
    }

    /// Hot-switches leaf signing back to zniff's own built-in CA.
    pub fn switch_to_builtin(&self) -> Result<()> {
        let next = load_or_generate_builtin_root(&self.dir)?;
        self.replace_active_root(next);
        let _ = fs::remove_file(self.dir.join("external-ca.crt"));
        Ok(())
    }

    fn replace_active_root(&self, next: ActiveRoot) {
        {
            let mut guard = self.active.write().unwrap_or_else(|err| err.into_inner());
            *guard = next;
            self.root_epoch.fetch_add(1, Ordering::Release);
        }
        self.leaves
            .write()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
    }

    pub fn trust_status(&self) -> CaStatus {
        trust_status(self)
    }

    /// Returns Base64-encoded SHA-256 SubjectPublicKeyInfo digests for the root CA
    /// and shared leaf keypair, suitable for Chromium's `--ignore-certificate-errors-spki-list`.
    pub fn spki_hashes_base64(&self) -> Vec<String> {
        let ca_der = self
            .active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .ca_der
            .clone();
        let mut hashes = Vec::new();
        for spki in [
            extract_spki_der(ca_der.as_ref()),
            (!self.leaf_spki_der.is_empty()).then_some(self.leaf_spki_der.as_slice()),
        ]
        .into_iter()
        .flatten()
        {
            let digest = ring::digest::digest(&ring::digest::SHA256, spki);
            let encoded = crate::session::base64_encode(digest.as_ref());
            if !hashes.contains(&encoded) {
                hashes.push(encoded);
            }
        }
        hashes
    }

    pub fn from_pem_pair(dir: PathBuf, cert_pem: String, key_pem: String) -> Result<Self> {
        Self::from_pem(dir, cert_pem, key_pem)
    }

    pub fn export_materials(&self) -> (String, CertificateDer<'static>, Vec<u8>) {
        let active = self.active.read().unwrap_or_else(|err| err.into_inner());
        (
            active.ca_name.clone(),
            active.ca_der.clone(),
            active.issuer.key().serialize_der(),
        )
    }

    #[allow(dead_code)]
    pub fn cert_der(&self) -> CertificateDer<'static> {
        self.active
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .ca_der
            .clone()
    }

    #[cfg(test)]
    pub fn server_config(&self, host: &str, alpn: &[u8]) -> Result<ServerConfig> {
        self.server_config_with_custom(host, alpn, None)
            .map(|cfg| (*cfg).clone())
    }

    pub fn server_config_with_custom(
        &self,
        host: &str,
        alpn: &[u8],
        custom: Option<(&Path, Option<&Path>)>,
    ) -> Result<Arc<ServerConfig>> {
        let dir_found;
        let effective_custom = match custom {
            Some(pair) => Some(pair),
            None => {
                dir_found = self.dir_custom_cert(host);
                dir_found
                    .as_ref()
                    .map(|(cert, key)| (cert.as_path(), key.as_deref()))
            }
        };
        if let Some((cert_path, key_path)) = effective_custom {
            let (certs, key) = self.load_cached_custom_cert_pair(cert_path, key_path)?;
            let mut config = crate::tls_provider::tls_server_config_builder()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .with_context(|| format!("组装自定义证书 {}", cert_path.display()))?;
            config.session_storage = Arc::clone(
                &self
                    .active
                    .read()
                    .unwrap_or_else(|err| err.into_inner())
                    .session_storage,
            );
            config.alpn_protocols = vec![alpn.to_vec()];
            return Ok(Arc::new(config));
        }
        self.leaf_config_arc(host, alpn)
    }

    /// Looks up a custom certificate in `<data_dir>/certs/` for `host`
    /// (exact `<host>.crt`/`.pem` + `.key`, or wildcard `_wildcard.<parent>` / `*.<parent>`).
    fn dir_custom_cert(&self, host: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        self.dir_custom_cert_in("certs", host)
    }

    pub fn has_client_cert_in_dir(&self, host: &str) -> bool {
        self.dir_custom_cert_in("client-certs", host).is_some()
    }

    pub fn client_identity_for_host(
        &self,
        host: &str,
        custom: Option<(&Path, Option<&Path>)>,
    ) -> Result<Option<ClientIdentity>> {
        let dir_found;
        let effective_custom = match custom {
            Some(pair) => Some(pair),
            None => {
                dir_found = self.dir_custom_cert_in("client-certs", host);
                dir_found
                    .as_ref()
                    .map(|(cert, key)| (cert.as_path(), key.as_deref()))
            }
        };
        let Some((cert_path, key_path)) = effective_custom else {
            return Ok(None);
        };
        let (certs, key) = self
            .load_cached_custom_cert_pair(cert_path, key_path)
            .with_context(|| match key_path {
                Some(kp) => format!(
                    "读取客户端证书 {}（私钥 {}）",
                    cert_path.display(),
                    kp.display()
                ),
                None => format!("读取客户端证书 {}", cert_path.display()),
            })?;
        Ok(Some(ClientIdentity {
            certs,
            key,
            cert_path: cert_path.to_path_buf(),
            key_path: key_path.map(Path::to_path_buf),
        }))
    }

    fn load_cached_custom_cert_pair(
        &self,
        cert_path: &Path,
        key_path: Option<&Path>,
    ) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
        let cert_mtime = fs::metadata(cert_path).and_then(|m| m.modified()).ok();
        let key_mtime = key_path.map(|kp| fs::metadata(kp).and_then(|m| m.modified()).ok());
        if let Some(c_mtime) = cert_mtime
            && key_mtime.is_none_or(|m| m.is_some())
        {
            let flat_key_mtime = key_mtime.flatten();
            {
                let mut guard = self
                    .custom_certs
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if let Some(pos) = guard.iter().position(|entry| {
                    entry.cert_path == cert_path
                        && entry.key_path.as_deref() == key_path
                        && entry.cert_mtime == c_mtime
                        && entry.key_mtime == flat_key_mtime
                }) {
                    let entry = guard.remove(pos);
                    let out = (entry.certs.clone(), entry.key.clone_key());
                    guard.push(entry);
                    return Ok(out);
                }
            }
            let (certs, key) = load_custom_cert_pair(cert_path, key_path)?;
            let mut guard = self
                .custom_certs
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            while guard.len() >= MAX_CACHED_CUSTOM_CERTS {
                guard.remove(0);
            }
            guard.push(CachedCustomCert {
                cert_path: cert_path.to_path_buf(),
                key_path: key_path.map(Path::to_path_buf),
                cert_mtime: c_mtime,
                key_mtime: flat_key_mtime,
                certs: certs.clone(),
                key: key.clone_key(),
            });
            return Ok((certs, key));
        }
        load_custom_cert_pair(cert_path, key_path)
    }

    fn dir_custom_cert_in(&self, subdir: &str, host: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        let certs_dir = self.dir.join(subdir);
        let cache = match subdir {
            "client-certs" => &self.client_cert_dir,
            _ => &self.server_cert_dir,
        };
        if !CUSTOM_CERT_DIR_TTL.is_zero() {
            let guard = cache.read().unwrap_or_else(|err| err.into_inner());
            if guard
                .checked_at
                .is_some_and(|at| at.elapsed() < CUSTOM_CERT_DIR_TTL)
            {
                if guard.files.is_empty() {
                    return None;
                }
                return lookup_custom_cert_in_set(&certs_dir, &guard.files, host);
            }
        }
        let now = std::time::Instant::now();
        let meta = fs::metadata(&certs_dir).ok();
        let is_dir = meta.as_ref().is_some_and(fs::Metadata::is_dir);
        let mut guard = cache.write().unwrap_or_else(|err| err.into_inner());
        if !is_dir {
            guard.checked_at = Some(now);
            guard.dir_mtime = None;
            guard.files.clear();
            return None;
        }
        let mtime = meta.and_then(|m| m.modified().ok());
        let unchanged =
            !CUSTOM_CERT_DIR_TTL.is_zero() && guard.dir_mtime.is_some() && guard.dir_mtime == mtime;
        if !unchanged {
            guard.files = scan_cert_dir_files(&certs_dir);
            guard.dir_mtime = mtime;
        }
        guard.checked_at = Some(now);
        if guard.files.is_empty() {
            return None;
        }
        lookup_custom_cert_in_set(&certs_dir, &guard.files, host)
    }

    fn leaf_config_arc(&self, host: &str, alpn: &[u8]) -> Result<Arc<ServerConfig>> {
        let normalized = normalize_ca_host(host);
        let target = if normalized.is_empty() {
            host.trim()
        } else {
            normalized.as_str()
        };
        {
            let guard = self.leaves.read().unwrap_or_else(|err| err.into_inner());
            if let Some(entry) = guard.get(target) {
                let seq = self.leaf_seq.fetch_add(1, Ordering::Relaxed) + 1;
                entry.used_seq.store(seq, Ordering::Relaxed);
                return Ok(select_leaf_alpn(entry, alpn));
            }
        }
        let epoch = self.root_epoch.load(Ordering::Acquire);
        let seq = self.leaf_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let built = self.sign_leaf_entry(target, seq)?;
        let out = select_leaf_alpn(&built, alpn);
        if self.root_epoch.load(Ordering::Acquire) != epoch {
            return Ok(out);
        }
        let mut guard = self.leaves.write().unwrap_or_else(|err| err.into_inner());
        if let Some(existing) = guard.get(target) {
            let seq = self.leaf_seq.fetch_add(1, Ordering::Relaxed) + 1;
            existing.used_seq.store(seq, Ordering::Relaxed);
            return Ok(select_leaf_alpn(existing, alpn));
        }
        while guard.len() >= MAX_CACHED_LEAVES {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, v)| v.used_seq.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            } else {
                break;
            }
        }
        guard.insert(target.to_string(), built);
        Ok(out)
    }

    #[cfg(test)]
    fn sign_leaf_config(&self, host: &str) -> Result<ServerConfig> {
        self.sign_leaf_entry(host, 0).map(|entry| entry.base)
    }

    fn sign_leaf_entry(&self, host: &str, used_seq: u64) -> Result<CachedLeaf> {
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        let common = &host[..host.floor_char_boundary(64)];
        name.push(DnType::CommonName, common);
        params.distinguished_name = name;
        params.subject_alt_names = vec![san_for(host)?];
        params.is_ca = IsCa::NoCa;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.use_authority_key_identifier_extension = true;
        let active = self.active.read().unwrap_or_else(|err| err.into_inner());
        let cert = params
            .signed_by(&self.leaf_key, &active.issuer)
            .context("签发叶子证书")?;
        let leaf_der = CertificateDer::from(cert.der().to_vec());
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.leaf_key_der.clone()));
        let mut base = crate::tls_provider::tls_server_config_builder()
            .with_no_client_auth()
            .with_single_cert(vec![leaf_der, active.ca_der.clone()], key_der)
            .context("组装叶子证书")?;
        base.session_storage = Arc::clone(&active.session_storage);
        drop(active);
        let mut h1_cfg = base.clone();
        h1_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let mut h2_cfg = base.clone();
        h2_cfg.alpn_protocols = vec![b"h2".to_vec()];
        Ok(CachedLeaf {
            base,
            h1: Arc::new(h1_cfg),
            h2: Arc::new(h2_cfg),
            used_seq: AtomicU64::new(used_seq),
        })
    }
}

fn generate_ca_pem_pair(dir: &Path) -> Result<(String, String)> {
    let key = KeyPair::generate().context("生成根 CA 密钥")?;
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, default_ca_common_name());
    name.push(DnType::OrganizationName, "zniff");
    params.distinguished_name = name;
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let cert = params.self_signed(&key).context("签发根 CA")?;
    let cert_pem = cert.pem();
    let key_pem = key.serialize_pem();
    write_secret(&dir.join("ca.key"), key_pem.as_bytes())?;
    fs::write(dir.join("ca.crt"), &cert_pem)?;
    Ok((cert_pem, key_pem))
}

fn build_builtin_root(dir: &Path, cert_pem: &str, key_pem: &str) -> Result<ActiveRoot> {
    let issuer_key = KeyPair::from_pem(key_pem).context("读取根 CA 私钥")?;
    let issuer = Issuer::from_ca_cert_pem(cert_pem, issuer_key).context("读取根 CA 证书")?;
    let ca_der = ca_der_from_pem(cert_pem)?;
    let ca_name = extract_ca_common_name(&ca_der).unwrap_or_else(|| CA_NAME.to_string());
    Ok(ActiveRoot {
        ca_name,
        cert_path: dir.join("ca.crt"),
        issuer,
        ca_der,
        session_storage: rustls::server::ServerSessionMemoryCache::new(64),
        external: None,
    })
}

fn load_or_generate_builtin_root(dir: &Path) -> Result<ActiveRoot> {
    fs::create_dir_all(dir).with_context(|| format!("创建 {}", dir.display()))?;
    let cert_path = dir.join("ca.crt");
    let key_path = dir.join("ca.key");
    if cert_path.exists() && key_path.exists() {
        let cert_pem = fs::read_to_string(&cert_path)?;
        let key_pem = fs::read_to_string(&key_path)?;
        return build_builtin_root(dir, &cert_pem, &key_pem);
    }
    let (cert_pem, key_pem) = generate_ca_pem_pair(dir)?;
    build_builtin_root(dir, &cert_pem, &key_pem)
}

fn select_leaf_alpn(entry: &CachedLeaf, alpn: &[u8]) -> Arc<ServerConfig> {
    if alpn == b"h2" {
        Arc::clone(&entry.h2)
    } else if alpn == b"http/1.1" {
        Arc::clone(&entry.h1)
    } else {
        let mut cfg = entry.base.clone();
        cfg.alpn_protocols = vec![alpn.to_vec()];
        Arc::new(cfg)
    }
}

fn normalize_ca_host(host: &str) -> String {
    host.trim()
        .trim_matches(|ch| ch == '[' || ch == ']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn san_for(host: &str) -> Result<SanType> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(SanType::IpAddress(ip));
    }
    let name = host
        .try_into()
        .map_err(|err| anyhow::anyhow!("主机名不能写入证书 {host}: {err}"))?;
    Ok(SanType::DnsName(name))
}

fn ca_der_from_pem(pem: &str) -> Result<CertificateDer<'static>> {
    let mut certs = certs_from_pem(pem)?;
    if certs.is_empty() {
        anyhow::bail!("PEM 中未找到 CERTIFICATE 块");
    }
    Ok(certs.swap_remove(0))
}

fn default_ca_common_name() -> String {
    format_ca_common_name(detect_short_hostname().as_deref())
}

fn format_ca_common_name(host: Option<&str>) -> String {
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

fn scan_cert_dir_files(dir: &Path) -> FxHashSet<String> {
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

fn lookup_custom_cert_in_set(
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

fn load_custom_cert_pair(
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

fn write_secret(path: &Path, bytes: &[u8]) -> Result<()> {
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

/// Returns localized platform-specific root CA installation guidance for iOS and Android.
#[allow(dead_code)]
pub fn mobile_install_guidance_in(
    kind: PlatformKind,
    lang: crate::i18n::Lang,
) -> Option<&'static str> {
    use crate::i18n::Lang;
    match (kind, lang) {
        (PlatformKind::Ios, Lang::Zh) => Some(
            "iOS 沙箱不允许应用直接写入系统根证书存储；请通过本地 .mobileconfig 描述文件安装 zniff CA，并在「设置 → 通用 → 关于本机 → 证书信任设置」开启完全信任",
        ),
        (PlatformKind::Ios, Lang::En) => Some(
            "iOS sandboxing prevents apps from installing root certificates directly. Install the local .mobileconfig profile, then enable Full Trust in Settings → General → About → Certificate Trust Settings.",
        ),
        (PlatformKind::Android, Lang::Zh) => Some(
            "Android 沙箱不允许应用直接写入系统 CA 存储；请通过 Android KeyChain 或「设置 → 安全 → 加密与凭据」安装用户根证书",
        ),
        (PlatformKind::Android, Lang::En) => Some(
            "Android sandboxing prevents apps from writing to the system CA store. Install the user CA via Android KeyChain or Settings → Security → Encryption & credentials.",
        ),
        (PlatformKind::Macos | PlatformKind::Windows | PlatformKind::Linux, _) => None,
    }
}

#[cfg_attr(
    not(any(target_os = "ios", target_os = "android", test)),
    allow(dead_code)
)]
pub fn mobile_install_guidance(kind: PlatformKind) -> Option<&'static str> {
    mobile_install_guidance_in(kind, crate::i18n::Lang::Zh)
}

#[cfg_attr(
    not(any(target_os = "ios", target_os = "android", test)),
    allow(dead_code)
)]
pub fn mobile_remove_guidance(kind: PlatformKind) -> Option<&'static str> {
    match kind {
        PlatformKind::Ios => Some(
            "iOS 不支持从应用内移除根证书；请前往「设置 → 通用 → VPN 与设备管理」移除 zniff CA 描述文件",
        ),
        PlatformKind::Android => Some(
            "Android 不支持从应用内移除系统/用户 CA；请前往「设置 → 安全 → 加密与凭据 → 受信任的凭据」手动移除",
        ),
        PlatformKind::Macos | PlatformKind::Windows | PlatformKind::Linux => None,
    }
}

/// Installs the root into the current user's trust store.
pub fn install(ca: &Ca) -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        install_macos(ca)
    }
    #[cfg(target_os = "windows")]
    {
        install_windows(ca)
    }
    #[cfg(target_os = "ios")]
    {
        let _ = ca;
        anyhow::bail!(
            "{}",
            mobile_install_guidance(PlatformKind::Ios).unwrap_or_default()
        )
    }
    #[cfg(target_os = "android")]
    {
        let _ = ca;
        anyhow::bail!(
            "{}",
            mobile_install_guidance(PlatformKind::Android).unwrap_or_default()
        )
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        install_linux(ca)
    }
}

pub fn remove(ca: &Ca) -> Result<String> {
    if ca.is_external() {
        anyhow::bail!("当前正在复用外部根证书，不能在此移除系统里的外部证书，请先切回 zniff 证书");
    }
    let name = ca.ca_name();
    let _ = ca.cert_path();
    #[cfg(target_os = "macos")]
    {
        let current = delete_named_cert(&name)?;
        let default_ca = if name != CA_NAME {
            delete_named_cert(CA_NAME)?
        } else {
            false
        };
        let legacy = delete_named_cert(LEGACY_CA_NAME)?;
        if current || default_ca || legacy {
            Ok("已从登录钥匙串移除".into())
        } else {
            anyhow::bail!("登录钥匙串里没有 {name}")
        }
    }
    #[cfg(target_os = "windows")]
    {
        remove_windows(&name)
    }
    #[cfg(target_os = "ios")]
    {
        let _ = name;
        anyhow::bail!(
            "{}",
            mobile_remove_guidance(PlatformKind::Ios).unwrap_or_default()
        )
    }
    #[cfg(target_os = "android")]
    {
        let _ = name;
        anyhow::bail!(
            "{}",
            mobile_remove_guidance(PlatformKind::Android).unwrap_or_default()
        )
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        remove_linux(&name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaStatus {
    Trusted,
    InstalledUntrusted,
    NotInstalled,
}

impl CaStatus {
    pub fn is_installed(self) -> bool {
        !matches!(self, Self::NotInstalled)
    }
}

pub fn classify_trust_status(installed: bool, verified: bool) -> CaStatus {
    if !installed {
        CaStatus::NotInstalled
    } else if verified {
        CaStatus::Trusted
    } else {
        CaStatus::InstalledUntrusted
    }
}

/// Checks whether a certificate PEM file and name are currently trusted by this OS.
pub fn is_cert_file_trusted(cert_path: &Path, name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        let verified_by_file = cert_path
            .to_str()
            .map(|p| {
                std::process::Command::new("security")
                    .args(macos_verify_cert_args(p))
                    .output()
                    .map(|output| output.status.success())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        verified_by_file || (is_installed_anywhere_named(name) && macos_has_trust_root(name))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = cert_path;
        windows_has_cert(name) || windows_has_system_cert(name)
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = (cert_path, name);
        false
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        if is_installed_named(name) {
            return true;
        }
        std::process::Command::new("openssl")
            .arg("verify")
            .arg(cert_path)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
}

/// Best-effort: checks whether the certificate is installed and trusted in the user store.
pub fn trust_status(ca: &Ca) -> CaStatus {
    let name = ca.ca_name();
    if ca.is_external() {
        let cert_path = ca.cert_path();
        if is_cert_file_trusted(&cert_path, &name) {
            return CaStatus::Trusted;
        }
        return classify_trust_status(is_installed_anywhere_named(&name), false);
    }
    let installed = is_installed_named(&name);
    if !installed {
        return CaStatus::NotInstalled;
    }
    #[cfg(target_os = "macos")]
    {
        let verified = ca
            .cert_path()
            .to_str()
            .map(|cert_path| {
                std::process::Command::new("security")
                    .args(macos_verify_cert_args(cert_path))
                    .output()
                    .map(|output| output.status.success())
                    .unwrap_or(false)
            })
            .unwrap_or(false)
            || macos_has_trust_root(&name);
        classify_trust_status(installed, verified)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = ca;
        classify_trust_status(installed, installed)
    }
}

fn is_installed_anywhere_named(name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("security")
            .args(["find-certificate", "-c", name])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
    #[cfg(target_os = "windows")]
    {
        windows_has_cert(name) || windows_has_system_cert(name)
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = name;
        false
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        is_installed_named(name)
    }
}

fn is_installed_named(name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("security")
            .args(["find-certificate", "-c", name, &login_keychain()])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
    #[cfg(target_os = "windows")]
    {
        windows_has_cert(name)
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = name;
        false
    }
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let db = linux_nss_db(&home);
        std::process::Command::new("certutil")
            .args(linux_certutil_list_args(&db, name))
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
}

#[cfg(target_os = "windows")]
fn windows_has_cert(name: &str) -> bool {
    crate::background_command("certutil")
        .args(windows_certutil_verify_args(name))
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn windows_has_system_cert(name: &str) -> bool {
    crate::background_command("certutil")
        .args(["-verifystore", "Root", name])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_verify_cert_args(cert_path: &str) -> [&str; 4] {
    ["verify-cert", "-c", cert_path, "-L"]
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_add_trusted_cert_args<'a>(keychain: &'a str, cert_path: &'a str) -> [&'a str; 6] {
    [
        "add-trusted-cert",
        "-r",
        "trustRoot",
        "-k",
        keychain,
        cert_path,
    ]
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn parse_macos_trust_settings(dump: &str, cert_name: &str) -> bool {
    let mut in_target = false;
    let mut has_trust_root = false;
    for line in dump.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Cert ")
            && let Some((_, name)) = rest.split_once(':')
        {
            if in_target && has_trust_root {
                return true;
            }
            in_target = name.trim() == cert_name;
            has_trust_root = false;
            continue;
        }
        if !in_target {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Result Type")
            && let Some((_, result)) = rest.split_once(':')
        {
            let val = result.trim();
            if val == "kSecTrustSettingsResultDeny" {
                return false;
            }
            if val == "kSecTrustSettingsResultTrustRoot"
                || val == "kSecTrustSettingsResultTrustAsRoot"
            {
                has_trust_root = true;
            }
        }
    }
    in_target && has_trust_root
}

#[cfg(target_os = "macos")]
fn macos_has_trust_root(cert_name: &str) -> bool {
    for args in [
        &["dump-trust-settings"][..],
        &["dump-trust-settings", "-d"][..],
    ] {
        if let Ok(output) = std::process::Command::new("security").args(args).output()
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            if parse_macos_trust_settings(&stdout, cert_name) {
                return true;
            }
        }
    }
    false
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_certutil_verify_args(name: &str) -> [&str; 4] {
    ["-user", "-verifystore", "Root", name]
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_certutil_del_args(name: &str) -> [&str; 4] {
    ["-user", "-delstore", "Root", name]
}

#[cfg_attr(
    not(any(
        all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ),
        test
    )),
    allow(dead_code)
)]
fn linux_nss_db(home: &str) -> String {
    format!("sql:{home}/.pki/nssdb")
}

#[cfg_attr(
    not(any(
        all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ),
        test
    )),
    allow(dead_code)
)]
fn linux_certutil_list_args<'a>(db: &'a str, name: &'a str) -> [&'a str; 5] {
    ["-d", db, "-L", "-n", name]
}

#[cfg_attr(
    not(any(
        all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ),
        test
    )),
    allow(dead_code)
)]
fn linux_certutil_del_args<'a>(db: &'a str, name: &'a str) -> [&'a str; 5] {
    ["-d", db, "-D", "-n", name]
}

#[cfg(target_os = "macos")]
fn install_macos(ca: &Ca) -> Result<String> {
    let keychain = login_keychain();
    let cert_path = ca.cert_path();
    let cert_str = cert_path.to_str().context("证书路径不是 UTF-8")?;
    let status = std::process::Command::new("security")
        .args(macos_add_trusted_cert_args(&keychain, cert_str))
        .status()
        .context("运行 security add-trusted-cert")?;
    if status.success() {
        Ok("已装进登录钥匙串".into())
    } else {
        anyhow::bail!("security add-trusted-cert 退出码 {}", status)
    }
}

#[cfg(target_os = "macos")]
fn login_keychain() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/Library/Keychains/login.keychain-db")
}

#[cfg(target_os = "macos")]
fn delete_named_cert(name: &str) -> Result<bool> {
    let output = std::process::Command::new("security")
        .args(["delete-certificate", "-c", name, &login_keychain()])
        .output()
        .with_context(|| format!("运行 security delete-certificate {name}"))?;
    Ok(output.status.success())
}

#[cfg(target_os = "windows")]
fn install_windows(ca: &Ca) -> Result<String> {
    let status = crate::background_command("certutil")
        .args([
            "-user",
            "-addstore",
            "Root",
            ca.cert_path().to_str().unwrap_or("ca.crt"),
        ])
        .status()
        .context("运行 certutil")?;
    if status.success() {
        Ok("已装进当前用户的 Root 存储".into())
    } else {
        anyhow::bail!("certutil 退出码 {}", status)
    }
}

#[cfg(target_os = "windows")]
fn remove_windows(name: &str) -> Result<String> {
    let current = delete_windows_cert(name)?;
    let default_ca = if name != CA_NAME {
        delete_windows_cert(CA_NAME)?
    } else {
        false
    };
    let legacy = delete_windows_cert(LEGACY_CA_NAME)?;
    if current || default_ca || legacy {
        Ok("已从当前用户的 Root 存储移除".into())
    } else {
        anyhow::bail!("当前用户的 Root 存储里没有 {name}")
    }
}

#[cfg(target_os = "windows")]
fn delete_windows_cert(name: &str) -> Result<bool> {
    if !windows_has_cert(name) {
        return Ok(false);
    }
    let output = crate::background_command("certutil")
        .args(windows_certutil_del_args(name))
        .output()
        .with_context(|| format!("运行 certutil -delstore {name}"))?;
    Ok(output.status.success())
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn install_linux(ca: &Ca) -> Result<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let db = linux_nss_db(&home);
    let _ = std::process::Command::new("mkdir")
        .args(["-p", &format!("{home}/.pki/nssdb")])
        .status();
    let ca_name = ca.ca_name();
    let cert_path = ca.cert_path();
    let status = std::process::Command::new("certutil")
        .args([
            "-d",
            &db,
            "-A",
            "-t",
            "C,,",
            "-n",
            &ca_name,
            "-i",
            cert_path.to_str().unwrap_or("ca.crt"),
        ])
        .status()
        .context("运行 certutil（NSS）")?;
    if status.success() {
        Ok("已装进 ~/.pki/nssdb".into())
    } else {
        anyhow::bail!("NSS certutil 退出码 {}", status)
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn remove_linux(name: &str) -> Result<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let db = linux_nss_db(&home);
    let current = delete_linux_cert(&db, name)?;
    let default_ca = if name != CA_NAME {
        delete_linux_cert(&db, CA_NAME)?
    } else {
        false
    };
    let legacy = delete_linux_cert(&db, LEGACY_CA_NAME)?;
    if current || default_ca || legacy {
        Ok("已从 ~/.pki/nssdb 移除".into())
    } else {
        anyhow::bail!("~/.pki/nssdb 里没有 {name}")
    }
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn delete_linux_cert(db: &str, name: &str) -> Result<bool> {
    let output = std::process::Command::new("certutil")
        .args(linux_certutil_del_args(db, name))
        .output()
        .with_context(|| format!("运行 certutil（NSS）移除 {name}"))?;
    Ok(output.status.success())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IosSimOutcome {
    Installed { count: usize, port: u16 },
    NoneBooted,
}

pub fn simctl_add_root_cert_args<'a>(target: &'a str, cert_path: &'a str) -> [&'a str; 5] {
    ["simctl", "keychain", target, "add-root-cert", cert_path]
}

/// Simulator shares the Mac network stack, so this host is the Mac itself.
/// `simctl` has no proxy subcommand; CFNetwork reads these global defaults.
pub const IOS_SIM_PROXY_HOST: &str = "127.0.0.1";

pub fn simctl_set_proxy_args(udid: &str, port: u16) -> Vec<Vec<String>> {
    let port = port.to_string();
    vec![
        simctl_defaults_write(udid, "HTTPEnable", "-int", "1"),
        simctl_defaults_write(udid, "HTTPProxy", "-string", IOS_SIM_PROXY_HOST),
        simctl_defaults_write(udid, "HTTPPort", "-int", &port),
        simctl_defaults_write(udid, "HTTPSEnable", "-int", "1"),
        simctl_defaults_write(udid, "HTTPSProxy", "-string", IOS_SIM_PROXY_HOST),
        simctl_defaults_write(udid, "HTTPSPort", "-int", &port),
    ]
}

pub fn simctl_clear_proxy_args(udid: &str) -> Vec<Vec<String>> {
    vec![
        simctl_defaults_write(udid, "HTTPEnable", "-int", "0"),
        simctl_defaults_write(udid, "HTTPSEnable", "-int", "0"),
        simctl_defaults_delete(udid, "HTTPProxy"),
        simctl_defaults_delete(udid, "HTTPPort"),
        simctl_defaults_delete(udid, "HTTPSProxy"),
        simctl_defaults_delete(udid, "HTTPSPort"),
    ]
}

fn simctl_defaults_write(udid: &str, key: &str, flag: &str, value: &str) -> Vec<String> {
    [
        "simctl", "spawn", udid, "defaults", "write", "-g", key, flag, value,
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn simctl_defaults_delete(udid: &str, key: &str) -> Vec<String> {
    ["simctl", "spawn", udid, "defaults", "delete", "-g", key]
        .into_iter()
        .map(str::to_string)
        .collect()
}

static IOS_SIM_PROXY_UDIDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
fn remember_ios_sim_proxies(udids: &[String]) {
    let mut kept = IOS_SIM_PROXY_UDIDS
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    for udid in udids {
        if !kept.iter().any(|have| have == udid) {
            kept.push(udid.clone());
        }
    }
}

/// Turns HTTP and HTTPS proxy off on simulators this process configured.
/// Missing keys and a missing `xcrun` are ignored.
pub fn clear_ios_simulator_proxies() {
    let udids = {
        let mut kept = IOS_SIM_PROXY_UDIDS
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::mem::take(&mut *kept)
    };
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    for udid in udids {
        for args in simctl_clear_proxy_args(&udid) {
            let _ = std::process::Command::new("xcrun").args(&args).output();
        }
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let _ = udids;
}

pub fn parse_booted_simulators(output: &str) -> Vec<(String, String)> {
    let mut devices = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_suffix("(Booted)")
            .or_else(|| trimmed.strip_suffix("(booted)"))
        else {
            continue;
        };
        let rest = rest.trim_end();
        let Some(rest) = rest.strip_suffix(')') else {
            continue;
        };
        let Some(open_idx) = rest.rfind('(') else {
            continue;
        };
        let name = rest[..open_idx].trim();
        let udid = rest[open_idx + 1..].trim();
        if !name.is_empty()
            && udid.len() >= 8
            && udid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        {
            devices.push((name.to_string(), udid.to_string()));
        }
    }
    devices
}

pub fn install_ios_simulators(ca: &Ca, port: u16) -> Result<IosSimOutcome> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        let _ = (ca, port);
        anyhow::bail!("仅桌面 macOS 支持配置 Xcode iOS 模拟器");
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let cert_path = ca.cert_path();
        let cert_str = cert_path.to_str().context("证书路径不是 UTF-8")?;
        let output = std::process::Command::new("xcrun")
            .args(["simctl", "list", "devices", "booted"])
            .output()
            .context("运行 xcrun simctl list devices booted")?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim();
            if detail.is_empty() {
                anyhow::bail!("xcrun simctl list 退出码 {}", output.status);
            } else {
                anyhow::bail!("{detail}");
            }
        }
        let booted = parse_booted_simulators(&String::from_utf8_lossy(&output.stdout));
        if booted.is_empty() {
            return Ok(IosSimOutcome::NoneBooted);
        }
        let mut proxied = Vec::new();
        for (name, udid) in &booted {
            if let Err(err) = run_xcrun(
                simctl_add_root_cert_args(udid, cert_str),
                &format!("向模拟器 {name} ({udid}) 安装证书"),
            ) {
                remember_ios_sim_proxies(&proxied);
                return Err(err);
            }
            if port > 0 {
                proxied.push(udid.clone());
                for args in simctl_set_proxy_args(udid, port) {
                    if let Err(err) =
                        run_xcrun(&args, &format!("向模拟器 {name} 设置 HTTP/HTTPS 代理"))
                    {
                        remember_ios_sim_proxies(&proxied);
                        return Err(err);
                    }
                }
            }
        }
        remember_ios_sim_proxies(&proxied);
        Ok(IosSimOutcome::Installed {
            count: booted.len(),
            port,
        })
    }
}

#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
fn run_xcrun<I, S>(args: I, context: &str) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = std::process::Command::new("xcrun")
        .args(args)
        .output()
        .with_context(|| context.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        anyhow::bail!("{context}，退出码 {}", output.status);
    }
    anyhow::bail!("{context}: {detail}");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxDistroFamily {
    Arch,
    Debian,
    RedHat,
    Suse,
    Alpine,
}

pub fn detect_linux_distro_from(
    os_release: Option<&str>,
    has_arch_release: bool,
    has_redhat_release: bool,
) -> LinuxDistroFamily {
    if let Some(text) = os_release {
        let mut tokens = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(val) = line
                .strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
            {
                let unquoted = val.trim().trim_matches('"').trim_matches('\'');
                for word in unquoted.split_whitespace() {
                    tokens.push(word.to_ascii_lowercase());
                }
            }
        }
        for tok in &tokens {
            match tok.as_str() {
                "arch" | "manjaro" | "endeavouros" | "cachyos" => return LinuxDistroFamily::Arch,
                "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => {
                    return LinuxDistroFamily::RedHat;
                }
                "suse" | "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "sles" => {
                    return LinuxDistroFamily::Suse;
                }
                "alpine" => return LinuxDistroFamily::Alpine,
                "debian" | "ubuntu" | "linuxmint" | "pop" | "kali" | "elementary" | "raspbian" => {
                    return LinuxDistroFamily::Debian;
                }
                _ => {}
            }
        }
    }
    if has_arch_release {
        LinuxDistroFamily::Arch
    } else if has_redhat_release {
        LinuxDistroFamily::RedHat
    } else {
        LinuxDistroFamily::Debian
    }
}

fn shell_quote_path(path: &str) -> String {
    if !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_'))
    {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

pub fn linux_system_ca_command_for(family: LinuxDistroFamily, cert_path: &str) -> String {
    let quoted = shell_quote_path(cert_path);
    match family {
        LinuxDistroFamily::Arch => format!("sudo trust anchor --store {quoted}"),
        LinuxDistroFamily::RedHat => format!(
            "sudo cp {quoted} /etc/pki/ca-trust/source/anchors/zniff-ca.crt && sudo update-ca-trust"
        ),
        LinuxDistroFamily::Suse => format!(
            "sudo cp {quoted} /etc/pki/trust/anchors/zniff-ca.crt && sudo update-ca-certificates"
        ),
        LinuxDistroFamily::Alpine | LinuxDistroFamily::Debian => format!(
            "sudo cp {quoted} /usr/local/share/ca-certificates/zniff-ca.crt && sudo update-ca-certificates"
        ),
    }
}

pub fn linux_system_ca_command(cert_path: &Path) -> String {
    let os_release = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .ok();
    let family = detect_linux_distro_from(
        os_release.as_deref(),
        Path::new("/etc/arch-release").exists(),
        Path::new("/etc/redhat-release").exists(),
    );
    linux_system_ca_command_for(family, &cert_path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_a_leaf_for_a_host() {
        crate::tls_provider::install_default_crypto_provider();
        let dir = std::env::temp_dir().join(format!("snoop-ca-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let ca = Ca::open(&dir).unwrap();
        let config = ca.server_config("example.com", b"http/1.1").unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);

        // Verify custom certificate loading via explicit paths and via `<data_dir>/certs/`
        let custom_key = KeyPair::generate().unwrap();
        let mut custom_params = CertificateParams::default();
        custom_params.subject_alt_names = vec![san_for("pin.example.com").unwrap()];
        let custom_cert = custom_params.self_signed(&custom_key).unwrap();
        let cert_file = dir.join("pin.crt");
        let key_file = dir.join("pin.key");
        fs::write(&cert_file, custom_cert.pem()).unwrap();
        fs::write(&key_file, custom_key.serialize_pem()).unwrap();
        let custom_cfg = ca
            .server_config_with_custom(
                "pin.example.com",
                b"h2",
                Some((&cert_file, Some(&key_file))),
            )
            .unwrap();
        assert_eq!(custom_cfg.alpn_protocols, vec![b"h2".to_vec()]);

        let certs_dir = dir.join("certs");
        fs::create_dir_all(&certs_dir).unwrap();
        let bundle_file = certs_dir.join("_wildcard.example.com.pem");
        fs::write(
            &bundle_file,
            format!("{}\n{}", custom_cert.pem(), custom_key.serialize_pem()),
        )
        .unwrap();
        assert!(ca.dir_custom_cert("sub.example.com").is_some());
        let dir_cfg = ca.server_config("sub.example.com", b"http/1.1").unwrap();
        assert_eq!(dir_cfg.alpn_protocols, vec![b"http/1.1".to_vec()]);

        let client_certs_dir = dir.join("client-certs");
        fs::create_dir_all(&client_certs_dir).unwrap();
        fs::write(
            client_certs_dir.join("mtls.example.com.pem"),
            format!("{}\n{}", custom_cert.pem(), custom_key.serialize_pem()),
        )
        .unwrap();
        assert!(ca.has_client_cert_in_dir("mtls.example.com"));
        assert!(
            ca.client_identity_for_host("mtls.example.com", None)
                .unwrap()
                .is_some()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn certutil_args_target_user_store_and_nss_db() {
        assert_eq!(
            windows_certutil_verify_args(CA_NAME),
            ["-user", "-verifystore", "Root", "zniff CA"]
        );
        assert_eq!(
            windows_certutil_del_args(LEGACY_CA_NAME),
            ["-user", "-delstore", "Root", "Snoop CA"]
        );
        let db = linux_nss_db("/home/alice");
        assert_eq!(db, "sql:/home/alice/.pki/nssdb");
        assert_eq!(
            linux_certutil_list_args(&db, CA_NAME),
            ["-d", "sql:/home/alice/.pki/nssdb", "-L", "-n", "zniff CA"]
        );
        assert_eq!(
            linux_certutil_del_args(&db, CA_NAME),
            ["-d", "sql:/home/alice/.pki/nssdb", "-D", "-n", "zniff CA"]
        );
        assert_eq!(
            macos_verify_cert_args("/tmp/zniff/ca.crt"),
            ["verify-cert", "-c", "/tmp/zniff/ca.crt", "-L"]
        );
        assert_eq!(
            macos_add_trusted_cert_args(
                "/Users/alice/Library/Keychains/login.keychain-db",
                "/tmp/zniff/ca.crt"
            ),
            [
                "add-trusted-cert",
                "-r",
                "trustRoot",
                "-k",
                "/Users/alice/Library/Keychains/login.keychain-db",
                "/tmp/zniff/ca.crt"
            ]
        );
    }

    #[test]
    fn classify_trust_status_distinguishes_installed_untrusted() {
        assert_eq!(classify_trust_status(false, false), CaStatus::NotInstalled);
        assert_eq!(classify_trust_status(false, true), CaStatus::NotInstalled);
        assert_eq!(
            classify_trust_status(true, false),
            CaStatus::InstalledUntrusted
        );
        assert_eq!(classify_trust_status(true, true), CaStatus::Trusted);
        assert!(!CaStatus::NotInstalled.is_installed());
        assert!(CaStatus::InstalledUntrusted.is_installed());
        assert!(CaStatus::Trusted.is_installed());

        let ssl_only_dump = "\
Number of certs: 2
Cert 0: Other Root CA
   Number of trust settings : 0
Cert 1: zniff CA
   Number of trust settings : 1
   Trust Setting 0:
      Policy OID            : SSL
      Result Type           : kSecTrustSettingsResultTrustRoot
";
        assert!(parse_macos_trust_settings(ssl_only_dump, CA_NAME));
        assert!(!parse_macos_trust_settings(ssl_only_dump, "Other Root CA"));

        let deny_dump = "\
Cert 0: zniff CA
   Number of trust settings : 1
   Trust Setting 0:
      Result Type           : kSecTrustSettingsResultDeny
";
        assert!(!parse_macos_trust_settings(deny_dump, CA_NAME));
    }

    #[test]
    fn parses_booted_simulators_and_builds_simctl_args() {
        let sample = "\
== Devices ==
-- iOS 17.5 --
    iPhone 15 (11111111-2222-3333-4444-555555555555) (Shutdown)
    iPhone 15 Pro (AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE) (Booted)
-- iOS 18.0 --
    iPad Pro 13-inch (M4) (12345678-9ABC-DEF0-1234-56789ABCDEF0) (Booted)
";
        let booted = parse_booted_simulators(sample);
        assert_eq!(
            booted,
            vec![
                (
                    "iPhone 15 Pro".to_string(),
                    "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE".to_string()
                ),
                (
                    "iPad Pro 13-inch (M4)".to_string(),
                    "12345678-9ABC-DEF0-1234-56789ABCDEF0".to_string()
                ),
            ]
        );
        assert_eq!(
            simctl_add_root_cert_args("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE", "/tmp/ca.crt"),
            [
                "simctl",
                "keychain",
                "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
                "add-root-cert",
                "/tmp/ca.crt"
            ]
        );
        let udid = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
        let set = simctl_set_proxy_args(udid, 8877);
        assert_eq!(
            set,
            vec![
                vec![
                    "simctl",
                    "spawn",
                    udid,
                    "defaults",
                    "write",
                    "-g",
                    "HTTPEnable",
                    "-int",
                    "1"
                ],
                vec![
                    "simctl",
                    "spawn",
                    udid,
                    "defaults",
                    "write",
                    "-g",
                    "HTTPProxy",
                    "-string",
                    "127.0.0.1"
                ],
                vec![
                    "simctl", "spawn", udid, "defaults", "write", "-g", "HTTPPort", "-int", "8877"
                ],
                vec![
                    "simctl",
                    "spawn",
                    udid,
                    "defaults",
                    "write",
                    "-g",
                    "HTTPSEnable",
                    "-int",
                    "1"
                ],
                vec![
                    "simctl",
                    "spawn",
                    udid,
                    "defaults",
                    "write",
                    "-g",
                    "HTTPSProxy",
                    "-string",
                    "127.0.0.1"
                ],
                vec![
                    "simctl",
                    "spawn",
                    udid,
                    "defaults",
                    "write",
                    "-g",
                    "HTTPSPort",
                    "-int",
                    "8877"
                ],
            ]
            .into_iter()
            .map(|args| args.into_iter().map(str::to_string).collect::<Vec<_>>())
            .collect::<Vec<_>>()
        );
        let clear = simctl_clear_proxy_args(udid);
        assert_eq!(clear.len(), 6);
        assert_eq!(
            clear[0],
            [
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPEnable",
                "-int",
                "0"
            ]
            .map(str::to_string)
        );
        assert_eq!(
            clear[1],
            [
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPSEnable",
                "-int",
                "0"
            ]
            .map(str::to_string)
        );
        assert!(clear[2..].iter().all(|args| args[4] == "delete"));
        assert_eq!(
            clear
                .iter()
                .map(|args| args[6].as_str())
                .collect::<Vec<_>>(),
            vec![
                "HTTPEnable",
                "HTTPSEnable",
                "HTTPProxy",
                "HTTPPort",
                "HTTPSProxy",
                "HTTPSPort",
            ]
        );
    }

    #[test]
    fn detects_linux_distro_and_builds_system_ca_command() {
        assert_eq!(
            detect_linux_distro_from(Some("ID=ubuntu\nID_LIKE=debian\n"), false, false),
            LinuxDistroFamily::Debian
        );
        assert_eq!(
            detect_linux_distro_from(Some("ID=\"manjaro\"\nID_LIKE=arch\n"), false, false),
            LinuxDistroFamily::Arch
        );
        assert_eq!(
            detect_linux_distro_from(Some("ID=fedora\n"), false, false),
            LinuxDistroFamily::RedHat
        );
        assert_eq!(
            detect_linux_distro_from(Some("ID=\"opensuse-tumbleweed\"\n"), false, false),
            LinuxDistroFamily::Suse
        );
        assert_eq!(
            detect_linux_distro_from(None, true, false),
            LinuxDistroFamily::Arch
        );
        assert_eq!(
            linux_system_ca_command_for(
                LinuxDistroFamily::Debian,
                "/home/alice/.local/share/zniff/ca.crt"
            ),
            "sudo cp /home/alice/.local/share/zniff/ca.crt /usr/local/share/ca-certificates/zniff-ca.crt && sudo update-ca-certificates"
        );
        assert_eq!(
            linux_system_ca_command_for(
                LinuxDistroFamily::Arch,
                "/home/alice/My Config/zniff/ca.crt"
            ),
            "sudo trust anchor --store '/home/alice/My Config/zniff/ca.crt'"
        );
        assert_eq!(
            linux_system_ca_command_for(LinuxDistroFamily::RedHat, "/tmp/ca.crt"),
            "sudo cp /tmp/ca.crt /etc/pki/ca-trust/source/anchors/zniff-ca.crt && sudo update-ca-trust"
        );
    }

    #[test]
    fn key_from_pem_detects_encrypted_pkcs8_key() {
        let pem = "-----BEGIN ENCRYPTED PRIVATE KEY-----\n\
                   MIGbMF8GCSqGSIb3DQEFDTBKMCkGCSqGSIb3DQEFDDAcBAi+...\n\
                   -----END ENCRYPTED PRIVATE KEY-----\n";
        let err = key_from_pem(pem).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("私钥已加密"), "expected encrypted hint: {msg}");
        assert!(
            msg.contains("ENCRYPTED PRIVATE KEY"),
            "expected PKCS#8 hint: {msg}"
        );
        assert!(
            msg.contains("openssl pkcs8 -in encrypted.key -out decrypted.key"),
            "expected openssl remediation command: {msg}"
        );
    }

    #[test]
    fn key_from_pem_detects_legacy_openssl_encrypted_key() {
        let pem = "-----BEGIN RSA PRIVATE KEY-----\n\
                   Proc-Type: 4,ENCRYPTED\n\
                   DEK-Info: DES-EDE3-CBC,1234567812345678\n\
                   \n\
                   AAAA\n\
                   -----END RSA PRIVATE KEY-----\n";
        let err = key_from_pem(pem).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("私钥已加密"), "expected encrypted hint: {msg}");
        assert!(
            msg.contains("Proc-Type: 4,ENCRYPTED"),
            "expected legacy hint: {msg}"
        );
        assert!(
            msg.contains("openssl rsa"),
            "expected openssl rsa hint: {msg}"
        );
    }

    #[test]
    fn key_from_pem_reports_missing_key_block_when_only_cert_given() {
        let pem = "-----BEGIN CERTIFICATE-----\n\
                   MIIB...fakecert...\n\
                   -----END CERTIFICATE-----\n";
        let err = key_from_pem(pem).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("PEM 中未找到私钥块"),
            "expected missing key block message: {msg}"
        );
    }

    #[test]
    fn host_normalization_utf8_cn_truncation_and_custom_cert_mtime_cache() {
        let dir = std::env::temp_dir().join(format!(
            "zniff-ca-norm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ca = Ca::open(&dir).unwrap();

        // Trailing dot, uppercase, and bracketed IPv6 normalize to the same leaf cache entry.
        let _ = ca.server_config("Example.COM.", b"http/1.1").unwrap();
        let _ = ca.server_config("example.com", b"http/1.1").unwrap();
        assert_eq!(ca.leaves.read().unwrap().len(), 1);
        let _ = ca.server_config("[::1]", b"http/1.1").unwrap();
        assert_eq!(ca.leaves.read().unwrap().len(), 2);

        // > 64 byte multi-byte UTF-8 hostname must not panic at non-char boundary (index 64).
        // 22 * 3 bytes = 66 bytes ("测" is 3 bytes in UTF-8, so byte 64 is inside a character).
        let utf8_host = "测".repeat(22);
        assert_eq!(utf8_host.len(), 66);
        assert!(!utf8_host.is_char_boundary(64));
        // `san_for` rejects raw non-ASCII DNS names, while CommonName truncation runs before `san_for` without panicking.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = ca.sign_leaf_config(&utf8_host);
        }));
        assert!(
            res.is_ok(),
            "sign_leaf_config must not panic on UTF-8 boundary"
        );

        // Custom cert cache hits on unchanged mtime and reloads when cert/key file changes.
        let k1 = KeyPair::generate().unwrap();
        let c1 = CertificateParams::new(vec!["custom.example.com".to_string()])
            .unwrap()
            .self_signed(&k1)
            .unwrap();
        let pem_path = dir.join("custom.pem");
        fs::write(&pem_path, format!("{}\n{}", c1.pem(), k1.serialize_pem())).unwrap();

        let id1 = ca
            .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
            .unwrap()
            .unwrap();
        let id1_cached = ca
            .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
            .unwrap()
            .unwrap();
        assert_eq!(id1.certs, id1_cached.certs);
        assert_eq!(id1.cert_path, pem_path);
        assert_eq!(ca.custom_certs.lock().unwrap().len(), 1);

        // Replace PEM on disk and bump mtime so cache invalidates cleanly.
        let k2 = KeyPair::generate().unwrap();
        let c2 = CertificateParams::new(vec!["custom.example.com".to_string()])
            .unwrap()
            .self_signed(&k2)
            .unwrap();
        // Force a distinct modification timestamp without sleeping long.
        let future_time = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        let file = fs::File::create(&pem_path).unwrap();
        {
            let mut writer = std::io::BufWriter::new(&file);
            write!(writer, "{}\n{}", c2.pem(), k2.serialize_pem()).unwrap();
        }
        file.set_times(fs::FileTimes::new().set_modified(future_time))
            .unwrap();

        let id2 = ca
            .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
            .unwrap()
            .unwrap();
        assert_ne!(
            id1.certs, id2.certs,
            "updated mtime must reload custom cert"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_data_dir_prefers_cli_override_then_env() {
        assert_eq!(
            resolve_custom_data_dir(Some(Path::new("/cli/data")), Some("/env/data")),
            Some(PathBuf::from("/cli/data"))
        );
        assert_eq!(
            resolve_custom_data_dir(None, Some("  /data/zniff  ")),
            Some(PathBuf::from("/data/zniff"))
        );
        assert_eq!(resolve_custom_data_dir(None, Some("   ")), None);
        assert_eq!(resolve_custom_data_dir(Some(Path::new("")), None), None);
    }

    #[test]
    fn data_dir_in_tests_is_isolated_from_platform_default() {
        let platform_dir = default_platform_data_dir();
        assert_eq!(
            platform_dir.file_name().and_then(|s| s.to_str()),
            Some("zniff")
        );
        let test_dir = default_data_dir();
        assert_ne!(test_dir, platform_dir);
        assert!(test_dir.starts_with(std::env::temp_dir()));
        if std::env::var_os("ZNIFF_DATA_DIR").is_none() {
            let resolved = data_dir();
            assert_eq!(resolved, test_dir);
            assert_ne!(resolved, platform_dir);
        }
    }

    #[test]
    fn format_ca_common_name_includes_short_host_and_falls_back() {
        assert_eq!(format_ca_common_name(None), "zniff CA");
        assert_eq!(format_ca_common_name(Some("   ")), "zniff CA");
        assert_eq!(format_ca_common_name(Some("omarchy")), "zniff CA (omarchy)");
        assert_eq!(
            format_ca_common_name(Some("MacBook-Pro.local.")),
            "zniff CA (MacBook-Pro)"
        );
        assert_eq!(
            format_ca_common_name(Some("host(1).lan")),
            "zniff CA (host1)"
        );
        let long = "a".repeat(50);
        let formatted = format_ca_common_name(Some(&long));
        assert_eq!(formatted, format!("zniff CA ({})", "a".repeat(32)));
        assert!(formatted.len() <= 64);
    }

    #[test]
    fn generated_ca_preserves_its_subject_cn_on_reload() {
        let dir = std::env::temp_dir().join(format!("zniff-ca-cn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ca = Ca::open(&dir).unwrap();
        let expected_cn = default_ca_common_name();
        assert_eq!(ca.ca_name(), expected_cn);

        let reloaded = Ca::open(&dir).unwrap();
        assert_eq!(reloaded.ca_name(), expected_cn);

        // Legacy/explicit "zniff CA" PEM on disk also keeps its CN on load.
        let legacy_key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, "zniff CA");
        params.distinguished_name = name;
        let legacy_cert = params.self_signed(&legacy_key).unwrap();
        let legacy_ca =
            Ca::from_pem(dir.clone(), legacy_cert.pem(), legacy_key.serialize_pem()).unwrap();
        assert_eq!(legacy_ca.ca_name(), "zniff CA");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaf_config_arc_reuses_arc_per_alpn_and_caps_lru_size() {
        let dir = std::env::temp_dir().join(format!("zniff-ca-lru-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let ca = Ca::open(&dir).unwrap();

        let a1 = ca
            .server_config_with_custom("lru.example.com", b"h2", None)
            .unwrap();
        let a2 = ca
            .server_config_with_custom("LRU.EXAMPLE.COM.", b"h2", None)
            .unwrap();
        assert!(
            Arc::ptr_eq(&a1, &a2),
            "cache hit must reuse Arc<ServerConfig>"
        );

        let h1 = ca
            .server_config_with_custom("lru.example.com", b"http/1.1", None)
            .unwrap();
        assert_eq!(h1.alpn_protocols, vec![b"http/1.1".to_vec()]);
        assert_eq!(a1.alpn_protocols, vec![b"h2".to_vec()]);

        for idx in 0..(MAX_CACHED_LEAVES + 16) {
            let host = format!("h{idx}.lru.test");
            let _ = ca
                .server_config_with_custom(&host, b"http/1.1", None)
                .unwrap();
        }
        assert_eq!(ca.leaves.read().unwrap().len(), MAX_CACHED_LEAVES);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn spki_hashes_cover_root_and_minted_leaf_certificates() {
        let dir = std::env::temp_dir().join(format!("zniff-ca-spki-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let ca = Ca::open(&dir).unwrap();
        let hashes = ca.spki_hashes_base64();
        assert_eq!(hashes.len(), 2, "root CA and leaf key have distinct SPKI");
        for hash in &hashes {
            assert_eq!(hash.len(), 44, "Base64 SHA-256 must be 44 chars: {hash}");
        }

        let leaf_entry = ca.sign_leaf_entry("api.vicanso.dev", 1).unwrap();
        // Minted leaf shares `leaf_key`, so its DER SPKI hash must match `hashes[1]`.
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::NoCa;
        params.subject_alt_names = vec![san_for("api.vicanso.dev").unwrap()];
        let signed = params
            .signed_by(&ca.leaf_key, &ca.active.read().unwrap().issuer)
            .unwrap();
        let leaf_spki = extract_spki_der(signed.der().as_ref()).expect("leaf SPKI");
        let leaf_digest = ring::digest::digest(&ring::digest::SHA256, leaf_spki);
        let expected = crate::session::base64_encode(leaf_digest.as_ref());
        assert_eq!(hashes[1], expected);
        assert_eq!(leaf_entry.used_seq.load(Ordering::Relaxed), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
