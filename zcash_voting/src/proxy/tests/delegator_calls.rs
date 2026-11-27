//! The delegator's preview and commit calls with the client API's types: a
//! preview is the planner's exact split and records nothing, and a commit
//! records it once and only while the plan still previews the same, every
//! chosen delegate's proven registry entry checks `Ok` and the vote has not
//! ended.

use zcash_vote_delegate::{DelegateAddress, DelegateStatus, ProxyDelegateEntry};

use super::fixtures::{
    answered_db_with_bundle_weights, choice, db_with_bundle_weights, FIXTURE_ROSTER, HOTKEY_SECRET,
    ROUND_ID,
};
use crate::{
    proxy::{
        batch_layout, commit, load_allocation, preview, preview_allocation,
        registry::{ProvenRecord, ProvenValue, RegistryProofRequest},
        status, DelegateBallotList, ProxyRoundPhase,
    },
    session::Decision,
    storage::VotingDb,
    vote_work::RoundHostContext,
    wire::{
        ProxyAllocationPreview, ProxyAllocationRequest, ProxyDelegateChoice, ProxyDelegationError,
        ProxyDelegationErrorKind, ProxyDelegationStage,
    },
};

/// The vote end of every timed host here.
const VOTE_END: u64 = 100_000;

/// A host well before the round's last-moment window.
fn early() -> RoundHostContext {
    RoundHostContext::timing_only(10, Some(0), Some(VOTE_END))
}

/// Delegates 3 and 4 with half and a quarter of the weight, keeping the rest.
fn request() -> ProxyAllocationRequest {
    ProxyAllocationRequest {
        round_id: ROUND_ID.to_owned(),
        choices: vec![choice(3, 5_000), choice(4, 2_500)],
    }
}

/// Delegate `choice.delegate_index`'s registry record, proven to hold
/// `choice`'s handle and address with `status`.
fn proven_entry(choice: &ProxyDelegateChoice, status: DelegateStatus) -> ProvenRecord {
    let delegate_index = choice.delegate_index;
    let entry = ProxyDelegateEntry {
        index: delegate_index,
        address: DelegateAddress::decode(&choice.address).unwrap(),
        handle: choice.handle.clone(),
        proof_id: format!("17900000000000000{delegate_index:02}"),
        status,
        status_reason: 0,
        registered_height: 10,
    };
    ProvenRecord {
        request: RegistryProofRequest { delegate_index },
        value: ProvenValue::Present(entry.encode()),
    }
}

/// Active proven records for every choice of `request`.
fn proven(request: &ProxyAllocationRequest) -> Vec<ProvenRecord> {
    request
        .choices
        .iter()
        .map(|choice| proven_entry(choice, DelegateStatus::Active))
        .collect()
}

/// The error kind of a failed call.
fn kind<T: std::fmt::Debug>(result: Result<T, ProxyDelegationError>) -> ProxyDelegationErrorKind {
    result.expect_err("the call is refused").kind
}

/// The fixture round's complete ballot list, with no ballot in it.
fn no_ballots() -> DelegateBallotList {
    let mut ballots = DelegateBallotList::new(ROUND_ID).unwrap();
    ballots.add_page(b"{}").unwrap();
    ballots
}

/// Whether the round has an allocation.
fn committed(db: &VotingDb) -> bool {
    load_allocation(db, ROUND_ID).unwrap().is_some()
}

#[test]
fn a_preview_is_the_planner_s_split_and_records_nothing() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    for host in [
        early(),
        RoundHostContext::timing_only(90_000, Some(0), Some(VOTE_END)),
    ] {
        let previewed = preview(&db, &request(), &host).unwrap();

        let plan =
            preview_allocation(&db, ROUND_ID, &request().choices, batch_layout(&host)).unwrap();
        assert_eq!(previewed, ProxyAllocationPreview::from(&plan));
        let delegations: Vec<_> = previewed
            .delegations
            .iter()
            .map(|delegation| (delegation.delegate_index, delegation.ballots))
            .collect();
        let quotas: Vec<_> = plan
            .quotas()
            .iter()
            .map(|quota| (quota.delegate_index, quota.ballots))
            .collect();
        assert_eq!(delegations, quotas);
        assert_eq!(previewed.kept_ballots, plan.kept_ballots());
        assert_eq!(previewed.dc_count as usize, plan.dcs().len());
        assert_eq!(previewed.bundle_count as usize, plan.bundle_count());
        assert_eq!(previewed.single_share, host.is_last_moment());
    }
    assert!(!committed(&db));
}

/// A plan that keeps ballots commits only once every roster proposal has an
/// answer, so the kept share is voted in the same submit, and a refused
/// commit writes nothing. A plan that delegates every ballot needs no
/// answers.
#[test]
fn a_commit_that_keeps_ballots_needs_the_kept_share_answered() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    let previewed = preview(&db, &request(), &early()).unwrap();
    for roster in [&[1, 2][..], &[]] {
        assert_eq!(
            kind(commit(
                &db,
                &request(),
                &previewed,
                &proven(&request()),
                &early(),
                roster,
                &[],
                &HOTKEY_SECRET,
            )),
            ProxyDelegationErrorKind::KeptShareUnanswered,
            "{roster:?}"
        );
    }
    assert!(!committed(&db));

    db.conn().execute("DELETE FROM ballot_intent", []).unwrap();
    let whole = ProxyAllocationRequest {
        round_id: ROUND_ID.to_owned(),
        choices: vec![choice(3, 10_000)],
    };
    let previewed = preview(&db, &whole, &early()).unwrap();
    commit(
        &db,
        &whole,
        &previewed,
        &proven(&whole),
        &early(),
        &[1, 2],
        &[],
        &HOTKEY_SECRET,
    )
    .unwrap();
    assert!(committed(&db));
}

/// Preview and commit read every bundle's delegation setup, which a round
/// whose bundles were only planned lacks. The pipeline's setup call, which
/// needs no PIR and no prover, gives a fresh round one, and calling it again
/// keeps it.
#[test]
fn the_setup_call_lets_a_fresh_round_preview_and_commit() {
    let (pipeline, _wallet) = crate::delegate::tests::pipeline_fixture::pipeline_with_wallet();
    let db = pipeline.voting_db();
    let whole = ProxyAllocationRequest {
        round_id: ROUND_ID.to_owned(),
        choices: vec![choice(3, 10_000)],
    };
    assert_eq!(
        preview(&db, &whole, &early()).unwrap_err(),
        ProxyDelegationError::other(
            "bundle 0 has no stored delegation setup, so its weight is unknown"
        )
    );

    pipeline.ensure_delegation_setups().unwrap();
    pipeline.ensure_delegation_setups().unwrap();
    let previewed = preview(&db, &whole, &early()).unwrap();
    commit(
        &db,
        &whole,
        &previewed,
        &proven(&whole),
        &early(),
        &FIXTURE_ROSTER,
        &[],
        // The pipeline's round hotkey secret.
        &[0x77; 64],
    )
    .unwrap();
    assert!(committed(&db));
}

/// The commit writes the kept share's answers in its own transaction. A
/// refused commit, including one answering a proposal outside the roster,
/// records none of them and leaves earlier answers as they were, and a
/// commit that lands stores them with the allocation.
#[test]
fn a_commit_records_the_kept_answers_only_with_its_allocation() {
    let db = db_with_bundle_weights(&[100, 50]);
    db.set_ballot_intent(ROUND_ID, 1, Decision::Choice(0), 2)
        .unwrap();
    let previewed = preview(&db, &request(), &early()).unwrap();
    let commit_answering = |answers: &[(u32, Decision, u32)]| {
        commit(
            &db,
            &request(),
            &previewed,
            &proven(&request()),
            &early(),
            &[1, 2],
            answers,
            &HOTKEY_SECRET,
        )
    };

    // Proposal 2 stays unanswered, so the commit is refused.
    assert_eq!(
        kind(commit_answering(&[(1, Decision::Choice(1), 2)])),
        ProxyDelegationErrorKind::KeptShareUnanswered
    );
    assert_eq!(
        kind(commit_answering(&[
            (1, Decision::Choice(1), 2),
            (2, Decision::Skipped, 2),
            (3, Decision::Choice(0), 2),
        ])),
        ProxyDelegationErrorKind::Other,
        "proposal 3 is not in the roster"
    );
    assert_eq!(
        db.ballot_intents(ROUND_ID).unwrap(),
        [(1, Decision::Choice(0))]
    );
    assert!(!committed(&db));

    commit_answering(&[(1, Decision::Choice(1), 2), (2, Decision::Skipped, 2)]).unwrap();
    assert_eq!(
        db.ballot_intents(ROUND_ID).unwrap(),
        [(1, Decision::Choice(1)), (2, Decision::Skipped)]
    );
    assert!(committed(&db));
}

/// A commit stores exactly the confirmed preview's split, which reads back
/// with the request's choices.
#[test]
fn a_commit_records_the_previewed_plan() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    let previewed = preview(&db, &request(), &early()).unwrap();
    let split: Vec<(u32, u64)> = previewed
        .delegations
        .iter()
        .map(|delegation| (delegation.delegate_index, delegation.ballots))
        .collect();
    assert_eq!(split, [(3, 75), (4, 38)]);
    assert_eq!(previewed.kept_ballots, 37);

    commit(
        &db,
        &request(),
        &previewed,
        &proven(&request()),
        &early(),
        &FIXTURE_ROSTER,
        &[],
        &HOTKEY_SECRET,
    )
    .unwrap();

    let allocation = load_allocation(&db, ROUND_ID).unwrap().unwrap();
    assert_eq!(allocation.choices(), request().choices);
    let delegated = |delegate_index: u32| -> u64 {
        allocation
            .slots()
            .iter()
            .filter(|slot| slot.delegate_index == delegate_index)
            .map(|slot| slot.weight_ballots)
            .sum()
    };
    assert_eq!((delegated(3), delegated(4)), (75, 38));
    let view = status(&db, ROUND_ID, &no_ballots(), ProxyRoundPhase::Active)
        .unwrap()
        .unwrap();
    assert_eq!(view.kept_ballots, previewed.kept_ballots);
    assert!(view
        .delegations
        .iter()
        .all(|view| view.stage == ProxyDelegationStage::Preparing));
}

/// A commit checks every choice against the proven records itself and
/// needs each one `Ok`. The plan moving since the preview is
/// `commit_allocation`'s rule, tested with it.
#[test]
fn a_commit_is_refused_unless_the_registry_check_allows_every_choice() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    let confirmed = preview(&db, &request(), &early()).unwrap();
    let choices = request().choices;
    let (three, four) = (&choices[0], &choices[1]);
    for (case, proven, expected) in [
        (
            "an unverifiable entry",
            vec![
                proven_entry(three, DelegateStatus::Active),
                ProvenRecord {
                    request: RegistryProofRequest { delegate_index: 4 },
                    value: ProvenValue::Unavailable,
                },
            ],
            ProxyDelegationErrorKind::CannotVerify,
        ),
        (
            "a refused delegate",
            vec![
                proven_entry(three, DelegateStatus::Suspended),
                proven_entry(four, DelegateStatus::Active),
            ],
            ProxyDelegationErrorKind::Other,
        ),
    ] {
        assert_eq!(
            kind(commit(
                &db,
                &request(),
                &confirmed,
                &proven,
                &early(),
                &FIXTURE_ROSTER,
                &[],
                &HOTKEY_SECRET,
            )),
            expected,
            "{case}"
        );
        assert!(!committed(&db), "{case}");
    }
}

/// Records proving delegate 7 cannot commit a choice of delegate 8, so a
/// verdict made for one delegate never admits another. The refused commit
/// records neither the allocation nor the kept answers.
#[test]
fn another_delegate_s_proven_entry_commits_nothing() {
    let db = db_with_bundle_weights(&[100, 50]);
    let reviewed = ProxyAllocationRequest {
        round_id: ROUND_ID.to_owned(),
        choices: vec![choice(7, 5_000)],
    };
    let chosen = ProxyAllocationRequest {
        round_id: ROUND_ID.to_owned(),
        choices: vec![choice(8, 5_000)],
    };
    let confirmed = preview(&db, &chosen, &early()).unwrap();
    assert_eq!(
        kind(commit(
            &db,
            &chosen,
            &confirmed,
            &proven(&reviewed),
            &early(),
            &[1, 2],
            &[(1, Decision::Choice(1), 2), (2, Decision::Skipped, 2)],
            &HOTKEY_SECRET,
        )),
        ProxyDelegationErrorKind::CannotVerify
    );
    assert!(!committed(&db));
    assert!(db.ballot_intents(ROUND_ID).unwrap().is_empty());
}

/// A commit takes the round's timing from the host, as a preview does: it
/// is refused without it and after the vote end, and a host now inside the
/// last-moment window plans another layout than the one confirmed.
#[test]
fn a_commit_needs_the_round_s_timing_before_its_vote_end() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    let confirmed = preview(&db, &request(), &early()).unwrap();
    for (case, host, expected) in [
        (
            "no ceremony start",
            RoundHostContext::timing_only(10, None, Some(VOTE_END)),
            ProxyDelegationErrorKind::Other,
        ),
        (
            "no vote end",
            RoundHostContext::timing_only(10, Some(0), None),
            ProxyDelegationErrorKind::Other,
        ),
        (
            "an ended vote",
            RoundHostContext::timing_only(VOTE_END, Some(0), Some(VOTE_END)),
            ProxyDelegationErrorKind::VoteEnded,
        ),
        (
            "the last-moment window opened",
            RoundHostContext::timing_only(VOTE_END - 1, Some(0), Some(VOTE_END)),
            ProxyDelegationErrorKind::PlanChanged,
        ),
    ] {
        assert_eq!(
            kind(commit(
                &db,
                &request(),
                &confirmed,
                &proven(&request()),
                &host,
                &FIXTURE_ROSTER,
                &[],
                &HOTKEY_SECRET,
            )),
            expected,
            "{case}"
        );
        assert!(!committed(&db), "{case}");
    }
}

#[test]
fn a_request_the_wallet_cannot_fund_or_read_is_refused() {
    let db = answered_db_with_bundle_weights(&[1]);
    assert_eq!(
        kind(preview(&db, &request(), &early())),
        ProxyDelegationErrorKind::NotEnoughVotingPower,
        "two delegates need two ballots"
    );

    let mut misnamed = request();
    misnamed.round_id = "01".to_owned();
    assert_eq!(
        kind(preview(&db, &misnamed, &early())),
        ProxyDelegationErrorKind::Other
    );
}

#[test]
fn the_status_view_needs_the_round_s_complete_ballot_list() {
    let db = answered_db_with_bundle_weights(&[100, 50]);
    let incomplete = DelegateBallotList::new(ROUND_ID).unwrap();
    assert_eq!(
        kind(status(&db, ROUND_ID, &incomplete, ProxyRoundPhase::Active)),
        ProxyDelegationErrorKind::Other
    );
    let mut other_round = DelegateBallotList::new(&"02".repeat(32)).unwrap();
    other_round.add_page(b"{}").unwrap();
    assert_eq!(
        kind(status(&db, ROUND_ID, &other_round, ProxyRoundPhase::Active)),
        ProxyDelegationErrorKind::Other
    );
    assert_eq!(
        status(&db, ROUND_ID, &no_ballots(), ProxyRoundPhase::Active).unwrap(),
        None,
        "no allocation yet"
    );
}
