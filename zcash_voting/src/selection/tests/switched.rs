//! Snapshot eligibility and signed delegation after an Ironwood key switch.
use super::*;
use crate::{
    backend::pasta_curves::{
        group::{ff::PrimeField, GroupEncoding},
        pallas,
    },
    delegate::{self, DelegationLwdInputs, PrepareDelegationBundleParams, PreparedSigner},
    governance::BALLOT_DIVISOR as BALLOT,
    types::NoopProgressReporter,
};
use orchard::{
    keys::{FullViewingKey, SpendAuthorizingKey},
    note::ExtractedNoteCommitment,
    tree::MerkleHashOrchard,
};
use voting_circuits::delegation::{ImtProvider, SpacedLeafImtProvider};
use voting_crypto_deps::{
    incrementalmerkletree::{
        frontier::{CommitmentTree, Frontier},
        Retention,
    },
    rand::rngs::OsRng,
    zip32::AccountId,
};
use zcash_client_backend::data_api::WalletCommitmentTrees;
use zcash_primitives::merkle_tree::write_commitment_tree;

const HEIGHT: u32 = 12;
const NETWORK: Network = Network::Regtest;

#[derive(Clone, Copy)]
enum Receiver {
    Original,
    OriginalChange,
    Switched,
    Change,
}

use Receiver::*;

struct Snapshot(SpacedLeafImtProvider);

impl crate::pir::PirProofSource for Snapshot {
    fn circuit_root(&self) -> pallas::Base {
        self.0.root()
    }

    fn fetch_proofs(&self, nfs: &[pallas::Base]) -> anyhow::Result<Vec<crate::pir::ImtProofData>> {
        nfs.iter()
            .map(|nf| {
                let proof = self.0.non_membership_proof(*nf).unwrap();
                Ok(crate::pir::ImtProofData {
                    root: proof.root,
                    nf_bounds: proof.nf_bounds,
                    leaf_pos: proof.leaf_pos,
                    path: proof.path,
                })
            })
            .collect()
    }
}

struct Wallet {
    db: WalletDb<Connection, FixtureParams, SystemClock, OsRng>,
    account: String,
    tree: TreeState,
    root: Vec<u8>,
}

pub(in crate::selection) fn register_key(
    conn: &mut Connection,
    network: impl Parameters,
    account: AccountUuid,
    original: &FullViewingKey,
) -> FullViewingKey {
    // Mirror the SQLite switch fixture. The account retains ak and nk.
    let mut bytes = original.to_bytes();
    bytes[64..].copy_from_slice(&[7; 32]);
    let switched = FullViewingKey::from_bytes(&bytes).unwrap();
    WalletDb::from_connection(conn, network, SystemClock, OsRng)
        .set_switched_ironwood_key(account, &switched)
        .unwrap();
    switched
}

fn wallet(receipts: &[(Receiver, u64)]) -> Wallet {
    let mut conn = Connection::open_in_memory().unwrap();
    let (account, original) = setup_test_account(&mut conn, NETWORK);
    let account_ref = account_internal_id(&conn, &account);
    let switched = receipts
        .iter()
        .any(|(kind, _)| matches!(kind, Switched | Change))
        .then(|| register_key(&mut conn, NETWORK, account, &original));
    mark_scanned_through(&conn, 1, HEIGHT.into());
    let mut leaves = vec![];
    for (position, &(kind, value)) in receipts.iter().enumerate() {
        let tag = position as u8 + 1;
        let (key, scope) = match kind {
            Original => (&original, Scope::External),
            OriginalChange => (&original, Scope::Internal),
            Switched => (switched.as_ref().unwrap(), Scope::External),
            Change => (switched.as_ref().unwrap(), Scope::Internal),
        };
        let id = insert_note(
            &conn,
            account_ref,
            key,
            tag,
            HEIGHT,
            value,
            position as u64,
            ValuePool::Ironwood,
        );
        let mut note = test_note_with_version(key, tag, value, NoteVersion::V3);
        if !matches!(kind, Original) {
            let address = key.address_at(u32::from(tag), scope);
            note = orchard::Note::from_parts(
                address,
                note.value(),
                note.rho(),
                *note.rseed(),
                NoteVersion::V3,
            )
            .unwrap();
            conn.execute(
                "UPDATE ironwood_received_notes SET switched_recipient = ?1,
                recipient_key_scope = ?2, diversifier = ?3, nf = ?4 WHERE id = ?5",
                params![
                    matches!(kind, Switched | Change).then(|| address.to_raw_address_bytes()),
                    scope == Scope::Internal,
                    address.diversifier().as_array(),
                    note.nullifier(key).to_bytes(),
                    id
                ],
            )
            .unwrap();
        }
        leaves.push(MerkleHashOrchard::from_cmx(&ExtractedNoteCommitment::from(
            note.commitment(),
        )));
    }
    let mut frontier = Frontier::<MerkleHashOrchard, 32>::empty();
    let mut db = WalletDb::from_connection(conn, FixtureParams(NETWORK), SystemClock, OsRng);
    db.with_ironwood_tree_mut(|tree| {
        for &leaf in &leaves {
            tree.append(leaf, Retention::Marked)?;
            assert!(frontier.append(leaf));
        }
        tree.checkpoint(BlockHeight::from_u32(HEIGHT))?;
        Ok::<(), zcash_client_sqlite::error::SqliteClientError>(())
    })
    .unwrap();
    let mut encoded = vec![];
    write_commitment_tree(&CommitmentTree::from_frontier(&frontier), &mut encoded).unwrap();
    let tree = TreeState {
        height: HEIGHT.into(),
        network: "regtest".into(),
        ironwood_tree: hex::encode(encoded),
        ..Default::default()
    };
    Wallet {
        db,
        account: account.expose_uuid().to_string(),
        tree,
        root: frontier.root().to_bytes().to_vec(),
    }
}

#[test]
fn switched_snapshot_rejects_unknown_nu9_activation() {
    let mut conn = Connection::open_in_memory().unwrap();
    let (account, key) = setup_voting_account(&mut conn, NETWORK);
    let account_ref = account_internal_id(&conn, &account);
    insert_voting_note(&conn, account_ref, &key, 1, HEIGHT, BALLOT, 0);
    mark_scanned_through(&conn, 1, HEIGHT.into());
    let db = WalletDb::from_connection(conn, NETWORK, SystemClock, OsRng);
    assert!(matches!(
        select_snapshot_note_infos(&db, &account.expose_uuid().to_string(), HEIGHT.into()),
        Err(VotingError::InvalidInput { message }) if message.contains("NU9 activation height")
    ));
}

#[test]
fn registering_a_switched_key_reopens_the_snapshot_until_rescanned() {
    // The default regtest schedule has no NU9, so registration would skip the rescan.
    #[derive(Clone, Copy)]
    struct Nu9Regtest;
    impl Parameters for Nu9Regtest {
        fn network_type(&self) -> zcash_protocol::consensus::NetworkType {
            NETWORK.network_type()
        }

        fn activation_height(&self, nu: NetworkUpgrade) -> Option<BlockHeight> {
            match nu {
                NetworkUpgrade::Nu8 | NetworkUpgrade::Nu9 => Some(HEIGHT.into()),
                _ => NETWORK.activation_height(nu),
            }
        }
    }

    use crate::{SqliteWalletDbOpener, WalletDbOpener};
    let path = format!(
        "file:coverage-{}?mode=memory&cache=shared",
        uuid::Uuid::new_v4()
    );
    let mut conn = Connection::open(&path).unwrap();
    rusqlite::vtab::array::load_module(&conn).unwrap();
    let (account, original) = setup_test_account(&mut conn, NETWORK);
    let id = account.expose_uuid().to_string();
    let height = u64::from(HEIGHT);
    let account_ref = account_internal_id(&conn, &account);
    insert_note(
        &conn,
        account_ref,
        &original,
        2,
        HEIGHT,
        2 * BALLOT,
        1,
        ValuePool::Ironwood,
    );
    mark_scanned_through(&conn, 1, height);
    let opener = SqliteWalletDbOpener::new(&path, Nu9Regtest);
    let select = || {
        let db = opener.open_for_read().unwrap();
        select_notes_with_wallet_db(&db, NETWORK, &id, height, placeholder_tree_state(height))
    };
    assert_eq!(select().unwrap().notes[0].value_zatoshi, 2 * BALLOT);

    let switched = register_key(&mut conn, Nu9Regtest, account, &original);
    assert!(
        matches!(select(), Err(VotingError::InvalidInput { message })
        if message.contains("wallet is not synced to voting snapshot height"))
    );

    // Model the scanner finding a receipt and completing the reopened block.
    insert_voting_note(&conn, account_ref, &switched, 1, HEIGHT, BALLOT, 0);
    mark_scanned_through(&conn, 1, height);
    // Reopening a fork as stock Regtest loses the activation height.
    let unknown = SqliteWalletDbOpener::new(&path, NETWORK)
        .open_for_read()
        .unwrap();
    assert!(matches!(
        select_notes_with_wallet_db(&unknown, NETWORK, &id, height, placeholder_tree_state(height)),
        Err(VotingError::InvalidInput {message}) if message.contains("NU9 activation height")
    ));
    // A compact-only scan can finish the ordinary queue with missing payloads.
    assert!(
        matches!(select(), Err(VotingError::InvalidInput { message })
        if message.contains("hybrid history"))
    );
    conn.execute(
        "INSERT INTO hybrid_scanned_blocks (height, block_hash)
         SELECT height, hash FROM blocks WHERE height = ?1",
        [HEIGHT],
    )
    .unwrap();
    let selected = select().unwrap();
    assert_eq!(selected.notes.len(), 2);
    assert_eq!(selected.notes[0].value_zatoshi, BALLOT);
    assert_eq!(selected.notes[1].value_zatoshi, 2 * BALLOT);
}

#[test]
fn original_balance_needs_no_registered_switch_for_selection_or_signing() {
    let wallet = wallet(&[(Original, 2 * BALLOT), (OriginalChange, BALLOT)]);
    let notes = select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()).unwrap();
    let keys = delegate::load_account_keys(&wallet.db, &wallet.account).unwrap();
    let receiver = crate::zkp1::receiving_key(&notes[0], &NETWORK).unwrap();
    assert_eq!(keys.orchard_fvk_bytes, receiver.to_bytes());
    assert_eq!(notes.iter().map(|n| n.scope).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn partial_switch_counts_the_input_or_its_replacement_at_the_snapshot() {
    let mut conn = Connection::open_in_memory().unwrap();
    let (account, original) = setup_test_account(&mut conn, NETWORK);
    let switched = register_key(&mut conn, NETWORK, account, &original);
    let account_ref = account_internal_id(&conn, &account);
    let input = insert_note(
        &conn,
        account_ref,
        &original,
        1,
        HEIGHT - 1,
        3 * BALLOT,
        0,
        ValuePool::Ironwood,
    );
    insert_note(
        &conn,
        account_ref,
        &original,
        2,
        HEIGHT - 1,
        BALLOT,
        1,
        ValuePool::Ironwood,
    );
    let output = insert_voting_note(&conn, account_ref, &switched, 3, HEIGHT, 2 * BALLOT, 2);
    conn.execute(
        "INSERT INTO ironwood_received_note_spends (ironwood_received_note_id, transaction_id)
         SELECT ?1, transaction_id FROM ironwood_received_notes WHERE id = ?2",
        params![input, output],
    )
    .unwrap();
    mark_scanned_through(&conn, 1, HEIGHT.into());
    let db = WalletDb::from_connection(conn, FixtureParams(NETWORK), SystemClock, OsRng);
    let plan_at = |height: u32| {
        let notes =
            select_snapshot_note_infos(&db, &account.expose_uuid().to_string(), height.into())
                .unwrap();
        crate::note_bundling::canonical_note_bundle_plan_for_notes(
            &notes,
            crate::recoverable_bundle_policy_v1(),
        )
        .unwrap()
    };
    let before = plan_at(HEIGHT - 1);
    assert_eq!(before.eligible_weight, 4 * BALLOT);
    assert_eq!(before.bundles.len(), 1);
    let after = plan_at(HEIGHT);
    assert_eq!(after.eligible_weight, 3 * BALLOT);
    assert_eq!(after.bundles.len(), 1);
    assert_eq!(
        after.bundles[0]
            .iter()
            .map(|n| n.position)
            .collect::<Vec<_>>(),
        [1, 2]
    );
}

#[test]
fn mixed_wallet_recovers_the_ballot_lost_by_rounding_per_key() {
    let wallet = wallet(&[
        (Original, 3 * BALLOT + BALLOT / 2),
        (Switched, 2 * BALLOT + BALLOT / 2),
        (Change, BALLOT),
        (OriginalChange, BALLOT),
        (Original, BALLOT),
    ]);
    let mut notes = select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()).unwrap();
    let policy = crate::recoverable_bundle_policy_v1();
    let plan = |notes: &[NoteInfo]| {
        crate::note_bundling::canonical_note_bundle_plan_for_notes(notes, policy).unwrap()
    };
    let split = plan(&notes);
    assert_eq!(
        split
            .bundles
            .iter()
            .map(|bundle| bundle.iter().map(|n| n.position).collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        [vec![0, 1], vec![2, 3], vec![4]]
    );
    assert_eq!(split.eligible_weight, 9 * BALLOT);
    let preview =
        select_snapshot_notes(&wallet.db, &wallet.account, HEIGHT.into(), wallet.tree).unwrap();
    assert_eq!(preview.voting_note_infos(), notes);
    assert_eq!(
        crate::voting_power_with_policy(&preview, policy),
        split.eligible_weight
    );
    notes.push(notes[0].clone());
    notes.reverse();
    assert_eq!(plan(&notes), split);
}

#[test]
fn sub_ballot_receipts_pool_across_generations() {
    let wallet = wallet(&[(Original, 10_000_000), (Switched, 10_000_000)]);
    let notes = select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()).unwrap();
    let split = crate::note_bundling::canonical_note_bundle_plan_for_notes(
        &notes,
        crate::recoverable_bundle_policy_v1(),
    )
    .unwrap();
    assert_eq!(split.eligible_weight, BALLOT);
    assert_eq!(split.dropped_count, 0);
    assert_eq!(split.bundles.len(), 1);
}

#[test]
fn default_preview_and_saved_round_split_before_a_third_receiver() {
    // The three notes add up to four ballots. The first two receivers
    // contribute two whole ballots and the third contributes one.
    let wallet = wallet(&[
        (Original, 3 * BALLOT / 2),
        (Switched, 5 * BALLOT / 4),
        (Change, 5 * BALLOT / 4),
    ]);
    let preview =
        select_snapshot_notes(&wallet.db, &wallet.account, HEIGHT.into(), wallet.tree).unwrap();
    assert_eq!(crate::voting_power(&preview), 3 * BALLOT);
    let notes = preview.voting_note_infos();
    let bundles = crate::round::note_bundles(&notes).unwrap();
    assert_eq!(bundles, [notes[..2].to_vec(), notes[2..].to_vec()]);

    let round = crate::VotingRoundParams {
        vote_round_id: "01".repeat(32),
        snapshot_height: HEIGHT.into(),
        ea_pk: voting_circuits::spend_auth_g_affine().to_bytes().to_vec(),
        nc_root: wallet.root,
        nullifier_imt_root: SpacedLeafImtProvider::new().root().to_repr().to_vec(),
    };
    let db = VotingDb::open_in_memory().unwrap();
    db.set_wallet_id(&wallet.account);
    db.init_round(NETWORK, &round, None).unwrap();
    let saved = db.ensure_bundles(&round.vote_round_id, &notes).unwrap();
    assert_eq!(saved.bundle_count, 2);
    assert_eq!(saved.eligible_weight, crate::voting_power(&preview));
    assert_eq!(
        crate::round::note_bundles_for_round(&notes, &db, &round.vote_round_id).unwrap(),
        bundles
    );
    assert_eq!(
        crate::voting_power_for_round(&preview, &db, &round.vote_round_id).unwrap(),
        saved.eligible_weight
    );
}

#[test]
fn fresh_database_recovers_a_mixed_change_commitment() {
    let wallet = wallet(&[(Change, BALLOT / 2), (OriginalChange, BALLOT / 2)]);
    let round = crate::VotingRoundParams {
        vote_round_id: "01".repeat(32),
        snapshot_height: HEIGHT.into(),
        ea_pk: voting_circuits::spend_auth_g_affine().to_bytes().to_vec(),
        nc_root: wallet.root.clone(),
        nullifier_imt_root: SpacedLeafImtProvider::new().root().to_repr().to_vec(),
    };
    let rebuild = || {
        let db = VotingDb::open_in_memory().unwrap();
        db.set_wallet_id(&wallet.account);
        let hotkey = VotingHotkey::from_stored_secret(&[0x77; 64], NETWORK).unwrap();
        let prepared = delegate::prepare_delegation_bundle(
            &db,
            &wallet.db,
            PrepareDelegationBundleParams {
                lwd: DelegationLwdInputs::from_anchor_tree_state(
                    NETWORK,
                    round.clone(),
                    "Switch",
                    &wallet.tree,
                )
                .unwrap(),
                session_json: None,
                account_uuid: &wallet.account,
                voting_hotkey: &hotkey,
                bundle_index: 0,
                bundle_policy: crate::recoverable_bundle_policy_v1(),
            },
        )
        .unwrap();
        let notes = &prepared.bundle_note_infos;
        assert_eq!(notes.len(), 2);
        assert_ne!(notes[0].ufvk_str, notes[1].ufvk_str);
        assert_eq!(prepared.layout.eligible_weight, BALLOT);
        let pczt = db
            .build_governance_pczt(
                &round.vote_round_id,
                0,
                notes,
                &prepared.delegation_keys,
                u32::from(zcash_protocol::consensus::BranchId::Nu6_3),
            )
            .unwrap();
        pczt.van
    };
    assert_eq!(rebuild(), rebuild());
}

/// Verify the final submission against the fixture's round and snapshot,
/// independently of the public inputs saved by the prover.
fn verify_submission(round: &crate::VotingRoundParams, signed: &delegate::DelegationSubmission) {
    use voting_circuits::delegation::{derive_nullifier_domain, verify_delegation_proof, Instance};
    use voting_crypto_deps::orchard::note::Nullifier;
    let field = |bytes| pallas::Base::from_repr(bytes).unwrap();
    let round_id = field(
        hex::decode(&round.vote_round_id)
            .unwrap()
            .try_into()
            .unwrap(),
    );
    let instance = Instance::from_parts(
        Nullifier::from_bytes(&signed.nf_signed).unwrap(),
        signed.rk.try_into().unwrap(),
        field(signed.cmx_new),
        field(signed.gov_comm),
        round_id,
        field(round.nc_root.as_slice().try_into().unwrap()),
        field(round.nullifier_imt_root.as_slice().try_into().unwrap()),
        signed.gov_nullifiers.map(field),
        derive_nullifier_domain(round_id),
    )
    .unwrap();
    verify_delegation_proof(&signed.proof, &instance).unwrap();
}

#[test]
#[ignore = "real signed wallet delegation proofs"]
fn signed_snapshot_delegations() {
    for (expected_count, receipts) in [
        (
            1,
            vec![(Original, BALLOT / 2), (OriginalChange, BALLOT / 2)],
        ),
        (1, vec![(Switched, BALLOT / 2), (Change, BALLOT / 2)]),
        (1, vec![(OriginalChange, BALLOT / 2), (Change, BALLOT / 2)]),
        (1, vec![(Change, BALLOT / 2), (OriginalChange, BALLOT / 2)]),
        (1, vec![(Original, BALLOT / 2), (Switched, BALLOT / 2)]),
        (1, vec![(Original, BALLOT / 2), (Change, BALLOT / 2)]),
        (
            1,
            vec![(OriginalChange, BALLOT / 2), (Switched, BALLOT / 2)],
        ),
        (
            2,
            vec![
                (Original, BALLOT / 2),
                (Switched, BALLOT / 2),
                (Change, BALLOT / 2),
                (OriginalChange, BALLOT / 2),
            ],
        ),
    ] {
        let wallet = wallet(&receipts);
        let pir = Snapshot(SpacedLeafImtProvider::new());
        let round = crate::VotingRoundParams {
            vote_round_id: "01".repeat(32),
            snapshot_height: HEIGHT.into(),
            ea_pk: voting_circuits::spend_auth_g_affine().to_bytes().to_vec(),
            nc_root: wallet.root.clone(),
            nullifier_imt_root: pir.0.root().to_repr().to_vec(),
        };
        let db = VotingDb::open_in_memory().unwrap();
        db.set_wallet_id(&wallet.account);
        let hotkey = VotingHotkey::from_stored_secret(&[0x77; 64], NETWORK).unwrap();
        let mut total = 0;
        let mut nullifiers = std::collections::HashSet::new();
        for index in 0..expected_count {
            let prepared = delegate::prepare_delegation_bundle(
                &db,
                &wallet.db,
                PrepareDelegationBundleParams {
                    lwd: DelegationLwdInputs::from_anchor_tree_state(
                        NETWORK,
                        round.clone(),
                        "Switch",
                        &wallet.tree,
                    )
                    .unwrap(),
                    session_json: None,
                    account_uuid: &wallet.account,
                    voting_hotkey: &hotkey,
                    bundle_index: index,
                    bundle_policy: crate::BundlePolicy::default(),
                },
            )
            .unwrap();
            let notes = &prepared.bundle_note_infos;
            assert_eq!(notes.len(), 2);
            assert!(notes[0].position < notes[1].position);
            if receipts.len() == 2 {
                let switched = |receiver| matches!(receiver, Switched | Change);
                assert_eq!(
                    notes[0].ufvk_str != notes[1].ufvk_str,
                    switched(receipts[0].0) != switched(receipts[1].0)
                );
            }
            // PIR can run before the signer is available. It must request the
            // very same padding nullifiers the signed proof will later use.
            db.ensure_padded_secrets(&round.vote_round_id, index, notes)
                .unwrap();
            db.precompute_delegation_pir(&round.vote_round_id, index, notes, &pir, NETWORK)
                .unwrap();
            let setup = prepared.setup(&db, &NoopProgressReporter).unwrap();
            let prove = || {
                prepared
                    .ensure_proof(&db, &pir, &NoopProgressReporter)
                    .unwrap()
            };
            let generated = prove();
            assert_eq!(generated.status, delegate::DelegationProofStatus::Generated);
            assert_eq!(prove().status, delegate::DelegationProofStatus::Reused);
            let request = prepared.signing_request(&db).unwrap();
            let usk = crate::backend::zcash_keys::keys::UnifiedSpendingKey::from_seed(
                &NETWORK,
                &[7; 32],
                AccountId::try_from(request.account_index).unwrap(),
            )
            .unwrap();
            let ask = SpendAuthorizingKey::from(usk.orchard());
            let alpha = pallas::Scalar::from_repr(request.alpha).unwrap();
            let signature = ask
                .randomize(&crate::backend::wallet_randomizer(&alpha))
                .sign(OsRng, &request.sighash);
            let signed = prepared
                .signed_bundle(
                    &db,
                    setup.pczt_bytes,
                    PreparedSigner::signature((&signature).into(), request.sighash),
                )
                .unwrap();
            assert_eq!(signed.bundle_count as usize, expected_count as usize);
            assert_eq!(signed.delegated_weight_zatoshi, BALLOT);
            assert_eq!(signed.submission.proof, generated.proof.bytes);
            assert_eq!(signed.submission.sighash, setup.pczt_sighash);
            assert_eq!(signed.submission.tx1_effects, setup.tx1_effects);
            verify_submission(&round, &signed.submission);
            assert!(signed
                .submission
                .gov_nullifiers
                .iter()
                .all(|nf| nullifiers.insert(*nf)));
            assert_eq!(
                signed.submission.proof_key_fingerprint.unwrap().to_hex(),
                "f9ef43bf51b1ca0c8aad04faa2f2017f8e4f16cf06432af9740a910930bc64dd"
            );
            total += signed.delegated_weight_zatoshi;
        }
        let expected = receipts.iter().map(|(_, value)| value).sum::<u64>();
        assert_eq!(total, expected);
    }
}
