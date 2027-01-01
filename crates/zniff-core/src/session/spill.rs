//! Ring-segment temporary spill store for large request/response bodies.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, SystemTime};

use super::{Flow, Session};

pub const BODY_CAP: usize = 1024 * 1024;
pub const MAX_CONFIGURABLE_BODY_MB: u8 = 16;
pub const MAX_BODY_CAP: usize = (MAX_CONFIGURABLE_BODY_MB as usize) * BODY_CAP;
pub const SESSION_CAP: usize = 256 * 1024 * 1024;

/// Clamps a byte-size capture/rewrite limit into `[BODY_CAP, MAX_BODY_CAP]` (1 MB..=16 MB).
pub const fn clamp_body_cap(cap: usize) -> usize {
    if cap < BODY_CAP {
        BODY_CAP
    } else if cap > MAX_BODY_CAP {
        MAX_BODY_CAP
    } else {
        cap
    }
}

/// Converts a byte cap into whole MiB (`1..=16`) for diagnostic labels.
pub const fn body_cap_mb(cap: usize) -> usize {
    clamp_body_cap(cap) / BODY_CAP
}
/// Bodies up to 16 KB stay inline in RAM; larger finished bodies spill to temporary segment files.
pub const INLINE_BODY_CAP: usize = 16 * 1024;
/// Each temporary spill segment file grows up to 64 MB before rolling to a new file.
pub const SPILL_SEGMENT_CAP: u64 = 64 * 1024 * 1024;
/// At most 8 segment files (512 MB total) are kept on disk; older segments are unlinked.
pub const SPILL_MAX_SEGMENTS: usize = 8;
/// Idle spill segment files older than 30 minutes are automatically unlinked.
pub const SPILL_SEGMENT_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpillRef {
    pub segment_id: u32,
    pub offset: u64,
    pub len: u32,
}

#[derive(Debug)]
pub(super) struct SpillSegment {
    pub(super) id: u32,
    pub(super) path: PathBuf,
    pub(super) file: Arc<File>,
    pub(super) len: u64,
    pub(super) last_write: SystemTime,
}

pub(super) struct ReservedSpill {
    pub(super) file: Arc<File>,
    pub(super) offset: u64,
    pub(super) len: u32,
    pub(super) segment_id: u32,
}

pub struct SpillIo {
    file: Arc<File>,
    offset: u64,
    len: u32,
}

impl SpillIo {
    pub fn read(&self) -> Vec<u8> {
        self.try_read().unwrap_or_default()
    }

    pub fn try_read(&self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; self.len as usize];
        read_at(&self.file, &mut buf, self.offset).ok()?;
        Some(buf)
    }
}

/// Snapshot plan for hydrating one full [`Flow`] with spill `pread` performed outside the lock.
pub struct DeferredFlowHydration {
    pub(super) flow: Flow,
    pub(super) req_spill: Option<(SpillRef, SpillIo)>,
    pub(super) res_spill: Option<(SpillRef, SpillIo)>,
}

impl DeferredFlowHydration {
    pub fn hydrate(mut self) -> Flow {
        if let Some((sref, io)) = self.req_spill {
            match io.try_read() {
                Some(bytes) => self.flow.request_body = bytes,
                None => self.flow.set_request_expired(Some(sref.len as usize)),
            }
        }
        if let Some((sref, io)) = self.res_spill {
            match io.try_read() {
                Some(bytes) => self.flow.response_body = bytes,
                None => self.flow.set_response_expired(Some(sref.len as usize)),
            }
        }
        self.flow
    }
}

/// Snapshot plan for reading one flow body without holding the [`Session`] lock during spill `pread`.
pub enum BodyReadPlan {
    Inline(Vec<u8>),
    Spill(SpillIo),
}

impl BodyReadPlan {
    pub fn finish(self) -> Vec<u8> {
        match self {
            Self::Inline(bytes) => bytes,
            Self::Spill(io) => io.read(),
        }
    }
}

#[derive(Debug)]
pub(super) struct SpillStore {
    pub(super) dir: PathBuf,
    pub(super) dir_created: bool,
    pub(super) segments: VecDeque<SpillSegment>,
    pub(super) next_segment_id: u32,
    pub(super) inline_cap: usize,
    pub(super) segment_cap: u64,
    pub(super) max_segments: usize,
    pub(super) segment_ttl: Duration,
}

impl Default for SpillStore {
    fn default() -> Self {
        Self::with_limits(
            INLINE_BODY_CAP,
            SPILL_SEGMENT_CAP,
            SPILL_MAX_SEGMENTS,
            SPILL_SEGMENT_TTL,
        )
    }
}

fn host_pid() -> u32 {
    // `std::process::id` panics on wasm32 ("no pids on this platform").
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::process::id()
    }
}

fn spill_base_dir() -> PathBuf {
    // wasm32's `std::env::temp_dir` panics ("no filesystem on this platform").
    // The browser view never creates spill files, so a dummy path is enough.
    #[cfg(target_arch = "wasm32")]
    {
        PathBuf::from("zniff-spill")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::temp_dir().join("zniff-spill")
    }
}

/// Cleans up leftover spill directories from previous terminated processes.
pub(super) fn sweep_orphan_spill_dirs(base: &Path, now: SystemTime, ttl: Duration) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    let my_prefix = format!("{}-", host_pid());
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with(&my_prefix) {
            continue;
        }
        let path = entry.path();
        // Empty orphan directories can always be removed immediately.
        if std::fs::remove_dir(&path).is_ok() {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= ttl);
        if expired {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

impl SpillStore {
    pub(super) fn with_limits(
        inline_cap: usize,
        segment_cap: u64,
        max_segments: usize,
        segment_ttl: Duration,
    ) -> Self {
        static NEXT_STORE: AtomicUsize = AtomicUsize::new(1);
        let seq = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        let dir = spill_base_dir().join(format!("{}-{seq}", host_pid()));
        Self {
            dir,
            dir_created: false,
            segments: VecDeque::new(),
            next_segment_id: 0,
            inline_cap,
            segment_cap: segment_cap.max(1),
            max_segments: max_segments.max(1),
            segment_ttl,
        }
    }

    pub(super) fn write(&mut self, data: &[u8], now: SystemTime) -> Option<SpillRef> {
        let reserved = self.reserve(data.len(), now)?;
        if write_at(&reserved.file, data, reserved.offset).is_err() {
            self.rewind_if_tail(reserved.segment_id, reserved.offset, reserved.len);
            return None;
        }
        Some(SpillRef {
            segment_id: reserved.segment_id,
            offset: reserved.offset,
            len: reserved.len,
        })
    }

    /// Bumps the segment length and returns a shared file handle. The caller writes
    /// at `offset` and [`Self::rewind_if_tail`] on failure. Length moves first so a
    /// later reservation cannot overlap this one.
    pub(super) fn reserve(&mut self, nbytes: usize, now: SystemTime) -> Option<ReservedSpill> {
        if nbytes == 0 {
            return None;
        }
        let len = u32::try_from(nbytes).ok()?;
        self.ensure_tail(nbytes as u64, now)?;
        let seg = self.segments.back_mut()?;
        let offset = seg.len;
        let file = Arc::clone(&seg.file);
        let segment_id = seg.id;
        seg.len += nbytes as u64;
        seg.last_write = now;
        Some(ReservedSpill {
            file,
            offset,
            len,
            segment_id,
        })
    }

    pub(super) fn rewind_if_tail(&mut self, segment_id: u32, offset: u64, len: u32) {
        let end = offset.saturating_add(u64::from(len));
        if let Some(seg) = self.segments.back_mut()
            && seg.id == segment_id
            && seg.len == end
        {
            seg.len = offset;
        }
    }

    fn ensure_tail(&mut self, extra: u64, now: SystemTime) -> Option<()> {
        self.gc(now);
        let need_roll = self
            .segments
            .back()
            .is_none_or(|seg| seg.len > 0 && seg.len.saturating_add(extra) > self.segment_cap);
        if !need_roll {
            return Some(());
        }
        static SWEEP_ONCE: Once = Once::new();
        SWEEP_ONCE.call_once(|| {
            sweep_orphan_spill_dirs(&spill_base_dir(), now, SPILL_SEGMENT_TTL);
        });
        if !self.dir_created {
            std::fs::create_dir_all(&self.dir).ok()?;
            self.dir_created = true;
        }
        self.next_segment_id = self.next_segment_id.wrapping_add(1).max(1);
        let id = self.next_segment_id;
        let path = self.dir.join(format!("seg-{id:06}.dat"));
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .ok()?;
        // On Unix, unlink the segment file immediately while keeping its File
        // descriptor open. Positional pread/pwrite continue to work, and the OS
        // kernel automatically reclaims the disk blocks even on SIGKILL (`kill -9`).
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir(&self.dir);
            self.dir_created = false;
        }
        self.segments.push_back(SpillSegment {
            id,
            path,
            file: Arc::new(file),
            len: 0,
            last_write: now,
        });
        while self.segments.len() > self.max_segments {
            if let Some(old) = self.segments.pop_front() {
                let _ = std::fs::remove_file(&old.path);
            }
        }
        Some(())
    }

    pub(super) fn read(&self, sref: SpillRef) -> Option<Vec<u8>> {
        let io = self.reader(sref)?;
        let mut buf = vec![0u8; sref.len as usize];
        read_at(&io.file, &mut buf, io.offset).ok()?;
        Some(buf)
    }

    /// Shared segment descriptor handle. `pread` does not need the session lock.
    pub(super) fn reader(&self, sref: SpillRef) -> Option<SpillIo> {
        let seg = self.segments.iter().find(|seg| seg.id == sref.segment_id)?;
        Some(SpillIo {
            file: Arc::clone(&seg.file),
            offset: sref.offset,
            len: sref.len,
        })
    }

    pub(super) fn gc(&mut self, now: SystemTime) -> bool {
        if self.segments.is_empty() {
            return false;
        }
        let before = self.segments.len();
        self.segments.retain(|seg| {
            let expired = now
                .duration_since(seg.last_write)
                .is_ok_and(|age| age >= self.segment_ttl);
            if expired {
                let _ = std::fs::remove_file(&seg.path);
                false
            } else {
                true
            }
        });
        self.segments.len() != before
    }

    pub(super) fn clear(&mut self) {
        for seg in self.segments.drain(..) {
            let _ = std::fs::remove_file(&seg.path);
        }
        if self.dir_created {
            let _ = std::fs::remove_dir_all(&self.dir);
            self.dir_created = false;
        }
    }
}

impl Drop for SpillStore {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "short spill read",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(data, offset)
}

#[cfg(not(any(unix, windows)))]
fn read_at(_file: &File, _buf: &mut [u8], _offset: u64) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "spill read",
    ))
}

#[cfg(not(any(unix, windows)))]
fn write_at(_file: &File, _data: &[u8], _offset: u64) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "spill write",
    ))
}

#[cfg(windows)]
fn write_at(file: &File, mut data: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "short spill write",
            ));
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

fn spill_write_matches(flow: &Flow, write: &SpillWrite) -> bool {
    flow.rev == write.expected_rev
        && if write.request {
            flow.request_spill.is_none() && flow.request_body.len() == write.len as usize
        } else {
            flow.response_spill.is_none() && flow.response_body.len() == write.len as usize
        }
}

/// One body reserved under the session lock and written outside it.
pub struct SpillWrite {
    file: Arc<File>,
    offset: u64,
    len: u32,
    segment_id: u32,
    expected_rev: u64,
    pub(super) data: Option<Vec<u8>>,
    request: bool,
}

impl SpillWrite {
    fn from_reserved(slot: ReservedSpill, data: Vec<u8>, expected_rev: u64, request: bool) -> Self {
        Self {
            file: slot.file,
            offset: slot.offset,
            len: slot.len,
            segment_id: slot.segment_id,
            expected_rev,
            data: Some(data),
            request,
        }
    }

    fn flush(&mut self) -> bool {
        let Some(data) = self.data.take() else {
            return false;
        };
        write_at(&self.file, &data, self.offset).is_ok()
    }
}

/// Bodies detached by [`Session::begin_finish`]. [`FinishSpill::flush`] does the `pwrite`.
pub struct FinishSpill {
    pub(super) writes: Vec<SpillWrite>,
}

impl FinishSpill {
    pub fn flush(self) -> Vec<(SpillWrite, bool)> {
        self.writes
            .into_iter()
            .map(|mut write| {
                let ok = write.flush();
                (write, ok)
            })
            .collect()
    }
}

impl Session {
    /// Pins until [`super::PIN_CAP`]. Returns false when the flow is missing or the cap is full.
    /// Pinned flows promote any spilled bodies back to inline memory so segment rotation
    /// cannot expire them.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        self.ensure_id_index_if_unsorted();
        if pinned {
            let count = self.flows.iter().filter(|flow| flow.pinned).count();
            let Some(idx) = self.index_of(id) else {
                return false;
            };
            if self.flows[idx].pinned {
                return true;
            }
            if count >= super::PIN_CAP {
                return false;
            }
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            let (req_spill, res_spill) = {
                let flow = &mut self.flows[idx];
                flow.pinned = true;
                flow.rev = rev;
                (flow.request_spill.take(), flow.response_spill.take())
            };
            let mut added = 0usize;
            if let Some(sref) = req_spill {
                match self.spill.read(sref) {
                    Some(bytes) => {
                        added += bytes.len();
                        self.flows[idx].request_body = bytes;
                    }
                    None => {
                        self.flows[idx].set_request_expired(Some(sref.len as usize));
                    }
                }
            }
            if let Some(sref) = res_spill {
                match self.spill.read(sref) {
                    Some(bytes) => {
                        added += bytes.len();
                        self.flows[idx].response_body = bytes;
                    }
                    None => {
                        self.flows[idx].set_response_expired(Some(sref.len as usize));
                    }
                }
            }
            if added > 0 {
                self.flows[idx].accounted += added;
                self.bytes += added;
            }
            true
        } else if let Some(idx) = self.index_of(id) {
            self.next_rev += 1;
            let rev = self.next_rev;
            if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
                self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
            }
            let flow = &mut self.flows[idx];
            flow.pinned = false;
            flow.rev = rev;
            self.spill_flow_if_needed(id, crate::clock::now());
            true
        } else {
            false
        }
    }

    /// Spills inside the session lock. The proxy uses [`Session::begin_finish`] so
    /// the `pwrite` does not block other flows; tests keep this path.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_finished(&mut self, id: u64) {
        self.mark_finished_at(id, crate::clock::now());
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mark_finished_at(&mut self, id: u64, now: SystemTime) {
        self.spill.gc(now);
        self.next_rev += 1;
        let rev = self.next_rev;
        if let Some(flow) = self.get_mut_touch(id) {
            if flow.finished_at.is_none() {
                flow.finished_at = Some(now);
            }
            flow.rev = rev;
        }
        self.spill_flow_if_needed(id, now);
    }

    /// Marks `id` finished and prepares oversized bodies so the caller can `pwrite`
    /// them without holding the session. Inline bodies remain readable in memory
    /// until [`Session::commit_finish`] succeeds on an unpinned flow.
    pub fn begin_finish(&mut self, id: u64, now: SystemTime) -> FinishSpill {
        self.spill.gc(now);
        self.next_rev += 1;
        let rev = self.next_rev;
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return FinishSpill { writes: Vec::new() };
        };
        if self.ids_unsorted || idx + Self::TAIL_MUTATION_WINDOW < self.flows.len() {
            self.prefix_epoch = self.prefix_epoch.wrapping_add(1);
        }
        let inline_cap = self.spill.inline_cap;
        let (request, response) = {
            let flow = &mut self.flows[idx];
            if flow.finished_at.is_none() {
                flow.finished_at = Some(now);
            }
            flow.rev = rev;
            if flow.pinned {
                return FinishSpill { writes: Vec::new() };
            }
            let request = (flow.request_spill.is_none() && flow.request_body.len() > inline_cap)
                .then(|| flow.request_body.clone());
            let response = (flow.response_spill.is_none() && flow.response_body.len() > inline_cap)
                .then(|| flow.response_body.clone());
            (request, response)
        };
        let mut writes = Vec::new();
        if let Some(data) = request
            && let Some(slot) = self.spill.reserve(data.len(), now)
        {
            writes.push(SpillWrite::from_reserved(slot, data, rev, true));
        }
        if let Some(data) = response
            && let Some(slot) = self.spill.reserve(data.len(), now)
        {
            writes.push(SpillWrite::from_reserved(slot, data, rev, false));
        }
        FinishSpill { writes }
    }

    /// Attaches spill refs after the out-of-lock write and drops inline copies only
    /// when the write succeeded and the flow was not pinned or rewritten in between.
    pub fn commit_finish(&mut self, id: u64, writes: Vec<(SpillWrite, bool)>) {
        self.ensure_id_index_if_unsorted();
        let idx = self.index_of(id);
        let can_attach = idx.is_some_and(|i| !self.flows[i].pinned);
        for (write, ok) in writes.iter().rev() {
            let body_unchanged = idx.is_some_and(|i| spill_write_matches(&self.flows[i], write));
            if !*ok || !can_attach || !body_unchanged {
                self.spill
                    .rewind_if_tail(write.segment_id, write.offset, write.len);
            }
        }
        let Some(idx) = idx else {
            return;
        };
        if !can_attach {
            return;
        }
        for (write, ok) in writes {
            if !ok {
                continue;
            }
            let flow = &mut self.flows[idx];
            if !spill_write_matches(flow, &write) {
                continue;
            }
            let sref = SpillRef {
                segment_id: write.segment_id,
                offset: write.offset,
                len: write.len,
            };
            let freed = if write.request {
                let len = flow.request_body.len();
                flow.request_body = Vec::new();
                flow.request_spill = Some(sref);
                len
            } else {
                let len = flow.response_body.len();
                flow.response_body = Vec::new();
                flow.response_spill = Some(sref);
                len
            };
            flow.accounted = flow.accounted.saturating_sub(freed);
            self.bytes = self.bytes.saturating_sub(freed);
        }
    }

    /// Removes expired spill segments whose last write is older than [`SPILL_SEGMENT_TTL`].
    /// Returns `true` if any segment file was unlinked.
    pub fn gc_spill(&mut self, now: SystemTime) -> bool {
        self.spill.gc(now)
    }

    pub(super) fn spill_flow_if_needed(&mut self, id: u64, now: SystemTime) {
        self.ensure_id_index_if_unsorted();
        let Some(idx) = self.index_of(id) else {
            return;
        };
        let inline_cap = self.spill.inline_cap;
        let (req_to_spill, res_to_spill) = {
            let flow = &self.flows[idx];
            if flow.pinned || flow.finished_at.is_none() {
                return;
            }
            (
                flow.request_spill.is_none() && flow.request_body.len() > inline_cap,
                flow.response_spill.is_none() && flow.response_body.len() > inline_cap,
            )
        };
        if req_to_spill {
            let body = self.flows[idx].request_body.clone();
            if let Some(sref) = self.spill.write(&body, now) {
                let flow = &mut self.flows[idx];
                let freed = flow.request_body.len();
                flow.request_body = Vec::new();
                flow.request_spill = Some(sref);
                flow.accounted = flow.accounted.saturating_sub(freed);
                self.bytes = self.bytes.saturating_sub(freed);
            }
        }
        if res_to_spill {
            let body = self.flows[idx].response_body.clone();
            if let Some(sref) = self.spill.write(&body, now) {
                let flow = &mut self.flows[idx];
                let freed = flow.response_body.len();
                flow.response_body = Vec::new();
                flow.response_spill = Some(sref);
                flow.accounted = flow.accounted.saturating_sub(freed);
                self.bytes = self.bytes.saturating_sub(freed);
            }
        }
    }
}
