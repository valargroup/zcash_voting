use super::*;

/// One immediate acceptance, then a mix of acknowledgements, refusal and
/// uncertainty. The sixth helper must stay unused if the wave fails.
fn mixed_replies() -> Arc<MockTransport> {
    let transport = Arc::new(MockTransport::default());
    for (index, reply) in [
        (1, json_status("queued")),
        (2, json_status("queued")),
        (3, http_status(400)),
        (4, http_status(503)),
        (5, json_status("queued")),
    ] {
        transport.queue_post_after(
            &format!("{}/shielded-vote/v1/shares", helper(index)),
            Duration::from_secs((index as u64 - 1) * 2),
            reply,
        );
    }
    transport
}

async fn interrupt_after_first_copy(
    db: &VotingDb,
    transport: &Arc<MockTransport>,
    interrupt: impl FnOnce(),
) -> VotingError {
    let configured = helpers(6);
    let request = InitialShareSubmissionParams {
        target_count: 5,
        fallback_servers: &configured[5..],
        ..initial_submission(&configured[..5])
    };
    let client = client_with(transport.clone());
    let cancel = never_cancel();
    let intervene = async {
        // Virtual time between the first and second replies.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(transport.calls().len(), 5);
        let partial = only_share(db);
        assert_eq!(partial.sent_to_urls, vec![helper(1)]);
        assert_eq!(partial.attempting_urls, configured[1..5]);
        interrupt();
    };
    let (delivery, ()) = tokio::join!(
        submit_share_to_helpers(db, &client, &request, &cancel),
        intervene
    );
    assert_eq!(transport.call_count(&helper(6)), 0);
    delivery.unwrap_err()
}

#[tokio::test(start_paused = true)]
async fn late_replies_cannot_change_a_replacement_after_one_copy_is_saved() {
    let db = db_with_recoverable_vote();
    let transport = mixed_replies();
    let error = interrupt_after_first_copy(&db, &transport, || {
        // Keep overlapping reservations so even a late refusal could damage
        // the new generation if it were applied without checking identity.
        assert_eq!(
            db.conn()
                .execute(
                    "UPDATE share_delegations SET nullifier = ?1, sent_to_urls = '[]'
             WHERE proposal_id = 1 AND share_index = 0",
                    [vec![0xF2_u8; 32]],
                )
                .unwrap(),
            1
        );
    })
    .await;
    assert!(error.to_string().contains("committed share changed"));
    let replacement = only_share(&db);
    assert_eq!(replacement.nullifier, vec![0xF2; 32]);
    assert!(replacement.sent_to_urls.is_empty());
    assert!(replacement.ambiguous_urls.is_empty());
    assert_eq!(replacement.attempting_urls, helpers(5)[1..]);
}

#[tokio::test(start_paused = true)]
async fn failed_acceptance_write_keeps_only_its_own_interrupted_marker() {
    let db = db_with_recoverable_vote();
    let transport = mixed_replies();
    let error =
        interrupt_after_first_copy(&db, &transport, || {
            db.conn().execute_batch(
            "CREATE TRIGGER fail_second_copy BEFORE UPDATE OF sent_to_urls ON share_delegations
             WHEN instr(NEW.sent_to_urls, 'helper-2.example') > 0
             BEGIN SELECT RAISE(ABORT, 'second copy failed'); END;"
        ).unwrap();
        })
        .await;
    assert!(error.to_string().contains("second copy failed"));
    let stored = only_share(&db);
    assert_eq!(stored.sent_to_urls, vec![helper(1), helper(5)]);
    assert_eq!(stored.attempting_urls, vec![helper(2)]);
    assert_eq!(stored.ambiguous_urls, vec![helper(4)]);
    db.conn()
        .execute_batch("DROP TRIGGER fail_second_copy")
        .unwrap();

    let resumed = Arc::new(MockTransport::default());
    let configured = helpers(5);
    resumed.queue_post(
        &format!("{}/shielded-vote/v1/shares", helper(3)),
        json_status("queued"),
    );
    let request = InitialShareSubmissionParams {
        target_count: 5,
        ..initial_submission(&configured)
    };
    let report = submit_share_to_helpers(
        &db,
        &client_with(resumed.clone()),
        &request,
        &never_cancel(),
    )
    .await
    .unwrap();
    assert_eq!(resumed.calls().len(), 1);
    assert_eq!(resumed.call_count(&helper(3)), 1);
    assert_eq!(report.accepted_urls, vec![helper(1), helper(5), helper(3)]);
    assert_eq!(report.ambiguous_urls, vec![helper(4), helper(2)]);
}

#[tokio::test(start_paused = true)]
async fn multiple_write_failures_report_the_first_and_still_record_ambiguity() {
    let db = db_with_recoverable_vote();
    let transport = mixed_replies();
    let error = interrupt_after_first_copy(&db, &transport, || {
        db.conn().execute_batch(
            "CREATE TRIGGER fail_two_writes BEFORE UPDATE OF attempting_urls ON share_delegations
             BEGIN
               SELECT RAISE(ABORT, 'acceptance failed')
                 WHERE instr(NEW.sent_to_urls, 'helper-2.example') > 0;
               SELECT RAISE(ABORT, 'refusal failed')
                 WHERE instr(NEW.attempting_urls, 'helper-3.example') = 0;
             END;"
        ).unwrap();
    })
    .await;
    assert!(error.to_string().contains("acceptance failed"));
    let stored = only_share(&db);
    assert_eq!(stored.sent_to_urls, vec![helper(1), helper(5)]);
    assert_eq!(stored.attempting_urls, vec![helper(2), helper(3)]);
    assert_eq!(stored.ambiguous_urls, vec![helper(4)]);
}
