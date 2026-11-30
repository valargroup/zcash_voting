//! Helper-share confirmation and recovery loop.
//!
//! [`share_policy`](crate::share_policy) decides *when* a share should be
//! checked or retried, and [`share`](crate::share) stores the result. This
//! module is the part in between: it asks helpers what they know, decides what
//! their answers mean, and drives the durable state forward.
//!
//! [`track_pending_shares`] performs one pass.
//! [`share_tracking_drive`](crate::share_tracking_drive) repeats it on the
//! cadence each pass computes, so a wallet keeps only what it alone can
//! observe — app lock and account or round identity — surfaced through the
//! `cancel` callback. Calling this directly is still supported for a single
//! pass, and makes the caller responsible for the cadence again.
//!
//! # Trust model
//!
//! Helper responses are authenticated only by the host transport's connection
//! to configured endpoints. They are not chain proofs. This module requires
//! matching `confirmed` replies from two distinct currently configured helpers
//! before persisting confirmation when the fleet has at least two members. A
//! one-helper fleet necessarily uses its only configured helper. The configured
//! fleet is therefore the trusted quorum for the share nullifier's global
//! on-chain state.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    helper::client::{HelperClient, HelperFleetPreflight},
    round::VotingDb,
    share,
    share_policy::{
        effective_share_submission_target_count, is_share_ready_for_status_check,
        is_share_resubmission_window_open, next_tracking_delay_seconds, should_resubmit_share,
        ShareSchedule, ShareSubmissionPlan, ShareTimingPolicy,
    },
    types::{ShareDelegationRecord, VotingError},
};

/// Maximum helper status requests in flight for one share.
pub const SHARE_STATUS_MAX_CONCURRENT_POLLS: usize = 4;
/// Maximum wall-clock time one share may consume while seeking confirmation.
pub const SHARE_STATUS_POLL_BUDGET_MILLISECONDS: u64 = 10_000;
/// Interval for observing caller cancellation while helper tasks are pending.
const SHARE_STATUS_CANCEL_CHECK_MILLISECONDS: u64 = 50;
/// Interval for observing caller cancellation while waiting for a share lock.
const SHARE_OPERATION_LOCK_CANCEL_CHECK_MILLISECONDS: u64 = 50;

const _: () = assert!(SHARE_STATUS_MAX_CONCURRENT_POLLS > 0);
const _: () = assert!(SHARE_STATUS_POLL_BUDGET_MILLISECONDS > 0);
const _: () = assert!(SHARE_STATUS_CANCEL_CHECK_MILLISECONDS > 0);
const _: () = assert!(SHARE_OPERATION_LOCK_CANCEL_CHECK_MILLISECONDS > 0);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShareOperationLockKey {
    wallet_id: String,
    round_id: String,
    share: ShareKey,
}

static SHARE_OPERATION_LOCKS: LazyLock<
    Mutex<HashMap<ShareOperationLockKey, Weak<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(|| Mutex::new(HashMap::new()));

async fn lock_share_operation(
    scope: &share::ShareOperationScope,
    round_id: &str,
    share: ShareKey,
) -> Result<tokio::sync::OwnedMutexGuard<()>, VotingError> {
    let key = ShareOperationLockKey {
        wallet_id: scope.wallet_id().to_string(),
        round_id: round_id.to_string(),
        share,
    };
    let lock = {
        let mut locks = SHARE_OPERATION_LOCKS
            .lock()
            .map_err(|e| VotingError::Internal {
                message: format!("helper-share operation lock registry poisoned: {e}"),
            })?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(key, Arc::downgrade(&lock));
            lock
        }
    };
    Ok(lock.lock_owned().await)
}

/// Takes the process-wide operation lock of `share`, or returns `None` once
/// `cancel` fires while waiting for it.
pub(crate) async fn lock_share_operation_or_cancel(
    scope: &share::ShareOperationScope,
    round_id: &str,
    share: ShareKey,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    observations: &crate::ObservationScope,
) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, VotingError> {
    let wait = observations.stage("helper::share_lock_wait");
    let admission = async {
        let lock = lock_share_operation(scope, round_id, share);
        tokio::pin!(lock);

        loop {
            if cancel() {
                return Ok(None);
            }
            tokio::select! {
                biased;
                result = &mut lock => return result.map(Some),
                _ = tokio::time::sleep(Duration::from_millis(
                    SHARE_OPERATION_LOCK_CANCEL_CHECK_MILLISECONDS,
                )) => {}
            }
        }
    }
    .await;
    wait.finish(
        match &admission {
            Ok(Some(_)) => crate::ObservationOutcome::Succeeded,
            Ok(None) => crate::ObservationOutcome::Cancelled,
            Err(_) => crate::ObservationOutcome::Failed,
        },
        admission
            .as_ref()
            .err()
            .map(crate::observability::voting_error_kind),
    );
    admission
}

/// The commitment a helper share belongs to, within its bundle: a vote, or a
/// delegation commitment (DC) named by its slot, since every DC's shares
/// reveal into proposal 0.
///
/// It serializes as its one field, `proposal_id` or `dc_slot`, so a vote's
/// step serializes as it did before DCs existed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CommitmentRef {
    /// The vote commitment for `proposal_id`.
    Vote {
        /// The proposal the vote is for.
        proposal_id: u32,
    },
    /// The DC in slot `dc_slot` of the bundle's proxy batch.
    Proxy {
        /// The DC's slot, below [`MAX_DC_SLOTS`](crate::proxy::MAX_DC_SLOTS).
        dc_slot: u8,
    },
}

impl CommitmentRef {
    /// The proposal a vote commitment is for; `None` for a DC.
    pub const fn proposal_id(&self) -> Option<u32> {
        match self {
            Self::Vote { proposal_id } => Some(*proposal_id),
            Self::Proxy { .. } => None,
        }
    }
}

/// Identifies one helper share within a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShareKey {
    /// Index of the bundle that owns the share.
    pub bundle_index: u32,
    /// The commitment within that bundle that contains the share.
    pub commitment: CommitmentRef,
    /// Position of the share within that commitment.
    pub share_index: u32,
}

impl ShareKey {
    /// Share `share_index` of `bundle_index`'s vote for `proposal_id`.
    pub const fn vote(bundle_index: u32, proposal_id: u32, share_index: u32) -> Self {
        Self {
            bundle_index,
            commitment: CommitmentRef::Vote { proposal_id },
            share_index,
        }
    }

    /// Share `share_index` of the DC in `bundle_index`'s slot `dc_slot`.
    pub const fn proxy(bundle_index: u32, dc_slot: u8, share_index: u32) -> Self {
        Self {
            bundle_index,
            commitment: CommitmentRef::Proxy { dc_slot },
            share_index,
        }
    }
}

/// What the timing policy says should happen to a share right now.
///
/// This replaces the historical bitmask, which forced every wallet to hardcode
/// `flags & 1` / `flags & 2` against constants it could not see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ShareTrackingFlags {
    /// Enough time has passed since submission to ask helpers about the share.
    pub ready_for_status_check: bool,
    /// The share has gone unconfirmed long enough to warrant another helper.
    pub overdue_for_retry: bool,
}

impl ShareTrackingFlags {
    /// Returns true when this share needs no work in the current pass.
    pub fn is_idle(&self) -> bool {
        !self.ready_for_status_check && !self.overdue_for_retry
    }
}

/// Returns the tracking flags for one share.
///
/// `vote_end_time_seconds` is optional because some rounds have no usable end
/// time yet. Without it a share can still be status-checked but is never
/// treated as overdue: the overdue threshold is a fraction of the remaining
/// vote window, so with no window there is nothing to measure against, and
/// guessing would resubmit shares that are merely young.
pub fn share_tracking_flags(
    share: &(impl ShareSchedule + ?Sized),
    now_seconds: u64,
    vote_end_time_seconds: Option<u64>,
    policy: ShareTimingPolicy,
) -> ShareTrackingFlags {
    ShareTrackingFlags {
        ready_for_status_check: is_share_ready_for_status_check(share, now_seconds, policy),
        overdue_for_retry: vote_end_time_seconds
            .is_some_and(|vote_end| should_resubmit_share(share, now_seconds, vote_end, policy)),
    }
}

/// One helper contacted during recovery and the share it accepted or may have
/// accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResubmittedShare {
    /// Durable identity of the recovered share.
    pub share: ShareKey,
    /// Canonical URL of the helper contacted by recovery.
    pub server_url: String,
}

/// Results of an initial fan-out across helper servers.
///
/// [`crate::vote::ConfirmedVote::submit_prepared_shares`] journals every
/// attempt and outcome before this report is returned, so callers must not
/// treat it as pending persistence.
/// Outcome-unknown attempts do not count toward `target_count` because the
/// current status endpoint reports confirmation evidence, not possession. A
/// completed ambiguous attempt remains overdue-only; a process-interrupted
/// attempt may be retried once per pass through the duplicate-safe endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareSubmissionReport {
    /// Helpers that definitively accepted the share.
    pub accepted_urls: Vec<String>,
    /// Helpers that may have accepted the share, including attempts interrupted
    /// before their outcome was durably classified.
    pub ambiguous_urls: Vec<String>,
    /// Desired number of definite helper placements.
    pub target_count: usize,
}

/// Strength of the initial helper-placement guarantee retained on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharePlacementGuarantee {
    /// The complete commitment-wide plan was persisted before its first POST.
    Strict,
    /// Delivery began under an older SDK that did not persist the full plan.
    LegacyBestEffort,
}

/// Complete persisted initial-delivery plan for one committed vote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareDeliveryPlan {
    /// Immutable fleet against which this plan and its original target are validated.
    pub configured_server_urls: Vec<String>,
    pub share_plans: Vec<ShareSubmissionPlan>,
    pub placement_guarantee: SharePlacementGuarantee,
}

/// Inputs for preparing and durably storing a complete delivery plan.
pub struct ShareDeliveryPlanningParams<'a> {
    pub fleet: &'a HelperFleetPreflight,
    pub now_seconds: u64,
    pub vote_end_time_seconds: u64,
    pub last_moment_buffer_seconds: Option<u64>,
    /// Complete proposal roster from the authenticated round configuration.
    ///
    /// Planning requires a durable terminal ballot intent for every entry and
    /// derives the round's single immediate share internally.
    pub proposal_ids: &'a [u32],
}

/// Inputs for executing a previously persisted complete plan.
pub struct ShareDeliverySubmissionParams<'a> {
    /// Complete current fleet eligible to receive helper-share requests.
    ///
    /// This may differ from the persisted planning fleet. Removed helpers are
    /// not contacted, while added helpers are eligible as fallbacks.
    pub configured_server_urls: &'a [String],
    pub now_seconds: u64,
}

/// Durable outcome for one share processed by a batch submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareDeliveryOutcome {
    pub share_index: u32,
    pub submission: ShareSubmissionReport,
}

/// Results of one commitment-wide initial-delivery pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareBatchDeliveryReport {
    /// Processed shares, including those without any definite acceptance.
    pub deliveries: Vec<ShareDeliveryOutcome>,
    /// Shares without a completed task; this is not a placement-success measure.
    pub pending_share_indices: Vec<u32>,
    pub cancelled: bool,
    pub placement_guarantee: SharePlacementGuarantee,
}

/// A delivery pass that ended in an error.
///
/// Shares are delivered concurrently, so by the time one share's journaling
/// or storage fails, sibling shares may already have been accepted or
/// ambiguously dispatched. `partial` is the report over those siblings
/// (the failed share and any not yet attempted are pending); it is `None`
/// when the pass failed before any share was attempted.
#[derive(Debug)]
pub(crate) struct ShareDeliveryFailure {
    pub error: VotingError,
    pub partial: Option<ShareBatchDeliveryReport>,
}

impl std::fmt::Display for ShareDeliveryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for ShareDeliveryFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Assembles the batch report from per-share results.
///
/// `Ok(Some(outcome))` is a processed share, `Ok(None)` a share skipped by
/// cancellation, and `Err` a share whose delivery could not be journaled.
/// Every share in `share_indices` without an outcome is reported pending.
/// The first error, if any, is returned together with the report over the
/// shares that did complete, so their network effects are not lost.
pub(crate) fn batch_delivery_report(
    results: Vec<Result<Option<ShareDeliveryOutcome>, VotingError>>,
    share_indices: impl IntoIterator<Item = u32>,
    cancelled: bool,
    placement_guarantee: SharePlacementGuarantee,
) -> Result<ShareBatchDeliveryReport, ShareDeliveryFailure> {
    let mut completed = Vec::new();
    let mut first_error = None;
    for result in results {
        match result {
            Ok(Some(outcome)) => completed.push(outcome),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    completed.sort_by_key(|delivery| delivery.share_index);
    let completed_indices = completed
        .iter()
        .map(|delivery| delivery.share_index)
        .collect::<std::collections::HashSet<_>>();
    let pending_share_indices = share_indices
        .into_iter()
        .filter(|share_index| !completed_indices.contains(share_index))
        .collect();
    let report = ShareBatchDeliveryReport {
        deliveries: completed,
        pending_share_indices,
        cancelled,
        placement_guarantee,
    };
    match first_error {
        None => Ok(report),
        Some(error) => Err(ShareDeliveryFailure {
            error,
            partial: Some(report),
        }),
    }
}

/// Crate-internal per-share request used by the commitment-wide executor.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CommittedShareSubmissionRequest<'a> {
    pub share_index: u32,
    pub plan: &'a ShareSubmissionPlan,
    pub planning_server_urls: &'a [String],
    pub configured_server_urls: &'a [String],
    pub now_seconds: u64,
}

/// A freshly built share plus the durable identity used internally to journal each POST.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InitialShareSubmissionParams<'a> {
    pub round_id: &'a str,
    pub bundle_index: u32,
    pub proposal_id: u32,
    pub share_index: u32,
    pub share_wire_json: &'a str,
    #[cfg(test)]
    pub planned_servers: &'a [String],
    #[cfg(test)]
    pub fallback_servers: &'a [String],
    pub target_count: usize,
    pub submit_at: u64,
    pub now_seconds: u64,
}

/// What one tracking pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareTrackingReport {
    /// Unconfirmed shares the round held when this pass began, once the pass
    /// got far enough to look.
    ///
    /// What the pass set out to track, before it learned anything. `Some(0)`
    /// means the round owed nothing at that moment — the one thing the other
    /// fields cannot establish, because a pass that confirms nothing and
    /// resubmits nothing looks identical whether it had no share to walk or
    /// walked one another task confirmed underneath it.
    ///
    /// `None` means the pass never made the observation: it failed validating
    /// the helper fleet or reading the round's shares, before it could know
    /// what was owed. That is not the same as owing nothing, and a caller must
    /// not read it as such.
    pub unconfirmed_at_entry: Option<u32>,
    /// Shares durably marked confirmed during this pass.
    pub confirmed: Vec<ShareKey>,
    /// DC shares this pass recorded as handed off: their reachable target
    /// of configured helpers now holds them. The last one of a round can
    /// clear `RoundPlan::has_proxy_work` with no reveal confirmed, so a
    /// host reloads its plan on these too.
    pub handed_off: Vec<ShareKey>,
    /// Shares that reached a new helper during this pass.
    pub resubmitted: Vec<ResubmittedShare>,
    /// Recovery attempts whose helper acceptance outcome remains unknown.
    pub ambiguous: Vec<ResubmittedShare>,
    /// Shares skipped because their recovery material is missing.
    ///
    /// These cannot be repaired by retrying; a wallet should surface them
    /// rather than spin on them.
    pub unrecoverable: Vec<ShareKey>,
    /// True when the pass stopped early because `cancel` fired.
    pub cancelled: bool,
    /// Seconds to wait before the next pass, or `None` when nothing is pending.
    pub next_delay_seconds: Option<u64>,
}

/// A tracking pass that failed, with what it had already done durably.
///
/// A pass is not atomic: it walks a round's unconfirmed shares in order and
/// commits each confirmation and retained recovery attempt as it makes it. An
/// error therefore means "the walk stopped here", not "nothing happened", and
/// `partial` is what did.
#[derive(Debug)]
pub(crate) struct FailedTrackingPass {
    pub(crate) error: VotingError,
    /// Effects committed before the error. Its `unrecoverable` and
    /// `next_delay_seconds` are meaningless — the walk did not reach every
    /// share, and the delay is computed only once it does — and its
    /// `unconfirmed_at_entry` is absent when the pass failed before looking.
    pub(crate) partial: ShareTrackingReport,
}

/// Inputs for a focused confirmation check over one durable helper share.
///
/// Unlike [`ShareTrackingParams`], this request never replenishes or
/// resubmits a share and does not walk other shares in the round. It is meant
/// for a foreground completion gate that needs the same configured-helper
/// quorum and generation binding as [`track_pending_shares`].
pub struct ShareConfirmationParams<'a> {
    /// Round that owns `share`.
    pub round_id: &'a str,
    /// Exact durable share key to check.
    pub share: ShareKey,
    /// Complete helper fleet currently configured for this wallet.
    pub configured_server_urls: &'a [String],
    /// Unix time used for process-local helper health ordering.
    pub now_seconds: u64,
}

/// Result of one focused helper-share confirmation check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShareConfirmationReport {
    /// True when this call observed the configured-helper quorum and durably
    /// confirmed the exact share generation, or found it already confirmed.
    pub confirmed: bool,
    /// True when caller cancellation stopped the check.
    pub cancelled: bool,
}

/// Inputs for one tracking pass.
pub struct ShareTrackingParams<'a> {
    /// Round whose unconfirmed shares should be tracked.
    pub round_id: &'a str,
    /// Helper URLs currently configured for this wallet.
    ///
    /// A share's persisted `sent_to_urls` is intersected with this list, so a
    /// helper dropped from config is neither polled nor counted.
    /// The list must be nonempty, canonicalizable, and canonically distinct.
    pub configured_server_urls: &'a [String],
    /// Unix time at the start of this tracking pass.
    pub now_seconds: u64,
    /// Unix vote-end time used to derive retry and cutoff windows.
    ///
    /// Without it, tracking can poll but does not classify shares as overdue.
    pub vote_end_time_seconds: Option<u64>,
    /// Timing thresholds used for polling, retry, and cutoff decisions.
    pub policy: ShareTimingPolicy,
    /// The round voting hotkey's stored secret, which a DC share is derived
    /// from again to be planned, delivered or resent.
    ///
    /// Without it the pass still polls and confirms DC shares but never
    /// plans or sends one. Vote shares are rebuilt from their stored
    /// recovery material and need no secret.
    pub round_hotkey_seed: Option<&'a [u8]>,
    /// The round's last-moment buffer when its timing is authenticated
    /// ([`last_moment_buffer_seconds`](crate::share::policy::last_moment_buffer_seconds)).
    /// With the hotkey, a pass plans a landed DC that has no plan yet, as
    /// its batch's step would have, and this schedules its shares; without
    /// it they are all sent at once.
    pub last_moment_buffer_seconds: Option<u64>,
    #[cfg(test)]
    pub(crate) random_bytes: &'a (dyn Fn(usize) -> Vec<u8> + Send + Sync),
}

/// Fills `len` bytes from the operating system CSPRNG.
pub(crate) fn os_random_bytes(len: usize) -> Vec<u8> {
    use rand::RngCore as _;

    let mut bytes = vec![0u8; len];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes
}

/// Plans `share_count` shares across `fleet`'s ranked helpers, preferring
/// its ready ones (see `plan_share_submissions_with_preferred_servers`).
/// It draws the `submit_at` bytes and then the server order bytes from
/// [`os_random_bytes`], each exactly as many as the plan needs.
pub(crate) fn plan_shares_with_os_entropy(
    share_count: usize,
    fleet: &HelperFleetPreflight,
    now_seconds: u64,
    vote_end_time_seconds: u64,
    last_moment_buffer_seconds: Option<u64>,
    single_share: bool,
    immediate_share_index: Option<u32>,
) -> Result<Vec<ShareSubmissionPlan>, VotingError> {
    let required = crate::share_policy::share_submission_random_bytes_required(
        share_count,
        fleet.ranked_server_urls().len(),
        now_seconds,
        vote_end_time_seconds,
        last_moment_buffer_seconds,
        single_share,
    );
    let submit_at_random_bytes = os_random_bytes(required.submit_at_random_bytes);
    let server_random_bytes = os_random_bytes(required.server_random_bytes);
    crate::share_policy::plan_share_submissions_with_preferred_servers(
        share_count,
        fleet.ranked_server_urls(),
        fleet.ready_server_count(),
        now_seconds,
        vote_end_time_seconds,
        last_moment_buffer_seconds,
        single_share,
        immediate_share_index,
        &submit_at_random_bytes,
        &server_random_bytes,
    )
}

mod configured_fleet;
mod confirmation;
mod delivery_plan;
mod delivery_progress;
mod immediate_designation;
mod initial_delivery;
mod post_capacity;
mod recovery;
mod tracked_share;

pub(crate) use delivery_plan::{
    load_delivery_plans, lowest_bundle_with_vote_share_plan, prepare_share_delivery_plan,
    DeliveryPlanRequest,
};
pub(crate) use delivery_progress::{delivery_progress, DeliveryProgress};

pub(crate) use configured_fleet::ConfiguredHelperFleet;
#[cfg(test)]
use confirmation::{finish_expired_polls, poll_share_helpers_with_budget};
use confirmation::{poll_share_helpers, ShareStatusOutcome};
pub(crate) use immediate_designation::round_immediate_share;
#[cfg(test)]
use initial_delivery::submit_share_to_helpers;
use initial_delivery::VoteShareJournal;
pub(crate) use initial_delivery::{
    dispatch_share_to_canonical_helpers, submit_committed_share_to_helpers, ShareAttemptJournal,
    ShareFanOut,
};
use recovery::{
    resubmit_to_next_helper, ResubmissionCandidates, ResubmissionSchedule, ResubmitOutcome,
    ResubmitRequest,
};
pub(crate) use tracked_share::{ResendPayload, TrackedShare};

/// Polls and, on quorum, confirms exactly one durable helper share.
///
/// This focused path intentionally bypasses the normal status-check grace: a
/// foreground flow calls it only after the vote transaction is confirmed and
/// the immediate share has been delivered. It still enforces the same
/// configured-fleet trust boundary, health ordering, four-request concurrency
/// limit, ten-second total status budget, cancellable per-share lock, and
/// generation-qualified confirmation write as [`track_pending_shares`]. It
/// never performs recovery POSTs and never inspects unrelated shares.
///
/// # Errors
///
/// Returns [`VotingError::InvalidInput`] when the helper fleet is invalid or
/// the requested durable share does not exist. Storage errors are returned
/// unchanged.
pub async fn confirm_pending_share(
    db: &VotingDb,
    params: &ShareConfirmationParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareConfirmationReport, VotingError> {
    observe_confirm_pending_share(db, params, client, cancel).await
}

pub(crate) async fn observe_confirm_pending_share(
    db: &VotingDb,
    params: &ShareConfirmationParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareConfirmationReport, VotingError> {
    let observations = client.observation_scope();
    observations.bind_round_id(params.round_id);
    let attributed = observations.attributed(crate::ObservationAttribution {
        bundle_index: Some(params.share.bundle_index),
        proposal_id: params.share.commitment.proposal_id(),
        share_index: Some(params.share.share_index),
    });
    let stage = attributed.stage("helper::confirm_pending_share");
    let observed_client = client.observing(stage.scope());
    let client = &observed_client;
    let operation_result: Result<ShareConfirmationReport, VotingError> = async {
        let scope = share::ShareOperationScope::capture(db);
        let configured_fleet = ConfiguredHelperFleet::new(params.configured_server_urls)?;
        let observed_client = client.observing(
            &client
                .observation_scope()
                .with_helper_fleet(configured_fleet.urls()),
        );
        let client = &observed_client;
        match params.share.commitment {
            CommitmentRef::Vote { proposal_id } => {
                let key = params.share;
                let share = share::get_delegation_for_scope(
                    db,
                    &scope,
                    params.round_id,
                    key.bundle_index,
                    proposal_id,
                    key.share_index,
                )?
                .ok_or_else(|| VotingError::InvalidInput {
                    message: format!(
                        "helper share not found: round={}, bundle={}, proposal={}, share={}",
                        params.round_id, key.bundle_index, proposal_id, key.share_index
                    ),
                })?;
                let tracked = VoteShareJournal::new(db, &scope, params.round_id, share);
                confirm_stored_share(
                    &scope,
                    params,
                    configured_fleet.urls(),
                    client,
                    cancel,
                    &tracked,
                )
                .await
            }
            CommitmentRef::Proxy { dc_slot } => {
                let tracked = crate::proxy::shares::stored_dc_share(db, &scope, params, dc_slot)?;
                confirm_stored_share(
                    &scope,
                    params,
                    configured_fleet.urls(),
                    client,
                    cancel,
                    &tracked,
                )
                .await
            }
        }
    }
    .await;
    let outcome = match &operation_result {
        Err(_) => crate::ObservationOutcome::Failed,
        Ok(report) if report.cancelled => crate::ObservationOutcome::Cancelled,
        Ok(report) if !report.confirmed => crate::ObservationOutcome::Pending,
        Ok(_) => crate::ObservationOutcome::Succeeded,
    };
    stage.finish(
        outcome,
        operation_result
            .as_ref()
            .err()
            .map(crate::observability::voting_error_kind),
    );
    operation_result
}

/// Runs this workflow with optional per-call diagnostics, including on errors.
pub async fn confirm_pending_share_with_report(
    db: &VotingDb,
    params: &ShareConfirmationParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    options: Option<crate::ObservabilityOptions>,
) -> crate::OperationReport<Result<ShareConfirmationReport, VotingError>> {
    let invocation = crate::ObservationScope::new(options).invocation();
    let observed_client = client.observing(invocation.scope());
    let operation_result =
        observe_confirm_pending_share(db, params, &observed_client, cancel).await;
    let outcome = match &operation_result {
        Err(_) => crate::ObservationOutcome::Failed,
        Ok(report) if report.cancelled => crate::ObservationOutcome::Cancelled,
        Ok(report) if !report.confirmed => crate::ObservationOutcome::Pending,
        Ok(_) => crate::ObservationOutcome::Succeeded,
    };
    invocation.complete("confirm_pending_share", outcome, operation_result)
}

/// The parts of a stored helper share, vote or DC, that confirmation and
/// tracking read.
pub(crate) trait StoredShare: ShareSchedule {
    /// The reveal nullifier helpers report the share's status under.
    fn reveal_nullifier(&self) -> &[u8];
    /// The definite acceptances the plan aims for.
    fn target_count(&self) -> u32;
    /// Helpers that definitely accepted the share.
    fn sent_to_urls(&self) -> &[String];
    /// Helpers whose acceptance is unknown.
    fn ambiguous_urls(&self) -> &[String];
    /// Helpers reserved before a POST whose outcome is not yet recorded.
    fn attempting_urls(&self) -> &[String];
    /// The helpers a pass tries before the rest of the fleet, as the
    /// share's initial delivery does: a DC share's planned helpers, which
    /// keep the plan's per-helper spread. A vote share names none.
    fn planned_helpers(&self) -> &[String] {
        &[]
    }
    /// Whether a pass records the share's hand-off once its reachable
    /// target holds it: a DC share not yet handed off. A vote share has no
    /// hand-off.
    fn awaits_hand_off(&self) -> bool {
        false
    }
}

impl StoredShare for ShareDelegationRecord {
    fn reveal_nullifier(&self) -> &[u8] {
        &self.nullifier
    }

    fn target_count(&self) -> u32 {
        self.target_count
    }

    fn sent_to_urls(&self) -> &[String] {
        &self.sent_to_urls
    }

    fn ambiguous_urls(&self) -> &[String] {
        &self.ambiguous_urls
    }

    fn attempting_urls(&self) -> &[String] {
        &self.attempting_urls
    }
}

/// [`confirm_pending_share`] for one stored share, vote or DC, as `tracked`
/// was loaded.
///
/// Waits for the share's operation lock, then reloads it and returns an
/// unconfirmed report when the share is gone or has a new nullifier.
/// Otherwise see [`poll_and_confirm_share`], with the share's
/// [`TrackedShare::mark_confirmed`].
pub(crate) async fn confirm_stored_share(
    scope: &share::ShareOperationScope,
    params: &ShareConfirmationParams<'_>,
    configured_urls: &[String],
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    tracked: &impl TrackedShare,
) -> Result<ShareConfirmationReport, VotingError> {
    let Some(_operation_guard) = lock_share_operation_or_cancel(
        scope,
        params.round_id,
        params.share,
        cancel,
        &client.observation_scope(),
    )
    .await?
    else {
        return Ok(ShareConfirmationReport {
            cancelled: true,
            ..ShareConfirmationReport::default()
        });
    };

    let Some(share) = tracked.reload()? else {
        return Ok(ShareConfirmationReport::default());
    };

    poll_and_confirm_share(
        params.round_id,
        &share,
        configured_urls,
        client,
        params.now_seconds,
        cancel,
        || tracked.mark_confirmed(),
    )
    .await
}

/// Returns a confirmed report at once when `share` is already confirmed.
/// Otherwise polls the configured fleet for its reveal and, on the quorum,
/// calls `mark_confirmed`, whose result is the report's `confirmed`.
async fn poll_and_confirm_share(
    round_id: &str,
    share: &impl StoredShare,
    configured_urls: &[String],
    client: &HelperClient,
    now_seconds: u64,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    mark_confirmed: impl FnOnce() -> Result<bool, VotingError>,
) -> Result<ShareConfirmationReport, VotingError> {
    let observations = client.observation_scope();
    if share.is_confirmed() {
        observations
            .stage("helper::confirmation_reused")
            .finish(crate::ObservationOutcome::Reused, None);
        return Ok(ShareConfirmationReport {
            confirmed: true,
            cancelled: false,
        });
    }

    let share_id = hex::encode(share.reveal_nullifier());
    let quorum = observations.stage("helper::confirmation_quorum");
    let observed_client = client.observing(quorum.scope());
    let polled = poll_share_helpers(
        &observed_client,
        round_id,
        &share_id,
        configured_urls,
        now_seconds,
        cancel,
    )
    .await;
    quorum.finish(
        match polled {
            ShareStatusOutcome::ConfiguredHelperQuorumObserved => {
                crate::ObservationOutcome::Succeeded
            }
            ShareStatusOutcome::ConfiguredHelperQuorumNotObserved => {
                crate::ObservationOutcome::Pending
            }
            ShareStatusOutcome::Cancelled => crate::ObservationOutcome::Cancelled,
        },
        None,
    );
    match polled {
        ShareStatusOutcome::Cancelled => Ok(ShareConfirmationReport {
            confirmed: false,
            cancelled: true,
        }),
        ShareStatusOutcome::ConfiguredHelperQuorumNotObserved => {
            Ok(ShareConfirmationReport::default())
        }
        ShareStatusOutcome::ConfiguredHelperQuorumObserved => {
            let persistence = observations.stage("helper::persist_confirmation");
            let confirmed = mark_confirmed();
            persistence.finish(
                match &confirmed {
                    Ok(true) => crate::ObservationOutcome::Succeeded,
                    Ok(false) => crate::ObservationOutcome::Pending,
                    Err(_) => crate::ObservationOutcome::Failed,
                },
                confirmed
                    .as_ref()
                    .err()
                    .map(crate::observability::voting_error_kind),
            );
            let confirmed = confirmed?;
            Ok(ShareConfirmationReport {
                confirmed,
                cancelled: false,
            })
        }
    }
}

/// Runs one confirm-or-retry pass over a round's unconfirmed shares: its
/// vote shares, then the handed-off shares of its landed DCs.
///
/// For each unconfirmed share, in persisted order:
///
/// 1. Compute [`ShareTrackingFlags`] and the configured definite placement.
/// 2. When ready, poll the current configured fleet for global on-chain
///    confirmation. `pending` never proves helper possession, so ambiguous
///    attempts remain ambiguous.
/// 3. When two distinct configured helpers report confirmation—or the only
///    configured helper in a one-helper fleet does—persist the exact-generation
///    confirmation and move on.
/// 4. Before the vote-end cutoff, when overdue or below the desired placement,
///    walk a health-aware randomized resubmission order and durably retain each
///    attempt before contacting another helper. Early replenishment preserves
///    the persisted `submit_at`, preferring untried helpers before interrupted
///    attempts. Explicit ambiguity remains overdue-only. Overdue recovery uses
///    zero so helpers act immediately and may also retry ambiguous or accepted
///    helpers, converging through helper-side duplicate detection.
///
/// `cancel` is polled between every helper and every share. When it fires the
/// pass returns what it has already durably recorded with
/// [`ShareTrackingReport::cancelled`] set; nothing is rolled back, because
/// every effect recorded so far actually happened.
///
/// # Errors
///
/// Returns [`VotingError::InvalidInput`] when the configured fleet is empty,
/// contains canonical duplicates, or any URL fails
/// [`crate::helper::url::canonicalize_helper_base_url`]. The complete trust
/// boundary is validated before storage or network effects. Storage failures
/// are returned unchanged.
///
pub async fn track_pending_shares(
    db: &VotingDb,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareTrackingReport, VotingError> {
    observe_track_pending_shares(db, params, client, cancel).await
}

pub(crate) async fn observe_track_pending_shares(
    db: &VotingDb,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareTrackingReport, VotingError> {
    let observations = client.observation_scope();
    observations.bind_round_id(params.round_id);
    let stage = observations.stage("helper::track_pending_shares");
    let observed_client = client.observing(stage.scope());
    let client = &observed_client;
    let operation_result: Result<ShareTrackingReport, VotingError> = async {
        let scope = share::ShareOperationScope::capture(db);
        track_pending_shares_recording_partial(db, &scope, params, client, cancel)
            .await
            .map_err(|failure| failure.error)
    }
    .await;
    let outcome = match &operation_result {
        Err(_) => crate::ObservationOutcome::Failed,
        Ok(report) if report.cancelled => crate::ObservationOutcome::Cancelled,
        Ok(report) if report.next_delay_seconds.is_some() => crate::ObservationOutcome::Pending,
        Ok(_) => crate::ObservationOutcome::Succeeded,
    };
    stage.finish(
        outcome,
        operation_result
            .as_ref()
            .err()
            .map(crate::observability::voting_error_kind),
    );
    operation_result
}

/// Runs this workflow with optional per-call diagnostics, including on errors.
pub async fn track_pending_shares_with_report(
    db: &VotingDb,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    options: Option<crate::ObservabilityOptions>,
) -> crate::OperationReport<Result<ShareTrackingReport, VotingError>> {
    let invocation = crate::ObservationScope::new(options).invocation();
    let observed_client = client.observing(invocation.scope());
    let operation_result = observe_track_pending_shares(db, params, &observed_client, cancel).await;
    let outcome = match &operation_result {
        Err(_) => crate::ObservationOutcome::Failed,
        Ok(report) if report.cancelled => crate::ObservationOutcome::Cancelled,
        Ok(report) if report.next_delay_seconds.is_some() => crate::ObservationOutcome::Pending,
        Ok(_) => crate::ObservationOutcome::Succeeded,
    };
    invocation.complete("track_pending_shares", outcome, operation_result)
}

/// [`track_pending_shares`], keeping what a failed pass had already recorded.
///
/// A pass writes each confirmation and each retained recovery attempt as it
/// reaches it, so a storage failure on a later share does not undo what the
/// earlier ones durably did. This variant hands those effects back with the
/// error instead of dropping them, which is what a caller composing passes
/// into a run needs: the run's report would otherwise omit durable progress
/// that no later pass can rediscover, because a confirmed share is no longer
/// walked.
///
/// `scope` is the wallet identity this pass acts under, supplied rather than
/// captured. A caller that composes passes has already decided whose shares it
/// is driving — and been admitted to drive them — so a wallet switch landing
/// between that decision and this call must not silently redirect the pass to
/// another wallet's rows. The composing caller notices the switch at its own
/// boundary and stops; this pass finishes the round it was asked for.
pub(crate) async fn track_pending_shares_recording_partial(
    db: &VotingDb,
    scope: &share::ShareOperationScope,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareTrackingReport, FailedTrackingPass> {
    let started_at = Instant::now();
    track_pending_shares_with_elapsed(db, scope, params, client, cancel, &|| {
        started_at.elapsed().as_secs()
    })
    .await
}

async fn track_pending_shares_with_elapsed(
    db: &VotingDb,
    scope: &share::ShareOperationScope,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    elapsed_seconds: &(dyn Fn() -> u64 + Send + Sync),
) -> Result<ShareTrackingReport, FailedTrackingPass> {
    let mut report = ShareTrackingReport::default();
    match walk_pending_shares(
        db,
        scope,
        params,
        client,
        cancel,
        elapsed_seconds,
        &mut report,
    )
    .await
    {
        Ok(()) => Ok(report),
        Err(error) => Err(FailedTrackingPass {
            error,
            partial: report,
        }),
    }
}

/// The pass itself, writing into the report as it goes.
///
/// Split out so an error carries the durable effects recorded before it: the
/// caller owns the report, and every `?` here leaves it populated up to the
/// share that failed. `unrecoverable` and `next_delay_seconds` are the two
/// observations a partial report cannot be trusted for — the first because the
/// walk did not reach every share, the second because it is computed last.
#[allow(clippy::too_many_arguments)]
async fn walk_pending_shares(
    db: &VotingDb,
    scope: &share::ShareOperationScope,
    params: &ShareTrackingParams<'_>,
    client: &HelperClient,
    cancel: &(dyn Fn() -> bool + Send + Sync),
    elapsed_seconds: &(dyn Fn() -> u64 + Send + Sync),
    report: &mut ShareTrackingReport,
) -> Result<(), VotingError> {
    // Validate the complete trust boundary before reading or mutating storage
    // and before dispatching any helper request.
    let configured_fleet = ConfiguredHelperFleet::new(params.configured_server_urls)?;
    let observed_client = client.observing(
        &client
            .observation_scope()
            .with_helper_fleet(configured_fleet.urls()),
    );
    let pass = TrackingPass {
        scope,
        params,
        configured_fleet: &configured_fleet,
        client: &observed_client,
        cancel,
        elapsed_seconds,
    };

    let pending_shares = share::unconfirmed_for_scope(db, scope, params.round_id)?;
    let pending_dc_shares = crate::proxy::shares::tracked_dc_shares(
        db,
        scope,
        params.round_id,
        &configured_fleet,
        params.now_seconds,
    )?;
    report.unconfirmed_at_entry =
        Some(u32::try_from(pending_shares.len() + pending_dc_shares.len()).unwrap_or(u32::MAX));

    for loaded_share in pending_shares {
        let tracked = VoteShareJournal::new(db, scope, params.round_id, loaded_share);
        if !track_share(&pass, &tracked, report).await? {
            break;
        }
    }
    if !report.cancelled {
        for (tracked, _) in &pending_dc_shares {
            if !track_share(&pass, tracked, report).await? {
                break;
            }
        }
    }
    // A landed DC without rows, as a wallet that stopped while its landing
    // step probed the fleet leaves, needs a pass holding the hotkey to plan
    // it. It is planned last, so no share the round already holds waits on
    // the probe, and its shares are walked in this pass.
    let mut planning_failure = None;
    if let (Some(hotkey_seed), false) = (params.round_hotkey_seed, report.cancelled) {
        let planned = match crate::proxy::shares::plan_landed_dcs(
            db,
            scope,
            &observed_client,
            crate::proxy::shares::DcPlanning {
                round_id: params.round_id,
                hotkey_seed,
                configured_server_urls: params.configured_server_urls,
                now_seconds: params.now_seconds.saturating_add(elapsed_seconds()),
                vote_end_time_seconds: params.vote_end_time_seconds,
                last_moment_buffer_seconds: params.last_moment_buffer_seconds,
            },
            cancel,
        )
        .await
        {
            Ok(Some(planned)) => planned,
            Ok(None) => {
                report.cancelled = true;
                Vec::new()
            }
            // A storage failure fails the pass once the rest is walked, so
            // the driver retries it. A DC the hotkey cannot derive is left to
            // its delivery step to report, as a resend's is
            // (`ResendPayload::Unrecoverable`), and tracks nothing here.
            Err(error @ (VotingError::Storage { .. } | VotingError::DbBusy { .. })) => {
                planning_failure = Some(error);
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
        if !planned.is_empty() {
            let planned_shares: Vec<_> = crate::proxy::shares::tracked_dc_shares(
                db,
                scope,
                params.round_id,
                &configured_fleet,
                params.now_seconds,
            )?
            .into_iter()
            .filter(|(tracked, _)| planned.contains(&(tracked.bundle_index, tracked.dc_slot)))
            .collect();
            report.unconfirmed_at_entry = report.unconfirmed_at_entry.map(|count| {
                count.saturating_add(u32::try_from(planned_shares.len()).unwrap_or(u32::MAX))
            });
            for (tracked, _) in &planned_shares {
                if !track_share(&pass, tracked, report).await? {
                    break;
                }
            }
        }
    }

    if let Some(error) = planning_failure {
        return Err(error);
    }

    // Recompute from storage so explicit confirmations made by another task
    // during this pass do not remain in the next-delay calculation.
    let current_time = params.now_seconds.saturating_add(elapsed_seconds());
    let vote_shares = share::unconfirmed_for_scope(db, scope, params.round_id)?;
    let dc_shares = crate::proxy::shares::tracked_dc_shares(
        db,
        scope,
        params.round_id,
        &configured_fleet,
        params.now_seconds,
    )?;
    report.next_delay_seconds = next_tracking_delay_seconds(
        vote_shares
            .iter()
            .map(|share| share as &dyn ShareSchedule)
            .chain(
                dc_shares
                    .iter()
                    .map(|(_, share)| share as &dyn ShareSchedule),
            ),
        current_time,
        params.policy,
    );
    Ok(())
}

/// What every share of one tracking pass is walked with.
#[derive(Clone, Copy)]
struct TrackingPass<'a> {
    scope: &'a share::ShareOperationScope,
    params: &'a ShareTrackingParams<'a>,
    /// The configured fleet, validated before the walk.
    configured_fleet: &'a ConfiguredHelperFleet,
    client: &'a HelperClient,
    cancel: &'a (dyn Fn() -> bool + Send + Sync),
    elapsed_seconds: &'a (dyn Fn() -> u64 + Send + Sync),
}

/// One share's turn in a tracking pass, as [`track_pending_shares`]
/// describes it, vote or DC alike. Returns `false`, with the report marked
/// cancelled, once `cancel` stops the pass.
async fn track_share<S: TrackedShare>(
    pass: &TrackingPass<'_>,
    tracked: &S,
    report: &mut ShareTrackingReport,
) -> Result<bool, VotingError> {
    let TrackingPass {
        scope,
        params,
        configured_fleet,
        cancel,
        elapsed_seconds,
        ..
    } = *pass;
    let configured_urls = configured_fleet.urls();
    let key = tracked.share();
    let observations = pass
        .client
        .observation_scope()
        .attributed(crate::ObservationAttribution {
            bundle_index: Some(key.bundle_index),
            proposal_id: key.commitment.proposal_id(),
            share_index: Some(key.share_index),
        });
    let observed_client = pass.client.observing(&observations);
    let client = &observed_client;
    if cancel() {
        report.cancelled = true;
        return Ok(false);
    }
    let Some(_operation_guard) = lock_share_operation_or_cancel(
        scope,
        params.round_id,
        key,
        cancel,
        &client.observation_scope(),
    )
    .await?
    else {
        report.cancelled = true;
        return Ok(false);
    };
    let Some(share) = tracked.reload()?.filter(|share| !share.is_confirmed()) else {
        return Ok(true);
    };

    // Only configured helpers count toward current placement or polling.
    let configured_definite_acceptance_urls = configured_fleet.filter(share.sent_to_urls());
    // An `attempting` marker left by an interrupted process is an unknown
    // POST outcome. Keep it separate from explicit ambiguity so recovery
    // can reconcile the crash marker even without vote-end timing.
    let configured_outcome_unknown_urls = configured_fleet.filter(share.ambiguous_urls());
    let configured_interrupted_attempt_urls = configured_fleet.filter(share.attempting_urls());
    let mut delivery_state = share::ShareDeliveryState::from_url_lists(
        &configured_definite_acceptance_urls,
        &configured_outcome_unknown_urls,
        &configured_interrupted_attempt_urls,
    )?;
    // Network failures that are definitely known not to have placed a
    // share are not durable state, but they must still be remembered for
    // this pass so filling a multi-helper deficit never contacts the same
    // failing endpoint again.
    let mut attempted_urls_this_pass = Vec::new();
    let target_count =
        effective_share_submission_target_count(share.target_count(), configured_fleet.len());
    let planned_urls = configured_fleet.filter(share.planned_helpers());
    let mut current_time = params.now_seconds.saturating_add(elapsed_seconds());
    // An acceptance records its own hand-off; this one is for a share the
    // fleet's change placed.
    let mut awaits_hand_off = share.awaits_hand_off();
    if awaits_hand_off && delivery_state.accepted_urls().len() >= target_count {
        tracked.record_placed()?;
        report.handed_off.push(key);
        awaits_hand_off = false;
    }
    let mut flags = share_tracking_flags(
        &share,
        current_time,
        params.vote_end_time_seconds,
        params.policy,
    );
    if flags.is_idle()
        && delivery_state.accepted_urls().len() >= target_count
        && configured_interrupted_attempt_urls.is_empty()
    {
        return Ok(true);
    }

    if flags.ready_for_status_check {
        let confirmation = poll_and_confirm_share(
            params.round_id,
            &share,
            configured_urls,
            client,
            current_time,
            cancel,
            || tracked.mark_confirmed(),
        )
        .await?;
        if confirmation.cancelled {
            report.cancelled = true;
            return Ok(false);
        }
        if confirmation.confirmed {
            report.confirmed.push(key);
            return Ok(true);
        }
    }

    // A status walk can consume enough time to cross an overdue or cutoff
    // boundary. Refresh before making any recovery decision.
    current_time = params.now_seconds.saturating_add(elapsed_seconds());
    flags = share_tracking_flags(
        &share,
        current_time,
        params.vote_end_time_seconds,
        params.policy,
    );

    let resubmission_window_open = params.vote_end_time_seconds.is_none_or(|vote_end| {
        is_share_resubmission_window_open(current_time, vote_end, params.policy)
    });
    let under_placed = delivery_state.accepted_urls().len() < target_count;
    let reconcile_interrupted_only = !flags.overdue_for_retry
        && !under_placed
        && !configured_interrupted_attempt_urls.is_empty();
    if !(resubmission_window_open
        && (flags.overdue_for_retry
            || under_placed
            || !configured_interrupted_attempt_urls.is_empty()))
    {
        return Ok(true);
    }
    let schedule = if flags.overdue_for_retry {
        ResubmissionSchedule::Immediate
    } else {
        ResubmissionSchedule::PreserveScheduledSubmitAt(share.submit_at())
    };
    let share_wire_json = match tracked.resend_payload(
        schedule.submit_at(),
        params.round_hotkey_seed,
        &client.observation_scope(),
    )? {
        ResendPayload::Ready(share_wire_json) => share_wire_json,
        ResendPayload::Unavailable => return Ok(true),
        ResendPayload::Unrecoverable => {
            report.unrecoverable.push(key);
            return Ok(true);
        }
        // The same generation makes the mismatch persistent; a replaced
        // or deleted share is left to the operation that changed it.
        ResendPayload::NullifierMismatch => {
            if tracked.stored_confirmation()?.is_some() {
                report.unrecoverable.push(key);
            }
            return Ok(true);
        }
    };
    loop {
        let resubmission = resubmit_to_next_helper(
            tracked,
            params,
            client,
            &ResubmitRequest {
                share_wire_json: &share_wire_json,
                configured_urls,
                definite_acceptance_urls: delivery_state.accepted_urls(),
                ambiguous_urls: &configured_outcome_unknown_urls,
                interrupted_attempt_urls: &configured_interrupted_attempt_urls,
                planned_urls: &planned_urls,
                target_count,
                schedule,
                candidates: if reconcile_interrupted_only {
                    ResubmissionCandidates::InterruptedOnly
                } else {
                    ResubmissionCandidates::FullRecoveryOrder
                },
            },
            &mut attempted_urls_this_pass,
            cancel,
            elapsed_seconds,
        )
        .await;
        let resubmission = match resubmission {
            Ok(resubmission) => resubmission,
            Err(failure) => {
                record_ambiguous_recovery_effects(
                    &mut delivery_state,
                    report,
                    key,
                    failure.outcome_unknown_urls,
                )?;
                return Err(failure.error);
            }
        };
        if matches!(resubmission.outcome, ResubmitOutcome::StaleGeneration) {
            break;
        }
        record_ambiguous_recovery_effects(
            &mut delivery_state,
            report,
            key,
            resubmission.outcome_unknown_urls,
        )?;
        match resubmission.outcome {
            ResubmitOutcome::DefinitelyAcceptedByHelper(server_url) => {
                // An overdue re-POST can convert an outcome-unknown
                // helper into a definite placement.
                let newly_definite_placement =
                    !delivery_state.accepted_urls().contains(&server_url);
                delivery_state.mark_accepted(&server_url)?;
                report.resubmitted.push(ResubmittedShare {
                    share: key,
                    server_url,
                });
                if !reconcile_interrupted_only
                    && (delivery_state.accepted_urls().len() >= target_count
                        || !newly_definite_placement)
                {
                    break;
                }
            }
            ResubmitOutcome::StaleGeneration
            | ResubmitOutcome::NoDefiniteAcceptanceObserved
            | ResubmitOutcome::CutoffReached => break,
            ResubmitOutcome::Cancelled => {
                report.cancelled = true;
                break;
            }
        }
    }
    // The acceptance that placed the share recorded its hand-off.
    if awaits_hand_off && delivery_state.accepted_urls().len() >= target_count {
        report.handed_off.push(key);
    }
    Ok(!report.cancelled)
}

fn record_ambiguous_recovery_effects(
    delivery_state: &mut share::ShareDeliveryState,
    report: &mut ShareTrackingReport,
    recovered_share: ShareKey,
    outcome_unknown_urls: Vec<String>,
) -> Result<(), VotingError> {
    for server_url in outcome_unknown_urls {
        let newly_outcome_unknown = !delivery_state.outcome_unknown_urls().contains(&server_url);
        delivery_state.mark_outcome_unknown(&server_url)?;
        if newly_outcome_unknown {
            report.ambiguous.push(ResubmittedShare {
                share: recovered_share,
                server_url,
            });
        }
    }
    Ok(())
}

fn dedupe_preserving_order(urls: impl Iterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for url in urls {
        if seen.insert(url.clone()) {
            ordered.push(url);
        }
    }
    ordered
}

#[cfg(test)]
pub(crate) mod tests;
