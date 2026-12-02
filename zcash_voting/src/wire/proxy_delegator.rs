//! Delegator types of the client API (proxy delegation contracts-v1 §15.1),
//! with the contract's names. They are flat, as §15.1 requires of every
//! wallet's client types: an answer with several kinds is a kind enum plus
//! the fields each kind fills.

use serde::{Deserialize, Serialize};

/// What the host's participation reader proved about the account's
/// governance nullifiers in the round (plan §4.4 Gov nullifiers, LIV-8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GovNullifierProof {
    /// Non-membership of every one is proven.
    Unspent,
    /// At least one is proven spent.
    Spent,
    /// No proof could be fetched or verified.
    Unavailable,
}

/// Which availability result applies. The first that applies wins, in
/// contract §11.4's order: `Unsupported`, `Paused`, `AlreadyVoted`,
/// `TimingUnavailable`, `VoteEnded`, then `Available`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyAvailabilityKind {
    /// None of the other results applies.
    Available,
    /// The round, the wallet or the chain does not offer proxy delegation.
    Unsupported,
    /// Coordinators paused new delegations on the chain.
    Paused,
    /// The wallet's weight in the round may already be spent.
    AlreadyVoted,
    /// The host has no round timing.
    TimingUnavailable,
    /// The round's vote end has passed.
    VoteEnded,
}

/// Whether the wallet may preview and commit a new allocation in a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyAvailability {
    /// The result.
    pub kind: ProxyAvailabilityKind,
    /// `AlreadyVoted`: the weight was spent from another install. False for
    /// every other kind.
    pub used_elsewhere: bool,
}

/// One delegate the delegator chose and its share of the round's weight.
///
/// `handle` and `address` are the listing's the delegator picked. An entry
/// keeps both for life, so the pre-proving check requires the proven entry at
/// `delegate_index` to hold exactly them, and a lying or stale registry cache
/// cannot redirect the delegation.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyDelegateChoice {
    /// The delegate's registry index, at least 1.
    pub delegate_index: u32,
    /// The delegate's share of the round's weight, in basis points.
    pub percent_bps: u16,
    /// The delegate's canonical X handle, without `@`.
    pub handle: String,
    /// The delegate's address, `sv1…`.
    pub address: String,
}

/// A delegator's request for one round. The delegator votes the weight the
/// choices leave unnamed with ordinary casts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyAllocationRequest {
    /// The round, as 64 lowercase hex characters.
    pub round_id: String,
    /// 1 to 8 choices totalling at most 10,000 basis points, in the order
    /// the delegator listed them.
    pub choices: Vec<ProxyDelegateChoice>,
}

/// One delegate's whole-ballot quota in a preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyPreviewDelegation {
    /// The delegate's registry index.
    pub delegate_index: u32,
    /// The ballots the delegate receives.
    pub ballots: u64,
}

/// The planner's exact split of a request; nothing is recorded. A commit
/// takes the preview the delegator confirmed and requires the same split.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyAllocationPreview {
    /// Each choice's quota, in request order.
    pub delegations: Vec<ProxyPreviewDelegation>,
    /// The ballots the delegator keeps.
    pub kept_ballots: u64,
    /// The delegation commitments the plan creates.
    pub dc_count: u32,
    /// The bundles that carry a DC: one batch each.
    pub bundle_count: u32,
    /// The batches use the one-share last-moment layout.
    pub single_share: bool,
}

/// Where one delegation stands. The DC share rules behind these stages are
/// in `docs/helper_submission_invariants.md`, "Delegation commitment shares".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyDelegationStage {
    /// Committed, and its batch is not submitted yet.
    Preparing,
    /// Its batch is submitted and has not landed.
    Submitting,
    /// Its batch landed, and some share is not handed off yet.
    Included,
    /// Every share is handed off to the helpers. It stays here after the vote
    /// end, whether or not an immediate share 0's reveal was confirmed.
    HandedOff,
    /// The delegation will not count: voting ended before it was handed off.
    NotCounted,
}

/// Where the round stands on chain, from the status the host last read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyRoundPhase {
    /// `PENDING` or `ACTIVE`: ballots and shares may still land.
    Active,
    /// `TALLYING` or `FINALIZED`. Each pool was counted or dropped.
    Closed,
}

/// Which view of a chosen delegate's published ballot applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateBallotKind {
    /// The round is active and no ballot landed.
    NoBallotYet,
    /// The round is active and the ballot landed.
    Submitted,
    /// The tally transition counted the delegate's pool into this ballot.
    Counted,
    /// No ballot landed before the tally, so the pool was not counted.
    NotCounted,
}

/// A chosen delegate's ballot as published for the round.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DelegateBallotView {
    /// Which view applies.
    pub kind: DelegateBallotKind,
    /// `Submitted` and `Counted`: one option per proposal, in proposal
    /// order. Empty for the other kinds.
    pub options: Vec<u32>,
}

/// One chosen delegate's delegation.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyDelegationView {
    /// The delegate's registry index.
    pub delegate_index: u32,
    /// The delegate's X handle, without `@`.
    pub handle: String,
    /// The ballots in its DCs.
    pub ballots: u64,
    /// Where the delegation stands.
    pub stage: ProxyDelegationStage,
    /// The delegate's ballot as published, or `None` when the status was
    /// read without the round's ballot list.
    pub ballot: Option<DelegateBallotView>,
}

/// The round's committed allocation, from one snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyAllocationStatus {
    /// One view per chosen delegate, in request order.
    pub delegations: Vec<ProxyDelegationView>,
    /// The ballots the wallet votes itself.
    pub kept_ballots: u64,
    /// The chain refused a sent batch's last attempt. The job keeps sending
    /// it until it lands or voting ends.
    pub refused_by_chain: bool,
    /// Every landed DC's share sent at once (share 0 planned with
    /// `submit_at = 0`) has its reveal confirmed; true when none was sent at
    /// once.
    pub immediate_reveals_confirmed: bool,
}

/// What a committed allocation's status means for its delegation job, the
/// first that applies in this order (see `ProxyAllocationStatus::outcome`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyAllocationOutcome {
    /// Every delegation is handed off and every share sent at once is
    /// revealed.
    Complete,
    /// The round closed with a delegation not handed off.
    NotCounted,
    /// The vote end passed first.
    Expired,
    /// The chain refused a sent batch; the job sends it again until it lands
    /// or voting ends.
    Refused,
    /// The least advanced delegation is still being proved.
    Preparing,
    /// The least advanced delegation's batch is on the wire.
    Submitting,
    /// Every batch landed and shares are being handed off or revealed.
    HandingOff,
}

/// The failures the delegator's screens tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyDelegationErrorKind {
    /// A chosen delegate's entry could not be proven.
    CannotVerify,
    /// The round's vote end has passed on the host clock.
    VoteEnded,
    /// The wallet holds fewer ballots than delegates chosen.
    NotEnoughVotingPower,
    /// The plan changed since its preview.
    PlanChanged,
    /// A vote may already have spent a bundle's VAN.
    AlreadyVoted,
    /// A bundle's registration failed, so no proxy batch can use it.
    RegistrationUnusable,
    /// The plan keeps ballots, but the kept share's answers are not recorded
    /// for every proposal. Answer them or delegate every ballot.
    KeptShareUnanswered,
    /// Any other failure.
    Other,
}

/// A failed delegator call.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProxyDelegationError {
    /// What failed.
    pub kind: ProxyDelegationErrorKind,
    /// Diagnostic text, never shown to people for a known kind.
    pub detail: Option<String>,
}
