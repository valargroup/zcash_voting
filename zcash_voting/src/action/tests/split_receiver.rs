//! Signing requests whose voting notes use a different receiver than TX1.
use super::*;

type ProofViewingKey = voting_crypto_deps::orchard::keys::FullViewingKey;

/// A receiving key for voting notes that keeps the mock account's signing and
/// nullifier keys but has its own viewing randomness, as a switched key does.
fn switched_receiving_key() -> ProofViewingKey {
    let mut bytes: [u8; 96] = mock_fvk_bytes().try_into().unwrap();
    bytes[64..].copy_from_slice(&[7; 32]);
    ProofViewingKey::from_bytes(&bytes).unwrap()
}

fn signing_request(receiving_key: &ProofViewingKey) -> Result<GovernancePczt, VotingError> {
    build_governance_pczt(
        &[mock_note()],
        &mock_nu6_3_params(),
        VotingNetwork::Regtest,
        &mock_fvk_bytes(),
        &mock_receivers(receiving_key)?,
        &mock_hotkey_address(),
        VotingNetwork::Regtest.network_type().coin_type(),
        &MOCK_SEED_FP,
        MOCK_ACCOUNT,
        "Test Round",
        &sample_padded_note_secrets(1).unwrap(),
        None,
        false,
    )
}

/// The nullifier the account derives for the 1-zatoshi signed note when that
/// note sits at `address`.
fn signed_note_nullifier(request: &GovernancePczt, address: Address) -> Vec<u8> {
    let original = FullViewingKey::from_bytes(&mock_fvk_bytes().try_into().unwrap()).unwrap();
    let rho = Rho::from_bytes(&request.rho_signed.clone().try_into().unwrap()).unwrap();
    let rseed =
        RandomSeed::from_bytes(request.rseed_signed.clone().try_into().unwrap(), &rho).unwrap();
    let version = VotingShieldedProtocol::for_height(
        &VotingNetwork::Regtest,
        mock_nu6_3_params().snapshot_height,
    )
    .unwrap()
    .note_version();
    orchard::Note::from_parts(address, NoteValue::from_raw(1), rho, rseed, version)
        .unwrap()
        .nullifier(&original)
        .to_bytes()
        .to_vec()
}

#[test]
fn signed_note_stays_at_the_original_receiver() {
    let switched = switched_receiving_key();
    let request = signing_request(&switched).unwrap();
    let original = FullViewingKey::from_bytes(&mock_fvk_bytes().try_into().unwrap()).unwrap();
    let switched_wallet_key = FullViewingKey::from_bytes(&switched.to_bytes()).unwrap();

    assert_eq!(
        request.nf_signed,
        signed_note_nullifier(&request, original.address_at(0u32, Scope::External))
    );
    assert_ne!(
        request.nf_signed,
        signed_note_nullifier(
            &request,
            switched_wallet_key.address_at(0u32, Scope::External)
        )
    );
}

#[test]
fn padding_follows_the_voting_notes_receiver() {
    use voting_crypto_deps::orchard::note::{RandomSeed, Rho};

    let switched = switched_receiving_key();
    let request = signing_request(&switched).unwrap();
    let original = mock_receiving_key();

    assert_eq!(request.padded_note_secrets.len(), BUNDLE_NOTE_SLOTS - 1);
    for (index, (rho_bytes, rseed_bytes)) in request.padded_note_secrets.iter().enumerate() {
        let slot = 1 + index;
        let rho = Rho::from_bytes(&rho_bytes.as_slice().try_into().unwrap()).unwrap();
        let rseed =
            RandomSeed::from_bytes(rseed_bytes.as_slice().try_into().unwrap(), &rho).unwrap();
        let at_switched = synthetic_padding_note_parts(&switched, slot, rho, rseed).unwrap();
        let at_original = synthetic_padding_note_parts(&original, slot, rho, rseed).unwrap();

        assert_eq!(request.padded_cmx[index], at_switched.cmx.to_vec());
        assert_eq!(
            request.dummy_nullifiers[index],
            at_switched.nullifier.to_vec()
        );
        assert_ne!(request.padded_cmx[index], at_original.cmx.to_vec());
    }
}

#[test]
fn receiving_key_of_another_account_is_refused() {
    let other_account = ProofViewingKey::from(
        &voting_crypto_deps::orchard::keys::SpendingKey::from_bytes([0x44; 32]).unwrap(),
    );
    let error = signing_request(&other_account)
        .err()
        .expect("a receiving key with another ak and nk must be refused");
    assert!(
        error
            .to_string()
            .contains("inconsistent delegation account"),
        "{error}"
    );
}
