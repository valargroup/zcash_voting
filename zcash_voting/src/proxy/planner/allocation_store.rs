//! The `proxy_allocations` and `proxy_slots` rows (schema version 26).
//! Triggers lock both once written, and rows leave only with their round.

use rusqlite::{named_params, Connection, OptionalExtension};

use super::{CommittedAllocation, ProxySlot};
use crate::{
    types::VotingError,
    wire::{ProxyDelegateChoice, ProxyDelegationError},
};

/// Whether the round has a committed allocation.
pub(super) fn is_committed(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
) -> Result<bool, ProxyDelegationError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM proxy_allocations
                         WHERE round_id = :round_id AND wallet_id = :wallet_id)",
        named_params! { ":round_id": round_id, ":wallet_id": wallet_id },
        |row| row.get(0),
    )
    .map_err(storage_error("load proxy allocation"))
}

/// Writes the allocation row, committed now, and every slot with its
/// spend-auth randomizer. The caller holds the write transaction, so both
/// land together or not at all.
pub(super) fn insert_allocation(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
    choices: &[ProxyDelegateChoice],
    slots: &[(ProxySlot, [u8; 32])],
) -> Result<(), ProxyDelegationError> {
    let choices_json = serde_json::to_string(choices).map_err(|error| VotingError::Internal {
        message: format!("failed to encode proxy allocation choices: {error}"),
    })?;
    conn.execute(
        "INSERT INTO proxy_allocations
             (round_id, wallet_id, choices_json, committed_at)
         VALUES (:round_id, :wallet_id, :choices_json, :committed_at)",
        named_params! {
            ":round_id": round_id,
            ":wallet_id": wallet_id,
            ":choices_json": choices_json,
            ":committed_at": crate::proxy::unix_now() as i64,
        },
    )
    .map_err(storage_error("insert proxy allocation"))?;

    for (slot, alpha_v) in slots {
        conn.execute(
            "INSERT INTO proxy_slots
                 (round_id, wallet_id, bundle_index, dc_slot, delegate_index,
                  weight_ballots, layout, dc_slot_nf, alpha_v)
             VALUES (:round_id, :wallet_id, :bundle_index, :dc_slot, :delegate_index,
                     :weight_ballots, :layout, :dc_slot_nf, :alpha_v)",
            named_params! {
                ":round_id": round_id,
                ":wallet_id": wallet_id,
                ":bundle_index": i64::from(slot.bundle_index),
                ":dc_slot": i64::from(slot.dc_slot),
                ":delegate_index": i64::from(slot.delegate_index),
                ":weight_ballots": slot.weight_ballots as i64,
                ":layout": slot.layout.layout_u8(),
                ":dc_slot_nf": slot.dc_slot_nullifier.as_slice(),
                ":alpha_v": alpha_v.as_slice(),
            },
        )
        .map_err(storage_error("insert proxy slot"))?;
    }
    Ok(())
}

/// Reads the round's committed allocation and slots, checking they are
/// consistent.
pub(crate) fn load_allocation(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
) -> Result<Option<CommittedAllocation>, ProxyDelegationError> {
    let row = conn
        .query_row(
            "SELECT choices_json FROM proxy_allocations
              WHERE round_id = :round_id AND wallet_id = :wallet_id",
            named_params! { ":round_id": round_id, ":wallet_id": wallet_id },
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(storage_error("load proxy allocation"))?;
    let Some(choices_json) = row else {
        return Ok(None);
    };
    let choices = decode_choices(&choices_json)?;
    let slots = load_slots(conn, round_id, wallet_id)?;
    check_slots(&choices, &slots)?;
    Ok(Some(CommittedAllocation { choices, slots }))
}

/// Every slot of the round's allocation, ordered by bundle and slot.
fn load_slots(
    conn: &Connection,
    round_id: &str,
    wallet_id: &str,
) -> Result<Vec<ProxySlot>, ProxyDelegationError> {
    let mut statement = conn
        .prepare(
            "SELECT bundle_index, dc_slot, delegate_index, weight_ballots, layout, dc_slot_nf
               FROM proxy_slots
              WHERE round_id = :round_id AND wallet_id = :wallet_id
              ORDER BY bundle_index, dc_slot",
        )
        .map_err(storage_error("prepare proxy slot query"))?;
    let slots = statement
        .query_map(
            named_params! { ":round_id": round_id, ":wallet_id": wallet_id },
            |row| {
                Ok(ProxySlot {
                    bundle_index: row.get(0)?,
                    dc_slot: row.get(1)?,
                    delegate_index: row.get(2)?,
                    weight_ballots: row.get(3)?,
                    layout: crate::proxy::layout_column(row, 4)?,
                    dc_slot_nullifier: row.get(5)?,
                })
            },
        )
        .and_then(|rows| rows.collect())
        .map_err(|error| VotingError::from_sqlite_read("load proxy slots", &error))?;
    Ok(slots)
}

/// Checks that the slots share one layout and describe the same delegates as
/// the choices.
fn check_slots(
    choices: &[ProxyDelegateChoice],
    slots: &[ProxySlot],
) -> Result<(), ProxyDelegationError> {
    let first = slots
        .first()
        .ok_or_else(|| corrupt("the allocation has no slots".to_owned()))?;
    if slots.iter().any(|slot| slot.layout != first.layout) {
        return Err(corrupt("slots disagree on the batch layout".to_owned()));
    }
    let chosen = |delegate_index: u32| {
        choices
            .iter()
            .any(|choice| choice.delegate_index == delegate_index)
    };
    if let Some(slot) = slots.iter().find(|slot| !chosen(slot.delegate_index)) {
        return Err(corrupt(format!(
            "a slot names delegate {}, which no choice names",
            slot.delegate_index
        )));
    }
    if let Some(choice) = choices.iter().find(|choice| {
        !slots
            .iter()
            .any(|slot| slot.delegate_index == choice.delegate_index)
    }) {
        return Err(corrupt(format!(
            "delegate {} has no slot",
            choice.delegate_index
        )));
    }
    Ok(())
}

/// Decodes `choices_json` back into choices.
fn decode_choices(choices_json: &str) -> Result<Vec<ProxyDelegateChoice>, ProxyDelegationError> {
    serde_json::from_str(choices_json).map_err(|error| corrupt(format!("choices_json: {error}")))
}

/// A stored allocation or slot that cannot be read back as written.
fn corrupt(message: String) -> ProxyDelegationError {
    ProxyDelegationError::other(format!("stored proxy allocation is unreadable: {message}"))
}

/// Maps a SQLite failure during `context` to a storage error.
fn storage_error(context: &'static str) -> impl Fn(rusqlite::Error) -> ProxyDelegationError {
    move |error| VotingError::from_sqlite(context, &error).into()
}
