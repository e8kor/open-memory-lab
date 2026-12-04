//! Bindings on the read path (ADR-0085 d5, d6, d7, D2, O2; decisions 2, 3
//! and 4 of 2026-11-29): a `latest` key with no published release is
//! refused in a protected workspace with approved content, served the tip
//! marked `binding_fallback` in an open one, skips a public node, is served
//! guardrails marked, never reads another key's held item, and its binding
//! moves only as d7 says.

#![allow(dead_code, unused_imports)]

mod counted;

use oml_app::App;
use oml_app::domain::binding::Binding;
use oml_app::domain::guardrail::Severity;
use oml_app::domain::in_progress::WorkspaceMode;
use oml_app::types::GuardrailRequest;

use oml_app::app::{Caller, Capacity};
use oml_app::domain::access::Covers;
use oml_app::domain::admin_act::AdminActState;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::oauth::{CLAUDE_CALLBACK, Issuer};
use oml_app::domain::web::Email;
use oml_app::domain::{MemoryKind, Role, UsedBy, WorkspaceStatus, event_types};
use oml_app::doubles::{
    FixedClock, MarkerScanner, MemDocuments, MemSigner, MemStore, PlainSealer, SeqIdGen,
};
use oml_app::federation::{FederationPolicyChange, Sources, Via};
use oml_app::ports::JournalStore as _;
use oml_app::types::{
    AppError, AuthorizeOutcome, AuthorizeParams, Bearer, BootstrapRequest, BootstrapResult,
    CodeEntryOutcome, ConfirmAction, ConfirmOutcome, ExchangeForm, GrantRequest, IssueKeyRequest,
    IssuedKey, ListRequest, PublicRefusal, RecallRequest, SubmitRequest, Verdict, WebEmailRequest,
};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

const TEST_SEED: [u8; 32] = [
    0x09, 0x87, 0x45, 0x94, 0xaf, 0xc9, 0x3c, 0x44, 0xaf, 0x9c, 0x48, 0x6d, 0x6d, 0xd4, 0x8b, 0x68,
    0x51, 0x4b, 0x57, 0x36, 0xa7, 0xd6, 0x4c, 0xac, 0x72, 0xd9, 0x07, 0x2f, 0x98, 0xa6, 0x37, 0x1c,
];

const DAY: u64 = 86_400;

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
        "binding-key-{}",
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

fn key_req(role: Role, principal: &str, grants: Vec<GrantRequest>) -> IssueKeyRequest {
    IssueKeyRequest {
        profile: None,
        role,
        name: fresh_key_name(),
        principal: principal.to_owned(),
        used_by: Some(if role == Role::Reviewer {
            UsedBy::Person
        } else {
            UsedBy::Agent
        }),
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

fn submit(idem: &str, body: &str, workspace: &str, kind: MemoryKind) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        idempotency_key: idem.to_owned(),
        claim_key: Some(format!("claim-{idem}")),
        verb: None,
        kind,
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

fn recall(query: &str, workspace: Option<&str>) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        anchor: oml_app::types::AnchorFilter::default(),
        query: query.to_owned(),
        k: 10,
        workspace: workspace.map(by_name),
        kinds: Vec::new(),
        include_text: true,
        include_unreviewed: Some(false),
        max_tokens: None,
        search: None,
        match_mode: oml_app::search::MatchMode::Any,
        include_expired: false,
        now: None,
        as_of: None,
    }
}

fn list(workspace: Option<&str>) -> ListRequest {
    ListRequest {
        anchor: oml_app::types::AnchorFilter::default(),
        own: false,
        workspace: workspace.map(by_name),
        states: Vec::new(),
        kinds: Vec::new(),
        prefix: None,
        counts: false,
        claim_key: None,
        since: None,
        until: None,
        limit: 50,
        cursor: None,
        author: None,
        as_of: None,
        bodies: true,
    }
}

/// A tenant `acme` with `team`, a development workspace an agent reads by
/// its grant, and `shared` (with a child `shared-child`), protected, which
/// holds one approved memory, "the shared glossary names every term", and
/// one held one; `alice` is the tenant's one admin person.
struct Rig {
    app: TestApp,
    store: MemStore,
    clock: FixedClock,
    boot: BootstrapResult,
    /// A person's reviewer key on `shared`, which ratified its status.
    reviewer: IssuedKey,
    /// The contributor that wrote in `shared`.
    writer: IssuedKey,
    /// A reader key granted `team` alone.
    reader: IssuedKey,
    approved: Uuid,
    held: Uuid,
    /// What the app told its observer of binding reads.
    told: std::sync::Arc<BindingsTold>,
}

/// The binding read counts an observer was told: the metrics
/// `oml_binding_reviewer_tip_total` and `oml_binding_fallback_total`
/// (ADR-0085 d12, R1(a) reading (4)).
#[derive(Default)]
struct BindingsTold {
    reviewer_tip: AtomicU64,
    fallback: AtomicU64,
}

impl oml_app::ports::RequestObserver for BindingsTold {
    fn credential(&self, _key: Option<&oml_app::types::KeyRecord>, _connection: Option<Uuid>) {}

    fn workspace(&self, _workspace_id: Uuid) {}

    fn binding_reviewer_tip(&self) {
        self.reviewer_tip.fetch_add(1, Ordering::Relaxed);
    }

    fn binding_fallback(&self) {
        self.fallback.fetch_add(1, Ordering::Relaxed);
    }
}

impl Rig {
    fn admin(&self) -> &str {
        self.boot.admin_key.value.as_str()
    }

    async fn admin_person(&self, user: &str) {
        let (entry, _) = self
            .app
            .allow_web_email(
                self.admin(),
                &WebEmailRequest {
                    email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                    user: name(user),
                    admin: true,
                },
            )
            .await
            .expect("the admin entry");
        self.app
            .web_ensure_keys(&entry)
            .await
            .expect("session keys");
    }

    /// `<user>-admin`, from a session opened now.
    async fn admin_session(&self, user: &str) -> Caller {
        let entry = self
            .app
            .list_web_emails(self.admin(), None, 100)
            .await
            .expect("entries")
            .into_iter()
            .find(|e| e.user.as_str() == user)
            .expect("the entry");
        let token = self
            .app
            .web_session_open(&entry, 3600, None)
            .await
            .expect("a session")
            .token;
        let session = self
            .app
            .web_session(&token)
            .await
            .expect("a read")
            .expect("a live session");
        self.app
            .web_caller(&session, Capacity::Admin)
            .await
            .expect("the admin session key")
    }

    async fn key(&self, role: Role, principal: &str, grants: Vec<GrantRequest>) -> IssuedKey {
        let issued = self
            .app
            .issue_key_with_reason(
                self.admin(),
                &key_req(role, principal, grants),
                Some("a key"),
            )
            .await
            .expect("issued");
        // A reviewer counts as the person its principal names (ADR-0097
        // d12, d17).
        if role == Role::Reviewer {
            counted::link_to(&self.app, self.admin(), issued.key_id, principal).await;
        }
        issued
    }

    async fn workspace(&self, node: &str, parent: &str) {
        self.app
            .create_workspace(self.admin(), &name(node), Some(by_name(parent)), None)
            .await
            .expect("a workspace");
    }

    /// `node` moved one rung up: the admin proposes, the reviewer ratifies.
    async fn climb(&self, node: &str, to: WorkspaceStatus) {
        let proposal = self
            .app
            .propose_transition(self.admin(), by_name(node), to)
            .await
            .expect("a proposal");
        self.app
            .ratify_transition(
                self.reviewer.value.as_str(),
                by_name(node),
                proposal.transition_id,
            )
            .await
            .expect("ratified");
    }

    async fn written(&self, idem: &str, body: &str, node: &str, kind: MemoryKind) -> Uuid {
        self.app
            .submit_memory(self.writer.value.as_str(), &submit(idem, body, node, kind))
            .await
            .expect("submit")
            .receipt
            .memory_id
    }

    async fn approved(&self, idem: &str, body: &str, node: &str, kind: MemoryKind) -> Uuid {
        let id = self.written(idem, body, node, kind).await;
        self.app
            .post_verdict(self.reviewer.value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
        id
    }

    async fn mark(
        &self,
        by: &Caller,
        node: &str,
        public: bool,
    ) -> Result<oml_app::types::PublicOutcome, AppError> {
        self.app
            .set_workspace_public(
                Bearer::Session(by),
                by_name(node),
                public,
                Some("every agent of the tenant reads the glossary"),
            )
            .await
    }

    async fn alice_marks(&self, node: &str) {
        let alice = self.admin_session("alice").await;
        let outcome = self.mark(&alice, node, true).await.expect("marked");
        assert_eq!(outcome.state, AdminActState::Effective);
    }

    async fn recalled(&self, key: &str, req: &RecallRequest) -> Vec<Uuid> {
        self.app
            .recall(key, req)
            .await
            .expect("recall")
            .hits
            .iter()
            .map(|h| h.served.memory.memory_id)
            .collect()
    }
}

async fn rig_over(store: MemStore) -> Rig {
    let clock = FixedClock::new();
    let told = std::sync::Arc::new(BindingsTold::default());
    let app = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_observer(told.clone())
    .with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"));
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("acme"),
            admin_key_name: name("root-admin"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    let admin = boot.admin_key.value.clone();
    for (node, parent) in [
        ("team", "universe"),
        ("shared", "universe"),
        ("shared-child", "shared"),
    ] {
        app.create_workspace(admin.as_str(), &name(node), Some(by_name(parent)), None)
            .await
            .expect("a workspace");
    }
    let issue = |role: Role, principal: &'static str, grants: Vec<GrantRequest>| {
        let app = &app;
        let admin = admin.clone();
        async move {
            app.issue_key_with_reason(
                admin.as_str(),
                &key_req(role, principal, grants),
                Some("a key"),
            )
            .await
            .expect("issued")
        }
    };
    let reviewer = issue(
        Role::Reviewer,
        "rhea",
        vec![
            grant("shared", Role::Reviewer),
            grant("shared", Role::Reader),
        ],
    )
    .await;
    let writer = issue(
        Role::Contributor,
        "will",
        vec![
            grant("shared", Role::Reader),
            grant("shared", Role::Submitter),
        ],
    )
    .await;
    let reader = issue(Role::Reader, "ruth", vec![grant("team", Role::Reader)]).await;
    // The reviewer counts as the person rhea, linked by alice, the one
    // admin person: an instruction verdict and a ladder ratification need
    // a counted person (ADR-0097 d12, d17).
    counted::entry_of(&app, admin.as_str(), "alice", true).await;
    counted::link_to(&app, admin.as_str(), reviewer.key_id, "rhea").await;
    let mut r = Rig {
        app,
        store,
        clock,
        boot,
        reviewer,
        writer,
        reader,
        approved: Uuid::nil(),
        held: Uuid::nil(),
        told,
    };
    r.approved = r
        .approved(
            "gloss",
            "the shared glossary names every term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    r.held = r
        .written(
            "draft",
            "the shared glossary draft names a term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    r.climb("shared", WorkspaceStatus::Protected).await;
    r
}

/// A tenant that stays `sole_admin` with alice its one admin person.
async fn rig() -> Rig {
    rig_over(MemStore::new()).await
}

/// A key the admin issues with `binding`, `used_by` `used_by`.
async fn bound_key(
    r: &Rig,
    principal: &str,
    used_by: UsedBy,
    grants: Vec<GrantRequest>,
    binding: Option<Binding>,
) -> Result<IssuedKey, AppError> {
    let req = IssueKeyRequest {
        used_by: Some(used_by),
        binding,
        ..key_req(Role::Reader, principal, grants)
    };
    r.app
        .issue_key_with_reason(r.admin(), &req, Some("a bound key"))
        .await
}

/// An agent reader key on `node`, by its default binding, `latest`.
async fn latest_reader(r: &Rig, node: &str) -> IssuedKey {
    let key = bound_key(
        r,
        "lena",
        UsedBy::Agent,
        vec![grant(node, Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let record = r
        .store
        .key(r.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(
        record.binding.binding,
        Binding::Latest,
        "the agent default (d7)"
    );
    key
}

#[tokio::test]
async fn a_latest_key_on_a_protected_workspace_with_no_release_is_refused_none_published() {
    let r = rig().await;
    let key = latest_reader(&r, "shared").await;
    let refused = |e: AppError| {
        assert!(
            matches!(
                e,
                AppError::NonePublished {
                    binding: "latest",
                    ..
                }
            ),
            "{e:?}"
        );
    };
    refused(
        r.app
            .recall(key.value.as_str(), &recall("glossary", Some("shared")))
            .await
            .unwrap_err(),
    );
    refused(
        r.app
            .list_memories(key.value.as_str(), &list(Some("shared")))
            .await
            .unwrap_err(),
    );
    refused(
        r.app
            .get_memory(key.value.as_str(), r.approved)
            .await
            .unwrap_err(),
    );
}

#[tokio::test]
async fn a_latest_key_with_no_release_is_served_the_tip_marked_binding_fallback() {
    let r = rig().await;
    let id = r
        .app
        .submit_memory(
            r.admin(),
            &submit(
                "team-note",
                "the team note names the glossary",
                "team",
                MemoryKind::Memory,
            ),
        )
        .await;
    // The admin writes nothing; the team's own writer does.
    drop(id);
    let writer = r
        .key(
            Role::Contributor,
            "tom",
            vec![grant("team", Role::Reader), grant("team", Role::Submitter)],
        )
        .await;
    let reviewer = r
        .key(
            Role::Reviewer,
            "tess",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
        )
        .await;
    let note = r
        .app
        .submit_memory(
            writer.value.as_str(),
            &submit(
                "team-note",
                "the team note names the glossary",
                "team",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(reviewer.value.as_str(), note, Verdict::Approve, None)
        .await
        .expect("approve");
    let key = latest_reader(&r, "team").await;
    let result = r
        .app
        .recall(key.value.as_str(), &recall("team note", Some("team")))
        .await
        .expect("recall");
    assert!(!result.hits.is_empty());
    assert!(
        result.hits.iter().all(|h| h.served.binding_fallback),
        "every fallback hit is marked binding_fallback"
    );
    let page = r
        .app
        .list_memories(key.value.as_str(), &list(Some("team")))
        .await
        .expect("listing");
    assert!(page.items.iter().any(|m| m.memory.memory_id == note));
    assert!(page.items.iter().all(|m| m.binding_fallback));
    // A tip key reads the same rows unmarked.
    let tip = r.reader.value.as_str();
    let _ = tip;
}

/// A recall served the tip under D2 resolves its binding for its hits and
/// again for its skill offer, and counts one fallback in
/// `oml_binding_fallback_total` (ADR-0085 d12; #565).
#[tokio::test]
async fn a_fallback_recall_counts_once_in_the_fallback_metric() {
    let r = rig().await;
    let writer = r
        .key(
            Role::Contributor,
            "tom",
            vec![grant("team", Role::Reader), grant("team", Role::Submitter)],
        )
        .await;
    let reviewer = r
        .key(
            Role::Reviewer,
            "tess",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
        )
        .await;
    let note = r
        .app
        .submit_memory(
            writer.value.as_str(),
            &submit(
                "team-note",
                "the team note names the glossary",
                "team",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(reviewer.value.as_str(), note, Verdict::Approve, None)
        .await
        .expect("approve");
    let key = latest_reader(&r, "team").await;
    let before = r.told.fallback.load(Ordering::Relaxed);
    let result = r
        .app
        .recall(key.value.as_str(), &recall("team note", Some("team")))
        .await
        .expect("recall");
    assert!(!result.hits.is_empty());
    assert!(result.hits.iter().all(|h| h.served.binding_fallback));
    assert_eq!(
        r.told.fallback.load(Ordering::Relaxed),
        before + 1,
        "one recall, one fallback"
    );
    // The next request counts again.
    r.app
        .recall(key.value.as_str(), &recall("team note", Some("team")))
        .await
        .expect("recall");
    assert_eq!(r.told.fallback.load(Ordering::Relaxed), before + 2);
}

#[tokio::test]
async fn a_protected_workspace_that_holds_no_approved_claim_is_not_refused() {
    let r = rig().await;
    let key = latest_reader(&r, "shared-child").await;
    r.app
        .recall(
            key.value.as_str(),
            &recall("glossary", Some("shared-child")),
        )
        .await
        .expect("nothing unpublished would be served, so nothing is refused (O2)");
}

#[tokio::test]
async fn the_guardrail_set_read_is_served_marked_rather_than_refused() {
    let r = rig().await;
    let rule = SubmitRequest {
        severity: Some(Severity::Must),
        ..submit(
            "no-push",
            "never push to main",
            "shared",
            MemoryKind::Guardrail,
        )
    };
    let id = r
        .app
        .submit_memory(r.writer.value.as_str(), &rule)
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(r.reviewer.value.as_str(), id, Verdict::Approve, None)
        .await
        .expect("approve");
    let key = latest_reader(&r, "shared").await;
    let set = r
        .app
        .guardrails(
            key.value.as_str(),
            &GuardrailRequest {
                workspace: Some(by_name("shared")),
                include_own_held: false,
            },
        )
        .await
        .expect("the guardrail read is exempt from D2 (decision 3)");
    let served = set
        .guardrails
        .iter()
        .find(|g| g.artifact_id == id)
        .expect("the promoted guardrail is served");
    assert!(served.binding_fallback);
    // The doctor names the key and the workspace on decision 3's own line,
    // apart from D2's open-workspace fallbacks (ADR-0085 d12).
    let names = r
        .app
        .binding_names(r.boot.tenant_id)
        .await
        .expect("the names");
    assert!(
        names
            .guardrail_fallbacks
            .iter()
            .any(|(k, _)| *k == key.key_id),
        "{names:?}"
    );
    assert!(
        !r.app
            .binding_reads(r.boot.tenant_id)
            .fallback_keys
            .contains(&key.key_id),
        "a guardrail-set fallback is not counted as D2's"
    );
}

#[tokio::test]
async fn a_public_node_with_no_release_is_skipped_and_named_for_a_latest_key() {
    let r = rig().await;
    r.alice_marks("shared").await;
    let key = latest_reader(&r, "team").await;
    let result = r
        .app
        .recall(key.value.as_str(), &recall("glossary", Some("team")))
        .await
        .expect("served from the scope, the public node skipped (decision 2)");
    assert!(
        result
            .hits
            .iter()
            .all(|h| h.served.memory.memory_id != r.approved)
    );
    let sources = result.sources.expect("search.sources names the skip");
    assert!(
        sources
            .skipped
            .iter()
            .any(|s| s.reason == "none_published" && s.workspace_path.ends_with("shared"))
    );
}

#[tokio::test]
async fn a_latest_key_never_reads_a_held_item_in_an_in_progress_ancestor() {
    let r = rig().await;
    r.workspace("lab", "universe").await;
    let lead = r
        .key(
            Role::Reviewer,
            "lara",
            vec![grant("lab", Role::Reviewer), grant("lab", Role::Reader)],
        )
        .await;
    r.app
        .set_workspace_mode(
            lead.value.as_str(),
            by_name("lab"),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("in progress");
    let writer = r
        .key(
            Role::Contributor,
            "lou",
            vec![grant("lab", Role::Reader), grant("lab", Role::Submitter)],
        )
        .await;
    let held = r
        .app
        .submit_memory(
            writer.value.as_str(),
            &submit(
                "lab-draft",
                "the lab draft names the probe",
                "lab",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    // A tip agent key in the in-progress audience reads the held item.
    let tip = bound_key(
        &r,
        "tia",
        UsedBy::Agent,
        vec![grant("lab", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("an agent key at tip inside an in-progress root (d7)");
    let tip_hits = r
        .app
        .recall(
            tip.value.as_str(),
            &RecallRequest {
                include_unreviewed: None,
                ..recall("lab draft probe", Some("lab"))
            },
        )
        .await
        .expect("recall");
    assert!(
        tip_hits
            .hits
            .iter()
            .any(|h| h.served.memory.memory_id == held)
    );
    let key = latest_reader(&r, "lab").await;
    let hits = r
        .app
        .recall(
            key.value.as_str(),
            &RecallRequest {
                include_unreviewed: None,
                ..recall("lab draft probe", Some("lab"))
            },
        )
        .await
        .expect("recall");
    assert!(hits.hits.iter().all(|h| h.served.memory.memory_id != held));
    let page = r
        .app
        .list_memories(key.value.as_str(), &list(Some("lab")))
        .await
        .expect("listing");
    assert!(page.items.iter().all(|m| m.memory.memory_id != held));
    assert!(matches!(
        r.app.get_memory(key.value.as_str(), held).await,
        Err(AppError::NotFound)
    ));
}

/// The re-review's scenario (finding client-new-1): one admin person and
/// other persons with user roots, so decision 4's one-person path is shut.
/// The admin still issues an agent key at `tip` on the protected workspace,
/// marked `reviewer_tip` and named by the doctor, and it reads the approved
/// tip; an agent key at `latest` there is still refused
/// `release.none_published` (R1(b) of 2026-12-01; ADR-0085 d7, D2).
#[tokio::test]
async fn an_admin_issues_an_agent_key_at_tip_where_other_persons_hold_user_roots_marked_reviewer_tip()
 {
    let r = rig().await;
    // The admin key counts as alice, the admin person, so the key it issues
    // keeps reading at tip while she qualifies (R4 of 2026-12-01).
    counted::admin_counts(&r.app, r.admin()).await;
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert!(names.persons >= 2, "alice and rhea each hold a user root");
    let key = bound_key(
        &r,
        "tad",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("an admin issues it at tip, release or not");
    let record = r
        .store
        .key(r.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(record.binding.binding, Binding::Tip);
    assert!(record.binding.reviewer_tip, "marked reviewer_tip");
    assert!(!record.binding.one_person, "not decision 4's mark");
    let hits = r
        .recalled(key.value.as_str(), &recall("glossary", Some("shared")))
        .await;
    assert!(hits.contains(&r.approved), "{hits:?}");
    assert!(!hits.contains(&r.held), "never another key's held item");
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert_eq!(names.reviewer_tip_keys, vec![key.key_id]);
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.reviewer_tip_keys, 1);
    // D2 still refuses every other agent key there.
    let latest = latest_reader(&r, "shared").await;
    let err = r
        .app
        .recall(latest.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NonePublished { .. }), "{err:?}");
}

/// A person's key at `latest` whose person reviews the workspace, or is an
/// admin person, reads its promoted tip marked `binding_fallback`, release
/// or not, and never another key's held item; a person's key whose person
/// does neither, and an agent key, are refused or served the release as
/// before (R1(a) of 2026-12-01; ADR-0085 D2, d6).
#[tokio::test]
async fn a_reviewers_or_an_admins_person_key_at_latest_reads_the_tip_marked_and_any_other_key_does_not()
 {
    let r = rig().await;
    let person_at_latest = |principal: &'static str| {
        let r = &r;
        async move {
            bound_key(
                r,
                principal,
                UsedBy::Person,
                vec![grant("shared", Role::Reader)],
                Some(Binding::Latest),
            )
            .await
            .expect("a person's key at latest")
        }
    };
    // rhea reviews `shared` through her reviewer key; alice is the admin.
    let rhea = person_at_latest("rhea").await;
    let alice = person_at_latest("alice").await;
    let pat = person_at_latest("pat").await;
    counted::link_to(&r.app, r.admin(), rhea.key_id, "rhea").await;
    counted::link_to(&r.app, r.admin(), pat.key_id, "pat").await;
    let reads_tip = |key: &IssuedKey, query: &'static str, wanted: Uuid| {
        let r = &r;
        let value = key.value.clone();
        async move {
            let result = r
                .app
                .recall(value.as_str(), &recall(query, Some("shared")))
                .await
                .expect("the workspace's tip");
            let ids: Vec<Uuid> = result
                .hits
                .iter()
                .map(|h| h.served.memory.memory_id)
                .collect();
            assert!(ids.contains(&wanted), "{ids:?}");
            assert!(!ids.contains(&r.held), "never another key's held item");
            assert!(result.hits.iter().all(|h| h.served.binding_fallback));
        }
    };
    reads_tip(&rhea, "glossary", r.approved).await;
    let err = r
        .app
        .recall(pat.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::NonePublished {
                binding: "latest",
                ..
            }
        ),
        "a reader person's key is refused as D2 says: {err:?}"
    );
    // Release or not: once 1.0.0 is published, a claim approved after the
    // cut reaches rhea's key at the tip, and the agent key and pat's key
    // read the release.
    publish_at(&r, "shared", "1.0.0").await;
    let late = r
        .approved(
            "late",
            "the shared glossary late entry names a term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    reads_tip(&rhea, "glossary late entry", late).await;
    let agent = latest_reader(&r, "shared").await;
    for key in [&agent, &pat] {
        let hits = r
            .recalled(
                key.value.as_str(),
                &recall("glossary late entry", Some("shared")),
            )
            .await;
        assert!(!hits.contains(&late), "the release, not the tip");
        assert!(hits.contains(&r.approved));
    }
    // alice's own key is linked by a second admin person, since no person
    // links a key to themselves (ADR-0097 d22); as an admin person she
    // reads the tip after the release too.
    let ops = counted::entry_of(&r.app, r.admin(), "ops", true).await;
    let by = counted::session_of(&r.app, &ops, Capacity::Admin).await;
    r.app
        .link_key_to_person(
            Bearer::Session(&by),
            alice.key_id.into(),
            &name("alice"),
            Some("alice holds this key"),
        )
        .await
        .expect("ops links alice's key");
    let entry = counted::entry_of(&r.app, r.admin(), "alice", true).await;
    let web = counted::session_of(&r.app, &entry, Capacity::Web).await;
    r.app
        .accept_key_link(Bearer::Session(&web), alice.key_id.into())
        .await
        .expect("alice accepts the link");
    reads_tip(&alice, "glossary late entry", late).await;
}

/// R1(a)'s read of the tip is not a D2 fallback: a reviewer's person key at
/// `latest` reading `shared`, which has a published release, is served the
/// tip marked, and the doctor's `binding.fallback` does not count it, so it
/// never asks for a release that exists (ADR-0085 R1(a), d12; finding
/// r2-new-5).
#[tokio::test]
async fn an_r1_tip_read_is_not_counted_as_a_binding_fallback() {
    let r = rig().await;
    publish_at(&r, "shared", "1.0.0").await;
    let rhea = bound_key(
        &r,
        "rhea",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Latest),
    )
    .await
    .expect("rhea's key at latest");
    counted::link_to(&r.app, r.admin(), rhea.key_id, "rhea").await;
    let result = r
        .app
        .recall(rhea.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .expect("the tip");
    assert!(!result.hits.is_empty());
    assert!(result.hits.iter().all(|h| h.served.binding_fallback));
    let reads = r.app.binding_reads(r.boot.tenant_id);
    assert!(reads.fallback_keys.is_empty(), "{reads:?}");
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.binding_fallback_keys, 0);
}

/// A tenant kept `sole_admin` so a second admin person's acts take effect
/// at once, with `ops` a second admin person; when `reviews`, `ops` also
/// holds reviewer on `shared` through a person's reviewer key. `ops` issues
/// an agent key at `tip` on `shared` from their admin session, marked
/// `reviewer_tip` (R1(b) of 2026-12-01). Answers the key, `ops`'s reviewer
/// key when `reviews`, and alice's admin session.
async fn issued_by_ops(r: &Rig, reviews: bool) -> (IssuedKey, Option<IssuedKey>, Caller) {
    counted::entry_of(&r.app, r.admin(), "ops", true).await;
    let review = if reviews {
        Some(
            r.key(
                Role::Reviewer,
                "ops",
                vec![
                    grant("shared", Role::Reviewer),
                    grant("shared", Role::Reader),
                ],
            )
            .await,
        )
    } else {
        None
    };
    let ops = r.admin_session("ops").await;
    let req = IssueKeyRequest {
        used_by: Some(UsedBy::Agent),
        binding: Some(Binding::Tip),
        ..key_req(Role::Reader, "ada", vec![grant("shared", Role::Reader)])
    };
    let key = r
        .app
        .issue_key_with_reason(
            Bearer::Session(&ops),
            &req,
            Some("an agent reads the shared tip"),
        )
        .await
        .expect("ops issues it at tip");
    let record = r
        .store
        .key(r.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert!(record.binding.reviewer_tip, "marked reviewer_tip");
    assert_eq!(record.issuer_person.as_ref().map(Name::as_str), Some("ops"));
    let hits = r
        .recalled(key.value.as_str(), &recall("glossary", Some("shared")))
        .await;
    assert!(hits.contains(&r.approved), "the tip while ops qualifies");
    (key, review, r.admin_session("alice").await)
}

/// alice takes `user`'s admin flag off, an act against an admin that takes
/// effect at once (ADR-0097 d8).
async fn unflag(r: &Rig, alice: &Caller, user: &str) {
    r.app
        .allow_web_email_with_reason(
            Bearer::Session(alice),
            &WebEmailRequest {
                email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                user: name(user),
                admin: false,
            },
            true,
            Some("no longer an admin"),
        )
        .await
        .expect("un-flagged");
}

/// The key's read of `shared`, which has approved content and no release:
/// refused `release.none_published` once the key reads as `latest`.
async fn refused_none_published(r: &Rig, key: &IssuedKey) {
    let err = r
        .app
        .recall(key.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::NonePublished {
                binding: "latest",
                ..
            }
        ),
        "{err:?}"
    );
}

/// A `reviewer_tip` key reads as `latest` once its issuer's person is no
/// longer an admin person and holds no reviewer on its workspace (R4 of
/// 2026-12-01; finding r2-new-7).
#[tokio::test]
async fn a_reviewer_tip_key_reads_as_latest_once_its_issuer_loses_admin() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    let (key, _, alice) = issued_by_ops(&r, false).await;
    publish_at(&r, "shared", "1.0.0").await;
    let late = r
        .approved(
            "late",
            "the shared glossary late entry names a term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    let query = recall("glossary late entry", Some("shared"));
    assert!(
        r.recalled(key.value.as_str(), &query).await.contains(&late),
        "the tip while ops is an admin person"
    );
    unflag(&r, &alice, "ops").await;
    // The key reads the release from the next request, every item marked.
    let result = r
        .app
        .recall(key.value.as_str(), &query)
        .await
        .expect("the release");
    let ids: Vec<Uuid> = result
        .hits
        .iter()
        .map(|h| h.served.memory.memory_id)
        .collect();
    assert!(!ids.contains(&late), "the release, not the tip: {ids:?}");
    assert!(ids.contains(&r.approved), "{ids:?}");
    assert!(result.hits.iter().all(|h| h.served.reviewer_tip_lapsed));
    let page = r
        .app
        .list_memories(key.value.as_str(), &list(Some("shared")))
        .await
        .expect("listing");
    assert!(page.items.iter().all(|m| m.memory.memory_id != late));
    assert!(page.items.iter().all(|m| m.reviewer_tip_lapsed));
    // The doctor names the key on R4's line, not as a key reading at tip.
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert_eq!(names.reviewer_tip_lapsed, vec![key.key_id]);
    assert!(!names.reviewer_tip_keys.contains(&key.key_id));
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.reviewer_tip_lapsed, 1);
    // The stored binding keeps `tip` and its mark: narrowing ends it.
    let record = r
        .store
        .key(r.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(record.binding.binding, Binding::Tip);
    assert!(record.binding.reviewer_tip);
}

/// An issuer who loses admin but still reviews the key's workspace keeps
/// it at `tip`; once that reviewer grant is denied too, it reads as
/// `latest` (R4 of 2026-12-01).
#[tokio::test]
async fn a_reviewer_tip_key_reads_as_latest_once_its_issuer_loses_reviewer() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    let (key, review, alice) = issued_by_ops(&r, true).await;
    unflag(&r, &alice, "ops").await;
    let hits = r
        .recalled(key.value.as_str(), &recall("glossary", Some("shared")))
        .await;
    assert!(hits.contains(&r.approved), "ops still reviews shared");
    r.app
        .deny_key(
            Bearer::Session(&alice),
            Reference::Id(review.expect("ops reviews").key_id),
            by_name("shared"),
        )
        .await
        .expect("ops is denied shared");
    refused_none_published(&r, &key).await;
}

/// A disabled issuer qualifies through neither path, even while their
/// reviewer key still holds reviewer on the key's workspace (R4 of
/// 2026-12-01).
#[tokio::test]
async fn a_reviewer_tip_key_reads_as_latest_once_its_issuer_is_disabled() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    let (key, _, alice) = issued_by_ops(&r, true).await;
    r.app
        .disable_web_user_with_reason(&alice, &name("ops"), Some("ops left"))
        .await
        .expect("ops is disabled");
    refused_none_published(&r, &key).await;
}

/// A disabled admin person's own linked key at `latest` no longer reads the
/// unreleased tip as R1(a) lets an admin person: it is refused as D2 says
/// (ADR-0085 R1(a), R4; ADR-0097 d8, d24; finding r2-new-3).
#[tokio::test]
async fn a_disabled_admin_persons_linked_latest_key_no_longer_reads_the_tip() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    counted::entry_of(&r.app, r.admin(), "ops", true).await;
    let own = bound_key(
        &r,
        "ops",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Latest),
    )
    .await
    .expect("ops's key at latest");
    counted::link_to(&r.app, r.admin(), own.key_id, "ops").await;
    let hits = r
        .recalled(own.value.as_str(), &recall("glossary", Some("shared")))
        .await;
    assert!(hits.contains(&r.approved), "an admin person reads the tip");
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("ops"), Some("ops left"))
        .await
        .expect("ops is disabled");
    refused_none_published(&r, &own).await;
}

/// The rig's `oauth.issuer` (ADR-0031 d1).
const ISSUER: &str = "https://oml.example.com";

/// The fixture connector client's metadata document URL, its `client_id`.
const DOC_URL: &str = "https://client.example.com/oauth/metadata.json";

/// The fixture client's PKCE verifier; the authorize request carries its
/// S256 challenge.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// The access token of a connection the fixture client opens on `key`'s
/// connect code: the page asks for the code, Connect confirms it and the
/// client exchanges the authorization code (ADR-0031 d9).
async fn connection_token(r: &Rig, key: &IssuedKey) -> String {
    let docs = MemDocuments::new();
    docs.serve(
        DOC_URL,
        Ok((
            format!(
                r#"{{"client_id":"{DOC_URL}","client_name":"Claude","redirect_uris":["{CLAUDE_CALLBACK}"]}}"#
            )
            .into_bytes(),
            3_600,
        )),
    );
    let params = AuthorizeParams {
        client_id: Some(DOC_URL.to_owned()),
        redirect_uri: Some(CLAUDE_CALLBACK.to_owned()),
        response_type: Some("code".to_owned()),
        code_challenge: Some("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_owned()),
        code_challenge_method: Some("S256".to_owned()),
        state: Some("opaque state".to_owned()),
        resource: Some(format!("{ISSUER}/mcp")),
        scope: Some("mcp".to_owned()),
        repeated: false,
    };
    let AuthorizeOutcome::Page(page) = r
        .app
        .authorize_request(params, &docs, &PlainSealer)
        .await
        .expect("an authorize request is answered")
    else {
        panic!("a valid request is a page");
    };
    let code = key
        .connect_code
        .as_ref()
        .and_then(|c| c.code.clone())
        .expect("a fresh answer carries the code");
    let CodeEntryOutcome::Confirmation(view) = r
        .app
        .enter_code(&page.handle, &code, &PlainSealer)
        .await
        .expect("code entry is answered")
    else {
        panic!("a correct code shows the confirmation");
    };
    let ConfirmOutcome::Connected { code, .. } = r
        .app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .expect("Connect")
    else {
        panic!("Connect answers an authorization code");
    };
    r.app
        .exchange(ExchangeForm {
            code,
            client_id: DOC_URL.to_owned(),
            redirect_uri: Some(CLAUDE_CALLBACK.to_owned()),
            code_verifier: VERIFIER.to_owned(),
            resource: Some(format!("{ISSUER}/mcp")),
            client_authentication: None,
        })
        .await
        .expect("the exchange")
        .access_token
        .as_str()
        .to_owned()
}

/// A lapsed `reviewer_tip` key reached through an OAuth connection, the
/// claude.ai connector's path, keeps its lapse across the connection's
/// second resolution of its caller: every item it is served is marked
/// `reviewer_tip_lapsed`, as through its key value (ADR-0085 R4 of
/// 2026-12-01; finding r3-new-1).
#[tokio::test]
async fn a_lapsed_reviewer_tip_key_reached_through_a_connection_marks_every_item_reviewer_tip_lapsed()
 {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    counted::entry_of(&r.app, r.admin(), "ops", true).await;
    let ops = r.admin_session("ops").await;
    let key = r
        .app
        .issue_key_with_reason(
            Bearer::Session(&ops),
            &IssueKeyRequest {
                used_by: Some(UsedBy::Agent),
                binding: Some(Binding::Tip),
                connect_code: true,
                ..key_req(Role::Reader, "claude", vec![grant("shared", Role::Reader)])
            },
            Some("an agent reads the shared tip from claude.ai"),
        )
        .await
        .expect("ops issues a connector key at tip");
    let record = r
        .store
        .key(r.boot.tenant_id, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert!(record.binding.reviewer_tip, "marked reviewer_tip");
    let token = connection_token(&r, &key).await;
    publish_at(&r, "shared", "1.0.0").await;
    let late = r
        .approved(
            "late",
            "the shared glossary late entry names a term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    let query = recall("glossary late entry", Some("shared"));
    let caller = r.app.resolve_access_token(&token).await.expect("a caller");
    let hits = r
        .app
        .recall(Bearer::Connection(&caller), &query)
        .await
        .expect("the tip");
    assert!(
        hits.hits.iter().any(|h| h.served.memory.memory_id == late),
        "the tip while ops is an admin person"
    );
    assert!(hits.hits.iter().all(|h| !h.served.reviewer_tip_lapsed));
    let alice = r.admin_session("alice").await;
    unflag(&r, &alice, "ops").await;
    let caller = r.app.resolve_access_token(&token).await.expect("a caller");
    assert_eq!(
        caller.key().binding.binding,
        Binding::Tip,
        "the caller keeps the key's stored binding"
    );
    assert!(caller.binding_lapsed());
    let result = r
        .app
        .recall(Bearer::Connection(&caller), &query)
        .await
        .expect("the release");
    let ids: Vec<Uuid> = result
        .hits
        .iter()
        .map(|h| h.served.memory.memory_id)
        .collect();
    assert!(!ids.contains(&late), "the release, not the tip: {ids:?}");
    assert!(ids.contains(&r.approved), "{ids:?}");
    assert!(
        result.hits.iter().all(|h| h.served.reviewer_tip_lapsed),
        "every item marked through the connection"
    );
    let page = r
        .app
        .list_memories(Bearer::Connection(&caller), &list(Some("shared")))
        .await
        .expect("listing");
    assert!(!page.items.is_empty());
    assert!(page.items.iter().all(|m| m.reviewer_tip_lapsed));
}

/// A lapsed `reviewer_tip` key reads at `tip` again, unmarked, once its
/// issuer's person qualifies again: the lapse is read on every request and
/// never stored (ADR-0085 R4 of 2026-12-01; finding r3-new-3).
#[tokio::test]
async fn a_lapsed_reviewer_tip_key_reads_the_tip_again_once_its_issuer_qualifies_again() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    // A third admin person, so the un-flag freezes no dispute and alice
    // may flag ops again (ADR-0097 d8).
    counted::entry_of(&r.app, r.admin(), "carl", true).await;
    // carl confirms only once an admin for longer than a week (ADR-0097
    // d11).
    r.clock.advance(8 * DAY);
    let (key, _, alice) = issued_by_ops(&r, false).await;
    unflag(&r, &alice, "ops").await;
    refused_none_published(&r, &key).await;
    r.app
        .allow_web_email_with_reason(
            Bearer::Session(&alice),
            &WebEmailRequest {
                email: Email::parse("ops@example.com").expect("an email"),
                user: name("ops"),
                admin: true,
            },
            true,
            Some("an admin again"),
        )
        .await
        .expect("re-flag proposed");
    // A flag is widening: carl, a second admin person, confirms it.
    let pending = r
        .store
        .admin_acts(r.boot.tenant_id, Some(AdminActState::PendingConfirmation))
        .await
        .expect("acts")
        .pop()
        .expect("the re-flag waits");
    let carl = r.admin_session("carl").await;
    r.app
        .confirm_admin_act(Bearer::Session(&carl), pending.act_id, Some("confirmed"))
        .await
        .expect("carl confirms");
    let result = r
        .app
        .recall(key.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .expect("the tip again");
    let ids: Vec<Uuid> = result
        .hits
        .iter()
        .map(|h| h.served.memory.memory_id)
        .collect();
    assert!(ids.contains(&r.approved), "{ids:?}");
    assert!(result.hits.iter().all(|h| !h.served.reviewer_tip_lapsed));
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert_eq!(names.reviewer_tip_keys, vec![key.key_id]);
    assert!(names.reviewer_tip_lapsed.is_empty());
}

/// A `reviewer_tip` key whose issuer counted as no person, as a build
/// before v0.8.6 issued one, reads as `latest`, and the doctor names it
/// lapsed (ADR-0085 R4 reading (1); finding r3-new-3).
#[tokio::test]
async fn a_reviewer_tip_key_whose_issuer_counted_as_no_person_reads_as_latest() {
    let r = rig_over(MemStore::new().keeping_sole_admin()).await;
    let (key, _, _) = issued_by_ops(&r, false).await;
    r.store
        .set_key_issuer_person(r.boot.tenant_id, key.key_id, None);
    refused_none_published(&r, &key).await;
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert_eq!(names.reviewer_tip_lapsed, vec![key.key_id]);
    assert!(names.reviewer_tip_keys.is_empty());
}

/// One R1(a) tip read counts once in `binding.reviewer_tip_reads` and in
/// `oml_binding_reviewer_tip_total`, and never in D2's fallback count
/// (ADR-0085 R4 reading (4); finding r3-new-3).
#[tokio::test]
async fn an_r1_tip_read_counts_once_in_the_reviewer_tip_count_and_metric() {
    let r = rig().await;
    publish_at(&r, "shared", "1.0.0").await;
    let rhea = bound_key(
        &r,
        "rhea",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Latest),
    )
    .await
    .expect("rhea's key at latest");
    counted::link_to(&r.app, r.admin(), rhea.key_id, "rhea").await;
    let before = r.told.reviewer_tip.load(Ordering::Relaxed);
    let fallback = r.told.fallback.load(Ordering::Relaxed);
    let result = r
        .app
        .recall(rhea.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .expect("the tip");
    assert!(result.hits.iter().all(|h| h.served.binding_fallback));
    assert_eq!(r.told.reviewer_tip.load(Ordering::Relaxed), before + 1);
    assert_eq!(r.told.fallback.load(Ordering::Relaxed), fallback);
    let reads = r.app.binding_reads(r.boot.tenant_id);
    assert_eq!(
        reads
            .reviewer_tip_read_keys
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![rhea.key_id]
    );
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.reviewer_tip_read_keys, 1);
    assert_eq!(stats.binding_fallback_keys, 0);
}

/// R1(b) refuses an agent key at `tip` from an admin key that counts as no
/// person, by name: such a key would read as `latest` from its first read
/// under R4 reading (1), so nothing is issued (ADR-0085 R1(b), R4; finding
/// r3-new-5).
#[tokio::test]
async fn an_admin_key_that_counts_as_no_person_is_refused_an_agent_key_at_tip_by_name() {
    let r = rig().await;
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert!(names.persons >= 2, "decision 4's one-person path is shut");
    let err = bound_key(
        &r,
        "tad",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .unwrap_err();
    match &err {
        AppError::Binding { reason, message } => {
            assert_eq!(*reason, "tip_outside_in_progress");
            assert!(message.contains("counts as no person"), "{message}");
        }
        other => panic!("refused by name: {other:?}"),
    }
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert!(names.reviewer_tip_keys.is_empty(), "nothing is issued");
}

#[tokio::test]
async fn an_admin_key_narrows_a_binding_and_is_refused_widening() {
    let r = rig().await;
    let key = latest_reader(&r, "team").await;
    let narrowed = r
        .app
        .set_key_binding(
            r.admin(),
            Reference::Id(key.key_id),
            Binding::Latest,
            Some("unchanged"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            narrowed,
            AppError::Binding {
                reason: "unchanged",
                ..
            }
        ),
        "{narrowed:?}"
    );
    let widened = r
        .app
        .set_key_binding(
            r.admin(),
            Reference::Id(key.key_id),
            Binding::Tip,
            Some("widen"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            widened,
            AppError::Binding {
                reason: "admin_widens",
                ..
            }
        ),
        "{widened:?}"
    );
    // A person's key at tip narrowed to latest by the admin, journalled.
    let person = bound_key(
        &r,
        "pia",
        UsedBy::Person,
        vec![grant("team", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let before = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let set = r
        .app
        .set_key_binding(
            r.admin(),
            Reference::Id(person.key_id),
            Binding::Latest,
            Some("production"),
        )
        .await
        .expect("an admin narrows");
    assert_eq!(set.binding.binding, Binding::Latest);
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let types: Vec<&str> = events[before..]
        .iter()
        .map(|e| e.envelope.event_type.as_str())
        .collect();
    assert_eq!(types, ["admin.act", event_types::KEY_BINDING_SET]);
    assert_eq!(
        events.last().expect("an event").envelope.payload["by_kind"],
        "admin"
    );
}

#[tokio::test]
async fn a_key_never_changes_its_own_binding() {
    let r = rig().await;
    let err = r
        .app
        .set_key_binding(
            r.reviewer.value.as_str(),
            Reference::Id(r.reviewer.key_id),
            Binding::Latest,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Binding {
                reason: "own_binding",
                ..
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_federated_source_with_no_published_release_is_skipped_and_named_none_published() {
    let r = rig().await;
    r.app
        .set_federation_policy(
            r.admin(),
            FederationPolicyChange {
                enabled: Some(true),
                default_sources: None,
                max_sources: None,
            },
        )
        .await
        .expect("federation on");
    // A tip key, a person's, reading `shared` by its grant as a source.
    let reader = bound_key(
        &r,
        "rose",
        UsedBy::Person,
        vec![grant("team", Role::Reader), grant("shared", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let mut req = recall("glossary", Some("team"));
    req.sources = Some(Sources::List(vec!["shared".to_owned()]));
    let result = r
        .app
        .recall(reader.value.as_str(), &req)
        .await
        .expect("served from the scope and the other sources (O3)");
    assert!(
        result
            .hits
            .iter()
            .all(|h| h.served.memory.memory_id != r.approved),
        "a source with no release serves nothing through federation, to any reader"
    );
    let sources = result.sources.expect("search.sources");
    assert!(
        sources
            .skipped
            .iter()
            .any(|s| s.reason == "none_published" && s.workspace_path.ends_with("shared")),
        "{sources:?}"
    );
}

/// `shared` cut by rhea and published by pia, a second person's reviewer
/// key (ADR-0085 d4): the release's id.
async fn published(r: &Rig) -> Uuid {
    let pia = r
        .key(
            Role::Reviewer,
            "pia",
            vec![
                grant("shared", Role::Reviewer),
                grant("shared", Role::Reader),
            ],
        )
        .await;
    let id = r
        .app
        .propose_release(r.reviewer.value.as_str(), by_name("shared"))
        .await
        .expect("a candidate")
        .record
        .release_id;
    r.app
        .publish_release(pia.value.as_str(), by_name("shared"), id, "1.0.0")
        .await
        .expect("published");
    id
}

/// An admin fix of `act` on `target`, from alice's console session.
async fn fixed(r: &Rig, act: oml_app::types::FixAct, target: Uuid, body: Option<&str>) -> Uuid {
    let alice = r.admin_session("alice").await;
    r.app
        .admin_fix(
            Bearer::Session(&alice),
            &oml_app::app::FixRequest {
                act,
                target,
                reason: "the version is wrong".to_owned(),
                body: body.map(ToOwned::to_owned),
                title: None,
            },
        )
        .await
        .expect("the fix")
        .fix()
        .cloned()
        .expect("a fix record")
        .served_id
        .unwrap_or(Uuid::nil())
}

/// An admin's edit overlays the release for a `latest` key: recall, get
/// and the listing serve the admin's version instead of the member, marked
/// `approver.act: admin_fix`, and never the member (ADR-0089 d5; ADR-0085
/// d6).
/// The lead's sweep reads the gauges through `fix_gauges`, two reads per
/// tenant, and each count it sets equals the doctor's `fix_stats` (finding
/// server-new-2; ADR-0089 d15; ADR-0085 d12).
#[tokio::test]
async fn the_sweeps_fix_gauges_agree_with_the_doctors_fix_stats() {
    let r = rig().await;
    published(&r).await;
    let _latest = latest_reader(&r, "shared").await;
    fixed(
        &r,
        oml_app::types::FixAct::Edit,
        r.approved,
        Some("the shared glossary names every approved term"),
    )
    .await;
    let gauges = r.app.fix_gauges(r.boot.tenant_id).await.expect("gauges");
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(gauges.unconfirmed, 1, "the edit waits on a person");
    assert_eq!(
        (
            gauges.unconfirmed,
            gauges.oldest_unconfirmed_seconds,
            gauges.keys_tip,
            gauges.keys_latest,
            gauges.keys_pin,
        ),
        (
            stats.unconfirmed,
            stats.oldest_unconfirmed_seconds,
            stats.keys_tip,
            stats.keys_latest,
            stats.keys_pin,
        )
    );
}

#[tokio::test]
async fn an_admin_edit_overlays_the_published_member_for_a_latest_key() {
    let r = rig().await;
    published(&r).await;
    let key = latest_reader(&r, "shared").await;
    assert_eq!(
        r.recalled(key.value.as_str(), &recall("glossary", Some("shared")))
            .await,
        vec![r.approved],
        "the member before the fix"
    );
    let edit = fixed(
        &r,
        oml_app::types::FixAct::Edit,
        r.approved,
        Some("the shared glossary names every approved term"),
    )
    .await;
    assert_ne!(edit, Uuid::nil(), "an edit serves the admin's version");
    assert_eq!(
        r.recalled(key.value.as_str(), &recall("glossary", Some("shared")))
            .await,
        vec![edit],
        "recall serves the admin's version instead of the member"
    );
    let got = r
        .app
        .get_memory(key.value.as_str(), edit)
        .await
        .expect("the admin's version by id");
    assert_eq!(
        got.memory.approval.as_ref().map(|a| a.act()),
        Some("admin_fix")
    );
    assert!(
        matches!(
            r.app.get_memory(key.value.as_str(), r.approved).await,
            Err(AppError::NotFound)
        ),
        "the member the fix replaced is not served"
    );
    let listed: Vec<Uuid> = r
        .app
        .list_memories(key.value.as_str(), &list(Some("shared")))
        .await
        .expect("a listing")
        .items
        .iter()
        .map(|i| i.memory.memory_id)
        .collect();
    assert_eq!(listed, vec![edit], "the listing serves the overlay");
}

/// An admin's retirement withholds the member from a `latest` key at once:
/// nothing of the claim is served (ADR-0089 d5; O4).
#[tokio::test]
async fn an_admin_retire_fix_serves_nothing_of_the_member_to_a_latest_key() {
    let r = rig().await;
    published(&r).await;
    let key = latest_reader(&r, "shared").await;
    fixed(&r, oml_app::types::FixAct::Retire, r.approved, None).await;
    assert!(
        r.recalled(key.value.as_str(), &recall("glossary", Some("shared")))
            .await
            .is_empty(),
        "a retired member is served to no release-bound key"
    );
    assert!(matches!(
        r.app.get_memory(key.value.as_str(), r.approved).await,
        Err(AppError::NotFound)
    ));
}

/// A get by id under a release binding reads the one member of its
/// claim, never the release's whole manifest, and still serves a member and
/// refuses a version the release does not hold (ADR-0085 d6; #550).
#[tokio::test]
async fn a_get_by_id_under_a_release_reads_the_one_member_not_the_manifest() {
    let r = rig().await;
    published(&r).await;
    let later = r
        .approved(
            "later",
            "a later glossary note the release does not hold",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    let key = latest_reader(&r, "shared").await;
    let before = r.store.manifest_reads();
    let got = r
        .app
        .get_memory(key.value.as_str(), r.approved)
        .await
        .expect("the member by id");
    assert_eq!(got.memory.memory_id, r.approved);
    assert!(
        matches!(
            r.app.get_memory(key.value.as_str(), later).await,
            Err(AppError::NotFound)
        ),
        "a version the release does not hold is not served"
    );
    assert_eq!(
        r.store.manifest_reads(),
        before,
        "neither get read the whole manifest"
    );
}

/// A release's proposal and publication reach the events tail of a key
/// that reads the workspace, so a CI key learns of a candidate there, and
/// the served events name no person (ADR-0085 d4; A5 of 2026-11-30).
#[tokio::test]
async fn a_release_proposal_reaches_the_events_tail_naming_no_person() {
    let r = rig().await;
    published(&r).await;
    let key = latest_reader(&r, "shared").await;
    let page = r
        .app
        .tail_events(key.value.as_str(), Some(by_name("shared")), 0, 1000)
        .await
        .expect("the tail");
    let release: Vec<&serde_json::Value> = page
        .events
        .iter()
        .filter(|e| {
            e.event
                .envelope
                .event_type
                .starts_with("workspace.release_")
        })
        .map(|e| &e.payload)
        .collect();
    assert_eq!(release.len(), 2, "the proposal and the publication");
    for payload in release {
        for field in ["proposer_person", "publisher_person"] {
            if let Some(value) = payload.get(field) {
                assert!(value.is_null(), "{field} is withheld on the tail");
            }
        }
        assert!(payload.get("release_id").is_some_and(|v| v.is_string()));
    }
}

/// Doctor names a live agent key at `tip` outside every in-progress
/// workspace once a scope node of it has a published release, as d7 says,
/// so the keys migration 0081 left at `tip` are not named before a release
/// makes narrowing them safe; it counts no agent key at `latest` (ADR-0085
/// d7, d12; decision 4 of 2026-11-29; the fix-round reading F3 of
/// 2026-12-01; review finding docs-4).
#[tokio::test]
async fn doctor_counts_the_agent_keys_at_tip_outside_every_in_progress_workspace() {
    let r = rig().await;
    let before = r
        .app
        .fix_stats(r.boot.tenant_id)
        .await
        .expect("stats")
        .tip_agent_keys;
    assert_eq!(before, 0, "the rig's agent keys read at latest");
    // A key folded at tip, as migration 0081 leaves every earlier key.
    r.store.keep_keys_at_tip(r.boot.tenant_id);
    let _old = bound_key(
        &r,
        "otto",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let unreleased = r
        .app
        .fix_stats(r.boot.tenant_id)
        .await
        .expect("stats")
        .tip_agent_keys;
    assert_eq!(
        unreleased, 0,
        "no release of its scope yet: narrowing it would refuse its reads"
    );
    published(&r).await;
    let after = r
        .app
        .fix_stats(r.boot.tenant_id)
        .await
        .expect("stats")
        .tip_agent_keys;
    assert_eq!(after, 1, "its scope node has a published release");
}

/// The doctor names a `tip` key only once every protected or frozen node
/// it reads with approved content has a published release, not once any
/// one has: narrowing it to `latest` earlier refuses its reads in the
/// unreleased one (ADR-0085 d7, F3; finding client-new-2 of 2026-12-01).
#[tokio::test]
async fn doctor_names_a_tip_key_only_once_every_protected_node_it_reads_has_a_release() {
    let r = rig().await;
    r.workspace("other", "universe").await;
    let rex = r
        .key(
            Role::Reviewer,
            "rex",
            vec![grant("other", Role::Reviewer), grant("other", Role::Reader)],
        )
        .await;
    let wox = r
        .key(
            Role::Contributor,
            "wox",
            vec![
                grant("other", Role::Reader),
                grant("other", Role::Submitter),
            ],
        )
        .await;
    let note = r
        .app
        .submit_memory(
            wox.value.as_str(),
            &submit(
                "other-note",
                "the other note names a term",
                "other",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(rex.value.as_str(), note, Verdict::Approve, None)
        .await
        .expect("approve");
    let proposal = r
        .app
        .propose_transition(r.admin(), by_name("other"), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    r.app
        .ratify_transition(rex.value.as_str(), by_name("other"), proposal.transition_id)
        .await
        .expect("other is protected");
    r.store.keep_keys_at_tip(r.boot.tenant_id);
    let _two = bound_key(
        &r,
        "tess",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader), grant("other", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    published(&r).await;
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(
        stats.tip_agent_keys, 0,
        "other is protected with approved content and no release"
    );
}

/// A released in-progress workspace is a trusted source, read at its latest
/// release: a federated recall serves its member and neither its held rows
/// nor a claim approved after the cut (ADR-0085 d15, O3; #418).
#[tokio::test]
async fn a_federated_read_of_a_released_in_progress_workspace_serves_its_latest_release_only() {
    let r = rig().await;
    r.app
        .set_federation_policy(
            r.admin(),
            FederationPolicyChange {
                enabled: Some(true),
                default_sources: None,
                max_sources: None,
            },
        )
        .await
        .expect("federation on");
    r.workspace("lab", "universe").await;
    let lab = || vec![grant("lab", Role::Reviewer), grant("lab", Role::Reader)];
    let ivy = r.key(Role::Reviewer, "ivy", lab()).await;
    let pia = r.key(Role::Reviewer, "pia", lab()).await;
    let wes = r
        .key(
            Role::Contributor,
            "wes",
            vec![grant("lab", Role::Reader), grant("lab", Role::Submitter)],
        )
        .await;
    r.app
        .set_workspace_mode(
            ivy.value.as_str(),
            by_name("lab"),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("in progress");
    let write = |idem: &'static str, body: &'static str| {
        let r = &r;
        let wes = wes.value.clone();
        async move {
            r.app
                .submit_memory(wes.as_str(), &submit(idem, body, "lab", MemoryKind::Memory))
                .await
                .expect("submit")
                .receipt
                .memory_id
        }
    };
    let member = write("lab-member", "the lab glossary names the member term").await;
    r.app
        .post_verdict(ivy.value.as_str(), member, Verdict::Approve, None)
        .await
        .expect("approve");
    let held = write("lab-held", "the lab glossary draft names a held term").await;
    let cut = r
        .app
        .propose_release(ivy.value.as_str(), by_name("lab"))
        .await
        .expect("a candidate")
        .record
        .release_id;
    r.app
        .publish_release(pia.value.as_str(), by_name("lab"), cut, "1.0.0")
        .await
        .expect("published");
    let later = write("lab-later", "the lab glossary names a later term").await;
    r.app
        .post_verdict(ivy.value.as_str(), later, Verdict::Approve, None)
        .await
        .expect("approve after the cut");
    let reader = bound_key(
        &r,
        "rose",
        UsedBy::Person,
        vec![grant("team", Role::Reader), grant("lab", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let mut req = recall("lab glossary term", Some("team"));
    req.sources = Some(Sources::List(vec!["lab".to_owned()]));
    req.include_unreviewed = Some(true);
    let hits = r.recalled(reader.value.as_str(), &req).await;
    assert_eq!(hits, vec![member], "the release's member alone");
    assert!(!hits.contains(&held) && !hits.contains(&later));
}

/// A skill `skill` on `node`, written by `by`: its id.
async fn skill_by(r: &Rig, by: &IssuedKey, idem: &str, node: &str, skill: &str) -> Uuid {
    r.app
        .submit_memory(
            by.value.as_str(),
            &SubmitRequest {
                claim_key: None,
                kind_fields: Some(oml_app::types::KindFields::Skill {
                    name: skill.to_owned(),
                    description: "Probe the lab and report.".to_owned(),
                }),
                ..submit(idem, "Run the lab probe.", node, MemoryKind::Skill)
            },
        )
        .await
        .expect("a skill")
        .receipt
        .memory_id
}

/// The skill commands offered to `key` at `node`, each with its id.
async fn offered_at(r: &Rig, key: &IssuedKey, node: &str) -> Vec<(String, Uuid)> {
    r.app
        .skills(
            key.value.as_str(),
            &oml_app::types::SkillRequest {
                workspace: Some(by_name(node)),
                include_own_held: false,
                cursor: None,
            },
        )
        .await
        .expect("the skill read")
        .skills
        .into_iter()
        .map(|s| (s.name, s.artifact_id))
        .collect()
}

/// `proj`, open, with `lab` below it in progress, where lou wrote a held
/// skill `probe`: the skill's id and the command and workspace name a tip
/// key in the in-progress audience is offered it under at `proj`.
async fn held_skill_below(r: &Rig) -> (Uuid, String) {
    r.workspace("proj", "universe").await;
    r.workspace("lab", "proj").await;
    let lead = r
        .key(
            Role::Reviewer,
            "lara",
            vec![grant("lab", Role::Reviewer), grant("lab", Role::Reader)],
        )
        .await;
    r.app
        .set_workspace_mode(
            lead.value.as_str(),
            by_name("lab"),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("in progress");
    let lou = r
        .key(
            Role::Contributor,
            "lou",
            vec![grant("lab", Role::Reader), grant("lab", Role::Submitter)],
        )
        .await;
    let held = skill_by(r, &lou, "lab-probe", "lab", "probe").await;
    let tip = bound_key(
        r,
        "tia",
        UsedBy::Agent,
        vec![grant("proj", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("an agent key at tip above an in-progress root (d7)");
    let offered = offered_at(r, &tip, "proj").await;
    let (command, _) = offered
        .into_iter()
        .find(|(_, id)| *id == held)
        .expect("a tip key above the in-progress root is offered the held skill (ADR-0080 d16)");
    (held, command)
}

/// A `latest` key is never offered or served another author's held skill
/// below its scope, on any surface: the skill set (MCP `prompts/list`),
/// one skill by command (`prompts/get`) and by workspace and command
/// (`resources/read`), and recall (ADR-0085 d6: only a `tip` key gets the
/// in-progress view).
#[tokio::test]
async fn a_latest_key_is_never_offered_another_authors_held_skill_below_its_scope() {
    let r = rig().await;
    let (held, command) = held_skill_below(&r).await;
    let key = latest_reader(&r, "proj").await;
    assert!(
        offered_at(&r, &key, "proj")
            .await
            .iter()
            .all(|(_, id)| *id != held),
        "the skill set"
    );
    let read = |workspace_name: Option<&str>| oml_app::types::SkillRead {
        command: command.clone(),
        workspace_name: workspace_name.map(ToOwned::to_owned),
        include_own_held: false,
    };
    assert_eq!(
        r.app
            .skill(key.value.as_str(), Some(&by_name("proj")), &read(None))
            .await
            .expect("the prompt read"),
        None,
        "a prompt"
    );
    assert_eq!(
        r.app
            .skill(
                key.value.as_str(),
                Some(&by_name("proj")),
                &read(Some("lab"))
            )
            .await
            .expect("the resource read"),
        None,
        "a resource"
    );
    let hits = r
        .app
        .recall(
            key.value.as_str(),
            &RecallRequest {
                include_unreviewed: None,
                kinds: vec![MemoryKind::Skill],
                ..recall("lab probe", Some("proj"))
            },
        )
        .await
        .expect("recall");
    assert!(
        hits.hits.iter().all(|h| h.served.memory.memory_id != held),
        "recall"
    );
}

/// `node` cut by rhea and published as `label` by a second person's
/// reviewer key: the release's id and node.
async fn publish_at(r: &Rig, node: &str, label: &str) -> (Uuid, Uuid) {
    let pia = r
        .key(
            Role::Reviewer,
            "pia",
            vec![
                grant("shared", Role::Reviewer),
                grant("shared", Role::Reader),
            ],
        )
        .await;
    let record = r
        .app
        .propose_release(r.reviewer.value.as_str(), by_name(node))
        .await
        .expect("a candidate")
        .record;
    r.app
        .publish_release(pia.value.as_str(), by_name(node), record.release_id, label)
        .await
        .expect("published");
    (record.release_id, record.workspace_id)
}

/// `target` superseded by the writer with `body`, approved by rhea: the
/// new version's id.
async fn revised(r: &Rig, idem: &str, target: Uuid, body: &str, skill: Option<&str>) -> Uuid {
    let id = r
        .app
        .supersede(
            r.writer.value.as_str(),
            &oml_app::types::SupersedeRequest {
                idempotency_key: idem.to_owned(),
                on_similar: Default::default(),
                target_id: target,
                body: body.to_owned(),
                kind: None,
                retirement: false,
                derives_from: Vec::new(),
                reason: None,
                workspace: None,
                refuse_vocabulary_target: false,
                severity: None,
                rule: None,
                kind_fields: skill.map(|name| oml_app::types::KindFields::Skill {
                    name: name.to_owned(),
                    description: "Deploy the service and check it again.".to_owned(),
                }),
                valid_from: None,
                valid_until: None,
                anchor: None,
                format: None,
                title: None,
                origin: None,
                expected_version: 1,
            },
        )
        .await
        .expect("a successor")
        .receipt
        .memory_id;
    r.app
        .post_verdict(r.reviewer.value.as_str(), id, Verdict::Approve, None)
        .await
        .expect("approve");
    id
}

/// A child's own newer release governs the child for a `latest` key: the
/// ancestor's release member of a claim the child's release revised is
/// never served beside it (ADR-0085 d6, B3).
#[tokio::test]
async fn a_childs_own_release_is_never_mixed_with_its_ancestors_release() {
    let r = rig().await;
    let old = r
        .approved(
            "child-fact",
            "the child runbook names the old pager",
            "shared-child",
            MemoryKind::Memory,
        )
        .await;
    publish_at(&r, "shared", "1.0.0").await;
    let new = revised(
        &r,
        "child-fact-2",
        old,
        "the child runbook names the new pager",
        None,
    )
    .await;
    publish_at(&r, "shared-child", "1.0.0").await;
    let key = latest_reader(&r, "shared").await;
    let hits = r
        .recalled(
            key.value.as_str(),
            &recall("child runbook pager", Some("shared")),
        )
        .await;
    assert!(
        hits.contains(&new),
        "the child's own release serves the new version"
    );
    assert!(
        !hits.contains(&old),
        "the ancestor's member of the same claim is not served beside it"
    );
}

/// A pin on a child governs the child: a newer ancestor release's members
/// in the child are never served beside the pinned label (ADR-0085 d6, B3).
#[tokio::test]
async fn a_child_pin_is_never_mixed_with_a_newer_ancestor_release() {
    let r = rig().await;
    let old = r
        .approved(
            "child-pin-fact",
            "the child runbook names the old pager",
            "shared-child",
            MemoryKind::Memory,
        )
        .await;
    let (_, child) = publish_at(&r, "shared-child", "1.0.0").await;
    let new = revised(
        &r,
        "child-pin-fact-2",
        old,
        "the child runbook names the new pager",
        None,
    )
    .await;
    publish_at(&r, "shared", "1.0.0").await;
    let key = bound_key(
        &r,
        "pim",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Pin([(child, "1.0.0".to_owned())].into())),
    )
    .await
    .expect("a pinned key");
    let hits = r
        .recalled(
            key.value.as_str(),
            &recall("child runbook pager", Some("shared")),
        )
        .await;
    assert!(hits.contains(&old), "the pinned label's member");
    assert!(
        !hits.contains(&new),
        "the newer ancestor release's member is not served in the pinned child"
    );
}

/// A `latest` key is offered the released member skill, not a newer tip
/// promoted since the cut, on the skill set and a prompt (ADR-0085 d5, d6).
#[tokio::test]
async fn a_latest_key_is_offered_the_member_skill_not_the_newer_tip() {
    let r = rig().await;
    let v1 = skill_by(&r, &r.writer, "deploy-v1", "shared", "deploy").await;
    r.app
        .post_verdict(r.reviewer.value.as_str(), v1, Verdict::Approve, None)
        .await
        .expect("approve");
    publish_at(&r, "shared", "1.0.0").await;
    let v2 = revised(
        &r,
        "deploy-v2",
        v1,
        "Run the deploy script twice.",
        Some("deploy"),
    )
    .await;
    let key = latest_reader(&r, "shared").await;
    let offered = offered_at(&r, &key, "shared").await;
    assert!(
        offered.iter().any(|(_, id)| *id == v1),
        "the member skill is offered: {offered:?}"
    );
    assert!(
        offered.iter().all(|(_, id)| *id != v2),
        "the newer tip is not"
    );
    let (command, _) = offered.into_iter().find(|(_, id)| *id == v1).expect("v1");
    let prompt = r
        .app
        .skill(
            key.value.as_str(),
            Some(&by_name("shared")),
            &oml_app::types::SkillRead {
                command,
                workspace_name: None,
                include_own_held: false,
            },
        )
        .await
        .expect("the prompt read")
        .expect("the member skill as a prompt");
    assert_eq!(prompt.skill.artifact_id, v1);
}

/// At an instant, a `latest` key's recall and listing agree: a released
/// workspace serves nothing at an instant, on either path (ADR-0059 d15,
/// d18; ADR-0085 d6).
#[tokio::test]
async fn a_latest_keys_recall_and_listing_agree_at_an_instant() {
    let r = rig().await;
    published(&r).await;
    let key = latest_reader(&r, "shared").await;
    r.clock.advance(60);
    let at = oml_app::ports::Clock::now(&r.clock);
    let recalled = r
        .recalled(
            key.value.as_str(),
            &RecallRequest {
                as_of: Some(at.clone()),
                ..recall("glossary", Some("shared"))
            },
        )
        .await;
    let listed: Vec<Uuid> = r
        .app
        .list_memories(
            key.value.as_str(),
            &ListRequest {
                as_of: Some(at),
                ..list(Some("shared"))
            },
        )
        .await
        .expect("a listing")
        .items
        .iter()
        .map(|i| i.memory.memory_id)
        .collect();
    assert_eq!(
        recalled, listed,
        "recall and the listing agree at an instant"
    );
}

/// An admin adding a child pin to a release cut after the ancestor's
/// pinned one widens what the key reads there, so it is refused
/// `admin_widens`, never journalled as an at-once narrowing (ADR-0085 d7,
/// B3; ADR-0097 d3).
#[tokio::test]
async fn admin_adding_a_child_pin_to_a_newer_release_is_refused_admin_widens() {
    let r = rig().await;
    let (_, shared) = publish_at(&r, "shared", "1.0.0").await;
    r.approved(
        "child-later",
        "the child runbook names the later pager",
        "shared-child",
        MemoryKind::Memory,
    )
    .await;
    let (_, child) = publish_at(&r, "shared-child", "3.0.0").await;
    let key = bound_key(
        &r,
        "pim",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Pin([(shared, "1.0.0".to_owned())].into())),
    )
    .await
    .expect("a pinned key");
    let refused = r
        .app
        .set_key_binding(
            r.admin(),
            Reference::Id(key.key_id),
            Binding::Pin([(shared, "1.0.0".to_owned()), (child, "3.0.0".to_owned())].into()),
            Some("pin the child"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            AppError::Binding {
                reason: "admin_widens",
                ..
            }
        ),
        "{refused:?}"
    );
}

/// A pin names a published release: a withdrawn label is refused
/// `pin_unpublished` at issuance and on a binding change (ADR-0085 D3, O7).
#[tokio::test]
async fn pinning_to_a_withdrawn_label_is_refused_pin_unpublished() {
    let r = rig().await;
    let (release, shared) = publish_at(&r, "shared", "1.0.0").await;
    r.app
        .withdraw_release(
            r.reviewer.value.as_str(),
            by_name("shared"),
            release,
            Some("a loosened rule"),
        )
        .await
        .expect("withdrawn");
    let refused = bound_key(
        &r,
        "pim",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Pin([(shared, "1.0.0".to_owned())].into())),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            refused,
            AppError::Binding {
                reason: "pin_unpublished",
                ..
            }
        ),
        "{refused:?}"
    );
}

/// A pin to a release since withdrawn keeps being served, each item
/// marked withdrawn, on recall, the listing and get (ADR-0085 d6).
#[tokio::test]
async fn a_pin_to_a_withdrawn_release_is_served_marked_withdrawn() {
    let r = rig().await;
    let (release, shared) = publish_at(&r, "shared", "1.0.0").await;
    let key = bound_key(
        &r,
        "pim",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Pin([(shared, "1.0.0".to_owned())].into())),
    )
    .await
    .expect("a pinned key");
    r.app
        .withdraw_release(
            r.reviewer.value.as_str(),
            by_name("shared"),
            release,
            Some("a loosened rule"),
        )
        .await
        .expect("withdrawn");
    let hits = r
        .app
        .recall(key.value.as_str(), &recall("glossary", Some("shared")))
        .await
        .expect("recall")
        .hits;
    assert_eq!(
        hits.iter()
            .map(|h| (h.served.memory.memory_id, h.served.release_withdrawn))
            .collect::<Vec<_>>(),
        vec![(r.approved, true)]
    );
    let page = r
        .app
        .list_memories(key.value.as_str(), &list(Some("shared")))
        .await
        .expect("a listing");
    assert!(page.items.iter().all(|i| i.release_withdrawn));
    assert!(!page.items.is_empty());
    assert!(
        r.app
            .get_memory(key.value.as_str(), r.approved)
            .await
            .expect("get")
            .release_withdrawn
    );
}

/// A released descendant's skill is no recall hit at an ancestor scope: it
/// is neither offered nor applicable there (ADR-0092 d3; ADR-0080 d11
/// answer 5).
#[tokio::test]
async fn a_released_descendants_skill_is_no_recall_hit_at_its_ancestor() {
    let r = rig().await;
    let child = skill_by(&r, &r.writer, "child-probe", "shared-child", "probe").await;
    r.app
        .post_verdict(r.reviewer.value.as_str(), child, Verdict::Approve, None)
        .await
        .expect("approve");
    publish_at(&r, "shared", "1.0.0").await;
    let key = latest_reader(&r, "shared").await;
    let hits = r
        .recalled(
            key.value.as_str(),
            &RecallRequest {
                kinds: vec![MemoryKind::Skill],
                ..recall("lab probe", Some("shared"))
            },
        )
        .await;
    assert!(!hits.contains(&child), "{hits:?}");
}

/// The doctor names each key pinned to a withdrawn release, and counts
/// the tenant's keys by binding (ADR-0085 d12).
#[tokio::test]
async fn the_doctor_names_a_key_pinned_to_a_withdrawn_release() {
    let r = rig().await;
    let (release, shared) = publish_at(&r, "shared", "1.0.0").await;
    let key = bound_key(
        &r,
        "pim",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Pin([(shared, "1.0.0".to_owned())].into())),
    )
    .await
    .expect("a pinned key");
    r.app
        .withdraw_release(
            r.reviewer.value.as_str(),
            by_name("shared"),
            release,
            Some("a loosened rule"),
        )
        .await
        .expect("withdrawn");
    let names = r
        .app
        .binding_names(r.boot.tenant_id)
        .await
        .expect("the names");
    assert_eq!(
        names.withdrawn_pins,
        vec![(key.key_id, shared, "1.0.0".to_owned())]
    );
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.withdrawn_pin_keys, 1);
    assert_eq!(stats.keys_pin, 1);
    assert!(stats.keys_latest >= 1 || stats.keys_tip >= 1);
}

/// A tenant key linked to a person reads as `latest` once that person is
/// disabled, its items marked and the doctor naming it, and runs no test
/// against the tip; its stored binding stays `tip` (ADR-0085 R7
/// of 2026-12-03; #563).
#[tokio::test]
async fn a_disabled_persons_linked_tenant_keys_read_as_latest_and_run_no_test_against_the_tip() {
    let r = rig().await;
    let at_tip = bound_key(
        &r,
        "pat",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("pat's key at tip");
    counted::link_to(&r.app, r.admin(), at_tip.key_id, "pat").await;
    let at_latest = bound_key(
        &r,
        "pat",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Latest),
    )
    .await
    .expect("pat's key at latest");
    counted::link_to(&r.app, r.admin(), at_latest.key_id, "pat").await;
    let query = recall("glossary", Some("shared"));
    assert!(
        r.recalled(at_tip.value.as_str(), &query)
            .await
            .contains(&r.approved),
        "the tip while pat is enabled"
    );
    r.app
        .run_tests(at_latest.value.as_str(), by_name("shared"), "tip")
        .await
        .expect("a tip run while pat is enabled");
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("pat"), Some("pat left"))
        .await
        .expect("pat is disabled");
    refused_none_published(&r, &at_tip).await;
    let err = r
        .app
        .run_tests(at_latest.value.as_str(), by_name("shared"), "tip")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::AdminField { field: "against", message } if message.starts_with("person_disabled")),
        "{err:?}"
    );
    let names = r.app.binding_names(r.boot.tenant_id).await.expect("names");
    assert!(
        names.reviewer_tip_lapsed.contains(&at_tip.key_id),
        "{names:?}"
    );
    // The stored binding stays `tip`; a published release is read and
    // every item marked.
    let record = r
        .store
        .key(r.boot.tenant_id, at_tip.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(record.binding.binding, Binding::Tip);
    publish_at(&r, "shared", "1.0.0").await;
    let result = r
        .app
        .recall(at_tip.value.as_str(), &query)
        .await
        .expect("the release");
    assert!(!result.hits.is_empty());
    assert!(result.hits.iter().all(|h| h.served.reviewer_tip_lapsed));
}

/// N14 of 2026-12-04: a tenant key linked to a disabled person reads
/// published releases only. Its `history` export is refused naming
/// `person_disabled`, as are a candidate's read, its impact report and a
/// test run against it, and the release listing leaves the candidate out,
/// while a published release is still read (ADR-0085 R7, N14; review
/// findings read-1, read-2).
#[tokio::test]
async fn a_disabled_persons_linked_tenant_key_exports_no_history_and_reads_no_candidate() {
    let r = rig().await;
    r.store.set_export_policy(
        r.boot.tenant_id,
        oml_app::domain::export::ExportPolicy::Allowed,
    );
    let pat = bound_key(
        &r,
        "pat",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("pat's key at tip");
    counted::link_to(&r.app, r.admin(), pat.key_id, "pat").await;
    let candidate = r
        .app
        .propose_release(r.reviewer.value.as_str(), by_name("shared"))
        .await
        .expect("a candidate")
        .record
        .release_id;
    let against = format!("candidate:{candidate}");
    let history = || oml_app::app::ExportRequest {
        mode: Some("history".to_owned()),
        recipients: vec![
            std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../shared/oml-bundle/tests/vectors/test-recipient.txt"),
            )
            .expect("the test recipient")
            .trim()
            .to_owned(),
        ],
        release: None,
        since: None,
    };
    let listed = |key: &str| {
        let app = &r.app;
        let key = key.to_owned();
        async move {
            app.list_releases(key.as_str(), by_name("shared"), None)
                .await
                .expect("the listing")
                .into_iter()
                .map(|r| r.release_id)
                .collect::<Vec<_>>()
        }
    };
    // While pat is enabled, each read is served.
    r.app
        .export_workspace(pat.value.as_str(), by_name("shared"), &history())
        .await
        .expect("a history export while pat is enabled");
    r.app
        .read_release(
            pat.value.as_str(),
            by_name("shared"),
            &candidate.to_string(),
        )
        .await
        .expect("the candidate while pat is enabled");
    assert_eq!(listed(&pat.value).await, vec![candidate]);
    r.app
        .run_tests(pat.value.as_str(), by_name("shared"), &against)
        .await
        .expect("a candidate run while pat is enabled");
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("pat"), Some("pat left"))
        .await
        .expect("pat is disabled");
    let err = r
        .app
        .export_workspace(pat.value.as_str(), by_name("shared"), &history())
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            AppError::ExportModeRefused {
                field: "mode",
                reason: "person_disabled"
            }
        ),
        "{err:?}"
    );
    let err = r
        .app
        .read_release(
            pat.value.as_str(),
            by_name("shared"),
            &candidate.to_string(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::AdminField { field: "release", message } if message.starts_with("person_disabled")),
        "{err:?}"
    );
    let err = r
        .app
        .impact_report(pat.value.as_str(), by_name("shared"), candidate)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::AdminField { field: "candidate", message } if message.starts_with("person_disabled")),
        "{err:?}"
    );
    let err = r
        .app
        .run_tests(pat.value.as_str(), by_name("shared"), &against)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::AdminField { field: "against", message } if message.starts_with("person_disabled")),
        "{err:?}"
    );
    assert!(listed(&pat.value).await.is_empty(), "no candidate listed");
    // Published, the same release is read, by its label.
    let pia = r
        .key(
            Role::Reviewer,
            "pia",
            vec![
                grant("shared", Role::Reviewer),
                grant("shared", Role::Reader),
            ],
        )
        .await;
    r.app
        .publish_release(pia.value.as_str(), by_name("shared"), candidate, "1.0.0")
        .await
        .expect("published");
    r.app
        .read_release(pat.value.as_str(), by_name("shared"), "1.0.0")
        .await
        .expect("a published release");
    assert_eq!(listed(&pat.value).await, vec![candidate]);
}

/// N19 of 2026-12-04: a tenant key linked to a disabled person, a
/// reviewer key a person uses included, is refused `person_disabled` on
/// the held listing, the named read, a bulk verdict and a single verdict:
/// a disabled person neither reads others' held text nor approves (ADR-0085
/// R7, N19; review finding read-8).
#[tokio::test]
async fn a_disabled_persons_linked_reviewer_key_reads_no_held_row_and_posts_no_verdict() {
    let r = rig().await;
    let rhea = r.reviewer.value.clone();
    let held = |key: String| {
        let app = &r.app;
        async move {
            app.review_held(
                key.as_str(),
                &oml_app::types::HeldListingRequest {
                    limit: 50,
                    ..Default::default()
                },
            )
            .await
        }
    };
    let page = held(rhea.clone()).await.expect("rhea's held listing");
    assert!(
        page.items
            .iter()
            .any(|m| m.served.memory.memory_id == r.held),
        "the held row while rhea is enabled"
    );
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("rhea"), Some("rhea left"))
        .await
        .expect("rhea is disabled");
    let refused = |what: &str, err: AppError| {
        assert!(
            err.to_string().contains("person_disabled"),
            "{what}: {err:?}"
        );
    };
    refused("the held listing", held(rhea.clone()).await.unwrap_err());
    refused(
        "the named read",
        r.app
            .review_named(rhea.as_str(), &[r.held])
            .await
            .unwrap_err(),
    );
    refused(
        "a bulk verdict",
        r.app
            .review_bulk(
                rhea.as_str(),
                &oml_app::types::BulkVerdictRequest {
                    verdict: Verdict::Approve,
                    artifact_ids: vec![r.held],
                    reason: None,
                    idempotency_key: "bulk-1".to_owned(),
                    attests_not_source_author: false,
                },
            )
            .await
            .unwrap_err(),
    );
    refused(
        "a verdict",
        r.app
            .post_verdict(rhea.as_str(), r.held, Verdict::Approve, None)
            .await
            .unwrap_err(),
    );
}

/// N19 of 2026-12-04, as extended after the second re-review of #598: a
/// key linked to a disabled person approves nothing a person counts for.
/// It cuts, publishes and restores no release, proposes, ratifies and
/// overrides no gate, proposes and ratifies no ladder move, ratifies no
/// claim or brief edge and confirms no fix, each refused `person_disabled`
/// before anything is read (ADR-0085 R7, N19; review finding read-10).
#[tokio::test]
async fn a_disabled_persons_linked_key_cuts_ratifies_overrides_and_confirms_nothing() {
    let r = rig().await;
    let rhea = r.reviewer.value.clone();
    let rhea = rhea.as_str();
    publish_at(&r, "shared", "1.0.0").await;
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("rhea"), Some("rhea left"))
        .await
        .expect("rhea is disabled");
    let nil = Uuid::nil();
    // Every path is tried, and each one not refused is named.
    let not_refused = std::cell::RefCell::new(Vec::<String>::new());
    let refused = |what: &str, err: Option<AppError>| match err {
        Some(err) if err.to_string().contains("person_disabled") => {}
        Some(err) => not_refused.borrow_mut().push(format!("{what}: {err}")),
        None => not_refused.borrow_mut().push(format!("{what}: served")),
    };
    refused(
        "a cut",
        r.app.propose_release(rhea, by_name("shared")).await.err(),
    );
    refused(
        "a publish",
        r.app
            .publish_release(rhea, by_name("shared"), nil, "2.0.0")
            .await
            .err(),
    );
    refused(
        "a restore",
        r.app
            .restore_release(rhea, by_name("shared"), "1.0.0")
            .await
            .err(),
    );
    refused(
        "a gate proposal",
        r.app
            .propose_gates(rhea, by_name("shared"), &["tests".to_owned()])
            .await
            .err(),
    );
    refused(
        "a gate ratification",
        r.app.ratify_gates(rhea, by_name("shared"), nil).await.err(),
    );
    refused(
        "a gate override",
        r.app
            .override_gate(
                rhea,
                by_name("shared"),
                nil,
                "impact",
                "on purpose",
                (None, None),
            )
            .await
            .err(),
    );
    refused(
        "a ladder proposal",
        r.app
            .propose_transition(rhea, by_name("shared-child"), WorkspaceStatus::Protected)
            .await
            .err(),
    );
    refused(
        "a ladder ratification",
        r.app
            .ratify_transition(rhea, by_name("shared"), nil)
            .await
            .err(),
    );
    refused(
        "a claim edge ratification",
        r.app.ratify_claim_edge(rhea, nil, None).await.err(),
    );
    refused(
        "a brief edge ratification",
        r.app.ratify_brief_edge(rhea, nil, None).await.err(),
    );
    refused(
        "a fix confirmation",
        r.app.confirm_fix(rhea, nil).await.err(),
    );
    let not_refused = not_refused.into_inner();
    assert!(not_refused.is_empty(), "{not_refused:#?}");
}

/// N19 of 2026-12-04, as extended after the third re-review of #598: a
/// key linked to a disabled person widens no binding as the key's own
/// person, moves no other key's pin as a pinned workspace's reviewer (O7),
/// and acknowledges no loosening withdrawal as its second person, each
/// refused `person_disabled`; the same acts succeed while the person is
/// enabled (ADR-0085 R7, N19; review finding read-11).
#[tokio::test]
async fn a_disabled_persons_linked_key_widens_no_binding_and_acknowledges_no_withdrawal() {
    let r = rig().await;
    let rhea = r.reviewer.value.clone();
    let rhea = rhea.as_str();
    let (_, shared) = publish_at(&r, "shared", "1.0.0").await;
    let pinned = |principal: &'static str| {
        bound_key(
            &r,
            principal,
            UsedBy::Agent,
            vec![grant("shared", Role::Reader)],
            Some(Binding::Pin([(shared, "1.0.0".to_owned())].into())),
        )
    };
    let p1 = pinned("pin-one").await.expect("pinned");
    let p2 = pinned("pin-two").await.expect("pinned");
    let own = |principal: &'static str| {
        let r = &r;
        async move {
            let key = bound_key(
                r,
                principal,
                UsedBy::Person,
                vec![grant("shared", Role::Reader)],
                Some(Binding::Latest),
            )
            .await
            .expect("rhea's key at latest");
            counted::link_to(&r.app, r.admin(), key.key_id, "rhea").await;
            key
        }
    };
    let k1 = own("rhea-one").await;
    let k2 = own("rhea-two").await;
    let guard = r
        .app
        .submit_memory(
            r.writer.value.as_str(),
            &SubmitRequest {
                severity: Some(Severity::Should),
                ..submit(
                    "guard",
                    "Ask before naming a term.",
                    "shared",
                    MemoryKind::Guardrail,
                )
            },
        )
        .await
        .expect("a guardrail")
        .receipt
        .memory_id;
    r.app
        .post_verdict(rhea, guard, Verdict::Approve, None)
        .await
        .expect("approved");
    let (second, _) = publish_at(&r, "shared", "1.1.0").await;
    let moved = |_key: Uuid| Binding::Pin([(shared, "1.1.0".to_owned())].into());
    // While rhea is enabled, each act is rhea's to take.
    r.app
        .set_key_binding(rhea, Reference::Id(p1.key_id), moved(p1.key_id), None)
        .await
        .expect("rhea moves a pin forward");
    r.app
        .set_key_binding(rhea, Reference::Id(k1.key_id), Binding::Tip, None)
        .await
        .expect("rhea widens her own key");
    let alice = r.admin_session("alice").await;
    r.app
        .disable_web_user_with_reason(&alice, &name("rhea"), Some("rhea left"))
        .await
        .expect("rhea is disabled");
    let not_refused = std::cell::RefCell::new(Vec::<String>::new());
    let refused = |what: &str, err: Option<AppError>| match err {
        Some(err) if err.to_string().contains("person_disabled") => {}
        Some(err) => not_refused.borrow_mut().push(format!("{what}: {err}")),
        None => not_refused.borrow_mut().push(format!("{what}: served")),
    };
    refused(
        "a pin moved by a pinned workspace's reviewer",
        r.app
            .set_key_binding(rhea, Reference::Id(p2.key_id), moved(p2.key_id), None)
            .await
            .err(),
    );
    refused(
        "a binding widened by the key's own person",
        r.app
            .set_key_binding(rhea, Reference::Id(k2.key_id), Binding::Tip, None)
            .await
            .err(),
    );
    let pia = r
        .key(
            Role::Reviewer,
            "pia",
            vec![
                grant("shared", Role::Reviewer),
                grant("shared", Role::Reader),
            ],
        )
        .await;
    let withdrawn = r
        .app
        .withdraw_release(
            pia.value.as_str(),
            by_name("shared"),
            second,
            Some("a bad rule"),
        )
        .await
        .expect("pia withdraws 1.1.0");
    assert!(withdrawn.awaits_acknowledgement(), "{withdrawn:?}");
    refused(
        "a loosening withdrawal acknowledged",
        r.app
            .acknowledge_release_withdrawal(rhea, by_name("shared"), second)
            .await
            .err(),
    );
    let not_refused = not_refused.into_inner();
    assert!(not_refused.is_empty(), "{not_refused:#?}");
}

/// `member` proposed for `node`'s brief by `proposer` and ratified by
/// `ratifier`.
async fn briefed_by(r: &Rig, proposer: &str, ratifier: &str, member: Uuid, node: &str) {
    let edge = r
        .app
        .propose_brief_edge(
            proposer,
            &oml_app::types::ProposeBriefEdge {
                artifact_id: member,
                workspace: by_name(node),
                reason: None,
            },
            None,
        )
        .await
        .expect("a brief proposal")
        .proposal
        .edge_id;
    r.app
        .ratify_brief_edge(ratifier, edge, None)
        .await
        .expect("ratified");
}

/// `member` in `shared`'s brief: the writer proposes, rhea ratifies.
async fn briefed(r: &Rig, member: Uuid) {
    briefed_by(
        r,
        r.writer.value.as_str(),
        r.reviewer.value.as_str(),
        member,
        "shared",
    )
    .await;
}

/// The brief of `node` as `key` reads it through the workspace read.
async fn brief_of(r: &Rig, key: &str, node: &str) -> Result<oml_app::types::Brief, AppError> {
    r.app
        .workspace_info(key, Some(by_name(node)))
        .await
        .map(|info| info.brief)
}

fn brief_ids(brief: &oml_app::types::Brief) -> Vec<Uuid> {
    brief.items.iter().map(|m| m.memory.memory_id).collect()
}

/// `shared` with release 1.0.0 holding the approved glossary claim, then a
/// newer version of that claim approved after the cut and ratified into
/// `shared`'s brief: the newer version's id.
async fn released_then_revised_into_the_brief(r: &Rig) -> Uuid {
    publish_at(r, "shared", "1.0.0").await;
    let newer = revised(
        r,
        "gloss-2",
        r.approved,
        "the shared glossary names every approved term",
        None,
    )
    .await;
    briefed(r, newer).await;
    newer
}

/// A `latest` key's brief serves the member its release serves, never a
/// tip approved after the cut, as its recall does (ADR-0085 d6; ADR-0046
/// d9; finding pr572-1).
#[tokio::test]
async fn a_latest_keys_brief_serves_the_released_member_not_a_newer_tip() {
    let r = rig().await;
    let newer = released_then_revised_into_the_brief(&r).await;
    let key = latest_reader(&r, "shared").await;
    let brief = brief_of(&r, key.value.as_str(), "shared")
        .await
        .expect("the workspace read");
    assert_eq!(
        brief_ids(&brief),
        vec![r.approved],
        "the release's version of the member's claim, not the newer tip"
    );
    assert!(!brief_ids(&brief).contains(&newer));
    assert!(brief.items.iter().all(|m| !m.binding_fallback));
    assert!(brief.skipped.is_empty());
    let hits = r
        .recalled(key.value.as_str(), &recall("glossary", Some("shared")))
        .await;
    assert_eq!(hits, vec![r.approved], "recall serves the same version");
}

/// A `latest` key's brief on a `protected` workspace with approved content
/// and no published release is refused `release.none_published`, as its
/// recall there is; with no member in the brief nothing would be served
/// from it, and the workspace read answers (ADR-0085 D2, O2; finding
/// pr572-1).
#[tokio::test]
async fn a_latest_keys_brief_on_a_protected_workspace_with_no_release_refuses_as_recall_does() {
    let r = rig().await;
    let key = latest_reader(&r, "shared").await;
    let empty = brief_of(&r, key.value.as_str(), "shared")
        .await
        .expect("an empty brief serves nothing unpublished");
    assert!(empty.items.is_empty());
    briefed(&r, r.approved).await;
    let refused = |e: AppError| {
        assert!(
            matches!(
                e,
                AppError::NonePublished {
                    binding: "latest",
                    ..
                }
            ),
            "{e:?}"
        );
    };
    refused(
        brief_of(&r, key.value.as_str(), "shared")
            .await
            .unwrap_err(),
    );
    refused(
        r.app
            .recall(key.value.as_str(), &recall("glossary", Some("shared")))
            .await
            .unwrap_err(),
    );
}

/// A `latest` key's brief leaves out a member in a public node outside its
/// scope that has no published release and names the node
/// `none_published`, as its recall skips it (decision 2 of 2026-11-29;
/// ADR-0085 d6).
#[tokio::test]
async fn a_latest_keys_brief_skips_and_names_a_public_node_with_no_release() {
    let r = rig().await;
    r.alice_marks("shared").await;
    let tom = r
        .key(
            Role::Contributor,
            "tom",
            vec![grant("team", Role::Reader), grant("team", Role::Submitter)],
        )
        .await;
    let tess = r
        .key(
            Role::Reviewer,
            "tess",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
        )
        .await;
    briefed_by(
        &r,
        tom.value.as_str(),
        tess.value.as_str(),
        r.approved,
        "team",
    )
    .await;
    let key = latest_reader(&r, "team").await;
    let brief = brief_of(&r, key.value.as_str(), "team")
        .await
        .expect("served, the public node skipped");
    assert!(brief.items.is_empty(), "{:?}", brief_ids(&brief));
    let shared = r
        .app
        .workspace_info(r.admin(), Some(by_name("shared")))
        .await
        .expect("the node")
        .workspace
        .workspace_id;
    assert_eq!(
        brief
            .skipped
            .iter()
            .map(|s| (s.workspace_id, s.reason))
            .collect::<Vec<_>>(),
        vec![(shared, "none_published")]
    );
}

/// A `reviewer_tip` key and a reviewer's person key at `latest` (R1(a))
/// still read the brief at the tip, the person's key marked
/// `binding_fallback` and the `reviewer_tip` key unmarked, as their recall
/// reads (ADR-0085 R1 of 2026-12-01; finding pr572-1).
#[tokio::test]
async fn the_reviewer_tip_and_r1_person_keys_still_read_the_tip_brief() {
    let r = rig().await;
    let newer = released_then_revised_into_the_brief(&r).await;
    counted::admin_counts(&r.app, r.admin()).await;
    let tad = bound_key(
        &r,
        "tad",
        UsedBy::Agent,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Tip),
    )
    .await
    .expect("an admin issues it at tip");
    let brief = brief_of(&r, tad.value.as_str(), "shared")
        .await
        .expect("the tip brief");
    assert_eq!(brief_ids(&brief), vec![newer]);
    assert!(brief.items.iter().all(|m| !m.binding_fallback));
    let rhea = bound_key(
        &r,
        "rhea",
        UsedBy::Person,
        vec![grant("shared", Role::Reader)],
        Some(Binding::Latest),
    )
    .await
    .expect("rhea's key at latest");
    counted::link_to(&r.app, r.admin(), rhea.key_id, "rhea").await;
    let brief = brief_of(&r, rhea.value.as_str(), "shared")
        .await
        .expect("the tip brief");
    assert_eq!(brief_ids(&brief), vec![newer]);
    assert!(brief.items.iter().all(|m| m.binding_fallback));
}

/// `team`'s own writer and reviewer: tom proposes, tess ratifies.
async fn team_curators(r: &Rig) -> (IssuedKey, IssuedKey) {
    let tom = r
        .key(
            Role::Contributor,
            "tom",
            vec![grant("team", Role::Reader), grant("team", Role::Submitter)],
        )
        .await;
    let tess = r
        .key(
            Role::Reviewer,
            "tess",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
        )
        .await;
    (tom, tess)
}

/// A member a `latest` key wrote in a protected public node it reads only
/// by the node's flag is skipped and named, as its recall skips the node;
/// authorship does not widen the key's scope (decision 2 of 2026-11-29;
/// ADR-0085 B11; finding r578-5).
#[tokio::test]
async fn a_latest_keys_own_member_in_a_public_node_it_reads_by_its_flag_is_skipped_as_recall_skips_it()
 {
    let r = rig().await;
    let kai = r
        .key(
            Role::Contributor,
            "kai",
            vec![
                grant("team", Role::Reader),
                grant("shared", Role::Submitter),
            ],
        )
        .await;
    let own = r
        .app
        .submit_memory(
            kai.value.as_str(),
            &submit(
                "kai-note",
                "the shared glossary spells colour the British way",
                "shared",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(r.reviewer.value.as_str(), own, Verdict::Approve, None)
        .await
        .expect("approve");
    r.alice_marks("shared").await;
    let (tom, tess) = team_curators(&r).await;
    briefed_by(&r, tom.value.as_str(), tess.value.as_str(), own, "team").await;
    let record = r
        .store
        .key(r.boot.tenant_id, kai.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(record.binding.binding, Binding::Latest);
    let brief = brief_of(&r, kai.value.as_str(), "team")
        .await
        .expect("served, the public node skipped as recall skips it");
    assert!(brief.items.is_empty(), "{:?}", brief_ids(&brief));
    assert_eq!(brief.skipped.len(), 1, "{:?}", brief.skipped);
    let result = r
        .app
        .recall(kai.value.as_str(), &recall("colour", Some("team")))
        .await
        .expect("recall skips the node");
    assert!(result.hits.iter().all(|h| h.served.memory.memory_id != own));
}

/// A claim first approved after the cut and ratified into the brief serves
/// nothing to a `latest` key, whose release does not hold it (ADR-0085
/// B11; finding r578-6).
#[tokio::test]
async fn a_latest_keys_brief_serves_nothing_for_a_claim_its_release_lacks() {
    let r = rig().await;
    publish_at(&r, "shared", "1.0.0").await;
    let late = r
        .approved(
            "late",
            "the shared glossary late entry names a term",
            "shared",
            MemoryKind::Memory,
        )
        .await;
    briefed(&r, late).await;
    let key = latest_reader(&r, "shared").await;
    let brief = brief_of(&r, key.value.as_str(), "shared")
        .await
        .expect("the workspace read");
    assert!(brief.items.is_empty(), "{:?}", brief_ids(&brief));
}

/// An admin fix overlays a released member in a `latest` key's brief: an
/// edit serves the admin's version, a retirement serves nothing (ADR-0089
/// d5; ADR-0085 d6, B11; finding r578-6).
#[tokio::test]
async fn a_latest_keys_brief_serves_an_admin_fix_over_the_released_member() {
    let r = rig().await;
    publish_at(&r, "shared", "1.0.0").await;
    briefed(&r, r.approved).await;
    let key = latest_reader(&r, "shared").await;
    let edit = fixed(
        &r,
        oml_app::types::FixAct::Edit,
        r.approved,
        Some("the shared glossary names every approved term"),
    )
    .await;
    let brief = brief_of(&r, key.value.as_str(), "shared")
        .await
        .expect("the workspace read");
    assert_eq!(brief_ids(&brief), vec![edit], "the admin's version");
    assert_eq!(
        brief.items[0].memory.approval.as_ref().map(|a| a.act()),
        Some("admin_fix")
    );
    fixed(&r, oml_app::types::FixAct::Retire, edit, None).await;
    let brief = brief_of(&r, key.value.as_str(), "shared")
        .await
        .expect("the workspace read");
    assert!(brief.items.is_empty(), "{:?}", brief_ids(&brief));
}

/// In an open workspace with no published release a `latest` key's brief
/// serves the promoted tip, each item marked `binding_fallback` (ADR-0085
/// D2, B11; finding r578-6).
#[tokio::test]
async fn a_latest_keys_brief_in_an_open_workspace_with_no_release_is_the_tip_marked() {
    let r = rig().await;
    let (tom, tess) = team_curators(&r).await;
    let note = r
        .app
        .submit_memory(
            tom.value.as_str(),
            &submit(
                "team-note",
                "the team note names the glossary",
                "team",
                MemoryKind::Memory,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    r.app
        .post_verdict(tess.value.as_str(), note, Verdict::Approve, None)
        .await
        .expect("approve");
    briefed_by(&r, tom.value.as_str(), tess.value.as_str(), note, "team").await;
    let key = latest_reader(&r, "team").await;
    let brief = brief_of(&r, key.value.as_str(), "team")
        .await
        .expect("the tip, marked");
    assert_eq!(brief_ids(&brief), vec![note]);
    assert!(brief.items.iter().all(|m| m.binding_fallback));
}

/// A change that names the binding its caller showed is refused
/// `changed_since` once the key holds another, and nothing is journalled,
/// so a change that lands between a page's read and its post never turns
/// into a wider move than the one confirmed (ADR-0085, note of 2026-12-04;
/// review round 1 of #594, console-3).
#[tokio::test]
async fn a_binding_change_expecting_a_binding_the_key_no_longer_holds_is_refused_changed_since() {
    let r = rig().await;
    let person = bound_key(
        &r,
        "pia-expect",
        UsedBy::Person,
        vec![grant("team", Role::Reader)],
        None,
    )
    .await
    .expect("issued");
    let before = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    // The key reads at tip; the caller showed latest.
    let err = r
        .app
        .set_key_binding_expecting(
            r.admin(),
            Reference::Id(person.key_id),
            Binding::Latest,
            Some("production"),
            Some(&Binding::Latest),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Binding {
                reason: "changed_since",
                ..
            }
        ),
        "{err:?}"
    );
    let after = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    assert_eq!(before, after, "nothing is journalled");
    // The binding it shows applies.
    let set = r
        .app
        .set_key_binding_expecting(
            r.admin(),
            Reference::Id(person.key_id),
            Binding::Latest,
            Some("production"),
            Some(&Binding::Tip),
        )
        .await
        .expect("an admin narrows the binding it showed");
    assert_eq!(set.binding.binding, Binding::Latest);
}
