//! The registered chain errors a wallet acts on (contract §6). Clients key on
//! (codespace, code). The same code in another codespace is a different,
//! terminal rejection. vote-sdk's `x/vote/types/errors.go` owns the full
//! table.

/// The codespace of every error in [`ProxyChainError`].
pub const VOTE_CODESPACE: &str = "vote";

/// A registered `vote` error a wallet handles apart from other rejections.
/// The contract §6 table says how.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ProxyChainError {
    /// 2: a nullifier is already spent.
    DuplicateNullifier = 2,
    /// 51: coordinators have paused new DC batches.
    ProxyDelegationPaused = 51,
    /// 52: the batch reached its `expiry_height` without landing.
    ProxyBatchExpired = 52,
}

impl ProxyChainError {
    /// Every error, in code order.
    pub const ALL: [Self; 3] = [
        Self::DuplicateNullifier,
        Self::ProxyDelegationPaused,
        Self::ProxyBatchExpired,
    ];

    /// The registered ABCI code in [`VOTE_CODESPACE`].
    pub const fn code(self) -> u32 {
        self as u32
    }

    /// The Go identifier vote-sdk registers it under.
    pub const fn name(self) -> &'static str {
        match self {
            Self::DuplicateNullifier => "ErrDuplicateNullifier",
            Self::ProxyDelegationPaused => "ErrProxyDelegationPaused",
            Self::ProxyBatchExpired => "ErrProxyBatchExpired",
        }
    }

    /// The error a chain answer names, or `None` when the codespace is not
    /// `vote` or the code is not one of these.
    pub fn from_codespace_and_code(codespace: &str, code: u32) -> Option<Self> {
        if codespace != VOTE_CODESPACE {
            return None;
        }
        Self::ALL.into_iter().find(|error| error.code() == code)
    }
}
