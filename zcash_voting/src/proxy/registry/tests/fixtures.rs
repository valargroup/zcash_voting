//! Registry fixtures built the way the chain builds them: entries encoded as
//! the chain stores them.

use serde_json::{json, Value};
use zcash_vote_delegate::{DelegateAddress, DelegateStatus, ProxyDelegateEntry};

use crate::{
    proxy::registry::{ProvenRecord, ProvenValue, RegistryCache, RegistryProofRequest},
    wire::FeaturedDelegate,
};

/// The vote chain the fixtures describe.
pub(super) const CHAIN_ID: &str = "zvote-1";
/// The round under test, a canonical round id.
pub(super) const ROUND_ID: &str =
    "0101010101010101010101010101010101010101010101010101010101010101";

/// Delegate address number `seed`.
pub(super) fn address(seed: u8) -> DelegateAddress {
    DelegateAddress::from_bytes([seed; 20])
}

/// The active entry `index` of `handle`, with address number `index`.
pub(super) fn entry(index: u32, handle: &str) -> ProxyDelegateEntry {
    ProxyDelegateEntry {
        index,
        address: address(index as u8),
        handle: handle.to_owned(),
        proof_id: format!("17900000000000000{index:02}"),
        status: DelegateStatus::Active,
        status_reason: 0,
        registered_height: 10,
    }
}

/// `entry` with `status`.
pub(super) fn with_status(entry: ProxyDelegateEntry, status: DelegateStatus) -> ProxyDelegateEntry {
    ProxyDelegateEntry { status, ..entry }
}

/// `entry` proven present at its own index.
pub(super) fn proven(entry: &ProxyDelegateEntry) -> ProvenRecord {
    entry_proof(entry.index, ProvenValue::Present(entry.encode()))
}

/// The proof of entry `index`.
pub(super) fn entry_proof(index: u32, value: ProvenValue) -> ProvenRecord {
    ProvenRecord {
        request: RegistryProofRequest {
            delegate_index: index,
        },
        value,
    }
}

/// `entry` as the REST API writes it: the address as its `sv1…` string, zero
/// values omitted.
pub(super) fn entry_json(entry: &ProxyDelegateEntry) -> Value {
    let mut value = json!({
        "index": entry.index,
        "address": entry.address.encode(),
        "handle": entry.handle,
        "proof_id": entry.proof_id,
        "registered_height": entry.registered_height,
        "added_later": "ignored",
    });
    if entry.status != DelegateStatus::Active {
        value["status"] = json!(entry.status.code());
    }
    if entry.status_reason != 0 {
        value["status_reason"] = json!(entry.status_reason);
    }
    value
}

/// A registry answer holding `entries`, continuing after `next`.
pub(super) fn registry_body(entries: &[Value], next: u32) -> Vec<u8> {
    json!({ "delegates": entries, "next_start_after": next })
        .to_string()
        .into_bytes()
}

/// A cache holding `entries`, read from the registry answer that lists them.
pub(super) fn cache(entries: &[ProxyDelegateEntry]) -> RegistryCache {
    let entries: Vec<Value> = entries.iter().map(entry_json).collect();
    RegistryCache::from_response(CHAIN_ID, 200, &registry_body(&entries, 0)).unwrap()
}

/// The featured row that names `entry`.
pub(super) fn featured(entry: &ProxyDelegateEntry) -> FeaturedDelegate {
    FeaturedDelegate {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        display_name: format!("Delegate {}", entry.index),
    }
}
