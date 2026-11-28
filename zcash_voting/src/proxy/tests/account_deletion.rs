//! Account deletion removes that account's proxy allocations, and round
//! deletion removes the round's.

use super::fixtures::{
    add_round, answer_roster, db_with_bundle_weights, dump_table, request, seeded_rng,
    FIXTURE_ROSTER, ROUND_ID, WALLET_ID,
};
use crate::{
    proxy::{commit_allocation, load_allocation, preview_allocation, DcShareLayout},
    storage::VotingDb,
};

/// A second account sharing the database.
const OTHER_WALLET_ID: &str = "proxy-other-wallet";

/// The proxy tables that hold an allocation.
const PROXY_TABLES: [&str; 2] = ["proxy_allocations", "proxy_slots"];

/// Commits a one-delegate allocation for `db`'s wallet.
fn commit_one_delegate(db: &VotingDb, wallet_id: &str) {
    let request = request(&[(17, 6_000)]);
    answer_roster(db, wallet_id);
    let plan = preview_allocation(db, ROUND_ID, &request, DcShareLayout::Standard).unwrap();
    commit_allocation(
        db,
        ROUND_ID,
        &request,
        DcShareLayout::Standard,
        &crate::wire::ProxyAllocationPreview::from(&plan),
        &FIXTURE_ROSTER,
        &mut seeded_rng(11),
    )
    .unwrap();
}

/// The number of `table`'s rows that belong to `wallet_id`.
fn rows_for(db: &VotingDb, table: &str, wallet_id: &str) -> i64 {
    db.conn()
        .query_row(
            &format!("SELECT count(*) FROM {table} WHERE wallet_id = ?1"),
            [wallet_id],
            |row| row.get(0),
        )
        .unwrap()
}

/// Account deletion empties the allocation tables for that account and
/// leaves another account's rows alone.
#[test]
fn deleting_an_account_removes_its_rows_from_every_proxy_table() {
    let db = db_with_bundle_weights(&[60, 40]);
    commit_one_delegate(&db, WALLET_ID);
    let other = db.scoped(OTHER_WALLET_ID).unwrap();
    add_round(&other, OTHER_WALLET_ID, &[30]);
    commit_one_delegate(&other, OTHER_WALLET_ID);
    for table in PROXY_TABLES {
        assert!(rows_for(&db, table, WALLET_ID) > 0, "{table}");
    }

    db.clear_wallet_state().unwrap();

    for table in PROXY_TABLES {
        assert_eq!(rows_for(&db, table, WALLET_ID), 0, "{table}");
        assert!(
            rows_for(&db, table, OTHER_WALLET_ID) > 0,
            "{table}: another account keeps its rows"
        );
    }
    assert_eq!(load_allocation(&db, ROUND_ID).unwrap(), None);
    assert!(load_allocation(&other, ROUND_ID).unwrap().is_some());
}

/// Round deletion cascades to the allocation and its slots.
#[test]
fn deleting_a_round_removes_its_allocation() {
    let db = db_with_bundle_weights(&[60, 40]);
    commit_one_delegate(&db, WALLET_ID);

    db.clear_round(ROUND_ID).unwrap();

    for table in PROXY_TABLES {
        assert!(dump_table(&db, table).is_empty(), "{table}");
    }
}
