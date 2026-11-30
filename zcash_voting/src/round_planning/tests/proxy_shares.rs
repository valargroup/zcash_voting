//! DC shares: only a landed batch's DCs owe shares, each owes delivery of
//! every share no helper has reached, and every other unconfirmed share
//! awaits its reveal as background work, as a cast vote's does. No DC share
//! is the round's immediate share.

use super::fixtures::*;
use crate::phases::DelegationPhase;
use crate::proxy::shares::DcShareRecord;
use crate::proxy::DcShareLayout;
use crate::proxy::POOL_PROPOSAL_ID;
use crate::round_planning::{classify_round, plan_from_snapshot, resolve_step, Obligation};
use crate::session::{NextStep, ProxyBatchStage, RoundPlanAction};
use crate::share_policy::ImmediateShareKey;
use crate::share_tracking::{CommitmentRef, ShareKey};

/// A planned DC share that `accepted` configured helpers definitely hold,
/// out of a target of 2, revealed `at` (0 for at once); once both hold it, a
/// delivery pass recorded it handed off, as passes do.
fn share(share_index: u32, accepted: usize, at: u64) -> DcShareRecord {
    DcShareRecord {
        share_index,
        nullifier: [share_index as u8; 32],
        target_count: 2,
        submit_at: at,
        target_servers: Vec::new(),
        sent_to_urls: (0..accepted)
            .map(|helper| format!("https://helper-{helper}.example"))
            .collect(),
        ambiguous_urls: Vec::new(),
        attempting_urls: Vec::new(),
        confirmed: false,
        handed_off_to_reachable_target: accepted >= 2,
        created_at: 0,
    }
}

/// Every share step of the plan's DCs, as `(kind, bundle, slot, share)`.
fn dc_steps(steps: &[NextStep]) -> Vec<(&'static str, u32, u8, u32)> {
    steps
        .iter()
        .filter_map(|step| match *step {
            NextStep::SubmitShares {
                bundle_index,
                commitment: CommitmentRef::Proxy { dc_slot },
                share_index,
            } => Some(("submit", bundle_index, dc_slot, share_index)),
            NextStep::ConfirmShare {
                bundle_index,
                commitment: CommitmentRef::Proxy { dc_slot },
                share_index,
            } => Some(("confirm", bundle_index, dc_slot, share_index)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_landed_dc_owes_every_share_its_layout_delivers() {
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .proxy_batch(0, ProxyBatchStage::Landed)
        .landed_dc(0, 3, DcShareLayout::Standard, None)
        .landed_dc(0, 5, DcShareLayout::SingleShare, None)
        .build();

    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    let mut expected: Vec<_> = (0..16).map(|share| ("submit", 0, 3, share)).collect();
    expected.push(("submit", 0, 5, 0));
    assert_eq!(dc_steps(&plan.next_steps), expected);
    assert!(
        plan.has_unconfirmed_shares,
        "a tracking pass plans an unplanned DC, so the host starts one"
    );
    let obligations = classify_round(&snapshot, &[1]).unwrap().obligations;
    for step in &plan.next_steps {
        assert!(
            matches!(
                resolve_step(&obligations, step),
                Some(Obligation::Deliver {
                    commitment: CommitmentRef::Proxy { .. },
                    ..
                })
            ),
            "{step:?} resolves to its DC's delivery"
        );
    }
    let Some(Obligation::Deliver {
        vc_tree_position, ..
    }) = resolve_step(&obligations, &plan.next_steps[0])
    else {
        unreachable!("checked above");
    };
    assert_eq!(*vc_tree_position, 103, "the DC's own leaf");
}

#[test]
fn dc_shares_are_owed_only_once_their_batch_landed() {
    for progress in [ProxyBatchStage::Proved, ProxyBatchStage::Dispatched] {
        let snapshot = snapshot()
            .bundle(0, DelegationPhase::Confirmed)
            .proxy_batch(0, progress)
            .landed_dc(0, 0, DcShareLayout::Standard, None)
            .build();

        let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

        assert!(dc_steps(&plan.next_steps).is_empty(), "{progress:?}");
    }
}

/// As for a cast vote's shares, a share no helper has reached is owed
/// delivery, and background tracking owns every other unconfirmed share,
/// short or not, until its reveal is confirmed.
#[test]
fn only_shares_no_helper_reached_are_owed() {
    let mut shares: Vec<_> = (0..16).map(|index| share(index, 2, 500)).collect();
    shares[4] = share(4, 1, 500);
    shares[6] = share(6, 0, 500);
    shares[9] = DcShareRecord {
        confirmed: true,
        ..share(9, 0, 500)
    };
    shares[11] = DcShareRecord {
        ambiguous_urls: vec!["https://helper-7.example".to_string()],
        ..share(11, 0, 500)
    };
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .proxy_batch(0, ProxyBatchStage::Landed)
        .landed_dc(0, 2, DcShareLayout::Standard, Some(shares))
        .build();

    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    let mut expected = vec![("submit", 0, 2, 6)];
    expected.extend(
        (0..16)
            .filter(|share| ![6, 9].contains(share))
            .map(|share| ("confirm", 0, 2, share)),
    );
    assert_eq!(
        dc_steps(&plan.next_steps),
        expected,
        "a confirmed share is tracked no more"
    );
    assert!(plan.blocking_recovery && plan.has_proxy_work);
}

/// A handed-off share, planned at once or on the delayed schedule, awaits
/// its reveal as an accepted vote share does: background tracking owns it,
/// and the host learns from the plan to start tracking.
#[test]
fn a_handed_off_dc_s_unconfirmed_shares_are_left_to_background_tracking() {
    for at in [0, 700] {
        let mut shares: Vec<_> = (0..16).map(|index| share(index, 2, at)).collect();
        shares[0].confirmed = true;
        let tracked = snapshot()
            .bundle(0, DelegationPhase::Confirmed)
            .proxy_batch(0, ProxyBatchStage::Landed)
            .landed_dc(0, 1, DcShareLayout::Standard, Some(shares.clone()))
            .build();

        let plan = plan_from_snapshot(&tracked, &[1]).unwrap();

        assert_eq!(
            dc_steps(&plan.next_steps),
            (1..16)
                .map(|share| ("confirm", 0, 1, share))
                .collect::<Vec<_>>(),
            "{at}"
        );
        assert!(!plan.blocking_recovery, "{at}");
        assert!(
            !plan.pending_recovery && !plan.has_proxy_work,
            "only tracking is left: {at}"
        );
        assert_eq!(plan.primary_action, RoundPlanAction::Idle, "{at}");
        assert!(plan.has_unconfirmed_shares, "{at}");
        let obligations = classify_round(&tracked, &[1]).unwrap().obligations;
        assert!(matches!(
            resolve_step(&obligations, &plan.next_steps[0]),
            Some(Obligation::Confirm {
                accepted: true,
                outcome_unknown: false,
                ..
            })
        ));

        for share in &mut shares {
            share.confirmed = true;
        }
        let revealed = snapshot()
            .bundle(0, DelegationPhase::Confirmed)
            .proxy_batch(0, ProxyBatchStage::Landed)
            .landed_dc(0, 1, DcShareLayout::Standard, Some(shares))
            .build();
        let plan = plan_from_snapshot(&revealed, &[1]).unwrap();
        assert!(dc_steps(&plan.next_steps).is_empty(), "{at}");
        assert!(!plan.has_unconfirmed_shares, "{at}");
    }
}

/// A DC no helper holds at its target keeps `has_proxy_work` though only
/// background tracking is left, as when every helper's tree lagged its
/// landing, so a host never completes a round whose delegated weight no
/// helper holds. Reveals don't hold it (see the handed-off case above).
#[test]
fn a_dc_not_handed_off_keeps_the_round_s_proxy_work_open() {
    let shares: Vec<_> = (0..16)
        .map(|index| DcShareRecord {
            ambiguous_urls: vec!["https://helper-0.example".to_string()],
            ..share(index, 0, 500)
        })
        .collect();
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .fully_delegated(0)
        .proxy_batch(0, ProxyBatchStage::Landed)
        .landed_dc(0, 1, DcShareLayout::Standard, Some(shares))
        .build();

    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    assert_eq!(
        dc_steps(&plan.next_steps),
        (0..16)
            .map(|share| ("confirm", 0, 1, share))
            .collect::<Vec<_>>()
    );
    assert!(!plan.blocking_recovery && !plan.has_remaining_vote_or_share_work);
    assert_eq!(plan.immediate_share_key, None);
    assert!(plan.has_proxy_work);
}

/// No DC share is the round's immediate share, but the plan lists the DC
/// shares sent at once still awaiting their reveals. A round the delegates
/// took whole has no vote share, so its immediate share is the pool of the
/// first one, confirmed once every one is.
#[test]
fn no_dc_share_is_the_round_s_immediate_share() {
    let at_once = |confirmed: bool| {
        Some(vec![DcShareRecord {
            confirmed,
            ..share(0, 2, 0)
        }])
    };
    let partly = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .proxy_batch(0, ProxyBatchStage::Landed)
        .landed_dc(0, 0, DcShareLayout::SingleShare, at_once(false))
        .build();

    let plan = plan_from_snapshot(&partly, &[1]).unwrap();

    assert_eq!(plan.immediate_share_key, None);
    assert!(!plan.immediate_share_confirmed);
    assert_eq!(plan.immediate_dc_shares, vec![ShareKey::proxy(0, 0, 0)]);

    for confirmed in [false, true] {
        let whole = snapshot()
            .bundle(0, DelegationPhase::Confirmed)
            .fully_delegated(0)
            .proxy_batch(0, ProxyBatchStage::Landed)
            .landed_dc(0, 0, DcShareLayout::SingleShare, at_once(confirmed))
            .landed_dc(0, 1, DcShareLayout::Standard, Some(vec![share(0, 2, 500)]))
            .build();

        let plan = plan_from_snapshot(&whole, &[1]).unwrap();

        assert_eq!(
            plan.immediate_share_key,
            Some(ImmediateShareKey {
                bundle_index: 0,
                proposal_id: POOL_PROPOSAL_ID,
                share_index: 0,
            })
        );
        assert_eq!(plan.immediate_share_confirmed, confirmed);
        assert_eq!(plan.immediate_dc_shares.is_empty(), confirmed);
    }
}

#[test]
fn dc_share_steps_rank_ahead_of_every_proposal_s_shares_slot_by_slot() {
    let snapshot = snapshot()
        .bundle(0, DelegationPhase::Confirmed)
        .proxy_batch(0, ProxyBatchStage::Landed)
        .landed_dc(0, 4, DcShareLayout::SingleShare, None)
        .landed_dc(0, 2, DcShareLayout::SingleShare, None)
        .build();

    let plan = plan_from_snapshot(&snapshot, &[1]).unwrap();

    assert_eq!(
        dc_steps(&plan.next_steps),
        vec![("submit", 0, 2, 0), ("submit", 0, 4, 0)]
    );
    assert!(
        plan.recovered_vote_work.is_empty(),
        "a DC's shares are not a vote to recover"
    );
}
