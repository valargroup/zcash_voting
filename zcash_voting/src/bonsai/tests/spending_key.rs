use secrecy::SecretVec;
use zakura_pq_keys::{
    derive_pq_key_material, PqKeyIndex, PqKeyOrigin, PqKeyPolicy, PqKeyScope, PqSigner,
    SeedPqSigner,
};
use zcash_protocol::consensus::{BlockHeight, NetworkType, NetworkUpgrade, Parameters};
use zeroize::Zeroizing;

use super::fixtures::{public_key, secret, spending_key};
use crate::bonsai::{BonsaiKeyMode, BonsaiSpendingKey, BonsaiSpendingKeyError};

const REFUSED: Result<(), BonsaiSpendingKeyError> = Err(BonsaiSpendingKeyError::WrongSecret);

fn accept(
    mode: BonsaiKeyMode,
    secret: [u8; 40],
    public_key: [u8; 40],
) -> Result<(), BonsaiSpendingKeyError> {
    BonsaiSpendingKey::new(mode, Zeroizing::new(secret), public_key).map(|_| ())
}

#[derive(Clone)]
struct Regtest;

impl Parameters for Regtest {
    fn network_type(&self) -> NetworkType {
        NetworkType::Regtest
    }

    fn activation_height(&self, _: NetworkUpgrade) -> Option<BlockHeight> {
        Some(1.into())
    }
}

/// The secret and public key come from the wallet's own key package.
#[test]
fn a_wallet_seed_gives_a_usable_key() {
    let seed = SecretVec::new(vec![42; 32]);
    let policy = PqKeyPolicy::first_slice();
    let index = PqKeyIndex::ZERO;
    let next = index.saturating_add(1);
    let record = SeedPqSigner::new(&seed, &Regtest, 1.into())
        .unwrap()
        .keygen_public(0.try_into().unwrap(), policy, index..next)
        .unwrap()[0];
    let origin = PqKeyOrigin {
        network: NetworkType::Regtest,
        account: 0.try_into().unwrap(),
        policy,
        scope: PqKeyScope::External,
        index,
    };
    assert_eq!(record.origin, origin);
    let material = derive_pq_key_material(&seed, &origin).unwrap();
    let secret = material.expose_secret()[..40].try_into().unwrap();
    assert_eq!(
        accept(BonsaiKeyMode::Regular, secret, record.public_key),
        Ok(())
    );
}

#[test]
fn a_secret_for_another_public_key_is_refused() {
    let regular = BonsaiKeyMode::Regular;
    let public_key = public_key(1, regular);
    assert_eq!(accept(regular, secret(1), public_key), Ok(()));
    assert_eq!(accept(regular, secret(9), public_key), REFUSED);
    for byte in [0, 39] {
        let mut other = public_key;
        other[byte] ^= 1;
        assert_eq!(accept(regular, secret(1), other), REFUSED);
    }
}

#[test]
#[ignore = "builds two 65,536-leaf trees; run in release"]
fn a_custody_key_is_accepted_only_in_its_own_mode() {
    let public_key = public_key(1, BonsaiKeyMode::Custody);
    let accept = |mode| accept(mode, secret(1), public_key);
    assert_eq!(accept(BonsaiKeyMode::Custody), Ok(()));
    assert_eq!(accept(BonsaiKeyMode::Regular), REFUSED);
}

#[test]
fn printing_a_key_hides_it() {
    assert_eq!(
        format!("{:?}", spending_key(1)),
        "BonsaiSpendingKey([hidden])"
    );
}
