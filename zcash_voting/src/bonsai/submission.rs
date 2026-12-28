//! Sending a saved Bonsai delegation until its receipt arrives.

use std::sync::Arc;

use super::{kept_transaction::load_transaction, BonsaiDelegationError};
use crate::{
    chain_submission::{
        AdvanceImportedDelegation, ChainSubmissionClient, ChainSubmissionClientConfig,
        ChainSubmissionControl, ChainSubmissionResult, ChainTransport,
    },
    storage::{queries, VotingDb},
};

/// Sends Bonsai delegations and follows them to a block.
pub struct BonsaiDelegationClient<T> {
    db: VotingDb,
    chain: ChainSubmissionClient<T>,
}

/// Where a delegation stands after one [`BonsaiDelegationClient::advance_delegation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DelegationProgress {
    /// A block holds the transaction, so nothing was sent. `Confirmed` means the
    /// VAN can vote; `Rejected` is final.
    InBlock(ChainSubmissionResult),
    /// No block holds it yet, so it was sent (again). Advance again later,
    /// whatever the reply was.
    Sent(SendReply),
    /// The host cancelled before a server took it.
    Cancelled,
}

/// What the voting servers said to a delegation.
///
/// Only a receipt decides whether a delegation succeeded. A server answers
/// "already spent" to a delegation that it has already accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendReply {
    /// A server took it for a coming block.
    Accepted,
    /// No server took it, and this is the last reason given. Untrusted text.
    Refused(String),
    /// No server gave a usable answer. It may still have arrived.
    NoAnswer,
}

impl<T: ChainTransport> BonsaiDelegationClient<T> {
    /// Uses the host's transport for every request, so a host that routes over
    /// Tor covers sending and receipt lookups alike. The client stays with the
    /// wallet that `db` has selected now.
    ///
    /// # Errors
    ///
    /// Fails when `config` is not a valid chain submission configuration.
    pub fn new(
        db: Arc<VotingDb>,
        transport: T,
        config: ChainSubmissionClientConfig,
    ) -> Result<Self, BonsaiDelegationError> {
        let chain = ChainSubmissionClient::with_transport(db.clone(), transport, config)?;
        let db = db.scoped(chain.wallet_id())?;
        Ok(Self { db, chain })
    }

    /// Looks for the receipt and, only if there is none, sends the round's saved
    /// transaction.
    ///
    /// Repeat until [`DelegationProgress::InBlock`], also after a restart.
    /// Sending the same bytes again cannot create a second VAN. Confirmation
    /// stores the VAN's tree position.
    ///
    /// # Errors
    ///
    /// Returns [`BonsaiDelegationError::NotSaved`], without network use, until
    /// [`super::prepare_delegation`] has finished for the round. Returns
    /// [`BonsaiDelegationError::Submission`] when the lookup fails.
    pub async fn advance_delegation(
        &self,
        round_id: [u8; 32],
        control: &ChainSubmissionControl,
    ) -> Result<DelegationProgress, BonsaiDelegationError> {
        let round = hex::encode(round_id);
        let transaction =
            load_transaction(&self.db, &round)?.ok_or(BonsaiDelegationError::NotSaved)?;
        let saved = queries::get_bundle_count(&self.db.conn(), &round, &self.db.wallet_id())?;
        if saved == 0 || self.db.get_delegation_tx_hash(&round, 0)? != Some(transaction.id()) {
            return Err(BonsaiDelegationError::NotSaved);
        }
        let request = AdvanceImportedDelegation {
            vote_round_id: round_id,
            bundle_index: 0,
        };
        Ok(
            match self
                .chain
                .advance_imported_delegation(request, control)
                .await?
            {
                ChainSubmissionResult::Cancelled => DelegationProgress::Cancelled,
                ChainSubmissionResult::Pending(_) => {
                    let body = transaction.request_json().to_string();
                    self.chain
                        .post_bonsai_delegation(body.as_bytes(), control)
                        .await
                        .map_or(DelegationProgress::Cancelled, DelegationProgress::Sent)
                }
                in_block => DelegationProgress::InBlock(in_block),
            },
        )
    }
}
