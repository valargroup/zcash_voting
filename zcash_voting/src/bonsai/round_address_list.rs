//! Authentication of the address list root a round commits to.

use thiserror::Error;

use super::RoundSetup;
use crate::config::AuthenticatedRound;

/// The address list root of an authenticated round.
///
/// The only way to get one is [`Self::authenticate`], so a list can never be
/// checked against a root that a server chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundAddressList {
    round_id: [u8; 32],
    root: [u8; 32],
    size: u64,
}

/// Why a round's address list root was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum RoundAddressListError {
    /// The published setup is not the one the signed round ID commits to.
    #[error("round details do not match the signed round ID")]
    WrongRoundId,
}

impl RoundAddressList {
    /// Accepts the setup a server published for a round only if the round ID
    /// derived from it is the signed one.
    ///
    /// `round` must come from a resolved voting config, which checked its
    /// signature. `setup` may come from any server. `vote_chain_id` is the
    /// wallet's configured voting chain.
    pub fn authenticate(
        round: &AuthenticatedRound,
        vote_chain_id: &str,
        setup: &RoundSetup,
    ) -> Result<Self, RoundAddressListError> {
        let round_id = setup
            .round_id(vote_chain_id)
            .filter(|round_id| hex::encode(round_id) == round.round_id)
            .ok_or(RoundAddressListError::WrongRoundId)?;
        Ok(Self {
            round_id,
            root: setup.address_list_root,
            size: setup.address_list_size,
        })
    }

    pub(super) fn round_id(&self) -> [u8; 32] {
        self.round_id
    }

    /// Root of the list's Poseidon tree.
    pub fn root(&self) -> [u8; 32] {
        self.root
    }

    /// Number of addresses on the list.
    pub fn size(&self) -> u64 {
        self.size
    }
}
