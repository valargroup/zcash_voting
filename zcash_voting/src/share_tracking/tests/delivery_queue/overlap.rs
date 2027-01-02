//! Exercise driver admission with real confirmed votes and delayed helper replies.
use super::super::observability::{complete_recovery, store_recovery, DeliveryHost};
use super::{fixtures::*, *};
use crate::{
    ChainSubmissionControl, RoundDriveEvent, RoundDrivePolicy, RoundDriver, RoundQuiescence,
};
use std::sync::atomic::AtomicUsize;

fn seed(db: &VotingDb) {
    seed_bundles(db, 5, 5);
}

/// Stores `bundles` submitted votes. The first `confirmed` are on chain and
/// only owe their shares. The rest still wait for the chain to confirm them.
fn seed_bundles(db: &VotingDb, bundles: u32, confirmed: u32) {
    db.set_wallet_id(WALLET_ID);
    let notes = (0..bundles as usize * crate::governance::BUNDLE_NOTE_SLOTS)
        .map(|index| {
            let mut entry = note(index as u64);
            entry.nullifier[0] = index as u8;
            entry.commitment[0] = index as u8;
            entry
        })
        .collect::<Vec<_>>();
    seed_round_with_notes(db, &notes);
    for bundle in 0..bundles {
        db.store_delegation_tx_hash(ROUND_ID, bundle, &hex::encode([bundle as u8 + 1; 32]))
            .unwrap();
        db.store_van_position(ROUND_ID, bundle, bundle + 7).unwrap();
        let mut vote = complete_recovery(1);
        vote.bundle_index = bundle;
        vote.vc_tree_position = bundle.into();
        vote.vote_commitment = field_bytes(bundle as u8 + 30);
        vote.shares_hash = field_bytes(bundle as u8 + 40);
        store_recovery(db, &vote, bundle < confirmed);
        db.record_vote_submission(ROUND_ID, bundle, 1, &hex::encode([bundle as u8 + 10; 32]))
            .unwrap();
    }
}

fn chain_config() -> crate::ChainSubmissionClientConfig {
    crate::ChainSubmissionClientConfig::for_network(
        crate::Network::Testnet,
        vec!["https://chain.invalid".into()],
    )
}

fn binding() -> crate::RoundBinding {
    crate::RoundBinding {
        round_id: ROUND_ID.into(),
        network: crate::Network::Testnet,
        proposals: vec![crate::ProposalRosterEntry {
            proposal_id: 1,
            num_options: 3,
        }],
        hotkey_secret: None,
    }
}

fn executor(
    db: Arc<VotingDb>,
    transport: Arc<ScriptedTransport>,
) -> crate::RoundExecutor<crate::HyperTransport> {
    crate::RoundExecutor::new(
        db,
        chain_config(),
        HelperClient::new(transport, HelperHealth::default()),
    )
    .unwrap()
    .with_binding(binding())
    .unwrap()
}

/// How long the slow chain takes to answer one request.
const CHAIN_REPLY: Duration = Duration::from_secs(5);

/// A vote chain that answers every request late and with "not found", so a
/// step reconciling a submitted vote stays in its chain work until it gives up.
#[derive(Default)]
struct SlowChain {
    requests: AtomicUsize,
}

impl SlowChain {
    async fn reply(&self) -> Result<crate::ChainHttpResponse, crate::ChainTransportError> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(CHAIN_REPLY).await;
        Ok(crate::ChainHttpResponse::json(
            404,
            br#"{"error":"tx not found"}"#.to_vec(),
        ))
    }
}

impl crate::ChainTransport for Arc<SlowChain> {
    fn chain_get<'a>(
        &'a self,
        _request: crate::ChainHttpRequest,
    ) -> crate::ChainTransportFuture<'a> {
        Box::pin(self.reply())
    }

    fn chain_post_json<'a>(
        &'a self,
        _request: crate::ChainHttpRequest,
        _json: Vec<u8>,
    ) -> crate::ChainTransportFuture<'a> {
        Box::pin(self.reply())
    }
}

/// The bundle a step belongs to. Every step names one.
fn bundle_of(step: &crate::session::NextStep) -> u32 {
    use crate::session::NextStep::*;
    match step {
        Delegate { bundle_index }
        | AdvanceDelegation { bundle_index }
        | AdvanceImportedDelegation { bundle_index }
        | CastVote { bundle_index, .. }
        | AdvanceVote { bundle_index, .. }
        | AdvanceVoteBatch { bundle_index, .. }
        | SubmitShares { bundle_index, .. }
        | ConfirmShare { bundle_index, .. } => *bundle_index,
    }
}

fn policy() -> RoundDrivePolicy {
    RoundDrivePolicy {
        max_bundle_concurrency: 2.try_into().unwrap(),
        ..Default::default()
    }
}

#[tokio::test(start_paused = true)]
async fn parallel_runs_bound_replacements_while_serial_runs_wait_for_delivery() {
    for (limit, isolation, expected) in [
        (2, crate::FailureIsolation::SkipBundle, 4),
        (1, crate::FailureIsolation::SkipBundle, 1),
        (2, crate::FailureIsolation::StopRound, 1),
    ] {
        let db = Arc::new(VotingDb::open_in_memory().unwrap());
        seed(&db);
        let transport = ScriptedTransport::new(|_| ReplyPlan {
            delay: Duration::from_millis(50),
            ..Default::default()
        });
        let executor = executor(db, transport.clone());
        let driver = RoundDriver::new(&executor).with_policy(RoundDrivePolicy {
            max_bundle_concurrency: limit.try_into().unwrap(),
            failure_isolation: isolation,
            ..policy()
        });
        let selected = Mutex::new(Vec::new());
        let events = crate::RoundDriveReporterBridge::new(|event| {
            if let RoundDriveEvent::StepSelected { step } = event {
                selected
                    .lock()
                    .unwrap()
                    .push((step, transport.completed.lock().unwrap().len()));
            }
        });
        let report = driver
            .run(&DeliveryHost, &ChainSubmissionControl::new(1), &events)
            .await;
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let selected = selected.into_inner().unwrap();
        assert_eq!(
            selected.iter().take_while(|(_, posts)| *posts == 0).count(),
            expected,
            "{selected:?}"
        );
        assert_eq!(transport.count(), 5 * SHARE_COUNT);
    }
}

#[tokio::test(start_paused = true)]
async fn failed_delivery_isolates_only_its_bundle_while_replacements_finish() {
    let db = Arc::new(VotingDb::open_in_memory().unwrap());
    seed(&db);
    let transport = ScriptedTransport::new(|wire| ReplyPlan {
        status: if wire.vc_tree_position == 1 && wire.share_index == 1 {
            400
        } else {
            200
        },
        delay: Duration::from_millis(10),
        ..Default::default()
    });
    let executor = executor(db.clone(), transport);
    let report = RoundDriver::new(&executor)
        .with_policy(policy())
        .run(
            &DeliveryHost,
            &ChainSubmissionControl::new(1),
            &crate::NoopRoundDriveReporter::default(),
        )
        .await;
    assert_eq!(report.skipped_bundles, vec![1], "{:?}", report.failures);
    assert_eq!(report.failures.len(), 1);
    let saved = share::list(&db, ROUND_ID).unwrap();
    assert_eq!(
        saved
            .iter()
            .filter(|s| s.bundle_index != 1 && !s.sent_to_urls.is_empty())
            .count(),
        4 * SHARE_COUNT
    );
}

#[tokio::test(start_paused = true)]
async fn cancellation_during_overlap_drains_started_steps_and_stops_admission() {
    let db = Arc::new(VotingDb::open_in_memory().unwrap());
    seed(&db);
    let transport = ScriptedTransport::new(|wire| ReplyPlan {
        delay: Duration::from_millis(if wire.vc_tree_position == 0 { 10 } else { 500 }),
        ..Default::default()
    });
    let executor = executor(db, transport.clone());
    let control = ChainSubmissionControl::new(1);
    let selections = Mutex::new(Vec::new());
    let events = crate::RoundDriveReporterBridge::new(|event| match event {
        RoundDriveEvent::StepSelected { step } => selections.lock().unwrap().push(step),
        RoundDriveEvent::StepFinished { .. } => control.cancel(),
        _ => {}
    });
    let report = RoundDriver::new(&executor)
        .with_policy(policy())
        .run(&DeliveryHost, &control, &events)
        .await;
    assert!(
        matches!(report.quiescence, RoundQuiescence::Cancelled),
        "{report:?}"
    );
    assert_eq!(selections.into_inner().unwrap().len(), 4);
    assert_eq!(transport.active.load(Ordering::SeqCst), 0);
    assert!(!report.share_deliveries.is_empty());
    assert!(transport
        .started
        .lock()
        .unwrap()
        .iter()
        .all(|wire| wire.vc_tree_position < 4));
}

#[tokio::test(start_paused = true)]
async fn reopened_round_delivers_only_the_bundles_outside_the_dispatch_budget() {
    let sidecar = Sidecar::new();
    let first = ScriptedTransport::new(|_| ReplyPlan::default());
    {
        let db = Arc::new(VotingDb::open_path(&sidecar.0).unwrap());
        seed(&db);
        let executor = executor(db, first.clone());
        let report = RoundDriver::new(&executor)
            .with_policy(RoundDrivePolicy {
                max_dispatches: 3,
                ..policy()
            })
            .run(
                &DeliveryHost,
                &ChainSubmissionControl::new(1),
                &crate::NoopRoundDriveReporter::default(),
            )
            .await;
        assert!(
            matches!(
                report.quiescence,
                RoundQuiescence::PassBudgetExhausted { .. }
            ),
            "{report:?}"
        );
        assert_eq!(first.count(), 3 * SHARE_COUNT);
    }
    let db = Arc::new(VotingDb::open_path(&sidecar.0).unwrap());
    db.set_wallet_id(WALLET_ID);
    let resumed = ScriptedTransport::new(|_| ReplyPlan::default());
    let executor = executor(db.clone(), resumed.clone());
    let report = RoundDriver::new(&executor)
        .with_policy(policy())
        .run(
            &DeliveryHost,
            &ChainSubmissionControl::new(2),
            &crate::NoopRoundDriveReporter::default(),
        )
        .await;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(resumed.count(), 2 * SHARE_COUNT);
    let mut sent = std::collections::BTreeSet::new();
    for helper in [first, resumed] {
        for wire in helper.started.lock().unwrap().iter() {
            assert!(sent.insert((wire.vc_tree_position, wire.share_index)));
        }
    }
    assert_eq!(share::list(&db, ROUND_ID).unwrap().len(), 5 * SHARE_COUNT);
}

#[tokio::test(start_paused = true)]
async fn chain_work_stays_within_the_limit_beside_overlapped_deliveries() {
    // Bundles 0 and 1 are confirmed and only deliver shares. Bundles 2 to 5
    // still reconcile their submitted votes with a chain that answers late, so
    // two of them wait for a slot for as long as the first two are running.
    const DELIVERING: u32 = 2;
    const LIMIT: usize = 2;
    let db = Arc::new(VotingDb::open_in_memory().unwrap());
    seed_bundles(&db, 6, DELIVERING);
    let helpers = ScriptedTransport::new(|_| ReplyPlan {
        delay: Duration::from_millis(50),
        ..Default::default()
    });
    let chain = Arc::new(SlowChain::default());
    let executor = crate::RoundExecutor::with_transport(
        db,
        chain.clone(),
        chain_config(),
        HelperClient::new(helpers.clone(), HelperHealth::default()),
    )
    .unwrap()
    .with_binding(binding())
    .unwrap();

    // Live steps by bundle, with the most seen at once in total and in chain work.
    let live = Mutex::new(std::collections::BTreeSet::new());
    let peaks = Mutex::new((0, 0));
    // How many chain steps were running each time a delivery finished.
    let chain_steps_at_delivery_end = Mutex::new(Vec::new());
    let events = crate::RoundDriveReporterBridge::new(|event| {
        let (step, started) = match event {
            RoundDriveEvent::StepSelected { step } => (step, true),
            RoundDriveEvent::StepFinished { step, .. }
            | RoundDriveEvent::StepFailed { step, .. } => (step, false),
            _ => return,
        };
        let bundle = bundle_of(&step);
        let mut live = live.lock().unwrap();
        if started {
            assert!(live.insert(bundle), "one live step per bundle: {step:?}");
        } else {
            live.remove(&bundle);
        }
        let chain_steps = live.iter().filter(|bundle| **bundle >= DELIVERING).count();
        if !started && bundle < DELIVERING {
            chain_steps_at_delivery_end
                .lock()
                .unwrap()
                .push(chain_steps);
        }
        let mut peaks = peaks.lock().unwrap();
        peaks.0 = peaks.0.max(live.len());
        peaks.1 = peaks.1.max(chain_steps);
    });
    let report = RoundDriver::new(&executor)
        .with_policy(RoundDrivePolicy {
            max_bundle_concurrency: LIMIT.try_into().unwrap(),
            ..Default::default()
        })
        .run(&DeliveryHost, &ChainSubmissionControl::new(1), &events)
        .await;

    let (most_live, most_chain_steps) = peaks.into_inner().unwrap();
    assert_eq!(
        most_live,
        2 * LIMIT,
        "both deliveries overlapped two chain steps: {report:?}"
    );
    assert_eq!(
        most_chain_steps, LIMIT,
        "chain work never exceeds the configured limit: {report:?}"
    );
    // The chain steps outlive both deliveries. The slots the deliveries
    // lent must close with them instead of admitting a waiting chain step.
    assert_eq!(
        chain_steps_at_delivery_end.into_inner().unwrap(),
        vec![LIMIT; DELIVERING as usize]
    );
    assert_eq!(helpers.count(), DELIVERING as usize * SHARE_COUNT);
    assert!(
        chain.requests.load(Ordering::SeqCst) >= LIMIT,
        "the reconciling steps reached the chain"
    );
}
