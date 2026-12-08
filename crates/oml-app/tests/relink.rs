//! A disabled person's keys pass to a successor (ADR-0097, amendment of
//! 2026-12-05, S1 to S11; ADR-0085 R8; #603): one `relink_keys` act, consent
//! to the acting admin person and widening to anyone else, re-links the
//! person's linked keys, paused until rotated, and re-points the issuer
//! person of the agent and service keys they issued.

mod counted;

use oml_app::App;
use oml_app::app::{Caller, Capacity};
use oml_app::domain::access::Covers;
use oml_app::domain::admin_act::{AdminActClass, AdminActState};
use oml_app::domain::name::{Name, NamedKind, Reference};
use oml_app::domain::web::Email;
use oml_app::domain::{EventDraft, Role, SignedEnvelope, UsedBy, event_types, next_envelope, sign};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::ports::{CommitRequest, JournalStore as _, MetadataFold, OutboxRow, WebStore as _};
use oml_app::types::{
    AdminActRefusal, AppError, Bearer, BootstrapRequest, BootstrapResult, GrantRequest,
    IssueKeyRequest, IssuedKey, KeyRecord, RelinkChange, RelinkRefusal, SuspensionCause, Verdict,
    WebEmailRequest,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

const TEST_SEED: [u8; 32] = [
    0x09, 0x87, 0x45, 0x94, 0xaf, 0xc9, 0x3c, 0x44, 0xaf, 0x9c, 0x48, 0x6d, 0x6d, 0xd4, 0x8b, 0x68,
    0x51, 0x4b, 0x57, 0x36, 0xa7, 0xd6, 0x4c, 0xac, 0x72, 0xd9, 0x07, 0x2f, 0x98, 0xa6, 0x37, 0x1c,
];

const DAY: u64 = 86_400;

type TestApp = App<MemStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

struct Rig {
    app: TestApp,
    store: MemStore,
    clock: FixedClock,
    boot: BootstrapResult,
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
        "relink-key-{}",
        ISSUED.fetch_add(1, Ordering::Relaxed)
    ))
}

fn grant_on(node: &str, role: Role) -> GrantRequest {
    GrantRequest {
        node: by_name(node),
        role,
        deny: Vec::new(),
        covers: Covers::Subtree,
        create: false,
    }
}

fn agent_req() -> IssueKeyRequest {
    IssueKeyRequest {
        profile: None,
        role: Role::Contributor,
        name: fresh_key_name(),
        principal: "ana".to_owned(),
        used_by: Some(UsedBy::Agent),
        default_workspace: None,
        crew: None,
        grants: vec![
            grant_on("crew", Role::Reader),
            grant_on("crew", Role::Submitter),
        ],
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

fn person_reviewer_req(principal: &str) -> IssueKeyRequest {
    IssueKeyRequest {
        role: Role::Reviewer,
        principal: principal.to_owned(),
        used_by: Some(UsedBy::Person),
        grants: vec![
            grant_on("crew", Role::Reviewer),
            grant_on("crew", Role::Reader),
        ],
        requests_per_minute: Some(60),
        ..agent_req()
    }
}

fn entry_req(user: &str, admin: bool) -> WebEmailRequest {
    WebEmailRequest {
        email: Email::parse(&format!("{user}@example.com")).expect("an email"),
        user: name(user),
        admin,
    }
}

async fn rig() -> Rig {
    let store = MemStore::new();
    let clock = FixedClock::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("acme"),
            admin_key_name: name("root-admin"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    app.create_workspace(
        boot.admin_key.value.as_str(),
        &name("crew"),
        Some(by_name("universe")),
        None,
    )
    .await
    .expect("crew");
    Rig {
        app,
        store,
        clock,
        boot,
    }
}

impl Rig {
    fn admin(&self) -> &str {
        self.boot.admin_key.value.as_str()
    }

    fn tenant(&self) -> Uuid {
        self.boot.tenant_id
    }

    async fn journal(&self) -> Vec<SignedEnvelope> {
        self.store
            .events_range(self.tenant(), 1, 100_000)
            .await
            .expect("journal")
    }

    async fn key(&self, key_id: Uuid) -> KeyRecord {
        self.store
            .key(self.tenant(), key_id)
            .await
            .expect("a read")
            .expect("the key")
    }

    /// An admin entry for `user`: at once while the tenant is `sole_admin`,
    /// else pending and confirmed by an admin person whose flag is seven
    /// days older than the act (ADR-0097 d5, d11).
    async fn admin_person(&self, user: &str) {
        let req = entry_req(user, true);
        let entry = match self.app.allow_web_email(self.admin(), &req).await {
            Ok((entry, _)) => entry,
            Err(AppError::AdminActReasonRequired) => {
                self.clock.advance(8 * DAY);
                self.app
                    .allow_web_email_with_reason(self.admin(), &req, true, Some("a test admin"))
                    .await
                    .expect("a pending admin entry");
                let act = self.last_act("allow_admin").await;
                let confirmer = self
                    .store
                    .admin_standing(self.tenant())
                    .await
                    .expect("standing")
                    .persons
                    .into_iter()
                    .find(|p| p.user.as_str() != user && !p.disabled)
                    .expect("an admin person")
                    .user;
                let session = self.session(confirmer.as_str(), Capacity::Admin).await;
                self.app
                    .confirm_admin_act(Bearer::Session(&session), act.act_id, Some("confirmed"))
                    .await
                    .expect("the flag is confirmed");
                self.store
                    .web_entry_by_email(&req.email.digest())
                    .await
                    .expect("a read")
                    .expect("the entry")
            }
            Err(e) => panic!("the admin entry: {e:?}"),
        };
        self.app
            .web_ensure_keys(&entry)
            .await
            .expect("session keys");
    }

    /// A person's entry with no admin flag, and its session keys.
    async fn person(&self, user: &str) {
        counted::entry_of(&self.app, self.admin(), user, false).await;
    }

    /// The session key of `capacity` for `user`, from a session opened now.
    async fn session(&self, user: &str, capacity: Capacity) -> Caller {
        let entry = self
            .store
            .web_entry_by_email(&entry_req(user, false).email.digest())
            .await
            .expect("a read")
            .expect("the entry");
        counted::session_of(&self.app, &entry, capacity).await
    }

    async fn last_act(&self, act: &str) -> oml_app::types::AdminActRecord {
        self.store
            .admin_acts(self.tenant(), None)
            .await
            .expect("acts")
            .into_iter()
            .rev()
            .find(|a| a.act.as_str() == act)
            .expect("the act")
    }

    /// A reviewer key `user` uses, linked to `user` by `linker`'s admin
    /// session and accepted from `user`'s own session. Issued by the
    /// bootstrap key, which takes effect at once while `sole_admin`.
    async fn linked_key(&self, user: &str, linker: &str) -> IssuedKey {
        let key = self
            .app
            .issue_key_with_reason(self.admin(), &person_reviewer_req(user), Some("a key"))
            .await
            .expect("a person's key");
        let by = self.session(linker, Capacity::Admin).await;
        self.app
            .link_key_to_person(
                Bearer::Session(&by),
                key.key_id.into(),
                &name(user),
                Some("the person holds this key"),
            )
            .await
            .expect("linked");
        let web = self.session(user, Capacity::Web).await;
        self.app
            .accept_key_link(Bearer::Session(&web), key.key_id.into())
            .await
            .expect("accepted");
        key
    }

    async fn disable(
        &self,
        actor: &str,
        user: &str,
        successor: Option<&str>,
    ) -> Result<oml_app::app::UserDisabled, AppError> {
        let session = self.session(actor, Capacity::Admin).await;
        self.app
            .disable_web_user_relinking(
                &session,
                &name(user),
                successor.map(name).as_ref(),
                Some("left the team"),
            )
            .await
    }

    async fn notices_of(&self, user: &str) -> Vec<oml_app::types::NoticeRecord> {
        let web = self.session(user, Capacity::Web).await;
        self.app
            .notices(Bearer::Session(&web), false)
            .await
            .expect("notices")
    }
}

/// A `sole_admin` tenant: alice the admin person, rhea a person with a
/// linked reviewer key, sam a person with none.
async fn sole() -> (Rig, IssuedKey) {
    let r = rig().await;
    r.admin_person("alice").await;
    r.person("rhea").await;
    r.person("sam").await;
    let key = r.linked_key("rhea", "alice").await;
    (r, key)
}

/// [`sole`], then bob a second admin person, both flags eight days old.
async fn two() -> (Rig, IssuedKey) {
    let (r, key) = sole().await;
    r.admin_person("bob").await;
    r.clock.advance(8 * DAY);
    (r, key)
}

fn types_after(events: &[SignedEnvelope], before: usize) -> Vec<String> {
    events[before..]
        .iter()
        .map(|e| e.envelope.event_type.clone())
        .collect()
}

fn root_of(store_key: &KeyRecord) -> Option<Uuid> {
    store_key.linked_user
}

async fn root(r: &Rig, user: &str) -> Uuid {
    r.store
        .resolve_name(r.tenant(), NamedKind::Workspace, &name(user))
        .await
        .expect("a read")
        .expect("a root")
}

// -- S2, S3, S4: the act, consent to the acting admin -----------------------------

/// The disable's commit carries the re-link: after `web.user_disabled`, the
/// `relink_keys` act, the linked key's `key.relinked` and `key.suspended
/// {cause: relink}`, and the successor's notice, all one commit, and the key
/// is linked to the acting admin person from then on.
#[tokio::test]
async fn a_disable_relinks_each_linked_key_to_the_acting_admin_in_its_own_commit() {
    let (r, key) = sole().await;
    let before = r.journal().await.len();
    let disabled = r.disable("alice", "rhea", None).await.expect("disabled");
    let relink = disabled.relink.expect("a re-link");
    assert_eq!(relink.successor, name("alice"));
    assert_eq!((relink.linked, relink.issued), (1, 0));
    let events = r.journal().await;
    let types = types_after(&events, before);
    let at = |t: &str| types.iter().position(|x| x == t).expect(t);
    assert_eq!(types[0], event_types::ADMIN_ACT, "the disable's act leads");
    assert!(at(event_types::WEB_USER_DISABLED) < at(event_types::KEY_RELINKED));
    let relink_act = &events[before
        + types
            .iter()
            .enumerate()
            .position(|(i, t)| t == event_types::ADMIN_ACT && i > 0)
            .expect("the relink act")]
    .envelope;
    assert_eq!(relink_act.payload["act"], "relink_keys");
    assert_eq!(
        relink_act.payload["target"]["linked"],
        json!([key.key_id.to_string()])
    );
    let one_commit: Vec<u64> = events[before..]
        .iter()
        .take(at(event_types::NOTICE_WRITTEN) + 1)
        .map(|e| e.envelope.seq)
        .collect();
    assert!(
        one_commit.windows(2).all(|w| w[1] == w[0] + 1),
        "consecutive in one chain"
    );
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "alice").await));
    let relinked = record.relinked.expect("the re-link in force");
    assert_eq!(relinked.from, name("rhea"));
    assert_eq!(relinked.act_id, relink.act_id);
}

/// To the acting admin person the act is consent and takes effect at once.
#[tokio::test]
async fn a_relink_to_the_acting_admin_takes_effect_at_once_as_consent() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.class(), AdminActClass::Consent);
    assert_eq!(act.state, AdminActState::Effective);
    assert!(!act.sole_admin);
}

/// The link route keeps its `self_link` refusal: only `relink_keys` to its
/// own actor passes (S4).
#[tokio::test]
async fn a_link_through_the_link_route_still_refuses_a_self_link() {
    let (r, _) = sole().await;
    let key = r
        .app
        .issue_key_with_reason(r.admin(), &person_reviewer_req("al"), Some("a key"))
        .await
        .expect("a key");
    let alice = r.session("alice", Capacity::Admin).await;
    let err = r
        .app
        .link_key_to_person(
            Bearer::Session(&alice),
            key.key_id.into(),
            &name("alice"),
            Some("mine"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::KeyLinkRefused {
                reason: "self_link"
            }
        ),
        "{err:?}"
    );
}

// -- S4: widening to another person ------------------------------------------

/// To another person the act is widening: it waits on a second admin person
/// and on the successor's acceptance, in either order, and takes effect at
/// the later.
#[tokio::test]
async fn a_relink_to_another_person_waits_on_a_second_admin_and_the_successors_acceptance() {
    let (r, key) = two().await;
    let disabled = r
        .disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let relink = disabled.relink.expect("a re-link");
    assert_eq!(relink.state, AdminActState::PendingConfirmation);
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.class(), AdminActClass::Widening);
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
    let sam = r.session("sam", Capacity::Web).await;
    let kept = r
        .app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .expect("sam accepts");
    assert_eq!(kept.state, AdminActState::PendingConfirmation);
    assert_eq!(kept.effect["confirmations"]["successor"], "sam");
    assert!(kept.effect["confirmations"]["successor_evidence"].is_object());
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await),
        "nothing moves on the acceptance alone"
    );
    let bob = r.session("bob", Capacity::Admin).await;
    let done = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("sam takes them"))
        .await
        .expect("bob confirms");
    assert_eq!(done.state, AdminActState::Confirmed);
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "sam").await));
    assert_eq!(
        record.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink)
    );
}

/// A bearer key never accepts a re-link: `session_only`, nothing journalled.
#[tokio::test]
async fn a_relink_acceptance_from_a_bearer_key_is_refused() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    let before = r.journal().await.len();
    let err = r
        .app
        .accept_relink(r.admin(), act.act_id)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::SessionOnly)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before);
}

/// The actor's own session accepts nothing for the successor:
/// `not_successor`.
#[tokio::test]
async fn the_actor_cannot_accept_for_the_successor() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    for who in ["alice", "bob"] {
        let web = r.session(who, Capacity::Web).await;
        let err = r
            .app
            .accept_relink(Bearer::Session(&web), act.act_id)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::Relink(RelinkRefusal::NotSuccessor)),
            "{who}: {err:?}"
        );
    }
}

/// Under `sole_admin` the admin step is taken and marked, and the named
/// successor's acceptance is still asked (d7 holds).
#[tokio::test]
async fn a_relink_under_sole_admin_still_waits_on_the_named_successors_acceptance() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.state, AdminActState::PendingConfirmation);
    assert!(act.sole_admin, "marked");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
    let sam = r.session("sam", Capacity::Web).await;
    let done = r
        .app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .expect("sam accepts");
    assert_eq!(done.state, AdminActState::Confirmed);
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "sam").await)
    );
}

/// A declined re-link is final, and the key stays linked to the disabled
/// person: it reads as `latest` and reviews nothing (N14, N19).
#[tokio::test]
async fn a_declined_relink_leaves_the_keys_refused_as_n14_and_n19_say() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    let declined = r
        .app
        .decline_admin_act(Bearer::Session(&sam), act.act_id, Some("not mine"))
        .await
        .expect("sam declines");
    assert_eq!(declined.state, AdminActState::Declined);
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "rhea").await));
    assert!(record.linked_person_disabled, "N14: reads as latest");
    let err = r
        .app
        .post_verdict(key.value.as_str(), Uuid::nil(), Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::PersonDisabled { .. }),
        "N19: {err:?}"
    );
    let bob = r.session("bob", Capacity::Admin).await;
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("late"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::AdminAct(AdminActRefusal::NotPending)),
        "final: {err:?}"
    );
}

/// Seals one event on the tenant's head and commits it with `fold`: a state
/// no use case of this build reaches, built beneath them through the store.
async fn seal_onto(r: &Rig, event_type: &str, payload: Value, fold: MetadataFold) -> u64 {
    seal_onto_store(r.store.clone(), r.tenant(), event_type, payload, fold).await
}

/// [`seal_onto`] on a store handle it owns, so a racing commit can run it.
async fn seal_onto_store(
    store: MemStore,
    tenant: Uuid,
    event_type: &str,
    payload: Value,
    fold: MetadataFold,
) -> u64 {
    static FIXTURE: AtomicU64 = AtomicU64::new(0);
    let events = store
        .events_range(tenant, 1, 100_000)
        .await
        .expect("journal");
    let last = events.last().expect("a chain");
    let draft = EventDraft {
        tenant_id: tenant,
        event_id: Uuid::from_u128(
            0x5E11_0000 + u128::from(FIXTURE.fetch_add(1, Ordering::Relaxed)),
        ),
        event_type: event_type.to_owned(),
        principal: "fixture".to_owned(),
        api_key_id: None,
        at: last.envelope.at.clone(),
        payload,
    };
    let envelope = next_envelope(Some(last), draft).expect("a lawful draft");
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

/// The confirmation reads the person's state again after the chain head:
/// a person enabled since the act refuses it `changed_since`,
/// `target_enabled`.
#[tokio::test]
async fn a_relink_confirmation_refuses_changed_since_after_the_person_is_enabled() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    seal_onto(
        &r,
        event_types::WEB_USER_ENABLED,
        json!({ "user": "rhea" }),
        MetadataFold::UserEnabled { user: name("rhea") },
    )
    .await;
    let bob = r.session("bob", Capacity::Admin).await;
    let before = r.journal().await.len();
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("go"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::TargetEnabled))
        ),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before, "nothing journalled");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
}

/// A successor disabled since the act takes nothing: the step that would
/// complete the act is refused `changed_since`, `successor_disabled`, and
/// the successor's own acceptance finds no session to give it from.
#[tokio::test]
async fn a_relink_acceptance_refuses_changed_since_after_the_successor_is_disabled() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .expect("sam accepts");
    r.disable("bob", "sam", None).await.expect("sam disabled");
    let bob = r.session("bob", Capacity::Admin).await;
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("go"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::SuccessorDisabled))
        ),
        "{err:?}"
    );
    let err = r
        .app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .unwrap_err();
    assert!(!matches!(err, AppError::NotFound), "{err:?}");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
}

/// Three admin persons, carol's admin flag the oldest; carol's own linked
/// reviewer key, and an agent key carol's admin session issued, both issued
/// while she was the one admin person.
struct Three {
    r: Rig,
    carols: IssuedKey,
    carols_second: IssuedKey,
    agent: IssuedKey,
}

async fn three() -> Three {
    let r = rig().await;
    r.admin_person("carol").await;
    r.person("rhea").await;
    r.person("sam").await;
    r.linked_key("rhea", "carol").await;
    let carols = r
        .app
        .issue_key_with_reason(r.admin(), &person_reviewer_req("carol"), Some("a key"))
        .await
        .expect("carol's key");
    let carols_second = r
        .app
        .issue_key_with_reason(r.admin(), &person_reviewer_req("carol"), Some("a key"))
        .await
        .expect("carol's second key");
    // An agent key at `tip` on `crew`, its default, which R4 reads against
    // its issuer person.
    let session = r.session("carol", Capacity::Admin).await;
    let mut req = agent_req();
    req.binding = Some(oml_app::domain::binding::Binding::Tip);
    req.default_workspace = Some(by_name("crew"));
    req.role = Role::Reader;
    req.grants = vec![grant_on("crew", Role::Reader)];
    let agent = r
        .app
        .issue_key_with_reason(Bearer::Session(&session), &req, Some("an agent at tip"))
        .await
        .expect("an agent key");
    r.admin_person("alice").await;
    r.admin_person("bob").await;
    let alice = r.session("alice", Capacity::Admin).await;
    let web = r.session("carol", Capacity::Web).await;
    for key in [&carols, &carols_second] {
        r.app
            .link_key_to_person(
                Bearer::Session(&alice),
                key.key_id.into(),
                &name("carol"),
                Some("carol holds this key"),
            )
            .await
            .expect("linked");
        r.app
            .accept_key_link(Bearer::Session(&web), key.key_id.into())
            .await
            .expect("accepted");
    }
    r.clock.advance(8 * DAY);
    Three {
        r,
        carols,
        carols_second,
        agent,
    }
}

/// Enabling the person, by a contest of the disable of an admin person,
/// declines a pending re-link of them in the enable's commit.
#[tokio::test]
async fn enabling_the_person_declines_a_pending_relink() {
    let Three { r, .. } = three().await;
    r.disable("alice", "carol", Some("sam"))
        .await
        .expect("carol disabled");
    let relink = r.last_act("relink_keys").await;
    assert_eq!(relink.state, AdminActState::PendingConfirmation);
    let disable = r.last_act("disable_admin").await;
    r.app
        .contest_admin_act_as(r.tenant(), &name("carol"), disable.act_id)
        .await
        .expect("carol contests");
    let relink = r.last_act("relink_keys").await;
    assert_eq!(relink.state, AdminActState::Declined);
}

// -- S5: the pause and the rotation ------------------------------------------

/// A re-linked key authenticates nothing until rotated.
#[tokio::test]
async fn a_linked_key_pauses_until_rotated() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let err = r.app.whoami(key.value.as_str()).await.unwrap_err();
    assert!(matches!(err, AppError::KeySuspended), "{err:?}");
}

/// The successor's rotation under `sole_admin` takes effect at once and its
/// effect commit lifts the pause, `key.suspension_lifted {cause: relink}`.
#[tokio::test]
async fn the_rotation_of_a_paused_key_lifts_the_pause_with_suspension_lifted_cause_relink() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let before = r.journal().await.len();
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine now"),
        )
        .await
        .expect("rotated");
    let events = r.journal().await;
    let types = types_after(&events, before);
    let lifted = types
        .iter()
        .position(|t| t == event_types::KEY_SUSPENSION_LIFTED)
        .expect("the lift");
    assert!(types.iter().position(|t| t == event_types::KEY_ROTATED) < Some(lifted));
    assert_eq!(events[before + lifted].envelope.payload["cause"], "relink");
    r.app
        .whoami(rotated.value.as_str())
        .await
        .expect("the new value authenticates");
    let err = r.app.whoami(key.value.as_str()).await.unwrap_err();
    assert!(
        !matches!(err, AppError::KeySuspended),
        "the old value: {err:?}"
    );
}

/// Outside `sole_admin` the successor's rotation waits on a second admin
/// person other than the successor, and the pause lifts at its confirmation.
#[tokio::test]
async fn the_rotation_of_a_paused_key_waits_on_an_admin_person_other_than_the_successor() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine now"),
        )
        .await
        .expect("asked");
    let (act_id, state) = rotated.admin_act.expect("an act");
    assert_eq!(state, AdminActState::PendingConfirmation);
    assert!(r.key(key.key_id).await.suspended.is_some(), "still paused");
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&alice), act_id, Some("me"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::AdminAct(AdminActRefusal::OwnAct)),
        "{err:?}"
    );
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), act_id, Some("ok"))
        .await
        .expect("bob confirms");
    assert!(r.key(key.key_id).await.suspended.is_none(), "lifted");
    r.app
        .whoami(rotated.value.as_str())
        .await
        .expect("the new value authenticates");
}

/// A successor who is not an admin person rotates a paused reviewer key
/// from their own session, as the personal Keys page posts it; it waits on
/// one admin person who counts.
#[tokio::test]
async fn a_non_admin_successor_rotates_a_paused_reviewer_key_from_the_keys_page() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .expect("sam accepts");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("sam"))
        .await
        .expect("bob confirms");
    let rotated = r
        .app
        .rotate_key_with_reason(Bearer::Session(&sam), key.key_id.into(), None, Some("mine"))
        .await
        .expect("sam asks");
    let (act_id, state) = rotated.admin_act.expect("an act");
    assert_eq!(state, AdminActState::PendingConfirmation);
    let rotation = r.last_act("rotate_held_key").await;
    assert_eq!(rotation.actor_person, Some(name("sam")));
    r.app
        .confirm_admin_act(Bearer::Session(&bob), act_id, Some("ok"))
        .await
        .expect("an admin person confirms");
    assert!(r.key(key.key_id).await.suspended.is_none());
}

/// Declining a rotation that took effect under `sole_admin` sets the
/// previous hash back and pauses the key again, `cause: relink`.
#[tokio::test]
async fn a_decline_of_a_sole_admin_rotation_pauses_the_key_again() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("rotated");
    let (act_id, _) = rotated.admin_act.expect("an act");
    assert!(r.key(key.key_id).await.suspended.is_none());
    r.app
        .decline_admin_act(Bearer::Session(&alice), act_id, Some("undo"))
        .await
        .expect("declined");
    let record = r.key(key.key_id).await;
    assert_eq!(
        record.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink),
        "paused again"
    );
    let err = r.app.whoami(key.value.as_str()).await.unwrap_err();
    assert!(matches!(err, AppError::KeySuspended), "{err:?}");
}

/// A caller whose person is not the key's linked person rotates no paused
/// key: `not_key_manager`.
#[tokio::test]
async fn a_rotation_by_a_caller_who_no_longer_manages_the_key_is_refused() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let bob = r.session("bob", Capacity::Admin).await;
    let err = r
        .app
        .rotate_key_with_reason(Bearer::Session(&bob), key.key_id.into(), None, Some("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::NotKeyManager)),
        "{err:?}"
    );
}

// -- S1(b), S6: issued keys --------------------------------------------------

/// An agent key an admin person issued keeps its value and works on, its
/// issuer person the successor; it reads at `tip` where the successor
/// qualifies (an admin person), and as `latest` where they do not.
#[tokio::test]
async fn an_issued_agent_key_keeps_its_value_and_reads_at_tip_where_the_successor_qualifies() {
    let Three { r, agent, .. } = three().await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let record = r.key(agent.key_id).await;
    assert_eq!(record.issuer_person, Some(name("alice")));
    assert_eq!(record.relinked.map(|x| x.from), Some(name("carol")));
    r.app
        .whoami(agent.value.as_str())
        .await
        .expect("the agent key keeps working");
    assert!(r.key(agent.key_id).await.binding.reviewer_tip);
    let names = r.app.binding_names(r.tenant()).await.expect("names");
    assert!(!names.reviewer_tip_lapsed.contains(&agent.key_id));
}

/// Where the successor is no admin person and reviews nothing, an issued
/// key marked `reviewer_tip` reads as `latest` (R4 reads the re-pointed
/// issuer person).
#[tokio::test]
async fn an_issued_agent_key_reads_as_latest_where_the_successor_does_not_qualify() {
    let Three { r, agent, .. } = three().await;
    r.disable("alice", "carol", Some("sam"))
        .await
        .expect("carol disabled");
    let act = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .expect("sam accepts");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("sam"))
        .await
        .expect("bob confirms");
    let record = r.key(agent.key_id).await;
    assert_eq!(record.issuer_person, Some(name("sam")));
    assert!(record.binding.reviewer_tip, "marked at its issuance");
    let names = r.app.binding_names(r.tenant()).await.expect("names");
    assert!(names.reviewer_tip_lapsed.contains(&agent.key_id));
}

/// Admin keys and session keys are never re-linked: the disabled admin
/// person's admin key is suspended against an admin, and their session keys
/// end with their sessions.
#[tokio::test]
async fn admin_and_session_keys_are_not_relinked() {
    let Three { r, carols, .. } = three().await;
    let carols_admin = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &IssueKeyRequest {
                role: Role::Admin,
                grants: Vec::new(),
                used_by: Some(UsedBy::Person),
                person: Some(name("carol")),
                ..agent_req()
            },
            Some("carol's admin key"),
        )
        .await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let act = r.last_act("relink_keys").await;
    let listed: Vec<String> = act.target["linked"]
        .as_array()
        .expect("linked")
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_owned())
        .collect();
    let carol_root = root(&r, "carol").await;
    for key in r
        .store
        .web_linked_keys(r.tenant(), carol_root)
        .await
        .expect("keys")
    {
        if key.role == Role::Admin || key.session_user.is_some() {
            assert!(!listed.contains(&key.key_id.to_string()), "{key:?}");
            assert!(key.relinked.is_none());
        }
    }
    for key in r
        .store
        .web_session_keys(r.tenant(), &name("carol"))
        .await
        .expect("session keys")
    {
        assert!(!listed.contains(&key.key_id.to_string()));
    }
    if let Ok(admin) = carols_admin {
        let record = r.key(admin.key_id).await;
        assert!(record.relinked.is_none());
    }
    assert!(
        listed.contains(&carols.key_id.to_string()),
        "her reviewer key passes"
    );
}

// -- S1(c): keys counted through a linked key ---------------------------------

/// A user key issued by `through` into `user`'s root, built beneath the use
/// cases: no use case of this build lets a linked tenant key issue, yet a
/// key issued before one did is in the store (the counted walk of d12).
async fn user_key_through(r: &Rig, through: Uuid, user: &str) -> (Uuid, String) {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let value = format!("oml_{:0>43}", format!("relinkfixture{n}"));
    let key_id = Uuid::from_u128(0x5E11_1000 + u128::from(n));
    let user_root = root(r, user).await;
    let crew = r
        .store
        .resolve_name(r.tenant(), NamedKind::Workspace, &name("crew"))
        .await
        .expect("read")
        .expect("crew");
    let mut key = r.key(through).await;
    key.key_id = key_id;
    key.name = Some(name(&format!("through-{n}")));
    key.issued_by = Some(through);
    key.user = Some(user_root);
    key.linked_user = None;
    key.link_pending = None;
    key.suspended = None;
    key.relinked = None;
    key.role = Role::Reviewer;
    key.used_by = UsedBy::Person;
    key.key_hash = Some(oml_app::domain::Sha256Hash::digest(value.as_bytes()).to_prefixed());
    seal_onto(
        r,
        event_types::KEY_ISSUED,
        json!({ "key_id": key_id.to_string() }),
        MetadataFold::KeyIssued(key),
    )
    .await;
    for role in [Role::Reviewer, Role::Reader] {
        let grant = oml_app::domain::access::Grant {
            grant_id: Uuid::from_u128(0x5E11_2000 + u128::from(n) * 4 + role as u128),
            node: crew,
            role,
            deny: Vec::new(),
            covers: Covers::Subtree,
            create: false,
        };
        seal_onto(
            r,
            event_types::GRANT_ISSUED,
            json!({ "key_id": key_id.to_string() }),
            MetadataFold::GrantIssued { key_id, grant },
        )
        .await;
    }
    (key_id, value)
}

/// A held fact in `crew`, by a fresh agent key.
async fn held_fact(r: &Rig, idem: &str) -> Uuid {
    let writer = r
        .app
        .issue_key_with_reason(r.admin(), &agent_req(), Some("a writer"))
        .await
        .expect("a writer");
    r.app
        .submit_memory(
            writer.value.as_str(),
            &oml_app::types::SubmitRequest {
                on_similar: Default::default(),
                anchor: None,
                origin: None,
                idempotency_key: idem.to_owned(),
                claim_key: Some(format!("claim-{idem}")),
                verb: None,
                kind: oml_app::domain::MemoryKind::Memory,
                body: format!("the fact {idem} holds"),
                workspace: Some(by_name("crew")),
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
        .expect("held")
        .receipt
        .memory_id
}

/// A user key issued through a linked key before the re-link counts as no
/// person from the re-link's seq.
#[tokio::test]
async fn a_user_key_issued_through_a_relinked_key_counts_as_no_person() {
    let (r, key) = sole().await;
    let (through, value) = user_key_through(&r, key.key_id, "sam").await;
    r.app
        .notices(Bearer::Key(&value), false)
        .await
        .expect("before the re-link it counts as rhea");
    r.disable("alice", "rhea", None).await.expect("disabled");
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.target["uncounted"], json!([through.to_string()]));
    let err = r.app.notices(Bearer::Key(&value), false).await.unwrap_err();
    assert!(
        matches!(err, AppError::NotFound),
        "counts as no person: {err:?}"
    );
    r.app
        .whoami(value.as_str())
        .await
        .expect("it keeps working for what its grants allow");
}

/// A knowledge verdict by such a key is refused `counts_as_no_person`.
#[tokio::test]
async fn a_knowledge_verdict_by_a_user_key_counting_as_no_person_is_refused() {
    let (r, key) = sole().await;
    let (_, value) = user_key_through(&r, key.key_id, "sam").await;
    let fact = held_fact(&r, "before").await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let err = r
        .app
        .post_verdict(value.as_str(), fact, Verdict::Approve, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::CountsAsNoPerson)),
        "{err:?}"
    );
}

/// A user key the re-linked key issues after the re-link counts as the
/// successor: its issuance's seq is above the re-link's.
#[tokio::test]
async fn a_user_key_issued_through_a_relinked_key_after_the_relink_counts_as_the_successor() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let (_, value) = user_key_through(&r, key.key_id, "sam").await;
    let fact = held_fact(&r, "after").await;
    r.app
        .post_verdict(value.as_str(), fact, Verdict::Approve, None)
        .await
        .expect("counts as alice, the successor");
}

// -- S7, S8: pending acts and the notice --------------------------------------

/// A pending act naming the key, taken before the re-link, is refused
/// `changed_since` at its confirmation: it would apply to a key whose person
/// no admin reviewed.
#[tokio::test]
async fn a_confirmation_refuses_changed_since_when_the_keys_person_changed() {
    let (r, key) = two().await;
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .set_key_limits_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            oml_app::types::KeyLimitsChange {
                expiry: None,
                requests_per_minute: Some(Some(600)),
            },
            Some("a busier reviewer"),
        )
        .await
        .expect("a pending raise");
    let pending = r.last_act("raise_limits").await;
    assert_eq!(pending.state, AdminActState::PendingConfirmation);
    r.disable("alice", "rhea", None).await.expect("disabled");
    let bob = r.session("bob", Capacity::Admin).await;
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), pending.act_id, Some("ok"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::KeyPerson))
        ),
        "{err:?}"
    );
}

/// The successor's `relinked_keys` notice is written in the act's commit,
/// names the departed person and each key, and asks until each key is
/// settled.
#[tokio::test]
async fn the_successor_gets_a_relinked_keys_notice_in_the_acts_commit() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let notices = r.notices_of("alice").await;
    let notice = notices
        .iter()
        .find(|n| n.kind.as_str() == "relinked_keys")
        .expect("the notice");
    assert_eq!(notice.detail["person"], "rhea");
    assert_eq!(notice.detail["keys"][0]["key_id"], key.key_id.to_string());
    assert_eq!(notice.detail["keys"][0]["paused"], true);
    let act = r.last_act("relink_keys").await;
    assert_eq!(notice.act_id, Some(act.act_id));
    // Rotated, the key is settled and the notice leaves To do.
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("rotated");
    assert!(
        !r.notices_of("alice")
            .await
            .iter()
            .any(|n| n.kind.as_str() == "relinked_keys")
    );
}

/// Keep is for a key that is not paused: a paused key is rotated or
/// revoked.
#[tokio::test]
async fn keep_is_not_offered_for_a_paused_key() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let notice = r
        .notices_of("alice")
        .await
        .into_iter()
        .find(|n| n.kind.as_str() == "relinked_keys")
        .expect("the notice");
    let web = r.session("alice", Capacity::Web).await;
    let err = r
        .app
        .keep_relinked_key(Bearer::Session(&web), notice.notice_id, key.key_id)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::KeyLinkRefused {
                reason: "paused_or_revoked"
            }
        ),
        "{err:?}"
    );
}

// -- S10: refusals -------------------------------------------------------------

#[tokio::test]
async fn a_relink_names_no_unknown_successor() {
    let (r, _) = sole().await;
    let before = r.journal().await.len();
    let err = r
        .disable("alice", "rhea", Some("nobody"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::SuccessorUnknown)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before, "neither act is journalled");
}

#[tokio::test]
async fn a_relink_names_no_disabled_successor() {
    let (r, _) = sole().await;
    r.disable("alice", "sam", None).await.expect("sam disabled");
    let err = r.disable("alice", "rhea", Some("sam")).await.unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::SuccessorDisabled)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_relink_names_no_successor_that_is_the_target() {
    let (r, _) = sole().await;
    let err = r.disable("alice", "rhea", Some("rhea")).await.unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::SuccessorIsTarget)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_standalone_relink_of_a_person_not_disabled_is_refused() {
    let (r, _) = sole().await;
    let alice = r.session("alice", Capacity::Admin).await;
    let err = r
        .app
        .relink_keys(&alice, &name("rhea"), None, Some("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::PersonNotDisabled)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_standalone_relink_of_a_person_with_no_covered_key_is_refused() {
    let (r, _) = sole().await;
    r.disable("alice", "sam", None).await.expect("sam disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let err = r
        .app
        .relink_keys(&alice, &name("sam"), None, Some("x"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::NoLinkedKeys)),
        "{err:?}"
    );
}

/// A second act while one covering the same person waits is refused
/// `relink_pending`; after a decline, the standalone act passes the keys.
#[tokio::test]
async fn a_second_relink_while_one_is_pending_is_refused() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let err = r
        .app
        .relink_keys(&alice, &name("rhea"), None, Some("to me instead"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::RelinkPending)),
        "{err:?}"
    );
    let act = r.last_act("relink_keys").await;
    r.app
        .decline_admin_act(Bearer::Session(&alice), act.act_id, Some("withdrawn"))
        .await
        .expect("declined");
    let summary = r
        .app
        .relink_keys(&alice, &name("rhea"), None, Some("to me"))
        .await
        .expect("the standalone act");
    assert_eq!(summary.state, AdminActState::Effective);
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "alice").await)
    );
}

/// A key never settles what it started: rhea's key proposed a ladder move
/// before the re-link, and once alice rotates it and holds its value, it
/// still ratifies nothing it proposed, `own_proposal`.
#[tokio::test]
async fn a_relinked_key_never_ratifies_a_proposal_it_made_before_the_relink() {
    let (r, key) = sole().await;
    let proposal = r
        .app
        .propose_transition(
            key.value.as_str(),
            by_name("crew"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("rhea's key proposes a ladder move");
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("rotated");
    let err = r
        .app
        .ratify_transition(
            rotated.value.as_str(),
            by_name("crew"),
            proposal.transition_id,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::OwnProposal)),
        "{err:?}"
    );
}

/// A reversed disable of an admin person returns the keys in the
/// settlement's commit: a key never rotated comes back unpaused, a key the
/// successor rotated comes back paused, since its value is the successor's,
/// and the issued key's issuer person returns (S11).
#[tokio::test]
async fn a_reversed_disable_of_an_admin_returns_the_keys_and_lifts_only_unrotated_pauses() {
    let Three {
        r,
        carols,
        carols_second,
        agent,
    } = three().await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let disable = r.last_act("disable_admin").await;
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            carols.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("asked");
    let (rotation, _) = rotated.admin_act.expect("an act");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), rotation, Some("ok"))
        .await
        .expect("bob confirms the rotation");
    assert!(r.key(carols.key_id).await.suspended.is_none());
    let before = r.journal().await.len();
    r.app
        .settle_admin_act(Bearer::Session(&bob), disable.act_id, false)
        .await
        .expect("bob settles it reversed");
    let carol_root = root(&r, "carol").await;
    let rotated_key = r.key(carols.key_id).await;
    assert_eq!(rotated_key.linked_user, Some(carol_root));
    assert_eq!(
        rotated_key.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink),
        "rotated since: paused until carol rotates it"
    );
    assert!(rotated_key.relinked.is_none());
    let second = r.key(carols_second.key_id).await;
    assert_eq!(second.linked_user, Some(carol_root));
    assert!(second.suspended.is_none(), "never rotated: the pause lifts");
    assert_eq!(r.key(agent.key_id).await.issuer_person, Some(name("carol")));
    let events = r.journal().await;
    let reversal: Vec<&SignedEnvelope> = events[before..]
        .iter()
        .filter(|e| e.envelope.event_type == event_types::KEY_RELINKED)
        .collect();
    assert_eq!(reversal.len(), 2);
    assert!(
        reversal
            .iter()
            .all(|e| e.envelope.payload["cause"] == "reversal")
    );
    assert!(
        r.notices_of("carol")
            .await
            .iter()
            .any(|n| n.kind.as_str() == "relinked_keys"),
        "carol is told which keys returned"
    );
}

// -- doctor --------------------------------------------------------------------

/// Doctor names the keys of a disabled person that no re-link passed, with
/// the person, a pending re-link, and a re-linked key paused until rotated.
#[tokio::test]
async fn doctor_names_keys_of_a_disabled_person_with_no_relink() {
    let (r, key) = two().await;
    // rhea is disabled before this build: no re-link was taken.
    seal_onto(
        &r,
        event_types::WEB_USER_DISABLED,
        json!({ "user": "rhea" }),
        MetadataFold::UserDisabled { user: name("rhea") },
    )
    .await;
    let stats = r.app.fix_stats(r.tenant()).await.expect("stats");
    assert_eq!(stats.keys_disabled_person_unmanaged, 1);
    assert_eq!(stats.disabled_persons_unmanaged, vec!["rhea".to_owned()]);
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .relink_keys(
            &alice,
            &name("rhea"),
            Some(&name("sam")),
            Some("sam takes them"),
        )
        .await
        .expect("a pending re-link");
    let stats = r.app.fix_stats(r.tenant()).await.expect("stats");
    assert_eq!(stats.relinks_pending, 1);
    assert_eq!(
        stats.keys_disabled_person_unmanaged, 1,
        "pending is not in force"
    );
    let act = r.last_act("relink_keys").await;
    r.app
        .decline_admin_act(Bearer::Session(&alice), act.act_id, Some("to me"))
        .await
        .expect("declined");
    r.app
        .relink_keys(&alice, &name("rhea"), None, Some("to me"))
        .await
        .expect("the re-link");
    let stats = r.app.fix_stats(r.tenant()).await.expect("stats");
    assert_eq!(stats.keys_disabled_person_unmanaged, 0);
    assert_eq!(stats.keys_relink_paused, 1);
    assert!(r.key(key.key_id).await.suspended.is_some());
}

// -- lesson (a): the chain head before the state the step decides from -------

/// A second process on the same store, as another replica of the lead.
fn replica(r: &Rig) -> TestApp {
    App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        r.clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
}

/// The successor's acceptance reads the successor's standing after the
/// chain head: a disable of the successor that commits between the
/// acceptance's authentication and its head read is seen, and the
/// acceptance is refused `changed_since`, `successor_disabled`, journalling
/// nothing.
#[tokio::test]
async fn an_acceptance_reads_the_successors_standing_after_the_chain_head() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    let bob = r.session("bob", Capacity::Admin).await;
    let racing = replica(&r);
    r.store.before_next_head_read(async move {
        racing
            .disable_web_user_relinking(&bob, &name("sam"), None, Some("sam left too"))
            .await
            .expect("sam disabled between the acceptance's reads");
    });
    let err = r
        .app
        .accept_relink(Bearer::Session(&sam), act.act_id)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::SuccessorDisabled))
        ),
        "{err:?}"
    );
    let still = r.last_act("relink_keys").await;
    assert!(still.effect["confirmations"].get("successor").is_none());
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
}

// -- The enable (ADR-0097, note of 2026-12-08, E1 to E5) ----------------------

impl Rig {
    async fn enable(
        &self,
        actor: &str,
        user: &str,
        reason: Option<&str>,
        relink_back: bool,
    ) -> Result<oml_app::app::UserEnabled, AppError> {
        let session = self.session(actor, Capacity::Admin).await;
        self.app
            .enable_web_user(&session, &name(user), reason, relink_back)
            .await
    }

    /// Whether every entry of `user` is disabled.
    async fn disabled(&self, user: &str) -> bool {
        self.store
            .web_entry_by_email(&entry_req(user, false).email.digest())
            .await
            .expect("a read")
            .expect("the entry")
            .disabled_at
            .is_some()
    }
}

/// Enabling a person who is not an admin gives their sign-in back and leaves
/// the re-link in force: the key stays with the successor, re-linked from
/// the person (item 7, decided by the operator, 2026-12-08).
#[tokio::test]
async fn enabling_a_person_who_is_not_an_admin_leaves_the_relink_in_force() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    assert!(r.disabled("rhea").await);
    let enabled = r
        .enable("alice", "rhea", Some("back from leave"), false)
        .await
        .expect("enabled");
    assert_eq!(enabled.state, AdminActState::Effective);
    assert!(enabled.relink_back.is_empty());
    assert!(!r.disabled("rhea").await, "rhea signs in again");
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "alice").await));
    assert_eq!(
        record.relinked.map(|k| k.from),
        Some(name("rhea")),
        "the re-link stays in force"
    );
}

/// The enable is widening: outside `sole_admin` it waits on a second admin
/// person, its actor confirms nothing, and it requires a reason (E1).
#[tokio::test]
async fn an_enable_is_widening_and_waits_on_a_second_admin_person() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let before = r.journal().await.len();
    let err = r.enable("alice", "rhea", None, false).await.unwrap_err();
    assert!(matches!(err, AppError::AdminActReasonRequired), "{err:?}");
    assert_eq!(r.journal().await.len(), before, "nothing journalled");
    let enabled = r
        .enable("alice", "rhea", Some("back from leave"), false)
        .await
        .expect("asked");
    assert_eq!(enabled.state, AdminActState::PendingConfirmation);
    let act = r.last_act("enable_user").await;
    assert_eq!(act.class(), AdminActClass::Widening);
    assert!(!act.sole_admin);
    assert!(r.disabled("rhea").await, "nothing applied while it waits");
    let alice = r.session("alice", Capacity::Admin).await;
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&alice), act.act_id, Some("me"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::AdminAct(AdminActRefusal::OwnAct)),
        "{err:?}"
    );
    let bob = r.session("bob", Capacity::Admin).await;
    let done = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("welcome back"))
        .await
        .expect("bob confirms");
    assert_eq!(done.state, AdminActState::Confirmed);
    assert!(!r.disabled("rhea").await);
    let events = r.journal().await;
    let enabled_event = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::WEB_USER_ENABLED)
        .expect("web.user_enabled");
    assert_eq!(
        enabled_event.envelope.payload["act_id"],
        act.act_id.to_string()
    );
}

/// Under `sole_admin` the enable takes effect at once, marked, with no
/// reason required (d10, d26).
#[tokio::test]
async fn an_enable_under_sole_admin_takes_effect_at_once_marked() {
    let (r, _) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let before = r.journal().await.len();
    let enabled = r
        .enable("alice", "rhea", None, false)
        .await
        .expect("enabled");
    assert_eq!(enabled.state, AdminActState::Effective);
    let act = r.last_act("enable_user").await;
    assert!(act.sole_admin);
    assert_eq!(act.class(), AdminActClass::Widening);
    let types = types_after(&r.journal().await, before);
    assert_eq!(types[0], event_types::ADMIN_ACT, "the act leads");
    assert!(types.iter().any(|t| t == event_types::WEB_USER_ENABLED));
    assert!(!r.disabled("rhea").await);
}

/// Declining an enable taken under `sole_admin` disables the person again in
/// the decline's commit (d10).
#[tokio::test]
async fn a_declined_sole_admin_enable_disables_the_person_again() {
    let (r, _) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    r.enable("alice", "rhea", None, false)
        .await
        .expect("enabled");
    let act = r.last_act("enable_user").await;
    let alice = r.session("alice", Capacity::Admin).await;
    let before = r.journal().await.len();
    r.app
        .decline_admin_act(Bearer::Session(&alice), act.act_id, Some("too soon"))
        .await
        .expect("declined");
    assert!(r.disabled("rhea").await, "disabled again");
    let types = types_after(&r.journal().await, before);
    assert!(
        types.iter().any(|t| t == event_types::WEB_USER_DISABLED),
        "{types:?}"
    );
}

/// The enable offers the re-link back: in its commit it begins, for the
/// person who now holds the keys, a `relink_keys` act to the enabled
/// person, widening, its admin step marked under `sole_admin` (E5).
#[tokio::test]
async fn the_enable_offers_the_relink_back_as_widening_to_the_enabled_person() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let enabled = r
        .enable("alice", "rhea", None, true)
        .await
        .expect("enabled");
    let [back] = enabled.relink_back.as_slice() else {
        panic!("one re-link back: {:?}", enabled.relink_back);
    };
    assert_eq!(back.successor, name("rhea"));
    assert_eq!((back.linked, back.issued), (1, 0));
    assert_eq!(back.state, AdminActState::PendingConfirmation);
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.act_id, back.act_id);
    assert_eq!(act.class(), AdminActClass::Widening);
    assert!(act.sole_admin);
    assert_eq!(act.target["person"], "alice");
    assert_eq!(act.target["back"], true);
    assert_eq!(act.target["linked"], json!([key.key_id.to_string()]));
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "alice").await),
        "nothing moves before rhea accepts"
    );
}

/// The re-link back takes effect at the enabled person's acceptance from
/// their own session, and the key pauses until they rotate it (S4, S5).
#[tokio::test]
async fn the_relink_back_waits_on_the_enabled_persons_acceptance_and_pauses_the_keys() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let enabled = r
        .enable("alice", "rhea", None, true)
        .await
        .expect("enabled");
    let back = enabled.relink_back[0].act_id;
    let alice = r.session("alice", Capacity::Web).await;
    let err = r
        .app
        .accept_relink(Bearer::Session(&alice), back)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::NotSuccessor)),
        "{err:?}"
    );
    let rhea = r.session("rhea", Capacity::Web).await;
    let done = r
        .app
        .accept_relink(Bearer::Session(&rhea), back)
        .await
        .expect("rhea accepts");
    assert_eq!(done.state, AdminActState::Confirmed);
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "rhea").await));
    assert_eq!(
        record.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink),
        "paused until rhea rotates it"
    );
    assert_eq!(record.relinked.map(|k| k.from), Some(name("alice")));
}

/// An enable of a person who is not disabled is refused
/// `person_not_disabled`, journalling nothing (E3).
#[tokio::test]
async fn an_enable_of_a_person_not_disabled_is_refused() {
    let (r, _) = sole().await;
    let before = r.journal().await.len();
    let err = r.enable("alice", "sam", None, false).await.unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::PersonNotDisabled)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before);
}

/// An admin person is enabled only by a contest or a settlement:
/// `admin_person` (E3).
#[tokio::test]
async fn an_enable_of_an_admin_person_is_refused() {
    let Three { r, .. } = three().await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let before = r.journal().await.len();
    let err = r
        .enable("bob", "carol", Some("back"), false)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::AdminPerson)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before);
}

/// A person whose own deletion request closed their account is not
/// enabled: `deletion_closed` (E3, a reading).
#[tokio::test]
async fn an_enable_of_a_person_whose_deletion_was_closed_is_refused() {
    let (r, _) = sole().await;
    let web = r.session("sam", Capacity::Web).await;
    r.app.request_web_deletion(&web).await.expect("requested");
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .close_web_deletion_relinking(&alice, &name("sam"), None, Some("as asked"))
        .await
        .expect("closed");
    let before = r.journal().await.len();
    let err = r.enable("alice", "sam", None, false).await.unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::DeletionClosed)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before);
}

/// A second enable while one waits is refused `enable_pending` (E3).
#[tokio::test]
async fn a_second_enable_while_one_is_pending_is_refused() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    r.enable("alice", "rhea", Some("back"), false)
        .await
        .expect("asked");
    let before = r.journal().await.len();
    let err = r
        .enable("bob", "rhea", Some("back too"), false)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Relink(RelinkRefusal::EnablePending)),
        "{err:?}"
    );
    assert_eq!(r.journal().await.len(), before);
}

/// The confirmation reads the person after the chain head (lesson (a)): a
/// person enabled between the confirmation's authentication and its head
/// read is seen, and the confirmation is refused `changed_since`,
/// `target_enabled`, journalling nothing of its own (E4).
#[tokio::test]
async fn an_enable_confirmation_reads_the_person_after_the_chain_head() {
    let (r, _) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    r.enable("alice", "rhea", Some("back"), false)
        .await
        .expect("asked");
    let act = r.last_act("enable_user").await;
    let bob = r.session("bob", Capacity::Admin).await;
    let (store, tenant) = (r.store.clone(), r.tenant());
    r.store.before_next_head_read(async move {
        seal_onto_store(
            store,
            tenant,
            event_types::WEB_USER_ENABLED,
            json!({ "user": "rhea" }),
            MetadataFold::UserEnabled { user: name("rhea") },
        )
        .await;
    });
    let before = r.journal().await.len();
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), act.act_id, Some("go"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::TargetEnabled))
        ),
        "{err:?}"
    );
    assert_eq!(
        r.journal().await.len(),
        before + 1,
        "only the racing commit"
    );
    assert_eq!(
        r.last_act("enable_user").await.state,
        AdminActState::PendingConfirmation
    );
}

// -- B10: the proposer's recorded person (E6) ---------------------------------

/// The keys and the fact the proposal tests read.
struct Proposers {
    r: Rig,
    /// rhea's linked reviewer key, principal `rhea`.
    first: IssuedKey,
    /// rhea's second linked reviewer key, under another principal.
    second: IssuedKey,
    /// alice's own linked reviewer key.
    alices: IssuedKey,
    /// A fact in `crew` an agent reviewer key approved.
    fact: Uuid,
}

/// rhea's two linked reviewer keys, alice's reviewer key and an approved
/// fact, made while alice is the one admin person; then bob, a second admin
/// person, who links alice's key to her; both flags eight days old.
async fn proposers() -> Proposers {
    let r = rig().await;
    r.admin_person("alice").await;
    r.person("rhea").await;
    r.person("sam").await;
    let first = r.linked_key("rhea", "alice").await;
    let second = r
        .app
        .issue_key_with_reason(r.admin(), &person_reviewer_req("rhea-two"), Some("a key"))
        .await
        .expect("rhea's second key");
    let alices = r
        .app
        .issue_key_with_reason(r.admin(), &person_reviewer_req("alice"), Some("a key"))
        .await
        .expect("alice's key");
    let mut req = agent_req();
    req.role = Role::Reviewer;
    req.principal = "vera".to_owned();
    req.grants = vec![
        grant_on("crew", Role::Reviewer),
        grant_on("crew", Role::Reader),
    ];
    let agent = r
        .app
        .issue_key_with_reason(r.admin(), &req, Some("an agent reviewer"))
        .await
        .expect("an agent reviewer");
    let fact = held_fact(&r, "brief").await;
    r.app
        .post_verdict(agent.value.as_str(), fact, Verdict::Approve, None)
        .await
        .expect("approved");
    r.admin_person("bob").await;
    let bob = r.session("bob", Capacity::Admin).await;
    for (key, user) in [(&second, "rhea"), (&alices, "alice")] {
        r.app
            .link_key_to_person(
                Bearer::Session(&bob),
                key.key_id.into(),
                &name(user),
                Some("the person holds this key"),
            )
            .await
            .expect("linked");
        let web = r.session(user, Capacity::Web).await;
        r.app
            .accept_key_link(Bearer::Session(&web), key.key_id.into())
            .await
            .expect("accepted");
    }
    r.clock.advance(8 * DAY);
    Proposers {
        r,
        first,
        second,
        alices,
        fact,
    }
}

/// A ladder move rhea's linked key proposed before the re-link is ratified
/// by alice, the successor, through a key of her own: the proposal recorded
/// rhea as its person (S7; E6).
#[tokio::test]
async fn a_relinked_keys_proposal_is_ratified_by_the_successors_own_key() {
    let Proposers { r, first, .. } = proposers().await;
    let proposal = r
        .app
        .propose_transition(
            first.value.as_str(),
            by_name("crew"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("rhea's key proposes");
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let node = r
        .app
        .ratify_transition(
            Bearer::Session(&alice),
            by_name("crew"),
            proposal.transition_id,
        )
        .await
        .expect("alice's own key ratifies");
    assert_eq!(node.status, oml_app::domain::WorkspaceStatus::Protected);
}

/// A key of the proposer's own person still ratifies nothing: rhea's second
/// key is refused rhea's first key's proposal (d17).
#[tokio::test]
async fn a_same_person_ratification_is_still_refused() {
    let Proposers {
        r, first, second, ..
    } = proposers().await;
    let proposal = r
        .app
        .propose_transition(
            first.value.as_str(),
            by_name("crew"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("rhea's key proposes");
    let err = r
        .app
        .ratify_transition(
            second.value.as_str(),
            by_name("crew"),
            proposal.transition_id,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
}

/// A brief edge rhea's linked key proposed before the re-link is ratified by
/// alice's own key: the brief's R2 by person reads the recorded proposer
/// person, rhea (E6).
#[tokio::test]
async fn a_brief_edge_reads_the_proposers_recorded_person() {
    let Proposers {
        r,
        first,
        alices,
        fact,
        ..
    } = proposers().await;
    let proposed = r
        .app
        .propose_brief_edge(
            first.value.as_str(),
            &oml_app::types::ProposeBriefEdge {
                artifact_id: fact,
                workspace: by_name("crew"),
                reason: None,
            },
            None,
        )
        .await
        .expect("rhea's key proposes");
    r.disable("alice", "rhea", None).await.expect("disabled");
    let ratified = r
        .app
        .ratify_brief_edge(alices.value.as_str(), proposed.proposal.edge_id, None)
        .await
        .expect("alice's own key ratifies");
    assert!(ratified.journal_seq.is_some());
}

/// The proposal journals its proposer's person, and the events tail serves
/// it to no reader, as a release's persons (E6; ADR-0085 d12).
#[tokio::test]
async fn a_proposals_recorded_person_is_journalled_and_withheld_on_the_tail() {
    let Proposers {
        r, first, second, ..
    } = proposers().await;
    r.app
        .propose_transition(
            first.value.as_str(),
            by_name("crew"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("rhea's key proposes");
    let journalled = r
        .journal()
        .await
        .into_iter()
        .rev()
        .find(|e| e.envelope.event_type == event_types::WORKSPACE_STATUS_PROPOSED)
        .expect("the proposal");
    assert_eq!(journalled.envelope.payload["proposer_person"], "rhea");
    let page = r
        .app
        .tail_events(second.value.as_str(), Some(by_name("crew")), 0, 1000)
        .await
        .expect("the tail");
    let served = page
        .events
        .iter()
        .find(|e| e.event.envelope.event_type == event_types::WORKSPACE_STATUS_PROPOSED)
        .expect("the proposal on the tail");
    assert!(
        served.payload["proposer_person"].is_null(),
        "{:?}",
        served.payload
    );
}

// -- Fix round 1 of #611 (relink-1 to relink-7) -------------------------------

/// Whether the confirmation of a pending rotation, refused, left the key's
/// value as it was: declined in the commit that moved the key, or refused
/// `changed_since` (S7).
fn rotation_refused(err: &AppError) -> bool {
    matches!(
        err,
        AppError::AdminAct(AdminActRefusal::NotPending)
            | AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::KeyPerson))
    )
}

/// relink-1 (1): a rotation of a linked key asked while a re-link of its
/// person waits is declined in the commit the re-link takes effect, and its
/// confirmation is refused, so its requester never holds the only working
/// value of a key that counts as the successor.
#[tokio::test]
async fn a_pending_rotation_is_refused_changed_since_after_a_relink_takes_effect() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let relink = r.last_act("relink_keys").await;
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(Bearer::Session(&alice), key.key_id.into(), None, Some("x"))
        .await
        .expect("a pending rotation");
    let (rotation, state) = rotated.admin_act.expect("an act");
    assert_eq!(state, AdminActState::PendingConfirmation);
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), relink.act_id)
        .await
        .expect("sam accepts");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), relink.act_id, Some("sam"))
        .await
        .expect("the re-link takes effect");
    assert_eq!(
        r.last_act("rotate_held_key").await.state,
        AdminActState::Declined,
        "declined in the re-link's commit"
    );
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), rotation, Some("ok"))
        .await
        .unwrap_err();
    assert!(rotation_refused(&err), "{err:?}");
    let record = r.key(key.key_id).await;
    assert_eq!(
        record.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink),
        "still paused"
    );
    assert!(r.app.whoami(rotated.value.as_str()).await.is_err());
}

/// relink-1 (3): a rotation asked of a re-linked key is declined by the
/// reversal that returns the key to the restored admin person, and its
/// confirmation is refused.
#[tokio::test]
async fn a_pending_rotation_is_refused_changed_since_after_a_reversal() {
    let Three {
        r, carols_second, ..
    } = three().await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let disable = r.last_act("disable_admin").await;
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            carols_second.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("asked");
    let (rotation, state) = rotated.admin_act.expect("an act");
    assert_eq!(state, AdminActState::PendingConfirmation);
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .settle_admin_act(Bearer::Session(&bob), disable.act_id, false)
        .await
        .expect("bob settles it reversed");
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), rotation, Some("ok"))
        .await
        .unwrap_err();
    assert!(rotation_refused(&err), "{err:?}");
    assert!(
        r.app.whoami(rotated.value.as_str()).await.is_err(),
        "alice holds no value of carol's key"
    );
}

/// relink-1 (2): a rotation the holder asked of a paused key after a
/// re-link back began is refused once the re-link back takes effect.
#[tokio::test]
async fn a_pending_rotation_is_refused_changed_since_after_a_relink_back() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    r.enable("alice", "rhea", Some("back"), true)
        .await
        .expect("asked");
    let enable = r.last_act("enable_user").await;
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), enable.act_id, Some("welcome"))
        .await
        .expect("enabled");
    let back = r.last_act("relink_keys").await;
    assert_eq!(back.target["back"], true);
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(Bearer::Session(&alice), key.key_id.into(), None, Some("x"))
        .await
        .expect("alice asks");
    let (rotation, _) = rotated.admin_act.expect("an act");
    r.app
        .confirm_admin_act(Bearer::Session(&alice), back.act_id, Some("back to rhea"))
        .await
        .expect("the admin step");
    let rhea = r.session("rhea", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&rhea), back.act_id)
        .await
        .expect("rhea accepts");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), rotation, Some("ok"))
        .await
        .unwrap_err();
    assert!(rotation_refused(&err), "{err:?}");
    assert!(r.app.whoami(rotated.value.as_str()).await.is_err());
    assert!(r.key(key.key_id).await.suspended.is_some(), "still paused");
}

/// relink-2: a raised limit asked of a key after a re-link of its person
/// began, and confirmed after the re-link took effect, is refused
/// `changed_since`: its confirm screen named the departed person (S7). A
/// grant reaches a linked key by no route (grants go to session keys), so
/// the raised limit stands for every act naming a key.
#[tokio::test]
async fn a_pending_limit_is_refused_changed_since_when_a_relink_begun_before_it_takes_effect() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let relink = r.last_act("relink_keys").await;
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .set_key_limits_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            oml_app::types::KeyLimitsChange {
                expiry: None,
                requests_per_minute: Some(Some(600)),
            },
            Some("a busier reviewer"),
        )
        .await
        .expect("a pending raise");
    let pending = r.last_act("raise_limits").await;
    assert_eq!(pending.state, AdminActState::PendingConfirmation);
    assert_eq!(pending.target["key_person"]["linked"], "rhea");
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), relink.act_id)
        .await
        .expect("sam accepts");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .confirm_admin_act(Bearer::Session(&bob), relink.act_id, Some("sam"))
        .await
        .expect("the re-link takes effect");
    let err = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), pending.act_id, Some("ok"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Relink(RelinkRefusal::ChangedSince(RelinkChange::KeyPerson))
        ),
        "{err:?}"
    );
}

/// relink-3: after a reversal, a user key the successor issued through a
/// returned key while it was theirs counts as no person, and one issued
/// before the re-link counts as the restored person again (S11, S1(c)).
#[tokio::test]
async fn a_user_key_the_successor_issued_through_a_returned_key_does_not_count_as_the_restored_person()
 {
    let Three { r, carols, .. } = three().await;
    let (_, before) = user_key_through(&r, carols.key_id, "sam").await;
    r.disable("alice", "carol", None)
        .await
        .expect("carol disabled");
    let disable = r.last_act("disable_admin").await;
    let (_, during) = user_key_through(&r, carols.key_id, "sam").await;
    r.app
        .notices(Bearer::Key(&during), false)
        .await
        .expect("while carol's key is alice's, it counts as alice");
    let bob = r.session("bob", Capacity::Admin).await;
    r.app
        .settle_admin_act(Bearer::Session(&bob), disable.act_id, false)
        .await
        .expect("bob settles it reversed");
    let err = r
        .app
        .notices(Bearer::Key(&during), false)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::NotFound),
        "counts as no person, not carol: {err:?}"
    );
    r.app
        .notices(Bearer::Key(&before), false)
        .await
        .expect("a key issued before the re-link counts as carol again");
    let (_, after) = user_key_through(&r, carols.key_id, "sam").await;
    r.app
        .notices(Bearer::Key(&after), false)
        .await
        .expect("one issued after the reversal counts as carol");
}

/// relink-4: a re-link to the acting admin person records how the consent
/// was given: from a session, `via: session` with the provider subjects and
/// the session's age (S4).
#[tokio::test]
async fn a_consent_relink_from_a_session_records_its_session_evidence() {
    let (r, _) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.class(), AdminActClass::Consent);
    assert_eq!(act.target["consent"]["via"], "session");
    assert!(act.target["consent"]["provider_subject_digests"].is_array());
    assert!(act.target["consent"]["session_age_seconds"].is_u64());
    let journalled = r
        .journal()
        .await
        .into_iter()
        .rev()
        .find(|e| {
            e.envelope.event_type == event_types::ADMIN_ACT
                && e.envelope.payload["act_id"] == act.act_id.to_string()
        })
        .expect("the act's event");
    assert_eq!(
        journalled.envelope.payload["target"]["consent"]["via"],
        "session"
    );
}

/// relink-4: from the acting admin person's own bearer admin key, `via:
/// bearer` and no session evidence (S4).
#[tokio::test]
async fn a_consent_relink_from_a_bearer_key_records_via_bearer() {
    let (r, _) = sole().await;
    let issued = r
        .app
        .issue_key(
            r.admin(),
            &IssueKeyRequest {
                role: Role::Admin,
                grants: Vec::new(),
                used_by: Some(UsedBy::Person),
                person: Some(name("alice")),
                ..agent_req()
            },
        )
        .await
        .expect("alice's admin key");
    let web = r.session("alice", Capacity::Web).await;
    r.app
        .accept_key_link(Bearer::Session(&web), issued.key_id.into())
        .await
        .expect("the link is accepted");
    let caller = r
        .app
        .caller(Bearer::Key(issued.value.as_str()))
        .await
        .expect("alice's bearer caller");
    r.app
        .disable_web_user_relinking(&caller, &name("rhea"), None, Some("left"))
        .await
        .expect("disabled");
    let act = r.last_act("relink_keys").await;
    assert_eq!(act.class(), AdminActClass::Consent);
    assert_eq!(act.target["consent"], json!({ "via": "bearer" }));
}

/// relink-5: an enable with the re-link back skips a holder whose own
/// re-link is pending, names the holder in its answer and in doctor, and
/// enables the person.
#[tokio::test]
async fn the_enable_skips_a_holder_whose_own_relink_is_pending_and_names_it() {
    let (r, key) = sole().await;
    r.person("tom").await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("rhea disabled");
    let relink = r.last_act("relink_keys").await;
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), relink.act_id)
        .await
        .expect("sam accepts");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "sam").await)
    );
    r.disable("alice", "sam", Some("tom"))
        .await
        .expect("sam disabled, the re-link to tom pending");
    let enabled = r
        .enable("alice", "rhea", None, true)
        .await
        .expect("the enable takes effect");
    assert_eq!(enabled.state, AdminActState::Effective);
    assert!(enabled.relink_back.is_empty());
    assert_eq!(enabled.relink_back_skipped, vec![name("sam")]);
    assert!(!r.disabled("rhea").await, "rhea signs in again");
    let stats = r.app.fix_stats(r.tenant()).await.expect("stats");
    assert_eq!(stats.keys_relink_back_skipped, 1);
    assert_eq!(stats.relink_back_skipped_holders, vec!["sam".to_owned()]);
}

/// relink-6: declining a `sole_admin` enable undoes a re-link back the
/// person already accepted: the key returns to the holder, unpaused where
/// the holder had rotated it before the re-link back.
#[tokio::test]
async fn a_declined_sole_admin_enable_returns_the_keys_an_accepted_relink_back_passed() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let alice = r.session("alice", Capacity::Admin).await;
    let rotated = r
        .app
        .rotate_key_with_reason(
            Bearer::Session(&alice),
            key.key_id.into(),
            None,
            Some("mine"),
        )
        .await
        .expect("alice rotates it");
    assert!(r.key(key.key_id).await.suspended.is_none());
    let enabled = r
        .enable("alice", "rhea", None, true)
        .await
        .expect("enabled");
    let back = enabled.relink_back[0].act_id;
    let rhea = r.session("rhea", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&rhea), back)
        .await
        .expect("rhea accepts");
    assert_eq!(
        root_of(&r.key(key.key_id).await),
        Some(root(&r, "rhea").await)
    );
    let act = r.last_act("enable_user").await;
    r.app
        .decline_admin_act(Bearer::Session(&alice), act.act_id, Some("too soon"))
        .await
        .expect("declined");
    assert!(r.disabled("rhea").await, "disabled again");
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "alice").await));
    assert!(record.suspended.is_none(), "alice's value works again");
    assert_eq!(record.relinked.map(|k| k.from), Some(name("rhea")));
    r.app
        .whoami(rotated.value.as_str())
        .await
        .expect("alice's rotated value authenticates");
}

/// relink-6: the undo keeps a key paused that the holder never rotated,
/// since its value is the departed person's.
#[tokio::test]
async fn a_declined_sole_admin_enable_returns_an_unrotated_key_paused() {
    let (r, key) = sole().await;
    r.disable("alice", "rhea", None).await.expect("disabled");
    let enabled = r
        .enable("alice", "rhea", None, true)
        .await
        .expect("enabled");
    let back = enabled.relink_back[0].act_id;
    let rhea = r.session("rhea", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&rhea), back)
        .await
        .expect("rhea accepts");
    let act = r.last_act("enable_user").await;
    let alice = r.session("alice", Capacity::Admin).await;
    r.app
        .decline_admin_act(Bearer::Session(&alice), act.act_id, Some("too soon"))
        .await
        .expect("declined");
    let record = r.key(key.key_id).await;
    assert_eq!(root_of(&record), Some(root(&r, "alice").await));
    assert_eq!(
        record.suspended.map(|s| s.cause),
        Some(SuspensionCause::Relink),
        "paused until alice rotates it"
    );
}

/// relink-7: a user key issued through a covered key while the re-link
/// waits changes only the uncounted list, so the successor's acceptance
/// still takes it.
#[tokio::test]
async fn issuing_a_user_key_under_a_covered_key_no_longer_blocks_the_acceptance() {
    let (r, key) = two().await;
    r.disable("alice", "rhea", Some("sam"))
        .await
        .expect("disabled");
    let relink = r.last_act("relink_keys").await;
    user_key_through(&r, key.key_id, "sam").await;
    let sam = r.session("sam", Capacity::Web).await;
    r.app
        .accept_relink(Bearer::Session(&sam), relink.act_id)
        .await
        .expect("sam accepts");
    let bob = r.session("bob", Capacity::Admin).await;
    let done = r
        .app
        .confirm_admin_act(Bearer::Session(&bob), relink.act_id, Some("sam"))
        .await
        .expect("bob confirms");
    assert_eq!(done.state, AdminActState::Confirmed);
}
