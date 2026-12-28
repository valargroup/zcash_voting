//! In-memory custody of the Bonsai key material a delegation proof needs.

use std::fmt;

use bonsai_vote::{commitment, h, leaf0, root_from_leaf0, top_address, Kind, Node, N, TOP_HEIGHT};
use thiserror::Error;
use zeroize::Zeroizing;
pub use zpq_blake2_160::KeyMode as BonsaiKeyMode;
use zpq_blake2_160::SigningKey;

/// BLAKE2b-512 of the parameter block in the Bonsai specification. Every seed of
/// a key is derived with it.
const PARAMETER_HASH: [u8; 64] = [
    0xed, 0xf0, 0xbd, 0x5e, 0x5b, 0x93, 0xb2, 0x83, 0x9f, 0x6d, 0xa2, 0x09, 0x45, 0x99, 0x80, 0x0a,
    0xe7, 0xc9, 0x64, 0xa6, 0xc3, 0xe3, 0x66, 0xdc, 0x35, 0x7a, 0x8a, 0x1d, 0x2b, 0xce, 0x89, 0x07,
    0xb6, 0x4a, 0xfd, 0x35, 0x70, 0x38, 0xe3, 0xba, 0xad, 0x5d, 0xae, 0xba, 0x66, 0xcb, 0x9a, 0x45,
    0x73, 0x99, 0xce, 0x16, 0x6d, 0x23, 0xbc, 0xb9, 0xa2, 0x6c, 0x48, 0xf7, 0xdf, 0x1a, 0x3e, 0x8a,
];
/// The role bytes that separate a key's two secret seeds.
const SK_SEED_ROLE: u8 = 0;
const SK_PRF_ROLE: u8 = 1;
const PRUNED_NODE_PERSONALIZATION: &[u8; 16] = b"ZPQPRNv1\0\0\0\0\0\0\0\0";

/// The part of a Bonsai single-key address's private key that proves control.
///
/// Anyone holding `SK.seed` can spend from the address. This type never prints
/// it and wipes its own copy when dropped. The library does not persist it.
#[derive(Clone)]
pub struct BonsaiSpendingKey {
    sk_seed: Zeroizing<Node>,
    public_key: [u8; 2 * N],
    siblings: [Node; TOP_HEIGHT],
}

/// Why Bonsai key material was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BonsaiSpendingKeyError {
    /// The secret gives another public key in this mode.
    #[error("Bonsai secret does not belong to the public key")]
    WrongSecret,
}

impl BonsaiSpendingKey {
    /// Rebuilds an address's key from what the wallet derives from its seed.
    ///
    /// `secret` is the 40-byte secret that ZIP 333 derives for the address, and
    /// `public_key` is `PK.seed || PK.root`. A [`BonsaiKeyMode::Custody`] key
    /// takes 128 times the work of a regular one, so call this off the UI thread.
    ///
    /// # Errors
    ///
    /// Returns [`BonsaiSpendingKeyError::WrongSecret`] unless `secret` and `mode`
    /// reproduce `public_key`.
    pub fn new(
        mode: BonsaiKeyMode,
        mut secret: Zeroizing<[u8; 2 * N]>,
        public_key: [u8; 2 * N],
    ) -> Result<Self, BonsaiSpendingKeyError> {
        let public_seed = public_key[..N].try_into().expect("20 bytes");
        let sk_seed = derive_seed(&secret, mode, SK_SEED_ROLE);
        let sk_prf = derive_seed(&secret, mode, SK_PRF_ROLE);
        // Wipes `secret` in place.
        let signing_key = SigningKey::from_seed(mode, &mut secret, public_seed);
        let siblings = siblings_of_leaf0(&public_seed, &sk_prf, signing_key.top_leaves());
        let root = root_from_leaf0(public_seed, leaf0(*sk_seed, public_seed), siblings);
        if signing_key.public_key() != public_key || root != public_key[N..] {
            return Err(BonsaiSpendingKeyError::WrongSecret);
        }
        Ok(Self {
            sk_seed,
            public_key,
            siblings,
        })
    }

    /// The commitment that the address encodes and the address list stores.
    pub fn commitment(&self) -> [u8; 32] {
        commitment(self.public_key)
    }

    pub(super) fn sk_seed(&self) -> &Node {
        &self.sk_seed
    }

    pub(super) fn public_key(&self) -> [u8; 2 * N] {
        self.public_key
    }

    pub(super) fn public_seed(&self) -> Node {
        self.public_key[..N].try_into().expect("20 bytes")
    }

    pub(super) fn siblings(&self) -> [Node; TOP_HEIGHT] {
        self.siblings
    }
}

impl fmt::Debug for BonsaiSpendingKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BonsaiSpendingKey([hidden])")
    }
}

/// `SK.seed` or `SK.prf`, which [`SigningKey`] derives but does not expose.
fn derive_seed(secret: &[u8; 2 * N], mode: BonsaiKeyMode, role: u8) -> Zeroizing<Node> {
    let mut state = blake2b_simd::Params::new().key(secret).to_state();
    state.update(&[mode as u8, role]).update(&PARAMETER_HASH);
    Zeroizing::new(first_node(&state.finalize()))
}

/// The path from the top tree's first leaf to its root, lowest sibling first.
///
/// `leaves` are the ones the key built: all 65,536 in custody mode, or the first
/// 512 in regular mode, which derives the siblings above them from `SK.prf`.
fn siblings_of_leaf0(public_seed: &Node, sk_prf: &Node, leaves: &[Node]) -> [Node; TOP_HEIGHT] {
    let mut level = leaves.to_vec();
    core::array::from_fn(|height| {
        if level.len() == 1 {
            let address = top_address(Kind::Tree, [0, height as u32, 1]);
            let mut state = blake2b_simd::Params::new()
                .key(sk_prf)
                .personal(PRUNED_NODE_PERSONALIZATION)
                .to_state();
            state.update(public_seed).update(&address);
            return first_node(&state.finalize());
        }
        let sibling = level[1];
        level = (0u32..)
            .zip(level.as_chunks::<2>().0)
            .map(|(index, [left, right])| {
                let address = top_address(Kind::Tree, [0, height as u32 + 1, index]);
                h(public_seed, address, left, right)
            })
            .collect();
        sibling
    })
}

fn first_node(hash: &blake2b_simd::Hash) -> Node {
    hash.as_bytes()[..N].try_into().expect("20 bytes")
}
