//! The `proxy_delegation_batch` kind over the SQLite store and real
//! derivation, at the boundaries the `AdvanceProxyBatch` step's tests cannot
//! observe: a retired generation before its re-sign, a tree confirmation,
//! ambiguous submissions and lagging replicas.

use std::{sync::Arc, time::Duration};

use super::scripted_chain::*;
use crate::{
    chain_submission::{
        AdvanceProxyDelegationBatch, ChainAdvanceOutcome, ChainAdvancePolicy, ChainAdvanceRequest,
        ChainRecoveryMode, ChainSubmissionClient, ChainSubmissionClientConfig,
        ChainSubmissionConfirmationSource, ChainSubmissionControl, ChainSubmissionDiagnosticKind,
        ChainSubmissionFailure, ChainSubmissionPending, ChainTransportError,
    },
    proxy::tests::submission_fixtures::{
        proved_batch, FixtureAnchor, ProvedBatchFixture, CHAIN_ID, NETWORK, ROUND_ID,
    },
    storage::VotingDb,
};

/// A proved batch on bundle 0 with an attempt signed at [`SIGNED_AT`], and
/// its batch digest.
fn signed(anchor: FixtureAnchor) -> (ProvedBatchFixture, [u8; 32]) {
    let fixture = proved_batch(anchor);
    let digest = sign_attempt(&fixture, SIGNED_AT, false);
    (fixture, digest)
}

fn client(
    db: &Arc<VotingDb>,
    chain: &Arc<ScriptedChain>,
    attempts: usize,
) -> ChainSubmissionClient<Arc<ScriptedChain>> {
    ChainSubmissionClient::with_transport(
        Arc::clone(db),
        Arc::clone(chain),
        ChainSubmissionClientConfig {
            network: NETWORK,
            vote_chain_id: CHAIN_ID.to_string(),
            endpoints: vec!["https://vote.example".to_string()],
            tracking_window: Duration::from_secs(60),
            maximum_post_attempts: attempts,
            retry_backoffs: vec![Duration::from_millis(1); attempts - 1],
        },
    )
    .unwrap()
}

/// One episode for the batch, as the step runs it.
async fn advance(
    client: &ChainSubmissionClient<Arc<ScriptedChain>>,
    batch_digest: [u8; 32],
) -> Result<ChainAdvanceOutcome, ChainSubmissionFailure> {
    client
        .advance_until_terminal_in_epoch(
            ChainAdvanceRequest::ProxyDelegationBatch(AdvanceProxyDelegationBatch {
                vote_round_id: hex::decode(ROUND_ID).unwrap().try_into().unwrap(),
                bundle_index: 0,
                batch_digest,
            }),
            &ChainAdvancePolicy {
                initial_recovery_mode: ChainRecoveryMode::ExactTree,
                pending_repoll: Duration::from_millis(1),
                escalate_to_exact_tree: true,
                max_passes: 4,
            },
            &ChainSubmissionControl::new(0),
            0,
        )
        .await
}

fn diagnostic_kind(outcome: &ChainAdvanceOutcome) -> ChainSubmissionDiagnosticKind {
    match outcome {
        ChainAdvanceOutcome::Rejected(diagnostic)
        | ChainAdvanceOutcome::SubmittedWithoutHash(diagnostic)
        | ChainAdvanceOutcome::StillPending(ChainSubmissionPending::Recovering {
            diagnostic,
            ..
        }) => diagnostic.kind(),
        other => panic!("no diagnostic in {other:?}"),
    }
}

/// The client retires an expired generation before the step re-signs it.
#[tokio::test]
async fn an_expired_attempt_retires_the_generation() {
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(digest, "vote", 52),
    );
    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();

    assert_eq!(
        diagnostic_kind(&outcome),
        ChainSubmissionDiagnosticKind::ProxyBatchExpired
    );
    assert!(matches!(outcome, ChainAdvanceOutcome::Rejected(_)));
    assert_eq!(row(&fixture.db), None);
    chain.assert_drained();
}

#[tokio::test]
async fn a_spent_nullifier_with_the_batch_in_the_tree_confirms_from_the_tree() {
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(digest, "vote", 2),
    );
    let mut leaves = tree_through_registration(&fixture.db);
    leaves.extend(batch_leaves(&fixture));
    expect_code_two_pass(&chain, 1_100, &leaves);

    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();

    let ChainAdvanceOutcome::Confirmed(confirmation) = outcome else {
        panic!("expected a tree confirmation, got {outcome:?}")
    };
    assert_eq!(
        confirmation.source(),
        ChainSubmissionConfirmationSource::Tree
    );
    assert_eq!(confirmation.final_van_position(), 8);
    assert_eq!(fixture.db.load_van_position_u64(ROUND_ID, 0).unwrap(), 8);
    assert_eq!(
        confirmation.vote_commitment_positions().len(),
        fixture.batch.dcs.len()
    );
}

#[tokio::test]
async fn another_rejection_after_an_ambiguous_attempt_keeps_the_batch_recoverable() {
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        Err(ChainTransportError::possibly_dispatched("response lost")),
    );
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(digest, "vote", 5),
    );

    let outcome = advance(&client(&fixture.db, &chain, 2), digest)
        .await
        .unwrap();

    assert!(
        matches!(outcome, ChainAdvanceOutcome::StillPending(_)),
        "{outcome:?}"
    );
    assert_eq!(
        diagnostic_kind(&outcome),
        ChainSubmissionDiagnosticKind::ChainRejected
    );
    // The refusal replaces the ambiguity, so the batch reads as refused.
    assert_eq!(
        row(&fixture.db),
        Some(("recovering".to_string(), Some("chain_rejected".to_string())))
    );
}

#[tokio::test]
async fn an_ambiguous_submission_is_recovered_from_the_tree_without_redispatch() {
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        Err(ChainTransportError::possibly_dispatched("response lost")),
    );
    let client = client(&fixture.db, &chain, 1);
    let outcome = advance(&client, digest).await.unwrap();
    assert_eq!(
        diagnostic_kind(&outcome),
        ChainSubmissionDiagnosticKind::AmbiguousDispatch
    );

    let mut leaves = tree_through_registration(&fixture.db);
    leaves.push(unrelated_leaf(100));
    leaves.extend(batch_leaves(&fixture));
    expect_tree_pass(&chain, &leaves);
    let outcome = advance(&client, digest).await.unwrap();

    let ChainAdvanceOutcome::Confirmed(confirmation) = outcome else {
        panic!("expected a tree confirmation, got {outcome:?}")
    };
    assert_eq!(confirmation.final_van_position(), 9);
    assert_eq!(fixture.db.load_van_position_u64(ROUND_ID, 0).unwrap(), 9);
    assert_eq!(chain.posts(), 1);
    chain.assert_drained();
}

#[tokio::test]
async fn a_committed_failure_is_classified_on_its_codespace() {
    // An expiry in a block retires the generation like one at CheckTx.
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect("POST", "/proxy-delegation-batch", accepted(digest));
    chain.expect("GET", "/tx/", committed_failure(Some("vote"), 52));
    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();
    assert_eq!(
        diagnostic_kind(&outcome),
        ChainSubmissionDiagnosticKind::ProxyBatchExpired
    );
    assert_eq!(row(&fixture.db), None);

    // Any other committed failure leaves the batch recoverable, to be sent
    // again.
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect("POST", "/proxy-delegation-batch", accepted(digest));
    chain.expect("GET", "/tx/", committed_failure(Some("vote"), 7));
    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();
    assert!(matches!(outcome, ChainAdvanceOutcome::StillPending(_)));
    assert_eq!(
        row(&fixture.db),
        Some(("recovering".to_string(), Some("chain_rejected".to_string())))
    );

    // Without a codespace the failure is not classified: the row recovers.
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect("POST", "/proxy-delegation-batch", accepted(digest));
    chain.expect("GET", "/tx/", committed_failure(None, 52));
    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();
    assert_eq!(
        diagnostic_kind(&outcome),
        ChainSubmissionDiagnosticKind::ChainRejected
    );
    assert_eq!(row(&fixture.db).unwrap().0, "recovering");
    chain.assert_drained();
}

/// While no replica reaches the highest reported height, code 2 proves
/// nothing about where the nullifiers went: the batch stays recoverable and
/// pending rather than ending.
#[tokio::test]
async fn a_spent_nullifier_pass_on_lagging_replicas_leaves_the_batch_pending() {
    let (fixture, digest) = signed(FixtureAnchor::Chain);
    let chain = Arc::new(ScriptedChain::default());
    chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(digest, "vote", 2),
    );
    chain.expect("GET", "v1/height", chain_height(1_200));
    expect_tree_pass_at(&chain, 1_100, &[unrelated_leaf(1)]);

    let outcome = advance(&client(&fixture.db, &chain, 1), digest)
        .await
        .unwrap();

    assert!(
        matches!(outcome, ChainAdvanceOutcome::StillPending(_)),
        "{outcome:?}"
    );
    assert_eq!(row(&fixture.db).unwrap().0, "recovering");
    chain.assert_drained();
}
