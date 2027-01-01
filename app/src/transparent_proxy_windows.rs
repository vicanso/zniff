//! Windows `WinDivert` per-process transparent proxy host controller.
//!
//! Launches and drives `zniff-win-helper.exe` when running elevated with
//! `WinDivert.dll` + `WinDivert64.sys` available, enumerates active user
//! processes via Win32 Toolhelp snapshots, and synchronizes live target/filter
//! updates over a JSON-RPC stdin/stdout control pipe.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::transparent_proxy::{RunningApp, TpState, TransparentProxyConfig};

#[allow(dead_code)]
pub const HELPER_NAME: &str = "zniff-win-helper.exe";
#[allow(dead_code)]
pub const WINDIVERT_DLL: &str = "WinDivert.dll";
#[allow(dead_code)]
pub const WINDIVERT_SYS_X64: &str = "WinDivert64.sys";
#[allow(dead_code)]
pub const WINDIVERT_SYS_X86: &str = "WinDivert32.sys";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HelperEvent {
    #[serde(rename_all = "camelCase")]
    Ready {
        bridge_port_v4: u16,
        bridge_port_v6: u16,
    },
    Updated,
    Error {
        message: String,
    },
    Pong,
}

/// Serializes an `Update` command line for `zniff-win-helper.exe`.
pub fn helper_command_json_update(cfg: &TransparentProxyConfig, zniff_pid: u32) -> String {
    serde_json::json!({
        "cmd": "update",
        "proxyPort": cfg.port,
        "proxyAuth": cfg.proxy_auth,
        "captureAll": cfg.capture_all,
        "targets": cfg.targets,
        "blockQuic": cfg.block_quic,
        "zniffPid": zniff_pid,
    })
    .to_string()
}

/// Parses one newline-delimited JSON event emitted by `zniff-win-helper.exe`.
pub fn parse_helper_event(line: &str) -> Option<HelperEvent> {
    serde_json::from_str::<HelperEvent>(line.trim()).ok()
}

/// Returns `true` when `dir` holds both `WinDivert.dll` and a matching `.sys` driver.
pub fn has_windivert_driver_files(dir: &Path) -> bool {
    dir.join(WINDIVERT_DLL).is_file()
        && (dir.join(WINDIVERT_SYS_X64).is_file() || dir.join(WINDIVERT_SYS_X86).is_file())
}

/// Evaluates Windows transparent-proxy prerequisites in pure Rust.
pub fn check_windows_prereqs_from(
    helper_present: bool,
    driver_present: bool,
    is_elevated: bool,
) -> Result<(), String> {
    if !helper_present {
        return Err("未找到 zniff-win-helper.exe".to_string());
    }
    if !driver_present {
        return Err(
            "缺少 WinDivert 驱动文件（请将 WinDivert.dll 与 WinDivert64.sys 放在 zniff-win-helper.exe 同目录）"
                .to_string(),
        );
    }
    if !is_elevated {
        return Err(
            "需要以管理员身份运行 zniff 才能启动 Windows 透明按进程抓包（WinDivert）".to_string(),
        );
    }
    Ok(())
}

/// Excludes zniff itself and Windows core kernel/infrastructure daemons.
pub fn is_excluded_windows_system_process(exec_name: &str) -> bool {
    let base = exec_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(exec_name)
        .trim()
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "" | "zniff"
            | "zniff.exe"
            | "zniff-win-helper"
            | "zniff-win-helper.exe"
            | "system"
            | "system idle process"
            | "idle"
            | "registry"
            | "memory compression"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "winlogon.exe"
            | "services.exe"
            | "lsass.exe"
            | "svchost.exe"
            | "fontdrvhost.exe"
            | "dwm.exe"
            | "conhost.exe"
            | "spoolsv.exe"
            | "audiodg.exe"
            | "taskhostw.exe"
            | "sihost.exe"
            | "ctfmon.exe"
            | "runtimebroker.exe"
    )
}

fn friendly_windows_app_name(exec_name: &str, window_title: &str) -> String {
    let clean_title = window_title.trim();
    if !clean_title.is_empty()
        && !clean_title.eq_ignore_ascii_case("N/A")
        && !clean_title.eq_ignore_ascii_case("无")
    {
        return clean_title.to_string();
    }
    exec_name
        .strip_suffix(".exe")
        .or_else(|| exec_name.strip_suffix(".EXE"))
        .filter(|s| !s.is_empty())
        .unwrap_or(exec_name)
        .to_string()
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_windows_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(cur.trim().to_string());
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    fields.push(cur.trim().to_string());
    fields
}

/// Parses `tasklist /FO CSV /NH` (including `/V`) or pipe/tab-delimited
/// `(exec_name, pid, [window_title])` process rows into deduplicated `RunningApp` entries.
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_windows_running_apps(raw: &str, self_pid: u32) -> Vec<RunningApp> {
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<String> = if trimmed.contains('|') {
            trimmed.split('|').map(|s| s.trim().to_string()).collect()
        } else if trimmed.contains('\t') {
            trimmed.split('\t').map(|s| s.trim().to_string()).collect()
        } else {
            parse_windows_csv_line(trimmed)
        };
        if cols.len() < 2 {
            continue;
        }
        let exec_name = cols[0].trim();
        let Ok(pid) = cols[1].trim().parse::<u32>() else {
            continue;
        };
        if pid == 0 || pid == self_pid || is_excluded_windows_system_process(exec_name) {
            continue;
        }
        let title = if cols.len() >= 9 {
            cols[8].as_str()
        } else if cols.len() >= 3 {
            cols[2].as_str()
        } else {
            ""
        };
        entries.push((exec_name.to_string(), title.to_string()));
    }
    dedup_and_sort_running_apps(entries)
}

#[allow(dead_code)]
pub(crate) fn dedup_and_sort_running_apps(entries: Vec<(String, String)>) -> Vec<RunningApp> {
    let mut seen_exec = HashSet::new();
    let mut apps = Vec::new();
    for (exec, title) in entries {
        if is_excluded_windows_system_process(&exec) {
            continue;
        }
        let key = exec.to_ascii_lowercase();
        if !seen_exec.insert(key) {
            continue;
        }
        let display = friendly_windows_app_name(&exec, &title);
        apps.push(RunningApp {
            name: display,
            bundle_id: String::new(),
            exec_name: exec,
        });
    }
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    apps
}

#[allow(dead_code)]
fn runtime_state_slot() -> &'static Mutex<RuntimeStatus> {
    static SLOT: OnceLock<Mutex<RuntimeStatus>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(RuntimeStatus::default()))
}

#[derive(Default, Clone)]
#[allow(dead_code)]
struct RuntimeStatus {
    state: TpState,
    active: bool,
    error: String,
}

#[cfg(all(
    target_os = "windows",
    feature = "desktop",
    not(target_arch = "wasm32")
))]
pub mod native {
    use std::env;
    use std::ffi::c_void;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, Stdio};
    use std::sync::mpsc;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::{
        HELPER_NAME, HelperEvent, check_windows_prereqs_from, dedup_and_sort_running_apps,
        has_windivert_driver_files, helper_command_json_update, is_excluded_windows_system_process,
        parse_helper_event, runtime_state_slot,
    };
    use crate::transparent_proxy::{
        RunningApp, StartOutcome, TpState, TransparentProxyConfig, TransparentProxyStatus,
    };

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;

    type Handle = *mut c_void;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            info_class: u32,
            info: *mut c_void,
            len: u32,
            ret_len: *mut u32,
        ) -> i32;
    }

    struct HelperSession {
        child: Child,
        stdin: ChildStdin,
    }

    fn helper_slot() -> &'static Mutex<Option<HelperSession>> {
        static SLOT: OnceLock<Mutex<Option<HelperSession>>> = OnceLock::new();
        SLOT.get_or_init(|| Mutex::new(None))
    }

    pub fn find_helper_binary() -> Option<PathBuf> {
        if let Some(overridden) = env::var_os("ZNIFF_WIN_HELPER").filter(|v| !v.is_empty()) {
            let p = PathBuf::from(overridden);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Ok(exe) = env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let beside = dir.join(HELPER_NAME);
            if beside.is_file() {
                return Some(beside);
            }
        }
        if let Some(paths) = env::var_os("PATH") {
            for dir in env::split_paths(&paths) {
                let candidate = dir.join(HELPER_NAME);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn resolve_windivert_dir(helper: &Path) -> Option<PathBuf> {
        if let Some(explicit) = env::var_os("ZNIFF_WINDIVERT_DIR").filter(|v| !v.is_empty()) {
            let dir = PathBuf::from(explicit);
            if has_windivert_driver_files(&dir) {
                return Some(dir);
            }
        }
        if let Some(dir) = helper.parent()
            && has_windivert_driver_files(dir)
        {
            return Some(dir.to_path_buf());
        }
        if let Ok(exe) = env::current_exe()
            && let Some(dir) = exe.parent()
            && has_windivert_driver_files(dir)
        {
            return Some(dir.to_path_buf());
        }
        None
    }

    pub fn is_process_elevated() -> bool {
        let mut token: Handle = core::ptr::null_mut();
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 || token.is_null() {
            return false;
        }
        let mut elevated: u32 = 0;
        let mut ret_len: u32 = 0;
        let got = unsafe {
            GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                (&raw mut elevated).cast(),
                4,
                &mut ret_len,
            )
        };
        unsafe { CloseHandle(token) };
        got != 0 && elevated != 0
    }

    fn reap_exited_helper() {
        let mut slot = helper_slot().lock().unwrap_or_else(|e| e.into_inner());
        let exited = match slot.as_mut() {
            Some(session) => matches!(session.child.try_wait(), Ok(Some(_))),
            None => false,
        };
        if exited {
            *slot = None;
            let mut rt = runtime_state_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if rt.active || matches!(rt.state, TpState::Running | TpState::Starting) {
                rt.active = false;
                rt.state = TpState::Idle;
            }
        }
    }

    pub fn refresh_status() -> TransparentProxyStatus {
        reap_exited_helper();
        let helper = find_helper_binary();
        let embedded = helper.is_some();
        let driver_ok = helper.as_deref().and_then(resolve_windivert_dir).is_some();
        let elevated = is_process_elevated();
        let prereq_ok = driver_ok && elevated;
        let rt = runtime_state_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        TransparentProxyStatus {
            embedded,
            in_applications: prereq_ok,
            state: rt.state,
            active: rt.active,
            error: rt.error,
            passwordless_ready: elevated,
            setcap_command: String::new(),
        }
    }

    fn set_runtime_error(msg: &str) {
        let mut rt = runtime_state_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        rt.state = TpState::Error;
        rt.active = false;
        rt.error = msg.to_string();
    }

    fn spawn_stdout_monitor(
        stdout: std::process::ChildStdout,
        ready_tx: mpsc::Sender<Result<(), String>>,
    ) {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            let mut tx = Some(ready_tx);
            for line in reader.lines() {
                let Ok(raw) = line else { break };
                let Some(evt) = parse_helper_event(&raw) else {
                    continue;
                };
                match evt {
                    HelperEvent::Ready { .. } => {
                        if let Some(sender) = tx.take() {
                            let _ = sender.send(Ok(()));
                        }
                    }
                    HelperEvent::Error { message } => {
                        if let Some(sender) = tx.take() {
                            let _ = sender.send(Err(message.clone()));
                        } else {
                            set_runtime_error(&message);
                        }
                    }
                    HelperEvent::Updated | HelperEvent::Pong => {}
                }
            }
            if let Some(sender) = tx.take() {
                let _ = sender.send(Err(
                    "WinDivert 助手提前退出（请确认以管理员运行且驱动未损坏）".to_string(),
                ));
            }
        });
    }

    fn spawn_helper_and_wait_ready(
        helper: &Path,
        wd_dir: Option<&Path>,
    ) -> Result<HelperSession, String> {
        let mut cmd = crate::background_command(helper);
        if let Some(dir) = wd_dir {
            cmd.env("ZNIFF_WINDIVERT_DIR", dir);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|err| {
            let msg = format!("启动 WinDivert 助手失败: {err}");
            set_runtime_error(&msg);
            msg
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法打开 WinDivert 助手控制管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法读取 WinDivert 助手输出".to_string())?;

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        spawn_stdout_monitor(stdout, ready_tx);

        match ready_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(HelperSession { child, stdin }),
            Ok(Err(err)) => {
                let _ = child.kill();
                let _ = child.wait();
                set_runtime_error(&err);
                Err(err)
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let msg = "等待 WinDivert 助手就绪超时".to_string();
                set_runtime_error(&msg);
                Err(msg)
            }
        }
    }

    pub fn start(cfg: &TransparentProxyConfig) -> Result<StartOutcome, String> {
        let helper = find_helper_binary();
        let wd_dir = helper.as_deref().and_then(resolve_windivert_dir);
        let elevated = is_process_elevated();
        check_windows_prereqs_from(helper.is_some(), wd_dir.is_some(), elevated)?;
        let helper = helper.unwrap();

        {
            let rt = runtime_state_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if rt.active || matches!(rt.state, TpState::Running | TpState::Starting) {
                drop(rt);
                update_config(cfg)?;
                return Ok(StartOutcome::Started);
            }
        }

        {
            let mut rt = runtime_state_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.state = TpState::Starting;
            rt.active = false;
            rt.error.clear();
        }

        let mut session = spawn_helper_and_wait_ready(&helper, wd_dir.as_deref())?;
        let init_cmd = helper_command_json_update(cfg, std::process::id());
        if let Err(err) = writeln!(session.stdin, "{init_cmd}").and_then(|()| session.stdin.flush())
        {
            let _ = session.child.kill();
            let _ = session.child.wait();
            let msg = format!("写入 WinDivert 配置失败: {err}");
            set_runtime_error(&msg);
            return Err(msg);
        }

        *helper_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
        {
            let mut rt = runtime_state_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.state = TpState::Running;
            rt.active = true;
            rt.error.clear();
        }
        Ok(StartOutcome::Started)
    }

    pub fn update_config(cfg: &TransparentProxyConfig) -> Result<(), String> {
        let line = helper_command_json_update(cfg, std::process::id());
        let mut slot = helper_slot().lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = slot.as_mut() else {
            return Ok(());
        };
        writeln!(session.stdin, "{line}")
            .and_then(|()| session.stdin.flush())
            .map_err(|err| format!("同步 WinDivert 配置失败: {err}"))
    }

    pub fn stop() -> Result<(), String> {
        {
            let mut rt = runtime_state_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            rt.state = TpState::Stopping;
        }
        let session = helper_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut session) = session {
            let _ = writeln!(session.stdin, r#"{{"cmd":"stop"}}"#);
            let _ = session.stdin.flush();
            drop(session.stdin);
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match session.child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    _ => {
                        let _ = session.child.kill();
                        let _ = session.child.wait();
                        break;
                    }
                }
            }
        }
        let mut rt = runtime_state_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        rt.state = TpState::Idle;
        rt.active = false;
        rt.error.clear();
        Ok(())
    }

    pub fn list_running_apps() -> Vec<RunningApp> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap as isize == -1 {
            return Vec::new();
        }
        let self_pid = std::process::id();
        let mut entry = ProcessEntry32W {
            dw_size: size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0u16; 260],
        };
        let mut raw_entries = Vec::new();
        let mut ok = unsafe { Process32FirstW(snap, &raw mut entry) };
        while ok != 0 {
            if entry.th32_process_id != 0 && entry.th32_process_id != self_pid {
                let nul = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let exec = String::from_utf16_lossy(&entry.sz_exe_file[..nul]);
                if !is_excluded_windows_system_process(&exec) {
                    raw_entries.push((exec, String::new()));
                }
            }
            ok = unsafe { Process32NextW(snap, &raw mut entry) };
        }
        unsafe { CloseHandle(snap) };
        dedup_and_sort_running_apps(raw_entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard(std::path::PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("zniff-win-tp-{label}-{}-{seq}", std::process::id()));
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
    fn windows_helper_protocol_and_prereq_checks_work() {
        let cfg = TransparentProxyConfig {
            port: 8877,
            proxy_auth: "alice:p@ss".into(),
            capture_all: false,
            targets: vec!["chrome.exe".into(), "curl.exe".into()],
            block_quic: true,
        };
        let cmd = helper_command_json_update(&cfg, 9001);
        let parsed: serde_json::Value = serde_json::from_str(&cmd).unwrap();
        assert_eq!(parsed["cmd"], "update");
        assert_eq!(parsed["proxyPort"], 8877);
        assert_eq!(parsed["zniffPid"], 9001);
        assert_eq!(parsed["targets"][0], "chrome.exe");

        assert_eq!(
            parse_helper_event(r#"{"event":"ready","bridgePortV4":49123,"bridgePortV6":49124}"#),
            Some(HelperEvent::Ready {
                bridge_port_v4: 49123,
                bridge_port_v6: 49124,
            })
        );

        let dir = TempDirGuard::new("driver");
        assert!(!has_windivert_driver_files(&dir.0));
        fs::write(dir.0.join(WINDIVERT_DLL), b"dll").unwrap();
        assert!(!has_windivert_driver_files(&dir.0));
        fs::write(dir.0.join(WINDIVERT_SYS_X64), b"sys").unwrap();
        assert!(has_windivert_driver_files(&dir.0));

        assert!(check_windows_prereqs_from(false, true, true).is_err());
        assert!(check_windows_prereqs_from(true, false, true).is_err());
        assert!(check_windows_prereqs_from(true, true, false).is_err());
        assert_eq!(check_windows_prereqs_from(true, true, true), Ok(()));
    }

    #[test]
    fn parse_windows_running_apps_filters_system_self_and_deduplicates() {
        let sample = "\
\"System\",\"4\",\"Services\",\"0\",\"120 K\",\"Unknown\",\"NT AUTHORITY\\\\SYSTEM\",\"0:00:01\",\"N/A\"
\"svchost.exe\",\"812\",\"Services\",\"0\",\"12,400 K\",\"Unknown\",\"NT AUTHORITY\\\\SYSTEM\",\"0:00:02\",\"N/A\"
\"zniff.exe\",\"4444\",\"Console\",\"1\",\"64,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:00:03\",\"zniff\"
\"zniff-win-helper.exe\",\"4445\",\"Console\",\"1\",\"8,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:00:01\",\"N/A\"
\"chrome.exe\",\"5100\",\"Console\",\"1\",\"180,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:01:20\",\"Google Chrome - vicanso.dev\"
\"chrome.exe\",\"5101\",\"Console\",\"1\",\"45,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:00:10\",\"N/A\"
\"curl.exe\",\"6200\",\"Console\",\"1\",\"6,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:00:00\",\"N/A\"
\"python.exe\",\"7100\",\"Console\",\"1\",\"18,000 K\",\"Running\",\"DESKTOP\\\\User\",\"0:00:00\",\"N/A\"
";
        let apps = parse_windows_running_apps(sample, 4444);
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].exec_name, "curl.exe");
        assert_eq!(apps[0].name, "curl");
        assert_eq!(apps[1].exec_name, "chrome.exe");
        assert_eq!(apps[1].name, "Google Chrome - vicanso.dev");
        assert_eq!(apps[2].exec_name, "python.exe");
        assert_eq!(apps[2].name, "python");
    }
}
