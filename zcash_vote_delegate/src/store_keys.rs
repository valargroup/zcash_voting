//! The registry entry's key in the chain's `vote` store (contract §3.2), the
//! one key wallets prove. Integers are big-endian, as in vote-sdk's
//! `x/vote/types/keys.go`, which owns the other registry keys.

/// The proposal id pools are tallied under (contract §10). A DC share names
/// its delegate in `vote_decision`.
pub const POOL_PROPOSAL_ID: u32 = 0;

/// Key of entry `d`'s `ProxyDelegateEntry` record: `0x1A 0x01 u32be(d)`.
pub fn delegate_entry_store_key(delegate_index: u32) -> [u8; 6] {
    let mut key = [0u8; 6];
    key[..2].copy_from_slice(&[0x1A, 0x01]);
    key[2..].copy_from_slice(&delegate_index.to_be_bytes());
    key
}
