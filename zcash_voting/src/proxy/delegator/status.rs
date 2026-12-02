//! The status view (plan §4.4 Status view, §4.5 Job), a plain view model
//! with no proofs and no reveal counter (decisions 35 and 42), and the job's
//! outcome read from it.
//!
//! The stages and ballot kinds are contracts-v1 §15.1's. While the round is
//! active a DC is `Preparing` before submission, `Submitting` while on the
//! wire, refused or not, and `Included` once landed until every share is
//! handed off (LIV-2). A delegation's ballots are its DCs'. A delegate's
//! ballot is `Submitted` or `NoBallotYet` while active, and `Counted` or
//! `NotCounted` once closed.

use std::collections::BTreeMap;

use super::DelegateBallotList;
use crate::{
    proxy::{
        batch::{proxy_batch_statuses_on, ProxyBatchStatus},
        planner::load_allocation_on,
        shares::{landed_dc_shares_on, DcDeliveryProgress, LandedDcShares},
        CommittedAllocation, ProxySlot,
    },
    session::ProxyBatchStage,
    storage::{queries, VotingDb},
    types::VotingError,
    wire::{
        DelegateBallotKind, DelegateBallotView, ProxyAllocationOutcome, ProxyAllocationStatus,
        ProxyDelegationError, ProxyDelegationStage, ProxyDelegationView, ProxyRoundPhase,
    },
};

/// The delegator's view of the wallet's allocation for `round_id`, or `None`
/// before one is committed, with the job's flags, from one read transaction
/// that writes nothing. `ballots` is the round's ballot list; without one,
/// as the job's own read needs none, each delegation's `ballot` is `None`.
pub fn status(
    db: &VotingDb,
    round_id: &str,
    ballots: Option<&DelegateBallotList>,
    phase: ProxyRoundPhase,
) -> Result<Option<ProxyAllocationStatus>, ProxyDelegationError> {
    if ballots.is_some_and(|ballots| !ballots.is_for_round(round_id)) {
        return Err(ProxyDelegationError::other(format!(
            "the delegate ballot list is not round {round_id}'s"
        )));
    }
    let Some(round) = RoundDelegations::load(db, round_id)? else {
        return Ok(None);
    };
    Ok(Some(ProxyAllocationStatus {
        delegations: round.views(ballots, phase),
        kept_ballots: round.kept_ballots()?,
        refused_by_chain: round
            .batches
            .values()
            .any(|status| status.progress == ProxyBatchStage::Refused),
        immediate_reveals_confirmed: round
            .landed
            .values()
            .filter_map(LandedDcShares::immediate_share)
            .all(|share| share.confirmed),
    }))
}

impl ProxyAllocationStatus {
    /// What the status means for the delegation job at `now_seconds`, the
    /// first that applies: `Complete` once every delegation is handed off and
    /// every share sent at once is revealed (plan §4.5 Job), `NotCounted`
    /// once one is not counted, `Expired` from `vote_end_seconds`,
    /// `Refused` while the chain refuses a batch, and otherwise the least
    /// advanced delegation's step.
    pub fn outcome(&self, now_seconds: u64, vote_end_seconds: u64) -> ProxyAllocationOutcome {
        let stages = || self.delegations.iter().map(|view| view.stage);
        if !self.delegations.is_empty()
            && stages().all(|stage| stage == ProxyDelegationStage::HandedOff)
            && self.immediate_reveals_confirmed
        {
            ProxyAllocationOutcome::Complete
        } else if stages().any(|stage| stage == ProxyDelegationStage::NotCounted) {
            ProxyAllocationOutcome::NotCounted
        } else if now_seconds >= vote_end_seconds {
            ProxyAllocationOutcome::Expired
        } else if self.refused_by_chain {
            ProxyAllocationOutcome::Refused
        } else if stages().any(|stage| stage == ProxyDelegationStage::Preparing) {
            ProxyAllocationOutcome::Preparing
        } else if stages().any(|stage| stage == ProxyDelegationStage::Submitting) {
            ProxyAllocationOutcome::Submitting
        } else {
            ProxyAllocationOutcome::HandingOff
        }
    }
}

/// One round's allocation with everything its views read, from one snapshot.
struct RoundDelegations {
    allocation: CommittedAllocation,
    batches: BTreeMap<u32, ProxyBatchStatus>,
    /// Every landed DC, by `(bundle_index, dc_slot)`.
    landed: BTreeMap<(u32, u8), LandedDcShares>,
    /// Every bundle's registered weight, delegated or not.
    registered_ballots: u64,
}

impl RoundDelegations {
    /// Reads everything in one read transaction. `None` without an
    /// allocation.
    fn load(db: &VotingDb, round_id: &str) -> Result<Option<Self>, ProxyDelegationError> {
        let wallet_id = db.wallet_id();
        db.read_transaction("load proxy delegation status", |tx| {
            let Some(allocation) = load_allocation_on(tx, round_id, &wallet_id)? else {
                return Ok(None);
            };
            let batches = proxy_batch_statuses_on(tx, &wallet_id, round_id)?;
            let landed = landed_dc_shares_on(tx, &wallet_id, round_id)?;
            let registered_ballots = queries::load_van_states(tx, round_id, &wallet_id)?
                .iter()
                .try_fold(0u64, |total, van| {
                    let ballots = van.registered_ballots()?;
                    total
                        .checked_add(ballots)
                        .ok_or_else(|| VotingError::Internal {
                            message: "the round's bundles hold more than u64 ballots".to_owned(),
                        })
                })?;
            Ok(Some(Self {
                allocation,
                batches,
                landed,
                registered_ballots,
            }))
        })
    }

    /// One view per chosen delegate, in request order, each with its ballot
    /// from `ballots` when given.
    fn views(
        &self,
        ballots: Option<&DelegateBallotList>,
        phase: ProxyRoundPhase,
    ) -> Vec<ProxyDelegationView> {
        self.allocation
            .choices()
            .iter()
            .map(|choice| {
                let slots: Vec<&ProxySlot> = self
                    .allocation
                    .slots()
                    .iter()
                    .filter(|slot| slot.delegate_index == choice.delegate_index)
                    .collect();
                ProxyDelegationView {
                    delegate_index: choice.delegate_index,
                    handle: choice.handle.clone(),
                    ballots: slots.iter().map(|slot| slot.weight_ballots).sum(),
                    stage: delegation_stage(slots.iter().map(|slot| {
                        let batch = self
                            .batches
                            .get(&slot.bundle_index)
                            .map_or(ProxyBatchStage::Planned, |status| status.progress);
                        let delivery = self
                            .landed
                            .get(&(slot.bundle_index, slot.dc_slot))
                            .map(LandedDcShares::progress);
                        dc_stage(batch, delivery, phase)
                    })),
                    ballot: ballots
                        .map(|ballots| ballot_view(ballots.options(choice.delegate_index), phase)),
                }
            })
            .collect()
    }

    /// The ballots the wallet votes itself: total weight less every slot's.
    fn kept_ballots(&self) -> Result<u64, ProxyDelegationError> {
        let delegated: u64 = self
            .allocation
            .slots()
            .iter()
            .map(|slot| slot.weight_ballots)
            .sum();
        self.registered_ballots
            .checked_sub(delegated)
            .ok_or_else(|| {
                ProxyDelegationError::other(format!(
                    "the allocation delegates {delegated} ballots, more than the {} its \
                     bundles hold",
                    self.registered_ballots
                ))
            })
    }
}

/// One DC's stage (see the module docs).
pub(crate) fn dc_stage(
    batch: ProxyBatchStage,
    delivery: Option<DcDeliveryProgress>,
    phase: ProxyRoundPhase,
) -> ProxyDelegationStage {
    use ProxyDelegationStage as Stage;
    let active = phase == ProxyRoundPhase::Active;
    match batch {
        ProxyBatchStage::Planned | ProxyBatchStage::Proved if active => Stage::Preparing,
        ProxyBatchStage::Dispatched | ProxyBatchStage::Refused if active => Stage::Submitting,
        ProxyBatchStage::Landed => match delivery {
            Some(DcDeliveryProgress::Complete) => Stage::HandedOff,
            _ if active => Stage::Included,
            _ => Stage::NotCounted,
        },
        _ => Stage::NotCounted,
    }
}

/// A delegation's stage from its DCs' (see the module docs).
pub(crate) fn delegation_stage(
    stages: impl IntoIterator<Item = ProxyDelegationStage>,
) -> ProxyDelegationStage {
    use ProxyDelegationStage as Stage;
    let rank = |stage: &Stage| match stage {
        Stage::NotCounted => 0,
        Stage::Preparing => 1,
        Stage::Submitting => 2,
        Stage::Included => 3,
        Stage::HandedOff => 4,
    };
    // A loaded allocation gives every choice at least one slot.
    stages
        .into_iter()
        .min_by_key(rank)
        .unwrap_or(Stage::Preparing)
}

/// A delegate's ballot view from its options in the round's list.
fn ballot_view(options: Option<&[u32]>, phase: ProxyRoundPhase) -> DelegateBallotView {
    let kind = match (phase, options) {
        (ProxyRoundPhase::Active, Some(_)) => DelegateBallotKind::Submitted,
        (ProxyRoundPhase::Active, None) => DelegateBallotKind::NoBallotYet,
        (ProxyRoundPhase::Closed, Some(_)) => DelegateBallotKind::Counted,
        (ProxyRoundPhase::Closed, None) => DelegateBallotKind::NotCounted,
    };
    DelegateBallotView {
        kind,
        options: options.unwrap_or_default().to_vec(),
    }
}
