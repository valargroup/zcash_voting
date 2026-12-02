//! Finding a delegate (contract §11.10): browse every active delegate,
//! exact handle search and paste or scan, all over the registry cache. All
//! of it is display only. Nothing here is trusted at commit.

use zcash_vote_delegate::{normalize_handle, DelegateAddress};

use super::{listing::listing, RegistryCache};
use crate::wire::{DelegateLookup, DelegateLookupKind, ProxyDelegateListing};

/// What a wallet has for finding delegates in one round.
#[derive(Clone, Copy, Debug)]
pub struct RegistryView<'a> {
    /// The registry cache for the round's chain.
    pub cache: &'a RegistryCache,
}

impl RegistryView<'_> {
    /// Every active cached entry, ordered by handle. Suspended and retired
    /// entries are left out.
    pub fn browse(&self) -> Vec<ProxyDelegateListing> {
        let mut listings: Vec<ProxyDelegateListing> =
            self.cache.active_entries().map(listing).collect();
        listings.sort_by(|a, b| a.handle.cmp(&b.handle));
        listings
    }

    /// Exact handle search: the cached live entries whose handle equals
    /// `query` after [`normalize_handle`], in index order.
    pub fn search(&self, query: &str) -> Vec<ProxyDelegateListing> {
        let handle = normalize_handle(query);
        self.cache
            .live_entries_with_handle(&handle)
            .map(listing)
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
            listing: entry.map(listing),
        }
    }
}
