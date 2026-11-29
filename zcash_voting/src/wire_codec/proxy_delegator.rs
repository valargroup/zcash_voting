//! Conversions between the delegator types of the client API and the proxy
//! module's own types.

use std::fmt;

use crate::{
    proxy::{AllocationPlan, DcShareLayout},
    types::VotingError,
    wire::{
        ProxyAllocationPreview, ProxyAvailability, ProxyAvailabilityKind, ProxyDelegationError,
        ProxyDelegationErrorKind,
    },
};

impl From<ProxyAvailabilityKind> for ProxyAvailability {
    /// The result `kind`, not used elsewhere.
    fn from(kind: ProxyAvailabilityKind) -> Self {
        Self {
            kind,
            used_elsewhere: false,
        }
    }
}

impl ProxyDelegationError {
    /// A failure of `kind`, described by `detail`.
    pub(crate) fn new(kind: ProxyDelegationErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Some(detail.into()),
        }
    }

    /// A failure of kind [`ProxyDelegationErrorKind::Other`].
    pub(crate) fn other(detail: impl Into<String>) -> Self {
        Self::new(ProxyDelegationErrorKind::Other, detail)
    }
}

impl fmt::Display for ProxyDelegationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            ProxyDelegationErrorKind::CannotVerify => "cannot verify",
            ProxyDelegationErrorKind::VoteEnded => "vote ended",
            ProxyDelegationErrorKind::NotEnoughVotingPower => "not enough voting power",
            ProxyDelegationErrorKind::PlanChanged => "plan changed",
            ProxyDelegationErrorKind::AlreadyVoted => "already voted",
            ProxyDelegationErrorKind::RegistrationUnusable => "registration unusable",
            ProxyDelegationErrorKind::KeptShareUnanswered => "kept share unanswered",
            ProxyDelegationErrorKind::Other => "proxy delegation failed",
        };
        match &self.detail {
            Some(detail) => write!(f, "{kind}: {detail}"),
            None => f.write_str(kind),
        }
    }
}

impl std::error::Error for ProxyDelegationError {}

impl From<VotingError> for ProxyDelegationError {
    fn from(error: VotingError) -> Self {
        Self::other(error.to_string())
    }
}

impl From<&AllocationPlan> for ProxyAllocationPreview {
    fn from(plan: &AllocationPlan) -> Self {
        // Both counts are bounded by the number of bundles, whose indexes are
        // `u32`, plus the 8-delegate cap.
        let saturating = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        Self {
            delegations: plan.quotas().to_vec(),
            kept_ballots: plan.kept_ballots(),
            dc_count: saturating(plan.dcs().len()),
            bundle_count: saturating(plan.bundle_count()),
            single_share: plan.layout() == DcShareLayout::SingleShare,
        }
    }
}
