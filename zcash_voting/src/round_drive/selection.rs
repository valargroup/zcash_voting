//! Which obligation the driver dispatches next, and under which lock.

use crate::{session::NextStep, vote_work::round_lock};

/// The lock scope the executor takes for a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepLockScope {
    Bundle,
    Round,
}

/// The lock scope `step` runs under.
///
/// Read from [`round_lock::bundle_scope`], the executor's own decision, rather
/// than restated here. Scheduling and locking must not be two tables that can
/// drift: a driver that thought a round-locked step was bundle-locked would
/// admit steps that then serialize on one lock, wasting available capacity.
pub(super) fn lock_scope(step: &NextStep) -> StepLockScope {
    match round_lock::bundle_scope(step) {
        Some(_) => StepLockScope::Bundle,
        None => StepLockScope::Round,
    }
}

/// The bundle a step belongs to. Every step names one.
pub(super) fn bundle_index(step: &NextStep) -> u32 {
    match step {
        NextStep::Delegate { bundle_index }
        | NextStep::AdvanceDelegation { bundle_index }
        | NextStep::AdvanceImportedDelegation { bundle_index }
        | NextStep::CastVote { bundle_index, .. }
        | NextStep::AdvanceVote { bundle_index, .. }
        | NextStep::AdvanceVoteBatch { bundle_index, .. }
        | NextStep::SubmitShares { bundle_index, .. }
        | NextStep::ConfirmShare { bundle_index, .. } => *bundle_index,
        // A step variant added without a bundle would be a planning change
        // this driver cannot schedule; the match is exhaustive so that shows
        // up as a compile error rather than a misrouted lock.
    }
}

/// Whether running this step asks the host for delegation signing material.
///
/// An imported capability advances without a signer, so it is not included.
pub(super) fn needs_delegation_signer(step: &NextStep) -> bool {
    matches!(
        step,
        NextStep::Delegate { .. } | NextStep::CastVote { .. } | NextStep::AdvanceDelegation { .. }
    )
}

/// Let the bundle that opens the share delivery gate start in the first wave.
/// Each earlier bundle can otherwise hold a slot while waiting for that share.
/// Preserve the order of all other steps and never cross a round-wide lock.
pub(super) fn prioritize_immediate_bundle(
    candidates: &mut [NextStep],
    designated: u32,
    available: usize,
    preferred: &[NextStep],
) {
    // A prepared bundle continues directly to its cast. Start its preparation
    // early too, but never let a cast jump over outstanding preparation.
    let preparing = matches!(candidates.first(), Some(NextStep::Delegate { .. }));
    // Retries and continuations consume slots even when they follow the
    // designated cast in plan order. Count each bundle only once.
    let mut earlier: std::collections::BTreeSet<_> = preferred.iter().map(bundle_index).collect();
    if earlier.len() >= available || earlier.contains(&designated) {
        return;
    }
    for index in 0..candidates.len() {
        let step = &candidates[index];
        let same_phase = match step {
            NextStep::Delegate { .. } => preparing,
            NextStep::CastVote { .. } => !preparing,
            _ => false,
        };
        if lock_scope(step) == StepLockScope::Round || !same_phase {
            break;
        }
        let bundle = bundle_index(step);
        if bundle == designated {
            if earlier.len() >= available {
                candidates[..=index].rotate_right(1);
            }
            break;
        }
        earlier.insert(bundle);
    }
}

/// Selects one round-locked step or bounded ordered bundle work.
///
/// Due re-polls and admitted continuations lead new bundles in plan order.
/// Admissions stop at the first round-locked candidate so concurrency never
/// jumps over work that plan order says must run first.
pub(super) fn next_dispatches(
    steps: &[NextStep],
    skipped_bundles: &[u32],
    preferred: &[NextStep],
    max_bundle_concurrency: usize,
    max_dispatches: usize,
    allow_parallel_bundles: bool,
) -> Vec<NextStep> {
    if max_dispatches == 0 {
        return Vec::new();
    }

    let mut ordered = Vec::new();
    for step in preferred.iter().chain(steps) {
        if steps.contains(step)
            && !skipped_bundles.contains(&bundle_index(step))
            && !ordered.contains(step)
        {
            ordered.push(step.clone());
        }
    }
    let Some(first) = ordered.first().cloned() else {
        return Vec::new();
    };
    if lock_scope(&first) == StepLockScope::Round || !allow_parallel_bundles {
        return vec![first];
    }

    let limit = max_bundle_concurrency.min(max_dispatches);
    let mut bundles = Vec::new();
    let mut selected = Vec::new();
    for step in ordered {
        if lock_scope(&step) == StepLockScope::Round {
            break;
        }
        let bundle_index = bundle_index(&step);
        if bundles.contains(&bundle_index) {
            continue;
        }
        bundles.push(bundle_index);
        selected.push(step);
        if selected.len() == limit {
            break;
        }
    }
    selected
}
