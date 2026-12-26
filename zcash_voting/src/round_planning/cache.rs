//! Track changes on one SQLite connection. Cache only the most recent wallet
//! and round. Revisions roll back with writes, including failed share posts.
use super::snapshot::{ShareFacts, VoteSnapshot};
use crate::types::VotingError;
use rusqlite::{Connection, Transaction};
use std::collections::BTreeMap;

pub(super) type Votes = BTreeMap<(u32, u32), VoteSnapshot>;
pub(super) type Shares = BTreeMap<(u32, u32, u32), ShareFacts>;

#[derive(Default)]
pub(crate) struct Cache {
    wallet: String,
    round: String,
    version: Option<(i64, i64, i64)>,
    revisions: BTreeMap<u32, (i64, i64)>,
    votes: Votes,
    shares: Shares,
}

// SQLite's data_version detects commits from other connections only. TEMP
// triggers cover local writes, including direct SQL, without a file migration.
// Key moves and round changes invalidate the whole cache. A write to another
// wallet with the same bundle index only causes a conservative extra reload.
pub(crate) fn install(conn: &Connection) -> rusqlite::Result<()> {
    let mut sql = String::from(
        "CREATE TEMP TABLE plan_revision (
            bundle INTEGER PRIMARY KEY, votes INTEGER DEFAULT 0, shares INTEGER DEFAULT 0
         );
         INSERT INTO plan_revision(bundle) VALUES(-1);",
    );
    for table in [
        "rounds",
        "votes",
        "bundles",
        "proofs",
        "chain_submissions",
        "share_delegations",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            let column = if table == "share_delegations" {
                "shares"
            } else {
                "votes"
            };
            let key = match (table, event) {
                ("rounds", _) => "-1",
                (_, "DELETE") => "OLD.bundle_index",
                (_, "UPDATE") => "CASE WHEN OLD.bundle_index IS NEW.bundle_index THEN NEW.bundle_index ELSE -1 END",
                _ => "NEW.bundle_index",
            };
            sql.push_str(&format!(
                "CREATE TEMP TRIGGER plan_{table}_{event} AFTER {event} ON main.{table}
                 BEGIN
                    INSERT INTO plan_revision(bundle,{column}) VALUES({key},1)
                    ON CONFLICT(bundle) DO UPDATE SET {column}={column}+1;
                 END;"
            ));
        }
    }
    conn.execute_batch(&sql)
}

impl Cache {
    pub(super) fn refresh(
        &mut self,
        tx: &Transaction<'_>,
        wallet: &str,
        round: &str,
        read_votes: impl Fn(Option<u32>) -> Result<Votes, VotingError>,
        read_shares: impl Fn(Option<u32>) -> Result<Shares, VotingError>,
    ) -> Result<(Votes, Shares), VotingError> {
        // The caller has already pinned the main database read snapshot.
        let sqlite = |e| VotingError::from_sqlite("read planning revisions", &e);
        let external: i64 = tx
            .query_row("PRAGMA main.data_version", [], |row| row.get(0))
            .map_err(sqlite)?;
        let mut stmt = tx
            .prepare("SELECT bundle,votes,shares FROM temp.plan_revision")
            .map_err(sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, (row.get(1)?, row.get(2)?)))
            })
            .map_err(sqlite)?;
        let mut revisions = BTreeMap::new();
        let mut global = (0, 0);
        for row in rows {
            let (key, value) = row.map_err(sqlite)?;
            if key == -1 {
                global = value;
            } else if let Ok(bundle) = u32::try_from(key) {
                revisions.insert(bundle, value);
            } else {
                self.version = None;
                return Ok((read_votes(None)?, read_shares(None)?));
            }
        }
        let version = (external, global.0, global.1);
        let reuse =
            self.version.take() == Some(version) && self.wallet == wallet && self.round == round;
        // An error during a partial refresh leaves version unset, forcing a
        // complete reload next time. No recovery payload survives a snapshot.
        if reuse {
            for (&bundle, &(v, s)) in &revisions {
                let old = self.revisions.get(&bundle).copied().unwrap_or_default();
                if old.0 != v {
                    self.votes.retain(|&(b, _), _| b != bundle);
                    self.votes.extend(read_votes(Some(bundle))?);
                }
                if old.1 != s {
                    self.shares.retain(|&(b, _, _), _| b != bundle);
                    self.shares.extend(read_shares(Some(bundle))?);
                }
            }
        } else {
            self.votes = read_votes(None)?;
            self.shares = read_shares(None)?;
        }
        if self
            .votes
            .values()
            .any(|vote| vote.confirmed.is_none() || vote.recovery.is_some())
        {
            return Ok((
                std::mem::take(&mut self.votes),
                std::mem::take(&mut self.shares),
            ));
        }
        self.wallet = wallet.to_owned();
        self.round = round.to_owned();
        self.revisions = revisions;
        self.version = Some(version);
        Ok((self.votes.clone(), self.shares.clone()))
    }
}
