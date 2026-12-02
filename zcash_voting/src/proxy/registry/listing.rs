//! Builds a [`ProxyDelegateListing`] from one registry entry (contract
//! §11.10 and §11.11). Browse, search and paste use the cache. Confirm uses
//! the proven entry.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use crate::wire::{DelegateEntryStatus, ProxyDelegateListing};

/// The listing of `entry`.
pub(super) fn listing(entry: &ProxyDelegateEntry) -> ProxyDelegateListing {
    ProxyDelegateListing {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        fingerprint: entry.address.fingerprint(),
        status: match entry.status {
            DelegateStatus::Active => DelegateEntryStatus::Active,
            DelegateStatus::Suspended => DelegateEntryStatus::Suspended,
            DelegateStatus::Retired => DelegateEntryStatus::Retired,
        },
    }
}
