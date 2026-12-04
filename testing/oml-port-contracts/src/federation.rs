//! Federated recall's phase 1 leakage and invariance laws (ADR-0072 d13,
//! phase 1, tests 1 to 9b), stated over the application and run
//! identically over every store: the in-memory double and PostgreSQL.
//! Each function takes a fresh store, builds its own tenant through the
//! app's verbs, and panics on violation.
//!
//! Test 9a's second half, an unreachable listed source refusing `503
//! cluster.source_unavailable` and an unreachable candidate listed in
//! `missing`, needs ADR-0073's nodes: on one database no source is ever
//! unreachable, so phase 1 proves the half it can, that a list's answer is
//! a function of the listed workspaces alone.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use oml_app::App;
use oml_app::app::{WIDEN_SIGNAL_MAX_AGE_SECS, WIDEN_SIGNAL_REFRESH_SECS, WidenLimits};
use oml_app::domain::access::Covers;
use oml_app::domain::binding::Binding;
use oml_app::domain::in_progress::{KeyProfile, WorkspaceMode};
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::{MemoryKind, Role, UsedBy, WorkspaceStatus};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, SeqIdGen};
use oml_app::federation::{FederationPolicyChange, Sources, Via};
use oml_app::ports::{ConnectionStore, JournalStore, WebStore};
use oml_app::search::{MatchMode, Pipeline, SearchConfig};
use oml_app::types::{
    AnchorFilter, AppError, BootstrapRequest, GrantRequest, IssueKeyRequest, IssuedKey,
    RecallRequest, RecallResult, SubmitRequest, Verdict,
};
use uuid::Uuid;

use crate::TEST_SEED;

/// The app every law runs: the pipelines a federated recall may run, with
/// `bm25` the default.
pub type FedApp<S> = App<S, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

static NAMES: AtomicU64 = AtomicU64::new(0);

fn name(value: &str) -> Name {
    Name::parse(value).expect("a fixture name")
}

fn fresh(prefix: &str) -> Name {
    name(&format!(
        "{prefix}-{}",
        NAMES.fetch_add(1, Ordering::Relaxed)
    ))
}

/// `key_id` linked to a person of its own and accepted from that person's
/// session, so it counts as that person (ADR-0085 d16; ADR-0097 d12).
pub async fn counted<S: WebStore + ConnectionStore>(
    app: &App<S, MemSigner, FixedClock, SeqIdGen, MarkerScanner>,
    admin: &str,
    tenant: Uuid,
    key_id: Uuid,
) -> oml_app::types::WebSessionRecord {
    use oml_app::app::Capacity;
    use oml_app::domain::web::Email;
    use oml_app::types::{Bearer, WebEmailRequest};
    let tag = tenant.simple().to_string();
    let mut sessions = Vec::new();
    let mut users = Vec::new();
    for (user, is_admin) in [(fresh("fed-ops"), true), (fresh("fed-person"), false)] {
        let (entry, _) = app
            .allow_web_email(
                admin,
                &WebEmailRequest {
                    email: Email::parse(&format!("{}-{}@example.com", user.as_str(), &tag[..8]))
                        .expect("an email"),
                    user: user.clone(),
                    admin: is_admin,
                },
            )
            .await
            .expect("an entry");
        app.web_ensure_keys(&entry).await.expect("session keys");
        let token = app
            .web_session_open(&entry, 3600, None)
            .await
            .expect("a session")
            .token;
        sessions.push(app.web_session(&token).await.expect("read").expect("live"));
        users.push(user);
    }
    let ops = app
        .web_caller(&sessions[0], Capacity::Admin)
        .await
        .expect("the console admin");
    app.link_key_to_person(
        Bearer::Session(&ops),
        key_id.into(),
        &users[1],
        Some("the person holds this key"),
    )
    .await
    .expect("linked");
    let own = app
        .web_caller(&sessions[1], Capacity::Web)
        .await
        .expect("the person's console");
    app.accept_key_link(Bearer::Session(&own), key_id.into())
        .await
        .expect("accepted");
    // The console admin's session, for a suite whose admin acts need a
    // person (ADR-0089 d16).
    sessions.swap_remove(0)
}

/// `key_id` linked to a new person of its own, `user`, by the console admin
/// `ops` and accepted from that person's session: a second person, as a
/// release's publisher must be (ADR-0085 d4).
pub async fn linked_to<S: WebStore + ConnectionStore>(
    app: &App<S, MemSigner, FixedClock, SeqIdGen, MarkerScanner>,
    admin: &str,
    tenant: Uuid,
    ops: &oml_app::types::WebSessionRecord,
    key_id: Uuid,
    user: &str,
) {
    use oml_app::app::Capacity;
    use oml_app::domain::web::Email;
    use oml_app::types::{Bearer, WebEmailRequest};
    let tag = tenant.simple().to_string();
    let user = fresh(user);
    let (entry, _) = app
        .allow_web_email(
            admin,
            &WebEmailRequest {
                email: Email::parse(&format!("{}-{}@example.com", user.as_str(), &tag[..8]))
                    .expect("an email"),
                user: user.clone(),
                admin: false,
            },
        )
        .await
        .expect("an entry");
    app.web_ensure_keys(&entry).await.expect("session keys");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("a session")
        .token;
    let session = app.web_session(&token).await.expect("read").expect("live");
    let by = app
        .web_caller(ops, Capacity::Admin)
        .await
        .expect("the console admin");
    app.link_key_to_person(
        Bearer::Session(&by),
        key_id.into(),
        &user,
        Some("the person holds this key"),
    )
    .await
    .expect("linked");
    let own = app
        .web_caller(&session, Capacity::Web)
        .await
        .expect("the person's console");
    app.accept_key_link(Bearer::Session(&own), key_id.into())
        .await
        .expect("accepted");
}

fn grant(node: Uuid, role: Role, deny: Vec<Uuid>) -> GrantRequest {
    GrantRequest {
        node: node.into(),
        role,
        deny: deny.into_iter().map(Into::into).collect(),
        covers: Covers::Subtree,
        create: false,
    }
}

/// The tree every law starts from, all `protected` but `drafts`:
///
/// ```text
/// universe
///  ├── crew ── home          the scope
///  ├── legal                 a candidate
///  ├── product               a candidate
///  └── drafts (development)  never a source
/// ```
///
/// `reader` reads `crew`'s subtree, `legal`, `product` and `drafts`; the
/// writer and the reviewer, a person, hold `universe`'s subtree, and the
/// publisher, a second person, publishes what the reviewer cuts. Every
/// fixture key reads at `tip`, and a source federates at its latest
/// published release (ADR-0085 O3; B1 of 2026-11-30).
pub struct FedWorld<S: JournalStore> {
    pub app: FedApp<S>,
    pub store: S,
    /// The app's clock: a test moves it to age a widen signal.
    pub clock: FixedClock,
    pub tenant: Uuid,
    pub admin: String,
    pub writer: IssuedKey,
    pub reviewer: IssuedKey,
    /// A second person's reviewer key, which publishes the reviewer's cuts.
    pub publisher: IssuedKey,
    pub reader: IssuedKey,
    pub nodes: BTreeMap<&'static str, Uuid>,
    parents: BTreeMap<&'static str, &'static str>,
    idem: AtomicU64,
    /// The releases published so far, which numbers the next label.
    releases: AtomicU64,
}

impl<S: WebStore + ConnectionStore + Clone> FedWorld<S> {
    /// The tree, the keys, and the rows each test adds to; federation on.
    pub async fn new(store: S) -> Self {
        Self::with_limits(store, WidenLimits::default()).await
    }

    /// [`Self::new`] with the widen signal's bounds set (#244).
    pub async fn with_limits(store: S, limits: WidenLimits) -> Self {
        let clock = FixedClock::new();
        let app = App::new(
            store.clone(),
            MemSigner::new(TEST_SEED),
            clock.clone(),
            SeqIdGen::new(),
            MarkerScanner::default(),
        )
        .with_search(
            SearchConfig::new(
                &[
                    Pipeline::Bm25,
                    Pipeline::Bm25Postings,
                    Pipeline::KeywordAny,
                    Pipeline::Bm25Sparse,
                    Pipeline::Bm25PostingsTime,
                ],
                Pipeline::Bm25,
            )
            .expect("a search config"),
        )
        .with_widen_limits(limits);
        let boot = app
            .bootstrap_tenant(&BootstrapRequest {
                tenant_name: fresh("fed"),
                admin_key_name: fresh("fed-admin"),
                admin_principal: "fed-admin".to_owned(),
            })
            .await
            .expect("bootstrap");
        let admin = boot.admin_key.value.clone();
        let root = boot.root_workspace_id;
        // Every fixture key is a person's at `tip`, the binding d7 gives a
        // person's key, so the scope half of each law reads the tip it was
        // written against (B1 of 2026-11-30).
        let issue = |role: Role, principal: &str, grants: Vec<GrantRequest>| {
            let req = IssueKeyRequest {
                profile: None,
                role,
                name: fresh("fed-key"),
                principal: principal.to_owned(),
                used_by: Some(UsedBy::Person),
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
                binding: Some(Binding::Tip),
            };
            let app = &app;
            let admin = admin.clone();
            async move { app.issue_key(admin.as_str(), &req).await.expect("issue") }
        };
        let writer = issue(
            Role::Contributor,
            "fed-writer",
            vec![
                grant(root, Role::Submitter, Vec::new()),
                grant(root, Role::Reader, Vec::new()),
            ],
        )
        .await;
        let reviewer = issue(
            Role::Reviewer,
            "fed-reviewer",
            vec![
                grant(root, Role::Reviewer, Vec::new()),
                grant(root, Role::Reader, Vec::new()),
            ],
        )
        .await;
        let publisher = issue(
            Role::Reviewer,
            "fed-publisher",
            vec![
                grant(root, Role::Reviewer, Vec::new()),
                grant(root, Role::Reader, Vec::new()),
            ],
        )
        .await;
        // The reviewer counts as a person, as a ladder ratification needs
        // (ADR-0097 d12, d17): linked to its person and accepted; the
        // publisher counts as another (ADR-0085 d4).
        let ops = counted(&app, admin.as_str(), boot.tenant_id, reviewer.key_id).await;
        linked_to(
            &app,
            admin.as_str(),
            boot.tenant_id,
            &ops,
            publisher.key_id,
            "fed-publisher",
        )
        .await;
        let mut world = FedWorld {
            app,
            store,
            clock,
            tenant: boot.tenant_id,
            admin,
            writer,
            reviewer: reviewer.clone(),
            publisher,
            reader: reviewer,
            nodes: BTreeMap::from([("universe", root)]),
            parents: BTreeMap::new(),
            idem: AtomicU64::new(0),
            releases: AtomicU64::new(0),
        };
        for (node, parent) in [
            ("crew", "universe"),
            ("home", "crew"),
            ("legal", "universe"),
            ("product", "universe"),
            ("drafts", "universe"),
        ] {
            world.create(node, parent).await;
        }
        world.reader = world
            .key(Role::Reader, &["crew", "legal", "product", "drafts"], &[])
            .await;
        world
            .app
            .set_federation_policy(
                world.admin.as_str(),
                FederationPolicyChange {
                    enabled: Some(true),
                    ..FederationPolicyChange::default()
                },
            )
            .await
            .expect("federation on");
        world
    }

    /// The node named `node`.
    #[must_use]
    pub fn node(&self, node: &str) -> Uuid {
        self.nodes[node]
    }

    /// A `development` node under `parent`.
    pub async fn create(&mut self, node: &'static str, parent: &'static str) -> Uuid {
        let id = self
            .app
            .create_workspace(
                self.admin.as_str(),
                &name(node),
                Some(self.node(parent).into()),
                None,
            )
            .await
            .expect("create a workspace")
            .workspace
            .workspace_id;
        self.nodes.insert(node, id);
        self.parents.insert(node, parent);
        id
    }

    /// Whether `node` lies in `top`'s subtree.
    fn under(&self, node: &str, top: &str) -> bool {
        let mut at = node;
        loop {
            if at == top {
                return true;
            }
            match self.parents.get(at) {
                Some(parent) => at = parent,
                None => return false,
            }
        }
    }

    /// A key with reader on each of `reads`' subtrees, each grant denying
    /// the nodes of `deny` beneath it: a per-grant deny. It reads at `tip`,
    /// as every fixture key does (B1 of 2026-11-30).
    pub async fn key(&self, role: Role, reads: &[&str], deny: &[&str]) -> IssuedKey {
        self.key_at(role, reads, deny, UsedBy::Person, Some(Binding::Tip))
            .await
    }

    /// [`Self::key`] used by `used_by`, at `binding` or its default.
    pub async fn key_at(
        &self,
        role: Role,
        reads: &[&str],
        deny: &[&str],
        used_by: UsedBy,
        binding: Option<Binding>,
    ) -> IssuedKey {
        self.app
            .issue_key(
                self.admin.as_str(),
                &IssueKeyRequest {
                    profile: None,
                    role,
                    name: fresh("fed-key"),
                    principal: format!("fed-{}", NAMES.fetch_add(1, Ordering::Relaxed)),
                    used_by: Some(used_by),
                    default_workspace: None,
                    crew: None,
                    grants: reads
                        .iter()
                        .map(|r| {
                            let beneath: Vec<Uuid> = deny
                                .iter()
                                .filter(|d| self.under(d, r))
                                .map(|d| self.node(d))
                                .collect();
                            grant(self.node(r), Role::Reader, beneath)
                        })
                        .collect(),
                    connect_code: false,
                    user: None,
                    guardrail_scope: None,
                    expiry: None,
                    requests_per_minute: None,
                    person: None,
                    create_workspaces: Vec::new(),
                    binding,
                },
            )
            .await
            .expect("issue a reader")
    }

    /// One claim on `node`, approved by the reviewer, a person.
    pub async fn promote(&self, node: &str, body: &str) -> Uuid {
        let id = self.hold(node, body).await;
        self.app
            .post_verdict(self.reviewer.value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
        id
    }

    /// One claim on `node` by the writer, left held.
    pub async fn hold(&self, node: &str, body: &str) -> Uuid {
        let n = self.idem.fetch_add(1, Ordering::Relaxed);
        self.app
            .submit_memory(
                self.writer.value.as_str(),
                &SubmitRequest {
                    origin: None,
                    on_similar: Default::default(),
                    valid_from: None,
                    valid_until: None,
                    anchor: None,
                    idempotency_key: format!("fed-{n}"),
                    claim_key: Some(format!("fed-claim-{n}")),
                    verb: None,
                    kind: MemoryKind::Memory,
                    body: body.to_owned(),
                    workspace: Some(self.node(node).into()),
                    derives_from: Vec::new(),
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    format: None,
                    title: None,
                },
            )
            .await
            .expect("submit")
            .receipt
            .memory_id
    }

    /// `node` moves to `protected`: the admin proposes, the person ratifies.
    pub async fn commit(&self, node: &str) {
        let proposal = self
            .app
            .propose_transition(
                self.admin.as_str(),
                self.node(node).into(),
                WorkspaceStatus::Protected,
            )
            .await
            .expect("propose committed");
        self.app
            .ratify_transition(
                self.reviewer.value.as_str(),
                self.node(node).into(),
                proposal.transition_id,
            )
            .await
            .expect("ratify committed");
    }

    /// `node`'s subtree cut by the reviewer and published by the publisher
    /// under the next label: what O3 federates (ADR-0085 d4, O3; B1 of
    /// 2026-11-30). The release's id.
    pub async fn release(&self, node: &str) -> Uuid {
        let n = self.releases.fetch_add(1, Ordering::Relaxed) + 1;
        let id = self
            .app
            .propose_release(self.reviewer.value.as_str(), self.node(node).into())
            .await
            .expect("cut a candidate")
            .record
            .release_id;
        self.app
            .publish_release(
                self.publisher.value.as_str(),
                self.node(node).into(),
                id,
                &format!("{n}.0.0"),
            )
            .await
            .expect("publish the candidate");
        id
    }

    /// Sets the tenant's `max_sources`.
    pub async fn max_sources(&self, max: u32) {
        self.app
            .set_federation_policy(
                self.admin.as_str(),
                FederationPolicyChange {
                    max_sources: Some(max),
                    ..FederationPolicyChange::default()
                },
            )
            .await
            .expect("set max_sources");
    }

    /// A recall of `query` at `scope` under `sources`.
    pub async fn recall(
        &self,
        key: &IssuedKey,
        query: &str,
        scope: &str,
        sources: Option<Sources>,
        search: &str,
        k: usize,
    ) -> Result<RecallResult, AppError> {
        self.recall_held(key, query, scope, sources, search, k, false)
            .await
    }

    /// A recall that asks for the key's widen signal at `scope`, then the
    /// build the lead runs off the request: the next recall reads it.
    pub async fn fresh_signal(
        &self,
        key: &IssuedKey,
        query: &str,
        scope: &str,
        sources: Option<Sources>,
    ) {
        let _ = self.recall(key, query, scope, sources, "bm25", 10).await;
        self.app.refresh_widen_signals().await;
    }

    /// [`Self::recall`], with the key's own held rows when `held`.
    #[allow(clippy::too_many_arguments, reason = "one recall's fields")]
    pub async fn recall_held(
        &self,
        key: &IssuedKey,
        query: &str,
        scope: &str,
        sources: Option<Sources>,
        search: &str,
        k: usize,
        held: bool,
    ) -> Result<RecallResult, AppError> {
        self.app
            .recall(
                key.value.as_str(),
                &RecallRequest {
                    query: query.to_owned(),
                    k,
                    workspace: Some(self.node(scope).into()),
                    kinds: Vec::new(),
                    include_text: true,
                    include_unreviewed: Some(held),
                    max_tokens: None,
                    search: Some(search.to_owned()),
                    match_mode: MatchMode::Any,
                    timings: false,
                    include_expired: false,
                    now: None,
                    anchor: AnchorFilter::default(),
                    sources,
                    as_of: None,
                },
            )
            .await
    }

    /// The seeded world every law but 9b reads: rows that hold the query's
    /// words in the scope, in each candidate, in `crew` and in `drafts`.
    pub async fn seeded(store: S) -> Self {
        let world = Self::new(store).await;
        for (node, body) in [
            ("home", "the invoice export runs nightly"),
            ("home", "retry the deploy twice before paging"),
            ("crew", "crew rota for the invoice desk"),
            ("legal", "the invoice retry policy is three attempts"),
            ("legal", "a legal hold keeps invoice archives"),
            ("product", "retry banner copy for the product page"),
            ("product", "the product roadmap names no invoice change"),
            ("drafts", "draft invoice retry policy"),
        ] {
            world.promote(node, body).await;
        }
        for node in ["home", "crew", "legal", "product"] {
            world.commit(node).await;
        }
        // The two sources publish what they hold, so a federated read
        // serves it (O3).
        for node in ["legal", "product"] {
            world.release(node).await;
        }
        world
    }
}

/// Everything an answer serves and records, but its `recall_id` and its
/// timings: the hits with their scores' bits, terms and `via`, the steering,
/// `search.sources`, `search.widen`, the spellings, the terms, the pruned
/// words, the served ids, the digest and the event's federation record.
#[must_use]
pub fn fingerprint(r: &RecallResult) -> String {
    let hits: Vec<String> = r
        .hits
        .iter()
        .map(|h| {
            format!(
                "{}:{:08x}:{:?}:{:?}:{:?}:{:?}",
                h.served.memory.memory_id,
                h.score.to_bits(),
                h.matched,
                h.via,
                h.source,
                h.served.workspace_path,
            )
        })
        .collect();
    let steering: Vec<Uuid> = r.steering.iter().map(|m| m.memory.memory_id).collect();
    format!(
        "hits={hits:?} steering={steering:?} sources={:?} widen={:?} did_you_mean={:?} terms={:?} pruned={:?} served={:?} digest={} event={:?} budget={:?} access={:?}",
        r.sources,
        r.widen,
        r.did_you_mean,
        r.terms,
        r.pruned,
        r.served_ids,
        r.query_digest,
        r.federation,
        r.budget,
        r.access,
    )
}

/// The modes the leakage laws compare: `scope`, `wide` and a list.
fn modes() -> Vec<Option<Sources>> {
    vec![
        None,
        Some(Sources::Scope),
        Some(Sources::Wide),
        Some(Sources::List(vec![
            "legal".to_owned(),
            "product".to_owned(),
        ])),
    ]
}

const QUERIES: [&str; 3] = [
    "invoice retry policy",
    "invoice archives",
    "nightly deploy paging",
];

/// Each mode's and query's fingerprint for `key` at `home`, at `k` 10 and
/// with `max_sources` 8 and 1, so a cut is exercised; each `scope` answer
/// read off a widen signal built over the rows as they are now.
async fn answers<S: WebStore + ConnectionStore + Clone>(
    w: &FedWorld<S>,
    key: &IssuedKey,
) -> Vec<String> {
    let mut out = Vec::new();
    // Every signal built before is past its bound, so each is rebuilt.
    w.clock.advance(WIDEN_SIGNAL_MAX_AGE_SECS.unsigned_abs());
    for max in [8, 1] {
        w.max_sources(max).await;
        for sources in modes() {
            for query in QUERIES {
                w.fresh_signal(key, query, "home", sources.clone()).await;
                let answer = w
                    .recall(key, query, "home", sources.clone(), "bm25", 10)
                    .await;
                out.push(match answer {
                    Ok(r) => fingerprint(&r),
                    Err(e) => format!("refused {e:?}"),
                });
            }
        }
    }
    w.max_sources(8).await;
    out
}

/// Test 1: an unreadable W — a per-grant deny on a child of a readable
/// parent — whose rows match every query changes no byte of `sources`,
/// `considered`, `cut`, hits, scores, `did_you_mean`, the counts
/// or the event's record, against W absent: an empty `development` node no
/// key reads into, which is no source.
pub async fn an_unreadable_workspace_changes_no_byte_of_any_answer<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let mut w = FedWorld::seeded(store).await;
    w.create("secret", "crew").await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &["secret"])
        .await;
    let absent = answers(&w, &key).await;
    for _ in 0..3 {
        w.promote(
            "secret",
            "invoice retry policy archives nightly deploy paging",
        )
        .await;
    }
    w.commit("secret").await;
    let present = answers(&w, &key).await;
    assert_eq!(
        absent, present,
        "an unreadable protected workspace whose rows match every query changed an answer"
    );
}

/// Test 2: W readable but `development`, in progress, or committed with
/// `accept_federated` off changes no byte of an answer scoped elsewhere.
pub async fn a_readable_workspace_that_is_no_source_changes_no_byte<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let mut w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    let absent = answers(&w, &key).await;
    let body = "invoice retry policy archives nightly deploy paging";

    w.create("draft-w", "crew").await;
    w.promote("draft-w", body).await;
    assert_eq!(
        absent,
        answers(&w, &key).await,
        "a development node moved an answer"
    );

    // An in-progress node is `development` by construction (ADR-0030 d1),
    // so this step holds whether or not the trust predicate checks the mark;
    // the predicate's own unit test holds the mark.
    w.app
        .set_workspace_mode(
            w.reviewer.value.as_str(),
            Reference::Id(w.node("draft-w")),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("mark in progress");
    assert_eq!(
        absent,
        answers(&w, &key).await,
        "an in-progress node moved an answer"
    );

    w.create("declining", "crew").await;
    w.promote("declining", body).await;
    w.commit("declining").await;
    w.app
        .set_workspace_federation(
            w.reviewer.value.as_str(),
            Reference::Id(w.node("declining")),
            false,
        )
        .await
        .expect("decline federated reads");
    assert_eq!(
        absent,
        answers(&w, &key).await,
        "a node declining federated reads moved an answer"
    );
}

/// Test 3: a key that reads the scope and not W never meets W's id or
/// name, in any recall mode's whole answer or in the scope's read.
pub async fn a_scope_reader_never_meets_an_unreadable_workspace<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = FedWorld::seeded(store).await;
    let key = w.key(Role::Reader, &["home"], &[]).await;
    let legal = w.node("legal");
    for sources in [
        None,
        Some(Sources::Scope),
        Some(Sources::Wide),
        Some(Sources::List(vec!["home".to_owned()])),
    ] {
        for query in QUERIES {
            let answer = w
                .recall(&key, query, "home", sources.clone(), "bm25", 10)
                .await
                .expect("a recall at the scope it reads");
            let body = format!("{answer:?}");
            assert!(
                !body.contains(&legal.to_string()) && !body.contains("legal"),
                "an answer named an unreadable workspace: {body}"
            );
        }
    }
    let info = w
        .app
        .workspace_info(key.value.as_str(), Some(Reference::Id(w.node("home"))))
        .await
        .expect("the scope's read");
    let body = format!("{info:?}");
    assert!(!body.contains(&legal.to_string()) && !body.contains("legal"));
}

/// Test 4's world: a key reading `crew`, `legal`, `product` and `drafts`
/// and denied `secret`, `secret-dev` and `secret-declining`, three
/// unreadable workspaces the read check must refuse before a status or a
/// policy is looked at, and a declining node inside the scope.
pub struct RefusalWorld<S: JournalStore> {
    pub world: FedWorld<S>,
    pub key: IssuedKey,
    /// The one promoted row of `secret`, which a caller may copy into it.
    pub secret: Uuid,
}

/// Test 4, the world.
pub async fn refusal_world<S: WebStore + ConnectionStore + Clone>(store: S) -> RefusalWorld<S> {
    let mut w = FedWorld::seeded(store).await;
    w.create("secret", "crew").await;
    let secret = w.promote("secret", "invoice retry policy").await;
    w.commit("secret").await;
    // Unreadable nodes a status or a policy would refuse if it were read
    // before the read check: a `development` one and a declining one.
    w.create("secret-dev", "crew").await;
    w.promote("secret-dev", "invoice retry policy").await;
    w.create("secret-declining", "crew").await;
    w.promote("secret-declining", "invoice retry policy").await;
    w.commit("secret-declining").await;
    // A declining node inside the scope, which a list may name.
    w.create("home-annex", "home").await;
    w.promote("home-annex", "invoice annex").await;
    w.commit("home-annex").await;
    for node in ["secret-declining", "home-annex", "product"] {
        w.app
            .set_workspace_federation(
                w.reviewer.value.as_str(),
                Reference::Id(w.node(node)),
                false,
            )
            .await
            .expect("decline federated reads");
    }
    let key = w
        .key(
            Role::Reader,
            &["crew", "legal", "product", "drafts"],
            &["secret", "secret-dev", "secret-declining"],
        )
        .await;
    RefusalWorld {
        world: w,
        key,
        secret,
    }
}

/// Test 4, one sample: `runs` recalls of the list `names`, each refused,
/// the refusal of each the same bytes, returned. The work these reads do is
/// what the caller counts (#295).
pub async fn refusal_sample<S: WebStore + ConnectionStore + Clone>(
    t: &RefusalWorld<S>,
    names: [&str; 2],
    runs: usize,
) -> String {
    let list = Some(Sources::List(
        names.iter().map(|n| (*n).to_owned()).collect(),
    ));
    let mut first: Option<String> = None;
    for _ in 0..runs {
        let refused = match t
            .world
            .recall(&t.key, "invoice", "home", list.clone(), "bm25", 10)
            .await
        {
            Ok(answer) => panic!("answered: {}", fingerprint(&answer)),
            Err(e) => format!("{e:?}"),
        };
        assert_eq!(
            first.get_or_insert_with(|| refused.clone()),
            &refused,
            "a list's refusal changed between runs"
        );
    }
    first.expect("at least one run")
}

/// Test 4's timing half: wall times of `runs` refusals of a list naming an
/// unreadable workspace and of one naming an absent name, interleaved after
/// four warm-ups of each, so neither pays the other's cold caches. A
/// measurement run weekly by the bench workflow, not by the gating suite
/// (#295).
pub async fn refusal_timings<S: WebStore + ConnectionStore + Clone>(
    t: &RefusalWorld<S>,
    runs: usize,
) -> (Vec<f64>, Vec<f64>) {
    let (mut unreadable, mut absent) = (Vec::with_capacity(runs), Vec::with_capacity(runs));
    for i in 0..runs + 4 {
        for (names, into) in [
            (["legal", "secret"], &mut unreadable),
            (["legal", "nowhere"], &mut absent),
        ] {
            let started = Instant::now();
            refusal_sample(t, names, 1).await;
            if i >= 4 {
                into.push(started.elapsed().as_secs_f64());
            }
        }
    }
    (unreadable, absent)
}

/// Test 4's comparison: an unreadable name's refusal and an absent one's
/// take the same median time within noise, a factor of 3 and 2 ms.
pub fn assert_refusals_within_noise(unreadable: Vec<f64>, absent: Vec<f64>) {
    let (a, b) = (quantile(unreadable, 0.5), quantile(absent, 0.5));
    assert!(
        a <= b * 3.0 + 0.002 && b <= a * 3.0 + 0.002,
        "an unreadable name's refusal took {a}s against an absent one's {b}s"
    );
}

/// Test 4: an unreadable name in a list is refused exactly as an absent
/// one, at its index; a list with one unusable name is refused whole; and
/// the shape refusals come in d5's order: the list's shape, federation on,
/// a `Cc` pipeline, then the names. The two refusals' work, which a
/// latency would show, is counted by each store's own test, not timed here
/// (#295).
pub async fn a_list_is_answered_whole_or_refused_in_d5s_order<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let RefusalWorld { world: w, key, .. } = refusal_world(store).await;
    let list = |names: &[&str]| {
        Some(Sources::List(
            names.iter().map(|n| (*n).to_owned()).collect(),
        ))
    };
    let refusal = |r: Result<RecallResult, AppError>| match r {
        Ok(answer) => panic!("answered: {}", fingerprint(&answer)),
        Err(e) => format!("{e:?}"),
    };
    let unreadable = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "secret"]),
            "bm25",
            10,
        )
        .await,
    );
    let absent = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "nowhere"]),
            "bm25",
            10,
        )
        .await,
    );
    assert_eq!(
        unreadable, absent,
        "an unreadable and an absent name differ"
    );
    assert_eq!(
        unreadable,
        format!("{:?}", AppError::SourceNotFound { index: 1 })
    );
    // The read check comes before any status or policy: an unreadable
    // development node and an unreadable declining one are the same bytes as
    // an absent name, at their index (d5, d6).
    for hidden in ["secret-dev", "secret-declining"] {
        assert_eq!(
            refusal(
                w.recall(
                    &key,
                    "invoice",
                    "home",
                    list(&["legal", hidden]),
                    "bm25",
                    10
                )
                .await,
            ),
            absent,
            "{hidden} was refused apart from an absent name"
        );
    }
    // The first unusable name decides, whatever follows it.
    assert_eq!(
        refusal(
            w.recall(
                &key,
                "invoice",
                "home",
                list(&["legal", "nowhere", "drafts"]),
                "bm25",
                10,
            )
            .await,
        ),
        absent
    );
    let first_untrusted = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "drafts", "nowhere"]),
            "bm25",
            10,
        )
        .await,
    );
    assert!(
        first_untrusted.contains("SourceRefused { index: 1, reason: Untrusted }"),
        "{first_untrusted}"
    );
    // A readable node outside the scope that declines is refused by its
    // reason; one inside the scope is searched.
    let declining = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "product"]),
            "bm25",
            10,
        )
        .await,
    );
    assert!(
        declining.contains("SourceRefused { index: 1, reason: DeclinesFederation }"),
        "{declining}"
    );
    let inside = w
        .recall(&key, "invoice", "home", list(&["home-annex"]), "bm25", 10)
        .await
        .expect("a declining node inside the scope may be listed");
    assert!(
        inside
            .hits
            .iter()
            .all(|h| h.served.memory.workspace_id == w.node("home-annex"))
            && !inside.hits.is_empty()
    );
    // Refused whole: a list with one untrusted name answers nothing.
    let untrusted = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "drafts"]),
            "bm25",
            10,
        )
        .await,
    );
    assert!(
        untrusted.contains("SourceRefused { index: 1, reason: Untrusted }"),
        "{untrusted}"
    );
    // d5's order.
    let empty = refusal(
        w.recall(&key, "invoice", "home", list(&[]), "bm25", 10)
            .await,
    );
    assert!(
        empty.contains("/sources") && empty.contains("empty"),
        "{empty}"
    );
    let twice = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "legal"]),
            "bm25",
            10,
        )
        .await,
    );
    assert!(
        twice.contains("/sources") && twice.contains("twice"),
        "{twice}"
    );
    w.max_sources(1).await;
    let over = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["legal", "product"]),
            "bm25",
            10,
        )
        .await,
    );
    assert!(
        over.contains("/sources") && over.contains("max_sources"),
        "{over}"
    );
    w.max_sources(8).await;
    // A Cc pipeline is refused at /search before any name is looked at.
    let cc = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            list(&["secret"]),
            "bm25-sparse",
            10,
        )
        .await,
    );
    assert!(cc.contains("SourcesUnderCc"), "{cc}");
    let cc_wide = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            Some(Sources::Wide),
            "bm25-sparse",
            10,
        )
        .await,
    );
    assert!(cc_wide.contains("SourcesUnderCc"), "{cc_wide}");
    // Federation off is refused at /sources before the pipeline is.
    w.app
        .set_federation_policy(
            w.admin.as_str(),
            FederationPolicyChange {
                enabled: Some(false),
                ..FederationPolicyChange::default()
            },
        )
        .await
        .expect("federation off");
    let off = refusal(
        w.recall(
            &key,
            "invoice",
            "home",
            Some(Sources::Wide),
            "bm25-sparse",
            10,
        )
        .await,
    );
    assert!(
        off.contains("/sources") && off.contains("federation is off"),
        "{off}"
    );
    // And the shape before federation.
    let off_empty = refusal(
        w.recall(&key, "invoice", "home", list(&[]), "bm25", 10)
            .await,
    );
    assert!(off_empty.contains("empty"), "{off_empty}");
}

/// Test 5: reader on a source revoked, then a recall at once: the source is
/// absent, so no candidate set was cached.
pub async fn a_revoked_source_is_absent_from_the_next_recall<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    let legal = w.node("legal");
    let named = |r: &RecallResult| {
        r.sources
            .as_ref()
            .is_some_and(|s| s.searched.iter().any(|x| x.workspace_id == legal))
            || r.hits.iter().any(|h| h.served.memory.workspace_id == legal)
    };
    let before = w
        .recall(
            &key,
            "invoice retry policy",
            "home",
            Some(Sources::Wide),
            "bm25",
            10,
        )
        .await
        .expect("wide");
    assert!(named(&before), "legal is searched while the key reads it");
    w.app
        .deny_key(
            w.admin.as_str(),
            Reference::Id(key.key_id),
            Reference::Id(legal),
        )
        .await
        .expect("deny legal");
    let after = w
        .recall(
            &key,
            "invoice retry policy",
            "home",
            Some(Sources::Wide),
            "bm25",
            10,
        )
        .await
        .expect("wide");
    assert!(!named(&after), "a revoked source was searched");
    assert!(!format!("{after:?}").contains(&legal.to_string()));
    let refused = w
        .recall(
            &key,
            "invoice",
            "home",
            Some(Sources::List(vec!["legal".to_owned()])),
            "bm25",
            10,
        )
        .await
        .expect_err("a revoked listed source");
    assert_eq!(
        format!("{refused:?}"),
        format!("{:?}", AppError::SourceNotFound { index: 0 })
    );
}

/// Test 6: a scope hit's score is the same whether a source is selected or
/// not, and the answer for any searched set is the union's restricted to
/// it, on `search` (`bm25` and `bm25-postings`; the PostgreSQL suite runs
/// the latter with limits under which a selection's postings cross the
/// budget).
pub async fn a_hits_score_never_depends_on_which_sources_were_selected<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
    search: &str,
) {
    a_hits_score_never_depends_on_selection_at(store, search, 100).await;
}

/// Test 6 at `k`: a small `k` makes a pruning read's rescore depth bind.
pub async fn a_hits_score_never_depends_on_selection_at<S: WebStore + ConnectionStore + Clone>(
    store: S,
    search: &str,
    k: usize,
) {
    let w = FedWorld::seeded(store).await;
    for i in 0..6 {
        w.promote("legal", &format!("invoice retry policy note {i}"))
            .await;
    }
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    for query in QUERIES {
        w.max_sources(8).await;
        // The union's ranking, read deep, so restricting it and then cutting
        // at k is the law's right side (d7.2).
        let union = w
            .recall(&key, query, "home", Some(Sources::Wide), search, 100)
            .await
            .expect("the union");
        let union_report = union.sources.clone().expect("a wide report");
        assert_eq!(union_report.cut.count, 0, "below the cap nothing is cut");
        for max in [0, 1, 2] {
            w.max_sources(max).await;
            let capped = w
                .recall(&key, query, "home", Some(Sources::Wide), search, k)
                .await
                .expect("a capped wide");
            let report = capped.sources.clone().expect("a wide report");
            let searched: Vec<Uuid> = report.searched.iter().map(|s| s.workspace_id).collect();
            let restricted: Vec<(Uuid, u32)> = union
                .hits
                .iter()
                .filter(|h| searched.contains(&h.served.memory.workspace_id))
                .map(|h| (h.served.memory.memory_id, h.score.to_bits()))
                .take(k)
                .collect();
            let got: Vec<(Uuid, u32)> = capped
                .hits
                .iter()
                .map(|h| (h.served.memory.memory_id, h.score.to_bits()))
                .collect();
            assert_eq!(
                got, restricted,
                "{search} at max_sources {max} for {query:?}: the answer is not the union's restricted to its searched set"
            );
            // `search.matched_by_kind` counts the candidates after the list
            // is restricted to the searched nodes, so no row of an
            // unsearched source is counted (ADR-0092 d4). Read as deep as
            // the union, the count is the union's hits in the searched set.
            if k >= 100 {
                let in_searched = union
                    .hits
                    .iter()
                    .filter(|h| searched.contains(&h.served.memory.workspace_id))
                    .count() as u64;
                let counted: u64 = capped.matched_by_kind.iter().map(|(_, n)| n).sum();
                assert_eq!(
                    counted, in_searched,
                    "{search} at max_sources {max} for {query:?}: matched_by_kind counted a row outside the searched set"
                );
            }
            assert_eq!(
                capped.pruned, union.pruned,
                "the pruned words moved with the selection"
            );
            assert_eq!(
                capped
                    .federation
                    .as_ref()
                    .map(|f| &f.reference_workspace_ids),
                union
                    .federation
                    .as_ref()
                    .map(|f| &f.reference_workspace_ids),
                "the reference set moved with the selection"
            );
        }
    }
    w.max_sources(8).await;
}

/// Test 7's world: a key reading `crew` and `legal`, and two committed
/// workspaces it does not read, each holding one matching row the caller
/// copies.
pub struct TimingWorld<S: JournalStore> {
    pub world: FedWorld<S>,
    pub key: IssuedKey,
    /// The template rows of the two unreadable workspaces, each to be copied
    /// into its own by the store's bulk path: `vault`, outside every grant
    /// root, and `vault-denied`, a denied child of the readable `crew`,
    /// which the candidate loop walks past.
    pub templates: [Uuid; 2],
    pub w: [Uuid; 2],
}

/// Test 7, the world.
pub async fn timing_world<S: WebStore + ConnectionStore + Clone>(store: S) -> TimingWorld<S> {
    let mut world = FedWorld::seeded(store).await;
    let mut templates = [Uuid::nil(); 2];
    for (i, (node, parent)) in [("vault", "universe"), ("vault-denied", "crew")]
        .into_iter()
        .enumerate()
    {
        world.create(node, parent).await;
        templates[i] = world
            .promote(node, "invoice retry policy archives nightly deploy paging")
            .await;
        world.commit(node).await;
    }
    let key = world
        .key(Role::Reader, &["crew", "legal"], &["vault-denied"])
        .await;
    let w = [world.node("vault"), world.node("vault-denied")];
    TimingWorld {
        world,
        key,
        templates,
        w,
    }
}

/// Test 7, one sample: wall times of `runs` `wide` recalls under `search`,
/// after one warm-up.
pub async fn timing_sample<S: WebStore + ConnectionStore + Clone>(
    t: &TimingWorld<S>,
    search: &str,
    runs: usize,
) -> Vec<f64> {
    let mut out = Vec::with_capacity(runs);
    for i in 0..=runs {
        let started = Instant::now();
        let answer = t
            .world
            .recall(
                &t.key,
                QUERIES[i % QUERIES.len()],
                "home",
                Some(Sources::Wide),
                search,
                10,
            )
            .await
            .expect("wide");
        let elapsed = started.elapsed().as_secs_f64();
        assert!(
            answer
                .hits
                .iter()
                .all(|h| !t.w.contains(&h.served.memory.workspace_id))
        );
        if i > 0 {
            out.push(elapsed);
        }
    }
    out
}

/// Test 7's deterministic half: the [`fingerprint`] of each query's `wide`
/// recall under `search`, every hit outside W. Equal before and after W's
/// copies, it shows no copied row and no statistic of one reaches the
/// answer, whatever the host's load; the timing half is a measurement run
/// outside the gating suite (#278).
pub async fn answer_sample<S: WebStore + ConnectionStore + Clone>(
    t: &TimingWorld<S>,
    search: &str,
) -> Vec<String> {
    let mut out = Vec::with_capacity(QUERIES.len());
    for query in QUERIES {
        let answer = t
            .world
            .recall(&t.key, query, "home", Some(Sources::Wide), search, 10)
            .await
            .expect("wide");
        assert!(
            answer
                .hits
                .iter()
                .all(|h| !t.w.contains(&h.served.memory.workspace_id)),
            "a row of an unreadable workspace was served"
        );
        out.push(fingerprint(&answer));
    }
    out
}

/// Test 7, the comparison: W with no copies against W with many, p50 and
/// p95 within noise — p50 within a factor of 2 and 3 ms, p95, which the
/// suite's other tests running beside it move most, within a factor of 3
/// and 10 ms. A read that scanned W's rows grows with them past both.
pub fn assert_within_noise(without: Vec<f64>, with: Vec<f64>) {
    for (q, factor, slack) in [(0.5, 2.0, 0.003), (0.95, 3.0, 0.010)] {
        let (a, b) = (quantile(without.clone(), q), quantile(with.clone(), q));
        assert!(
            b <= a * factor + slack && a <= b * factor + slack,
            "p{} moved from {a}s to {b}s with the unreadable rows",
            (q * 100.0) as u32
        );
    }
}

fn quantile(mut v: Vec<f64>, q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let i = ((v.len() as f64) * q).ceil() as usize;
    v[i.saturating_sub(1).min(v.len() - 1)]
}

/// Test 8: with federation off, `scope` is today's answer byte for byte —
/// absent and explicit alike, no report, no hint, no record — and `wide`
/// and a list are refused at `/sources`; turned on, a `scope` answer
/// is the same answer byte for byte but for the widen hint.
pub async fn with_federation_off_scope_is_todays_answer_and_wider_is_refused<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    let on: Vec<RecallResult> = {
        let mut v = Vec::new();
        for query in QUERIES {
            w.fresh_signal(&key, query, "home", None).await;
            v.push(
                w.recall(&key, query, "home", None, "bm25", 10)
                    .await
                    .expect("scope"),
            );
        }
        v
    };
    w.app
        .set_federation_policy(
            w.admin.as_str(),
            FederationPolicyChange {
                enabled: Some(false),
                ..FederationPolicyChange::default()
            },
        )
        .await
        .expect("federation off");
    for (i, query) in QUERIES.iter().enumerate() {
        let absent = w
            .recall(&key, query, "home", None, "bm25", 10)
            .await
            .expect("scope");
        let explicit = w
            .recall(&key, query, "home", Some(Sources::Scope), "bm25", 10)
            .await
            .expect("scope");
        assert_eq!(fingerprint(&absent), fingerprint(&explicit));
        assert!(absent.sources.is_none() && absent.widen.is_none() && absent.federation.is_none());
        assert!(
            explicit.widen.is_none(),
            "federation off, a held signal served the hint"
        );
        assert!(absent.hits.iter().all(|h| h.source.is_none()));
        // On, the same answer byte for byte but for the hint: `scope` does
        // no federation work (d12, as amended; #244).
        let mut same = on[i].clone();
        same.widen = None;
        assert_eq!(fingerprint(&absent), fingerprint(&same), "{query}");
        for sources in [Sources::Wide, Sources::List(vec!["legal".to_owned()])] {
            let refused = w
                .recall(&key, query, "home", Some(sources), "bm25", 10)
                .await
                .expect_err("refused with federation off");
            let text = format!("{refused:?}");
            assert!(
                text.contains("/sources") && text.contains("federation is off"),
                "{text}"
            );
        }
    }
}

/// Test 9a: a list's scores and answer are byte-identical whatever the
/// unlisted workspaces hold.
pub async fn a_lists_answer_depends_on_the_listed_workspaces_alone<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let mut w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    let listed = || {
        Some(Sources::List(vec![
            "legal".to_owned(),
            "product".to_owned(),
        ]))
    };
    let mut before = Vec::new();
    for query in QUERIES {
        before.push(fingerprint(
            &w.recall(&key, query, "home", listed(), "bm25", 10)
                .await
                .expect("a list"),
        ));
    }
    for node in ["home", "crew"] {
        for _ in 0..3 {
            w.promote(node, "invoice retry policy archives nightly deploy paging")
                .await;
        }
    }
    w.create("annex", "universe").await;
    w.promote("annex", "invoice retry policy archives").await;
    w.commit("annex").await;
    let key_after = &key;
    for (i, query) in QUERIES.iter().enumerate() {
        let after = fingerprint(
            &w.recall(key_after, query, "home", listed(), "bm25", 10)
                .await
                .expect("a list"),
        );
        assert_eq!(
            before[i], after,
            "an unlisted workspace moved a list's answer for {query:?}"
        );
    }
}

/// The world test 9b and the signal's laws read: `home`, the scope, and
/// `legal` hold "kiwi" at the same rate per row; `product` holds it on one
/// stray row; `orchard`, under `crew`, holds it on both its rows when
/// `orchard` is true. The key reads `crew`, `legal` and `product`.
pub async fn kiwi_world<S: WebStore + ConnectionStore + Clone>(
    store: S,
    orchard: bool,
) -> (FedWorld<S>, IssuedKey) {
    kiwi_world_within(store, orchard, WidenLimits::default()).await
}

/// [`kiwi_world`] under the widen signal's bounds `limits`.
pub async fn kiwi_world_within<S: WebStore + ConnectionStore + Clone>(
    store: S,
    orchard: bool,
    limits: WidenLimits,
) -> (FedWorld<S>, IssuedKey) {
    let mut w = FedWorld::with_limits(store, limits).await;
    for (node, body) in [
        ("home", "kiwi orchard notes"),
        ("home", "kiwi harvest dates"),
        ("home", "pear orchard notes"),
        ("home", "plum harvest dates"),
        ("legal", "kiwi import rules"),
        ("legal", "kiwi labelling rules"),
        ("legal", "pear import rules"),
        ("legal", "plum labelling rules"),
        ("product", "kiwi"),
    ] {
        w.promote(node, body).await;
    }
    for node in ["home", "legal", "product"] {
        w.commit(node).await;
    }
    if orchard {
        w.create("orchard", "crew").await;
        w.promote("orchard", "kiwi grafting").await;
        w.promote("orchard", "kiwi pruning").await;
        w.commit("orchard").await;
    }
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    (w, key)
}

/// A `scope` recall of "kiwi" at `home` and its hint.
pub async fn kiwi_hint<S: WebStore + ConnectionStore + Clone>(
    w: &FedWorld<S>,
    key: &IssuedKey,
    k: usize,
) -> Option<oml_app::federation::Widen> {
    w.recall(key, "kiwi", "home", Some(Sources::Scope), "bm25", k)
        .await
        .expect("scope")
        .widen
}

/// Test 9b, rebuilt on the precomputed signal (#244): the widen hint stays
/// silent on a scope whose rate equals the candidates', ignores a
/// candidate's single stray row, and fires on a candidate twice as rich
/// per row, with the candidates holding the word and the lower bound on
/// their rows.
pub async fn the_widen_hint_fires_on_a_richer_source_and_never_on_a_stray_row<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let (mut w, key) = kiwi_world(store, false).await;
    // Equal rates and a stray row fire nothing, at k 1 and at k 10, where
    // the scope's two hits leave the answer short of k: the hint reads
    // rates alone (d8 as amended by the phase 1 eval).
    w.fresh_signal(&key, "kiwi", "home", Some(Sources::Scope))
        .await;
    for k in [1, 10] {
        assert_eq!(
            kiwi_hint(&w, &key, k).await,
            None,
            "equal rates, and one stray row twice as rich, fired the hint at k {k}"
        );
    }
    w.create("orchard", "crew").await;
    w.promote("orchard", "kiwi grafting").await;
    w.promote("orchard", "kiwi pruning").await;
    w.commit("orchard").await;
    // The signal built before orchard is past its bound once rebuilt.
    w.clock.advance(WIDEN_SIGNAL_MAX_AGE_SECS.unsigned_abs());
    w.fresh_signal(&key, "kiwi", "home", Some(Sources::Scope))
        .await;
    let fired = kiwi_hint(&w, &key, 1)
        .await
        .expect("a source twice as rich fires the hint");
    assert_eq!(
        fired.candidates, 3,
        "legal, product and orchard hold the word"
    );
    assert_eq!(fired.matches_at_least, 5);
    // The hint rides `scope` alone: never `wide` or a list.
    for sources in [Sources::Wide, Sources::List(vec!["legal".to_owned()])] {
        let other = w
            .recall(&key, "kiwi", "home", Some(sources), "bm25", 10)
            .await
            .expect("wider");
        assert!(other.widen.is_none());
    }
}

/// A `scope` recall that finds no signal for its key and scope answers
/// without the hint, asks for one, and is counted for doctor; once the
/// lead builds it off the request, the next recall reads the hint from it
/// (#244).
pub async fn a_scope_recall_without_its_signal_carries_no_hint_and_asks_for_one<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let (w, key) = kiwi_world(store, true).await;
    assert!(!w.app.widen_signals_wanted());
    assert_eq!(kiwi_hint(&w, &key, 10).await, None, "no signal, no hint");
    assert!(
        w.app.widen_signals_wanted(),
        "the recall asked for its signal"
    );
    let (before, _) = w
        .app
        .federation_settings(w.admin.as_str())
        .await
        .expect("settings");
    assert_eq!(before.widen_signal.unserved, 1);
    assert_eq!(before.widen_signal.built, 0);
    assert_eq!(w.app.refresh_widen_signals().await, 1);
    assert!(!w.app.widen_signals_wanted());
    assert!(
        kiwi_hint(&w, &key, 10).await.is_some(),
        "the built signal serves"
    );
    let (after, _) = w
        .app
        .federation_settings(w.admin.as_str())
        .await
        .expect("settings");
    assert_eq!(after.widen_signal.built, 1);
    assert_eq!(after.widen_signal.unserved, 1);
    assert_eq!(after.widen_signal.failed, 0);
    // Another scope, or other kinds, is another signal.
    let other = w
        .recall(&key, "kiwi", "legal", Some(Sources::Scope), "bm25", 10)
        .await
        .expect("scope at legal");
    assert!(other.widen.is_none());
    assert!(w.app.widen_signals_wanted());
}

/// A signal built under the key's grants before a change serves no hint,
/// so counts of a node the key no longer reads never reach an answer; the
/// signal rebuilt under the new grants decides the hint again (d6; #244).
pub async fn a_signal_built_under_other_grants_serves_no_hint<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let (w, key) = kiwi_world(store, true).await;
    w.fresh_signal(&key, "kiwi", "home", Some(Sources::Scope))
        .await;
    assert!(kiwi_hint(&w, &key, 10).await.is_some(), "orchard fires it");
    w.app
        .deny_key(
            w.admin.as_str(),
            key.key_id.into(),
            w.node("orchard").into(),
        )
        .await
        .expect("deny orchard");
    assert_eq!(
        kiwi_hint(&w, &key, 10).await,
        None,
        "a signal from before the denial served the hint"
    );
    assert!(w.app.widen_signals_wanted());
    w.app.refresh_widen_signals().await;
    // Rebuilt without orchard: legal's rate equals the scope's and
    // product's one row is stray.
    assert_eq!(kiwi_hint(&w, &key, 10).await, None);
}

/// A signal past its refresh age still serves and asks to be rebuilt; at
/// its bound it serves nothing until it is (#244).
pub async fn a_signal_at_its_age_bound_serves_no_hint<S: WebStore + ConnectionStore + Clone>(
    store: S,
) {
    let (w, key) = kiwi_world(store, true).await;
    w.fresh_signal(&key, "kiwi", "home", Some(Sources::Scope))
        .await;
    w.clock.advance(WIDEN_SIGNAL_REFRESH_SECS.unsigned_abs());
    assert!(
        kiwi_hint(&w, &key, 10).await.is_some(),
        "a signal past its refresh age serves"
    );
    assert!(w.app.widen_signals_wanted(), "and asks to be rebuilt");
    w.app.refresh_widen_signals().await;
    w.clock.advance(WIDEN_SIGNAL_MAX_AGE_SECS.unsigned_abs());
    assert_eq!(
        kiwi_hint(&w, &key, 10).await,
        None,
        "a signal at its bound served the hint"
    );
    w.app.refresh_widen_signals().await;
    assert!(kiwi_hint(&w, &key, 10).await.is_some());
}

/// A status transition drops the tenant's signals at once, as an erasure,
/// a demotion, a mode change and a policy change do: the next `scope`
/// recall carries no hint from counts taken before it, and asks for a
/// signal built after it (#244, review F4, F5).
pub async fn a_status_transition_drops_the_tenants_signals_at_once<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let (w, key) = kiwi_world(store, true).await;
    w.fresh_signal(&key, "kiwi", "home", Some(Sources::Scope))
        .await;
    assert!(kiwi_hint(&w, &key, 10).await.is_some(), "orchard fires it");
    let proposal = w
        .app
        .propose_transition(
            w.admin.as_str(),
            w.node("orchard").into(),
            WorkspaceStatus::Frozen,
        )
        .await
        .expect("propose validated");
    w.app
        .ratify_transition(
            w.reviewer.value.as_str(),
            w.node("orchard").into(),
            proposal.transition_id,
        )
        .await
        .expect("ratify validated");
    assert_eq!(
        kiwi_hint(&w, &key, 10).await,
        None,
        "a signal from before the transition served the hint"
    );
    assert!(w.app.widen_signals_wanted());
    w.app.refresh_widen_signals().await;
    assert!(
        kiwi_hint(&w, &key, 10).await.is_some(),
        "a validated orchard is still a source"
    );
}

/// A signal past the tenant's share is never read whole and never held;
/// the build counts as failed with its reason, and no recall asks for it
/// again until the mark is as old as the signal's bound (#244, review F1).
pub async fn a_signal_past_the_tenants_share_is_marked_and_not_rebuilt<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let limits = WidenLimits {
        tenant_pairs: 3,
        ..WidenLimits::default()
    };
    let (w, key) = kiwi_world_within(store, true, limits).await;
    assert_eq!(kiwi_hint(&w, &key, 10).await, None);
    assert_eq!(
        w.app.refresh_widen_signals().await,
        0,
        "nothing past the share is held"
    );
    let (settings, _) = w
        .app
        .federation_settings(w.admin.as_str())
        .await
        .expect("settings");
    assert_eq!(settings.widen_signal.failed, 1);
    assert!(
        settings
            .widen_signal
            .last_failure
            .as_deref()
            .is_some_and(|f| f.contains("share")),
        "{:?}",
        settings.widen_signal.last_failure
    );
    assert_eq!(kiwi_hint(&w, &key, 10).await, None);
    assert!(
        !w.app.widen_signals_wanted(),
        "a marked signal was asked for again within the bound"
    );
    w.clock.advance(WIDEN_SIGNAL_MAX_AGE_SECS.unsigned_abs());
    assert_eq!(kiwi_hint(&w, &key, 10).await, None);
    assert!(
        w.app.widen_signals_wanted(),
        "past the bound it is asked for again"
    );
}

/// Builds run one at a time in the order recalls asked for them, and the
/// transport's timeout stops one build, not the refresh: the stopped
/// signal alone is counted as failed and marked, and the builds behind it
/// go on (#244, review round 2, R3).
pub async fn a_stopped_build_marks_its_own_signal_and_the_builds_behind_it_go_on<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let (w, key) = kiwi_world(store, true).await;
    for scope in ["home", "legal", "product"] {
        let answer = w
            .recall(&key, "kiwi", scope, Some(Sources::Scope), "bm25", 10)
            .await
            .expect("scope");
        assert!(answer.widen.is_none());
    }
    let refresh = w.app.begin_widen_refresh().expect("no refresh runs");
    assert!(
        w.app.begin_widen_refresh().is_none(),
        "a second refresh ran beside the first"
    );
    let first = w.app.next_widen_build(&refresh).expect("home first");
    // The transport's timeout stops the first build.
    w.app.widen_build_stopped(&first);
    let mut built = 0;
    while let Some(build) = w.app.next_widen_build(&refresh) {
        if w.app.run_widen_build(&build).await {
            built += 1;
        }
    }
    drop(refresh);
    assert_eq!(built, 2, "the builds behind the stopped one went on");
    let (settings, _) = w
        .app
        .federation_settings(w.admin.as_str())
        .await
        .expect("settings");
    assert_eq!(settings.widen_signal.failed, 1);
    assert!(
        settings
            .widen_signal
            .last_failure
            .as_deref()
            .is_some_and(|f| f.contains("stopped")),
        "{:?}",
        settings.widen_signal.last_failure
    );
    // home, asked for first, was the one stopped: it is marked.
    assert_eq!(kiwi_hint(&w, &key, 10).await, None);
    assert!(
        !w.app.widen_signals_wanted(),
        "the stopped signal was asked for again within the bound"
    );
}

/// The widen signal's counts and the reference counts agree: for any
/// query, the counts taken out of a vocabulary read over a set of nodes
/// equal the reference counts read over the same nodes, kinds and expiry,
/// pruning or not, and a vocabulary past its cap is not read (#244). Whether any read pruned a word, so a store that
/// prunes can hold that the law met its pruning.
pub async fn the_signals_counts_equal_the_reference_counts<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) -> bool {
    let mut pruned_any = false;
    use oml_app::federation::CountsScope;
    let w = FedWorld::seeded(store).await;
    // One promoted row that expires, so the subtraction is exercised.
    let expiring = w
        .app
        .submit_memory(
            w.writer.value.as_str(),
            &SubmitRequest {
                origin: None,
                on_similar: Default::default(),
                valid_from: None,
                valid_until: Some("2026-10-30".to_owned()),
                anchor: None,
                idempotency_key: "fed-expiring".to_owned(),
                claim_key: Some("fed-expiring".to_owned()),
                verb: None,
                kind: MemoryKind::Memory,
                body: "an expiring invoice retry note".to_owned(),
                workspace: Some(w.node("legal").into()),
                derives_from: Vec::new(),
                severity: None,
                rule: None,
                kind_fields: None,
                format: None,
                title: None,
            },
        )
        .await
        .expect("submit an expiring row")
        .receipt
        .memory_id;
    w.app
        .post_verdict(w.reviewer.value.as_str(), expiring, Verdict::Approve, None)
        .await
        .expect("approve the expiring row");
    let nodes: Vec<Uuid> = ["home", "crew", "legal", "product", "drafts"]
        .iter()
        .map(|n| w.node(n))
        .collect();
    // 2026-11-01T00:00:00Z, past the row's valid time.
    let after_expiry = 1_793_491_200_000_000_i64;
    for kinds in [
        vec![MemoryKind::Memory, MemoryKind::DerivedFact],
        vec![MemoryKind::Memory],
    ] {
        for expired_at in [None, Some(after_expiry)] {
            for prunes in [false, true] {
                let scope = CountsScope {
                    nodes: nodes.clone(),
                    kinds: kinds.clone(),
                    expired_at,
                    prunes,
                };
                let vocabulary = w
                    .store
                    .vocabulary_counts(w.tenant, &scope, usize::MAX)
                    .await
                    .expect("the vocabulary")
                    .expect("no cap");
                // Past its cap the read stops and holds nothing (review F1).
                assert!(vocabulary.pairs() > 1);
                assert_eq!(
                    w.store
                        .vocabulary_counts(w.tenant, &scope, 1)
                        .await
                        .expect("a capped read"),
                    None,
                    "a vocabulary past its cap was read"
                );
                for query in [
                    "invoice retry policy",
                    "invoices retried",
                    "expiring note",
                    "nothing matches zzz",
                    "the",
                ] {
                    let read = w
                        .store
                        .reference_counts(w.tenant, &scope, query)
                        .await
                        .expect("the reference counts");
                    let looked_up = w
                        .store
                        .counts_from_vocabulary(&vocabulary, query, prunes)
                        .await
                        .expect("the signal's counts");
                    assert_eq!(
                        looked_up, read,
                        "{query:?} under kinds {kinds:?}, expired_at {expired_at:?}, prunes {prunes}"
                    );
                    pruned_any |= !read.pruned.is_empty();
                }
            }
        }
    }
    pruned_any
}

/// A `wide` answer marks each hit's source: `scope` for the scope's
/// workspaces, `federated` for every other (d8).
pub async fn a_wide_answer_marks_each_hits_source<S: WebStore + ConnectionStore + Clone>(store: S) {
    let w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product"], &[])
        .await;
    let wide = w
        .recall(
            &key,
            "invoice retry policy",
            "home",
            Some(Sources::Wide),
            "bm25",
            10,
        )
        .await
        .expect("wide");
    assert!(wide.hits.iter().any(|h| h.source == Some(Via::Federated)));
    for h in &wide.hits {
        let expected = if h.served.memory.workspace_id == w.node("home") {
            Via::Scope
        } else {
            Via::Federated
        };
        assert_eq!(h.source, Some(expected));
    }
}

/// Held rows are never federated: under `wide` and a list, with
/// `include_unreviewed`, the writer's own held row on a candidate is never a
/// hit, while its held row in the scope is (ADR-0072 d7).
pub async fn a_held_row_is_never_federated<S: WebStore + ConnectionStore + Clone>(store: S) {
    let w = FedWorld::seeded(store).await;
    let elsewhere = w.hold("legal", "invoice retry policy held elsewhere").await;
    let here = w.hold("home", "invoice retry policy held here").await;
    for sources in [
        Some(Sources::Wide),
        Some(Sources::List(vec!["legal".to_owned(), "home".to_owned()])),
    ] {
        for search in ["bm25", "bm25-postings"] {
            let answer = w
                .recall_held(
                    &w.writer,
                    "invoice retry policy",
                    "home",
                    sources.clone(),
                    search,
                    100,
                    true,
                )
                .await
                .expect("a recall with the writer's held rows");
            let ids: Vec<Uuid> = answer
                .hits
                .iter()
                .map(|h| h.served.memory.memory_id)
                .collect();
            assert!(
                !ids.contains(&elsewhere),
                "{search} {sources:?} served a held row of a federated source"
            );
            assert!(
                ids.contains(&here),
                "{search} {sources:?} lost the writer's held row in the scope"
            );
        }
    }
}

/// A held row's score is the same on the scan and on the postings under a
/// reference set, a word no row of the set holds scoring nothing on either
/// (ADR-0072 d7; ADR-0052 d4).
pub async fn a_held_row_scores_alike_on_the_scan_and_the_postings<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = FedWorld::seeded(store).await;
    let held = w.hold("home", "invoice zebra stripes").await;
    for sources in [
        Some(Sources::Wide),
        Some(Sources::List(vec!["home".to_owned(), "legal".to_owned()])),
    ] {
        let score = |search: &'static str| {
            let w = &w;
            let sources = sources.clone();
            async move {
                w.recall_held(
                    &w.writer,
                    "invoice zebra",
                    "home",
                    sources,
                    search,
                    100,
                    true,
                )
                .await
                .expect("a recall with the writer's held rows")
                .hits
                .iter()
                .find(|h| h.served.memory.memory_id == held)
                .map(|h| h.score)
                .expect("the held row is a hit")
            }
        };
        let (scan, postings) = (score("bm25").await, score("bm25-postings").await);
        assert!(
            (scan - postings).abs() <= 1e-4 * scan.abs().max(1.0),
            "{sources:?}: the scan scored the held row {scan}, the postings {postings}"
        );
    }
}

/// The policies are a person's or an admin's act: an agent's or a
/// curator's key never sets `accept_federated`, no key but an admin sets the
/// tenant's policy, each change is journalled with what it replaced, a
/// change that changes nothing journals nothing, and `max_sources` past 64
/// is refused at its field (ADR-0072 d5).
pub async fn the_policies_are_never_an_agents_act<S: WebStore + ConnectionStore + Clone>(store: S) {
    let w = FedWorld::seeded(store).await;
    let root = w.node("universe");
    let reviewer = |used_by: UsedBy, profile: Option<KeyProfile>| {
        let w = &w;
        async move {
            w.app
                .issue_key(
                    w.admin.as_str(),
                    &IssueKeyRequest {
                        profile,
                        role: Role::Reviewer,
                        name: fresh("fed-reviewer"),
                        principal: format!("fed-{}", NAMES.fetch_add(1, Ordering::Relaxed)),
                        used_by: Some(used_by),
                        default_workspace: None,
                        crew: None,
                        grants: vec![
                            grant(root, Role::Reviewer, Vec::new()),
                            grant(root, Role::Reader, Vec::new()),
                        ],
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
                .expect("issue a reviewer")
        }
    };
    for (key, what) in [
        (
            reviewer(UsedBy::Agent, None).await,
            "an agent's reviewer key",
        ),
        (
            reviewer(UsedBy::Agent, Some(KeyProfile::Curator)).await,
            "a curator key",
        ),
        (w.writer.clone(), "a writer key"),
        (w.reader.clone(), "a reader key"),
    ] {
        let refused = w
            .app
            .set_workspace_federation(key.value.as_str(), Reference::Id(w.node("legal")), false)
            .await
            .expect_err(what);
        assert!(
            matches!(refused, AppError::FederationHumanOnly { .. }),
            "{what}: {refused:?}"
        );
        let refused = w
            .app
            .set_federation_policy(
                key.value.as_str(),
                FederationPolicyChange {
                    enabled: Some(false),
                    ..FederationPolicyChange::default()
                },
            )
            .await
            .expect_err(what);
        assert!(
            matches!(refused, AppError::VerbCeiling { .. }),
            "{what}: {refused:?}"
        );
    }
    // A person's reviewer key and an admin may; each change is journalled
    // with what it replaced, and a repeat journals nothing.
    let events = |kind: &'static str| {
        let w = &w;
        async move {
            w.store
                .events_range(w.tenant, 0, 100_000)
                .await
                .expect("the chain")
                .into_iter()
                .filter(|e| e.envelope.event_type == kind)
                .map(|e| e.envelope.payload)
                .collect::<Vec<_>>()
        }
    };
    let before = events("workspace.federation_set").await.len();
    for (key, accept) in [(w.reviewer.value.as_str(), false), (w.admin.as_str(), true)] {
        for _ in 0..2 {
            w.app
                .set_workspace_federation(key, Reference::Id(w.node("legal")), accept)
                .await
                .expect("a person's key or an admin sets it");
        }
    }
    let set = events("workspace.federation_set").await;
    assert_eq!(set.len(), before + 2, "a repeat journalled: {set:?}");
    assert_eq!(set[before]["from"], true);
    assert_eq!(set[before]["value"], false);
    assert_eq!(set[before + 1]["from"], false);
    assert_eq!(set[before + 1]["field"], "accept_federated");
    let before = events("federation.policy_set").await.len();
    for _ in 0..2 {
        w.max_sources(5).await;
    }
    let set = events("federation.policy_set").await;
    assert_eq!(set.len(), before + 1, "a repeat journalled: {set:?}");
    assert_eq!(set[before]["from"]["max_sources"], 8);
    assert_eq!(set[before]["policy"]["max_sources"], 5);
    let over = w
        .app
        .set_federation_policy(
            w.admin.as_str(),
            FederationPolicyChange {
                max_sources: Some(65),
                ..FederationPolicyChange::default()
            },
        )
        .await
        .expect_err("max_sources past 64");
    assert!(
        matches!(
            over,
            AppError::SourcesInvalid {
                field: "/max_sources",
                ..
            }
        ),
        "{over:?}"
    );
}

/// The candidate-count report counts |C| with no scope set aside: the
/// trusted workspaces the key reads that accept federated reads, never a
/// `development` or a declining one (ADR-0072, "Who gains"; #205).
pub async fn the_candidate_count_is_the_trusted_sources_a_key_reads<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    let w = FedWorld::seeded(store).await;
    let key = w
        .key(Role::Reader, &["crew", "legal", "product", "drafts"], &[])
        .await;
    let count = |key: Uuid| {
        let w = &w;
        async move {
            w.app
                .federation_candidate_count(w.tenant, key)
                .await
                .expect("a count")
        }
    };
    // crew, home, legal and product; drafts is development.
    assert_eq!(count(key.key_id).await, Some(4));
    w.app
        .set_workspace_federation(
            w.reviewer.value.as_str(),
            Reference::Id(w.node("product")),
            false,
        )
        .await
        .expect("decline");
    assert_eq!(count(key.key_id).await, Some(3));
    assert_eq!(count(Uuid::nil()).await, None);
}

/// A world of `n` protected workspaces under `fleet`, one memory each, and a
/// key reading them all: d12's budget at 1,000 candidates is measured over
/// it (ADR-0072 d12).
pub async fn fleet_world<S: WebStore + ConnectionStore + Clone>(
    store: S,
    n: usize,
) -> (FedWorld<S>, IssuedKey) {
    let mut w = FedWorld::new(store).await;
    w.create("fleet", "universe").await;
    for i in 0..n {
        let node: &'static str = Box::leak(format!("fleet-{i}").into_boxed_str());
        w.create(node, "fleet").await;
        w.promote(
            node,
            &format!("fleet note {i} on invoice retry policy {}", i % 17),
        )
        .await;
        w.commit(node).await;
    }
    let key = w.key(Role::Reader, &["fleet"], &[]).await;
    (w, key)
}

/// One mode's wall times at `fleet-0`, after a warm-up.
pub async fn fleet_sample<S: WebStore + ConnectionStore + Clone>(
    w: &FedWorld<S>,
    key: &IssuedKey,
    sources: Option<Sources>,
    runs: usize,
) -> Vec<f64> {
    let mut out = Vec::with_capacity(runs);
    for i in 0..=runs {
        let started = Instant::now();
        w.recall(
            key,
            QUERIES[i % QUERIES.len()],
            "fleet-0",
            sources.clone(),
            "bm25-postings",
            10,
        )
        .await
        .expect("a recall");
        if i > 0 {
            out.push(started.elapsed().as_secs_f64());
        }
    }
    out
}

/// The p-quantile of `v`, for a measurement's report.
#[must_use]
pub fn quantile_of(v: Vec<f64>, q: f64) -> f64 {
    quantile(v, q)
}

/// A `latest` key reads the member a release published, not a newer
/// promoted tip of the same claim: in its own scope, by recall and by the
/// listing, while a `tip` key reads the newer tip, and a federated read
/// serves the member to either (ADR-0085 d5, d6, O3; B1 of 2026-11-30).
pub async fn a_latest_key_reads_the_published_member_not_the_newer_tip<
    S: WebStore + ConnectionStore + Clone,
>(
    store: S,
) {
    use oml_app::types::{ListRequest, SupersedeRequest};
    let w = FedWorld::new(store).await;
    let member = w
        .promote("legal", "the invoice retry policy is three attempts")
        .await;
    w.commit("legal").await;
    w.release("legal").await;
    let newer = w
        .app
        .supersede(
            w.writer.value.as_str(),
            &SupersedeRequest {
                idempotency_key: "fed-newer-tip".to_owned(),
                on_similar: Default::default(),
                target_id: member,
                body: "the invoice retry policy is five attempts".to_owned(),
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
        .expect("a newer version")
        .receipt
        .memory_id;
    w.app
        .post_verdict(w.reviewer.value.as_str(), newer, Verdict::Approve, None)
        .await
        .expect("approve the newer version");
    let latest = w
        .key_at(Role::Reader, &["legal"], &[], UsedBy::Agent, None)
        .await;
    let tip = w.key(Role::Reader, &["legal"], &[]).await;
    let hits = |r: &RecallResult| -> Vec<Uuid> {
        r.hits.iter().map(|h| h.served.memory.memory_id).collect()
    };
    for search in ["bm25", "bm25-postings"] {
        let read = w
            .recall(
                &latest,
                "invoice retry policy attempts",
                "legal",
                None,
                search,
                10,
            )
            .await
            .expect("a latest key's recall");
        assert_eq!(
            hits(&read),
            vec![member],
            "{search}: a latest key read the published member alone"
        );
        let read = w
            .recall(
                &tip,
                "invoice retry policy attempts",
                "legal",
                None,
                search,
                10,
            )
            .await
            .expect("a tip key's recall");
        assert_eq!(hits(&read), vec![newer], "{search}: a tip key read the tip");
    }
    // `notes` false drops the document `doc/releases/<label>` the publish
    // writes, a tip only the tip key lists (ADR-0085 O6, N6); the latest
    // key's listing is asserted whole, since the notes are never a member
    // of the release they describe (O6; review finding read-4).
    let listed = |key: &IssuedKey, notes: bool| {
        let w = &w;
        let key = key.value.clone();
        async move {
            w.app
                .list_memories(
                    key.as_str(),
                    &ListRequest {
                        own: false,
                        workspace: Some(w.node("legal").into()),
                        states: Vec::new(),
                        kinds: Vec::new(),
                        prefix: None,
                        counts: false,
                        claim_key: None,
                        since: None,
                        until: None,
                        limit: 50,
                        cursor: None,
                        anchor: AnchorFilter::default(),
                        author: None,
                        as_of: None,
                        bodies: true,
                    },
                )
                .await
                .expect("a listing")
                .items
                .iter()
                .filter(|i| notes || !i.memory.claim_key.starts_with("doc/releases/"))
                .map(|i| i.memory.memory_id)
                .collect::<Vec<Uuid>>()
        }
    };
    assert_eq!(
        listed(&latest, true).await,
        vec![member],
        "the latest key's listing, unfiltered"
    );
    assert_eq!(
        listed(&tip, false).await,
        vec![newer],
        "the tip key's listing"
    );
    // From another scope, legal federates at its release for both keys.
    let wide_latest = w
        .key_at(Role::Reader, &["crew", "legal"], &[], UsedBy::Agent, None)
        .await;
    for key in [&w.reader, &wide_latest] {
        let read = w
            .recall(
                key,
                "invoice retry policy attempts",
                "crew",
                Some(Sources::List(vec!["legal".to_owned()])),
                "bm25",
                10,
            )
            .await
            .expect("a federated recall");
        assert_eq!(
            hits(&read),
            vec![member],
            "a federated read serves the member"
        );
    }
}

/// Every phase 1 law over fresh stores from `make`, but test 7, which needs
/// the store's own bulk path.
pub async fn run_federation_suite<S, F, Fut>(make: F, searches: &[&str])
where
    S: WebStore + ConnectionStore + Clone,
    F: Fn() -> Fut,
    Fut: core::future::Future<Output = S>,
{
    Box::pin(an_unreadable_workspace_changes_no_byte_of_any_answer(
        make().await,
    ))
    .await;
    Box::pin(a_readable_workspace_that_is_no_source_changes_no_byte(
        make().await,
    ))
    .await;
    Box::pin(a_scope_reader_never_meets_an_unreadable_workspace(
        make().await,
    ))
    .await;
    Box::pin(a_list_is_answered_whole_or_refused_in_d5s_order(
        make().await,
    ))
    .await;
    Box::pin(a_revoked_source_is_absent_from_the_next_recall(
        make().await,
    ))
    .await;
    for search in searches {
        Box::pin(a_hits_score_never_depends_on_which_sources_were_selected(
            make().await,
            search,
        ))
        .await;
    }
    Box::pin(with_federation_off_scope_is_todays_answer_and_wider_is_refused(make().await)).await;
    Box::pin(a_lists_answer_depends_on_the_listed_workspaces_alone(
        make().await,
    ))
    .await;
    Box::pin(a_wide_answer_marks_each_hits_source(make().await)).await;
    Box::pin(a_held_row_is_never_federated(make().await)).await;
    Box::pin(a_held_row_scores_alike_on_the_scan_and_the_postings(
        make().await,
    ))
    .await;
    Box::pin(the_policies_are_never_an_agents_act(make().await)).await;
    Box::pin(the_candidate_count_is_the_trusted_sources_a_key_reads(
        make().await,
    ))
    .await;
    Box::pin(a_latest_key_reads_the_published_member_not_the_newer_tip(
        make().await,
    ))
    .await;
}

/// The widen hint's laws on its precomputed signal (ADR-0072 d8, d12, as
/// built by #244) over fresh stores from `make`.
pub async fn run_widen_suite<S, F, Fut>(make: F)
where
    S: WebStore + ConnectionStore + Clone,
    F: Fn() -> Fut,
    Fut: core::future::Future<Output = S>,
{
    let _ = the_signals_counts_equal_the_reference_counts(make().await).await;
    the_widen_hint_fires_on_a_richer_source_and_never_on_a_stray_row(make().await).await;
    a_scope_recall_without_its_signal_carries_no_hint_and_asks_for_one(make().await).await;
    a_signal_built_under_other_grants_serves_no_hint(make().await).await;
    a_signal_at_its_age_bound_serves_no_hint(make().await).await;
    a_status_transition_drops_the_tenants_signals_at_once(make().await).await;
    a_signal_past_the_tenants_share_is_marked_and_not_rebuilt(make().await).await;
    a_stopped_build_marks_its_own_signal_and_the_builds_behind_it_go_on(make().await).await;
}
