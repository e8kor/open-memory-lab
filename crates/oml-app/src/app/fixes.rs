//! The two lifecycle primitives an admin fix reaches (ADR-0089 d16): a
//! demotion, which stops serving a promoted version and returns the tip to
//! the latest earlier promoted, non-demoted version of its claim, keeping
//! every byte (ADR-0009 d5; R4); and an erasure, which takes every version
//! of a claim, empties its body and what derives from it, and destroys its
//! data keys (ADR-0005 d2, amended 2026-11-17).
//!
//! No transport routes either: the one surface is the fix act,
//! `POST /v2/admin/fixes` (ADR-0089 d15, d16), which journals `admin.fix`
//! and plans these in the same transaction; no other entry reaches them
//! (#502).

use serde_json::{Value, json};
use uuid::Uuid;

use std::collections::BTreeSet;

use oml_domain::name::{Name, NamedKind};
use oml_domain::origin::OriginKind;
use oml_domain::valid_time::{ValidEnd, ValidTime, ratified_end};
use oml_domain::{
    MemoryKind, MemoryStatus, Role, SignedEnvelope, UsedBy, VerdictError, check_approval_class,
    check_reviewer, event_types, is_person_reviewer, sha256_digest_string, transition,
};

use super::{
    App, claim_review_policy, commit_request, guardrail_fields, guardrail_payload, kind_fields,
    nfc, valid_time, with_format_fields, with_kind_fields, with_valid_time,
};
use crate::ports::{
    AdmissionEnvelope, Clock, CommitRequest, IdGen, JournalStore, MetadataFold, ScanOutcome,
    Scanner, Signer, StoreError, WebStore,
};
use crate::types::{
    AdminActRecord, AppError, Approval, Bearer, Credential, FixAct, FixRecord, FixState,
    FormatFields, GuardrailFields, KeyRecord, KindFields, MemoryRecord, VersionRef,
};
use oml_domain::access::effective_roles;
use oml_domain::guardrail::GuardrailScope;
use oml_domain::ladder::{FrozenOp, WorkspaceStatus};

/// What the copies an erasure reaches are called in its event, as ADR-0005
/// d4's inventory names them.
const ERASE_COPY_CLASSES: [&str; 5] = [
    "postgres.body",
    "fts",
    "document_passages",
    "telemetry",
    "silver.body",
];

/// A demotion read and sealed, not yet committed.
struct PlannedDemotion {
    event: SignedEnvelope,
    fold: MetadataFold,
    memory: MemoryRecord,
    restored: Option<MemoryRecord>,
}

fn version_ref(m: &MemoryRecord) -> VersionRef {
    VersionRef {
        artifact_id: m.memory_id,
        version: m.version,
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
    /// A demotion of `memory_id` read and sealed, not committed:
    /// The fix act commits it with its `admin.fix`, sealed on `prev`, the
    /// head it read first (ADR-0089 d16).
    async fn plan_demotion(
        &self,
        admin: &KeyRecord,
        memory_id: Uuid,
        prev: Option<&SignedEnvelope>,
    ) -> Result<PlannedDemotion, AppError> {
        let tenant_id = admin.tenant_id;
        let memory = self
            .journal
            .memory(tenant_id, memory_id)
            .await?
            .ok_or(AppError::NotFound)?;
        transition(memory.status, MemoryStatus::Demoted)?;
        // A retirement and a vocabulary version are not demoted: each needs
        // a reading of its own (ADR-0089 d16, note of 2026-11-18).
        if memory.retirement
            || matches!(
                memory.kind,
                MemoryKind::Term | MemoryKind::TermMapping | MemoryKind::VocabRelease
            )
        {
            return Err(AppError::DemoteKindUnsupported {
                kind: memory.kind,
                retirement: memory.retirement,
            });
        }
        let versions = self
            .journal
            .claim_versions(tenant_id, memory.workspace_id, &memory.claim_key)
            .await?;
        let restored = if memory.is_tip {
            versions
                .iter()
                .filter(|v| v.version < memory.version && v.status == MemoryStatus::Promoted)
                .max_by_key(|v| v.version)
                .cloned()
        } else {
            None
        };
        // The version it replaced gets back the end it had before this
        // version's ratification; the event names both, so a rebuild reads
        // them rather than infers them (ADR-0089 d16, note of 2026-11-18).
        let reopened = match memory.replaces {
            Some(r)
                if self
                    .journal
                    .memory(tenant_id, r)
                    .await?
                    .is_some_and(|m| m.status == MemoryStatus::Promoted) =>
            {
                self.journal
                    .valid_until_before(tenant_id, r)
                    .await?
                    .map(|before| (r, before))
            }
            _ => None,
        };
        let event =
            self.demote_event(prev, admin, &memory, restored.as_ref(), reopened.as_ref())?;
        let fold = MetadataFold::MemoryDemoted {
            memory_id,
            restored: restored.as_ref().map(|r| r.memory_id),
            reopened,
        };
        Ok(PlannedDemotion {
            event,
            fold,
            memory,
            restored,
        })
    }

    /// An erasure of the claim `memory_id` is a version of, read and sealed
    /// on `prev`, not committed (ADR-0089 d16), naming `act_id` where a
    /// confirmed shred applies it (ADR-0097 d4).
    async fn plan_erasure(
        &self,
        admin: &KeyRecord,
        memory_id: Uuid,
        prev: Option<&SignedEnvelope>,
        act_id: Option<Uuid>,
    ) -> Result<(SignedEnvelope, MetadataFold, MemoryRecord), AppError> {
        let tenant_id = admin.tenant_id;
        let named = self
            .journal
            .memory(tenant_id, memory_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let versions = self
            .journal
            .claim_versions(tenant_id, named.workspace_id, &named.claim_key)
            .await?;
        // An erase takes every version, so a claim is erased once.
        transition(named.status, MemoryStatus::Erased)?;
        let event = self.erase_event(prev, admin, &named, &versions, act_id)?;
        let fold = MetadataFold::ClaimErased {
            memory_ids: versions.iter().map(|v| v.memory_id).collect(),
        };
        Ok((event, fold, named))
    }

    /// `lifecycle.demote` of `memory`, returning `restored` (ADR-0089 d16;
    /// event-catalog.md), sealed on `prev` under the admin's key, so the
    /// fix act can chain it after its `admin.fix`.
    fn demote_event(
        &self,
        prev: Option<&SignedEnvelope>,
        admin: &KeyRecord,
        memory: &MemoryRecord,
        restored: Option<&MemoryRecord>,
        reopened: Option<&(Uuid, Option<ValidEnd>)>,
    ) -> Result<SignedEnvelope, AppError> {
        self.seal(
            prev,
            admin.tenant_id,
            event_types::LIFECYCLE_DEMOTE,
            &admin.principal,
            Some(admin.key_id),
            json!({
                "artifact_id": memory.memory_id.to_string(),
                "version": memory.version,
                "workspace_id": memory.workspace_id.to_string(),
                "claim_key": memory.claim_key,
                "restored_artifact_id": restored.map(|r| r.memory_id.to_string()),
                "restored_version": restored.map(|r| r.version),
                "reopened_artifact_id": reopened.map(|(id, _)| id.to_string()),
                "restored_valid_until": reopened.and_then(|(_, end)| end.as_ref().map(ValidEnd::as_str)),
                "demoted_by_key_id": admin.key_id.to_string(),
            }),
        )
    }

    /// `lifecycle.erase` naming `named` and every version of its claim
    /// (ADR-0089 d16; event-catalog.md), sealed on `prev` under the admin's
    /// key.
    fn erase_event(
        &self,
        prev: Option<&SignedEnvelope>,
        admin: &KeyRecord,
        named: &MemoryRecord,
        versions: &[MemoryRecord],
        act_id: Option<Uuid>,
    ) -> Result<SignedEnvelope, AppError> {
        let payload = json!({
                "artifact_id": named.memory_id.to_string(),
                "version": named.version,
                "workspace_id": named.workspace_id.to_string(),
                "claim_key": named.claim_key,
                "artifact_ids": versions
                    .iter()
                    .map(|v| Value::from(v.memory_id.to_string()))
                    .collect::<Vec<_>>(),
                "dek_destroyed": true,
                "copy_classes": ERASE_COPY_CLASSES,
                "erased_by_key_id": admin.key_id.to_string(),
        });
        self.seal(
            prev,
            admin.tenant_id,
            event_types::LIFECYCLE_ERASE,
            &admin.principal,
            Some(admin.key_id),
            match act_id {
                Some(act_id) => super::admin_acts::with_act_id(payload, act_id),
                None => payload,
            },
        )
    }
}

/// The longest a fix's reason is, in bytes, as an investigation's is.
pub const FIX_REASON_MAX_BYTES: usize = 1024;

/// The principal of the reserved per-tenant server key a revert's restored
/// version is authored by (ADR-0089 d8, d17 c5).
pub const SERVER_KEY_PRINCIPAL: &str = "oml:server";

/// An admin's fix request (ADR-0089 d2, d15): the act, the version it
/// names, the reason, and for an edit the new body and title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixRequest {
    pub act: FixAct,
    pub target: Uuid,
    pub reason: String,
    /// An edit's body; refused on every other act.
    pub body: Option<String>,
    /// An edit's title, where its format takes one; refused on every
    /// other act.
    pub title: Option<String>,
}

/// What an admin's fix act took (ADR-0089 d2; ADR-0097 d4): a fix and the
/// admin act it rides, or, for an erase of a version that is not promoted
/// outside `sole_admin`, the pending shred act alone, with no fix record
/// (ADR-0097, amendment of 2026-11-27, answer 5).
#[derive(Debug, Clone, PartialEq)]
pub enum FixOutcome {
    Fixed {
        fix: Box<FixRecord>,
        act: AdminActRecord,
    },
    ShredPending(AdminActRecord),
}

impl FixOutcome {
    /// The fix record, where the act made one.
    #[must_use]
    pub fn fix(&self) -> Option<&FixRecord> {
        match self {
            FixOutcome::Fixed { fix, .. } => Some(&**fix),
            FixOutcome::ShredPending(_) => None,
        }
    }

    /// The admin act the fix rides.
    #[must_use]
    pub fn act(&self) -> &AdminActRecord {
        match self {
            FixOutcome::Fixed { act, .. } | FixOutcome::ShredPending(act) => act,
        }
    }
}

/// A fix as a person's reviewer key reads it (ADR-0089 d15): never the
/// admin's key, principal or user, and whether this key may confirm or
/// revert it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedFix {
    pub fix: FixRecord,
    /// Whether this key may confirm it: false when it acts for the
    /// admin's own person and the strict rule holds (ADR-0089, amendment
    /// of 2026-11-18; #490).
    pub settles: bool,
}

/// Whether an instruction-class version leaves service or changes: what
/// sets `loosens_guardrail` (ADR-0089 d6, d17 c7).
fn instruction(m: &MemoryRecord) -> bool {
    m.kind.class().needs_person()
}

/// The reserved server key's id in `tenant_id`: one per tenant, derived
/// from the tenant's id so every replica finds the same one.
pub(super) fn server_key_id(tenant_id: Uuid) -> Uuid {
    reserved_key_id(b"oml:server-key\0", tenant_id)
}

/// The principal of the tenant's reserved server issuer (ADR-0097 d18).
pub const SERVER_ISSUER_PRINCIPAL: &str = "oml:server-issuer";

/// The tenant's reserved server issuer's id, derived as the server key's is
/// (ADR-0097 d18): the issuer of the four session-key shapes.
#[must_use]
pub fn server_issuer_id(tenant_id: Uuid) -> Uuid {
    reserved_key_id(b"oml:server-issuer\0", tenant_id)
}

fn reserved_key_id(salt: &[u8], tenant_id: Uuid) -> Uuid {
    use sha2::{Digest, Sha256};
    let digest = Sha256::new()
        .chain_update(salt)
        .chain_update(tenant_id.as_bytes())
        .finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // RFC 9562 version 8 (custom) and the RFC variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/admin/fixes {act, target, reason}`: an admin key used by a
    /// person takes a marked break-glass fix that serves at once (ADR-0089
    /// d1-d4, d16). One commit journals the lifecycle event the act causes
    /// and then `admin.fix` naming it. Refusals, before anything is
    /// journalled: an admin key not used by a person,
    /// [`AppError::FixRequiresPerson`]; a reason empty or over
    /// [`FIX_REASON_MAX_BYTES`], or a body or title on an act that takes
    /// none, [`AppError::AdminField`]; a reason the scan vetoes; a demotion
    /// of a version that is not approved, [`AppError::FixTargetNotPromoted`];
    /// an edit or retirement of a
    /// version that is not the served tip, [`AppError::TipConflict`], or in
    /// a frozen workspace, [`AppError::WorkspaceFrozen`]; an edit whose body
    /// the scan vetoes or would hold, [`AppError::ScanVeto`] or
    /// [`AppError::FixScanHold`].
    ///
    /// # Errors
    /// The refusals above, a key that is not an admin's, and the store's.
    pub async fn admin_fix(
        &self,
        bearer: impl Into<Bearer<'_>>,
        req: &FixRequest,
    ) -> Result<FixOutcome, AppError> {
        let admin = self.admin_caller(bearer.into(), "fix").await?.key;
        if admin.used_by != UsedBy::Person {
            return Err(AppError::FixRequiresPerson {
                reason: "not_used_by_person",
            });
        }
        // The admin's person is known, so the settlement rule compares a
        // person and never an absence of one; it is recorded on the fix and
        // compared at the settlement, never the key's link as it stands
        // then. A link still pending acts for no one (ADR-0089 and ADR-0085
        // d16, the operator's decisions of 2026-11-19).
        let Some(admin_person) = self.counted_person_of(&admin).await? else {
            return Err(AppError::FixRequiresPerson { reason: "unlinked" });
        };
        let admin_person = &admin_person;
        let reason = req.reason.trim();
        if reason.is_empty() || reason.len() > FIX_REASON_MAX_BYTES {
            return Err(AppError::AdminField {
                field: "/reason",
                message: format!("a fix's reason is 1 to {FIX_REASON_MAX_BYTES} bytes"),
            });
        }
        if req.act != FixAct::Edit {
            if req.body.is_some() {
                return Err(AppError::AdminField {
                    field: "/body",
                    message: "only an edit carries a body".to_owned(),
                });
            }
            if req.title.is_some() {
                return Err(AppError::AdminField {
                    field: "/title",
                    message: "only an edit carries a title".to_owned(),
                });
            }
        }
        self.scan_veto_only(admin.tenant_id, "reason", reason)?;
        let fix_id = self.ids.new_id();
        let prev = self.head_event(admin.tenant_id).await?;
        // Every fix rides an admin act, first in its chain: a content fix
        // is narrowing and keeps ADR-0089's settlement; an erase is its own
        // class, whose shred waits on a second admin person outside
        // `sole_admin` (ADR-0097 d2, d3, d4).
        let act = self
            .begin_admin_act(
                &admin,
                if req.act == FixAct::Erase {
                    oml_domain::admin_act::AdminActKind::Erase
                } else {
                    oml_domain::admin_act::AdminActKind::Fix
                },
                json!({
                    "fix_id": fix_id.to_string(),
                    "act": req.act.as_str(),
                    "target": req.target.to_string(),
                }),
                Some(reason),
                if req.act.on_release() {
                    json!({ "release_id": req.target.to_string() })
                } else if req.act == FixAct::ImportRollback {
                    json!({ "import_id": req.target.to_string() })
                } else {
                    json!({ "memory_id": req.target.to_string() })
                },
                prev.as_ref(),
            )
            .await?;
        let act_id = act.act_id();
        let shred_waits = act.pending();
        let act_record = act.record.clone();
        let (act_event, act_fold) = act.link();
        let prev = Some(act_event.clone());
        let (links, fix) = match req.act {
            FixAct::Demote => {
                self.demote_fix(
                    &admin,
                    admin_person,
                    req.target,
                    prev.as_ref(),
                    fix_id,
                    reason,
                )
                .await?
            }
            FixAct::Erase if shred_waits => {
                // The demotion half at once, the shred at the confirmation
                // (ADR-0097 d4). A target that is not a promoted version has
                // nothing to demote: the act waits on its shred alone, with
                // no fix record (amendment of 2026-11-27, answer 5).
                let named = self
                    .journal
                    .memory(admin.tenant_id, req.target)
                    .await?
                    .ok_or(AppError::NotFound)?;
                transition(named.status, MemoryStatus::Erased)?;
                if named.status != MemoryStatus::Promoted {
                    self.commit_requests(vec![commit_request(act_event, act_fold, None)])
                        .await?;
                    return Ok(FixOutcome::ShredPending(act_record));
                }
                self.erase_demotion(&admin, admin_person, &named, prev.as_ref(), fix_id, reason)
                    .await?
            }
            FixAct::Erase => {
                let (event, fold, named) = self
                    .plan_erasure(&admin, req.target, prev.as_ref(), None)
                    .await?;
                let fix = FixRecord {
                    fix_id,
                    act: FixAct::Erase,
                    target_id: named.memory_id,
                    workspace_id: named.workspace_id,
                    claim_key: named.claim_key.clone(),
                    replaced_id: Some(named.memory_id),
                    served_id: None,
                    reason: reason.to_owned(),
                    loosens_guardrail: instruction(&named),
                    admin_key_id: admin.key_id,
                    admin_person: admin_person.clone(),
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
                (vec![commit_request(event, fold, None)], fix)
            }
            FixAct::Edit | FixAct::Retire => {
                self.rewrite_fix(&admin, admin_person, req, prev.as_ref(), fix_id, reason)
                    .await?
            }
            FixAct::ImportRollback => {
                self.import_rollback_fix(
                    &admin,
                    admin_person,
                    req.target,
                    act_id,
                    prev.as_ref(),
                    fix_id,
                    reason,
                )
                .await?
            }
            FixAct::ReleaseWithdraw | FixAct::ReleaseRepoint => {
                self.release_fix(
                    &super::release_fixes::ReleaseFixAct {
                        admin: &admin,
                        admin_person,
                        act: req.act,
                        target: req.target,
                        fix_id,
                        act_id,
                        reason,
                    },
                    prev.as_ref(),
                )
                .await?
            }
        };
        // An import rollback whose members all stood still has no lifecycle
        // event of its own: its admin.fix follows the act's.
        let last = links
            .last()
            .map(|l| &l.event)
            .or(prev.as_ref())
            .expect("a fix's lifecycle event");
        let mut payload = json!({
            "act_id": act_id.to_string(),
            "fix_id": fix.fix_id.to_string(),
            "act": fix.act.as_str(),
            "targets": [fix.target_id.to_string()],
            "workspace_id": fix.workspace_id.to_string(),
            "claim_key": fix.claim_key,
            "replaced_artifact_id": fix.replaced_id.map(|id| id.to_string()),
            "served_artifact_id": fix.served_id.map(|id| id.to_string()),
            "reason": fix.reason,
            "loosens_guardrail": fix.loosens_guardrail,
            "lifecycle_event_id": fix.lifecycle_event_id.to_string(),
            "admin_person": fix.admin_person.as_str(),
        });
        if fix.act == FixAct::ImportRollback {
            payload["members"] = json!(fix.members);
        }
        let fix_event = self.seal(
            Some(last),
            admin.tenant_id,
            event_types::ADMIN_FIX,
            &admin.principal,
            Some(admin.key_id),
            payload,
        )?;
        let fix = FixRecord {
            fixed_at: fix_event.envelope.at.clone(),
            ..fix
        };
        let mut links = std::iter::once(commit_request(act_event, act_fold, None))
            .chain(links)
            .collect::<Vec<_>>();
        links.push(commit_request(
            fix_event,
            MetadataFold::AdminFixRecorded(Box::new(fix.clone())),
            None,
        ));
        // A production fix that loosens a guardrail is offensive narrowing:
        // loud at once, to every admin person and every reviewer person of
        // the fix's workspace, in the fix's own commit (ADR-0097 d20, d24).
        // A published release is production wherever it sits (ADR-0085 D1).
        let production = fix.act.on_release()
            || self
                .journal
                .workspace(admin.tenant_id, fix.workspace_id)
                .await?
                .is_some_and(|w| w.status != WorkspaceStatus::Development);
        if fix.loosens_guardrail && production {
            let detail = json!({
                "act": act.record.act.as_str(),
                "target": act.record.target,
                "actor_person": act.record.actor_person.as_ref().map(Name::as_str),
                "loosens_guardrail": true,
            });
            let spec = self
                .offensive_notice(
                    admin.tenant_id,
                    &act.record.target,
                    Some(fix.workspace_id),
                    detail,
                )
                .await?;
            let prev = links
                .last()
                .map(|r| r.event.clone())
                .expect("the fix's event");
            let (event, fold) = self.notice_link(&prev, Some(act_id), spec)?;
            links.push(commit_request(event, fold, None));
        }
        match self.commit_requests(links).await {
            // A member's claim moved while the rollback was planned.
            Err(StoreError::TipMoved { .. }) if fix.act == FixAct::ImportRollback => {
                return Err(AppError::TipConflict { current_tip: None });
            }
            Err(StoreError::TipMoved { .. }) if !fix.act.on_release() => {
                return Err(AppError::TipConflict {
                    current_tip: self
                        .journal
                        .claim_tip(admin.tenant_id, fix.workspace_id, &fix.claim_key)
                        .await?
                        .as_ref()
                        .map(version_ref),
                });
            }
            other => other?,
        };
        self.observer
            .admin_fix(fix.act.as_str(), fix.loosens_guardrail);
        // An admin withdraws "as a fix under the same rule" (ADR-0085 d9),
        // so it counts as a withdrawal too (d12; review finding write-5).
        if fix.act == FixAct::ReleaseWithdraw {
            self.observer.release_withdrawn(fix.loosens_guardrail);
        }
        Ok(FixOutcome::Fixed {
            fix: Box::new(fix),
            act: act_record,
        })
    }

    /// An import rollback (ADR-0089 d2; decision 7 of 2026-11-29; lane E's
    /// readings of 2026-11-30; #472): each version the import recorded, as
    /// the head the act read stands. A promoted tip whose key the import
    /// created is retired, one that replaced a tip is demoted, each as a
    /// member fix of its own sealed on `prev`; a held version is marked
    /// `import_rolled_back`; a promoted version no longer its claim's tip is
    /// left, `superseded`; any other is `skipped`. A running import is
    /// [`AppError::AdminField`] on `/target`; another tenant's or none is
    /// [`AppError::NotFound`].
    #[allow(
        clippy::too_many_arguments,
        reason = "one fix act's inputs, as the other fix kinds take them"
    )]
    async fn import_rollback_fix(
        &self,
        admin: &KeyRecord,
        admin_person: &Name,
        import_id: Uuid,
        act_id: Uuid,
        prev: Option<&SignedEnvelope>,
        fix_id: Uuid,
        reason: &str,
    ) -> Result<(Vec<CommitRequest>, FixRecord), AppError> {
        let tenant_id = admin.tenant_id;
        let import = self
            .journal
            .import_record(tenant_id, import_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if import.state == oml_domain::import::ImportState::Running {
            return Err(AppError::AdminField {
                field: "/target",
                message: "import_running: the import has not ended".to_owned(),
            });
        }
        let mut links: Vec<CommitRequest> = Vec::new();
        let mut last = prev.cloned();
        let mut members = Vec::new();
        let mut loosens = false;
        for written in self.journal.import_members(tenant_id, import_id).await? {
            let Some(m) = self.journal.memory(tenant_id, written.memory_id).await? else {
                continue;
            };
            let member = |outcome: &str, fix_id: Option<Uuid>, state: Option<&str>| {
                crate::types::FixMember {
                    memory_id: m.memory_id,
                    claim_key: m.claim_key.clone(),
                    outcome: outcome.to_owned(),
                    fix_id,
                    state: state.map(ToOwned::to_owned),
                }
            };
            let act = match m.status {
                MemoryStatus::Held => {
                    members.push(member("marked", None, None));
                    continue;
                }
                MemoryStatus::Promoted if !m.is_tip => {
                    members.push(member("superseded", None, None));
                    continue;
                }
                MemoryStatus::Promoted if written.outcome == "new" => FixAct::Retire,
                MemoryStatus::Promoted => FixAct::Demote,
                other => {
                    members.push(member("skipped", None, Some(other.as_str())));
                    continue;
                }
            };
            let member_id = self.ids.new_id();
            let taken = if act == FixAct::Retire {
                self.rewrite_fix(
                    admin,
                    admin_person,
                    &FixRequest {
                        act,
                        target: m.memory_id,
                        reason: reason.to_owned(),
                        body: None,
                        title: None,
                    },
                    last.as_ref(),
                    member_id,
                    reason,
                )
                .await
            } else {
                self.demote_fix(
                    admin,
                    admin_person,
                    m.memory_id,
                    last.as_ref(),
                    member_id,
                    reason,
                )
                .await
            };
            // A member the act cannot take is skipped and named with why,
            // and the rest of the import is still rolled back: decision 7
            // rejects refusing the whole rollback for one member (the
            // fix-round reading of 2026-12-01). The store's failures and a
            // moved head still refuse the act.
            let (member_links, fix) = match taken {
                Ok(taken) => taken,
                Err(e) => match unrollable(&e) {
                    Some(why) => {
                        members.push(member("skipped", None, Some(why)));
                        continue;
                    }
                    None => return Err(e),
                },
            };
            let fix = FixRecord {
                parent_id: Some(fix_id),
                ..fix
            };
            let tail = member_links
                .last()
                .map(|l| l.event.clone())
                .or(last.clone());
            let event = self.seal(
                tail.as_ref(),
                tenant_id,
                event_types::ADMIN_FIX,
                &admin.principal,
                Some(admin.key_id),
                json!({
                    "act_id": act_id.to_string(),
                    "fix_id": fix.fix_id.to_string(),
                    "parent_fix_id": fix_id.to_string(),
                    "act": fix.act.as_str(),
                    "targets": [fix.target_id.to_string()],
                    "workspace_id": fix.workspace_id.to_string(),
                    "claim_key": fix.claim_key,
                    "replaced_artifact_id": fix.replaced_id.map(|id| id.to_string()),
                    "served_artifact_id": fix.served_id.map(|id| id.to_string()),
                    "reason": fix.reason,
                    "loosens_guardrail": fix.loosens_guardrail,
                    "lifecycle_event_id": fix.lifecycle_event_id.to_string(),
                    "admin_person": fix.admin_person.as_str(),
                }),
            )?;
            loosens |= fix.loosens_guardrail;
            members.push(member(
                if act == FixAct::Retire {
                    "retired"
                } else {
                    "demoted"
                },
                Some(member_id),
                None,
            ));
            last = Some(event.clone());
            let fix = FixRecord {
                fixed_at: event.envelope.at.clone(),
                ..fix
            };
            links.extend(member_links);
            links.push(commit_request(
                event,
                MetadataFold::AdminFixRecorded(Box::new(fix)),
                None,
            ));
        }
        let first = links
            .first()
            .map(|l| &l.event)
            .or(prev)
            .ok_or_else(|| AppError::Store(StoreError::Backend("no act event".to_owned())))?;
        let fix = FixRecord {
            fix_id,
            act: FixAct::ImportRollback,
            target_id: import_id,
            workspace_id: import.target_workspace_id,
            claim_key: String::new(),
            replaced_id: None,
            served_id: None,
            reason: reason.to_owned(),
            loosens_guardrail: loosens,
            admin_key_id: admin.key_id,
            admin_person: admin_person.clone(),
            lifecycle_event_id: first.envelope.event_id,
            state: FixState::Unconfirmed,
            fixed_at: first.envelope.at.clone(),
            settled_by_key_id: None,
            settled_same_user: None,
            settled_at: None,
            restored_id: None,
            superseded_by: None,
            parent_id: None,
            members,
        };
        Ok((links, fix))
    }

    /// An erase's demotion half (ADR-0097 d4): every promoted version of
    /// `named`'s claim demoted in one chain, the earlier ones first and the
    /// tip last, so none is restored and the claim serves nothing while its
    /// shred waits; every byte is kept. A retirement is not demoted, as no
    /// demotion takes one, and a vocabulary claim is
    /// [`AppError::DemoteKindUnsupported`], as its demotion is (ADR-0089
    /// d16, note of 2026-11-18).
    async fn erase_demotion(
        &self,
        admin: &KeyRecord,
        admin_person: &Name,
        named: &MemoryRecord,
        prev: Option<&SignedEnvelope>,
        fix_id: Uuid,
        reason: &str,
    ) -> Result<(Vec<CommitRequest>, FixRecord), AppError> {
        if matches!(
            named.kind,
            MemoryKind::Term | MemoryKind::TermMapping | MemoryKind::VocabRelease
        ) {
            return Err(AppError::DemoteKindUnsupported {
                kind: named.kind,
                retirement: named.retirement,
            });
        }
        let mut promoted: Vec<MemoryRecord> = self
            .journal
            .claim_versions(admin.tenant_id, named.workspace_id, &named.claim_key)
            .await?
            .into_iter()
            .filter(|v| v.status == MemoryStatus::Promoted && !v.retirement)
            .collect();
        promoted.sort_by_key(|v| (v.is_tip, v.version));
        let mut links = Vec::new();
        let mut last = prev.cloned();
        for version in &promoted {
            let event = self.demote_event(last.as_ref(), admin, version, None, None)?;
            last = Some(event.clone());
            links.push(commit_request(
                event,
                MetadataFold::MemoryDemoted {
                    memory_id: version.memory_id,
                    restored: None,
                    reopened: None,
                },
                None,
            ));
        }
        let first = links.first().map(|l| l.event.envelope.clone()).ok_or(
            AppError::FixTargetNotPromoted {
                status: named.status,
            },
        )?;
        let fix = FixRecord {
            fix_id,
            act: FixAct::Erase,
            target_id: named.memory_id,
            workspace_id: named.workspace_id,
            claim_key: named.claim_key.clone(),
            replaced_id: Some(named.memory_id),
            served_id: None,
            reason: reason.to_owned(),
            loosens_guardrail: promoted.iter().any(|v| v.is_tip && instruction(v)),
            admin_key_id: admin.key_id,
            admin_person: admin_person.clone(),
            lifecycle_event_id: first.event_id,
            state: FixState::Unconfirmed,
            fixed_at: first.at,
            settled_by_key_id: None,
            settled_same_user: None,
            settled_at: None,
            restored_id: None,
            superseded_by: None,
            parent_id: None,
            members: Vec::new(),
        };
        Ok((links, fix))
    }

    /// The shred a confirmed erase applies (ADR-0097 d4): the claim's
    /// erasure as it stands now, sealed on `prev` under the confirming
    /// admin's key and naming the act.
    pub(crate) async fn confirmed_shred(
        &self,
        admin: &KeyRecord,
        memory_id: Uuid,
        prev: &SignedEnvelope,
        act_id: Uuid,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let (event, fold, _) = self
            .plan_erasure(admin, memory_id, Some(prev), Some(act_id))
            .await?;
        Ok((event, fold))
    }

    /// A demotion as a fix: only an approved version (ADR-0089 d16). The
    /// claim's last one is demoted too: its key is then released and a new
    /// claim continues its numbers (O8 of 2026-11-19).
    async fn demote_fix(
        &self,
        admin: &KeyRecord,
        admin_person: &Name,
        target: Uuid,
        prev: Option<&SignedEnvelope>,
        fix_id: Uuid,
        reason: &str,
    ) -> Result<(Vec<CommitRequest>, FixRecord), AppError> {
        let memory = self
            .journal
            .memory(admin.tenant_id, target)
            .await?
            .ok_or(AppError::NotFound)?;
        if memory.status != MemoryStatus::Promoted {
            return Err(AppError::FixTargetNotPromoted {
                status: memory.status,
            });
        }
        let planned = self.plan_demotion(admin, target, prev).await?;
        let m = &planned.memory;
        let fix = FixRecord {
            fix_id,
            act: FixAct::Demote,
            target_id: m.memory_id,
            workspace_id: m.workspace_id,
            claim_key: m.claim_key.clone(),
            replaced_id: Some(m.memory_id),
            served_id: planned.restored.as_ref().map(|r| r.memory_id),
            reason: reason.to_owned(),
            // A served instruction-class tip taken out of service
            // (ADR-0089 d17 c7).
            loosens_guardrail: m.is_tip && instruction(m),
            admin_key_id: admin.key_id,
            admin_person: admin_person.clone(),
            lifecycle_event_id: planned.event.envelope.event_id,
            state: FixState::Unconfirmed,
            fixed_at: planned.event.envelope.at.clone(),
            settled_by_key_id: None,
            settled_same_user: None,
            settled_at: None,
            restored_id: None,
            superseded_by: None,
            parent_id: None,
            members: Vec::new(),
        };
        Ok((vec![commit_request(planned.event, planned.fold, None)], fix))
    }

    /// An edit or a retirement as a fix: a successor of the served tip
    /// written by the admin key, scanned as its kind requires, and promoted
    /// in the same commit (ADR-0089 d2, d4, d12).
    async fn rewrite_fix(
        &self,
        admin: &KeyRecord,
        admin_person: &Name,
        req: &FixRequest,
        prev: Option<&SignedEnvelope>,
        fix_id: Uuid,
        reason: &str,
    ) -> Result<(Vec<CommitRequest>, FixRecord), AppError> {
        let tenant_id = admin.tenant_id;
        let target = self
            .journal
            .memory(tenant_id, req.target)
            .await?
            .ok_or(AppError::NotFound)?;
        if target.status != MemoryStatus::Promoted || !target.is_tip {
            return Err(AppError::TipConflict {
                current_tip: self
                    .journal
                    .claim_tip(tenant_id, target.workspace_id, &target.claim_key)
                    .await?
                    .as_ref()
                    .map(version_ref),
            });
        }
        let retirement = req.act == FixAct::Retire;
        if retirement && target.kind == MemoryKind::Term {
            return Err(AppError::TermRetirement);
        }
        // In a frozen workspace an admin demotes and erases, and never edits
        // or retires (ADR-0089 d12).
        self.refuse_frozen(tenant_id, target.workspace_id, FrozenOp::Write)
            .await?;
        let body = if retirement {
            nfc(reason)
        } else {
            nfc(req.body.as_deref().ok_or(AppError::AdminField {
                field: "/body",
                message: "an edit carries the new body".to_owned(),
            })?)
        };
        let kind = target.kind;
        let media_type = if retirement {
            "text/plain".to_owned()
        } else {
            target.format.media_type.clone()
        };
        let title = if retirement {
            None
        } else {
            req.title.clone().or_else(|| target.format.title.clone())
        };
        let (format, parsed) =
            self.capture_format(kind, Some(&media_type), title.as_deref(), &body, retirement)?;
        let guardrail = if retirement {
            None
        } else {
            guardrail_fields(
                kind,
                false,
                target.guardrail.as_ref().map(|g| g.severity),
                target.guardrail.as_ref().and_then(|g| g.rule.as_ref()),
                &body,
            )?
        };
        let (admitted_fields, _) = kind_fields(
            kind,
            retirement,
            true,
            if retirement {
                None
            } else {
                target.kind_fields.as_deref()
            },
            Some(&target.claim_key),
            &body,
            &media_type,
        )?;
        self.scan_kind_fields(tenant_id, admitted_fields.as_ref())?;
        // The scan its kind requires: a veto refuses the edit, and a finding
        // that would hold it refuses it as a fix, since a fix serves at
        // once (ADR-0089 d4, d17 c6).
        let (outcome, found) = self.scanner.assess(&AdmissionEnvelope {
            tenant_id,
            kind: kind.as_str(),
            body: &body,
        });
        let mut scan_finding = match outcome {
            ScanOutcome::Pass => None,
            ScanOutcome::Hold(reason) => Some(reason),
            ScanOutcome::Veto(reason) => return Err(AppError::ScanVeto(reason)),
        };
        let mut findings = self.admitted(&found, "/body".to_owned());
        self.scan_derived(
            tenant_id,
            kind,
            &format,
            &parsed,
            &mut scan_finding,
            &mut findings,
        )?;
        if let Some(finding) = scan_finding {
            return Err(AppError::FixScanHold { finding });
        }
        let valid = valid_time(None, None, kind, retirement)?;
        let successor = self
            .fix_version(
                admin,
                &target,
                FixVersion {
                    kind,
                    body,
                    format,
                    guardrail,
                    kind_fields: admitted_fields.map(Box::new),
                    valid,
                    retirement,
                    derives_from: vec![target.memory_id],
                    lineage: (vec![], vec![]),
                },
            )
            .await?;
        let submitted = self.submission_event(prev, admin, &successor, &target, fix_id)?;
        let promoted = self.fix_promotion(
            &submitted,
            &successor,
            &target,
            Approval {
                used_by: UsedBy::Person,
                same_user: Some(false),
                // An admin's edit is served as the fix marks it, used by a
                // person, as instruction_approvals read it before #460.
                person: Some(true),
                at: submitted.envelope.at.clone(),
                fix: None,
            },
            None,
        )?;
        let loosens = instruction(&target);
        let fix = FixRecord {
            fix_id,
            act: req.act,
            target_id: target.memory_id,
            workspace_id: target.workspace_id,
            claim_key: target.claim_key.clone(),
            replaced_id: Some(target.memory_id),
            served_id: Some(successor.memory_id),
            reason: reason.to_owned(),
            loosens_guardrail: loosens,
            admin_key_id: admin.key_id,
            admin_person: admin_person.clone(),
            lifecycle_event_id: promoted.0.envelope.event_id,
            state: FixState::Unconfirmed,
            fixed_at: promoted.0.envelope.at.clone(),
            settled_by_key_id: None,
            settled_same_user: None,
            settled_at: None,
            restored_id: None,
            superseded_by: None,
            parent_id: None,
            members: Vec::new(),
        };
        let mut held = commit_request(
            submitted,
            MetadataFold::MemoryHeld {
                memory: successor,
                enqueue: true,
                findings: findings.into(),
                imported: None,
            },
            None,
        );
        held.written = Some(crate::ports::Written {
            author_account: admin.user,
            starts_chain: false,
        });
        Ok((
            vec![held, commit_request(promoted.0, promoted.1, None)],
            fix,
        ))
    }

    /// A new version of `replaced`'s claim, the next ordinal, held until the
    /// promotion that commits with it.
    async fn fix_version(
        &self,
        author: &KeyRecord,
        replaced: &MemoryRecord,
        v: FixVersion,
    ) -> Result<MemoryRecord, AppError> {
        let state = self
            .journal
            .claim_key_state(author.tenant_id, replaced.workspace_id, &replaced.claim_key)
            .await?;
        let version = state
            .greatest_version
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                StoreError::Backend(format!(
                    "claim_key {:?} has no next ordinal",
                    replaced.claim_key
                ))
            })?;
        let mut principals = BTreeSet::from([author.principal.clone()]);
        let mut key_ids = BTreeSet::from([author.key_id]);
        principals.extend(replaced.lineage_principals.iter().cloned());
        key_ids.extend(replaced.lineage_key_ids.iter().copied());
        principals.extend(v.lineage.0);
        key_ids.extend(v.lineage.1);
        let body_digest = sha256_digest_string(v.body.as_bytes());
        Ok(MemoryRecord {
            decided_at: None,
            memory_id: self.ids.new_id(),
            tenant_id: author.tenant_id,
            workspace_id: replaced.workspace_id,
            claim_key: replaced.claim_key.clone(),
            version,
            kind: v.kind,
            body_bytes: v.body.len() as u64,
            body: v.body,
            body_digest,
            status: MemoryStatus::Held,
            is_tip: false,
            promoted_at: None,
            retirement: v.retirement,
            replaces: Some(replaced.memory_id),
            author_principal: author.principal.clone(),
            author_key_id: author.key_id,
            author_person: self.counted_person_of(author).await?,
            derives_from: v.derives_from,
            lineage_principals: principals.into_iter().collect(),
            lineage_key_ids: key_ids.into_iter().collect(),
            scan_finding: None,
            scanned_under: self.scanner.version().map(str::to_owned),
            created_at: self.clock.now(),
            guardrail: v.guardrail,
            kind_fields: v.kind_fields,
            valid: Box::new(v.valid),
            anchor: None,
            origin_kind: Some(OriginKind::Manual),
            source_check: None,
            approval: None,
            format: Box::new(v.format),
        })
    }

    /// `submission.remember` of a fix's version, by `author`, naming the fix
    /// (event-catalog.md; `provenance: admin_fix`).
    fn submission_event(
        &self,
        prev: Option<&SignedEnvelope>,
        author: &KeyRecord,
        m: &MemoryRecord,
        replaced: &MemoryRecord,
        fix_id: Uuid,
    ) -> Result<SignedEnvelope, AppError> {
        let mut payload = json!({
            "artifact_id": m.memory_id.to_string(),
            "workspace_id": m.workspace_id.to_string(),
            "claim_key": m.claim_key,
            "version": m.version,
            "kind": m.kind.as_str(),
            "plaintext_digest": m.body_digest,
            "body_bytes": m.body_bytes,
            "ciphertext_digest": Value::Null,
            "attachments": [],
            "derives_from": m.derives_from.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "anchor": Value::Null,
            "origin": m.origin_kind.unwrap_or(OriginKind::Manual).to_json(),
            "provenance": "admin_fix",
            "fix_id": fix_id.to_string(),
            "simulation_id": Value::Null,
            "replaces": {
                "artifact_id": replaced.memory_id.to_string(),
                "version": replaced.version,
            },
            "retirement": m.retirement,
            "scan": {
                "result": "pass",
                "scanner_version": self.scanner.version(),
                "finding": Value::Null,
            },
        });
        guardrail_payload(&mut payload, m.guardrail.as_deref())?;
        let mut payload = with_kind_fields(payload, m.kind_fields.as_deref());
        with_valid_time(&mut payload, &m.valid);
        with_format_fields(&mut payload, &m.format);
        self.seal(
            prev,
            author.tenant_id,
            event_types::SUBMISSION_REMEMBER,
            &author.principal,
            Some(author.key_id),
            payload,
        )
    }

    /// The promotion of a fix's version over `replaced`, sealed by the
    /// server on `prev`: `lifecycle.supersede` when `replaced` is the served
    /// tip, `lifecycle.promote` when the claim serves no version
    /// (ADR-0025 d10). `ratification` names the verdict that promotes it, a
    /// revert's; an admin's edit has none and names its `admin.fix`.
    fn fix_promotion(
        &self,
        prev: &SignedEnvelope,
        m: &MemoryRecord,
        replaced: &MemoryRecord,
        approval: Approval,
        ratification: Option<Uuid>,
    ) -> Result<(SignedEnvelope, MetadataFold), AppError> {
        let same_user = approval.same_user.unwrap_or(false);
        let policy = claim_review_policy(m.kind, Some(replaced.kind));
        let approval = Some(Box::new(approval));
        let (event_type, mut payload, fold) =
            if replaced.is_tip && replaced.status == MemoryStatus::Promoted {
                let fold = MetadataFold::TipSuperseded {
                    successor: m.memory_id,
                    replaced: replaced.memory_id,
                    replaced_valid_until: ratified_end(&replaced.valid, &m.valid).map(Box::new),
                    approval,
                };
                (
                    event_types::LIFECYCLE_SUPERSEDE,
                    json!({
                        "claim_key": m.claim_key,
                        "workspace_id": m.workspace_id.to_string(),
                        "new_artifact_id": m.memory_id.to_string(),
                        "new_version": m.version,
                        "replaces_artifact_id": replaced.memory_id.to_string(),
                        "replaces_version": replaced.version,
                        "retirement": m.retirement,
                        "ratification_event_id": ratification.map(|id| id.to_string()),
                        "self_signed": false,
                        "same_user": same_user,
                        "policy": policy,
                    }),
                    fold,
                )
            } else {
                (
                    event_types::LIFECYCLE_PROMOTE,
                    json!({
                        "artifact_id": m.memory_id.to_string(),
                        "version": m.version,
                        "workspace_id": m.workspace_id.to_string(),
                        "claim_key": m.claim_key,
                        "ratification_event_id": ratification.map(|id| id.to_string()),
                        "previous_tip_version": Value::Null,
                        "self_signed": false,
                        "same_user": same_user,
                        "policy": policy,
                    }),
                    MetadataFold::MemoryPromoted {
                        memory_id: m.memory_id,
                        approval,
                    },
                )
            };
        if let MetadataFold::TipSuperseded {
            replaced_valid_until: Some(end),
            ..
        } = &fold
            && let Some(members) = payload.as_object_mut()
        {
            members.insert("replaces_valid_until".to_owned(), Value::from(end.as_str()));
        }
        let event = self.seal(
            Some(prev),
            m.tenant_id,
            event_type,
            "oml-server",
            None,
            payload,
        )?;
        Ok((event, fold))
    }

    /// `GET /v2/admin/fixes?state=unconfirmed`: the tenant's fixes, oldest
    /// first, the unconfirmed ones alone by default (ADR-0089 d15).
    ///
    /// # Errors
    /// A key that is not an admin's, and the store's.
    pub async fn admin_fixes(
        &self,
        bearer: impl Into<Bearer<'_>>,
        unconfirmed_only: bool,
    ) -> Result<Vec<FixRecord>, AppError> {
        let admin = self.admin_caller(bearer.into(), "fix").await?.key;
        Ok(self
            .journal
            .fixes(admin.tenant_id, unconfirmed_only)
            .await?)
    }

    /// `GET /v2/review/fixes`: the unconfirmed fixes on workspaces where a
    /// person's reviewer key holds reviewer, each marked whether this key
    /// may confirm or revert it (ADR-0089 d15; amendment of 2026-11-18).
    ///
    /// # Errors
    /// A key that is not a person's reviewer key, and the store's.
    pub async fn review_fixes(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<Vec<ReviewedFix>, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        self.require_fix_reviewer(&caller.key)?;
        let mut listed = Vec::new();
        for fix in self.journal.fixes(caller.key.tenant_id, true).await? {
            if self
                .require_access(&caller, fix.workspace_id, Role::Reviewer, "fix")
                .await
                .is_err()
            {
                continue;
            }
            let settles = self.settle_rule(&caller.key, &fix).await?.is_some();
            listed.push(ReviewedFix { fix, settles });
        }
        Ok(listed)
    }

    /// `POST /v2/review/fixes/{id}/confirm`: a person confirms a fix,
    /// journalled as `admin.fix_confirmed`; the version it serves reads
    /// `confirmed: true` from then on (ADR-0089 d7, d8).
    ///
    /// # Errors
    /// See `settle_checks`; and the store's.
    pub async fn confirm_fix(
        &self,
        bearer: impl Into<Bearer<'_>>,
        fix_id: Uuid,
    ) -> Result<FixRecord, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let key = &caller.key;
        super::refuse_disabled_person(key, "confirm_fix")?;
        let prev = self.head_event(key.tenant_id).await?;
        let (fix, same_user) = self.settle_checks(&caller, fix_id).await?;
        // An import rollback is confirmed whole: R2 by key and by person over
        // each retirement the admin wrote, as for a retire fix (lane E's
        // reading of 2026-11-30).
        let same_user = if fix.act == FixAct::ImportRollback {
            let mut same_user = same_user;
            for member in self.rollback_member_fixes(key.tenant_id, &fix).await? {
                if let (FixAct::Retire, Some(served)) = (member.act, member.served_id) {
                    let served = self
                        .journal
                        .memory(key.tenant_id, served)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    check_reviewer(
                        key.role,
                        &key.principal,
                        key.key_id,
                        &served.lineage_closure(),
                    )?;
                    same_user = self.lineage_person_rule(key, &served, same_user).await?;
                }
            }
            same_user
        } else {
            same_user
        };
        // An edit or retirement serves a version the admin wrote over the
        // claim's lineage: R2 by key and by person over that lineage, so a
        // person never confirms a fix of a claim they wrote outside their
        // own root (ADR-0089, the operator's decision of 2026-11-19).
        let same_user = match (fix.act, fix.served_id) {
            (FixAct::Edit | FixAct::Retire, Some(served)) => {
                let served = self
                    .journal
                    .memory(key.tenant_id, served)
                    .await?
                    .ok_or(AppError::NotFound)?;
                check_reviewer(
                    key.role,
                    &key.principal,
                    key.key_id,
                    &served.lineage_closure(),
                )?;
                self.lineage_person_rule(key, &served, same_user).await?
            }
            _ => same_user,
        };
        let event = self.seal(
            prev.as_ref(),
            key.tenant_id,
            event_types::ADMIN_FIX_CONFIRMED,
            &key.principal,
            Some(key.key_id),
            json!({
                "fix_id": fix_id.to_string(),
                "same_user": same_user,
            }),
        )?;
        let at = event.envelope.at.clone();
        let then = self.release_fix_confirmed(key, &fix, &event).await?;
        let links = std::iter::once(commit_request(
            event,
            MetadataFold::AdminFixSettled {
                fix_id,
                state: FixState::Confirmed,
                settled_by_key_id: key.key_id,
                same_user,
                restored_id: None,
                served_id: fix.served_id,
            },
            None,
        ))
        .chain(then)
        .collect();
        self.commit_requests(links).await?;
        Ok(FixRecord {
            state: FixState::Confirmed,
            settled_by_key_id: Some(key.key_id),
            settled_same_user: Some(same_user),
            settled_at: Some(at),
            ..fix
        })
    }

    /// `POST /v2/review/fixes/{id}/revert`: a person reverts a fix. A new
    /// version carrying the text the fix took out of service is authored by
    /// the tenant's reserved server key, derives from that version, and is
    /// promoted by this person's verdict, all with `admin.fix_reverted` in
    /// one commit (ADR-0089 d8, d17 c5). An erasure is
    /// [`AppError::FixNotRevertible`]; a fix whose claim moved on since, or
    /// whose version took no tip out of service, is
    /// [`AppError::FixSuperseded`]; R2 refuses a reverter in the restored
    /// version's lineage, the admin's principal included.
    ///
    /// # Errors
    /// The refusals above, `settle_checks`'s, and the store's.
    pub async fn revert_fix(
        &self,
        bearer: impl Into<Bearer<'_>>,
        fix_id: Uuid,
    ) -> Result<FixRecord, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let key = &caller.key;
        let tenant_id = key.tenant_id;
        let prev = self.head_event(tenant_id).await?;
        let (fix, same_user) = self.settle_checks(&caller, fix_id).await?;
        if fix.act == FixAct::Erase {
            return Err(AppError::FixNotRevertible);
        }
        if fix.act.on_release() {
            return self
                .revert_release_fix(key, &fix, same_user, prev.as_ref())
                .await;
        }
        if fix.act == FixAct::ImportRollback {
            return self
                .revert_import_rollback(key, fix, same_user, prev.as_ref())
                .await;
        }
        let (server, mut links) = self.server_key(tenant_id, prev.as_ref()).await?;
        let last = links
            .last()
            .map(|l: &CommitRequest| l.event.clone())
            .or(prev);
        let (member, restored_id, same_user) = self
            .revert_member(key, &server, &fix, same_user, last.as_ref())
            .await?;
        let at = member
            .last()
            .map(|l| l.event.envelope.at.clone())
            .expect("a revert's event");
        links.extend(member);
        match self.commit_requests(links).await {
            Err(StoreError::TipMoved { .. }) => return Err(AppError::FixSuperseded),
            other => other?,
        };
        Ok(FixRecord {
            state: FixState::Reverted,
            settled_by_key_id: Some(key.key_id),
            settled_same_user: Some(same_user),
            settled_at: Some(at),
            restored_id: Some(restored_id),
            ..fix
        })
    }

    /// An import rollback's revert (ADR-0089 d8; lane E's reading of
    /// 2026-11-30): member by member, each member fix whose claim still
    /// serves what the rollback made it serve restored as its own revert
    /// restores it, journalled `admin.fix_reverted` naming the member's
    /// fix; a member whose claim moved, or whose fix a later one took over,
    /// is left and named `superseded`; then the rollback's own
    /// `admin.fix_reverted`, which settles the members left `superseded`
    /// and clears every `import_rolled_back` mark, in one commit.
    async fn revert_import_rollback(
        &self,
        key: &KeyRecord,
        fix: FixRecord,
        same_user: bool,
        prev: Option<&SignedEnvelope>,
    ) -> Result<FixRecord, AppError> {
        let tenant_id = key.tenant_id;
        let (server, mut links) = self.server_key(tenant_id, prev).await?;
        let mut last = links
            .last()
            .map(|l: &CommitRequest| l.event.clone())
            .or(prev.cloned());
        let mut members = fix.members.clone();
        for member in &mut members {
            let Some(member_id) = member.fix_id else {
                if member.outcome == "marked" {
                    member.outcome = "unmarked".to_owned();
                }
                continue;
            };
            let Some(member_fix) = self
                .journal
                .fix(tenant_id, member_id)
                .await?
                .filter(|f| f.state == FixState::Unconfirmed)
            else {
                member.outcome = "superseded".to_owned();
                continue;
            };
            match self
                .revert_member(key, &server, &member_fix, same_user, last.as_ref())
                .await
            {
                Ok((member_links, _, _)) => {
                    last = member_links.last().map(|l| l.event.clone());
                    links.extend(member_links);
                    member.outcome = "restored".to_owned();
                }
                Err(AppError::FixSuperseded) => member.outcome = "superseded".to_owned(),
                Err(e) => return Err(e),
            }
        }
        let reverted = self.seal(
            last.as_ref(),
            tenant_id,
            event_types::ADMIN_FIX_REVERTED,
            &key.principal,
            Some(key.key_id),
            json!({
                "fix_id": fix.fix_id.to_string(),
                "same_user": same_user,
                "members": members,
            }),
        )?;
        let at = reverted.envelope.at.clone();
        links.push(commit_request(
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
        ));
        match self.commit_requests(links).await {
            Err(StoreError::TipMoved { .. }) => return Err(AppError::FixSuperseded),
            other => other?,
        };
        Ok(FixRecord {
            state: FixState::Reverted,
            settled_by_key_id: Some(key.key_id),
            settled_same_user: Some(same_user),
            settled_at: Some(at),
            members,
            ..fix
        })
    }

    /// The member fixes of an import rollback, as its members name them.
    async fn rollback_member_fixes(
        &self,
        tenant_id: Uuid,
        fix: &FixRecord,
    ) -> Result<Vec<FixRecord>, AppError> {
        let mut out = Vec::new();
        for id in fix.members.iter().filter_map(|m| m.fix_id) {
            if let Some(member) = self.journal.fix(tenant_id, id).await? {
                out.push(member);
            }
        }
        Ok(out)
    }

    /// One demote, edit or retire fix's revert, sealed on `last`: a new
    /// version carrying the text the fix took out of service, authored by
    /// `server` and promoted by `key`'s verdict, then `admin.fix_reverted`
    /// (ADR-0089 d8, d17 c5). Returns its links, the restored version and
    /// the verdict's `same_user`. A fix whose claim moved on is
    /// [`AppError::FixSuperseded`].
    async fn revert_member(
        &self,
        key: &KeyRecord,
        server: &KeyRecord,
        fix: &FixRecord,
        same_user: bool,
        last: Option<&SignedEnvelope>,
    ) -> Result<(Vec<CommitRequest>, Uuid, bool), AppError> {
        let tenant_id = key.tenant_id;
        let fix_id = fix.fix_id;
        let original = match fix.replaced_id {
            Some(id) => self.journal.memory(tenant_id, id).await?,
            None => None,
        }
        .filter(|m| m.status != MemoryStatus::Erased)
        .ok_or(AppError::FixSuperseded)?;
        // R2 by person against the original version's authors, as recorded
        // at each write (ADR-0089, the operator's decision of 2026-11-19;
        // ADR-0085 d16, #448).
        let same_user = self.lineage_person_rule(key, &original, same_user).await?;
        // The claim must still be served by the version the fix made its
        // tip, or by none when the fix made none (ADR-0089 d8).
        let tip = self
            .journal
            .claim_tip(tenant_id, fix.workspace_id, &fix.claim_key)
            .await?;
        if tip.as_ref().map(|t| t.memory_id) != fix.served_id {
            return Err(AppError::FixSuperseded);
        }
        // A demotion of a version below the tip took nothing out of service:
        // the claim had moved on before the fix (ADR-0089 d8, d17).
        if fix.act == FixAct::Demote && fix.served_id.is_none() && tip.is_some() {
            return Err(AppError::FixSuperseded);
        }
        self.refuse_frozen(tenant_id, fix.workspace_id, FrozenOp::Promote)
            .await?;
        let replaced = match tip {
            Some(t) => t,
            // No version is served: the restored version is the claim's
            // tip again, replacing the version it carries the text of.
            None => original.clone(),
        };
        let mut links: Vec<CommitRequest> = Vec::new();
        let admin_principal = self
            .journal
            .key(tenant_id, fix.admin_key_id)
            .await?
            .map(|k| k.principal);
        let restored = self
            .fix_version(
                server,
                &replaced,
                FixVersion {
                    kind: original.kind,
                    body: original.body.clone(),
                    format: (*original.format).clone(),
                    guardrail: original.guardrail.clone(),
                    kind_fields: original.kind_fields.clone(),
                    valid: (*original.valid).clone(),
                    retirement: original.retirement,
                    derives_from: vec![original.memory_id],
                    lineage: (
                        original
                            .lineage_principals
                            .iter()
                            .cloned()
                            .chain(admin_principal)
                            .collect(),
                        original
                            .lineage_key_ids
                            .iter()
                            .copied()
                            .chain([fix.admin_key_id])
                            .collect(),
                    ),
                },
            )
            .await?;
        // R2 over the restored version's lineage: the original's and the
        // admin's (ADR-0089 d8).
        check_reviewer(
            key.role,
            &key.principal,
            key.key_id,
            &restored.lineage_closure(),
        )?;
        check_approval_class(
            restored.kind,
            key.role,
            key.used_by,
            key.crew_id.is_some(),
            key.profile.is_some(),
        )?;
        let submitted = self.submission_event(last, server, &restored, &replaced, fix_id)?;
        let verdict = self.seal(
            Some(&submitted),
            tenant_id,
            event_types::REVIEW_APPROVE,
            &key.principal,
            Some(key.key_id),
            json!({
                "artifact_id": restored.memory_id.to_string(),
                "verdict": "approve",
                "reason": format!("revert of admin fix {fix_id}"),
                "served_body_digest": restored.body_digest,
                "format": restored.format.media_type,
            }),
        )?;
        let (promotion, fold) = self.fix_promotion(
            &verdict,
            &restored,
            &replaced,
            Approval {
                used_by: key.used_by,
                same_user: Some(same_user),
                person: Some(oml_domain::is_person_reviewer(
                    key.role,
                    key.used_by,
                    key.crew_id.is_some(),
                    key.profile.is_some(),
                )),
                at: verdict.envelope.at.clone(),
                fix: None,
            },
            Some(verdict.envelope.event_id),
        )?;
        let reverted = self.seal(
            Some(&promotion),
            tenant_id,
            event_types::ADMIN_FIX_REVERTED,
            &key.principal,
            Some(key.key_id),
            json!({
                "fix_id": fix_id.to_string(),
                "same_user": same_user,
                "restored_artifact_id": restored.memory_id.to_string(),
                "restored_version": restored.version,
                "derives_from": original.memory_id.to_string(),
            }),
        )?;
        let restored_id = restored.memory_id;
        let mut held = commit_request(
            submitted,
            MetadataFold::MemoryHeld {
                memory: restored,
                enqueue: true,
                findings: Vec::new().into(),
                imported: None,
            },
            None,
        );
        held.written = Some(crate::ports::Written {
            author_account: None,
            starts_chain: false,
        });
        links.push(held);
        links.push(commit_request(
            verdict,
            MetadataFold::VerdictRecorded {
                memory_id: restored_id,
                reviewer_key_id: key.key_id,
            },
            None,
        ));
        links.push(commit_request(promotion, fold, None));
        links.push(commit_request(
            reverted,
            MetadataFold::AdminFixSettled {
                fix_id,
                state: FixState::Reverted,
                settled_by_key_id: key.key_id,
                same_user,
                restored_id: Some(restored_id),
                served_id: fix.served_id,
            },
            None,
        ));
        Ok((links, restored_id, same_user))
    }

    /// A reserved key of the server: role reader with no grant, `used_by:
    /// service`, a derived name, and a value nobody is shown, revoked at its
    /// issuance so it authenticates nothing (ADR-0089 d17 c5; ADR-0097
    /// d18).
    fn reserved_key_record(&self, tenant_id: Uuid, key_id: Uuid, principal: &str) -> KeyRecord {
        let secret = self.ids.new_secret();
        KeyRecord {
            key_id,
            tenant_id,
            role: Role::Reader,
            principal: principal.to_owned(),
            used_by: UsedBy::Service,
            default_workspace: None,
            issued_by: None,
            credential: Credential::Bearer,
            key_hash: Some(sha256_digest_string(&secret)),
            name: Some(Name::derived(NamedKind::Key, key_id)),
            crew_id: None,
            user: None,
            revoked_at: None,
            session_user: None,
            guardrail_scope: GuardrailScope::ISSUANCE_DEFAULT,
            profile: None,
            expiry: None,
            requests_per_minute: None,
            linked_user: None,
            link_pending: None,
            pending_act: None,
            suspended: None,
            issuer_person: None,
            binding: oml_domain::binding::KeyBinding::default(),
            linked_person_disabled: false,
            issued_seq: 0,
            relinked: None,
            relink_window: None,
        }
    }

    /// The tenant's reserved server key, and when the tenant has none yet,
    /// the links that issue it and revoke it at once, to lead the revert's
    /// commit (ADR-0089 d17 c5): role reader with no grant, `used_by:
    /// service`, principal [`SERVER_KEY_PRINCIPAL`], a derived name, and a
    /// value nobody is shown. It authenticates nothing.
    /// The key as stored, or as issued and revoked in links sealed by the
    /// server on `prev`.
    pub(super) async fn server_key(
        &self,
        tenant_id: Uuid,
        prev: Option<&SignedEnvelope>,
    ) -> Result<(KeyRecord, Vec<CommitRequest>), AppError> {
        self.reserved_key(
            tenant_id,
            server_key_id(tenant_id),
            SERVER_KEY_PRINCIPAL,
            prev,
        )
        .await
    }

    /// The tenant's reserved server issuer (ADR-0097 d18), as stored, or as
    /// issued and revoked in links sealed by the server on `prev`: it issues
    /// the four session-key shapes in place of the admin key that added an
    /// entry, and authenticates nothing.
    pub(super) async fn server_issuer(
        &self,
        tenant_id: Uuid,
        prev: Option<&SignedEnvelope>,
    ) -> Result<(KeyRecord, Vec<CommitRequest>), AppError> {
        self.reserved_key(
            tenant_id,
            server_issuer_id(tenant_id),
            SERVER_ISSUER_PRINCIPAL,
            prev,
        )
        .await
    }

    async fn reserved_key(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
        principal: &str,
        prev: Option<&SignedEnvelope>,
    ) -> Result<(KeyRecord, Vec<CommitRequest>), AppError> {
        if let Some(stored) = self.journal.key(tenant_id, key_id).await? {
            return Ok((stored, Vec::new()));
        }
        let record = self.reserved_key_record(tenant_id, key_id, principal);
        let issued = self.seal(
            prev,
            tenant_id,
            event_types::KEY_ISSUED,
            "oml-server",
            None,
            Self::key_issued_payload(&record, Some(UsedBy::Service)),
        )?;
        let revoked = self.seal(
            Some(&issued),
            tenant_id,
            event_types::KEY_REVOKED,
            "oml-server",
            None,
            json!({
                "key_id": key_id.to_string(),
                "revoked_by_key_id": Value::Null,
                "reason_digest": sha256_digest_string(b"reserved server key, revoked at issuance"),
            }),
        )?;
        let links = vec![
            commit_request(issued, MetadataFold::KeyIssued(record.clone()), None),
            commit_request(revoked, MetadataFold::KeyRevoked { key_id }, None),
        ];
        Ok((record, links))
    }

    /// The checks a confirm and a revert share, in order: a person's
    /// reviewer key, the fix the tenant holds, reviewer on its workspace,
    /// the fix unconfirmed, and who may settle it (ADR-0089 d8; amendment of
    /// 2026-11-18). Returns the fix and whether the settlement is
    /// `same_user`.
    async fn settle_checks(
        &self,
        caller: &super::Caller,
        fix_id: Uuid,
    ) -> Result<(FixRecord, bool), AppError> {
        let key = &caller.key;
        self.require_fix_reviewer(key)?;
        let fix = self
            .journal
            .fix(key.tenant_id, fix_id)
            .await?
            // A rollback's member is settled with the rollback alone (lane
            // E's reading of 2026-11-30).
            .filter(|f| f.parent_id.is_none())
            .ok_or(AppError::NotFound)?;
        self.require_access(caller, fix.workspace_id, Role::Reviewer, "fix")
            .await
            .map_err(|_| AppError::NotFound)?;
        if fix.state != FixState::Unconfirmed {
            return Err(AppError::FixSettled {
                state: fix.state.as_str(),
            });
        }
        let same_user = self
            .settle_rule(key, &fix)
            .await?
            .ok_or(AppError::SamePerson)?;
        Ok((fix, same_user))
    }

    /// Who settles a fix (ADR-0089 d8, as amended 2026-11-18; #490; the
    /// operator's decision of 2026-11-19): a key acting for a known person
    /// other than the fix's admin's person ([`Self::settles_as_other_person`])
    /// settles it, `Some(false)`; a key acting for the admin's person
    /// ([`Self::acts_for_fix_admin`]) settles it, marked `same_user`,
    /// `Some(true)`, only when the target lies inside that person's own user
    /// root, in a workspace that is neither protected nor frozen, and is a
    /// member of no release; otherwise, a person unknown on the settling side
    /// included, `None` (ADR-0089, the readings of 2026-11-20).
    async fn settle_rule(
        &self,
        key: &KeyRecord,
        fix: &FixRecord,
    ) -> Result<Option<bool>, AppError> {
        if self.settles_as_other_person(key, fix).await? {
            return Ok(Some(false));
        }
        // Fails closed: a person unknown on the settling side, a key whose
        // link is still pending included, settles nothing (ADR-0089 and
        // ADR-0085 d16, the operator's decisions of 2026-11-19 and
        // 2026-11-20).
        if self.counted_person_of(key).await?.is_none() {
            return Ok(None);
        }
        // The admin's person as recorded at the fix, never the admin key's
        // link as it stands now: a relink after the fix moves nothing
        // (ADR-0089, the operator's decision of 2026-11-19).
        let person = &fix.admin_person;
        let development = self
            .journal
            .workspace(key.tenant_id, fix.workspace_id)
            .await?
            .is_some_and(|w| w.status == WorkspaceStatus::Development);
        // The admin's person's own root, whichever reading made the key
        // that person's (the operator's decision of 2026-11-20).
        // A release fix is never loose: a published release is production
        // wherever it sits (ADR-0085 D1; lane A's reading of 2026-11-30).
        let loose = development
            && !fix.act.on_release()
            && self
                .in_root_of_person(key.tenant_id, person, fix.workspace_id)
                .await?
            && self
                .journal
                .member_of_no_release(key.tenant_id, fix.target_id)
                .await?
            && self.rollback_members_unreleased(key.tenant_id, fix).await?;
        Ok(loose.then_some(true))
    }

    /// Whether no member of an import rollback is a member of a release;
    /// true for every other act, whose target the caller checks.
    async fn rollback_members_unreleased(
        &self,
        tenant_id: Uuid,
        fix: &FixRecord,
    ) -> Result<bool, AppError> {
        for member in &fix.members {
            if !self
                .journal
                .member_of_no_release(tenant_id, member.memory_id)
                .await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `key` settles `fix` as a person other than the fix's admin's:
    /// it counts as a known person ([`Self::counted_person_of`]) and acts
    /// for the admin's person on no reading ([`Self::acts_for_fix_admin`]).
    /// The one predicate [`Self::settle_rule`] and [`Self::fix_stats`] read,
    /// so `oml doctor` counts as another person exactly the keys a
    /// settlement takes as one (ADR-0089 d15, the reading of 2026-11-20).
    async fn settles_as_other_person(
        &self,
        key: &KeyRecord,
        fix: &FixRecord,
    ) -> Result<bool, AppError> {
        Ok(self.counted_person_of(key).await?.is_some()
            && !self.acts_for_fix_admin(key, fix).await?)
    }

    /// Whether `key` confirms `fix` as a person other than its admin's, as
    /// [`Self::confirm_fix`] judges it: [`Self::settles_as_other_person`],
    /// and for an edit or a retirement R2 by key and by person over the
    /// served version's lineage ([`Self::lineage_person_rule`]), so `oml
    /// doctor` does not count a claim's own author as one who settles its
    /// edit (ADR-0089 d15; #508 N2).
    async fn confirms_as_other_person(
        &self,
        key: &KeyRecord,
        fix: &FixRecord,
    ) -> Result<bool, AppError> {
        if !self.settles_as_other_person(key, fix).await? {
            return Ok(false);
        }
        let (FixAct::Edit | FixAct::Retire, Some(served)) = (fix.act, fix.served_id) else {
            return Ok(true);
        };
        let Some(served) = self.journal.memory(key.tenant_id, served).await? else {
            return Ok(false);
        };
        if check_reviewer(
            key.role,
            &key.principal,
            key.key_id,
            &served.lineage_closure(),
        )
        .is_err()
        {
            return Ok(false);
        }
        match self.lineage_person_rule(key, &served, false).await {
            Ok(_) => Ok(true),
            Err(AppError::SamePerson) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Whether `key` acts for the person recorded on `fix` as its admin's:
    /// on either reading of [`Self::acts_for`], because the walk that
    /// counts its person passes through the fix's admin key
    /// ([`Self::counted_through`]), so a key that key issued stays the
    /// admin's person after the admin key is relinked to another (ADR-0089,
    /// the reading of 2026-11-20), or because a key on that walk was issued
    /// by a key counting as the admin's person then ([`Self::issued_as`];
    /// #508 N1).
    async fn acts_for_fix_admin(&self, key: &KeyRecord, fix: &FixRecord) -> Result<bool, AppError> {
        Ok(self.acts_for(key, &fix.admin_person).await?
            || self.counted_through(key, fix.admin_key_id).await?
            || self.issued_as(key, &fix.admin_person).await?)
    }

    /// Whether a key on the walk that counts `key`'s person, `key` itself
    /// included, counts as its issuer and was issued by a key that counted
    /// as `person` at that issuance (`issuer_person`): a user key that no
    /// session serves, the keys [`Self::counted_person_of`] walks past. A
    /// relink of the issuer after the issuance then moves nothing; a
    /// person's tenant key and a session key count as their own link and
    /// session, and their issuer is not read (ADR-0097, amendment of
    /// 2026-11-27, answer 17; #508 N1). A walk that counts the key as no one
    /// reads as issued as `person`, failing closed.
    async fn issued_as(&self, key: &KeyRecord, person: &Name) -> Result<bool, AppError> {
        Ok(self.counted_walk(key).await?.is_none_or(|walk| {
            walk.iter().any(|k| {
                k.user.is_some()
                    && k.session_user.is_none()
                    && k.issuer_person.as_ref() == Some(person)
            })
        }))
    }

    /// R2 by person over `m`'s lineage. The settler is read on both
    /// readings, the person it counts as and the person whose root it was
    /// issued in ([`Self::acts_for`]). It acts for a person of the lineage
    /// when that person is `m`'s author as recorded at its write
    /// (`author_person`) or by the root the author key was issued in, or
    /// when another key of the lineage acts for that person on either
    /// reading as it stands; and the walk that counts the settler's person
    /// passing through any key of the lineage ([`Self::counted_through`])
    /// makes the settler act for `m`'s recorded author and for each of its
    /// own persons. When it acts for any, the settlement is
    /// [`AppError::SamePerson`] unless `m` lies inside the own root of every
    /// such person, and marked `same_user` there; otherwise `same_user` as
    /// judged before (ADR-0089, the operator's decisions of 2026-11-19 and
    /// 2026-11-20; ADR-0001 d5).
    async fn lineage_person_rule(
        &self,
        key: &KeyRecord,
        m: &MemoryRecord,
        same_user: bool,
    ) -> Result<bool, AppError> {
        let Some(counted) = self.counted_person_of(key).await? else {
            return Err(AppError::SamePerson);
        };
        let mut persons = vec![counted];
        if let Some(rooted) = self.person_of(key).await?
            && !persons.contains(&rooted)
        {
            persons.push(rooted);
        }
        let mut matched: Vec<Name> = Vec::new();
        for person in &persons {
            let mut same = m.author_person.as_ref() == Some(person);
            for key_id in &m.lineage_key_ids {
                if same {
                    break;
                }
                if let Some(author) = self.journal.key(key.tenant_id, *key_id).await? {
                    // The author as recorded at the write and by the root it
                    // was issued in, never its link as it stands; every
                    // other key of the lineage on both readings as it
                    // stands.
                    same = if *key_id == m.author_key_id {
                        self.issued_in_root_of(&author, person).await?
                    } else {
                        self.acts_for(&author, person).await?
                    };
                }
            }
            if same {
                matched.push(person.clone());
            }
        }
        let mut through = false;
        for key_id in &m.lineage_key_ids {
            if self.counted_through(key, *key_id).await? {
                through = true;
                break;
            }
        }
        if through {
            for person in m.author_person.iter().chain(&persons) {
                if !matched.contains(person) {
                    matched.push(person.clone());
                }
            }
        }
        if matched.is_empty() {
            return Ok(same_user);
        }
        for person in &matched {
            if !self
                .in_root_of_person(key.tenant_id, person, m.workspace_id)
                .await?
            {
                return Err(AppError::SamePerson);
            }
        }
        Ok(true)
    }

    /// A person's reviewer key: reviewer role, used by a person, no crew
    /// and no profile (ADR-0089 d8, d15).
    #[allow(clippy::unused_self, reason = "an App check beside its peers")]
    fn require_fix_reviewer(&self, key: &KeyRecord) -> Result<(), AppError> {
        if key.role != Role::Reviewer {
            return Err(AppError::VerbCeiling {
                role: key.role,
                verb: "fix",
            });
        }
        if !is_person_reviewer(
            key.role,
            key.used_by,
            key.crew_id.is_some(),
            key.profile.is_some(),
        ) {
            return Err(AppError::Verdict(VerdictError::PersonRequired(
                MemoryKind::Memory,
            )));
        }
        Ok(())
    }
}

/// The tenant's admin fixes as `oml doctor` and the fix gauges read them
/// (ADR-0089 d15). Every count but `reverted` is of unconfirmed fixes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixStats {
    pub unconfirmed: u64,
    /// The oldest unconfirmed fix's age in seconds, 0 with none.
    pub oldest_unconfirmed_seconds: u64,
    pub loosening_guardrail: u64,
    /// On a workspace where no live person's reviewer key holds reviewer.
    pub without_person_reviewer: u64,
    /// On a workspace where a live person's reviewer key holds reviewer but
    /// none settles the fix as a person other than the admin's: each acts
    /// for the admin's own person or counts as no one, so no one may
    /// confirm it outside that person's own root.
    pub admin_person_only: u64,
    pub reverted: u64,
    /// Live keys whose link to a person waits on that person's
    /// acceptance; each acts for no one, so an admin key among them takes
    /// no fix (ADR-0085 d16, the operator's decision of 2026-11-19).
    pub links_pending: u64,
    /// Release-bound keys this process served at the tip, marked
    /// `binding_fallback`, since it started (ADR-0085 d12).
    pub binding_fallback_keys: u64,
    /// Reads this process refused `release.none_published` since it
    /// started, summed over workspaces (ADR-0085 D2).
    pub none_published_refusals: u64,
    /// Publishes this process refused `release.notes_key_taken` since it
    /// started (ADR-0085 O6, N5 of 2026-12-03).
    pub notes_key_taken_refusals: u64,
    /// Live keys pinned to a release since withdrawn
    /// (`binding.pin_withdrawn`, ADR-0085 d12).
    pub withdrawn_pin_keys: u64,
    /// (key, workspace) pairs this process served a guardrail set at the
    /// promoted tip, since it started (`binding.guardrail_fallback`;
    /// decision 3 of 2026-11-29).
    pub guardrail_fallbacks: u64,
    /// Live keys marked `one_person` still at `tip`
    /// (`binding.one_person_key`; decision 4 of 2026-11-29).
    pub one_person_keys: u64,
    /// Live keys marked `reviewer_tip` still at `tip`
    /// (`binding.reviewer_tip_key`; R1(b) of 2026-12-01), a key whose
    /// issuer lapsed left out.
    pub reviewer_tip_keys: u64,
    /// Live keys marked `reviewer_tip` still at `tip` whose issuer's person
    /// no longer qualifies, so they read as `latest`
    /// (`binding.reviewer_tip_lapsed`; R4 of 2026-12-01).
    pub reviewer_tip_lapsed: u64,
    /// Person's keys this process served a workspace's tip under R1(a)
    /// since it started (`binding.reviewer_tip_reads`, an info line;
    /// finding r2-new-5), apart from `binding_fallback_keys`.
    pub reviewer_tip_read_keys: u64,
    /// The tenant's live reading keys by binding: `oml_key_bindings{binding}`
    /// (ADR-0085 d12).
    pub keys_tip: u64,
    pub keys_latest: u64,
    pub keys_pin: u64,
    /// Live agent and service keys at `tip` outside a user root whose
    /// scope lies outside every in-progress audience: keys issued before
    /// bindings, and keys an admin issued at `tip` while the tenant had one
    /// person (`binding.tip_agent_key`; ADR-0085 d7, d12; decision 4 of
    /// 2026-11-29).
    pub tip_agent_keys: u64,
    /// Allowlist entries that wait on their person's acceptance; each
    /// signs in to nothing until then (ADR-0045 d2's note of 2026-11-19).
    pub emails_pending: u64,
    /// Admin acts that wait on a second admin person, and the oldest's age
    /// in seconds (ADR-0097 doctor `admin.act_pending_confirmation`).
    pub acts_pending: u64,
    pub act_oldest_pending_seconds: u64,
    /// Erases whose shred waits on a second admin person, their bytes
    /// kept, and the oldest's age in seconds (ADR-0097 d4, doctor
    /// `admin.erase_shred_pending`). Not counted in `acts_pending`, since a
    /// pending shred never expires.
    pub shreds_pending: u64,
    pub shred_oldest_pending_seconds: u64,
    /// Acts taken at once under `sole_admin` (`admin.act_sole_admin`).
    pub acts_sole_admin: u64,
    /// Re-links of a disabled person's keys waiting on a second admin
    /// person or on the successor's acceptance, and the oldest's age in
    /// seconds (`admin.relink_pending`; ADR-0097, amendment of 2026-12-05).
    pub relinks_pending: u64,
    pub relink_oldest_pending_seconds: u64,
    /// Keys linked to or issued by a disabled person with no re-link in
    /// force, which read and review as N14 and N19 say, and those persons
    /// (`keys.disabled_person_unmanaged`, a warning).
    pub keys_disabled_person_unmanaged: u64,
    pub disabled_persons_unmanaged: Vec<String>,
    /// Re-linked keys paused until their successor rotates them, and the
    /// oldest pause's age in seconds (`keys.relink_paused`, S5).
    pub keys_relink_paused: u64,
    pub relink_paused_oldest_seconds: u64,
    /// Keys an enable asked to pass back that a holder still holds with no
    /// re-link back begun, because a re-link of the holder's own was
    /// pending at the enable or the re-link back was declined, and those
    /// holders (`keys.relink_back_skipped`, a warning; the fix lane's
    /// reading F4, relink-5).
    pub keys_relink_back_skipped: u64,
    pub relink_back_skipped_holders: Vec<String>,
    /// Whether the tenant has never had two live admin persons.
    pub sole_admin: bool,
    /// Acts journalled with no reason (`admin.act_without_reason`).
    pub acts_without_reason: u64,
    /// Pending acts that expired as declined in the last seven days
    /// (`admin.act_expired`).
    pub acts_expired: u64,
    /// Time boxes no second admin person settled yet: open or ended
    /// (`admin.timebox_open`; ADR-0097 d13).
    pub timeboxes_unsettled: u64,
    /// Offensive narrowing in the last 24 hours: revoking a person's key,
    /// denying a reviewer person's key (`admin.offensive_narrowing`,
    /// critical; ADR-0097 d24).
    pub acts_offensive: u64,
    /// The most narrowing acts one actor person took in the last 24 hours
    /// (`admin.narrowing_burst`, flagged past 20, a placeholder; ADR-0097
    /// d24).
    pub narrowing_burst: u64,
    /// Admin keys suspended while an act against their person is open
    /// (`admin.key_suspended`, ADR-0097 d8, d21).
    pub keys_suspended: u64,
    /// Admin keys suspended as unlinked at the upgrade, and the fewest
    /// days left of their window (`admin.key_unlinked_suspended`).
    pub keys_unlinked_suspended: u64,
    pub unlinked_days_left: u64,
    /// Open acts against an admin below three admin persons: a freeze
    /// (`admin.dispute_open`, critical, ADR-0097 d8).
    pub disputes_open: u64,
    /// Freezes open at least 24 hours, which the operator may settle from
    /// the host (`operator.settlement_due`, ADR-0097 d19).
    pub settlements_due: u64,
    /// Keys the tenant's server issuer issued that are not one of the four
    /// session-key shapes (`key.issuer_unexpected_shape`, critical,
    /// ADR-0097 d18).
    pub issuer_unexpected_shape: u64,
    /// Recoveries requested and waiting their 72 hours
    /// (`admin.recovery_pending`, critical, ADR-0097 d19).
    pub recoveries_pending: u64,
    /// Requested recoveries past their 72 hours and not completed
    /// (`admin.recovery_overdue`, answer 22).
    pub recoveries_overdue: u64,
    /// The whole days the server authentication table covers, deployment
    /// wide (`auth.log_coverage`, answer 24): recover refuses under 30.
    pub authentication_coverage_days: i64,
    /// Authentication rows this process could not write since it started
    /// (`auth.log_write_failed`, answer 24).
    pub authentication_write_failures: u64,
    /// Published releases a member dropped out of since the cut
    /// (`release.degraded`, ADR-0085 d1, d12, O4).
    pub releases_degraded: u64,
    /// Withdrawals that loosened a guardrail and no other person has
    /// acknowledged (`release.withdrawal_unacknowledged`, ADR-0085 d9, d12).
    pub release_withdrawals_unacknowledged: u64,
    /// Workspaces whose `latest` an admin's `release_repoint` fix serves,
    /// until a person's next publish there (`release.repointed`, ADR-0085
    /// d13; A3 of 2026-11-30).
    pub releases_repointed: u64,
    /// Candidates with a suite and no gate run for their digest
    /// (`gate.no_gate_run`, ADR-0086 Consequences).
    pub proposals_without_gate_run: u64,
    /// Candidates the impact gate applies to whose report is missing for
    /// their digest, or older than the newest approval in the receiving
    /// scopes (`gate.impact_stale`, ADR-0087 Consequences).
    pub proposals_impact_stale: u64,
    /// Candidates whose gate 3 or 4 is failing, not overridden in full
    /// (`gate.blocked`, ADR-0086 d6).
    pub proposals_gate_blocked: u64,
    /// Published releases published over an override (`gate.overridden`,
    /// ADR-0086 Consequences).
    pub releases_overridden: u64,
    /// Gate runs this process refused for their read scope
    /// (`gate.run_scope_insufficient`, ADR-0086 d2).
    pub gate_runs_scope_refused: u64,
    /// Test runs this process refused by decision 15's caps, by the hour
    /// and the suite (`test_run.refused`).
    pub test_runs_capped: u64,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// Whether a candidate's recorded impact report is missing, or older
    /// than the newest approval in its receiving scopes, the node and its
    /// subtree (ADR-0087 Consequences): the scopes it judged have moved.
    /// `newest` caches each node's newest approval for one stats read, so
    /// candidates on one node read its subtree once (finding server-new-2).
    async fn impact_stale(
        &self,
        tenant_id: Uuid,
        release: &oml_domain::release::ReleaseRecord,
        gate: Option<&oml_domain::release::GateRecord>,
        newest: &mut std::collections::BTreeMap<Uuid, Option<i64>>,
    ) -> Result<bool, AppError> {
        let Some(gate) = gate else {
            return Ok(true);
        };
        let Some(scope) = gate.detail.get("scope_digest").and_then(|v| v.as_str()) else {
            return Ok(true);
        };
        let Some(report) = self
            .journal
            .impact_report(tenant_id, release.release_id, scope)
            .await?
        else {
            return Ok(true);
        };
        let newest = match newest.get(&release.workspace_id) {
            Some(at) => *at,
            None => {
                let nodes: Vec<Uuid> = self
                    .journal
                    .workspace_subtree(tenant_id, release.workspace_id)
                    .await?
                    .iter()
                    .map(|w| w.workspace_id)
                    .collect();
                let at = self
                    .journal
                    .export_versions(tenant_id, &nodes, &[])
                    .await?
                    .into_iter()
                    .filter_map(|m| m.promoted_at.map(|at| at.unix_micros()))
                    .max();
                newest.insert(release.workspace_id, at);
                at
            }
        };
        Ok(newest.is_some_and(|at| at > report.computed_at.unix_micros()))
    }

    /// Whether narrowing `key` to `latest` refuses none of its reads, so the
    /// doctor names it (ADR-0085 d7, F3; finding client-new-2 of
    /// 2026-12-01): a node it reads, its default workspace or a node its
    /// grants reach, has a published release, and every one of them that is
    /// `protected` or `frozen` and holds approved content has one, its own
    /// or an ancestor's (D2).
    async fn scope_released(&self, key: &KeyRecord) -> Result<bool, AppError> {
        let tenant_id = key.tenant_id;
        let mut nodes: std::collections::BTreeSet<Uuid> =
            key.default_workspace.into_iter().collect();
        if let Some(access) = self.journal.key_access(tenant_id, key.key_id).await? {
            for g in access.grants {
                nodes.insert(g.grant.node);
                if g.grant.covers == oml_domain::access::Covers::Subtree {
                    nodes.extend(
                        self.journal
                            .workspace_subtree(tenant_id, g.grant.node)
                            .await?
                            .iter()
                            .map(|w| w.workspace_id),
                    );
                }
            }
        }
        let mut any = false;
        for node in nodes {
            if self
                .journal
                .latest_published(tenant_id, node)
                .await?
                .is_some()
            {
                any = true;
                continue;
            }
            let Some(record) = self.journal.workspace(tenant_id, node).await? else {
                continue;
            };
            if matches!(
                record.status,
                oml_domain::WorkspaceStatus::Protected | oml_domain::WorkspaceStatus::Frozen
            ) && self
                .journal
                .workspace_holds_promoted(tenant_id, node)
                .await?
            {
                return Ok(false);
            }
        }
        Ok(any)
    }

    /// The gauges the lead's sweep sets for the tenant every five minutes:
    /// its unconfirmed fixes and the oldest one's age (ADR-0089 d15), and its
    /// live reading keys by binding (ADR-0085 d12). Two reads, so the sweep
    /// never pays for the doctor's release and gate lines (finding
    /// server-new-2); each count equals [`Self::fix_stats`]'s.
    ///
    /// # Errors
    /// The store's.
    pub async fn fix_gauges(&self, tenant_id: Uuid) -> Result<FixStats, AppError> {
        let now = self.clock.now();
        let mut stats = FixStats::default();
        for fix in self.journal.fixes(tenant_id, false).await? {
            if fix.state == FixState::Unconfirmed {
                stats.unconfirmed += 1;
                let age = (now.unix_micros() - fix.fixed_at.unix_micros()).max(0) / 1_000_000;
                stats.oldest_unconfirmed_seconds = stats
                    .oldest_unconfirmed_seconds
                    .max(u64::try_from(age).unwrap_or(0));
            }
        }
        for key in self.journal.live_reading_keys(tenant_id).await? {
            match key.binding.binding {
                oml_domain::binding::Binding::Tip => stats.keys_tip += 1,
                oml_domain::binding::Binding::Latest => stats.keys_latest += 1,
                oml_domain::binding::Binding::Pin(_) => stats.keys_pin += 1,
            }
        }
        Ok(stats)
    }

    /// The tenant's fix counts for `oml doctor` and the fix gauges
    /// (ADR-0089 d15), with its links pending acceptance (ADR-0085 d16).
    /// Reads no claim text and journals nothing.
    ///
    /// # Errors
    /// The store's.
    pub async fn fix_stats(&self, tenant_id: Uuid) -> Result<FixStats, AppError> {
        let all = self.journal.fixes(tenant_id, false).await?;
        let mut stats = FixStats::default();
        let now = self.clock.now();
        stats.links_pending = self
            .journal
            .web_pending_links(tenant_id)
            .await?
            .iter()
            .filter(|k| !k.expired_at(&now))
            .count() as u64;
        stats.emails_pending = self.journal.web_pending_emails(tenant_id).await?.len() as u64;
        let reads = self.binding_reads(tenant_id);
        stats.binding_fallback_keys = reads.fallback_keys.len() as u64;
        stats.reviewer_tip_read_keys = reads.reviewer_tip_read_keys.len() as u64;
        stats.none_published_refusals = reads.refused.values().sum();
        stats.notes_key_taken_refusals = self.notes_key_taken_refusals(tenant_id);
        let names = self.binding_names(tenant_id).await?;
        stats.withdrawn_pin_keys = names
            .withdrawn_pins
            .iter()
            .map(|(k, _, _)| *k)
            .collect::<std::collections::BTreeSet<_>>()
            .len() as u64;
        stats.guardrail_fallbacks = names.guardrail_fallbacks.len() as u64;
        stats.one_person_keys = names.one_person_keys.len() as u64;
        stats.reviewer_tip_keys = names.reviewer_tip_keys.len() as u64;
        stats.reviewer_tip_lapsed = names.reviewer_tip_lapsed.len() as u64;
        for key in self.journal.live_reading_keys(tenant_id).await? {
            match key.binding.binding {
                oml_domain::binding::Binding::Tip => stats.keys_tip += 1,
                oml_domain::binding::Binding::Latest => stats.keys_latest += 1,
                oml_domain::binding::Binding::Pin(_) => stats.keys_pin += 1,
            }
        }
        // d7: a key on `tip` whose scope node is outside any in-progress
        // root and has a published release. Before a release there,
        // narrowing the key refuses its reads, so the keys migration 0081
        // left at `tip` are not named at the upgrade (the fix-round reading
        // F3 of 2026-12-01).
        for key in self.journal.live_tip_agent_keys(tenant_id).await? {
            if !self.tip_audience(&key).await? && self.scope_released(&key).await? {
                stats.tip_agent_keys += 1;
            }
        }
        // The admin acts (ADR-0097, its doctor lines): read whole, one
        // indexed read of the tenant's acts.
        stats.sole_admin = self.journal.admin_standing(tenant_id).await?.sole_admin;
        let mut burst: std::collections::BTreeMap<Option<String>, u64> =
            std::collections::BTreeMap::new();
        for act in self.journal.admin_acts(tenant_id, None).await? {
            let age = u64::try_from((now.unix_micros() - act.at.unix_micros()).max(0) / 1_000_000)
                .unwrap_or(0);
            match act.state_at(&now) {
                oml_domain::admin_act::AdminActState::PendingConfirmation
                    if act.class() == oml_domain::admin_act::AdminActClass::Erase =>
                {
                    stats.shreds_pending += 1;
                    stats.shred_oldest_pending_seconds =
                        stats.shred_oldest_pending_seconds.max(age);
                }
                oml_domain::admin_act::AdminActState::PendingConfirmation => {
                    stats.acts_pending += 1;
                    stats.act_oldest_pending_seconds = stats.act_oldest_pending_seconds.max(age);
                }
                oml_domain::admin_act::AdminActState::Expired => {
                    let since = age.saturating_sub(
                        u64::try_from(oml_domain::admin_act::PENDING_LIFE_SECS).unwrap_or(0),
                    );
                    if since < 7 * 86_400 {
                        stats.acts_expired += 1;
                    }
                }
                _ => {}
            }
            if age < 86_400 && act.class() == oml_domain::admin_act::AdminActClass::Narrowing {
                if act.target.get("offensive") == Some(&serde_json::Value::Bool(true)) {
                    stats.acts_offensive += 1;
                }
                let by = act.actor_person.as_ref().map(|p| p.as_str().to_owned());
                *burst.entry(by).or_insert(0_u64) += 1;
            }
            if act.sole_admin {
                stats.acts_sole_admin += 1;
            }
            if act.act == oml_domain::admin_act::AdminActKind::RelinkKeys
                && act.state_at(&now) == oml_domain::admin_act::AdminActState::PendingConfirmation
            {
                stats.relinks_pending += 1;
                stats.relink_oldest_pending_seconds = stats.relink_oldest_pending_seconds.max(age);
            }
            if act.timebox() && act.state == oml_domain::admin_act::AdminActState::Effective {
                stats.timeboxes_unsettled += 1;
            }
            if act.reason.is_none() {
                stats.acts_without_reason += 1;
            }
        }
        stats.narrowing_burst = burst.into_values().max().unwrap_or(0);
        // A disabled person's keys with no re-link in force, and re-linked
        // keys paused until rotated (ADR-0097, amendment of 2026-12-05).
        let mut disabled: std::collections::BTreeSet<oml_domain::name::Name> =
            std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let page = self
                .journal
                .web_entries(tenant_id, after.as_ref(), 500)
                .await?;
            disabled.extend(
                page.iter()
                    .filter(|e| e.disabled_at.is_some() && !e.pending)
                    .map(|e| e.user.clone()),
            );
            match page.last() {
                Some(last) if page.len() == 500 => after = Some(last.email.digest()),
                _ => break,
            }
        }
        for person in disabled {
            let covered = self.relink_covered(tenant_id, &person).await?;
            let n = (covered.linked.len() + covered.issued.len()) as u64;
            if n > 0 {
                stats.keys_disabled_person_unmanaged += n;
                stats
                    .disabled_persons_unmanaged
                    .push(person.as_str().to_owned());
            }
        }
        // An enable's re-link back a holder still owes (relink-5).
        let acts = self.journal.admin_acts(tenant_id, None).await?;
        for enable in acts.iter().filter(|a| {
            a.act == oml_domain::admin_act::AdminActKind::EnableUser
                && matches!(
                    a.state,
                    oml_domain::admin_act::AdminActState::Effective
                        | oml_domain::admin_act::AdminActState::Confirmed
                )
                && a.target.get("relink_back") == Some(&serde_json::Value::Bool(true))
        }) {
            let Some(user) = enable
                .target
                .get("user")
                .and_then(serde_json::Value::as_str)
                .and_then(|u| oml_domain::name::Name::parse(u).ok())
            else {
                continue;
            };
            if !self.person_signs_in(tenant_id, &user).await? {
                continue;
            }
            let enable_id = enable.act_id.to_string();
            for holder in self.relink_holders_of(tenant_id, &user).await? {
                let begun = acts.iter().any(|a| {
                    a.act == oml_domain::admin_act::AdminActKind::RelinkKeys
                        && matches!(
                            a.state_at(&now),
                            oml_domain::admin_act::AdminActState::PendingConfirmation
                                | oml_domain::admin_act::AdminActState::Effective
                                | oml_domain::admin_act::AdminActState::Confirmed
                        )
                        && a.target
                            .get("enable_act_id")
                            .and_then(serde_json::Value::as_str)
                            == Some(enable_id.as_str())
                        && a.target.get("person").and_then(serde_json::Value::as_str)
                            == Some(holder.as_str())
                });
                if begun {
                    continue;
                }
                let covered = self.relink_back_covered(tenant_id, &holder, &user).await?;
                let n = (covered.linked.len() + covered.issued.len()) as u64;
                if n > 0 {
                    stats.keys_relink_back_skipped += n;
                    if !stats
                        .relink_back_skipped_holders
                        .iter()
                        .any(|h| h == holder.as_str())
                    {
                        stats
                            .relink_back_skipped_holders
                            .push(holder.as_str().to_owned());
                    }
                }
            }
        }
        for key in self.journal.live_keys(tenant_id).await? {
            if let Some(s) = key
                .suspended
                .as_ref()
                .filter(|s| s.cause == crate::types::SuspensionCause::Relink)
            {
                stats.keys_relink_paused += 1;
                let age =
                    u64::try_from((now.unix_micros() - s.at.unix_micros()).max(0) / 1_000_000)
                        .unwrap_or(0);
                stats.relink_paused_oldest_seconds = stats.relink_paused_oldest_seconds.max(age);
            }
        }
        // The suspensions (ADR-0097 d8, d21) and the freeze (d8).
        let window = crate::types::UNLINKED_ADMIN_KEY_WINDOW_SECS * 1_000_000;
        let mut days_left: Option<u64> = None;
        for key in self.journal.web_unlinked_admin_keys(tenant_id).await? {
            if let Some(s) = key
                .suspended
                .as_ref()
                .filter(|s| s.cause == crate::types::SuspensionCause::Unlinked)
            {
                stats.keys_unlinked_suspended += 1;
                let left =
                    (window - (now.unix_micros() - s.at.unix_micros())).max(0) / 86_400_000_000;
                let left = u64::try_from(left).unwrap_or(0);
                days_left = Some(days_left.map_or(left, |d| d.min(left)));
            }
        }
        stats.unlinked_days_left = days_left.unwrap_or(0);
        for act in self.open_disputes(tenant_id).await? {
            if let Some(user) = act
                .target
                .get("user")
                .and_then(serde_json::Value::as_str)
                .and_then(|u| oml_domain::name::Name::parse(u).ok())
            {
                stats.keys_suspended += self
                    .admin_keys_of(tenant_id, &user)
                    .await?
                    .iter()
                    .filter(|k| {
                        k.suspended
                            .as_ref()
                            .is_some_and(|s| s.act_id == Some(act.act_id))
                    })
                    .count() as u64;
            }
        }
        stats.disputes_open = u64::from(self.freeze(tenant_id).await?.is_some());
        stats.settlements_due = self.settlements_due(tenant_id).await?;
        stats.issuer_unexpected_shape = self.issuer_unexpected_shapes(tenant_id).await?;
        (stats.recoveries_pending, stats.recoveries_overdue) =
            self.recovery_counts(tenant_id).await?;
        stats.authentication_coverage_days = self.authentication_coverage_days().await?;
        stats.authentication_write_failures = self.authentication_write_failures();
        // The release lines (ADR-0085 d12): one read of the tenant's
        // releases, and each published one's manifest checked for members
        // that dropped out.
        let mut newest = std::collections::BTreeMap::new();
        for release in self.journal.releases(tenant_id, None, None).await? {
            if release.awaits_acknowledgement() {
                stats.release_withdrawals_unacknowledged += 1;
            }
            let gates = self
                .journal
                .release_gates(tenant_id, release.release_id)
                .await?;
            let of = |g: oml_domain::release::Gate| {
                gates
                    .iter()
                    .find(|r| r.gate == g && r.manifest_digest == release.manifest_digest)
            };
            match release.state {
                oml_domain::release::ReleaseState::Proposed => {
                    let suite = self
                        .journal
                        .release_members(tenant_id, release.release_id)
                        .await?
                        .iter()
                        .any(|m| m.kind == oml_domain::MemoryKind::Test);
                    let list = self.gate_list(tenant_id, release.workspace_id).await?.gates;
                    if list.applies(oml_domain::release::Gate::Tests, suite)
                        && of(oml_domain::release::Gate::Tests).is_none()
                    {
                        stats.proposals_without_gate_run += 1;
                    }
                    if list.applies(oml_domain::release::Gate::Impact, suite)
                        && self
                            .impact_stale(
                                tenant_id,
                                &release,
                                of(oml_domain::release::Gate::Impact),
                                &mut newest,
                            )
                            .await?
                    {
                        stats.proposals_impact_stale += 1;
                    }
                    if [
                        oml_domain::release::Gate::Tests,
                        oml_domain::release::Gate::Impact,
                    ]
                    .into_iter()
                    .any(|g| {
                        of(g).is_some_and(|r| r.outcome == oml_domain::release::GateOutcome::Failed)
                    }) {
                        stats.proposals_gate_blocked += 1;
                    }
                }
                oml_domain::release::ReleaseState::Published
                    if gates.iter().any(|g| !g.overrides.is_empty()) =>
                {
                    stats.releases_overridden += 1;
                }
                _ => {}
            }
            if release.state == oml_domain::release::ReleaseState::Published {
                let view = self.release_view(release).await?;
                if !view.degraded.is_empty() {
                    stats.releases_degraded += 1;
                }
                if view.latest_by.is_some() {
                    stats.releases_repointed += 1;
                }
            }
        }
        let (scope, rate, cap) = self.run_refusals(tenant_id);
        stats.gate_runs_scope_refused = scope;
        stats.test_runs_capped = rate + cap;
        if all.is_empty() {
            return Ok(stats);
        }
        let reviewers: Vec<_> = self
            .journal
            .web_person_reviewers(tenant_id)
            .await?
            .into_iter()
            .filter(|r| r.key.revoked_at.is_none() && !r.key.expired_at(&now))
            .collect();
        for fix in &all {
            match fix.state {
                FixState::Reverted => stats.reverted += 1,
                FixState::Confirmed | FixState::Superseded => {}
                FixState::Unconfirmed => {
                    stats.unconfirmed += 1;
                    let age = (now.unix_micros() - fix.fixed_at.unix_micros()).max(0) / 1_000_000;
                    stats.oldest_unconfirmed_seconds = stats
                        .oldest_unconfirmed_seconds
                        .max(u64::try_from(age).unwrap_or(0));
                    if fix.loosens_guardrail {
                        stats.loosening_guardrail += 1;
                    }
                    let ids: Vec<Uuid> = self
                        .journal
                        .workspace_ancestry(tenant_id, fix.workspace_id)
                        .await?
                        .unwrap_or_default()
                        .iter()
                        .map(|w| w.workspace_id)
                        .collect();
                    let mut any = false;
                    let mut other = false;
                    for r in &reviewers {
                        if effective_roles(&r.grants, &r.denials, &ids).contains(&Role::Reviewer) {
                            any = true;
                            // The settlement's own predicates, so a key that
                            // counts as no one, acts for the admin's person on
                            // any reading, or is refused by the lineage rule
                            // its confirmation applies, is no other person
                            // (#508 N2).
                            if self.confirms_as_other_person(&r.key, fix).await? {
                                other = true;
                            }
                        }
                    }
                    if !any {
                        stats.without_person_reviewer += 1;
                    } else if !other {
                        stats.admin_person_only += 1;
                    }
                }
            }
        }
        Ok(stats)
    }

    /// [`Self::fix_stats`] of the admin key's tenant, for the admin rescan
    /// report's doctor lines (ADR-0089 d15).
    ///
    /// # Errors
    /// A key that is not an admin's, and the store's.
    pub async fn admin_fix_stats(
        &self,
        bearer: impl Into<Bearer<'_>>,
    ) -> Result<FixStats, AppError> {
        // A maintenance key reads the rescan window's counts too (ADR-0097
        // d18; review finding surface-1).
        let admin = self.counts_caller(bearer, "rescan").await?.key;
        self.fix_stats(admin.tenant_id).await
    }
}

/// What a fix's new version carries.
struct FixVersion {
    kind: MemoryKind,
    body: String,
    format: FormatFields,
    guardrail: Option<Box<GuardrailFields>>,
    kind_fields: Option<Box<KindFields>>,
    valid: ValidTime,
    retirement: bool,
    derives_from: Vec<Uuid>,
    /// Principals and key ids its lineage gains beyond its author's and
    /// the replaced version's.
    lineage: (Vec<String>, Vec<Uuid>),
}

/// Why an import rollback's member act refused one member, named on the
/// member as its `state`: an imported retirement, which no demotion takes;
/// a vocabulary claim, which is neither demoted nor retired; a frozen
/// workspace; or another refusal of that member alone. `None` for a
/// failure of the act itself, the store's or a moved head, which refuses
/// the whole rollback.
fn unrollable(e: &AppError) -> Option<&'static str> {
    match e {
        AppError::Store(_) => None,
        AppError::DemoteKindUnsupported {
            retirement: true, ..
        } => Some("retirement"),
        AppError::DemoteKindUnsupported { .. }
        | AppError::TermRetirement
        | AppError::VocabularyTarget(_) => Some("vocabulary"),
        AppError::WorkspaceFrozen { .. } => Some("frozen"),
        _ => Some("refused"),
    }
}
