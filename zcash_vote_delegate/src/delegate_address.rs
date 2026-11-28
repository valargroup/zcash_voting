//! The delegate address, its `sv1` encoding and its fingerprint (contract
//! §11.2).
//!
//! A registry entry is identified by the 20-byte account address of the
//! delegate's vote chain account, shown as classic BIP-173 bech32 (not
//! bech32m) with HRP `sv`, lowercase only. See [`DelegateFingerprint`] for the
//! fingerprint.

use std::fmt;

use bech32::{primitives::decode::CheckedHrpstring, Bech32, Hrp};

/// Human-readable part of a delegate address.
pub const DELEGATE_ADDRESS_HRP: &str = "sv";

/// The bech32 data alphabet. A character's position is its 5-bit value.
const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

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

/// A delegate address fingerprint could not be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FingerprintParseError {
    /// Not four groups of four characters joined by `-`.
    WrongFormat,
    /// A character is not a lower-case bech32 data character.
    InvalidCharacter,
}

impl fmt::Display for FingerprintParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::WrongFormat => "fingerprint must be four groups of four characters",
            Self::InvalidCharacter => "fingerprint has a character outside the bech32 alphabet",
        })
    }
}

impl std::error::Error for FingerprintParseError {}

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
    /// the case-sensitive marker comparison stays exact.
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

    /// The address's [`DelegateFingerprint`].
    pub fn fingerprint(&self) -> DelegateFingerprint {
        let mut prefix = [0u8; 10];
        prefix.copy_from_slice(&self.0[..10]);
        DelegateFingerprint(prefix)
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

/// The first 80 bits of a delegate address, shown as the first 16 data
/// characters of its `sv1` string grouped as `xxxx-xxxx-xxxx-xxxx`, and in
/// full as `#17 · xxxx-xxxx-xxxx-xxxx` (contract §11.2).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DelegateFingerprint([u8; 10]);

impl DelegateFingerprint {
    /// Parses the grouped form, which must be lower case.
    pub fn parse(text: &str) -> Result<Self, FingerprintParseError> {
        let groups: Vec<&str> = text.split('-').collect();
        if groups.len() != 4 || groups.iter().any(|group| group.len() != 4) {
            return Err(FingerprintParseError::WrongFormat);
        }
        let mut bits = [0u8; 10];
        for (position, character) in groups.concat().bytes().enumerate() {
            let value = BECH32_CHARSET
                .iter()
                .position(|&candidate| candidate == character)
                .ok_or(FingerprintParseError::InvalidCharacter)?;
            for bit in 0..5 {
                if (value >> (4 - bit)) & 1 == 1 {
                    let offset = position * 5 + bit;
                    bits[offset / 8] |= 0x80 >> (offset % 8);
                }
            }
        }
        Ok(Self(bits))
    }
}

impl fmt::Display for DelegateFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for position in 0..16 {
            if position > 0 && position % 4 == 0 {
                f.write_str("-")?;
            }
            let value = (0..5).fold(0usize, |value, bit| {
                let offset = position * 5 + bit;
                (value << 1) | usize::from((self.0[offset / 8] >> (7 - offset % 8)) & 1)
            });
            write!(f, "{}", char::from(BECH32_CHARSET[value]))?;
        }
        Ok(())
    }
}

impl fmt::Debug for DelegateFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DelegateFingerprint({self})")
    }
}
