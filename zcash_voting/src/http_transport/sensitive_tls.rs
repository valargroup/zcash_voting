//! TLS policy for requests that carry voter-specific data.

use std::sync::Arc;

use rustls::{
    client::Resumption,
    crypto::{aws_lc_rs, CryptoProvider},
    ClientConfig, RootCertStore,
};

/// TLS client configuration for every request that carries voter-specific
/// data: helper shares and their status, vote-chain submissions and lookups,
/// vote-tree sync, and PIR queries.
///
/// It offers TLS 1.3 with only the hybrid post-quantum key exchange groups
/// `X25519MLKEM768` and `SECP256R1MLKEM768`, so recorded traffic stays
/// unreadable after a break of the classical curves. A server that supports
/// neither fails the handshake. There is no classical fallback. Resumption and
/// early data are off, so every connection runs a full hybrid handshake and no
/// request byte leaves before it completes. Server certificates are checked
/// against the WebPKI roots.
///
/// The config uses the `aws-lc-rs` provider directly and never reads the
/// process default, so a host's own provider choice doesn't weaken it.
/// [`DirectRoute`](super::DirectRoute) applies it to every request. A host
/// that opens its own TLS for SDK traffic, such as a Tor route, should use it
/// too. ALPN is left empty for the caller to set.
pub fn sensitive_route_tls_config() -> ClientConfig {
    sensitive_route_tls_config_with_roots(RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
}

/// Builds [`sensitive_route_tls_config`] over `roots` instead of the WebPKI
/// roots.
pub(super) fn sensitive_route_tls_config_with_roots(roots: RootCertStore) -> ClientConfig {
    let provider = CryptoProvider {
        kx_groups: vec![
            aws_lc_rs::kx_group::X25519MLKEM768,
            aws_lc_rs::kx_group::SECP256R1MLKEM768,
        ],
        ..aws_lc_rs::default_provider()
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("the aws-lc-rs provider supports TLS 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.resumption = Resumption::disabled();
    config.enable_early_data = false;
    config
}
