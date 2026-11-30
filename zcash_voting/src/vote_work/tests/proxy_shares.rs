//! DC shares: a landed batch's DCs are planned once, as it lands, and
//! `SubmitShares` delivers each share no helper has reached, with shares
//! derived from the round hotkey, as a vote's own delivery does. A helper's
//! refusal is an ordinary failure. From landing on, background tracking
//! owns the shares: it re-posts an unknown outcome, tops up a short share and
//! hands it off at its reachable target, confirms each reveal and resends a
//! share no helper reveals. The status view follows each delegation through
//! those steps.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::json;

use super::fixtures::{host, RecordingProgress};
use crate::{
    chain_submission::tests::scripted_chain::{accepted, chain_height, landed, ScriptedChain},
    helper::transport::{HelperFuture, HelperResponse, HelperTransport},
    proxy::{
        shares::DcShareJournal,
        status,
        tests::submission_fixtures::{
            batch_digest, bound_executor, proved_batch_for, scripted_chain_config, two_delegates,
            FixtureAnchor, ProvedBatchFixture, HOTKEY_SECRET, ROUND_ID, WALLET_ID,
        },
        DcShareLayout, DelegateBallotList, POOL_PROPOSAL_ID,
    },
    round::VotingDb,
    round_drive::{NoopRoundDriveReporter, RoundDriver, RoundHostSourceBridge, RoundQuiescence},
    session::{NextStep, ProxyBatchStage},
    share::{
        pending_rounds_for_accounts, ShareAttemptCapacityPolicy, ShareDeliveryAttemptOutcome,
        ShareOperationScope,
    },
    share_policy::{
        last_moment_buffer_seconds, ShareTimingPolicy, SHARE_SUBMIT_AT_MAX_DELAY_SECONDS,
    },
    share_tracking::{
        os_random_bytes, track_pending_shares, CommitmentRef, ConfiguredHelperFleet,
        ShareAttemptJournal as _, ShareKey, ShareTrackingParams, ShareTrackingReport,
    },
    types::VotingError,
    wire::{
        DelegateBallotKind, DelegateBallotView, ProxyAllocationOutcome, ProxyAllocationStatus,
        ProxyDelegateChoice, ProxyDelegationStage, ProxyRoundPhase,
    },
    ChainSubmissionControl, HelperClient, HelperHealth, RoundExecutor, RoundHostContext,
    RoundStepDisposition, RoundStepFailureKind,
};

/// The leaf the fixture batch's final VAN lands at; its DCs follow.
const FINAL_VAN: u64 = 9;

/// How a scripted helper answers one share POST.
#[derive(Clone, Copy, Debug)]
enum Answer {
    Queued,
    /// A definite refusal.
    Refused,
    /// 422 `delegate_not_found` (contract §11.8), a definite refusal.
    DelegateNotFound,
    /// 503 `leaf_not_found` (contract §11.8): like any 5xx, the outcome is
    /// unknown.
    LeafNotFound,
}

/// A helper fleet that answers share POSTs from a script of the next POSTs,
/// whichever helpers they go to, then from a per-helper script (`queued`
/// once both run out), and reports every share revealed or pending.
#[derive(Default)]
pub(super) struct Helpers {
    posts: Mutex<Vec<(String, serde_json::Value)>>,
    next_answers: Mutex<VecDeque<Answer>>,
    answers: Mutex<HashMap<String, VecDeque<Answer>>>,
    pub(super) revealed: AtomicBool,
    before_post: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// For each readiness probe, how many POSTs came before it.
    probes: Mutex<Vec<usize>>,
}

impl Helpers {
    fn urls() -> Vec<String> {
        (1..=3)
            .map(|index| format!("https://helper-{index}.example"))
            .collect()
    }

    fn script(&self, helper: &str, answers: &[Answer]) {
        self.answers
            .lock()
            .unwrap()
            .insert(helper.to_string(), answers.iter().copied().collect());
    }

    /// Answers the next POSTs, in order, whichever helpers they go to; a
    /// share's first POSTs go to its planned helpers.
    fn script_next_posts(&self, answers: &[Answer]) {
        self.next_answers
            .lock()
            .unwrap()
            .extend(answers.iter().copied());
    }

    /// The helpers POSTs went to, in order.
    fn posted_to(&self) -> Vec<String> {
        self.posts().into_iter().map(|(helper, _)| helper).collect()
    }

    /// Every POST body, with the helper it went to.
    pub(super) fn posts(&self) -> Vec<(String, serde_json::Value)> {
        self.posts.lock().unwrap().clone()
    }

    /// For each readiness probe so far, how many POSTs came before it.
    fn probes(&self) -> Vec<usize> {
        self.probes.lock().unwrap().clone()
    }
}

impl HelperTransport for Helpers {
    fn get<'a>(&'a self, url: &'a str, _timeout: Duration) -> HelperFuture<'a> {
        let status = if url.contains("/share-status/") {
            if self.revealed.load(Ordering::SeqCst) {
                "confirmed"
            } else {
                "pending"
            }
        } else {
            let posts = self.posts.lock().unwrap().len();
            self.probes.lock().unwrap().push(posts);
            "ok"
        };
        Box::pin(async move {
            Ok(HelperResponse::json(
                200,
                format!(r#"{{"status":"{status}"}}"#).into_bytes(),
            ))
        })
    }

    fn post_json<'a>(
        &'a self,
        url: &'a str,
        body: Vec<u8>,
        _timeout: Duration,
    ) -> HelperFuture<'a> {
        if let Some(hook) = self.before_post.lock().unwrap().as_ref() {
            hook();
        }
        let helper = url
            .strip_suffix("/shielded-vote/v1/shares")
            .expect("a share POST")
            .to_string();
        self.posts
            .lock()
            .unwrap()
            .push((helper.clone(), serde_json::from_slice(&body).unwrap()));
        let next = self.next_answers.lock().unwrap().pop_front();
        let answer = next
            .or_else(|| {
                self.answers
                    .lock()
                    .unwrap()
                    .get_mut(&helper)
                    .and_then(VecDeque::pop_front)
            })
            .unwrap_or(Answer::Queued);
        Box::pin(async move {
            match answer {
                Answer::Queued => Ok(HelperResponse::json(
                    200,
                    br#"{"status":"queued"}"#.to_vec(),
                )),
                Answer::Refused => Ok(HelperResponse::json(
                    400,
                    br#"{"status":"error","error":"invalid round choice"}"#.to_vec(),
                )),
                Answer::DelegateNotFound => Ok(HelperResponse::json(
                    422,
                    br#"{"status":"error","error":"delegate_not_found"}"#.to_vec(),
                )),
                Answer::LeafNotFound => Ok(HelperResponse::json(
                    503,
                    br#"{"status":"error","error":"leaf_not_found"}"#.to_vec(),
                )),
            }
        })
    }
}

/// A round whose fixture batch landed, with its executor and helpers.
pub(super) struct LandedRound {
    pub(super) fixture: ProvedBatchFixture,
    pub(super) executor: RoundExecutor<Arc<ScriptedChain>>,
    pub(super) helpers: Arc<Helpers>,
    pub(super) host: RoundHostContext,
}

impl LandedRound {
    fn db(&self) -> &VotingDb {
        &self.fixture.db
    }

    fn steps(&self) -> Vec<NextStep> {
        self.executor.plan().unwrap().next_steps
    }

    async fn run(&self, step: NextStep) -> crate::RoundStepOutcome {
        self.run_in(step, &self.host).await.unwrap()
    }

    /// The host context with its clock at `now_seconds`.
    fn host_at(&self, now_seconds: u64) -> RoundHostContext {
        RoundHostContext {
            now_seconds,
            ..self.host.clone()
        }
    }

    /// The host clock at the authenticated vote end, when the round closes.
    fn vote_end(&self) -> u64 {
        self.host.vote_end_time_seconds.unwrap()
    }

    /// Runs `step` under `host`.
    #[allow(
        clippy::result_large_err,
        reason = "a step fails with the executor's RoundStepFailure, as every step does"
    )]
    async fn run_in(
        &self,
        step: NextStep,
        host: &RoundHostContext,
    ) -> Result<crate::RoundStepOutcome, crate::RoundStepFailure> {
        self.executor
            .advance_step_in_epoch(
                step,
                host,
                &ChainSubmissionControl::new(1),
                1,
                &RecordingProgress::default(),
            )
            .await
    }

    async fn fail(&self, step: NextStep) -> crate::RoundStepFailure {
        self.run_in(step, &self.host).await.unwrap_err()
    }

    /// The rows of the DC in `dc_slot`, as `(share, accepted, ambiguous)`.
    fn shares(&self, dc_slot: u8) -> Vec<(i64, usize, usize)> {
        let conn = self.db().conn();
        let mut statement = conn
            .prepare(
                "SELECT share_index, sent_to_urls, ambiguous_urls FROM proxy_dc_shares
                  WHERE dc_slot = ?1 ORDER BY share_index",
            )
            .unwrap();
        statement
            .query_map([i64::from(dc_slot)], |row| {
                let urls = |json: String| serde_json::from_str::<Vec<String>>(&json).unwrap().len();
                Ok((row.get(0)?, urls(row.get(1)?), urls(row.get(2)?)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// A step on the DC in `dc_slot`.
fn submit(dc_slot: u8, share_index: u32) -> NextStep {
    NextStep::SubmitShares {
        bundle_index: 0,
        commitment: CommitmentRef::Proxy { dc_slot },
        share_index,
    }
}

/// Every share step of the plan's DCs, as `(submit?, slot, share)`.
fn dc_steps(steps: &[NextStep]) -> Vec<(bool, u8, u32)> {
    steps
        .iter()
        .filter_map(|step| match *step {
            NextStep::SubmitShares {
                commitment: CommitmentRef::Proxy { dc_slot },
                share_index,
                ..
            } => Some((true, dc_slot, share_index)),
            NextStep::ConfirmShare {
                commitment: CommitmentRef::Proxy { dc_slot },
                share_index,
                ..
            } => Some((false, dc_slot, share_index)),
            _ => None,
        })
        .collect()
}

/// The fixture batch under `layout`, chain-anchored, its executor over a
/// scripted chain and three scripted helpers, and the batch not yet landed.
fn proved_round(layout: DcShareLayout) -> (LandedRound, Arc<ScriptedChain>) {
    proved_round_for(layout, two_delegates(), &[(1, 2)])
}

/// [`proved_round`] committing `request` in a round whose roster is
/// `roster`, each proposal with its option count.
pub(super) fn proved_round_for(
    layout: DcShareLayout,
    request: Vec<ProxyDelegateChoice>,
    roster: &[(u32, u32)],
) -> (LandedRound, Arc<ScriptedChain>) {
    let fixture = proved_batch_for(FixtureAnchor::Chain, layout, request);
    let chain = Arc::new(ScriptedChain::default());
    let helpers = Arc::new(Helpers::default());
    let executor = bound_executor(
        &fixture.db,
        Arc::clone(&chain),
        scripted_chain_config(),
        HelperClient::new(helpers.clone(), HelperHealth::default()),
        roster,
    );
    let host = RoundHostContext {
        configured_helper_urls: Helpers::urls(),
        ..host()
    };
    (
        LandedRound {
            fixture,
            executor,
            helpers,
            host,
        },
        chain,
    )
}

/// [`proved_round`] with the batch landed through its own step.
async fn landed_round(layout: DcShareLayout) -> LandedRound {
    let (round, chain) = proved_round(layout);
    land(&round, &chain).await;
    round
}

/// Lands `round`'s proved batch through its own step.
pub(super) async fn land(round: &LandedRound, chain: &ScriptedChain) {
    let digest = batch_digest(&round.fixture);
    chain.expect("GET", "/v1/height", chain_height(1_000));
    chain.expect("POST", "/proxy-delegation-batch", accepted(digest));
    chain.expect("GET", "/tx/", landed(&round.fixture, digest, FINAL_VAN));
    let outcome = round
        .run(NextStep::AdvanceProxyBatch { bundle_index: 0 })
        .await;
    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    assert_eq!(
        round.executor.plan().unwrap().proxy_batches[0].stage,
        ProxyBatchStage::Landed
    );
}

/// The fixture round's complete ballot list, holding `ballots` as
/// `(delegate_index, options)` in ascending delegate order.
fn ballot_list(ballots: &[(u32, &[u32])]) -> DelegateBallotList {
    let round = BASE64_STANDARD.encode(hex::decode(ROUND_ID).unwrap());
    let records: Vec<_> = ballots
        .iter()
        .map(|(delegate_index, options)| {
            json!({ "vote_round_id": round, "delegate_index": delegate_index, "options": options })
        })
        .collect();
    DelegateBallotList::from_response(
        ROUND_ID,
        json!({ "ballots": records }).to_string().as_bytes(),
    )
    .unwrap()
}

/// Each delegation of the status view as `(delegate, ballots, stage,
/// ballot)`, in request order.
fn delegations(
    round: &LandedRound,
    ballots: &DelegateBallotList,
    phase: ProxyRoundPhase,
) -> Vec<(u32, u64, ProxyDelegationStage, DelegateBallotView)> {
    status(round.db(), ROUND_ID, Some(ballots), phase)
        .unwrap()
        .expect("the fixture round has an allocation")
        .delegations
        .into_iter()
        .map(|view| {
            let ballot = view.ballot.expect("a ballot list was given");
            (view.delegate_index, view.ballots, view.stage, ballot)
        })
        .collect()
}

/// The status the delegation job reads in the active round, without the
/// ballot list.
fn job(round: &LandedRound) -> ProxyAllocationStatus {
    status(round.db(), ROUND_ID, None, ProxyRoundPhase::Active)
        .unwrap()
        .unwrap()
}

/// The job's outcome in the active round, at the host's clock.
fn outcome(round: &LandedRound) -> ProxyAllocationOutcome {
    job(round).outcome(round.host.now_seconds, round.vote_end())
}

/// One background tracking pass over the round's shares with the host
/// clock at `now_seconds`, holding the round hotkey when `with_hotkey`.
async fn track(round: &LandedRound, now_seconds: u64, with_hotkey: bool) -> ShareTrackingReport {
    track_in(
        round,
        &round.host.configured_helper_urls,
        now_seconds,
        with_hotkey,
    )
    .await
}

/// [`track`] with `fleet` as the configured helpers.
async fn track_in(
    round: &LandedRound,
    fleet: &[String],
    now_seconds: u64,
    with_hotkey: bool,
) -> ShareTrackingReport {
    let params = ShareTrackingParams {
        round_hotkey_seed: with_hotkey.then_some(HOTKEY_SECRET.as_slice()),
        ..tracking_params(round, fleet, now_seconds)
    };
    track_pending_shares(
        round.db(),
        &params,
        &HelperClient::new(round.helpers.clone(), HelperHealth::default()),
        &|| false,
    )
    .await
    .unwrap()
}

/// A pass's parameters over `fleet` at `now_seconds`, with the round
/// hotkey and the round's last-moment buffer.
fn tracking_params<'a>(
    round: &'a LandedRound,
    fleet: &'a [String],
    now_seconds: u64,
) -> ShareTrackingParams<'a> {
    ShareTrackingParams {
        round_id: ROUND_ID,
        configured_server_urls: fleet,
        now_seconds,
        vote_end_time_seconds: round.host.vote_end_time_seconds,
        policy: ShareTimingPolicy::default(),
        round_hotkey_seed: Some(HOTKEY_SECRET.as_slice()),
        last_moment_buffer_seconds: round.host.last_moment_buffer_seconds(),
        random_bytes: &os_random_bytes,
    }
}

/// The slot of the fixture batch's DC to `delegate_index`.
fn slot_of(round: &LandedRound, delegate_index: u32) -> u8 {
    round
        .fixture
        .batch
        .dcs
        .iter()
        .find(|dc| dc.delegate_index == delegate_index)
        .unwrap()
        .dc_slot
}

/// Every DC of the batch is planned as it lands, before its first POST,
/// and delivered into its delegate's pool on the standard schedule.
#[tokio::test]
async fn a_dc_is_planned_as_its_batch_lands_and_delivered_into_its_delegate_s_pool() {
    let round = landed_round(DcShareLayout::Standard).await;
    assert_eq!(round.shares(0).len(), 16);
    assert_eq!(round.shares(1).len(), 16);
    {
        let db = Arc::clone(&round.fixture.db);
        *round.helpers.before_post.lock().unwrap() = Some(Box::new(move || {
            let planned: i64 = db
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM proxy_dc_shares WHERE dc_slot = 0",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(planned, 16, "every share is planned before the first POST");
        }));
    }

    let outcome = round.run(submit(0, 0)).await;

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    let delegate = round.fixture.batch.dcs[0].delegate_index;
    let posts = round.helpers.posts();
    assert_eq!(posts.len(), 32, "16 shares, each to 2 of 3 helpers");
    let now = round.host.now_seconds;
    let buffer =
        last_moment_buffer_seconds(round.host.ceremony_start_seconds.unwrap(), round.vote_end())
            .unwrap();
    let deadline = (round.vote_end() - buffer).min(now + SHARE_SUBMIT_AT_MAX_DELAY_SECONDS);
    for (_, body) in &posts {
        assert_eq!(body["proposal_id"], POOL_PROPOSAL_ID);
        assert_eq!(body["vote_decision"], delegate);
        assert_eq!(body["tree_position"], FINAL_VAN + 1);
        let submit_at = body["submit_at"].as_u64().unwrap();
        assert!(
            (now..deadline).contains(&submit_at),
            "the standard schedule, before the last-moment window"
        );
    }
    assert!(round
        .shares(0)
        .iter()
        .all(|&(_, accepted, _)| accepted == 2));
    let mut owed: Vec<_> = (0..16).map(|share| (true, 1, share)).collect();
    owed.extend((0..16).map(|share| (false, 0, share)));
    assert_eq!(
        dc_steps(&round.steps()),
        owed,
        "DC 1 still owes its shares; DC 0's are handed off to tracking"
    );
}

/// A DC planned at once sends share 0 alone with `submit_at = 0` and is
/// handed off before its reveal, which still counts once the round closes.
/// Background tracking owns each share from landing, keeps the round
/// pending and asks for another pass while one is unconfirmed. Without the
/// hotkey a pass resends nothing, but it confirms the reveals, which
/// completes the job.
#[tokio::test]
async fn a_single_share_dc_sends_share_zero_at_once_and_tracking_confirms_its_reveal() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    let pending = || pending_rounds_for_accounts(round.db(), &[WALLET_ID]).unwrap();
    assert_eq!(dc_steps(&round.steps()), vec![(true, 0, 0), (true, 1, 0)]);
    assert_eq!(
        pending()[0].round_id,
        ROUND_ID,
        "tracking owns them already"
    );
    assert!(
        !job(&round).immediate_reveals_confirmed,
        "both are planned at once as they land"
    );

    assert_eq!(
        round.run(submit(1, 0)).await.disposition,
        RoundStepDisposition::Advanced
    );

    let posts = round.helpers.posts();
    assert_eq!(posts.len(), 2, "share 0 alone, to ceil(3 / 2) helpers");
    assert!(posts.iter().all(|(_, body)| body["submit_at"] == 0
        && body["share_index"] == 0
        && body["tree_position"] == FINAL_VAN + 2));
    let waiting = track(&round, round.host.now_seconds, false).await;
    assert_eq!(waiting.unconfirmed_at_entry, Some(2));
    assert!(waiting.next_delay_seconds.is_some());

    let host = round.host.clone();
    let report = RoundDriver::new(&round.executor)
        .run(
            &RoundHostSourceBridge::new(move || host.clone()),
            &ChainSubmissionControl::new(1),
            &NoopRoundDriveReporter::default(),
        )
        .await;
    let RoundQuiescence::BackgroundShareWorkOnly { shares } = report.quiescence else {
        panic!("{:?}", report.quiescence);
    };
    let share_zeros = vec![ShareKey::proxy(0, 0, 0), ShareKey::proxy(0, 1, 0)];
    assert_eq!(
        shares, share_zeros,
        "the run delivers DC 0 and polls neither reveal"
    );
    let handed_off = job(&round);
    assert!(!handed_off.immediate_reveals_confirmed);
    assert_eq!(outcome(&round), ProxyAllocationOutcome::HandingOff);
    assert!(handed_off
        .delegations
        .iter()
        .all(|view| view.stage == ProxyDelegationStage::HandedOff));
    assert!(
        delegations(&round, &ballot_list(&[]), ProxyRoundPhase::Closed)
            .iter()
            .all(|(_, _, stage, _)| *stage == ProxyDelegationStage::HandedOff),
        "the round closing before the reveal is confirmed still counts the hand-off"
    );

    let delivered = round.helpers.posts().len();
    let overdue = round.vote_end() - 20;
    let polled = track(&round, overdue, false).await;
    assert!(polled.resubmitted.is_empty() && polled.unrecoverable.is_empty());
    assert_eq!(round.helpers.posts().len(), delivered, "nothing is resent");

    round.helpers.revealed.store(true, Ordering::SeqCst);
    let confirmed = track(&round, overdue, false).await;
    assert_eq!(confirmed.confirmed, share_zeros);
    assert_eq!(confirmed.next_delay_seconds, None);
    assert_eq!(round.helpers.posts().len(), delivered);
    assert_eq!(outcome(&round), ProxyAllocationOutcome::Complete);
    assert!(pending().is_empty());
    assert!(dc_steps(&round.steps()).is_empty());
}

/// A share every helper refused reached no helper, so the step fails and
/// the share is owed again; a later pass places it.
#[tokio::test]
async fn a_share_no_helper_took_is_owed_again() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    let urls = Helpers::urls();
    round.helpers.script(&urls[0], &[Answer::Refused]);
    round.helpers.script(&urls[1], &[Answer::Refused]);
    round.helpers.script(&urls[2], &[Answer::Refused]);

    let failure = round.fail(submit(0, 0)).await;

    assert_eq!(failure.kind, RoundStepFailureKind::HelperDeliveryIncomplete);
    assert_eq!(round.shares(0), vec![(0, 0, 0)]);
    assert!(dc_steps(&round.steps()).contains(&(true, 0, 0)));

    // A definite refusal leaves the helper eligible on a later pass.
    let before = round.helpers.posts().len();
    assert_eq!(
        round.run(submit(0, 0)).await.disposition,
        RoundStepDisposition::Advanced
    );
    assert_eq!(round.shares(0), vec![(0, 2, 0)]);
    let posts = round.helpers.posts();
    assert_eq!(
        posts[before].1, posts[0].1,
        "the retry posts the share the first pass derived"
    );
}

/// A helper's 422 refusal of a pool share (contract §11.8) is an ordinary
/// definite failure of that helper: with a target of two, the share goes to
/// the fallback helper and is handed off. Both 422 codes are read by status
/// alone, so one stands for the other.
#[tokio::test]
async fn a_refusing_helper_is_replaced_and_the_share_handed_off() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    // The first POST goes to one of the share's two planned helpers.
    round.helpers.script_next_posts(&[Answer::DelegateNotFound]);
    let dc_slot = slot_of(&round, 17);

    assert_eq!(
        round.run(submit(dc_slot, 0)).await.disposition,
        RoundStepDisposition::Advanced
    );
    assert_eq!(
        round.helpers.posted_to().len(),
        3,
        "the fallback helper is tried"
    );
    assert_eq!(round.shares(dc_slot), vec![(0, 2, 0)]);
    let steps = dc_steps(&round.steps());
    assert!(
        !steps.contains(&(true, dc_slot, 0)) && steps.contains(&(false, dc_slot, 0)),
        "only share 0's reveal is owed"
    );
}

/// A DC delivery step at the vote end is refused with `VoteEnded`, as a
/// cast is, and posts nothing.
#[tokio::test]
async fn a_dc_delivery_step_at_the_vote_end_is_refused() {
    let round = landed_round(DcShareLayout::SingleShare).await;

    let failure = round
        .run_in(submit(0, 0), &round.host_at(round.vote_end()))
        .await
        .unwrap_err();

    assert_eq!(failure.kind, RoundStepFailureKind::VoteEnded);
    assert!(round.helpers.posts().is_empty());
}

/// `leaf_not_found` (503) means the DC is not yet in that helper's tree. It
/// is read as any 5xx is: the outcome is unknown, so the step is pending and
/// background tracking owns the share. Tracking re-posts a DC share's
/// unknown outcomes on its next pass, before the share is overdue, so once
/// the helpers catch up the share is handed off.
#[tokio::test]
async fn a_dc_not_yet_in_the_helpers_trees_is_re_posted_by_tracking() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    for url in Helpers::urls() {
        round.helpers.script(&url, &[Answer::LeafNotFound]);
    }
    let dc_slot = slot_of(&round, 17);

    assert_eq!(
        round.run(submit(dc_slot, 0)).await.disposition,
        RoundStepDisposition::Pending
    );
    assert_eq!(round.helpers.posts().len(), 3, "every helper is tried");
    assert_eq!(round.shares(dc_slot), vec![(0, 0, 3)]);
    assert!(dc_steps(&round.steps()).contains(&(false, dc_slot, 0)));

    let report = track(&round, round.host.now_seconds, true).await;

    assert_eq!(round.shares(dc_slot), vec![(0, 2, 1)]);
    assert!(report.confirmed.is_empty());
    assert!(
        report.handed_off.contains(&ShareKey::proxy(0, dc_slot, 0)),
        "a host learns to reload its plan"
    );
    assert_eq!(
        delegations(&round, &ballot_list(&[]), ProxyRoundPhase::Active)[0].2,
        ProxyDelegationStage::HandedOff
    );
}

/// A wallet that stopped while its batch's step probed the fleet leaves the
/// landed DCs without a plan. The round is still listed for tracking, and a
/// pass holding the hotkey plans them on the round's schedule and delivers
/// them.
#[tokio::test]
async fn tracking_plans_a_dc_its_landing_left_unplanned() {
    let round = landed_round(DcShareLayout::Standard).await;
    round
        .db()
        .conn()
        .execute("DELETE FROM proxy_dc_shares", [])
        .unwrap();
    let pending = pending_rounds_for_accounts(round.db(), &[WALLET_ID]).unwrap();
    assert_eq!(pending[0].round_id, ROUND_ID);

    track(&round, round.host.now_seconds, false).await;
    assert!(round.shares(0).is_empty(), "the hotkey plans a DC");

    track(&round, round.host.now_seconds, true).await;
    for dc_slot in [0, 1] {
        let shares = round.shares(dc_slot);
        assert_eq!(shares.len(), 16);
        assert!(shares.iter().all(|&(_, accepted, _)| accepted == 2));
    }
    assert!(
        round
            .helpers
            .posts()
            .iter()
            .any(|(_, body)| body["submit_at"] != 0),
        "the round's last-moment buffer schedules them"
    );
}

/// A pass plans a landed DC left without rows only after walking the
/// shares the round already holds, so none of them waits on the probe, and
/// then delivers the new plan.
#[tokio::test]
async fn tracking_walks_the_shares_it_holds_before_probing_to_plan_a_dc() {
    let round = landed_round(DcShareLayout::Standard).await;
    round
        .db()
        .conn()
        .execute("DELETE FROM proxy_dc_shares WHERE dc_slot = 1", [])
        .unwrap();
    let probed = round.helpers.probes().len();

    track(&round, round.host.now_seconds, true).await;

    let probes = &round.helpers.probes()[probed..];
    assert!(
        !probes.is_empty() && probes.iter().all(|&posts| posts == 32),
        "DC 0's 32 POSTs come first: {probes:?}"
    );
    assert_eq!(round.shares(1).len(), 16);
    for dc_slot in [0, 1] {
        assert!(round
            .shares(dc_slot)
            .iter()
            .all(|&(_, accepted, _)| accepted == 2));
    }
}

/// A pass that cannot store a DC's plan fails, so the driver retries it
/// rather than finding nothing to track, and a later pass plans the DC.
#[tokio::test]
async fn a_pass_that_cannot_store_a_dc_s_plan_fails() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    round
        .db()
        .conn()
        .execute_batch(
            "DELETE FROM proxy_dc_shares;
             CREATE TEMP TRIGGER refuse_dc_plans BEFORE INSERT ON proxy_dc_shares
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let now = round.host.now_seconds;

    let error = track_pending_shares(
        round.db(),
        &tracking_params(&round, &round.host.configured_helper_urls, now),
        &HelperClient::new(round.helpers.clone(), HelperHealth::default()),
        &|| false,
    )
    .await
    .unwrap_err();

    assert!(matches!(error, VotingError::Storage { .. }), "{error:?}");
    round
        .db()
        .conn()
        .execute("DROP TRIGGER refuse_dc_plans", [])
        .unwrap();
    track(&round, now, true).await;
    assert_eq!(round.shares(0), vec![(0, 2, 0)]);
}

/// A pass the host already cancelled probes no helper to plan a DC, and
/// reports itself cancelled rather than finished.
#[tokio::test]
async fn a_cancelled_pass_probes_nothing_to_plan_a_dc() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    round
        .db()
        .conn()
        .execute("DELETE FROM proxy_dc_shares", [])
        .unwrap();
    let probed = round.helpers.probes().len();

    let report = track_pending_shares(
        round.db(),
        &tracking_params(
            &round,
            &round.host.configured_helper_urls,
            round.host.now_seconds,
        ),
        &HelperClient::new(round.helpers.clone(), HelperHealth::default()),
        &|| true,
    )
    .await
    .unwrap();

    assert!(report.cancelled);
    assert_eq!(round.helpers.probes().len(), probed);
    assert!(round.shares(0).is_empty());
}

/// Tracking that delivers a share no helper has reached yet sends it to its
/// planned helpers first, as delivery does, so no helper takes more of a
/// DC's shares than the plan gave it.
#[tokio::test]
async fn tracking_delivers_an_untouched_share_to_its_planned_helpers() {
    let round = landed_round(DcShareLayout::Standard).await;

    track(&round, round.host.now_seconds, true).await;

    let conn = round.db().conn();
    let mut statement = conn
        .prepare("SELECT target_servers, sent_to_urls FROM proxy_dc_shares")
        .unwrap();
    let placements: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(placements.len(), 32);
    for (planned, sent) in placements {
        let sorted = |json: &str| {
            let mut urls: Vec<String> = serde_json::from_str(json).unwrap();
            urls.sort();
            urls
        };
        assert_eq!(sorted(&sent), sorted(&planned));
    }
}

/// The acceptance that places a share at its reachable target records the
/// hand-off in the same transaction, so a pass stopped right after it still
/// leaves the DC counted once the round closes.
#[tokio::test]
async fn the_acceptance_that_places_a_share_records_its_hand_off() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    let dc_slot = slot_of(&round, 17);
    let nullifier: [u8; 32] = round
        .db()
        .conn()
        .query_row(
            "SELECT nullifier FROM proxy_dc_shares WHERE dc_slot = ?1",
            [i64::from(dc_slot)],
            |row| row.get(0),
        )
        .unwrap();
    let scope = ShareOperationScope::capture(round.db());
    let configured = ConfiguredHelperFleet::new(&round.host.configured_helper_urls).unwrap();
    let journal = DcShareJournal {
        db: round.db(),
        scope: &scope,
        round_id: ROUND_ID,
        bundle_index: 0,
        dc_slot,
        share_index: 0,
        nullifier,
        configured: Some(&configured),
        now_seconds: round.host.now_seconds,
    };
    let stage = || delegations(&round, &ballot_list(&[]), ProxyRoundPhase::Closed)[0].2;

    for (accepted, url) in configured.urls()[..2].iter().enumerate() {
        assert_eq!(
            stage(),
            ProxyDelegationStage::NotCounted,
            "{accepted} of 2 accepted"
        );
        journal
            .begin_attempt(
                url,
                2,
                configured.urls(),
                ShareAttemptCapacityPolicy::EnforcePlacementTarget,
            )
            .unwrap();
        assert!(journal
            .resolve_attempt(url, ShareDeliveryAttemptOutcome::Accepted, false)
            .unwrap());
    }

    assert_eq!(stage(), ProxyDelegationStage::HandedOff);
}

/// Tracking hands a short share off once its reachable target of configured
/// helpers holds it, the plan's target capped by the fleet's size, as a vote
/// share's placement is judged: a holder that left the fleet counts for
/// nothing, and a fleet shrunk to the holder is its whole target.
#[tokio::test]
async fn tracking_hands_a_short_share_off_at_its_reachable_target() {
    let round = landed_round(DcShareLayout::SingleShare).await;
    let urls = Helpers::urls();
    round
        .helpers
        .script(&urls[1], &[Answer::Refused, Answer::Refused]);
    round.helpers.script(&urls[2], &[Answer::Refused]);
    let dc_slot = slot_of(&round, 17);
    assert_eq!(
        round.run(submit(dc_slot, 0)).await.disposition,
        RoundStepDisposition::Advanced,
        "one helper holds the share"
    );
    assert_eq!(round.shares(dc_slot), vec![(0, 1, 0)]);
    let stage = || delegations(&round, &ballot_list(&[]), ProxyRoundPhase::Active)[0].2;
    assert_eq!(stage(), ProxyDelegationStage::Included);

    let now = round.host.now_seconds;
    let left = track_in(&round, &urls[1..2], now, true).await;
    assert_eq!(stage(), ProxyDelegationStage::Included, "the holder left");
    let short = ShareKey::proxy(0, dc_slot, 0);
    assert!(!left.handed_off.contains(&short));

    let shrunk = track_in(&round, &urls[..1], now, true).await;
    assert_eq!(stage(), ProxyDelegationStage::HandedOff);
    assert_eq!(
        shrunk.handed_off,
        vec![short],
        "the other DC was handed off"
    );
}

/// A delivery pass over a shrunk fleet records the hand-off of a share an
/// earlier pass left short that the smaller fleet's reachable target now
/// counts as placed, though it posts only the other shares.
#[tokio::test]
async fn delivery_hands_off_a_share_the_shrunk_fleet_already_holds() {
    let round = landed_round(DcShareLayout::Standard).await;
    let holder = Helpers::urls()[0].clone();
    round
        .db()
        .conn()
        .execute(
            "UPDATE proxy_dc_shares SET sent_to_urls = ?1
              WHERE dc_slot = 0 AND share_index = 0",
            [serde_json::to_string(&[&holder]).unwrap()],
        )
        .unwrap();
    let shrunk = RoundHostContext {
        configured_helper_urls: vec![holder],
        ..round.host.clone()
    };
    let delegate = round
        .fixture
        .batch
        .dcs
        .iter()
        .find(|dc| dc.dc_slot == 0)
        .unwrap()
        .delegate_index;

    let outcome = round.run_in(submit(0, 1), &shrunk).await.unwrap();

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    assert_eq!(round.helpers.posts().len(), 15, "share 0 is not posted");
    assert_eq!(
        status(round.db(), ROUND_ID, None, ProxyRoundPhase::Closed)
            .unwrap()
            .unwrap()
            .delegations
            .iter()
            .find(|view| view.delegate_index == delegate)
            .unwrap()
            .stage,
        ProxyDelegationStage::HandedOff,
        "every share of DC 0, share 0 included, is handed off"
    );
}

#[tokio::test]
async fn the_status_view_follows_each_delegation_from_preparing_to_handed_off() {
    use DelegateBallotKind::{Counted, NoBallotYet, NotCounted, Submitted};
    let ballot = |kind, options: &[u32]| DelegateBallotView {
        kind,
        options: options.to_vec(),
    };
    use ProxyDelegationStage::{HandedOff, Included, Preparing};
    let (round, chain) = proved_round(DcShareLayout::Standard);
    let none = ballot_list(&[]);
    let active = ProxyRoundPhase::Active;

    // Committed and proved, nothing sent: 23% and 17% of 100 ballots.
    assert_eq!(job(&round).kept_ballots, 60);
    assert_eq!(outcome(&round), ProxyAllocationOutcome::Preparing);
    assert_eq!(
        delegations(&round, &none, active),
        [
            (17, 23, Preparing, ballot(NoBallotYet, &[])),
            (5, 17, Preparing, ballot(NoBallotYet, &[]))
        ]
    );

    land(&round, &chain).await;
    assert_eq!(
        delegations(&round, &none, active),
        [
            (17, 23, Included, ballot(NoBallotYet, &[])),
            (5, 17, Included, ballot(NoBallotYet, &[]))
        ]
    );
    let landed = job(&round);
    assert!(landed.immediate_reveals_confirmed && !landed.refused_by_chain);

    assert_eq!(
        round.run(submit(slot_of(&round, 17), 0)).await.disposition,
        RoundStepDisposition::Advanced
    );
    assert_eq!(
        outcome(&round),
        ProxyAllocationOutcome::HandingOff,
        "one delegation is not handed off"
    );
    assert_eq!(
        job(&round).outcome(round.vote_end(), round.vote_end()),
        ProxyAllocationOutcome::Expired
    );
    let published = ballot_list(&[(5, &[1]), (17, &[0])]);
    assert_eq!(
        delegations(&round, &published, active),
        [
            (17, 23, HandedOff, ballot(Submitted, &[0])),
            (5, 17, Included, ballot(Submitted, &[1]))
        ]
    );

    // After the tally transition only the handed-off DC counts, and each
    // ballot that landed was counted.
    let closed = ProxyRoundPhase::Closed;
    assert_eq!(
        delegations(&round, &published, closed),
        [
            (17, 23, HandedOff, ballot(Counted, &[0])),
            (
                5,
                17,
                ProxyDelegationStage::NotCounted,
                ballot(Counted, &[1])
            )
        ]
    );
    assert_eq!(
        delegations(&round, &ballot_list(&[(17, &[0])]), closed)[1].3,
        ballot(NotCounted, &[]),
        "delegate 5 published no ballot before the tally"
    );
    assert_eq!(
        status(round.db(), ROUND_ID, None, closed)
            .unwrap()
            .unwrap()
            .outcome(round.vote_end(), round.vote_end()),
        ProxyAllocationOutcome::NotCounted
    );

    // With both handed off the job is complete: a standard DC plans no
    // share at once, so no reveal holds it back.
    assert_eq!(
        round.run(submit(slot_of(&round, 5), 0)).await.disposition,
        RoundStepDisposition::Advanced
    );
    assert_eq!(outcome(&round), ProxyAllocationOutcome::Complete);
}

/// A delayed share every helper holding it drops is not lost: once it is
/// overdue, background tracking derives it again from the round hotkey and
/// sends it at once to a helper that does not hold it, and a later pass
/// confirms its reveal through the helper quorum.
#[tokio::test]
async fn an_overdue_handed_off_dc_share_is_resent_at_once_and_confirmed_later() {
    let round = landed_round(DcShareLayout::Standard).await;
    for dc_slot in [0, 1] {
        assert_eq!(
            round.run(submit(dc_slot, 0)).await.disposition,
            RoundStepDisposition::Advanced
        );
    }
    let delivered = round.helpers.posts();
    let overdue = round.vote_end() - 20;

    let resent = track(&round, overdue, true).await;

    let keys: Vec<ShareKey> = [0, 1]
        .into_iter()
        .flat_map(|dc_slot| (0..16).map(move |share| ShareKey::proxy(0, dc_slot, share)))
        .collect();
    let resent_keys: Vec<ShareKey> = resent.resubmitted.iter().map(|sent| sent.share).collect();
    assert_eq!(resent_keys, keys, "one resend per share");
    let resends = &round.helpers.posts()[delivered.len()..];
    assert_eq!(resends.len(), 32);
    for (helper, body) in resends {
        assert_eq!(body["submit_at"], 0);
        assert_eq!(body["proposal_id"], POOL_PROPOSAL_ID);
        assert!(
            !delivered.iter().any(|(holder, first)| holder == helper
                && first["vote_decision"] == body["vote_decision"]
                && first["share_index"] == body["share_index"]),
            "a share goes to a helper that does not hold it yet"
        );
    }
    assert!(resent.confirmed.is_empty() && resent.next_delay_seconds.is_some());

    round.helpers.revealed.store(true, Ordering::SeqCst);
    let confirmed = track(&round, overdue, true).await;
    assert_eq!(confirmed.confirmed, keys);
    assert_eq!(confirmed.next_delay_seconds, None);
    assert_eq!(round.helpers.posts().len(), delivered.len() + 32);
}
