//! The `AdvanceProxyBatch` step: an attempt is signed and durable before its
//! POST, an expired one is re-signed with no new proof or device signature,
//! the hold lifts only when the batch lands, a refused batch stays pending
//! and is sent again, and a lifted registration splits the batch off. The
//! status view shows a refused batch as submitting until the round closes.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use super::fixtures::{host, unreachable_pir, RecordingProgress};
use crate::{
    chain_submission::{
        tests::scripted_chain::{
            accepted, chain_height, count, expect_code_two_pass, expect_tree_pass, landed,
            registration_van, rejected, row, unrelated_leaf, ScriptedChain, HASH,
        },
        ChainSubmissionConfirmationSource, ChainSubmissionDiagnosticKind, ChainSubmissionPending,
        ChainSubmissionResult, ChainTransportError,
    },
    delegate::{DelegationProofStatus, SignedDelegationBundle},
    delegation_pipeline::{DelegationDriver, DelegationSigner, KeystoneSignatureSource},
    phases::DelegationPhase,
    pir::PirFleet,
    proxy::{
        progress, status,
        tests::submission_fixtures::{
            batch_digest, bound_executor, proved_batch, scripted_chain_config, FixtureAnchor,
            ProvedBatchFixture, HOTKEY_SECRET, NETWORK, ROUND_ID, WALLET_ID,
        },
        DelegateBallotList, ProxyRoundPhase,
    },
    round::VotingDb,
    session::{Decision, NextStep, ProxyBatchStage},
    types::DelegationProgressReporter,
    wire::{ProxyDelegationProgress, ProxyDelegationStage, RoundPlanView},
    BallotIntent, ChainSubmissionControl, DelegationStepInputs, HelperClient, HelperHealth,
    HyperTransport, RoundExecutor, RoundHostContext, RoundStepDisposition, RoundStepFailureKind,
    RoundStepProgress, VotingError, VotingHotkey,
};

const STEP: NextStep = NextStep::AdvanceProxyBatch { bundle_index: 0 };

/// A delegation driver that only re-signs, with the fixture registration's
/// real SpendAuth signature, and counts how often the device was asked.
struct RegistrationDriver {
    db: Arc<VotingDb>,
    signature: [u8; 64],
    signatures: AtomicUsize,
}

impl DelegationDriver for RegistrationDriver {
    fn round_id(&self) -> &str {
        ROUND_ID
    }

    fn network(&self) -> crate::Network {
        NETWORK
    }

    fn delegation_target(&self) -> Option<crate::VotingHotkeyTarget> {
        Some(
            VotingHotkey::from_stored_secret(&HOTKEY_SECRET, NETWORK)
                .unwrap()
                .delegation_target(),
        )
    }

    fn wallet_id(&self) -> &str {
        WALLET_ID
    }

    fn shares_database_with(&self, database: &VotingDb) -> bool {
        self.db.shares_connection_with(database)
    }

    fn prepare_blocking(
        &self,
        _bundle_index: u32,
        _pir: &PirFleet,
        _progress: &dyn DelegationProgressReporter,
    ) -> Result<DelegationProofStatus, VotingError> {
        panic!("a proved proxy batch never proves its registration again")
    }

    fn prove_and_sign_blocking(
        &self,
        _bundle_index: u32,
        _signer: &DelegationSigner,
        _pir: &PirFleet,
        _progress: &dyn DelegationProgressReporter,
    ) -> Result<SignedDelegationBundle, VotingError> {
        panic!("a proxy batch submission never proves a delegation")
    }

    fn resign_blocking(
        &self,
        _bundle_index: u32,
        _signer: &DelegationSigner,
    ) -> Result<[u8; 64], VotingError> {
        self.signatures.fetch_add(1, Ordering::SeqCst);
        Ok(self.signature)
    }
}

/// The fixture round with its executor, its scripted chain, the driver and a
/// host that uses it.
struct Round {
    fixture: ProvedBatchFixture,
    executor: RoundExecutor<Arc<ScriptedChain>>,
    chain: Arc<ScriptedChain>,
    driver: Arc<RegistrationDriver>,
    host: RoundHostContext,
    digest: [u8; 32],
}

fn round(anchor: FixtureAnchor) -> Round {
    let fixture = proved_batch(anchor);
    let chain = Arc::new(ScriptedChain::default());
    let executor = bound_executor(
        &fixture.db,
        Arc::clone(&chain),
        scripted_chain_config(),
        HelperClient::new(Arc::new(HyperTransport::new()), HelperHealth::default()),
        &[(1, 2)],
    );
    let driver = Arc::new(RegistrationDriver {
        db: Arc::clone(&fixture.db),
        signature: fixture.registration_signature,
        signatures: AtomicUsize::new(0),
    });
    let host = RoundHostContext {
        delegation: Some(DelegationStepInputs {
            driver: driver.clone(),
            signer: DelegationSigner::Keystone(KeystoneSignatureSource::Stored),
            pir: unreachable_pir(),
        }),
        ..host()
    };
    let digest = batch_digest(&fixture);
    Round {
        fixture,
        executor,
        chain,
        driver,
        host,
        digest,
    }
}

impl Round {
    /// Runs the batch's step once, which must succeed.
    async fn step(&self) -> crate::RoundStepOutcome {
        self.step_recording(&RecordingProgress::default()).await
    }

    /// Runs the batch's step once, reporting to `progress`.
    async fn step_recording(&self, progress: &RecordingProgress) -> crate::RoundStepOutcome {
        let control = ChainSubmissionControl::new(1);
        self.executor
            .advance_step_in_epoch(STEP, &self.host, &control, 1, progress)
            .await
            .unwrap()
    }

    /// Runs the batch's step once, which must fail.
    async fn failing_step(&self) -> crate::RoundStepFailure {
        let control = ChainSubmissionControl::new(1);
        self.executor
            .advance_step_in_epoch(STEP, &self.host, &control, 1, &RecordingProgress::default())
            .await
            .unwrap_err()
    }

    fn db(&self) -> &VotingDb {
        &self.fixture.db
    }

    fn stage(&self) -> ProxyBatchStage {
        self.executor.plan().unwrap().proxy_batches[0].stage
    }

    /// Whether the host's plan view reports a refused batch.
    fn refused_in_view(&self) -> bool {
        RoundPlanView::try_from(self.executor.plan().unwrap())
            .unwrap()
            .has_refused_proxy_batch
    }

    fn expiry(&self) -> i64 {
        self.db()
            .conn()
            .query_row(
                "SELECT expiry_height FROM proxy_batch_attempts",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

/// The proofs and proving time of the stored batch, to show nothing was
/// proved again.
fn proofs(db: &VotingDb) -> (Vec<Vec<u8>>, i64) {
    let conn = db.conn();
    let proofs = conn
        .prepare("SELECT proof FROM proxy_batch_dcs ORDER BY dc_slot")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let proved_at = conn
        .query_row("SELECT proved_at FROM proxy_batches", [], |row| row.get(0))
        .unwrap();
    (proofs, proved_at)
}

fn plans_cast_on_bundle_0(executor: &RoundExecutor<Arc<ScriptedChain>>) -> bool {
    executor.plan().unwrap().next_steps.iter().any(|step| {
        matches!(
            step,
            NextStep::CastVote {
                bundle_index: 0,
                ..
            }
        )
    })
}

/// The chain outcomes `progress` recorded, in order.
fn chain_outcomes(progress: &RecordingProgress) -> Vec<ChainSubmissionResult> {
    progress
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            RoundStepProgress::ChainOutcome(result) => Some(result.clone()),
            _ => None,
        })
        .collect()
}

/// The diagnostic kind of a recovering or rejected outcome.
fn diagnostic_kind(result: &ChainSubmissionResult) -> ChainSubmissionDiagnosticKind {
    match result {
        ChainSubmissionResult::Pending(ChainSubmissionPending::Recovering {
            diagnostic, ..
        })
        | ChainSubmissionResult::Rejected(diagnostic) => diagnostic.kind(),
        other => panic!("no diagnostic in {other:?}"),
    }
}

/// Saves an undispatched vote of the fixture bundle for choice 1 on proposal
/// 1, made before the batch was committed: its recovery is stored, and it
/// has no hash, tree position or lifecycle row. It was proved against the VAN
/// the batch spends, so a landing or a split-off retires it.
fn save_undispatched_vote(db: &VotingDb) {
    crate::vote::insert_recovery_fixture(
        db,
        &crate::vote::VoteRecoveryBundle {
            vote_round_id: ROUND_ID.to_string(),
            bundle_index: 0,
            proposal_id: 1,
            vote_decision: 1,
            anchor_height: 41,
            vc_tree_position: 0,
            single_share: false,
            num_options: 2,
            van_nullifier: [0x10; 32],
            vote_authority_note_new: [0x01; 32],
            vote_commitment: [0x21; 32],
            proof: vec![0x13; 96],
            shares_hash: [0x14; 32],
            r_vpk: [0x15; 32],
            alpha_v: [0x16; 32],
            vote_auth_sig: [0x17; 64],
            encrypted_shares: vec![crate::types::EncryptedShare {
                c1: vec![0x21; 32],
                c2: vec![0x22; 32],
                share_index: 0,
                plaintext_value: 5,
                randomness: vec![0x23; 32],
            }],
            share_blinds: vec![[0x41; 32]],
            share_comms: vec![[0x51; 32]],
            batch: None,
        },
    )
    .unwrap();
}

/// Whether the fixture bundle's vote for proposal 1 still holds its
/// recovery, so it could still be dispatched.
fn vote_recovery_stored(db: &VotingDb) -> bool {
    count(
        db,
        "SELECT COUNT(*) FROM votes
          WHERE bundle_index = 0 AND proposal_id = 1 AND commitment_bundle_json IS NOT NULL",
    ) == 1
}

/// The delegation job's progress, with no ballot published.
fn job(round: &Round) -> ProxyDelegationProgress {
    progress(round.db(), ROUND_ID, &no_ballots(), ProxyRoundPhase::Active)
        .unwrap()
        .unwrap()
}

/// The round's complete ballot list, with no ballot in it.
fn no_ballots() -> DelegateBallotList {
    let mut ballots = DelegateBallotList::new(ROUND_ID).unwrap();
    ballots.add_page(b"{}").unwrap();
    ballots
}

/// Each delegation's `(delegate, ballots, stage)` in the status view.
fn delegation_stages(
    round: &Round,
    phase: ProxyRoundPhase,
) -> Vec<(u32, u64, ProxyDelegationStage)> {
    status(round.db(), ROUND_ID, &no_ballots(), phase)
        .unwrap()
        .unwrap()
        .delegations
        .into_iter()
        .map(|view| (view.delegate_index, view.ballots, view.stage))
        .collect()
}

/// Records a choice for the round's one proposal.
fn choose<T: crate::ChainTransport>(executor: &RoundExecutor<T>) {
    executor
        .set_ballot_intents(&[BallotIntent {
            proposal_id: 1,
            decision: Decision::Choice(1),
        }])
        .unwrap();
}

#[tokio::test]
async fn an_attempt_is_signed_and_durable_before_its_post_and_landing_lifts_the_hold() {
    let round = round(FixtureAnchor::Registration);
    choose(&round.executor);
    save_undispatched_vote(round.db());
    assert_eq!(round.executor.plan().unwrap().next_steps, vec![STEP]);
    assert!(!plans_cast_on_bundle_0(&round.executor));
    round.chain.expect("GET", "/v1/height", chain_height(1_000));
    {
        let db = Arc::clone(&round.fixture.db);
        round.chain.before_post(move || {
            let expiry: i64 = db
                .conn()
                .query_row(
                    "SELECT expiry_height FROM proxy_batch_attempts",
                    [],
                    |row| row.get(0),
                )
                .expect("the attempt is durable before its POST");
            assert_eq!(expiry, 1_500);
            assert!(vote_recovery_stored(&db));
        });
    }
    round
        .chain
        .expect("POST", "/proxy-delegation-batch", accepted(round.digest));
    round
        .chain
        .expect("GET", "/tx/", landed(&round.fixture, round.digest, 5));
    let progress = RecordingProgress::default();

    let outcome = round.step_recording(&progress).await;

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    round.chain.assert_drained();
    assert_eq!(round.driver.signatures.load(Ordering::SeqCst), 1);
    let body = &round.chain.post_bodies()[0];
    assert_eq!(body["expiry_height"], 1_500);
    assert!(body.get("registration").is_some());
    {
        let events = progress.events.lock().unwrap();
        let signed = events
            .iter()
            .position(|event| {
                matches!(
                    event,
                    RoundStepProgress::ProxyBatchSigned { bundle_index: 0 }
                )
            })
            .expect("the signed attempt is reported");
        let chain = events
            .iter()
            .position(|event| matches!(event, RoundStepProgress::ChainOutcome(_)))
            .unwrap();
        assert!(signed < chain);
    }
    let [ChainSubmissionResult::Confirmed(confirmation)] = &chain_outcomes(&progress)[..] else {
        panic!("expected one confirmation")
    };
    assert_eq!(
        confirmation.source(),
        ChainSubmissionConfirmationSource::Hash
    );
    // The DCs land right after the final VAN, in slot order.
    assert_eq!(confirmation.final_van_position(), 5);
    assert_eq!(confirmation.vote_commitment_positions(), &[6, 7]);
    assert_eq!(round.db().load_van_position_u64(ROUND_ID, 0).unwrap(), 5);
    assert_eq!(
        round
            .db()
            .get_delegation_tx_hash(ROUND_ID, 0)
            .unwrap()
            .as_deref(),
        Some(HASH)
    );
    assert_eq!(round.stage(), ProxyBatchStage::Landed);
    assert_eq!(
        round.db().delegation_phase(ROUND_ID, 0).unwrap(),
        DelegationPhase::Confirmed
    );
    assert!(!round.executor.plan().unwrap().next_steps.contains(&STEP));
    assert!(!vote_recovery_stored(round.db()), "retired at landing");
    assert!(
        plans_cast_on_bundle_0(&round.executor),
        "landing lifts the hold: the remainder is cast from the successor VAN"
    );
}

#[tokio::test]
async fn an_expired_attempt_is_re_signed_with_no_new_proof_or_device_signature() {
    let round = round(FixtureAnchor::Registration);
    let proved = proofs(round.db());
    round.chain.expect("GET", "/v1/height", chain_height(1_000));
    round.chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(round.digest, "vote", 52),
    );
    round.chain.expect("GET", "/v1/height", chain_height(1_600));
    round
        .chain
        .expect("POST", "/proxy-delegation-batch", accepted(round.digest));
    round
        .chain
        .expect("GET", "/tx/", landed(&round.fixture, round.digest, 5));

    let outcome = round.step().await;

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    round.chain.assert_drained();
    assert_eq!(
        round.driver.signatures.load(Ordering::SeqCst),
        1,
        "the registration is signed once"
    );
    assert_eq!(proofs(round.db()), proved, "nothing is proved again");
    assert_eq!(round.expiry(), 2_100);
    let bodies = round.chain.post_bodies();
    assert_eq!(bodies[0]["expiry_height"], 1_500);
    assert_eq!(bodies[1]["expiry_height"], 2_100);
    assert_eq!(bodies[0]["registration"], bodies[1]["registration"]);
    assert_eq!(bodies[0]["dcs"][0]["proof"], bodies[1]["dcs"][0]["proof"]);
    assert_ne!(
        bodies[0]["dcs"][0]["vote_auth_sig"],
        bodies[1]["dcs"][0]["vote_auth_sig"]
    );
    assert_eq!(round.stage(), ProxyBatchStage::Landed);
}

#[tokio::test]
async fn a_new_attempt_after_the_vote_end_is_refused() {
    let mut round = round(FixtureAnchor::Chain);
    round.host.now_seconds = round.host.vote_end_time_seconds.unwrap();

    let failure = round.failing_step().await;

    assert_eq!(failure.kind, RoundStepFailureKind::VoteEnded);
    assert_eq!(round.chain.posts(), 0);
    assert_eq!(
        count(round.db(), "SELECT COUNT(*) FROM proxy_batch_attempts"),
        0
    );
}

/// A refused batch, paused or not, stays pending on the wire and is sent
/// again until it lands. That includes spent nullifiers the tree shows
/// nowhere. A paused batch that carries the registration stays recovering
/// between the steps. Which (codespace, code) pairs are "other" is the
/// protocol's classification, tested with it. The plan view reports the
/// refusal until the batch lands. Its DCs show as submitting while the round
/// runs, and as not counted once it closes.
#[tokio::test]
async fn a_refused_batch_stays_pending_and_is_sent_again() {
    use ProxyDelegationStage::{NotCounted, Submitting};
    for (code, kind, anchor) in [
        (
            51,
            ChainSubmissionDiagnosticKind::ProxyBatchPaused,
            FixtureAnchor::Registration,
        ),
        (
            5,
            ChainSubmissionDiagnosticKind::ChainRejected,
            FixtureAnchor::Chain,
        ),
        (
            2,
            ChainSubmissionDiagnosticKind::ChainRejected,
            FixtureAnchor::Chain,
        ),
    ] {
        let round = round(anchor);
        round.chain.expect("GET", "/v1/height", chain_height(1_000));
        round.chain.expect(
            "POST",
            "/proxy-delegation-batch",
            rejected(round.digest, "vote", code),
        );
        if code == 2 {
            expect_code_two_pass(&round.chain, 1_000, &[unrelated_leaf(1)]);
        }
        let progress = RecordingProgress::default();
        assert_eq!(
            round.step_recording(&progress).await.disposition,
            RoundStepDisposition::Pending,
            "{code}"
        );
        let outcomes = chain_outcomes(&progress);
        assert_eq!(diagnostic_kind(outcomes.last().unwrap()), kind, "{code}");

        let refused = job(&round);
        assert!(
            refused.broadcast_started && refused.refused_by_chain,
            "{code}"
        );
        assert_eq!(round.stage(), ProxyBatchStage::Refused);
        assert!(round.refused_in_view(), "{code}");
        assert!(round.executor.plan().unwrap().next_steps.contains(&STEP));
        if code == 51 {
            assert_eq!(
                row(round.db()),
                Some((
                    "recovering".to_string(),
                    Some("proxy_batch_paused".to_string())
                ))
            );
        }
        assert_eq!(
            delegation_stages(&round, ProxyRoundPhase::Active),
            [(17, 23, Submitting), (5, 17, Submitting)]
        );
        assert_eq!(
            delegation_stages(&round, ProxyRoundPhase::Closed),
            [(17, 23, NotCounted), (5, 17, NotCounted)]
        );

        expect_tree_pass(&round.chain, &[unrelated_leaf(1)]);
        round
            .chain
            .expect("POST", "/proxy-delegation-batch", accepted(round.digest));
        round
            .chain
            .expect("GET", "/tx/", landed(&round.fixture, round.digest, 9));
        assert_eq!(
            round.step().await.disposition,
            RoundStepDisposition::Advanced,
            "{code}"
        );
        round.chain.assert_drained();
        assert_eq!(round.chain.posts(), 2);
        assert_eq!(round.stage(), ProxyBatchStage::Landed);
        assert!(!round.refused_in_view(), "{code}");
        assert!(!job(&round).refused_by_chain);
    }
}

/// A refusal after an ambiguous attempt reads as refused too, so a host
/// keeps sending the batch again. The second step still runs a tree pass
/// before its POST.
#[tokio::test]
async fn a_refusal_after_an_ambiguous_attempt_reads_as_refused() {
    for code in [51, 2] {
        let round = round(FixtureAnchor::Chain);
        round.chain.expect("GET", "/v1/height", chain_height(1_000));
        round.chain.expect(
            "POST",
            "/proxy-delegation-batch",
            Err(ChainTransportError::possibly_dispatched("response lost")),
        );
        assert_eq!(
            round.step().await.disposition,
            RoundStepDisposition::Pending
        );
        assert_eq!(round.stage(), ProxyBatchStage::Dispatched, "{code}");

        expect_tree_pass(&round.chain, &[unrelated_leaf(1)]);
        round.chain.expect(
            "POST",
            "/proxy-delegation-batch",
            rejected(round.digest, "vote", code),
        );
        if code == 2 {
            expect_code_two_pass(&round.chain, 1_000, &[unrelated_leaf(1)]);
        }
        assert_eq!(
            round.step().await.disposition,
            RoundStepDisposition::Pending
        );
        round.chain.assert_drained();
        assert_eq!(round.stage(), ProxyBatchStage::Refused, "{code}");
        assert!(round.refused_in_view(), "{code}");
    }
}

#[tokio::test]
async fn a_lifted_registration_splits_the_batch_off_to_be_proved_again() {
    let round = round(FixtureAnchor::Registration);
    save_undispatched_vote(round.db());
    let registration = registration_van(round.db());
    round.chain.expect("GET", "/v1/height", chain_height(1_000));
    round.chain.expect(
        "POST",
        "/proxy-delegation-batch",
        rejected(round.digest, "vote", 2),
    );
    expect_code_two_pass(&round.chain, 1_000, &[unrelated_leaf(1), registration]);
    assert!(vote_recovery_stored(round.db()));

    let progress = RecordingProgress::default();
    let outcome = round.step_recording(&progress).await;

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    round.chain.assert_drained();
    assert_eq!(
        diagnostic_kind(chain_outcomes(&progress).last().unwrap()),
        ChainSubmissionDiagnosticKind::ProxyRegistrationLanded
    );
    assert!(!vote_recovery_stored(round.db()), "retired at split-off");
    assert_eq!(count(round.db(), "SELECT COUNT(*) FROM proxy_batches"), 0);
    assert_eq!(
        count(round.db(), "SELECT COUNT(*) FROM proxy_batch_attempts"),
        0
    );
    assert_eq!(round.db().load_van_position_u64(ROUND_ID, 0).unwrap(), 1);
    assert_eq!(
        round.db().delegation_phase(ROUND_ID, 0).unwrap(),
        DelegationPhase::Confirmed
    );
    assert_eq!(round.stage(), ProxyBatchStage::Planned);
    assert_eq!(
        round.executor.plan().unwrap().next_steps,
        vec![NextStep::ProxyDelegate { bundle_index: 0 }],
        "the same DCs are proved again against the chain anchor"
    );
}
