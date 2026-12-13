//! RFC 1035 / 6762 / 6763 wire encoding and decoding for `_zniff._tcp.local.`.

use std::collections::HashSet;
use std::net::Ipv4Addr;

pub const MDNS_SERVICE_TYPE: &str = "_zniff._tcp.local.";
pub const DNSSD_ENUM_NAME: &str = "_services._dns-sd._udp.local.";
pub const MDNS_DEFAULT_TTL: u32 = 120;

const DNS_CLASS_IN: u16 = 0x0001;
const DNS_CLASS_CACHE_FLUSH: u16 = 0x8001;
const DNS_CLASS_MASK: u16 = 0x7FFF;

pub const DNS_TYPE_A: u16 = 1;
pub const DNS_TYPE_PTR: u16 = 12;
pub const DNS_TYPE_TXT: u16 = 16;
pub const DNS_TYPE_SRV: u16 = 33;
pub const DNS_TYPE_ANY: u16 = 255;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsQuestion {
    pub name: String,
    pub qtype: u16,
    pub qclass: u16,
    pub unicast_response: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdnsRData {
    A(Ipv4Addr),
    Ptr(String),
    Txt(Vec<(String, String)>),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: String,
    },
    Raw(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsRecord {
    pub name: String,
    pub rtype: u16,
    pub rclass: u16,
    pub cache_flush: bool,
    pub ttl: u32,
    pub rdata: MdnsRData,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsPacket {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<MdnsQuestion>,
    pub answers: Vec<MdnsRecord>,
    pub authorities: Vec<MdnsRecord>,
    pub additionals: Vec<MdnsRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsDecodeError(pub String);

impl std::fmt::Display for MdnsDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MdnsDecodeError {}

pub(crate) fn short_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if cleaned.is_empty() {
        "host".to_string()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

pub(crate) fn sanitize_dns_label(raw: &str, fallback: &str) -> String {
    let filtered: String = raw
        .chars()
        .filter(|&ch| !ch.is_control() && ch != '.')
        .collect();
    let trimmed = filtered.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let mut end = trimmed.len().min(63);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let out = trimmed[..end].trim();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out.to_string()
    }
}

pub(crate) fn sanitize_host_label(raw: &str, fallback: &str) -> String {
    let mapped: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = mapped.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(63).collect()
    }
}

pub(crate) fn sanitize_txt_value(raw: &str, fallback: &str) -> String {
    let clean: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        let mut end = trimmed.len().min(200);
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        trimmed[..end].to_string()
    }
}

pub(crate) fn encode_dns_name(buf: &mut Vec<u8>, fqdn: &str) {
    for label in fqdn.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        buf.push(len as u8);
        buf.extend_from_slice(&bytes[..len]);
    }
    buf.push(0);
}

fn encode_txt_rdata(pairs: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in pairs {
        let entry = format!("{k}={v}");
        let bytes = entry.as_bytes();
        let mut len = bytes.len().min(255);
        while len > 0 && !entry.is_char_boundary(len) {
            len -= 1;
        }
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    if out.is_empty() {
        out.push(0);
    }
    out
}

fn push_rr_header(buf: &mut Vec<u8>, name: &str, rtype: u16, class: u16, ttl: u32, rdlen: u16) {
    encode_dns_name(buf, name);
    buf.extend_from_slice(&rtype.to_be_bytes());
    buf.extend_from_slice(&class.to_be_bytes());
    buf.extend_from_slice(&ttl.to_be_bytes());
    buf.extend_from_slice(&rdlen.to_be_bytes());
}

pub(crate) fn push_ptr_rr(buf: &mut Vec<u8>, name: &str, target: &str, ttl: u32) {
    let mut rdata = Vec::new();
    encode_dns_name(&mut rdata, target);
    push_rr_header(
        buf,
        name,
        DNS_TYPE_PTR,
        DNS_CLASS_IN,
        ttl,
        rdata.len() as u16,
    );
    buf.extend_from_slice(&rdata);
}

pub(crate) fn push_srv_rr(buf: &mut Vec<u8>, instance: &str, host: &str, port: u16, ttl: u32) {
    let mut rdata = Vec::new();
    rdata.extend_from_slice(&0_u16.to_be_bytes());
    rdata.extend_from_slice(&0_u16.to_be_bytes());
    rdata.extend_from_slice(&port.to_be_bytes());
    encode_dns_name(&mut rdata, host);
    push_rr_header(
        buf,
        instance,
        DNS_TYPE_SRV,
        DNS_CLASS_CACHE_FLUSH,
        ttl,
        rdata.len() as u16,
    );
    buf.extend_from_slice(&rdata);
}

pub(crate) fn push_txt_rr(buf: &mut Vec<u8>, instance: &str, pairs: &[(String, String)], ttl: u32) {
    let rdata = encode_txt_rdata(pairs);
    push_rr_header(
        buf,
        instance,
        DNS_TYPE_TXT,
        DNS_CLASS_CACHE_FLUSH,
        ttl,
        rdata.len() as u16,
    );
    buf.extend_from_slice(&rdata);
}

pub(crate) fn push_a_rr(buf: &mut Vec<u8>, host: &str, ip: Ipv4Addr, ttl: u32) {
    push_rr_header(buf, host, DNS_TYPE_A, DNS_CLASS_CACHE_FLUSH, ttl, 4);
    buf.extend_from_slice(&ip.octets());
}

pub(crate) fn push_header(buf: &mut Vec<u8>, id: u16, flags: u16, counts: [u16; 4]) {
    buf.extend_from_slice(&id.to_be_bytes());
    buf.extend_from_slice(&flags.to_be_bytes());
    for count in counts {
        buf.extend_from_slice(&count.to_be_bytes());
    }
}

/// Builds a standard mDNS query packet asking for `qname` and `qtype`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn build_query_packet(qname: &str, qtype: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    push_header(&mut out, 0, 0x0000, [1, 0, 0, 0]);
    encode_dns_name(&mut out, qname);
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    out
}

pub(crate) fn normalize_fqdn(name: &str) -> String {
    let trimmed = name.trim().trim_end_matches('.');
    format!("{}.", trimmed.to_ascii_lowercase())
}

fn read_u16(bytes: &[u8], pos: &mut usize) -> Result<u16, MdnsDecodeError> {
    let slice = bytes
        .get(*pos..*pos + 2)
        .ok_or_else(|| MdnsDecodeError("unexpected EOF reading u16".into()))?;
    *pos += 2;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], pos: &mut usize) -> Result<u32, MdnsDecodeError> {
    let slice = bytes
        .get(*pos..*pos + 4)
        .ok_or_else(|| MdnsDecodeError("unexpected EOF reading u32".into()))?;
    *pos += 4;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decode_dns_name(bytes: &[u8], pos: &mut usize) -> Result<String, MdnsDecodeError> {
    let mut cursor = *pos;
    let mut jumped = false;
    let mut visited = HashSet::new();
    let mut labels = Vec::new();
    for _ in 0..64 {
        let len_byte = *bytes
            .get(cursor)
            .ok_or_else(|| MdnsDecodeError("unexpected EOF in DNS name".into()))?;
        if (len_byte & 0xC0) == 0xC0 {
            let next = *bytes
                .get(cursor + 1)
                .ok_or_else(|| MdnsDecodeError("truncated DNS pointer".into()))?;
            let ptr = usize::from(u16::from_be_bytes([len_byte & 0x3F, next]));
            if ptr >= bytes.len() || !visited.insert(ptr) {
                return Err(MdnsDecodeError("invalid or cyclic DNS pointer".into()));
            }
            if !jumped {
                *pos = cursor + 2;
                jumped = true;
            }
            cursor = ptr;
            continue;
        }
        if (len_byte & 0xC0) != 0 {
            return Err(MdnsDecodeError("unsupported DNS label bits".into()));
        }
        if len_byte == 0 {
            if !jumped {
                *pos = cursor + 1;
            }
            return Ok(if labels.is_empty() {
                ".".to_string()
            } else {
                format!("{}.", labels.join("."))
            });
        }
        let len = usize::from(len_byte);
        let label_bytes = bytes
            .get(cursor + 1..cursor + 1 + len)
            .ok_or_else(|| MdnsDecodeError("truncated DNS label".into()))?;
        labels.push(String::from_utf8_lossy(label_bytes).into_owned());
        cursor += 1 + len;
    }
    Err(MdnsDecodeError("DNS name exceeded label depth".into()))
}

fn decode_txt_rdata(raw: &[u8]) -> Result<Vec<(String, String)>, MdnsDecodeError> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < raw.len() {
        let len = usize::from(raw[idx]);
        idx += 1;
        let slice = raw
            .get(idx..idx + len)
            .ok_or_else(|| MdnsDecodeError("truncated TXT entry".into()))?;
        idx += len;
        if slice.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(slice);
        if let Some((k, v)) = text.split_once('=') {
            out.push((k.to_string(), v.to_string()));
        } else {
            out.push((text.into_owned(), String::new()));
        }
    }
    Ok(out)
}

fn decode_record(bytes: &[u8], pos: &mut usize) -> Result<MdnsRecord, MdnsDecodeError> {
    let name = decode_dns_name(bytes, pos)?;
    let rtype = read_u16(bytes, pos)?;
    let raw_class = read_u16(bytes, pos)?;
    let cache_flush = (raw_class & 0x8000) != 0;
    let rclass = raw_class & DNS_CLASS_MASK;
    let ttl = read_u32(bytes, pos)?;
    let rdlen = usize::from(read_u16(bytes, pos)?);
    let rdata_start = *pos;
    if rdata_start + rdlen > bytes.len() {
        return Err(MdnsDecodeError("truncated RDATA".into()));
    }
    let rdata = match rtype {
        DNS_TYPE_A if rdlen == 4 => {
            let s = &bytes[rdata_start..rdata_start + 4];
            *pos = rdata_start + 4;
            MdnsRData::A(Ipv4Addr::new(s[0], s[1], s[2], s[3]))
        }
        DNS_TYPE_PTR => {
            let mut inner = rdata_start;
            let target = decode_dns_name(bytes, &mut inner)?;
            *pos = rdata_start + rdlen;
            MdnsRData::Ptr(target)
        }
        DNS_TYPE_TXT => {
            let pairs = decode_txt_rdata(&bytes[rdata_start..rdata_start + rdlen])?;
            *pos = rdata_start + rdlen;
            MdnsRData::Txt(pairs)
        }
        DNS_TYPE_SRV if rdlen >= 6 => {
            let mut inner = rdata_start;
            let priority = read_u16(bytes, &mut inner)?;
            let weight = read_u16(bytes, &mut inner)?;
            let port = read_u16(bytes, &mut inner)?;
            let target = decode_dns_name(bytes, &mut inner)?;
            *pos = rdata_start + rdlen;
            MdnsRData::Srv {
                priority,
                weight,
                port,
                target,
            }
        }
        _ => {
            *pos = rdata_start + rdlen;
            MdnsRData::Raw(bytes[rdata_start..rdata_start + rdlen].to_vec())
        }
    };
    Ok(MdnsRecord {
        name,
        rtype,
        rclass,
        cache_flush,
        ttl,
        rdata,
    })
}

/// Decodes a raw mDNS UDP payload into structured DNS-SD records.
pub fn decode_mdns_packet(bytes: &[u8]) -> Result<MdnsPacket, MdnsDecodeError> {
    if bytes.len() < 12 {
        return Err(MdnsDecodeError("mDNS packet shorter than 12 bytes".into()));
    }
    let mut pos = 0;
    let id = read_u16(bytes, &mut pos)?;
    let flags = read_u16(bytes, &mut pos)?;
    let qd = usize::from(read_u16(bytes, &mut pos)?);
    let an = usize::from(read_u16(bytes, &mut pos)?);
    let ns = usize::from(read_u16(bytes, &mut pos)?);
    let ar = usize::from(read_u16(bytes, &mut pos)?);
    let mut questions = Vec::with_capacity(qd.min(32));
    for _ in 0..qd {
        let name = decode_dns_name(bytes, &mut pos)?;
        let qtype = read_u16(bytes, &mut pos)?;
        let raw_class = read_u16(bytes, &mut pos)?;
        questions.push(MdnsQuestion {
            name,
            qtype,
            qclass: raw_class & DNS_CLASS_MASK,
            unicast_response: (raw_class & 0x8000) != 0,
        });
    }
    let mut decode_section = |count: usize| -> Result<Vec<MdnsRecord>, MdnsDecodeError> {
        let mut out = Vec::with_capacity(count.min(32));
        for _ in 0..count {
            out.push(decode_record(bytes, &mut pos)?);
        }
        Ok(out)
    };
    let answers = decode_section(an)?;
    let authorities = decode_section(ns)?;
    let additionals = decode_section(ar)?;
    Ok(MdnsPacket {
        id,
        flags,
        questions,
        answers,
        authorities,
        additionals,
    })
}
