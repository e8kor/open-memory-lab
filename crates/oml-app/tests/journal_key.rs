//! The journal key's rotation at the lead's start (ADR-0002, the amendment
//! of 2026-12-03, d7a to d7d; #466): a chain an earlier key signed gets a
//! cross-signed `system.signing_key_rotated`, and every chain check reads
//! each event under the key in force at its seq.

use oml_app::App;
use oml_app::app::{JournalKeyOutcome, JournalKeyRefusal, PreviousJournalKey};
use oml_app::domain::name::Name;
use oml_app::domain::{KeySet, event_types, verify_chain};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::ports::JournalStore as _;
use oml_app::types::{BootstrapRequest, BootstrapResult};

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

const OLD: [u8; 32] = [7; 32];
const NEW: [u8; 32] = [8; 32];

fn app(store: &MemStore, seed: [u8; 32]) -> TestApp {
    App::new(
        store.clone(),
        MemSigner::new(seed),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
}

async fn bootstrap(app: &TestApp) -> BootstrapResult {
    app.bootstrap_tenant(&BootstrapRequest {
        tenant_name: Name::parse("acme").expect("a name"),
        admin_key_name: Name::parse("root-admin").expect("a name"),
        admin_principal: "acme-admin".to_owned(),
    })
    .await
    .expect("bootstrap")
}

fn previous(cross_by: [u8; 32]) -> PreviousJournalKey {
    let old = SigningKey::from_bytes(&OLD);
    let new = SigningKey::from_bytes(&NEW).verifying_key();
    PreviousJournalKey {
        public_key: old.verifying_key(),
        cross_sig: Some(oml_app::domain::keys::cross_sign_rotation(
            &SigningKey::from_bytes(&cross_by),
            &new,
        )),
    }
}

#[tokio::test]
async fn a_rotated_chain_verifies_end_to_end_under_the_new_key() {
    let store = MemStore::new();
    let boot = bootstrap(&app(&store, OLD)).await;
    let lead = app(&store, NEW);
    let outcome = lead
        .journal_key_at_start(boot.tenant_id, Some(&previous(OLD)))
        .await
        .expect("the store");
    assert_eq!(outcome, Ok(JournalKeyOutcome::Rotated));
    // A second start finds the chain under its key already.
    assert_eq!(
        lead.journal_key_at_start(boot.tenant_id, Some(&previous(OLD)))
            .await
            .expect("the store"),
        Ok(JournalKeyOutcome::Current)
    );
    let events = store
        .events_range(boot.tenant_id, 1, 1000)
        .await
        .expect("journal");
    let rotation = events.last().expect("a chain");
    assert_eq!(
        rotation.envelope.event_type,
        event_types::SYSTEM_SIGNING_KEY_ROTATED
    );
    // The new key writes on; the chain verifies under it alone, and under
    // the old key alone, the cross-signature extending either.
    lead.create_workspace(
        boot.admin_key.value.as_str(),
        &Name::parse("team").expect("a name"),
        Some(oml_app::domain::name::Reference::parse("universe").expect("a reference")),
        None,
    )
    .await
    .expect("a write under the new key");
    let head = lead
        .verify_chain(boot.admin_key.value.as_str())
        .await
        .expect("the rotated chain verifies");
    let events = store
        .events_range(boot.tenant_id, 1, 1000)
        .await
        .expect("journal");
    assert_eq!(head.seq, events.len() as u64);
    for seed in [OLD, NEW] {
        verify_chain(
            &events,
            &KeySet::new(vec![SigningKey::from_bytes(&seed).verifying_key()]),
            None,
        )
        .expect("verifies from either key");
    }
}

#[tokio::test]
async fn a_changed_key_journals_no_rotation_without_its_previous_key_and_cross_signature() {
    let store = MemStore::new();
    let boot = bootstrap(&app(&store, OLD)).await;
    let head = store.chain_head(boot.tenant_id).await.expect("head");
    let lead = app(&store, NEW);
    assert_eq!(
        lead.journal_key_at_start(boot.tenant_id, None)
            .await
            .expect("the store"),
        Err(JournalKeyRefusal::NoPreviousKey)
    );
    // A forged rotation: the cross-signature is not the old key's.
    assert_eq!(
        lead.journal_key_at_start(boot.tenant_id, Some(&previous([9; 32])))
            .await
            .expect("the store"),
        Err(JournalKeyRefusal::CrossSigInvalid)
    );
    let unsigned = PreviousJournalKey {
        cross_sig: None,
        ..previous(OLD)
    };
    assert_eq!(
        lead.journal_key_at_start(boot.tenant_id, Some(&unsigned))
            .await
            .expect("the store"),
        Err(JournalKeyRefusal::CrossSigInvalid)
    );
    let stranger = PreviousJournalKey {
        public_key: SigningKey::from_bytes(&[9; 32]).verifying_key(),
        cross_sig: None,
    };
    assert_eq!(
        lead.journal_key_at_start(boot.tenant_id, Some(&stranger))
            .await
            .expect("the store"),
        Err(JournalKeyRefusal::PreviousKeyMismatch)
    );
    assert_eq!(
        store.chain_head(boot.tenant_id).await.expect("head"),
        head,
        "nothing journalled"
    );
}
