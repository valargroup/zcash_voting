//! The round hotkey's proxy key is the shared crate's `hrk` under the
//! client's network mapping (contract §11.1). `zcash_vote_delegate` checks
//! the derivation itself against the `dc_secrets` vectors.

use zcash_vote_delegate::{hotkey_round_key, ZcashNetwork};

use crate::{proxy::proxy_round_key, types::Network};

/// Each client network keys `hrk` as its contract network.
#[test]
fn each_network_keys_hrk_as_its_contract_network() {
    let (hotkey_secret, round_id) = ([7; 32], [8; 32]);
    for (network, contract_network) in [
        (Network::Mainnet, ZcashNetwork::Mainnet),
        (Network::Testnet, ZcashNetwork::Testnet),
        (Network::Regtest, ZcashNetwork::Regtest),
    ] {
        assert_eq!(
            *proxy_round_key(&hotkey_secret, network, &round_id),
            hotkey_round_key(&hotkey_secret, contract_network, &round_id),
            "{network:?}"
        );
    }
}
