//! Share-encryption suites a voting round can use.

use crate::types::VotingError;

/// How a round encrypts vote shares, identified on the wire by its `u32` id.
///
/// Each suite fixes the length of the round's `ea_pk`, so a validated key
/// names exactly one suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoSuite {
    /// Suite 0: El Gamal on Pallas, with a 32-byte compressed `ea_pk`. Rounds
    /// created before the suite 1 cutover use it.
    Pallas,
    /// Suite 1: P-521 El Gamal behind Pallas share commitments, with a
    /// 67-byte SEC1 compressed `ea_pk`.
    P521,
}

impl CryptoSuite {
    /// Returns the suite with wire id `id`, or `None` for an unknown suite.
    pub fn from_id(id: u32) -> Option<Self> {
        match id {
            0 => Some(Self::Pallas),
            voting_circuits::suite1::SUITE_ID => Some(Self::P521),
            _ => None,
        }
    }

    /// The suite's wire id.
    pub fn id(self) -> u32 {
        match self {
            Self::Pallas => 0,
            Self::P521 => voting_circuits::suite1::SUITE_ID,
        }
    }

    /// The exact `ea_pk` length this suite uses.
    pub fn ea_pk_len(self) -> usize {
        match self {
            Self::Pallas => voting_circuits::suite1::PALLAS_POINT_BYTES,
            Self::P521 => voting_circuits::suite1::P521_POINT_BYTES,
        }
    }

    /// Returns the suite whose key `ea_pk` is.
    ///
    /// A 32-byte key is suite 0 and is decoded later, when a proof uses it. A
    /// 67-byte key is suite 1 and must be a strict SEC1 compressed,
    /// non-identity P-521 point. Any other length is rejected.
    pub fn for_ea_pk(ea_pk: &[u8]) -> Result<Self, VotingError> {
        match ea_pk.len() {
            voting_circuits::suite1::PALLAS_POINT_BYTES => Ok(Self::Pallas),
            voting_circuits::suite1::P521_POINT_BYTES => {
                voting_circuits::suite1::decode_p521_point(ea_pk)
                    .map(|_| Self::P521)
                    .ok_or_else(|| VotingError::InvalidInput {
                        message: "ea_pk is not a valid SEC1 compressed P-521 point".to_string(),
                    })
            }
            len => Err(VotingError::InvalidInput {
                message: format!("ea_pk must be 32 or 67 bytes, got {len}"),
            }),
        }
    }
}
