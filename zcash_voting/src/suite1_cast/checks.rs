//! Pre-broadcast checks for a suite 1 vote.

use voting_circuits::{
    share_reveal::share_nullifier_hash,
    shares_hash_from_comms,
    suite1::{
        ct_digest, ct_digest_field, decode_p521_point, decode_pallas_point, ea_pk_digest,
        verify_bridge_bytes, P521_POINT_BYTES, SUITE_ID,
    },
    vote_proof_suite1::share_commitment,
};

use crate::{
    backend::{
        halo2_gadgets::poseidon::primitives::{self as poseidon, ConstantLength, P128Pow5T3},
        pasta_curves::{arithmetic::CurveAffine, group::ff::PrimeField, pallas},
    },
    share_policy::VOTE_COMMITMENT_SHARE_COUNT,
    types::{VoteCommitmentBundle, VotingError},
};

/// Checks a suite 1 vote against `round_key`, the round's authenticated
/// P-521 key, before it is broadcast:
///
/// 1. its shares were encrypted to `round_key`, which its `ea_pk_digest`
///    names;
/// 2. every bridge proof it will send verifies against `round_key`; and
/// 3. each sent share's `P` and `(A, B)` open its `share_comms` entry, and the
///    commitments rebuild `shares_hash` and the signed `vote_commitment`.
///
/// Any failure is a `ProofFailed` naming the check, and the vote must not be
/// broadcast.
pub(crate) fn check_before_broadcast(
    bundle: &VoteCommitmentBundle,
    vote_decision: u32,
    round_key: &[u8],
) -> Result<(), VotingError> {
    let suite1 = bundle
        .suite1
        .as_ref()
        .ok_or_else(|| failed("the vote carries no suite 1 shares"))?;
    let round_key = <[u8; P521_POINT_BYTES]>::try_from(round_key)
        .ok()
        .filter(|key| decode_p521_point(key).is_some())
        .ok_or_else(|| failed("the round key is not a SEC1 compressed P-521 point"))?;
    if suite1.ea_pk_digest != ea_pk_digest(SUITE_ID, &round_key) {
        return Err(failed(
            "the shares were not encrypted to the authenticated round key",
        ));
    }

    let round_id = field(
        "vote_round_id",
        &hex::decode(&bundle.vote_round_id).unwrap_or_default(),
    )?;
    let vote_commitment = field("vote_commitment", &bundle.vote_commitment)?;
    let share_blinds = fields16("share_blinds", &bundle.share_blinds)?;
    let share_comms = fields16("share_comms", &bundle.share_comms)?;
    for share in &suite1.shares {
        let index = share.share_index as usize;
        let (Some(&blind), Some(&share_comm)) = (share_blinds.get(index), share_comms.get(index))
        else {
            return Err(failed("a share index is out of range"));
        };
        if share.ciphertext.len() != 2 * P521_POINT_BYTES {
            return Err(failed("a share ciphertext is not 134 bytes"));
        }
        let (a, b) = share.ciphertext.split_at(P521_POINT_BYTES);
        let p = decode_pallas_point(&share.commitment)
            .ok_or_else(|| failed("a share commitment is not a valid Pallas point"))?
            .coordinates()
            .expect("decoded share commitments are not the identity");
        let digest = ct_digest(
            a.try_into().expect("split at 67 bytes"),
            b.try_into().expect("split at 67 bytes"),
        );
        if share_commitment(blind, *p.x(), *p.y(), ct_digest_field(&digest)) != share_comm {
            return Err(failed(&format!(
                "share {index} does not open its share commitment"
            )));
        }
        let nullifier =
            share_nullifier_hash(vote_commitment, pallas::Base::from(index as u64), blind);
        verify_bridge_bytes(
            SUITE_ID,
            &round_id.to_repr(),
            bundle.proposal_id,
            vote_decision,
            &nullifier.to_repr(),
            &share.commitment,
            a,
            b,
            &round_key,
            &share.bridge_proof,
        )
        .map_err(|error| failed(&format!("the bridge for share {index} is invalid: {error}")))?;
    }

    let shares_hash = shares_hash_from_comms(share_comms);
    if shares_hash.to_repr().as_slice() != bundle.shares_hash.as_slice() {
        return Err(failed("the share commitments do not rebuild shares_hash"));
    }
    let rebuilt = poseidon::Hash::<_, P128Pow5T3, ConstantLength<5>, 3, 2>::init().hash([
        pallas::Base::from(vote_commitment_tree::DOMAIN_VC),
        round_id,
        shares_hash,
        pallas::Base::from(u64::from(bundle.proposal_id)),
        pallas::Base::from(u64::from(vote_decision)),
    ]);
    if rebuilt != vote_commitment {
        return Err(failed(
            "the share commitments do not rebuild the signed vote commitment",
        ));
    }
    Ok(())
}

fn failed(reason: &str) -> VotingError {
    VotingError::ProofFailed {
        message: format!("suite 1 pre-broadcast check failed: {reason}"),
    }
}

/// Reads a canonical 32-byte Pallas base field encoding.
fn field(name: &str, bytes: &[u8]) -> Result<pallas::Base, VotingError> {
    <[u8; 32]>::try_from(bytes)
        .ok()
        .and_then(|bytes| pallas::Base::from_repr(bytes).into())
        .ok_or_else(|| failed(&format!("{name} is not a canonical field element")))
}

/// Reads the 16 per-share field elements of a vote.
fn fields16(
    name: &str,
    values: &[Vec<u8>],
) -> Result<[pallas::Base; VOTE_COMMITMENT_SHARE_COUNT], VotingError> {
    let parsed = values
        .iter()
        .map(|value| field(name, value))
        .collect::<Result<Vec<_>, _>>()?;
    parsed
        .try_into()
        .map_err(|_| failed(&format!("{name} must hold 16 entries")))
}
