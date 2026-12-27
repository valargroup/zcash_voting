use super::*;

const MISSING: &str =
    r#"{"status":"error","error":"invalid vote commitment: no leaf at position 1"}"#;

fn absent() -> Reply {
    Ok(HelperResponse::json(
        400,
        format!("{MISSING}\n").into_bytes(),
    ))
}

#[tokio::test(start_paused = true)]
async fn lagging_helper_can_accept_after_applying_the_block() {
    let transport = Arc::new(MockTransport::default());
    let url = post_url();
    transport.queue_post(&url, absent());
    transport.queue_post(&url, absent());
    transport.queue_post(&url, json_status("queued"));
    let start = tokio::time::Instant::now();
    let result = client_with(transport.clone())
        .submit_share(helper(), &valid_share_json(), 10, &never_cancel())
        .await
        .unwrap();
    assert_eq!(result, ShareSubmissionStatus::Queued);
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    assert_eq!(transport.call_count(&url), 3);
}

#[tokio::test(start_paused = true)]
async fn missing_leaf_is_bounded_and_recovery_stays_single_attempt() {
    for recovery in [false, true] {
        let transport = Arc::new(MockTransport::default());
        let url = post_url();
        for _ in 0..3 {
            transport.queue_post(&url, absent());
        }
        let client = client_with(transport.clone());
        let result = if recovery {
            client
                .resubmit_share(helper(), &valid_share_json(), 10, &never_cancel())
                .await
        } else {
            client
                .submit_share(helper(), &valid_share_json(), 10, &never_cancel())
                .await
        };
        assert!(matches!(result, Err(HelperError::Status { status: 400 })));
        assert_eq!(transport.call_count(&url), if recovery { 1 } else { 3 });
    }
}

#[tokio::test(start_paused = true)]
async fn missing_leaf_never_extends_the_delivery_deadline() {
    let transport = Arc::new(MockTransport::default());
    let url = post_url();
    transport.queue_post(&url, absent());
    let start = tokio::time::Instant::now();
    let error = client_with(transport.clone())
        .submit_share_with_timeout(
            helper(),
            &valid_share_json(),
            10,
            &never_cancel(),
            Duration::from_secs(30),
            Some(start + Duration::from_millis(1500)),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, HelperError::Status { status: 400 }));
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(transport.call_count(&url), 1);
}

#[tokio::test(start_paused = true)]
async fn ambiguous_retry_stops_further_posts() {
    let transport = Arc::new(MockTransport::default());
    let url = post_url();
    transport.queue_post(&url, absent());
    transport.queue_post(&url, http_status(503));
    let error = client_with(transport.clone())
        .submit_share(helper(), &valid_share_json(), 10, &never_cancel())
        .await
        .unwrap_err();
    assert!(error.is_ambiguous());
    assert_eq!(transport.call_count(&url), 2);
}

#[tokio::test(start_paused = true)]
async fn near_matches_are_never_retried() {
    for body in [
        MISSING.replace("position 1", "position 11"),
        MISSING.replace("no leaf", "hash mismatch"),
        MISSING.replace("position 1", "position 01"),
        MISSING.replace("position 1", "position 1 extra"),
        MISSING.replace("\"error\",", "\"queued\","),
        MISSING.replace('}', ",\"other\":1}"),
        MISSING.replace('}', ",\"status\":\"error\"}"),
        format!("{MISSING}{{}}"),
        "bad json".into(),
    ] {
        let transport = Arc::new(MockTransport::default());
        let url = post_url();
        transport.queue_post(&url, Ok(HelperResponse::json(400, body.into_bytes())));
        let result = client_with(transport.clone())
            .submit_share(helper(), &valid_share_json(), 10, &never_cancel())
            .await;
        assert!(matches!(result, Err(HelperError::Status { status: 400 })));
        assert_eq!(transport.call_count(&url), 1);
    }
}

#[test]
fn only_a_bounded_json_bad_request_for_the_same_position_matches() {
    for response in [
        HelperResponse::json(500, MISSING.as_bytes().to_vec()),
        HelperResponse::new(400, MISSING.as_bytes().to_vec(), None),
        HelperResponse::new(400, MISSING.as_bytes().to_vec(), Some("text/plain".into())),
        HelperResponse::json(
            400,
            format!("{MISSING}{}", " ".repeat(MAX_HELPER_RESPONSE_BYTES)).into_bytes(),
        ),
    ] {
        assert!(!missing_commitment(&response, 1));
    }
    assert!(missing_commitment(
        &HelperResponse::json(
            400,
            MISSING.replace("position 1", "position 0").into_bytes()
        ),
        0
    ));
}

#[tokio::test(start_paused = true)]
async fn disabled_retries_and_cancellation_prevent_another_post() {
    for disabled in [true, false] {
        let transport = Arc::new(MockTransport::default());
        let url = post_url();
        transport.queue_post(&url, absent());
        let mut config = HelperClientConfig::default();
        if disabled {
            config = config.without_retries();
        }
        let client = HelperClient::with_config(transport.clone(), HelperHealth::default(), config);
        let cancel = || !disabled && transport.call_count(&url) > 0;
        let result = client
            .submit_share(helper(), &valid_share_json(), 10, &cancel)
            .await;
        if disabled {
            assert!(matches!(result, Err(HelperError::Status { status: 400 })));
        } else {
            assert!(matches!(result, Err(HelperError::Cancelled)));
        }
        assert_eq!(transport.call_count(&url), 1);
    }
}
