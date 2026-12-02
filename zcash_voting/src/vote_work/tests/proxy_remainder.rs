//! A round driven after its proxy batch lands with the bundle's whole weight
//! delegated (plan CF-2): the driver never stops for a ballot, casts nothing
//! whatever the intents say, and sends only the DCs' shares. The planning
//! rules are in `round_planning/tests/proxy_remainder.rs` and the VAN's
//! arithmetic in `storage/tests/remaining_weight.rs`.

use std::sync::atomic::Ordering;

use super::proxy_shares::{land, proved_round_for, LandedRound};
use crate::{
    proxy::{tests::submission_fixtures::delegate_choice, DcShareLayout, POOL_PROPOSAL_ID},
    round_drive::{NoopRoundDriveReporter, RoundDriver, RoundHostSourceBridge, RoundQuiescence},
    session::{Decision, NextStep, RoundPlan},
    BallotIntent, ChainSubmissionControl,
};

/// Records a choice for both roster proposals and returns the plan.
fn decide(round: &LandedRound) -> RoundPlan {
    round
        .executor
        .set_ballot_intents(&[
            BallotIntent {
                proposal_id: 1,
                decision: Decision::Choice(0),
            },
            BallotIntent {
                proposal_id: 2,
                decision: Decision::Choice(1),
            },
        ])
        .unwrap()
}

/// Drives `round` until it stops, and says why.
async fn drive(round: &LandedRound) -> RoundQuiescence {
    let host = round.host.clone();
    let source = RoundHostSourceBridge::new(move || host.clone());
    let report = RoundDriver::new(&round.executor)
        .run(
            &source,
            &ChainSubmissionControl::new(1),
            &NoopRoundDriveReporter::default(),
        )
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    report.quiescence
}

/// The proposal each share POST so far named.
fn share_proposals(round: &LandedRound) -> Vec<serde_json::Value> {
    round
        .helpers
        .posts()
        .into_iter()
        .map(|(_, body)| body["proposal_id"].clone())
        .collect()
}

/// Every `(bundle, proposal)` the plan casts.
fn casts(plan: &RoundPlan) -> Vec<(u32, u32)> {
    plan.next_steps
        .iter()
        .filter_map(|step| match *step {
            NextStep::CastVote {
                bundle_index,
                proposal_id,
                ..
            } => Some((bundle_index, proposal_id)),
            _ => None,
        })
        .collect()
}

/// The DC's shares are delivered, the driver never stops for a ballot,
/// recorded choices plan no cast, and nothing but the batch and its DC shares
/// reaches the chain or a helper.
#[tokio::test]
async fn delegating_everything_never_asks_for_a_ballot_or_casts() {
    // One delegate for the bundle's whole weight, in a two-proposal round
    // whose helpers reveal every share.
    let (round, chain) = proved_round_for(
        DcShareLayout::Standard,
        vec![delegate_choice(17, 10_000)],
        &[(1, 2), (2, 3)],
    );
    round.helpers.revealed.store(true, Ordering::SeqCst);
    land(&round, &chain).await;
    assert!(round.executor.plan().unwrap().nothing_left_to_vote);
    assert!(
        matches!(
            drive(&round).await,
            RoundQuiescence::BackgroundShareWorkOnly { .. }
        ),
        "the run does not stop for a ballot, and leaves the DC's shares to tracking"
    );
    let dc_shares = share_proposals(&round).len();
    assert!(dc_shares > 0, "the DC's shares were delivered");

    assert_eq!(
        casts(&decide(&round)),
        Vec::new(),
        "the intents are ignored"
    );
    assert!(matches!(
        drive(&round).await,
        RoundQuiescence::BackgroundShareWorkOnly { .. }
    ));

    assert_eq!(chain.posts(), 1, "the batch is the round's only POST");
    let proposals = share_proposals(&round);
    assert_eq!(
        proposals.len(),
        dc_shares,
        "no share is sent after the ballot"
    );
    assert!(
        proposals
            .iter()
            .all(|proposal| *proposal == POOL_PROPOSAL_ID),
        "every share sent is a DC share: {proposals:?}"
    );
}
