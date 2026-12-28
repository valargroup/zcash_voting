//! Canonical bytes of the proof library's Pallas base field, a different crate
//! release from [`crate::backend::pasta_curves`].

use crate::backend::pasta_curves::group::ff::PrimeField;
use bonsai_vote::delegation::Fp;

/// Reads 32 little-endian bytes, or `None` if they are not the canonical form.
pub(super) fn field(bytes: [u8; 32]) -> Option<Fp> {
    Option::from(Fp::from_repr(bytes))
}

pub(super) fn field_bytes(value: Fp) -> [u8; 32] {
    value.to_repr()
}
