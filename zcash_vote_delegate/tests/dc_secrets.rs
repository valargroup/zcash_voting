//! DC secret derivation from the round hotkey (§11.1).

use zcash_vote_delegate::{dc_seed, hotkey_round_key, DcSeedInputs, DcShareLayout, ZcashNetwork};

const HOTKEY_SECRET: [u8; 32] = [7; 32];
const ROUND_ID: [u8; 32] = [8; 32];

/// The hotkey, round and two VAN nullifiers the frozen cases derive from.
/// The round and nullifiers are canonical Pallas field encodings.
const FROZEN_HOTKEY: &str = "687f519357d9b0bb3c328d2c92783a2b1d00f5da825466d7867b89573ff3c57a";
const FROZEN_ROUND: &str = "cdcf9c090e198963c6104bd7a4d98876eae3be9aadb0cb3a3fa50f354a10d436";
const VAN_A: &str = "ac3c067182f9ae01f5e1df0b696da9b13a4e7c2e4790054bba072147a46fdc03";
const VAN_B: &str = "58d80309002b7370160ff645f6fbc20d227e6da68defb7c8db86de90d8f49e04";
const MAINNET_HRK: &str = "5e694529f63a5e6937da883528d05536725674bea747de413eb425e29726d0a5";

/// The inputs of one standard-layout DC.
fn standard_dc() -> DcSeedInputs {
    DcSeedInputs {
        van_nullifier: [9; 32],
        delegate_index: 17,
        weight_ballots: 40,
        layout: DcShareLayout::Standard,
    }
}

/// Keyed, personalized BLAKE2b-256, computed independently of the crate.
fn keyed_blake2b_256(key: &[u8; 32], personalization: &[u8; 16], message: &[u8]) -> [u8; 32] {
    blake2b_simd::Params::new()
        .hash_length(32)
        .key(key)
        .personal(personalization)
        .hash(message)
        .as_bytes()
        .try_into()
        .unwrap()
}

/// `hrk` and `dc_seed` are the contract's keyed BLAKE2b formulas, with a
/// 33-byte and a 45-byte message.
#[test]
fn secrets_follow_the_contract_formulas() {
    let hrk = hotkey_round_key(&HOTKEY_SECRET, ZcashNetwork::Testnet, &ROUND_ID);
    let mut hrk_message = vec![1u8];
    hrk_message.extend_from_slice(&ROUND_ID);
    assert_eq!(
        hrk,
        keyed_blake2b_256(&HOTKEY_SECRET, b"ZVoteProxyHRK_v1", &hrk_message)
    );

    let dc = DcSeedInputs {
        layout: DcShareLayout::SingleShare,
        ..standard_dc()
    };
    let mut seed_message = dc.van_nullifier.to_vec();
    seed_message.extend_from_slice(&17u32.to_le_bytes());
    seed_message.extend_from_slice(&40u64.to_le_bytes());
    seed_message.push(1);
    assert_eq!(seed_message.len(), 45);
    assert_eq!(
        dc_seed(&hrk, &dc),
        keyed_blake2b_256(&hrk, b"ZVoteProxySeed01", &seed_message)
    );
}

/// Decodes 32 bytes of hex.
fn hex32(hex: &str) -> [u8; 32] {
    hex::decode(hex).unwrap().try_into().unwrap()
}

/// Frozen `hrk` and `dc_seed` values. A wallet derives a DC's shares from
/// the hotkey again on every pass, so a change here loses the delegations
/// of a round in progress.
#[test]
fn secrets_match_their_frozen_values() {
    use DcShareLayout::{SingleShare, Standard};
    use ZcashNetwork::{Mainnet, Regtest, Testnet};
    let cases = [
        (
            Mainnet,
            VAN_A,
            17,
            40,
            Standard,
            MAINNET_HRK,
            "9c51f93711a480cc0691184a53a821075f13aa9bea1570e375dbf5565f05d23d",
        ),
        (
            Mainnet,
            VAN_A,
            17,
            40,
            SingleShare,
            MAINNET_HRK,
            "c8560858ef1134b6c8f82c1df59df62abab936da7aea89d619f583ecb5351584",
        ),
        (
            Mainnet,
            VAN_B,
            3,
            1,
            Standard,
            MAINNET_HRK,
            "4773898aa9bf92373be9c75479f346362fd2426450aac5644ae514b60747aef0",
        ),
        (
            Testnet,
            VAN_A,
            17,
            40,
            Standard,
            "af3ca8edf771808af4f751a285ff1879b540550970d9a32581035b8bba9a51e3",
            "1a4ab97aa03c882cc51f268f5288585419d6e58a474a3378f81f2bcc187e31a8",
        ),
        (
            Regtest,
            VAN_A,
            17,
            40,
            Standard,
            "815bb5270f470c22422ca8ce0b60838dc6a2b9ef5ace2cbbd952d02d06fabf92",
            "58da8a6d1d8d5b2284d4eb9a68fc84723fa5a37d32573a6da491123dd5a7068e",
        ),
        (
            Mainnet,
            VAN_A,
            u32::MAX,
            u64::MAX,
            Standard,
            MAINNET_HRK,
            "4808031a0546a5683efb65fdd0ab3e7181d6d4f59745b282c09ae996b0dfce53",
        ),
    ];
    for (network, van_nullifier, delegate_index, weight_ballots, layout, hrk, seed) in cases {
        let derived = hotkey_round_key(&hex32(FROZEN_HOTKEY), network, &hex32(FROZEN_ROUND));
        assert_eq!(hex::encode(derived), hrk, "{network:?}");
        let dc = DcSeedInputs {
            van_nullifier: hex32(van_nullifier),
            delegate_index,
            weight_ballots,
            layout,
        };
        assert_eq!(hex::encode(dc_seed(&derived, &dc)), seed, "{dc:?}");
    }
}
