//! Low-level PKCS#12 KDF, MAC, PBES2 / legacy PBE decryption, and DER helpers.

use std::num::NonZeroU32;

use aes::cipher::{
    Array, BlockCipherDecrypt, BlockCipherEncrypt, BlockSizeUser, KeyInit, consts::U16,
};
use aes::{Aes128, Aes192, Aes256};
use anyhow::{Context, Result, bail};
use ring::digest::{self, SHA1_FOR_LEGACY_USE_ONLY, SHA256, SHA384, SHA512};
use ring::hmac::{self, HMAC_SHA1_FOR_LEGACY_USE_ONLY, HMAC_SHA256, HMAC_SHA384, HMAC_SHA512};
use ring::pbkdf2::{
    self, PBKDF2_HMAC_SHA1, PBKDF2_HMAC_SHA256, PBKDF2_HMAC_SHA384, PBKDF2_HMAC_SHA512,
};
use ring::rand::{SecureRandom, SystemRandom};

use crate::ca::read_der_tlv;

const P12_EXPORT_ITERATIONS: u32 = 10_000;
const MAX_P12_ITERATIONS: u32 = 2_000_000;

const OID_PBES2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x05, 0x0d];
const OID_PBKDF2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x05, 0x0c];
const OID_HMAC_SHA1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x07];
const OID_HMAC_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x09];
const OID_HMAC_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x0a];
const OID_HMAC_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x0b];
const OID_AES128_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x02];
const OID_AES192_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x16];
const OID_AES256_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x2a];
const OID_SHA1: &[u8] = &[0x2b, 0x0e, 0x03, 0x02, 0x1a];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];
const OID_PBE_SHA_3DES: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x01, 0x03];
const OID_PBE_SHA_2DES: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x01, 0x04];
const OID_PBE_SHA_RC2_128: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x01, 0x05];
const OID_PBE_SHA_RC2_40: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x01, 0x06];

type HashSpec = (
    usize,
    usize,
    &'static digest::Algorithm,
    hmac::Algorithm,
    pbkdf2::Algorithm,
);

pub(super) fn expect_tlv<'a>(
    input: &'a [u8],
    expected_tag: u8,
    ctx: &str,
) -> Result<(&'a [u8], &'a [u8])> {
    let (tag, body, rest) = read_der_tlv(input).with_context(|| format!("{ctx} DER 解析失败"))?;
    if tag != expected_tag {
        bail!("{ctx} DER 标签错误 (期望 0x{expected_tag:02x}, 实际 0x{tag:02x})");
    }
    Ok((body, rest))
}

pub(super) fn expect_tlv_exact<'a>(
    input: &'a [u8],
    expected_tag: u8,
    ctx: &str,
) -> Result<&'a [u8]> {
    let (body, rest) = expect_tlv(input, expected_tag, ctx)?;
    if !rest.is_empty() {
        bail!("{ctx} 包含多余尾随字节");
    }
    Ok(body)
}

fn hash_spec_for_oid(oid: &[u8]) -> Result<HashSpec> {
    match oid {
        OID_SHA1 | OID_HMAC_SHA1 => Ok((
            64,
            20,
            &SHA1_FOR_LEGACY_USE_ONLY,
            HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            PBKDF2_HMAC_SHA1,
        )),
        OID_SHA256 | OID_HMAC_SHA256 => Ok((64, 32, &SHA256, HMAC_SHA256, PBKDF2_HMAC_SHA256)),
        OID_SHA384 | OID_HMAC_SHA384 => Ok((128, 48, &SHA384, HMAC_SHA384, PBKDF2_HMAC_SHA384)),
        OID_SHA512 | OID_HMAC_SHA512 => Ok((128, 64, &SHA512, HMAC_SHA512, PBKDF2_HMAC_SHA512)),
        _ => bail!("不支持的 PKCS#12 摘要/PRF 算法"),
    }
}

pub(super) fn verify_mac_data(
    mac_body: &[u8],
    password: &str,
    auth_safe_bytes: &[u8],
) -> Result<()> {
    let (di_body, rest) = expect_tlv(mac_body, 0x30, "MacData DigestInfo")?;
    let (alg_body, di_rest) = expect_tlv(di_body, 0x30, "DigestInfo AlgorithmIdentifier")?;
    let spec = hash_spec_for_oid(expect_tlv(alg_body, 0x06, "DigestInfo OID")?.0)?;
    let mac_digest = expect_tlv_exact(di_rest, 0x04, "DigestInfo digest")?;
    let (mac_salt, rest) = expect_tlv(rest, 0x04, "MacData macSalt")?;
    let iters = parse_optional_iterations(rest)?;
    let mac_key = pkcs12_kdf(
        spec,
        &bmp_password_bytes(password),
        mac_salt,
        3,
        iters,
        spec.1,
    );
    hmac::verify(
        &hmac::Key::new(spec.3, &mac_key),
        auth_safe_bytes,
        mac_digest,
    )
    .map_err(|_| anyhow::anyhow!("PKCS#12 口令错误或完整性校验失败"))
}

fn parse_optional_iterations(rest: &[u8]) -> Result<u32> {
    if rest.is_empty() {
        return Ok(1);
    }
    let iters = der_u64(expect_tlv_exact(rest, 0x02, "iterations")?)
        .context("iterations INTEGER 超出范围")?;
    if iters == 0 || iters > u64::from(MAX_P12_ITERATIONS) {
        bail!("PKCS#12 迭代次数超出安全范围: {iters}");
    }
    Ok(iters as u32)
}

pub(super) fn decrypt_pbe_algorithm(
    alg_body: &[u8],
    ciphertext: &[u8],
    password: &str,
) -> Result<Vec<u8>> {
    let (oid, param_rest) = expect_tlv(alg_body, 0x06, "PBE 算法 OID")?;
    match oid {
        OID_PBES2 => decrypt_pbes2(param_rest, ciphertext, password),
        OID_PBE_SHA_3DES => decrypt_pkcs12_pbe_3des(param_rest, ciphertext, password, 3),
        OID_PBE_SHA_2DES => decrypt_pkcs12_pbe_3des(param_rest, ciphertext, password, 2),
        OID_PBE_SHA_RC2_40 => decrypt_pkcs12_pbe_rc2(param_rest, ciphertext, password, 40),
        OID_PBE_SHA_RC2_128 => decrypt_pkcs12_pbe_rc2(param_rest, ciphertext, password, 128),
        _ => bail!("不支持的 PKCS#12 加密算法"),
    }
}

fn decrypt_pbes2(param_rest: &[u8], ciphertext: &[u8], password: &str) -> Result<Vec<u8>> {
    let pbes2_body = expect_tlv_exact(param_rest, 0x30, "PBES2 参数")?;
    let (kdf_body, rest) = expect_tlv(pbes2_body, 0x30, "PBES2 KDF")?;
    let enc_body = expect_tlv_exact(rest, 0x30, "PBES2 encryptionScheme")?;
    let (enc_oid, enc_param_rest) = expect_tlv(enc_body, 0x06, "encryptionScheme OID")?;
    let key_len = match enc_oid {
        OID_AES128_CBC => 16,
        OID_AES192_CBC => 24,
        OID_AES256_CBC => 32,
        _ => bail!("不支持的 PBES2 对称加密算法"),
    };
    let iv = expect_tlv_exact(enc_param_rest, 0x04, "AES-CBC IV")?;
    if iv.len() != 16 {
        bail!("AES-CBC IV 必须是 16 字节");
    }
    let key = derive_pbkdf2_key(kdf_body, password, key_len)?;
    decrypt_aes_cbc(&key, iv, ciphertext)
}

fn derive_pbkdf2_key(kdf_body: &[u8], password: &str, key_len: usize) -> Result<Vec<u8>> {
    let (oid, param_rest) = expect_tlv(kdf_body, 0x06, "KDF OID")?;
    if oid != OID_PBKDF2 {
        bail!("PBES2 仅支持 PBKDF2 密钥派生");
    }
    let rest = expect_tlv_exact(param_rest, 0x30, "PBKDF2 参数")?;
    let (salt, rest) = expect_tlv(rest, 0x04, "PBKDF2 salt")?;
    let (iter_bytes, mut rest) = expect_tlv(rest, 0x02, "PBKDF2 iterationCount")?;
    let iters = der_u64(iter_bytes).context("PBKDF2 iterationCount 无效")?;
    if iters == 0 || iters > u64::from(MAX_P12_ITERATIONS) {
        bail!("PBKDF2 迭代次数超出范围: {iters}");
    }
    let mut prf = hash_spec_for_oid(OID_SHA1)?;
    if !rest.is_empty() {
        let (next_tag, next_body, after_next) =
            read_der_tlv(rest).context("PBKDF2 参数格式错误")?;
        if next_tag == 0x02 {
            if der_u64(next_body).context("PBKDF2 keyLength 无效")? as usize != key_len {
                bail!("PBKDF2 keyLength 与加密算法密钥长度不匹配");
            }
            rest = after_next;
        }
        if !rest.is_empty() {
            let prf_body = expect_tlv_exact(rest, 0x30, "PBKDF2 PRF")?;
            prf = hash_spec_for_oid(expect_tlv(prf_body, 0x06, "PBKDF2 PRF OID")?.0)?;
        }
    }
    let nz_iters = NonZeroU32::new(iters as u32).context("PBKDF2 iterationCount 不能为 0")?;
    let mut key = vec![0u8; key_len];
    pbkdf2::derive(prf.4, nz_iters, salt, password.as_bytes(), &mut key);
    Ok(key)
}

fn derive_pbe_key_iv(
    param_rest: &[u8],
    password: &str,
    key_len: usize,
) -> Result<(Vec<u8>, [u8; 8])> {
    let body = expect_tlv_exact(param_rest, 0x30, "PKCS#12 PBE 参数")?;
    let (salt, rest) = expect_tlv(body, 0x04, "PKCS#12 PBE salt")?;
    let iters = parse_optional_iterations(rest)?;
    let (spec, pw_bmp) = (hash_spec_for_oid(OID_SHA1)?, bmp_password_bytes(password));
    let key = pkcs12_kdf(spec, &pw_bmp, salt, 1, iters, key_len);
    let iv = pkcs12_kdf(spec, &pw_bmp, salt, 2, iters, 8);
    Ok((key, iv.try_into().expect("8-byte IV")))
}

pub(super) fn encrypt_pbes2_parts(
    rng: &SystemRandom,
    password: &str,
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>)> {
    let (mut salt, mut iv, mut key) = ([0u8; 16], [0u8; 16], [0u8; 32]);
    rng.fill(&mut salt)
        .map_err(|_| anyhow::anyhow!("生成 PKCS#12 随机盐失败"))?;
    rng.fill(&mut iv)
        .map_err(|_| anyhow::anyhow!("生成 AES-CBC 随机 IV 失败"))?;
    let iters = NonZeroU32::new(P12_EXPORT_ITERATIONS).expect("non-zero iterations");
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        iters,
        &salt,
        password.as_bytes(),
        &mut key,
    );
    let ciphertext = encrypt_aes256_cbc(&key, &iv, plaintext);
    let prf = der_seq(&[&der_tlv(0x06, OID_HMAC_SHA256), &[0x05, 0x00]]);
    let pbkdf2_p = der_seq(&[
        &der_tlv(0x04, &salt),
        &der_integer_u64(u64::from(P12_EXPORT_ITERATIONS)),
        &prf,
    ]);
    let kdf = der_seq(&[&der_tlv(0x06, OID_PBKDF2), &pbkdf2_p]);
    let enc = der_seq(&[&der_tlv(0x06, OID_AES256_CBC), &der_tlv(0x04, &iv)]);
    Ok((
        der_seq(&[&der_tlv(0x06, OID_PBES2), &der_seq(&[&kdf, &enc])]),
        ciphertext,
    ))
}

pub(super) fn encode_mac_data(
    rng: &SystemRandom,
    password: &str,
    auth_safe_bytes: &[u8],
) -> Result<Vec<u8>> {
    let mut salt = [0u8; 16];
    rng.fill(&mut salt)
        .map_err(|_| anyhow::anyhow!("生成 MacData 随机盐失败"))?;
    let spec = hash_spec_for_oid(OID_SHA256)?;
    let mac_key = pkcs12_kdf(
        spec,
        &bmp_password_bytes(password),
        &salt,
        3,
        P12_EXPORT_ITERATIONS,
        32,
    );
    let tag = hmac::sign(&hmac::Key::new(HMAC_SHA256, &mac_key), auth_safe_bytes);
    let alg = der_seq(&[&der_tlv(0x06, OID_SHA256), &[0x05, 0x00]]);
    let di = der_seq(&[&alg, &der_tlv(0x04, tag.as_ref())]);
    Ok(der_seq(&[
        &di,
        &der_tlv(0x04, &salt),
        &der_integer_u64(u64::from(P12_EXPORT_ITERATIONS)),
    ]))
}

fn bmp_password_bytes(password: &str) -> Vec<u8> {
    password
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .chain([0, 0])
        .collect()
}

/// RFC 7292 Appendix B key/IV/MAC derivation.
fn pkcs12_kdf(
    spec: HashSpec,
    pw: &[u8],
    salt: &[u8],
    id: u8,
    iterations: u32,
    out_len: usize,
) -> Vec<u8> {
    let (v, u) = (spec.0, spec.1);
    let diversifier = vec![id; v];
    let mut combined = Vec::new();
    for src in [salt, pw].into_iter().filter(|s| !s.is_empty()) {
        let total = src.len().div_ceil(v) * v;
        let start = combined.len();
        while combined.len() - start < total {
            combined.extend_from_slice(&src[..(total - (combined.len() - start)).min(src.len())]);
        }
    }
    let mut out = Vec::with_capacity(out_len);
    let rounds = out_len.div_ceil(u);
    for round in 0..rounds {
        let mut ctx = digest::Context::new(spec.2);
        ctx.update(&diversifier);
        ctx.update(&combined);
        let mut a = ctx.finish();
        for _ in 1..iterations {
            a = digest::digest(spec.2, a.as_ref());
        }
        out.extend_from_slice(a.as_ref());
        if round + 1 < rounds {
            let mut b = Vec::with_capacity(v);
            while b.len() < v {
                b.extend_from_slice(&a.as_ref()[..(v - b.len()).min(a.as_ref().len())]);
            }
            for chunk in combined.chunks_exact_mut(v) {
                let mut carry = 1u16;
                for (t, &add) in chunk.iter_mut().rev().zip(b.iter().rev()) {
                    let sum = u16::from(*t) + u16::from(add) + carry;
                    *t = sum as u8;
                    carry = sum >> 8;
                }
            }
        }
    }
    out.truncate(out_len);
    out
}

fn encrypt_aes256_cbc(key: &[u8; 32], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new(&Array(*key));
    let pad = 16 - (plaintext.len() % 16);
    let mut padded = [plaintext, &vec![pad as u8; pad]].concat();
    let mut prev = *iv;
    for chunk in padded.as_chunks_mut::<16>().0 {
        for (dst, &p) in chunk.iter_mut().zip(prev.iter()) {
            *dst ^= p;
        }
        let mut arr = Array(*chunk);
        cipher.encrypt_block(&mut arr);
        *chunk = arr.0;
        prev = arr.0;
    }
    padded
}

fn decrypt_aes_cbc(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        bail!("AES-CBC 密文长度必须是 16 的非零倍数");
    }
    let mut plain = match key.len() {
        16 => decrypt_aes_cbc_with(
            &Aes128::new(&Array(key.try_into().unwrap())),
            iv,
            ciphertext,
        ),
        24 => decrypt_aes_cbc_with(
            &Aes192::new(&Array(key.try_into().unwrap())),
            iv,
            ciphertext,
        ),
        32 => decrypt_aes_cbc_with(
            &Aes256::new(&Array(key.try_into().unwrap())),
            iv,
            ciphertext,
        ),
        _ => bail!("不支持的 AES 密钥长度: {}", key.len()),
    };
    pkcs7_unpad(&mut plain, 16)?;
    Ok(plain)
}

fn decrypt_aes_cbc_with<C: BlockCipherDecrypt + BlockSizeUser<BlockSize = U16>>(
    cipher: &C,
    iv: &[u8],
    ciphertext: &[u8],
) -> Vec<u8> {
    let mut out = ciphertext.to_vec();
    let mut prev = [0u8; 16];
    prev.copy_from_slice(iv);
    for chunk in out.as_chunks_mut::<16>().0 {
        let saved = *chunk;
        let mut arr = Array(saved);
        cipher.decrypt_block(&mut arr);
        for (dst, (&d, &p)) in chunk.iter_mut().zip(arr.0.iter().zip(prev.iter())) {
            *dst = d ^ p;
        }
        prev = saved;
    }
    out
}

fn pkcs7_unpad(buf: &mut Vec<u8>, block_size: usize) -> Result<()> {
    let Some(&pad_byte) = buf.last() else {
        bail!("PKCS#12 解密结果为空")
    };
    let pad = pad_byte as usize;
    if pad == 0 || pad > block_size || pad > buf.len() {
        bail!("PKCS#12 解密失败（口令错误或填充无效）");
    }
    let start = buf.len() - pad;
    if buf[start..]
        .iter()
        .fold(0u8, |acc, &b| acc | (b ^ pad_byte))
        != 0
    {
        bail!("PKCS#12 解密失败（口令错误或填充校验失败）");
    }
    buf.truncate(start);
    Ok(())
}

// --- Legacy PKCS#12 PBE support (3DES-CBC & RC2-CBC) for LibreSSL / macOS Keychain interop ---

fn decrypt_pkcs12_pbe_3des(
    param_rest: &[u8],
    ciphertext: &[u8],
    password: &str,
    keys_count: usize,
) -> Result<Vec<u8>> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(8) {
        bail!("3DES-CBC 密文长度必须是 8 的非零倍数");
    }
    let (key_bytes, iv) = derive_pbe_key_iv(param_rest, password, keys_count * 8)?;
    let (k1, k2) = (
        des_subkeys(&key_bytes[0..8]),
        des_subkeys(&key_bytes[8..16]),
    );
    let k3 = if keys_count == 3 {
        des_subkeys(&key_bytes[16..24])
    } else {
        k1
    };
    let mut out = Vec::with_capacity(ciphertext.len());
    let mut prev = u64::from_be_bytes(iv);
    for chunk in ciphertext.as_chunks::<8>().0 {
        let ct = u64::from_be_bytes(*chunk);
        let p = des_crypt_block(
            des_crypt_block(des_crypt_block(ct, &k3, true), &k2, false),
            &k1,
            true,
        );
        out.extend_from_slice(&(p ^ prev).to_be_bytes());
        prev = ct;
    }
    pkcs7_unpad(&mut out, 8)?;
    Ok(out)
}

fn decrypt_pkcs12_pbe_rc2(
    param_rest: &[u8],
    ciphertext: &[u8],
    password: &str,
    bits: usize,
) -> Result<Vec<u8>> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(8) {
        bail!("RC2-CBC 密文长度必须是 8 的非零倍数");
    }
    let (key_bytes, mut prev) = derive_pbe_key_iv(param_rest, password, bits / 8)?;
    let subkeys = rc2_expand_key(&key_bytes, bits);
    let mut out = Vec::with_capacity(ciphertext.len());
    for chunk in ciphertext.as_chunks::<8>().0 {
        let mut plain = rc2_decrypt_block(chunk, &subkeys);
        for (b, &p) in plain.iter_mut().zip(prev.iter()) {
            *b ^= p;
        }
        out.extend_from_slice(&plain);
        prev.copy_from_slice(chunk);
    }
    pkcs7_unpad(&mut out, 8)?;
    Ok(out)
}

fn rc2_expand_key(key: &[u8], bits: usize) -> [u16; 64] {
    #[rustfmt::skip]
    const PITABLE: [u8; 256] = [
        0xd9,0x78,0xf9,0xc4,0x19,0xdd,0xb5,0xed,0x28,0xe9,0xfd,0x79,0x4a,0xa0,0xd8,0x9d,0xc6,0x7e,0x37,0x83,0x2b,0x76,0x53,0x8e,0x62,0x4c,0x64,0x88,0x44,0x8b,0xfb,0xa2,
        0x17,0x9a,0x59,0xf5,0x87,0xb3,0x4f,0x13,0x61,0x45,0x6d,0x8d,0x09,0x81,0x7d,0x32,0xbd,0x8f,0x40,0xeb,0x86,0xb7,0x7b,0x0b,0xf0,0x95,0x21,0x22,0x5c,0x6b,0x4e,0x82,
        0x54,0xd6,0x65,0x93,0xce,0x60,0xb2,0x1c,0x73,0x56,0xc0,0x14,0xa7,0x8c,0xf1,0xdc,0x12,0x75,0xca,0x1f,0x3b,0xbe,0xe4,0xd1,0x42,0x3d,0xd4,0x30,0xa3,0x3c,0xb6,0x26,
        0x6f,0xbf,0x0e,0xda,0x46,0x69,0x07,0x57,0x27,0xf2,0x1d,0x9b,0xbc,0x94,0x43,0x03,0xf8,0x11,0xc7,0xf6,0x90,0xef,0x3e,0xe7,0x06,0xc3,0xd5,0x2f,0xc8,0x66,0x1e,0xd7,
        0x08,0xe8,0xea,0xde,0x80,0x52,0xee,0xf7,0x84,0xaa,0x72,0xac,0x35,0x4d,0x6a,0x2a,0x96,0x1a,0xd2,0x71,0x5a,0x15,0x49,0x74,0x4b,0x9f,0xd0,0x5e,0x04,0x18,0xa4,0xec,
        0xc2,0xe0,0x41,0x6e,0x0f,0x51,0xcb,0xcc,0x24,0x91,0xaf,0x50,0xa1,0xf4,0x70,0x39,0x99,0x7c,0x3a,0x85,0x23,0xb8,0xb4,0x7a,0xfc,0x02,0x36,0x5b,0x25,0x55,0x97,0x31,
        0x2d,0x5d,0xfa,0x98,0xe3,0x8a,0x92,0xae,0x05,0xdf,0x29,0x10,0x67,0x6c,0xba,0xc9,0xd3,0x00,0xe6,0xcf,0xe1,0x9e,0xa8,0x2c,0x63,0x16,0x01,0x3f,0x58,0xe2,0x89,0xa9,
        0x0d,0x38,0x34,0x1b,0xab,0x33,0xff,0xb0,0xbb,0x48,0x0c,0x5f,0xb9,0xb1,0xcd,0x2e,0xc5,0xf3,0xdb,0x47,0xe5,0xa5,0x9c,0x77,0x0a,0xa6,0x20,0x68,0xfe,0x7f,0xc1,0xad,
    ];
    let (mut l, t) = ([0u8; 128], key.len());
    l[..t].copy_from_slice(key);
    for i in t..128 {
        l[i] = PITABLE[l[i - 1].wrapping_add(l[i - t]) as usize];
    }
    let t8 = bits.div_ceil(8);
    l[128 - t8] = PITABLE[(l[128 - t8] & (255u8 >> (7 & (8 * t8 - bits)))) as usize];
    for i in (0..(128 - t8)).rev() {
        l[i] = PITABLE[(l[i + 1] ^ l[i + t8]) as usize];
    }
    let mut k = [0u16; 64];
    for (idx, p) in l.as_chunks::<2>().0.iter().enumerate() {
        k[idx] = u16::from_le_bytes(*p);
    }
    k
}

fn rc2_decrypt_block(block: &[u8; 8], k: &[u16; 64]) -> [u8; 8] {
    const S: [u32; 4] = [1, 2, 3, 5];
    let mut r = [0u16; 4];
    for (dst, c) in r.iter_mut().zip(block.as_chunks::<2>().0.iter()) {
        *dst = u16::from_le_bytes(*c);
    }
    let mut j = 63usize;
    for round in (0..16).rev() {
        for i in (0..4).rev() {
            r[i] = r[i].rotate_right(S[i]);
            let (a, b, c) = (r[(i + 3) & 3], r[(i + 2) & 3], r[(i + 1) & 3]);
            r[i] = r[i].wrapping_sub(k[j].wrapping_add(a & b).wrapping_add((!a) & c));
            j = j.wrapping_sub(1);
        }
        if round == 11 || round == 5 {
            for i in (0..4).rev() {
                r[i] = r[i].wrapping_sub(k[(r[(i + 3) & 3] & 63) as usize]);
            }
        }
    }
    let mut out = [0u8; 8];
    for (i, w) in r.iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn des_permute(val: u64, table: &[u8], in_bits: usize) -> u64 {
    table.iter().fold(0u64, |acc, &pos| {
        (acc << 1) | ((val >> (in_bits - pos as usize)) & 1)
    })
}

fn des_subkeys(key_bytes: &[u8]) -> [u64; 16] {
    #[rustfmt::skip]
    const PC1: [u8; 56] = [57,49,41,33,25,17,9,1,58,50,42,34,26,18,10,2,59,51,43,35,27,19,11,3,60,52,44,36,63,55,47,39,31,23,15,7,62,54,46,38,30,22,14,6,61,53,45,37,29,21,13,5,28,20,12,4];
    #[rustfmt::skip]
    const PC2: [u8; 48] = [14,17,11,24,1,5,3,28,15,6,21,10,23,19,12,4,26,8,16,7,27,20,13,2,41,52,31,37,47,55,30,40,51,45,33,48,44,49,39,56,34,53,46,42,50,36,29,32];
    const SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
    let perm = des_permute(u64::from_be_bytes(key_bytes.try_into().unwrap()), &PC1, 64);
    let (mut c, mut d) = (
        ((perm >> 28) & 0x0fff_ffff) as u32,
        (perm & 0x0fff_ffff) as u32,
    );
    let mut keys = [0u64; 16];
    for (i, &sh) in SHIFTS.iter().enumerate() {
        c = ((c << sh) | (c >> (28 - sh))) & 0x0fff_ffff;
        d = ((d << sh) | (d >> (28 - sh))) & 0x0fff_ffff;
        keys[i] = des_permute((u64::from(c) << 28) | u64::from(d), &PC2, 56);
    }
    keys
}

fn des_f(r: u32, subkey: u64) -> u32 {
    #[rustfmt::skip]
    const E: [u8; 48] = [32,1,2,3,4,5,4,5,6,7,8,9,8,9,10,11,12,13,12,13,14,15,16,17,16,17,18,19,20,21,20,21,22,23,24,25,24,25,26,27,28,29,28,29,30,31,32,1];
    #[rustfmt::skip]
    const P: [u8; 32] = [16,7,20,21,29,12,28,17,1,15,23,26,5,18,31,10,2,8,24,14,32,27,3,9,19,13,30,6,22,11,4,25];
    #[rustfmt::skip]
    const SBOX: [[u8; 64]; 8] = [
        [14,4,13,1,2,15,11,8,3,10,6,12,5,9,0,7,0,15,7,4,14,2,13,1,10,6,12,11,9,5,3,8,4,1,14,8,13,6,2,11,15,12,9,7,3,10,5,0,15,12,8,2,4,9,1,7,5,11,3,14,10,0,6,13],
        [15,1,8,14,6,11,3,4,9,7,2,13,12,0,5,10,3,13,4,7,15,2,8,14,12,0,1,10,6,9,11,5,0,14,7,11,10,4,13,1,5,8,12,6,9,3,2,15,13,8,10,1,3,15,4,2,11,6,7,12,0,5,14,9],
        [10,0,9,14,6,3,15,5,1,13,12,7,11,4,2,8,13,7,0,9,3,4,6,10,2,8,5,14,12,11,15,1,13,6,4,9,8,15,3,0,11,1,2,12,5,10,14,7,1,10,13,0,6,9,8,7,4,15,14,3,11,5,2,12],
        [7,13,14,3,0,6,9,10,1,2,8,5,11,12,4,15,13,8,11,5,6,15,0,3,4,7,2,12,1,10,14,9,10,6,9,0,12,11,7,13,15,1,3,14,5,2,8,4,3,15,0,6,10,1,13,8,9,4,5,11,12,7,2,14],
        [2,12,4,1,7,10,11,6,8,5,3,15,13,0,14,9,14,11,2,12,4,7,13,1,5,0,15,10,3,9,8,6,4,2,1,11,10,13,7,8,15,9,12,5,6,3,0,14,11,8,12,7,1,14,2,13,6,15,0,9,10,4,5,3],
        [12,1,10,15,9,2,6,8,0,13,3,4,14,7,5,11,10,15,4,2,7,12,9,5,6,1,13,14,0,11,3,8,9,14,15,5,2,8,12,3,7,0,4,10,1,13,11,6,4,3,2,12,9,5,15,10,11,14,1,7,6,0,8,13],
        [4,11,2,14,15,0,8,13,3,12,9,7,5,10,6,1,13,0,11,7,4,9,1,10,14,3,5,12,2,15,8,6,1,4,11,13,12,3,7,14,10,15,6,8,0,5,9,2,6,11,13,8,1,4,10,7,9,5,0,15,14,2,3,12],
        [13,2,8,4,6,15,11,1,10,9,3,14,5,0,12,7,1,15,13,8,10,3,7,4,12,5,6,11,0,14,9,2,7,11,4,1,9,12,14,2,0,6,10,13,15,3,5,8,2,1,14,7,4,10,8,13,15,12,9,0,3,5,6,11],
    ];
    let x = des_permute(u64::from(r), &E, 32) ^ subkey;
    let mut s_out = 0u32;
    for (i, sbox) in SBOX.iter().enumerate() {
        let six = ((x >> (42 - i * 6)) & 0x3f) as usize;
        let row = ((six & 0x20) >> 4) | (six & 1);
        s_out = (s_out << 4) | u32::from(sbox[row * 16 + ((six >> 1) & 0x0f)]);
    }
    des_permute(u64::from(s_out), &P, 32) as u32
}

fn des_crypt_block(block: u64, subkeys: &[u64; 16], decrypt: bool) -> u64 {
    #[rustfmt::skip]
    const IP: [u8; 64] = [58,50,42,34,26,18,10,2,60,52,44,36,28,20,12,4,62,54,46,38,30,22,14,6,64,56,48,40,32,24,16,8,57,49,41,33,25,17,9,1,59,51,43,35,27,19,11,3,61,53,45,37,29,21,13,5,63,55,47,39,31,23,15,7];
    #[rustfmt::skip]
    const FP: [u8; 64] = [40,8,48,16,56,24,64,32,39,7,47,15,55,23,63,31,38,6,46,14,54,22,62,30,37,5,45,13,53,21,61,29,36,4,44,12,52,20,60,28,35,3,43,11,51,19,59,27,34,2,42,10,50,18,58,26,33,1,41,9,49,17,57,25];
    let ip = des_permute(block, &IP, 64);
    let (mut l, mut r) = ((ip >> 32) as u32, ip as u32);
    for step in 0..16 {
        let sk = subkeys[if decrypt { 15 - step } else { step }];
        let next_r = l ^ des_f(r, sk);
        l = r;
        r = next_r;
    }
    des_permute((u64::from(r) << 32) | u64::from(l), &FP, 64)
}

pub(super) fn der_cat(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    for p in parts {
        body.extend_from_slice(p);
    }
    der_tlv(tag, &body)
}

pub(super) fn der_seq(parts: &[&[u8]]) -> Vec<u8> {
    der_cat(0x30, parts)
}

pub(super) fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + body.len());
    out.push(tag);
    if body.len() < 0x80 {
        out.push(body.len() as u8);
    } else {
        let bytes = body.len().to_be_bytes();
        let start = bytes
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(bytes.len() - 1);
        out.push(0x80 | ((bytes.len() - start) as u8));
        out.extend_from_slice(&bytes[start..]);
    }
    out.extend_from_slice(body);
    out
}

pub(super) fn der_integer_u64(v: u64) -> Vec<u8> {
    if v == 0 {
        return vec![0x02, 0x01, 0x00];
    }
    let bytes = v.to_be_bytes();
    let start = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    let mut slice = bytes[start..].to_vec();
    if slice[0] & 0x80 != 0 {
        slice.insert(0, 0x00);
    }
    der_tlv(0x02, &slice)
}

pub(super) fn der_bmp_string(text: &str) -> Vec<u8> {
    der_tlv(
        0x1e,
        &text
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>(),
    )
}

pub(super) fn der_u64(bytes: &[u8]) -> Option<u64> {
    (!bytes.is_empty() && bytes.len() <= 8 && (bytes[0] & 0x80 == 0))
        .then(|| bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

pub(super) fn decode_bmp_string(raw: &[u8]) -> Option<String> {
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    let s = String::from_utf16(&units).ok()?;
    let trimmed = s.trim_end_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}
