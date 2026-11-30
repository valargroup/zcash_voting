//! The DC share step: deliver a landed DC's shares to the helpers, derived
//! again from the round hotkey, and the plan made as the DC's batch lands.

use crate::{
    proxy::shares::{deliver_dc_shares, plan_landed_dcs, DcDeliveryRequest},
    share_tracking::DeliveryProgress,
    ChainTransport,
};

use super::{
    step_ledger::StepLedger, step_scope::StepScope, RoundExecutor, RoundStepDisposition,
    RoundStepFailure, RoundStepFailureKind, RoundStepOutcome,
};

impl<T: ChainTransport> RoundExecutor<T> {
    /// Delivers the shares of the DC in `bundle_index`'s slot `dc_slot` that
    /// no helper has reached ([`deliver_dc_shares`]). Refused with
    /// `VoteEnded` once the host clock reaches the vote end, as a cast is.
    ///
    /// As a vote's own delivery does, it advances once every share it posts
    /// has a definite acceptance, stays pending while one only may have
    /// reached a helper, and otherwise fails with `HelperDeliveryIncomplete`.
    /// Background tracking owns the shares after that.
    #[allow(
        clippy::result_large_err,
        reason = "a step fails with the executor's RoundStepFailure, as every step does"
    )]
    pub(super) async fn run_deliver_dc_shares(
        &self,
        scope: &StepScope<'_>,
        bundle_index: u32,
        dc_slot: u8,
    ) -> Result<RoundStepOutcome, RoundStepFailure> {
        let ledger = StepLedger::default();
        self.refuse_after_vote_end(scope, &ledger, "a DC's shares cannot be delivered")?;
        let hotkey_secret = scope.hotkey_secret.clone().ok_or_else(|| {
            self.step_failure(
                RoundStepFailureKind::InvalidInput,
                Some(&scope.step),
                None,
                &ledger,
                "delivering a DC's shares requires the round voting hotkey",
            )
        })?;
        let helper_client = self.helper_client.observing(&scope.observations);
        let pass = deliver_dc_shares(
            &self.database,
            &helper_client,
            dc_request(scope, bundle_index, dc_slot, &hotkey_secret),
            &|| scope.interrupted(),
        )
        .await
        .map_err(|error| self.step_voting_failure(error, Some(&scope.step), &ledger))?;
        if pass.cancelled {
            return self.step_cancelled(scope, ledger);
        }
        let disposition = match pass.delivery {
            DeliveryProgress::Complete => RoundStepDisposition::Advanced,
            DeliveryProgress::AwaitingAmbiguousHelpers => RoundStepDisposition::Pending,
            DeliveryProgress::Incomplete => {
                return Err(self.step_failure(
                    RoundStepFailureKind::HelperDeliveryIncomplete,
                    Some(&scope.step),
                    None,
                    &ledger,
                    "a DC share reached no helper",
                ))
            }
        };
        self.outcome(scope, disposition, ledger)
    }

    /// Plans the shares of `bundle_index`'s landed DCs ([`plan_landed_dcs`])
    /// as its batch lands, so background tracking owns them even if no
    /// delivery step runs. Without the round hotkey, or when planning fails,
    /// the DC's delivery step plans it and reports any failure.
    pub(super) async fn plan_landed_dc_shares(&self, scope: &StepScope<'_>, bundle_index: u32) {
        let Some(hotkey_secret) = scope.hotkey_secret.clone() else {
            return;
        };
        let _ = plan_landed_dcs(
            &self.database,
            &self.helper_client.observing(&scope.observations),
            dc_request(scope, bundle_index, 0, &hotkey_secret),
            &|| scope.interrupted(),
        )
        .await;
    }
}

/// The request for the DC in `bundle_index`'s slot `dc_slot` under the
/// step's host context.
fn dc_request<'a>(
    scope: &'a StepScope<'_>,
    bundle_index: u32,
    dc_slot: u8,
    hotkey_secret: &'a [u8],
) -> DcDeliveryRequest<'a> {
    DcDeliveryRequest {
        round_id: &scope.round_id,
        bundle_index,
        dc_slot,
        hotkey_seed: hotkey_secret,
        configured_server_urls: &scope.host.configured_helper_urls,
        now_seconds: scope.host.now_seconds,
        vote_end_time_seconds: scope.host.vote_end_time_seconds,
        last_moment_buffer_seconds: scope.host.last_moment_buffer_seconds(),
    }
}
