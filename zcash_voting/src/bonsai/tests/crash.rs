//! Kills a real wallet process at each step and checks that the next one
//! finishes the same delegation.

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use super::{
    fixtures::{assert_no_secret, open, save, unproved, TestFolder, Voter},
    submission::{accepted, assert_confirmed_at_7, no_receipt, receipt, Servers, Wallet},
};
use crate::{
    bonsai::{
        kept_transaction::{keep_transaction, load_transaction},
        prepare_delegation, warm_proving_key, DelegationProgress, DelegationTransaction, SendReply,
    },
    types::Network,
};

/// Ends this process at once, as `kill -9` does.
pub(super) fn die() -> ! {
    let _ = Command::new("kill")
        .args(["-9", &std::process::id().to_string()])
        .status();
    unreachable!("the process was killed")
}

/// Starts [`wallet_process`] on the database in `folder` and waits until it is
/// about to do `step`.
fn start(step: &str, folder: &Path) -> Child {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "bonsai::tests::crash::wallet_process"])
        .args(["--ignored", "--nocapture"])
        .env("BONSAI_CRASH_STEP", step)
        .env("BONSAI_CRASH_DB", database(folder))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap() == "ready"), "{step}");
    child
}

fn database(folder: &Path) -> String {
    folder.join("voting.sqlite").to_str().unwrap().to_string()
}

#[tokio::test]
#[ignore = "started and killed by the other tests in this file"]
async fn wallet_process() {
    let (Ok(step), Ok(path)) = (
        std::env::var("BONSAI_CRASH_STEP"),
        std::env::var("BONSAI_CRASH_DB"),
    ) else {
        return;
    };
    let voter = Voter::new();
    let request = voter.request();
    let round_id = &voter.round.vote_round_id;
    let die_at = match step.as_str() {
        "look up" => Some(1),
        "send" => Some(3),
        _ => None,
    };
    let wallet = Wallet::with_servers(&path, Servers::dying_at(die_at));
    if step == "prove" {
        warm_proving_key().unwrap();
    }
    println!("\nready");
    match step.as_str() {
        "prove" => drop(prepare_delegation(&wallet.db, &request, None)),
        "keep" => {
            keep_transaction(
                &wallet.db,
                Network::Regtest,
                &voter.round,
                &unproved(&request, 1),
                None,
            )
            .unwrap();
        }
        "save" => {
            save(&wallet.db, &request, 1).unwrap();
        }
        "look up" | "send" => {
            let transaction = save(&wallet.db, &request, 1).unwrap();
            wallet.servers.will_answer([no_receipt(), no_receipt()]);
            let _ = wallet.advance(&transaction).await;
        }
        "confirm" => {
            let transaction = load_transaction(&wallet.db, round_id).unwrap().unwrap();
            wallet.servers.will_answer([receipt(round_id)]);
            wallet.advance(&transaction).await.unwrap();
        }
        _ => panic!("unknown step {step}"),
    }
    die()
}

fn count(wallet: &Wallet, table: &str) -> u32 {
    let query = format!("SELECT COUNT(*) FROM {table}");
    let conn = wallet.db.conn();
    conn.query_row(&query, [], |row| row.get(0)).unwrap()
}

/// Continues after the crash as an app would, up to a confirmed VAN.
/// `another_proof` stands in for the proof of a wallet that must start over.
async fn finish(folder: &Path, another_proof: u8) -> DelegationTransaction {
    let wallet = Wallet::open(&database(folder));
    let voter = Voter::new();
    let kept = load_transaction(&wallet.db, &voter.round.vote_round_id).unwrap();
    let transaction = save(&wallet.db, &voter.request(), another_proof).unwrap();
    assert!(kept.is_none_or(|kept| kept == transaction));
    wallet
        .servers
        .will_answer([no_receipt(), no_receipt(), accepted()]);
    let progress = wallet.advance(&transaction).await.unwrap();
    if progress == DelegationProgress::Sent(SendReply::Accepted) {
        let sent = wallet.servers.posts.lock().unwrap()[0].1.clone();
        assert_eq!(sent, transaction.request_json());
        let wallet = Wallet::open(&database(folder));
        wallet
            .servers
            .will_answer([receipt(&voter.round.vote_round_id)]);
        assert_confirmed_at_7(wallet.advance(&transaction).await.unwrap());
    } else {
        assert_confirmed_at_7(progress);
    }
    assert_eq!(count(&wallet, "bundles"), 1);
    assert_eq!(count(&wallet, "bonsai_delegations"), 1);
    assert_no_secret(folder);
    transaction
}

#[tokio::test]
async fn a_wallet_killed_between_steps_finishes_the_same_delegation() {
    for step in ["keep", "save", "look up", "send"] {
        let folder = TestFolder::new();
        let status = start(step, folder.path()).wait().unwrap();
        assert_eq!(status.code(), None, "{step}: ended without being killed");
        let transaction = finish(folder.path(), 2).await;
        assert_eq!(transaction.proof[0], 1, "{step}: made another transaction");
    }
}

/// Kills at many moments, so that some land inside the database writes.
#[tokio::test]
async fn a_wallet_killed_while_saving_or_confirming_loses_nothing() {
    for step in ["save", "confirm"] {
        for moment in 0..25 {
            let folder = TestFolder::new();
            if step == "confirm" {
                save(&open(&database(folder.path())), &Voter::new().request(), 1).unwrap();
            }
            let mut child = start(step, folder.path());
            std::thread::sleep(Duration::from_micros(200 * moment));
            child.kill().unwrap();
            child.wait().unwrap();
            finish(folder.path(), 2).await;
        }
    }
}

#[tokio::test]
#[ignore = "makes real proofs; run in release"]
async fn a_wallet_killed_while_proving_starts_over() {
    let folder = TestFolder::new();
    let mut child = start("prove", folder.path());
    std::thread::sleep(Duration::from_millis(200));
    child.kill().unwrap();
    child.wait().unwrap();
    let round_id = Voter::new().round.vote_round_id;
    assert_eq!(
        load_transaction(&open(&database(folder.path())), &round_id).unwrap(),
        None
    );
    finish(folder.path(), 2).await;
}
