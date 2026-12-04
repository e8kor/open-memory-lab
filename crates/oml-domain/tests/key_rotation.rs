//! A chain that spans a journal key rotation verifies each event under the
//! key in force at its seq (ADR-0002, the amendment of 2026-12-03, d7a;
//! chain-format.md; #466).

use ed25519_dalek::SigningKey;
use oml_domain::keys::cross_sign_rotation;
use oml_domain::{
    EventDraft, EventTime, KeySchedule, KeySet, SignedEnvelope, VerifyError, event_types,
    next_envelope, rotation_payload, sign, verify_chain,
};
use serde_json::{Value, json};
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(0x7e);

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn append(chain: &mut Vec<SignedEnvelope>, event_type: &str, payload: Value, by: &SigningKey) {
    let envelope = next_envelope(
        chain.last(),
        EventDraft {
            tenant_id: TENANT,
            event_id: Uuid::from_u128(chain.len() as u128 + 1),
            event_type: event_type.to_owned(),
            principal: "oml-server".to_owned(),
            api_key_id: None,
            at: EventTime::parse("2026-12-03T23:00:00.000000Z").unwrap(),
            payload,
        },
    )
    .unwrap();
    chain.push(sign(envelope, by).unwrap());
}

/// Genesis and two events under `old`, the rotation to `new` cross-signed
/// by `vouching`, then two events under `new`.
fn rotated_by(old: &SigningKey, new: &SigningKey, vouching: &SigningKey) -> Vec<SignedEnvelope> {
    let mut chain = Vec::new();
    append(
        &mut chain,
        event_types::TENANT_GENESIS,
        json!({"created_event_id": null, "name": "acme", "provider_seq": null}),
        old,
    );
    for n in 0..2 {
        append(
            &mut chain,
            event_types::WORKSPACE_CREATE,
            json!({ "n": n }),
            old,
        );
    }
    let cross = cross_sign_rotation(vouching, &new.verifying_key());
    append(
        &mut chain,
        event_types::SYSTEM_SIGNING_KEY_ROTATED,
        rotation_payload(&old.verifying_key(), &new.verifying_key(), &cross),
        new,
    );
    for n in 2..4 {
        append(
            &mut chain,
            event_types::WORKSPACE_CREATE,
            json!({ "n": n }),
            new,
        );
    }
    chain
}

#[test]
fn a_rotated_chain_verifies_from_either_confirmed_key() {
    let (old, new) = (key(1), key(2));
    let chain = rotated_by(&old, &new, &old);
    for confirmed in [old.verifying_key(), new.verifying_key()] {
        let head = verify_chain(&chain, &KeySet::new(vec![confirmed]), None)
            .expect("the cross-signature extends the confirmed key");
        assert_eq!(head.seq, 6);
    }
    let schedule = KeySchedule::build(&chain, &KeySet::new(vec![new.verifying_key()])).unwrap();
    let spans: Vec<_> = schedule
        .spans()
        .iter()
        .map(|s| (s.key, s.from_seq, s.until_seq))
        .collect();
    assert_eq!(
        spans,
        vec![
            (old.verifying_key(), 1, Some(3)),
            (new.verifying_key(), 4, None)
        ]
    );
}

#[test]
fn a_forged_rotation_is_refused() {
    let (old, forger) = (key(1), key(9));
    let chain = rotated_by(&old, &forger, &forger);
    let err = verify_chain(&chain, &KeySet::new(vec![old.verifying_key()]), None).unwrap_err();
    assert_eq!(
        err,
        VerifyError::RotationInvalid {
            seq: 4,
            reason: "cross_sig does not verify under the old key"
        }
    );
}

#[test]
fn an_event_signed_by_a_key_not_in_force_at_its_seq_is_refused() {
    let (old, new) = (key(1), key(2));
    // The old key signs after the rotation: both keys are confirmed, so a
    // trial verification would pass it.
    let mut chain = rotated_by(&old, &new, &old);
    append(
        &mut chain,
        event_types::WORKSPACE_CREATE,
        json!({"n": 9}),
        &old,
    );
    let both = KeySet::new(vec![old.verifying_key(), new.verifying_key()]);
    assert_eq!(
        verify_chain(&chain, &both, None).unwrap_err(),
        VerifyError::BadSignature { seq: 7 }
    );
    // And a chain that changes key with no rotation between does not verify.
    let mut mixed = Vec::new();
    append(
        &mut mixed,
        event_types::TENANT_GENESIS,
        json!({"created_event_id": null, "name": "acme", "provider_seq": null}),
        &old,
    );
    append(
        &mut mixed,
        event_types::WORKSPACE_CREATE,
        json!({"n": 1}),
        &new,
    );
    assert_eq!(
        verify_chain(&mixed, &both, None).unwrap_err(),
        VerifyError::BadSignature { seq: 2 }
    );
}

#[test]
fn a_rotation_whose_keys_no_confirmed_key_reaches_is_unconfirmed() {
    let (old, new) = (key(1), key(2));
    let chain = rotated_by(&old, &new, &old);
    assert_eq!(
        verify_chain(&chain, &KeySet::new(vec![key(5).verifying_key()]), None).unwrap_err(),
        VerifyError::KeyUnconfirmed { from_seq: 1 }
    );
}
