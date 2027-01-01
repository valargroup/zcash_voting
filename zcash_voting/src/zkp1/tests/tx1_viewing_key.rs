//! The TX1 viewing key that proving requires, checked before any note is
//! rebuilt or any proving key is generated.
use super::fixtures::*;
use super::*;

/// Proves one voting note received at `note_viewing_key` for a TX1 that
/// spends from `tx1_fvk_bytes`. Every other input is a placeholder whose
/// contents proving only reads after both viewing keys are accepted.
fn prove_with_tx1_key(note_viewing_key: &str, tx1_fvk_bytes: &[u8]) -> VotingError {
    let zero = pallas::Base::from(0u64);
    let reporter = TestReporter {
        count: Arc::new(AtomicU32::new(0)),
    };
    build_and_prove_delegation(
        &[note_received_at(note_viewing_key)],
        tx1_fvk_bytes,
        &[0u8; 43],
        &[0u8; 32],
        &[0u8; 32],
        &[0u8; 32],
        &[WitnessData {
            note_commitment: vec![0; 32],
            position: 0,
            root: vec![0; 32],
            auth_path: Vec::new(),
        }],
        &[ImtProofData {
            root: zero,
            nf_bounds: [zero; 3],
            leaf_pos: 0,
            path: std::array::from_fn(|_| zero),
        }],
        &[],
        NETWORK,
        &reporter,
        None,
    )
    .expect_err("placeholder inputs cannot produce a proof")
}

#[test]
fn a_key_of_the_wrong_length_is_refused() {
    let (note_viewing_key, _) = test_viewing_key(&NETWORK);

    let error = prove_with_tx1_key(&note_viewing_key, &[0u8; 95]);

    assert!(
        error
            .to_string()
            .contains("TX1 viewing key must be 96 bytes, got 95"),
        "{error}"
    );
}

#[test]
fn bytes_that_are_not_a_viewing_key_are_refused() {
    let (note_viewing_key, _) = test_viewing_key(&NETWORK);

    let error = prove_with_tx1_key(&note_viewing_key, &[0xff; 96]);

    assert!(
        error
            .to_string()
            .contains("TX1 viewing key is not a valid Orchard full viewing key"),
        "{error}"
    );
}

/// The argument is what proving uses for TX1: a key of another account is
/// refused even though the voting note's own key is valid.
#[test]
fn a_key_of_another_account_is_refused() {
    let (note_viewing_key, _) = test_viewing_key(&NETWORK);
    let (_, other_account) = another_accounts_viewing_key();

    let error = prove_with_tx1_key(&note_viewing_key, &other_account.to_bytes());

    assert!(
        error
            .to_string()
            .contains("TX1 and voting notes must share ak and nk"),
        "{error}"
    );
}

/// Proving read past both key checks: it stopped at the placeholder hotkey
/// address, the first input it reads once the viewing keys are accepted.
fn assert_stopped_at_the_hotkey_address(error: &VotingError) {
    assert!(
        error.to_string().contains("invalid hotkey address bytes"),
        "{error}"
    );
}

#[test]
fn the_accounts_own_key_passes_the_key_checks() {
    let (note_viewing_key, account) = test_viewing_key(&NETWORK);

    let error = prove_with_tx1_key(&note_viewing_key, &account.to_bytes());

    assert_stopped_at_the_hotkey_address(&error);
}

/// A note received at the account's switched key proves with a TX1 that
/// spends from the original receiver: the two keys share `ak` and `nk` and
/// differ only in their viewing randomness.
#[cfg(feature = "zakura")]
#[test]
fn the_original_key_is_accepted_for_notes_at_the_switched_key() {
    let (_, original) = test_viewing_key(&NETWORK);

    let error = prove_with_tx1_key(&switched_viewing_key(&original), &original.to_bytes());

    assert_stopped_at_the_hotkey_address(&error);
}
