//! The admin act (ADR-0097 d1, d2, d3, d5, d9, d10, d11, d23): every act an
//! admin key takes outside content review journals one `admin.act` envelope
//! in the commit of its effect, first in the chain, and the effect's own
//! events name its `act_id`. The act decides its class. Narrowing and
//! neutral acts take effect at once; a widening act takes effect at once
//! only in a tenant that never had two live admin persons, marked
//! `sole_admin` (d10), and otherwise waits, `pending_confirmation`, until a
//! second admin person who counts confirms it (d5, d11). Confirming applies
//! the effect the act recorded, in the confirmation's own commit; declining
//! or expiry is final (d23).

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::access::{Covers, Grant};
use oml_domain::admin_act::{AdminActClass, AdminActKind, AdminActState, counts_for_act};
use oml_domain::{EventTime, Role, Sha256Hash, SignedEnvelope, event_types};

use super::{App, code_issued_payload, commit_request, require_role};
use crate::ports::{Clock, CommitReceipt, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{AdminActRecord, AdminActRefusal, AppError, Bearer, ConnectCode, KeyRecord};

/// An admin act sealed and not yet committed: its envelope, first in the
/// chain of its effect, and its record.
pub(crate) struct BegunAct {
    pub event: SignedEnvelope,
    pub record: AdminActRecord,
}

impl BegunAct {
    pub(crate) fn act_id(&self) -> Uuid {
        self.record.act_id
    }

    /// Whether the act waits on a second admin person (ADR-0097 d5).
    pub(crate) fn pending(&self) -> bool {
        self.record.state == AdminActState::PendingConfirmation
    }

    /// The envelope and its fold, the chain's first link.
    pub(crate) fn link(&self) -> (SignedEnvelope, MetadataFold) {
        (
            self.event.clone(),
            MetadataFold::AdminAct(Box::new(self.record.clone())),
        )
    }
}

/// What a decline's undo names: the declining admin key, its act, its
/// person and its reason.
struct Undo<'a> {
    admin: &'a KeyRecord,
    decline_id: Uuid,
    actor_person: Option<String>,
    reason: Option<&'a str>,
}

/// `payload` naming the admin act that caused it (ADR-0097 d2: the effect's
/// own event names the `act_id`).
pub(crate) fn with_act_id(mut payload: Value, act_id: Uuid) -> Value {
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("act_id".to_owned(), json!(act_id.to_string()));
    }
    payload
}

/// `payload` naming `act`'s id where there is one.
pub(crate) fn named(payload: Value, act: Option<&BegunAct>) -> Value {
    match act {
        Some(act) => with_act_id(payload, act.act_id()),
        None => payload,
    }
}

/// A grant as a pending act's effect holds it (ADR-0097 d23).
pub(crate) fn grant_json(grant: &Grant) -> Value {
    json!({
        "grant_id": grant.grant_id.to_string(),
        "node": grant.node.to_string(),
        "role": grant.role.as_str(),
        "deny": grant.deny.iter().map(Uuid::to_string).collect::<Vec<_>>(),
        "covers": grant.covers.as_str(),
        "create": grant.create,
    })
}

fn grant_from_json(value: &Value) -> Result<Grant, AppError> {
    let bad = || AppError::StoredResponse(format!("admin act effect grant {value}"));
    let id = |field: &str| -> Result<Uuid, AppError> {
        value
            .get(field)
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(bad)
    };
    let role = value.get("role").and_then(Value::as_str).ok_or_else(bad)?;
    let role = [Role::Reader, Role::Submitter, Role::Reviewer]
        .into_iter()
        .find(|r| r.as_str() == role)
        .ok_or_else(bad)?;
    let deny = value
        .get("deny")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
        .iter()
        .map(|d| {
            d.as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(bad)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let covers = value
        .get("covers")
        .and_then(Value::as_str)
        .and_then(Covers::parse)
        .ok_or_else(bad)?;
    Ok(Grant {
        grant_id: id("grant_id")?,
        node: id("node")?,
        role,
        deny,
        covers,
        // An effect recorded before the flag holds none (ADR-0097 d31).
        create: value
            .get("create")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// The limits a `raise_limits` act holds, member by member: `None` for a
/// member the change did not send, `Some(None)` for one it cleared.
struct SentLimits {
    expiry: Option<Option<EventTime>>,
    requests_per_minute: Option<Option<u32>>,
}

/// The members of `value`, a `change` or `before` object (review finding
/// core-7).
fn limits_of(value: Option<&Value>) -> Result<SentLimits, AppError> {
    let bad = |e: String| AppError::StoredResponse(format!("admin act limits: {e}"));
    let Some(value) = value else {
        return Ok(SentLimits {
            expiry: None,
            requests_per_minute: None,
        });
    };
    let expiry = match value.get("expiry") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(
            EventTime::parse(v.as_str().ok_or_else(|| bad(v.to_string()))?)
                .map_err(|e| bad(e.to_string()))?,
        )),
    };
    let requests_per_minute = match value.get("requests_per_minute") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| bad(v.to_string()))?,
        )),
    };
    Ok(SentLimits {
        expiry,
        requests_per_minute,
    })
}

/// The change a `raise_limits` act's effect sent.
fn limits_change(effect: &Value) -> Result<SentLimits, AppError> {
    limits_of(effect.get("change"))
}

/// An admin person as a confirmation judges them (ADR-0097 d11).
pub(crate) struct ConfirmerView {
    pub(crate) person: oml_domain::name::Name,
    /// When their admin flag was accepted, in microseconds.
    pub(crate) since: i64,
}

/// Whether `act` is one the admin person of `view` may confirm or review
/// at `now` (ADR-0097 d2, d11): never their own; a pending act at least
/// seven days younger than their flag; and an unsettled time box younger
/// than their flag by seven days (d13). A widening act a `sole_admin`
/// tenant took at once is not among them: it stays in the acts list, where
/// a decline still undoes it, and is left out of "Admin acts to confirm"
/// and the To do count (D30, decided by the operator, 2026-11-28; review
/// finding surface-2). The one predicate the To do count and the acts
/// list read, so the two agree.
pub(crate) fn to_confirm(view: &ConfirmerView, act: &AdminActRecord, now: &EventTime) -> bool {
    use oml_domain::admin_act::{AdminActKind, AdminActState, counts_for_act};
    if act.actor_person.as_ref() == Some(&view.person) {
        return false;
    }
    // An act reaching an in-progress subtree that a second admin person
    // already confirmed waits on its reviewer person alone, whom
    // [`App::waits_on_admin_as_reviewer`] finds; one the person confirmed as its
    // reviewer person waits on another admin person (ADR-0097 d5;
    // amendment of 2026-12-03, answer 33; the note of 2026-12-04).
    let confirmed_as = |role: &str| {
        act.effect
            .get("confirmations")
            .and_then(|c| c.get(role))
            .filter(|a| !a.is_null())
    };
    if confirmed_as("admin").is_some()
        || confirmed_as("reviewer").and_then(Value::as_str) == Some(view.person.as_str())
    {
        return false;
    }
    // A re-link waits on a second admin person other than its successor,
    // and under `sole_admin` on its successor alone (S4).
    if act.act == AdminActKind::RelinkKeys
        && (super::relink::relink_admin_step_taken(act)
            || act.target.get("successor").and_then(Value::as_str) == Some(view.person.as_str()))
    {
        return false;
    }
    match act.state_at(now) {
        AdminActState::PendingConfirmation => counts_for_act(view.since, act.at.unix_micros()),
        // A time box counts for a person whose flag is seven days older
        // than the box (ADR-0097 d11, d13); a `sole_admin` act never (D30).
        AdminActState::Effective => {
            act.timebox()
                && counts_for_act(view.since, now.unix_micros())
                && counts_for_act(view.since, act.at.unix_micros())
        }
        _ => false,
    }
}

/// Whether `key` is one a person uses themselves: `used_by: person`, in
/// no crew and with no profile. Only such a key confirms an act as its
/// reviewer person (answer 33; the note of 2026-12-04, N15).
fn own_key_of_a_person(key: &KeyRecord) -> bool {
    key.used_by == oml_domain::UsedBy::Person && key.crew_id.is_none() && key.profile.is_none()
}

/// The in-progress nodes an act's target names (ADR-0097 d5; amendment of
/// 2026-12-03, answer 33).
pub(crate) fn in_progress_of(act: &AdminActRecord) -> Vec<Uuid> {
    act.target
        .get("in_progress")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .collect()
}

/// The `admin.act` payload of `record` (ADR-0097 d2).
pub(crate) fn act_payload(record: &AdminActRecord) -> Value {
    let mut payload = json!({
        "act_id": record.act_id.to_string(),
        "act": record.act.as_str(),
        "class": record.class().as_str(),
        "target": record.target,
        "reason": record.reason,
        "actor_person": record.actor_person.as_ref().map(|p| p.as_str()),
        "state": record.state.as_str(),
        "confirmed_by_person": record.confirmed_by_person.as_ref().map(|p| p.as_str()),
        "confirm_reason": record.confirm_reason,
        "sole_admin": record.sole_admin,
        "cause": record.cause.map(oml_domain::admin_act::AdminActCause::as_str),
    });
    // A settlement journals its outcome (the fix lane's reading F10).
    if let Some(outcome) = record
        .effect
        .get("outcome")
        .filter(|_| record.state == oml_domain::admin_act::AdminActState::Settled)
    {
        payload["outcome"] = outcome.clone();
    }
    payload
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// Opens an admin act by `admin`, sealed on `prev`: its class is the
    /// act's (d2), its actor the person the key counts as, and its state
    /// `effective` for every act but widening, which is `effective`, marked
    /// `sole_admin`, only in a tenant that never had two live admin persons
    /// while no act against an admin is open, and `pending_confirmation`
    /// otherwise (d5, d10). The reason is scanned as a verdict's is and
    /// required for widening, consent and acts against an admin, except a
    /// widening act taken at once under `sole_admin` (d26). `effect` is what
    /// a confirmation applies (d23).
    pub(crate) async fn begin_admin_act(
        &self,
        admin: &KeyRecord,
        act: AdminActKind,
        target: Value,
        reason: Option<&str>,
        effect: Value,
        prev: Option<&SignedEnvelope>,
    ) -> Result<BegunAct, AppError> {
        self.begin_admin_act_boxed(admin, act, target, reason, effect, prev, false)
            .await
    }

    /// [`Self::begin_admin_act`], and with `timebox` a widening act taken at
    /// once in any tenant, for at most a day, which a second admin person
    /// settles afterwards (ADR-0097 d13); its caller has checked the box.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin_admin_act_boxed(
        &self,
        admin: &KeyRecord,
        act: AdminActKind,
        target: Value,
        reason: Option<&str>,
        effect: Value,
        prev: Option<&SignedEnvelope>,
        timebox: bool,
    ) -> Result<BegunAct, AppError> {
        // An empty or whitespace reason is no reason, on every act, as the
        // confirmation reads one (ADR-0097 d26; review finding surface-3).
        let reason = reason.map(str::trim).filter(|r| !r.is_empty());
        let tenant_id = admin.tenant_id;
        let actor_person = self.counted_person_of(admin).await?;
        // The class the act holds: a re-link's reads its successor against
        // its actor (amendment of 2026-12-05, S4).
        let class = act.class_for(
            target.get("successor").and_then(Value::as_str),
            actor_person.as_ref().map(oml_domain::name::Name::as_str),
        );
        // Widening, and an erase's shred, wait on a second admin person
        // outside `sole_admin` (d4, d5, d10); a time box takes effect at
        // once and is settled afterwards (d13).
        let (state, sole_admin) = if matches!(class, AdminActClass::Widening | AdminActClass::Erase)
        {
            let standing = self.journal.admin_standing(tenant_id).await?;
            if standing.sole_admin && !self.act_against_admin_open(tenant_id).await? {
                (AdminActState::Effective, true)
            } else if timebox {
                (AdminActState::Effective, false)
            } else {
                (AdminActState::PendingConfirmation, false)
            }
        } else {
            (AdminActState::Effective, false)
        };
        // A re-link to another person still waits on that person's
        // acceptance under `sole_admin`, its admin step marked as taken
        // (S4: d7 holds under `sole_admin`).
        let state = if act == AdminActKind::RelinkKeys && class == AdminActClass::Widening {
            AdminActState::PendingConfirmation
        } else {
            state
        };
        if reason.is_none() && act.requires_reason() && !sole_admin {
            return Err(AppError::AdminActReasonRequired);
        }
        // A widening act naming a key records the key's person, which its
        // confirmation reads again (S7; the fix lane's reading F1).
        let mut target = target;
        if class == AdminActClass::Widening
            && act != AdminActKind::RelinkKeys
            && let Some(key_id) = target
                .get("key_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            && let Some(key) = self.journal.key(tenant_id, key_id).await?
        {
            target["key_person"] = self.key_person_snapshot(&key).await?;
        }
        // During a freeze both parties lose widening and the initiator acts
        // against an admin (ADR-0097 d8).
        self.check_freeze(
            tenant_id,
            self.counted_person_of(admin).await?.as_ref(),
            act,
        )
        .await?;
        if let Some(reason) = reason {
            self.scan_veto_only(tenant_id, "reason", reason)?;
        }
        let mut record = AdminActRecord {
            act_id: self.ids.new_id(),
            act,
            target,
            reason: reason.map(str::to_owned),
            actor_key_id: Some(admin.key_id),
            actor_person,
            state,
            confirmed_by_person: None,
            settled_by_key_id: None,
            confirm_reason: None,
            sole_admin,
            cause: None,
            at: self.clock.now(),
            settled_at: None,
            // A widening act keeps what it applies, pending or taken at once
            // under `sole_admin`, so a confirmation applies it and a decline
            // undoes it (d10, d23; the operator's decision of 2026-11-27).
            // An act against an admin keeps the entry it found, which a
            // contest or a reversal restores (d8).
            effect: if matches!(
                class,
                AdminActClass::Widening | AdminActClass::AgainstAdmin | AdminActClass::Erase
            ) {
                effect
            } else {
                json!({})
            },
        };
        let event = self.seal(
            prev,
            tenant_id,
            event_types::ADMIN_ACT,
            &admin.principal,
            Some(admin.key_id),
            act_payload(&record),
        )?;
        record.at = event.envelope.at.clone();
        Ok(BegunAct { event, record })
    }

    /// The admin act `caller` takes by an act at once (narrowing, neutral):
    /// `None` for a caller that is no admin key, or that is a person's own
    /// session acting as the person (ADR-0097 d1: persons' own acts are not
    /// admin acts). A `<user>-admin` session key is an admin key.
    pub(crate) async fn admin_act_of(
        &self,
        caller: &KeyRecord,
        act: AdminActKind,
        target: Value,
        reason: Option<&str>,
        prev: Option<&SignedEnvelope>,
    ) -> Result<Option<BegunAct>, AppError> {
        if caller.role != Role::Admin {
            return Ok(None);
        }
        Ok(Some(
            self.begin_admin_act(caller, act, target, reason, json!({}), prev)
                .await?,
        ))
    }

    /// One effect event under an admin act of `kind` taken at once, in one
    /// chain led by the act's envelope, the effect naming its `act_id`; with
    /// no admin act where `caller` is no admin key (ADR-0097 d2). For the
    /// acts whose class is narrowing or neutral: crews, a workspace's crew,
    /// a rotation, a rescan, a connection's revocation (d3, d9).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn commit_as_act(
        &self,
        caller: &KeyRecord,
        kind: AdminActKind,
        target: Value,
        reason: Option<&str>,
        event_type: &str,
        payload: Value,
        fold: MetadataFold,
    ) -> Result<crate::ports::CommitReceipt, AppError> {
        let prev = self.head_event(caller.tenant_id).await?;
        let act = self
            .admin_act_of(caller, kind, target, reason, prev.as_ref())
            .await?;
        let event = self.seal(
            act.as_ref().map(|a| &a.event).or(prev.as_ref()),
            caller.tenant_id,
            event_type,
            &caller.principal,
            Some(caller.key_id),
            named(payload, act.as_ref()),
        )?;
        self.commit_with_act(act, vec![(event, fold)]).await
    }

    /// Commits `links`, led by `act`'s envelope where there is one, as one
    /// chain (ADR-0097 d2).
    pub(crate) async fn commit_with_act(
        &self,
        act: Option<BegunAct>,
        links: Vec<(SignedEnvelope, MetadataFold)>,
    ) -> Result<crate::ports::CommitReceipt, AppError> {
        let mut reqs = Vec::with_capacity(links.len() + 2);
        if let Some(act) = &act {
            let (event, fold) = act.link();
            reqs.push(commit_request(event, fold, None));
        }
        reqs.extend(
            links
                .into_iter()
                .map(|(event, fold)| commit_request(event, fold, None)),
        );
        // The notice a loud act writes, in its own commit (ADR-0097 d20),
        // after the effect; the receipt still names the effect's last
        // event, as the callers read it.
        let effect = reqs.last().map(|r| CommitReceipt {
            seq: r.event.envelope.seq,
            hash: r.event.hash,
        });
        let before = reqs.len();
        if let Some(act) = &act {
            self.with_notice(&act.record, &mut reqs).await?;
        }
        let receipt = self.commit_requests(reqs).await?;
        Ok(match effect {
            Some(effect) if before > 0 && effect.seq < receipt.seq => effect,
            _ => receipt,
        })
    }

    /// The in-progress nodes `grants` reach, each once, a grant given by
    /// its node and what it covers: an admin's grant there waits on a
    /// reviewer person of each as well as a second admin person, outside
    /// `sole_admin`, and the act's target names them as `in_progress`
    /// (ADR-0097 d5; amendment of 2026-12-03, answer 33; the note of
    /// 2026-12-04, N16).
    pub(crate) async fn in_progress_nodes(
        &self,
        tenant_id: Uuid,
        grants: &[(Uuid, Covers)],
    ) -> Result<Vec<Uuid>, AppError> {
        let mut found = Vec::new();
        for &(node, covers) in grants {
            for reached in self.in_progress_reached(tenant_id, node, covers).await? {
                if !found.contains(&reached) {
                    found.push(reached);
                }
            }
        }
        Ok(found)
    }

    /// The in-progress nodes `grants` reach, a grant on a workspace the
    /// same act creates read at the nearest node that exists, the created
    /// chain's parent, which has nothing below it yet (answer 33; the note
    /// of 2026-12-04, N16; server-new-4).
    pub(crate) async fn grants_in_progress(
        &self,
        tenant_id: Uuid,
        grants: &[Grant],
        created: &std::collections::HashMap<Uuid, Option<Uuid>>,
    ) -> Result<Vec<Uuid>, AppError> {
        let nodes: Vec<(Uuid, Covers)> = grants
            .iter()
            .map(|g| {
                let mut node = g.node;
                while let Some(Some(parent)) = created.get(&node) {
                    node = *parent;
                }
                (
                    node,
                    if node == g.node {
                        g.covers
                    } else {
                        Covers::Node
                    },
                )
            })
            .collect();
        self.in_progress_nodes(tenant_id, &nodes).await
    }

    /// The in-progress nodes the grants an act adds reach now, read from
    /// its effect as [`Self::grants_in_progress`] reads them at the act
    /// (the note of 2026-12-04, N17).
    async fn act_in_progress_now(
        &self,
        tenant_id: Uuid,
        act: &AdminActRecord,
    ) -> Result<Vec<Uuid>, AppError> {
        let list = |field: &str| {
            act.effect
                .get(field)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let grants = list("grants")
            .iter()
            .map(grant_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let id = |w: &Value, field: &str| {
            w.get(field)
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
        };
        let created = list("workspaces")
            .iter()
            .filter_map(|w| id(w, "workspace_id").map(|c| (c, id(w, "parent_id"))))
            .collect();
        self.grants_in_progress(tenant_id, &grants, &created).await
    }

    /// The in-progress nodes one grant on `node` covering `covers` reaches:
    /// the node when it lies inside an in-progress subtree, and under a
    /// subtree grant each in-progress root below it. The one reach rule the
    /// in-progress confirmation and d13's time-box check read (answer 33,
    /// d13; the note of 2026-12-04, N16).
    pub(crate) async fn in_progress_reached(
        &self,
        tenant_id: Uuid,
        node: Uuid,
        covers: Covers,
    ) -> Result<Vec<Uuid>, AppError> {
        let own = self.in_progress_root(tenant_id, node).await?;
        let mut out = Vec::new();
        if own.is_some() {
            out.push(node);
        }
        if covers == Covers::Subtree {
            for root in self
                .subtree_roots(tenant_id, node)
                .await?
                .into_values()
                .flatten()
            {
                if Some(root) != own && !out.contains(&root) {
                    out.push(root);
                }
            }
        }
        Ok(out)
    }

    /// Whether `person` may confirm an act reaching `nodes` as its reviewer
    /// person: on each, a live key of theirs that counts as them holds
    /// reviewer effective access, on the node or an ancestor, and they are
    /// not disabled (ADR-0097 d5; amendment of 2026-12-03, answer 33).
    pub(crate) async fn reviews_every(
        &self,
        tenant_id: Uuid,
        person: &oml_domain::name::Name,
        nodes: &[Uuid],
    ) -> Result<bool, AppError> {
        if nodes.is_empty() || self.journal.person_disabled(tenant_id, person).await? {
            return Ok(false);
        }
        Ok(self
            .person_reviewer_nodes(tenant_id, person, nodes)
            .await?
            .len()
            == nodes.len())
    }

    /// The pending acts that wait on `caller`'s person as the reviewer
    /// person of the in-progress subtree they reach (ADR-0097 d5; amendment
    /// of 2026-12-03, answer 33): not taken by them, not confirmed by them
    /// as the admin person, with no reviewer confirmation yet, and every
    /// in-progress node one they review. A key that counts as no person has
    /// none.
    async fn acts_awaiting_reviewer(
        &self,
        caller: &KeyRecord,
        filter: crate::types::AdminActsFilter,
    ) -> Result<Vec<(AdminActRecord, bool)>, AppError> {
        // Only a key the person uses themselves confirms as them, so no
        // other key of theirs is offered the act (the note of 2026-12-04,
        // N15).
        if !own_key_of_a_person(caller) {
            return Ok(Vec::new());
        }
        let Some(person) = self.counted_person_of(caller).await? else {
            return Ok(Vec::new());
        };
        let tenant_id = caller.tenant_id;
        let now = self.clock.now();
        let pending = self
            .journal
            .admin_acts_filtered(
                tenant_id,
                crate::types::AdminActsFilter {
                    state: Some(AdminActState::PendingConfirmation),
                    ..filter
                },
            )
            .await?;
        let mut out = Vec::new();
        for mut act in pending {
            act.state = act.state_at(&now);
            let nodes = in_progress_of(&act);
            let by = |role: &str| {
                act.effect
                    .get("confirmations")
                    .and_then(|c| c.get(role))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            if act.state != AdminActState::PendingConfirmation
                || nodes.is_empty()
                || act.actor_person.as_ref() == Some(&person)
                || by("reviewer").is_some()
                || by("admin").as_deref() == Some(person.as_str())
                || !self.reviews_every(tenant_id, &person, &nodes).await?
            {
                continue;
            }
            out.push((act, true));
        }
        out.sort_by(|(a, _), (b, _)| (a.at.as_str(), a.act_id).cmp(&(b.at.as_str(), b.act_id)));
        Ok(out)
    }

    /// Whether `act` waits on `admin`'s person, the admin person of `view`,
    /// as its reviewer person, a second admin person having confirmed it:
    /// what an admin person who reviews the subtree confirms in that role.
    /// It reads the store only for such an act (answer 33; the note of
    /// 2026-12-04; review finding admin-4).
    pub(crate) async fn waits_on_admin_as_reviewer(
        &self,
        admin: &KeyRecord,
        view: &ConfirmerView,
        act: &AdminActRecord,
        now: &EventTime,
    ) -> Result<bool, AppError> {
        let by = |role: &str| {
            act.effect
                .get("confirmations")
                .and_then(|c| c.get(role))
                .and_then(Value::as_str)
        };
        let nodes = in_progress_of(act);
        if !own_key_of_a_person(admin)
            || act.state_at(now) != AdminActState::PendingConfirmation
            || nodes.is_empty()
            || act.actor_person.as_ref() == Some(&view.person)
            || by("reviewer").is_some()
            || by("admin").is_none_or(|p| p == view.person.as_str())
        {
            return Ok(false);
        }
        self.reviews_every(admin.tenant_id, &view.person, &nodes)
            .await
    }

    /// Whether an act against an admin is open in the tenant: then widening
    /// is confirm-first even with one live admin person (ADR-0097 d10).
    pub(crate) async fn act_against_admin_open(&self, tenant_id: Uuid) -> Result<bool, AppError> {
        for state in [AdminActState::Effective, AdminActState::Contested] {
            if self
                .journal
                .admin_acts(tenant_id, Some(state))
                .await?
                .iter()
                .any(|a| a.act.contestable())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `GET /v2/admin/acts` (ADR-0097 d2, d23): the tenant's admin acts,
    /// oldest first, in `state` when one is named, each with its state at
    /// now, so a pending act past its life reads `expired`. Admin key role
    /// only.
    ///
    /// # Errors
    /// The caller's authentication and role, and the store's.
    pub async fn admin_acts(
        &self,
        bearer: impl Into<Bearer<'_>>,
        state: Option<AdminActState>,
    ) -> Result<Vec<AdminActRecord>, AppError> {
        Ok(self
            .admin_acts_listed(bearer, state)
            .await?
            .into_iter()
            .map(|(act, _)| act)
            .collect())
    }

    /// [`Self::admin_acts`], each act with whether the calling admin person
    /// may confirm or review it, as the To do count judges it
    /// (one predicate for both; ADR-0097 d2, d10, d11).
    ///
    /// # Errors
    /// The caller's authentication and role, and the store's.
    pub async fn admin_acts_listed(
        &self,
        bearer: impl Into<Bearer<'_>>,
        state: Option<AdminActState>,
    ) -> Result<Vec<(AdminActRecord, bool)>, AppError> {
        self.admin_acts_listed_by(
            bearer,
            crate::types::AdminActsFilter {
                state,
                ..Default::default()
            },
            false,
        )
        .await
    }

    /// [`Self::admin_acts_listed`] narrowed by `filter` in the store's read
    /// (ADR-0097 d2; re-review finding client-new-5), and with
    /// `to_confirm_only` only the acts the calling admin person may confirm
    /// or review, read from the two states such an act can be in, pending
    /// and a time box in effect, never the whole list.
    ///
    /// # Errors
    /// The caller's authentication and role, and the store's.
    pub async fn admin_acts_listed_by(
        &self,
        bearer: impl Into<Bearer<'_>>,
        filter: crate::types::AdminActsFilter,
        to_confirm_only: bool,
    ) -> Result<Vec<(AdminActRecord, bool)>, AppError> {
        let admin = self.authenticate_bearer(bearer.into()).await?;
        if admin.key.role != Role::Admin && to_confirm_only {
            return self.acts_awaiting_reviewer(&admin.key, filter).await;
        }
        require_role(&admin, Role::Admin, "admin_acts")?;
        let view = self.confirmer_view(&admin.key).await?;
        let now = self.clock.now();
        let tenant_id = admin.key.tenant_id;
        let wanted = filter.state;
        let reads = if to_confirm_only {
            vec![
                crate::types::AdminActsFilter {
                    state: Some(AdminActState::PendingConfirmation),
                    ..filter.clone()
                },
                crate::types::AdminActsFilter {
                    state: Some(AdminActState::Effective),
                    timebox_only: true,
                    ..filter
                },
            ]
        } else {
            // An expired act is stored pending; it is listed as expired.
            let stored = match wanted {
                Some(AdminActState::Expired) => Some(AdminActState::PendingConfirmation),
                other => other,
            };
            vec![crate::types::AdminActsFilter {
                state: stored,
                ..filter
            }]
        };
        let mut acts = Vec::new();
        for read in reads {
            acts.extend(self.journal.admin_acts_filtered(tenant_id, read).await?);
        }
        acts.sort_by(|a, b| (a.at.as_str(), a.act_id).cmp(&(b.at.as_str(), b.act_id)));
        for act in &mut acts {
            act.state = act.state_at(&now);
        }
        if let Some(wanted) = wanted.filter(|_| !to_confirm_only) {
            acts.retain(|a| a.state == wanted);
        }
        let mut out = Vec::with_capacity(acts.len());
        for act in acts {
            // An admin person who is also the reviewer person of an act a
            // second admin person confirmed confirms it as such (answer 33;
            // the note of 2026-12-04; review finding admin-4).
            let flag = match &view {
                Some(v) => {
                    to_confirm(v, &act, &now)
                        || self
                            .waits_on_admin_as_reviewer(&admin.key, v, &act, &now)
                            .await?
                }
                None => false,
            };
            if flag || !to_confirm_only {
                out.push((act, flag));
            }
        }
        Ok(out)
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: crate::ports::ConnectionStore + crate::ports::WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/admin/acts/{act}/decline` (ADR-0097 d3, d10, d23; the
    /// operator's decision of 2026-11-27): any admin key declines a pending
    /// widening act, which then never takes effect, or one a `sole_admin`
    /// tenant took at once, which the decline undoes in its own commit by
    /// the matching narrowing effect: the key the act issued is revoked, the
    /// grants it added are revoked, the connect code it minted is voided or
    /// the connection it opened revoked, a raised limit is set back to the
    /// limits the act found, and an admin flag is taken off its entry under
    /// the last-admin guard (d25). A pending issuance's key is revoked too.
    /// Declining is itself narrowing, journalled as its own `decline_act`
    /// act before the declined act's envelope. Refused: an act that took
    /// effect and is not widening under `sole_admin` (`not_pending`), one
    /// past its life (`expired`, already final).
    ///
    /// # Errors
    /// The refusals above, an act the tenant does not hold, and the store's.
    pub async fn decline_admin_act(
        &self,
        bearer: impl Into<Bearer<'_>>,
        act_id: Uuid,
        reason: Option<&str>,
    ) -> Result<AdminActRecord, AppError> {
        let admin = self
            .key_act_caller(bearer.into(), "decline_admin_act")
            .await?;
        let tenant_id = admin.key.tenant_id;
        // The chain head before the state the act decides from, so a commit
        // landing between the two fails the chain check (ADR-0097 d2; #539).
        let prev = self.head_event(tenant_id).await?;
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        // The named successor declines a pending re-link from their own
        // session, as they accept it (S9); any other act an admin key.
        let successor_declines = act.act == AdminActKind::RelinkKeys
            && admin.key.credential == crate::types::Credential::Session
            && admin
                .key
                .session_user
                .as_ref()
                .map(oml_domain::name::Name::as_str)
                == act.target.get("successor").and_then(Value::as_str);
        if !successor_declines {
            require_role(&admin, Role::Admin, "decline_admin_act")?;
        }
        let admin = admin.key;
        let undo = match act.state_at(&self.clock.now()) {
            AdminActState::PendingConfirmation => false,
            AdminActState::Expired => return Err(AppError::AdminAct(AdminActRefusal::Expired)),
            AdminActState::Effective
                if (act.sole_admin || act.timebox()) && act.class() == AdminActClass::Widening =>
            {
                true
            }
            _ => return Err(AppError::AdminAct(AdminActRefusal::NotPending)),
        };
        // A `sole_admin` set of `public` is undone by clearing the flag it
        // set, while that set is still the node's (ADR-0098 d6; ADR-0097
        // d10).
        let mut unpublic = None;
        if undo && act.act == AdminActKind::WorkspacePublicSet {
            let node = match act
                .target
                .get("workspace_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                Some(id) => self.journal.workspace(tenant_id, id).await?,
                None => None,
            };
            unpublic = node
                .filter(|n| super::public::revokes_public(&act, n))
                .map(|n| n.workspace_id);
        }
        let decline = self
            .begin_admin_act(
                &admin,
                AdminActKind::DeclineAct,
                json!({ "act_id": act_id.to_string() }),
                reason,
                json!({}),
                prev.as_ref(),
            )
            .await?;
        act.state = AdminActState::Declined;
        act.settled_by_key_id = Some(admin.key_id);
        let event = self.seal(
            Some(&decline.event),
            tenant_id,
            event_types::ADMIN_ACT,
            &admin.principal,
            Some(admin.key_id),
            act_payload(&act),
        )?;
        let at = event.envelope.at.clone();
        let mut links = vec![
            decline.link(),
            (event, MetadataFold::AdminAct(Box::new(act.clone()))),
        ];
        let undo_ctx = Undo {
            admin: &admin,
            decline_id: decline.act_id(),
            actor_person: decline
                .record
                .actor_person
                .as_ref()
                .map(|p| p.as_str().to_owned()),
            reason,
        };
        // A pending issuance's key never authenticated; it is revoked so
        // its value ends with the act (d23). An undo that takes a live,
        // accepted admin flag off is an un-flag, classed as d8 classes one,
        // and noticed as one (core-3).
        let mut standing = None;
        if act.act == AdminActKind::IssueKey || undo {
            self.undo_effect(&undo_ctx, &act, undo, &mut links, &mut standing)
                .await?;
        }
        if let Some(workspace_id) = unpublic {
            let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
            links.push(self.public_set_link(
                &admin,
                &prev,
                workspace_id,
                false,
                decline.act_id(),
                true,
            )?);
        }
        let mut reqs: Vec<_> = links
            .into_iter()
            .map(|(event, fold)| commit_request(event, fold, None))
            .collect();
        if let Some(standing) = &standing {
            self.with_notice(standing, &mut reqs).await?;
        }
        self.commit_requests(reqs).await?;
        act.settled_at = Some(at);
        Ok(act)
    }

    /// The narrowing effect that undoes `act`, sealed after the last of
    /// `links`, each event naming the decline's `act_id` (ADR-0097 d10, the
    /// operator's decision of 2026-11-27). With `took_effect` false only a
    /// pending issuance's key is revoked: nothing else applied. A flag the
    /// person accepted and holds is taken off as an un-flag is (d8, d21):
    /// another admin person's un-flag, against an admin, suspends their
    /// admin keys and is contestable; the decliner's own un-flag revokes
    /// theirs; its act is left in `standing` for the decline's notice.
    async fn undo_effect(
        &self,
        undo: &Undo<'_>,
        act: &AdminActRecord,
        took_effect: bool,
        links: &mut Vec<(SignedEnvelope, MetadataFold)>,
        standing: &mut Option<AdminActRecord>,
    ) -> Result<(), AppError> {
        let admin = undo.admin;
        let tenant_id = admin.tenant_id;
        let effect = &act.effect;
        let uuid_at = |v: &Value, field: &str| {
            v.get(field)
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
        };
        let key_id = uuid_at(effect, "key_id").or_else(|| uuid_at(&act.target, "key_id"));
        let key = match key_id {
            Some(id) => self.journal.key(tenant_id, id).await?,
            None => None,
        };
        let live = key.as_ref().filter(|k| k.revoked_at.is_none());
        match act.act {
            AdminActKind::IssueKey => {
                if let Some(key) = live {
                    let payload = json!({
                        "key_id": key.key_id.to_string(),
                        "revoked_by_key_id": admin.key_id.to_string(),
                        "actor_person": undo.actor_person,
                        "reason": undo.reason,
                        "cause": null,
                    });
                    self.push_undo(undo, links, event_types::KEY_REVOKED, payload, |_| {
                        MetadataFold::KeyRevoked { key_id: key.key_id }
                    })?;
                }
            }
            _ if !took_effect => {}
            // A declined `sole_admin` enable disables the person again
            // (d10; the note of 2026-12-08, E1).
            AdminActKind::EnableUser => {
                self.enable_undo(admin, act, undo.decline_id, links).await?;
            }
            AdminActKind::AddGrant => {
                let Some(key) = live else { return Ok(()) };
                let held = self
                    .journal
                    .key_access(tenant_id, key.key_id)
                    .await?
                    .map(|a| a.grants)
                    .unwrap_or_default();
                for grant in effect
                    .get("grants")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    let grant = grant_from_json(grant)?;
                    if !held.iter().any(|h| h.grant.grant_id == grant.grant_id) {
                        continue;
                    }
                    let grant_id = grant.grant_id;
                    let payload = json!({
                        "key_id": key.key_id.to_string(),
                        "grant_id": grant_id.to_string(),
                        "revoked_by_key_id": admin.key_id.to_string(),
                    });
                    self.push_undo(undo, links, event_types::GRANT_REVOKED, payload, |_| {
                        MetadataFold::GrantRevoked {
                            key_id: key.key_id,
                            grant_id,
                        }
                    })?;
                }
            }
            AdminActKind::RotateHeldKey => {
                // The previous value comes back while the key still holds
                // the act's new hash; otherwise the decline changes no key
                // (amendment of 2026-12-03, answer 32 (a)).
                let Some(key) = live else { return Ok(()) };
                let (Some(new), Some(old)) = (
                    effect.get("key_hash").and_then(Value::as_str),
                    effect.get("previous_hash").and_then(Value::as_str),
                ) else {
                    return Ok(());
                };
                if key.key_hash.as_deref() != Some(new) {
                    return Ok(());
                }
                let old = old.to_owned();
                let payload = json!({
                    "key_id": key.key_id.to_string(),
                    "rotated_by_key_id": admin.key_id.to_string(),
                    "previous_valid_until": null,
                });
                let key_id = key.key_id;
                self.push_undo(undo, links, event_types::KEY_ROTATED, payload, |_| {
                    MetadataFold::KeyRotated {
                        key_id,
                        key_hash: old,
                        previous: None,
                    }
                })?;
                // The departed person's value never works again unpaused: a
                // rotation that lifted a re-link's pause is paused again in
                // the decline's commit (ADR-0097, amendment of 2026-12-05,
                // S5).
                if let Some(relink) = uuid_at(effect, "relink_act_id")
                    && key.suspended.is_none()
                {
                    let at = self.clock.now();
                    let payload = json!({
                        "key_id": key_id.to_string(),
                        "cause": crate::types::SuspensionCause::Relink.as_str(),
                    });
                    self.push_undo(undo, links, event_types::KEY_SUSPENDED, payload, |_| {
                        MetadataFold::KeySuspended {
                            key_id,
                            suspension: crate::types::KeySuspension {
                                cause: crate::types::SuspensionCause::Relink,
                                act_id: Some(relink),
                                at,
                            },
                        }
                    })?;
                }
            }
            AdminActKind::MintConnectCode => {
                let Some(key) = live else { return Ok(()) };
                let Some(code_id) = effect.get("code").and_then(|c| uuid_at(c, "code_id")) else {
                    return Ok(());
                };
                let opened = self
                    .journal
                    .connections(tenant_id, key.key_id)
                    .await?
                    .into_iter()
                    .find(|c| {
                        c.code_id == code_id && c.state == oml_domain::oauth::ConnectionState::Open
                    });
                if let Some(connection) = opened {
                    let connection_id = connection.connection_id;
                    let payload = json!({
                        "connection_id": connection_id.to_string(),
                        "key_id": key.key_id.to_string(),
                        "revoked_by_key_id": admin.key_id.to_string(),
                        "cause": oml_domain::oauth::RevokedCause::Admin.as_str(),
                        "reason_digest": undo.reason.map(|r| oml_domain::sha256_digest_string(r.as_bytes())),
                    });
                    self.push_undo(
                        undo,
                        links,
                        event_types::CONNECTION_REVOKED,
                        payload,
                        |_| MetadataFold::ConnectionRevoked {
                            connection_id,
                            cause: oml_domain::oauth::RevokedCause::Admin,
                        },
                    )?;
                } else if self
                    .journal
                    .connect_codes(tenant_id, key.key_id)
                    .await?
                    .iter()
                    .any(|c| {
                        c.code_id == code_id && c.redeemed_at.is_none() && c.voided_seq.is_none()
                    })
                {
                    let payload = json!({
                        "code_id": code_id.to_string(),
                        "key_id": key.key_id.to_string(),
                        "voided_by_key_id": admin.key_id.to_string(),
                    });
                    self.push_undo(
                        undo,
                        links,
                        event_types::CONNECTION_CODE_VOIDED,
                        payload,
                        |_| MetadataFold::ConnectCodeVoided {
                            key_id: key.key_id,
                            code_id,
                        },
                    )?;
                }
            }
            AdminActKind::RaiseLimits if effect.get("profile").is_some() => {
                // A profile raise taken at once: the profile and overrides set
                // back to the ones the act found, while the account still
                // holds the act's (re-review finding server-new-3).
                let profile = &effect["profile"];
                let change = super::metering::profile_of(&profile["change"]);
                if let Some((root, sent, sent_overrides)) = change {
                    let held = self.journal.account_profile(tenant_id, root).await?;
                    let mut held_overrides =
                        self.journal.user_quota_overrides(tenant_id, root).await?;
                    let mut sent_overrides = sent_overrides;
                    held_overrides.sort_unstable();
                    sent_overrides.sort_unstable();
                    if held == sent && held_overrides == sent_overrides {
                        let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                        links.push(self.profile_link(
                            admin,
                            &prev,
                            &profile["before"],
                            undo.decline_id,
                        )?);
                    }
                }
            }
            AdminActKind::RaiseLimits if effect.get("quota").is_some() => {
                // A quota raise taken at once: the override set back to the
                // one the act found, while the person still holds the act's
                // (review finding core-6).
                let quota = &effect["quota"];
                let root = uuid_at(quota, "user_root");
                let name = quota.get("quota").and_then(Value::as_str);
                let sent = quota.get("limit").and_then(Value::as_u64);
                let back = quota.get("before").and_then(Value::as_u64);
                if let (Some(root), Some(name)) = (root, name) {
                    let held = self
                        .journal
                        .user_quota_overrides(tenant_id, root)
                        .await?
                        .into_iter()
                        .find(|(q, _)| q.as_str() == name)
                        .map(|(_, l)| l);
                    if held == sent {
                        let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                        links.push(self.quota_link(admin, &prev, quota, back, undo.decline_id)?);
                    }
                }
            }
            AdminActKind::RaiseLimits => {
                let Some(key) = live else { return Ok(()) };
                // Only the members the act changed, and only where the key
                // still holds the act's value: a narrowing since stands
                // (ADR-0097 d3; review finding core-7).
                let change = limits_change(effect)?;
                let before = limits_of(effect.get("before"))?;
                let mut expiry = key.expiry.clone();
                let mut requests_per_minute = key.requests_per_minute;
                if let (Some(set), Some(back)) = (&change.expiry, &before.expiry)
                    && &key.expiry == set
                {
                    expiry.clone_from(back);
                }
                if let (Some(set), Some(back)) =
                    (change.requests_per_minute, before.requests_per_minute)
                    && key.requests_per_minute == set
                {
                    requests_per_minute = back;
                }
                if expiry == key.expiry && requests_per_minute == key.requests_per_minute {
                    return Ok(());
                }
                let payload = json!({
                    "key_id": key.key_id.to_string(),
                    "set_by_key_id": admin.key_id.to_string(),
                    "expiry": expiry.as_ref().map(EventTime::as_str),
                    "requests_per_minute": requests_per_minute,
                });
                self.push_undo(undo, links, event_types::KEY_LIMITS_SET, payload, |_| {
                    MetadataFold::KeyLimitsSet {
                        key_id: key.key_id,
                        expiry,
                        requests_per_minute,
                    }
                })?;
            }
            AdminActKind::AcceptFederation => {
                // The field set back off, while the node still accepts.
                let Some(workspace_id) = uuid_at(effect, "workspace_id") else {
                    return Ok(());
                };
                if self
                    .journal
                    .federation_declining(tenant_id, &[workspace_id])
                    .await?
                    .is_empty()
                {
                    let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                    links.push(self.workspace_federation_event(
                        Some(&prev),
                        admin,
                        workspace_id,
                        false,
                        Some(undo.decline_id),
                    )?);
                }
            }
            AdminActKind::WidenFederationPolicy => {
                // Each field the change sent set back to the value the act
                // found, over the policy as it stands now.
                let now = self.journal.federation_policy(tenant_id).await?;
                let change = effect.get("change").cloned().unwrap_or(Value::Null);
                let from = effect.get("from").cloned().unwrap_or(Value::Null);
                let mut back = serde_json::Map::new();
                for field in ["enabled", "default_sources", "max_sources"] {
                    if change.get(field).is_some_and(|v| !v.is_null())
                        && let Some(v) = from.get(field)
                    {
                        back.insert(field.to_owned(), v.clone());
                    }
                }
                let policy = super::federation::apply_change_json(now, &Value::Object(back));
                if policy != now {
                    let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                    links.push(self.policy_event(&prev, admin, policy, now, undo.decline_id)?);
                }
            }
            AdminActKind::WidenExportPolicy | AdminActKind::AllowExport => {
                // Set back to the act's `from` while the act's own value
                // still holds (ADR-0084 I9's note of 2026-12-03).
                let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                if let Some(link) = self
                    .undone_export_effect(admin, act, &prev, undo.decline_id, &self.clock.now())
                    .await?
                {
                    links.push(link);
                }
            }
            AdminActKind::AllowAdmin => {
                let bad = || AppError::StoredResponse(format!("admin act {} entry", act.act_id));
                let text = |field: &str| {
                    effect
                        .get(field)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(bad)
                };
                let email = oml_domain::web::Email::parse(&text("email")?).map_err(|_| bad())?;
                // The entry as it stands now: a flag already off changes
                // nothing; the flag comes off its user as the entry names
                // it today, under the last-admin guard (d25).
                let Some(entry) = self.journal.web_entry_by_email(&email.digest()).await? else {
                    return Ok(());
                };
                if !entry.admin || entry.tenant_id != tenant_id {
                    return Ok(());
                }
                let req = crate::types::WebEmailRequest {
                    email,
                    user: entry.user.clone(),
                    admin: false,
                };
                let kind = self.standing_act(admin, Some(&entry), Some(&req)).await?;
                if let Some((_, _, event_type, fold, payload)) =
                    self.entry_change(admin, &req, true).await?
                {
                    let Some(kind) = kind else {
                        self.push_undo(undo, links, event_type, payload, |_| fold)?;
                        return Ok(());
                    };
                    let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
                    // The flag's acceptance, so a contest restores it
                    // (ADR-0097 d8, d11; #536).
                    let admin_since = self.admin_since_of(tenant_id, &entry.user).await?;
                    let unflag = self
                        .begin_admin_act(
                            admin,
                            kind,
                            json!({ "user": entry.user.as_str(), "admin": false,
                                    "to_user": entry.user.as_str(),
                                    "email_digest": req.email.digest().to_prefixed() }),
                            undo.reason,
                            json!({
                                "before": { "email": req.email.as_str(), "user": entry.user.as_str(),
                                            "admin": true, "disabled": entry.disabled_at.is_some(),
                                            "admin_since": admin_since.as_ref().map(oml_domain::EventTime::as_str) },
                                "after": { "user": entry.user.as_str(), "admin": false },
                            }),
                            Some(&prev),
                        )
                        .await?;
                    let act_id = unflag.act_id();
                    links.push(unflag.link());
                    let event = self.seal(
                        Some(&unflag.event),
                        tenant_id,
                        event_type,
                        &admin.principal,
                        Some(admin.key_id),
                        with_act_id(payload, act_id),
                    )?;
                    links.push((event.clone(), fold));
                    links.extend(
                        self.standing_links(admin, act_id, kind, &entry.user, &event)
                            .await?,
                    );
                    *standing = Some(unflag.record);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Seals `payload` as `event_type` after the last of `links`, naming the
    /// decline's `act_id`, and pushes it with its fold.
    fn push_undo(
        &self,
        undo: &Undo<'_>,
        links: &mut Vec<(SignedEnvelope, MetadataFold)>,
        event_type: &str,
        payload: Value,
        fold: impl FnOnce(&SignedEnvelope) -> MetadataFold,
    ) -> Result<(), AppError> {
        let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
        let event = self.seal(
            Some(&prev),
            undo.admin.tenant_id,
            event_type,
            &undo.admin.principal,
            Some(undo.admin.key_id),
            with_act_id(payload, undo.decline_id),
        )?;
        let fold = fold(&event);
        links.push((event, fold));
        Ok(())
    }

    /// `POST /v2/admin/acts/{act}/confirm` (ADR-0097 d5, d11, d23): a
    /// second admin person confirms a pending widening act, and its effect
    /// applies in this commit: a key's grants and connect code, a grant, a
    /// raised limit. Refused, journalling nothing: an act that waits on no
    /// one (`not_pending`), one past its life (`expired`; a late confirm
    /// never revives it), a key that counts as the act's own person
    /// (`own_act`), one that counts as no live admin person
    /// (`not_admin_person`), and an admin person whose flag was accepted
    /// less than seven days before the act (`too_new`), and an act adding
    /// grants whose in-progress reach moved since it was taken
    /// (`changed_since`; the note of 2026-12-04, N17).
    ///
    /// # Errors
    /// The refusals above, an act the tenant does not hold, and the store's.
    pub async fn confirm_admin_act(
        &self,
        bearer: impl Into<Bearer<'_>>,
        act_id: Uuid,
        reason: Option<&str>,
    ) -> Result<AdminActRecord, AppError> {
        let bearer = bearer.into();
        // An OAuth connection's access token is no key a person uses
        // themselves (the note of 2026-12-04, N15).
        let via_connection = matches!(bearer, Bearer::Connection(_));
        let caller = self.approval_caller(bearer, "confirm_admin_act").await?;
        let admin = caller.key.clone();
        let tenant_id = admin.tenant_id;
        // A confirmation requires a reason, stored with the act (ADR-0097
        // d26; amendment of 2026-11-27, answer 18).
        let reason = reason
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .ok_or(AppError::AdminActReasonRequired)?;
        self.scan_veto_only(tenant_id, "reason", reason)?;
        // The chain head before the state the act decides from, so a commit
        // landing between the two fails the chain check (ADR-0097 d2; #539).
        let prev = self.head_event(tenant_id).await?;
        let mut act = self
            .journal
            .admin_act(tenant_id, act_id)
            .await?
            .ok_or(AppError::NotFound)?;
        // A time box took effect at once; its confirmation settles it and
        // applies nothing more (ADR-0097 d13).
        let settles_box = match act.state_at(&self.clock.now()) {
            AdminActState::PendingConfirmation => false,
            AdminActState::Effective if act.timebox() => true,
            AdminActState::Expired => return Err(AppError::AdminAct(AdminActRefusal::Expired)),
            _ => return Err(AppError::AdminAct(AdminActRefusal::NotPending)),
        };
        // An act reaching an in-progress subtree waits on a reviewer person
        // of it as well as a second admin person, in either order (ADR-0097
        // d5; amendment of 2026-12-03, answer 33).
        let in_progress = if settles_box {
            Vec::new()
        } else {
            in_progress_of(&act)
        };
        if in_progress.is_empty() {
            require_role(&caller, Role::Admin, "confirm_admin_act")?;
        }
        let Some(person) = self.counted_person_of(&admin).await? else {
            return Err(AppError::AdminAct(AdminActRefusal::NotAdminPerson));
        };
        if act.actor_person.as_ref() == Some(&person) {
            return Err(AppError::AdminAct(AdminActRefusal::OwnAct));
        }
        // A re-link's admin step, kept until its successor accepts (S4).
        if act.act == AdminActKind::RelinkKeys {
            return self
                .confirm_relink(&admin, act, &person, reason, prev.as_ref())
                .await;
        }
        // A pending act naming a key whose person moved since is refused, as
        // a rotation's is (S7).
        if !settles_box && self.key_person_moved_since(tenant_id, &act).await? {
            return Err(AppError::Relink(crate::types::RelinkRefusal::ChangedSince(
                crate::types::RelinkChange::KeyPerson,
            )));
        }
        // The confirmation applies the reach the act showed: the in-progress
        // subtrees its grants reach are read again after the chain head, and
        // a set that moved since is refused (the note of 2026-12-04, N17).
        if !settles_box && matches!(act.act, AdminActKind::IssueKey | AdminActKind::AddGrant) {
            let now: std::collections::BTreeSet<Uuid> = self
                .act_in_progress_now(tenant_id, &act)
                .await?
                .into_iter()
                .collect();
            if now != in_progress.iter().copied().collect() {
                return Err(AppError::AdminAct(AdminActRefusal::ChangedSince));
            }
        }
        let mut confirmations = act
            .effect
            .get("confirmations")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let done = |role: &str| {
            confirmations
                .get(role)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let (admin_done, reviewer_done) = (done("admin"), done("reviewer"));
        let as_reviewer = !in_progress.is_empty()
            && !(admin.role == Role::Admin
                && admin_done.is_none()
                && reviewer_done.as_deref() != Some(person.as_str()));
        if as_reviewer {
            // Only a key the reviewer person uses themselves confirms as
            // them: `used_by: person`, in no crew, with no profile, never
            // over a connection, so the key a widened grant reaches never
            // confirms it (answer 33; the note of 2026-12-04, N15).
            if via_connection
                || !own_key_of_a_person(&admin)
                || reviewer_done.is_some()
                || admin_done.as_deref() == Some(person.as_str())
                || !self.reviews_every(tenant_id, &person, &in_progress).await?
            {
                return Err(AppError::AdminAct(
                    if admin.role == Role::Admin && admin_done.is_some() && reviewer_done.is_none()
                    {
                        AdminActRefusal::ReviewerRequired
                    } else {
                        AdminActRefusal::NotAdminPerson
                    },
                ));
            }
        } else {
            let standing = self.journal.admin_standing(tenant_id).await?;
            let Some(counted) = standing
                .persons
                .iter()
                .find(|p| p.user == person && !p.disabled)
            else {
                return Err(AppError::AdminAct(AdminActRefusal::NotAdminPerson));
            };
            if !counts_for_act(counted.admin_since.unix_micros(), act.at.unix_micros()) {
                return Err(AppError::AdminAct(AdminActRefusal::TooNew));
            }
        }
        let mut links = Vec::new();
        let mut kept_prev = prev.clone();
        if !in_progress.is_empty() {
            let role = if as_reviewer { "reviewer" } else { "admin" };
            confirmations[role] = json!(person.as_str());
            confirmations[format!("{role}_reason")] = json!(reason);
            act.effect["confirmations"] = confirmations;
            // The confirmation kept in the act, journalled as `admin.act`
            // with its state unchanged.
            let kept = self.seal(
                prev.as_ref(),
                tenant_id,
                event_types::ADMIN_ACT,
                &admin.principal,
                Some(admin.key_id),
                {
                    let mut payload = act_payload(&act);
                    payload["confirmations"] = act.effect["confirmations"].clone();
                    payload
                },
            )?;
            kept_prev = Some(kept.clone());
            links.push((
                kept,
                MetadataFold::AdminActEffectKept {
                    act_id,
                    effect: act.effect.clone(),
                },
            ));
            let other_done = if as_reviewer {
                admin_done.is_some()
            } else {
                reviewer_done.is_some()
            };
            if !other_done {
                let reqs: Vec<_> = links
                    .into_iter()
                    .map(|(event, fold)| commit_request(event, fold, None))
                    .collect();
                self.commit_requests(reqs).await?;
                return Ok(act);
            }
        }
        // The admin person confirms; with a reviewer person who confirmed
        // first, the act names the admin person who did.
        let confirmer = match (as_reviewer, admin_done) {
            (true, Some(admin_person)) => {
                oml_domain::name::Name::parse(&admin_person).map_err(|_| {
                    AppError::StoredResponse(format!("admin act {act_id} names no person"))
                })?
            }
            _ => person,
        };
        act.state = AdminActState::Confirmed;
        act.confirmed_by_person = Some(confirmer);
        act.confirm_reason = Some(reason.to_owned());
        act.settled_by_key_id = Some(admin.key_id);
        let event = self.seal(
            kept_prev.as_ref(),
            tenant_id,
            event_types::ADMIN_ACT,
            &admin.principal,
            Some(admin.key_id),
            act_payload(&act),
        )?;
        let at = event.envelope.at.clone();
        links.push((event, MetadataFold::AdminAct(Box::new(act.clone()))));
        let mut ceilings = Vec::new();
        if !settles_box {
            self.confirmed_effect(&admin, &act, &mut links, &mut ceilings)
                .await?;
        }
        let mut reqs: Vec<_> = links
            .into_iter()
            .map(|(event, fold)| commit_request(event, fold, None))
            .collect();
        for (index, ceiling) in ceilings {
            reqs[index].ceiling = Some(ceiling);
        }
        self.commit_requests(reqs).await?;
        act.settled_at = Some(at);
        Ok(act)
    }

    /// The effect a confirmed act applies, sealed after the last of `links`
    /// (ADR-0097 d5, d6, d15, d23), and the account ceiling each charged
    /// link holds, by its index in `links`.
    async fn confirmed_effect(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        links: &mut Vec<(SignedEnvelope, MetadataFold)>,
        ceilings: &mut Vec<(usize, crate::ports::Ceiling)>,
    ) -> Result<(), AppError> {
        let tenant_id = admin.tenant_id;
        let effect = &act.effect;
        let key_id = effect
            .get("key_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let last = |links: &Vec<(SignedEnvelope, MetadataFold)>| {
            links
                .last()
                .map(|(e, _)| e.clone())
                .expect("the act's own link")
        };
        match act.act {
            // The person read again after the chain head: one enabled, or
            // made an admin person, since the act is not enabled by it
            // (ADR-0097, note of 2026-12-08, E4).
            AdminActKind::EnableUser => {
                if let Some(change) = self.enable_changed(tenant_id, act).await? {
                    return Err(AppError::Relink(crate::types::RelinkRefusal::ChangedSince(
                        change,
                    )));
                }
                let prev = last(links);
                self.enable_effect(admin, act, &prev, links).await?;
            }
            AdminActKind::IssueKey | AdminActKind::AddGrant => {
                let key_id = key_id.ok_or_else(|| {
                    AppError::StoredResponse(format!("admin act {} names no key", act.act_id))
                })?;
                // The workspaces the issuance creates, created now and before
                // the grants on them: a name taken since answers
                // `name.taken` and applies nothing, and the act waits
                // (ADR-0097 d30).
                for workspace in effect
                    .get("workspaces")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    let created = self.confirmed_workspace(admin, act, workspace).await?;
                    let prev = last(links);
                    let event = self.seal(
                        Some(&prev),
                        tenant_id,
                        event_types::WORKSPACE_CREATE,
                        &admin.principal,
                        Some(admin.key_id),
                        with_act_id(Self::workspace_create_payload(&created), act.act_id),
                    )?;
                    if let Some(ceiling) = self.ceiling_for(tenant_id, created.namespace).await? {
                        ceilings.push((links.len(), ceiling));
                    }
                    links.push((event, MetadataFold::WorkspaceCreated(created)));
                }
                for grant in effect
                    .get("grants")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    let grant = grant_from_json(grant)?;
                    let prev = last(links);
                    let event = self.grant_event(&prev, admin, key_id, &grant)?;
                    let event = self.reseal_with_act(&prev, event, act.act_id)?;
                    links.push((event, MetadataFold::GrantIssued { key_id, grant }));
                }
                if let Some(code) = effect.get("code").filter(|c| !c.is_null()) {
                    self.confirmed_code(admin, act, key_id, code, links).await?;
                }
                // The default the issuance asked for among the workspaces it
                // creates, set now that they exist (ADR-0097 d30, the
                // operator's decision of 2026-11-27).
                if let Some(default_workspace) = effect
                    .get("default_workspace_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                {
                    let prev = last(links);
                    let event = self.seal(
                        Some(&prev),
                        tenant_id,
                        event_types::KEY_DEFAULT_SET,
                        &admin.principal,
                        Some(admin.key_id),
                        with_act_id(
                            json!({
                                "key_id": key_id.to_string(),
                                "default_workspace_id": default_workspace.to_string(),
                            }),
                            act.act_id,
                        ),
                    )?;
                    links.push((
                        event,
                        MetadataFold::KeyDefaultSet {
                            key_id,
                            default_workspace,
                        },
                    ));
                }
            }
            AdminActKind::RotateHeldKey => {
                let key_id = key_id.ok_or_else(|| {
                    AppError::StoredResponse(format!("admin act {} names no key", act.act_id))
                })?;
                self.confirmed_rotation(admin, act, key_id, links).await?;
            }
            AdminActKind::MintConnectCode => {
                let key_id = key_id.ok_or_else(|| {
                    AppError::StoredResponse(format!("admin act {} names no key", act.act_id))
                })?;
                let code = effect.get("code").ok_or_else(|| {
                    AppError::StoredResponse(format!("admin act {} holds no code", act.act_id))
                })?;
                // A key cut off since the mint is refused at the
                // confirmation as at the mint, and the act waits (#353).
                if let Some(target) = self.journal.key(tenant_id, key_id).await?
                    && self.cut_off(&target).await?
                {
                    return Err(super::connect_refused(
                        oml_domain::oauth::ConnectRefused::CutOff,
                    ));
                }
                self.confirmed_code(admin, act, key_id, code, links).await?;
            }
            AdminActKind::RaiseLimits if effect.get("profile").is_some() => {
                // A profile raise: exactly the act's change, refused
                // changed_since unless the account's profile and every
                // override still equal the act's before (fourth amendment;
                // final-new-4, r3-new-1, r4-new-2).
                let change = self
                    .confirmed_profile(tenant_id, act.act_id, &effect["profile"])
                    .await?;
                let prev = last(links);
                links.push(self.profile_link(admin, &prev, &change, act.act_id)?);
            }
            AdminActKind::RaiseLimits if effect.get("quota").is_some() => {
                // A quota raise: the override the act recorded (review
                // finding core-6).
                let quota = &effect["quota"];
                let limit = quota.get("limit").and_then(Value::as_u64);
                let prev = last(links);
                links.push(self.quota_link(admin, &prev, quota, limit, act.act_id)?);
            }
            AdminActKind::RaiseLimits => {
                let key_id = key_id.ok_or_else(|| {
                    AppError::StoredResponse(format!("admin act {} names no key", act.act_id))
                })?;
                // The members the change sent, over the key's limits as they
                // stand at the confirmation, so a narrowing since stands
                // (review finding core-7).
                let key = self
                    .journal
                    .key(tenant_id, key_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let change = limits_change(effect)?;
                let expiry = change.expiry.unwrap_or_else(|| key.expiry.clone());
                let requests_per_minute = change
                    .requests_per_minute
                    .unwrap_or(key.requests_per_minute);
                let prev = last(links);
                let event = self.seal(
                    Some(&prev),
                    tenant_id,
                    event_types::KEY_LIMITS_SET,
                    &admin.principal,
                    Some(admin.key_id),
                    with_act_id(
                        json!({
                            "key_id": key_id.to_string(),
                            "set_by_key_id": admin.key_id.to_string(),
                            "expiry": expiry.as_ref().map(EventTime::as_str),
                            "requests_per_minute": requests_per_minute,
                        }),
                        act.act_id,
                    ),
                )?;
                links.push((
                    event,
                    MetadataFold::KeyLimitsSet {
                        key_id,
                        expiry,
                        requests_per_minute,
                    },
                ));
            }
            AdminActKind::WorkspacePublicSet => {
                self.confirmed_public_set(admin, act, links).await?;
            }
            AdminActKind::AcceptFederation => {
                // The node as it stands at the confirmation: one that
                // accepts already changes nothing (ADR-0097 d5).
                let workspace_id = effect
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| {
                        AppError::StoredResponse(format!(
                            "admin act {} names no workspace",
                            act.act_id
                        ))
                    })?;
                if !self
                    .journal
                    .federation_declining(tenant_id, &[workspace_id])
                    .await?
                    .is_empty()
                {
                    let prev = last(links);
                    links.push(self.workspace_federation_event(
                        Some(&prev),
                        admin,
                        workspace_id,
                        true,
                        Some(act.act_id),
                    )?);
                }
            }
            AdminActKind::WidenFederationPolicy => {
                // The change over the policy as it stands at the
                // confirmation (ADR-0097 d5).
                let from = self.journal.federation_policy(tenant_id).await?;
                let policy = super::federation::apply_change_json(
                    from,
                    effect.get("change").unwrap_or(&Value::Null),
                );
                if policy != from {
                    let prev = last(links);
                    links.push(self.policy_event(&prev, admin, policy, from, act.act_id)?);
                }
            }
            AdminActKind::WidenExportPolicy | AdminActKind::AllowExport => {
                // Exactly what the act showed, refused changed_since when
                // the policy or allowance moved (ADR-0084 I9's note of
                // 2026-12-03).
                let prev = last(links);
                if let Some(link) = self.confirmed_export_effect(admin, act, &prev).await? {
                    links.push(link);
                }
            }
            AdminActKind::Erase => {
                let memory_id = effect
                    .get("memory_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| {
                        AppError::StoredResponse(format!("admin act {} names no claim", act.act_id))
                    })?;
                let prev = last(links);
                links.push(
                    self.confirmed_shred(admin, memory_id, &prev, act.act_id)
                        .await?,
                );
            }
            AdminActKind::AllowAdmin => {
                let bad = || AppError::StoredResponse(format!("admin act {} entry", act.act_id));
                let text = |field: &str| {
                    effect
                        .get(field)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(bad)
                };
                let req = crate::types::WebEmailRequest {
                    email: oml_domain::web::Email::parse(&text("email")?).map_err(|_| bad())?,
                    user: oml_domain::name::Name::parse(&text("user")?).map_err(|_| bad())?,
                    admin: true,
                };
                // The entry as it stands at the confirmation: a change since
                // the act is read again, and one that already holds the flag
                // changes nothing.
                if let Some((_, _, event_type, fold, payload)) =
                    self.entry_change(admin, &req, true).await?
                {
                    let prev = last(links);
                    let event = self.seal(
                        Some(&prev),
                        tenant_id,
                        event_type,
                        &admin.principal,
                        Some(admin.key_id),
                        with_act_id(payload, act.act_id),
                    )?;
                    links.push((event, fold));
                }
            }
            _ => {
                return Err(AppError::StoredResponse(format!(
                    "admin act {} ({}) applies nothing at confirmation",
                    act.act_id,
                    act.act.as_str()
                )));
            }
        }
        Ok(())
    }

    /// A workspace a pending issuance recorded, as its confirmation creates
    /// it: its recorded id and name under its parent as the parent stands
    /// now, checked as every create is (ADR-0097 d30).
    /// A held rotation's confirmation (ADR-0097 d14; amendment of
    /// 2026-12-03, answer 32): exactly what the act showed, refused
    /// `changed_since` unless the key still holds the hash it held at the
    /// act and still takes a new value; the grace runs from this commit's
    /// instant, and the key's person is noticed in it.
    async fn confirmed_rotation(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        key_id: Uuid,
        links: &mut Vec<(SignedEnvelope, MetadataFold)>,
    ) -> Result<(), AppError> {
        let effect = &act.effect;
        let changed = || AppError::AdminAct(AdminActRefusal::ChangedSince);
        let key = self
            .journal
            .key(admin.tenant_id, key_id)
            .await?
            .ok_or_else(changed)?;
        if key.key_hash.as_deref() != effect.get("previous_hash").and_then(Value::as_str) {
            return Err(changed());
        }
        if self.require_rotatable(&key).await.is_err() {
            return Err(changed());
        }
        let hash = effect
            .get("key_hash")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                AppError::StoredResponse(format!("admin act {} holds no hash", act.act_id))
            })?
            .to_owned();
        let grace = effect
            .get("grace_seconds")
            .and_then(Value::as_u64)
            .and_then(|g| u32::try_from(g).ok());
        let prev = links
            .last()
            .map(|(e, _)| e.clone())
            .expect("the act's own link");
        let now = prev.envelope.at.clone();
        let (event, fold, _) =
            self.held_rotation_link(admin, &prev, act.act_id, &key, hash, grace, now)?;
        links.push((event.clone(), fold));
        // A re-link's pause ends at the rotation's effect commit (S5).
        let event = match self.relink_lift_link(admin, links, &key)? {
            Some(lifted) => {
                let event = lifted.0.clone();
                links.push(lifted);
                event
            }
            None => event,
        };
        let recipients: std::collections::BTreeSet<oml_domain::name::Name> = act
            .target
            .get("root_person")
            .and_then(Value::as_str)
            .and_then(|p| oml_domain::name::Name::parse(p).ok())
            .into_iter()
            .collect();
        if !recipients.is_empty() {
            links.push(self.notice_link(
                &event,
                Some(act.act_id),
                super::notices::NoticeSpec {
                    kind: oml_domain::notice::NoticeKind::RootReach,
                    recipients,
                    detail: json!({
                        "act": act.act.as_str(),
                        "target": act.target,
                        "actor_person": act.actor_person.as_ref().map(oml_domain::name::Name::as_str),
                    }),
                },
            )?);
        }
        Ok(())
    }

    async fn confirmed_workspace(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        workspace: &Value,
    ) -> Result<crate::types::WorkspaceRecord, AppError> {
        let bad = || AppError::StoredResponse(format!("admin act {} workspace", act.act_id));
        let id = |field: &str| {
            workspace
                .get(field)
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(bad)
        };
        let name = workspace
            .get("name")
            .and_then(Value::as_str)
            .and_then(|n| oml_domain::name::Name::parse(n).ok())
            .ok_or_else(bad)?;
        let parent_id = id("parent_id")?;
        let ancestors = self
            .journal
            .workspace_ancestry(admin.tenant_id, parent_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let mut created = self.child_record(admin, &name, Some(parent_id), None, &ancestors)?;
        created.workspace_id = id("workspace_id")?;
        Ok(created)
    }

    /// A pending connect code's `connection.code_issued`, at confirmation:
    /// its ten minutes run from now, and it voids the key's earlier codes
    /// here, not at the mint (ADR-0097 d6, the operator's decision of
    /// 2026-11-26).
    async fn confirmed_code(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        key_id: Uuid,
        code: &Value,
        links: &mut Vec<(SignedEnvelope, MetadataFold)>,
    ) -> Result<(), AppError> {
        let bad = || AppError::StoredResponse(format!("admin act {} code {code}", act.act_id));
        let code_id = code
            .get("code_id")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(bad)?;
        let code_hash = code
            .get("code_hash")
            .and_then(Value::as_str)
            .and_then(|s| Sha256Hash::from_prefixed(s).ok())
            .ok_or_else(bad)?;
        let ttl = code
            .get("ttl_secs")
            .and_then(Value::as_i64)
            .ok_or_else(bad)?;
        // The key's live code is voided now, at the confirmation, not at
        // the mint (ADR-0097 d6).
        let voids = self
            .journal
            .connect_codes(admin.tenant_id, key_id)
            .await?
            .into_iter()
            .find(|c| c.redeemed_at.is_none() && c.voided_seq.is_none())
            .map(|c| c.code_id);
        let expires_at =
            EventTime::from_unix_micros(self.clock.now().unix_micros() + ttl * 1_000_000)
                .ok_or_else(bad)?;
        let code = ConnectCode {
            code_id,
            key_id,
            code_hash,
            expires_at,
        };
        let prev = links.last().map(|(e, _)| e.clone()).expect("a link");
        let event = self.seal(
            Some(&prev),
            admin.tenant_id,
            event_types::CONNECTION_CODE_ISSUED,
            &admin.principal,
            Some(admin.key_id),
            with_act_id(code_issued_payload(&code, admin.key_id, voids), act.act_id),
        )?;
        links.push((event, MetadataFold::ConnectCodeIssued { code, voids }));
        Ok(())
    }

    /// `event` sealed again on `prev` with the `act_id` in its payload.
    fn reseal_with_act(
        &self,
        prev: &SignedEnvelope,
        event: SignedEnvelope,
        act_id: Uuid,
    ) -> Result<SignedEnvelope, AppError> {
        let env = event.envelope;
        self.seal(
            Some(prev),
            env.tenant_id,
            &env.event_type,
            &env.principal,
            env.api_key_id,
            with_act_id(env.payload, act_id),
        )
    }
}
