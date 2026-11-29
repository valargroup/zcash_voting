//! The wallet list client (contract §12.3). It verifies a fetched list
//! under the keys the build pins for the chain and keeps the newest version.
//! The host stores its bytes per `wallet_id` and chain. The list never
//! expires, because every safety fact comes from the chain.

use zcash_vote_delegate::{verify_wallet_list, PinnedListKey, VerifiedWalletList, WalletListError};

use super::RegistryError;
use crate::wire::{WalletListResolution, WalletListUpdate};

/// What a wallet build pins for its list on one chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletListPin {
    /// The wallet the list must name.
    pub wallet_id: String,
    /// The chain the list must name.
    pub chain_id: String,
    /// The only keys whose signatures count, compiled into the build.
    pub keys: Vec<PinnedListKey>,
}

impl WalletListPin {
    /// Verifies `document` as this wallet's list on this chain, failing with
    /// the [`WalletListError`] of the first problem.
    pub fn verify(&self, document: &[u8]) -> Result<VerifiedWalletList, WalletListError> {
        verify_wallet_list(document, &self.wallet_id, &self.chain_id, &self.keys)
    }
}

/// Verifies `document` under `pin` and keeps the newer of it and `stored`
/// (verified again under `pin`). Only a verified list of a higher version
/// replaces the stored one, and then the host stores `document`'s bytes.
/// Fails with [`RegistryError::InvalidInput`] when `stored` names another
/// wallet or chain than `pin`.
pub fn resolve_wallet_list(
    pin: &WalletListPin,
    document: &[u8],
    stored: Option<&VerifiedWalletList>,
) -> Result<WalletListResolution, RegistryError> {
    let stored_version = stored.map(|stored| stored.list().version);
    if let Some(stored) = stored {
        let list = stored.list();
        if list.wallet_id != pin.wallet_id || list.chain_id != pin.chain_id {
            return Err(RegistryError::InvalidInput {
                message: format!(
                    "the stored wallet list is {} on {}, not {} on {}",
                    list.wallet_id, list.chain_id, pin.wallet_id, pin.chain_id
                ),
            });
        }
    }
    let candidate = match pin.verify(document) {
        Ok(candidate) => candidate,
        Err(error) => {
            return Ok(WalletListResolution {
                update: WalletListUpdate::Rejected,
                document_version: None,
                rejection: Some(error.name().to_owned()),
                newest_version: stored_version,
            })
        }
    };
    let version = candidate.list().version;
    let update = match stored {
        Some(stored) if version < stored.list().version => WalletListUpdate::Older,
        Some(stored) if version == stored.list().version => {
            if candidate.payload() == stored.payload() {
                WalletListUpdate::Unchanged
            } else {
                WalletListUpdate::ConflictingPayload
            }
        }
        None | Some(_) => WalletListUpdate::Adopted,
    };
    Ok(WalletListResolution {
        update,
        document_version: Some(version),
        rejection: None,
        newest_version: match update {
            WalletListUpdate::Adopted => Some(version),
            _ => stored_version,
        },
    })
}
