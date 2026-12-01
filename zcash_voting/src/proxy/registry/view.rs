//! Finding a delegate (contract §11.10): browse the featured delegates,
//! exact handle search and paste or scan, all over the registry cache. All
//! of it is display only. Nothing here is trusted at commit.

use zcash_vote_delegate::{normalize_handle, DelegateAddress, ProxyDelegateEntry};

use super::{
    listing::{listing, names},
    RegistryCache,
};
use crate::wire::{DelegateLookup, DelegateLookupKind, FeaturedDelegate, ProxyDelegateListing};

/// What a wallet has for finding delegates in one round.
#[derive(Clone, Copy, Debug)]
pub struct RegistryView<'a> {
    /// The registry cache for the round's chain.
    pub cache: &'a RegistryCache,
    /// The delegates the wallet features on that chain, in the order it
    /// shows them.
    pub featured: &'a [FeaturedDelegate],
}

impl RegistryView<'_> {
    /// The featured rows in the wallet's order, each from the cached entry it
    /// names. A suspended or retired entry stays, flagged by its status. A
    /// row is left out when the cache lacks its index or the entry there
    /// holds another handle or address.
    pub fn browse(&self) -> Vec<ProxyDelegateListing> {
        self.featured
            .iter()
            .filter_map(|row| {
                self.cache
                    .entry(row.index)
                    .filter(|entry| names(row, entry))
            })
            .map(|entry| self.listing(entry))
            .collect()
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
        let address = text
            .split_whitespace()
            .find_map(|word| DelegateAddress::decode(word).ok());
        let entry = address.and_then(|address| self.cache.entry_with_address(&address));
        let kind = match (address, entry) {
            (None, _) => DelegateLookupKind::Unrecognized,
            (Some(_), None) => DelegateLookupKind::NotFound,
            (Some(_), Some(_)) => DelegateLookupKind::Found,
        };
        DelegateLookup {
            kind,
            listing: entry.map(|entry| self.listing(entry)),
        }
    }

    /// The listing of `entry` in this view.
    fn listing(&self, entry: &ProxyDelegateEntry) -> ProxyDelegateListing {
        listing(entry, self.featured)
    }
}
