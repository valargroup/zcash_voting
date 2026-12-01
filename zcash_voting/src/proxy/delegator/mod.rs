//! The delegator's client API calls (contracts-v1 §15.1), taking and
//! returning the flat [`crate::wire`] types §15.1 requires of every wallet.
//!
//! In round order: [`availability`] (before [`preview`] and again just before
//! [`commit`], once [`offered`] says the chain's answers are worth fetching),
//! [`preview`], then [`commit`].
//! Every call fails with a [`ProxyDelegationError`](crate::wire::ProxyDelegationError).

mod availability;

pub use super::planner::{commit, preview};
pub use availability::{
    availability, offered, ProxyAvailabilityInputs, CIRCUIT_FINGERPRINTS,
    PROXY_DELEGATION_CHAIN_VERSION, PROXY_DELEGATION_WALLET_VERSION,
};

#[cfg(test)]
pub(crate) use availability::{evaluate_availability, offered_in};
