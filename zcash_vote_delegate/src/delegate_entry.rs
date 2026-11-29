//! The delegate registry entry (contract §3.1), stored at
//! [`delegate_entry_store_key`](crate::delegate_entry_store_key) and proven by
//! wallets before a commit (§11.6).
//!
//! The chain writes deterministic protobuf: fields in number order, zero values
//! omitted, minimal varints. [`ProxyDelegateEntry::decode`] accepts only those
//! bytes, so a value the chain could not have written is refused. Field 3 is
//! reserved and must be absent.

use std::fmt;

use prost::Message as _;

use crate::{is_canonical_handle, is_canonical_proof_id, DelegateAddress};

/// A registry entry's status. A live entry is active or suspended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum DelegateStatus {
    /// The delegate can ballot. Wire code 0.
    Active = 0,
    /// Suspended by coordinators: the delegate cannot ballot or retire. Wire
    /// code 1.
    Suspended = 1,
    /// Retired by its own address or by coordinators, for good. Wire code 2.
    Retired = 2,
}

impl DelegateStatus {
    /// The status's wire code.
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// The status for a wire code, or `None` for a code above 2.
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Active),
            1 => Some(Self::Suspended),
            2 => Some(Self::Retired),
            _ => None,
        }
    }
}

/// A delegate registry entry as the chain stores it (`ProxyDelegateEntry`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyDelegateEntry {
    /// The entry's index `d`, at least 1.
    pub index: u32,
    /// The entry's account address, for life.
    pub address: DelegateAddress,
    /// The canonical X handle (contracts-v1 §2.5).
    pub handle: String,
    /// The canonical id of the X post that carries the marker.
    pub proof_id: String,
    /// Whether the entry is active, suspended or retired.
    pub status: DelegateStatus,
    /// The coordinators' reason code for a suspension or retirement, else 0.
    pub status_reason: u32,
    /// The height the entry was registered at.
    pub registered_height: u64,
}

/// Bytes that are not the chain's encoding of a [`ProxyDelegateEntry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryDecodeError {
    /// The bytes are not protobuf of this message: they end inside a field,
    /// hold a malformed varint, or give a field the wrong wire type.
    Malformed,
    /// A field holds a value no registration could have written: index 0, an
    /// address that is not 20 bytes, an unknown status, or a handle or post
    /// id that is not canonical.
    InvalidValue {
        /// The field, such as `handle`.
        field: &'static str,
    },
    /// The bytes decode but are not the chain's deterministic encoding, such
    /// as an unknown or repeated field, an explicit zero, or an overlong
    /// varint.
    NonCanonical,
}

impl fmt::Display for EntryDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("registry entry bytes are not protobuf of the entry"),
            Self::InvalidValue { field } => {
                write!(f, "registry entry field {field} holds an invalid value")
            }
            Self::NonCanonical => {
                f.write_str("registry entry bytes are not the chain's deterministic encoding")
            }
        }
    }
}

impl std::error::Error for EntryDecodeError {}

/// `ProxyDelegateEntry` as protobuf declares it. The text fields are read
/// as bytes, so invalid UTF-8 is an invalid value rather than malformed
/// protobuf.
#[derive(Clone, PartialEq, prost::Message)]
struct EntryMessage {
    #[prost(uint32, tag = "1")]
    index: u32,
    #[prost(bytes = "vec", tag = "2")]
    address: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    handle: Vec<u8>,
    #[prost(bytes = "vec", tag = "5")]
    proof_id: Vec<u8>,
    #[prost(uint32, tag = "6")]
    status: u32,
    #[prost(uint32, tag = "7")]
    status_reason: u32,
    #[prost(uint64, tag = "8")]
    registered_height: u64,
}

impl ProxyDelegateEntry {
    /// Checks the field rules the types do not already hold: an index of at
    /// least 1, and a canonical handle and post id.
    pub fn check_fields(&self) -> Result<(), EntryDecodeError> {
        let invalid = |field| Err(EntryDecodeError::InvalidValue { field });
        if self.index == 0 {
            return invalid("index");
        }
        if !is_canonical_handle(&self.handle) {
            return invalid("handle");
        }
        if !is_canonical_proof_id(&self.proof_id) {
            return invalid("proof_id");
        }
        Ok(())
    }

    /// Decodes a registry entry's value bytes. Fails unless `bytes` equal
    /// [`Self::encode`] of the result and pass [`Self::check_fields`].
    pub fn decode(bytes: &[u8]) -> Result<Self, EntryDecodeError> {
        let message = EntryMessage::decode(bytes).map_err(|_| EntryDecodeError::Malformed)?;
        let invalid = |field| EntryDecodeError::InvalidValue { field };
        let text = |bytes: Vec<u8>, field| String::from_utf8(bytes).map_err(|_| invalid(field));
        let entry = Self {
            index: message.index,
            address: <[u8; 20]>::try_from(message.address)
                .map(DelegateAddress::from_bytes)
                .map_err(|_| invalid("address"))?,
            handle: text(message.handle, "handle")?,
            proof_id: text(message.proof_id, "proof_id")?,
            status: DelegateStatus::from_code(message.status).ok_or(invalid("status"))?,
            status_reason: message.status_reason,
            registered_height: message.registered_height,
        };
        entry.check_fields()?;
        if entry.encode() != bytes {
            return Err(EntryDecodeError::NonCanonical);
        }
        Ok(entry)
    }

    /// The chain's deterministic encoding (see the module doc).
    pub fn encode(&self) -> Vec<u8> {
        EntryMessage {
            index: self.index,
            address: self.address.to_bytes().to_vec(),
            handle: self.handle.clone().into_bytes(),
            proof_id: self.proof_id.clone().into_bytes(),
            status: self.status.code(),
            status_reason: self.status_reason,
            registered_height: self.registered_height,
        }
        .encode_to_vec()
    }
}
