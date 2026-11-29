//! Builds a [`ProxyDelegateListing`] from one registry entry (contract
//! §11.10 and §11.11). Browse, search and paste use the cache. Confirm uses
//! the proven entry.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry, WalletList};

use crate::wire::{DelegateEntryStatus, ProxyDelegateListing};

/// The listing of `entry`, with the name in the wallet list's row for its
/// index.
pub(super) fn listing(
    entry: &ProxyDelegateEntry,
    wallet_list: Option<&WalletList>,
) -> ProxyDelegateListing {
    let row = wallet_list.and_then(|list| list.row(entry.index));
    ProxyDelegateListing {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        fingerprint: entry.address.fingerprint(),
        reviewed: row.is_some_and(|row| row.reviews(entry)),
        display_name: row.map(|row| row.name.clone()),
        status: match entry.status {
            DelegateStatus::Active => DelegateEntryStatus::Active,
            DelegateStatus::Suspended => DelegateEntryStatus::Suspended,
            DelegateStatus::Retired => DelegateEntryStatus::Retired,
        },
    }
}
