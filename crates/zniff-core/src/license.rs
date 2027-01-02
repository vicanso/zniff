//! Cross-platform 14-day Pro trial & offline Ed25519 license verification engine.
//!
//! Security & `wasm32` invariants:
//! - Only the placeholder Ed25519 verifying public key (`DEFAULT_PUBLIC_KEY`) lives here;
//!   NO live private key is ever committed to source control.
//! - Wall time always routes through `zniff_core::clock::now()` (`wasm32`-safe).
//! - `ring::signature::ED25519` is strictly gated under `#[cfg(not(target_arch = "wasm32"))]`;
//!   the browser Web Console receives server-evaluated `LicenseSummary` over `/api/state`.

use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::clock;

/// Length of the built-in full-featured Pro trial (`14` days).
pub const TRIAL_DURATION_SECS: u64 = 14 * 86_400;

/// Returns `true` only when `ZNIFF_COMMERCIAL` was explicitly enabled at build time.
pub fn is_commercial_build() -> bool {
    option_env!("ZNIFF_COMMERCIAL")
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
}

/// Prefix of offline-signed `zniff` Ed25519 license keys (`ZNIFF1.<payload_b64url>.<sig_b64url>`).
pub const LICENSE_PREFIX: &str = "ZNIFF1.";

/// Placeholder Ed25519 verifying public key (no private key exists in this repository).
pub const DEFAULT_PUBLIC_KEY: [u8; 32] = [
    0x4a, 0x91, 0xc3, 0x7e, 0x18, 0x52, 0xb6, 0x0d, 0x64, 0xe8, 0x2f, 0x95, 0x3b, 0x71, 0xd4, 0x86,
    0x1c, 0xa2, 0x59, 0x0f, 0x8e, 0x43, 0xc7, 0x21, 0x9a, 0x55, 0xf0, 0x6b, 0x32, 0x84, 0x1d, 0xe9,
];

#[cfg(any(test, feature = "test-isolation"))]
std::thread_local! {
    static TEST_PUBLIC_KEY_OVERRIDE: std::cell::RefCell<Option<[u8; 32]>> =
        const { std::cell::RefCell::new(None) };
}

/// RAII guard restoring the thread-local test verifying public key on drop.
#[cfg(any(test, feature = "test-isolation"))]
pub struct TestPublicKeyGuard {
    prev: Option<[u8; 32]>,
}

#[cfg(any(test, feature = "test-isolation"))]
impl Drop for TestPublicKeyGuard {
    fn drop(&mut self) {
        TEST_PUBLIC_KEY_OVERRIDE.with(|cell| *cell.borrow_mut() = self.prev);
    }
}

/// Overrides the Ed25519 verifying public key on the current test thread cleanly.
#[cfg(any(test, feature = "test-isolation"))]
pub fn override_test_public_key(pubkey: [u8; 32]) -> TestPublicKeyGuard {
    let prev = TEST_PUBLIC_KEY_OVERRIDE.with(|cell| cell.borrow_mut().replace(pubkey));
    TestPublicKeyGuard { prev }
}

/// Returns the active Ed25519 verifying public key (`DEFAULT_PUBLIC_KEY` in production builds).
pub fn default_public_key() -> [u8; 32] {
    #[cfg(any(test, feature = "test-isolation"))]
    if let Some(override_key) = TEST_PUBLIC_KEY_OVERRIDE.with(|cell| *cell.borrow()) {
        return override_key;
    }
    DEFAULT_PUBLIC_KEY
}

/// Returns current wall-clock Unix epoch seconds via `zniff_core::clock::now()`.
pub fn clock_unix_secs() -> u64 {
    clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LicensePlan {
    ProLifetime,
    ProSubscription,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseClaims {
    pub license_id: String,
    pub email: String,
    pub plan: LicensePlan,
    pub issued_at: u64,
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub updates_until: Option<u64>,
    #[serde(default = "default_seats")]
    pub seats: u32,
}

const fn default_seats() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LicenseTier {
    #[default]
    Free,
    ProTrial,
    ProLicensed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProFeature {
    RulesAndMock,
    Breakpoints,
    Scripts,
    TransparentProxy,
    McpServer,
    AdvancedExport,
    DesktopBridge,
}

impl ProFeature {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::RulesAndMock => "规则引擎与 Mock",
            Self::Breakpoints => "请求/响应断点",
            Self::Scripts => "TSX 脚本引擎",
            Self::TransparentProxy => "按进程透明抓包",
            Self::McpServer => "MCP 调试服务",
            Self::AdvancedExport => "PCAP / OpenAPI 导出",
            Self::DesktopBridge => "桌面协同桥接",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::RulesAndMock => "Rules & Mock engine",
            Self::Breakpoints => "HTTP breakpoints",
            Self::Scripts => "TSX Scripts",
            Self::TransparentProxy => "Per-app Transparent Proxy",
            Self::McpServer => "MCP Server",
            Self::AdvancedExport => "PCAP / OpenAPI export",
            Self::DesktopBridge => "Desktop Bridge",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseSummary {
    pub tier: LicenseTier,
    pub trial_days_left: u32,
    pub trial_expires_at: u64,
    #[serde(default)]
    pub claims: Option<LicenseClaims>,
    #[serde(default)]
    pub maintenance_expired_for_version: Option<String>,
    #[serde(default)]
    pub updates_until: Option<u64>,
    #[serde(default)]
    pub invalid_error: Option<String>,
}

impl Default for LicenseSummary {
    fn default() -> Self {
        Self {
            tier: LicenseTier::ProTrial,
            trial_days_left: 14,
            trial_expires_at: 0,
            claims: None,
            maintenance_expired_for_version: None,
            updates_until: None,
            invalid_error: None,
        }
    }
}

impl LicenseSummary {
    /// Unrestricted Pro-equivalent summary used when commercial licensing is disabled.
    pub fn unrestricted() -> Self {
        Self {
            tier: LicenseTier::ProLicensed,
            trial_days_left: 0,
            trial_expires_at: 0,
            claims: None,
            maintenance_expired_for_version: None,
            updates_until: None,
            invalid_error: None,
        }
    }

    /// Core HTTP(S)/WS capture, filters, details, CA, replay, and HAR are always Free.
    /// Pro features remain unlocked throughout the 14-day trial and with an active license.
    pub fn allows(&self, _feature: ProFeature) -> bool {
        matches!(self.tier, LicenseTier::ProLicensed | LicenseTier::ProTrial)
    }

    /// True only when licensed with a finite `updates_until` older than `release_published_at`.
    pub fn is_maintenance_expired(&self, release_published_at: u64) -> bool {
        self.tier == LicenseTier::ProLicensed
            && self
                .updates_until
                .is_some_and(|until| release_published_at > until)
    }

    /// Attaches a maintenance-expiry warning if a newer release was published after `updates_until`.
    pub fn with_release_check(mut self, version: &str, published_at: Option<&str>) -> Self {
        self.maintenance_expired_for_version = published_at
            .and_then(parse_iso8601_utc_secs)
            .filter(|ts| self.is_maintenance_expired(*ts))
            .map(|_| version.to_string());
        self
    }
}

/// Returns an unrestricted [`LicenseSummary`] for default non-commercial builds.
pub fn unrestricted_summary() -> LicenseSummary {
    LicenseSummary::unrestricted()
}

/// Evaluates trial + Ed25519 license state using [`default_public_key`].
pub fn evaluate_license(trial_started_at: u64, license_key: &str, now: u64) -> LicenseSummary {
    evaluate_license_with_pubkey(trial_started_at, license_key, now, &default_public_key())
}

/// Evaluates trial + Ed25519 license state against an explicit 32-byte verifying key.
pub fn evaluate_license_with_pubkey(
    trial_started_at: u64,
    license_key: &str,
    now: u64,
    pubkey: &[u8; 32],
) -> LicenseSummary {
    let mut summary = evaluate_trial(trial_started_at, now);
    let trimmed = license_key.trim();
    if trimmed.is_empty() {
        return summary;
    }

    match verify_and_decode_claims(trimmed, pubkey) {
        Ok(claims) => {
            if claims.expires_at.is_some_and(|exp| now >= exp) {
                summary.invalid_error = Some("License expired".to_string());
                return summary;
            }
            summary.tier = LicenseTier::ProLicensed;
            summary.updates_until = claims.updates_until;
            summary.claims = Some(claims);
            summary.invalid_error = None;
        }
        Err(err) => {
            summary.invalid_error = Some(err);
        }
    }
    summary
}

fn evaluate_trial(trial_started_at: u64, now: u64) -> LicenseSummary {
    if trial_started_at == 0 {
        return LicenseSummary {
            tier: LicenseTier::ProTrial,
            trial_days_left: 14,
            trial_expires_at: now.saturating_add(TRIAL_DURATION_SECS),
            ..LicenseSummary::default()
        };
    }
    let trial_expires_at = trial_started_at.saturating_add(TRIAL_DURATION_SECS);
    if now < trial_expires_at {
        let remaining = trial_expires_at - now;
        let days = remaining.div_ceil(86_400).min(14) as u32;
        LicenseSummary {
            tier: LicenseTier::ProTrial,
            trial_days_left: days,
            trial_expires_at,
            ..LicenseSummary::default()
        }
    } else {
        LicenseSummary {
            tier: LicenseTier::Free,
            trial_days_left: 0,
            trial_expires_at,
            ..LicenseSummary::default()
        }
    }
}

fn verify_and_decode_claims(token: &str, pubkey: &[u8; 32]) -> Result<LicenseClaims, String> {
    let body = token
        .strip_prefix(LICENSE_PREFIX)
        .ok_or_else(|| "License key must start with ZNIFF1.".to_string())?;
    let (payload_b64, sig_b64) = body
        .split_once('.')
        .ok_or_else(|| "Malformed ZNIFF1 license token".to_string())?;
    if payload_b64.is_empty() || sig_b64.is_empty() || sig_b64.contains('.') {
        return Err("Malformed ZNIFF1 license token".to_string());
    }
    let payload_bytes = base64url_decode(payload_b64)?;
    let sig_bytes = base64url_decode(sig_b64)?;
    if sig_bytes.len() != 64 {
        return Err("Invalid Ed25519 signature length".to_string());
    }
    let signed_msg = format!("{LICENSE_PREFIX}{payload_b64}");
    if !verify_ed25519(pubkey, signed_msg.as_bytes(), &sig_bytes) {
        return Err("Invalid license signature".to_string());
    }
    let claims: LicenseClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|err| format!("Invalid license payload: {err}"))?;
    if claims.license_id.trim().is_empty() || claims.email.trim().is_empty() || claims.seats == 0 {
        return Err("Incomplete license claims".to_string());
    }
    Ok(claims)
}

#[cfg(not(target_arch = "wasm32"))]
fn verify_ed25519(pubkey: &[u8; 32], message: &[u8], sig: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, pubkey)
        .verify(message, sig)
        .is_ok()
}

#[cfg(target_arch = "wasm32")]
fn verify_ed25519(_pubkey: &[u8; 32], _message: &[u8], _sig: &[u8]) -> bool {
    false
}

/// Signs an ephemeral test `ZNIFF1.` token (`test-isolation` / tests only; never compiled in release).
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-isolation")))]
pub fn sign_test_token(
    claims: &LicenseClaims,
    keypair: &ring::signature::Ed25519KeyPair,
) -> String {
    let json = serde_json::to_vec(claims).expect("serialize test license claims");
    let payload_b64 = base64url_encode(&json);
    let msg = format!("{LICENSE_PREFIX}{payload_b64}");
    let sig = keypair.sign(msg.as_bytes());
    let sig_b64 = base64url_encode(sig.as_ref());
    format!("{msg}.{sig_b64}")
}

fn base64url_val(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' | b'+' => Some(62),
        b'_' | b'/' => Some(63),
        _ => None,
    }
}

/// Decodes unpadded or `=`-padded base64url text cleanly without extra crate deps.
pub fn base64url_decode(raw: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim().trim_end_matches('=');
    if trimmed.is_empty() || trimmed.len() % 4 == 1 {
        return Err("Invalid base64url token segment".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut vals = [0u8; 4];
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = base64url_val(b).ok_or_else(|| "Invalid base64url character".to_string())?;
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if chunk.len() >= 3 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if chunk.len() == 4 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Ok(out)
}

#[cfg(any(test, feature = "test-isolation"))]
fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | (chunk.get(2).copied().unwrap_or(0) as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

/// Parses ISO-8601 UTC timestamps (`YYYY-MM-DDTHH:MM:SSZ` or `.sssZ`) into Unix epoch seconds.
pub fn parse_iso8601_utc_secs(raw: &str) -> Option<u64> {
    let s = raw.trim().strip_suffix('Z')?;
    let (date_part, time_raw) = s.split_once('T')?;
    let time_part = time_raw.split('.').next()?;
    let mut d_it = date_part.split('-');
    let year: i64 = d_it.next()?.parse().ok()?;
    let month: u32 = d_it.next()?.parse().ok()?;
    let day: u32 = d_it.next()?.parse().ok()?;
    if d_it.next().is_some() || year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let mut t_it = time_part.split(':');
    let hour: u64 = t_it.next()?.parse().ok()?;
    let min: u64 = t_it.next()?.parse().ok()?;
    let sec: u64 = t_it.next()?.parse().ok()?;
    if t_it.next().is_some() || hour >= 24 || min >= 60 || sec >= 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    u64::try_from(days)
        .ok()
        .map(|d| d * 86_400 + hour * 3_600 + min * 60 + sec)
}

/// Formats a Unix epoch timestamp into `YYYY-MM-DD` (UTC).
pub fn format_unix_date_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn days_in_month(year: i64, month: u32) -> u32 {
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use ring::{rand::SystemRandom, signature::Ed25519KeyPair, signature::KeyPair};

    fn sample_claims(expires_at: Option<u64>, updates_until: Option<u64>) -> LicenseClaims {
        LicenseClaims {
            license_id: "lic_vicanso_01".into(),
            email: "dev@vicanso.dev".into(),
            plan: if expires_at.is_some() {
                LicensePlan::ProSubscription
            } else {
                LicensePlan::ProLifetime
            },
            issued_at: 1_700_000_000,
            expires_at,
            updates_until,
            seats: 2,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn gen_keypair() -> (Ed25519KeyPair, [u8; 32]) {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("pkcs8");
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("kp");
        let pub_bytes: [u8; 32] = kp.public_key().as_ref().try_into().expect("32-byte pubkey");
        (kp, pub_bytes)
    }

    #[test]
    fn trial_window_14d_active_expired_and_allows_matrix() {
        let start = 1_700_000_000;
        let active =
            evaluate_license_with_pubkey(start, "", start + 5 * 86_400, &DEFAULT_PUBLIC_KEY);
        assert_eq!(active.tier, LicenseTier::ProTrial);
        assert_eq!(active.trial_days_left, 9);
        assert!(active.allows(ProFeature::RulesAndMock));
        assert!(active.allows(ProFeature::DesktopBridge));

        let expired =
            evaluate_license_with_pubkey(start, "", start + 15 * 86_400, &DEFAULT_PUBLIC_KEY);
        assert_eq!(expired.tier, LicenseTier::Free);
        assert_eq!(expired.trial_days_left, 0);
        assert!(!expired.allows(ProFeature::RulesAndMock));
        assert!(!expired.allows(ProFeature::Scripts));
        assert!(!expired.allows(ProFeature::AdvancedExport));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn ed25519_sign_verify_tamper_wrong_pubkey_and_expiry() {
        let (kp1, pub1) = gen_keypair();
        let (_kp2, pub2) = gen_keypair();
        let now = 1_700_500_000;
        let claims = sample_claims(None, Some(1_710_000_000));
        let token = sign_test_token(&claims, &kp1);

        let ok = evaluate_license_with_pubkey(1, &token, now, &pub1);
        assert_eq!(ok.tier, LicenseTier::ProLicensed);
        assert_eq!(ok.claims.as_ref(), Some(&claims));
        assert!(ok.allows(ProFeature::TransparentProxy));
        assert!(ok.invalid_error.is_none());

        // Wrong pubkey rejected -> expired trial remains Free.
        let wrong_pk = evaluate_license_with_pubkey(1, &token, now, &pub2);
        assert_eq!(wrong_pk.tier, LicenseTier::Free);
        assert!(wrong_pk.invalid_error.is_some());

        // Tampered payload rejected.
        let mut tampered = token.clone();
        let flip_idx = LICENSE_PREFIX.len() + 2;
        tampered.replace_range(
            flip_idx..=flip_idx,
            if &token[flip_idx..=flip_idx] == "A" {
                "B"
            } else {
                "A"
            },
        );
        let bad_sig = evaluate_license_with_pubkey(1, &tampered, now, &pub1);
        assert_eq!(bad_sig.tier, LicenseTier::Free);
        assert!(bad_sig.invalid_error.is_some());

        // Expired `expires_at` -> Free when trial expired.
        let exp_claims = sample_claims(Some(now - 10), None);
        let exp_token = sign_test_token(&exp_claims, &kp1);
        let expired = evaluate_license_with_pubkey(1, &exp_token, now, &pub1);
        assert_eq!(expired.tier, LicenseTier::Free);
        assert!(expired.invalid_error.is_some());

        // Maintenance expiry detection with ISO-8601 published_at.
        let older_maint = ok.with_release_check("v1.2.0", Some("2024-06-01T00:00:00Z"));
        assert_eq!(
            older_maint.maintenance_expired_for_version.as_deref(),
            Some("v1.2.0")
        );
    }

    #[test]
    fn default_build_is_non_commercial_and_unrestricted_allows_all_pro_features() {
        let expected_commercial = option_env!("ZNIFF_COMMERCIAL")
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"));
        assert_eq!(is_commercial_build(), expected_commercial);
        if option_env!("ZNIFF_COMMERCIAL").is_none() {
            assert!(!is_commercial_build());
        }
        let summary = unrestricted_summary();
        assert_eq!(summary, LicenseSummary::unrestricted());
        assert_eq!(summary.tier, LicenseTier::ProLicensed);
        assert_eq!(summary.trial_days_left, 0);
        assert_eq!(summary.trial_expires_at, 0);
        assert!(summary.claims.is_none());
        assert!(summary.maintenance_expired_for_version.is_none());
        assert!(summary.updates_until.is_none());
        assert!(summary.invalid_error.is_none());
        for feature in [
            ProFeature::RulesAndMock,
            ProFeature::Breakpoints,
            ProFeature::Scripts,
            ProFeature::TransparentProxy,
            ProFeature::McpServer,
            ProFeature::AdvancedExport,
            ProFeature::DesktopBridge,
        ] {
            assert!(summary.allows(feature), "expected {feature:?} unlocked");
        }
    }

    #[test]
    fn iso8601_utc_parse_and_format_roundtrip() {
        let ts = parse_iso8601_utc_secs("2026-03-15T12:30:45Z").expect("iso8601");
        assert_eq!(format_unix_date_utc(ts), "2026-03-15");
        assert!(parse_iso8601_utc_secs("2026-02-29T00:00:00Z").is_none());
        assert!(parse_iso8601_utc_secs("not-a-date").is_none());
    }
}
