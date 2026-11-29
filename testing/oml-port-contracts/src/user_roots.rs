//! Who starts a memory in a user root (ADR-0044 d16, the amendment of
//! 2026-11-12): a new memory in `universe.<user>` or below it is that
//! user's keys' alone, and so is the successor of a ratified retirement
//! there, which would put the claim back in service. Any other key that
//! reads the workspace or the target is refused
//! `submission.user_root_refused`, and one that reads neither keeps
//! `access.not_found`. A successor or a retirement of a served memory
//! there is admitted as before, from its author or from a reviewer granted
//! there; reads, recall and review are what they were, and a row a tenant
//! key wrote there before the rule stays as it is. Stated over the
//! application and run identically over every store: the in-memory double
//! and PostgreSQL. Each law takes a fresh store, builds its own tenant
//! through the app's verbs and panics on violation.

use std::sync::atomic::{AtomicU64, Ordering};

use oml_app::App;
use oml_app::app::{Caller, Capacity};
use oml_app::domain::access::{Covers, Grant};
use oml_app::domain::name::{Name, NamedKind, Reference};
use oml_app::domain::web::Email;
use oml_app::domain::{EventTime, MemoryKind, MemoryStatus, Role, UsedBy};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, SeqIdGen};
use oml_app::ports::{ConnectionStore, JournalStore, WebStore};
use oml_app::types::{
    AnchorFilter, AppError, Bearer, BootstrapRequest, GrantRequest, IssueKeyRequest, IssuedKey,
    KeyRecord, RecallRequest, SubmitRequest, SupersedeRequest, Verdict, WebEmailRequest,
    WebSessionRecord,
};
use uuid::Uuid;

use crate::{ChainRig, TEST_SEED, held_memory, hold, successor_of};

/// The app every law runs.
pub type RootsApp<S> = App<S, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

static NAMES: AtomicU64 = AtomicU64::new(0);

fn fresh(prefix: &str) -> Name {
    Name::parse(&format!(
        "{prefix}-{}",
        NAMES.fetch_add(1, Ordering::Relaxed)
    ))
    .expect("a fixture name")
}

fn grant(node: Uuid, role: Role) -> GrantRequest {
    GrantRequest {
        node: node.into(),
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: false,
    }
}

/// `universe` with ada's root, `project` beneath it and the shared
/// workspace `shared`. Ada holds a writer key and a reviewer key in her
/// root. Three tenant keys: `tenant_writer` writes and reads the whole
/// tree by a subtree grant on `universe` (the key of #329),
/// `tenant_reviewer` reviews and reads it, and `stranger` writes and reads
/// `shared` alone.
pub struct RootsWorld<S: JournalStore> {
    pub app: RootsApp<S>,
    pub store: S,
    pub tenant: Uuid,
    pub admin: String,
    pub root: Uuid,
    pub project: Uuid,
    pub shared: Uuid,
    pub ada: IssuedKey,
    pub ada_reviewer: IssuedKey,
    pub tenant_writer: IssuedKey,
    pub tenant_reviewer: IssuedKey,
    pub stranger: IssuedKey,
    idem: AtomicU64,
}

impl<S: WebStore + Clone> RootsWorld<S> {
    /// [`RootsWorld::new`] with ada's sign-in entry added before any key
    /// names her root, so she signs in: an address added for a person a key
    /// names waits on that person (the operator's decision of 2026-11-20,
    /// ADR-0045 d2's note).
    pub async fn new_with_ada_entry(store: S) -> Self {
        let (app, boot) = Self::boot(&store).await;
        app.allow_web_email(
            boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: Email::parse("ada@example.com").expect("an email"),
                user: Name::parse("ada").expect("a user name"),
                admin: false,
            },
        )
        .await
        .expect("ada's entry");
        Self::built(store, app, boot).await
    }
}

impl<S: JournalStore + Clone> RootsWorld<S> {
    pub async fn new(store: S) -> Self {
        let (app, boot) = Self::boot(&store).await;
        Self::built(store, app, boot).await
    }

    async fn boot(store: &S) -> (RootsApp<S>, oml_app::types::BootstrapResult) {
        let app = App::new(
            store.clone(),
            MemSigner::new(TEST_SEED),
            FixedClock::new(),
            SeqIdGen::new(),
            MarkerScanner::default(),
        );
        let boot = app
            .bootstrap_tenant(&BootstrapRequest {
                tenant_name: fresh("roots"),
                admin_key_name: fresh("roots-admin"),
                admin_principal: "roots-admin".to_owned(),
            })
            .await
            .expect("bootstrap");
        (app, boot)
    }

    async fn built(store: S, app: RootsApp<S>, boot: oml_app::types::BootstrapResult) -> Self {
        let admin = boot.admin_key.value.clone();
        let universe = boot.root_workspace_id;
        let user = Name::parse("ada").expect("a user name");
        let ada_root = Reference::parse("ada").expect("a reference");
        let user_key = |role: Role, used_by: UsedBy, roles: &[Role]| IssueKeyRequest {
            profile: None,
            role,
            name: fresh("roots-key"),
            principal: format!("ada/{}", NAMES.fetch_add(1, Ordering::Relaxed)),
            used_by: Some(used_by),
            default_workspace: None,
            crew: None,
            grants: roles
                .iter()
                .map(|&role| GrantRequest {
                    node: ada_root.clone(),
                    role,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
                    create: false,
                })
                .collect(),
            connect_code: false,
            user: Some(user.clone()),
            guardrail_scope: None,
            expiry: None,
            requests_per_minute: None,
            person: None,
            create_workspaces: Vec::new(),
            binding: None,
        };
        let ada = app
            .issue_key(
                admin.as_str(),
                &user_key(
                    Role::Contributor,
                    UsedBy::Agent,
                    &[Role::Submitter, Role::Reader],
                ),
            )
            .await
            .expect("ada's writer key");
        let ada_reviewer = app
            .issue_key(
                admin.as_str(),
                &user_key(
                    Role::Reviewer,
                    UsedBy::Person,
                    &[Role::Reviewer, Role::Reader],
                ),
            )
            .await
            .expect("ada's reviewer key");
        let root = ada.user.as_ref().expect("a user key names its root").id;
        let project = app
            .create_workspace(
                ada.value.as_str(),
                &Name::parse("project").expect("a name"),
                None,
                None,
            )
            .await
            .expect("ada creates a workspace in her root")
            .workspace
            .workspace_id;
        let shared = app
            .create_workspace(
                admin.as_str(),
                &fresh("shared"),
                Some(universe.into()),
                None,
            )
            .await
            .expect("a shared workspace")
            .workspace
            .workspace_id;
        let tenant_writer = tenant_key(
            &app,
            &admin,
            Role::Contributor,
            vec![
                grant(universe, Role::Submitter),
                grant(universe, Role::Reader),
            ],
        )
        .await;
        let tenant_reviewer = tenant_key(
            &app,
            &admin,
            Role::Reviewer,
            vec![
                grant(universe, Role::Reviewer),
                grant(universe, Role::Reader),
            ],
        )
        .await;
        let stranger = tenant_key(
            &app,
            &admin,
            Role::Contributor,
            vec![grant(shared, Role::Submitter), grant(shared, Role::Reader)],
        )
        .await;
        RootsWorld {
            app,
            store,
            tenant: boot.tenant_id,
            admin,
            root,
            project,
            shared,
            ada,
            ada_reviewer,
            tenant_writer,
            tenant_reviewer,
            stranger,
            idem: AtomicU64::new(0),
        }
    }

    /// A tenant key under `role` with `grants`.
    pub async fn tenant_key(&self, role: Role, grants: Vec<GrantRequest>) -> IssuedKey {
        tenant_key(&self.app, &self.admin, role, grants).await
    }

    fn next_idem(&self) -> String {
        format!("roots-{}", self.idem.fetch_add(1, Ordering::Relaxed))
    }

    /// `key` submits a new memory on `workspace`, its `claim_key` derived.
    pub async fn submit(
        &self,
        key: &IssuedKey,
        workspace: impl Into<Reference>,
        body: &str,
    ) -> Result<Uuid, AppError> {
        self.submit_claim(key, workspace, None, body).await
    }

    /// `key` submits a new memory on `workspace` under `claim_key`.
    pub async fn submit_claim(
        &self,
        key: &IssuedKey,
        workspace: impl Into<Reference>,
        claim_key: Option<&str>,
        body: &str,
    ) -> Result<Uuid, AppError> {
        self.submit_as(key.value.as_str(), workspace, claim_key, body)
            .await
    }

    /// [`Self::submit_claim`] as any caller: a bearer key's value, or a
    /// session key a person's request resolved.
    pub async fn submit_as<'a>(
        &self,
        bearer: impl Into<Bearer<'a>>,
        workspace: impl Into<Reference>,
        claim_key: Option<&str>,
        body: &str,
    ) -> Result<Uuid, AppError> {
        self.app
            .submit_memory(
                bearer,
                &SubmitRequest {
                    origin: None,
                    on_similar: Default::default(),
                    valid_from: None,
                    valid_until: None,
                    anchor: None,
                    idempotency_key: self.next_idem(),
                    claim_key: claim_key.map(ToOwned::to_owned),
                    verb: None,
                    kind: MemoryKind::Memory,
                    body: body.to_owned(),
                    workspace: Some(workspace.into()),
                    derives_from: Vec::new(),
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    format: None,
                    title: None,
                },
            )
            .await
            .map(|outcome| outcome.receipt.memory_id)
    }

    /// `key` proposes a successor of `target`, whose latest version is
    /// `expected`; with `retirement`, the claim's retirement.
    pub async fn supersede(
        &self,
        key: &IssuedKey,
        target: Uuid,
        expected: u32,
        retirement: bool,
    ) -> Result<Uuid, AppError> {
        self.supersede_as(key.value.as_str(), target, expected, retirement)
            .await
    }

    /// [`Self::supersede`] as any caller: a bearer key's value, or a
    /// session key a person's request resolved.
    pub async fn supersede_as<'a>(
        &self,
        bearer: impl Into<Bearer<'a>>,
        target: Uuid,
        expected: u32,
        retirement: bool,
    ) -> Result<Uuid, AppError> {
        self.app
            .supersede(
                bearer,
                &SupersedeRequest {
                    idempotency_key: self.next_idem(),
                    on_similar: Default::default(),
                    target_id: target,
                    body: if retirement {
                        "no longer true".to_owned()
                    } else {
                        "the same fact, said again".to_owned()
                    },
                    kind: None,
                    retirement,
                    derives_from: Vec::new(),
                    reason: None,
                    workspace: None,
                    refuse_vocabulary_target: false,
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    valid_from: None,
                    valid_until: None,
                    anchor: None,
                    format: None,
                    title: None,
                    origin: None,
                    expected_version: expected,
                },
            )
            .await
            .map(|outcome| outcome.receipt.memory_id)
    }

    /// `reviewer` approves `id`; the state the verdict left it in.
    pub async fn approve(&self, reviewer: &IssuedKey, id: Uuid) -> MemoryStatus {
        self.app
            .post_verdict(reviewer.value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve")
            .state
    }

    /// A memory ada wrote on `workspace` and her reviewer key approved.
    pub async fn adas_promoted(&self, workspace: Uuid, body: &str) -> Uuid {
        let id = self.submit(&self.ada, workspace, body).await.expect("held");
        assert_eq!(
            self.approve(&self.ada_reviewer, id).await,
            MemoryStatus::Promoted
        );
        id
    }

    /// A key of bo, another person, under `role`, holding `roles` on ada's
    /// root: what an admin's review designation gives a person's review key
    /// there (ADR-0045 d10). Issuance refuses a user key a grant outside
    /// its root (ADR-0044 d3), so the key is issued in bo's root and the
    /// store takes the grants on ada's as the designation's `grant.issued`
    /// folds them.
    pub async fn bos_key_granted_on_adas_root(&self, role: Role, roles: &[Role]) -> IssuedKey {
        let n = NAMES.fetch_add(1, Ordering::Relaxed);
        let bo = Reference::parse("bo").expect("a reference");
        let key = self
            .app
            .issue_key(
                self.admin.as_str(),
                &IssueKeyRequest {
                    profile: None,
                    role,
                    name: fresh("roots-key"),
                    principal: format!("bo/{n}"),
                    used_by: Some(if role == Role::Reviewer {
                        UsedBy::Person
                    } else {
                        UsedBy::Agent
                    }),
                    default_workspace: None,
                    crew: None,
                    // A contributor carries a submitter and a reader grant
                    // (ADR-0093 d2); every other role its own.
                    grants: match role {
                        Role::Contributor => vec![Role::Submitter, Role::Reader],
                        other => vec![other],
                    }
                    .into_iter()
                    .map(|role| GrantRequest {
                        node: bo.clone(),
                        role,
                        deny: Vec::new(),
                        covers: Covers::Subtree,
                        create: false,
                    })
                    .collect(),
                    connect_code: false,
                    user: Some(Name::parse("bo").expect("a user name")),
                    guardrail_scope: None,
                    expiry: None,
                    requests_per_minute: None,
                    person: None,
                    create_workspaces: Vec::new(),
                    binding: None,
                },
            )
            .await
            .expect("bo's key");
        let mut rig = ChainRig::new(0);
        rig.tenant_id = self.tenant;
        let mut rig = rig.lane(330 + n);
        rig.follow(&self.store).await;
        for (i, &role) in roles.iter().enumerate() {
            rig.issue_grant(
                &self.store,
                key.key_id,
                Grant {
                    grant_id: Uuid::from_u128(0x0329_1000 + u128::from(n) * 16 + i as u128),
                    node: self.root,
                    role,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
                    create: false,
                },
            )
            .await
            .expect("the store folds the grant");
        }
        key
    }

    /// Ada's `memories` meter: the live chains her keys started (ADR-0071
    /// d2).
    pub async fn adas_memories(&self) -> u64 {
        let at = EventTime::parse("2026-10-29T12:30:00.000000Z").expect("a time");
        self.store
            .user_usage(self.tenant, self.root, &at)
            .await
            .expect("usage")
            .memories
    }

    /// The tenant chain's head seq: what a refusal that journals nothing
    /// leaves where it was.
    pub async fn head(&self) -> u64 {
        self.store
            .chain_head(self.tenant)
            .await
            .expect("head")
            .expect("the tenant has a chain")
            .seq
    }

    /// The ids `key`'s recall of `query` at `workspace` served as hits.
    pub async fn hits(&self, key: &IssuedKey, workspace: Uuid, query: &str) -> Vec<Uuid> {
        self.app
            .recall(
                key.value.as_str(),
                &RecallRequest {
                    query: query.to_owned(),
                    k: 10,
                    workspace: Some(workspace.into()),
                    kinds: Vec::new(),
                    include_text: true,
                    include_unreviewed: Some(false),
                    max_tokens: None,
                    search: None,
                    match_mode: oml_app::search::MatchMode::Any,
                    timings: false,
                    include_expired: false,
                    now: None,
                    anchor: AnchorFilter::default(),
                    sources: None,
                    as_of: None,
                },
            )
            .await
            .expect("recall")
            .hits
            .iter()
            .map(|h| h.served.memory.memory_id)
            .collect()
    }
}

impl<S: WebStore + ConnectionStore + Clone> RootsWorld<S> {
    /// `user` on the web allowlist and signed in once: the session keys the
    /// first sign-in ensures, `<user>-web`, `<user>-review` and, for an
    /// admin, `<user>-admin` (ADR-0045 d6), and a live session of theirs.
    pub async fn signed_in(&self, user: &str, admin: bool) -> WebSessionRecord {
        let (entry, _) = self
            .app
            .allow_web_email(
                self.admin.as_str(),
                &WebEmailRequest {
                    email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                    user: Name::parse(user).expect("a user name"),
                    admin,
                },
            )
            .await
            .expect("the entry is added");
        self.app
            .web_ensure_keys(&entry)
            .await
            .expect("the session keys");
        let token = self
            .app
            .web_session_open(&entry, 3600, None)
            .await
            .expect("the session opens")
            .token;
        self.app
            .web_session(&token)
            .await
            .expect("a read")
            .expect("a live session")
    }

    /// The session key of `capacity` serving the session's person, as a
    /// request of theirs resolves it: its grants are read now.
    pub async fn session_key(&self, session: &WebSessionRecord, capacity: Capacity) -> Caller {
        self.app
            .web_caller(session, capacity)
            .await
            .expect("the person's session key")
    }

    /// The session's person proposes a successor of `target` as their
    /// `<user>-review`, the key the review and admin pages act as.
    pub async fn review_key_supersedes(
        &self,
        session: &WebSessionRecord,
        target: Uuid,
        expected: u32,
        retirement: bool,
    ) -> Result<Uuid, AppError> {
        let review = self.session_key(session, Capacity::Review).await;
        self.supersede_as(Bearer::Session(&review), target, expected, retirement)
            .await
    }

    /// The stored key `name` names.
    pub async fn key_named(&self, name: &str) -> KeyRecord {
        let name = Name::parse(name).expect("a key name");
        let id = self
            .store
            .resolve_name(self.tenant, NamedKind::Key, &name)
            .await
            .expect("a lookup")
            .unwrap_or_else(|| panic!("no key {}", name.as_str()));
        self.store
            .key(self.tenant, id)
            .await
            .expect("a read")
            .expect("the key")
    }
}

async fn tenant_key<S: JournalStore + Clone>(
    app: &RootsApp<S>,
    admin: &str,
    role: Role,
    grants: Vec<GrantRequest>,
) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            profile: None,
            role,
            name: fresh("roots-key"),
            principal: format!("crew/{}", NAMES.fetch_add(1, Ordering::Relaxed)),
            used_by: Some(if role == Role::Reviewer {
                UsedBy::Person
            } else {
                UsedBy::Agent
            }),
            default_workspace: None,
            crew: None,
            grants,
            connect_code: false,
            user: None,
            guardrail_scope: None,
            expiry: None,
            requests_per_minute: None,
            person: None,
            create_workspaces: Vec::new(),
            binding: None,
        },
    )
    .await
    .expect("issue a tenant key")
}

fn refused(result: Result<Uuid, AppError>, what: &str) {
    match result {
        Err(AppError::UserRootRefused) => {}
        other => panic!("{what}: expected submission.user_root_refused, got {other:?}"),
    }
}

fn not_found(result: Result<Uuid, AppError>, what: &str) {
    match result {
        Err(AppError::NotFound) => {}
        other => panic!("{what}: expected access.not_found, got {other:?}"),
    }
}

/// A tenant writer key that holds a subtree grant on `universe` writes a
/// new memory in a shared workspace and is refused one in a user's root and
/// in a workspace beneath it, with a `claim_key` of its own, with none, and
/// under a `claim_key` the user's rejected write released; so is a tenant
/// key that only reads the root, in place of `access.grant_refused`, and a
/// key of another person holding writer there. Nothing is journalled and
/// the user's `memories` does not move.
pub async fn a_key_that_is_not_the_users_starts_no_memory_in_a_users_root_or_below_it<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    w.submit(&w.tenant_writer, w.shared, "a shared fact")
        .await
        .expect("a tenant key writes in a shared workspace");
    let reads_only = w
        .tenant_key(
            Role::Contributor,
            vec![
                grant(w.root, Role::Reader),
                grant(w.shared, Role::Submitter),
            ],
        )
        .await;
    let bos_writer = w
        .bos_key_granted_on_adas_root(Role::Contributor, &[Role::Submitter, Role::Reader])
        .await;
    // A claim_key every version of which was rejected is released
    // (ADR-0025 d18): the next claim under it is a version 1 again.
    let released = w
        .submit_claim(&w.ada, w.root, Some("released"), "a first try")
        .await
        .expect("held");
    w.app
        .post_verdict(
            w.ada_reviewer.value.as_str(),
            released,
            Verdict::Reject,
            Some("not so"),
        )
        .await
        .expect("rejected");
    let (head, memories) = (w.head().await, w.adas_memories().await);
    refused(
        w.submit(&w.tenant_writer, w.root, "a fact for ada").await,
        "the root, by a subtree writer grant on universe",
    );
    refused(
        w.submit(&w.tenant_writer, w.project, "a fact for ada")
            .await,
        "a workspace beneath the root",
    );
    refused(
        w.submit(
            &w.tenant_writer,
            Reference::parse("ada.project").expect("a qualified name"),
            "a fact for ada",
        )
        .await,
        "a workspace beneath the root, by its qualified name",
    );
    refused(
        w.submit_claim(&w.tenant_writer, w.root, Some("named"), "a fact for ada")
            .await,
        "a new memory under a claim_key of the key's choosing",
    );
    refused(
        w.submit_claim(&w.tenant_writer, w.root, Some("released"), "a second try")
            .await,
        "a new memory under a claim_key ada's rejected write released",
    );
    refused(
        w.submit(&reads_only, w.project, "a fact for ada").await,
        "a key that reads the root and holds no writer grant in it",
    );
    refused(
        w.submit(&bos_writer, w.project, "a fact for ada").await,
        "another person's key holding writer in the root",
    );
    assert_eq!(w.head().await, head, "a refused write journals nothing");
    assert_eq!(w.adas_memories().await, memories);
}

/// A key that reads nothing of a user's root is answered for a write there
/// exactly as for a workspace that does not exist, by id and by qualified
/// name, and for a successor of a row there, a ratified retirement
/// included, as for a row that does not exist: the refusal confirms no
/// root.
pub async fn a_key_that_reads_nothing_of_a_users_root_is_told_not_found_as_for_no_workspace<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let row = w.adas_promoted(w.project, "the relay closes at noon").await;
    let retired = w.adas_promoted(w.project, "the pump runs at night").await;
    let retirement = w
        .supersede(&w.ada, retired, 1, true)
        .await
        .expect("ada retires her claim");
    assert_eq!(
        w.approve(&w.ada_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    let head = w.head().await;
    not_found(w.submit(&w.stranger, w.root, "x").await, "the root by id");
    not_found(
        w.submit(&w.stranger, Uuid::from_u128(0x0329_dead), "x")
            .await,
        "an id no workspace holds",
    );
    not_found(
        w.submit(
            &w.stranger,
            Reference::parse("ada.project").expect("a qualified name"),
            "x",
        )
        .await,
        "a workspace in the root by qualified name",
    );
    not_found(
        w.submit(
            &w.stranger,
            Reference::parse("nobody.project").expect("a qualified name"),
            "x",
        )
        .await,
        "a qualified name under no user",
    );
    not_found(
        w.supersede(&w.stranger, row, 1, false).await,
        "a successor of a row in the root",
    );
    not_found(
        w.supersede(&w.stranger, retirement, 2, false).await,
        "a successor of a ratified retirement in the root",
    );
    not_found(
        w.supersede(&w.stranger, Uuid::from_u128(0x0329_beef), 1, false)
            .await,
        "a successor of a row that does not exist",
    );
    assert_eq!(w.head().await, head);
}

/// The user's own keys write as before: a new memory in the root and
/// beneath it, a successor of their own row, its retirement, and a
/// successor of that retirement once it is ratified, which puts the claim
/// back in service and on the user's `memories`.
pub async fn a_users_own_keys_still_write_supersede_retire_and_put_a_retired_claim_back<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let in_root = w.adas_promoted(w.root, "the relay closes at noon").await;
    w.adas_promoted(w.project, "the pump runs at night").await;
    assert_eq!(w.adas_memories().await, 2);
    let successor = w
        .supersede(&w.ada, in_root, 1, false)
        .await
        .expect("ada supersedes her own row");
    assert_eq!(
        w.approve(&w.ada_reviewer, successor).await,
        MemoryStatus::Promoted
    );
    let retirement = w
        .supersede(&w.ada, successor, 2, true)
        .await
        .expect("ada proposes the retirement");
    assert_eq!(
        w.approve(&w.ada_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 1, "a retired claim is not counted");
    let back = w
        .supersede(&w.ada, retirement, 3, false)
        .await
        .expect("ada's own key proposes a successor of her ratified retirement");
    assert_eq!(
        w.approve(&w.ada_reviewer, back).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 2, "the claim is back in service");
    // Ada's reviewer key edits by proposal in her root, as any reviewer
    // there does.
    let edit = w
        .supersede(&w.ada_reviewer, back, 4, false)
        .await
        .expect("ada's reviewer key edits by proposal");
    let held = w
        .app
        .get_memory(w.ada_reviewer.value.as_str(), edit)
        .await
        .expect("its author reads the held successor");
    assert_eq!(held.memory.status, MemoryStatus::Held);
}

/// A reviewer granted in a user's root, a tenant key or another person's,
/// proposes a successor and a retirement of a served memory there, as it
/// did before the rule, and each is held and ratified like any write. A
/// successor moves no meter and a ratified retirement takes the claim off
/// the user's `memories`. A tenant writer that reads a row there and did
/// not write it keeps `access.author_only`.
pub async fn a_reviewer_granted_in_a_users_root_proposes_a_successor_and_a_retirement_there<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let bos_reviewer = w
        .bos_key_granted_on_adas_root(Role::Reviewer, &[Role::Reviewer, Role::Reader])
        .await;
    let mut rows = Vec::new();
    for body in [
        "the relay closes at noon",
        "the pump runs at night",
        "the valve is green",
        "the gauge reads low in winter",
    ] {
        rows.push(w.adas_promoted(w.project, body).await);
    }
    assert_eq!(w.adas_memories().await, 4);
    for (reviewer, edited, retired, who) in [
        (&w.tenant_reviewer, rows[0], rows[1], "a tenant reviewer"),
        (&bos_reviewer, rows[2], rows[3], "another person's reviewer"),
    ] {
        let successor = w
            .supersede(reviewer, edited, 1, false)
            .await
            .unwrap_or_else(|e| panic!("{who} edits by proposal: {e:?}"));
        assert_eq!(
            w.approve(&w.ada_reviewer, successor).await,
            MemoryStatus::Promoted,
            "{who}'s successor is ratified like any write"
        );
        let retirement = w
            .supersede(reviewer, retired, 1, true)
            .await
            .unwrap_or_else(|e| panic!("{who} proposes a retirement: {e:?}"));
        assert_eq!(
            w.approve(&w.ada_reviewer, retirement).await,
            MemoryStatus::Promoted,
            "{who}'s retirement is ratified like any write"
        );
    }
    assert_eq!(
        w.adas_memories().await,
        2,
        "the two edited claims stay ada's and the two retired ones are not counted"
    );
    match w.supersede(&w.tenant_writer, rows[0], 2, false).await {
        Err(AppError::AuthorOnly) => {}
        other => panic!("a writer supersedes its own rows only, got {other:?}"),
    }
}

/// A successor of a ratified retirement in a user's root would put the
/// claim back in service and on the user's `memories`, so it is that
/// user's keys' alone: a tenant reviewer and another person's reviewer,
/// each granted there, are refused `submission.user_root_refused`, nothing
/// is journalled and the meter stays. The user's own key proposes it as
/// before, and a granted reviewer's verdict still ratifies it.
pub async fn a_successor_of_a_ratified_retirement_in_a_users_root_is_the_users_keys_alone<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let bos_reviewer = w
        .bos_key_granted_on_adas_root(Role::Reviewer, &[Role::Reviewer, Role::Reader])
        .await;
    let row = w.adas_promoted(w.project, "the relay closes at noon").await;
    let retirement = w
        .supersede(&w.tenant_reviewer, row, 1, true)
        .await
        .expect("a tenant reviewer proposes the retirement");
    assert_eq!(
        w.approve(&w.ada_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 0);
    let head = w.head().await;
    for (reviewer, who) in [
        (&w.tenant_reviewer, "a tenant reviewer"),
        (&bos_reviewer, "another person's reviewer"),
    ] {
        refused(
            w.supersede(reviewer, retirement, 2, false).await,
            &format!("{who}'s successor of the ratified retirement"),
        );
        refused(
            w.supersede(reviewer, retirement, 2, true).await,
            &format!("{who}'s retirement of the ratified retirement"),
        );
    }
    assert_eq!(w.head().await, head, "a refused write journals nothing");
    assert_eq!(w.adas_memories().await, 0);
    let back = w
        .supersede(&w.ada_reviewer, retirement, 2, false)
        .await
        .expect("ada's own key proposes the successor of the retirement");
    assert_eq!(
        w.approve(&bos_reviewer, back).await,
        MemoryStatus::Promoted,
        "a granted reviewer's verdict ratifies what ada's key proposed"
    );
    assert_eq!(w.adas_memories().await, 1);
}

/// A successor proposed while a retirement of the same memory is still
/// held never puts the claim back: both replace the served tip, the
/// retirement's ratification takes the tip, and the successor's approval
/// is then `submission.tip_conflict`, journals nothing and leaves it held.
/// A successor of the retirement itself is the only way back, and that is
/// the user's keys' alone.
pub async fn a_successor_proposed_while_a_retirement_is_held_is_never_ratified_after_it<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let bos_reviewer = w
        .bos_key_granted_on_adas_root(Role::Reviewer, &[Role::Reviewer, Role::Reader])
        .await;
    let row = w.adas_promoted(w.project, "the relay closes at noon").await;
    let retirement = w
        .supersede(&w.tenant_reviewer, row, 1, true)
        .await
        .expect("a held retirement");
    let rival = w
        .supersede(&bos_reviewer, row, 1, false)
        .await
        .expect("a successor of the served tip, proposed while the retirement is held");
    assert_eq!(
        w.approve(&w.ada_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 0);
    let head = w.head().await;
    match w
        .app
        .post_verdict(w.ada_reviewer.value.as_str(), rival, Verdict::Approve, None)
        .await
    {
        Err(AppError::TipConflict { .. }) => {}
        other => panic!("the rival's target lost the tip, got {other:?}"),
    }
    assert_eq!(w.head().await, head);
    assert_eq!(w.adas_memories().await, 0, "the claim stays retired");
    let held = w
        .app
        .get_memory(bos_reviewer.value.as_str(), rival)
        .await
        .expect("its author reads the rival");
    assert_eq!(held.memory.status, MemoryStatus::Held);
}

/// Reading, recall and review in a user's root are what they were for a
/// tenant key: it gets and recalls ada's promoted memory under its reader
/// grant, and a tenant reviewer's verdict promotes ada's held memory.
pub async fn a_tenant_key_reads_recalls_and_reviews_in_a_users_root_as_before<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let row = w.adas_promoted(w.project, "the relay closes at noon").await;
    let read = w
        .app
        .get_memory(w.tenant_writer.value.as_str(), row)
        .await
        .expect("a tenant key with reader on the root reads its promoted row");
    assert_eq!(read.memory.memory_id, row);
    assert_eq!(
        w.hits(&w.tenant_writer, w.root, "relay noon").await,
        vec![row]
    );
    let held = w
        .submit(&w.ada, w.project, "the pump runs at night")
        .await
        .expect("held");
    assert_eq!(
        w.approve(&w.tenant_reviewer, held).await,
        MemoryStatus::Promoted,
        "a tenant reviewer's verdict in a user's root counts as it did"
    );
    let rejected = w
        .submit(&w.ada, w.project, "the valve is green")
        .await
        .expect("held");
    let outcome = w
        .app
        .post_verdict(
            w.tenant_reviewer.value.as_str(),
            rejected,
            Verdict::Reject,
            Some("not so"),
        )
        .await
        .expect("a tenant reviewer rejects in a user's root");
    assert_eq!(outcome.state, MemoryStatus::Rejected);
}

/// A memory a tenant key wrote in a user's root before the rule is kept as
/// it is: its author still reads it, ada's reviewer key still judges it,
/// every reader of the root is served it once it is promoted, and nothing
/// demotes or removes it. Its author still proposes its successor, as a
/// writer does of its own row, and starts no new memory beside it.
pub async fn a_memory_a_tenant_key_wrote_in_a_users_root_before_the_rule_stays_served_and_its_author_still_revises_it<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    // The row as a build before the rule journalled it: held, authored by
    // the tenant key, in ada's root. The application no longer writes one,
    // so the store takes it directly.
    let earlier = Uuid::from_u128(0x0329_0001);
    let mut rig = ChainRig::new(0);
    rig.tenant_id = w.tenant;
    let mut rig = rig.lane(329);
    rig.follow(&w.store).await;
    hold(
        &mut rig,
        &w.store,
        held_memory(
            w.tenant,
            w.project,
            earlier,
            &w.tenant_writer.principal,
            w.tenant_writer.key_id,
            "the gauge reads low in winter",
        ),
    )
    .await
    .expect("the store holds the earlier row");
    let own = w
        .app
        .get_memory(w.tenant_writer.value.as_str(), earlier)
        .await
        .expect("its author reads its own held row");
    assert_eq!(own.memory.status, MemoryStatus::Held);
    let verdict = w
        .app
        .post_verdict(
            w.ada_reviewer.value.as_str(),
            earlier,
            Verdict::Approve,
            None,
        )
        .await
        .expect("review of a row a tenant key wrote there is unchanged");
    assert_eq!(verdict.state, MemoryStatus::Promoted);
    assert!(
        !verdict.same_user,
        "its author names no person, as ADR-0046 d2 marks it"
    );
    assert_eq!(
        w.hits(&w.ada, w.project, "gauge winter").await,
        vec![earlier]
    );
    let kept = w
        .app
        .get_memory(w.ada.value.as_str(), earlier)
        .await
        .expect("ada reads it");
    assert_eq!(kept.memory.status, MemoryStatus::Promoted);
    assert!(kept.memory.is_tip);
    assert_eq!(kept.memory.author_key_id, w.tenant_writer.key_id);
    let successor = w
        .supersede(&w.tenant_writer, earlier, 1, false)
        .await
        .expect("the author's successor of its own earlier row");
    assert_eq!(
        w.approve(&w.ada_reviewer, successor).await,
        MemoryStatus::Promoted
    );
    refused(
        w.submit(
            &w.tenant_writer,
            w.project,
            "the gauge reads high in summer",
        )
        .await,
        "a new memory beside it",
    );
    assert_eq!(
        w.adas_memories().await,
        0,
        "a chain a tenant key started is no account's (ADR-0071 d3)"
    );
}

/// A held successor of a ratified retirement that a key not the user's
/// proposed in a user's root before the rule is kept as it is (ADR-0044
/// d16, "Nothing already written is touched"). The rule is checked at the
/// proposal and never at the ratification, so the user's reviewer key
/// still ratifies it, and the claim is back in service and on the user's
/// `memories`, under no ceiling, as any ratification is (#340). The same
/// key proposes no such successor now.
pub async fn a_held_put_back_another_key_proposed_before_the_rule_is_still_ratified_after_it<
    S: JournalStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let row = w.adas_promoted(w.project, "the relay closes at noon").await;
    let retirement = w
        .supersede(&w.tenant_reviewer, row, 1, true)
        .await
        .expect("a tenant reviewer proposes the retirement");
    assert_eq!(
        w.approve(&w.ada_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 0);
    // The put-back as a build before the rule journalled it: held,
    // authored by the tenant reviewer, replacing the ratified retirement.
    // The application no longer writes one, so the store takes it directly.
    let retired = w
        .store
        .memory(w.tenant, retirement)
        .await
        .expect("a read")
        .expect("the retirement");
    let earlier = Uuid::from_u128(0x0329_0002);
    let author = &w.tenant_reviewer;
    let mut lineage_principals = retired.lineage_principals.clone();
    lineage_principals.push(author.principal.clone());
    let mut lineage_key_ids = retired.lineage_key_ids.clone();
    lineage_key_ids.push(author.key_id);
    let mut rig = ChainRig::new(0);
    rig.tenant_id = w.tenant;
    let mut rig = rig.lane(340);
    rig.follow(&w.store).await;
    hold(
        &mut rig,
        &w.store,
        oml_app::types::MemoryRecord {
            status: MemoryStatus::Held,
            is_tip: false,
            promoted_at: None,
            approval: None,
            author_principal: author.principal.clone(),
            author_key_id: author.key_id,
            lineage_principals,
            lineage_key_ids,
            ..successor_of(&retired, earlier, "the relay closes at noon again", false)
        },
    )
    .await
    .expect("the store holds the earlier put-back");
    let head = w.head().await;
    refused(
        w.supersede(author, retirement, 2, false).await,
        "the same key's put-back, proposed now",
    );
    assert_eq!(w.head().await, head);
    assert_eq!(
        w.approve(&w.ada_reviewer, earlier).await,
        MemoryStatus::Promoted,
        "a put-back held before the rule is ratified after it"
    );
    assert_eq!(w.adas_memories().await, 1, "the claim is back in service");
}

/// A person's session review key is that person's key (ADR-0044 d16;
/// ADR-0045 d6). `<user>-review`, as the first sign-in issues it, names its
/// person by its session user and carries no user root. In that person's
/// own root it proposes a retirement and, once another key ratifies it,
/// the successor that puts the claim back in service and on the person's
/// `memories`. The same kind of key, designated for review on another
/// person's root by an admin, still proposes an ordinary successor and a
/// retirement there, and is refused the put-back as a tenant key is: a
/// session key of one person is never read as another's. A root its
/// person was not designated on stays `access.not_found` to it.
pub async fn a_persons_session_review_key_puts_a_retired_claim_back_in_its_own_root_and_in_no_other_persons<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new_with_ada_entry(store).await;
    let ada = w.signed_in("ada", false).await;
    let bo = w.signed_in("bo", true).await;
    for (key, person) in [("ada-review", "ada"), ("bo-review", "bo")] {
        let stored = w.key_named(key).await;
        assert_eq!(stored.user, None, "{key} carries no user root");
        assert_eq!(
            stored.session_user.as_ref().map(Name::as_str),
            Some(person),
            "{key} names its person by its session user"
        );
    }
    // Bo, an admin, designates himself for review on ada's root: his
    // review key gains reviewer and reader there (ADR-0045 d10).
    let bo_admin = w.session_key(&bo, Capacity::Admin).await;
    w.app
        .grant_review_capacity(
            &bo_admin,
            &Name::parse("bo").expect("a name"),
            w.root.into(),
        )
        .await
        .expect("the designation");
    let mut rows = Vec::new();
    for body in [
        "the relay closes at noon",
        "the pump runs at night",
        "the valve is green",
    ] {
        rows.push(w.adas_promoted(w.project, body).await);
    }
    assert_eq!(w.adas_memories().await, 3);

    // Ada's own review key retires her claim, and a tenant reviewer
    // ratifies the retirement.
    let retirement = w
        .review_key_supersedes(&ada, rows[0], 1, true)
        .await
        .expect("ada's review key proposes a retirement in her root");
    assert_eq!(
        w.approve(&w.tenant_reviewer, retirement).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 2);

    // Neither bo's review key nor a tenant reviewer puts it back.
    let head = w.head().await;
    for retire_again in [false, true] {
        refused(
            w.review_key_supersedes(&bo, retirement, 2, retire_again)
                .await,
            "another person's session review key, designated on the root",
        );
        refused(
            w.supersede(&w.tenant_reviewer, retirement, 2, retire_again)
                .await,
            "a tenant reviewer, which names no person",
        );
    }
    assert_eq!(w.head().await, head, "a refused write journals nothing");
    assert_eq!(w.adas_memories().await, 2);
    // Bo's review key still edits by proposal and proposes a retirement
    // of a served memory there.
    w.review_key_supersedes(&bo, rows[1], 1, false)
        .await
        .expect("a designated reviewer's ordinary successor");
    w.review_key_supersedes(&bo, rows[2], 1, true)
        .await
        .expect("a designated reviewer's retirement proposal");

    // Ada's own review key puts her claim back.
    let back = w
        .review_key_supersedes(&ada, retirement, 2, false)
        .await
        .expect("ada's review key proposes the successor of the ratified retirement");
    assert_eq!(
        w.approve(&w.tenant_reviewer, back).await,
        MemoryStatus::Promoted
    );
    assert_eq!(w.adas_memories().await, 3, "the claim is back in service");

    // Bo's root, where ada was designated for nothing: her review key
    // reads no row of it, a ratified retirement included.
    let bo_web = w.session_key(&bo, Capacity::Web).await;
    let bos = w
        .submit_as(
            Bearer::Session(&bo_web),
            Reference::parse("bo").expect("a reference"),
            None,
            "the gauge reads low in winter",
        )
        .await
        .expect("bo's web key starts a memory in his own root");
    assert_eq!(
        w.approve(&w.tenant_reviewer, bos).await,
        MemoryStatus::Promoted
    );
    let bos_retirement = w
        .review_key_supersedes(&bo, bos, 1, true)
        .await
        .expect("bo's review key retires his own claim");
    assert_eq!(
        w.approve(&w.tenant_reviewer, bos_retirement).await,
        MemoryStatus::Promoted
    );
    not_found(
        w.review_key_supersedes(&ada, bos_retirement, 2, false)
            .await,
        "a root the key's person was not designated on",
    );
}

/// Every law of who starts a memory in a user root.
pub async fn run_user_root_write_suite<S, F, Fut>(make: F)
where
    S: WebStore + ConnectionStore + Clone,
    F: Fn() -> Fut,
    Fut: core::future::Future<Output = S>,
{
    a_key_that_is_not_the_users_starts_no_memory_in_a_users_root_or_below_it(make().await).await;
    a_key_that_reads_nothing_of_a_users_root_is_told_not_found_as_for_no_workspace(make().await)
        .await;
    a_users_own_keys_still_write_supersede_retire_and_put_a_retired_claim_back(make().await).await;
    a_reviewer_granted_in_a_users_root_proposes_a_successor_and_a_retirement_there(make().await)
        .await;
    a_successor_of_a_ratified_retirement_in_a_users_root_is_the_users_keys_alone(make().await)
        .await;
    a_successor_proposed_while_a_retirement_is_held_is_never_ratified_after_it(make().await).await;
    a_tenant_key_reads_recalls_and_reviews_in_a_users_root_as_before(make().await).await;
    a_memory_a_tenant_key_wrote_in_a_users_root_before_the_rule_stays_served_and_its_author_still_revises_it(
        make().await,
    )
    .await;
    a_persons_session_review_key_puts_a_retired_claim_back_in_its_own_root_and_in_no_other_persons(
        make().await,
    )
    .await;
    a_held_put_back_another_key_proposed_before_the_rule_is_still_ratified_after_it(make().await)
        .await;
    a_pending_email_signs_in_to_nothing_until_its_person_accepts_it(make().await).await;
    the_last_admin_entry_is_refused_a_change_that_leaves_it_pending(make().await).await;
    an_accept_whose_admin_flag_the_entry_no_longer_carries_commits_nothing(make().await).await;
    a_removed_admins_open_removal_is_found_by_the_addresss_digest_before_any_tenant(make().await)
        .await;
}

/// On either store, before any tenant is known: the open `remove_admin`
/// act whose target names an address's digest is found by that digest
/// alone, with its tenant and the entry as it stood, and a contested one
/// is not (ADR-0097 d8, the operator's decision of 2026-11-27; migration
/// 0073's lookup policy).
pub async fn a_removed_admins_open_removal_is_found_by_the_addresss_digest_before_any_tenant<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    w.signed_in("ann", true).await;
    w.signed_in("bob", true).await;
    let address = Email::parse("bob@example.com").expect("an email");
    let digest = address.digest();
    assert!(
        w.store
            .removed_admin_act(&digest)
            .await
            .expect("a lookup")
            .is_none()
    );
    w.app
        .remove_web_email_with_reason(w.admin.as_str(), &address, true, Some("bob left"))
        .await
        .expect("bob's entry is removed");
    let (tenant, act) = w
        .store
        .removed_admin_act(&digest)
        .await
        .expect("a lookup")
        .expect("the open removal");
    assert_eq!(tenant, w.tenant);
    assert_eq!(act.act.as_str(), "remove_admin");
    assert_eq!(act.effect["before"]["user"], "bob");
    w.app
        .contest_admin_act_as(tenant, &Name::parse("bob").expect("a name"), act.act_id)
        .await
        .expect("bob contests");
    assert!(
        w.store
            .removed_admin_act(&digest)
            .await
            .expect("a lookup")
            .is_none(),
        "a contested removal opens no second contest"
    );
}

/// F3 of the fourth review of #498, on either store: the tenant's last live
/// admin entry, changed to name another existing person, would wait on that
/// person and sign in to nothing, so the change is refused as an un-flagging
/// is (ADR-0045 d10; d2's note of 2026-11-19).
pub async fn the_last_admin_entry_is_refused_a_change_that_leaves_it_pending<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    w.signed_in("ann", true).await;
    w.signed_in("bob", false).await;
    let err = w
        .app
        .allow_web_email_with_reason(
            w.admin.as_str(),
            &WebEmailRequest {
                email: Email::parse("ann@example.com").expect("an email"),
                user: Name::parse("bob").expect("a name"),
                admin: true,
            },
            true,
            Some("a test"),
        )
        .await
        .unwrap_err();
    // Moving an admin entry to another user with its flag is refused as
    // two acts before the guard reads it (ADR-0097 d5, d8; review finding
    // core-12); either refusal leaves the entry as it was.
    assert!(
        matches!(
            err,
            AppError::WebField {
                field: "user" | "admin",
                ..
            }
        ),
        "{err:?}"
    );
    let stored = w
        .store
        .web_entry_by_email(&Email::parse("ann@example.com").expect("an email").digest())
        .await
        .expect("a read")
        .expect("ann's entry");
    assert_eq!(stored.user.as_str(), "ann");
    assert!(stored.admin && !stored.pending, "{stored:?}");
}

/// F5 of the fourth review of #498, on either store: `web.email_accepted`
/// folds only over a pending entry whose admin flag is the one the accept
/// names, so a flag flipped after the person reviewed it commits nothing;
/// the flag the entry carries commits (the operator's decision of
/// 2026-11-20).
pub async fn an_accept_whose_admin_flag_the_entry_no_longer_carries_commits_nothing<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    use oml_app::domain::event_types;
    use oml_app::ports::MetadataFold;
    use oml_app::types::WebEntry;
    use serde_json::json;
    let mut rig = ChainRig::new(4985);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let admin = crate::key_record(t, Uuid::from_u128(0x4B10), Role::Admin, None);
    rig.issue_key(&store, admin.clone()).await;
    let address = Email::parse("ann@elsewhere.example").expect("an email");
    let ann = Name::parse("ann").expect("a name");
    rig.commit(
        &store,
        event_types::WEB_EMAIL_ALLOWED,
        json!({ "email_digest": address.digest().to_prefixed() }),
        MetadataFold::WebEmailAllowed(WebEntry {
            tenant_id: t,
            email: address.clone(),
            user: ann.clone(),
            admin: true,
            google_subject: None,
            github_subject: None,
            added_by: admin.key_id,
            terms_version: None,
            disabled_at: None,
            pending: true,
        }),
        None,
    )
    .await
    .expect("a pending admin entry");
    let accept = |flag: bool| MetadataFold::WebEmailAccepted {
        email_hash: address.digest(),
        user: ann.clone(),
        admin: flag,
    };
    let payload = || json!({ "email_digest": address.digest().to_prefixed() });
    let head = store.chain_head(t).await.expect("head");
    assert!(
        rig.commit(
            &store,
            event_types::WEB_EMAIL_ACCEPTED,
            payload(),
            accept(false),
            None
        )
        .await
        .is_err(),
        "an accept of the flag the entry no longer carries commits nothing"
    );
    assert_eq!(store.chain_head(t).await.expect("head"), head);
    let stored = store
        .web_entry_by_email(&address.digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(stored.pending, "{stored:?}");
    rig.commit(
        &store,
        event_types::WEB_EMAIL_ACCEPTED,
        payload(),
        accept(true),
        None,
    )
    .await
    .expect("the flag the entry carries commits");
    let stored = store
        .web_entry_by_email(&address.digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(!stored.pending, "{stored:?}");
}

/// The operator's decision of 2026-11-19 (ADR-0045 d2's note), on either
/// store: an email an admin adds for a person who signs in already is
/// stored pending, listed among the tenant's pending entries, and opens no
/// session, whatever calls the store; once its person accepts it from
/// their own session it is listed no longer and opens one. A pending admin
/// entry is no admin the tenant keeps: the last live admin entry stays
/// refused its un-flagging.
pub async fn a_pending_email_signs_in_to_nothing_until_its_person_accepts_it<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = RootsWorld::new(store).await;
    let ann = w.signed_in("ann", true).await;
    let added = Email::parse("ann@elsewhere.example").expect("an email");
    let (entry, _) = w
        .app
        .allow_web_email(
            w.admin.as_str(),
            &WebEmailRequest {
                email: added.clone(),
                user: Name::parse("ann").expect("a name"),
                admin: true,
            },
        )
        .await
        .expect("the admin key adds it");
    assert!(entry.pending, "{entry:?}");
    let stored = w
        .store
        .web_entry_by_email(&added.digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(stored.pending, "the store keeps it pending");
    let listed = w
        .store
        .web_pending_emails(w.tenant)
        .await
        .expect("the pending entries");
    assert_eq!(
        listed.iter().map(|e| e.email.clone()).collect::<Vec<_>>(),
        vec![added.clone()]
    );
    assert!(
        w.app.web_session_open(&stored, 3600, None).await.is_err(),
        "a pending entry opens no session"
    );
    // ann's own admin entry is the tenant's last live one: the pending one
    // keeps no admin. An act against an admin carries a reason (ADR-0097
    // d26), so the last-admin guard is what refuses it.
    let err = w
        .app
        .allow_web_email_with_reason(
            w.admin.as_str(),
            &WebEmailRequest {
                email: Email::parse("ann@example.com").expect("an email"),
                user: Name::parse("ann").expect("a name"),
                admin: false,
            },
            true,
            Some("a test"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::WebField { field: "admin", .. }),
        "{err:?}"
    );
    let web = w.session_key(&ann, Capacity::Web).await;
    let accepted = w
        .app
        .accept_web_email(Bearer::Session(&web), &added, true)
        .await
        .expect("ann accepts");
    assert!(!accepted.pending);
    assert!(
        w.store
            .web_pending_emails(w.tenant)
            .await
            .expect("the pending entries")
            .is_empty()
    );
    let stored = w
        .store
        .web_entry_by_email(&added.digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(!stored.pending);
    w.app
        .web_session_open(&stored, 3600, None)
        .await
        .expect("the accepted entry opens a session");
}
