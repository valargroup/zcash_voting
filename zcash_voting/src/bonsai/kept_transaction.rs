//! Durable custody of the exact transaction of a Bonsai delegation.
//!
//! The table is separate from the numbered schema migrations, so it cannot
//! collide with a later schema version. Deleting a round deletes its row.

use rusqlite::{named_params, Connection, OptionalExtension, TransactionBehavior};

use super::{BonsaiDelegationError, DelegationTransaction};
use crate::{
    storage::{queries, VotingDb},
    types::{Network, VotingError, VotingRoundParams},
};

const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS bonsai_delegations (
    round_id             TEXT NOT NULL,
    wallet_id            TEXT NOT NULL,
    delegation_tx        BLOB NOT NULL,
    PRIMARY KEY (round_id, wallet_id),
    FOREIGN KEY (round_id, wallet_id)
        REFERENCES rounds(round_id, wallet_id) ON DELETE CASCADE
)";

/// Loads the round's kept transaction.
pub(super) fn load_transaction(
    db: &VotingDb,
    round_id: &str,
) -> Result<Option<DelegationTransaction>, BonsaiDelegationError> {
    load(&db.conn(), round_id, &db.wallet_id())
}

/// Whether the wallet keeps a Bonsai delegation for the round.
pub(crate) fn has_delegation(db: &VotingDb, round_id: &str) -> Result<bool, VotingError> {
    let conn = db.conn();
    if !conn
        .table_exists(None, "bonsai_delegations")
        .map_err(storage_error)?
    {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM bonsai_delegations
         WHERE round_id = :round_id AND wallet_id = :wallet_id)",
        named_params! { ":round_id": round_id, ":wallet_id": db.wallet_id() },
        |row| row.get(0),
    )
    .map_err(storage_error)
}

/// Keeps `transaction` unless the round already has one, and returns the kept
/// one. Creates the round's row, with `session_json`, if needed.
pub(super) fn keep_transaction(
    db: &VotingDb,
    network: Network,
    round: &VotingRoundParams,
    transaction: &DelegationTransaction,
    session_json: Option<&str>,
) -> Result<DelegationTransaction, BonsaiDelegationError> {
    let wallet_id = db.wallet_id();
    let round_id = &round.vote_round_id;
    let mut conn = db.conn();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_error)?;
    if !queries::has_round(&tx, round_id, &wallet_id)? {
        queries::insert_round(&tx, &wallet_id, network, round, session_json)?;
    }
    tx.execute(CREATE_TABLE, []).map_err(storage_error)?;
    tx.execute(
        "INSERT INTO bonsai_delegations (round_id, wallet_id, delegation_tx)
         VALUES (:round_id, :wallet_id, :delegation_tx)
         ON CONFLICT DO NOTHING",
        named_params! {
            ":round_id": round_id,
            ":wallet_id": wallet_id,
            ":delegation_tx": transaction.to_bytes(),
        },
    )
    .map_err(storage_error)?;
    let kept = load(&tx, round_id, &wallet_id)?.ok_or_else(|| VotingError::Internal {
        message: "the kept Bonsai delegation is missing".to_string(),
    })?;
    tx.commit().map_err(storage_error)?;
    Ok(kept)
}

fn load(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
) -> Result<Option<DelegationTransaction>, BonsaiDelegationError> {
    if !conn
        .table_exists(None, "bonsai_delegations")
        .map_err(storage_error)?
    {
        return Ok(None);
    }
    let bytes: Option<Vec<u8>> = conn
        .query_row(
            "SELECT delegation_tx FROM bonsai_delegations
             WHERE round_id = :round_id AND wallet_id = :wallet_id",
            named_params! { ":round_id": round_id, ":wallet_id": wallet_id },
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_error)?;
    let transaction = bytes
        .map(|bytes| DelegationTransaction::from_bytes(&bytes))
        .transpose()?;
    Ok(transaction)
}

fn storage_error(error: rusqlite::Error) -> VotingError {
    VotingError::from_sqlite("Bonsai delegation storage failed", &error)
}
