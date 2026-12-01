//! Confirm and the pre-proving check (contract §11.11), the one registry
//! check a commit relies on. See [`check_delegates`] for the verdict order.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use super::{listing::listing, ProvenRecord, ProvenValue, RegistryProofRequest};
use crate::wire::{
    ConfirmedDelegate, DelegateCheck, FeaturedDelegate, ProxyAllocationRequest, ProxyDelegateChoice,
};

/// The entries to prove in one evidence answer for `request`: each distinct
/// chosen entry. The RPC server learns the chosen delegates, as helpers do.
/// Tor hides the device's address.
pub fn confirm_proof_requests(request: &ProxyAllocationRequest) -> Vec<RegistryProofRequest> {
    let mut requests = Vec::with_capacity(request.choices.len());
    for choice in &request.choices {
        let proof = RegistryProofRequest {
            delegate_index: choice.delegate_index,
        };
        if !requests.contains(&proof) {
            requests.push(proof);
        }
    }
    requests
}

/// Checks each choice of `request` against `proven`, the evidence for
/// [`confirm_proof_requests`], in request order, with each proven entry's
/// listing labeled from `featured`. An entry the evidence lacks counts as
/// unproven. Each choice gets the first verdict that applies:
///
/// 1. entry unproven, or its bytes are not entry `delegate_index`:
///    `CannotVerify`
/// 2. entry proven absent: `NotFound`
/// 3. the entry's address or handle is not the choice's: `Mismatch`
/// 4. `Suspended` or `Retired`
/// 5. otherwise `Ok`
pub fn check_delegates(
    featured: &[FeaturedDelegate],
    request: &ProxyAllocationRequest,
    proven: &[ProvenRecord],
) -> Vec<ConfirmedDelegate> {
    request
        .choices
        .iter()
        .map(|choice| {
            let proof = proven
                .iter()
                .find(|record| record.request.delegate_index == choice.delegate_index)
                .map_or(&ProvenValue::Unavailable, |record| &record.value);
            let (check, entry) = match proof {
                ProvenValue::Present(bytes) => match ProxyDelegateEntry::decode(bytes) {
                    Ok(entry) if entry.index == choice.delegate_index => {
                        (verdict(choice, &entry), Some(entry))
                    }
                    _ => (DelegateCheck::CannotVerify, None),
                },
                ProvenValue::Absent => (DelegateCheck::NotFound, None),
                ProvenValue::Unavailable => (DelegateCheck::CannotVerify, None),
            };
            ConfirmedDelegate {
                check,
                listing: entry.map(|entry| listing(&entry, featured)),
            }
        })
        .collect()
}

/// Steps 3 to 5 of [`check_delegates`] for a proven entry.
fn verdict(choice: &ProxyDelegateChoice, entry: &ProxyDelegateEntry) -> DelegateCheck {
    let picked = entry.address.encode() == choice.address && entry.handle == choice.handle;
    if !picked {
        return DelegateCheck::Mismatch;
    }
    match entry.status {
        DelegateStatus::Active => DelegateCheck::Ok,
        DelegateStatus::Suspended => DelegateCheck::Suspended,
        DelegateStatus::Retired => DelegateCheck::Retired,
    }
}
