//! The round's delegate ballot list is read from one answer of the bytes the
//! host fetched: the whole list, only the round's ballots, in ascending
//! order.

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::json;

use super::fixtures::ROUND_ID;
use crate::{
    proxy::{delegate_ballots_path, DelegateBallotList},
    wire::{ProxyDelegationError, ProxyDelegationErrorKind},
};

/// The fixture round's id as the REST API encodes it.
fn round_b64(round_id: &str) -> String {
    BASE64_STANDARD.encode(hex::decode(round_id).unwrap())
}

/// One `DelegateBallotRecord` of `round_id`.
fn ballot(round_id: &str, delegate_index: u32, options: &[u32]) -> serde_json::Value {
    json!({
        "vote_round_id": round_b64(round_id),
        "delegate_index": delegate_index,
        "options": options,
        "height": 40,
    })
}

/// An answer holding `ballots` of the fixture round, continuing after
/// `next`.
fn answer(ballots: &[(u32, &[u32])], next: u32) -> Vec<u8> {
    let ballots: Vec<_> = ballots
        .iter()
        .map(|(delegate_index, options)| ballot(ROUND_ID, *delegate_index, options))
        .collect();
    let mut answer = json!({ "ballots": ballots });
    if next != 0 {
        answer["next_start_after"] = json!(next);
    }
    answer.to_string().into_bytes()
}

/// Whether `result` failed as an ordinary malformed input.
fn refused(result: Result<DelegateBallotList, ProxyDelegationError>) -> bool {
    matches!(
        result,
        Err(ProxyDelegationError {
            kind: ProxyDelegationErrorKind::Other,
            ..
        })
    )
}

#[test]
fn the_whole_list_is_read_from_one_answer() {
    assert_eq!(
        delegate_ballots_path(ROUND_ID),
        format!("/shielded-vote/v1/delegate-ballots/{ROUND_ID}?limit=2000")
    );
    let list = DelegateBallotList::from_response(
        ROUND_ID,
        &answer(&[(2, &[1, 0]), (5, &[0, 2]), (9, &[3, 3])], 0),
    )
    .unwrap();
    assert_eq!(list.options(2), Some(&[1, 0][..]));
    assert_eq!(list.options(9), Some(&[3, 3][..]));
    assert_eq!(list.options(3), None);
    let empty = DelegateBallotList::from_response(ROUND_ID, b"{}").unwrap();
    assert_eq!(empty.options(1), None);
}

#[test]
fn fields_the_contract_does_not_define_are_ignored() {
    let mut record = ballot(ROUND_ID, 4, &[1]);
    record["signature"] = json!("ignored");
    let list = DelegateBallotList::from_response(
        ROUND_ID,
        json!({ "ballots": [record], "total": 1 })
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    assert_eq!(list.options(4), Some(&[1][..]));
}

#[test]
fn an_answer_that_could_skip_or_garble_a_ballot_is_refused() {
    let other_round = "02".repeat(32);
    let too_many: Vec<(u32, &[u32])> = (1..=2_001).map(|index| (index, &[1][..])).collect();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not JSON", b"ballots".to_vec()),
        (
            "another round's ballot",
            json!({ "ballots": [ballot(&other_round, 6, &[1])] })
                .to_string()
                .into_bytes(),
        ),
        ("descending", answer(&[(8, &[1]), (7, &[1])], 0)),
        ("a repeated delegate", answer(&[(8, &[1]), (8, &[1])], 0)),
        ("no options", answer(&[(8, &[])], 0)),
        ("an answer that continues", answer(&[(8, &[1])], 8)),
        ("more than 2,000 ballots", answer(&too_many, 0)),
    ];
    for (case, bytes) in cases {
        assert!(
            refused(DelegateBallotList::from_response(ROUND_ID, &bytes)),
            "{case}"
        );
    }
}

#[test]
fn a_list_needs_a_canonical_round_id() {
    assert!(DelegateBallotList::from_response("01", b"{}").is_err());
    assert!(DelegateBallotList::from_response(&"0A".repeat(32), b"{}").is_err());
}
