//! Expected outputs as pure functions of each case's inputs, computed through
//! the crate's public API. [`recompute`] rebuilds the whole file from its
//! inputs, so the committed file cannot drift from the crate.

use zcash_vote_delegate::{
    delegate_entry_store_key, is_canonical_handle, is_canonical_proof_id, proxy_batch_digest,
    proxy_batch_sighash, DelegateAddress, ProxyChainError, ProxyDelegateEntry,
    ProxyDelegationActionFields, ProxyDelegationBatchFields, PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN,
    VOTE_CODESPACE,
};

use super::{bytes, decode_hex, error_name, hex32, hex_of, model::*};

/// The file with every `expected` recomputed from its `inputs`, and the
/// domain and error tables taken from the crate.
pub fn recompute(file: &VectorFile) -> VectorFile {
    let domains: Vec<String> = file
        .domains
        .existing
        .iter()
        .cloned()
        .chain([PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN.to_owned()])
        .collect();
    VectorFile {
        format: file.format.clone(),
        contract: file.contract.clone(),
        generator: file.generator.clone(),
        d1: section(&file.d1, d1),
        handle: section(&file.handle, handle),
        proof_id: section(&file.proof_id, proof_id),
        domains: DomainsSection {
            existing: file.domains.existing.clone(),
            proxy_delegation: vec![PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN.to_owned()],
            prefix_free: prefix_free(&domains),
        },
        kv_keys: section(&file.kv_keys, kv_key),
        entry: section(&file.entry, entry),
        delegate_address: DelegateAddressSection {
            encoding: section(&file.delegate_address.encoding, address_encoding),
            decode: section(&file.delegate_address.decode, address_decode),
        },
        errors: ProxyChainError::ALL
            .into_iter()
            .map(|error| ErrorRow {
                name: error.name().to_owned(),
                code: error.code(),
                codespace: VOTE_CODESPACE.to_owned(),
            })
            .collect(),
    }
}

/// A section's cases with `expected` recomputed.
fn section<I: Clone, E>(cases: &[Case<I, E>], recompute: impl Fn(&I) -> E) -> Vec<Case<I, E>> {
    cases
        .iter()
        .map(|case| Case {
            name: case.name.clone(),
            inputs: case.inputs.clone(),
            expected: recompute(&case.inputs),
        })
        .collect()
}

/// D1 and the batch identity for one batch.
fn d1(inputs: &D1Inputs) -> D1Expected {
    let batch = ProxyDelegationBatchFields {
        vote_round_id: hex32(&inputs.vote_round_id),
        vote_comm_tree_anchor_height: inputs.vote_comm_tree_anchor_height,
        expiry_height: inputs.expiry_height,
        registration_van_cmx: inputs.registration_van_cmx.as_deref().map(hex32),
        dcs: inputs
            .dcs
            .iter()
            .map(|dc| ProxyDelegationActionFields {
                r_vpk: hex32(&dc.r_vpk),
                van_nullifier: hex32(&dc.van_nullifier),
                vote_authority_note_new: hex32(&dc.vote_authority_note_new),
                proxy_delegation_commitment: hex32(&dc.proxy_delegation_commitment),
                dc_slot_nullifier: hex32(&dc.dc_slot_nullifier),
            })
            .collect(),
    };
    D1Expected {
        d1: hex_of(&proxy_batch_sighash(&inputs.chain_id, &batch).unwrap()),
        batch_digest: hex_of(&proxy_batch_digest(&inputs.chain_id, &batch).unwrap()),
    }
}

/// Whether an X handle is canonical.
fn handle(inputs: &HandleInputs) -> CanonicalExpected {
    CanonicalExpected {
        canonical: is_canonical_handle(&inputs.handle),
    }
}

/// Whether an X post id is canonical.
fn proof_id(inputs: &ProofIdInputs) -> CanonicalExpected {
    CanonicalExpected {
        canonical: is_canonical_proof_id(&inputs.proof_id),
    }
}

/// Whether no string in `items` is a prefix of another, equal ones included.
pub fn prefix_free(items: &[String]) -> bool {
    items.iter().enumerate().all(|(i, shorter)| {
        items
            .iter()
            .enumerate()
            .all(|(j, longer)| i == j || !longer.starts_with(shorter.as_str()))
    })
}

/// One registry entry key.
fn kv_key(inputs: &KvKeyInputs) -> KvKeyExpected {
    assert_eq!(inputs.kind, "entry", "unknown store key kind");
    KvKeyExpected {
        key: hex_of(&delegate_entry_store_key(inputs.delegate_index)),
    }
}

/// The entry a stored value decodes to. The value must decode.
fn entry(inputs: &EntryInputs) -> EntryExpected {
    let entry = ProxyDelegateEntry::decode(&decode_hex(&inputs.value))
        .unwrap_or_else(|error| panic!("an entry case is refused: {error}"));
    EntryExpected {
        entry: EntryFields {
            index: entry.index,
            address: entry.address.encode(),
            handle: entry.handle,
            proof_id: entry.proof_id,
            status: entry.status.code(),
            status_reason: entry.status_reason,
            registered_height: entry.registered_height,
        },
    }
}

/// The `sv1…` string and fingerprint of one address.
fn address_encoding(inputs: &AddressEncodingInputs) -> AddressEncodingExpected {
    let address = DelegateAddress::from_bytes(bytes(&inputs.bytes));
    AddressEncodingExpected {
        address: address.encode(),
        fingerprint: address.fingerprint(),
    }
}

/// The bytes an `sv1…` string decodes to, or why it is refused.
fn address_decode(inputs: &AddressTextInputs) -> AddressDecodeExpected {
    match DelegateAddress::decode(&inputs.text) {
        Ok(address) => AddressDecodeExpected {
            bytes: Some(hex_of(&address.to_bytes())),
            error: None,
        },
        Err(error) => AddressDecodeExpected {
            bytes: None,
            error: Some(error_name(error)),
        },
    }
}
