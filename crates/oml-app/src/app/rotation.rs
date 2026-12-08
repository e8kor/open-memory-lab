//! Key rotation (ADR-0096 d13, the operator's decision of 2026-11-25): a
//! bearer key gets a new value and keeps everything else, its id, name,
//! grants, denials, limits, links, crew and history. The previous value
//! stops at once, or with a grace of at most 24 hours keeps authenticating
//! until its end. The value is shown once, as at issuance, and journalled
//! never: `key.rotated` names the key, the rotating key and the grace's end,
//! and the new hash rides the commit's fold as an issuance's does.

use serde_json::json;
use uuid::Uuid;

use oml_domain::name::{Name, NamedKind, Reference};
use oml_domain::{EventTime, Role, event_types};

use super::{App, base62_43, sha256_digest_string};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{AppError, Bearer, Credential, KeyRecord, KeyRotationRefusal, RotatedKey};

/// The longest grace a rotation gives the previous value: 24 hours.
pub const ROTATION_GRACE_MAX_SECS: u32 = 86_400;

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/keys/{key}/rotate` (ADR-0096 d13): a new value for `key`.
    /// Who rotates what (the operator's decision of 2026-11-25):
    /// - the key itself, any role;
    /// - an admin key (a `<user>-admin` session's included), its own admin
    ///   key and a tenant key that is not an admin key and names no person,
    ///   neither as a user key nor by a link, live or pending, at once; and
    ///   another admin's key or a key of a person as the widening act
    ///   `rotate_held_key`, which waits on a second admin person outside
    ///   `sole_admin` (ADR-0097 d14; amendment of 2026-12-03, answer 32);
    /// - a person's `<user>-web` session, that person's own contributor,
    ///   reader and submitter keys, the roles `issue_own_key` admits; any
    ///   other role of theirs is `not_persons_role`, and a session that
    ///   carries a denial rotates nothing (`session_key_denied`).
    ///
    /// A caller that authenticated with a previous value, inside its grace,
    /// rotates nothing (`previous_value`), so whoever holds an old value
    /// cannot outlive its grace. A session key, a connector key, a revoked
    /// key, a cut-off key and an expired key are refused by name, and so is
    /// a grace above `ROTATION_GRACE_MAX_SECS`, 24 hours. Any other caller
    /// is `access.verb_ceiling`; a person's session naming another's key
    /// finds none. The rotation's instant is its `key.rotated` envelope's
    /// `at`, and the grace ends that instant plus the grace.
    ///
    /// # Errors
    /// The refusals above, the caller's authentication, and the store's.
    pub async fn rotate_key(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        grace_seconds: Option<u32>,
    ) -> Result<RotatedKey, AppError> {
        self.rotate_key_with_reason(bearer, key, grace_seconds, None)
            .await
    }

    /// [`App::rotate_key`] with the admin's reason, which a rotation of
    /// another admin's key or a person's key requires outside `sole_admin`
    /// (ADR-0097 d26; amendment of 2026-12-03, answer 32).
    ///
    /// # Errors
    /// As [`App::rotate_key`], and a pending rotation sent no reason.
    pub async fn rotate_key_with_reason(
        &self,
        bearer: impl Into<Bearer<'_>>,
        key: Reference,
        grace_seconds: Option<u32>,
        reason: Option<&str>,
    ) -> Result<RotatedKey, AppError> {
        let acting = self.key_act_caller(bearer.into(), "rotate_key").await?;
        let caller = acting.key.clone();
        if grace_seconds.is_some_and(|s| s > ROTATION_GRACE_MAX_SECS) {
            return Err(AppError::KeyRotation(KeyRotationRefusal::GraceTooLong));
        }
        let own_session = caller.credential == Credential::Session
            && caller.role == Role::Contributor
            && caller.user.is_some();
        // A person's session that carries a denial runs none of its key
        // acts, as `undenied` refuses the others (ADR-0070 d2; #325).
        if own_session && !acting.denials.is_empty() {
            return Err(AppError::SessionKeyDenied {
                role: caller.role,
                verb: "rotate_key",
            });
        }
        let tenant_id = caller.tenant_id;
        // The chain head before the state the act decides from, so a commit
        // landing between the two fails the chain check (ADR-0097 d2; #539).
        let prev = self.head_event(tenant_id).await?;
        let key_id = self.resolve(&caller, NamedKind::Key, &key).await?;
        let Some(target) = self.journal.key(tenant_id, key_id).await? else {
            return Err(AppError::NotFound);
        };
        let itself = target.key_id == caller.key_id;
        // A key a re-link paused is rotated by its linked person alone, the
        // successor, as the widening act `rotate_held_key` (ADR-0097,
        // amendment of 2026-12-05, S5).
        if let Some(act_id) = relink_pause(&target) {
            let manager = self.held_key_person(&target).await?;
            let person = self.counted_person_of(&caller).await?;
            if manager.is_none() || person != manager {
                return Err(AppError::Relink(crate::types::RelinkRefusal::NotKeyManager));
            }
            self.require_rotatable(&target).await?;
            let _ = act_id;
            return self
                .rotate_held_key(&caller, target, grace_seconds, reason, prev.as_ref())
                .await;
        }
        if caller.role != Role::Admin && !itself {
            if !own_session {
                return Err(AppError::VerbCeiling {
                    role: caller.role,
                    verb: "rotate_key",
                });
            }
            // A person's web session reaches that person's keys alone, its
            // session keys among them, which are then refused by name.
            let own = target.user == caller.user
                || (target.session_user.is_some() && target.session_user == caller.session_user);
            if !own {
                return Err(AppError::NotFound);
            }
        }
        self.require_rotatable(&target).await?;
        if !itself && caller.role == Role::Admin && held_key(&target) {
            return self
                .rotate_held_key(&caller, target, grace_seconds, reason, prev.as_ref())
                .await;
        }
        // A person's session rotates the roles `issue_own_key` admits.
        if !itself
            && caller.role != Role::Admin
            && !matches!(
                target.role,
                Role::Contributor | Role::Reader | Role::Submitter
            )
        {
            return Err(AppError::KeyRotation(KeyRotationRefusal::NotPersonsRole));
        }
        // An admin's rotation is a neutral admin act, its envelope first in
        // the rotation's chain (ADR-0097 d9, d14's note).
        let act = self
            .admin_act_of(
                &caller,
                oml_domain::admin_act::AdminActKind::RotateKey,
                json!({
                    "key_id": key_id.to_string(),
                    "name": target.name.as_ref().map(|n| n.as_str()),
                    "role": target.role.as_str(),
                }),
                None,
                prev.as_ref(),
            )
            .await?;
        // One instant, read once: the envelope's `at` and the grace's end
        // derive from it alike, the act's own where there is one.
        let now = act
            .as_ref()
            .map_or_else(|| self.clock.now(), |a| a.record.at.clone());
        let secret = self.ids.new_secret();
        let value = format!("oml_{}", base62_43(&secret));
        let hash = sha256_digest_string(value.as_bytes());
        let previous = match (grace_seconds.filter(|s| *s > 0), target.key_hash.clone()) {
            (Some(grace), Some(old)) => {
                let until =
                    EventTime::from_unix_micros(now.unix_micros() + i64::from(grace) * 1_000_000)
                        .ok_or(AppError::KeyRotation(KeyRotationRefusal::GraceTooLong))?;
                Some((old, until))
            }
            _ => None,
        };
        let previous_valid_until = previous.as_ref().map(|(_, until)| until.clone());
        let event = self.seal_at(
            act.as_ref().map(|a| &a.event).or(prev.as_ref()),
            tenant_id,
            event_types::KEY_ROTATED,
            &caller.principal,
            Some(caller.key_id),
            super::admin_acts::named(
                rotated_payload(key_id, caller.key_id, previous_valid_until.as_ref()),
                act.as_ref(),
            ),
            now,
        )?;
        let rotated_at = event.envelope.at.clone();
        let receipt = self
            .commit_with_act(
                act,
                vec![(
                    event,
                    MetadataFold::KeyRotated {
                        key_id,
                        key_hash: hash.clone(),
                        previous,
                    },
                )],
            )
            .await?;
        let mut key = target;
        key.key_hash = Some(hash);
        Ok(RotatedKey {
            key,
            value,
            rotated_at,
            previous_valid_until,
            journal_seq: receipt.seq,
            admin_act: None,
        })
    }

    /// An admin's rotation of a key it would then hold the new value of,
    /// another admin person's or a person's (ADR-0097 d14's note; amendment
    /// of 2026-12-03, answer 32): the widening act `rotate_held_key`, whose
    /// effect keeps the new hash, the hash the key holds now and the grace.
    /// Pending, the value is answered once and authenticates nothing; under
    /// `sole_admin` it applies at once, marked, and the key's person is
    /// noticed in the act's commit.
    async fn rotate_held_key(
        &self,
        caller: &KeyRecord,
        target: KeyRecord,
        grace_seconds: Option<u32>,
        reason: Option<&str>,
        prev: Option<&oml_domain::SignedEnvelope>,
    ) -> Result<RotatedKey, AppError> {
        let key_id = target.key_id;
        let person = self.held_key_person(&target).await?;
        let secret = self.ids.new_secret();
        let value = format!("oml_{}", base62_43(&secret));
        let hash = sha256_digest_string(value.as_bytes());
        let mut target_json = json!({
            "key_id": key_id.to_string(),
            "name": target.name.as_ref().map(|n| n.as_str()),
            "role": target.role.as_str(),
        });
        if let Some(person) = &person {
            // The confirm screen names the key's person, and a rotation at
            // once under `sole_admin` notices them (d6, d23).
            let field = if target.role == Role::Admin {
                "person"
            } else {
                "user"
            };
            target_json[field] = json!(person.as_str());
            target_json["root_person"] = json!(person.as_str());
        }
        let act = self
            .begin_admin_act(
                caller,
                oml_domain::admin_act::AdminActKind::RotateHeldKey,
                target_json,
                reason,
                {
                    let mut effect = json!({
                        "key_id": key_id.to_string(),
                        "key_hash": hash,
                        "previous_hash": target.key_hash,
                        "grace_seconds": grace_seconds.filter(|s| *s > 0),
                    });
                    // The rotation lifts a re-link's pause, which a decline of
                    // a `sole_admin` rotation sets again (S5).
                    if let Some(relink) = relink_pause(&target) {
                        effect["relink_act_id"] = json!(relink.to_string());
                    }
                    effect
                },
                prev,
            )
            .await?;
        let act_ref = (act.act_id(), act.record.state);
        if act.pending() {
            let at = act.record.at.clone();
            let receipt = self.commit_with_act(Some(act), Vec::new()).await?;
            return Ok(RotatedKey {
                key: target,
                value,
                rotated_at: at,
                previous_valid_until: None,
                journal_seq: receipt.seq,
                admin_act: Some(act_ref),
            });
        }
        let now = act.record.at.clone();
        let (event, fold, previous_valid_until) = self.held_rotation_link(
            caller,
            &act.event,
            act.act_id(),
            &target,
            hash.clone(),
            grace_seconds,
            now,
        )?;
        let rotated_at = event.envelope.at.clone();
        let mut links = vec![(event, fold)];
        if let Some(lifted) = self.relink_lift_link(caller, &links, &target)? {
            links.push(lifted);
        }
        let receipt = self.commit_with_act(Some(act), links).await?;
        let mut key = target;
        key.key_hash = Some(hash);
        Ok(RotatedKey {
            key,
            value,
            rotated_at,
            previous_valid_until,
            journal_seq: receipt.seq,
            admin_act: Some(act_ref),
        })
    }

    /// The `key.rotated` link of a held rotation, sealed on `prev` at `now`
    /// and naming `act_id`: `target` takes `hash`, its value now keeping a
    /// grace of `grace_seconds` from `now` (amendment of 2026-12-03, answer
    /// 32 (b)).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn held_rotation_link(
        &self,
        by: &KeyRecord,
        prev: &oml_domain::SignedEnvelope,
        act_id: Uuid,
        target: &KeyRecord,
        hash: String,
        grace_seconds: Option<u32>,
        now: EventTime,
    ) -> Result<(oml_domain::SignedEnvelope, MetadataFold, Option<EventTime>), AppError> {
        let previous = match (grace_seconds.filter(|s| *s > 0), target.key_hash.clone()) {
            (Some(grace), Some(old)) => {
                let until =
                    EventTime::from_unix_micros(now.unix_micros() + i64::from(grace) * 1_000_000)
                        .ok_or(AppError::KeyRotation(KeyRotationRefusal::GraceTooLong))?;
                Some((old, until))
            }
            _ => None,
        };
        let until = previous.as_ref().map(|(_, until)| until.clone());
        let mut payload = rotated_payload(target.key_id, by.key_id, until.as_ref());
        payload["act_id"] = json!(act_id.to_string());
        let event = self.seal_at(
            Some(prev),
            target.tenant_id,
            event_types::KEY_ROTATED,
            &by.principal,
            Some(by.key_id),
            payload,
            now,
        )?;
        Ok((
            event,
            MetadataFold::KeyRotated {
                key_id: target.key_id,
                key_hash: hash,
                previous,
            },
            until,
        ))
    }

    /// `key.suspension_lifted {cause: relink}` for `target`, sealed after
    /// the last of `links`, where a re-link paused it: the pause ends only
    /// at the rotation's effect commit (ADR-0097, amendment of 2026-12-05,
    /// S5).
    pub(crate) fn relink_lift_link(
        &self,
        by: &KeyRecord,
        links: &[(oml_domain::SignedEnvelope, MetadataFold)],
        target: &KeyRecord,
    ) -> Result<Option<(oml_domain::SignedEnvelope, MetadataFold)>, AppError> {
        let Some(act_id) = relink_pause(target) else {
            return Ok(None);
        };
        let prev = links.last().map(|(e, _)| e);
        let event = self.seal(
            prev,
            target.tenant_id,
            event_types::KEY_SUSPENSION_LIFTED,
            &by.principal,
            Some(by.key_id),
            json!({
                "key_id": target.key_id.to_string(),
                "cause": crate::types::SuspensionCause::Relink.as_str(),
                "act_id": act_id.to_string(),
            }),
        )?;
        Ok(Some((
            event,
            MetadataFold::KeySuspensionLifted {
                key_id: target.key_id,
            },
        )))
    }

    /// The person a held key belongs to: a user key's root's person, or
    /// the person its link names, accepted or pending.
    pub(crate) async fn held_key_person(&self, key: &KeyRecord) -> Result<Option<Name>, AppError> {
        let Some(root) = key.user.or(key.linked_user).or(key.link_pending) else {
            return Ok(None);
        };
        Ok(self
            .journal
            .workspace(key.tenant_id, root)
            .await?
            .filter(|w| w.user_root)
            .map(|w| w.name))
    }

    /// Whether `target` takes a new value: a live bearer key that is not a
    /// session key, not cut off and not expired (ADR-0096 d13).
    pub(crate) async fn require_rotatable(&self, target: &KeyRecord) -> Result<(), AppError> {
        let refuse = |r| Err(AppError::KeyRotation(r));
        match target.credential {
            Credential::Session => return refuse(KeyRotationRefusal::SessionKey),
            Credential::Connection => return refuse(KeyRotationRefusal::ConnectorKey),
            Credential::Bearer => {}
        }
        if target.revoked_at.is_some() {
            return refuse(KeyRotationRefusal::Revoked);
        }
        if target.expired_at(&self.clock.now()) {
            return refuse(KeyRotationRefusal::Expired);
        }
        // A key cut off, by a denial on `universe`, stays cut off: a new
        // value would only hand it out again.
        if self.cut_off(target).await? {
            return refuse(KeyRotationRefusal::CutOff);
        }
        Ok(())
    }

    /// Whether `key` is cut off: denied on `universe`, so it reads and
    /// writes nothing (ADR-0096 d4).
    pub(crate) async fn cut_off(&self, key: &KeyRecord) -> Result<bool, AppError> {
        let universe = self
            .journal
            .resolve_name(
                key.tenant_id,
                NamedKind::Workspace,
                &Name::parse("universe").expect("universe is a name"),
            )
            .await?;
        Ok(self
            .journal
            .key_access(key.tenant_id, key.key_id)
            .await?
            .is_some_and(|a| a.denials.iter().any(|d| Some(d.denial.node) == universe)))
    }

    /// The instant until which `key`'s previous value still authenticates,
    /// where a rotation's grace has not ended (ADR-0096 d13): what `whoami`
    /// serves and `oml doctor` reports as `key.rotation_grace_open`.
    ///
    /// # Errors
    /// The store's.
    pub async fn rotation_grace(&self, key: &KeyRecord) -> Result<Option<EventTime>, AppError> {
        let until = self
            .journal
            .key_previous_valid_until(key.tenant_id, key.key_id)
            .await?;
        let now = self.clock.now();
        Ok(until.filter(|u| u.unix_micros() > now.unix_micros()))
    }
}

/// The `relink_keys` act that paused `key`, while it is paused by one
/// (ADR-0097, amendment of 2026-12-05, S5).
pub(crate) fn relink_pause(key: &KeyRecord) -> Option<Uuid> {
    key.suspended
        .as_ref()
        .filter(|s| s.cause == crate::types::SuspensionCause::Relink)
        .and_then(|s| s.act_id)
}

/// Whether an admin's rotation of `key` would hand it the value of a key
/// that belongs to someone: another admin person's key, or a key of a
/// person, a user key or one linked or with a link pending (ADR-0097 d6,
/// d14's note).
fn held_key(key: &KeyRecord) -> bool {
    key.role == Role::Admin
        || key.user.is_some()
        || key.linked_user.is_some()
        || key.link_pending.is_some()
}

/// The catalog payload of `key.rotated` (event-catalog.md): never a value
/// or a hash.
fn rotated_payload(key_id: Uuid, by: Uuid, until: Option<&EventTime>) -> serde_json::Value {
    json!({
        "key_id": key_id.to_string(),
        "rotated_by_key_id": by.to_string(),
        "previous_valid_until": until.map(EventTime::as_str),
    })
}
