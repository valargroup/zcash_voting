//! Finding a delegate (contract §11.10): browse every active delegate,
//! exact handle search over the cached registry, and paste or scan.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use super::fixtures::{address, cache, entry, with_status};
use crate::{
    proxy::registry::{RegistryCache, RegistryView},
    wire::{DelegateEntryStatus, DelegateLookup, DelegateLookupKind, ProxyDelegateListing},
};

/// Entry 41, `dave` registered again with entry 40's address once 40 was
/// retired.
fn dave_again() -> ProxyDelegateEntry {
    ProxyDelegateEntry {
        index: 41,
        ..entry(40, "dave")
    }
}

/// The registry the wallet cached:
///
/// - 17 `alice`;
/// - 19 `bob` and 23 `bob_dev`;
/// - 31 `carol`, suspended;
/// - 40 `dave`, retired, and 41, `dave` again;
/// - 50 `aaron`.
fn registry() -> RegistryCache {
    cache(&[
        entry(17, "alice"),
        entry(19, "bob"),
        entry(23, "bob_dev"),
        with_status(entry(31, "carol"), DelegateStatus::Suspended),
        with_status(entry(40, "dave"), DelegateStatus::Retired),
        dave_again(),
        entry(50, "aaron"),
    ])
}

/// The view over `registry`.
fn view(registry: &RegistryCache) -> RegistryView<'_> {
    RegistryView { cache: registry }
}

/// Entry 17's listing.
fn alice() -> ProxyDelegateListing {
    ProxyDelegateListing {
        index: 17,
        handle: "alice".to_owned(),
        address: address(17).encode(),
        fingerprint: address(17).fingerprint(),
        status: DelegateEntryStatus::Active,
    }
}

/// The listing a `Found` answer carries.
fn found(lookup: DelegateLookup) -> ProxyDelegateListing {
    assert_eq!(lookup.kind, DelegateLookupKind::Found, "{lookup:?}");
    lookup.listing.unwrap()
}

/// Browse lists every active cached entry in handle order, and leaves out
/// suspended and retired ones.
#[test]
fn browse_lists_the_active_entries_in_handle_order() {
    let registry = registry();
    let browse = view(&registry).browse();
    let shown: Vec<(u32, &str)> = browse
        .iter()
        .map(|listing| (listing.index, listing.handle.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (50, "aaron"),
            (17, "alice"),
            (19, "bob"),
            (23, "bob_dev"),
            (41, "dave"),
        ]
    );
    assert_eq!(browse[1], alice());
}

/// Search normalizes what the user typed and matches handles exactly. The
/// cache tests pin which entries are live.
#[test]
fn search_matches_a_normalized_handle_exactly_among_live_entries() {
    let registry = registry();
    let view = view(&registry);
    assert_eq!(view.search(" @Alice "), vec![alice()]);
    assert_eq!(view.search("alic"), Vec::new());
}

/// A paste is answered from the cache alone: an address, alone or anywhere
/// in a copied post, finds the entry with that address, and what the cache
/// lacks is not found. An index or a fingerprint names nothing.
#[test]
fn a_paste_finds_the_cached_entry_its_address_names() {
    let registry = registry();
    let view = view(&registry);
    for text in [
        address(17).encode(),
        format!("  zcash-vote-delegate v1 {}\nDelegate to me!", address(17)),
    ] {
        assert_eq!(found(view.lookup(&text)), alice(), "{text}");
    }
    let kind = |text: &str| {
        let lookup = view.lookup(text);
        assert_eq!(lookup.listing, None, "{text}");
        lookup.kind
    };
    assert_eq!(kind(&address(99).encode()), DelegateLookupKind::NotFound);
    for text in ["alice", "17", "#17", &address(17).fingerprint()] {
        assert_eq!(kind(text), DelegateLookupKind::Unrecognized, "{text}");
    }
}
