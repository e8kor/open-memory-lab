//! Workspace imports (ADR-0084 d6-d11, R11, I4; #426): a person's contributor
//! key imports a decrypted bundle it uploaded through one upload session
//! (ADR-0004 d3) into an in-progress workspace. The bundle is verified
//! before anything is written, the plan is made against the target, and
//! every version written lands held by the importer, with the source's
//! origin kind and its provenance. The import binds the upload in the
//! transaction that starts it, and nulls the upload's key when it ends:
//! that is d11's shred (I4).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use uuid::Uuid;

use oml_bundle::plan::{self, Outcome, Plan, PlannedKey, TargetTip, TargetView};
use oml_bundle::{
    BundleError, EdgeKind, Limits, Source, VerifiedBundle, VerifyOptions, VersionEntry,
    VersionLine, import_idempotency_key, manifest_signed_bytes, sha256_digest,
};
use oml_domain::anchor::Anchor;
use oml_domain::claim_kinds::TestShape;
use oml_domain::envelope::event_types;
use oml_domain::import::ImportState;
use oml_domain::name::{NamedKind, Reference};
use oml_domain::origin::OriginKind;
use oml_domain::signup::Quota;
use oml_domain::upload::{self, UploadRefusal, UploadState};
use oml_domain::{EventTime, MemoryKind, Role, UsedBy, WorkspaceStatus};

use super::busy::BusyGuard;
use super::{App, BULK_CHAIN_RETRIES, Caller};
use crate::ports::{
    Clock, ConnectionStore, IdGen, JournalStore, MetadataFold, Scanner, Signer, StoreError,
    WebStore,
};
use crate::types::{
    AppError, Bearer, ImportBegin, ImportEnded, ImportLedgerEntry, ImportListing, ImportRecord,
    ImportRefusal, ImportTargetView, ImportTip as ImportTipRow, ImportedVersion, ImportedWrite,
    KindFields, OnSimilar, ProposeClaimEdge, SubmitRequest, SubmitVerb, SupersedeRequest,
    UploadSession,
};

/// What `POST /v2/imports` asks (ADR-0084 d15, as the coordinator decided
/// 2026-11-17): the completed upload holding the decrypted bundle, the
/// target, and the bundle's checks.
#[derive(Debug, Clone)]
pub struct ImportRequest {
    pub upload_id: Uuid,
    /// An in-progress workspace, or a bare name the import creates in
    /// progress (d6).
    pub target: Reference,
    /// Plan only: nothing is written and the upload is not bound (d8).
    pub dry_run: bool,
    pub allow_older: bool,
    /// The source key's fingerprint, out of band (d5); a first import from
    /// a source requires it (R11).
    pub expect_key: Option<String>,
    /// The source tenant id the importer expects (R13).
    pub expect_tenant: Option<String>,
}

/// A same-server copy (ADR-0084 d14; decision 10 of 2026-11-29; C1 of
/// 2026-11-30): `POST /v2/imports {from, target, dry_run?}`.
#[derive(Debug, Clone)]
pub struct CopyRequest {
    /// The source workspace, by id or name.
    pub from: Reference,
    /// The source's published release, by label; `None` takes the
    /// workspace's default, `history` in a user root and the latest
    /// published release elsewhere.
    pub release: Option<String>,
    /// An open workspace, or a bare name the copy creates.
    pub target: Reference,
    /// Plan only: nothing is written.
    pub dry_run: bool,
}

/// Where a copy's versions come from: the source workspace and the
/// release label it streamed, `None` for a user root's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopySource {
    pub workspace_id: Uuid,
    pub release: Option<String>,
}

/// What an import reads its bundle from: a bound upload, or this server's
/// own copy of a workspace, which stages nothing.
#[derive(Debug)]
enum Staged {
    Upload(Box<UploadSession>),
    Copy(CopySource),
}

/// The plan as a dry run answers it, and as an import carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub plan: Plan,
    pub source: Source,
    pub exported_at: String,
    /// The digest of the source manifest's signed bytes.
    pub manifest_digest: String,
    /// The target, or `None` for a new name the import would create.
    pub target_workspace_id: Option<Uuid>,
    /// Edges of the bundle the import would propose, and those it reports
    /// without a proposal (d6).
    pub edges_proposable: u64,
    pub edges_reported: u64,
}

/// A dry run's plan, or a finished import's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportAnswer {
    Planned(ImportPlan),
    Imported(ImportRecord),
}

/// Where the target stands before anything is written.
enum Target {
    Existing(Uuid),
    New(oml_domain::name::Name),
}

/// What `POST /v2/imports` starts (ADR-0084 I10): a dry run's plan, or an
/// import whose upload is bound and whose row is `running`, to be run by
/// [`App::import_finish`] after the request answers.
#[derive(Debug)]
pub enum ImportStart {
    Planned(Box<ImportPlan>),
    Started(Box<ImportJob>),
}

/// A begun import, owning what its run reads: the verified bundle, the
/// plan, the target's view, the bound upload and its place in the busy
/// gate (I13), which it holds until it is dropped.
pub struct ImportJob {
    api_key: String,
    caller: Caller,
    record: ImportRecord,
    planned: ImportPlan,
    verified: VerifiedBundle,
    view: ImportTargetView,
    staged: Staged,
    _busy: BusyGuard,
}

impl std::fmt::Debug for ImportJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportJob")
            .field("record", &self.record)
            .finish_non_exhaustive()
    }
}

impl ImportJob {
    /// The import's row as it began, `running`.
    #[must_use]
    pub fn record(&self) -> &ImportRecord {
        &self.record
    }
}

/// How a run ended: the import's row, and the reason its upload's staging
/// key could not be shredded, which the caller logs (I11).
#[derive(Debug)]
pub struct ImportFinished {
    pub import: Result<ImportRecord, AppError>,
    pub shred_failure: Option<String>,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `POST /v2/imports` run in one call: the plan of a dry run, or the
    /// finished import. The route starts the run and answers before it
    /// ends (I10); this is the same import for an in-process caller. A
    /// staging key that could not be shredded is a store failure here.
    pub async fn import_bundle(
        &self,
        api_key: &str,
        req: &ImportRequest,
        code_of: &(dyn Fn(AppError) -> String + Send + Sync),
    ) -> Result<ImportAnswer, AppError> {
        match self.import_start(api_key, req).await? {
            ImportStart::Planned(plan) => Ok(ImportAnswer::Planned(*plan)),
            ImportStart::Started(job) => {
                let finished = self.import_finish(*job, code_of).await;
                if let Some(reason) = finished.shred_failure {
                    return Err(AppError::Store(StoreError::Backend(reason)));
                }
                finished.import.map(ImportAnswer::Imported)
            }
        }
    }

    /// Verifies, plans and, unless a dry run, binds the upload and begins
    /// the import (ADR-0084 d6-d8, I4, I10, I12, I13).
    pub async fn import_start(
        &self,
        api_key: &str,
        req: &ImportRequest,
    ) -> Result<ImportStart, AppError> {
        let caller = self.authenticate(api_key).await?;
        require_importer(&caller)?;
        // The upload's state first: a bound or expired upload is refused
        // by its own reason whatever else runs (ADR-0084 I13).
        let session = self.import_upload(&caller, req.upload_id).await?;
        // I13: one import or dry run per tenant, and a bounded number in
        // the process, hold a bundle in memory at a time.
        let busy = self
            .imports_busy
            .try_enter(caller.key.tenant_id)
            .ok_or(AppError::ImportBusy)?;
        let target = self.import_target(&caller, &req.target, false).await?;

        let bytes = self.upload_bytes(&session).await?;
        let verified = oml_bundle::read_bundle(
            bytes.as_slice(),
            &VerifyOptions {
                limits: Limits {
                    max_total_bytes: self.uploads.max_bytes,
                    ..Limits::default()
                },
                expect_key: req.expect_key.clone(),
                expect_tenant: req.expect_tenant.clone(),
            },
        )
        .map_err(AppError::Bundle)?;
        drop(bytes);
        self.import_planned(
            api_key,
            caller,
            &Planning {
                dry_run: req.dry_run,
                allow_older: req.allow_older,
                expect_key: req.expect_key.is_some(),
            },
            busy,
            target,
            verified,
            Staged::Upload(Box::new(session)),
        )
        .await
    }

    /// The plan, the meters' pre-pass and, unless a dry run, the begun
    /// import, for an upload's bundle or a copy's (ADR-0084 d6-d8, d14).
    #[allow(
        clippy::too_many_arguments,
        reason = "one import's inputs, read once by its two entries"
    )]
    async fn import_planned(
        &self,
        api_key: &str,
        caller: Caller,
        planning: &Planning,
        mut busy: BusyGuard,
        target: Target,
        verified: VerifiedBundle,
        staged: Staged,
    ) -> Result<ImportStart, AppError> {
        let key = &caller.key;
        let manifest = &verified.contents.manifest;
        let manifest_digest =
            sha256_digest(&manifest_signed_bytes(manifest).map_err(AppError::Bundle)?);

        let view = match &target {
            Target::Existing(id) => {
                self.journal
                    .import_target_view(
                        key.tenant_id,
                        *id,
                        &manifest.source.server_id,
                        &manifest.source.tenant_id,
                        source_workspace(manifest),
                    )
                    .await?
            }
            Target::New(_) => ImportTargetView::default(),
        };
        // R11: the first import from a source pins the key it names, so
        // it names one.
        if view.ledger.is_none() && !planning.expect_key {
            return Err(AppError::ImportExpectKeyRequired);
        }
        // Equivalence is the format's diff (ADR-0056 d11) once the claim
        // key, media type, kind fields and valid time match (ADR-0084
        // decision 12). The target versions it may compare are read first,
        // since the planner is pure.
        let compared = self
            .equivalence_candidates(key.tenant_id, &verified, &view)
            .await?;
        let formats = self.formats.clone();
        let plan = plan::plan_import(
            &verified,
            &target_view(&view),
            planning.allow_older,
            &|v, t| {
                Uuid::parse_str(&t.artifact_id)
                    .ok()
                    .and_then(|id| compared.get(&id))
                    .is_some_and(|target| {
                        bundle_body(v, &verified).is_ok_and(|body| {
                            equivalent_versions(&*formats, v, &body, &ComparedVersion::of(target))
                        })
                    })
            },
        )
        .map_err(AppError::Bundle)?;
        let (edges_proposable, edges_reported) = edge_counts(&verified);

        // d7's pre-pass: the whole plan fits the target account's meters,
        // or nothing is written.
        let (memories, bytes_planned, writes) =
            planned_charges(&plan, &tips_by_source(&verified), &verified);
        let ceiling = self.ceiling_for(key.tenant_id, key.user).await?;
        self.require_within(
            key.tenant_id,
            ceiling.as_ref(),
            &[
                (Quota::Memories, memories),
                (Quota::TextBytes, bytes_planned),
                (Quota::WritesPerMonth, writes),
            ],
        )
        .await
        .map_err(|e| match e {
            AppError::QuotaReached(reached) => AppError::ImportOverQuota(reached),
            other => other,
        })?;

        let planned = ImportPlan {
            plan,
            source: manifest.source.clone(),
            exported_at: manifest.exported_at.clone(),
            manifest_digest,
            target_workspace_id: match &target {
                Target::Existing(id) => Some(*id),
                Target::New(_) => None,
            },
            edges_proposable,
            edges_reported,
        };
        if planning.dry_run {
            return Ok(ImportStart::Planned(Box::new(planned)));
        }

        let target_id = match target {
            Target::Existing(id) => id,
            Target::New(name) => {
                // D4: created `standard`; a person's reviewer key marks it
                // in progress afterwards if the team wants (I16 superseded).
                self.create_workspace_as(&caller, &name, None, None, false, None)
                    .await?
                    .workspace
                    .workspace_id
            }
        };
        let now = self.clock.now();
        let import = ImportRecord {
            tenant_id: key.tenant_id,
            import_id: self.ids.new_id(),
            target_workspace_id: target_id,
            importer_key_id: key.key_id,
            upload_id: match &staged {
                Staged::Upload(session) => Some(session.upload_id),
                Staged::Copy(_) => None,
            },
            source_server_id: planned.source.server_id.clone(),
            source_tenant_id: planned.source.tenant_id.clone(),
            source_workspace: source_workspace(manifest).to_owned(),
            manifest_digest: planned.manifest_digest.clone(),
            signer_fingerprint: planned.plan.signer_fingerprint.clone(),
            authenticated: planned.plan.authenticated,
            allow_older: planned.plan.allow_older_used,
            state: ImportState::Running,
            position: 0,
            counts: BTreeMap::new(),
            refusals: Vec::new(),
            created_at: now.clone(),
            ended_at: None,
        };
        // I4, I12: the upload binds and the source's key is pinned in the
        // transaction that starts the import.
        match self.journal.import_begin(&import, &now).await? {
            ImportBegin::Begun => {}
            ImportBegin::KeyPinned { pinned } => {
                return Err(AppError::Bundle(BundleError::SourceKeyChanged {
                    detail: format!(
                        "signed by {}, the ledger pins {pinned}",
                        import.signer_fingerprint
                    ),
                }));
            }
            ImportBegin::NotBindable => {
                let Staged::Upload(session) = &staged else {
                    return Err(AppError::Store(StoreError::Backend(
                        "a copy binds no upload".to_owned(),
                    )));
                };
                let state = self
                    .journal
                    .upload_session(key.tenant_id, session.upload_id)
                    .await?
                    .map_or(UploadState::Abandoned, |s| s.state);
                let expired = state == UploadState::Expired
                    || (state == UploadState::Completed
                        && session
                            .expires_at
                            .as_ref()
                            .is_some_and(|e| e.unix_micros() <= now.unix_micros()));
                return Err(AppError::Upload(if expired {
                    UploadRefusal::Expired
                } else {
                    UploadRefusal::SessionInvalid { state }
                }));
            }
        }
        busy.running_import(import.import_id);
        Ok(ImportStart::Started(Box::new(ImportJob {
            api_key: api_key.to_owned(),
            caller,
            record: import,
            planned,
            verified,
            view,
            staged,
            _busy: busy,
        })))
    }

    /// Runs a begun import to its end: writes the plan, journals
    /// `workspace.imported` or ends the row `failed`, and shreds the bound
    /// upload's key, done or failed (d11, I4, I10).
    pub async fn import_finish(
        &self,
        job: ImportJob,
        code_of: &(dyn Fn(AppError) -> String + Send + Sync),
    ) -> ImportFinished {
        let tips = tips_by_source(&job.verified);
        let run = self
            .import_run(
                &job.api_key,
                &job.caller,
                &job.record,
                &job.planned,
                &job.verified,
                &job.view,
                &tips,
                match &job.staged {
                    Staged::Copy(copy) => Some(copy),
                    Staged::Upload(_) => None,
                },
                code_of,
            )
            .await;
        // A copy staged nothing, so it has no key to shred (ADR-0084 d14).
        let shred_failure = match &job.staged {
            Staged::Upload(session) => self.shred_bound_upload(session).await.err(),
            Staged::Copy(_) => None,
        };
        let import = match run {
            Ok(()) => self
                .journal
                .import_record(job.record.tenant_id, job.record.import_id)
                .await
                .map_err(AppError::from)
                .and_then(|r| r.ok_or(AppError::NotFound)),
            Err(e) => Err(e),
        };
        ImportFinished {
            import,
            shred_failure,
        }
    }

    /// `GET /v2/imports/{id}`: the import as its importing key sees it, and
    /// as a person's `<user>-web` sees an import any key of the person ran,
    /// a key whose user is the session's person (ADR-0084 d15; ADR-0096
    /// d6). Any other caller and any other import is `access.not_found`.
    pub async fn import_status(
        &self,
        bearer: impl Into<Bearer<'_>>,
        import_id: Uuid,
    ) -> Result<ImportRecord, AppError> {
        let key = self.authenticate_bearer(bearer.into()).await?.key;
        let import = self
            .journal
            .import_record(key.tenant_id, import_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if import.importer_key_id == key.key_id {
            return Ok(import);
        }
        if super::auth::is_web_session_key(&key)
            && let Some(root) = key.user
            && self
                .journal
                .key(key.tenant_id, import.importer_key_id)
                .await?
                .is_some_and(|importer| importer.user == Some(root))
        {
            return Ok(import);
        }
        Err(AppError::NotFound)
    }

    /// The tenant's imports by state, for the doctor's metrics.
    pub async fn import_stats(
        &self,
        tenant_id: Uuid,
    ) -> Result<crate::types::ImportStats, AppError> {
        let now = self.clock.now();
        let stopped_before = EventTime::from_unix_micros(
            now.unix_micros()
                .saturating_sub(oml_domain::import::STOPPED_AFTER_MICROS),
        )
        .unwrap_or(now);
        Ok(self
            .journal
            .import_stats(tenant_id, &stopped_before)
            .await?)
    }

    /// The target tips an import may find equivalent (ADR-0084 decision
    /// 12): a key the last import from this source wrote, whose digest the
    /// bundle's tip does not match, neither side a retirement. Read in one
    /// statement, by id.
    async fn equivalence_candidates(
        &self,
        tenant_id: Uuid,
        bundle: &VerifiedBundle,
        view: &ImportTargetView,
    ) -> Result<BTreeMap<Uuid, crate::types::MemoryRecord>, AppError> {
        let tips: BTreeMap<&str, &ImportTipRow> = view
            .tips
            .iter()
            .map(|t| (t.claim_key.as_str(), t))
            .collect();
        let mut ids = Vec::new();
        for entry in &bundle.contents.versions {
            if let VersionEntry::Version(v) = entry
                && !v.retirement
                && let Some(t) = tips.get(v.claim_key.as_str())
                && t.written_by_import
                && !t.retirement
                && t.body_digest != v.plaintext_digest
                && !ids.contains(&t.memory_id)
            {
                ids.push(t.memory_id);
            }
        }
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        Ok(self
            .journal
            .memories(tenant_id, &ids)
            .await?
            .into_iter()
            .map(|m| (m.memory_id, m))
            .collect())
    }

    /// The caller's completed import upload; another key's, or none, is
    /// `access.not_found` (ADR-0004 d3).
    async fn import_upload(
        &self,
        caller: &Caller,
        upload_id: Uuid,
    ) -> Result<UploadSession, AppError> {
        let key = &caller.key;
        let session = self
            .journal
            .upload_session(key.tenant_id, upload_id)
            .await?
            .filter(|s| s.key_id == key.key_id)
            .ok_or(AppError::NotFound)?;
        let now = self.clock.now();
        if session.state == UploadState::Expired
            || (session.state.counts_against_limits()
                && session
                    .expires_at
                    .as_ref()
                    .is_some_and(|e| e.unix_micros() <= now.unix_micros()))
        {
            return Err(AppError::Upload(UploadRefusal::Expired));
        }
        if session.state != UploadState::Completed {
            return Err(AppError::Upload(UploadRefusal::SessionInvalid {
                state: session.state,
            }));
        }
        Ok(session)
    }

    /// D4 (amends d6): an existing target is a `development` workspace, in
    /// progress or `standard`, or a `protected` one, that the caller writes;
    /// a `frozen` one is `import.target_frozen`. An absent bare name is one
    /// the import creates `standard`.
    /// A copy (`copy`) lands in an open workspace alone: a `protected` one
    /// is `import.copy_target_protected` (ADR-0084 d14, decision 10).
    async fn import_target(
        &self,
        caller: &Caller,
        target: &Reference,
        copy: bool,
    ) -> Result<Target, AppError> {
        let key = &caller.key;
        let id = self.resolve(key, NamedKind::Workspace, target).await?;
        let Some(ancestry) = self.journal.workspace_ancestry(key.tenant_id, id).await? else {
            return match target {
                Reference::Name(name) => Ok(Target::New(name.clone())),
                _ => Err(AppError::NotFound),
            };
        };
        self.require_access(caller, id, Role::Submitter, "import")
            .await?;
        let node = ancestry.first().ok_or(AppError::NotFound)?;
        match node.status {
            WorkspaceStatus::Protected if copy => {
                Err(AppError::ImportCopyTargetProtected { workspace_id: id })
            }
            WorkspaceStatus::Development | WorkspaceStatus::Protected => Ok(Target::Existing(id)),
            WorkspaceStatus::Frozen => Err(AppError::ImportTargetFrozen { workspace_id: id }),
        }
    }

    /// The upload's plaintext, in part order.
    /// The digest is recomputed over what is read: bytes changed at rest
    /// after completion are `upload.digest_mismatch` (ADR-0004 d3, readings
    /// of 2026-11-18).
    async fn upload_bytes(&self, session: &UploadSession) -> Result<Vec<u8>, AppError> {
        use sha2::{Digest, Sha256};
        let mut bytes = Vec::with_capacity(usize::try_from(session.size).unwrap_or(0));
        let mut hash = Sha256::new();
        for n in 1..=upload::part_count(session.size) {
            let part = self.upload_part(session, n).await?;
            hash.update(&part);
            bytes.extend_from_slice(&part);
        }
        let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if digest != session.sha256 {
            return Err(AppError::Upload(UploadRefusal::DigestMismatch));
        }
        Ok(bytes)
    }

    /// Writes the plan, then journals `workspace.imported`. A version the
    /// target refuses is skipped and named; a store failure ends the
    /// import `failed`, and what it wrote stays held (d11, d13).
    #[allow(
        clippy::too_many_arguments,
        reason = "one import's inputs, read once by the caller"
    )]
    async fn import_run(
        &self,
        api_key: &str,
        caller: &Caller,
        import: &ImportRecord,
        planned: &ImportPlan,
        verified: &VerifiedBundle,
        view: &ImportTargetView,
        tips: &BTreeMap<(String, u64), &VersionLine>,
        copy: Option<&CopySource>,
        code_of: &(dyn Fn(AppError) -> String + Send + Sync),
    ) -> Result<(), AppError> {
        let key = &caller.key;
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut refusals: Vec<ImportRefusal> = Vec::new();
        // I14: every version this import wrote, journalled by
        // `workspace.imported`.
        let mut versions: Vec<Value> = Vec::new();
        // Source artifact id to the target version that carries it, for
        // edges: earlier imports' and this one's.
        let mut carried: BTreeMap<String, Uuid> = view.carried.iter().cloned().collect();
        let target_tips: BTreeMap<&str, (Uuid, u32)> = view
            .tips
            .iter()
            .map(|t| (t.claim_key.as_str(), (t.memory_id, t.version)))
            .collect();

        for planned_key in &planned.plan.keys {
            let outcome = planned_key.outcome;
            if !matches!(
                outcome,
                Outcome::New | Outcome::Changed | Outcome::Removed | Outcome::Conflict
            ) {
                *counts.entry(outcome.as_str().to_owned()).or_default() += 1;
                continue;
            }
            let source = planned_key
                .source
                .as_ref()
                .and_then(|(id, v)| tips.get(&(id.clone(), *v)).copied());
            let (source_id, source_version) = planned_key
                .source
                .clone()
                .unwrap_or_else(|| (String::new(), 0));
            // I14: the write's own commit records it.
            let record = ImportedWrite {
                import_id: import.import_id,
                source_artifact_id: source_id.clone(),
                source_version,
                outcome: outcome.as_str().to_owned(),
                provenance: provenance(
                    &planned.source,
                    import.import_id,
                    source,
                    outcome == Outcome::Conflict,
                ),
            };
            let written = self
                .write_planned(
                    caller,
                    import,
                    verified,
                    planned_key,
                    source,
                    target_tips.get(planned_key.claim_key.as_str()).copied(),
                    &record,
                )
                .await;
            match written {
                Ok((memory_id, replayed)) => {
                    // A replay committed nothing: an earlier import's write,
                    // which this import records as its own too.
                    if replayed
                        && let Err(e) = self
                            .journal
                            .import_version_recorded(
                                key.tenant_id,
                                import.import_id,
                                &ImportedVersion {
                                    memory_id,
                                    source_artifact_id: record.source_artifact_id.clone(),
                                    source_version,
                                    outcome: record.outcome.clone(),
                                    provenance: record.provenance.clone(),
                                },
                            )
                            .await
                    {
                        return self.fail_import(import, &counts, &refusals, e.into()).await;
                    }
                    versions.push(json!({
                        "memory_id": memory_id.to_string(),
                        "source": {"artifact_id": source_id, "version": source_version},
                        "outcome": outcome.as_str(),
                    }));
                    carried.insert(source_id, memory_id);
                    *counts.entry(outcome.as_str().to_owned()).or_default() += 1;
                }
                Err(e) if fatal(&e) => {
                    return self.fail_import(import, &counts, &refusals, e).await;
                }
                Err(e) => {
                    refusals.push(ImportRefusal {
                        claim_key: planned_key.claim_key.clone(),
                        source_artifact_id: source_id,
                        source_version,
                        code: code_of(e),
                    });
                    *counts.entry("refused".to_owned()).or_default() += 1;
                }
            }
        }

        // d6: claim edges whose two ends the target carries become the
        // importer's proposals; every other edge is reported, unproposed.
        let mut proposed = 0_u64;
        let mut reported = 0_u64;
        for edge in &verified.contents.edges {
            let ends = (carried.get(&edge.src), carried.get(&edge.dst));
            match (edge.kind, ends) {
                (EdgeKind::Claim, (Some(from), Some(to))) => {
                    let req = ProposeClaimEdge {
                        from_artifact_id: *from,
                        to_artifact_id: *to,
                        label: edge.label.clone().unwrap_or_default(),
                    };
                    let idem = format!(
                        "import:{}:{}:{}:edge:{}:{}",
                        import.target_workspace_id,
                        planned.source.server_id,
                        planned.source.tenant_id,
                        edge.src,
                        edge.dst
                    );
                    match self.propose_claim_edge(api_key, &req, Some(&idem)).await {
                        Ok(_) => proposed += 1,
                        Err(e) if fatal(&e) => {
                            return self.fail_import(import, &counts, &refusals, e).await;
                        }
                        Err(e) => {
                            // Named like a skipped version, so the
                            // importer reads why (d6, d11).
                            refusals.push(ImportRefusal {
                                claim_key: format!("edge:{}:{}", edge.src, edge.dst),
                                source_artifact_id: edge.src.clone(),
                                source_version: 0,
                                code: code_of(e),
                            });
                            reported += 1;
                        }
                    }
                }
                _ => reported += 1,
            }
        }
        counts.insert("edges_proposed".to_owned(), proposed);
        counts.insert("edges_reported".to_owned(), reported);
        // d13: a marker for a version already imported is counted, and
        // writes a notice to each person holding reviewer on the target,
        // naming the target's version only (decision 8 of 2026-11-29).
        counts.insert(
            "erasure_markers".to_owned(),
            planned.plan.erasure_notices.len() as u64,
        );
        let notices = self
            .erasure_notices(key.tenant_id, import, view, &planned.plan.erasure_notices)
            .await?;

        let manifest = &verified.contents.manifest;
        let ledger = ImportLedgerEntry {
            exported_at: match &view.ledger {
                Some(l) if l.exported_at > manifest.exported_at => l.exported_at.clone(),
                _ => manifest.exported_at.clone(),
            },
            release_label: manifest.release.as_ref().map(|r| r.label.clone()),
            release_manifest_digest: manifest.release.as_ref().map(|r| r.manifest_digest.clone()),
            signer_fingerprint: planned.plan.signer_fingerprint.clone(),
        };
        let mut payload = json!({
            "import_id": import.import_id.to_string(),
            "workspace_id": import.target_workspace_id.to_string(),
            "manifest_digest": planned.manifest_digest,
            "source": {
                "server_id": planned.source.server_id,
                "tenant_id": planned.source.tenant_id,
                "workspace": import.source_workspace,
            },
            "exported_at": manifest.exported_at,
            "counts": counts,
            "refused": refusals.len(),
            "versions": versions,
            "authenticated": planned.plan.authenticated,
            "allow_older": planned.plan.allow_older_used,
            "signer_fingerprint": planned.plan.signer_fingerprint,
        });
        // A copy names its source workspace and release and has no upload
        // (ADR-0084 d14; C1 of 2026-11-30).
        match copy {
            Some(copy) => {
                payload["copy"] = json!({
                    "workspace_id": copy.workspace_id.to_string(),
                    "release": copy.release,
                });
            }
            None => payload["upload_digest"] = json!(self.upload_digest(import).await?),
        }
        let mut attempt = 0;
        loop {
            let prev = self.head_event(key.tenant_id).await?;
            let event = self.seal(
                prev.as_ref(),
                key.tenant_id,
                event_types::WORKSPACE_IMPORTED,
                &key.principal,
                Some(key.key_id),
                payload.clone(),
            )?;
            let fold = MetadataFold::WorkspaceImported(ImportEnded {
                import_id: import.import_id,
                target_workspace_id: import.target_workspace_id,
                source_server_id: planned.source.server_id.clone(),
                source_tenant_id: planned.source.tenant_id.clone(),
                source_workspace: import.source_workspace.clone(),
                counts: counts.clone(),
                refusals: refusals.clone(),
                ledger: ledger.clone(),
            });
            let mut reqs = vec![super::commit_request(event, fold, None)];
            for spec in notices.iter().cloned() {
                let prev = reqs
                    .last()
                    .map(|r| r.event.clone())
                    .expect("the import's event");
                let (event, fold) = self.notice_link(&prev, None, spec)?;
                reqs.push(super::commit_request(event, fold, None));
            }
            match self.commit_requests(reqs).await.map_err(AppError::from) {
                Err(e) if head_moved(&e) && attempt + 1 < BULK_CHAIN_RETRIES => attempt += 1,
                Err(e) => return self.fail_import(import, &counts, &refusals, e).await,
                Ok(_) => return Ok(()),
            }
        }
    }

    /// The erasure notices of an import (ADR-0084 d13; decision 8 of
    /// 2026-11-29): for each marker naming a source version an earlier
    /// import into this target carried, one notice to every person holding
    /// reviewer on the target, naming only the target's artifact id and
    /// version. None where no person holds reviewer there; doctor counts
    /// the open ones.
    async fn erasure_notices(
        &self,
        tenant_id: Uuid,
        import: &ImportRecord,
        view: &ImportTargetView,
        markers: &[(String, u64)],
    ) -> Result<Vec<super::notices::NoticeSpec>, AppError> {
        if markers.is_empty() {
            return Ok(Vec::new());
        }
        // The view lists each imported source version beside the target
        // version that carries it, row for row.
        let carried: BTreeMap<(String, u64), Uuid> = view
            .imported
            .iter()
            .cloned()
            .zip(view.carried.iter().map(|(_, id)| *id))
            .collect();
        let ids: Vec<Uuid> = markers
            .iter()
            .filter_map(|m| carried.get(m).copied())
            .collect();
        let recipients = self
            .reviewer_persons_of(tenant_id, import.target_workspace_id)
            .await?;
        if ids.is_empty() || recipients.is_empty() {
            return Ok(Vec::new());
        }
        // A target version already noticed, open or kept, is not noticed
        // again: a Keep stands, and one open notice per version is enough
        // (decision 8 of 2026-11-29; the fix-round reading of 2026-12-01).
        // An erasure notice is never dismissed (C5), so every cleared one
        // was kept or its version erased.
        let mut noticed: BTreeSet<(String, u64)> = BTreeSet::new();
        for person in &recipients {
            for n in self.journal.notices(tenant_id, person, true).await? {
                if n.kind != oml_domain::notice::NoticeKind::ImportErasure {
                    continue;
                }
                if let (Some(id), Some(version)) = (
                    n.detail.get("artifact_id").and_then(|v| v.as_str()),
                    n.detail.get("version").and_then(serde_json::Value::as_u64),
                ) {
                    noticed.insert((id.to_owned(), version));
                }
            }
        }
        Ok(self
            .journal
            .memories(tenant_id, &ids)
            .await?
            .into_iter()
            .filter(|m| m.status != oml_domain::MemoryStatus::Erased)
            .filter(|m| !noticed.contains(&(m.memory_id.to_string(), u64::from(m.version))))
            .map(|m| super::notices::NoticeSpec {
                kind: oml_domain::notice::NoticeKind::ImportErasure,
                recipients: recipients.clone(),
                detail: json!({
                    "artifact_id": m.memory_id.to_string(),
                    "version": m.version,
                }),
            })
            .collect())
    }

    /// `sha256:` and the upload's declared digest, which completion
    /// checked (ADR-0004 d3).
    async fn upload_digest(&self, import: &ImportRecord) -> Result<String, AppError> {
        Ok(self
            .journal
            .upload_session(import.tenant_id, import.upload_id.unwrap_or_default())
            .await?
            .map(|s| format!("sha256:{}", s.sha256))
            .unwrap_or_default())
    }

    /// One planned key's write, by the importing key, held (d6, d8). The
    /// version's idempotency key is d8's, so a retry writes nothing twice.
    #[allow(
        clippy::too_many_arguments,
        reason = "one planned key's write and the import it belongs to"
    )]
    async fn write_planned(
        &self,
        caller: &Caller,
        import: &ImportRecord,
        bundle: &VerifiedBundle,
        key: &PlannedKey,
        source: Option<&VersionLine>,
        target_tip: Option<(Uuid, u32)>,
        record: &ImportedWrite,
    ) -> Result<(Uuid, bool), AppError> {
        let (source_id, source_version) = key.source.clone().unwrap_or_default();
        // A copy keeps `derives_from` to the source version it carries, so
        // R2's lineage closure excludes the source's authors (ADR-0084 d14).
        let derives_from: Vec<Uuid> = if import.upload_id.is_none() {
            source
                .and_then(|v| Uuid::parse_str(&v.artifact_id).ok())
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        let idempotency_key = import_idempotency_key(
            &import.target_workspace_id.to_string(),
            &bundle.contents.manifest.source,
            &source_id,
            source_version,
        );
        let mut attempt = 0;
        loop {
            let result = match (key.outcome, source, target_tip) {
                (Outcome::New, Some(v), _) => {
                    let fields = VersionFields::of(v, &bundle_body(v, bundle)?)?;
                    let req = SubmitRequest {
                        idempotency_key: idempotency_key.clone(),
                        on_similar: OnSimilar::Hold,
                        claim_key: Some(v.claim_key.clone()),
                        verb: Some(SubmitVerb::Remember),
                        kind: fields.kind,
                        body: fields.body,
                        workspace: Some(Reference::Id(import.target_workspace_id)),
                        derives_from: derives_from.clone(),
                        severity: fields.severity,
                        rule: fields.rule,
                        kind_fields: fields.kind_fields,
                        valid_from: v.valid_from.clone(),
                        valid_until: v.valid_until.clone(),
                        anchor: fields.anchor,
                        format: v.format.clone(),
                        title: v.title.clone(),
                        origin: fields.origin,
                    };
                    self.submit_memory_as(Bearer::Session(caller), &req, Some(record))
                        .await
                        .map(|o| (o.receipt.memory_id, o.replayed))
                }
                (outcome, source, Some((tip_id, tip_version))) => {
                    let retire = writes_retirement(outcome, source);
                    let (body, fields) = match source {
                        Some(v) => {
                            let fields = VersionFields::of(v, &bundle_body(v, bundle)?)?;
                            (fields.body.clone(), Some(fields))
                        }
                        None => ("Removed from the source workspace.".to_owned(), None),
                    };
                    let req = SupersedeRequest {
                        idempotency_key: idempotency_key.clone(),
                        on_similar: OnSimilar::Hold,
                        target_id: tip_id,
                        body,
                        kind: fields.as_ref().map(|f| f.kind),
                        retirement: retire,
                        derives_from: if retire {
                            Vec::new()
                        } else {
                            derives_from.clone()
                        },
                        reason: None,
                        workspace: None,
                        refuse_vocabulary_target: false,
                        severity: if retire {
                            None
                        } else {
                            fields.as_ref().and_then(|f| f.severity)
                        },
                        rule: if retire {
                            None
                        } else {
                            fields.as_ref().and_then(|f| f.rule.clone())
                        },
                        kind_fields: if retire {
                            None
                        } else {
                            fields.as_ref().and_then(|f| f.kind_fields.clone())
                        },
                        valid_from: source.and_then(|v| v.valid_from.clone()),
                        valid_until: source.and_then(|v| v.valid_until.clone()),
                        anchor: fields.as_ref().and_then(|f| f.anchor.clone()),
                        format: source.and_then(|v| v.format.clone()),
                        title: source.and_then(|v| v.title.clone()),
                        origin: fields.as_ref().and_then(|f| f.origin),
                        expected_version: tip_version,
                    };
                    self.supersede_as(Bearer::Session(caller), &req, Some(record))
                        .await
                        .map(|o| (o.receipt.memory_id, o.replayed))
                }
                // A new key with no source line, or a change with no target
                // tip, cannot be planned (R10).
                _ => {
                    return Err(AppError::Bundle(BundleError::Layout {
                        detail: "a planned key names no version".to_owned(),
                    }));
                }
            };
            match result {
                Err(e) if head_moved(&e) && attempt + 1 < BULK_CHAIN_RETRIES => attempt += 1,
                other => return other,
            }
        }
    }

    /// Ends the import `failed`, keeping what it wrote held, and returns
    /// the failure.
    async fn fail_import(
        &self,
        import: &ImportRecord,
        counts: &BTreeMap<String, u64>,
        refusals: &[ImportRefusal],
        e: AppError,
    ) -> Result<(), AppError> {
        let _ = self
            .journal
            .import_failed(
                import.tenant_id,
                import.import_id,
                &self.clock.now(),
                counts,
                refusals,
            )
            .await;
        Err(e)
    }

    /// Nulls a bound upload's key, then removes its objects (I4). A store
    /// failure is returned for the caller to log; the sweep shreds the key
    /// of a bound upload whose import ended (I11).
    async fn shred_bound_upload(&self, session: &UploadSession) -> Result<(), String> {
        let now: EventTime = self.clock.now();
        match self
            .journal
            .upload_transition(
                session.tenant_id,
                session.upload_id,
                &[UploadState::Bound],
                UploadState::Bound,
                &now,
                None,
                true,
            )
            .await
        {
            Ok(Some(shredded)) => {
                self.remove_objects(&shredded).await;
                Ok(())
            }
            Ok(None) => Err(format!(
                "upload {} is no longer bound, so its key was not shredded here",
                session.upload_id
            )),
            Err(e) => Err(format!(
                "upload {}: the staging key was not shredded: {e}",
                session.upload_id
            )),
        }
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: WebStore + ConnectionStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The same-server copy run in one call, as [`App::import_bundle`] runs
    /// an upload's import.
    pub async fn import_copy(
        &self,
        api_key: &str,
        req: &CopyRequest,
        code_of: &(dyn Fn(AppError) -> String + Send + Sync),
    ) -> Result<ImportAnswer, AppError> {
        match self.import_copy_start(api_key, req).await? {
            ImportStart::Planned(plan) => Ok(ImportAnswer::Planned(*plan)),
            ImportStart::Started(job) => self
                .import_finish(*job, code_of)
                .await
                .import
                .map(ImportAnswer::Imported),
        }
    }

    /// `POST /v2/imports {from, target}`: a person's contributor key copies
    /// a workspace's subtree into an open workspace of this server, with no
    /// file between (ADR-0084 d14; decision 10 of 2026-11-29; C1 of
    /// 2026-11-30). The source is assembled as an export of its default
    /// mode would carry it, approved versions alone, signed under this
    /// server's key and never encrypted or staged; then it is planned and
    /// written as any import, each version deriving from the source version
    /// it carries. In order: a key that is not a person's contributor key
    /// is `access.verb_ceiling`; a target that is protected is
    /// `import.copy_target_protected`, frozen `import.target_frozen`; a
    /// source the key cannot read is `access.not_found`, a node below it
    /// `export.not_readable`; a label in a user root is
    /// `request.validation`, `user_root`; a `history` copy by a key linked
    /// to a disabled person `request.validation`, `person_disabled` (ADR-0085
    /// N14); an unknown label is
    /// `access.not_found` and no published release
    /// `release.none_published`.
    pub async fn import_copy_start(
        &self,
        api_key: &str,
        req: &CopyRequest,
    ) -> Result<ImportStart, AppError> {
        let caller = self.authenticate(api_key).await?;
        require_importer(&caller)?;
        let tenant_id = caller.key.tenant_id;
        let busy = self
            .imports_busy
            .try_enter(tenant_id)
            .ok_or(AppError::ImportBusy)?;
        let target = self.import_target(&caller, &req.target, true).await?;
        let source = self
            .resolve(&caller.key, NamedKind::Workspace, &req.from)
            .await?;
        self.require_access(&caller, source, Role::Reader, "import")
            .await?;
        let ancestry = self
            .journal
            .workspace_ancestry(tenant_id, source)
            .await?
            .unwrap_or_default();
        let export = super::ExportRequest {
            mode: None,
            recipients: Vec::new(),
            release: req.release.clone(),
            since: None,
        };
        let mode = super::exports::export_mode(&export, ancestry.iter().any(|w| w.user_root))?;
        super::exports::refuse_disabled_history(&caller.key, mode)?;
        let built = self
            .export_bundle(&caller, source, &ancestry, mode, &export, true)
            .await?;
        let release = built.manifest.release.as_ref().map(|r| r.label.clone());
        let verified = oml_bundle::read_bundle(
            built.tar.as_slice(),
            &VerifyOptions {
                limits: Limits {
                    max_total_bytes: self.uploads.max_bytes,
                    ..Limits::default()
                },
                expect_key: Some(self.signer.fingerprint()),
                expect_tenant: Some(tenant_id.to_string()),
            },
        )
        .map_err(AppError::Bundle)?;
        drop(built);
        self.import_planned(
            api_key,
            caller,
            &Planning {
                dry_run: req.dry_run,
                allow_older: false,
                // This server's own key, pinned by the first copy (R11).
                expect_key: true,
            },
            busy,
            target,
            verified,
            Staged::Copy(CopySource {
                workspace_id: source,
                release,
            }),
        )
        .await
    }
}

/// What the plan reads of the request that started it.
struct Planning {
    dry_run: bool,
    allow_older: bool,
    /// Whether the request named the source key's fingerprint (R11).
    expect_key: bool,
}

/// d11: a person's contributor key, and no other, imports (I1's shape):
/// an import acts on a tree the key must read (ADR-0093 d6).
fn require_importer(caller: &Caller) -> Result<(), AppError> {
    let key = &caller.key;
    if key.role != Role::Contributor || key.used_by != UsedBy::Person {
        return Err(AppError::ImportPersonOnly {
            role: key.role,
            used_by: key.used_by,
        });
    }
    Ok(())
}

/// Whether a planned key's write is a retirement (d8, I15): a removal, or
/// a conflict whose source removed the key, never a superseding text.
fn writes_retirement(outcome: Outcome, source: Option<&VersionLine>) -> bool {
    match outcome {
        Outcome::Removed => true,
        Outcome::Conflict => source.is_none_or(|v| v.retirement),
        _ => false,
    }
}

/// The fields of a target write that a version line carries.
struct VersionFields {
    kind: MemoryKind,
    body: String,
    kind_fields: Option<KindFields>,
    anchor: Option<Anchor>,
    origin: Option<OriginKind>,
    /// A guardrail's severity and rule, which the reader checked (I20).
    severity: Option<oml_domain::guardrail::Severity>,
    rule: Option<Value>,
}

impl VersionFields {
    fn of(v: &VersionLine, body: &str) -> Result<Self, AppError> {
        let refused = |field: &'static str, reason: &'static str| {
            AppError::KindField(oml_domain::claim_kinds::FieldRefusal { field, reason })
        };
        let kind = MemoryKind::parse(&v.kind)
            .ok_or_else(|| refused("/kind", "the source's kind is not one this server knows"))?;
        let kind_fields = match (&v.skill, &v.document, &v.test) {
            (Some(skill), None, None) => Some(KindFields::Skill {
                name: str_member(skill, "name")
                    .ok_or_else(|| refused("/skill", "a skill is {name, description}"))?,
                description: str_member(skill, "description")
                    .ok_or_else(|| refused("/skill", "a skill is {name, description}"))?,
            }),
            (None, Some(document), None) => Some(KindFields::Document {
                title: str_member(document, "title"),
            }),
            (None, None, Some(test)) => Some(KindFields::Test {
                shape: str_member(test, "shape")
                    .as_deref()
                    .and_then(TestShape::parse)
                    .ok_or_else(|| refused("/test/shape", "the source's test shape is unknown"))?,
            }),
            (None, None, None) => None,
            _ => return Err(refused("/skill", "a version carries one kind object")),
        };
        let anchor = if v.anchor.is_null() {
            None
        } else {
            Some(
                Anchor::from_json(&v.anchor, "/anchor")
                    .map_err(|_| refused("/anchor", "the source's anchor does not parse here"))?,
            )
        };
        let origin = match v.origin.get("kind").and_then(Value::as_str) {
            None => None,
            Some(kind) => Some(
                OriginKind::parse(kind)
                    .ok_or_else(|| refused("/origin", "the source's origin kind is unknown"))?,
            ),
        };
        let (severity, rule) = match &v.guardrail {
            None => (None, None),
            Some(g) => (
                Some(
                    g.get("severity")
                        .and_then(Value::as_str)
                        .and_then(oml_domain::guardrail::Severity::parse)
                        .ok_or_else(|| refused("/guardrail", "the source's severity is unknown"))?,
                ),
                g.get("rule").filter(|r| !r.is_null()).cloned(),
            ),
        };
        Ok(Self {
            kind,
            body: body.to_owned(),
            kind_fields,
            anchor,
            origin,
            severity,
            rule,
        })
    }
}

/// What the equivalence of ADR-0084 decision 12 reads of the target's
/// version: its claim key, signed fields and source.
#[derive(Debug, Clone, Copy)]
pub struct ComparedVersion<'a> {
    pub claim_key: &'a str,
    pub kind: MemoryKind,
    pub media_type: &'a str,
    pub title: Option<&'a str>,
    pub kind_fields: Option<&'a KindFields>,
    /// A guardrail's severity and rule; `None` on every other kind.
    pub guardrail: Option<(oml_domain::guardrail::Severity, Option<&'a Value>)>,
    pub anchor: Option<&'a Anchor>,
    pub valid: &'a oml_domain::valid_time::ValidTime,
    pub retirement: bool,
    pub body: &'a str,
}

impl<'a> ComparedVersion<'a> {
    /// The fields of a stored version.
    #[must_use]
    pub fn of(m: &'a crate::types::MemoryRecord) -> Self {
        Self {
            claim_key: &m.claim_key,
            kind: m.kind,
            media_type: &m.format.media_type,
            title: m.format.title.as_deref(),
            kind_fields: m.kind_fields.as_deref(),
            guardrail: m
                .guardrail
                .as_deref()
                .map(|g| (g.severity, g.rule.as_ref())),
            anchor: m.anchor.as_deref(),
            valid: &m.valid,
            retirement: m.retirement,
            body: &m.body,
        }
    }
}

/// ADR-0084 decision 12: a bundle version with source `body` is
/// equivalent to the target's version when the claim key, media type, kind
/// fields (a guardrail's severity and rule among them), valid time, title
/// and anchor match and the media type's format diff answers equivalent.
/// Prose is equivalent only on an equal digest, which the planner checks
/// before it asks, so prose never is here. Anything that does not parse is
/// not equivalent: the import writes the version, held, and a reviewer
/// reads it.
#[must_use]
pub fn equivalent_versions(
    formats: &dyn crate::ports::Formats,
    v: &VersionLine,
    body: &str,
    target: &ComparedVersion<'_>,
) -> bool {
    if v.retirement || target.retirement || v.claim_key != target.claim_key {
        return false;
    }
    let Ok(resolved) = formats.resolve(v.format.as_deref().unwrap_or("text/plain")) else {
        return false;
    };
    if resolved.prose || resolved.media_type != target.media_type {
        return false;
    }
    if v.title.as_deref() != target.title {
        return false;
    }
    let Ok(fields) = VersionFields::of(v, body) else {
        return false;
    };
    let guardrail = target.guardrail.map_or((None, None), |(severity, rule)| {
        (Some(severity), rule.cloned())
    });
    if fields.kind != target.kind
        || fields.kind_fields.as_ref() != target.kind_fields
        || guardrail != (fields.severity, fields.rule.clone())
        || fields.anchor.as_ref() != target.anchor
    {
        return false;
    }
    let Ok(valid) =
        oml_domain::valid_time::ValidTime::parse(v.valid_from.as_deref(), v.valid_until.as_deref())
    else {
        return false;
    };
    if valid != *target.valid {
        return false;
    }
    resolved
        .adapter
        .diff(target.body, body)
        .is_ok_and(|d| d.equivalent)
}

/// A version's text: inline, or its body by digest (d1). The reader
/// checked every body's digest; one that is not UTF-8 text is refused.
fn bundle_body(v: &VersionLine, bundle: &VerifiedBundle) -> Result<String, AppError> {
    if let Some(text) = &v.text {
        return Ok(text.clone());
    }
    let refused = AppError::KindField(oml_domain::claim_kinds::FieldRefusal {
        field: "/body",
        reason: "the source's body is not UTF-8 text",
    });
    let digest = v.body.as_deref().unwrap_or_default();
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    let bytes = bundle.contents.bodies.get(hex).ok_or_else(|| {
        AppError::Bundle(BundleError::Layout {
            detail: "a version names a body the bundle does not carry".to_owned(),
        })
    })?;
    String::from_utf8(bytes.clone()).map_err(|_| refused)
}

fn str_member(value: &Value, member: &str) -> Option<String> {
    value.get(member).and_then(Value::as_str).map(str::to_owned)
}

/// A failure that ends the whole import rather than skipping one version:
/// the store's, or the upload's.
fn fatal(e: &AppError) -> bool {
    matches!(e, AppError::Store(_) | AppError::Upload(_))
}

/// The source workspace an import's ledger is kept for: the manifest's
/// first exported path (ADR-0084 d8, d14; the fix-round reading of
/// 2026-12-01).
fn source_workspace(manifest: &oml_bundle::Manifest) -> &str {
    manifest.workspaces.first().map_or("", String::as_str)
}

pub(super) fn head_moved(e: &AppError) -> bool {
    matches!(
        e,
        AppError::Store(StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. })
    )
}

/// The crate's view of the target, from the store's (R10).
fn target_view(view: &ImportTargetView) -> TargetView {
    TargetView {
        tips: view
            .tips
            .iter()
            .map(|t| {
                (
                    t.claim_key.clone(),
                    TargetTip {
                        artifact_id: t.memory_id.to_string(),
                        version: u64::from(t.version),
                        plaintext_digest: t.body_digest.clone(),
                        retirement: t.retirement,
                        written_by_last_import: t.written_by_import,
                        imported_from_this_source: t.imported_from_source,
                    },
                )
            })
            .collect(),
        ledger: view.ledger.as_ref().map(|l| plan::Ledger {
            exported_at: l.exported_at.clone(),
            release_manifest_digest: l.release_manifest_digest.clone(),
            signer_fingerprint: l.signer_fingerprint.clone(),
        }),
        imported: view.imported.iter().cloned().collect::<BTreeSet<_>>(),
    }
}

/// Every version line of the bundle by (artifact id, version).
fn tips_by_source(bundle: &VerifiedBundle) -> BTreeMap<(String, u64), &VersionLine> {
    bundle
        .contents
        .versions
        .iter()
        .filter_map(|e| match e {
            VersionEntry::Version(v) => Some(((v.artifact_id.clone(), v.version), v.as_ref())),
            VersionEntry::Erased(_) => None,
        })
        .collect()
}

/// (claim edges with both ends in the bundle, every other edge): what a
/// dry run says the import would propose and would only report (d6).
fn edge_counts(bundle: &VerifiedBundle) -> (u64, u64) {
    let ids: BTreeSet<&str> = bundle
        .contents
        .versions
        .iter()
        .filter_map(|e| match e {
            VersionEntry::Version(v) => Some(v.artifact_id.as_str()),
            VersionEntry::Erased(_) => None,
        })
        .collect();
    let proposable = bundle
        .contents
        .edges
        .iter()
        .filter(|e| {
            e.kind == EdgeKind::Claim
                && ids.contains(e.src.as_str())
                && ids.contains(e.dst.as_str())
        })
        .count() as u64;
    (proposable, bundle.contents.edges.len() as u64 - proposable)
}

/// (memories, text bytes, writes) the plan would charge (d7, ADR-0071 d2).
fn planned_charges(
    plan: &Plan,
    tips: &BTreeMap<(String, u64), &VersionLine>,
    bundle: &VerifiedBundle,
) -> (u64, u64, u64) {
    let mut memories = 0;
    let mut bytes = 0;
    let mut writes = 0;
    for key in &plan.keys {
        if !oml_domain::import::writes(key.outcome.as_str()) {
            continue;
        }
        writes += 1;
        if key.outcome == Outcome::New {
            memories += 1;
        }
        if let Some(v) = key
            .source
            .as_ref()
            .and_then(|(id, n)| tips.get(&(id.clone(), *n)))
        {
            bytes += match (&v.text, &v.body) {
                (Some(t), _) => t.len() as u64,
                (None, Some(d)) => bundle
                    .contents
                    .bodies
                    .get(d.strip_prefix("sha256:").unwrap_or(d))
                    .map_or(0, |b| b.len() as u64),
                (None, None) => 0,
            };
        }
    }
    (memories, bytes, writes)
}

/// `import_provenance` (ADR-0084 d4, amending ADR-0063 d1): the source
/// server, tenant, workspace, artifact id, version, digest and author
/// pseudonym, the source's `origin` verbatim and what the target does not
/// keep of the line (its anchor as sent and its source lineage), and
/// whether the version is d8's `conflict`.
fn provenance(
    source: &Source,
    import_id: Uuid,
    line: Option<&VersionLine>,
    conflict: bool,
) -> Value {
    let mut value = json!({
        "import_id": import_id.to_string(),
        "source_server_id": source.server_id,
        "source_tenant_id": source.tenant_id,
        "conflict": conflict,
    });
    if let (Some(v), Some(obj)) = (line, value.as_object_mut()) {
        obj.insert("workspace".to_owned(), json!(v.workspace));
        obj.insert("artifact_id".to_owned(), json!(v.artifact_id));
        obj.insert("version".to_owned(), json!(v.version));
        obj.insert("plaintext_digest".to_owned(), json!(v.plaintext_digest));
        obj.insert(
            "author".to_owned(),
            json!({
                "used_by": v.author.used_by,
                "same_user": v.author.same_user,
                "pseudonym": v.author.pseudonym,
            }),
        );
        obj.insert("origin".to_owned(), v.origin.clone());
        obj.insert("derives_from".to_owned(), json!(v.derives_from));
        obj.insert("state".to_owned(), json!(state_name(v)));
        obj.insert("promoted_at".to_owned(), json!(v.promoted_at));
    }
    value
}

fn state_name(v: &VersionLine) -> Value {
    serde_json::to_value(v.state).unwrap_or(Value::Null)
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: crate::ports::WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `GET /v2/imports` (ADR-0096 d6): as a person's `<user>-web`, the
    /// imports of every key that names the person as its user; as any
    /// other key, that key's own. Newest first, in `state` where one is
    /// named, a page of at most `limit` strictly before `before`, each with
    /// the importing key's id and name. A tenant key linked to the person
    /// is not included (decided by the operator, 2026-11-24).
    pub async fn list_imports(
        &self,
        bearer: impl Into<Bearer<'_>>,
        state: Option<ImportState>,
        before: Option<(EventTime, Uuid)>,
        limit: usize,
    ) -> Result<ImportListing, AppError> {
        let key = self.authenticate_bearer(bearer.into()).await?.key;
        let tenant_id = key.tenant_id;
        let keys = match key.user {
            Some(root) if super::auth::is_web_session_key(&key) => {
                self.journal.web_user_keys(tenant_id, root).await?
            }
            _ => vec![key.clone()],
        };
        let names: BTreeMap<Uuid, Option<oml_domain::name::Name>> =
            keys.iter().map(|k| (k.key_id, k.name.clone())).collect();
        let ids: Vec<Uuid> = names.keys().copied().collect();
        let mut rows = self
            .journal
            .imports_of_keys(
                tenant_id,
                &ids,
                state,
                before.as_ref().map(|(at, id)| (at, *id)),
                limit + 1,
            )
            .await?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next = more
            .then(|| rows.last().map(|i| (i.created_at.clone(), i.import_id)))
            .flatten();
        Ok(ImportListing {
            items: rows
                .into_iter()
                .map(|i| {
                    let name = names.get(&i.importer_key_id).cloned().flatten();
                    (i, name)
                })
                .collect(),
            next,
        })
    }

    /// `GET /v2/admin/imports?reason=[&workspace=][&limit=][&cursor=]`
    /// (ADR-0089, note of 2026-12-04; #555): the tenant's ended imports,
    /// into `workspace` where one is named, newest first, a page of at most
    /// `limit` strictly before `before`, journalled as one
    /// `memory.admin_read` naming the imports served and the reason (the A2
    /// admin read of 2026-11-30). A `running` import is not listed, since
    /// the rollback refuses it. Each item names no key, so the listing
    /// reads no key.
    ///
    /// # Errors
    /// A key that is not an admin's or counts as no person, a reason that
    /// is missing, too long or vetoed, a workspace the tenant does not
    /// hold, and the store's.
    pub async fn admin_imports(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Option<Reference>,
        before: Option<(EventTime, Uuid)>,
        limit: usize,
        reason: Option<&str>,
    ) -> Result<ImportListing, AppError> {
        let admin = self.admin_caller(bearer.into(), "admin_read").await?.key;
        let node = match &workspace {
            Some(r) => Some(self.resolve(&admin, NamedKind::Workspace, r).await?),
            None => None,
        };
        let mut rows = self
            .journal
            .ended_imports(
                admin.tenant_id,
                node,
                before.as_ref().map(|(at, id)| (at, *id)),
                limit + 1,
            )
            .await?;
        let more = rows.len() > limit;
        rows.truncate(limit);
        let ids: Vec<Uuid> = rows.iter().map(|i| i.import_id).collect();
        self.journal_metadata_read(&admin, reason, "import", "import_ids", &ids)
            .await?;
        let next = more
            .then(|| rows.last().map(|i| (i.created_at.clone(), i.import_id)))
            .flatten();
        Ok(ImportListing {
            items: rows.into_iter().map(|i| (i, None)).collect(),
            next,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conflict_whose_source_removed_the_key_writes_a_retirement() {
        assert!(writes_retirement(Outcome::Conflict, None));
        assert!(writes_retirement(Outcome::Removed, None));
        assert!(!writes_retirement(Outcome::Changed, None));
    }
}
