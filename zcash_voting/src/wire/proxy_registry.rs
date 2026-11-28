//! Registry types of the client API (proxy delegation contracts-v1 §15.1),
//! with the contract's names, bridged to Dart.

use serde::{Deserialize, Serialize};

/// The answer to a paste or scan (contract §11.10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateLookup {
    /// The text names this delegate.
    Found {
        /// The delegate.
        listing: ProxyDelegateListing,
    },
    /// The text names no delegate in the registry cache.
    NotFound,
    /// The text is not a marker post, an address, an index or a fingerprint.
    Unrecognized,
}

/// A registry entry's status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegateEntryStatus {
    /// The delegate can ballot.
    Active,
    /// Coordinators suspended the entry, so it cannot ballot or retire.
    Suspended,
    /// The entry is retired for good, by its own address or by coordinators.
    Retired,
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
    /// A label: the wallet's list has a row for this index with the entry's
    /// handle and address, and the entry is active.
    pub reviewed: bool,
    /// The name in the wallet list's row for this index, if it has one.
    pub display_name: Option<String>,
    /// The entry was registered after the round was created. Display only.
    pub new_this_round: bool,
    /// Whether the entry is active, suspended or retired.
    pub status: DelegateEntryStatus,
    /// A wallet list handle or reserved name the handle looks like, shown
    /// as "Looks like @member".
    pub lookalike_of: Option<String>,
}

/// What browse shows: the wallet's verified list (contract §11.10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyDelegateBrowse {
    /// The list's rows the registry cache holds, in list order.
    pub listed: Vec<ProxyDelegateListing>,
    /// The shown list's version.
    pub list_version: Option<u64>,
    /// When the shown list was signed, in unix seconds.
    pub list_issued_at: Option<u64>,
    /// No verified list is available, so browse is empty.
    pub list_unavailable: bool,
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
