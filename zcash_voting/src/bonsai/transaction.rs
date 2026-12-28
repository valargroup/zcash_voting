//! Exact vote-chain encoding of a Bonsai delegation.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use prost::Message;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Wire tag of `MsgDelegateBonsai`.
const DELEGATE_BONSAI_TAG: u8 = 0x09;
/// The chain's limit on a Bonsai delegation proof.
const MAX_PROOF_BYTES: usize = 100 * 1024;

/// The vote chain's `BonsaiDelegationDomain`.
const MESSAGE_TAG_DOMAIN: &[u8] = b"SVOTE_DELEGATE_BONSAI_V1";

/// The value that ties a proof to one message, as the vote chain computes it:
/// BLAKE2b-256 of the domain, round ID, nullifier and VAN, with the top two bits
/// cleared so that it is a canonical field element.
pub(super) fn message_tag(round_id: &[u8; 32], nullifier: &[u8; 32], van: &[u8; 32]) -> [u8; 32] {
    let mut state = blake2b_simd::Params::new().hash_length(32).to_state();
    state.update(MESSAGE_TAG_DOMAIN);
    for value in [round_id, nullifier, van] {
        state.update(value);
    }
    let mut tag: [u8; 32] = state.finalize().as_bytes().try_into().expect("32 bytes");
    tag[31] &= 0x3f;
    tag
}

/// `svote.v1.MsgDelegateBonsai`.
#[derive(Clone, PartialEq, Message)]
struct MsgDelegateBonsai {
    #[prost(bytes = "vec", tag = "1")]
    vote_round_id: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    bonsai_nullifier: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    van_cmx: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    proof: Vec<u8>,
}

/// A finished Bonsai delegation, ready to send.
///
/// It holds no secret. Proofs are randomized, so proving again gives another
/// transaction with another ID. A wallet must keep [`Self::to_bytes`] until the
/// delegation confirms and resend exactly those bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegationTransaction {
    pub(super) round_id: [u8; 32],
    pub(super) nullifier: [u8; 32],
    pub(super) van: [u8; 32],
    pub(super) proof: Vec<u8>,
}

/// Why bytes are not a Bonsai delegation transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum DelegationTransactionError {
    /// The bytes are not the one canonical encoding of a delegation.
    #[error("bytes are not a Bonsai delegation transaction")]
    Malformed,
    /// The proof is empty or longer than the chain accepts.
    #[error("Bonsai delegation proof must be 1 to {MAX_PROOF_BYTES} bytes, got {0}")]
    ProofSize(usize),
}

impl DelegationTransaction {
    /// Restores a kept transaction. Accepts only the exact canonical bytes.
    ///
    /// This does not verify the proof.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, DelegationTransactionError> {
        let malformed = DelegationTransactionError::Malformed;
        let (&DELEGATE_BONSAI_TAG, body) = bytes.split_first().ok_or(malformed)? else {
            return Err(malformed);
        };
        let message = MsgDelegateBonsai::decode(body).map_err(|_| malformed)?;
        if message.proof.is_empty() || message.proof.len() > MAX_PROOF_BYTES {
            return Err(DelegationTransactionError::ProofSize(message.proof.len()));
        }
        let field = |value: Vec<u8>| <[u8; 32]>::try_from(value).map_err(|_| malformed);
        let transaction = Self {
            round_id: field(message.vote_round_id)?,
            nullifier: field(message.bonsai_nullifier)?,
            van: field(message.van_cmx)?,
            proof: message.proof,
        };
        if transaction.to_bytes() != bytes {
            return Err(malformed);
        }
        Ok(transaction)
    }

    /// The exact transaction bytes the chain hashes and stores.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![DELEGATE_BONSAI_TAG];
        bytes.extend(
            MsgDelegateBonsai {
                vote_round_id: self.round_id.to_vec(),
                bonsai_nullifier: self.nullifier.to_vec(),
                van_cmx: self.van.to_vec(),
                proof: self.proof.clone(),
            }
            .encode_to_vec(),
        );
        bytes
    }

    /// The transaction ID the chain will report, as lowercase hex.
    pub fn id(&self) -> String {
        hex::encode(Sha256::digest(self.to_bytes()))
    }

    /// The JSON body for `POST /shielded-vote/v1/delegate-bonsai`.
    pub fn request_json(&self) -> serde_json::Value {
        serde_json::json!({
            "vote_round_id": BASE64.encode(self.round_id),
            "bonsai_nullifier": BASE64.encode(self.nullifier),
            "van_cmx": BASE64.encode(self.van),
            "proof": BASE64.encode(&self.proof),
        })
    }
}
