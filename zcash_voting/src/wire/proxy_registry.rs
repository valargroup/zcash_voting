//! Registry types of the client API (proxy delegation contracts-v1 §15.1),
//! with the contract's names, bridged to Dart. An answer with several kinds
//! is a kind enum plus the fields each kind fills.

use serde::{Deserialize, Serialize};

/// Which answer a paste or scan got (contract §11.10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateLookupKind {
    /// The text names a delegate in the registry cache.
    Found,
    /// The text names no delegate in the registry cache.
    NotFound,
    /// The text holds no canonical `sv1` address.
    Unrecognized,
}

/// The answer to a paste or scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateLookup {
    /// Which answer it is.
    pub kind: DelegateLookupKind,
    /// `Found`: the delegate. `None` for the other kinds.
    pub listing: Option<ProxyDelegateListing>,
}

/// A registry entry's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateEntryStatus {
    /// The delegate can ballot.
    Active,
    /// Coordinators suspended the entry, so it cannot ballot.
    Suspended,
    /// Coordinators retired the entry for good.
    Retired,
}

/// One delegate a wallet features on a network, shipped as app data
/// (contract §11.10). Changing who is featured takes an app release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeaturedDelegate {
    /// The registry index.
    pub index: u32,
    /// The entry's X handle, without `@`.
    pub handle: String,
    /// The entry's address, `sv1…`.
    pub address: String,
    /// The name the wallet shows for this delegate.
    pub display_name: String,
}

/// One delegate as Vizor shows it (contract §15.1), from the registry cache,
/// or at confirm from the proven entry (§11.11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyDelegateListing {
    /// The registry index.
    pub index: u32,
    /// The entry's X handle, without `@`.
    pub handle: String,
    /// The entry's address, `sv1…`. A choice of this delegate carries the
    /// index, handle and address shown here.
    pub address: String,
    /// The address's fingerprint, grouped as `xxxx-xxxx-xxxx-xxxx`.
    pub fingerprint: String,
    /// A label: the wallet features this entry and it is active.
    pub reviewed: bool,
    /// The featured row's name, while the wallet features this entry: a
    /// row names its index, handle and address.
    pub display_name: Option<String>,
    /// Whether the entry is active, suspended or retired.
    pub status: DelegateEntryStatus,
}

/// The pre-proving check's verdict on one chosen delegate, at confirm
/// (contract §11.11). Only `Ok` lets a commit through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateCheck {
    /// The proven entry is active and holds the choice's handle and address.
    Ok,
    /// Coordinators suspended the entry.
    Suspended,
    /// The entry is retired.
    Retired,
    /// The chain has no entry with this index.
    NotFound,
    /// The proven entry's address or handle is not the choice's, so it is
    /// not the delegate the delegator picked.
    Mismatch,
    /// The entry could not be proven. Retry later.
    CannotVerify,
}

/// One choice at confirm (contract §11.11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedDelegate {
    /// The verdict a commit takes.
    pub check: DelegateCheck,
    /// The confirm listing from the proven entry, `None` unless it is proven
    /// and decodes.
    pub listing: Option<ProxyDelegateListing>,
}
