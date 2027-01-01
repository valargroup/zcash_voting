//! The receiving key a delegation bundle's notes must share.
use super::fixtures::*;
use super::*;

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
fn notes_of_different_accounts_are_refused() {
    let (viewing_key, _) = test_viewing_key(&NETWORK);
    let (other_viewing_key, _) = another_accounts_viewing_key();
    let notes = [
        note_received_at(&viewing_key),
        note_received_at(&other_viewing_key),
    ];

    let error = shared_receiving_key(&notes, &NETWORK).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("note[1] has a different receiving key than note[0]"),
        "{error}"
    );
}

/// The account's original and switched keys share its signing and nullifier
/// keys, so only their viewing randomness tells the two receivers apart.
#[cfg(feature = "zakura")]
#[test]
fn original_and_switched_notes_of_one_account_are_refused() {
    let (original_viewing_key, original) = test_viewing_key(&NETWORK);
    let notes = [
        note_received_at(&switched_viewing_key(&original)),
        note_received_at(&original_viewing_key),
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
