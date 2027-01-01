#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Discovered `WinDivert.dll` and matching kernel driver `.sys` paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinDivertBundlePaths {
    pub dll: PathBuf,
    pub sys: PathBuf,
}

/// Returns candidate directories searched for `WinDivert.dll` and `WinDivert64.sys`.
pub fn windivert_search_dirs(exe_dir: Option<&Path>, explicit_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = explicit_dir.filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(dir.to_path_buf());
    }
    if let Some(dir) = exe_dir.filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(dir.to_path_buf());
    }
    dirs
}

/// Locates `WinDivert.dll` alongside `WinDivert64.sys` or `WinDivert32.sys`.
pub fn probe_windivert_files_in(dirs: &[PathBuf]) -> Option<WinDivertBundlePaths> {
    for dir in dirs {
        let dll = dir.join("WinDivert.dll");
        if !dll.is_file() {
            continue;
        }
        for sys_name in ["WinDivert64.sys", "WinDivert32.sys"] {
            let sys = dir.join(sys_name);
            if sys.is_file() {
                return Some(WinDivertBundlePaths { dll, sys });
            }
        }
    }
    None
}

/// WinDivert filter expression covering socket CONNECT metadata (`WINDIVERT_LAYER_SOCKET`).
pub const fn socket_connect_filter() -> &'static str {
    "tcp and outbound"
}

/// WinDivert packet-layer filter covering TCP redirection and UDP/443 QUIC blocking.
pub const fn network_capture_filter(block_quic: bool) -> &'static str {
    if block_quic {
        "(tcp and (outbound or (inbound and loopback))) or (udp.DstPort == 443 and outbound)"
    } else {
        "tcp and (outbound or (inbound and loopback))"
    }
}

#[cfg(windows)]
pub mod native {
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::net::Ipv6Addr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, RwLock};
    use std::thread::JoinHandle;

    use anyhow::{Context, Result, bail};

    use super::{
        network_capture_filter, probe_windivert_files_in, socket_connect_filter,
        windivert_search_dirs,
    };
    use crate::routing::{
        IpFamily, OrigDst, RedirectTable, TargetFilter, is_bypassed_ipv4, is_bypassed_ipv6,
        rewrite_ipv4_tcp_addresses, rewrite_ipv6_tcp_addresses,
    };

    const WINDIVERT_LAYER_NETWORK: u32 = 0;
    const WINDIVERT_LAYER_SOCKET: u32 = 2;
    const WINDIVERT_EVENT_SOCKET_CONNECT: u8 = 0;
    const WINDIVERT_EVENT_SOCKET_CLOSE: u8 = 2;
    const WINDIVERT_FLAG_SNIFF: u64 = 1;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;

    type Handle = *mut core::ffi::c_void;
    type HModule = *mut core::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct WinDivertAddress {
        pub timestamp: i64,
        pub flags: u32,
        pub reserved2: u32,
        pub payload: [u8; 64],
    }

    impl Default for WinDivertAddress {
        fn default() -> Self {
            Self {
                timestamp: 0,
                flags: 0,
                reserved2: 0,
                payload: [0u8; 64],
            }
        }
    }

    impl WinDivertAddress {
        fn layer(&self) -> u8 {
            (self.flags & 0xff) as u8
        }
        fn event(&self) -> u8 {
            ((self.flags >> 8) & 0xff) as u8
        }
        fn is_outbound(&self) -> bool {
            ((self.flags >> 17) & 1) != 0
        }
        fn set_outbound(&mut self, outbound: bool) {
            if outbound {
                self.flags |= 1 << 17;
            } else {
                self.flags &= !(1 << 17);
            }
        }
        fn is_loopback(&self) -> bool {
            ((self.flags >> 18) & 1) != 0
        }
        fn set_loopback(&mut self, loopback: bool) {
            if loopback {
                self.flags |= 1 << 18;
            } else {
                self.flags &= !(1 << 18);
            }
        }
        fn is_ipv6(&self) -> bool {
            ((self.flags >> 20) & 1) != 0
        }
        fn socket_process_id(&self) -> u32 {
            u32::from_ne_bytes(self.payload[16..20].try_into().unwrap())
        }
        fn socket_local_addr(&self) -> [u8; 16] {
            let mut out = [0u8; 16];
            out.copy_from_slice(&self.payload[20..36]);
            out
        }
        fn socket_remote_addr(&self) -> [u8; 16] {
            let mut out = [0u8; 16];
            out.copy_from_slice(&self.payload[36..52]);
            out
        }
        fn socket_local_port(&self) -> u16 {
            u16::from_ne_bytes(self.payload[52..54].try_into().unwrap())
        }
        fn socket_remote_port(&self) -> u16 {
            u16::from_ne_bytes(self.payload[54..56].try_into().unwrap())
        }
        fn socket_protocol(&self) -> u8 {
            self.payload[56]
        }
    }

    type FnWinDivertOpen = unsafe extern "C" fn(*const i8, u32, i16, u64) -> Handle;
    type FnWinDivertRecv =
        unsafe extern "C" fn(Handle, *mut u8, u32, *mut u32, *mut WinDivertAddress) -> i32;
    type FnWinDivertSend =
        unsafe extern "C" fn(Handle, *const u8, u32, *mut u32, *const WinDivertAddress) -> i32;
    type FnWinDivertClose = unsafe extern "C" fn(Handle) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> HModule;
        fn FreeLibrary(module: HModule) -> i32;
        fn GetProcAddress(module: HModule, name: *const i8) -> *const core::ffi::c_void;
        fn GetLastError() -> u32;
        fn GetCurrentProcess() -> Handle;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            info_class: u32,
            info: *mut core::ffi::c_void,
            len: u32,
            ret_len: *mut u32,
        ) -> i32;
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

    struct WinDivertApi {
        module: HModule,
        open: FnWinDivertOpen,
        recv: FnWinDivertRecv,
        send: FnWinDivertSend,
        close: FnWinDivertClose,
    }

    unsafe impl Send for WinDivertApi {}
    unsafe impl Sync for WinDivertApi {}

    impl WinDivertApi {
        fn load(dll_path: &Path) -> Result<Self> {
            let mut wide: Vec<u16> = dll_path.as_os_str().encode_wide().collect();
            wide.push(0);
            let module = unsafe { LoadLibraryW(wide.as_ptr()) };
            if module.is_null() {
                let code = unsafe { GetLastError() };
                bail!(
                    "LoadLibraryW({}) failed (Win32 error {code})",
                    dll_path.display()
                );
            }
            unsafe {
                let open = load_sym::<FnWinDivertOpen>(module, c"WinDivertOpen")?;
                let recv = load_sym::<FnWinDivertRecv>(module, c"WinDivertRecv")?;
                let send = load_sym::<FnWinDivertSend>(module, c"WinDivertSend")?;
                let close = load_sym::<FnWinDivertClose>(module, c"WinDivertClose")?;
                Ok(Self {
                    module,
                    open,
                    recv,
                    send,
                    close,
                })
            }
        }

        fn open_handle(&self, filter: &str, layer: u32, flags: u64) -> Result<Handle> {
            let c_filter = CString::new(filter).context("invalid WinDivert filter")?;
            let h = unsafe { (self.open)(c_filter.as_ptr(), layer, 0, flags) };
            if h.is_null() || h as isize == -1 {
                let code = unsafe { GetLastError() };
                bail!("WinDivertOpen({layer}) failed (Win32 error {code})");
            }
            Ok(h)
        }
    }

    impl Drop for WinDivertApi {
        fn drop(&mut self) {
            if !self.module.is_null() {
                unsafe { FreeLibrary(self.module) };
            }
        }
    }

    unsafe fn load_sym<T: Copy>(module: HModule, sym: &core::ffi::CStr) -> Result<T> {
        let ptr = unsafe { GetProcAddress(module, sym.as_ptr()) };
        if ptr.is_null() {
            bail!("missing symbol {} in WinDivert.dll", sym.to_string_lossy());
        }
        Ok(unsafe { core::mem::transmute_copy(&ptr) })
    }

    fn query_process_name(pid: u32, cache: &mut HashMap<u32, String>) -> String {
        if let Some(name) = cache.get(&pid) {
            return name.clone();
        }
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        let name = if h.is_null() {
            format!("pid:{pid}")
        } else {
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) };
            unsafe { CloseHandle(h) };
            if ok != 0 && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                Path::new(&full)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&full)
                    .to_string()
            } else {
                format!("pid:{pid}")
            }
        };
        if cache.len() > 2048 {
            cache.clear();
        }
        cache.insert(pid, name.clone());
        name
    }

    pub struct WinDivertEngine {
        stop_flag: Arc<AtomicBool>,
        api: Arc<WinDivertApi>,
        socket_handle: Handle,
        network_handle: Handle,
        socket_thread: Option<JoinHandle<()>>,
        network_thread: Option<JoinHandle<()>>,
    }

    unsafe impl Send for WinDivertEngine {}
    unsafe impl Sync for WinDivertEngine {}

    impl WinDivertEngine {
        pub fn start(
            bridge_port_v4: u16,
            bridge_port_v6: u16,
            filter: Arc<RwLock<TargetFilter>>,
            table: Arc<RedirectTable>,
        ) -> Result<Self> {
            if !is_process_elevated() {
                bail!("WinDivert requires running zniff as Administrator");
            }
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let explicit_dir = std::env::var_os("ZNIFF_WINDIVERT_DIR").map(PathBuf::from);
            let dirs = windivert_search_dirs(exe_dir.as_deref(), explicit_dir.as_deref());
            let bundle = probe_windivert_files_in(&dirs).context(
                "WinDivert.dll and WinDivert64.sys were not found beside zniff-win-helper.exe",
            )?;
            let api = Arc::new(WinDivertApi::load(&bundle.dll)?);
            let socket_handle = api.open_handle(
                socket_connect_filter(),
                WINDIVERT_LAYER_SOCKET,
                WINDIVERT_FLAG_SNIFF,
            )?;
            let network_handle =
                match api.open_handle(network_capture_filter(true), WINDIVERT_LAYER_NETWORK, 0) {
                    Ok(h) => h,
                    Err(err) => {
                        unsafe { (api.close)(socket_handle) };
                        return Err(err);
                    }
                };

            let stop_flag = Arc::new(AtomicBool::new(false));
            let sock_api = Arc::clone(&api);
            let sock_stop = Arc::clone(&stop_flag);
            let sock_filter = Arc::clone(&filter);
            let sock_table = Arc::clone(&table);
            let sock_raw = socket_handle as usize;
            let socket_thread = std::thread::spawn(move || {
                run_socket_loop(
                    &sock_api,
                    sock_raw as Handle,
                    &sock_stop,
                    bridge_port_v4,
                    bridge_port_v6,
                    &sock_filter,
                    &sock_table,
                );
            });

            let net_api = Arc::clone(&api);
            let net_stop = Arc::clone(&stop_flag);
            let net_raw = network_handle as usize;
            let network_thread = std::thread::spawn(move || {
                run_network_loop(
                    &net_api,
                    net_raw as Handle,
                    &net_stop,
                    bridge_port_v4,
                    bridge_port_v6,
                    &filter,
                    &table,
                );
            });

            Ok(Self {
                stop_flag,
                api,
                socket_handle,
                network_handle,
                socket_thread: Some(socket_thread),
                network_thread: Some(network_thread),
            })
        }

        pub fn stop(&mut self) {
            self.stop_flag.store(true, Ordering::Release);
            unsafe {
                (self.api.close)(self.socket_handle);
                (self.api.close)(self.network_handle);
            }
            if let Some(t) = self.socket_thread.take() {
                let _ = t.join();
            }
            if let Some(t) = self.network_thread.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for WinDivertEngine {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn run_socket_loop(
        api: &WinDivertApi,
        handle: Handle,
        stop: &AtomicBool,
        bridge_port_v4: u16,
        bridge_port_v6: u16,
        filter: &RwLock<TargetFilter>,
        table: &RedirectTable,
    ) {
        let mut proc_cache = HashMap::new();
        let mut addr = WinDivertAddress::default();
        let mut recv_len = 0u32;
        while !stop.load(Ordering::Acquire) {
            let ok =
                unsafe { (api.recv)(handle, core::ptr::null_mut(), 0, &mut recv_len, &mut addr) };
            if ok == 0 {
                break;
            }
            if addr.layer() != WINDIVERT_LAYER_SOCKET as u8 {
                continue;
            }
            let event = addr.event();
            let src_port = addr.socket_local_port();
            let is_v6 = addr.is_ipv6();
            let family = if is_v6 { IpFamily::V6 } else { IpFamily::V4 };
            if event == WINDIVERT_EVENT_SOCKET_CLOSE {
                table.remove(family, src_port);
                continue;
            }
            if event != WINDIVERT_EVENT_SOCKET_CONNECT || addr.socket_protocol() != 6 {
                continue;
            }
            let remote_raw = addr.socket_remote_addr();
            if is_v6 {
                if bridge_port_v6 == 0 || is_bypassed_ipv6(&remote_raw) {
                    continue;
                }
            } else {
                let dst_v4 = u32::from_be_bytes([
                    remote_raw[12],
                    remote_raw[13],
                    remote_raw[14],
                    remote_raw[15],
                ]);
                if bridge_port_v4 == 0 || is_bypassed_ipv4(dst_v4) {
                    continue;
                }
            }
            let pid = addr.socket_process_id();
            let process_name = query_process_name(pid, &mut proc_cache);
            let matches = filter
                .read()
                .map(|g| g.matches_process(pid, &process_name))
                .unwrap_or(false);
            if !matches {
                continue;
            }
            let bridge_port = if is_v6 {
                bridge_port_v6
            } else {
                bridge_port_v4
            };
            let local_raw = addr.socket_local_addr();
            let mut dst_addr = [0u8; 16];
            let mut src_addr = [0u8; 16];
            if is_v6 {
                dst_addr = remote_raw;
                src_addr = local_raw;
            } else {
                dst_addr[0..4].copy_from_slice(&remote_raw[12..16]);
                src_addr[0..4].copy_from_slice(&local_raw[12..16]);
            }
            table.record(
                src_port,
                OrigDst {
                    family,
                    src_addr,
                    dst_addr,
                    dst_port: addr.socket_remote_port(),
                    pid,
                    process_name,
                    bridge_port,
                },
            );
        }
    }

    fn run_network_loop(
        api: &WinDivertApi,
        handle: Handle,
        stop: &AtomicBool,
        bridge_port_v4: u16,
        bridge_port_v6: u16,
        filter: &RwLock<TargetFilter>,
        table: &RedirectTable,
    ) {
        let mut buf = vec![0u8; 65536];
        let mut addr = WinDivertAddress::default();
        let mut recv_len = 0u32;
        while !stop.load(Ordering::Acquire) {
            let ok = unsafe {
                (api.recv)(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut recv_len,
                    &mut addr,
                )
            };
            if ok == 0 {
                break;
            }
            let len = recv_len as usize;
            if len == 0 || len > buf.len() {
                continue;
            }
            let pkt = &mut buf[..len];
            let mut forward = true;
            if !addr.is_ipv6() && pkt.len() >= 20 && (pkt[0] >> 4) == 4 {
                let ihl = ((pkt[0] & 0x0f) as usize) * 4;
                if pkt[9] == 17 && pkt.len() >= ihl + 8 && addr.is_outbound() {
                    let src_port = u16::from_be_bytes([pkt[ihl], pkt[ihl + 1]]);
                    let dst_port = u16::from_be_bytes([pkt[ihl + 2], pkt[ihl + 3]]);
                    let block_quic = filter.read().map(|g| g.block_quic).unwrap_or(true);
                    if dst_port == 443
                        && block_quic
                        && table.lookup(IpFamily::V4, src_port).is_some()
                    {
                        forward = false;
                    }
                } else if pkt[9] == 6 && pkt.len() >= ihl + 20 {
                    let src_port = u16::from_be_bytes([pkt[ihl], pkt[ihl + 1]]);
                    let dst_port = u16::from_be_bytes([pkt[ihl + 2], pkt[ihl + 3]]);
                    if addr.is_outbound() {
                        if let Some(orig) = table.lookup(IpFamily::V4, src_port)
                            && orig.dst_port == dst_port
                            && rewrite_ipv4_tcp_addresses(
                                pkt,
                                [127, 0, 0, 1],
                                src_port,
                                [127, 0, 0, 1],
                                orig.bridge_port,
                            )
                            .is_ok()
                        {
                            addr.set_outbound(false);
                            addr.set_loopback(true);
                        }
                    } else if addr.is_loopback()
                        && src_port == bridge_port_v4
                        && let Some(orig) = table.lookup(IpFamily::V4, dst_port)
                    {
                        let _ = rewrite_ipv4_tcp_addresses(
                            pkt,
                            orig.dst_addr[0..4].try_into().unwrap(),
                            orig.dst_port,
                            orig.src_addr[0..4].try_into().unwrap(),
                            dst_port,
                        );
                    }
                }
            } else if addr.is_ipv6() && pkt.len() >= 60 && (pkt[0] >> 4) == 6 && pkt[6] == 6 {
                let src_port = u16::from_be_bytes([pkt[40], pkt[41]]);
                let dst_port = u16::from_be_bytes([pkt[42], pkt[43]]);
                let lo6 = Ipv6Addr::LOCALHOST.octets();
                if addr.is_outbound() {
                    if let Some(orig) = table.lookup(IpFamily::V6, src_port)
                        && orig.dst_port == dst_port
                        && rewrite_ipv6_tcp_addresses(pkt, lo6, src_port, lo6, orig.bridge_port)
                            .is_ok()
                    {
                        addr.set_outbound(false);
                        addr.set_loopback(true);
                    }
                } else if addr.is_loopback()
                    && src_port == bridge_port_v6
                    && let Some(orig) = table.lookup(IpFamily::V6, dst_port)
                {
                    let _ = rewrite_ipv6_tcp_addresses(
                        pkt,
                        orig.dst_addr,
                        orig.dst_port,
                        orig.src_addr,
                        dst_port,
                    );
                }
            }

            if forward {
                let _ = unsafe {
                    (api.send)(
                        handle,
                        pkt.as_ptr(),
                        len as u32,
                        core::ptr::null_mut(),
                        &addr,
                    )
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "zniff-win-helper-{label}-{}-{seq}",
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
    fn probes_windivert_dll_and_sys_only_when_both_exist() {
        let dir = TempDirGuard::new("probe");
        let empty = TempDirGuard::new("empty");
        fs::write(dir.0.join("WinDivert.dll"), b"dll").unwrap();
        assert!(probe_windivert_files_in(std::slice::from_ref(&dir.0)).is_none());

        fs::write(dir.0.join("WinDivert64.sys"), b"sys").unwrap();
        let search = windivert_search_dirs(Some(&empty.0), Some(&dir.0));
        let found = probe_windivert_files_in(&search).expect("found dll + sys");
        assert_eq!(found.dll, dir.0.join("WinDivert.dll"));
        assert_eq!(found.sys, dir.0.join("WinDivert64.sys"));

        assert!(network_capture_filter(true).contains("udp.DstPort == 443"));
        assert!(!network_capture_filter(false).contains("udp.DstPort == 443"));
    }
}
