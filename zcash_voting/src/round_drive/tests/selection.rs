//! Which step the driver takes next.

use crate::round_drive::selection::{bundle_index, lock_scope, next_dispatches, StepLockScope};
use crate::session::NextStep;

fn steps() -> Vec<NextStep> {
    vec![
        NextStep::Delegate { bundle_index: 0 },
        NextStep::Delegate { bundle_index: 1 },
        NextStep::CastVote {
            bundle_index: 1,
            proposal_id: 2,
            choice: 0,
        },
    ]
}

#[test]
fn plan_order_decides_when_nothing_is_isolated() {
    assert_eq!(
        next_dispatches(&steps(), &[], &[], 1, 1, true),
        vec![NextStep::Delegate { bundle_index: 0 }]
    );
}

#[test]
fn an_isolated_bundle_is_passed_over_entirely() {
    // Skipping is keyed on the bundle, so the isolated bundle's later vote
    // work is passed over too. Dispatching it would only earn an
    // `InvalidInput` for the delegation prerequisite it never cleared.
    assert_eq!(
        next_dispatches(&steps(), &[0], &[], 1, 1, true),
        vec![NextStep::Delegate { bundle_index: 1 }]
    );
    assert!(next_dispatches(&steps(), &[0, 1], &[], 3, 3, true).is_empty());
}

#[test]
fn a_repolled_step_is_taken_again_ahead_of_plan_order() {
    let pending = NextStep::CastVote {
        bundle_index: 1,
        proposal_id: 2,
        choice: 0,
    };
    assert_eq!(
        next_dispatches(&steps(), &[], std::slice::from_ref(&pending), 3, 3, true),
        vec![pending, NextStep::Delegate { bundle_index: 0 }],
        "a pending submission is polled again, not starved by an earlier step"
    );
}

#[test]
fn a_repolled_step_the_plan_dropped_falls_back_to_plan_order() {
    let gone = NextStep::AdvanceVote {
        bundle_index: 9,
        proposal_id: 9,
    };
    assert_eq!(
        next_dispatches(&steps(), &[], std::slice::from_ref(&gone), 1, 1, true),
        vec![NextStep::Delegate { bundle_index: 0 }]
    );
}

#[test]
fn a_repolled_step_on_an_isolated_bundle_is_not_taken() {
    let pending = NextStep::Delegate { bundle_index: 1 };
    assert_eq!(
        next_dispatches(&steps(), &[1], std::slice::from_ref(&pending), 1, 1, true),
        vec![NextStep::Delegate { bundle_index: 0 }]
    );
}

#[test]
fn bundle_steps_form_a_bounded_plan_ordered_wave() {
    assert_eq!(
        next_dispatches(&steps(), &[], &[], 2, 2, true),
        vec![
            NextStep::Delegate { bundle_index: 0 },
            NextStep::Delegate { bundle_index: 1 },
        ]
    );
    assert_eq!(
        next_dispatches(&steps(), &[], &[], 3, 1, true),
        vec![NextStep::Delegate { bundle_index: 0 }],
        "the dispatch budget caps the wave"
    );
}

#[test]
fn imported_advancement_does_not_stop_other_bundles() {
    let steps = vec![
        NextStep::Delegate { bundle_index: 0 },
        NextStep::AdvanceImportedDelegation { bundle_index: 1 },
        NextStep::Delegate { bundle_index: 2 },
    ];
    assert_eq!(next_dispatches(&steps, &[], &[], 3, 3, true), steps);
}

#[test]
fn stop_round_policy_selects_only_one_bundle_step() {
    assert_eq!(
        next_dispatches(&steps(), &[], &[], 3, 3, false),
        vec![NextStep::Delegate { bundle_index: 0 }]
    );
}

#[test]
fn multiple_repolls_lead_the_next_wave() {
    let preferred = vec![
        NextStep::Delegate { bundle_index: 1 },
        NextStep::Delegate { bundle_index: 0 },
    ];
    assert_eq!(
        next_dispatches(&steps(), &[], &preferred, 2, 2, true),
        preferred
    );
}

/// Every `NextStep` variant, so a new one is a compile error here too.
fn every_step_variant() -> Vec<NextStep> {
    vec![
        NextStep::Delegate { bundle_index: 7 },
        NextStep::AdvanceDelegation { bundle_index: 7 },
        NextStep::AdvanceImportedDelegation { bundle_index: 7 },
        NextStep::CastVote {
            bundle_index: 7,
            proposal_id: 1,
            choice: 0,
        },
        NextStep::AdvanceVote {
            bundle_index: 7,
            proposal_id: 1,
        },
        NextStep::AdvanceVoteBatch {
            bundle_index: 7,
            proposal_id: 1,
        },
        NextStep::SubmitShares {
            bundle_index: 7,
            proposal_id: 1,
            share_index: 0,
        },
        NextStep::ConfirmShare {
            bundle_index: 7,
            proposal_id: 1,
            share_index: 0,
        },
    ]
}

#[test]
fn the_driver_schedules_by_the_executors_own_lock_scope() {
    // Derived from `round_lock::bundle_scope`, not restated: if scheduling and
    // locking were two tables, a drift between them would admit a wave of
    // steps that then serialize on one lock.
    for step in every_step_variant() {
        let executor_scope = crate::vote_work::round_lock::bundle_scope(&step);
        let expected = match executor_scope {
            Some(_) => StepLockScope::Bundle,
            None => StepLockScope::Round,
        };
        assert_eq!(lock_scope(&step), expected, "{step:?}");
        // A wave admits one step per `bundle_index`, so that must be the very
        // bundle the executor locks, or two admitted steps could contend.
        if let Some(locked_bundle) = executor_scope {
            assert_eq!(locked_bundle, bundle_index(&step), "{step:?}");
        }
    }
}

#[test]
fn every_bundle_obligation_is_bundle_scoped() {
    for step in every_step_variant() {
        assert_eq!(lock_scope(&step), StepLockScope::Bundle);
    }
}

#[test]
fn designated_bundle_starts_in_the_first_wave_behind_due_retries() {
    let mut candidates: Vec<_> = (0..15)
        .map(|bundle_index| NextStep::CastVote {
            bundle_index,
            proposal_id: 1,
            choice: 0,
        })
        .collect();
    let retry = candidates[3].clone();
    crate::round_drive::selection::prioritize_immediate_bundle(
        &mut candidates,
        14,
        5,
        std::slice::from_ref(&retry),
    );
    let wave = next_dispatches(&candidates, &[], &[retry], 5, 5, true);
    assert_eq!(
        wave.iter().map(bundle_index).collect::<Vec<_>>(),
        [3, 14, 0, 1, 2]
    );
}

#[test]
fn unavailable_designated_bundle_leaves_other_work_in_order() {
    let mut candidates = steps();
    crate::round_drive::selection::prioritize_immediate_bundle(&mut candidates, 14, 5, &[]);
    assert_eq!(candidates, steps());
}

#[test]
fn only_promote_a_cast_that_would_miss_the_next_wave() {
    use crate::round_drive::selection::prioritize_immediate_bundle;
    let cast = |bundle_index| NextStep::CastVote {
        bundle_index,
        proposal_id: 1,
        choice: 0,
    };
    for count in [2, 5, 6, 15, 60] {
        let mut candidates: Vec<_> = (0..count).map(cast).collect();
        prioritize_immediate_bundle(&mut candidates, count - 1, 5, &[]);
        let wave = next_dispatches(&candidates, &[], &[], 5, 60, true);
        let expected = if count <= 5 {
            (0..count).collect()
        } else {
            vec![count - 1, 0, 1, 2, 3]
        };
        assert_eq!(wave.iter().map(bundle_index).collect::<Vec<_>>(), expected);
    }
    // Two active bundles leave three slots. A retry and a continuation
    // after the designated cast in plan order claim two of them.
    let mut candidates: Vec<_> = (0..5).map(cast).collect();
    let preferred = [cast(4), cast(3)];
    prioritize_immediate_bundle(&mut candidates, 2, 3, &preferred);
    assert_eq!(
        next_dispatches(&candidates, &[], &preferred, 3, 10, true),
        [cast(4), cast(3), cast(2)]
    );
}

#[test]
fn multiple_proposals_and_retries_on_one_bundle_occupy_one_slot() {
    let mut candidates = vec![
        NextStep::CastVote {
            bundle_index: 0,
            proposal_id: 1,
            choice: 0,
        },
        NextStep::CastVote {
            bundle_index: 0,
            proposal_id: 2,
            choice: 0,
        },
        NextStep::CastVote {
            bundle_index: 1,
            proposal_id: 1,
            choice: 0,
        },
        NextStep::CastVote {
            bundle_index: 2,
            proposal_id: 1,
            choice: 0,
        },
    ];
    let original = candidates.clone();
    crate::round_drive::selection::prioritize_immediate_bundle(
        &mut candidates,
        2,
        3,
        &original[..2],
    );
    assert_eq!(candidates, original);
}

#[test]
fn preparation_only_passes_other_fresh_preparations_when_slots_are_short() {
    use crate::round_drive::selection::prioritize_immediate_bundle;
    let delegate = |bundle_index| NextStep::Delegate { bundle_index };
    let original: Vec<_> = (0..6).map(delegate).collect();
    let mut candidates = original.clone();
    prioritize_immediate_bundle(&mut candidates, 4, 5, &[]);
    assert_eq!(candidates, original);
    let preferred = [delegate(1), delegate(3)];
    prioritize_immediate_bundle(&mut candidates, 5, 2, &preferred);
    assert_eq!(candidates, original);
    prioritize_immediate_bundle(&mut candidates, 5, 3, &preferred);
    assert_eq!(
        next_dispatches(&candidates, &[], &preferred, 3, 10, true),
        [delegate(1), delegate(3), delegate(5)]
    );

    for barrier in [
        NextStep::AdvanceDelegation { bundle_index: 1 },
        NextStep::AdvanceImportedDelegation { bundle_index: 1 },
        NextStep::CastVote {
            bundle_index: 1,
            proposal_id: 1,
            choice: 0,
        },
    ] {
        let original = [delegate(0), barrier, delegate(2)];
        let mut candidates = original.clone();
        prioritize_immediate_bundle(&mut candidates, 2, 1, &[]);
        assert_eq!(candidates, original);
    }
}
