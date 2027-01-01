//! Pure-Rust TLS 1.2 ECDHE AES-CBC fallback `CryptoProvider` for legacy HTTPS upstreams.
//!
//! Modern servers always receive rustls's AEAD-only `ClientHello` first. Only when an
//! HTTP/1.1-capable origin rejects the AEAD handshake (`HandshakeFailure`,
//! `InsufficientSecurity`, `ProtocolVersion`, `PeerIncompatible`, etc.) does zniff retry
//! on a fresh TCP connection with legacy TLS 1.2 CBC cipher suites appended after AEAD.

use std::sync::{Arc, OnceLock};

use aes::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes256};
use ring::rand::{SecureRandom as _, SystemRandom};
use ring::{digest, hmac};
use rustls::ConnectionTrafficSecrets;
use rustls::client::ClientConfig;
use rustls::crypto::cipher::{
    AeadKey, InboundOpaqueMessage, InboundPlainMessage, KeyBlockShape, MessageDecrypter,
    MessageEncrypter, OutboundChunks, OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload,
    Tls12AeadAlgorithm, UnsupportedOperationError, make_tls12_aad,
};
use rustls::crypto::tls12::PrfUsingHmac;
use rustls::crypto::{
    CipherSuiteCommon, CryptoProvider, KeyExchangeAlgorithm, hash as tls_hash, hmac as tls_hmac,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{
    AlertDescription, CipherSuite, Error, RootCertStore, SignatureScheme, SupportedCipherSuite,
    Tls12CipherSuite,
};

const AES_BLOCK_LEN: usize = 16;
const MAX_TLS12_PLAINTEXT: usize = 16_384;
pub(super) const LEGACY_TLS_HOST_CACHE_CAP: usize = 64;

#[derive(Clone, Copy)]
enum AesKeySize {
    Aes128,
    Aes256,
}

impl AesKeySize {
    const fn bytes(self) -> usize {
        match self {
            Self::Aes128 => 16,
            Self::Aes256 => 32,
        }
    }
}

#[derive(Clone, Copy)]
enum MacAlg {
    Sha1,
    Sha256,
}

impl MacAlg {
    const fn len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }

    fn ring_alg(self) -> hmac::Algorithm {
        match self {
            Self::Sha1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            Self::Sha256 => hmac::HMAC_SHA256,
        }
    }
}

enum AesBlock {
    Aes128(Aes128),
    Aes256(Aes256),
}

impl AesBlock {
    fn new(size: AesKeySize, key: &[u8]) -> Self {
        debug_assert_eq!(key.len(), size.bytes());
        match size {
            AesKeySize::Aes128 => {
                Self::Aes128(Aes128::new_from_slice(key).expect("16-byte AES-128 key"))
            }
            AesKeySize::Aes256 => {
                Self::Aes256(Aes256::new_from_slice(key).expect("32-byte AES-256 key"))
            }
        }
    }

    fn encrypt_cbc_in_place(&self, iv: [u8; AES_BLOCK_LEN], buf: &mut [u8]) {
        debug_assert_eq!(buf.len() % AES_BLOCK_LEN, 0);
        let mut prev = iv;
        for chunk in buf.as_chunks_mut::<AES_BLOCK_LEN>().0 {
            let mut blk = Block::<Aes128>::default();
            for i in 0..AES_BLOCK_LEN {
                blk[i] = chunk[i] ^ prev[i];
            }
            match self {
                Self::Aes128(c) => c.encrypt_block(&mut blk),
                Self::Aes256(c) => c.encrypt_block(&mut blk),
            }
            chunk.copy_from_slice(&blk);
            prev.copy_from_slice(&blk);
        }
    }

    fn decrypt_cbc_in_place(&self, iv: [u8; AES_BLOCK_LEN], buf: &mut [u8]) {
        debug_assert_eq!(buf.len() % AES_BLOCK_LEN, 0);
        let mut prev = iv;
        let mut next_prev = [0u8; AES_BLOCK_LEN];
        for chunk in buf.as_chunks_mut::<AES_BLOCK_LEN>().0 {
            next_prev.copy_from_slice(chunk);
            let mut blk = Block::<Aes128>::default();
            blk.copy_from_slice(chunk);
            match self {
                Self::Aes128(c) => c.decrypt_block(&mut blk),
                Self::Aes256(c) => c.decrypt_block(&mut blk),
            }
            for i in 0..AES_BLOCK_LEN {
                chunk[i] = blk[i] ^ prev[i];
            }
            prev = next_prev;
        }
    }
}

struct RingSha256Hash;
struct RingSha256Context(digest::Context);

impl tls_hash::Hash for RingSha256Hash {
    fn start(&self) -> Box<dyn tls_hash::Context> {
        Box::new(RingSha256Context(digest::Context::new(&digest::SHA256)))
    }

    fn hash(&self, data: &[u8]) -> tls_hash::Output {
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(data);
        tls_hash::Output::new(ctx.finish().as_ref())
    }

    fn output_len(&self) -> usize {
        digest::SHA256.output_len()
    }

    fn algorithm(&self) -> tls_hash::HashAlgorithm {
        tls_hash::HashAlgorithm::SHA256
    }
}

impl tls_hash::Context for RingSha256Context {
    fn fork_finish(&self) -> tls_hash::Output {
        tls_hash::Output::new(self.0.clone().finish().as_ref())
    }

    fn fork(&self) -> Box<dyn tls_hash::Context> {
        Box::new(Self(self.0.clone()))
    }

    fn finish(self: Box<Self>) -> tls_hash::Output {
        tls_hash::Output::new(self.0.finish().as_ref())
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}

struct RingHmacSha256;
struct RingHmacSha256Key(hmac::Key);

impl tls_hmac::Hmac for RingHmacSha256 {
    fn with_key(&self, key: &[u8]) -> Box<dyn tls_hmac::Key> {
        Box::new(RingHmacSha256Key(hmac::Key::new(hmac::HMAC_SHA256, key)))
    }

    fn hash_output_len(&self) -> usize {
        digest::SHA256.output_len()
    }
}

impl tls_hmac::Key for RingHmacSha256Key {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> tls_hmac::Tag {
        let mut ctx = hmac::Context::with_key(&self.0);
        ctx.update(first);
        for part in middle {
            ctx.update(part);
        }
        ctx.update(last);
        tls_hmac::Tag::new(ctx.sign().as_ref())
    }

    fn tag_len(&self) -> usize {
        digest::SHA256.output_len()
    }
}

struct CbcAlgorithm {
    aes: AesKeySize,
    mac: MacAlg,
}

impl Tls12AeadAlgorithm for CbcAlgorithm {
    fn encrypter(
        &self,
        mac_key: AeadKey,
        enc_key: &[u8],
        _extra: &[u8],
    ) -> Box<dyn MessageEncrypter> {
        Box::new(CbcMessageEncrypter {
            cipher: AesBlock::new(self.aes, enc_key),
            mac_key: hmac::Key::new(self.mac.ring_alg(), mac_key.as_ref()),
            mac_len: self.mac.len(),
            rng: SystemRandom::new(),
        })
    }

    fn decrypter(&self, mac_key: AeadKey, dec_key: &[u8]) -> Box<dyn MessageDecrypter> {
        Box::new(CbcMessageDecrypter {
            cipher: AesBlock::new(self.aes, dec_key),
            mac_key: hmac::Key::new(self.mac.ring_alg(), mac_key.as_ref()),
            mac_len: self.mac.len(),
        })
    }

    fn key_block_shape(&self) -> KeyBlockShape {
        // Maps RFC 5246 §6.3 CBC key_block (`mac_keys || enc_keys`) onto rustls's
        // `enc_key_len` (MAC keys, max 32B) and `fixed_iv_len` (AES keys, 16/32B).
        KeyBlockShape {
            enc_key_len: self.mac.len(),
            fixed_iv_len: self.aes.bytes(),
            explicit_nonce_len: 0,
        }
    }

    fn extract_keys(
        &self,
        _key: AeadKey,
        _iv: &[u8],
        _explicit: &[u8],
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Err(UnsupportedOperationError)
    }
}

struct CbcMessageEncrypter {
    cipher: AesBlock,
    mac_key: hmac::Key,
    mac_len: usize,
    rng: SystemRandom,
}

fn update_hmac_chunks(ctx: &mut hmac::Context, chunks: &OutboundChunks<'_>) {
    match *chunks {
        OutboundChunks::Single(slice) => ctx.update(slice),
        OutboundChunks::Multiple { chunks, start, end } => {
            let mut offset = 0;
            for chunk in chunks {
                let next = offset + chunk.len();
                if next > start && offset < end {
                    let s = start.saturating_sub(offset);
                    let e = (end - offset).min(chunk.len());
                    ctx.update(&chunk[s..e]);
                }
                offset = next;
            }
        }
    }
}

impl MessageEncrypter for CbcMessageEncrypter {
    fn encrypt(
        &mut self,
        msg: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, Error> {
        let plain_len = msg.payload.len();
        let unpadded = plain_len + self.mac_len;
        let pad_bytes = AES_BLOCK_LEN - (unpadded % AES_BLOCK_LEN);
        let total_len = AES_BLOCK_LEN + unpadded + pad_bytes;

        let mut iv = [0u8; AES_BLOCK_LEN];
        self.rng.fill(&mut iv).map_err(|_| Error::EncryptError)?;

        let aad = make_tls12_aad(seq, msg.typ, msg.version, plain_len);
        let mut mac_ctx = hmac::Context::with_key(&self.mac_key);
        mac_ctx.update(&aad);
        update_hmac_chunks(&mut mac_ctx, &msg.payload);
        let tag = mac_ctx.sign();

        let mut payload = PrefixedPayload::with_capacity(total_len);
        payload.extend_from_slice(&iv);
        payload.extend_from_chunks(&msg.payload);
        payload.extend_from_slice(tag.as_ref());
        let pad_val = (pad_bytes - 1) as u8;
        payload.extend([pad_val; AES_BLOCK_LEN][..pad_bytes].iter());

        self.cipher
            .encrypt_cbc_in_place(iv, &mut payload.as_mut()[AES_BLOCK_LEN..]);
        Ok(OutboundOpaqueMessage::new(msg.typ, msg.version, payload))
    }

    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        let unpadded = payload_len + self.mac_len;
        let pad_bytes = AES_BLOCK_LEN - (unpadded % AES_BLOCK_LEN);
        AES_BLOCK_LEN + unpadded + pad_bytes
    }
}

struct CbcMessageDecrypter {
    cipher: AesBlock,
    mac_key: hmac::Key,
    mac_len: usize,
}

fn verify_tls12_padding(data: &[u8], mac_len: usize) -> (u8, usize) {
    let data_len = data.len();
    let pad_val = data[data_len - 1];
    let pad_total = usize::from(pad_val) + 1;
    let mut bad = u8::from(pad_total + mac_len > data_len);
    let check_start = data_len.saturating_sub(256);
    for (idx, &byte) in data.iter().enumerate().skip(check_start) {
        let dist_from_end = data_len - 1 - idx;
        if dist_from_end < pad_total {
            bad |= byte ^ pad_val;
        }
    }
    let plain_len = if bad == 0 {
        data_len - pad_total - mac_len
    } else {
        0
    };
    (bad, plain_len)
}

impl MessageDecrypter for CbcMessageDecrypter {
    fn decrypt<'a>(
        &mut self,
        mut msg: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, Error> {
        let payload = &mut msg.payload;
        if payload.len() < AES_BLOCK_LEN + self.mac_len + 1
            || !(payload.len() - AES_BLOCK_LEN).is_multiple_of(AES_BLOCK_LEN)
        {
            return Err(Error::DecryptError);
        }

        let mut iv = [0u8; AES_BLOCK_LEN];
        iv.copy_from_slice(&payload[..AES_BLOCK_LEN]);
        let data = &mut payload[AES_BLOCK_LEN..];
        self.cipher.decrypt_cbc_in_place(iv, data);

        let (pad_bad, plain_len) = verify_tls12_padding(data, self.mac_len);
        let aad = make_tls12_aad(seq, msg.typ, msg.version, plain_len);
        let mut mac_ctx = hmac::Context::with_key(&self.mac_key);
        mac_ctx.update(&aad);
        mac_ctx.update(&data[..plain_len]);
        let expected = mac_ctx.sign();
        let mac_ok = super::constant_time_eq(
            &data[plain_len..plain_len + self.mac_len],
            expected.as_ref(),
        );

        if pad_bad != 0 || !mac_ok {
            return Err(Error::DecryptError);
        }
        if plain_len > MAX_TLS12_PLAINTEXT {
            return Err(Error::PeerSentOversizedRecord);
        }
        Ok(msg.into_plain_message_range(AES_BLOCK_LEN..AES_BLOCK_LEN + plain_len))
    }
}

static SHA256_HASH: RingSha256Hash = RingSha256Hash;
static HMAC_SHA256: RingHmacSha256 = RingHmacSha256;
static PRF_SHA256: PrfUsingHmac<'static> = PrfUsingHmac(&HMAC_SHA256);

static AES_128_CBC_SHA256: CbcAlgorithm = CbcAlgorithm {
    aes: AesKeySize::Aes128,
    mac: MacAlg::Sha256,
};
static AES_256_CBC_SHA: CbcAlgorithm = CbcAlgorithm {
    aes: AesKeySize::Aes256,
    mac: MacAlg::Sha1,
};
static AES_128_CBC_SHA: CbcAlgorithm = CbcAlgorithm {
    aes: AesKeySize::Aes128,
    mac: MacAlg::Sha1,
};

static TLS12_ECDSA_SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::ED25519,
    SignatureScheme::ECDSA_NISTP521_SHA512,
    SignatureScheme::ECDSA_NISTP384_SHA384,
    SignatureScheme::ECDSA_NISTP256_SHA256,
];

static TLS12_RSA_SCHEMES: &[SignatureScheme] = &[
    SignatureScheme::RSA_PSS_SHA512,
    SignatureScheme::RSA_PSS_SHA384,
    SignatureScheme::RSA_PSS_SHA256,
    SignatureScheme::RSA_PKCS1_SHA512,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA256,
];

macro_rules! cbc_suite {
    ($name:ident, $suite:expr, $kx:expr, $sign:expr, $aead_alg:expr) => {
        pub(super) static $name: SupportedCipherSuite =
            SupportedCipherSuite::Tls12(&Tls12CipherSuite {
                common: CipherSuiteCommon {
                    suite: $suite,
                    hash_provider: &SHA256_HASH,
                    confidentiality_limit: 1 << 20,
                },
                prf_provider: &PRF_SHA256,
                kx: $kx,
                sign: $sign,
                aead_alg: $aead_alg,
            });
    };
}

cbc_suite!(
    TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256,
    CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_ECDSA_SCHEMES,
    &AES_128_CBC_SHA256
);

cbc_suite!(
    TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256,
    CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_RSA_SCHEMES,
    &AES_128_CBC_SHA256
);

cbc_suite!(
    TLS_ECDHE_ECDSA_WITH_AES_256_CBC_SHA,
    CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_CBC_SHA,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_ECDSA_SCHEMES,
    &AES_256_CBC_SHA
);

cbc_suite!(
    TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA,
    CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_RSA_SCHEMES,
    &AES_256_CBC_SHA
);

cbc_suite!(
    TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA,
    CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_ECDSA_SCHEMES,
    &AES_128_CBC_SHA
);

cbc_suite!(
    TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA,
    CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA,
    KeyExchangeAlgorithm::ECDHE,
    TLS12_RSA_SCHEMES,
    &AES_128_CBC_SHA
);

pub(super) static LEGACY_CBC_SUITES: &[SupportedCipherSuite] = &[
    TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256,
    TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256,
    TLS_ECDHE_ECDSA_WITH_AES_256_CBC_SHA,
    TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA,
    TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA,
    TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA,
];

fn ring_provider() -> Arc<CryptoProvider> {
    crate::tls_provider::default_crypto_provider()
}

pub(super) fn legacy_compat_provider() -> Arc<CryptoProvider> {
    static COMPAT: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    Arc::clone(COMPAT.get_or_init(|| {
        let mut provider = crate::tls_provider::ring_crypto_provider_raw();
        provider.cipher_suites.extend_from_slice(LEGACY_CBC_SUITES);
        Arc::new(provider)
    }))
}

pub(super) fn build_client_config(
    roots: &RootCertStore,
    legacy_cbc: bool,
    key_log: Arc<dyn rustls::KeyLog>,
) -> ClientConfig {
    let provider = if legacy_cbc {
        legacy_compat_provider()
    } else {
        ring_provider()
    };
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("supported TLS protocol versions")
        .with_root_certificates(roots.clone())
        .with_no_client_auth();
    cfg.key_log = key_log;
    cfg
}

pub(super) fn build_client_config_with_auth(
    roots: &RootCertStore,
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    legacy_cbc: bool,
    key_log: Arc<dyn rustls::KeyLog>,
) -> Result<ClientConfig, Error> {
    let provider = if legacy_cbc {
        legacy_compat_provider()
    } else {
        ring_provider()
    };
    let mut cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots.clone())
        .with_client_auth_cert(certs, key)?;
    cfg.key_log = key_log;
    Ok(cfg)
}

pub(super) fn allows_legacy_cbc_alpn(alpn: &[Vec<u8>]) -> bool {
    alpn.is_empty() || alpn.iter().any(|proto| proto == b"http/1.1")
}

pub(super) fn legacy_cbc_alpn(alpn: &[Vec<u8>]) -> Vec<Vec<u8>> {
    if alpn.is_empty() {
        return Vec::new();
    }
    let filtered: Vec<Vec<u8>> = alpn
        .iter()
        .filter(|p| p.as_slice() != b"h2")
        .cloned()
        .collect();
    if filtered.is_empty() {
        vec![b"http/1.1".to_vec()]
    } else {
        filtered
    }
}

pub(super) fn should_retry_with_legacy_cbc(err: &anyhow::Error) -> bool {
    let Some(tls) = super::rustls_error(err) else {
        return false;
    };
    matches!(
        tls,
        Error::AlertReceived(
            AlertDescription::HandshakeFailure
                | AlertDescription::InsufficientSecurity
                | AlertDescription::ProtocolVersion
                | AlertDescription::InternalError
        ) | Error::PeerIncompatible(_)
    )
}

pub(super) fn is_legacy_cbc_suite(suite: Option<SupportedCipherSuite>) -> bool {
    suite.is_some_and(|s| LEGACY_CBC_SUITES.contains(&s))
}

pub(super) fn tls_error_guess(err: &anyhow::Error, label: &str) -> Option<&'static str> {
    if let Some(tls) = super::rustls_error(err) {
        return Some(match tls {
            Error::InvalidCertificate(cert) => match cert {
                rustls::CertificateError::UnknownIssuer => {
                    "源站证书不在内置根证书里（可能是自签证书或内部 CA）。"
                }
                rustls::CertificateError::Expired
                | rustls::CertificateError::ExpiredContext { .. } => "源站 TLS 证书已过期。",
                rustls::CertificateError::NotValidYet
                | rustls::CertificateError::NotValidYetContext { .. } => {
                    "源站 TLS 证书尚未到生效时间。"
                }
                rustls::CertificateError::NotValidForName
                | rustls::CertificateError::NotValidForNameContext { .. } => {
                    "源站 TLS 证书域名与目标主机不匹配。"
                }
                rustls::CertificateError::Revoked => "源站 TLS 证书已被吊销。",
                _ => "源站 TLS 证书校验失败。",
            },
            Error::AlertReceived(
                AlertDescription::HandshakeFailure
                | AlertDescription::ProtocolVersion
                | AlertDescription::InsufficientSecurity,
            )
            | Error::PeerIncompatible(_) => {
                "源站拒绝了 TLS 握手，可能要求已淘汰的 TLS 1.0/1.1 或不受支持的密码套件。"
            }
            Error::AlertReceived(AlertDescription::CertificateRequired) => {
                "源站要求双向 TLS（mTLS）客户端证书。"
            }
            Error::AlertReceived(_) => "源站发送了 TLS 告警并中止了握手。",
            Error::NoCertificatesPresented => "源站没有返回服务器证书。",
            Error::NoApplicationProtocol => "源站不接受请求的 ALPN 应用协议。",
            _ => "与源站建立 TLS 握手失败。",
        });
    }
    (label == "源站 TLS").then_some("与源站建立 TLS 握手失败。")
}

#[cfg(test)]
pub(super) fn cbc_only_provider_for_tests(suite: SupportedCipherSuite) -> Arc<CryptoProvider> {
    let mut provider = crate::tls_provider::ring_crypto_provider_raw();
    provider.cipher_suites = vec![suite];
    Arc::new(provider)
}

#[cfg(test)]
pub(super) fn test_rsa_key_pair() -> rcgen::KeyPair {
    const TEST_RSA_PKCS8_B64: &str = "\
        MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDfYHDnmCT4NXWC7hrR9gtZfrGj\
        kPIMqqcrC8kVt/S0qfeJ9oK10LCY2F78dGD02uInh5L70YK5fZPdkMglIaeZ4TDukFHLMOnG8Nk5\
        ABFBADjts5Ap2u4AdYpaqrQyAYFVKVDsBmaUVaHHIwgnTxPtDz030e1knNEZpsq/3XaF1Gk+tRjy\
        +aL7J1xm6f8eNam7npZvQpY4gDJDG+3w9fWQ4RKnzMZk6wLz6PmgPTs0jTkTOkE0evATUa2dr3jo\
        MyfQ1UHNl2ofaHa8Eol+Yt5CGR8z91d1ITts6aPMJkfqM+0lCvIEuaCx4Fql4p4oRBpf+qOzYN1T\
        TM/ZtPW9M7WVAgMBAAECggEAHM+uoGCCXDVg+8tEUFKA8kEiHmvCnJmiSC4T+KYqfObzU6sk/th0\
        /rHhxoQoQUy+IMUe0zYZu10UJl7XQdrOaE2gZxTcR+3+KTfFfNGiaBTkQtyHOq7PReXjO4CLD2wc\
        R2S12EuXDYjh/fJpydAsTMZLahi8mt6TJdDak9a3w9j9LR7ADc02oWcqBbgYR9BYsXy7eAu1EjJv\
        2ZhMeev+ekUoyCp+INNbMGFVLr6fok3lHf0p6xmB4vI8CcSNtlj6SRgjfG7Oln4O8SSTTf9FG47P\
        uK5HaqUXNlwFmaAGsrEkX/7iY6im9k0fD1LOe+V2+o3kopcbCgNNl9dOCJhqYQKBgQDxvoLM6/4k\
        hE6FybunzeSXvJgMmjqyumzjWFVRgn9u1GxvF47jiQ4Wc5eap5EaVWknyuGSUqvmgEPwNsKkR2v5\
        3rG4u0oIirpziDhD04z65/ba0pgtgMZbbIUPxVX6pVrEqaxCvKQXdL9ssGQO+ytAyiot9j7hmBQn\
        CDyfiM9waQKBgQDsjKVYRqn0EquMmckZFKLTIR0aJbw7oAJ35FISYqM3DExT7x3dq6JpnfOAGdcm\
        7kw2eeolMq/3HffA2r9rLaS55CJd9V8BqKX5SxDNU8dZGxUs7L5oWBlII2z36ubx/4fPcIUa1nvC\
        gmNdNoVCFEuNDd5LYrWS6TbLL/4zYTr2TQKBgQCIdWPcTPJ+pni0qLVW+bApvvmNU5oCvZ0tj/VJ\
        N4K7iwlShFfSNNFQ9xsC38fWt5PONIW0VRpX2NuAw0iH9xEKURy9DGuz+qtY//HSx53zG/GKgAoK\
        1YAip1VNG7V28NQV4zkrytRNsUdFESTKGBnITtYUb8X7Dh+CEPI3k8CU0QKBgQDQNzDnljPNEo4M\
        UeWwfPih7TjnpiWdOkhR7hjL9CUEtH+PNiBM2eI5I36N2LEIpKNTJFcU7Rv04l0NVb8+gUvJEOWr\
        XOuG00NdP1UH12HWrj8ibzVfNYTzebNWOl+Uzj9mOf3/1KHVYd5C01XTB3hFLdro8ncvXLcNfS49\
        Xa1/1QKBgBC/LjE0MJtPPBk77f9Ns1c7SxAbKjV+Xo5SljVAhXPugB7gIIQP6hpgbbxnOSi7VPNa\
        FtY5C8gA/mzcnIy1ucG5KY3bs/BwKvlyNuECnYpaWpi3gwLADiDXfe8fzUxBIV78WDjQTcHs5P9O\
        8W0F23mxBFcFUs/DvBIuup01rMay";
    let der = crate::session::base64_decode(TEST_RSA_PKCS8_B64).expect("valid test rsa base64");
    rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
        &rustls::pki_types::PrivatePkcs8KeyDer::from(der),
        &rcgen::PKCS_RSA_SHA256,
    )
    .expect("valid test rsa pkcs8 key")
}

#[cfg(test)]
impl CbcAlgorithm {
    fn encrypter_decrypter(
        &self,
        mac_key: &[u8],
        aes_key: &[u8],
    ) -> (Box<dyn MessageEncrypter>, Box<dyn MessageDecrypter>) {
        let enc = Box::new(CbcMessageEncrypter {
            cipher: AesBlock::new(self.aes, aes_key),
            mac_key: hmac::Key::new(self.mac.ring_alg(), mac_key),
            mac_len: self.mac.len(),
            rng: SystemRandom::new(),
        });
        let dec = Box::new(CbcMessageDecrypter {
            cipher: AesBlock::new(self.aes, aes_key),
            mac_key: hmac::Key::new(self.mac.ring_alg(), mac_key),
            mac_len: self.mac.len(),
        });
        (enc, dec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::explain_flow_error;
    use rustls::pki_types::ServerName;
    use rustls::{ContentType, ProtocolVersion};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_server_identity(
        rsa: bool,
    ) -> (
        CertificateDer<'static>,
        CertificateDer<'static>,
        PrivateKeyDer<'static>,
    ) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = if rsa {
            test_rsa_key_pair()
        } else {
            rcgen::KeyPair::generate().unwrap()
        };
        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["api.vicanso.dev".into(), "127.0.0.1".into()])
                .unwrap();
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
        (
            ca_cert.der().clone(),
            leaf_cert.der().clone(),
            PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                leaf_key.serialize_der(),
            )),
        )
    }

    fn roundtrip_and_tamper_for_alg(alg: &CbcAlgorithm) {
        let shape = alg.key_block_shape();
        let mac_key: Vec<u8> = (0..shape.enc_key_len).map(|i| (i as u8) ^ 0xA5).collect();
        let aes_key: Vec<u8> = (0..shape.fixed_iv_len).map(|i| (i as u8) ^ 0x5A).collect();
        let (mut enc, mut dec) = alg.encrypter_decrypter(&mac_key, &aes_key);

        let mut test_lens: Vec<usize> = (0..=64).collect();
        test_lens.push(MAX_TLS12_PLAINTEXT);
        for (idx, len) in test_lens.into_iter().enumerate() {
            let pt: Vec<u8> = (0..len).map(|i| ((i * 31 + idx) & 0xff) as u8).collect();
            let seq = idx as u64 + 1;
            let expected_len = enc.encrypted_payload_len(len);
            let out = enc
                .encrypt(
                    OutboundPlainMessage {
                        typ: ContentType::ApplicationData,
                        version: ProtocolVersion::TLSv1_2,
                        payload: OutboundChunks::Single(&pt),
                    },
                    seq,
                )
                .unwrap();
            assert_eq!(out.payload.as_ref().len(), expected_len);

            let mut wire = out.payload.as_ref().to_vec();
            let plain = dec
                .decrypt(
                    InboundOpaqueMessage::new(
                        ContentType::ApplicationData,
                        ProtocolVersion::TLSv1_2,
                        &mut wire,
                    ),
                    seq,
                )
                .unwrap();
            assert_eq!(plain.payload, pt.as_slice());

            if idx == 17 {
                // Verify OutboundChunks::Multiple produces an identically decryptable record.
                let chunk_slices: [&[u8]; 3] = [&pt[..5], &pt[5..11], &pt[11..]];
                let out_multi = enc
                    .encrypt(
                        OutboundPlainMessage {
                            typ: ContentType::ApplicationData,
                            version: ProtocolVersion::TLSv1_2,
                            payload: OutboundChunks::new(&chunk_slices),
                        },
                        seq + 99,
                    )
                    .unwrap();
                let mut wire_multi = out_multi.payload.as_ref().to_vec();
                let plain_multi = dec
                    .decrypt(
                        InboundOpaqueMessage::new(
                            ContentType::ApplicationData,
                            ProtocolVersion::TLSv1_2,
                            &mut wire_multi,
                        ),
                        seq + 99,
                    )
                    .unwrap();
                assert_eq!(plain_multi.payload, pt.as_slice());

                // Tamper ciphertext byte, IV byte, sequence number, and truncated/unaligned lengths.
                for flip_idx in [0usize, 16, out.payload.as_ref().len() - 1] {
                    let mut bad = out.payload.as_ref().to_vec();
                    bad[flip_idx] ^= 0x01;
                    assert!(matches!(
                        dec.decrypt(
                            InboundOpaqueMessage::new(
                                ContentType::ApplicationData,
                                ProtocolVersion::TLSv1_2,
                                &mut bad,
                            ),
                            seq,
                        ),
                        Err(Error::DecryptError)
                    ));
                }
                let mut bad_seq = out.payload.as_ref().to_vec();
                assert!(matches!(
                    dec.decrypt(
                        InboundOpaqueMessage::new(
                            ContentType::ApplicationData,
                            ProtocolVersion::TLSv1_2,
                            &mut bad_seq,
                        ),
                        seq + 1,
                    ),
                    Err(Error::DecryptError)
                ));
                let mut short = out.payload.as_ref()[..AES_BLOCK_LEN].to_vec();
                assert!(matches!(
                    dec.decrypt(
                        InboundOpaqueMessage::new(
                            ContentType::ApplicationData,
                            ProtocolVersion::TLSv1_2,
                            &mut short,
                        ),
                        seq,
                    ),
                    Err(Error::DecryptError)
                ));
                let mut unaligned = out.payload.as_ref().to_vec();
                unaligned.pop();
                assert!(matches!(
                    dec.decrypt(
                        InboundOpaqueMessage::new(
                            ContentType::ApplicationData,
                            ProtocolVersion::TLSv1_2,
                            &mut unaligned,
                        ),
                        seq,
                    ),
                    Err(Error::DecryptError)
                ));
            }
        }
    }

    #[test]
    fn cbc_record_roundtrip_and_tamper_detection_across_all_algorithms() {
        let aes256_sha256 = CbcAlgorithm {
            aes: AesKeySize::Aes256,
            mac: MacAlg::Sha256,
        };
        roundtrip_and_tamper_for_alg(&AES_128_CBC_SHA256);
        roundtrip_and_tamper_for_alg(&AES_256_CBC_SHA);
        roundtrip_and_tamper_for_alg(&AES_128_CBC_SHA);
        roundtrip_and_tamper_for_alg(&aes256_sha256);
    }

    #[test]
    fn retry_and_alpn_policy_distinguish_cipher_negotiation_from_cert_or_h2() {
        for alert in [
            AlertDescription::HandshakeFailure,
            AlertDescription::InsufficientSecurity,
            AlertDescription::ProtocolVersion,
            AlertDescription::InternalError,
        ] {
            let err = anyhow::Error::from(Error::AlertReceived(alert)).context("源站 TLS");
            assert!(should_retry_with_legacy_cbc(&err), "{alert:?}");
        }
        let compat_err = anyhow::Error::from(Error::PeerIncompatible(
            rustls::PeerIncompatible::NoCipherSuitesInCommon,
        ))
        .context("源站 TLS");
        assert!(should_retry_with_legacy_cbc(&compat_err));

        for no_retry in [
            Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
            Error::InvalidCertificate(rustls::CertificateError::Expired),
            Error::InvalidCertificate(rustls::CertificateError::NotValidForName),
            Error::AlertReceived(AlertDescription::CertificateRequired),
            Error::AlertReceived(AlertDescription::UnrecognisedName),
        ] {
            let err = anyhow::Error::from(no_retry).context("源站 TLS");
            assert!(!should_retry_with_legacy_cbc(&err), "{err}");
        }
        let io_reset = anyhow::Error::from(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset",
        ))
        .context("源站 TLS");
        assert!(!should_retry_with_legacy_cbc(&io_reset));

        assert!(!allows_legacy_cbc_alpn(&[b"h2".to_vec()]));
        assert!(allows_legacy_cbc_alpn(&[b"http/1.1".to_vec()]));
        assert!(allows_legacy_cbc_alpn(&[
            b"h2".to_vec(),
            b"http/1.1".to_vec()
        ]));
        assert!(allows_legacy_cbc_alpn(&[]));
        assert_eq!(
            legacy_cbc_alpn(&[b"h2".to_vec(), b"http/1.1".to_vec()]),
            vec![b"http/1.1".to_vec()]
        );
        assert_eq!(
            legacy_cbc_alpn(&[b"h2".to_vec()]),
            vec![b"http/1.1".to_vec()]
        );
        assert!(legacy_cbc_alpn(&[]).is_empty());
    }

    #[test]
    fn explain_flow_error_formats_helpful_tls_causes() {
        let hs = anyhow::Error::from(Error::AlertReceived(AlertDescription::HandshakeFailure))
            .context("源站 TLS");
        let hs_msg = explain_flow_error(&hs);
        assert!(hs_msg.contains("源站 TLS。猜测："), "{hs_msg}");
        assert!(hs_msg.contains("密码套件"), "{hs_msg}");

        let unknown = anyhow::Error::from(Error::InvalidCertificate(
            rustls::CertificateError::UnknownIssuer,
        ))
        .context("源站 TLS");
        assert!(explain_flow_error(&unknown).contains("根证书"));

        let expired =
            anyhow::Error::from(Error::InvalidCertificate(rustls::CertificateError::Expired))
                .context("源站 TLS");
        assert!(explain_flow_error(&expired).contains("已过期"));

        let bad_name = anyhow::Error::from(Error::InvalidCertificate(
            rustls::CertificateError::NotValidForName,
        ))
        .context("源站 TLS");
        assert!(explain_flow_error(&bad_name).contains("域名"));

        let bare = anyhow::Error::msg("源站 TLS");
        assert!(explain_flow_error(&bare).contains("握手失败"));
    }

    #[tokio::test]
    async fn tls12_cbc_only_server_fails_with_default_config_and_succeeds_with_legacy_compat() {
        let rsa_id = test_server_identity(true);
        let ecdsa_id = test_server_identity(false);
        let payload = vec![b'C'; 42_000];

        for (suite, is_rsa) in [
            (TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA256, true),
            (TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA, true),
            (TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA, true),
            (TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA256, false),
            (TLS_ECDHE_ECDSA_WITH_AES_256_CBC_SHA, false),
            (TLS_ECDHE_ECDSA_WITH_AES_128_CBC_SHA, false),
        ] {
            let (ca_der, leaf_der, key_der) = if is_rsa { &rsa_id } else { &ecdsa_id };
            let mut roots = RootCertStore::empty();
            roots.add(ca_der.clone()).unwrap();
            let server_cfg =
                rustls::ServerConfig::builder_with_provider(cbc_only_provider_for_tests(suite))
                    .with_protocol_versions(&[&rustls::version::TLS12])
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(vec![leaf_der.clone(), ca_der.clone()], key_der.clone_key())
                    .unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let reply = payload.clone();

            tokio::spawn(async move {
                // Connection 1: default AEAD-only client fails handshake.
                if let Ok((sock, _)) = listener.accept().await {
                    let _ = acceptor.accept(sock).await;
                }
                // Connection 2: legacy compat client succeeds and exchanges >40 KB.
                if let Ok((sock, _)) = listener.accept().await {
                    let mut tls = acceptor.accept(sock).await.unwrap();
                    let mut req = [0u8; 4];
                    tls.read_exact(&mut req).await.unwrap();
                    assert_eq!(&req, b"ping");
                    tls.write_all(&reply).await.unwrap();
                    tls.shutdown().await.unwrap();
                }
            });

            let default_conn = tokio::net::TcpStream::connect(addr).await.unwrap();
            let default_tls = tokio_rustls::TlsConnector::from(Arc::new(build_client_config(
                &roots,
                false,
                Arc::new(rustls::NoKeyLog {}),
            )))
            .connect(
                ServerName::try_from("api.vicanso.dev").unwrap(),
                default_conn,
            )
            .await;
            assert!(
                default_tls.is_err(),
                "default AEAD config must fail against CBC-only {:?}",
                suite.suite()
            );

            let compat_conn = tokio::net::TcpStream::connect(addr).await.unwrap();
            let mut compat_tls = tokio_rustls::TlsConnector::from(Arc::new(build_client_config(
                &roots,
                true,
                Arc::new(rustls::NoKeyLog {}),
            )))
            .connect(
                ServerName::try_from("api.vicanso.dev").unwrap(),
                compat_conn,
            )
            .await
            .unwrap();
            assert_eq!(
                compat_tls.get_ref().1.negotiated_cipher_suite(),
                Some(suite)
            );
            assert_eq!(
                compat_tls.get_ref().1.protocol_version(),
                Some(ProtocolVersion::TLSv1_2)
            );
            compat_tls.write_all(b"ping").await.unwrap();
            let mut got = Vec::new();
            compat_tls.read_to_end(&mut got).await.unwrap();
            assert_eq!(got.len(), payload.len());
            assert_eq!(got, payload);
        }
    }
}
