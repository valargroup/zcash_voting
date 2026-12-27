//! Track changes on one SQLite connection. Cache only the most recent wallet
//! and round. Revisions roll back with writes, including failed share posts.
use super::snapshot::{ShareFacts, VoteSnapshot};
use crate::types::VotingError;
use rusqlite::{Connection, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(super) type Votes = BTreeMap<(u32, u32), VoteSnapshot>;
pub(super) type Shares = BTreeMap<(u32, u32, u32), ShareFacts>;

#[derive(Default)]
pub(crate) struct Cache {
    wallet: String,
    round: String,
    version: Option<(i64, i64, i64)>,
    revisions: BTreeMap<u32, (i64, i64)>,
    // Recovery payloads belong to the current snapshot only. Remember which
    // bundles need a fresh read even if no local write has touched them.
    incomplete: BTreeSet<u32>,
    votes: Arc<Votes>,
    shares: Arc<Shares>,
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
    // Leave no partial set of triggers behind if installation fails.
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(&sql)?;
    tx.commit()
}

impl Cache {
    pub(super) fn refresh(
        &mut self,
        tx: &Transaction<'_>,
        wallet: &str,
        round: &str,
        read_votes: impl Fn(Option<u32>) -> Result<Votes, VotingError>,
        read_shares: impl Fn(Option<u32>) -> Result<Shares, VotingError>,
    ) -> Result<(Arc<Votes>, Arc<Shares>), VotingError> {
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
                return Ok((Arc::new(read_votes(None)?), Arc::new(read_shares(None)?)));
            }
        }
        let version = (external, global.0, global.1);
        let reuse =
            self.version.take() == Some(version) && self.wallet == wallet && self.round == round;
        // An error during a partial refresh leaves version unset, forcing a
        // complete reload next time. No recovery payload survives a snapshot.
        // Snapshots may still be classified after the connection is released.
        // Each bundle occupies a contiguous range. Remove the old range
        // before reading its replacement, which may now be empty.
        let mut loaded = Votes::new();
        if reuse {
            let mut reload = std::mem::take(&mut self.incomplete);
            let mut changed_shares = BTreeSet::new();
            for (&bundle, &(v, s)) in &revisions {
                let old = self.revisions.get(&bundle).copied().unwrap_or_default();
                if old.0 != v {
                    let votes = Arc::make_mut(&mut self.votes);
                    votes
                        .extract_if((bundle, 0)..=(bundle, u32::MAX), |_, _| true)
                        .for_each(drop);
                    reload.insert(bundle);
                }
                if old.1 != s {
                    changed_shares.insert(bundle);
                }
            }
            // Each scoped read scans the whole round's vote rows. With no
            // confirmed bundle left to reuse, one ordered read costs less.
            if reload.len() > 1 && self.votes.is_empty() {
                loaded = read_votes(None)?;
            } else {
                for bundle in reload {
                    loaded.extend(read_votes(Some(bundle))?);
                }
            }
            // When every cached delivery changed, one ordered read avoids
            // removing and reinserting the whole map one bundle at a time.
            if changed_shares.len() > 1
                && self
                    .shares
                    .keys()
                    .all(|(bundle, _, _)| changed_shares.contains(bundle))
            {
                self.shares = Arc::new(read_shares(None)?);
            } else {
                for bundle in changed_shares {
                    let shares = Arc::make_mut(&mut self.shares);
                    shares
                        .extract_if((bundle, 0, 0)..=(bundle, u32::MAX, u32::MAX), |_, _| true)
                        .for_each(drop);
                    shares.extend(read_shares(Some(bundle))?);
                }
            }
        } else {
            self.votes = Arc::default();
            loaded = read_votes(None)?;
            self.shares = Arc::new(read_shares(None)?);
        }
        let votes = self.snapshot_votes(loaded);
        self.wallet = wallet.to_owned();
        self.round = round.to_owned();
        self.revisions = revisions;
        self.version = Some(version);
        Ok((votes, self.shares.clone()))
    }

    /// Reuse a bundle only when every member has checked confirmation facts.
    /// A mixed bundle must be read together again to validate batch membership.
    fn snapshot_votes(&mut self, mut loaded: Votes) -> Arc<Votes> {
        self.incomplete = loaded
            .iter()
            .filter(|(_, vote)| vote.confirmed.is_none() || vote.recovery.is_some())
            .map(|(&(bundle, _), _)| bundle)
            .collect();
        if self.incomplete.is_empty() {
            if !loaded.is_empty() {
                Arc::make_mut(&mut self.votes).extend(loaded);
            }
            return self.votes.clone();
        }

        // Keep active rows in the caller's snapshot. Copy only compact facts
        // into the cache, never the signed recovery material.
        let confirmed = loaded.extract_if(.., |&(bundle, _), _| !self.incomplete.contains(&bundle));
        Arc::make_mut(&mut self.votes).extend(confirmed);
        let mut snapshot = self.votes.as_ref().clone();
        snapshot.extend(loaded);
        Arc::new(snapshot)
    }
}
