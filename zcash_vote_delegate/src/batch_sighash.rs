//! D1, the 0x09 `MsgProxyDelegationBatch` sighash, and the batch identity
//! derived from it (contract §4.1).
//!
//! D1 is signed with RedPallas under each DC's `r_vpk`. Its domain and the
//! three existing `SVOTE_` sighash domains are prefix-free together, so no
//! preimage of one digest can be read as another's.
//!
//! The preimage is the raw ASCII domain (no length prefix, no NUL), then
//! `lp8(chain_id)`, then fixed-width fields, hashed with unkeyed BLAKE2b-256.
//! The field encodings match vote-sdk's `x/vote/types/sighash.go`.

use std::fmt;

/// Domain of D1, the 0x09 batch sighash (§4.1).
pub const PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN: &str = "SVOTE_PROXY_DELEGATION_BATCH_SIGHASH_V1";

/// A digest preimage could not be encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestError {
    /// An `lp8` value, such as the chain id, is longer than 255 bytes.
    LengthPrefixOverflow {
        /// Length of the rejected value.
        actual: usize,
    },
    /// A list has more entries than its `writeU32As32` count can hold.
    CountOverflow {
        /// Number of entries in the rejected list.
        actual: usize,
    },
}

impl fmt::Display for DigestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthPrefixOverflow { actual } => {
                write!(
                    f,
                    "length-prefixed value must be at most 255 bytes, got {actual}"
                )
            }
            Self::CountOverflow { actual } => {
                write!(f, "list of {actual} entries does not fit a u32 count")
            }
        }
    }
}

impl std::error::Error for DigestError {}

/// The public fields of one `ProxyDelegationAction` that D1 binds, in D1 order.
/// The ZKP4 proof binds them as public inputs and `vote_auth_sig` signs D1, so
/// neither is in D1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProxyDelegationActionFields {
    /// Randomized vote-authority key that signs D1 for this DC.
    pub r_vpk: [u8; 32],
    /// Nullifier of the VAN this DC spends.
    pub van_nullifier: [u8; 32],
    /// Successor VAN carrying the weight this DC leaves behind.
    pub vote_authority_note_new: [u8; 32],
    /// The delegation commitment (DC) leaf.
    pub proxy_delegation_commitment: [u8; 32],
    /// Nullifier of the DC slot this action uses.
    pub dc_slot_nullifier: [u8; 32],
}

/// The fields of a `MsgProxyDelegationBatch` that D1 binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyDelegationBatchFields {
    /// The voting round.
    pub vote_round_id: [u8; 32],
    /// Commitment-tree anchor height. 0 exactly when the batch carries a registration.
    pub vote_comm_tree_anchor_height: u64,
    /// First height at which the chain rejects this batch.
    pub expiry_height: u64,
    /// The registration's `van_cmx` when the batch carries a registration (ZKP1).
    pub registration_van_cmx: Option<[u8; 32]>,
    /// The batch's DCs in message order.
    pub dcs: Vec<ProxyDelegationActionFields>,
}

/// Computes D1, the digest every DC's `vote_auth_sig` signs (contract §4.1).
///
/// Preimage: domain, `lp8(chain_id)`, round, anchor and expiry heights, a
/// registration flag byte then `van_cmx` if present, the DC count, and each
/// DC's index and fields. `ValidateBasic` checks message limits such as 1..8
/// DCs. Fails only for a chain id over 255 bytes or over `u32::MAX` DCs.
pub fn proxy_batch_sighash(
    chain_id: &str,
    batch: &ProxyDelegationBatchFields,
) -> Result<[u8; 32], DigestError> {
    sighash_with_expiry(chain_id, batch, batch.expiry_height)
}

/// Computes `batch_digest`, D1 with `expiry_height = 0`. Re-signed attempts of
/// one batch differ only in expiry, so they share it. The chain echoes it and
/// zcash_voting keys the submission on it.
pub fn proxy_batch_digest(
    chain_id: &str,
    batch: &ProxyDelegationBatchFields,
) -> Result<[u8; 32], DigestError> {
    sighash_with_expiry(chain_id, batch, 0)
}

/// D1 over `batch` with `expiry_height` in place of the batch's own expiry.
fn sighash_with_expiry(
    chain_id: &str,
    batch: &ProxyDelegationBatchFields,
    expiry_height: u64,
) -> Result<[u8; 32], DigestError> {
    let chain_id_length =
        u8::try_from(chain_id.len()).map_err(|_| DigestError::LengthPrefixOverflow {
            actual: chain_id.len(),
        })?;
    let dc_count = u32::try_from(batch.dcs.len()).map_err(|_| DigestError::CountOverflow {
        actual: batch.dcs.len(),
    })?;
    let mut state = blake2b_simd::Params::new().hash_length(32).to_state();
    state.update(PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN.as_bytes());
    state.update(&[chain_id_length]);
    state.update(chain_id.as_bytes());
    state.update(&batch.vote_round_id);
    write_le_32(
        &mut state,
        &batch.vote_comm_tree_anchor_height.to_le_bytes(),
    );
    write_le_32(&mut state, &expiry_height.to_le_bytes());
    match &batch.registration_van_cmx {
        Some(van_cmx) => {
            state.update(&[1]);
            state.update(van_cmx);
        }
        None => {
            state.update(&[0]);
        }
    }
    write_le_32(&mut state, &dc_count.to_le_bytes());
    for (index, dc) in (0..dc_count).zip(&batch.dcs) {
        write_le_32(&mut state, &index.to_le_bytes());
        state.update(&dc.r_vpk);
        state.update(&dc.van_nullifier);
        state.update(&dc.vote_authority_note_new);
        state.update(&dc.proxy_delegation_commitment);
        state.update(&dc.dc_slot_nullifier);
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(state.finalize().as_bytes());
    Ok(digest)
}

/// `writeU32As32` and `writeU64As32`: hashes the little-endian `value`
/// zero-padded to 32 bytes.
fn write_le_32(state: &mut blake2b_simd::State, value: &[u8]) {
    let mut slot = [0u8; 32];
    slot[..value.len()].copy_from_slice(value);
    state.update(&slot);
}
