//! Preview, commit and lock: one allocation per round, persisted with every
//! slot before any proof, and never amended.

use super::fixtures::{
    already_voted, answered_db_with_bundle_weights, dump_table, request, seeded_rng,
    set_bundle_note_total, FIXTURE_ROSTER, HOTKEY_SECRET, ROUND_ID, WALLET_ID,
};
use crate::{
    proxy::{commit_allocation, load_allocation, preview_allocation, DcShareLayout},
    wire::{
        ProxyAllocationPreview, ProxyDelegateChoice, ProxyDelegationError, ProxyDelegationErrorKind,
    },
};

/// A request splitting a wallet across two delegates and keeping a fifth.
fn two_delegates() -> Vec<ProxyDelegateChoice> {
    request(&[(17, 5_000), (3, 3_000)])
}

/// After a commit, a retried commit, a different commit and a new preview
/// are all refused, and the stored rows do not change.
#[test]
fn no_call_amends_a_committed_allocation() {
    let db = answered_db_with_bundle_weights(&[60, 40]);
    let plan =
        preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard).unwrap();
    commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(3),
    )
    .unwrap();
    let allocation_rows = dump_table(&db, "proxy_allocations");
    let slot_rows = dump_table(&db, "proxy_slots");

    // A retry of the same commit, a different allocation and a new preview
    // are all refused.
    let retried = commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(4),
    );
    let different = request(&[(9, 10_000)]);
    let different_plan = crate::proxy::plan_allocation(
        &different,
        &super::fixtures::bundles(&[60, 40]),
        DcShareLayout::Standard,
    )
    .unwrap();
    let replaced = commit_allocation(
        &db,
        ROUND_ID,
        &different,
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&different_plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(5),
    );
    let previewed = preview_allocation(&db, ROUND_ID, &different, DcShareLayout::Standard);
    for refusal in [
        retried.map(|_| ()),
        replaced.map(|_| ()),
        previewed.map(|_| ()),
    ] {
        assert_eq!(
            refusal,
            Err(ProxyDelegationError::other(
                "the round already has a committed proxy allocation"
            ))
        );
    }

    assert_eq!(dump_table(&db, "proxy_allocations"), allocation_rows);
    assert_eq!(dump_table(&db, "proxy_slots"), slot_rows);
}

/// Triggers refuse any rewrite of a committed allocation or slot plan, its
/// nullifiers and randomizers included, and a second layout in one batch.
#[test]
fn storage_refuses_to_rewrite_a_committed_allocation() {
    let db = answered_db_with_bundle_weights(&[60, 40]);
    let plan =
        preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard).unwrap();
    commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(6),
    )
    .unwrap();
    let conn = db.conn();
    let refused = |sql: &str| {
        let error = conn.execute(sql, []).expect_err(sql);
        assert!(error.to_string().contains("proxy"), "{sql}: {error}");
    };

    refused("UPDATE proxy_allocations SET choices_json = '[]'");
    refused("UPDATE proxy_slots SET weight_ballots = weight_ballots + 1");
    refused("UPDATE proxy_slots SET dc_slot_nf = zeroblob(32)");
    refused("UPDATE proxy_slots SET alpha_v = zeroblob(32)");
    // A batch has one layout, so a slot of the other layout cannot join it.
    refused(&format!(
        "INSERT INTO proxy_slots
             (round_id, wallet_id, bundle_index, dc_slot, delegate_index, weight_ballots, layout,
              dc_slot_nf, alpha_v)
         VALUES ('{ROUND_ID}', '{WALLET_ID}', 0, 7, 99, 1, 1, zeroblob(32), zeroblob(32))"
    ));
}

/// A layout or bundle weight that changed since the preview, so the plan no
/// longer previews as the delegator confirmed, makes the commit fail with
/// `PlanChanged` and write nothing. A changed weight that leaves every quota
/// and the kept ballots as confirmed still commits.
#[test]
fn a_commit_refuses_a_plan_that_moved_since_its_preview() {
    let db = answered_db_with_bundle_weights(&[60, 40]);
    let plan =
        preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard).unwrap();

    // The last-moment window opened between preview and commit.
    let moved_layout = commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::SingleShare,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(7),
    );
    assert_eq!(
        moved_layout.unwrap_err().kind,
        ProxyDelegationErrorKind::PlanChanged
    );

    // A bundle's stored weight changed between preview and commit.
    set_bundle_note_total(&db.conn(), WALLET_ID, 1, Some(41 * crate::BALLOT_DIVISOR));
    let moved_weight = commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(8),
    );
    assert_eq!(
        moved_weight.unwrap_err().kind,
        ProxyDelegationErrorKind::PlanChanged
    );
    assert_eq!(load_allocation(&db, ROUND_ID).unwrap(), None);
    assert!(dump_table(&db, "proxy_slots").is_empty());

    // The sub-ballot remainder moved, which changes no whole ballot.
    set_bundle_note_total(&db.conn(), WALLET_ID, 1, Some(40 * crate::BALLOT_DIVISOR));
    commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(9),
    )
    .expect("the plan previews as confirmed");
}

/// A bundle without stored delegation setup has no known weight, so planning
/// stops and names it.
#[test]
fn planning_needs_every_bundles_stored_weight() {
    let db = answered_db_with_bundle_weights(&[60, 40]);
    set_bundle_note_total(&db.conn(), WALLET_ID, 1, None);
    let refusal = preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard);
    assert_eq!(
        refusal.unwrap_err(),
        ProxyDelegationError::other(
            "bundle 1 has no stored delegation setup, so its weight is unknown"
        )
    );
}

/// Runs `sql` against the fixture round with CHECK enforcement lifted: only
/// the rows' kind and state matter to the commit, so they stand in for the
/// lifecycle without the hashes and positions a real row carries.
fn record_round_fact(db: &crate::storage::VotingDb, sql: &str) {
    let conn = db.conn();
    conn.execute_batch("PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    conn.execute(sql, rusqlite::params![ROUND_ID, WALLET_ID])
        .unwrap();
    conn.execute_batch("PRAGMA ignore_check_constraints = OFF;")
        .unwrap();
}

/// A vote of bundle 1 for proposal 1, storing `values` in `columns` beside
/// the required ones; both start with a comma when given.
fn vote_on_bundle_1(columns: &str, values: &str) -> String {
    format!(
        "INSERT INTO votes (round_id, wallet_id, bundle_index, proposal_id, choice, commitment,
                            created_at{columns})
         VALUES (?1, ?2, 1, 1, 0, zeroblob(32), 1{values})"
    )
}

/// A lifecycle row of `kind` in `state` for bundle 1.
fn lifecycle_row_on_bundle_1(kind: &str, proposal: &str, state: &str) -> String {
    format!(
        "INSERT INTO chain_submissions
             (identity_key, round_id, wallet_id, network, bundle_index, kind, proposal_id,
              generation_digest, state, committed_post_reservations, created_at, updated_at)
         VALUES (randomblob(32), ?1, ?2, 'testnet', 1, '{kind}', {proposal}, zeroblob(32),
                 '{state}', 1, 1, 1)"
    )
}

/// The commit re-reads every bundle inside its transaction and refuses one
/// whose batch could never be proved, since every batch waits for every
/// bundle's proof: a vote may have spent its VAN or reduced its proposal
/// authority, or its registration can never admit a batch. The preview came
/// first, so only the commit's own reads see it.
#[test]
fn a_commit_refuses_a_bundle_whose_batch_could_never_be_proved() {
    let vote_may_have_spent = [
        vote_on_bundle_1(", tx_hash", ", 'ab'"),
        vote_on_bundle_1(", vc_tree_position", ", 9"),
        lifecycle_row_on_bundle_1("vote", "1", "recovering"),
        lifecycle_row_on_bundle_1("vote", "1", "submitted_without_hash"),
    ];
    let registration_unusable = [
        lifecycle_row_on_bundle_1("delegation", "NULL", "rejected"),
        lifecycle_row_on_bundle_1("delegation", "NULL", "submitted_without_hash"),
    ];
    for (sql, expect_vote) in vote_may_have_spent
        .iter()
        .map(|sql| (sql, true))
        .chain(registration_unusable.iter().map(|sql| (sql, false)))
    {
        let db = answered_db_with_bundle_weights(&[60, 40]);
        let plan =
            preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard).unwrap();
        record_round_fact(&db, sql);

        let refused = commit_allocation(
            &db,
            ROUND_ID,
            &two_delegates(),
            DcShareLayout::Standard,
            &ProxyAllocationPreview::from(&plan),
            &FIXTURE_ROSTER,
            &HOTKEY_SECRET,
            &mut seeded_rng(8),
        );

        let expected = if expect_vote {
            already_voted(1)
        } else {
            ProxyDelegationError::new(
                ProxyDelegationErrorKind::RegistrationUnusable,
                "bundle 1's registration cannot carry or fund a proxy batch",
            )
        };
        assert_eq!(refused.unwrap_err(), expected, "{sql}");
        assert!(dump_table(&db, "proxy_slots").is_empty(), "{sql}");
    }

    // An undispatched vote without a saved share plan spent nothing: the
    // commit holds its bundle instead.
    let db = answered_db_with_bundle_weights(&[60, 40]);
    let plan =
        preview_allocation(&db, ROUND_ID, &two_delegates(), DcShareLayout::Standard).unwrap();
    record_round_fact(&db, &vote_on_bundle_1("", ""));
    commit_allocation(
        &db,
        ROUND_ID,
        &two_delegates(),
        DcShareLayout::Standard,
        &ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &HOTKEY_SECRET,
        &mut seeded_rng(8),
    )
    .unwrap();
}
