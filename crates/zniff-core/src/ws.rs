//! WebSocket frame parser, RFC 6455 encoder, and frame-boundary stream feed.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::sync::atomic::{AtomicU64, Ordering};

pub const OP_CONT: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

pub const MAX_FRAME_PAYLOAD: u64 = 8 * 1024 * 1024;
const MAX_FRAME_BUF: usize = MAX_FRAME_PAYLOAD as usize + 14;

static MASK_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsFrame {
    pub opcode: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct FrameFeed {
    buf: Vec<u8>,
    fragment_opcode: Option<u8>,
    gave_up: bool,
}

impl FrameFeed {
    pub fn push(&mut self, data: &[u8]) -> Vec<WsFrame> {
        if self.gave_up || data.is_empty() {
            return Vec::new();
        }
        self.buf.extend_from_slice(data);
        let mut frames = Vec::new();
        let mut offset = 0usize;
        loop {
            match take_raw_frame(&self.buf[offset..]) {
                Ok(Some(raw_frame)) => {
                    offset += raw_frame.raw_len;
                    let fin = raw_frame.fin;
                    let mut frame = WsFrame {
                        opcode: raw_frame.opcode,
                        payload: raw_frame.payload,
                    };
                    match frame.opcode {
                        OP_TEXT | OP_BINARY => {
                            if self.fragment_opcode.is_some() {
                                self.gave_up = true;
                                self.buf.clear();
                                return frames;
                            }
                            if !fin {
                                self.fragment_opcode = Some(frame.opcode);
                            }
                        }
                        OP_CONT => {
                            if let Some(orig) = self.fragment_opcode {
                                frame.opcode = orig;
                                if fin {
                                    self.fragment_opcode = None;
                                }
                            }
                        }
                        _ => {}
                    }
                    frames.push(frame);
                }
                Ok(None) => break,
                Err(()) => {
                    self.gave_up = true;
                    self.buf.clear();
                    return frames;
                }
            }
        }
        if offset > 0 {
            if offset >= self.buf.len() {
                self.buf.clear();
            } else {
                self.buf.drain(..offset);
            }
        }
        if self.buf.len() > MAX_FRAME_BUF {
            self.gave_up = true;
            self.buf.clear();
        }
        frames
    }
}

pub fn frame_label(opcode: u8) -> &'static str {
    match opcode {
        0x1 => "文本",
        0x2 => "二进制",
        0x8 => "关闭",
        0x9 => "Ping",
        0xA => "Pong",
        0x0 => "续帧",
        _ => "帧",
    }
}

pub fn frame_text(opcode: u8, payload: &[u8]) -> String {
    match opcode {
        0x1 | 0x0 => String::from_utf8_lossy(payload).into_owned(),
        0x8 => {
            if payload.is_empty() {
                String::new()
            } else if payload.len() >= 2 {
                let code = u16::from_be_bytes([payload[0], payload[1]]);
                let reason = String::from_utf8_lossy(&payload[2..]);
                if reason.is_empty() {
                    code.to_string()
                } else {
                    format!("{code} {reason}")
                }
            } else {
                format!("{:02x}", payload[0])
            }
        }
        _ if payload.is_empty() => String::new(),
        _ => {
            let shown = payload.len().min(64);
            let mut out = String::new();
            for byte in &payload[..shown] {
                out.push_str(&format!("{byte:02x}"));
            }
            if payload.len() > shown {
                out.push_str(&format!("…{}B", payload.len()));
            }
            out
        }
    }
}

/// Complete wire-level WebSocket frame decoded from a stream boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireFrame {
    pub fin: bool,
    pub rsv: u8,
    pub opcode: u8,
    pub masked: bool,
    pub payload: Vec<u8>,
    pub raw: Vec<u8>,
}

/// Output of one [`WsWireFeed::push`] step.
#[derive(Debug, Default)]
pub struct WireStep {
    pub frames: Vec<WireFrame>,
    /// Unparsed bytes flushed untouched once framing breaks or exceeds cap.
    pub raw_tail: Option<Vec<u8>>,
}

/// Frame-boundary stream parser for live injection and `ws-replace` rewriting.
/// Incomplete trailing frame bytes stay buffered until complete so length
/// changes never corrupt a half-written frame header and injected frames
/// never interleave mid-frame on the wire.
#[derive(Debug, Default)]
pub struct WsWireFeed {
    buf: Vec<u8>,
    fragment_opcode: Option<u8>,
    gave_up: bool,
}

impl WsWireFeed {
    fn advance_fragment_state(&mut self, opcode: u8, fin: bool) -> bool {
        match opcode {
            OP_TEXT | OP_BINARY => {
                if self.fragment_opcode.is_some() {
                    return false;
                }
                if !fin {
                    self.fragment_opcode = Some(opcode);
                }
                true
            }
            OP_CONT => {
                if self.fragment_opcode.is_none() {
                    return false;
                }
                if fin {
                    self.fragment_opcode = None;
                }
                true
            }
            _ => true,
        }
    }

    pub fn push(&mut self, data: &[u8]) -> WireStep {
        if self.gave_up {
            return WireStep {
                frames: Vec::new(),
                raw_tail: (!data.is_empty()).then(|| data.to_vec()),
            };
        }
        if !data.is_empty() {
            self.buf.extend_from_slice(data);
        }
        let mut frames = Vec::new();
        let mut offset = 0usize;
        let mut broke = false;
        while offset < self.buf.len() {
            match take_raw_frame(&self.buf[offset..]) {
                Ok(Some(decoded)) => {
                    if !self.advance_fragment_state(decoded.opcode, decoded.fin) {
                        broke = true;
                        break;
                    }
                    let next_offset = offset + decoded.raw_len;
                    let raw = self.buf[offset..next_offset].to_vec();
                    offset = next_offset;
                    frames.push(WireFrame {
                        fin: decoded.fin,
                        rsv: decoded.rsv,
                        opcode: decoded.opcode,
                        masked: decoded.masked,
                        payload: decoded.payload,
                        raw,
                    });
                }
                Ok(None) => break,
                Err(()) => {
                    broke = true;
                    break;
                }
            }
        }
        if broke {
            self.gave_up = true;
            let tail = self.buf.split_off(offset);
            self.buf.clear();
            return WireStep {
                frames,
                raw_tail: (!tail.is_empty()).then_some(tail),
            };
        }
        if offset > 0 {
            if offset >= self.buf.len() {
                self.buf.clear();
            } else {
                self.buf.drain(..offset);
            }
        }
        if self.buf.len() > MAX_FRAME_BUF {
            self.gave_up = true;
            let tail = std::mem::take(&mut self.buf);
            return WireStep {
                frames,
                raw_tail: (!tail.is_empty()).then_some(tail),
            };
        }
        WireStep {
            frames,
            raw_tail: None,
        }
    }

    pub fn has_partial_frame(&self) -> bool {
        !self.buf.is_empty()
    }

    pub fn in_data_fragment(&self) -> bool {
        self.fragment_opcode.is_some()
    }

    pub fn is_gave_up(&self) -> bool {
        self.gave_up
    }

    pub fn take_pending(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

/// Parses a WebSocket injection direction (`to_server` / `req` vs `to_client` / `res`).
pub fn parse_direction(raw: &str) -> Option<crate::session::Direction> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "to_server" | "server" | "origin" | "req" | "request" | "client" | "c2s" | "up" => {
            Some(crate::session::Direction::Request)
        }
        "to_client" | "res" | "response" | "s2c" | "down" => {
            Some(crate::session::Direction::Response)
        }
        _ => None,
    }
}

/// Decodes whitespace-tolerant hex text into raw bytes.
pub fn decode_hex(raw: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if !cleaned.len().is_multiple_of(2) {
        return Err("Hex 长度必须为偶数".to_string());
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    let bytes = cleaned.as_bytes();
    let (pairs, _) = bytes.as_chunks::<2>();
    for pair in pairs {
        let hex_pair = std::str::from_utf8(pair).map_err(|_| "非法 Hex 字符".to_string())?;
        let byte = u8::from_str_radix(hex_pair, 16).map_err(|_| "非法 Hex 字符".to_string())?;
        out.push(byte);
    }
    Ok(out)
}

/// Encodes raw bytes as lowercase hex.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Reconstructs `(opcode, payload)` from a displayed detail message row (`HeaderLine.name`, `value`).
/// Returns `None` for truncated binary payloads (`…`) or unrecognized non-WS rows.
pub fn parse_resend_payload(label: &str, value: &str) -> Option<(u8, Vec<u8>)> {
    let lower = label.to_ascii_lowercase();
    if label.contains("文本") || lower.contains("text") {
        return Some((OP_TEXT, value.as_bytes().to_vec()));
    }
    if label.contains("二进制") || lower.contains("binary") {
        if value.contains('…') {
            return None;
        }
        return decode_hex(value).ok().map(|p| (OP_BINARY, p));
    }
    if lower.contains("ping") {
        let payload = if value.is_empty() {
            Vec::new()
        } else if value.contains('…') {
            return None;
        } else {
            decode_hex(value).ok()?
        };
        return Some((OP_PING, payload));
    }
    if lower.contains("pong") {
        let payload = if value.is_empty() {
            Vec::new()
        } else if value.contains('…') {
            return None;
        } else {
            decode_hex(value).ok()?
        };
        return Some((OP_PONG, payload));
    }
    if label.contains("关闭") || lower.contains("close") {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Some((OP_CLOSE, Vec::new()));
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        if let Some(code_str) = parts.next()
            && let Ok(code) = code_str.parse::<u16>()
        {
            let mut payload = code.to_be_bytes().to_vec();
            if let Some(reason) = parts.next().map(str::trim).filter(|s| !s.is_empty()) {
                payload.extend_from_slice(reason.as_bytes());
            }
            return Some((OP_CLOSE, payload));
        }
        return Some((OP_CLOSE, trimmed.as_bytes().to_vec()));
    }
    None
}

/// Parses a human-readable opcode name (`text`, `binary`, `close`, `ping`, `pong`).
pub fn parse_opcode(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "text" | "txt" | "0x1" | "1" => Some(OP_TEXT),
        "binary" | "bin" | "0x2" | "2" => Some(OP_BINARY),
        "close" | "0x8" | "8" => Some(OP_CLOSE),
        "ping" | "0x9" | "9" => Some(OP_PING),
        "pong" | "0xa" | "10" => Some(OP_PONG),
        _ => None,
    }
}

/// Validates an injectable RFC 6455 frame opcode and payload length.
pub fn validate_frame_input(opcode: u8, payload: &[u8]) -> Result<(), String> {
    if !matches!(opcode, OP_TEXT | OP_BINARY | OP_CLOSE | OP_PING | OP_PONG) {
        return Err(format!("unsupported WebSocket opcode: 0x{opcode:02x}"));
    }
    if (opcode & 0x08) != 0 && payload.len() > 125 {
        return Err("WebSocket control frame payload exceeds 125 bytes".to_string());
    }
    if payload.len() as u64 > MAX_FRAME_PAYLOAD {
        return Err("WebSocket frame payload exceeds 8 MB limit".to_string());
    }
    Ok(())
}

/// Generates a 4-byte non-zero RFC 6455 masking key (`wasm32`-safe).
pub fn next_mask_key() -> [u8; 4] {
    let seq = MASK_SEQ.fetch_add(1, Ordering::Relaxed);
    let now_ms = crate::clock::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0_u64, |d| d.as_millis() as u64);
    let mut z = now_ms ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let raw = (z as u32) ^ ((z >> 32) as u32);
    let non_zero = if raw == 0 { 0x5A6E_6966 } else { raw };
    non_zero.to_be_bytes()
}

/// Encodes one unfragmented RFC 6455 frame (`fin = true`, `rsv = 0`).
/// Client -> origin frames MUST pass `mask = true`; origin -> client MUST pass `mask = false`.
pub fn encode_frame(opcode: u8, payload: &[u8], mask: bool) -> Result<Vec<u8>, String> {
    validate_frame_input(opcode, payload)?;
    encode_frame_with_flags(true, 0, opcode, payload, mask.then(next_mask_key))
}

/// Encodes one RFC 6455 frame with explicit FIN/RSV bits and optional masking key.
pub fn encode_frame_with_flags(
    fin: bool,
    rsv: u8,
    opcode: u8,
    payload: &[u8],
    mask_key: Option<[u8; 4]>,
) -> Result<Vec<u8>, String> {
    if opcode > 0x0f || matches!(opcode, 0x3..=0x7 | 0xB..=0xF) {
        return Err(format!("invalid WebSocket opcode: 0x{opcode:02x}"));
    }
    if (opcode & 0x08) != 0 && (!fin || payload.len() > 125) {
        return Err("invalid WebSocket control frame".to_string());
    }
    if payload.len() as u64 > MAX_FRAME_PAYLOAD {
        return Err("WebSocket frame payload exceeds 8 MB limit".to_string());
    }
    let fin_bit = if fin { 0x80 } else { 0 };
    let b0 = fin_bit | ((rsv & 0x07) << 4) | (opcode & 0x0f);
    let mask_bit = if mask_key.is_some() { 0x80 } else { 0 };
    let header_len =
        2 + match payload.len() {
            0..=125 => 0,
            126..=65535 => 2,
            _ => 8,
        } + if mask_key.is_some() { 4 } else { 0 };
    let mut out = Vec::with_capacity(header_len + payload.len());
    out.push(b0);
    match payload.len() {
        n @ 0..=125 => out.push(mask_bit | n as u8),
        n @ 126..=65535 => {
            out.push(mask_bit | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(mask_bit | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    if let Some(key) = mask_key {
        out.extend_from_slice(&key);
        for (idx, byte) in payload.iter().enumerate() {
            out.push(*byte ^ key[idx & 3]);
        }
    } else {
        out.extend_from_slice(payload);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RawFrame {
    fin: bool,
    rsv: u8,
    opcode: u8,
    masked: bool,
    payload: Vec<u8>,
    raw_len: usize,
}

fn take_raw_frame(buf: &[u8]) -> Result<Option<RawFrame>, ()> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let b0 = buf[0];
    let b1 = buf[1];
    let rsv = (b0 >> 4) & 0x07;
    if rsv != 0 {
        return Err(());
    }
    let fin = b0 & 0x80 != 0;
    let opcode = b0 & 0x0f;
    if opcode > 0xA || matches!(opcode, 0x3..=0x7) {
        return Err(());
    }
    let masked = b1 & 0x80 != 0;
    let mut len = (b1 & 0x7f) as u64;
    let mut offset = 2;
    if len == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        len = u16::from_be_bytes([buf[2], buf[3]]) as u64;
        offset = 4;
        if len < 126 {
            return Err(());
        }
    } else if len == 127 {
        if buf.len() < 10 {
            return Ok(None);
        }
        len = u64::from_be_bytes(buf[2..10].try_into().unwrap());
        offset = 10;
        if !(65536..=MAX_FRAME_PAYLOAD).contains(&len) {
            return Err(());
        }
    }
    if matches!(opcode, 0x8..=0xA) && (!fin || len > 125) {
        return Err(());
    }
    let mask_len = if masked { 4 } else { 0 };
    let total = offset + mask_len + len as usize;
    if buf.len() < total {
        return Ok(None);
    }
    let mut payload = buf[offset + mask_len..total].to_vec();
    if masked {
        let key = &buf[offset..offset + 4];
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= key[index % 4];
        }
    }
    Ok(Some(RawFrame {
        fin,
        rsv,
        opcode,
        masked,
        payload,
        raw_len: total,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_masked_text_frame() {
        let payload = b"hi";
        let key = [1u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&key);
        for (index, byte) in payload.iter().enumerate() {
            frame.push(byte ^ key[index % 4]);
        }
        let mut feed = FrameFeed::default();
        let parsed = feed.push(&frame);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].opcode, 0x1);
        assert_eq!(parsed[0].payload, b"hi");
        assert!(feed.push(b"ping").is_empty());
    }

    #[test]
    fn close_status_code_and_reason_are_decoded() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&1000u16.to_be_bytes());
        payload.extend_from_slice(b"normal closure");
        assert_eq!(frame_text(0x8, &payload), "1000 normal closure");
        assert_eq!(frame_text(0x8, &1001u16.to_be_bytes()), "1001");
        assert_eq!(frame_text(0x8, &[]), "");
    }

    #[test]
    fn continuation_frames_inherit_text_or_binary_opcode_even_across_ping() {
        let mut feed = FrameFeed::default();
        // Fragmented binary message: 0x02 (!fin) -> Ping (0x89, fin) -> 0x80 (fin)
        let mut stream = Vec::new();
        stream.extend_from_slice(&[0x02, 0x02, 0xde, 0xad]);
        stream.extend_from_slice(&[0x89, 0x01, 0x42]);
        stream.extend_from_slice(&[0x80, 0x02, 0xbe, 0xef]);

        let frames = feed.push(&stream);
        assert_eq!(frames.len(), 3);
        assert_eq!(frame_label(frames[0].opcode), "二进制");
        assert_eq!(frame_text(frames[0].opcode, &frames[0].payload), "dead");
        assert_eq!(frame_label(frames[1].opcode), "Ping");
        assert_eq!(frame_label(frames[2].opcode), "二进制");
        assert_eq!(frame_text(frames[2].opcode, &frames[2].payload), "beef");

        // Next fragmented text message: 0x01 (!fin) -> 0x80 (fin)
        let frames = feed.push(&[0x01, 0x02, b'h', b'i', 0x80, 0x01, b'!']);
        assert_eq!(frames.len(), 2);
        assert_eq!(frame_label(frames[0].opcode), "文本");
        assert_eq!(frame_text(frames[0].opcode, &frames[0].payload), "hi");
        assert_eq!(frame_label(frames[1].opcode), "文本");
        assert_eq!(frame_text(frames[1].opcode, &frames[1].payload), "!");
    }

    #[test]
    fn extended_lengths_126_and_127_over_1mib_and_invalid_control_frames() {
        // 126 extended length (200 bytes)
        let mut f126 = vec![0x81, 126];
        f126.extend_from_slice(&200u16.to_be_bytes());
        f126.extend(std::iter::repeat_n(b'a', 200));

        // 127 extended length (1.5 MiB split across multiple pushes — previously dropped by 1 MiB cap)
        let big_len = 1536 * 1024;
        let mut f127 = vec![0x82, 127];
        f127.extend_from_slice(&(big_len as u64).to_be_bytes());
        f127.extend(std::iter::repeat_n(0xab, big_len));

        let mut feed = FrameFeed::default();
        assert_eq!(feed.push(&f126).len(), 1);
        // Push first 1.2 MiB (incomplete frame > 1 MiB), then the rest
        assert!(feed.push(&f127[..1200 * 1024]).is_empty());
        let done = feed.push(&f127[1200 * 1024..]);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].payload.len(), big_len);

        // Fragmented control frame (Ping with FIN=0: 0x09) must stop parser
        let mut bad_ctrl = FrameFeed::default();
        assert!(bad_ctrl.push(&[0x09, 0x00, 0x81, 0x01, b'x']).is_empty());
        assert!(bad_ctrl.push(&[0x81, 0x01, b'y']).is_empty());

        // RSV1 set (0xC1) must stop parser cleanly
        let mut rsv = FrameFeed::default();
        assert!(rsv.push(&[0xc1, 0x01, b'x']).is_empty());
        assert!(rsv.push(&[0x81, 0x01, b'y']).is_empty());

        // Multiple frames in one push drain once, keep valid prefix before an invalid frame,
        // and carry partial trailing bytes across pushes.
        let mut batch = Vec::new();
        batch.extend_from_slice(&[0x81, 0x01, b'a']);
        batch.extend_from_slice(&[0x81, 0x02, b'b', b'c']);
        batch.extend_from_slice(&[0x81, 0x02, b'd']); // incomplete trailing frame
        let mut multi = FrameFeed::default();
        let first = multi.push(&batch);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].payload, b"a");
        assert_eq!(first[1].payload, b"bc");
        let second = multi.push(&[b'e', 0xc1, 0x01, b'z']);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].payload, b"de");
        assert!(multi.push(&[0x81, 0x01, b'f']).is_empty());
    }

    #[test]
    fn encode_frame_handles_masking_extended_lengths_and_validation() {
        let unmasked = encode_frame(OP_TEXT, b"hello", false).unwrap();
        assert_eq!(&unmasked, &[0x81, 0x05, b'h', b'e', b'l', b'l', b'o']);

        let masked = encode_frame(OP_TEXT, b"hello", true).unwrap();
        assert_eq!(masked[0], 0x81);
        assert_eq!(masked[1], 0x85);
        assert_eq!(masked.len(), 2 + 4 + 5);
        let mut feed = FrameFeed::default();
        let decoded = feed.push(&masked);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].opcode, OP_TEXT);
        assert_eq!(decoded[0].payload, b"hello");

        let len126 = vec![b'x'; 200];
        let f126 = encode_frame(OP_TEXT, &len126, false).unwrap();
        assert_eq!(f126[1], 126);
        assert_eq!(u16::from_be_bytes([f126[2], f126[3]]), 200);
        assert_eq!(feed.push(&f126)[0].payload, len126);

        let len127 = vec![b'y'; 70_000];
        let f127 = encode_frame(OP_BINARY, &len127, true).unwrap();
        assert_eq!(f127[1], 0x80 | 127);
        assert_eq!(feed.push(&f127)[0].payload, len127);

        assert!(encode_frame(OP_PING, &[0; 126], true).is_err());
        assert!(encode_frame(0x03, b"bad", false).is_err());
        assert!(encode_frame(OP_CONT, b"bad", false).is_err());
    }

    #[test]
    fn wire_feed_holds_partial_frames_and_tracks_fragments() {
        let mut wire = WsWireFeed::default();
        // Partial header/payload must stay buffered until full frame arrives
        let step1 = wire.push(&[0x81, 0x05, b'h', b'e']);
        assert!(step1.frames.is_empty());
        assert!(wire.has_partial_frame());
        assert!(!wire.in_data_fragment());

        // Finishing frame1 + start of fragmented frame2 (0x01 !fin, "a")
        let step2 = wire.push(&[b'l', b'l', b'o', 0x01, 0x01, b'a']);
        assert_eq!(step2.frames.len(), 2);
        assert_eq!(step2.frames[0].payload, b"hello");
        assert!(step2.frames[0].fin);
        assert!(!step2.frames[1].fin);
        assert!(wire.in_data_fragment());
        assert!(!wire.has_partial_frame());

        // Partial second half of fragmented frame2 ("b" incomplete)
        let step3 = wire.push(&[0x80, 0x02, b'b']);
        assert!(step3.frames.is_empty());
        assert!(wire.has_partial_frame());
        assert!(wire.in_data_fragment());

        // Finish continuation fragment
        let step4 = wire.push(b"c");
        assert_eq!(step4.frames.len(), 1);
        assert!(step4.frames[0].fin);
        assert_eq!(step4.frames[0].opcode, OP_CONT);
        assert_eq!(step4.frames[0].payload, b"bc");
        assert!(!wire.in_data_fragment());
        assert!(!wire.has_partial_frame());
    }

    #[test]
    fn hex_and_resend_helpers_roundtrip() {
        assert_eq!(
            decode_hex("de ad be ef").unwrap(),
            vec![0xde, 0xad, 0xbe, 0xef]
        );
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
        assert_eq!(encode_hex(&[0x01, 0xab]), "01ab");
        assert_eq!(
            parse_direction("to_server"),
            Some(crate::session::Direction::Request)
        );
        assert_eq!(
            parse_direction("to_client"),
            Some(crate::session::Direction::Response)
        );
        assert_eq!(
            parse_resend_payload("↑ 文本", "hello"),
            Some((OP_TEXT, b"hello".to_vec()))
        );
        assert_eq!(
            parse_resend_payload("↓ binary", "deadbeef"),
            Some((OP_BINARY, vec![0xde, 0xad, 0xbe, 0xef]))
        );
        assert_eq!(parse_resend_payload("↓ binary", "0001…99B"), None);
        assert_eq!(
            parse_resend_payload("↑ 关闭", "1000 bye"),
            Some((OP_CLOSE, {
                let mut v = 1000u16.to_be_bytes().to_vec();
                v.extend_from_slice(b"bye");
                v
            }))
        );
    }
}
