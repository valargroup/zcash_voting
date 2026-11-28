//! The registration marker a delegate posts on X (contract §11.5).
//!
//! ```text
//! zcash-vote-delegate v1 sv1…
//! ```
//!
//! Coordinators compare the post with it by hand, and a wallet accepts a
//! pasted marker. A text matches when, trimmed and with each inner whitespace
//! run collapsed to one space, it equals this form exactly, case included.
//! Whitespace is Unicode `White_Space`, as Rust's `char::is_whitespace` and
//! Go's `unicode.IsSpace` both use.

use std::fmt;

use crate::{DelegateAddress, DelegateAddressError};

/// The marker's first word.
pub const MARKER_PREFIX: &str = "zcash-vote-delegate";
/// The marker version this crate writes and accepts.
pub const MARKER_VERSION: &str = "v1";

/// A text is not a valid marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerError {
    /// The text does not start with `zcash-vote-delegate`.
    NotAMarker,
    /// The second word is not `v1`.
    UnsupportedVersion,
    /// The version is not followed by exactly one word, the address.
    Malformed,
    /// That word is not a canonical `sv1` address.
    InvalidAddress(DelegateAddressError),
}

impl fmt::Display for MarkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAMarker => write!(f, "text does not start with {MARKER_PREFIX}"),
            Self::UnsupportedVersion => write!(f, "marker version is not {MARKER_VERSION}"),
            Self::Malformed => f.write_str("marker is not the prefix, the version and one address"),
            Self::InvalidAddress(error) => write!(f, "marker address: {error}"),
        }
    }
}

impl std::error::Error for MarkerError {}

/// A parsed registration marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelegateMarker {
    /// The address being registered.
    pub address: DelegateAddress,
}

impl DelegateMarker {
    /// The marker's canonical text, the exact string a delegate posts.
    pub fn to_text(&self) -> String {
        format!("{MARKER_PREFIX} {MARKER_VERSION} {}", self.address.encode())
    }

    /// Parses a post's whole text. Succeeds exactly when the normalized text
    /// equals [`Self::to_text`] of the result.
    pub fn parse(post_text: &str) -> Result<Self, MarkerError> {
        let words: Vec<&str> = post_text.split_whitespace().collect();
        let address = match words.as_slice() {
            _ if words.first() != Some(&MARKER_PREFIX) => return Err(MarkerError::NotAMarker),
            [_, version, ..] if *version != MARKER_VERSION => {
                return Err(MarkerError::UnsupportedVersion)
            }
            [_, _, address] => *address,
            _ => return Err(MarkerError::Malformed),
        };
        let address = DelegateAddress::decode(address).map_err(MarkerError::InvalidAddress)?;
        Ok(Self { address })
    }
}
