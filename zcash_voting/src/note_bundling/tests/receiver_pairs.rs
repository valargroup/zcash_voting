use super::*;

fn voting_note(position: u64, value: u64, receiver: u32) -> NoteInfo {
    let mut note = make_note(value, position);
    note.ufvk_str = format!("key-{}", receiver / 2);
    note.scope = receiver % 2;
    note
}

#[test]
fn compatible_pairs_recover_weight_that_greedy_packing_loses() {
    // Grouping by key or simply pairing the largest notes first both lose
    // one ballot. Each 60% note needs a 40% note from the other key.
    let notes = [6, 6, 4, 4]
        .into_iter()
        .enumerate()
        .map(|(index, tenths)| {
            voting_note(index as u64, tenths * BALLOT_DIVISOR / 10, index as u32)
        })
        .collect::<Vec<_>>();
    let policy = BundlePolicy::new(2).unwrap().with_receiver_pairs();
    let plan = chunk_notes_with_policy(&notes, policy);
    assert_eq!(plan.eligible_weight, 2 * BALLOT_DIVISOR);
    assert_eq!(plan.bundles.len(), 2);
    for bundle in &plan.bundles {
        assert_eq!(bundle.len(), 2);
        assert_ne!(bundle[0].ufvk_str, bundle[1].ufvk_str);
    }
}

#[test]
fn a_third_receiver_and_the_value_limit_each_force_a_split() {
    let mut notes = vec![
        voting_note(0, BALLOT_DIVISOR, 0),
        voting_note(1, BALLOT_DIVISOR, 1),
        voting_note(2, BALLOT_DIVISOR, 2),
    ];
    let policy = recoverable_bundle_policy_v2();
    assert_eq!(chunk_notes_with_policy(&notes, policy).bundles.len(), 2);
    notes[1].scope = 0;
    let capped = policy.with_bundle_addition_threshold(2 * BALLOT_DIVISOR);
    assert_eq!(chunk_notes_with_policy(&notes, policy).bundles.len(), 1);
    let split = chunk_notes_with_policy(&notes, capped);
    assert_eq!(split.bundles.len(), 2);
    assert_eq!(split.eligible_weight, 3 * BALLOT_DIVISOR);
    notes[0].value = 3 * BALLOT_DIVISOR;
    let oversized = chunk_notes_with_policy(&notes, capped);
    assert_eq!(oversized.bundles[0].len(), 1);
    assert_eq!(oversized.eligible_weight, 5 * BALLOT_DIVISOR);
}

#[test]
fn fractional_notes_can_pair_across_value_windows() {
    let mut notes = vec![
        voting_note(0, 2 * BALLOT_DIVISOR + BALLOT_DIVISOR / 2, 0),
        voting_note(1, BALLOT_DIVISOR / 2, 2),
    ];
    notes.extend((2..14).map(|i| voting_note(i, BALLOT_DIVISOR, 1)));
    let plan = chunk_notes_with_policy(&notes, recoverable_bundle_policy_v2());
    assert_eq!(plan.eligible_weight, 15 * BALLOT_DIVISOR);
    assert_eq!(plan.dropped_count, 0);
    let mut positions: Vec<_> = plan.bundles.iter().flatten().map(|n| n.position).collect();
    positions.sort_unstable();
    assert_eq!(positions, (0..14).collect::<Vec<_>>());
    notes.reverse();
    assert_eq!(
        chunk_notes_with_policy(&notes, recoverable_bundle_policy_v2()),
        plan
    );
}

#[test]
fn privacy_budget_is_shared_by_both_keys() {
    let notes = [
        voting_note(0, 100 * BALLOT_DIVISOR, 0),
        voting_note(1, 100 * BALLOT_DIVISOR, 2),
        voting_note(2, BALLOT_DIVISOR, 1),
        voting_note(3, BALLOT_DIVISOR, 3),
    ];
    let policy = BundlePolicy::new(1)
        .unwrap()
        .with_receiver_pairs()
        .with_max_privacy_drop_zatoshi(Some(BALLOT_DIVISOR));
    let plan = chunk_notes_with_policy(&notes, policy);
    assert_eq!(plan.bundles.len(), 3);
    assert_eq!(plan.privacy_trim.dropped_bundles, 1);
    assert_eq!(plan.privacy_trim.dropped_value, BALLOT_DIVISOR);
    assert_eq!(plan.eligible_weight, 201 * BALLOT_DIVISOR);
}

#[test]
fn complementary_remainders_can_span_two_full_windows() {
    // Grouping by either value or remainder puts all the 51% notes in
    // one window and all the 49% notes in the next, losing one ballot.
    let mut notes = Vec::new();
    for i in 0..10 {
        notes.push(voting_note(i, 51 * BALLOT_DIVISOR / 100, 0));
        notes.push(voting_note(i + 10, 49 * BALLOT_DIVISOR / 100, 2));
    }
    let policy = recoverable_bundle_policy_v2();
    let plan = chunk_notes_with_policy(&notes, policy);
    assert_eq!(plan.eligible_weight, 10 * BALLOT_DIVISOR);
    assert_eq!(plan.dropped_count, 0);
    notes.reverse();
    assert_eq!(chunk_notes_with_policy(&notes, policy), plan);
}
