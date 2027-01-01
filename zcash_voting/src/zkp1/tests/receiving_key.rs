//! The receiving key a delegation bundle's notes must share.
use super::*;

const NETWORK: Network = Network::Regtest;

fn note_received_at(viewing_key: &str) -> NoteInfo {
    NoteInfo {
        commitment: vec![1; 32],
        nullifier: vec![2; 32],
        value: 13_000_000,
        position: 0,
        diversifier: vec![0; 11],
        rho: vec![0; 32],
        rseed: vec![0; 32],
        scope: 0,
        ufvk_str: viewing_key.to_string(),
    }
}

fn another_accounts_viewing_key() -> String {
    use voting_crypto_deps::zip32::AccountId;
    use zcash_keys::keys::UnifiedSpendingKey;

    let spending_key =
        UnifiedSpendingKey::from_seed(&NETWORK, &[0x43; 64], AccountId::try_from(0u32).unwrap())
            .unwrap();
    crate::backend::encode_full_viewing_key(&spending_key.to_unified_full_viewing_key(), &NETWORK)
        .unwrap()
}

#[test]
fn notes_at_one_key_share_it() {
    let (viewing_key, expected) = test_viewing_key(&NETWORK);
    let notes = [
        note_received_at(&viewing_key),
        note_received_at(&viewing_key),
    ];

    let shared = shared_receiving_key(&notes, &NETWORK).unwrap();

    assert_eq!(shared.to_bytes(), expected.to_bytes());
}

#[test]
fn notes_at_different_keys_are_refused() {
    let (viewing_key, _) = test_viewing_key(&NETWORK);
    let notes = [
        note_received_at(&viewing_key),
        note_received_at(&another_accounts_viewing_key()),
    ];

    let error = shared_receiving_key(&notes, &NETWORK).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("note[1] has a different receiving key than note[0]"),
        "{error}"
    );
}

#[test]
fn an_empty_bundle_is_refused() {
    let error = shared_receiving_key(&[], &NETWORK).unwrap_err();

    assert!(
        error.to_string().contains("at least one voting note"),
        "{error}"
    );
}
