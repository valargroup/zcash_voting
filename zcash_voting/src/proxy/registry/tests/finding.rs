//! Finding a delegate (contract §11.10): browse the featured delegates,
//! exact handle search over the cached registry, and paste or scan.

use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use super::fixtures::{address, cache, entry, featured, with_status};
use crate::{
    proxy::registry::{RegistryCache, RegistryView},
    wire::{
        DelegateEntryStatus, DelegateLookup, DelegateLookupKind, FeaturedDelegate,
        ProxyDelegateListing,
    },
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
/// - 40 `dave`, retired, and 41, `dave` again.
fn registry() -> RegistryCache {
    cache(&[
        entry(17, "alice"),
        entry(19, "bob"),
        entry(23, "bob_dev"),
        with_status(entry(31, "carol"), DelegateStatus::Suspended),
        with_status(entry(40, "dave"), DelegateStatus::Retired),
        dave_again(),
    ])
}

/// The wallet's featured rows: 17, 31 and 40 as the chain holds them, 19
/// with another address, 23 with another handle, and 60, which the cache
/// lacks.
fn featured_rows() -> Vec<FeaturedDelegate> {
    vec![
        featured(&entry(17, "alice")),
        FeaturedDelegate {
            address: address(119).encode(),
            ..featured(&entry(19, "bob"))
        },
        featured(&entry(23, "bobdev")),
        featured(&entry(31, "carol")),
        featured(&entry(40, "dave")),
        featured(&entry(60, "erin")),
    ]
}

/// The view over `registry` and `featured`.
fn view<'a>(registry: &'a RegistryCache, featured: &'a [FeaturedDelegate]) -> RegistryView<'a> {
    RegistryView {
        cache: registry,
        featured,
    }
}

/// Entry 17 as the wallet features it.
fn alice() -> ProxyDelegateListing {
    ProxyDelegateListing {
        index: 17,
        handle: "alice".to_owned(),
        address: address(17).encode(),
        fingerprint: address(17).fingerprint(),
        reviewed: true,
        display_name: Some("Delegate 17".to_owned()),
        status: DelegateEntryStatus::Active,
    }
}

/// The listing a `Found` answer carries.
fn found(lookup: DelegateLookup) -> ProxyDelegateListing {
    assert_eq!(lookup.kind, DelegateLookupKind::Found, "{lookup:?}");
    lookup.listing.unwrap()
}

/// Browse shows, in the wallet's order, each featured row whose cached entry
/// holds the row's handle and address, with the row's name. Only an active
/// one is reviewed: a suspended entry, or one retired because its delegate
/// registered again, stays flagged by its status.
#[test]
fn browse_shows_the_featured_rows_their_entries_still_match() {
    let (registry, featured) = (registry(), featured_rows());
    let browse = view(&registry, &featured).browse();
    let shown: Vec<(u32, bool, DelegateEntryStatus)> = browse
        .iter()
        .map(|listing| (listing.index, listing.reviewed, listing.status))
        .collect();
    assert_eq!(
        shown,
        [
            (17, true, DelegateEntryStatus::Active),
            (31, false, DelegateEntryStatus::Suspended),
            (40, false, DelegateEntryStatus::Retired),
        ]
    );
    assert_eq!(browse[0], alice());
    assert!(browse
        .iter()
        .all(|listing| listing.display_name == Some(format!("Delegate {}", listing.index))));
}

/// An entry no row names shows as any other: neither reviewed nor named. A
/// row with another address or handle names nothing, and a delegate who
/// registered again is not featured under its new index.
#[test]
fn an_entry_no_row_names_is_not_featured() {
    let (registry, featured) = (registry(), featured_rows());
    let view = view(&registry, &featured);
    for handle in ["bob", "bob_dev", "dave"] {
        let listings = view.search(handle);
        assert_eq!(listings.len(), 1, "{handle}");
        assert!(!listings[0].reviewed, "{handle}");
        assert_eq!(listings[0].display_name, None, "{handle}");
    }
    let again = found(view.lookup(&address(40).encode()));
    assert_eq!(
        (again.index, again.reviewed, again.display_name),
        (41, false, None)
    );
}

/// Search normalizes what the user typed and matches handles exactly. The
/// cache tests pin which entries are live.
#[test]
fn search_matches_a_normalized_handle_exactly_among_live_entries() {
    let (registry, featured) = (registry(), featured_rows());
    let view = view(&registry, &featured);
    assert_eq!(view.search(" @Alice "), vec![alice()]);
    assert_eq!(view.search("alic"), Vec::new());
}

/// A paste is answered from the cache alone: an address, alone or anywhere
/// in a copied post, finds the entry with that address, and what the cache
/// lacks is not found. An index or a fingerprint names nothing.
#[test]
fn a_paste_finds_the_cached_entry_its_address_names() {
    let (registry, featured) = (registry(), featured_rows());
    let view = view(&registry, &featured);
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
