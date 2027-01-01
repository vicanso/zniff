//! OS trust-store integration, iOS Simulator `simctl`, and Linux distro CA instructions.

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
use std::fs;
use std::path::Path;
use std::sync::Mutex;

#[allow(unused_imports)]
use anyhow::{Context, Result};

use super::Ca;
#[allow(unused_imports)]
use super::ca_pem::{CA_NAME, LEGACY_CA_NAME, PlatformKind};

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
pub(super) fn macos_verify_cert_args(cert_path: &str) -> [&str; 4] {
    ["verify-cert", "-c", cert_path, "-L"]
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) fn macos_add_trusted_cert_args<'a>(
    keychain: &'a str,
    cert_path: &'a str,
) -> [&'a str; 6] {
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
pub(super) fn windows_certutil_verify_args(name: &str) -> [&str; 4] {
    ["-user", "-verifystore", "Root", name]
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
pub(super) fn windows_certutil_del_args(name: &str) -> [&str; 4] {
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
pub(super) fn linux_nss_db(home: &str) -> String {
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
pub(super) fn linux_certutil_list_args<'a>(db: &'a str, name: &'a str) -> [&'a str; 5] {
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
pub(super) fn linux_certutil_del_args<'a>(db: &'a str, name: &'a str) -> [&'a str; 5] {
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
    let os_release = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok();
    let family = detect_linux_distro_from(
        os_release.as_deref(),
        Path::new("/etc/arch-release").exists(),
        Path::new("/etc/redhat-release").exists(),
    );
    linux_system_ca_command_for(family, &cert_path.display().to_string())
}
