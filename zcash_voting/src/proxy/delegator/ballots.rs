//! The round's whole delegate ballot list (contract §8 `DelegateBallots`),
//! built from pages the host fetches. The status view reads chosen
//! delegates' ballots from it, never from a per-delegate query, so the server
//! does not learn whom the delegator follows (plan §4.4 Status view).

use std::collections::BTreeMap;

use hex::FromHex as _;
use serde::Deserialize;

use crate::{
    proxy::registry::base64_bytes,
    types::{validate_vote_round_id_hex, MAX_PROPOSAL_ID},
    wire::ProxyDelegationError,
};

/// The page size hosts ask for and the most ballots a page may carry. The
/// chain refuses a larger `limit`.
const DELEGATE_BALLOTS_PAGE_LIMIT: usize = 1_000;

/// The ballot list of one round, complete once its last page is added.
/// Paging rules are on [`add_page`](Self::add_page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegateBallotList {
    round_id: [u8; 32],
    /// Each delegate's options, one per proposal in proposal order.
    ballots: BTreeMap<u32, Vec<u32>>,
    /// `None` once the list is complete.
    next_start_after: Option<u32>,
}

impl DelegateBallotList {
    /// An empty list for `round_id`, whose first page is fetched with
    /// `start_after = 0`.
    pub fn new(round_id: &str) -> Result<Self, ProxyDelegationError> {
        validate_vote_round_id_hex(round_id)?;
        let round_id =
            <[u8; 32]>::from_hex(round_id).expect("a valid round id is 64 lowercase hex digits");
        Ok(Self {
            round_id,
            ballots: BTreeMap::new(),
            next_start_after: Some(0),
        })
    }

    /// The `start_after` for the next page, or `None` once complete.
    pub fn next_start_after(&self) -> Option<u32> {
        self.next_start_after
    }

    /// Whether the last page was added.
    pub fn is_complete(&self) -> bool {
        self.next_start_after.is_none()
    }

    /// Checks and adds the page fetched with
    /// [`next_start_after`](Self::next_start_after). On failure the list is
    /// unchanged.
    ///
    /// A page holds at most 1,000 ballots for the round, each with 1 to 50
    /// options, indices strictly ascending above `start_after`.
    /// `next_start_after` is 0 on the last page and otherwise the last
    /// ballot's index, so a server cannot skip a ballot. Zero values may be
    /// omitted and unknown fields are ignored.
    pub fn add_page(&mut self, page: &[u8]) -> Result<(), ProxyDelegationError> {
        let Some(start_after) = self.next_start_after else {
            return Err(ProxyDelegationError::other(
                "the delegate ballot list is already complete",
            ));
        };
        let invalid = |problem: String| {
            ProxyDelegationError::other(format!("a delegate ballot page is not valid: {problem}"))
        };
        let page: PageWire = serde_json::from_slice(page)
            .map_err(|error| invalid(format!("the ballot page does not parse: {error}")))?;
        if page.ballots.len() > DELEGATE_BALLOTS_PAGE_LIMIT {
            return Err(invalid(format!(
                "the ballot page holds {} ballots, more than {DELEGATE_BALLOTS_PAGE_LIMIT}",
                page.ballots.len()
            )));
        }
        let mut last_index = start_after;
        let mut ballots = Vec::with_capacity(page.ballots.len());
        for ballot in page.ballots {
            if base64_bytes(&ballot.vote_round_id).as_deref() != Some(self.round_id.as_slice()) {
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
            ballots.push((ballot.delegate_index, ballot.options));
        }
        let next_start_after = match page.next_start_after {
            0 => None,
            next if next == last_index && !ballots.is_empty() => Some(next),
            next => {
                return Err(invalid(format!(
                    "the ballot page continues after {next}, not after its last delegate"
                )))
            }
        };
        self.ballots.extend(ballots);
        self.next_start_after = next_start_after;
        Ok(())
    }

    /// `delegate_index`'s options in proposal order, if added so far.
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
struct PageWire {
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
