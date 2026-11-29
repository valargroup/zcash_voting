//! The registry cache reads the whole registry from one `GET /delegates`
//! answer as the REST API encodes it, refuses an answer a server could use to
//! skip or garble an entry, finds entries by index, address and handle, and
//! survives its serde form.

use serde_json::{json, Value};
use zcash_vote_delegate::{DelegateStatus, ProxyDelegateEntry};

use super::fixtures::{address, cache, entry, entry_json, registry_body, with_status, CHAIN_ID};
use crate::proxy::registry::{registry_path, ChainReadError, RegistryCache};

#[test]
fn the_registry_reads_entries_as_the_rest_api_encodes_them() {
    assert_eq!(registry_path(), "/shielded-vote/v1/delegates?limit=2000");
    let mut suspended = with_status(entry(9, "bob"), DelegateStatus::Suspended);
    suspended.status_reason = 4;
    let body = registry_body(&[entry_json(&entry(5, "alice")), entry_json(&suspended)], 0);
    let cache = RegistryCache::from_response(CHAIN_ID, 200, &body).unwrap();
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.entry(9), Some(&suspended));
    assert!(RegistryCache::from_response(CHAIN_ID, 200, b"{}")
        .unwrap()
        .is_empty());
}

#[test]
fn an_answer_that_could_skip_or_garble_an_entry_is_refused() {
    let entries = [entry_json(&entry(5, "alice")), entry_json(&entry(9, "bob"))];
    let edited = |field: &str, value: Value| {
        let mut edited = entry_json(&entry(7, "carol"));
        edited[field] = value;
        registry_body(&[edited], 0)
    };
    for (case, body) in [
        (
            "entries out of order",
            registry_body(&[entries[1].clone(), entries[0].clone()], 0),
        ),
        ("an answer that continues", registry_body(&entries, 9)),
        ("an uppercase handle", edited("handle", json!("Carol"))),
        (
            "an uppercase address",
            edited("address", json!(address(7).encode().to_uppercase())),
        ),
    ] {
        assert!(
            matches!(
                RegistryCache::from_response(CHAIN_ID, 200, &body),
                Err(ChainReadError::Malformed { .. })
            ),
            "{case}"
        );
    }
    assert_eq!(
        RegistryCache::from_response(CHAIN_ID, 503, b"{}"),
        Err(ChainReadError::Unavailable { status: 503 })
    );
}

#[test]
fn the_cache_finds_entries_by_index_and_address() {
    let cache = cache(&[entry(5, "alice"), entry(9, "bob")]);
    assert_eq!(cache.entry(9).map(|entry| entry.index), Some(9));
    assert_eq!(
        cache
            .entry_with_address(&address(5))
            .map(|entry| entry.index),
        Some(5)
    );
    assert!(cache.entry_with_address(&address(1)).is_none());
}

/// Regression: an address that retired and registered again resolves to its
/// live entry, not the retired one with the lower index.
#[test]
fn an_address_lookup_prefers_the_live_entry() {
    let cache = cache(&[
        with_status(entry(5, "alice"), DelegateStatus::Retired),
        ProxyDelegateEntry {
            address: address(5),
            ..entry(9, "alice_new")
        },
    ]);
    assert_eq!(
        cache.entry_with_address(&address(5)).map(|e| e.index),
        Some(9)
    );
}

/// A handle names its live entries: a retired entry no longer holds it.
#[test]
fn the_cache_finds_a_handle_s_live_entries() {
    let cache = cache(&[
        with_status(entry(5, "alice"), DelegateStatus::Retired),
        with_status(entry(9, "alice"), DelegateStatus::Suspended),
    ]);
    let found = |handle| -> Vec<u32> {
        cache
            .live_entries_with_handle(handle)
            .map(|entry| entry.index)
            .collect()
    };
    assert_eq!(found("alice"), [9]);
    assert_eq!(found("bob"), [0u32; 0]);
}

#[test]
fn the_cache_round_trips_through_its_serde_form() {
    let cache = cache(&[
        entry(5, "alice"),
        with_status(entry(9, "bob"), DelegateStatus::Retired),
    ]);
    let stored = serde_json::to_string(&cache).unwrap();
    let restored: RegistryCache = serde_json::from_str(&stored).unwrap();
    assert_eq!(restored, cache);
    assert_eq!(restored.chain_id(), CHAIN_ID);
    assert!(
        serde_json::from_str::<RegistryCache>(r#"{"chain_id":"zvote-1","entries":["AAAA"]}"#)
            .is_err()
    );
}
