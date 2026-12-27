//! Exercise cache policy through the same scoped loaders used by the planner.
use super::fixtures::recovery_bundle;
use crate::{
    phases::{ConfirmedVoteFacts, VotePhase},
    round::VotingDb,
    round_planning::{
        cache::{Cache, Shares, Votes},
        VoteSnapshot,
    },
    types::VotingError,
};
use std::{cell::RefCell, sync::Arc};

fn confirmed() -> VoteSnapshot {
    VoteSnapshot {
        choice: 1,
        phase: VotePhase::Confirmed,
        tx_hash: Some("confirmed".into()),
        vc_tree_position: Some(7),
        confirmed: Some(ConfirmedVoteFacts {
            combined: true,
            share_indexes: vec![0, 1],
        }),
        recovery: None,
    }
}

fn pending(bundle: u32, proposal: u32) -> VoteSnapshot {
    VoteSnapshot {
        phase: VotePhase::Committed,
        tx_hash: None,
        vc_tree_position: None,
        confirmed: None,
        recovery: Some(recovery_bundle(bundle, proposal, 1)),
        ..confirmed()
    }
}

#[derive(Default)]
struct Ledger {
    votes: Votes,
    reads: RefCell<Vec<Option<u32>>>,
    shares: RefCell<Vec<Option<u32>>>,
}

impl Ledger {
    fn snapshot(&self, cache: &mut Cache, tx: &rusqlite::Transaction<'_>) -> Arc<Votes> {
        let (snapshot, _) = cache
            .refresh(
                tx,
                "wallet",
                "round",
                |bundle| {
                    self.reads.borrow_mut().push(bundle);
                    Ok(self
                        .votes
                        .iter()
                        .filter(|&(&(index, _), _)| bundle.is_none_or(|b| b == index))
                        .map(|(&key, vote)| (key, vote.clone()))
                        .collect())
                },
                |bundle| {
                    self.shares.borrow_mut().push(bundle);
                    Ok(Shares::new())
                },
            )
            .unwrap();
        assert_eq!(snapshot.len(), self.votes.len());
        for (key, vote) in &self.votes {
            assert_eq!(snapshot[key].phase, vote.phase);
            assert_eq!(snapshot[key].confirmed, vote.confirmed);
            assert_eq!(snapshot[key].choice, vote.choice);
            assert_eq!(snapshot[key].recovery.is_some(), vote.recovery.is_some());
        }
        snapshot
    }
}

#[test]
fn mixed_round_reloads_only_incomplete_bundles_even_before_the_first_local_write() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = db.planning_cache().unwrap().lock().unwrap();
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let mut ledger = Ledger::default();
    for bundle in 0..60 {
        for proposal in 1..=28 {
            ledger.votes.insert((bundle, proposal), confirmed());
        }
    }
    // One incomplete member keeps the whole bundle on the recovery path.
    ledger.votes.insert((17, 5), pending(17, 5));
    ledger.votes.insert((17, 6), pending(17, 6));
    let mut prepared = pending(59, 1);
    prepared.phase = VotePhase::Prepared;
    prepared.recovery = None;
    ledger.votes.insert((59, 1), prepared);

    let before = ledger.snapshot(&mut cache, &tx);
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [None, Some(17), Some(59)]);
    assert_eq!(ledger.shares.take(), [None]);

    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (17,1,0),(35,0,1),(59,1,0)")
        .unwrap();
    ledger.votes.insert((17, 5), confirmed());
    ledger.votes.insert((17, 6), confirmed());
    ledger.votes.remove(&(59, 1));
    let after = ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [Some(17), Some(59)]);
    assert_eq!(ledger.shares.take(), [Some(35)]);
    assert!(before[&(17, 5)].recovery.is_some());
    assert!(before.contains_key(&(59, 1)));
    assert!(Arc::ptr_eq(&after, &ledger.snapshot(&mut cache, &tx)));
    assert!(ledger.reads.take().is_empty());
    assert!(ledger.shares.take().is_empty());
}

#[test]
fn confirmed_bundle_can_reenter_recovery_without_stale_members_or_payloads() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = db.planning_cache().unwrap().lock().unwrap();
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let mut ledger = Ledger::default();
    ledger.votes.insert((0, 1), confirmed());
    ledger.votes.insert((0, 2), confirmed());
    ledger.votes.insert((1, 1), confirmed());
    let original = ledger.snapshot(&mut cache, &tx);
    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (0,1,0)")
        .unwrap();
    ledger.votes.remove(&(0, 2));
    ledger.votes.insert((0, 1), pending(0, 1));
    let active = ledger.snapshot(&mut cache, &tx);
    assert!(original.contains_key(&(0, 2)));
    assert!(original[&(0, 1)].recovery.is_none());
    assert_eq!(ledger.reads.take(), [None, Some(0)]);

    let failure = cache.refresh(
        &tx,
        "wallet",
        "round",
        |bundle| {
            assert_eq!(bundle, Some(0));
            Err(VotingError::Internal {
                message: "incomplete recovery".into(),
            })
        },
        |_| panic!("share rows have not changed"),
    );
    assert!(failure.is_err());
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [None]);
    assert_eq!(ledger.shares.take(), [None, None]);

    tx.execute_batch("UPDATE temp.plan_revision SET votes=votes+1 WHERE bundle=0")
        .unwrap();
    ledger.votes.insert((0, 1), confirmed());
    ledger.snapshot(&mut cache, &tx);
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [Some(0)]);
    assert!(active[&(0, 1)].recovery.is_some());
}

#[test]
fn round_with_no_confirmed_bundle_rereads_its_votes_in_one_pass() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = db.planning_cache().unwrap().lock().unwrap();
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let mut ledger = Ledger::default();
    for bundle in 0..3 {
        ledger.votes.insert((bundle, 1), pending(bundle, 1));
    }
    ledger.snapshot(&mut cache, &tx);
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [None, None]);
    assert_eq!(ledger.shares.take(), [None]);

    // Once a bundle is confirmed and kept, the others are read on their own.
    tx.execute_batch("INSERT INTO temp.plan_revision VALUES (0,1,0)")
        .unwrap();
    ledger.votes.insert((0, 1), confirmed());
    ledger.snapshot(&mut cache, &tx);
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [None, Some(1), Some(2)]);
    assert!(ledger.shares.take().is_empty());
}

#[test]
fn global_invalidation_forgets_unfinished_bundles_from_the_previous_snapshot() {
    let db = VotingDb::open_in_memory().unwrap();
    let mut cache = db.planning_cache().unwrap().lock().unwrap();
    let mut conn = db.conn();
    let tx = conn.transaction().unwrap();
    let mut ledger = Ledger::default();
    ledger.votes.insert((0, 1), confirmed());
    ledger.votes.insert((1, 1), pending(1, 1));
    ledger.snapshot(&mut cache, &tx);
    tx.execute_batch("UPDATE temp.plan_revision SET votes=votes+1 WHERE bundle=-1")
        .unwrap();
    ledger.votes.clear();
    ledger.votes.insert((2, 1), pending(2, 1));
    ledger.snapshot(&mut cache, &tx);
    ledger.snapshot(&mut cache, &tx);
    assert_eq!(ledger.reads.take(), [None, None, Some(2)]);
    assert_eq!(ledger.shares.take(), [None, None]);
}
