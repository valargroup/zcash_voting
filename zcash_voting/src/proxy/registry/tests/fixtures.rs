//! Registry fixtures built the way the chain and the publishers build them:
//! entries encoded as the chain stores them and a wallet list signed with a
//! real Ed25519 key.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use zcash_vote_delegate::{
    DelegateAddress, DelegateStatus, PinnedListKey, ProxyDelegateEntry, VerifiedWalletList,
    WalletList, WalletListRow,
};

use crate::proxy::registry::{
    ProvenRecord, ProvenValue, RegistryCache, RegistryProofRequest, WalletListPin,
};

/// The vote chain the fixtures describe.
pub(super) const CHAIN_ID: &str = "zvote-1";
/// The round under test, a canonical round id.
pub(super) const ROUND_ID: &str =
    "0101010101010101010101010101010101010101010101010101010101010101";
/// When the fixture list was signed.
pub(super) const ISSUED_AT: u64 = 1_790_000_000;
/// The wallet the fixture list belongs to.
pub(super) const WALLET_ID: &str = "vizor";
/// The `key_id` the wallet pins.
pub(super) const PINNED_KEY_ID: &str = "valargroup";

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

/// The key that signs the wallet's list.
pub(super) fn list_signer() -> SigningKey {
    SigningKey::from_bytes(&[9; 32])
}

/// What the fixture wallet pins on [`CHAIN_ID`].
pub(super) fn pin() -> WalletListPin {
    WalletListPin {
        wallet_id: WALLET_ID.to_owned(),
        chain_id: CHAIN_ID.to_owned(),
        keys: vec![PinnedListKey {
            key_id: PINNED_KEY_ID.to_owned(),
            public_key: list_signer().verifying_key().to_bytes(),
        }],
    }
}

/// The wallet list row that describes `entry`.
pub(super) fn row(entry: &ProxyDelegateEntry) -> WalletListRow {
    WalletListRow {
        index: entry.index,
        handle: entry.handle.clone(),
        address: entry.address.encode(),
        name: format!("Delegate {}", entry.index),
    }
}

/// Version `version` of the wallet's list.
pub(super) fn wallet_list(version: u64, rows: Vec<WalletListRow>) -> WalletList {
    WalletList {
        wallet_id: WALLET_ID.to_owned(),
        chain_id: CHAIN_ID.to_owned(),
        version,
        issued_at: ISSUED_AT,
        delegates: rows,
    }
}

/// `list` as its signer publishes it, signed by `signer` under `key_id`.
pub(super) fn list_document(list: &WalletList, signer: &SigningKey, key_id: &str) -> Vec<u8> {
    let payload = list.payload().unwrap();
    let rows: Vec<Value> = list
        .delegates
        .iter()
        .map(|row| {
            json!({
                "index": row.index,
                "handle": row.handle,
                "address": row.address,
                "name": row.name,
            })
        })
        .collect();
    json!({
        "format": "zcash-vote-wallet-list/v1",
        "wallet_id": list.wallet_id,
        "chain_id": list.chain_id,
        "version": list.version,
        "issued_at": list.issued_at,
        "delegates": rows,
        "signatures": [{
            "key_id": key_id,
            "alg": "ed25519",
            "sig": BASE64.encode(signer.sign(&payload).to_bytes()),
        }],
    })
    .to_string()
    .into_bytes()
}

/// `list` verified under [`pin`].
pub(super) fn verified(list: &WalletList) -> VerifiedWalletList {
    pin()
        .verify(&list_document(list, &list_signer(), PINNED_KEY_ID))
        .unwrap()
}
