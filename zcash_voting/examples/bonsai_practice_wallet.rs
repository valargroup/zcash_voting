//! One made-up voter's wallet for the vote chain's Bonsai practice vote.
//!
//! Checks the address list and delegates, then `RoundDriver` casts the votes and
//! hands every share to helper servers. The wallet ends without waiting for them
//! unless `stay_open` is set. It can be killed at any moment and started again on
//! the same database. Prints one line per step.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::Deserialize;
use serde_json::Value;
use vote_commitment_tree_client::transport::Transport;
use zcash_voting::{
    bonsai::{
        prepare_delegation, BonsaiDelegationClient, BonsaiDelegationRequest, BonsaiKeyMode,
        BonsaiSpendingKey, DelegationProgress, RoundAddressList, RoundSetup, SendReply,
        VerifiedAddressList,
    },
    config::AuthenticatedRound,
    session::Decision,
    storage::VotingDb,
    types::{Network, VotingHotkey, VotingRoundParams},
    BallotIntent, ChainAdvancePolicy, ChainSubmissionClientConfig, ChainSubmissionControl,
    ChainSubmissionResult, HelperClient, HelperHealth, HyperTransport, NoopShareTrackingReporter,
    ProposalRosterEntry, RoundBinding, RoundDriveEvent, RoundDriveReporterBridge, RoundDriver,
    RoundExecutor, RoundHostContext, RoundHostSourceBridge, RoundStepProgress, ShareTrackingDriver,
    ShareTrackingHostContext, ShareTrackingHostSourceBridge,
};
use zeroize::Zeroizing;

const RETRY: Duration = Duration::from_secs(1);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
struct Config {
    servers: Vec<String>,
    vote_chain_id: String,
    /// What the app's signed settings say about the round.
    round_id: String,
    ea_pk: String,
    address_list: String,
    database: String,
    /// Secret and public key of a regular-mode address, in hex.
    bonsai_key: [String; 2],
    voting_hotkey: String,
    /// The chosen option for each question.
    choices: BTreeMap<u32, u32>,
    /// Votes only when this many seconds are left.
    vote_when_left: Option<u64>,
    /// Helper servers that take the shares.
    helpers: Vec<String>,
    /// Watches the shares the helpers hold until every one is confirmed.
    #[serde(default)]
    stay_open: bool,
}

fn bytes<const N: usize>(text: &str) -> Result<[u8; N]> {
    let bytes = hex::decode(text)?;
    bytes.try_into().map_err(|_| "wrong length".into())
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.expect("a clock after 1970").as_secs()
}

fn number(value: &Value) -> Result<u64> {
    let text = value.as_str().and_then(|text| text.parse().ok());
    value.as_u64().or(text).ok_or("not a number".into())
}

fn base64_field(round: &Value, name: &str) -> Result<[u8; 32]> {
    let text = round[name].as_str().ok_or(name)?;
    BASE64.decode(text)?.try_into().map_err(|_| name.into())
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        println!("stopped: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let path = std::env::args().nth(1).ok_or("a configuration file")?;
    let config: Config = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let signed_round = AuthenticatedRound {
        round_id: config.round_id.clone(),
        ea_pk: hex::decode(&config.ea_pk)?,
    };
    let (setup, ceremony_start) = download_round(&config).await?;
    let list = RoundAddressList::authenticate(&signed_round, &config.vote_chain_id, &setup)?;
    let list = VerifiedAddressList::verify(&std::fs::read(&config.address_list)?, &list)?;
    println!("address list checked");

    let [secret, public_key] = &config.bonsai_key;
    let spending_key = BonsaiSpendingKey::new(
        BonsaiKeyMode::Regular,
        Zeroizing::new(bytes(secret)?),
        bytes(public_key)?,
    )?;
    let voting_hotkey =
        VotingHotkey::from_stored_secret(&hex::decode(&config.voting_hotkey)?, Network::Regtest)?;
    let db = VotingDb::open(&config.database)?;
    db.set_wallet_id("practice");
    let db = Arc::new(db);
    prepare_delegation(
        &db,
        &BonsaiDelegationRequest {
            spending_key: &spending_key,
            voting_hotkey: &voting_hotkey,
            vote_chain_id: &config.vote_chain_id,
            round: &VotingRoundParams {
                vote_round_id: config.round_id.clone(),
                snapshot_height: 1,
                ea_pk: signed_round.ea_pk,
                nc_root: setup.nc_root.to_vec(),
                nullifier_imt_root: setup.nullifier_imt_root.to_vec(),
            },
            address_list: &list,
        },
        None,
    )?;
    println!("delegation saved");

    delegate(&config, &db).await?;
    println!("delegation confirmed");
    wait_until_voting(&config, setup.vote_end_time).await;
    vote(&config, &db, ceremony_start, setup.vote_end_time).await
}

async fn wait_until_voting(config: &Config, vote_end: u64) {
    while config
        .vote_when_left
        .is_some_and(|left| now() + left < vote_end)
    {
        tokio::time::sleep(RETRY).await;
    }
}

/// The servers are not trusted: the round's setup is checked against the
/// signed round ID. Also returns when the round was created.
async fn download_round(config: &Config) -> Result<(RoundSetup, u64)> {
    let (server, id) = (&config.servers[0], &config.round_id);
    let url = format!("{server}/shielded-vote/v1/round/{id}");
    let response = tokio::task::spawn_blocking(move || HyperTransport::new().get(&url)).await??;
    let round = &serde_json::from_slice::<Value>(&response.body)?["round"];
    let setup = RoundSetup {
        created_at_height: number(&round["created_at_height"])?,
        snapshot_blockhash: base64_field(round, "snapshot_blockhash")?,
        proposals_hash: base64_field(round, "proposals_hash")?,
        vote_end_time: number(&round["vote_end_time"])?,
        nullifier_imt_root: base64_field(round, "nullifier_imt_root")?,
        nc_root: base64_field(round, "nc_root")?,
        address_list_root: base64_field(round, "address_list_root")?,
        address_list_size: number(&round["address_list_size"])?,
    };
    Ok((setup, number(&round["created_at_time"])?))
}

fn chain_config(config: &Config) -> ChainSubmissionClientConfig {
    ChainSubmissionClientConfig::for_network(Network::Regtest, config.servers.clone())
        .with_vote_chain_id(config.vote_chain_id.clone())
}

async fn delegate(config: &Config, db: &Arc<VotingDb>) -> Result<()> {
    let transport = Arc::new(HyperTransport::new());
    let client = BonsaiDelegationClient::new(db.clone(), transport, chain_config(config))?;
    let round_id = bytes(&config.round_id)?;
    let mut refusals = 0;
    loop {
        let control = ChainSubmissionControl::new(0);
        match client.advance_delegation(round_id, &control).await {
            Ok(DelegationProgress::InBlock(ChainSubmissionResult::Confirmed(_))) => return Ok(()),
            Ok(DelegationProgress::InBlock(other)) => return Err(format!("{other:?}").into()),
            Ok(DelegationProgress::Sent(SendReply::Refused(reason))) => {
                refusals += 1;
                if refusals == 5 {
                    return Err(format!("delegation refused: {reason}").into());
                }
            }
            Ok(DelegationProgress::Cancelled) => return Err("cancelled".into()),
            Ok(DelegationProgress::Sent(reply)) => println!("delegation sent: {reply:?}"),
            Err(error) => println!("trying again: {error}"),
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Votes as an Ironwood wallet does, with the delegation already confirmed.
/// Prints who holds each share and when it is due.
async fn vote(
    config: &Config,
    db: &Arc<VotingDb>,
    ceremony_start: u64,
    vote_end: u64,
) -> Result<()> {
    let transport = Arc::new(HyperTransport::new());
    let helpers = HelperClient::new(transport.clone(), HelperHealth::default());
    let tracking_helpers = helpers.clone();
    let proposals = config
        .choices
        .keys()
        .map(|&proposal_id| ProposalRosterEntry {
            proposal_id,
            num_options: 3,
        });
    let executor = RoundExecutor::with_transport(
        db.clone(),
        transport.clone(),
        chain_config(config),
        helpers,
    )?
    .with_binding(RoundBinding {
        round_id: config.round_id.clone(),
        network: Network::Regtest,
        proposals: proposals.collect(),
        hotkey_secret: Some(Zeroizing::new(hex::decode(&config.voting_hotkey)?)),
    })?
    .with_tree_transport(transport);
    let choices = config.choices.iter();
    let ballot: Vec<_> = choices
        .map(|(&proposal_id, &choice)| BallotIntent {
            proposal_id,
            decision: Decision::Choice(choice),
        })
        .collect();
    executor.set_ballot_intents(&ballot)?;
    let host = RoundHostSourceBridge::new(|| RoundHostContext {
        configured_helper_urls: config.helpers.clone(),
        now_seconds: now(),
        ceremony_start_seconds: Some(ceremony_start),
        vote_end_time_seconds: Some(vote_end),
        vote_tree_node_urls: config.servers.clone(),
        delegation: None,
        chain_policy: ChainAdvancePolicy::default(),
        max_proof_concurrency: 3,
    });
    let control = ChainSubmissionControl::new(0);
    let steps = RoundDriveReporterBridge::new(|event| match event {
        RoundDriveEvent::StepProgress {
            progress: RoundStepProgress::HelperPlansPrepared(_),
            ..
        } => println!("votes saved"),
        RoundDriveEvent::StepProgress {
            progress: RoundStepProgress::ChainOutcome(ChainSubmissionResult::Confirmed(_)),
            ..
        } => println!("votes confirmed"),
        _ => {}
    });
    let report = RoundDriver::new(&executor)
        .run(&host, &control, &steps)
        .await;
    for failure in &report.failures {
        println!("failure: {failure:?}");
    }
    for share in db.get_share_delegations(&config.round_id)? {
        println!(
            "share {} {} {} {}",
            share.proposal_id,
            hex::encode(&share.nullifier),
            share.submit_at,
            share.sent_to_urls.join(",")
        );
    }
    println!("finished: {:?}", report.quiescence);
    if config.stay_open {
        let host = ShareTrackingHostSourceBridge::new(|| ShareTrackingHostContext {
            configured_helper_urls: config.helpers.clone(),
            now_seconds: now(),
            vote_end_time_seconds: Some(vote_end),
        });
        let report = ShareTrackingDriver::new(db, &tracking_helpers, &config.round_id)
            .run(&host, &control, &NoopShareTrackingReporter {})
            .await;
        println!(
            "tracked: {:?}, sent again: {}",
            report.quiescence,
            report.resubmitted.len()
        );
    }
    Ok(())
}
