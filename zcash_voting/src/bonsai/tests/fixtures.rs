use bonsai_vote::delegation::AddressList;
use zeroize::Zeroizing;
use zpq_blake2_160::SigningKey;

use crate::backend::pasta_curves::{
    group::{Group, GroupEncoding},
    pallas,
};
use crate::{
    bonsai::{
        delegation::{save_delegation, DelegationValues},
        field::field_bytes,
        BonsaiDelegationError, BonsaiDelegationRequest, BonsaiKeyMode, BonsaiSpendingKey,
        DelegationTransaction, RoundAddressList, RoundSetup, VerifiedAddressList,
        BONSAI_BALLOT_ZATOSHIS,
    },
    config::AuthenticatedRound,
    storage::VotingDb,
    types::{Network, VotingHotkey, VotingRoundParams},
};

/// The Bonsai addresses with 0.01 ZEC or more at mainnet block 3,711,364.
pub(super) const MAINNET_LIST: &str = include_str!("testdata/address_list_3711364.txt");

pub(super) fn mainnet_round_list() -> RoundAddressList {
    let root = hex::decode("dfc6d26276052e2c5c3dff0b85582e60b743b339c29d4d209e753624a5136a0c")
        .unwrap()
        .try_into()
        .unwrap();
    round_list(root, 91)
}

/// A made-up round's setup that commits to the given address list.
pub(super) fn round_setup(address_list_root: [u8; 32], address_list_size: u64) -> RoundSetup {
    RoundSetup {
        created_at_height: 10,
        snapshot_blockhash: [0xCC; 32],
        proposals_hash: [0xDD; 32],
        vote_end_time: 2_000_000_000,
        nullifier_imt_root: [1; 32],
        nc_root: [2; 32],
        address_list_root,
        address_list_size,
    }
}

/// What a resolved voting config holds once it has checked the round's signature.
pub(super) fn signed_round(setup: &RoundSetup) -> AuthenticatedRound {
    AuthenticatedRound {
        round_id: hex::encode(setup.round_id(CHAIN_ID).unwrap()),
        ea_pk: pallas::Point::generator().to_bytes().to_vec(),
    }
}

pub(super) fn round_list(root: [u8; 32], size: u64) -> RoundAddressList {
    let setup = round_setup(root, size);
    RoundAddressList::authenticate(&signed_round(&setup), CHAIN_ID, &setup).unwrap()
}

pub(super) const CHAIN_ID: &str = "bonsai-test-chain";

/// A made-up Bonsai key holder and the round they vote in.
pub(super) struct Voter {
    pub(super) spending_key: BonsaiSpendingKey,
    pub(super) voting_hotkey: VotingHotkey,
    pub(super) round: VotingRoundParams,
    pub(super) address_list: VerifiedAddressList,
}

/// A made-up 40-byte secret, different for each `tag`.
pub(super) fn secret(tag: u8) -> [u8; 40] {
    core::array::from_fn(|i| tag.wrapping_mul(31).wrapping_add((i as u8).wrapping_mul(7)))
}

/// The public key of a made-up secret, from the Bonsai package itself.
pub(super) fn public_key(tag: u8, mode: BonsaiKeyMode) -> [u8; 40] {
    SigningKey::from_seed(mode, &mut secret(tag), [tag; 20]).public_key()
}

pub(super) fn spending_key(tag: u8) -> BonsaiSpendingKey {
    let mode = BonsaiKeyMode::Regular;
    BonsaiSpendingKey::new(mode, Zeroizing::new(secret(tag)), public_key(tag, mode)).unwrap()
}

/// A list file and its root.
pub(super) fn list_file(entries: &[([u8; 32], u64)]) -> (String, [u8; 32]) {
    let text = entries
        .iter()
        .map(|(commitment, ballots)| {
            format!(
                "{} {ballots} {}\n",
                hex::encode(commitment),
                ballots * BONSAI_BALLOT_ZATOSHIS
            )
        })
        .collect();
    let root = field_bytes(AddressList::new(entries.to_vec()).unwrap().root());
    (text, root)
}

impl Voter {
    /// A voter with 67 ballots on a list of two addresses.
    pub(super) fn new() -> Self {
        let entries = [(spending_key(1).commitment(), 67), ([0x22; 32], 40)];
        Self::in_round(&entries, 10)
    }

    /// The same voter in a round with another list or creation height.
    pub(super) fn in_round(entries: &[([u8; 32], u64)], created_at_height: u64) -> Self {
        let (text, root) = list_file(entries);
        let setup = RoundSetup {
            created_at_height,
            ..round_setup(root, entries.len() as u64)
        };
        let round = signed_round(&setup);
        let round_list = RoundAddressList::authenticate(&round, CHAIN_ID, &setup).unwrap();
        Self {
            spending_key: spending_key(1),
            voting_hotkey: VotingHotkey::from_stored_secret(&[7; 64], Network::Regtest).unwrap(),
            round: VotingRoundParams {
                vote_round_id: round.round_id,
                snapshot_height: 100,
                ea_pk: round.ea_pk,
                nc_root: setup.nc_root.to_vec(),
                nullifier_imt_root: setup.nullifier_imt_root.to_vec(),
            },
            address_list: VerifiedAddressList::verify(text.as_bytes(), &round_list).unwrap(),
        }
    }

    pub(super) fn request(&self) -> BonsaiDelegationRequest<'_> {
        BonsaiDelegationRequest {
            spending_key: &self.spending_key,
            voting_hotkey: &self.voting_hotkey,
            vote_chain_id: CHAIN_ID,
            round: &self.round,
            address_list: &self.address_list,
        }
    }
}

/// A new folder in the system's temporary folder, deleted when dropped.
pub(super) struct TestFolder(std::path::PathBuf);

impl TestFolder {
    pub(super) fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("bonsai-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        Self(folder)
    }

    pub(super) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The request's transaction with a stand-in proof, for tests of saving only.
pub(super) fn unproved(request: &BonsaiDelegationRequest<'_>, proof: u8) -> DelegationTransaction {
    let values = DelegationValues::derive(request).unwrap();
    DelegationTransaction {
        round_id: values.round_id,
        nullifier: values.nullifier,
        van: values.van,
        proof: vec![proof; 8],
    }
}

/// Saves a delegation with a stand-in proof, as `prepare_delegation` does after
/// proving.
pub(super) fn save(
    db: &VotingDb,
    request: &BonsaiDelegationRequest<'_>,
    proof: u8,
) -> Result<DelegationTransaction, BonsaiDelegationError> {
    let values = DelegationValues::derive(request).unwrap();
    save_delegation(db, request, &values, &unproved(request, proof), None)
}

pub(super) fn open(path: &str) -> VotingDb {
    let db = VotingDb::open(path).unwrap();
    db.set_wallet_id("bonsai-wallet");
    db
}

/// Checks that no file in `folder` holds the test voter's secret or `SK.seed`.
pub(super) fn assert_no_secret(folder: &std::path::Path) {
    let secret = secret(1);
    let key = spending_key(1);
    for file in std::fs::read_dir(folder).unwrap() {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        for secret in [&secret[..], key.sk_seed()] {
            for form in [secret, hex::encode(secret).as_bytes()] {
                assert!(!bytes.windows(form.len()).any(|window| window == form));
            }
        }
    }
}
