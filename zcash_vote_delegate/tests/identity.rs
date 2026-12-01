//! Canonical X handles (§2.5). The vectors pin each canonical check.

use zcash_vote_delegate::{is_canonical_handle, normalize_handle};

/// What a user types becomes canonical by trimming, lowercasing and dropping
/// one leading `@`, and nothing else.
#[test]
fn typed_handles_normalize_to_the_canonical_form() {
    assert_eq!(normalize_handle("  @Alice_01 \n"), "alice_01");
    assert_eq!(normalize_handle("Bob-Dev"), "bob-dev");
    assert_eq!(normalize_handle("@@alice"), "@alice");
    assert!(is_canonical_handle(&normalize_handle("@Alice_01")));
    assert!(!is_canonical_handle(&normalize_handle("@@alice")));
}
