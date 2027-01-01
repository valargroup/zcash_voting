//! Ordered voting receivers shared by signing, PIR and proof construction.
use super::fixtures::*;
use super::*;

#[test]
fn notes_at_one_key_share_it() {
    let (viewing_key, expected) = test_viewing_key(&NETWORK);
    let notes = [
        note_received_at(&viewing_key),
        note_received_at(&viewing_key),
    ];

    let receivers = note_receivers(&notes, &NETWORK).unwrap();
    plan_receivers(&receivers, Some(&expected)).unwrap();
    assert!(receivers
        .iter()
        .all(|(key, _)| key.to_bytes() == expected.to_bytes()));
}

#[test]
fn notes_of_different_accounts_are_refused() {
    let (viewing_key, _) = test_viewing_key(&NETWORK);
    let (other_viewing_key, _) = another_accounts_viewing_key();
    let notes = [
        note_received_at(&viewing_key),
        note_received_at(&other_viewing_key),
    ];

    let receivers = note_receivers(&notes, &NETWORK).unwrap();
    let error = plan_receivers(&receivers, None).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("TX1 and voting notes must share ak and nk"),
        "{error}"
    );
}

/// The account's original and switched keys share its signing and nullifier
/// keys, so only their viewing randomness tells the two receivers apart.
#[cfg(feature = "zakura")]
#[test]
fn original_and_switched_fit_until_a_third_receiver_is_added() {
    let (original_viewing_key, original) = test_viewing_key(&NETWORK);
    let notes = [
        note_received_at(&switched_viewing_key(&original)),
        note_received_at(&original_viewing_key),
    ];

    let mut receivers = note_receivers(&notes, &NETWORK).unwrap();
    plan_receivers(&receivers, Some(&original)).unwrap();
    receivers.push((original.clone(), Scope::Internal));
    for signer in [None, Some(&original)] {
        let error = plan_receivers(&receivers, signer).unwrap_err();
        assert!(
            error.to_string().contains("more than two voting receivers"),
            "{error}"
        );
    }
}

#[test]
fn invalid_note_scope_is_refused_before_signing() {
    let (viewing_key, _) = test_viewing_key(&NETWORK);
    let mut note = note_received_at(&viewing_key);
    note.scope = 2;
    let error = note_receivers(&[note], &NETWORK).unwrap_err();
    assert!(
        error.to_string().contains("unexpected scope code"),
        "{error}"
    );
}

#[test]
fn an_empty_bundle_is_refused() {
    let error = plan_receivers(&[], None).unwrap_err();

    assert!(
        error.to_string().contains("at least one voting note"),
        "{error}"
    );
}
