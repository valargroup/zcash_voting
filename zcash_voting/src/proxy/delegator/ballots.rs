//! The round's whole delegate ballot list (contract §8 `DelegateBallots`),
//! read from the one answer the host fetches. The status view reads chosen
//! delegates' ballots from it, never from a per-delegate query, so the server
//! does not learn whom the delegator follows (plan §4.4 Status view).

use std::collections::BTreeMap;

use hex::FromHex as _;
use serde::Deserialize;

use crate::{
    proxy::registry::{base64_bytes, REGISTRY_LIMIT},
    types::{validate_vote_round_id_hex, MAX_PROPOSAL_ID},
    wire::ProxyDelegationError,
};

/// The most ballots a round holds, one per delegate index, and the `limit`
/// the client asks for, so one answer holds the whole list.
const DELEGATE_BALLOTS_LIMIT: u32 = REGISTRY_LIMIT;

/// The REST path of `round_id`'s whole delegate ballot list, for a round id
/// of 64 lowercase hex digits.
pub fn delegate_ballots_path(round_id: &str) -> String {
    format!("/shielded-vote/v1/delegate-ballots/{round_id}?limit={DELEGATE_BALLOTS_LIMIT}")
}

/// The ballot list of one round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegateBallotList {
    round_id: [u8; 32],
    /// Each delegate's options, one per proposal in proposal order.
    ballots: BTreeMap<u32, Vec<u32>>,
}

impl DelegateBallotList {
    /// `round_id`'s whole list from the answer to
    /// [`delegate_ballots_path`].
    ///
    /// The answer holds at most 2,000 ballots for the round, each with 1 to 50 options, indices strictly ascending, and no
    /// continuation (`next_start_after` 0), so a server cannot skip a
    /// ballot. Zero values may be omitted and unknown fields are ignored.
    pub fn from_response(round_id: &str, body: &[u8]) -> Result<Self, ProxyDelegationError> {
        validate_vote_round_id_hex(round_id)?;
        let round_id =
            <[u8; 32]>::from_hex(round_id).expect("a valid round id is 64 lowercase hex digits");
        let invalid = |problem: String| {
            ProxyDelegationError::other(format!("the delegate ballot list is not valid: {problem}"))
        };
        let answer: BallotsWire = serde_json::from_slice(body)
            .map_err(|error| invalid(format!("the ballot list does not parse: {error}")))?;
        if answer.ballots.len() > DELEGATE_BALLOTS_LIMIT as usize {
            return Err(invalid(format!(
                "the ballot list holds {} ballots, more than {DELEGATE_BALLOTS_LIMIT}",
                answer.ballots.len()
            )));
        }
        if answer.next_start_after != 0 {
            return Err(invalid(format!(
                "the ballot list continues after {}, so it is not whole",
                answer.next_start_after
            )));
        }
        let mut last_index = 0;
        let mut ballots = BTreeMap::new();
        for ballot in answer.ballots {
            if base64_bytes(&ballot.vote_round_id).as_deref() != Some(round_id.as_slice()) {
                return Err(invalid(format!(
                    "delegate {}'s ballot is for another round",
                    ballot.delegate_index
                )));
            }
            if ballot.delegate_index <= last_index {
                return Err(invalid(format!(
                    "delegate {}'s ballot is out of order after {last_index}",
                    ballot.delegate_index
                )));
            }
            if ballot.options.is_empty() || ballot.options.len() > MAX_PROPOSAL_ID as usize {
                return Err(invalid(format!(
                    "delegate {}'s ballot has {} options",
                    ballot.delegate_index,
                    ballot.options.len()
                )));
            }
            last_index = ballot.delegate_index;
            ballots.insert(ballot.delegate_index, ballot.options);
        }
        Ok(Self { round_id, ballots })
    }

    /// `delegate_index`'s options in proposal order, if it has a ballot.
    pub fn options(&self, delegate_index: u32) -> Option<&[u32]> {
        self.ballots.get(&delegate_index).map(Vec::as_slice)
    }

    /// Whether the list is `round_id`'s.
    pub(super) fn is_for_round(&self, round_id: &str) -> bool {
        hex::encode(self.round_id) == round_id
    }
}

/// `QueryDelegateBallotsResponse` as the REST API encodes it.
#[derive(Deserialize)]
struct BallotsWire {
    #[serde(default)]
    ballots: Vec<BallotWire>,
    #[serde(default)]
    next_start_after: u32,
}

/// One `DelegateBallotRecord`; the round id is standard Base64.
#[derive(Deserialize)]
struct BallotWire {
    #[serde(default)]
    vote_round_id: String,
    #[serde(default)]
    delegate_index: u32,
    #[serde(default)]
    options: Vec<u32>,
}
