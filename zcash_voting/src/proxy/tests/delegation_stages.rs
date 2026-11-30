//! A delegation's stage follows its batch, then its shares: `Preparing`,
//! `Submitting`, `Included` or `HandedOff`. Once the round closes anything
//! short of a hand-off is `NotCounted`, including a batch that never landed.
//! The job's outcome reads the stages and flags in a fixed order.

use crate::{
    proxy::{
        delegator::{dc_stage, delegation_stage},
        shares::DcDeliveryProgress,
    },
    session::ProxyBatchStage,
    wire::{
        ProxyAllocationOutcome, ProxyAllocationStatus, ProxyDelegationStage, ProxyDelegationView,
        ProxyRoundPhase,
    },
};

use ProxyDelegationStage::{HandedOff, Included, NotCounted, Preparing, Submitting};

/// Every batch progress, each with the delivery a DC of it can have.
fn every_dc() -> Vec<(ProxyBatchStage, Option<DcDeliveryProgress>)> {
    let mut dcs = vec![
        (ProxyBatchStage::Planned, None),
        (ProxyBatchStage::Proved, None),
        (ProxyBatchStage::Dispatched, None),
        (ProxyBatchStage::Refused, None),
        (ProxyBatchStage::Landed, None),
    ];
    dcs.extend(
        [
            DcDeliveryProgress::Unplanned,
            DcDeliveryProgress::Delivering,
            DcDeliveryProgress::Complete,
        ]
        .map(|delivery| (ProxyBatchStage::Landed, Some(delivery))),
    );
    dcs
}

#[test]
fn a_dc_s_stage_follows_its_batch_then_its_shares() {
    let active: Vec<_> = every_dc()
        .into_iter()
        .map(|(batch, delivery)| dc_stage(batch, delivery, ProxyRoundPhase::Active))
        .collect();
    assert_eq!(
        active,
        [Preparing, Preparing, Submitting, Submitting, Included, Included, Included, HandedOff,],
        "a DC is handed off once every share is, whatever its reveals"
    );
}

#[test]
fn once_the_round_closes_only_a_handed_off_dc_is_counted() {
    let closed: Vec<_> = every_dc()
        .into_iter()
        .map(|(batch, delivery)| dc_stage(batch, delivery, ProxyRoundPhase::Closed))
        .collect();
    assert_eq!(
        closed,
        [
            NotCounted, NotCounted, NotCounted, NotCounted, NotCounted, NotCounted, NotCounted,
            HandedOff,
        ],
        "a handed-off DC stays handed off, whatever its reveals"
    );
}

#[test]
fn a_delegation_is_as_far_as_its_least_advanced_dc() {
    for (stages, expected) in [
        (vec![HandedOff], HandedOff),
        (vec![HandedOff, Included], Included),
        (vec![Submitting, Preparing], Preparing),
        (vec![HandedOff, NotCounted], NotCounted),
    ] {
        assert_eq!(delegation_stage(stages.clone()), expected, "{stages:?}");
    }
}

/// The job's outcome is the first that applies: complete, not counted,
/// expired at the vote end, refused, then the least advanced step.
#[test]
fn the_job_outcome_takes_the_first_that_applies() {
    use ProxyAllocationOutcome as Outcome;
    let status =
        |stages: &[ProxyDelegationStage], refused: bool, revealed: bool| ProxyAllocationStatus {
            delegations: stages
                .iter()
                .map(|&stage| ProxyDelegationView {
                    delegate_index: 1,
                    handle: "delegate".to_string(),
                    ballots: 1,
                    stage,
                    ballot: None,
                })
                .collect(),
            kept_ballots: 0,
            refused_by_chain: refused,
            immediate_reveals_confirmed: revealed,
        };
    for (stages, refused, revealed, now, expected) in [
        (
            &[HandedOff, HandedOff][..],
            true,
            true,
            200,
            Outcome::Complete,
        ),
        (
            &[HandedOff, HandedOff],
            false,
            false,
            10,
            Outcome::HandingOff,
        ),
        (&[HandedOff, HandedOff], false, false, 100, Outcome::Expired),
        (
            &[HandedOff, NotCounted],
            false,
            true,
            200,
            Outcome::NotCounted,
        ),
        (&[Included, Submitting], true, true, 10, Outcome::Refused),
        (
            &[Included, Submitting],
            false,
            true,
            10,
            Outcome::Submitting,
        ),
        (
            &[Submitting, Preparing],
            false,
            true,
            10,
            Outcome::Preparing,
        ),
    ] {
        assert_eq!(
            status(stages, refused, revealed).outcome(now, 100),
            expected,
            "{stages:?} refused={refused} revealed={revealed} now={now}"
        );
    }
}
