//! Pure-Rust NTLMv2 (MS-NLMP) authentication for upstream HTTP/HTTPS proxies.
//!
//! Implements RFC 1320 MD4, RFC 1321 MD5, RFC 2104 HMAC-MD5, Type 1 Negotiate,
//! Type 2 Challenge parsing, Type 3 Authenticate NTLMv2 response derivation, and
//! keep-alive HTTP `407 Proxy-Authenticate: NTLM / Negotiate` handshakes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use anyhow::{Result, anyhow};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use super::{
    Upstream, UpstreamKind, display_host, header_value, is_chunked, parse_head, read_exact,
    read_header_block, read_line, status_and_reason,
};

const NTLM_SIG: &[u8; 8] = b"NTLMSSP\0";

const NTLMSSP_NEGOTIATE_UNICODE: u32 = 0x0000_0001;
const NTLMSSP_NEGOTIATE_OEM: u32 = 0x0000_0002;
const NTLMSSP_REQUEST_TARGET: u32 = 0x0000_0004;
const NTLMSSP_NEGOTIATE_NTLM: u32 = 0x0000_0200;
const NTLMSSP_NEGOTIATE_ALWAYS_SIGN: u32 = 0x0000_8000;
const NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
const NTLMSSP_NEGOTIATE_TARGET_INFO: u32 = 0x0080_0000;
const NTLMSSP_NEGOTIATE_128: u32 = 0x2000_0000;
const NTLMSSP_NEGOTIATE_56: u32 = 0x8000_0000;

const NEGOTIATE_FLAGS: u32 = NTLMSSP_NEGOTIATE_UNICODE
    | NTLMSSP_NEGOTIATE_OEM
    | NTLMSSP_REQUEST_TARGET
    | NTLMSSP_NEGOTIATE_NTLM
    | NTLMSSP_NEGOTIATE_ALWAYS_SIGN
    | NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY
    | NTLMSSP_NEGOTIATE_128
    | NTLMSSP_NEGOTIATE_56;

const AUTH_BASE_FLAGS: u32 = NTLMSSP_NEGOTIATE_UNICODE
    | NTLMSSP_REQUEST_TARGET
    | NTLMSSP_NEGOTIATE_NTLM
    | NTLMSSP_NEGOTIATE_ALWAYS_SIGN
    | NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY
    | NTLMSSP_NEGOTIATE_128
    | NTLMSSP_NEGOTIATE_56;

const AV_EOL: u16 = 0x0000;
const AV_TIMESTAMP: u16 = 0x0007;

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Parsed NTLM credential components supporting `DOMAIN\user` and `user@domain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtlmCredentials {
    pub domain: String,
    pub user: String,
    pub password: String,
}

impl NtlmCredentials {
    /// Splits `DOMAIN\user` or `user@domain` into domain and username parts.
    pub fn parse(raw_user: &str, password: &str) -> Self {
        let (domain, user) = split_domain_user(raw_user);
        Self {
            domain: domain.to_string(),
            user: user.to_string(),
            password: password.to_string(),
        }
    }
}

/// Splits `DOMAIN\user` (prioritized) or non-empty `user@domain` UPN into `(domain, user)`.
pub fn split_domain_user(raw: &str) -> (&str, &str) {
    if let Some((dom, usr)) = raw.split_once('\\') {
        return (dom, usr);
    }
    if let Some((usr, dom)) = raw.split_once('@')
        && !usr.is_empty()
        && !dom.is_empty()
    {
        return (dom, usr);
    }
    ("", raw)
}

/// HTTP `Proxy-Authenticate` scheme carrying an NTLM token exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NtlmHttpScheme {
    Ntlm,
    Negotiate,
}

impl NtlmHttpScheme {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Ntlm => "NTLM",
            Self::Negotiate => "Negotiate",
        }
    }
}

/// Parsed Type 2 Challenge fields needed for Type 3 NTLMv2 computation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NtlmChallenge {
    pub(crate) server_challenge: [u8; 8],
    pub(crate) flags: u32,
    pub(crate) target_info: Vec<u8>,
    pub(crate) timestamp: Option<[u8; 8]>,
}

/// Result of inspecting HTTP `407` `Proxy-Authenticate` headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProxyAuthPrompt {
    Initiate(NtlmHttpScheme),
    Challenge(NtlmHttpScheme, NtlmChallenge),
}

/// Encodes `s` as little-endian UTF-16 bytes (`UNICODE(s)` in MS-NLMP).
pub(crate) fn encode_utf16le(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn md_pad(data: &[u8]) -> Vec<u8> {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());
    padded
}

fn parse_le_words(block: &[u8; 64]) -> [u32; 16] {
    let mut x = [0_u32; 16];
    let (chunks, _) = block.as_chunks::<4>();
    for (dst, src) in x.iter_mut().zip(chunks) {
        *dst = u32::from_le_bytes(*src);
    }
    x
}

/// RFC 1320 MD4 digest over `data`.
pub(crate) fn md4(data: &[u8]) -> [u8; 16] {
    let padded = md_pad(data);
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let x = parse_le_words(block);
        let [mut a, mut b, mut c, mut d] = state;
        for col in 0..4 {
            let i = col * 4;
            a = rot(a, md4_f(b, c, d), x[i], 3);
            d = rot(d, md4_f(a, b, c), x[i + 1], 7);
            c = rot(c, md4_f(d, a, b), x[i + 2], 11);
            b = rot(b, md4_f(c, d, a), x[i + 3], 19);
        }
        for col in 0..4 {
            const C2: u32 = 0x5a82_7999;
            a = rot(a, md4_g(b, c, d), x[col].wrapping_add(C2), 3);
            d = rot(d, md4_g(a, b, c), x[col + 4].wrapping_add(C2), 5);
            c = rot(c, md4_g(d, a, b), x[col + 8].wrapping_add(C2), 9);
            b = rot(b, md4_g(c, d, a), x[col + 12].wrapping_add(C2), 13);
        }
        for idx in [0, 2, 1, 3] {
            const C3: u32 = 0x6ed9_eba1;
            a = rot(a, b ^ c ^ d, x[idx].wrapping_add(C3), 3);
            d = rot(d, a ^ b ^ c, x[idx + 8].wrapping_add(C3), 9);
            c = rot(c, d ^ a ^ b, x[idx + 4].wrapping_add(C3), 11);
            b = rot(b, c ^ d ^ a, x[idx + 12].wrapping_add(C3), 15);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    words_to_bytes(state)
}

#[inline]
fn rot(base: u32, m: u32, xk: u32, s: u32) -> u32 {
    base.wrapping_add(m).wrapping_add(xk).rotate_left(s)
}

#[inline]
fn md4_f(x: u32, y: u32, z: u32) -> u32 {
    (x & y) | (!x & z)
}

#[inline]
fn md4_g(x: u32, y: u32, z: u32) -> u32 {
    (x & y) | (x & z) | (y & z)
}

/// RFC 1321 MD5 digest over `data`.
pub(crate) fn md5(data: &[u8]) -> [u8; 16] {
    #[rustfmt::skip]
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    #[rustfmt::skip]
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let padded = md_pad(data);
    let mut state = [0x6745_2301_u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let x = parse_le_words(block);
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(x[g])
                    .rotate_left(S[i]),
            );
            a = d;
            d = c;
            c = b;
            b = next;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    words_to_bytes(state)
}

fn words_to_bytes(state: [u32; 4]) -> [u8; 16] {
    let mut out = [0_u8; 16];
    for (idx, w) in state.iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// RFC 2104 HMAC-MD5 keyed digest.
pub(crate) fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut k_pad = [0_u8; 64];
    if key.len() > 64 {
        k_pad[..16].copy_from_slice(&md5(key));
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for byte in k_pad {
        inner.push(byte ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = md5(&inner);

    let mut outer = Vec::with_capacity(64 + 16);
    for byte in k_pad {
        outer.push(byte ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    md5(&outer)
}

/// MS-NLMP 3.3.2 `NTOWFv2(Passwd, User, UserDom)`.
pub(crate) fn ntowfv2(password: &str, user: &str, domain: &str) -> [u8; 16] {
    let nt_hash = md4(&encode_utf16le(password));
    let mut identity = user.to_uppercase();
    identity.push_str(domain);
    hmac_md5(&nt_hash, &encode_utf16le(&identity))
}

/// Builds an NTLM Type 1 (`NEGOTIATE_MESSAGE`) payload.
pub(crate) fn negotiate_message() -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(NTLM_SIG);
    out.extend_from_slice(&1_u32.to_le_bytes());
    out.extend_from_slice(&NEGOTIATE_FLAGS.to_le_bytes());
    out.extend_from_slice(&[0_u8; 16]);
    out
}

/// Builds `Proxy-Authorization` value for Type 1 (`NTLM <b64>` or `Negotiate <b64>`).
pub(crate) fn negotiate_auth_header(scheme: NtlmHttpScheme) -> String {
    format!(
        "{} {}",
        scheme.as_str(),
        crate::session::base64_encode(&negotiate_message())
    )
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| anyhow!("NTLM 消息截断"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| anyhow!("NTLM 消息截断"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_sec_buf(bytes: &[u8], field_offset: usize) -> Result<&[u8]> {
    let len = usize::from(read_u16_le(bytes, field_offset)?);
    let offset = read_u32_le(bytes, field_offset + 4)? as usize;
    if len == 0 {
        return Ok(&[]);
    }
    let end = offset
        .checked_add(len)
        .ok_or_else(|| anyhow!("NTLM 字段偏移溢出"))?;
    bytes
        .get(offset..end)
        .ok_or_else(|| anyhow!("NTLM 字段越界"))
}

/// Parses an NTLM Type 2 (`CHALLENGE_MESSAGE`) blob.
pub(crate) fn parse_challenge(bytes: &[u8]) -> Result<NtlmChallenge> {
    if bytes.len() < 32 || &bytes[..8] != NTLM_SIG || read_u32_le(bytes, 8)? != 2 {
        anyhow::bail!("无效 NTLM Type 2 Challenge");
    }
    let flags = read_u32_le(bytes, 20)?;
    let mut server_challenge = [0_u8; 8];
    server_challenge.copy_from_slice(&bytes[24..32]);

    let mut target_info = Vec::new();
    let mut timestamp = None;
    if flags & NTLMSSP_NEGOTIATE_TARGET_INFO != 0 && bytes.len() >= 48 {
        let raw_info = read_sec_buf(bytes, 40)?;
        let mut cursor = 0usize;
        let mut saw_eol = false;
        while cursor < raw_info.len() {
            let av_id = read_u16_le(raw_info, cursor)?;
            let av_len = usize::from(read_u16_le(raw_info, cursor + 2)?);
            let val_start = cursor + 4;
            let val_end = val_start
                .checked_add(av_len)
                .ok_or_else(|| anyhow!("NTLM AV_PAIR 溢出"))?;
            let val = raw_info
                .get(val_start..val_end)
                .ok_or_else(|| anyhow!("NTLM AV_PAIR 越界"))?;
            cursor = val_end;
            if av_id == AV_EOL {
                saw_eol = true;
                break;
            }
            if av_id == AV_TIMESTAMP && val.len() == 8 {
                let mut ts = [0_u8; 8];
                ts.copy_from_slice(val);
                timestamp = Some(ts);
            }
        }
        target_info.extend_from_slice(&raw_info[..cursor]);
        if !saw_eol {
            target_info.extend_from_slice(&[0_u8; 4]);
        }
    }
    if target_info.is_empty() {
        target_info.extend_from_slice(&[0_u8; 4]);
    }

    Ok(NtlmChallenge {
        server_challenge,
        flags,
        target_info,
        timestamp,
    })
}

fn current_filetime_le_bytes() -> [u8; 8] {
    let dur = crate::clock::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let unix_100ns = dur
        .as_secs()
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(dur.subsec_nanos() / 100));
    unix_100ns
        .saturating_add(116_444_736_000_000_000)
        .to_le_bytes()
}

fn generate_client_challenge(server_challenge: [u8; 8]) -> [u8; 8] {
    let seq = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = crate::clock::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut seed = Vec::with_capacity(32);
    seed.extend_from_slice(&server_challenge);
    seed.extend_from_slice(&seq.to_le_bytes());
    seed.extend_from_slice(&nanos.to_le_bytes());
    let digest = hmac_md5(&server_challenge, &seed);
    let mut out = [0_u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

fn append_sec_buf_header(out: &mut Vec<u8>, len: usize, offset: usize) {
    let len16 = u16::try_from(len).unwrap_or(u16::MAX);
    let off32 = u32::try_from(offset).unwrap_or(u32::MAX);
    out.extend_from_slice(&len16.to_le_bytes());
    out.extend_from_slice(&len16.to_le_bytes());
    out.extend_from_slice(&off32.to_le_bytes());
}

/// Builds a deterministic NTLM Type 3 (`AUTHENTICATE_MESSAGE`) blob using explicit
/// `client_challenge`, `timestamp`, and `workstation` parameters (MS-NLMP 3.3.2).
pub(crate) fn authenticate_message_with_params(
    creds: &NtlmCredentials,
    challenge: &NtlmChallenge,
    client_challenge: [u8; 8],
    timestamp: [u8; 8],
    workstation: &str,
) -> Result<Vec<u8>> {
    let response_key_nt = ntowfv2(&creds.password, &creds.user, &creds.domain);
    let mut temp = Vec::with_capacity(32 + challenge.target_info.len());
    temp.extend_from_slice(&[0x01, 0x01, 0, 0, 0, 0, 0, 0]);
    temp.extend_from_slice(&timestamp);
    temp.extend_from_slice(&client_challenge);
    temp.extend_from_slice(&[0, 0, 0, 0]);
    temp.extend_from_slice(&challenge.target_info);
    temp.extend_from_slice(&[0, 0, 0, 0]);

    let mut proof_input = Vec::with_capacity(8 + temp.len());
    proof_input.extend_from_slice(&challenge.server_challenge);
    proof_input.extend_from_slice(&temp);
    let nt_proof_str = hmac_md5(&response_key_nt, &proof_input);

    let mut nt_response = Vec::with_capacity(16 + temp.len());
    nt_response.extend_from_slice(&nt_proof_str);
    nt_response.extend_from_slice(&temp);

    let lm_response = if challenge.timestamp.is_some() {
        vec![0_u8; 24]
    } else {
        let mut lm_input = Vec::with_capacity(16);
        lm_input.extend_from_slice(&challenge.server_challenge);
        lm_input.extend_from_slice(&client_challenge);
        let lm_hash = hmac_md5(&response_key_nt, &lm_input);
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&lm_hash);
        out.extend_from_slice(&client_challenge);
        out
    };

    let domain_bytes = encode_utf16le(&creds.domain);
    let user_bytes = encode_utf16le(&creds.user);
    let workstation_bytes = encode_utf16le(workstation);

    let lm_off = 64usize;
    let nt_off = lm_off + lm_response.len();
    let dom_off = nt_off + nt_response.len();
    let user_off = dom_off + domain_bytes.len();
    let ws_off = user_off + user_bytes.len();
    let payload_end = ws_off + workstation_bytes.len();

    let mut flags = AUTH_BASE_FLAGS;
    if challenge.flags & NTLMSSP_NEGOTIATE_TARGET_INFO != 0 || !challenge.target_info.is_empty() {
        flags |= NTLMSSP_NEGOTIATE_TARGET_INFO;
    }

    let mut msg = Vec::with_capacity(payload_end);
    msg.extend_from_slice(NTLM_SIG);
    msg.extend_from_slice(&3_u32.to_le_bytes());
    append_sec_buf_header(&mut msg, lm_response.len(), lm_off);
    append_sec_buf_header(&mut msg, nt_response.len(), nt_off);
    append_sec_buf_header(&mut msg, domain_bytes.len(), dom_off);
    append_sec_buf_header(&mut msg, user_bytes.len(), user_off);
    append_sec_buf_header(&mut msg, workstation_bytes.len(), ws_off);
    append_sec_buf_header(&mut msg, 0, payload_end);
    msg.extend_from_slice(&flags.to_le_bytes());
    msg.extend_from_slice(&lm_response);
    msg.extend_from_slice(&nt_response);
    msg.extend_from_slice(&domain_bytes);
    msg.extend_from_slice(&user_bytes);
    msg.extend_from_slice(&workstation_bytes);
    Ok(msg)
}

/// Builds `Proxy-Authorization` value for Type 3 (`NTLM <b64>` or `Negotiate <b64>`).
pub(crate) fn authenticate_auth_header(
    scheme: NtlmHttpScheme,
    creds: &NtlmCredentials,
    challenge: &NtlmChallenge,
) -> Result<String> {
    let client_challenge = generate_client_challenge(challenge.server_challenge);
    let timestamp = challenge
        .timestamp
        .unwrap_or_else(current_filetime_le_bytes);
    let blob =
        authenticate_message_with_params(creds, challenge, client_challenge, timestamp, "ZNIFF")?;
    Ok(format!(
        "{} {}",
        scheme.as_str(),
        crate::session::base64_encode(&blob)
    ))
}

fn split_auth_clauses(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    for (idx, ch) in value.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                let piece = value[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = value[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn extract_embedded_ntlm(raw: &[u8]) -> Option<&[u8]> {
    if raw.starts_with(NTLM_SIG) {
        return Some(raw);
    }
    memchr::memmem::find(raw, NTLM_SIG).map(|idx| &raw[idx..])
}

/// Extracts `NTLM` (prioritized) or NTLM-capable `Negotiate` prompt from HTTP `407` headers.
pub(crate) fn parse_proxy_authenticate_ntlm(
    headers: &[(String, String)],
) -> Option<ProxyAuthPrompt> {
    let mut negotiate_fallback: Option<ProxyAuthPrompt> = None;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("proxy-authenticate") {
            continue;
        }
        for clause in split_auth_clauses(value) {
            let trimmed = clause.trim();
            if trimmed.eq_ignore_ascii_case("ntlm") {
                return Some(ProxyAuthPrompt::Initiate(NtlmHttpScheme::Ntlm));
            }
            if trimmed.len() > 5
                && trimmed[..4].eq_ignore_ascii_case("ntlm")
                && trimmed.as_bytes()[4].is_ascii_whitespace()
            {
                let b64 = trimmed[4..].trim();
                if let Some(raw) = crate::session::base64_decode(b64)
                    && let Ok(chal) = parse_challenge(&raw)
                {
                    return Some(ProxyAuthPrompt::Challenge(NtlmHttpScheme::Ntlm, chal));
                }
            }
            if trimmed.eq_ignore_ascii_case("negotiate") && negotiate_fallback.is_none() {
                negotiate_fallback = Some(ProxyAuthPrompt::Initiate(NtlmHttpScheme::Negotiate));
            } else if trimmed.len() > 10
                && trimmed[..9].eq_ignore_ascii_case("negotiate")
                && trimmed.as_bytes()[9].is_ascii_whitespace()
            {
                let b64 = trimmed[9..].trim();
                if let Some(raw) = crate::session::base64_decode(b64)
                    && let Some(ntlm_bytes) = extract_embedded_ntlm(&raw)
                    && let Ok(chal) = parse_challenge(ntlm_bytes)
                {
                    negotiate_fallback =
                        Some(ProxyAuthPrompt::Challenge(NtlmHttpScheme::Negotiate, chal));
                }
            }
        }
    }
    negotiate_fallback
}

/// Drains the body of an intermediate HTTP `407` response so the TCP/TLS stream stays framed
/// for the next request in a keep-alive NTLM handshake.
pub(crate) async fn drain_http_response_body<S>(
    stream: &mut S,
    headers: &[(String, String)],
    rest: Vec<u8>,
) -> Result<()>
where
    S: AsyncRead + Unpin,
{
    if is_chunked(headers) {
        let mut prefixed = super::Prefixed {
            prefix: rest,
            pos: 0,
            inner: stream,
        };
        loop {
            let size_line = read_line(&mut prefixed).await?;
            let text = String::from_utf8_lossy(&size_line);
            let size =
                usize::from_str_radix(text.trim().split(';').next().unwrap_or("0").trim(), 16)
                    .unwrap_or(0);
            if size == 0 {
                loop {
                    let trailer = read_line(&mut prefixed).await?;
                    if trailer == b"\r\n" {
                        return Ok(());
                    }
                }
            }
            let _ = read_exact(&mut prefixed, size).await?;
            let crlf = read_exact(&mut prefixed, 2).await?;
            if &crlf != b"\r\n" {
                anyhow::bail!("407 分块响应格式错误");
            }
        }
    }
    if let Some(len_str) = header_value(headers, "content-length")
        && let Ok(len) = len_str.trim().parse::<usize>()
    {
        let missing = len.saturating_sub(rest.len());
        if missing > 0 {
            let _ = read_exact(stream, missing).await?;
        }
    }
    Ok(())
}

fn response_closes_connection(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(k, v)| {
        (k.eq_ignore_ascii_case("connection") || k.eq_ignore_ascii_case("proxy-connection"))
            && v.eq_ignore_ascii_case("close")
    })
}

/// Performs HTTP `CONNECT` against an HTTP/HTTPS/NTLM upstream proxy, transparently handling
/// `407 Proxy-Authenticate: NTLM / Negotiate` challenges over the same keep-alive connection.
pub(crate) async fn connect_http_upstream<S>(
    stream: &mut S,
    host: &str,
    port: u16,
    upstream: &Upstream,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let connect_authority = format!("{}:{port}", display_host(host));
    let mut auth_header = if upstream.kind == UpstreamKind::Ntlm {
        if upstream.ntlm_creds.is_none() {
            anyhow::bail!("NTLM 上游代理需要用户名和密码");
        }
        Some(negotiate_auth_header(NtlmHttpScheme::Ntlm))
    } else {
        upstream.auth_header.clone()
    };
    let mut sent_type1 = upstream.kind == UpstreamKind::Ntlm;
    let mut sent_type3 = false;

    for _ in 0..4 {
        let auth_line = auth_header
            .as_deref()
            .map(|auth| format!("Proxy-Authorization: {auth}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "CONNECT {connect_authority} HTTP/1.1\r\nHost: {connect_authority}\r\n{auth_line}\r\n"
        );
        stream.write_all(req.as_bytes()).await?;
        let (head_bytes, rest) = read_header_block(stream).await?;
        let head = parse_head(&head_bytes)?;
        let (status, _) = status_and_reason(&head.start);
        if (200..300).contains(&status) {
            if !rest.is_empty() {
                anyhow::bail!("上游 CONNECT 响应带了多余字节");
            }
            return Ok(());
        }
        if status == 407
            && let Some(prompt) = parse_proxy_authenticate_ntlm(&head.headers)
        {
            let Some(creds) = upstream.ntlm_creds.as_ref() else {
                anyhow::bail!("上游代理要求 NTLM 认证，但未配置凭据");
            };
            if response_closes_connection(&head.headers) {
                anyhow::bail!("上游代理在 407 NTLM 握手中关闭了连接");
            }
            drain_http_response_body(stream, &head.headers, rest).await?;
            match prompt {
                ProxyAuthPrompt::Initiate(scheme) => {
                    if sent_type3 || sent_type1 {
                        anyhow::bail!("上游代理 NTLM 协商未推进 (407)");
                    }
                    auth_header = Some(negotiate_auth_header(scheme));
                    sent_type1 = true;
                    continue;
                }
                ProxyAuthPrompt::Challenge(scheme, chal) => {
                    if sent_type3 {
                        anyhow::bail!("上游代理 NTLM 认证被拒绝 (407)");
                    }
                    auth_header = Some(authenticate_auth_header(scheme, creds, &chal)?);
                    sent_type3 = true;
                    continue;
                }
            }
        }
        anyhow::bail!("上游代理拒绝 CONNECT: {}", head.start.trim());
    }
    anyhow::bail!("上游代理 NTLM CONNECT 握手超过最大轮次")
}

/// Completes a `ProxyAuthPrompt` using pre-built `Type 1` probe bytes when `Initiate`
/// is returned (or directly derives `Type 3` for `Challenge`). Returns the Type 3 header value.
pub(crate) async fn resolve_ntlm_407_with_probe<S>(
    stream: &mut S,
    creds: &NtlmCredentials,
    initial_prompt: ProxyAuthPrompt,
    type1_probe_request: Option<&[u8]>,
    step_timeout: Option<std::time::Duration>,
) -> Result<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match initial_prompt {
        ProxyAuthPrompt::Challenge(scheme, chal) => authenticate_auth_header(scheme, creds, &chal),
        ProxyAuthPrompt::Initiate(_) => {
            let probe = type1_probe_request.ok_or_else(|| anyhow!("缺少 NTLM Type 1 探测请求"))?;
            stream.write_all(probe).await?;
            let (head_bytes, rest) =
                super::read_header_block_with_timeout(stream, step_timeout).await?;
            let head = parse_head(&head_bytes)?;
            let (status, _) = status_and_reason(&head.start);
            if status != 407 {
                anyhow::bail!(
                    "上游代理 NTLM 握手预期 407 Challenge，实际返回 {}",
                    head.start.trim()
                );
            }
            if response_closes_connection(&head.headers) {
                anyhow::bail!("上游代理在 407 NTLM Challenge 阶段关闭了连接");
            }
            drain_http_response_body(stream, &head.headers, rest).await?;
            match parse_proxy_authenticate_ntlm(&head.headers) {
                Some(ProxyAuthPrompt::Challenge(chal_scheme, chal)) => {
                    authenticate_auth_header(chal_scheme, creds, &chal)
                }
                _ => anyhow::bail!("上游代理 407 响应未携带有效 NTLM Type 2 Challenge"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn rfc1320_md4_and_rfc1321_md5_and_rfc2202_hmac_md5_vectors() {
        assert_eq!(hex(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(&md4(b"a")), "bde52cb31de33e46245e05fbdbd6fb24");
        assert_eq!(hex(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(
            hex(&md4(b"message digest")),
            "d9130a8164549fe818874806e1c7014b"
        );
        assert_eq!(
            hex(&md4(b"abcdefghijklmnopqrstuvwxyz")),
            "d79e1c308aa5bbcdeea8ed63df412da9"
        );

        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"a")), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex(&md5(b"message digest")),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        assert_eq!(
            hex(&md5(b"abcdefghijklmnopqrstuvwxyz")),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );

        assert_eq!(
            hex(&hmac_md5(b"Jefe", b"what do ya want for nothing?")),
            "750c783e6ab0b503eaa86e310a5db738"
        );
        assert_eq!(
            hex(&hmac_md5(&[0x0b; 16], b"Hi There")),
            "9294727a3638bb1c13f48ef8158bfc9d"
        );
    }

    #[test]
    fn splits_domain_user_and_derives_ms_nlmp_section_4_2_4_vectors() {
        assert_eq!(
            NtlmCredentials::parse(r"CORP\alice", "p1"),
            NtlmCredentials {
                domain: "CORP".into(),
                user: "alice".into(),
                password: "p1".into(),
            }
        );
        assert_eq!(
            NtlmCredentials::parse("alice@corp.vicanso.dev", "p2"),
            NtlmCredentials {
                domain: "corp.vicanso.dev".into(),
                user: "alice".into(),
                password: "p2".into(),
            }
        );
        assert_eq!(
            NtlmCredentials::parse("alice", "p3"),
            NtlmCredentials {
                domain: String::new(),
                user: "alice".into(),
                password: "p3".into(),
            }
        );

        // MS-NLMP 4.2.4.1.1 NTOWFv2("Password", "User", "Domain")
        let response_key_nt = ntowfv2("Password", "User", "Domain");
        assert_eq!(hex(&response_key_nt), "0c868a403bfd7a93a3001ef22ef02e3f");

        // MS-NLMP 4.2.4 Challenge TargetInfo:
        // MsvAvNbDomainName ("Domain") + MsvAvNbComputerName ("Server") + MsvAvEOL
        let mut av_pairs = Vec::new();
        let dom = encode_utf16le("Domain");
        av_pairs.extend_from_slice(&2_u16.to_le_bytes());
        av_pairs.extend_from_slice(&(dom.len() as u16).to_le_bytes());
        av_pairs.extend_from_slice(&dom);
        let srv = encode_utf16le("Server");
        av_pairs.extend_from_slice(&1_u16.to_le_bytes());
        av_pairs.extend_from_slice(&(srv.len() as u16).to_le_bytes());
        av_pairs.extend_from_slice(&srv);
        av_pairs.extend_from_slice(&[0_u8; 4]);

        let chal = NtlmChallenge {
            server_challenge: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef],
            flags: NTLMSSP_NEGOTIATE_TARGET_INFO | NTLMSSP_NEGOTIATE_UNICODE,
            target_info: av_pairs,
            timestamp: None,
        };
        let creds = NtlmCredentials::parse(r"Domain\User", "Password");
        let type3 =
            authenticate_message_with_params(&creds, &chal, [0xaa; 8], [0x00; 8], "COMPUTER")
                .unwrap();
        let nt_buf = read_sec_buf(&type3, 20).unwrap();
        // MS-NLMP 4.2.4.2.2 NTProofStr
        assert_eq!(hex(&nt_buf[..16]), "68cd0ab851e51c96aabc927bebef6a1c");
        assert_eq!(&type3[..12], b"NTLMSSP\0\x03\0\0\0");
        assert_eq!(read_sec_buf(&type3, 28).unwrap(), encode_utf16le("Domain"));
        assert_eq!(read_sec_buf(&type3, 36).unwrap(), encode_utf16le("User"));
        assert_eq!(
            read_sec_buf(&type3, 44).unwrap(),
            encode_utf16le("COMPUTER")
        );
    }

    #[test]
    fn type1_and_type2_roundtrip_and_proxy_authenticate_parsing() {
        let t1 = negotiate_message();
        assert_eq!(t1.len(), 32);
        assert_eq!(&t1[..12], b"NTLMSSP\0\x01\0\0\0");

        let mut raw_t2 = vec![0_u8; 48];
        raw_t2[..8].copy_from_slice(NTLM_SIG);
        raw_t2[8..12].copy_from_slice(&2_u32.to_le_bytes());
        let flags = NTLMSSP_NEGOTIATE_UNICODE | NTLMSSP_NEGOTIATE_TARGET_INFO;
        raw_t2[20..24].copy_from_slice(&flags.to_le_bytes());
        raw_t2[24..32].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mut av = Vec::new();
        av.extend_from_slice(&7_u16.to_le_bytes());
        av.extend_from_slice(&8_u16.to_le_bytes());
        av.extend_from_slice(&[9, 8, 7, 6, 5, 4, 3, 2]);
        av.extend_from_slice(&[0_u8; 4]);
        raw_t2[40..42].copy_from_slice(&(av.len() as u16).to_le_bytes());
        raw_t2[42..44].copy_from_slice(&(av.len() as u16).to_le_bytes());
        raw_t2[44..48].copy_from_slice(&48_u32.to_le_bytes());
        raw_t2.extend_from_slice(&av);

        let b64 = crate::session::base64_encode(&raw_t2);
        let hdrs = vec![
            (
                "Proxy-Authenticate".into(),
                "Basic realm=\"p\", Negotiate".into(),
            ),
            ("Proxy-Authenticate".into(), format!("NTLM {b64}")),
        ];
        match parse_proxy_authenticate_ntlm(&hdrs).unwrap() {
            ProxyAuthPrompt::Challenge(NtlmHttpScheme::Ntlm, chal) => {
                assert_eq!(chal.server_challenge, [1, 2, 3, 4, 5, 6, 7, 8]);
                assert_eq!(chal.timestamp, Some([9, 8, 7, 6, 5, 4, 3, 2]));
            }
            other => panic!("expected Challenge(Ntlm), got {other:?}"),
        }
        let neg_hdrs = vec![("Proxy-Authenticate".into(), "Negotiate".into())];
        assert_eq!(
            parse_proxy_authenticate_ntlm(&neg_hdrs),
            Some(ProxyAuthPrompt::Initiate(NtlmHttpScheme::Negotiate))
        );
    }
}
