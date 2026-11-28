//! ZIP-215 Ed25519 signature verification for wallet list signatures
//! (contract §0, §12.3).
//!
//! [`verify_zip215`] follows CometBFT's rule, so the config tooling and every
//! wallet accept the same signatures, and names the first failure in
//! CometBFT's order.

use std::fmt;

use curve25519_dalek::{edwards::CompressedEdwardsY, scalar::Scalar};

/// A signature failed ZIP-215 verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureError {
    /// The public key encodes no point on the curve.
    PublicKeyNotOnCurve,
    /// The signature's `s` half is not less than the group order `ℓ`.
    ScalarNotCanonical,
    /// The signature's `R` half encodes no point on the curve.
    CommitmentNotOnCurve,
    /// The cofactored equation `[8][s]B = [8]R + [8][k]A` does not hold.
    EquationMismatch,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PublicKeyNotOnCurve => "signature public key is not a curve point",
            Self::ScalarNotCanonical => "signature scalar is not canonical",
            Self::CommitmentNotOnCurve => "signature R is not a curve point",
            Self::EquationMismatch => "signature does not verify",
        })
    }
}

impl std::error::Error for SignatureError {}

/// Verifies an Ed25519 `signature` on `message` under `public_key` with the
/// ZIP-215 rules. Non-canonical `A` and `R` are accepted and hashed as given,
/// `s` must be canonical, and the equation is cofactored.
pub fn verify_zip215(
    public_key: &[u8; 32],
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), SignatureError> {
    let verification_key = ed25519_zebra::VerificationKey::try_from(*public_key)
        .map_err(|_| SignatureError::PublicKeyNotOnCurve)?;
    // ed25519-zebra has one error for every malformed signature, so these two
    // checks run first to name the failure.
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&signature[32..]);
    if Option::<Scalar>::from(Scalar::from_canonical_bytes(s_bytes)).is_none() {
        return Err(SignatureError::ScalarNotCanonical);
    }
    let mut r_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&signature[..32]);
    if CompressedEdwardsY(r_bytes).decompress().is_none() {
        return Err(SignatureError::CommitmentNotOnCurve);
    }
    verification_key
        .verify(&ed25519_zebra::Signature::from_bytes(signature), message)
        .map_err(|_| SignatureError::EquationMismatch)
}
