//! Builds a suite 1 vote and its bridge proofs.

use voting_circuits::{
    share_reveal::share_nullifier_hash,
    suite1::{
        ea_pk_digest, prove_bridge, BridgeStatement, BridgeWitness, P521_POINT_BYTES, SUITE_ID,
    },
    vote_proof_suite1::build_vote_proof,
};

use super::check_before_broadcast;
use crate::{
    backend::pasta_curves::{group::ff::PrimeField, pallas},
    share_policy::VOTE_COMMITMENT_SHARE_COUNT,
    types::{Suite1Shares, VoteCommitmentBundle, VotingError, WireP521Share},
    zkp2::VoteProofInputs,
};

/// Builds a suite 1 vote under `round_key`, the round's 67-byte P-521 key.
///
/// It proves ZKP2', then proves a bridge for each share the cast sends: all
/// 16, or share 0 alone for a single-share vote, whose other shares carry no
/// value and are never revealed. The bundle keeps only those shares' public
/// material, and it is returned only after [`check_before_broadcast`] passes.
pub(crate) fn build_vote_commitment(
    inputs: &VoteProofInputs,
    round_key: &[u8],
    observations: &crate::ObservationScope,
) -> Result<VoteCommitmentBundle, VotingError> {
    let round_key: &[u8; P521_POINT_BYTES] =
        round_key
            .try_into()
            .map_err(|_| VotingError::InvalidInput {
                message: format!(
                    "a suite 1 round key must be {P521_POINT_BYTES} bytes, got {}",
                    round_key.len()
                ),
            })?;
    let vote = observations
        .measure_result("zkp2.prove", || {
            build_vote_proof(
                &inputs.sk,
                inputs.address_index,
                inputs.total_note_value,
                inputs.van_comm_rand,
                inputs.voting_round_id,
                inputs.auth_path,
                inputs.van_position,
                inputs.anchor_height,
                inputs.proposal_id,
                inputs.vote_decision,
                round_key,
                inputs.alpha_v,
                inputs.proposal_authority,
                inputs.single_share,
            )
        })
        .map_err(|error| VotingError::ProofFailed {
            message: format!("suite 1 vote proof generation failed: {error}"),
        })?;

    let sent_shares = if inputs.single_share {
        1
    } else {
        VOTE_COMMITMENT_SHARE_COUNT
    };
    let shares = vote.shares[..sent_shares]
        .iter()
        .enumerate()
        .map(|(index, share)| {
            let statement = BridgeStatement {
                suite_id: SUITE_ID,
                round_id: inputs.voting_round_id.to_repr(),
                proposal_id: inputs.proposal_id,
                vote_decision: inputs.vote_decision,
                nullifier: share_nullifier_hash(
                    vote.instance.vote_commitment,
                    pallas::Base::from(index as u64),
                    vote.share_blinds[index],
                )
                .to_repr(),
                commitment: share.commitment,
                a: share.a,
                b: share.b,
                round_key: *round_key,
            };
            let witness = BridgeWitness {
                value: share.value,
                rho: share.rho,
                r: share.r,
            };
            let bridge_proof =
                prove_bridge(&witness, &statement).map_err(|error| VotingError::ProofFailed {
                    message: format!("bridge proof for share {index} failed: {error}"),
                })?;
            Ok(WireP521Share {
                share_index: index as u32,
                commitment: share.commitment.to_vec(),
                ciphertext: [share.a, share.b].concat(),
                bridge_proof: bridge_proof.to_vec(),
            })
        })
        .collect::<Result<Vec<_>, VotingError>>()?;

    let bundle = VoteCommitmentBundle {
        van_nullifier: vote.instance.van_nullifier.to_repr().to_vec(),
        vote_authority_note_new: vote.instance.vote_authority_note_new.to_repr().to_vec(),
        vote_commitment: vote.instance.vote_commitment.to_repr().to_vec(),
        proposal_id: inputs.proposal_id,
        proof: vote.proof,
        enc_shares: Vec::new(),
        anchor_height: inputs.anchor_height,
        vote_round_id: hex::encode(inputs.voting_round_id.to_repr()),
        shares_hash: vote.shares_hash.to_repr().to_vec(),
        share_blinds: vote
            .share_blinds
            .iter()
            .map(|b| b.to_repr().to_vec())
            .collect(),
        share_comms: vote
            .share_comms
            .iter()
            .map(|c| c.to_repr().to_vec())
            .collect(),
        r_vpk_bytes: vote.r_vpk_bytes.to_vec(),
        alpha_v: inputs.alpha_v.to_repr().to_vec(),
        suite1: Some(Suite1Shares {
            ea_pk_digest: ea_pk_digest(SUITE_ID, round_key),
            shares,
        }),
    };
    check_before_broadcast(&bundle, inputs.vote_decision, round_key)?;
    Ok(bundle)
}
