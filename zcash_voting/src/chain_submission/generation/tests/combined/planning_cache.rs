//! A cached plan must agree with durable recovery after every transition.
use super::{client_over, fixture, Transport, ROUND};
use crate::{
    chain_submission::{ChainRecoveryMode, ChainSubmissionControl, ChainSubmissionResult},
    round::VotingDb,
    round_planning::{load_round_snapshot, plan_from_snapshot, plan_round},
    session::RoundPlan,
    types::VotingError,
};
use std::sync::{Arc, Mutex};

const ROSTER: &[u32] = &[1, 2];

fn fresh(db: &VotingDb) -> Result<RoundPlan, VotingError> {
    db.read_transaction("uncached plan", |tx| {
        let snapshot = load_round_snapshot(tx, "wallet-1", ROUND)?;
        plan_from_snapshot(&snapshot, ROSTER)
    })
}

fn checked_plan(db: &VotingDb) -> RoundPlan {
    assert!(db.planning_cache().is_some());
    let plan = plan_round(db, ROUND, ROSTER).unwrap();
    assert_eq!(plan, fresh(db).unwrap());
    assert_eq!(plan, plan_round(db, ROUND, ROSTER).unwrap());
    plan
}

fn reopen(path: &str) -> Arc<VotingDb> {
    let db = VotingDb::open(path).unwrap();
    db.set_wallet_id("wallet-1");
    Arc::new(db)
}

#[tokio::test]
async fn planning_cache_matches_reopened_votes_and_partial_share_delivery() {
    let (db, request) = fixture(2);
    let transport = Arc::new(Transport {
        request: request.clone(),
        calls: Mutex::new(Vec::new()),
    });
    let control = ChainSubmissionControl::new(1);
    let pending = client_over(&db, transport.clone())
        .advance_delegate_and_vote_batch(request.clone(), ChainRecoveryMode::StatusOnly, &control)
        .await
        .unwrap();
    assert!(matches!(pending, ChainSubmissionResult::Pending(_)));
    let before = checked_plan(&db);
    let path = std::env::temp_dir().join(format!("plan-{}.sqlite", rand::random::<u64>()));
    let path = path.to_str().unwrap();
    db.conn().execute("VACUUM INTO ?1", [path]).unwrap();
    drop(db);
    let db = reopen(path);
    assert_eq!(checked_plan(&db), before);
    let confirmed = client_over(&db, transport)
        .advance_delegate_and_vote_batch(request, ChainRecoveryMode::StatusOnly, &control)
        .await
        .unwrap();
    assert!(matches!(confirmed, ChainSubmissionResult::Confirmed(_)));
    let cast = checked_plan(&db);
    assert_eq!(cast.share_delivery.total_shares, 2);
    assert_eq!(cast.share_delivery.accepted_shares, 0);
    crate::storage::queries::record_share_delegation(
        &db.conn(),
        ROUND,
        "wallet-1",
        0,
        1,
        0,
        &["https://helper.example".into()],
        &[],
        2,
        &[0; 32],
        0,
    )
    .unwrap();
    let partial = checked_plan(&db);
    assert_eq!(partial.share_delivery.accepted_shares, 1);
    assert_eq!(partial.share_delivery.fully_replicated_shares, 0);
    db.conn()
        .execute_batch("BEGIN; DELETE FROM share_delegations; ROLLBACK;")
        .unwrap();
    assert_eq!(checked_plan(&db), partial);
    drop(db);
    let db = reopen(path);
    assert_eq!(checked_plan(&db), partial);
    let writer = reopen(path);
    writer
        .conn()
        .execute("UPDATE share_delegations SET confirmed=1", [])
        .unwrap();
    assert_eq!(checked_plan(&db).share_delivery.confirmed_shares, 1);
    db.conn()
        .execute("DELETE FROM share_delegations", [])
        .unwrap();
    assert_eq!(checked_plan(&db), cast);
    // The cached generation must never mask damaged authorization or vote bytes.
    for (table, column) in [("proofs", "proof"), ("votes", "commitment_bundle_json")] {
        let sql = format!("UPDATE {table} SET {column}='invalid'");
        let original: rusqlite::types::Value = db
            .conn()
            .query_row(
                &format!("SELECT {column} FROM {table} LIMIT 1"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        db.conn()
            .execute(
                &format!("{sql} WHERE rowid=(SELECT rowid FROM {table} LIMIT 1)"),
                [],
            )
            .unwrap();
        assert_eq!(
            plan_round(&db, ROUND, ROSTER).unwrap_err().to_string(),
            fresh(&db).unwrap_err().to_string()
        );
        db.conn()
            .execute(
                &format!("UPDATE {table} SET {column}=?1 WHERE {column}='invalid'"),
                [original],
            )
            .unwrap();
        assert_eq!(checked_plan(&db), cast);
    }
    drop(writer);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn planning_cache_setup_failure_still_returns_the_durable_plan() {
    let (db, _) = fixture(2);
    db.conn()
        .execute_batch("CREATE TEMP TABLE plan_revision (occupied INTEGER)")
        .unwrap();
    assert!(db.planning_cache().is_none());
    assert_eq!(plan_round(&db, ROUND, ROSTER).unwrap(), fresh(&db).unwrap());
}
