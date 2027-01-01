//! Deterministic receiver-aware packing for recoverable v2 rounds.
//!
//! A mixed wallet can have four receivers, but a proof can use only two.
//! Rounding happens per proof, so even taking the five largest compatible
//! notes first can strand a ballot in the remainders of two bundles.

use super::{
    bundle_addition_would_exceed_threshold_v1, BundlePolicy, NoteInfo, BALLOT_DIVISOR,
    BUNDLE_NOTE_SLOTS,
};
use std::cmp::Reverse;

/// Limit the subset table to two full proofs (1024 entries), independent of
/// wallet size. Each bit names one note in the current window.
const WINDOW: usize = 2 * BUNDLE_NOTE_SLOTS;

#[derive(Clone, Copy, Default)]
struct Packing {
    ballots: u64,
    proofs: usize,
    counted_value: u64,
    first_bundle: usize,
}

impl Packing {
    fn rank(self) -> (u64, Reverse<usize>, u64) {
        (self.ballots, Reverse(self.proofs), self.counted_value)
    }
}

fn bundle_value(notes: &[NoteInfo], mask: usize, policy: BundlePolicy) -> Option<u64> {
    if mask.count_ones() as usize > policy.max_real_notes_per_bundle() {
        return None;
    }
    let mut receivers = [None; 2];
    let mut value = 0u64;
    for (i, note) in notes.iter().enumerate() {
        if mask & (1 << i) == 0 {
            continue;
        }
        let receiver = Some((note.ufvk_str.as_str(), note.scope));
        if !receivers.contains(&receiver) {
            *receivers.iter_mut().find(|r| r.is_none())? = receiver;
        }
        // An oversized note may stand alone, just as in v1.
        if i != mask.trailing_zeros() as usize
            && bundle_addition_would_exceed_threshold_v1(
                value,
                note.value,
                policy.bundle_addition_threshold(),
            )
        {
            return None;
        }
        value = value.checked_add(note.value)?;
    }
    Some(value)
}

/// For each remaining set, consider every legal bundle containing its first
/// note. The rest of the set already has an optimal solution in the table.
/// Canonical input order and descending subset order settle exact ties.
fn pack_window(notes: &[NoteInfo], policy: BundlePolicy, bundles: &mut Vec<Vec<NoteInfo>>) {
    let end = 1usize << notes.len();
    let values: Vec<_> = (0..end)
        .map(|mask| bundle_value(notes, mask, policy))
        .collect();
    let mut plans = vec![Packing::default(); end];
    for remaining in 1..end {
        let first = 1 << remaining.trailing_zeros();
        let mut subset = remaining;
        while subset != 0 {
            if subset & first != 0 {
                if let Some(value) = values[subset] {
                    let rest = plans[remaining ^ subset];
                    let ballots = value / BALLOT_DIVISOR;
                    let candidate = Packing {
                        ballots: rest.ballots + ballots,
                        proofs: rest.proofs + usize::from(ballots > 0),
                        counted_value: rest.counted_value + if ballots > 0 { value } else { 0 },
                        first_bundle: subset,
                    };
                    if plans[remaining].first_bundle == 0
                        || candidate.rank() > plans[remaining].rank()
                    {
                        plans[remaining] = candidate;
                    }
                }
            }
            subset = (subset - 1) & remaining;
        }
    }
    let mut remaining = end - 1;
    while remaining != 0 {
        let chosen = plans[remaining].first_bundle;
        bundles.push(
            notes
                .iter()
                .enumerate()
                .filter(|(i, _)| chosen & (1 << i) != 0)
                .map(|(_, note)| note.clone())
                .collect(),
        );
        remaining ^= chosen;
    }
}

/// Given notes in descending remainder order, put complementary fractions
/// next to each other. If the smallest cannot reach a ballot even with the
/// largest, reserve it for a larger group. The window search still enforces
/// the value limit and can choose different partners.
pub(super) fn pair_remainders(sorted: Vec<NoteInfo>) -> Vec<NoteInfo> {
    let mut ordered = Vec::with_capacity(sorted.len());
    let mut unmatched = Vec::new();
    let mut notes = sorted.into_iter().peekable();
    while let Some(small) = notes.next_back() {
        let needed = BALLOT_DIVISOR - small.value % BALLOT_DIVISOR;
        if let Some(large) = notes.next_if(|n| n.value % BALLOT_DIVISOR >= needed) {
            ordered.push(large);
            ordered.push(small);
        } else {
            unmatched.push(small);
        }
    }
    ordered.extend(unmatched.into_iter().rev());
    ordered
}

pub(super) fn pack(notes: &[NoteInfo], policy: BundlePolicy) -> Vec<Vec<NoteInfo>> {
    let mut bundles = Vec::new();
    for window in notes.chunks(WINDOW) {
        pack_window(window, policy, &mut bundles);
    }
    bundles
}
