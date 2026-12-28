use std::collections::HashSet;

use crate::{
    types::{Network, VotingHotkey},
    van_blinding::VanBlindingKey,
};

fn blinding(secret: u8, network: Network, round: u8, commitment: u8, ballots: u64) -> [u8; 32] {
    let voting_hotkey = VotingHotkey::from_stored_secret(&[secret; 64], network).unwrap();
    *VanBlindingKey::from_hotkey(&voting_hotkey)
        .derive_bonsai(network, &[round; 32], &[commitment; 32], ballots)
        .bytes()
}

#[test]
fn blinding_is_repeatable_and_depends_on_every_input() {
    let blindings = [
        blinding(7, Network::Regtest, 1, 2, 64),
        blinding(8, Network::Regtest, 1, 2, 64),
        blinding(7, Network::Testnet, 1, 2, 64),
        blinding(7, Network::Regtest, 2, 2, 64),
        blinding(7, Network::Regtest, 1, 3, 64),
        blinding(7, Network::Regtest, 1, 2, 32),
    ];
    assert_eq!(blindings.iter().collect::<HashSet<_>>().len(), 6);
    assert_eq!(blindings[0], blinding(7, Network::Regtest, 1, 2, 64));
}

/// Changing this value would strand VANs of wallets that restore a hotkey.
#[test]
fn blinding_derivation_is_frozen() {
    assert_eq!(
        hex::encode(blinding(7, Network::Regtest, 1, 2, 64)),
        "9a053accf90a9e362b8d5564b0ad64ae9ad776d55bce163e1275031748fb2014"
    );
}
