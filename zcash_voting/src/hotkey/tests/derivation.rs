//! Hotkey derivation preserves the Orchard ZIP-32 account key on both backends.

use super::super::*;
use crate::backend::zcash_protocol::consensus::NetworkConstants;

#[test]
fn seed_derived_hotkey_matches_orchard_zip32_key() {
    const SEED: [u8; VOTING_HOTKEY_STORED_SECRET_LEN] = [0x42; VOTING_HOTKEY_STORED_SECRET_LEN];
    const OTHER_ACCOUNT_INDEX: u32 = 1;

    for network in [Network::Mainnet, Network::Testnet, Network::Regtest] {
        for account_index in [VOTING_HOTKEY_ACCOUNT_INDEX, OTHER_ACCOUNT_INDEX] {
            let expected = SpendingKey::from_zip32_seed(
                &SEED,
                network.coin_type(),
                AccountId::try_from(account_index).unwrap(),
            )
            .unwrap();
            let actual = spending_key_from_hotkey_seed(&SEED, network, account_index).unwrap();
            assert_eq!(
                FullViewingKey::from(&actual).to_bytes(),
                FullViewingKey::from(&expected).to_bytes()
            );
        }
    }
}
