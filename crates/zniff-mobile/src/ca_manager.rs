//! Mobile Root CA lifecycle, `.p12` PKCS#12 import/export, OS trust payloads,
//! and `https://zniff.local/probe` HTTPS verification state.

use std::path::{Path, PathBuf};

use nsh_core::platform::HttpRequest;
use serde::{Deserialize, Serialize};
use zniff_core::ca::{
    self, Ca, CaStatus, P12Preview, build_ios_mobileconfig, cert_sha256_fingerprint, export_p12_in,
    import_p12_in, preview_p12, validate_p12_export_password_in,
};
use zniff_core::i18n::Lang;

use crate::host_bridge::{
    CaExportP12Payload, CaImportP12Payload, CaInstallPayload, HostCommand, encode_base64,
};

pub const TLS_PROBE_URL: &str = "https://zniff.local/probe";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TlsProbeState {
    #[default]
    Idle,
    Probing,
    Trusted(String),
    Untrusted(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaStateSnapshot {
    pub ca_dir: PathBuf,
    pub loaded: bool,
    pub ca_name: String,
    pub fingerprint_sha256: String,
    pub is_external: bool,
    pub os_trusted: bool,
    pub trust_status: CaStatusKind,
    pub tls_probe: TlsProbeState,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CaStatusKind {
    Trusted,
    InstalledUntrusted,
    #[default]
    NotInstalled,
}

impl From<CaStatus> for CaStatusKind {
    fn from(value: CaStatus) -> Self {
        match value {
            CaStatus::Trusted => Self::Trusted,
            CaStatus::InstalledUntrusted => Self::InstalledUntrusted,
            CaStatus::NotInstalled => Self::NotInstalled,
        }
    }
}

impl Default for CaStateSnapshot {
    fn default() -> Self {
        Self {
            ca_dir: PathBuf::new(),
            loaded: false,
            ca_name: "zniff CA".to_string(),
            fingerprint_sha256: String::new(),
            is_external: false,
            os_trusted: false,
            trust_status: CaStatusKind::NotInstalled,
            tls_probe: TlsProbeState::Idle,
            last_error: None,
        }
    }
}

/// Loads or initializes the mobile `zniff CA` under `ca_dir` and returns its UI snapshot.
pub fn load_ca_snapshot(ca_dir: &Path) -> CaStateSnapshot {
    match Ca::open_in_dir(ca_dir) {
        Ok(ca) => snapshot_from_ca(&ca, ca_dir),
        Err(err) => CaStateSnapshot {
            ca_dir: ca_dir.to_path_buf(),
            loaded: false,
            last_error: Some(err.to_string()),
            ..CaStateSnapshot::default()
        },
    }
}

fn snapshot_from_ca(ca: &Ca, ca_dir: &Path) -> CaStateSnapshot {
    let der = ca.cert_der();
    let fingerprint_sha256 = cert_sha256_fingerprint(der.as_ref());
    let trust_status = CaStatusKind::from(ca.trust_status());
    CaStateSnapshot {
        ca_dir: ca_dir.to_path_buf(),
        loaded: true,
        ca_name: ca.ca_name(),
        fingerprint_sha256,
        is_external: ca.is_external(),
        os_trusted: trust_status == CaStatusKind::Trusted,
        trust_status,
        tls_probe: TlsProbeState::Idle,
        last_error: None,
    }
}

/// Builds the platform-agnostic [`HostCommand::CaInstall`] containing PEM, DER base64,
/// SHA-256 fingerprint, and iOS `.mobileconfig` XML payload.
pub fn build_install_command(ca_dir: &Path, lang: Lang) -> Result<HostCommand, String> {
    let ca = Ca::open_in_dir(ca_dir).map_err(|e| e.to_string())?;
    let der = ca.cert_der();
    let pem = std::fs::read_to_string(ca.cert_path()).map_err(|e| e.to_string())?;
    let mobileconfig_xml = build_ios_mobileconfig(&ca, lang).ok();
    Ok(HostCommand::CaInstall(CaInstallPayload {
        ca_name: ca.ca_name(),
        pem,
        cert_der_base64: encode_base64(der.as_ref()),
        sha256_fingerprint: cert_sha256_fingerprint(der.as_ref()),
        mobileconfig_xml,
    }))
}

/// Exports the active `zniff CA` + private key into a password-protected `.p12` container
/// and wraps it into [`HostCommand::CaExportP12`], localizing validation errors to `lang`.
pub fn build_export_p12_command_in(
    ca_dir: &Path,
    password: &str,
    lang: Lang,
) -> Result<HostCommand, String> {
    validate_p12_export_password_in(password, lang).map_err(|e| e.to_string())?;
    let ca = Ca::open_in_dir(ca_dir).map_err(|e| e.to_string())?;
    let bytes = export_p12_in(&ca, password, lang).map_err(|e| e.to_string())?;
    Ok(HostCommand::CaExportP12(CaExportP12Payload {
        filename: "zniff-ca.p12".to_string(),
        p12_base64: encode_base64(&bytes),
    }))
}

/// Exports the active `zniff CA` + private key into a password-protected `.p12` container
/// and wraps it into [`HostCommand::CaExportP12`].
pub fn build_export_p12_command(ca_dir: &Path, password: &str) -> Result<HostCommand, String> {
    build_export_p12_command_in(ca_dir, password, Lang::Zh)
}

/// Previews `.p12` identity metadata before committing replacement of the local CA.
pub fn preview_p12_bytes(p12_bytes: &[u8], password: &str) -> Result<P12Preview, String> {
    preview_p12(p12_bytes, password).map_err(|e| e.to_string())
}

/// Imports a `.p12` certificate + private key into `ca_dir`, localizing validation errors to `lang`.
pub fn import_p12_into_dir_in(
    ca_dir: &Path,
    p12_bytes: &[u8],
    password: &str,
    lang: Lang,
) -> Result<CaStateSnapshot, String> {
    let ca = import_p12_in(ca_dir, p12_bytes, password, lang).map_err(|e| e.to_string())?;
    Ok(snapshot_from_ca(&ca, ca_dir))
}

/// Imports a `.p12` certificate + private key into `ca_dir` and returns the updated snapshot.
pub fn import_p12_into_dir(
    ca_dir: &Path,
    p12_bytes: &[u8],
    password: &str,
) -> Result<CaStateSnapshot, String> {
    import_p12_into_dir_in(ca_dir, p12_bytes, password, Lang::Zh)
}

/// Builds the host command asking Android/iOS file picker to provide a `.p12` bundle.
pub fn request_host_p12_import(password: String) -> HostCommand {
    HostCommand::CaImportP12(CaImportP12Payload {
        password,
        p12_base64: None,
    })
}

/// Executes a TLS trust probe against `https://zniff.local/probe` via NSH native `fetch`
/// (honoring system/profile certificate trust on iOS and Android).
pub async fn run_tls_probe(url: Option<&str>) -> TlsProbeState {
    let target = url.unwrap_or(TLS_PROBE_URL);
    match nsh_core::prelude::fetch(HttpRequest::get(target)).await {
        Ok(resp) if (200..400).contains(&resp.head.status) => {
            TlsProbeState::Trusted(format!("HTTPS {} OK", resp.head.status))
        }
        Ok(resp) => TlsProbeState::Untrusted(format!("HTTP {}", resp.head.status)),
        Err(err) => TlsProbeState::Untrusted(format!("{err:?}")),
    }
}

/// Returns localized platform-specific trust follow-up guidance reusing [`zniff_core::ca`].
pub fn trust_guidance_in(os_is_ios: bool, lang: Lang) -> &'static str {
    let kind = if os_is_ios {
        ca::PlatformKind::Ios
    } else {
        ca::PlatformKind::Android
    };
    ca::mobile_install_guidance_in(kind, lang).unwrap_or(match lang {
        Lang::Zh => "请在系统信任存储中安装根证书。",
        Lang::En => "Install CA certificate in system trust store.",
    })
}

/// Returns concise platform-specific trust follow-up guidance reusing [`zniff_core::ca`].
#[allow(dead_code)]
pub fn trust_guidance(os_is_ios: bool) -> &'static str {
    trust_guidance_in(os_is_ios, Lang::Zh)
}
