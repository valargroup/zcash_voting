//! Proxy delegation formats shared by the vote chain, wallets, Vizor and
//! coordinator tooling (proxy delegation contracts-v1).
//!
//! The crate is pure. It encodes, hashes, parses and checks, and never touches
//! the network, storage or a proving system. By contract section:
//!
//! - Digests (§0, §4): [`proxy_batch_sighash`] (D1) and
//!   [`proxy_batch_digest`].
//! - Canonical X handles and post ids (§2.5): [`is_canonical_handle`] and
//!   [`is_canonical_proof_id`].
//! - Chain state (§3): the entry's store key and [`ProxyDelegateEntry`].
//! - Delegate address (§11.2): [`DelegateAddress`] and its fingerprint.
//! - DC secrets (§11.1): [`hotkey_round_key`] and [`dc_seed`].
//! - Chain errors (§6): the [`ProxyChainError`]s clients act on.
//!
//! Golden vectors live in `test-vectors/proxy_delegation_v1.json`.

mod batch_sighash;
mod chain_errors;
mod dc_secrets;
mod delegate_address;
mod delegate_entry;
mod handle;
mod store_keys;

pub use batch_sighash::{
    proxy_batch_digest, proxy_batch_sighash, DigestError, ProxyDelegationActionFields,
    ProxyDelegationBatchFields, PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN,
};
pub use chain_errors::{ProxyChainError, VOTE_CODESPACE};
pub use dc_secrets::{dc_seed, hotkey_round_key, DcSeedInputs, DcShareLayout, ZcashNetwork};
pub use delegate_address::{DelegateAddress, DelegateAddressError, DELEGATE_ADDRESS_HRP};
pub use delegate_entry::{DelegateStatus, EntryDecodeError, ProxyDelegateEntry};
pub use handle::{is_canonical_handle, is_canonical_proof_id, normalize_handle};
pub use store_keys::{delegate_entry_store_key, POOL_PROPOSAL_ID};
