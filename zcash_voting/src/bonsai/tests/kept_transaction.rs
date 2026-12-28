use super::fixtures::{open, save, unproved, TestFolder, Voter};
use std::sync::Arc;

use crate::{
    bonsai::{
        kept_transaction::{has_delegation, keep_transaction, load_transaction},
        BonsaiDelegationError,
    },
    types::{Network, VotingHotkey},
    ChainAdvancePolicy, ChainSubmissionClientConfig, HelperClient, HelperHealth, HyperTransport,
    RoundExecutor, RoundHostContext,
};

#[test]
fn a_kept_transaction_survives_a_schema_upgrade() {
    let folder = TestFolder::new();
    let path = folder.path().join("voting.sqlite");
    let path = path.to_str().unwrap();
    let voter = Voter::new();
    let db = open(path);
    let transaction = save(&db, &voter.request(), 1).unwrap();
    db.conn()
        .execute_batch(
            "ALTER TABLE proofs DROP COLUMN circuit_key_fingerprint;
             PRAGMA user_version = 24;",
        )
        .unwrap();
    drop(db);

    let upgraded = open(path);
    let version: u32 = upgraded
        .conn()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert!(version > 24);
    assert_eq!(
        load_transaction(&upgraded, &voter.round.vote_round_id).unwrap(),
        Some(transaction)
    );
}

#[test]
fn a_round_can_be_deleted_only_before_its_delegation_is_saved() {
    let voter = Voter::new();
    let request = voter.request();
    let round_id = &voter.round.vote_round_id;
    let db = open(":memory:");
    keep_transaction(
        &db,
        Network::Regtest,
        &voter.round,
        &unproved(&request, 1),
        None,
    )
    .unwrap();
    db.clear_round(round_id).unwrap();
    assert_eq!(load_transaction(&db, round_id).unwrap(), None);

    let transaction = save(&db, &request, 2).unwrap();
    assert!(db.clear_round(round_id).is_err());
    assert_eq!(load_transaction(&db, round_id).unwrap(), Some(transaction));
}

#[test]
fn wallets_in_one_database_keep_their_own_transactions() {
    let voter = Voter::new();
    let db = open(":memory:");
    let first = save(&db, &voter.request(), 1).unwrap();
    assert!(has_delegation(&db, &voter.round.vote_round_id).unwrap());
    db.set_wallet_id("another-wallet");
    assert!(!has_delegation(&db, &voter.round.vote_round_id).unwrap());
    assert_eq!(
        load_transaction(&db, &voter.round.vote_round_id).unwrap(),
        None
    );
    let mut other_hotkey = Voter::new();
    other_hotkey.voting_hotkey =
        VotingHotkey::from_stored_secret(&[8; 64], Network::Regtest).unwrap();
    assert_ne!(save(&db, &other_hotkey.request(), 2).unwrap(), first);
}

#[test]
fn damaged_bytes_are_reported() {
    let voter = Voter::new();
    let db = open(":memory:");
    save(&db, &voter.request(), 1).unwrap();
    db.conn()
        .execute("UPDATE bonsai_delegations SET delegation_tx = X'0901'", [])
        .unwrap();
    assert!(matches!(
        load_transaction(&db, &voter.round.vote_round_id),
        Err(BonsaiDelegationError::KeptTransaction(_))
    ));
}

#[test]
fn a_last_moment_vote_keeps_all_its_shares() {
    let voter = Voter::new();
    let round_id = &voter.round.vote_round_id;
    let db = Arc::new(open(":memory:"));
    let executor = RoundExecutor::new(
        db.clone(),
        ChainSubmissionClientConfig::for_network(
            Network::Regtest,
            vec!["http://chain.invalid".to_string()],
        ),
        HelperClient::new(Arc::new(HyperTransport::new()), HelperHealth::default()),
    )
    .unwrap();
    let late = RoundHostContext {
        configured_helper_urls: Vec::new(),
        now_seconds: 90_000,
        ceremony_start_seconds: Some(0),
        vote_end_time_seconds: Some(100_000),
        vote_tree_node_urls: Vec::new(),
        delegation: None,
        chain_policy: ChainAdvancePolicy::default(),
        max_proof_concurrency: 1,
    };
    assert!(executor.casts_single_share(&late, round_id).unwrap());

    save(&db, &voter.request(), 1).unwrap();
    assert!(!executor.casts_single_share(&late, round_id).unwrap());
    assert!(executor.casts_single_share(&late, &"0".repeat(64)).unwrap());
}
