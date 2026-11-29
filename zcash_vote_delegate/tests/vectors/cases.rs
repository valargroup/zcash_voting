//! Expected outputs as pure functions of each case's inputs, computed through
//! the crate's public API. [`recompute`] rebuilds the whole file from its
//! inputs, so the committed file cannot drift from the crate.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use zcash_vote_delegate::{
    dc_seed, delegate_entry_store_key, hotkey_round_key, is_canonical_handle,
    is_canonical_proof_id, proxy_batch_digest, proxy_batch_sighash, verify_wallet_list,
    DcSeedInputs, DcShareLayout, DelegateAddress, PinnedListKey, ProxyChainError,
    ProxyDelegateEntry, ProxyDelegationActionFields, ProxyDelegationBatchFields, WalletList,
    WalletListRow, ZcashNetwork, PROXY_DELEGATION_BATCH_SIGHASH_DOMAIN, VOTE_CODESPACE,
    WALLET_LIST_FORMAT,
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
        dc_secrets: section(&file.dc_secrets, dc_secrets),
        config_domains: ConfigDomainsSection {
            domains: file.config_domains.domains.clone(),
            prefix_free: prefix_free(&file.config_domains.domains),
        },
        wallet_list_payload: section(&file.wallet_list_payload, wallet_list_payload),
        wallet_list_document: section(&file.wallet_list_document, wallet_list_document),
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

/// The entry a stored value decodes to, or why it is refused.
fn entry(inputs: &EntryInputs) -> EntryExpected {
    match ProxyDelegateEntry::decode(&decode_hex(&inputs.value)) {
        Ok(entry) => EntryExpected {
            entry: Some(EntryFields {
                index: entry.index,
                address: entry.address.encode(),
                handle: entry.handle,
                proof_id: entry.proof_id,
                status: entry.status.code(),
                status_reason: entry.status_reason,
                registered_height: entry.registered_height,
            }),
            error: None,
        },
        Err(error) => EntryExpected {
            entry: None,
            error: Some(error_name(error)),
        },
    }
}

/// The `sv1…` string, fingerprint and display of one address.
fn address_encoding(inputs: &AddressEncodingInputs) -> AddressEncodingExpected {
    let address = DelegateAddress::from_bytes(bytes(&inputs.bytes));
    AddressEncodingExpected {
        address: address.encode(),
        fingerprint: address.fingerprint(),
        display: format!(
            "#{} \u{b7} {}",
            inputs.delegate_index,
            address.fingerprint()
        ),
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

/// `hrk` and `dc_seed` for one DC.
fn dc_secrets(inputs: &DcSecretsInputs) -> DcSecretsExpected {
    let network = match inputs.net_u8 {
        0 => ZcashNetwork::Mainnet,
        1 => ZcashNetwork::Testnet,
        2 => ZcashNetwork::Regtest,
        other => panic!("unknown net_u8 {other}"),
    };
    let layout = match inputs.layout {
        0 => DcShareLayout::Standard,
        1 => DcShareLayout::SingleShare,
        other => panic!("unknown layout {other}"),
    };
    let hrk = hotkey_round_key(
        &hex32(&inputs.hotkey_secret),
        network,
        &hex32(&inputs.round_id),
    );
    let seed = dc_seed(
        &hrk,
        &DcSeedInputs {
            van_nullifier: hex32(&inputs.van_nullifier),
            delegate_index: inputs.delegate_index,
            weight_ballots: inputs.weight_ballots,
            layout,
        },
    );
    DcSecretsExpected {
        hrk: hex_of(&hrk),
        dc_seed: hex_of(&seed),
    }
}

/// The wallet list a payload case describes.
pub fn wallet_list(inputs: &WalletListPayloadInputs) -> WalletList {
    WalletList {
        wallet_id: inputs.wallet_id.clone(),
        chain_id: inputs.chain_id.clone(),
        version: inputs.version,
        issued_at: inputs.issued_at,
        delegates: inputs
            .delegates
            .iter()
            .map(|row| WalletListRow {
                index: row.index,
                handle: row.handle.clone(),
                address: row.address.clone(),
                name: row.name.clone(),
            })
            .collect(),
    }
}

/// The wallet list file as its signer publishes it.
#[derive(Serialize)]
struct PublishedWalletList {
    format: &'static str,
    wallet_id: String,
    chain_id: String,
    version: u64,
    issued_at: u64,
    delegates: Vec<PublishedWalletListRow>,
    signatures: Vec<PublishedSignature>,
}

/// One published row.
#[derive(Serialize)]
struct PublishedWalletListRow {
    index: u32,
    handle: String,
    address: String,
    name: String,
}

/// One published signature.
#[derive(Serialize)]
struct PublishedSignature {
    key_id: String,
    alg: &'static str,
    sig: String,
}

/// The published file for `list` with `signatures` as `(key_id, signature)`:
/// pretty-printed JSON with a trailing newline.
pub fn render_wallet_list(list: &WalletList, signatures: &[(&str, [u8; 64])]) -> String {
    let published = PublishedWalletList {
        format: WALLET_LIST_FORMAT,
        wallet_id: list.wallet_id.clone(),
        chain_id: list.chain_id.clone(),
        version: list.version,
        issued_at: list.issued_at,
        delegates: list
            .delegates
            .iter()
            .map(|row| PublishedWalletListRow {
                index: row.index,
                handle: row.handle.clone(),
                address: row.address.clone(),
                name: row.name.clone(),
            })
            .collect(),
        signatures: signatures
            .iter()
            .map(|(key_id, sig)| PublishedSignature {
                key_id: (*key_id).to_owned(),
                alg: "ed25519",
                sig: STANDARD.encode(sig),
            })
            .collect(),
    };
    super::render(&published)
}

/// The payload of one wallet list, its signature by the case's signer, and
/// the published file; or the first rule it breaks.
fn wallet_list_payload(inputs: &WalletListPayloadInputs) -> WalletListPayloadExpected {
    let (signer_key, signing_key) = signer(&inputs.signer_secret_seed);
    let list = wallet_list(inputs);
    match list.payload() {
        Ok(payload) => {
            let signature = signing_key.sign(&payload).to_bytes();
            WalletListPayloadExpected {
                payload: Some(hex_of(&payload)),
                signer_key,
                signature: Some(hex_of(&signature)),
                document: Some(render_wallet_list(
                    &list,
                    &[(inputs.signer_key_id.as_str(), signature)],
                )),
                error: None,
            }
        }
        Err(error) => WalletListPayloadExpected {
            payload: None,
            signer_key,
            signature: None,
            document: None,
            error: Some(error.name().to_owned()),
        },
    }
}

/// A fetched wallet list's verdict under the case's pinned keys.
fn wallet_list_document(inputs: &WalletListDocumentInputs) -> WalletListDocumentExpected {
    let pinned: Vec<PinnedListKey> = inputs
        .pinned_keys
        .iter()
        .map(|key| PinnedListKey {
            key_id: key.key_id.clone(),
            public_key: hex32(&key.public_key),
        })
        .collect();
    match verify_wallet_list(
        inputs.document.as_bytes(),
        &inputs.wallet_id,
        &inputs.chain_id,
        &pinned,
    ) {
        Ok(verified) => WalletListDocumentExpected {
            payload: Some(hex_of(verified.payload())),
            signed_by: Some(verified.signed_by().to_owned()),
            error: None,
        },
        Err(error) => WalletListDocumentExpected {
            payload: None,
            signed_by: None,
            error: Some(error.name().to_owned()),
        },
    }
}

/// The RFC 8032 key for a vector secret seed, as hex, and its signing key.
fn signer(secret_seed: &str) -> (String, ed25519_zebra::SigningKey) {
    let signing_key = ed25519_zebra::SigningKey::from(hex32(secret_seed));
    let public_key: [u8; 32] = ed25519_zebra::VerificationKey::from(&signing_key).into();
    (hex_of(&public_key), signing_key)
}
