//! Builds a [`ProxyDelegateListing`] from one registry entry (contract
//! §11.10 and §11.11). Browse, search and paste use the cache. Confirm uses
//! the proven entry.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use crate::wire::{DelegateEntryStatus, FeaturedDelegate, ProxyDelegateListing};

/// The listing of `entry`. A row of `featured` that names the entry gives it
/// the row's name, and makes it reviewed while the entry is active.
pub(super) fn listing(
    entry: &ProxyDelegateEntry,
    featured: &[FeaturedDelegate],
) -> ProxyDelegateListing {
    let row = featured.iter().find(|row| names(row, entry));
    ProxyDelegateListing {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        fingerprint: entry.address.fingerprint(),
        reviewed: row.is_some() && entry.status == DelegateStatus::Active,
        display_name: row.map(|row| row.display_name.clone()),
        status: match entry.status {
            DelegateStatus::Active => DelegateEntryStatus::Active,
            DelegateStatus::Suspended => DelegateEntryStatus::Suspended,
            DelegateStatus::Retired => DelegateEntryStatus::Retired,
        },
    }
}

/// Whether `row` names `entry`: the entry at the row's index holds the row's
/// handle and address. An entry keeps both for life, so a delegate who
/// registers again gets a new index the row does not name.
pub(super) fn names(row: &FeaturedDelegate, entry: &ProxyDelegateEntry) -> bool {
    row.index == entry.index && row.handle == entry.handle && row.address == entry.address.encode()
}
