//! Whether a round offers proxy delegation to this wallet (contract §11.4).
//! Hosts pass the chain's answers as fetched bytes.
//!
//! This only decides what the wallet offers. The chain rejects a batch for a
//! round that is not a proxy round without spending the VAN, so a lying RPC
//! server can at most show or hide the option.

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde::Deserialize;

use crate::{
    config::WalletCapabilities,
    proxy::PROXY_DELEGATION_ENABLED,
    round_planning::vote_phase_holds_proxy_batch,
    share_tracking::lowest_bundle_with_vote_share_plan,
    storage::VotingDb,
    types::validate_vote_round_id_hex,
    vote_work::RoundHostContext,
    wire::{
        GovNullifierProof, ProxyAvailability, ProxyAvailabilityKind, ProxyDelegationError,
        ProxyDelegationErrorKind,
    },
};

/// The [`WalletCapabilities::proxy_delegation`] version this build
/// implements.
pub const PROXY_DELEGATION_WALLET_VERSION: &str = "v1";

/// The chain's `proxy_delegation_version` (capability field 4) this build
/// implements: tag 0x09 with 8 DC slots, and the delegate messages.
pub const PROXY_DELEGATION_CHAIN_VERSION: u32 = 1;

/// Capability field 5 fingerprints of this build's circuits, BLAKE2b-256 of
/// each pinned verifying key in lowercase hex (contract §10).
pub const CIRCUIT_FINGERPRINTS: [(&str, &str); 4] = [
    (
        "zkp1",
        "e1773ecd2eb8531cc54c1df5b935a978788ef4eea4949cb45a00edf550ecee81",
    ),
    (
        "zkp2",
        "95d9d97b0818ffe3f355bf0656aed154dbbffd9bfde4158766aac0bc4977595d",
    ),
    (
        "zkp3",
        "e7165da431d5c6f8396d082aba6abfd0213c567071ca4435b38d092242cc4837",
    ),
    (
        "zkp4",
        "4ec7e24b9bbf275807a613d3d3ea94cfae215083b7aa91374b79de52bf7d35aa",
    ),
];

/// The chain's answers and the host's proofs [`availability`] reads.
#[derive(Clone, Copy, Debug)]
pub struct ProxyAvailabilityInputs<'a> {
    /// What this wallet build advertises.
    pub wallet_capabilities: &'a WalletCapabilities,
    /// The body of `GET /shielded-vote/v1/protocol-capabilities`.
    pub protocol_capabilities: &'a [u8],
    /// The `round` object of `GET /shielded-vote/v1/round/{round_id}`, as
    /// the host already holds it for the round's other calls.
    pub vote_round: &'a [u8],
    /// The body of `GET /shielded-vote/v1/proxy-delegation-params` (404 on a
    /// chain without the feature). Read only once the round offers it.
    pub proxy_delegation_params: Option<&'a [u8]>,
    /// The participation reader's governance nullifier verdict.
    pub gov_nullifiers: GovNullifierProof,
}

/// Whether this build and the round offer proxy delegation: the checks of
/// [`availability`] that need no fetch, of `wallet_capabilities` and of
/// `vote_round`, the round JSON as [`ProxyAvailabilityInputs::vote_round`]
/// takes it. While it is false, [`availability`] answers `Unsupported` for
/// any chain answers, so a host fetches the protocol capabilities and the
/// proxy params only once it is true. Fails for a malformed round, or one
/// about another round, as [`availability`] does.
pub fn offered(
    wallet_capabilities: &WalletCapabilities,
    vote_round: &[u8],
    round_id: &str,
) -> Result<bool, ProxyDelegationError> {
    offered_in(
        PROXY_DELEGATION_ENABLED,
        wallet_capabilities,
        vote_round,
        round_id,
    )
}

/// [`offered`] for a build where the feature is `build_enabled`.
pub(crate) fn offered_in(
    build_enabled: bool,
    wallet_capabilities: &WalletCapabilities,
    vote_round: &[u8],
    round_id: &str,
) -> Result<bool, ProxyDelegationError> {
    validate_vote_round_id_hex(round_id)?;
    Ok(wallet_supports(build_enabled, wallet_capabilities) && round_offers(vote_round, round_id)?)
}

/// Whether the current wallet may preview and commit a new allocation in
/// `round_id`: the first contract §11.4 result that applies, in the order
/// `Unsupported` (build, chain fields 4 and 5, or round flag), `Paused`,
/// `AlreadyVoted`, `TimingUnavailable`, `VoteEnded`, `Available`.
///
/// `AlreadyVoted` has `used_elsewhere = false` for a cast on the wire,
/// hashless or confirmed, or a saved vote share plan (not an undispatched
/// vote without one, since a commit holds its bundle), and `true` for spent
/// governance nullifiers with no local broadcast evidence. Writes nothing.
/// Fails with [`ProxyDelegationErrorKind::CannotVerify`] when that check
/// needs an unavailable nullifier proof, and otherwise for malformed inputs
/// or an answer about another round.
pub fn availability(
    db: &VotingDb,
    round_id: &str,
    inputs: &ProxyAvailabilityInputs<'_>,
    host: &RoundHostContext,
) -> Result<ProxyAvailability, ProxyDelegationError> {
    evaluate_availability(PROXY_DELEGATION_ENABLED, db, round_id, inputs, host)
}

/// [`availability`] for a build where the feature is `build_enabled`.
pub(crate) fn evaluate_availability(
    build_enabled: bool,
    db: &VotingDb,
    round_id: &str,
    inputs: &ProxyAvailabilityInputs<'_>,
    host: &RoundHostContext,
) -> Result<ProxyAvailability, ProxyDelegationError> {
    validate_vote_round_id_hex(round_id)?;
    if !wallet_supports(build_enabled, inputs.wallet_capabilities)
        || !chain_supports(inputs.protocol_capabilities)?
        || !round_offers(inputs.vote_round, round_id)?
    {
        return Ok(ProxyAvailabilityKind::Unsupported.into());
    }
    let params = inputs.proxy_delegation_params.ok_or_else(|| {
        ProxyDelegationError::other("the chain's proxy delegation params are missing")
    })?;
    if chain_paused(params)? {
        return Ok(ProxyAvailabilityKind::Paused.into());
    }
    if let Some(already_voted) = already_voted(db, round_id, inputs.gov_nullifiers)? {
        return Ok(already_voted);
    }
    let (Some(_), Some(vote_end)) = (host.ceremony_start_seconds, host.vote_end_time_seconds)
    else {
        return Ok(ProxyAvailabilityKind::TimingUnavailable.into());
    };
    if host.now_seconds >= vote_end {
        return Ok(ProxyAvailabilityKind::VoteEnded.into());
    }
    Ok(ProxyAvailabilityKind::Available.into())
}

/// Whether a build where the feature is `build_enabled` offers it with
/// `wallet_capabilities`.
fn wallet_supports(build_enabled: bool, wallet_capabilities: &WalletCapabilities) -> bool {
    build_enabled
        && wallet_capabilities
            .proxy_delegation
            .iter()
            .any(|version| version == PROXY_DELEGATION_WALLET_VERSION)
}

/// Whether the chain's capabilities offer the proxy delegation version and
/// circuits this build implements.
fn chain_supports(protocol_capabilities: &[u8]) -> Result<bool, ProxyDelegationError> {
    let capabilities: ProtocolCapabilitiesWire = serde_json::from_slice(protocol_capabilities)
        .map_err(|error| {
            ProxyDelegationError::other(format!("the protocol capabilities are not valid: {error}"))
        })?;
    if capabilities.proxy_delegation_version != PROXY_DELEGATION_CHAIN_VERSION {
        return Ok(false);
    }
    Ok(CIRCUIT_FINGERPRINTS.iter().all(|(name, compiled)| {
        let mut published = capabilities
            .circuit_fingerprints
            .iter()
            .filter(|fingerprint| fingerprint.name == *name)
            .peekable();
        published.peek().is_some()
            && published.all(|fingerprint| {
                BASE64_STANDARD
                    .decode(&fingerprint.vk_blake2b)
                    .is_ok_and(|bytes| hex::encode(bytes) == *compiled)
            })
    }))
}

/// Whether `vote_round`, round `round_id`'s JSON, has the proxy flag.
fn round_offers(vote_round: &[u8], round_id: &str) -> Result<bool, ProxyDelegationError> {
    let round: VoteRoundWire = serde_json::from_slice(vote_round)
        .map_err(|error| ProxyDelegationError::other(format!("the round is not valid: {error}")))?;
    let answered = BASE64_STANDARD
        .decode(&round.vote_round_id)
        .map(hex::encode)
        .unwrap_or_default();
    if answered != round_id {
        return Err(ProxyDelegationError::other(format!(
            "the round is not round {round_id}'s"
        )));
    }
    Ok(round
        .proxy_delegation
        .is_some_and(|proxy_delegation| proxy_delegation.enabled))
}

/// Whether the chain's params pause new DCs.
fn chain_paused(params: &[u8]) -> Result<bool, ProxyDelegationError> {
    let response: ProxyParamsResponseWire = serde_json::from_slice(params).map_err(|error| {
        ProxyDelegationError::other(format!(
            "the proxy delegation params are not valid: {error}"
        ))
    })?;
    Ok(response.params.is_some_and(|params| params.proxy_dc_paused))
}

/// The `AlreadyVoted` result that applies, if any; see [`availability`].
fn already_voted(
    db: &VotingDb,
    round_id: &str,
    gov_nullifiers: GovNullifierProof,
) -> Result<Option<ProxyAvailability>, ProxyDelegationError> {
    let cast = db
        .vote_phases(round_id)?
        .into_iter()
        .any(|(_, _, phase)| vote_phase_holds_proxy_batch(phase));
    if cast || lowest_bundle_with_vote_share_plan(&db.conn(), round_id, &db.wallet_id())?.is_some()
    {
        return Ok(Some(ProxyAvailabilityKind::AlreadyVoted.into()));
    }
    match gov_nullifiers {
        GovNullifierProof::Unspent => Ok(None),
        GovNullifierProof::Unavailable => Err(ProxyDelegationError::new(
            ProxyDelegationErrorKind::CannotVerify,
            "the account's governance nullifiers could not be proven unspent",
        )),
        GovNullifierProof::Spent => Ok(db
            .delegation_broadcast_evidence(round_id, None)?
            .is_none()
            .then_some(ProxyAvailability {
                kind: ProxyAvailabilityKind::AlreadyVoted,
                used_elsewhere: true,
            })),
    }
}

/// `QueryProtocolCapabilitiesResponse`, zero values omitted. Only fields 4
/// and 5 are read.
#[derive(Deserialize)]
struct ProtocolCapabilitiesWire {
    #[serde(default)]
    proxy_delegation_version: u32,
    #[serde(default)]
    circuit_fingerprints: Vec<CircuitFingerprintWire>,
}

/// One `CircuitFingerprint`, its `vk_blake2b` in standard Base64.
#[derive(Deserialize)]
struct CircuitFingerprintWire {
    #[serde(default)]
    name: String,
    #[serde(default)]
    vk_blake2b: String,
}

/// The fields of `VoteRound` availability reads: the round's id and proxy
/// state.
#[derive(Deserialize)]
struct VoteRoundWire {
    /// Standard Base64.
    #[serde(default)]
    vote_round_id: String,
    /// Field 31, written only for rounds created with the proxy flag.
    #[serde(default)]
    proxy_delegation: Option<ProxyRoundStateWire>,
}

/// `ProxyDelegationRoundState`; only `enabled` is read.
#[derive(Deserialize)]
struct ProxyRoundStateWire {
    #[serde(default)]
    enabled: bool,
}

/// `QueryProxyDelegationParamsResponse`; only the pause is read.
#[derive(Deserialize)]
struct ProxyParamsResponseWire {
    params: Option<ProxyParamsWire>,
}

/// The fields of `ProxyDelegationParams` availability reads.
#[derive(Deserialize)]
struct ProxyParamsWire {
    #[serde(default)]
    proxy_dc_paused: bool,
}
