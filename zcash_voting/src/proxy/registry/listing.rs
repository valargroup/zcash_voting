//! Builds a [`ProxyDelegateListing`] from one registry entry (contract
//! §11.10 and §11.11). Browse, search and paste use the cache. Confirm uses
//! the proven entry.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry, WalletList};

use crate::wire::{DelegateEntryStatus, ProxyDelegateListing};

/// The listing of `entry`, with the name in the wallet list's row for its
/// index. `first_new_index` is the round's `next_delegate_index_at_creation`,
/// when the host knows it.
pub(super) fn listing(
    entry: &ProxyDelegateEntry,
    wallet_list: Option<&WalletList>,
    first_new_index: Option<u32>,
) -> ProxyDelegateListing {
    let row = wallet_list.and_then(|list| list.row(entry.index));
    ProxyDelegateListing {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        fingerprint: entry.address.fingerprint(),
        reviewed: row.is_some_and(|row| row.reviews(entry)),
        display_name: row.map(|row| row.name.clone()),
        new_this_round: first_new_index.is_some_and(|first_new| entry.index >= first_new),
        status: match entry.status {
            DelegateStatus::Active => DelegateEntryStatus::Active,
            DelegateStatus::Suspended => DelegateEntryStatus::Suspended,
            DelegateStatus::Retired => DelegateEntryStatus::Retired,
        },
    }
}
