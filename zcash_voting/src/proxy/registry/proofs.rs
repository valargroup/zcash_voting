//! The registry entry keys the host's participation reader proves (contract
//! §11.6) and what it established for each.

use zcash_vote_delegate::delegate_entry_store_key;

/// Most bytes a proven registry entry's value may hold.
pub const MAX_REGISTRY_ENTRY_BYTES: usize = 64 * 1024;

/// A registry entry for the participation reader to prove: the `vote` store
/// key `0x1A 0x01 || u32be(d)` with `d ≥ 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RegistryProofRequest {
    /// The entry's index `d`.
    pub delegate_index: u32,
}

impl RegistryProofRequest {
    /// The store key to prove.
    pub fn store_key(&self) -> Vec<u8> {
        delegate_entry_store_key(self.delegate_index).to_vec()
    }

    /// Whether a membership proof of this key may claim `value`: 1 to
    /// [`MAX_REGISTRY_ENTRY_BYTES`]. An empty value is never admitted, since
    /// the chain stores none and a proof answer uses it to claim absence.
    pub fn admits(&self, value: &[u8]) -> bool {
        (1..=MAX_REGISTRY_ENTRY_BYTES).contains(&value.len())
    }
}

/// What the participation reader established for one store key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvenValue {
    /// The value bytes, proven present under a verified header.
    Present(Vec<u8>),
    /// The key, proven absent.
    Absent,
    /// No proof could be fetched or verified.
    Unavailable,
}

/// One proven entry key, as one evidence answer returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvenRecord {
    /// The key that was proven.
    pub request: RegistryProofRequest,
    /// What the reader established for it.
    pub value: ProvenValue,
}
