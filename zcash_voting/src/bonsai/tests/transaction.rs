use sha2::{Digest, Sha256};

use crate::bonsai::{transaction::message_tag, DelegationTransaction, DelegationTransactionError};

fn transaction() -> DelegationTransaction {
    DelegationTransaction {
        round_id: [1; 32],
        nullifier: [2; 32],
        van: [3; 32],
        proof: vec![4; 300],
    }
}

#[test]
fn bytes_follow_the_chain_encoding_and_give_its_id() {
    let mut expected = vec![0x09];
    for (field, value) in [(0x0A, 1), (0x12, 2), (0x1A, 3)] {
        expected.extend([field, 32]);
        expected.extend([value; 32]);
    }
    expected.extend([0x22, 0xAC, 0x02]);
    expected.extend([4; 300]);
    assert_eq!(transaction().to_bytes(), expected);
    assert_eq!(transaction().id(), hex::encode(Sha256::digest(&expected)));
}

#[test]
fn kept_bytes_restore_the_same_transaction() {
    let bytes = transaction().to_bytes();
    assert_eq!(DelegationTransaction::from_bytes(&bytes), Ok(transaction()));
}

#[test]
fn damaged_bytes_are_refused() {
    let bytes = transaction().to_bytes();
    let mut other_tag = bytes.clone();
    other_tag[0] = 0x02;
    let mut unknown_field = bytes.clone();
    unknown_field.extend([0x28, 0x01]);
    let mut short_round = transaction().to_bytes();
    short_round.drain(2..4);
    short_round.insert(2, 31);
    for damaged in [
        &[][..],
        &other_tag,
        &unknown_field,
        &bytes[..bytes.len() - 1],
        &short_round,
    ] {
        assert_eq!(
            DelegationTransaction::from_bytes(damaged),
            Err(DelegationTransactionError::Malformed)
        );
    }
    for size in [0, 100 * 1024 + 1] {
        let oversized = DelegationTransaction {
            proof: vec![4; size],
            ..transaction()
        };
        assert_eq!(
            DelegationTransaction::from_bytes(&oversized.to_bytes()),
            Err(DelegationTransactionError::ProofSize(size))
        );
    }
}

/// The start of `ffi/zkp/testdata/bonsai_alice.bin` in `vote-sdk`, whose tests
/// compare the same tag with the vote chain's.
#[test]
fn message_tag_matches_the_vote_chain() {
    let [round_id, nullifier, van, tag] = [
        "6400000000000000000000000000000000000000000000000000000000000000",
        "c5d2654042126b83fa0216421c38a97420a7c61e8a78a9e4e98b5dfd9fa57813",
        "265644111b37e868e47666181a130a5c1398171ca6a677b41dbfe895c8fe7b2a",
        "e4f998f4804c9c7367d962e0e32002a96c8bc67bc25758cc71146d38bf4f5638",
    ]
    .map(|text| <[u8; 32]>::try_from(hex::decode(text).unwrap()).unwrap());
    assert_eq!(message_tag(&round_id, &nullifier, &van), tag);
}
