//! gRPC trailer/status extraction, percent-decoding, and length-prefixed frame splitting.

use crate::present::{content_type, decode_protobuf_wire, hex_dump_raw};
use crate::session::{BODY_CAP, Direction, Flow};

/// Standard gRPC status codes `0..=16` and their canonical names.
pub const GRPC_STATUS_NAMES: [(i32, &str); 17] = [
    (0, "OK"),
    (1, "CANCELLED"),
    (2, "UNKNOWN"),
    (3, "INVALID_ARGUMENT"),
    (4, "DEADLINE_EXCEEDED"),
    (5, "NOT_FOUND"),
    (6, "ALREADY_EXISTS"),
    (7, "PERMISSION_DENIED"),
    (8, "RESOURCE_EXHAUSTED"),
    (9, "FAILED_PRECONDITION"),
    (10, "ABORTED"),
    (11, "OUT_OF_RANGE"),
    (12, "UNIMPLEMENTED"),
    (13, "INTERNAL"),
    (14, "UNAVAILABLE"),
    (15, "DATA_LOSS"),
    (16, "UNAUTHENTICATED"),
];

/// Returns the canonical gRPC status name for codes `0..=16`.
pub fn grpc_status_name(code: i32) -> Option<&'static str> {
    GRPC_STATUS_NAMES
        .iter()
        .find(|&&(c, _)| c == code)
        .map(|&(_, name)| name)
}

/// Parses a gRPC status code (`0`..`16` or any non-negative integer) or status name (`ok`, `NOT_FOUND`, ...).
pub fn parse_grpc_status_code(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return trimmed.parse::<i32>().ok();
    }
    let normalized = trimmed.to_ascii_uppercase().replace('-', "_");
    if normalized == "CANCELED" {
        return Some(1);
    }
    GRPC_STATUS_NAMES
        .iter()
        .find(|&&(_, name)| name == normalized)
        .map(|&(code, _)| code)
}

/// Formats a compact gRPC status badge label (`gRPC <code>`).
pub fn format_grpc_status(code: i32) -> String {
    format!("gRPC {code}")
}

/// Formats a descriptive gRPC status label (`gRPC <code> (<NAME>)` when `0..=16`).
pub fn format_grpc_status_detail(code: i32) -> String {
    match grpc_status_name(code) {
        Some(name) => format!("gRPC {code} ({name})"),
        None => format!("gRPC {code}"),
    }
}

/// Returns whether a `Content-Type` header indicates gRPC traffic (`application/grpc*`).
pub fn is_grpc_content_type(ct: Option<&str>) -> bool {
    ct.is_some_and(|raw| raw.to_ascii_lowercase().contains("application/grpc"))
}

/// Returns whether `flow` is a gRPC call (via `Content-Type`, `grpc-status`, or cached web metadata).
pub fn is_grpc_flow(flow: &Flow) -> bool {
    is_grpc_content_type(content_type(&flow.request_headers))
        || is_grpc_content_type(content_type(&flow.response_headers))
        || grpc_status(flow).is_some()
        || flow.cached_is_grpc()
}

fn find_header_ci<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Extracts `grpc-status` checking `response_trailers` first, then `response_headers` (Trailers-Only),
/// and finally cached summary state for unhydrated web rows.
pub fn grpc_status(flow: &Flow) -> Option<i32> {
    find_header_ci(flow.response_trailers(), "grpc-status")
        .or_else(|| find_header_ci(&flow.response_headers, "grpc-status"))
        .and_then(|raw| raw.trim().parse::<i32>().ok())
        .or_else(|| flow.cached_grpc_status())
}

/// Extracts and percent-decodes `grpc-message` from `response_trailers` or `response_headers`.
pub fn grpc_message(flow: &Flow) -> Option<String> {
    let raw = find_header_ci(flow.response_trailers(), "grpc-message")
        .or_else(|| find_header_ci(&flow.response_headers, "grpc-message"))?;
    let decoded = percent_decode_grpc_message(raw);
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Percent-decodes RFC 3986 `%XX` sequences in a `grpc-message` trailer/header (preserving `+`).
pub fn percent_decode_grpc_message(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// One length-prefixed gRPC frame parsed from a request or response body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcFrame {
    pub index: usize,
    pub compressed: bool,
    pub encoding: Option<String>,
    pub raw_len: usize,
    pub payload: Result<Vec<u8>, String>,
}

/// Result of splitting a length-prefixed gRPC stream body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitGrpcFrames {
    pub frames: Vec<GrpcFrame>,
    pub truncated: bool,
}

/// Splits a length-prefixed gRPC payload (`[compressed: u8, len: u32 BE, payload]`),
/// decompressing compressed frames according to `grpc_encoding`.
pub fn split_grpc_frames(body: &[u8], grpc_encoding: Option<&str>) -> Option<SplitGrpcFrames> {
    if body.len() < 5 {
        return None;
    }
    let enc_norm = grpc_encoding
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("identity"))
        .map(str::to_ascii_lowercase);
    let mut cursor = 0usize;
    let mut frames = Vec::new();
    let mut truncated = false;
    while cursor < body.len() {
        if cursor + 5 > body.len() {
            if frames.is_empty() {
                return None;
            }
            truncated = true;
            break;
        }
        let flag = body[cursor];
        if flag > 1 {
            if frames.is_empty() {
                return None;
            }
            truncated = true;
            break;
        }
        let frame_len = u32::from_be_bytes([
            body[cursor + 1],
            body[cursor + 2],
            body[cursor + 3],
            body[cursor + 4],
        ]) as usize;
        let payload_start = cursor + 5;
        let Some(payload_end) = payload_start.checked_add(frame_len) else {
            if frames.is_empty() {
                return None;
            }
            truncated = true;
            break;
        };
        if payload_end > body.len() {
            if frames.is_empty() {
                return None;
            }
            truncated = true;
            break;
        }
        let compressed = flag == 1;
        let slice = &body[payload_start..payload_end];
        let payload = if compressed {
            decompress_frame_payload(slice, enc_norm.as_deref())
        } else {
            Ok(slice.to_vec())
        };
        frames.push(GrpcFrame {
            index: frames.len() + 1,
            compressed,
            encoding: compressed.then(|| enc_norm.clone()).flatten(),
            raw_len: slice.len(),
            payload,
        });
        cursor = payload_end;
    }
    (!frames.is_empty()).then_some(SplitGrpcFrames { frames, truncated })
}

/// Decompresses a single compressed gRPC frame payload (`gzip`, `deflate`, `zstd`, `br`).
pub fn decompress_frame_payload(payload: &[u8], encoding: Option<&str>) -> Result<Vec<u8>, String> {
    let effective = match encoding.map(str::trim).filter(|s| !s.is_empty()) {
        Some(enc) if enc.eq_ignore_ascii_case("identity") => {
            return Ok(payload[..payload.len().min(BODY_CAP)].to_vec());
        }
        Some(enc) => enc.to_ascii_lowercase(),
        None if payload.starts_with(&[0x1f, 0x8b]) => "gzip".to_string(),
        None => return Err("compressed gRPC frame without grpc-encoding".to_string()),
    };
    decompress_with_encoding(payload, &effective)
}

#[cfg(not(target_arch = "wasm32"))]
fn decompress_with_encoding(payload: &[u8], encoding: &str) -> Result<Vec<u8>, String> {
    let mut decoder = crate::decompress::Decoder::from_header(Some(encoding));
    if let Some(err) = decoder.error() {
        return Err(err.to_string());
    }
    let mut out = decoder.push(payload);
    out.extend(decoder.finish());
    if let Some(err) = decoder.error() {
        return Err(err.to_string());
    }
    Ok(out)
}

#[cfg(target_arch = "wasm32")]
fn decompress_with_encoding(payload: &[u8], encoding: &str) -> Result<Vec<u8>, String> {
    use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
    use std::io::Read;

    fn read_capped(mut reader: impl Read) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while out.len() < BODY_CAP {
            let want = buf.len().min(BODY_CAP - out.len());
            let n = reader
                .read(&mut buf[..want])
                .map_err(|err| format!("decompress failed: {err}"))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }

    match encoding {
        "gzip" | "x-gzip" => read_capped(GzDecoder::new(payload)),
        "deflate" => {
            if payload.len() >= 2
                && (payload[0] & 0x0f) == 8
                && (payload[0] >> 4) <= 7
                && u16::from_be_bytes([payload[0], payload[1]]).is_multiple_of(31)
            {
                read_capped(ZlibDecoder::new(payload))
            } else {
                read_capped(DeflateDecoder::new(payload))
            }
        }
        other => Err(format!("unsupported grpc-encoding in web view: {other}")),
    }
}

/// One decoded gRPC message frame formatted for Detail `Messages` / MCP inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcDecodedMessage {
    pub direction: Direction,
    pub index: usize,
    pub label: String,
    pub text: String,
    pub hint: Option<String>,
}

/// Combined request/response gRPC message stream for a flow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DecodedGrpcStream {
    pub messages: Vec<GrpcDecodedMessage>,
    pub truncated: bool,
}

fn format_grpc_payload(
    payload: &[u8],
    ct: Option<&str>,
    proto_decoded: Option<(String, Vec<u8>)>,
) -> (String, Option<String>) {
    if let Some((msg_name, json_bytes)) = proto_decoded
        && let Ok(text) = String::from_utf8(json_bytes)
    {
        return (text, Some(msg_name));
    }
    let ct_json = ct.is_some_and(|s| s.to_ascii_lowercase().contains("json"));
    if (ct_json || payload.starts_with(b"{") || payload.starts_with(b"["))
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(payload)
        && let Ok(pretty) = serde_json::to_string_pretty(&val)
    {
        return (pretty, None);
    }
    if payload.is_empty() {
        return ("(empty message, 0 B)".to_string(), None);
    }
    if let Some(wire) = decode_protobuf_wire(Some("application/protobuf"), payload) {
        return (wire, None);
    }
    if let Ok(text) = std::str::from_utf8(payload)
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return (text.to_string(), None);
    }
    (hex_dump_raw(payload), None)
}

fn decode_side_frames(
    direction: Direction,
    headers: &[(String, String)],
    body: &[u8],
    body_truncated: bool,
    out: &mut DecodedGrpcStream,
    mut proto_fn: impl FnMut(&[u8], bool) -> Option<(String, Vec<u8>)>,
) {
    if body.is_empty() {
        return;
    }
    let ct = content_type(headers);
    let grpc_enc = find_header_ci(headers, "grpc-encoding");
    let Some(split) = split_grpc_frames(body, grpc_enc) else {
        return;
    };
    let is_response = direction == Direction::Response;
    let arrow = if is_response { "←" } else { "→" };
    if split.truncated || body_truncated {
        out.truncated = true;
    }
    for frame in split.frames {
        let label = format!("{arrow} gRPC #{}", frame.index);
        let (text, hint) = match frame.payload {
            Ok(bytes) => {
                let proto = proto_fn(&bytes, is_response);
                format_grpc_payload(&bytes, ct, proto)
            }
            Err(err) => (format!("[{err}] ({} B)", frame.raw_len), None),
        };
        out.messages.push(GrpcDecodedMessage {
            direction,
            index: frame.index,
            label,
            text,
            hint,
        });
    }
}

/// Splits and decodes request/response gRPC frames without requiring `.proto` files (desktop + wasm32).
pub fn decode_grpc_messages(flow: &Flow) -> DecodedGrpcStream {
    let mut out = DecodedGrpcStream::default();
    if !is_grpc_flow(flow) {
        return out;
    }
    decode_side_frames(
        Direction::Request,
        &flow.request_headers,
        &flow.request_body,
        flow.request_truncated,
        &mut out,
        |_, _| None,
    );
    decode_side_frames(
        Direction::Response,
        &flow.response_headers,
        &flow.response_body,
        flow.response_truncated,
        &mut out,
        |_, _| None,
    );
    out
}

/// Splits and decodes request/response gRPC frames, integrating `.proto` schema decoding when matched.
#[cfg(not(target_arch = "wasm32"))]
pub fn decode_grpc_messages_with_proto(
    flow: &Flow,
    specs: &[crate::rules::ProtoSpec],
) -> DecodedGrpcStream {
    if specs.is_empty() {
        return decode_grpc_messages(flow);
    }
    let mut out = DecodedGrpcStream::default();
    if !is_grpc_flow(flow) {
        return out;
    }
    let flow_path = flow.path.as_str();
    let mut try_proto = |payload: &[u8], is_response: bool| {
        crate::proto_schema::decode_payload_with_specs(specs, flow_path, payload, is_response)
            .map(|decoded| (decoded.message_name, decoded.json_bytes))
    };
    decode_side_frames(
        Direction::Request,
        &flow.request_headers,
        &flow.request_body,
        flow.request_truncated,
        &mut out,
        &mut try_proto,
    );
    decode_side_frames(
        Direction::Response,
        &flow.response_headers,
        &flow.response_body,
        flow.response_truncated,
        &mut out,
        &mut try_proto,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Flow, FlowDraft, Protocol, Session};
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
    use std::io::Write;

    fn sample_grpc_flow() -> Flow {
        let mut session = Session::default();
        let id = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "grpc.vicanso.dev".into(),
            path: "/vicanso.Greeter/SayHello".into(),
            url: "https://grpc.vicanso.dev/vicanso.Greeter/SayHello".into(),
            request_headers: vec![("content-type".into(), "application/grpc".into())],
        });
        session.replace_response(
            id,
            200,
            vec![("content-type".into(), "application/grpc+proto".into())],
            Vec::new(),
        );
        session.get(id).expect("sample grpc flow").clone()
    }

    fn frame_bytes(compressed: bool, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(5 + payload.len());
        out.push(u8::from(compressed));
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn extracts_grpc_status_from_trailers_then_headers_and_decodes_message() {
        let mut flow = sample_grpc_flow();
        flow.response_headers
            .push(("grpc-status".into(), "0".into()));
        assert_eq!(grpc_status(&flow), Some(0));
        assert_eq!(grpc_status_name(0), Some("OK"));
        assert_eq!(grpc_status_name(16), Some("UNAUTHENTICATED"));
        assert_eq!(grpc_status_name(17), None);

        // Response trailers override headers when both exist.
        flow.set_response_trailers(vec![
            ("grpc-status".into(), "5".into()),
            (
                "grpc-message".into(),
                "user%20%2B%20item%20not%20found%21".into(),
            ),
        ]);
        assert_eq!(grpc_status(&flow), Some(5));
        assert_eq!(
            grpc_message(&flow).as_deref(),
            Some("user + item not found!")
        );
        assert_eq!(parse_grpc_status_code("not_found"), Some(5));
        assert_eq!(parse_grpc_status_code("13"), Some(13));
        assert_eq!(parse_grpc_status_code("ok"), Some(0));
    }

    #[test]
    fn splits_multiframe_and_compressed_grpc_bodies() {
        let p1 = b"\x08\x01\x12\x05hello";
        let p2 = b"\x08\x02\x12\x05world";

        // gzip
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(p2).unwrap();
        let gz_bytes = gz.finish().unwrap();

        let mut combined = frame_bytes(false, p1);
        combined.extend_from_slice(&frame_bytes(true, &gz_bytes));

        let split = split_grpc_frames(&combined, Some("gzip")).expect("split frames");
        assert_eq!(split.frames.len(), 2);
        assert!(!split.truncated);
        assert_eq!(split.frames[0].payload.as_deref(), Ok(&p1[..]));
        assert_eq!(split.frames[1].payload.as_deref(), Ok(&p2[..]));

        // deflate (zlib and raw)
        let mut z_enc = ZlibEncoder::new(Vec::new(), Compression::default());
        z_enc.write_all(p1).unwrap();
        assert_eq!(
            decompress_frame_payload(&z_enc.finish().unwrap(), Some("deflate")).as_deref(),
            Ok(&p1[..])
        );
        let mut raw_enc = DeflateEncoder::new(Vec::new(), Compression::default());
        raw_enc.write_all(p2).unwrap();
        assert_eq!(
            decompress_frame_payload(&raw_enc.finish().unwrap(), Some("deflate")).as_deref(),
            Ok(&p2[..])
        );

        #[cfg(not(target_arch = "wasm32"))]
        {
            let zstd_bytes = zstd::stream::encode_all(p1.as_slice(), 1).unwrap();
            assert_eq!(
                decompress_frame_payload(&zstd_bytes, Some("zstd")).as_deref(),
                Ok(&p1[..])
            );
            let mut br_bytes = Vec::new();
            {
                let mut br = brotli::CompressorWriter::new(&mut br_bytes, 4096, 5, 22);
                br.write_all(p2).unwrap();
            }
            assert_eq!(
                decompress_frame_payload(&br_bytes, Some("br")).as_deref(),
                Ok(&p2[..])
            );
        }
    }

    #[test]
    fn decodes_streaming_grpc_messages_for_detail_card() {
        let mut flow = sample_grpc_flow();
        let req1 = b"\x08\x2a";
        let req2 = b"\x08\x2b";
        let res1 = b"\x12\x05first";
        let res2 = b"\x12\x06second";
        flow.request_body = [frame_bytes(false, req1), frame_bytes(false, req2)].concat();
        flow.response_body = [frame_bytes(false, res1), frame_bytes(false, res2)].concat();

        let stream = decode_grpc_messages(&flow);
        assert_eq!(stream.messages.len(), 4);
        assert_eq!(stream.messages[0].label, "→ gRPC #1");
        assert!(stream.messages[0].text.contains("42"));
        assert_eq!(stream.messages[1].label, "→ gRPC #2");
        assert!(stream.messages[1].text.contains("43"));
        assert_eq!(stream.messages[2].label, "← gRPC #1");
        assert!(stream.messages[2].text.contains("\"first\""));
        assert_eq!(stream.messages[3].label, "← gRPC #2");
        assert!(stream.messages[3].text.contains("\"second\""));
    }
}
