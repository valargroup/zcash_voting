//! A landed DC's share plan and its initial delivery: derive the shares,
//! plan them once, then fan every share no helper has reached out to its
//! helpers. Background tracking owns the rest (module `tracking`).

use futures_util::future::join_all;

use super::{
    journal::{landed_dc_shares_on, placed_at_reachable_target, DcShareJournal},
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

/// What planning a round's landed DCs needs.
#[derive(Clone, Copy)]
pub(crate) struct DcPlanning<'a> {
    pub(crate) round_id: &'a str,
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

impl<'a> DcPlanning<'a> {
    /// The request for the DC in `bundle_index`'s slot `dc_slot`.
    pub(crate) fn dc(self, bundle_index: u32, dc_slot: u8) -> DcDeliveryRequest<'a> {
        DcDeliveryRequest {
            planning: self,
            bundle_index,
            dc_slot,
        }
    }
}

/// What planning or delivering one landed DC needs.
#[derive(Clone, Copy)]
pub(crate) struct DcDeliveryRequest<'a> {
    pub(crate) planning: DcPlanning<'a>,
    pub(crate) bundle_index: u32,
    pub(crate) dc_slot: u8,
}

/// What one delivery pass left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DcDeliveryPass {
    /// What the pass's POSTs placed, read as a vote's delivery is.
    pub(crate) delivery: DeliveryProgress,
    /// The host's cancellation stopped the pass.
    pub(crate) cancelled: bool,
}

/// Plans every landed DC of the round that has no plan yet ([`planned_dc`]),
/// probing the fleet once for them all, so background tracking owns their
/// shares, and returns each DC it planned as `(bundle_index, dc_slot)`, or
/// `None` once the host cancelled. Run as a batch lands, and by a tracking
/// pass for a DC that landing left unplanned.
pub(crate) async fn plan_landed_dcs(
    db: &VotingDb,
    scope: &ShareOperationScope,
    client: &HelperClient,
    planning: DcPlanning<'_>,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Option<Vec<(u32, u8)>>, VotingError> {
    let unplanned: Vec<(u32, u8)> = db
        .read_transaction("load landed proxy DCs", |tx| {
            landed_dc_shares_on(tx, scope.wallet_id(), planning.round_id)
        })?
        .into_values()
        .filter(|dc| dc.shares.is_none())
        .map(|dc| (dc.bundle_index, dc.dc_slot))
        .collect();
    let mut planned = Vec::new();
    if unplanned.is_empty() {
        return Ok(Some(planned));
    }
    let configured = ConfiguredHelperFleet::new(planning.configured_server_urls)?;
    let mut fleet = None;
    for (bundle_index, dc_slot) in unplanned {
        let request = planning.dc(bundle_index, dc_slot);
        if planned_dc(db, scope, client, request, &configured, &mut fleet, cancel)
            .await?
            .is_none()
        {
            return Ok(None);
        }
        planned.push((bundle_index, dc_slot));
    }
    Ok(Some(planned))
}

/// Runs one delivery pass over the landed DC in `request.bundle_index`'s
/// slot `request.dc_slot`.
///
/// Plans the DC if it has no plan yet ([`planned_dc`]), records the
/// hand-off of each share its helpers already hold at the fleet's reachable
/// target, then delivers every share no helper has reached
/// ([`deliver_share`]), each acceptance that places a share recording its
/// hand-off. A share with an acceptance or an unknown outcome is background
/// tracking's, as an accepted vote share is.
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
    let configured = ConfiguredHelperFleet::new(request.planning.configured_server_urls)?;
    let Some((dc, stored, derived)) =
        planned_dc(db, &scope, client, request, &configured, &mut None, cancel).await?
    else {
        return Ok(DcDeliveryPass {
            delivery: DeliveryProgress::Incomplete,
            cancelled: true,
        });
    };
    // No POST here reaches a share an earlier pass placed, which this
    // fleet may now hold at a lower reachable target. Record its hand-off,
    // as a tracking pass would.
    for share in stored.iter().filter(|share| {
        !share.handed_off()
            && placed_at_reachable_target(&share.sent_to_urls, share.target_count, &configured)
    }) {
        DcShareJournal {
            db,
            scope: &scope,
            round_id: request.planning.round_id,
            bundle_index: dc.bundle_index,
            dc_slot: dc.dc_slot,
            share_index: share.share_index,
            nullifier: share.nullifier,
            configured: Some(&configured),
            now_seconds: request.planning.now_seconds,
        }
        .record_hand_off()?;
    }
    let deliveries = stored
        .iter()
        .zip(&derived.payloads)
        .filter(|(share, _)| !share.confirmed && !share.reached())
        .map(|(share, payload)| {
            deliver_share(
                db,
                &scope,
                client,
                request.planning.round_id,
                &dc,
                share,
                payload,
                &configured,
                request.planning.now_seconds,
                cancel,
            )
        });
    let reports = join_all(deliveries)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    Ok(DcDeliveryPass {
        delivery: pass_delivery(&reports),
        cancelled: cancel(),
    })
}

/// The DC with its stored plan and its shares derived from the hotkey,
/// planning it against a probe of the `configured` fleet when it has no
/// plan yet. `fleet` keeps one probe across calls. `None` when the host
/// cancelled before or during the probe, with nothing planned.
async fn planned_dc(
    db: &VotingDb,
    scope: &ShareOperationScope,
    client: &HelperClient,
    request: DcDeliveryRequest<'_>,
    configured: &ConfiguredHelperFleet,
    fleet: &mut Option<HelperFleetPreflight>,
    cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Option<(LandedDc, Vec<DcShareRecord>, DcSharePayloads)>, VotingError> {
    let planning = request.planning;
    let dc = db.read_transaction("load landed proxy DC", |tx| {
        load_landed_dc(
            tx,
            planning.round_id,
            scope.wallet_id(),
            request.bundle_index,
            request.dc_slot,
        )
    })?;
    let derived = derive_dc_share_payloads(&dc, planning.hotkey_seed)?;
    let stored = db.read_transaction("load DC share plan", |tx| {
        stored_plan(tx, planning.round_id, scope.wallet_id(), &dc)
    })?;
    let stored = match stored {
        Some(stored) => stored,
        None => {
            if fleet.is_none() {
                // Nothing is probed for a step or pass the host has left.
                if cancel() {
                    return Ok(None);
                }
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
                planning.round_id,
                &dc,
                &derived.nullifiers,
                fleet.as_ref().expect("the fleet was just probed"),
                planning.now_seconds,
                planning
                    .vote_end_time_seconds
                    .unwrap_or(planning.now_seconds),
                planning.last_moment_buffer_seconds,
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
        configured: Some(configured),
        now_seconds,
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
