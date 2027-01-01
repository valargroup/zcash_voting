//! On-demand wallet database access for pipeline stages.

use std::borrow::Borrow;

use zcash_protocol::consensus::Parameters;

use crate::backend::zcash_client_sqlite;
use zcash_client_sqlite::WalletDb;

use crate::types::{Network, VotingError};

/// Opens the wallet database for reads on demand.
///
/// Wallet database handles are not `Send`, so the pipeline opens one per
/// stage on the thread that needs it instead of holding one across stages.
pub trait WalletDbOpener: Send + Sync {
    type Conn: Borrow<rusqlite::Connection>;
    type Params: Parameters;
    type Clock;
    type Rng;

    /// Opens a read-capable wallet database handle.
    fn open_for_read(
        &self,
    ) -> Result<WalletDb<Self::Conn, Self::Params, Self::Clock, Self::Rng>, VotingError>;
}

/// Opens a SQLite wallet database by path with the SDK's default settings.
#[derive(Clone, Debug)]
pub struct SqliteWalletDbOpener<P = Network> {
    path: String,
    network: P,
}

impl<P: Parameters> SqliteWalletDbOpener<P> {
    /// Pass the same consensus parameters used by the wallet scanner, including
    /// the NU9 activation height on private forks.
    pub fn new(path: impl Into<String>, network: P) -> Self {
        Self {
            path: path.into(),
            network,
        }
    }
}

impl<P: Parameters + Send + Sync> WalletDbOpener for SqliteWalletDbOpener<P> {
    type Conn = rusqlite::Connection;
    type Params = P;
    type Clock = zcash_client_sqlite::util::SystemClock;
    type Rng = voting_crypto_deps::rand::rngs::OsRng;

    fn open_for_read(
        &self,
    ) -> Result<WalletDb<Self::Conn, Self::Params, Self::Clock, Self::Rng>, VotingError> {
        let conn = rusqlite::Connection::open(&self.path)
            .map_err(|e| VotingError::from_sqlite("failed to open wallet database", &e))?;
        Ok(WalletDb::from_connection(
            conn,
            self.network.clone(),
            zcash_client_sqlite::util::SystemClock,
            voting_crypto_deps::rand::rngs::OsRng,
        ))
    }
}
