use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

use super::fixtures::{open, save, unproved, TestFolder, Voter, CHAIN_ID};
use crate::{
    bonsai::{
        kept_transaction::keep_transaction, BonsaiDelegationClient, BonsaiDelegationError,
        DelegationProgress, DelegationTransaction, SendReply,
    },
    chain_submission::{
        ChainHttpRequest, ChainHttpResponse, ChainSubmissionClientConfig, ChainSubmissionControl,
        ChainSubmissionFailureKind, ChainSubmissionResult, ChainTransport, ChainTransportError,
        ChainTransportFuture,
    },
    storage::VotingDb,
    types::Network,
};

pub(super) type Reply = Result<ChainHttpResponse, ChainTransportError>;

/// Servers that answer from a script and record what they were asked.
#[derive(Default)]
pub(super) struct Servers {
    die_at: Option<usize>,
    replies: Mutex<VecDeque<Reply>>,
    lookups: Mutex<Vec<String>>,
    pub(super) posts: Mutex<Vec<(String, serde_json::Value)>>,
}

impl Servers {
    /// Kills this process when the numbered request arrives.
    pub(super) fn dying_at(die_at: Option<usize>) -> Self {
        Self {
            die_at,
            ..Self::default()
        }
    }

    pub(super) fn will_answer(&self, replies: impl IntoIterator<Item = Reply>) {
        self.replies.lock().unwrap().extend(replies);
    }

    fn next(&self) -> ChainTransportFuture<'_> {
        let requests = self.lookups.lock().unwrap().len() + self.posts.lock().unwrap().len();
        if self.die_at == Some(requests) {
            super::crash::die();
        }
        let reply = self.replies.lock().unwrap().pop_front();
        Box::pin(async move { reply.expect("a scripted reply") })
    }

    fn post_count(&self) -> usize {
        self.posts.lock().unwrap().len()
    }
}

impl ChainTransport for Servers {
    fn chain_get<'a>(&'a self, request: ChainHttpRequest) -> ChainTransportFuture<'a> {
        self.lookups.lock().unwrap().push(request.url().to_string());
        self.next()
    }

    fn chain_post_json<'a>(
        &'a self,
        request: ChainHttpRequest,
        json: Vec<u8>,
    ) -> ChainTransportFuture<'a> {
        let body = serde_json::from_slice(&json).unwrap();
        self.posts
            .lock()
            .unwrap()
            .push((request.url().to_string(), body));
        self.next()
    }
}

pub(super) fn json(status: u16, body: &str) -> Reply {
    Ok(ChainHttpResponse::json(status, body.as_bytes().to_vec()))
}

pub(super) fn no_receipt() -> Reply {
    json(404, r#"{"error":"tx not found"}"#)
}

pub(super) fn accepted() -> Reply {
    json(
        200,
        r#"{"code":0,"tx_hash":"44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB"}"#,
    )
}

fn already_spent() -> Reply {
    json(
        422,
        r#"{"code":1,"log":"nullifier already spent: 99","tx_hash":"44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB44AB"}"#,
    )
}

pub(super) fn lost() -> Reply {
    Err(ChainTransportError::possibly_dispatched("connection lost"))
}

/// A receipt as a local three-validator chain returned it.
pub(super) fn receipt(round_id: &str) -> Reply {
    json(
        200,
        &format!(
            r#"{{"code":0,"events":[{{"attributes":[{{"index":true,"key":"action","value":"/svote.v1.MsgDelegateBonsai"}},{{"index":true,"key":"module","value":"v1"}},{{"index":true,"key":"msg_index","value":"0"}}],"type":"message"}},{{"attributes":[{{"index":true,"key":"vote_round_id","value":"{round_id}"}},{{"index":true,"key":"leaf_index","value":"7"}},{{"index":true,"key":"msg_index","value":"0"}}],"type":"delegate_bonsai"}}],"height":"29","log":""}}"#
        ),
    )
}

pub(super) struct Wallet {
    pub(super) db: Arc<VotingDb>,
    pub(super) servers: Arc<Servers>,
    client: BonsaiDelegationClient<Arc<Servers>>,
}

impl Wallet {
    pub(super) fn open(path: &str) -> Self {
        Self::with_servers(path, Servers::default())
    }

    pub(super) fn with_servers(path: &str, servers: Servers) -> Self {
        let db = Arc::new(open(path));
        let servers = Arc::new(servers);
        let config = ChainSubmissionClientConfig {
            network: Network::Regtest,
            vote_chain_id: CHAIN_ID.to_string(),
            endpoints: vec![
                "https://one.example/".to_string(),
                "https://two.example".to_string(),
            ],
            tracking_window: Duration::from_secs(60),
            maximum_post_attempts: 1,
            retry_backoffs: vec![],
        };
        let client = BonsaiDelegationClient::new(db.clone(), servers.clone(), config).unwrap();
        Self {
            db,
            servers,
            client,
        }
    }

    /// A wallet that has saved the returned transaction and sent nothing.
    pub(super) fn saved(path: &str) -> (Self, DelegationTransaction) {
        let wallet = Self::open(path);
        let transaction = save(&wallet.db, &Voter::new().request(), 1).unwrap();
        (wallet, transaction)
    }

    pub(super) async fn advance(
        &self,
        transaction: &DelegationTransaction,
    ) -> Result<DelegationProgress, BonsaiDelegationError> {
        self.client
            .advance_delegation(transaction.round_id, &ChainSubmissionControl::new(1))
            .await
    }
}

pub(super) fn assert_confirmed_at_7(progress: DelegationProgress) {
    let DelegationProgress::InBlock(ChainSubmissionResult::Confirmed(confirmation)) = progress
    else {
        panic!("expected a confirmation, got {progress:?}")
    };
    assert_eq!(confirmation.final_van_position(), 7);
}

#[tokio::test]
async fn a_delegation_is_sent_once_and_confirmed_by_its_receipt() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    let round_id = hex::encode(transaction.round_id);
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), accepted(), receipt(&round_id)]);
    assert_eq!(
        wallet.advance(&transaction).await.unwrap(),
        DelegationProgress::Sent(SendReply::Accepted)
    );
    assert_confirmed_at_7(wallet.advance(&transaction).await.unwrap());
    assert_eq!(wallet.db.load_van_position_u64(&round_id, 0).unwrap(), 7);
    let posts = std::mem::take(&mut *wallet.servers.posts.lock().unwrap());
    let [(url, body)] = &posts[..] else {
        panic!("sent {} times", posts.len());
    };
    assert!(url.ends_with(".example/shielded-vote/v1/delegate-bonsai"));
    assert_eq!(*body, transaction.request_json());
    assert!(wallet
        .servers
        .lookups
        .lock()
        .unwrap()
        .iter()
        .all(|url| url.ends_with(&transaction.id())));
}

/// A restarted node answers "already spent" to a delegation it has accepted.
#[tokio::test]
async fn a_refusal_does_not_hide_an_earlier_success() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    let round_id = hex::encode(transaction.round_id);
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), lost(), already_spent()]);
    assert_eq!(
        wallet.advance(&transaction).await.unwrap(),
        DelegationProgress::Sent(SendReply::Refused(
            "vote chain rejected transaction with code 1: nullifier already spent: 99".to_string()
        ))
    );
    wallet.servers.will_answer([receipt(&round_id)]);
    assert_confirmed_at_7(wallet.advance(&transaction).await.unwrap());
}

#[tokio::test]
async fn the_next_server_is_tried_with_the_same_bytes() {
    for first in [
        lost(),
        already_spent(),
        json(502, "bad gateway"),
        json(200, r#"{"error":"not a broadcast reply"}"#),
    ] {
        let (wallet, transaction) = Wallet::saved(":memory:");
        wallet
            .servers
            .will_answer([no_receipt(), no_receipt(), first, accepted()]);
        assert_eq!(
            wallet.advance(&transaction).await.unwrap(),
            DelegationProgress::Sent(SendReply::Accepted)
        );
        let posts = wallet.servers.posts.lock().unwrap();
        assert_ne!(posts[0].0, posts[1].0);
        assert_eq!(posts[0].1, posts[1].1);
    }
}

/// Either server may take the transaction and drop it; the other gets its turn.
#[tokio::test]
async fn a_server_that_drops_the_transaction_does_not_always_come_first() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    for _ in 0..40 {
        wallet
            .servers
            .will_answer([no_receipt(), no_receipt(), accepted()]);
        wallet.advance(&transaction).await.unwrap();
    }
    let posts = wallet.servers.posts.lock().unwrap();
    for server in ["https://one.example/", "https://two.example/"] {
        assert!(posts.iter().any(|(url, _)| url.starts_with(server)));
    }
}

#[tokio::test]
async fn a_restarted_wallet_resends_the_same_bytes() {
    let folder = TestFolder::new();
    let path = folder.path().join("voting.sqlite");
    let path = path.to_str().unwrap();
    let (wallet, transaction) = Wallet::saved(path);
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), lost(), lost()]);
    assert_eq!(
        wallet.advance(&transaction).await.unwrap(),
        DelegationProgress::Sent(SendReply::NoAnswer)
    );
    drop(wallet);

    let wallet = Wallet::open(path);
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), accepted()]);
    assert_eq!(
        wallet.advance(&transaction).await.unwrap(),
        DelegationProgress::Sent(SendReply::Accepted)
    );
    assert_eq!(
        wallet.servers.posts.lock().unwrap()[0].1,
        transaction.request_json()
    );
    wallet
        .servers
        .will_answer([receipt(&hex::encode(transaction.round_id))]);
    assert_confirmed_at_7(wallet.advance(&transaction).await.unwrap());
}

#[tokio::test]
async fn nothing_is_sent_before_the_delegation_is_saved() {
    let voter = Voter::new();
    let request = voter.request();
    let transaction = unproved(&request, 1);
    let nothing = Wallet::open(":memory:");
    let only_kept = Wallet::open(":memory:");
    keep_transaction(
        &only_kept.db,
        Network::Regtest,
        &voter.round,
        &transaction,
        None,
    )
    .unwrap();
    for wallet in [nothing, only_kept] {
        assert!(matches!(
            wallet.advance(&transaction).await,
            Err(BonsaiDelegationError::NotSaved)
        ));
        assert_eq!(wallet.servers.post_count(), 0);
        assert!(wallet.servers.lookups.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_delegation_that_failed_in_a_block_is_final() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    wallet.servers.will_answer([json(
        422,
        r#"{"height":"9","code":1,"log":"nullifier already spent","events":[]}"#,
    )]);
    for _ in 0..2 {
        assert!(matches!(
            wallet.advance(&transaction).await.unwrap(),
            DelegationProgress::InBlock(ChainSubmissionResult::Rejected(_))
        ));
    }
    assert_eq!(wallet.servers.post_count(), 0);
}

#[tokio::test]
async fn a_receipt_for_another_round_is_not_accepted() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    wallet.servers.will_answer([receipt(&"11".repeat(32))]);
    let Err(BonsaiDelegationError::Submission(failure)) = wallet.advance(&transaction).await else {
        panic!("expected the receipt to be refused")
    };
    assert_eq!(failure.kind(), ChainSubmissionFailureKind::Protocol);
    let round_id = hex::encode(transaction.round_id);
    assert!(wallet.db.load_van_position_u64(&round_id, 0).is_err());
}

#[tokio::test]
async fn a_cancelled_delegation_is_not_sent() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    let control = ChainSubmissionControl::new(1);
    control.cancel();
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), accepted(), accepted()]);
    for _ in 0..2 {
        let progress = wallet
            .client
            .advance_delegation(transaction.round_id, &control)
            .await
            .unwrap();
        assert_eq!(progress, DelegationProgress::Cancelled);
    }
    wallet.advance(&transaction).await.unwrap();
    assert_eq!(wallet.servers.post_count(), 1);
    let progress = wallet
        .client
        .advance_delegation(transaction.round_id, &control)
        .await
        .unwrap();
    assert_eq!(progress, DelegationProgress::Cancelled);
    assert_eq!(wallet.servers.post_count(), 1);
}

#[tokio::test]
async fn a_client_keeps_the_wallet_it_was_made_for() {
    let (wallet, transaction) = Wallet::saved(":memory:");
    wallet.db.set_wallet_id("another-wallet");
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), accepted()]);
    assert_eq!(
        wallet.advance(&transaction).await.unwrap(),
        DelegationProgress::Sent(SendReply::Accepted)
    );
}
