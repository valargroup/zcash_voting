//! A committed proxy allocation's bundles: `ProxyDelegate` is planned for a
//! batch not yet proved, and the two-way hold keeps a bundle's proxy batch and
//! its casts from spending the same VAN.

use super::fixtures::*;
use crate::phases::{DelegationPhase, VotePhase};
use crate::round_planning::{
    blocking_prerequisite, classify_round, plan_from_snapshot, Obligation,
};
use crate::session::{Decision, NextStep, ProxyBatchStage, RoundPlanAction};

/// The bundles `obligations` plan a proxy batch for.
fn proxy_bundles(obligations: &[Obligation]) -> Vec<u32> {
    obligations
        .iter()
        .filter_map(|obligation| match obligation {
            Obligation::ProxyDelegate { bundle_index } => Some(*bundle_index),
            _ => None,
        })
        .collect()
}

/// Whether `obligations` reconcile any unit on `bundle`.
fn reconciles(obligations: &[Obligation], bundle: u32) -> bool {
    obligations.iter().any(|obligation| {
        matches!(
            obligation,
            Obligation::ReconcileChain { bundle_index, .. } if *bundle_index == bundle
        )
    })
}

/// A proxy-only round, with no ballot recorded, still plans the batch and
/// with it the registration, which needs a proof until one is saved. Until
/// the batch lands the plan blocks on it, so a host shows an interrupted
/// delegation as unfinished.
#[test]
fn a_proxy_only_round_plans_its_batch_without_a_ballot() {
    let plan_in = |phase, stage| {
        let snapshot = snapshot().bundle(0, phase).proxy_batch(0, stage).build();
        plan_from_snapshot(&snapshot, &[1, 2]).unwrap()
    };
    let plan_at = |stage| plan_in(DelegationPhase::Prepared, stage);

    let plan = plan_at(ProxyBatchStage::Planned);

    assert_eq!(
        plan.next_steps,
        vec![NextStep::ProxyDelegate { bundle_index: 0 }]
    );
    assert_eq!(plan.primary_action, RoundPlanAction::Delegate);
    assert_eq!(plan.delegation_bundles_needing_work, vec![0]);
    assert!(
        plan.delegation_bundles_needing_signing.is_empty(),
        "proving a batch asks the voter for no signature"
    );
    assert!(plan.has_proxy_work && plan.has_unlanded_proxy_batch);
    assert!(plan.proxy_needs_registration_proof);
    assert!(
        !plan_in(DelegationPhase::Proved, ProxyBatchStage::Planned).proxy_needs_registration_proof,
        "a saved registration proof is reused"
    );
    for stage in [
        ProxyBatchStage::Planned,
        ProxyBatchStage::Proved,
        ProxyBatchStage::Dispatched,
        ProxyBatchStage::Refused,
    ] {
        assert!(plan_at(stage).blocking_recovery, "{stage:?}");
    }
}

/// A batch on a bundle whose delegation is confirmed proves no
/// registration, and a bundle without a batch whose delegation is still to
/// sign is named as signing with its first cast; one on the chain lifecycle
/// is not.
#[test]
fn the_plan_names_the_kept_bundles_that_sign_with_their_first_cast() {
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .bundle(1, DelegationPhase::PcztBuilt)
        .bundle(2, DelegationPhase::Submitted)
        .proxy_batch(0, ProxyBatchStage::Planned)
        .build();

    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    assert!(plan.has_unlanded_proxy_batch);
    assert!(!plan.proxy_needs_registration_proof);
    assert_eq!(plan.kept_bundles_signing_first_cast, vec![1]);
}

/// An undispatched vote on a bundle whose batch is pending is not dispatched:
/// the batch spends the VAN first.
#[test]
fn a_pending_batch_holds_an_undispatched_vote() {
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .vote(0, 1, 1, VotePhase::Committed)
        .proxy_batch(0, ProxyBatchStage::Planned)
        .intent(1, Decision::Choice(1))
        .build();

    let obligations = classify_round(&snapshot, &[1]).unwrap();

    assert!(!reconciles(&obligations.obligations, 0));
    assert_eq!(proxy_bundles(&obligations.obligations), vec![0]);
    assert!(obligations.withheld_casts.contains(&1));
}

/// A vote that may have spent the VAN holds the batch: it is still driven to
/// resolution, and no proof is planned while it is on the wire, landed, or
/// possibly landed. A definite rejection spent nothing and holds nothing.
#[test]
fn a_cast_that_may_have_spent_the_van_holds_the_batch() {
    for (phase, holds) in [
        (VotePhase::Submitted, true),
        (VotePhase::SubmissionManaged, true),
        (VotePhase::SubmittedWithoutHash, true),
        (VotePhase::Confirmed, true),
        (VotePhase::SubmissionRejected, false),
    ] {
        let snapshot = snapshot()
            .bundle(0, DelegationPhase::Confirmed)
            .vote(0, 1, 1, phase)
            .proxy_batch(0, ProxyBatchStage::Planned)
            .intent(1, Decision::Choice(1))
            .build();

        let obligations = classify_round(&snapshot, &[1]).unwrap();

        assert_eq!(
            proxy_bundles(&obligations.obligations).is_empty(),
            holds,
            "{phase:?}"
        );
        if matches!(phase, VotePhase::Submitted | VotePhase::SubmissionManaged) {
            assert!(
                reconciles(&obligations.obligations, 0),
                "{phase:?} is still reconciled"
            );
        }
    }
}

/// A delegation the lifecycle still owns holds the batch until it resolves;
/// once confirmed, the batch is planned against the chain.
#[test]
fn a_delegation_in_flight_holds_the_batch_until_it_resolves() {
    for (phase, plans_batch) in [
        (DelegationPhase::Submitted, false),
        (DelegationPhase::SubmissionManaged, false),
        (DelegationPhase::SubmittedWithoutHash, false),
        (DelegationPhase::SubmissionRejected, false),
        (DelegationPhase::Prepared, true),
        (DelegationPhase::PcztBuilt, true),
        (DelegationPhase::Proved, true),
        (DelegationPhase::Confirmed, true),
    ] {
        let snapshot = snapshot()
            .bundle(0, phase)
            .proxy_batch(0, ProxyBatchStage::Planned)
            .build();

        let obligations = classify_round(&snapshot, &[1]).unwrap();

        assert_eq!(
            proxy_bundles(&obligations.obligations),
            if plans_batch { vec![0] } else { vec![] },
            "{phase:?}"
        );
    }
}

/// The step projects back to its obligation, sorts with delegation work, and
/// is a prerequisite of nothing on another bundle.
#[test]
fn a_proxy_step_resolves_to_its_obligation() {
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::PcztBuilt)
        .bundle(1, DelegationPhase::Confirmed)
        .proxy_batch(0, ProxyBatchStage::Planned)
        .intent(1, Decision::Choice(1))
        .build();
    let obligations = classify_round(&snapshot, &[1]).unwrap();
    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    let step = NextStep::ProxyDelegate { bundle_index: 0 };
    assert_eq!(plan.next_steps.first(), Some(&step));
    assert!(matches!(
        crate::round_planning::resolve_step(&obligations.obligations, &step),
        Some(Obligation::ProxyDelegate { bundle_index: 0 })
    ));
    let cast = NextStep::CastVote {
        bundle_index: 1,
        proposal_id: 1,
        choice: 1,
    };
    assert!(plan.next_steps.contains(&cast));
    assert_eq!(blocking_prerequisite(&plan.next_steps, &cast), None);
    assert_eq!(blocking_prerequisite(&plan.next_steps, &step), None);
}

/// The snapshot reads every bundle's batch progress in its one transaction:
/// committed slots plan a batch, and a bundle without slots has none.
#[test]
fn the_snapshot_reads_each_bundle_s_batch_progress() {
    use crate::proxy::{
        tests::fixtures::{commit, db_with_bundle_weights, request, ROUND_ID, WALLET_ID},
        DcShareLayout,
    };
    use crate::round_planning::load_round_snapshot;

    // Shares of 50% and 25% over bundles of 60, 30 and 10 ballots pack two
    // slots into bundle 0, one into bundle 1 and none into bundle 2.
    let db = db_with_bundle_weights(&[60, 30, 10]);
    commit(
        &db,
        &request(&[(17, 5_000), (3, 2_500)]),
        DcShareLayout::Standard,
    );
    let progress = || {
        db.read_transaction("test", |tx| load_round_snapshot(tx, WALLET_ID, ROUND_ID))
            .unwrap()
            .proxy_batches
            .into_iter()
            .map(|(bundle_index, status)| (bundle_index, status.progress))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        progress(),
        vec![(0, ProxyBatchStage::Planned), (1, ProxyBatchStage::Planned)],
        "bundle 2 carries no slot"
    );
}
