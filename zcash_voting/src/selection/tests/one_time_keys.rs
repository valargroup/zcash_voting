//! Notes received at one-time keys stay out of delegation.
use super::{
    tests::{account_internal_id, insert_note, insert_voting_note, setup_test_account, switched},
    *,
};
use rusqlite::{params, Connection};
use voting_crypto_deps::zip32::Scope;
use zcash_client_sqlite::{
    util::SystemClock,
    wallet::one_time_ivk::{KeyId, Purpose},
};

#[test]
fn select_snapshot_note_infos_skips_notes_received_at_one_time_keys() {
    let network = crate::Network::Regtest;
    let snapshot_height = u64::from(crate::types::REGTEST_NU6_3_ACTIVATION_HEIGHT);
    let divisor = crate::governance::BALLOT_DIVISOR;
    let mut conn = Connection::open_in_memory().unwrap();
    let (account_uuid, orchard_fvk) = setup_test_account(&mut conn, network);
    let account_ref = account_internal_id(&conn, &account_uuid);

    let key = switched::register_key(&mut conn, network, account_uuid, &orchard_fvk);
    insert_voting_note(&conn, account_ref, &key, 1, 8, divisor, 4);
    // A one-time key receives only at its external index 0, so tag 0.
    let one_time_fvk = KeyId::new(Purpose::Receive, 3)
        .derive(&orchard_fvk)
        .unwrap();
    let note_id = insert_note(
        &conn,
        account_ref,
        &one_time_fvk,
        0,
        8,
        divisor,
        9,
        orchard::ValuePool::Ironwood,
    );
    conn.execute(
        "INSERT INTO ironwood_one_time_keys (account_id, purpose, key_index, receiver)
         VALUES (?1, 1, ?2, ?3)",
        params![
            account_ref,
            3u64.to_be_bytes(),
            one_time_fvk
                .address_at(0u32, Scope::External)
                .to_raw_address_bytes(),
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE ironwood_received_notes SET one_time_key_id = ?1 WHERE id = ?2",
        params![conn.last_insert_rowid(), note_id],
    )
    .unwrap();

    let db = WalletDb::from_connection(
        &conn,
        FixtureParams(network),
        SystemClock,
        voting_crypto_deps::rand::rngs::OsRng,
    );
    let notes = select_snapshot_note_infos(
        &db,
        &account_uuid.expose_uuid().to_string(),
        snapshot_height,
    )
    .unwrap();

    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].position, 4);
}
