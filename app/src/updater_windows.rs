use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(target_os = "windows")]
use std::{env, process, sync::Mutex};

#[cfg(target_os = "windows")]
use super::Delivery;
use super::zip_extract::{ZipExtractError, extract_zip_archive, read_le_u16, read_le_u32};

pub(super) const STAGE_DIR_PREFIX: &str = ".zniff-update-";
pub(super) const OLD_ENTRY_PREFIX: &str = ".zniff-update-old-";
pub(super) const LEGACY_TEMP_UNPACK_PREFIX: &str = "zniff-update-";
pub(super) const NSH_RESTART_AFTER_ENV: &str = "NSH_RESTART_AFTER";

const MIN_PE_BYTES: u64 = 512;
const PE_HEADER_READ_CAP: usize = 16 * 1024;
const PE_MACHINE_AMD64: u16 = 0x8664;
const PE_MACHINE_ARM64: u16 = 0xAA64;
const IMAGE_FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
const IMAGE_FILE_DLL: u16 = 0x2000;
const PE32_PLUS_MAGIC: u16 = 0x020B;

#[cfg(target_os = "windows")]
static INSTALLED_AT: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(target_os = "windows")]
pub fn install(archive: &Path) -> Result<Delivery, String> {
    let target = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    install_windows_archive_over(archive, &target, env::consts::ARCH, process::id())?;
    let _ = fs::remove_file(archive);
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
    if let Err(err) = build_windows_relaunch_command(&exe, process::id()).spawn() {
        log::warn!("could not relaunch {}: {err}", exe.display());
    }
}

#[cfg(target_os = "windows")]
pub fn sweep_installer_mounts() {
    if let Ok(exe) = env::current_exe() {
        sweep_windows_leftovers_in(&exe, &env::temp_dir(), process::id());
        return;
    }
    sweep_temp_unpack_dirs(&env::temp_dir());
}

pub(super) fn system32_tar_path_from(system_root: Option<&OsStr>) -> PathBuf {
    let root = system_root
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| OsStr::new(r"C:\Windows"));
    PathBuf::from(root).join("System32").join("tar.exe")
}

pub(super) fn build_windows_relaunch_command(exe: &Path, current_pid: u32) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env(NSH_RESTART_AFTER_ENV, current_pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = exe.parent()
        && !dir.as_os_str().is_empty()
    {
        cmd.current_dir(dir);
    }
    cmd
}

pub(super) fn expected_pe_machine(arch: &str) -> Result<u16, String> {
    match arch {
        "x86_64" => Ok(PE_MACHINE_AMD64),
        "aarch64" => Ok(PE_MACHINE_ARM64),
        _ => Err(format!("unsupported Windows architecture: {arch}")),
    }
}

pub(super) fn validate_windows_pe_for_arch(exe_path: &Path, arch: &str) -> Result<(), String> {
    let meta = fs::metadata(exe_path)
        .map_err(|e| format!("cannot stat unpacked {}: {e}", exe_path.display()))?;
    if meta.len() < MIN_PE_BYTES {
        return Err(format!(
            "unpacked {} is too small ({} bytes) to be a valid executable",
            exe_path.display(),
            meta.len()
        ));
    }
    let read_len = meta.len().min(PE_HEADER_READ_CAP as u64) as usize;
    let mut buf = vec![0u8; read_len];
    let mut file = fs::File::open(exe_path)
        .map_err(|e| format!("cannot open unpacked {}: {e}", exe_path.display()))?;
    file.read_exact(&mut buf)
        .map_err(|e| format!("cannot read PE header from {}: {e}", exe_path.display()))?;

    if &buf[0..2] != b"MZ" {
        return Err(format!(
            "unpacked {} is missing the MZ DOS header",
            exe_path.display()
        ));
    }
    let e_lfanew = read_le_u32(&buf, 0x3C) as usize;
    if e_lfanew < 0x40 || e_lfanew.saturating_add(26) > buf.len() {
        return Err(format!(
            "unpacked {} has an invalid PE header offset",
            exe_path.display()
        ));
    }
    if &buf[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err(format!(
            "unpacked {} is missing the PE signature",
            exe_path.display()
        ));
    }
    let machine = read_le_u16(&buf, e_lfanew + 4);
    let expected_machine = expected_pe_machine(arch)?;
    if machine != expected_machine {
        return Err(format!(
            "unpacked {} targets machine 0x{machine:04x}, expected 0x{expected_machine:04x} ({arch})",
            exe_path.display()
        ));
    }
    let opt_size = read_le_u16(&buf, e_lfanew + 20) as usize;
    let chars = read_le_u16(&buf, e_lfanew + 22);
    if (chars & IMAGE_FILE_EXECUTABLE_IMAGE) == 0 || (chars & IMAGE_FILE_DLL) != 0 {
        return Err(format!(
            "unpacked {} is not a Windows application executable (characteristics 0x{chars:04x})",
            exe_path.display()
        ));
    }
    if opt_size < 2 || e_lfanew.saturating_add(24 + opt_size) > buf.len() {
        return Err(format!(
            "unpacked {} has a truncated PE optional header",
            exe_path.display()
        ));
    }
    let opt_magic = read_le_u16(&buf, e_lfanew + 24);
    if opt_magic != PE32_PLUS_MAGIC {
        return Err(format!(
            "unpacked {} has unexpected PE magic 0x{opt_magic:04x} (expected PE32+)",
            exe_path.display()
        ));
    }
    Ok(())
}

pub(super) fn install_windows_archive_over(
    archive: &Path,
    target: &Path,
    arch: &str,
    current_pid: u32,
) -> Result<(), String> {
    let _ = expected_pe_machine(arch)?;
    let install_dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("the running binary has no parent directory")?;
    let stage_dir = install_dir.join(format!("{STAGE_DIR_PREFIX}{current_pid}"));
    let _ = fs::remove_dir_all(&stage_dir);
    fs::create_dir_all(&stage_dir).map_err(|e| {
        format!(
            "could not create staging directory {}: {e}",
            stage_dir.display()
        )
    })?;

    let result = install_staged(archive, target, install_dir, &stage_dir, arch, current_pid);
    let _ = fs::remove_dir_all(&stage_dir);
    result
}

fn install_staged(
    archive: &Path,
    target: &Path,
    install_dir: &Path,
    stage_dir: &Path,
    arch: &str,
    current_pid: u32,
) -> Result<(), String> {
    unpack_windows_archive(archive, stage_dir)?;
    let legacy_member = super::asset_name_for("windows", arch).and_then(|n| n.strip_suffix(".zip"));
    let fresh_exe = super::install::find_unpacked_binary(stage_dir, "zniff.exe", legacy_member)
        .ok_or_else(|| "the archive has no zniff.exe in it".to_string())?;
    validate_windows_pe_for_arch(&fresh_exe, arch)?;

    let bundle_dir = fresh_exe.parent().unwrap_or(stage_dir).to_path_buf();
    swap_main_executable(target, &fresh_exe, install_dir, current_pid)?;
    sync_bundle_siblings(install_dir, &bundle_dir, current_pid);
    Ok(())
}

fn swap_main_executable(
    target: &Path,
    fresh_exe: &Path,
    install_dir: &Path,
    current_pid: u32,
) -> Result<(), String> {
    let primary_old = target.with_extension("exe.old");
    let old_path = match fs::remove_file(&primary_old) {
        Ok(()) => primary_old,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => primary_old,
        Err(_) => {
            let fallback = install_dir.join(format!("{OLD_ENTRY_PREFIX}{current_pid}-zniff.exe"));
            let _ = fs::remove_file(&fallback);
            fallback
        }
    };
    fs::rename(target, &old_path)
        .map_err(|e| format!("could not rename running exe aside: {e}"))?;
    if let Err(err) = fs::rename(fresh_exe, target) {
        if let Err(rb) = fs::rename(&old_path, target) {
            return Err(format!(
                "could not move new exe into place ({err}) and rollback failed ({rb})"
            ));
        }
        return Err(format!("could not move new exe into place: {err}"));
    }
    Ok(())
}

fn sync_bundle_siblings(install_dir: &Path, bundle_dir: &Path, current_pid: u32) {
    let mut dirs = vec![bundle_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                dirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(bundle_dir) else {
                continue;
            };
            if rel == Path::new("zniff.exe") {
                continue;
            }
            let dest = install_dir.join(rel);
            if let Err(err) = replace_sibling_file(&path, &dest, current_pid) {
                log::warn!("could not update {}: {err}", dest.display());
            }
        }
    }
}

fn replace_sibling_file(src: &Path, dest: &Path, current_pid: u32) -> Result<(), String> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("sibling destination has no parent directory")?;
    fs::create_dir_all(parent).map_err(|e| format!("create parent dir: {e}"))?;
    if fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    if !dest.exists() {
        return fs::rename(src, dest).map_err(|e| format!("rename sibling: {e}"));
    }
    let name = dest
        .file_name()
        .ok_or("sibling destination has no file name")?;
    let mut old_name = std::ffi::OsString::from(format!("{OLD_ENTRY_PREFIX}{current_pid}-"));
    old_name.push(name);
    let aside = parent.join(old_name);
    let _ = fs::remove_file(&aside);
    fs::rename(dest, &aside).map_err(|e| format!("move old sibling aside: {e}"))?;
    if let Err(err) = fs::rename(src, dest) {
        let _ = fs::rename(&aside, dest);
        return Err(format!("place new sibling: {err}"));
    }
    let _ = fs::remove_file(&aside);
    Ok(())
}

pub(super) fn sweep_windows_leftovers_in(exe: &Path, temp_dir: &Path, current_pid: u32) {
    let _ = fs::remove_file(exe.with_extension("exe.old"));
    if let Some(install_dir) = exe.parent()
        && !install_dir.as_os_str().is_empty()
    {
        sweep_install_dir_leftovers(install_dir, current_pid, 0);
    }
    sweep_temp_unpack_dirs(temp_dir);
}

fn sweep_install_dir_leftovers(dir: &Path, current_pid: u32, depth: usize) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let path = entry.path();
        if let Some(pid) = parse_stage_pid(name_str) {
            if pid != current_pid {
                let _ = if ft.is_dir() {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                };
            }
            continue;
        }
        if let Some(pid) = parse_old_entry_pid(name_str) {
            if pid != current_pid {
                let _ = if ft.is_dir() {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                };
            }
            continue;
        }
        if ft.is_dir() && depth < 2 {
            sweep_install_dir_leftovers(&path, current_pid, depth + 1);
        }
    }
}

fn parse_stage_pid(name: &str) -> Option<u32> {
    name.strip_prefix(STAGE_DIR_PREFIX)?.parse::<u32>().ok()
}

fn parse_old_entry_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(OLD_ENTRY_PREFIX)?;
    let (pid_str, _) = rest.split_once('-')?;
    pid_str.parse::<u32>().ok()
}

fn sweep_temp_unpack_dirs(temp_dir: &Path) {
    let Ok(entries) = fs::read_dir(temp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(LEGACY_TEMP_UNPACK_PREFIX));
        if stale {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn unpack_windows_archive(archive: &Path, stage_dir: &Path) -> Result<(), String> {
    match extract_zip_archive(archive, stage_dir) {
        Ok(()) => Ok(()),
        Err(ZipExtractError::Invalid(msg)) => Err(msg),
        Err(ZipExtractError::Unsupported(reason)) => {
            unpack_unsupported_zip(archive, stage_dir, &reason)
        }
    }
}

#[cfg(target_os = "windows")]
fn unpack_unsupported_zip(archive: &Path, stage_dir: &Path, reason: &str) -> Result<(), String> {
    log::info!("falling back to Windows zip extractor ({reason})");
    let _ = fs::remove_dir_all(stage_dir);
    fs::create_dir_all(stage_dir)
        .map_err(|e| format!("could not recreate {}: {e}", stage_dir.display()))?;
    let tar_exe = system32_tar_path_from(env::var_os("SystemRoot").as_deref());
    let tar_ok = crate::background_command(tar_exe)
        .arg("-xf")
        .arg(archive.as_os_str())
        .arg("-C")
        .arg(stage_dir.as_os_str())
        .output()
        .is_ok_and(|out| out.status.success());
    if tar_ok {
        return Ok(());
    }
    let escaped_archive = archive.display().to_string().replace('\'', "''");
    let escaped_stage = stage_dir.display().to_string().replace('\'', "''");
    let ps_cmd = format!(
        "Expand-Archive -LiteralPath '{escaped_archive}' -DestinationPath '{escaped_stage}' -Force"
    );
    let out = crate::background_command("powershell")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
        .map_err(|e| format!("Expand-Archive: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Expand-Archive: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn unpack_unsupported_zip(_archive: &Path, _stage_dir: &Path, reason: &str) -> Result<(), String> {
    Err(format!("unsupported zip feature: {reason}"))
}
