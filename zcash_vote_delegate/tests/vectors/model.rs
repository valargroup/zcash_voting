//! The JSON shape of `test-vectors/proxy_delegation_v1.json`.
//!
//! Bytes are lowercase hex, integers are JSON numbers, and an absent value is
//! `null`, except in the wallet list sections, which omit a field the case
//! does not use. Each case is `{name, inputs, expected}`: `expected` is a pure
//! function of `inputs`, computed by [`super::cases`]. An `error` field holds
//! the error's bare name ([`super::bare_name`]), and no error means success.
//! A `document` is the exact text a wallet fetches.

use serde::{Deserialize, Serialize};
use zcash_vote_delegate::WalletListRow;

/// One vector: its inputs and the outputs they must produce.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Case<I, E> {
    pub name: String,
    pub inputs: I,
    pub expected: E,
}

/// The whole file. Field order is the file's section order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorFile {
    pub format: String,
    pub contract: String,
    pub generator: String,
    pub d1: Vec<Case<D1Inputs, D1Expected>>,
    pub handle: Vec<Case<HandleInputs, CanonicalExpected>>,
    pub proof_id: Vec<Case<ProofIdInputs, CanonicalExpected>>,
    pub domains: DomainsSection,
    pub kv_keys: Vec<Case<KvKeyInputs, KvKeyExpected>>,
    pub entry: Vec<Case<EntryInputs, EntryExpected>>,
    /// Values the strict decoder refuses. Client-only, like `dc_secrets`:
    /// vote-sdk vendors `entry` but not this section.
    pub entry_refusals: Vec<Case<EntryInputs, EntryRefusalExpected>>,
    pub delegate_address: DelegateAddressSection,
    pub dc_secrets: Vec<Case<DcSecretsInputs, DcSecretsExpected>>,
    pub config_domains: ConfigDomainsSection,
    pub wallet_list_payload: Vec<Case<WalletListPayloadInputs, WalletListPayloadExpected>>,
    pub wallet_list_document: Vec<Case<WalletListDocumentInputs, WalletListDocumentExpected>>,
    pub errors: Vec<ErrorRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct D1Inputs {
    pub chain_id: String,
    pub vote_round_id: String,
    pub vote_comm_tree_anchor_height: u64,
    pub expiry_height: u64,
    pub registration_van_cmx: Option<String>,
    pub dcs: Vec<DcActionFields>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcActionFields {
    pub r_vpk: String,
    pub van_nullifier: String,
    pub vote_authority_note_new: String,
    pub proxy_delegation_commitment: String,
    pub dc_slot_nullifier: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct D1Expected {
    pub d1: String,
    pub batch_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandleInputs {
    pub handle: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofIdInputs {
    pub proof_id: String,
}

/// Whether an X handle or post id is canonical.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalExpected {
    pub canonical: bool,
}

/// The digest domains: the three existing `SVOTE_` sighash domains and D1's,
/// which together must be prefix-free.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainsSection {
    pub existing: Vec<String>,
    pub proxy_delegation: Vec<String>,
    pub prefix_free: bool,
}

/// The registry entry key, the one store key wallets prove.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KvKeyInputs {
    /// `entry`.
    pub kind: String,
    pub delegate_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KvKeyExpected {
    pub key: String,
}

/// The value bytes stored at an entry's key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryInputs {
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryExpected {
    pub entry: EntryFields,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryRefusalExpected {
    pub error: String,
}

/// A decoded `ProxyDelegateEntry`, with the address as its `sv1…` string;
/// `status` is 0 active, 1 suspended, 2 retired.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryFields {
    pub index: u32,
    pub address: String,
    pub handle: String,
    pub proof_id: String,
    pub status: u32,
    pub status_reason: u32,
    pub registered_height: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateAddressSection {
    pub encoding: Vec<Case<AddressEncodingInputs, AddressEncodingExpected>>,
    pub decode: Vec<Case<AddressTextInputs, AddressDecodeExpected>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressEncodingInputs {
    pub bytes: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressEncodingExpected {
    pub address: String,
    pub fingerprint: String,
}

/// An `sv1…` string as typed, pasted or scanned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressTextInputs {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressDecodeExpected {
    pub bytes: Option<String>,
    pub error: Option<String>,
}

/// One DC's secrets; `net_u8` is 0, 1 or 2 and `layout` is 0 or 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcSecretsInputs {
    pub hotkey_secret: String,
    pub net_u8: u8,
    pub round_id: String,
    pub van_nullifier: String,
    pub delegate_index: u32,
    pub weight_ballots: u64,
    pub layout: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DcSecretsExpected {
    pub hrk: String,
    pub dc_seed: String,
}

/// The signing domains of the config family, and whether they are
/// prefix-free.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDomainsSection {
    pub domains: Vec<String>,
    pub prefix_free: bool,
}

/// A list to sign. Only a case that signs names its signer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListPayloadInputs {
    pub wallet_id: String,
    pub chain_id: String,
    pub version: u64,
    pub issued_at: u64,
    pub delegates: Vec<WalletListRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_secret_seed: Option<String>,
}

/// A signed list's outputs, or the error alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListPayloadExpected {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListDocumentInputs {
    pub document: String,
    pub wallet_id: String,
    pub chain_id: String,
    pub pinned_keys: Vec<PinnedKeyInputs>,
}

/// A key a wallet pins for its list, with the `key_id` its signatures carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedKeyInputs {
    pub key_id: String,
    pub public_key: String,
}

/// A verified document's payload and signer, or the error alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListDocumentExpected {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One row of the chain's error table that wallets act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorRow {
    pub name: String,
    pub code: u32,
    pub codespace: String,
}
