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
use super::relink::{RelinkSealer, RelinkSummary, summary_of};
use super::{App, Caller, require_role};
use crate::ports::{Clock, IdGen, MetadataFold, Scanner, Signer, WebStore};
use crate::types::{AdminActRecord, AppError, KeyRecord, RelinkChange, RelinkRefusal};

type Links = Vec<(SignedEnvelope, MetadataFold)>;

/// What an enable did (E2, E5): its act and state, the seq of its last
/// effect event, and the re-link back acts it began, empty while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEnabled {
    pub act_id: Uuid,
    pub state: AdminActState,
    pub journal_seq: u64,
    pub relink_back: Vec<RelinkSummary>,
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
            });
        }
        let mut links = Vec::new();
        let relinked = self
            .enable_effect(&admin.key, &act.record, &act.event, &mut links)
            .await?;
        let receipt = self.commit_with_act(Some(act), links).await?;
        Ok(UserEnabled {
            act_id,
            state,
            journal_seq: receipt.seq,
            relink_back: relinked,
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
            if page.iter().any(|e| &e.user == user && e.admin && !e.pending) {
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
    /// person who holds keys passed from them. Answers the re-links back.
    pub(crate) async fn enable_effect(
        &self,
        by: &KeyRecord,
        act: &AdminActRecord,
        prev: &SignedEnvelope,
        links: &mut Links,
    ) -> Result<Vec<RelinkSummary>, AppError> {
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
        let mut relinked = Vec::new();
        if act.target.get("relink_back") != Some(&Value::Bool(true)) {
            return Ok(relinked);
        }
        for holder in self.relink_holders_of(tenant_id, &user).await? {
            let last = links.last().map(|(e, _)| e.clone()).ok_or_else(|| {
                AppError::StoredResponse(format!("enable {} sealed nothing", act.act_id))
            })?;
            if let Some((back, back_links, covered)) = self
                .begin_relink_back(
                    by,
                    &holder,
                    &user,
                    act.reason.as_deref(),
                    &last,
                    act.act_id,
                )
                .await?
            {
                relinked.push(summary_of(&back.record, &covered)?);
                links.push(back.link());
                links.extend(back_links);
            }
        }
        Ok(relinked)
    }

    /// The undo a declined `sole_admin` enable journals in the decline's
    /// commit (d10; E1): the person disabled again where they sign in, and
    /// each pending re-link back the enable began declined. `decline_id`
    /// names the decline's own act.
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
        for mut back in self.journal.admin_acts(tenant_id, None).await? {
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
}
