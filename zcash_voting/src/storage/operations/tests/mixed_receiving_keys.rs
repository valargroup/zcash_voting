//! Signing preparation for a bundle whose notes were received at different
//! viewing keys.

use super::fixtures::*;
use super::*;

/// One Ironwood note received by the account derived from `seed`, with the
/// viewing key it was received at.
fn note_received_by(seed: [u8; 32], position: u64) -> (NoteInfo, Vec<u8>) {
    use orchard::{note::NoteVersion, value::NoteValue};
    use voting_crypto_deps::zip32::{AccountId, Scope};
    use zcash_keys::keys::UnifiedSpendingKey;

    let account = AccountId::try_from(0u32).unwrap();
    let viewing_key = UnifiedSpendingKey::from_seed(&Network::Regtest, &seed, account)
        .unwrap()
        .to_unified_full_viewing_key();
    let orchard_key = viewing_key.orchard().unwrap().clone();
    let note = crate::action::test_wallet_note(
        orchard_key.address_at(0u32, Scope::External),
        NoteValue::from_raw(13_000_000 - position),
        NoteVersion::V3,
    );
    let note = NoteInfo::from_orchard_note(
        &note,
        position,
        Scope::External,
        &viewing_key,
        &Network::Regtest,
    )
    .unwrap();
    (note, orchard_key.to_bytes().to_vec())
}

fn padded_note_secrets_of(db: &VotingDb) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    queries::load_padded_note_secrets_optional(&db.conn(), ROUND_ID, W, 0).unwrap()
}

/// Padding and the proof follow one receiving key, so signing preparation
/// refuses a bundle that mixes two before it saves padding or setup for it
/// or shows anything to a signer.
#[test]
fn setup_refuses_notes_received_at_different_keys() {
    let (first_note, account_fvk_bytes) = note_received_by([0x42; 32], 7);
    let (second_note, _) = note_received_by([0x43; 32], 8);
    let notes = [first_note, second_note];
    let db = test_db();
    db.init_round(Network::Regtest, &test_params_nu6_3(), None)
        .unwrap();
    db.ensure_bundles(ROUND_ID, &notes).unwrap();
    let keys = keys_for_hotkey_byte(&account_fvk_bytes, 0x43);

    let error = db
        .build_governance_pczt(ROUND_ID, 0, &notes, &keys, nu6_3_branch_id())
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("note[1] has a different receiving key than note[0]"),
        "{error}"
    );
    assert_eq!(
        van_comm_rand_of(&db, 0),
        None,
        "no delegation setup may be saved"
    );
    assert_eq!(padded_note_secrets_of(&db), None, "no padding may be saved");
}
