//! Cross-process incremental ring log reader reconstructing active single-session flows.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context, Result, anyhow};

#[cfg(not(unix))]
use super::codec::discover_segments;
use super::codec::{
    ParsedFrameHeader, SegmentFileMeta, crc32, decode_body_chunk, decode_epoch_cleared,
    decode_flow_created, decode_flow_updated, parse_frame_header, read_at,
};
#[cfg(unix)]
use super::codec::{SegmentVerifyKey, discover_segments_cached};
use super::{
    BODY_CHUNK_SUBHEADER_LEN, CHUNK_FLAG_NO_TRUNCATE, CHUNK_FLAG_TRUNCATED, FRAME_HEADER_LEN,
    RecordType, RingBodySlice, RingFlow, RingFlowUpdate, RingLogConfig, SEGMENT_HEADER_LEN,
    segment_filename,
};
use crate::session::{ConnInfo, Direction, MAX_RULE_HITS, Message, RuleHit};

/// Cross-process tailing cursor into the ring directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub struct RingCursor {
    pub epoch: u64,
    pub segment_id: u64,
    pub byte_offset: u64,
}

/// Summary returned by [`RingLogReader::poll`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub struct RingPollResult {
    pub epoch: u64,
    pub epoch_reset: bool,
    pub frames_applied: usize,
    pub updated_flow_ids: Vec<u64>,
}

/// Default maximum number of reconstructed flows retained in [`RingLogReader`] memory.
#[allow(dead_code)]
pub const DEFAULT_MAX_READER_FLOWS: usize = 4096;
const MAX_READER_PINNED_FLOWS: usize = 32;

#[cfg(unix)]
struct CachedTailFile {
    epoch: u64,
    segment_id: u64,
    ino: u64,
    file: File,
}

/// Cross-process incremental reader reconstructing active single-session flows.
#[allow(dead_code)]
pub struct RingLogReader {
    config: RingLogConfig,
    cursor: RingCursor,
    flows: HashMap<u64, RingFlow>,
    order: VecDeque<u64>,
    flow_last_seg: HashMap<u64, u64>,
    #[cfg(unix)]
    verified_segments: HashMap<(u64, u64), SegmentVerifyKey>,
    #[cfg(unix)]
    tail_file: Option<CachedTailFile>,
    #[cfg(unix)]
    known_min_seg_id: Option<u64>,
    pruned_ids: Vec<u64>,
    max_flows: usize,
    rev: u64,
}

#[allow(dead_code)]
impl RingLogReader {
    /// Creates a reader positioned at the beginning of the directory's active epoch.
    pub fn open(config: RingLogConfig) -> Result<Self> {
        let config = config.sanitized();
        Ok(Self {
            config,
            cursor: RingCursor::default(),
            flows: HashMap::new(),
            order: VecDeque::new(),
            flow_last_seg: HashMap::new(),
            #[cfg(unix)]
            verified_segments: HashMap::new(),
            #[cfg(unix)]
            tail_file: None,
            #[cfg(unix)]
            known_min_seg_id: None,
            pruned_ids: Vec::new(),
            max_flows: DEFAULT_MAX_READER_FLOWS,
            rev: 0,
        })
    }

    /// Creates a reader resuming from an explicit `(epoch, segment_id, byte_offset)` cursor.
    pub fn with_cursor(config: RingLogConfig, cursor: RingCursor) -> Self {
        Self {
            config: config.sanitized(),
            cursor,
            flows: HashMap::new(),
            order: VecDeque::new(),
            flow_last_seg: HashMap::new(),
            #[cfg(unix)]
            verified_segments: HashMap::new(),
            #[cfg(unix)]
            tail_file: None,
            #[cfg(unix)]
            known_min_seg_id: None,
            pruned_ids: Vec::new(),
            max_flows: DEFAULT_MAX_READER_FLOWS,
            rev: 0,
        }
    }

    /// Overrides the maximum in-memory reconstructed flow retention cap.
    pub fn with_max_flows(mut self, max_flows: usize) -> Self {
        self.max_flows = max_flows.max(1);
        self
    }

    /// Drains flow IDs pruned by retention caps during prior [`Self::poll`] calls.
    pub fn take_pruned_ids(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.pruned_ids)
    }

    pub fn cursor(&self) -> RingCursor {
        self.cursor
    }

    pub fn epoch(&self) -> u64 {
        self.cursor.epoch
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn flow_ids(&self) -> Vec<u64> {
        self.order.iter().copied().collect()
    }

    pub fn get(&self, id: u64) -> Option<&RingFlow> {
        self.flows.get(&id)
    }

    /// Returns reconstructed flows in arrival order. Bodies over `inline_body_threshold`
    /// can be loaded on demand with [`Self::hydrated`] or [`Self::read_body`].
    pub fn flows(&self) -> Vec<&RingFlow> {
        self.order
            .iter()
            .filter_map(|id| self.flows.get(id))
            .collect()
    }

    /// Polls the ring directory for newly appended frames, handling segment rotation,
    /// wrap-around gaps, epoch clears, and truncated/corrupted tails gracefully.
    pub fn poll(&mut self) -> Result<RingPollResult> {
        if !self.config.dir.exists() {
            return Ok(RingPollResult {
                epoch: self.cursor.epoch,
                ..Default::default()
            });
        }

        #[cfg(unix)]
        if let Some(fast) = self.try_poll_tail_fast()? {
            self.prune_evicted_flows(self.known_min_seg_id);
            return Ok(fast);
        }

        #[cfg(unix)]
        let mut segs = discover_segments_cached(&self.config.dir, &mut self.verified_segments)?;
        #[cfg(not(unix))]
        let mut segs = discover_segments(&self.config.dir)?;
        if segs.is_empty() {
            return Ok(RingPollResult {
                epoch: self.cursor.epoch,
                ..Default::default()
            });
        }
        let latest_epoch = segs.iter().map(|s| s.epoch).max().unwrap_or(0);
        segs.retain(|s| s.epoch == latest_epoch);
        segs.sort_by_key(|s| s.segment_id);
        let min_surviving_seg_id = segs.first().map(|s| s.segment_id);
        #[cfg(unix)]
        {
            self.known_min_seg_id = min_surviving_seg_id;
        }

        let mut result = RingPollResult {
            epoch: latest_epoch,
            ..Default::default()
        };
        if self.cursor.epoch == 0 {
            self.cursor.epoch = latest_epoch;
            if let Some(first) = segs.first() {
                self.cursor.segment_id = first.segment_id;
                self.cursor.byte_offset = SEGMENT_HEADER_LEN;
            }
        } else if latest_epoch > self.cursor.epoch {
            self.reset_for_epoch(latest_epoch, segs.first().map_or(0, |s| s.segment_id));
            result.epoch_reset = true;
        }

        let start_idx = self.locate_start_segment(&segs);
        let mut updated_set = HashSet::new();
        for idx in start_idx..segs.len() {
            let seg = &segs[idx];
            let is_last = idx + 1 == segs.len();
            let start_off = if seg.segment_id == self.cursor.segment_id {
                self.cursor.byte_offset.max(SEGMENT_HEADER_LEN)
            } else {
                SEGMENT_HEADER_LEN
            };
            let end_off = self.read_segment_from(seg, start_off, &mut result, &mut updated_set)?;
            if is_last {
                self.cursor.segment_id = seg.segment_id;
                self.cursor.byte_offset = end_off;
            } else if let Some(next_seg) = segs.get(idx + 1) {
                self.cursor.segment_id = next_seg.segment_id;
                self.cursor.byte_offset = SEGMENT_HEADER_LEN;
            }
        }
        result.epoch = self.cursor.epoch;
        self.prune_evicted_flows(min_surviving_seg_id);
        Ok(result)
    }

    #[cfg(unix)]
    fn try_poll_tail_fast(&mut self) -> Result<Option<RingPollResult>> {
        if self.cursor.epoch == 0 || self.cursor.segment_id == 0 {
            return Ok(None);
        }
        let tail_path = self
            .config
            .dir
            .join(segment_filename(self.cursor.epoch, self.cursor.segment_id));
        let Ok(tail_meta) = std::fs::metadata(&tail_path) else {
            return Ok(None);
        };
        let next_path = self.config.dir.join(segment_filename(
            self.cursor.epoch,
            self.cursor.segment_id + 1,
        ));
        if std::fs::metadata(&next_path).is_ok() {
            return Ok(None);
        }
        let tail_len = tail_meta.len();
        if tail_len < self.cursor.byte_offset {
            return Ok(None);
        }
        if tail_len == self.cursor.byte_offset {
            return Ok(Some(RingPollResult {
                epoch: self.cursor.epoch,
                ..Default::default()
            }));
        }
        let seg = SegmentFileMeta {
            epoch: self.cursor.epoch,
            segment_id: self.cursor.segment_id,
            path: tail_path,
            len: tail_len,
        };
        let start_off = self
            .cursor
            .byte_offset
            .max(SEGMENT_HEADER_LEN)
            .min(tail_len);
        let mut result = RingPollResult {
            epoch: self.cursor.epoch,
            ..Default::default()
        };
        let mut updated_set = HashSet::new();
        let end_off = self.read_segment_from(&seg, start_off, &mut result, &mut updated_set)?;
        self.cursor.byte_offset = end_off;
        result.epoch = self.cursor.epoch;
        Ok(Some(result))
    }

    /// Reads the complete body bytes for `(id, direction)`, hydrating from ring segment
    /// slices via positional reads when the body exceeded `inline_body_threshold`.
    pub fn read_body(&self, id: u64, direction: Direction) -> Result<Vec<u8>> {
        let flow = self
            .flows
            .get(&id)
            .ok_or_else(|| anyhow!("环形日志中找不到 flow {id}"))?;
        let (inline, spilled, slices, expected_len) = match direction {
            Direction::Request => (
                &flow.request_body,
                flow.request_spilled,
                &flow.request_slices,
                flow.request_body_len,
            ),
            Direction::Response => (
                &flow.response_body,
                flow.response_spilled,
                &flow.response_slices,
                flow.response_body_len,
            ),
        };
        if !spilled {
            return Ok(inline.clone());
        }
        self.read_slices(slices, expected_len)
    }

    /// Clones flow `id` with any spilled bodies hydrated from ring segment files.
    /// Sets `request_expired` / `response_expired` if an older segment was evicted.
    pub fn hydrated(&self, id: u64) -> Option<RingFlow> {
        let mut flow = self.flows.get(&id)?.clone();
        if flow.request_spilled {
            match self.read_slices(&flow.request_slices, flow.request_body_len) {
                Ok(bytes) => flow.request_body = bytes,
                Err(_) => flow.request_expired = Some(flow.request_body_len),
            }
        }
        if flow.response_spilled {
            match self.read_slices(&flow.response_slices, flow.response_body_len) {
                Ok(bytes) => flow.response_body = bytes,
                Err(_) => flow.response_expired = Some(flow.response_body_len),
            }
        }
        Some(flow)
    }

    fn reset_for_epoch(&mut self, new_epoch: u64, first_seg_id: u64) {
        self.flows.clear();
        self.order.clear();
        self.flow_last_seg.clear();
        #[cfg(unix)]
        {
            self.tail_file = None;
        }
        self.pruned_ids.clear();
        self.rev = self.rev.saturating_add(1);
        self.cursor = RingCursor {
            epoch: new_epoch,
            segment_id: first_seg_id,
            byte_offset: SEGMENT_HEADER_LEN,
        };
    }

    fn prune_evicted_flows(&mut self, min_surviving_seg_id: Option<u64>) {
        if self.flows.len() <= self.max_flows {
            return;
        }
        let mut excess = self.flows.len() - self.max_flows;
        let mut doomed = HashSet::new();
        if let Some(min_seg) = min_surviving_seg_id {
            for &id in &self.order {
                if excess == 0 {
                    break;
                }
                let unpinned = self.flows.get(&id).is_some_and(|f| !f.pinned);
                let rotated = self.flow_last_seg.get(&id).copied().unwrap_or(0) < min_seg;
                if unpinned && rotated && doomed.insert(id) {
                    excess -= 1;
                }
            }
        }
        if excess > 0 {
            for &id in &self.order {
                if excess == 0 {
                    break;
                }
                let unpinned = self.flows.get(&id).is_some_and(|f| !f.pinned);
                if unpinned && doomed.insert(id) {
                    excess -= 1;
                }
            }
        }
        if excess > 0 {
            let mut pinned_kept = 0usize;
            for &id in self.order.iter().rev() {
                if self.flows.get(&id).is_some_and(|f| f.pinned) && !doomed.contains(&id) {
                    if pinned_kept < MAX_READER_PINNED_FLOWS.min(self.max_flows) {
                        pinned_kept += 1;
                    } else if doomed.insert(id) {
                        excess = excess.saturating_sub(1);
                    }
                }
            }
        }
        if excess > 0 {
            for &id in &self.order {
                if excess == 0 {
                    break;
                }
                if doomed.insert(id) {
                    excess -= 1;
                }
            }
        }
        if doomed.is_empty() {
            return;
        }
        for &id in &self.order {
            if doomed.contains(&id) {
                self.flows.remove(&id);
                self.flow_last_seg.remove(&id);
                self.pruned_ids.push(id);
            }
        }
        self.order.retain(|id| !doomed.contains(id));
    }

    fn locate_start_segment(&mut self, segs: &[SegmentFileMeta]) -> usize {
        if let Some(pos) = segs
            .iter()
            .position(|s| s.segment_id == self.cursor.segment_id)
        {
            return pos;
        }
        if let Some(first) = segs.first()
            && self.cursor.segment_id < first.segment_id
        {
            self.cursor.segment_id = first.segment_id;
            self.cursor.byte_offset = SEGMENT_HEADER_LEN;
            return 0;
        }
        segs.iter()
            .position(|s| s.segment_id > self.cursor.segment_id)
            .unwrap_or(segs.len())
    }

    #[cfg(unix)]
    fn take_or_open_segment_file(&mut self, seg: &SegmentFileMeta) -> Result<CachedTailFile> {
        if let Some(cached) = self.tail_file.take()
            && cached.epoch == seg.epoch
            && cached.segment_id == seg.segment_id
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(path_meta) = std::fs::metadata(&seg.path)
                && path_meta.ino() == cached.ino
            {
                return Ok(cached);
            }
        }
        let file = File::open(&seg.path)?;
        let ino = {
            use std::os::unix::fs::MetadataExt;
            file.metadata()?.ino()
        };
        Ok(CachedTailFile {
            epoch: seg.epoch,
            segment_id: seg.segment_id,
            ino,
            file,
        })
    }

    fn read_segment_from(
        &mut self,
        seg: &SegmentFileMeta,
        start_off: u64,
        result: &mut RingPollResult,
        updated_set: &mut HashSet<u64>,
    ) -> Result<u64> {
        #[cfg(unix)]
        {
            let mut cached = self.take_or_open_segment_file(seg)?;
            let pos =
                self.read_frames_from_file(&mut cached.file, seg, start_off, result, updated_set)?;
            self.tail_file = Some(cached);
            Ok(pos)
        }
        #[cfg(not(unix))]
        {
            let mut file = File::open(&seg.path)?;
            self.read_frames_from_file(&mut file, seg, start_off, result, updated_set)
        }
    }

    fn read_frames_from_file(
        &mut self,
        file: &mut File,
        seg: &SegmentFileMeta,
        start_off: u64,
        result: &mut RingPollResult,
        updated_set: &mut HashSet<u64>,
    ) -> Result<u64> {
        let file_len = file.metadata()?.len();
        let mut pos = start_off.min(file_len);
        if pos >= file_len {
            return Ok(pos);
        }
        file.seek(SeekFrom::Start(pos))?;
        let mut payload = Vec::new();

        while pos.saturating_add(FRAME_HEADER_LEN as u64) <= file_len {
            let mut hdr = [0u8; FRAME_HEADER_LEN];
            if file.read_exact(&mut hdr).is_err() {
                break;
            }
            let Some(parsed) = parse_frame_header(&hdr) else {
                break;
            };
            if parsed.epoch != seg.epoch {
                break;
            }
            let total_frame_len = FRAME_HEADER_LEN as u64 + u64::from(parsed.payload_len);
            if pos.saturating_add(total_frame_len) > file_len {
                break;
            }
            payload.resize(parsed.payload_len as usize, 0);
            if file.read_exact(&mut payload).is_err() {
                break;
            }
            if crc32(&[&hdr[..28], &payload]) != parsed.checksum {
                break;
            }
            let frame_start = pos;
            pos = pos.saturating_add(total_frame_len);
            self.apply_frame(
                seg.segment_id,
                frame_start,
                &parsed,
                &payload,
                result,
                updated_set,
            );
        }
        Ok(pos)
    }

    fn apply_frame(
        &mut self,
        segment_id: u64,
        frame_start: u64,
        hdr: &ParsedFrameHeader,
        payload: &[u8],
        result: &mut RingPollResult,
        updated_set: &mut HashSet<u64>,
    ) {
        match hdr.record_type {
            RecordType::EpochCleared => {
                self.apply_epoch_cleared(payload, result, updated_set);
            }
            RecordType::FlowCreated => {
                self.apply_flow_created(segment_id, hdr, payload, result, updated_set);
            }
            RecordType::FlowUpdated => {
                if let Some(update) = decode_flow_updated(payload)
                    && let Some(flow) = self.flows.get_mut(&hdr.flow_id)
                {
                    self.rev = self.rev.saturating_add(1);
                    apply_flow_update(flow, update, self.rev);
                    self.flow_last_seg.insert(hdr.flow_id, segment_id);
                    record_updated(hdr.flow_id, result, updated_set);
                    result.frames_applied += 1;
                }
            }
            RecordType::BodyChunk => {
                if let Some((dir, flags, wire_bytes, data)) = decode_body_chunk(payload)
                    && let Some(flow) = self.flows.get_mut(&hdr.flow_id)
                {
                    self.rev = self.rev.saturating_add(1);
                    flow.rev = self.rev;
                    self.flow_last_seg.insert(hdr.flow_id, segment_id);
                    let meta = BodyChunkMeta {
                        dir,
                        flags,
                        wire_bytes,
                        slice: RingBodySlice {
                            epoch: hdr.epoch,
                            segment_id,
                            offset: frame_start
                                + FRAME_HEADER_LEN as u64
                                + BODY_CHUNK_SUBHEADER_LEN as u64,
                            len: data.len() as u32,
                        },
                    };
                    apply_body_chunk(flow, meta, data, self.config.inline_body_threshold);
                    record_updated(hdr.flow_id, result, updated_set);
                    result.frames_applied += 1;
                }
            }
        }
    }

    fn apply_epoch_cleared(
        &mut self,
        payload: &[u8],
        result: &mut RingPollResult,
        updated_set: &mut HashSet<u64>,
    ) {
        if let Some((new_epoch, _)) = decode_epoch_cleared(payload)
            && new_epoch > self.cursor.epoch
        {
            let had_flows = !self.flows.is_empty();
            self.flows.clear();
            self.order.clear();
            self.flow_last_seg.clear();
            self.pruned_ids.clear();
            updated_set.clear();
            result.updated_flow_ids.clear();
            self.cursor.epoch = new_epoch;
            if had_flows {
                result.epoch_reset = true;
            }
            self.rev = self.rev.saturating_add(1);
        }
        result.frames_applied += 1;
    }

    fn apply_flow_created(
        &mut self,
        segment_id: u64,
        hdr: &ParsedFrameHeader,
        payload: &[u8],
        result: &mut RingPollResult,
        updated_set: &mut HashSet<u64>,
    ) {
        let Some(created) = decode_flow_created(payload) else {
            return;
        };
        self.rev = self.rev.saturating_add(1);
        let flow = RingFlow {
            id: hdr.flow_id,
            epoch: hdr.epoch,
            protocol: created.protocol,
            method: created.method,
            host: created.host,
            path: created.path,
            url: created.url,
            client_ip: created.client_ip,
            conn_info: ConnInfo::default(),
            status: None,
            error: None,
            request_headers: created.request_headers,
            response_headers: Vec::new(),
            response_trailers: Vec::new(),
            request_body: Vec::new(),
            response_body: Vec::new(),
            request_slices: Vec::new(),
            response_slices: Vec::new(),
            request_body_len: 0,
            response_body_len: 0,
            request_spilled: false,
            response_spilled: false,
            request_expired: None,
            response_expired: None,
            request_truncated: false,
            response_truncated: false,
            request_encoding_error: None,
            response_encoding_error: None,
            started: created.started,
            response_at: None,
            finished_at: None,
            request_bytes: 0,
            response_bytes: 0,
            messages: Vec::new(),
            messages_truncated: false,
            pinned: false,
            rule_hit: String::new(),
            rule_hits: Vec::new(),
            comment: String::new(),
            rev: self.rev,
        };
        if self.flows.insert(hdr.flow_id, flow).is_none() {
            self.order.push_back(hdr.flow_id);
        }
        self.flow_last_seg.insert(hdr.flow_id, segment_id);
        record_updated(hdr.flow_id, result, updated_set);
        result.frames_applied += 1;
    }

    fn read_slices(&self, slices: &[RingBodySlice], expected_len: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(expected_len);
        let mut cached: Option<(u64, u64, File)> = None;
        for slice in slices {
            if slice.len == 0 {
                continue;
            }
            let need_open = !matches!(
                cached,
                Some((ep, seg, _)) if ep == slice.epoch && seg == slice.segment_id
            );
            if need_open {
                let path = self
                    .config
                    .dir
                    .join(segment_filename(slice.epoch, slice.segment_id));
                let file = File::open(&path)
                    .with_context(|| format!("读取环形日志正文分片失败 {}", path.display()))?;
                cached = Some((slice.epoch, slice.segment_id, file));
            }
            let (_, _, file) = cached.as_ref().expect("opened segment");
            let mut buf = vec![0u8; slice.len as usize];
            read_at(file, &mut buf, slice.offset)?;
            out.extend_from_slice(&buf);
        }
        Ok(out)
    }
}

fn record_updated(flow_id: u64, result: &mut RingPollResult, seen: &mut HashSet<u64>) {
    if seen.insert(flow_id) {
        result.updated_flow_ids.push(flow_id);
    }
}

fn apply_flow_update(flow: &mut RingFlow, mut update: RingFlowUpdate, rev: u64) {
    flow.rev = rev;
    apply_flow_meta_update(flow, &mut update);
    apply_flow_body_and_notes_update(flow, update);
}

fn apply_flow_meta_update(flow: &mut RingFlow, update: &mut RingFlowUpdate) {
    if let Some(proto) = update.protocol.take() {
        flow.protocol = proto;
    }
    if let Some(method) = update.method.take() {
        flow.method = method;
    }
    if let Some((host, path, url)) = update.target.take() {
        flow.host = host;
        flow.path = path;
        flow.url = url;
    }
    if let Some(ip) = update.client_ip.take() {
        flow.client_ip = ip;
    }
    if let Some((hit, mut details)) = update.rule_hits_set.take() {
        details.truncate(MAX_RULE_HITS);
        flow.rule_hit = hit;
        flow.rule_hits = details;
    }
    if let Some(info) = update.conn_info.take() {
        if !info.client_cert.is_empty() {
            append_rule_hit_to_flow(
                flow,
                RuleHit {
                    group_name: None,
                    line_no: 0,
                    verb: "client-cert".to_string(),
                },
            );
        }
        flow.conn_info = info;
    }
    if let Some(hit) = update.rule_hit_append.take() {
        append_rule_hit_to_flow(flow, hit);
    }
}

fn apply_flow_body_and_notes_update(flow: &mut RingFlow, update: RingFlowUpdate) {
    if update.clear_response {
        flow.status = None;
        flow.response_at = None;
        flow.response_headers.clear();
        flow.response_trailers.clear();
        clear_response_body_state(flow);
        flow.response_encoding_error = None;
        flow.response_bytes = 0;
    }
    if let Some(resp) = update.response {
        flow.status = Some(resp.status);
        if flow.response_at.is_none() {
            flow.response_at = Some(resp.response_at);
        }
        flow.response_headers = resp.headers;
        if let Some(proto) = resp.protocol {
            flow.protocol = proto;
        }
    }
    if let Some((err, finished)) = update.error {
        flow.error = Some(err);
        if flow.finished_at.is_none()
            && let Some(at) = finished
        {
            flow.finished_at = Some(at);
        }
    }
    if let Some(at) = update.finished_at
        && flow.finished_at.is_none()
    {
        flow.finished_at = Some(at);
    }
    if let Some(comment) = update.comment {
        flow.comment = comment;
    }
    if let Some(note) = update.comment_append
        && !note.is_empty()
        && !flow.comment.contains(&note)
    {
        if flow.comment.is_empty() {
            flow.comment = note;
        } else {
            flow.comment.push(' ');
            flow.comment.push_str(&note);
        }
    }
    if let Some(pinned) = update.pinned {
        flow.pinned = pinned;
    }
    if let Some((headers, clear_body)) = update.request_headers {
        flow.request_headers = headers;
        if clear_body {
            flow.request_body.clear();
            flow.request_slices.clear();
            flow.request_body_len = 0;
            flow.request_spilled = false;
            flow.request_expired = None;
            flow.request_truncated = false;
        }
    }
    if update.clear_response_body {
        clear_response_body_state(flow);
    }
    if let Some((dir, err)) = update.encoding_error {
        match dir {
            Direction::Request => flow.request_encoding_error = Some(err),
            Direction::Response => flow.response_encoding_error = Some(err),
        }
    }
    if let Some((dir, kind, text)) = update.message {
        push_message_bounded(flow, dir, kind, text);
    }
    if let Some((dir, trunc)) = update.truncated {
        match dir {
            Direction::Request => flow.request_truncated = trunc,
            Direction::Response => flow.response_truncated = trunc,
        }
    }
    if let Some(trailers) = update.response_trailers {
        flow.response_trailers = trailers;
    }
}

fn clear_response_body_state(flow: &mut RingFlow) {
    flow.response_body.clear();
    flow.response_slices.clear();
    flow.response_body_len = 0;
    flow.response_spilled = false;
    flow.response_expired = None;
    flow.response_truncated = false;
}

fn append_rule_hit_to_flow(flow: &mut RingFlow, rule_hit: RuleHit) {
    if !rule_hit.verb.is_empty()
        && !flow
            .rule_hit
            .split_whitespace()
            .any(|token| token == rule_hit.verb)
    {
        if flow.rule_hit.is_empty() {
            flow.rule_hit = rule_hit.verb.clone();
        } else {
            flow.rule_hit.push(' ');
            flow.rule_hit.push_str(&rule_hit.verb);
        }
    }
    if !flow.rule_hits.contains(&rule_hit) && flow.rule_hits.len() < MAX_RULE_HITS {
        flow.rule_hits.push(rule_hit);
    }
}

fn push_message_bounded(flow: &mut RingFlow, direction: Direction, kind: String, mut text: String) {
    const COUNT_CAP: usize = 200;
    const BYTE_CAP: usize = 256 * 1024;
    if flow.messages_truncated || flow.messages.len() >= COUNT_CAP {
        flow.messages_truncated = true;
        return;
    }
    let used: usize = flow.messages.iter().map(|m| m.text.len()).sum();
    if used >= BYTE_CAP {
        flow.messages_truncated = true;
        return;
    }
    let room = BYTE_CAP - used;
    if text.len() > room {
        let end = text.floor_char_boundary(room);
        text.truncate(end);
        flow.messages_truncated = true;
    }
    flow.messages.push(Message {
        direction,
        kind,
        text,
    });
}

struct BodyChunkMeta {
    dir: Direction,
    flags: u8,
    wire_bytes: u64,
    slice: RingBodySlice,
}

fn apply_body_chunk(
    flow: &mut RingFlow,
    meta: BodyChunkMeta,
    data: &[u8],
    inline_threshold: usize,
) {
    let (wire_slot, inline_buf, slices, body_len, spilled, truncated) = match meta.dir {
        Direction::Request => (
            &mut flow.request_bytes,
            &mut flow.request_body,
            &mut flow.request_slices,
            &mut flow.request_body_len,
            &mut flow.request_spilled,
            &mut flow.request_truncated,
        ),
        Direction::Response => (
            &mut flow.response_bytes,
            &mut flow.response_body,
            &mut flow.response_slices,
            &mut flow.response_body_len,
            &mut flow.response_spilled,
            &mut flow.response_truncated,
        ),
    };
    *wire_slot = wire_slot.saturating_add(meta.wire_bytes);
    if (meta.flags & CHUNK_FLAG_TRUNCATED) != 0 && (meta.flags & CHUNK_FLAG_NO_TRUNCATE) == 0 {
        *truncated = true;
    }
    if data.is_empty() {
        return;
    }
    slices.push(meta.slice);
    *body_len = body_len.saturating_add(data.len());
    if !*spilled {
        if *body_len <= inline_threshold {
            inline_buf.extend_from_slice(data);
        } else {
            *inline_buf = Vec::new();
            *spilled = true;
        }
    }
}
