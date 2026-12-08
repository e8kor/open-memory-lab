//! Acts on an admin person's standing (ADR-0097 d8, d21). An admin person's
//! own un-flag, removal or closed deletion revokes their admin keys at
//! once, `cause: deactivation`. Another admin's un-flag, removal, disable or
//! change of an admin person's entry takes effect at once, is contestable,
//! and suspends the target's admin keys in the act's own commit; the
//! suspension holds while the act is open, a contest included. A contest by
//! the target restores the flag and sign-in only. With three or more admin
//! persons a third admin person who counts settles: confirmed, the
//! suspended keys are revoked, `cause: settlement`; reversed, the
//! suspension lifts and the entry is restored. Below three, the dispute
//! freezes both parties' widening and the initiator's acts against an admin
//! until the operator settles it from the host (d19, another lane's).

mod recovery;

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::admin_act::{AdminActCause, AdminActClass, AdminActKind, AdminActState};
use oml_domain::name::{Name, NamedKind};
use oml_domain::web::Email;
use oml_domain::{EventTime, Role, SignedEnvelope, event_types};

use super::admin_acts::{act_payload, with_act_id};
use super::{App, commit_request, require_role};
use crate::ports::{Clock, IdGen, MetadataFold, Scanner, Signer, WebStore};
use crate::types::{
    AdminActRecord, AdminActRefusal, AppError, Bearer, Credential, KeyRecord, KeySuspension,
    OperatorSettlement, OutboundMail, SuspensionCause, WebEmailRequest, WebEntry,
};

/// The principal the operator's host acts seal under, with no key acting
/// (ADR-0097 d19).
pub const OPERATOR_PRINCIPAL: &str = "oml:operator";

/// How long a freeze is open before the operator may settle it from the
/// host: 24 hours, a placeholder (ADR-0097 d19).
pub const OPERATOR_SETTLE_AFTER_US: i64 = 24 * 3_600 * 1_000_000;

/// The links a chain ends with, appended in order.
type Links = Vec<(SignedEnvelope, MetadataFold)>;

/// An open dispute below three admin persons (ADR-0097 d8): the parties of
/// the open contestable act against an admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freeze {
    pub act_id: Uuid,
    pub initiator: Option<Name>,
    pub target: Name,
}

/// Who seals a restoration's events: an admin key, or the contesting
/// person with no key acting.
struct Sealer {
    tenant_id: Uuid,
    principal: String,
    key_id: Option<Uuid>,
}

impl Sealer {
    /// The same identity, as the re-link's effect seals with it.
    fn relink(&self) -> super::relink::RelinkSealer {
        super::relink::RelinkSealer {
            tenant_id: self.tenant_id,
            principal: self.principal.clone(),
            key_id: self.key_id,
        }
    }

    fn of(key: &KeyRecord) -> Self {
        Self {
            tenant_id: key.tenant_id,
            principal: key.principal.clone(),
            key_id: Some(key.key_id),
        }
    }
}

/// The person an act on an admin's standing is against, from its target.
fn target_user(act: &AdminActRecord) -> Option<Name> {
    act.target
        .get("user")
        .and_then(Value::as_str)
        .and_then(|u| Name::parse(u).ok())
}

/// Whether `key` is one of the four session-key shapes the server issuer
/// issues (ADR-0097 d18; ADR-0045 d6).
fn session_key_shape(key: &KeyRecord) -> bool {
    let (Some(user), Some(name)) = (&key.session_user, &key.name) else {
        return false;
    };
    key.credential == Credential::Session
        && oml_domain::web::SESSION_KEY_SUFFIXES.iter().any(|suffix| {
            let role = match *suffix {
                "web" => Role::Contributor,
                "review" => Role::Reviewer,
                _ => Role::Admin,
            };
            name.as_str() == format!("{}-{suffix}", user.as_str()) && key.role == role
        })
}

/// What the first start's upgrade sweep did (ADR-0097 d21, the production
/// migration; D27 of 2026-11-28): keys suspended as unlinked, revoked past
/// their window, and converted to `maintenance`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpgradeSweep {
    pub suspended: u64,
    pub revoked: u64,
    pub converted: u64,
    /// Open investigations closed because the key that opened them is one
    /// the admin read's person gate refuses (ADR-0097 d16, the production
    /// migration; #537).
    pub investigations_closed: u64,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// When `user`'s admin flag was accepted, as an act against their
    /// standing records it in its effect's `before`, so a restoration gives
    /// it back (ADR-0097 d8, d11; #536); `None` for no live admin person.
    pub(crate) async fn admin_since_of(
        &self,
        tenant_id: Uuid,
        user: &Name,
    ) -> Result<Option<EventTime>, AppError> {
        Ok(self
            .journal
            .admin_standing(tenant_id)
            .await?
            .persons
            .into_iter()
            .find(|p| &p.user == user)
            .map(|p| p.admin_since))
    }

    /// The live bearer admin keys belonging to `user`: linked to their root,
    /// or with a link to it pending (ADR-0097 d21).
    pub(crate) async fn admin_keys_of(
        &self,
        tenant_id: Uuid,
        user: &Name,
    ) -> Result<Vec<KeyRecord>, AppError> {
        let Some(root) = self
            .journal
            .resolve_name(tenant_id, NamedKind::Workspace, user)
            .await?
        else {
            return Ok(Vec::new());
        };
        if !self
            .journal
            .workspace(tenant_id, root)
            .await?
            .is_some_and(|w| w.user_root)
        {
            return Ok(Vec::new());
        }
        Ok(self
            .journal
            .web_linked_keys(tenant_id, root)
            .await?
            .into_iter()
            .filter(|k| {
                k.role == Role::Admin
                    && k.credential == Credential::Bearer
                    && k.revoked_at.is_none()
            })
            .collect())
    }

    /// The upgrade window at a start (ADR-0097 d21, d22, the production
    /// migration; the operator's decision D27 of 2026-11-28), in each of
    /// `tenants`, signed by the server with no key acting:
    /// - every live bearer admin key `used_by: service` is converted to
    ///   `maintenance` in place, `key.converted {cause: upgrade}`, an
    ///   unlinked suspension lifted first, so a service keeps its hash and
    ///   reads counts;
    /// - every other live bearer admin key with no accepted link and no
    ///   link pending is suspended, `key.suspended {cause: unlinked}`, and
    ///   still reaches `/v2/whoami`, `POST /v2/keys/self/link` and `POST
    ///   /v2/keys/self/convert`; one suspended so for more than
    ///   [`UNLINKED_ADMIN_KEY_WINDOW_SECS`](crate::types::UNLINKED_ADMIN_KEY_WINDOW_SECS)
    ///   is revoked, `key.revoked {cause: upgrade}`;
    /// - a key whose link awaits its person's acceptance is not swept: the
    ///   pending link already keeps it from authenticating (D27).
    ///
    /// One chain per tenant; a tenant with nothing to do journals nothing,
    /// so a later start journals nothing. Answers the count of keys
    /// suspended, revoked and converted.
    ///
    /// # Errors
    /// The store's.
    pub async fn suspend_unlinked_admin_keys(
        &self,
        tenants: &[Uuid],
    ) -> Result<UpgradeSweep, AppError> {
        self.sweep_unlinked_admin_keys(tenants, true).await
    }

    /// The lead's periodic part of the upgrade window (ADR-0097 d21, d22;
    /// re-review finding client-new-8): in each of `tenants`, every key
    /// suspended as unlinked for more than
    /// [`UNLINKED_ADMIN_KEY_WINDOW_SECS`](crate::types::UNLINKED_ADMIN_KEY_WINDOW_SECS)
    /// is revoked, `key.revoked {cause: upgrade}`, as the start revokes it,
    /// so the revocation needs no restart. Nothing is converted or suspended
    /// here. Answers the count revoked.
    ///
    /// # Errors
    /// The store's.
    pub async fn revoke_lapsed_unlinked_admin_keys(
        &self,
        tenants: &[Uuid],
    ) -> Result<u64, AppError> {
        Ok(self
            .sweep_unlinked_admin_keys(tenants, false)
            .await?
            .revoked)
    }

    /// [`Self::suspend_unlinked_admin_keys`] with `at_start`, or with it
    /// false only the revocations past the window.
    async fn sweep_unlinked_admin_keys(
        &self,
        tenants: &[Uuid],
        at_start: bool,
    ) -> Result<UpgradeSweep, AppError> {
        let now = self.clock.now();
        let mut sweep = UpgradeSweep::default();
        for &tenant_id in tenants {
            // The chain head is read before the keys, so a link committed
            // between the two reads fails this commit's chain and the retry
            // reads the keys again (final-new-3; as store-6 reads it).
            let mut last = self.head_event(tenant_id).await?;
            let keys = self.journal.live_admin_keys(tenant_id).await?;
            let mut links: Links = Vec::new();
            for key in keys {
                if key.credential != Credential::Bearer {
                    continue;
                }
                let unlinked_or_none = key
                    .suspended
                    .as_ref()
                    .is_none_or(|s| s.cause == SuspensionCause::Unlinked);
                if key.used_by == oml_domain::UsedBy::Service {
                    if unlinked_or_none && at_start {
                        sweep.converted += 1;
                        let converted = self.conversion_links(
                            &key,
                            last.as_ref(),
                            "oml-server",
                            None,
                            Some(AdminActCause::Upgrade),
                        )?;
                        last = converted.last().map(|(e, _)| e.clone());
                        links.extend(converted);
                    }
                    continue;
                }
                if key.linked_user.is_some() || key.link_pending.is_some() {
                    continue;
                }
                let (event_type, payload, fold) = match &key.suspended {
                    None if !at_start => continue,
                    None => {
                        sweep.suspended += 1;
                        (
                            event_types::KEY_SUSPENDED,
                            json!({
                                "key_id": key.key_id.to_string(),
                                "cause": SuspensionCause::Unlinked.as_str(),
                                "act_id": Value::Null,
                            }),
                            MetadataFold::KeySuspended {
                                key_id: key.key_id,
                                suspension: KeySuspension {
                                    cause: SuspensionCause::Unlinked,
                                    act_id: None,
                                    at: now.clone(),
                                },
                            },
                        )
                    }
                    Some(s)
                        if s.cause == SuspensionCause::Unlinked
                            && now.unix_micros() - s.at.unix_micros()
                                >= crate::types::UNLINKED_ADMIN_KEY_WINDOW_SECS * 1_000_000 =>
                    {
                        sweep.revoked += 1;
                        (
                            event_types::KEY_REVOKED,
                            json!({
                                "key_id": key.key_id.to_string(),
                                "revoked_by_key_id": Value::Null,
                                "actor_person": Value::Null,
                                "reason": Value::Null,
                                "act_id": Value::Null,
                                "cause": AdminActCause::Upgrade.as_str(),
                            }),
                            MetadataFold::KeyRevoked { key_id: key.key_id },
                        )
                    }
                    Some(_) => continue,
                };
                let event = self.seal(
                    last.as_ref(),
                    tenant_id,
                    event_type,
                    "oml-server",
                    None,
                    payload,
                )?;
                let fold = match fold {
                    MetadataFold::KeySuspended { key_id, suspension } => {
                        MetadataFold::KeySuspended {
                            key_id,
                            suspension: KeySuspension {
                                at: event.envelope.at.clone(),
                                ..suspension
                            },
                        }
                    }
                    other => other,
                };
                last = Some(event.clone());
                links.push((event, fold));
            }
            if at_start {
                // Read after the head, as the keys are, so an investigation
                // opened between the two reads fails this commit's chain.
                for (investigation_id, key_id) in self.unpersoned_investigations(tenant_id).await? {
                    sweep.investigations_closed += 1;
                    let event = self.seal(
                        last.as_ref(),
                        tenant_id,
                        event_types::ADMIN_INVESTIGATION_CLOSED,
                        "oml-server",
                        None,
                        json!({
                            "investigation_id": investigation_id.to_string(),
                            "cause": AdminActCause::Upgrade.as_str(),
                        }),
                    )?;
                    last = Some(event.clone());
                    links.push((
                        event,
                        MetadataFold::InvestigationClosed {
                            investigation_id,
                            key_id,
                        },
                    ));
                }
            }
            if !links.is_empty() {
                self.commit_links(links).await?;
            }
        }
        Ok(sweep)
    }

    /// The open investigations of `tenant_id` whose opening key the admin
    /// read's person gate refuses (ADR-0097 d16): a key that counts as no
    /// person, or one that is no admin key now, a `maintenance` key among
    /// them, which never reads. A revoked key reads nothing already, and its
    /// investigation is left as it stands. Each is answered with its
    /// opening key, which its close names (the production migration's row
    /// of investigations; #537).
    async fn unpersoned_investigations(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<(Uuid, Uuid)>, AppError> {
        let mut found = Vec::new();
        for open in self.journal.investigations(tenant_id, None, true).await? {
            if open.closed_at.is_some() {
                continue;
            }
            let Some(key) = self.journal.key(tenant_id, open.key_id).await? else {
                continue;
            };
            if key.revoked_at.is_some() {
                continue;
            }
            let refused = key.role != Role::Admin
                || key.used_by == oml_domain::UsedBy::Service
                || self.counted_person_of(&key).await?.is_none();
            if refused {
                found.push((open.investigation_id, open.key_id));
            }
        }
        Ok(found)
    }

    /// The act an entry change by `admin` is, as d8 and d21 class it, for
    /// an entry `existing` that holds a live admin flag and that `change`
    /// moves off it (un-flag, a new user) or ends (`None`, a removal): its
    /// own person's own act, or an act against another admin person.
    /// `None` when the entry holds no live admin flag, or the change keeps
    /// its admin person: then the caller's own class applies.
    pub(crate) async fn standing_act(
        &self,
        admin: &KeyRecord,
        existing: Option<&WebEntry>,
        change: Option<&WebEmailRequest>,
    ) -> Result<Option<AdminActKind>, AppError> {
        let Some(entry) = existing.filter(|e| e.admin && !e.pending) else {
            return Ok(None);
        };
        let kind_against = match change {
            None => AdminActKind::RemoveAdmin,
            // Moving a live admin flag to another user would make that user
            // an admin person with no second admin's confirmation (d5) and
            // lift the tenant out of the freeze count (d8): it is two acts,
            // an un-flag and then a new admin entry (review finding
            // core-12).
            Some(req) if req.user != entry.user && req.admin => {
                return Err(AppError::WebField {
                    field: "user",
                    message: "an admin entry moves to another user as two acts: take the admin flag off first, then add the new user's admin entry",
                });
            }
            Some(req) if req.user != entry.user => AdminActKind::ChangeAdmin,
            Some(req) if !req.admin => AdminActKind::UnflagAdmin,
            Some(_) => return Ok(None),
        };
        let own = self.counted_person_of(admin).await?.as_ref() == Some(&entry.user);
        Ok(Some(match (own, kind_against) {
            (true, AdminActKind::RemoveAdmin) => AdminActKind::RemoveOwn,
            // A person moving their own entry to another user leaves the
            // admin standing the keys depend on, as an un-flag does.
            (true, _) => AdminActKind::UnflagOwn,
            (false, kind) => kind,
        }))
    }

    /// The links an act on `user`'s admin standing adds after `prev`, each
    /// naming the act: for the person's own act or a closed deletion, a
    /// `key.revoked` of each of their admin keys, `cause: deactivation`;
    /// for an act against them, a `key.suspended` of each (ADR-0097 d8,
    /// d21).
    pub(crate) async fn standing_links(
        &self,
        admin: &KeyRecord,
        act_id: Uuid,
        kind: AdminActKind,
        user: &Name,
        prev: &SignedEnvelope,
    ) -> Result<Links, AppError> {
        let keys = self.admin_keys_of(admin.tenant_id, user).await?;
        let mut links: Links = Vec::with_capacity(keys.len());
        let mut last = prev.clone();
        for key in keys {
            let (event_type, payload, fold) = if kind.class() == AdminActClass::AgainstAdmin {
                if key.suspended.is_some() {
                    continue;
                }
                let at = self.clock.now();
                (
                    event_types::KEY_SUSPENDED,
                    json!({
                        "key_id": key.key_id.to_string(),
                        "cause": SuspensionCause::AgainstAdmin.as_str(),
                    }),
                    MetadataFold::KeySuspended {
                        key_id: key.key_id,
                        suspension: KeySuspension {
                            cause: SuspensionCause::AgainstAdmin,
                            act_id: Some(act_id),
                            at,
                        },
                    },
                )
            } else {
                (
                    event_types::KEY_REVOKED,
                    json!({
                        "key_id": key.key_id.to_string(),
                        "revoked_by_key_id": admin.key_id.to_string(),
                        "actor_person": Value::Null,
                        "reason": Value::Null,
                        "cause": AdminActCause::Deactivation.as_str(),
                    }),
                    MetadataFold::KeyRevoked { key_id: key.key_id },
                )
            };
            let event = self.seal(
                Some(&last),
                admin.tenant_id,
                event_type,
                &admin.principal,
                Some(admin.key_id),
                with_act_id(payload, act_id),
            )?;
            // A suspension's instant is its event's.
            let fold = match fold {
                MetadataFold::KeySuspended { key_id, suspension } => MetadataFold::KeySuspended {
                    key_id,
                    suspension: KeySuspension {
                        at: event.envelope.at.clone(),
                        ..suspension
                    },
                },
                other => other,
            };
            last = event.clone();
            links.push((event, fold));
        }
        Ok(links)
    }

    /// `POST /v2/admin/acts/{act}/contest` (ADR-0097 d8): the admin person
    /// an open contestable act is against contests it from their own
    /// console session, or from the contest-only sign-in
    /// ([`Self::contest_admin_act_as`]). The act moves to `contested` and
    /// the entry's flag and sign-in come back in the same commit: an
    /// un-flagged or changed entry is flagged again for its user, a removed
    /// one added again, a disabled person enabled. The target's admin keys
    /// stay suspended, and nothing revoked comes back.
    ///
    /// # Errors
    /// `not_contestable`, `not_target`, an act the tenant does not hold,
    /// and the store's.
    pub async fn contest_admin_act(
        &self,
        bearer: impl Into<Bearer<'_>>,
        act_id: Uuid,
    ) -> Result<AdminActRecord, AppError> {
        let caller = self
            .key_act_caller(bearer.into(), "contest_admin_act")
            .await?;
        let Some(user) = caller
            .key
            .session_user
            .clone()
            .filter(|_| caller.key.credential == Credential::Session)
        else {
            return Err(AppError::AdminAct(AdminActRefusal::NotTarget));
        };
        self.contest_admin_act_as(caller.key.tenant_id, &user, act_id)
            .await
    }

    /// The act a contest-only sign-in opened, for its page (ADR-0097 d8):
    /// read under the grant the sign-in matched, so it names only the act
    /// the grant names.
    ///
    /// # Errors
    /// An act the tenant does not hold, and the store's.
    pub async fn contest_act(
        &self,
        grant: &super::ContestGrant,
    ) -> Result<AdminActRecord, AppError> {
        self.journal
            .admin_act(grant.tenant_id, grant.act_id)
            .await?
            .ok_or(AppError::NotFound)
    }

    /// [`Self::contest_admin_act`] for `user`, whom the composition has
    /// identified: their own session, or the contest-only sign-in, whose
    /// provider identity matched the entry as it stood before the act
    /// (ADR-0097 d8).
    ///
    /// # Errors
    /// As [`Self::contest_admin_act`].
    pub async fn contest_admin_act_as(
        &self,
        tenant_id: Uuid,
        user: &Name,
        act_id: Uuid,
    ) -> Result<AdminActRecord, AppError> {
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !act.act.contestable() || act.state != AdminActState::Effective {
            return Err(AppError::AdminAct(AdminActRefusal::NotContestable));
        }
        if target_user(&act).as_ref() != Some(user) {
            return Err(AppError::AdminAct(AdminActRefusal::NotTarget));
        }
        // The entry is restored as the act's own admin key set it, sealed
        // as the contesting person with no key acting.
        let actor_key = match act.actor_key_id {
            Some(id) => self.journal.key(tenant_id, id).await?,
            None => None,
        }
        .ok_or_else(|| {
            AppError::StoredResponse(format!("admin act {act_id} names no actor key"))
        })?;
        let by = Sealer {
            tenant_id,
            principal: user.as_str().to_owned(),
            key_id: None,
        };
        act.state = AdminActState::Contested;
        let prev = self.head_event(tenant_id).await?;
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::ADMIN_ACT,
            user.as_str(),
            None,
            act_payload(&act),
        )?;
        let mut links: Links = vec![(event, MetadataFold::AdminAct(Box::new(act.clone())))];
        self.restore_standing(&actor_key, &by, &act, &mut links)
            .await?;
        self.commit_links(links).await?;
        Ok(act)
    }

    /// The target's containment from the contest-only sign-in (ADR-0097
    /// d8; review finding core-10): below three admin persons, the person
    /// an open act is against revokes every live admin key of the act's
    /// initiator, its bearer keys, its `<user>-admin` session keys, which
    /// ends its admin sessions, and the act's own key, each final. Sealed as
    /// the target with no key acting, each `key.revoked` naming the act,
    /// in one commit. Reached only through the contest-only sign-in, never
    /// through an admin key. Answers the keys revoked.
    ///
    /// # Errors
    /// `not_contestable` for an act that is not open, `not_target` for
    /// another person, `not_frozen` with three or more admin persons, an act
    /// the tenant does not hold, and the store's.
    pub async fn contain_initiator_as(
        &self,
        tenant_id: Uuid,
        user: &Name,
        act_id: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        let prev = self.head_event(tenant_id).await?;
        let act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !act.act.contestable()
            || !matches!(
                act.state,
                AdminActState::Effective | AdminActState::Contested
            )
        {
            return Err(AppError::AdminAct(AdminActRefusal::NotContestable));
        }
        if target_user(&act).as_ref() != Some(user) {
            return Err(AppError::AdminAct(AdminActRefusal::NotTarget));
        }
        if self.dispute_admins(tenant_id).await? >= 3 {
            return Err(AppError::AdminAct(AdminActRefusal::NotFrozen));
        }
        let mut keys: Vec<KeyRecord> = Vec::new();
        if let Some(initiator) = &act.actor_person {
            keys.extend(self.admin_keys_of(tenant_id, initiator).await?);
            keys.extend(
                self.journal
                    .web_session_keys(tenant_id, initiator)
                    .await?
                    .into_iter()
                    .filter(|k| k.role == Role::Admin),
            );
        }
        if let Some(id) = act.actor_key_id
            && let Some(key) = self.journal.key(tenant_id, id).await?
            && key.role == Role::Admin
        {
            keys.push(key);
        }
        keys.retain(|k| k.revoked_at.is_none());
        keys.sort_by_key(|k| k.key_id);
        keys.dedup_by_key(|k| k.key_id);
        let mut links: Links = Vec::with_capacity(keys.len());
        let mut last = prev;
        for key in &keys {
            let event = self.seal(
                last.as_ref(),
                tenant_id,
                event_types::KEY_REVOKED,
                user.as_str(),
                None,
                with_act_id(
                    json!({
                        "key_id": key.key_id.to_string(),
                        "revoked_by_key_id": Value::Null,
                        "actor_person": user.as_str(),
                        "reason": Value::Null,
                        "cause": Value::Null,
                    }),
                    act_id,
                ),
            )?;
            last = Some(event.clone());
            links.push((event, MetadataFold::KeyRevoked { key_id: key.key_id }));
        }
        if !links.is_empty() {
            self.commit_links(links).await?;
        }
        Ok(keys.into_iter().map(|k| k.key_id).collect())
    }

    /// `POST /v2/admin/acts/{act}/settle` (ADR-0097 d8, d11): with three or
    /// more admin persons, a third admin person who counts settles an open
    /// contestable act. `confirm`: the target's suspended admin keys are
    /// revoked, `cause: settlement`, and a contest's restoration is undone
    /// by the act's effect again. Reversed: the suspension lifts and the
    /// entry is restored where no contest restored it. The settled
    /// `admin.act` names the settler as `confirmed_by_person` when
    /// confirmed, and none when reversed. Below three admin persons:
    /// `fewer_than_three`; the operator settles from the host (d19).
    ///
    /// # Errors
    /// `not_contestable`, `fewer_than_three`, `not_settler`, an act the
    /// tenant does not hold, and the store's.
    pub async fn settle_admin_act(
        &self,
        bearer: impl Into<Bearer<'_>>,
        act_id: Uuid,
        confirm: bool,
    ) -> Result<AdminActRecord, AppError> {
        let admin = self
            .approval_caller(bearer.into(), "settle_admin_act")
            .await?;
        require_role(&admin, Role::Admin, "settle_admin_act")?;
        let admin = admin.key;
        let tenant_id = admin.tenant_id;
        // The chain head is read before the act, so a contest committed in
        // between fails this commit's chain and the retry reads the act
        // again (review finding store-6; as recovery_sweep reads it).
        let prev = self.head_event(tenant_id).await?;
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !act.act.contestable()
            || !matches!(
                act.state,
                AdminActState::Effective | AdminActState::Contested
            )
        {
            return Err(AppError::AdminAct(AdminActRefusal::NotContestable));
        }
        if self.dispute_admins(tenant_id).await? < 3 {
            return Err(AppError::AdminAct(AdminActRefusal::FewerThanThree));
        }
        let target = target_user(&act);
        let settler = self.counted_person_of(&admin).await?;
        let standing = self.journal.admin_standing(tenant_id).await?;
        let counts = settler.as_ref().is_some_and(|p| {
            Some(p) != act.actor_person.as_ref()
                && Some(p) != target.as_ref()
                && standing.persons.iter().any(|a| {
                    &a.user == p
                        && !a.disabled
                        && oml_domain::admin_act::counts_for_act(
                            a.admin_since.unix_micros(),
                            act.at.unix_micros(),
                        )
                })
        });
        if !counts {
            return Err(AppError::AdminAct(AdminActRefusal::NotSettler));
        }
        let contested = act.state == AdminActState::Contested;
        act.state = AdminActState::Settled;
        act.confirmed_by_person = if confirm { settler } else { None };
        // The outcome on the act's row, which migration 0098's link guard
        // reads before a reversal returns keys (S11; the fix lane's reading
        // F10, data-8).
        record_outcome(&mut act, confirm);
        act.settled_by_key_id = Some(admin.key_id);
        let by = Sealer::of(&admin);
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::ADMIN_ACT,
            &by.principal,
            by.key_id,
            act_payload(&act),
        )?;
        let at = event.envelope.at.clone();
        let mut links: Links = vec![(event, MetadataFold::AdminAct(Box::new(act.clone())))];
        self.settlement_links(&by, &admin, &act, confirm, contested, &mut links)
            .await?;
        self.commit_links(links).await?;
        act.settled_at = Some(at);
        Ok(act)
    }

    /// `POST /v2/operator/tenants/{tenant}/acts/{act}/settle` (ADR-0097
    /// d19): the operator, from the host, confirms or reverses the
    /// contested act of a freeze open at least 24 hours, a placeholder. The
    /// composition has checked the host's per-tenant token; no key acts.
    /// The settlement does what a third admin person's does (d8): confirmed,
    /// the target's suspended admin keys are revoked, `cause: settlement`;
    /// reversed, the suspension lifts and the entry is restored. It issues
    /// no key and reads no content. In one commit: the settled `admin.act`,
    /// naming no settler, `operator.settlement`, the effect's events, and a
    /// `settlement` notice to every admin person and both parties (d20).
    /// The answer carries the notice's email for the composition to send.
    ///
    /// # Errors
    /// `not_frozen` for an act that is not an open act against an admin
    /// below three admin persons, `freeze_too_recent` before 24 hours, an
    /// act the tenant does not hold, and the store's.
    pub async fn operator_settle(
        &self,
        tenant_id: Uuid,
        act_id: Uuid,
        confirm: bool,
    ) -> Result<OperatorSettlement, AppError> {
        // The chain head is read before the act (review finding store-6).
        let prev = self.head_event(tenant_id).await?;
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if !act.act.contestable()
            || !matches!(
                act.state,
                AdminActState::Effective | AdminActState::Contested
            )
            || self.dispute_admins(tenant_id).await? >= 3
        {
            return Err(AppError::AdminAct(AdminActRefusal::NotFrozen));
        }
        let now = self.clock.now();
        if now.unix_micros().saturating_sub(act.at.unix_micros()) < OPERATOR_SETTLE_AFTER_US {
            return Err(AppError::AdminAct(AdminActRefusal::FreezeTooRecent));
        }
        // The entry is restored or taken again as the act's own admin key
        // set it, as a contest restores it; the events are sealed as the
        // operator, with no key acting.
        let actor_key = match act.actor_key_id {
            Some(id) => self.journal.key(tenant_id, id).await?,
            None => None,
        }
        .ok_or_else(|| {
            AppError::StoredResponse(format!("admin act {act_id} names no actor key"))
        })?;
        let by = Sealer {
            tenant_id,
            principal: OPERATOR_PRINCIPAL.to_owned(),
            key_id: None,
        };
        let contested = act.state == AdminActState::Contested;
        let freeze_opened_at = act.at.clone();
        act.state = AdminActState::Settled;
        act.confirmed_by_person = None;
        act.settled_by_key_id = None;
        record_outcome(&mut act, confirm);
        let target = target_user(&act);
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::ADMIN_ACT,
            &by.principal,
            None,
            act_payload(&act),
        )?;
        let at = event.envelope.at.clone();
        let mut links: Links = vec![(event, MetadataFold::AdminAct(Box::new(act.clone())))];
        let outcome = if confirm { "confirmed" } else { "reversed" };
        self.push_link(
            &by,
            act_id,
            &mut links,
            event_types::OPERATOR_SETTLEMENT,
            json!({
                "outcome": outcome,
                "act": act.act.as_str(),
                "initiator": act.actor_person.as_ref().map(Name::as_str),
                "target": target.as_ref().map(Name::as_str),
                "freeze_opened_at": freeze_opened_at.as_str(),
            }),
            MetadataFold::AdminRead,
        )?;
        self.settlement_links(&by, &actor_key, &act, confirm, contested, &mut links)
            .await?;
        let mut recipients = self.admin_persons(tenant_id).await?;
        recipients.extend(act.actor_person.clone());
        recipients.extend(target.clone());
        let detail = json!({
            "act": act.act.as_str(),
            "target": act.target,
            "actor_person": act.actor_person.as_ref().map(Name::as_str),
            "outcome": outcome,
        });
        let notified: Vec<Name> = recipients.iter().cloned().collect();
        let last = links.last().map(|(e, _)| e.clone()).expect("a link");
        links.push(self.notice_link(
            &last,
            Some(act_id),
            super::notices::NoticeSpec {
                kind: oml_domain::notice::NoticeKind::Settlement,
                recipients,
                detail,
            },
        )?);
        self.commit_links(links).await?;
        act.settled_at = Some(at);
        let mut to = self.entry_emails(tenant_id, &notified).await?;
        if let Ok((email, _, _)) = Self::before_entry(&act)
            && !to.contains(&email)
        {
            to.push(email);
        }
        let mail = OutboundMail {
            to,
            subject: "OML: the operator settled an act against an admin person".to_owned(),
            body: format!(
                "The operator settled an act against an admin person from the host.\n\n\
                 Tenant: {tenant_id}\n\
                 Act: {act_id} ({kind})\n\
                 Outcome: {outcome}\n\
                 Initiator: {initiator}\n\
                 Target: {target}\n\n\
                 The settlement is journalled as operator.settlement, and each admin person \
                 finds its notice in To do on the console.\n",
                kind = act.act.as_str(),
                initiator = act.actor_person.as_ref().map_or("none", Name::as_str),
                target = target.as_ref().map_or("none", Name::as_str),
            ),
        };
        Ok(OperatorSettlement {
            act,
            notified,
            mail,
        })
    }

    /// The addresses of the entries naming any of `persons`, a disabled or
    /// pending entry included: a recovery or settlement email goes to the
    /// admin persons who see nothing in-product (ADR-0097 d20).
    async fn entry_emails(
        &self,
        tenant_id: Uuid,
        persons: &[Name],
    ) -> Result<Vec<Email>, AppError> {
        const PAGE: usize = 200;
        let mut found = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .journal
                .web_entries(tenant_id, after.as_ref(), PAGE)
                .await?;
            for entry in &page {
                if persons.contains(&entry.user) && !found.contains(&entry.email) {
                    found.push(entry.email.clone());
                }
            }
            match page.last() {
                Some(last) if page.len() == PAGE => after = Some(last.email.digest()),
                _ => return Ok(found),
            }
        }
    }

    /// What a settlement does after its settled `admin.act` link, whoever
    /// settles (ADR-0097 d8, d19): confirmed, the target's admin keys the
    /// act suspended are revoked, `cause: settlement`, and a contest's
    /// restoration is undone; reversed, the suspension lifts and the entry
    /// is restored where no contest restored it. `entry_key` is the key the
    /// restored entry records as having set it.
    async fn settlement_links(
        &self,
        by: &Sealer,
        entry_key: &KeyRecord,
        act: &AdminActRecord,
        confirm: bool,
        contested: bool,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let tenant_id = by.tenant_id;
        let suspended: Vec<KeyRecord> = match &target_user(act) {
            Some(user) => self
                .admin_keys_of(tenant_id, user)
                .await?
                .into_iter()
                .filter(|k| {
                    k.suspended
                        .as_ref()
                        .is_some_and(|s| s.act_id == Some(act.act_id))
                })
                .collect(),
            None => Vec::new(),
        };
        for key in suspended {
            let (event_type, payload, fold) = if confirm {
                (
                    event_types::KEY_REVOKED,
                    json!({
                        "key_id": key.key_id.to_string(),
                        "revoked_by_key_id": by.key_id.map(|k| k.to_string()),
                        "actor_person": act.confirmed_by_person.as_ref().map(Name::as_str),
                        "reason": Value::Null,
                        "cause": AdminActCause::Settlement.as_str(),
                    }),
                    MetadataFold::KeyRevoked { key_id: key.key_id },
                )
            } else {
                (
                    event_types::KEY_SUSPENSION_LIFTED,
                    json!({
                        "key_id": key.key_id.to_string(),
                        "cause": SuspensionCause::AgainstAdmin.as_str(),
                    }),
                    MetadataFold::KeySuspensionLifted { key_id: key.key_id },
                )
            };
            self.push_link(by, act.act_id, links, event_type, payload, fold)?;
        }
        // A reversed disable of an admin person undoes the re-link taken in
        // its commit (ADR-0097, amendment of 2026-12-05, S11).
        if !confirm && act.act == AdminActKind::DisableAdmin {
            self.relink_reversal(&by.relink(), act, links).await?;
        }
        match (confirm, contested) {
            // A contest restored the entry; the confirmed act applies again.
            (true, true) => self.reapply_standing(entry_key, by, act, links).await?,
            // Reversed with no contest: the entry comes back now.
            (false, false) => self.restore_standing(entry_key, by, act, links).await?,
            _ => {}
        }
        Ok(())
    }

    /// The keys the tenant's server issuer issued that are not one of the
    /// four session-key shapes (`key.issuer_unexpected_shape`, critical,
    /// ADR-0097 d18): a session key named `<user>-web` (contributor),
    /// `<user>-review` (reviewer), `<user>-curate` or `<user>-admin`
    /// (admin), serving that user.
    pub(crate) async fn issuer_unexpected_shapes(&self, tenant_id: Uuid) -> Result<u64, AppError> {
        let issuer = super::fixes::server_issuer_id(tenant_id);
        Ok(self
            .journal
            .web_keys_issued_by(tenant_id, issuer)
            .await?
            .iter()
            .filter(|k| !session_key_shape(k))
            .count() as u64)
    }

    /// The entry as the act found it, from its effect (ADR-0097 d8).
    fn before_entry(act: &AdminActRecord) -> Result<(Email, Name, bool), AppError> {
        let bad = || AppError::StoredResponse(format!("admin act {} holds no entry", act.act_id));
        let before = act.effect.get("before").ok_or_else(bad)?;
        let email = before
            .get("email")
            .and_then(Value::as_str)
            .and_then(|e| Email::parse(e).ok())
            .ok_or_else(bad)?;
        let user = before
            .get("user")
            .and_then(Value::as_str)
            .and_then(|u| Name::parse(u).ok())
            .ok_or_else(bad)?;
        let disabled = before
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok((email, user, disabled))
    }

    /// Restores the flag and sign-in the act took (ADR-0097 d8): the entry
    /// flagged again for its user, added again where removed, and the
    /// person enabled where the act disabled them.
    async fn restore_standing(
        &self,
        admin: &KeyRecord,
        by: &Sealer,
        act: &AdminActRecord,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let (email, user, disabled) = Self::before_entry(act)?;
        if act.act == AdminActKind::DisableAdmin {
            if !disabled {
                self.push_link(
                    by,
                    act.act_id,
                    links,
                    event_types::WEB_USER_ENABLED,
                    json!({ "user": user.as_str() }),
                    MetadataFold::UserEnabled { user: user.clone() },
                )?;
                // Enabling the person declines a pending re-link of them, in
                // the enable's commit (ADR-0097, amendment of 2026-12-05, S4).
                self.relink_declines_on_enable(&by.relink(), &user, links)
                    .await?;
            }
            return Ok(());
        }
        let req = WebEmailRequest {
            email,
            user,
            admin: true,
        };
        // The entry comes back as it stood before the act: accepted, with
        // its pinned provider subjects, so the person signs in again. The
        // allowlist's rule that an entry naming an existing person waits on
        // that person is for new entries, not for a restored one (ADR-0097
        // d8, answer 3; review finding core-8).
        let subject = |field: &str| {
            act.effect
                .get("before")
                .and_then(|b| b.get(field))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        if let Some((_, _, event_type, fold, mut payload)) =
            self.entry_change(admin, &req, true).await?
        {
            // Its terms version and its disabled state come back too
            // (re-review of core-8).
            let disabled_at = subject("disabled_at").and_then(|t| EventTime::parse(&t).ok());
            let restore = |entry: &mut WebEntry| {
                entry.pending = false;
                if entry.google_subject.is_none() {
                    entry.google_subject = subject("google_subject");
                }
                if entry.github_subject.is_none() {
                    entry.github_subject = subject("github_subject");
                }
                if entry.terms_version.is_none() {
                    entry.terms_version = subject("terms_version");
                }
                if entry.disabled_at.is_none() {
                    entry.disabled_at.clone_from(&disabled_at);
                }
            };
            let fold = match fold {
                MetadataFold::WebEmailAllowed(mut entry) => {
                    restore(&mut entry);
                    MetadataFold::WebEmailAllowed(entry)
                }
                MetadataFold::WebEmailChanged {
                    mut entry,
                    keep_an_admin,
                } => {
                    restore(&mut entry);
                    MetadataFold::WebEmailChanged {
                        entry,
                        keep_an_admin,
                    }
                }
                other => other,
            };
            payload["pending"] = json!(false);
            // A restored entry that was disabled says so, so a replay of
            // the admin-entry events reads it as the fold does (0078).
            if disabled_at.is_some() {
                payload["disabled"] = json!(true);
            }
            // The flag comes back with the acceptance the act took away, so
            // the restored admin person counts as before the act; an act
            // that recorded none restores at the restoration (ADR-0097 d8,
            // d11; #536).
            let fold = match subject("admin_since").and_then(|t| EventTime::parse(&t).ok()) {
                Some(admin_since) => {
                    payload["admin_since"] = json!(admin_since.as_str());
                    MetadataFold::WebEntryRestored {
                        fold: Box::new(fold),
                        email_hash: req.email.digest(),
                        admin_since,
                    }
                }
                None => fold,
            };
            self.push_link(by, act.act_id, links, event_type, payload, fold)?;
        }
        Ok(())
    }

    /// Applies the act's effect again after a contest restored the entry
    /// (ADR-0097 d8).
    async fn reapply_standing(
        &self,
        admin: &KeyRecord,
        by: &Sealer,
        act: &AdminActRecord,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let (email, user, _) = Self::before_entry(act)?;
        match act.act {
            AdminActKind::DisableAdmin => self.push_link(
                by,
                act.act_id,
                links,
                event_types::WEB_USER_DISABLED,
                json!({ "user": user.as_str(), "by_key_id": admin.key_id.to_string() }),
                MetadataFold::UserDisabled { user },
            ),
            AdminActKind::RemoveAdmin => self.push_link(
                by,
                act.act_id,
                links,
                event_types::WEB_EMAIL_REMOVED,
                json!({
                    "email_digest": email.digest().to_prefixed(),
                    "user": user.as_str(),
                    "admin": true,
                    "by_key_id": admin.key_id.to_string(),
                    "pending": false,
                }),
                MetadataFold::WebEmailRemoved {
                    email_hash: email.digest(),
                    keep_an_admin: true,
                },
            ),
            _ => {
                let after_user = act
                    .effect
                    .get("after")
                    .and_then(|a| a.get("user"))
                    .and_then(Value::as_str)
                    .and_then(|u| Name::parse(u).ok())
                    .unwrap_or(user);
                let req = WebEmailRequest {
                    email,
                    user: after_user,
                    admin: false,
                };
                if let Some((_, _, event_type, fold, payload)) =
                    self.entry_change(admin, &req, true).await?
                {
                    self.push_link(by, act.act_id, links, event_type, payload, fold)?;
                }
                Ok(())
            }
        }
    }

    /// Seals `payload` after the last of `links`, naming `act_id`.
    fn push_link(
        &self,
        by: &Sealer,
        act_id: Uuid,
        links: &mut Links,
        event_type: &str,
        payload: Value,
        fold: MetadataFold,
    ) -> Result<(), AppError> {
        let prev = links.last().map(|(e, _)| e.clone());
        let event = self.seal(
            prev.as_ref(),
            by.tenant_id,
            event_type,
            &by.principal,
            by.key_id,
            with_act_id(payload, act_id),
        )?;
        links.push((event, fold));
        Ok(())
    }

    /// Commits `links` as one chain.
    async fn commit_links(&self, links: Links) -> Result<(), AppError> {
        let reqs = links
            .into_iter()
            .map(|(event, fold)| commit_request(event, fold, None))
            .collect();
        self.commit_requests(reqs).await?;
        Ok(())
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: crate::ports::JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The open contestable acts against an admin (ADR-0097 d8):
    /// `effective` or `contested`.
    pub(crate) async fn open_disputes(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<AdminActRecord>, AppError> {
        let mut open = Vec::new();
        for state in [AdminActState::Effective, AdminActState::Contested] {
            open.extend(
                self.journal
                    .admin_acts(tenant_id, Some(state))
                    .await?
                    .into_iter()
                    .filter(|a| a.act.contestable()),
            );
        }
        Ok(open)
    }

    /// The admin persons a settlement counts (ADR-0097 d8): the tenant's
    /// live admin persons and every open act's target, whom the act took
    /// out of the count.
    async fn dispute_admins(&self, tenant_id: Uuid) -> Result<usize, AppError> {
        let mut persons: std::collections::BTreeSet<Name> = self
            .journal
            .admin_standing(tenant_id)
            .await?
            .persons
            .into_iter()
            .filter(|p| !p.disabled)
            .map(|p| p.user)
            .collect();
        for act in self.open_disputes(tenant_id).await? {
            if let Some(user) = target_user(&act) {
                persons.insert(user);
            }
        }
        Ok(persons.len())
    }

    /// The freezes open at least 24 hours, which the operator may settle
    /// from the host (`operator.settlement_due`, ADR-0097 d19).
    pub(crate) async fn settlements_due(&self, tenant_id: Uuid) -> Result<u64, AppError> {
        let open = self.open_disputes(tenant_id).await?;
        if open.is_empty() || self.dispute_admins(tenant_id).await? >= 3 {
            return Ok(0);
        }
        let now = self.clock.now().unix_micros();
        Ok(open
            .iter()
            .filter(|a| now.saturating_sub(a.at.unix_micros()) >= OPERATOR_SETTLE_AFTER_US)
            .count() as u64)
    }

    /// The freeze an open dispute below three admin persons holds, if any
    /// (ADR-0097 d8).
    pub async fn freeze(&self, tenant_id: Uuid) -> Result<Option<Freeze>, AppError> {
        let open = self.open_disputes(tenant_id).await?;
        let Some(act) = open.first() else {
            return Ok(None);
        };
        if self.dispute_admins(tenant_id).await? >= 3 {
            return Ok(None);
        }
        Ok(target_user(act).map(|target| Freeze {
            act_id: act.act_id,
            initiator: act.actor_person.clone(),
            target,
        }))
    }

    /// Refuses `kind` by `person` during a freeze (ADR-0097 d8): both
    /// parties lose widening, and the initiator acts against an admin.
    pub(crate) async fn check_freeze(
        &self,
        tenant_id: Uuid,
        person: Option<&Name>,
        kind: AdminActKind,
    ) -> Result<(), AppError> {
        let Some(person) = person else {
            return Ok(());
        };
        let Some(freeze) = self.freeze(tenant_id).await? else {
            return Ok(());
        };
        let initiator = freeze.initiator.as_ref() == Some(person);
        let party = initiator || &freeze.target == person;
        let refused = match kind.class() {
            AdminActClass::Widening => party,
            AdminActClass::AgainstAdmin => initiator,
            _ => false,
        };
        if refused {
            return Err(AppError::AdminAct(AdminActRefusal::Frozen));
        }
        Ok(())
    }
}

/// Records a settlement's outcome on the act, `effect.outcome`: `upheld` or
/// `reversed`, whoever settles (ADR-0097 d8, d19; the fix lane's reading
/// F10, data-8). The row's `confirmed_by_person` cannot tell them apart: an
/// operator's settlement names no person either way.
fn record_outcome(act: &mut AdminActRecord, confirm: bool) {
    if !act.effect.is_object() {
        act.effect = json!({});
    }
    act.effect["outcome"] = json!(if confirm { "upheld" } else { "reversed" });
}
