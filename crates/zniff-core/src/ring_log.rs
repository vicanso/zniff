//! Non-unlinked, cross-process readable ring-segmented binary capture log.
//!
//! Designed for memory-constrained mobile VPN extensions (`zniff-tun`) where the
//! capture process appends sequential records (`FlowCreated`, `FlowUpdated`,
//! `BodyChunk`, `EpochCleared`) into rotating segment files under a shared
//! container directory while the main app tails incrementally by `(epoch,
//! segment_id, byte_offset)`.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{IoSlice, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow};

#[path = "ring_log_codec.rs"]
mod codec;
#[path = "ring_log_reader.rs"]
mod reader;

use codec::{
    SegmentFileMeta, build_body_chunk_header, build_frame, discover_segments, encode_epoch_cleared,
    encode_flow_created, encode_flow_updated, encode_segment_header, scan_segment_frames,
    system_time_to_ns,
};
#[allow(unused_imports)]
pub use reader::{RingCursor, RingLogReader, RingPollResult};

use crate::session::{ConnInfo, Direction, FlowDraft, Message, Protocol, RuleHit};

pub const SEGMENT_MAGIC: [u8; 8] = *b"ZNIFFRL1";
pub const FRAME_MAGIC: [u8; 4] = *b"ZREC";
pub const SEGMENT_VERSION: u16 = 1;
pub const FRAME_VERSION: u8 = 1;
pub const SEGMENT_HEADER_LEN: u64 = 32;
pub const FRAME_HEADER_LEN: usize = 32;
pub const BODY_CHUNK_SUBHEADER_LEN: usize = 16;
pub const MAX_FRAME_PAYLOAD: usize = 16 * 1024 * 1024;
pub const MIN_SEGMENT_SIZE: u64 = 512;

/// Default size of each ring segment file (16 MiB).
#[allow(dead_code)]
pub const DEFAULT_SEGMENT_SIZE: u64 = 16 * 1024 * 1024;
/// Default total disk budget across all segments (128 MiB).
#[allow(dead_code)]
pub const DEFAULT_MAX_TOTAL_SIZE: u64 = 128 * 1024 * 1024;
/// Default reader inline body threshold (16 KiB).
#[allow(dead_code)]
pub const DEFAULT_INLINE_BODY_THRESHOLD: usize = 16 * 1024;
/// Default captured body cap per direction (1 MiB).
#[allow(dead_code)]
pub const DEFAULT_MAX_BODY_BYTES: usize = crate::session::BODY_CAP;

const CHUNK_FLAG_TRUNCATED: u8 = 1 << 0;
const CHUNK_FLAG_NO_TRUNCATE: u8 = 1 << 1;

/// Configuration for a ring-segmented capture log directory.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RingLogConfig {
    pub dir: PathBuf,
    pub segment_size: u64,
    pub max_total_size: u64,
    pub inline_body_threshold: usize,
    pub max_body_bytes: usize,
}

#[allow(dead_code)]
impl RingLogConfig {
    /// Creates a config with ADR-0003 defaults (16 MiB segments, 128 MiB total, 16 KiB inline).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            segment_size: DEFAULT_SEGMENT_SIZE,
            max_total_size: DEFAULT_MAX_TOTAL_SIZE,
            inline_body_threshold: DEFAULT_INLINE_BODY_THRESHOLD,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
        }
    }

    /// Clamps segment and budget parameters to safe operational minimums.
    pub fn sanitized(&self) -> Self {
        let segment_size = self.segment_size.max(MIN_SEGMENT_SIZE);
        let max_total_size = self.max_total_size.max(segment_size);
        Self {
            dir: self.dir.clone(),
            segment_size,
            max_total_size,
            inline_body_threshold: self.inline_body_threshold,
            max_body_bytes: self.max_body_bytes,
        }
    }
}

/// Binary record kinds persisted inside ring segment files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)]
pub enum RecordType {
    FlowCreated = 1,
    FlowUpdated = 2,
    BodyChunk = 3,
    EpochCleared = 4,
}

impl RecordType {
    pub(self) fn from_u8(val: u8) -> Option<Self> {
        match val {
            1 => Some(Self::FlowCreated),
            2 => Some(Self::FlowUpdated),
            3 => Some(Self::BodyChunk),
            4 => Some(Self::EpochCleared),
            _ => None,
        }
    }
}

/// Initial metadata recorded when a flow opens.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RingFlowCreated {
    pub started: SystemTime,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub client_ip: String,
    pub request_headers: Vec<(String, String)>,
}

#[allow(dead_code)]
impl RingFlowCreated {
    /// Builds a creation record from a proxy [`FlowDraft`] and optional client label.
    pub fn from_draft(draft: FlowDraft, client_ip: Option<&str>, started: SystemTime) -> Self {
        Self {
            started,
            protocol: draft.protocol,
            method: draft.method,
            host: draft.host,
            path: draft.path,
            url: draft.url,
            client_ip: client_ip.unwrap_or_default().to_string(),
            request_headers: draft.request_headers,
        }
    }
}

/// Response head fields updated when upstream headers arrive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RingResponseHead {
    pub status: u16,
    pub response_at: SystemTime,
    pub headers: Vec<(String, String)>,
    pub protocol: Option<Protocol>,
}

/// Incremental flow state mutation record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RingFlowUpdate {
    pub protocol: Option<Protocol>,
    pub method: Option<String>,
    pub target: Option<(String, String, String)>,
    pub client_ip: Option<String>,
    pub conn_info: Option<ConnInfo>,
    pub response: Option<RingResponseHead>,
    pub clear_response: bool,
    pub error: Option<(String, Option<SystemTime>)>,
    pub finished_at: Option<SystemTime>,
    pub rule_hits_set: Option<(String, Vec<RuleHit>)>,
    pub rule_hit_append: Option<RuleHit>,
    pub comment: Option<String>,
    pub comment_append: Option<String>,
    pub pinned: Option<bool>,
    pub request_headers: Option<(Vec<(String, String)>, bool)>,
    pub response_trailers: Option<Vec<(String, String)>>,
    pub clear_response_body: bool,
    pub encoding_error: Option<(Direction, String)>,
    pub message: Option<(Direction, String, String)>,
    pub truncated: Option<(Direction, bool)>,
}

/// Pointer to one payload slice inside an un-unlinked ring segment file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RingBodySlice {
    pub epoch: u64,
    pub segment_id: u64,
    pub offset: u64,
    pub len: u32,
}

/// Single-session flow reconstructed by [`RingLogReader`].
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RingFlow {
    pub id: u64,
    pub epoch: u64,
    pub protocol: Protocol,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub client_ip: String,
    pub conn_info: ConnInfo,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub response_trailers: Vec<(String, String)>,
    pub request_body: Vec<u8>,
    pub response_body: Vec<u8>,
    pub request_slices: Vec<RingBodySlice>,
    pub response_slices: Vec<RingBodySlice>,
    pub request_body_len: usize,
    pub response_body_len: usize,
    pub request_spilled: bool,
    pub response_spilled: bool,
    pub request_expired: Option<usize>,
    pub response_expired: Option<usize>,
    pub request_truncated: bool,
    pub response_truncated: bool,
    pub request_encoding_error: Option<String>,
    pub response_encoding_error: Option<String>,
    pub started: SystemTime,
    pub response_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
    pub request_bytes: u64,
    pub response_bytes: u64,
    pub messages: Vec<Message>,
    pub messages_truncated: bool,
    pub pinned: bool,
    pub rule_hit: String,
    pub rule_hits: Vec<RuleHit>,
    pub comment: String,
    pub rev: u64,
}

#[allow(dead_code)]
impl RingFlow {
    /// Total elapsed duration in milliseconds when finished.
    pub fn elapsed_ms(&self) -> Option<u64> {
        self.finished_at?
            .duration_since(self.started)
            .ok()
            .map(|d| d.as_millis() as u64)
    }

    /// Wire request byte count, falling back to decoded length when unavailable.
    pub fn req_bytes(&self) -> usize {
        if self.request_bytes > 0 {
            self.request_bytes as usize
        } else {
            self.request_body_len
        }
    }

    /// Wire response byte count, falling back to decoded length when unavailable.
    pub fn res_bytes(&self) -> usize {
        if self.response_bytes > 0 {
            self.response_bytes as usize
        } else {
            self.response_body_len
        }
    }
}

const MAX_ACTIVE_FLOW_WRITER_STATES: usize = 1024;

#[derive(Debug, Default)]
struct ActiveFlowWriterState {
    req_body_bytes: usize,
    res_body_bytes: usize,
    req_truncated: bool,
    res_truncated: bool,
    has_error_or_status: bool,
    has_req_bytes: bool,
    last_segment_id: u64,
}

#[derive(Debug)]
struct RingWriterState {
    epoch: u64,
    next_segment_id: u64,
    next_flow_id: u64,
    segments: VecDeque<SegmentFileMeta>,
    total_bytes: u64,
    active_file: Option<File>,
    active_flows: HashMap<u64, ActiveFlowWriterState>,
    active_flow_order: VecDeque<u64>,
}

/// Thread-safe, sequential append ring writer for non-unlinked cross-process capture logs.
#[allow(dead_code)]
pub struct RingLogSink {
    config: RingLogConfig,
    state: Mutex<RingWriterState>,
}

#[allow(dead_code)]
impl RingLogSink {
    /// Opens or recovers an existing ring capture directory and readies the tail segment.
    pub fn open(config: RingLogConfig) -> Result<Self> {
        let config = config.sanitized();
        std::fs::create_dir_all(&config.dir)
            .with_context(|| format!("创建环形日志目录 {}", config.dir.display()))?;
        let mut recovered = discover_segments(&config.dir)?;
        if recovered.is_empty() {
            let state = init_fresh_writer_state(&config)?;
            return Ok(Self {
                config,
                state: Mutex::new(state),
            });
        }
        let max_epoch = recovered.iter().map(|s| s.epoch).max().unwrap_or(1);
        for seg in recovered.iter().filter(|s| s.epoch < max_epoch) {
            let _ = std::fs::remove_file(&seg.path);
        }
        recovered.retain(|s| s.epoch == max_epoch);
        recovered.sort_by_key(|s| s.segment_id);

        let mut max_flow_id = 0_u64;
        let mut tail_valid_end = SEGMENT_HEADER_LEN;
        let seg_count = recovered.len();
        for (idx, seg) in recovered.iter_mut().enumerate() {
            let scan = scan_segment_frames(seg.epoch, &seg.path)?;
            max_flow_id = max_flow_id.max(scan.max_flow_id);
            if idx + 1 == seg_count {
                tail_valid_end = scan.valid_end;
                if scan.valid_end < seg.len {
                    let f = OpenOptions::new().write(true).open(&seg.path)?;
                    f.set_len(scan.valid_end)?;
                    f.sync_data()?;
                    seg.len = scan.valid_end;
                }
            }
        }

        let mut segments: VecDeque<SegmentFileMeta> = recovered.into_iter().collect();
        let mut total_bytes: u64 = segments.iter().map(|s| s.len).sum();
        let last_seg_id = segments.back().map_or(0, |s| s.segment_id);
        let mut next_segment_id = last_seg_id.saturating_add(1);
        let active_file = if tail_valid_end < config.segment_size {
            if let Some(tail) = segments.back() {
                let mut f = OpenOptions::new().read(true).write(true).open(&tail.path)?;
                f.seek(SeekFrom::Start(tail_valid_end))?;
                Some(f)
            } else {
                None
            }
        } else {
            let seg_id = next_segment_id;
            next_segment_id = next_segment_id.saturating_add(1);
            let (meta, file) = create_segment_file(&config.dir, max_epoch, seg_id)?;
            total_bytes = total_bytes.saturating_add(meta.len);
            segments.push_back(meta);
            Some(file)
        };

        let mut state = RingWriterState {
            epoch: max_epoch,
            next_segment_id,
            next_flow_id: max_flow_id.saturating_add(1),
            segments,
            total_bytes,
            active_file,
            active_flows: HashMap::new(),
            active_flow_order: VecDeque::new(),
        };
        evict_excess_segments(&config, &mut state);
        Ok(Self {
            config,
            state: Mutex::new(state),
        })
    }

    pub fn config(&self) -> &RingLogConfig {
        &self.config
    }

    pub fn epoch(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).epoch
    }

    pub fn segment_ids(&self) -> Vec<u64> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .segments
            .iter()
            .map(|s| s.segment_id)
            .collect()
    }

    pub fn total_bytes(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_bytes
    }

    /// Syncs the active segment file to OS storage for durability.
    pub fn flush(&self) -> Result<()> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = state.active_file.as_ref() {
            file.sync_data()?;
        }
        Ok(())
    }

    /// Advances `epoch`, writes an `EpochCleared` marker into a fresh segment,
    /// and deletes all segments from prior epochs.
    pub fn clear(&self) -> Result<u64> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let new_epoch = state.epoch.saturating_add(1);
        let seg_id = state.next_segment_id;
        state.next_segment_id = state.next_segment_id.saturating_add(1);
        let (mut meta, mut file) = create_segment_file(&self.config.dir, new_epoch, seg_id)?;
        let payload = encode_epoch_cleared(new_epoch, system_time_to_ns(crate::clock::now()));
        let frame = build_frame(RecordType::EpochCleared, 0, new_epoch, 0, &payload);
        file.write_all(&frame)?;
        meta.len = meta.len.saturating_add(frame.len() as u64);

        state.active_file = None;
        for old in state.segments.drain(..) {
            let _ = std::fs::remove_file(&old.path);
        }
        state.total_bytes = meta.len;
        state.segments.push_back(meta);
        state.active_file = Some(file);
        state.epoch = new_epoch;
        state.active_flows.clear();
        state.active_flow_order.clear();
        Ok(new_epoch)
    }

    /// Appends a [`RecordType::FlowCreated`] record and returns the assigned flow ID.
    pub fn append_flow_created(
        &self,
        flow_id: Option<u64>,
        created: &RingFlowCreated,
    ) -> Result<u64> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let id = match flow_id {
            Some(explicit) if explicit > 0 => {
                if explicit >= state.next_flow_id {
                    state.next_flow_id = explicit.saturating_add(1);
                }
                explicit
            }
            _ => {
                let id = state.next_flow_id;
                state.next_flow_id = state.next_flow_id.saturating_add(1);
                id
            }
        };
        let payload = encode_flow_created(created);
        let frame = build_frame(RecordType::FlowCreated, 0, state.epoch, id, &payload);
        write_frame_locked(&self.config, &mut state, &frame)?;
        track_active_flow(&mut state, id);
        Ok(id)
    }

    /// Appends a [`RecordType::FlowUpdated`] record for `flow_id`.
    pub fn append_flow_updated(&self, flow_id: u64, update: &RingFlowUpdate) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let tail_seg = tail_segment_id(&state);
        if let Some(active) = state.active_flows.get_mut(&flow_id) {
            active.last_segment_id = tail_seg;
            update_active_writer_state(active, update);
        }
        let payload = encode_flow_updated(update);
        let frame = build_frame(RecordType::FlowUpdated, 0, state.epoch, flow_id, &payload);
        write_frame_locked(&self.config, &mut state, &frame)?;
        if update.finished_at.is_some()
            || update
                .error
                .as_ref()
                .is_some_and(|(_, finished)| finished.is_some())
        {
            state.active_flows.remove(&flow_id);
        }
        Ok(())
    }

    /// Sets error only if neither `error` nor `status` has been recorded for `flow_id`.
    pub fn set_error_if_unset(
        &self,
        flow_id: u64,
        error: &str,
        finished_at: SystemTime,
    ) -> Result<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let unset = state
            .active_flows
            .get(&flow_id)
            .is_some_and(|active| !active.has_error_or_status);
        if !unset {
            return Ok(false);
        }
        if let Some(active) = state.active_flows.get_mut(&flow_id) {
            active.has_error_or_status = true;
        }
        let update = RingFlowUpdate {
            error: Some((error.to_string(), Some(finished_at))),
            ..Default::default()
        };
        let payload = encode_flow_updated(&update);
        let frame = build_frame(RecordType::FlowUpdated, 0, state.epoch, flow_id, &payload);
        write_frame_locked(&self.config, &mut state, &frame)?;
        state.active_flows.remove(&flow_id);
        Ok(true)
    }

    /// Returns whether non-zero request wire bytes have been recorded for active `flow_id`.
    pub fn has_request_bytes(&self, flow_id: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_flows
            .get(&flow_id)
            .is_some_and(|active| active.has_req_bytes)
    }

    /// Appends one or more [`RecordType::BodyChunk`] slices while enforcing `max_body_bytes`.
    pub fn append_body_chunk(
        &self,
        flow_id: u64,
        dir: Direction,
        wire_bytes: u64,
        data: &[u8],
        body_cap: usize,
        mark_truncated_on_overflow: bool,
    ) -> Result<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let effective_cap = body_cap.min(self.config.max_body_bytes);
        let (slice, chunk_flags) = reserve_body_slice(
            &mut state,
            flow_id,
            dir,
            wire_bytes,
            data,
            effective_cap,
            mark_truncated_on_overflow,
        );
        if wire_bytes == 0 && slice.is_empty() && (chunk_flags & CHUNK_FLAG_TRUNCATED) == 0 {
            return Ok(());
        }
        if slice.is_empty() {
            let header =
                build_body_chunk_header(state.epoch, flow_id, dir, chunk_flags, wire_bytes, &[]);
            return write_frame_slices_locked(&self.config, &mut state, &[&header]);
        }
        let max_chunk_data = max_chunk_data_for_segment(self.config.segment_size);
        let total_chunks = slice.len().div_ceil(max_chunk_data);
        for (idx, part) in slice.chunks(max_chunk_data).enumerate() {
            let w = if idx == 0 { wire_bytes } else { 0 };
            let flags = if idx + 1 == total_chunks {
                chunk_flags
            } else {
                chunk_flags & !CHUNK_FLAG_TRUNCATED
            };
            let header = build_body_chunk_header(state.epoch, flow_id, dir, flags, w, part);
            write_frame_slices_locked(&self.config, &mut state, &[&header, part])?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn active_flow_count_for_test(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_flows
            .len()
    }
}

fn tail_segment_id(state: &RingWriterState) -> u64 {
    state.segments.back().map_or(0, |s| s.segment_id)
}

fn track_active_flow(state: &mut RingWriterState, flow_id: u64) -> &mut ActiveFlowWriterState {
    let seg_id = tail_segment_id(state);
    if let std::collections::hash_map::Entry::Vacant(entry) = state.active_flows.entry(flow_id) {
        entry.insert(ActiveFlowWriterState {
            last_segment_id: seg_id,
            ..Default::default()
        });
        state.active_flow_order.push_back(flow_id);
        prune_active_flows(state, None);
    }
    let active = state
        .active_flows
        .get_mut(&flow_id)
        .expect("flow_id tracked immediately above");
    active.last_segment_id = seg_id;
    active
}

fn prune_active_flows(state: &mut RingWriterState, min_live_segment: Option<u64>) {
    if let Some(min_seg) = min_live_segment
        && state.active_flows.len() > 256
    {
        state
            .active_flows
            .retain(|_, active| active.last_segment_id >= min_seg);
    }
    while state.active_flows.len() > MAX_ACTIVE_FLOW_WRITER_STATES {
        let Some(oldest) = state.active_flow_order.pop_front() else {
            break;
        };
        state.active_flows.remove(&oldest);
    }
    if state.active_flow_order.len() > state.active_flows.len().saturating_mul(2).max(64) {
        state
            .active_flow_order
            .retain(|id| state.active_flows.contains_key(id));
    }
}

fn reserve_body_slice<'a>(
    state: &mut RingWriterState,
    flow_id: u64,
    dir: Direction,
    wire_bytes: u64,
    data: &'a [u8],
    effective_cap: usize,
    mark_truncated_on_overflow: bool,
) -> (&'a [u8], u8) {
    let entry = track_active_flow(state, flow_id);
    if wire_bytes > 0 && dir == Direction::Request {
        entry.has_req_bytes = true;
    }
    let (used, truncated) = match dir {
        Direction::Request => (&mut entry.req_body_bytes, &mut entry.req_truncated),
        Direction::Response => (&mut entry.res_body_bytes, &mut entry.res_truncated),
    };
    let no_trunc_flag = if mark_truncated_on_overflow {
        0
    } else {
        CHUNK_FLAG_NO_TRUNCATE
    };
    if effective_cap == 0 {
        return (&[], no_trunc_flag);
    }
    if *truncated || *used >= effective_cap {
        if mark_truncated_on_overflow {
            *truncated = true;
            return (&[], CHUNK_FLAG_TRUNCATED);
        }
        return (&[], CHUNK_FLAG_NO_TRUNCATE);
    }
    let room = effective_cap - *used;
    let take = room.min(data.len());
    *used = used.saturating_add(take);
    let mut flags = no_trunc_flag;
    if take < data.len() && mark_truncated_on_overflow {
        *truncated = true;
        flags |= CHUNK_FLAG_TRUNCATED;
    }
    (&data[..take], flags)
}

fn update_active_writer_state(active: &mut ActiveFlowWriterState, update: &RingFlowUpdate) {
    if update.response.is_some()
        || update
            .error
            .as_ref()
            .is_some_and(|(_, finished)| finished.is_some())
    {
        active.has_error_or_status = true;
    }
    if update.clear_response || update.clear_response_body {
        active.res_body_bytes = 0;
        active.res_truncated = false;
    }
    if let Some((_, clear_body)) = &update.request_headers
        && *clear_body
    {
        active.req_body_bytes = 0;
        active.req_truncated = false;
    }
}

fn max_chunk_data_for_segment(segment_size: u64) -> usize {
    let overhead = SEGMENT_HEADER_LEN + FRAME_HEADER_LEN as u64 + BODY_CHUNK_SUBHEADER_LEN as u64;
    let avail = segment_size.saturating_sub(overhead).max(256);
    avail.min(1024 * 1024) as usize
}

fn init_fresh_writer_state(config: &RingLogConfig) -> Result<RingWriterState> {
    let (meta, file) = create_segment_file(&config.dir, 1, 1)?;
    let total_bytes = meta.len;
    let mut segments = VecDeque::new();
    segments.push_back(meta);
    Ok(RingWriterState {
        epoch: 1,
        next_segment_id: 2,
        next_flow_id: 1,
        segments,
        total_bytes,
        active_file: Some(file),
        active_flows: HashMap::new(),
        active_flow_order: VecDeque::new(),
    })
}

fn segment_filename(epoch: u64, segment_id: u64) -> String {
    format!("seg-{epoch:016x}-{segment_id:016x}.ring")
}

fn create_segment_file(dir: &Path, epoch: u64, segment_id: u64) -> Result<(SegmentFileMeta, File)> {
    let path = dir.join(segment_filename(epoch, segment_id));
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("创建分片文件 {}", path.display()))?;
    let header = encode_segment_header(epoch, segment_id);
    file.write_all(&header)?;
    Ok((
        SegmentFileMeta {
            epoch,
            segment_id,
            path,
            len: SEGMENT_HEADER_LEN,
        },
        file,
    ))
}

#[cfg(test)]
pub(crate) fn write_all_slices_for_test<W: Write>(
    writer: &mut W,
    parts: &[&[u8]],
) -> std::io::Result<()> {
    write_all_slices(writer, parts)
}

fn write_all_slices<W: Write>(file: &mut W, parts: &[&[u8]]) -> std::io::Result<()> {
    if parts.len() == 1 {
        return file.write_all(parts[0]);
    }
    let mut idx = 0;
    let mut offset = 0;
    while idx < parts.len() {
        while idx < parts.len() && offset >= parts[idx].len() {
            idx += 1;
            offset = 0;
        }
        if idx >= parts.len() {
            break;
        }
        let mut ios = [IoSlice::new(&[]); 4];
        let count = (parts.len() - idx).min(ios.len());
        ios[0] = IoSlice::new(&parts[idx][offset..]);
        for i in 1..count {
            ios[i] = IoSlice::new(parts[idx + i]);
        }
        match file.write_vectored(&ios[..count]) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "failed to write vectored ring frame",
                ));
            }
            Ok(mut written) => {
                while written > 0 && idx < parts.len() {
                    let rem = parts[idx].len() - offset;
                    if written < rem {
                        offset += written;
                        written = 0;
                    } else {
                        written -= rem;
                        idx += 1;
                        offset = 0;
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn write_frame_locked(
    config: &RingLogConfig,
    state: &mut RingWriterState,
    frame: &[u8],
) -> Result<()> {
    write_frame_slices_locked(config, state, &[frame])
}

fn write_frame_slices_locked(
    config: &RingLogConfig,
    state: &mut RingWriterState,
    parts: &[&[u8]],
) -> Result<()> {
    let frame_len = parts.iter().map(|p| p.len() as u64).sum::<u64>();
    let need_rotate = state.segments.back().is_none_or(|seg| {
        seg.len > SEGMENT_HEADER_LEN && seg.len.saturating_add(frame_len) > config.segment_size
    });
    if need_rotate || state.active_file.is_none() {
        state.active_file = None;
        let seg_id = state.next_segment_id;
        state.next_segment_id = state.next_segment_id.saturating_add(1);
        let (meta, file) = create_segment_file(&config.dir, state.epoch, seg_id)?;
        state.total_bytes = state.total_bytes.saturating_add(meta.len);
        state.segments.push_back(meta);
        state.active_file = Some(file);
    }
    let file = state
        .active_file
        .as_mut()
        .ok_or_else(|| anyhow!("环形日志活动分片句柄缺失"))?;
    write_all_slices(file, parts)?;
    if let Some(tail) = state.segments.back_mut() {
        tail.len = tail.len.saturating_add(frame_len);
    }
    state.total_bytes = state.total_bytes.saturating_add(frame_len);
    evict_excess_segments(config, state);
    Ok(())
}

fn evict_excess_segments(config: &RingLogConfig, state: &mut RingWriterState) {
    let mut evicted = false;
    while state.segments.len() > 1 && state.total_bytes > config.max_total_size {
        let Some(old) = state.segments.pop_front() else {
            break;
        };
        state.total_bytes = state.total_bytes.saturating_sub(old.len);
        let _ = std::fs::remove_file(&old.path);
        evicted = true;
    }
    if evicted {
        let min_live = state.segments.front().map(|s| s.segment_id);
        prune_active_flows(state, min_live);
    }
}
