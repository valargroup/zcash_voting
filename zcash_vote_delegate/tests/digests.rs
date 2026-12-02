//! What D1 binds (§4.1), and the length prefix that refuses an overlong
//! chain id. The vectors pin D1's value.

use zcash_vote_delegate::{
    proxy_batch_digest, proxy_batch_sighash, DigestError, ProxyDelegationActionFields,
    ProxyDelegationBatchFields,
};

const CHAIN_ID: &str = "zvote-1";

/// A batch with a registration and two DCs whose fields are all distinct.
fn batch_with_registration() -> ProxyDelegationBatchFields {
    let dc = |seed: u8| ProxyDelegationActionFields {
        r_vpk: [seed; 32],
        van_nullifier: [seed + 1; 32],
        vote_authority_note_new: [seed + 2; 32],
        proxy_delegation_commitment: [seed + 3; 32],
        dc_slot_nullifier: [seed + 4; 32],
    };
    ProxyDelegationBatchFields {
        vote_round_id: [1; 32],
        vote_comm_tree_anchor_height: 0,
        expiry_height: 2_000_500,
        registration_van_cmx: Some([2; 32]),
        dcs: vec![dc(10), dc(20)],
    }
}

/// A chain id over 255 bytes cannot be length-prefixed, so D1 fails.
#[test]
fn d1_rejects_an_overlong_chain_id() {
    let batch = batch_with_registration();
    assert_eq!(
        proxy_batch_sighash(&"z".repeat(256), &batch),
        Err(DigestError::LengthPrefixOverflow { actual: 256 })
    );
    assert!(proxy_batch_sighash(&"z".repeat(255), &batch).is_ok());
}

/// The batch identity ignores the expiry, so every re-signed attempt shares it,
/// while D1 itself changes with each new expiry.
#[test]
fn batch_digest_is_d1_without_the_expiry() {
    let batch = batch_with_registration();
    let resigned = ProxyDelegationBatchFields {
        expiry_height: batch.expiry_height + 500,
        ..batch.clone()
    };
    let unexpiring = ProxyDelegationBatchFields {
        expiry_height: 0,
        ..batch.clone()
    };
    assert_ne!(
        proxy_batch_sighash(CHAIN_ID, &batch),
        proxy_batch_sighash(CHAIN_ID, &resigned)
    );
    assert_eq!(
        proxy_batch_digest(CHAIN_ID, &batch),
        proxy_batch_digest(CHAIN_ID, &resigned)
    );
    assert_eq!(
        proxy_batch_digest(CHAIN_ID, &batch),
        proxy_batch_sighash(CHAIN_ID, &unexpiring)
    );
}

/// D1 binds whether a registration is present, even against an all-zero
/// `van_cmx`, and binds the order of the DCs.
#[test]
fn batch_sighash_binds_the_registration_flag_and_dc_order() {
    let without_registration = ProxyDelegationBatchFields {
        registration_van_cmx: None,
        ..batch_with_registration()
    };
    let zero_registration = ProxyDelegationBatchFields {
        registration_van_cmx: Some([0; 32]),
        ..batch_with_registration()
    };
    assert_ne!(
        proxy_batch_sighash(CHAIN_ID, &without_registration),
        proxy_batch_sighash(CHAIN_ID, &zero_registration)
    );
    let mut reordered = batch_with_registration();
    reordered.dcs.reverse();
    assert_ne!(
        proxy_batch_sighash(CHAIN_ID, &batch_with_registration()),
        proxy_batch_sighash(CHAIN_ID, &reordered)
    );
}
