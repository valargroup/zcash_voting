//! Count the actual loader calls rather than inferring reuse from timings.
use std::{cell::RefCell, sync::Arc};

use super::super::{
    cache::{Cache, Shares, Votes},
    snapshot::ShareFacts,
};
use crate::{round::VotingDb, types::VotingError};

fn share() -> ShareFacts {
    ShareFacts {
        accepted: false,
        accepted_count: 0,
        target_count: 1,
        outcome_unknown: true,
        confirmed: false,
        created_at: 1,
    }
}

#[test]
fn cache_replaces_only_changed_ranges_and_preserves_outstanding_snapshots() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = db.planning_cache().unwrap().lock().unwrap();
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let vote_reads = RefCell::new(Vec::new());
    let share_reads = RefCell::new(Vec::new());
    let mut read = |wallet: &str, round: &str| {
        cache
            .refresh(
                &tx,
                wallet,
                round,
                |bundle| {
                    vote_reads.borrow_mut().push(bundle);
                    Ok(Votes::new())
                },
                |bundle| {
                    share_reads.borrow_mut().push(bundle);
                    if bundle.is_some() {
                        return Ok(Shares::new());
                    }
                    Ok(Shares::from([
                        ((0, 0, 0), share()),
                        ((1, 0, 0), share()),
                        ((1, u32::MAX, u32::MAX), share()),
                        ((2, 1, 0), share()),
                    ]))
                },
            )
            .unwrap()
    };
    let first = read("a", "r");
    let same = read("a", "r");
    assert!(Arc::ptr_eq(&first.0, &same.0));
    assert!(Arc::ptr_eq(&first.1, &same.1));
    assert_eq!(vote_reads.take(), [None]);
    assert_eq!(share_reads.take(), [None]);
    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (1,0,1),(2,1,0)")
        .unwrap();
    let changed = read("a", "r");
    assert_eq!(vote_reads.take(), [Some(2)]);
    assert_eq!(share_reads.take(), [Some(1)]);
    assert_eq!(first.1.len(), 4);
    assert_eq!(
        changed.1.keys().copied().collect::<Vec<_>>(),
        [(0, 0, 0), (2, 1, 0)]
    );
    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (0,0,1); UPDATE temp.plan_revision SET shares=shares+1 WHERE bundle=2").unwrap();
    read("a", "r");
    assert_eq!(share_reads.take(), [None]);
    assert!(vote_reads.take().is_empty());
    read("b", "r");
    read("b", "other");
    assert_eq!(vote_reads.take(), [None, None]);
    assert_eq!(share_reads.take(), [None, None]);
}

#[test]
fn cache_discards_partial_refresh_after_a_loader_error() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = Cache::default();
    assert!(db.planning_cache().is_some());
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    cache
        .refresh(&tx, "a", "r", |_| Ok(Votes::new()), |_| Ok(Shares::new()))
        .unwrap();
    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (1,1,1)")
        .unwrap();
    let failed = cache.refresh(
        &tx,
        "a",
        "r",
        |bundle| {
            assert_eq!(bundle, Some(1));
            Ok(Votes::new())
        },
        |_| {
            Err(VotingError::Internal {
                message: "share read failed".into(),
            })
        },
    );
    assert!(failed.is_err());
    let reads = RefCell::new(Vec::new());
    cache
        .refresh(
            &tx,
            "a",
            "r",
            |bundle| {
                reads.borrow_mut().push(bundle);
                Ok(Votes::new())
            },
            |bundle| {
                reads.borrow_mut().push(bundle);
                Ok(Shares::new())
            },
        )
        .unwrap();
    assert_eq!(reads.take(), [None, None]);
}

#[test]
fn cache_install_failure_rolls_back_every_temporary_object() {
    let db = VotingDb::open_in_memory().unwrap();
    db.conn().execute_batch("CREATE TEMP TRIGGER plan_proofs_UPDATE AFTER UPDATE ON main.proofs BEGIN SELECT 1; END;").unwrap();
    assert!(db.planning_cache().is_none());
    let count: i64 = db
        .conn()
        .query_row(
            "SELECT count(*) FROM sqlite_temp_master WHERE name LIKE 'plan_%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}
