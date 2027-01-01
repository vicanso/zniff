//! Mobile CA helpers: password-protected PKCS#12 (`.p12`) import/export
//! and Apple Configuration Profile (`.mobileconfig`) generation.

#[path = "ca_p12_crypto.rs"]
mod ca_p12_crypto;

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rcgen::{Issuer, KeyPair, PublicKeyData};
use ring::digest::{self, SHA256};
use ring::rand::SystemRandom;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use self::ca_p12_crypto::{
    decode_bmp_string, decrypt_pbe_algorithm, der_bmp_string, der_cat, der_integer_u64, der_seq,
    der_tlv, der_u64, encode_mac_data, encrypt_pbes2_parts, expect_tlv, expect_tlv_exact,
    verify_mac_data,
};
use crate::ca::{Ca, extract_ca_common_name, extract_spki_der, read_der_tlv};
use crate::external_ca::parse_x509_ca_validity_and_is_ca;
use crate::i18n::{Lang, t};
use crate::session::base64_encode;

/// Minimum password length enforced when exporting a password-protected `.p12` bundle.
#[allow(dead_code)]
pub const MIN_P12_EXPORT_PASSWORD_LEN: usize = 6;

const MAX_P12_BYTES: usize = 1024 * 1024;

// PKCS#7 / PKCS#12 / X.509 OID payloads (excluding DER tag and length).
const OID_PKCS7_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];
const OID_PKCS7_ENCRYPTED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x06];
#[rustfmt::skip]
const OID_KEY_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x01];
#[rustfmt::skip]
const OID_SHROUDED_KEY_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x02];
#[rustfmt::skip]
const OID_CERT_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x03];
#[rustfmt::skip]
const OID_SAFE_CONTENTS_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x06];
const OID_X509_CERT: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x16, 0x01];
const OID_FRIENDLY_NAME: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x14];
const OID_LOCAL_KEY_ID: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x15];
const OID_TRUSTED_KEY_USAGE: &[u8] = &[
    0x60, 0x86, 0x48, 0x01, 0x86, 0xf9, 0x66, 0xad, 0xca, 0x7b, 0x01, 0x01,
];
const OID_ANY_EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25, 0x00];
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(1);

/// Non-mutating validation & fingerprint summary returned by [`preview_p12`].
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P12Preview {
    pub ca_name: String,
    pub sha256_fingerprint: String,
    pub sha256_bytes: [u8; 32],
    pub spki_sha256_base64: String,
    pub not_before: i64,
    pub not_after: i64,
    pub is_ca: bool,
    pub cert_der: Vec<u8>,
}

/// Computes the raw SHA-256 digest of a DER-encoded X.509 certificate.
#[allow(dead_code)]
pub fn cert_sha256_bytes(cert_der: &[u8]) -> [u8; 32] {
    digest::digest(&SHA256, cert_der)
        .as_ref()
        .try_into()
        .expect("32-byte sha256")
}

/// Formats an uppercase colon-separated SHA-256 fingerprint (`AA:BB:...`) for a DER certificate.
#[allow(dead_code)]
pub fn cert_sha256_fingerprint(cert_der: &[u8]) -> String {
    let bytes = cert_sha256_bytes(cert_der);
    let mut out = String::with_capacity(95);
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(':');
        }
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

/// Validation failure reasons for password-protected `.p12` export.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P12PasswordError {
    EmptyOrWhitespace,
    ContainsNul,
    TooShort { min: usize },
}

impl P12PasswordError {
    #[allow(dead_code)]
    pub fn message_in(self, lang: Lang) -> String {
        match (self, lang) {
            (Self::EmptyOrWhitespace, Lang::Zh) => {
                "导出 .p12 口令不能为空或仅包含空白字符".to_string()
            }
            (Self::EmptyOrWhitespace, Lang::En) => {
                "Export .p12 password cannot be empty or whitespace".to_string()
            }
            (Self::ContainsNul, Lang::Zh) => "导出 .p12 口令不能包含空字符".to_string(),
            (Self::ContainsNul, Lang::En) => {
                "Export .p12 password cannot contain NUL characters".to_string()
            }
            (Self::TooShort { min }, Lang::Zh) => {
                format!("导出 .p12 口令长度至少需要 {min} 个字符")
            }
            (Self::TooShort { min }, Lang::En) => {
                format!("Export .p12 password must be at least {min} characters")
            }
        }
    }
}

/// Checks password strength rules for exporting a `.p12` CA bundle without language formatting.
#[allow(dead_code)]
pub fn check_p12_export_password(password: &str) -> std::result::Result<(), P12PasswordError> {
    if password.trim().is_empty() {
        return Err(P12PasswordError::EmptyOrWhitespace);
    }
    if password.contains('\0') {
        return Err(P12PasswordError::ContainsNul);
    }
    if password.chars().count() < MIN_P12_EXPORT_PASSWORD_LEN {
        return Err(P12PasswordError::TooShort {
            min: MIN_P12_EXPORT_PASSWORD_LEN,
        });
    }
    Ok(())
}

/// Validates password strength rules for exporting a `.p12` CA bundle in `lang`.
#[allow(dead_code)]
pub fn validate_p12_export_password_in(password: &str, lang: Lang) -> Result<()> {
    check_p12_export_password(password).map_err(|err| anyhow::anyhow!(err.message_in(lang)))
}

fn validate_exportable_ca(
    ca: &Ca,
    password: &str,
    lang: Lang,
) -> Result<(String, Vec<u8>, Vec<u8>)> {
    validate_p12_export_password_in(password, lang)?;
    let (ca_name, ca_der, key_pkcs8_der) = ca.export_materials();
    let (_, _, is_ca) = parse_x509_ca_validity_and_is_ca(ca_der.as_ref()).with_context(|| {
        t(
            lang,
            "校验待导出根证书 X.509 结构",
            "Failed to inspect root CA X.509 certificate",
        )
    })?;
    if !is_ca {
        bail!(
            "{}",
            t(
                lang,
                "当前证书不是 CA 根证书，无法导出",
                "Current certificate is not a CA root and cannot be exported",
            )
        );
    }
    Ok((ca_name, ca_der.as_ref().to_vec(), key_pkcs8_der.to_vec()))
}

/// Exports the active CA certificate and private key as a password-protected `.p12` bundle in `lang`.
#[allow(dead_code)]
pub fn export_p12_in(ca: &Ca, password: &str, lang: Lang) -> Result<Vec<u8>> {
    let (ca_name, ca_der, key_pkcs8_der) = validate_exportable_ca(ca, password, lang)?;
    let rng = SystemRandom::new();
    let attrs = encode_bag_attributes(&ca_name, &cert_sha256_bytes(&ca_der)[..20], false);
    let cert_safe = der_seq(&[&encode_cert_bag(&ca_der, &attrs)]);
    let cert_ci = encode_encrypted_data_ci(&rng, password, &cert_safe)?;
    let (key_alg, key_ct) = encrypt_pbes2_parts(&rng, password, &key_pkcs8_der)?;
    let enc_key = der_seq(&[&key_alg, &der_tlv(0x04, &key_ct)]);
    let key_ci = encode_pkcs7_data_ci(&der_seq(&[&encode_shrouded_key_bag(&enc_key, &attrs)]));
    let auth_safe_bytes = der_seq(&[&cert_ci, &key_ci]);
    let auth_safe_ci = encode_pkcs7_data_ci(&auth_safe_bytes);
    let mac = encode_mac_data(&rng, password, &auth_safe_bytes)?;
    Ok(der_seq(&[&der_integer_u64(3), &auth_safe_ci, &mac]))
}

/// Builds a pure-Rust certificate-only PKCS#12 truststore (no private key) containing the
/// active `zniff CA` with Java `trustedKeyUsage` (`anyExtendedKeyUsage`) attributes.
#[allow(dead_code)]
pub fn build_ca_truststore_p12(ca: &Ca, password: &str) -> Result<Vec<u8>> {
    let (ca_name, ca_der, _) = validate_exportable_ca(ca, password, Lang::En)?;
    let rng = SystemRandom::new();
    let attrs = encode_bag_attributes(&ca_name, &cert_sha256_bytes(&ca_der)[..20], true);
    let cert_safe = der_seq(&[&encode_cert_bag(&ca_der, &attrs)]);
    let cert_ci = encode_encrypted_data_ci(&rng, password, &cert_safe)?;
    let auth_safe_bytes = der_seq(&[&cert_ci]);
    let auth_safe_ci = encode_pkcs7_data_ci(&auth_safe_bytes);
    let mac = encode_mac_data(&rng, password, &auth_safe_bytes)?;
    Ok(der_seq(&[&der_integer_u64(3), &auth_safe_ci, &mac]))
}

/// Verifies a certificate-only PKCS#12 truststore bundle (`password`, MAC, non-empty cert bags,
/// zero private keys) and returns its extracted DER-encoded X.509 certificates.
#[allow(dead_code)]
pub fn verify_truststore_p12(p12_bytes: &[u8], password: &str) -> Result<Vec<Vec<u8>>> {
    if p12_bytes.is_empty() || p12_bytes.len() > MAX_P12_BYTES {
        bail!("invalid PKCS#12 truststore byte length");
    }
    let (auth_safe_bytes, mac_bytes) =
        parse_pfx_envelope(p12_bytes).map_err(|e| localize_p12_err(e, Lang::En))?;
    verify_mac_data(mac_bytes, password, auth_safe_bytes)
        .map_err(|e| localize_p12_err(e, Lang::En))?;
    let bags =
        collect_p12_bags(auth_safe_bytes, password).map_err(|e| localize_p12_err(e, Lang::En))?;
    if !bags.keys.is_empty() {
        bail!("truststore PKCS#12 must not contain private keys");
    }
    if bags.certs.is_empty() {
        bail!("truststore PKCS#12 contains no certificates");
    }
    Ok(bags.certs.into_iter().map(|c| c.der).collect())
}

/// Exports the active CA certificate and private key as a password-protected PKCS#12 (`.p12`) bundle.
#[allow(dead_code)]
pub fn export_p12(ca: &Ca, password: &str) -> Result<Vec<u8>> {
    export_p12_in(ca, password, Lang::Zh)
}

/// Validates and previews a password-protected `.p12` CA bundle in `lang` without mutating disk.
#[allow(dead_code)]
pub fn preview_p12_in(p12_bytes: &[u8], password: &str, lang: Lang) -> Result<P12Preview> {
    Ok(parse_and_verify_p12_in(p12_bytes, password, now_unix_secs(), lang)?.0)
}

/// Validates and previews a password-protected `.p12` CA bundle without touching the filesystem.
#[allow(dead_code)]
pub fn preview_p12(p12_bytes: &[u8], password: &str) -> Result<P12Preview> {
    preview_p12_in(p12_bytes, password, Lang::Zh)
}

/// Imports a password-protected `.p12` CA bundle into `dir`, localizing validation errors to `lang`.
#[allow(dead_code)]
pub fn import_p12_in(dir: &Path, p12_bytes: &[u8], password: &str, lang: Lang) -> Result<Ca> {
    import_p12_at_in(dir, p12_bytes, password, now_unix_secs(), lang)
}

/// Imports a password-protected `.p12` CA bundle into `dir`, atomically writing `ca.crt` and `ca.key`
/// (`0600` on Unix) only after all password, MAC, CA constraint, and key-match checks pass.
#[allow(dead_code)]
pub fn import_p12(dir: &Path, p12_bytes: &[u8], password: &str) -> Result<Ca> {
    import_p12_in(dir, p12_bytes, password, Lang::Zh)
}

pub fn import_p12_at(dir: &Path, p12_bytes: &[u8], password: &str, now_unix: i64) -> Result<Ca> {
    import_p12_at_in(dir, p12_bytes, password, now_unix, Lang::Zh)
}

fn import_p12_at_in(
    dir: &Path,
    p12_bytes: &[u8],
    password: &str,
    now_unix: i64,
    lang: Lang,
) -> Result<Ca> {
    let (preview, key_pair) = parse_and_verify_p12_in(p12_bytes, password, now_unix, lang)?;
    let cert_pem = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        wrap_base64_lines(&base64_encode(&preview.cert_der), 64, "")
    );
    let key_pem = key_pair.serialize_pem();
    let ca = Ca::from_pem_pair(dir.to_path_buf(), cert_pem.clone(), key_pem.clone())?;
    atomic_write_ca_pair(dir, &cert_pem, &key_pem)?;
    Ok(ca)
}

/// Generates an Apple Configuration Profile (`.mobileconfig`) XML payload for iOS root CA installation.
#[allow(dead_code)]
pub fn build_ios_mobileconfig(ca: &Ca, lang: Lang) -> Result<String> {
    let (ca_name, ca_der, _) = ca.export_materials();
    if ca_der.as_ref().is_empty() {
        bail!("根证书为空，无法生成 .mobileconfig");
    }
    let (_, _, is_ca) =
        parse_x509_ca_validity_and_is_ca(ca_der.as_ref()).context("校验根证书 X.509 结构")?;
    if !is_ca {
        bail!("当前证书不是 CA 根证书，无法生成 .mobileconfig");
    }
    let fp = cert_sha256_bytes(ca_der.as_ref());
    let short_fp = fp[..8].iter().fold(String::with_capacity(16), |mut s, &b| {
        let _ = write!(&mut s, "{b:02x}");
        s
    });
    let profile_uuid = deterministic_uuid(b"zniff-mobileconfig-profile:", &fp);
    let cert_uuid = deterministic_uuid(b"zniff-mobileconfig-root-cert:", &fp);
    let cert_b64 = wrap_base64_lines(&base64_encode(ca_der.as_ref()), 76, "\t\t\t");
    let display_name = xml_escape(&format!(
        "{ca_name}{}",
        t(lang, "（HTTPS 抓包根证书）", " Root CA")
    ));
    let cert_display = xml_escape(&ca_name);
    let profile_desc = xml_escape(t(
        lang,
        "用于 zniff 本地 HTTPS 抓包解密。安装描述文件后，请前往「设置 → 通用 → 关于本机 → 证书信任设置」开启完全信任。",
        "Enables zniff local HTTPS inspection. After installing this profile, enable Full Trust in Settings -> General -> About -> Certificate Trust Settings.",
    ));
    let cert_desc = xml_escape(t(
        lang,
        "zniff 本地中间人调试根证书",
        "zniff Root Certificate for local HTTPS inspection",
    ));
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>PayloadContent</key>\n\t<array>\n\t\t<dict>\n\
         \t\t\t<key>PayloadCertificateFileName</key>\n\t\t\t<string>zniff-ca.cer</string>\n\
         \t\t\t<key>PayloadContent</key>\n\t\t\t<data>\n{cert_b64}\n\t\t\t</data>\n\
         \t\t\t<key>PayloadDescription</key>\n\t\t\t<string>{cert_desc}</string>\n\
         \t\t\t<key>PayloadDisplayName</key>\n\t\t\t<string>{cert_display}</string>\n\
         \t\t\t<key>PayloadIdentifier</key>\n\t\t\t<string>dev.zniff.ca.root.{short_fp}</string>\n\
         \t\t\t<key>PayloadType</key>\n\t\t\t<string>com.apple.security.root</string>\n\
         \t\t\t<key>PayloadUUID</key>\n\t\t\t<string>{cert_uuid}</string>\n\
         \t\t\t<key>PayloadVersion</key>\n\t\t\t<integer>1</integer>\n\
         \t\t</dict>\n\t</array>\n\
         \t<key>PayloadDescription</key>\n\t<string>{profile_desc}</string>\n\
         \t<key>PayloadDisplayName</key>\n\t<string>{display_name}</string>\n\
         \t<key>PayloadIdentifier</key>\n\t<string>dev.zniff.ca.profile.{short_fp}</string>\n\
         \t<key>PayloadOrganization</key>\n\t<string>zniff</string>\n\
         \t<key>PayloadRemovalDisallowed</key>\n\t<false/>\n\
         \t<key>PayloadType</key>\n\t<string>Configuration</string>\n\
         \t<key>PayloadUUID</key>\n\t<string>{profile_uuid}</string>\n\
         \t<key>PayloadVersion</key>\n\t<integer>1</integer>\n</dict>\n</plist>\n"
    ))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn localize_p12_err(err: anyhow::Error, lang: Lang) -> anyhow::Error {
    if lang == Lang::Zh {
        return err;
    }
    let msg = err.to_string();
    let mapped = if msg.contains("口令错误") || msg.contains("完整性校验") {
        "Invalid PKCS#12 password or MAC integrity check failed"
    } else if msg.contains("不支持") {
        "Unsupported PKCS#12 cipher or digest algorithm"
    } else {
        "Invalid PKCS#12 data"
    };
    anyhow::anyhow!("{mapped}")
}

fn parse_and_verify_p12_in(
    p12_bytes: &[u8],
    password: &str,
    now_unix: i64,
    lang: Lang,
) -> Result<(P12Preview, KeyPair)> {
    if password.is_empty() || password.contains('\0') {
        bail!(
            "{}",
            t(
                lang,
                "请输入有效的非空 .p12 导入口令",
                "Enter a valid non-empty .p12 import password",
            )
        );
    }
    if p12_bytes.is_empty() || p12_bytes.len() > MAX_P12_BYTES {
        match lang {
            Lang::Zh => bail!("PKCS#12 文件大小无效（允许 1..={MAX_P12_BYTES} 字节）"),
            Lang::En => bail!("Invalid PKCS#12 size (allowed 1..={MAX_P12_BYTES} bytes)"),
        }
    }
    let (auth_safe_bytes, mac_bytes) =
        parse_pfx_envelope(p12_bytes).map_err(|e| localize_p12_err(e, lang))?;
    verify_mac_data(mac_bytes, password, auth_safe_bytes).map_err(|e| localize_p12_err(e, lang))?;

    let bags =
        collect_p12_bags(auth_safe_bytes, password).map_err(|e| localize_p12_err(e, lang))?;
    if bags.keys.is_empty() || bags.certs.is_empty() {
        bail!(
            "{}",
            t(
                lang,
                "PKCS#12 中缺少私钥或 X.509 证书",
                "PKCS#12 bundle is missing a private key or X.509 certificate",
            )
        );
    }
    if !bags.keys.iter().any(|k| k.encrypted) {
        bail!(
            "{}",
            t(
                lang,
                "PKCS#12 私钥未加密保护，拒绝导入",
                "Refusing to import PKCS#12 with unencrypted private key",
            )
        );
    }
    let (key_pair, matched_cert) = match_key_and_cert(&bags.keys, &bags.certs, lang)?;
    verify_matched_ca_cert_in(key_pair, matched_cert, now_unix, lang)
}

fn verify_matched_ca_cert_in(
    key_pair: KeyPair,
    matched_cert: &ParsedCert,
    now_unix: i64,
    lang: Lang,
) -> Result<(P12Preview, KeyPair)> {
    let (not_before, not_after, is_ca) = parse_x509_ca_validity_and_is_ca(&matched_cert.der)
        .with_context(|| {
            t(
                lang,
                "解析 PKCS#12 证书 X.509 结构失败",
                "Failed to parse PKCS#12 X.509 certificate",
            )
        })?;
    if !is_ca {
        bail!(
            "{}",
            t(
                lang,
                "PKCS#12 证书不是 CA 根证书（BasicConstraints cA != true）",
                "PKCS#12 certificate is not a CA root (BasicConstraints cA != true)",
            )
        );
    }
    if now_unix < not_before || now_unix > not_after {
        bail!(
            "{}",
            t(
                lang,
                "PKCS#12 根证书已过期或尚未生效",
                "PKCS#12 root CA certificate is expired or not yet valid",
            )
        );
    }
    let cert_der_ref = CertificateDer::from(matched_cert.der.clone());
    let ca_name = extract_ca_common_name(&cert_der_ref)
        .or_else(|| matched_cert.friendly_name.clone())
        .unwrap_or_else(|| "zniff CA".to_string());
    let spki = extract_spki_der(&matched_cert.der).with_context(|| {
        t(
            lang,
            "读取证书 SPKI 失败",
            "Failed to read certificate SPKI",
        )
    })?;
    let probe_key = KeyPair::try_from(key_pair.serialize_der())
        .with_context(|| t(lang, "克隆 CA 私钥失败", "Failed to clone CA private key"))?;
    let _ = Issuer::from_ca_cert_der(&cert_der_ref, probe_key).with_context(|| {
        t(
            lang,
            "证书与私钥无法构成有效 CA 签发器",
            "Certificate and private key cannot form a valid CA issuer",
        )
    })?;

    Ok((
        P12Preview {
            ca_name,
            sha256_fingerprint: cert_sha256_fingerprint(&matched_cert.der),
            sha256_bytes: cert_sha256_bytes(&matched_cert.der),
            spki_sha256_base64: base64_encode(digest::digest(&SHA256, spki).as_ref()),
            not_before,
            not_after,
            is_ca,
            cert_der: matched_cert.der.clone(),
        },
        key_pair,
    ))
}

fn parse_pfx_envelope(p12_bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let pfx_body = expect_tlv_exact(p12_bytes, 0x30, "PKCS#12 顶层")?;
    let (ver_bytes, rest) = expect_tlv(pfx_body, 0x02, "PKCS#12 version")?;
    if der_u64(ver_bytes) != Some(3) {
        bail!("仅支持 PKCS#12 v3");
    }
    let (safe_body, rest) = expect_tlv(rest, 0x30, "PKCS#12 authSafe")?;
    let mac_body = expect_tlv_exact(rest, 0x30, "PKCS#12 完整性校验 (MacData)")?;
    let (oid, ci_rest) = expect_tlv(safe_body, 0x06, "authSafe contentType")?;
    if oid != OID_PKCS7_DATA {
        bail!("PKCS#12 authSafe 必须是 pkcs7-data");
    }
    let ctx_body = expect_tlv_exact(ci_rest, 0xa0, "authSafe content [0]")?;
    Ok((
        expect_tlv_exact(ctx_body, 0x04, "authSafe OCTET STRING")?,
        mac_body,
    ))
}

struct ParsedCert {
    der: Vec<u8>,
    local_key_id: Option<Vec<u8>>,
    friendly_name: Option<String>,
}

struct ParsedKey {
    der: Vec<u8>,
    local_key_id: Option<Vec<u8>>,
    encrypted: bool,
}

#[derive(Default)]
struct CollectedBags {
    certs: Vec<ParsedCert>,
    keys: Vec<ParsedKey>,
}

fn collect_p12_bags(auth_safe_bytes: &[u8], password: &str) -> Result<CollectedBags> {
    let mut rest = expect_tlv_exact(auth_safe_bytes, 0x30, "AuthenticatedSafe")?;
    let mut out = CollectedBags::default();
    while !rest.is_empty() {
        let (ci_body, next) = expect_tlv(rest, 0x30, "Safe ContentInfo")?;
        rest = next;
        let (oid, ci_rest) = expect_tlv(ci_body, 0x06, "ContentInfo OID")?;
        let ctx_body = expect_tlv_exact(ci_rest, 0xa0, "ContentInfo content [0]")?;
        if oid == OID_PKCS7_DATA {
            parse_safe_contents(
                expect_tlv_exact(ctx_body, 0x04, "pkcs7-data")?,
                password,
                false,
                &mut out,
            )?;
        } else if oid == OID_PKCS7_ENCRYPTED_DATA {
            let body = expect_tlv_exact(ctx_body, 0x30, "EncryptedData")?;
            let (ver, r) = expect_tlv(body, 0x02, "EncryptedData version")?;
            if der_u64(ver) != Some(0) {
                bail!("不支持的 EncryptedData 版本");
            }
            let eci = expect_tlv_exact(r, 0x30, "EncryptedContentInfo")?;
            let (e_oid, r) = expect_tlv(eci, 0x06, "EncryptedContentInfo OID")?;
            if e_oid != OID_PKCS7_DATA {
                bail!("EncryptedContentInfo 内部必须是 pkcs7-data");
            }
            let (alg, r) = expect_tlv(r, 0x30, "EncryptedContentInfo 算法")?;
            let safe_bytes =
                decrypt_pbe_algorithm(alg, expect_tlv_exact(r, 0x80, "密文")?, password)?;
            parse_safe_contents(&safe_bytes, password, true, &mut out)?;
        }
    }
    Ok(out)
}

fn parse_safe_contents(
    safe_bytes: &[u8],
    password: &str,
    from_encrypted_safe: bool,
    out: &mut CollectedBags,
) -> Result<()> {
    let mut rest = expect_tlv_exact(safe_bytes, 0x30, "SafeContents")?;
    while !rest.is_empty() {
        let (bag_body, next) = expect_tlv(rest, 0x30, "SafeBag")?;
        rest = next;
        let (bag_oid, bag_rest) = expect_tlv(bag_body, 0x06, "SafeBag bagId")?;
        let (val_body, attr_rest) = expect_tlv(bag_rest, 0xa0, "SafeBag bagValue")?;
        let (local_key_id, friendly_name) = parse_bag_attributes(attr_rest)?;
        match bag_oid {
            OID_CERT_BAG => {
                let bag = expect_tlv_exact(val_body, 0x30, "CertBag")?;
                let (cert_oid, r) = expect_tlv(bag, 0x06, "CertBag certId")?;
                if cert_oid != OID_X509_CERT {
                    bail!("仅支持 X.509 CertBag");
                }
                let der = expect_tlv_exact(
                    expect_tlv_exact(r, 0xa0, "CertBag [0]")?,
                    0x04,
                    "CertBag DER",
                )?;
                out.certs.push(ParsedCert {
                    der: der.to_vec(),
                    local_key_id,
                    friendly_name,
                });
            }
            OID_SHROUDED_KEY_BAG => {
                let epki = expect_tlv_exact(val_body, 0x30, "EncryptedPrivateKeyInfo")?;
                let (alg_body, r) = expect_tlv(epki, 0x30, "EncryptedPrivateKeyInfo 算法")?;
                let ct = expect_tlv_exact(r, 0x04, "EncryptedPrivateKeyInfo 密文")?;
                out.keys.push(ParsedKey {
                    der: decrypt_pbe_algorithm(alg_body, ct, password)?,
                    local_key_id,
                    encrypted: true,
                });
            }
            OID_KEY_BAG => out.keys.push(ParsedKey {
                der: val_body.to_vec(),
                local_key_id,
                encrypted: from_encrypted_safe,
            }),
            OID_SAFE_CONTENTS_BAG => {
                parse_safe_contents(val_body, password, from_encrypted_safe, out)?
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_bag_attributes(rest: &[u8]) -> Result<(Option<Vec<u8>>, Option<String>)> {
    if rest.is_empty() {
        return Ok((None, None));
    }
    let mut attrs = expect_tlv_exact(rest, 0x31, "bagAttributes")?;
    let (mut local_key_id, mut friendly_name) = (None, None);
    while !attrs.is_empty() {
        let (attr_body, next) = expect_tlv(attrs, 0x30, "bagAttribute")?;
        attrs = next;
        let Some((0x06, oid, val_rest)) = read_der_tlv(attr_body) else {
            continue;
        };
        let Some((0x31, val_set, _)) = read_der_tlv(val_rest) else {
            continue;
        };
        if oid == OID_LOCAL_KEY_ID
            && let Some((0x04, id_bytes, _)) = read_der_tlv(val_set)
        {
            local_key_id = Some(id_bytes.to_vec());
        } else if oid == OID_FRIENDLY_NAME
            && let Some((tag, raw_name, _)) = read_der_tlv(val_set)
        {
            friendly_name = match tag {
                0x1e => decode_bmp_string(raw_name),
                0x0c | 0x13 => std::str::from_utf8(raw_name)
                    .ok()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                _ => None,
            };
        }
    }
    Ok((local_key_id, friendly_name))
}

fn match_key_and_cert<'a>(
    keys: &[ParsedKey],
    certs: &'a [ParsedCert],
    lang: Lang,
) -> Result<(KeyPair, &'a ParsedCert)> {
    for key in keys.iter().filter(|k| k.encrypted) {
        let Ok(key_pair) = key_pair_from_der_bytes(&key.der) else {
            continue;
        };
        let key_spki = key_pair.subject_public_key_info();
        let matching: Vec<&ParsedCert> = certs
            .iter()
            .filter(|c| {
                extract_spki_der(&c.der).is_some_and(|s| spki_matches(s, key_spki.as_slice()))
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        let picked = key
            .local_key_id
            .as_ref()
            .and_then(|id| {
                matching
                    .iter()
                    .copied()
                    .find(|c| c.local_key_id.as_ref() == Some(id))
            })
            .unwrap_or(matching[0]);
        return Ok((key_pair, picked));
    }
    if keys
        .iter()
        .any(|k| k.encrypted && key_pair_from_der_bytes(&k.der).is_ok())
    {
        bail!(
            "{}",
            t(
                lang,
                "PKCS#12 中的证书与私钥公钥不匹配",
                "Certificate and private key in PKCS#12 do not match",
            )
        );
    }
    bail!(
        "{}",
        t(
            lang,
            "无法解析 PKCS#12 解密后的私钥（口令错误或密钥格式不受支持）",
            "Unable to decode decrypted PKCS#12 private key (wrong password or unsupported format)",
        )
    )
}

fn extract_ec_spki_bits(spki: &[u8]) -> Option<&[u8]> {
    let body = expect_tlv_exact(spki, 0x30, "spki").ok()?;
    let (alg_body, rest) = expect_tlv(body, 0x30, "alg").ok()?;
    if expect_tlv(alg_body, 0x06, "oid").ok()?.0 != OID_EC_PUBLIC_KEY {
        return None;
    }
    expect_tlv_exact(rest, 0x03, "bits").ok()
}

fn spki_matches(cert_spki: &[u8], key_spki: &[u8]) -> bool {
    cert_spki == key_spki
        || matches!(
            (extract_ec_spki_bits(cert_spki), extract_ec_spki_bits(key_spki)),
            (Some(a), Some(b)) if a == b
        )
}

fn key_pair_from_der_bytes(raw_der: &[u8]) -> Result<KeyPair> {
    if let Ok(kp) = KeyPair::try_from(raw_der.to_vec()) {
        return Ok(kp);
    }
    // LibreSSL may encode PKCS#8 EC keys with explicit curve parameters; re-wrap with namedCurve OID.
    if let Ok(body) = expect_tlv_exact(raw_der, 0x30, "pkcs8")
        && let Ok((_, rest)) = expect_tlv(body, 0x02, "ver")
        && let Ok((alg_body, rest)) = expect_tlv(rest, 0x30, "alg")
        && expect_tlv(alg_body, 0x06, "oid").is_ok_and(|(o, _)| o == OID_EC_PUBLIC_KEY)
        && let Ok((sec1_der, _)) = expect_tlv(rest, 0x04, "inner")
        && let Ok(norm) = wrap_ec_sec1_as_pkcs8(sec1_der)
        && let Ok(kp) = KeyPair::try_from(norm)
    {
        return Ok(kp);
    }
    const RSA_ALG: [u8; 13] = [
        0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let pkcs8 = match PrivateKeyDer::try_from(raw_der) {
        Ok(PrivateKeyDer::Pkcs8(k)) => k.secret_pkcs8_der().to_vec(),
        Ok(PrivateKeyDer::Pkcs1(k)) => der_seq(&[
            &der_integer_u64(0),
            &der_tlv(0x30, &RSA_ALG),
            &der_tlv(0x04, k.secret_pkcs1_der()),
        ]),
        Ok(PrivateKeyDer::Sec1(k)) => wrap_ec_sec1_as_pkcs8(k.secret_sec1_der())?,
        _ => bail!("不支持的私钥 DER 编码"),
    };
    KeyPair::try_from(pkcs8).context("解析 PKCS#8 私钥失败")
}

fn wrap_ec_sec1_as_pkcs8(sec1_der: &[u8]) -> Result<Vec<u8>> {
    const P256_OID: [u8; 10] = [0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
    const P384_OID: [u8; 7] = [0x06, 0x05, 0x2b, 0x81, 0x04, 0x00, 0x22];
    let body = expect_tlv_exact(sec1_der, 0x30, "SEC1 EC")?;
    let (_, after_ver) = expect_tlv(body, 0x02, "SEC1 EC version")?;
    let (priv_bytes, mut rest) = expect_tlv(after_ver, 0x04, "SEC1 EC privateKey")?;
    let mut curve: Option<&[u8]> = None;
    while let Some((tag, ext_body, next)) = read_der_tlv(rest) {
        rest = next;
        if tag == 0xa0
            && let Some((0x06, _, oid_tail)) = read_der_tlv(ext_body)
        {
            curve = Some(&ext_body[..ext_body.len() - oid_tail.len()]);
            break;
        }
    }
    let curve_oid = curve.unwrap_or(if priv_bytes.len() == 48 {
        &P384_OID
    } else {
        &P256_OID
    });
    let alg = der_seq(&[&der_tlv(0x06, OID_EC_PUBLIC_KEY), curve_oid]);
    Ok(der_seq(&[
        &der_integer_u64(0),
        &alg,
        &der_tlv(0x04, sec1_der),
    ]))
}

fn encode_pkcs7_data_ci(inner: &[u8]) -> Vec<u8> {
    der_seq(&[
        &der_tlv(0x06, OID_PKCS7_DATA),
        &der_tlv(0xa0, &der_tlv(0x04, inner)),
    ])
}

fn encode_encrypted_data_ci(
    rng: &SystemRandom,
    password: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let (alg_id, ciphertext) = encrypt_pbes2_parts(rng, password, plaintext)?;
    let eci = der_seq(&[
        &der_tlv(0x06, OID_PKCS7_DATA),
        &alg_id,
        &der_tlv(0x80, &ciphertext),
    ]);
    let enc_data = der_seq(&[&der_integer_u64(0), &eci]);
    Ok(der_seq(&[
        &der_tlv(0x06, OID_PKCS7_ENCRYPTED_DATA),
        &der_tlv(0xa0, &enc_data),
    ]))
}

fn encode_bag_attributes(ca_name: &str, local_key_id: &[u8], trusted_cert: bool) -> Vec<u8> {
    let name_attr = der_seq(&[
        &der_tlv(0x06, OID_FRIENDLY_NAME),
        &der_tlv(0x31, &der_bmp_string(ca_name)),
    ]);
    let id_attr = der_seq(&[
        &der_tlv(0x06, OID_LOCAL_KEY_ID),
        &der_tlv(0x31, &der_tlv(0x04, local_key_id)),
    ]);
    if trusted_cert {
        let trust_attr = der_seq(&[
            &der_tlv(0x06, OID_TRUSTED_KEY_USAGE),
            &der_tlv(0x31, &der_tlv(0x06, OID_ANY_EXTENDED_KEY_USAGE)),
        ]);
        der_cat(0x31, &[&name_attr, &id_attr, &trust_attr])
    } else {
        der_cat(0x31, &[&name_attr, &id_attr])
    }
}

fn encode_cert_bag(cert_der: &[u8], attrs_set: &[u8]) -> Vec<u8> {
    let cert_bag = der_seq(&[
        &der_tlv(0x06, OID_X509_CERT),
        &der_tlv(0xa0, &der_tlv(0x04, cert_der)),
    ]);
    der_seq(&[
        &der_tlv(0x06, OID_CERT_BAG),
        &der_tlv(0xa0, &cert_bag),
        attrs_set,
    ])
}

fn encode_shrouded_key_bag(enc_key: &[u8], attrs_set: &[u8]) -> Vec<u8> {
    der_seq(&[
        &der_tlv(0x06, OID_SHROUDED_KEY_BAG),
        &der_tlv(0xa0, enc_key),
        attrs_set,
    ])
}

fn wrap_base64_lines(b64: &str, width: usize, indent: &str) -> String {
    let mut out = String::with_capacity(b64.len() + (b64.len() / width + 1) * (indent.len() + 1));
    for offset in (0..b64.len()).step_by(width) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(indent);
        out.push_str(&b64[offset..(offset + width).min(b64.len())]);
    }
    out
}

fn deterministic_uuid(domain: &[u8], fingerprint: &[u8; 32]) -> String {
    let mut ctx = digest::Context::new(&SHA256);
    ctx.update(domain);
    ctx.update(fingerprint);
    let mut b = [0u8; 16];
    b.copy_from_slice(&ctx.finish().as_ref()[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (idx, byte) in b.iter().enumerate() {
        if matches!(idx, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(&mut out, "{byte:02X}");
    }
    out
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn atomic_write_ca_pair(dir: &Path, cert_pem: &str, key_pem: &str) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("创建证书目录 {}", dir.display()))?;
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_key = dir.join(format!("ca.key.tmp.{pid}.{seq}"));
    let tmp_crt = dir.join(format!("ca.crt.tmp.{pid}.{seq}"));
    let write_one = |path: &Path, bytes: &[u8], secret: bool| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = secret;
        let mut file = opts
            .open(path)
            .with_context(|| format!("创建临时文件 {}", path.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    };
    if let Err(err) = write_one(&tmp_key, key_pem.as_bytes(), true)
        .and_then(|()| write_one(&tmp_crt, cert_pem.as_bytes(), false))
    {
        let _ = fs::remove_file(&tmp_key);
        let _ = fs::remove_file(&tmp_crt);
        return Err(err);
    }
    for (tmp, target) in [
        (&tmp_key, dir.join("ca.key")),
        (&tmp_crt, dir.join("ca.crt")),
    ] {
        if let Err(err) =
            fs::rename(tmp, &target).with_context(|| format!("写入 {}", target.display()))
        {
            let _ = fs::remove_file(&tmp_key);
            let _ = fs::remove_file(&tmp_crt);
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "ca_mobile_tests.rs"]
mod tests;
