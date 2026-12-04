//! The same-server copy (ADR-0084 d14; decision 10 of 2026-11-29; C1 of
//! 2026-11-30; #471), over the in-memory doubles: a person copies a
//! workspace of this server into an open workspace with no file between,
//! under the plan, provenance and held landing of an import. Each test is
//! named after the sentence it proves.

mod counted;

use std::io::Read as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use oml_app::App;
use oml_app::app::{CopyRequest, ExportRequest, ImportAnswer, ImportRequest};
use oml_app::domain::access::Covers;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::upload::{PART_SIZE, UploadPurpose};
use oml_app::domain::{MemoryKind, MemoryStatus, Role, UsedBy, event_types};
use oml_app::doubles::{FixedClock, MarkerScanner, MemObjects, MemSigner, MemStore, SeqIdGen};
use oml_app::ports::{JournalStore as _, Signer as _};
use oml_app::types::{
    AppError, BootstrapRequest, BootstrapResult, GrantRequest, ImportRecord, IssueKeyRequest,
    IssuedKey, MemoryRecord, SubmitRequest, Verdict,
};
use oml_bundle::crypt;

const SEED: [u8; 32] = [
    0x09, 0x87, 0x45, 0x94, 0xaf, 0xc9, 0x3c, 0x44, 0xaf, 0x9c, 0x48, 0x6d, 0x6d, 0xd4, 0x8b, 0x68,
    0x51, 0x4b, 0x57, 0x36, 0xa7, 0xd6, 0x4c, 0xac, 0x72, 0xd9, 0x07, 0x2f, 0x98, 0xa6, 0x37, 0x1c,
];

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

fn vectors() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../shared/oml-bundle/tests/vectors")
}

/// The TEST-ONLY recipient of the bundle crate's vectors.
fn recipient() -> String {
    std::fs::read_to_string(vectors().join("test-recipient.txt"))
        .expect("the test recipient")
        .trim()
        .to_owned()
}

/// The TEST-ONLY identity that opens what is encrypted to [`recipient`].
fn identity() -> String {
    let hex_bytes = std::fs::read_to_string(vectors().join("TEST-ONLY-age-identity.hex"))
        .expect("the test identity");
    let bytes: Vec<u8> = (0..hex_bytes.trim().len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex_bytes.trim()[i..i + 2], 16).expect("hex"))
        .collect();
    bech32::encode(
        "age-secret-key-",
        bech32::ToBase32::to_base32(&bytes),
        bech32::Variant::Bech32,
    )
    .expect("bech32")
    .to_uppercase()
}

fn name(value: &str) -> Name {
    Name::parse(value).expect("a fixture name")
}

fn by_name(value: &str) -> Reference {
    Reference::parse(value).expect("a reference")
}

fn fresh_key_name() -> Name {
    static ISSUED: AtomicU64 = AtomicU64::new(0);
    name(&format!(
        "copy-key-{}",
        ISSUED.fetch_add(1, Ordering::Relaxed)
    ))
}

fn grant(node: &str, role: Role) -> GrantRequest {
    GrantRequest {
        node: by_name(node),
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: true,
    }
}

fn submit(idem: &str, body: &str, workspace: &str) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        idempotency_key: idem.to_owned(),
        claim_key: Some(format!("claim-{idem}")),
        verb: None,
        kind: MemoryKind::Memory,
        body: body.to_owned(),
        workspace: Some(by_name(workspace)),
        derives_from: Vec::new(),
        severity: None,
        rule: None,
        kind_fields: None,
        valid_from: None,
        valid_until: None,
        format: None,
        title: None,
    }
}

struct Rig {
    app: TestApp,
    store: MemStore,
    boot: BootstrapResult,
    /// alice's person contributor key: the copier.
    person: IssuedKey,
    /// alice's agent contributor key: the source's author.
    agent: IssuedKey,
    /// alice's reviewer key.
    review: IssuedKey,
}

/// alice's root holding `notes`, the source, and `copy` and `twin`, two
/// open targets; her person and agent contributor keys and her reviewer
/// key.
async fn rig() -> Rig {
    let store = MemStore::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(SEED),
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
    counted::entry_of(&app, admin.as_str(), "alice", false).await;
    let issue = |role: Role, used_by: UsedBy, principal: &'static str| {
        let app = &app;
        let admin = admin.clone();
        async move {
            let grants = if role == Role::Reviewer {
                vec![grant("alice", Role::Reviewer)]
            } else {
                vec![
                    grant("alice", Role::Submitter),
                    grant("alice", Role::Reader),
                ]
            };
            app.issue_key(
                admin.as_str(),
                &IssueKeyRequest {
                    profile: None,
                    role,
                    name: fresh_key_name(),
                    principal: principal.to_owned(),
                    used_by: Some(used_by),
                    default_workspace: None,
                    crew: None,
                    grants,
                    user: Some(name("alice")),
                    connect_code: false,
                    guardrail_scope: None,
                    expiry: None,
                    requests_per_minute: None,
                    person: None,
                    create_workspaces: Vec::new(),
                    binding: None,
                },
            )
            .await
            .expect("issue a key")
        }
    };
    let person = issue(Role::Contributor, UsedBy::Person, "alice/desk").await;
    let agent = issue(Role::Contributor, UsedBy::Agent, "alice/agent").await;
    let review = issue(Role::Reviewer, UsedBy::Person, "alice/review").await;
    for ws in ["notes", "copy", "twin"] {
        app.create_workspace(person.value.as_str(), &name(ws), None, None)
            .await
            .expect("a workspace in alice's root");
    }
    Rig {
        app,
        store,
        boot,
        person,
        agent,
        review,
    }
}

impl Rig {
    /// A version the agent writes in `notes` and alice approves.
    async fn approved(&self, idem: &str, body: &str) -> Uuid {
        let id = self.held(idem, body).await;
        self.app
            .post_verdict(self.review.value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
        id
    }

    /// A version the agent writes in `notes`, left held.
    async fn held(&self, idem: &str, body: &str) -> Uuid {
        self.app
            .submit_memory(
                self.agent.value.as_str(),
                &submit(idem, body, "alice.notes"),
            )
            .await
            .expect("submit")
            .receipt
            .memory_id
    }

    async fn copy(&self, from: &str, target: &str) -> Result<ImportAnswer, AppError> {
        self.app
            .import_copy(
                self.person.value.as_str(),
                &CopyRequest {
                    from: by_name(from),
                    release: None,
                    target: by_name(target),
                    dry_run: false,
                },
                &|e| format!("{e:?}"),
            )
            .await
    }

    async fn copied(&self, from: &str, target: &str) -> ImportRecord {
        match self.copy(from, target).await {
            Ok(ImportAnswer::Imported(record)) => record,
            other => panic!("expected a copy, got {other:?}"),
        }
    }

    /// Every version the copier wrote in `workspace`, with every approved
    /// one, by claim key.
    async fn rows(&self, workspace: Uuid) -> Vec<MemoryRecord> {
        let mut rows = self
            .store
            .export_versions(self.boot.tenant_id, &[workspace], &[self.person.key_id])
            .await
            .expect("the rows");
        rows.sort_by(|a, b| a.claim_key.cmp(&b.claim_key));
        rows
    }

    async fn workspace_of(&self, memory_id: Uuid) -> Uuid {
        self.store
            .memory(self.boot.tenant_id, memory_id)
            .await
            .expect("read")
            .expect("the row")
            .workspace_id
    }

    /// `notes` exported in `history` and imported into `target` through an
    /// upload, as a file from this server would be.
    async fn export_then_import(&self, target: &str) -> ImportRecord {
        let key = self.person.value.as_str();
        let exported = self
            .app
            .export_workspace(
                key,
                by_name("alice.notes"),
                &ExportRequest {
                    mode: Some("history".to_owned()),
                    recipients: vec![recipient()],
                    release: None,
                    since: None,
                },
            )
            .await
            .expect("export");
        let mut tar = Vec::new();
        crypt::decrypting_reader(exported.file.as_slice(), &identity())
            .expect("the identity opens it")
            .read_to_end(&mut tar)
            .expect("plaintext");
        let digest: String = Sha256::digest(&tar)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let id = self
            .app
            .open_upload(key, UploadPurpose::Import, tar.len() as u64, &digest)
            .await
            .expect("open")
            .upload_id;
        for (i, part) in tar.chunks(PART_SIZE as usize).enumerate() {
            self.app
                .put_upload_part(key, id, i as u64 + 1, part)
                .await
                .expect("part");
        }
        self.app.complete_upload(key, id).await.expect("complete");
        match self
            .app
            .import_bundle(
                key,
                &ImportRequest {
                    upload_id: id,
                    target: by_name(target),
                    dry_run: false,
                    allow_older: false,
                    expect_key: Some(MemSigner::new(SEED).fingerprint()),
                    expect_tenant: None,
                },
                &|e| format!("{e:?}"),
            )
            .await
        {
            Ok(ImportAnswer::Imported(record)) => record,
            other => panic!("expected an import, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_copy_from_a_personal_root_lands_its_approved_versions_held_deriving_from_each() {
    let r = rig().await;
    let approved = r.approved("kiln", "the kiln fires at 1200 C").await;
    r.held("glaze", "glaze cracks below 900 C").await;
    let record = r.copied("alice.notes", "alice.copy").await;
    assert_eq!(record.upload_id, None, "a copy binds no upload");
    assert_eq!(record.counts.get("new"), Some(&1), "{record:?}");
    let rows = r.rows(record.target_workspace_id).await;
    assert_eq!(rows.len(), 1, "the approved version alone: {rows:?}");
    let copy = &rows[0];
    assert_eq!(copy.claim_key, "claim-kiln");
    assert_eq!(copy.status, MemoryStatus::Held);
    assert_eq!(copy.author_key_id, r.person.key_id, "held by the copier");
    assert_eq!(
        copy.derives_from,
        vec![approved],
        "it derives from its source"
    );
}

#[tokio::test]
async fn a_copy_is_journalled_as_an_import_naming_its_source_and_no_upload() {
    let r = rig().await;
    let kiln = r.approved("kiln", "the kiln fires at 1200 C").await;
    let record = r.copied("alice.notes", "alice.copy").await;
    let notes = r.workspace_of(kiln).await;
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("events");
    assert!(
        !events
            .iter()
            .any(|e| e.envelope.event_type == event_types::WORKSPACE_EXPORTED),
        "nothing left the server"
    );
    let imported = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::WORKSPACE_IMPORTED)
        .expect("workspace.imported");
    let payload = &imported.envelope.payload;
    assert_eq!(payload["import_id"], record.import_id.to_string());
    assert_eq!(payload["copy"]["workspace_id"], notes.to_string());
    assert!(payload["copy"]["release"].is_null(), "{payload}");
    assert!(payload.get("upload_digest").is_none(), "{payload}");
    assert_eq!(
        payload["source"]["server_id"],
        MemSigner::new(SEED).fingerprint()
    );
    assert_eq!(payload["source"]["tenant_id"], r.boot.tenant_id.to_string());
}

#[tokio::test]
async fn the_same_server_copy_and_an_export_then_import_land_the_same_rows() {
    let r = rig().await;
    let a = r.approved("kiln", "the kiln fires at 1200 C").await;
    let b = r.approved("wheel", "the wheel turns at 120 rpm").await;
    let copied = r.copied("alice.notes", "alice.copy").await;
    let imported = r.export_then_import("alice.twin").await;
    let shape = |rows: &[MemoryRecord]| {
        rows.iter()
            .map(|m| {
                (
                    m.claim_key.clone(),
                    m.kind,
                    m.body.clone(),
                    m.format.title.clone(),
                    m.status,
                    m.author_key_id,
                )
            })
            .collect::<Vec<_>>()
    };
    let copy = r.rows(copied.target_workspace_id).await;
    let twin = r.rows(imported.target_workspace_id).await;
    assert_eq!(copy.len(), 2);
    assert_eq!(shape(&copy), shape(&twin));
    // They differ in the copy's lineage alone (ADR-0084 d14).
    assert_eq!(
        copy.iter()
            .map(|m| m.derives_from.clone())
            .collect::<Vec<_>>(),
        vec![vec![a], vec![b]]
    );
    assert!(twin.iter().all(|m| m.derives_from.is_empty()));
}

#[tokio::test]
async fn a_second_copy_writes_only_what_changed_at_the_source() {
    let r = rig().await;
    r.approved("kiln", "the kiln fires at 1200 C").await;
    r.copied("alice.notes", "alice.copy").await;
    r.approved("wheel", "the wheel turns at 120 rpm").await;
    let second = r.copied("alice.notes", "alice.copy").await;
    assert_eq!(second.counts.get("new"), Some(&1), "{second:?}");
    assert_eq!(second.counts.get("unchanged"), Some(&1), "{second:?}");
}

#[tokio::test]
async fn a_label_on_a_source_in_a_user_root_is_refused_user_root() {
    let r = rig().await;
    r.approved("kiln", "the kiln fires at 1200 C").await;
    let refused = r
        .app
        .import_copy(
            r.person.value.as_str(),
            &CopyRequest {
                from: by_name("alice.notes"),
                release: Some("1.0.0".to_owned()),
                target: by_name("alice.copy"),
                dry_run: false,
            },
            &|e| format!("{e:?}"),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(AppError::ExportModeRefused {
                reason: "user_root",
                ..
            })
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn an_agent_key_is_refused_the_copy_as_any_import() {
    let r = rig().await;
    let refused = r
        .app
        .import_copy(
            r.agent.value.as_str(),
            &CopyRequest {
                from: by_name("alice.notes"),
                release: None,
                target: by_name("alice.copy"),
                dry_run: false,
            },
            &|e| format!("{e:?}"),
        )
        .await;
    assert!(
        matches!(refused, Err(AppError::ImportPersonOnly { .. })),
        "{refused:?}"
    );
}

/// Issues a key of `role` to `principal` with `grants`, in `user`'s root
/// when named.
async fn key_on(
    r: &Rig,
    role: Role,
    used_by: UsedBy,
    principal: &str,
    grants: Vec<GrantRequest>,
    user: Option<&str>,
) -> IssuedKey {
    r.app
        .issue_key(
            r.boot.admin_key.value.as_str(),
            &IssueKeyRequest {
                profile: None,
                role,
                name: fresh_key_name(),
                principal: principal.to_owned(),
                used_by: Some(used_by),
                default_workspace: None,
                crew: None,
                grants,
                user: user.map(name),
                connect_code: false,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .unwrap_or_else(|e| panic!("issue {principal}: {e:?}"))
}

/// A copy of a full release plans removals only among the keys earlier
/// imports from that same source workspace wrote, so the keys a copy of
/// another workspace wrote into the target are left alone (ADR-0084 d8,
/// d14; the fix-round reading of 2026-12-01; review finding imports-1).
#[tokio::test]
async fn a_release_copy_never_retires_what_a_copy_of_another_workspace_wrote() {
    let r = rig().await;
    let admin = r.boot.admin_key.value.clone();
    for ws in ["team", "crew", "dest"] {
        r.app
            .create_workspace(admin.as_str(), &name(ws), Some(by_name("universe")), None)
            .await
            .expect("a shared workspace");
    }
    let copier = key_on(
        &r,
        Role::Contributor,
        UsedBy::Person,
        "dana/copier",
        vec![
            grant("dest", Role::Submitter),
            grant("dest", Role::Reader),
            grant("team", Role::Reader),
            grant("crew", Role::Reader),
        ],
        None,
    )
    .await;
    let writer = key_on(
        &r,
        Role::Contributor,
        UsedBy::Agent,
        "shared/agent",
        vec![
            grant("team", Role::Submitter),
            grant("team", Role::Reader),
            grant("crew", Role::Submitter),
            grant("crew", Role::Reader),
        ],
        None,
    )
    .await;
    let mut reviewers = Vec::new();
    for who in ["bob", "carol"] {
        let key = key_on(
            &r,
            Role::Reviewer,
            UsedBy::Person,
            who,
            vec![
                grant("team", Role::Reviewer),
                grant("team", Role::Reader),
                grant("crew", Role::Reviewer),
                grant("crew", Role::Reader),
            ],
            None,
        )
        .await;
        counted::link_to(&r.app, admin.as_str(), key.key_id, who).await;
        reviewers.push(key);
    }
    for ws in ["team", "crew"] {
        let id = r
            .app
            .submit_memory(
                writer.value.as_str(),
                &submit(
                    &format!("{ws}-rule"),
                    &format!("{ws} keeps its own rule"),
                    ws,
                ),
            )
            .await
            .expect("submit")
            .receipt
            .memory_id;
        r.app
            .post_verdict(reviewers[0].value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
        let cut = r
            .app
            .propose_release(reviewers[0].value.as_str(), by_name(ws))
            .await
            .expect("a candidate")
            .record
            .release_id;
        r.app
            .publish_release(reviewers[1].value.as_str(), by_name(ws), cut, "1.0.0")
            .await
            .expect("published");
    }
    let copy = |from: &'static str| {
        let app = &r.app;
        let copier = copier.value.clone();
        async move {
            match app
                .import_copy(
                    copier.as_str(),
                    &CopyRequest {
                        from: by_name(from),
                        release: None,
                        target: by_name("dest"),
                        dry_run: false,
                    },
                    &|e| format!("{e:?}"),
                )
                .await
            {
                Ok(ImportAnswer::Imported(record)) => record,
                other => panic!("expected a copy, got {other:?}"),
            }
        }
    };
    let first = copy("team").await;
    assert_eq!(first.counts.get("new"), Some(&1), "{first:?}");
    let second = copy("crew").await;
    assert_eq!(second.counts.get("new"), Some(&1), "{second:?}");
    assert_eq!(
        (second.counts.get("removed"), second.counts.get("refused")),
        (None, None),
        "team's key is not crew's to remove: {second:?}"
    );
    assert!(second.refusals.is_empty(), "{second:?}");
    let target = r.workspace_of(first_written(&r, &copier).await).await;
    let retirements = r
        .store
        .export_versions(r.boot.tenant_id, &[target], &[copier.key_id])
        .await
        .expect("rows")
        .into_iter()
        .filter(|m| m.retirement)
        .count();
    assert_eq!(retirements, 0, "no held retirement of team's rule");
}

/// The first version `who` wrote in the tenant.
async fn first_written(r: &Rig, who: &IssuedKey) -> Uuid {
    let nodes: Vec<Uuid> = r
        .store
        .workspace_subtree(r.boot.tenant_id, r.boot.root_workspace_id)
        .await
        .expect("read")
        .iter()
        .map(|w| w.workspace_id)
        .collect();
    r.store
        .export_versions(r.boot.tenant_id, &nodes, &[who.key_id])
        .await
        .expect("rows")
        .into_iter()
        .find(|m| m.author_key_id == who.key_id)
        .expect("a write")
        .memory_id
}
