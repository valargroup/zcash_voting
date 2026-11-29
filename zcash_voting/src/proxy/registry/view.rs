//! Finding a delegate (contract §11.10): browse the wallet list, exact handle
//! search and paste or scan, all over the registry cache. All of it is
//! display only. Nothing here is trusted at commit.

use zcash_vote_delegate::{
    normalize_handle, DelegateAddress, ProxyDelegateEntry, VerifiedWalletList, WalletList,
};

use super::{listing::listing, RegistryCache};
use crate::wire::{DelegateLookup, ProxyDelegateBrowse, ProxyDelegateListing};

/// What a wallet has for finding delegates in one round.
#[derive(Clone, Copy, Debug)]
pub struct RegistryView<'a> {
    /// The registry cache for the round's chain.
    pub cache: &'a RegistryCache,
    /// The newest verified wallet list. Without it browse is empty.
    pub wallet_list: Option<&'a VerifiedWalletList>,
    /// The round's `next_delegate_index_at_creation`, which labels entries
    /// new this round, when the host knows it.
    pub first_new_index: Option<u32>,
}

impl RegistryView<'_> {
    /// The wallet list's rows in list order, each from its cached entry. Rows
    /// the cache lacks are left out.
    pub fn browse(&self) -> ProxyDelegateBrowse {
        let Some(list) = self.list() else {
            return ProxyDelegateBrowse {
                listed: Vec::new(),
                list_version: None,
                list_issued_at: None,
                list_unavailable: true,
            };
        };
        let listed = list
            .delegates
            .iter()
            .filter_map(|row| self.cache.entry(row.index))
            .map(|entry| self.listing(entry))
            .collect();
        ProxyDelegateBrowse {
            listed,
            list_version: Some(list.version),
            list_issued_at: Some(list.issued_at),
            list_unavailable: false,
        }
    }

    /// Exact handle search: the cached live entries whose handle equals
    /// `query` after [`normalize_handle`], in index order.
    pub fn search(&self, query: &str) -> Vec<ProxyDelegateListing> {
        let handle = normalize_handle(query);
        self.cache
            .live_entries_with_handle(&handle)
            .map(|entry| self.listing(entry))
            .collect()
    }

    /// Paste or scan: the cached entry for the first whitespace-separated
    /// word of `text` that is a canonical `sv1` address. The text can be the
    /// address alone or a whole copied post.
    pub fn lookup(&self, text: &str) -> DelegateLookup {
        let Some(address) = text
            .split_whitespace()
            .find_map(|word| DelegateAddress::decode(word).ok())
        else {
            return DelegateLookup::Unrecognized;
        };
        match self.cache.entry_with_address(&address) {
            Some(entry) => DelegateLookup::Found {
                listing: self.listing(entry),
            },
            None => DelegateLookup::NotFound,
        }
    }

    /// The listing of `entry` in this view.
    fn listing(&self, entry: &ProxyDelegateEntry) -> ProxyDelegateListing {
        listing(entry, self.list(), self.first_new_index)
    }

    /// The verified list's content.
    fn list(&self) -> Option<&WalletList> {
        self.wallet_list.map(VerifiedWalletList::list)
    }
}
