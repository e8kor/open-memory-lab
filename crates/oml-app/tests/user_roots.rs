//! User roots, user keys, node grants, the two kinds of workspace namespace,
//! curation into `universe` and its served view (ADR-0044), over the
//! in-memory doubles. Each test is named after the sentence of ADR-0044 d15
//! it proves.

mod counted;

use oml_app::App;
use oml_app::app::Capacity;
use oml_app::domain::EventTime;
use oml_app::domain::access::Covers;
use oml_app::domain::name::{Name, NamedKind, Reference};
use oml_app::domain::web::Email;
use oml_app::domain::{MemoryKind, MemoryStatus, Role, UsedBy, event_types};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::ports::JournalStore as _;
use oml_app::ports::WebStore as _;
use oml_app::types::{
    AppError, Bearer, BootstrapPerson, BootstrapRequest, BootstrapResult, GrantRequest,
    GuardrailRequest, GuardrailSet, IssueKeyRequest, IssuedKey, KeyLimitsChange, RecallRequest,
    SubmitRequest, SupersedeRequest, Verdict, WebEmailRequest, WebSessionRecord,
};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

/// The committed test key seed (docs/data/chain-format.md test vector key).
const TEST_SEED: [u8; 32] = [
    0x09, 0x87, 0x45, 0x94, 0xaf, 0xc9, 0x3c, 0x44, 0xaf, 0x9c, 0x48, 0x6d, 0x6d, 0xd4, 0x8b, 0x68,
    0x51, 0x4b, 0x57, 0x36, 0xa7, 0xd6, 0x4c, 0xac, 0x72, 0xd9, 0x07, 0x2f, 0x98, 0xa6, 0x37, 0x1c,
];

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

/// The app over a store the test also reads directly.
fn rig() -> (TestApp, MemStore) {
    // These suites add several admin entries to reach their persons; the
    // admin act's confirm-first rule has its own suite (ADR-0097 d10).
    let store = MemStore::new().keeping_sole_admin();
    (app_over(store.clone()), store)
}

fn app_over(store: MemStore) -> TestApp {
    App::new(
        store,
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
}

fn name(value: &str) -> Name {
    Name::parse(value).expect("a fixture name the creation grammar admits")
}

fn by_name(value: &str) -> Reference {
    Reference::parse(value).expect("a reference")
}

fn fresh_key_name() -> Name {
    static ISSUED: AtomicU64 = AtomicU64::new(0);
    name(&format!(
        "user-key-{}",
        ISSUED.fetch_add(1, Ordering::Relaxed)
    ))
}

async fn bootstrap(app: &TestApp) -> BootstrapResult {
    app.bootstrap_tenant(&BootstrapRequest {
        tenant_name: name("acme"),
        admin_key_name: name("root-admin"),
        admin_principal: "acme-admin".to_owned(),
    })
    .await
    .expect("bootstrap")
}

fn grant(node: Reference, role: Role) -> GrantRequest {
    GrantRequest {
        node,
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: false,
    }
}

fn node_grant(node: Reference, role: Role) -> GrantRequest {
    GrantRequest {
        covers: Covers::Node,
        ..grant(node, role)
    }
}

/// A reviewer key is a person's, since only a person's verdict counts on a
/// steering or guardrail version (ADR-0080 d16); every other key is an
/// agent's.
fn user_req(role: Role, user: &str, principal: &str, grants: Vec<GrantRequest>) -> IssueKeyRequest {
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
        user: Some(name(user)),
        connect_code: false,
        guardrail_scope: None,
        expiry: None,
        requests_per_minute: None,
        person: None,
        create_workspaces: Vec::new(),
        binding: None,
    }
}

/// A contributor key of `user`, submitter and reader on its root: what `oml keys
/// issue-agent --user` sends (ADR-0044 d11).
async fn user_writer(app: &TestApp, admin: &str, user: &str, principal: &str) -> IssuedKey {
    app.issue_key(
        admin,
        &user_req(
            Role::Contributor,
            user,
            principal,
            vec![
                grant(by_name(user), Role::Submitter),
                grant(by_name(user), Role::Reader),
            ],
        ),
    )
    .await
    .expect("issue a user contributor key")
}

async fn user_reviewer(app: &TestApp, admin: &str, user: &str, principal: &str) -> IssuedKey {
    app.issue_key(
        admin,
        &user_req(
            Role::Reviewer,
            user,
            principal,
            vec![grant(by_name(user), Role::Reviewer)],
        ),
    )
    .await
    .expect("issue a user reviewer key")
}

/// A tenant key, no user, with `grants`.
async fn tenant_key(
    app: &TestApp,
    admin: &str,
    role: Role,
    principal: &str,
    grants: Vec<GrantRequest>,
) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            user: None,
            ..user_req(role, "unused", principal, grants)
        },
    )
    .await
    .expect("issue a tenant key")
}

/// A curator: a tenant writer key with a writer node grant on `universe`
/// and reader grants on what it curates (ADR-0044 d7).
async fn curator(app: &TestApp, admin: &str, reads: &[&str]) -> IssuedKey {
    let mut grants = vec![
        node_grant(by_name("universe"), Role::Submitter),
        node_grant(by_name("universe"), Role::Reader),
    ];
    grants.extend(reads.iter().map(|r| grant(by_name(r), Role::Reader)));
    tenant_key(app, admin, Role::Contributor, "curator", grants).await
}

/// A tenant reviewer on the `universe` node: the second identity curation
/// needs (ADR-0044 d7).
async fn universe_reviewer(app: &TestApp, admin: &str, principal: &str) -> IssuedKey {
    let key = tenant_key(
        app,
        admin,
        Role::Reviewer,
        principal,
        vec![
            node_grant(by_name("universe"), Role::Reviewer),
            node_grant(by_name("universe"), Role::Reader),
        ],
    )
    .await;
    // It counts as the person its principal names, as an instruction
    // verdict needs (ADR-0097 d12).
    counted::link_to(app, admin, key.key_id, principal).await;
    key
}

fn submit(idem: &str, body: &str, workspace: Option<&str>) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        idempotency_key: idem.to_owned(),
        claim_key: Some(format!("claim-{idem}")),
        verb: None,
        kind: MemoryKind::Memory,
        body: body.to_owned(),
        workspace: workspace.map(by_name),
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

async fn written(app: &TestApp, key: &str, req: &SubmitRequest) -> Uuid {
    app.submit_memory(key, req)
        .await
        .expect("submit")
        .receipt
        .memory_id
}

async fn approve(app: &TestApp, reviewer: &str, id: Uuid) {
    app.post_verdict(reviewer, id, Verdict::Approve, None)
        .await
        .expect("approve");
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

/// A promoted claim by alice's writer in alice's root, curated into
/// `universe` by a curator and approved there by a tenant reviewer: (alice's
/// writer, the source, the curator, the universe version).
struct Curated {
    alice: IssuedKey,
    source: Uuid,
    curator: IssuedKey,
    placed: Uuid,
}

async fn curated(app: &TestApp, boot: &BootstrapResult) -> Curated {
    let admin = &boot.admin_key.value;
    // alice signs in before any key names her root: an address added for a
    // person a key names waits on her (the operator's decision of
    // 2026-11-20, ADR-0045 d2's note).
    signed_in(app, admin, "alice", false).await;
    let alice = user_writer(app, admin, "alice", "alice/laptop").await;
    let alice_review = user_reviewer(app, admin, "alice", "alice/review").await;
    let source = written(
        app,
        &alice.value,
        &submit("src", "quartz resonators drift with heat", None),
    )
    .await;
    approve(app, &alice_review.value, source).await;
    let curator = curator(app, admin, &["alice"]).await;
    let placed = written(
        app,
        &curator.value,
        &SubmitRequest {
            on_similar: Default::default(),
            derives_from: vec![source],
            ..submit(
                "curated",
                "quartz resonators drift with temperature",
                Some("universe"),
            )
        },
    )
    .await;
    let reviewer = universe_reviewer(app, admin, "universe-reviewer").await;
    approve(app, &reviewer.value, placed).await;
    Curated {
        alice,
        source,
        curator,
        placed,
    }
}

// ---------------------------------------------------------------------------
// S1 — d4, d1, d2, d3, d12
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_node_grant_with_a_deny_entry_is_refused() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let crew = app
        .create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("crew");
    let err = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                ..user_req(
                    Role::Reader,
                    "unused",
                    "reader",
                    vec![GrantRequest {
                        deny: vec![crew.workspace.workspace_id.into()],
                        ..node_grant(by_name("universe"), Role::Reader)
                    }],
                )
            },
        )
        .await
        .expect_err("a node grant takes no deny entry");
    assert!(
        matches!(err, AppError::NodeGrantDeny { grant_index: 0 }),
        "{err:?}"
    );
}

#[tokio::test]
async fn the_first_key_naming_a_user_creates_its_root_under_universe() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    let user = alice.user.clone().expect("a user key names its root");
    assert_eq!(user.name.as_str(), "alice");
    let root = store
        .workspace(boot.tenant_id, user.id)
        .await
        .expect("read")
        .expect("the root exists");
    assert!(root.user_root);
    assert_eq!(root.parent_id, Some(boot.root_workspace_id));
    assert_eq!(root.namespace, None, "its name is in the shared namespace");
    assert_eq!(alice.default_workspace, Some(user.id));
    // The root's workspace.create precedes key.issued, both by the issuing
    // admin, and carries user_root: true; key.issued names the root.
    let events = store
        .events_range(boot.tenant_id, 1, 1000)
        .await
        .expect("journal");
    let create = events
        .iter()
        .position(|e| {
            e.envelope.event_type == event_types::WORKSPACE_CREATE
                && e.envelope.payload["workspace_id"] == user.id.to_string()
        })
        .expect("workspace.create of the root");
    assert_eq!(events[create].envelope.payload["user_root"], true);
    assert_eq!(
        events[create].envelope.api_key_id,
        Some(boot.admin_key.key_id)
    );
    let issued = events
        .iter()
        .position(|e| {
            e.envelope.event_type == event_types::KEY_ISSUED
                && e.envelope.payload["key_id"] == alice.key_id.to_string()
        })
        .expect("key.issued");
    assert!(create < issued);
    assert_eq!(events[issued].envelope.payload["user"], user.id.to_string());
    let stored = store
        .key(boot.tenant_id, alice.key_id)
        .await
        .expect("read")
        .expect("key");
    assert_eq!(stored.user, Some(user.id));
}

#[tokio::test]
async fn a_second_key_naming_the_user_joins_its_root() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let first = user_writer(&app, admin, "alice", "alice/laptop").await;
    let second = user_reviewer(&app, admin, "alice", "alice/review").await;
    assert_eq!(first.user, second.user);
    let creates = store
        .events_range(boot.tenant_id, 1, 1000)
        .await
        .expect("journal")
        .into_iter()
        .filter(|e| {
            e.envelope.event_type == event_types::WORKSPACE_CREATE
                && e.envelope.payload["user_root"] == true
        })
        .count();
    assert_eq!(creates, 1, "one root for one user");
}

#[tokio::test]
async fn a_user_named_like_a_shared_workspace_is_name_taken() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    let before = store
        .chain_head(boot.tenant_id)
        .await
        .expect("head")
        .expect("a head")
        .seq;
    let err = app
        .issue_key(
            admin,
            &user_req(
                Role::Submitter,
                "crew",
                "crew/laptop",
                vec![grant(by_name("crew"), Role::Submitter)],
            ),
        )
        .await
        .expect_err("a shared name is no user's");
    assert!(
        matches!(err, AppError::NameTaken { kind: NamedKind::Workspace, ref name } if name.as_str() == "crew"),
        "{err:?}"
    );
    let err = app
        .issue_key(
            admin,
            &user_req(Role::Contributor, "universe", "u", Vec::new()),
        )
        .await
        .expect_err("universe is no user");
    assert!(matches!(err, AppError::UserRefused(_)), "{err:?}");
    let after = store
        .chain_head(boot.tenant_id)
        .await
        .expect("head")
        .expect("a head")
        .seq;
    assert_eq!(before, after, "nothing is journalled");
}

#[tokio::test]
async fn user_on_an_admin_key_is_refused() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let err = app
        .issue_key(admin, &user_req(Role::Admin, "alice", "alice", Vec::new()))
        .await
        .expect_err("an admin key acts for no one's root");
    assert!(matches!(err, AppError::UserRefused(_)), "{err:?}");
    let err = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..user_req(Role::Reader, "alice", "svc", Vec::new())
            },
        )
        .await
        .expect_err("a service key acts for a process");
    assert!(matches!(err, AppError::UserRefused(_)), "{err:?}");
    assert_eq!(
        store
            .resolve_name(boot.tenant_id, NamedKind::Workspace, &name("alice"))
            .await
            .expect("resolve"),
        None,
        "no root was created"
    );
}

#[tokio::test]
async fn a_user_keys_grant_outside_its_root_is_refused_as_issuer_ceiling() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    user_writer(&app, admin, "bob", "bob/laptop").await;
    for outside in ["crew", "universe", "bob"] {
        let err = app
            .issue_key(
                admin,
                &user_req(
                    Role::Contributor,
                    "alice",
                    "alice/laptop",
                    vec![
                        grant(by_name("alice"), Role::Submitter),
                        // A user key's bare names resolve in its own
                        // namespace, so a shared node is named by id.
                        grant(
                            if outside == "universe" {
                                by_name(outside)
                            } else {
                                Reference::Id(
                                    store
                                        .resolve_name(
                                            boot.tenant_id,
                                            NamedKind::Workspace,
                                            &name(outside),
                                        )
                                        .await
                                        .expect("resolve")
                                        .expect("a shared node"),
                                )
                            },
                            Role::Reader,
                        ),
                    ],
                ),
            )
            .await
            .expect_err("a grant outside alice's root");
        match err {
            AppError::GrantOutsideUserRoot {
                role,
                grant_index,
                ref user,
                admissible,
            } => {
                assert_eq!(role, Role::Reader);
                assert_eq!(grant_index, 1);
                assert_eq!(user.as_str(), "alice");
                assert_eq!(admissible, &[Role::Reader, Role::Submitter]);
            }
            other => panic!("{outside}: {other:?}"),
        }
    }
}

/// Every user key but a submitter key, which recalls nothing and is issued
/// no reader grant (ADR-0093 d2; see
/// `a_submitter_user_keys_issued_grants_carry_no_reader`).
#[tokio::test]
async fn issuance_adds_a_reader_node_grant_on_universe_to_every_user_key() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    for key in [
        user_writer(&app, admin, "alice", "alice/laptop").await,
        user_reviewer(&app, admin, "alice", "alice/review").await,
    ] {
        let added: Vec<_> = key
            .access
            .grants
            .iter()
            .filter(|g| g.grant.node == boot.root_workspace_id)
            .collect();
        assert_eq!(added.len(), 1, "one grant on universe");
        assert_eq!(added[0].grant.role, Role::Reader);
        assert_eq!(added[0].grant.covers, Covers::Node);
        assert!(added[0].grant.deny.is_empty());
        let stored = store
            .key_access(boot.tenant_id, key.key_id)
            .await
            .expect("read")
            .expect("access");
        assert_eq!(stored.grants, key.access.grants, "echoed as stored");
    }
    // A tenant key gets exactly the grants it is sent.
    let tenant = tenant_key(
        &app,
        admin,
        Role::Reader,
        "tenant-reader",
        vec![grant(by_name("alice"), Role::Reader)],
    )
    .await;
    assert_eq!(tenant.access.grants.len(), 1);
    assert_eq!(tenant.user, None);
}

// ---------------------------------------------------------------------------
// S2 — d5, d6
// ---------------------------------------------------------------------------

#[tokio::test]
async fn two_users_each_create_a_workspace_named_project() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    let a = app
        .create_workspace(&alice.value, &name("project"), None, None)
        .await
        .expect("alice's project");
    let b = app
        .create_workspace(&bob.value, &name("project"), None, None)
        .await
        .expect("bob's project");
    assert_eq!(a.path, "universe.alice.project");
    assert_eq!(b.path, "universe.bob.project");
    assert_ne!(a.workspace.workspace_id, b.workspace.workspace_id);
    // A second one in one user's namespace is taken, and so is the user's
    // own name and universe there.
    for taken in ["project", "alice", "universe"] {
        let err = app
            .create_workspace(&alice.value, &name(taken), Some(by_name("project")), None)
            .await
            .expect_err("taken in alice's namespace");
        assert!(
            matches!(err, AppError::NameTaken { .. }),
            "{taken}: {err:?}"
        );
    }
    // The shared namespace still holds a shared `project` apart.
    app.create_workspace(admin, &name("project"), Some(by_name("universe")), None)
        .await
        .expect("a shared project");
}

#[tokio::test]
async fn a_user_keys_bare_name_resolves_in_its_own_root() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    app.create_workspace(admin, &name("project"), Some(by_name("universe")), None)
        .await
        .expect("a shared project");
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let mine = app
        .create_workspace(&alice.value, &name("project"), None, None)
        .await
        .expect("alice's project");
    let info = app
        .workspace_info(alice.value.as_str(), Some(by_name("project")))
        .await
        .expect("read by bare name");
    assert_eq!(info.workspace.workspace_id, mine.workspace.workspace_id);
    assert_eq!(info.path, "universe.alice.project");
    // Its own root's name and universe resolve too.
    let root = app
        .workspace_info(alice.value.as_str(), Some(by_name("alice")))
        .await
        .expect("its root");
    assert!(root.workspace.user_root);
    app.workspace_info(alice.value.as_str(), Some(by_name("universe")))
        .await
        .expect("universe by its node grant");
    // A tenant key's bare name is the shared one.
    let tenant = tenant_key(
        &app,
        admin,
        Role::Reader,
        "tenant",
        vec![grant(by_name("universe"), Role::Reader)],
    )
    .await;
    let shared = app
        .workspace_info(tenant.value.as_str(), Some(by_name("project")))
        .await
        .expect("the shared project");
    assert_eq!(shared.path, "universe.project");
}

#[tokio::test]
async fn a_qualified_name_resolves_for_an_admin() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    let project = app
        .create_workspace(&alice.value, &name("project"), None, None)
        .await
        .expect("alice's project");
    let info = app
        .workspace_info(admin.as_str(), Some(by_name("alice.project")))
        .await
        .expect("an admin reads it by its qualified name");
    assert_eq!(info.workspace.workspace_id, project.workspace.workspace_id);
    // Its bare name is not in the shared namespace.
    assert!(matches!(
        app.workspace_info(admin.as_str(), Some(by_name("project")))
            .await,
        Err(AppError::NotFound)
    ));
    // Bob's key resolves alice's qualified name and is told nothing more
    // than for an id it cannot see.
    assert!(matches!(
        app.workspace_info(bob.value.as_str(), Some(by_name("alice.project")))
            .await,
        Err(AppError::NotFound)
    ));
}

#[tokio::test]
async fn a_three_label_value_is_still_a_path_and_refused() {
    for value in ["universe.alice.project", "universe.alice", "alice.a.b"] {
        assert!(Reference::parse(value).is_err(), "{value}");
    }
}

#[tokio::test]
async fn a_user_key_creates_a_workspace_under_its_root_by_default() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    let root = alice.user.clone().expect("root").id;
    let created = app
        .create_workspace(&alice.value, &name("project"), None, None)
        .await
        .expect("created under the root");
    assert_eq!(created.workspace.parent_id, Some(root));
    assert_eq!(created.workspace.namespace, Some(root));
    assert!(!created.workspace.user_root);
    let nested = app
        .create_workspace(
            &alice.value,
            &name("experiments"),
            Some(by_name("alice.project")),
            None,
        )
        .await
        .expect("nested by qualified parent");
    assert_eq!(nested.path, "universe.alice.project.experiments");
    let events = store
        .events_range(boot.tenant_id, 1, 1000)
        .await
        .expect("journal");
    let create = events
        .iter()
        .find(|e| {
            e.envelope.event_type == event_types::WORKSPACE_CREATE
                && e.envelope.payload["workspace_id"] == created.workspace.workspace_id.to_string()
        })
        .expect("journalled");
    assert_eq!(create.envelope.api_key_id, Some(alice.key_id));
    assert_eq!(create.envelope.payload["user_root"], false);
}

#[tokio::test]
async fn a_user_key_cannot_create_outside_its_root() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    // universe: read by the node grant, so grant_refused.
    let err = app
        .create_workspace(&alice.value, &name("x"), Some(by_name("universe")), None)
        .await
        .expect_err("not under universe");
    assert!(
        matches!(
            err,
            AppError::GrantRefused {
                needed_role: Role::Submitter,
                ..
            }
        ),
        "{err:?}"
    );
    // A shared workspace, or another user's root: absent.
    let bob_root = bob.user.expect("root").id;
    for parent in [Reference::from(bob_root), by_name("bob")] {
        let err = app
            .create_workspace(&alice.value, &name("x"), Some(parent), None)
            .await
            .expect_err("not under bob");
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    let crew = store
        .resolve_name(boot.tenant_id, NamedKind::Workspace, &name("crew"))
        .await
        .expect("resolve")
        .expect("crew");
    let err = app
        .create_workspace(&alice.value, &name("x"), Some(crew.into()), None)
        .await
        .expect_err("not under a shared workspace");
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    // A reader user key, or a tenant writer key, holds no create verb.
    let reader = app
        .issue_key(
            admin,
            &user_req(
                Role::Reader,
                "alice",
                "alice/reader",
                vec![grant(by_name("alice"), Role::Reader)],
            ),
        )
        .await
        .expect("reader");
    assert!(matches!(
        app.create_workspace(&reader.value, &name("x"), None, None)
            .await,
        Err(AppError::VerbCeiling { .. })
    ));
    let tenant_writer = tenant_key(
        &app,
        admin,
        Role::Submitter,
        "tw",
        vec![grant(by_name("crew"), Role::Submitter)],
    )
    .await;
    assert!(matches!(
        app.create_workspace(
            &tenant_writer.value,
            &name("x"),
            Some(by_name("crew")),
            None
        )
        .await,
        Err(AppError::VerbCeiling { .. })
    ));
}

// ---------------------------------------------------------------------------
// S3 — d7, d8
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_user_keys_write_into_universe_is_universe_refused() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    let err = app
        .submit_memory(
            alice.value.as_str(),
            &submit("u", "a claim for everyone", Some("universe")),
        )
        .await
        .expect_err("users never write universe");
    assert!(matches!(err, AppError::UniverseRefused), "{err:?}");
    // A tenant contributor without submitter on universe keeps
    // grant_refused.
    app.create_workspace(
        &boot.admin_key.value,
        &name("team"),
        Some(by_name("universe")),
        None,
    )
    .await
    .expect("team");
    let tenant = tenant_key(
        &app,
        &boot.admin_key.value,
        Role::Contributor,
        "tw",
        vec![
            node_grant(by_name("universe"), Role::Reader),
            grant(by_name("team"), Role::Submitter),
        ],
    )
    .await;
    let err = app
        .submit_memory(
            tenant.value.as_str(),
            &submit("t", "a claim", Some("universe")),
        )
        .await
        .expect_err("no writer on universe");
    assert!(matches!(err, AppError::GrantRefused { .. }), "{err:?}");
}

#[tokio::test]
async fn a_curators_write_into_universe_is_held() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let curator = curator(&app, &boot.admin_key.value, &[]).await;
    let receipt = app
        .submit_memory(
            curator.value.as_str(),
            &submit("c", "a tenant-wide claim", Some("universe")),
        )
        .await
        .expect("a curator writes universe")
        .receipt;
    assert_eq!(receipt.workspace_id, boot.root_workspace_id);
    assert_eq!(receipt.state, "held");
}

#[tokio::test]
async fn a_curated_claim_is_never_promoted_by_the_sources_author() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let alice_review = user_reviewer(&app, admin, "alice", "alice/review").await;
    let source = written(&app, &alice.value, &submit("src", "a finding", None)).await;
    approve(&app, &alice_review.value, source).await;
    let curator = curator(&app, admin, &["alice"]).await;
    let placed = written(
        &app,
        &curator.value,
        &SubmitRequest {
            on_similar: Default::default(),
            derives_from: vec![source],
            ..submit("cur", "a finding, curated", Some("universe"))
        },
    )
    .await;
    // A tenant reviewer on universe that shares the source author's
    // principal is in the lineage closure; so is the curator's principal.
    for principal in ["alice/laptop", "curator"] {
        let excluded = universe_reviewer(&app, admin, principal).await;
        let err = app
            .post_verdict(&excluded.value, placed, Verdict::Approve, None)
            .await
            .expect_err("in the lineage closure");
        assert!(matches!(err, AppError::Verdict(_)), "{principal}: {err:?}");
    }
    // A user reviewer key never reaches universe at all.
    let err = app
        .post_verdict(&alice_review.value, placed, Verdict::Approve, None)
        .await
        .expect_err("alice's reviewer has no reviewer on universe");
    assert!(
        matches!(err, AppError::NotFound | AppError::GrantRefused { .. }),
        "{err:?}"
    );
    let held = store
        .memory(boot.tenant_id, placed)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(held.status, MemoryStatus::Held);
    let reviewer = universe_reviewer(&app, admin, "universe-reviewer").await;
    approve(&app, &reviewer.value, placed).await;
}

#[tokio::test]
async fn a_users_own_reviewer_key_may_review_its_agents_writes() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let alice_review = user_reviewer(&app, admin, "alice", "alice/review").await;
    let id = written(&app, &alice.value, &submit("w", "an agent's write", None)).await;
    let outcome = app
        .post_verdict(&alice_review.value, id, Verdict::Approve, None)
        .await
        .expect("the exclusion is per key and principal, not per user");
    assert_eq!(outcome.state, MemoryStatus::Promoted);
}

// ---------------------------------------------------------------------------
// S4 — d9, d10, d14
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_universe_claim_serves_no_principal_and_no_derives_from_to_a_reader() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let c = curated(&app, &boot).await;
    let bob = user_writer(&app, &boot.admin_key.value, "bob", "bob/laptop").await;
    let got = app
        .get_memory(bob.value.as_str(), c.placed)
        .await
        .expect("bob reads universe's claim");
    assert!(got.anonymous);
    assert_eq!(got.workspace_path.as_deref(), Some("universe"));
    assert_eq!(got.memory.workspace_id, boot.root_workspace_id);
    assert!(got.memory.author_principal.is_empty());
    assert_eq!(got.memory.author_key_id, Uuid::nil());
    assert!(got.memory.derives_from.is_empty());
    assert!(got.memory.lineage_key_ids.is_empty());
    assert!(got.memory.lineage_principals.is_empty());
    assert_eq!(got.replaces, None);
    // The same view in recall, at bob's root.
    let hits = app
        .recall(bob.value.as_str(), &recall("quartz", None))
        .await
        .expect("recall")
        .hits;
    let hit = hits
        .iter()
        .find(|h| h.memory.memory_id == c.placed)
        .expect("a universe hit");
    assert!(hit.anonymous);
    assert!(hit.memory.derives_from.is_empty());
    // The journal keeps every attribution field.
    let row = store
        .memory(boot.tenant_id, c.placed)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.derives_from, vec![c.source]);
    assert_eq!(row.author_key_id, c.curator.key_id);
}

#[tokio::test]
async fn the_sources_author_is_served_the_same_universe_view() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let c = curated(&app, &boot).await;
    let got = app
        .get_memory(c.alice.value.as_str(), c.placed)
        .await
        .expect("alice reads universe's claim");
    assert!(got.anonymous);
    assert!(got.memory.derives_from.is_empty(), "no link to her source");
    assert!(got.memory.author_principal.is_empty());
    // Her own source is unchanged and names nothing of the copy.
    let own = app
        .get_memory(c.alice.value.as_str(), c.source)
        .await
        .expect("her source");
    assert!(!own.anonymous);
    assert_eq!(own.memory.author_principal, "alice/laptop");
}

#[tokio::test]
async fn the_curator_reads_its_own_universe_row_in_full() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let c = curated(&app, &boot).await;
    let got = app
        .get_memory(c.curator.value.as_str(), c.placed)
        .await
        .expect("the curator reads its own row");
    assert!(!got.anonymous);
    assert_eq!(got.memory.author_principal, "curator");
    assert_eq!(got.memory.derives_from, vec![c.source]);
}

#[tokio::test]
async fn recall_inside_a_user_root_ranks_universe_hits_with_its_own() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let c = curated(&app, &boot).await;
    let alice_review = user_reviewer(&app, admin, "alice", "alice/review2").await;
    let project = app
        .create_workspace(&c.alice.value, &name("project"), None, None)
        .await
        .expect("project");
    let own = written(
        &app,
        &c.alice.value,
        &submit("own", "quartz crystal cuts", Some("project")),
    )
    .await;
    approve(&app, &alice_review.value, own).await;
    let hits: Vec<Uuid> = app
        .recall(c.alice.value.as_str(), &recall("quartz", Some("project")))
        .await
        .expect("recall at a scope in alice's root")
        .hits
        .iter()
        .map(|h| h.memory.memory_id)
        .collect();
    assert!(hits.contains(&own), "the scope's own hit");
    assert!(hits.contains(&c.placed), "universe's own claim");
    assert!(
        !hits.contains(&c.source),
        "the source lies outside the scope"
    );
    assert_eq!(project.path, "universe.alice.project");
    // A tenant key scoped to a shared workspace gets no universe join.
    let crew = app
        .create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("crew");
    let tenant = tenant_key(
        &app,
        admin,
        Role::Reader,
        "tr",
        vec![
            grant(crew.workspace.workspace_id.into(), Role::Reader),
            node_grant(by_name("universe"), Role::Reader),
        ],
    )
    .await;
    let hits: Vec<Uuid> = app
        .recall(tenant.value.as_str(), &recall("quartz", Some("crew")))
        .await
        .expect("recall")
        .hits
        .iter()
        .map(|h| h.memory.memory_id)
        .collect();
    assert!(!hits.contains(&c.placed));
}

#[tokio::test]
async fn universe_steering_applies_in_every_user_root() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let curator = curator(&app, admin, &[]).await;
    let steering = written(
        &app,
        &curator.value,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::Steering,
            ..submit("steer", "cite every source", Some("universe"))
        },
    )
    .await;
    let reviewer = universe_reviewer(&app, admin, "universe-reviewer").await;
    approve(&app, &reviewer.value, steering).await;
    for user in ["alice", "bob"] {
        let key = user_writer(&app, admin, user, &format!("{user}/laptop")).await;
        let result = app
            .recall(key.value.as_str(), &recall("anything", None))
            .await
            .expect("recall at the user's root");
        let ids: Vec<Uuid> = result.steering.iter().map(|m| m.memory.memory_id).collect();
        assert_eq!(ids, vec![steering], "{user}");
        assert!(result.steering[0].anonymous);
    }
}

#[tokio::test]
async fn a_user_key_never_sees_another_users_root_in_the_tree() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    app.create_workspace(&bob.value, &name("secret"), None, None)
        .await
        .expect("bob's workspace");
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    let tree = app
        .workspace_tree(&alice.value, by_name("universe"), None, 100)
        .await
        .expect("alice reads the tree from universe");
    let paths: Vec<&str> = tree.items.iter().map(|n| n.path.as_str()).collect();
    assert_eq!(paths, vec!["universe", "universe.alice"]);
    let children = app
        .workspace_info(alice.value.as_str(), Some(by_name("universe")))
        .await
        .expect("universe")
        .children;
    assert_eq!(
        children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        vec!["alice"]
    );
    // The admin sees every user root by name.
    let all = app
        .workspace_tree(admin, by_name("universe"), None, 100)
        .await
        .expect("admin");
    assert!(all.items.iter().any(|n| n.path == "universe.bob.secret"));
}

#[tokio::test]
async fn a_key_naming_a_root_that_is_not_a_user_root_is_served_nothing() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    // A store row that names a shared node as its user: forged here, since
    // no verb writes one.
    store.set_key_user(boot.tenant_id, alice.key_id, Some(boot.root_workspace_id));
    let err = app
        .whoami(&alice.value)
        .await
        .expect_err("a user key whose root is no user root");
    assert!(matches!(err, AppError::UserRootInvalid), "{err:?}");
}

#[tokio::test]
async fn whoami_and_the_key_read_serve_the_users_root() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    let me = app.whoami(&alice.value).await.expect("whoami");
    let user = me.user.expect("a user key");
    assert_eq!(user.name.as_str(), "alice");
    assert_eq!(Some(user.clone()), alice.user);
    let detail = app
        .key(&boot.admin_key.value, alice.key_id.into())
        .await
        .expect("key read");
    assert_eq!(detail.user, Some(user));
    let admin = app.whoami(&boot.admin_key.value).await.expect("whoami");
    assert_eq!(admin.user, None);
}

#[tokio::test]
async fn an_admin_reads_a_users_root_by_the_users_name_and_creates_none() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    assert_eq!(
        app.user_root(admin, &name("alice")).await.expect("read"),
        None
    );
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    assert!(matches!(
        app.user_root(admin, &name("crew")).await,
        Err(AppError::NameTaken { .. })
    ));
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let root = app
        .user_root(admin, &name("alice"))
        .await
        .expect("read")
        .expect("the root the first key created");
    assert_eq!(Some(root.workspace_id), alice.user.map(|u| u.id));
    assert!(matches!(
        app.user_root(&alice.value, &name("alice")).await,
        Err(AppError::VerbCeiling { .. })
    ));
}

// ---------------------------------------------------------------------------
// Guardrails under user roots (ADR-0037 d16, build step S6)
// ---------------------------------------------------------------------------

use oml_app::domain::guardrail::{GuardrailScope, Severity};

fn guardrail(idem: &str, body: &str, workspace: Option<&str>) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        kind: MemoryKind::Guardrail,
        severity: Some(Severity::Must),
        ..submit(idem, body, workspace)
    }
}

async fn set_of(app: &TestApp, key: &str) -> GuardrailSet {
    app.guardrails(key, &GuardrailRequest::default())
        .await
        .expect("the guardrail read")
}

fn texts(set: &GuardrailSet) -> Vec<&str> {
    set.guardrails.iter().map(|g| g.body.as_str()).collect()
}

/// A guardrail on `universe`, written by a curator and approved by a tenant
/// reviewer on `universe` (ADR-0044 d7).
async fn universe_guardrail(app: &TestApp, admin: &str, body: &str) -> Uuid {
    let curator = curator(app, admin, &[]).await;
    let id = written(
        app,
        &curator.value,
        &guardrail("u-g", body, Some("universe")),
    )
    .await;
    let reviewer = universe_reviewer(app, admin, "universe-reviewer").await;
    approve(app, &reviewer.value, id).await;
    id
}

#[tokio::test]
async fn a_user_key_with_scope_ancestors_loads_universes_guardrails_through_its_node_grant() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    // The admin key counts as a person, so the reviewer keys it issues
    // do, as an instruction verdict needs (ADR-0097 d12).
    counted::admin_counts(&app, admin).await;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let alice_review = user_reviewer(&app, admin, "alice", "alice/review").await;
    let own = written(
        &app,
        &alice.value,
        &guardrail("a-g", "Run the tests first.", None),
    )
    .await;
    approve(&app, &alice_review.value, own).await;
    universe_guardrail(&app, admin, "Never push to main.").await;

    let set = set_of(&app, &alice.value).await;
    assert_eq!(set.guardrail_scope, GuardrailScope::Ancestors);
    assert_eq!(set.scope_path, "universe.alice");
    assert_eq!(texts(&set), ["Never push to main.", "Run the tests first."]);
    let paths: Vec<Option<&str>> = set
        .guardrails
        .iter()
        .map(|g| g.workspace_path.as_deref())
        .collect();
    assert_eq!(paths, [Some("universe"), Some("universe.alice")]);
}

#[tokio::test]
async fn a_user_key_with_scope_workspace_loads_no_universe_guardrail() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    universe_guardrail(&app, admin, "Never push to main.").await;
    let narrow = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                guardrail_scope: Some(GuardrailScope::Workspace),
                ..user_req(
                    Role::Reader,
                    "alice",
                    "alice/narrow",
                    vec![grant(by_name("alice"), Role::Reader)],
                )
            },
        )
        .await
        .expect("issue a narrow user key");
    let set = set_of(&app, &narrow.value).await;
    assert_eq!(set.guardrail_scope, GuardrailScope::Workspace);
    assert!(set.guardrails.is_empty(), "{:?}", texts(&set));
}

#[tokio::test]
async fn no_guardrail_of_another_users_root_is_ever_served() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    // The admin key counts as a person, so the reviewer keys it issues
    // do, as an instruction verdict needs (ADR-0097 d12).
    counted::admin_counts(&app, admin).await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    let bob_review = user_reviewer(&app, admin, "bob", "bob/review").await;
    let bobs = written(&app, &bob.value, &guardrail("b-g", "Bob's own rule.", None)).await;
    approve(&app, &bob_review.value, bobs).await;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let set = set_of(&app, &alice.value).await;
    assert!(set.guardrails.is_empty(), "{:?}", texts(&set));
    assert!(set.own_held.is_empty());
    // Named directly, bob's root is outside alice's grants.
    let err = app
        .guardrails(
            alice.value.as_str(),
            &GuardrailRequest {
                workspace: Some(Reference::Name(name("bob"))),
                include_own_held: false,
            },
        )
        .await
        .expect_err("another user's root");
    assert!(
        matches!(err, AppError::NotFound | AppError::GrantRefused { .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_user_keys_guardrail_write_into_universe_is_refused_as_universe_curated() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let alice = user_writer(&app, &boot.admin_key.value, "alice", "alice/laptop").await;
    let err = app
        .submit_memory(
            alice.value.as_str(),
            &guardrail("u", "A rule for everyone.", Some("universe")),
        )
        .await
        .expect_err("universe is curated");
    assert!(matches!(err, AppError::UniverseRefused), "{err:?}");
}

#[tokio::test]
async fn a_universe_guardrail_is_served_with_origin_universe_its_verdicts_and_no_source() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    universe_guardrail(&app, admin, "Never push to main.").await;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let set = set_of(&app, &alice.value).await;
    let g = set.guardrails.first().expect("the universe guardrail");
    assert_eq!(g.workspace_path.as_deref(), Some("universe"));
    assert_eq!(g.depth, 0);
    // Its verdict's attestation and time, never a key (d18 Q6).
    assert_eq!(g.verdicts.len(), 1);
    assert_eq!(g.verdicts[0].used_by, UsedBy::Person);
}

#[tokio::test]
async fn the_users_reviewer_key_ratifies_a_guardrail_its_agents_propose_in_its_root() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    // The admin key counts as a person, so the reviewer keys it issues
    // do, as an instruction verdict needs (ADR-0097 d12).
    counted::admin_counts(&app, admin).await;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let alice_review = user_reviewer(&app, admin, "alice", "alice/review").await;
    let id = written(
        &app,
        &alice.value,
        &guardrail("a-g", "Run the tests first.", None),
    )
    .await;
    assert_eq!(set_of(&app, &alice.value).await.own_held.len(), 1);
    let outcome = app
        .post_verdict(&alice_review.value, id, Verdict::Approve, None)
        .await
        .expect("the person's reviewer key is not the author");
    assert_eq!(outcome.state, MemoryStatus::Promoted);
    assert_eq!(
        texts(&set_of(&app, &alice.value).await),
        ["Run the tests first."]
    );
}

// ---------------------------------------------------------------------------
// The lifecycle and edges inside user roots (ADR-0046 d1, d2, d5)
// ---------------------------------------------------------------------------

/// A reviewer key of `user` that also reads its root: it proposes, ratifies
/// and reads the claims it links.
async fn user_curator(app: &TestApp, admin: &str, user: &str, principal: &str) -> IssuedKey {
    app.issue_key(
        admin,
        &user_req(
            Role::Reviewer,
            user,
            principal,
            vec![
                grant(by_name(user), Role::Reviewer),
                grant(by_name(user), Role::Reader),
            ],
        ),
    )
    .await
    .expect("issue a user reviewer key that reads its root")
}

/// Whether `err` is the ladder's `user_root` refusal.
fn refused_as_user_root(err: &AppError) -> bool {
    matches!(
        err,
        AppError::TransitionRefused {
            reason: oml_app::domain::LadderRefusal::UserRoot,
            ..
        }
    )
}

#[tokio::test]
async fn a_user_root_is_refused_protected_as_user_root() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let first = user_curator(&app, admin, "alice", "alice/first").await;
    let before = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .propose_transition(
            &first.value,
            by_name("alice"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .unwrap_err();
    assert!(refused_as_user_root(&err), "{err:?}");
    // An admin key passes on its role and meets the same ceiling.
    let err = app
        .propose_transition(
            admin,
            by_name("alice"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .unwrap_err();
    assert!(refused_as_user_root(&err), "{err:?}");
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    assert_eq!(before, after, "a refused proposal journals nothing");
}

#[tokio::test]
async fn a_workspace_under_a_user_root_is_refused_protected() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let first = user_curator(&app, admin, "alice", "alice/first").await;
    let project = app
        .create_workspace(writer.value.as_str(), &name("project"), None, None)
        .await
        .expect("alice creates a workspace")
        .workspace
        .workspace_id;
    let nested = app
        .create_workspace(
            writer.value.as_str(),
            &name("notes"),
            Some(project.into()),
            None,
        )
        .await
        .expect("alice creates a workspace under it")
        .workspace
        .workspace_id;
    for node in [project, nested] {
        let err = app
            .propose_transition(
                &first.value,
                node.into(),
                oml_app::domain::WorkspaceStatus::Protected,
            )
            .await
            .unwrap_err();
        assert!(refused_as_user_root(&err), "{err:?}");
    }
    // A shared workspace still climbs (ADR-0085 d17: production work
    // happens in shared workspaces).
    let shared = app
        .create_workspace(
            admin.as_str(),
            &name("team"),
            Some(boot.root_workspace_id.into()),
            None,
        )
        .await
        .expect("an admin creates a shared workspace")
        .workspace
        .workspace_id;
    let reviewer = tenant_key(
        &app,
        admin,
        Role::Reviewer,
        "team-reviewer",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    app.propose_transition(
        &reviewer.value,
        shared.into(),
        oml_app::domain::WorkspaceStatus::Protected,
    )
    .await
    .expect("a shared workspace climbs to protected");
}

#[tokio::test]
async fn a_workspace_under_a_user_root_is_offered_no_ladder_move_and_names_user_root() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let first = user_curator(&app, admin, "alice", "alice/first").await;
    let project = app
        .create_workspace(writer.value.as_str(), &name("project"), None, None)
        .await
        .expect("alice creates a workspace")
        .workspace
        .workspace_id;
    let (offers, refused) = app
        .workspace_offers_explained_for(first.value.as_str(), project.into())
        .await
        .expect("the offers");
    assert!(
        !offers
            .offers
            .iter()
            .any(|o| matches!(o, oml_app::app::WorkspaceOffer::Propose(_))),
        "{:?}",
        offers.offers
    );
    let protected = refused
        .iter()
        .find(|(act, _)| {
            *act == oml_app::app::WorkspaceOffer::Propose(
                oml_app::domain::WorkspaceStatus::Protected,
            )
        })
        .expect("proposing protected is refused");
    assert!(refused_as_user_root(&protected.1), "{:?}", protected.1);
}

#[tokio::test]
async fn a_pending_protected_proposal_in_a_user_root_is_refused_at_ratification() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let first = user_curator(&app, admin, "alice", "alice/first").await;
    let second = user_curator(&app, admin, "alice", "alice/second").await;
    let project = app
        .create_workspace(writer.value.as_str(), &name("project"), None, None)
        .await
        .expect("alice creates a workspace")
        .workspace
        .workspace_id;
    // A proposal a build before the cap left pending there.
    let transition_id = Uuid::from_u128(0x393);
    store
        .seed_pending_transition(oml_app::types::TransitionRecord {
            transition_id,
            tenant_id: boot.tenant_id,
            workspace_id: project,
            from: oml_app::domain::WorkspaceStatus::Development,
            to: oml_app::domain::WorkspaceStatus::Protected,
            state: oml_app::types::TransitionState::Pending,
            proposer_key_id: first.key_id,
            proposer_principal: "alice/first".to_owned(),
            ratifier_key_id: None,
            proposed_at: oml_app::domain::EventTime::parse("2026-11-01T00:00:00.000000Z")
                .expect("a time"),
            // As migration 0100 fills it for alice's key (ADR-0097, note of
            // 2026-12-08, E7).
            proposer_person: Some(name("alice")),
        })
        .expect("a pending proposal");
    let before = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .ratify_transition(&second.value, project.into(), transition_id)
        .await
        .unwrap_err();
    assert!(refused_as_user_root(&err), "{err:?}");
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    assert_eq!(before, after, "a refused ratification journals nothing");
    let node = store
        .workspace(boot.tenant_id, project)
        .await
        .expect("read")
        .expect("the node");
    assert_eq!(node.status, oml_app::domain::WorkspaceStatus::Development);
}

/// Two session keys of one person act in a shared workspace: `<user>-admin`
/// proposes and `<user>-review`, designated there, ratifies; the
/// transition is journalled `same_user: true` (ADR-0055 d7; ADR-0046 d2),
/// the one place left where a ladder move can be one person's.
#[tokio::test]
async fn two_session_keys_of_one_person_move_a_shared_workspace_marked_same_user() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    app.create_workspace(
        admin,
        &name("team"),
        Some(boot.root_workspace_id.into()),
        None,
    )
    .await
    .expect("an admin creates a shared workspace");
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("the review designation");
    let alice_review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let proposal = app
        .propose_transition(
            Bearer::Session(&alice_admin),
            by_name("team"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("alice-admin proposes");
    app.ratify_transition(
        Bearer::Session(&alice_review),
        by_name("team"),
        proposal.transition_id,
    )
    .await
    .expect("alice-review ratifies");
    let events = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let ratified = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::WORKSPACE_STATUS_TRANSITION)
        .expect("the ratification");
    assert_eq!(ratified.envelope.payload["same_user"], true);
}

#[tokio::test]
async fn a_ratification_by_a_tenant_key_in_a_shared_workspace_is_journalled_not_same_user() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    app.create_workspace(
        admin.as_str(),
        &name("team"),
        Some(boot.root_workspace_id.into()),
        None,
    )
    .await
    .expect("an admin creates a shared workspace");
    let grants = || {
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ]
    };
    let proposer = tenant_key(&app, admin, Role::Reviewer, "team-first", grants()).await;
    let ratifier = tenant_key(&app, admin, Role::Reviewer, "team-second", grants()).await;
    // The ratifier counts as a person (ADR-0097 d12, d17).
    counted::link_to(&app, admin, ratifier.key_id, "team-second").await;
    let proposal = app
        .propose_transition(
            &proposer.value,
            by_name("team"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("a proposal");
    app.ratify_transition(&ratifier.value, by_name("team"), proposal.transition_id)
        .await
        .expect("a ratification");
    let events = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let ratified = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::WORKSPACE_STATUS_TRANSITION)
        .expect("the ratification");
    assert_eq!(ratified.envelope.payload["same_user"], false);
}

#[tokio::test]
async fn a_user_keys_claim_or_brief_edge_with_an_endpoint_in_universe_is_refused_grant_refused() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let c = curated(&app, &boot).await;
    let alice = user_curator(&app, admin, "alice", "alice/curator").await;
    let before = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();

    let refused = |err: AppError| {
        assert!(
            matches!(
                err,
                AppError::GrantRefused {
                    needed_role: Role::Reviewer,
                    ..
                }
            ),
            "{err:?}"
        );
    };
    refused(
        app.propose_claim_edge(
            &alice.value,
            &oml_app::types::ProposeClaimEdge {
                from_artifact_id: c.source,
                to_artifact_id: c.placed,
                label: "supports".to_owned(),
            },
            None,
        )
        .await
        .unwrap_err(),
    );
    refused(
        app.propose_brief_edge(
            &alice.value,
            &oml_app::types::ProposeBriefEdge {
                artifact_id: c.placed,
                workspace: by_name("alice"),
                reason: None,
            },
            None,
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        before,
        "nothing is journalled"
    );
    // Inside its own root, the same key proposes freely.
    app.propose_brief_edge(
        &alice.value,
        &oml_app::types::ProposeBriefEdge {
            artifact_id: c.source,
            workspace: by_name("alice"),
            reason: None,
        },
        None,
    )
    .await
    .expect("a brief edge inside alice's root");
    let _ = (c.alice, c.curator);
}

/// The last event of `event_type` in the tenant's journal.
async fn last_event(store: &MemStore, tenant: Uuid, event_type: &str) -> serde_json::Value {
    store
        .events_range(tenant, 1, 10_000)
        .await
        .expect("journal")
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_type)
        .expect("the event")
        .envelope
        .payload
        .clone()
}

/// One definition of `same_user` for a claim's approval, a transition's
/// ratification and a claim edge's: true when both keys act for one person,
/// false for two people, and false whenever either key is a tenant key that
/// names no person (ADR-0046 d2, ADR-0055 d7). A tenant key starts no memory
/// in a user's root (ADR-0044 d16), so the tenant key is the reviewer of
/// alice's claim, and as an author it is a reviewer granted there whose
/// successor of her claim her own review key approves; a claim a tenant key
/// wrote there before that rule is approved with `same_user` false in the
/// port contracts' user-root suite.
#[tokio::test]
async fn same_user_is_one_rule_for_claim_approvals_transitions_and_edges() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let (admin, tenant) = (&boot.admin_key.value, boot.tenant_id);
    let alice_writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let alice_review = user_curator(&app, admin, "alice", "alice/review").await;
    let alice_other = user_curator(&app, admin, "alice", "alice/other").await;
    let crew_writer = tenant_key(
        &app,
        admin,
        Role::Contributor,
        "crew/loader",
        vec![
            grant(by_name("alice"), Role::Submitter),
            grant(by_name("alice"), Role::Reader),
        ],
    )
    .await;
    let crew_review = tenant_key(
        &app,
        admin,
        Role::Reviewer,
        "crew/reviewer",
        vec![
            grant(by_name("alice"), Role::Reviewer),
            grant(by_name("alice"), Role::Reader),
        ],
    )
    .await;
    let _bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    let bob_review = user_curator(&app, admin, "bob", "bob/review").await;

    // A crew key holding writer on alice's root starts no memory there.
    let refused = app
        .submit_memory(
            crew_writer.value.as_str(),
            &submit("crew-author", "Decision crew-author.", Some("alice")),
        )
        .await
        .expect_err("a memory is started in a user's root by that user's keys only");
    assert!(matches!(refused, AppError::UserRootRefused), "{refused:?}");

    // Claims: the person's own agent and reviewer, twice; a crew reviewer.
    let cases = [
        (&alice_writer, &alice_review, true, "own"),
        (&alice_writer, &alice_review, true, "own-again"),
        (&alice_writer, &crew_review, false, "crew-reviewer"),
    ];
    let mut promoted = Vec::new();
    for (author, reviewer, expected, tag) in cases {
        let id = written(
            &app,
            &author.value,
            &submit(tag, &format!("Decision {tag}."), Some("alice")),
        )
        .await;
        approve(&app, &reviewer.value, id).await;
        assert_eq!(
            last_event(&store, tenant, event_types::LIFECYCLE_PROMOTE).await["same_user"],
            expected,
            "claim {tag}"
        );
        promoted.push(id);
    }
    // Bob's reviewer key reaches nothing of alice's: two people are never
    // one, whatever the grants.
    assert!(
        app.post_verdict(&bob_review.value, promoted[0], Verdict::Approve, None)
            .await
            .is_err()
    );

    // Claim edges: proposed by one of alice's keys, ratified by another of
    // hers, then by a crew key.
    for (ratifier, expected, (from, to)) in [
        (&alice_other, true, (promoted[0], promoted[1])),
        (&crew_review, false, (promoted[0], promoted[2])),
    ] {
        let edge = app
            .propose_claim_edge(
                &alice_review.value,
                &oml_app::types::ProposeClaimEdge {
                    from_artifact_id: from,
                    to_artifact_id: to,
                    label: "supports".to_owned(),
                },
                None,
            )
            .await
            .expect("a proposal");
        app.ratify_claim_edge(&ratifier.value, edge.proposal.edge_id, None)
            .await
            .expect("a ratification");
        assert_eq!(
            last_event(&store, tenant, event_types::REVIEW_RATIFY).await["same_user"],
            expected,
            "edge ratified by {}",
            if expected { "alice" } else { "the crew" }
        );
    }

    // A tenant key as the author: the crew reviewer edits alice's claim by
    // proposal, which the rule still allows it, and alice's review key
    // approves the successor. Its author names no person.
    let successor = app
        .supersede(
            crew_review.value.as_str(),
            &SupersedeRequest {
                idempotency_key: "crew-successor".to_owned(),
                on_similar: Default::default(),
                target_id: promoted[1],
                body: "Decision own-again, as the crew reworded it.".to_owned(),
                kind: None,
                retirement: false,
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
                expected_version: 1,
            },
        )
        .await
        .expect("a tenant reviewer granted in alice's root edits by proposal")
        .receipt
        .memory_id;
    let verdict = app
        .post_verdict(&alice_review.value, successor, Verdict::Approve, None)
        .await
        .expect("alice's review key approves the crew's successor");
    assert!(!verdict.same_user, "a tenant author is no one's person");
    let journalled = last_event(&store, tenant, event_types::LIFECYCLE_SUPERSEDE).await;
    assert_eq!(journalled["new_artifact_id"], successor.to_string());
    assert_eq!(journalled["same_user"], false, "claim crew-author");
}

/// A person signed in once on the web: the session keys the first sign-in
/// ensures (ADR-0045 d6) and a live session of theirs.
async fn signed_in(app: &TestApp, admin: &str, user: &str, is_admin: bool) -> WebSessionRecord {
    let (entry, _) = app
        .allow_web_email(
            admin,
            &WebEmailRequest {
                email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                user: name(user),
                admin: is_admin,
            },
        )
        .await
        .expect("the entry is added");
    app.web_ensure_keys(&entry).await.expect("the session keys");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("the session opens")
        .token;
    app.web_session(&token)
        .await
        .expect("a read")
        .expect("a live session")
}

/// Each session key the web console gives a person is read in a user root
/// as that person's key and no one else's (ADR-0044 d16; ADR-0045 d6, d10).
/// In the person's own root the user-root rule refuses none of them: what
/// answers is the key's role or its grants. `<user>-web`, the one user key
/// among them, starts a memory in its own root and reads nothing of
/// another person's. `<user>-curate`, a tenant writer key with writer on
/// the `universe` node alone, writes there, is told `access.grant_refused`
/// in its person's root, and `submission.user_root_refused` in another
/// person's root it reads. `<user>-review`, a session reviewer key, starts
/// a held memory where it holds reviewer and reader (ADR-0082 d10), never
/// in its person's own root, where `<user>-web` writes (d10, note of
/// 2026-11-19), and in another person's root it was designated to review
/// it is told `submission.user_root_refused`. `<user>-admin` is refused a
/// new memory by its role before any node is read, wherever it is
/// addressed.
#[tokio::test]
async fn each_session_key_of_a_person_is_read_in_a_user_root_as_that_persons_key_and_no_one_elses()
{
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    signed_in(&app, admin, "bob", false).await;
    // Alice, an admin, designates herself: curation over her root and
    // bob's, and review on bob's (ADR-0045 d10).
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    for root in ["alice", "bob"] {
        app.grant_curation_capacity(&alice_admin, &name("alice"), by_name(root))
            .await
            .expect("the curation designation");
    }
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("bob"))
        .await
        .expect("the review designation");

    #[derive(Debug, PartialEq)]
    enum Answer {
        Held,
        NotFound,
        GrantRefused,
        UserRootRefused,
        VerbCeiling,
        ReviewKeyInOwnRoot,
    }
    let cases = [
        (Capacity::Web, "alice", Answer::Held),
        (Capacity::Web, "bob", Answer::NotFound),
        (Capacity::Curate, "universe", Answer::Held),
        (Capacity::Curate, "alice", Answer::GrantRefused),
        (Capacity::Curate, "bob", Answer::UserRootRefused),
        (Capacity::Review, "alice", Answer::ReviewKeyInOwnRoot),
        (Capacity::Review, "bob", Answer::UserRootRefused),
        (Capacity::Admin, "alice", Answer::VerbCeiling),
        (Capacity::Admin, "bob", Answer::VerbCeiling),
    ];
    for (i, (capacity, workspace, expected)) in cases.into_iter().enumerate() {
        let key = app
            .web_caller(&alice, capacity)
            .await
            .expect("alice's session key");
        let head = store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len();
        let outcome = app
            .submit_memory(
                Bearer::Session(&key),
                &submit(
                    &format!("capacity-{i}"),
                    &format!("Decision capacity-{i}."),
                    Some(workspace),
                ),
            )
            .await;
        let answer = match &outcome {
            Ok(written) => {
                assert_eq!(written.receipt.state, "held");
                Answer::Held
            }
            Err(AppError::NotFound) => Answer::NotFound,
            Err(AppError::GrantRefused {
                needed_role: Role::Submitter,
                ..
            }) => Answer::GrantRefused,
            Err(AppError::UserRootRefused) => Answer::UserRootRefused,
            Err(AppError::VerbCeiling { verb: "submit", .. }) => Answer::VerbCeiling,
            Err(AppError::ReviewKeyInOwnRoot) => Answer::ReviewKeyInOwnRoot,
            Err(other) => panic!("alice-{} in {workspace}: {other:?}", capacity.suffix()),
        };
        assert_eq!(
            answer,
            expected,
            "alice-{} in {workspace}",
            capacity.suffix()
        );
        let journalled = store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len();
        assert_eq!(
            journalled - head,
            usize::from(expected == Answer::Held),
            "a refusal journals nothing"
        );
    }
}

// -- linked tenant keys (ADR-0085 d16, amended 2026-11-17; ADR-0082 d7) -----

/// A tenant reviewer key a person holds, with `grants`.
async fn person_tenant_key(
    app: &TestApp,
    admin: &str,
    principal: &str,
    grants: Vec<GrantRequest>,
) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            user: None,
            used_by: Some(UsedBy::Person),
            ..user_req(Role::Reviewer, "unused", principal, grants)
        },
    )
    .await
    .expect("issue a person's tenant key")
}

/// A console admin session of the tenant, `<user>-admin` of the admin
/// entry `user`: the one caller that links and unlinks a key (the
/// operator, 2026-11-17: "Console only"; ADR-0085 d16).
async fn console_admin(app: &TestApp, admin: &str, user: &str) -> oml_app::app::Caller {
    let session = signed_in(app, admin, user, true).await;
    app.web_caller(&session, Capacity::Admin)
        .await
        .expect("the console admin session")
}

fn link_refused(err: &AppError, reason: &str) -> bool {
    matches!(err, AppError::KeyLinkRefused { reason: r } if *r == reason)
}

/// The person `user`'s own console session, `<user>-web`, opened anew on
/// the entry `signed_in` added: the one caller that accepts a link pending
/// to them (ADR-0085 d16, the operator's decision of 2026-11-19).
async fn console_of(app: &TestApp, store: &MemStore, user: &str) -> oml_app::app::Caller {
    let email = Email::parse(&format!("{user}@example.com")).expect("an email");
    let entry = store
        .web_entry_by_email(&email.digest())
        .await
        .expect("a read")
        .expect("the person's entry");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("the session opens")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    app.web_caller(&session, Capacity::Web)
        .await
        .expect("the person's console session")
}

/// `user` accepts the link pending to them on `key_id` from their own
/// console session.
async fn accept_link(app: &TestApp, store: &MemStore, user: &str, key_id: Uuid) {
    let console = console_of(app, store, user).await;
    app.accept_key_link(Bearer::Session(&console), key_id.into())
        .await
        .expect("the named person accepts");
}

/// A console admin's link of `key_id` to `user`, accepted by `user`.
async fn link_accepted(
    app: &TestApp,
    store: &MemStore,
    ops: &oml_app::app::Caller,
    key_id: Uuid,
    user: &str,
) {
    app.link_key_to_person(
        Bearer::Session(ops),
        key_id.into(),
        &name(user),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    accept_link(app, store, user, key_id).await;
}

#[tokio::test]
async fn an_admin_links_a_person_tenant_key_and_the_link_is_journalled() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let key = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    let linked = app
        .link_key_to_person(
            Bearer::Session(&ops),
            key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .expect("linked");
    let root = app
        .user_root(admin, &name("alice"))
        .await
        .expect("a read")
        .expect("alice's root")
        .workspace_id;
    // The link waits on alice; it is journalled at once (the operator's
    // decision of 2026-11-19).
    assert_eq!(linked.linked_user, None);
    assert_eq!(linked.link_pending, Some(root));
    let events = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let event = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::KEY_LINKED_PERSON)
        .expect("key.linked_person");
    assert_eq!(event.envelope.payload["key_id"], key.key_id.to_string());
    assert_eq!(event.envelope.payload["user"], "alice");
    assert_eq!(event.envelope.payload["accepted"], false);
    // Unlinked, journalled, and the key acts for no one again.
    let unlinked = app
        .unlink_key_from_person(Bearer::Session(&ops), key.key_id.into())
        .await
        .expect("unlinked");
    assert_eq!(unlinked.linked_user, None);
    let events = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    assert_eq!(
        events.last().expect("an event").envelope.event_type,
        event_types::KEY_UNLINKED_PERSON
    );
}

#[tokio::test]
async fn linking_an_agent_held_key_is_refused() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let agent = tenant_key(&app, admin, Role::Submitter, "alice/agent", Vec::new()).await;
    let user_key = user_writer(&app, admin, "alice", "alice/laptop").await;
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    for (key, reason) in [
        (agent.key_id, "not_used_by_person"),
        (user_key.key_id, "not_a_tenant_key"),
    ] {
        let err = app
            .link_key_to_person(
                Bearer::Session(&ops),
                key.into(),
                &name("alice"),
                Some("the person holds this key"),
            )
            .await
            .unwrap_err();
        assert!(link_refused(&err, reason), "{reason}: {err:?}");
    }
    let person = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            person.key_id.into(),
            &name("nobody"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "user_unknown"), "{err:?}");
    // Only an admin key links.
    let err = app
        .link_key_to_person(
            person.value.as_str(),
            person.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    assert_eq!(
        head + 2,
        after,
        "only the person key's issuance, its admin act and key.issued; no refusal journals"
    );
}

#[tokio::test]
async fn a_linked_keys_approval_of_its_persons_agent_write_is_marked_same_user() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let reviewer = person_tenant_key(
        &app,
        admin,
        "alice/dev-review",
        vec![
            grant(by_name("alice"), Role::Reviewer),
            grant(by_name("alice"), Role::Reader),
        ],
    )
    .await;
    link_accepted(&app, &store, &ops, reviewer.key_id, "alice").await;
    let id = written(&app, &writer.value, &submit("l1", "A linked review.", None)).await;
    let outcome = app
        .post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .expect("approve");
    assert!(outcome.same_user, "the linked key acts for alice");
}

#[tokio::test]
async fn the_acting_key_resolves_only_for_a_live_key_linked_to_the_sessions_own_user() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let bob = signed_in(&app, admin, "bob", false).await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let alices = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    let bobs = person_tenant_key(&app, admin, "bob/dev-review", Vec::new()).await;
    let unlinked = person_tenant_key(&app, admin, "alice/spare", Vec::new()).await;
    link_accepted(&app, &store, &ops, alices.key_id, "alice").await;
    link_accepted(&app, &store, &ops, bobs.key_id, "bob").await;
    let acting = app
        .acting_caller(&review, &alice, alices.key_id)
        .await
        .expect("alice's linked key");
    assert_eq!(acting.key().key_id, alices.key_id);
    for key in [bobs.key_id, unlinked.key_id, Uuid::from_u128(0xDEAD)] {
        let err = app.acting_caller(&review, &alice, key).await.unwrap_err();
        assert!(matches!(err, AppError::ActingKeyNotLinked), "{err:?}");
    }
    // Unlinked, the key no longer acts, for the person it acted for.
    let bob_review = app
        .web_caller(&bob, Capacity::Review)
        .await
        .expect("bob-review");
    app.acting_caller(&bob_review, &bob, bobs.key_id)
        .await
        .expect("bob's linked key");
    app.unlink_key_from_person(Bearer::Session(&ops), bobs.key_id.into())
        .await
        .expect("unlinked");
    let err = app
        .acting_caller(&bob_review, &bob, bobs.key_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ActingKeyNotLinked), "{err:?}");
}

#[tokio::test]
async fn a_linked_key_past_its_expiry_no_longer_acts_for_its_person() {
    let store = MemStore::new();
    let clock = FixedClock::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let key = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    link_accepted(&app, &store, &ops, key.key_id, "alice").await;
    app.set_key_limits(
        admin,
        key.key_id.into(),
        KeyLimitsChange {
            expiry: Some(Some(
                EventTime::parse("2026-10-29T12:10:00.000000Z").expect("an instant"),
            )),
            requests_per_minute: None,
        },
    )
    .await
    .expect("an expiry");
    app.acting_caller(&review, &alice, key.key_id)
        .await
        .expect("live until its expiry");
    clock.advance(3_600);
    let err = app
        .acting_caller(&review, &alice, key.key_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ActingKeyNotLinked), "{err:?}");
    // An expired key is not linked again.
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "revoked"), "{err:?}");
}

/// The review's refusals of a link: a disabled person, a session key, a
/// service key, an already linked key, the admin's own person, and an
/// unlink by a key that is not an admin key (ADR-0085 d16, amended
/// 2026-11-17).
#[tokio::test]
async fn a_link_is_refused_for_a_disabled_person_a_session_key_a_service_key_a_linked_key_and_the_admins_own_person()
 {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", true).await;
    signed_in(&app, admin, "bob", false).await;
    signed_in(&app, admin, "carol", false).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.disable_web_user(&alice_admin, &name("carol"))
        .await
        .expect("carol is disabled");
    let key = person_tenant_key(&app, admin, "bob/dev-review", Vec::new()).await;
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            key.key_id.into(),
            &name("carol"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "user_disabled"), "{err:?}");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            review.key().key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "not_a_tenant_key"), "{err:?}");
    let service = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Service),
                ..user_req(Role::Reader, "unused", "svc/indexer", Vec::new())
            },
        )
        .await
        .expect("a service key");
    // Its issuance, an admin act and its key.issued (ADR-0097 d2).
    let head = head + 2;
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            service.key_id.into(),
            &name("bob"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "not_used_by_person"), "{err:?}");
    // alice-admin links bob's key to bob, never to alice herself.
    let err = app
        .link_key_to_person(
            Bearer::Session(&alice_admin),
            key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "self_link"), "{err:?}");
    app.link_key_to_person(
        Bearer::Session(&alice_admin),
        key.key_id.into(),
        &name("bob"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "already_linked"), "{err:?}");
    let err = app
        .unlink_key_from_person(key.value.as_str(), key.key_id.into())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    // The link's consent act and `key.linked_person` (ADR-0097 d7).
    assert_eq!(after, head + 2, "only the link journals");
}

/// A linked key revoked after its link acts for no one, and is unlinked
/// all the same; a key of another tenant is no key of this session's
/// (ADR-0085 d16, amended 2026-11-17).
#[tokio::test]
async fn a_revoked_or_foreign_linked_key_acts_for_no_one_and_a_revoked_one_is_still_unlinked() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let key = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    link_accepted(&app, &store, &ops, key.key_id, "alice").await;
    store.set_key_revoked(
        boot.tenant_id,
        key.key_id,
        EventTime::parse("2026-10-29T12:00:00.000000Z").expect("an instant"),
    );
    let err = app
        .acting_caller(&review, &alice, key.key_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ActingKeyNotLinked), "{err:?}");
    app.unlink_key_from_person(Bearer::Session(&ops), key.key_id.into())
        .await
        .expect("a revoked key is unlinked");

    // A second tenant on the same store, with a key linked to its person.
    let other = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("globex"),
            admin_key_name: name("globex-admin"),
            admin_principal: "globex-admin".to_owned(),
        })
        .await
        .expect("a second tenant");
    let other_admin = other.admin_key.value.as_str();
    let other_ops = console_admin(&app, other_admin, "globex-ops").await;
    signed_in(&app, other_admin, "dave", false).await;
    let foreign = person_tenant_key(&app, other_admin, "dave/globex", Vec::new()).await;
    link_accepted(&app, &store, &other_ops, foreign.key_id, "dave").await;
    let err = app
        .acting_caller(&review, &alice, foreign.key_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ActingKeyNotLinked), "{err:?}");
}

/// A linked tenant key writes into its person's root wherever its grants
/// allow, as a user key does; unlinked, the same key is refused there
/// (the operator, 2026-11-17: "Yes, allow it"; ADR-0044 d16).
#[tokio::test]
async fn a_linked_key_writes_into_its_persons_root_and_an_unlinked_one_is_refused() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let writer = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Submitter,
                    "unused",
                    "alice/desk",
                    vec![grant(by_name("alice"), Role::Submitter)],
                )
            },
        )
        .await
        .expect("a tenant writer granted into alice's root");
    let err = app
        .submit_memory(&writer.value, &submit("w0", "Not hers yet.", Some("alice")))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::UserRootRefused), "{err:?}");
    app.link_key_to_person(
        Bearer::Session(&ops),
        writer.key_id.into(),
        &name("alice"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    // A contributor key's link waits on its person too: pending, the key
    // writes nothing into her root (the operator's decision of 2026-11-19).
    let err = app
        .submit_memory(
            &writer.value,
            &submit("wp", "Not hers yet either.", Some("alice")),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::UserRootRefused), "{err:?}");
    accept_link(&app, &store, "alice", writer.key_id).await;
    written(
        &app,
        &writer.value,
        &submit("w1", "Hers now.", Some("alice")),
    )
    .await;
    app.unlink_key_from_person(Bearer::Session(&ops), writer.key_id.into())
        .await
        .expect("unlinked");
    let err = app
        .submit_memory(
            &writer.value,
            &submit("w2", "Not hers again.", Some("alice")),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::UserRootRefused), "{err:?}");
}

/// Linking and unlinking take a console admin session, whose person is
/// known: a bearer admin key, which names no person, is refused
/// `session_admin_only` and journals nothing; a session admin linking a
/// key to its own person is refused `self_link` (the operator,
/// 2026-11-17: "Console only"; ADR-0085 d16).
#[tokio::test]
async fn a_bearer_admin_key_links_nothing_and_a_console_admin_never_links_its_own_person() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let key = person_tenant_key(&app, admin, "alice/dev-review", Vec::new()).await;
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .link_key_to_person(
            admin,
            key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "session_admin_only"), "{err:?}");
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            key.key_id.into(),
            &name("ops"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "self_link"), "{err:?}");
    app.link_key_to_person(
        Bearer::Session(&ops),
        key.key_id.into(),
        &name("alice"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    let err = app
        .unlink_key_from_person(admin, key.key_id.into())
        .await
        .unwrap_err();
    assert!(link_refused(&err, "session_admin_only"), "{err:?}");
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    // The link's consent act and `key.linked_person` (ADR-0097 d7).
    assert_eq!(after, head + 2, "only the console admin's link journals");
}

// -- Withdraw (ADR-0083 d13; #401) -------------------------------------------

fn withdraw_req(idem: &str, id: Uuid) -> oml_app::types::WithdrawRequest {
    oml_app::types::WithdrawRequest {
        idempotency_key: idem.to_owned(),
        memory_id: id,
        reason: None,
    }
}

/// A person's session web key withdraws a held version their agent's key
/// wrote; another person's session key, which cannot read it, is told
/// nothing.
#[tokio::test]
async fn a_person_web_key_withdraws_a_version_its_agent_wrote() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let bob = signed_in(&app, admin, "bob", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let id = written(
        &app,
        &agent.value,
        &submit("w1", "A note to retract.", None),
    )
    .await;
    let bobs = app.web_caller(&bob, Capacity::Web).await.expect("bob-web");
    let err = app
        .withdraw(Bearer::Session(&bobs), &withdraw_req("b1", id))
        .await
        .unwrap_err();
    // bob reads nothing in alice's root, so he is told nothing exists.
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let (receipt, replayed) = app
        .withdraw(Bearer::Session(&web), &withdraw_req("a1", id))
        .await
        .expect("alice withdraws her agent's write");
    assert!(!replayed);
    assert_eq!(receipt.state, "withdrawn");
    let row = app
        .get_memory(agent.value.as_str(), id)
        .await
        .expect("the author still reads it");
    assert_eq!(row.memory.status, MemoryStatus::Withdrawn);
}

// -- R2 by person (ADR-0001 d5; ADR-0082 d7; #392) ---------------------------

/// A shared `team` workspace, alice signed in as an admin of it, and her
/// tenant writer key `alice-team` linked to her, writer on `team`.
async fn team_with_alices_linked_writer(
    app: &TestApp,
    admin: &str,
    ops: &oml_app::app::Caller,
) -> (WebSessionRecord, IssuedKey) {
    app.create_workspace(admin, &name("team"), Some(by_name("universe")), None)
        .await
        .expect("an admin creates a shared workspace");
    let alice = signed_in(app, admin, "alice", true).await;
    let writer = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "alice/team",
                    vec![
                        grant(by_name("team"), Role::Submitter),
                        grant(by_name("team"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("alice's tenant writer key");
    app.link_key_to_person(
        Bearer::Session(ops),
        writer.key_id.into(),
        &name("alice"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice's console");
    app.accept_key_link(Bearer::Session(&web), writer.key_id.into())
        .await
        .expect("alice accepts");
    (alice, writer)
}

fn same_person(err: &AppError) -> bool {
    matches!(err, AppError::SamePerson)
}

/// Outside alice's root, alice's session reviewer key judges nothing her
/// linked tenant key wrote, approve or reject; the row is neither listed
/// to it nor served; another person's reviewer approves it.
#[tokio::test]
async fn a_persons_session_reviewer_key_is_refused_a_verdict_on_their_linked_keys_write_outside_their_root()
 {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let (alice, writer) = team_with_alices_linked_writer(&app, admin, &ops).await;
    let id = written(
        &app,
        &writer.value,
        &submit("t1", "The team ships on Fridays.", Some("team")),
    )
    .await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("the review designation");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    for verdict in [Verdict::Approve, Verdict::Reject] {
        let err = app
            .post_verdict(Bearer::Session(&review), id, verdict, Some("no"))
            .await
            .unwrap_err();
        assert!(same_person(&err), "{err:?}");
    }
    let listed = app
        .review_held(
            Bearer::Session(&review),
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
    assert!(
        listed.items.iter().all(|i| i.served.memory.memory_id != id),
        "not listed to alice's reviewer"
    );
    assert!(
        app.review_next(Bearer::Session(&review))
            .await
            .expect("serve")
            .is_none(),
        "not served to alice's reviewer"
    );
    let bob = person_tenant_key(
        &app,
        admin,
        "bob/team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let outcome = app
        .post_verdict(&bob.value, id, Verdict::Approve, None)
        .await
        .expect("another person approves");
    assert!(!outcome.same_user);
}

/// Alice's linked tenant key writes into her root and an admin unlinks it
/// before her review key approves: the approval is still marked
/// `same_user`, since the write recorded her as its author's person
/// (ADR-0085 d16, amended 2026-11-18; #448).
#[tokio::test]
async fn the_same_user_mark_survives_an_unlink_between_the_write_and_the_approval() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let writer = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "alice/desk",
                    vec![
                        grant(by_name("alice"), Role::Submitter),
                        grant(by_name("alice"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("a tenant writer granted into alice's root");
    link_accepted(&app, &store, &ops, writer.key_id, "alice").await;
    let id = written(
        &app,
        &writer.value,
        &submit("u1", "Written while linked.", Some("alice")),
    )
    .await;
    app.unlink_key_from_person(Bearer::Session(&ops), writer.key_id.into())
        .await
        .expect("unlinked");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let outcome = app
        .post_verdict(Bearer::Session(&review), id, Verdict::Approve, None)
        .await
        .expect("alice approves inside her root");
    assert!(
        outcome.same_user,
        "the person recorded at the write is alice"
    );
}

/// Outside alice's root, an unlink of her tenant writer key between its
/// write and the verdict does not lift R2 by person: her session reviewer
/// is still refused, and the row is neither listed nor served to it
/// (ADR-0001 d5; ADR-0085 d16, amended 2026-11-18; #448).
#[tokio::test]
async fn an_unlink_between_the_write_and_the_verdict_keeps_the_persons_reviewer_off_the_row() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let (alice, writer) = team_with_alices_linked_writer(&app, admin, &ops).await;
    let id = written(
        &app,
        &writer.value,
        &submit("t9", "The team deploys on Tuesdays.", Some("team")),
    )
    .await;
    app.unlink_key_from_person(Bearer::Session(&ops), writer.key_id.into())
        .await
        .expect("unlinked");
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("the review designation");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let err = app
        .post_verdict(Bearer::Session(&review), id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(same_person(&err), "{err:?}");
    let listed = app
        .review_held(
            Bearer::Session(&review),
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
    assert!(
        listed.items.iter().all(|i| i.served.memory.memory_id != id),
        "not listed to alice's reviewer"
    );
    assert!(
        app.review_next(Bearer::Session(&review))
            .await
            .expect("serve")
            .is_none(),
        "not served to alice's reviewer"
    );
}

/// A linked tenant reviewer key judges nothing its person's session key
/// wrote outside their root: `<user>-curate`'s write in `universe`.
#[tokio::test]
async fn a_persons_linked_reviewer_key_is_refused_a_verdict_on_their_session_keys_write() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("alice"))
        .await
        .expect("the curation designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    let id = app
        .submit_memory(
            Bearer::Session(&curate),
            &submit("u1", "Deploys pause on Fridays.", Some("universe")),
        )
        .await
        .expect("curated")
        .receipt
        .memory_id;
    let reviewer = person_tenant_key(
        &app,
        admin,
        "alice/universe-review",
        vec![
            node_grant(by_name("universe"), Role::Reviewer),
            node_grant(by_name("universe"), Role::Reader),
        ],
    )
    .await;
    link_accepted(&app, &store, &ops, reviewer.key_id, "alice").await;
    let err = app
        .post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(same_person(&err), "{err:?}");
    let other = universe_reviewer(&app, admin, "universe-review").await;
    app.post_verdict(&other.value, id, Verdict::Approve, None)
        .await
        .expect("another identity approves");
}

/// Inside alice's root the rule does not apply: her linked tenant
/// reviewer key approves her user key's write, marked same user.
#[tokio::test]
async fn inside_the_persons_root_their_linked_key_approves_their_user_keys_write_marked_same_user()
{
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let writer = user_writer(&app, admin, "alice", "alice/laptop").await;
    let reviewer = person_tenant_key(
        &app,
        admin,
        "alice/root-review",
        vec![
            grant(by_name("alice"), Role::Reviewer),
            grant(by_name("alice"), Role::Reader),
        ],
    )
    .await;
    link_accepted(&app, &store, &ops, reviewer.key_id, "alice").await;
    let id = written(
        &app,
        &writer.value,
        &submit("r1", "A note in the root.", None),
    )
    .await;
    let outcome = app
        .post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .expect("approved inside the root");
    assert!(outcome.same_user);
}

/// Alice's session reviewer of `team`, her linked tenant writer, and bob's
/// unlinked tenant writer, all on `team` (ADR-0082 d7; #392).
async fn team_with_alices_reviewer_and_bobs_writer(
    app: &TestApp,
    admin: &str,
) -> (oml_app::app::Caller, IssuedKey, IssuedKey) {
    let (_, review, alice, bob) = team_with_alices_session_and_bobs_writer(app, admin).await;
    (review, alice, bob)
}

/// [`team_with_alices_reviewer_and_bobs_writer`] with alice's session, which
/// her other capacities' callers are made from.
async fn team_with_alices_session_and_bobs_writer(
    app: &TestApp,
    admin: &str,
) -> (WebSessionRecord, oml_app::app::Caller, IssuedKey, IssuedKey) {
    let ops = console_admin(app, admin, "ops").await;
    let (alice, writer) = team_with_alices_linked_writer(app, admin, &ops).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("the review designation");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let bob = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "bob/team",
                    vec![
                        grant(by_name("team"), Role::Submitter),
                        grant(by_name("team"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("bob's tenant writer key");
    (alice, review, writer, bob)
}

fn held_request(
    limit: usize,
    needs: Option<oml_app::types::ReviewLane>,
) -> oml_app::types::HeldListingRequest {
    oml_app::types::HeldListingRequest {
        workspace: None,
        author_key: None,
        claim_key_prefix: None,
        cursor: None,
        limit,
        needs,
    }
}

/// A page whose first rows are all the reviewer's own person's, outside
/// their root, gives way to the next rows the reviewer may judge: no
/// empty page with a cursor, no short page.
#[tokio::test]
async fn a_held_page_skips_the_reviewers_own_persons_rows_and_serves_the_next_eligible_rows() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, alice, bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    for n in 0..3 {
        written(
            &app,
            &alice.value,
            &submit(
                &format!("a{n}"),
                &format!("Alice's note {n}."),
                Some("team"),
            ),
        )
        .await;
    }
    let mut bobs = Vec::new();
    for n in 0..2 {
        bobs.push(
            written(
                &app,
                &bob.value,
                &submit(&format!("b{n}"), &format!("Bob's note {n}."), Some("team")),
            )
            .await,
        );
    }
    let page = app
        .review_held(Bearer::Session(&review), &held_request(2, None))
        .await
        .expect("the listing");
    let listed: Vec<Uuid> = page
        .items
        .iter()
        .map(|i| i.served.memory.memory_id)
        .collect();
    assert_eq!(listed, bobs, "bob's rows fill the page");
    assert!(page.next_cursor.is_none(), "nothing past bob's rows");
}

/// The person lane's per-author counts hold no author key of the
/// reviewer's own person outside their root.
#[tokio::test]
async fn the_person_lanes_counts_omit_the_reviewers_own_persons_author_keys() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, alice, bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    for (key, idem) in [(&alice, "sa"), (&bob, "sb")] {
        written(
            &app,
            &key.value,
            &SubmitRequest {
                kind: MemoryKind::Steering,
                ..submit(idem, "Cite every source.", Some("team"))
            },
        )
        .await;
    }
    let page = app
        .review_held(
            Bearer::Session(&review),
            &held_request(10, Some(oml_app::types::ReviewLane::Person)),
        )
        .await
        .expect("the person lane's listing");
    assert_eq!(page.items.len(), 1, "bob's steering alone");
    assert_eq!(page.lane_authors, Some(vec![(bob.key_id, 1)]));
}

/// The bulk confirmation shows none of the reviewer's own person's rows
/// outside their root, since the verdict would refuse them.
#[tokio::test]
async fn the_bulk_confirmation_names_no_row_the_reviewers_own_person_wrote_outside_their_root() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, alice, bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    let mine = written(
        &app,
        &alice.value,
        &submit("n1", "Alice's note.", Some("team")),
    )
    .await;
    let theirs = written(&app, &bob.value, &submit("n2", "Bob's note.", Some("team"))).await;
    let named = app
        .review_named(Bearer::Session(&review), &[mine, theirs])
        .await
        .expect("the confirmation");
    assert_eq!(named.len(), 2);
    assert_eq!(named[0].0, mine);
    assert!(named[0].1.is_none(), "alice's own row is not confirmable");
    assert_eq!(named[1].0, theirs);
    assert!(named[1].1.is_some(), "bob's row is");
}

/// Held steering reaches the key that wrote it and no other key of its
/// person: the web key of a person whose curate key wrote the row is not
/// served it, `include_unreviewed: true` or not (ADR-0080 d14).
#[tokio::test]
async fn held_steering_reaches_the_authoring_key_and_no_other_key_of_its_person() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("alice"))
        .await
        .expect("the curation designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let held = app
        .submit_memory(
            Bearer::Session(&curate),
            &SubmitRequest {
                on_similar: Default::default(),
                kind: MemoryKind::Steering,
                ..submit("steer", "cite every source", Some("universe"))
            },
        )
        .await
        .expect("a held steering row")
        .receipt
        .memory_id;
    let own_steering = app
        .submit_memory(
            Bearer::Session(&web),
            &SubmitRequest {
                on_similar: Default::default(),
                kind: MemoryKind::Steering,
                ..submit("own", "cite the source twice", Some("alice"))
            },
        )
        .await
        .expect("the web key's own held steering row")
        .receipt
        .memory_id;
    let asked = RecallRequest {
        include_unreviewed: Some(true),
        ..recall("source", Some("alice"))
    };
    let served = app
        .recall(Bearer::Session(&web), &asked)
        .await
        .expect("the web key's recall");
    let ids: Vec<Uuid> = served.steering.iter().map(|m| m.memory.memory_id).collect();
    assert_eq!(
        ids,
        vec![own_steering],
        "the calling key's own row, not alice-curate's {held}"
    );
}

/// A held skill is offered to the key that wrote it and to no other key of
/// its person, the person's admin capacity included (ADR-0080 d14, d16).
#[tokio::test]
async fn a_held_skill_is_offered_to_its_authoring_key_and_no_other_key_of_its_person() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("alice"))
        .await
        .expect("the curation designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let skill = |idem: &str, name: &str, workspace: &str| SubmitRequest {
        on_similar: Default::default(),
        kind: MemoryKind::Skill,
        claim_key: None,
        format: Some("text/markdown".to_owned()),
        kind_fields: Some(oml_app::types::KindFields::Skill {
            name: name.to_owned(),
            description: "Cite every source.".to_owned(),
        }),
        ..submit(idem, "Cite every source, then check each.", Some(workspace))
    };
    app.submit_memory(Bearer::Session(&curate), &skill("s1", "cite", "universe"))
        .await
        .expect("alice-curate's held skill");
    app.submit_memory(Bearer::Session(&web), &skill("s2", "own", "alice"))
        .await
        .expect("alice-web's own held skill");
    let asked = oml_app::types::SkillRequest {
        workspace: Some(by_name("alice")),
        include_own_held: true,
        cursor: None,
    };
    let offered = app
        .skills(Bearer::Session(&web), &asked)
        .await
        .expect("the web key's skills");
    let names: Vec<&str> = offered.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["own"], "the calling key's own, not alice-curate's");
    match app.skills(Bearer::Session(&alice_admin), &asked).await {
        Ok(set) => assert!(
            set.skills.iter().all(|s| s.skill_name != "cite"),
            "{:?}",
            set.skills
        ),
        Err(e) => assert!(
            matches!(
                e,
                AppError::VerbCeiling { .. } | AppError::SessionKeyDenied { .. }
            ),
            "{e:?}"
        ),
    }
}

// -- mine, state lists and promoted_since (ADR-0083 d3, d14; #409) -----------

fn mine_listing(
    states: Vec<oml_app::types::AdminState>,
    kinds: Vec<MemoryKind>,
    promoted_since: Option<EventTime>,
) -> oml_app::app::WebListRequest {
    oml_app::app::WebListRequest {
        mine: true,
        states,
        kinds,
        promoted_since,
        limit: 50,
        ..oml_app::app::WebListRequest::default()
    }
}

async fn listed_ids(
    app: &TestApp,
    caller: &oml_app::app::Caller,
    req: &oml_app::app::WebListRequest,
) -> std::collections::BTreeSet<Uuid> {
    app.list_memories_with_own(caller, req)
        .await
        .expect("the listing")
        .items
        .iter()
        .map(|m| m.memory.memory_id)
        .collect()
}

/// `mine=true` from a person's session web key lists the rows of every key
/// of the person, in every state, and no scoped part: a `universe` tip the
/// merged listing serves is absent. `state` takes a comma list, `kind` a
/// comma list, `author` narrows to one own key, and `promoted_since`
/// narrows the promoted rows alone, the held ones staying whole (ADR-0083
/// d3, d14; ADR-0082 d8 item 3).
#[tokio::test]
async fn mine_lists_every_key_of_the_person_and_promoted_since_limits_only_promoted_rows() {
    use oml_app::types::AdminState;
    let store = MemStore::new();
    let clock = FixedClock::new();
    let app = App::new(
        store,
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let c = curated(&app, &boot).await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    clock.advance(60);
    let cut = oml_app::ports::Clock::now(&clock);
    let late = written(
        &app,
        &c.alice.value,
        &submit("late", "Releases tag from main.", None),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), late, Verdict::Approve, None)
        .await
        .expect("alice's review key approves in her root");
    let held = app
        .submit_memory(
            Bearer::Session(&web),
            &submit("held", "Typed in the console.", None),
        )
        .await
        .expect("the web key writes in its root")
        .receipt
        .memory_id;
    let steer = written(
        &app,
        &c.alice.value,
        &SubmitRequest {
            kind: MemoryKind::Steering,
            ..submit("steer", "Run the tests before a commit.", None)
        },
    )
    .await;

    let all = listed_ids(&app, &web, &mine_listing(Vec::new(), Vec::new(), None)).await;
    let expected: std::collections::BTreeSet<Uuid> =
        [c.source, late, held, steer].into_iter().collect();
    assert_eq!(all, expected, "every key of the person, no scoped part");
    let merged = listed_ids(
        &app,
        &web,
        &oml_app::app::WebListRequest {
            limit: 50,
            ..oml_app::app::WebListRequest::default()
        },
    )
    .await;
    assert!(
        merged.contains(&c.placed),
        "the merged listing has the scoped part"
    );

    let since = listed_ids(
        &app,
        &web,
        &mine_listing(
            vec![AdminState::Held, AdminState::Promoted],
            Vec::new(),
            Some(cut),
        ),
    )
    .await;
    let expected: std::collections::BTreeSet<Uuid> = [late, held, steer].into_iter().collect();
    assert_eq!(
        since, expected,
        "promoted_since drops the promoted row approved before it and leaves the held rows whole"
    );

    let steering = listed_ids(
        &app,
        &web,
        &mine_listing(
            Vec::new(),
            vec![MemoryKind::Steering, MemoryKind::Skill],
            None,
        ),
    )
    .await;
    assert_eq!(steering, [steer].into_iter().collect());

    let by_web = listed_ids(
        &app,
        &web,
        &oml_app::app::WebListRequest {
            author: web.key().name.clone(),
            ..mine_listing(Vec::new(), Vec::new(), None)
        },
    )
    .await;
    assert_eq!(by_web, [held].into_iter().collect(), "author narrows mine");
}

/// `mine=true` from a key no person's session serves lists that key's own
/// rows alone, as the own part of `with_own` does (ADR-0083 d14).
#[tokio::test]
async fn mine_from_a_key_no_session_serves_lists_that_key_alone() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let other = user_writer(&app, admin, "alice", "alice/desktop").await;
    let mine = written(&app, &agent.value, &submit("a1", "The agent's note.", None)).await;
    written(
        &app,
        &other.value,
        &submit("o1", "Another key's note.", None),
    )
    .await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    app.submit_memory(
        Bearer::Session(&web),
        &submit("w1", "The person's own note.", None),
    )
    .await
    .expect("the web key writes");
    let caller = app
        .caller(Bearer::from(agent.value.as_str()))
        .await
        .expect("the agent's caller");
    let listed = listed_ids(&app, &caller, &mine_listing(Vec::new(), Vec::new(), None)).await;
    assert_eq!(listed, [mine].into_iter().collect());
}

// -- same-person supersede (ADR-0082 d2, d8 item 2; #409) --------------------

fn supersede_req(idem: &str, target: Uuid, body: &str) -> SupersedeRequest {
    SupersedeRequest {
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
        kind_fields: None,
        valid_from: None,
        valid_until: None,
        anchor: None,
        format: None,
        title: None,
        origin: None,
        expected_version: 1,
    }
}

/// A person's session web key supersedes a served row their agent's key
/// wrote, the successor held; a served row no key of the person wrote, the
/// curator's in `universe`, stays `access.author_only` (ADR-0082 d2, d8
/// item 2).
#[tokio::test]
async fn a_session_web_key_supersedes_a_row_its_person_agent_wrote() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let c = curated(&app, &boot).await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let outcome = app
        .supersede(
            Bearer::Session(&web),
            &supersede_req("s1", c.source, "quartz resonators drift with heat and age"),
        )
        .await
        .expect("alice's web key revises her agent's row");
    let successor = app
        .get_memory(Bearer::Session(&web), outcome.receipt.memory_id)
        .await
        .expect("the author reads its successor");
    assert_eq!(successor.memory.status, MemoryStatus::Held);
    assert_eq!(successor.memory.replaces, Some(c.source));
    assert_eq!(successor.memory.author_key_id, web.key().key_id);
    let err = app
        .supersede(
            Bearer::Session(&web),
            &supersede_req("s2", c.placed, "quartz drifts"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::AuthorOnly), "{err:?}");
}

/// A key no session serves keeps the author-only rule: another writer key
/// of the same person supersedes nothing its sibling wrote.
#[tokio::test]
async fn an_agent_key_supersedes_no_row_another_key_of_its_person_wrote() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let c = curated(&app, &boot).await;
    let other = user_writer(&app, admin, "alice", "alice/desktop").await;
    let err = app
        .supersede(
            other.value.as_str(),
            &supersede_req("s1", c.source, "quartz resonators drift with heat and age"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::AuthorOnly), "{err:?}");
}

// -- a person's reviewer starts a claim (ADR-0082 d2, d8 item 5, d10; #409) --

/// A person's session reviewer key starts a new claim where it holds
/// reviewer and reader, a shared workspace included; the version is held
/// and author-only, and a tenant reviewer key, which no session serves,
/// keeps `access.verb_ceiling` (ADR-0082 d10).
#[tokio::test]
async fn a_session_reviewer_key_starts_a_held_claim_in_a_shared_workspace() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, _writer, bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    let id = app
        .submit_memory(
            Bearer::Session(&review),
            &submit("r1", "Releases freeze on Thursdays.", Some("team")),
        )
        .await
        .expect("alice's review key starts a claim in team")
        .receipt
        .memory_id;
    let row = app
        .get_memory(Bearer::Session(&review), id)
        .await
        .expect("its author reads it");
    assert_eq!(row.memory.status, MemoryStatus::Held);
    assert_eq!(row.memory.author_key_id, review.key().key_id);
    let err = app.get_memory(bob.value.as_str(), id).await.unwrap_err();
    assert!(
        matches!(err, AppError::NotFound),
        "held rows are author-only: {err:?}"
    );
    let tenant_reviewer = tenant_key(
        &app,
        admin,
        Role::Reviewer,
        "team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let err = app
        .submit_memory(
            tenant_reviewer.value.as_str(),
            &submit("t1", "A tenant reviewer's claim.", Some("team")),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

/// Inside its person's own root a session reviewer key starts no claim:
/// `<user>-web` writes there (ADR-0082 d2), so a start there is refused
/// `access.verb_ceiling` with its reason, journals nothing, and preview
/// answers the same refusal (ADR-0082 d10, note of 2026-11-19).
#[tokio::test]
async fn a_session_reviewer_key_starts_no_claim_in_its_persons_own_root() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let req = submit("r1", "Releases freeze on Thursdays.", Some("alice"));
    let err = app
        .submit_memory(Bearer::Session(&review), &req)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::ReviewKeyInOwnRoot),
        "the review key starts nothing in alice's root: {err:?}"
    );
    let preview = app
        .preview(
            Bearer::Session(&review),
            &oml_app::types::PreviewRequest::Submit(req),
        )
        .await
        .expect("a preview");
    assert!(
        matches!(preview.refusal, Some(AppError::ReviewKeyInOwnRoot)),
        "{:?}",
        preview.refusal
    );
    assert_eq!(
        store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refusal journals nothing"
    );
}

/// The app of `probe` under open sign-up into `tenant_id`, its accounts on
/// `quotas` (ADR-0071 d5).
fn metered(probe: TestApp, tenant_id: Uuid, quotas: oml_app::domain::signup::Quotas) -> TestApp {
    probe
        .with_signup(oml_app::types::SignupPolicy {
            mode: oml_app::domain::signup::SignupMode::Open,
            tenant_id,
            issuer: Some(name("root-admin")),
            terms_version: "2026-11-06".to_owned(),
            terms_url: "https://example.com/terms".to_owned(),
            privacy_url: "https://example.com/privacy".to_owned(),
            per_ip_per_hour: 100,
            quotas,
        })
        .with_quota_profiles(oml_app::types::QuotaProfiles::only(quotas))
}

/// A person's review key's write is charged to that person's account: a
/// claim it starts in a shared workspace counts against their memories, so
/// with a quota of two their web key writes one more and is refused the
/// next (ADR-0071 d1, d3; ADR-0082 d10, note of 2026-11-19).
#[tokio::test]
async fn a_persons_review_key_write_moves_their_usage() {
    use oml_app::domain::signup::{Quota, Quotas};
    let (probe, _store) = rig();
    let boot = bootstrap(&probe).await;
    let app = metered(
        probe,
        boot.tenant_id,
        Quotas::default().with(Quota::Memories, 2),
    );
    let admin = boot.admin_key.value.as_str();
    let (alice, review, _writer, _bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    app.submit_memory(
        Bearer::Session(&review),
        &submit("r1", "Releases freeze on Thursdays.", Some("team")),
    )
    .await
    .expect("alice's review key starts a claim in team");
    app.submit_memory(
        Bearer::Session(&web),
        &submit("w1", "Builds run on push.", Some("alice")),
    )
    .await
    .expect("alice's second memory");
    let err = app
        .submit_memory(
            Bearer::Session(&web),
            &submit("w2", "Tests run nightly.", Some("alice")),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::QuotaReached(r) if r.quota == Quota::Memories),
        "the review key's claim counts: {err:?}"
    );
}

/// A person's curate key's write is charged to no person: at their
/// memories quota of one, the curate key still starts a claim in
/// `universe`, and their account's meters stay where their own write left
/// them (ADR-0071 d1, operator's decision of 2026-11-19).
#[tokio::test]
async fn a_curate_key_write_moves_no_persons_usage_and_is_not_refused_by_their_quota() {
    use oml_app::domain::signup::{Quota, Quotas};
    let (probe, _store) = rig();
    let boot = bootstrap(&probe).await;
    let app = metered(
        probe,
        boot.tenant_id,
        Quotas::default().with(Quota::Memories, 1),
    );
    let admin = boot.admin_key.value.as_str();
    let (alice, _review, _writer, _bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("the curate designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let root = web.key().user.expect("alice-web is of alice's account");
    app.submit_memory(
        Bearer::Session(&web),
        &submit("w1", "Builds run on push.", Some("alice")),
    )
    .await
    .expect("alice's one memory");
    let before = app.usage_of(boot.tenant_id, root).await.expect("usage");
    app.submit_memory(
        Bearer::Session(&curate),
        &submit("c1", "Quartz resonators drift with heat.", Some("universe")),
    )
    .await
    .expect("the curate key's claim is no write of alice's account");
    let after = app.usage_of(boot.tenant_id, root).await.expect("usage");
    assert_eq!(
        format!("{:?}", after.meters),
        format!("{:?}", before.meters),
        "curation moves no meter of alice's"
    );
}

/// A person's review key is held to that person's limits wherever it
/// writes: past their memories quota its new claim in a shared workspace
/// is refused `limit.quota`, and past their monthly writes its proposal is
/// too, journalling nothing (ADR-0071 d3; ADR-0082 d10, note of
/// 2026-11-19).
#[tokio::test]
async fn a_persons_review_key_past_their_quota_is_refused_limit_quota_for_a_claim_and_a_proposal() {
    use oml_app::domain::signup::{Quota, Quotas};
    let (probe, store) = rig();
    let boot = bootstrap(&probe).await;
    let app = metered(
        probe,
        boot.tenant_id,
        Quotas::default()
            .with(Quota::Memories, 1)
            .with(Quota::WritesPerMonth, 2),
    );
    let admin = boot.admin_key.value.as_str();
    let (alice, review, _writer, bob) = team_with_alices_session_and_bobs_writer(&app, admin).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let own = app
        .submit_memory(
            Bearer::Session(&web),
            &submit("w1", "Builds run on push.", Some("alice")),
        )
        .await
        .expect("alice's one memory")
        .receipt
        .memory_id;
    let team = written(
        &app,
        &bob.value,
        &submit("b1", "Team ships on Fridays.", Some("team")),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), team, Verdict::Approve, None)
        .await
        .expect("alice approves bob's row");
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .submit_memory(
            Bearer::Session(&review),
            &submit("r1", "Releases freeze on Thursdays.", Some("team")),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::QuotaReached(r) if r.quota == Quota::Memories),
        "past alice's memories: {err:?}"
    );
    assert_eq!(
        store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refusal journals nothing"
    );
    // Alice's web key revises her own row: her second write this month.
    app.post_verdict(Bearer::Session(&review), own, Verdict::Approve, None)
        .await
        .expect("alice approves her own row in her root");
    app.supersede(
        Bearer::Session(&web),
        &supersede_req("w2", own, "Builds run on every push."),
    )
    .await
    .expect("alice's second write");
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .supersede(
            Bearer::Session(&review),
            &supersede_req("r2", team, "Team ships on Thursdays."),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::QuotaReached(r) if r.quota == Quota::WritesPerMonth),
        "past alice's monthly writes: {err:?}"
    );
    assert_eq!(
        store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refusal journals nothing"
    );
}

/// `mine=true` from a person's web key lists the claim their review key
/// started in a shared workspace and the proposal it made there, the web
/// key reads and withdraws that claim, and the review key's own set holds
/// the web key's held row; a linked tenant key's row stays out of both
/// (ADR-0083 d3, d13, d14; ADR-0084 I6).
#[tokio::test]
async fn mine_lists_the_rows_a_persons_review_key_wrote_and_the_web_key_withdraws_them() {
    use oml_app::types::AdminState;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (alice, review, linked, bob) = team_with_alices_session_and_bobs_writer(&app, admin).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let started = app
        .submit_memory(
            Bearer::Session(&review),
            &submit("r1", "Releases freeze on Thursdays.", Some("team")),
        )
        .await
        .expect("alice's review key starts a claim in team")
        .receipt
        .memory_id;
    let team = written(
        &app,
        &bob.value,
        &submit("b1", "Team ships on Fridays.", Some("team")),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), team, Verdict::Approve, None)
        .await
        .expect("alice approves bob's row");
    let proposed = app
        .supersede(
            Bearer::Session(&review),
            &supersede_req("r2", team, "Team ships on Thursdays."),
        )
        .await
        .expect("alice's review key proposes")
        .receipt
        .memory_id;
    let by_linked = written(
        &app,
        &linked.value,
        &submit("l1", "A linked write.", Some("team")),
    )
    .await;
    let own = app
        .submit_memory(
            Bearer::Session(&web),
            &submit("w1", "Typed in the console.", Some("alice")),
        )
        .await
        .expect("the web key writes in its root")
        .receipt
        .memory_id;
    let mine = listed_ids(
        &app,
        &web,
        &mine_listing(vec![AdminState::Held], Vec::new(), None),
    )
    .await;
    assert!(mine.contains(&started), "the review key's claim: {mine:?}");
    assert!(
        mine.contains(&proposed),
        "the review key's proposal: {mine:?}"
    );
    assert!(mine.contains(&own));
    assert!(
        !mine.contains(&by_linked),
        "never a linked tenant key's row"
    );
    let reviews = listed_ids(
        &app,
        &review,
        &mine_listing(vec![AdminState::Held], Vec::new(), None),
    )
    .await;
    assert!(
        reviews.contains(&own),
        "the review key's own set holds the web key's"
    );
    assert!(!reviews.contains(&by_linked));
    app.get_memory(Bearer::Session(&web), started)
        .await
        .expect("the web key reads its person's held claim");
    let (receipt, _) = app
        .withdraw(Bearer::Session(&web), &withdraw_req("x1", started))
        .await
        .expect("the web key withdraws it");
    assert_eq!(receipt.state, "withdrawn");
}

/// The claim a person's session reviewer key started is judged by no key of
/// that person outside their root: the key itself is in its lineage, and
/// the person's linked reviewer key is refused `same_person`; another
/// person's reviewer approves it (ADR-0082 d7, d10).
#[tokio::test]
async fn a_session_reviewers_claim_is_judged_by_no_key_of_its_person_outside_their_root() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, _writer, _bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    let id = app
        .submit_memory(
            Bearer::Session(&review),
            &submit("r1", "Releases freeze on Thursdays.", Some("team")),
        )
        .await
        .expect("alice's review key starts a claim in team")
        .receipt
        .memory_id;
    let err = app
        .post_verdict(Bearer::Session(&review), id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(
                oml_app::domain::VerdictError::PrincipalInLineage(_)
                    | oml_app::domain::VerdictError::KeyInLineage(_)
            )
        ),
        "{err:?}"
    );
    let ops = console_admin(&app, admin, "ops-two").await;
    let linked = person_tenant_key(
        &app,
        admin,
        "alice/team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    link_accepted(&app, &store, &ops, linked.key_id, "alice").await;
    let err = app
        .post_verdict(linked.value.as_str(), id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(same_person(&err), "{err:?}");
    let other = person_tenant_key(
        &app,
        admin,
        "bob/team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let outcome = app
        .post_verdict(other.value.as_str(), id, Verdict::Approve, None)
        .await
        .expect("another person approves");
    assert!(!outcome.same_user);
}

// -- approved_by_kind (ADR-0082 d8 item 7, d10; #409) ------------------------

/// The workspace read counts the approved claims on the node by kind, one
/// per claim: a claim whose approved tip has a held successor counts once,
/// a retired claim counts nothing, a held claim counts nothing, and a kind
/// with no approved claim is absent (ADR-0082 d10).
#[tokio::test]
async fn approved_by_kind_counts_each_approved_claim_once_and_no_retired_or_held_one() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let approve_as_person = |id: Uuid| {
        let review = &review;
        let app = &app;
        async move {
            app.post_verdict(Bearer::Session(review), id, Verdict::Approve, None)
                .await
                .expect("approved");
        }
    };
    let a = written(
        &app,
        &agent.value,
        &submit("a", "Builds run on push.", None),
    )
    .await;
    approve_as_person(a).await;
    app.supersede(
        Bearer::Session(&web),
        &supersede_req("a2", a, "Builds run on every push."),
    )
    .await
    .expect("a held successor");
    let b = written(
        &app,
        &agent.value,
        &SubmitRequest {
            kind: MemoryKind::Steering,
            ..submit("b", "Run the tests before a commit.", None)
        },
    )
    .await;
    approve_as_person(b).await;
    let c = written(&app, &agent.value, &submit("c", "An old practice.", None)).await;
    approve_as_person(c).await;
    let retirement = app
        .supersede(
            agent.value.as_str(),
            &SupersedeRequest {
                retirement: true,
                ..supersede_req("c2", c, "No longer done.")
            },
        )
        .await
        .expect("a retirement")
        .receipt
        .memory_id;
    approve_as_person(retirement).await;
    written(&app, &agent.value, &submit("d", "Still held.", None)).await;

    let info = app
        .workspace_info(agent.value.as_str(), Some(by_name("alice")))
        .await
        .expect("the workspace read");
    assert_eq!(
        info.approved_by_kind,
        vec![(MemoryKind::Memory, 1), (MemoryKind::Steering, 1)]
    );
}

// -- preview (ADR-0082 d5, d8 item 1, d10; #409) -----------------------------

/// The journal's length, the account's meters and the person's own rows:
/// what a write would move.
async fn written_state(
    app: &TestApp,
    store: &MemStore,
    tenant: Uuid,
    root: Uuid,
    web: &oml_app::app::Caller,
) -> (
    usize,
    oml_app::types::UserUsage,
    std::collections::BTreeSet<Uuid>,
) {
    let events = store
        .events_range(tenant, 1, 100_000)
        .await
        .expect("journal")
        .len();
    let usage = store
        .user_usage(
            tenant,
            root,
            &EventTime::parse("2026-10-29T13:00:00.000000Z").expect("an instant"),
        )
        .await
        .expect("usage");
    let rows = listed_ids(app, web, &mine_listing(Vec::new(), Vec::new(), None)).await;
    (events, usage, rows)
}

/// A preview of a submit and of a supersession answers what capture would
/// decide, the scan's findings, the budget and whether a person must
/// approve, and journals, holds, records and meters nothing: the journal,
/// the meters and the rows are unchanged, and the same idempotency key
/// then captures a new version rather than replaying (ADR-0082 d5, d10;
/// ADR-0071 d2).
#[tokio::test]
async fn preview_writes_nothing_and_meters_nothing() {
    use oml_app::types::PreviewRequest;
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let served = written(
        &app,
        &agent.value,
        &submit("a", "Builds run on push.", None),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), served, Verdict::Approve, None)
        .await
        .expect("approved");
    let root = app
        .workspace_info(agent.value.as_str(), Some(by_name("alice")))
        .await
        .expect("the root")
        .workspace
        .workspace_id;
    let before = written_state(&app, &store, boot.tenant_id, root, &web).await;

    let body = "Deploys wait for [needs-person] a green build.";
    let new = submit("p1", body, None);
    let preview = app
        .preview(Bearer::Session(&web), &PreviewRequest::Submit(new.clone()))
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    assert!(!preview.findings.is_empty(), "the scan's hold is a finding");
    assert!(!preview.needs_person);
    assert_eq!(preview.body_bytes, body.len() as u64);
    assert_eq!(
        preview.budget_tokens,
        oml_app::domain::budget::budget_tokens(body.len() as u64)
    );
    let preview = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Supersede(supersede_req("p2", served, "Builds run on every push.")),
        )
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);

    assert_eq!(
        written_state(&app, &store, boot.tenant_id, root, &web).await,
        before,
        "no event, no meter, no row"
    );
    let outcome = app
        .submit_memory(Bearer::Session(&web), &new)
        .await
        .expect("the write the preview described");
    assert!(!outcome.replayed, "the preview recorded no idempotency key");
}

/// Preview answers, as its refusal, the refusal submit or supersede would
/// answer, the same error for the same body: a validation, the scan's
/// veto, a version conflict, and an authority refusal, which a transport
/// answers as its error (ADR-0082 d10).
#[tokio::test]
async fn preview_answers_the_refusal_submit_would_answer() {
    use oml_app::types::PreviewRequest;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = user_writer(&app, admin, "bob", "bob/laptop").await;
    let review = user_reviewer(&app, admin, "alice", "alice/review").await;
    let served = written(
        &app,
        &agent.value,
        &submit("a", "Builds run on push.", None),
    )
    .await;
    approve(&app, &review.value, served).await;

    let submits = [
        (
            agent.value.as_str(),
            SubmitRequest {
                claim_key: Some("auto-mine".to_owned()),
                ..submit("v1", "A sent derived key.", None)
            },
        ),
        (
            agent.value.as_str(),
            submit("v2", "-----BEGIN PRIVATE KEY----- abc", None),
        ),
        (
            bob.value.as_str(),
            submit("v3", "Into another root.", Some("alice")),
        ),
    ];
    for (key, req) in submits {
        let preview = app
            .preview(key, &PreviewRequest::Submit(req.clone()))
            .await
            .expect("a preview");
        let submitted = app.submit_memory(key, &req).await.unwrap_err();
        assert_eq!(
            format!("{:?}", preview.refusal.expect("a refusal")),
            format!("{submitted:?}")
        );
    }
    let conflict = SupersedeRequest {
        expected_version: 2,
        ..supersede_req("c1", served, "Builds run on every push.")
    };
    let preview = app
        .preview(
            agent.value.as_str(),
            &PreviewRequest::Supersede(conflict.clone()),
        )
        .await
        .expect("a preview");
    let superseded = app
        .supersede(agent.value.as_str(), &conflict)
        .await
        .unwrap_err();
    assert!(
        matches!(superseded, AppError::VersionConflict { current: 1 }),
        "{superseded:?}"
    );
    assert_eq!(
        format!("{:?}", preview.refusal.expect("a refusal")),
        format!("{superseded:?}")
    );
}

/// A skill's preview names the command it would be offered as and the
/// same-named skill it shadows along its chain (ADR-0080 d5; ADR-0082 d5).
#[tokio::test]
async fn a_skill_preview_with_a_shadowing_name_answers_offered_as_and_shadows() {
    use oml_app::types::PreviewRequest;
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    app.create_workspace(agent.value.as_str(), &name("proj"), None, None)
        .await
        .expect("a workspace under alice's root");
    let skill = |idem: &str, workspace: &str| SubmitRequest {
        kind: MemoryKind::Skill,
        claim_key: None,
        format: Some("text/markdown".to_owned()),
        kind_fields: Some(oml_app::types::KindFields::Skill {
            name: "cite".to_owned(),
            description: "Cite every source.".to_owned(),
        }),
        ..submit(idem, "Cite every source, then check each.", Some(workspace))
    };
    let root_skill = written(&app, &agent.value, &skill("s1", "alice")).await;
    app.post_verdict(Bearer::Session(&review), root_skill, Verdict::Approve, None)
        .await
        .expect("alice approves her skill");
    let head = store
        .events_range(boot.tenant_id, 1, 100_000)
        .await
        .expect("journal")
        .len();
    let preview = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Submit(skill("s2", "proj")),
        )
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    assert_eq!(preview.offered_as.as_deref(), Some("cite"));
    assert!(preview.needs_person, "a skill needs a person's verdict");
    assert_eq!(
        preview.shadows,
        vec![oml_app::types::SkillShadow {
            workspace_path: "universe.alice".to_owned(),
            shadowed_by: false,
        }]
    );
    assert_eq!(
        store
            .events_range(boot.tenant_id, 1, 100_000)
            .await
            .expect("journal")
            .len(),
        head,
        "the preview journalled nothing"
    );
}

/// A guardrail's preview answers its rule in canonical form and the set
/// size an agent at its workspace loads once it is approved: one more for
/// a new rule, one fewer for the retirement of a rule in force (ADR-0037
/// d7; ADR-0082 d5).
#[tokio::test]
async fn a_guardrail_preview_answers_its_canonical_rule_and_the_set_size_after_it() {
    use oml_app::types::PreviewRequest;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let in_force = written(
        &app,
        &agent.value,
        &guardrail("g1", "Never force-push.", Some("alice")),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), in_force, Verdict::Approve, None)
        .await
        .expect("alice approves her guardrail");
    let rule = serde_json::json!({
        "effect": "deny", "tool": "shell", "command": ["git", "push", "*"], "rule": "oml-gr/1",
    });
    let preview = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Submit(SubmitRequest {
                rule: Some(rule),
                ..guardrail("g2", "Never push without review.", Some("alice"))
            }),
        )
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    let canonical = preview.rule.expect("the canonical rule");
    assert_eq!(canonical["rule"], "oml-gr/1");
    assert_eq!(canonical["tool"], "shell");
    assert_eq!(preview.set_after, Some(2));
    assert!(preview.needs_person);
    let retire = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Supersede(SupersedeRequest {
                retirement: true,
                ..supersede_req("g3", in_force, "No longer needed.")
            }),
        )
        .await
        .expect("a preview");
    assert!(retire.refusal.is_none(), "{:?}", retire.refusal);
    assert_eq!(retire.set_after, Some(0));
}

/// A stale edit of a guardrail with no `kind` still says a person must
/// approve it beside its `submission.version_conflict`: the facts of the
/// version it replaces are read before the version checks (ADR-0082 d5;
/// the review of PR #494, L2).
#[tokio::test]
async fn a_stale_guardrail_edit_preview_says_it_needs_a_person_beside_its_conflict() {
    use oml_app::types::PreviewRequest;
    let (app, web, id) = one_guardrail_in_force().await;
    let preview = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Supersede(SupersedeRequest {
                severity: Some(Severity::Must),
                expected_version: 2,
                ..supersede_req("g2", id, "Never force-push to main.")
            }),
        )
        .await
        .expect("a preview");
    assert!(
        matches!(
            preview.refusal,
            Some(AppError::VersionConflict { current: 1 })
        ),
        "{:?}",
        preview.refusal
    );
    assert!(preview.needs_person, "a guardrail needs a person's verdict");
}

/// A key that writes a workspace but does not read it previews a
/// guardrail as submit would capture it, with no set size, which it may
/// not read (ADR-0082 d5, d11; the review of PR #494, L3).
#[tokio::test]
async fn a_writer_that_cannot_read_its_workspace_previews_a_guardrail_with_no_set_size() {
    use oml_app::types::PreviewRequest;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    app.create_workspace(admin, &name("team"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    let writer = tenant_key(
        &app,
        admin,
        Role::Submitter,
        "team-writer",
        vec![grant(by_name("team"), Role::Submitter)],
    )
    .await;
    let req = guardrail("g1", "Never force-push.", Some("team"));
    let preview = app
        .preview(writer.value.as_str(), &PreviewRequest::Submit(req.clone()))
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    assert_eq!(preview.set_after, None);
    let written = app
        .submit_memory(writer.value.as_str(), &req)
        .await
        .expect("submit captures it");
    assert_eq!(written.receipt.state, "held");
}

/// A guardrail submitted with a claim key carries it, as a document's
/// named key does, and one sent without carries the server's `auto-` key
/// (ADR-0082 d4, amended 2026-11-19; ADR-0081 d2; ADR-0039 d6).
#[tokio::test]
async fn a_guardrail_keeps_the_claim_key_it_is_sent_and_derives_one_without() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let named = app
        .submit_memory(
            Bearer::Session(&web),
            &SubmitRequest {
                claim_key: Some("no-force-push".to_owned()),
                ..guardrail("g1", "Never force-push.", Some("alice"))
            },
        )
        .await
        .expect("a named guardrail");
    assert_eq!(named.receipt.claim_key, "no-force-push");
    let unnamed = app
        .submit_memory(
            Bearer::Session(&web),
            &SubmitRequest {
                claim_key: None,
                ..guardrail("g2", "Never push to main.", Some("alice"))
            },
        )
        .await
        .expect("an unnamed guardrail");
    assert!(
        unnamed.receipt.claim_key.starts_with("auto-"),
        "{}",
        unnamed.receipt.claim_key
    );
}

/// A person's web key supersedes a row their linked tenant key wrote in
/// their root, read the one way `same_user` reads it, and the successor
/// is held (ADR-0082 d2, d8 item 2; ADR-0085 d16; the review of PR #494,
/// L7).
#[tokio::test]
async fn a_persons_web_key_supersedes_their_linked_tenant_keys_row_held() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    let alice = signed_in(&app, admin, "alice", false).await;
    let linked = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "alice/desk",
                    vec![
                        grant(by_name("alice"), Role::Submitter),
                        grant(by_name("alice"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("alice's tenant writer key");
    link_accepted(&app, &store, &ops, linked.key_id, "alice").await;
    let id = written(
        &app,
        &linked.value,
        &submit("l1", "Builds run on push.", Some("alice")),
    )
    .await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    app.post_verdict(Bearer::Session(&review), id, Verdict::Approve, None)
        .await
        .expect("alice approves it in her root");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let successor = app
        .supersede(
            Bearer::Session(&web),
            &supersede_req("w1", id, "Builds run on every push."),
        )
        .await
        .expect("the web key supersedes its person's linked key's row");
    assert_eq!(successor.receipt.state, "held");
}

/// Alice's web and review session keys, with one approved guardrail in
/// force in her root: (app, web, the guardrail's id).
async fn one_guardrail_in_force() -> (TestApp, oml_app::app::Caller, Uuid) {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let agent = user_writer(&app, admin, "alice", "alice/laptop").await;
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let id = written(
        &app,
        &agent.value,
        &guardrail("g1", "Never force-push.", Some("alice")),
    )
    .await;
    app.post_verdict(Bearer::Session(&review), id, Verdict::Approve, None)
        .await
        .expect("alice approves her guardrail");
    (app, web, id)
}

async fn set_after(
    app: &TestApp,
    web: &oml_app::app::Caller,
    req: oml_app::types::PreviewRequest,
) -> Option<usize> {
    let preview = app
        .preview(Bearer::Session(web), &req)
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    preview.set_after
}

/// A new rule's preview adds one to the set in force (ADR-0082 d11).
#[tokio::test]
async fn a_new_guardrails_preview_adds_one_to_the_set_size() {
    let (app, web, _) = one_guardrail_in_force().await;
    let req = oml_app::types::PreviewRequest::Submit(guardrail(
        "g2",
        "Never push without review.",
        Some("alice"),
    ));
    assert_eq!(set_after(&app, &web, req).await, Some(2));
}

/// An edit of a rule in force keeps the set's size (ADR-0082 d11).
#[tokio::test]
async fn an_edit_of_a_guardrail_in_force_keeps_the_set_size() {
    let (app, web, id) = one_guardrail_in_force().await;
    let req = oml_app::types::PreviewRequest::Supersede(SupersedeRequest {
        severity: Some(Severity::Must),
        ..supersede_req("g2", id, "Never force-push to main.")
    });
    assert_eq!(set_after(&app, &web, req).await, Some(1));
}

/// A retirement of a rule in force takes one from the set (ADR-0082 d11).
#[tokio::test]
async fn a_retirement_of_a_guardrail_in_force_takes_one_from_the_set_size() {
    let (app, web, id) = one_guardrail_in_force().await;
    let req = oml_app::types::PreviewRequest::Supersede(SupersedeRequest {
        retirement: true,
        ..supersede_req("g2", id, "No longer needed.")
    });
    assert_eq!(set_after(&app, &web, req).await, Some(0));
}

/// A skill's preview names only the same-named skills the key reads: a
/// key granted on `team.sub` alone is told nothing of `team`'s skill, which
/// a key that reads `team` is told it shadows (ADR-0082 d11).
#[tokio::test]
async fn a_skill_preview_never_names_a_skill_the_key_cannot_read() {
    use oml_app::types::PreviewRequest;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    app.create_workspace(admin, &name("team"), Some(by_name("universe")), None)
        .await
        .expect("team");
    let sub = app
        .create_workspace(admin, &name("sub"), Some(by_name("team")), None)
        .await
        .expect("team.sub")
        .workspace
        .workspace_id
        .to_string();
    let rw = |node: &str| {
        vec![
            grant(by_name(node), Role::Submitter),
            grant(by_name(node), Role::Reader),
        ]
    };
    let team_writer = tenant_key(&app, admin, Role::Contributor, "team/writer", rw("team")).await;
    let sub_writer = tenant_key(&app, admin, Role::Contributor, "sub/writer", rw(&sub)).await;
    let reviewer = person_tenant_key(
        &app,
        admin,
        "carol/team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    // A person's reviewer key counts as that person, as an instruction
    // verdict needs (ADR-0097 d12).
    counted::link_to(&app, admin, reviewer.key_id, "carol").await;
    let skill = |idem: &str, workspace: &str| SubmitRequest {
        kind: MemoryKind::Skill,
        claim_key: None,
        format: Some("text/markdown".to_owned()),
        kind_fields: Some(oml_app::types::KindFields::Skill {
            name: "cite".to_owned(),
            description: "Cite every source.".to_owned(),
        }),
        ..submit(idem, "Cite every source, then check each.", Some(workspace))
    };
    let id = written(&app, &team_writer.value, &skill("s1", "team")).await;
    approve(&app, &reviewer.value, id).await;

    let shadows = |key: String| {
        let app = &app;
        let req = PreviewRequest::Submit(skill("s2", &sub));
        async move {
            let preview = app.preview(key.as_str(), &req).await.expect("a preview");
            assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
            preview.shadows
        }
    };
    assert_eq!(
        shadows(team_writer.value.clone()).await,
        vec![oml_app::types::SkillShadow {
            workspace_path: "universe.team".to_owned(),
            shadowed_by: false,
        }]
    );
    assert!(
        shadows(sub_writer.value.clone()).await.is_empty(),
        "team's skill is not named to a key that cannot read team"
    );
}

/// The verbs a key lists on a workspace are the verbs it may use there: a
/// person's session reviewer key lists `remember` where it holds reviewer
/// and reader outside its person's root, and its submit is held, and none
/// in that root, where its submit is refused; a tenant reviewer key lists
/// no `remember`, and its submit is `access.verb_ceiling` (ADR-0082 d11;
/// d10, note of 2026-11-19).
#[tokio::test]
async fn a_session_reviewer_lists_remember_where_it_may_submit_and_a_tenant_reviewer_does_not() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (review, _writer, _bob) = team_with_alices_reviewer_and_bobs_writer(&app, admin).await;
    let tenant_reviewer = tenant_key(
        &app,
        admin,
        Role::Reviewer,
        "team-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let verbs = app
        .workspace_info(Bearer::Session(&review), Some(by_name("team")))
        .await
        .expect("the workspace read")
        .my_effective_verbs;
    assert!(verbs.contains(&"remember"), "{verbs:?}");
    let written = app
        .submit_memory(
            Bearer::Session(&review),
            &submit("r1", "Releases freeze on Thursdays.", Some("team")),
        )
        .await
        .expect("its submit is held");
    assert_eq!(written.receipt.state, "held");
    let verbs = app
        .workspace_info(Bearer::Session(&review), Some(by_name("alice")))
        .await
        .expect("the workspace read")
        .my_effective_verbs;
    assert!(
        !verbs.contains(&"remember"),
        "not in alice's root: {verbs:?}"
    );

    let verbs = app
        .workspace_info(tenant_reviewer.value.as_str(), Some(by_name("team")))
        .await
        .expect("the workspace read")
        .my_effective_verbs;
    assert!(!verbs.contains(&"remember"), "{verbs:?}");
    let err = app
        .submit_memory(
            tenant_reviewer.value.as_str(),
            &submit("t1", "A tenant reviewer's claim.", Some("team")),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

/// The To do counts read's `review` is the length of the held listing it
/// counts, as the person's reviewer key reads it, across every workspace
/// and under a workspace filter, and counts no row the listing would not
/// serve: alice's own rows outside her root (ADR-0083 d2, d11, d14).
#[tokio::test]
async fn todo_counts_equal_the_lengths_of_the_lists_they_count() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (alice, review, writer, bob) = team_with_alices_session_and_bobs_writer(&app, admin).await;
    for n in 0..3 {
        written(
            &app,
            &writer.value,
            &submit(
                &format!("a{n}"),
                &format!("Alice's note {n}."),
                Some("team"),
            ),
        )
        .await;
    }
    for n in 0..2 {
        written(
            &app,
            &bob.value,
            &submit(&format!("b{n}"), &format!("Bob's note {n}."), Some("team")),
        )
        .await;
    }
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    for workspace in [None, Some(by_name("team"))] {
        let listed = app
            .review_held(
                Bearer::Session(&review),
                &oml_app::types::HeldListingRequest {
                    workspace: workspace.clone(),
                    ..held_request(200, None)
                },
            )
            .await
            .expect("the listing");
        let counts = app
            .todo_counts(Bearer::Session(&web), workspace.as_ref())
            .await
            .expect("the counts");
        assert_eq!(listed.items.len(), 2, "bob's rows alone");
        assert_eq!(counts.review, listed.items.len() as u64, "{workspace:?}");
        assert!(!counts.truncated);
    }
}

/// Past the cap a To do count answers the cap with `truncated`, read across
/// more than one page of the held listing (ADR-0083 d2, d11; the review of
/// PR #494, L7).
#[tokio::test]
async fn todo_counts_past_the_cap_answer_the_cap_with_truncated_across_pages() {
    use oml_app::types::{HELD_PAGE_MAX, TODO_COUNT_CAP};
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (alice, _review, _writer, bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    let copies = u32::try_from(TODO_COUNT_CAP).expect("a small cap");
    assert!(copies as usize + 1 > HELD_PAGE_MAX);
    // One held row and its copies, each a claim of its own, seeded with no
    // event as a timing test seeds a large workspace.
    let held = written(&app, &bob.value, &submit("b0", "Bob's note.", Some("team"))).await;
    store.seed_copies(boot.tenant_id, held, copies);
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let counts = app
        .todo_counts(Bearer::Session(&web), None)
        .await
        .expect("the counts");
    assert_eq!(counts.review, TODO_COUNT_CAP);
    assert!(counts.truncated);
}

/// A To do count stops after reading [`TODO_SCAN_ROWS_MAX`] rows of the
/// held listing, counted or not, and says so with `truncated`: rows the
/// store answers and the core's own check drops (here queued rows no
/// longer held, as a regressed store would answer them) are read and never
/// counted, so they cannot make the badge's read unbounded (ADR-0083 d11,
/// d16; the review of PR #494, L4).
#[tokio::test]
async fn todo_counts_stop_after_their_scan_bound_with_truncated() {
    use oml_app::types::TODO_SCAN_ROWS_MAX;
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (alice, _review, _writer, bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    let held = written(&app, &bob.value, &submit("b0", "Bob's note.", Some("team"))).await;
    let copies = store.seed_copies(
        boot.tenant_id,
        held,
        u32::try_from(TODO_SCAN_ROWS_MAX).expect("a small bound"),
    );
    for id in copies {
        store.set_status(boot.tenant_id, id, MemoryStatus::Rejected);
    }
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let counts = app
        .todo_counts(Bearer::Session(&web), None)
        .await
        .expect("the counts");
    assert_eq!(counts.review, 1, "bob's one held row");
    assert!(counts.truncated, "the read stopped at its bound");
}

/// The administration To do counts answer only a person's admin session
/// key: `<user>-curate`, also of the admin role, and a tenant admin key are
/// refused `access.verb_ceiling` (ADR-0083 d11; the review of PR #494, L5).
#[tokio::test]
async fn admin_todo_counts_answer_only_a_persons_admin_session_key() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("universe"))
        .await
        .expect("the curation designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    app.admin_todo_counts(Bearer::Session(&alice_admin))
        .await
        .expect("alice-admin reads the counts");
    let err = app
        .admin_todo_counts(Bearer::Session(&curate))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let err = app.admin_todo_counts(admin).await.unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

/// A workspace the person's reviewer key cannot read contributes zero and
/// is not named: filtered to it the count is 0, not a refusal; across
/// every workspace its rows are not counted; and a person whose reviewer
/// key holds no grant counts 0 (ADR-0083 d11, d14).
#[tokio::test]
async fn todo_counts_never_count_an_unreadable_workspace() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (alice, _review, _writer, bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    app.create_workspace(admin, &name("other"), Some(by_name("universe")), None)
        .await
        .expect("a second shared workspace");
    let elsewhere = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "bob/other",
                    vec![
                        grant(by_name("other"), Role::Submitter),
                        grant(by_name("other"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("bob's writer on other");
    written(
        &app,
        &elsewhere.value,
        &submit("o1", "Held where alice cannot review.", Some("other")),
    )
    .await;
    written(&app, &bob.value, &submit("t1", "Bob's note.", Some("team"))).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let every = app
        .todo_counts(Bearer::Session(&web), None)
        .await
        .expect("every workspace");
    assert_eq!(every.review, 1, "team's row alone");
    let other = app
        .todo_counts(Bearer::Session(&web), Some(&by_name("other")))
        .await
        .expect("an unreadable workspace counts, never refuses");
    assert_eq!(other.review, 0);
    let missing = app
        .todo_counts(Bearer::Session(&web), Some(&by_name("no-such-place")))
        .await
        .expect("a workspace that does not exist answers the same");
    assert_eq!(missing.review, 0);
    let carol = signed_in(&app, admin, "carol", false).await;
    let carol_web = app
        .web_caller(&carol, Capacity::Web)
        .await
        .expect("carol-web");
    let none = app
        .todo_counts(Bearer::Session(&carol_web), None)
        .await
        .expect("no reviewer grant");
    assert_eq!(none.review, 0);
}

/// Only a person's web session key reads the counts: its reviewer key's
/// own caller, or any other key, is refused before anything is counted
/// (ADR-0083 d11).
#[tokio::test]
async fn todo_counts_answer_only_a_persons_web_session_key() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (_alice, review, _writer, bob) =
        team_with_alices_session_and_bobs_writer(&app, admin).await;
    for bearer in [Bearer::Session(&review), Bearer::Key(bob.value.as_str())] {
        let err = app.todo_counts(bearer, None).await.unwrap_err();
        assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    }
}

/// The admin search's kind list narrows its rows to those kinds, and an
/// empty list narrows nothing (ADR-0083 d5; ADR-0082 d8 item 3).
#[tokio::test]
async fn the_admin_search_serves_only_the_kinds_its_kind_list_names() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (_, _review, _writer, bob) = team_with_alices_session_and_bobs_writer(&app, admin).await;
    let note = written(
        &app,
        &bob.value,
        &submit("k1", "A plain note.", Some("team")),
    )
    .await;
    let steering = written(
        &app,
        &bob.value,
        &SubmitRequest {
            kind: MemoryKind::Steering,
            ..submit("k2", "Cite every source.", Some("team"))
        },
    )
    .await;
    // The admin read needs a person-linked admin key (ADR-0097 d16).
    counted::admin_counts(&app, admin).await;
    let investigation = app
        .open_investigation(admin, "the kinds filter")
        .await
        .expect("an investigation")
        .investigation_id;
    let search = |kinds: Vec<MemoryKind>| oml_app::app::AdminSearchRequest {
        query: None,
        workspace: Some(by_name("team")),
        state: None,
        origin: None,
        author: None,
        kinds,
        after: None,
        limit: 50,
        investigation: Some(investigation),
    };
    let ids = |page: oml_app::app::AdminPage| -> Vec<Uuid> {
        page.items.iter().map(|m| m.memory.memory_id).collect()
    };
    let only = app
        .admin_search_filtered(admin, &search(vec![MemoryKind::Steering]))
        .await
        .expect("the steering alone");
    assert_eq!(ids(only), [steering]);
    let both = app
        .admin_search_filtered(
            admin,
            &search(vec![MemoryKind::Memory, MemoryKind::Steering]),
        )
        .await
        .expect("both kinds");
    assert_eq!(ids(both).len(), 2);
    let any = app
        .admin_search_filtered(admin, &search(Vec::new()))
        .await
        .expect("no kind list");
    let any = ids(any);
    assert!(any.contains(&note) && any.contains(&steering), "{any:?}");
}

/// A document's preview answers its passages as capture would cut them,
/// each by its fragment and its lines, and a preview of any other kind
/// answers none (ADR-0082 d5; ADR-0081 d3; #409).
#[tokio::test]
async fn a_document_preview_answers_its_passages_by_fragment_and_lines() {
    use oml_app::types::PreviewRequest;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", false).await;
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let document = SubmitRequest {
        kind: MemoryKind::Document,
        claim_key: Some("doc/runbook".to_owned()),
        format: Some("text/markdown".to_owned()),
        ..submit(
            "d1",
            "# Runbook\n\nStart here.\n\n## Deploy\n\nRun the deployer.\n",
            Some("alice"),
        )
    };
    let preview = app
        .preview(Bearer::Session(&web), &PreviewRequest::Submit(document))
        .await
        .expect("a preview");
    assert!(preview.refusal.is_none(), "{:?}", preview.refusal);
    let passages = preview.passages.expect("a document answers its passages");
    let cut: Vec<(String, usize, usize, Vec<String>)> = passages
        .into_iter()
        .map(|p| (p.fragment, p.start_line, p.end_line, p.heading_path))
        .collect();
    assert_eq!(
        cut,
        vec![
            ("runbook".to_owned(), 1, 3, vec!["Runbook".to_owned()]),
            (
                "deploy".to_owned(),
                5,
                7,
                vec!["Runbook".to_owned(), "Deploy".to_owned()]
            ),
        ]
    );
    let memory = app
        .preview(
            Bearer::Session(&web),
            &PreviewRequest::Submit(submit("m1", "A plain memory.", Some("alice"))),
        )
        .await
        .expect("a preview");
    assert!(memory.passages.is_none(), "only a document is cut");
}

/// The user-root workspace create acts on a tree the key must read, so a
/// user's contributor key creates there and a user's submitter key, which
/// writes the root without recall, is refused by its role (ADR-0093 d6;
/// ADR-0044 d6).
#[tokio::test]
async fn only_a_users_contributor_key_creates_a_workspace_in_its_root() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let contributor = user_writer(&app, admin, "alice", "alice/laptop").await;
    app.create_workspace(&contributor.value, &name("notes"), None, None)
        .await
        .expect("a contributor creates in its own root");
    let submitter = app
        .issue_key(
            admin,
            &user_req(
                Role::Submitter,
                "alice",
                "alice/ingest",
                vec![grant(by_name("alice"), Role::Submitter)],
            ),
        )
        .await
        .expect("a user submitter key");
    let err = app
        .create_workspace(&submitter.value, &name("drafts"), None, None)
        .await
        .expect_err("a submitter creates nothing");
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Submitter,
                verb: "create_workspace"
            }
        ),
        "{err:?}"
    );
}

/// A submitter key recalls nothing, so issuance adds it no reader grant on
/// `universe`: a user's submitter key holds exactly the submitter grants it
/// was sent (ADR-0093 d2; the coordinator's reading of 2026-11-20).
#[tokio::test]
async fn a_submitter_user_keys_issued_grants_carry_no_reader() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let bob = app
        .issue_key(
            admin,
            &user_req(
                Role::Submitter,
                "bob",
                "bob/ingest",
                vec![grant(by_name("bob"), Role::Submitter)],
            ),
        )
        .await
        .expect("a user submitter key");
    let roles: Vec<Role> = bob.access.grants.iter().map(|g| g.grant.role).collect();
    assert_eq!(roles, vec![Role::Submitter], "{:?}", bob.access.grants);
    let stored = store
        .key_access(boot.tenant_id, bob.key_id)
        .await
        .expect("read")
        .expect("access");
    assert_eq!(stored.grants, bob.access.grants, "echoed as stored");
}

/// A submitter key's get by id serves only the rows that key wrote,
/// whatever its grants: a curated `universe` claim, promoted and readable by
/// every recalling user key, is `access.not_found` to bob's submitter key,
/// as any unreadable id is, while bob's own held row is served (ADR-0093
/// d2; ADR-0025 d3; the coordinator's reading of 2026-11-20).
#[tokio::test]
async fn a_submitter_user_key_gets_a_curated_universe_claim_by_id_as_not_found() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let c = curated(&app, &boot).await;
    let admin = boot.admin_key.value.as_str();
    let bob = app
        .issue_key(
            admin,
            &user_req(
                Role::Submitter,
                "bob",
                "bob/ingest",
                vec![grant(by_name("bob"), Role::Submitter)],
            ),
        )
        .await
        .expect("a user submitter key");
    for id in [c.placed, c.source] {
        let err = app
            .get_memory(bob.value.as_str(), id)
            .await
            .expect_err("another key's row is unreadable to a submitter");
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    let own = written(&app, &bob.value, &submit("bob-own", "bob's own note", None)).await;
    app.get_memory(bob.value.as_str(), own)
        .await
        .expect("a submitter reads its own held row");
}

/// `whoami` serves a contributor without recall per node: a contributor
/// whose one reader grant is a node grant on `universe`, the shape a
/// migrated v0.8.3 write-only user key holds, writes `crew` where no
/// reader grant reaches and is served `without_recall`; with the reader
/// grant over `universe`'s subtree it recalls where it writes and is not; a
/// user's contributor and submitter keys are not (ADR-0093 d3, as read on
/// 2026-11-20).
#[tokio::test]
async fn whoami_serves_a_contributor_whose_reader_grant_reaches_none_of_its_submitter_nodes_as_without_recall()
 {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    app.create_workspace(admin, &name("crew"), Some(by_name("universe")), None)
        .await
        .expect("crew");
    let migrated = tenant_key(
        &app,
        admin,
        Role::Contributor,
        "crew/ingest",
        vec![
            grant(by_name("crew"), Role::Submitter),
            node_grant(by_name("universe"), Role::Reader),
        ],
    )
    .await;
    let recalls = tenant_key(
        &app,
        admin,
        Role::Contributor,
        "crew/agent",
        vec![
            grant(by_name("crew"), Role::Submitter),
            grant(by_name("universe"), Role::Reader),
        ],
    )
    .await;
    let alice = user_writer(&app, admin, "alice", "alice/laptop").await;
    let bob = app
        .issue_key(
            admin,
            &user_req(
                Role::Submitter,
                "bob",
                "bob/ingest",
                vec![grant(by_name("bob"), Role::Submitter)],
            ),
        )
        .await
        .expect("a user submitter key");
    let served = |key: &IssuedKey| {
        let app = &app;
        let value = key.value.clone();
        async move { app.whoami(&value).await.expect("whoami").without_recall }
    };
    assert!(served(&migrated).await, "a reader grant on universe alone");
    assert!(
        !served(&recalls).await,
        "a reader grant over universe's subtree"
    );
    assert!(!served(&alice).await, "a user's contributor key");
    assert!(!served(&bob).await, "a submitter key is not a contributor");
}

/// A person's `<user>-curate`, issued by the server with submitter on the
/// `universe` node and a reader grant on another workspace alone, is served
/// neither by whoami nor among the person's own keys as without recall:
/// the server issues its session keys and no person reissues one
/// (ADR-0093 d3, the reading of 2026-11-20; ADR-0044 d7).
#[tokio::test]
async fn a_persons_curate_session_key_is_never_served_as_without_recall() {
    let (app, _) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_curation_capacity(&alice_admin, &name("alice"), by_name("alice"))
        .await
        .expect("the curation designation");
    let curate = app
        .web_caller(&alice, Capacity::Curate)
        .await
        .expect("alice-curate");
    let (whoami, _) = app
        .whoami_served(Bearer::Session(&curate), oml_app::app::PersonAsk::Omit)
        .await
        .expect("whoami");
    assert!(!whoami.without_recall, "whoami of alice-curate");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice-web");
    let own = app.list_own_keys(&web).await.expect("alice's keys");
    let listed = own
        .iter()
        .find(|k| k.key.key_id == curate.key().key_id)
        .expect("alice-curate is among alice's keys");
    assert!(!listed.without_recall, "alice-curate among alice's keys");
}

// -- who confirms an admin fix (ADR-0089, amendment of 2026-11-18; #490) ----

fn fix_req(
    act: oml_app::types::FixAct,
    target: Uuid,
    body: Option<&str>,
) -> oml_app::app::FixRequest {
    oml_app::app::FixRequest {
        act,
        target,
        reason: "ticket 7: wrong in production".to_owned(),
        body: body.map(str::to_owned),
        title: None,
    }
}

/// Outside the admin's own root, open shared workspaces included, the
/// admin's own person neither confirms nor reverts a fix, and reads it
/// listed without either; another person confirms it (ADR-0089, amendment
/// of 2026-11-18; #490).
#[tokio::test]
async fn an_admins_own_person_cannot_confirm_a_fix_in_a_shared_workspace() {
    use oml_app::types::FixAct;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    app.create_workspace(
        admin,
        &name("team"),
        Some(boot.root_workspace_id.into()),
        None,
    )
    .await
    .expect("a shared workspace");
    let writer = tenant_key(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![
            grant(by_name("team"), Role::Submitter),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let dana = tenant_key(
        &app,
        admin,
        Role::Reviewer,
        "dana",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let v1 = written(
        &app,
        &writer.value,
        &submit("fx490", "the runbook lives in ops", Some("team")),
    )
    .await;
    approve(&app, &dana.value, v1).await;
    let alice = signed_in(&app, admin, "alice", true).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    app.grant_review_capacity(&alice_admin, &name("alice"), by_name("team"))
        .await
        .expect("alice reviews team");
    let bob = signed_in(&app, admin, "bob", false).await;
    app.grant_review_capacity(&alice_admin, &name("bob"), by_name("team"))
        .await
        .expect("bob reviews team");
    let alice_review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let bob_review = app
        .web_caller(&bob, Capacity::Review)
        .await
        .expect("bob-review");
    let fix = app
        .admin_fix(
            Bearer::Session(&alice_admin),
            &fix_req(FixAct::Edit, v1, Some("the runbook lives in the wiki")),
        )
        .await
        .expect("alice-admin fixes")
        .fix()
        .cloned()
        .expect("a fix record");
    let listed = app
        .review_fixes(Bearer::Session(&alice_review))
        .await
        .expect("alice-review lists it");
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].settles, "listed without confirm and revert");
    for refused in [
        app.confirm_fix(Bearer::Session(&alice_review), fix.fix_id)
            .await,
        app.revert_fix(Bearer::Session(&alice_review), fix.fix_id)
            .await,
    ] {
        assert!(matches!(refused.unwrap_err(), AppError::SamePerson));
    }
    assert!(
        app.review_fixes(Bearer::Session(&bob_review))
            .await
            .expect("bob lists it")[0]
            .settles
    );
    let confirmed = app
        .confirm_fix(Bearer::Session(&bob_review), fix.fix_id)
        .await
        .expect("another person confirms");
    assert_eq!(confirmed.settled_same_user, Some(false));
}

/// Inside the admin's own person's root, in a workspace that is a member of
/// no release, that person's reviewer key confirms the fix, marked
/// `same_user` (ADR-0089, amendment of 2026-11-18; #490).
#[tokio::test]
async fn an_admins_own_person_confirms_a_fix_inside_their_own_root_marked_same_user() {
    use oml_app::types::FixAct;
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let alice = signed_in(&app, admin, "alice", true).await;
    let writer = user_writer(&app, admin, "alice", "alice-agent").await;
    let own_reviewer = user_reviewer(&app, admin, "alice", "alice-reviewer").await;
    let v1 = written(
        &app,
        &writer.value,
        &submit("fx490r", "the cache holds a day", Some("alice")),
    )
    .await;
    approve(&app, &own_reviewer.value, v1).await;
    let alice_admin = app
        .web_caller(&alice, Capacity::Admin)
        .await
        .expect("alice-admin");
    let fix = app
        .admin_fix(
            Bearer::Session(&alice_admin),
            &fix_req(FixAct::Edit, v1, Some("the cache holds an hour")),
        )
        .await
        .expect("alice-admin fixes in her own root")
        .fix()
        .cloned()
        .expect("a fix record");
    let alice_review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let listed = app
        .review_fixes(Bearer::Session(&alice_review))
        .await
        .expect("listed");
    assert!(
        listed
            .iter()
            .any(|f| f.fix.fix_id == fix.fix_id && f.settles)
    );
    let confirmed = app
        .confirm_fix(Bearer::Session(&alice_review), fix.fix_id)
        .await
        .expect("her own person confirms inside her root");
    assert_eq!(confirmed.settled_same_user, Some(true));
}

// -- an admin key linked to its person (ADR-0089, the operator's decision of
// 2026-11-19; ADR-0085 d16) ---------------------------------------------------

/// A tenant whose bootstrap linked its admin key to `alice`, a shared
/// workspace `team`, an agent contributor there, and two persons' reviewer
/// keys on it, alice's and bob's, each linked to its person; one claim in `team`
/// written by the agent and approved by bob's key.
struct FixRig {
    app: TestApp,
    store: MemStore,
    boot: BootstrapResult,
    ops: oml_app::app::Caller,
    writer: IssuedKey,
    alice_review: IssuedKey,
    bob_review: IssuedKey,
    claim: Uuid,
}

async fn fix_rig() -> FixRig {
    fix_rig_for(Some("alice")).await
}

/// [`fix_rig`] with the bootstrap's admin key linked to `person`, or to no
/// one.
async fn fix_rig_for(person: Option<&str>) -> FixRig {
    let (app, store) = rig();
    let boot = app
        .bootstrap_tenant_for(
            &BootstrapRequest {
                tenant_name: name("acme"),
                admin_key_name: name("root-admin"),
                admin_principal: "acme-admin".to_owned(),
            },
            person
                .map(|p| BootstrapPerson {
                    user: name(p),
                    email: email(&format!("{p}@example.com")),
                })
                .as_ref(),
        )
        .await
        .expect("bootstrap");
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    // The bootstrap's person keeps the admin flag the bootstrap gave them:
    // their own un-flag would revoke the bootstrap's admin key, which
    // belongs to them (ADR-0097 d21).
    for user in ["alice", "bob"] {
        signed_in(&app, admin, user, person == Some(user)).await;
    }
    app.create_workspace(admin, &name("team"), Some(by_name("universe")), None)
        .await
        .expect("a shared workspace");
    let writer = tenant_key(
        &app,
        admin,
        Role::Contributor,
        "team/agent",
        vec![
            grant(by_name("team"), Role::Submitter),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    let mut linked = Vec::new();
    for person in ["alice", "bob"] {
        let key = person_tenant_key(
            &app,
            admin,
            &format!("{person}/review"),
            vec![
                grant(by_name("team"), Role::Reviewer),
                grant(by_name("team"), Role::Reader),
            ],
        )
        .await;
        link_accepted(&app, &store, &ops, key.key_id, person).await;
        linked.push(key);
    }
    let bob_review = linked.pop().expect("bob");
    let alice_review = linked.pop().expect("alice");
    let claim = written(
        &app,
        &writer.value,
        &submit("fx1", "The queue drains nightly.", Some("team")),
    )
    .await;
    app.post_verdict(&bob_review.value, claim, Verdict::Approve, None)
        .await
        .expect("bob approves");
    FixRig {
        app,
        store,
        boot,
        ops,
        writer,
        alice_review,
        bob_review,
        claim,
    }
}

/// `user`'s entry takes the admin flag, as the person on an admin key must
/// hold one (ADR-0097 d21, the operator's decision of 2026-11-27).
async fn flag_admin(r: &FixRig, user: &str) {
    r.app
        .allow_web_email(
            r.boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: email(&format!("{user}@example.com")),
                user: name(user),
                admin: true,
            },
        )
        .await
        .expect("the admin flag");
}

fn edit(target: Uuid, body: &str) -> oml_app::app::FixRequest {
    oml_app::app::FixRequest {
        act: oml_app::types::FixAct::Edit,
        target,
        reason: "ticket 7: the claim is wrong".to_owned(),
        body: Some(body.to_owned()),
        title: None,
    }
}

#[tokio::test]
async fn a_fix_by_an_admin_key_linked_to_no_person_is_refused_unlinked() {
    let (app, store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let writer = user_writer(&app, admin, "carol", "carol/laptop").await;
    let reviewer = user_reviewer(&app, admin, "carol", "carol/review").await;
    let claim = written(
        &app,
        &writer.value,
        &submit("u1", "The build is green.", None),
    )
    .await;
    app.post_verdict(&reviewer.value, claim, Verdict::Approve, None)
        .await
        .expect("approve");
    let head = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = app
        .admin_fix(admin, &edit(claim, "The build is red."))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::FixRequiresPerson { reason: "unlinked" }),
        "{err:?}"
    );
    let after = store
        .events_range(boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    assert_eq!(head, after, "a refused fix journals nothing");
}

#[tokio::test]
async fn the_bootstrap_links_its_admin_key_to_the_person_its_claim_names() {
    let r = fix_rig().await;
    let key = r
        .store
        .key(r.boot.tenant_id, r.boot.admin_key.key_id)
        .await
        .expect("read")
        .expect("the admin key");
    let root = key.linked_user.expect("linked");
    let root = r
        .store
        .workspace(r.boot.tenant_id, root)
        .await
        .expect("read")
        .expect("the root");
    assert!(root.user_root);
    assert_eq!(root.name, name("alice"));
    let types: Vec<String> = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .into_iter()
        .map(|e| e.envelope.event_type)
        .collect();
    assert!(types.iter().any(|t| t == event_types::KEY_LINKED_PERSON));
}

#[tokio::test]
async fn a_linked_admins_fix_in_a_shared_workspace_is_refused_to_its_own_persons_review_key() {
    let r = fix_rig().await;
    let fix = r
        .app
        .admin_fix(
            &r.boot.admin_key.value,
            &edit(r.claim, "The queue drains hourly."),
        )
        .await
        .expect("a linked admin fixes")
        .fix()
        .cloned()
        .expect("a fix record");
    for settle in [true, false] {
        let err = if settle {
            r.app.confirm_fix(&r.alice_review.value, fix.fix_id).await
        } else {
            r.app.revert_fix(&r.alice_review.value, fix.fix_id).await
        }
        .unwrap_err();
        assert!(matches!(err, AppError::SamePerson), "{err:?}");
    }
    let listed = r
        .app
        .review_fixes(&r.alice_review.value)
        .await
        .expect("list");
    assert!(!listed[0].settles, "alice waits on another person");
}

#[tokio::test]
async fn another_persons_linked_key_confirms_a_linked_admins_fix() {
    let r = fix_rig().await;
    let fix = r
        .app
        .admin_fix(
            &r.boot.admin_key.value,
            &edit(r.claim, "The queue drains hourly."),
        )
        .await
        .expect("fix")
        .fix()
        .cloned()
        .expect("a fix record");
    let confirmed = r
        .app
        .confirm_fix(&r.bob_review.value, fix.fix_id)
        .await
        .expect("bob confirms");
    assert_eq!(confirmed.settled_same_user, Some(false));
}

/// #508 N2: bob wrote the claim alice's admin key edits, so the lineage rule
/// refuses bob's reviewer key the confirm and the revert; alice's own
/// reviewer key acts for the admin's person. `oml doctor` counts the fix as
/// one only the admin's person holds reviewer on, as the settlement judges
/// it (ADR-0089 d15; ADR-0001 d5).
#[tokio::test]
async fn the_doctor_count_reads_a_claims_own_author_as_no_other_person_who_settles_its_edit() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let ops = console_admin(&r.app, admin, "ops").await;
    // Bob writes a claim in team with a key linked to him; alice approves it.
    let bob_writer = r
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "bob/contributor",
                    vec![
                        grant(by_name("team"), Role::Submitter),
                        grant(by_name("team"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("bob's contributor key");
    link_accepted(&r.app, &r.store, &ops, bob_writer.key_id, "bob").await;
    let bobs = written(
        &r.app,
        &bob_writer.value,
        &submit("fx2", "The cache warms at boot.", Some("team")),
    )
    .await;
    r.app
        .post_verdict(&r.alice_review.value, bobs, Verdict::Approve, None)
        .await
        .expect("alice approves");
    let fix = r
        .app
        .admin_fix(admin, &edit(bobs, "The cache warms lazily."))
        .await
        .expect("fix")
        .fix()
        .cloned()
        .expect("a fix record");
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.unconfirmed, 1, "{stats:?}");
    assert_eq!(stats.admin_person_only, 1, "{stats:?}");
    let _ = fix;
}

#[tokio::test]
async fn a_reverter_is_refused_a_fix_of_a_claim_their_own_person_wrote_in_a_shared_workspace() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let ops = console_admin(&r.app, admin, "ops").await;
    // Bob writes a claim in team with a key linked to him; alice approves it.
    let bob_writer = r
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                ..user_req(
                    Role::Contributor,
                    "unused",
                    "bob/contributor",
                    vec![
                        grant(by_name("team"), Role::Submitter),
                        grant(by_name("team"), Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("bob's contributor key");
    link_accepted(&r.app, &r.store, &ops, bob_writer.key_id, "bob").await;
    let bobs = written(
        &r.app,
        &bob_writer.value,
        &submit("fx2", "The cache warms at boot.", Some("team")),
    )
    .await;
    r.app
        .post_verdict(&r.alice_review.value, bobs, Verdict::Approve, None)
        .await
        .expect("alice approves");
    let fix = r
        .app
        .admin_fix(admin, &edit(bobs, "The cache warms lazily."))
        .await
        .expect("fix")
        .fix()
        .cloned()
        .expect("a fix record");
    let err = r
        .app
        .revert_fix(&r.bob_review.value, fix.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
    // Confirming an edit of his own claim is refused the same way (A4).
    let err = r
        .app
        .confirm_fix(&r.bob_review.value, fix.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
}

#[tokio::test]
async fn a_console_admin_links_an_admin_key_to_another_person_and_never_to_its_own() {
    let (app, _store) = rig();
    let boot = bootstrap(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ops = console_admin(&app, admin, "ops").await;
    signed_in(&app, admin, "alice", false).await;
    let err = app
        .link_key_to_person(
            Bearer::Session(&ops),
            boot.admin_key.key_id.into(),
            &name("ops"),
            Some("the person holds this key"),
        )
        .await
        .unwrap_err();
    assert!(link_refused(&err, "self_link"), "{err:?}");
    let linked = app
        .link_key_to_person(
            Bearer::Session(&ops),
            boot.admin_key.key_id.into(),
            &name("alice"),
            Some("the person holds this key"),
        )
        .await
        .expect("an admin key used by a person is linkable");
    // Pending alice's acceptance (the operator's decision of 2026-11-19).
    assert!(linked.linked_user.is_none() && linked.link_pending.is_some());
}

// -- a link waits on its person's acceptance (ADR-0085 d16 and ADR-0089, the
// operator's decision of 2026-11-19 on key-to-person links) ------------------

/// Attack A of the decision: a console admin links an admin key to another
/// person. Until that person accepts, the key acts for no one and its fix
/// is refused `unlinked`; once they accept, the fix is theirs, recorded as
/// such, and a third person's reviewer key may confirm it.
#[tokio::test]
async fn an_admin_key_linked_to_another_person_takes_no_fix_until_that_person_accepts() {
    let r = fix_rig_for(None).await;
    flag_admin(&r, "bob").await;
    let admin = r.boot.admin_key.value.as_str();
    let pending = r
        .app
        .link_key_to_person(
            Bearer::Session(&r.ops),
            r.boot.admin_key.key_id.into(),
            &name("bob"),
            Some("the person holds this key"),
        )
        .await
        .expect("linked, pending bob's acceptance");
    assert_eq!(pending.linked_user, None);
    assert!(pending.link_pending.is_some());
    // An admin key waiting on its link authenticates nothing (ADR-0097
    // d21), so it takes no fix.
    let err = r
        .app
        .admin_fix(admin, &edit(r.claim, "The queue drains hourly."))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::KeyLinkPending), "{err:?}");
    accept_link(&r.app, &r.store, "bob", r.boot.admin_key.key_id).await;
    let fix = r
        .app
        .admin_fix(admin, &edit(r.claim, "The queue drains hourly."))
        .await
        .expect("the key acts for bob, who accepted")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("bob"));
    let confirmed = r
        .app
        .confirm_fix(&r.alice_review.value, fix.fix_id)
        .await
        .expect("alice is not the fix's person, so she confirms it");
    assert_eq!(confirmed.settled_same_user, Some(false));
}

/// Attack B of the decision: the settlement compares the admin's person
/// recorded at the fix, so relinking the admin key to another person after
/// the fix, accepted or not, does not let the fix's own person confirm it.
#[tokio::test]
async fn a_relink_after_the_fix_leaves_the_settlement_judged_against_the_recorded_person() {
    let r = fix_rig().await;
    flag_admin(&r, "bob").await;
    let admin_key = r.boot.admin_key.key_id;
    let fix = r
        .app
        .admin_fix(
            &r.boot.admin_key.value,
            &edit(r.claim, "The queue drains hourly."),
        )
        .await
        .expect("alice's fix")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("alice"));
    r.app
        .unlink_key_from_person(Bearer::Session(&r.ops), admin_key.into())
        .await
        .expect("unlinked");
    link_accepted(&r.app, &r.store, &r.ops, admin_key, "bob").await;
    let err = r
        .app
        .confirm_fix(&r.alice_review.value, fix.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
    let listed = r
        .app
        .review_fixes(&r.alice_review.value)
        .await
        .expect("list");
    assert!(!listed[0].settles, "alice still waits on another person");
    let stored = r
        .store
        .fix(r.boot.tenant_id, fix.fix_id)
        .await
        .expect("read")
        .expect("the fix");
    assert_eq!(stored.admin_person, name("alice"));
    let confirmed = r
        .app
        .confirm_fix(&r.bob_review.value, fix.fix_id)
        .await
        .expect("bob is not the recorded person");
    assert_eq!(confirmed.settled_same_user, Some(false));
}

/// Attack C of the decision: a reviewer key whose link to another person is
/// pending acts for no one, so it settles no fix: its person is unknown and
/// the rule fails closed, for a confirm and a revert alike.
#[tokio::test]
async fn a_reviewer_key_whose_link_is_pending_settles_no_fix() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let fix = r
        .app
        .admin_fix(admin, &edit(r.claim, "The queue drains hourly."))
        .await
        .expect("alice's fix")
        .fix()
        .cloned()
        .expect("a fix record");
    let second = person_tenant_key(
        &r.app,
        admin,
        "alice/second-review",
        vec![
            grant(by_name("team"), Role::Reviewer),
            grant(by_name("team"), Role::Reader),
        ],
    )
    .await;
    r.app
        .link_key_to_person(
            Bearer::Session(&r.ops),
            second.key_id.into(),
            &name("bob"),
            Some("the person holds this key"),
        )
        .await
        .expect("linked, pending bob's acceptance");
    for settle in [true, false] {
        let err = if settle {
            r.app.confirm_fix(&second.value, fix.fix_id).await
        } else {
            r.app.revert_fix(&second.value, fix.fix_id).await
        }
        .unwrap_err();
        assert!(matches!(err, AppError::SamePerson), "{err:?}");
    }
    let listed = r.app.review_fixes(&second.value).await.expect("list");
    assert!(!listed[0].settles, "a pending link settles nothing");
}

/// Only the person a link names accepts it, from their own console
/// session: another person's session, the linking admin's included, is
/// refused `not_named_person`, a bearer key `session_only`, and a key with
/// no link pending `not_pending`; none of them journals anything.
#[tokio::test]
async fn only_the_named_person_accepts_a_pending_link() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let key = person_tenant_key(&r.app, admin, "bob/desk", Vec::new()).await;
    r.app
        .link_key_to_person(
            Bearer::Session(&r.ops),
            key.key_id.into(),
            &name("bob"),
            Some("the person holds this key"),
        )
        .await
        .expect("linked, pending");
    let head = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let alice = console_of(&r.app, &r.store, "alice").await;
    for (caller, reason) in [(&alice, "not_named_person"), (&r.ops, "not_named_person")] {
        let err = r
            .app
            .accept_key_link(Bearer::Session(caller), key.key_id.into())
            .await
            .unwrap_err();
        assert!(link_refused(&err, reason), "{err:?}");
    }
    let err = r
        .app
        .accept_key_link(r.alice_review.value.as_str(), key.key_id.into())
        .await
        .unwrap_err();
    assert!(link_refused(&err, "session_only"), "{err:?}");
    assert_eq!(
        r.store
            .events_range(r.boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refused acceptance journals nothing"
    );
    let bob = console_of(&r.app, &r.store, "bob").await;
    let (accepted, person) = r
        .app
        .accept_key_link(Bearer::Session(&bob), key.key_id.into())
        .await
        .expect("bob accepts");
    assert_eq!(person, name("bob"));
    assert!(accepted.linked_user.is_some() && accepted.link_pending.is_none());
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let last = &events.last().expect("an event").envelope;
    assert_eq!(last.event_type, event_types::KEY_LINK_ACCEPTED);
    assert_eq!(last.payload["user"], "bob");
    let err = r
        .app
        .accept_key_link(Bearer::Session(&bob), key.key_id.into())
        .await
        .unwrap_err();
    assert!(link_refused(&err, "not_pending"), "{err:?}");
}

/// The person's console lists a link pending to them apart from the keys
/// linked to them, and moves it across once they accept it; the doctor
/// count of pending links follows (ADR-0085 d16, the operator's decision of
/// 2026-11-19).
#[tokio::test]
async fn a_pending_link_is_listed_to_its_person_and_counted_until_accepted() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let key = person_tenant_key(&r.app, admin, "bob/desk", Vec::new()).await;
    r.app
        .link_key_to_person(
            Bearer::Session(&r.ops),
            key.key_id.into(),
            &name("bob"),
            Some("the person holds this key"),
        )
        .await
        .expect("linked, pending");
    let bob = console_of(&r.app, &r.store, "bob").await;
    let person = r
        .app
        .whoami_person(Bearer::Session(&bob), false)
        .await
        .expect("whoami")
        .expect("bob's person");
    assert_eq!(
        person
            .pending_links
            .iter()
            .map(|k| k.id)
            .collect::<Vec<_>>(),
        vec![key.key_id]
    );
    assert!(person.linked_keys.iter().all(|k| k.id != key.key_id));
    assert_eq!(
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .links_pending,
        1
    );
    accept_link(&r.app, &r.store, "bob", key.key_id).await;
    let person = r
        .app
        .whoami_person(Bearer::Session(&bob), false)
        .await
        .expect("whoami")
        .expect("bob's person");
    assert!(person.pending_links.is_empty());
    assert!(person.linked_keys.iter().any(|k| k.id == key.key_id));
    assert_eq!(
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .links_pending,
        0
    );
}

/// A later fix that takes over the mark an earlier, unconfirmed fix put on
/// a version settles that earlier fix `superseded`: it leaves the person's
/// list and the doctor count, and a confirm of it answers that it is
/// settled (ADR-0089 d17, the reading of 2026-11-19).
#[tokio::test]
async fn a_later_fix_that_re_marks_a_version_supersedes_the_earlier_fix() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let writer = &r.writer;
    // v2 supersedes the claim; f1 demotes it, serving v1 again.
    let v2 = r
        .app
        .supersede(
            &writer.value,
            &supersede_req("fx1-v2", r.claim, "The queue drains twice nightly."),
        )
        .await
        .expect("v2")
        .receipt
        .memory_id;
    r.app
        .post_verdict(&r.bob_review.value, v2, Verdict::Approve, None)
        .await
        .expect("bob approves v2");
    let demote = |target| oml_app::app::FixRequest {
        act: oml_app::types::FixAct::Demote,
        target,
        reason: "ticket 9: wrong".to_owned(),
        body: None,
        title: None,
    };
    let f1 = r
        .app
        .admin_fix(admin, &demote(v2))
        .await
        .expect("f1")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(f1.served_id, Some(r.claim));
    // v3 supersedes v1 by review; f2 demotes it, serving v1 again.
    let v3 = r
        .app
        .supersede(
            &writer.value,
            &supersede_req("fx1-v3", r.claim, "The queue drains at dawn."),
        )
        .await
        .expect("v3")
        .receipt
        .memory_id;
    r.app
        .post_verdict(&r.bob_review.value, v3, Verdict::Approve, None)
        .await
        .expect("bob approves v3");
    let f2 = r
        .app
        .admin_fix(admin, &demote(v3))
        .await
        .expect("f2")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(f2.served_id, Some(r.claim));
    let earlier = r
        .store
        .fix(r.boot.tenant_id, f1.fix_id)
        .await
        .expect("read")
        .expect("f1");
    assert_eq!(earlier.state, oml_app::types::FixState::Superseded);
    assert_eq!(earlier.superseded_by, Some(f2.fix_id));
    let listed: Vec<Uuid> = r
        .app
        .review_fixes(&r.bob_review.value)
        .await
        .expect("list")
        .iter()
        .map(|f| f.fix.fix_id)
        .collect();
    assert_eq!(listed, vec![f2.fix_id]);
    assert_eq!(
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .unconfirmed,
        1
    );
    let err = r
        .app
        .confirm_fix(&r.bob_review.value, f1.fix_id)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::FixSettled {
                state: "superseded"
            }
        ),
        "{err:?}"
    );
    r.app
        .confirm_fix(&r.bob_review.value, f2.fix_id)
        .await
        .expect("the later fix is settled as any other");
}

/// Who settles a fix is judged at the settlement, the target's place then
/// (ADR-0089 d17 c8): a shared workspace moved to protected between the fix
/// and the confirm still refuses the admin's own person and admits another.
#[tokio::test]
async fn a_workspace_moved_to_protected_after_the_fix_is_judged_at_the_confirm() {
    let r = fix_rig().await;
    let fix = r
        .app
        .admin_fix(
            &r.boot.admin_key.value,
            &edit(r.claim, "The queue drains hourly."),
        )
        .await
        .expect("fix")
        .fix()
        .cloned()
        .expect("a fix record");
    let team = r
        .store
        .memory(r.boot.tenant_id, r.claim)
        .await
        .expect("read")
        .expect("the claim")
        .workspace_id;
    let proposed = r
        .app
        .propose_transition(
            &r.alice_review.value,
            team.into(),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("proposed");
    let moved = r
        .app
        .ratify_transition(&r.bob_review.value, team.into(), proposed.transition_id)
        .await
        .expect("ratified");
    assert_eq!(moved.status, oml_app::domain::WorkspaceStatus::Protected);
    let err = r
        .app
        .confirm_fix(&r.alice_review.value, fix.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
    let confirmed = r
        .app
        .confirm_fix(&r.bob_review.value, fix.fix_id)
        .await
        .expect("another person confirms in a protected workspace");
    assert_eq!(confirmed.settled_same_user, Some(false));
}

// ---------------------------------------------------------------------------
// A sign-in email for a person who signs in already waits on that person
// (ADR-0045 d2's note of 2026-11-19, the operator's decision; ADR-0089).
// ---------------------------------------------------------------------------

fn email(value: &str) -> Email {
    Email::parse(value).expect("an email")
}

/// `email` added by the bootstrap's admin key for `user`.
async fn allowed(r: &FixRig, address: &str, user: &str) -> oml_app::types::WebEntry {
    r.app
        .allow_web_email(
            r.boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: email(address),
                user: name(user),
                admin: false,
            },
        )
        .await
        .expect("the admin key adds the entry")
        .0
}

fn email_refused(err: &AppError, reason: &str) -> bool {
    matches!(err, AppError::WebEmailRefused { reason: r } if *r == reason)
}

fn pending_refusal(err: &AppError) -> bool {
    matches!(
        err,
        AppError::WebSignIn(oml_app::domain::web::SignInRefusal::Pending)
    )
}

/// The attack the decision closes: an admin adds an address they control
/// for alice, who signs in already. The entry is pending, and no session
/// opens on it, so the admin cannot act as alice through it.
#[tokio::test]
async fn an_email_an_admin_adds_for_a_person_who_signs_in_already_is_pending_and_opens_no_session()
{
    let r = fix_rig().await;
    let entry = allowed(&r, "mallory@example.net", "alice").await;
    assert!(entry.pending, "{entry:?}");
    let stored = r
        .store
        .web_entry_by_email(&email("mallory@example.net").digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(stored.pending);
    let err = r
        .app
        .web_session_open(&stored, 3600, None)
        .await
        .unwrap_err();
    assert!(pending_refusal(&err), "{err:?}");
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let last = &events.last().expect("an event").envelope;
    assert_eq!(last.event_type, event_types::WEB_EMAIL_ALLOWED);
    assert_eq!(last.payload["pending"], true);
}

/// A person's first email signs in at once, as before the decision: no
/// session of theirs exists to accept it from.
#[tokio::test]
async fn a_first_email_for_a_new_person_is_not_pending_and_signs_in() {
    let r = fix_rig().await;
    let entry = allowed(&r, "carol@example.com", "carol").await;
    assert!(!entry.pending, "{entry:?}");
    r.app
        .web_ensure_keys(&entry)
        .await
        .expect("carol's session keys");
    r.app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("carol's first email opens a session");
}

/// Only the person a pending email names accepts it, from their own
/// console session: another person's session and the adding admin's are
/// refused `not_named_person`, a bearer key `session_only`, and none of
/// them journals anything. Once accepted the email signs in, and a second
/// acceptance is `not_pending`.
#[tokio::test]
async fn only_the_named_person_accepts_a_pending_email_and_then_it_signs_in() {
    let r = fix_rig().await;
    let address = email("alice@work.example");
    allowed(&r, address.as_str(), "alice").await;
    let head = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let bob = console_of(&r.app, &r.store, "bob").await;
    for caller in [&bob, &r.ops] {
        let err = r
            .app
            .accept_web_email(Bearer::Session(caller), &address, false)
            .await
            .unwrap_err();
        assert!(email_refused(&err, "not_named_person"), "{err:?}");
    }
    for bearer in [
        r.alice_review.value.as_str(),
        r.boot.admin_key.value.as_str(),
    ] {
        let err = r
            .app
            .accept_web_email(bearer, &address, false)
            .await
            .unwrap_err();
        assert!(email_refused(&err, "session_only"), "{err:?}");
    }
    assert_eq!(
        r.store
            .events_range(r.boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refused acceptance journals nothing"
    );
    let alice = console_of(&r.app, &r.store, "alice").await;
    let accepted = r
        .app
        .accept_web_email(Bearer::Session(&alice), &address, false)
        .await
        .expect("alice accepts");
    assert!(!accepted.pending);
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal");
    let last = &events.last().expect("an event").envelope;
    assert_eq!(last.event_type, event_types::WEB_EMAIL_ACCEPTED);
    assert_eq!(last.payload["user"], "alice");
    assert_eq!(last.payload["email_digest"], address.digest().to_prefixed());
    let stored = r
        .store
        .web_entry_by_email(&address.digest())
        .await
        .expect("a read")
        .expect("the entry");
    assert!(!stored.pending);
    r.app
        .web_session_open(&stored, 3600, None)
        .await
        .expect("the accepted email opens a session");
    let err = r
        .app
        .accept_web_email(Bearer::Session(&alice), &address, false)
        .await
        .unwrap_err();
    assert!(email_refused(&err, "not_pending"), "{err:?}");
}

/// Changing an entry so that it names another person who signs in already
/// is the same act as adding one for them: it waits on that person.
#[tokio::test]
async fn an_admin_changing_an_entry_to_name_another_existing_person_leaves_it_pending() {
    let r = fix_rig().await;
    allowed(&r, "spare@example.com", "spare").await;
    let changed = allowed(&r, "spare@example.com", "alice").await;
    assert!(changed.pending, "{changed:?}");
    // A change of the admin flag alone keeps the person the entry names.
    let flagged = r
        .app
        .allow_web_email(
            r.boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: email("bob@example.com"),
                user: name("bob"),
                admin: true,
            },
        )
        .await
        .expect("bob's entry made an admin's")
        .0;
    assert!(!flagged.pending, "{flagged:?}");
}

/// Removing every entry of a person does not make them new: they signed in
/// before, so an email added for them afterwards waits on them too.
#[tokio::test]
async fn an_email_added_after_a_persons_entries_were_removed_still_waits_on_them() {
    let r = fix_rig().await;
    r.app
        .remove_web_email(r.boot.admin_key.value.as_str(), &email("bob@example.com"))
        .await
        .expect("bob's entry removed");
    let entry = allowed(&r, "not-bob@example.net", "bob").await;
    assert!(entry.pending, "{entry:?}");
}

/// A pending email is removed by the person it names, from their own
/// session, or by an admin as any entry is; anyone else's session is
/// refused. The person's console lists it while it waits, and the doctor
/// counts it.
#[tokio::test]
async fn a_pending_email_is_listed_counted_and_removed_by_its_person_or_an_admin() {
    let r = fix_rig().await;
    let first = email("alice@second.example");
    let second = email("alice@third.example");
    allowed(&r, first.as_str(), "alice").await;
    allowed(&r, second.as_str(), "alice").await;
    let alice = console_of(&r.app, &r.store, "alice").await;
    let person = r
        .app
        .whoami_person(Bearer::Session(&alice), false)
        .await
        .expect("whoami")
        .expect("alice's person");
    let mut listed: Vec<Email> = person
        .pending_emails
        .iter()
        .map(|p| p.email.clone())
        .collect();
    listed.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(listed, vec![first.clone(), second.clone()]);
    assert_eq!(
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .emails_pending,
        2
    );
    let bob = console_of(&r.app, &r.store, "bob").await;
    let err = r
        .app
        .decline_web_email(Bearer::Session(&bob), &first)
        .await
        .unwrap_err();
    assert!(email_refused(&err, "not_named_person"), "{err:?}");
    r.app
        .decline_web_email(Bearer::Session(&alice), &first)
        .await
        .expect("alice removes the email she did not ask for");
    r.app
        .remove_web_email(r.boot.admin_key.value.as_str(), &second)
        .await
        .expect("an admin removes a pending email");
    for address in [&first, &second] {
        assert!(
            r.store
                .web_entry_by_email(&address.digest())
                .await
                .expect("a read")
                .is_none()
        );
    }
    assert_eq!(
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .emails_pending,
        0
    );
    // An accepted entry is no pending one to remove from a session.
    let err = r
        .app
        .decline_web_email(Bearer::Session(&alice), &email("alice@example.com"))
        .await
        .unwrap_err();
    assert!(email_refused(&err, "not_pending"), "{err:?}");
}

// -- a user key counts as its issuer's person (ADR-0089 and ADR-0085 d16, the
// operator's decision of 2026-11-20: "counts as the issuer") -----------------

/// carol's root, a claim there written by `carol/laptop` and approved by
/// `carol/review`, both minted by the bootstrap admin key `r` linked to
/// alice; the claim's id.
async fn carols_claim_by_admin_minted_keys(r: &FixRig) -> Uuid {
    let admin = r.boot.admin_key.value.as_str();
    let writer = user_writer(&r.app, admin, "carol", "carol/laptop").await;
    let reviewer = user_reviewer(&r.app, admin, "carol", "carol/review").await;
    let claim = written(
        &r.app,
        &writer.value,
        &submit("cf1", "The nightly export runs at two.", None),
    )
    .await;
    r.app
        .post_verdict(&reviewer.value, claim, Verdict::Approve, None)
        .await
        .expect("approve");
    claim
}

/// The reviewer's scenario: an admin key linked to alice demotes carol's
/// claim, then mints `carol/forged` in carol's root. That key counts as
/// alice, the admin's person, not as carol, so its confirmation is refused
/// `same_person`: the fix lies outside alice's own root.
#[tokio::test]
async fn a_key_an_admin_mints_in_another_persons_root_counts_as_the_admins_person_at_the_confirm() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let claim = carols_claim_by_admin_minted_keys(&r).await;
    let fix = r
        .app
        .admin_fix(admin, &fix_req(oml_app::types::FixAct::Demote, claim, None))
        .await
        .expect("alice's admin key demotes carol's claim")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("alice"));
    let forged = user_reviewer(&r.app, admin, "carol", "carol/forged").await;
    for settle in [true, false] {
        let err = if settle {
            r.app.confirm_fix(&forged.value, fix.fix_id).await
        } else {
            r.app.revert_fix(&forged.value, fix.fix_id).await
        }
        .unwrap_err();
        assert!(matches!(err, AppError::SamePerson), "{err:?}");
    }
}

/// The re-verifier's scenario: alice's admin key mints `bob/forged` in bob's
/// root, and an admin key linked to bob demotes a claim there. The key
/// counts as alice but was issued in bob's root, so it acts for bob on the
/// root reading and settles bob's fix only as bob's own person would: inside
/// bob's own development root, marked `same_user`, never as another person's
/// confirmation, `same_user: Some(false)` (ADR-0089, the reading of
/// 2026-11-20).
#[tokio::test]
async fn a_key_issued_in_the_fix_admins_root_settles_as_the_admins_person_whoever_minted_it() {
    let r = fix_rig().await;
    flag_admin(&r, "bob").await;
    let admin = r.boot.admin_key.value.as_str();
    let writer = user_writer(&r.app, admin, "bob", "bob/laptop").await;
    let reviewer = user_reviewer(&r.app, admin, "bob", "bob/review").await;
    let claim = written(
        &r.app,
        &writer.value,
        &submit("cf3", "The backup runs at three.", None),
    )
    .await;
    r.app
        .post_verdict(&reviewer.value, claim, Verdict::Approve, None)
        .await
        .expect("approve");
    let bobs_admin = r
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                person: Some(name("bob")),
                ..user_req(Role::Admin, "unused", "bob/admin", Vec::new())
            },
        )
        .await
        .expect("an admin key bob holds");
    // Issued with its link to bob, which bob accepts (ADR-0097 d21).
    accept_link(&r.app, &r.store, "bob", bobs_admin.key_id).await;
    let fix = r
        .app
        .admin_fix(
            bobs_admin.value.as_str(),
            &fix_req(oml_app::types::FixAct::Demote, claim, None),
        )
        .await
        .expect("bob's admin key demotes the claim in bob's root")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("bob"));
    let forged = user_reviewer(&r.app, admin, "bob", "bob/forged").await;
    let settled = r
        .app
        .confirm_fix(&forged.value, fix.fix_id)
        .await
        .expect("bob's own development root, a member of no release");
    assert_eq!(settled.settled_same_user, Some(true), "{settled:?}");
}

/// The re-verifier's sixth-round probe A: alice's admin key mints
/// `carol/forged`, alice demotes carol's claim, and the admin key is then
/// relinked to bob, who accepts. `carol/forged` now counts as bob, but its
/// `issued_by` chain passes through the fix's admin key, so it settles the
/// fix only as the fix's admin's person would: outside alice's own root,
/// neither a confirm nor a revert, and the doctor count reads the fix as
/// one only the admin's person holds reviewer on (ADR-0089, the reading of
/// 2026-11-20).
#[tokio::test]
async fn a_key_the_fix_admins_key_issued_settles_as_the_admins_person_after_a_relink() {
    let r = fix_rig().await;
    flag_admin(&r, "bob").await;
    let admin = r.boot.admin_key.value.as_str();
    let claim = carols_claim_by_admin_minted_keys(&r).await;
    let forged = user_reviewer(&r.app, admin, "carol", "carol/forged").await;
    let fix = r
        .app
        .admin_fix(admin, &fix_req(oml_app::types::FixAct::Demote, claim, None))
        .await
        .expect("alice's admin key demotes carol's claim")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("alice"));
    r.app
        .unlink_key_from_person(Bearer::Session(&r.ops), r.boot.admin_key.key_id.into())
        .await
        .expect("unlinked");
    link_accepted(&r.app, &r.store, &r.ops, r.boot.admin_key.key_id, "bob").await;
    for settle in [true, false] {
        let err = if settle {
            r.app.confirm_fix(&forged.value, fix.fix_id).await
        } else {
            r.app.revert_fix(&forged.value, fix.fix_id).await
        }
        .unwrap_err();
        assert!(matches!(err, AppError::SamePerson), "{err:?}");
    }
    let listed = r.app.review_fixes(&forged.value).await.expect("list");
    assert!(!listed[0].settles, "{listed:?}");
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.admin_person_only, 1, "{stats:?}");
}

/// #508 N1: alice's second admin key mints `carol/forged2`, alice's
/// bootstrap admin key demotes carol's claim, and the second key is then
/// relinked to bob, who accepts. `carol/forged2` now counts as bob, and its
/// walk misses the fix's admin key, but its issuance recorded the person
/// its issuer counted as, alice, so it settles the fix only as alice would:
/// neither a confirm nor a revert, and the doctor count agrees (ADR-0097,
/// amendment of 2026-11-27, answer 17).
#[tokio::test]
async fn a_key_counts_as_its_issuers_person_at_issuance_when_it_settles_a_fix() {
    let r = fix_rig().await;
    flag_admin(&r, "bob").await;
    let admin = r.boot.admin_key.value.as_str();
    let claim = carols_claim_by_admin_minted_keys(&r).await;
    let second = r
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                person: Some(name("alice")),
                ..user_req(Role::Admin, "unused", "alice/second", Vec::new())
            },
        )
        .await
        .expect("a second admin key alice holds");
    accept_link(&r.app, &r.store, "alice", second.key_id).await;
    let forged = user_reviewer(&r.app, second.value.as_str(), "carol", "carol/forged2").await;
    let held = r
        .store
        .key(r.boot.tenant_id, forged.key_id)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(
        held.issuer_person,
        Some(name("alice")),
        "recorded at issuance"
    );
    let fix = r
        .app
        .admin_fix(admin, &fix_req(oml_app::types::FixAct::Demote, claim, None))
        .await
        .expect("alice's admin key demotes carol's claim")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.admin_person, name("alice"));
    r.app
        .unlink_key_from_person(Bearer::Session(&r.ops), second.key_id.into())
        .await
        .expect("unlinked");
    link_accepted(&r.app, &r.store, &r.ops, second.key_id, "bob").await;
    for settle in [true, false] {
        let err = if settle {
            r.app.confirm_fix(&forged.value, fix.fix_id).await
        } else {
            r.app.revert_fix(&forged.value, fix.fix_id).await
        }
        .unwrap_err();
        assert!(matches!(err, AppError::SamePerson), "{err:?}");
    }
    let listed = r.app.review_fixes(&forged.value).await.expect("list");
    assert!(!listed[0].settles, "{listed:?}");
}

/// The re-verifier's sixth-round probe B: a person's reviewer key that
/// counts as no one confirms no fix, so `oml doctor` does not count it as
/// another person who could: with bob's reviewer key unlinked, only alice's
/// own key holds reviewer on `team` as anyone, and alice's fix there reads
/// as one only the admin's person holds reviewer on, as the settlement
/// judges it (ADR-0089 d15).
#[tokio::test]
async fn a_reviewer_key_that_counts_as_no_one_is_no_other_person_in_the_fix_stats() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let fix = r
        .app
        .admin_fix(admin, &edit(r.claim, "The queue drains hourly."))
        .await
        .expect("alice's fix")
        .fix()
        .cloned()
        .expect("a fix record");
    r.app
        .unlink_key_from_person(Bearer::Session(&r.ops), r.bob_review.key_id.into())
        .await
        .expect("unlinked");
    let err = r
        .app
        .confirm_fix(&r.bob_review.value, fix.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
    let stats = r.app.fix_stats(r.boot.tenant_id).await.expect("stats");
    assert_eq!(stats.without_person_reviewer, 0, "{stats:?}");
    assert_eq!(stats.admin_person_only, 1, "{stats:?}");
}

/// The re-verifier's sixth-round probe C: dora writes a claim in her own
/// root, alice's admin key demotes it, and bob's admin key mints
/// `dora/handed` in dora's root. That key counts as bob but was issued in
/// dora's root, so it acts for dora, the claim's author, on the root
/// reading: its revert is marked `same_user`, as review's `same_person`
/// marks a review inside the person's own root (ADR-0089; ADR-0001 d5).
#[tokio::test]
async fn a_key_issued_in_the_authors_root_reverts_a_fix_of_the_authors_claim_as_the_author() {
    let r = fix_rig().await;
    flag_admin(&r, "bob").await;
    let admin = r.boot.admin_key.value.as_str();
    signed_in(&r.app, admin, "dora", false).await;
    let web = console_of(&r.app, &r.store, "dora").await;
    let own = r
        .app
        .issue_own_key(
            &web,
            "laptop",
            Role::Contributor,
            false,
            &Default::default(),
        )
        .await
        .expect("dora issues her own key");
    let claim = written(
        &r.app,
        own.value.as_str(),
        &submit("cf4", "The kettle boils at noon.", Some("dora")),
    )
    .await;
    let reviewer = user_reviewer(&r.app, admin, "dora", "dora/review").await;
    r.app
        .post_verdict(&reviewer.value, claim, Verdict::Approve, None)
        .await
        .expect("approve");
    let fix = r
        .app
        .admin_fix(admin, &fix_req(oml_app::types::FixAct::Demote, claim, None))
        .await
        .expect("alice's admin key demotes dora's claim")
        .fix()
        .cloned()
        .expect("a fix record");
    let bobs_admin = r
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                person: Some(name("bob")),
                ..user_req(Role::Admin, "unused", "bob/admin", Vec::new())
            },
        )
        .await
        .expect("an admin key bob holds");
    // Issued with its link to bob, which bob accepts (ADR-0097 d21).
    accept_link(&r.app, &r.store, "bob", bobs_admin.key_id).await;
    let handed = user_reviewer(&r.app, bobs_admin.value.as_str(), "dora", "dora/handed").await;
    let settled = r
        .app
        .revert_fix(&handed.value, fix.fix_id)
        .await
        .expect("dora's own development root");
    assert_eq!(settled.settled_same_user, Some(true), "{settled:?}");
}

/// A write records as its author's person the person its key counts as:
/// a key an admin linked to alice minted in carol's root records alice, and
/// a key carol's own console session issued records carol.
#[tokio::test]
async fn a_write_records_the_person_its_key_counts_as_not_the_root_it_was_issued_in() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    let claim = carols_claim_by_admin_minted_keys(&r).await;
    let row = r
        .store
        .memory(r.boot.tenant_id, claim)
        .await
        .expect("read")
        .expect("the claim");
    assert_eq!(row.author_person, Some(name("alice")));
    signed_in(&r.app, admin, "dora", false).await;
    let web = console_of(&r.app, &r.store, "dora").await;
    let own = r
        .app
        .issue_own_key(
            &web,
            "laptop",
            Role::Contributor,
            false,
            &Default::default(),
        )
        .await
        .expect("dora issues her own key");
    let mine = written(
        &r.app,
        own.value.as_str(),
        &submit("cf2", "The tea is green.", Some("dora")),
    )
    .await;
    let row = r
        .store
        .memory(r.boot.tenant_id, mine)
        .await
        .expect("read")
        .expect("dora's claim");
    assert_eq!(row.author_person, Some(name("dora")));
}

// -- an existing person is any person a key names (ADR-0045 d2's note, the
// operator's decision of 2026-11-20: "widen + bootstrap email") -------------

/// The reviewer's first probe: an admin issues a key for carol from the CLI,
/// which makes carol's user root, and then adds an address for carol. carol
/// has no entry and no session keys, but a key names her root, so she is an
/// existing person and the address waits on her.
#[tokio::test]
async fn a_first_email_for_a_person_whose_root_a_key_names_waits_on_that_person() {
    let r = fix_rig().await;
    let admin = r.boot.admin_key.value.as_str();
    user_writer(&r.app, admin, "carol", "carol/laptop").await;
    let entry = allowed(&r, "carol@example.com", "carol").await;
    assert!(entry.pending, "{entry:?}");
    let err = r
        .app
        .web_session_open(&entry, 3600, None)
        .await
        .unwrap_err();
    assert!(pending_refusal(&err), "{err:?}");
}

/// The reviewer's second probe: the bootstrap claim names alice, which
/// makes her user root and links the first admin key to it. An address an
/// admin adds for alice afterwards waits on her.
#[tokio::test]
async fn an_email_an_admin_adds_for_the_bootstraps_person_waits_on_that_person() {
    let (app, store) = rig();
    let boot = app
        .bootstrap_tenant_for(
            &BootstrapRequest {
                tenant_name: name("acme"),
                admin_key_name: name("root-admin"),
                admin_principal: "acme-admin".to_owned(),
            },
            Some(&BootstrapPerson {
                user: name("alice"),
                email: email("alice@setup.example"),
            }),
        )
        .await
        .expect("bootstrap");
    // The claim records alice's own sign-in email, accepted and an admin's,
    // so she signs in at once.
    let own = store
        .web_entry_by_email(&email("alice@setup.example").digest())
        .await
        .expect("a read")
        .expect("the bootstrap's entry");
    assert!(!own.pending && own.admin, "{own:?}");
    app.web_ensure_keys(&own).await.expect("her session keys");
    app.web_session_open(&own, 3600, None)
        .await
        .expect("the bootstrap's email signs in");
    let (entry, _) = app
        .allow_web_email(
            boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: email("mallory@example.net"),
                user: name("alice"),
                admin: true,
            },
        )
        .await
        .expect("the admin key adds the entry");
    assert!(entry.pending, "{entry:?}");
}

// -- the last admin entry and the reviewed admin flag (ADR-0045 d2's note and
// d10, the operator's decision of 2026-11-20) --------------------------------

/// The last live admin entry, changed to name another person who exists
/// already, would wait on that person and sign in to nothing: the console's
/// change, which keeps an admin, is refused as an un-flagging is.
#[tokio::test]
async fn the_last_admin_entry_changed_to_wait_on_another_person_is_refused() {
    let r = fix_rig_for(None).await;
    // The bootstrap's key belongs to no person here, so `ops` is the one
    // admin person; an act against an admin carries a reason (ADR-0097
    // d21, d26), so the last-admin guard is what refuses it.
    let err = r
        .app
        .allow_web_email_with_reason(
            r.boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: email("ops@example.com"),
                user: name("bob"),
                admin: true,
            },
            true,
            Some("a test"),
        )
        .await
        .unwrap_err();
    // Moving an admin entry to another user with its flag is refused
    // before the guard reads it: two acts (review finding core-12).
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
}

/// An accept names the admin flag the person reviewed: an admin who flips
/// the flag after alice saw the entry leaves her accept refused `changed`,
/// journalling nothing; her person's listing shows the flag and the key
/// that added it, and an accept of the flag shown then commits.
#[tokio::test]
async fn an_accept_of_an_admin_flag_flipped_since_the_review_is_refused_changed() {
    let r = fix_rig().await;
    let address = email("alice@work.example");
    allowed(&r, address.as_str(), "alice").await;
    let alice = console_of(&r.app, &r.store, "alice").await;
    let listed = r
        .app
        .whoami_person(Bearer::Session(&alice), false)
        .await
        .expect("whoami")
        .expect("alice's person")
        .pending_emails;
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].admin);
    assert_eq!(listed[0].added_by, r.boot.admin_key.key_id);
    assert_eq!(listed[0].added_by_name, Some(name("root-admin")));
    let flipped = r
        .app
        .allow_web_email(
            r.boot.admin_key.value.as_str(),
            &WebEmailRequest {
                email: address.clone(),
                user: name("alice"),
                admin: true,
            },
        )
        .await
        .expect("the admin flips the flag")
        .0;
    assert!(flipped.pending && flipped.admin, "{flipped:?}");
    let head = r
        .store
        .events_range(r.boot.tenant_id, 1, 10_000)
        .await
        .expect("journal")
        .len();
    let err = r
        .app
        .accept_web_email(Bearer::Session(&alice), &address, false)
        .await
        .unwrap_err();
    assert!(email_refused(&err, "changed"), "{err:?}");
    assert_eq!(
        r.store
            .events_range(r.boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .len(),
        head,
        "a refused accept journals nothing"
    );
    let accepted = r
        .app
        .accept_web_email(Bearer::Session(&alice), &address, true)
        .await
        .expect("an accept of the flag the entry carries");
    assert!(!accepted.pending && accepted.admin);
}

/// The re-verifier's case: an entry the bootstrap's admin key left pending
/// on bob, changed by a second admin to `{user: bob, admin: true}`, still
/// pending, shows bob the second admin as the key that last set it.
#[tokio::test]
async fn a_pending_entry_a_second_admin_changes_shows_that_admin_as_its_adder() {
    let r = fix_rig().await;
    let address = email("bob@work.example");
    let first = allowed(&r, address.as_str(), "bob").await;
    assert!(first.pending, "{first:?}");
    assert_eq!(first.added_by, r.boot.admin_key.key_id);
    let second = r
        .app
        .issue_key(
            r.boot.admin_key.value.as_str(),
            &IssueKeyRequest {
                user: None,
                used_by: Some(UsedBy::Person),
                person: Some(name("ops")),
                ..user_req(Role::Admin, "unused", "second-admin", Vec::new())
            },
        )
        .await
        .expect("a second admin key, ops's");
    accept_link(&r.app, &r.store, "ops", second.key_id).await;
    let changed = r
        .app
        .allow_web_email(
            second.value.as_str(),
            &WebEmailRequest {
                email: address.clone(),
                user: name("bob"),
                admin: true,
            },
        )
        .await
        .expect("the second admin changes the entry")
        .0;
    assert!(changed.pending && changed.admin, "{changed:?}");
    assert_eq!(changed.added_by, second.key_id);
    let bob = console_of(&r.app, &r.store, "bob").await;
    let listed = r
        .app
        .whoami_person(Bearer::Session(&bob), false)
        .await
        .expect("whoami")
        .expect("bob's person")
        .pending_emails;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].added_by, second.key_id);
}

/// The re-verifier's third finding: a bootstrap claim whose person's email
/// another tenant's entry holds, refused at the entry's commit, fails whole.
/// It leaves no tenant behind, so the claim the restored token allows takes
/// the same tenant name and succeeds (ADR-0045 d2's note, the reading of
/// 2026-11-20 after the fifth review of #498).
#[tokio::test]
async fn a_bootstrap_claim_refused_at_its_email_leaves_no_partial_tenant() {
    let (app, store) = rig();
    let claim = BootstrapRequest {
        tenant_name: name("acme"),
        admin_key_name: name("root-admin"),
        admin_principal: "acme-admin".to_owned(),
    };
    let person = BootstrapPerson {
        user: name("alice"),
        email: email("alice@setup.example"),
    };
    store.refuse_next_commit_of(
        event_types::WEB_EMAIL_ALLOWED,
        oml_app::ports::StoreError::EmailTaken,
    );
    let err = app
        .bootstrap_tenant_for(&claim, Some(&person))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::WebEmailTaken), "{err:?}");
    assert!(
        store
            .web_entry_by_email(&person.email.digest())
            .await
            .expect("a read")
            .is_none()
    );
    let boot = app
        .bootstrap_tenant_for(&claim, Some(&person))
        .await
        .expect("the retried claim takes the name the refused one left free");
    assert_eq!(boot.admin_key.access.issued_seq, 3);
}

/// ADR-0097 d25 and d27 item 4: the last live admin entry is never
/// removed or un-flagged on any surface: a bearer admin key, as the CLI
/// sends it with no `keep_an_admin`, is refused as the console is,
/// `request.validation` naming `admin`, and nothing changes. This reverses
/// ADR-0045 d10's CLI allowance.
#[tokio::test]
async fn the_last_admin_entry_is_never_removed_or_unflagged_by_a_bearer_admin_key_either() {
    let r = fix_rig_for(None).await;
    // The bootstrap's key belongs to no person here, so `ops` is the one
    // admin person; an act against an admin carries a reason (ADR-0097
    // d21, d26), so the last-admin guard is what refuses it.
    let admin = r.boot.admin_key.value.as_str();
    let err = r
        .app
        .allow_web_email_with_reason(
            admin,
            &WebEmailRequest {
                email: email("ops@example.com"),
                user: name("ops"),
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
    let err = r
        .app
        .remove_web_email_with_reason(admin, &email("ops@example.com"), true, Some("a test"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::WebField { field: "admin", .. }),
        "{err:?}"
    );
}

/// The last admin entry is a tenant's own: another tenant's admin entry
/// in the same store does not count toward it, so the entry stays kept
/// (ADR-0097 d25; ADR-0045 d10).
#[tokio::test]
async fn another_tenants_admin_entry_does_not_count_toward_the_last_admin() {
    let r = fix_rig_for(None).await;
    // The bootstrap's key belongs to no person here, so `ops` is the one
    // admin person; an act against an admin carries a reason (ADR-0097
    // d21, d26), so the last-admin guard is what refuses it.
    let other = r
        .app
        .bootstrap_tenant_for(
            &BootstrapRequest {
                tenant_name: name("zeta"),
                admin_key_name: name("zeta-admin"),
                admin_principal: "zeta-admin".to_owned(),
            },
            None,
        )
        .await
        .expect("a second tenant");
    let _zed = console_admin(&r.app, other.admin_key.value.as_str(), "zed").await;
    let err = r
        .app
        .remove_web_email_with_reason(
            r.boot.admin_key.value.as_str(),
            &email("ops@example.com"),
            true,
            Some("a test"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::WebField { field: "admin", .. }),
        "{err:?}"
    );
}
