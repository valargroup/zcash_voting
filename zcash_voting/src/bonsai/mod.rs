//! Voting with ZEC held at Bonsai addresses.
//!
//! Bonsai balances are public, so a round publishes one address list with every
//! eligible address and its balance at the snapshot, and the round commits to
//! the list's root. A wallet downloads the whole list, never asking a server
//! about one address, then:
//!
//! 1. [`RoundAddressList::authenticate`] checks that the signed round ID commits
//!    to the root, because a server that could choose the root could give each
//!    voter a list that singles them out;
//! 2. [`VerifiedAddressList::verify`] checks the download against the round;
//! 3. [`VerifiedAddressList::find`] looks up the wallet's own address locally;
//! 4. [`prepare_delegation`] proves control of the address and saves a VAN for
//!    its whole balance and the exact transaction;
//! 5. [`BonsaiDelegationClient::advance_delegation`] sends it and waits for the receipt;
//! 6. [`crate::RoundDriver`] votes with the VAN as with any imported delegation
//!    and hands the shares to helper servers. Even a last-moment vote keeps all
//!    its shares: one share with the whole balance would point at its address;
//! 7. [`crate::ShareTrackingDriver`] watches the shares and sends lost ones again.
//!    A wallet that closes before a helper has a share can lose that share.
//!
//! A host that casts votes without [`crate::RoundDriver`] must never set
//! `single_share` for one of these votes.
//!
//! Totals are sums of public balances, so a round with few voters can reveal who
//! voted how. A host may want to tell voters.

mod address_list;
mod delegation;
mod field;
mod kept_transaction;
mod round_address_list;
mod round_setup;
mod spending_key;
mod submission;
mod transaction;

pub use address_list::{
    AddressListError, EligibleAddress, VerifiedAddressList, BONSAI_BALLOT_ZATOSHIS,
};
pub use delegation::{
    prepare_delegation, warm_proving_key, BonsaiDelegationError, BonsaiDelegationRequest,
};
pub(crate) use kept_transaction::has_delegation;
pub use round_address_list::{RoundAddressList, RoundAddressListError};
pub use round_setup::RoundSetup;
pub use spending_key::{BonsaiKeyMode, BonsaiSpendingKey, BonsaiSpendingKeyError};
pub use submission::{BonsaiDelegationClient, DelegationProgress, SendReply};
pub use transaction::{DelegationTransaction, DelegationTransactionError};

#[cfg(test)]
mod tests;
