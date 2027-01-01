//! Voting notes and viewing keys shared by the zkp1 key-validation tests.
use super::*;

pub(super) const NETWORK: Network = Network::Regtest;

/// A voting note that carries only the identity the key checks read: the
/// viewing key it was received at.
pub(super) fn note_received_at(viewing_key: &str) -> NoteInfo {
    NoteInfo {
        commitment: vec![1; 32],
        nullifier: vec![2; 32],
        value: 13_000_000,
        position: 0,
        diversifier: vec![0; 11],
        rho: vec![0; 32],
        rseed: vec![0; 32],
        scope: 0,
        is_switched: false,
        ufvk_str: viewing_key.to_string(),
    }
}

/// The encoded and decoded viewing key of an account unrelated to
/// [`test_viewing_key`]'s: its signing and nullifier keys differ too.
pub(super) fn another_accounts_viewing_key() -> (String, FullViewingKey) {
    use voting_crypto_deps::zip32::AccountId;
    use zcash_keys::keys::UnifiedSpendingKey;

    let spending_key =
        UnifiedSpendingKey::from_seed(&NETWORK, &[0x43; 64], AccountId::try_from(0u32).unwrap())
            .unwrap();
    let viewing_key = spending_key.to_unified_full_viewing_key();
    (
        crate::backend::encode_full_viewing_key(&viewing_key, &NETWORK).unwrap(),
        crate::backend::proof_viewing_key(viewing_key.orchard().unwrap()).unwrap(),
    )
}

/// The encoded switched key of `original`'s account: the same signing and
/// nullifier keys with its own viewing randomness. Only the Zakura wallet
/// produces such keys.
#[cfg(feature = "zakura")]
pub(super) fn switched_viewing_key(original: &FullViewingKey) -> String {
    use zcash_address::unified::{Encoding as _, Fvk, Revision, Ufvk, Uitem};

    let mut switched = original.to_bytes();
    switched[64..].copy_from_slice(&[7; 32]);
    let encoded =
        Ufvk::try_from_items(Revision::R0, vec![Uitem::Data(Fvk::Orchard(switched))]).unwrap();
    let viewing_key =
        crate::backend::zcash_keys::keys::UnifiedFullViewingKey::parse(&encoded).unwrap();
    crate::backend::encode_full_viewing_key(&viewing_key, &NETWORK).unwrap()
}
