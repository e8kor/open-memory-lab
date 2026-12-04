//! Import targets and the verdict on an imported version (ADR-0084 D4;
//! #492): an import lands held in any open or protected workspace and is
//! refused into a frozen one, and where the workspace is protected or has
//! a published release only a person other than the importer approves
//! what it brought in.

mod counted;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use oml_app::App;
use oml_app::app::{ImportAnswer, ImportRequest};
use oml_app::domain::access::Covers;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::upload::{PART_SIZE, UploadPurpose};
use oml_app::domain::{MemoryStatus, Role, UsedBy, WorkspaceStatus};
use oml_app::doubles::{FixedClock, MarkerScanner, MemObjects, MemSigner, MemStore, SeqIdGen};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::ports::JournalStore as _;
use oml_app::types::{
    AppError, BootstrapRequest, BootstrapResult, GrantRequest, ImportRecord, IssueKeyRequest,
    IssuedKey, Verdict,
};
use oml_bundle::{
    Author, BundleContents, Manifest, Mode, Source, State, VersionEntry, VersionLine,
    key_fingerprint, sha256_digest,
};

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

fn name(value: &str) -> Name {
    Name::parse(value).expect("a fixture name")
}

fn by_name(value: &str) -> Reference {
    Reference::parse(value).expect("a reference")
}

fn fresh_key_name() -> Name {
    static ISSUED: AtomicU64 = AtomicU64::new(0);
    name(&format!(
        "imp-key-{}",
        ISSUED.fetch_add(1, Ordering::Relaxed)
    ))
}

fn grant(node: &str, role: Role) -> GrantRequest {
    GrantRequest {
        node: by_name(node),
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: false,
    }
}

fn key_req(
    role: Role,
    used_by: UsedBy,
    principal: &str,
    grants: Vec<GrantRequest>,
) -> IssueKeyRequest {
    IssueKeyRequest {
        profile: None,
        role,
        name: fresh_key_name(),
        principal: principal.to_owned(),
        used_by: Some(used_by),
        default_workspace: None,
        crew: None,
        grants,
        user: None,
        connect_code: false,
        guardrail_scope: None,
        expiry: None,
        requests_per_minute: None,
        person: None,
        create_workspaces: Vec::new(),
        binding: None,
    }
}

fn source_key() -> SigningKey {
    SigningKey::from_bytes(&[42_u8; 32])
}

fn line(artifact_id: &str, claim_key: &str, text: &str) -> VersionLine {
    VersionLine {
        artifact_id: artifact_id.to_owned(),
        version: 1,
        claim_key: claim_key.to_owned(),
        workspace: "universe.src.notes".to_owned(),
        kind: "memory".to_owned(),
        format: None,
        title: None,
        state: State::Promoted,
        retirement: false,
        replaces: None,
        simulation_id: None,
        text: Some(text.to_owned()),
        body: None,
        plaintext_digest: sha256_digest(text.as_bytes()),
        anchor: serde_json::Value::Null,
        valid_from: None,
        valid_until: None,
        skill: None,
        document: None,
        test: None,
        guardrail: None,
        derives_from: Vec::new(),
        origin: json!({"kind": "doc"}),
        attachments: Vec::new(),
        author: Author {
            used_by: "person".to_owned(),
            same_user: false,
            pseudonym: "a".repeat(64),
        },
        created_at: "2026-11-01T10:00:00.000000Z".to_owned(),
        promoted_at: Some("2026-11-01T11:00:00.000000Z".to_owned()),
        source_event: None,
    }
}

fn bundle() -> Vec<u8> {
    bundle_of(
        vec![
            VersionEntry::Version(Box::new(line(
                "art-1",
                "deploy-day",
                "Deploys go out on Tuesdays.",
            ))),
            VersionEntry::Version(Box::new(line(
                "art-2",
                "rollback",
                "A rollback is one command.",
            ))),
        ],
        "2026-11-17T09:00:00.000000Z",
    )
}

fn bundle_of(versions: Vec<VersionEntry>, exported_at: &str) -> Vec<u8> {
    let contents = BundleContents {
        manifest: Manifest {
            format: oml_bundle::FORMAT.to_owned(),
            source: Source {
                server_id: "00000000-0000-4000-8000-0000000000f1".to_owned(),
                tenant_id: "00000000-0000-4000-8000-0000000000aa".to_owned(),
                tenant_name: "source".to_owned(),
            },
            workspaces: vec!["universe.src.notes".to_owned()],
            mode: Mode::History,
            release: None,
            since: None,
            dropped: Vec::new(),
            exported_at: exported_at.to_owned(),
            exporter_pseudonym: "a".repeat(64),
            event_keys: Vec::new(),
            files: Vec::new(),
            signature: None,
        },
        workspaces: Vec::new(),
        versions,
        verdicts: Vec::new(),
        events: Vec::new(),
        edges: Vec::new(),
        bodies: std::collections::BTreeMap::new(),
    };
    let mut out = Vec::new();
    oml_bundle::write_bundle(&contents, &source_key(), &mut out).expect("the fixture writes");
    out
}

struct Rig {
    app: TestApp,
    store: MemStore,
    boot: BootstrapResult,
    /// dan's contributor key, linked to dan: the importer.
    importer: IssuedKey,
    /// dan's reviewer key, linked to dan.
    dan: IssuedKey,
    /// Two other persons' reviewer keys.
    alice: IssuedKey,
    bob: IssuedKey,
    /// An agent's reviewer key.
    agent: IssuedKey,
    /// The first import's versions, which hold `team`'s id.
    first_ids: std::sync::Mutex<Vec<Uuid>>,
}

/// A tenant with `team` under `universe`, `standard` and open; dan's
/// contributor and reviewer keys, alice's and bob's reviewer keys, each
/// linked to its person, and an agent's reviewer key.
async fn rig() -> Rig {
    let store = MemStore::new();
    let app = App::new(
        store.clone(),
        MemSigner::new([7; 32]),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_uploads(
        Arc::new(MemObjects::new()),
        oml_app::domain::upload::DEFAULT_MAX_BYTES,
        oml_app::domain::upload::DEFAULT_TENANT_MAX_BYTES,
    );
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("acme"),
            admin_key_name: name("root-admin"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    let admin = boot.admin_key.value.clone();
    app.create_workspace(
        admin.as_str(),
        &name("team"),
        Some(by_name("universe")),
        None,
    )
    .await
    .expect("team");
    let issue =
        |role: Role, used_by: UsedBy, principal: &'static str, person: Option<&'static str>| {
            let app = &app;
            let admin = admin.clone();
            async move {
                let grants = match role {
                    Role::Contributor => {
                        vec![grant("team", Role::Submitter), grant("team", Role::Reader)]
                    }
                    _ => vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
                };
                let key = app
                    .issue_key_with_reason(
                        admin.as_str(),
                        &key_req(role, used_by, principal, grants),
                        Some("a fixture key"),
                    )
                    .await
                    .expect("issued");
                if let Some(person) = person {
                    counted::link_to(app, admin.as_str(), key.key_id, person).await;
                }
                key
            }
        };
    let importer = issue(Role::Contributor, UsedBy::Person, "dan-laptop", Some("dan")).await;
    let dan = issue(Role::Reviewer, UsedBy::Person, "dan-review", Some("dan")).await;
    let alice = issue(Role::Reviewer, UsedBy::Person, "alice", Some("alice")).await;
    let bob = issue(Role::Reviewer, UsedBy::Person, "bob", Some("bob")).await;
    let agent = issue(Role::Reviewer, UsedBy::Agent, "agent-review", None).await;
    Rig {
        app,
        store,
        boot,
        importer,
        dan,
        alice,
        bob,
        agent,
        first_ids: std::sync::Mutex::new(Vec::new()),
    }
}

impl Rig {
    fn admin(&self) -> &str {
        self.boot.admin_key.value.as_str()
    }

    /// `team` moves to `to`: the admin proposes, alice ratifies.
    async fn move_team(&self, to: WorkspaceStatus) {
        let proposal = self
            .app
            .propose_transition(self.admin(), by_name("team"), to)
            .await
            .expect("propose");
        self.app
            .ratify_transition(
                self.alice.value.as_str(),
                by_name("team"),
                proposal.transition_id,
            )
            .await
            .expect("ratify");
    }

    /// An empty cut of `team` by alice that bob publishes as 1.0.0.
    async fn release_team(&self) {
        let id = self
            .app
            .propose_release(self.alice.value.as_str(), by_name("team"))
            .await
            .expect("a candidate")
            .record
            .release_id;
        self.app
            .publish_release(self.bob.value.as_str(), by_name("team"), id, "1.0.0")
            .await
            .expect("published");
    }

    async fn import(&self, target: &str) -> Result<ImportAnswer, AppError> {
        self.import_bytes(target, bundle()).await
    }

    async fn import_bytes(&self, target: &str, bytes: Vec<u8>) -> Result<ImportAnswer, AppError> {
        let key = self.importer.value.as_str();
        let digest: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let id = self
            .app
            .open_upload(key, UploadPurpose::Import, bytes.len() as u64, &digest)
            .await
            .expect("open")
            .upload_id;
        for (i, part) in bytes.chunks(PART_SIZE as usize).enumerate() {
            self.app
                .put_upload_part(key, id, i as u64 + 1, part)
                .await
                .expect("part");
        }
        self.app.complete_upload(key, id).await.expect("complete");
        self.app
            .import_bundle(
                key,
                &ImportRequest {
                    upload_id: id,
                    target: by_name(target),
                    dry_run: false,
                    allow_older: false,
                    expect_key: Some(key_fingerprint(&source_key().verifying_key())),
                    expect_tenant: None,
                },
                &|e| format!("{e:?}"),
            )
            .await
    }

    /// The import's two versions, both held.
    async fn imported_held(&self, target: &str) -> Vec<Uuid> {
        let record: ImportRecord = match self.import(target).await {
            Ok(ImportAnswer::Imported(record)) => record,
            other => panic!("expected an import, got {other:?}"),
        };
        assert_eq!(record.counts.get("new"), Some(&2), "{record:?}");
        let view = self
            .store
            .import_target_view(
                self.boot.tenant_id,
                record.target_workspace_id,
                "00000000-0000-4000-8000-0000000000f1",
                "00000000-0000-4000-8000-0000000000aa",
                "universe.src.notes",
            )
            .await
            .expect("the view");
        // A release's notes document is the target's own, not the import's
        // (ADR-0085 O6).
        let ids: Vec<Uuid> = view
            .tips
            .iter()
            .filter(|t| !t.claim_key.starts_with("doc/releases/"))
            .map(|t| t.memory_id)
            .collect();
        for id in &ids {
            assert_eq!(self.status(*id).await, MemoryStatus::Held);
        }
        ids
    }

    async fn status(&self, id: Uuid) -> MemoryStatus {
        self.store
            .memory(self.boot.tenant_id, id)
            .await
            .expect("read")
            .expect("the row")
            .status
    }

    async fn approve(&self, by: &IssuedKey, id: Uuid) -> Result<(), AppError> {
        self.app
            .post_verdict_attested(by.value.as_str(), id, Verdict::Approve, None, true)
            .await
            .map(|_| ())
    }
}

#[tokio::test]
async fn an_import_lands_held_in_a_standard_development_workspace() {
    let r = rig().await;
    let ids = r.imported_held("team").await;
    assert_eq!(ids.len(), 2);
    // Open and unreleased: any reviewer other than the importer approves,
    // an agent's included (D4 binds only protected or released places).
    r.approve(&r.agent, ids[0])
        .await
        .expect("an agent approves here");
    assert_eq!(r.status(ids[0]).await, MemoryStatus::Promoted);
}

#[tokio::test]
async fn an_import_lands_held_in_a_protected_workspace() {
    let r = rig().await;
    r.move_team(WorkspaceStatus::Protected).await;
    let ids = r.imported_held("team").await;
    assert_eq!(ids.len(), 2);
}

#[tokio::test]
async fn an_import_into_a_frozen_workspace_is_refused_target_frozen() {
    let r = rig().await;
    r.move_team(WorkspaceStatus::Protected).await;
    r.move_team(WorkspaceStatus::Frozen).await;
    let refused = r.import("team").await;
    assert!(
        matches!(refused, Err(AppError::ImportTargetFrozen { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_agent_reviewer_cannot_approve_an_imported_version_in_a_protected_workspace() {
    let r = rig().await;
    r.move_team(WorkspaceStatus::Protected).await;
    let ids = r.imported_held("team").await;
    let refused = r.approve(&r.agent, ids[0]).await;
    assert!(
        matches!(refused, Err(AppError::ImportedNeedsPerson)),
        "{refused:?}"
    );
    assert_eq!(r.status(ids[0]).await, MemoryStatus::Held, "it stays held");
    // A person other than the importer approves it.
    r.approve(&r.alice, ids[0]).await.expect("alice approves");
    assert_eq!(r.status(ids[0]).await, MemoryStatus::Promoted);
}

#[tokio::test]
async fn the_importers_own_person_cannot_approve_an_imported_version_in_a_released_workspace() {
    let r = rig().await;
    r.release_team().await;
    let ids = r.imported_held("team").await;
    let refused = r.approve(&r.dan, ids[0]).await;
    assert!(
        matches!(refused, Err(AppError::ImportedNeedsPerson)),
        "{refused:?}"
    );
    assert_eq!(r.status(ids[0]).await, MemoryStatus::Held, "it stays held");
    r.approve(&r.bob, ids[0]).await.expect("bob approves");
}

#[tokio::test]
async fn the_rule_binds_where_the_version_is_at_the_verdict() {
    // Imported while `team` is open, judged once it is protected: the
    // verdict reads the place now, not at the import (D4).
    let r = rig().await;
    let ids = r.imported_held("team").await;
    r.move_team(WorkspaceStatus::Protected).await;
    let refused = r.approve(&r.agent, ids[1]).await;
    assert!(
        matches!(refused, Err(AppError::ImportedNeedsPerson)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_approval_of_an_imported_version_without_the_attestation_is_refused() {
    // Decision 9 of 2026-11-29: the attestation is required on every
    // approval of an imported version, wherever it sits (ADR-0084 d4).
    let r = rig().await;
    let ids = r.imported_held("team").await;
    let refused = r
        .app
        .post_verdict(r.alice.value.as_str(), ids[0], Verdict::Approve, None)
        .await;
    assert!(
        matches!(
            refused,
            Err(AppError::BulkShape {
                field: "attests_not_source_author",
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(r.status(ids[0]).await, MemoryStatus::Held, "it stays held");
    // A reject needs none.
    r.app
        .post_verdict(
            r.alice.value.as_str(),
            ids[1],
            Verdict::Reject,
            Some("not ours"),
        )
        .await
        .expect("a reject carries no attestation");
}

#[tokio::test]
async fn an_agents_attestation_is_journalled_with_its_used_by() {
    let r = rig().await;
    let ids = r.imported_held("team").await;
    r.approve(&r.agent, ids[0])
        .await
        .expect("an agent approves here");
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("events");
    let approve = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == "review.approve")
        .expect("the approval");
    assert_eq!(
        approve.envelope.payload["attestation"],
        json!({"attests_not_source_author": true, "used_by": "agent"})
    );
}

#[tokio::test]
async fn the_held_listing_serves_each_imported_versions_source_verdict_and_author_pseudonym() {
    let r = rig().await;
    r.imported_held("team").await;
    let page = r
        .app
        .review_held(
            r.alice.value.as_str(),
            &oml_app::types::HeldListingRequest {
                workspace: None,
                author_key: None,
                claim_key_prefix: None,
                cursor: None,
                limit: 50,
                needs: None,
            },
        )
        .await
        .expect("the listing");
    assert_eq!(page.items.len(), 2);
    for item in &page.items {
        let provenance = item
            .served
            .import_provenance
            .as_deref()
            .expect("an imported version carries its provenance");
        assert_eq!(provenance["state"], "promoted");
        assert_eq!(provenance["author"]["pseudonym"], "a".repeat(64));
    }
}

/// The bundle after its source erased art-1's version 1: a marker in its
/// place, exported later.
fn erased_bundle() -> Vec<u8> {
    bundle_of(
        vec![
            VersionEntry::Erased(oml_bundle::ErasureMarker {
                artifact_id: "art-1".to_owned(),
                version: 1,
                erased: true,
            }),
            VersionEntry::Version(Box::new(line(
                "art-2",
                "rollback",
                "A rollback is one command.",
            ))),
        ],
        "2026-11-18T09:00:00.000000Z",
    )
}

/// The open notices `who` holds, of kind `import_erasure`.
async fn erasure_notices(r: &Rig, who: &IssuedKey) -> Vec<oml_app::types::NoticeRecord> {
    r.app
        .notices(who.value.as_str(), false)
        .await
        .expect("notices")
        .into_iter()
        .filter(|n| n.kind == oml_app::domain::notice::NoticeKind::ImportErasure)
        .collect()
}

#[tokio::test]
async fn a_reimport_carrying_an_erasure_marker_writes_a_notice_to_each_reviewer_person() {
    let r = rig().await;
    let ids = r.imported_held("team").await;
    let again = match r.import_bytes("team", erased_bundle()).await {
        Ok(ImportAnswer::Imported(record)) => record,
        other => panic!("expected an import, got {other:?}"),
    };
    assert_eq!(again.counts.get("erasure_markers"), Some(&1));
    // Every person holding reviewer on team: alice, bob and dan.
    for who in [&r.alice, &r.bob, &r.dan] {
        let notices = erasure_notices(&r, who).await;
        assert_eq!(notices.len(), 1, "{notices:?}");
        let art = notices[0].detail["artifact_id"].as_str().expect("an id");
        assert!(ids.iter().any(|id| id.to_string() == art));
        // The target's version alone: no source text or digest.
        assert_eq!(
            notices[0].detail.as_object().map(|o| o.len()),
            Some(2),
            "{:?}",
            notices[0].detail
        );
    }
    let stats = r.app.import_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.erasure_notices, 1);
}

#[tokio::test]
async fn a_keep_with_a_reason_clears_the_erasure_notice_for_every_reviewer() {
    let r = rig().await;
    r.imported_held("team").await;
    r.import_bytes("team", erased_bundle())
        .await
        .expect("re-import");
    let notice = erasure_notices(&r, &r.alice).await.remove(0);
    // A dismissal does not clear it (decision 8 of 2026-11-29).
    let refused = r
        .app
        .dismiss_notice(r.alice.value.as_str(), notice.notice_id)
        .await;
    assert!(
        matches!(
            refused,
            Err(AppError::BulkShape {
                field: "notice",
                ..
            })
        ),
        "{refused:?}"
    );
    // Keep needs a reason.
    assert!(
        r.app
            .keep_erasure_notice(r.alice.value.as_str(), notice.notice_id, " ")
            .await
            .is_err()
    );
    r.app
        .keep_erasure_notice(
            r.alice.value.as_str(),
            notice.notice_id,
            "the team wrote this rule again on its own",
        )
        .await
        .expect("kept");
    for who in [&r.alice, &r.bob, &r.dan] {
        assert!(erasure_notices(&r, who).await.is_empty());
    }
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("events");
    assert!(
        events
            .iter()
            .any(|e| e.envelope.event_type == "import.erasure_notice_kept"),
        "journalled"
    );
    let stats = r.app.import_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.erasure_notices, 0);
}

// ---- #471: the same-server copy's targets and its release source
// (ADR-0084 d14; decision 10 of 2026-11-29; C1 of 2026-11-30).

impl Rig {
    async fn copy(
        &self,
        from: &str,
        release: Option<&str>,
        target: &str,
    ) -> Result<ImportAnswer, AppError> {
        self.app
            .import_copy(
                self.importer.value.as_str(),
                &oml_app::app::CopyRequest {
                    from: by_name(from),
                    release: release.map(ToOwned::to_owned),
                    target: by_name(target),
                    dry_run: false,
                },
                &|e| format!("{e:?}"),
            )
            .await
    }

    /// A memory dan writes in `team` that alice approves.
    async fn team_fact(&self, idem: &str, body: &str) -> Uuid {
        let id = self.team_held(idem, idem, body).await;
        self.approve(&self.alice, id).await.expect("approve");
        id
    }

    /// A memory dan writes in `team` under `claim_key`, left held.
    async fn team_held(&self, idem: &str, claim_key: &str, body: &str) -> Uuid {
        self.app
            .submit_memory(
                self.importer.value.as_str(),
                &oml_app::types::SubmitRequest {
                    on_similar: Default::default(),
                    anchor: None,
                    origin: None,
                    idempotency_key: idem.to_owned(),
                    claim_key: Some(claim_key.to_owned()),
                    verb: None,
                    kind: oml_app::domain::MemoryKind::Memory,
                    body: body.to_owned(),
                    workspace: Some(by_name("team")),
                    derives_from: Vec::new(),
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    valid_from: None,
                    valid_until: None,
                    format: None,
                    title: None,
                },
            )
            .await
            .expect("submit")
            .receipt
            .memory_id
    }
}

#[tokio::test]
async fn a_copy_into_a_protected_workspace_is_refused_copy_target_protected() {
    let r = rig().await;
    r.move_team(WorkspaceStatus::Protected).await;
    let refused = r.copy("team", None, "team").await;
    assert!(
        matches!(refused, Err(AppError::ImportCopyTargetProtected { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_copy_from_a_release_lands_its_members_held_in_an_open_workspace() {
    let r = rig().await;
    let member = r
        .team_fact("deploy-day", "Deploys go out on Tuesdays.")
        .await;
    r.release_team().await;
    // A later approval is no member of 1.0.0, so the copy leaves it out.
    r.team_fact("rollback", "A rollback is one command.").await;
    r.app
        .create_workspace(r.admin(), &name("copy"), Some(by_name("team")), None)
        .await
        .expect("copy");
    let record = match r.copy("team", Some("1.0.0"), "copy").await {
        Ok(ImportAnswer::Imported(record)) => record,
        other => panic!("expected a copy, got {other:?}"),
    };
    assert_eq!(record.counts.get("new"), Some(&1), "{record:?}");
    let rows = r
        .store
        .export_versions(
            r.boot.tenant_id,
            &[record.target_workspace_id],
            &[r.importer.key_id],
        )
        .await
        .expect("rows");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].claim_key, "deploy-day");
    assert_eq!(rows[0].status, MemoryStatus::Held);
    assert_eq!(rows[0].derives_from, vec![member]);
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("events");
    let imported = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == "workspace.imported")
        .expect("journalled");
    assert_eq!(imported.envelope.payload["copy"]["release"], "1.0.0");
}

#[tokio::test]
async fn a_copy_of_a_shared_workspace_with_no_published_release_is_none_published() {
    let r = rig().await;
    r.team_fact("deploy-day", "Deploys go out on Tuesdays.")
        .await;
    let refused = r.copy("team", None, "team").await;
    assert!(
        matches!(refused, Err(AppError::NonePublished { .. })),
        "{refused:?}"
    );
}

// ---- #472: the import rollback (ADR-0089 d2, d8; decision 7 of
// 2026-11-29; lane E's readings of 2026-11-30).

/// `ops`, the tenant's admin person, through an admin console session: a
/// fix needs an admin key counting as a person (ADR-0089 d1).
async fn ops(r: &Rig) -> oml_app::app::Caller {
    let entry = counted::entry_of(&r.app, r.admin(), "ops", true).await;
    counted::session_of(&r.app, &entry, oml_app::app::Capacity::Admin).await
}

/// `claim_key`'s source line at `version`, as a later export carries it.
fn line_v(artifact_id: &str, claim_key: &str, version: u64, text: &str) -> VersionLine {
    VersionLine {
        version,
        replaces: (version > 1).then_some(version - 1),
        ..line(artifact_id, claim_key, text)
    }
}

impl Rig {
    async fn imported(&self, bytes: Vec<u8>) -> ImportRecord {
        match self.import_bytes("team", bytes).await {
            Ok(ImportAnswer::Imported(record)) => record,
            other => panic!("expected an import, got {other:?}"),
        }
    }

    /// The import's versions by claim key.
    async fn written_by(&self, import: &ImportRecord) -> std::collections::BTreeMap<String, Uuid> {
        let mut out = std::collections::BTreeMap::new();
        for v in self
            .store
            .import_members(self.boot.tenant_id, import.import_id)
            .await
            .expect("members")
        {
            let m = self
                .store
                .memory(self.boot.tenant_id, v.memory_id)
                .await
                .expect("read")
                .expect("the row");
            out.insert(m.claim_key, m.memory_id);
        }
        out
    }

    async fn tip(&self, claim_key: &str) -> Option<Uuid> {
        let first = *self.first_ids.lock().expect("ids").first().expect("an id");
        let team = self
            .store
            .memory(self.boot.tenant_id, first)
            .await
            .expect("read")
            .expect("the row")
            .workspace_id;
        self.store
            .claim_tip(self.boot.tenant_id, team, claim_key)
            .await
            .expect("read")
            .map(|t| t.memory_id)
    }

    async fn rollback(
        &self,
        ops: &oml_app::app::Caller,
        import: &ImportRecord,
    ) -> Result<oml_app::types::FixRecord, AppError> {
        self.app
            .admin_fix(
                oml_app::types::Bearer::Session(ops),
                &oml_app::app::FixRequest {
                    act: oml_app::types::FixAct::ImportRollback,
                    target: import.import_id,
                    reason: "ticket 88: the bundle carried a bad rule".to_owned(),
                    body: None,
                    title: None,
                },
            )
            .await
            .map(|o| o.fix().cloned().expect("a fix"))
    }
}

fn outcome_of(fix: &oml_app::types::FixRecord, claim_key: &str) -> String {
    fix.members
        .iter()
        .find(|m| m.claim_key == claim_key)
        .map_or_else(|| "absent".to_owned(), |m| m.outcome.clone())
}

/// The first import's two keys approved, then a second import that
/// changes `deploy-day` (approved) and adds `canary` (held).
async fn two_imports(r: &Rig) -> (ImportRecord, ImportRecord) {
    let first = r.imported(bundle()).await;
    for id in r.written_by(&first).await.values() {
        r.approve(&r.alice, *id).await.expect("approve");
    }
    let ids = r.written_by(&first).await;
    r.first_ids.lock().expect("ids").extend(ids.values());
    let second = r
        .imported(bundle_of(
            vec![
                VersionEntry::Version(Box::new(line_v(
                    "art-1",
                    "deploy-day",
                    2,
                    "Deploys go out on Wednesdays.",
                ))),
                VersionEntry::Version(Box::new(line(
                    "art-2",
                    "rollback",
                    "A rollback is one command.",
                ))),
                VersionEntry::Version(Box::new(line(
                    "art-3",
                    "canary",
                    "A canary takes one hour.",
                ))),
            ],
            "2026-11-18T09:00:00.000000Z",
        ))
        .await;
    let changed = r.written_by(&second).await["deploy-day"];
    r.approve(&r.alice, changed).await.expect("approve");
    (first, second)
}

#[tokio::test]
async fn an_import_rollback_demotes_what_replaced_a_tip_and_marks_what_is_held() {
    let r = rig().await;
    let (first, second) = two_imports(&r).await;
    let before = r.written_by(&first).await["deploy-day"];
    let changed = r.written_by(&second).await["deploy-day"];
    let canary = r.written_by(&second).await["canary"];
    let ops = ops(&r).await;
    let fix = r.rollback(&ops, &second).await.expect("rolled back");
    assert_eq!(fix.act, oml_app::types::FixAct::ImportRollback);
    assert_eq!(fix.target_id, second.import_id);
    assert_eq!(outcome_of(&fix, "deploy-day"), "demoted");
    assert_eq!(outcome_of(&fix, "canary"), "marked");
    assert_eq!(r.status(changed).await, MemoryStatus::Demoted);
    assert_eq!(
        r.tip("deploy-day").await,
        Some(before),
        "the tip it replaced"
    );
    assert_eq!(
        r.status(canary).await,
        MemoryStatus::Held,
        "nothing deleted"
    );
    let provenance = r
        .store
        .import_provenance(r.boot.tenant_id, canary)
        .await
        .expect("read")
        .expect("provenance");
    assert_eq!(provenance["rolled_back"], true);
}

#[tokio::test]
async fn an_import_rollback_retires_each_key_it_created_and_names_a_moved_member_superseded() {
    let r = rig().await;
    let (first, _) = two_imports(&r).await;
    let ops = ops(&r).await;
    let fix = r.rollback(&ops, &first).await.expect("rolled back");
    // The second import moved deploy-day on; rollback is still the first's.
    assert_eq!(outcome_of(&fix, "deploy-day"), "superseded");
    assert_eq!(outcome_of(&fix, "rollback"), "retired");
    let tip = r.tip("rollback").await.expect("a tip");
    let row = r
        .store
        .memory(r.boot.tenant_id, tip)
        .await
        .expect("read")
        .expect("the row");
    assert!(row.retirement, "the key is retired");
    assert_eq!(row.status, MemoryStatus::Promoted);
}

#[tokio::test]
async fn a_rollback_is_listed_once_and_confirmed_whole_never_by_one_member() {
    let r = rig().await;
    let (_, second) = two_imports(&r).await;
    let ops = ops(&r).await;
    let fix = r.rollback(&ops, &second).await.expect("rolled back");
    let member = fix
        .members
        .iter()
        .find_map(|m| m.fix_id)
        .expect("a member fix");
    let listed = r.store.fixes(r.boot.tenant_id, true).await.expect("fixes");
    assert_eq!(listed.len(), 1, "the rollback alone: {listed:?}");
    let alone = r.app.confirm_fix(r.bob.value.as_str(), member).await;
    assert!(matches!(alone, Err(AppError::NotFound)), "{alone:?}");
    let confirmed = r
        .app
        .confirm_fix(r.bob.value.as_str(), fix.fix_id)
        .await
        .expect("bob confirms");
    assert_eq!(confirmed.state, oml_app::types::FixState::Confirmed);
    let member = r
        .store
        .fix(r.boot.tenant_id, member)
        .await
        .expect("read")
        .expect("the member");
    assert_eq!(member.state, oml_app::types::FixState::Confirmed);
}

#[tokio::test]
async fn reverting_a_rollback_restores_member_by_member_and_clears_the_marks() {
    let r = rig().await;
    let (_, second) = two_imports(&r).await;
    let canary = r.written_by(&second).await["canary"];
    let ops = ops(&r).await;
    let fix = r.rollback(&ops, &second).await.expect("rolled back");
    let reverted = r
        .app
        .revert_fix(r.bob.value.as_str(), fix.fix_id)
        .await
        .expect("bob reverts");
    assert_eq!(reverted.state, oml_app::types::FixState::Reverted);
    assert_eq!(outcome_of(&reverted, "deploy-day"), "restored");
    assert_eq!(outcome_of(&reverted, "canary"), "unmarked");
    let tip = r.tip("deploy-day").await.expect("a tip");
    let row = r
        .store
        .memory(r.boot.tenant_id, tip)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.body, "Deploys go out on Wednesdays.");
    assert_eq!(row.status, MemoryStatus::Promoted);
    let provenance = r
        .store
        .import_provenance(r.boot.tenant_id, canary)
        .await
        .expect("read")
        .expect("provenance");
    assert!(provenance.get("rolled_back").is_none(), "{provenance}");
}

/// The rollback reads the chain head before it classifies a member, so an
/// approval committed between its reads is classified as it stands
/// (ADR-0097 d2; lesson (a) of v0.8.6).
#[tokio::test]
async fn a_rollback_sent_while_a_member_is_approved_classifies_the_approval() {
    let r = rig().await;
    let (_, second) = two_imports(&r).await;
    let canary = r.written_by(&second).await["canary"];
    let ops = ops(&r).await;
    let racing = App::new(
        r.store.clone(),
        MemSigner::new([7; 32]),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let alice = r.alice.value.clone();
    r.store.before_next_head_read(async move {
        racing
            .post_verdict_attested(alice.as_str(), canary, Verdict::Approve, None, true)
            .await
            .expect("an approval between the rollback's reads");
    });
    let fix = r.rollback(&ops, &second).await.expect("rolled back");
    assert_eq!(outcome_of(&fix, "canary"), "retired", "{fix:?}");
}

#[tokio::test]
async fn a_rollback_of_an_import_the_tenant_never_ran_is_not_found() {
    let r = rig().await;
    let ops = ops(&r).await;
    let refused = r
        .app
        .admin_fix(
            oml_app::types::Bearer::Session(&ops),
            &oml_app::app::FixRequest {
                act: oml_app::types::FixAct::ImportRollback,
                target: Uuid::from_u128(7),
                reason: "ticket 88".to_owned(),
                body: None,
                title: None,
            },
        )
        .await;
    assert!(matches!(refused, Err(AppError::NotFound)), "{refused:?}");
}

/// A member the rollback's act cannot take, here an imported retirement
/// that no demotion takes, is skipped and named with why, and the rest of
/// the import is still rolled back (ADR-0089 d2; decision 7 of 2026-11-29;
/// review finding imports-2).
#[tokio::test]
async fn a_rollback_skips_and_names_a_member_it_cannot_take_and_rolls_back_the_rest() {
    let r = rig().await;
    let first = r.imported(bundle()).await;
    for id in r.written_by(&first).await.values() {
        r.approve(&r.alice, *id).await.expect("approve");
    }
    let ids = r.written_by(&first).await;
    r.first_ids.lock().expect("ids").extend(ids.values());
    let second = r
        .imported(bundle_of(
            vec![
                VersionEntry::Version(Box::new(VersionLine {
                    retirement: true,
                    ..line_v("art-2", "rollback", 2, "No longer how it works.")
                })),
                VersionEntry::Version(Box::new(line(
                    "art-3",
                    "canary",
                    "A canary takes one hour.",
                ))),
            ],
            "2026-11-18T09:00:00.000000Z",
        ))
        .await;
    for id in r.written_by(&second).await.values() {
        r.approve(&r.alice, *id).await.expect("approve");
    }
    let ops = ops(&r).await;
    let fix = r
        .rollback(&ops, &second)
        .await
        .expect("one unrollable member does not abort the rollback");
    let retired = fix
        .members
        .iter()
        .find(|m| m.claim_key == "rollback")
        .expect("the retirement is named");
    assert_eq!(retired.outcome, "skipped");
    assert_eq!(retired.state.as_deref(), Some("retirement"));
    assert_eq!(
        outcome_of(&fix, "canary"),
        "retired",
        "the rest is rolled back"
    );
}

/// A version already noticed is never noticed again: a second re-import
/// carrying the same marker writes no second notice while the first is
/// open, and none after a person kept it (ADR-0084 d13; decision 8 of
/// 2026-11-29; review finding imports-3).
#[tokio::test]
async fn a_reimport_of_a_noticed_or_kept_version_writes_no_second_notice() {
    let r = rig().await;
    r.imported_held("team").await;
    for _ in 0..2 {
        r.import_bytes("team", erased_bundle())
            .await
            .expect("re-import");
    }
    for who in [&r.alice, &r.bob, &r.dan] {
        assert_eq!(erasure_notices(&r, who).await.len(), 1, "one open notice");
    }
    let notice = erasure_notices(&r, &r.alice).await.remove(0);
    r.app
        .keep_erasure_notice(
            r.alice.value.as_str(),
            notice.notice_id,
            "the team keeps it on purpose",
        )
        .await
        .expect("kept");
    r.import_bytes("team", erased_bundle())
        .await
        .expect("re-import after the Keep");
    for who in [&r.alice, &r.bob, &r.dan] {
        assert!(erasure_notices(&r, who).await.is_empty(), "the Keep stands");
    }
    let stats = r.app.import_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.erasure_notices, 0);
}

/// A Keep is a person's own act: an agent's key that counts as the person
/// is refused and the notice stays open (ADR-0084 d13; decision 8 of
/// 2026-11-29; review finding console-2).
#[tokio::test]
async fn an_agent_key_counted_as_the_person_cannot_keep_an_erasure_notice() {
    let r = rig().await;
    r.imported_held("team").await;
    r.import_bytes("team", erased_bundle())
        .await
        .expect("re-import");
    // An agent key alice's console session issues counts as alice.
    let entry = counted::entry_of(&r.app, r.admin(), "alice", false).await;
    let web = counted::session_of(&r.app, &entry, oml_app::app::Capacity::Web).await;
    let bot = r
        .app
        .issue_own_key(
            &web,
            "bot",
            Role::Contributor,
            false,
            &oml_app::app::OwnKeyShape {
                grants: Vec::new(),
                default_workspace: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                create_workspaces: Vec::new(),
            },
        )
        .await
        .expect("alice's agent key");
    let notice = erasure_notices(&r, &r.alice).await.remove(0);
    let refused = r
        .app
        .keep_erasure_notice(bot.value.as_str(), notice.notice_id, "an agent keeps it")
        .await;
    assert!(
        matches!(refused, Err(AppError::VerbCeiling { .. })),
        "{refused:?}"
    );
    assert_eq!(erasure_notices(&r, &r.alice).await.len(), 1, "still open");
}

/// A store failure during a Keep is the store's error, never a not found
/// (review finding imports-5).
#[tokio::test]
async fn a_store_failure_during_a_keep_is_answered_as_the_stores() {
    let r = rig().await;
    r.imported_held("team").await;
    r.import_bytes("team", erased_bundle())
        .await
        .expect("re-import");
    let notice = erasure_notices(&r, &r.alice).await.remove(0);
    r.store.refuse_next_commit_of(
        "import.erasure_notice_kept",
        oml_app::ports::StoreError::Backend("the connection closed".to_owned()),
    );
    let refused = r
        .app
        .keep_erasure_notice(r.alice.value.as_str(), notice.notice_id, "kept on purpose")
        .await;
    assert!(matches!(refused, Err(AppError::Store(_))), "{refused:?}");
}

/// A release member demoted since the cut is left out of the copy, as the
/// release's export leaves it out (`export_release_rows` skips a demoted
/// member), so the copy refuses nothing and the two paths land the same
/// rows (ADR-0084 d14, C1; review finding imports-4, disputed: the copy
/// never sends a `derives_from` the copier cannot read).
#[tokio::test]
async fn a_copy_of_a_release_leaves_out_a_member_demoted_since_the_cut_as_its_export_does() {
    let r = rig().await;
    let member = r
        .team_fact("deploy-day", "Deploys go out on Tuesdays.")
        .await;
    r.release_team().await;
    let ops = ops(&r).await;
    r.app
        .admin_fix(
            oml_app::types::Bearer::Session(&ops),
            &oml_app::app::FixRequest {
                act: oml_app::types::FixAct::Demote,
                target: member,
                reason: "ticket 90: a wrong day".to_owned(),
                body: None,
                title: None,
            },
        )
        .await
        .expect("demoted");
    r.app
        .create_workspace(r.admin(), &name("copy"), Some(by_name("team")), None)
        .await
        .expect("copy");
    let record = match r.copy("team", Some("1.0.0"), "copy").await {
        Ok(ImportAnswer::Imported(record)) => record,
        other => panic!("expected a copy, got {other:?}"),
    };
    assert!(record.refusals.is_empty(), "no LineageUnknown: {record:?}");
    assert_eq!(record.counts.get("new"), None, "{record:?}");
    assert_eq!(record.position, 0, "nothing written");
}

/// `continues_demoted.fix_ids` names an import rollback by its own fix id
/// when one of its members is on the claim: the rollback's members are
/// settled with it and are not listed, and the rollback names no claim
/// (ADR-0089 O8, the note of 2026-12-03; #503).
#[tokio::test]
async fn a_claim_an_import_rollback_demoted_lists_the_rollback_in_continues_demoted() {
    let r = rig().await;
    let (first, second) = two_imports(&r).await;
    let before = r.written_by(&first).await["deploy-day"];
    let ops = ops(&r).await;
    let rollback = r.rollback(&ops, &second).await.expect("rolled back");
    assert_eq!(outcome_of(&rollback, "deploy-day"), "demoted");
    let demotion = r
        .app
        .admin_fix(
            oml_app::types::Bearer::Session(&ops),
            &oml_app::app::FixRequest {
                act: oml_app::types::FixAct::Demote,
                target: before,
                reason: "ticket 91: the first day was wrong too".to_owned(),
                body: None,
                title: None,
            },
        )
        .await
        .expect("demoted")
        .fix()
        .cloned()
        .expect("a demotion is a fix");
    let back = r
        .team_held("deploy-day-3", "deploy-day", "Deploys go out on Thursdays.")
        .await;
    let served = r
        .app
        .review_named(r.alice.value.as_str(), &[back])
        .await
        .expect("review named")
        .pop()
        .and_then(|(_, s)| s)
        .expect("the new version is served");
    let continues = served
        .continues_demoted
        .as_deref()
        .expect("the reviewer is told");
    assert_eq!(continues.versions, vec![1, 2]);
    let mut listed = continues.fix_ids.clone();
    listed.sort();
    let mut every = vec![rollback.fix_id, demotion.fix_id];
    every.sort();
    assert_eq!(listed, every, "the rollback is named by its own fix id");
}

/// An admin lists the tenant's ended imports, newest first and into one
/// workspace where it names one, only with a reason, and the read is
/// journalled as one `memory.admin_read` naming the imports and the reason
/// with no investigation; a key that is not an admin's is refused
/// (ADR-0089, note of 2026-12-04; #555).
#[tokio::test]
async fn an_admin_lists_the_tenants_ended_imports_with_a_reason_and_the_read_is_journalled() {
    use oml_app::types::Bearer;
    let r = rig().await;
    let (first, second) = two_imports(&r).await;
    let ops = ops(&r).await;
    let err = r
        .app
        .admin_imports(Bearer::Session(&ops), None, None, 50, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::AdminField {
                field: "reason",
                ..
            }
        ),
        "{err:?}"
    );
    let listed = r
        .app
        .admin_imports(Bearer::Session(&ops), None, None, 50, Some("ticket 88"))
        .await
        .expect("the admin list");
    let ids: Vec<Uuid> = listed.items.iter().map(|(i, _)| i.import_id).collect();
    assert_eq!(ids, vec![second.import_id, first.import_id], "newest first");
    assert!(listed.next.is_none());
    let head = r
        .store
        .events_range(r.boot.tenant_id, 1, 100_000)
        .await
        .expect("read")
        .pop()
        .expect("a head");
    assert_eq!(head.envelope.event_type, "memory.admin_read");
    assert_eq!(head.envelope.payload["reason"], "ticket 88");
    assert_eq!(
        head.envelope.payload["import_ids"],
        json!([second.import_id.to_string(), first.import_id.to_string()])
    );
    assert!(head.envelope.payload["investigation_id"].is_null());
    // A page of one names the next; a workspace no import landed in lists
    // none.
    let page = r
        .app
        .admin_imports(Bearer::Session(&ops), None, None, 1, Some("ticket 88"))
        .await
        .expect("a page");
    assert_eq!(page.items.len(), 1);
    let rest = r
        .app
        .admin_imports(Bearer::Session(&ops), None, page.next, 1, Some("ticket 88"))
        .await
        .expect("the next page");
    assert_eq!(rest.items[0].0.import_id, first.import_id);
    let into_team = r
        .app
        .admin_imports(
            Bearer::Session(&ops),
            Some(Reference::parse("team").expect("a reference")),
            None,
            50,
            Some("ticket 88"),
        )
        .await
        .expect("into team");
    assert_eq!(into_team.items.len(), 2);
    let elsewhere = r
        .app
        .admin_imports(
            Bearer::Session(&ops),
            Some(Reference::parse("universe").expect("a reference")),
            None,
            50,
            Some("ticket 88"),
        )
        .await
        .expect("into universe");
    assert!(elsewhere.items.is_empty());
    let err = r
        .app
        .admin_imports(r.alice.value.as_str(), None, None, 50, Some("ticket 88"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}
