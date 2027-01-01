//! Cross-platform direct application proxy launcher (`Launch App with Proxy`),
//! resolving executables, macOS `.app` bundles, Chromium SPKI flags, JVM PKCS#12
//! truststores, and full proxy/CA environment variables without kernel drivers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};

use super::{
    BROWSER_PROFILES, LAUNCH_SEQ, build_chromium_base_args, find_in_path_var,
    sweep_exited_browser_profiles, terminal_env_vars_for_launch,
};
use crate::ca::Ca;
use crate::i18n::{Lang, t};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedLaunchTarget {
    pub(crate) display_name: String,
    pub(crate) exec_path: PathBuf,
    pub(crate) is_chromium: bool,
    pub(crate) fallback_open_bundle: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppLaunchSpec {
    pub(crate) display_name: String,
    pub(crate) exec_path: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<(&'static str, String)>,
    pub(crate) is_chromium: bool,
    pub(crate) fallback_open_bundle: Option<PathBuf>,
}

pub(crate) fn is_chromium_executable(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let stem = stem.strip_suffix(".exe").unwrap_or(&stem);
    matches!(
        stem,
        "chrome"
            | "google chrome"
            | "google chrome canary"
            | "chromium"
            | "chromium-browser"
            | "msedge"
            | "microsoft edge"
            | "brave"
            | "brave browser"
            | "vivaldi"
            | "arc"
            | "opera"
    )
}

fn clean_user_app_path(raw: &Path) -> PathBuf {
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    let unquoted = if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    if let Some(rest) = unquoted
        .strip_prefix("~/")
        .or_else(|| unquoted.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(unquoted)
}

fn parse_plist_bundle_executable(plist_xml: &str) -> Option<String> {
    let key_idx = plist_xml.find("<key>CFBundleExecutable</key>")?;
    let after_key = &plist_xml[key_idx + "<key>CFBundleExecutable</key>".len()..];
    let start = after_key.find("<string>")? + "<string>".len();
    let rest = &after_key[start..];
    let end = rest.find("</string>")?;
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

fn resolve_macos_bundle_executable(bundle: &Path) -> Option<PathBuf> {
    let macos_dir = bundle.join("Contents").join("MacOS");
    let info_plist = bundle.join("Contents").join("Info.plist");
    if let Ok(xml) = fs::read_to_string(&info_plist)
        && let Some(exec_name) = parse_plist_bundle_executable(&xml)
    {
        let candidate = macos_dir.join(&exec_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(stem) = bundle.file_stem() {
        let candidate = macos_dir.join(stem);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let Ok(entries) = fs::read_dir(&macos_dir) else {
        return None;
    };
    entries
        .filter_map(|e| e.ok().map(|item| item.path()))
        .find(|p| p.is_file())
}

pub(crate) fn resolve_app_launch_target_in(
    target: &Path,
    lang: Lang,
) -> Result<ResolvedLaunchTarget> {
    let cleaned = clean_user_app_path(target);
    if cleaned.as_os_str().is_empty() {
        anyhow::bail!(
            "{}",
            t(
                lang,
                "请先选择或输入目标应用路径",
                "Select or enter an application path first",
            )
        );
    }
    let is_app_bundle = cleaned.is_dir()
        && cleaned
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    if is_app_bundle {
        let display_name = cleaned
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();
        if let Some(exec_path) = resolve_macos_bundle_executable(&cleaned) {
            return Ok(ResolvedLaunchTarget {
                is_chromium: is_chromium_executable(&exec_path),
                display_name,
                exec_path,
                fallback_open_bundle: None,
            });
        }
        if cfg!(target_os = "macos") {
            return Ok(ResolvedLaunchTarget {
                display_name,
                exec_path: cleaned.clone(),
                is_chromium: false,
                fallback_open_bundle: Some(cleaned),
            });
        }
        anyhow::bail!(
            "{}: {}",
            t(
                lang,
                "未在 .app 包中找到可执行文件",
                "No executable found inside .app bundle",
            ),
            cleaned.display()
        );
    }

    if cleaned.is_file() {
        let display_name = cleaned
            .file_stem()
            .or_else(|| cleaned.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();
        return Ok(ResolvedLaunchTarget {
            is_chromium: is_chromium_executable(&cleaned),
            display_name,
            exec_path: cleaned,
            fallback_open_bundle: None,
        });
    }

    let raw_str = cleaned.to_string_lossy();
    if !raw_str.contains(['/', '\\'])
        && let Some(path_var) = std::env::var_os("PATH")
        && let Some(found) = find_in_path_var(&path_var, &[raw_str.as_ref()])
    {
        let display_name = found
            .file_stem()
            .or_else(|| found.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_string();
        return Ok(ResolvedLaunchTarget {
            is_chromium: is_chromium_executable(&found),
            display_name,
            exec_path: found,
            fallback_open_bundle: None,
        });
    }

    anyhow::bail!(
        "{}: {}",
        t(lang, "目标应用不存在", "Application not found"),
        cleaned.display()
    )
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn resolve_app_launch_target(target: &Path) -> Result<ResolvedLaunchTarget> {
    resolve_app_launch_target_in(target, Lang::Zh)
}

pub(crate) fn build_app_launch_spec(
    ca: &Ca,
    port: u16,
    proxy_auth: &str,
    target: &Path,
    truststore_path: Option<&Path>,
    profile_dir: Option<&Path>,
) -> Result<AppLaunchSpec> {
    let resolved = resolve_app_launch_target(target)?;
    let cert_path = ca.cert_path();
    let env = terminal_env_vars_for_launch(port, &cert_path, truststore_path, proxy_auth);
    let args = if resolved.is_chromium {
        if let Some(dir) = profile_dir {
            build_chromium_base_args(port, &ca.spki_hashes_base64(), dir)
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    Ok(AppLaunchSpec {
        display_name: resolved.display_name,
        exec_path: resolved.exec_path,
        args,
        env,
        is_chromium: resolved.is_chromium,
        fallback_open_bundle: resolved.fallback_open_bundle,
    })
}

/// Launches a user-chosen executable or `.app` bundle pre-configured with zniff's
/// proxy URL, CA certificates, JVM PKCS#12 truststore, and Chromium SPKI flags
/// (when the target is Chromium-based).
pub fn launch_app_with_proxy(
    ca: &Ca,
    port: u16,
    proxy_auth: &str,
    app_path: &Path,
) -> Result<String> {
    sweep_exited_browser_profiles();
    let truststore_path = crate::jvm_trust::ensure_jvm_truststore(ca).ok();
    let preview = resolve_app_launch_target(app_path)?;
    let profile_dir = if preview.is_chromium {
        let seq = LAUNCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("zniff-app-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir)
            .with_context(|| format!("创建临时应用配置目录 {}", dir.display()))?;
        Some(dir)
    } else {
        None
    };

    let spec = build_app_launch_spec(
        ca,
        port,
        proxy_auth,
        app_path,
        truststore_path.as_deref(),
        profile_dir.as_deref(),
    )?;

    if let Some(bundle) = &spec.fallback_open_bundle {
        let mut cmd = Command::new("open");
        cmd.args(["-n", "-a"]).arg(bundle);
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("启动应用 {}", bundle.display()))?;
        return Ok(spec.display_name);
    }

    let mut cmd = Command::new(&spec.exec_path);
    cmd.args(&spec.args);
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = cmd
        .spawn()
        .with_context(|| format!("启动应用 {}", spec.exec_path.display()))?;
    if let Some(dir) = profile_dir {
        BROWSER_PROFILES
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .push((child, dir));
    }
    Ok(spec.display_name)
}
