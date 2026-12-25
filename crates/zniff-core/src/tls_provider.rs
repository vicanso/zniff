//! Shared `rustls` `ring` crypto provider and config builder helpers.
//!
//! `rustls 0.23.48+` deprecated `rustls::crypto::ring::default_provider()` (no post-quantum
//! key-exchange support) and `0.23.49` deprecated `ClientConfig::builder()`,
//! `ServerConfig::builder()`, and `WebPkiClientVerifier::builder()` in favor of explicit
//! `builder_with_provider(...)`. `zniff` intentionally retains `ring` across desktop,
//! headless/Docker, iOS, and Android to avoid `aws-lc-sys` CMake/NASM build requirements
//! and duplicate crypto stacks alongside `rcgen` / `ring`.

use std::sync::{Arc, Once, OnceLock};

use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, ConfigBuilder, RootCertStore, ServerConfig, WantsVerifier};

/// Constructs an unshared `ring`-backed [`CryptoProvider`] (for callers such as
/// `legacy_tls` that customize cipher suites before wrapping in [`Arc`]).
pub fn ring_crypto_provider_raw() -> CryptoProvider {
    #[allow(deprecated)]
    rustls::crypto::ring::default_provider()
}

/// Returns the cached process-wide `ring`-backed [`CryptoProvider`] without reallocating.
pub fn default_crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    Arc::clone(PROVIDER.get_or_init(|| Arc::new(ring_crypto_provider_raw())))
}

/// Idempotently installs the `ring`-backed [`CryptoProvider`] as the process-level default
/// for any code consulting [`CryptoProvider::get_default`].
pub fn install_default_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = ring_crypto_provider_raw().install_default();
    });
}

/// Creates a [`ClientConfig`] builder pre-wired with [`default_crypto_provider`] and
/// safe default TLS protocol versions (TLS 1.3 + TLS 1.2).
pub fn tls_client_config_builder() -> ConfigBuilder<ClientConfig, WantsVerifier> {
    ClientConfig::builder_with_provider(default_crypto_provider())
        .with_safe_default_protocol_versions()
        .expect("ring provider supports safe default TLS protocol versions")
}

/// Creates a [`ServerConfig`] builder pre-wired with [`default_crypto_provider`] and
/// safe default TLS protocol versions (TLS 1.3 + TLS 1.2).
pub fn tls_server_config_builder() -> ConfigBuilder<ServerConfig, WantsVerifier> {
    ServerConfig::builder_with_provider(default_crypto_provider())
        .with_safe_default_protocol_versions()
        .expect("ring provider supports safe default TLS protocol versions")
}

/// Creates a [`rustls::server::ClientCertVerifierBuilder`] pre-wired with
/// [`default_crypto_provider`].
pub fn webpki_client_verifier_builder(
    roots: Arc<RootCertStore>,
) -> rustls::server::ClientCertVerifierBuilder {
    rustls::server::WebPkiClientVerifier::builder_with_provider(roots, default_crypto_provider())
}
