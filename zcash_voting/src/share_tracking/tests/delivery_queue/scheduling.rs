use super::{fixtures::*, *};
use tokio::sync::Semaphore;

#[tokio::test(start_paused = true)]
async fn slow_successful_fanout_keeps_queued_shares_outside_the_deadline() {
    // Twenty-five five-target shares fit the budget, so sixty-four shares need
    // three 25-second waves: longer than the 60-second delivery deadline.
    let fixture = Fixture::with_helpers(4, 20);
    let transport = ScriptedTransport::new(|_| ReplyPlan {
        delay: Duration::from_secs(25),
        ..Default::default()
    });
    let reports = fixture.deliver(transport.clone(), &uncancelled).await;
    for report in reports {
        let report = report.unwrap();
        assert!(report.pending_share_indices.is_empty());
        assert_eq!(report.deliveries.len(), SHARE_COUNT);
        for delivery in report.deliveries {
            assert_eq!(delivery.submission.accepted_urls.len(), 5);
            assert!(delivery.submission.ambiguous_urls.is_empty());
        }
    }
    assert_eq!(transport.count(), 320);
    let persisted = share::list(&fixture.db, ROUND_ID).unwrap();
    assert_eq!(persisted.len(), 64);
    assert!(persisted.iter().all(|share| share.sent_to_urls.len() == 5
        && share.ambiguous_urls.is_empty()
        && share.attempting_urls.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn completed_slots_refill_across_four_proposals_without_a_barrier() {
    let fixture = Fixture::new(4);
    let gate = Arc::new(Semaphore::new(0));
    let slow = Arc::new(Semaphore::new(0));
    let transport = ScriptedTransport::new({
        let gate = gate.clone();
        let slow = slow.clone();
        move |wire| ReplyPlan {
            gate: Some(if wire.proposal_id == 1 && wire.share_index == 0 {
                slow.clone()
            } else {
                gate.clone()
            }),
            ..Default::default()
        }
    });
    let observe = async {
        transport.wait_for(50).await;
        assert_eq!(transport.active.load(Ordering::SeqCst), 50);
        for admitted in 50 + 1..=SHARE_COUNT * 4 {
            gate.add_permits(1);
            transport.wait_for(admitted).await;
            assert_eq!(transport.count(), admitted);
            assert!(!transport.completed.lock().unwrap().contains(&(1, 0)));
            assert!(transport.peak.load(Ordering::SeqCst) <= 50);
        }
        gate.add_permits(50);
        slow.add_permits(1);
    };
    let (reports, ()) = tokio::join!(fixture.deliver(transport.clone(), &uncancelled), observe);
    assert_complete(reports, 4);
    assert_eq!(transport.count(), SHARE_COUNT * 4);
    assert_eq!(transport.active.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn batch_and_singleton_calls_share_the_process_wide_fifty_slots() {
    let batch = Fixture::new(4);
    let singleton = Fixture::new(1);
    let gate = Arc::new(Semaphore::new(0));
    let transport = ScriptedTransport::new({
        let gate = gate.clone();
        move |_| ReplyPlan {
            gate: Some(gate.clone()),
            ..Default::default()
        }
    });
    let client = HelperClient::new(transport.clone(), HelperHealth::default());
    let run_singleton = async {
        transport.wait_for(50).await;
        singleton.votes[0]
            .submit_prepared_shares(
                &singleton.db,
                &client,
                ShareDeliverySubmissionParams {
                    configured_server_urls: &singleton.configured,
                    now_seconds: SUBMIT_AT,
                },
                &uncancelled,
            )
            .await
            .unwrap()
    };
    let observe = async {
        transport.wait_for(50).await;
        // Give the independent caller time to queue its permits while the
        // first batch still owns every slot.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(transport.count(), 50);
        gate.add_permits(1);
        transport.wait_for(51).await;
        assert_eq!(transport.count(), 51);
        gate.add_permits(5 * SHARE_COUNT);
    };
    let (batch_reports, single_report, ()) = tokio::join!(
        batch.deliver(transport.clone(), &uncancelled),
        run_singleton,
        observe,
    );
    assert_complete(batch_reports, 4);
    assert_complete(vec![Ok(single_report)], 1);
    assert_eq!(transport.peak.load(Ordering::SeqCst), 50);
}

#[tokio::test(start_paused = true)]
async fn thirty_seven_proposals_finish_faster_with_identical_durable_results() {
    async fn measure(
        sequential: bool,
    ) -> (
        Duration,
        Vec<ShareBatchDeliveryReport>,
        Vec<(u32, u32, Vec<String>, u64)>,
        usize,
    ) {
        let fixture = Fixture::new(37);
        let transport = ScriptedTransport::new(|wire| ReplyPlan {
            delay: if wire.share_index == 0 {
                Duration::from_secs(2)
            } else {
                Duration::from_millis(100)
            },
            ..Default::default()
        });
        let start = tokio::time::Instant::now();
        let reports = if sequential {
            let client = HelperClient::new(transport.clone(), HelperHealth::default());
            let mut reports = Vec::new();
            for vote in &fixture.votes {
                reports.push(
                    vote.submit_prepared_shares(
                        &fixture.db,
                        &client,
                        ShareDeliverySubmissionParams {
                            configured_server_urls: &fixture.configured,
                            now_seconds: SUBMIT_AT,
                        },
                        &uncancelled,
                    )
                    .await
                    .unwrap(),
                );
            }
            reports
        } else {
            fixture
                .deliver(transport.clone(), &uncancelled)
                .await
                .into_iter()
                .map(Result::unwrap)
                .collect()
        };
        let elapsed = start.elapsed();
        let durable = share::list(&fixture.db, ROUND_ID)
            .unwrap()
            .into_iter()
            .map(|share| {
                (
                    share.proposal_id,
                    share.share_index,
                    share.sent_to_urls,
                    share.submit_at,
                )
            })
            .collect();
        (
            elapsed,
            reports,
            durable,
            transport.peak.load(Ordering::SeqCst),
        )
    }
    let (sequential, old_reports, old_durable, old_peak) = measure(true).await;
    let (queued, reports, durable, peak) = measure(false).await;
    assert_eq!(reports, old_reports);
    assert_eq!(durable, old_durable);
    assert_eq!(old_peak, 16);
    assert_eq!(peak, 50);
    assert!(
        queued < sequential / 2,
        "queued {queued:?}, sequential {sequential:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn helper_fanout_bounds_admitted_workflows() {
    for (helpers, admitted, peak_posts, target) in
        [(2, 50, 50, 1), (8, 32, 128, 4), (20, 25, 125, 5)]
    {
        let proposals = if helpers == 2 { 4 } else { 2 };
        let placements = proposals as usize * SHARE_COUNT * target;
        let fixture = Fixture::with_helpers(proposals, helpers);
        let gate = Arc::new(Semaphore::new(0));
        let transport = ScriptedTransport::new({
            let gate = gate.clone();
            let db = fixture.db.clone();
            move |wire| {
                let rows = share::list(&db, ROUND_ID).unwrap();
                let row = rows
                    .iter()
                    .find(|row| {
                        row.proposal_id == wire.proposal_id && row.share_index == wire.share_index
                    })
                    .unwrap();
                assert!(
                    !row.attempting_urls.is_empty(),
                    "POST follows durable reservation"
                );
                ReplyPlan {
                    gate: Some(gate.clone()),
                    ..Default::default()
                }
            }
        });
        let observe = async {
            transport.wait_for(peak_posts).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(transport.count(), peak_posts);
            assert_eq!(transport.active.load(Ordering::SeqCst), peak_posts);
            // Excess shares wait before durable preparation and their deadline.
            assert_eq!(share::list(&fixture.db, ROUND_ID).unwrap().len(), admitted);
            gate.add_permits(placements);
        };
        let (reports, ()) = tokio::join!(fixture.deliver(transport.clone(), &uncancelled), observe);
        assert_eq!(reports.len(), proposals as usize);
        for report in reports {
            let report = report.unwrap();
            assert!(report.pending_share_indices.is_empty());
            assert_eq!(report.deliveries.len(), SHARE_COUNT);
            for delivery in report.deliveries {
                assert_eq!(delivery.submission.target_count, target);
                assert_eq!(delivery.submission.accepted_urls.len(), target);
                assert!(delivery.submission.ambiguous_urls.is_empty());
            }
        }
        assert_eq!(transport.count(), placements);
        assert_eq!(transport.peak.load(Ordering::SeqCst), peak_posts);
        assert_eq!(transport.active.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn full_ballot_delivers_592_shares_with_bounded_admission() {
    let fixture = Fixture::with_helpers(37, 2);
    let transport = ScriptedTransport::new(|_| ReplyPlan {
        delay: Duration::from_millis(1),
        ..Default::default()
    });
    let started = std::time::Instant::now();
    let reports = fixture.deliver(transport.clone(), &uncancelled).await;
    eprintln!("37-proposal helper delivery: {:?}", started.elapsed());
    assert_complete(reports, 37);
    assert_eq!(transport.count(), 592);
    assert!(transport.peak.load(Ordering::SeqCst) <= 50);
    assert_eq!(transport.active.load(Ordering::SeqCst), 0);
    let persisted = share::list(&fixture.db, ROUND_ID).unwrap();
    assert_eq!(persisted.len(), 592);
    assert!(persisted.iter().all(|share| share.sent_to_urls.len() == 1
        && share.ambiguous_urls.is_empty()
        && share.attempting_urls.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn saved_acceptances_admit_another_share_while_siblings_are_pending() {
    let fixture = Fixture::with_helpers(2, 20);
    let gate = Arc::new(Semaphore::new(0));
    let transport = ScriptedTransport::new({
        let gate = gate.clone();
        move |_| ReplyPlan {
            gate: Some(gate.clone()),
            ..Default::default()
        }
    });
    let observe = async {
        transport.wait_for(125).await;
        // Three POST slots are unused. Two saved copies make room for a
        // five-target share even though no previous share has finished.
        gate.add_permits(2);
        transport.wait_for(130).await;
        let rows = share::list(&fixture.db, ROUND_ID).unwrap();
        assert_eq!(rows.len(), 26);
        assert_eq!(rows.iter().map(|r| r.sent_to_urls.len()).sum::<usize>(), 2);
        assert_eq!(
            rows.iter().map(|r| r.attempting_urls.len()).sum::<usize>(),
            128
        );
        gate.add_permits(160);
    };
    let (reports, ()) = tokio::join!(fixture.deliver(transport.clone(), &uncancelled), observe);
    assert_complete(reports, 2);
    assert_eq!(transport.count(), 160);
    assert_eq!(transport.peak.load(Ordering::SeqCst), 128);
}

#[tokio::test(start_paused = true)]
async fn rejected_target_keeps_room_for_a_slow_replacement() {
    let fixture = Fixture::with_helpers(4, 20);
    let seen = Mutex::new(HashMap::new());
    let transport = ScriptedTransport::new(move |wire| {
        let mut seen = seen.lock().unwrap();
        let ordinal = seen
            .entry((wire.proposal_id, wire.share_index))
            .or_insert(0);
        *ordinal += 1;
        ReplyPlan {
            status: if *ordinal == 5 { 400 } else { 200 },
            delay: Duration::from_secs(29),
            ..Default::default()
        }
    });
    let reports = fixture.deliver(transport.clone(), &uncancelled).await;
    assert_complete(reports, 4);
    assert_eq!(transport.count(), 384);
    assert!(transport.peak.load(Ordering::SeqCst) <= 128);
    let rows = share::list(&fixture.db, ROUND_ID).unwrap();
    assert_eq!(rows.len(), 64);
    assert!(rows.iter().all(|row| row.sent_to_urls.len() == 5
        && row.ambiguous_urls.is_empty()
        && row.attempting_urls.is_empty()));
}
