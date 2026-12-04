//! An admin's release rollback (ADR-0085 d13; ADR-0089 d2, d6, d8; A3 of
//! 2026-11-30 and the readings lane A took to build it): `release_withdraw`
//! withdraws a published release at once, and `release_repoint` re-points a
//! workspace's `latest` to an earlier published release until a person's
//! next publish there. Both ride an `admin.act` of kind `fix`, classed
//! narrowing, and are confirmed or reverted by a person other than the
//! admin's own, since a published release is production wherever it sits
//! (ADR-0085 D1). The admin release read (A2 of 2026-11-30) is here too:
//! a journalled `memory.admin_read` with a reason and no investigation.

use serde_json::json;
use uuid::Uuid;

use oml_domain::name::{Name, NamedKind, Reference};
use oml_domain::release::{
    LatestBy, LatestPointer, ReleaseRecord, ReleaseRefusal, ReleaseState, loosens_guardrail,
};
use oml_domain::{SignedEnvelope, event_types};

use super::releases::ReleaseView;
use super::{App, commit_request};
use crate::ports::{
    Clock, CommitRequest, IdGen, JournalStore, MetadataFold, Scanner, Signer, StoreError,
};
use crate::types::{AppError, Bearer, FixAct, FixRecord, FixState, KeyRecord};

/// The bytes an admin release read's reason may hold, as a fix's (A2).
pub const RELEASE_READ_REASON_MAX_BYTES: usize = super::fixes::FIX_REASON_MAX_BYTES;

fn refused(workspace_id: Uuid, reason: ReleaseRefusal) -> AppError {
    AppError::ReleaseRefused {
        workspace_id,
        reason,
        members: Vec::new(),
    }
}

/// What a release fix's request carries into its effect.
pub(super) struct ReleaseFixAct<'a> {
    pub admin: &'a KeyRecord,
    pub admin_person: &'a Name,
    pub act: FixAct,
    pub target: Uuid,
    pub fix_id: Uuid,
    pub act_id: Uuid,
    pub reason: &'a str,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The release `workspace_id`'s `latest` resolves to at that node alone:
    /// its live re-point, else its newest published release.
    /// A release's members, or none for no release.
    async fn members_of(
        &self,
        tenant_id: Uuid,
        release: Option<Uuid>,
    ) -> Result<Vec<oml_domain::release::ReleaseMember>, AppError> {
        Ok(match release {
            Some(id) => self.journal.release_members(tenant_id, id).await?,
            None => Vec::new(),
        })
    }

    async fn node_latest(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<(Option<ReleaseRecord>, Option<LatestPointer>), AppError> {
        let published = self
            .journal
            .releases(tenant_id, Some(workspace_id), Some(ReleaseState::Published))
            .await?;
        let pointer = self
            .journal
            .release_pointer(tenant_id, workspace_id)
            .await?;
        let current = pointer
            .as_ref()
            .and_then(|p| published.iter().find(|r| r.release_id == p.release_id))
            .or_else(|| published.iter().max_by_key(|r| r.published_seq))
            .cloned();
        Ok((current, pointer))
    }

    /// A release fix's effect (A3): its lifecycle link, sealed on `prev`
    /// (the admin act's envelope, whose chain head was read before this),
    /// and its fix record. `release_withdraw` needs a published release;
    /// `release_repoint` a published release older than its workspace's
    /// newest, and not the one `latest` serves there now,
    /// `workspace.release_refused`, `not_earlier`.
    pub(super) async fn release_fix(
        &self,
        req: &ReleaseFixAct<'_>,
        prev: Option<&SignedEnvelope>,
    ) -> Result<(Vec<CommitRequest>, FixRecord), AppError> {
        let admin = req.admin;
        let tenant_id = admin.tenant_id;
        let record = self
            .journal
            .release(tenant_id, req.target)
            .await?
            .ok_or(AppError::NotFound)?;
        let workspace_id = record.workspace_id;
        if record.state != ReleaseState::Published {
            return Err(refused(workspace_id, ReleaseRefusal::State));
        }
        let (event, fold, loosens) = match req.act {
            FixAct::ReleaseWithdraw => {
                let loosens = self.withdrawal_loosens(tenant_id, &record).await?;
                let event = self.seal(
                    prev,
                    tenant_id,
                    event_types::WORKSPACE_RELEASE_WITHDRAWN,
                    &admin.principal,
                    Some(admin.key_id),
                    json!({
                        "release_id": record.release_id.to_string(),
                        "workspace_id": workspace_id.to_string(),
                        "reason": req.reason,
                        "loosens_guardrail": loosens,
                        "withdrawn_by_key_id": admin.key_id.to_string(),
                        "withdrawn_by_person": req.admin_person.as_str(),
                        "fix_id": req.fix_id.to_string(),
                        "act_id": req.act_id.to_string(),
                    }),
                )?;
                let fold = MetadataFold::ReleaseWithdrawn {
                    release_id: record.release_id,
                    by_key_id: admin.key_id,
                    by_person: Some(req.admin_person.clone()),
                    reason: Some(req.reason.to_owned()),
                    loosens_guardrail: loosens,
                };
                (event, fold, loosens)
            }
            FixAct::ReleaseRepoint => {
                let (current, _) = self.node_latest(tenant_id, workspace_id).await?;
                let newest = self
                    .journal
                    .releases(tenant_id, Some(workspace_id), Some(ReleaseState::Published))
                    .await?
                    .into_iter()
                    .filter_map(|r| r.published_seq)
                    .max();
                let earlier = newest.is_some_and(|n| record.published_seq < Some(n))
                    && current.as_ref().map(|c| c.release_id) != Some(record.release_id);
                if !earlier {
                    return Err(refused(workspace_id, ReleaseRefusal::NotEarlier));
                }
                let served = match &current {
                    Some(c) => {
                        self.journal
                            .release_members(tenant_id, c.release_id)
                            .await?
                    }
                    None => Vec::new(),
                };
                let next = self
                    .journal
                    .release_members(tenant_id, record.release_id)
                    .await?;
                let loosens = loosens_guardrail(&served, &next);
                let event = self.seal(
                    prev,
                    tenant_id,
                    event_types::WORKSPACE_RELEASE_REPOINTED,
                    &admin.principal,
                    Some(admin.key_id),
                    json!({
                        "workspace_id": workspace_id.to_string(),
                        "release_id": record.release_id.to_string(),
                        "fix_id": req.fix_id.to_string(),
                        "act_id": req.act_id.to_string(),
                        "loosens_guardrail": loosens,
                    }),
                )?;
                let fold = MetadataFold::ReleasePointerSet(LatestPointer {
                    workspace_id,
                    release_id: record.release_id,
                    latest_by: LatestBy::AdminFix,
                    fix_id: Some(req.fix_id),
                    at: event.envelope.at.clone(),
                });
                (event, fold, loosens)
            }
            _ => unreachable!("release_fix takes a release act"),
        };
        let fix = FixRecord {
            fix_id: req.fix_id,
            act: req.act,
            target_id: record.release_id,
            workspace_id,
            claim_key: String::new(),
            replaced_id: None,
            served_id: None,
            reason: req.reason.to_owned(),
            loosens_guardrail: loosens,
            admin_key_id: admin.key_id,
            admin_person: req.admin_person.clone(),
            lifecycle_event_id: event.envelope.event_id,
            state: FixState::Unconfirmed,
            fixed_at: event.envelope.at.clone(),
            settled_by_key_id: None,
            settled_same_user: None,
            settled_at: None,
            restored_id: None,
            superseded_by: None,
            parent_id: None,
            members: Vec::new(),
        };
        Ok((vec![commit_request(event, fold, None)], fix))
    }

    /// The links a release fix's confirmation adds after `confirmed`: a
    /// loosening withdrawal no person has acknowledged is acknowledged by
    /// the confirming person, another than the admin's own (lane A's
    /// reading of 2026-11-30), so one alert ends, not two.
    pub(super) async fn release_fix_confirmed(
        &self,
        key: &KeyRecord,
        fix: &FixRecord,
        confirmed: &SignedEnvelope,
    ) -> Result<Vec<CommitRequest>, AppError> {
        if fix.act != FixAct::ReleaseWithdraw {
            return Ok(Vec::new());
        }
        let Some(record) = self.journal.release(key.tenant_id, fix.target_id).await? else {
            return Ok(Vec::new());
        };
        if !record.awaits_acknowledgement() {
            return Ok(Vec::new());
        }
        let person = self.counted_person_of(key).await?;
        let event = self.seal(
            Some(confirmed),
            key.tenant_id,
            event_types::WORKSPACE_RELEASE_WITHDRAWAL_ACKNOWLEDGED,
            &key.principal,
            Some(key.key_id),
            json!({
                "release_id": record.release_id.to_string(),
                "workspace_id": record.workspace_id.to_string(),
                "acknowledged_by_key_id": key.key_id.to_string(),
                "acknowledged_by_person": person.as_ref().map(Name::as_str),
                "fix_id": fix.fix_id.to_string(),
            }),
        )?;
        Ok(vec![commit_request(
            event,
            MetadataFold::ReleaseAcknowledged {
                release_id: record.release_id,
                by_key_id: key.key_id,
                by_person: person,
            },
            None,
        )])
    }

    /// The revert of a release fix (ADR-0089 d8; lane A's readings of
    /// 2026-11-30): a re-point ends, and a withdrawn release is published
    /// again, then `admin.fix_reverted`, in one commit sealed on `prev`, the
    /// chain head the caller read before the fix. Either is
    /// [`AppError::FixSuperseded`] once the workspace's `latest` moved on
    /// since the fix: a person's publish there, or another re-point.
    pub(super) async fn revert_release_fix(
        &self,
        key: &KeyRecord,
        fix: &FixRecord,
        same_user: bool,
        prev: Option<&SignedEnvelope>,
    ) -> Result<FixRecord, AppError> {
        let tenant_id = key.tenant_id;
        let record = self
            .journal
            .release(tenant_id, fix.target_id)
            .await?
            .ok_or(AppError::FixSuperseded)?;
        let (current, pointer) = self.node_latest(tenant_id, fix.workspace_id).await?;
        let published = self
            .journal
            .releases(
                tenant_id,
                Some(fix.workspace_id),
                Some(ReleaseState::Published),
            )
            .await?;
        // What `latest` serves now and after the revert, for d6's loosening
        // flag on either revert (the fix-round reading F5 of 2026-12-01;
        // review finding write-10).
        let served_now = self
            .members_of(tenant_id, current.as_ref().map(|c| c.release_id))
            .await?;
        let (event, fold, loosens) = match fix.act {
            FixAct::ReleaseRepoint => {
                if pointer.as_ref().and_then(|p| p.fix_id) != Some(fix.fix_id) {
                    return Err(AppError::FixSuperseded);
                }
                let after = published
                    .iter()
                    .max_by_key(|r| r.published_seq)
                    .map(|r| r.release_id);
                let loosens =
                    loosens_guardrail(&served_now, &self.members_of(tenant_id, after).await?);
                let event = self.seal(
                    prev,
                    tenant_id,
                    event_types::WORKSPACE_RELEASE_REPOINTED,
                    &key.principal,
                    Some(key.key_id),
                    json!({
                        "workspace_id": fix.workspace_id.to_string(),
                        "release_id": null,
                        "fix_id": fix.fix_id.to_string(),
                        "loosens_guardrail": loosens,
                    }),
                )?;
                (
                    event,
                    MetadataFold::ReleasePointerCleared {
                        workspace_id: fix.workspace_id,
                        fix_id: fix.fix_id,
                    },
                    loosens,
                )
            }
            FixAct::ReleaseWithdraw => {
                // Moved on: no longer withdrawn, a later publish on the node,
                // or a re-point set there since the fix; a re-point set
                // before it leaves `latest` where the fix found it (review
                // finding write-3).
                let later = published.iter().any(|r| {
                    r.published_at
                        .as_ref()
                        .is_some_and(|at| at.as_str() > fix.fixed_at.as_str())
                });
                let repointed_since = pointer
                    .as_ref()
                    .is_some_and(|p| p.at.as_str() > fix.fixed_at.as_str());
                if record.state != ReleaseState::Withdrawn || later || repointed_since {
                    return Err(AppError::FixSuperseded);
                }
                // After the reinstatement `latest` is the pointer's, or the
                // newest published release, the reinstated one included.
                let after = match &pointer {
                    Some(p) => Some(p.release_id),
                    None => published
                        .iter()
                        .chain(std::iter::once(&record))
                        .max_by_key(|r| r.published_seq)
                        .map(|r| r.release_id),
                };
                let loosens =
                    loosens_guardrail(&served_now, &self.members_of(tenant_id, after).await?);
                let event = self.seal(
                    prev,
                    tenant_id,
                    event_types::WORKSPACE_RELEASE_REINSTATED,
                    &key.principal,
                    Some(key.key_id),
                    json!({
                        "release_id": record.release_id.to_string(),
                        "workspace_id": record.workspace_id.to_string(),
                        "fix_id": fix.fix_id.to_string(),
                        "loosens_guardrail": loosens,
                    }),
                )?;
                (
                    event,
                    MetadataFold::ReleaseReinstated {
                        release_id: record.release_id,
                    },
                    loosens,
                )
            }
            _ => unreachable!("revert_release_fix takes a release act"),
        };
        let reverted = self.seal(
            Some(&event),
            tenant_id,
            event_types::ADMIN_FIX_REVERTED,
            &key.principal,
            Some(key.key_id),
            json!({
                "fix_id": fix.fix_id.to_string(),
                "same_user": same_user,
                "release_id": record.release_id.to_string(),
                "loosens_guardrail": loosens,
            }),
        )?;
        let at = reverted.envelope.at.clone();
        let links = vec![
            commit_request(event, fold, None),
            commit_request(
                reverted,
                MetadataFold::AdminFixSettled {
                    fix_id: fix.fix_id,
                    state: FixState::Reverted,
                    settled_by_key_id: key.key_id,
                    same_user,
                    restored_id: None,
                    served_id: None,
                },
                None,
            ),
        ];
        match self.commit_requests(links).await {
            Err(StoreError::Backend(_)) if self.release_moved(tenant_id, fix).await? => {
                return Err(AppError::FixSuperseded);
            }
            other => other?,
        };
        Ok(FixRecord {
            state: FixState::Reverted,
            settled_by_key_id: Some(key.key_id),
            settled_same_user: Some(same_user),
            settled_at: Some(at),
            ..fix.clone()
        })
    }

    /// Whether a release fix's effect is no longer what it set: read after
    /// a commit the store refused, to name the refusal.
    async fn release_moved(&self, tenant_id: Uuid, fix: &FixRecord) -> Result<bool, AppError> {
        Ok(match fix.act {
            FixAct::ReleaseRepoint => {
                self.journal
                    .release_pointer(tenant_id, fix.workspace_id)
                    .await?
                    .and_then(|p| p.fix_id)
                    != Some(fix.fix_id)
            }
            _ => self
                .journal
                .release(tenant_id, fix.target_id)
                .await?
                .is_none_or(|r| r.state != ReleaseState::Withdrawn),
        })
    }

    /// The admin release read's gate and journal (A2 of 2026-11-30): an
    /// admin key counting as a person (ADR-0097 d16), a reason of 1 to
    /// [`RELEASE_READ_REASON_MAX_BYTES`] bytes the scan does not veto, and
    /// one `memory.admin_read` naming the releases served and the reason,
    /// with no investigation, since a manifest holds no claim text.
    async fn journal_release_read(
        &self,
        admin: &KeyRecord,
        reason: Option<&str>,
        release_ids: &[Uuid],
    ) -> Result<(), AppError> {
        self.journal_metadata_read(admin, reason, "release", "release_ids", release_ids)
            .await
    }

    /// An admin read of rows that hold no claim text, `what` naming them
    /// (`release`, `import`): the gate and journal of A2 of 2026-11-30, its
    /// one `memory.admin_read` naming the rows served under `ids_field`
    /// (ADR-0089, note of 2026-12-04, for imports).
    pub(super) async fn journal_metadata_read(
        &self,
        admin: &KeyRecord,
        reason: Option<&str>,
        what: &str,
        ids_field: &str,
        ids: &[Uuid],
    ) -> Result<(), AppError> {
        self.admin_read_person(admin).await?;
        let reason = reason.map(str::trim).unwrap_or_default();
        if reason.is_empty() || reason.len() > RELEASE_READ_REASON_MAX_BYTES {
            return Err(AppError::AdminField {
                field: "reason",
                message: format!(
                    "an admin {what} read's reason is 1 to {RELEASE_READ_REASON_MAX_BYTES} bytes"
                ),
            });
        }
        self.scan_veto_only(admin.tenant_id, "reason", reason)?;
        let prev = self.head_event(admin.tenant_id).await?;
        let mut payload = json!({
            "artifact_ids": [],
            "reason": reason,
            "query_digest": null,
            "investigation_id": null,
        });
        payload[ids_field] = json!(ids.iter().map(Uuid::to_string).collect::<Vec<_>>());
        let event = self.seal(
            prev.as_ref(),
            admin.tenant_id,
            event_types::MEMORY_ADMIN_READ,
            &admin.principal,
            Some(admin.key_id),
            payload,
        )?;
        self.commit(event, MetadataFold::AdminRead, None).await?;
        Ok(())
    }

    /// `GET /v2/admin/releases?reason=[&workspace=][&state=]` (ADR-0085
    /// d13; A2 of 2026-11-30): every release of the admin key's tenant, or
    /// of one node, candidates included, journalled as one
    /// `memory.admin_read` with the reason.
    ///
    /// # Errors
    /// A key that is not an admin's or counts as no person, a reason that
    /// is missing, too long or vetoed, and the store's.
    pub async fn admin_releases(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Option<Reference>,
        state: Option<ReleaseState>,
        reason: Option<&str>,
    ) -> Result<Vec<ReleaseRecord>, AppError> {
        let admin = self.admin_caller(bearer.into(), "admin_read").await?.key;
        let node = match &workspace {
            Some(r) => Some(self.resolve(&admin, NamedKind::Workspace, r).await?),
            None => None,
        };
        let listed = self.journal.releases(admin.tenant_id, node, state).await?;
        let ids: Vec<Uuid> = listed.iter().map(|r| r.release_id).collect();
        self.journal_release_read(&admin, reason, &ids).await?;
        Ok(listed)
    }

    /// `GET /v2/admin/releases/{id}?reason=` (ADR-0085 d13; A2 of
    /// 2026-11-30): one release of the tenant with its manifest, overlays
    /// and gate records, journalled as `memory.admin_read`.
    ///
    /// # Errors
    /// As [`Self::admin_releases`]; a release the tenant does not hold.
    pub async fn admin_read_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        release_id: Uuid,
        reason: Option<&str>,
    ) -> Result<ReleaseView, AppError> {
        let admin = self.admin_caller(bearer.into(), "admin_read").await?.key;
        let record = self
            .journal
            .release(admin.tenant_id, release_id)
            .await?
            .ok_or(AppError::NotFound)?;
        self.journal_release_read(&admin, reason, &[release_id])
            .await?;
        let notes = self.notes_of(&record).await?;
        let mut view = self.release_view(record).await?;
        view.notes = Some(notes);
        Ok(view)
    }
}
