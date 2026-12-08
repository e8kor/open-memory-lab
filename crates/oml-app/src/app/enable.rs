//! A disabled person who is not an admin is enabled again by one admin act,
//! `enable_user` (ADR-0097, note of 2026-12-08, E1 to E5; #603). It is
//! widening: it waits on a second admin person, or takes effect at once
//! marked `sole_admin`. In the commit it takes effect the person's entries
//! sign in again, a pending re-link of them is declined, and, where it was
//! asked, a re-link back is begun for each person who holds keys an
//! earlier re-link passed from them. The re-link in force stays.

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::admin_act::{AdminActKind, AdminActState};
use oml_domain::name::Name;
use oml_domain::{Role, SignedEnvelope, event_types};

use super::admin_acts::with_act_id;
use super::relink::{RelinkBack, RelinkSealer, RelinkSummary, summary_of};
use super::{App, Caller, require_role};
use crate::ports::{Clock, IdGen, MetadataFold, Scanner, Signer, WebStore};
use crate::types::{
    AdminActRecord, AppError, KeyRecord, KeySuspension, RelinkChange, RelinkRefusal,
    SuspensionCause,
};

type Links = Vec<(SignedEnvelope, MetadataFold)>;

/// What an enable did (E2, E5): its act and state, the seq of its last
/// effect event, the re-link back acts it began, and the holders it skipped
/// because a re-link of their own is pending, both empty while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEnabled {
    pub act_id: Uuid,
    pub state: AdminActState,
    pub journal_seq: u64,
    pub relink_back: Vec<RelinkSummary>,
    pub relink_back_skipped: Vec<Name>,
}

/// What an enable's effect began (E5): the re-links back, and the holders
/// skipped while a re-link of their own is pending (the fix lane's reading
/// F4, relink-5).
#[derive(Debug, Default)]
pub(crate) struct EnableEffect {
    pub relink_back: Vec<RelinkSummary>,
    pub skipped: Vec<Name>,
}

fn user_at(act: &AdminActRecord) -> Result<Name, AppError> {
    act.target
        .get("user")
        .and_then(Value::as_str)
        .and_then(|u| Name::parse(u).ok())
        .ok_or_else(|| AppError::StoredResponse(format!("enable {} names no user", act.act_id)))
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/web/users/{user}/enable {reason, relink_back?}` (ADR-0097,
    /// note of 2026-12-08, E1 to E5): one `enable_user` act, widening. Under
    /// `sole_admin` it takes effect at once, marked; otherwise it waits on a
    /// second admin person, and the confirmation applies it. Refused,
    /// journalling nothing: a name no entry holds (`NotFound`), a person not
    /// disabled (`person_not_disabled`), an admin person (`admin_person`), a
    /// person whose own deletion request closed their account
    /// (`deletion_closed`), a pending enable of the person
    /// (`enable_pending`), and no reason outside `sole_admin` (d26).
    ///
    /// # Errors
    /// The refusals above, the caller's authentication, and the store's.
    pub async fn enable_web_user(
        &self,
        admin: &Caller,
        user: &Name,
        reason: Option<&str>,
        relink_back: bool,
    ) -> Result<UserEnabled, AppError> {
        require_role(admin, Role::Admin, "web_users")?;
        admin.require_current_value("enable_user")?;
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
        if self.admin_entry_held(tenant_id, user).await? {
            return Err(AppError::Relink(RelinkRefusal::AdminPerson));
        }
        let now = self.clock.now();
        let acts = self.journal.admin_acts(tenant_id, None).await?;
        let named = |a: &&AdminActRecord| {
            a.target.get("user").and_then(Value::as_str) == Some(user.as_str())
        };
        let last_disable = acts
            .iter()
            .filter(named)
            .filter(|a| {
                matches!(
                    a.act,
                    AdminActKind::DisableUser
                        | AdminActKind::DisableAdmin
                        | AdminActKind::CloseDeletion
                )
            })
            .max_by_key(|a| a.at.unix_micros());
        if last_disable.is_some_and(|a| a.act == AdminActKind::CloseDeletion) {
            return Err(AppError::Relink(RelinkRefusal::DeletionClosed));
        }
        if acts.iter().filter(named).any(|a| {
            a.act == AdminActKind::EnableUser
                && a.state_at(&now) == AdminActState::PendingConfirmation
        }) {
            return Err(AppError::Relink(RelinkRefusal::EnablePending));
        }
        let act = self
            .begin_admin_act(
                &admin.key,
                AdminActKind::EnableUser,
                json!({ "user": user.as_str(), "relink_back": relink_back }),
                reason,
                json!({ "user": user.as_str(), "relink_back": relink_back }),
                prev.as_ref(),
            )
            .await?;
        let (act_id, state) = (act.act_id(), act.record.state);
        if act.pending() {
            let receipt = self.commit_with_act(Some(act), Vec::new()).await?;
            return Ok(UserEnabled {
                act_id,
                state,
                journal_seq: receipt.seq,
                relink_back: Vec::new(),
                relink_back_skipped: Vec::new(),
            });
        }
        let mut links = Vec::new();
        let effect = self
            .enable_effect(&admin.key, &act.record, &act.event, &mut links)
            .await?;
        let receipt = self.commit_with_act(Some(act), links).await?;
        Ok(UserEnabled {
            act_id,
            state,
            journal_seq: receipt.seq,
            relink_back: effect.relink_back,
            relink_back_skipped: effect.skipped,
        })
    }

    /// Whether `user` holds an accepted entry with the admin flag.
    async fn admin_entry_held(&self, tenant_id: Uuid, user: &Name) -> Result<bool, AppError> {
        let mut after = None;
        loop {
            let page = self
                .journal
                .web_entries(tenant_id, after.as_ref(), 500)
                .await?;
            let Some(last) = page.last() else {
                return Ok(false);
            };
            after = Some(last.email.digest());
            if page
                .iter()
                .any(|e| &e.user == user && e.admin && !e.pending)
            {
                return Ok(true);
            }
            if page.len() < 500 {
                return Ok(false);
            }
        }
    }

    /// Why a pending enable may not take effect now, read after the chain
    /// head (E4): the person enabled since, or an admin person since.
    pub(crate) async fn enable_changed(
        &self,
        tenant_id: Uuid,
        act: &AdminActRecord,
    ) -> Result<Option<RelinkChange>, AppError> {
        let user = user_at(act)?;
        if self.person_signs_in(tenant_id, &user).await?
            || self.admin_entry_held(tenant_id, &user).await?
        {
            return Ok(Some(RelinkChange::TargetEnabled));
        }
        Ok(None)
    }

    /// The effect of the enable `act`, sealed after `prev` and pushed onto
    /// `links` by `by`, the key that completed it (E2, E5):
    /// `web.user_enabled`, the decline of each pending re-link of the person
    /// (S4), and, where the act asked for it, one re-link back for each
    /// person who holds keys passed from them, skipping a holder whose own
    /// re-link is pending. Answers the re-links back and the holders
    /// skipped.
    pub(crate) async fn enable_effect(
        &self,
        by: &KeyRecord,
        act: &AdminActRecord,
        prev: &SignedEnvelope,
        links: &mut Links,
    ) -> Result<EnableEffect, AppError> {
        let tenant_id = by.tenant_id;
        let user = user_at(act)?;
        let event = self.seal(
            Some(prev),
            tenant_id,
            event_types::WEB_USER_ENABLED,
            &by.principal,
            Some(by.key_id),
            with_act_id(json!({ "user": user.as_str() }), act.act_id),
        )?;
        links.push((event, MetadataFold::UserEnabled { user: user.clone() }));
        // Enabling the person declines a pending re-link of them, in the
        // enable's commit (S4).
        self.relink_declines_on_enable(&RelinkSealer::of(by), &user, links)
            .await?;
        let mut effect = EnableEffect::default();
        if act.target.get("relink_back") != Some(&Value::Bool(true)) {
            return Ok(effect);
        }
        for holder in self.relink_holders_of(tenant_id, &user).await? {
            let last = links.last().map(|(e, _)| e.clone()).ok_or_else(|| {
                AppError::StoredResponse(format!("enable {} sealed nothing", act.act_id))
            })?;
            match self
                .begin_relink_back(by, &holder, &user, act.reason.as_deref(), &last, act.act_id)
                .await?
            {
                RelinkBack::None => {}
                RelinkBack::Skipped => effect.skipped.push(holder),
                RelinkBack::Begun(begun) => {
                    let (back, back_links, covered) = *begun;
                    effect.relink_back.push(summary_of(&back.record, &covered)?);
                    links.push(back.link());
                    links.extend(back_links);
                }
            }
        }
        Ok(effect)
    }

    /// The undo a declined `sole_admin` enable journals in the decline's
    /// commit (d10; E1): the person disabled again where they sign in, each
    /// pending re-link back the enable began declined, and each re-link
    /// back the person already accepted undone, its keys returned to the
    /// holder (the fix lane's reading F6, relink-6). `decline_id` names the
    /// decline's own act.
    pub(crate) async fn enable_undo(
        &self,
        by: &KeyRecord,
        act: &AdminActRecord,
        decline_id: Uuid,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let tenant_id = by.tenant_id;
        let user = user_at(act)?;
        let last = |links: &Links| {
            links.last().map(|(e, _)| e.clone()).ok_or_else(|| {
                AppError::StoredResponse(format!("decline of {} sealed nothing", act.act_id))
            })
        };
        if self.person_signs_in(tenant_id, &user).await? {
            let prev = last(links)?;
            let event = self.seal(
                Some(&prev),
                tenant_id,
                event_types::WEB_USER_DISABLED,
                &by.principal,
                Some(by.key_id),
                with_act_id(
                    json!({ "user": user.as_str(), "by_key_id": by.key_id.to_string() }),
                    decline_id,
                ),
            )?;
            links.push((event, MetadataFold::UserDisabled { user }));
        }
        let now = self.clock.now();
        let enable_id = act.act_id.to_string();
        let acts = self.journal.admin_acts(tenant_id, None).await?;
        for back in &acts {
            if back.act == AdminActKind::RelinkKeys
                && matches!(
                    back.state,
                    AdminActState::Effective | AdminActState::Confirmed
                )
                && back.target.get("enable_act_id").and_then(Value::as_str)
                    == Some(enable_id.as_str())
            {
                self.relink_back_undo(by, back, &acts, decline_id, links)
                    .await?;
            }
        }
        for mut back in acts {
            if back.act != AdminActKind::RelinkKeys
                || back.state_at(&now) != AdminActState::PendingConfirmation
                || back.target.get("enable_act_id").and_then(Value::as_str)
                    != Some(enable_id.as_str())
            {
                continue;
            }
            back.state = AdminActState::Declined;
            back.settled_by_key_id = Some(by.key_id);
            let prev = last(links)?;
            let event = self.seal(
                Some(&prev),
                tenant_id,
                event_types::ADMIN_ACT,
                &by.principal,
                Some(by.key_id),
                super::admin_acts::act_payload(&back),
            )?;
            links.push((event, MetadataFold::AdminAct(Box::new(back))));
        }
        Ok(())
    }

    /// Undoes the re-link back `back`, which took effect, in the commit of
    /// a declined `sole_admin` enable (the fix lane's reading F6,
    /// relink-6): each linked key it passed returns to the holder, re-linked
    /// from the person again by the act that first passed it, and each
    /// issued key's issuer person returns. A key the back paused, never
    /// rotated since, is unpaused, since its value is the holder's; one
    /// rotated since is paused, since its value is the person's; one still
    /// paused by the first re-link stays paused. A key that moved on since
    /// is left alone. Each pending rotation of a returned key is declined,
    /// and the holder gets the notice for the keys that returned.
    async fn relink_back_undo(
        &self,
        by: &KeyRecord,
        back: &AdminActRecord,
        acts: &[AdminActRecord],
        decline_id: Uuid,
        links: &mut Links,
    ) -> Result<(), AppError> {
        let tenant_id = by.tenant_id;
        let name_at = |v: &Value, f: &str| {
            v.get(f)
                .and_then(Value::as_str)
                .and_then(|s| Name::parse(s).ok())
        };
        let (Some(holder), Some(person)) = (
            name_at(&back.target, "person"),
            name_at(&back.target, "successor"),
        ) else {
            return Ok(());
        };
        let (Some(holder_root), Some(person_root)) = (
            self.signup_root(tenant_id, &holder).await?,
            self.signup_root(tenant_id, &person).await?,
        ) else {
            return Ok(());
        };
        let ids = |field: &str| -> Vec<Uuid> {
            back.target
                .get(field)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                .collect()
        };
        // The latest re-link in force that passed `key_id` from the person
        // to the holder as `field`.
        let first = |key_id: Uuid, field: &str| {
            acts.iter()
                .filter(|a| {
                    a.act == AdminActKind::RelinkKeys
                        && a.act_id != back.act_id
                        && matches!(a.state, AdminActState::Effective | AdminActState::Confirmed)
                        && name_at(&a.target, "person").as_ref() == Some(&person)
                        && name_at(&a.target, "successor").as_ref() == Some(&holder)
                        && a.target
                            .get(field)
                            .and_then(Value::as_array)
                            .is_some_and(|l| {
                                l.iter().any(|v| v.as_str() == Some(&key_id.to_string()))
                            })
                })
                .max_by_key(|a| a.at.unix_micros())
                .map(|a| a.act_id)
        };
        let sealer = RelinkSealer::of(by);
        let push = |links: &mut Links, event_type: &str, payload: Value, fold: MetadataFold| {
            let prev = links.last().map(|(e, _)| e.clone());
            let mut payload = with_act_id(payload, decline_id);
            payload["relink_act_id"] = json!(back.act_id.to_string());
            payload["cause"] = json!("enable_declined");
            let event = self.seal(
                prev.as_ref(),
                tenant_id,
                event_type,
                &by.principal,
                Some(by.key_id),
                payload,
            )?;
            links.push((event, fold));
            Ok::<(), AppError>(())
        };
        let mut returned: Vec<Uuid> = Vec::new();
        let mut described: Vec<Value> = Vec::new();
        for key_id in ids("linked") {
            let Some(key) = self.journal.key(tenant_id, key_id).await? else {
                continue;
            };
            let Some(first) = first(key_id, "linked") else {
                continue;
            };
            if key.revoked_at.is_some()
                || key.linked_user != Some(person_root)
                || key.relinked.as_ref().map(|r| r.act_id) != Some(back.act_id)
            {
                continue;
            }
            push(
                links,
                event_types::KEY_RELINKED,
                json!({
                    "key_id": key_id.to_string(),
                    "from_user": person.as_str(),
                    "to_user": holder.as_str(),
                }),
                MetadataFold::KeyRelinked {
                    key_id,
                    from_root: person_root,
                    to_root: holder_root,
                    relink: Some((person.clone(), first)),
                },
            )?;
            let paused_by_back = key
                .suspended
                .as_ref()
                .is_some_and(|s| s.act_id == Some(back.act_id));
            if paused_by_back {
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
                            act_id: Some(first),
                            at,
                        },
                    },
                )?;
            }
            let paused = !paused_by_back;
            described.push(json!({
                "key_id": key_id.to_string(),
                "name": key.name.as_ref().map(Name::as_str),
                "role": key.role.as_str(),
                "used_by": key.used_by.as_str(),
                "binding": key.binding.to_json(),
                "kind": "linked",
                "paused": paused,
            }));
            returned.push(key_id);
        }
        for key_id in ids("issued") {
            let Some(key) = self.journal.key(tenant_id, key_id).await? else {
                continue;
            };
            let Some(first) = first(key_id, "issued") else {
                continue;
            };
            if key.revoked_at.is_some()
                || key.issuer_person.as_ref() != Some(&person)
                || key.relinked.as_ref().map(|r| r.act_id) != Some(back.act_id)
            {
                continue;
            }
            push(
                links,
                event_types::KEY_ISSUER_RELINKED,
                json!({
                    "key_id": key_id.to_string(),
                    "from_user": person.as_str(),
                    "to_user": holder.as_str(),
                }),
                MetadataFold::KeyIssuerRelinked {
                    key_id,
                    from: person.clone(),
                    to: holder.clone(),
                    relink: Some((person.clone(), first)),
                },
            )?;
            described.push(json!({
                "key_id": key_id.to_string(),
                "name": key.name.as_ref().map(Name::as_str),
                "role": key.role.as_str(),
                "used_by": key.used_by.as_str(),
                "binding": key.binding.to_json(),
                "kind": "issued",
                "paused": false,
            }));
            returned.push(key_id);
        }
        if returned.is_empty() {
            return Ok(());
        }
        let prev = links.last().map(|(e, _)| e.clone()).ok_or_else(|| {
            AppError::StoredResponse(format!("undo of {} sealed nothing", back.act_id))
        })?;
        let declines = self
            .rotation_declines(&sealer, &returned.iter().copied().collect(), &prev)
            .await?;
        links.extend(declines);
        let prev = links.last().map(|(e, _)| e.clone()).ok_or_else(|| {
            AppError::StoredResponse(format!("undo of {} sealed nothing", back.act_id))
        })?;
        links.push(self.notice_link(
            &prev,
            Some(back.act_id),
            super::notices::NoticeSpec {
                kind: oml_domain::notice::NoticeKind::RelinkedKeys,
                recipients: std::iter::once(holder.clone()).collect(),
                detail: json!({
                    "person": person.as_str(),
                    "successor": holder.as_str(),
                    "enable_declined": true,
                    "keys": described,
                    "kept": [],
                }),
            },
        )?);
        Ok(())
    }
}
