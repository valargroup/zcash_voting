//! contracts-v1 §0: every rejection is classified on (codespace, code), and a
//! deployed endpoint that omits the codespace is still read as before. The
//! request tests check that every submission and lookup asks for it.

use super::*;

/// A deployed endpoint's answer that honors the header carries a codespace
/// beside its exact fields, and its rejection is classified on the pair:
/// only `vote` 2 is a spent nullifier, so the SDK's own code 2 is not. One
/// that omits it is keyed on the code alone, as before.
#[tokio::test]
async fn a_legacy_answer_classifies_on_its_codespace_when_it_has_one() {
    for (body, kind) in [
        (
            r#"{"code":2,"codespace":"vote","log":"spent"}"#,
            ChainRejectionKind::NullifierAlreadySpent,
        ),
        (
            r#"{"code":2,"codespace":"sdk","log":"tx parse error"}"#,
            ChainRejectionKind::Other,
        ),
        (
            r#"{"code":7,"codespace":"vote","log":"round closed"}"#,
            ChainRejectionKind::Other,
        ),
        (
            r#"{"code":2,"log":"spent"}"#,
            ChainRejectionKind::NullifierAlreadySpent,
        ),
    ] {
        let transport = Arc::new(ScriptedTransport::default());
        transport.queue(Ok(json(422, body)));
        let client = protocol_client(transport, Network::Testnet, &["https://vote.example"]);

        let outcome = client.submit_vote(0, &vote()).await;

        let PostAttemptOutcome::Rejected {
            kind: classified, ..
        } = outcome
        else {
            panic!("{body}: {outcome:?}");
        };
        assert_eq!(classified, kind, "{body}");
    }

    let transport = Arc::new(ScriptedTransport::default());
    transport.queue(Ok(json(
        200,
        format!(r#"{{"tx_hash":"{HASH}","code":0,"codespace":"","log":""}}"#),
    )));
    let client = protocol_client(transport, Network::Testnet, &["https://vote.example"]);
    assert!(matches!(
        client.submit_delegation(0, &delegation()).await,
        PostAttemptOutcome::Accepted(_)
    ));
}
