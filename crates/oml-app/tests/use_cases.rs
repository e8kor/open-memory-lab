//! Use-case tests over the in-memory doubles: the full happy path, the R2
//! refusals, the role ceilings, effective access through grants and denials
//! (ADR-0025 d1, d3), issuance in the issuance order (ADR-0025 d2), the
//! idempotent replay, and names: resolution after the verb ceiling, crews,
//! names at issuance, the naming of rows that predate names and the admin
//! structure reads (ADR-0026 d4–d6, d8, d9, d11, d15).

use oml_app::App;
use oml_app::app::CONNECT_CODE_TTL_SECS;
use oml_app::cursor::CursorError;
use oml_app::domain::access::{Covers, admissible_grant_roles, issuable_key_roles};
use oml_app::domain::budget::{Budget, budget_tokens};
use oml_app::domain::claim_edges::{EdgeField, LabelRefusal};
use oml_app::domain::name::{Name, NamedKind, Reference};
use oml_app::domain::oauth::{
    AuthorizationCodeInvalid, AuthorizationExpired, AuthorizationRequest, CLAUDE_CALLBACK,
    ConnectCode, ConnectRefused, ConnectionState, Issuer, RefreshInvalid, Refusal, RevokedCause,
    Token, Validation, open_request,
};
use oml_app::domain::vocab::OmlLabel;
use oml_app::domain::vocab_edges::EdgeState;
use oml_app::domain::{
    EventDraft, EventTime, FrozenOp, KeySet, LadderRefusal, MemoryKind, MemoryStatus, Role,
    Sha256Hash, SignedEnvelope, UsedBy, WorkspaceStatus, canonical_bytes, derive_claim_key,
    event_types, next_envelope, sha256_digest_string, sign, verify_chain,
};
use oml_app::doubles::{
    FixedClock, MarkerScanner, MemDocuments, MemSigner, MemStore, PlainSealer, SeqIdGen,
};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::ports::{
    CommitRequest, ConnectionStore as _, HandleSealer as _, JournalStore as _, MetadataFold,
    OutboxRow, StoreError,
};
use oml_app::types::{
    AppError, AuthorizationRecord, AuthorizeOutcome, AuthorizeParams, BootstrapRequest,
    BootstrapResult, ClaimEdgePage, ClaimEdgeQuery, ClaimEdgeRecord, ClientAuthentication,
    ClientKind, CodeEntryOutcome, ConfirmAction, ConfirmOutcome, ConfirmationView, ConnectGrant,
    ConnectOutcome, ConnectionRecord, Credential, CrewCreateRequest, CrewUpdate, EdgeRatification,
    ExchangeForm, GrantRequest, GuardrailRequest, GuardrailSet, IssueKeyRequest, IssuedKey,
    KeyRecord, ListRequest, MintedToken, NamingRefusal, ProposeBriefEdge, ProposeClaimEdge,
    RecallRequest, RecallResult, RefreshForm, SubmitRequest, SubmitVerb, SupersedeRequest,
    TokenPair, TransitionState, TransitionView, Verdict, VerdictRequest, VersionRef,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

/// The committed test key seed (docs/data/chain-format.md test vector key).
const TEST_SEED: [u8; 32] = [
    0x09, 0x87, 0x45, 0x94, 0xaf, 0xc9, 0x3c, 0x44, 0xaf, 0x9c, 0x48, 0x6d, 0x6d, 0xd4, 0x8b, 0x68,
    0x51, 0x4b, 0x57, 0x36, 0xa7, 0xd6, 0x4c, 0xac, 0x72, 0xd9, 0x07, 0x2f, 0x98, 0xa6, 0x37, 0x1c,
];

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

fn app() -> TestApp {
    app_over(MemStore::new())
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

/// The whole journal of `tenant`, read through the port: key and grant
/// events belong to the evidence export, never to the content tail
/// (ADR-0025 d15).
async fn journal(store: &MemStore, tenant: Uuid) -> Vec<SignedEnvelope> {
    store.events_range(tenant, 1, 1000).await.expect("journal")
}

/// Each event's hash, in chain order: two equal lists are one journal.
fn hashes(events: &[SignedEnvelope]) -> Vec<Sha256Hash> {
    events.iter().map(|e| e.hash).collect()
}

async fn bootstrap(app: &TestApp) -> BootstrapResult {
    app.bootstrap_tenant(&BootstrapRequest {
        tenant_name: Name::parse("acme").expect("a name"),
        admin_key_name: Name::parse("root-admin").expect("a name"),
        admin_principal: "alice-admin".to_owned(),
    })
    .await
    .expect("bootstrap")
}

/// A workspace under `parent`, created by the admin.
async fn workspace(app: &TestApp, admin: &str, name: &str, parent: Uuid) -> Uuid {
    let name = Name::parse(name).expect("a fixture name the creation grammar admits");
    app.create_workspace(admin, &name, Some(parent.into()), None)
        .await
        .expect("create workspace")
        .workspace
        .workspace_id
}

/// Bootstrap and one crew workspace under the root: (bootstrap, crew).
async fn tenant(app: &TestApp) -> (BootstrapResult, Uuid) {
    let boot = bootstrap(app).await;
    let crew = workspace(app, &boot.admin_key.value, "crew", boot.root_workspace_id).await;
    (boot, crew)
}

/// [`tenant`], its bootstrap admin key linked to the person `alice`, as an
/// admin fix requires (ADR-0089, the operator's decision of 2026-11-19).
async fn fix_tenant(app: &TestApp) -> (BootstrapResult, Uuid) {
    let boot = app
        .bootstrap_tenant_for(
            &BootstrapRequest {
                tenant_name: Name::parse("acme").expect("a name"),
                admin_key_name: Name::parse("root-admin").expect("a name"),
                admin_principal: "alice-admin".to_owned(),
            },
            Some(&oml_app::types::BootstrapPerson {
                user: name("alice"),
                email: oml_app::domain::web::Email::parse("alice@example.com").expect("an email"),
            }),
        )
        .await
        .expect("bootstrap");
    let crew = workspace(app, &boot.admin_key.value, "crew", boot.root_workspace_id).await;
    (boot, crew)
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

/// A name the creation grammar admits.
fn name(value: &str) -> Name {
    Name::parse(value).expect("a fixture name the creation grammar admits")
}

/// A reference by name, as a request spells it (ADR-0026 d3).
fn by_name(value: &str) -> Reference {
    Reference::parse(value).expect("a name in a reference")
}

/// A key name no other fixture key holds: every issuance takes one
/// (ADR-0026 d9).
fn fresh_key_name() -> Name {
    static ISSUED: AtomicU64 = AtomicU64::new(0);
    name(&format!(
        "test-key-{}",
        ISSUED.fetch_add(1, Ordering::Relaxed)
    ))
}

/// A reviewer key is a person's, since only a person's verdict counts on a
/// steering or guardrail version (ADR-0080 d16); every other key is an
/// agent's.
fn issue_req(role: Role, principal: &str, grants: Vec<GrantRequest>) -> IssueKeyRequest {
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
        connect_code: false,
        user: None,
        guardrail_scope: None,
        expiry: None,
        requests_per_minute: None,
        person: None,
        create_workspaces: Vec::new(),
        binding: None,
    }
}

/// Issues a key carrying exactly `grants`; with no default named, its
/// default is the first grant's node (ADR-0025 d2).
async fn issue_with(
    app: &TestApp,
    admin: &str,
    role: Role,
    principal: &str,
    grants: Vec<GrantRequest>,
) -> IssuedKey {
    if role == Role::Admin {
        return linked_admin_key(app, admin, principal).await;
    }
    let issued = app
        .issue_key(admin, &issue_req(role, principal, grants))
        .await
        .expect("issue key");
    if role == Role::Reviewer {
        counted_as(app, admin, &issued, principal).await;
    }
    issued
}

/// A session of `capacity` for `entry`, opened now.
async fn session_of(
    app: &TestApp,
    entry: &oml_app::types::WebEntry,
    capacity: oml_app::app::Capacity,
) -> oml_app::app::Caller {
    let token = app
        .web_session_open(entry, 3600, None)
        .await
        .expect("a session")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    app.web_caller(&session, capacity)
        .await
        .expect("the session key")
}

/// `issued`, a person's reviewer key, linked to the person its principal
/// names and accepted from that person's session, so it counts as a
/// person: an instruction verdict and a ladder ratification need one
/// (ADR-0097 d12, d17).
async fn counted_as(app: &TestApp, admin: &str, issued: &IssuedKey, principal: &str) {
    let principal: String = principal
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let principal = principal.as_str();
    let ops = ops_person(app, admin).await;
    let email =
        oml_app::domain::web::Email::parse(&format!("{principal}@example.com")).expect("an email");
    let entry = match app
        .list_web_emails(admin, None, 500)
        .await
        .expect("entries")
        .into_iter()
        .find(|e| e.user.as_str() == principal)
    {
        Some(entry) => entry,
        None => {
            app.allow_web_email(
                admin,
                &oml_app::types::WebEmailRequest {
                    email,
                    user: name(principal),
                    admin: false,
                },
            )
            .await
            .expect("the person's entry")
            .0
        }
    };
    app.web_ensure_keys(&entry)
        .await
        .expect("the person's keys");
    let linker = session_of(app, &ops, oml_app::app::Capacity::Admin).await;
    app.link_key_to_person(
        oml_app::types::Bearer::Session(&linker),
        issued.key_id.into(),
        &name(principal),
        Some("the person holds this key"),
    )
    .await
    .expect("the key is linked");
    let web = session_of(app, &entry, oml_app::app::Capacity::Web).await;
    app.accept_key_link(oml_app::types::Bearer::Session(&web), issued.key_id.into())
        .await
        .expect("the person accepts the link");
}

/// The tenant's one admin person, with session keys: the bootstrap's
/// person where it named one, else `ops`, so the tenant stays `sole_admin`;
/// every fixture admin key belongs to them (ADR-0097 d10, d21).
async fn ops_person(app: &TestApp, admin: &str) -> oml_app::types::WebEntry {
    let email = oml_app::domain::web::Email::parse("ops@example.com").expect("an email");
    if let Some(entry) = app
        .list_web_emails(admin, None, 100)
        .await
        .expect("entries")
        .into_iter()
        .find(|e| e.admin && !e.pending)
    {
        app.web_ensure_keys(&entry)
            .await
            .expect("the person's keys");
        return entry;
    }
    let (entry, _) = app
        .allow_web_email(
            admin,
            &oml_app::types::WebEmailRequest {
                email,
                user: name("ops"),
                admin: true,
            },
        )
        .await
        .expect("ops's admin entry");
    app.web_ensure_keys(&entry).await.expect("ops's keys");
    entry
}

/// `req` as an admin key of `ops`: `used_by: person`, `person: ops`.
fn ops_admin(req: IssueKeyRequest) -> IssueKeyRequest {
    IssueKeyRequest {
        used_by: Some(UsedBy::Person),
        person: Some(name("ops")),
        ..req
    }
}

/// An admin key belonging to `ops`, its link accepted from ops's own
/// session: every admin key belongs to a person and authenticates once
/// that person accepts its link (ADR-0097 d21).
async fn linked_admin_key(app: &TestApp, admin: &str, principal: &str) -> IssuedKey {
    linked_admin_key_as(app, admin, issue_req(Role::Admin, principal, Vec::new())).await
}

/// [`linked_admin_key`] for `req`.
async fn linked_admin_key_as(app: &TestApp, admin: &str, req: IssueKeyRequest) -> IssuedKey {
    let entry = ops_person(app, admin).await;
    let issued = app
        .issue_key_with_reason(
            admin,
            &IssueKeyRequest {
                person: Some(entry.user.clone()),
                ..ops_admin(req)
            },
            Some("a fixture admin key"),
        )
        .await
        .expect("an admin key");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("a session")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    let web = app
        .web_caller(&session, oml_app::app::Capacity::Web)
        .await
        .expect("ops-web");
    app.accept_key_link(oml_app::types::Bearer::Session(&web), issued.key_id.into())
        .await
        .expect("ops accepts the link");
    issued
}

/// The common fixture: a key whose one grant is its own role on `node`.
async fn issue(app: &TestApp, admin: &str, role: Role, principal: &str, node: Uuid) -> IssuedKey {
    issue_with(app, admin, role, principal, vec![grant(node, role)]).await
}

/// A writer-role key holding writer and reader on `node`: the one key that
/// both remembers and recalls (ADR-0025 d1).
async fn agent(app: &TestApp, admin: &str, principal: &str, node: Uuid) -> IssuedKey {
    issue_with(
        app,
        admin,
        Role::Contributor,
        principal,
        vec![grant(node, Role::Submitter), grant(node, Role::Reader)],
    )
    .await
}

/// A first version of a claim of its own: the claim_key follows the
/// idempotency key, so distinct submissions never collide (ADR-0025 d18).
fn submit_req(idem: &str, body: &str) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        idempotency_key: idem.to_owned(),
        claim_key: Some(format!("claim-{idem}")),
        verb: None,
        kind: MemoryKind::Memory,
        body: body.to_owned(),
        workspace: None,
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

fn submit_into(idem: &str, body: &str, workspace_id: Uuid) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        workspace: Some(workspace_id.into()),
        ..submit_req(idem, body)
    }
}

fn recall_req(query: &str) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        anchor: oml_app::types::AnchorFilter::default(),
        query: query.to_owned(),
        k: 10,
        workspace: None,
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

/// A supersession of `target` with `body`, under idempotency key `idem`:
/// no kind sent, no retirement, no ancestor beyond the target.
fn supersede_req(idem: &str, target: Uuid, body: &str) -> SupersedeRequest {
    SupersedeRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        expected_version: 1,
        idempotency_key: idem.to_owned(),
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
        format: None,
        title: None,
    }
}

/// `req` naming `version` as the claim's latest (ADR-0057 d19).
fn at_version(req: SupersedeRequest, version: u32) -> SupersedeRequest {
    SupersedeRequest {
        expected_version: version,
        ..req
    }
}

/// The retire-proposal of `target`: a supersession carrying `retirement`
/// whose body states why (ADR-0025 d11).
fn retire_req(idem: &str, target: Uuid, why: &str) -> SupersedeRequest {
    SupersedeRequest {
        on_similar: Default::default(),
        retirement: true,
        ..supersede_req(idem, target, why)
    }
}

/// The ids of `key`'s recall hits for `query`, in rank order.
async fn hit_ids(app: &TestApp, key: &str, query: &str) -> Vec<Uuid> {
    app.recall(key, &recall_req(query))
        .await
        .expect("recall")
        .hits
        .iter()
        .map(|m| m.memory.memory_id)
        .collect()
}

/// The `derives_from` that get and the recall hit serve `key` for row `id`,
/// asserted equal: the two reads apply one readability test (ADR-0025 d3).
async fn served_lineage(app: &TestApp, key: &str, id: Uuid, query: &str) -> Vec<Uuid> {
    let got = app.get_memory(key, id).await.expect("get");
    let recall = app.recall(key, &recall_req(query)).await.expect("recall");
    let hit = recall
        .hits
        .iter()
        .find(|m| m.memory.memory_id == id)
        .expect("the row is a recall hit");
    assert_eq!(
        got.memory.derives_from, hit.memory.derives_from,
        "get and recall agree"
    );
    got.memory.derives_from
}

/// Submit as `writer` and have `reviewer` approve: the promoted row's id.
async fn promoted(app: &TestApp, writer: &str, reviewer: &str, req: &SubmitRequest) -> Uuid {
    let id = app
        .submit_memory(writer, req)
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.post_verdict(reviewer, id, Verdict::Approve, None)
        .await
        .expect("approve");
    id
}

#[tokio::test]
async fn happy_path_end_to_end() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda-writer", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana-reviewer", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea-reader", crew).await;

    // Submit: held on arrival, scan pass.
    let submitted = app
        .submit_memory(
            &writer.value,
            &submit_req("idem-1", "The canary stage must drain before promotion."),
        )
        .await
        .expect("submit");
    assert!(!submitted.replayed);
    assert_eq!(submitted.receipt.state, "held");
    assert_eq!(submitted.receipt.workspace_id, crew, "the key's default");
    let memory_id = submitted.receipt.memory_id;

    // Held rows are invisible to everyone but the author (R3).
    let err = app.get_memory(&reader.value, memory_id).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound));
    let own = app
        .get_memory(&writer.value, memory_id)
        .await
        .expect("own-work read");
    assert_eq!(own.memory.status, MemoryStatus::Held);

    // Recall before promotion finds nothing.
    let recall = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert!(recall.hits.is_empty());

    // Review: the reviewer is served the held item and approves it.
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("an item waits");
    assert_eq!(served.memory.memory_id, memory_id);
    let outcome = app
        .post_verdict(&reviewer.value, memory_id, Verdict::Approve, None)
        .await
        .expect("verdict");
    assert_eq!(outcome.state, MemoryStatus::Promoted);

    // Recall now finds it; steering precedes hits (empty segment in PoC).
    let recall = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert!(recall.steering.is_empty());
    assert_eq!(recall.hits.len(), 1);
    assert_eq!(recall.hits[0].memory.memory_id, memory_id);

    // Supersede the promoted tip: the successor is held, and the target
    // stays the tip until a non-author ratifies (ADR-0025 d10).
    let superseded = app
        .supersede(
            &writer.value,
            &supersede_req(
                "sup-1",
                memory_id,
                "The canary stage must drain and settle before promotion.",
            ),
        )
        .await
        .expect("supersede");
    assert_eq!(superseded.receipt.replaces.artifact_id, memory_id);
    let old = app
        .get_memory(&reader.value, memory_id)
        .await
        .expect("get old tip");
    assert_eq!(old.memory.status, MemoryStatus::Promoted);
    assert!(
        old.memory.is_tip,
        "the target stays the tip until ratification"
    );
    let successor = app
        .get_memory(&writer.value, superseded.receipt.memory_id)
        .await
        .expect("author reads own held successor");
    assert_eq!(successor.memory.status, MemoryStatus::Held);
    assert_eq!(successor.memory.replaces, Some(memory_id));

    // The whole chain verifies: genesis, root, admin key, crew, three keys
    // of one grant each (an admin.act, a key.issued and a grant.issued
    // apiece; ADR-0097 d2), the crew's create with its admin act, submit,
    // approve, promote, the successor's submission = 18 events; and 23 more
    // that make the reviewer key count as a person, as an instruction
    // verdict and a ladder ratification need (ADR-0097 d12): the admin
    // person's and the reviewer's entries with their session keys, the
    // link (its consent act and `key.linked_person`, ADR-0097 d7) and its
    // acceptance; and the server issuer's issuance and revocation, the
    // first time a session key is issued (d18).
    let head = app.verify_chain(admin).await.expect("verify chain");
    assert_eq!(head.seq, 44);
    assert_eq!(head.tenant_id, boot.tenant_id);

    // The reader's tail serves only what it may see, ascending, with
    // digest-only payloads: the crew's creation and the promotion, never
    // another key's submission, a verdict or key administration (ADR-0025
    // d15).
    let tail = app
        .tail_events(&reader.value, None, 0, 100)
        .await
        .expect("tail");
    let types: Vec<&str> = tail
        .events
        .iter()
        .map(|e| e.event.envelope.event_type.as_str())
        .collect();
    assert_eq!(
        types,
        [
            event_types::WORKSPACE_CREATE,
            event_types::LIFECYCLE_PROMOTE
        ]
    );
    assert_eq!((tail.head_seq, tail.next_after_seq), (44, 44));
    let promote = &tail.events[1];
    assert!(!promote.names_actor, "the tail names no reviewer");
    assert!(
        promote.payload.get("body").is_none(),
        "digest-only payloads"
    );
}

#[tokio::test]
async fn a_ratified_successor_is_the_one_hit_and_the_version_it_replaced_stays_promoted() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rita", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let second = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, second, Verdict::Approve, None)
        .await
        .expect("ratify the successor");

    // A superseded version is never a hit (retrieval.md; ADR-0025 d8).
    let recall = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    let hits: Vec<_> = recall.hits.iter().map(|m| m.memory.memory_id).collect();
    assert_eq!(hits, vec![second]);

    // It stays fetchable by id as history, still promoted (ADR-0025 d10).
    let old = app
        .get_memory(&reader.value, first)
        .await
        .expect("get the replaced version");
    assert_eq!(old.memory.status, MemoryStatus::Promoted);
    assert!(!old.memory.is_tip);
}

#[tokio::test]
async fn r2_author_cannot_verdict_its_own_work() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    // A reviewer key used by the SAME principal as the author.
    let same_principal_reviewer = issue(&app, admin, Role::Reviewer, "wanda", crew).await;
    let other_reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let submitted = app
        .submit_memory(&writer.value, &submit_req("idem-1", "fact one"))
        .await
        .expect("submit");
    let memory_id = submitted.receipt.memory_id;

    // The author's own (writer) key is outside the verdict ceiling entirely.
    let err = app
        .post_verdict(&writer.value, memory_id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Submitter,
            ..
        }
    ));

    // The same principal behind a reviewer key is refused by the lineage
    // closure (R2), and the queue never serves it the row at all.
    let served = app
        .review_next(&same_principal_reviewer.value)
        .await
        .expect("review next");
    assert!(served.is_none(), "the queue skips lineage-excluded rows");
    let err = app
        .post_verdict(
            &same_principal_reviewer.value,
            memory_id,
            Verdict::Approve,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
    ));

    // An independent reviewer may judge it.
    let outcome = app
        .post_verdict(&other_reviewer.value, memory_id, Verdict::Approve, None)
        .await
        .expect("independent verdict");
    assert_eq!(outcome.state, MemoryStatus::Promoted);
}

#[tokio::test]
async fn role_ceilings_are_refused_with_typed_errors() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;

    // Reader cannot write (R1).
    let err = app
        .submit_memory(&reader.value, &submit_req("i", "x"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Reader,
            ..
        }
    ));
    // Reviewer cannot write.
    let err = app
        .submit_memory(&reviewer.value, &submit_req("i", "x"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Reviewer,
            ..
        }
    ));
    // A writer key never reviews (refusal order step 1).
    let err = app.review_next(&writer.value).await.unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Submitter,
            ..
        }
    ));
    // Writer cannot verify the chain (admin verb).
    let err = app.verify_chain(&writer.value).await.unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Submitter,
            ..
        }
    ));
    // Reader cannot issue keys.
    let err = app
        .issue_key(&reader.value, &issue_req(Role::Reader, "p", Vec::new()))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        AppError::VerbCeiling {
            role: Role::Reader,
            ..
        }
    ));
    // Admin cannot mint an operator key (issuer ceiling), and the refusal
    // names the roles it may issue (ADR-0025 d2).
    let err = app
        .issue_key(admin, &issue_req(Role::Operator, "p", Vec::new()))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::IssuerCeiling {
                role: Role::Operator,
                admissible,
                grant_index: None,
            } if admissible == issuable_key_roles(Role::Admin)
        ),
        "{err:?}"
    );
    // An unknown key fails closed.
    let err = app
        .recall(
            "oml_0000000000000000000000000000000000000000000",
            &recall_req("x"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Unauthorized));
}

#[tokio::test]
async fn idempotent_submit_replays_the_first_result() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;

    let first = app
        .submit_memory(&writer.value, &submit_req("idem-7", "fact body"))
        .await
        .expect("first submit");
    assert!(!first.replayed);

    // Same key, same request: the stored response, byte for byte, no second
    // version (http-api.md idempotency).
    let replay = app
        .submit_memory(&writer.value, &submit_req("idem-7", "fact body"))
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.receipt, first.receipt);
    let head = app
        .verify_chain(&boot.admin_key.value)
        .await
        .expect("verify");
    assert_eq!(
        head.seq, 9,
        "replay journalled nothing: genesis, root, admin key, crew and its admin act, the writer's admin act, key and grant, 1 submit"
    );

    // Same key, different request: refused, never silently honored.
    let err = app
        .submit_memory(&writer.value, &submit_req("idem-7", "a different body"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::IdempotencyDigestMismatch));
}

#[tokio::test]
async fn a_scan_veto_journals_nothing_and_leaves_no_row() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, &boot.admin_key.value, Role::Reviewer, "dana", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let outbox = store.outbox_len(boot.tenant_id);

    let err = app
        .submit_memory(
            &writer.value,
            &submit_req("idem-1", "-----BEGIN PRIVATE KEY----- oops"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)));

    // A veto is a refusal like any other: no event, so no fold and no row,
    // and nothing waits in the queue (admission.md; errors.md
    // submission.scan_veto).
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    assert_eq!(store.outbox_len(boot.tenant_id), outbox);
    let served = app.review_next(&reviewer.value).await.expect("review next");
    assert!(served.is_none(), "nothing waits in the queue after a veto");

    // No idempotency record either: the same key with a clean body is new
    // work, not a digest mismatch, and its claim_key is free.
    let clean = app
        .submit_memory(&writer.value, &submit_req("idem-1", "a clean body"))
        .await
        .expect("the retry is a fresh capture");
    assert!(!clean.replayed);
    assert_eq!(clean.receipt.version, 1);
}

#[tokio::test]
async fn supersede_is_author_only_and_tip_only() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let other_writer = agent(&app, admin, "walt", crew).await;
    let writer_only = issue(&app, admin, Role::Submitter, "wren", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let submitted = app
        .submit_memory(&writer.value, &submit_req("i1", "original fact"))
        .await
        .expect("submit");
    let memory_id = submitted.receipt.memory_id;
    let revise = |body: &str| supersede_req(&format!("sup-{body}"), memory_id, body);

    // A held row has no promoted tip to supersede.
    let err = app
        .supersede(&writer.value, &revise("v2"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TipConflict { .. }), "{err:?}");

    app.post_verdict(&reviewer.value, memory_id, Verdict::Approve, None)
        .await
        .expect("promote");

    // Another author that can read the target is refused
    // (access.author_only); one that cannot read it is told nothing exists
    // (ADR-0025 d1, d10).
    let err = app
        .supersede(&other_writer.value, &revise("v2"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::AuthorOnly), "{err:?}");
    let err = app
        .supersede(&writer_only.value, &revise("v2"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");

    // Held successors of one tip coexist, each at its own ordinal, and
    // none blocks another (ADR-0025 d10), once each names the claim's
    // latest version (ADR-0057 d19).
    let v2 = app
        .supersede(&writer.value, &revise("v2"))
        .await
        .expect("supersede");
    let v3 = app
        .supersede(&writer.value, &at_version(revise("v3"), 2))
        .await
        .expect("a second held successor of the same tip");
    assert_eq!(
        (v2.receipt.version, v3.receipt.version),
        (2, 3),
        "1 + the greatest version of the claim_key, whatever its state"
    );
}

// ---------------------------------------------------------------------------
// Claim conformance: kind, version, NFC, the claim_key (ADR-0025 d6, d10,
// d18)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_second_version_one_on_a_live_claim_key_is_claim_key_conflict() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let library = workspace(&app, admin, "library", boot.root_workspace_id).await;
    let writer = issue_with(
        &app,
        admin,
        Role::Submitter,
        "wanda",
        vec![
            grant(crew, Role::Submitter),
            grant(library, Role::Submitter),
        ],
    )
    .await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let fleet = |idem: &str, workspace: Uuid| SubmitRequest {
        on_similar: Default::default(),
        claim_key: Some("fleet-order".to_owned()),
        ..submit_into(idem, "the fleet follows the canary", workspace)
    };

    let first = app
        .submit_memory(&writer.value, &fleet("i1", crew))
        .await
        .expect("a new claim")
        .receipt;
    assert_eq!(first.version, 1);

    // A held version holds the key: another version 1 collides, and the
    // refusal journals nothing.
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .submit_memory(&writer.value, &fleet("i2", crew))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ClaimKeyConflict), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    // So does a promoted one.
    app.post_verdict(&reviewer.value, first.memory_id, Verdict::Approve, None)
        .await
        .expect("approve");
    let err = app
        .submit_memory(&writer.value, &fleet("i3", crew))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ClaimKeyConflict), "{err:?}");

    // A claim_key is namespaced by workspace.
    let elsewhere = app
        .submit_memory(&writer.value, &fleet("i4", library))
        .await
        .expect("another workspace's claim")
        .receipt;
    assert_eq!(elsewhere.version, 1);
}

#[tokio::test]
async fn a_rejected_first_version_releases_its_claim_key() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let fleet = |idem: &str| SubmitRequest {
        on_similar: Default::default(),
        claim_key: Some("fleet-order".to_owned()),
        ..submit_req(idem, "the fleet follows the canary")
    };

    let rejected = app
        .submit_memory(&writer.value, &fleet("i1"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.post_verdict(
        &reviewer.value,
        rejected,
        Verdict::Reject,
        Some("the canary is gone"),
    )
    .await
    .expect("reject");

    // Never promoted, the rejection releases the key for a fresh version 1
    // (audit-and-lineage.md; ADR-0025 d18).
    let fresh = app
        .submit_memory(&writer.value, &fleet("i2"))
        .await
        .expect("the released key takes a fresh claim")
        .receipt;
    assert_ne!(fresh.memory_id, rejected);
    assert_eq!(fresh.version, 1);
    let old = app
        .get_memory(&writer.value, rejected)
        .await
        .expect("the author still reads its rejected row");
    assert_eq!(old.memory.status, MemoryStatus::Rejected);
    assert_eq!(old.memory.claim_key, "fleet-order");
    assert_eq!(old.memory.version, 1);
}

#[tokio::test]
async fn submission_digests_nfc_text() {
    let decomposed = "the cafe\u{301} quote holds";
    let composed = "the caf\u{e9} quote holds";
    assert_ne!(decomposed, composed, "two spellings of one text");

    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;

    let first = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                kind: MemoryKind::DerivedFact,
                ..submit_req("i1", decomposed)
            },
        )
        .await
        .expect("submit")
        .receipt;
    let second = app
        .submit_memory(&writer.value, &submit_req("i2", composed))
        .await
        .expect("submit")
        .receipt;

    // Capture normalizes before the digest: both spellings digest as the
    // NFC text (admission.md capture; ADR-0025 d6).
    let nfc_digest = sha256_digest_string(composed.as_bytes());
    assert_eq!(first.body_digest, nfc_digest);
    assert_eq!(second.body_digest, nfc_digest);
    let stored = app
        .get_memory(&writer.value, first.memory_id)
        .await
        .expect("own read")
        .memory;
    assert_eq!(stored.body, composed, "the NFC text is what is stored");
    assert_eq!(stored.body_bytes, composed.len() as u64);
    assert_eq!(stored.kind, MemoryKind::DerivedFact);
    assert_eq!(stored.version, 1);

    // The submission event carries the catalog payload: the NFC digest and
    // byte count, the version and the kind (event-catalog.md).
    let event = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .find(|e| e.envelope.event_type == event_types::SUBMISSION_REMEMBER)
        .expect("the submission is journalled")
        .envelope;
    assert_eq!(event.payload["plaintext_digest"], nfc_digest.as_str());
    assert_eq!(event.payload["body_bytes"], composed.len());
    assert_eq!(event.payload["version"], 1);
    assert_eq!(event.payload["kind"], "derived_fact");
    assert_eq!(event.payload["retirement"], false);
    assert!(event.payload["replaces"].is_null());
    assert!(event.payload.get("body").is_none(), "digest-only payloads");
    // The scan names the rule set its verdict was taken under; the double
    // pins none (ADR-0065 d1).
    assert_eq!(event.payload["scan"]["result"], "pass");
    assert!(event.payload["scan"]["scanner_version"].is_null());

    // The scan sees the NFC text too: a rule on the composed spelling
    // vetoes the decomposed one.
    let scanning = App::new(
        MemStore::new(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner {
            veto_marker: "caf\u{e9}".to_owned(),
            hold_marker: "[needs-person]".to_owned(),
        },
    );
    let (boot, crew) = tenant(&scanning).await;
    let writer = issue(
        &scanning,
        &boot.admin_key.value,
        Role::Submitter,
        "wanda",
        crew,
    )
    .await;
    let err = scanning
        .submit_memory(&writer.value, &submit_req("i1", decomposed))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
}

#[tokio::test]
async fn a_successor_takes_the_next_version_and_the_targets_kind() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::DerivedFact,
            ..submit_req("i1", "the canary drains first")
        },
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    let read = app
        .get_memory(&writer.value, successor)
        .await
        .expect("own read")
        .memory;
    assert_eq!(read.version, 2, "1 + the greatest version of the claim_key");
    assert_eq!(
        read.kind,
        MemoryKind::DerivedFact,
        "an omitted kind is the target's"
    );
    assert_eq!(read.claim_key, "claim-i1");
    assert_eq!(read.replaces, Some(first));
    assert!(!read.is_tip, "a held successor is not the tip");
}

#[tokio::test]
async fn replaces_names_the_replaced_version_only_to_a_key_that_can_read_it() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let approver = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    // Reviewer only: it reviews on crew but reads nothing there.
    let blind = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let sighted = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dina",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;

    // Two claims, each with a held successor: the queue serves them in
    // capture order, one to each reviewer.
    let mut pairs = Vec::new();
    for idem in ["i1", "i2"] {
        let first = promoted(
            &app,
            &writer.value,
            &approver.value,
            &submit_req(idem, "the canary drains first"),
        )
        .await;
        let successor = app
            .supersede(
                &writer.value,
                &supersede_req(
                    &format!("sup-{idem}"),
                    first,
                    "the canary drains and settles first",
                ),
            )
            .await
            .expect("supersede")
            .receipt
            .memory_id;
        pairs.push((first, successor));
    }
    let replaced = |first| {
        Some(VersionRef {
            artifact_id: first,
            version: 1,
        })
    };

    // The author reads its own target: replaces names it with its version.
    let (first, successor) = pairs[0];
    let own = app
        .get_memory(&writer.value, successor)
        .await
        .expect("own read");
    assert_eq!(own.replaces, replaced(first));

    // A reviewer that cannot read the target is served the successor with
    // replaces null, as its derives_from hides the target too (ADR-0025 d3).
    let served = app
        .review_next(&blind.value)
        .await
        .expect("review next")
        .expect("a successor waits");
    assert_eq!(served.memory.memory_id, successor);
    assert_eq!(served.replaces, None);
    assert!(served.memory.derives_from.is_empty());

    // One that can read it is served replaces with the version.
    let (first, successor) = pairs[1];
    let served = app
        .review_next(&sighted.value)
        .await
        .expect("review next")
        .expect("a successor waits");
    assert_eq!(served.memory.memory_id, successor);
    assert_eq!(served.replaces, replaced(first));
    assert_eq!(served.memory.derives_from, vec![first]);
}

// ---------------------------------------------------------------------------
// Effective access on every verb (ADR-0025 d1, d3)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn one_writer_key_with_writer_and_reader_grants_remembers_and_recalls() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let agent = agent(&app, admin, "crew/agent-7", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "crew/reviewer-3", crew).await;

    let id = promoted(
        &app,
        &agent.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let recall = app
        .recall(&agent.value, &recall_req("canary"))
        .await
        .expect("the one key recalls what it remembered");
    assert_eq!(
        recall
            .hits
            .iter()
            .map(|m| m.memory.memory_id)
            .collect::<Vec<_>>(),
        vec![id]
    );
}

#[tokio::test]
async fn a_contributor_without_a_reader_grant_there_is_told_not_found_and_a_submitter_is_refused_recall_at_its_ceiling()
 {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let library = workspace(&app, admin, "library", boot.root_workspace_id).await;
    let contributor = issue_with(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![grant(crew, Role::Submitter), grant(library, Role::Reader)],
    )
    .await;

    // Reader is admissible under the contributor role, so step 1 passes;
    // the scope holds submitter only, so the node is not readable (refusal
    // order step 4).
    let err = app
        .recall(&contributor.value, &recall_req("x"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");

    // A submitter key never recalls: reader is outside its role, refused
    // at step 1 before any node is read (ADR-0093 d2).
    let submitter = issue(&app, admin, Role::Submitter, "sam", crew).await;
    let err = app
        .recall(&submitter.value, &recall_req("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Submitter,
                verb: "recall"
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_submit_on_a_node_the_key_only_reads_is_grant_refused() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let library = workspace(&app, admin, "library", boot.root_workspace_id).await;
    let writer = issue_with(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![grant(crew, Role::Submitter), grant(library, Role::Reader)],
    )
    .await;

    let err = app
        .submit_memory(&writer.value, &submit_into("i1", "x", library))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::GrantRefused {
                workspace_id,
                needed_role: Role::Submitter,
            } if workspace_id == library
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn an_x_oml_workspace_outside_the_grants_is_not_found() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sibling = workspace(&app, admin, "sibling", boot.root_workspace_id).await;
    let agent = agent(&app, admin, "crew/agent-7", crew).await;

    // A sibling, an ancestor of the granted node, and a node no tenant holds
    // all answer as absence: a grant covers its subtree only.
    for node in [sibling, boot.root_workspace_id, Uuid::from_u128(0xDEAD)] {
        let err = app
            .submit_memory(&agent.value, &submit_into("i1", "x", node))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::NotFound),
            "submit on {node}: {err:?}"
        );
        let err = app
            .recall(
                &agent.value,
                &RecallRequest {
                    sources: None,
                    timings: false,
                    workspace: Some(node.into()),
                    ..recall_req("x")
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::NotFound),
            "recall on {node}: {err:?}"
        );
    }
}

#[tokio::test]
async fn recall_with_neither_default_nor_override_is_workspace_unresolved() {
    let app = app();
    let (boot, _crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    // A zero-grant key has no default (ADR-0025 d2).
    let reader = issue_with(&app, admin, Role::Reader, "rhea", Vec::new()).await;
    assert_eq!(reader.default_workspace, None);

    let err = app
        .recall(&reader.value, &recall_req("x"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::WorkspaceUnresolved), "{err:?}");
    // Step 1 runs before the workspace resolves: a reader submitting is the
    // verb ceiling whether or not it has a default.
    let err = app
        .submit_memory(&reader.value, &submit_req("i1", "x"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Reader,
                ..
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_global_denial_takes_a_granted_subtree_out_of_recall() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarantine = workspace(&app, admin, "quarantine", crew).await;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;

    let kept = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let masked = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_into("i2", "the canary in quarantine", quarantine),
    )
    .await;
    let before = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert_eq!(before.hits.len(), 2, "the subtree is searched");

    let denial = app
        .deny_key(admin, reader.key_id.into(), quarantine.into())
        .await
        .expect("deny");
    assert_eq!(denial.denial.node, quarantine);
    assert!(
        denial.epoch > reader.access.issued_seq,
        "the denial's epoch is its own key.denied seq"
    );

    let after = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert_eq!(
        after
            .hits
            .iter()
            .map(|m| m.memory.memory_id)
            .collect::<Vec<_>>(),
        vec![kept],
        "deny-wins over the reader grant"
    );
    let err = app
        .recall(
            &reader.value,
            &RecallRequest {
                sources: None,
                timings: false,
                workspace: Some(quarantine.into()),
                ..recall_req("canary")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = app.get_memory(&reader.value, masked).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");

    // Global denials mask the key's own rows too (roles-and-keys.md#own).
    app.deny_key(admin, writer.key_id.into(), quarantine.into())
        .await
        .expect("deny the author");
    let err = app.get_memory(&writer.value, masked).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    app.get_memory(&writer.value, kept)
        .await
        .expect("an own row outside the denial");

    // Only an admin key journals a denial; an unknown key or node is absent.
    let err = app
        .deny_key(&writer.value, reader.key_id.into(), crew.into())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Submitter,
                ..
            }
        ),
        "{err:?}"
    );
    for (key_id, node) in [
        (Uuid::from_u128(0xBEEF), crew),
        (reader.key_id, Uuid::from_u128(0xBEEF)),
    ] {
        let err = app
            .deny_key(admin, key_id.into(), node.into())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
}

#[tokio::test]
async fn a_reviewer_is_served_only_held_rows_inside_its_reviewer_grants() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other-crew", boot.root_workspace_id).await;
    let masked = workspace(&app, admin, "masked", crew).await;
    let writer = issue_with(
        &app,
        admin,
        Role::Submitter,
        "wanda",
        vec![grant(crew, Role::Submitter), grant(other, Role::Submitter)],
    )
    .await;
    let reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dana",
        vec![
            GrantRequest {
                node: crew.into(),
                role: Role::Reviewer,
                deny: vec![masked.into()],
                covers: Covers::Subtree,
                create: false,
            },
            grant(other, Role::Reader),
        ],
    )
    .await;

    let inside = app
        .submit_memory(&writer.value, &submit_req("i1", "inside"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    for (idem, node) in [("i2", other), ("i3", masked)] {
        app.submit_memory(&writer.value, &submit_into(idem, "outside", node))
            .await
            .expect("submit");
    }

    // The other crew's row is readable only, and the masked row lies under
    // the grant's own deny: neither is ever served.
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the row inside waits");
    assert_eq!(served.memory.memory_id, inside);
    app.post_verdict(&reviewer.value, inside, Verdict::Approve, None)
        .await
        .expect("approve");
    let served = app.review_next(&reviewer.value).await.expect("review next");
    assert!(served.is_none(), "{served:?}");
}

#[tokio::test]
async fn a_verdict_on_a_row_outside_reviewer_access_is_not_found() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other-crew", boot.root_workspace_id).await;
    let writer = issue(&app, admin, Role::Submitter, "wanda", other).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reading_reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dora",
        vec![grant(crew, Role::Reviewer), grant(other, Role::Reader)],
    )
    .await;

    let row = app
        .submit_memory(&writer.value, &submit_req("i1", "elsewhere"))
        .await
        .expect("submit")
        .receipt
        .memory_id;

    let err = app
        .post_verdict(&reviewer.value, row, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    // Where reader is effective, the refusal names the missing role
    // (refusal order step 3), with no exception for review.
    let err = app
        .post_verdict(&reading_reviewer.value, row, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::GrantRefused {
                workspace_id,
                needed_role: Role::Reviewer,
            } if workspace_id == other
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn r2_refuses_the_author_whatever_grants_its_reviewer_key_holds() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let author_reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "wanda",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;

    let row = app
        .submit_memory(&writer.value, &submit_req("i1", "fact one"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let served = app
        .review_next(&author_reviewer.value)
        .await
        .expect("review next");
    assert!(served.is_none(), "the queue skips lineage-excluded rows");
    let err = app
        .post_verdict(&author_reviewer.value, row, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_service_key_is_refused_review_before_any_lookup() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let repair = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..issue_req(
                    Role::Reviewer,
                    "reconciler",
                    vec![grant(crew, Role::Reviewer)],
                )
            },
        )
        .await
        .expect("issue a service key");
    app.submit_memory(&writer.value, &submit_req("i1", "fact one"))
        .await
        .expect("submit");

    // Its reviewer grant confers review like any other; the attestation, not
    // the grant, keeps it out (ADR-0025 d1).
    let err = app.review_next(&repair.value).await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Reviewer,
                ..
            }
        ),
        "{err:?}"
    );
    let err = app
        .post_verdict(
            &repair.value,
            Uuid::from_u128(0xDEAD),
            Verdict::Approve,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Reviewer,
                ..
            }
        ),
        "refused before the row is looked up: {err:?}"
    );
}

#[tokio::test]
async fn another_key_of_the_same_principal_cannot_get_a_held_row() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let first = agent(&app, admin, "crew/agent-7", crew).await;
    let second = agent(&app, admin, "crew/agent-7", crew).await;

    let row = app
        .submit_memory(&first.value, &submit_req("i1", "a held fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.get_memory(&first.value, row)
        .await
        .expect("the authoring key reads its own held row");
    // Own is the authoring key, never the principal (ADR-0025 d3).
    let err = app.get_memory(&second.value, row).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
}

#[tokio::test]
async fn an_unreadable_derives_from_target_is_not_found() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let first = agent(&app, admin, "crew/agent-7", crew).await;
    let second = agent(&app, admin, "crew/agent-8", crew).await;
    let writer_only = issue(&app, admin, Role::Submitter, "wren", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let held = app
        .submit_memory(&first.value, &submit_req("i1", "a held fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let derive = |idem: &str| SubmitRequest {
        on_similar: Default::default(),
        claim_key: Some(format!("derived-{idem}")),
        derives_from: vec![held],
        ..submit_req(idem, "a derived fact")
    };

    // Another key's held row is indistinguishable from no row at all.
    let err = app
        .submit_memory(&second.value, &derive("d1"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::LineageUnknown(id) if id == held),
        "{err:?}"
    );
    // The author derives from its own row in any state.
    app.submit_memory(&first.value, &derive("d2"))
        .await
        .expect("own held ancestor");

    // Once promoted, a reader of its workspace may derive from it; a key
    // with no reader grant there still may not.
    app.post_verdict(&reviewer.value, held, Verdict::Approve, None)
        .await
        .expect("approve");
    app.submit_memory(&second.value, &derive("d3"))
        .await
        .expect("promoted ancestor within reader access");
    let err = app
        .submit_memory(&writer_only.value, &derive("d4"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::LineageUnknown(id) if id == held),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_promoted_row_derived_from_its_authors_held_row_names_it_to_no_other_key() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let author = agent(&app, admin, "crew/agent-7", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;

    let held = app
        .submit_memory(&author.value, &submit_req("i1", "the canary drains first"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let derived = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            claim_key: Some("fleet-order".to_owned()),
            derives_from: vec![held],
            ..submit_req("i2", "the fleet follows the canary")
        },
    )
    .await;

    // The reader cannot read the held ancestor, so neither get nor recall
    // names it (ADR-0025 d3); its author still sees its own row there.
    let err = app.get_memory(&reader.value, held).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    assert_eq!(
        served_lineage(&app, &reader.value, derived, "fleet").await,
        Vec::<Uuid>::new()
    );
    assert_eq!(
        served_lineage(&app, &author.value, derived, "fleet").await,
        vec![held]
    );

    // Once the ancestor is promoted the reader can read it, and it is named.
    app.post_verdict(&reviewer.value, held, Verdict::Approve, None)
        .await
        .expect("approve the ancestor");
    assert_eq!(
        served_lineage(&app, &reader.value, derived, "fleet").await,
        vec![held]
    );
}

// ---------------------------------------------------------------------------
// Recall: the steering segment and the hit order (ADR-0025 d8)
// ---------------------------------------------------------------------------

/// A first version of `kind` in `workspace_id`.
fn submit_kind(idem: &str, kind: MemoryKind, body: &str, workspace_id: Uuid) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        kind,
        ..submit_into(idem, body, workspace_id)
    }
}

/// The steering ids a recall served, in order.
fn steering_ids(recall: &RecallResult) -> Vec<Uuid> {
    recall.steering.iter().map(|m| m.memory.memory_id).collect()
}

/// The hit ids a recall served, in order.
fn hit_ids_of(recall: &RecallResult) -> Vec<Uuid> {
    recall.hits.iter().map(|h| h.memory.memory_id).collect()
}

/// A recall of `query` at `scope`.
fn recall_at(query: &str, scope: Uuid) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        workspace: Some(scope.into()),
        ..recall_req(query)
    }
}

#[tokio::test]
async fn a_promoted_steering_row_precedes_hits_unranked() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let promote = |req: SubmitRequest| {
        let (writer, reviewer) = (writer.value.clone(), reviewer.value.clone());
        let app = &app;
        async move { promoted(app, &writer, &reviewer, &req).await }
    };

    // One steering row misses the query and the other matches it twice:
    // steering applies by scope and is ordered by promotion, never by the
    // query (retrieval.md, the recall-ordering contract).
    let quiet = promote(submit_kind(
        "s1",
        MemoryKind::Steering,
        "Quote validity dates are mandatory.",
        crew,
    ))
    .await;
    let loud = promote(submit_kind(
        "s2",
        MemoryKind::Steering,
        "canary drain: drain the canary first",
        crew,
    ))
    .await;
    let weaker = promote(submit_req("m1", "the canary drained")).await;
    let stronger = promote(submit_req("m2", "canary drain, then settle")).await;
    let equal = promote(submit_req("m3", "drain the canary slowly")).await;

    let recall = app
        .recall(&reader.value, &recall_req("canary drain"))
        .await
        .expect("recall");
    assert_eq!(steering_ids(&recall), vec![quiet, loud]);
    assert!(
        recall
            .steering
            .iter()
            .all(|m| m.memory.kind == MemoryKind::Steering),
        "steering is never a hit"
    );
    assert_eq!(
        hit_ids_of(&recall),
        vec![stronger, equal, weaker],
        "score descending, then artifact_id ascending"
    );
    let scores: Vec<f32> = recall.hits.iter().map(|h| h.score).collect();
    assert!(
        scores[0] > scores[2],
        "the score is the store's rank: {scores:?}"
    );
    assert!(
        (scores[0] - scores[1]).abs() < f32::EPSILON,
        "two terms each: {scores:?}"
    );
}

#[tokio::test]
async fn ancestor_steering_applies_to_a_child_scope() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quotes = workspace(&app, admin, "quotes", crew).await;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;

    // The child's row is promoted first: depth from the root orders the
    // segment before promotion time does.
    let local = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quotes are in USD/t.", quotes),
    )
    .await;
    let standing = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind(
            "s2",
            MemoryKind::Steering,
            "Treat undated quotes as expired.",
            crew,
        ),
    )
    .await;

    let recall = app
        .recall(&reader.value, &recall_at("anything", quotes))
        .await
        .expect("recall");
    assert_eq!(steering_ids(&recall), vec![standing, local]);
    assert!(recall.hits.is_empty(), "steering is never a hit");
}

#[tokio::test]
async fn child_steering_does_not_apply_to_the_parent() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quotes = workspace(&app, admin, "quotes", crew).await;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    for (idem, kind, body) in [
        ("s1", MemoryKind::Steering, "Quote the canary in USD/t."),
        ("m1", MemoryKind::Memory, "the canary quote is 412 USD/t"),
    ] {
        promoted(
            &app,
            &writer.value,
            &reviewer.value,
            &submit_kind(idem, kind, body, quotes),
        )
        .await;
    }

    // The child is searched for hits at the parent; its steering belongs to
    // another crew and does not apply there.
    let recall = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert!(recall.steering.is_empty(), "{:?}", steering_ids(&recall));
    assert_eq!(recall.hits.len(), 1, "the subtree is searched");
}

#[tokio::test]
async fn steering_on_an_unreadable_ancestor_is_not_served() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quotes = workspace(&app, admin, "quotes", crew).await;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let standing = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind(
            "s1",
            MemoryKind::Steering,
            "Treat undated quotes as expired.",
            crew,
        ),
    )
    .await;

    // Steering is bounded by read access: a key that reads only the child
    // is served none of the parent's, and a key that reads the parent is.
    let narrow = issue(&app, admin, Role::Reader, "rhea", quotes).await;
    let recall = app
        .recall(&narrow.value, &recall_req("anything"))
        .await
        .expect("recall");
    assert!(recall.steering.is_empty(), "{:?}", steering_ids(&recall));
    let wide = issue(&app, admin, Role::Reader, "rhea-wide", crew).await;
    let recall = app
        .recall(&wide.value, &recall_at("anything", quotes))
        .await
        .expect("recall");
    assert_eq!(steering_ids(&recall), vec![standing]);
}

#[tokio::test]
async fn kinds_decides_whether_the_steering_list_is_served_and_narrows_the_hits() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let mut ids = Vec::new();
    for (idem, kind, body) in [
        (
            "s1",
            MemoryKind::Steering,
            "Drain the canary before any quote.",
        ),
        ("m1", MemoryKind::Memory, "the canary drained at noon"),
        (
            "d1",
            MemoryKind::DerivedFact,
            "the canary drains in an hour",
        ),
    ] {
        ids.push(
            promoted(
                &app,
                &writer.value,
                &reviewer.value,
                &submit_kind(idem, kind, body, crew),
            )
            .await,
        );
    }
    let [steering, memory, derived] = ids.try_into().expect("three rows");

    // (kinds, steering served, hits, hits asked) under ADR-0092 d2.
    for (kinds, steered, hits, asked) in [
        (vec![MemoryKind::DerivedFact], false, vec![derived], true),
        (vec![MemoryKind::Memory], false, vec![memory], true),
        (
            vec![MemoryKind::Memory, MemoryKind::Steering],
            true,
            vec![memory],
            true,
        ),
        (vec![MemoryKind::Steering], true, Vec::new(), false),
        (Vec::new(), true, vec![memory, derived], true),
    ] {
        let recall = app
            .recall(
                &reader.value,
                &RecallRequest {
                    sources: None,
                    timings: false,
                    kinds: kinds.clone(),
                    ..recall_req("canary")
                },
            )
            .await
            .expect("recall");
        let expected = if steered { vec![steering] } else { Vec::new() };
        assert_eq!(steering_ids(&recall), expected, "kinds {kinds:?}");
        assert_eq!(recall.steering_requested, steered, "kinds {kinds:?}");
        assert_eq!(hit_ids_of(&recall), hits, "kinds {kinds:?}");
        assert_eq!(recall.hits_requested, asked, "kinds {kinds:?}");
    }
}

// ---------------------------------------------------------------------------
// Issuance (ADR-0025 d2)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn issuance_never_inherits_the_issuers_default() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sub = workspace(&app, admin, "sub", crew).await;

    // The issuer's default is the root; no issued key ever takes it.
    let zero = issue_with(&app, admin, Role::Submitter, "w0", Vec::new()).await;
    assert_eq!(zero.default_workspace, None, "a zero-grant key has none");
    let first = issue_with(
        &app,
        admin,
        Role::Contributor,
        "w1",
        vec![grant(crew, Role::Submitter), grant(sub, Role::Reader)],
    )
    .await;
    assert_eq!(
        first.default_workspace,
        Some(crew),
        "the first grant's node"
    );
    let named = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                default_workspace: Some(sub.into()),
                ..issue_req(Role::Submitter, "w2", vec![grant(crew, Role::Submitter)])
            },
        )
        .await
        .expect("issue");
    assert_eq!(
        named.default_workspace,
        Some(sub),
        "a covered default is kept"
    );

    // The journal says the same: key.issued carries the default it chose.
    let journalled: Vec<_> = journal(&store, boot.tenant_id)
        .await
        .iter()
        .filter(|e| e.envelope.event_type == event_types::KEY_ISSUED)
        .filter(|e| {
            [zero.key_id, first.key_id, named.key_id]
                .iter()
                .any(|k| e.envelope.payload["key_id"] == k.to_string())
        })
        .map(|e| e.envelope.payload["default_workspace_id"].clone())
        .collect();
    assert_eq!(
        journalled,
        vec![
            serde_json::Value::Null,
            serde_json::json!(crew.to_string()),
            serde_json::json!(sub.to_string()),
        ]
    );
}

#[tokio::test]
async fn a_default_no_grant_covers_is_refused() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sibling = workspace(&app, admin, "sibling", boot.root_workspace_id).await;
    let masked = workspace(&app, admin, "masked", crew).await;
    let head = app.verify_chain(admin).await.expect("verify").seq;

    let masking = GrantRequest {
        node: crew.into(),
        role: Role::Submitter,
        deny: vec![masked.into()],
        covers: Covers::Subtree,
        create: false,
    };
    for default in [sibling, masked, boot.root_workspace_id] {
        let err = app
            .issue_key(
                admin,
                &IssueKeyRequest {
                    default_workspace: Some(default.into()),
                    ..issue_req(Role::Submitter, "w", vec![masking.clone()])
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::DefaultUncovered { workspace } if *workspace == Reference::Id(default)),
            "{err:?}"
        );
    }
    assert_eq!(
        app.verify_chain(admin).await.expect("verify").seq,
        head,
        "a refused issuance journals nothing"
    );
}

/// A contributor key carries at least one reader and one submitter grant:
/// one issued without either is refused as `contributor_grants`, after the
/// grants' nodes are found, and the server adds no grant and journals
/// nothing (ADR-0093 d2). A submitter key with a reader grant is refused at
/// step 3, as any inadmissible grant is.
#[tokio::test]
async fn a_contributor_key_without_a_reader_or_a_submitter_grant_is_refused_and_journals_nothing() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let head = app.verify_chain(admin).await.expect("verify").seq;
    for grants in [
        vec![],
        vec![grant(crew, Role::Reader)],
        vec![grant(crew, Role::Submitter)],
    ] {
        let err = app
            .issue_key(admin, &issue_req(Role::Contributor, "c", grants.clone()))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::ContributorGrants),
            "{grants:?}: {err:?}"
        );
    }
    // A node the tenant does not hold is told first (step 4).
    let err = app
        .issue_key(
            admin,
            &issue_req(
                Role::Contributor,
                "c",
                vec![grant(Uuid::from_u128(0xDEAD), Role::Submitter)],
            ),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = app
        .issue_key(
            admin,
            &issue_req(
                Role::Submitter,
                "s",
                vec![grant(crew, Role::Submitter), grant(crew, Role::Reader)],
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::IssuerCeiling {
                role: Role::Reader,
                grant_index: Some(1),
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(
        app.verify_chain(admin).await.expect("verify").seq,
        head,
        "a refused issuance journals nothing"
    );
    let issued = issue_with(
        &app,
        admin,
        Role::Contributor,
        "c",
        vec![grant(crew, Role::Submitter), grant(crew, Role::Reader)],
    )
    .await;
    assert_eq!(
        issued.access.grants.len(),
        2,
        "the server takes exactly the grants it is sent"
    );
}

#[tokio::test]
async fn issuance_refuses_in_the_issuance_order_and_journals_nothing() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sibling = workspace(&app, admin, "sibling", boot.root_workspace_id).await;
    let head = app.verify_chain(admin).await.expect("verify").seq;

    // 1. The two-key rule runs first, even where admissibility also fails.
    let err = app
        .issue_key(
            admin,
            &issue_req(Role::Admin, "a", vec![grant(crew, Role::Reviewer)]),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RoleExclusive), "{err:?}");
    // 3. The first inadmissible grant, by its 0-based index.
    let err = app
        .issue_key(
            admin,
            &issue_req(
                Role::Contributor,
                "w",
                vec![grant(crew, Role::Reader), grant(crew, Role::Reviewer)],
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::IssuerCeiling {
                role: Role::Reviewer,
                admissible,
                grant_index: Some(1),
            } if admissible == admissible_grant_roles(Role::Contributor)
        ),
        "{err:?}"
    );
    // 4. A grant node or deny node the tenant does not hold.
    for g in [
        grant(Uuid::from_u128(0xDEAD), Role::Submitter),
        GrantRequest {
            node: crew.into(),
            role: Role::Submitter,
            deny: vec![Uuid::from_u128(0xDEAD).into()],
            covers: Covers::Subtree,
            create: false,
        },
    ] {
        let err = app
            .issue_key(admin, &issue_req(Role::Contributor, "w", vec![g]))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    // 5. A deny outside its own grant's subtree.
    let err = app
        .issue_key(
            admin,
            &issue_req(
                Role::Contributor,
                "w",
                vec![
                    grant(sibling, Role::Reader),
                    GrantRequest {
                        node: crew.into(),
                        role: Role::Submitter,
                        deny: vec![sibling.into()],
                        covers: Covers::Subtree,
                        create: false,
                    },
                ],
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            AppError::DenyOutsideGrant {
                grant_index: 1,
                subtree_node,
            } if *subtree_node == Reference::Id(sibling)
        ),
        "{err:?}"
    );
    assert_eq!(app.verify_chain(admin).await.expect("verify").seq, head);
}

/// `key.issued` journals the key's credential, so a re-fold or a follower
/// rebuilds `api_keys.credential` from the journal alone (event-catalog.md
/// `key.issued`; ADR-0031 d7, d12).
#[tokio::test]
async fn key_issued_journals_the_keys_credential() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let issued = issue_with(
        &app,
        &boot.admin_key.value,
        Role::Reader,
        "crew/agent-credential",
        vec![grant(crew, Role::Reader)],
    )
    .await;
    let tail = journal(&store, boot.tenant_id).await;
    let key_issued = &tail[usize::try_from(issued.access.issued_seq - 1).expect("seq")].envelope;
    assert_eq!(key_issued.event_type, event_types::KEY_ISSUED);
    assert_eq!(key_issued.payload["credential"], "bearer");
    let admin_issued = tail
        .iter()
        .map(|e| &e.envelope)
        .find(|e| {
            e.event_type == event_types::KEY_ISSUED
                && e.payload["key_id"] == boot.admin_key.key_id.to_string()
        })
        .expect("the admin key's key.issued");
    assert_eq!(admin_issued.payload["credential"], "bearer");
}

#[tokio::test]
async fn issuance_journals_the_key_then_each_grant_with_its_own_seq_as_its_epoch() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sub = workspace(&app, admin, "sub", crew).await;

    let issued = issue_with(
        &app,
        admin,
        Role::Contributor,
        "crew/agent-7",
        vec![
            GrantRequest {
                node: crew.into(),
                role: Role::Submitter,
                deny: vec![sub.into()],
                covers: Covers::Subtree,
                create: false,
            },
            grant(crew, Role::Reader),
        ],
    )
    .await;
    let epochs: Vec<u64> = issued.access.grants.iter().map(|g| g.epoch).collect();
    assert_eq!(
        epochs,
        vec![issued.access.issued_seq + 1, issued.access.issued_seq + 2]
    );
    assert_eq!(
        issued.access.permission_epoch(),
        issued.access.issued_seq + 2
    );
    assert_eq!(
        issued.access.grants[0].grant.deny,
        vec![sub],
        "never dropped"
    );

    let tail = journal(&store, boot.tenant_id).await;
    let at = |seq: u64| &tail[usize::try_from(seq - 1).expect("seq")].envelope;
    let key_issued = at(issued.access.issued_seq);
    assert_eq!(key_issued.event_type, event_types::KEY_ISSUED);
    // The admin act the issuance is journals first, and every effect names
    // it (ADR-0097 d2).
    let act = at(issued.access.issued_seq - 1);
    assert_eq!(act.event_type, event_types::ADMIN_ACT);
    let act_id = act.payload["act_id"].clone();
    assert_eq!(
        key_issued.payload,
        serde_json::json!({
            "act_id": act_id,
            "key_id": issued.key_id.to_string(),
            "role": "contributor",
            "principal": "crew/agent-7",
            "issued_by_key_id": boot.admin_key.key_id.to_string(),
            "expiry": null,
            "value_disclosed": false,
            "used_by": "agent",
            "default_workspace_id": crew.to_string(),
            // The name the issuance gave, and, sent no crew, a null crew
            // (event-catalog.md `key.issued`; ADR-0026 d8, d9).
            "name": issued.name.as_str(),
            "crew_id": null,
            "credential": "bearer",
            // A tenant key names no user (ADR-0044 d2).
            "user": null,
            // Sent none, the issuance default (ADR-0037 d4).
            "guardrail_scope": "ancestors",
            // An agent key's default binding (ADR-0085 d7).
            "binding": {"kind": "latest"},
        })
    );
    for record in &issued.access.grants {
        let event = at(record.epoch);
        assert_eq!(event.event_type, event_types::GRANT_ISSUED);
        assert_eq!(
            event.payload,
            serde_json::json!({
                "grant_id": record.grant.grant_id.to_string(),
                "key_id": issued.key_id.to_string(),
                "workspace_node_id": record.grant.node.to_string(),
                "role": record.grant.role.as_str(),
                "deny": record
                    .grant
                    .deny
                    .iter()
                    .map(|d| serde_json::json!({ "subtree_node_id": d.to_string() }))
                    .collect::<Vec<_>>(),
                "covers": "subtree",
                "epoch": record.epoch,
                "act_id": act_id,
            })
        );
    }
    assert!(
        tail.iter()
            .all(|e| !e.envelope.payload.to_string().contains(&issued.value)),
        "the value is never journalled"
    );
}

#[tokio::test]
async fn a_failed_grant_commit_discloses_no_key_value() {
    let store = MemStore::new().refusing_next_commit_of(event_types::GRANT_ISSUED);
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;

    // The caller gets the store's refusal and no value; the value exists
    // nowhere else (ADR-0025 d2).
    let err = app
        .issue_key(
            admin,
            &issue_req(
                Role::Contributor,
                "crew/agent-7",
                vec![grant(crew, Role::Submitter), grant(crew, Role::Reader)],
            ),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Store(_)), "{err:?}");

    // An admin's issuance is one act: its admin.act, key.issued and grants
    // commit as one chain, so a refused grant journals none of them
    // (ADR-0097 d2, d30).
    let tail = journal(&store, boot.tenant_id).await;
    assert_eq!(
        tail.len(),
        5,
        "genesis, root, admin key, the crew and its admin act, and nothing of the failed issuance"
    );

    // The refusal was one-shot: the next issuance completes.
    issue(&app, admin, Role::Reader, "rhea", crew).await;
}

/// An admin's issuance whose grant is refused leaves no key behind: the
/// one chain of its act journals nothing, and its name resolves to nothing
/// (ADR-0097 d2, d30; ADR-0026 d10).
#[tokio::test]
async fn an_admin_issuance_whose_grant_is_refused_leaves_no_key() {
    let store = MemStore::new().refusing_next_commit_of(event_types::GRANT_ISSUED);
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let req = issue_req(
        Role::Submitter,
        "crew/agent-7",
        vec![grant(crew, Role::Submitter)],
    );
    app.issue_key(admin, &req)
        .await
        .expect_err("the grant's commit is refused");
    let err = app
        .key(admin, Reference::Name(req.name.clone()))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let _ = crew;
}

// ---------------------------------------------------------------------------
// The workspace read: the caller's children, verbs and epoch (ADR-0025 d14)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn workspace_info_names_the_verbs_this_keys_grants_confer() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let agent = agent(&app, admin, "crew/agent-7", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dana",
        vec![grant(crew, Role::Reader), grant(crew, Role::Reviewer)],
    )
    .await;
    let service = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..issue_req(
                    Role::Reviewer,
                    "reconciler",
                    vec![grant(crew, Role::Reader), grant(crew, Role::Reviewer)],
                )
            },
        )
        .await
        .expect("issue a service key");

    // The union over the effective grant roles, in table order without
    // duplicates (roles-and-keys.md effective verbs).
    for (key, verbs) in [
        (
            &agent,
            vec![
                "recall",
                "read",
                "graph_read",
                "events_tail",
                "remember",
                "learn",
                "attach",
                "supersede",
                "propose_brief",
            ],
        ),
        (&reader, vec!["recall", "read", "graph_read", "events_tail"]),
        (
            &reviewer,
            vec![
                "recall",
                "read",
                "graph_read",
                "events_tail",
                "propose",
                "review",
                "supersede",
                "propose_brief",
            ],
        ),
        // A service key is refused review whatever its grants (ADR-0025 d1).
        (
            &service,
            vec![
                "recall",
                "read",
                "graph_read",
                "events_tail",
                "propose",
                "supersede",
                "propose_brief",
            ],
        ),
    ] {
        let info = app
            .workspace_info(&key.value, Some(crew.into()))
            .await
            .expect("a readable node");
        assert_eq!(info.my_effective_verbs, verbs, "{}", key.principal);
    }
}

#[tokio::test]
async fn workspace_info_lists_only_readable_children() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let beta = workspace(&app, admin, "beta", crew).await;
    let sealed = workspace(&app, admin, "sealed", crew).await;
    let a_zulu = workspace(&app, admin, "a-zulu", crew).await;
    let alpha = workspace(&app, admin, "alpha", crew).await;
    let quarantine = workspace(&app, admin, "quarantine", crew).await;
    let reader = issue_with(
        &app,
        admin,
        Role::Reader,
        "rhea",
        vec![GrantRequest {
            node: crew.into(),
            role: Role::Reader,
            deny: vec![sealed.into()],
            covers: Covers::Subtree,
            create: false,
        }],
    )
    .await;
    app.deny_key(admin, reader.key_id.into(), quarantine.into())
        .await
        .expect("deny");

    // A child its grant's own deny masks and a child a global denial covers
    // are absent, not marked; the rest are ordered by path_leaf in byte
    // order, so "a-zulu" sorts before "alpha", where a collation that skips
    // the hyphen would put it after.
    let info = app
        .workspace_info(&reader.value, Some(crew.into()))
        .await
        .expect("a readable node");
    assert_eq!(
        info.children
            .iter()
            .map(|c| (c.workspace_id, c.name.as_str(), c.status.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (a_zulu, "a-zulu", "development"),
            (alpha, "alpha", "development"),
            (beta, "beta", "development"),
        ]
    );
}

#[tokio::test]
async fn an_unreadable_workspace_is_not_found() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let sibling = workspace(&app, admin, "sibling", boot.root_workspace_id).await;
    let quarantine = workspace(&app, admin, "quarantine", crew).await;
    let agent = agent(&app, admin, "crew/agent-7", crew).await;
    let writer = issue_with(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![grant(crew, Role::Submitter), grant(sibling, Role::Reader)],
    )
    .await;
    app.deny_key(admin, agent.key_id.into(), quarantine.into())
        .await
        .expect("deny");

    // A sibling, an ancestor of the granted node, a node no tenant holds and
    // a globally denied child all answer as absence.
    for node in [
        sibling,
        boot.root_workspace_id,
        Uuid::from_u128(0xDEAD),
        quarantine,
    ] {
        let err = app
            .workspace_info(&agent.value, Some(node.into()))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{node}: {err:?}");
    }
    // Writer alone does not read the node (refusal order step 4).
    let err = app
        .workspace_info(&writer.value, Some(crew.into()))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    // An admin key reads structure by its key role, the denied child
    // included, and a node no tenant holds is absent to it too (ADR-0026
    // d15).
    for node in [crew, quarantine] {
        app.workspace_info(admin, Some(node.into()))
            .await
            .expect("the admin reads the structure");
    }
    let err = app
        .workspace_info(admin, Some(Uuid::from_u128(0xDEAD).into()))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
}

#[tokio::test]
async fn an_omitted_workspace_resolves_to_the_default_only_after_the_verb_ceiling() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let second_admin = issue_with(&app, admin, Role::Admin, "bob-admin", vec![]).await;
    assert_eq!(second_admin.default_workspace, None);
    let agent = agent(&app, admin, "crew/agent-7", crew).await;
    let unscoped = issue_with(&app, admin, Role::Reader, "rhea", vec![]).await;

    // An admin key reads structure by its key role (ADR-0026 d15), so the
    // default resolves for it as for any key past step 1: the bootstrap
    // admin reads the root it defaults to, and a zero-grant admin with no
    // default is refused by name.
    let root = app.workspace_info(admin, None).await.expect("the default");
    assert_eq!(root.workspace.workspace_id, boot.root_workspace_id);
    let err = app
        .workspace_info(&second_admin.value, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::WorkspaceUnresolved), "{err:?}");
    // Past step 1, a key with no default is refused by name, and a key with
    // one reads it as if it had named it.
    let err = app.workspace_info(&unscoped.value, None).await.unwrap_err();
    assert!(matches!(err, AppError::WorkspaceUnresolved), "{err:?}");
    assert_eq!(
        app.workspace_info(&agent.value, None)
            .await
            .expect("default"),
        app.workspace_info(&agent.value, Some(crew.into()))
            .await
            .expect("named")
    );
}

/// The status is one stored column: `workspace.create` stores `development`
/// on a new node and the tenant's bootstrap stores `protected` on the
/// universe root, the read serves what the row stores, and each create
/// event's payload spells the status it stored (ADR-0009 d1).
#[tokio::test]
async fn a_created_workspace_is_development_and_the_universe_root_is_committed_as_stored() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let t = boot.tenant_id;

    let root = store
        .workspace(t, boot.root_workspace_id)
        .await
        .expect("read")
        .expect("the root");
    assert_eq!(root.status, WorkspaceStatus::Protected);
    let created = store
        .workspace(t, crew)
        .await
        .expect("read")
        .expect("the crew node");
    assert_eq!(created.status, WorkspaceStatus::Development);

    let stored: Vec<(String, String)> = journal(&store, t)
        .await
        .iter()
        .filter(|e| e.envelope.event_type == event_types::WORKSPACE_CREATE)
        .map(|e| {
            (
                e.envelope.payload["workspace_id"]
                    .as_str()
                    .expect("id")
                    .to_owned(),
                e.envelope.payload["status"]
                    .as_str()
                    .expect("status")
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        stored,
        vec![
            (boot.root_workspace_id.to_string(), "protected".to_owned()),
            (crew.to_string(), "development".to_owned()),
        ]
    );
}

#[tokio::test]
async fn the_derived_path_follows_parent_ids_from_universe() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", boot.root_workspace_id).await;

    let root = app
        .workspace_info(&reader.value, Some(boot.root_workspace_id.into()))
        .await
        .expect("the root");
    assert_eq!(root.path, "universe");
    assert_eq!(root.workspace.parent_id, None);
    // The universe root is permanently protected (workspaces.md).
    assert_eq!(root.workspace.status, WorkspaceStatus::Protected);

    let leaf = app
        .workspace_info(&reader.value, Some(quarter.into()))
        .await
        .expect("the leaf");
    assert_eq!(leaf.path, "universe.crew.q1-2027");
    assert_eq!(leaf.workspace.parent_id, Some(crew));
    assert_eq!(leaf.workspace.status, WorkspaceStatus::Development);
    let middle = app
        .workspace_info(&reader.value, Some(crew.into()))
        .await
        .expect("the crew");
    assert_eq!(middle.path, "universe.crew");
    assert_eq!(
        middle
            .children
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["q1-2027"]
    );
}

#[tokio::test]
async fn the_permission_epoch_moves_when_a_global_denial_is_journalled() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarantine = workspace(&app, admin, "quarantine", crew).await;
    let agent = agent(&app, admin, "crew/agent-7", crew).await;
    let epoch = || async {
        app.workspace_info(&agent.value, Some(crew.into()))
            .await
            .expect("a readable node")
            .permission_epoch
    };

    // The latest of the key's key.issued and grant.issued seqs.
    let issued = epoch().await;
    assert_eq!(issued, agent.access.permission_epoch());
    assert_eq!(issued, agent.access.grants[1].epoch);

    // Journal events about other things leave it where it is.
    app.submit_memory(&agent.value, &submit_req("i1", "the canary drains first"))
        .await
        .expect("submit");
    issue(&app, admin, Role::Reader, "rhea", crew).await;
    assert_eq!(epoch().await, issued);

    // A denial on another subtree keeps the node readable and moves the
    // epoch to the denial's own key.denied seq.
    let denial = app
        .deny_key(admin, agent.key_id.into(), quarantine.into())
        .await
        .expect("deny");
    assert!(denial.epoch > issued);
    assert_eq!(epoch().await, denial.epoch);
}

/// A crew record named `metals-crew`, created by the admin.
async fn metals_crew(app: &TestApp, admin: &str) -> oml_app::types::CrewRecord {
    app.create_crew(
        admin,
        &CrewCreateRequest {
            name: name("metals-crew"),
            charter_uri: Some("https://crews.example.com/metals/charter.md".to_owned()),
            external_manager: None,
        },
    )
    .await
    .expect("create crew")
}

/// `crew` on workspace create is a crew record's id or name; the workspace
/// read serves the record from the store, and `workspace.create` journals
/// its `crew_id` in place of the crew object the PoC copied in (ADR-0026
/// d8; event-catalog.md `workspace.create`).
#[tokio::test]
async fn a_workspace_names_its_crew_record_by_name_and_the_read_serves_the_record() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let crew = metals_crew(&app, admin).await;
    let created = app
        .create_workspace(
            admin,
            &name("metals"),
            Some(boot.root_workspace_id.into()),
            Some(by_name("metals-crew")),
        )
        .await
        .expect("create");
    let (path, created) = (created.path, created.workspace);
    assert_eq!(created.crew_id, Some(crew.crew_id));
    let bare = workspace(&app, admin, "bare", boot.root_workspace_id).await;
    let reader = issue_with(
        &app,
        admin,
        Role::Reader,
        "rhea",
        vec![
            grant(created.workspace_id, Role::Reader),
            grant(bare, Role::Reader),
        ],
    )
    .await;

    let info = app
        .workspace_info(&reader.value, Some(created.workspace_id.into()))
        .await
        .expect("read");
    assert_eq!(info.crew, Some(crew.clone()), "the record, read back");
    // The create answers with the path the read derives.
    assert_eq!(path, "universe.metals");
    assert_eq!(info.path, path);
    let info = app
        .workspace_info(&reader.value, Some(bare.into()))
        .await
        .expect("read");
    assert_eq!(info.crew, None);

    // The journal carries the crew record's id, so the fold is
    // reproducible from it.
    let tail = journal(&store, boot.tenant_id).await;
    let create = tail
        .iter()
        .find(|e| {
            e.envelope.event_type == event_types::WORKSPACE_CREATE
                && e.envelope.payload["workspace_id"] == created.workspace_id.to_string()
        })
        .expect("the create is journalled");
    assert_eq!(create.envelope.payload["crew_id"], crew.crew_id.to_string());
    assert!(create.envelope.payload.get("crew").is_none());
    assert_eq!(create.envelope.payload["status"], "development");

    // A crew that names no crew record of the tenant is absent, checked
    // after the parent and before the name: nothing is journalled.
    let head = journal(&store, boot.tenant_id).await.len();
    for crew_ref in [by_name("nowhere-crew"), Uuid::from_u128(0xDEAD).into()] {
        let err = app
            .create_workspace(
                admin,
                &name("orphan"),
                Some(boot.root_workspace_id.into()),
                Some(crew_ref),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    // The crew-metadata update points a workspace at a crew record, by name,
    // journalled as `workspace.crew_updated` with its `crew_id`.
    let pointed = app
        .set_workspace_crew(admin, by_name("bare"), by_name("metals-crew"))
        .await
        .expect("point bare at the crew");
    assert_eq!(pointed.crew_id, Some(crew.crew_id));
    let info = app
        .workspace_info(&reader.value, Some(bare.into()))
        .await
        .expect("read");
    assert_eq!(info.crew, Some(crew.clone()));
    let tail = journal(&store, boot.tenant_id).await;
    let updated = tail.last().expect("the update is journalled");
    assert_eq!(
        updated.envelope.event_type,
        event_types::WORKSPACE_CREW_UPDATED
    );
    // A workspace's crew is an admin act, whose act_id the effect names
    // (ADR-0097 d2).
    assert!(updated.envelope.payload["act_id"].is_string());
    assert_eq!(
        updated.envelope.payload,
        json!({
            "workspace_id": bare.to_string(),
            "crew_id": crew.crew_id.to_string(),
            "act_id": updated.envelope.payload["act_id"],
        })
    );
}

/// A crew record's charter URI and external manager change by
/// `crew.updated`, which carries the full new values; its name never
/// changes. Crew verbs are the admin key role's (ADR-0026 d8; http-api.md
/// crews).
#[tokio::test]
async fn a_crew_update_changes_its_charter_and_manager_and_never_its_name() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew_wa) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let metals = metals_crew(&app, admin).await;
    let redline = app
        .create_crew(
            admin,
            &CrewCreateRequest {
                name: name("redline"),
                charter_uri: None,
                external_manager: Some("crewd.example.com".to_owned()),
            },
        )
        .await
        .expect("create crew");
    let created = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::CREW_CREATED)
        .expect("crew.created");
    assert_eq!(
        created.envelope.payload,
        json!({
            "crew_id": redline.crew_id.to_string(),
            "name": "redline",
            "charter_uri": Value::Null,
            "external_manager": "crewd.example.com",
            "created_by_key_id": boot.admin_key.key_id.to_string(),
            // A crew is an admin act, whose act_id the effect names
            // (ADR-0097 d2).
            "act_id": created.envelope.payload["act_id"],
        })
    );
    assert!(created.envelope.payload["act_id"].is_string());

    let updated = app
        .update_crew(
            admin,
            by_name("metals-crew"),
            &CrewUpdate {
                charter_uri: None,
                external_manager: Some("crewd.example.com".to_owned()),
            },
        )
        .await
        .expect("update");
    assert_eq!(updated.name, metals.name, "the name never changes");
    assert_eq!(
        updated.charter_uri, metals.charter_uri,
        "kept when not sent"
    );
    assert_eq!(
        updated.external_manager.as_deref(),
        Some("crewd.example.com")
    );
    let event = journal(&store, boot.tenant_id)
        .await
        .pop()
        .expect("crew.updated");
    assert_eq!(event.envelope.event_type, event_types::CREW_UPDATED);
    assert_eq!(
        event.envelope.payload,
        json!({
            "crew_id": metals.crew_id.to_string(),
            "charter_uri": "https://crews.example.com/metals/charter.md",
            "external_manager": "crewd.example.com",
            "updated_by_key_id": boot.admin_key.key_id.to_string(),
            "act_id": event.envelope.payload["act_id"],
        }),
        "the full new values"
    );
    assert_eq!(
        app.crew(admin, metals.crew_id.into()).await.expect("show"),
        updated
    );
    assert_eq!(
        app.crews(admin, None, 50).await.expect("list").items,
        vec![updated.clone(), redline.clone()],
        "in name order"
    );

    // An update that changes nothing is refused, and so is an unknown crew.
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .update_crew(admin, by_name("redline"), &CrewUpdate::default())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::EmptyCrewUpdate), "{err:?}");
    let err = app
        .update_crew(
            admin,
            by_name("nowhere"),
            &CrewUpdate {
                charter_uri: Some("https://crews.example.com/x.md".to_owned()),
                external_manager: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = app.crew(admin, by_name("nowhere")).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    // A second crew under a taken name.
    let err = app
        .create_crew(
            admin,
            &CrewCreateRequest {
                name: name("redline"),
                charter_uri: None,
                external_manager: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::NameTaken { kind: NamedKind::Crew, name } if name.as_str() == "redline"),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    // No agent role reaches a crew verb (R1).
    let writer = agent(&app, admin, "wanda", crew_wa).await;
    let err = app.crews(&writer.value, None, 50).await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Contributor,
                ..
            }
        ),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------------
// Supersession: the tip moves only at ratification, by compare-and-set;
// retirement is a supersession; edit-as-proposal (ADR-0025 d10, d11)
// ---------------------------------------------------------------------------

/// A writer key on `crew` (writer and reader), a reader key, and a reviewer
/// key with reviewer and reader, each under its own principal.
async fn crew_keys(app: &TestApp, admin: &str, crew: Uuid) -> (IssuedKey, IssuedKey, IssuedKey) {
    let writer = agent(app, admin, "wanda", crew).await;
    let reader = issue(app, admin, Role::Reader, "rhea", crew).await;
    let reviewer = issue_with(
        app,
        admin,
        Role::Reviewer,
        "dana",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;
    (writer, reader, reviewer)
}

#[tokio::test]
async fn a_supersession_leaves_the_old_tip_served_to_others_until_a_non_author_ratifies() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;
    let authors_reviewer = issue(&app, admin, Role::Reviewer, "wanda", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;

    // Other keys keep the old tip: it reads promoted and tip, it is their
    // one hit, and the held successor does not exist for them (R3).
    let old = app.get_memory(&reader.value, first).await.expect("get");
    assert_eq!(old.memory.status, MemoryStatus::Promoted);
    assert!(old.memory.is_tip);
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![first]);
    let err = app.get_memory(&reader.value, successor).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");

    // The author's principal cannot ratify, under any key (R2).
    let err = app
        .post_verdict(&authors_reviewer.value, successor, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Verdict(_)), "{err:?}");
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![first]);

    // A non-author ratifies: only now does the successor replace the tip.
    app.post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .expect("ratify");
    assert_eq!(
        hit_ids(&app, &reader.value, "canary").await,
        vec![successor]
    );
    let old = app.get_memory(&reader.value, first).await.expect("get");
    assert_eq!(old.memory.status, MemoryStatus::Promoted);
    assert!(
        !old.memory.is_tip,
        "a superseded version is promoted, tip false"
    );
}

#[tokio::test]
async fn ratifying_a_supersession_journals_one_lifecycle_supersede_and_flips_the_tip_once() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    let before = journal(&store, boot.tenant_id).await.len();
    app.post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .expect("ratify");

    let events = journal(&store, boot.tenant_id).await;
    let ratified: Vec<_> = events[before..].iter().map(|e| &e.envelope).collect();
    let types: Vec<&str> = ratified.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(
        types,
        vec![
            event_types::REVIEW_APPROVE,
            event_types::LIFECYCLE_SUPERSEDE
        ],
        "one event flips the tip, never a promote beside it"
    );
    let supersede = &ratified[1].payload;
    assert_eq!(supersede["claim_key"], "claim-i1");
    assert_eq!(supersede["workspace_id"], crew.to_string());
    assert_eq!(supersede["new_artifact_id"], successor.to_string());
    assert_eq!(supersede["new_version"], 2);
    assert_eq!(supersede["replaces_artifact_id"], first.to_string());
    assert_eq!(supersede["replaces_version"], 1);
    assert_eq!(supersede["retirement"], false);
    assert_eq!(supersede["self_signed"], false);
    assert_eq!(
        supersede["ratification_event_id"],
        ratified[0].event_id.to_string()
    );

    // The first version's promotion was a lifecycle.promote with no
    // previous tip; it is the claim's only one.
    let promotes: Vec<_> = events
        .iter()
        .filter(|e| e.envelope.event_type == event_types::LIFECYCLE_PROMOTE)
        .collect();
    assert_eq!(promotes.len(), 1);
    let promote = &promotes[0].envelope.payload;
    assert_eq!(promote["artifact_id"], first.to_string());
    assert_eq!(promote["version"], 1);
    assert_eq!(promote["previous_tip_version"], serde_json::Value::Null);

    // One served tip: the successor's.
    let tip = store
        .claim_tip(boot.tenant_id, crew, "claim-i1")
        .await
        .expect("tip")
        .expect("the claim has a tip");
    assert_eq!(tip.memory_id, successor);
    assert!(tip.promoted_at.is_some());
    let old = store
        .memory(boot.tenant_id, first)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(old.status, MemoryStatus::Promoted);
    assert!(!old.is_tip);
}

#[tokio::test]
async fn a_supersession_whose_target_lost_the_tip_is_tip_conflict_at_verdict_and_journals_nothing()
{
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let editor = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "eddie",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    // Two held successors of one tip: the author's revision and a
    // reviewer's edit-as-proposal.
    let revision = app
        .supersede(&writer.value, &supersede_req("sup-w", first, "revision"))
        .await
        .expect("revision")
        .receipt;
    let edit = app
        .supersede(&editor.value, &supersede_req("sup-e", first, "edit"))
        .await
        .expect("edit")
        .receipt;
    assert_eq!((revision.version, edit.version), (2, 3));

    app.post_verdict(&reviewer.value, revision.memory_id, Verdict::Approve, None)
        .await
        .expect("the first ratified takes the tip");
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .post_verdict(&reviewer.value, edit.memory_id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TipConflict {
                current_tip: Some(VersionRef {
                    artifact_id,
                    version: 2,
                })
            } if artifact_id == revision.memory_id
        ),
        "{err:?}"
    );
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        head,
        "a lost compare-and-set journals nothing"
    );
    let stale = store
        .memory(boot.tenant_id, edit.memory_id)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(stale.status, MemoryStatus::Held, "it stays held");
    assert!(!stale.is_tip);

    // It stays held until a reviewer rejects it.
    let rejected = app
        .post_verdict(
            &reviewer.value,
            edit.memory_id,
            Verdict::Reject,
            Some("stale"),
        )
        .await
        .expect("reject the stale successor");
    assert_eq!(rejected.state, MemoryStatus::Rejected);
}

/// A promoted first version and one held successor of it: the tenant, the
/// reviewer that may ratify, the target and the successor.
async fn a_held_successor(app: &TestApp) -> (BootstrapResult, IssuedKey, Uuid, Uuid) {
    let (boot, crew) = tenant(app).await;
    let (writer, _reader, reviewer) = crew_keys(app, &boot.admin_key.value, crew).await;
    let first = promoted(
        app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    (boot, reviewer, first, successor)
}

/// The types of the events journalled from `from` on.
async fn types_since(store: &MemStore, tenant: Uuid, from: usize) -> Vec<String> {
    journal(store, tenant).await[from..]
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect()
}

#[tokio::test]
async fn a_verdict_whose_ratification_loses_the_compare_and_set_in_the_store_journals_no_verdict() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, reviewer, first, successor) = a_held_successor(&app).await;
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the successor is served");
    assert_eq!(served.memory.memory_id, successor);
    let before = journal(&store, boot.tenant_id).await.len();

    // The store's compare-and-set refuses the ratification; the app's
    // pre-check read cannot see a race it lost after reading.
    store.refuse_next_commit_of(
        event_types::LIFECYCLE_SUPERSEDE,
        StoreError::TipMoved { replaced: first },
    );
    let err = app
        .post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TipConflict {
                current_tip: Some(VersionRef {
                    artifact_id,
                    version: 1,
                })
            } if artifact_id == first
        ),
        "{err:?}"
    );
    assert_eq!(
        types_since(&store, boot.tenant_id, before).await,
        Vec::<String>::new(),
        "nothing is journalled, the verdict included"
    );
    let row = store
        .memory(boot.tenant_id, successor)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Held, "it stays held");
    assert!(!row.is_tip);
    let again = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the serve is not consumed");
    assert_eq!(again.memory.memory_id, successor);
}

#[tokio::test]
async fn a_ratification_that_loses_the_chain_head_journals_its_verdict_once_on_retry() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, reviewer, _first, successor) = a_held_successor(&app).await;
    let before = journal(&store, boot.tenant_id).await.len();

    // A commit landed between the verdict's head read and its ratification.
    let seq = before as u64 + 2;
    store.refuse_next_commit_of(
        event_types::LIFECYCLE_SUPERSEDE,
        StoreError::SeqConflict {
            expected_seq: seq + 1,
            found_seq: seq,
        },
    );
    let err = app
        .post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Store(StoreError::SeqConflict { .. })),
        "{err:?}"
    );
    assert_eq!(
        types_since(&store, boot.tenant_id, before).await,
        Vec::<String>::new(),
        "the conflicted verdict is not journalled"
    );

    // The transport retries the whole verdict on a chain-head conflict.
    app.post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .expect("the retry ratifies");
    assert_eq!(
        types_since(&store, boot.tenant_id, before).await,
        vec![
            event_types::REVIEW_APPROVE,
            event_types::LIFECYCLE_SUPERSEDE
        ],
        "one verdict and one ratification"
    );
}

#[tokio::test]
async fn a_replayed_supersede_returns_the_stored_receipt_and_writes_once() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let other = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i2", "the canary drains last"),
    )
    .await;
    let req = supersede_req("sup-1", first, "the canary drains and settles first");
    let original = app.supersede(&writer.value, &req).await.expect("supersede");
    assert!(!original.replayed);
    let head = journal(&store, boot.tenant_id).await.len();

    let replay = app.supersede(&writer.value, &req).await.expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.receipt, original.receipt, "the stored receipt");
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        head,
        "writes once"
    );

    // The key names one request: another body, or the same body against
    // another target, is a digest mismatch, never a replay.
    let err = app
        .supersede(
            &writer.value,
            &supersede_req("sup-1", first, "another body"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::IdempotencyDigestMismatch),
        "{err:?}"
    );
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                target_id: other,
                ..req.clone()
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::IdempotencyDigestMismatch),
        "{err:?}"
    );

    // A committed supersession replays even after the key lost its access
    // to the target's workspace (http-api.md idempotency).
    app.deny_key(admin, writer.key_id.into(), crew.into())
        .await
        .expect("deny");
    let late = app
        .supersede(&writer.value, &req)
        .await
        .expect("late replay");
    assert!(late.replayed);
    assert_eq!(late.receipt, original.receipt);
}

#[tokio::test]
async fn a_supersede_that_loses_the_idempotency_race_replays_the_winner_and_writes_once() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let req = supersede_req("sup-1", first, "the canary drains and settles first");
    let winner = app.supersede(&writer.value, &req).await.expect("winner");
    let head = journal(&store, boot.tenant_id).await.len();

    // The loser looked the key up before the winner committed, so it found
    // no record, and it reaches its own commit after the winner's: the
    // target is still the tip, so nothing refuses it before the commit.
    store.miss_next_idempotency_lookup();
    let loser = app.supersede(&writer.value, &req).await.expect("loser");
    assert!(loser.replayed, "the winner's stored receipt, as a replay");
    assert_eq!(loser.receipt, winner.receipt);
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        head,
        "writes once"
    );
}

#[tokio::test]
async fn tip_conflict_names_the_current_tip_when_readable() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    // Writer only: it reads its own rows and nothing else on crew.
    let blind = issue(&app, admin, Role::Submitter, "wren", crew).await;
    let approver = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    // The reading writer's claim moves to a version it can read.
    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let second = app
        .supersede(&writer.value, &supersede_req("sup-1", first, "v2"))
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, second, Verdict::Approve, None)
        .await
        .expect("ratify");
    let err = app
        .supersede(
            &writer.value,
            &at_version(supersede_req("sup-2", first, "v3"), 2),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TipConflict {
                current_tip: Some(VersionRef { artifact_id, version: 2 })
            } if artifact_id == second
        ),
        "{err:?}"
    );

    // The blind writer's claim moves to a reviewer's edit it cannot read:
    // the refusal names no tip.
    let blind_first = promoted(
        &app,
        &blind.value,
        &approver.value,
        &submit_req("i2", "the canary drains last"),
    )
    .await;
    let edit = app
        .supersede(
            &reviewer.value,
            &supersede_req("sup-e", blind_first, "edit"),
        )
        .await
        .expect("edit-as-proposal")
        .receipt
        .memory_id;
    app.post_verdict(&approver.value, edit, Verdict::Approve, None)
        .await
        .expect("ratify the edit");
    // The version check counts only versions it can read, so it names the
    // one it read and meets the tip check (ADR-0057 d19).
    let err = app
        .supersede(&blind.value, &supersede_req("sup-b", blind_first, "v3"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::TipConflict { current_tip: None }),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_ratified_retirement_takes_the_claim_out_of_recall_and_keeps_every_version_fetchable() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let proposal = app
        .supersede(
            &writer.value,
            &retire_req("ret-1", first, "the canary runbook replaced this"),
        )
        .await
        .expect("retire-proposal")
        .receipt;
    assert!(proposal.retirement);
    let before = journal(&store, boot.tenant_id).await.len();
    app.post_verdict(&reviewer.value, proposal.memory_id, Verdict::Approve, None)
        .await
        .expect("ratify the retirement");

    // Recall serves nothing of a retired claim, whatever matches.
    assert!(hit_ids(&app, &reader.value, "canary").await.is_empty());
    let recall = app
        .recall(&reader.value, &recall_req("runbook"))
        .await
        .expect("recall");
    assert!(recall.hits.is_empty() && recall.steering.is_empty());

    // Every version stays fetchable as history; nothing is demoted.
    let old = app.get_memory(&reader.value, first).await.expect("get");
    assert_eq!(old.memory.status, MemoryStatus::Promoted);
    assert!(!old.memory.is_tip);
    let tip = app
        .get_memory(&reader.value, proposal.memory_id)
        .await
        .expect("get the retirement version");
    assert_eq!(tip.memory.status, MemoryStatus::Promoted);
    assert!(tip.memory.is_tip);
    assert!(tip.memory.retirement);

    // The flip is journalled with the retirement named.
    let events = journal(&store, boot.tenant_id).await;
    let flip = &events[before + 1].envelope;
    assert_eq!(flip.event_type, event_types::LIFECYCLE_SUPERSEDE);
    assert_eq!(flip.payload["retirement"], true);
}

#[tokio::test]
async fn a_held_retirement_changes_no_recall() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    app.supersede(&writer.value, &retire_req("ret-1", first, "stop serving"))
        .await
        .expect("retire-proposal");
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![first]);
    assert!(
        app.get_memory(&reader.value, first)
            .await
            .expect("get")
            .memory
            .is_tip
    );
}

#[tokio::test]
async fn superseding_a_retirement_version_returns_the_claim_to_recall() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let retirement = app
        .supersede(&writer.value, &retire_req("ret-1", first, "stop serving"))
        .await
        .expect("retire-proposal")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, retirement, Verdict::Approve, None)
        .await
        .expect("ratify the retirement");
    assert!(hit_ids(&app, &reader.value, "canary").await.is_empty());

    let revived = app
        .supersede(
            &writer.value,
            &at_version(
                supersede_req("sup-1", retirement, "the canary drains again"),
                2,
            ),
        )
        .await
        .expect("supersede the retirement version")
        .receipt;
    assert_eq!(revived.version, 3);
    assert!(!revived.retirement);
    app.post_verdict(&reviewer.value, revived.memory_id, Verdict::Approve, None)
        .await
        .expect("ratify");
    assert_eq!(
        hit_ids(&app, &reader.value, "canary").await,
        vec![revived.memory_id]
    );
}

#[tokio::test]
async fn a_term_cannot_retire_it_deprecates() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let term = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::Term,
            ..submit_req("i1", "canary: a staged rollout slice")
        },
    )
    .await;
    let err = app
        .supersede(&writer.value, &retire_req("ret-1", term, "stop serving"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TermRetirement), "{err:?}");
}

#[tokio::test]
async fn a_successor_kind_changes_only_within_its_class() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let memory = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let term = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::Term,
            ..submit_req("i2", "canary: a staged rollout slice")
        },
    )
    .await;
    let with_kind = |idem: &str, target, kind, retirement| SupersedeRequest {
        on_similar: Default::default(),
        kind: Some(kind),
        retirement,
        ..supersede_req(idem, target, "revised")
    };

    // A memory may become a standing instruction under review.
    let steering = app
        .supersede(
            &writer.value,
            &with_kind("s-1", memory, MemoryKind::Steering, false),
        )
        .await
        .expect("memory to steering");
    let read = app
        .get_memory(&writer.value, steering.receipt.memory_id)
        .await
        .expect("own read");
    assert_eq!(read.memory.kind, MemoryKind::Steering);

    for (idem, target, kind, retirement) in [
        ("s-2", memory, MemoryKind::Term, false),
        ("s-3", term, MemoryKind::Memory, false),
        ("s-4", memory, MemoryKind::DerivedFact, true),
    ] {
        let err = app
            .supersede(
                &writer.value,
                &SupersedeRequest {
                    // The memory's held steering successor is its latest
                    // version (ADR-0057 d19).
                    expected_version: if target == memory { 2 } else { 1 },
                    ..with_kind(idem, target, kind, retirement)
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::KindChangeRefused { .. }), "{err:?}");
    }
}

#[tokio::test]
async fn a_derived_fact_successor_journals_submission_learn() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    app.supersede(
        &writer.value,
        &SupersedeRequest {
            on_similar: Default::default(),
            kind: Some(MemoryKind::DerivedFact),
            ..supersede_req("sup-1", first, "the canary always drains first")
        },
    )
    .await
    .expect("supersede");
    let events = journal(&store, boot.tenant_id).await;
    let capture = &events.last().expect("an event").envelope;
    assert_eq!(capture.event_type, event_types::SUBMISSION_LEARN);
    assert_eq!(capture.payload["kind"], "derived_fact");
    assert_eq!(
        capture.payload["replaces"],
        serde_json::json!({ "artifact_id": first.to_string(), "version": 1 })
    );
    assert_eq!(
        capture.payload["derives_from"],
        serde_json::json!([first.to_string()])
    );
    assert_eq!(capture.payload["retirement"], false);
}

#[tokio::test]
async fn an_x_oml_workspace_other_than_the_targets_is_request_validation() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                workspace: Some(boot.root_workspace_id.into()),
                ..supersede_req("sup-1", first, "revised")
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::WorkspaceNotTarget { .. }),
        "{err:?}"
    );
    app.supersede(
        &writer.value,
        &SupersedeRequest {
            on_similar: Default::default(),
            workspace: Some(crew.into()),
            ..supersede_req("sup-2", first, "revised")
        },
    )
    .await
    .expect("the target's own workspace");
}

#[tokio::test]
async fn a_writer_cannot_supersede_another_keys_claim() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let other = agent(&app, admin, "walt", crew).await;
    let approver = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let err = app
        .supersede(&other.value, &supersede_req("sup-o", first, "mine now"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::AuthorOnly), "{err:?}");

    // Once a reviewer's ratified edit holds the tip, the claim is the
    // reviewer's: own is read on the tip, never on the first version.
    let edit = app
        .supersede(&reviewer.value, &supersede_req("sup-e", first, "edit"))
        .await
        .expect("edit-as-proposal")
        .receipt
        .memory_id;
    app.post_verdict(&approver.value, edit, Verdict::Approve, None)
        .await
        .expect("ratify the edit");
    let err = app
        .supersede(&writer.value, &supersede_req("sup-w", edit, "revised"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::AuthorOnly), "{err:?}");
}

#[tokio::test]
async fn a_reviewer_proposes_an_edit_to_another_authors_claim_and_cannot_review_it() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;
    let approver = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let reviewer_only = issue(&app, admin, Role::Reviewer, "dina", crew).await;
    let reads_only = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dale",
        vec![grant(crew, Role::Reader)],
    )
    .await;

    let first = promoted(
        &app,
        &writer.value,
        &approver.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;

    // Edit-as-proposal needs reviewer and reader on the target's workspace,
    // resolved by the refusal order.
    let err = app
        .supersede(&reviewer_only.value, &supersede_req("e-0", first, "edit"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = app
        .supersede(&reads_only.value, &supersede_req("e-1", first, "edit"))
        .await
        .unwrap_err();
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

    let edit = app
        .supersede(
            &reviewer.value,
            &supersede_req("e-2", first, "the canary drains and settles first"),
        )
        .await
        .expect("edit-as-proposal")
        .receipt;
    assert_eq!(edit.version, 2);
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![first]);

    // Its proposer is in its lineage: never served it, refused its verdict.
    assert!(
        app.review_next(&reviewer.value)
            .await
            .expect("review next")
            .is_none()
    );
    let err = app
        .post_verdict(&reviewer.value, edit.memory_id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Verdict(_)), "{err:?}");

    // Another reviewer ratifies it.
    app.post_verdict(&approver.value, edit.memory_id, Verdict::Approve, None)
        .await
        .expect("ratify");
    assert_eq!(
        hit_ids(&app, &reader.value, "canary").await,
        vec![edit.memory_id]
    );
}

#[tokio::test]
async fn the_author_cannot_ratify_its_own_retirement() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;
    let authors_reviewer = issue(&app, admin, Role::Reviewer, "wanda", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let retirement = app
        .supersede(&writer.value, &retire_req("ret-1", first, "stop serving"))
        .await
        .expect("retire-proposal")
        .receipt
        .memory_id;
    assert!(
        app.review_next(&authors_reviewer.value)
            .await
            .expect("review next")
            .is_none()
    );
    let err = app
        .post_verdict(&authors_reviewer.value, retirement, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
        ),
        "{err:?}"
    );
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![first]);
}

#[tokio::test]
async fn a_rival_successors_author_is_kept_off_the_others_review() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let approver = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    let first = promoted(
        &app,
        &writer.value,
        &approver.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    // The reviewer's edit and the author's revision compete for one tip.
    let edit = app
        .supersede(&reviewer.value, &supersede_req("e-1", first, "edit"))
        .await
        .expect("edit")
        .receipt
        .memory_id;
    let revision = app
        .supersede(&writer.value, &supersede_req("w-1", first, "revision"))
        .await
        .expect("revision")
        .receipt
        .memory_id;

    // The edit's author may not judge its rival: never served, refused.
    assert!(
        app.review_next(&reviewer.value)
            .await
            .expect("review next")
            .is_none()
    );
    let err = app
        .post_verdict(
            &reviewer.value,
            revision,
            Verdict::Reject,
            Some("mine wins"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Verdict(_)), "{err:?}");

    // Once its own successor is no longer held, the exclusion lifts.
    app.post_verdict(&approver.value, edit, Verdict::Reject, Some("superfluous"))
        .await
        .expect("reject the edit");
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the revision waits");
    assert_eq!(served.memory.memory_id, revision);
}

// ---------------------------------------------------------------------------
// Own held rows in recall and the max_tokens budget (ADR-0025 d4, d5, d6,
// d7, d9)
// ---------------------------------------------------------------------------

/// Budget tokens of `text`, an NFC literal: ⌈UTF-8 bytes ÷ 4⌉ under counter
/// `oml-tc/1` (retrieval.md token budgets).
fn tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}

/// A recall of `query` that takes the calling key's own held rows too.
fn own_held(query: &str) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        include_unreviewed: Some(true),
        ..recall_req(query)
    }
}

/// A recall of `query` under a budget of `max_tokens`.
fn budgeted(query: &str, max_tokens: u64) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        max_tokens: Some(max_tokens),
        ..recall_req(query)
    }
}

/// Submits `req` as `key`, leaving it held: its id.
async fn held(app: &TestApp, key: &str, req: &SubmitRequest) -> Uuid {
    app.submit_memory(key, req)
        .await
        .expect("submit")
        .receipt
        .memory_id
}

/// Everything a recall answered, comparable: steering, each hit with its
/// score's bits, the budget, the served ids and the digest.
fn answer(recall: &RecallResult) -> impl PartialEq + std::fmt::Debug {
    (
        recall.steering.clone(),
        recall
            .hits
            .iter()
            .map(|h| (h.served.clone(), h.score.to_bits()))
            .collect::<Vec<_>>(),
        recall.budget,
        recall.served_ids.clone(),
        recall.query_digest.clone(),
    )
}

#[tokio::test]
async fn include_own_held_shows_the_authors_held_row_to_that_key_only() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let author = agent(&app, admin, "wanda", crew).await;
    let row = held(&app, &author.value, &submit_req("h1", "the canary held")).await;

    let recall = app
        .recall(&author.value, &own_held("canary"))
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&recall), vec![row]);
    let hit = &recall.hits[0];
    assert_eq!(hit.memory.status, MemoryStatus::Held);
    assert!(!hit.memory.is_tip);
    assert!(hit.score > 0.0, "a held row is scored like any hit");
    let off = app
        .recall(&author.value, &recall_req("canary"))
        .await
        .expect("recall");
    assert!(off.hits.is_empty(), "the flag defaults off");

    // Own is the authoring key, never the principal: another reader key and
    // a reviewer key of the same principal see nothing of it
    // (roles-and-keys.md#own; ADR-0025 d4).
    let same_reader = issue(&app, admin, Role::Reader, "wanda", crew).await;
    let same_reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "wanda",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;
    let stranger = issue(&app, admin, Role::Reader, "rhea", crew).await;
    for key in [&same_reader, &same_reviewer, &stranger] {
        let recall = app
            .recall(&key.value, &own_held("canary"))
            .await
            .expect("recall");
        assert!(
            recall.hits.is_empty(),
            "{:?} key of {}: {:?}",
            key.role,
            key.principal,
            hit_ids_of(&recall)
        );
    }
}

#[tokio::test]
async fn own_held_rows_are_ranked_among_promoted_hits_with_state_held() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (author, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    // This store scores by distinct query terms matched: 3, 2 and 1.
    let best = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("p1", "canary drain settle"),
    )
    .await;
    let row = held(&app, &author.value, &submit_req("h1", "canary drain")).await;
    let worst = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("p2", "canary"),
    )
    .await;

    let recall = app
        .recall(&author.value, &own_held("canary drain settle"))
        .await
        .expect("recall");
    assert_eq!(
        hit_ids_of(&recall),
        vec![best, row, worst],
        "one total order across states"
    );
    let flagged: Vec<(MemoryStatus, bool)> = recall
        .hits
        .iter()
        .map(|h| (h.memory.status, h.memory.is_tip))
        .collect();
    assert_eq!(
        flagged,
        vec![
            (MemoryStatus::Promoted, true),
            (MemoryStatus::Held, false),
            (MemoryStatus::Promoted, true),
        ]
    );
    assert!(
        recall.hits.windows(2).all(|w| w[0].score > w[1].score),
        "score descending"
    );
}

#[tokio::test]
async fn own_held_rows_count_against_k_and_the_budget() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (author, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let (two_text, held_text) = ("canary drain", "canary drain settle");
    let two = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("p1", two_text),
    )
    .await;
    let one = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("p2", "canary"),
    )
    .await;
    let row = held(&app, &author.value, &submit_req("h1", held_text)).await;
    let query = "canary drain settle";

    let k2 = |req: RecallRequest| RecallRequest { k: 2, ..req };
    let with = app
        .recall(&author.value, &k2(own_held(query)))
        .await
        .expect("recall");
    assert_eq!(
        hit_ids_of(&with),
        vec![row, two],
        "the held row takes a k slot"
    );
    let without = app
        .recall(&author.value, &k2(recall_req(query)))
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&without), vec![two, one]);

    let filled = app
        .recall(
            &author.value,
            &RecallRequest {
                sources: None,
                timings: false,
                max_tokens: Some(tokens(held_text)),
                ..own_held(query)
            },
        )
        .await
        .expect("recall");
    assert_eq!(
        hit_ids_of(&filled),
        vec![row],
        "the held row spends the budget"
    );
    assert_eq!(
        filled.budget,
        Some(Budget {
            max_tokens: tokens(held_text),
            steering_tokens: 0,
            used_tokens: tokens(held_text),
            truncated: true,
            hits_served: 1,
            hits_omitted: 2,
            next_hit_tokens: Some(tokens(two_text)),
        })
    );
}

#[tokio::test]
async fn own_held_steering_joins_the_steering_list_and_a_retirement_never_enters_recall() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (author, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let steering = held(
        &app,
        &author.value,
        &submit_kind("s1", MemoryKind::Steering, "canary steering held", crew),
    )
    .await;
    let target = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("m1", "the canary claim"),
    )
    .await;
    let retirement = app
        .supersede(
            &author.value,
            &retire_req("r1", target, "retired: the canary lapsed"),
        )
        .await
        .expect("retire-proposal")
        .receipt
        .memory_id;

    // Neither is in force, so neither is recalled; the promoted tip stays.
    let recall = app
        .recall(
            &author.value,
            &own_held("canary steering held retired lapsed claim"),
        )
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&recall), vec![target]);
    // Its own held steering joins the steering list, marked held, since
    // ADR-0080 d14; the retirement never does.
    assert_eq!(steering_ids(&recall), vec![steering]);
    assert_eq!(recall.steering[0].memory.status, MemoryStatus::Held);
    // Get reaches both: they are the key's own (ADR-0025 d3).
    for id in [steering, retirement] {
        let got = app.get_memory(&author.value, id).await.expect("get");
        assert_eq!(got.memory.status, MemoryStatus::Held);
    }
}

#[tokio::test]
async fn include_own_held_never_widens_the_workspaces_served() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quotes = workspace(&app, admin, "quotes", crew).await;
    let freight = workspace(&app, admin, "freight", crew).await;
    let quarantine = workspace(&app, admin, "quarantine", quotes).await;
    // The key writes the whole crew but reads only quotes, and a global
    // denial masks quarantine beneath it.
    let author = issue_with(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![grant(crew, Role::Submitter), grant(quotes, Role::Reader)],
    )
    .await;
    let mut rows = Vec::new();
    for (idem, wa) in [
        ("q", quotes),
        ("f", freight),
        ("c", crew),
        ("x", quarantine),
    ] {
        rows.push(
            held(
                &app,
                &author.value,
                &submit_into(idem, "the canary held", wa),
            )
            .await,
        );
    }
    app.deny_key(admin, author.key_id.into(), quarantine.into())
        .await
        .expect("deny");

    let recall = app
        .recall(
            &author.value,
            &RecallRequest {
                sources: None,
                timings: false,
                workspace: Some(quotes.into()),
                ..own_held("canary")
            },
        )
        .await
        .expect("recall");
    assert_eq!(
        hit_ids_of(&recall),
        vec![rows[0]],
        "subtree(scope) within reader access, minus global denials"
    );
    // The recall ceiling is unchanged: reader on the scope, own rows or not.
    for scope in [crew, freight] {
        let err = app
            .recall(
                &author.value,
                &RecallRequest {
                    sources: None,
                    timings: false,
                    workspace: Some(scope.into()),
                    ..own_held("canary")
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
}

#[tokio::test]
async fn a_held_successor_appears_with_replaces_while_its_target_stays_a_hit() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (author, reader, reviewer) = crew_keys(&app, admin, crew).await;
    let target = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("q1", "the canary quote is 412"),
    )
    .await;
    let successor = app
        .supersede(
            &author.value,
            &supersede_req("q2", target, "the canary quote is 409"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;

    let recall = app
        .recall(&author.value, &own_held("canary quote"))
        .await
        .expect("recall");
    let mut served = hit_ids_of(&recall);
    served.sort();
    let mut both = vec![target, successor];
    both.sort();
    assert_eq!(served, both, "the two are never deduplicated");
    let hit = |id: Uuid| {
        recall
            .hits
            .iter()
            .find(|h| h.memory.memory_id == id)
            .expect("served")
    };
    let proposal = hit(successor);
    assert_eq!(proposal.memory.status, MemoryStatus::Held);
    assert!(!proposal.memory.is_tip);
    assert_eq!(
        proposal.replaces,
        Some(VersionRef {
            artifact_id: target,
            version: 1
        })
    );
    let tip = hit(target);
    assert_eq!(tip.memory.status, MemoryStatus::Promoted);
    assert!(tip.memory.is_tip);

    // Every other key recalls the target alone until ratification.
    let other = app
        .recall(&reader.value, &own_held("canary quote"))
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&other), vec![target]);
}

/// A crew with one promoted steering row and three promoted memories that
/// match `canary drain settle` by 3, 2 and 1 terms, the second the largest:
/// (app, reader, steering id, hit ids in rank order, steering tokens, hit
/// tokens in rank order).
async fn budget_fixture() -> (TestApp, IssuedKey, Uuid, Vec<Uuid>, u64, Vec<u64>) {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, reader, reviewer) = crew_keys(&app, admin, crew).await;
    let steering_text = "Quote every price in USD/t.";
    let texts = [
        "canary drain settle",
        "canary drain, then wait out the whole quarter before anyone settles it",
        "canary",
    ];
    let steering = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, steering_text, crew),
    )
    .await;
    let mut hits = Vec::new();
    for (n, text) in texts.iter().enumerate() {
        hits.push(
            promoted(
                &app,
                &writer.value,
                &reviewer.value,
                &submit_req(&format!("m{n}"), text),
            )
            .await,
        );
    }
    let counts = texts.iter().map(|t| tokens(t)).collect();
    (app, reader, steering, hits, tokens(steering_text), counts)
}

#[tokio::test]
async fn max_tokens_keeps_the_longest_rank_prefix_and_reports_the_budget() {
    let (app, reader, steering, hits, s, t) = budget_fixture().await;
    assert!(t[1] > t[2], "the third hit fits where the second does not");

    // After steering and the first hit, what remains fits the third hit but
    // not the second: the first that does not fit ends the list.
    let max = s + t[0] + t[2];
    let recall = app
        .recall(&reader.value, &budgeted("canary drain settle", max))
        .await
        .expect("recall");
    assert_eq!(steering_ids(&recall), vec![steering]);
    assert_eq!(hit_ids_of(&recall), vec![hits[0]], "no skip-ahead");
    assert_eq!(
        recall.budget,
        Some(Budget {
            max_tokens: max,
            steering_tokens: s,
            used_tokens: s + t[0],
            truncated: true,
            hits_served: 1,
            hits_omitted: 2,
            next_hit_tokens: Some(t[1]),
        })
    );
    assert_eq!(
        recall.served_ids,
        vec![steering, hits[0]],
        "the ids served after the cuts, never the candidates"
    );

    // A budget every candidate fits cuts nothing.
    let all = s + t.iter().sum::<u64>();
    let recall = app
        .recall(&reader.value, &budgeted("canary drain settle", all))
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&recall), hits);
    assert_eq!(
        recall.budget,
        Some(Budget {
            max_tokens: all,
            steering_tokens: s,
            used_tokens: all,
            truncated: false,
            hits_served: 3,
            hits_omitted: 0,
            next_hit_tokens: None,
        })
    );
}

#[tokio::test]
async fn steering_past_the_budget_is_served_whole_with_no_hits_and_truncated() {
    let (app, reader, steering, _hits, s, t) = budget_fixture().await;
    let recall = app
        .recall(&reader.value, &budgeted("canary drain settle", s - 1))
        .await
        .expect("recall");
    assert_eq!(
        steering_ids(&recall),
        vec![steering],
        "steering is never cut"
    );
    assert!(recall.hits.is_empty());
    let budget = recall.budget.expect("a budget object");
    assert_eq!(
        budget,
        Budget {
            max_tokens: s - 1,
            steering_tokens: s,
            used_tokens: s,
            truncated: true,
            hits_served: 0,
            hits_omitted: 3,
            next_hit_tokens: Some(t[0]),
        }
    );
    assert!(
        budget.used_tokens > budget.max_tokens,
        "the overrun is visible"
    );
}

#[tokio::test]
async fn every_steering_item_and_hit_carries_its_tokens() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (author, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    // Each text is sent decomposed; its count is its NFC text's, which here
    // is one budget token fewer (retrieval.md token budgets; ADR-0025 d6).
    let [steering_text, hit_text, held_text] =
        ["café canary", "the café canary", "own café canary"];
    let decomposed = |text: &str| text.replace('é', "e\u{301}");
    for text in [steering_text, hit_text, held_text] {
        assert_ne!(tokens(text), tokens(&decomposed(text)), "{text}");
    }
    let steering = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, &decomposed(steering_text), crew),
    )
    .await;
    let hit = promoted(
        &app,
        &author.value,
        &reviewer.value,
        &submit_req("m1", &decomposed(hit_text)),
    )
    .await;
    let row = held(
        &app,
        &author.value,
        &submit_req("h1", &decomposed(held_text)),
    )
    .await;

    let recall = app
        .recall(&author.value, &own_held("canary"))
        .await
        .expect("recall");
    let expected = [(steering, steering_text), (hit, hit_text), (row, held_text)];
    let served: Vec<(Uuid, u64)> = recall
        .steering
        .iter()
        .chain(recall.hits.iter().map(|h| &h.served))
        .map(|m| (m.memory.memory_id, budget_tokens(m.memory.body_bytes)))
        .collect();
    assert_eq!(served.len(), 3, "{served:?}");
    for (id, text) in expected {
        assert!(served.contains(&(id, tokens(text))), "{text}: {served:?}");
    }
}

#[tokio::test]
async fn the_same_budgeted_recall_answers_identically_twice() {
    let (app, reader, _steering, hits, s, t) = budget_fixture().await;
    let req = budgeted("canary drain settle", s + t[0] + t[2]);
    let first = app.recall(&reader.value, &req).await.expect("recall");
    let second = app.recall(&reader.value, &req).await.expect("recall");
    assert_eq!(hit_ids_of(&first), vec![hits[0]]);
    assert!(first.budget.is_some_and(|b| b.truncated));
    assert_eq!(answer(&first), answer(&second));
}

#[tokio::test]
async fn a_recall_without_max_tokens_carries_no_budget_object() {
    let (app, reader, steering, hits, _s, _t) = budget_fixture().await;
    let recall = app
        .recall(&reader.value, &recall_req("canary drain settle"))
        .await
        .expect("recall");
    assert_eq!(recall.budget, None);
    assert_eq!(hit_ids_of(&recall), hits, "nothing is cut");
    let mut served = vec![steering];
    served.extend(&hits);
    assert_eq!(recall.served_ids, served);
}

#[tokio::test]
async fn max_tokens_with_include_bodies_false_is_request_validation() {
    let (app, reader, _steering, _hits, _s, _t) = budget_fixture().await;
    let bodiless = RecallRequest {
        sources: None,
        timings: false,
        include_text: false,
        ..recall_req("canary")
    };
    let err = app
        .recall(
            &reader.value,
            &RecallRequest {
                sources: None,
                timings: false,
                max_tokens: Some(500),
                ..bodiless.clone()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::BudgetWithoutBodies), "{err:?}");
    // Either alone is a recall.
    app.recall(&reader.value, &bodiless)
        .await
        .expect("no bodies, no budget");
    app.recall(&reader.value, &budgeted("canary", 500))
        .await
        .expect("a budget over bodies");
}

#[tokio::test]
async fn query_digest_changes_when_max_tokens_or_include_own_held_change() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let digest = |req: RecallRequest| {
        let (app, key) = (&app, reader.value.clone());
        async move { app.recall(&key, &req).await.expect("recall").query_digest }
    };

    // Every member is present with its default applied, the scope the
    // resolved node and the search the pipeline that ran (retrieval.md,
    // the read log; ADR-0025 d9, ADR-0049 d6).
    let base = digest(recall_req("canary")).await;
    let canonical = format!(
        "{{\"expand_terms\":\"none\",\"include_bodies\":true,\"include_own_held\":false,\
         \"k\":10,\"kinds\":[],\"match\":\"any\",\"max_tokens\":null,\"query\":\"canary\",\
         \"scope\":\"{crew}\",\"search\":\"keyword-any\",\"terms\":[]}}"
    );
    assert_eq!(base, sha256_digest_string(canonical.as_bytes()));
    assert_eq!(
        digest(recall_req("canary")).await,
        base,
        "one request, one digest"
    );
    assert_eq!(
        digest(RecallRequest {
            sources: None,
            timings: false,
            workspace: Some(crew.into()),
            ..recall_req("canary")
        })
        .await,
        base,
        "the default named is the same scope"
    );

    let budget = digest(budgeted("canary", 500)).await;
    assert_ne!(budget, base, "max_tokens is digested");
    assert_ne!(digest(budgeted("canary", 501)).await, budget);
    assert_ne!(
        digest(own_held("canary")).await,
        base,
        "include_own_held is digested"
    );
    assert_ne!(
        digest(RecallRequest {
            sources: None,
            timings: false,
            include_text: false,
            ..recall_req("canary")
        })
        .await,
        base
    );

    // Only the order and repetition of kinds entries never matter, and the
    // query digests as its NFC text.
    let kinds = |kinds: Vec<MemoryKind>| RecallRequest {
        sources: None,
        timings: false,
        kinds,
        ..recall_req("canary")
    };
    assert_eq!(
        digest(kinds(vec![MemoryKind::Memory, MemoryKind::DerivedFact])).await,
        digest(kinds(vec![
            MemoryKind::DerivedFact,
            MemoryKind::Memory,
            MemoryKind::Memory
        ]))
        .await
    );
    assert_ne!(digest(kinds(vec![MemoryKind::Memory])).await, base);
    assert_eq!(
        digest(recall_req("cafe\u{301}")).await,
        digest(recall_req("café")).await
    );
}

// ---------------------------------------------------------------------------
// Names: resolution after the verb ceiling, name.taken, the universe root,
// names and crews at issuance, rows that predate names, and the admin
// structure reads (ADR-0026 d4, d5, d6, d8, d9, d11, d15)
// ---------------------------------------------------------------------------

/// A first version of a claim into the workspace `target` names.
fn submit_to(idem: &str, body: &str, target: Reference) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        workspace: Some(target),
        ..submit_req(idem, body)
    }
}

/// A refusal as its two renderings: the message and the value. An
/// application refusal is the transport's whole error body, so two equal
/// pairs answer one body (errors.md, implementation mapping).
fn rendered(err: &AppError) -> (String, String) {
    (err.to_string(), format!("{err:?}"))
}

/// `X-OML-Workarea` names the node by name; the server replaces the name by
/// the node's id after the verb ceiling, and the request runs as the same
/// request by id runs — which is the same request, so it replays
/// (http-api.md names and ids; ADR-0026 d4).
#[tokio::test]
async fn a_writer_key_submitting_with_its_workspaces_name_lands_in_that_workspace() {
    let app = app();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let metals = workspace(&app, admin, "metals", boot.root_workspace_id).await;
    // The key's default is `other`, so only the name can land the write in
    // `metals`.
    let writer = issue_with(
        &app,
        admin,
        Role::Contributor,
        "wanda",
        vec![
            grant(other, Role::Submitter),
            grant(metals, Role::Submitter),
            grant(metals, Role::Reader),
        ],
    )
    .await;
    assert_eq!(writer.default_workspace, Some(other));

    let req = submit_to("s-1", "copper rose in march", by_name("metals"));
    let first = app
        .submit_memory(&writer.value, &req)
        .await
        .expect("submit by name");
    assert!(!first.replayed);
    assert_eq!(first.receipt.workspace_id, metals);
    let stored = app
        .get_memory(&writer.value, first.receipt.memory_id)
        .await
        .expect("get its own row");
    assert_eq!(stored.memory.workspace_id, metals);
    assert_eq!(stored.workspace_path.as_deref(), Some("universe.metals"));

    // The header is resolved before the record is looked up, so the same
    // request with the id in the header replays (http-api.md idempotency).
    let by_id = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                workspace: Some(metals.into()),
                ..req.clone()
            },
        )
        .await
        .expect("the same request by id");
    assert!(by_id.replayed);
    assert_eq!(by_id.receipt, first.receipt);
}

/// An unknown name and a name outside the key's access answer
/// `access.not_found` at the same step, with the same body, as the id would:
/// names add no refusal path (http-api.md names and ids; ADR-0026 d4).
#[tokio::test]
async fn a_name_the_key_holds_no_grant_on_answers_not_found_with_the_same_body_as_its_id() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let metals = workspace(&app, admin, "metals", boot.root_workspace_id).await;
    let hidden = workspace(&app, admin, "hidden", boot.root_workspace_id).await;
    let agent = agent(&app, admin, "wanda", metals).await;
    let head = journal(&store, boot.tenant_id).await.len();

    let submit = |target: Reference| {
        let (app, key) = (&app, &agent.value);
        async move {
            app.submit_memory(key, &submit_to("s-1", "copper", target))
                .await
                .expect_err("refused")
        }
    };
    let by_id = submit(hidden.into()).await;
    assert!(matches!(by_id, AppError::NotFound), "{by_id:?}");
    for target in [by_name("hidden"), by_name("nowhere")] {
        assert_eq!(rendered(&submit(target).await), rendered(&by_id));
    }

    let recall = |target: Reference| {
        let (app, key) = (&app, &agent.value);
        async move {
            app.recall(
                key,
                &RecallRequest {
                    sources: None,
                    timings: false,
                    workspace: Some(target),
                    ..recall_req("copper")
                },
            )
            .await
            .expect_err("refused")
        }
    };
    let by_id = recall(hidden.into()).await;
    assert!(matches!(by_id, AppError::NotFound), "{by_id:?}");
    for target in [by_name("hidden"), by_name("nowhere")] {
        assert_eq!(rendered(&recall(target).await), rendered(&by_id));
    }

    let info = |target: Reference| {
        let (app, key) = (&app, &agent.value);
        async move {
            app.workspace_info(key, Some(target))
                .await
                .expect_err("refused")
        }
    };
    let by_id = info(hidden.into()).await;
    assert!(matches!(by_id, AppError::NotFound), "{by_id:?}");
    for target in [by_name("hidden"), by_name("nowhere")] {
        assert_eq!(rendered(&info(target).await), rendered(&by_id));
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// Step 1 of the refusal order needs no row, so a reader key's submit is
/// `access.verb_ceiling` whether its header names a node that exists or one
/// that does not, and no name is looked up first (roles-and-keys.md refusal
/// order; ADR-0025 d1; ADR-0026 d4).
#[tokio::test]
async fn a_reader_key_submitting_by_workspace_name_is_refused_at_the_verb_ceiling_before_resolution()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let reader = issue(&app, &boot.admin_key.value, Role::Reader, "rita", crew).await;
    let lookups = store.name_lookups();
    for target in [by_name("crew"), by_name("nowhere")] {
        let err = app
            .submit_memory(&reader.value, &submit_to("s-1", "copper", target))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                AppError::VerbCeiling {
                    role: Role::Reader,
                    verb: "submit"
                }
            ),
            "{err:?}"
        );
    }
    assert_eq!(
        store.name_lookups(),
        lookups,
        "the ceiling answered before any name was resolved"
    );
}

/// Names are unique in the tenant across the whole tree, not among
/// siblings: a second workspace of a taken name answers `name.taken` under
/// any parent, and journals nothing (ADR-0026 d1, d5).
#[tokio::test]
async fn a_second_workspace_with_a_taken_name_answers_name_taken_and_journals_nothing() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let first = workspace(&app, admin, "procurement", boot.root_workspace_id).await;
    let team = workspace(&app, admin, "team", boot.root_workspace_id).await;
    let head = hashes(&journal(&store, boot.tenant_id).await);
    for parent in [boot.root_workspace_id, team] {
        let err = app
            .create_workspace(admin, &name("procurement"), Some(parent.into()), None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                AppError::NameTaken { kind: NamedKind::Workspace, name } if name.as_str() == "procurement"
            ),
            "{err:?}"
        );
    }
    assert_eq!(hashes(&journal(&store, boot.tenant_id).await), head);
    assert_eq!(
        store
            .resolve_name(boot.tenant_id, NamedKind::Workspace, &name("procurement"))
            .await
            .expect("resolve"),
        Some(first),
        "the name still means the first row"
    );
}

/// Every tenant's root is `universe` from its creation, so a workspace create
/// naming `universe` answers `name.taken`, with no special case (ADR-0026
/// d5, d6).
#[tokio::test]
async fn creating_a_workspace_named_universe_answers_name_taken() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let head = journal(&store, boot.tenant_id).await.len();
    for parent in [boot.root_workspace_id, crew] {
        let err = app
            .create_workspace(admin, &name("universe"), Some(parent.into()), None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                AppError::NameTaken { kind: NamedKind::Workspace, name } if name.as_str() == "universe"
            ),
            "{err:?}"
        );
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// The ceremony's request, under the tenant name `acme`.
fn acme() -> BootstrapRequest {
    BootstrapRequest {
        tenant_name: name("acme"),
        admin_key_name: name("root-admin"),
        admin_principal: "alice-admin".to_owned(),
    }
}

/// Tenant creation asks the store for the tenant's partitions before it
/// seals `tenant.genesis`; a creation that fails fails the act before any
/// commit: no tenant row, no event, and the name stays free, so a retry,
/// which mints a fresh id, takes it (postgres-schema.md, the per-tenant
/// partitions; ADR-0034 d11, d10 step 4).
#[tokio::test]
async fn a_failed_partition_creation_commits_no_tenant_and_journals_nothing() {
    for refusal in [
        StoreError::PartitionLockTimeout,
        StoreError::Partition("the double refused this partition on request".to_owned()),
    ] {
        let store = MemStore::new();
        store.refuse_next_partition(refusal.clone());
        let app = app_over(store.clone());
        let err = app
            .bootstrap_tenant(&acme())
            .await
            .expect_err("the partition was refused");
        assert!(
            matches!(&err, AppError::Store(e) if *e == refusal),
            "{err:?}"
        );
        assert_eq!(store.partitions(), Vec::<Uuid>::new(), "no partition kept");
        assert_eq!(
            store.tenant_count(),
            0,
            "no tenant row, so no event under any tenant"
        );

        let boot = app
            .bootstrap_tenant(&acme())
            .await
            .expect("the retry takes the name the refused act never committed");
        assert_eq!(store.partitions(), vec![boot.tenant_id]);
        assert_eq!(journal(&store, boot.tenant_id).await.len(), 3);
    }
}

/// A partition whose DDL committed is kept when the genesis commit then
/// fails: the act fails, journals nothing, and the retry mints a fresh id
/// with a partition of its own (ADR-0034 d11).
#[tokio::test]
async fn a_partition_left_by_a_failed_genesis_commit_is_kept_and_the_retry_mints_a_fresh_id() {
    let store = MemStore::new().refusing_next_commit_of(event_types::TENANT_GENESIS);
    let app = app_over(store.clone());
    app.bootstrap_tenant(&acme())
        .await
        .expect_err("the genesis commit was refused");
    let orphan = store.partitions();
    assert_eq!(orphan.len(), 1, "the committed partition is kept");
    assert_eq!(store.tenant_count(), 0, "no tenant row committed");
    assert_eq!(
        store.chain_head(orphan[0]).await.expect("head"),
        None,
        "nothing journalled under the orphan's id"
    );

    let boot = app.bootstrap_tenant(&acme()).await.expect("the retry");
    assert_ne!(boot.tenant_id, orphan[0], "the retry mints a fresh id");
    assert_eq!(store.partitions(), vec![orphan[0], boot.tenant_id]);
}

/// Tenant creation creates the root named `universe` and journals the name
/// in the root's `workspace.create`; `tenant.genesis` records the tenant's
/// name (ADR-0026 d1, d6; event-catalog.md).
#[tokio::test]
async fn bootstrap_names_the_root_universe() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let boot = bootstrap(&app).await;
    let root = store
        .workspace(boot.tenant_id, boot.root_workspace_id)
        .await
        .expect("read")
        .expect("the root is stored");
    assert_eq!(root.name.as_str(), "universe");
    assert_eq!(root.parent_id, None);
    assert_eq!(
        store
            .resolve_name(boot.tenant_id, NamedKind::Workspace, &name("universe"))
            .await
            .expect("resolve"),
        Some(boot.root_workspace_id)
    );

    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(events[0].envelope.event_type, event_types::TENANT_GENESIS);
    assert_eq!(
        events[0].envelope.payload,
        json!({ "tenant_id": boot.tenant_id.to_string(), "name": "acme" })
    );
    assert_eq!(events[1].envelope.event_type, event_types::WORKSPACE_CREATE);
    assert_eq!(
        events[1].envelope.payload,
        json!({
            "workspace_id": boot.root_workspace_id.to_string(),
            "parent_id": Value::Null,
            "name": "universe",
            "status": "protected",
            "crew_id": Value::Null,
            "prefix": Value::Null,
        })
    );

    // The bootstrap admin key reads the root by its name.
    let info = app
        .workspace_info(&boot.admin_key.value, Some(by_name("universe")))
        .await
        .expect("the admin reads the root");
    assert_eq!(info.workspace.workspace_id, boot.root_workspace_id);
    assert_eq!(info.path, "universe");
}

/// The ceremony's admin key takes the name the claim gives it: `key.issued`
/// journals it, the name resolves to the key, and a tenant this build
/// bootstrapped and issues keys in holds no row without a name, so the
/// naming of rows that predate names finds nothing there and journals
/// nothing (ADR-0026 d9, d11; event-catalog.md `key.issued`).
#[tokio::test]
async fn bootstrap_names_its_admin_key_and_no_key_this_build_issues_is_left_for_the_naming() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    assert_eq!(boot.admin_key.name, name("root-admin"));
    let events = journal(&store, boot.tenant_id).await;
    let key_issued = events
        .iter()
        .find(|e| e.envelope.event_type == event_types::KEY_ISSUED)
        .expect("the ceremony's key.issued");
    assert_eq!(key_issued.envelope.payload["name"], "root-admin");
    assert_eq!(
        store
            .resolve_name(boot.tenant_id, NamedKind::Key, &name("root-admin"))
            .await
            .expect("resolve"),
        Some(boot.admin_key.key_id)
    );
    let writer = issue(
        &app,
        &boot.admin_key.value,
        Role::Submitter,
        "crew/agent-7",
        crew,
    )
    .await;
    let stored = store
        .key(boot.tenant_id, writer.key_id)
        .await
        .expect("read")
        .expect("the key row");
    assert_eq!(stored.name, Some(writer.name));

    assert!(
        store
            .unnamed_rows(boot.tenant_id)
            .await
            .expect("read")
            .is_empty()
    );
    let head = journal(&store, boot.tenant_id).await.len();
    assert!(
        app.name_rows_that_predate_names(&[boot.tenant_id])
            .await
            .expect("the naming reads the chain")
            .is_empty()
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// Key issuance takes the key's name and an optional crew, by id or name;
/// `key.issued` journals the name and the crew record's id, never the name
/// it was sent as, and the key's crew is fixed for its life (ADR-0026 d8,
/// d9; event-catalog.md `key.issued`).
#[tokio::test]
async fn issuing_a_key_with_a_crew_name_journals_the_crews_id() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew_wa) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew = metals_crew(&app, admin).await;
    let issued = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                name: name("claude-laptop"),
                crew: Some(by_name("metals-crew")),
                ..issue_req(
                    Role::Contributor,
                    "claude/laptop",
                    vec![
                        grant(crew_wa, Role::Submitter),
                        grant(crew_wa, Role::Reader),
                    ],
                )
            },
        )
        .await
        .expect("issue");
    assert_eq!(issued.crew_id, Some(crew.crew_id));
    assert_eq!(issued.name, name("claude-laptop"));

    let events = journal(&store, boot.tenant_id).await;
    let key_issued = events
        .iter()
        .find(|e| {
            e.envelope.event_type == event_types::KEY_ISSUED
                && e.envelope.payload["key_id"] == issued.key_id.to_string()
        })
        .expect("key.issued");
    assert_eq!(
        key_issued.envelope.payload["crew_id"],
        crew.crew_id.to_string()
    );
    assert_eq!(key_issued.envelope.payload["name"], "claude-laptop");
    let stored = store
        .key(boot.tenant_id, issued.key_id)
        .await
        .expect("read")
        .expect("the key row");
    assert_eq!(stored.crew_id, Some(crew.crew_id));
    assert_eq!(
        store
            .resolve_name(boot.tenant_id, NamedKind::Key, &name("claude-laptop"))
            .await
            .expect("resolve"),
        Some(issued.key_id)
    );

    // A crew that names no crew record of the tenant is absent at step 4,
    // as an unknown id is, and nothing is journalled.
    let head = journal(&store, boot.tenant_id).await.len();
    for crew_ref in [by_name("nowhere-crew"), Uuid::from_u128(0xDEAD).into()] {
        let err = app
            .issue_key(
                admin,
                &IssueKeyRequest {
                    name: name("claude-desktop"),
                    crew: Some(crew_ref),
                    ..issue_req(
                        Role::Submitter,
                        "claude/desktop",
                        vec![grant(crew_wa, Role::Submitter)],
                    )
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    // A taken name is checked last, after every other check, and journals
    // nothing: no key.issued commits.
    let err = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                name: name("claude-laptop"),
                ..issue_req(
                    Role::Submitter,
                    "claude/other",
                    vec![grant(crew_wa, Role::Submitter)],
                )
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::NameTaken { kind: NamedKind::Key, name } if name.as_str() == "claude-laptop"),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// One tenant's chain in the shapes the PoC journalled, signed with the
/// test key, as migration 0006 leaves it (ADR-0026 d11).
struct PocChain {
    tenant_id: Uuid,
    key: SigningKey,
    events: Vec<SignedEnvelope>,
}

impl PocChain {
    fn new(tenant_id: Uuid) -> Self {
        Self {
            tenant_id,
            key: SigningKey::from_bytes(&TEST_SEED),
            events: Vec::new(),
        }
    }

    fn push(&mut self, event_type: &str, payload: Value) -> &mut Self {
        let n = u64::try_from(self.events.len()).expect("a short chain");
        let draft = EventDraft {
            tenant_id: self.tenant_id,
            event_id: Uuid::from_u128(0xE000 + u128::from(n)),
            event_type: event_type.to_owned(),
            principal: "oml/admin".to_owned(),
            api_key_id: None,
            at: EventTime::parse(&format!("2026-10-01T09:00:{n:02}.000000Z")).expect("time"),
            payload,
        };
        let envelope = next_envelope(self.events.last(), draft).expect("a lawful draft");
        self.events
            .push(sign(envelope, &self.key).expect("signing"));
        self
    }

    /// A PoC `workarea.create`, signed in the former names as the PoC and
    /// every release before v0.8.0 wrote it, so every reader meets it
    /// through the former-name map (ADR-0091 d4): the name as the PoC took
    /// it, and the crew object it copied in.
    fn workspace(
        &mut self,
        id: Uuid,
        parent: Option<Uuid>,
        wa_name: &str,
        crew: Value,
    ) -> &mut Self {
        self.push(
            "workarea.create",
            json!({
                "workarea_id": id.to_string(),
                "parent_id": parent.map(|p| p.to_string()),
                "name": wa_name,
                "status": if parent.is_none() { "committed" } else { "development" },
                "crew": crew,
                "prefix": Value::Null,
            }),
        )
    }

    /// A PoC `key.issued`, which carried no name.
    fn key(&mut self, id: Uuid, role: &str, principal: &str) -> &mut Self {
        self.push(
            event_types::KEY_ISSUED,
            json!({
                "key_id": id.to_string(),
                "role": role,
                "principal": principal,
                "issued_by_key_id": Value::Null,
                "expiry": Value::Null,
                "value_disclosed": false,
                "held_by": Value::Null,
                "default_workarea_id": Value::Null,
            }),
        )
    }
}

fn derived(kind: NamedKind, id: Uuid) -> String {
    Name::derived(kind, id).as_str().to_owned()
}

/// The naming of rows that predate names, which the lead runs at its first
/// start on the names schema, names every such row under rules 1–4 and
/// journals the result as one `system.names_assigned` on the chain, whose
/// fold alone gives those rows their names; every earlier event stays as it
/// was signed, and a second call finds nothing to name and journals nothing
/// (http-api.md rows created before names; ADR-0026 d11).
#[tokio::test]
async fn naming_rows_that_predate_names_journals_one_event_per_chain_and_a_second_call_journals_nothing()
 {
    let tenant = Uuid::from_u128(0xA600);
    let id = |n: u128| Uuid::from_u128(0xB600 + n);
    let (root, procurement, team, again, impostor, review) =
        (id(0), id(1), id(2), id(3), id(4), id(5));
    let (admin, writer) = (Uuid::from_u128(0xD600), Uuid::from_u128(0xD601));
    let procurement_crew = json!({ "name": "Procurement Crew" });
    let mut poc = PocChain::new(tenant);
    poc.push(event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" }))
        .workspace(root, None, "root", Value::Null)
        .workspace(
            procurement,
            Some(root),
            "procurement",
            procurement_crew.clone(),
        )
        .workspace(team, Some(root), "Procurement Team", procurement_crew)
        .workspace(again, Some(team), "procurement", Value::Null)
        .workspace(impostor, Some(team), "universe", Value::Null)
        .workspace(
            review,
            Some(root),
            "lit-review",
            json!({
                "name": "redline",
                "charter_uri": "https://crews.example.com/redline/charter.md",
                "external_manager": "crewd.example.com",
            }),
        )
        .key(admin, "admin", "oml/admin")
        .key(writer, "writer", "crew/agent-7")
        .push(
            event_types::GRANT_ISSUED,
            json!({
                "grant_id": id(10).to_string(), "key_id": writer.to_string(),
                "workarea_node_id": procurement.to_string(), "role": "writer",
                "deny": [], "epoch": 10,
            }),
        )
        .push(
            event_types::KEY_REVOKED,
            json!({ "key_id": writer.to_string(), "revoked_by_key_id": admin.to_string() }),
        );
    let store = MemStore::new();
    store
        .migrated_poc_chain(poc.events.clone())
        .expect("the PoC chain as 0006 leaves it");
    assert!(!store.unnamed_rows(tenant).await.expect("read").is_empty());
    let app = app_over(store.clone());

    let assigned = app
        .name_rows_that_predate_names(&[tenant])
        .await
        .expect("the first call names the chain");
    let events = journal(&store, tenant).await;
    assert_eq!(events.len(), poc.events.len() + 1, "one event per chain");
    assert_eq!(
        hashes(&events[..poc.events.len()]),
        hashes(&poc.events),
        "every earlier event stays as it was signed"
    );
    let naming = &events[poc.events.len()].envelope;
    assert_eq!(naming.event_type, event_types::SYSTEM_NAMES_ASSIGNED);
    assert_eq!(naming.principal, "oml-server");
    assert_eq!(naming.api_key_id, None);
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].tenant_id, tenant);
    assert_eq!(assigned[0].journal_seq, naming.seq);

    let crews = naming.payload["crews"].as_array().expect("crews");
    let crew_id =
        |i: usize| Uuid::parse_str(crews[i]["crew_id"].as_str().expect("crew_id")).expect("an id");
    let entry = |kind: &str, row: Uuid, row_name: String, prior: Value| json!({ "kind": kind, "id": row.to_string(), "name": row_name, "prior_name": prior });
    assert_eq!(
        naming.payload,
        json!({
            "rule": "ADR-0026 d11",
            "names": [
                entry("tenant", tenant, "oml".to_owned(), json!("oml")),
                // Rule 1: the root is universe, whatever its create said.
                entry("workspace", root, "universe".to_owned(), json!("root")),
                // Rule 2: a usable name no earlier row holds is kept.
                entry("workspace", procurement, "procurement".to_owned(), json!("procurement")),
                // Rule 3: ungrammatical, held by an earlier row, or a
                // non-root universe — derived from the id.
                entry("workspace", team, derived(NamedKind::Workspace, team), json!("Procurement Team")),
                entry("workspace", again, derived(NamedKind::Workspace, again), json!("procurement")),
                entry("workspace", impostor, derived(NamedKind::Workspace, impostor), json!("universe")),
                entry("workspace", review, "lit-review".to_owned(), json!("lit-review")),
                // Every key before names had none.
                entry("key", admin, derived(NamedKind::Key, admin), Value::Null),
                entry("key", writer, derived(NamedKind::Key, writer), Value::Null),
            ],
            // Rule 4: one record per distinct crew object, in order of first
            // appearance, named by rules 2 and 3.
            "crews": [
                {
                    "crew_id": crew_id(0).to_string(),
                    "name": derived(NamedKind::Crew, crew_id(0)),
                    "charter_uri": Value::Null,
                    "external_manager": Value::Null,
                    "workspace_ids": [procurement.to_string(), team.to_string()],
                },
                {
                    "crew_id": crew_id(1).to_string(),
                    "name": "redline",
                    "charter_uri": "https://crews.example.com/redline/charter.md",
                    "external_manager": "crewd.example.com",
                    "workspace_ids": [review.to_string()],
                },
            ],
        })
    );

    // The fold gave every row the name the event assigns, and the store
    // serves them: paths derive from the names, the crew objects are
    // records, and a revoked key's derived name still resolves.
    assert!(store.unnamed_rows(tenant).await.expect("read").is_empty());
    assert_eq!(
        store
            .resolve_name(tenant, NamedKind::Workspace, &name("universe"))
            .await
            .expect("resolve"),
        Some(root)
    );
    let ancestry: Vec<String> = store
        .workspace_ancestry(tenant, again)
        .await
        .expect("read")
        .expect("the node")
        .iter()
        .rev()
        .map(|w| w.name.as_str().to_owned())
        .collect();
    assert_eq!(
        ancestry,
        vec![
            "universe".to_owned(),
            derived(NamedKind::Workspace, team),
            derived(NamedKind::Workspace, again),
        ]
    );
    for (node, crew) in [
        (procurement, crew_id(0)),
        (team, crew_id(0)),
        (review, crew_id(1)),
    ] {
        let stored = store
            .workspace(tenant, node)
            .await
            .expect("read")
            .expect("node");
        assert_eq!(stored.crew_id, Some(crew), "{node}");
    }
    let redline = store
        .crew(tenant, crew_id(1))
        .await
        .expect("read")
        .expect("the crew record");
    assert_eq!(redline.name.as_str(), "redline");
    let writer_name = Name::parse_reference(&derived(NamedKind::Key, writer)).expect("a name");
    assert_eq!(
        store
            .resolve_name(tenant, NamedKind::Key, &writer_name)
            .await
            .expect("resolve"),
        Some(writer)
    );
    let keys = KeySet::new(vec![SigningKey::from_bytes(&TEST_SEED).verifying_key()]);
    verify_chain(&events, &keys, None).expect("the named chain verifies");

    // A second call finds no row without a name, and journals nothing.
    let again_assigned = app
        .name_rows_that_predate_names(&[tenant])
        .await
        .expect("the second call");
    assert!(again_assigned.is_empty());
    assert_eq!(hashes(&journal(&store, tenant).await), hashes(&events));
}

/// Rule 5: every global denial on an admin key that is not yet lifted is
/// lifted in the commit that names the chain, after its
/// `system.names_assigned` and in the journal order of the denials, each as
/// one `key.denial_lifted` the server signs with no lifting key, its
/// `reason_digest` over the fixed reason `adr-0026-d15` and its epoch its own
/// seq. The denial then masks nothing and its lift is the key's permission
/// epoch, a denial on a writer key stays in force, and a commit refused on a
/// lift journals neither the lifts nor the names (http-api.md rows created
/// before names, rule 5; event-catalog.md `key.denial_lifted`; ADR-0026 d11,
/// d15).
#[tokio::test]
async fn the_naming_lifts_every_denial_on_an_admin_key_in_the_commit_that_names_the_chain() {
    let tenant = Uuid::from_u128(0xA700);
    let (root, team) = (Uuid::from_u128(0xB700), Uuid::from_u128(0xB701));
    let (admin, steward, writer) = (
        Uuid::from_u128(0xD700),
        Uuid::from_u128(0xD701),
        Uuid::from_u128(0xD702),
    );
    let (on_admin, on_writer, on_steward) = (
        Uuid::from_u128(0xF700),
        Uuid::from_u128(0xF701),
        Uuid::from_u128(0xF702),
    );
    let denied = |denial: Uuid, key: Uuid, node: Uuid| {
        json!({
            "denial_id": denial.to_string(), "key_id": key.to_string(),
            "workspace_node_id": node.to_string(),
        })
    };
    let mut poc = PocChain::new(tenant);
    poc.push(event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" }))
        .workspace(root, None, "root", Value::Null)
        .workspace(team, Some(root), "team", Value::Null)
        .key(admin, "admin", "oml/admin")
        .key(steward, "admin", "oml/steward")
        .key(writer, "writer", "crew/agent-7")
        .push(event_types::KEY_DENIED, denied(on_admin, admin, team))
        .push(event_types::KEY_DENIED, denied(on_writer, writer, team))
        .push(event_types::KEY_DENIED, denied(on_steward, steward, root));
    let refused = MemStore::new().refusing_next_commit_of(event_types::KEY_DENIAL_LIFTED);
    refused
        .migrated_poc_chain(poc.events.clone())
        .expect("the PoC chain");
    let err = app_over(refused.clone())
        .name_rows_that_predate_names(&[tenant])
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Store(_)), "{err:?}");
    assert_eq!(
        hashes(&journal(&refused, tenant).await),
        hashes(&poc.events),
        "a refused lift journals neither the lifts nor the names"
    );
    assert!(!refused.unnamed_rows(tenant).await.expect("read").is_empty());

    let store = MemStore::new();
    store
        .migrated_poc_chain(poc.events.clone())
        .expect("the PoC chain");
    let assigned = app_over(store.clone())
        .name_rows_that_predate_names(&[tenant])
        .await
        .expect("the start names the chain and lifts its admin-key denials");
    let events = journal(&store, tenant).await;
    let n = poc.events.len();
    assert_eq!(events.len(), n + 3, "the names, then one lift per denial");
    assert_eq!(
        events[n].envelope.event_type,
        event_types::SYSTEM_NAMES_ASSIGNED
    );
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].journal_seq, events[n].envelope.seq);
    assert_eq!(assigned[0].lifted_denials, vec![on_admin, on_steward]);
    let reason = sha256_digest_string(b"adr-0026-d15");
    for (lift, (denial, key)) in events[n + 1..]
        .iter()
        .zip([(on_admin, admin), (on_steward, steward)])
    {
        let env = &lift.envelope;
        assert_eq!(env.event_type, event_types::KEY_DENIAL_LIFTED);
        assert_eq!(env.principal, "oml-server");
        assert_eq!(env.api_key_id, None);
        assert_eq!(
            env.payload,
            json!({
                "denial_id": denial.to_string(),
                "key_id": key.to_string(),
                "lifted_by_key_id": Value::Null,
                "reason_digest": reason,
                "epoch": env.seq,
            })
        );
        let access = store
            .key_access(tenant, key)
            .await
            .expect("read")
            .expect("the key is held");
        assert!(access.denials.is_empty(), "{key}: the denial masks nothing");
        assert_eq!(access.permission_epoch(), env.seq, "{key}");
    }
    let writer_access = store
        .key_access(tenant, writer)
        .await
        .expect("read")
        .expect("the key is held");
    assert_eq!(
        writer_access
            .denials
            .iter()
            .map(|d| d.denial.denial_id)
            .collect::<Vec<_>>(),
        vec![on_writer],
        "a denial on a writer key stays in force"
    );
    assert!(store.unnamed_rows(tenant).await.expect("read").is_empty());
    let keys = KeySet::new(vec![SigningKey::from_bytes(&TEST_SEED).verifying_key()]);
    verify_chain(&events, &keys, None).expect("the named chain verifies");
}

/// A chain whose `system.names_assigned` is journalled holds no row without
/// a name; finding one, the start refuses by name rather than journal a
/// second assignment (postgres-schema.md names and tenants; ADR-0026 d11).
#[tokio::test]
async fn a_row_with_no_name_in_a_chain_already_named_refuses_the_naming() {
    let tenant = Uuid::from_u128(0xA800);
    let root = Uuid::from_u128(0xB800);
    let mut poc = PocChain::new(tenant);
    poc.push(event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" }))
        .workspace(root, None, "root", Value::Null)
        .push(
            event_types::SYSTEM_NAMES_ASSIGNED,
            json!({ "rule": "ADR-0026 d11", "names": [], "crews": [] }),
        );
    let store = MemStore::new();
    store
        .migrated_poc_chain(poc.events.clone())
        .expect("the chain");
    let app = app_over(store.clone());
    let err = app
        .name_rows_that_predate_names(&[tenant])
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            AppError::NamingRefused { tenant_id, refusal: NamingRefusal::AlreadyAssigned { seq: 3 } }
                if *tenant_id == tenant
        ),
        "{err:?}"
    );
    assert_eq!(hashes(&journal(&store, tenant).await), hashes(&poc.events));
}

/// An admin key reads the tree of any workspace in its tenant by its key
/// role, with no grant: every node of the subtree in path order, a node
/// before its children and siblings by name, each with its derived path; a
/// reader key reads only what its grants reach (roles-and-keys.md
/// permission matrix, footnote 6; ADR-0026 d15).
#[tokio::test]
async fn an_admin_key_reads_the_workspace_tree_by_name() {
    let app = app();
    let boot = bootstrap(&app).await;
    let admin = &boot.admin_key.value;
    let metals = workspace(&app, admin, "metals", boot.root_workspace_id).await;
    let q1 = workspace(&app, admin, "q1-2027", metals).await;
    let q2 = workspace(&app, admin, "q2-2027", metals).await;
    let review = workspace(&app, admin, "lit-review", q1).await;
    let _other = workspace(&app, admin, "other", boot.root_workspace_id).await;

    let tree = |key: &str, node: Reference| {
        let (app, key) = (&app, key.to_owned());
        async move {
            app.workspace_tree(&key, node, None, 50).await.map(|page| {
                assert_eq!(page.next_cursor, None, "one page holds the tree");
                page.items
                    .into_iter()
                    .map(|n| (n.workspace.workspace_id, n.path))
                    .collect::<Vec<_>>()
            })
        }
    };
    assert_eq!(
        tree(admin, by_name("metals"))
            .await
            .expect("the admin's tree"),
        vec![
            (metals, "universe.metals".to_owned()),
            (q1, "universe.metals.q1-2027".to_owned()),
            (review, "universe.metals.q1-2027.lit-review".to_owned()),
            (q2, "universe.metals.q2-2027".to_owned()),
        ]
    );
    // An unknown name answers what an unknown id does.
    for unknown in [by_name("nowhere"), Uuid::from_u128(0xDEAD).into()] {
        let err = tree(admin, unknown).await.unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }

    // A reader holding q1 only: metals is outside its access, and the
    // tree at q1 omits nothing it can read.
    let reader = issue(&app, admin, Role::Reader, "rita", q1).await;
    let err = tree(&reader.value, by_name("metals")).await.unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    assert_eq!(
        tree(&reader.value, by_name("q1-2027"))
            .await
            .expect("its tree"),
        vec![
            (q1, "universe.metals.q1-2027".to_owned()),
            (review, "universe.metals.q1-2027.lit-review".to_owned()),
        ]
    );
}

/// The admin key's workspace read is structure: every child, no effective
/// verb, its own permission epoch, and nothing of the claims the node
/// holds; the content verbs still answer `access.verb_ceiling` at step 1
/// (roles-and-keys.md permission matrix, footnote 6; ADR-0026 d15).
#[tokio::test]
async fn an_admin_key_reading_a_workspace_sees_no_claim_content() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let child = workspace(&app, admin, "child", crew).await;
    let sealed = workspace(&app, admin, "sealed", crew).await;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let body = "the copper contract closes at 4182";
    let memory = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_into("s-1", body, crew),
    )
    .await;

    let info = app
        .workspace_info(admin, Some(by_name("crew")))
        .await
        .expect("the admin reads the structure");
    assert_eq!(info.workspace.workspace_id, crew);
    assert_eq!(info.path, "universe.crew");
    assert_eq!(
        info.children
            .iter()
            .map(|c| c.workspace_id)
            .collect::<Vec<_>>(),
        vec![child, sealed],
        "every child, in name order"
    );
    assert!(info.my_effective_verbs.is_empty());
    assert_eq!(
        info.permission_epoch,
        boot.admin_key.access.permission_epoch()
    );
    let shown = format!("{info:?}");
    assert!(!shown.contains(body), "{shown}");
    assert!(!shown.contains(&memory.to_string()), "{shown}");

    let refused = |err: AppError, verb: &str| {
        assert!(
            matches!(&err, AppError::VerbCeiling { role: Role::Admin, verb: v } if *v == verb),
            "{err:?}"
        );
    };
    refused(app.get_memory(admin, memory).await.unwrap_err(), "get");
    refused(
        app.list_memories(
            admin,
            &ListRequest {
                anchor: oml_app::types::AnchorFilter::default(),
                own: false,
                workspace: Some(by_name("crew")),
                states: Vec::new(),
                kinds: Vec::new(),
                prefix: None,
                counts: false,
                claim_key: None,
                since: None,
                until: None,
                limit: 10,
                cursor: None,
                author: None,
                as_of: None,
                bodies: true,
            },
        )
        .await
        .unwrap_err(),
        "list",
    );
    refused(
        app.tail_events(admin, Some(by_name("crew")), 0, 100)
            .await
            .unwrap_err(),
        "events_tail",
    );
}

/// No admin key reaches recall: reader is never admissible on an admin key,
/// so recall answers `access.verb_ceiling` at step 1, by name or by default
/// (roles-and-keys.md refusal order; ADR-0026 d15).
#[tokio::test]
async fn an_admin_keys_recall_is_refused() {
    let app = app();
    let boot = bootstrap(&app).await;
    for scope in [Some(by_name("universe")), None] {
        let err = app
            .recall(
                &boot.admin_key.value,
                &RecallRequest {
                    sources: None,
                    timings: false,
                    workspace: scope,
                    ..recall_req("anything")
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                AppError::VerbCeiling {
                    role: Role::Admin,
                    verb: "recall"
                }
            ),
            "{err:?}"
        );
    }
}

/// Denials attenuate grants and an admin key holds none, so a global denial
/// on an admin key is refused, `request.validation` naming `key`, and
/// journals nothing: no structure read would honour it (http-api.md keys,
/// grants, denials; ADR-0026 d15).
#[tokio::test]
async fn a_global_denial_on_an_admin_key_is_refused_naming_key() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let second = linked_admin_key_as(
        &app,
        admin,
        IssueKeyRequest {
            name: name("second-admin"),
            ..issue_req(Role::Admin, "bob-admin", Vec::new())
        },
    )
    .await;
    let head = journal(&store, boot.tenant_id).await.len();
    for key in [second.key_id.into(), by_name("second-admin")] {
        let err = app.deny_key(admin, key, by_name("crew")).await.unwrap_err();
        assert!(matches!(err, AppError::DenialOnAdminKey), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    // A writer key's denial by names still journals.
    let writer = agent(&app, admin, "wanda", crew).await;
    app.deny_key(admin, writer.key_id.into(), by_name("crew"))
        .await
        .expect("a denial on a writer key");
}

/// `whoami` answers the calling key's own record and nothing of any other
/// key: its id, name, role, principal and attestation, its tenant, its
/// default workspace with the derived path and its crew record, each as an
/// id and a name, and its stored grants. It reads no claim, so it journals
/// nothing, and a value that names no live key is refused as every request
/// is (ADR-0039 d15).
#[tokio::test]
async fn whoami_returns_the_calling_keys_own_record_and_no_other() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let metals = metals_crew(&app, admin).await;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let agent = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                name: name("claude-laptop"),
                crew: Some(by_name("metals-crew")),
                default_workspace: Some(by_name("q1-2027")),
                ..issue_req(
                    Role::Contributor,
                    "claude/laptop",
                    vec![grant(crew, Role::Submitter), grant(crew, Role::Reader)],
                )
            },
        )
        .await
        .expect("issue the agent key");
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let head = journal(&store, boot.tenant_id).await.len();

    let me = app.whoami(&agent.value).await.expect("whoami");
    assert_eq!(me.key.key_id, agent.key_id);
    assert_eq!(me.key.name, Some(name("claude-laptop")));
    assert_eq!(me.key.role, Role::Contributor);
    assert_eq!(me.key.principal, "claude/laptop");
    assert_eq!(me.key.used_by, UsedBy::Agent);
    let tenant = me.tenant.expect("a tenant key names its tenant");
    assert_eq!((tenant.id, tenant.name), (boot.tenant_id, name("acme")));
    let default = me.default_workspace.expect("the journalled default");
    assert_eq!(
        (default.id, default.name, default.path.as_str()),
        (quarter, name("q1-2027"), "universe.crew.q1-2027")
    );
    let named_crew = me.crew.expect("the crew record named at issuance");
    assert_eq!(
        (named_crew.id, named_crew.name),
        (metals.crew_id, name("metals-crew"))
    );
    assert_eq!(
        me.grants
            .iter()
            .map(|g| (g.grant.node, g.grant.role))
            .collect::<Vec<_>>(),
        vec![(crew, Role::Submitter), (crew, Role::Reader)]
    );

    // Another key answers its own record, never the first key's.
    let other = app.whoami(&reader.value).await.expect("whoami");
    assert_eq!(other.key.key_id, reader.key_id);
    assert_eq!(other.key.role, Role::Reader);
    assert_eq!(other.crew, None);
    assert_eq!(
        other.default_workspace.map(|w| (w.id, w.path)),
        Some((crew, "universe.crew".to_owned()))
    );
    assert_eq!(other.grants.len(), 1);
    // The admin key holds no grant and reads itself the same way.
    let root = app.whoami(admin).await.expect("whoami");
    assert_eq!(root.key.key_id, boot.admin_key.key_id);
    assert_eq!(root.key.role, Role::Admin);

    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    let err = app.whoami("oml_not_a_real_key").await.unwrap_err();
    assert!(matches!(err, AppError::Unauthorized), "{err:?}");
}

#[tokio::test]
async fn a_submission_without_claim_key_is_held_under_the_key_derived_from_its_author_and_text() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let first = agent(&app, admin, "crew/agent-7", crew).await;
    let second = agent(&app, admin, "crew/agent-7", crew).await;
    let text = "the canary drains first";
    let derived = |idem: &str| SubmitRequest {
        on_similar: Default::default(),
        claim_key: None,
        ..submit_req(idem, text)
    };

    let receipt = app
        .submit_memory(&first.value, &derived("d1"))
        .await
        .expect("submit")
        .receipt;
    assert_eq!(receipt.claim_key, derive_claim_key(first.key_id, text));
    // Another key's derived key differs, so its claim is a second claim and
    // no conflict tells it the first key's held text (ADR-0039 d6).
    let other = app
        .submit_memory(&second.value, &derived("d2"))
        .await
        .expect("a second claim")
        .receipt;
    assert_eq!(other.claim_key, derive_claim_key(second.key_id, text));
    assert_ne!(other.claim_key, receipt.claim_key);
    let err = app
        .submit_memory(&first.value, &derived("d3"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ClaimKeyConflict), "{err:?}");
    let events = journal(&store, boot.tenant_id).await;
    let capture = &events
        .iter()
        .find(|e| e.envelope.payload["artifact_id"] == receipt.memory_id.to_string())
        .expect("the capture")
        .envelope;
    assert_eq!(capture.event_type, event_types::SUBMISSION_REMEMBER);
    assert_eq!(capture.payload["claim_key"], receipt.claim_key);
}

#[tokio::test]
async fn an_explicit_claim_key_starting_auto_is_refused_naming_claim_key() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "crew/agent-7", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                claim_key: Some("auto-0123456789abcdef".to_owned()),
                ..submit_req("a1", "a fact")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::DerivedClaimKeySent), "{err:?}");
}

#[tokio::test]
async fn a_submission_with_derives_from_and_no_verb_journals_learn_and_an_explicit_verb_keeps_its_event()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "crew/agent-7", crew).await;
    let ancestor = app
        .submit_memory(&writer.value, &submit_req("a0", "an ancestor"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    for (idem, verb, expected) in [
        ("v1", None, event_types::SUBMISSION_LEARN),
        (
            "v2",
            Some(SubmitVerb::Remember),
            event_types::SUBMISSION_REMEMBER,
        ),
        ("v3", Some(SubmitVerb::Learn), event_types::SUBMISSION_LEARN),
    ] {
        app.submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                verb,
                derives_from: vec![ancestor],
                ..submit_req(idem, &format!("derived {idem}"))
            },
        )
        .await
        .expect("submit");
        let events = journal(&store, boot.tenant_id).await;
        let capture = &events.last().expect("an event").envelope;
        assert_eq!(capture.event_type, expected, "{idem}");
    }
}

// ---------------------------------------------------------------------------
// The default serve: a verdict without serve_id (ADR-0039 d10)
// ---------------------------------------------------------------------------

/// A verdict sent without `serve_id`, under Idempotency-Key `idem`.
fn default_verdict(verdict: Verdict, reason: Option<&str>, idem: &str) -> VerdictRequest {
    VerdictRequest {
        serve: None,
        verdict,
        reason: reason.map(str::to_owned),
        idempotency_key: idem.to_owned(),
        attests_not_source_author: false,
    }
}

#[tokio::test]
async fn the_default_serve_id_is_the_reviewers_own_claimed_item() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, dana) = crew_keys(&app, admin, crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let idle = issue(&app, admin, Role::Reviewer, "ida", crew).await;
    let first = held(
        &app,
        &writer.value,
        &submit_req("d1", "the first held claim"),
    )
    .await;
    let second = held(
        &app,
        &writer.value,
        &submit_req("d2", "the second held claim"),
    )
    .await;

    // Each reviewer claims one item: dana the oldest, dora the next, since
    // a row another key claimed is skipped (admission.md review).
    let served = app
        .review_next(&dana.value)
        .await
        .expect("next")
        .expect("item");
    assert_eq!(served.memory.memory_id, first);
    let served = app
        .review_next(&dora.value)
        .await
        .expect("next")
        .expect("item");
    assert_eq!(served.memory.memory_id, second);

    // dora's default is dora's claim, never dana's older one.
    let outcome = app
        .review_verdict(&dora.value, &default_verdict(Verdict::Approve, None, "dv1"))
        .await
        .expect("verdict");
    assert_eq!(outcome.memory_id, second);
    assert_eq!(outcome.state, MemoryStatus::Promoted);
    let first_row = app
        .get_memory(&writer.value, first)
        .await
        .expect("own read");
    assert_eq!(first_row.memory.status, MemoryStatus::Held);

    // A key holding no claim is refused, naming serve_id, and nothing moves.
    let err = app
        .review_verdict(&idle.value, &default_verdict(Verdict::Approve, None, "dv2"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::ServeIdUnresolved { several: false }),
        "{err:?}"
    );
    let first_row = app
        .get_memory(&writer.value, first)
        .await
        .expect("own read");
    assert_eq!(first_row.memory.status, MemoryStatus::Held);

    // dana's default is dana's own claim.
    let outcome = app
        .review_verdict(
            &dana.value,
            &default_verdict(Verdict::Reject, Some("superseded by the second"), "dv3"),
        )
        .await
        .expect("verdict");
    assert_eq!(outcome.memory_id, first);
    assert_eq!(outcome.state, MemoryStatus::Rejected);
}

// ---------------------------------------------------------------------------
// Connector keys, connect codes and connections (ADR-0031 d1, d7, d8, d11)
// ---------------------------------------------------------------------------

/// The fixture deployment's `oauth.issuer`.
const ISSUER: &str = "https://oml.example.com";

/// An app over `store` whose deployment sets `oauth.issuer` (ADR-0031 d1).
fn oauth_app_over(store: MemStore) -> TestApp {
    app_over(store).with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"))
}

/// A writer connector key's issuance: `connect_code: true` (ADR-0031 d7).
/// A connector key in the role its grants fit (ADR-0093 d2): a contributor
/// where they read and write, a submitter where they only write, a reader
/// where they only read.
fn connector_req(principal: &str, grants: Vec<GrantRequest>) -> IssueKeyRequest {
    let holds = |role: Role| grants.iter().any(|g| g.role == role);
    let role = match (holds(Role::Reader), holds(Role::Submitter)) {
        (true, true) => Role::Contributor,
        (false, true) => Role::Submitter,
        _ => Role::Reader,
    };
    IssueKeyRequest {
        connect_code: true,
        ..issue_req(role, principal, grants)
    }
}

/// The `details.reason` of an `oauth.connect_refused`, else `None`.
fn connect_refused(err: &AppError) -> Option<ConnectRefused> {
    match err {
        AppError::OAuth(Refusal::ConnectRefused(reason)) => Some(*reason),
        _ => None,
    }
}

fn at(value: &str) -> EventTime {
    EventTime::parse(value).expect("a fixed-width fixture time")
}

static FIXTURE_EVENT: AtomicU64 = AtomicU64::new(0);

/// Seals one event on `tenant`'s head with the test key and commits it with
/// `fold`, as the lead would: for the acts this suite drives beneath the use
/// cases (an operator key, a key's revocation, a token exchange).
async fn seal_onto(
    store: &MemStore,
    tenant: Uuid,
    event_type: &str,
    when: &str,
    payload: Value,
    fold: MetadataFold,
) -> u64 {
    let events = journal(store, tenant).await;
    let draft = EventDraft {
        tenant_id: tenant,
        event_id: Uuid::from_u128(
            0xF1C5_0000 + u128::from(FIXTURE_EVENT.fetch_add(1, Ordering::Relaxed)),
        ),
        event_type: event_type.to_owned(),
        principal: "fixture".to_owned(),
        api_key_id: None,
        at: at(when),
        payload,
    };
    let envelope = next_envelope(events.last(), draft).expect("a lawful draft");
    let event = sign(envelope, &SigningKey::from_bytes(&TEST_SEED)).expect("signing");
    let seq = event.envelope.seq;
    store
        .commit(CommitRequest {
            outbox: OutboxRow {
                event_id: event.envelope.event_id,
                topic: event_type.to_owned(),
                payload: json!({ "seq": seq }),
            },
            event,
            fold,
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
        .expect("the fixture commit");
    seq
}

/// An operator key in `tenant`, which no use case issues there: its value.
async fn operator_key(store: &MemStore, tenant: Uuid) -> String {
    let value = "oml_operator-fixture-value".to_owned();
    let key_id = Uuid::from_u128(0x0BE7_0001);
    let record = KeyRecord {
        profile: None,
        key_id,
        tenant_id: tenant,
        role: Role::Operator,
        principal: "operator".to_owned(),
        used_by: UsedBy::Person,
        default_workspace: None,
        issued_by: None,
        credential: Credential::Bearer,
        key_hash: Some(sha256_digest_string(value.as_bytes())),
        name: Some(name("operator-fixture")),
        crew_id: None,
        revoked_at: None,
        user: None,
        session_user: None,
        guardrail_scope: GuardrailScope::Ancestors,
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
    };
    seal_onto(
        store,
        tenant,
        event_types::KEY_ISSUED,
        "2026-10-29T12:00:30.000000Z",
        json!({ "key_id": key_id.to_string(), "role": "operator" }),
        MetadataFold::KeyIssued(record),
    )
    .await;
    value
}

/// The fixture authorization code's digest for `connection`.
fn auth_code(connection: Uuid) -> Sha256Hash {
    Sha256Hash::digest(&[b"auth-code:".as_slice(), connection.as_bytes()].concat())
}

/// Enters the key's code on the authorization page and confirms Connect,
/// on the store, as the page does: `connection` is created `authorized`
/// (roles-and-keys.md connections lifecycle; ADR-0031 d9).
async fn authorize(store: &MemStore, tenant: Uuid, key_id: Uuid, code_id: Uuid, connection: Uuid) {
    assert!(
        store
            .spend_code(tenant, code_id, &at("2026-10-29T12:05:00.000000Z"))
            .await
            .expect("code entry"),
        "the code's first correct entry spends it"
    );
    let handle = Sha256Hash::digest(&[b"handle:".as_slice(), connection.as_bytes()].concat());
    store
        .authorization_insert(AuthorizationRecord {
            authorization_id: Uuid::from_u128(connection.as_u128() ^ 0xA000_0000),
            handle_hash: handle,
            client_id: "https://claude.ai/oauth/mcp-oauth-client-metadata".to_owned(),
            client_kind: ClientKind::Cimd,
            metadata_digest: Sha256Hash::digest(b"client metadata"),
            redirect_uri: "https://claude.ai/api/mcp/auth_callback".to_owned(),
            redirect_uri_sent: true,
            code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_owned(),
            state: None,
            expires_at: at("2026-10-29T12:09:00.000000Z"),
            code_id,
            code_tenant_id: tenant,
            key_id,
        })
        .await
        .expect("the authorization request");
    let outcome = store
        .connection_connect(
            &handle,
            ConnectGrant {
                connection_id: connection,
                resource: format!("{ISSUER}/mcp"),
                auth_code_hash: auth_code(connection),
                auth_code_expires_at: at("2026-10-29T12:07:00.000000Z"),
                at: at("2026-10-29T12:05:30.000000Z"),
            },
        )
        .await
        .expect("Connect");
    assert!(
        matches!(outcome, ConnectOutcome::Authorized { .. }),
        "{outcome:?}"
    );
}

/// The token exchange's `connection.opened` for an `authorized`
/// connection, replacing none (event-catalog.md `connection.opened`).
async fn open(store: &MemStore, tenant: Uuid, connection: Uuid) {
    let token = |kind: &[u8]| MintedToken {
        token_hash: Sha256Hash::digest(&[kind, connection.as_bytes()].concat()),
        expires_at: at("2026-11-28T12:06:00.000000Z"),
    };
    seal_onto(
        store,
        tenant,
        event_types::CONNECTION_OPENED,
        "2026-10-29T12:06:00.000000Z",
        json!({ "connection_id": connection.to_string(), "replaces_connection_id": Value::Null }),
        MetadataFold::ConnectionOpened {
            connection_id: connection,
            replaces: None,
            auth_code_hash: auth_code(connection),
            tokens: TokenPair {
                access: token(b"access:"),
                refresh: token(b"refresh:"),
            },
        },
    )
    .await;
}

/// `POST /v2/keys` with `connect_code: true` mints no value: the key's
/// credential is `connection` and it has no hash, `key.issued`, every
/// `grant.issued` and `connection.code_issued` commit in that order, and the
/// response carries the code, its id, its expiry ten minutes on and the
/// connector URL `<issuer>/mcp` in the value's place (roles-and-keys.md
/// issuance order, step 7; event-catalog.md `connection.code_issued`;
/// ADR-0031 d7, d8).
#[tokio::test]
async fn a_connector_key_is_issued_with_a_connect_code_and_no_value() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key;
    let head = journal(&store, boot.tenant_id).await.len();

    let issued = app
        .issue_key(
            &admin.value,
            &connector_req(
                "crew/claude-mobile",
                vec![grant(crew, Role::Submitter), grant(crew, Role::Reader)],
            ),
        )
        .await
        .expect("a connector key");

    assert!(issued.value.is_empty(), "a connector key has no value");
    let code = issued.connect_code.as_ref().expect("the connect code");
    assert_eq!(code.connector_url, format!("{ISSUER}/mcp"));
    let symbols = code
        .code
        .as_deref()
        .expect("a fresh answer carries the code");
    let parsed = ConnectCode::parse(symbols).expect("twelve Crockford symbols");
    assert_eq!(parsed.grouped(), symbols, "shown as three groups of four");

    let events = journal(&store, boot.tenant_id).await;
    let types: Vec<&str> = events[head..]
        .iter()
        .map(|e| e.envelope.event_type.as_str())
        .collect();
    assert_eq!(
        types,
        [
            event_types::ADMIN_ACT,
            event_types::KEY_ISSUED,
            event_types::GRANT_ISSUED,
            event_types::GRANT_ISSUED,
            event_types::CONNECTION_CODE_ISSUED,
        ]
    );
    let act_id = events[head].envelope.payload["act_id"].clone();
    let key_issued = &events[head + 1].envelope;
    assert_eq!(key_issued.payload["credential"], "connection");
    assert_eq!(issued.access.issued_seq, key_issued.seq);
    let grant_seqs: Vec<u64> = issued.access.grants.iter().map(|g| g.epoch).collect();
    assert_eq!(
        grant_seqs,
        [events[head + 2].envelope.seq, events[head + 3].envelope.seq]
    );
    let code_issued = &events[head + 4].envelope;
    assert_eq!(
        code_issued.payload,
        json!({
            "code_id": code.code_id.to_string(),
            "key_id": issued.key_id.to_string(),
            "issued_by_key_id": admin.key_id.to_string(),
            "expires_at": code.expires_at.as_str(),
            "voids_code_id": Value::Null,
            "act_id": act_id,
        })
    );
    let ttl = code.expires_at.unix_micros() - code_issued.at.unix_micros();
    assert!(
        (599_000_000..=600_000_000).contains(&ttl),
        "the code lives oauth.connect_code_ttl's shipped ten minutes: {ttl} µs"
    );

    let key = store
        .key(boot.tenant_id, issued.key_id)
        .await
        .expect("read")
        .expect("the key's row");
    assert_eq!(key.credential, Credential::Connection);
    assert_eq!(key.key_hash, None);
    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].code_id, code.code_id);
    assert_eq!(codes[0].code_hash, Sha256Hash(parsed.digest()));
    assert_eq!(codes[0].issued_seq, code_issued.seq);
    assert_eq!(codes[0].expires_at, code.expires_at);
}

/// Step 7 refuses a connect code for a key role of `admin` or `operator`
/// with `oauth.connect_refused` and `details.reason: role`, journalling
/// nothing (roles-and-keys.md issuance order, step 7; ADR-0031 d7).
#[tokio::test]
async fn an_admin_or_operator_role_is_refused_a_connect_code_by_its_reason() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, _) = tenant(&app).await;
    let operator = operator_key(&store, boot.tenant_id).await;
    ops_person(&app, &boot.admin_key.value).await;
    let head = journal(&store, boot.tenant_id).await.len();

    let err = app
        .issue_key(
            &boot.admin_key.value,
            &ops_admin(IssueKeyRequest {
                connect_code: true,
                ..issue_req(Role::Admin, "second-admin", Vec::new())
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(connect_refused(&err), Some(ConnectRefused::Role), "{err:?}");
    let err = app
        .issue_key(
            &operator,
            &IssueKeyRequest {
                connect_code: true,
                ..issue_req(Role::Operator, "second-operator", Vec::new())
            },
        )
        .await
        .unwrap_err();
    assert_eq!(connect_refused(&err), Some(ConnectRefused::Role), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// Step 7 refuses a connect code for a key attested `used_by: service`
/// with `used_by_service`, journalling nothing (ADR-0031 d7).
#[tokio::test]
async fn a_service_held_key_is_refused_a_connect_code() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .issue_key(
            &boot.admin_key.value,
            &IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..connector_req("reconciler", vec![grant(crew, Role::Submitter)])
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::UsedByService),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A deployment that has not named its public origin cannot advertise
/// one: step 7 refuses a connector key with `not_configured`, journalling
/// nothing, while a bearer key issues as before (ADR-0031 d1, d7).
#[tokio::test]
async fn a_connector_key_is_refused_when_oauth_issuer_is_unset() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .issue_key(
            &boot.admin_key.value,
            &connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::NotConfigured),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    let bearer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;
    assert!(bearer.value.starts_with("oml_"));
    assert!(bearer.connect_code.is_none());
}

/// The connect-code step is the seventh, after the default workspace and
/// before the name, which ADR-0026 d5 checks after every other check: a
/// taken name with a refused connect code answers the connect code's
/// refusal, an uncovered default answers before step 7, and only a key that
/// can hold a connection reaches `name.taken`, which journals nothing
/// (roles-and-keys.md issuance order, steps 6–8; ADR-0031 d7).
#[tokio::test]
async fn the_name_check_runs_after_the_connect_code_step() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    app.issue_key(
        admin,
        &IssueKeyRequest {
            name: name("claude-mobile"),
            ..issue_req(Role::Submitter, "wanda", vec![grant(crew, Role::Submitter)])
        },
    )
    .await
    .expect("the name's first key");
    let head = journal(&store, boot.tenant_id).await.len();
    let taken = |req: IssueKeyRequest| IssueKeyRequest {
        name: name("claude-mobile"),
        ..req
    };

    let err = app
        .issue_key(
            admin,
            &taken(IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..connector_req("p", vec![grant(crew, Role::Submitter)])
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::UsedByService),
        "{err:?}"
    );
    let unset = app_over(store.clone());
    let err = unset
        .issue_key(
            admin,
            &taken(connector_req("p", vec![grant(crew, Role::Submitter)])),
        )
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::NotConfigured),
        "{err:?}"
    );
    let err = app
        .issue_key(
            admin,
            &taken(IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                default_workspace: Some(other.into()),
                ..connector_req("p", vec![grant(crew, Role::Submitter)])
            }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::DefaultUncovered { .. }),
        "step 6 answers before step 7: {err:?}"
    );
    let err = app
        .issue_key(
            admin,
            &taken(connector_req("p", vec![grant(crew, Role::Submitter)])),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::NameTaken { kind: NamedKind::Key, name } if name.as_str() == "claude-mobile"),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A key is a bearer key or a connector key, never both: a connect code for
/// a key that has a value answers `oauth.connect_refused` (`bearer_key`)
/// and journals nothing (ADR-0031 d7, d8).
#[tokio::test]
async fn minting_a_code_for_a_bearer_key_is_refused() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let bearer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .mint_connect_code(admin, bearer.key_id.into())
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::BearerKey),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A revoked connector key is refused a code with `revoked`, and a
/// deployment without `oauth.issuer` with `not_configured`, each
/// journalling nothing (http-api.md `POST /v2/keys/{key_id}/connect-codes`;
/// ADR-0031 d1, d8).
#[tokio::test]
async fn minting_a_code_for_a_revoked_key_or_without_oauth_issuer_is_refused() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let live = app
        .issue_key(
            admin,
            &connector_req("crew/a", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let revoked = app
        .issue_key(
            admin,
            &connector_req("crew/b", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    seal_onto(
        &store,
        boot.tenant_id,
        event_types::KEY_REVOKED,
        "2026-10-29T12:01:00.000000Z",
        json!({ "key_id": revoked.key_id.to_string() }),
        MetadataFold::KeyRevoked {
            key_id: revoked.key_id,
        },
    )
    .await;
    let head = journal(&store, boot.tenant_id).await.len();

    let err = app
        .mint_connect_code(admin, revoked.key_id.into())
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::Revoked),
        "{err:?}"
    );
    let err = app_over(store.clone())
        .mint_connect_code(admin, live.key_id.into())
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::NotConfigured),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A directory reviewer's code outlives the ten-minute default: on a connector key whose grants
/// reach one workspace and not the universe, a code minted with a lifetime lives that long, the
/// key shows it as an extended code, and an ordinary code is not named so (ADR-0067 d3).
#[tokio::test]
async fn a_connect_code_minted_with_a_lifetime_lives_that_long_on_a_key_confined_to_one_workspace()
{
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let issued = app
        .issue_key(
            admin,
            &connector_req("crew/reviewer", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let ordinary = issued.connect_code.expect("the issuance code");
    let shown = app
        .live_connect_code(admin, issued.key_id.into())
        .await
        .expect("the live code")
        .expect("the issuance code is live");
    assert_eq!(shown.code_id, ordinary.code_id);
    assert!(!shown.extended, "an ordinary code is not an extended one");

    let seven_days = 7 * 24 * 3600;
    let reviewer = app
        .mint_connect_code_with_ttl(admin, issued.key_id.into(), Some(seven_days))
        .await
        .expect("a reviewer code");
    let lives = reviewer.expires_at.unix_micros() - ordinary.expires_at.unix_micros();
    let asked = (seven_days - CONNECT_CODE_TTL_SECS) * 1_000_000;
    assert!(
        (lives - asked).abs() < 1_000_000,
        "the code lives the lifetime asked, not the default: {lives} vs {asked}"
    );
    let shown = app
        .live_connect_code(admin, by_name(issued.name.as_str()))
        .await
        .expect("the live code")
        .expect("the reviewer code is live");
    assert_eq!(shown.code_id, reviewer.code_id);
    assert!(shown.extended, "a code that outlives the default is named");
}

/// A long-lived code is a standing credential, so it is minted only for a key that can reach one
/// workspace: a key naming a user root, a key granted on the universe and a key granted on two
/// workspaces are each refused `not_confined`, a lifetime past thirty days is refused whatever
/// the key, and none of them journals anything (ADR-0067 d3).
#[tokio::test]
async fn a_long_lived_code_is_refused_for_a_key_that_reaches_more_than_one_workspace() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let two = app
        .issue_key(
            admin,
            &connector_req(
                "crew/two",
                vec![grant(crew, Role::Submitter), grant(other, Role::Reader)],
            ),
        )
        .await
        .expect("a connector key");
    let universe = app
        .issue_key(
            admin,
            &connector_req(
                "crew/universe",
                vec![grant(boot.root_workspace_id, Role::Submitter)],
            ),
        )
        .await
        .expect("a connector key");
    let one = app
        .issue_key(
            admin,
            &connector_req("crew/one", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let head = journal(&store, boot.tenant_id).await.len();

    for key in [&two, &universe] {
        let err = app
            .mint_connect_code_with_ttl(admin, key.key_id.into(), Some(24 * 3600))
            .await
            .unwrap_err();
        assert_eq!(
            connect_refused(&err),
            Some(ConnectRefused::NotConfined),
            "{err:?}"
        );
    }
    let err = app
        .mint_connect_code_with_ttl(admin, one.key_id.into(), Some(31 * 24 * 3600))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::ConnectCodeLifetime { .. }),
        "a lifetime past thirty days is refused by name: {err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    // The same keys still take an ordinary code: the restriction is on the long life.
    app.mint_connect_code(admin, two.key_id.into())
        .await
        .expect("an ordinary code for a key that reaches two workspaces");
}

/// A key has at most one live code: minting one names the key's unredeemed
/// code in `voids_code_id` and voids it in the same commit, so the first
/// code's `voided_seq` is the second's `issued_seq` (event-catalog.md
/// `connection.code_issued`; ADR-0031 d8).
#[tokio::test]
async fn minting_a_second_code_voids_the_first() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let issued = app
        .issue_key(
            admin,
            &connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let first = issued.connect_code.expect("the first code");

    let second = app
        .mint_connect_code(admin, by_name(issued.name.as_str()))
        .await
        .expect("a second code");
    assert_ne!(second.code_id, first.code_id);
    assert_ne!(second.code, first.code);
    assert_eq!(second.connector_url, format!("{ISSUER}/mcp"));

    let events = journal(&store, boot.tenant_id).await;
    let minted = &events.last().expect("the mint").envelope;
    assert_eq!(minted.event_type, event_types::CONNECTION_CODE_ISSUED);
    assert_eq!(
        minted.payload["voids_code_id"],
        json!(first.code_id.to_string())
    );
    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert_eq!(codes.len(), 2);
    assert_eq!(codes[0].code_id, first.code_id);
    assert_eq!(codes[0].voided_seq, Some(minted.seq));
    assert_eq!(codes[1].code_id, second.code_id);
    assert_eq!(codes[1].voided_seq, None);
}

/// An `authorized` connection is not journalled, not listed and cannot be
/// named: revoking it answers `access.not_found`, as an unknown id does,
/// and journals nothing (http-api.md
/// `POST /v2/keys/{key_id}/connections/{connection_id}/revoke`; ADR-0031
/// d11).
#[tokio::test]
async fn revoking_an_authorized_connection_answers_not_found() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let issued = app
        .issue_key(
            admin,
            &connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let code = issued.connect_code.expect("the code");
    let connection = Uuid::from_u128(0xC0_0001);
    authorize(
        &store,
        boot.tenant_id,
        issued.key_id,
        code.code_id,
        connection,
    )
    .await;
    let head = journal(&store, boot.tenant_id).await.len();

    for named in [connection, Uuid::from_u128(0xC0_DEAD)] {
        let err = app
            .revoke_connection(admin, issued.key_id.into(), named, None)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    assert!(
        app.list_connections(admin, issued.key_id.into())
            .await
            .expect("the listing")
            .is_empty(),
        "an authorized connection is not listed"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    let row = store
        .connection(boot.tenant_id, connection)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.state, ConnectionState::Authorized);
}

/// Listing a key's connections and revoking one are served whether or not
/// `oauth.issuer` is set, so an admin can clean up while the surface is
/// off: the open connection is listed, its revocation journals
/// `connection.revoked` with the cause `admin` and the digest of the reason
/// given, and the listing then still holds the connection as revoked by an
/// admin at that event's seq: a key's open and revoked connections are
/// listed, an `authorized` one is not (ADR-0031 d1, d11, d12).
#[tokio::test]
async fn connections_are_listed_and_revoked_with_oauth_issuer_unset() {
    let store = MemStore::new();
    let (boot, crew) = tenant(&oauth_app_over(store.clone())).await;
    let admin = &boot.admin_key;
    let issued = oauth_app_over(store.clone())
        .issue_key(
            &admin.value,
            &connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let code = issued.connect_code.expect("the code");
    let connection = Uuid::from_u128(0xC0_0002);
    authorize(
        &store,
        boot.tenant_id,
        issued.key_id,
        code.code_id,
        connection,
    )
    .await;
    open(&store, boot.tenant_id, connection).await;

    let app = app_over(store.clone());
    let listed = app
        .list_connections(&admin.value, by_name(issued.name.as_str()))
        .await
        .expect("the listing");
    let ids: Vec<Uuid> = listed.iter().map(|c| c.connection_id).collect();
    assert_eq!(ids, [connection]);
    assert_eq!(listed[0].state, ConnectionState::Open);

    let revoked = app
        .revoke_connection(
            &admin.value,
            issued.key_id.into(),
            connection,
            Some("lost phone"),
        )
        .await
        .expect("the revocation");
    assert_eq!(revoked.state, ConnectionState::Revoked(RevokedCause::Admin));
    let events = journal(&store, boot.tenant_id).await;
    let event = &events.last().expect("the revocation").envelope;
    assert_eq!(event.event_type, event_types::CONNECTION_REVOKED);
    assert_eq!(revoked.revoked_seq, Some(event.seq));
    assert_eq!(event.api_key_id, Some(admin.key_id));
    assert_eq!(
        event.payload,
        json!({
            "connection_id": connection.to_string(),
            "key_id": issued.key_id.to_string(),
            "revoked_by_key_id": admin.key_id.to_string(),
            "cause": "admin",
            "reason_digest": sha256_digest_string(b"lost phone"),
            // A connection's revocation is an admin act (ADR-0097 d2).
            "act_id": event.payload["act_id"],
        })
    );
    assert!(event.payload["act_id"].is_string());
    let listed = app
        .list_connections(&admin.value, issued.key_id.into())
        .await
        .expect("the listing");
    let ids: Vec<Uuid> = listed.iter().map(|c| c.connection_id).collect();
    assert_eq!(ids, [connection], "a revoked connection is still listed");
    assert_eq!(
        listed[0].state,
        ConnectionState::Revoked(RevokedCause::Admin)
    );
    assert_eq!(listed[0].revoked_seq, Some(event.seq));
    let err = app
        .revoke_connection(&admin.value, issued.key_id.into(), connection, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::NotFound),
        "a revoked connection is not open: {err:?}"
    );
}

/// The code appears in the issuance's answer and nowhere else: no payload
/// of the issuance's or a mint's events carries its symbols, its grouped
/// form or its digest in any spelling (event-catalog.md
/// `connection.code_issued`; ADR-0031 d8).
#[tokio::test]
async fn no_journal_payload_of_the_issuance_carries_the_code_or_its_digest() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let head = journal(&store, boot.tenant_id).await.len();
    let issued = app
        .issue_key(
            admin,
            &connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    let minted = app
        .mint_connect_code(admin, issued.key_id.into())
        .await
        .expect("a second code");
    let mut secrets = Vec::new();
    for shown in [issued.connect_code.expect("the code"), minted] {
        let grouped = shown.code.expect("a fresh answer carries the code");
        let code = ConnectCode::parse(&grouped).expect("a code");
        let digest = Sha256Hash(code.digest());
        let hex: String = code.digest().iter().map(|b| format!("{b:02x}")).collect();
        secrets.extend([
            grouped,
            code.symbols().to_owned(),
            digest.to_string(),
            hex.clone(),
            hex.to_uppercase(),
        ]);
    }
    for event in &journal(&store, boot.tenant_id).await[head..] {
        let payload = event.envelope.payload.to_string();
        for secret in &secrets {
            assert!(
                !payload.contains(secret.as_str()),
                "{} carries {secret}",
                event.envelope.event_type
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The authorization page: code entry, Connect and Cancel (ADR-0031 d8, d9)
// ---------------------------------------------------------------------------

/// The fixture client's metadata document URL.
const DOC_URL: &str = "https://client.example.com/oauth/metadata.json";

/// The fixture authorize request's `state`.
const STATE: &str = "opaque state";

/// The fixture client's document, served for an hour.
fn client_documents() -> MemDocuments {
    let docs = MemDocuments::new();
    let body = format!(
        r#"{{"client_id":"{DOC_URL}","client_name":"Claude","redirect_uris":["{CLAUDE_CALLBACK}"]}}"#
    );
    docs.serve(DOC_URL, Ok((body.into_bytes(), 3_600)));
    docs
}

/// A valid authorize request's sealed handle: the page that asks for the
/// code (ADR-0031 d9 step 1).
async fn code_page(app: &TestApp) -> String {
    let params = AuthorizeParams {
        client_id: Some(DOC_URL.to_owned()),
        redirect_uri: Some(CLAUDE_CALLBACK.to_owned()),
        response_type: Some("code".to_owned()),
        code_challenge: Some("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_owned()),
        code_challenge_method: Some("S256".to_owned()),
        state: Some(STATE.to_owned()),
        resource: Some(format!("{ISSUER}/mcp")),
        scope: Some("mcp".to_owned()),
        repeated: false,
    };
    match app
        .authorize_request(params, &client_documents(), &PlainSealer)
        .await
        .expect("an authorize request is answered")
    {
        AuthorizeOutcome::Page(page) => page.handle,
        other => panic!("a valid request is a page: {other:?}"),
    }
}

/// A writer connector key on `grants` and its connect code's symbols.
async fn connector_with_code(
    app: &TestApp,
    admin: &str,
    grants: Vec<GrantRequest>,
) -> (IssuedKey, String) {
    let issued = app
        .issue_key(admin, &connector_req("crew/claude-mobile", grants))
        .await
        .expect("a connector key");
    let code = issued
        .connect_code
        .as_ref()
        .and_then(|c| c.code.clone())
        .expect("a fresh answer carries the code");
    (issued, code)
}

/// The confirmation a correct code answers.
async fn entered(app: &TestApp, handle: &str, code: &str) -> ConfirmationView {
    match app
        .enter_code(handle, code, &PlainSealer)
        .await
        .expect("code entry is answered")
    {
        CodeEntryOutcome::Confirmation(view) => *view,
        other => panic!("a correct code shows the confirmation: {other:?}"),
    }
}

/// The attempts a sealed handle's request has left.
fn attempts_left(handle: &str) -> u8 {
    let now = at("2026-10-29T12:00:01.000000Z");
    open_request(PlainSealer.open(handle).as_deref(), &now)
        .expect("a live request")
        .attempts_left
}

/// The redirect a refusal of a known request answers: `access_denied` to
/// the fixture request's redirect URI with its `state` and `iss` (errors.md
/// `oauth.authorization_expired`; ADR-0031 d9).
fn denied_redirect(reason: AuthorizationExpired) -> ConfirmOutcome {
    ConfirmOutcome::Denied {
        error: Refusal::AuthorizationExpired(reason),
        redirect_uri: CLAUDE_CALLBACK.to_owned(),
        state: Some(STATE.to_owned()),
        iss: ISSUER.to_owned(),
    }
}

fn authorization_expired(err: &AppError) -> Option<AuthorizationExpired> {
    match err {
        AppError::OAuth(Refusal::AuthorizationExpired(reason)) => Some(*reason),
        _ => None,
    }
}

/// After a correct code the confirmation shows the tenant by its name, the
/// key's name, principal and role, every granted workspace by name with the
/// grant's role, the workspaces each verb-kind sentence names, and no
/// self-signed workspace; the code is spent and the request's row is written
/// under the SHA-256 of the confirmation's handle (http-api.md
/// `POST /oauth/authorize`; ADR-0031 d8, d9 step 2).
#[tokio::test]
async fn a_correct_code_shows_the_keys_tenant_name_role_and_granted_workspaces() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let notes = workspace(&app, admin, "notes", boot.root_workspace_id).await;
    let (issued, code) = connector_with_code(
        &app,
        admin,
        vec![grant(crew, Role::Submitter), grant(notes, Role::Reader)],
    )
    .await;
    let handle = code_page(&app).await;

    let view = entered(&app, &handle, &code.to_lowercase()).await;

    assert_eq!(view.tenant_name, name("acme"));
    assert_eq!(view.key_name, Some(issued.name.clone()));
    assert_eq!(view.principal, "crew/claude-mobile");
    assert_eq!(view.role, Role::Contributor);
    let grants: Vec<(Uuid, Name, Role)> = view
        .grants
        .iter()
        .map(|g| (g.workspace_id, g.workspace.clone(), g.role))
        .collect();
    assert_eq!(
        grants,
        [
            (crew, name("crew"), Role::Submitter),
            (notes, name("notes"), Role::Reader)
        ]
    );
    assert_eq!(view.writes_in, [name("crew")]);
    assert_eq!(view.reads_in, [name("notes")]);
    assert!(view.proposes_in.is_empty());
    assert!(view.self_signed_in.is_empty());

    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert!(codes[0].redeemed_at.is_some(), "the correct entry spent it");
    let row = store
        .authorization(&Sha256Hash::digest(view.handle.as_bytes()))
        .await
        .expect("read")
        .expect("the request's row, by the handle's digest");
    assert_eq!(row.code_id, codes[0].code_id);
    assert_eq!(row.code_tenant_id, boot.tenant_id);
    assert_eq!(row.key_id, issued.key_id);
    assert_eq!(row.client_id, DOC_URL);
    assert_eq!(row.client_kind, ClientKind::Cimd);
    assert_eq!(row.redirect_uri, CLAUDE_CALLBACK);
    assert_eq!(row.state.as_deref(), Some(STATE));
    assert_eq!(view.handle.len(), 43, "a 256-bit handle in base62");
    assert_eq!(app.connect_code_failures(), 0);
}

/// An unknown, malformed, expired, voided or spent code answers the one
/// refusal, `oauth.connect_code_invalid`, with one attempt fewer under a
/// new sealed handle, writes no request row and counts one deployment-wide
/// failure for each (http-api.md `POST /oauth/authorize`; ADR-0031 d8, d9
/// step 2, d14).
#[tokio::test]
async fn a_wrong_code_of_any_kind_answers_the_same_refusal_with_one_attempt_fewer() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    // Voided: a newer code replaced it.
    let (voided_key, voided) =
        connector_with_code(&app, admin, vec![grant(crew, Role::Submitter)]).await;
    app.mint_connect_code(admin, voided_key.key_id.into())
        .await
        .expect("a newer code");
    // Spent: entered correctly on another page.
    let (_, spent) = connector_with_code(&app, admin, vec![grant(crew, Role::Submitter)]).await;
    entered(&app, &code_page(&app).await, &spent).await;
    // Expired: a code whose ten minutes are over.
    let (expired_key, _) =
        connector_with_code(&app, admin, vec![grant(crew, Role::Submitter)]).await;
    let expired = "EXPD-EXPD-EXPD";
    let live = store
        .connect_codes(boot.tenant_id, expired_key.key_id)
        .await
        .expect("codes")[0]
        .code_id;
    seal_onto(
        &store,
        boot.tenant_id,
        event_types::CONNECTION_CODE_ISSUED,
        "2026-10-29T11:50:00.000000Z",
        json!({ "code_id": Uuid::from_u128(0xE5_0001).to_string() }),
        MetadataFold::ConnectCodeIssued {
            code: oml_app::types::ConnectCode {
                code_id: Uuid::from_u128(0xE5_0001),
                key_id: expired_key.key_id,
                code_hash: Sha256Hash(ConnectCode::parse(expired).expect("a code").digest()),
                expires_at: at("2026-10-29T11:59:00.000000Z"),
            },
            voids: Some(live),
        },
    )
    .await;
    let rows = store.authorization_count();

    for (kind, entry) in [
        ("unknown", "ZZZZ-ZZZZ-ZZZZ"),
        ("malformed", "not a code"),
        ("expired", expired),
        ("voided", voided.as_str()),
        ("spent", spent.as_str()),
    ] {
        let handle = code_page(&app).await;
        let outcome = app
            .enter_code(&handle, entry, &PlainSealer)
            .await
            .expect("code entry is answered");
        let CodeEntryOutcome::WrongCode {
            handle: next,
            attempts_left: left,
        } = outcome
        else {
            panic!("a {kind} code answers connect_code_invalid: {outcome:?}");
        };
        assert_eq!(left, 4, "a {kind} code costs one attempt");
        assert_ne!(next, handle, "a {kind} code answers a new handle");
        assert_eq!(attempts_left(&next), 4, "the new handle carries it");
    }
    assert_eq!(
        store.authorization_count(),
        rows,
        "no wrong code writes a row"
    );
    assert_eq!(app.connect_code_failures(), 5);
}

/// The fifth wrong entry on one page ends the request: a redirect with
/// `access_denied` (`oauth.authorization_expired`), the `state` and `iss`
/// (http-api.md `POST /oauth/authorize`; ADR-0031 d9 step 2).
#[tokio::test]
async fn the_fifth_wrong_entry_ends_the_request_with_access_denied() {
    let app = oauth_app_over(MemStore::new());
    tenant(&app).await;
    let mut handle = code_page(&app).await;
    for left in (1..=4).rev() {
        match app
            .enter_code(&handle, "ZZZZ-ZZZZ-ZZZZ", &PlainSealer)
            .await
            .expect("code entry is answered")
        {
            CodeEntryOutcome::WrongCode {
                handle: next,
                attempts_left,
            } => {
                assert_eq!(attempts_left, left);
                handle = next;
            }
            other => panic!("a wrong entry with attempts left is the form: {other:?}"),
        }
    }
    let outcome = app
        .enter_code(&handle, "ZZZZ-ZZZZ-ZZZZ", &PlainSealer)
        .await
        .expect("code entry is answered");
    let CodeEntryOutcome::Denied {
        error,
        redirect_uri,
        state,
        iss,
    } = outcome
    else {
        panic!("the fifth wrong entry is a redirect: {outcome:?}");
    };
    assert_eq!(
        error,
        Refusal::AuthorizationExpired(AuthorizationExpired::AttemptsSpent)
    );
    assert_eq!(error.authorize_error(), "access_denied");
    assert_eq!(redirect_uri, CLAUDE_CALLBACK);
    assert_eq!(state.as_deref(), Some(STATE));
    assert_eq!(iss, ISSUER);
    assert_eq!(app.connect_code_failures(), 5);
}

/// The code of a revoked key answers what any code that is not valid
/// answers, so the page never shows a dead key's grants (ADR-0031 d8).
#[tokio::test]
async fn a_revoked_keys_code_answers_connect_code_invalid() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connector_with_code(
        &app,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    seal_onto(
        &store,
        boot.tenant_id,
        event_types::KEY_REVOKED,
        "2026-10-29T12:01:00.000000Z",
        json!({ "key_id": issued.key_id.to_string() }),
        MetadataFold::KeyRevoked {
            key_id: issued.key_id,
        },
    )
    .await;
    let rows = store.authorization_count();

    let outcome = app
        .enter_code(&code_page(&app).await, &code, &PlainSealer)
        .await
        .expect("code entry is answered");

    assert!(
        matches!(
            outcome,
            CodeEntryOutcome::WrongCode {
                attempts_left: 4,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(store.authorization_count(), rows);
    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert!(codes[0].redeemed_at.is_none(), "the code is not spent");
    assert_eq!(
        app.connect_code_failures(),
        1,
        "the entry counts one failure"
    );
}

/// Connect deletes the request's row in its own commit, so a second
/// Connect with the same handle names no row, answers
/// `oauth.authorization_expired`, and one connect code yields one
/// connection (ADR-0031 d9 step 3).
#[tokio::test]
async fn connect_twice_with_one_handle_opens_at_most_one_connection() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connector_with_code(
        &app,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    let view = entered(&app, &code_page(&app).await, &code).await;

    let first = app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .expect("Connect");
    assert!(
        matches!(first, ConfirmOutcome::Connected { .. }),
        "{first:?}"
    );
    let err = app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .unwrap_err();

    assert_eq!(
        authorization_expired(&err),
        Some(AuthorizationExpired::NoRequest),
        "{err:?}"
    );
    let connections = store
        .connections(boot.tenant_id, issued.key_id)
        .await
        .expect("connections");
    assert_eq!(connections.len(), 1);
}

/// A newer code voids the key's spent code, so a Connect on the page that
/// verified it answers `oauth.authorization_expired` as `access_denied` on
/// the request's redirect, with its `state` and `iss`, since the handle
/// names a row, and opens nothing (errors.md; ADR-0031 d8, d9 step 3).
#[tokio::test]
async fn connect_after_a_newer_code_was_minted_answers_authorization_expired() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (issued, code) = connector_with_code(&app, admin, vec![grant(crew, Role::Submitter)]).await;
    let view = entered(&app, &code_page(&app).await, &code).await;
    app.mint_connect_code(admin, issued.key_id.into())
        .await
        .expect("a newer code");

    let outcome = app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .expect("a known handle is answered on its redirect");

    assert_eq!(
        outcome,
        denied_redirect(AuthorizationExpired::CodeVoided),
        "{outcome:?}"
    );
    assert!(
        store
            .connections(boot.tenant_id, issued.key_id)
            .await
            .expect("connections")
            .is_empty()
    );
}

/// Cancel redirects with `access_denied`, the `state` and `iss`, and takes
/// the request's row; the code stays spent, so it neither verifies again
/// nor lets the handle Connect (ADR-0031 d9 step 3).
#[tokio::test]
async fn the_connect_code_stays_spent_after_cancel() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connector_with_code(
        &app,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    let view = entered(&app, &code_page(&app).await, &code).await;

    let cancelled = app
        .confirm(&view.handle, ConfirmAction::Cancel)
        .await
        .expect("Cancel");

    assert_eq!(
        cancelled,
        ConfirmOutcome::Cancelled {
            redirect_uri: CLAUDE_CALLBACK.to_owned(),
            state: Some(STATE.to_owned()),
            iss: ISSUER.to_owned(),
        }
    );
    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert!(codes[0].redeemed_at.is_some(), "the code stays spent");
    let err = app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .unwrap_err();
    assert_eq!(
        authorization_expired(&err),
        Some(AuthorizationExpired::NoRequest)
    );
    let again = app
        .enter_code(&code_page(&app).await, &code, &PlainSealer)
        .await
        .expect("code entry is answered");
    assert!(
        matches!(again, CodeEntryOutcome::WrongCode { .. }),
        "{again:?}"
    );
    assert!(
        store
            .connections(boot.tenant_id, issued.key_id)
            .await
            .expect("connections")
            .is_empty()
    );
}

/// Connect stamps the client's `connected_at`, creates the connection
/// `authorized` with the digest of a 256-bit authorization code alive 60
/// seconds, and redirects with that code, the `state` and `iss`
/// (postgres-schema.md `oauth_clients`; ADR-0031 d5, d9 step 3).
#[tokio::test]
async fn connect_stamps_the_clients_connected_at() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connector_with_code(
        &app,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    let view = entered(&app, &code_page(&app).await, &code).await;
    let client = store.oauth_client(DOC_URL).await.expect("read");
    assert_eq!(client.expect("the cached document").connected_at, None);

    let outcome = app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .expect("Connect");

    let ConfirmOutcome::Connected {
        redirect_uri,
        code: auth_code,
        state,
        iss,
    } = outcome
    else {
        panic!("Connect redirects with a code: {outcome:?}");
    };
    assert_eq!(redirect_uri, CLAUDE_CALLBACK);
    assert_eq!(state.as_deref(), Some(STATE));
    assert_eq!(iss, ISSUER);
    assert_eq!(auth_code.len(), 43, "a 256-bit code in base62");
    let client = store
        .oauth_client(DOC_URL)
        .await
        .expect("read")
        .expect("the cached document");
    assert!(client.connected_at.is_some(), "Connect stamps connected_at");
    let connections = store
        .connections(boot.tenant_id, issued.key_id)
        .await
        .expect("connections");
    let [connection] = connections.as_slice() else {
        panic!("one connection: {connections:?}");
    };
    assert_eq!(connection.state, ConnectionState::Authorized);
    assert_eq!(connection.resource, format!("{ISSUER}/mcp"));
    assert_eq!(
        connection.auth_code_hash,
        Some(Sha256Hash::digest(auth_code.as_bytes()))
    );
    let lifetime = connection
        .auth_code_expires_at
        .as_ref()
        .expect("an expiry")
        .unix_micros()
        - connection.created_at.unix_micros();
    assert_eq!(lifetime, 60_000_000, "the authorization code lives 60 s");
}

/// A confirmation row whose request outlived its ten minutes, copied from
/// the row `view` wrote under a new handle: the handle it answers to.
async fn lapsed_confirmation(store: &MemStore, view: &ConfirmationView) -> String {
    let handle = "a-confirmation-past-its-ten-minutes";
    let row = store
        .authorization(&Sha256Hash::digest(view.handle.as_bytes()))
        .await
        .expect("read")
        .expect("the request's row");
    store
        .authorization_insert(AuthorizationRecord {
            authorization_id: Uuid::from_u128(0x1A_75ED),
            handle_hash: Sha256Hash::digest(handle.as_bytes()),
            expires_at: at("2026-10-29T11:59:59.000000Z"),
            ..row
        })
        .await
        .expect("a lapsed row");
    handle.to_owned()
}

/// A Connect or a Cancel after the request's ten minutes answers
/// `oauth.authorization_expired` as `access_denied` on the request's
/// redirect, with its `state` and `iss`, and opens nothing (errors.md;
/// ADR-0031 d9 step 3).
#[tokio::test]
async fn connect_or_cancel_after_ten_minutes_answers_authorization_expired() {
    for action in [ConfirmAction::Connect, ConfirmAction::Cancel] {
        let store = MemStore::new();
        let app = oauth_app_over(store.clone());
        let (boot, crew) = tenant(&app).await;
        let (issued, code) = connector_with_code(
            &app,
            &boot.admin_key.value,
            vec![grant(crew, Role::Submitter)],
        )
        .await;
        let view = entered(&app, &code_page(&app).await, &code).await;
        let handle = lapsed_confirmation(&store, &view).await;

        let outcome = app
            .confirm(&handle, action)
            .await
            .expect("a known handle is answered on its redirect");

        assert_eq!(
            outcome,
            denied_redirect(AuthorizationExpired::Lapsed),
            "{action:?}"
        );
        assert!(
            store
                .connections(boot.tenant_id, issued.key_id)
                .await
                .expect("connections")
                .is_empty(),
            "{action:?} opens nothing"
        );
    }
}

/// A Cancel on a confirmation whose code a newer code voided answers
/// `oauth.authorization_expired` as `access_denied` on the request's
/// redirect, with its `state` and `iss` (errors.md; ADR-0031 d8, d9 step 3).
#[tokio::test]
async fn cancel_after_a_newer_code_answers_authorization_expired() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (issued, code) = connector_with_code(&app, admin, vec![grant(crew, Role::Submitter)]).await;
    let view = entered(&app, &code_page(&app).await, &code).await;
    app.mint_connect_code(admin, issued.key_id.into())
        .await
        .expect("a newer code");

    let outcome = app
        .confirm(&view.handle, ConfirmAction::Cancel)
        .await
        .expect("a known handle is answered on its redirect");

    assert_eq!(outcome, denied_redirect(AuthorizationExpired::CodeVoided));
}

/// A code entered on a handle whose request outlived its ten minutes ends
/// the request as `access_denied` on its redirect, with its `state` and
/// `iss`, since the handle opens and so is known; one that does not open
/// answers `oauth.authorization_expired` on the page. Either is checked
/// before the code: neither spends it, writes a row nor counts a failure
/// (errors.md; ADR-0031 d8, d9 steps 1 and 2).
#[tokio::test]
async fn a_code_entered_on_a_lapsed_or_unopened_handle_spends_nothing_and_counts_no_failure() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connector_with_code(
        &app,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    let live = code_page(&app).await;
    let request = open_request(
        PlainSealer.open(&live).as_deref(),
        &at("2026-10-29T12:00:01.000000Z"),
    )
    .expect("a live request");
    let lapsed = PlainSealer.seal(
        &AuthorizationRequest {
            expires_at: at("2026-10-29T11:59:59.000000Z"),
            ..request
        }
        .encode(),
    );
    let rows = store.authorization_count();

    let outcome = app
        .enter_code(&lapsed, &code, &PlainSealer)
        .await
        .expect("a handle that opens is answered on its redirect");
    let CodeEntryOutcome::Denied {
        error,
        redirect_uri,
        state,
        iss,
    } = outcome
    else {
        panic!("a lapsed handle is a redirect: {outcome:?}");
    };
    assert_eq!(
        error,
        Refusal::AuthorizationExpired(AuthorizationExpired::Lapsed)
    );
    assert_eq!(error.authorize_error(), "access_denied");
    assert_eq!(redirect_uri, CLAUDE_CALLBACK);
    assert_eq!(state.as_deref(), Some(STATE));
    assert_eq!(iss, ISSUER);

    let err = app
        .enter_code("not a sealed handle", &code, &PlainSealer)
        .await
        .unwrap_err();
    assert_eq!(
        authorization_expired(&err),
        Some(AuthorizationExpired::Unopened),
        "{err:?}"
    );

    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert!(codes[0].redeemed_at.is_none(), "the code is not spent");
    assert_eq!(store.authorization_count(), rows, "no row is written");
    assert_eq!(app.connect_code_failures(), 0, "no failure is counted");
    entered(&app, &live, &code).await;
}

/// Without `oauth.issuer` the authorization page does not exist: a code
/// entry and a confirmation answer `access.not_found` (http-api.md;
/// ADR-0031 d1).
#[tokio::test]
async fn the_page_does_not_exist_without_an_issuer() {
    let store = MemStore::new();
    let oauth = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&oauth).await;
    let (_, code) = connector_with_code(
        &oauth,
        &boot.admin_key.value,
        vec![grant(crew, Role::Submitter)],
    )
    .await;
    let handle = code_page(&oauth).await;
    let view = entered(&oauth, &code_page(&oauth).await, &code).await;
    let app = app_over(store);

    let entry = app.enter_code(&handle, &code, &PlainSealer).await;
    assert!(matches!(entry, Err(AppError::NotFound)), "{entry:?}");
    for action in [ConfirmAction::Connect, ConfirmAction::Cancel] {
        let outcome = app.confirm(&view.handle, action).await;
        assert!(
            matches!(outcome, Err(AppError::NotFound)),
            "{action:?}: {outcome:?}"
        );
    }
}

/// A reviewer connector key's confirmation names its granted workspaces in
/// the propose sentence and in no write or read sentence (http-api.md
/// "The authorization page"; ADR-0031 d9 step 2).
#[tokio::test]
async fn a_reviewer_key_is_shown_as_proposing() {
    let app = oauth_app_over(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let issued = app
        .issue_key(
            &boot.admin_key.value,
            &IssueKeyRequest {
                connect_code: true,
                ..issue_req(
                    Role::Reviewer,
                    "crew/claude-mobile",
                    vec![grant(crew, Role::Reviewer)],
                )
            },
        )
        .await
        .expect("a reviewer connector key");
    let code = issued
        .connect_code
        .and_then(|c| c.code)
        .expect("a fresh answer carries the code");

    let view = entered(&app, &code_page(&app).await, &code).await;

    assert_eq!(view.role, Role::Reviewer);
    assert_eq!(view.proposes_in, [name("crew")]);
    assert!(view.writes_in.is_empty(), "{view:?}");
    assert!(view.reads_in.is_empty(), "{view:?}");
}

/// A workspace a grant's own deny or a global denial masks is named in no
/// verb sentence that grant or the denied grant would give, while every
/// grant is still listed (http-api.md
/// "The authorization page"; roles-and-keys.md denials; ADR-0031 d9
/// step 2).
#[tokio::test]
async fn a_denied_workspace_is_named_in_no_sentence() {
    let app = oauth_app_over(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let notes = workspace(&app, admin, "notes", crew).await;
    let archive = workspace(&app, admin, "archive", boot.root_workspace_id).await;
    let (issued, code) = connector_with_code(
        &app,
        admin,
        vec![
            GrantRequest {
                deny: vec![notes.into()],
                ..grant(crew, Role::Submitter)
            },
            grant(notes, Role::Reader),
            grant(archive, Role::Reader),
        ],
    )
    .await;
    app.deny_key(admin, issued.key_id.into(), archive.into())
        .await
        .expect("a global denial");

    let view = entered(&app, &code_page(&app).await, &code).await;

    let listed: Vec<Name> = view.grants.iter().map(|g| g.workspace.clone()).collect();
    assert_eq!(listed, [name("crew"), name("notes"), name("archive")]);
    assert_eq!(view.writes_in, [name("crew")], "crew's deny masks notes");
    assert_eq!(
        view.reads_in,
        [name("notes")],
        "the global denial masks archive"
    );
}

/// A code of one tenant shows that tenant's name and that key's grants and
/// nothing of another tenant's, and its row is written under the code's
/// tenant (ADR-0031 d8, d9 step 2, d10).
#[tokio::test]
async fn a_code_of_one_tenant_shows_only_that_tenants_name_and_grants() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (acme, acme_crew) = tenant(&app).await;
    connector_with_code(
        &app,
        &acme.admin_key.value,
        vec![grant(acme_crew, Role::Submitter)],
    )
    .await;
    let globex = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("globex"),
            admin_key_name: name("globex-admin"),
            admin_principal: "gina-admin".to_owned(),
        })
        .await
        .expect("a second tenant");
    let admin = &globex.admin_key.value;
    let lab = workspace(&app, admin, "lab", globex.root_workspace_id).await;
    let (issued, code) = connector_with_code(&app, admin, vec![grant(lab, Role::Reader)]).await;

    let view = entered(&app, &code_page(&app).await, &code).await;

    assert_eq!(view.tenant_name, name("globex"));
    let grants: Vec<(Uuid, Name)> = view
        .grants
        .iter()
        .map(|g| (g.workspace_id, g.workspace.clone()))
        .collect();
    assert_eq!(grants, [(lab, name("lab"))]);
    assert_eq!(view.reads_in, [name("lab")]);
    assert!(view.writes_in.is_empty(), "{view:?}");
    let row = store
        .authorization(&Sha256Hash::digest(view.handle.as_bytes()))
        .await
        .expect("read")
        .expect("the request's row");
    assert_eq!(row.code_tenant_id, globex.tenant_id);
    assert_eq!(row.key_id, issued.key_id);
}

// ---------------------------------------------------------------------------
// The token endpoint and dynamic registration (ADR-0031 d5, d10, d11, d12)
// ---------------------------------------------------------------------------

/// The fixture request's S256 verifier: `code_page`'s challenge is its
/// digest (RFC 7636 appendix B).
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// A writer connector key whose code was entered and connected on the page,
/// and the authorization code Connect answered (ADR-0031 d9 step 3).
async fn connected(app: &TestApp, admin: &str, crew: Uuid) -> (IssuedKey, String) {
    let (issued, code) = connector_with_code(app, admin, vec![grant(crew, Role::Submitter)]).await;
    (issued, connect_with(app, &code).await)
}

/// Enters `code` on a fresh page and confirms Connect: the authorization
/// code.
async fn connect_with(app: &TestApp, code: &str) -> String {
    let view = entered(app, &code_page(app).await, code).await;
    match app
        .confirm(&view.handle, ConfirmAction::Connect)
        .await
        .expect("Connect")
    {
        ConfirmOutcome::Connected { code, .. } => code,
        other => panic!("Connect answers an authorization code: {other:?}"),
    }
}

/// The fixture client's exchange of `code` with its verifier.
fn exchange_form(code: &str) -> ExchangeForm {
    ExchangeForm {
        code: code.to_owned(),
        client_id: DOC_URL.to_owned(),
        redirect_uri: Some(CLAUDE_CALLBACK.to_owned()),
        code_verifier: VERIFIER.to_owned(),
        resource: Some(format!("{ISSUER}/mcp")),
        client_authentication: None,
    }
}

/// The fixture client's refresh with `token`.
fn refresh_form(token: &Token) -> RefreshForm {
    RefreshForm {
        refresh_token: token.as_str().to_owned(),
        client_id: DOC_URL.to_owned(),
        resource: None,
        client_authentication: None,
    }
}

fn code_invalid(err: &AppError) -> Option<AuthorizationCodeInvalid> {
    match err {
        AppError::OAuth(Refusal::AuthorizationCodeInvalid(reason)) => Some(*reason),
        _ => None,
    }
}

fn refresh_invalid(err: &AppError) -> Option<RefreshInvalid> {
    match err {
        AppError::OAuth(Refusal::RefreshInvalid(reason)) => Some(*reason),
        _ => None,
    }
}

/// The key's one connection in any state.
async fn only_connection(store: &MemStore, tenant: Uuid, key_id: Uuid) -> ConnectionRecord {
    let connections = store.connections(tenant, key_id).await.expect("read");
    assert_eq!(connections.len(), 1, "{connections:?}");
    connections.into_iter().next().expect("one connection")
}

/// The first exchange redeems the code, opens the connection and answers a
/// Bearer pair whose access token lives an hour; `connection.opened`
/// names the connector key on its envelope and the client, its kind and
/// digest, the redirect URI and the resource in its payload (event-catalog.md
/// `connection.opened`; ADR-0031 d10, d12).
#[tokio::test]
async fn the_first_exchange_opens_the_connection_and_journals_connection_opened_with_the_client_and_resource()
 {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;

    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    assert!(tokens.access_token.as_str().starts_with("oml_at_"));
    assert!(tokens.refresh_token.as_str().starts_with("oml_rt_"));
    assert_eq!(tokens.expires_in, 3_600);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Open);
    let events = journal(&store, boot.tenant_id).await;
    let opened = &events.last().expect("an event").envelope;
    assert_eq!(opened.event_type, event_types::CONNECTION_OPENED);
    assert_eq!(opened.api_key_id, Some(issued.key_id));
    assert_eq!(opened.principal, "crew/claude-mobile");
    assert_eq!(connection.opened_seq, Some(opened.seq));
    assert_eq!(
        opened.payload,
        json!({
            "connection_id": connection.connection_id.to_string(),
            "key_id": issued.key_id.to_string(),
            "code_id": connection.code_id.to_string(),
            "client_id": DOC_URL,
            "client_kind": "cimd",
            "client_metadata_digest": connection.client_metadata_digest.to_prefixed(),
            "redirect_uri": CLAUDE_CALLBACK,
            "resource": format!("{ISSUER}/mcp"),
            "replaces_connection_id": Value::Null,
        })
    );
}

/// A key holds at most one open connection: a newer code's exchange names
/// the open one in `replaces_connection_id`, and that one is revoked
/// `replaced` at the newer `connection.opened`'s seq, with no event of its
/// own (roles-and-keys.md connections; ADR-0031 d7, d12).
#[tokio::test]
async fn opening_a_second_connection_for_a_key_revokes_the_first_as_replaced() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (issued, code) = connected(&app, admin, crew).await;
    app.exchange(exchange_form(&code)).await.expect("first");
    let first = only_connection(&store, boot.tenant_id, issued.key_id).await;
    let newer = app
        .mint_connect_code(admin, Reference::Id(issued.key_id))
        .await
        .expect("a newer code")
        .code
        .expect("shown once");

    let second_code = connect_with(&app, &newer).await;
    app.exchange(exchange_form(&second_code))
        .await
        .expect("second");

    let events = journal(&store, boot.tenant_id).await;
    let opened = &events.last().expect("an event").envelope;
    assert_eq!(opened.event_type, event_types::CONNECTION_OPENED);
    assert_eq!(
        opened.payload["replaces_connection_id"],
        json!(first.connection_id.to_string())
    );
    let connections = store
        .connections(boot.tenant_id, issued.key_id)
        .await
        .expect("read");
    let states: Vec<_> = connections
        .iter()
        .map(|c| (c.state, c.revoked_seq))
        .collect();
    assert_eq!(
        states,
        [
            (
                ConnectionState::Revoked(RevokedCause::Replaced),
                Some(opened.seq)
            ),
            (ConnectionState::Open, None),
        ]
    );
}

/// A redeemed code presented again by the connection's client with the
/// verifier is reuse: `invalid_grant`, and `connection.revoked` with the
/// cause `code_reuse`, `revoked_by_key_id` null and the connector key on
/// the envelope, after which the connection's access token resolves to
/// nothing (roles-and-keys.md connections; event-catalog.md
/// `connection.revoked`; ADR-0031 d10, d12).
#[tokio::test]
async fn a_code_redeemed_twice_by_its_verifiers_holder_revokes_the_connection() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("first");

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::Reused),
        "{err:?}"
    );
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(
        connection.state,
        ConnectionState::Revoked(RevokedCause::CodeReuse)
    );
    let events = journal(&store, boot.tenant_id).await;
    let revoked = &events.last().expect("an event").envelope;
    assert_eq!(revoked.event_type, event_types::CONNECTION_REVOKED);
    assert_eq!(revoked.api_key_id, Some(issued.key_id));
    assert_eq!(
        revoked.payload,
        json!({
            "connection_id": connection.connection_id.to_string(),
            "key_id": issued.key_id.to_string(),
            "revoked_by_key_id": Value::Null,
            "cause": "code_reuse",
            "reason_digest": Value::Null,
        })
    );
    let resolved = app.resolve_access_token(tokens.access_token.as_str()).await;
    assert!(
        matches!(resolved, Err(AppError::Unauthorized)),
        "{resolved:?}"
    );
}

/// A redeemed code presented without the verifier, or by another client,
/// is `invalid_grant` and revokes nothing: only the verifier's holder can
/// have redeemed first (roles-and-keys.md connections; ADR-0031 d10).
#[tokio::test]
async fn a_redeemed_code_presented_without_the_verifier_revokes_nothing() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    app.exchange(exchange_form(&code)).await.expect("first");
    let before = journal(&store, boot.tenant_id).await.len();

    let wrong_verifier = app
        .exchange(ExchangeForm {
            code_verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl".to_owned(),
            ..exchange_form(&code)
        })
        .await
        .unwrap_err();
    let other_client = app
        .exchange(ExchangeForm {
            client_id: "https://other.example.com/client.json".to_owned(),
            ..exchange_form(&code)
        })
        .await
        .unwrap_err();

    for err in [&wrong_verifier, &other_client] {
        assert_eq!(
            code_invalid(err),
            Some(AuthorizationCodeInvalid::Redeemed),
            "{err:?}"
        );
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Open);
}

/// A failed exchange consumes nothing: after a wrong verifier, a wrong
/// client and a wrong `redirect_uri`, the right presentation still opens
/// the connection (roles-and-keys.md connections; ADR-0031 d10).
#[tokio::test]
async fn a_wrong_verifier_does_not_consume_the_code() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let failures = [
        (
            ExchangeForm {
                code_verifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl".to_owned(),
                ..exchange_form(&code)
            },
            AuthorizationCodeInvalid::VerifierMismatch,
        ),
        (
            ExchangeForm {
                client_id: "https://other.example.com/client.json".to_owned(),
                ..exchange_form(&code)
            },
            AuthorizationCodeInvalid::ClientMismatch,
        ),
        (
            ExchangeForm {
                redirect_uri: None,
                ..exchange_form(&code)
            },
            AuthorizationCodeInvalid::RedirectMismatch,
        ),
    ];

    for (form, reason) in failures {
        let err = app.exchange(form).await.unwrap_err();
        assert_eq!(code_invalid(&err), Some(reason), "{err:?}");
    }
    let before = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(before.state, ConnectionState::Authorized);
    assert_eq!(before.auth_code_redeemed_at, None);
    app.exchange(exchange_form(&code))
        .await
        .expect("the code is still redeemable");
    let after = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(after.state, ConnectionState::Open);
}

/// A refresh answers a new pair and marks the presented token rotated; the
/// rotated token presented again is `invalid_grant` and revokes the
/// connection with `refresh_reuse` in a `connection.revoked` of its own,
/// after which the newer refresh token refreshes nothing (roles-and-keys.md
/// connections; ADR-0031 d10, d11, d12).
#[tokio::test]
async fn a_refresh_rotates_and_the_old_refresh_token_presented_again_revokes_the_connection() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let first = app.exchange(exchange_form(&code)).await.expect("exchange");

    let second = app
        .refresh(refresh_form(&first.refresh_token))
        .await
        .expect("a refresh rotates");
    assert_ne!(second.refresh_token, first.refresh_token);
    assert_ne!(second.access_token, first.access_token);
    let err = app
        .refresh(refresh_form(&first.refresh_token))
        .await
        .unwrap_err();

    assert_eq!(
        refresh_invalid(&err),
        Some(RefreshInvalid::Reused),
        "{err:?}"
    );
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(
        connection.state,
        ConnectionState::Revoked(RevokedCause::RefreshReuse)
    );
    let events = journal(&store, boot.tenant_id).await;
    let revoked = &events.last().expect("an event").envelope;
    assert_eq!(revoked.event_type, event_types::CONNECTION_REVOKED);
    assert_eq!(revoked.api_key_id, Some(issued.key_id));
    assert_eq!(revoked.payload["cause"], json!("refresh_reuse"));
    assert_eq!(revoked.payload["revoked_by_key_id"], Value::Null);
    assert_eq!(connection.revoked_seq, Some(revoked.seq));
    let after = app
        .refresh(refresh_form(&second.refresh_token))
        .await
        .unwrap_err();
    assert_eq!(
        refresh_invalid(&after),
        Some(RefreshInvalid::ConnectionNotOpen),
        "{after:?}"
    );
}

/// A refresh token presented with another `client_id` is `invalid_grant`
/// and rotates nothing, so its own client still refreshes with it
/// (http-api.md `POST /oauth/token`; ADR-0031 d5, d10).
#[tokio::test]
async fn a_refresh_token_of_another_client_is_invalid_grant() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    let err = app
        .refresh(RefreshForm {
            client_id: "https://other.example.com/client.json".to_owned(),
            ..refresh_form(&tokens.refresh_token)
        })
        .await
        .unwrap_err();

    assert_eq!(
        refresh_invalid(&err),
        Some(RefreshInvalid::ClientMismatch),
        "{err:?}"
    );
    app.refresh(refresh_form(&tokens.refresh_token))
        .await
        .expect("its own client still refreshes");
}

/// A connection is bound to `<issuer>/mcp` at Connect: under another
/// `oauth.issuer` its refresh is `invalid_grant` and rotates nothing, so
/// with the origin set back the same token refreshes (roles-and-keys.md
/// connections, live; ADR-0031 d1, d10).
#[tokio::test]
async fn a_refresh_after_the_issuer_changed_is_invalid_grant_and_rotates_nothing() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");
    let moved = app_over(store.clone())
        .with_oauth_issuer(Issuer::parse("https://memory.example.org").expect("an origin"));

    let err = moved
        .refresh(refresh_form(&tokens.refresh_token))
        .await
        .unwrap_err();

    assert_eq!(
        refresh_invalid(&err),
        Some(RefreshInvalid::ResourceNotCurrent),
        "{err:?}"
    );
    app.refresh(refresh_form(&tokens.refresh_token))
        .await
        .expect("nothing rotated");
}

/// A rotation journals nothing: it is no actor's act on the connection
/// (event-catalog.md `connection.*`; ADR-0031 d12).
#[tokio::test]
async fn a_refresh_is_not_journalled() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");
    let before = hashes(&journal(&store, boot.tenant_id).await);

    app.refresh(refresh_form(&tokens.refresh_token))
        .await
        .expect("refresh");

    assert_eq!(hashes(&journal(&store, boot.tenant_id).await), before);
}

/// An access token of an open connection, on the current resource, of a
/// live key resolves to the caller that key's own authentication builds:
/// the key's row and its grants and denials, read on the request
/// (roles-and-keys.md connections; ADR-0031 d11).
#[tokio::test]
async fn an_access_token_resolves_to_exactly_its_keys_caller() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    let caller = app
        .resolve_access_token(tokens.access_token.as_str())
        .await
        .expect("an open connection's access token resolves");

    let key = store
        .key(boot.tenant_id, issued.key_id)
        .await
        .expect("read")
        .expect("the connector key");
    assert_eq!(caller.key(), &key);
    let access = store
        .key_access(boot.tenant_id, issued.key_id)
        .await
        .expect("read")
        .expect("its access");
    let grants: Vec<_> = access.grants.iter().map(|g| g.grant.clone()).collect();
    assert_eq!(caller.grants(), grants.as_slice());
    assert!(caller.denials().is_empty());
    assert_eq!(caller.permission_epoch(), access.permission_epoch());
}

/// A refresh token's digest finds no access row, so it never authenticates
/// a request, nor does a key value (roles-and-keys.md connections;
/// ADR-0031 d11).
#[tokio::test]
async fn a_refresh_token_never_resolves_as_an_access_credential() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    for presented in [tokens.refresh_token.as_str(), boot.admin_key.value.as_str()] {
        let resolved = app.resolve_access_token(presented).await;
        assert!(
            matches!(resolved, Err(AppError::Unauthorized)),
            "{resolved:?}"
        );
    }
}

/// An app over `store` whose deployment sets `oauth.issuer`, and a handle
/// on its clock that moves its time forward.
fn oauth_app_with_clock(store: MemStore) -> (TestApp, FixedClock) {
    let clock = FixedClock::new();
    let app = App::new(
        store,
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"));
    (app, clock)
}

/// `key.revoked` of `key_id`, sealed onto `tenant`'s chain as a fixture.
async fn revoke_key(store: &MemStore, tenant: Uuid, key_id: Uuid) {
    seal_onto(
        store,
        tenant,
        event_types::KEY_REVOKED,
        "2026-10-29T12:01:00.000000Z",
        json!({ "key_id": key_id.to_string() }),
        MetadataFold::KeyRevoked { key_id },
    )
    .await;
}

/// Whether `token` resolves to no caller.
async fn unauthorized(app: &TestApp, token: &Token) -> bool {
    matches!(
        app.resolve_access_token(token.as_str()).await,
        Err(AppError::Unauthorized)
    )
}

/// Each event's type, in chain order from `from`.
fn types_from(events: &[SignedEnvelope], from: usize) -> Vec<&str> {
    events[from..]
        .iter()
        .map(|e| e.envelope.event_type.as_str())
        .collect()
}

/// An access token lives its hour: the last microsecond of it resolves,
/// and the token presented at its expiry is refused (roles-and-keys.md
/// connections; ADR-0031 d11).
#[tokio::test]
async fn an_access_token_presented_after_its_hour_is_unauthorized() {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    clock.advance(tokens.expires_in - 1);
    app.resolve_access_token(tokens.access_token.as_str())
        .await
        .expect("within its hour the token resolves");
    clock.advance(1);

    assert!(unauthorized(&app, &tokens.access_token).await);
}

/// A connection's access token resolves to nothing once its key's
/// `key.revoked` commits, the connection's own state untouched
/// (roles-and-keys.md connections; ADR-0031 d11).
#[tokio::test]
async fn after_its_keys_key_revoked_a_connections_access_token_is_unauthorized() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");

    revoke_key(&store, boot.tenant_id, issued.key_id).await;

    assert!(unauthorized(&app, &tokens.access_token).await);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Open);
}

/// A connection is bound to `<issuer>/mcp` at Connect: under another
/// `oauth.issuer` its access token resolves to nothing, and with the
/// origin set back the same token resolves again (roles-and-keys.md
/// connections, live; ADR-0031 d1, d11).
#[tokio::test]
async fn an_access_token_under_a_moved_issuer_is_unauthorized_and_resolves_once_it_is_set_back() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");
    let moved = app_over(store.clone())
        .with_oauth_issuer(Issuer::parse("https://memory.example.org").expect("an origin"));

    assert!(unauthorized(&moved, &tokens.access_token).await);

    app.resolve_access_token(tokens.access_token.as_str())
        .await
        .expect("the origin set back resolves the token");
}

/// An admin's revocation of the connection ends its access token at once
/// (roles-and-keys.md connections; ADR-0031 d11).
#[tokio::test]
async fn after_an_admin_revokes_the_connection_its_access_token_is_unauthorized() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (issued, code) = connected(&app, admin, crew).await;
    let tokens = app.exchange(exchange_form(&code)).await.expect("exchange");
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;

    app.revoke_connection(admin, issued.key_id.into(), connection.connection_id, None)
        .await
        .expect("an admin revokes the open connection");

    assert!(unauthorized(&app, &tokens.access_token).await);
}

/// Two tenants' connections each resolve to their own tenant's connector
/// key, whatever tenant the token's digest is found under
/// (roles-and-keys.md connections; ADR-0031 d10, d11).
#[tokio::test]
async fn each_tenants_access_token_resolves_to_its_own_tenants_key() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (acme, acme_crew) = tenant(&app).await;
    let (acme_key, acme_code) = connected(&app, &acme.admin_key.value, acme_crew).await;
    let acme_tokens = app
        .exchange(exchange_form(&acme_code))
        .await
        .expect("acme's exchange");
    let globex = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("globex"),
            admin_key_name: name("globex-admin"),
            admin_principal: "gina-admin".to_owned(),
        })
        .await
        .expect("a second tenant");
    let lab = workspace(
        &app,
        &globex.admin_key.value,
        "lab",
        globex.root_workspace_id,
    )
    .await;
    let (globex_key, globex_code) = connected(&app, &globex.admin_key.value, lab).await;
    let globex_tokens = app
        .exchange(exchange_form(&globex_code))
        .await
        .expect("globex's exchange");

    for (tokens, tenant_id, key_id) in [
        (&acme_tokens, acme.tenant_id, acme_key.key_id),
        (&globex_tokens, globex.tenant_id, globex_key.key_id),
    ] {
        let caller = app
            .resolve_access_token(tokens.access_token.as_str())
            .await
            .expect("each token resolves");
        assert_eq!(
            (caller.key().tenant_id, caller.key().key_id),
            (tenant_id, key_id)
        );
    }
}

/// A key revoked after Connect ends its authorized connection at the
/// exchange: `invalid_grant` with the reason `key_ended`, no
/// `connection.opened`, and the code stays unredeemed (roles-and-keys.md
/// connections; ADR-0031 d10, d11).
#[tokio::test]
async fn a_code_whose_key_was_revoked_after_connect_is_key_ended_and_opens_nothing() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    revoke_key(&store, boot.tenant_id, issued.key_id).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::KeyEnded),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Authorized);
    assert_eq!(connection.auth_code_redeemed_at, None);
}

/// A newer connect code minted after Connect voids the earlier code, so
/// the earlier authorization code is `invalid_grant` with the reason
/// `code_voided` and opens nothing (roles-and-keys.md connections;
/// ADR-0031 d8, d10).
#[tokio::test]
async fn a_newer_code_minted_after_connect_makes_the_earlier_authorization_code_code_voided() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (issued, code) = connected(&app, admin, crew).await;
    app.mint_connect_code(admin, issued.key_id.into())
        .await
        .expect("a newer code");
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::CodeVoided),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Authorized);
    assert_eq!(connection.auth_code_redeemed_at, None);
}

/// An authorization code lives 60 seconds from Connect: presented at its
/// expiry it is `invalid_grant` with the reason `expired`, and it stays
/// unredeemed (roles-and-keys.md connections; ADR-0031 d9, d10).
#[tokio::test]
async fn an_authorization_code_presented_sixty_seconds_after_connect_is_expired_and_stays_unredeemed()
 {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    clock.advance(60);

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::Expired),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Authorized);
    assert_eq!(connection.auth_code_redeemed_at, None);
}

/// A `key.revoked` that commits after the exchange read the key live and
/// before its `connection.opened` is refused by the opening's fold under
/// the chain lock; the exchange judges the code once more on a fresh read
/// and answers `invalid_grant` with the reason `key_ended`, so the journal
/// gains the `key.revoked` alone (roles-and-keys.md connections; ADR-0031
/// d10, d11).
#[tokio::test]
async fn a_key_revoked_between_the_exchanges_read_and_its_commit_is_key_ended_and_opens_nothing() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let racing = store.clone();
    let tenant_id = boot.tenant_id;
    let key_id = issued.key_id;
    store.before_next_head_read(async move { revoke_key(&racing, tenant_id, key_id).await });

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::KeyEnded),
        "{err:?}"
    );
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(types_from(&events, before), [event_types::KEY_REVOKED]);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.state, ConnectionState::Authorized);
    assert_eq!(connection.auth_code_redeemed_at, None);
}

/// Two presentations of one code by its verifier's holder race: the one
/// whose `connection.opened` commits first opens the connection, and the
/// one the fold then refuses is judged by the reuse rule on its fresh
/// read, `invalid_grant` with the reason `reused`, revoking the
/// connection with `code_reuse` (roles-and-keys.md connections; ADR-0031
/// d10, d12).
#[tokio::test]
async fn an_exchange_that_loses_the_race_for_its_code_is_judged_reused_and_revokes_the_connection()
{
    let store = MemStore::new();
    let app = std::sync::Arc::new(oauth_app_over(store.clone()));
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let winner = std::sync::Arc::clone(&app);
    let form = exchange_form(&code);
    store.before_next_head_read(async move {
        winner.exchange(form).await.expect("the winning exchange");
    });

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::Reused),
        "{err:?}"
    );
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(
        types_from(&events, before),
        [
            event_types::CONNECTION_OPENED,
            event_types::CONNECTION_REVOKED
        ]
    );
    assert_eq!(
        events.last().expect("an event").envelope.payload["cause"],
        json!("code_reuse")
    );
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(
        connection.state,
        ConnectionState::Revoked(RevokedCause::CodeReuse)
    );
}

/// A code whose 60 seconds end after the exchange read it and before its
/// commit is refused by the fold at the commit's time, and the fresh read
/// answers `invalid_grant` with the reason `expired`, opening nothing
/// (roles-and-keys.md connections; ADR-0031 d10).
#[tokio::test]
async fn a_code_that_expires_between_the_exchanges_read_and_its_commit_is_expired() {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let later = clock.clone();
    store.before_next_head_read(async move { later.advance(60) });

    let err = app.exchange(exchange_form(&code)).await.unwrap_err();

    assert_eq!(
        code_invalid(&err),
        Some(AuthorizationCodeInvalid::Expired),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
    assert_eq!(connection.auth_code_redeemed_at, None);
}

/// Refuses the next `times` openings of `connection_id`, each armed at the
/// head read before its commit.
fn refuse_openings(store: &MemStore, connection_id: Uuid, times: u32) {
    if times == 0 {
        return;
    }
    let handle = store.clone();
    store.before_next_head_read(async move {
        handle.refuse_next_commit_of(
            event_types::CONNECTION_OPENED,
            StoreError::ConnectionNotOpenable { connection_id },
        );
        refuse_openings(&handle, connection_id, times - 1);
    });
}

/// An opening the fold refuses once is judged again on a fresh read and,
/// still redeemable, opens; one refused on that second try too answers
/// `invalid_grant` with the reason `unknown` and opens nothing
/// (roles-and-keys.md connections; ADR-0031 d10).
#[tokio::test]
async fn an_opening_refused_once_opens_on_its_fresh_read_and_one_refused_twice_is_unknown() {
    for (times, opens) in [(1, true), (2, false)] {
        let store = MemStore::new();
        let app = oauth_app_over(store.clone());
        let (boot, crew) = tenant(&app).await;
        let (issued, code) = connected(&app, &boot.admin_key.value, crew).await;
        let authorized = only_connection(&store, boot.tenant_id, issued.key_id).await;
        let before = journal(&store, boot.tenant_id).await.len();
        refuse_openings(&store, authorized.connection_id, times);

        let answer = app.exchange(exchange_form(&code)).await;

        let connection = only_connection(&store, boot.tenant_id, issued.key_id).await;
        let events = journal(&store, boot.tenant_id).await;
        if opens {
            answer.expect("the second try opens");
            assert_eq!(connection.state, ConnectionState::Open);
            assert_eq!(
                types_from(&events, before),
                [event_types::CONNECTION_OPENED]
            );
        } else {
            let err = answer.unwrap_err();
            assert_eq!(
                code_invalid(&err),
                Some(AuthorizationCodeInvalid::Unknown),
                "{err:?}"
            );
            assert_eq!(connection.state, ConnectionState::Authorized);
            assert_eq!(events.len(), before);
        }
    }
}

/// A token request that sends client authentication is
/// `oauth.client_invalid`, by the scheme it used, before any lookup
/// (http-api.md `POST /oauth/token`; ADR-0031 d5).
#[tokio::test]
async fn a_token_request_that_sends_client_authentication_is_client_invalid_with_its_scheme() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let (_, code) = connected(&app, &boot.admin_key.value, crew).await;

    let err = app
        .exchange(ExchangeForm {
            client_authentication: Some(ClientAuthentication::Header {
                scheme: "Basic".to_owned(),
            }),
            ..exchange_form(&code)
        })
        .await
        .unwrap_err();

    assert!(
        matches!(&err, AppError::ClientAuthentication { scheme: Some(s) } if s == "Basic"),
        "{err:?}"
    );
    app.exchange(exchange_form(&code))
        .await
        .expect("the refused request consumed nothing");
}

/// The page shows `client_name`, so a registration without it is
/// `request.validation`, carried as `invalid_client_metadata`, and writes
/// no client (http-api.md `POST /oauth/register`; ADR-0031 d5).
#[tokio::test]
async fn a_registration_without_client_name_is_invalid_client_metadata() {
    let app = oauth_app_over(MemStore::new());
    let body = format!(r#"{{"redirect_uris":["{CLAUDE_CALLBACK}"]}}"#);

    let err = app.register(body.as_bytes()).await.unwrap_err();

    assert!(
        matches!(
            err,
            AppError::OAuth(Refusal::RequestValidation(Validation::ClientNameMissing))
        ),
        "{err:?}"
    );
}

/// An absent `token_endpoint_auth_method` is registered and echoed as
/// `none`, under a server-minted `client_id` and with no secret, and the
/// registration's row is a `dcr` client (http-api.md `POST /oauth/register`;
/// ADR-0031 d5).
#[tokio::test]
async fn an_absent_auth_method_registers_as_none() {
    let store = MemStore::new();
    let app = oauth_app_over(store.clone());
    let body = format!(r#"{{"client_name":"Desk","redirect_uris":["{CLAUDE_CALLBACK}"]}}"#);

    let registered = app.register(body.as_bytes()).await.expect("registered");

    assert_eq!(registered.token_endpoint_auth_method, "none");
    assert_eq!(registered.client_name, "Desk");
    assert_eq!(registered.redirect_uris, [CLAUDE_CALLBACK]);
    let row = store
        .oauth_client(&registered.client_id)
        .await
        .expect("read")
        .expect("the registration's row");
    assert_eq!(row.kind, ClientKind::Dcr);
    assert_eq!(row.metadata_digest, Sha256Hash::digest(body.as_bytes()));
}

/// What a [`oml_app::ports::RequestObserver`] was told, in order.
#[derive(Default)]
struct Told(std::sync::Mutex<Vec<String>>);

impl oml_app::ports::RequestObserver for Told {
    fn credential(&self, key: Option<&KeyRecord>, connection: Option<Uuid>) {
        let told = match (key, connection) {
            (Some(key), None) => format!("key {}", key.key_id),
            (Some(key), Some(c)) => format!("key {} via {c}", key.key_id),
            (None, _) => "no key".to_owned(),
        };
        self.0.lock().expect("unpoisoned").push(told);
    }

    fn workspace(&self, workspace_id: Uuid) {
        self.0
            .lock()
            .expect("unpoisoned")
            .push(format!("workspace {workspace_id}"));
    }
}

/// The request line's identity fields come from the app: it tells its
/// observer the key a credential resolved to, or that it resolved to none,
/// and the workspace the verb targets, by id (ADR-0042 d2).
#[tokio::test]
async fn the_app_tells_its_observer_the_key_a_credential_named_and_the_workspace_a_submit_targets()
{
    let told = std::sync::Arc::new(Told::default());
    let app = app().with_observer(told.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "agent-a", crew).await;
    told.0.lock().expect("unpoisoned").clear();
    app.submit_memory(&writer.value, &submit_into("idem-told", "a fact", crew))
        .await
        .expect("submit");
    let refused = app
        .submit_memory("oml_sk_no-such-key", &submit_into("idem-x", "a fact", crew))
        .await;
    assert!(matches!(refused, Err(AppError::Unauthorized)));
    assert_eq!(
        *told.0.lock().expect("unpoisoned"),
        vec![
            format!("key {}", writer.key_id),
            format!("workspace {crew}"),
            "no key".to_owned(),
        ]
    );
}

// ---------------------------------------------------------------------------
// Key limits (ADR-0079): a key's expiry and its own request rate
// ---------------------------------------------------------------------------

use oml_app::types::{Bearer, KeyLimitsChange, KeyLimitsRefusal};

/// Ten minutes after the fixed clock's noon.
const KEY_EXPIRY: &str = "2026-10-29T12:10:00.000000Z";
/// Forty minutes after it.
const KEY_EXPIRY_LATER: &str = "2026-10-29T12:40:00.000000Z";

/// An issuance that sets the key's expiry, its rate or both.
fn limited_req(
    role: Role,
    principal: &str,
    grants: Vec<GrantRequest>,
    expiry: Option<&str>,
    requests_per_minute: Option<u32>,
) -> IssueKeyRequest {
    IssueKeyRequest {
        expiry: expiry.map(at),
        requests_per_minute,
        ..issue_req(role, principal, grants)
    }
}

/// A change that sets the expiry and leaves the rate.
fn expiry_change(expiry: Option<&str>) -> KeyLimitsChange {
    KeyLimitsChange {
        expiry: Some(expiry.map(at)),
        requests_per_minute: None,
    }
}

/// The refusal of a limits change, else `None`.
fn limits_refused(err: &AppError) -> Option<KeyLimitsRefusal> {
    match err {
        AppError::KeyLimits(refusal) => Some(*refusal),
        _ => None,
    }
}

/// A key issued with an expiry works until that instant. From it on its
/// value is refused as expired, naming the date, where a value no key has
/// is refused as unknown; the lapse journals nothing (ADR-0079 d1, d2).
#[tokio::test]
async fn a_key_authenticates_until_its_expiry_and_from_it_on_is_refused_as_expired_not_as_unknown()
{
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let key = app
        .issue_key(
            boot.admin_key.value.as_str(),
            &limited_req(
                Role::Submitter,
                "reviewer",
                vec![grant(crew, Role::Submitter)],
                Some(KEY_EXPIRY),
                None,
            ),
        )
        .await
        .expect("a key with an expiry");
    assert_eq!(key.expiry, Some(at(KEY_EXPIRY)));
    let tail = journal(&store, boot.tenant_id).await;
    let issued = &tail[usize::try_from(key.access.issued_seq - 1).expect("seq")].envelope;
    assert_eq!(issued.event_type, event_types::KEY_ISSUED);
    assert_eq!(issued.payload["expiry"], KEY_EXPIRY);

    app.caller(Bearer::Key(&key.value))
        .await
        .expect("before its expiry the key authenticates");
    clock.advance(599);
    app.caller(Bearer::Key(&key.value))
        .await
        .expect("a second before its expiry the key authenticates");
    clock.advance(1);

    let err = app.caller(Bearer::Key(&key.value)).await.unwrap_err();
    assert!(
        matches!(&err, AppError::KeyExpired { expiry } if *expiry == at(KEY_EXPIRY)),
        "{err:?}"
    );
    let unknown = app
        .caller(Bearer::Key("oml_no-such-key"))
        .await
        .unwrap_err();
    assert!(matches!(unknown, AppError::Unauthorized), "{unknown:?}");
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        tail.len(),
        "the lapse journals nothing"
    );
}

/// An expired key is history, not gone: its name still resolves, its row
/// reads back with its expiry and its grants, and it is not revoked
/// (ADR-0079 d3; ADR-0026 d10; R4).
#[tokio::test]
async fn an_expired_key_is_kept_and_reads_back_as_expired_with_its_grants() {
    let (app, clock) = oauth_app_with_clock(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let key = app
        .issue_key(
            admin,
            &limited_req(
                Role::Reader,
                "reviewer",
                vec![grant(crew, Role::Reader)],
                Some(KEY_EXPIRY),
                Some(30),
            ),
        )
        .await
        .expect("a key with an expiry");
    let before = app
        .key(admin, Reference::Name(key.name.clone()))
        .await
        .expect("the key reads");
    assert!(!app.key_expired(&before.key));
    clock.advance(600);

    let after = app
        .key(admin, Reference::Name(key.name.clone()))
        .await
        .expect("an expired key's name still resolves");
    assert_eq!(after.key.key_id, key.key_id);
    assert_eq!(after.key.expiry, Some(at(KEY_EXPIRY)));
    assert_eq!(after.key.requests_per_minute, Some(30));
    assert!(app.key_expired(&after.key));
    assert_eq!(after.key.revoked_at, None, "expired is not revoked");
    assert_eq!(after.access.grants, before.access.grants);
}

/// An expiry that is not later than now, and a rate outside 1 to 1,000,000,
/// are refused by the field they name before anything is journalled
/// (ADR-0079 d1, d4).
#[tokio::test]
async fn an_issuance_with_a_past_expiry_or_a_rate_out_of_bound_is_refused_and_journals_nothing() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let head = journal(&store, boot.tenant_id).await.len();
    for (expiry, rate, refusal) in [
        (
            Some("2026-10-29T11:59:59.000000Z"),
            None,
            KeyLimitsRefusal::ExpiryNotLater,
        ),
        (None, Some(0), KeyLimitsRefusal::RateOutOfRange),
        (None, Some(1_000_001), KeyLimitsRefusal::RateOutOfRange),
    ] {
        let err = app
            .issue_key(
                boot.admin_key.value.as_str(),
                &limited_req(
                    Role::Reader,
                    "reviewer",
                    vec![grant(crew, Role::Reader)],
                    expiry,
                    rate,
                ),
            )
            .await
            .unwrap_err();
        assert_eq!(limits_refused(&err), Some(refusal), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A key held to two requests a minute makes two, is refused the third as
/// `limit.rate` with the seconds left in the minute, and is admitted again
/// in the next minute; a key with no rate of its own is not counted
/// (ADR-0079 d4).
#[tokio::test]
async fn a_key_held_to_a_rate_is_refused_past_it_and_admitted_again_the_next_minute() {
    let (app, clock) = oauth_app_with_clock(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let key = app
        .issue_key(
            admin,
            &limited_req(
                Role::Reader,
                "reviewer",
                vec![grant(crew, Role::Reader)],
                None,
                Some(2),
            ),
        )
        .await
        .expect("a key with a rate");
    assert_eq!(key.requests_per_minute, Some(2));
    clock.advance(10);

    for request in 1..=2 {
        app.caller(Bearer::Key(&key.value))
            .await
            .unwrap_or_else(|e| panic!("request {request} is within the rate: {e:?}"));
    }
    for _ in 0..2 {
        let err = app.caller(Bearer::Key(&key.value)).await.unwrap_err();
        let AppError::KeyRateLimited {
            limit,
            retry_after_secs,
        } = err
        else {
            panic!("the request past the rate is limit.rate: {err:?}");
        };
        assert_eq!(limit, 2);
        assert_eq!(retry_after_secs, 50, "the seconds left in the minute");
    }
    for _ in 0..5 {
        app.caller(Bearer::Key(admin))
            .await
            .expect("a key with no rate of its own is not limited");
    }
    clock.advance(50);
    app.caller(Bearer::Key(&key.value))
        .await
        .expect("the next minute admits the key again");
}

/// The limit a refused request names, else `None`.
fn rate_refused<T>(result: Result<T, AppError>) -> Option<u64> {
    match result {
        Err(AppError::KeyRateLimited { limit, .. }) => Some(limit),
        _ => None,
    }
}

/// A key of an account under a quota is held to both rates, and the lower
/// refuses first: with the key's own rate under the account's the refusal
/// names the key's limit, and with the account's under the key's it names
/// the account's. A request the account's rate refuses has already been
/// counted against the key's own, so the key's rate is then reached by
/// refused requests (ADR-0079 d4; ADR-0068 d5).
#[tokio::test]
async fn a_key_of_an_account_under_a_quota_is_held_to_both_rates_and_the_lower_refuses_first() {
    // (the account's rate, the key's own, the limit each request past the
    // second is refused by)
    for (account, own, refused_by) in [(5, 2, [2, 2, 2, 2]), (2, 5, [2, 2, 2, 5])] {
        let probe = oauth_app_over(MemStore::new());
        let boot = bootstrap(&probe).await;
        let quotas = oml_app::domain::signup::Quotas {
            requests_per_minute: account,
            ..oml_app::domain::signup::Quotas::default()
        };
        let app = metered(probe, boot.tenant_id, quotas);
        let key = app
            .issue_key(
                boot.admin_key.value.as_str(),
                &IssueKeyRequest {
                    user: Some(name("ada")),
                    requests_per_minute: Some(own),
                    ..issue_req(
                        Role::Submitter,
                        "ada-agent",
                        vec![GrantRequest {
                            node: by_name("ada"),
                            role: Role::Submitter,
                            deny: Vec::new(),
                            covers: Covers::Subtree,
                            create: false,
                        }],
                    )
                },
            )
            .await
            .expect("a key of ada's with a rate of its own");

        for request in 1..=2 {
            app.caller(Bearer::Key(&key.value))
                .await
                .unwrap_or_else(|e| {
                    panic!("account {account}, key {own}: request {request} is within both: {e:?}")
                });
        }
        let mut limits = Vec::new();
        for _ in 0..4 {
            limits.push(rate_refused(app.caller(Bearer::Key(&key.value)).await));
        }
        assert_eq!(
            limits,
            refused_by.map(Some),
            "account {account}, key {own}: the lower rate refuses first"
        );
    }
}

/// A change of a key's rate holds from the key's next request, inside the
/// minute it is made in: a key refused at two requests a minute is admitted
/// once an admin raises its rate, on the count the minute already holds,
/// and is refused again as soon as the rate is set under that count
/// (ADR-0079 d5).
#[tokio::test]
async fn a_change_of_a_keys_rate_holds_from_the_keys_next_request() {
    let (app, clock) = oauth_app_with_clock(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let key = app
        .issue_key(
            admin,
            &limited_req(
                Role::Reader,
                "reviewer",
                vec![grant(crew, Role::Reader)],
                None,
                Some(2),
            ),
        )
        .await
        .expect("a key with a rate");
    let rate = |requests_per_minute: Option<u32>| KeyLimitsChange {
        expiry: None,
        requests_per_minute: Some(requests_per_minute),
    };
    clock.advance(10);
    for _ in 0..2 {
        app.caller(Bearer::Key(&key.value))
            .await
            .expect("within the rate");
    }
    assert_eq!(
        rate_refused(app.caller(Bearer::Key(&key.value)).await),
        Some(2)
    );

    app.set_key_limits(admin, Reference::Id(key.key_id), rate(Some(4)))
        .await
        .expect("the admin raises the rate");
    for request in 3..=4 {
        app.caller(Bearer::Key(&key.value))
            .await
            .unwrap_or_else(|e| {
                panic!("request {request} of the same minute is within the new rate: {e:?}")
            });
    }
    assert_eq!(
        rate_refused(app.caller(Bearer::Key(&key.value)).await),
        Some(4)
    );

    app.set_key_limits(admin, Reference::Id(key.key_id), rate(None))
        .await
        .expect("the admin clears the rate");
    for _ in 0..6 {
        app.caller(Bearer::Key(&key.value))
            .await
            .expect("a key with no rate of its own is not limited");
    }
    app.set_key_limits(admin, Reference::Id(key.key_id), rate(Some(1)))
        .await
        .expect("the admin sets a lower rate");
    assert_eq!(
        rate_refused(app.caller(Bearer::Key(&key.value)).await),
        Some(1),
        "the count of this minute is already past the new rate"
    );
}

/// An admin key moves another key's expiry later, and the expired key
/// authenticates again; `key.limits_set` journals both limits as they stand
/// after the change, a member not named keeps its value, and `null` clears
/// one (ADR-0079 d5).
#[tokio::test]
async fn an_admin_key_moves_an_expired_keys_date_later_and_the_key_authenticates_again() {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let key = app
        .issue_key(
            admin,
            &limited_req(
                Role::Reader,
                "reviewer",
                vec![grant(crew, Role::Reader)],
                Some(KEY_EXPIRY),
                Some(30),
            ),
        )
        .await
        .expect("a key with both limits");
    clock.advance(600);
    let err = app.caller(Bearer::Key(&key.value)).await.unwrap_err();
    assert!(matches!(err, AppError::KeyExpired { .. }), "{err:?}");

    let moved = app
        .set_key_limits(
            admin,
            Reference::Name(key.name.clone()),
            expiry_change(Some(KEY_EXPIRY_LATER)),
        )
        .await
        .expect("the admin moves the date");
    assert_eq!(moved.expiry, Some(at(KEY_EXPIRY_LATER)));
    assert_eq!(moved.requests_per_minute, Some(30), "the rate is kept");
    let tail = journal(&store, boot.tenant_id).await;
    let set = &tail.last().expect("an event").envelope;
    assert_eq!(set.event_type, event_types::KEY_LIMITS_SET);
    assert_eq!(set.api_key_id, Some(boot.admin_key.key_id));
    assert_eq!(
        set.payload,
        json!({
            "act_id": set.payload["act_id"].clone(),
            "key_id": key.key_id.to_string(),
            "set_by_key_id": boot.admin_key.key_id.to_string(),
            "expiry": KEY_EXPIRY_LATER,
            "requests_per_minute": 30,
        })
    );
    app.caller(Bearer::Key(&key.value))
        .await
        .expect("the key authenticates again");

    let cleared = app
        .set_key_limits(
            admin,
            Reference::Id(key.key_id),
            KeyLimitsChange {
                expiry: Some(None),
                requests_per_minute: Some(None),
            },
        )
        .await
        .expect("the admin clears both");
    assert_eq!((cleared.expiry, cleared.requests_per_minute), (None, None));
    let stored = app
        .key(admin, Reference::Id(key.key_id))
        .await
        .expect("the key reads");
    assert_eq!(
        (stored.key.expiry, stored.key.requests_per_minute),
        (None, None)
    );
}

/// R1 for a key's limits: a reader, a writer and a reviewer key cannot set
/// any key's limits, their own included. An admin key an agent holds is
/// issued with neither limit, cannot set its own, and is given none by
/// another admin key. Each refusal journals nothing and leaves the limits
/// as they were (ADR-0079 d1, d5).
#[tokio::test]
async fn no_key_extends_its_own_expiry_or_raises_its_own_rate() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let wider = KeyLimitsChange {
        expiry: Some(Some(at(KEY_EXPIRY_LATER))),
        requests_per_minute: Some(Some(1_000)),
    };
    let mut agents = Vec::new();
    for role in [Role::Reader, Role::Submitter, Role::Reviewer] {
        agents.push(
            app.issue_key(
                admin,
                &limited_req(
                    role,
                    role.as_str(),
                    vec![grant(crew, role)],
                    Some(KEY_EXPIRY),
                    Some(30),
                ),
            )
            .await
            .expect("an agent key with both limits"),
        );
    }
    let before_admin = journal(&store, boot.tenant_id).await.len();
    for (expiry, rate, refusal) in [
        (Some(KEY_EXPIRY), Some(30), KeyLimitsRefusal::AdminKeyExpiry),
        (Some(KEY_EXPIRY), None, KeyLimitsRefusal::AdminKeyExpiry),
        (None, Some(30), KeyLimitsRefusal::AdminKeyRate),
    ] {
        let err = app
            .issue_key(
                admin,
                &limited_req(Role::Admin, "agent-admin", Vec::new(), expiry, rate),
            )
            .await
            .expect_err("an admin key an agent holds carries no limit");
        assert_eq!(limits_refused(&err), Some(refusal), "{err:?}");
    }
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        before_admin,
        "a refused issuance journals nothing"
    );
    let agent_admin = linked_admin_key(&app, admin, "agent-admin").await;
    let head = journal(&store, boot.tenant_id).await.len();

    for agent in &agents {
        for target in [&agent.key_id, &agents[0].key_id, &boot.admin_key.key_id] {
            let err = app
                .set_key_limits(agent.value.as_str(), Reference::Id(*target), wider.clone())
                .await
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    AppError::VerbCeiling {
                        verb: "set_key_limits",
                        ..
                    }
                ),
                "{:?} on {target}: {err:?}",
                agent.role
            );
        }
    }
    for (value, target, refusal) in [
        (
            agent_admin.value.as_str(),
            agent_admin.key_id,
            KeyLimitsRefusal::OwnKey,
        ),
        (admin, boot.admin_key.key_id, KeyLimitsRefusal::OwnKey),
        (admin, agent_admin.key_id, KeyLimitsRefusal::AdminKey),
        (
            agent_admin.value.as_str(),
            boot.admin_key.key_id,
            KeyLimitsRefusal::AdminKey,
        ),
    ] {
        let err = app
            .set_key_limits(value, Reference::Id(target), wider.clone())
            .await
            .unwrap_err();
        assert_eq!(limits_refused(&err), Some(refusal), "{err:?}");
    }

    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    for key in &agents {
        let stored = app
            .key(admin, Reference::Id(key.key_id))
            .await
            .expect("the key reads");
        assert_eq!(stored.key.expiry, Some(at(KEY_EXPIRY)));
        assert_eq!(stored.key.requests_per_minute, Some(30));
    }
    for key_id in [agent_admin.key_id, boot.admin_key.key_id] {
        let stored = app
            .key(admin, Reference::Id(key_id))
            .await
            .expect("the key reads");
        assert_eq!(
            (stored.key.expiry, stored.key.requests_per_minute),
            (None, None)
        );
    }
}

/// No admin key carries a limit, so neither of two holes can open. A
/// limited admin key cannot shed its limits through a second admin key it
/// issues, because it is never limited: its issuance with an expiry or a
/// rate is refused. And no admin key ends another by setting a near expiry
/// on it: the change is refused as `admin_key`, clearing included, and the
/// target still authenticates past the date that was asked. Nothing is
/// journalled by any refusal (ADR-0079 d1, d5; R1).
#[tokio::test]
async fn an_admin_key_is_issued_with_no_limit_and_given_none_by_another_admin_key() {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, _crew) = tenant(&app).await;
    let first = boot.admin_key.value.as_str();
    let head = journal(&store, boot.tenant_id).await.len();

    // The first hole began with an admin key that carries limits.
    let err = app
        .issue_key(
            first,
            &limited_req(
                Role::Admin,
                "limited-admin",
                Vec::new(),
                Some(KEY_EXPIRY),
                Some(30),
            ),
        )
        .await
        .expect_err("an admin key is issued with no limit");
    assert_eq!(
        limits_refused(&err),
        Some(KeyLimitsRefusal::AdminKeyExpiry),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    let second = linked_admin_key(&app, first, "second-admin").await;
    let head = journal(&store, boot.tenant_id).await.len();
    // Its second call, the clear, names an admin key and is refused.
    for change in [
        KeyLimitsChange {
            expiry: Some(None),
            requests_per_minute: Some(None),
        },
        // The second hole: a near expiry set on another admin key.
        expiry_change(Some(KEY_EXPIRY)),
        KeyLimitsChange {
            expiry: None,
            requests_per_minute: Some(Some(1)),
        },
    ] {
        let err = app
            .set_key_limits(
                second.value.as_str(),
                Reference::Id(boot.admin_key.key_id),
                change,
            )
            .await
            .expect_err("no admin key is given a limit");
        assert_eq!(
            limits_refused(&err),
            Some(KeyLimitsRefusal::AdminKey),
            "{err:?}"
        );
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    clock.advance(660);
    for _ in 0..3 {
        app.caller(Bearer::Key(first))
            .await
            .expect("the first admin key still authenticates, past that date and that rate");
    }
}

/// A limits change names a live bearer or connector key of the tenant and
/// at least one limit: a session key, a revoked key, a key the tenant does
/// not hold, an empty change and a date that is not later than now are each
/// refused by name and journal nothing (ADR-0079 d5).
#[tokio::test]
async fn a_limits_change_on_a_session_key_a_revoked_key_or_no_key_is_refused_by_name() {
    use oml_app::domain::web::Email;
    use oml_app::types::WebEmailRequest;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (entry, _) = app
        .allow_web_email(
            admin,
            &WebEmailRequest {
                email: Email::parse("alice@example.com").expect("an email"),
                user: name("alice"),
                admin: false,
            },
        )
        .await
        .expect("the entry is added");
    app.web_ensure_keys(&entry).await.expect("the session keys");
    let revoked = issue(&app, admin, Role::Reader, "gone", crew).await;
    revoke_key(&store, boot.tenant_id, revoked.key_id).await;
    let live = issue(&app, admin, Role::Reader, "live", crew).await;
    let head = journal(&store, boot.tenant_id).await.len();

    for (target, change, refusal) in [
        (
            by_name("alice-web"),
            expiry_change(Some(KEY_EXPIRY)),
            KeyLimitsRefusal::SessionKey,
        ),
        (
            Reference::Id(revoked.key_id),
            expiry_change(Some(KEY_EXPIRY)),
            KeyLimitsRefusal::Revoked,
        ),
        (
            Reference::Id(live.key_id),
            KeyLimitsChange::default(),
            KeyLimitsRefusal::Empty,
        ),
        (
            Reference::Id(live.key_id),
            expiry_change(Some("2026-10-29T11:00:00.000000Z")),
            KeyLimitsRefusal::ExpiryNotLater,
        ),
        (
            Reference::Id(live.key_id),
            KeyLimitsChange {
                expiry: None,
                requests_per_minute: Some(Some(0)),
            },
            KeyLimitsRefusal::RateOutOfRange,
        ),
    ] {
        let err = app.set_key_limits(admin, target, change).await.unwrap_err();
        assert_eq!(limits_refused(&err), Some(refusal), "{err:?}");
    }
    let absent = app
        .set_key_limits(
            admin,
            Reference::Id(Uuid::from_u128(0xDEAD)),
            expiry_change(Some(KEY_EXPIRY)),
        )
        .await
        .unwrap_err();
    assert!(matches!(absent, AppError::NotFound), "{absent:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A connector key cut off by a denial on `universe` and not expired is
/// refused a connect code by name, as an expired one is: the connection it
/// would open reads and writes nothing (#353).
#[tokio::test]
async fn a_cut_off_unexpired_connector_key_is_refused_a_connect_code() {
    let store = MemStore::new();
    let (app, _clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let issued = app
        .issue_key(
            admin,
            &connector_req("crew/claude-cut", vec![grant(crew, Role::Submitter)]),
        )
        .await
        .expect("a connector key");
    app.deny_key(
        admin,
        Reference::Id(issued.key_id),
        Reference::Id(boot.root_workspace_id),
    )
    .await
    .expect("cut off on universe");
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .mint_connect_code(admin, Reference::Id(issued.key_id))
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::CutOff),
        "{err:?}"
    );
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        head,
        "a refusal journals nothing"
    );
}

/// A connection is exactly its key: from the connector key's expiry on its
/// access token is told the key expired, its refresh is `invalid_grant`
/// and rotates nothing, and no connect code is minted for it; once an
/// admin moves the date the same token works again (ADR-0079 d2, d5;
/// ADR-0031 d11).
#[tokio::test]
async fn an_expired_connector_keys_token_refresh_and_new_code_are_refused_until_its_date_is_moved()
{
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let issued = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                expiry: Some(at(KEY_EXPIRY)),
                ..connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)])
            },
        )
        .await
        .expect("a connector key with an expiry");
    let code = issued
        .connect_code
        .as_ref()
        .and_then(|c| c.code.clone())
        .expect("a fresh answer carries the code");
    let tokens = app
        .exchange(exchange_form(&connect_with(&app, &code).await))
        .await
        .expect("the exchange");
    app.resolve_access_token(tokens.access_token.as_str())
        .await
        .expect("before the expiry the token is the key");
    clock.advance(600);

    let err = app
        .resolve_access_token(tokens.access_token.as_str())
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::KeyExpired { expiry } if *expiry == at(KEY_EXPIRY)),
        "{err:?}"
    );
    let err = app
        .refresh(refresh_form(&tokens.refresh_token))
        .await
        .unwrap_err();
    assert_eq!(
        refresh_invalid(&err),
        Some(RefreshInvalid::KeyEnded),
        "{err:?}"
    );
    let err = app
        .mint_connect_code(admin, Reference::Id(issued.key_id))
        .await
        .unwrap_err();
    assert_eq!(
        connect_refused(&err),
        Some(ConnectRefused::Expired),
        "{err:?}"
    );
    assert_eq!(
        only_connection(&store, boot.tenant_id, issued.key_id)
            .await
            .state,
        ConnectionState::Open,
        "the connection stays open with no event"
    );

    app.set_key_limits(
        admin,
        Reference::Id(issued.key_id),
        expiry_change(Some(KEY_EXPIRY_LATER)),
    )
    .await
    .expect("the admin moves the date");
    app.resolve_access_token(tokens.access_token.as_str())
        .await
        .expect("the same token is the key again");
    app.refresh(refresh_form(&tokens.refresh_token))
        .await
        .expect("the refresh the expiry refused rotated nothing");
}

/// The code of an expired key answers what any code that is not valid
/// answers, and is not spent (ADR-0031 d8; ADR-0079 d2).
#[tokio::test]
async fn an_expired_keys_code_answers_connect_code_invalid() {
    let store = MemStore::new();
    let (app, clock) = oauth_app_with_clock(store.clone());
    let (boot, crew) = tenant(&app).await;
    let issued = app
        .issue_key(
            boot.admin_key.value.as_str(),
            &IssueKeyRequest {
                // Inside the code's ten minutes, so the code itself is live.
                expiry: Some(at("2026-10-29T12:05:00.000000Z")),
                ..connector_req("crew/claude-mobile", vec![grant(crew, Role::Submitter)])
            },
        )
        .await
        .expect("a connector key with an expiry");
    let code = issued
        .connect_code
        .as_ref()
        .and_then(|c| c.code.clone())
        .expect("a fresh answer carries the code");
    let page = code_page(&app).await;
    clock.advance(300);

    let outcome = app
        .enter_code(&page, &code, &PlainSealer)
        .await
        .expect("code entry is answered");

    assert!(
        matches!(
            outcome,
            CodeEntryOutcome::WrongCode {
                attempts_left: 4,
                ..
            }
        ),
        "{outcome:?}"
    );
    let codes = store
        .connect_codes(boot.tenant_id, issued.key_id)
        .await
        .expect("codes");
    assert!(codes[0].redeemed_at.is_none(), "the code is not spent");
}

// ---------------------------------------------------------------------------
// Guardrails (ADR-0037): the kind, its admission and review (S1),
// and its read under the key's guardrail scope (S2)
// ---------------------------------------------------------------------------

use oml_app::domain::guardrail::{GuardrailScope, LOAD_WARNING, SET_CAP, Severity};

fn deny_push() -> Value {
    json!({"rule": "oml-gr/1", "tool": "shell", "command": ["git", "push", "*"], "effect": "deny"})
}

/// A guardrail of its own `claim_key` on `workspace_id` with `severity` and
/// no rule.
fn guardrail_req(idem: &str, severity: Severity, body: &str, workspace_id: Uuid) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        severity: Some(severity),
        ..submit_kind(idem, MemoryKind::Guardrail, body, workspace_id)
    }
}

/// The set the key loads at its default workspace.
async fn guardrail_set(app: &TestApp, key: &str) -> GuardrailSet {
    app.guardrails(key, &GuardrailRequest::default())
        .await
        .expect("the guardrail read")
}

fn served_guardrail_ids(set: &GuardrailSet) -> Vec<Uuid> {
    set.guardrails.iter().map(|g| g.artifact_id).collect()
}

/// A reader key on `node` with `scope`.
async fn reader_scoped(
    app: &TestApp,
    admin: &str,
    principal: &str,
    node: Uuid,
    scope: Option<GuardrailScope>,
) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            guardrail_scope: scope,
            ..issue_req(Role::Reader, principal, vec![grant(node, Role::Reader)])
        },
    )
    .await
    .expect("issue key")
}

#[tokio::test]
async fn a_guardrail_without_a_severity_is_refused() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &submit_kind("g1", MemoryKind::Guardrail, "Never push to main.", crew),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GuardrailSeverityRequired),
        "{err:?}"
    );

    // Both fields are a guardrail's own: refused on any other kind.
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                severity: Some(Severity::Must),
                ..submit_into("m1", "a fact", crew)
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GuardrailFieldRefused { field: "severity" }),
        "{err:?}"
    );
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                rule: Some(deny_push()),
                kind_fields: None,
                ..submit_into("m2", "a fact", crew)
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GuardrailFieldRefused { field: "rule" }),
        "{err:?}"
    );
    assert!(
        journal(&store, boot.tenant_id)
            .await
            .iter()
            .all(|e| e.envelope.event_type != event_types::SUBMISSION_REMEMBER),
        "a refusal journals nothing"
    );
}

#[tokio::test]
async fn a_guardrail_target_admits_only_kind_guardrail() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let rail = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Run the tests before a commit.", crew),
    )
    .await;
    let fact = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_into("m1", "a fact", crew),
    )
    .await;

    for sent in [
        MemoryKind::Memory,
        MemoryKind::Steering,
        MemoryKind::DerivedFact,
    ] {
        let err = app
            .supersede(
                &writer.value,
                &SupersedeRequest {
                    on_similar: Default::default(),
                    kind: Some(sent),
                    ..supersede_req(&format!("s-{}", sent.as_str()), rail, "now a fact")
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::KindChangeRefused { .. }), "{err:?}");
    }
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                kind: Some(MemoryKind::Guardrail),
                severity: Some(Severity::Must),
                ..supersede_req("s-fact", fact, "now a rule")
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::KindChangeRefused {
                target: MemoryKind::Memory,
                sent: MemoryKind::Guardrail
            }
        ),
        "no other target admits it: {err:?}"
    );

    // A guardrail successor re-sends its severity; a retirement sends none.
    let err = app
        .supersede(&writer.value, &supersede_req("s-bare", rail, "Run them."))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GuardrailSeverityRequired),
        "{err:?}"
    );
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                severity: Some(Severity::Must),
                ..retire_req("s-retire-sev", rail, "no longer needed")
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GuardrailFieldRefused { field: "severity" }),
        "{err:?}"
    );
    let successor = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                severity: Some(Severity::Should),
                ..supersede_req("s-ok", rail, "Run the tests before a push.")
            },
        )
        .await
        .expect("a guardrail successor");
    let row = app
        .get_memory(&writer.value, successor.receipt.memory_id)
        .await
        .expect("get");
    assert_eq!(row.memory.kind, MemoryKind::Guardrail);
    assert_eq!(
        row.memory.guardrail.map(|g| g.severity),
        Some(Severity::Should)
    );
}

#[tokio::test]
async fn a_rule_outside_oml_gr_1_or_with_allow_is_vetoed_as_guardrail_rule_unparsable() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;
    let refused = [
        (
            Severity::Must,
            json!({"rule": "oml-gr/2", "tool": "shell", "command": ["git"], "effect": "deny"}),
        ),
        (
            Severity::Must,
            json!({"rule": "oml-gr/1", "tool": "shell", "command": ["git"], "effect": "allow"}),
        ),
        (Severity::Should, deny_push()),
    ];
    for (i, (severity, rule)) in refused.into_iter().enumerate() {
        let err = app
            .submit_memory(
                &writer.value,
                &SubmitRequest {
                    on_similar: Default::default(),
                    rule: Some(rule.clone()),
                    kind_fields: None,
                    ..guardrail_req(&format!("g{i}"), severity, "Never push.", crew)
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::ScanVeto(finding) if finding == "guardrail.rule_unparsable"),
            "{rule}: {err:?}"
        );
    }
    let held = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                on_similar: Default::default(),
                rule: Some(deny_push()),
                kind_fields: None,
                ..guardrail_req("ok", Severity::Never, "Never push.", crew)
            },
        )
        .await
        .expect("an oml-gr/1 deny under never");
    assert_eq!(held.receipt.state, "held");
}

#[tokio::test]
async fn a_body_over_300_bytes_is_vetoed_as_guardrail_too_long() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = issue(&app, &boot.admin_key.value, Role::Submitter, "wanda", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Must, &"x".repeat(301), crew),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::ScanVeto(finding) if finding == "guardrail.too_long"),
        "{err:?}"
    );
    app.submit_memory(
        &writer.value,
        &guardrail_req("g2", Severity::Must, &"x".repeat(300), crew),
    )
    .await
    .expect("300 bytes is under the cap");
}

#[tokio::test]
async fn a_guardrail_promotes_under_its_workspace_policy_and_no_author_verdict_counts() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let author_reviewer = issue(&app, admin, Role::Reviewer, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let id = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let err = app
        .post_verdict(&author_reviewer.value, id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
        ),
        "{err:?}"
    );
    assert_eq!(
        app.get_memory(&writer.value, id)
            .await
            .expect("get")
            .memory
            .status,
        MemoryStatus::Held
    );
    let outcome = app
        .post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .expect("a non-author verdict");
    assert_eq!(outcome.state, MemoryStatus::Promoted);
}

#[tokio::test]
async fn a_guardrail_is_never_self_signed_whatever_the_tenant_policy() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let id = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Run the tests first.", crew),
    )
    .await;
    let events = journal(&store, boot.tenant_id).await;
    let promote = events
        .iter()
        .find(|e| {
            e.envelope.event_type == event_types::LIFECYCLE_PROMOTE
                && e.envelope.payload["artifact_id"] == id.to_string()
        })
        .expect("the promotion");
    assert_eq!(promote.envelope.payload["self_signed"], json!(false));
    let ratifying = promote.envelope.payload["ratification_event_id"].clone();
    let verdict = events
        .iter()
        .find(|e| json!(e.envelope.event_id.to_string()) == ratifying)
        .expect("the ratifying verdict");
    assert_eq!(verdict.envelope.event_type, event_types::REVIEW_APPROVE);
    assert_ne!(
        verdict.envelope.principal, "wanda",
        "a non-author ratified it"
    );
}

#[tokio::test]
async fn the_serve_of_a_held_guardrail_carries_the_load_warning() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let rail = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Must, "Run the tests first.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.submit_memory(&writer.value, &submit_into("m1", "a fact", crew))
        .await
        .expect("submit");
    let own = app.get_memory(&writer.value, rail).await.expect("get");
    assert_eq!(own.load_warning, Some(LOAD_WARNING));
    let mut warned = Vec::new();
    while let Some(served) = app.review_next(&reviewer.value).await.expect("review") {
        warned.push((served.memory.kind, served.load_warning));
        app.post_verdict(
            &reviewer.value,
            served.memory.memory_id,
            Verdict::Approve,
            None,
        )
        .await
        .expect("verdict");
    }
    warned.sort_by_key(|(kind, _)| kind.as_str());
    assert_eq!(
        warned,
        vec![
            (MemoryKind::Guardrail, Some(LOAD_WARNING)),
            (MemoryKind::Memory, None)
        ]
    );
    let promoted_row = app.get_memory(&writer.value, rail).await.expect("get");
    assert_eq!(
        promoted_row.load_warning, None,
        "a promoted rule is in force"
    );
}

/// `oml_write` supersedes a guardrail with its fields, as the HTTP API does,
/// and the successor is held for review (ADR-0095 d2).
#[tokio::test]
async fn oml_write_supersession_admits_a_guardrail_target_with_its_fields() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let rail = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Run the tests first.", crew),
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                refuse_vocabulary_target: true,
                severity: Some(Severity::Must),
                ..supersede_req("s1", rail, "Run the tests before a push.")
            },
        )
        .await
        .expect("a guardrail successor over oml_write");
    assert_eq!(successor.receipt.state, "held", "{successor:?}");
}

#[tokio::test]
async fn a_key_is_issued_with_guardrail_scope_ancestors_unless_the_admin_names_workspace() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let unnamed = reader_scoped(&app, admin, "rhea", crew, None).await;
    let named = reader_scoped(&app, admin, "rhea-2", crew, Some(GuardrailScope::Workspace)).await;
    assert_eq!(unnamed.guardrail_scope, GuardrailScope::Ancestors);
    assert_eq!(named.guardrail_scope, GuardrailScope::Workspace);
    assert_eq!(boot.admin_key.guardrail_scope, GuardrailScope::Ancestors);
    for (issued, scope) in [
        (&unnamed, GuardrailScope::Ancestors),
        (&named, GuardrailScope::Workspace),
    ] {
        let detail = app
            .key(admin, issued.key_id.into())
            .await
            .expect("the key read");
        assert_eq!(detail.guardrail_scope, scope);
        assert_eq!(detail.key.guardrail_scope, scope);
    }
}

#[tokio::test]
async fn key_issued_journals_the_guardrail_scope() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let unnamed = reader_scoped(&app, admin, "rhea", crew, None).await;
    let named = reader_scoped(&app, admin, "rhea-2", crew, Some(GuardrailScope::Workspace)).await;
    let events = journal(&store, boot.tenant_id).await;
    let journalled = |key_id: Uuid| {
        events
            .iter()
            .find(|e| {
                e.envelope.event_type == event_types::KEY_ISSUED
                    && e.envelope.payload["key_id"] == key_id.to_string()
            })
            .map(|e| e.envelope.payload["guardrail_scope"].clone())
    };
    assert_eq!(journalled(unnamed.key_id), Some(json!("ancestors")));
    assert_eq!(journalled(named.key_id), Some(json!("workspace")));
    assert_eq!(journalled(boot.admin_key.key_id), Some(json!("ancestors")));
}

/// A `key.issued` journalled before the build carries no `guardrail_scope`:
/// its key holds the issuance default, and nothing in the journal is
/// rewritten (ADR-0037 d4).
#[tokio::test]
async fn a_key_issued_without_guardrail_scope_folds_as_ancestors() {
    let tenant = Uuid::from_u128(0xA700);
    let key_id = Uuid::from_u128(0xD700);
    let mut poc = PocChain::new(tenant);
    poc.push(event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" }))
        .workspace(Uuid::from_u128(0xB700), None, "root", Value::Null)
        .key(key_id, "writer", "crew/agent-7");
    assert!(
        poc.events[2]
            .envelope
            .payload
            .get("guardrail_scope")
            .is_none(),
        "the issuance names no scope"
    );
    let store = MemStore::new();
    store
        .migrated_poc_chain(poc.events.clone())
        .expect("the PoC chain as 0006 leaves it");
    let key = store
        .key(tenant, key_id)
        .await
        .expect("read")
        .expect("the key");
    assert_eq!(key.guardrail_scope, GuardrailScope::Ancestors);
    assert_eq!(hashes(&journal(&store, tenant).await), hashes(&poc.events));
}

// --- S2: the read ---------------------------------------------------------

/// A tenant with `crew` and `crew.team`, a writer on both and a reviewer:
/// (boot, crew, team, writer, reviewer).
async fn guardrail_tenant(app: &TestApp) -> (BootstrapResult, Uuid, Uuid, IssuedKey, IssuedKey) {
    let (boot, crew) = tenant(app).await;
    let admin = boot.admin_key.value.clone();
    let team = workspace(app, &admin, "team", crew).await;
    let writer = issue(app, &admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(app, &admin, Role::Reviewer, "dana", crew).await;
    (boot, crew, team, writer, reviewer)
}

/// A reviewer key used by an agent, with reviewer and reader on `node`: a
/// crew's reviewer.
async fn agent_reviewer(app: &TestApp, admin: &str, principal: &str, node: Uuid) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            used_by: Some(UsedBy::Agent),
            ..issue_req(
                Role::Reviewer,
                principal,
                vec![grant(node, Role::Reviewer), grant(node, Role::Reader)],
            )
        },
    )
    .await
    .expect("issue an agent reviewer key")
}

/// Whether `err` is the instruction class's refusal of `kind`.
fn person_required(err: &AppError, kind: MemoryKind) -> bool {
    matches!(
        err,
        AppError::Verdict(oml_app::domain::VerdictError::PersonRequired(k)) if *k == kind
    )
}

#[tokio::test]
async fn an_agent_reviewer_key_approves_a_memory_and_is_refused_on_a_guardrail() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    // Agents approve knowledge (ADR-0080 d16).
    promoted(
        &app,
        &writer.value,
        &crew_reviewer.value,
        &submit_into("m1", "The quote is valid for 30 days.", crew),
    )
    .await;
    let rule = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let before = journal(&store, boot.tenant_id).await.len();
    let err = app
        .post_verdict(&crew_reviewer.value, rule, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(person_required(&err, MemoryKind::Guardrail), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let row = store
        .memory(boot.tenant_id, rule)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Held, "the version stays held");
}

#[tokio::test]
async fn an_agent_reviewer_key_is_refused_on_steering_with_instruction_needs_person_and_may_reject_it()
 {
    let app = app();
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    let steering = app
        .submit_memory(
            &writer.value,
            &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let err = app
        .post_verdict(&crew_reviewer.value, steering, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(person_required(&err, MemoryKind::Steering), "{err:?}");
    // A reject promotes nothing, so any reviewer outside the lineage may
    // give one (ADR-0074 d2: every other key may reject).
    let rejected = app
        .post_verdict(&crew_reviewer.value, steering, Verdict::Reject, None)
        .await
        .expect("an agent rejects");
    assert_eq!(rejected.state, MemoryStatus::Rejected);
}

#[tokio::test]
async fn an_agent_reviewers_approval_of_a_memory_successor_of_steering_is_refused_person_required()
{
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let steering = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
    )
    .await;
    // A successor of another kind in the class supersession admits: it
    // would retire the steering once approved.
    let successor = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                kind: Some(MemoryKind::Memory),
                ..supersede_req("s1-mem", steering, "Quotes are in USD/t.")
            },
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    // The held listing marks it as needing a person.
    let held = app
        .review_held(
            &reviewer.value,
            &oml_app::types::HeldListingRequest {
                limit: 50,
                ..Default::default()
            },
        )
        .await
        .expect("the held listing");
    let item = held
        .items
        .iter()
        .find(|i| i.served.memory.memory_id == successor)
        .expect("the successor is listed");
    assert!(item.served.needs_person());
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let err = app
        .post_verdict(&crew_reviewer.value, successor, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(person_required(&err, MemoryKind::Steering), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    // A person approves it, and the policy names the stricter class.
    app.post_verdict(&reviewer.value, successor, Verdict::Approve, None)
        .await
        .expect("a person approves");
    let events = journal(&store, boot.tenant_id).await;
    let supersede = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::LIFECYCLE_SUPERSEDE)
        .expect("the supersession");
    assert_eq!(supersede.envelope.payload["policy"]["class"], "instruction");
    assert_eq!(supersede.envelope.payload["policy"]["human_required"], true);
}

#[tokio::test]
async fn a_person_key_with_a_crew_bulk_approves_a_memory_and_is_refused_a_guardrail() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew_wa, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    metals_crew(&app, admin).await;
    let crew_person = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                crew: Some(by_name("metals-crew")),
                ..issue_req(
                    Role::Reviewer,
                    "crew/lead",
                    vec![grant(crew_wa, Role::Reviewer), grant(crew_wa, Role::Reader)],
                )
            },
        )
        .await
        .expect("a person's reviewer key in a crew");
    let memory = app
        .submit_memory(
            &writer.value,
            &submit_into("m1", "Quotes drift weekly.", crew_wa),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let rule = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew_wa),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let items = app
        .review_bulk(
            &crew_person.value,
            &oml_app::types::BulkVerdictRequest {
                verdict: Verdict::Approve,
                artifact_ids: vec![memory, rule],
                reason: None,
                idempotency_key: "bulk-1".to_owned(),
                attests_not_source_author: false,
            },
        )
        .await
        .expect("a bulk verdict");
    let outcome = |id: Uuid| items.iter().find(|i| i.memory_id == id).expect("an item");
    assert_eq!(
        outcome(memory).result.as_ref().expect("approved").state,
        MemoryStatus::Promoted
    );
    let refused = outcome(rule).result.as_ref().unwrap_err();
    assert!(
        person_required(refused, MemoryKind::Guardrail),
        "{refused:?}"
    );
    let row = store
        .memory(boot.tenant_id, rule)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Held);
}

#[tokio::test]
async fn a_promotion_snapshots_the_versions_class_and_whether_a_person_was_required() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let (w, d) = (&writer.value, &reviewer.value);
    let steering = promoted(
        &app,
        w,
        d,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
    )
    .await;
    let memory = promoted(&app, w, d, &submit_into("m1", "Quotes drift.", crew)).await;
    let events = journal(&store, boot.tenant_id).await;
    let policy_of = |id: Uuid| {
        events
            .iter()
            .find(|e| {
                e.envelope.event_type == event_types::LIFECYCLE_PROMOTE
                    && e.envelope.payload["artifact_id"] == id.to_string()
            })
            .expect("the promotion")
            .envelope
            .payload["policy"]
            .clone()
    };
    assert_eq!(policy_of(steering)["class"], "instruction");
    assert_eq!(policy_of(steering)["human_required"], true);
    assert_eq!(policy_of(memory)["class"], "knowledge");
    assert_eq!(policy_of(memory)["human_required"], false);
}

#[tokio::test]
async fn a_held_guardrail_is_never_served_as_a_rule_even_inside_an_in_progress_workspace() {
    let app = app();
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    app.submit_memory(
        &writer.value,
        &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
    )
    .await
    .expect("submit");
    // The author holds reader on the node too, so it loads the set there.
    let author = agent(&app, admin, "wanda-agent", crew).await;
    app.submit_memory(
        &author.value,
        &guardrail_req("g2", Severity::Must, "Run the tests first.", crew),
    )
    .await
    .expect("submit");
    let set = guardrail_set(&app, &author.value).await;
    assert!(
        set.guardrails.is_empty(),
        "{:?}",
        served_guardrail_ids(&set)
    );
    assert_eq!(set.own_held.len(), 1, "its own held row, listed");
    assert_eq!(set.own_held[0].claim_key, "claim-g2");
    assert_eq!(set.own_held[0].version, 1);
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let set = guardrail_set(&app, &reader.value).await;
    assert!(set.guardrails.is_empty() && set.own_held.is_empty());
}

#[tokio::test]
async fn recall_ranks_an_applicable_guardrail_as_a_data_hit_and_the_guardrail_read_alone_binds() {
    let app = app();
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let rail = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Rotate the canary weekly.", crew),
    )
    .await;
    let author = agent(&app, admin, "wanda-agent", crew).await;
    let held = app
        .submit_memory(
            &author.value,
            &guardrail_req("g2", Severity::Must, "Rotate the canary daily.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let recall = app
        .recall(
            &author.value,
            &RecallRequest {
                sources: None,
                timings: false,
                include_unreviewed: Some(true),
                ..recall_req("canary")
            },
        )
        .await
        .expect("recall");
    // The promoted rule and the author's own held one are ranked hits,
    // each marked by kind (ADR-0092 d1, d3).
    let mut ids = hit_ids_of(&recall);
    ids.sort();
    let mut expected = vec![rail, held];
    expected.sort();
    assert_eq!(ids, expected);
    assert!(
        recall
            .hits
            .iter()
            .all(|h| h.served.memory.kind == MemoryKind::Guardrail)
    );
    assert!(recall.steering.is_empty());
    // A hit binds nothing: the set in force is the guardrail read's.
    assert_eq!(
        served_guardrail_ids(&guardrail_set(&app, &author.value).await),
        vec![rail]
    );
    // Without include_unreviewed the held rule is no hit.
    let recall = app
        .recall(
            &author.value,
            &RecallRequest {
                sources: None,
                timings: false,
                ..recall_req("canary")
            },
        )
        .await
        .expect("recall");
    assert_eq!(hit_ids_of(&recall), vec![rail]);
}

#[tokio::test]
async fn an_ancestor_guardrail_is_served_only_to_a_key_whose_reader_access_covers_that_ancestor() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let parent = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Run the tests first.", crew),
    )
    .await;
    let child = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g2", Severity::Must, "Ask before a migration.", team),
    )
    .await;
    let narrow = issue(&app, admin, Role::Reader, "rhea", team).await;
    assert_eq!(
        served_guardrail_ids(&guardrail_set(&app, &narrow.value).await),
        vec![child]
    );
    let wide = issue_with(
        &app,
        admin,
        Role::Reader,
        "rhea-wide",
        vec![grant(team, Role::Reader), grant(crew, Role::Reader)],
    )
    .await;
    assert_eq!(
        served_guardrail_ids(&guardrail_set(&app, &wide.value).await),
        vec![parent, child],
        "depth from the root orders one severity"
    );
}

#[tokio::test]
async fn guardrail_scope_workspace_serves_the_scope_node_alone() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
    )
    .await;
    let child = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g2", Severity::Must, "Ask before a migration.", team),
    )
    .await;
    let key = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                guardrail_scope: Some(GuardrailScope::Workspace),
                default_workspace: Some(team.into()),
                ..issue_req(Role::Reader, "rhea", vec![grant(crew, Role::Reader)])
            },
        )
        .await
        .expect("issue key");
    let set = guardrail_set(&app, &key.value).await;
    assert_eq!(set.scope_node, team);
    assert_eq!(set.guardrail_scope, GuardrailScope::Workspace);
    assert_eq!(served_guardrail_ids(&set), vec![child]);
}

#[tokio::test]
async fn no_parameter_or_header_changes_the_guardrail_scope() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let parent = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
    )
    .await;
    let child = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g2", Severity::Must, "Ask before a migration.", team),
    )
    .await;
    let narrow = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                guardrail_scope: Some(GuardrailScope::Workspace),
                ..issue_req(Role::Reader, "rhea", vec![grant(crew, Role::Reader)])
            },
        )
        .await
        .expect("issue key");
    // X-OML-Workarea picks the node within the grants, never the scope.
    for node in [crew, team] {
        let set = app
            .guardrails(
                &narrow.value,
                &GuardrailRequest {
                    workspace: Some(node.into()),
                    include_own_held: false,
                },
            )
            .await
            .expect("read");
        assert_eq!(set.guardrail_scope, GuardrailScope::Workspace);
        assert_eq!(set.scope_node, node);
        let expected = if node == crew { parent } else { child };
        assert_eq!(served_guardrail_ids(&set), vec![expected]);
    }
}

#[tokio::test]
async fn the_set_orders_by_severity_then_depth_then_promoted_at_then_artifact_id() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (w, d) = (&writer.value, &reviewer.value);
    let req = |idem, severity, node| guardrail_req(idem, severity, "A rule.", node);
    let should_root = promoted(&app, w, d, &req("g1", Severity::Should, crew)).await;
    let must_child = promoted(&app, w, d, &req("g2", Severity::Must, team)).await;
    let must_root_a = promoted(&app, w, d, &req("g3", Severity::Must, crew)).await;
    let never_child = promoted(&app, w, d, &req("g4", Severity::Never, team)).await;
    let must_root_b = promoted(&app, w, d, &req("g5", Severity::Must, crew)).await;
    let reader = issue_with(
        &app,
        admin,
        Role::Reader,
        "rhea",
        vec![grant(team, Role::Reader), grant(crew, Role::Reader)],
    )
    .await;
    let set = guardrail_set(&app, &reader.value).await;
    assert_eq!(
        served_guardrail_ids(&set),
        vec![
            never_child,
            must_root_a,
            must_root_b,
            must_child,
            should_root
        ],
        "severity, then depth, then promoted_at, then artifact_id"
    );
    let depths: Vec<u32> = set.guardrails.iter().map(|g| g.depth).collect();
    assert_eq!(depths, vec![2, 1, 1, 2, 1]);
    assert_eq!(
        set.guardrails[0].workspace_path.as_deref(),
        Some("universe.crew.team")
    );
    assert_eq!(set.guardrails[0].verdicts.len(), 1);
    assert_eq!(set.guardrails[0].verdicts[0].used_by, UsedBy::Person);
    assert_eq!(
        set.guardrails[0].tokens,
        budget_tokens("A rule.".len() as u64)
    );
}

#[tokio::test]
async fn rows_of_one_claim_key_with_different_severities_each_name_the_others_in_conflict() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let topic = |severity, node, idem: &str| SubmitRequest {
        on_similar: Default::default(),
        claim_key: Some("push-policy".to_owned()),
        ..guardrail_req(idem, severity, "Pushing to main.", node)
    };
    let root = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &topic(Severity::Must, crew, "g1"),
    )
    .await;
    let child = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &topic(Severity::Never, team, "g2"),
    )
    .await;
    let same = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            claim_key: Some("tests".to_owned()),
            ..guardrail_req("g3", Severity::Must, "Run the tests.", crew)
        },
    )
    .await;
    let reader = issue_with(
        &app,
        admin,
        Role::Reader,
        "rhea",
        vec![grant(team, Role::Reader), grant(crew, Role::Reader)],
    )
    .await;
    let set = guardrail_set(&app, &reader.value).await;
    let conflict = |id: Uuid| {
        set.guardrails
            .iter()
            .find(|g| g.artifact_id == id)
            .expect("served")
            .conflict
            .clone()
    };
    assert_eq!(conflict(child), vec![root]);
    assert_eq!(conflict(root), vec![child]);
    assert!(conflict(same).is_empty());
}

#[tokio::test]
async fn a_set_over_twelve_is_served_whole_with_over_cap_true() {
    let app = app();
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    for i in 0..SET_CAP {
        promoted(
            &app,
            &writer.value,
            &reviewer.value,
            &guardrail_req(&format!("g{i}"), Severity::Must, "A rule.", crew),
        )
        .await;
    }
    let set = guardrail_set(&app, &reader.value).await;
    assert_eq!(set.guardrails.len(), SET_CAP);
    assert!(!set.over_cap, "twelve is the cap, not over it");
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g-over", Severity::Must, "A rule.", crew),
    )
    .await;
    let set = guardrail_set(&app, &reader.value).await;
    assert_eq!(set.guardrails.len(), SET_CAP + 1, "served whole");
    assert!(set.over_cap);
}

#[tokio::test]
async fn the_read_logs_the_served_ids() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    for (idem, node) in [("g1", crew), ("g2", team)] {
        promoted(
            &app,
            &writer.value,
            &reviewer.value,
            &guardrail_req(idem, Severity::Must, "A rule.", node),
        )
        .await;
    }
    let reader = issue(&app, admin, Role::Reader, "rhea", team).await;
    let set = guardrail_set(&app, &reader.value).await;
    assert_eq!(set.served_ids, served_guardrail_ids(&set));
    assert_eq!(set.served_ids.len(), 1);
    let versions: Vec<(Uuid, u32)> = set
        .guardrails
        .iter()
        .map(|g| (g.artifact_id, g.version))
        .collect();
    assert_eq!(
        set.set_digest,
        oml_app::domain::guardrail::set_digest(&versions)
    );
}

// -- the status ladder: proposing a forward transition (ADR-0009 d3, d4;
// ADR-0010) ----------------------------------------------------------------

/// Ratifies `proposal` by `ratifier` straight through the store, sealing the
/// `workspace.status_transition` on the journal's head with the test key: the
/// ratify use case is a later step, and these tests need a node moved up the
/// ladder to propose on.
async fn ratify_in_store(
    store: &MemStore,
    proposal: &oml_app::types::TransitionRecord,
    ratifier: Uuid,
) {
    let head = journal(store, proposal.tenant_id)
        .await
        .pop()
        .expect("a chain to ratify on");
    let draft = EventDraft {
        tenant_id: proposal.tenant_id,
        event_id: Uuid::from_u128(0xF000_0000 + u128::from(head.envelope.seq)),
        event_type: event_types::WORKSPACE_STATUS_TRANSITION.to_owned(),
        principal: "fixture-ratifier".to_owned(),
        api_key_id: Some(ratifier),
        at: head.envelope.at.clone(),
        payload: json!({
            "workspace_id": proposal.workspace_id.to_string(),
            "to": proposal.to.as_str(),
            "transition_id": proposal.transition_id.to_string(),
            "ratified_by_key_id": ratifier.to_string(),
        }),
    };
    let envelope = next_envelope(Some(&head), draft).expect("a lawful draft");
    let event = sign(envelope, &SigningKey::from_bytes(&TEST_SEED)).expect("signing");
    store
        .commit(oml_app::ports::CommitRequest {
            outbox: oml_app::ports::OutboxRow {
                event_id: event.envelope.event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            event,
            fold: oml_app::ports::MetadataFold::TransitionRatified {
                transition_id: proposal.transition_id,
                workspace_id: proposal.workspace_id,
                to: proposal.to,
                ratifier_key_id: ratifier,
            },
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
        .expect("the ratification commits");
}

/// Moves `node` of `tenant` from its status to `to` one rung at a time: the
/// admin proposes, a second identity ratifies.
async fn climb(
    app: &TestApp,
    store: &MemStore,
    (tenant, admin, ratifier): (Uuid, &str, Uuid),
    node: Uuid,
    to: WorkspaceStatus,
) {
    let current = store
        .workspace(tenant, node)
        .await
        .expect("read")
        .expect("the node")
        .status;
    for rung in [WorkspaceStatus::Protected, WorkspaceStatus::Frozen] {
        if rung <= current || rung > to {
            continue;
        }
        let proposal = app
            .propose_transition(admin, node.into(), rung)
            .await
            .expect("a forward proposal");
        ratify_in_store(store, &proposal, ratifier).await;
    }
}

/// An admin proposes on its key role: the proposal is a pending row naming
/// the admin as proposer, the node keeps its status until a second identity
/// ratifies, and exactly one `workspace.status_proposed` is journalled with
/// the event catalog's payload (ADR-0009 d3; event-catalog.md).
#[tokio::test]
async fn an_admin_proposes_development_to_committed_and_it_stays_pending_with_one_status_proposed_event()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let t = boot.tenant_id;
    let before = journal(&store, t).await.len();

    let proposal = app
        .propose_transition(
            &boot.admin_key.value,
            by_name("crew"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("an admin proposes");
    assert_eq!(
        (
            proposal.workspace_id,
            proposal.from,
            proposal.to,
            proposal.state,
            proposal.proposer_key_id,
            proposal.proposer_principal.as_str(),
            proposal.ratifier_key_id,
        ),
        (
            crew,
            WorkspaceStatus::Development,
            WorkspaceStatus::Protected,
            oml_app::types::TransitionState::Pending,
            boot.admin_key.key_id,
            "alice-admin",
            None,
        )
    );
    let node = store.workspace(t, crew).await.expect("read").expect("node");
    assert_eq!(
        node.status,
        WorkspaceStatus::Development,
        "it stays pending"
    );
    assert_eq!(
        store.pending_transitions(t, crew).await.expect("read"),
        vec![proposal.clone()]
    );

    let events = journal(&store, t).await;
    assert_eq!(events.len(), before + 1);
    let event = events.last().expect("the proposal event");
    assert_eq!(
        event.envelope.event_type,
        event_types::WORKSPACE_STATUS_PROPOSED
    );
    assert_eq!(event.envelope.api_key_id, Some(boot.admin_key.key_id));
    assert_eq!(
        event.envelope.payload,
        json!({
            "workspace_id": crew.to_string(),
            "from": "development",
            "to": "protected",
            "transition_id": proposal.transition_id.to_string(),
            "proposed_by_key_id": boot.admin_key.key_id.to_string(),
            // The bootstrap key counts as no person (ADR-0097, note of
            // 2026-12-08, E6).
            "proposer_person": null,
        })
    );
}

/// A reviewer key passes the verb ceiling and proposes where its effective
/// access holds reviewer, here inherited from a grant on the parent
/// (ADR-0009 d3; ADR-0010; roles-and-keys.md refusal order).
#[tokio::test]
async fn a_reviewer_with_reviewer_access_on_the_node_proposes_a_transition() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    let proposal = app
        .propose_transition(&reviewer.value, quarter.into(), WorkspaceStatus::Protected)
        .await
        .expect("a reviewer proposes");
    assert_eq!(proposal.proposer_key_id, reviewer.key_id);
    assert_eq!(proposal.proposer_principal, "dora");
    assert_eq!(proposal.workspace_id, quarter);
    assert_eq!(
        store
            .pending_transitions(boot.tenant_id, quarter)
            .await
            .expect("read"),
        vec![proposal]
    );
}

/// Step 1 of the refusal order reads no node: a writer or reader key is
/// refused `access.verb_ceiling` whether the node exists or not, before any
/// name resolves, and nothing is journalled (roles-and-keys.md refusal
/// order; ADR-0010).
#[tokio::test]
async fn a_writer_or_reader_key_proposing_a_transition_is_refused_by_the_verb_ceiling_before_any_lookup()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rita", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let lookups = store.name_lookups();

    for (key, role) in [(&writer, Role::Contributor), (&reader, Role::Reader)] {
        for node in [by_name("crew"), by_name("no-such-node")] {
            let err = app
                .propose_transition(&key.value, node, WorkspaceStatus::Protected)
                .await
                .unwrap_err();
            assert!(
                matches!(err, AppError::VerbCeiling { role: r, .. } if r == role),
                "{err:?}"
            );
        }
    }
    assert_eq!(store.name_lookups(), lookups, "no name resolved");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A reviewer key that reads the node but holds no reviewer role on it is
/// refused `access.grant_refused` naming the node and `reviewer`
/// (roles-and-keys.md refusal order, step 3).
#[tokio::test]
async fn a_reviewer_reading_but_not_dreaming_on_the_node_is_refused_with_needed_role_reviewer() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let reviewer = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dora",
        vec![grant(crew, Role::Reader)],
    )
    .await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .propose_transition(&reviewer.value, by_name("crew"), WorkspaceStatus::Protected)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::GrantRefused { workspace_id, needed_role: Role::Reviewer } if workspace_id == crew
        ),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// Outside its read access a reviewer cannot tell the node from absence: a
/// sibling it holds no grant on, and a name no row holds, both answer
/// `access.not_found` (roles-and-keys.md refusal order, step 2).
#[tokio::test]
async fn a_reviewer_outside_read_access_gets_not_found() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    for node in [other.into(), by_name("other"), by_name("no-such-node")] {
        let err = app
            .propose_transition(&reviewer.value, node, WorkspaceStatus::Protected)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// The ladder refuses before anything is sealed: the same rung, a skipped
/// rung, and any status on the universe root each answer
/// `workspace.transition_refused` with its reason, and the journal is
/// unchanged (ADR-0009 d1, d3; errors.md).
#[tokio::test]
async fn proposing_committed_on_a_committed_node_validated_from_development_or_anything_on_universe_is_transition_refused_and_journals_nothing()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let ratifier = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let fresh = workspace(&app, admin, "fresh", boot.root_workspace_id).await;
    climb(
        &app,
        &store,
        (boot.tenant_id, admin, ratifier.key_id),
        crew,
        WorkspaceStatus::Protected,
    )
    .await;
    let before = journal(&store, boot.tenant_id).await.len();

    let root = boot.root_workspace_id;
    let cases = [
        (
            crew,
            WorkspaceStatus::Protected,
            WorkspaceStatus::Protected,
            LadderRefusal::Same,
        ),
        (
            fresh,
            WorkspaceStatus::Development,
            WorkspaceStatus::Frozen,
            LadderRefusal::Skipped,
        ),
        (
            root,
            WorkspaceStatus::Protected,
            WorkspaceStatus::Development,
            LadderRefusal::Universe,
        ),
        (
            root,
            WorkspaceStatus::Protected,
            WorkspaceStatus::Protected,
            LadderRefusal::Universe,
        ),
        (
            root,
            WorkspaceStatus::Protected,
            WorkspaceStatus::Frozen,
            LadderRefusal::Universe,
        ),
    ];
    for (node, from, to, reason) in cases {
        let err = app
            .propose_transition(admin, node.into(), to)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                AppError::TransitionRefused { workspace_id, from: f, to: t, reason: r }
                    if workspace_id == node && f == from && t == to && r == reason
            ),
            "{node} {to:?}: {err:?}"
        );
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A step to `frozen` needs every child `frozen`: with a child
/// `protected` the proposal is refused `children_not_frozen` and
/// journals nothing (ADR-0009 d4).
#[tokio::test]
async fn validated_is_refused_while_a_child_is_committed() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let ratifier = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    for node in [crew, quarter] {
        climb(
            &app,
            &store,
            (boot.tenant_id, admin, ratifier.key_id),
            node,
            WorkspaceStatus::Protected,
        )
        .await;
    }
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Frozen)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TransitionRefused {
                workspace_id,
                from: WorkspaceStatus::Protected,
                to: WorkspaceStatus::Frozen,
                reason: LadderRefusal::ChildrenNotFrozen,
            } if workspace_id == crew
        ),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);

    // With the child validated, the same proposal is admitted.
    climb(
        &app,
        &store,
        (boot.tenant_id, admin, ratifier.key_id),
        quarter,
        WorkspaceStatus::Frozen,
    )
    .await;
    app.propose_transition(admin, crew.into(), WorkspaceStatus::Frozen)
        .await
        .expect("every child validated");
}

// -- the status ladder: ratifying a transition by a second identity
// (ADR-0009 d3, d4; ADR-0010 R2) ------------------------------------------

/// A reviewer key, used by a service, on `node`.
async fn service_reviewer(app: &TestApp, admin: &str, principal: &str, node: Uuid) -> IssuedKey {
    app.issue_key(
        admin,
        &IssueKeyRequest {
            used_by: Some(UsedBy::Service),
            ..issue_req(Role::Reviewer, principal, vec![grant(node, Role::Reviewer)])
        },
    )
    .await
    .expect("issue a service key")
}

/// Asserts `err` is `workspace.transition_refused` on `node` with `reason`.
fn assert_refused(err: &AppError, node: Uuid, reason: LadderRefusal) {
    assert!(
        matches!(
            err,
            AppError::TransitionRefused { workspace_id, reason: r, .. }
                if *workspace_id == node && *r == reason
        ),
        "{err:?}"
    );
}

/// A reviewer other than the proposer ratifies: the node's status becomes
/// `to`, and exactly one `workspace.status_transition` is journalled, signed
/// by the ratifier's principal and key, carrying the catalog's payload with
/// the policy in force; a step to `frozen` adds the precondition it
/// evaluated, `children_all_frozen` (ADR-0009 d3, d4; event-catalog.md).
#[tokio::test]
async fn a_second_reviewer_ratifies_and_the_workspace_becomes_committed_with_the_policy_snapshot_journalled()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let t = boot.tenant_id;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    let proposal = app
        .propose_transition(admin, by_name("crew"), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let before = journal(&store, t).await.len();
    let record = app
        .ratify_transition(&dora.value, by_name("crew"), proposal.transition_id)
        .await
        .expect("a second identity ratifies");
    assert_eq!(
        (record.workspace_id, record.status),
        (crew, WorkspaceStatus::Protected)
    );
    let node = store.workspace(t, crew).await.expect("read").expect("node");
    assert_eq!(node.status, WorkspaceStatus::Protected);
    assert!(
        store
            .pending_transitions(t, crew)
            .await
            .expect("read")
            .is_empty()
    );

    let events = journal(&store, t).await;
    assert_eq!(events.len(), before + 1);
    let event = events.last().expect("the ratification");
    assert_eq!(
        event.envelope.event_type,
        event_types::WORKSPACE_STATUS_TRANSITION
    );
    assert_eq!(event.envelope.principal, "dora");
    assert_eq!(event.envelope.api_key_id, Some(dora.key_id));
    assert_eq!(
        event.envelope.payload,
        json!({
            "workspace_id": crew.to_string(),
            "from": "development",
            "to": "protected",
            "transition_id": proposal.transition_id.to_string(),
            "proposed_by_key_id": boot.admin_key.key_id.to_string(),
            "ratified_by_key_id": dora.key_id.to_string(),
            "same_user": false,
            "policy_snapshot": { "k": 1, "required_roles": ["reviewer"] },
        })
    );

    // The step to frozen snapshots the precondition it evaluated.
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Frozen)
        .await
        .expect("a proposal");
    app.ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .expect("ratified");
    let event = journal(&store, t).await.pop().expect("the ratification");
    assert_eq!(
        event.envelope.payload["policy_snapshot"],
        json!({ "k": 1, "required_roles": ["reviewer"], "children_all_frozen": true })
    );
}

/// R2: the key that proposed cannot ratify, and nothing is journalled
/// (ADR-0009 d3; errors.md `review.ratifier_is_proposer`).
#[tokio::test]
async fn the_proposing_key_cannot_ratify_its_own_transition() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let dora = issue(&app, &boot.admin_key.value, Role::Reviewer, "dora", crew).await;
    let proposal = app
        .propose_transition(&dora.value, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let node = store.workspace(boot.tenant_id, crew).await.expect("read");
    assert_eq!(node.expect("node").status, WorkspaceStatus::Development);
}

/// R2 compares principals too: a second key of the proposing principal is
/// the same identity (ADR-0009 d3; ADR-0010 R2).
#[tokio::test]
async fn a_second_key_of_the_proposing_principal_cannot_ratify() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let dora_again = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let proposal = app
        .propose_transition(&dora.value, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .ratify_transition(&dora_again.value, crew.into(), proposal.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A `used_by: service` key, and a reader or writer key, are refused
/// `access.verb_ceiling` before any name resolves or any transition is
/// looked up (roles-and-keys.md refusal order; ADR-0010).
#[tokio::test]
async fn a_service_key_is_refused_ratification_by_the_verb_ceiling_before_any_lookup() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let service = service_reviewer(&app, admin, "reconciler", crew).await;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rita", crew).await;
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let before = journal(&store, boot.tenant_id).await.len();
    let lookups = store.name_lookups();

    for (key, role) in [
        (&service, Role::Reviewer),
        (&writer, Role::Contributor),
        (&reader, Role::Reader),
    ] {
        for (node, id) in [
            (by_name("crew"), proposal.transition_id),
            (by_name("no-such-node"), Uuid::from_u128(0xDEAD)),
        ] {
            let err = app
                .ratify_transition(&key.value, node, id)
                .await
                .unwrap_err();
            assert!(
                matches!(err, AppError::VerbCeiling { role: r, .. } if r == role),
                "{err:?}"
            );
        }
    }
    assert_eq!(store.name_lookups(), lookups, "no name resolved");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// Ratification acts on the node as it is: a child created after a
/// proposal to `frozen` makes its ratification `transition_refused`
/// with reason `children_not_frozen`, journalling nothing (ADR-0009 d4;
/// workspaces.md, ratification re-checks).
#[tokio::test]
async fn a_child_created_after_the_validated_proposal_makes_its_ratification_transition_refused() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    climb(
        &app,
        &store,
        (boot.tenant_id, admin, dora.key_id),
        crew,
        WorkspaceStatus::Protected,
    )
    .await;
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Frozen)
        .await
        .expect("no child yet");
    workspace(&app, admin, "late-child", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .unwrap_err();
    assert_refused(&err, crew, LadderRefusal::ChildrenNotFrozen);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let node = store.workspace(boot.tenant_id, crew).await.expect("read");
    assert_eq!(node.expect("node").status, WorkspaceStatus::Protected);
}

/// A ratified proposal is no longer live: a second ratification is
/// `transition_refused` with reason `stale`, and journals nothing
/// (workspaces.md, ratification re-checks).
#[tokio::test]
async fn a_transition_ratified_once_is_refused_as_stale_the_second_time() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let dan = issue(&app, admin, Role::Reviewer, "dan", crew).await;
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    app.ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .expect("the first ratification");
    let before = journal(&store, boot.tenant_id).await.len();

    for key in [&dora, &dan] {
        let err = app
            .ratify_transition(&key.value, crew.into(), proposal.transition_id)
            .await
            .unwrap_err();
        assert_refused(&err, crew, LadderRefusal::Stale);
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A transition is addressed under its node: an id that names another
/// workspace's proposal, and an id no row holds, both answer
/// `access.not_found` (roles-and-keys.md refusal order).
#[tokio::test]
async fn a_transition_id_of_another_workspace_is_not_found() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let proposal = app
        .propose_transition(admin, quarter.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal on the child");
    let before = journal(&store, boot.tenant_id).await.len();

    for id in [proposal.transition_id, Uuid::from_u128(0xDEAD)] {
        let err = app
            .ratify_transition(&dora.value, crew.into(), id)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let node = store
        .workspace(boot.tenant_id, quarter)
        .await
        .expect("read");
    assert_eq!(node.expect("node").status, WorkspaceStatus::Development);
}

/// The ladder climbs development → protected → frozen through the two
/// verbs, and from `frozen` every proposal is refused, backward or same:
/// no verb moves a workspace down (ADR-0009 d3, d5).
#[tokio::test]
async fn no_verb_moves_a_workspace_down_the_ladder() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    for rung in [WorkspaceStatus::Protected, WorkspaceStatus::Frozen] {
        let proposal = app
            .propose_transition(admin, crew.into(), rung)
            .await
            .expect("a forward proposal");
        let record = app
            .ratify_transition(&dora.value, crew.into(), proposal.transition_id)
            .await
            .expect("ratified");
        assert_eq!(record.status, rung);
    }
    let before = journal(&store, boot.tenant_id).await.len();

    for (to, reason) in [
        (WorkspaceStatus::Development, LadderRefusal::Backward),
        (WorkspaceStatus::Protected, LadderRefusal::Backward),
        (WorkspaceStatus::Frozen, LadderRefusal::Same),
    ] {
        for key in [admin.as_str(), dora.value.as_str()] {
            let err = app
                .propose_transition(key, crew.into(), to)
                .await
                .unwrap_err();
            assert_refused(&err, crew, reason);
        }
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let node = store.workspace(boot.tenant_id, crew).await.expect("read");
    assert_eq!(node.expect("node").status, WorkspaceStatus::Frozen);
}

/// A tenant whose one principal is its admin cannot freeze an area alone:
/// the admin's own key, a second admin key of the same principal, and a
/// reviewer key it issues to itself are each the proposer under R2
/// (ADR-0009 d3; ADR-0010 R2).
#[tokio::test]
async fn a_one_admin_tenant_cannot_freeze_alone() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let second_admin = issue_with(&app, admin, Role::Admin, "alice-admin", Vec::new()).await;
    let own_reviewer = issue(&app, admin, Role::Reviewer, "alice-admin", crew).await;
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let before = journal(&store, boot.tenant_id).await.len();

    for key in [
        admin.as_str(),
        second_admin.value.as_str(),
        own_reviewer.value.as_str(),
    ] {
        let err = app
            .ratify_transition(key, crew.into(), proposal.transition_id)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    let node = store.workspace(boot.tenant_id, crew).await.expect("read");
    assert_eq!(node.expect("node").status, WorkspaceStatus::Development);
}

// -- freeze: a frozen area refuses by admission policy, never by grant
// resolution (ADR-0009 d2, d4, d5) ----------------------------------------

/// Moves `node` to `frozen` through the real verbs: the admin proposes
/// each rung and `ratifier`, a second identity with reviewer access on the
/// node, ratifies it.
async fn freeze(app: &TestApp, admin: &str, ratifier: &str, node: Uuid) {
    for rung in [WorkspaceStatus::Protected, WorkspaceStatus::Frozen] {
        let proposal = app
            .propose_transition(admin, node.into(), rung)
            .await
            .expect("a forward proposal");
        app.ratify_transition(ratifier, node.into(), proposal.transition_id)
            .await
            .expect("a second identity ratifies");
    }
}

/// Asserts `err` is `workspace.frozen` on `node` for `op`.
fn assert_frozen(err: &AppError, node: Uuid, op: FrozenOp) {
    assert!(
        matches!(
            err,
            AppError::WorkspaceFrozen { workspace_id, op: o } if *workspace_id == node && *o == op
        ),
        "{err:?}"
    );
}

/// A writer key holding writer and reader on the root reaches the crew area
/// by inheritance, a second writer holds them on the crew itself with the
/// crew as its default, and each submits with and without the header, the
/// scan's veto marker included: every one is `workspace.frozen`, before the
/// scan, and nothing is journalled or queued (ADR-0009 d5;
/// workspaces.md refusal matrix, new claim write).
#[tokio::test]
async fn a_submission_into_a_validated_workspace_is_frozen_for_every_holder_of_write_access_and_journals_nothing()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let on_crew = agent(&app, admin, "crew/agent-7", crew).await;
    let on_root = issue_with(
        &app,
        admin,
        Role::Contributor,
        "rooted",
        vec![
            grant(boot.root_workspace_id, Role::Submitter),
            grant(boot.root_workspace_id, Role::Reader),
        ],
    )
    .await;
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let outbox = store.outbox_len(boot.tenant_id);

    let attempts = [
        (&on_crew, submit_req("f1", "the canary drains first")),
        (
            &on_crew,
            submit_to("f2", "the canary drains first", by_name("crew")),
        ),
        (
            &on_crew,
            submit_into("f3", "-----BEGIN PRIVATE KEY-----", crew),
        ),
        (&on_root, submit_into("f4", "the canary drains first", crew)),
        (
            &on_root,
            submit_to("f5", "-----BEGIN PRIVATE KEY-----", by_name("crew")),
        ),
    ];
    for (key, req) in &attempts {
        let err = app.submit_memory(&key.value, req).await.unwrap_err();
        assert_frozen(&err, crew, FrozenOp::Write);
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    assert_eq!(store.outbox_len(boot.tenant_id), outbox);
    assert!(
        app.review_next(&dora.value)
            .await
            .expect("review")
            .is_none()
    );
}

/// Effective access is consulted before status: a key the area is outside
/// of is `access.not_found`, one that only reads it is
/// `access.grant_refused`, and a reader key is `access.verb_ceiling`, as
/// they would be on an open area (workspaces.md refusal matrix preamble).
#[tokio::test]
async fn a_key_without_access_to_a_validated_workspace_still_gets_its_access_refusal_first() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let elsewhere = workspace(&app, admin, "elsewhere", boot.root_workspace_id).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let outsider = agent(&app, admin, "outsider", elsewhere).await;
    let only_reads = issue_with(
        &app,
        admin,
        Role::Contributor,
        "only-reads",
        vec![grant(elsewhere, Role::Submitter), grant(crew, Role::Reader)],
    )
    .await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .submit_memory(&outsider.value, &submit_into("a1", "x", crew))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = app
        .submit_memory(&only_reads.value, &submit_into("a2", "x", crew))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::GrantRefused { workspace_id, needed_role: Role::Submitter } if workspace_id == crew
        ),
        "{err:?}"
    );
    let err = app
        .submit_memory(&reader.value, &submit_into("a3", "x", crew))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A supersession, a retirement included, of a promoted tip in an area
/// frozen since is `workspace.frozen` at step 5's last check, whether the
/// author or a reviewer proposing an edit sends it, and journals nothing;
/// the target-dependent refusals before it still answer first
/// (roles-and-keys.md supersede, step 5; ADR-0009 d5).
#[tokio::test]
async fn a_supersede_whose_target_lies_in_a_validated_workspace_is_frozen() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let open = workspace(&app, admin, "open", boot.root_workspace_id).await;
    let writer = agent(&app, admin, "crew/agent-7", crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let editor = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "eddie",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;
    let target = promoted(
        &app,
        &writer.value,
        &dora.value,
        &submit_req("s1", "the canary drains first"),
    )
    .await;
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    for (key, req) in [
        (
            &writer,
            supersede_req("s2", target, "the canary drains last"),
        ),
        (&writer, retire_req("s3", target, "no canary any more")),
        (
            &editor,
            supersede_req("s4", target, "the canary drains twice"),
        ),
    ] {
        let err = app.supersede(&key.value, &req).await.unwrap_err();
        assert_frozen(&err, crew, FrozenOp::Write);
    }

    // A body `workspace` other than the target's is answered before freeze.
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                on_similar: Default::default(),
                workspace: Some(open.into()),
                ..supersede_req("s5", target, "x")
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::WorkspaceNotTarget { .. }),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

/// A row held when its area is validated cannot be approved: the approval
/// is `workspace.frozen` before its verdict is sealed, nothing is journalled,
/// and the row stays held, visible to its author (ADR-0009 d5; workspaces.md
/// refusal matrix, promotion).
#[tokio::test]
async fn an_approval_of_a_held_row_in_a_workspace_validated_after_submission_is_frozen_and_the_row_stays_held()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "crew/agent-7", crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let id = app
        .submit_memory(&writer.value, &submit_req("h1", "the canary drains first"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let outbox = store.outbox_len(boot.tenant_id);

    let err = app
        .post_verdict(&dora.value, id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert_frozen(&err, crew, FrozenOp::Promote);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    assert_eq!(store.outbox_len(boot.tenant_id), outbox);
    let row = store
        .memory(boot.tenant_id, id)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.status, MemoryStatus::Held);
    let own = app.get_memory(&writer.value, id).await.expect("own row");
    assert_eq!(own.memory.status, MemoryStatus::Held);
}

/// No child is created under a frozen node, by id or by name, and
/// nothing is journalled; a child under a protected node is still created
/// (ADR-0009 d4; workspaces.md child-status rule).
#[tokio::test]
async fn creating_a_child_under_a_validated_workspace_is_frozen() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let committed = workspace(&app, admin, "protected", boot.root_workspace_id).await;
    let proposal = app
        .propose_transition(admin, committed.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let ratifier = issue(&app, admin, Role::Reviewer, "rita", committed).await;
    app.ratify_transition(&ratifier.value, committed.into(), proposal.transition_id)
        .await
        .expect("ratified");
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    for parent in [Reference::from(crew), by_name("crew")] {
        let err = app
            .create_workspace(admin, &name("late-child"), Some(parent), None)
            .await
            .unwrap_err();
        assert_frozen(&err, crew, FrozenOp::CreateChild);
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
    workspace(&app, admin, "child", committed).await;
}

/// The crew-metadata update is one of the three mutations a frozen area
/// admits: the workspace is pointed at a crew record, and that record's
/// charter is corrected, each journalled (ADR-0009 d5; workspaces.md crew
/// records).
#[tokio::test]
async fn a_validated_workspaces_crew_record_can_still_be_updated() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let record = metals_crew(&app, admin).await;
    freeze(&app, admin, &dora.value, crew).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let pointed = app
        .set_workspace_crew(admin, crew.into(), by_name("metals-crew"))
        .await
        .expect("a frozen area's crew is corrected");
    assert_eq!(pointed.crew_id, Some(record.crew_id));
    assert_eq!(pointed.status, WorkspaceStatus::Frozen);
    let updated = app
        .update_crew(
            admin,
            by_name("metals-crew"),
            &CrewUpdate {
                charter_uri: Some("https://crews.example.com/metals/v2.md".to_owned()),
                external_manager: None,
            },
        )
        .await
        .expect("the record stays correctable");
    let info = app
        .workspace_info(admin, Some(crew.into()))
        .await
        .expect("read");
    assert_eq!(info.crew, Some(updated));
    let types: Vec<String> = journal(&store, boot.tenant_id).await[before..]
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect();
    assert_eq!(
        types,
        [
            event_types::ADMIN_ACT,
            event_types::WORKSPACE_CREW_UPDATED,
            event_types::ADMIN_ACT,
            event_types::CREW_UPDATED
        ]
    );
}

/// Freezing is not archival: the recall and the get of a promoted claim
/// answer the same after the area is validated as before (workspaces.md,
/// frozen is not read-only-dead).
#[tokio::test]
async fn a_validated_workspace_still_serves_recall_and_get_of_its_promoted_claims() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "crew/agent-7", crew).await;
    let rhea = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let id = promoted(
        &app,
        &writer.value,
        &dora.value,
        &submit_req("r1", "the canary drains first"),
    )
    .await;
    let read = || async {
        let mut answers = Vec::new();
        for key in [&writer, &rhea] {
            let got = app.get_memory(&key.value, id).await.expect("get");
            let hits = hit_ids(&app, &key.value, "canary").await;
            answers.push((got.memory, hits));
        }
        answers
    };
    let open = read().await;
    assert!(open.iter().all(|(_, hits)| hits == &vec![id]));

    freeze(&app, admin, &dora.value, crew).await;
    assert_eq!(read().await, open);
}

/// Freezing journals only its transitions: no grant is issued, edited or
/// denied, and every key's permission epoch stays where it was
/// (ADR-0009 d2; workspaces.md permission epoch).
#[tokio::test]
async fn freezing_changes_no_grant_and_no_permission_epoch() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "crew/agent-7", crew).await;
    let dora = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dora",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;
    let access = || async {
        let mut seen = Vec::new();
        for key in [&writer, &dora] {
            let detail = app.key(admin, key.key_id.into()).await.expect("key read");
            let epoch = app
                .workspace_info(&key.value, Some(crew.into()))
                .await
                .expect("a readable node")
                .permission_epoch;
            seen.push((detail.access, epoch));
        }
        seen
    };
    let before = access().await;
    let seq = journal(&store, boot.tenant_id).await.len();

    freeze(&app, admin, &dora.value, crew).await;
    assert_eq!(access().await, before);
    let types: Vec<String> = journal(&store, boot.tenant_id).await[seq..]
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect();
    assert!(
        types
            .iter()
            .all(|t| t == event_types::WORKSPACE_STATUS_PROPOSED
                || t == event_types::WORKSPACE_STATUS_TRANSITION),
        "{types:?}"
    );
}

// -- the status read, and status events on the tail (ADR-0009 d3; ADR-0025
// d15) --------------------------------------------------------------------

/// A stored proposal as the status read serves it to a key outside the
/// proposer's own key set: the proposing key withheld (ADR-0025 d15).
fn seen_by_another(t: &oml_app::types::TransitionRecord) -> TransitionView {
    TransitionView {
        transition_id: t.transition_id,
        workspace_id: t.workspace_id,
        from: t.from,
        to: t.to,
        state: t.state,
        proposed_by_key_id: None,
        proposed_at: t.proposed_at.clone(),
        proposed_by: None,
    }
}

/// The status read serves the node's stored status, the review policy in
/// force and its live proposal, one per target status since ADR-0095 d5;
/// once it is ratified the node has moved and the read lists none until
/// the next rung is proposed (http-api.md `GET /v2/workspaces/{id}/status`;
/// workspaces.md, the status read lists only live proposals; ADR-0009 d3).
#[tokio::test]
async fn the_status_read_lists_the_live_transition_and_the_policy_in_force() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let rita = issue(&app, admin, Role::Reader, "rita", crew).await;

    let first = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let view = app
        .workspace_status(&rita.value, by_name("crew"))
        .await
        .expect("a reader reads the status");
    assert_eq!(view.workspace_id, crew);
    assert_eq!(view.status, WorkspaceStatus::Development);
    assert_eq!(
        view.policy,
        json!({
            "k": 1,
            "required_roles": ["reviewer"],
            "gates": ["scan", "tests", "impact"],
            "gates_default": true,
        })
    );
    assert_eq!(view.pending, vec![seen_by_another(&first)]);

    app.ratify_transition(&dora.value, crew.into(), first.transition_id)
        .await
        .expect("a second identity ratifies");
    let view = app
        .workspace_status(&rita.value, crew.into())
        .await
        .expect("a reader reads the status");
    assert_eq!(view.status, WorkspaceStatus::Protected);
    assert!(view.pending.is_empty(), "the ratified proposal is not live");

    let next = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Frozen)
        .await
        .expect("a proposal from the new rung");
    let view = app
        .workspace_status(&rita.value, crew.into())
        .await
        .expect("a reader reads the status");
    assert_eq!(view.pending, vec![seen_by_another(&next)]);
}

/// An admin key reads a node's pending transitions as structure, on its key
/// role, with no grant anywhere (roles-and-keys.md permission matrix,
/// footnote 6; ADR-0026 d15).
#[tokio::test]
async fn an_admin_reads_a_nodes_pending_transitions_without_any_grant() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarter = workspace(&app, admin, "q1-2027", crew).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", quarter).await;
    let bob = issue_with(&app, admin, Role::Admin, "bob-admin", Vec::new()).await;
    let proposal = app
        .propose_transition(&dora.value, quarter.into(), WorkspaceStatus::Protected)
        .await
        .expect("a reviewer proposes");

    let view = app
        .workspace_status(&bob.value, by_name("q1-2027"))
        .await
        .expect("an admin reads structure");
    assert_eq!(
        (view.workspace_id, view.status, view.pending),
        (
            quarter,
            WorkspaceStatus::Development,
            vec![seen_by_another(&proposal)]
        )
    );
    let err = app
        .workspace_status(&bob.value, Uuid::from_u128(0xDEAD).into())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
}

/// A key outside read access on the node is refused by the refusal order
/// as `access.not_found`, by id and by name alike, so the read never tells
/// it the node exists (roles-and-keys.md refusal order).
#[tokio::test]
async fn a_key_without_read_access_gets_not_found_from_the_status_read() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let outsider = issue(&app, admin, Role::Reader, "otto", other).await;
    app.propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");

    for node in [crew.into(), by_name("crew"), by_name("no-such-node")] {
        let err = app
            .workspace_status(&outsider.value, node)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
}

/// A status read serves each live proposal as the served `Transition` shape
/// (transition id, node, step, state, proposing key) and never the
/// proposer's principal or the tenant, and it names the proposing key only
/// to a key in the proposer's own key set, as the tail does: a reader of
/// the node, an admin among them, learns that a proposal waits, never which
/// key made it (workspaces.md, the status read names the proposing key only
/// to its own key set; http-api.md#events-tail; ADR-0025 d15).
#[tokio::test]
async fn a_status_read_never_names_the_proposers_principal_and_names_the_proposing_key_only_to_that_key()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dora-the-proposer",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;
    let rita = issue(&app, admin, Role::Reader, "rita", crew).await;
    let proposal = app
        .propose_transition(&dora.value, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a reviewer proposes");
    let served = |proposed_by_key_id: Option<Uuid>| TransitionView {
        transition_id: proposal.transition_id,
        workspace_id: crew,
        from: WorkspaceStatus::Development,
        to: WorkspaceStatus::Protected,
        state: TransitionState::Pending,
        proposed_by_key_id,
        proposed_at: proposal.proposed_at.clone(),
        proposed_by: proposed_by_key_id.map(|key_id| oml_app::types::ProposedBy {
            key_id,
            name: Some(dora.name.clone()),
        }),
    };

    let own = app
        .workspace_status(&dora.value, crew.into())
        .await
        .expect("the proposer reads the node");
    assert_eq!(own.pending, vec![served(Some(dora.key_id))]);

    for reader in [&rita.value, admin] {
        let view = app
            .workspace_status(reader, crew.into())
            .await
            .expect("a reader of the node");
        assert_eq!(view.pending, vec![served(None)]);
        let shown = format!("{view:?}");
        assert!(!shown.contains("dora-the-proposer"), "{shown}");
        assert!(!shown.contains(&boot.tenant_id.to_string()), "{shown}");
        assert!(!shown.contains(&dora.key_id.to_string()), "{shown}");
    }
}

/// The workspace read serves the status the row stores: `frozen` once a
/// second identity ratified the last rung, and the status read agrees
/// (ADR-0009 d1, d3; ADR-0025 d14).
#[tokio::test]
async fn the_workspace_read_serves_validated_after_ratification() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "dora",
        vec![grant(crew, Role::Reviewer), grant(crew, Role::Reader)],
    )
    .await;

    freeze(&app, admin, &dora.value, crew).await;
    let info = app
        .workspace_info(&dora.value, Some(crew.into()))
        .await
        .expect("a readable node");
    assert_eq!(info.workspace.status, WorkspaceStatus::Frozen);
    let view = app
        .workspace_status(&dora.value, crew.into())
        .await
        .expect("a readable node");
    assert_eq!(view.status, info.workspace.status);
    assert!(view.pending.is_empty());
}

/// The tail shows `workspace.status_proposed` and
/// `workspace.status_transition` to a key that reads the node, judged on the
/// payload's `workspace_id`, and neither to a key that does not
/// (http-api.md#events-tail; event-catalog.md; ADR-0025 d15).
#[tokio::test]
async fn a_reader_of_the_node_sees_status_proposed_and_status_transition_on_the_tail_and_a_non_reader_sees_neither()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let rita = issue(&app, admin, Role::Reader, "rita", crew).await;
    let otto = issue(&app, admin, Role::Reader, "otto", other).await;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let proposal = app
        .propose_transition(admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    app.ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .expect("ratified");

    let status_events = |page: oml_app::types::TailPage| -> Vec<(String, Value)> {
        page.events
            .into_iter()
            .filter(|e| e.event.envelope.event_type.starts_with("workspace.status_"))
            .map(|e| (e.event.envelope.event_type.clone(), e.payload))
            .collect()
    };
    let seen = status_events(
        app.tail_events(&rita.value, None, 0, 100)
            .await
            .expect("tail"),
    );
    let types: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        types,
        [
            event_types::WORKSPACE_STATUS_PROPOSED,
            event_types::WORKSPACE_STATUS_TRANSITION
        ]
    );
    for (_, payload) in &seen {
        assert_eq!(payload["workspace_id"], json!(crew.to_string()));
        assert_eq!(
            payload["transition_id"],
            json!(proposal.transition_id.to_string())
        );
    }

    let unseen = status_events(
        app.tail_events(&otto.value, None, 0, 100)
            .await
            .expect("tail"),
    );
    assert!(unseen.is_empty(), "{unseen:?}");
}

/// A chain holding status proposals and their ratifications, both rungs,
/// verifies end to end with the domain procedure (chain-format.md; ADR-0009
/// d3).
#[tokio::test]
async fn the_chain_with_transition_events_verifies() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = issue(&app, admin, Role::Reviewer, "dora", crew).await;

    freeze(&app, admin, &dora.value, crew).await;
    let events = journal(&store, boot.tenant_id).await;
    let count = |t: &str| events.iter().filter(|e| e.envelope.event_type == t).count();
    assert_eq!(count(event_types::WORKSPACE_STATUS_PROPOSED), 2);
    assert_eq!(count(event_types::WORKSPACE_STATUS_TRANSITION), 2);

    let head = app.verify_chain(admin).await.expect("the chain verifies");
    assert_eq!(head.seq, events.last().expect("a chain").envelope.seq);
    let keys = KeySet::new(vec![SigningKey::from_bytes(&TEST_SEED).verifying_key()]);
    verify_chain(&events, &keys, None).expect("the domain procedure verifies it");
}

// ---------------------------------------------------------------------------
// A claim edge proposed between a use-case's reads and its commit
// ---------------------------------------------------------------------------

/// A pending edge `src -> dst` in `tenant`, proposed by `proposer`.
fn pending_edge(tenant: Uuid, proposer: &IssuedKey, src: Uuid, dst: Uuid) -> ClaimEdgeRecord {
    ClaimEdgeRecord {
        edge_id: Uuid::from_u128(0xED6E_0000_0000_0000_0000_0000_0000_0001),
        tenant_id: tenant,
        src_artifact_id: src,
        dst_artifact_id: dst,
        label: "acme:supports".to_owned(),
        state: EdgeState::Pending,
        proposer_key_id: proposer.key_id,
        proposer_principal: proposer.principal.clone(),
        ratifier_key_id: None,
        // Stamped with the proposal event's at when it is committed.
        created_at: EventTime::parse("2026-10-29T12:00:00.000000Z").expect("a fixed-width time"),
        proposer_person: None,
    }
}

/// Arms `store` to commit `claim_edge.proposed` for `edge` just before the
/// next head read: another writer's proposal landing between a use-case's
/// earlier reads and its head read.
fn propose_before_next_head(store: &MemStore, edge: ClaimEdgeRecord) {
    store.commit_before_next_head(move |head| {
        let head = head.expect("the tenant's chain");
        let edge = ClaimEdgeRecord {
            created_at: head.envelope.at.clone(),
            ..edge
        };
        let draft = EventDraft {
            tenant_id: edge.tenant_id,
            event_id: Uuid::from_u128(0xED6E_0000_0000_0000_0000_0000_0000_00EE),
            event_type: event_types::CLAIM_EDGE_PROPOSED.to_owned(),
            principal: edge.proposer_principal.clone(),
            api_key_id: Some(edge.proposer_key_id),
            at: head.envelope.at.clone(),
            payload: json!({
                "edge_id": edge.edge_id.to_string(),
                "src_artifact_id": edge.src_artifact_id.to_string(),
                "dst_artifact_id": edge.dst_artifact_id.to_string(),
                "label": edge.label,
                "proposer_key_id": edge.proposer_key_id.to_string(),
            }),
        };
        let envelope = next_envelope(Some(head), draft).expect("a lawful draft");
        let event = sign(envelope, &SigningKey::from_bytes(&TEST_SEED)).expect("signing");
        CommitRequest {
            outbox: OutboxRow {
                event_id: event.envelope.event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            event,
            fold: MetadataFold::ClaimEdgeProposed(edge),
            idempotency: None,
            ceiling: None,
            written: None,
        }
    });
}

/// The stored lineage principals of `memory_id`.
async fn stored_principals(store: &MemStore, tenant: Uuid, memory_id: Uuid) -> Vec<String> {
    store
        .memory(tenant, memory_id)
        .await
        .expect("read")
        .expect("the row")
        .lineage_principals
}

#[tokio::test]
async fn a_claim_edge_proposed_between_a_verdicts_reviewer_check_and_its_commit_never_promotes_past_a_reviewer_it_puts_in_the_lineage()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = issue(&app, admin, Role::Submitter, "alice", crew).await;
    let bob_writer = issue(&app, admin, Role::Submitter, "bob", crew).await;
    let bob_reviewer = issue(&app, admin, Role::Reviewer, "bob", crew).await;
    let pat = issue(&app, admin, Role::Reviewer, "pat", crew).await;
    let a = app
        .submit_memory(&alice.value, &submit_req("edge-a", "alice's fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let b = app
        .submit_memory(&bob_writer.value, &submit_req("edge-b", "bob's fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;

    // The edge joins bob's row to alice's while bob's verdict is in flight.
    propose_before_next_head(&store, pending_edge(boot.tenant_id, &pat, a, b));
    let err = app
        .post_verdict(&bob_reviewer.value, a, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
        ),
        "the reviewer the edge put in the lineage is refused: {err:?}"
    );
    let row = store
        .memory(boot.tenant_id, a)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.status, MemoryStatus::Held, "the row is not promoted");
    assert!(row.lineage_principals.contains(&"bob".to_owned()));
}

#[tokio::test]
async fn a_claim_edge_proposed_on_an_ancestor_between_a_captures_ancestor_read_and_its_commit_reaches_the_captured_rows_closure()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = issue(&app, admin, Role::Submitter, "alice", crew).await;
    let bob = issue(&app, admin, Role::Submitter, "bob", crew).await;
    let carol = agent(&app, admin, "carol", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = issue(&app, admin, Role::Reviewer, "pat", crew).await;
    let a = promoted(
        &app,
        &alice.value,
        &dana.value,
        &submit_req("anc-a", "alice's fact"),
    )
    .await;
    let b = app
        .submit_memory(&bob.value, &submit_req("anc-b", "bob's fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;

    propose_before_next_head(&store, pending_edge(boot.tenant_id, &pat, a, b));
    let d = app
        .submit_memory(
            &carol.value,
            &SubmitRequest {
                on_similar: Default::default(),
                derives_from: vec![a],
                ..submit_req("anc-d", "carol builds on alice")
            },
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let principals = stored_principals(&store, boot.tenant_id, d).await;
    assert!(
        principals.contains(&"bob".to_owned()),
        "the captured row holds the author the edge joined to its ancestor: {principals:?}"
    );
}

#[tokio::test]
async fn a_claim_edge_proposed_on_a_target_between_a_supersedes_target_read_and_its_commit_reaches_the_successors_closure()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let carol = agent(&app, admin, "carol", crew).await;
    let bob = issue(&app, admin, Role::Submitter, "bob", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = issue(&app, admin, Role::Reviewer, "pat", crew).await;
    let target = promoted(
        &app,
        &carol.value,
        &dana.value,
        &submit_req("sup-t", "carol's fact"),
    )
    .await;
    let b = app
        .submit_memory(&bob.value, &submit_req("sup-b", "bob's fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;

    propose_before_next_head(&store, pending_edge(boot.tenant_id, &pat, target, b));
    let successor = app
        .supersede(
            &carol.value,
            &supersede_req("sup-s", target, "carol's revised fact"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    let principals = stored_principals(&store, boot.tenant_id, successor).await;
    assert!(
        principals.contains(&"bob".to_owned()),
        "the successor holds the author the edge joined to its target: {principals:?}"
    );
}

// ---------------------------------------------------------------------------
// Proposing a claim edge (ADR-0008 d5; ADR-0012; ADR-0021 d5)
// ---------------------------------------------------------------------------

/// A reviewer-role key holding reviewer and reader on `node`: the key that
/// proposes an edge between two of the node's versions (workspaces.md, edge
/// authority).
async fn curator(app: &TestApp, admin: &str, principal: &str, node: Uuid) -> IssuedKey {
    issue_with(
        app,
        admin,
        Role::Reviewer,
        principal,
        vec![grant(node, Role::Reviewer), grant(node, Role::Reader)],
    )
    .await
}

fn edge_req(from: Uuid, to: Uuid, label: &str) -> ProposeClaimEdge {
    ProposeClaimEdge {
        from_artifact_id: from,
        to_artifact_id: to,
        label: label.to_owned(),
    }
}

#[tokio::test]
async fn a_reviewer_proposes_a_claim_edge_and_it_is_journalled_pending_as_claim_edge_proposed() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let bob = agent(&app, admin, "bob", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("prop-a", "a")).await;
    let b = promoted(&app, &bob.value, &dana.value, &submit_req("prop-b", "b")).await;

    let outcome = app
        .propose_claim_edge(&pat.value, &edge_req(a, b, "acme:supports"), None)
        .await
        .expect("propose");
    assert!(!outcome.replayed);
    let proposal = outcome.proposal;
    assert_eq!(
        serde_json::to_value(&proposal).expect("serializes"),
        json!({
            "edge_id": proposal.edge_id.to_string(),
            "from_artifact_id": a.to_string(),
            "to_artifact_id": b.to_string(),
            "label": "acme:supports",
            "state": "pending",
            "proposer_key_id": pat.key_id.to_string(),
            "ratifier_key_id": null,
        }),
        "the stored response is openapi.yaml's ClaimEdge, nothing more"
    );

    let edge = store
        .claim_edge(boot.tenant_id, proposal.edge_id)
        .await
        .expect("read")
        .expect("the edge is stored");
    assert_eq!(edge.state, EdgeState::Pending);
    assert_eq!((edge.src_artifact_id, edge.dst_artifact_id), (a, b));
    assert_eq!(edge.label, "acme:supports");
    assert_eq!(edge.proposer_key_id, pat.key_id);
    assert_eq!(edge.proposer_principal, "pat");
    assert_eq!(edge.ratifier_key_id, None);

    let events = journal(&store, boot.tenant_id).await;
    let last = &events.last().expect("the chain").envelope;
    assert_eq!(last.event_type, event_types::CLAIM_EDGE_PROPOSED);
    assert_eq!(last.api_key_id, Some(pat.key_id));
    assert_eq!(
        last.payload,
        json!({
            "edge_id": proposal.edge_id.to_string(),
            "src_artifact_id": a.to_string(),
            "dst_artifact_id": b.to_string(),
            "label": "acme:supports",
            "proposer_key_id": pat.key_id.to_string(),
            "proposer_person": "pat",
        }),
        "the event-catalog payload, nothing more"
    );
}

#[tokio::test]
async fn a_writer_key_proposing_a_claim_edge_is_refused_access_verb_ceiling() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let a = held(
        &app,
        &alice.value,
        &submit_req("ceil-a", "the fact of ceil-a"),
    )
    .await;
    let b = held(
        &app,
        &alice.value,
        &submit_req("ceil-b", "the fact of ceil-b"),
    )
    .await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .propose_claim_edge(&alice.value, &edge_req(a, b, "acme:supports"), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::VerbCeiling {
                role: Role::Contributor,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn a_reviewer_without_reviewer_on_either_endpoints_workspace_is_refused_access_grant_refused()
{
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = workspace(&app, admin, "other", boot.root_workspace_id).await;
    let alice = agent(&app, admin, "alice", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("gr-a", "a")).await;
    let b = promoted(&app, &alice.value, &dana.value, &submit_req("gr-b", "b")).await;
    // Reader on the endpoints' workspace, reviewer only elsewhere.
    let rhea = issue_with(
        &app,
        admin,
        Role::Reviewer,
        "rhea",
        vec![grant(crew, Role::Reader), grant(other, Role::Reviewer)],
    )
    .await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .propose_claim_edge(&rhea.value, &edge_req(a, b, "acme:supports"), None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::GrantRefused {
                workspace_id,
                needed_role: Role::Reviewer,
            } if workspace_id == crew
        ),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn an_endpoint_outside_the_keys_read_scope_answers_access_not_found_as_an_absent_one_does() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let elsewhere = workspace(&app, admin, "elsewhere", boot.root_workspace_id).await;
    let alice = agent(&app, admin, "alice", crew).await;
    let erin = agent(&app, admin, "erin", elsewhere).await;
    let eve = issue(&app, admin, Role::Reviewer, "eve", elsewhere).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("scope-a", "a")).await;
    // Promoted, but in a workspace where pat holds no reader.
    let unseen = promoted(&app, &erin.value, &eve.value, &submit_req("scope-u", "u")).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let outside = app
        .propose_claim_edge(&pat.value, &edge_req(a, unseen, "acme:supports"), None)
        .await
        .unwrap_err();
    let absent = app
        .propose_claim_edge(
            &pat.value,
            &edge_req(a, Uuid::from_u128(0xAB5E_0000), "acme:supports"),
            None,
        )
        .await
        .unwrap_err();
    let outside_from = app
        .propose_claim_edge(&pat.value, &edge_req(unseen, a, "acme:supports"), None)
        .await
        .unwrap_err();
    for err in [&outside, &absent, &outside_from] {
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn a_replayed_idempotency_key_answers_the_first_proposal_and_journals_once() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("idem-a", "a")).await;
    let b = promoted(&app, &alice.value, &dana.value, &submit_req("idem-b", "b")).await;
    let req = edge_req(a, b, "acme:supports");

    let first = app
        .propose_claim_edge(&pat.value, &req, Some("edge-1"))
        .await
        .expect("propose");
    let after_first = journal(&store, boot.tenant_id).await.len();
    let replay = app
        .propose_claim_edge(&pat.value, &req, Some("edge-1"))
        .await
        .expect("replay");
    assert!(!first.replayed);
    assert!(replay.replayed);
    assert_eq!(replay.proposal, first.proposal);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), after_first);

    let err = app
        .propose_claim_edge(&pat.value, &edge_req(b, a, "acme:supports"), Some("edge-1"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::IdempotencyDigestMismatch),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), after_first);
}

/// The held row derives from `c`, which the edge connects to bob's promoted
/// `b`: the edge widens the closure of every row that reaches `c`, so bob
/// is in the held row's lineage once it is proposed.
#[tokio::test]
async fn a_pending_edge_refuses_a_verdict_on_a_held_row_deriving_from_an_endpoint_by_the_other_endpoints_author_with_review_author_in_lineage()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let carol = agent(&app, admin, "carol", crew).await;
    let bob_writer = agent(&app, admin, "bob", crew).await;
    let bob_reviewer = issue(&app, admin, Role::Reviewer, "bob", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let c = promoted(&app, &carol.value, &dana.value, &submit_req("verd-c", "c")).await;
    let b = promoted(
        &app,
        &bob_writer.value,
        &dana.value,
        &submit_req("verd-b", "b"),
    )
    .await;
    let a = held(
        &app,
        &alice.value,
        &SubmitRequest {
            on_similar: Default::default(),
            derives_from: vec![c],
            ..submit_req("verd-a", "the fact of verd-a")
        },
    )
    .await;

    app.propose_claim_edge(&pat.value, &edge_req(b, c, "acme:supports"), None)
        .await
        .expect("propose");
    let err = app
        .post_verdict(&bob_reviewer.value, a, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Verdict(oml_app::domain::VerdictError::PrincipalInLineage(_))
        ),
        "the author the pending edge joined is refused R2: {err:?}"
    );
    let row = store
        .memory(boot.tenant_id, a)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.status, MemoryStatus::Held);
}

#[tokio::test]
async fn review_next_never_serves_a_held_row_deriving_from_an_endpoint_to_the_author_of_the_other_endpoint()
 {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let carol = agent(&app, admin, "carol", crew).await;
    let bob_writer = agent(&app, admin, "bob", crew).await;
    let bob_reviewer = issue(&app, admin, Role::Reviewer, "bob", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let c = promoted(&app, &carol.value, &dana.value, &submit_req("queue-c", "c")).await;
    let b = promoted(
        &app,
        &bob_writer.value,
        &dana.value,
        &submit_req("queue-b", "b"),
    )
    .await;
    let a = held(
        &app,
        &alice.value,
        &SubmitRequest {
            on_similar: Default::default(),
            derives_from: vec![c],
            ..submit_req("queue-a", "the fact of queue-a")
        },
    )
    .await;

    let served = app
        .review_next(&bob_reviewer.value)
        .await
        .expect("review next")
        .map(|m| m.memory.memory_id);
    assert_eq!(
        served,
        Some(a),
        "before the edge alice's row is bob's to review"
    );

    app.propose_claim_edge(&pat.value, &edge_req(b, c, "acme:supports"), None)
        .await
        .expect("propose");
    let served = app
        .review_next(&bob_reviewer.value)
        .await
        .expect("review next")
        .map(|m| m.memory.memory_id);
    assert_eq!(served, None, "the edge put bob in alice's row's lineage");
}

/// Another author's row is in a key's read scope only once promoted
/// (roles-and-keys.md footnote 5; `App::readable`): a held, rejected,
/// demoted or erased one in a workspace where the key holds reviewer and
/// reader answers as an absent row does, and journals nothing.
#[tokio::test]
async fn another_authors_held_rejected_demoted_or_erased_endpoint_answers_access_not_found() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let seen = promoted(&app, &alice.value, &dana.value, &submit_req("st-p", "p")).await;
    let held_row = held(&app, &alice.value, &submit_req("st-h", "h")).await;
    let rejected = held(&app, &alice.value, &submit_req("st-r", "r")).await;
    app.post_verdict(&dana.value, rejected, Verdict::Reject, Some("no"))
        .await
        .expect("reject");
    // This build journals no demotion or erasure: the store stands them in.
    let demoted = promoted(&app, &alice.value, &dana.value, &submit_req("st-d", "d")).await;
    store.set_status(boot.tenant_id, demoted, MemoryStatus::Demoted);
    let erased = promoted(&app, &alice.value, &dana.value, &submit_req("st-e", "e")).await;
    store.set_status(boot.tenant_id, erased, MemoryStatus::Erased);
    let before = journal(&store, boot.tenant_id).await.len();

    for row in [held_row, rejected, demoted, erased] {
        for req in [
            edge_req(seen, row, "acme:supports"),
            edge_req(row, seen, "acme:supports"),
        ] {
            let err = app
                .propose_claim_edge(&pat.value, &req, None)
                .await
                .unwrap_err();
            assert!(matches!(err, AppError::NotFound), "{row}: {err:?}");
        }
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn an_oml_about_proposal_is_refused_request_validation_and_journals_nothing() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("about-a", "a")).await;
    let b = promoted(&app, &alice.value, &dana.value, &submit_req("about-b", "b")).await;
    let before = journal(&store, boot.tenant_id).await.len();

    let err = app
        .propose_claim_edge(&pat.value, &edge_req(a, b, "oml:about"), Some("about-1"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::ClaimEdgeLabel {
                field: EdgeField::Label,
                reason: LabelRefusal::AboutNotBuilt,
            }
        ),
        "{err:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

// ---------------------------------------------------------------------------
// Claim-edge ratification: R2 and the cycle refusal (ADR-0012, ADR-0021 d5)
// ---------------------------------------------------------------------------

/// A promoted term whose `claim_key` is `curie`, written by `writer` and
/// approved by `reviewer` (ADR-0021 d2: a term's claim_key is its CURIE).
async fn term(app: &TestApp, writer: &str, reviewer: &str, idem: &str, curie: &str) -> Uuid {
    promoted(
        app,
        writer,
        reviewer,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::Term,
            claim_key: Some(curie.to_owned()),
            ..submit_req(idem, &format!("{curie}: a term"))
        },
    )
    .await
}

/// The id `propose_claim_edge` gave a proposal of `src -> dst` under `label`.
async fn proposed(app: &TestApp, proposer: &str, src: Uuid, dst: Uuid, label: &str) -> Uuid {
    app.propose_claim_edge(proposer, &edge_req(src, dst, label), None)
        .await
        .expect("propose")
        .proposal
        .edge_id
}

/// Commits `claim_edge.proposed` for `edge` on the tenant's head, as another
/// writer would: the edge a label no standalone proposal admits needs, such
/// as `oml:replaced_by`, declared only inside a deprecation (ADR-0021 d3).
async fn commit_pending_edge(store: &MemStore, edge: ClaimEdgeRecord, event_id: u128) {
    let head_seq = store
        .chain_head(edge.tenant_id)
        .await
        .expect("head")
        .expect("the tenant's chain")
        .seq;
    let head = store
        .events_range(edge.tenant_id, head_seq, 1)
        .await
        .expect("read")
        .pop()
        .expect("the head event");
    let edge = ClaimEdgeRecord {
        created_at: head.envelope.at.clone(),
        ..edge
    };
    let draft = EventDraft {
        tenant_id: edge.tenant_id,
        event_id: Uuid::from_u128(event_id),
        event_type: event_types::CLAIM_EDGE_PROPOSED.to_owned(),
        principal: edge.proposer_principal.clone(),
        api_key_id: Some(edge.proposer_key_id),
        at: head.envelope.at.clone(),
        payload: json!({
            "edge_id": edge.edge_id.to_string(),
            "src_artifact_id": edge.src_artifact_id.to_string(),
            "dst_artifact_id": edge.dst_artifact_id.to_string(),
            "label": edge.label,
            "proposer_key_id": edge.proposer_key_id.to_string(),
        }),
    };
    let envelope = next_envelope(Some(&head), draft).expect("a lawful draft");
    let event = sign(envelope, &SigningKey::from_bytes(&TEST_SEED)).expect("signing");
    store
        .commit(CommitRequest {
            outbox: OutboxRow {
                event_id: event.envelope.event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            event,
            fold: MetadataFold::ClaimEdgeProposed(edge),
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
        .expect("commit the pending edge");
}

/// The tenant's journalled `review.ratify` events.
async fn ratifications(store: &MemStore, tenant: Uuid) -> Vec<SignedEnvelope> {
    journal(store, tenant)
        .await
        .into_iter()
        .filter(|e| e.envelope.event_type == event_types::REVIEW_RATIFY)
        .collect()
}

/// A tenant with two promoted claims by alice and bob, a pending
/// `acme:supports` edge between them proposed by pat, and the keys around
/// it.
struct EdgeFixture {
    store: MemStore,
    app: TestApp,
    boot: BootstrapResult,
    crew: Uuid,
    alice: IssuedKey,
    bob: IssuedKey,
    pat: IssuedKey,
    a: Uuid,
    b: Uuid,
    edge_id: Uuid,
}

async fn edge_fixture() -> EdgeFixture {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let bob = agent(&app, admin, "bob", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let a = promoted(&app, &alice.value, &dana.value, &submit_req("rat-a", "a")).await;
    let b = promoted(&app, &bob.value, &dana.value, &submit_req("rat-b", "b")).await;
    let edge_id = proposed(&app, &pat.value, a, b, "acme:supports").await;
    EdgeFixture {
        store,
        app,
        boot,
        crew,
        alice,
        bob,
        pat,
        a,
        b,
        edge_id,
    }
}

/// The sorted closure a ratification of an edge between `a` and `b` checks,
/// digested as `review.ratify` journals it: SHA-256 over the RFC 8785 JSON
/// of its principals and key ids, each sorted.
fn closure_digest(principals: &[&str], key_ids: &[Uuid]) -> String {
    let mut principals: Vec<String> = principals.iter().map(|p| (*p).to_owned()).collect();
    principals.sort();
    let mut key_ids: Vec<String> = key_ids.iter().map(ToString::to_string).collect();
    key_ids.sort();
    let doc = json!({ "principals": principals, "key_ids": key_ids });
    sha256_digest_string(&canonical_bytes(&doc).expect("jcs"))
}

#[tokio::test]
async fn a_second_reviewer_ratifies_a_pending_edge_and_review_ratify_names_it_with_subject_kind_claim_edge()
 {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;

    let outcome = f
        .app
        .ratify_claim_edge(&rita.value, f.edge_id, Some("rat-1"))
        .await
        .expect("ratify");
    assert!(!outcome.replayed);
    assert_eq!(
        serde_json::to_value(&outcome.edge).expect("serializes"),
        json!({
            "edge_id": f.edge_id.to_string(),
            "from_artifact_id": f.a.to_string(),
            "to_artifact_id": f.b.to_string(),
            "label": "acme:supports",
            "state": "ratified",
            "proposer_key_id": f.pat.key_id.to_string(),
            "ratifier_key_id": rita.key_id.to_string(),
        }),
        "the response is openapi.yaml's ClaimEdge, ratified"
    );

    let edge = f
        .store
        .claim_edge(f.boot.tenant_id, f.edge_id)
        .await
        .expect("read")
        .expect("the edge");
    assert_eq!(edge.state, EdgeState::Ratified);
    assert_eq!(edge.ratifier_key_id, Some(rita.key_id));

    let events = journal(&f.store, f.boot.tenant_id).await;
    let last = &events.last().expect("the chain").envelope;
    assert_eq!(last.event_type, event_types::REVIEW_RATIFY);
    assert_eq!(outcome.journal_seq, Some(last.seq));
    assert_eq!(last.api_key_id, Some(rita.key_id));
    assert_eq!(last.principal, "rita");
    assert_eq!(
        last.payload,
        json!({
            "subject_kind": "claim_edge",
            "artifact_id": null,
            "version": null,
            "edge_id": f.edge_id.to_string(),
            "verdict_event_ids": [],
            "ratifier_key_id": rita.key_id.to_string(),
            "same_user": false,
            "policy_snapshot": {
                "k": 1,
                "required_roles": ["reviewer"],
                "independence_axis": "principal",
                "human_required": false,
            },
            "lineage_closure_digest": closure_digest(
                &["alice", "bob"],
                &[f.alice.key_id, f.bob.key_id],
            ),
        }),
        "the event-catalog payload, nothing more"
    );

    // The same Idempotency-Key replays the record and journals nothing.
    let replay = f
        .app
        .ratify_claim_edge(&rita.value, f.edge_id, Some("rat-1"))
        .await
        .expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.edge, outcome.edge);
    assert_eq!(
        replay.journal_seq, None,
        "the record holds the ClaimEdge alone"
    );
    assert_eq!(
        journal(&f.store, f.boot.tenant_id).await.len(),
        events.len()
    );
}

/// `review.*` and `claim_edge.*` have no key on the events tail
/// (http-api.md#events-tail, the per-family table; `tail_visible`): no key
/// is served the proposal or the ratification, the proposer's and the
/// ratifier's own keys included, while the endpoints' promotions stay on
/// the tail.
#[tokio::test]
async fn claim_edge_proposed_and_an_edges_review_ratify_never_appear_on_the_events_tail() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;
    f.app
        .ratify_claim_edge(&rita.value, f.edge_id, None)
        .await
        .expect("ratify");
    let reader = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    // Both events are in the chain, so their absence below is the tail's.
    let journalled: Vec<String> = journal(&f.store, f.boot.tenant_id)
        .await
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect();
    for edge_event in [event_types::CLAIM_EDGE_PROPOSED, event_types::REVIEW_RATIFY] {
        assert!(
            journalled.iter().any(|t| t == edge_event),
            "{edge_event} is journalled"
        );
    }

    for key in [&f.pat, &rita, &reader] {
        let tail = f
            .app
            .tail_events(&key.value, Some(by_name("crew")), 0, 1000)
            .await
            .expect("tail");
        let types: Vec<&str> = tail
            .events
            .iter()
            .map(|e| e.event.envelope.event_type.as_str())
            .collect();
        assert!(
            types.contains(&event_types::LIFECYCLE_PROMOTE),
            "{}: the endpoints' promotions are on the tail: {types:?}",
            key.principal
        );
        assert!(
            !types
                .iter()
                .any(|t| t.starts_with("claim_edge.") || t.starts_with("review.")),
            "{}: no claim_edge.* or review.* event: {types:?}",
            key.principal
        );
        assert_eq!(
            tail.next_after_seq, tail.head_seq,
            "the scan reached the ratification"
        );
    }
}

#[tokio::test]
async fn the_proposers_own_key_is_refused_review_ratifier_is_proposer() {
    let f = edge_fixture().await;
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    let err = f
        .app
        .ratify_claim_edge(&f.pat.value, f.edge_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn another_key_of_the_proposers_principal_is_refused_review_ratifier_is_proposer() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let pat_again = curator(&f.app, admin, "pat", f.crew).await;
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    let err = f
        .app
        .ratify_claim_edge(&pat_again.value, f.edge_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn a_ratifier_who_authored_either_endpoint_is_refused_review_author_in_lineage() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    // Reviewer keys of each endpoint's author: alice wrote the source, bob
    // the target.
    let alice_reviewer = curator(&f.app, admin, "alice", f.crew).await;
    let bob_reviewer = curator(&f.app, admin, "bob", f.crew).await;
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    for ratifier in [&alice_reviewer, &bob_reviewer] {
        let err = f
            .app
            .ratify_claim_edge(&ratifier.value, f.edge_id, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::AuthorInLineage),
            "{}: {err:?}",
            ratifier.principal
        );
    }
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn a_service_key_is_refused_claim_edge_ratify_with_access_verb_ceiling_even_for_an_unknown_edge()
 {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let repair = f
        .app
        .issue_key(
            admin,
            &IssueKeyRequest {
                used_by: Some(UsedBy::Service),
                ..issue_req(
                    Role::Reviewer,
                    "reconciler",
                    vec![grant(f.crew, Role::Reviewer), grant(f.crew, Role::Reader)],
                )
            },
        )
        .await
        .expect("issue a service key");
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    for edge_id in [f.edge_id, Uuid::from_u128(0xDEAD)] {
        let err = f
            .app
            .ratify_claim_edge(&repair.value, edge_id, None)
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                AppError::VerbCeiling {
                    role: Role::Reviewer,
                    verb: "claim_edge.ratify",
                }
            ),
            "refused before the edge is looked up: {err:?}"
        );
    }
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn an_unknown_edge_id_answers_access_not_found() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;
    // An edge whose endpoints rita cannot read answers as an absent one.
    let elsewhere = workspace(&f.app, admin, "elsewhere", f.boot.root_workspace_id).await;
    let outsider = curator(&f.app, admin, "otto", elsewhere).await;
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    let err = f
        .app
        .ratify_claim_edge(&rita.value, Uuid::from_u128(0xDEAD), None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let err = f
        .app
        .ratify_claim_edge(&outsider.value, f.edge_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);
}

/// A tenant with three promoted terms, `acme:x`, `acme:y` and `acme:z`,
/// a proposer pat and two ratifiers, rita and ruth.
struct TermFixture {
    store: MemStore,
    app: TestApp,
    boot: BootstrapResult,
    pat: IssuedKey,
    rita: IssuedKey,
    ruth: IssuedKey,
    x: Uuid,
    y: Uuid,
    z: Uuid,
}

async fn term_fixture() -> TermFixture {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let alice = agent(&app, admin, "alice", crew).await;
    let dana = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let pat = curator(&app, admin, "pat", crew).await;
    let rita = curator(&app, admin, "rita", crew).await;
    let ruth = curator(&app, admin, "ruth", crew).await;
    let x = term(&app, &alice.value, &dana.value, "t-x", "acme:x").await;
    let y = term(&app, &alice.value, &dana.value, "t-y", "acme:y").await;
    let z = term(&app, &alice.value, &dana.value, "t-z", "acme:z").await;
    TermFixture {
        store,
        app,
        boot,
        pat,
        rita,
        ruth,
        x,
        y,
        z,
    }
}

fn is_cycle_refused(err: &AppError, label: OmlLabel) -> bool {
    matches!(err, AppError::CycleRefused(refused) if refused.label == label)
}

#[tokio::test]
async fn ratifying_an_is_a_edge_that_closes_a_cycle_is_refused_vocab_cycle_refused_and_journals_nothing()
 {
    let t = term_fixture().await;
    let xy = proposed(&t.app, &t.pat.value, t.x, t.y, "oml:is_a").await;
    let yz = proposed(&t.app, &t.pat.value, t.y, t.z, "oml:is_a").await;
    let zx = proposed(&t.app, &t.pat.value, t.z, t.x, "oml:is_a").await;
    t.app
        .ratify_claim_edge(&t.rita.value, xy, None)
        .await
        .expect("x is_a y");
    t.app
        .ratify_claim_edge(&t.rita.value, yz, None)
        .await
        .expect("y is_a z");
    let before = journal(&t.store, t.boot.tenant_id).await.len();

    let err = t
        .app
        .ratify_claim_edge(&t.ruth.value, zx, Some("cycle-1"))
        .await
        .unwrap_err();
    assert!(is_cycle_refused(&err, OmlLabel::IsA), "{err:?}");
    assert_eq!(journal(&t.store, t.boot.tenant_id).await.len(), before);
    let edge = t
        .store
        .claim_edge(t.boot.tenant_id, zx)
        .await
        .expect("read")
        .expect("the edge");
    assert_eq!(edge.state, EdgeState::Pending, "the refused edge waits");
}

#[tokio::test]
async fn a_pending_successor_or_about_edge_is_never_ratified_apart_from_its_deprecation_and_journals_nothing()
 {
    let t = term_fixture().await;
    let cases = [
        (
            0xED6E_0000_0000_0000_0000_0000_0000_0101_u128,
            OmlLabel::ReplacedBy,
            LabelRefusal::SuccessorOutsideDeprecation,
        ),
        (
            0xED6E_0000_0000_0000_0000_0000_0000_0102,
            OmlLabel::Consider,
            LabelRefusal::SuccessorOutsideDeprecation,
        ),
        (
            0xED6E_0000_0000_0000_0000_0000_0000_0103,
            OmlLabel::About,
            LabelRefusal::AboutNotBuilt,
        ),
    ];
    for (n, (edge_id, label, _)) in cases.iter().enumerate() {
        let edge = ClaimEdgeRecord {
            edge_id: Uuid::from_u128(*edge_id),
            label: label.as_str().to_owned(),
            ..pending_edge(t.boot.tenant_id, &t.pat, t.x, t.y)
        };
        commit_pending_edge(&t.store, edge, 0xEE01 + n as u128).await;
    }
    let before = journal(&t.store, t.boot.tenant_id).await.len();

    for (edge_id, label, reason) in cases {
        let edge_id = Uuid::from_u128(edge_id);
        let err = t
            .app
            .ratify_claim_edge(&t.rita.value, edge_id, Some(label.as_str()))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                AppError::ClaimEdgeLabel { field: EdgeField::Label, reason: refused }
                    if *refused == reason
            ),
            "{label:?}: {err:?}"
        );
        let edge = t
            .store
            .claim_edge(t.boot.tenant_id, edge_id)
            .await
            .expect("read")
            .expect("the edge");
        assert_eq!(edge.state, EdgeState::Pending, "{label:?} waits");
    }
    assert_eq!(journal(&t.store, t.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn an_is_a_proposal_between_two_terms_whose_claim_keys_are_not_curies_is_refused_request_validation_and_journals_nothing()
 {
    let t = term_fixture().await;
    let store = &t.store;
    let admin = &t.boot.admin_key.value;
    let crew = store
        .memory(t.boot.tenant_id, t.x)
        .await
        .expect("read")
        .expect("x")
        .workspace_id;
    let alice = agent(&t.app, admin, "alice-2", crew).await;
    let dana = issue(&t.app, admin, Role::Reviewer, "dana-2", crew).await;
    let plain = term(&t.app, &alice.value, &dana.value, "t-plain", "claim-plain").await;
    let before = journal(store, t.boot.tenant_id).await.len();

    for (from, to, field) in [(plain, t.x, EdgeField::From), (t.x, plain, EdgeField::To)] {
        for label in [OmlLabel::IsA, OmlLabel::PartOf] {
            let err = t
                .app
                .propose_claim_edge(&t.pat.value, &edge_req(from, to, label.as_str()), None)
                .await
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    AppError::ClaimEdgeLabel { field: f, reason: LabelRefusal::EndpointNotCurie { field: r } }
                        if *f == field && *r == field
                ),
                "{label:?}: {err:?}"
            );
        }
    }
    assert_eq!(journal(store, t.boot.tenant_id).await.len(), before);
}

#[tokio::test]
async fn an_is_a_loop_through_a_pending_edge_is_ratified_since_only_ratified_edges_count() {
    let t = term_fixture().await;
    let _xy_pending = proposed(&t.app, &t.pat.value, t.x, t.y, "oml:is_a").await;
    let yx = proposed(&t.app, &t.pat.value, t.y, t.x, "oml:is_a").await;

    let outcome = t
        .app
        .ratify_claim_edge(&t.rita.value, yx, None)
        .await
        .expect("a loop closed only by a pending edge is no cycle");
    assert_eq!(outcome.edge.state, "ratified");
}

#[tokio::test]
async fn a_relates_to_loop_carries_no_cycle_invariant() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;
    let back = proposed(&f.app, &f.pat.value, f.b, f.a, "acme:relates_to").await;
    let forth = proposed(&f.app, &f.pat.value, f.a, f.b, "acme:relates_to").await;
    let self_edge = proposed(&f.app, &f.pat.value, f.a, f.a, "acme:relates_to").await;

    for edge_id in [back, forth, self_edge] {
        f.app
            .ratify_claim_edge(&rita.value, edge_id, None)
            .await
            .expect("an open label closes no cycle");
    }
    assert_eq!(ratifications(&f.store, f.boot.tenant_id).await.len(), 3);
}

#[tokio::test]
async fn ratifying_a_ratified_edge_answers_review_serve_invalid_consumed_and_journals_nothing() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;
    let ruth = curator(&f.app, admin, "ruth", f.crew).await;
    f.app
        .ratify_claim_edge(&rita.value, f.edge_id, None)
        .await
        .expect("ratify");
    let before = journal(&f.store, f.boot.tenant_id).await.len();

    for key in [&rita, &ruth] {
        let err = f
            .app
            .ratify_claim_edge(&key.value, f.edge_id, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::EdgeConsumed { edge_id } if edge_id == f.edge_id),
            "{err:?}"
        );
    }
    assert_eq!(journal(&f.store, f.boot.tenant_id).await.len(), before);

    // A ratification that lost the store's compare-and-set answers alike.
    let other = proposed(&f.app, &f.pat.value, f.b, f.a, "acme:supports").await;
    f.store.refuse_next_commit_of(
        event_types::REVIEW_RATIFY,
        StoreError::EdgeNotPending { edge_id: other },
    );
    let err = f
        .app
        .ratify_claim_edge(&rita.value, other, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::EdgeConsumed { edge_id } if edge_id == other),
        "{err:?}"
    );
}

#[tokio::test]
async fn of_two_ratifications_racing_to_close_an_is_a_cycle_one_commits_and_the_other_is_refused() {
    let t = term_fixture().await;
    let xy = proposed(&t.app, &t.pat.value, t.x, t.y, "oml:is_a").await;
    let yx = proposed(&t.app, &t.pat.value, t.y, t.x, "oml:is_a").await;
    let head = t
        .store
        .chain_head(t.boot.tenant_id)
        .await
        .expect("head")
        .expect("the chain")
        .seq;

    // Ruth's ratification of y is_a x reads no ratified is_a edge, passes
    // the cycle check, and loses the head to rita's ratification of x is_a
    // y, which commits between ruth's read and ruth's commit.
    t.store.refuse_next_commit_of(
        event_types::REVIEW_RATIFY,
        StoreError::SeqConflict {
            expected_seq: head + 2,
            found_seq: head + 1,
        },
    );
    let lost = t
        .app
        .ratify_claim_edge(&t.ruth.value, yx, None)
        .await
        .unwrap_err();
    assert!(
        matches!(lost, AppError::Store(StoreError::SeqConflict { .. })),
        "{lost:?}"
    );
    t.app
        .ratify_claim_edge(&t.rita.value, xy, None)
        .await
        .expect("rita's ratification commits");

    // The transport's head retry runs ruth's call again: it re-reads the
    // ratified edges and refuses.
    let err = t
        .app
        .ratify_claim_edge(&t.ruth.value, yx, None)
        .await
        .unwrap_err();
    assert!(is_cycle_refused(&err, OmlLabel::IsA), "{err:?}");

    let ratified = ratifications(&t.store, t.boot.tenant_id).await;
    assert_eq!(ratified.len(), 1, "one ratification commits");
    assert_eq!(
        ratified[0].envelope.payload["edge_id"],
        json!(xy.to_string())
    );
    let edge = t
        .store
        .claim_edge(t.boot.tenant_id, yx)
        .await
        .expect("read")
        .expect("the edge");
    assert_eq!(edge.state, EdgeState::Pending);
}

// ---------------------------------------------------------------------------
// The claim-edge read: GET /v2/edges?kind=claim behind its use case (http-api.md,
// claim edges and pagination; ADR-0008 d5)
// ---------------------------------------------------------------------------

fn edges_of(artifact_id: Uuid) -> ClaimEdgeQuery {
    ClaimEdgeQuery {
        workspace: None,
        artifact_id: Some(artifact_id),
    }
}

fn edges_in(workspace: Reference) -> ClaimEdgeQuery {
    ClaimEdgeQuery {
        workspace: Some(workspace),
        artifact_id: None,
    }
}

fn edge_ids(page: &ClaimEdgePage) -> Vec<Uuid> {
    page.items.iter().map(|e| e.edge_id).collect()
}

#[tokio::test]
async fn the_claim_edges_read_lists_pending_and_ratified_edges_of_a_readable_artifact() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rita = curator(&f.app, admin, "rita", f.crew).await;
    let ratified = proposed(&f.app, &f.pat.value, f.b, f.a, "acme:refutes").await;
    f.app
        .ratify_claim_edge(&rita.value, ratified, None)
        .await
        .expect("ratify");
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    let page = f
        .app
        .claim_edges(&rory.value, edges_of(f.a), None, 10)
        .await
        .expect("the read");
    assert_eq!(page.next_cursor, None);
    assert_eq!(
        page.items
            .iter()
            .map(|e| serde_json::to_value(e).expect("serializes"))
            .collect::<Vec<_>>(),
        vec![
            json!({
                "edge_id": ratified.to_string(),
                "from_artifact_id": f.b.to_string(),
                "to_artifact_id": f.a.to_string(),
                "label": "acme:refutes",
                "state": "ratified",
                "proposer_key_id": f.pat.key_id.to_string(),
                "ratifier_key_id": rita.key_id.to_string(),
            }),
            json!({
                "edge_id": f.edge_id.to_string(),
                "from_artifact_id": f.a.to_string(),
                "to_artifact_id": f.b.to_string(),
                "label": "acme:supports",
                "state": "pending",
                "proposer_key_id": f.pat.key_id.to_string(),
                "ratifier_key_id": null,
            }),
        ],
        "newest first, each as openapi.yaml's ClaimEdge"
    );
}

#[tokio::test]
async fn an_edge_with_an_endpoint_outside_read_scope_is_absent_from_the_read() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let elsewhere = workspace(&f.app, admin, "elsewhere", f.boot.root_workspace_id).await;
    let erin = agent(&f.app, admin, "erin", elsewhere).await;
    let eve = issue(&f.app, admin, Role::Reviewer, "eve", elsewhere).await;
    let unseen = promoted(&f.app, &erin.value, &eve.value, &submit_req("far-u", "u")).await;
    // A curator reading both workspaces joins a to the row rory cannot read.
    let quinn = issue_with(
        &f.app,
        admin,
        Role::Reviewer,
        "quinn",
        vec![
            grant(f.crew, Role::Reviewer),
            grant(f.crew, Role::Reader),
            grant(elsewhere, Role::Reader),
        ],
    )
    .await;
    let hidden = proposed(&f.app, &quinn.value, f.a, unseen, "acme:supports").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    let of_a = f
        .app
        .claim_edges(&rory.value, edges_of(f.a), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&of_a), vec![f.edge_id]);
    let in_crew = f
        .app
        .claim_edges(&rory.value, edges_in(f.crew.into()), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&in_crew), vec![f.edge_id]);
    let of_unseen = f
        .app
        .claim_edges(&rory.value, edges_of(unseen), None, 10)
        .await
        .expect("the read");
    assert!(of_unseen.items.is_empty(), "{:?}", of_unseen.items);

    // The key that reads both ends is served the edge.
    let by_quinn = f
        .app
        .claim_edges(&quinn.value, edges_of(f.a), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&by_quinn), vec![hidden, f.edge_id]);
}

#[tokio::test]
async fn an_edge_to_a_version_demoted_after_its_proposal_is_absent_for_another_reader_and_served_to_its_author()
 {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;
    // No use case demotes in this build; the row turns demoted after the
    // edge to it was proposed.
    f.store
        .set_status(f.boot.tenant_id, f.a, MemoryStatus::Demoted);

    for query in [
        edges_of(f.b),
        edges_in(f.crew.into()),
        ClaimEdgeQuery::default(),
    ] {
        let page = f
            .app
            .claim_edges(&rory.value, query, None, 10)
            .await
            .expect("the read");
        assert!(page.items.is_empty(), "{:?}", page.items);
    }
    // Alice wrote a and holds reader on crew: her own row in any state is
    // in her read scope, and b is promoted.
    let by_author = f
        .app
        .claim_edges(&f.alice.value, edges_of(f.b), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&by_author), vec![f.edge_id]);
}

#[tokio::test]
async fn an_edge_whose_endpoint_is_another_authors_held_row_in_a_readable_workspace_is_absent() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let held = f
        .app
        .submit_memory(&f.alice.value, &submit_req("held-h", "h"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    // No proposer could read alice's held row; the edge lands as another
    // writer's commit would.
    let edge = ClaimEdgeRecord {
        edge_id: Uuid::from_u128(0xED6E_0000_0000_0000_0000_0000_0000_00AB),
        ..pending_edge(f.boot.tenant_id, &f.pat, f.b, held)
    };
    commit_pending_edge(&f.store, edge, 0xEE0A).await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    for query in [edges_of(f.b), edges_of(held), ClaimEdgeQuery::default()] {
        let page = f
            .app
            .claim_edges(&rory.value, query, None, 10)
            .await
            .expect("the read");
        assert!(
            page.items.iter().all(|e| e.to_artifact_id != held),
            "{:?}",
            page.items
        );
    }
    assert_eq!(
        edge_ids(
            &f.app
                .claim_edges(&rory.value, edges_of(f.b), None, 10)
                .await
                .expect("the read")
        ),
        vec![f.edge_id]
    );
}

#[tokio::test]
async fn another_tenants_key_reads_an_empty_page_by_this_tenants_artifact_and_its_cursor_answers_foreign()
 {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    proposed(&f.app, &f.pat.value, f.b, f.a, "acme:refutes").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;
    let cursor = f
        .app
        .claim_edges(&rory.value, edges_of(f.a), None, 1)
        .await
        .expect("the first page")
        .next_cursor
        .expect("another page");

    let globex = f
        .app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("globex"),
            admin_key_name: name("globex-admin"),
            admin_principal: "gina-admin".to_owned(),
        })
        .await
        .expect("bootstrap another tenant");
    let globex_admin = &globex.admin_key.value;
    let desk = workspace(&f.app, globex_admin, "desk", globex.root_workspace_id).await;
    let gus = issue(&f.app, globex_admin, Role::Reader, "gus", desk).await;

    for query in [edges_of(f.a), edges_of(f.b), ClaimEdgeQuery::default()] {
        let page = f
            .app
            .claim_edges(&gus.value, query, None, 10)
            .await
            .expect("the read");
        assert!(page.items.is_empty(), "{:?}", page.items);
        assert_eq!(page.next_cursor, None);
    }
    let err = f
        .app
        .claim_edges(&gus.value, edges_of(f.a), Some(&cursor), 1)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Cursor(CursorError::Foreign)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_named_workspace_the_key_holds_no_reader_on_answers_access_not_found() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let elsewhere = workspace(&f.app, admin, "elsewhere", f.boot.root_workspace_id).await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;
    // Wes holds writer on crew and no reader anywhere: a node without
    // reader is unreadable, so the refusal order stops at access.not_found
    // before access.grant_refused (roles-and-keys.md refusal order).
    // A contributor without recall on crew: it writes there and reads only
    // elsewhere (ADR-0093 d3).
    let wes = issue_with(
        &f.app,
        admin,
        Role::Contributor,
        "wes",
        vec![
            grant(f.crew, Role::Submitter),
            grant(elsewhere, Role::Reader),
        ],
    )
    .await;

    for (key, reference) in [
        (&rory, Reference::from(elsewhere)),
        (&rory, by_name("elsewhere")),
        (&wes, Reference::from(f.crew)),
        (&wes, by_name("crew")),
    ] {
        let err = f
            .app
            .claim_edges(&key.value, edges_in(reference), None, 10)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound), "{err:?}");
    }
}

#[tokio::test]
async fn a_workspace_filter_serves_an_edge_between_two_claims_in_its_child_workspaces() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let left = workspace(&f.app, admin, "left", f.crew).await;
    let right = workspace(&f.app, admin, "right", f.crew).await;
    let dana = issue(&f.app, admin, Role::Reviewer, "dina", f.crew).await;
    let l = promoted(
        &f.app,
        &f.alice.value,
        &dana.value,
        &submit_into("sub-l", "l", left),
    )
    .await;
    let r = promoted(
        &f.app,
        &f.bob.value,
        &dana.value,
        &submit_into("sub-r", "r", right),
    )
    .await;
    let below = proposed(&f.app, &f.pat.value, l, r, "acme:supports").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    let in_crew = f
        .app
        .claim_edges(&rory.value, edges_in(f.crew.into()), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&in_crew), vec![below, f.edge_id]);
    let in_left = f
        .app
        .claim_edges(&rory.value, edges_in(left.into()), None, 10)
        .await
        .expect("the read");
    assert_eq!(edge_ids(&in_left), vec![below]);
}

#[tokio::test]
async fn a_page_cursor_resumes_after_the_last_edge() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    let elsewhere = workspace(&f.app, admin, "elsewhere", f.boot.root_workspace_id).await;
    let erin = agent(&f.app, admin, "erin", elsewhere).await;
    let eve = issue(&f.app, admin, Role::Reviewer, "eve", elsewhere).await;
    let unseen = promoted(&f.app, &erin.value, &eve.value, &submit_req("pg-u", "u")).await;
    let quinn = issue_with(
        &f.app,
        admin,
        Role::Reviewer,
        "quinn",
        vec![
            grant(f.crew, Role::Reviewer),
            grant(f.crew, Role::Reader),
            grant(elsewhere, Role::Reader),
        ],
    )
    .await;
    // Newest first: fourth, the edge rory cannot read, second, the fixture's.
    let second = proposed(&f.app, &f.pat.value, f.b, f.a, "acme:refutes").await;
    proposed(&f.app, &quinn.value, f.a, unseen, "acme:supports").await;
    let fourth = proposed(&f.app, &f.pat.value, f.a, f.b, "acme:cites").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;
    let query = edges_of(f.a);

    let first = f
        .app
        .claim_edges(&rory.value, query.clone(), None, 2)
        .await
        .expect("the first page");
    assert_eq!(
        edge_ids(&first),
        vec![fourth, second],
        "the page reads past the edge it filters out to fill its limit"
    );
    let cursor = first.next_cursor.expect("another page");
    let next = f
        .app
        .claim_edges(&rory.value, query, Some(&cursor), 2)
        .await
        .expect("the next page");
    assert_eq!(edge_ids(&next), vec![f.edge_id]);
    assert_eq!(next.next_cursor, None, "the listing is exhausted");
}

#[tokio::test]
async fn a_cursor_minted_for_another_filter_is_refused_request_validation() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    proposed(&f.app, &f.pat.value, f.b, f.a, "acme:refutes").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;
    let cursor = f
        .app
        .claim_edges(&rory.value, edges_of(f.a), None, 1)
        .await
        .expect("the first page")
        .next_cursor
        .expect("another page");

    for other in [
        edges_of(f.b),
        edges_in(f.crew.into()),
        ClaimEdgeQuery {
            workspace: Some(f.crew.into()),
            artifact_id: Some(f.a),
        },
    ] {
        let err = f
            .app
            .claim_edges(&rory.value, other, Some(&cursor), 1)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::Cursor(CursorError::OtherFilter)),
            "{err:?}"
        );
    }
    // Under its own filter it resumes.
    f.app
        .claim_edges(&rory.value, edges_of(f.a), Some(&cursor), 1)
        .await
        .expect("its own filter resumes");
}

#[tokio::test]
async fn an_admin_key_reading_claim_edges_is_refused_access_verb_ceiling() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    for query in [
        edges_of(f.a),
        edges_in(f.crew.into()),
        ClaimEdgeQuery::default(),
    ] {
        let err = f.app.claim_edges(admin, query, None, 10).await.unwrap_err();
        assert!(
            matches!(
                err,
                AppError::VerbCeiling {
                    role: Role::Admin,
                    ..
                }
            ),
            "{err:?}"
        );
    }
}

#[tokio::test]
async fn a_workspace_named_by_its_name_reads_as_by_its_id() {
    let f = edge_fixture().await;
    let admin = &f.boot.admin_key.value;
    proposed(&f.app, &f.pat.value, f.b, f.a, "acme:refutes").await;
    let rory = issue(&f.app, admin, Role::Reader, "rory", f.crew).await;

    let by_id = f
        .app
        .claim_edges(&rory.value, edges_in(f.crew.into()), None, 1)
        .await
        .expect("by id");
    let by_name = f
        .app
        .claim_edges(&rory.value, edges_in(by_name("crew")), None, 1)
        .await
        .expect("by name");
    assert_eq!(edge_ids(&by_name), edge_ids(&by_id));
    assert_eq!(by_id.items.len(), 1);
    // The cursor binds the resolved node, so either spelling resumes it.
    let cursor = by_name.next_cursor.expect("another page");
    let rest = f
        .app
        .claim_edges(&rory.value, edges_in(f.crew.into()), Some(&cursor), 1)
        .await
        .expect("resumes by id");
    assert_eq!(edge_ids(&rest), vec![f.edge_id]);
}

/// The workspace read carries the status read's fields, so the removed
/// status route has one successor and the two can never disagree
/// (ADR-0039 d9; ADR-0046 d3).
#[tokio::test]
async fn the_workspace_read_serves_the_policy_in_force_and_the_nodes_live_proposals_as_the_status_read_does()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = curator(&app, admin, "dora", crew).await;
    let rita = issue(&app, admin, Role::Reader, "rita", crew).await;
    let proposal = app
        .propose_transition(&dora.value, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");

    let info = app
        .workspace_info(rita.value.as_str(), Some(crew.into()))
        .await
        .expect("the workspace read");
    let status = app
        .workspace_status(&rita.value, crew.into())
        .await
        .expect("the status read");
    assert_eq!(
        info.policy,
        json!({
            "k": 1,
            "required_roles": ["reviewer"],
            "gates": ["scan", "tests", "impact"],
            "gates_default": true,
        })
    );
    assert_eq!(info.policy, status.policy);
    assert_eq!(info.pending_transitions, vec![seen_by_another(&proposal)]);
    assert_eq!(info.pending_transitions, status.pending);

    // The proposer's own key sees its key id, as on the status read.
    let own = app
        .workspace_info(dora.value.as_str(), Some(crew.into()))
        .await
        .expect("the workspace read");
    assert_eq!(
        own.pending_transitions[0].proposed_by_key_id,
        Some(dora.key_id)
    );
}

// -- the workspace brief: brief edges, their ratification and the brief the
// workspace read serves (ADR-0046 d7, d8, d9) -------------------------------

struct BriefRig {
    app: TestApp,
    store: MemStore,
    boot: BootstrapResult,
    crew: Uuid,
    writer: IssuedKey,
    dora: IssuedKey,
    dan: IssuedKey,
    rita: IssuedKey,
}

async fn brief_rig() -> BriefRig {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.clone();
    let writer = agent(&app, &admin, "crew/writer", crew).await;
    let dora = curator(&app, &admin, "dora", crew).await;
    let dan = curator(&app, &admin, "dan", crew).await;
    let rita = issue(&app, &admin, Role::Reader, "rita", crew).await;
    BriefRig {
        app,
        store,
        boot,
        crew,
        writer,
        dora,
        dan,
        rita,
    }
}

fn brief_req(artifact_id: Uuid, workspace: Uuid) -> ProposeBriefEdge {
    ProposeBriefEdge {
        artifact_id,
        workspace: workspace.into(),
        reason: None,
    }
}

/// Proposes `artifact` into the crew's brief under dora and ratifies it
/// under dan.
async fn into_brief(r: &BriefRig, artifact: Uuid) -> Uuid {
    let edge = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(artifact, r.crew), None)
        .await
        .expect("a proposal")
        .proposal
        .edge_id;
    r.app
        .ratify_brief_edge(&r.dan.value, edge, None)
        .await
        .expect("a ratification");
    edge
}

#[tokio::test]
async fn a_reviewer_proposes_a_promoted_claim_into_a_workspace_brief_and_it_stays_pending_as_one_brief_edge_proposed()
 {
    let r = brief_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("b1", "the canary drains first", r.crew),
    )
    .await;
    let before = journal(&r.store, r.boot.tenant_id).await.len();
    let outcome = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a proposal");
    assert_eq!(outcome.proposal.state, "pending");
    assert_eq!(outcome.proposal.label, "brief");
    assert_eq!(outcome.proposal.to_workspace_id, r.crew);
    let events = journal(&r.store, r.boot.tenant_id).await;
    assert_eq!(events.len(), before + 1);
    assert_eq!(
        events.last().expect("the event").envelope.event_type,
        event_types::BRIEF_EDGE_PROPOSED
    );
    // Pending is not a member: the brief is empty until a second identity
    // ratifies.
    let info = r
        .app
        .workspace_info(r.rita.value.as_str(), Some(r.crew.into()))
        .await
        .expect("the workspace read");
    assert!(info.brief.items.is_empty());
}

#[tokio::test]
async fn a_held_claim_cannot_join_a_brief_and_a_reader_key_cannot_propose_one() {
    let r = brief_rig().await;
    let held = r
        .app
        .submit_memory(&r.writer.value, &submit_into("b2", "still held", r.crew))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let err = r
        .app
        .propose_brief_edge(&r.rita.value, &brief_req(held, r.crew), None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let err = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(held, r.crew), None)
        .await
        .unwrap_err();
    // A reviewer reads no other author's held row: absent, not described.
    assert!(matches!(err, AppError::NotFound), "{err:?}");
}

#[tokio::test]
async fn a_second_reviewer_ratifies_a_brief_edge_and_its_proposer_never_does() {
    let r = brief_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("b3", "deploys go out on tuesdays", r.crew),
    )
    .await;
    let edge = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a proposal")
        .proposal
        .edge_id;
    let err = r
        .app
        .ratify_brief_edge(&r.dora.value, edge, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    let ratified = r
        .app
        .ratify_edge(&r.dan.value, edge, None)
        .await
        .expect("a second identity ratifies");
    let EdgeRatification::Brief(ratified) = ratified else {
        panic!("a brief edge's id ratifies a brief edge");
    };
    assert_eq!(ratified.edge.state, "ratified");
    assert_eq!(ratified.edge.ratifier_key_id, Some(r.dan.key_id));
    let last = journal(&r.store, r.boot.tenant_id).await;
    let last = &last.last().expect("the ratification").envelope;
    assert_eq!(last.event_type, event_types::REVIEW_RATIFY);
    assert_eq!(last.payload["subject_kind"], "brief_edge");
    assert_eq!(last.payload["same_user"], false);
    let err = r
        .app
        .ratify_brief_edge(&r.dan.value, edge, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::EdgeConsumed { .. }), "{err:?}");
}

#[tokio::test]
async fn the_workspace_read_serves_the_ratified_brief_in_ratification_order_cut_by_brief_max_tokens()
 {
    let store = MemStore::new();
    // 12 budget tokens: room for the first two 20-byte members, not a third.
    let app = app_over(store.clone()).with_brief_max_tokens(12);
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.clone();
    let r = BriefRig {
        writer: agent(&app, &admin, "crew/writer", crew).await,
        dora: curator(&app, &admin, "dora", crew).await,
        dan: curator(&app, &admin, "dan", crew).await,
        rita: issue(&app, &admin, Role::Reader, "rita", crew).await,
        app,
        store,
        boot,
        crew,
    };
    let mut claims = Vec::new();
    for (idem, text) in [
        ("o1", "first agreed member."),
        ("o2", "second agreed membr."),
        ("o3", "third agreed member."),
    ] {
        claims.push(
            promoted(
                &r.app,
                &r.writer.value,
                &r.dora.value,
                &submit_into(idem, text, r.crew),
            )
            .await,
        );
    }
    // Ratified out of creation order: the brief follows ratification.
    into_brief(&r, claims[1]).await;
    into_brief(&r, claims[0]).await;
    into_brief(&r, claims[2]).await;
    let info = r
        .app
        .workspace_info(r.rita.value.as_str(), Some(r.crew.into()))
        .await
        .expect("the workspace read");
    let ids: Vec<Uuid> = info
        .brief
        .items
        .iter()
        .map(|m| m.memory.memory_id)
        .collect();
    assert_eq!(ids, vec![claims[1], claims[0]]);
    assert!(info.brief.budget.truncated);
    assert_eq!(info.brief.budget.max_tokens, 12);
    // An admin key reads structure and never claim content.
    let admin_view = r
        .app
        .workspace_info(admin.as_str(), Some(r.crew.into()))
        .await
        .expect("the admin's structure read");
    assert!(admin_view.brief.items.is_empty());
}

#[tokio::test]
async fn a_superseded_brief_member_drops_out_of_the_brief_by_itself() {
    let r = brief_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("s1", "the old rule", r.crew),
    )
    .await;
    into_brief(&r, claim).await;
    let successor = r
        .app
        .supersede(&r.writer.value, &supersede_req("s2", claim, "the new rule"))
        .await
        .expect("a successor")
        .receipt
        .memory_id;
    r.app
        .post_verdict(&r.dora.value, successor, Verdict::Approve, None)
        .await
        .expect("approve the successor");
    let info = r
        .app
        .workspace_info(r.rita.value.as_str(), Some(r.crew.into()))
        .await
        .expect("the workspace read");
    assert!(info.brief.items.is_empty(), "only served tips are members");
}

#[tokio::test]
async fn a_page_of_brief_edges_lists_pending_and_ratified_newest_first_to_a_reader() {
    let r = brief_rig().await;
    let a = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("l1", "one", r.crew),
    )
    .await;
    let b = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("l2", "two", r.crew),
    )
    .await;
    let first = into_brief(&r, a).await;
    let second = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(b, r.crew), None)
        .await
        .expect("a proposal")
        .proposal
        .edge_id;
    let page = r
        .app
        .brief_edges(&r.rita.value, r.crew.into(), None, 1)
        .await
        .expect("a page");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].edge.edge_id, second);
    let next = r
        .app
        .brief_edges(&r.rita.value, r.crew.into(), page.next_cursor.as_deref(), 1)
        .await
        .expect("the next page");
    assert_eq!(next.items[0].edge.edge_id, first);
    assert_eq!(next.items[0].edge.state, "ratified");
    assert!(next.next_cursor.is_none());
}

// ---------------------------------------------------------------------------
// Search pipelines (ADR-0049)
// ---------------------------------------------------------------------------

/// A recall naming `search`, under `match`.
fn searched(query: &str, search: Option<&str>, all: bool) -> RecallRequest {
    RecallRequest {
        sources: None,
        timings: false,
        search: search.map(ToOwned::to_owned),
        match_mode: if all {
            oml_app::search::MatchMode::All
        } else {
            oml_app::search::MatchMode::Any
        },
        ..recall_req(query)
    }
}

#[tokio::test]
async fn keyword_any_matches_any_word_where_keyword_all_needs_every_word() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let both = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m1", "deploy on monday"),
    )
    .await;
    let one = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m2", "deploy rarely"),
    )
    .await;

    let all = app
        .recall(
            &reader.value,
            &searched("deploy monday", Some("keyword-all"), false),
        )
        .await
        .expect("keyword-all");
    assert_eq!(hit_ids_of(&all), vec![both], "keyword-all needs every word");
    assert_eq!(all.pipeline.as_str(), "keyword-all");
    let any = app
        .recall(
            &reader.value,
            &searched("deploy monday", Some("keyword-any"), false),
        )
        .await
        .expect("keyword-any");
    assert_eq!(
        hit_ids_of(&any),
        vec![both, one],
        "keyword-any keeps a row with any word, more words first"
    );
    assert_eq!(
        any.hits[0].matched,
        vec!["deploy".to_owned(), "monday".to_owned()]
    );
    assert_eq!(any.hits[1].matched, vec!["deploy".to_owned()]);
    assert_eq!(any.terms, vec!["deploy".to_owned(), "monday".to_owned()]);
}

#[tokio::test]
async fn match_all_falls_back_to_any_word_and_says_so() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let both = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m1", "deploy on monday"),
    )
    .await;
    let one = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m2", "deploy rarely"),
    )
    .await;

    let narrowed = app
        .recall(
            &reader.value,
            &searched("deploy monday", Some("keyword-any"), true),
        )
        .await
        .expect("match all");
    assert_eq!(
        hit_ids_of(&narrowed),
        vec![both],
        "every word, when a row has them all"
    );
    assert!(!narrowed.fallback);
    let fell_back = app
        .recall(
            &reader.value,
            &searched("deploy friday", Some("keyword-any"), true),
        )
        .await
        .expect("match all, no row has every word");
    assert!(
        fell_back.fallback,
        "the any-word list is served and flagged"
    );
    let mut ids = hit_ids_of(&fell_back);
    ids.sort();
    let mut expected = vec![both, one];
    expected.sort();
    assert_eq!(ids, expected);
    assert_ne!(
        narrowed.query_digest,
        app.recall(
            &reader.value,
            &searched("deploy monday", Some("keyword-any"), false)
        )
        .await
        .expect("match any")
        .query_digest,
        "match is digested"
    );
}

#[tokio::test]
async fn a_search_the_deployment_does_not_serve_is_refused_naming_it() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let reader = issue(&app, &boot.admin_key.value, Role::Reader, "rhea", crew).await;
    for name in ["hybrid", "bm25"] {
        let err = app
            .recall(&reader.value, &searched("deploy", Some(name), false))
            .await
            .expect_err("not served");
        match err {
            AppError::SearchUnavailable {
                name: refused,
                served,
            } => {
                assert_eq!(refused, name);
                assert_eq!(served, "keyword-all, keyword-any");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn an_admin_sets_the_tenants_default_pipeline_journalled_and_recall_follows_without_a_restart()
 {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m1", "deploy rarely"),
    )
    .await;

    let before = app
        .recall(&reader.value, &recall_req("deploy monday"))
        .await
        .expect("recall");
    assert_eq!(
        before.pipeline.as_str(),
        "keyword-any",
        "the deployment's default"
    );
    assert_eq!(before.hits.len(), 1);

    let refused = app
        .set_search_default(&reader.value, Some("keyword-all"))
        .await;
    assert!(
        matches!(refused, Err(AppError::VerbCeiling { .. })),
        "{refused:?}"
    );
    let unserved = app.set_search_default(admin, Some("bm25")).await;
    assert!(
        matches!(unserved, Err(AppError::SearchUnavailable { .. })),
        "{unserved:?}"
    );

    let events = journal(&store, boot.tenant_id).await.len();
    let settings = app
        .set_search_default(admin, Some("keyword-all"))
        .await
        .expect("set");
    assert_eq!(settings.tenant_default.as_deref(), Some("keyword-all"));
    assert_eq!(settings.effective.as_str(), "keyword-all");
    let journalled = journal(&store, boot.tenant_id).await;
    assert_eq!(journalled.len(), events + 1);
    assert_eq!(
        journalled.last().expect("event").envelope.event_type,
        "search.default_set"
    );
    let again = app
        .set_search_default(admin, Some("keyword-all"))
        .await
        .expect("unchanged");
    assert_eq!(again, settings);
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        events + 1,
        "no change, no event"
    );

    let after = app
        .recall(&reader.value, &recall_req("deploy monday"))
        .await
        .expect("recall");
    assert_eq!(after.pipeline.as_str(), "keyword-all");
    assert!(
        after.hits.is_empty(),
        "every word now, from the next request"
    );
    let named = app
        .recall(
            &reader.value,
            &searched("deploy monday", Some("keyword-any"), false),
        )
        .await
        .expect("a request still names its own");
    assert_eq!(named.hits.len(), 1);

    let cleared = app.set_search_default(admin, None).await.expect("clear");
    assert_eq!(cleared.tenant_default, None);
    assert_eq!(cleared.effective.as_str(), "keyword-any");
}

/// A tenant whose admin chose `keyword-all` under a deployment serving it,
/// with one memory and one steering row, and a second composition over the
/// same store that serves `keyword-any` alone, as a lead restarted with a
/// narrower `search.enabled` is (ADR-0049 d15). Returns the narrow app, the
/// reader's key and the steering row.
async fn narrowed_under_a_chosen_default() -> (TestApp, String, Uuid) {
    let store = MemStore::new();
    let wide = app_over(store.clone());
    let (boot, crew) = tenant(&wide).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&wide, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&wide, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&wide, admin, Role::Reader, "rhea", crew).await;
    let steer = promoted(
        &wide,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "nothing about the query", crew),
    )
    .await;
    promoted(
        &wide,
        &writer.value,
        &reviewer.value,
        &submit_req("m1", "deploy rarely"),
    )
    .await;
    wide.set_search_default(admin, Some("keyword-all"))
        .await
        .expect("served where it was chosen");
    (narrow_over(store), reader.value, steer)
}

/// A composition over `store` serving `keyword-any` alone.
fn narrow_over(store: MemStore) -> TestApp {
    app_over(store).with_search(
        oml_app::search::SearchConfig::new(
            &[oml_app::search::Pipeline::KeywordAny],
            oml_app::search::Pipeline::KeywordAny,
        )
        .expect("a configuration"),
    )
}

#[tokio::test]
async fn a_recall_naming_no_pipeline_under_a_tenant_default_this_deployment_does_not_serve_runs_the_deployments_default_marked()
 {
    let (narrow, reader, _) = narrowed_under_a_chosen_default().await;
    // "deploy monday": keyword-all, the tenant's choice, would find nothing;
    // the deployment's keyword-any finds the memory by one word.
    for all in [false, true] {
        let recall = narrow
            .recall(&reader, &searched("deploy monday", None, all))
            .await
            .expect("the deployment's default runs in the tenant's place");
        assert_eq!(recall.pipeline.as_str(), "keyword-any", "all={all}");
        assert_eq!(
            recall.tenant_default_unserved.as_deref(),
            Some("keyword-all"),
            "marked with the tenant's default, all={all}"
        );
        assert_eq!(recall.hits.len(), 1, "all={all}");
    }
}

#[tokio::test]
async fn a_recall_naming_sources_under_an_unserved_tenant_default_runs_the_deployments_default_marked()
 {
    let (narrow, reader, _) = narrowed_under_a_chosen_default().await;
    let recall = narrow
        .recall(
            &reader,
            &RecallRequest {
                sources: Some(oml_app::federation::Sources::Scope),
                ..searched("deploy monday", None, false)
            },
        )
        .await
        .expect("the sources path falls back the same way");
    assert_eq!(recall.pipeline.as_str(), "keyword-any");
    assert_eq!(
        recall.tenant_default_unserved.as_deref(),
        Some("keyword-all")
    );
    assert_eq!(recall.hits.len(), 1);
}

#[tokio::test]
async fn steering_is_served_whole_under_a_tenant_default_fallback() {
    let (narrow, reader, steer) = narrowed_under_a_chosen_default().await;
    let recall = narrow
        .recall(&reader, &searched("deploy monday", None, false))
        .await
        .expect("recall");
    assert!(recall.tenant_default_unserved.is_some());
    assert_eq!(steering_ids(&recall), vec![steer]);
}

#[tokio::test]
async fn a_request_naming_a_served_pipeline_runs_unmarked_whatever_the_tenant_default() {
    let (narrow, reader, _) = narrowed_under_a_chosen_default().await;
    let named = narrow
        .recall(&reader, &searched("deploy", Some("keyword-any"), false))
        .await
        .expect("a request naming a served pipeline runs it");
    assert_eq!(named.pipeline.as_str(), "keyword-any");
    assert_eq!(named.tenant_default_unserved, None);
    assert_eq!(named.hits.len(), 1);
}

#[tokio::test]
async fn search_settings_name_the_pipeline_that_runs_and_flag_a_tenant_default_not_served() {
    let store = MemStore::new();
    let wide = app_over(store.clone());
    let (boot, _crew) = tenant(&wide).await;
    let admin = &boot.admin_key.value;
    let set = wide
        .set_search_default(admin, Some("keyword-all"))
        .await
        .expect("set");
    assert!(set.tenant_default_served);
    let narrow = narrow_over(store);
    let settings = narrow.search_settings(admin).await.expect("settings");
    assert_eq!(settings.tenant_default.as_deref(), Some("keyword-all"));
    assert_eq!(
        settings.effective.as_str(),
        "keyword-any",
        "what actually runs"
    );
    assert!(!settings.tenant_default_served);
    let cleared = narrow.set_search_default(admin, None).await.expect("clear");
    assert_eq!(cleared.effective.as_str(), "keyword-any");
    assert!(cleared.tenant_default_served, "no tenant default to miss");
}

#[tokio::test]
async fn steering_stays_first_and_unranked_under_every_pipeline() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let steer = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "nothing about the query", crew),
    )
    .await;
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("m1", "deploy rarely"),
    )
    .await;
    for search in ["keyword-all", "keyword-any"] {
        for all in [false, true] {
            let recall = app
                .recall(&reader.value, &searched("deploy monday", Some(search), all))
                .await
                .expect("recall");
            assert_eq!(steering_ids(&recall), vec![steer], "{search} all={all}");
        }
    }
}

/// A recall reads each served workspace's ancestry once, however many of its
/// hits it serves: the path and the universe test of every hit in one
/// workspace come from one read, so serving more hits adds no ancestry reads
/// (retrieval.md; ADR-0024 d4, "never N+1"; ADR-0049 d12).
#[tokio::test]
async fn a_recall_reads_each_served_workspaces_ancestry_once_however_many_hits_it_serves() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    for i in 0..6 {
        promoted(
            &app,
            &writer.value,
            &reviewer.value,
            &submit_into(
                &format!("a{i}"),
                &format!("the canary rollout step {i}"),
                crew,
            ),
        )
        .await;
    }
    let reader = issue(&app, admin, Role::Reader, "rita", crew).await;
    let reads = |k: usize| {
        let (app, store, key) = (&app, &store, reader.value.clone());
        async move {
            let before = store.ancestry_reads();
            let recall = app
                .recall(
                    key.as_str(),
                    &RecallRequest {
                        sources: None,
                        timings: false,
                        k,
                        search: Some("keyword-any".to_owned()),
                        ..recall_req("canary")
                    },
                )
                .await
                .expect("recall");
            assert_eq!(recall.hits.len(), k);
            store.ancestry_reads() - before
        }
    };
    assert_eq!(
        reads(6).await,
        reads(1).await,
        "six hits read what one hit reads"
    );
}

#[tokio::test]
async fn a_rescan_reports_a_stored_version_by_rule_and_changes_nothing() {
    // A version stored by a scanner whose veto marker it never carried,
    // then rescanned by one that vetoes it (ADR-0065 d13).
    let store = MemStore::new();
    let before = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner {
            veto_marker: "[never-matches]".to_owned(),
            hold_marker: "[never-matches]".to_owned(),
        },
    );
    let (boot, crew) = tenant(&before).await;
    let admin = boot.admin_key.value.clone();
    let writer = issue(&before, &admin, Role::Submitter, "wanda", crew).await;
    let stored = before
        .submit_memory(
            &writer.value,
            &submit_req("old", "deploy key -----BEGIN PRIVATE KEY----- kept"),
        )
        .await
        .expect("stored before the rule set")
        .receipt;
    let head = journal(&store, boot.tenant_id).await.len();

    let now = app_over(store.clone());
    let report = now.rescan(&admin, 0, 1000).await.expect("rescan");
    assert_eq!(report.scanned, 1);
    assert_eq!(report.next_after_seq, None);
    assert_eq!(report.hits.len(), 1);
    let hit = &report.hits[0];
    assert_eq!(hit.artifact_id, stored.memory_id);
    assert!(hit.finding.veto);
    assert!(
        !format!("{report:?}").contains("kept"),
        "no text: {report:?}"
    );
    assert_eq!(report.by_rule.len(), 1);
    assert_eq!(report.by_rule[0].3, 1);

    // Nothing journalled, nothing changed: the row is still held.
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    let row = now
        .get_memory(&writer.value, stored.memory_id)
        .await
        .expect("still there")
        .memory;
    assert_eq!(row.status, MemoryStatus::Held);

    // A writer is refused the verb.
    let err = now.rescan(&writer.value, 0, 10).await.unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

/// ADR-0074 d18, phase 1; d23, d28: the recording rescan gives each held
/// version the findings the server's rule set makes, in its findings list
/// under the rescan's event, and leaves a promoted version as it was: no
/// list, no stored finding, still promoted.
#[tokio::test]
async fn rescan_record_held_records_findings_on_held_versions_and_touches_no_promoted_one() {
    let store = MemStore::new();
    let before = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner {
            veto_marker: "[never-matches]".to_owned(),
            hold_marker: "[never-matches]".to_owned(),
        },
    );
    let (boot, crew) = tenant(&before).await;
    let admin = boot.admin_key.value.clone();
    let writer = issue(&before, &admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&before, &admin, Role::Reviewer, "dana", crew).await;
    let held = before
        .submit_memory(&writer.value, &submit_req("held", "[needs-person] held"))
        .await
        .expect("held")
        .receipt
        .memory_id;
    let promoted = before
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("promoted".to_owned()),
                ..submit_req("promoted", "[needs-person] promoted")
            },
        )
        .await
        .expect("promoted")
        .receipt
        .memory_id;
    before
        .post_verdict(&reviewer.value, promoted, Verdict::Approve, None)
        .await
        .expect("approve");
    assert!(
        store
            .scan_findings(boot.tenant_id, &[held, promoted])
            .await
            .expect("findings")
            .is_empty(),
        "nothing found before the rule"
    );

    let now = app_over(store.clone());
    let report = now
        .rescan_record_held(&admin, 0, 1000)
        .await
        .expect("record");
    assert_eq!(report.recorded, 1, "the held version alone is recorded");
    assert_eq!(
        report
            .hits
            .iter()
            .filter(|h| h.artifact_id == promoted)
            .count(),
        1,
        "the promoted version is reported"
    );
    let head = journal(&store, boot.tenant_id).await;
    let event = head.last().expect("the rescan's event");
    assert_eq!(
        event.envelope.event_type,
        event_types::SCAN_FINDINGS_RECORDED
    );
    let list = store
        .scan_findings(boot.tenant_id, &[held, promoted])
        .await
        .expect("findings");
    assert_eq!(list.len(), 1, "{list:?}");
    let (id, f) = &list[0];
    assert_eq!(*id, held);
    assert_eq!(f.found_by, oml_app::types::FoundBy::Rescan);
    assert_eq!(f.field.as_deref(), Some("/body"));
    assert_eq!(f.event_seq, Some(event.envelope.seq));
    let row = store
        .memory(boot.tenant_id, promoted)
        .await
        .expect("read")
        .expect("the promoted row");
    assert_eq!(row.status, MemoryStatus::Promoted);
    assert_eq!(
        row.scan_finding, None,
        "a promoted version keeps no finding"
    );
}

#[tokio::test]
async fn a_claim_key_or_a_verdict_reason_carrying_a_finding_is_refused() {
    // Both reach the journal as plaintext, so the scan reads them, and only
    // a veto refuses (ADR-0065 d7). The double vetoes "-----BEGIN".
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("key-----BEGIN-x".to_owned()),
                ..submit_req("ck", "a clean body")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
    let id = app
        .submit_memory(&writer.value, &submit_req("ok", "a clean body"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .post_verdict(
            &reviewer.value,
            id,
            Verdict::Reject,
            Some("it quotes -----BEGIN PRIVATE KEY-----"),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    // A hold-class finding in a reason does not refuse.
    app.post_verdict(
        &reviewer.value,
        id,
        Verdict::Approve,
        Some("[needs-person] fine"),
    )
    .await
    .expect("a hold finding in a reason passes");
}

/// A connection's `whoami` costs one request of its key's rate, however
/// much the answer names: at one request a minute under the sign-up
/// quotas, the first `whoami` of a person's connector key answers, with or
/// without the person block, and the next in that minute is `limit.rate`
/// (ADR-0068 d5; #286, where it was charged twice and refused at once).
#[tokio::test]
async fn a_connections_whoami_costs_one_request_of_its_keys_rate() {
    use oml_app::app::PersonAsk;
    use oml_app::types::Bearer;
    for ask in [PersonAsk::Omit, PersonAsk::Person] {
        let probe = oauth_app_over(MemStore::new());
        let boot = bootstrap(&probe).await;
        let quotas = oml_app::domain::signup::Quotas {
            requests_per_minute: 1,
            ..oml_app::domain::signup::Quotas::default()
        };
        // The limits an account is held to are its profile's (ADR-0071 d5).
        let app = metered(probe, boot.tenant_id, quotas);
        let issued = app
            .issue_key(
                boot.admin_key.value.as_str(),
                &IssueKeyRequest {
                    user: Some(name("ada")),
                    ..connector_req(
                        "ada/claude-mobile",
                        vec![GrantRequest {
                            node: by_name("ada"),
                            role: Role::Submitter,
                            deny: Vec::new(),
                            covers: Covers::Subtree,
                            create: false,
                        }],
                    )
                },
            )
            .await
            .expect("a connector key of ada's");
        let code = issued
            .connect_code
            .as_ref()
            .and_then(|c| c.code.clone())
            .expect("a fresh answer carries the code");
        let tokens = app
            .exchange(exchange_form(&connect_with(&app, &code).await))
            .await
            .expect("the exchange");
        let caller = app
            .resolve_access_token(tokens.access_token.as_str())
            .await
            .expect("the connection's caller");
        let (me, _) = app
            .whoami_served(Bearer::Connection(&caller), ask)
            .await
            .expect("the minute's one request");
        assert_eq!(me.key.key_id, issued.key_id);
        let second = app
            .whoami_served(Bearer::Connection(&caller), ask)
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(
            matches!(second, AppError::KeyRateLimited { .. }),
            "{ask:?}: {second:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Usage metering on the write path (ADR-0071 d2, d3)
// ---------------------------------------------------------------------------

/// `probe`'s store served with open sign-up into `tenant_id` and `quotas`
/// as the one profile its accounts are on.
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

/// Ada's account: a writer key that also reads, and a reviewer key under
/// another principal, both naming her and granted on her root alone.
async fn account_keys(app: &TestApp, admin: &str) -> (IssuedKey, IssuedKey) {
    let on_root = |role: Role| GrantRequest {
        node: by_name("ada"),
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: false,
    };
    let writer = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: Some(name("ada")),
                ..issue_req(
                    Role::Contributor,
                    "ada-agent",
                    vec![on_root(Role::Submitter), on_root(Role::Reader)],
                )
            },
        )
        .await
        .expect("ada's writer key");
    let reviewer = app
        .issue_key(
            admin,
            &IssueKeyRequest {
                user: Some(name("ada")),
                ..issue_req(
                    Role::Reviewer,
                    "ada-reviewer",
                    vec![on_root(Role::Reviewer), on_root(Role::Reader)],
                )
            },
        )
        .await
        .expect("ada's reviewer key");
    (writer, reviewer)
}

/// What the account `key` belongs to holds on its memories, text bytes and
/// monthly writes meters.
async fn metered_writes(app: &TestApp, key: &str) -> (u64, u64, u64) {
    use oml_app::domain::usage::Meter;
    let usage = app.account_usage(key).await.expect("the account's usage");
    let used = |meter: Meter| {
        usage
            .meters
            .iter()
            .find(|m| m.meter == meter)
            .expect("every meter is read")
            .used
    };
    (
        used(Meter::Memories),
        used(Meter::TextBytes),
        used(Meter::Writes),
    )
}

/// A write sent again under its idempotency key answers its record and is
/// one write on its account's meters, at the limit too: the quota check
/// follows every replay, the one a supersede makes when its twin committed
/// after its lookup included (ADR-0071 d2, d3; http-api.md idempotency).
#[tokio::test]
async fn a_replayed_write_answers_its_record_at_its_accounts_limit_and_is_counted_once() {
    use oml_app::domain::signup::{Quota, Quotas};
    let v1 = "the canary drains first";
    let v2 = "the canary drains and settles first";
    let store = MemStore::new();
    let probe = app_over(store.clone());
    let boot = bootstrap(&probe).await;
    // One memory, two writes and exactly the bytes of the two versions.
    let app = metered(
        probe,
        boot.tenant_id,
        Quotas::default()
            .with(Quota::Memories, 1)
            .with(Quota::TextBytes, (v1.len() + v2.len()) as u64)
            .with(Quota::WritesPerMonth, 2),
    );
    let (writer, reviewer) = account_keys(&app, &boot.admin_key.value).await;

    let first = app
        .submit_memory(&writer.value, &submit_req("i1", v1))
        .await
        .expect("the first write");
    assert!(!first.replayed);
    let once = (1, v1.len() as u64, 1);
    assert_eq!(metered_writes(&app, &writer.value).await, once);
    let again = app
        .submit_memory(&writer.value, &submit_req("i1", v1))
        .await
        .expect("the replay at the memories limit");
    assert!(again.replayed);
    assert_eq!(again.receipt, first.receipt);
    assert_eq!(metered_writes(&app, &writer.value).await, once);

    app.post_verdict(
        &reviewer.value,
        first.receipt.memory_id,
        Verdict::Approve,
        None,
    )
    .await
    .expect("approve");
    let revise = supersede_req("sup-1", first.receipt.memory_id, v2);
    let winner = app
        .supersede(&writer.value, &revise)
        .await
        .expect("the revision");
    let twice = (1, (v1.len() + v2.len()) as u64, 2);
    assert_eq!(metered_writes(&app, &writer.value).await, twice);
    let head = journal(&store, boot.tenant_id).await.len();
    let replay = app
        .supersede(&writer.value, &revise)
        .await
        .expect("the replay at the bytes and writes limits");
    assert!(replay.replayed);
    assert_eq!(replay.receipt, winner.receipt);
    // The attempt that looked the key up before the winner committed finds
    // the claim moved on, and the winner's record answers it, not the
    // quota the winner reached.
    store.miss_next_idempotency_lookup();
    let loser = app
        .supersede(&writer.value, &revise)
        .await
        .expect("the lost race replays");
    assert!(loser.replayed);
    assert_eq!(loser.receipt, winner.receipt);
    assert_eq!(metered_writes(&app, &writer.value).await, twice);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A write refused for any reason moves no meter, and at the limit a write
/// under a live claim_key is the conflict it was: the quota is the last
/// refusal before the similar check (ADR-0071 d2, d3).
#[tokio::test]
async fn a_refused_write_moves_no_meter_and_keeps_its_own_refusal_at_the_limit() {
    use oml_app::domain::signup::{Quota, Quotas};
    let store = MemStore::new();
    let probe = app_over(store.clone());
    let boot = bootstrap(&probe).await;
    let app = metered(
        probe,
        boot.tenant_id,
        Quotas::default().with(Quota::Memories, 2),
    );
    let (writer, reviewer) = account_keys(&app, &boot.admin_key.value).await;
    let first = app
        .submit_memory(&writer.value, &submit_req("i1", "the canary drains first"))
        .await
        .expect("the first write")
        .receipt
        .memory_id;
    let counted = metered_writes(&app, &writer.value).await;
    assert_eq!(counted.0, 1);
    let head = journal(&store, boot.tenant_id).await.len();

    let live_claim = SubmitRequest {
        claim_key: Some("claim-i1".to_owned()),
        ..submit_req("i2", "another body under the live claim")
    };
    let err = app
        .submit_memory(&writer.value, &live_claim)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ClaimKeyConflict), "{err:?}");
    let err = app
        .submit_memory(
            &writer.value,
            &submit_req("i1", "another body, the same key"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::IdempotencyDigestMismatch),
        "{err:?}"
    );
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                derives_from: vec![Uuid::from_u128(0xDEAD)],
                ..submit_req("i3", "derived from nothing readable")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::LineageUnknown(_)), "{err:?}");
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("key-----BEGIN-x".to_owned()),
                ..submit_req("i4", "a clean body")
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
    // A revision of a version that is not the served tip.
    let err = app
        .supersede(&writer.value, &supersede_req("sup-0", first, "too early"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TipConflict { .. }), "{err:?}");
    assert_eq!(metered_writes(&app, &writer.value).await, counted);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);

    // At the limit: the live claim_key is still the conflict, a revision
    // adds no memory and is held, and a new claim is the quota.
    app.submit_memory(&writer.value, &submit_req("i5", "the second memory"))
        .await
        .expect("the write that reaches the limit");
    let err = app
        .submit_memory(&writer.value, &live_claim)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ClaimKeyConflict), "{err:?}");
    app.post_verdict(&reviewer.value, first, Verdict::Approve, None)
        .await
        .expect("approve");
    app.supersede(
        &writer.value,
        &supersede_req("sup-1", first, "the canary drains and settles first"),
    )
    .await
    .expect("a revision is no new memory");
    let full = metered_writes(&app, &writer.value).await;
    assert_eq!((full.0, full.2), (2, 3));
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .submit_memory(&writer.value, &submit_req("i6", "one too many"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::QuotaReached(oml_app::domain::signup::QuotaReached {
                quota: Quota::Memories,
                limit: 2,
                used: 2,
            })
        ),
        "{err:?}"
    );
    assert_eq!(metered_writes(&app, &writer.value).await, full);
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// A write past its account's memories, text bytes or monthly writes is
/// refused naming that quota, its limit and what is used, journals nothing
/// and moves no meter; a revision is held to the bytes and the writes and
/// never to the memories (ADR-0071 d2, d3, d8).
#[tokio::test]
async fn a_write_over_quota_is_refused_naming_the_quota_its_limit_and_what_is_used() {
    use oml_app::domain::signup::{Quota, QuotaReached, Quotas};
    let v1 = "twenty bytes of text";
    assert_eq!(v1.len(), 20);
    for (quotas, reached, revision_too) in [
        (
            Quotas::default().with(Quota::Memories, 1),
            QuotaReached {
                quota: Quota::Memories,
                limit: 1,
                used: 1,
            },
            false,
        ),
        (
            Quotas::default().with(Quota::TextBytes, 30),
            QuotaReached {
                quota: Quota::TextBytes,
                limit: 30,
                used: 20,
            },
            true,
        ),
        (
            Quotas::default().with(Quota::WritesPerMonth, 1),
            QuotaReached {
                quota: Quota::WritesPerMonth,
                limit: 1,
                used: 1,
            },
            true,
        ),
    ] {
        let store = MemStore::new();
        let probe = app_over(store.clone());
        let boot = bootstrap(&probe).await;
        let app = metered(probe, boot.tenant_id, quotas);
        let (writer, reviewer) = account_keys(&app, &boot.admin_key.value).await;
        let first = promoted(&app, &writer.value, &reviewer.value, &submit_req("i1", v1)).await;
        let counted = metered_writes(&app, &writer.value).await;
        assert_eq!(counted, (1, 20, 1));
        let head = journal(&store, boot.tenant_id).await.len();
        let err = app
            .submit_memory(&writer.value, &submit_req("i2", "eleven byte"))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::QuotaReached(r) if *r == reached),
            "{reached:?}: {err:?}"
        );
        let revised = app
            .supersede(&writer.value, &supersede_req("sup-1", first, "eleven byte"))
            .await;
        if revision_too {
            let err = revised.unwrap_err();
            assert!(
                matches!(&err, AppError::QuotaReached(r) if *r == reached),
                "{reached:?}: {err:?}"
            );
            assert_eq!(metered_writes(&app, &writer.value).await, counted);
            assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
        } else {
            revised.expect("a revision adds no memory");
            assert_eq!(metered_writes(&app, &writer.value).await, (1, 31, 2));
        }
    }
}

/// A fresh store served under open sign-up into `tenant_id` with these
/// profiles, on a clock the test moves; `tenant_id` of `None` is the
/// bootstrapped tenant's.
async fn metered_on_a_clock(
    profiles: oml_app::types::QuotaProfiles,
    tenant_id: Option<Uuid>,
) -> (TestApp, MemStore, FixedClock, BootstrapResult) {
    let store = MemStore::new();
    let clock = FixedClock::new();
    let probe = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let boot = bootstrap(&probe).await;
    let quotas = profiles
        .get(&profiles.signup_profile)
        .expect("the sign-up profile is declared");
    let app = probe
        .with_signup(oml_app::types::SignupPolicy {
            mode: oml_app::domain::signup::SignupMode::Open,
            tenant_id: tenant_id.unwrap_or(boot.tenant_id),
            issuer: Some(name("root-admin")),
            terms_version: "2026-11-06".to_owned(),
            terms_url: "https://example.com/terms".to_owned(),
            privacy_url: "https://example.com/privacy".to_owned(),
            per_ip_per_hour: 100,
            quotas,
        })
        .with_quota_profiles(profiles);
    (app, store, clock, boot)
}

/// An account on a profile the configuration no longer declares is refused
/// every write as `limit.quota` and still reads, in the minute the profile
/// went and in every minute after: no quota refuses a read, and the
/// refusal of d8 is `limit.quota`, never `limit.rate` (ADR-0071 d5, d8).
#[tokio::test]
async fn an_account_on_an_undeclared_profile_reads_in_every_minute_and_its_writes_are_limit_quota()
{
    use oml_app::domain::signup::{Quota, Quotas};
    use oml_app::types::{ProfileAssignment, QuotaProfiles};
    let declared = QuotaProfiles {
        profiles: [
            ("default".to_owned(), Quotas::default()),
            (
                "gold".to_owned(),
                Quotas::default().with(Quota::Memories, 3),
            ),
        ]
        .into(),
        signup_profile: "default".to_owned(),
    };
    let (app, _store, clock, boot) = metered_on_a_clock(declared, None).await;
    let (writer, _) = account_keys(&app, &boot.admin_key.value).await;
    app.admin_set_profile(
        &boot.admin_key.value,
        "ada",
        &ProfileAssignment {
            profile: "gold".to_owned(),
            overrides: Vec::new(),
        },
    )
    .await
    .expect("gold is declared");
    app.submit_memory(&writer.value, &submit_req("i1", "the canary drains first"))
        .await
        .expect("a write on gold");
    // The configuration stops declaring gold.
    let app = app.with_quota_profiles(QuotaProfiles::only(Quotas::default()));
    let refused_as_quota = |err: AppError| {
        assert!(
            matches!(
                &err,
                AppError::QuotaReached(r)
                    if r.quota == Quota::Memories && r.limit == 0 && r.used == 1
            ),
            "{err:?}"
        );
    };
    // In the minute the profile went, and in the two after it.
    for minute in 0..3 {
        if minute > 0 {
            clock.advance(60);
        }
        let usage = app
            .account_usage(&writer.value)
            .await
            .unwrap_or_else(|e| panic!("minute {minute}: reading its usage answers: {e:?}"));
        assert!(!usage.profile_declared);
        assert_eq!(usage.profile.as_deref(), Some("gold"));
        app.recall(&writer.value, &recall_req("canary"))
            .await
            .unwrap_or_else(|e| panic!("minute {minute}: a recall answers: {e:?}"));
        refused_as_quota(
            app.submit_memory(
                &writer.value,
                &submit_req(&format!("again-{minute}"), "the fleet follows the canary"),
            )
            .await
            .unwrap_err(),
        );
    }
}

/// A write reads its account's limits once: the check before the signature
/// and the ceiling the commit carries are one read, made before the head,
/// so nothing is looked up inside the window a conflicting commit reopens
/// (ADR-0071 d3; #100).
#[tokio::test]
async fn a_write_reads_its_accounts_limits_once() {
    use oml_app::domain::signup::Quotas;
    let (app, store, _clock, boot) =
        metered_on_a_clock(oml_app::types::QuotaProfiles::only(Quotas::default()), None).await;
    let (writer, reviewer) = account_keys(&app, &boot.admin_key.value).await;
    // The first request of the minute reads the rate; these follow it.
    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("i1", "the canary drains first"),
    )
    .await;
    let before = store.account_profile_reads();
    app.submit_memory(
        &writer.value,
        &submit_req("i2", "the fleet follows the canary"),
    )
    .await
    .expect("a second memory");
    assert_eq!(
        store.account_profile_reads() - before,
        1,
        "a new memory reads its account's profile once"
    );
    let before = store.account_profile_reads();
    app.supersede(
        &writer.value,
        &supersede_req("sup-1", first, "the canary drains and settles first"),
    )
    .await
    .expect("a revision");
    assert_eq!(
        store.account_profile_reads() - before,
        1,
        "a revision reads its account's profile once"
    );
}

/// With open sign-up, a key of an account under no limits, one outside the
/// sign-up tenant with no profile assigned, has its limits looked up at the
/// first request of each minute and not at the ones after it, as a key
/// under limits has (ADR-0068 d5; ADR-0071 d5).
#[tokio::test]
async fn a_key_of_an_account_under_no_limits_has_its_limits_looked_up_once_a_minute() {
    use oml_app::domain::signup::Quotas;
    // Sign-up is open into another tenant, so ada's account is under none.
    let (app, store, clock, boot) = metered_on_a_clock(
        oml_app::types::QuotaProfiles::only(Quotas::default()),
        Some(Uuid::from_u128(0x51_6e_00)),
    )
    .await;
    let (writer, _) = account_keys(&app, &boot.admin_key.value).await;
    let before = store.account_profile_reads();
    for _ in 0..3 {
        app.recall(&writer.value, &recall_req("canary"))
            .await
            .expect("a recall");
    }
    assert_eq!(
        store.account_profile_reads() - before,
        1,
        "three requests in one minute look the limits up once"
    );
    clock.advance(60);
    app.recall(&writer.value, &recall_req("canary"))
        .await
        .expect("a recall in the next minute");
    assert_eq!(store.account_profile_reads() - before, 2);
}

/// An account outside the sign-up tenant is under no limits until an admin
/// assigns it a profile, and under none again once the admin takes the
/// profile away; a key that is no admin's may do neither (ADR-0071 d5).
#[tokio::test]
async fn an_account_outside_the_sign_up_tenant_returns_to_no_limits_when_its_profile_is_taken_away()
{
    use oml_app::domain::signup::{Quota, Quotas};
    use oml_app::types::{ProfileAssignment, QuotaProfiles};
    let (app, store, _clock, boot) = metered_on_a_clock(
        QuotaProfiles::only(Quotas::default().with(Quota::Memories, 1)),
        Some(Uuid::from_u128(0x51_6e_00)),
    )
    .await;
    let admin = boot.admin_key.value.as_str();
    let (writer, _) = account_keys(&app, admin).await;
    let limit_of = |usage: &oml_app::types::AccountUsage| {
        usage
            .meters
            .iter()
            .find(|m| m.meter == oml_app::domain::usage::Meter::Memories)
            .expect("the memories meter")
            .limit
    };
    let usage = app.account_usage(&writer.value).await.expect("usage");
    assert_eq!((usage.profile.as_deref(), limit_of(&usage)), (None, None));
    let assigned = app
        .admin_set_profile(
            admin,
            "ada",
            &ProfileAssignment {
                profile: "default".to_owned(),
                overrides: vec![(Quota::Keys, 9)],
            },
        )
        .await
        .expect("assign");
    assert_eq!(
        (assigned.profile.as_deref(), limit_of(&assigned)),
        (Some("default"), Some(1))
    );
    app.submit_memory(&writer.value, &submit_req("i1", "the canary drains first"))
        .await
        .expect("the one memory default admits");
    let refused = app
        .submit_memory(&writer.value, &submit_req("i2", "the fleet follows"))
        .await
        .unwrap_err();
    assert!(matches!(refused, AppError::QuotaReached(_)), "{refused:?}");

    let not_admin = app
        .admin_clear_profile(&writer.value, "ada")
        .await
        .unwrap_err();
    assert!(
        matches!(not_admin, AppError::VerbCeiling { .. }),
        "{not_admin:?}"
    );
    let head = journal(&store, boot.tenant_id).await.len();
    let cleared = app
        .admin_clear_profile(admin, "ada")
        .await
        .expect("an admin takes it away");
    assert_eq!(
        (cleared.profile.as_deref(), limit_of(&cleared)),
        (None, None),
        "no profile, no override, no limit"
    );
    // The clear is an admin act, a raise taken at once under sole_admin:
    // `admin.act` and then `account.profile_set` naming it (ADR-0097 d15;
    // re-review finding server-new-3).
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(events.len(), head + 2);
    let act = &events[head].envelope;
    assert_eq!(act.event_type, "admin.act");
    assert_eq!(act.payload["act"], "raise_limits");
    let last = &events.last().expect("an event").envelope;
    assert_eq!(last.event_type, "account.profile_set");
    assert_eq!(last.payload["profile"], Value::Null);
    assert_eq!(last.payload["overrides"], json!({}));
    assert_eq!(last.payload["act_id"], act.payload["act_id"]);
    app.submit_memory(&writer.value, &submit_req("i2", "the fleet follows"))
        .await
        .expect("under no limits again");
}

// -- the claim kinds skill, document and test (ADR-0080 d1, d2; ADR-0081
// d1, d2; ADR-0086 d1) ------------------------------------------------------

/// A submission of `kind` with no claim key, so the kind derives or
/// requires its own (ADR-0080 d1; ADR-0081 d2; ADR-0086 d1).
fn kind_req(idem: &str, kind: MemoryKind, body: &str, workspace_id: Uuid) -> SubmitRequest {
    SubmitRequest {
        claim_key: None,
        ..submit_kind(idem, kind, body, workspace_id)
    }
}

fn skill_fields(name: &str) -> oml_app::types::KindFields {
    oml_app::types::KindFields::Skill {
        name: name.to_owned(),
        description: "Deploy the service and check it.".to_owned(),
    }
}

/// Whether `err` is a kind field's refusal naming `field`.
fn kind_field_refused(err: &AppError, field: &str) -> bool {
    matches!(err, AppError::KindField(r) if r.field == field)
}

#[tokio::test]
async fn a_skill_is_stored_held_with_its_fields_markdown_and_its_derived_key() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let receipt = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: Some(skill_fields("deploy")),
                ..kind_req("k1", MemoryKind::Skill, "Run the deploy script.", crew)
            },
        )
        .await
        .expect("a skill")
        .receipt;
    assert_eq!(receipt.claim_key, "skill/deploy");
    assert_eq!(receipt.state, "held");
    let row = store
        .memory(boot.tenant_id, receipt.memory_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.kind_fields.as_deref(), Some(&skill_fields("deploy")));
    assert_eq!(row.format.media_type, "text/markdown");
    // The signed submission carries the object.
    let events = journal(&store, boot.tenant_id).await;
    let submitted = events
        .iter()
        .rev()
        .find(|e| e.envelope.payload["artifact_id"] == receipt.memory_id.to_string())
        .expect("the submission");
    assert_eq!(submitted.envelope.payload["skill"]["name"], "deploy");
}

#[tokio::test]
async fn a_skill_body_opening_with_front_matter_is_refused_naming_body() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: Some(skill_fields("deploy")),
                ..kind_req(
                    "k1",
                    MemoryKind::Skill,
                    "---\nname: deploy\n---\nRun it.",
                    crew,
                )
            },
        )
        .await
        .unwrap_err();
    assert!(kind_field_refused(&err, "/body"), "{err:?}");
}

#[tokio::test]
async fn a_skill_needs_its_object_its_key_and_markdown_and_no_other_kind_takes_one() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let refused = |req: SubmitRequest| {
        let (app, writer) = (&app, writer.value.clone());
        async move { app.submit_memory(&writer, &req).await.unwrap_err() }
    };
    let skill = |idem: &str| kind_req(idem, MemoryKind::Skill, "Run it.", crew);
    let err = refused(skill("a")).await;
    assert!(kind_field_refused(&err, "/skill"), "{err:?}");
    let err = refused(SubmitRequest {
        kind_fields: Some(skill_fields("deploy")),
        claim_key: Some("deploy-steps".to_owned()),
        ..skill("b")
    })
    .await;
    assert!(kind_field_refused(&err, "/claim_key"), "{err:?}");
    let err = refused(SubmitRequest {
        kind_fields: Some(skill_fields("deploy")),
        format: Some("text/plain".to_owned()),
        ..skill("c")
    })
    .await;
    assert!(kind_field_refused(&err, "/format"), "{err:?}");
    let err = refused(SubmitRequest {
        kind_fields: Some(skill_fields("guardrails")),
        ..skill("d")
    })
    .await;
    assert!(kind_field_refused(&err, "/skill/name"), "{err:?}");
    let err = refused(SubmitRequest {
        kind_fields: Some(skill_fields("deploy")),
        ..submit_into("e", "A plain memory.", crew)
    })
    .await;
    assert!(kind_field_refused(&err, "/skill"), "{err:?}");
    let big = "a".repeat(32_769);
    let err = refused(SubmitRequest {
        kind_fields: Some(skill_fields("big")),
        ..kind_req("f", MemoryKind::Skill, &big, crew)
    })
    .await;
    assert!(matches!(err, AppError::SkillBodyTooLarge), "{err:?}");
}

#[tokio::test]
async fn a_skill_successor_keeps_its_name_and_may_change_its_description() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let skill = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            kind_fields: Some(skill_fields("deploy")),
            ..kind_req("k1", MemoryKind::Skill, "Run the deploy script.", crew)
        },
    )
    .await;
    let err = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                kind_fields: Some(skill_fields("release")),
                ..supersede_req("k1-2", skill, "Run the release script.")
            },
        )
        .await
        .unwrap_err();
    assert!(kind_field_refused(&err, "/skill/name"), "{err:?}");
    let err = app
        .supersede(
            &writer.value,
            &supersede_req("k1-3", skill, "Run the deploy script twice."),
        )
        .await
        .unwrap_err();
    assert!(kind_field_refused(&err, "/skill"), "{err:?}");
    let successor = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                kind_fields: Some(oml_app::types::KindFields::Skill {
                    name: "deploy".to_owned(),
                    description: "Deploy, then check the health page.".to_owned(),
                }),
                ..supersede_req("k1-4", skill, "Run the deploy script, then check.")
            },
        )
        .await
        .expect("a successor that keeps the name");
    assert_eq!(successor.receipt.claim_key, "skill/deploy");
}

#[tokio::test]
async fn a_document_over_4096_passages_is_refused_too_many_passages() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let body: String = (0..=4096).map(|i| format!("## H{i}\nx\n")).collect();
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("doc/big".to_owned()),
                ..kind_req("p1", MemoryKind::Document, &body, crew)
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::TooManyPassages { count: 4097 }),
        "{err:?}"
    );
    let fits: String = (0..4096).map(|i| format!("## H{i}\nx\n")).collect();
    app.submit_memory(
        &writer.value,
        &SubmitRequest {
            claim_key: Some("doc/fits".to_owned()),
            ..kind_req("p2", MemoryKind::Document, &fits, crew)
        },
    )
    .await
    .expect("4,096 passages fit");
}

#[tokio::test]
async fn recall_serves_one_hit_per_document_its_best_passage() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana-reviewer", crew).await;
    let body = "# Deploy guide\n\nWhat the guide covers.\n\n## Install\n\n\
                Run the zebra installer with quokka flags.\n\n## Rollback\n\n\
                Undo the zebra install.\n";
    let doc = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &kind_req("g1", MemoryKind::Document, body, crew),
    )
    .await;
    let note = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_into("g2", "The zebra fleet runs quokka.", crew),
    )
    .await;
    let recall = app
        .recall(&writer.value, &recall_req("zebra quokka"))
        .await
        .expect("recall");
    let ids: Vec<Uuid> = recall
        .hits
        .iter()
        .map(|h| h.served.memory.memory_id)
        .collect();
    assert_eq!(
        ids.iter().filter(|id| **id == doc).count(),
        1,
        "one hit for the document: {ids:?}"
    );
    assert!(ids.contains(&note), "{ids:?}");
    let hit = recall
        .hits
        .iter()
        .find(|h| h.served.memory.memory_id == doc)
        .expect("the document's hit");
    let passage = hit.passage.as_ref().expect("a passage");
    assert_eq!(passage.fragment, "install");
    assert_eq!((passage.start_line, passage.end_line), (5, 7));
    assert_eq!(passage.heading_path, vec!["Deploy guide", "Install"]);
    assert_eq!(
        hit.served.memory.body,
        "## Install\n\nRun the zebra installer with quokka flags."
    );
    assert_eq!(
        hit.served.memory.body_bytes,
        hit.served.memory.body.len() as u64
    );
    assert_eq!(hit.more_passages, 1, "Rollback also says zebra");
    assert!(
        hit.uri
            .as_deref()
            .is_some_and(|u| u.ends_with("/doc/deploy-guide?passage=install")),
        "{:?}",
        hit.uri
    );
    let memory = recall
        .hits
        .iter()
        .find(|h| h.served.memory.memory_id == note)
        .expect("the memory's hit");
    assert!(memory.passage.is_none() && memory.uri.is_none());
    assert_eq!(memory.more_passages, 0);
}

#[tokio::test]
async fn a_recall_of_k_10_answers_10_hits_when_one_document_has_30_matching_passages() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana-reviewer", crew).await;
    let mut body = String::from("# Wombat manual\n\nHow the wombat is kept.\n\n");
    for n in 1..=30 {
        body.push_str(&format!(
            "## Part {n}\n\nThe wombat step {n} is written down.\n\n"
        ));
    }
    let doc = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &kind_req("w0", MemoryKind::Document, &body, crew),
    )
    .await;
    for n in 0..20 {
        promoted(
            &app,
            &writer.value,
            &reviewer.value,
            &submit_into(
                &format!("w{}", n + 1),
                &format!("A wombat note numbered {n} for keeper {}.", n * 7 + 3),
                crew,
            ),
        )
        .await;
    }
    let recall = app
        .recall(&writer.value, &recall_req("wombat"))
        .await
        .expect("recall");
    let mut ids: Vec<Uuid> = recall
        .hits
        .iter()
        .map(|h| h.served.memory.memory_id)
        .collect();
    assert_eq!(ids.len(), 10, "k = 10 answers 10 hits");
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 10, "one hit per version");
    let wide = app
        .recall(
            &writer.value,
            &RecallRequest {
                k: 50,
                ..recall_req("wombat")
            },
        )
        .await
        .expect("recall");
    assert_eq!(wide.hits.len(), 21, "20 memories and the document");
    let hit = wide
        .hits
        .iter()
        .find(|h| h.served.memory.memory_id == doc)
        .expect("the document");
    assert_eq!(
        hit.more_passages, 30,
        "its intro and 29 other parts say wombat"
    );
}

#[tokio::test]
async fn a_section_query_on_a_300_line_document_returns_that_passage_with_its_fragment_and_lines() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana-reviewer", crew).await;
    // A title line, then 30 sections of ten lines: heading, blank, eight
    // lines of text; section 17 alone names the wombat.
    let mut body = String::from("# Operations manual\n");
    for n in 1..=30 {
        body.push_str(&format!("## Section {n}\n\n"));
        for line in 1..=8 {
            if n == 17 && line == 4 {
                body.push_str("Feed the wombat before the night shift.\n");
            } else {
                body.push_str(&format!("Routine step {line} of section {n}.\n"));
            }
        }
    }
    assert_eq!(body.lines().count(), 301);
    let doc = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &kind_req("m1", MemoryKind::Document, &body, crew),
    )
    .await;
    let recall = app
        .recall(&writer.value, &recall_req("wombat"))
        .await
        .expect("recall");
    assert_eq!(recall.hits.len(), 1);
    let hit = &recall.hits[0];
    assert_eq!(hit.served.memory.memory_id, doc);
    let passage = hit.passage.as_ref().expect("a passage");
    assert_eq!(passage.fragment, "section-17");
    // Section n starts on line 2 + 10 (n - 1) and ends 9 lines on.
    assert_eq!((passage.start_line, passage.end_line), (162, 171));
    assert!(hit.served.memory.body.starts_with("## Section 17\n"));
    assert!(hit.served.memory.body.contains("Feed the wombat"));
    assert_eq!(hit.more_passages, 0);
}

#[tokio::test]
async fn a_document_takes_its_key_and_title_from_its_first_heading_or_a_sent_key() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let receipt = app
        .submit_memory(
            &writer.value,
            &kind_req(
                "d1",
                MemoryKind::Document,
                "intro\n# Release Notes\n## Fixes\n- one",
                crew,
            ),
        )
        .await
        .expect("a document")
        .receipt;
    assert_eq!(receipt.claim_key, "doc/release-notes");
    let row = store
        .memory(boot.tenant_id, receipt.memory_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(
        row.kind_fields.as_deref(),
        Some(&oml_app::types::KindFields::Document {
            title: Some("Release Notes".to_owned())
        })
    );
    assert_eq!(row.format.media_type, "text/markdown");
    let sent = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("doc/ops/runbook".to_owned()),
                ..kind_req("d2", MemoryKind::Document, "No heading.", crew)
            },
        )
        .await
        .expect("a document with a sent key");
    let row = store
        .memory(boot.tenant_id, sent.receipt.memory_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(
        row.kind_fields.as_deref(),
        Some(&oml_app::types::KindFields::Document {
            title: Some("runbook".to_owned())
        })
    );
    for (idem, key) in [("d3", Some("docs/runbook")), ("d4", None)] {
        let err = app
            .submit_memory(
                &writer.value,
                &SubmitRequest {
                    claim_key: key.map(str::to_owned),
                    ..kind_req(idem, MemoryKind::Document, "No heading.", crew)
                },
            )
            .await
            .unwrap_err();
        assert!(kind_field_refused(&err, "/claim_key"), "{err:?}");
    }
}

#[tokio::test]
async fn a_test_case_needs_its_shape_and_a_test_key() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let shape = Some(oml_app::types::KindFields::Test {
        shape: oml_app::domain::claim_kinds::TestShape::Recall,
    });
    let case = |idem: &str| {
        kind_req(
            idem,
            MemoryKind::Test,
            r#"{"query":"runbook","expected":["doc/runbook"],"within":3}"#,
            crew,
        )
    };
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("test/finds-the-runbook".to_owned()),
                ..case("t1")
            },
        )
        .await
        .unwrap_err();
    assert!(kind_field_refused(&err, "/test"), "{err:?}");
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: shape.clone(),
                ..case("t2")
            },
        )
        .await
        .unwrap_err();
    assert!(kind_field_refused(&err, "/claim_key"), "{err:?}");
    let receipt = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: shape,
                claim_key: Some("test/finds-the-runbook".to_owned()),
                ..case("t3")
            },
        )
        .await
        .expect("a test case")
        .receipt;
    assert_eq!(receipt.claim_key, "test/finds-the-runbook");
    assert_eq!(receipt.state, "held");
}

#[tokio::test]
async fn an_agent_reviewer_key_is_refused_on_a_skill_and_approves_a_document_and_a_test_case() {
    let app = app();
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    let written = |req: SubmitRequest| {
        let (app, writer) = (&app, writer.value.clone());
        async move {
            app.submit_memory(&writer, &req)
                .await
                .expect("submit")
                .receipt
                .memory_id
        }
    };
    let skill = written(SubmitRequest {
        kind_fields: Some(skill_fields("deploy")),
        ..kind_req("a1", MemoryKind::Skill, "Run the deploy script.", crew)
    })
    .await;
    let err = app
        .post_verdict(&crew_reviewer.value, skill, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(person_required(&err, MemoryKind::Skill), "{err:?}");
    let document = written(kind_req(
        "a2",
        MemoryKind::Document,
        "# Runbook\nStep one.",
        crew,
    ))
    .await;
    let case = written(SubmitRequest {
        kind_fields: Some(oml_app::types::KindFields::Test {
            shape: oml_app::domain::claim_kinds::TestShape::Document,
        }),
        claim_key: Some("test/runbook-parses".to_owned()),
        ..kind_req(
            "a3",
            MemoryKind::Test,
            r#"{"document":"doc/runbook"}"#,
            crew,
        )
    })
    .await;
    for id in [document, case] {
        let outcome = app
            .post_verdict(&crew_reviewer.value, id, Verdict::Approve, None)
            .await
            .expect("agents approve knowledge");
        assert_eq!(outcome.state, MemoryStatus::Promoted);
    }
}

#[tokio::test]
async fn a_veto_in_a_skill_description_or_a_document_title_refuses_the_write_and_journals_nothing()
{
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let before = journal(&store, boot.tenant_id).await.len();
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: Some(oml_app::types::KindFields::Skill {
                    name: "deploy".to_owned(),
                    description: "-----BEGIN PRIVATE KEY".to_owned(),
                }),
                ..kind_req("v1", MemoryKind::Skill, "Run it.", crew)
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
    let err = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                kind_fields: Some(oml_app::types::KindFields::Document {
                    title: Some("-----BEGIN PRIVATE KEY".to_owned()),
                }),
                ..kind_req("v2", MemoryKind::Document, "Body.", crew)
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ScanVeto(_)), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}

// -- the person lane of the instruction class (ADR-0074 d19; ADR-0080 d16)

#[tokio::test]
async fn review_next_never_serves_an_agent_reviewer_a_steering_version_it_cannot_approve() {
    let app = app();
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    app.submit_memory(
        &writer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
    )
    .await
    .expect("steering");
    let memory = app
        .submit_memory(&writer.value, &submit_into("m1", "Quotes drift.", crew))
        .await
        .expect("a memory")
        .receipt
        .memory_id;
    let served = app
        .review_next(&crew_reviewer.value)
        .await
        .expect("review next")
        .expect("the memory");
    assert_eq!(served.memory.memory_id, memory);
    // Nothing else: the steering is not this key's to judge.
    app.post_verdict(&crew_reviewer.value, memory, Verdict::Approve, None)
        .await
        .expect("agents approve knowledge");
    assert_eq!(
        app.review_next(&crew_reviewer.value).await.expect("next"),
        None
    );
    assert_eq!(
        app.review_next_needing(
            &crew_reviewer.value,
            Some(oml_app::types::ReviewLane::Person)
        )
        .await
        .expect("next"),
        None
    );
}

#[tokio::test]
async fn review_next_never_serves_an_agent_reviewer_a_memory_successor_of_steering() {
    let app = app();
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let steering = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
    )
    .await;
    let successor = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                kind: Some(MemoryKind::Memory),
                ..supersede_req("s1-mem", steering, "Quotes are in USD/t.")
            },
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    assert_eq!(
        app.review_next(&crew_reviewer.value).await.expect("next"),
        None
    );
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("next")
        .expect("a person is served it");
    assert_eq!(served.memory.memory_id, successor);
}

#[tokio::test]
async fn needs_person_serves_only_the_person_lane() {
    let app = app();
    let (_boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let memory = app
        .submit_memory(&writer.value, &submit_into("m1", "Quotes drift.", crew))
        .await
        .expect("a memory")
        .receipt
        .memory_id;
    let rule = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("a guardrail")
        .receipt
        .memory_id;
    let lane = Some(oml_app::types::ReviewLane::Person);
    let served = app
        .review_next_needing(&reviewer.value, lane)
        .await
        .expect("next")
        .expect("the guardrail");
    assert_eq!(served.memory.memory_id, rule);
    app.post_verdict(&reviewer.value, rule, Verdict::Approve, None)
        .await
        .expect("a person approves");
    assert_eq!(
        app.review_next_needing(&reviewer.value, lane)
            .await
            .expect("next"),
        None,
        "the memory {memory} is not in the person lane"
    );
    // The listing narrows the same way and counts the lane per author.
    let page = app
        .review_held(
            &reviewer.value,
            &oml_app::types::HeldListingRequest {
                limit: 50,
                needs: lane,
                ..Default::default()
            },
        )
        .await
        .expect("the listing");
    assert!(page.items.is_empty());
    assert_eq!(page.lane_authors, Some(Vec::new()));
}

#[tokio::test]
async fn the_person_lane_is_served_round_robin_across_author_keys() {
    let app = app();
    let (boot, crew, _team, flood, reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let other = agent(&app, admin, "other-writer", crew).await;
    let mut flooded = Vec::new();
    for n in 0..3 {
        flooded.push(
            app.submit_memory(
                &flood.value,
                &submit_kind(
                    &format!("f{n}"),
                    MemoryKind::Steering,
                    &format!("Flood rule {n}."),
                    crew,
                ),
            )
            .await
            .expect("steering")
            .receipt
            .memory_id,
        );
    }
    let lone = app
        .submit_memory(
            &other.value,
            &submit_kind("o1", MemoryKind::Steering, "The other rule.", crew),
        )
        .await
        .expect("steering")
        .receipt
        .memory_id;
    let lane = Some(oml_app::types::ReviewLane::Person);
    let page = app
        .review_held(
            &reviewer.value,
            &oml_app::types::HeldListingRequest {
                limit: 50,
                needs: lane,
                ..Default::default()
            },
        )
        .await
        .expect("the listing");
    let mut counts = page.lane_authors.expect("the lane's counts");
    counts.sort_by_key(|(_, n)| *n);
    assert_eq!(
        counts.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
        vec![1, 3]
    );
    // Round-robin across author keys (the operator, 2026-11-17): each
    // reviewer key claims one, and the other author's one row comes second,
    // after the flood's oldest, though it was written last.
    let mut order = Vec::new();
    for n in 0..4 {
        let person = issue(&app, admin, Role::Reviewer, &format!("person-{n}"), crew).await;
        let served = app
            .review_next_needing(&person.value, lane)
            .await
            .expect("next")
            .expect("a lane row");
        order.push(served.memory.memory_id);
    }
    assert_eq!(order, vec![flooded[0], lone, flooded[1], flooded[2]]);
}

#[tokio::test]
async fn a_person_reviewer_is_served_instructions_and_knowledge() {
    let app = app();
    let (_boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    let steering = app
        .submit_memory(
            &writer.value,
            &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
        )
        .await
        .expect("steering")
        .receipt
        .memory_id;
    let memory = app
        .submit_memory(&writer.value, &submit_into("m1", "Quotes drift.", crew))
        .await
        .expect("a memory")
        .receipt
        .memory_id;
    let mut served = Vec::new();
    while let Some(next) = app.review_next(&reviewer.value).await.expect("next") {
        let id = next.memory.memory_id;
        served.push(id);
        app.post_verdict(&reviewer.value, id, Verdict::Approve, None)
            .await
            .expect("a person approves both");
    }
    assert_eq!(served, vec![steering, memory]);
}

#[tokio::test]
async fn a_documents_heading_title_past_200_characters_is_stored_cut_to_200() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let heading = "é".repeat(250);
    let receipt = app
        .submit_memory(
            &writer.value,
            &SubmitRequest {
                claim_key: Some("doc/long".to_owned()),
                ..kind_req(
                    "d1",
                    MemoryKind::Document,
                    &format!("# {heading}\nBody."),
                    crew,
                )
            },
        )
        .await
        .expect("a document")
        .receipt;
    let row = store
        .memory(boot.tenant_id, receipt.memory_id)
        .await
        .expect("read")
        .expect("row");
    let Some(oml_app::types::KindFields::Document { title: Some(title) }) =
        row.kind_fields.as_deref()
    else {
        panic!("a document's title");
    };
    assert_eq!(title.chars().count(), 200);
}

#[tokio::test]
async fn a_lane_claim_a_crew_key_holds_is_not_counted_for_its_verdict_without_a_serve_id() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let crew_reviewer = agent_reviewer(&app, admin, "crew-reviewer", crew).await;
    let steering = app
        .submit_memory(
            &writer.value,
            &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
        )
        .await
        .expect("steering")
        .receipt
        .memory_id;
    // A claim taken before the lane, as the store kept it.
    let stranded = store
        .review_claim_next(
            boot.tenant_id,
            "crew-reviewer",
            crew_reviewer.key_id,
            &[crew],
            oml_app::types::ReviewLane::Any,
        )
        .await
        .expect("claim")
        .expect("the steering");
    assert_eq!(stranded.memory_id, steering);
    let memory = app
        .submit_memory(&writer.value, &submit_into("m1", "Quotes drift.", crew))
        .await
        .expect("a memory")
        .receipt
        .memory_id;
    app.review_next(&crew_reviewer.value)
        .await
        .expect("next")
        .expect("the memory");
    let outcome = app
        .review_verdict(
            &crew_reviewer.value,
            &oml_app::types::VerdictRequest {
                serve: None,
                verdict: Verdict::Approve,
                reason: None,
                idempotency_key: "v-no-serve".to_owned(),
                attests_not_source_author: false,
            },
        )
        .await
        .expect("the one claim it may judge");
    assert_eq!(outcome.memory_id, memory);
}

/// The ids `key`'s scoped listing of `crew` serves.
async fn listed(app: &TestApp, key: &str, crew: &str) -> Vec<Uuid> {
    app.list_memories(
        key,
        &ListRequest {
            anchor: oml_app::types::AnchorFilter::default(),
            own: false,
            workspace: Some(by_name(crew)),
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
        },
    )
    .await
    .expect("list")
    .items
    .iter()
    .map(|m| m.memory.memory_id)
    .collect()
}

/// A claim with two promoted versions, `v1` replaced by the tip `v2`:
/// (store, app, bootstrap, writer, reader, v1, v2).
async fn two_promoted_versions() -> (
    MemStore,
    TestApp,
    BootstrapResult,
    IssuedKey,
    IssuedKey,
    Uuid,
    Uuid,
) {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dm1", "the canary drains first"),
    )
    .await;
    let v2 = app
        .supersede(
            &writer.value,
            &supersede_req("dm2", v1, "the canary drains and settles first"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, v2, Verdict::Approve, None)
        .await
        .expect("ratify v2");
    (store, app, boot, writer, reader, v1, v2)
}

#[tokio::test]
async fn a_demoted_version_is_not_served_and_keeps_its_text() {
    let (store, app, boot, writer, reader, _v1, v2) = two_promoted_versions().await;
    demote(&app, &boot.admin_key.value, v2)
        .await
        .expect("demote the tip");
    assert!(!hit_ids(&app, &reader.value, "settles").await.contains(&v2));
    assert!(!listed(&app, &reader.value, "crew").await.contains(&v2));
    assert!(matches!(
        app.get_memory(&reader.value, v2).await.unwrap_err(),
        AppError::NotFound
    ));
    let row = store
        .memory(boot.tenant_id, v2)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Demoted);
    assert!(!row.is_tip);
    assert_eq!(
        row.body, "the canary drains and settles first",
        "R4: the bytes stay"
    );
    // Its author reads the state every read reports.
    let own = app.get_memory(&writer.value, v2).await.expect("own get");
    assert_eq!(own.memory.status, MemoryStatus::Demoted);
    let types = types_since(&store, boot.tenant_id, 0).await;
    assert_eq!(
        types[types.len() - 2..],
        [event_types::LIFECYCLE_DEMOTE, event_types::ADMIN_FIX]
    );
}

#[tokio::test]
async fn demoting_the_tip_serves_the_previous_promoted_version() {
    let (store, app, boot, _writer, reader, v1, v2) = two_promoted_versions().await;
    let demotion = demote(&app, &boot.admin_key.value, v2)
        .await
        .expect("demote the tip");
    assert_eq!(demotion.served_id, Some(v1));
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![v1]);
    assert_eq!(listed(&app, &reader.value, "crew").await, vec![v1]);
    assert!(app.get_memory(&reader.value, v1).await.is_ok());
    let tip = store
        .claim_tip(
            boot.tenant_id,
            demotion_workspace(&store, boot.tenant_id, v1).await,
            "claim-dm1",
        )
        .await
        .expect("tip")
        .expect("a tip");
    assert_eq!(tip.memory_id, v1);
    let mut events = journal(&store, boot.tenant_id).await;
    events.pop().expect("the admin.fix");
    let event = events.pop().expect("an event");
    assert_eq!(event.envelope.event_type, event_types::LIFECYCLE_DEMOTE);
    assert_eq!(event.envelope.payload["artifact_id"], json!(v2.to_string()));
    assert_eq!(
        event.envelope.payload["restored_artifact_id"],
        json!(v1.to_string())
    );
    assert_eq!(event.envelope.api_key_id, Some(boot.admin_key.key_id));
}

/// The workspace of `id`.
async fn demotion_workspace(store: &MemStore, tenant: Uuid, id: Uuid) -> Uuid {
    store
        .memory(tenant, id)
        .await
        .expect("memory")
        .expect("row")
        .workspace_id
}

#[tokio::test]
async fn demoting_the_only_promoted_version_serves_nothing_for_the_claim() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let only = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dm-only", "the pager rota starts monday"),
    )
    .await;
    let demotion = demote(&app, &boot.admin_key.value, only)
        .await
        .expect("demote");
    assert_eq!(demotion.served_id, None);
    assert!(hit_ids(&app, &reader.value, "pager rota").await.is_empty());
    assert!(listed(&app, &reader.value, "crew").await.is_empty());
    assert!(
        store
            .claim_tip(boot.tenant_id, crew, "claim-dm-only")
            .await
            .expect("tip")
            .is_none()
    );
}

/// A new write to a claim whose only approved version an admin demoted
/// continues its numbers and replaces nothing; the reviewer it is served to
/// is told which versions were demoted and by which fix, and the author's
/// own read, which no reviewer reads from, is not (ADR-0089 O8; #503).
#[tokio::test]
async fn a_held_version_continuing_a_fully_demoted_claim_tells_its_reviewer_which_fix_demoted_it() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let only = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dm-back", "the pager rota starts monday"),
    )
    .await;
    let demotion = demote(&app, &boot.admin_key.value, only)
        .await
        .expect("demote");
    let mut again = submit_req("dm-back", "the pager rota starts tuesday");
    again.idempotency_key = "dm-back-2".to_owned();
    let back = app
        .submit_memory(&writer.value, &again)
        .await
        .expect("a fully demoted claim is written again")
        .receipt
        .memory_id;
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the new version is served");
    assert_eq!(served.memory.memory_id, back);
    assert_eq!(served.memory.version, 2, "it continues the claim's numbers");
    assert_eq!(served.memory.replaces, None);
    let continues = served
        .continues_demoted
        .as_deref()
        .expect("the reviewer is told");
    assert_eq!(continues.versions, vec![1]);
    assert_eq!(continues.fix_ids, vec![demotion.fix_id]);
    let own = app.get_memory(&writer.value, back).await.expect("own read");
    assert_eq!(
        own.continues_demoted, None,
        "only the review surfaces say so"
    );
}

/// `continues_demoted.fix_ids` lists every admin fix on the claim,
/// whichever version it names: an edit that demoted nothing is listed
/// beside the two demotions (ADR-0089 O8, the note of 2026-12-03; #503).
#[tokio::test]
async fn a_continued_claim_lists_every_admin_fix_on_it_not_only_the_fixes_that_demoted_its_versions()
 {
    use oml_app::types::FixAct;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dm-every", "the pager rota starts monday"),
    )
    .await;
    let edit = app
        .admin_fix(
            admin,
            &fix_req(
                FixAct::Edit,
                v1,
                Some("the pager rota starts on monday at nine"),
            ),
        )
        .await
        .expect("an admin edit")
        .fix()
        .cloned()
        .expect("an edit is a fix");
    let v2 = edit.served_id.expect("an edit serves a version");
    let tip_demotion = demote(&app, admin, v2).await.expect("demote the edit");
    assert_eq!(
        tip_demotion.served_id,
        Some(v1),
        "demoting the edit serves the version it named again"
    );
    let last_demotion = demote(&app, admin, v1).await.expect("demote the original");
    let mut again = submit_req("dm-every", "the pager rota starts tuesday");
    again.idempotency_key = "dm-every-3".to_owned();
    let back = app
        .submit_memory(&writer.value, &again)
        .await
        .expect("a fully demoted claim is written again")
        .receipt
        .memory_id;
    let served = app
        .review_next(&reviewer.value)
        .await
        .expect("review next")
        .expect("the new version is served");
    assert_eq!(served.memory.memory_id, back);
    assert_eq!(served.memory.version, 3);
    let continues = served
        .continues_demoted
        .as_deref()
        .expect("the reviewer is told");
    assert_eq!(continues.versions, vec![1, 2]);
    let mut listed = continues.fix_ids.clone();
    listed.sort();
    let mut every = vec![edit.fix_id, tip_demotion.fix_id, last_demotion.fix_id];
    every.sort();
    assert_eq!(
        listed, every,
        "the edit, which demoted nothing, is listed too"
    );
}

#[tokio::test]
async fn demoting_a_superseded_version_moves_no_tip() {
    let (store, app, boot, _writer, reader, v1, v2) = two_promoted_versions().await;
    let demotion = demote(&app, &boot.admin_key.value, v1)
        .await
        .expect("any approved version is demotable");
    assert_eq!(demotion.served_id, None);
    assert_eq!(hit_ids(&app, &reader.value, "canary").await, vec![v2]);
    let v1_row = store
        .memory(boot.tenant_id, v1)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(v1_row.status, MemoryStatus::Demoted);
    // A demotion of the tip now returns nothing: the version below is
    // demoted.
    let tip = demote(&app, &boot.admin_key.value, v2)
        .await
        .expect("demote the tip");
    assert_eq!(tip.served_id, None);
    assert!(hit_ids(&app, &reader.value, "canary").await.is_empty());
}

#[tokio::test]
async fn only_a_promoted_version_can_be_demoted_and_only_by_an_admin_key() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let held = app
        .submit_memory(&writer.value, &submit_req("dm-held", "the build is green"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let before = journal(&store, boot.tenant_id).await.len();
    assert!(matches!(
        demote(&app, &boot.admin_key.value, held).await.unwrap_err(),
        AppError::FixTargetNotPromoted { .. }
    ));
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        before,
        "a refusal journals nothing"
    );
    let served = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dm-served", "the build is red"),
    )
    .await;
    let mid = journal(&store, boot.tenant_id).await.len();
    for key in [&writer.value, &reviewer.value] {
        assert!(matches!(
            demote(&app, key, served).await.unwrap_err(),
            AppError::VerbCeiling { verb: "fix", .. }
        ));
        assert!(matches!(
            erase(&app, key, served).await.unwrap_err(),
            AppError::VerbCeiling { verb: "fix", .. }
        ));
    }
    assert!(matches!(
        demote(&app, &boot.admin_key.value, Uuid::from_u128(7))
            .await
            .unwrap_err(),
        AppError::NotFound
    ));
    assert_eq!(journal(&store, boot.tenant_id).await.len(), mid);
}

/// A concurrent fix demotes v1 just before the fix of v2 reads the
/// journal's head: the fix act reads its claim after that head, so it sees
/// v1 demoted and restores nothing, and the claim serves no version.
#[tokio::test]
async fn a_demotion_that_reads_after_a_racing_demotion_restores_nothing() {
    let (store, app, boot, _writer, _reader, v1, v2) = two_promoted_versions().await;
    let app = std::sync::Arc::new(app);
    let racing = std::sync::Arc::clone(&app);
    let admin = boot.admin_key.value.clone();
    store.before_next_head_read(async move {
        demote(&racing, admin.as_str(), v1)
            .await
            .expect("the racing demotion of v1");
    });
    let fix = demote(&app, &boot.admin_key.value, v2)
        .await
        .expect("the demotion of v2");
    assert_eq!(fix.served_id, None, "v1 is demoted, so nothing is restored");
    for id in [v1, v2] {
        let row = store
            .memory(boot.tenant_id, id)
            .await
            .expect("memory")
            .expect("row");
        assert_eq!(row.status, MemoryStatus::Demoted);
        assert!(!row.is_tip);
    }
}

#[tokio::test]
async fn an_erased_version_serves_no_text_to_recall_the_listing_or_get() {
    let (store, app, boot, writer, reader, v1, v2) = two_promoted_versions().await;
    erase(&app, &boot.admin_key.value, v2).await.expect("erase");
    assert!(hit_ids(&app, &reader.value, "canary").await.is_empty());
    assert!(hit_ids(&app, &writer.value, "canary").await.is_empty());
    assert!(listed(&app, &reader.value, "crew").await.is_empty());
    for id in [v1, v2] {
        assert!(matches!(
            app.get_memory(&reader.value, id).await.unwrap_err(),
            AppError::NotFound
        ));
        // Its author reads absence with provenance: the state, the digest,
        // no text (ADR-0005 d2).
        let own = app.get_memory(&writer.value, id).await.expect("own get");
        assert_eq!(own.memory.status, MemoryStatus::Erased);
        assert!(own.memory.body.is_empty());
        let row = store
            .memory(boot.tenant_id, id)
            .await
            .expect("memory")
            .expect("row");
        assert!(row.body.is_empty());
        assert!(row.body_digest.starts_with("sha256:"), "the digest stays");
        assert!(!row.is_tip);
    }
    let mut events = journal(&store, boot.tenant_id).await;
    events.pop().expect("the admin.fix");
    let event = events.pop().expect("an event");
    assert_eq!(event.envelope.event_type, event_types::LIFECYCLE_ERASE);
    assert_eq!(
        event.envelope.payload["artifact_ids"],
        json!([v1.to_string(), v2.to_string()]),
        "an erase takes every version of the claim"
    );
    assert!(matches!(
        erase(&app, &boot.admin_key.value, v1).await.unwrap_err(),
        AppError::Transition(_)
    ));
}

/// A demotion of a retirement or of a vocabulary term is refused by name
/// and journals nothing (ADR-0089 d16, note of 2026-11-18).
#[tokio::test]
async fn demoting_a_retirement_or_a_vocabulary_term_is_refused_by_name_and_journals_nothing() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let (writer, _reader, reviewer) = crew_keys(&app, admin, crew).await;
    let term = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &SubmitRequest {
            on_similar: Default::default(),
            kind: MemoryKind::Term,
            ..submit_req("dk-term", "canary: a staged rollout slice")
        },
    )
    .await;
    let memory = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("dk-ret", "the canary drains first"),
    )
    .await;
    let retirement = app
        .supersede(
            &writer.value,
            &retire_req("dk-ret-2", memory, "no canary now"),
        )
        .await
        .expect("retire")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, retirement, Verdict::Approve, None)
        .await
        .expect("ratify the retirement");
    let before = journal(&store, boot.tenant_id).await.len();
    for (id, kind, retires) in [
        (term, MemoryKind::Term, false),
        (retirement, MemoryKind::Memory, true),
    ] {
        let err = demote(&app, admin, id).await.unwrap_err();
        assert!(
            matches!(
                err,
                AppError::DemoteKindUnsupported { kind: k, retirement: r } if k == kind && r == retires
            ),
            "{err:?}"
        );
        assert!(
            err.to_string()
                .contains("lifecycle.demote_kind_unsupported"),
            "{err}"
        );
    }
    assert_eq!(
        journal(&store, boot.tenant_id).await.len(),
        before,
        "a refusal journals nothing"
    );
    for id in [term, retirement] {
        let row = store
            .memory(boot.tenant_id, id)
            .await
            .expect("memory")
            .expect("row");
        assert_eq!(row.status, MemoryStatus::Promoted);
        assert!(row.is_tip);
    }
}

/// Demoting a steering tip takes it out of every recall's steering and
/// serves the steering version below it again (ADR-0089 d16).
#[tokio::test]
async fn demoting_a_steering_tip_serves_the_steering_version_below_it() {
    let app = app();
    let (boot, crew) = fix_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = issue(&app, admin, Role::Submitter, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind(
            "dst",
            MemoryKind::Steering,
            "Quote validity dates are mandatory.",
            crew,
        ),
    )
    .await;
    let v2 = app
        .supersede(
            &writer.value,
            &supersede_req(
                "dst-2",
                v1,
                "Quote validity dates and currencies are mandatory.",
            ),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, v2, Verdict::Approve, None)
        .await
        .expect("ratify v2");
    let steering = || async {
        steering_ids(
            &app.recall(&reader.value, &recall_req("quote"))
                .await
                .expect("recall"),
        )
    };
    assert_eq!(steering().await, vec![v2]);
    let demotion = demote(&app, admin, v2).await.expect("demote");
    assert_eq!(demotion.served_id, Some(v1));
    assert_eq!(steering().await, vec![v1], "v1 steers again");
    demote(&app, admin, v1).await.expect("demote v1");
    assert!(steering().await.is_empty(), "no steering is served");
}

#[tokio::test]
async fn an_erase_takes_the_claims_held_version_off_the_review_queue() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("er-q", "the canary drains first"),
    )
    .await;
    let held = app
        .supersede(
            &writer.value,
            &supersede_req("er-q2", v1, "the canary drains last"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    erase(&app, &boot.admin_key.value, v1).await.expect("erase");
    let row = store
        .memory(boot.tenant_id, held)
        .await
        .expect("memory")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Erased);
    assert!(
        app.review_next(&reviewer.value)
            .await
            .expect("review next")
            .is_none()
    );
}

#[tokio::test]
async fn the_chain_verifies_after_an_erase_and_a_demotion() {
    let (_store, app, boot, _writer, _reader, v1, v2) = two_promoted_versions().await;
    demote(&app, &boot.admin_key.value, v2)
        .await
        .expect("demote");
    erase(&app, &boot.admin_key.value, v1).await.expect("erase");
    let head = app
        .verify_chain(&boot.admin_key.value)
        .await
        .expect("the chain verifies");
    assert!(head.seq > 0);
}

// -- Withdraw (ADR-0083 d13; #401) -------------------------------------------

fn withdraw_req(idem: &str, id: Uuid, reason: Option<&str>) -> oml_app::types::WithdrawRequest {
    oml_app::types::WithdrawRequest {
        idempotency_key: idem.to_owned(),
        memory_id: id,
        reason: reason.map(str::to_owned),
    }
}

/// An agent's key withdraws its own held version: the version is kept as
/// `withdrawn`, leaves the review queue, is journalled `memory.withdrawn`
/// with its reason, and a retry replays the receipt.
#[tokio::test]
async fn an_agent_withdraws_its_own_held_version_and_it_leaves_the_review_queue() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let id = app
        .submit_memory(
            &writer.value,
            &submit_req("i1", "a fact written by mistake"),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let req = withdraw_req("w1", id, Some("written by mistake"));
    let (receipt, replayed) = app
        .withdraw(writer.value.as_str(), &req)
        .await
        .expect("the author withdraws");
    assert!(!replayed);
    assert_eq!(receipt.memory_id, id);
    assert_eq!(receipt.state, "withdrawn");
    let (again, replayed) = app
        .withdraw(writer.value.as_str(), &req)
        .await
        .expect("the retry replays");
    assert!(replayed);
    assert_eq!(again, receipt);
    let row = app
        .get_memory(writer.value.as_str(), id)
        .await
        .expect("kept, and read by its author");
    assert_eq!(row.memory.status, MemoryStatus::Withdrawn);
    let own = app
        .list_memories(
            writer.value.as_str(),
            &ListRequest {
                own: true,
                workspace: None,
                claim_key: None,
                states: vec![oml_app::types::StateClause::status(MemoryStatus::Withdrawn)],
                kinds: Vec::new(),
                prefix: None,
                counts: false,
                since: None,
                until: None,
                limit: 50,
                cursor: None,
                anchor: oml_app::types::AnchorFilter::default(),
                author: None,
                as_of: None,
                bodies: true,
            },
        )
        .await
        .expect("the author's own listing");
    assert_eq!(
        own.items
            .iter()
            .map(|m| m.memory.memory_id)
            .collect::<Vec<_>>(),
        vec![id],
        "listed to its author under state withdrawn"
    );
    assert!(
        app.review_next(reviewer.value.as_str())
            .await
            .expect("serve")
            .is_none(),
        "no review queue serves it"
    );
    let err = app
        .post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(!matches!(err, AppError::Withdraw(_)), "{err:?}");
    let withdrawn: Vec<SignedEnvelope> = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .filter(|e| e.envelope.event_type == event_types::MEMORY_WITHDRAWN)
        .collect();
    assert_eq!(withdrawn.len(), 1, "journalled once, the retry included");
    let event = &withdrawn[0].envelope;
    assert_eq!(event.payload["artifact_id"], id.to_string());
    assert_eq!(event.payload["reason"], "written by mistake");
    assert_eq!(event.api_key_id, Some(writer.key_id));
}

/// A promoted version is refused `memory.not_held` to its author, and
/// another key that reads it is refused `access.author_only` first.
#[tokio::test]
async fn withdrawing_a_promoted_version_is_refused_memory_not_held() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let other = agent(&app, admin, "walt", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let id = app
        .submit_memory(&writer.value, &submit_req("i1", "a reviewed fact"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, id, Verdict::Approve, None)
        .await
        .expect("promote");
    let err = app
        .withdraw(writer.value.as_str(), &withdraw_req("w1", id, None))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Withdraw(oml_app::domain::WithdrawRefusal::NotHeld)
        ),
        "{err:?}"
    );
    let err = app
        .withdraw(other.value.as_str(), &withdraw_req("w2", id, None))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Withdraw(oml_app::domain::WithdrawRefusal::AuthorOnly)
        ),
        "{err:?}"
    );
    let row = app
        .get_memory(other.value.as_str(), id)
        .await
        .expect("still served");
    assert_eq!(row.memory.status, MemoryStatus::Promoted);
}

// -- Held guardrails and steering, to their author and inside in-progress
// roots (ADR-0080 d10, d14, d16; #407) ---------------------------------------

/// The set the key loads at its default workspace, with `include_own_held`.
async fn guardrail_set_own(app: &TestApp, key: &str, include_own_held: bool) -> GuardrailSet {
    app.guardrails(
        key,
        &GuardrailRequest {
            workspace: None,
            include_own_held,
        },
    )
    .await
    .expect("the guardrail read")
}

/// The person reviewer `dana` puts `node` in progress.
async fn put_in_progress(app: &TestApp, reviewer: &str, node: Uuid) {
    app.set_workspace_mode(
        reviewer,
        node.into(),
        oml_app::domain::in_progress::WorkspaceMode::InProgress,
    )
    .await
    .expect("put in progress");
}

/// The author key reads its own held guardrail as a rule with
/// `include_own_held`, marked unreviewed and asking, never by default and
/// never to another key outside an in-progress root (ADR-0080 d14).
#[tokio::test]
async fn the_author_key_reads_its_own_held_guardrail_with_include_own_held() {
    let app = app();
    let (boot, crew, _team, _writer, _reviewer) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let author = agent(&app, admin, "wanda-agent", crew).await;
    let held = app
        .submit_memory(
            &author.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    assert!(
        guardrail_set_own(&app, &author.value, false)
            .await
            .guardrails
            .is_empty()
    );
    let set = guardrail_set_own(&app, &author.value, true).await;
    assert_eq!(served_guardrail_ids(&set), vec![held]);
    let g = &set.guardrails[0];
    assert!(g.unreviewed);
    assert_eq!(
        g.effect_inside,
        Some(oml_app::domain::guardrail::Effect::Ask)
    );
    assert!(g.promoted_at.is_none() && g.verdicts.is_empty());
    assert!(set.served_ids.contains(&held));
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    assert!(
        guardrail_set_own(&app, &reader.value, true)
            .await
            .guardrails
            .is_empty()
    );
}

/// Inside an in-progress root a held guardrail is served to every reader
/// there, marked unreviewed with `effect_inside: ask`, and a promoted one
/// keeps its own effect (ADR-0080 d10, d16).
#[tokio::test]
async fn a_held_guardrail_inside_an_in_progress_root_is_served_marked_and_asks() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    put_in_progress(&app, &reviewer.value, crew).await;
    let rail = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Must, "Run the tests first.", crew),
    )
    .await;
    let held = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g2", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let set = guardrail_set(&app, &reader.value).await;
    let ids = served_guardrail_ids(&set);
    assert!(ids.contains(&rail) && ids.contains(&held), "{ids:?}");
    for g in &set.guardrails {
        if g.artifact_id == held {
            assert!(g.unreviewed);
            assert_eq!(
                g.effect_inside,
                Some(oml_app::domain::guardrail::Effect::Ask)
            );
        } else {
            assert!(!g.unreviewed);
            assert_eq!(g.effect_inside, None, "a promoted rule is never downgraded");
            assert!(g.promoted_at.is_some());
        }
    }
}

/// A held edit of a promoted guardrail is served beside it as its own line;
/// the promoted rule stays with its own effect, and a held retirement is
/// not served, so the promoted rule stays in force (ADR-0080 d10).
#[tokio::test]
async fn a_held_edit_never_loosens_the_promoted_rule() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    put_in_progress(&app, &reviewer.value, crew).await;
    let strict = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
    )
    .await;
    let edit = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                severity: Some(Severity::Should),
                ..supersede_req("g1-e", strict, "Prefer not to push to main.")
            },
        )
        .await
        .expect("a held edit")
        .receipt
        .memory_id;
    let kept = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g2", Severity::Must, "Run the tests first.", crew),
    )
    .await;
    let retirement = app
        .supersede(&writer.value, &retire_req("g2-r", kept, "no longer"))
        .await
        .expect("a held retirement")
        .receipt
        .memory_id;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let set = guardrail_set(&app, &reader.value).await;
    let ids = served_guardrail_ids(&set);
    assert!(ids.contains(&strict) && ids.contains(&edit) && ids.contains(&kept));
    assert!(!ids.contains(&retirement));
    let line = |id: Uuid| {
        set.guardrails
            .iter()
            .find(|g| g.artifact_id == id)
            .expect("served")
    };
    assert_eq!(line(strict).severity, Severity::Never);
    assert!(!line(strict).unreviewed && line(strict).effect_inside.is_none());
    assert!(
        line(edit).unreviewed
            && line(edit).effect_inside == Some(oml_app::domain::guardrail::Effect::Ask)
    );
}

/// Held steering inside an in-progress root follows the promoted rows of
/// the steering list, marked held; outside one another key gets none
/// (ADR-0080 d10, d16).
#[tokio::test]
async fn held_steering_follows_the_promoted_rows_prefixed_unreviewed() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    let approved = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_kind("s1", MemoryKind::Steering, "prefer the canary pool", crew),
    )
    .await;
    let held = app
        .submit_memory(
            &writer.value,
            &submit_kind("s2", MemoryKind::Steering, "prefer the blue pool", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let ask = |key: String| {
        let app = &app;
        async move {
            app.recall(
                &key,
                &RecallRequest {
                    include_unreviewed: None,
                    ..recall_at("canary", crew)
                },
            )
            .await
            .expect("recall")
        }
    };
    assert_eq!(
        steering_ids(&ask(reader.value.clone()).await),
        vec![approved]
    );
    put_in_progress(&app, &reviewer.value, crew).await;
    let recall = ask(reader.value.clone()).await;
    assert_eq!(steering_ids(&recall), vec![approved, held]);
    assert_eq!(recall.steering[1].memory.status, MemoryStatus::Held);
}

// -- the offered skill set (ADR-0080 d3, d4, d5, d9, d10, d11, d14) ---------

fn skill_named(idem: &str, name: &str, body: &str, workspace_id: Uuid) -> SubmitRequest {
    SubmitRequest {
        kind_fields: Some(skill_fields(name)),
        ..kind_req(idem, MemoryKind::Skill, body, workspace_id)
    }
}

/// The offered commands at `node` for `key`, as (command, unreviewed).
async fn offered_at(
    app: &TestApp,
    key: &str,
    node: Uuid,
    include_own_held: bool,
) -> Vec<(String, bool)> {
    app.skills(
        key,
        &oml_app::types::SkillRequest {
            workspace: Some(node.into()),
            include_own_held,
            cursor: None,
        },
    )
    .await
    .expect("the skill read")
    .skills
    .iter()
    .map(|s| (s.name.clone(), s.unreviewed))
    .collect()
}

#[tokio::test]
async fn an_agent_proposes_a_skill_and_it_stays_held_until_a_person_approves() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let crew_reviewer = agent_reviewer(&app, admin, "robo", crew).await;
    let person = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = agent(&app, admin, "rita", crew).await;
    let id = app
        .submit_memory(
            &writer.value,
            &skill_named("s1", "deploy", "Run the deploy script.", crew),
        )
        .await
        .expect("an agent proposes a skill")
        .receipt
        .memory_id;
    let err = app
        .post_verdict(&crew_reviewer.value, id, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(person_required(&err, MemoryKind::Skill), "{err:?}");
    assert!(
        offered_at(&app, &reader.value, crew, false)
            .await
            .is_empty(),
        "held: offered to nobody else"
    );
    app.post_verdict(&person.value, id, Verdict::Approve, None)
        .await
        .expect("a person approves");
    let set = app
        .skills(
            &reader.value,
            &oml_app::types::SkillRequest {
                workspace: Some(crew.into()),
                ..Default::default()
            },
        )
        .await
        .expect("the skill read");
    let skill = &set.skills[0];
    assert_eq!(
        (skill.name.as_str(), skill.unreviewed, skill.depth),
        ("deploy", false, 0)
    );
    assert!(skill.approved_at.is_some());
    assert_eq!(
        skill.approver.as_ref().map(|a| a.used_by),
        Some(UsedBy::Person)
    );
    assert_eq!(
        skill.uri,
        format!("oml://workspace/{}/skill/deploy", skill.workspace_name)
    );
    assert_eq!(set.next_cursor, None);
}

#[tokio::test]
async fn a_skill_author_key_is_offered_its_held_skill_marked_unreviewed() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let other = agent(&app, admin, "rita", crew).await;
    app.submit_memory(
        &writer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await
    .expect("a skill");
    assert_eq!(
        offered_at(&app, &writer.value, crew, true).await,
        vec![("deploy".to_owned(), true)]
    );
    assert!(
        offered_at(&app, &writer.value, crew, false)
            .await
            .is_empty(),
        "only under include_own_held"
    );
    assert!(
        offered_at(&app, &other.value, crew, true).await.is_empty(),
        "never to another key"
    );
    // The body is served whole to the author under the same rule, and the
    // one answer for anything else is none.
    let body = app
        .skill(
            &writer.value,
            Some(&crew.into()),
            &oml_app::types::SkillRead {
                command: "deploy".to_owned(),
                workspace_name: None,
                include_own_held: true,
            },
        )
        .await
        .expect("the read")
        .expect("offered");
    assert_eq!(body.body, "Run the deploy script.");
    assert!(body.skill.unreviewed && body.skill.approver.is_none());
    for key in [&writer.value, &other.value] {
        assert!(
            app.skill(
                key,
                Some(&crew.into()),
                &oml_app::types::SkillRead {
                    command: "deploy".to_owned(),
                    workspace_name: None,
                    include_own_held: false,
                },
            )
            .await
            .expect("the read")
            .is_none()
        );
    }
}

#[tokio::test]
async fn a_skill_in_a_child_workspace_is_not_offered_at_its_parent_outside_in_progress() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let reader = agent(&app, &boot.admin_key.value, "rita", crew).await;
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s1", "child-only", "Below.", team),
    )
    .await;
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s2", "parent", "Above.", crew),
    )
    .await;
    assert_eq!(
        offered_at(&app, &reader.value, crew, true).await,
        vec![("parent".to_owned(), false)],
        "a child's skill is not offered at its parent"
    );
    assert_eq!(
        offered_at(&app, &reader.value, team, true).await,
        vec![
            ("child-only".to_owned(), false),
            ("parent".to_owned(), false)
        ],
        "an ancestor's skill is offered below it, nearest first"
    );
}

#[tokio::test]
async fn a_held_edit_of_a_promoted_skill_is_offered_as_name_unreviewed() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let other = agent(&app, admin, "rita", crew).await;
    let first = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await;
    let edit = app
        .supersede(
            &writer.value,
            &SupersedeRequest {
                kind_fields: Some(skill_fields("deploy")),
                ..supersede_req("s1-2", first, "Run the deploy script, then check.")
            },
        )
        .await
        .expect("a held edit")
        .receipt
        .memory_id;
    assert_eq!(
        offered_at(&app, &writer.value, crew, true).await,
        vec![
            ("deploy".to_owned(), false),
            ("deploy-unreviewed".to_owned(), true)
        ]
    );
    assert_eq!(
        offered_at(&app, &other.value, crew, true).await,
        vec![("deploy".to_owned(), false)],
        "another key keeps the approved command alone"
    );
    let read = |command: &str| oml_app::types::SkillRead {
        command: command.to_owned(),
        workspace_name: None,
        include_own_held: true,
    };
    let approved = app
        .skill(&writer.value, Some(&crew.into()), &read("deploy"))
        .await
        .expect("read")
        .expect("offered");
    assert_eq!(approved.skill.artifact_id, first);
    let held = app
        .skill(
            &writer.value,
            Some(&crew.into()),
            &read("deploy-unreviewed"),
        )
        .await
        .expect("read")
        .expect("offered");
    assert_eq!(held.skill.artifact_id, edit);
    assert_eq!(held.body, "Run the deploy script, then check.");
}

#[tokio::test]
async fn a_skill_body_over_32_kib_is_refused_payload_too_large() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    let err = app
        .submit_memory(
            &writer.value,
            &skill_named("s1", "big", &"a".repeat(32_769), crew),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SkillBodyTooLarge), "{err:?}");
    app.submit_memory(
        &writer.value,
        &skill_named("s2", "fits", &"a".repeat(32_768), crew),
    )
    .await
    .expect("32 KiB fits");
}

#[tokio::test]
async fn a_shadowed_skill_is_readable_by_its_workspace_and_the_nearer_names_it_overridden() {
    let app = app();
    let (boot, crew, team, writer, reviewer) = guardrail_tenant(&app).await;
    let reader = agent(&app, &boot.admin_key.value, "rita", crew).await;
    let far = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s1", "deploy", "The org's deploy.", crew),
    )
    .await;
    let near = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s2", "deploy", "The team's deploy.", team),
    )
    .await;
    let set = app
        .skills(
            &reader.value,
            &oml_app::types::SkillRequest {
                workspace: Some(team.into()),
                ..Default::default()
            },
        )
        .await
        .expect("the skill read");
    assert_eq!(set.skills.len(), 1);
    assert_eq!(set.skills[0].artifact_id, near);
    assert_eq!(set.skills[0].overrides.len(), 1);
    let crew_name = app
        .skill(
            &reader.value,
            Some(&team.into()),
            &oml_app::types::SkillRead {
                command: "deploy".to_owned(),
                workspace_name: None,
                include_own_held: false,
            },
        )
        .await
        .expect("read")
        .expect("the nearer");
    assert_eq!(crew_name.skill.artifact_id, near);
    let far_name = set.skills[0].overrides[0]
        .rsplit('.')
        .next()
        .expect("a path")
        .to_owned();
    let shadowed = app
        .skill(
            &reader.value,
            Some(&team.into()),
            &oml_app::types::SkillRead {
                command: "deploy".to_owned(),
                workspace_name: Some(far_name),
                include_own_held: false,
            },
        )
        .await
        .expect("read")
        .expect("the shadowed one by its workspace");
    assert_eq!(shadowed.skill.artifact_id, far);
    assert!(shadowed.skill.overrides.is_empty());
}

#[tokio::test]
async fn the_skill_set_pages_by_fifty_with_one_digest() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    // One approved and fifty held: the held ones stay within their cap.
    promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("p0", "skill-00", "Do it.", crew),
    )
    .await;
    for i in 1..51 {
        app.submit_memory(
            &writer.value,
            &skill_named(&format!("p{i}"), &format!("skill-{i:02}"), "Do it.", crew),
        )
        .await
        .expect("a skill");
    }
    let req = |cursor: Option<String>| oml_app::types::SkillRequest {
        workspace: Some(crew.into()),
        include_own_held: true,
        cursor,
    };
    let first = app.skills(&writer.value, &req(None)).await.expect("page 1");
    assert_eq!(first.skills.len(), 50);
    let second = app
        .skills(&writer.value, &req(first.next_cursor.clone()))
        .await
        .expect("page 2");
    assert_eq!(
        second
            .skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        vec!["skill-50"]
    );
    assert_eq!(second.next_cursor, None);
    assert_eq!(first.set_digest, second.set_digest);
}

/// A demoted skill is offered to nobody and read by no name, an erased one
/// neither, and the erasure keeps its name and description, as a title is
/// kept (ADR-0089 d16; ADR-0005 d3, note of 2026-11-18).
#[tokio::test]
async fn a_demoted_or_erased_skill_is_not_offered_and_the_erasure_keeps_its_name_and_description() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let reader = agent(&app, admin, "rita", crew).await;
    let deploy = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await;
    let lint = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s2", "lint", "Run the linter.", crew),
    )
    .await;
    assert_eq!(
        offered_at(&app, &reader.value, crew, true).await,
        vec![("deploy".to_owned(), false), ("lint".to_owned(), false)]
    );
    demote(&app, admin.as_str(), deploy)
        .await
        .expect("the admin demotes the skill");
    erase(&app, admin.as_str(), lint)
        .await
        .expect("the admin erases the skill");
    for key in [&reader.value, &writer.value] {
        assert!(
            offered_at(&app, key, crew, true).await.is_empty(),
            "neither is offered"
        );
        for command in ["deploy", "lint"] {
            let read = app
                .skill(
                    key.as_str(),
                    Some(&crew.into()),
                    &oml_app::types::SkillRead {
                        command: command.to_owned(),
                        workspace_name: None,
                        include_own_held: true,
                    },
                )
                .await
                .expect("the read");
            assert!(read.is_none(), "{command}");
        }
    }
    let erased = store
        .memory(boot.tenant_id, lint)
        .await
        .expect("read")
        .expect("the row stays");
    assert_eq!(erased.status, MemoryStatus::Erased);
    assert_eq!(erased.body, "");
    assert_eq!(
        erased.kind_fields.as_deref(),
        Some(&skill_fields("lint")),
        "the name and description stay"
    );
}

/// The rescan window names each skill whose bare command an unreviewed
/// held successor of a demoted version takes, by workspace and name, for
/// doctor's `skill.held_successor_stranded`; a held successor of a
/// promoted tip is not named (ADR-0080 R21; #481).
#[tokio::test]
async fn the_rescan_names_a_skill_a_held_successor_of_a_demoted_version_serves_bare() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    let successor_of = |idem: &'static str, target: Uuid, name: &'static str| {
        let app = &app;
        let writer = writer.value.clone();
        async move {
            app.supersede(
                &writer,
                &SupersedeRequest {
                    kind_fields: Some(skill_fields(name)),
                    ..supersede_req(idem, target, "Run the revised script.")
                },
            )
            .await
            .expect("a held successor")
            .receipt
            .memory_id
        }
    };
    let deploy = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await;
    let lint = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &skill_named("s2", "lint", "Run the linter.", crew),
    )
    .await;
    successor_of("s1-v2", deploy, "deploy").await;
    successor_of("s2-v2", lint, "lint").await;
    demote(&app, admin.as_str(), deploy)
        .await
        .expect("the admin demotes the skill");
    let report = app.rescan(admin.as_str(), 0, 10).await.expect("the window");
    assert_eq!(report.held_successors_stranded, 1);
    let named: Vec<&str> = report
        .stranded_skills
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(named, ["deploy"], "lint's successor waits on its tip");
    assert_eq!(report.stranded_skills[0].workspace, "universe.crew");
}

/// A skill whose row changed between the set's read and the body's read is
/// not served: the body read must find the version the set offered, in the
/// same state and still the tip it was (ADR-0080 d6, d11).
#[tokio::test]
async fn a_skill_approved_between_the_set_read_and_the_body_read_is_not_served() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda", crew).await;
    app.submit_memory(
        &writer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await
    .expect("a held skill");
    let read = oml_app::types::SkillRead {
        command: "deploy".to_owned(),
        workspace_name: None,
        include_own_held: true,
    };
    store.promote_on_next_memory_read();
    let served = app
        .skill(&writer.value, Some(&crew.into()), &read)
        .await
        .expect("the read");
    assert!(served.is_none(), "{served:?}");
}

/// The bootstrap admin key is offered no other key's held skill, and reads
/// none by name (ADR-0080 d14; ADR-0089 d2: no admin act opens a held
/// skill).
#[tokio::test]
async fn an_admin_key_is_not_offered_another_keys_held_skill() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let writer = agent(&app, admin, "wanda", crew).await;
    app.submit_memory(
        &writer.value,
        &skill_named("s1", "deploy", "Run the deploy script.", crew),
    )
    .await
    .expect("a held skill");
    let req = oml_app::types::SkillRequest {
        workspace: Some(crew.into()),
        include_own_held: true,
        cursor: None,
    };
    match app.skills(admin.as_str(), &req).await {
        Ok(set) => assert!(set.skills.is_empty(), "{:?}", set.skills),
        Err(e) => assert!(matches!(e, AppError::VerbCeiling { .. }), "{e:?}"),
    }
    let read = app
        .skill(
            admin.as_str(),
            Some(&crew.into()),
            &oml_app::types::SkillRead {
                command: "deploy".to_owned(),
                workspace_name: None,
                include_own_held: true,
            },
        )
        .await;
    assert!(
        matches!(read, Ok(None) | Err(AppError::VerbCeiling { .. })),
        "{read:?}"
    );
}

/// Held guardrails never push the approved rules over the cap: the cap
/// counts approved rules alone, held versions are capped apart at fifty and
/// dropped first, and the approved rule keeps its line (ADR-0080 d10).
#[tokio::test]
async fn held_guardrails_never_hide_an_approved_rule_over_the_cap() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    put_in_progress(&app, &reviewer.value, crew).await;
    let rail = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &guardrail_req("g0", Severity::Never, "Never push to main.", crew),
    )
    .await;
    for i in 1..=52 {
        app.submit_memory(
            &writer.value,
            &guardrail_req(
                &format!("g{i}"),
                Severity::Should,
                &format!("Prefer plan {i}."),
                crew,
            ),
        )
        .await
        .expect("a held guardrail");
    }
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let set = guardrail_set(&app, &reader.value).await;
    assert!(!set.over_cap, "52 held versions are not an over-cap set");
    assert!(served_guardrail_ids(&set).contains(&rail));
    assert_eq!(
        set.guardrails.iter().filter(|g| g.unreviewed).count(),
        50,
        "held versions are capped apart"
    );
}

/// `include_unreviewed: false` narrows the steering list to promoted rows
/// inside an in-progress root too (ADR-0030 d4).
#[tokio::test]
async fn include_unreviewed_false_leaves_held_steering_out_inside_an_in_progress_root() {
    // The suite reads as `tip` keys do (ADR-0085 d7).
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, reviewer) = guardrail_tenant(&app).await;
    store.keep_keys_at_tip(boot.tenant_id);
    let admin = &boot.admin_key.value;
    put_in_progress(&app, &reviewer.value, crew).await;
    let held = app
        .submit_memory(
            &writer.value,
            &submit_kind("s1", MemoryKind::Steering, "prefer the blue pool", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let ask = |include: Option<bool>| {
        let (app, key) = (&app, reader.value.clone());
        async move {
            app.recall(
                &key,
                &RecallRequest {
                    include_unreviewed: include,
                    ..recall_at("blue", crew)
                },
            )
            .await
            .expect("recall")
        }
    };
    assert_eq!(steering_ids(&ask(None).await), vec![held]);
    assert!(steering_ids(&ask(Some(false)).await).is_empty());
}

/// Absent, `include_unreviewed` adds the key's own held rows on the nodes
/// inside an in-progress subtree alone; outside it they need an explicit
/// `true` (ADR-0030 d4; ADR-0080 d16).
#[tokio::test]
async fn the_default_adds_the_keys_own_held_rows_inside_in_progress_nodes_alone() {
    let app = app();
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dev = workspace(&app, admin, "dev", crew).await;
    let writer = agent(&app, admin, "wanda", crew).await;
    let reviewer = issue(&app, admin, Role::Reviewer, "dana", crew).await;
    put_in_progress(&app, &reviewer.value, dev).await;
    let outside_steering = app
        .submit_memory(
            &writer.value,
            &submit_kind("s1", MemoryKind::Steering, "canary steering outside", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let outside_memory = held(
        &app,
        &writer.value,
        &submit_into("m1", "canary fact outside", crew),
    )
    .await;
    let inside_memory = held(
        &app,
        &writer.value,
        &submit_into("m2", "canary fact inside", dev),
    )
    .await;
    let ask = |include: Option<bool>| {
        let (app, key) = (&app, writer.value.clone());
        async move {
            app.recall(
                &key,
                &RecallRequest {
                    include_unreviewed: include,
                    ..recall_at("canary", crew)
                },
            )
            .await
            .expect("recall")
        }
    };
    let by_default = ask(None).await;
    assert_eq!(hit_ids_of(&by_default), vec![inside_memory]);
    assert!(steering_ids(&by_default).is_empty());
    let explicit = ask(Some(true)).await;
    let mut hits = hit_ids_of(&explicit);
    hits.sort();
    let mut want = vec![inside_memory, outside_memory];
    want.sort();
    assert_eq!(hits, want);
    assert_eq!(steering_ids(&explicit), vec![outside_steering]);
}

// --- #435: the queue names held instructions no person can approve -------

/// The admin's queue row for `node`, read through `GET /v2/review/queue`'s
/// use case.
async fn queue_row(app: &TestApp, admin: &str, node: Uuid) -> Option<oml_app::app::QueueRow> {
    let caller = app.caller(Bearer::Key(admin)).await.expect("the admin");
    app.review_queue(&caller)
        .await
        .expect("the queue")
        .into_iter()
        .find(|r| r.depth.workspace_id == node)
}

#[tokio::test]
async fn the_queue_counts_held_instructions_and_the_person_reviewers_that_may_approve_them() {
    let app = app();
    // `dana` is a person's reviewer key on `crew`, covering `crew.team`.
    let (boot, crew, team, writer, _dana) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let bots = workspace(&app, admin, "bots", boot.root_workspace_id).await;
    let bot_writer = issue(&app, admin, Role::Submitter, "bot-writer", bots).await;
    agent_reviewer(&app, admin, "bot-reviewer", bots).await;
    for (writer, req) in [
        (
            &writer,
            submit_into("m1", "The quote is valid for 30 days.", crew),
        ),
        (
            &writer,
            submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
        ),
        (
            &writer,
            guardrail_req("g1", Severity::Never, "Never push to main.", team),
        ),
        (
            &bot_writer,
            submit_kind("s2", MemoryKind::Steering, "Answer in English.", bots),
        ),
    ] {
        app.submit_memory(&writer.value, &req)
            .await
            .expect("submit");
    }

    let row = queue_row(&app, admin, crew).await.expect("crew holds rows");
    assert_eq!(
        (
            row.depth.held,
            row.depth.held_instructions,
            row.person_reviewers
        ),
        (2, 1, 1)
    );
    // `dana`'s grant on the ancestor covers the subtree.
    let row = queue_row(&app, admin, team)
        .await
        .expect("team holds a row");
    assert_eq!(
        (
            row.depth.held,
            row.depth.held_instructions,
            row.person_reviewers
        ),
        (1, 1, 1)
    );
    // An agent's reviewer key judges knowledge, never an instruction.
    let row = queue_row(&app, admin, bots)
        .await
        .expect("bots holds a row");
    assert_eq!(
        (
            row.depth.held,
            row.depth.held_instructions,
            row.person_reviewers
        ),
        (1, 1, 0)
    );
}

#[tokio::test]
async fn a_denied_or_revoked_person_key_is_not_counted_as_a_reviewer() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, team, writer, dana) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let erin = issue(&app, admin, Role::Reviewer, "erin", team).await;
    app.submit_memory(
        &writer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", team),
    )
    .await
    .expect("submit");
    let counted =
        |row: Option<oml_app::app::QueueRow>| row.expect("team holds a row").person_reviewers;
    assert_eq!(counted(queue_row(&app, admin, team).await), 2);

    // A denial on the ancestor masks `dana` on the whole subtree.
    app.deny_key(admin, dana.key_id.into(), crew.into())
        .await
        .expect("deny dana");
    assert_eq!(counted(queue_row(&app, admin, team).await), 1);

    // A revoked key approves nothing.
    revoke_key(&store, boot.tenant_id, erin.key_id).await;
    assert_eq!(counted(queue_row(&app, admin, team).await), 0);
}

/// A person's key whose expiry has come approves nothing, so the queue stops
/// counting it on the server's clock, as every lookup reads an expiry
/// (ADR-0079 d2; ADR-0080 d16; #435).
#[tokio::test]
async fn an_expired_person_key_is_not_counted_as_a_reviewer() {
    let clock = FixedClock::new();
    let app = App::new(
        MemStore::new(),
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let (boot, _crew, team, writer, _dana) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    app.issue_key(
        admin,
        &IssueKeyRequest {
            expiry: Some(at("2026-10-29T13:00:00.000000Z")),
            ..issue_req(Role::Reviewer, "erin", vec![grant(team, Role::Reviewer)])
        },
    )
    .await
    .expect("issue erin, expiring in an hour");
    app.submit_memory(
        &writer.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", team),
    )
    .await
    .expect("submit");
    let counted =
        |row: Option<oml_app::app::QueueRow>| row.expect("team holds a row").person_reviewers;
    assert_eq!(counted(queue_row(&app, admin, team).await), 2);

    clock.advance(2 * 3_600);
    assert_eq!(
        counted(queue_row(&app, admin, team).await),
        1,
        "erin's expiry has come; dana's key does not expire"
    );
}

// --- #436: instructions in force on an approval that was not a person's ---

/// A steering version in force whose approval is not a person's is counted,
/// as one migration 0044 could not match is; superseding it with the same
/// text under a person's approval takes the tip, and the count falls to zero
/// (ADR-0080 d16; #436).
#[tokio::test]
async fn a_steering_version_superseded_under_a_persons_approval_leaves_the_count() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew, _team, writer, dana) = guardrail_tenant(&app).await;
    let admin = &boot.admin_key.value;
    let count = || async {
        app.rescan(admin.as_str(), 0, 1)
            .await
            .expect("the backlog")
            .instructions_without_person_approval
    };
    let steering = promoted(
        &app,
        &writer.value,
        &dana.value,
        &submit_kind("s1", MemoryKind::Steering, "Quote in USD/t.", crew),
    )
    .await;
    assert_eq!(count().await, 0, "a person approved it");
    // As a version promoted before #391 on no person's verdict reads.
    store.forget_approval(boot.tenant_id, steering);
    assert_eq!(count().await, 1);

    let successor = app
        .supersede(
            &writer.value,
            &supersede_req("s1-again", steering, "Quote in USD/t."),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    assert_eq!(count().await, 1, "a held successor does not take the tip");
    app.post_verdict(&dana.value, successor, Verdict::Approve, None)
        .await
        .expect("a person approves the successor");
    assert_eq!(count().await, 0);
}

/// A held guardrail served as a line is not also listed as held and not in
/// force: inside an in-progress root it appears once, as the unreviewed
/// line (ADR-0080 d10).
#[tokio::test]
async fn a_served_held_guardrail_is_not_also_listed_as_held_and_not_in_force() {
    let app = app();
    let (boot, crew, _team, _writer, reviewer) = guardrail_tenant(&app).await;
    let writer = agent(&app, &boot.admin_key.value, "wanda-agent", crew).await;
    put_in_progress(&app, &reviewer.value, crew).await;
    let held = app
        .submit_memory(
            &writer.value,
            &guardrail_req("g1", Severity::Never, "Never push to main.", crew),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let set = guardrail_set_own(&app, &writer.value, true).await;
    assert_eq!(served_guardrail_ids(&set), vec![held]);
    assert!(set.guardrails[0].unreviewed);
    assert!(set.own_held.is_empty(), "{:?}", set.own_held);
}

// -- admin investigations (ADR-0089 d10, d15; #423) --------------------------

#[tokio::test]
async fn an_admin_read_without_an_investigation_is_refused() {
    let (store, app, boot, _writer, _reader, _v1, v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let head = journal(&store, boot.tenant_id).await.len();
    assert!(matches!(
        app.admin_read(admin, v2, None).await.unwrap_err(),
        AppError::InvestigationRequired {
            field: "investigation"
        }
    ));
    assert!(matches!(
        app.admin_search(admin, Some("canary"), None, None, None, 10, None)
            .await
            .unwrap_err(),
        AppError::InvestigationRequired {
            field: "/investigation"
        }
    ));
    // An id the tenant does not hold, and a closed one, name no open one.
    assert!(matches!(
        app.admin_read(admin, v2, Some(Uuid::from_u128(7)))
            .await
            .unwrap_err(),
        AppError::InvestigationRequired { .. }
    ));
    let opened = app
        .open_investigation(admin, "ticket 41: a leaked hostname")
        .await
        .expect("open");
    app.close_investigation(admin, opened.investigation_id)
        .await
        .expect("close");
    assert!(matches!(
        app.admin_read(admin, v2, Some(opened.investigation_id))
            .await
            .unwrap_err(),
        AppError::InvestigationRequired { .. }
    ));
    let types = types_since(&store, boot.tenant_id, 0).await;
    assert!(
        !types[head..]
            .iter()
            .any(|t| t == event_types::MEMORY_ADMIN_READ),
        "a refused read journals no admin read"
    );
    // Another admin key's open investigation is not this key's.
    let other = linked_admin_key(&app, admin, "second-admin").await;
    let theirs = app
        .open_investigation(other.value.as_str(), "their own case")
        .await
        .expect("open");
    assert!(matches!(
        app.admin_read(admin, v2, Some(theirs.investigation_id))
            .await
            .unwrap_err(),
        AppError::InvestigationRequired { .. }
    ));
}

#[tokio::test]
async fn each_admin_read_names_its_investigation() {
    let (store, app, boot, _writer, _reader, _v1, v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let opened = app
        .open_investigation(admin, "ticket 42: review the canary claim")
        .await
        .expect("open");
    let id = opened.investigation_id;
    app.admin_read(admin, v2, Some(id)).await.expect("read");
    app.admin_search(admin, Some("canary"), None, None, None, 10, Some(id))
        .await
        .expect("search");
    let reads: Vec<_> = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .filter(|e| e.envelope.event_type == event_types::MEMORY_ADMIN_READ)
        .collect();
    assert_eq!(reads.len(), 2);
    for read in &reads {
        assert_eq!(
            read.envelope.payload["investigation_id"],
            json!(id.to_string())
        );
    }
    let opened_event = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .find(|e| e.envelope.event_type == event_types::ADMIN_INVESTIGATION_OPENED)
        .expect("the open is journalled");
    assert_eq!(
        opened_event.envelope.payload["reason"],
        json!("ticket 42: review the canary claim")
    );
    let listed = app.investigations(admin, true).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].reads, 2, "both reads are counted");
    assert_eq!(listed[0].reason, "ticket 42: review the canary claim");
    let closed = app.close_investigation(admin, id).await.expect("close");
    assert!(closed.closed_at.is_some());
    assert!(
        app.investigations(admin, true)
            .await
            .expect("list")
            .is_empty()
    );
    assert_eq!(
        app.investigations(admin, false).await.expect("list").len(),
        1
    );
}

/// The admin read of one memory serves its workspace's review policy, the
/// object the workspace read serves, so the admin one-memory page needs no
/// third round to read it (#362; ADR-0070 d8).
#[tokio::test]
async fn the_admin_read_of_one_memory_serves_its_workspaces_review_policy() {
    let (_store, app, boot, _writer, _reader, _v1, v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let opened = app
        .open_investigation(admin, "ticket 43: the policy beside a version")
        .await
        .expect("open");
    let read = app
        .admin_read(admin, v2, Some(opened.investigation_id))
        .await
        .expect("read");
    let info = app
        .workspace_info(admin, Some(Reference::Id(read.memory.workspace_id)))
        .await
        .expect("the workspace read");
    assert_eq!(read.policy.as_ref(), Some(&info.policy));
}

#[tokio::test]
async fn an_investigation_reason_the_scan_vetoes_opens_nothing() {
    let (store, app, boot, _writer, _reader, _v1, _v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let head = journal(&store, boot.tenant_id).await.len();
    assert!(matches!(
        app.open_investigation(admin, "   ").await.unwrap_err(),
        AppError::AdminField {
            field: "/reason",
            ..
        }
    ));
    let vetoed = app
        .open_investigation(admin, "-----BEGIN a pasted key")
        .await
        .unwrap_err();
    assert!(matches!(vetoed, AppError::ScanVeto(_)), "{vetoed:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

// -- admin fixes (ADR-0089 d2-d9, d15-d17; #422) -----------------------------

/// Links the person's key `key_id` to the person `person` through a console
/// admin session, as the settlement of an admin fix requires a known person
/// on both sides (ADR-0089, the operator's decision of 2026-11-19).
async fn link_person(app: &TestApp, admin: &str, key_id: Uuid, person: &str) {
    use oml_app::app::Capacity;
    use oml_app::domain::web::Email;
    use oml_app::types::{Bearer, WebEmailRequest};
    let mut sessions = Vec::new();
    for (user, is_admin) in [(format!("ops-{person}"), true), (person.to_owned(), false)] {
        let (entry, _) = app
            .allow_web_email(
                admin,
                &WebEmailRequest {
                    email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                    user: name(&user),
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
        sessions.push(app.web_session(&token).await.expect("read").expect("live"));
    }
    let ops = app
        .web_caller(&sessions[0], Capacity::Admin)
        .await
        .expect("the console admin");
    // A fixture reviewer key comes linked to its principal's person
    // (`counted_as`); the link moves to `person`.
    let _ = app
        .unlink_key_from_person(Bearer::Session(&ops), key_id.into())
        .await;
    app.link_key_to_person(
        Bearer::Session(&ops),
        key_id.into(),
        &name(person),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    // The named person accepts it from their own console session (ADR-0085
    // d16, the operator's decision of 2026-11-19).
    let own = app
        .web_caller(&sessions[1], Capacity::Web)
        .await
        .expect("the person's console");
    app.accept_key_link(Bearer::Session(&own), key_id.into())
        .await
        .expect("accepted");
}

/// A demotion through the one surface that reaches it, the admin fix act
/// (ADR-0089 d16; #502): the fix record.
async fn demote(
    app: &TestApp,
    admin: &str,
    target: Uuid,
) -> Result<oml_app::types::FixRecord, AppError> {
    app.admin_fix(
        admin,
        &fix_req(oml_app::types::FixAct::Demote, target, None),
    )
    .await
    .map(|o| o.fix().cloned().expect("a demotion is a fix"))
}

/// An erase through the admin fix act (ADR-0089 d16; #502): at once in a
/// tenant that has only ever had one admin person (ADR-0097 d4, d10).
async fn erase(
    app: &TestApp,
    admin: &str,
    target: Uuid,
) -> Result<oml_app::types::FixRecord, AppError> {
    app.admin_fix(admin, &fix_req(oml_app::types::FixAct::Erase, target, None))
        .await
        .map(|o| {
            o.fix()
                .cloned()
                .expect("an erase of a served claim is a fix")
        })
}

fn fix_req(
    act: oml_app::types::FixAct,
    target: Uuid,
    body: Option<&str>,
) -> oml_app::app::FixRequest {
    oml_app::app::FixRequest {
        act,
        target,
        reason: "ticket 41: the claim is wrong in production".to_owned(),
        body: body.map(str::to_owned),
        title: None,
    }
}

fn types_after(events: &[SignedEnvelope], from: usize) -> Vec<String> {
    events[from..]
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect()
}

#[tokio::test]
async fn an_admin_edit_serves_at_once_marked_admin_fix_and_unconfirmed() {
    use oml_app::types::{FixAct, FixState};
    let (store, app, boot, _writer, reader, _v1, v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let head = journal(&store, boot.tenant_id).await.len();
    let fix = app
        .admin_fix(
            admin,
            &fix_req(
                FixAct::Edit,
                v2,
                Some("the canary drains, settles and reports first"),
            ),
        )
        .await
        .expect("an admin edit")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.state, FixState::Unconfirmed);
    let served = fix.served_id.expect("an edit serves a version");
    let got = app
        .get_memory(&reader.value, served)
        .await
        .expect("served to a reader at once");
    let approval = got.memory.approval.expect("served");
    assert_eq!(approval.act(), "admin_fix");
    assert_eq!(approval.confirmed(), Some(false));
    assert_eq!(approval.used_by, UsedBy::Person);
    assert_eq!(approval.same_user, Some(false));
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(
        types_after(&events, head),
        [
            "admin.act",
            "submission.remember",
            "lifecycle.supersede",
            "admin.fix"
        ]
    );
    let admin_fix = &events.last().expect("admin.fix").envelope.payload;
    assert_eq!(
        admin_fix["lifecycle_event_id"],
        events[head + 2].envelope.event_id.to_string(),
        "admin.fix names the lifecycle event it caused"
    );
    assert_eq!(admin_fix["reason"], fix.reason);
    assert_eq!(admin_fix["loosens_guardrail"], false);
    assert_eq!(app.admin_fixes(admin, true).await.expect("list").len(), 1);
}

#[tokio::test]
async fn an_admin_key_not_used_by_a_person_is_refused_at_issuance_and_journals_nothing() {
    // Every admin key belongs to a person (ADR-0097 d21), so no admin key
    // used by a service exists to take a fix.
    let (store, app, boot, _writer, _reader, _v1, _v2) = two_promoted_versions().await;
    let head = journal(&store, boot.tenant_id).await.len();
    assert!(matches!(
        app.issue_key(
            &boot.admin_key.value,
            &issue_req(Role::Admin, "svc-admin", Vec::new()),
        )
        .await
        .unwrap_err(),
        AppError::KeyPerson("admin_key_requires_person")
    ));
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

#[tokio::test]
async fn only_an_approved_version_is_demoted_as_a_fix() {
    use oml_app::types::FixAct;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, _reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let held = app
        .submit_memory(&writer.value, &submit_req("fx-held", "the build is green"))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    let head = journal(&store, boot.tenant_id).await.len();
    assert!(matches!(
        app.admin_fix(&boot.admin_key.value, &fix_req(FixAct::Demote, held, None))
            .await
            .unwrap_err(),
        AppError::FixTargetNotPromoted {
            status: MemoryStatus::Held
        }
    ));
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

#[tokio::test]
async fn a_demotion_fix_journals_the_demotion_then_admin_fix_and_marks_the_restored_tip() {
    use oml_app::types::FixAct;
    let (store, app, boot, _writer, reader, v1, v2) = two_promoted_versions().await;
    let head = journal(&store, boot.tenant_id).await.len();
    let fix = app
        .admin_fix(&boot.admin_key.value, &fix_req(FixAct::Demote, v2, None))
        .await
        .expect("demote")
        .fix()
        .cloned()
        .expect("a fix record");
    assert_eq!(fix.served_id, Some(v1));
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(
        types_after(&events, head),
        ["admin.act", "lifecycle.demote", "admin.fix"]
    );
    let got = app.get_memory(&reader.value, v1).await.expect("v1 serves");
    assert_eq!(got.memory.approval.expect("approved").act(), "admin_fix");
}

#[tokio::test]
async fn a_person_confirms_a_fix_and_the_served_version_reads_confirmed() {
    use oml_app::types::{FixAct, FixState};
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    link_person(&app, &boot.admin_key.value, reviewer.key_id, "dana").await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("fx-c", "the queue drains nightly"),
    )
    .await;
    let fix = app
        .admin_fix(
            &boot.admin_key.value,
            &fix_req(FixAct::Edit, v1, Some("the queue drains hourly")),
        )
        .await
        .expect("edit")
        .fix()
        .cloned()
        .expect("a fix record");
    let listed = app.review_fixes(&reviewer.value).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].settles, "another person may confirm");
    let confirmed = app
        .confirm_fix(&reviewer.value, fix.fix_id)
        .await
        .expect("confirm");
    assert_eq!(confirmed.state, FixState::Confirmed);
    assert_eq!(confirmed.settled_same_user, Some(false));
    let served = fix.served_id.expect("served");
    let approval = app
        .get_memory(&reader.value, served)
        .await
        .expect("get")
        .memory
        .approval
        .expect("approved");
    assert_eq!(approval.confirmed(), Some(true));
    assert!(matches!(
        app.confirm_fix(&reviewer.value, fix.fix_id)
            .await
            .unwrap_err(),
        AppError::FixSettled { state: "confirmed" }
    ));
    assert!(
        app.review_fixes(&reviewer.value)
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn a_revert_serves_the_earlier_text_as_a_server_authored_version_the_reverter_approved() {
    use oml_app::types::{FixAct, FixState};
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    link_person(&app, &boot.admin_key.value, reviewer.key_id, "dana").await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("fx-r", "the queue drains nightly"),
    )
    .await;
    let fix = app
        .admin_fix(
            &boot.admin_key.value,
            &fix_req(FixAct::Edit, v1, Some("the queue drains hourly")),
        )
        .await
        .expect("edit")
        .fix()
        .cloned()
        .expect("a fix record");
    let head = journal(&store, boot.tenant_id).await.len();
    let reverted = app
        .revert_fix(&reviewer.value, fix.fix_id)
        .await
        .expect("revert");
    assert_eq!(reverted.state, FixState::Reverted);
    let restored = reverted.restored_id.expect("a restored version");
    let row = store
        .memory(boot.tenant_id, restored)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.body, "the queue drains nightly");
    assert_eq!(row.version, 3);
    assert!(row.is_tip);
    assert_eq!(row.derives_from, vec![v1]);
    assert_eq!(row.author_principal, oml_app::app::SERVER_KEY_PRINCIPAL);
    assert!(row.lineage_principals.contains(&"alice-admin".to_owned()));
    let server = store
        .key(boot.tenant_id, row.author_key_id)
        .await
        .expect("read")
        .expect("the server key");
    assert!(server.revoked_at.is_some(), "revoked at issuance");
    assert_eq!(server.used_by, UsedBy::Service);
    assert_eq!(
        types_after(&journal(&store, boot.tenant_id).await, head),
        [
            "key.issued",
            "key.revoked",
            "submission.remember",
            "review.approve",
            "lifecycle.supersede",
            "admin.fix_reverted"
        ]
    );
    let approval = app
        .get_memory(&reader.value, restored)
        .await
        .expect("served")
        .memory
        .approval
        .expect("approved");
    assert_eq!(approval.act(), "verdict");
    // A second revert finds the fix settled.
    assert!(matches!(
        app.revert_fix(&reviewer.value, fix.fix_id)
            .await
            .unwrap_err(),
        AppError::FixSettled { .. }
    ));
}

#[tokio::test]
async fn an_erasure_is_confirmed_and_never_reverted() {
    use oml_app::types::FixAct;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    link_person(&app, &boot.admin_key.value, reviewer.key_id, "dana").await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("fx-e", "the vault token is abc"),
    )
    .await;
    let fix = app
        .admin_fix(&boot.admin_key.value, &fix_req(FixAct::Erase, v1, None))
        .await
        .expect("erase")
        .fix()
        .cloned()
        .expect("a fix record");
    assert!(matches!(
        app.revert_fix(&reviewer.value, fix.fix_id)
            .await
            .unwrap_err(),
        AppError::FixNotRevertible
    ));
    app.confirm_fix(&reviewer.value, fix.fix_id)
        .await
        .expect("confirmed");
}

#[tokio::test]
async fn a_fix_whose_claim_moved_on_is_refused_revert_as_superseded() {
    use oml_app::types::FixAct;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, _reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    link_person(&app, &boot.admin_key.value, reviewer.key_id, "dana").await;
    let v1 = promoted(
        &app,
        &writer.value,
        &reviewer.value,
        &submit_req("fx-s", "the queue drains nightly"),
    )
    .await;
    let fix = app
        .admin_fix(
            &boot.admin_key.value,
            &fix_req(FixAct::Edit, v1, Some("the queue drains hourly")),
        )
        .await
        .expect("edit")
        .fix()
        .cloned()
        .expect("a fix record");
    // A second fix demotes the edit: the claim is served by v1 again, not
    // by the version the first fix made its tip.
    let served = fix.served_id.expect("served");
    app.admin_fix(
        &boot.admin_key.value,
        &fix_req(FixAct::Demote, served, None),
    )
    .await
    .expect("a later demotion")
    .fix()
    .cloned()
    .expect("a fix record");
    assert!(matches!(
        app.revert_fix(&reviewer.value, fix.fix_id)
            .await
            .unwrap_err(),
        AppError::FixSuperseded
    ));
}

#[tokio::test]
async fn an_admin_edit_in_a_frozen_workspace_is_refused_and_a_demotion_is_admitted() {
    use oml_app::types::FixAct;
    let (store, app, boot, _writer, _reader, _v1, v2) = two_promoted_versions().await;
    let admin = boot.admin_key.value.as_str();
    let crew = store
        .memory(boot.tenant_id, v2)
        .await
        .expect("read")
        .expect("v2")
        .workspace_id;
    let ratifier = issue(&app, admin, Role::Reviewer, "rita", crew).await;
    freeze(&app, admin, &ratifier.value, crew).await;
    let err = app
        .admin_fix(
            admin,
            &fix_req(FixAct::Edit, v2, Some("the canary is gone")),
        )
        .await
        .unwrap_err();
    assert_frozen(&err, crew, FrozenOp::Write);
    app.admin_fix(admin, &fix_req(FixAct::Demote, v2, None))
        .await
        .expect("a frozen workspace admits a demotion")
        .fix()
        .cloned()
        .expect("a fix record");
}

#[tokio::test]
async fn an_admin_edit_whose_body_the_scan_would_hold_is_refused() {
    use oml_app::types::FixAct;
    let (store, app, boot, _writer, _reader, _v1, v2) = two_promoted_versions().await;
    let head = journal(&store, boot.tenant_id).await.len();
    let err = app
        .admin_fix(
            &boot.admin_key.value,
            &fix_req(FixAct::Edit, v2, Some("drain first [needs-person]")),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::FixScanHold { .. }), "{err:?}");
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
}

/// ADR-0077 d5's read-path law with the fix (ADR-0089 d9): every served
/// hit is unreviewed, or approved by a verdict of a key and principal
/// other than its author's, or carries `approver.act: admin_fix` and an
/// `admin.fix` names it.
#[tokio::test]
async fn every_served_hit_satisfies_the_read_path_law() {
    use oml_app::types::FixAct;
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = fix_tenant(&app).await;
    let (writer, reader, reviewer) = crew_keys(&app, &boot.admin_key.value, crew).await;
    let mut ids = Vec::new();
    for (idem, body) in [
        ("law-a", "the canary drains first"),
        ("law-b", "the canary reports to ops"),
        ("law-c", "the canary pages the oncall"),
    ] {
        ids.push(
            promoted(
                &app,
                &writer.value,
                &reviewer.value,
                &submit_req(idem, body),
            )
            .await,
        );
    }
    app.admin_fix(
        &boot.admin_key.value,
        &fix_req(
            FixAct::Edit,
            ids[0],
            Some("the canary drains and settles first"),
        ),
    )
    .await
    .expect("edit")
    .fix()
    .cloned()
    .expect("a fix record");
    let v2 = app
        .supersede(
            &writer.value,
            &supersede_req("law-b2", ids[1], "the canary reports to ops hourly"),
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, v2, Verdict::Approve, None)
        .await
        .expect("approve");
    app.admin_fix(&boot.admin_key.value, &fix_req(FixAct::Demote, v2, None))
        .await
        .expect("demote")
        .fix()
        .cloned()
        .expect("a fix record");
    let events = journal(&store, boot.tenant_id).await;
    let hits = app
        .recall(&reader.value, &recall_req("canary"))
        .await
        .expect("recall")
        .hits;
    assert_eq!(hits.len(), 3);
    let mut fixed = 0;
    for hit in &hits {
        let m = &hit.memory;
        if m.status == MemoryStatus::Held {
            continue;
        }
        let approval = m.approval.as_ref().expect("a served approved hit");
        let id = m.memory_id.to_string();
        if approval.act() == "admin_fix" {
            fixed += 1;
            assert!(
                events.iter().any(|e| e.envelope.event_type == "admin.fix"
                    && e.envelope.payload["served_artifact_id"] == id),
                "an admin.fix names {id}"
            );
        } else {
            let verdict = events
                .iter()
                .find(|e| {
                    e.envelope.event_type == "review.approve"
                        && e.envelope.payload["artifact_id"] == id
                })
                .expect("its approving verdict");
            assert_ne!(verdict.envelope.api_key_id, Some(m.author_key_id));
            assert_ne!(verdict.envelope.principal, m.author_principal);
        }
    }
    assert_eq!(
        fixed, 2,
        "the edit's version and the demotion's restored tip"
    );
}

// -- agents shape workspaces over MCP: the workspaces meter, one live
// proposal per target, the brief proposer floor, the effective verbs and
// who proposed a live proposal (ADR-0095 d3-d6, d8, d9; amendment of
// 2026-11-24; #515) ---------------------------------------------------------

/// The `workspaces` meter of the account `key` belongs to: used and limit.
async fn workspaces_meter(app: &TestApp, key: &str) -> (u64, Option<u64>) {
    let usage = app.account_usage(key).await.expect("the account's usage");
    let reading = usage
        .meters
        .iter()
        .find(|m| m.meter == oml_app::domain::usage::Meter::Workspaces)
        .expect("the workspaces meter");
    (reading.used, reading.limit)
}

/// A create past the account's `workspaces` limit is `limit.quota` naming
/// the quota, its limit and what is used, and journals nothing (ADR-0095
/// d4; ADR-0071 d3).
#[tokio::test]
async fn a_create_past_the_workspaces_quota_is_refused_and_journals_nothing() {
    use oml_app::domain::signup::{Quota, Quotas};
    use oml_app::types::QuotaProfiles;
    let (app, store, _clock, boot) = metered_on_a_clock(
        QuotaProfiles::only(Quotas::default().with(Quota::Workspaces, 2)),
        None,
    )
    .await;
    let admin = boot.admin_key.value.as_str();
    let (writer, _) = account_keys(&app, admin).await;
    for child in ["notes", "drafts"] {
        app.create_own_workspace(&writer.value, &name(child), None, None)
            .await
            .expect("a child under the limit");
    }
    assert_eq!(workspaces_meter(&app, &writer.value).await, (2, Some(2)));
    let head = journal(&store, boot.tenant_id).await.len();
    let refused = app
        .create_own_workspace(&writer.value, &name("third"), None, None)
        .await
        .unwrap_err();
    let reached = match refused {
        AppError::QuotaReached(reached) | AppError::Store(StoreError::QuotaReached(reached)) => {
            reached
        }
        other => panic!("expected limit.quota, got {other:?}"),
    };
    assert_eq!(
        (reached.quota, reached.limit, reached.used),
        (Quota::Workspaces, 2, 2)
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    assert_eq!(workspaces_meter(&app, &writer.value).await, (2, Some(2)));
}

/// The meter counts every node below the account's root, whoever created
/// it, the root itself and every shared node left out (ADR-0095 d4).
#[tokio::test]
async fn the_workspaces_meter_counts_every_child_under_the_root_whoever_created_it() {
    use oml_app::domain::signup::Quotas;
    use oml_app::types::QuotaProfiles;
    let (app, _store, _clock, boot) =
        metered_on_a_clock(QuotaProfiles::only(Quotas::default()), None).await;
    let admin = boot.admin_key.value.as_str();
    let (writer, _) = account_keys(&app, admin).await;
    assert_eq!(workspaces_meter(&app, &writer.value).await, (0, None));
    let notes = app
        .create_own_workspace(&writer.value, &name("notes"), None, None)
        .await
        .expect("the agent's child")
        .workspace
        .workspace_id;
    app.create_workspace(admin, &name("q1"), Some(notes.into()), None)
        .await
        .expect("an admin's grandchild");
    app.create_workspace(&writer.value, &name("drafts"), None, None)
        .await
        .expect("a child over the HTTP create");
    // A shared node counts on no account.
    workspace(&app, admin, "shared", boot.root_workspace_id).await;
    assert_eq!(workspaces_meter(&app, &writer.value).await, (3, None));
}

/// A workspace holds one live proposal per target status: a second, by any
/// key, is `proposal.pending` naming the live one, and once that one is
/// ratified the next rung is open again (ADR-0095 d5; #515).
#[tokio::test]
async fn a_second_live_proposal_to_the_same_status_is_refused_proposal_pending() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let dora = curator(&app, admin, "dora", crew).await;
    let dan = curator(&app, admin, "dan", crew).await;
    let live = app
        .propose_transition(&dora.value, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("the first proposal");
    let head = journal(&store, boot.tenant_id).await.len();
    for proposer in [&dan.value, &dora.value, admin] {
        let err = app
            .propose_transition(proposer, crew.into(), WorkspaceStatus::Protected)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::TransitionPending { transition_id } if transition_id == live.transition_id),
            "{err:?}"
        );
    }
    assert_eq!(journal(&store, boot.tenant_id).await.len(), head);
    app.ratify_transition(&dan.value, crew.into(), live.transition_id)
        .await
        .expect("a second identity ratifies");
    app.propose_transition(&dora.value, crew.into(), WorkspaceStatus::Frozen)
        .await
        .expect("the next rung");
}

/// A claim already proposed for a brief, or already its member, is
/// `proposal.pending` naming that edge, whoever proposes it again (ADR-0095
/// d6; #515).
#[tokio::test]
async fn a_brief_proposal_of_a_claim_already_proposed_or_a_member_is_refused_proposal_pending() {
    let r = brief_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("p1", "the canary drains first", r.crew),
    )
    .await;
    let edge = r
        .app
        .propose_brief_edge(&r.dora.value, &brief_req(claim, r.crew), None)
        .await
        .expect("the first proposal")
        .proposal
        .edge_id;
    let head = journal(&r.store, r.boot.tenant_id).await.len();
    for proposer in [&r.dan.value, &r.writer.value] {
        let err = r
            .app
            .propose_brief_edge(proposer, &brief_req(claim, r.crew), None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::BriefEdgePending { edge_id } if edge_id == edge),
            "{err:?}"
        );
    }
    assert_eq!(journal(&r.store, r.boot.tenant_id).await.len(), head);
    r.app
        .ratify_brief_edge(&r.dan.value, edge, None)
        .await
        .expect("a ratification");
    let err = r
        .app
        .propose_brief_edge(&r.dan.value, &brief_req(claim, r.crew), None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::BriefEdgePending { edge_id } if edge_id == edge),
        "a member: {err:?}"
    );
}

/// A contributor key proposes a promoted claim it reads for the brief, and
/// ratification stays a reviewer's: the contributor is refused it at the
/// verb ceiling (ADR-0095 d6; ADR-0046 d8).
#[tokio::test]
async fn a_contributor_proposes_a_brief_edge_and_cannot_ratify_it() {
    let r = brief_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.dora.value,
        &submit_into("p2", "deploys go out on tuesdays", r.crew),
    )
    .await;
    let outcome = r
        .app
        .propose_brief_edge(&r.writer.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a contributor proposes");
    assert_eq!(outcome.proposal.state, "pending");
    assert_eq!(outcome.proposal.proposer_key_id, r.writer.key_id);
    let events = journal(&r.store, r.boot.tenant_id).await;
    assert_eq!(
        events.last().expect("an event").envelope.event_type,
        event_types::BRIEF_EDGE_PROPOSED
    );
    let err = r
        .app
        .ratify_brief_edge(&r.writer.value, outcome.proposal.edge_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    // A reader key proposes none.
    let err = r
        .app
        .propose_brief_edge(&r.rita.value, &brief_req(claim, r.crew), None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

/// `my_effective_verbs` lists `create_workspace` exactly where the agent
/// create admits the key, a contributor key naming a user inside its own
/// root, and `propose_brief` for a contributor holding submitter or a
/// reviewer holding reviewer (ADR-0095 d3, d6, d8).
#[tokio::test]
async fn my_effective_verbs_names_create_workspace_exactly_where_the_create_check_admits() {
    use oml_app::domain::signup::Quotas;
    use oml_app::types::QuotaProfiles;
    let (app, _store, _clock, boot) =
        metered_on_a_clock(QuotaProfiles::only(Quotas::default()), None).await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace(&app, admin, "crew", boot.root_workspace_id).await;
    let (ada_agent, ada_reviewer) = account_keys(&app, admin).await;
    let tenant_agent = agent(&app, admin, "crew/agent", crew).await;
    let rita = issue(&app, admin, Role::Reader, "rita", crew).await;
    let verbs = |info: oml_app::types::WorkspaceInfo| info.my_effective_verbs;
    let own_root = verbs(
        app.workspace_info(ada_agent.value.as_str(), Some(by_name("ada")))
            .await
            .expect("ada's root"),
    );
    assert!(own_root.contains(&"create_workspace"), "{own_root:?}");
    assert!(own_root.contains(&"propose_brief"), "{own_root:?}");
    app.create_own_workspace(&ada_agent.value, &name("notes"), None, None)
        .await
        .expect("the check admits it here");
    let child = verbs(
        app.workspace_info(ada_agent.value.as_str(), Some(by_name("notes")))
            .await
            .expect("ada's child"),
    );
    assert!(child.contains(&"create_workspace"), "{child:?}");

    let shared = verbs(
        app.workspace_info(tenant_agent.value.as_str(), Some(crew.into()))
            .await
            .expect("the crew"),
    );
    assert!(!shared.contains(&"create_workspace"), "{shared:?}");
    assert!(shared.contains(&"propose_brief"), "{shared:?}");
    let refused = app
        .create_own_workspace(&tenant_agent.value, &name("side"), Some(crew.into()), None)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, AppError::CreateIsOwnRootOnly { .. }),
        "{refused:?}"
    );

    let reviewer = verbs(
        app.workspace_info(ada_reviewer.value.as_str(), Some(by_name("ada")))
            .await
            .expect("ada's root"),
    );
    assert!(!reviewer.contains(&"create_workspace"), "{reviewer:?}");
    assert!(reviewer.contains(&"propose_brief"), "{reviewer:?}");
    let refused = app
        .create_own_workspace(&ada_reviewer.value, &name("side"), None, None)
        .await
        .unwrap_err();
    assert!(
        matches!(refused, AppError::CreateIsOwnRootOnly { .. }),
        "{refused:?}"
    );

    let reader = verbs(
        app.workspace_info(rita.value.as_str(), Some(crew.into()))
            .await
            .expect("the crew"),
    );
    assert!(
        !reader.contains(&"create_workspace") && !reader.contains(&"propose_brief"),
        "{reader:?}"
    );
}

/// Links each key of `keys` to the person `person` through one console
/// admin session and the person's own, as [`link_person`] links one.
async fn link_keys(app: &TestApp, admin: &str, keys: &[Uuid], person: &str) {
    use oml_app::app::Capacity;
    use oml_app::domain::web::Email;
    use oml_app::types::{Bearer, WebEmailRequest};
    let mut sessions = Vec::new();
    // One console admin, `ops`, links every person's keys, so the tenant
    // keeps one admin person and stays `sole_admin` (ADR-0097 d10).
    for (user, is_admin) in [("ops".to_owned(), true), (person.to_owned(), false)] {
        let (entry, _) = app
            .allow_web_email(
                admin,
                &WebEmailRequest {
                    email: Email::parse(&format!("{user}@example.com")).expect("an email"),
                    user: name(&user),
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
        sessions.push(app.web_session(&token).await.expect("read").expect("live"));
    }
    let ops = app
        .web_caller(&sessions[0], Capacity::Admin)
        .await
        .expect("the console admin");
    let own = app
        .web_caller(&sessions[1], Capacity::Web)
        .await
        .expect("the person's console");
    for key_id in keys {
        // A fixture reviewer key comes linked to its principal's person
        // (`counted_as`); the link moves to `person`.
        let _ = app
            .unlink_key_from_person(Bearer::Session(&ops), (*key_id).into())
            .await;
        app.link_key_to_person(
            Bearer::Session(&ops),
            (*key_id).into(),
            &name(person),
            Some("the person holds this key"),
        )
        .await
        .expect("linked, pending");
        app.accept_key_link(Bearer::Session(&own), (*key_id).into())
            .await
            .expect("accepted");
    }
}

/// Two reviewer keys of the person `alice`, a reviewer key of `bob` and a
/// reader with no person, each on the crew workspace.
struct PeopleRig {
    app: TestApp,
    store: MemStore,
    boot: BootstrapResult,
    crew: Uuid,
    alice_a: IssuedKey,
    alice_b: IssuedKey,
    bob: IssuedKey,
    rita: IssuedKey,
    writer: IssuedKey,
}

async fn people_rig() -> PeopleRig {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.clone();
    let alice_a = curator(&app, &admin, "alice/a", crew).await;
    let alice_b = curator(&app, &admin, "alice/b", crew).await;
    let bob = curator(&app, &admin, "bob/desk", crew).await;
    let rita = issue(&app, &admin, Role::Reader, "rita", crew).await;
    let writer = agent(&app, &admin, "crew/writer", crew).await;
    link_keys(&app, &admin, &[alice_a.key_id, alice_b.key_id], "alice").await;
    link_keys(&app, &admin, &[bob.key_id], "bob").await;
    PeopleRig {
        app,
        store,
        boot,
        crew,
        alice_a,
        alice_b,
        bob,
        rita,
        writer,
    }
}

/// A live status proposal serves when it was proposed to every reader, and
/// the proposing key's id and name to that key and to another key of the
/// same person; `proposed_by_key_id` keeps its own-key rule (ADR-0095 d5
/// as amended 2026-11-24; ADR-0025 d15).
#[tokio::test]
async fn a_pending_transition_names_its_proposer_to_a_key_of_the_same_person() {
    let r = people_rig().await;
    let proposal = r
        .app
        .propose_transition(&r.alice_a.value, r.crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    let read = |key: &IssuedKey| {
        let app = &r.app;
        let value = key.value.clone();
        let crew = r.crew;
        async move {
            app.workspace_info(value.as_str(), Some(crew.into()))
                .await
                .expect("the workspace read")
                .pending_transitions
                .into_iter()
                .next()
                .expect("the live proposal")
        }
    };
    let own = read(&r.alice_a).await;
    let same_person = read(&r.alice_b).await;
    for seen in [&own, &same_person] {
        assert_eq!(seen.proposed_at, proposal.proposed_at);
        let by = seen.proposed_by.as_ref().expect("named to alice");
        assert_eq!(by.key_id, r.alice_a.key_id);
        assert_eq!(by.name.as_ref(), Some(&r.alice_a.name));
    }
    assert_eq!(own.proposed_by_key_id, Some(r.alice_a.key_id));
    assert_eq!(same_person.proposed_by_key_id, None, "ADR-0025 d15 holds");
}

/// `proposed_by` is null to a key of another person and to a key that acts
/// for no person, and `proposed_at` is served to each (ADR-0095, amendment
/// of 2026-11-24).
#[tokio::test]
async fn proposed_by_is_null_for_another_persons_key() {
    let r = people_rig().await;
    let proposal = r
        .app
        .propose_transition(&r.alice_a.value, r.crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("a proposal");
    for reader in [&r.bob, &r.rita] {
        let seen = r
            .app
            .workspace_info(reader.value.as_str(), Some(r.crew.into()))
            .await
            .expect("the workspace read")
            .pending_transitions
            .into_iter()
            .next()
            .expect("the live proposal");
        assert_eq!(seen.proposed_at, proposal.proposed_at);
        assert_eq!(seen.proposed_by, None);
        assert_eq!(seen.proposed_by_key_id, None);
    }
}

/// A pending brief edge on the brief's listing serves when it was proposed
/// and, under the same rule, which key proposed it; a ratified one serves
/// neither (ADR-0095 d6 as amended 2026-11-24).
#[tokio::test]
async fn a_pending_brief_edge_names_its_proposer_to_a_key_of_the_same_person() {
    let r = people_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.bob.value,
        &submit_into("pb1", "the canary drains first", r.crew),
    )
    .await;
    let proposal = r
        .app
        .propose_brief_edge(&r.alice_a.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a proposal")
        .proposal;
    let listed = |key: &IssuedKey| {
        let app = &r.app;
        let value = key.value.clone();
        let crew = r.crew;
        async move {
            app.brief_edges(value.as_str(), crew.into(), None, 10)
                .await
                .expect("the brief's edges")
                .items
                .into_iter()
                .next()
                .expect("the pending edge")
        }
    };
    let same_person = listed(&r.alice_b).await;
    assert_eq!(same_person.edge.edge_id, proposal.edge_id);
    assert!(same_person.proposed_at.is_some());
    assert_eq!(
        same_person.proposed_by.map(|by| by.key_id),
        Some(r.alice_a.key_id)
    );
    let other = listed(&r.bob).await;
    assert_eq!(other.proposed_at, same_person.proposed_at);
    assert_eq!(other.proposed_by, None);
    r.app
        .ratify_brief_edge(&r.bob.value, proposal.edge_id, None)
        .await
        .expect("bob ratifies");
    let ratified = listed(&r.alice_b).await;
    assert_eq!((ratified.proposed_at, ratified.proposed_by), (None, None));
}

/// A brief proposal one key of a person made is ratified by another key of
/// that person outside the person's own root only in a `sole_admin`
/// tenant, marked; once the tenant has had two admin persons it is
/// `review.author_in_lineage` with `same_person`, as a verdict is (ADR-0097
/// build notes and d17).
#[tokio::test]
async fn a_same_person_brief_ratification_outside_the_own_root_is_refused_or_marked_sole_admin() {
    let r = people_rig().await;
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.bob.value,
        &submit_into("pb2", "the canary drains first", r.crew),
    )
    .await;
    let proposal = r
        .app
        .propose_brief_edge(&r.alice_a.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a proposal")
        .proposal;
    let marked = r
        .app
        .ratify_brief_edge(&r.alice_b.value, proposal.edge_id, None)
        .await
        .expect("admitted under sole_admin");
    let event = journal(&r.store, r.boot.tenant_id)
        .await
        .into_iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::REVIEW_RATIFY)
        .expect("the ratification");
    assert_eq!(event.envelope.payload["sole_admin"], true);
    assert!(marked.journal_seq.is_some());

    // A second admin person takes the tenant out of sole_admin for good:
    // `ops` and `adm1` are two live admin persons (ADR-0097 d10).
    for user in ["adm1"] {
        r.app
            .allow_web_email(
                &r.boot.admin_key.value,
                &oml_app::types::WebEmailRequest {
                    email: oml_app::domain::web::Email::parse(&format!("{user}@example.com"))
                        .expect("an email"),
                    user: name(user),
                    admin: true,
                },
            )
            .await
            .expect("an admin entry");
    }
    let claim = promoted(
        &r.app,
        &r.writer.value,
        &r.bob.value,
        &submit_into("pb3", "the canary drains last", r.crew),
    )
    .await;
    let proposal = r
        .app
        .propose_brief_edge(&r.alice_a.value, &brief_req(claim, r.crew), None)
        .await
        .expect("a proposal")
        .proposal;
    let err = r
        .app
        .ratify_brief_edge(&r.alice_b.value, proposal.edge_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
}

/// ADR-0097 d27 item 2: a denial's reason is scanned and journalled in
/// `key.denied`'s payload as `reason` when sent, in `bulk085/mcp`'s field
/// shape, and a denial sent without one journals none.
#[tokio::test]
async fn a_denials_reason_is_journalled_in_key_denied_when_sent_and_absent_when_not() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let quarantine = workspace(&app, admin, "quarantine", crew).await;
    let reader = issue(&app, admin, Role::Reader, "rhea", crew).await;
    let other = issue(&app, admin, Role::Reader, "otto", crew).await;
    app.deny_key_with_reason(
        admin,
        reader.key_id.into(),
        quarantine.into(),
        Some("leaked to a public gist"),
    )
    .await
    .expect("deny with a reason");
    app.deny_key(admin, other.key_id.into(), quarantine.into())
        .await
        .expect("deny without one");
    let denied: Vec<_> = journal(&store, boot.tenant_id)
        .await
        .into_iter()
        .filter(|e| e.envelope.event_type == "key.denied")
        .map(|e| e.envelope.payload)
        .collect();
    assert_eq!(denied.len(), 2, "{denied:?}");
    assert_eq!(denied[0]["reason"], "leaked to a public gist", "{denied:?}");
    assert!(denied[1].get("reason").is_none(), "{denied:?}");
}

// -- key rotation (ADR-0096 d13, the operator's decision of 2026-11-25) -----

/// An app over `store` with a clock the test moves.
fn rotation_app(store: MemStore) -> (TestApp, FixedClock) {
    let clock = FixedClock::new();
    let app = App::new(
        store,
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"));
    (app, clock)
}

/// Without grace, the old value stops at once and the new one
/// authenticates the same key.
#[tokio::test]
async fn a_rotated_keys_old_value_stops_at_once_without_grace() {
    let (app, _) = rotation_app(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let agent = agent(&app, admin, "ana", crew).await;
    let rotated = app
        .rotate_key(admin.as_str(), agent.key_id.into(), None)
        .await
        .expect("rotate");
    assert_ne!(rotated.value, agent.value);
    assert_eq!(rotated.previous_valid_until, None);
    assert!(matches!(
        app.whoami(&agent.value).await,
        Err(AppError::Unauthorized)
    ));
    let me = app.whoami(&rotated.value).await.expect("the new value");
    assert_eq!(me.key.key_id, agent.key_id);
}

/// With a grace, both values authenticate until its end, then only the new
/// one does.
#[tokio::test]
async fn with_grace_both_values_work_until_its_end_and_then_only_the_new_one() {
    let (app, clock) = rotation_app(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let agent = agent(&app, admin, "ana", crew).await;
    let rotated = app
        .rotate_key(admin.as_str(), agent.key_id.into(), Some(3600))
        .await
        .expect("rotate");
    assert!(rotated.previous_valid_until.is_some());
    clock.advance(3599);
    app.whoami(&agent.value)
        .await
        .expect("the old value in its grace");
    app.whoami(&rotated.value).await.expect("the new value");
    clock.advance(1);
    assert!(matches!(
        app.whoami(&agent.value).await,
        Err(AppError::Unauthorized)
    ));
    app.whoami(&rotated.value).await.expect("the new value");
}

/// A rotation keeps the key's id, name, grants and history, and journals
/// `key.rotated` with neither the value nor a hash.
#[tokio::test]
async fn a_rotation_keeps_grants_and_history_and_journals_no_value() {
    let store = MemStore::new();
    let (app, _) = rotation_app(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let agent = agent(&app, admin, "ana", crew).await;
    let before = store
        .key_access(boot.tenant_id, agent.key_id)
        .await
        .expect("access")
        .expect("held");
    let events_before = journal(&store, boot.tenant_id).await;
    let named = store
        .key(boot.tenant_id, agent.key_id)
        .await
        .expect("read")
        .expect("held")
        .name;
    let rotated = app
        .rotate_key(admin.as_str(), agent.key_id.into(), None)
        .await
        .expect("rotate");
    let after = store
        .key_access(boot.tenant_id, agent.key_id)
        .await
        .expect("access")
        .expect("held");
    assert_eq!(before.grants, after.grants);
    let events = journal(&store, boot.tenant_id).await;
    assert_eq!(
        hashes(&events[..events_before.len()]),
        hashes(&events_before)
    );
    let last = &events.last().expect("an event").envelope;
    assert_eq!(last.event_type, "key.rotated");
    assert_eq!(last.payload["key_id"], agent.key_id.to_string());
    let text = last.payload.to_string();
    assert!(
        !text.contains(&rotated.value) && !text.contains("sha256"),
        "{text}"
    );
    let key = store
        .key(boot.tenant_id, agent.key_id)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(key.name, named);
    assert_eq!(key.key_id, agent.key_id);
}

/// A key rotates itself, so an agent rolls its own secret.
#[tokio::test]
async fn a_key_rotates_itself() {
    let (app, _) = rotation_app(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let agent = agent(&app, &boot.admin_key.value, "ana", crew).await;
    let rotated = app
        .rotate_key(agent.value.as_str(), agent.key_id.into(), None)
        .await
        .expect("self-rotation");
    app.whoami(&rotated.value).await.expect("the new value");
}

/// Each refusal, by name: another key that is not an admin key, a
/// connector key, a cut-off key, an expired key, a revoked key and a grace
/// over 24 hours.
#[tokio::test]
async fn rotation_refuses_each_key_that_takes_no_new_value_by_name() {
    let store = MemStore::new();
    let (app, clock) = rotation_app(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ana = agent(&app, admin, "ana", crew).await;
    let bea = agent(&app, admin, "bea", crew).await;
    let refused = |r: Result<oml_app::types::RotatedKey, AppError>| match r {
        Err(AppError::KeyRotation(refusal)) => refusal.reason(),
        Err(AppError::VerbCeiling { .. }) => "verb_ceiling",
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refused(
            app.rotate_key(ana.value.as_str(), bea.key_id.into(), None)
                .await
        ),
        "verb_ceiling"
    );
    assert_eq!(
        refused(app.rotate_key(admin, ana.key_id.into(), Some(86_401)).await),
        "grace_too_long"
    );
    let (connector, _) = connected(&app, admin, crew).await;
    assert_eq!(
        refused(app.rotate_key(admin, connector.key_id.into(), None).await),
        "connector_key"
    );
    app.deny_key(admin, bea.key_id.into(), boot.root_workspace_id.into())
        .await
        .expect("cut off");
    assert_eq!(
        refused(app.rotate_key(admin, bea.key_id.into(), None).await),
        "cut_off"
    );
    let soon = oml_app::domain::EventTime::from_unix_micros(
        oml_app::ports::Clock::now(&clock).unix_micros() + 60_000_000,
    )
    .expect("an instant");
    app.set_key_limits(
        admin,
        ana.key_id.into(),
        oml_app::types::KeyLimitsChange {
            expiry: Some(Some(soon)),
            requests_per_minute: None,
        },
    )
    .await
    .expect("limits");
    clock.advance(61);
    assert_eq!(
        refused(app.rotate_key(admin, ana.key_id.into(), None).await),
        "expired"
    );
    let cyd = agent(&app, admin, "cyd", crew).await;
    revoke_key(&store, boot.tenant_id, cyd.key_id).await;
    assert_eq!(
        refused(app.rotate_key(admin, cyd.key_id.into(), None).await),
        "revoked"
    );
}

/// A thief holding a rotated key's previous value inside its grace cannot
/// rotate the key to outlive that grace: the previous value runs no key
/// act, so the old admin value issues, mints, denies, cuts off, sets limits
/// and links nothing either, while it still authenticates a read and the
/// new value runs every act (ADR-0096 d13, the fix round of 2026-11-25).
#[tokio::test]
async fn a_previous_value_in_its_grace_runs_no_key_act() {
    let (app, _) = rotation_app(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ana = agent(&app, admin, "ana", crew).await;
    let bea = agent(&app, admin, "bea", crew).await;
    let rotated = app
        .rotate_key(admin, ana.key_id.into(), Some(3600))
        .await
        .expect("rotate with grace");
    let previous = |r: Result<oml_app::types::RotatedKey, AppError>| match r {
        Err(AppError::PreviousKeyValue { verb }) => verb,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        previous(
            app.rotate_key(ana.value.as_str(), ana.key_id.into(), None)
                .await
        ),
        "rotate_key"
    );
    app.whoami(&ana.value)
        .await
        .expect("the previous value still reads in its grace");
    app.whoami(&rotated.value).await.expect("the new value");

    let renewed = app
        .rotate_key(admin, boot.admin_key.key_id.into(), Some(3600))
        .await
        .expect("an admin rotates its own key");
    let verb_of = |e: AppError| match e {
        AppError::PreviousKeyValue { verb } => verb,
        other => panic!("{other:?}"),
    };
    let old = admin;
    assert_eq!(
        verb_of(
            app.issue_key(
                old,
                &issue_req(Role::Reader, "cyd", vec![grant(crew, Role::Reader)])
            )
            .await
            .unwrap_err()
        ),
        "issue_key"
    );
    assert_eq!(
        verb_of(
            app.mint_connect_code(old, bea.key_id.into())
                .await
                .unwrap_err()
        ),
        "mint_connect_code"
    );
    assert_eq!(
        verb_of(
            app.deny_key(old, bea.key_id.into(), crew.into())
                .await
                .unwrap_err()
        ),
        "deny_key"
    );
    assert_eq!(
        verb_of(
            app.deny_key(old, bea.key_id.into(), boot.root_workspace_id.into())
                .await
                .unwrap_err()
        ),
        "deny_key"
    );
    assert_eq!(
        verb_of(
            app.set_key_limits(
                old,
                bea.key_id.into(),
                oml_app::types::KeyLimitsChange {
                    expiry: None,
                    requests_per_minute: Some(Some(10)),
                },
            )
            .await
            .unwrap_err()
        ),
        "set_key_limits"
    );
    assert_eq!(
        verb_of(
            app.link_key_to_person(
                old,
                bea.key_id.into(),
                &name("alice"),
                Some("the person holds this key")
            )
            .await
            .unwrap_err()
        ),
        "link_key"
    );
    assert_eq!(
        verb_of(
            app.unlink_key_from_person(old, bea.key_id.into())
                .await
                .unwrap_err()
        ),
        "unlink_key"
    );
    // Every other act that is not a memory read or write is refused too:
    // the people the tenant admits and what they hold, crews, workspaces
    // and their mode and status, the tenant's settings, fixes and
    // investigations (the authority re-review of PR #518, A1).
    let thief = oml_app::types::WebEmailRequest {
        email: oml_app::domain::web::Email::parse("thief@example.com").expect("an email"),
        user: name("thief"),
        admin: true,
    };
    assert_eq!(
        verb_of(app.allow_web_email(old, &thief).await.unwrap_err()),
        "web_emails"
    );
    assert_eq!(
        verb_of(
            app.allow_web_email_keeping(old, &thief, false)
                .await
                .unwrap_err()
        ),
        "web_emails"
    );
    assert_eq!(
        verb_of(app.remove_web_email(old, &thief.email).await.unwrap_err()),
        "web_emails"
    );
    assert_eq!(
        verb_of(app.list_web_emails(old, None, 10).await.unwrap_err()),
        "web_emails"
    );
    let old_caller = app
        .caller(oml_app::types::Bearer::Key(old))
        .await
        .expect("the previous value authenticates");
    let alice = name("alice");
    assert_eq!(
        verb_of(
            app.grant_review_capacity(&old_caller, &alice, crew.into())
                .await
                .unwrap_err()
        ),
        "grant_review"
    );
    assert_eq!(
        verb_of(
            app.grant_read_capacity(&old_caller, &alice, crew.into())
                .await
                .unwrap_err()
        ),
        "grant_read"
    );
    assert_eq!(
        verb_of(
            app.grant_curation_capacity(&old_caller, &alice, crew.into())
                .await
                .unwrap_err()
        ),
        "grant_curation"
    );
    assert_eq!(
        verb_of(app.disable_web_user(&old_caller, &alice).await.unwrap_err()),
        "web_users"
    );
    assert_eq!(
        verb_of(
            app.close_web_deletion(&old_caller, &alice)
                .await
                .unwrap_err()
        ),
        "web_users"
    );
    assert_eq!(
        verb_of(
            app.set_web_user_quota(
                &old_caller,
                &alice,
                oml_app::domain::signup::Quota::Keys,
                Some(99)
            )
            .await
            .unwrap_err()
        ),
        "web_users"
    );
    assert_eq!(
        verb_of(
            app.create_crew(
                old,
                &CrewCreateRequest {
                    name: name("thief-crew"),
                    charter_uri: None,
                    external_manager: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "create_crew"
    );
    assert_eq!(
        verb_of(
            app.update_crew(old, by_name("thief-crew"), &CrewUpdate::default())
                .await
                .unwrap_err()
        ),
        "update_crew"
    );
    assert_eq!(
        verb_of(
            app.set_workspace_crew(old, crew.into(), by_name("thief-crew"))
                .await
                .unwrap_err()
        ),
        "set_workspace_crew"
    );
    assert_eq!(
        verb_of(
            app.create_workspace(old, &name("thief-node"), Some(crew.into()), None)
                .await
                .unwrap_err()
        ),
        "create_workspace"
    );
    assert_eq!(
        verb_of(
            app.set_workspace_mode(
                old,
                crew.into(),
                oml_app::domain::in_progress::WorkspaceMode::InProgress,
            )
            .await
            .unwrap_err()
        ),
        "set_workspace_mode"
    );
    assert_eq!(
        verb_of(
            app.set_workspace_federation(old, crew.into(), true)
                .await
                .unwrap_err()
        ),
        "set_workspace_federation"
    );
    assert_eq!(
        verb_of(
            app.propose_transition(old, crew.into(), WorkspaceStatus::Protected)
                .await
                .unwrap_err()
        ),
        "propose_transition"
    );
    assert_eq!(
        verb_of(
            app.set_search_default(old, Some("keyword-all"))
                .await
                .unwrap_err()
        ),
        "search_default"
    );
    assert_eq!(
        verb_of(app.set_usage_settings(old, true).await.unwrap_err()),
        "usage_settings"
    );
    assert_eq!(
        verb_of(
            app.open_investigation(old, "a thief's case")
                .await
                .unwrap_err()
        ),
        "investigate"
    );
    assert_eq!(
        verb_of(demote(&app, old, Uuid::nil()).await.unwrap_err()),
        "fix"
    );
    assert_eq!(
        verb_of(app.verify_chain(old).await.unwrap_err()),
        "verify_chain"
    );
    // The grace still serves what it is for: the agent's previous value
    // writes and reads memories as the key does.
    app.submit_memory(
        ana.value.as_str(),
        &submit_into("grace-write", "a write in the grace", crew),
    )
    .await
    .expect("the previous value writes a memory in its grace");
    app.recall(ana.value.as_str(), &recall_req("grace"))
        .await
        .expect("the previous value recalls in its grace");
    app.deny_key(renewed.value.as_str(), bea.key_id.into(), crew.into())
        .await
        .expect("the new value denies");
    app.allow_web_email(renewed.value.as_str(), &thief)
        .await
        .expect("the new value admits an email");
}

/// An admin rotates its own admin key and a tenant key that names no user
/// at once, and another admin's key as the widening act `rotate_held_key`,
/// at once and marked in a tenant that has only ever had one admin person
/// (ADR-0096 d13; ADR-0097 d14, amendment of 2026-12-03, answer 32).
#[tokio::test]
async fn an_admin_rotates_its_own_key_and_a_tenant_key_and_another_admins_key_as_a_held_rotation() {
    let (app, _) = rotation_app(MemStore::new());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ana = agent(&app, admin, "ana", crew).await;
    let second = issue_with(&app, admin, Role::Admin, "second-admin", vec![]).await;
    let plain = app
        .rotate_key(admin, ana.key_id.into(), None)
        .await
        .expect("a tenant key");
    assert_eq!(plain.admin_act, None, "a tenant key's rotation is neutral");
    let own = app
        .rotate_key(second.value.as_str(), second.key_id.into(), None)
        .await
        .expect("the second admin rotates its own key");
    assert_eq!(own.admin_act, None);
    let held = app
        .rotate_key(admin, second.key_id.into(), None)
        .await
        .expect("another admin's key, at once under sole_admin");
    let (_, state) = held.admin_act.expect("a held rotation is an admin act");
    assert_eq!(state.as_str(), "effective");
    app.rotate_key(admin, boot.admin_key.key_id.into(), None)
        .await
        .expect("an admin rotates its own key");
}

/// A rotation's `rotated_at` is its `key.rotated` envelope's `at`, and the
/// grace ends that instant plus the grace, read off no second clock
/// (ADR-0096 d13).
#[tokio::test]
async fn a_rotation_takes_its_instant_and_its_grace_from_the_envelope() {
    let store = MemStore::new();
    let (app, _) = rotation_app(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = boot.admin_key.value.as_str();
    let ana = agent(&app, admin, "ana", crew).await;
    let rotated = app
        .rotate_key(admin, ana.key_id.into(), Some(60))
        .await
        .expect("rotate");
    let events = journal(&store, boot.tenant_id).await;
    let at = events.last().expect("key.rotated").envelope.at.clone();
    assert_eq!(rotated.rotated_at, at);
    let until = rotated.previous_valid_until.expect("a grace");
    assert_eq!(until.unix_micros(), at.unix_micros() + 60_000_000);
}

/// A grant carrying `create` admits no child under a `frozen` parent: the
/// create is `access.verb_ceiling` with `details.reason: parent_frozen`,
/// and nothing is journalled (ADR-0097 d31; ADR-0009 d5).
#[tokio::test]
async fn creating_a_child_under_a_frozen_parent_is_refused() {
    let store = MemStore::new();
    let app = app_over(store.clone());
    let (boot, crew) = tenant(&app).await;
    let admin = &boot.admin_key.value;
    let ratifier = issue(&app, admin, Role::Reviewer, "dora", crew).await;
    let cold = workspace(&app, admin, "cold", boot.root_workspace_id).await;
    let mut submit = grant(cold, Role::Submitter);
    submit.create = true;
    let flagged = app
        .issue_key(
            admin.as_str(),
            &issue_req(
                Role::Contributor,
                "agent-cold",
                vec![grant(cold, Role::Reader), submit],
            ),
        )
        .await
        .expect("a flagged key");
    climb(
        &app,
        &store,
        (boot.tenant_id, admin, ratifier.key_id),
        cold,
        WorkspaceStatus::Frozen,
    )
    .await;
    let before = journal(&store, boot.tenant_id).await.len();
    let refused = app
        .create_workspace(
            flagged.value.as_str(),
            &name("thaw"),
            Some(cold.into()),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, AppError::ParentFrozen { workspace_id } if workspace_id == cold),
        "{refused:?}"
    );
    assert_eq!(journal(&store, boot.tenant_id).await.len(), before);
}
