//! The JSON shape of `test-vectors/proxy_delegation_v1.json`.
//!
//! Bytes are lowercase hex, integers are JSON numbers, and an absent value is
//! `null`. Each case is `{name, inputs, expected}`: `expected` is a pure
//! function of `inputs`, computed by [`super::cases`]. An `error` field holds
//! the error's bare name ([`super::error_name`]), and `null` means success. A
//! `document` is the exact text a wallet fetches.

use serde::{Deserialize, Serialize};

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
    pub delegate_address: DelegateAddressSection,
    pub dc_secrets: Vec<Case<DcSecretsInputs, DcSecretsExpected>>,
    pub marker: Vec<Case<MarkerInputs, MarkerExpected>>,
    pub lookalike: LookalikeSection,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KvKeyInputs {
    /// `entry`, `address`, `handle`, `next_index`, `params`, `ballot` or
    /// `pool_share_count`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate_index: Option<u32>,
    /// An `sv1…` address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vote_round_id: Option<String>,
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
    pub entry: Option<EntryFields>,
    pub error: Option<String>,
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

/// `delegate_index` only feeds the display form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressEncodingInputs {
    pub bytes: String,
    pub delegate_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressEncodingExpected {
    pub address: String,
    pub fingerprint: String,
    pub display: String,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerInputs {
    pub text: String,
}

/// For a valid marker, the parsed address and the canonical text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerExpected {
    pub address: Option<String>,
    pub canonical_text: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookalikeSection {
    pub fold: Vec<Case<FoldInputs, FoldExpected>>,
    pub pairs: Vec<Case<PairInputs, PairExpected>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldInputs {
    pub handle: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldExpected {
    pub folded: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairInputs {
    pub a: String,
    pub b: String,
}

/// `distance` is the OSA distance between the folds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExpected {
    pub fold_a: String,
    pub fold_b: String,
    pub distance: usize,
    pub lookalike: bool,
}

/// The signing domains of the config family, and whether they are
/// prefix-free.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDomainsSection {
    pub domains: Vec<String>,
    pub prefix_free: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListPayloadInputs {
    pub wallet_id: String,
    pub chain_id: String,
    pub version: u64,
    pub issued_at: u64,
    pub reserved_names: Vec<String>,
    pub delegates: Vec<WalletListRowInputs>,
    pub signer_key_id: String,
    pub signer_secret_seed: String,
}

/// One wallet list row; `address` is an `sv1…` string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListRowInputs {
    pub index: u32,
    pub handle: String,
    pub address: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListPayloadExpected {
    pub payload: Option<String>,
    pub signer_key: String,
    pub signature: Option<String>,
    pub document: Option<String>,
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletListDocumentExpected {
    pub payload: Option<String>,
    pub signed_by: Option<String>,
    pub error: Option<String>,
}

/// One row of the chain's error table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorRow {
    pub name: String,
    pub code: u32,
    pub codespace: String,
}
