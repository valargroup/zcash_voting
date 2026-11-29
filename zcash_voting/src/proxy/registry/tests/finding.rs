//! Finding a delegate (contract §11.10): browse the wallet list, exact handle
//! search over the cached registry, and paste or scan.

use zcash_vote_delegate::DelegateStatus;

use super::fixtures::{address, cache, entry, row, verified, wallet_list, with_status};
use crate::{
    proxy::registry::{RegistryCache, RegistryView, VerifiedWalletList},
    wire::{DelegateEntryStatus, DelegateLookup, ProxyDelegateListing},
};

/// The registry the wallet cached:
///
/// - 17 `alice`;
/// - 19 `bob`, and 23 `bob_dev`, new this round;
/// - 31 `carol`, suspended;
/// - 40 `dave`, retired.
fn registry() -> RegistryCache {
    cache(vec![
        entry(17, "alice"),
        entry(19, "bob"),
        entry(23, "bob_dev"),
        with_status(entry(31, "carol"), DelegateStatus::Suspended),
        with_status(entry(40, "dave"), DelegateStatus::Retired),
    ])
}

/// The wallet's list: rows for 17, 23, 31 and 40, a row for 19 that reviewed
/// another address, and a row for 60, which the cache lacks.
fn list() -> VerifiedWalletList {
    let mut stale_address = row(&entry(19, "bob"));
    stale_address.address = address(119).encode();
    verified(&wallet_list(
        3,
        vec![
            row(&entry(17, "alice")),
            stale_address,
            row(&entry(23, "bob_dev")),
            row(&entry(31, "carol")),
            row(&entry(40, "dave")),
            row(&entry(60, "erin")),
        ],
    ))
}

/// The view over `registry` and `list`, in a round whose first new entry is
/// 20.
fn view<'a>(registry: &'a RegistryCache, list: Option<&'a VerifiedWalletList>) -> RegistryView<'a> {
    RegistryView {
        cache: registry,
        wallet_list: list,
        first_new_index: Some(20),
    }
}

/// Entry 17 as the wallet's list shows it.
fn alice() -> ProxyDelegateListing {
    ProxyDelegateListing {
        index: 17,
        handle: "alice".to_owned(),
        address: address(17).encode(),
        fingerprint: address(17).fingerprint(),
        reviewed: true,
        display_name: Some("Delegate 17".to_owned()),
        new_this_round: false,
        status: DelegateEntryStatus::Active,
    }
}

/// The listing a `Found` answer carries.
fn found(lookup: DelegateLookup) -> ProxyDelegateListing {
    match lookup {
        DelegateLookup::Found { listing } => listing,
        other => panic!("expected a found delegate, got {other:?}"),
    }
}

/// Browse shows, in list order, each row the cache holds an entry for,
/// with the row's name. Only an active entry with the row's handle and
/// address is reviewed.
#[test]
fn browse_shows_the_list_rows_the_cache_holds_with_their_reviewed_status() {
    let (registry, list) = (registry(), list());
    let browse = view(&registry, Some(&list)).browse();
    assert!(!browse.list_unavailable);
    assert_eq!(browse.list_version, Some(3));
    let shown: Vec<(u32, bool, DelegateEntryStatus, bool)> = browse
        .listed
        .iter()
        .map(|listing| {
            (
                listing.index,
                listing.reviewed,
                listing.status,
                listing.new_this_round,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (17, true, DelegateEntryStatus::Active, false),
            (19, false, DelegateEntryStatus::Active, false),
            (23, true, DelegateEntryStatus::Active, true),
            (31, false, DelegateEntryStatus::Suspended, true),
            (40, false, DelegateEntryStatus::Retired, true),
        ]
    );
    assert_eq!(browse.listed[0], alice());
    assert!(browse
        .listed
        .iter()
        .all(|listing| listing.display_name == Some(format!("Delegate {}", listing.index))));
}

/// Search normalizes what the user typed and matches handles exactly. The
/// cache tests pin which entries are live.
#[test]
fn search_matches_a_normalized_handle_exactly_among_live_entries() {
    let (registry, list) = (registry(), list());
    let view = view(&registry, Some(&list));
    assert_eq!(view.search(" @Alice "), vec![alice()]);
    assert_eq!(view.search("alic"), Vec::new());
}

/// A paste is answered from the cache alone: an address, alone or anywhere
/// in a copied post, finds the entry with that address, and what the cache
/// lacks is not found. An index or a fingerprint names nothing.
#[test]
fn a_paste_finds_the_cached_entry_its_address_names() {
    let (registry, list) = (registry(), list());
    let view = view(&registry, Some(&list));
    for text in [
        address(17).encode(),
        format!("  zcash-vote-delegate v1 {}\nDelegate to me!", address(17)),
    ] {
        assert_eq!(found(view.lookup(&text)), alice(), "{text}");
    }
    assert_eq!(view.lookup(&address(99).encode()), DelegateLookup::NotFound);
    for text in ["alice", "17", "#17", &address(17).fingerprint()] {
        assert_eq!(view.lookup(text), DelegateLookup::Unrecognized, "{text}");
    }
}
