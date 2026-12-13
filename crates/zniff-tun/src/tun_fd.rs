//! Non-blocking Unix TUN file-descriptor ingress/egress pump (Android VpnService & macOS utun).

#[cfg(unix)]
use std::io;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::atomic::Ordering;

#[cfg(unix)]
use anyhow::{Context, Result};
#[cfg(unix)]
use tokio::io::unix::AsyncFd;
#[cfg(unix)]
use tokio::sync::{mpsc, watch};

#[cfg(unix)]
use crate::memory::TunStatsCounters;
#[cfg(unix)]
use crate::stack::OutboundHub;

#[cfg(unix)]
struct NonBlockingFd(OwnedFd);

#[cfg(unix)]
impl AsRawFd for NonBlockingFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

#[cfg(unix)]
impl NonBlockingFd {
    fn read_bytes(&self, buf: &mut [u8]) -> io::Result<usize> {
        let rc = unsafe { libc::read(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc as usize)
        }
    }

    fn write_bytes(&self, buf: &[u8]) -> io::Result<usize> {
        let rc = unsafe { libc::write(self.0.as_raw_fd(), buf.as_ptr().cast(), buf.len()) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc as usize)
        }
    }
}

/// Duplicates or wraps `tun_fd` into a non-blocking `OwnedFd` ready for Tokio `AsyncFd`.
#[cfg(unix)]
pub fn prepare_tun_fd(tun_fd: RawFd, take_ownership: bool) -> Result<OwnedFd> {
    if tun_fd < 0 {
        anyhow::bail!("invalid TUN file descriptor: {tun_fd}");
    }
    let fd = if take_ownership {
        // SAFETY: Caller explicitly transferred ownership (e.g. ParcelFileDescriptor.detachFd).
        unsafe { OwnedFd::from_raw_fd(tun_fd) }
    } else {
        let duped = unsafe { libc::fcntl(tun_fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duped < 0 {
            return Err(io::Error::last_os_error()).context("dup TUN fd");
        }
        // SAFETY: `duped` is a brand-new owned fd from F_DUPFD_CLOEXEC.
        unsafe { OwnedFd::from_raw_fd(duped) }
    };
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error()).context("F_GETFL on TUN fd");
    }
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error()).context("O_NONBLOCK on TUN fd");
    }
    Ok(fd)
}

/// Runs bidirectional TUN fd I/O until `shutdown` fires or the fd closes.
#[cfg(unix)]
pub async fn run_tun_fd_loop(
    fd: OwnedFd,
    mtu: usize,
    has_pi_header: bool,
    inbound_tx: mpsc::Sender<Vec<u8>>,
    outbound: Arc<OutboundHub>,
    stats: Arc<TunStatsCounters>,
    mut shutdown: watch::Receiver<bool>,
) {
    // SAFETY: `OwnedFd` owns the file descriptor and stays live for the lifetime of `AsyncFd`.
    let Ok(async_fd) = (unsafe { AsyncFd::register(NonBlockingFd(fd)) }) else {
        log::error!("zniff-tun: failed to wrap TUN fd in AsyncFd");
        return;
    };
    let async_fd = Arc::new(async_fd);
    let read_fd = Arc::clone(&async_fd);
    let mut read_shutdown = shutdown.clone();
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; mtu.max(1500) + 64];
        loop {
            if *read_shutdown.borrow() {
                break;
            }
            let ready = tokio::select! {
                res = read_fd.readable() => res,
                _ = read_shutdown.changed() => break,
            };
            let Ok(mut guard) = ready else { break };
            match guard.try_io(|inner| inner.get_ref().read_bytes(&mut buf)) {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => {
                    let pkt = strip_pi_if_needed(&buf[..n], has_pi_header);
                    if !pkt.is_empty() {
                        stats.packets_in.fetch_add(1, Ordering::Relaxed);
                        stats
                            .bytes_in
                            .fetch_add(pkt.len() as u64, Ordering::Relaxed);
                        if inbound_tx.try_send(pkt.to_vec()).is_err() {
                            stats.dropped_packets.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                Ok(Err(err)) if err.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(_)) | Err(_) => continue,
            }
        }
    });

    while let Some(pkt) = outbound.pop_async(&mut shutdown).await {
        let frame = prepend_pi_if_needed(&pkt, has_pi_header);
        if write_nonblocking(&async_fd, &frame, &mut shutdown)
            .await
            .is_err()
        {
            break;
        }
    }
    reader.abort();
}

#[cfg(unix)]
async fn write_nonblocking(
    async_fd: &AsyncFd<NonBlockingFd>,
    frame: &[u8],
    shutdown: &mut watch::Receiver<bool>,
) -> io::Result<()> {
    loop {
        if *shutdown.borrow() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "shutdown"));
        }
        let mut guard = tokio::select! {
            res = async_fd.writable() => res?,
            _ = shutdown.changed() => {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "shutdown"));
            }
        };
        match guard.try_io(|inner| inner.get_ref().write_bytes(frame)) {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(err)) if err.kind() == io::ErrorKind::WouldBlock => continue,
            Ok(Err(err)) => return Err(err),
            Err(_) => continue,
        }
    }
}

#[cfg(unix)]
pub(crate) fn strip_pi_if_needed(pkt: &[u8], has_pi_header: bool) -> &[u8] {
    if has_pi_header {
        if pkt.len() > 4 { &pkt[4..] } else { &[] }
    } else {
        pkt
    }
}

#[cfg(unix)]
pub(crate) fn prepend_pi_if_needed(pkt: &[u8], has_pi_header: bool) -> std::borrow::Cow<'_, [u8]> {
    if !has_pi_header || pkt.is_empty() {
        return std::borrow::Cow::Borrowed(pkt);
    }
    let version = pkt[0] >> 4;
    let family: u32 = if version == 6 {
        #[cfg(target_os = "macos")]
        {
            30
        }
        #[cfg(not(target_os = "macos"))]
        {
            10
        }
    } else {
        2
    };
    let mut out = Vec::with_capacity(4 + pkt.len());
    out.extend_from_slice(&family.to_be_bytes());
    out.extend_from_slice(pkt);
    std::borrow::Cow::Owned(out)
}
