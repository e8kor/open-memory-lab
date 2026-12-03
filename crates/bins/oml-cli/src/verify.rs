//! The independent chain verifier behind `oml audit verify-chain`.
//!
//! This module re-implements the verification procedure of
//! docs/data/chain-format.md (steps 1–9) from that PUBLIC page alone —
//! RFC 8785 canonicalization, SHA-256 and pure Ed25519 through sha2 and
//! ed25519-dalek directly, never through oml-domain. That is deliberate
//! (ADR-0006 d6: the CLI composes no domain crate): an auditor's verifier
//! that linked the server's own chain code could inherit the very bug it is
//! supposed to catch.

use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// `sha256:` + 32 zero bytes — the genesis `prev_hash` (chain-format.md).
pub const ZERO_PREV_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

// ---------------------------------------------------------------------------
// RFC 8785 (JCS) canonicalization — chain-format.md "signed_bytes"
// ---------------------------------------------------------------------------

/// Serializes `value` as RFC 8785 canonical JSON. The chain admits only
/// integers strictly below 2^53 in magnitude and no floats (chain-format.md
/// number rule), so any other number is a verification failure here, not a
/// formatting question.
pub fn canonical_bytes(value: &Value) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    write_value(value, &mut out)?;
    Ok(out)
}

const MAX_CHAIN_INTEGER: u64 = (1 << 53) - 1;
const MIN_CHAIN_INTEGER: i64 = -((1_i64 << 53) - 1);

fn write_value(value: &Value, out: &mut Vec<u8>) -> Result<(), String> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                if u > MAX_CHAIN_INTEGER {
                    return Err(format!("integer {u} is at or above 2^53"));
                }
                out.extend_from_slice(u.to_string().as_bytes());
            } else if let Some(i) = n.as_i64() {
                if i < MIN_CHAIN_INTEGER {
                    return Err(format!("integer {i} is at or below -2^53"));
                }
                out.extend_from_slice(i.to_string().as_bytes());
            } else {
                return Err(format!(
                    "non-integer number {n} cannot appear in signed bytes"
                ));
            }
        }
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            // RFC 8785 §3.2.3: property names sort by UTF-16 code units.
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push(b'{');
            for (i, key) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_string(key, out);
                out.push(b':');
                write_value(&map[key.as_str()], out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

/// RFC 8785 string form: minimal escaping, lowercase `\u00xx` for the
/// remaining control characters, raw UTF-8 otherwise.
fn write_string(s: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{0008}' => out.extend_from_slice(b"\\b"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\u{000c}' => out.extend_from_slice(b"\\f"),
            '\r' => out.extend_from_slice(b"\\r"),
            c if (c as u32) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
            }
            c => {
                let mut buf = [0_u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}

// ---------------------------------------------------------------------------
// The served event, keys and fingerprints
// ---------------------------------------------------------------------------

/// One item of `GET /v2/events` as the lab serves it. The tail serves parsed
/// envelope fields, not the stored `signed_bytes` column, so the verifier
/// reconstructs the canonical bytes from these fields plus the tenant id.
#[derive(Debug, Clone)]
pub struct TailEvent {
    pub seq: u64,
    pub event_id: String,
    pub event_type: String,
    pub prev_hash: String,
    pub hash: String,
    pub sig: String,
    pub principal: String,
    pub api_key_id: Option<String>,
    pub at: String,
    pub payload: Value,
}

impl TailEvent {
    /// Parses one served item; a missing or mistyped field is named.
    pub fn from_value(v: &Value) -> Result<Self, String> {
        let field = |name: &str| -> Result<String, String> {
            v[name]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("event field {name:?} is missing or not a string: {v}"))
        };
        Ok(Self {
            seq: v["seq"]
                .as_u64()
                .ok_or_else(|| format!("event field \"seq\" is missing or not an integer: {v}"))?,
            event_id: field("event_id")?,
            event_type: field("event_type")?,
            prev_hash: field("prev_hash")?,
            hash: field("hash")?,
            sig: field("sig")?,
            principal: field("principal")?,
            api_key_id: match &v["api_key_id"] {
                Value::Null => None,
                Value::String(s) => Some(s.clone()),
                other => return Err(format!("api_key_id is neither string nor null: {other}")),
            },
            at: field("at")?,
            payload: v
                .get("payload")
                .cloned()
                .ok_or_else(|| format!("event field \"payload\" is missing: {v}"))?,
        })
    }

    /// The nine signed fields (chain-format.md "The signed fields") as one
    /// JSON object; `hash` and `sig` are derived and therefore excluded.
    fn signed_object(&self, tenant_id: &str) -> Value {
        json!({
            "tenant_id": tenant_id,
            "seq": self.seq,
            "event_id": self.event_id,
            "event_type": self.event_type,
            "prev_hash": self.prev_hash,
            "principal": self.principal,
            "api_key_id": self.api_key_id,
            "at": self.at,
            "payload": self.payload,
        })
    }
}

/// A signing key's id IS its fingerprint: the lowercase hex SHA-256 of the
/// 32 raw public key bytes (chain-format.md "The signing key").
#[must_use]
pub fn fingerprint(key: &VerifyingKey) -> String {
    hex::encode(Sha256::digest(key.to_bytes()))
}

/// Parses a raw Ed25519 public key given as 64 lowercase hex characters.
pub fn parse_verifying_key(s: &str) -> Result<VerifyingKey, String> {
    let bytes = hex::decode(s.trim())
        .map_err(|_| format!("{s:?} is not hex (expected the 32 raw public key bytes as hex)"))?;
    let raw: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "a raw ed25519 public key is exactly 32 bytes".to_owned())?;
    VerifyingKey::from_bytes(&raw).map_err(|e| format!("not a valid ed25519 public key: {e}"))
}

fn parse_sig(s: &str) -> Result<Signature, String> {
    // The tail serves the signature as bare hex; chain-format.md displays it
    // as `ed25519:` + hex. Both spell the same 64 bytes.
    let hex_part = s.strip_prefix("ed25519:").unwrap_or(s);
    let bytes =
        hex::decode(hex_part).map_err(|_| format!("sig is not hex: {}", truncate(s, 24)))?;
    let raw: [u8; 64] = bytes
        .try_into()
        .map_err(|_| "an ed25519 signature is exactly 64 bytes".to_owned())?;
    Ok(Signature::from_bytes(&raw))
}

/// One key's interval of a chain: in force from the first seq through the
/// second, open at the head (ADR-0002, the amendment of 2026-12-03, d7a).
pub type KeySpan = (VerifyingKey, u64, Option<u64>);

/// The chain's key schedule from its `system.signing_key_rotated` events
/// (chain-format.md, "The verifier holds a key set"): with no rotation, the
/// confirmed key that verifies the first event; otherwise each rotation's
/// old key up to the seq before it and its new key from it, each planned
/// rotation's `cross_sig` verifying under its old key, which must be the
/// key in force before it; every run of spans joined by planned rotations
/// needs one confirmed key. A failure names the seq and why; a chain with
/// no rotation whose first event no confirmed key verifies has an empty
/// schedule.
pub fn key_schedule(
    tenant_id: &str,
    events: &[TailEvent],
    keys: &[VerifyingKey],
) -> Result<Vec<KeySpan>, String> {
    let first = events.first().ok_or("the tail served no events")?;
    let mut spans: Vec<KeySpan> = Vec::new();
    let mut planned_links: Vec<bool> = Vec::new();
    for event in events
        .iter()
        .filter(|e| e.event_type == "system.signing_key_rotated")
    {
        let at = format!("the rotation at seq {}", event.seq);
        let key = |field: &str| {
            event.payload[field]
                .as_str()
                .ok_or_else(|| format!("{at} names no {field}"))
                .and_then(parse_verifying_key)
        };
        let (old, new) = (key("old_public_key")?, key("new_public_key")?);
        if event.payload["old_key_id"].as_str() != Some(fingerprint(&old).as_str())
            || event.payload["new_key_id"].as_str() != Some(fingerprint(&new).as_str())
        {
            return Err(format!("{at}: a key id is not its key's fingerprint"));
        }
        let planned = match event.payload["rotation"].as_str() {
            Some("planned") => {
                let sig = event.payload["cross_sig"]
                    .as_str()
                    .ok_or_else(|| format!("{at}: a planned rotation carries no cross_sig"))
                    .and_then(parse_sig)?;
                let message = format!(
                    "oml-signing-key-rotation:{}:{}",
                    fingerprint(&new),
                    hex::encode(new.to_bytes())
                );
                old.verify(message.as_bytes(), &sig)
                    .map_err(|_| format!("{at}: cross_sig does not verify under the old key"))?;
                true
            }
            Some("unplanned") => false,
            _ => return Err(format!("{at}: rotation is neither planned nor unplanned")),
        };
        match spans.last_mut() {
            None => spans.push((old, first.seq, Some(event.seq - 1))),
            Some(current) if current.0 == old => current.2 = Some(event.seq - 1),
            Some(_) => {
                return Err(format!(
                    "{at}: its old key is not the key in force before it"
                ));
            }
        }
        spans.push((new, event.seq, None));
        planned_links.push(planned);
    }
    if spans.is_empty() {
        let signed_bytes = canonical_bytes(&first.signed_object(tenant_id))?;
        let sig = parse_sig(&first.sig)?;
        // No confirmed key verifies the first event: an empty schedule, and
        // each event then reports its own step 3 break.
        return Ok(keys
            .iter()
            .find(|k| k.verify(&signed_bytes, &sig).is_ok())
            .map(|key| vec![(*key, first.seq, None)])
            .unwrap_or_default());
    }
    let mut run_start = 0;
    for i in 0..spans.len() {
        if i + 1 == spans.len() || !planned_links[i] {
            if !spans[run_start..=i].iter().any(|s| keys.contains(&s.0)) {
                return Err(format!(
                    "the key in force from seq {} is in no authenticated set, and no cross-signature reaches it from one",
                    spans[run_start].1
                ));
            }
            run_start = i + 1;
        }
    }
    Ok(spans)
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

// ---------------------------------------------------------------------------
// The verification procedure (chain-format.md "Verification", steps 1–9)
// ---------------------------------------------------------------------------

/// What the run found: breaks are verification failures (any one fails the
/// chain), notes are the honest statements about what this transport can and
/// cannot check.
#[derive(Debug)]
pub struct ChainReport {
    pub tenant_id: String,
    pub events: usize,
    pub head_seq: u64,
    /// Recomputed SHA-256 of the last event's canonical bytes, lowercase hex.
    pub head_hash: String,
    pub breaks: Vec<String>,
    pub notes: Vec<String>,
    /// Per key: (fingerprint, events its signature verified).
    pub key_events: Vec<(String, usize)>,
}

impl ChainReport {
    #[must_use]
    pub fn verified(&self) -> bool {
        self.breaks.is_empty()
    }
}

/// Runs the chain-format.md procedure over one tenant's events, seq
/// ascending, against the authenticated key set. The key set is the
/// caller's input by design: an embedded key authenticates nothing by
/// itself — the operator confirms a fingerprint out of band
/// (chain-format.md "How the public key reaches an export recipient").
#[must_use]
pub fn verify_chain(
    tenant_id: &str,
    events: &[TailEvent],
    stated_head_seq: u64,
    keys: &[VerifyingKey],
) -> ChainReport {
    let mut breaks = Vec::new();
    let mut notes = Vec::new();
    let mut key_events = vec![0_usize; keys.len()];
    let mut prev_computed_hash: Option<String> = None;
    let mut last_hash_hex = String::new();

    if events.is_empty() {
        breaks.push("the tail served no events; a tenant chain opens at seq 1".to_owned());
    }
    // Step 3's key in force at each seq, from the chain's rotations
    // (ADR-0002, the amendment of 2026-12-03, d7a).
    let schedule = if events.is_empty() {
        Vec::new()
    } else {
        match key_schedule(tenant_id, events, keys) {
            Ok(spans) => {
                if spans.len() > 1 {
                    notes.push(format!(
                        "step 3: the chain spans {} journal keys, each event verified under the key in force at its seq: {}",
                        spans.len(),
                        spans
                            .iter()
                            .map(|(k, from, until)| format!(
                                "{} from seq {from}{}",
                                fingerprint(k),
                                until.map_or_else(String::new, |u| format!(" to {u}"))
                            ))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                spans
            }
            Err(e) => {
                breaks.push(format!("step 3: {e}"));
                Vec::new()
            }
        }
    };

    for (i, event) in events.iter().enumerate() {
        let want_seq = i as u64 + 1;
        let label = format!("seq {}", event.seq);

        // Step 1: seq starts at 1 and increments by exactly 1 — a gap is a
        // verification failure, which is what makes omission detectable.
        if event.seq != want_seq {
            breaks.push(format!(
                "step 1: expected seq {want_seq}, served seq {} — gap or duplicate",
                event.seq
            ));
        }

        // Step 2: genesis shape.
        if i == 0 {
            if event.event_type != "tenant.genesis" {
                breaks.push(format!(
                    "step 2: event 1 is {:?}, not tenant.genesis",
                    event.event_type
                ));
            }
            if event.prev_hash != ZERO_PREV_HASH {
                breaks.push(format!(
                    "step 2: genesis prev_hash is {}, not 32 zero bytes",
                    event.prev_hash
                ));
            }
        }

        // Steps 6–7 collapse over this transport: the tail serves the parsed
        // envelope fields, not the stored signed_bytes column, so the
        // verifier reconstructs the canonical form from the served fields.
        // A writer that drifted from RFC 8785 canonical form therefore fails
        // step 3/4 here instead of a byte-compare.
        let signed_bytes = match canonical_bytes(&event.signed_object(tenant_id)) {
            Ok(bytes) => bytes,
            Err(e) => {
                breaks.push(format!("{label}: cannot canonicalize signed fields: {e}"));
                continue;
            }
        };

        // Step 4: hash = SHA-256(signed_bytes).
        let computed = hex::encode(Sha256::digest(&signed_bytes));
        let computed_prefixed = format!("sha256:{computed}");
        if event.hash != computed_prefixed {
            breaks.push(format!(
                "step 4: {label}: served hash {} does not match recomputed {computed_prefixed}",
                event.hash
            ));
        }

        // Step 3: sig verifies under the key in force at its seq, as the
        // chain's rotations bound them; a schedule that did not build is
        // one break already.
        match parse_sig(&event.sig) {
            Err(e) => breaks.push(format!("step 3: {label}: {e}")),
            Ok(sig) => {
                let in_force = schedule
                    .iter()
                    .find(|(_, from, until)| {
                        *from <= event.seq && until.is_none_or(|u| event.seq <= u)
                    })
                    .map(|(k, _, _)| k);
                match in_force {
                    Some(key) if key.verify(&signed_bytes, &sig).is_ok() => {
                        if let Some(k) = keys.iter().position(|c| c == key) {
                            key_events[k] += 1;
                        }
                    }
                    Some(_) => breaks.push(format!(
                        "step 3: {label}: signature does not verify under the key in force at its seq"
                    )),
                    None if schedule.is_empty() => {
                        match keys.iter().position(|key| key.verify(&signed_bytes, &sig).is_ok()) {
                            Some(k) => key_events[k] += 1,
                            None => breaks.push(format!(
                                "step 3: {label}: signature verifies under no key in the authenticated set"
                            )),
                        }
                    }
                    None => breaks.push(format!(
                        "step 3: {label}: no key is in force at its seq"
                    )),
                }
            }
        }

        // Step 5: prev_hash equals the previous event's RECOMPUTED hash.
        if let Some(prev) = &prev_computed_hash
            && event.prev_hash != *prev
        {
            breaks.push(format!(
                "step 5: {label}: prev_hash {} does not name the previous event's recomputed hash {prev}",
                event.prev_hash
            ));
        }
        prev_computed_hash = Some(computed_prefixed);
        last_hash_hex = computed;

        // Step 8: the genesis payload's provider-chain reference.
        if i == 0 {
            if event.payload.get("created_event_id").is_some() {
                notes.push(
                    "step 8: the genesis names a provider-chain created_event_id; the events \
                     tail serves one tenant's chain, so the cross-chain reference is not \
                     checkable over this surface"
                        .to_owned(),
                );
            } else {
                notes.push(
                    "step 8 skipped: the standalone PoC deployment has no provider chain and \
                     its genesis payload carries no created_event_id"
                        .to_owned(),
                );
            }
        }
    }

    // Step 9: the stated chain head is the last event. The tail states the
    // head as head_seq (no head-hash field), and the head's signature was
    // verified in step 3 like every other event's.
    if let Some(last) = events.last()
        && stated_head_seq != last.seq
    {
        breaks.push(format!(
            "step 9: the server states head seq {stated_head_seq} but served events end at seq {}",
            last.seq
        ));
    }
    notes.push(
        "steps 6–7: served fields are the only input over GET /v2/events, so canonical form \
         is reconstructed rather than byte-compared against stored signed_bytes"
            .to_owned(),
    );

    ChainReport {
        tenant_id: tenant_id.to_owned(),
        events: events.len(),
        head_seq: stated_head_seq,
        head_hash: last_hash_hex,
        breaks,
        notes,
        key_events: keys
            .iter()
            .zip(key_events)
            .map(|(key, n)| (fingerprint(key), n))
            .collect(),
    }
}

#[cfg(test)]
mod rotation_tests {
    //! `oml audit verify-chain` over a chain that spans a journal key
    //! rotation (ADR-0002, the amendment of 2026-12-03, d7a; #466).

    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};

    const TENANT: &str = "00000000-0000-0000-0000-00000000007e";

    fn append(chain: &mut Vec<TailEvent>, event_type: &str, payload: Value, by: &SigningKey) {
        let prev_hash = chain
            .last()
            .map_or_else(|| ZERO_PREV_HASH.to_owned(), |e| e.hash.clone());
        let mut event = TailEvent {
            seq: chain.len() as u64 + 1,
            event_id: format!("00000000-0000-0000-0000-{:012}", chain.len() + 1),
            event_type: event_type.to_owned(),
            prev_hash,
            hash: String::new(),
            sig: String::new(),
            principal: "oml-server".to_owned(),
            api_key_id: None,
            at: "2026-12-03T23:00:00.000000Z".to_owned(),
            payload,
        };
        let bytes = canonical_bytes(&event.signed_object(TENANT)).unwrap();
        event.hash = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        event.sig = hex::encode(by.sign(&bytes).to_bytes());
        chain.push(event);
    }

    fn rotation(old: &SigningKey, new: &SigningKey, vouching: &SigningKey) -> Value {
        let (o, n) = (old.verifying_key(), new.verifying_key());
        let message = format!(
            "oml-signing-key-rotation:{}:{}",
            fingerprint(&n),
            hex::encode(n.to_bytes())
        );
        json!({
            "old_key_id": fingerprint(&o),
            "old_public_key": hex::encode(o.to_bytes()),
            "new_key_id": fingerprint(&n),
            "new_public_key": hex::encode(n.to_bytes()),
            "rotation": "planned",
            "cross_sig": hex::encode(vouching.sign(message.as_bytes()).to_bytes()),
            "ceremony_ref": null,
        })
    }

    fn chain(old: &SigningKey, new: &SigningKey, vouching: &SigningKey) -> Vec<TailEvent> {
        let mut chain = Vec::new();
        append(&mut chain, "tenant.genesis", json!({"name": "acme"}), old);
        append(&mut chain, "workspace.create", json!({"n": 1}), old);
        append(
            &mut chain,
            "system.signing_key_rotated",
            rotation(old, new, vouching),
            new,
        );
        append(&mut chain, "workspace.create", json!({"n": 2}), new);
        chain
    }

    #[test]
    fn a_rotated_chain_verifies_from_either_confirmed_key() {
        let (old, new) = (
            SigningKey::from_bytes(&[1; 32]),
            SigningKey::from_bytes(&[2; 32]),
        );
        let events = chain(&old, &new, &old);
        for key in [old.verifying_key(), new.verifying_key()] {
            let report = verify_chain(TENANT, &events, 4, &[key]);
            assert!(report.verified(), "breaks: {:?}", report.breaks);
        }
    }

    #[test]
    fn a_forged_rotation_fails_step_3() {
        let (old, forger) = (
            SigningKey::from_bytes(&[1; 32]),
            SigningKey::from_bytes(&[9; 32]),
        );
        let events = chain(&old, &forger, &forger);
        let report = verify_chain(TENANT, &events, 4, &[old.verifying_key()]);
        assert!(
            report.breaks.iter().any(|b| b
                == "step 3: the rotation at seq 3: cross_sig does not verify under the old key"),
            "{:?}",
            report.breaks
        );
    }
}
