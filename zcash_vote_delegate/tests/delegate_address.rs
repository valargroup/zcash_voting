//! The delegate address fingerprint (§11.2). The vectors pin the `sv1`
//! encoding, the fingerprint and every decode failure.

use zcash_vote_delegate::{DelegateFingerprint, FingerprintParseError};

/// Fingerprints must be four lower-case groups of four bech32 characters.
#[test]
fn fingerprint_parsing_reports_each_failure() {
    assert_eq!(
        DelegateFingerprint::parse("qqqsyqcyq5rqwzqf"),
        Err(FingerprintParseError::WrongFormat)
    );
    assert_eq!(
        DelegateFingerprint::parse("QQQS-YQCY-Q5RQ-WZQF"),
        Err(FingerprintParseError::InvalidCharacter)
    );
}
