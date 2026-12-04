//! The tenant's export policy and allowances as admin acts (ADR-0084 d10,
//! I9's note of 2026-12-03; ADR-0097 d3, d5; #463): loosening the policy
//! (`off` → `own_root` → `allowed`) and any allowance are widening, waiting
//! on a second admin person outside `sole_admin`; tightening the policy is
//! narrowing and takes effect at once. Nothing here reads content.

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::admin_act::AdminActKind;
use oml_domain::export::ExportPolicy;
use oml_domain::name::{NamedKind, Reference};
use oml_domain::{EventTime, SignedEnvelope, event_types};

use super::App;
use super::admin_acts::with_act_id;
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::types::{
    AdminActRecord, AdminActRefusal, AppError, Bearer, ExportActTaken, ExportAllowance,
    ExportSettings, KeyRecord,
};

/// An allowance as an act's `from` and as the effect's record: `null` for
/// none, otherwise its `until`.
pub(crate) fn allowance_json(allowance: Option<&ExportAllowance>) -> Value {
    match allowance {
        None => Value::Null,
        Some(a) => json!({ "until": a.until.as_ref().map(EventTime::as_str) }),
    }
}

/// The `until` an act's effect names, `None` for no end.
fn until_at(effect: &Value, act_id: Uuid) -> Result<Option<EventTime>, AppError> {
    match effect.get("until") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => EventTime::parse(s)
            .map(Some)
            .map_err(|_| AppError::StoredResponse(format!("admin act {act_id} until"))),
        Some(_) => Err(AppError::StoredResponse(format!(
            "admin act {act_id} until"
        ))),
    }
}

/// The policy an act's effect names under `field`.
fn policy_at(effect: &Value, field: &str, act_id: Uuid) -> Result<ExportPolicy, AppError> {
    effect
        .get(field)
        .and_then(Value::as_str)
        .and_then(ExportPolicy::parse)
        .ok_or_else(|| AppError::StoredResponse(format!("admin act {act_id} {field}")))
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `GET /v2/tenant/export-policy`: the tenant's export policy and its
    /// allowances, past ones included, to an admin or maintenance key
    /// (ADR-0084 I9's note of 2026-12-03; ADR-0097 d18). It reads no
    /// content.
    ///
    /// # Errors
    /// [`AppError::VerbCeiling`] for any other key; the store's failures.
    pub async fn export_settings(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<ExportSettings, AppError> {
        let key = self.counts_caller(bearer, "export_settings").await?.key;
        self.export_settings_of(key.tenant_id).await
    }

    async fn export_settings_of(&self, tenant_id: Uuid) -> Result<ExportSettings, AppError> {
        Ok(ExportSettings {
            policy: self.journal.export_policy(tenant_id).await?,
            allowances: self.journal.export_allowances(tenant_id).await?,
            at: self.clock.now(),
        })
    }

    /// `PUT /v2/tenant/export-policy`, an admin key's act (ADR-0084 I9's
    /// note of 2026-12-03): a policy that lets more leave is widening,
    /// `widen_export_policy`, at once marked under `sole_admin` and
    /// otherwise pending until a second admin person confirms it; one that
    /// lets less leave is narrowing, `narrow_export_policy`, at once. The
    /// effect is `tenant.export_policy_set {policy, from, by_key_id,
    /// act_id}`. The policy the tenant holds already journals nothing.
    ///
    /// # Errors
    /// [`AppError::VerbCeiling`] for a key that is no admin key; a pending
    /// widening sent no reason, [`AppError::AdminActReasonRequired`]; the
    /// store's failures and a moved chain head.
    pub async fn set_export_policy(
        &self,
        bearer: impl Into<Bearer<'_>>,
        policy: ExportPolicy,
        reason: Option<&str>,
    ) -> Result<ExportActTaken, AppError> {
        let admin = self.admin_caller(bearer.into(), "export_policy").await?.key;
        let tenant_id = admin.tenant_id;
        // The chain head before the policy the change is classed against,
        // so a commit between the two fails the chain check (ADR-0097 d2).
        let prev = self.head_event(tenant_id).await?;
        let from = self.journal.export_policy(tenant_id).await?;
        let mut pending = None;
        if policy != from {
            let kind = if policy.breadth() > from.breadth() {
                AdminActKind::WidenExportPolicy
            } else {
                AdminActKind::NarrowExportPolicy
            };
            let shown = json!({ "policy": policy.as_str(), "from": from.as_str() });
            let act = self
                .begin_admin_act(&admin, kind, shown.clone(), reason, shown, prev.as_ref())
                .await?;
            if act.pending() {
                pending = Some(act.record.clone());
                self.commit_with_act(Some(act), Vec::new()).await?;
            } else {
                let event =
                    self.export_policy_event(&act.event, &admin, policy, from, act.act_id())?;
                self.commit_with_act(Some(act), vec![event]).await?;
            }
        }
        Ok(ExportActTaken {
            now: self.export_settings_of(tenant_id).await?,
            pending,
        })
    }

    /// `POST /v2/workspaces/{workspace}/export-allowance`, an admin key's
    /// act (ADR-0084 d10, I9's note of 2026-12-03): one workspace's export
    /// allowed under `own_root` until `until`, or without an end, replacing
    /// any allowance it had. Widening whatever its `until`, `allow_export`:
    /// at once marked under `sole_admin`, otherwise pending until a second
    /// admin person confirms it. The effect is `export.allowance_set
    /// {workspace_id, until, from, by_key_id, act_id}`. The allowance the
    /// workspace holds already journals nothing. It reads no content.
    ///
    /// # Errors
    /// [`AppError::VerbCeiling`] for a key that is no admin key;
    /// [`AppError::NotFound`] for a workspace the tenant does not hold; a
    /// pending act sent no reason; the store's failures and a moved chain
    /// head.
    pub async fn set_export_allowance(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        until: Option<EventTime>,
        reason: Option<&str>,
    ) -> Result<ExportActTaken, AppError> {
        let admin = self
            .admin_caller(bearer.into(), "export_allowance")
            .await?
            .key;
        let tenant_id = admin.tenant_id;
        // The chain head before the state the act decides from (ADR-0097
        // d2; #539).
        let prev = self.head_event(tenant_id).await?;
        let workspace_id = self
            .resolve(&admin, NamedKind::Workspace, &workspace)
            .await?;
        self.journal
            .workspace(tenant_id, workspace_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let from = self.allowance_of(tenant_id, workspace_id).await?;
        let mut pending = None;
        if from.as_ref().map(|a| &a.until) != Some(&until) {
            // A workspace inside a person's root names that person: the
            // confirm screen names them, and under `sole_admin` the d6
            // notice reaches them (ADR-0097 d6; the note of 2026-12-04,
            // N18).
            let root_person = self.root_person_of(tenant_id, workspace_id).await?;
            let target = json!({
                "workspace_id": workspace_id.to_string(),
                "until": until.as_ref().map(EventTime::as_str),
                "root_person": root_person.as_ref().map(oml_domain::name::Name::as_str),
            });
            let effect = json!({
                "workspace_id": workspace_id.to_string(),
                "until": until.as_ref().map(EventTime::as_str),
                "from": allowance_json(from.as_ref()),
            });
            let act = self
                .begin_admin_act(
                    &admin,
                    AdminActKind::AllowExport,
                    target,
                    reason,
                    effect,
                    prev.as_ref(),
                )
                .await?;
            if act.pending() {
                pending = Some(act.record.clone());
                self.commit_with_act(Some(act), Vec::new()).await?;
            } else {
                let event = self.export_allowance_event(
                    &act.event,
                    &admin,
                    workspace_id,
                    until,
                    from.as_ref(),
                    act.act_id(),
                )?;
                self.commit_with_act(Some(act), vec![event]).await?;
            }
        }
        Ok(ExportActTaken {
            now: self.export_settings_of(tenant_id).await?,
            pending,
        })
    }

    /// The allowance `workspace_id` holds, in force or past.
    async fn allowance_of(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<ExportAllowance>, AppError> {
        Ok(self
            .journal
            .export_allowances(tenant_id)
            .await?
            .into_iter()
            .find(|a| a.workspace_id == workspace_id))
    }

    /// `tenant.export_policy_set` of `policy` over `from`, sealed on `prev`
    /// and naming the admin act that caused it (ADR-0097 d2).
    pub(crate) fn export_policy_event(
        &self,
        prev: &SignedEnvelope,
        admin: &KeyRecord,
        policy: ExportPolicy,
        from: ExportPolicy,
        act_id: Uuid,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let event = self.seal(
            Some(prev),
            admin.tenant_id,
            event_types::TENANT_EXPORT_POLICY_SET,
            &admin.principal,
            Some(admin.key_id),
            with_act_id(
                json!({
                    "policy": policy.as_str(),
                    "from": from.as_str(),
                    "by_key_id": admin.key_id.to_string(),
                }),
                act_id,
            ),
        )?;
        Ok((event, MetadataFold::ExportPolicySet(policy)))
    }

    /// `export.allowance_set` of `workspace_id` until `until` over `from`,
    /// sealed on `prev` and naming the admin act that caused it (ADR-0097
    /// d2).
    pub(crate) fn export_allowance_event(
        &self,
        prev: &SignedEnvelope,
        admin: &KeyRecord,
        workspace_id: Uuid,
        until: Option<EventTime>,
        from: Option<&ExportAllowance>,
        act_id: Uuid,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let event = self.seal(
            Some(prev),
            admin.tenant_id,
            event_types::EXPORT_ALLOWANCE_SET,
            &admin.principal,
            Some(admin.key_id),
            with_act_id(
                json!({
                    "workspace_id": workspace_id.to_string(),
                    "until": until.as_ref().map(EventTime::as_str),
                    "from": allowance_json(from),
                    "by_key_id": admin.key_id.to_string(),
                }),
                act_id,
            ),
        )?;
        Ok((
            event,
            MetadataFold::ExportAllowanceSet(ExportAllowance {
                workspace_id,
                until,
                set_by_key_id: admin.key_id,
            }),
        ))
    }

    /// The effect a confirmed `widen_export_policy` or `allow_export`
    /// applies: exactly what the act showed, refused
    /// [`AdminActRefusal::ChangedSince`] when the policy or the
    /// workspace's allowance no longer equals what the act recorded as
    /// `from`, so no confirmation applies a change against a state no admin
    /// reviewed (ADR-0097 d5; ADR-0084 I9's note of 2026-12-03).
    pub(crate) async fn confirmed_export_effect(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        prev: &SignedEnvelope,
    ) -> Result<Option<(SignedEnvelope, MetadataFold)>, AppError> {
        let tenant_id = admin.tenant_id;
        let effect = &act.effect;
        match act.act {
            AdminActKind::WidenExportPolicy => {
                let policy = policy_at(effect, "policy", act.act_id)?;
                let from = policy_at(effect, "from", act.act_id)?;
                if self.journal.export_policy(tenant_id).await? != from {
                    return Err(AppError::AdminAct(AdminActRefusal::ChangedSince));
                }
                Ok(Some(self.export_policy_event(
                    prev, admin, policy, from, act.act_id,
                )?))
            }
            AdminActKind::AllowExport => {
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
                let until = until_at(effect, act.act_id)?;
                let from = self.allowance_of(tenant_id, workspace_id).await?;
                if allowance_json(from.as_ref()) != effect.get("from").cloned().unwrap_or_default()
                {
                    return Err(AppError::AdminAct(AdminActRefusal::ChangedSince));
                }
                Ok(Some(self.export_allowance_event(
                    prev,
                    admin,
                    workspace_id,
                    until,
                    from.as_ref(),
                    act.act_id,
                )?))
            }
            _ => Ok(None),
        }
    }

    /// The undo a declined `sole_admin` `widen_export_policy` or
    /// `allow_export` applies, sealed on `prev` under `decline_id`: the
    /// policy set back to the act's `from` while it still holds the act's
    /// policy; the allowance set back to the act's `from` while it still
    /// holds the act's `until`, and one the act created ended at `at`,
    /// since the store keeps every allowance row (ADR-0097 d10).
    pub(crate) async fn undone_export_effect(
        &self,
        admin: &KeyRecord,
        act: &AdminActRecord,
        prev: &SignedEnvelope,
        decline_id: Uuid,
        at: &EventTime,
    ) -> Result<Option<(SignedEnvelope, MetadataFold)>, AppError> {
        let tenant_id = admin.tenant_id;
        let effect = &act.effect;
        match act.act {
            AdminActKind::WidenExportPolicy => {
                let policy = policy_at(effect, "policy", act.act_id)?;
                let from = policy_at(effect, "from", act.act_id)?;
                if self.journal.export_policy(tenant_id).await? != policy {
                    return Ok(None);
                }
                Ok(Some(self.export_policy_event(
                    prev, admin, from, policy, decline_id,
                )?))
            }
            AdminActKind::AllowExport => {
                let Some(workspace_id) = effect
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                else {
                    return Ok(None);
                };
                let until = until_at(effect, act.act_id)?;
                let now = self.allowance_of(tenant_id, workspace_id).await?;
                if now.as_ref().map(|a| &a.until) != Some(&until) {
                    return Ok(None);
                }
                let back = match effect.get("from") {
                    Some(Value::Object(from)) => {
                        until_at(&Value::Object(from.clone()), act.act_id)?
                    }
                    _ => Some(at.clone()),
                };
                Ok(Some(self.export_allowance_event(
                    prev,
                    admin,
                    workspace_id,
                    back,
                    now.as_ref(),
                    decline_id,
                )?))
            }
            _ => Ok(None),
        }
    }
}
