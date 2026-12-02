//! The delegate address, its `sv1` encoding and its fingerprint (contract
//! §11.2).
//!
//! A registry entry is identified by the 20-byte account address of the
//! delegate's vote chain account, shown as classic BIP-173 bech32 (not
//! bech32m) with HRP `sv`, lowercase only.

use std::fmt;

use bech32::{primitives::decode::CheckedHrpstring, Bech32, Hrp};

/// Human-readable part of a delegate address.
pub const DELEGATE_ADDRESS_HRP: &str = "sv";

/// An `sv1` string could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegateAddressError {
    /// Not a bech32 string, or its checksum fails (a bech32m checksum
    /// included).
    NotBech32,
    /// The human-readable part is not `sv`.
    WrongHrp,
    /// The data does not decode to exactly 20 bytes.
    WrongLength {
        /// Number of bytes the data decodes to.
        actual: usize,
    },
    /// Not the canonical encoding: upper case, or padding bits after the 20
    /// bytes.
    NonCanonical,
}

impl fmt::Display for DelegateAddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBech32 => f.write_str("delegate address is not a bech32 string"),
            Self::WrongHrp => f.write_str("delegate address does not start with sv1"),
            Self::WrongLength { actual } => {
                write!(f, "delegate address must be 20 bytes, got {actual}")
            }
            Self::NonCanonical => f.write_str("delegate address is not canonically encoded"),
        }
    }
}

impl std::error::Error for DelegateAddressError {}

/// The 20-byte account address of a delegate entry.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DelegateAddress([u8; 20]);

impl DelegateAddress {
    /// Wraps the 20 bytes the chain stores.
    pub const fn from_bytes(address: [u8; 20]) -> Self {
        Self(address)
    }

    /// The 20 bytes as the chain stores them.
    pub const fn to_bytes(&self) -> [u8; 20] {
        self.0
    }

    /// The canonical `sv1…` string: lower-case bech32.
    pub fn encode(&self) -> String {
        bech32::encode::<Bech32>(Hrp::parse_unchecked(DELEGATE_ADDRESS_HRP), &self.0)
            .expect("20 bytes under a short HRP is far below the bech32 length limit")
    }

    /// Decodes an `sv1…` string. Only the canonical encoding is accepted, so
    /// an address has one accepted text.
    pub fn decode(text: &str) -> Result<Self, DelegateAddressError> {
        let checked =
            CheckedHrpstring::new::<Bech32>(text).map_err(|_| DelegateAddressError::NotBech32)?;
        if checked.hrp() != Hrp::parse_unchecked(DELEGATE_ADDRESS_HRP) {
            return Err(DelegateAddressError::WrongHrp);
        }
        let decoded: Vec<u8> = checked.byte_iter().collect();
        let wrong_length = DelegateAddressError::WrongLength {
            actual: decoded.len(),
        };
        let address = Self(decoded.try_into().map_err(|_| wrong_length)?);
        if address.encode() != text {
            return Err(DelegateAddressError::NonCanonical);
        }
        Ok(address)
    }

    /// The address's fingerprint, its first 80 bits: the first 16 data
    /// characters of its `sv1` string, grouped as `xxxx-xxxx-xxxx-xxxx`, and
    /// shown in full as `#17 · xxxx-xxxx-xxxx-xxxx` (contract §11.2).
    pub fn fingerprint(&self) -> String {
        let encoded = self.encode();
        let data = &encoded[DELEGATE_ADDRESS_HRP.len() + 1..][..16];
        format!(
            "{}-{}-{}-{}",
            &data[..4],
            &data[4..8],
            &data[8..12],
            &data[12..]
        )
    }
}

impl fmt::Display for DelegateAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

impl fmt::Debug for DelegateAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DelegateAddress({})", self.encode())
    }
}
