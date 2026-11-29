//! The slot plan: each slot's nullifier and spend-auth randomizer, written
//! with the allocation (`planner`) and never changed.
//!
//! The slot nullifier is `Poseidon(nk, TAG + dc_slot, round, van_comm_rand)`
//! (contract §10), from the circuit's helper, the hotkey's `nk` and the
//! bundle's stored `van_comm_rand`. `alpha_v` fixes the DC's `r_vpk`, so a
//! re-prove republishes the same key and a re-sign signs under it again.
//! Building the DC checks that the hotkey reproduces the stored nullifier.

use std::fmt;
use voting_crypto_deps::CircuitValue as _;

use rusqlite::{named_params, Connection};
use zcash_vote_delegate::DcShareLayout;
use zeroize::Zeroizing;

use crate::{
    backend::{
        orchard::keys::FullViewingKey,
        pasta_curves::{
            group::ff::{FromUniformBytes, PrimeField},
            pallas,
        },
    },
    hotkey::{spending_key_from_hotkey_seed, VOTING_HOTKEY_ACCOUNT_INDEX},
    types::{Network, VotingError},
};

/// A committed `(d, w, slot, layout)` with the nullifier and randomizer every
/// proof and signature of the DC reuses. `Debug` never prints the randomizer.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PlannedSlot {
    /// Position in the batch.
    pub(crate) dc_slot: u8,
    pub(crate) delegate_index: u32,
    pub(crate) weight_ballots: u64,
    pub(crate) layout: DcShareLayout,
    /// The slot nullifier the DC's proof publishes.
    pub(crate) dc_slot_nullifier: [u8; 32],
    /// Canonical encoding of the spend-auth randomizer.
    pub(crate) alpha_v: [u8; 32],
}

impl fmt::Debug for PlannedSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannedSlot")
            .field("dc_slot", &self.dc_slot)
            .field("delegate_index", &self.delegate_index)
            .field("weight_ballots", &self.weight_ballots)
            .field("layout", &self.layout)
            .field("dc_slot_nullifier", &hex::encode(self.dc_slot_nullifier))
            .finish_non_exhaustive()
    }
}

/// The round hotkey's slot nullifier key for one round.
pub(crate) struct SlotNullifierKey {
    nk: pallas::Base,
    round: pallas::Base,
}

impl SlotNullifierKey {
    /// The key of the round hotkey `hotkey_seed` under `network` for
    /// `round_id`, canonical lowercase hex.
    pub(crate) fn new(
        hotkey_seed: &[u8],
        network: Network,
        round_id: &str,
    ) -> Result<Self, VotingError> {
        let spending_key =
            spending_key_from_hotkey_seed(hotkey_seed, network, VOTING_HOTKEY_ACCOUNT_INDEX)?;
        Ok(Self {
            nk: voting_crypto_deps::nullifier_key(&FullViewingKey::from(&spending_key))
                .circuit_value(),
            round: canonical_base("vote round id", &decode_round_id(round_id)?)?,
        })
    }

    /// The nullifier of slot `dc_slot` in the batch of a bundle whose VANs
    /// carry `van_comm_rand`.
    pub(crate) fn slot_nullifier(
        &self,
        van_comm_rand: &[u8; 32],
        dc_slot: u8,
    ) -> Result<[u8; 32], VotingError> {
        let rand = canonical_base("van_comm_rand", van_comm_rand)?;
        Ok(voting_circuits::proxy_delegation::dc_slot_nullifier_hash(
            self.nk, self.round, rand, dc_slot,
        )
        .to_repr())
    }
}

/// A uniformly random spend-auth randomizer from `rng`, encoded.
pub(crate) fn random_alpha_v<R: rand::RngCore + rand::CryptoRng>(rng: &mut R) -> [u8; 32] {
    let mut wide = Zeroizing::new([0u8; 64]);
    rng.fill_bytes(wide.as_mut_slice());
    pallas::Scalar::from_uniform_bytes(&wide).to_repr()
}

/// Reads the bundle's slots in slot order.
pub(crate) fn load_planned_slots(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
    bundle_index: u32,
) -> Result<Vec<PlannedSlot>, VotingError> {
    let mut statement = conn
        .prepare(
            "SELECT dc_slot, delegate_index, weight_ballots, layout, dc_slot_nf, alpha_v
               FROM proxy_slots
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index
              ORDER BY dc_slot",
        )
        .map_err(|error| VotingError::from_sqlite("prepare proxy slot query", &error))?;
    statement
        .query_map(
            named_params! {
                ":round_id": round_id,
                ":wallet_id": wallet_id,
                ":bundle_index": i64::from(bundle_index),
            },
            |row| {
                Ok(PlannedSlot {
                    dc_slot: row.get(0)?,
                    delegate_index: row.get(1)?,
                    weight_ballots: row.get(2)?,
                    layout: crate::proxy::layout_column(row, 3)?,
                    dc_slot_nullifier: row.get(4)?,
                    alpha_v: row.get(5)?,
                })
            },
        )
        .and_then(|rows| rows.collect())
        .map_err(|error| VotingError::from_sqlite_read("load proxy slots", &error))
}

/// The 32 bytes of a canonical lowercase-hex round id.
pub(crate) fn decode_round_id(round_id: &str) -> Result<[u8; 32], VotingError> {
    hex::decode(round_id)
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| VotingError::InvalidInput {
            message: format!("vote round id {round_id:?} is not 32 hex-encoded bytes"),
        })
}

/// Parses a canonical Pallas base-field encoding.
pub(crate) fn canonical_base(name: &str, bytes: &[u8; 32]) -> Result<pallas::Base, VotingError> {
    Option::from(pallas::Base::from_repr(*bytes)).ok_or_else(|| VotingError::InvalidInput {
        message: format!("{name} is not a canonical Pallas field element"),
    })
}
