//! The wallet list a wallet fetches, under its pinned keys and the
//! newest-version rule.

use ed25519_dalek::SigningKey;

use super::fixtures::{
    entry, list_document, list_signer, pin, row, verified, wallet_list, PINNED_KEY_ID,
};
use crate::{
    proxy::registry::resolve_wallet_list,
    wire::{WalletListResolution, WalletListUpdate},
};

/// What `update` reports for a verified document.
fn resolution(update: WalletListUpdate) -> WalletListResolution {
    WalletListResolution {
        update,
        rejection: None,
    }
}

/// A list adopts only a verified document of a higher version; the same
/// version repeats or conflicts, and a lower one is older.
#[test]
fn the_newest_verified_wallet_list_is_kept() {
    let pin = pin();
    let first = wallet_list(1, vec![row(&entry(17, "alice"))]);
    let second = wallet_list(2, vec![row(&entry(17, "alice")), row(&entry(19, "bob"))]);
    let document = |list| list_document(list, &list_signer(), PINNED_KEY_ID);
    let resolve = |list, stored: Option<&_>| resolve_wallet_list(&pin, &document(list), stored);

    assert_eq!(
        resolve(&first, None).unwrap(),
        resolution(WalletListUpdate::Adopted)
    );
    let stored = verified(&first);
    assert_eq!(
        resolve(&first, Some(&stored)).unwrap(),
        resolution(WalletListUpdate::Unchanged)
    );
    assert_eq!(
        resolve(&second, Some(&stored)).unwrap(),
        resolution(WalletListUpdate::Adopted)
    );

    let stored = verified(&second);
    assert_eq!(
        resolve(&first, Some(&stored)).unwrap(),
        resolution(WalletListUpdate::Older)
    );
    let swapped = wallet_list(2, vec![row(&entry(17, "mallory"))]);
    assert_eq!(
        resolve(&swapped, Some(&stored)).unwrap(),
        resolution(WalletListUpdate::ConflictingPayload)
    );
}

/// Only a key the build pins counts, and a rejected document keeps the
/// stored list. The vectors pin every other verification failure.
#[test]
fn a_wallet_list_verifies_only_under_the_pinned_key() {
    let list = wallet_list(3, vec![row(&entry(17, "alice"))]);
    let stored = verified(&wallet_list(1, Vec::new()));
    let other_key = SigningKey::from_bytes(&[10; 32]);
    let resolution = resolve_wallet_list(
        &pin(),
        &list_document(&list, &other_key, PINNED_KEY_ID),
        Some(&stored),
    )
    .unwrap();
    assert_eq!(
        resolution,
        WalletListResolution {
            update: WalletListUpdate::Rejected,
            rejection: Some("NoPinnedSignature".to_owned()),
        }
    );
}
