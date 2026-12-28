//! The ID of a voting round with a Bonsai address list, as the vote chain derives it.

use bonsai_vote::delegation::{halves, poseidon, Fp};

use super::field::{field, field_bytes};

const ROUND_TAG: &[u8] = b"bonsai voting round";
const CHAIN_ID_PERSONALIZATION: &[u8] = b"ZVoteChainID";

/// The setup of a round, as the vote chain publishes it. The round ID commits to
/// all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundSetup {
    /// Vote chain height that created the round.
    pub created_at_height: u64,
    /// Hash of the Zcash block whose balances count.
    pub snapshot_blockhash: [u8; 32],
    /// Hash of the round's proposals.
    pub proposals_hash: [u8; 32],
    /// Unix seconds.
    pub vote_end_time: u64,
    /// Root of the Ironwood nullifier tree, which Bonsai voting does not use.
    pub nullifier_imt_root: [u8; 32],
    /// Root of the note commitment tree, which Bonsai voting does not use.
    pub nc_root: [u8; 32],
    /// Root of the address list tree.
    pub address_list_root: [u8; 32],
    /// Number of addresses on the list.
    pub address_list_size: u64,
}

impl RoundSetup {
    /// The round ID on the vote chain `vote_chain_id`, or `None` if a root is not a
    /// canonical field element.
    ///
    /// `Poseidon("bonsai voting round", base, list root, list size, chain low, chain high)`,
    /// where `base` is the ID the same round has without a list and the chain
    /// values are the halves of BLAKE2b-256 of the chain ID.
    pub fn round_id(&self, vote_chain_id: &str) -> Option<[u8; 32]> {
        let (blockhash_low, blockhash_high) = halves(self.snapshot_blockhash);
        let (proposals_low, proposals_high) = halves(self.proposals_hash);
        let base = poseidon([
            Fp::from(self.created_at_height),
            blockhash_low,
            blockhash_high,
            proposals_low,
            proposals_high,
            Fp::from(self.vote_end_time),
            field(self.nullifier_imt_root)?,
            field(self.nc_root)?,
        ]);
        let mut round_tag = [0; 32];
        round_tag[..ROUND_TAG.len()].copy_from_slice(ROUND_TAG);
        let chain = blake2b_simd::Params::new()
            .hash_length(32)
            .personal(CHAIN_ID_PERSONALIZATION)
            .hash(vote_chain_id.as_bytes());
        let (chain_low, chain_high) = halves(chain.as_bytes().try_into().expect("32 bytes"));
        Some(field_bytes(poseidon([
            field(round_tag)?,
            base,
            field(self.address_list_root)?,
            Fp::from(self.address_list_size),
            chain_low,
            chain_high,
        ])))
    }
}
