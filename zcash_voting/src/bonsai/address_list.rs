//! Download verification and local lookup for a round's Bonsai address list.

use bonsai_vote::delegation::{AddressList, ListError, ListPath};
use thiserror::Error;

use super::{field::field_bytes, RoundAddressList};

/// One ballot of a Bonsai round, 0.01 ZEC: also the smallest balance that votes.
///
/// Not [`crate::governance::BALLOT_DIVISOR`], which the Ironwood delegation proof
/// needs and which would leave out balances under 0.125 ZEC.
pub const BONSAI_BALLOT_ZATOSHIS: u64 = 1_000_000;

/// Why a downloaded address list was refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AddressListError {
    /// The download is not a text file.
    #[error("address list is not UTF-8 text")]
    NotText,
    /// The line is not `commitment_hex ballots zatoshis`.
    #[error("address list line {line} is malformed")]
    MalformedLine {
        /// Line number, counted from 1.
        line: usize,
    },
    /// The list is not as long as the round says. Reading stops at the first
    /// line too many, so `actual` can be below the real length.
    #[error("address list has {actual} addresses but the round expects {expected}")]
    WrongSize {
        /// Number of addresses the round commits to.
        expected: u64,
        /// Number of addresses read.
        actual: u64,
    },
    /// Two lines hold the same address, which would let it vote twice.
    #[error("address list repeats an address")]
    RepeatedAddress,
    /// A listed address is too small to vote.
    #[error("address list has an address with less than one ballot")]
    ZeroBalance,
    /// A balance does not fit the range the delegation proof can check.
    #[error("address list has a balance above the supported maximum")]
    BalanceTooLarge,
    /// The list does not fit the tree the delegation proof can check.
    #[error("address list has more addresses than its tree can hold")]
    TooManyAddresses,
    /// The list is well formed but is not the one the round commits to.
    #[error("address list does not match the round's root")]
    WrongRoot,
}

impl From<ListError> for AddressListError {
    fn from(error: ListError) -> Self {
        match error {
            ListError::ZeroBalance => Self::ZeroBalance,
            ListError::BalanceTooLarge => Self::BalanceTooLarge,
            ListError::RepeatedCommitment => Self::RepeatedAddress,
            ListError::TooManyEntries => Self::TooManyAddresses,
        }
    }
}

/// One address on a verified list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EligibleAddress {
    /// The 32-byte commitment that the address encodes.
    pub commitment: [u8; 32],
    /// Balance at the snapshot, in whole ballots. At least one, and all of it votes.
    pub balance_ballots: u64,
    /// Zero-based place in the list, which the delegation proof keeps private.
    pub position: u32,
}

/// A complete address list whose root matches its round.
///
/// Any server may supply the bytes: a list that differs from the round's in any
/// address or ballot count cannot become a value of this type.
#[derive(Clone, Debug)]
pub struct VerifiedAddressList {
    list: AddressList,
    round_id: [u8; 32],
}

impl VerifiedAddressList {
    /// Checks a published list against the round that commits to it.
    ///
    /// Each line is `commitment_hex ballots zatoshis`. Blank lines and lines
    /// starting with `#` are ignored, and the order of lines does not matter.
    /// The root covers commitments and ballots. Zatoshis are for human readers:
    /// nothing proves them, so they are ignored.
    ///
    /// # Errors
    ///
    /// Returns the first problem found. Reading stops as soon as the list is
    /// longer than the round allows, before the costly root check.
    pub fn verify(
        published_list: &[u8],
        round_list: &RoundAddressList,
    ) -> Result<Self, AddressListError> {
        let text = std::str::from_utf8(published_list).map_err(|_| AddressListError::NotText)?;
        let mut entries = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            entries.push(parse_entry(index + 1, line)?);
            if entries.len() as u64 > round_list.size() {
                break;
            }
        }
        if entries.len() as u64 != round_list.size() {
            return Err(AddressListError::WrongSize {
                expected: round_list.size(),
                actual: entries.len() as u64,
            });
        }
        let list = AddressList::new(entries)?;
        if field_bytes(list.root()) != round_list.root() {
            return Err(AddressListError::WrongRoot);
        }
        Ok(Self {
            list,
            round_id: round_list.round_id(),
        })
    }

    /// Finds an address by its commitment, or `None` if it cannot vote in this
    /// round. The lookup is local, so no server learns which address was sought.
    pub fn find(&self, commitment: &[u8; 32]) -> Option<EligibleAddress> {
        let position = self.list.position(commitment)?;
        let (commitment, balance_ballots) = self.list.entries()[position as usize];
        Some(EligibleAddress {
            commitment,
            balance_ballots,
            position,
        })
    }

    /// The round whose ID commits to this list.
    pub(super) fn round_id(&self) -> [u8; 32] {
        self.round_id
    }

    pub(super) fn root(&self) -> [u8; 32] {
        field_bytes(self.list.root())
    }

    /// The tree path that proves `address` is on the list.
    pub(super) fn path(&self, address: &EligibleAddress) -> ListPath {
        self.list.path(address.position)
    }
}

fn parse_entry(line_number: usize, line: &str) -> Result<([u8; 32], u64), AddressListError> {
    let malformed = || AddressListError::MalformedLine { line: line_number };
    let mut columns = line.split_whitespace();
    let (Some(commitment), Some(ballots), Some(_zatoshis), None) = (
        columns.next(),
        columns.next(),
        columns.next(),
        columns.next(),
    ) else {
        return Err(malformed());
    };
    let commitment = hex::decode(commitment)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(malformed)?;
    let ballots: u64 = ballots.parse().map_err(|_| malformed())?;
    Ok((commitment, ballots))
}
