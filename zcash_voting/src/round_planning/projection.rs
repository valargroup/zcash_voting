//! From obligations to the host-facing [`RoundPlan`]: the ordered step list,
//! the grouped recovery work, and every derived flag. Nothing here decides
//! what work exists; it only presents what the classifier found.

use std::collections::{BTreeMap, BTreeSet};

use crate::phases::{DelegationPhase, VotePhase};
use crate::proxy::shares::DcDeliveryProgress;
use crate::session::{
    CompletedVoteChoice, CompletedVoteDisplay, Decision, DelegationRecoveryWork,
    DelegationRecoveryWorkKind, DelegationStatus, NextStep, ProxyBatchPlanStatus, RoundPlan,
    RoundPlanAction, VoteRecoveryWork, VoteRecoveryWorkKind,
};
use crate::share_policy::{
    immediate_share_bundle, round_immediate_share_key, ImmediateShareKey,
    VOTE_COMMITMENT_SHARE_COUNT,
};
use crate::share_tracking::{CommitmentRef, ShareKey};
use crate::types::VotingError;

use super::classify::{Obligation, RoundObligations};
use super::lifecycle::is_terminal_delegation_phase;
use super::snapshot::RoundSnapshot;
use super::vote_units::VoteUnitId;

/// Projects `obligations` over `snapshot` into the plan a host consumes.
pub(crate) fn project(
    snapshot: &RoundSnapshot,
    proposal_ids: &[u32],
    obligations: &RoundObligations,
) -> Result<RoundPlan, VotingError> {
    let round_id = snapshot.round_id.as_str();
    let intents = &snapshot.intents;
    let delegation: BTreeMap<u32, DelegationPhase> = snapshot
        .delegations
        .iter()
        .map(|status| (status.bundle_index, status.phase))
        .collect();
    let bundles: Vec<u32> = delegation.keys().copied().collect();
    let votes: BTreeMap<(u32, u32), VotePhase> = snapshot
        .votes
        .iter()
        .map(|(&key, vote)| (key, vote.phase))
        .collect();
    let vote_choices: BTreeMap<(u32, u32), u32> = snapshot
        .votes
        .iter()
        .map(|(&key, vote)| (key, vote.choice))
        .collect();
    let stale_vote_keys = &obligations.stale_vote_keys;

    let mut steps = steps_from_obligations(&obligations.obligations);
    steps.sort_by_key(step_rank);

    let blocking_confirm_share_keys: BTreeSet<ShareKey> = obligations
        .obligations
        .iter()
        .filter_map(|obligation| match obligation {
            Obligation::Confirm {
                bundle_index,
                commitment,
                share_index,
                accepted: false,
                outcome_unknown: false,
                ..
            } => Some(ShareKey {
                bundle_index: *bundle_index,
                commitment: *commitment,
                share_index: *share_index,
            }),
            _ => None,
        })
        .collect();
    let blocking_share_work = !blocking_confirm_share_keys.is_empty();
    let submission_managed = delegation
        .values()
        .any(|phase| *phase == DelegationPhase::SubmissionManaged)
        || votes
            .values()
            .any(|phase| *phase == VotePhase::SubmissionManaged);
    // Terminal hashless dispatch keeps the foreground closed but schedules
    // no recovery step, so it contributes to `blocking_recovery` only.
    let submitted_without_hash = delegation
        .values()
        .any(|phase| *phase == DelegationPhase::SubmittedWithoutHash)
        || votes
            .values()
            .any(|phase| *phase == VotePhase::SubmittedWithoutHash);
    let submission_rejected = delegation
        .values()
        .any(|phase| *phase == DelegationPhase::SubmissionRejected)
        || votes
            .values()
            .any(|phase| *phase == VotePhase::SubmissionRejected);
    let blocking_recovery = submission_managed
        || submitted_without_hash
        || submission_rejected
        // The bundle plans nothing, but the round is not finished: a person
        // must decide whether the delegation is worth another attempt.
        || !snapshot.rejection_blocked_bundles.is_empty()
        || steps.iter().any(|step| match step {
            NextStep::ConfirmShare {
                bundle_index,
                commitment,
                share_index,
            } => blocking_confirm_share_keys.contains(&ShareKey {
                bundle_index: *bundle_index,
                commitment: *commitment,
                share_index: *share_index,
            }),
            _ => true,
        });

    let delegation_statuses = snapshot
        .delegations
        .iter()
        .map(|status| DelegationStatus {
            bundle_index: status.bundle_index,
            phase: status.phase,
            tx_hash: snapshot.delegation_tx_hash(status.bundle_index),
            // Retirement deleted the lifecycle row that would carry this, so
            // for a blocked bundle the ledger is the only place the chain's
            // own words survive.
            submission_diagnostic: status.diagnostic.clone().or_else(|| {
                snapshot
                    .rejection_blocked_bundles
                    .get(&status.bundle_index)
                    .cloned()
            }),
            terminal: is_terminal_delegation_phase(status.phase),
        })
        .collect();
    let hotkey_bound = delegation
        .values()
        .any(|phase| *phase != DelegationPhase::Prepared)
        || !votes.is_empty()
        || !snapshot.share_phases.is_empty();
    // A fully delegated bundle casts nothing, so a choice is decided once
    // every bundle with weight left confirmed it.
    let voting_bundles: Vec<u32> = bundles
        .iter()
        .copied()
        .filter(|bundle_index| !obligations.fully_delegated_bundles.contains(bundle_index))
        .collect();
    let all_decided = proposal_ids.iter().all(|&pid| match intents.get(&pid) {
        Some(Decision::Skipped) => true,
        Some(Decision::Choice(choice)) => {
            !voting_bundles.is_empty()
                && voting_bundles.iter().all(|&b| {
                    let vote_key = (b, pid);
                    vote_choices.get(&vote_key) == Some(choice)
                        && matches!(votes.get(&vote_key), Some(VotePhase::Confirmed))
                })
        }
        None => false,
    });
    let completed_vote_artifact =
        vote_choices
            .iter()
            .any(|(&(bundle_index, proposal_id), &stored_choice)| {
                !stale_vote_keys.contains(&(bundle_index, proposal_id))
                    && matches!(
                        intents.get(&proposal_id),
                        Some(Decision::Choice(intent_choice)) if *intent_choice == stored_choice
                    )
            })
            || snapshot
                .share_phases
                .iter()
                .any(|(bundle_index, proposal_id, _, _)| {
                    !stale_vote_keys.contains(&(*bundle_index, *proposal_id))
                        && matches!(intents.get(proposal_id), Some(Decision::Choice(_)))
                });
    let completed_for_display = completed_vote_artifact && !blocking_recovery;
    let voted_at = snapshot
        .shares
        .iter()
        .map(|share| share.created_at)
        .filter(|created_at| *created_at > 0)
        .max();
    let completed_vote_display = completed_for_display.then(|| {
        completed_vote_display(
            proposal_ids,
            intents,
            &vote_choices,
            stale_vote_keys,
            voted_at,
        )
    });
    // `SubmittedWithoutHash` and `SubmissionRejected` are terminal: they block
    // the foreground above but are not pending recovery work. A DC share's
    // reveal is background tracking's alone, so a delegated round whose own
    // ballot is done is not left in progress until delayed reveals confirm.
    let pending_recovery = submission_managed
        || steps.iter().any(|step| {
            !matches!(
                step,
                NextStep::ConfirmShare {
                    commitment: CommitmentRef::Proxy { .. },
                    ..
                }
            )
        });
    let needs_draft_setup =
        !blocking_recovery && !all_decided && !obligations.open_proposals.is_empty();
    // Bundle setup is the only thing that can unblock the round, and it is
    // delegation preparation, so point the host at the delegation area
    // rather than reporting Idle for a round that plainly owes work.
    let primary_action = if obligations.needs_bundle_setup {
        RoundPlanAction::Delegate
    } else {
        select_primary_action(
            &steps,
            blocking_recovery,
            blocking_share_work,
            completed_for_display,
        )
    };
    let recovered_delegation_work = recovered_delegation_work_from_steps(
        snapshot,
        &delegation,
        &obligations.obligations,
        &steps,
    )?;
    let recovered_vote_work = recovered_vote_work_from_steps(
        snapshot,
        &blocking_confirm_share_keys,
        &obligations.obligations,
        &steps,
    )?;

    let mut work_summary = summarize_plan_work(&steps, blocking_share_work);
    // A cast that signs its own delegation owes the voter's key. Classification
    // made that call; reading it here keeps the plan's summary and the driver's
    // signing preflight answering from the same decision.
    let signing_casts: BTreeSet<u32> = obligations
        .obligations
        .iter()
        .filter_map(|obligation| match obligation {
            Obligation::Cast {
                bundle_index,
                signs_delegation: true,
                ..
            } => Some(*bundle_index),
            _ => None,
        })
        .collect();
    for step in &steps {
        if let NextStep::CastVote { bundle_index, .. } = step {
            if signing_casts.contains(bundle_index) {
                work_summary
                    .delegation_bundles_needing_signing
                    .push(*bundle_index);
                work_summary
                    .delegation_bundles_needing_work
                    .push(*bundle_index);
            }
        }
    }
    // Only a round with proxy batches owes proxy work, so a direct vote's
    // plan signs in main's order and walks its obligations for none of the
    // proxy flags.
    let has_proxy_batches = !snapshot.proxy_batches.is_empty();
    // Likewise a proxy batch that carries its bundle's registration, from
    // the `ProxyDelegate` that proves it until its first attempt is signed,
    // so the voter signs every bundle before any proving.
    if has_proxy_batches {
        for obligation in &obligations.obligations {
            let registering = match obligation {
                Obligation::ProxyDelegate { bundle_index } => matches!(
                    delegation.get(bundle_index),
                    Some(
                        DelegationPhase::Prepared
                            | DelegationPhase::PcztBuilt
                            | DelegationPhase::Proved
                    )
                )
                .then_some(*bundle_index),
                Obligation::AdvanceProxyBatch {
                    bundle_index,
                    signs_registration: true,
                } => Some(*bundle_index),
                _ => None,
            };
            if let Some(bundle_index) = registering {
                work_summary
                    .delegation_bundles_needing_signing
                    .push(bundle_index);
                work_summary
                    .delegation_bundles_needing_work
                    .push(bundle_index);
            }
        }
    }
    work_summary
        .delegation_bundles_needing_signing
        .sort_unstable();
    work_summary.delegation_bundles_needing_signing.dedup();
    work_summary.delegation_bundles_needing_work.sort_unstable();
    work_summary.delegation_bundles_needing_work.dedup();
    work_summary.needs_delegation_signing =
        !work_summary.delegation_bundles_needing_signing.is_empty();

    let has_unlanded_proxy_batch = has_proxy_batches
        && obligations.obligations.iter().any(|obligation| {
            matches!(
                obligation,
                Obligation::ProxyDelegate { .. } | Obligation::AdvanceProxyBatch { .. }
            )
        });
    // A `Proved` registration's saved proof is reused, so only these prove.
    let proxy_needs_registration_proof = has_proxy_batches
        && obligations.obligations.iter().any(|obligation| {
            matches!(obligation, Obligation::ProxyDelegate { bundle_index }
            if matches!(
                delegation.get(bundle_index),
                Some(DelegationPhase::Prepared | DelegationPhase::PcztBuilt)
            ))
        });

    // A landed DC without a plan counts too: a tracking pass holding the
    // hotkey plans it, so the host must start one.
    let has_unconfirmed_shares = snapshot.shares.iter().any(|share| !share.confirmed)
        || snapshot
            .proxy_dc_shares
            .values()
            .any(|dc| dc.shares.is_none() || dc.tracked_shares().next().is_some());

    // Once a persisted plan carries the designation it is what will be
    // executed, whatever the current roster derives; report that marker, and
    // derive from the current choices only while no plan exists.
    let mut immediate_share_key = snapshot.persisted_immediate_share.or_else(|| {
        let bundle_index = immediate_share_bundle(bundles.iter().map(|&bundle_index| {
            (
                bundle_index,
                obligations.fully_delegated_bundles.contains(&bundle_index),
            )
        }));
        round_immediate_share_key(bundle_index, &obligations.choice_proposals)
    });
    let mut immediate_share_confirmed = immediate_share_key.as_ref().is_some_and(|key| {
        snapshot.shares.iter().any(|share| {
            share.bundle_index == key.bundle_index
                && share.proposal_id == key.proposal_id
                && share.share_index == key.share_index
                && share.confirmed
        })
    });
    // The DC shares sent at once still awaiting their reveals. A round the
    // delegates took whole has no vote share, so its completion waits on
    // them instead: the plan names the pool of the first one as the round's
    // immediate share.
    let at_once_dc_shares: Vec<(ShareKey, bool)> = snapshot
        .proxy_dc_shares
        .values()
        .filter_map(|dc| {
            let share = dc.immediate_share()?;
            Some((
                ShareKey::proxy(dc.bundle_index, dc.dc_slot, share.share_index),
                share.confirmed,
            ))
        })
        .collect();
    let immediate_dc_shares: Vec<ShareKey> = at_once_dc_shares
        .iter()
        .filter(|(_, confirmed)| !confirmed)
        .map(|(key, _)| *key)
        .collect();
    let first_at_once = immediate_dc_shares
        .first()
        .or(at_once_dc_shares.first().map(|(key, _)| key));
    if let (None, true, Some(first)) = (
        immediate_share_key,
        obligations.nothing_left_to_vote,
        first_at_once,
    ) {
        immediate_share_key = Some(ImmediateShareKey {
            bundle_index: first.bundle_index,
            proposal_id: crate::proxy::POOL_PROPOSAL_ID,
            share_index: first.share_index,
        });
        immediate_share_confirmed = immediate_dc_shares.is_empty();
    }

    Ok(RoundPlan {
        round_id: round_id.to_string(),
        pending_recovery,
        next_steps: steps,
        open_proposals: obligations.open_proposals.clone(),
        unrostered_intents: obligations.unrostered_intents.clone(),
        immediate_share_key,
        immediate_share_confirmed,
        immediate_dc_shares,
        all_decided,
        delegation_statuses,
        blocking_recovery,
        blocking_share_work,
        has_unconfirmed_shares,
        hotkey_bound,
        completed_vote_artifact,
        completed_for_display,
        completed_vote_display,
        needs_draft_setup,
        needs_bundle_setup: obligations.needs_bundle_setup,
        primary_action,
        needs_delegation_signing: work_summary.needs_delegation_signing,
        has_in_flight_delegation: work_summary.has_in_flight_delegation,
        delegation_bundles_needing_work: work_summary.delegation_bundles_needing_work,
        delegation_bundles_needing_signing: work_summary.delegation_bundles_needing_signing,
        needs_vote_polling: work_summary.needs_vote_polling,
        has_remaining_vote_or_share_work: work_summary.has_remaining_vote_or_share_work,
        has_recoverable_vote_or_share_work: work_summary.has_recoverable_vote_or_share_work,
        recovered_delegation_work,
        recovered_vote_work,
        proxy_batches: snapshot
            .proxy_batches
            .iter()
            .map(|(&bundle_index, status)| ProxyBatchPlanStatus {
                bundle_index,
                stage: status.progress,
            })
            .collect(),
        fully_delegated_bundles: obligations
            .fully_delegated_bundles
            .iter()
            .copied()
            .collect(),
        nothing_left_to_vote: obligations.nothing_left_to_vote,
        // A DC counts until it is handed off, whichever of its delivery
        // step and background tracking places it, so a host never completes
        // a round whose delegated weight no helper holds. Reveals don't
        // hold it.
        has_proxy_work: has_unlanded_proxy_batch
            || snapshot
                .proxy_dc_shares
                .values()
                .any(|dc| dc.progress() != DcDeliveryProgress::Complete),
        has_unlanded_proxy_batch,
        proxy_needs_registration_proof,
    })
}

/// One `NextStep` per executable obligation. Retired and blocked work is
/// reported through the plan's flags, not as steps.
fn steps_from_obligations(obligations: &[Obligation]) -> Vec<NextStep> {
    let mut steps = Vec::new();
    for obligation in obligations {
        match obligation {
            Obligation::Delegate { bundle_index } => steps.push(NextStep::Delegate {
                bundle_index: *bundle_index,
            }),
            Obligation::AdvanceDelegation {
                bundle_index,
                imported: true,
                ..
            } => steps.push(NextStep::AdvanceImportedDelegation {
                bundle_index: *bundle_index,
            }),
            Obligation::AdvanceDelegation {
                bundle_index,
                imported: false,
                ..
            } => steps.push(NextStep::AdvanceDelegation {
                bundle_index: *bundle_index,
            }),
            Obligation::ProxyDelegate { bundle_index } => steps.push(NextStep::ProxyDelegate {
                bundle_index: *bundle_index,
            }),
            Obligation::AdvanceProxyBatch { bundle_index, .. } => {
                steps.push(NextStep::AdvanceProxyBatch {
                    bundle_index: *bundle_index,
                })
            }
            Obligation::Cast {
                bundle_index,
                drafts,
                ..
            } => steps.extend(drafts.iter().map(|draft| NextStep::CastVote {
                bundle_index: *bundle_index,
                proposal_id: draft.proposal_id,
                choice: draft.choice,
            })),
            Obligation::ReconcileChain {
                unit,
                bundle_index,
                ordered_proposal_ids,
                ..
            } => steps.push(match unit {
                VoteUnitId::Singleton { proposal_id, .. } => NextStep::AdvanceVote {
                    bundle_index: *bundle_index,
                    proposal_id: *proposal_id,
                },
                VoteUnitId::Batch { .. } => NextStep::AdvanceVoteBatch {
                    bundle_index: *bundle_index,
                    proposal_id: ordered_proposal_ids[0],
                },
            }),
            Obligation::Deliver {
                bundle_index,
                commitment,
                share_indexes,
                ..
            } => steps.extend(
                share_indexes
                    .iter()
                    .map(|share_index| NextStep::SubmitShares {
                        bundle_index: *bundle_index,
                        commitment: *commitment,
                        share_index: *share_index,
                    }),
            ),
            Obligation::Confirm {
                bundle_index,
                commitment,
                share_index,
                ..
            } => steps.push(NextStep::ConfirmShare {
                bundle_index: *bundle_index,
                commitment: *commitment,
                share_index: *share_index,
            }),
            Obligation::Retire { .. } | Obligation::Blocked { .. } => {}
        }
    }
    steps
}

/// The obligation a host-selected `step` executes, in the plan `obligations`
/// were classified for; `None` when the plan no longer lists that work.
pub(crate) fn resolve_step<'a>(
    obligations: &'a [Obligation],
    step: &NextStep,
) -> Option<&'a Obligation> {
    obligations
        .iter()
        .find(|obligation| match (obligation, step) {
            (Obligation::Delegate { bundle_index }, NextStep::Delegate { bundle_index: b })
            | (
                Obligation::ProxyDelegate { bundle_index },
                NextStep::ProxyDelegate { bundle_index: b },
            )
            | (
                Obligation::AdvanceProxyBatch { bundle_index, .. },
                NextStep::AdvanceProxyBatch { bundle_index: b },
            ) => bundle_index == b,
            (
                Obligation::AdvanceDelegation {
                    bundle_index,
                    imported: false,
                    ..
                },
                NextStep::AdvanceDelegation { bundle_index: b },
            )
            | (
                Obligation::AdvanceDelegation {
                    bundle_index,
                    imported: true,
                    ..
                },
                NextStep::AdvanceImportedDelegation { bundle_index: b },
            ) => bundle_index == b,
            (
                Obligation::Cast {
                    bundle_index,
                    drafts,
                    ..
                },
                NextStep::CastVote {
                    bundle_index: b,
                    proposal_id,
                    choice,
                },
            ) => {
                bundle_index == b
                    && drafts
                        .iter()
                        .any(|draft| draft.proposal_id == *proposal_id && draft.choice == *choice)
            }
            (
                Obligation::ReconcileChain {
                    unit: VoteUnitId::Singleton { .. },
                    bundle_index,
                    ordered_proposal_ids,
                    ..
                },
                NextStep::AdvanceVote {
                    bundle_index: b,
                    proposal_id,
                },
            )
            | (
                Obligation::ReconcileChain {
                    unit: VoteUnitId::Batch { .. },
                    bundle_index,
                    ordered_proposal_ids,
                    ..
                },
                NextStep::AdvanceVoteBatch {
                    bundle_index: b,
                    proposal_id,
                },
            ) => bundle_index == b && ordered_proposal_ids[0] == *proposal_id,
            (
                Obligation::Deliver {
                    bundle_index,
                    commitment,
                    share_indexes,
                    ..
                },
                NextStep::SubmitShares {
                    bundle_index: b,
                    commitment: c,
                    share_index,
                },
            ) => bundle_index == b && commitment == c && share_indexes.contains(share_index),
            (
                Obligation::Confirm {
                    bundle_index,
                    commitment,
                    share_index,
                    ..
                },
                NextStep::ConfirmShare {
                    bundle_index: b,
                    commitment: c,
                    share_index: s,
                },
            ) => bundle_index == b && commitment == c && share_index == s,
            _ => false,
        })
}

pub(crate) fn step_rank(step: &NextStep) -> (u32, u32, u32, u32) {
    // Delegation is a prerequisite for fresh vote work, so keep it before
    // vote/share recovery. Vote work is proposal-primary so an interrupted
    // question finishes across all bundles before later questions resume.
    match step {
        NextStep::Delegate { bundle_index }
        | NextStep::ProxyDelegate { bundle_index }
        | NextStep::AdvanceProxyBatch { bundle_index } => (0, 0, *bundle_index, 0),
        NextStep::AdvanceDelegation { bundle_index }
        | NextStep::AdvanceImportedDelegation { bundle_index } => (0, 0, *bundle_index, 0),
        NextStep::CastVote {
            bundle_index,
            proposal_id,
            choice: _,
        } => (1, *proposal_id, *bundle_index, 0),
        NextStep::AdvanceVote {
            bundle_index,
            proposal_id,
        }
        | NextStep::AdvanceVoteBatch {
            bundle_index,
            proposal_id,
        } => (1, *proposal_id, *bundle_index, 0),
        NextStep::SubmitShares {
            bundle_index,
            commitment,
            share_index,
        } => share_rank(1, *bundle_index, *commitment, *share_index),
        NextStep::ConfirmShare {
            bundle_index,
            commitment,
            share_index,
        } => share_rank(2, *bundle_index, *commitment, *share_index),
    }
}

/// The rank of a share step in `tier`. A vote's shares rank with their
/// proposal, and a DC's shares rank ahead of every proposal's, by slot.
fn share_rank(
    tier: u32,
    bundle_index: u32,
    commitment: CommitmentRef,
    share_index: u32,
) -> (u32, u32, u32, u32) {
    match commitment {
        CommitmentRef::Vote { proposal_id } => (tier, proposal_id, bundle_index, share_index),
        CommitmentRef::Proxy { dc_slot } => (
            tier,
            0,
            bundle_index,
            u32::from(dc_slot) * VOTE_COMMITMENT_SHARE_COUNT as u32 + share_index,
        ),
    }
}

/// The earlier step in `steps` that must clear before `step` can run.
///
/// Rank ordering is proposal-primary and says nothing about per-bundle
/// dependencies, so this is the check a host or executor needs before
/// running a step out of order: a bundle's outstanding delegation step
/// blocks that bundle's vote and share steps. Delegation steps have no
/// prerequisite, and steps on other bundles are independent.
pub(crate) fn blocking_prerequisite<'a>(
    steps: &'a [NextStep],
    step: &NextStep,
) -> Option<&'a NextStep> {
    let dependent_bundle = match step {
        NextStep::Delegate { .. }
        | NextStep::AdvanceDelegation { .. }
        | NextStep::AdvanceImportedDelegation { .. }
        | NextStep::ProxyDelegate { .. }
        | NextStep::AdvanceProxyBatch { .. } => return None,
        NextStep::CastVote { bundle_index, .. }
        | NextStep::AdvanceVote { bundle_index, .. }
        | NextStep::AdvanceVoteBatch { bundle_index, .. }
        | NextStep::SubmitShares { bundle_index, .. }
        | NextStep::ConfirmShare { bundle_index, .. } => *bundle_index,
    };
    steps.iter().find(|candidate| {
        matches!(
            candidate,
            NextStep::Delegate { bundle_index }
                | NextStep::AdvanceDelegation { bundle_index }
                | NextStep::AdvanceImportedDelegation { bundle_index }
                | NextStep::ProxyDelegate { bundle_index }
                | NextStep::AdvanceProxyBatch { bundle_index }
                if *bundle_index == dependent_bundle
        )
    })
}

fn select_primary_action(
    steps: &[NextStep],
    blocking_recovery: bool,
    blocking_share_work: bool,
    completed_for_display: bool,
) -> RoundPlanAction {
    if completed_for_display {
        return RoundPlanAction::Done;
    }
    if !blocking_recovery {
        return RoundPlanAction::Idle;
    }
    if steps.iter().any(|step| {
        matches!(
            step,
            NextStep::Delegate { .. }
                | NextStep::AdvanceDelegation { .. }
                | NextStep::AdvanceImportedDelegation { .. }
                | NextStep::ProxyDelegate { .. }
                | NextStep::AdvanceProxyBatch { .. }
                | NextStep::SubmitShares {
                    commitment: CommitmentRef::Proxy { .. },
                    ..
                }
        )
    }) {
        return RoundPlanAction::Delegate;
    }
    if steps.iter().any(|step| {
        matches!(
            step,
            NextStep::CastVote { .. }
                | NextStep::AdvanceVote { .. }
                | NextStep::AdvanceVoteBatch { .. }
                | NextStep::SubmitShares { .. }
        )
    }) {
        return RoundPlanAction::Vote;
    }
    if blocking_share_work {
        RoundPlanAction::SubmitShares
    } else {
        RoundPlanAction::Idle
    }
}

fn completed_vote_display(
    proposal_ids: &[u32],
    intents: &BTreeMap<u32, Decision>,
    vote_choices: &BTreeMap<(u32, u32), u32>,
    stale_vote_keys: &BTreeSet<(u32, u32)>,
    voted_at: Option<u64>,
) -> CompletedVoteDisplay {
    let choices = proposal_ids
        .iter()
        .map(|&proposal_id| {
            let proposal_choices = vote_choices
                .iter()
                .filter_map(|(&(bundle_index, vote_proposal_id), &choice)| {
                    (vote_proposal_id == proposal_id
                        && !stale_vote_keys.contains(&(bundle_index, vote_proposal_id)))
                    .then_some(choice)
                })
                .collect::<BTreeSet<_>>();
            let choice = match intents.get(&proposal_id) {
                Some(Decision::Skipped) => None,
                Some(Decision::Choice(_)) if proposal_choices.len() == 1 => {
                    proposal_choices.first().copied()
                }
                _ => None,
            };
            CompletedVoteChoice {
                proposal_id,
                choice,
            }
        })
        .collect();

    CompletedVoteDisplay { choices, voted_at }
}

fn missing_recovery_field(message: String) -> VotingError {
    VotingError::Internal { message }
}

fn recovered_delegation_work_from_steps(
    snapshot: &RoundSnapshot,
    delegation: &BTreeMap<u32, DelegationPhase>,
    obligations: &[Obligation],
    steps: &[NextStep],
) -> Result<Vec<DelegationRecoveryWork>, VotingError> {
    let round_id = snapshot.round_id.as_str();
    // The phase and hash an advance obligation carries; a step the classifier
    // did not emit has none.
    let advance = |step: &NextStep| -> Option<(DelegationPhase, Option<String>)> {
        match resolve_step(obligations, step)? {
            Obligation::AdvanceDelegation { phase, tx_hash, .. } => Some((*phase, tx_hash.clone())),
            _ => None,
        }
    };
    let mut work = Vec::<DelegationRecoveryWork>::new();
    for step in steps {
        match *step {
            NextStep::Delegate { bundle_index } => {
                let phase = delegation.get(&bundle_index).copied().ok_or_else(|| {
                    missing_recovery_field(format!(
                        "delegate step missing phase for round={round_id}, bundle={bundle_index}"
                    ))
                })?;
                work.push(DelegationRecoveryWork {
                    kind: DelegationRecoveryWorkKind::Delegate,
                    bundle_index,
                    phase,
                    tx_hash: None,
                });
            }
            NextStep::AdvanceDelegation { bundle_index } => {
                let (phase, tx_hash) = advance(step).ok_or_else(|| {
                    missing_recovery_field(format!(
                        "poll delegation step missing phase for round={round_id}, bundle={bundle_index}"
                    ))
                })?;
                // A reserved-but-undispatched generation has no hash yet, so
                // the hash is reported when known rather than required.
                work.push(DelegationRecoveryWork {
                    kind: DelegationRecoveryWorkKind::AdvanceDelegation,
                    bundle_index,
                    phase,
                    tx_hash,
                });
            }
            NextStep::AdvanceImportedDelegation { bundle_index } => {
                let (phase, tx_hash) = advance(step).ok_or_else(|| {
                    missing_recovery_field(format!(
                        "imported delegation step missing phase for round={round_id}, bundle={bundle_index}"
                    ))
                })?;
                work.push(DelegationRecoveryWork {
                    kind: DelegationRecoveryWorkKind::AdvanceImportedDelegation,
                    bundle_index,
                    phase,
                    tx_hash,
                });
            }
            // Listed exhaustively on purpose: a new step must be classified
            // here rather than silently dropped. A proxy batch is fresh work,
            // not a delegation to recover.
            NextStep::CastVote { .. }
            | NextStep::AdvanceVote { .. }
            | NextStep::AdvanceVoteBatch { .. }
            | NextStep::SubmitShares { .. }
            | NextStep::ConfirmShare { .. }
            | NextStep::ProxyDelegate { .. }
            | NextStep::AdvanceProxyBatch { .. } => {}
        }
    }
    Ok(work)
}

fn recovered_vote_work_from_steps(
    snapshot: &RoundSnapshot,
    blocking_confirm_share_keys: &BTreeSet<ShareKey>,
    obligations: &[Obligation],
    steps: &[NextStep],
) -> Result<Vec<VoteRecoveryWork>, VotingError> {
    let round_id = snapshot.round_id.as_str();
    let mut work = Vec::<VoteRecoveryWork>::new();
    // Every member of a unit whose chain work is still pending, so a share
    // retry on such a vote waits for confirmation instead of being grouped
    // as delivery work.
    let pending_vote_confirmation_keys: BTreeSet<(u32, u32)> = obligations
        .iter()
        .filter_map(|obligation| match obligation {
            Obligation::ReconcileChain {
                bundle_index,
                ordered_proposal_ids,
                ..
            } => Some(
                ordered_proposal_ids
                    .iter()
                    .map(move |proposal_id| (*bundle_index, *proposal_id)),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    for step in steps {
        match *step {
            // A reserved-but-undispatched generation has no hash yet, so the
            // hash is reported when known rather than required.
            NextStep::AdvanceVote {
                bundle_index,
                proposal_id,
            }
            | NextStep::AdvanceVoteBatch {
                bundle_index,
                proposal_id,
            } => {
                let reconcile = resolve_step(obligations, step).ok_or_else(|| {
                    missing_recovery_field(format!(
                        "advance vote batch step missing active batch for round={round_id}, bundle={bundle_index}, proposal={proposal_id}"
                    ))
                })?;
                let Obligation::ReconcileChain { unit, tx_hash, .. } = reconcile else {
                    unreachable!(
                        "resolve_step pairs an advance step with its reconcile obligation"
                    );
                };
                work.push(VoteRecoveryWork {
                    kind: match unit {
                        VoteUnitId::Singleton { .. } => VoteRecoveryWorkKind::AdvanceVote,
                        VoteUnitId::Batch { .. } => VoteRecoveryWorkKind::AdvanceVoteBatch,
                    },
                    bundle_index,
                    proposal_id,
                    tx_hash: tx_hash.clone(),
                    vc_tree_position: None,
                    share_indexes: Vec::new(),
                });
            }
            NextStep::SubmitShares {
                bundle_index,
                commitment: CommitmentRef::Vote { proposal_id },
                share_index,
            } => {
                let Some(Obligation::Deliver {
                    vc_tree_position, ..
                }) = resolve_step(obligations, step)
                else {
                    unreachable!("a SubmitShares step is projected from a Deliver obligation");
                };
                push_submit_share_work(
                    &mut work,
                    bundle_index,
                    proposal_id,
                    share_index,
                    *vc_tree_position,
                );
            }
            NextStep::ConfirmShare {
                bundle_index,
                commitment: CommitmentRef::Vote { proposal_id },
                share_index,
            } if blocking_confirm_share_keys.contains(&ShareKey::vote(
                bundle_index,
                proposal_id,
                share_index,
            )) && !pending_vote_confirmation_keys.contains(&(bundle_index, proposal_id)) =>
            {
                let vc_tree_position = snapshot
                    .confirmed_tree_position(bundle_index, proposal_id)?
                    .ok_or_else(|| {
                        missing_recovery_field(format!(
                            "submit shares step missing vc_tree_position for round={round_id}, bundle={bundle_index}, proposal={proposal_id}"
                        ))
                    })?;
                push_submit_share_work(
                    &mut work,
                    bundle_index,
                    proposal_id,
                    share_index,
                    vc_tree_position,
                );
            }
            // Listed exhaustively on purpose: a new step must be classified
            // here rather than silently dropped. A DC's share work is proxy
            // delegation work, not a vote to recover.
            NextStep::Delegate { .. }
            | NextStep::AdvanceDelegation { .. }
            | NextStep::AdvanceImportedDelegation { .. }
            | NextStep::ProxyDelegate { .. }
            | NextStep::AdvanceProxyBatch { .. }
            | NextStep::CastVote { .. }
            | NextStep::SubmitShares {
                commitment: CommitmentRef::Proxy { .. },
                ..
            }
            | NextStep::ConfirmShare { .. } => {}
        }
    }
    Ok(work)
}

fn push_submit_share_work(
    work: &mut Vec<VoteRecoveryWork>,
    bundle_index: u32,
    proposal_id: u32,
    share_index: u32,
    vc_tree_position: u64,
) {
    if let Some(existing) = work.iter_mut().find(|item| {
        item.kind == VoteRecoveryWorkKind::SubmitShares
            && item.bundle_index == bundle_index
            && item.proposal_id == proposal_id
    }) {
        existing.share_indexes.push(share_index);
        existing.share_indexes.sort_unstable();
        existing.share_indexes.dedup();
        return;
    }
    work.push(VoteRecoveryWork {
        kind: VoteRecoveryWorkKind::SubmitShares,
        bundle_index,
        proposal_id,
        tx_hash: None,
        vc_tree_position: Some(vc_tree_position),
        share_indexes: vec![share_index],
    });
}

/// Derived predicates describing what kind of work a plan still contains.
///
/// Every arm is listed explicitly. Adding a [`NextStep`] variant must be a
/// compile error here: a host that scans step kinds through an allowlist reads
/// an unrecognised kind as "no work", which silently strands a round, so the
/// classification has to live in one place the compiler checks.
pub(crate) struct PlanWorkSummary {
    pub(crate) needs_delegation_signing: bool,
    pub(crate) has_in_flight_delegation: bool,
    pub(crate) delegation_bundles_needing_work: Vec<u32>,
    pub(crate) delegation_bundles_needing_signing: Vec<u32>,
    pub(crate) needs_vote_polling: bool,
    pub(crate) has_remaining_vote_or_share_work: bool,
    pub(crate) has_recoverable_vote_or_share_work: bool,
}

pub(crate) fn summarize_plan_work(
    steps: &[NextStep],
    blocking_share_work: bool,
) -> PlanWorkSummary {
    // Collected as sets so a bundle with several delegation steps is named
    // once, and reported ascending so a host can compare two plans directly.
    let mut needing_work = std::collections::BTreeSet::new();
    let mut needing_signing = std::collections::BTreeSet::new();
    let mut summary = PlanWorkSummary {
        needs_delegation_signing: false,
        has_in_flight_delegation: false,
        delegation_bundles_needing_work: Vec::new(),
        delegation_bundles_needing_signing: Vec::new(),
        needs_vote_polling: false,
        has_remaining_vote_or_share_work: false,
        has_recoverable_vote_or_share_work: false,
    };
    for step in steps {
        match step {
            NextStep::Delegate { bundle_index, .. } => {
                needing_work.insert(*bundle_index);
            }
            NextStep::ProxyDelegate { bundle_index }
            | NextStep::AdvanceProxyBatch { bundle_index } => {
                // `project` adds the bundle to the signing set while its
                // batch carries the registration.
                needing_work.insert(*bundle_index);
            }
            NextStep::AdvanceDelegation { bundle_index, .. } => {
                summary.needs_delegation_signing = true;
                summary.has_in_flight_delegation = true;
                needing_work.insert(*bundle_index);
                // In flight is not signed and done: advancing one re-signs the
                // locked generation, so the bundle still needs the voter's
                // signing material. Leaving it out here would disagree with
                // the flag set on the line above.
                needing_signing.insert(*bundle_index);
            }
            NextStep::AdvanceImportedDelegation { bundle_index, .. } => {
                summary.has_in_flight_delegation = true;
                needing_work.insert(*bundle_index);
                // The one delegation step that never asks the voter for a
                // signer: an imported capability is already broadcast, so this
                // adopts its package hash and polls.
            }
            NextStep::CastVote { .. }
            | NextStep::AdvanceVote { .. }
            | NextStep::AdvanceVoteBatch { .. }
            | NextStep::SubmitShares { .. } => {
                summary.needs_vote_polling = true;
                summary.has_remaining_vote_or_share_work = true;
                summary.has_recoverable_vote_or_share_work = true;
            }
            NextStep::ConfirmShare { .. } => {
                summary.has_recoverable_vote_or_share_work = true;
                if blocking_share_work {
                    summary.has_remaining_vote_or_share_work = true;
                }
            }
        }
    }
    summary.delegation_bundles_needing_work = needing_work.into_iter().collect();
    summary.delegation_bundles_needing_signing = needing_signing.into_iter().collect();
    summary
}
