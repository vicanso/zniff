use super::*;

#[cfg(target_os = "macos")]
pub(super) const BUNDLE_ID: &str = "dev.zniff.app";

#[cfg(target_os = "macos")]
pub(super) const BUNDLE_NAME: &str = "zniff.app";

#[cfg(target_os = "macos")]
const INSTALLER_VOLUME_PREFIX: &str = "zniff Installer";

#[cfg(target_os = "macos")]
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

#[cfg(target_os = "macos")]
pub fn install(dmg: &Path) -> Result<Delivery, String> {
    match running_bundle() {
        Some(target) => match install_over(&target, dmg) {
            Ok(()) => return Ok(Delivery::Replaced),
            Err(err) => {
                log::warn!("in-place install fell back to Finder drag window: {err}");
            }
        },
        None => {
            log::info!("no running .app bundle (bare binary); opening DMG in Finder");
        }
    }
    let status = Command::new("/usr/bin/open")
        .arg(dmg.as_os_str())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("open refused to mount the DMG".into());
    }
    let _ = Command::new("/usr/bin/open")
        .args(["-a", "Finder"])
        .status();
    Ok(Delivery::OpenedForDrag)
}

#[cfg(target_os = "macos")]
pub fn running_bundle() -> Option<PathBuf> {
    bundle_root_of(&env::current_exe().ok()?)
}

#[cfg(target_os = "macos")]
pub(super) fn bundle_root_of(exe: &Path) -> Option<PathBuf> {
    let root = exe.parent()?.parent()?.parent()?;
    (root.extension().is_some_and(|ext| ext == "app")).then(|| root.to_path_buf())
}

#[cfg(target_os = "macos")]
pub(super) fn install_over(target: &Path, dmg: &Path) -> Result<(), String> {
    let volume = attach(dmg)?;
    let result = replace_bundle(target, &volume);
    detach(&volume);
    if result.is_ok() {
        let _ = fs::remove_file(dmg);
    }
    result
}

#[cfg(target_os = "macos")]
fn replace_bundle(target: &Path, volume: &Path) -> Result<(), String> {
    let fresh = volume.join(BUNDLE_NAME);
    if bundle_plist_value(&fresh, "CFBundleIdentifier").as_deref() != Some(BUNDLE_ID) {
        return Err("the mounted image does not carry our bundle".into());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let aside = env::temp_dir().join(format!("zniff-previous-{}-{stamp}.app", process::id()));
    fs::rename(target, &aside).map_err(|e| format!("could not move the old bundle aside: {e}"))?;
    let copied = Command::new("/usr/bin/ditto")
        .arg(fresh.as_os_str())
        .arg(target.as_os_str())
        .output();
    let failure = match &copied {
        Ok(out) if out.status.success() => {
            log::info!("update installed in place at {}", target.display());
            return Ok(());
        }
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => e.to_string(),
    };
    if let Err(e) = fs::rename(&aside, target) {
        log::error!(
            "could not restore the old bundle from {}: {e}",
            aside.display()
        );
    }
    Err(format!("ditto failed: {failure}"))
}

#[cfg(target_os = "macos")]
fn attach(dmg: &Path) -> Result<PathBuf, String> {
    let out = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-noverify", "-plist"])
        .arg(dmg.as_os_str())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "hdiutil attach: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    mount_point_from_plist(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| "no mount point in hdiutil's output".into())
}

#[cfg(target_os = "macos")]
pub(super) fn mount_point_from_plist(xml: &str) -> Option<PathBuf> {
    let after = xml.split("<key>mount-point</key>").nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    let end = start + after[start..].find("</string>")?;
    Some(PathBuf::from(&after[start..end]))
}

#[cfg(target_os = "macos")]
fn detach(volume: &Path) {
    for attempt in 0..2 {
        if attempt > 0 {
            thread::sleep(Duration::from_secs(1));
        }
        let detached = Command::new("hdiutil")
            .arg("detach")
            .arg(volume.as_os_str())
            .output()
            .is_ok_and(|out| out.status.success());
        if detached {
            return;
        }
    }
    log::warn!(
        "installer image {} left mounted; the launch sweep will retry",
        volume.display()
    );
}

#[cfg(target_os = "macos")]
pub fn relaunch() {
    let Some(bundle) = running_bundle() else {
        return;
    };
    let script = format!(
        "while /bin/kill -0 {pid} 2>/dev/null; do /bin/sleep 0.1; done; /usr/bin/open \"$0\"",
        pid = process::id()
    );
    match Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg(bundle.as_os_str())
        .spawn()
    {
        Ok(_) => log::info!("restart requested for {}", bundle.display()),
        Err(e) => log::warn!("could not spawn the relauncher: {e}"),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn sweep_previous_bundles_in(temp_dir: &Path, current_pid: u32) {
    let Ok(entries) = fs::read_dir(temp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(mid) = name_str
            .strip_prefix("zniff-previous-")
            .and_then(|s| s.strip_suffix(".app"))
        else {
            continue;
        };
        let (pid_str, _stamp) = match mid.split_once('-') {
            Some(pair) => pair,
            None => continue,
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == current_pid {
            continue;
        }
        let path = entry.path();
        if fs::remove_dir_all(&path).is_ok() {
            log::info!("stale previous app bundle {} removed", path.display());
        }
    }
}

#[cfg(target_os = "macos")]
pub fn sweep_installer_mounts() {
    sweep_previous_bundles_in(&env::temp_dir(), process::id());
    let running = env::current_exe().ok();
    let Ok(volumes) = fs::read_dir("/Volumes") else {
        return;
    };
    for entry in volumes.flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .is_some_and(|name| name.starts_with(INSTALLER_VOLUME_PREFIX))
        {
            continue;
        }
        let volume = entry.path();
        let app = volume.join(BUNDLE_NAME);
        if bundle_plist_value(&app, "CFBundleIdentifier").as_deref() != Some(BUNDLE_ID) {
            continue;
        }
        if running.as_ref().is_some_and(|exe| exe.starts_with(&volume)) {
            continue;
        }
        let mounted_ver =
            bundle_plist_value(&app, "CFBundleShortVersionString").unwrap_or_default();
        if is_newer(&mounted_ver, version()) {
            continue;
        }
        let detached = Command::new("hdiutil")
            .arg("detach")
            .arg(volume.as_os_str())
            .output()
            .is_ok_and(|out| out.status.success());
        if !detached {
            log::warn!(
                "installer image {} would not detach during sweep",
                volume.display()
            );
            continue;
        }
        let _ = Command::new(LSREGISTER)
            .arg("-u")
            .arg(app.as_os_str())
            .output();
        log::info!(
            "stale installer image {} ({mounted_ver}) detached",
            volume.display()
        );
    }
}

#[cfg(target_os = "macos")]
fn bundle_plist_value(app: &Path, key: &str) -> Option<String> {
    let out = Command::new("defaults")
        .arg("read")
        .arg(app.join("Contents/Info").as_os_str())
        .arg(key)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8(out.stdout).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

// ---- Shared archive layout helper ---------------------------------------

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn find_unpacked_binary(
    unpack: &Path,
    bin_name: &str,
    legacy_dir: Option<&str>,
) -> Option<PathBuf> {
    let mut candidates = vec![unpack.join("zniff").join(bin_name)];
    if let Some(dir) = legacy_dir {
        candidates.push(unpack.join(dir).join(bin_name));
    }
    candidates.push(unpack.join(bin_name));
    if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    let entries = fs::read_dir(unpack).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let candidate = path.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

// ---- Linux: tarball over the running binary ----------------------------

#[cfg(target_os = "linux")]
static INSTALLED_AT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(target_os = "linux")]
const UNPACK_PREFIX: &str = "zniff-update-";

#[cfg(target_os = "linux")]
pub fn install(tarball: &Path) -> Result<Delivery, String> {
    let target = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let target = without_deleted_suffix(&target);
    install_into(tarball, &target)?;
    *INSTALLED_AT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(target);
    Ok(Delivery::Replaced)
}

#[cfg(target_os = "linux")]
fn install_into(tarball: &Path, target: &Path) -> Result<(), String> {
    let unpack = env::temp_dir().join(format!("{UNPACK_PREFIX}{}", process::id()));
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack)
        .map_err(|e| format!("could not create {}: {e}", unpack.display()))?;
    let result = unpack_and_replace(tarball, &unpack, target);
    let _ = fs::remove_dir_all(&unpack);
    result
}

#[cfg(target_os = "linux")]
fn unpack_and_replace(tarball: &Path, unpack: &Path, target: &Path) -> Result<(), String> {
    let out = Command::new("tar")
        .arg("-xzf")
        .arg(tarball.as_os_str())
        .arg("-C")
        .arg(unpack.as_os_str())
        .output()
        .map_err(|e| format!("tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "tar -xzf: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let member = tarball_member_dir().ok_or("no release build for this architecture")?;
    let fresh = find_unpacked_binary(unpack, "zniff", Some(member))
        .ok_or_else(|| format!("the tarball has no zniff or {member}/zniff in it"))?;
    replace_binary(target, &fresh)?;
    if let Some(fresh_helper) = fresh
        .parent()
        .map(|dir| dir.join("zniff-ebpf-helper"))
        .filter(|p| p.is_file())
    {
        let helper_target = target.with_file_name("zniff-ebpf-helper");
        if let Err(err) = replace_binary(&helper_target, &fresh_helper) {
            log::warn!("could not update zniff-ebpf-helper in place: {err}");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn tarball_member_dir() -> Option<&'static str> {
    asset_name()?.strip_suffix(".tar.gz")
}

#[cfg(target_os = "linux")]
fn replace_binary(target: &Path, fresh: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the running binary has no file name")?;
    let staged = target.with_file_name(format!("{name}.new"));
    fs::copy(fresh, &staged).map_err(|e| {
        format!(
            "could not stage the new binary beside {}: {e} — installed by a package manager? update it there",
            target.display()
        )
    })?;
    if let Err(e) = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)) {
        let _ = fs::remove_file(&staged);
        return Err(format!("could not mark the new binary executable: {e}"));
    }
    if let Err(e) = fs::rename(&staged, target) {
        let _ = fs::remove_file(&staged);
        return Err(format!("could not replace {}: {e}", target.display()));
    }
    log::info!("update installed in place at {}", target.display());
    Ok(())
}

#[cfg(target_os = "linux")]
fn without_deleted_suffix(exe: &Path) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(clean) => PathBuf::from(clean),
        None => exe.to_path_buf(),
    }
}

#[cfg(target_os = "linux")]
pub fn relaunch() {
    let recorded = INSTALLED_AT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let Some(exe) =
        recorded.or_else(|| env::current_exe().ok().map(|e| without_deleted_suffix(&e)))
    else {
        return;
    };
    let script = format!(
        "while kill -0 {pid} 2>/dev/null; do sleep 0.1; done; exec \"$0\"",
        pid = process::id()
    );
    match Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg(exe.as_os_str())
        .spawn()
    {
        Ok(_) => log::info!("restart requested for {}", exe.display()),
        Err(e) => log::warn!("could not spawn the relauncher: {e}"),
    }
}

#[cfg(target_os = "linux")]
pub fn sweep_installer_mounts() {
    let Ok(entries) = fs::read_dir(env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(UNPACK_PREFIX));
        if stale && fs::remove_dir_all(entry.path()).is_ok() {
            log::info!(
                "stale update unpack directory {} removed",
                entry.path().display()
            );
        }
    }
}

// ---- Windows: archive over the running .exe ----------------------------

#[cfg(target_os = "windows")]
static INSTALLED_AT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(target_os = "windows")]
const UNPACK_PREFIX: &str = "zniff-update-";

#[cfg(target_os = "windows")]
pub fn install(archive: &Path) -> Result<Delivery, String> {
    let target = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let unpack = env::temp_dir().join(format!("{UNPACK_PREFIX}{}", process::id()));
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack)
        .map_err(|e| format!("could not create {}: {e}", unpack.display()))?;
    let tar_ok = crate::background_command("tar")
        .arg("-xf")
        .arg(archive.as_os_str())
        .arg("-C")
        .arg(unpack.as_os_str())
        .output()
        .is_ok_and(|out| out.status.success());
    if !tar_ok {
        let escaped_archive = archive.display().to_string().replace('\'', "''");
        let escaped_unpack = unpack.display().to_string().replace('\'', "''");
        let ps_cmd = format!(
            "Expand-Archive -LiteralPath '{escaped_archive}' -DestinationPath '{escaped_unpack}' -Force"
        );
        let out = crate::background_command("powershell")
            .args(["-NoProfile", "-Command", &ps_cmd])
            .output()
            .map_err(|e| format!("Expand-Archive: {e}"))?;
        if !out.status.success() {
            let _ = fs::remove_dir_all(&unpack);
            return Err(format!(
                "Expand-Archive: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    let legacy_member = asset_name().and_then(|n| n.strip_suffix(".zip"));
    let Some(fresh) = find_unpacked_binary(&unpack, "zniff.exe", legacy_member) else {
        let _ = fs::remove_dir_all(&unpack);
        return Err("the archive has no zniff.exe in it".into());
    };
    let old = target.with_extension("exe.old");
    let _ = fs::remove_file(&old);
    fs::rename(&target, &old).map_err(|e| format!("could not rename running exe aside: {e}"))?;
    if let Err(e) = fs::copy(&fresh, &target) {
        let _ = fs::rename(&old, &target);
        let _ = fs::remove_dir_all(&unpack);
        return Err(format!("could not copy new exe into place: {e}"));
    }
    let _ = fs::remove_dir_all(&unpack);
    *INSTALLED_AT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(target);
    Ok(Delivery::Replaced)
}

#[cfg(target_os = "windows")]
pub fn relaunch() {
    let recorded = INSTALLED_AT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let Some(exe) = recorded.or_else(|| env::current_exe().ok()) else {
        return;
    };
    let cmd = format!(
        "ping 127.0.0.1 -n 2 > nul & start \"\" \"{}\"",
        exe.display()
    );
    let _ = crate::background_command("cmd").args(["/C", &cmd]).spawn();
}

#[cfg(target_os = "windows")]
pub fn sweep_installer_mounts() {
    if let Ok(exe) = env::current_exe() {
        let old = exe.with_extension("exe.old");
        let _ = fs::remove_file(old);
    }
    let Ok(entries) = fs::read_dir(env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(UNPACK_PREFIX));
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn install(_asset: &Path) -> Result<Delivery, String> {
    Err("in-place install is not implemented on this platform".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn relaunch() {}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn sweep_installer_mounts() {}
