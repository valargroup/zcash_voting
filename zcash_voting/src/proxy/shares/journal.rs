//! A landed DC's durable shares and delivery state, `proxy_dc_shares`
//! (schema version 26).
//!
//! A DC's share rows, each with its planned helpers, are written once,
//! together. After that only a share's helper lists (under
//! `share::ShareDeliveryState`'s precedence), confirmation and hand-off
//! change, and every write requires the nullifier the caller loaded, so it
//! never lands on another share.

use std::collections::BTreeMap;

use rusqlite::{named_params, Connection, OptionalExtension};

use super::{DcShareRecord, LandedDcShares};
use crate::{
    helper::url::canonicalize_helper_base_url,
    share::{
        ShareAttemptCapacityPolicy, ShareDeliveryAttemptOutcome, ShareDeliveryState,
        ShareOperationScope,
    },
    share_policy::{effective_share_submission_target_count, ShareSubmissionPlan},
    share_tracking::{ConfiguredHelperFleet, ShareAttemptJournal, ShareKey},
    storage::{
        queries::{ShareAttemptReservation, PROXY_BATCH_SUBMISSION_KIND},
        VotingDb,
    },
    types::VotingError,
};

/// The `FROM` clause of a round's landed DCs: each proved DC `dc` whose
/// batch has a confirmed lifecycle row `cs`, with its slot `slot`. A landed
/// DC's leaf is `cs.final_van_position + 1 + dc.dc_slot`, since a batch's
/// DCs follow its final VAN in slot order and its slots are `0..k`.
pub(super) fn landed_dcs_from() -> String {
    format!(
        "proxy_batch_dcs dc
         JOIN chain_submissions cs
           ON cs.round_id = dc.round_id AND cs.wallet_id = dc.wallet_id
          AND cs.bundle_index = dc.bundle_index
          AND cs.kind = '{PROXY_BATCH_SUBMISSION_KIND}' AND cs.state = 'confirmed'
         JOIN proxy_slots slot
           ON slot.round_id = dc.round_id AND slot.wallet_id = dc.wallet_id
          AND slot.bundle_index = dc.bundle_index AND slot.dc_slot = dc.dc_slot"
    )
}

/// Every landed DC of `round_id`, with its planned shares, by
/// `(bundle_index, dc_slot)`. Reads only on `conn`, so round planning can
/// call it inside its snapshot transaction.
pub(crate) fn landed_dc_shares_on(
    conn: &Connection,
    wallet_id: &str,
    round_id: &str,
) -> Result<BTreeMap<(u32, u8), LandedDcShares>, VotingError> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT dc.bundle_index, dc.dc_slot, slot.layout,
                    cs.final_van_position + 1 + dc.dc_slot
               FROM {}
              WHERE dc.round_id = :round_id AND dc.wallet_id = :wallet_id
              ORDER BY dc.bundle_index, dc.dc_slot",
            landed_dcs_from()
        ))
        .map_err(|error| VotingError::from_sqlite("prepare landed proxy DC query", &error))?;
    let landed: Vec<LandedDcShares> = statement
        .query_map(
            named_params! { ":round_id": round_id, ":wallet_id": wallet_id },
            |row| {
                Ok(LandedDcShares {
                    bundle_index: row.get(0)?,
                    dc_slot: row.get(1)?,
                    layout: crate::proxy::layout_column(row, 2)?,
                    tree_position: row.get(3)?,
                    shares: None,
                })
            },
        )
        .and_then(|rows| rows.collect())
        .map_err(|error| VotingError::from_sqlite_read("load landed proxy DCs", &error))?;
    landed
        .into_iter()
        .map(|dc| {
            let shares = load_dc_shares(conn, round_id, wallet_id, dc.bundle_index, dc.dc_slot)?;
            Ok((
                (dc.bundle_index, dc.dc_slot),
                LandedDcShares { shares, ..dc },
            ))
        })
        .collect()
}

/// The DC's planned shares in share order, or `None` before it is planned.
pub(super) fn load_dc_shares(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
    bundle_index: u32,
    dc_slot: u8,
) -> Result<Option<Vec<DcShareRecord>>, VotingError> {
    // A DC's share rows are written together and leave together, so it has
    // share rows exactly when it is planned.
    let mut statement = conn
        .prepare(&format!(
            "SELECT {SHARE_COLUMNS}
               FROM proxy_dc_shares
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index AND dc_slot = :dc_slot
              ORDER BY share_index"
        ))
        .map_err(|error| VotingError::from_sqlite("prepare DC share query", &error))?;
    let records = statement
        .query_map(
            named_params! {
                ":round_id": round_id,
                ":wallet_id": wallet_id,
                ":bundle_index": i64::from(bundle_index),
                ":dc_slot": i64::from(dc_slot),
            },
            share_record,
        )
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        .map_err(|error| VotingError::from_sqlite_read("load DC shares", &error))?;
    Ok((!records.is_empty()).then_some(records))
}

/// One stored share of the DC in `bundle_index`'s slot `dc_slot`.
pub(super) fn load_dc_share(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
    bundle_index: u32,
    dc_slot: u8,
    share_index: u32,
) -> Result<Option<DcShareRecord>, VotingError> {
    conn.query_row(
        &format!(
            "SELECT {SHARE_COLUMNS}
               FROM proxy_dc_shares
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index AND dc_slot = :dc_slot
                AND share_index = :share_index"
        ),
        named_params! {
            ":round_id": round_id,
            ":wallet_id": wallet_id,
            ":bundle_index": i64::from(bundle_index),
            ":dc_slot": i64::from(dc_slot),
            ":share_index": i64::from(share_index),
        },
        share_record,
    )
    .optional()
    .map_err(|error| VotingError::from_sqlite_read("load DC share", &error))
}

/// Writes a DC's share rows as first planned, one per `plans` entry with
/// its share's index and reveal nullifier from `shares`, in that order,
/// inside the caller's write transaction.
#[allow(clippy::too_many_arguments)]
pub(super) fn insert_dc_shares(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
    bundle_index: u32,
    dc_slot: u8,
    plans: &[ShareSubmissionPlan],
    shares: &[(u32, [u8; 32])],
    now: u64,
) -> Result<(), VotingError> {
    if plans.len() != shares.len() {
        return Err(VotingError::Internal {
            message: format!(
                "{} share plans for {} shares of the DC in slot {dc_slot}",
                plans.len(),
                shares.len()
            ),
        });
    }
    let now = i64::try_from(now).unwrap_or(i64::MAX);
    for (share_plan, (share_index, nullifier)) in plans.iter().zip(shares) {
        let target_servers =
            serde_json::to_string(&share_plan.target_servers).map_err(|error| {
                VotingError::Internal {
                    message: format!("failed to encode a DC share's helpers: {error}"),
                }
            })?;
        conn.execute(
            "INSERT INTO proxy_dc_shares
                 (round_id, wallet_id, bundle_index, dc_slot, share_index, nullifier,
                  target_count, submit_at, target_servers, created_at)
             VALUES (:round_id, :wallet_id, :bundle_index, :dc_slot, :share_index, :nullifier,
                     :target_count, :submit_at, :target_servers, :now)",
            named_params! {
                ":round_id": round_id,
                ":wallet_id": wallet_id,
                ":bundle_index": i64::from(bundle_index),
                ":dc_slot": i64::from(dc_slot),
                ":share_index": i64::from(*share_index),
                ":nullifier": nullifier.as_slice(),
                ":target_count": i64::from(share_plan.target_count),
                ":submit_at": i64::try_from(share_plan.submit_at).unwrap_or(i64::MAX),
                ":target_servers": target_servers,
                ":now": now,
            },
        )
        .map_err(|error| VotingError::from_sqlite("insert DC share", &error))?;
    }
    Ok(())
}

/// Marks the share confirmed when it still has `nullifier`. Returns `false`
/// when it was replaced or deleted.
pub(super) fn mark_dc_share_confirmed(
    db: &VotingDb,
    scope: &ShareOperationScope,
    round_id: &str,
    share: ShareKey,
    dc_slot: u8,
    nullifier: &[u8; 32],
) -> Result<bool, VotingError> {
    let updated = db
        .conn()
        .execute(
            "UPDATE proxy_dc_shares SET confirmed = 1
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index AND dc_slot = :dc_slot
                AND share_index = :share_index AND nullifier = :nullifier",
            named_params! {
                ":round_id": round_id,
                ":wallet_id": scope.wallet_id(),
                ":bundle_index": i64::from(share.bundle_index),
                ":dc_slot": i64::from(dc_slot),
                ":share_index": i64::from(share.share_index),
                ":nullifier": nullifier.as_slice(),
            },
        )
        .map_err(|error| VotingError::from_sqlite("confirm DC share", &error))?;
    Ok(updated == 1)
}

/// One DC share's helper attempts in `proxy_dc_shares`, bound to the
/// nullifier its caller loaded.
pub(crate) struct DcShareJournal<'a> {
    pub(crate) db: &'a VotingDb,
    /// The wallet the delivery runs for, captured before any await.
    pub(crate) scope: &'a ShareOperationScope,
    pub(crate) round_id: &'a str,
    pub(crate) bundle_index: u32,
    pub(crate) dc_slot: u8,
    pub(crate) share_index: u32,
    /// The share's reveal nullifier, as loaded.
    pub(crate) nullifier: [u8; 32],
    /// The configured fleet an acceptance judges the share's hand-off by
    /// ([`placed_at_reachable_target`]), or `None` for a journal that
    /// records no POST.
    pub(crate) configured: Option<&'a ConfiguredHelperFleet>,
    /// The pass's clock, which a hand-off is recorded at.
    pub(crate) now_seconds: u64,
}

/// Whether `accepted` holds a share planned for `target_count` helpers at
/// its reachable target: `effective_share_submission_target_count` of that
/// target and the `configured` fleet's size, counting only configured
/// helpers, as a vote share's placement is judged. Short of a confirmed
/// reveal this is a DC share's only hand-off, so a share on its full target
/// is handed off too, since round planning holds no fleet to judge it by.
pub(super) fn placed_at_reachable_target(
    accepted: &[String],
    target_count: u32,
    configured: &ConfiguredHelperFleet,
) -> bool {
    accepted
        .iter()
        .filter(|url| configured.contains(url))
        .count()
        >= effective_share_submission_target_count(target_count, configured.len())
}

impl DcShareJournal<'_> {
    /// The share as stored now, or `None` once it was replaced or deleted.
    pub(super) fn record(&self) -> Result<Option<DcShareRecord>, VotingError> {
        self.db
            .read_transaction("load DC share", |tx| self.current(tx))
    }

    /// The share's row, or `None` when it no longer has this nullifier.
    fn current(&self, conn: &Connection) -> Result<Option<DcShareRecord>, VotingError> {
        Ok(load_dc_share(
            conn,
            self.round_id,
            self.scope.wallet_id(),
            self.bundle_index,
            self.dc_slot,
            self.share_index,
        )?
        .filter(|record| record.nullifier == self.nullifier))
    }

    /// Records the share as handed off at the pass's clock on `conn`. A
    /// share keeps its first hand-off.
    fn stamp_hand_off(&self, conn: &Connection) -> Result<(), VotingError> {
        conn.execute(
            "UPDATE proxy_dc_shares SET handed_off_at = :now
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index AND dc_slot = :dc_slot
                AND share_index = :share_index AND nullifier = :nullifier
                AND handed_off_at IS NULL",
            named_params! {
                ":now": i64::try_from(self.now_seconds).unwrap_or(i64::MAX),
                ":round_id": self.round_id,
                ":wallet_id": self.scope.wallet_id(),
                ":bundle_index": i64::from(self.bundle_index),
                ":dc_slot": i64::from(self.dc_slot),
                ":share_index": i64::from(self.share_index),
                ":nullifier": self.nullifier.as_slice(),
            },
        )
        .map(|_| ())
        .map_err(|error| VotingError::from_sqlite("record DC share hand-off", &error))
    }

    /// [`Self::stamp_hand_off`] in its own transaction.
    pub(super) fn record_hand_off(&self) -> Result<(), VotingError> {
        self.db
            .write_transaction("record DC share hand-off", |tx| self.stamp_hand_off(tx))
    }

    /// Stores `state` as the share's helper lists.
    fn write_state(
        &self,
        conn: &Connection,
        state: &ShareDeliveryState,
    ) -> Result<(), VotingError> {
        let encode = |urls: &[String]| {
            serde_json::to_string(urls).map_err(|error| VotingError::Internal {
                message: format!("failed to encode DC share helpers: {error}"),
            })
        };
        conn.execute(
            "UPDATE proxy_dc_shares
                SET sent_to_urls = :sent, ambiguous_urls = :ambiguous, attempting_urls = :attempting
              WHERE round_id = :round_id AND wallet_id = :wallet_id
                AND bundle_index = :bundle_index AND dc_slot = :dc_slot
                AND share_index = :share_index AND nullifier = :nullifier",
            named_params! {
                ":sent": encode(state.accepted_urls())?,
                ":ambiguous": encode(state.outcome_unknown_urls())?,
                ":attempting": encode(state.in_flight_urls())?,
                ":round_id": self.round_id,
                ":wallet_id": self.scope.wallet_id(),
                ":bundle_index": i64::from(self.bundle_index),
                ":dc_slot": i64::from(self.dc_slot),
                ":share_index": i64::from(self.share_index),
                ":nullifier": self.nullifier.as_slice(),
            },
        )
        .map(|_| ())
        .map_err(|error| VotingError::from_sqlite("record DC share helpers", &error))
    }
}

impl ShareAttemptJournal for DcShareJournal<'_> {
    fn share(&self) -> ShareKey {
        ShareKey::proxy(self.bundle_index, self.dc_slot, self.share_index)
    }

    fn begin_attempt(
        &self,
        server_url: &str,
        target_count: usize,
        candidates: &[String],
        capacity: ShareAttemptCapacityPolicy,
    ) -> Result<ShareAttemptReservation, VotingError> {
        let server_url = canonicalize_helper_base_url(server_url)?;
        if !candidates.contains(&server_url) {
            return Err(VotingError::InvalidInput {
                message: "attempted helper must belong to the placement fleet".to_string(),
            });
        }
        self.db.write_transaction("reserve DC share helper", |tx| {
            let Some(record) = self.current(tx)? else {
                return Ok(ShareAttemptReservation::StaleGeneration);
            };
            let mut state = ShareDeliveryState::from_url_lists(
                &record.sent_to_urls,
                &record.ambiguous_urls,
                &record.attempting_urls,
            )?;
            let reservation = state.reserve(
                &server_url,
                record.confirmed,
                candidates,
                target_count,
                capacity,
            )?;
            if reservation == ShareAttemptReservation::Started {
                self.write_state(tx, &state)?;
            }
            Ok(reservation)
        })
    }

    /// Ignores `reset_submit_at`: a DC share keeps its planned `submit_at`
    /// (`proxy_dc_shares_plan_immutable`). That changes no timing, since an
    /// overdue share stays overdue whichever base time it is judged by. An
    /// acceptance that places the share at its reachable target records its
    /// hand-off in the same transaction.
    fn resolve_attempt(
        &self,
        server_url: &str,
        outcome: ShareDeliveryAttemptOutcome,
        _reset_submit_at: bool,
    ) -> Result<bool, VotingError> {
        self.db
            .write_transaction("record DC share helper outcome", |tx| {
                let Some(record) = self.current(tx)? else {
                    return Ok(false);
                };
                let mut state = ShareDeliveryState::from_url_lists(
                    &record.sent_to_urls,
                    &record.ambiguous_urls,
                    &record.attempting_urls,
                )?;
                match outcome {
                    ShareDeliveryAttemptOutcome::Accepted => state.mark_accepted(server_url)?,
                    ShareDeliveryAttemptOutcome::Ambiguous => {
                        state.mark_outcome_unknown(server_url)?
                    }
                    ShareDeliveryAttemptOutcome::DefiniteFailure => {
                        state.mark_definite_failure(server_url)?
                    }
                }
                self.write_state(tx, &state)?;
                if !record.handed_off()
                    && self.configured.is_some_and(|configured| {
                        placed_at_reachable_target(
                            state.accepted_urls(),
                            record.target_count,
                            configured,
                        )
                    })
                {
                    self.stamp_hand_off(tx)?;
                }
                Ok(true)
            })
    }
}

/// The `proxy_dc_shares` columns [`share_record`] reads, in its order.
const SHARE_COLUMNS: &str = "share_index, nullifier, target_count, submit_at, target_servers, \
                             sent_to_urls, ambiguous_urls, attempting_urls, confirmed, \
                             handed_off_at IS NOT NULL, created_at";

/// One row selected as [`SHARE_COLUMNS`] as a record. A stored value the
/// record cannot hold fails as corrupt.
fn share_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<DcShareRecord> {
    let urls = |column: usize| {
        let text: String = row.get(column)?;
        serde_json::from_str::<Vec<String>>(&text).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                column,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    };
    Ok(DcShareRecord {
        share_index: row.get(0)?,
        nullifier: row.get(1)?,
        target_count: row.get(2)?,
        submit_at: row.get(3)?,
        target_servers: urls(4)?,
        sent_to_urls: urls(5)?,
        ambiguous_urls: urls(6)?,
        attempting_urls: urls(7)?,
        confirmed: row.get(8)?,
        handed_off_to_reachable_target: row.get(9)?,
        created_at: row.get(10)?,
    })
}
