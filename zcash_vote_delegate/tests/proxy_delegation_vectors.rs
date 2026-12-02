//! Checks the committed golden vectors, `test-vectors/proxy_delegation_v1.json`
//! (contracts-v1 §13).
//!
//! Every case's expected outputs are recomputed from its inputs through the
//! crate's public API, so the file cannot drift from the code.
//! `rewrite_expected_outputs` rewrites the file after a contract change; run
//! it only through `make delegate-vectors`.

mod vectors;

use std::sync::LazyLock;

use serde_json::Value;
use vectors::{cases, decode_hex, model::*, render, COMMITTED_VECTORS, VECTOR_FILE_PATH};
use zcash_vote_delegate::ProxyDelegateEntry;

/// Environment variable that allows the writer test to rewrite the file.
const WRITE_VECTORS_ENV: &str = "ZCASH_VOTE_DELEGATE_WRITE_VECTORS";

/// The committed file, parsed once.
static COMMITTED: LazyLock<VectorFile> =
    LazyLock::new(|| serde_json::from_str(COMMITTED_VECTORS).expect("the committed vectors parse"));

/// Asserts that `committed` equals `recomputed`, naming the first case or
/// field that differs. Every list of cases must be non-empty.
fn assert_same(path: &str, committed: &Value, recomputed: &Value) {
    match (committed, recomputed) {
        (Value::Array(committed), Value::Array(recomputed)) => {
            assert!(!committed.is_empty(), "{path} has no cases");
            assert_eq!(committed.len(), recomputed.len(), "{path}");
            for (committed, recomputed) in committed.iter().zip(recomputed) {
                let name = committed.get("name").and_then(Value::as_str).unwrap_or("-");
                assert_same(&format!("{path}/{name}"), committed, recomputed);
            }
        }
        (Value::Object(committed), Value::Object(recomputed))
            if !committed.contains_key("inputs") =>
        {
            assert!(committed.keys().eq(recomputed.keys()), "{path}");
            for (key, committed) in committed {
                assert_same(&format!("{path}/{key}"), committed, &recomputed[key]);
            }
        }
        _ => assert_eq!(committed, recomputed, "vector {path}"),
    }
}

/// Every expected output recomputes from its inputs, and the domain and
/// error tables are the crate's. Recomputing also checks that every error is
/// recorded as a bare name.
#[test]
fn every_case_recomputes_from_its_inputs() {
    assert_same(
        "",
        &serde_json::to_value(&*COMMITTED).unwrap(),
        &serde_json::to_value(cases::recompute(&COMMITTED)).unwrap(),
    );
}

/// The digest domains are prefix-free.
#[test]
fn domains_are_prefix_free() {
    assert_eq!(COMMITTED.domains.existing.len(), 3);
    assert!(COMMITTED.domains.prefix_free);
}

/// Every accepted entry value re-encodes byte for byte, and the section holds
/// each status.
#[test]
fn accepted_entry_values_reencode() {
    let mut statuses = Vec::new();
    for case in &COMMITTED.entry {
        let value = decode_hex(&case.inputs.value);
        let entry = ProxyDelegateEntry::decode(&value).unwrap();
        assert_eq!(entry.encode(), value, "{}", case.name);
        statuses.push(entry.status.code());
    }
    statuses.sort_unstable();
    statuses.dedup();
    assert_eq!(statuses, [0, 1, 2]);
}

/// The model reads and writes back every byte of the file, so no field
/// escapes the recompute test unseen.
#[test]
fn committed_vectors_round_trip_through_the_model() {
    assert_eq!(render(&*COMMITTED), COMMITTED_VECTORS);
}

/// Rewrites every expected output in the vector file from its inputs. Run
/// through `make delegate-vectors` after editing inputs, then review the diff
/// as a contract change.
#[test]
#[ignore = "rewrites test-vectors/proxy_delegation_v1.json; run `make delegate-vectors`"]
fn rewrite_expected_outputs() {
    assert_eq!(
        std::env::var(WRITE_VECTORS_ENV).as_deref(),
        Ok("1"),
        "set {WRITE_VECTORS_ENV}=1 (or run `make delegate-vectors`) to rewrite the vectors"
    );
    std::fs::write(VECTOR_FILE_PATH, render(&cases::recompute(&COMMITTED)))
        .expect("write the vector file");
}
