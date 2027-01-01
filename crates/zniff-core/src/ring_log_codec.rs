//! Binary segment header, record frame framing, CRC32 checksums, and serialization codec
//! for the cross-process ring capture log.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;

use crate::ring_log::{
    BODY_CHUNK_SUBHEADER_LEN, FRAME_HEADER_LEN, FRAME_MAGIC, FRAME_VERSION, MAX_FRAME_PAYLOAD,
    RecordType, RingFlowCreated, RingFlowUpdate, RingResponseHead, SEGMENT_HEADER_LEN,
    SEGMENT_MAGIC, SEGMENT_VERSION,
};
use crate::session::{ConnInfo, Direction, MAX_RULE_HITS, Protocol, RuleHit};

pub(super) const BIT_PROTOCOL: u32 = 1 << 0;
pub(super) const BIT_METHOD: u32 = 1 << 1;
pub(super) const BIT_TARGET: u32 = 1 << 2;
pub(super) const BIT_CLIENT_IP: u32 = 1 << 3;
pub(super) const BIT_CONN_INFO: u32 = 1 << 4;
pub(super) const BIT_RESPONSE: u32 = 1 << 5;
pub(super) const BIT_CLEAR_RESPONSE: u32 = 1 << 6;
pub(super) const BIT_ERROR: u32 = 1 << 7;
pub(super) const BIT_FINISHED: u32 = 1 << 8;
pub(super) const BIT_RULE_HITS_SET: u32 = 1 << 9;
pub(super) const BIT_RULE_HIT_APPEND: u32 = 1 << 10;
pub(super) const BIT_COMMENT: u32 = 1 << 11;
pub(super) const BIT_COMMENT_APPEND: u32 = 1 << 12;
pub(super) const BIT_PINNED: u32 = 1 << 13;
pub(super) const BIT_REQUEST_HEADERS: u32 = 1 << 14;
pub(super) const BIT_RESPONSE_BODY_RESET: u32 = 1 << 15;
pub(super) const BIT_ENCODING_ERROR: u32 = 1 << 16;
pub(super) const BIT_MESSAGE: u32 = 1 << 17;
pub(super) const BIT_TRUNCATED: u32 = 1 << 18;
pub(super) const BIT_RESPONSE_TRAILERS: u32 = 1 << 19;

#[derive(Debug, Clone, Copy)]
pub(super) struct ParsedFrameHeader {
    pub(super) record_type: RecordType,
    pub(super) _flags: u16,
    pub(super) epoch: u64,
    pub(super) flow_id: u64,
    pub(super) payload_len: u32,
    pub(super) checksum: u32,
}

pub(super) fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = flate2::Crc::new();
    for part in parts {
        crc.update(part);
    }
    crc.sum()
}

pub(super) fn encode_segment_header(epoch: u64, segment_id: u64) -> [u8; 32] {
    let mut buf = [0u8; 32];
    buf[0..8].copy_from_slice(&SEGMENT_MAGIC);
    buf[8..10].copy_from_slice(&SEGMENT_VERSION.to_le_bytes());
    buf[10..12].copy_from_slice(&0_u16.to_le_bytes());
    buf[16..24].copy_from_slice(&epoch.to_le_bytes());
    buf[24..32].copy_from_slice(&segment_id.to_le_bytes());
    let sum = crc32(&[&buf[0..12], &buf[16..32]]);
    buf[12..16].copy_from_slice(&sum.to_le_bytes());
    buf
}

pub(super) fn decode_segment_header(buf: &[u8; 32]) -> Option<(u64, u64)> {
    if buf[0..8] != SEGMENT_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([buf[8], buf[9]]);
    if version != SEGMENT_VERSION {
        return None;
    }
    let stored_crc = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let actual_crc = crc32(&[&buf[0..12], &buf[16..32]]);
    if stored_crc != actual_crc {
        return None;
    }
    let epoch = u64::from_le_bytes(buf[16..24].try_into().ok()?);
    let segment_id = u64::from_le_bytes(buf[24..32].try_into().ok()?);
    Some((epoch, segment_id))
}

pub(super) fn build_frame(
    record_type: RecordType,
    flags: u16,
    epoch: u64,
    flow_id: u64,
    payload: &[u8],
) -> Vec<u8> {
    let payload_len = payload.len() as u32;
    let mut out = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
    out.extend_from_slice(&FRAME_MAGIC);
    out.push(FRAME_VERSION);
    out.push(record_type as u8);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&epoch.to_le_bytes());
    out.extend_from_slice(&flow_id.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    let sum = crc32(&[&out[..28], payload]);
    out.extend_from_slice(&sum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub(super) const BODY_CHUNK_HEADER_LEN: usize = FRAME_HEADER_LEN + BODY_CHUNK_SUBHEADER_LEN;

pub(super) fn build_body_chunk_header(
    epoch: u64,
    flow_id: u64,
    dir: Direction,
    chunk_flags: u8,
    wire_bytes: u64,
    data: &[u8],
) -> [u8; BODY_CHUNK_HEADER_LEN] {
    let payload_len = (BODY_CHUNK_SUBHEADER_LEN + data.len()) as u32;
    let mut out = [0u8; BODY_CHUNK_HEADER_LEN];
    out[0..4].copy_from_slice(&FRAME_MAGIC);
    out[4] = FRAME_VERSION;
    out[5] = RecordType::BodyChunk as u8;
    out[6..8].copy_from_slice(&0_u16.to_le_bytes());
    out[8..16].copy_from_slice(&epoch.to_le_bytes());
    out[16..24].copy_from_slice(&flow_id.to_le_bytes());
    out[24..28].copy_from_slice(&payload_len.to_le_bytes());

    let sub = &mut out[FRAME_HEADER_LEN..BODY_CHUNK_HEADER_LEN];
    sub[0] = dir_to_u8(dir);
    sub[1] = chunk_flags;
    sub[4..12].copy_from_slice(&wire_bytes.to_le_bytes());
    sub[12..16].copy_from_slice(&(data.len() as u32).to_le_bytes());

    let sum = crc32(&[
        &out[..28],
        &out[FRAME_HEADER_LEN..BODY_CHUNK_HEADER_LEN],
        data,
    ]);
    out[28..32].copy_from_slice(&sum.to_le_bytes());
    out
}

pub(super) fn parse_frame_header(buf: &[u8; FRAME_HEADER_LEN]) -> Option<ParsedFrameHeader> {
    if buf[0..4] != FRAME_MAGIC || buf[4] != FRAME_VERSION {
        return None;
    }
    let record_type = RecordType::from_u8(buf[5])?;
    let flags = u16::from_le_bytes([buf[6], buf[7]]);
    let epoch = u64::from_le_bytes(buf[8..16].try_into().ok()?);
    let flow_id = u64::from_le_bytes(buf[16..24].try_into().ok()?);
    let payload_len = u32::from_le_bytes(buf[24..28].try_into().ok()?);
    if payload_len as usize > MAX_FRAME_PAYLOAD {
        return None;
    }
    let checksum = u32::from_le_bytes(buf[28..32].try_into().ok()?);
    Some(ParsedFrameHeader {
        record_type,
        _flags: flags,
        epoch,
        flow_id,
        payload_len,
        checksum,
    })
}

pub(super) fn system_time_to_ns(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos().min(u128::from(u64::MAX)) as u64)
}

pub(super) fn ns_to_system_time(ns: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(ns)
}

fn protocol_to_u8(p: Protocol) -> u8 {
    match p {
        Protocol::Http11 => 0,
        Protocol::Http2 => 1,
        Protocol::WebSocket => 2,
        Protocol::Tunnel => 3,
        Protocol::Marker => 4,
    }
}

fn u8_to_protocol(v: u8) -> Option<Protocol> {
    match v {
        0 => Some(Protocol::Http11),
        1 => Some(Protocol::Http2),
        2 => Some(Protocol::WebSocket),
        3 => Some(Protocol::Tunnel),
        4 => Some(Protocol::Marker),
        _ => None,
    }
}

fn dir_to_u8(dir: Direction) -> u8 {
    match dir {
        Direction::Request => 0,
        Direction::Response => 1,
    }
}

fn u8_to_dir(v: u8) -> Option<Direction> {
    match v {
        0 => Some(Direction::Request),
        1 => Some(Direction::Response),
        _ => None,
    }
}

struct BinWriter(Vec<u8>);

impl BinWriter {
    fn new() -> Self {
        Self(Vec::with_capacity(128))
    }

    fn write_u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn write_u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn write_bool(&mut self, v: bool) {
        self.write_u8(u8::from(v));
    }

    fn write_str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        self.write_u32(bytes.len() as u32);
        self.0.extend_from_slice(bytes);
    }

    fn write_opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(text) => {
                self.write_u8(1);
                self.write_str(text);
            }
            None => self.write_u8(0),
        }
    }

    fn write_opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(num) => {
                self.write_u8(1);
                self.write_u64(num);
            }
            None => self.write_u8(0),
        }
    }

    fn write_headers(&mut self, headers: &[(String, String)]) {
        self.write_u32(headers.len() as u32);
        for (name, value) in headers {
            self.write_str(name);
            self.write_str(value);
        }
    }

    fn write_conn_info(&mut self, info: &ConnInfo) {
        self.write_opt_u64(info.dns_ms);
        self.write_opt_u64(info.tcp_ms);
        self.write_opt_u64(info.tls_ms);
        self.write_bool(info.reused);
        self.write_str(&info.server_addr);
        self.write_str(&info.tls_version);
        self.write_str(&info.client_cert);
        self.write_bool(info.dialed_before_start);
    }

    fn write_rule_hit(&mut self, hit: &RuleHit) {
        self.write_opt_str(hit.group_name.as_deref());
        self.write_u32(hit.line_no as u32);
        self.write_str(&hit.verb);
    }
}

struct BinReader<'a>(&'a [u8]);

impl<'a> BinReader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Some(head)
    }

    fn read_u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn read_u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Option<u32> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Option<u64> {
        let b = self.take(8)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    }

    fn read_bool(&mut self) -> Option<bool> {
        Some(self.read_u8()? != 0)
    }

    fn read_str(&mut self) -> Option<String> {
        let len = self.read_u32()? as usize;
        let bytes = self.take(len)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_opt_str(&mut self) -> Option<Option<String>> {
        match self.read_u8()? {
            0 => Some(None),
            1 => Some(Some(self.read_str()?)),
            _ => None,
        }
    }

    fn read_opt_u64(&mut self) -> Option<Option<u64>> {
        match self.read_u8()? {
            0 => Some(None),
            1 => Some(Some(self.read_u64()?)),
            _ => None,
        }
    }

    fn read_headers(&mut self) -> Option<Vec<(String, String)>> {
        let count = self.read_u32()? as usize;
        if count > 4096 {
            return None;
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let k = self.read_str()?;
            let v = self.read_str()?;
            out.push((k, v));
        }
        Some(out)
    }

    fn read_conn_info(&mut self) -> Option<ConnInfo> {
        Some(ConnInfo {
            dns_ms: self.read_opt_u64()?,
            tcp_ms: self.read_opt_u64()?,
            tls_ms: self.read_opt_u64()?,
            reused: self.read_bool()?,
            server_addr: self.read_str()?,
            tls_version: self.read_str()?,
            client_cert: self.read_str()?,
            dialed_before_start: self.read_bool()?,
        })
    }

    fn read_rule_hit(&mut self) -> Option<RuleHit> {
        Some(RuleHit {
            group_name: self.read_opt_str()?,
            line_no: self.read_u32()? as usize,
            verb: self.read_str()?,
        })
    }
}

pub(super) fn encode_epoch_cleared(new_epoch: u64, cleared_at_ns: u64) -> Vec<u8> {
    let mut w = BinWriter::new();
    w.write_u64(new_epoch);
    w.write_u64(cleared_at_ns);
    w.0
}

pub(super) fn decode_epoch_cleared(payload: &[u8]) -> Option<(u64, u64)> {
    let mut r = BinReader(payload);
    let epoch = r.read_u64()?;
    let at = r.read_u64()?;
    r.0.is_empty().then_some((epoch, at))
}

pub(super) fn encode_flow_created(c: &RingFlowCreated) -> Vec<u8> {
    let mut w = BinWriter::new();
    w.write_u64(system_time_to_ns(c.started));
    w.write_u8(protocol_to_u8(c.protocol));
    w.write_str(&c.method);
    w.write_str(&c.host);
    w.write_str(&c.path);
    w.write_str(&c.url);
    w.write_str(&c.client_ip);
    w.write_headers(&c.request_headers);
    w.0
}

pub(super) fn decode_flow_created(payload: &[u8]) -> Option<RingFlowCreated> {
    let mut r = BinReader(payload);
    let started = ns_to_system_time(r.read_u64()?);
    let protocol = u8_to_protocol(r.read_u8()?)?;
    let method = r.read_str()?;
    let host = r.read_str()?;
    let path = r.read_str()?;
    let url = r.read_str()?;
    let client_ip = r.read_str()?;
    let request_headers = r.read_headers()?;
    r.0.is_empty().then_some(RingFlowCreated {
        started,
        protocol,
        method,
        host,
        path,
        url,
        client_ip,
        request_headers,
    })
}

fn update_mask(u: &RingFlowUpdate) -> u32 {
    let flags = [
        (u.protocol.is_some(), BIT_PROTOCOL),
        (u.method.is_some(), BIT_METHOD),
        (u.target.is_some(), BIT_TARGET),
        (u.client_ip.is_some(), BIT_CLIENT_IP),
        (u.conn_info.is_some(), BIT_CONN_INFO),
        (u.response.is_some(), BIT_RESPONSE),
        (u.clear_response, BIT_CLEAR_RESPONSE),
        (u.error.is_some(), BIT_ERROR),
        (u.finished_at.is_some(), BIT_FINISHED),
        (u.rule_hits_set.is_some(), BIT_RULE_HITS_SET),
        (u.rule_hit_append.is_some(), BIT_RULE_HIT_APPEND),
        (u.comment.is_some(), BIT_COMMENT),
        (u.comment_append.is_some(), BIT_COMMENT_APPEND),
        (u.pinned.is_some(), BIT_PINNED),
        (u.request_headers.is_some(), BIT_REQUEST_HEADERS),
        (u.clear_response_body, BIT_RESPONSE_BODY_RESET),
        (u.encoding_error.is_some(), BIT_ENCODING_ERROR),
        (u.message.is_some(), BIT_MESSAGE),
        (u.truncated.is_some(), BIT_TRUNCATED),
        (u.response_trailers.is_some(), BIT_RESPONSE_TRAILERS),
    ];
    flags
        .into_iter()
        .fold(0_u32, |acc, (on, bit)| if on { acc | bit } else { acc })
}

pub(super) fn encode_flow_updated(u: &RingFlowUpdate) -> Vec<u8> {
    let mask = update_mask(u);
    let mut w = BinWriter::new();
    w.write_u32(mask);
    if let Some(proto) = u.protocol {
        w.write_u8(protocol_to_u8(proto));
    }
    if let Some(method) = &u.method {
        w.write_str(method);
    }
    if let Some((host, path, url)) = &u.target {
        w.write_str(host);
        w.write_str(path);
        w.write_str(url);
    }
    if let Some(ip) = &u.client_ip {
        w.write_str(ip);
    }
    if let Some(info) = &u.conn_info {
        w.write_conn_info(info);
    }
    if let Some(resp) = &u.response {
        w.write_u16(resp.status);
        w.write_u64(system_time_to_ns(resp.response_at));
        w.write_headers(&resp.headers);
        match resp.protocol {
            Some(p) => {
                w.write_u8(1);
                w.write_u8(protocol_to_u8(p));
            }
            None => w.write_u8(0),
        }
    }
    if let Some((err, finished)) = &u.error {
        w.write_str(err);
        w.write_opt_u64(finished.map(system_time_to_ns));
    }
    if let Some(at) = u.finished_at {
        w.write_u64(system_time_to_ns(at));
    }
    if let Some((hit, details)) = &u.rule_hits_set {
        w.write_str(hit);
        let count = details.len().min(MAX_RULE_HITS);
        w.write_u32(count as u32);
        for item in &details[..count] {
            w.write_rule_hit(item);
        }
    }
    if let Some(hit) = &u.rule_hit_append {
        w.write_rule_hit(hit);
    }
    if let Some(comment) = &u.comment {
        w.write_str(comment);
    }
    if let Some(note) = &u.comment_append {
        w.write_str(note);
    }
    if let Some(pinned) = u.pinned {
        w.write_bool(pinned);
    }
    if let Some((headers, clear_body)) = &u.request_headers {
        w.write_bool(*clear_body);
        w.write_headers(headers);
    }
    if let Some((dir, err)) = &u.encoding_error {
        w.write_u8(dir_to_u8(*dir));
        w.write_str(err);
    }
    if let Some((dir, kind, text)) = &u.message {
        w.write_u8(dir_to_u8(*dir));
        w.write_str(kind);
        w.write_str(text);
    }
    if let Some((dir, trunc)) = u.truncated {
        w.write_u8(dir_to_u8(dir));
        w.write_bool(trunc);
    }
    if let Some(trailers) = &u.response_trailers {
        w.write_headers(trailers);
    }
    w.0
}

pub(super) fn decode_flow_updated(payload: &[u8]) -> Option<RingFlowUpdate> {
    let mut r = BinReader(payload);
    let mask = r.read_u32()?;
    let mut out = RingFlowUpdate {
        clear_response: (mask & BIT_CLEAR_RESPONSE) != 0,
        clear_response_body: (mask & BIT_RESPONSE_BODY_RESET) != 0,
        ..Default::default()
    };
    if (mask & BIT_PROTOCOL) != 0 {
        out.protocol = Some(u8_to_protocol(r.read_u8()?)?);
    }
    if (mask & BIT_METHOD) != 0 {
        out.method = Some(r.read_str()?);
    }
    if (mask & BIT_TARGET) != 0 {
        out.target = Some((r.read_str()?, r.read_str()?, r.read_str()?));
    }
    if (mask & BIT_CLIENT_IP) != 0 {
        out.client_ip = Some(r.read_str()?);
    }
    if (mask & BIT_CONN_INFO) != 0 {
        out.conn_info = Some(r.read_conn_info()?);
    }
    if (mask & BIT_RESPONSE) != 0 {
        let status = r.read_u16()?;
        let response_at = ns_to_system_time(r.read_u64()?);
        let headers = r.read_headers()?;
        let protocol = match r.read_u8()? {
            0 => None,
            1 => Some(u8_to_protocol(r.read_u8()?)?),
            _ => return None,
        };
        out.response = Some(RingResponseHead {
            status,
            response_at,
            headers,
            protocol,
        });
    }
    if (mask & BIT_ERROR) != 0 {
        let err = r.read_str()?;
        let finished = r.read_opt_u64()?.map(ns_to_system_time);
        out.error = Some((err, finished));
    }
    if (mask & BIT_FINISHED) != 0 {
        out.finished_at = Some(ns_to_system_time(r.read_u64()?));
    }
    if (mask & BIT_RULE_HITS_SET) != 0 {
        let hit = r.read_str()?;
        let count = (r.read_u32()? as usize).min(MAX_RULE_HITS);
        let mut details = Vec::with_capacity(count);
        for _ in 0..count {
            details.push(r.read_rule_hit()?);
        }
        out.rule_hits_set = Some((hit, details));
    }
    if (mask & BIT_RULE_HIT_APPEND) != 0 {
        out.rule_hit_append = Some(r.read_rule_hit()?);
    }
    if (mask & BIT_COMMENT) != 0 {
        out.comment = Some(r.read_str()?);
    }
    if (mask & BIT_COMMENT_APPEND) != 0 {
        out.comment_append = Some(r.read_str()?);
    }
    if (mask & BIT_PINNED) != 0 {
        out.pinned = Some(r.read_bool()?);
    }
    if (mask & BIT_REQUEST_HEADERS) != 0 {
        let clear_body = r.read_bool()?;
        let headers = r.read_headers()?;
        out.request_headers = Some((headers, clear_body));
    }
    if (mask & BIT_ENCODING_ERROR) != 0 {
        out.encoding_error = Some((u8_to_dir(r.read_u8()?)?, r.read_str()?));
    }
    if (mask & BIT_MESSAGE) != 0 {
        out.message = Some((u8_to_dir(r.read_u8()?)?, r.read_str()?, r.read_str()?));
    }
    if (mask & BIT_TRUNCATED) != 0 {
        out.truncated = Some((u8_to_dir(r.read_u8()?)?, r.read_bool()?));
    }
    if (mask & BIT_RESPONSE_TRAILERS) != 0 {
        out.response_trailers = Some(r.read_headers()?);
    }
    r.0.is_empty().then_some(out)
}

pub(super) fn decode_body_chunk(payload: &[u8]) -> Option<(Direction, u8, u64, &[u8])> {
    if payload.len() < BODY_CHUNK_SUBHEADER_LEN {
        return None;
    }
    let dir = u8_to_dir(payload[0])?;
    let flags = payload[1];
    let wire_bytes = u64::from_le_bytes(payload[4..12].try_into().ok()?);
    let data_len = u32::from_le_bytes(payload[12..16].try_into().ok()?) as usize;
    let rest = &payload[BODY_CHUNK_SUBHEADER_LEN..];
    if rest.len() != data_len {
        return None;
    }
    Some((dir, flags, wire_bytes, rest))
}

#[cfg(unix)]
pub(super) fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(windows)]
pub(super) fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short ring read",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(super) fn read_at(_file: &File, _buf: &mut [u8], _offset: u64) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "ring read"))
}

#[derive(Debug, Clone)]
pub(super) struct SegmentFileMeta {
    pub(super) epoch: u64,
    pub(super) segment_id: u64,
    pub(super) path: PathBuf,
    pub(super) len: u64,
}

pub(super) struct SegmentScan {
    pub(super) valid_end: u64,
    pub(super) max_flow_id: u64,
}

pub(super) fn scan_segment_frames(expected_epoch: u64, path: &Path) -> Result<SegmentScan> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut pos = SEGMENT_HEADER_LEN.min(file_len);
    file.seek(SeekFrom::Start(pos))?;
    let mut max_flow_id = 0_u64;

    while pos.saturating_add(FRAME_HEADER_LEN as u64) <= file_len {
        let mut hdr = [0u8; FRAME_HEADER_LEN];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let Some(parsed) = parse_frame_header(&hdr) else {
            break;
        };
        if parsed.epoch != expected_epoch {
            break;
        }
        let total = FRAME_HEADER_LEN as u64 + u64::from(parsed.payload_len);
        if pos.saturating_add(total) > file_len {
            break;
        }
        let mut payload = vec![0u8; parsed.payload_len as usize];
        if file.read_exact(&mut payload).is_err() {
            break;
        }
        if crc32(&[&hdr[..28], &payload]) != parsed.checksum {
            break;
        }
        if parsed.flow_id > max_flow_id {
            max_flow_id = parsed.flow_id;
        }
        pos = pos.saturating_add(total);
    }
    Ok(SegmentScan {
        valid_end: pos,
        max_flow_id,
    })
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SegmentVerifyKey {
    ino: u64,
}

#[cfg(unix)]
impl SegmentVerifyKey {
    fn from_meta(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self { ino: meta.ino() }
    }
}

#[cfg(unix)]
fn parse_segment_filename(name: &str) -> Option<(u64, u64)> {
    let body = name.strip_prefix("seg-")?.strip_suffix(".ring")?;
    let (ep_hex, seg_hex) = body.split_once('-')?;
    if ep_hex.len() != 16 || seg_hex.len() != 16 {
        return None;
    }
    let epoch = u64::from_str_radix(ep_hex, 16).ok()?;
    let segment_id = u64::from_str_radix(seg_hex, 16).ok()?;
    Some((epoch, segment_id))
}

fn probe_segment_file(path: PathBuf) -> Option<(SegmentFileMeta, std::fs::Metadata)> {
    let mut file = File::open(&path).ok()?;
    let file_meta = file.metadata().ok()?;
    if file_meta.len() < SEGMENT_HEADER_LEN {
        return None;
    }
    let mut hdr = [0u8; SEGMENT_HEADER_LEN as usize];
    if file.read_exact(&mut hdr).is_err() {
        return None;
    }
    let (epoch, segment_id) = decode_segment_header(&hdr)?;
    let len = file_meta.len();
    Some((
        SegmentFileMeta {
            epoch,
            segment_id,
            path,
            len,
        },
        file_meta,
    ))
}

pub(super) fn discover_segments(dir: &Path) -> Result<Vec<SegmentFileMeta>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ring") {
            continue;
        }
        if let Some((seg, _)) = probe_segment_file(path) {
            out.push(seg);
        }
    }
    Ok(out)
}

#[cfg(unix)]
pub(super) fn discover_segments_cached(
    dir: &Path,
    verified: &mut std::collections::HashMap<(u64, u64), SegmentVerifyKey>,
) -> Result<Vec<SegmentFileMeta>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            verified.clear();
            return Ok(Vec::new());
        }
        Err(err) => return Err(err.into()),
    };
    let mut out = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("ring") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() < SEGMENT_HEADER_LEN {
            continue;
        }
        let vkey = SegmentVerifyKey::from_meta(&meta);
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && let Some((epoch, segment_id)) = parse_segment_filename(name)
            && verified.get(&(epoch, segment_id)) == Some(&vkey)
        {
            seen_keys.insert((epoch, segment_id));
            out.push(SegmentFileMeta {
                epoch,
                segment_id,
                path,
                len: meta.len(),
            });
            continue;
        }
        let Some((seg, file_meta)) = probe_segment_file(path) else {
            continue;
        };
        let file_vkey = SegmentVerifyKey::from_meta(&file_meta);
        verified.insert((seg.epoch, seg.segment_id), file_vkey);
        seen_keys.insert((seg.epoch, seg.segment_id));
        out.push(seg);
    }
    verified.retain(|k, _| seen_keys.contains(k));
    Ok(out)
}
