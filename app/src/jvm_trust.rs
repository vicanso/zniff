//! Builds and caches a JVM PKCS#12 truststore (`zniff-jvm-truststore.p12`)
//! containing the active `zniff CA` alongside system JDK `cacerts` when available,
//! falling back cleanly to pure-Rust cert-only PKCS#12 generation when no JDK is
//! installed or `keytool` fails.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};

use zniff_core::ca::{Ca, build_ca_truststore_p12, cert_sha256_fingerprint};

/// Filename of the cached JVM PKCS#12 truststore inside zniff's data directory.
pub const TRUSTSTORE_FILENAME: &str = "zniff-jvm-truststore.p12";
/// Standard Java truststore password used for both `cacerts` and `zniff-jvm-truststore.p12`.
pub const TRUSTSTORE_PASSWORD: &str = "changeit";

const STAMP_FILENAME: &str = "zniff-jvm-truststore.sha256";
const CA_ALIAS: &str = "zniff-ca";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JdkPaths {
    pub(crate) keytool: PathBuf,
    pub(crate) cacerts: PathBuf,
}

/// Returns `<data_dir>/zniff-jvm-truststore.p12` for `ca`.
pub fn truststore_path(ca: &Ca) -> PathBuf {
    ca.dir().join(TRUSTSTORE_FILENAME)
}

/// Ensures `<data_dir>/zniff-jvm-truststore.p12` exists and matches the active CA
/// fingerprint and discovered JDK `cacerts`, returning its path.
pub fn ensure_jvm_truststore(ca: &Ca) -> Result<PathBuf> {
    let jdk = discover_jdk();
    ensure_jvm_truststore_with(ca, jdk.as_ref())
}

pub(crate) fn ensure_jvm_truststore_with(ca: &Ca, jdk: Option<&JdkPaths>) -> Result<PathBuf> {
    let dir = ca.dir();
    fs::create_dir_all(dir)
        .with_context(|| format!("创建 JVM truststore 目录失败: {}", dir.display()))?;

    let out_path = truststore_path(ca);
    let stamp_path = dir.join(STAMP_FILENAME);
    let fingerprint = cert_sha256_fingerprint(ca.cert_der().as_ref());
    let desired_mode = jdk
        .map(|paths| format!("keytool:{}", cacerts_signature(&paths.cacerts)))
        .unwrap_or_else(|| "rust-fallback".to_string());
    let expected_stamp = format!("{fingerprint}|{desired_mode}");
    let fallback_stamp = if jdk.is_some() {
        format!("{fingerprint}|rust-fallback:{desired_mode}")
    } else {
        expected_stamp.clone()
    };

    if is_cache_fresh(&out_path, &stamp_path, &expected_stamp, &fallback_stamp) {
        return Ok(out_path);
    }

    if let Some(paths) = jdk
        && ca.cert_path().is_file()
        && paths.keytool.is_file()
        && paths.cacerts.is_file()
    {
        let tmp_path = unique_temp_path(dir, TRUSTSTORE_FILENAME);
        let _ = fs::remove_file(&tmp_path);
        match merge_with_keytool(paths, &ca.cert_path(), &tmp_path) {
            Ok(()) => {
                atomic_replace(&tmp_path, &out_path)?;
                atomic_write_text(&stamp_path, &expected_stamp)?;
                return Ok(out_path);
            }
            Err(_) => {
                let _ = fs::remove_file(&tmp_path);
            }
        }
    }

    let p12_bytes = build_ca_truststore_p12(ca, TRUSTSTORE_PASSWORD)
        .context("生成纯 Rust JVM PKCS12 truststore 失败")?;
    let tmp_path = unique_temp_path(dir, TRUSTSTORE_FILENAME);
    if let Err(err) = fs::write(&tmp_path, &p12_bytes)
        .with_context(|| format!("写入临时 truststore 失败: {}", tmp_path.display()))
        .and_then(|()| atomic_replace(&tmp_path, &out_path))
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    atomic_write_text(&stamp_path, &fallback_stamp)?;
    Ok(out_path)
}

fn is_cache_fresh(
    out_path: &Path,
    stamp_path: &Path,
    expected_stamp: &str,
    fallback_stamp: &str,
) -> bool {
    if !fs::metadata(out_path).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
        return false;
    }
    let Ok(recorded) = fs::read_to_string(stamp_path) else {
        return false;
    };
    let trimmed = recorded.trim();
    trimmed == expected_stamp || trimmed == fallback_stamp
}

fn cacerts_signature(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(meta) => {
            let secs = meta
                .modified()
                .ok()
                .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}|{}|{}", path.display(), meta.len(), secs)
        }
        Err(_) => format!("{}|missing", path.display()),
    }
}

fn unique_temp_path(dir: &Path, base_name: &str) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("{base_name}.tmp.{}.{seq}", std::process::id()))
}

fn atomic_replace(tmp_path: &Path, dest_path: &Path) -> Result<()> {
    fs::rename(tmp_path, dest_path).with_context(|| {
        format!(
            "原子替换 {} -> {} 失败",
            tmp_path.display(),
            dest_path.display()
        )
    })
}

fn atomic_write_text(dest_path: &Path, contents: &str) -> Result<()> {
    let dir = dest_path.parent().unwrap_or_else(|| Path::new("."));
    let base = dest_path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("stamp");
    let tmp = unique_temp_path(dir, base);
    if let Err(err) = fs::write(&tmp, contents.as_bytes())
        .with_context(|| format!("写入缓存标记失败: {}", tmp.display()))
        .and_then(|()| atomic_replace(&tmp, dest_path))
    {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn merge_with_keytool(jdk: &JdkPaths, cert_path: &Path, tmp_path: &Path) -> Result<()> {
    let import_store = crate::background_command(&jdk.keytool)
        .arg("-importkeystore")
        .arg("-noprompt")
        .arg("-srckeystore")
        .arg(&jdk.cacerts)
        .arg("-srcstorepass")
        .arg(TRUSTSTORE_PASSWORD)
        .arg("-destkeystore")
        .arg(tmp_path)
        .arg("-deststoretype")
        .arg("PKCS12")
        .arg("-deststorepass")
        .arg(TRUSTSTORE_PASSWORD)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("执行 {} -importkeystore 失败", jdk.keytool.display()))?;
    if !import_store.status.success() {
        anyhow::bail!(
            "keytool -importkeystore exited with {:?}",
            import_store.status.code()
        );
    }

    let import_cert = crate::background_command(&jdk.keytool)
        .arg("-importcert")
        .arg("-noprompt")
        .arg("-trustcacerts")
        .arg("-alias")
        .arg(CA_ALIAS)
        .arg("-file")
        .arg(cert_path)
        .arg("-keystore")
        .arg(tmp_path)
        .arg("-storetype")
        .arg("PKCS12")
        .arg("-storepass")
        .arg(TRUSTSTORE_PASSWORD)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("执行 {} -importcert 失败", jdk.keytool.display()))?;
    if !import_cert.status.success() {
        anyhow::bail!(
            "keytool -importcert exited with {:?}",
            import_cert.status.code()
        );
    }

    if !fs::metadata(tmp_path).is_ok_and(|meta| meta.is_file() && meta.len() > 0) {
        anyhow::bail!("keytool 未生成有效的 PKCS12 文件");
    }
    Ok(())
}

fn discover_jdk() -> Option<JdkPaths> {
    let java_home = std::env::var_os("JAVA_HOME").filter(|v| !v.is_empty());
    let candidates = default_jdk_home_candidates();
    let path_var = std::env::var_os("PATH");
    discover_jdk_in(
        java_home.as_deref().map(Path::new),
        &candidates,
        path_var.as_deref(),
    )
}

pub(crate) fn discover_jdk_from_home(home: &Path) -> Option<JdkPaths> {
    if home.as_os_str().is_empty() {
        return None;
    }
    let keytool_name = if cfg!(windows) {
        "keytool.exe"
    } else {
        "keytool"
    };
    let keytool = home.join("bin").join(keytool_name);
    if !keytool.is_file() {
        return None;
    }
    let cacerts_candidates = [
        home.join("lib").join("security").join("cacerts"),
        home.join("jre")
            .join("lib")
            .join("security")
            .join("cacerts"),
    ];
    let cacerts = cacerts_candidates.into_iter().find(|p| p.is_file())?;
    Some(JdkPaths { keytool, cacerts })
}

pub(crate) fn discover_jdk_in(
    java_home: Option<&Path>,
    candidate_homes: &[PathBuf],
    path_var: Option<&OsStr>,
) -> Option<JdkPaths> {
    if let Some(home) = java_home.and_then(discover_jdk_from_home) {
        return Some(home);
    }
    for home in candidate_homes {
        if let Some(found) = discover_jdk_from_home(home) {
            return Some(found);
        }
    }
    discover_jdk_from_path(path_var)
}

fn discover_jdk_from_path(path_var: Option<&OsStr>) -> Option<JdkPaths> {
    let path_var = path_var?;
    let keytool_name = if cfg!(windows) {
        "keytool.exe"
    } else {
        "keytool"
    };
    for dir in std::env::split_paths(path_var) {
        let candidate = dir.join(keytool_name);
        if !candidate.is_file() {
            continue;
        }
        // Never treat macOS `/usr/bin/keytool` or `/System/...` stub as a real JDK.
        if dir == Path::new("/usr/bin") || dir.starts_with("/System") {
            continue;
        }
        let resolved = fs::canonicalize(&candidate).unwrap_or(candidate);
        let Some(home) = resolved.parent().and_then(Path::parent) else {
            continue;
        };
        if home == Path::new("/usr") || home.starts_with("/System") {
            continue;
        }
        if let Some(found) = discover_jdk_from_home(home) {
            return Some(found);
        }
    }
    None
}

fn push_child_homes(out: &mut Vec<PathBuf>, root: &Path, suffix: Option<&Path>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        out.push(match suffix {
            Some(tail) => dir.join(tail),
            None => dir,
        });
    }
}

fn default_jdk_home_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    {
        push_child_homes(
            &mut out,
            Path::new("/Library/Java/JavaVirtualMachines"),
            Some(Path::new("Contents/Home")),
        );
        out.push(PathBuf::from(
            "/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
        ));
        out.push(PathBuf::from(
            "/usr/local/opt/openjdk/libexec/openjdk.jdk/Contents/Home",
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        push_child_homes(&mut out, Path::new("/usr/lib/jvm"), None);
        push_child_homes(&mut out, Path::new("/usr/lib64/jvm"), None);
        push_child_homes(&mut out, Path::new("/usr/java"), None);
        push_child_homes(&mut out, Path::new("/opt/java"), None);
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(pf) = std::env::var_os("ProgramFiles").filter(|v| !v.is_empty()) {
            let root = PathBuf::from(pf);
            for vendor in [
                "Java",
                "Eclipse Adoptium",
                "Microsoft",
                "Zulu",
                "Amazon Corretto",
                "BellSoft",
            ] {
                push_child_homes(&mut out, &root.join(vendor), None);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use zniff_core::ca::verify_truststore_p12;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "zniff-jvm-trust-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rust_fallback_builds_valid_p12_and_reuses_sha256_cache() {
        let dir = TempDirGuard::new("fallback");
        let ca = Ca::open(&dir.0).expect("init ca");

        let p12_path = ensure_jvm_truststore_with(&ca, None).expect("build fallback p12");
        assert_eq!(p12_path, dir.0.join(TRUSTSTORE_FILENAME));
        assert!(p12_path.is_file());

        let bytes = fs::read(&p12_path).expect("read p12");
        let certs = verify_truststore_p12(&bytes, TRUSTSTORE_PASSWORD).expect("verify p12");
        assert_eq!(certs, vec![ca.cert_der().as_ref().to_vec()]);

        let stamp_path = dir.0.join(STAMP_FILENAME);
        let stamp = fs::read_to_string(&stamp_path).expect("read stamp");
        let expected_fp = cert_sha256_fingerprint(ca.cert_der().as_ref());
        assert!(stamp.starts_with(&format!("{expected_fp}|rust-fallback")));

        // Replace p12 bytes with recognizable marker while keeping matching stamp:
        // cache hit must return without regenerating.
        let sentinel = b"cached-p12-sentinel";
        fs::write(&p12_path, sentinel).unwrap();
        let cached_path = ensure_jvm_truststore_with(&ca, None).expect("cache hit");
        assert_eq!(cached_path, p12_path);
        assert_eq!(fs::read(&p12_path).unwrap(), sentinel);

        // New CA certificate invalidates the fingerprint stamp and rebuilds valid PKCS12.
        fs::remove_file(dir.0.join("ca.crt")).unwrap();
        fs::remove_file(dir.0.join("ca.key")).unwrap();
        let rotated_ca = Ca::open(&dir.0).expect("rotate ca");
        let rebuilt_path =
            ensure_jvm_truststore_with(&rotated_ca, None).expect("rebuild on new ca");
        let rebuilt_bytes = fs::read(&rebuilt_path).unwrap();
        assert_ne!(rebuilt_bytes, sentinel);
        let rebuilt_certs =
            verify_truststore_p12(&rebuilt_bytes, TRUSTSTORE_PASSWORD).expect("verify rebuilt");
        assert_eq!(rebuilt_certs, vec![rotated_ca.cert_der().as_ref().to_vec()]);
    }

    #[test]
    fn discover_jdk_skips_macos_stub_and_supports_modern_and_jre_layouts() {
        let dir = TempDirGuard::new("discover");
        let stub_bin = dir.0.join("usr_stub").join("bin");
        fs::create_dir_all(&stub_bin).unwrap();
        let keytool_name = if cfg!(windows) {
            "keytool.exe"
        } else {
            "keytool"
        };
        fs::write(stub_bin.join(keytool_name), b"stub").unwrap();
        assert_eq!(discover_jdk_in(None, &[], Some(stub_bin.as_os_str())), None);

        let jdk21 = dir.0.join("jdk21");
        fs::create_dir_all(jdk21.join("bin")).unwrap();
        fs::create_dir_all(jdk21.join("lib/security")).unwrap();
        fs::write(jdk21.join("bin").join(keytool_name), b"keytool").unwrap();
        fs::write(jdk21.join("lib/security/cacerts"), b"cacerts").unwrap();
        let found21 = discover_jdk_in(Some(&jdk21), &[], None).expect("jdk21 layout");
        assert_eq!(found21.keytool, jdk21.join("bin").join(keytool_name));
        assert_eq!(found21.cacerts, jdk21.join("lib/security/cacerts"));

        let jdk8 = dir.0.join("jdk8");
        fs::create_dir_all(jdk8.join("bin")).unwrap();
        fs::create_dir_all(jdk8.join("jre/lib/security")).unwrap();
        fs::write(jdk8.join("bin").join(keytool_name), b"keytool").unwrap();
        fs::write(jdk8.join("jre/lib/security/cacerts"), b"cacerts8").unwrap();
        let found8 = discover_jdk_in(None, std::slice::from_ref(&jdk8), None).expect("jdk8 layout");
        assert_eq!(found8.keytool, jdk8.join("bin").join(keytool_name));
        assert_eq!(found8.cacerts, jdk8.join("jre/lib/security/cacerts"));
    }

    #[cfg(unix)]
    #[test]
    fn mock_keytool_merges_cacerts_caches_and_falls_back_on_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDirGuard::new("mock-keytool");
        let ca_dir = dir.0.join("data");
        let ca = Ca::open(&ca_dir).expect("init ca");

        let jdk_home = dir.0.join("mock_jdk");
        fs::create_dir_all(jdk_home.join("bin")).unwrap();
        fs::create_dir_all(jdk_home.join("lib/security")).unwrap();
        let cacerts = jdk_home.join("lib/security/cacerts");
        fs::write(&cacerts, b"mock-system-cacerts").unwrap();

        let log_path = dir.0.join("keytool.log");
        let keytool = jdk_home.join("bin/keytool");
        let script = format!(
            "#!/bin/sh\n\
             set -eu\n\
             printf '%s\\n' \"$*\" >> '{}'\n\
             dest=''\n\
             prev=''\n\
             for arg in \"$@\"; do\n\
               if [ \"$prev\" = '-destkeystore' ] || [ \"$prev\" = '-keystore' ]; then\n\
                 dest=\"$arg\"\n\
               fi\n\
               prev=\"$arg\"\n\
             done\n\
             case \"$1\" in\n\
               -importkeystore) printf 'SYSTEM|' > \"$dest\" ;;\n\
               -importcert) printf 'ZNIFF-CA' >> \"$dest\" ;;\n\
               *) exit 2 ;;\n\
             esac\n",
            log_path.display()
        );
        fs::write(&keytool, script).unwrap();
        fs::set_permissions(&keytool, fs::Permissions::from_mode(0o755)).unwrap();

        let jdk = JdkPaths {
            keytool: keytool.clone(),
            cacerts: cacerts.clone(),
        };
        let merged = ensure_jvm_truststore_with(&ca, Some(&jdk)).expect("keytool merge");
        assert_eq!(fs::read(&merged).unwrap(), b"SYSTEM|ZNIFF-CA");
        let invocations = fs::read_to_string(&log_path).unwrap();
        assert_eq!(invocations.lines().count(), 2);
        assert!(invocations.contains("-importkeystore"));
        assert!(invocations.contains("-importcert"));

        // Second call with unchanged CA & cacerts uses cache without spawning keytool.
        ensure_jvm_truststore_with(&ca, Some(&jdk)).expect("cached keytool merge");
        assert_eq!(fs::read_to_string(&log_path).unwrap().lines().count(), 2);

        // If keytool fails, seamlessly fall back to valid pure-Rust PKCS12.
        fs::write(&keytool, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&keytool, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(&merged).unwrap();
        let fallback = ensure_jvm_truststore_with(&ca, Some(&jdk)).expect("fallback after failure");
        let bytes = fs::read(&fallback).unwrap();
        let certs =
            verify_truststore_p12(&bytes, TRUSTSTORE_PASSWORD).expect("verify fallback p12");
        assert_eq!(certs, vec![ca.cert_der().as_ref().to_vec()]);
    }
}
