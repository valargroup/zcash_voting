//! A landed DC's share plan and its initial delivery: derive the shares,
//! plan them once, then fan every share no helper has reached out to its
//! helpers. Background tracking owns the rest (module `tracking`).

use futures_util::future::join_all;

use super::{
    journal::{landed_dc_shares_on, load_dc_shares, record_dc_share_hand_offs, DcShareJournal},
    payloads::{derive_dc_share_payloads, load_landed_dc, DcSharePayloads, LandedDc},
    plan::{check_nullifiers, prepare_dc_share_plan, stored_plan},
    DcShareRecord,
};
use crate::{
    helper::{
        client::{HelperClient, HelperFleetPreflight},
        url::canonical_helper_url_list,
    },
    share::ShareOperationScope,
    share_policy::effective_share_submission_target_count,
    share_tracking::{
        dispatch_share_to_canonical_helpers, ConfiguredHelperFleet, DeliveryProgress, ShareFanOut,
        ShareSubmissionReport,
    },
    storage::VotingDb,
    types::{SharePayload, VotingError},
};

/// What planning or delivering a landed DC needs.
#[derive(Clone, Copy)]
pub(crate) struct DcDeliveryRequest<'a> {
    pub(crate) round_id: &'a str,
    pub(crate) bundle_index: u32,
    pub(crate) dc_slot: u8,
    /// The round hotkey's stored secret, which derives the shares.
    pub(crate) hotkey_seed: &'a [u8],
    /// The complete helper fleet from authenticated configuration.
    pub(crate) configured_server_urls: &'a [String],
    /// The host clock, a whole-second sample taken before the pass.
    pub(crate) now_seconds: u64,
    /// The authenticated vote end. A first plan without it uses
    /// `now_seconds`.
    pub(crate) vote_end_time_seconds: Option<u64>,
    /// The round's last-moment buffer, when its timing is authenticated.
    pub(crate) last_moment_buffer_seconds: Option<u64>,
}

/// What one delivery pass left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DcDeliveryPass {
    /// What the pass's POSTs placed, read as a vote's delivery is.
    pub(crate) delivery: DeliveryProgress,
    /// The host's cancellation stopped the pass.
    pub(crate) cancelled: bool,
}

/// Plans every landed DC of `request.bundle_index` that has no plan yet
/// ([`planned_dc`]), probing the fleet once for them all. Run as the batch
/// lands, so background tracking owns the shares from then on;
/// `request.dc_slot` is ignored.
pub(crate) async fn plan_landed_dcs(
    db: &VotingDb,
    client: &HelperClient,
    request: DcDeliveryRequest<'_>,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<(), VotingError> {
    let scope = ShareOperationScope::capture(db);
    let configured = ConfiguredHelperFleet::new(request.configured_server_urls)?;
    let unplanned: Vec<u8> = db
        .read_transaction("load landed proxy DCs", |tx| {
            landed_dc_shares_on(tx, scope.wallet_id(), request.round_id)
        })?
        .into_values()
        .filter(|dc| dc.bundle_index == request.bundle_index && dc.shares.is_none())
        .map(|dc| dc.dc_slot)
        .collect();
    let mut fleet = None;
    for dc_slot in unplanned {
        let request = DcDeliveryRequest { dc_slot, ..request };
        if planned_dc(db, &scope, client, request, &configured, &mut fleet, cancel)
            .await?
            .is_none()
        {
            break;
        }
    }
    Ok(())
}

/// Runs one delivery pass over the landed DC in `request.bundle_index`'s
/// slot `request.dc_slot`.
///
/// Plans the DC if it has no plan yet ([`planned_dc`]), then delivers every
/// share no helper has reached ([`deliver_share`]) and records the
/// hand-offs ([`record_hand_offs`]). A share with an acceptance or an
/// unknown outcome is background tracking's, as an accepted vote share is.
/// Shares are delivered concurrently, and the first error is returned once
/// all have finished, so the others' effects are kept. Cancellation stops
/// new POSTs; one in flight keeps its outcome.
pub(crate) async fn deliver_dc_shares(
    db: &VotingDb,
    client: &HelperClient,
    request: DcDeliveryRequest<'_>,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<DcDeliveryPass, VotingError> {
    let scope = ShareOperationScope::capture(db);
    let configured = ConfiguredHelperFleet::new(request.configured_server_urls)?;
    let Some((dc, stored, derived)) =
        planned_dc(db, &scope, client, request, &configured, &mut None, cancel).await?
    else {
        return Ok(DcDeliveryPass {
            delivery: DeliveryProgress::Incomplete,
            cancelled: true,
        });
    };
    let deliveries = stored
        .iter()
        .zip(&derived.payloads)
        .filter(|(share, _)| !share.confirmed && !share.reached())
        .map(|(share, payload)| {
            deliver_share(
                db,
                &scope,
                client,
                request.round_id,
                &dc,
                share,
                payload,
                &configured,
                request.now_seconds,
                cancel,
            )
        });
    let reports = join_all(deliveries)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    record_hand_offs(db, &scope, request, &dc, &configured)?;
    Ok(DcDeliveryPass {
        delivery: pass_delivery(&reports),
        cancelled: cancel(),
    })
}

/// The DC with its stored plan and its shares derived from the hotkey,
/// planning it against a probe of the `configured` fleet when it has no
/// plan yet. `fleet` keeps one probe across calls. `None` when the host
/// cancelled during the probe, with nothing planned.
async fn planned_dc(
    db: &VotingDb,
    scope: &ShareOperationScope,
    client: &HelperClient,
    request: DcDeliveryRequest<'_>,
    configured: &ConfiguredHelperFleet,
    fleet: &mut Option<HelperFleetPreflight>,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Option<(LandedDc, Vec<DcShareRecord>, DcSharePayloads)>, VotingError> {
    let dc = db.read_transaction("load landed proxy DC", |tx| {
        load_landed_dc(
            tx,
            request.round_id,
            scope.wallet_id(),
            request.bundle_index,
            request.dc_slot,
        )
    })?;
    let derived = derive_dc_share_payloads(&dc, request.hotkey_seed)?;
    let stored = db.read_transaction("load DC share plan", |tx| {
        stored_plan(tx, request.round_id, scope.wallet_id(), &dc)
    })?;
    let stored = match stored {
        Some(stored) => stored,
        None => {
            if fleet.is_none() {
                *fleet = Some(client.preflight_fleet(configured.urls()).await?);
            }
            // The probe may have waited on unreachable helpers; plan nothing
            // for a step the host has since left.
            if cancel() {
                return Ok(None);
            }
            prepare_dc_share_plan(
                db,
                scope,
                request.round_id,
                &dc,
                &derived.nullifiers,
                fleet.as_ref().expect("the fleet was just probed"),
                request.now_seconds,
                request.vote_end_time_seconds.unwrap_or(request.now_seconds),
                request.last_moment_buffer_seconds,
            )?
        }
    };
    check_nullifiers(&stored, &dc, &derived.nullifiers)?;
    Ok(Some((dc, stored, derived)))
}

/// What this pass's POSTs placed, by the rule a vote's delivery follows
/// (`share_tracking::delivery_progress`): incomplete while a share reached
/// no helper, awaiting ambiguous helpers while one only may have, otherwise
/// complete.
fn pass_delivery(reports: &[ShareSubmissionReport]) -> DeliveryProgress {
    if reports
        .iter()
        .any(|report| report.accepted_urls.is_empty() && report.ambiguous_urls.is_empty())
    {
        DeliveryProgress::Incomplete
    } else if reports.iter().any(|report| report.accepted_urls.is_empty()) {
        DeliveryProgress::AwaitingAmbiguousHelpers
    } else {
        DeliveryProgress::Complete
    }
}

/// Fans `share` of `dc`, with its `payload`, out to the `configured`
/// helpers, its planned helpers first.
#[allow(clippy::too_many_arguments)]
async fn deliver_share(
    db: &VotingDb,
    scope: &ShareOperationScope,
    client: &HelperClient,
    round_id: &str,
    dc: &LandedDc,
    share: &DcShareRecord,
    payload: &SharePayload,
    configured: &ConfiguredHelperFleet,
    now_seconds: u64,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ShareSubmissionReport, VotingError> {
    let share_wire_json = payload.to_wire_json(Some(dc.tree_position), share.submit_at)?;
    let planned: Vec<String> = canonical_helper_url_list(&share.target_servers)?
        .into_iter()
        .filter(|url| configured.contains(url))
        .collect();
    let fallback: Vec<String> = configured
        .urls()
        .iter()
        .filter(|url| !planned.contains(url))
        .cloned()
        .collect();
    let journal = DcShareJournal {
        db,
        scope,
        round_id,
        bundle_index: dc.bundle_index,
        dc_slot: dc.dc_slot,
        share_index: share.share_index,
        nullifier: share.nullifier,
    };
    dispatch_share_to_canonical_helpers(
        &journal,
        scope,
        client,
        ShareFanOut {
            round_id,
            share_wire_json: &share_wire_json,
            target_count: effective_share_submission_target_count(
                share.target_count,
                configured.len(),
            ),
            now_seconds,
            planned: &planned,
            fallback: &fallback,
        },
        cancel,
    )
    .await
}

/// Records each share of `dc` not yet handed off as handed off once its
/// reachable target of configured helpers holds it:
/// `effective_share_submission_target_count` of its stored target and the
/// fleet's size. Short of a confirmed reveal this and background tracking
/// are the only hand-offs, so a share on its full target is recorded too,
/// since round planning holds no fleet to judge it by. Helpers removed from
/// the fleet do not count.
fn record_hand_offs(
    db: &VotingDb,
    scope: &ShareOperationScope,
    request: DcDeliveryRequest<'_>,
    dc: &LandedDc,
    configured: &ConfiguredHelperFleet,
) -> Result<(), VotingError> {
    let shares = db.read_transaction("load DC shares", |tx| {
        load_dc_shares(
            tx,
            request.round_id,
            scope.wallet_id(),
            dc.bundle_index,
            dc.dc_slot,
        )
    })?;
    let hand_offs: Vec<(u32, [u8; 32])> = shares
        .unwrap_or_default()
        .iter()
        .filter(|share| !share.handed_off())
        .filter(|share| {
            let configured_holders = share
                .sent_to_urls
                .iter()
                .filter(|url| configured.contains(url))
                .count();
            let reachable_target =
                effective_share_submission_target_count(share.target_count, configured.len());
            configured_holders >= reachable_target
        })
        .map(|share| (share.share_index, share.nullifier))
        .collect();
    if hand_offs.is_empty() {
        return Ok(());
    }
    record_dc_share_hand_offs(
        db,
        scope,
        request.round_id,
        dc.bundle_index,
        dc.dc_slot,
        &hand_offs,
        request.now_seconds,
    )
}
