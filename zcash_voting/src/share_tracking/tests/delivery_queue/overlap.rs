//! Exercise driver admission with real confirmed votes and delayed helper replies.
use super::super::observability::{complete_recovery, store_recovery, DeliveryHost};
use super::{fixtures::*, *};
use crate::{
    ChainSubmissionControl, RoundDriveEvent, RoundDrivePolicy, RoundDriver, RoundQuiescence,
};

fn seed(db: &VotingDb) {
    db.set_wallet_id(WALLET_ID);
    let notes = (0..5 * crate::governance::BUNDLE_NOTE_SLOTS)
        .map(|index| {
            let mut entry = note(index as u64);
            entry.nullifier[0] = index as u8;
            entry.commitment[0] = index as u8;
            entry
        })
        .collect::<Vec<_>>();
    seed_round_with_notes(db, &notes);
    for bundle in 0..5 {
        db.store_delegation_tx_hash(ROUND_ID, bundle, &hex::encode([bundle as u8 + 1; 32]))
            .unwrap();
        db.store_van_position(ROUND_ID, bundle, bundle + 7).unwrap();
        let mut vote = complete_recovery(1);
        vote.bundle_index = bundle;
        vote.vc_tree_position = bundle.into();
        vote.vote_commitment = field_bytes(bundle as u8 + 30);
        vote.shares_hash = field_bytes(bundle as u8 + 40);
        store_recovery(db, &vote, true);
        db.record_vote_submission(ROUND_ID, bundle, 1, &hex::encode([bundle as u8 + 10; 32]))
            .unwrap();
    }
}

fn executor(
    db: Arc<VotingDb>,
    transport: Arc<ScriptedTransport>,
) -> crate::RoundExecutor<crate::HyperTransport> {
    crate::RoundExecutor::new(
        db,
        crate::ChainSubmissionClientConfig::for_network(
            crate::Network::Testnet,
            vec!["https://chain.invalid".into()],
        ),
        HelperClient::new(transport, HelperHealth::default()),
    )
    .unwrap()
    .with_binding(crate::RoundBinding {
        round_id: ROUND_ID.into(),
        network: crate::Network::Testnet,
        proposals: vec![crate::ProposalRosterEntry {
            proposal_id: 1,
            num_options: 3,
        }],
        hotkey_secret: None,
    })
    .unwrap()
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
