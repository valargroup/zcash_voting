//! The proxy delegation registry client (contract §11.10 and §11.11). It is
//! transport-agnostic. The host fetches bytes and runs the participation
//! reader's proofs against the vote chain RPC host its participation check
//! uses. In the order a round uses them:
//!
//! 1. [`RegistryCache::from_response`] reads the whole registry.
//! 2. A [`RegistryView`] over it and the delegates the wallet features
//!    ([`FeaturedDelegate`](crate::wire::FeaturedDelegate), its app data)
//!    browses, searches handles and answers a paste or scan.
//! 3. [`confirm_proof_requests`] and [`check_delegates`] check each chosen
//!    delegate's proven entry before a commit.
//!
//! Only proven entries are trusted. The cache can at most change what is
//! shown, never what a commit accepts.

mod listing;
mod pre_proving;
mod proofs;
mod registry_cache;
mod view;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};

pub use pre_proving::{check_delegates, confirm_proof_requests};
pub use proofs::{ProvenRecord, ProvenValue, RegistryProofRequest, MAX_REGISTRY_ENTRY_BYTES};
pub use registry_cache::{ChainReadError, RegistryCache, REGISTRY_LIMIT};
pub use view::RegistryView;

/// Bytes from padded standard base64 with zero padding bits, as Go's
/// `encoding/json` writes (contract §0). The engine rejects any other
/// encoding, so equal bytes have one accepted text.
pub(in crate::proxy) fn base64_bytes(text: &str) -> Option<Vec<u8>> {
    BASE64.decode(text).ok()
}

#[cfg(test)]
mod tests;
