use super::fixtures::{assert_no_secret, open, save, spending_key, TestFolder, Voter};
use crate::{
    bonsai::{delegation::MAX_BALLOTS, prepare_delegation, BonsaiDelegationError},
    storage::VotingDb,
    types::{Network, VotingHotkey},
};

/// Stored blinding, van, weight in zatoshis and transaction ID.
fn stored(db: &VotingDb) -> (Vec<u8>, Vec<u8>, u64, String) {
    db.conn()
        .query_row(
            "SELECT van_comm_rand, gov_comm, total_note_value, delegation_tx_hash
             FROM bundles",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
}

#[test]
fn a_saved_delegation_survives_reopening_the_database() {
    let folder = TestFolder::new();
    let path = folder.path().join("voting.sqlite");
    let path = path.to_str().unwrap();
    let voter = Voter::new();
    let request = voter.request();
    let transaction = save(&open(path), &request, 1).unwrap();

    let reopened = open(path);
    let (_, van, zatoshis, id) = stored(&reopened);
    assert_eq!(van, transaction.van);
    assert_eq!(zatoshis, 67 * 12_500_000);
    assert_eq!(id, transaction.id());
    assert_eq!(
        prepare_delegation(&reopened, &request, None).unwrap(),
        transaction
    );
}

#[test]
fn the_first_kept_transaction_wins() {
    let voter = Voter::new();
    let db = open(":memory:");
    let request = voter.request();
    let first = save(&db, &request, 1).unwrap();
    let before = stored(&db);
    assert_eq!(save(&db, &request, 2).unwrap(), first);
    assert_eq!(stored(&db), before);
}

#[test]
fn a_round_holds_one_delegation() {
    let voter = Voter::new();
    let db = open(":memory:");
    save(&db, &voter.request(), 1).unwrap();
    let before = stored(&db);
    let mut other_hotkey = Voter::new();
    other_hotkey.voting_hotkey =
        VotingHotkey::from_stored_secret(&[8; 64], Network::Regtest).unwrap();
    assert!(matches!(
        prepare_delegation(&db, &other_hotkey.request(), None),
        Err(BonsaiDelegationError::AlreadySaved)
    ));
    assert_eq!(stored(&db), before);
}

#[test]
fn an_ineligible_address_or_wrong_round_is_refused_before_proving() {
    let db = open(":memory:");
    let unlisted = Voter::in_round(&[(spending_key(50).commitment(), 67)], 10);
    assert!(matches!(
        prepare_delegation(&db, &unlisted.request(), None),
        Err(BonsaiDelegationError::NotEligible)
    ));
    let mut mixed_rounds = Voter::new();
    mixed_rounds.address_list =
        Voter::in_round(&[(spending_key(1).commitment(), 67)], 10).address_list;
    assert!(matches!(
        prepare_delegation(&db, &mixed_rounds.request(), None),
        Err(BonsaiDelegationError::WrongRoundList)
    ));
}

#[test]
fn a_balance_the_database_cannot_record_is_refused_before_proving() {
    let voter = |ballots| Voter::in_round(&[(spending_key(1).commitment(), ballots)], 10);
    save(&open(":memory:"), &voter(MAX_BALLOTS).request(), 1).unwrap();
    let db = open(":memory:");
    assert!(matches!(
        prepare_delegation(&db, &voter(MAX_BALLOTS + 1).request(), None),
        Err(BonsaiDelegationError::BalanceTooLarge)
    ));
}

#[test]
fn the_hotkey_and_bonsai_key_alone_rebuild_the_van() {
    let lost = open(":memory:");
    let transaction = save(&lost, &Voter::new().request(), 1).unwrap();
    let (blinding, ..) = stored(&lost);
    drop(lost);

    let empty = open(":memory:");
    let rebuilt = save(&empty, &Voter::new().request(), 2).unwrap();
    assert_eq!(rebuilt.van, transaction.van);
    assert_eq!(stored(&empty).0, blinding);
}

#[test]
#[ignore = "makes real proofs; run in release"]
fn a_real_delegation_is_proved_once_and_holds_no_secret() {
    let folder = TestFolder::new();
    let path = folder.path().join("voting.sqlite");
    let db = open(path.to_str().unwrap());
    let voter = Voter::new();
    let request = voter.request();
    let first = prepare_delegation(&db, &request, None).unwrap();
    assert_eq!(prepare_delegation(&db, &request, None).unwrap(), first);
    let elsewhere = prepare_delegation(&open(":memory:"), &request, None).unwrap();
    assert_ne!(first.id(), elsewhere.id());
    assert_eq!(
        (first.nullifier, first.van),
        (elsewhere.nullifier, elsewhere.van)
    );
    drop(db);
    assert_no_secret(folder.path());
}
