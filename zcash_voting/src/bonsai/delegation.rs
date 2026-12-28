//! Making a Bonsai delegation and saving it before it is sent.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bonsai_vote::delegation::{gov_null_hash, van_commitment_hash, Fp};
use bonsai_vote_circuit::{Instance, Key, ProveError, Witness};
use thiserror::Error;
use zcash_protocol::value::MAX_MONEY;
use zeroize::{Zeroize, Zeroizing};

use super::{
    field::{field, field_bytes},
    kept_transaction::{keep_transaction, load_transaction},
    transaction::message_tag,
    BonsaiSpendingKey, DelegationTransaction, DelegationTransactionError, EligibleAddress,
    VerifiedAddressList,
};
use crate::{
    action::derive_hotkey_x_coords_from_raw_address,
    chain_submission::ChainSubmissionFailure,
    delegation_capability::{
        import_delegation_capability, DelegationCapabilityBundleV1, DelegationCapabilityV1,
        ImportDelegationCapabilityParams,
    },
    governance::BALLOT_DIVISOR,
    storage::{queries, VotingDb},
    types::{validate_round_params, VotingError, VotingHotkey, VotingRoundParams},
    van_blinding::{VanBlinding, VanBlindingKey},
};

/// The most ballots one delegation can have. The voting database stores each
/// ballot as 0.125 ZEC, whatever the round's ballot is worth, up to all ZEC.
pub(super) const MAX_BALLOTS: u64 = MAX_MONEY / BALLOT_DIVISOR;

/// Who delegates in which round. The weight is the address's whole listed balance.
pub struct BonsaiDelegationRequest<'a> {
    /// Controls the Bonsai address whose balance votes.
    pub spending_key: &'a BonsaiSpendingKey,
    /// Must already be in the platform's secure storage: it is the one value
    /// that cannot be rebuilt, and without it the VAN cannot vote.
    pub voting_hotkey: &'a VotingHotkey,
    /// The wallet's configured voting chain.
    pub vote_chain_id: &'a str,
    /// Authenticated round parameters.
    pub round: &'a VotingRoundParams,
    /// The list this round commits to.
    pub address_list: &'a VerifiedAddressList,
}

/// Why a Bonsai delegation could not be made or saved.
#[derive(Debug, Error)]
pub enum BonsaiDelegationError {
    /// The key's address is not on the round's list, so it cannot vote.
    #[error("this Bonsai address is not on the round's address list")]
    NotEligible,
    /// The address holds more ballots than the voting database can record:
    /// 168 million, or 1.68 million ZEC.
    #[error("this Bonsai address's balance is too large to vote")]
    BalanceTooLarge,
    /// The address list belongs to another round.
    #[error("the address list was verified for another round")]
    WrongRoundList,
    /// The voting database already holds another delegation for this round.
    #[error("another delegation is already saved for this round")]
    AlreadySaved,
    /// The proving key could not be built, so no delegation can be made.
    #[error("Bonsai proving key is unavailable: {0}")]
    ProvingKey(ProveError),
    /// The prover could not make a proof.
    #[error("Bonsai delegation proof failed: {0}")]
    Proving(ProveError),
    /// The proof was made but does not verify, so it was discarded.
    #[error("Bonsai delegation proof does not verify")]
    InvalidProof,
    /// [`prepare_delegation`] has not finished for this round.
    #[error("no delegation is saved for this round")]
    NotSaved,
    /// The transaction in the voting database is damaged.
    #[error("kept transaction: {0}")]
    KeptTransaction(#[from] DelegationTransactionError),
    /// The receipt lookup failed or returned an invalid receipt.
    #[error(transparent)]
    Submission(#[from] ChainSubmissionFailure),
    /// Invalid round input, or the voting database failed.
    #[error(transparent)]
    Voting(#[from] VotingError),
}

/// Prepares the proving key, which takes several seconds the first time.
///
/// Call it early on a background thread. [`prepare_delegation`] otherwise pays
/// the same cost once per process.
pub fn warm_proving_key() -> Result<(), BonsaiDelegationError> {
    proving_key().map(|_| ())
}

fn proving_key() -> Result<&'static Key, BonsaiDelegationError> {
    Key::cached().map_err(BonsaiDelegationError::ProvingKey)
}

/// Makes the round's delegation and saves it, ready to send. Sends nothing.
///
/// Every cheap check runs before proving. The first call proves; later calls
/// for the same delegation, also after a crash at any point, return the kept
/// transaction without proving again. `session_json` is used only if this
/// creates the round's row.
///
/// # Errors
///
/// Returns [`BonsaiDelegationError::AlreadySaved`] when the round already holds
/// a different delegation, for example with another voting hotkey.
pub fn prepare_delegation(
    db: &VotingDb,
    request: &BonsaiDelegationRequest<'_>,
    session_json: Option<&str>,
) -> Result<DelegationTransaction, BonsaiDelegationError> {
    let values = DelegationValues::derive(request)?;
    let round_id = &request.round.vote_round_id;
    let transaction = match load_transaction(db, round_id)? {
        Some(kept) => kept,
        None if queries::get_bundle_count(&db.conn(), round_id, &db.wallet_id())? != 0 => {
            return Err(BonsaiDelegationError::AlreadySaved);
        }
        None => DelegationTransaction {
            round_id: values.round_id,
            nullifier: values.nullifier,
            van: values.van,
            proof: values.prove(request)?,
        },
    };
    save_delegation(db, request, &values, &transaction, session_json)
}

/// Keeps the transaction, then records its VAN. Returns the kept one, which
/// differs from `transaction` if another call kept its own first.
///
/// The VAN is stored through the same import as a delegation capability made
/// by another party: weight, blinding, VAN and transaction ID. A crash
/// between the two leaves a kept transaction that has not been sent, and
/// [`prepare_delegation`] finishes the job.
pub(super) fn save_delegation(
    db: &VotingDb,
    request: &BonsaiDelegationRequest<'_>,
    values: &DelegationValues,
    transaction: &DelegationTransaction,
    session_json: Option<&str>,
) -> Result<DelegationTransaction, BonsaiDelegationError> {
    let network = request.voting_hotkey.network();
    let transaction = keep_transaction(db, network, request.round, transaction, session_json)?;
    if (transaction.round_id, transaction.nullifier, transaction.van)
        != (values.round_id, values.nullifier, values.van)
    {
        return Err(BonsaiDelegationError::AlreadySaved);
    }
    let capability = DelegationCapabilityV1 {
        format_version: 1,
        vote_chain_id: request.vote_chain_id.to_string(),
        network: queries::network_to_storage(network).to_string(),
        vote_round_id: request.round.vote_round_id.clone(),
        address_index: request.voting_hotkey.address_index(),
        raw_orchard_address: BASE64.encode(request.voting_hotkey.raw_orchard_address()),
        bundles: vec![DelegationCapabilityBundleV1 {
            bundle_index: 0,
            // Storage turns this into 0.125 ZEC notes, so only its ballots mean
            // anything here, never its zatoshis.
            num_ballots: values.address.balance_ballots,
            van_comm_rand: BASE64.encode(values.blinding.bytes()),
            delegation_tx_hash: transaction.id(),
        }],
    };
    import_delegation_capability(
        db,
        &capability.to_json()?,
        ImportDelegationCapabilityParams {
            voting_hotkey: request.voting_hotkey,
            expected_chain_id: request.vote_chain_id,
            expected_network: network,
            expected_round_params: request.round,
            session_json,
        },
    )?;
    Ok(transaction)
}

/// Everything about a delegation that its request determines, which is all of
/// it except the randomized proof.
pub(super) struct DelegationValues {
    address: EligibleAddress,
    pub(super) round_id: [u8; 32],
    hotkey_x_coords: ([u8; 32], [u8; 32]),
    blinding: VanBlinding,
    pub(super) nullifier: [u8; 32],
    pub(super) van: [u8; 32],
}

impl DelegationValues {
    pub(super) fn derive(
        request: &BonsaiDelegationRequest<'_>,
    ) -> Result<Self, BonsaiDelegationError> {
        validate_round_params(request.round)?;
        let round_id: [u8; 32] = hex::decode(&request.round.vote_round_id)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| not_a_field_element("vote_round_id"))?;
        let round = pallas_field(round_id, "vote_round_id")?;
        if request.address_list.round_id() != round_id {
            return Err(BonsaiDelegationError::WrongRoundList);
        }
        let commitment = request.spending_key.commitment();
        let address = request
            .address_list
            .find(&commitment)
            .ok_or(BonsaiDelegationError::NotEligible)?;
        if address.balance_ballots > MAX_BALLOTS {
            return Err(BonsaiDelegationError::BalanceTooLarge);
        }

        let blinding = VanBlindingKey::from_hotkey(request.voting_hotkey).derive_bonsai(
            request.voting_hotkey.network(),
            &round_id,
            &commitment,
            address.balance_ballots,
        );
        let hotkey_x_coords =
            derive_hotkey_x_coords_from_raw_address(request.voting_hotkey.raw_orchard_address())?;
        let nk = Zeroizing::new(bonsai_vote::vote_nk(
            round_id,
            request.spending_key.public_key(),
            *request.spending_key.sk_seed(),
        ));
        Ok(Self {
            nullifier: field_bytes(gov_null_hash(*nk, round)),
            van: field_bytes(van_commitment_hash(
                pallas_field(hotkey_x_coords.0, "voting hotkey")?,
                pallas_field(hotkey_x_coords.1, "voting hotkey")?,
                Fp::from(address.balance_ballots),
                round,
                pallas_field(*blinding.bytes(), "VAN blinding")?,
            )),
            address,
            round_id,
            hotkey_x_coords,
            blinding,
        })
    }

    /// Proves the delegation and verifies the proof before returning it.
    fn prove(
        &self,
        request: &BonsaiDelegationRequest<'_>,
    ) -> Result<Vec<u8>, BonsaiDelegationError> {
        let path = request.address_list.path(&self.address);
        let instance = Instance::from_bytes(&[
            self.round_id,
            request.address_list.root(),
            self.nullifier,
            self.van,
            message_tag(&self.round_id, &self.nullifier, &self.van),
        ])
        .ok_or_else(|| not_a_field_element("every public input"))?;
        let mut witness = Witness {
            sk_seed: *request.spending_key.sk_seed(),
            public_seed: request.spending_key.public_seed(),
            siblings: request.spending_key.siblings(),
            balance: self.address.balance_ballots,
            list_position: path.position,
            list_siblings: path.siblings,
            g_d_x: pallas_field(self.hotkey_x_coords.0, "voting hotkey")?,
            pk_d_x: pallas_field(self.hotkey_x_coords.1, "voting hotkey")?,
            van_comm_rand: pallas_field(*self.blinding.bytes(), "VAN blinding")?,
        };
        let key = proving_key();
        let proof = key.and_then(|key| {
            let proof = key
                .prove(&instance, &witness)
                .map_err(BonsaiDelegationError::Proving)?;
            if !key.verify(&instance, &proof) {
                return Err(BonsaiDelegationError::InvalidProof);
            }
            Ok(proof)
        });
        witness.sk_seed.zeroize();
        proof
    }
}

/// Reads canonical bytes as the proof library's Pallas base field element.
fn pallas_field(bytes: [u8; 32], name: &str) -> Result<Fp, BonsaiDelegationError> {
    field(bytes).ok_or_else(|| not_a_field_element(name))
}

fn not_a_field_element(name: &str) -> BonsaiDelegationError {
    VotingError::InvalidInput {
        message: format!("{name} must be 32 bytes encoding a Pallas base field element"),
    }
    .into()
}
