use super::*;

// The global revision drives full-round cache invalidation. Checking the
// stored JSON alone would miss an UPDATE that wrote back identical bytes.
fn round_revision(db: &VotingDb) -> i64 {
    db.conn()
        .query_row(
            "SELECT votes FROM temp.plan_revision WHERE bundle = -1",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn planned_round() -> (VotingDb, Vec<NoteInfo>) {
    let db = test_db("policy-writes");
    db.planning_cache().unwrap();
    let notes = vec![note(0, 10 * crate::governance::BALLOT_DIVISOR)];
    let layout = db
        .ensure_bundles_with_policy(ROUND_ID, &notes, BundlePolicy::default())
        .unwrap();
    assert_eq!(layout.bundle_count, 1);
    (db, notes)
}

#[test]
fn repeated_validation_preserves_the_round_cache() {
    let (db, notes) = planned_round();
    let stored = stored_policy_json(&db);
    let revision = round_revision(&db);
    let seed = BundlePolicy::default().with_bundle_addition_threshold(12_345);
    for _ in 0..3 {
        db.ensure_bundles_with_skipped_suffix_with_policy(ROUND_ID, &notes, seed)
            .unwrap();
        db.ensure_bundles_with_policy(ROUND_ID, &notes, seed)
            .unwrap();
    }
    assert_eq!(stored_policy_json(&db), stored);
    assert_eq!(round_revision(&db), revision);
}

#[test]
fn missing_or_unreadable_policy_is_repaired_once_on_resume() {
    for invalid in [None, Some("invalid JSON")] {
        let (db, notes) = planned_round();
        db.conn()
            .execute(
                "UPDATE rounds SET bundle_policy_json = ?1 WHERE round_id = ?2",
                rusqlite::params![invalid, ROUND_ID],
            )
            .unwrap();
        let revision = round_revision(&db);
        let expected = db
            .effective_bundle_policy(ROUND_ID, BundlePolicy::default())
            .unwrap();
        for _ in 0..2 {
            db.ensure_bundles_with_skipped_suffix_with_policy(
                ROUND_ID,
                &notes,
                BundlePolicy::default(),
            )
            .unwrap();
            assert_eq!(
                queries::get_round_bundle_policy(&db.conn(), ROUND_ID, &db.wallet_id()).unwrap(),
                Some(expected)
            );
            assert_eq!(round_revision(&db), revision + 1);
        }
    }
}

#[test]
fn a_different_policy_invalidates_only_when_it_changes() {
    let (db, _) = planned_round();
    let revision = round_revision(&db);
    let changed = BundlePolicy::default().with_bundle_addition_threshold(12_345);
    for _ in 0..2 {
        queries::set_round_bundle_policy(&db.conn(), ROUND_ID, &db.wallet_id(), changed).unwrap();
        assert_eq!(
            queries::get_round_bundle_policy(&db.conn(), ROUND_ID, &db.wallet_id()).unwrap(),
            Some(changed)
        );
        assert_eq!(round_revision(&db), revision + 1);
    }
}

#[test]
fn an_unplanned_round_stays_without_a_policy() {
    let db = test_db("empty-round");
    db.planning_cache().unwrap();
    let revision = round_revision(&db);
    queries::set_round_bundle_policy(
        &db.conn(),
        ROUND_ID,
        &db.wallet_id(),
        BundlePolicy::default(),
    )
    .unwrap();
    assert_eq!(
        queries::get_round_bundle_policy(&db.conn(), ROUND_ID, &db.wallet_id()).unwrap(),
        None
    );
    assert_eq!(round_revision(&db), revision);
}
