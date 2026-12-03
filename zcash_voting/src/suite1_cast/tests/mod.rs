//! Suite 1 cast building and pre-broadcast checks, against the
//! voting-circuits bridge vectors (`test-vectors/suite1_bridge_v1.json`).

use super::check_before_broadcast;
use crate::{
    backend::pasta_curves::{group::ff::PrimeField, pallas},
    types::{Network, NoopProgressReporter, VoteCommitmentBundle},
};

/// The vectors' round key `Y'`.
pub(crate) const VECTOR_ROUND_KEY: &str = "0200eaf4434ee36db1fc25630219647b591d645d671601b3f34fe82bee0a5386cbc1c151dfb9e8cb120d0ee1796de01596b102b0be4a081a88bf32bd2d02370492989b";

/// The vectors' `ea_pk_digest` of [`VECTOR_ROUND_KEY`].
pub(crate) const VECTOR_EA_PK_DIGEST: &str =
    "a5ad9a765748cc6317f8f87d93a81f97993ea4ba981c6bef31ce865bfd1534cc";

/// The vectors' P-521 generator `G'`, a valid key other than the round's.
const VECTOR_GENERATOR: &str = "0200c6858e06b70404e9cd9e3ecb662395b4429c648139053fb521f828af606b4d3dbaa14b5e77efe75928fe1dc127a2ffa8de3348b3c1856a429bf97e7e31c2e5bd66";

const VOTE_DECISION: u32 = 1;

/// Builds a real suite 1 vote of 12,345 ballots under the vector round key.
fn build_vote(single_share: bool) -> VoteCommitmentBundle {
    crate::zkp2::build_vote_commitment(
        &[0x42; 64],
        Network::Regtest,
        0,
        12_345 * crate::governance::BALLOT_DIVISOR,
        &pallas::Base::from(0xDEAD).to_repr(),
        &pallas::Base::from(0xCAFE).to_repr(),
        &hex::decode(VECTOR_ROUND_KEY).unwrap(),
        3,
        VOTE_DECISION,
        2,
        &[[0; 32]; crate::vote::VAN_AUTH_PATH_LEN],
        0,
        123,
        voting_circuits::MAX_PROPOSAL_AUTHORITY,
        single_share,
        &NoopProgressReporter,
        &crate::ObservationScope::disabled(),
    )
    .unwrap()
}

fn rejection(bundle: &VoteCommitmentBundle, round_key: &str) -> String {
    check_before_broadcast(bundle, VOTE_DECISION, &hex::decode(round_key).unwrap())
        .unwrap_err()
        .to_string()
}

#[test]
#[ignore = "generates a real ZKP2' proof; run make proofs"]
fn standard_vote_sends_sixteen_checked_shares_and_each_check_rejects_tampering() {
    let bundle = build_vote(false);
    let suite1 = bundle.suite1.as_ref().unwrap();
    assert_eq!(hex::encode(suite1.ea_pk_digest), VECTOR_EA_PK_DIGEST);
    assert!(bundle.enc_shares.is_empty());
    assert_eq!(
        suite1
            .shares
            .iter()
            .map(|share| share.share_index)
            .collect::<Vec<_>>(),
        (0..16).collect::<Vec<_>>()
    );
    check_before_broadcast(
        &bundle,
        VOTE_DECISION,
        &hex::decode(VECTOR_ROUND_KEY).unwrap(),
    )
    .unwrap();

    // A key other than the authenticated round key.
    assert!(rejection(&bundle, VECTOR_GENERATOR).contains("authenticated round key"));

    // A broken bridge.
    let mut broken = bundle.clone();
    broken.suite1.as_mut().unwrap().shares[3].bridge_proof[0] ^= 1;
    assert!(rejection(&broken, VECTOR_ROUND_KEY).contains("bridge for share 3"));

    // A share that no longer opens the signed commitment.
    let mut reordered = bundle.clone();
    reordered.share_comms.swap(5, 6);
    assert!(rejection(&reordered, VECTOR_ROUND_KEY).contains("share 5 does not open"));
}

#[test]
#[ignore = "generates a real ZKP2' proof; run make proofs"]
fn last_moment_vote_sends_and_bridges_share_zero_only() {
    let bundle = build_vote(true);
    let shares = &bundle.suite1.as_ref().unwrap().shares;
    assert_eq!(shares.len(), 1);
    assert_eq!(shares[0].share_index, 0);
    check_before_broadcast(
        &bundle,
        VOTE_DECISION,
        &hex::decode(VECTOR_ROUND_KEY).unwrap(),
    )
    .unwrap();
}
