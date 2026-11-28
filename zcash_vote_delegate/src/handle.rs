//! Canonical X handles and post ids (contracts-v1 §2.5). X is the only
//! provider.
//!
//! Lowercase is the only form on the wire and in state, so clients lowercase
//! what a user types ([`normalize_handle`]) before using it.

/// Whether `handle` is a canonical X handle: 1 to 15 bytes of `[a-z0-9_]`.
pub fn is_canonical_handle(handle: &str) -> bool {
    let bytes = handle.as_bytes();
    (1..=15).contains(&bytes.len())
        && bytes
            .iter()
            .all(|&byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Whether `proof_id` is a canonical X post id: 1 to 20 decimal digits not
/// starting with `0`.
pub fn is_canonical_proof_id(proof_id: &str) -> bool {
    let bytes = proof_id.as_bytes();
    (1..=20).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_digit) && bytes[0] != b'0'
}

/// `handle` trimmed, ASCII-lowercased and without one leading `@`. The result
/// is canonical only if [`is_canonical_handle`] says so.
pub fn normalize_handle(handle: &str) -> String {
    let lowercase = handle.trim().to_ascii_lowercase();
    match lowercase.strip_prefix('@') {
        Some(unprefixed) => unprefixed.to_owned(),
        None => lowercase,
    }
}
