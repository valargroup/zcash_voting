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
        .any(|(kind, _)| !matches!(kind, Original))
        .then(|| register_key(&mut conn, NETWORK, account, &original));
    mark_scanned_through(&conn, 1, HEIGHT.into());
    let mut leaves = vec![];
    for (position, &(kind, value)) in receipts.iter().enumerate() {
        let tag = position as u8 + 1;
        let (key, scope) = match kind {
            Original => (&original, Scope::External),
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
                    address.to_raw_address_bytes(),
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
    mark_scanned_through(&conn, 1, height);
    let opener = SqliteWalletDbOpener::new(&path, Nu9Regtest);
    let select = || {
        let db = opener.open_for_read().unwrap();
        select_notes_with_wallet_db(&db, NETWORK, &id, height, placeholder_tree_state(height))
    };
    assert!(matches!(
        select(),
        Err(VotingError::NoSpendableNotes { .. })
    ));

    let switched = register_key(&mut conn, Nu9Regtest, account, &original);
    assert!(
        matches!(select(), Err(VotingError::InvalidInput { message })
        if message.contains("wallet is not synced to voting snapshot height"))
    );

    // Model the scanner finding a receipt and completing the reopened block.
    let account_ref = account_internal_id(&conn, &account);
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
    assert_eq!(selected.notes.len(), 1);
    assert_eq!(selected.notes[0].value_zatoshi, BALLOT);
}

#[test]
fn original_balance_is_ineligible() {
    let wallet = wallet(&[(Original, 2 * BALLOT)]);
    assert!(matches!(
        select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()),
        Err(VotingError::NoSpendableNotes { .. })
    ));
}

#[test]
fn only_switched_receipts_and_change_count_in_a_mixed_wallet() {
    let wallet = wallet(&[
        (Original, 3 * BALLOT),
        (Switched, BALLOT / 2),
        (Change, BALLOT / 2),
    ]);
    let notes = select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()).unwrap();
    assert_eq!(
        notes
            .iter()
            .map(|n| (n.position, n.scope))
            .collect::<Vec<_>>(),
        [(1, 0), (2, 1)]
    );
    let split = crate::note_bundling::canonical_note_bundle_plan_for_notes(
        &notes,
        crate::recoverable_bundle_policy_v2(),
    )
    .unwrap();
    assert_eq!(split.eligible_weight, 0);
    assert!(split.bundles.is_empty());
    // The old policy combined the two half ballots into one.
    let plan = crate::round::note_bundles(&notes).unwrap();
    assert_eq!(
        crate::round::quantized_bundle_set_weight(&plan).unwrap(),
        BALLOT
    );
}

#[test]
fn upgrading_does_not_replace_a_saved_original_key_plan() {
    let wallet = wallet(&[(Original, BALLOT), (Switched, BALLOT)]);
    let id = parse_account_uuid(&wallet.account).unwrap();
    let account = wallet.db.get_account(id).unwrap().unwrap();
    let original = account.ufvk().unwrap();
    let note = test_note_with_version(original.orchard().unwrap(), 1, BALLOT, NoteVersion::V3);
    let old = [NoteInfo::from_orchard_note(&note, 0, Scope::External, original, &NETWORK).unwrap()];
    let new = select_snapshot_note_infos(&wallet.db, &wallet.account, HEIGHT.into()).unwrap();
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
    let saved = db.ensure_bundles(&round.vote_round_id, &old).unwrap();
    let err = db.ensure_bundles(&round.vote_round_id, &new).unwrap_err();
    assert!(
        err.to_string()
            .contains("notes do not match persisted setup"),
        "{err}"
    );
    assert_eq!(
        db.ensure_bundles(&round.vote_round_id, &old).unwrap(),
        saved
    );
}

#[test]
#[ignore = "real signed wallet delegation proofs"]
fn signed_snapshot_delegations() {
    for receipts in [
        vec![(Switched, BALLOT)],
        vec![(Switched, BALLOT), (Change, BALLOT)],
        vec![
            (Original, 2 * BALLOT),
            (Change, 3 * BALLOT),
            (Original, 2 * BALLOT),
            (Switched, BALLOT),
        ],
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
        let expected_count = if receipts.iter().any(|(kind, _)| matches!(kind, Change)) {
            2
        } else {
            1
        };
        let mut total = 0;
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
                    bundle_policy: crate::recoverable_bundle_policy_v2(),
                },
            )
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
            assert_eq!(signed.submission.proof, generated.proof.bytes);
            assert_eq!(signed.submission.sighash, setup.pczt_sighash);
            assert_eq!(signed.submission.tx1_effects, setup.tx1_effects);
            assert_eq!(
                signed.submission.proof_key_fingerprint.unwrap().to_hex(),
                "e1773ecd2eb8531cc54c1df5b935a978788ef4eea4949cb45a00edf550ecee81"
            );
            total += signed.delegated_weight_zatoshi;
        }
        let expected = receipts
            .iter()
            .filter(|(kind, _)| !matches!(kind, Original))
            .map(|(_, value)| value)
            .sum::<u64>();
        assert_eq!(total, expected);
    }
}
