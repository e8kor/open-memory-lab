//! Workspace releases (ADR-0085 d1-d4, d9, d10; D3; the `same_user_only`
//! amendment of 2026-11-18; #414, #489): one person cuts a candidate named
//! by an id, another publishes it and binds its label, and a withdrawal
//! that loosens a guardrail alerts until a third act acknowledges it.

mod counted;

use oml_app::App;
use oml_app::domain::access::Covers;
use oml_app::domain::guardrail::Severity;
use oml_app::domain::in_progress::WorkspaceMode;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::release::{ReleaseRefusal, ReleaseState};
use oml_app::domain::{MemoryKind, Role, UsedBy};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::types::{
    AppError, BootstrapRequest, BootstrapResult, GrantRequest, IssueKeyRequest, IssuedKey,
    SubmitRequest, SupersedeRequest, Verdict,
};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

const TEST_SEED: [u8; 32] = [7; 32];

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
        "rel-key-{}",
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

fn submit(idem: &str, body: &str, node: &str, kind: MemoryKind) -> SubmitRequest {
    SubmitRequest {
        on_similar: Default::default(),
        anchor: None,
        origin: None,
        idempotency_key: idem.to_owned(),
        claim_key: Some(format!("claim-{idem}")),
        verb: None,
        kind,
        body: body.to_owned(),
        workspace: Some(by_name(node)),
        derives_from: Vec::new(),
        severity: (kind == MemoryKind::Guardrail).then_some(Severity::Never),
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
    alice: IssuedKey,
    bob: IssuedKey,
    carol: IssuedKey,
    writer: IssuedKey,
}

impl Rig {
    fn admin(&self) -> &str {
        self.boot.admin_key.value.as_str()
    }

    async fn written(&self, idem: &str, node: &str, kind: MemoryKind) -> Uuid {
        self.app
            .submit_memory(
                self.writer.value.as_str(),
                &submit(idem, &format!("the team keeps {idem} in mind"), node, kind),
            )
            .await
            .expect("submit")
            .receipt
            .memory_id
    }

    async fn approve(&self, id: Uuid) {
        self.app
            .post_verdict(self.carol.value.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
    }

    async fn approved(&self, idem: &str, node: &str, kind: MemoryKind) -> Uuid {
        let id = self.written(idem, node, kind).await;
        self.approve(id).await;
        id
    }

    async fn retire(&self, idem: &str, target: Uuid) {
        let receipt = self
            .app
            .supersede(
                self.writer.value.as_str(),
                &SupersedeRequest {
                    idempotency_key: idem.to_owned(),
                    on_similar: Default::default(),
                    target_id: target,
                    body: "no longer binding".to_owned(),
                    kind: None,
                    retirement: true,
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
            .expect("a retirement")
            .receipt;
        self.approve(receipt.memory_id).await;
    }

    async fn cut(&self, by: &IssuedKey) -> Uuid {
        self.app
            .propose_release(by.value.as_str(), by_name("team"))
            .await
            .expect("a candidate")
            .record
            .release_id
    }

    async fn publish(&self, by: &IssuedKey, id: Uuid, label: &str) -> Result<(), AppError> {
        self.app
            .publish_release(by.value.as_str(), by_name("team"), id, label)
            .await
            .map(|_| ())
    }
}

/// A tenant with `team` under `universe`, three persons' reviewer keys on
/// it (alice, bob and carol, each linked to their person) and an agent
/// writer.
async fn rig() -> Rig {
    let store = MemStore::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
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
    let admin = boot.admin_key.value.clone();
    app.create_workspace(
        admin.as_str(),
        &name("team"),
        Some(by_name("universe")),
        None,
    )
    .await
    .expect("team");
    let reviewer = |principal: &'static str| {
        let app = &app;
        let admin = admin.clone();
        async move {
            let key = app
                .issue_key_with_reason(
                    admin.as_str(),
                    &key_req(
                        Role::Reviewer,
                        UsedBy::Person,
                        principal,
                        vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
                    ),
                    Some("a reviewer"),
                )
                .await
                .expect("issued");
            counted::link_to(app, admin.as_str(), key.key_id, principal).await;
            key
        }
    };
    let alice = reviewer("alice").await;
    let bob = reviewer("bob").await;
    let carol = reviewer("carol").await;
    let writer = app
        .issue_key_with_reason(
            admin.as_str(),
            &key_req(
                Role::Contributor,
                UsedBy::Agent,
                "will",
                vec![grant("team", Role::Reader), grant("team", Role::Submitter)],
            ),
            Some("a contributor key"),
        )
        .await
        .expect("a contributor key");
    Rig {
        app,
        store,
        boot,
        alice,
        bob,
        carol,
        writer,
    }
}

fn refusal(err: &AppError) -> Option<ReleaseRefusal> {
    match err {
        AppError::ReleaseRefused { reason, .. } => Some(*reason),
        _ => None,
    }
}

#[tokio::test]
async fn the_proposer_person_cannot_publish_their_own_release() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    let err = r.publish(&r.alice, id, "1.0.0").await.unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
    for key in [r.admin(), r.writer.value.as_str()] {
        let err = r
            .app
            .propose_release(key, by_name("team"))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
        let err = r
            .app
            .publish_release(key, by_name("team"), id, "1.0.0")
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    }
    r.publish(&r.bob, id, "1.0.0").await.expect("bob publishes");
    let read = r
        .app
        .read_release(r.writer.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("an agent reads the published release by its label");
    assert_eq!(read.record.state, ReleaseState::Published);
    assert_eq!(read.gates["tests"], "not_built");
    assert_eq!(read.gates["impact"], "not_built");
}

#[tokio::test]
async fn a_cut_across_an_in_progress_boundary_is_refused_crosses_in_progress() {
    let r = rig().await;
    r.app
        .create_workspace(r.admin(), &name("draft"), Some(by_name("team")), None)
        .await
        .expect("draft");
    r.app
        .set_workspace_mode(
            r.alice.value.as_str(),
            by_name("draft"),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("draft in progress");
    let err = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .unwrap_err();
    assert_eq!(
        refusal(&err),
        Some(ReleaseRefusal::CrossesInProgress),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_cut_in_a_user_root_is_refused_user_root() {
    let r = rig().await;
    counted::entry_of(&r.app, r.admin(), "dora", false).await;
    let dora = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &IssueKeyRequest {
                user: Some(name("dora")),
                ..key_req(
                    Role::Reviewer,
                    UsedBy::Person,
                    "dora",
                    vec![grant("dora", Role::Reviewer), grant("dora", Role::Reader)],
                )
            },
            Some("dora's own key"),
        )
        .await
        .expect("dora's key");
    let err = r
        .app
        .propose_release(dora.value.as_str(), by_name("dora"))
        .await
        .unwrap_err();
    assert_eq!(refusal(&err), Some(ReleaseRefusal::UserRoot), "{err:?}");
}

#[tokio::test]
async fn a_breaking_release_without_a_major_label_is_refused_label_not_major() {
    let r = rig().await;
    let guard = r.approved("g", "team", MemoryKind::Guardrail).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    r.retire("g-retire", guard).await;
    let breaking = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("a breaking candidate");
    assert_eq!(breaking.record.breaking.len(), 1, "the retired guardrail");
    let id = breaking.record.release_id;
    let err = r.publish(&r.bob, id, "1.1.0").await.unwrap_err();
    assert_eq!(
        refusal(&err),
        Some(ReleaseRefusal::LabelNotMajor),
        "{err:?}"
    );
    let still = r
        .app
        .read_release(r.bob.value.as_str(), by_name("team"), &id.to_string())
        .await
        .expect("read");
    assert_eq!(still.record.state, ReleaseState::Proposed);
    assert_eq!(still.record.label, None);
    r.publish(&r.bob, id, "2.0.0").await.expect("2.0.0");
}

#[tokio::test]
async fn a_refused_candidate_never_uses_a_label() {
    let r = rig().await;
    let guard = r.approved("g", "team", MemoryKind::Guardrail).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    let plain = r.cut(&r.alice).await;
    r.retire("g-retire", guard).await;
    let breaking = r.cut(&r.alice).await;
    let err = r.publish(&r.bob, breaking, "1.1.0").await.unwrap_err();
    assert_eq!(
        refusal(&err),
        Some(ReleaseRefusal::LabelNotMajor),
        "{err:?}"
    );
    r.publish(&r.bob, plain, "1.1.0")
        .await
        .expect("the refused publish left 1.1.0 unused");
}

#[tokio::test]
async fn the_manifest_never_lists_a_held_or_rejected_version() {
    let r = rig().await;
    let promoted = r.approved("a", "team", MemoryKind::Memory).await;
    let held = r.written("b", "team", MemoryKind::Memory).await;
    let rejected = r.written("c", "team", MemoryKind::Memory).await;
    r.app
        .post_verdict(
            r.carol.value.as_str(),
            rejected,
            Verdict::Reject,
            Some("not so"),
        )
        .await
        .expect("reject");
    let view = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("a candidate");
    let ids: Vec<Uuid> = view.members.iter().map(|m| m.memory_id).collect();
    assert_eq!(ids, vec![promoted]);
    assert!(!ids.contains(&held) && !ids.contains(&rejected));
    assert_eq!(view.record.label, None, "a candidate holds no label");
}

#[tokio::test]
async fn withdrawing_a_release_that_drops_a_guardrail_raises_an_alert_until_acknowledged() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    r.approved("g", "team", MemoryKind::Guardrail).await;
    let second = r.cut(&r.alice).await;
    r.publish(&r.bob, second, "1.1.0").await.expect("1.1.0");
    let withdrawn = r
        .app
        .withdraw_release(
            r.alice.value.as_str(),
            by_name("team"),
            second,
            Some("a bad rule"),
        )
        .await
        .expect("withdrawn by one person");
    assert!(withdrawn.loosens_guardrail);
    assert!(withdrawn.awaits_acknowledgement());
    use oml_app::ports::JournalStore as _;
    let latest = r
        .store
        .latest_published(r.boot.tenant_id, withdrawn.workspace_id)
        .await
        .expect("read")
        .map(|l| l.release_id);
    assert_eq!(latest, Some(first), "latest readers return to 1.0.0");
    let err = r
        .app
        .acknowledge_release_withdrawal(r.alice.value.as_str(), by_name("team"), second)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
    let acknowledged = r
        .app
        .acknowledge_release_withdrawal(r.bob.value.as_str(), by_name("team"), second)
        .await
        .expect("another person acknowledges");
    assert!(!acknowledged.awaits_acknowledgement());
}

/// A member whose only approving verdict is marked `same_user`, as a fix
/// the author's own person confirmed under development rules leaves it
/// (ADR-0089 d8), refuses the cut, naming the member.
#[tokio::test]
async fn a_cut_refuses_a_member_whose_only_verdict_is_same_user() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.approved("own", "team", MemoryKind::Memory).await;
    r.store.mark_approval_same_user(r.boot.tenant_id, id);
    let err = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .unwrap_err();
    assert_eq!(refusal(&err), Some(ReleaseRefusal::SameUserOnly), "{err:?}");
    assert!(
        matches!(&err, AppError::ReleaseRefused { members, .. } if members == &vec![id]),
        "{err:?}"
    );
}

/// A cut reads the chain head before the subtree, so a promotion committed
/// between its reads is in the manifest and the chain check holds
/// (ADR-0097 d2; #539's lesson for every new act).
#[tokio::test]
async fn a_cut_sent_while_a_member_is_promoted_lists_the_promotion() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let held = r.written("b", "team", MemoryKind::Memory).await;
    let racing = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let carol = r.carol.value.clone();
    r.store.before_next_head_read(async move {
        racing
            .post_verdict(carol.as_str(), held, Verdict::Approve, None)
            .await
            .expect("an approval between the cut's reads");
    });
    let view = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("a candidate");
    assert!(view.members.iter().any(|m| m.memory_id == held));
}
