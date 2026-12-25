//! Cross-platform local loopback client port -> process name attribution.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SNAPSHOT_TTL: Duration = Duration::from_millis(1500);
const MAX_CONCURRENT_PORT_PROBES: usize = 6;
static PROBE_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

struct ProbeSlotGuard;

impl ProbeSlotGuard {
    fn try_acquire() -> Option<Self> {
        loop {
            let cur = PROBE_IN_FLIGHT.load(Ordering::Acquire);
            if cur >= MAX_CONCURRENT_PORT_PROBES {
                return None;
            }
            if PROBE_IN_FLIGHT
                .compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(Self);
            }
        }
    }
}

impl Drop for ProbeSlotGuard {
    fn drop(&mut self) {
        PROBE_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

struct LocalPorts {
    at: Instant,
    map: HashMap<u16, String>,
}

fn snapshot_state() -> &'static Mutex<LocalPorts> {
    static SNAP: OnceLock<Mutex<LocalPorts>> = OnceLock::new();
    SNAP.get_or_init(|| {
        let old = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now);
        Mutex::new(LocalPorts {
            at: old,
            map: HashMap::new(),
        })
    })
}

fn lookup_snapshot_in(
    state: &Mutex<LocalPorts>,
    peer_port: u16,
    now: Instant,
) -> (Option<String>, bool) {
    let mut guard = state.lock().unwrap_or_else(|err| err.into_inner());
    if now.duration_since(guard.at) < SNAPSHOT_TTL {
        return (guard.map.get(&peer_port).cloned(), false);
    }
    guard.map.clear();
    guard.at = now;
    (None, true)
}

fn store_snapshot_port(state: &Mutex<LocalPorts>, peer_port: u16, name: &str) {
    let mut guard = state.lock().unwrap_or_else(|err| err.into_inner());
    if guard.map.len() > 1024 {
        guard.map.clear();
    }
    guard.map.insert(peer_port, name.to_string());
}

fn port_snapshot(peer_port: u16) -> Option<String> {
    let snap = snapshot_state();
    let (cached, need_refresh) = lookup_snapshot_in(snap, peer_port, Instant::now());
    if let Some(hit) = cached {
        return Some(hit);
    }

    let _slot = ProbeSlotGuard::try_acquire()?;
    if let Some(name) = probe_port_fast(peer_port, need_refresh, snap) {
        return Some(name);
    }
    probe_single_port(peer_port).inspect(|name| {
        store_snapshot_port(snap, peer_port, name);
    })
}

#[cfg(any(test, target_os = "macos", target_os = "windows"))]
pub(crate) fn local_endpoint_port(name: &str) -> Option<u16> {
    let local = name.split("->").next()?.trim();
    let port = local.rsplit(':').next()?.trim();
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    port.parse().ok()
}

#[cfg(test)]
fn probe_port_fast(
    _peer_port: u16,
    _need_refresh: bool,
    _snap: &Mutex<LocalPorts>,
) -> Option<String> {
    None
}

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn macos_app_name_from_path(path: &str) -> String {
    let candidate = if let Some((bundle_prefix, _)) = path.split_once(".app/") {
        std::path::Path::new(bundle_prefix)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(path)
    } else {
        std::path::Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
    };
    clean_process_name(candidate)
}

#[cfg(target_os = "macos")]
mod macos_libproc {
    use std::mem::{size_of, zeroed};

    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKINFO_TCP: libc::c_int = 2;
    const TSI_S_LISTEN: libc::c_int = 1;
    const EXPECTED_SOCKET_FDINFO_SIZE: usize = 792;

    #[repr(C)]
    struct InSockInfoHead {
        insi_fport: libc::c_int,
        insi_lport: libc::c_int,
        _rest: [u8; 72],
    }

    #[repr(C)]
    struct TcpSockInfo {
        tcpsi_ini: InSockInfoHead,
        tcpsi_state: libc::c_int,
        _rest: [u8; 36],
    }

    #[repr(C, align(8))]
    struct SocketFdInfo {
        _head: [u8; 256],
        soi_kind: libc::c_int,
        _rfu_1: u32,
        pri_tcp: TcpSockInfo,
        _tail: [u8; EXPECTED_SOCKET_FDINFO_SIZE - 264 - 120],
    }

    const _: () = {
        assert!(size_of::<SocketFdInfo>() == EXPECTED_SOCKET_FDINFO_SIZE);
        assert!(std::mem::align_of::<SocketFdInfo>() == 8);
        assert!(std::mem::offset_of!(SocketFdInfo, soi_kind) == 256);
        assert!(std::mem::offset_of!(SocketFdInfo, pri_tcp) == 264);
        assert!(std::mem::offset_of!(TcpSockInfo, tcpsi_ini) == 0);
        assert!(std::mem::offset_of!(TcpSockInfo, tcpsi_state) == 80);
        assert!(std::mem::offset_of!(InSockInfoHead, insi_lport) == 4);
    };

    fn list_all_pids() -> Vec<libc::pid_t> {
        let est = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if est <= 0 {
            return Vec::new();
        }
        let mut cap = (est as usize).saturating_add(64);
        for _ in 0..3 {
            let mut pids = vec![0 as libc::pid_t; cap];
            let buf_bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
            let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), buf_bytes) };
            if count <= 0 {
                return Vec::new();
            }
            let count = count as usize;
            if count < pids.len() {
                pids.truncate(count);
                return pids;
            }
            cap *= 2;
        }
        Vec::new()
    }

    fn pid_process_name(pid: libc::pid_t) -> Option<String> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if len > 0 {
            let valid = (len as usize).min(buf.len());
            let raw = String::from_utf8_lossy(&buf[..valid]);
            let name = super::macos_app_name_from_path(&raw);
            if !name.is_empty() {
                return Some(name);
            }
        }
        let mut name_buf = [0u8; 256];
        let nlen =
            unsafe { libc::proc_name(pid, name_buf.as_mut_ptr().cast(), name_buf.len() as u32) };
        if nlen > 0 {
            let valid = (nlen as usize).min(name_buf.len());
            let raw = String::from_utf8_lossy(&name_buf[..valid]);
            let cleaned = super::clean_process_name(&raw);
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
        None
    }

    pub(super) fn probe_port(peer_port: u16) -> Option<String> {
        let target_lport_be = peer_port.to_be();
        let pids = list_all_pids();
        let mut fds: Vec<libc::proc_fdinfo> = vec![unsafe { zeroed() }; 256];
        for pid in pids {
            if pid <= 0 {
                continue;
            }
            let mut got = unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDLISTFDS,
                    0,
                    fds.as_mut_ptr().cast(),
                    (fds.len() * size_of::<libc::proc_fdinfo>()) as libc::c_int,
                )
            };
            if got <= 0 {
                continue;
            }
            let mut count = ((got as usize) / size_of::<libc::proc_fdinfo>()).min(fds.len());
            if count >= fds.len() {
                let needed = unsafe {
                    libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0)
                };
                if needed > got {
                    let next_cap =
                        (needed as usize / size_of::<libc::proc_fdinfo>()).saturating_add(32);
                    fds.resize_with(next_cap, || unsafe { zeroed() });
                    got = unsafe {
                        libc::proc_pidinfo(
                            pid,
                            libc::PROC_PIDLISTFDS,
                            0,
                            fds.as_mut_ptr().cast(),
                            (fds.len() * size_of::<libc::proc_fdinfo>()) as libc::c_int,
                        )
                    };
                    if got <= 0 {
                        continue;
                    }
                    count = ((got as usize) / size_of::<libc::proc_fdinfo>()).min(fds.len());
                }
            }
            for fd in &fds[..count] {
                if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                    continue;
                }
                let mut sinfo: SocketFdInfo = unsafe { zeroed() };
                let r = unsafe {
                    libc::proc_pidfdinfo(
                        pid,
                        fd.proc_fd,
                        PROC_PIDFDSOCKETINFO,
                        (&raw mut sinfo).cast(),
                        size_of::<SocketFdInfo>() as libc::c_int,
                    )
                };
                if r == size_of::<SocketFdInfo>() as libc::c_int
                    && sinfo.soi_kind == SOCKINFO_TCP
                    && sinfo.pri_tcp.tcpsi_state != TSI_S_LISTEN
                    && (sinfo.pri_tcp.tcpsi_ini.insi_lport as u16) == target_lport_be
                {
                    return pid_process_name(pid);
                }
            }
        }
        None
    }
}

#[cfg(all(not(test), target_os = "macos"))]
fn parse_lsof_fpcn(stdout: &str) -> HashMap<u16, String> {
    let mut map = HashMap::new();
    let mut current = String::new();
    for line in stdout.lines() {
        if let Some(cmd) = line.strip_prefix('c') {
            current = clean_process_name(cmd.trim());
        } else if let Some(net) = line.strip_prefix('n')
            && !current.is_empty()
            && let Some(port) = local_endpoint_port(net)
        {
            map.entry(port).or_insert_with(|| current.clone());
        }
    }
    map
}

#[cfg(all(not(test), target_os = "macos"))]
fn probe_port_fast(
    peer_port: u16,
    _need_refresh: bool,
    snap: &Mutex<LocalPorts>,
) -> Option<String> {
    macos_libproc::probe_port(peer_port).inspect(|name| {
        store_snapshot_port(snap, peer_port, name);
    })
}

#[cfg(all(not(test), target_os = "macos"))]
fn probe_single_port(peer_port: u16) -> Option<String> {
    let filter = format!("-iTCP:{peer_port}");
    let out = std::process::Command::new("lsof")
        .args(["+c", "0", "-nP", &filter, "-Fpcn"])
        .output()
        .ok()?;
    if out.stdout.is_empty() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_lsof_fpcn(&stdout).remove(&peer_port)
}

#[cfg(any(test, not(target_os = "macos")))]
fn probe_single_port(_peer_port: u16) -> Option<String> {
    None
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn find_linux_socket_inodes(
    peer_port: u16,
    tcp_text: &str,
    tcp6_text: &str,
) -> Vec<u64> {
    let mut inodes = Vec::new();
    for content in [tcp_text, tcp6_text] {
        for line in content.lines().skip(1) {
            let mut cols = line.split_whitespace();
            let _sl = cols.next();
            let Some(local_addr) = cols.next() else {
                continue;
            };
            let Some((_, port_hex)) = local_addr.rsplit_once(':') else {
                continue;
            };
            if u16::from_str_radix(port_hex, 16) != Ok(peer_port) {
                continue;
            }
            let Some(_rem) = cols.next() else {
                continue;
            };
            let Some(state) = cols.next() else {
                continue;
            };
            if state == "0A" {
                continue;
            }
            let Some(inode_str) = cols.nth(5) else {
                continue;
            };
            if let Ok(inode) = inode_str.parse::<u64>()
                && inode > 0
                && !inodes.contains(&inode)
            {
                inodes.push(inode);
            }
        }
    }
    inodes
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn extract_linux_cmdline_name(cmdline_bytes: &[u8]) -> Option<String> {
    let first = cmdline_bytes.split(|&b| b == 0).next()?;
    if first.is_empty() {
        return None;
    }
    let raw = String::from_utf8_lossy(first);
    let base = std::path::Path::new(raw.as_ref())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw.as_ref());
    let cleaned = clean_process_name(base);
    (!cleaned.is_empty()).then_some(cleaned)
}

#[cfg(all(not(test), target_os = "linux"))]
fn read_linux_proc_name(pid_dir: &std::path::Path) -> Option<String> {
    let comm = std::fs::read_to_string(pid_dir.join("comm")).unwrap_or_default();
    let comm_clean = clean_process_name(comm.trim());
    if !comm_clean.is_empty() && comm.trim().len() < 15 {
        return Some(comm_clean);
    }
    if let Ok(cmdline) = std::fs::read(pid_dir.join("cmdline"))
        && let Some(name) = extract_linux_cmdline_name(&cmdline)
    {
        return Some(name);
    }
    (!comm_clean.is_empty()).then_some(comm_clean)
}

#[cfg(all(not(test), target_os = "linux"))]
fn probe_port_fast(
    peer_port: u16,
    _need_refresh: bool,
    snap: &Mutex<LocalPorts>,
) -> Option<String> {
    let tcp = std::fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    let tcp6 = std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default();
    let inodes = find_linux_socket_inodes(peer_port, &tcp, &tcp6);
    if inodes.is_empty() {
        return None;
    }
    let entries = std::fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let pid_path = entry.path();
        let Ok(fds) = std::fs::read_dir(pid_path.join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let link = link.to_string_lossy();
            let Some(inode_str) = link
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
            else {
                continue;
            };
            let Ok(inode) = inode_str.parse::<u64>() else {
                continue;
            };
            if inodes.contains(&inode)
                && let Some(name) = read_linux_proc_name(&pid_path)
            {
                store_snapshot_port(snap, peer_port, &name);
                return Some(name);
            }
        }
    }
    None
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn parse_windows_netstat_tcp(stdout: &str) -> HashMap<u16, u32> {
    let mut port_pid: HashMap<u16, u32> = HashMap::new();
    for line in stdout.lines() {
        let mut cols = line.split_whitespace();
        let Some(proto) = cols.next() else {
            continue;
        };
        if !proto.eq_ignore_ascii_case("TCP") {
            continue;
        }
        let Some(local) = cols.next() else {
            continue;
        };
        let Some(_remote) = cols.next() else {
            continue;
        };
        let Some(state) = cols.next() else {
            continue;
        };
        let Some(pid) = cols.next().and_then(|text| text.parse::<u32>().ok()) else {
            continue;
        };
        if !state.eq_ignore_ascii_case("ESTABLISHED") || pid == 0 {
            continue;
        }
        if let Some(port) = local_endpoint_port(local) {
            port_pid.entry(port).or_insert(pid);
        }
    }
    port_pid
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn parse_windows_tasklist_csv(stdout: &str) -> HashMap<u32, String> {
    let mut pid_name: HashMap<u32, String> = HashMap::new();
    for line in stdout.lines() {
        let mut cols = line.split(',');
        let Some(name) = cols.next() else {
            continue;
        };
        let name = name.trim().trim_matches('"');
        let Some(pid) = cols
            .next()
            .map(|text| text.trim().trim_matches('"'))
            .and_then(|text| text.parse::<u32>().ok())
        else {
            continue;
        };
        if !name.is_empty() && pid > 0 {
            pid_name
                .entry(pid)
                .or_insert_with(|| clean_process_name(name));
        }
    }
    pid_name
}

#[cfg(all(not(test), target_os = "windows"))]
mod windows_iphelper {
    use std::collections::HashMap;
    use std::mem::{offset_of, size_of};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID,
        MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const PID_NAME_TTL: Duration = Duration::from_secs(15);

    struct PidNameCache {
        at: Instant,
        map: HashMap<u32, String>,
    }

    fn pid_name_cache() -> &'static Mutex<PidNameCache> {
        static CACHE: OnceLock<Mutex<PidNameCache>> = OnceLock::new();
        CACHE.get_or_init(|| {
            let old = Instant::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap_or_else(Instant::now);
            Mutex::new(PidNameCache {
                at: old,
                map: HashMap::new(),
            })
        })
    }

    fn fetch_tcp_table(af: u32) -> Option<(Vec<u32>, usize)> {
        let mut size = 0u32;
        let rc = unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &raw mut size,
                0,
                af,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }
        let words_for = |bytes: usize| bytes.div_ceil(size_of::<u32>());
        let mut buf = vec![0u32; words_for(size as usize)];
        for _ in 0..2 {
            let mut cur_size = (buf.len() * size_of::<u32>()) as u32;
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &raw mut cur_size,
                    0,
                    af,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            };
            if rc == NO_ERROR {
                let byte_len = (cur_size as usize).min(buf.len() * size_of::<u32>());
                return Some((buf, byte_len));
            }
            if rc == ERROR_INSUFFICIENT_BUFFER {
                let needed_words = words_for(cur_size as usize);
                if needed_words > buf.len() {
                    buf.resize(needed_words, 0);
                    continue;
                }
            }
            return None;
        }
        None
    }

    fn scan_tcp_table<Row: Copy>(
        af: u32,
        header_bytes: usize,
        out: &mut HashMap<u16, u32>,
        mut extract: impl FnMut(&Row) -> (u32, u32, u32),
    ) {
        let Some((buf, byte_len)) = fetch_tcp_table(af) else {
            return;
        };
        if byte_len < header_bytes || buf.is_empty() {
            return;
        }
        // `buf` is `Vec<u32>` so `buf[0]` (`dwNumEntries`) is 4-byte aligned, while iterating
        // rows directly from the whole-allocation base pointer avoids forming an under-aligned
        // `&Table` reference or an out-of-bounds `[Row; 1]` subobject slice.
        let dw_num_entries = buf[0] as usize;
        let max_rows = byte_len.saturating_sub(header_bytes) / size_of::<Row>();
        let count = dw_num_entries.min(max_rows);
        let rows_base = unsafe { buf.as_ptr().cast::<u8>().add(header_bytes).cast::<Row>() };
        for i in 0..count {
            let row = unsafe { rows_base.add(i).read_unaligned() };
            let (state, local_port, pid) = extract(&row);
            if state == MIB_TCP_STATE_ESTAB as u32 && pid > 0 {
                let port = u16::from_be(local_port as u16);
                if port > 0 {
                    out.entry(port).or_insert(pid);
                }
            }
        }
    }

    fn collect_port_pids() -> HashMap<u16, u32> {
        let mut out = HashMap::new();
        scan_tcp_table(
            AF_INET,
            offset_of!(MIB_TCPTABLE_OWNER_PID, table),
            &mut out,
            |row: &MIB_TCPROW_OWNER_PID| (row.dwState, row.dwLocalPort, row.dwOwningPid),
        );
        scan_tcp_table(
            AF_INET6,
            offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
            &mut out,
            |row: &MIB_TCP6ROW_OWNER_PID| (row.dwState, row.dwLocalPort, row.dwOwningPid),
        );
        out
    }

    fn pid_names_snapshot() -> HashMap<u32, String> {
        let cache = pid_name_cache();
        {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if guard.at.elapsed() < PID_NAME_TTL && !guard.map.is_empty() {
                return guard.map.clone();
            }
        }
        let Ok(tlist) = crate::background_command("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .output()
        else {
            return HashMap::new();
        };
        let t_out = String::from_utf8_lossy(&tlist.stdout);
        let pid_name = super::parse_windows_tasklist_csv(&t_out);
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.map = pid_name.clone();
        guard.at = Instant::now();
        pid_name
    }

    pub(super) fn scan_ports() -> Option<HashMap<u16, String>> {
        let port_pid = collect_port_pids();
        if port_pid.is_empty() {
            return Some(HashMap::new());
        }
        let pid_name = pid_names_snapshot();
        let mut map = HashMap::with_capacity(port_pid.len());
        for (port, pid) in port_pid {
            if let Some(name) = pid_name.get(&pid)
                && !name.is_empty()
            {
                map.insert(port, name.clone());
            }
        }
        Some(map)
    }
}

#[cfg(all(not(test), target_os = "windows"))]
fn probe_port_fast(peer_port: u16, need_refresh: bool, snap: &Mutex<LocalPorts>) -> Option<String> {
    let _ = need_refresh;
    let map = windows_iphelper::scan_ports()?;
    let hit = map.get(&peer_port).cloned();
    let mut guard = snap.lock().unwrap_or_else(|err| err.into_inner());
    guard.map = map;
    guard.at = Instant::now();
    hit
}

#[cfg(all(
    not(test),
    not(any(target_os = "macos", target_os = "linux", target_os = "windows"))
))]
fn probe_port_fast(
    _peer_port: u16,
    _need_refresh: bool,
    _snap: &Mutex<LocalPorts>,
) -> Option<String> {
    None
}

/// Identifies the local process name owning `peer_port` on loopback connections.
pub fn resolve_local_process_name(peer_port: u16) -> Option<String> {
    if peer_port == 0 {
        return None;
    }
    let name = port_snapshot(peer_port)?;
    (!name.is_empty()).then_some(name)
}

/// Decodes lsof hex/escape sequences (`\x20`, multi-byte UTF-8 `\xe5\xbe\xae\xe4\xbf\xa1`, etc.).
pub(crate) fn clean_process_name(raw: &str) -> String {
    let bytes = raw.trim().as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' | b'X' if i + 3 < bytes.len() => {
                    if let (Some(hi), Some(lo)) =
                        (hex_nibble(bytes[i + 2]), hex_nibble(bytes[i + 3]))
                    {
                        out.push((hi << 4) | lo);
                        i += 4;
                        continue;
                    }
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&out);
    let trimmed = decoded.trim();
    trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed)
        .to_string()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_process_name_decodes_spaces_utf8_escapes_and_exe() {
        assert_eq!(
            clean_process_name(r"Google\x20Chrome\x20Helper"),
            "Google Chrome Helper"
        );
        assert_eq!(clean_process_name(r"\xe5\xbe\xae\xe4\xbf\xa1"), "微信");
        assert_eq!(clean_process_name("curl.exe"), "curl");
        assert_eq!(clean_process_name("  Postman  "), "Postman");
    }

    #[test]
    fn local_port_is_the_side_before_the_arrow() {
        assert_eq!(
            local_endpoint_port("127.0.0.1:54321->1.2.3.4:443"),
            Some(54321)
        );
        assert_eq!(local_endpoint_port("[::1]:54321->1.2.3.4:443"), Some(54321));
        assert_eq!(local_endpoint_port("10.0.0.5:8080->1.2.3.4:80"), Some(8080));
        assert_eq!(
            local_endpoint_port("192.168.1.5:443->192.168.1.9:54321"),
            Some(443)
        );
        assert_eq!(local_endpoint_port("127.0.0.1:443"), Some(443));
        assert_eq!(resolve_local_process_name(0), None);
    }

    #[test]
    fn local_endpoint_port_parses_ipv4_ipv6_and_skips_remote() {
        assert_eq!(
            local_endpoint_port("127.0.0.1:54321->127.0.0.1:8878"),
            Some(54321)
        );
        assert_eq!(local_endpoint_port("[::1]:61234->[::1]:8878"), Some(61234));
        assert_eq!(local_endpoint_port("127.0.0.1:54321"), Some(54321));
        assert_eq!(local_endpoint_port("*:8878"), Some(8878));
        assert_eq!(local_endpoint_port("invalid"), None);
    }

    #[test]
    fn background_command_uses_windows_no_window_flag_and_preserves_program() {
        assert_eq!(crate::WINDOWS_CREATE_NO_WINDOW, 0x0800_0000);
        let cmd = crate::background_command("tasklist");
        assert_eq!(cmd.get_program(), "tasklist");
    }

    #[test]
    fn parse_windows_netstat_and_tasklist_maps_established_ports_to_clean_names() {
        let netstat = "\
Active Connections\n\
  Proto  Local Address          Foreign Address        State           PID\n\
  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       904\n\
  TCP    127.0.0.1:54321        127.0.0.1:8877         ESTABLISHED     4242\n\
  TCP    [::1]:61234            [::1]:8877             ESTABLISHED     4243\n\
  TCP    127.0.0.1:54322        127.0.0.1:8877         TIME_WAIT       0\n";
        let port_pid = parse_windows_netstat_tcp(netstat);
        assert_eq!(port_pid.len(), 2);
        assert_eq!(port_pid.get(&54321), Some(&4242));
        assert_eq!(port_pid.get(&61234), Some(&4243));

        let tasklist = "\
\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\n\
\"curl.exe\",\"4242\",\"Console\",\"1\",\"12,400 K\"\n\
\"Code Helper.exe\",\"4243\",\"Console\",\"1\",\"64,000 K\"\n";
        let pid_name = parse_windows_tasklist_csv(tasklist);
        assert_eq!(pid_name.get(&0), None);
        assert_eq!(pid_name.get(&4242).map(String::as_str), Some("curl"));
        assert_eq!(pid_name.get(&4243).map(String::as_str), Some("Code Helper"));
    }

    #[test]
    fn snapshot_ttl_expires_stale_recycled_ports_even_below_entry_cap() {
        let base = Instant::now();
        let state = Mutex::new(LocalPorts {
            at: base,
            map: HashMap::from([(54321, "OldApp".to_string())]),
        });
        assert_eq!(
            lookup_snapshot_in(&state, 54321, base + Duration::from_millis(500)),
            (Some("OldApp".to_string()), false)
        );
        // Once SNAPSHOT_TTL elapses, the <1024 map must expire and clear stale entries.
        assert_eq!(
            lookup_snapshot_in(
                &state,
                54321,
                base + SNAPSHOT_TTL + Duration::from_millis(1)
            ),
            (None, true)
        );
        assert!(state.lock().unwrap().map.is_empty());
    }

    #[test]
    fn linux_proc_net_tcp_parser_filters_target_port_and_extracts_cmdline() {
        let tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:22AD 00000000:0000 0A 00000000:00000000 00:00000000 00000000   501        0 1001 1 0\n\
   1: 0100007F:D431 0100007F:22AD 01 00000000:00000000 00:00000000 00000000   501        0 2002 1 0\n";
        let tcp6 = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000000000000000000001000000:D431 00000000000000000000000001000000:22AD 01 00000000:00000000 00:00000000 00000000   501        0 3003 1 0\n";
        // 0xD431 == 54321; 0x22AD == 8877 (LISTEN state 0A is skipped)
        assert_eq!(find_linux_socket_inodes(54321, tcp, tcp6), vec![2002, 3003]);
        assert!(find_linux_socket_inodes(8877, tcp, tcp6).is_empty());
        assert_eq!(
            extract_linux_cmdline_name(b"/usr/local/bin/node\0server.js\0").as_deref(),
            Some("node")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_in_process_libproc_resolves_loopback_socket_owned_by_current_process() {
        assert_eq!(
            macos_app_name_from_path(
                "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/131.0/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)"
            ),
            "Google Chrome"
        );
        assert_eq!(macos_app_name_from_path("/usr/bin/curl"), "curl");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stream = std::net::TcpStream::connect(addr).unwrap();
        let cli_port = stream.local_addr().unwrap().port();
        let _accepted = listener.accept().unwrap();

        let resolved = macos_libproc::probe_port(cli_port);
        assert!(
            resolved.is_some(),
            "libproc must resolve live loopback socket on port {cli_port}"
        );
    }
}
