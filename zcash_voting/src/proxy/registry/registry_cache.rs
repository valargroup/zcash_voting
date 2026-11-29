//! The registry cache (contract §11.10), the wallet's unproven copy of
//! the whole registry. Fetching every entry hides which delegate the user
//! looks at. The host chooses when to refresh and may persist its serde form.

use std::collections::BTreeMap;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;
use zcash_vote_delegate::{DelegateAddress, DelegateStatus, ProxyDelegateEntry};

use super::base64_bytes;

/// The most entries the registry ever holds: `max_delegates` is at most
/// 2,000 and indices are never reused (contract §2.4, §5.5). The client
/// asks for this many, so one answer holds the whole registry.
pub const REGISTRY_LIMIT: u32 = 2_000;

/// The REST path of the whole registry.
pub fn registry_path() -> String {
    format!("/shielded-vote/v1/delegates?limit={REGISTRY_LIMIT}")
}

/// An answer from the vote chain that cannot be used.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ChainReadError {
    /// The chain answered with an unexpected HTTP status.
    #[error("the vote chain answered HTTP {status}")]
    Unavailable {
        /// The HTTP status.
        status: u16,
    },
    /// The answer is not in the shape the contract gives it.
    #[error("malformed vote chain answer: {message}")]
    Malformed {
        /// The first problem found.
        message: String,
    },
}

/// The wallet's copy of the registry on one chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryCache {
    chain_id: String,
    entries: BTreeMap<u32, ProxyDelegateEntry>,
}

impl RegistryCache {
    /// The cache for `chain_id` from the answer to [`registry_path`].
    ///
    /// The answer must hold the whole registry: at most [`REGISTRY_LIMIT`]
    /// entries, strictly ascending, and no continuation (`next_start_after`
    /// 0), so a server cannot skip an entry. Each entry must be one a
    /// registration could have written. Omitted fields read as zero and
    /// unknown ones are ignored.
    ///
    /// Fails with [`ChainReadError::Unavailable`] for a status other than 200
    /// and [`ChainReadError::Malformed`] for an answer that breaks these
    /// rules.
    pub fn from_response(
        chain_id: impl Into<String>,
        status: u16,
        body: &[u8],
    ) -> Result<Self, ChainReadError> {
        if status != 200 {
            return Err(ChainReadError::Unavailable { status });
        }
        let malformed = |message: String| ChainReadError::Malformed { message };
        let answer: RegistryWire = serde_json::from_slice(body)
            .map_err(|error| malformed(format!("the registry does not parse: {error}")))?;
        if answer.delegates.len() > REGISTRY_LIMIT as usize {
            return Err(malformed(format!(
                "the registry holds {} entries, more than {REGISTRY_LIMIT}",
                answer.delegates.len()
            )));
        }
        if answer.next_start_after != 0 {
            return Err(malformed(format!(
                "the registry continues after {}, so it is not whole",
                answer.next_start_after
            )));
        }
        let mut entries = BTreeMap::new();
        let mut last_index = 0;
        for wire in answer.delegates {
            if wire.index <= last_index {
                return Err(malformed(format!(
                    "entry {} is out of order after {last_index}",
                    wire.index
                )));
            }
            last_index = wire.index;
            entries.insert(wire.index, wire.into_entry().map_err(malformed)?);
        }
        Ok(Self {
            chain_id: chain_id.into(),
            entries,
        })
    }

    /// The chain the cache describes.
    pub fn chain_id(&self) -> &str {
        &self.chain_id
    }

    /// How many entries the cache holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entry `index`, if cached.
    pub fn entry(&self, index: u32) -> Option<&ProxyDelegateEntry> {
        self.entries.get(&index)
    }

    /// The cached entry for `address`: its live entry, or else its newest
    /// retired one. An address has at most one live entry, but a delegate
    /// who retires can register the same address again under a new index.
    pub fn entry_with_address(&self, address: &DelegateAddress) -> Option<&ProxyDelegateEntry> {
        let mut newest = None;
        for entry in self
            .entries
            .values()
            .rev()
            .filter(|entry| entry.address == *address)
        {
            if entry.status != DelegateStatus::Retired {
                return Some(entry);
            }
            newest.get_or_insert(entry);
        }
        newest
    }

    /// The cached live entries with the canonical `handle`, in index order.
    /// The chain keeps at most one.
    pub fn live_entries_with_handle<'a>(
        &'a self,
        handle: &'a str,
    ) -> impl Iterator<Item = &'a ProxyDelegateEntry> {
        self.entries
            .values()
            .filter(move |entry| entry.status != DelegateStatus::Retired && entry.handle == handle)
    }
}

impl Serialize for RegistryCache {
    /// Writes `{chain_id, entries}`, each entry as base64 of its protobuf form.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        StoredCache {
            chain_id: self.chain_id.clone(),
            entries: self
                .entries
                .values()
                .map(|entry| STANDARD.encode(entry.encode()))
                .collect(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RegistryCache {
    /// Reads what [`Serialize`] wrote, checking every entry as an answer
    /// does.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = StoredCache::deserialize(deserializer)?;
        let mut cache = Self {
            chain_id: stored.chain_id,
            entries: BTreeMap::new(),
        };
        for encoded in stored.entries {
            let entry = base64_bytes(&encoded)
                .ok_or_else(|| "an entry is not canonical base64".to_owned())
                .and_then(|bytes| {
                    ProxyDelegateEntry::decode(&bytes).map_err(|error| error.to_string())
                })
                .map_err(de::Error::custom)?;
            cache.entries.insert(entry.index, entry);
        }
        Ok(cache)
    }
}

/// The serde form of [`RegistryCache`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCache {
    chain_id: String,
    entries: Vec<String>,
}

/// `QueryProxyDelegatesResponse` as the REST API encodes it.
#[derive(Deserialize)]
struct RegistryWire {
    #[serde(default)]
    delegates: Vec<EntryWire>,
    #[serde(default)]
    next_start_after: u32,
}

/// One `ProxyDelegateEntry`, with the address as its `sv1…` string.
#[derive(Deserialize)]
struct EntryWire {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    address: String,
    #[serde(default)]
    handle: String,
    #[serde(default)]
    proof_id: String,
    #[serde(default)]
    status: u32,
    #[serde(default)]
    status_reason: u32,
    #[serde(default)]
    registered_height: u64,
}

impl EntryWire {
    /// The entry, refused unless a registration could have written it.
    fn into_entry(self) -> Result<ProxyDelegateEntry, String> {
        let index = self.index;
        let invalid = |field: &str| format!("entry {index}'s {field} is invalid");
        let entry = ProxyDelegateEntry {
            index,
            address: DelegateAddress::decode(&self.address).map_err(|_| invalid("address"))?,
            handle: self.handle,
            proof_id: self.proof_id,
            status: DelegateStatus::from_code(self.status).ok_or_else(|| invalid("status"))?,
            status_reason: self.status_reason,
            registered_height: self.registered_height,
        };
        entry
            .check_fields()
            .map_err(|error| format!("entry {index}: {error}"))?;
        Ok(entry)
    }
}
