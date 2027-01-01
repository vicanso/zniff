//! Root CA stored in the user data directory, and per-host leaf certificates.
//!
//! The root is installed into the current user's trust store and kept when
//! the app exits. The private key stays in that directory.

use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

#[path = "ca_mobile.rs"]
mod ca_mobile;
#[allow(unused_imports)]
pub use ca_mobile::*;

#[path = "ca_pem.rs"]
mod ca_pem;
#[cfg(test)]
pub use ca_pem::clear_mobile_data_dir_for_test;
#[allow(unused_imports)]
pub use ca_pem::{
    PlatformKind, certs_from_pem, current_platform_kind, data_dir, default_platform_data_dir_for,
    extract_ca_common_name, extract_spki_der, key_from_pem, read_der_tlv, set_data_dir_override,
    should_probe_hostname,
};

#[path = "ca_trust.rs"]
mod ca_trust;
#[allow(unused_imports)]
pub use ca_trust::{
    CaStatus, IOS_SIM_PROXY_HOST, IosSimOutcome, LinuxDistroFamily, classify_trust_status,
    clear_ios_simulator_proxies, detect_linux_distro_from, install, install_ios_simulators,
    is_cert_file_trusted, linux_system_ca_command, linux_system_ca_command_for,
    mobile_install_guidance, mobile_install_guidance_in, mobile_remove_guidance,
    parse_booted_simulators, parse_macos_trust_settings, remove, simctl_add_root_cert_args,
    simctl_clear_proxy_args, simctl_set_proxy_args, trust_status,
};

#[cfg(test)]
#[path = "ca_tests.rs"]
mod tests;

pub use crate::external_ca::ExternalCaSummary;
use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use ca_pem::{
    CA_NAME, ca_der_from_pem, default_ca_common_name, extract_spki_der as pem_extract_spki_der,
    load_custom_cert_pair, lookup_custom_cert_in_set, normalize_ca_host, san_for,
    scan_cert_dir_files, write_secret,
};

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
    key_logger: Arc<crate::tls_keylog::TlsKeyLogger>,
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
        ca_pem::set_mobile_data_dir_inner(dir.into());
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
            .and_then(|cert| pem_extract_spki_der(cert.der().as_ref()).map(ToOwned::to_owned))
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
            key_logger: crate::tls_keylog::TlsKeyLogger::new_disabled(),
        })
    }

    /// Returns the shared runtime-configurable NSS key logger attached to CA configs.
    pub fn key_logger(&self) -> &Arc<crate::tls_keylog::TlsKeyLogger> {
        &self.key_logger
    }

    /// Updates or disables TLS key logging (`SSLKEYLOGFILE`) on all CA server configs.
    pub fn set_key_log_path(&self, path: Option<PathBuf>) -> Result<()> {
        self.key_logger.set_path(path)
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
            pem_extract_spki_der(ca_der.as_ref()),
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
            config.key_log = Arc::clone(&self.key_logger) as Arc<dyn rustls::KeyLog>;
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
        base.key_log = Arc::clone(&self.key_logger) as Arc<dyn rustls::KeyLog>;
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
    let ca_name = ca_pem::extract_ca_common_name(&ca_der).unwrap_or_else(|| CA_NAME.to_string());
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
