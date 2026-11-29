//! A real ZKP1 and its batch's real ZKP4 proofs through the `ProxyDelegate`
//! step, in release only (`make proofs`).

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Instant,
};

use voting_circuits::proxy_delegation::{
    create_proxy_delegation_proof, verify_proxy_delegation_proof,
};

use super::super::fixtures::{host_with_driver_target, Interrupt, RecordingProgress, ROUND_ID};
use super::fixtures::{proxy_database, proxy_executor, van_comm_rand, HOTKEY_SECRET, NETWORK};
use crate::{
    backend::pasta_curves::{group::ff::PrimeField, pallas},
    delegate::{DelegationProofStatus, SignedDelegationBundle},
    delegation_pipeline::{DelegationDriver, DelegationSigner},
    governance::{BALLOT_DIVISOR, BUNDLE_NOTE_SLOTS},
    proxy::batch::{build_dc_chain, load_chain_inputs, load_proved_batch, BatchAnchor},
    round::VotingDb,
    session::NextStep,
    types::DelegationProgressReporter,
    zkp1::tests::{registration_notes, RegistrationNotes},
    ChainSubmissionControl, Network, PirFleet, RoundStepDisposition, RoundStepProgress,
    VotingError, VotingHotkey, VotingHotkeyTarget,
};

/// A delegation driver whose proof-only preparation proves the bundle's real
/// ZKP1 and stores it. It never signs.
struct RealRegistrationDriver {
    db: Arc<VotingDb>,
    notes: RegistrationNotes,
    target: VotingHotkeyTarget,
    prepared: AtomicUsize,
}

impl DelegationDriver for RealRegistrationDriver {
    fn round_id(&self) -> &str {
        ROUND_ID
    }

    fn network(&self) -> Network {
        NETWORK
    }

    fn delegation_target(&self) -> Option<VotingHotkeyTarget> {
        Some(self.target)
    }

    fn wallet_id(&self) -> &str {
        "wallet"
    }

    fn shares_database_with(&self, database: &VotingDb) -> bool {
        self.db.shares_connection_with(database)
    }

    fn prepare_blocking(
        &self,
        bundle_index: u32,
        _pir: &PirFleet,
        progress: &dyn DelegationProgressReporter,
    ) -> Result<DelegationProofStatus, VotingError> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        let result = crate::zkp1::build_and_prove_delegation(
            &self.notes.notes,
            self.target.raw_orchard_address(),
            &pallas::Scalar::from(7u64).to_repr(),
            &van_comm_rand(),
            &hex::decode(ROUND_ID).unwrap(),
            &self.notes.witnesses,
            &self.notes.imt_proofs,
            &[],
            Network::Mainnet,
            progress,
            None,
        )?;
        let stored_van: Vec<u8> = self
            .db
            .conn()
            .query_row("SELECT gov_comm FROM bundles", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            result.van_comm, stored_van,
            "the real ZKP1 mints the registration VAN the setup stored"
        );
        crate::storage::queries::store_proof(
            &self.db.conn(),
            ROUND_ID,
            "wallet",
            bundle_index,
            &result.proof,
            Some(&result.key_fingerprint),
        )?;
        Ok(DelegationProofStatus::Generated)
    }

    fn prove_and_sign_blocking(
        &self,
        _bundle_index: u32,
        _signer: &DelegationSigner,
        _pir: &PirFleet,
        _progress: &dyn DelegationProgressReporter,
    ) -> Result<SignedDelegationBundle, VotingError> {
        panic!("a proxy batch never signs its registration while proving")
    }

    fn resign_blocking(
        &self,
        _bundle_index: u32,
        _signer: &DelegationSigner,
    ) -> Result<[u8; 64], VotingError> {
        panic!("a proxy batch never signs its registration while proving")
    }
}

/// The step proves the real registration, then both DCs against it, and
/// stores a batch whose proofs verify. Rebuilding the same slots and proving
/// them again yields byte-identical DCs whose new proofs verify too.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "generates a real ZKP1 and real ZKP4 proofs; run make proofs"]
async fn a_real_registration_and_its_batch_prove_through_the_step() {
    let note_value = 25 * BALLOT_DIVISOR + 7;
    let notes = registration_notes(note_value);
    let db = proxy_database(note_value * BUNDLE_NOTE_SLOTS as u64);
    let executor = proxy_executor(db.clone(), true);
    let target = VotingHotkey::from_stored_secret(&HOTKEY_SECRET, NETWORK)
        .unwrap()
        .delegation_target();
    let driver = Arc::new(RealRegistrationDriver {
        db: db.clone(),
        notes,
        target,
        prepared: AtomicUsize::new(0),
    });
    let control = ChainSubmissionControl::new(1);
    let mut host = host_with_driver_target(
        &control,
        Interrupt::Cancel,
        NETWORK,
        Some(target),
        "wallet",
        &db,
    );
    host.delegation.as_mut().unwrap().driver = driver.clone();
    host.max_proof_concurrency = 4;
    let progress = RecordingProgress::default();

    let started = Instant::now();
    let outcome = executor
        .advance_step_in_epoch(
            NextStep::ProxyDelegate { bundle_index: 0 },
            &host,
            &control,
            control.operation_epoch(),
            &progress,
        )
        .await
        .unwrap();
    let elapsed = started.elapsed();
    println!(
        "ZKP1 + 2 x ZKP4 through ProxyDelegate, keygen included: {:.2} s",
        elapsed.as_secs_f64()
    );

    assert_eq!(outcome.disposition, RoundStepDisposition::Advanced);
    assert_eq!(driver.prepared.load(Ordering::SeqCst), 1);
    assert!(progress.events.lock().unwrap().iter().any(|event| matches!(
        event,
        RoundStepProgress::ProxyBatchProved { bundle_index: 0 }
    )));
    assert!(
        !outcome
            .plan
            .next_steps
            .contains(&NextStep::ProxyDelegate { bundle_index: 0 }),
        "a proved batch owes no further proof"
    );

    let batch = load_proved_batch(&db.conn(), ROUND_ID, "wallet", 0)
        .unwrap()
        .unwrap();
    assert_eq!(batch.anchor_height, 0, "the batch carries the registration");
    assert_eq!(batch.dcs.len(), 2);
    let inputs = db
        .read_transaction("test", |tx| {
            load_chain_inputs(tx, ROUND_ID, "wallet", 0, NETWORK)
        })
        .unwrap();
    let rebuilt = build_dc_chain(&inputs, &BatchAnchor::Registration, &HOTKEY_SECRET).unwrap();
    for (stored, again) in batch.dcs.iter().zip(&rebuilt) {
        let instance = &again.bundle.instance;
        assert_eq!(stored.van_nullifier, instance.van_nullifier.to_repr());
        assert_eq!(stored.r_vpk, again.bundle.r_vpk_bytes);
        assert_eq!(
            stored.vote_authority_note_new,
            instance.vote_authority_note_new.to_repr()
        );
        assert_eq!(
            stored.delegation_commitment,
            instance.delegation_commitment.to_repr()
        );
        assert_eq!(
            stored.dc_slot_nullifier,
            instance.dc_slot_nullifier.to_repr()
        );
        verify_proxy_delegation_proof(&stored.proof, instance).expect("the stored proof verifies");
        let reproved = create_proxy_delegation_proof(again.bundle.circuit.clone(), instance)
            .expect("the rebuilt DC proves again");
        verify_proxy_delegation_proof(&reproved, instance).expect("the re-proof verifies");
    }
}
