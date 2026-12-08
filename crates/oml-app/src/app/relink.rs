//! A disabled person's keys pass to a successor (ADR-0097, amendment of
//! 2026-12-05, S1 to S11; ADR-0085 R8; #603). One admin act, `relink_keys`,
//! taken in the commit of the disable or on its own, covers the person's
//! linked keys, which pass to the successor and pause until rotated, and
//! the agent and service keys they issued, whose issuer person is
//! re-pointed; a user key issued through a linked key before the re-link
//! counts as no person. To the acting admin person the act is consent and
//! takes effect at once; to another person it is widening and waits on a
//! second admin person and on that person's acceptance from their own
//! console session.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::admin_act::{AdminActKind, AdminActState, counts_for_act};
use oml_domain::name::Name;
use oml_domain::notice::NoticeKind;
use oml_domain::{Role, SignedEnvelope, UsedBy, event_types};

use super::admin_acts::{BegunAct, act_payload, with_act_id};
use super::{App, Caller, commit_request, require_role};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer, WebStore};
use crate::types::{
    AdminActRecord, AdminActRefusal, AppError, Bearer, Credential, KeyRecord, KeySuspension,
    RelinkChange, RelinkRefusal, SuspensionCause,
};

type Links = Vec<(SignedEnvelope, MetadataFold)>;

/// The keys a re-link covers at its seq (S1): the person's linked keys,
/// the agent and service keys they issued, and the user keys counted
/// through a linked key, which the act names and does not move.
#[derive(Debug, Clone, Default)]
pub(crate) struct Covered {
    pub linked: Vec<KeyRecord>,
    pub issued: Vec<KeyRecord>,
    pub uncounted: Vec<KeyRecord>,
}

impl Covered {
    /// Whether the act covers no key: a disable that covers none journals
    /// no `relink_keys` act (S2).
    pub(crate) fn is_empty(&self) -> bool {
        self.linked.is_empty() && self.issued.is_empty()
    }

    fn ids(keys: &[KeyRecord]) -> Vec<String> {
        let mut ids: Vec<String> = keys.iter().map(|k| k.key_id.to_string()).collect();
        ids.sort();
        ids
    }

    /// Whether `target`'s linked and issued lists name exactly these keys:
    /// the sets the act moves (S4's `keys_changed`). The uncounted list is
    /// not compared: a user key issued or revoked under a covered key
    /// changes it, and the effect reads it again (the fix lane's reading
    /// F5, relink-7).
    fn same_as(&self, target: &Value) -> bool {
        let listed = |field: &str| -> Vec<String> {
            let mut ids: Vec<String> = target
                .get(field)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            ids.sort();
            ids
        };
        listed("linked") == Self::ids(&self.linked) && listed("issued") == Self::ids(&self.issued)
    }
}

/// What a disable or a standalone re-link answers of its act (S9): `null`
/// where no key is covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelinkSummary {
    pub act_id: Uuid,
    pub state: AdminActState,
    pub successor: Name,
    pub linked: usize,
    pub issued: usize,
    pub uncounted: usize,
}

/// What a re-link back from one holder came to (E5).
pub(crate) enum RelinkBack {
    /// The holder holds none of the keys now: no act.
    None,
    /// A re-link of the holder is pending: no act, and the enable names
    /// the holder (the fix lane's reading F4, relink-5).
    Skipped,
    /// The act begun, its ask, and the keys it covers.
    Begun(Box<(BegunAct, Links, Covered)>),
}

/// Who seals the effect's events: the key that completed the act, or, for a
/// settlement from the host, no key.
#[derive(Clone)]
pub(crate) struct RelinkSealer {
    pub tenant_id: Uuid,
    pub principal: String,
    pub key_id: Option<Uuid>,
}

impl RelinkSealer {
    pub(crate) fn of(key: &KeyRecord) -> Self {
        Self {
            tenant_id: key.tenant_id,
            principal: key.principal.clone(),
            key_id: Some(key.key_id),
        }
    }
}

fn name_at(value: &Value, field: &str) -> Option<Name> {
    value
        .get(field)
        .and_then(Value::as_str)
        .and_then(|s| Name::parse(s).ok())
}

/// Whether `key` is one the person used themselves and the act covers as
/// linked (S1(a)): a live tenant bearer key accepted-linked to `root`, no
/// admin key, no session key.
fn linked_to(key: &KeyRecord, root: Uuid, now: &oml_domain::EventTime) -> bool {
    key.linked_user == Some(root)
        && key.revoked_at.is_none()
        && !key.expired_at(now)
        && key.user.is_none()
        && key.credential == Credential::Bearer
        && key.role != Role::Admin
        && key.session_user.is_none()
}

/// Whether `key` is an issued key the act covers (S1(b)): a live agent or
/// service key, not a user, admin or session key.
fn issued_key(key: &KeyRecord, now: &oml_domain::EventTime) -> bool {
    matches!(key.used_by, UsedBy::Agent | UsedBy::Service)
        && key.revoked_at.is_none()
        && !key.expired_at(now)
        && key.user.is_none()
        && key.role != Role::Admin
        && key.credential != Credential::Session
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The keys a re-link of `person` covers now (S1). Reads the person's
    /// linked keys by `(tenant, linked_user)` and their issued keys by
    /// `(tenant, issuer_person)`, and walks the user keys each linked key
    /// issued, to [`super::COUNTED_PERSON_DEPTH`].
    pub(crate) async fn relink_covered(
        &self,
        tenant_id: Uuid,
        person: &Name,
    ) -> Result<Covered, AppError> {
        self.relink_covered_where(tenant_id, person, |_| true).await
    }

    /// The keys a re-link back from `holder` to `person` covers now
    /// (ADR-0097, note of 2026-12-08, E5): of the keys a re-link of `holder`
    /// would cover, those whose re-link in force passed them from `person`.
    pub(crate) async fn relink_back_covered(
        &self,
        tenant_id: Uuid,
        holder: &Name,
        person: &Name,
    ) -> Result<Covered, AppError> {
        self.relink_covered_where(tenant_id, holder, |k| {
            k.relinked.as_ref().is_some_and(|r| &r.from == person)
        })
        .await
    }

    /// [`Self::relink_covered`], keeping only the linked and issued keys
    /// `keep` admits, and walking the user keys from those linked keys.
    async fn relink_covered_where(
        &self,
        tenant_id: Uuid,
        person: &Name,
        keep: impl Fn(&KeyRecord) -> bool,
    ) -> Result<Covered, AppError> {
        let now = self.clock.now();
        let mut covered = Covered::default();
        if let Some(root) = self.signup_root(tenant_id, person).await? {
            covered.linked = self
                .journal
                .web_linked_keys(tenant_id, root)
                .await?
                .into_iter()
                .filter(|k| linked_to(k, root, &now) && keep(k))
                .collect();
        }
        covered.issued = self
            .journal
            .web_keys_of_issuer_person(tenant_id, person)
            .await?
            .into_iter()
            .filter(|k| issued_key(k, &now) && keep(k))
            .collect();
        let mut frontier: Vec<Uuid> = covered.linked.iter().map(|k| k.key_id).collect();
        let mut seen: BTreeSet<Uuid> = frontier.iter().copied().collect();
        for _ in 0..super::COUNTED_PERSON_DEPTH {
            let mut next = Vec::new();
            for issuer in frontier {
                for key in self.journal.web_keys_issued_by(tenant_id, issuer).await? {
                    if key.user.is_some()
                        && key.session_user.is_none()
                        && key.revoked_at.is_none()
                        && seen.insert(key.key_id)
                    {
                        next.push(key.key_id);
                        covered.uncounted.push(key);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        Ok(covered)
    }

    /// The successor a re-link names, checked (S3, S10): `successor`, or
    /// the person the acting key counts as where none is named.
    async fn relink_successor(
        &self,
        actor: &KeyRecord,
        person: &Name,
        successor: Option<&Name>,
    ) -> Result<Name, AppError> {
        let tenant_id = actor.tenant_id;
        let successor = match successor {
            Some(named) => named.clone(),
            // An acting key that counts as no person has no default: the
            // admin names one (a reading of S3, taken by the build lane, for
            // operator confirmation).
            None => self
                .counted_person_of(actor)
                .await?
                .ok_or(AppError::Relink(RelinkRefusal::SuccessorUnknown))?,
        };
        if &successor == person {
            return Err(AppError::Relink(RelinkRefusal::SuccessorIsTarget));
        }
        if self.signup_root(tenant_id, &successor).await?.is_none() {
            return Err(AppError::Relink(RelinkRefusal::SuccessorUnknown));
        }
        if !self.person_signs_in(tenant_id, &successor).await? {
            return Err(AppError::Relink(RelinkRefusal::SuccessorDisabled));
        }
        Ok(successor)
    }

    /// Whether a `relink_keys` act of `person` waits on a confirmation or
    /// an acceptance (S10's `relink_pending`).
    pub(crate) async fn relink_pending_of(
        &self,
        tenant_id: Uuid,
        person: &Name,
    ) -> Result<Vec<AdminActRecord>, AppError> {
        let now = self.clock.now();
        Ok(self
            .journal
            .admin_acts(tenant_id, Some(AdminActState::PendingConfirmation))
            .await?
            .into_iter()
            .filter(|a| {
                a.act == AdminActKind::RelinkKeys
                    && a.state_at(&now) == AdminActState::PendingConfirmation
                    && name_at(&a.target, "person").as_ref() == Some(person)
            })
            .collect())
    }

    /// The `relink_keys` act of `person` by `actor`, sealed on `prev`, with
    /// what it applies where it takes effect at once, or `None` where the
    /// person has no covered key (S2, S3, S4). `disable_act` names the act
    /// in whose commit it is taken, which a reversed disable of an admin
    /// person undoes (S11). A re-link to the acting admin person is consent
    /// and records how it was given, `target.consent` (S4): from a session
    /// the provider subjects and the session's age, from a bearer key
    /// `via: bearer` and no session evidence.
    pub(crate) async fn begin_relink(
        &self,
        caller: &Caller,
        person: &Name,
        successor: Option<&Name>,
        reason: Option<&str>,
        prev: Option<&SignedEnvelope>,
        disable_act: Option<Uuid>,
    ) -> Result<Option<(BegunAct, Links, Covered)>, AppError> {
        let actor = &caller.key;
        let tenant_id = actor.tenant_id;
        let covered = self.relink_covered(tenant_id, person).await?;
        if covered.is_empty() {
            return Ok(None);
        }
        let successor = self.relink_successor(actor, person, successor).await?;
        if !self.relink_pending_of(tenant_id, person).await?.is_empty() {
            return Err(AppError::Relink(RelinkRefusal::RelinkPending));
        }
        let ids = |keys: &[KeyRecord]| json!(Covered::ids(keys));
        let mut target = json!({
            "person": person.as_str(),
            "successor": successor.as_str(),
            "linked": ids(&covered.linked),
            "issued": ids(&covered.issued),
            "uncounted": ids(&covered.uncounted),
        });
        if let Some(disable) = disable_act {
            target["disable_act_id"] = json!(disable.to_string());
        }
        if self.counted_person_of(actor).await?.as_ref() == Some(&successor) {
            target["consent"] = self.consent_evidence(caller).await?;
        }
        let act = self
            .begin_admin_act(
                actor,
                AdminActKind::RelinkKeys,
                target,
                reason,
                json!({}),
                prev,
            )
            .await?;
        let mut links = Vec::new();
        if act.record.state == AdminActState::PendingConfirmation {
            links.push(self.relink_ask(&act, &covered, person, &successor)?);
        }
        if act.record.state == AdminActState::Effective {
            links = self
                .relink_effect(
                    &RelinkSealer::of(actor),
                    &act.record,
                    &act.event,
                    &covered,
                    &successor,
                )
                .await?;
        }
        Ok(Some((act, links, covered)))
    }

    /// How the acting admin person consented to a re-link to themselves
    /// (S4): from their console session, `via: session` with the provider
    /// subjects and the session's age, as d7's acceptance records them;
    /// from a bearer key, `via: bearer` and no session evidence.
    async fn consent_evidence(&self, caller: &Caller) -> Result<Value, AppError> {
        if caller.session.is_some() && caller.key.credential == Credential::Session {
            let mut evidence = self.acceptance_evidence(caller).await?;
            evidence["via"] = json!("session");
            Ok(evidence)
        } else {
            Ok(json!({ "via": "bearer" }))
        }
    }

    /// The ask a pending re-link writes its named successor in its own
    /// commit, after its envelope: "Accept management of <n> keys from
    /// <person>" in To do (S8).
    fn relink_ask(
        &self,
        act: &BegunAct,
        covered: &Covered,
        person: &Name,
        successor: &Name,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let mut described: Vec<Value> = covered
            .linked
            .iter()
            .map(|k| describe(k, "linked", true))
            .collect();
        described.extend(covered.issued.iter().map(|k| describe(k, "issued", false)));
        self.notice_link(
            &act.event,
            Some(act.act_id()),
            super::notices::NoticeSpec {
                kind: NoticeKind::RelinkedKeys,
                recipients: std::iter::once(successor.clone()).collect(),
                detail: json!({
                    "act_id": act.act_id().to_string(),
                    "person": person.as_str(),
                    "successor": successor.as_str(),
                    "pending": true,
                    "keys": described,
                    "kept": [],
                }),
            },
        )
    }

    /// The re-link back an enable offers (ADR-0097, note of 2026-12-08,
    /// E5): a `relink_keys` act by `actor` passing to `person` the keys an
    /// earlier re-link passed from them to `holder`, sealed after `prev`,
    /// with its ask to `person`; [`RelinkBack::None`] where `holder` holds
    /// none of them now, and [`RelinkBack::Skipped`] where a re-link of
    /// `holder` is pending. Its successor is never its actor, so it is widening and
    /// waits on `person`'s acceptance (S4). The enable in whose commit it is
    /// taken has enabled `person` already, so `person`'s sign-in is not read
    /// here: the store has not seen that commit yet.
    pub(crate) async fn begin_relink_back(
        &self,
        actor: &KeyRecord,
        holder: &Name,
        person: &Name,
        reason: Option<&str>,
        prev: &SignedEnvelope,
        enable_act: Uuid,
    ) -> Result<RelinkBack, AppError> {
        let tenant_id = actor.tenant_id;
        let covered = self.relink_back_covered(tenant_id, holder, person).await?;
        if covered.is_empty() {
            return Ok(RelinkBack::None);
        }
        // A holder whose own re-link is pending is skipped, not the enable
        // refused: the enable answers the holder, and doctor names them
        // (`keys.relink_back_skipped`; the fix lane's reading F4, relink-5).
        if !self.relink_pending_of(tenant_id, holder).await?.is_empty() {
            return Ok(RelinkBack::Skipped);
        }
        let ids = |keys: &[KeyRecord]| json!(Covered::ids(keys));
        let act = self
            .begin_admin_act(
                actor,
                AdminActKind::RelinkKeys,
                json!({
                    "person": holder.as_str(),
                    "successor": person.as_str(),
                    "linked": ids(&covered.linked),
                    "issued": ids(&covered.issued),
                    "uncounted": ids(&covered.uncounted),
                    "back": true,
                    "enable_act_id": enable_act.to_string(),
                }),
                reason,
                json!({}),
                Some(prev),
            )
            .await?;
        let links = vec![self.relink_ask(&act, &covered, holder, person)?];
        Ok(RelinkBack::Begun(Box::new((act, links, covered))))
    }

    /// The persons who hold, by a re-link in force, keys passed from
    /// `person`: the successor of each effective or confirmed `relink_keys`
    /// act whose `person` is `person` (E5).
    pub(crate) async fn relink_holders_of(
        &self,
        tenant_id: Uuid,
        person: &Name,
    ) -> Result<Vec<Name>, AppError> {
        let mut holders: Vec<Name> = Vec::new();
        for act in self.journal.admin_acts(tenant_id, None).await? {
            if act.act == AdminActKind::RelinkKeys
                && matches!(
                    act.state,
                    AdminActState::Effective | AdminActState::Confirmed
                )
                && name_at(&act.target, "person").as_ref() == Some(person)
                && let Some(successor) = name_at(&act.target, "successor")
                && !holders.contains(&successor)
            {
                holders.push(successor);
            }
        }
        Ok(holders)
    }

    /// The effect of `act`, sealed after `prev` (S5, S6, S8): each linked
    /// key `key.relinked` and `key.suspended {cause: relink}`, each issued
    /// key `key.issuer_relinked`, then the successor's `relinked_keys`
    /// notice.
    pub(crate) async fn relink_effect(
        &self,
        by: &RelinkSealer,
        act: &AdminActRecord,
        prev: &SignedEnvelope,
        covered: &Covered,
        successor: &Name,
    ) -> Result<Links, AppError> {
        let tenant_id = by.tenant_id;
        let person = name_at(&act.target, "person").ok_or_else(|| {
            AppError::StoredResponse(format!("relink {} names no person", act.act_id))
        })?;
        let from_root = self.signup_root(tenant_id, &person).await?;
        let to_root = self
            .signup_root(tenant_id, successor)
            .await?
            .ok_or(AppError::Relink(RelinkRefusal::SuccessorUnknown))?;
        let mut links: Links = Vec::new();
        let mut last = prev.clone();
        let push = |links: &mut Links,
                    last: &mut SignedEnvelope,
                    event_type: &str,
                    payload: Value,
                    fold: MetadataFold|
         -> Result<(), AppError> {
            let event = self.seal(
                Some(last),
                tenant_id,
                event_type,
                &by.principal,
                by.key_id,
                with_act_id(payload, act.act_id),
            )?;
            *last = event.clone();
            links.push((event, fold));
            Ok(())
        };
        let mut described = Vec::new();
        for key in &covered.linked {
            let Some(from_root) = from_root else { break };
            push(
                &mut links,
                &mut last,
                event_types::KEY_RELINKED,
                json!({
                    "key_id": key.key_id.to_string(),
                    "from_user": person.as_str(),
                    "to_user": successor.as_str(),
                    "paused": true,
                }),
                MetadataFold::KeyRelinked {
                    key_id: key.key_id,
                    from_root,
                    to_root,
                    relink: Some((person.clone(), act.act_id)),
                },
            )?;
            if key.suspended.is_none() {
                let at = last.envelope.at.clone();
                push(
                    &mut links,
                    &mut last,
                    event_types::KEY_SUSPENDED,
                    json!({
                        "key_id": key.key_id.to_string(),
                        "cause": SuspensionCause::Relink.as_str(),
                    }),
                    MetadataFold::KeySuspended {
                        key_id: key.key_id,
                        suspension: KeySuspension {
                            cause: SuspensionCause::Relink,
                            act_id: Some(act.act_id),
                            at,
                        },
                    },
                )?;
            }
            described.push(describe(key, "linked", true));
        }
        for key in &covered.issued {
            push(
                &mut links,
                &mut last,
                event_types::KEY_ISSUER_RELINKED,
                json!({
                    "key_id": key.key_id.to_string(),
                    "from_user": person.as_str(),
                    "to_user": successor.as_str(),
                }),
                MetadataFold::KeyIssuerRelinked {
                    key_id: key.key_id,
                    from: person.clone(),
                    to: successor.clone(),
                    relink: Some((person.clone(), act.act_id)),
                },
            )?;
            described.push(describe(key, "issued", false));
        }
        // A rotation of a key the re-link moves, pending at its effect, is
        // declined in this commit (S7): it was asked of a person the key no
        // longer acts for.
        let moved: BTreeSet<Uuid> = covered
            .linked
            .iter()
            .chain(&covered.issued)
            .map(|k| k.key_id)
            .collect();
        for link in self.rotation_declines(by, &moved, &last).await? {
            last = link.0.clone();
            links.push(link);
        }
        links.push(self.notice_link(
            &last,
            Some(act.act_id),
            super::notices::NoticeSpec {
                kind: NoticeKind::RelinkedKeys,
                recipients: std::iter::once(successor.clone()).collect(),
                detail: json!({
                    "person": person.as_str(),
                    "successor": successor.as_str(),
                    "keys": described,
                    "kept": [],
                }),
            },
        )?);
        Ok(links)
    }

    /// The declines, sealed after `prev` by `by`, of each pending
    /// `rotate_held_key` act naming one of `keys`, journalled in the commit
    /// of a re-link's effect, a reversal or a re-link back's undo, which
    /// moves the key to another person (S7, answer 32).
    pub(crate) async fn rotation_declines(
        &self,
        by: &RelinkSealer,
        keys: &BTreeSet<Uuid>,
        prev: &SignedEnvelope,
    ) -> Result<Links, AppError> {
        let now = self.clock.now();
        let mut links: Links = Vec::new();
        let mut last = prev.clone();
        for mut act in self
            .journal
            .admin_acts(by.tenant_id, Some(AdminActState::PendingConfirmation))
            .await?
        {
            let names = act
                .target
                .get("key_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_some_and(|k| keys.contains(&k));
            if act.act != AdminActKind::RotateHeldKey
                || act.state_at(&now) != AdminActState::PendingConfirmation
                || !names
            {
                continue;
            }
            act.state = AdminActState::Declined;
            act.settled_by_key_id = by.key_id;
            let event = self.seal(
                Some(&last),
                by.tenant_id,
                event_types::ADMIN_ACT,
                &by.principal,
                by.key_id,
                act_payload(&act),
            )?;
            last = event.clone();
            links.push((event, MetadataFold::AdminAct(Box::new(act))));
        }
        Ok(links)
    }

    /// Why `act` may not take effect now, read after the chain head (S4's
    /// re-check): the person enabled again, the successor disabled or
    /// removed, or the covered keys not the ones the act showed; else the
    /// keys it covers now.
    async fn relink_changed_in(
        &self,
        tenant_id: Uuid,
        act: &AdminActRecord,
    ) -> Result<Result<Covered, RelinkChange>, AppError> {
        let (Some(person), Some(successor)) = (
            name_at(&act.target, "person"),
            name_at(&act.target, "successor"),
        ) else {
            return Err(AppError::StoredResponse(format!(
                "relink {} names no person or successor",
                act.act_id
            )));
        };
        // A re-link back passes keys from a holder who signs in, so only a
        // re-link from a disabled person reads the person's state (E5).
        let back = act.target.get("back") == Some(&Value::Bool(true));
        if !back && self.person_signs_in(tenant_id, &person).await? {
            return Ok(Err(RelinkChange::TargetEnabled));
        }
        if self.signup_root(tenant_id, &successor).await?.is_none()
            || !self.person_signs_in(tenant_id, &successor).await?
        {
            return Ok(Err(RelinkChange::SuccessorDisabled));
        }
        let covered = if back {
            self.relink_back_covered(tenant_id, &person, &successor)
                .await?
        } else {
            self.relink_covered(tenant_id, &person).await?
        };
        if !covered.same_as(&act.target) {
            return Ok(Err(RelinkChange::KeysChanged));
        }
        Ok(Ok(covered))
    }

    /// `POST /v2/web/users/{user}/relink-keys {successor?, reason}` (S2,
    /// S9): the standalone act, for a person already disabled. Refused,
    /// journalling nothing: a person who is not disabled
    /// (`person_not_disabled`), one with no covered key (`no_linked_keys`),
    /// a pending re-link of them (`relink_pending`), and S10's successor
    /// refusals.
    ///
    /// # Errors
    /// The refusals above, the caller's authentication, and the store's.
    pub async fn relink_keys(
        &self,
        admin: &Caller,
        user: &Name,
        successor: Option<&Name>,
        reason: Option<&str>,
    ) -> Result<RelinkSummary, AppError> {
        require_role(admin, Role::Admin, "relink_keys")?;
        admin.require_current_value("relink_keys")?;
        let tenant_id = admin.key.tenant_id;
        // The chain head before the state the act decides from (ADR-0097
        // d2; #539; lesson (a)).
        let prev = self.head_event(tenant_id).await?;
        if self.signup_root(tenant_id, user).await?.is_none() {
            return Err(AppError::NotFound);
        }
        if self.person_signs_in(tenant_id, user).await? {
            return Err(AppError::Relink(RelinkRefusal::PersonNotDisabled));
        }
        let Some((act, links, covered)) = self
            .begin_relink(admin, user, successor, reason, prev.as_ref(), None)
            .await?
        else {
            return Err(AppError::Relink(RelinkRefusal::NoLinkedKeys));
        };
        let summary = summary_of(&act.record, &covered)?;
        self.commit_with_act(Some(act), links).await?;
        Ok(summary)
    }

    /// `POST /v2/admin/acts/{act}/accept` (S4, S9): the named successor
    /// accepts a pending re-link from their own console session, recording
    /// the provider subject and the session's age (d7). The act takes
    /// effect here when a second admin person confirmed it already, or the
    /// tenant is `sole_admin`; otherwise the acceptance is kept in the act's
    /// `confirmations`, journalled as `admin.act` with its state unchanged.
    /// Refused, journalling nothing: a bearer key or a connection
    /// (`session_only`), another person's session (`not_successor`), and a
    /// change since the act (`changed_since`).
    ///
    /// # Errors
    /// The refusals above, an act the tenant does not hold or that is no
    /// pending re-link, and the store's.
    pub async fn accept_relink(
        &self,
        bearer: impl Into<Bearer<'_>>,
        act_id: Uuid,
    ) -> Result<AdminActRecord, AppError> {
        let bearer = bearer.into();
        if matches!(bearer, Bearer::Connection(_)) {
            return Err(AppError::Relink(RelinkRefusal::SessionOnly));
        }
        let session = self.key_act_caller(bearer, "accept_relink").await?;
        let caller = session.key.clone();
        let Some(session_user) = caller
            .session_user
            .clone()
            .filter(|_| caller.credential == Credential::Session)
        else {
            return Err(AppError::Relink(RelinkRefusal::SessionOnly));
        };
        let evidence = self.acceptance_evidence(&session).await?;
        let tenant_id = caller.tenant_id;
        // The chain head before the state the acceptance decides from
        // (lesson (a)).
        let prev = self.head_event(tenant_id).await?;
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .filter(|a| a.act == AdminActKind::RelinkKeys)
            .ok_or(AppError::NotFound)?;
        match act.state_at(&self.clock.now()) {
            AdminActState::PendingConfirmation => {}
            AdminActState::Expired => return Err(AppError::AdminAct(AdminActRefusal::Expired)),
            _ => return Err(AppError::AdminAct(AdminActRefusal::NotPending)),
        }
        if name_at(&act.target, "successor").as_ref() != Some(&session_user) {
            return Err(AppError::Relink(RelinkRefusal::NotSuccessor));
        }
        let mut confirmations = act
            .effect
            .get("confirmations")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if confirmations.get("successor").is_some_and(|v| !v.is_null()) {
            return Err(AppError::AdminAct(AdminActRefusal::NotPending));
        }
        let covered = match self.relink_changed_in(tenant_id, &act).await? {
            Ok(covered) => covered,
            Err(change) => return Err(AppError::Relink(RelinkRefusal::ChangedSince(change))),
        };
        confirmations["successor"] = json!(session_user.as_str());
        confirmations["successor_evidence"] = evidence;
        act.effect["confirmations"] = confirmations.clone();
        let admin_done = act.sole_admin
            || confirmations
                .get("admin")
                .is_some_and(|v| v.as_str().is_some());
        if !admin_done {
            let kept = self.seal(
                prev.as_ref(),
                tenant_id,
                event_types::ADMIN_ACT,
                &caller.principal,
                Some(caller.key_id),
                {
                    let mut payload = act_payload(&act);
                    payload["confirmations"] = confirmations;
                    payload
                },
            )?;
            self.commit_requests(vec![commit_request(
                kept,
                MetadataFold::AdminActEffectKept {
                    act_id,
                    effect: act.effect.clone(),
                },
                None,
            )])
            .await?;
            return Ok(act);
        }
        self.relink_takes_effect(&caller, act, prev.as_ref(), covered, &session_user)
            .await
    }

    /// The second admin person's confirmation of a pending re-link (S4):
    /// called by [`Self::confirm_admin_act`] once the confirmer counts.
    /// The successor never confirms their own acceptance (a reading taken
    /// by the build lane, for operator confirmation: one admin alone does
    /// not choose the person a key acts as).
    pub(crate) async fn confirm_relink(
        &self,
        admin: &KeyRecord,
        mut act: AdminActRecord,
        person: &Name,
        reason: &str,
        prev: Option<&SignedEnvelope>,
    ) -> Result<AdminActRecord, AppError> {
        let tenant_id = admin.tenant_id;
        if act.sole_admin {
            return Err(AppError::AdminAct(AdminActRefusal::NotPending));
        }
        if name_at(&act.target, "successor").as_ref() == Some(person) {
            return Err(AppError::AdminAct(AdminActRefusal::OwnAct));
        }
        let standing = self.journal.admin_standing(tenant_id).await?;
        let Some(counted) = standing
            .persons
            .iter()
            .find(|p| &p.user == person && !p.disabled)
        else {
            return Err(AppError::AdminAct(AdminActRefusal::NotAdminPerson));
        };
        if !counts_for_act(counted.admin_since.unix_micros(), act.at.unix_micros()) {
            return Err(AppError::AdminAct(AdminActRefusal::TooNew));
        }
        let mut confirmations = act
            .effect
            .get("confirmations")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if confirmations.get("admin").is_some_and(|v| !v.is_null()) {
            return Err(AppError::AdminAct(AdminActRefusal::NotPending));
        }
        let covered = match self.relink_changed_in(tenant_id, &act).await? {
            Ok(covered) => covered,
            Err(change) => return Err(AppError::Relink(RelinkRefusal::ChangedSince(change))),
        };
        confirmations["admin"] = json!(person.as_str());
        confirmations["admin_reason"] = json!(reason);
        act.effect["confirmations"] = confirmations.clone();
        act.confirm_reason = Some(reason.to_owned());
        let successor = name_at(&act.target, "successor").ok_or_else(|| {
            AppError::StoredResponse(format!("relink {} names no successor", act.act_id))
        })?;
        let accepted = confirmations
            .get("successor")
            .is_some_and(|v| v.as_str().is_some());
        if !accepted {
            let kept = self.seal(
                prev,
                tenant_id,
                event_types::ADMIN_ACT,
                &admin.principal,
                Some(admin.key_id),
                {
                    let mut payload = act_payload(&act);
                    payload["confirmations"] = confirmations;
                    payload
                },
            )?;
            self.commit_requests(vec![commit_request(
                kept,
                MetadataFold::AdminActEffectKept {
                    act_id: act.act_id,
                    effect: act.effect.clone(),
                },
                None,
            )])
            .await?;
            return Ok(act);
        }
        act.confirmed_by_person = Some(person.clone());
        self.relink_takes_effect(admin, act, prev, covered, &successor)
            .await
    }

    /// The commit in which a pending re-link takes effect: its `admin.act`
    /// confirmed, then its effect (S4, S6).
    async fn relink_takes_effect(
        &self,
        by: &KeyRecord,
        mut act: AdminActRecord,
        prev: Option<&SignedEnvelope>,
        covered: Covered,
        successor: &Name,
    ) -> Result<AdminActRecord, AppError> {
        let tenant_id = by.tenant_id;
        act.state = AdminActState::Confirmed;
        act.settled_by_key_id = Some(by.key_id);
        let event = self.seal(
            prev,
            tenant_id,
            event_types::ADMIN_ACT,
            &by.principal,
            Some(by.key_id),
            {
                let mut payload = act_payload(&act);
                payload["confirmations"] = act.effect["confirmations"].clone();
                payload
            },
        )?;
        let at = event.envelope.at.clone();
        let mut links = vec![(event.clone(), MetadataFold::AdminAct(Box::new(act.clone())))];
        links.extend(
            self.relink_effect(&RelinkSealer::of(by), &act, &event, &covered, successor)
                .await?,
        );
        let reqs: Vec<_> = links
            .into_iter()
            .map(|(event, fold)| commit_request(event, fold, None))
            .collect();
        self.commit_requests(reqs).await?;
        act.settled_at = Some(at);
        Ok(act)
    }

    /// The declines a person's enabling journals in its own commit (S4:
    /// enabling the person declines a pending re-link): each pending
    /// `relink_keys` act of `person` moves to `declined`, sealed after the
    /// last of `links`.
    pub(crate) async fn relink_declines_on_enable(
        &self,
        by: &RelinkSealer,
        person: &Name,
        links: &mut Links,
    ) -> Result<(), AppError> {
        for mut act in self.relink_pending_of(by.tenant_id, person).await? {
            act.state = AdminActState::Declined;
            act.settled_by_key_id = by.key_id;
            let prev = links.last().map(|(e, _)| e.clone());
            let event = self.seal(
                prev.as_ref(),
                by.tenant_id,
                event_types::ADMIN_ACT,
                &by.principal,
                by.key_id,
                act_payload(&act),
            )?;
            links.push((event, MetadataFold::AdminAct(Box::new(act))));
        }
        Ok(())
    }

    /// The undo a reversed disable of an admin person journals in its
    /// settlement's commit (S11): each linked key the `relink_keys` act
    /// taken with `disable` passed returns to the restored person, its pause
    /// lifted where it was never rotated and set again where it was; each
    /// issued key's issuer person returns; a revoked key stays revoked; and
    /// the restored person gets the notice for the keys that returned.
    pub(crate) async fn relink_reversal(
        &self,
        by: &RelinkSealer,
        disable: &AdminActRecord,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let tenant_id = by.tenant_id;
        let disable_id = disable.act_id.to_string();
        let acts: Vec<AdminActRecord> = self
            .journal
            .admin_acts(tenant_id, None)
            .await?
            .into_iter()
            .filter(|a| {
                a.act == AdminActKind::RelinkKeys
                    && matches!(a.state, AdminActState::Effective | AdminActState::Confirmed)
                    && a.target.get("disable_act_id").and_then(Value::as_str)
                        == Some(disable_id.as_str())
            })
            .collect();
        for relink in acts {
            let (Some(person), Some(successor)) = (
                name_at(&relink.target, "person"),
                name_at(&relink.target, "successor"),
            ) else {
                continue;
            };
            let (Some(person_root), Some(successor_root)) = (
                self.signup_root(tenant_id, &person).await?,
                self.signup_root(tenant_id, &successor).await?,
            ) else {
                continue;
            };
            let mut returned = Vec::new();
            let ids = |field: &str| -> Vec<Uuid> {
                relink
                    .target
                    .get(field)
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                    .collect()
            };
            let push = |links: &mut Links, event_type: &str, payload: Value, fold| {
                let prev = links.last().map(|(e, _)| e.clone());
                let mut payload = with_act_id(payload, disable.act_id);
                payload["relink_act_id"] = json!(relink.act_id.to_string());
                payload["cause"] = json!("reversal");
                let event = self.seal(
                    prev.as_ref(),
                    tenant_id,
                    event_type,
                    &by.principal,
                    by.key_id,
                    payload,
                )?;
                links.push((event, fold));
                Ok::<(), AppError>(())
            };
            for key_id in ids("linked") {
                let Some(key) = self.journal.key(tenant_id, key_id).await? else {
                    continue;
                };
                // A key the successor revoked stays revoked, and a key that
                // moved on since is not this re-link's to undo.
                if key.revoked_at.is_some()
                    || key.linked_user != Some(successor_root)
                    || key.relinked.as_ref().map(|r| r.act_id) != Some(relink.act_id)
                {
                    continue;
                }
                let paused_by_this = key
                    .suspended
                    .as_ref()
                    .is_some_and(|s| s.cause == SuspensionCause::Relink);
                push(
                    links,
                    event_types::KEY_RELINKED,
                    json!({
                        "key_id": key_id.to_string(),
                        "from_user": successor.as_str(),
                        "to_user": person.as_str(),
                        "paused": !paused_by_this,
                    }),
                    MetadataFold::KeyRelinked {
                        key_id,
                        from_root: successor_root,
                        to_root: person_root,
                        relink: None,
                    },
                )?;
                if paused_by_this {
                    // Never rotated since: its value is the restored
                    // person's own, so the pause lifts.
                    push(
                        links,
                        event_types::KEY_SUSPENSION_LIFTED,
                        json!({
                            "key_id": key_id.to_string(),
                            "cause": SuspensionCause::Relink.as_str(),
                        }),
                        MetadataFold::KeySuspensionLifted { key_id },
                    )?;
                } else if key.suspended.is_none() {
                    // Rotated since: its value is the successor's, so it
                    // pauses until the restored person rotates it.
                    let at = self.clock.now();
                    push(
                        links,
                        event_types::KEY_SUSPENDED,
                        json!({
                            "key_id": key_id.to_string(),
                            "cause": SuspensionCause::Relink.as_str(),
                        }),
                        MetadataFold::KeySuspended {
                            key_id,
                            suspension: KeySuspension {
                                cause: SuspensionCause::Relink,
                                act_id: Some(relink.act_id),
                                at,
                            },
                        },
                    )?;
                }
                returned.push(describe(&key, "linked", !paused_by_this));
            }
            for key_id in ids("issued") {
                let Some(key) = self.journal.key(tenant_id, key_id).await? else {
                    continue;
                };
                if key.revoked_at.is_some()
                    || key.issuer_person.as_ref() != Some(&successor)
                    || key.relinked.as_ref().map(|r| r.act_id) != Some(relink.act_id)
                {
                    continue;
                }
                push(
                    links,
                    event_types::KEY_ISSUER_RELINKED,
                    json!({
                        "key_id": key_id.to_string(),
                        "from_user": successor.as_str(),
                        "to_user": person.as_str(),
                    }),
                    MetadataFold::KeyIssuerRelinked {
                        key_id,
                        from: successor.clone(),
                        to: person.clone(),
                        relink: None,
                    },
                )?;
                returned.push(describe(&key, "issued", false));
            }
            let moved: BTreeSet<Uuid> = returned
                .iter()
                .filter_map(|k| k.get("key_id").and_then(Value::as_str))
                .filter_map(|s| Uuid::parse_str(s).ok())
                .collect();
            if let Some(prev) = links.last().map(|(e, _)| e.clone()) {
                let declines = self.rotation_declines(by, &moved, &prev).await?;
                links.extend(declines);
            }
            if !returned.is_empty()
                && let Some(prev) = links.last().map(|(e, _)| e.clone())
            {
                links.push(self.notice_link(
                    &prev,
                    Some(relink.act_id),
                    super::notices::NoticeSpec {
                        kind: NoticeKind::RelinkedKeys,
                        recipients: std::iter::once(person.clone()).collect(),
                        detail: json!({
                            "person": successor.as_str(),
                            "successor": person.as_str(),
                            "reversal": true,
                            "keys": returned,
                            "kept": [],
                        }),
                    },
                )?);
            }
        }
        Ok(())
    }

    /// `POST /v2/web/notices/{notice}/keys/{key}/keep` (S8): the successor
    /// keeps a key a `relinked_keys` notice names that is not paused,
    /// journalled as `notice.key_kept`. A paused key is never kept: it is
    /// rotated or revoked (`keep_is_not_offered_for_a_paused_key`).
    ///
    /// # Errors
    /// A notice that is not the caller's, a key it does not name, a paused
    /// or revoked key, the caller's authentication, and the store's.
    pub async fn keep_relinked_key(
        &self,
        bearer: impl Into<Bearer<'_>>,
        notice_id: Uuid,
        key_id: Uuid,
    ) -> Result<(), AppError> {
        let caller = self
            .key_act_caller(bearer.into(), "keep_relinked_key")
            .await?
            .key;
        let tenant_id = caller.tenant_id;
        let person = self
            .counted_person_of(&caller)
            .await?
            .ok_or(AppError::NotFound)?;
        let prev = self.head_event(tenant_id).await?;
        let notice = self
            .journal
            .notices(tenant_id, &person, false)
            .await?
            .into_iter()
            .find(|n| n.notice_id == notice_id && n.kind == NoticeKind::RelinkedKeys)
            .ok_or(AppError::NotFound)?;
        let named = notice
            .detail
            .get("keys")
            .and_then(Value::as_array)
            .is_some_and(|keys| {
                keys.iter()
                    .any(|k| k.get("key_id").and_then(Value::as_str) == Some(&key_id.to_string()))
            });
        if !named {
            return Err(AppError::NotFound);
        }
        let key = self
            .journal
            .key(tenant_id, key_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if key.revoked_at.is_some() || key.suspended.is_some() {
            return Err(AppError::KeyLinkRefused {
                reason: "paused_or_revoked",
            });
        }
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::NOTICE_KEY_KEPT,
            &caller.principal,
            Some(caller.key_id),
            json!({
                "notice_id": notice_id.to_string(),
                "key_id": key_id.to_string(),
                "kept_by": person.as_str(),
            }),
        )?;
        self.commit(
            event,
            MetadataFold::NoticeKeyKept { notice_id, key_id },
            None,
        )
        .await?;
        Ok(())
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// Whether `key` is a user key issued through a re-linked key before
    /// the re-link, which counts as no person (S1(c)): walking `issued_by`
    /// while a key is a user key, the first issuer that carries a re-link
    /// in force decides, by comparing the seq of the issuance below it with
    /// the re-link's.
    pub(crate) async fn relink_uncounted(&self, key: &KeyRecord) -> Result<bool, AppError> {
        let mut below = key.clone();
        for _ in 0..super::COUNTED_PERSON_DEPTH {
            if below.session_user.is_some() || below.user.is_none() {
                return Ok(false);
            }
            let Some(issuer) = below.issued_by else {
                return Ok(false);
            };
            let Some(next) = self.journal.key(below.tenant_id, issuer).await? else {
                return Ok(false);
            };
            if next.linked_user.is_some() && in_relink_window(&next, below.issued_seq) {
                return Ok(true);
            }
            if next.linked_user.is_some()
                && let Some(relink) = &next.relinked
            {
                return Ok(below.issued_seq < relink.seq);
            }
            below = next;
        }
        Ok(false)
    }

    /// What a pending act naming `key` records of the key's person when it
    /// begins, `target.key_person` (S7): its linked person, its issuer
    /// person, and the seqs of the re-link in force and of the window a
    /// reversal kept, so any re-link, re-link back or reversal since moves
    /// it (the fix lane's reading F1, relink-1 and relink-2).
    pub(crate) async fn key_person_snapshot(&self, key: &KeyRecord) -> Result<Value, AppError> {
        let linked = match key.linked_user {
            Some(root) => self
                .journal
                .workspace(key.tenant_id, root)
                .await?
                .filter(|w| w.user_root)
                .map(|w| w.name.as_str().to_owned()),
            None => None,
        };
        Ok(json!({
            "linked": linked,
            "linked_root": key.linked_user.map(|r| r.to_string()),
            "issuer": key.issuer_person.as_ref().map(Name::as_str),
            "relinked_seq": key.relinked.as_ref().map(|r| r.seq),
            "window_until": key.relink_window.map(|(_, until)| until),
        }))
    }

    /// Whether the key `act` names has had its linked person or issuer
    /// person moved since the act began (S7), read after the chain head by
    /// its caller: the key's person now differs from `target.key_person`,
    /// by a re-link, a re-link back or a reversal. Its confirmation then
    /// reads a person no one reviewed, and is refused `changed_since`. An
    /// act begun before this build recorded nothing; it is refused where
    /// the key carries a re-link or a reversed one at all, the
    /// conservative side.
    pub(crate) async fn key_person_moved_since(
        &self,
        tenant_id: Uuid,
        act: &AdminActRecord,
    ) -> Result<bool, AppError> {
        let Some(key_id) = act
            .target
            .get("key_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            return Ok(false);
        };
        let Some(key) = self.journal.key(tenant_id, key_id).await? else {
            return Ok(false);
        };
        match act.target.get("key_person") {
            Some(recorded) => Ok(&self.key_person_snapshot(&key).await? != recorded),
            None => Ok(key.relinked.is_some() || key.relink_window.is_some()),
        }
    }

    /// Whether a `relinked_keys` notice still asks something of its
    /// recipient (S8): a key it names that is paused and live, or live, not
    /// paused and not kept.
    pub(crate) async fn relinked_notice_open(
        &self,
        tenant_id: Uuid,
        detail: &Value,
    ) -> Result<bool, AppError> {
        // The ask to accept stays while its act waits (S8).
        if detail.get("pending") == Some(&Value::Bool(true)) {
            let now = self.clock.now();
            let Some(act_id) = detail
                .get("act_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                return Ok(false);
            };
            return Ok(self
                .journal
                .admin_act(tenant_id, act_id)
                .await?
                .is_some_and(|a| a.state_at(&now) == AdminActState::PendingConfirmation));
        }
        let kept: BTreeSet<&str> = detail
            .get("kept")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for listed in detail
            .get("keys")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let Some(key_id) = listed
                .get("key_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            let Some(key) = self.journal.key(tenant_id, key_id).await? else {
                continue;
            };
            if key.revoked_at.is_some() {
                continue;
            }
            let paused = key
                .suspended
                .as_ref()
                .is_some_and(|s| s.cause == SuspensionCause::Relink);
            // A key the notice named paused is settled once rotated; one it
            // named working, once kept.
            let named_paused = listed.get("paused") == Some(&Value::Bool(true));
            let settled = if named_paused {
                !paused
            } else {
                kept.contains(key_id.to_string().as_str())
            };
            if !settled {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// A key never settles a proposal it made, whatever person it counts as
/// now (S7): a re-linked key's settlement of its own proposal is refused
/// `own_proposal`. Every other key keeps the refusals its act had.
pub(crate) fn refuse_own_proposal(key: &KeyRecord, proposer_key_id: Uuid) -> Result<(), AppError> {
    if key.key_id == proposer_key_id && key.relinked.is_some() {
        return Err(AppError::Relink(RelinkRefusal::OwnProposal));
    }
    Ok(())
}

/// A key as the successor's notice names it (S8).
fn describe(key: &KeyRecord, kind: &str, paused: bool) -> Value {
    json!({
        "key_id": key.key_id.to_string(),
        "name": key.name.as_ref().map(Name::as_str),
        "role": key.role.as_str(),
        "used_by": key.used_by.as_str(),
        "binding": key.binding.to_json(),
        "kind": kind,
        "paused": paused,
    })
}

/// What a disable or a standalone act answers of a re-link (S9).
pub(crate) fn summary_of(
    act: &AdminActRecord,
    covered: &Covered,
) -> Result<RelinkSummary, AppError> {
    Ok(RelinkSummary {
        act_id: act.act_id,
        state: act.state,
        successor: name_at(&act.target, "successor").ok_or_else(|| {
            AppError::StoredResponse(format!("relink {} names no successor", act.act_id))
        })?,
        linked: covered.linked.len(),
        issued: covered.issued.len(),
        uncounted: covered.uncounted.len(),
    })
}

/// Whether `act` is a re-link whose admin step is taken: confirmed by a
/// second admin person, or taken under `sole_admin` (S4), so no admin
/// person is asked to confirm it.
pub(crate) fn relink_admin_step_taken(act: &AdminActRecord) -> bool {
    act.act == AdminActKind::RelinkKeys
        && (act.sole_admin
            || act
                .effect
                .get("confirmations")
                .and_then(|c| c.get("admin"))
                .is_some_and(|a| a.as_str().is_some()))
}

/// Whether a user key issued at `issued_seq` through `issuer` was issued
/// while a re-link a reversal later undid held `issuer` (S11): it counts as
/// no person, since the successor holds its value (the fix lane's reading
/// F2, relink-3).
pub(crate) fn in_relink_window(issuer: &KeyRecord, issued_seq: u64) -> bool {
    issuer
        .relink_window
        .is_some_and(|(from, until)| issued_seq >= from && issued_seq < until)
}
