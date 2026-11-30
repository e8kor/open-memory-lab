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

// ---- #414 d13: the admin release read and the release rollback fixes
// (ADR-0085 d13; ADR-0089 d2, d6, d8; A2 and A3 of 2026-11-30).

/// The tenant's admin, `ops`, acting through an admin console session, as
/// every fix needs an admin key counting as a person (ADR-0089 d1).
async fn ops(r: &Rig) -> oml_app::app::Caller {
    let entry = counted::entry_of(&r.app, r.admin(), "ops", true).await;
    counted::session_of(&r.app, &entry, oml_app::app::Capacity::Admin).await
}

fn release_fix(act: oml_app::types::FixAct, target: Uuid) -> oml_app::app::FixRequest {
    oml_app::app::FixRequest {
        act,
        target,
        reason: "ticket 77: the release serves a bad rule".to_owned(),
        body: None,
        title: None,
    }
}

/// Two published releases of `team`, the second adding a guardrail.
async fn two_releases(r: &Rig) -> (Uuid, Uuid) {
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    r.approved("g", "team", MemoryKind::Guardrail).await;
    let second = r.cut(&r.alice).await;
    r.publish(&r.bob, second, "1.1.0").await.expect("1.1.0");
    (first, second)
}

async fn latest_of(r: &Rig, workspace_id: Uuid) -> Option<Uuid> {
    use oml_app::ports::JournalStore as _;
    r.store
        .latest_published(r.boot.tenant_id, workspace_id)
        .await
        .expect("read")
        .map(|l| l.release_id)
}

#[tokio::test]
async fn an_admin_release_withdraw_serves_at_once_and_a_person_confirming_it_acknowledges_the_alert()
 {
    use oml_app::types::{Bearer, FixAct, FixState};
    let r = rig().await;
    let (first, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let outcome = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseWithdraw, second),
        )
        .await
        .expect("the withdraw fix");
    let fix = outcome.fix().expect("a fix").clone();
    assert_eq!(fix.act, FixAct::ReleaseWithdraw);
    assert_eq!(fix.target_id, second);
    assert!(fix.loosens_guardrail, "1.0.0 lacks the guardrail");
    assert!(fix.claim_key.is_empty(), "a release fix names no claim");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.1.0")
        .await
        .expect("the release");
    assert_eq!(view.record.state, ReleaseState::Withdrawn, "served at once");
    assert!(view.record.awaits_acknowledgement());
    assert_eq!(latest_of(&r, view.record.workspace_id).await, Some(first));
    let confirmed = r
        .app
        .confirm_fix(r.carol.value.as_str(), fix.fix_id)
        .await
        .expect("another person confirms");
    assert_eq!(confirmed.state, FixState::Confirmed);
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.1.0")
        .await
        .expect("the release");
    assert!(
        !view.record.awaits_acknowledgement(),
        "the confirmation acknowledged the loosening withdrawal"
    );
}

#[tokio::test]
async fn an_admin_repoint_serves_the_earlier_release_marked_admin_fix_until_a_person_publishes() {
    use oml_app::domain::release::LatestBy;
    use oml_app::types::{Bearer, FixAct, FixState};
    let r = rig().await;
    let (first, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let fix = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseRepoint, first),
        )
        .await
        .expect("the re-point fix")
        .fix()
        .expect("a fix")
        .clone();
    assert!(fix.loosens_guardrail, "1.0.0 lacks 1.1.0's guardrail");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("1.0.0");
    assert_eq!(view.latest_by, Some(LatestBy::AdminFix));
    assert_eq!(latest_of(&r, view.record.workspace_id).await, Some(first));
    let still = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.1.0")
        .await
        .expect("1.1.0");
    assert_eq!(
        still.record.state,
        ReleaseState::Published,
        "nothing withdrawn"
    );
    assert_eq!(still.latest_by, None);
    let _ = second;
    r.approved("b", "team", MemoryKind::Memory).await;
    let third = r.cut(&r.alice).await;
    r.publish(&r.bob, third, "1.2.0").await.expect("1.2.0");
    assert_eq!(
        latest_of(&r, view.record.workspace_id).await,
        Some(third),
        "a person's next publish ends the re-point"
    );
    let settled = r
        .app
        .admin_fixes(r.admin(), false)
        .await
        .expect("fixes")
        .into_iter()
        .find(|f| f.fix_id == fix.fix_id)
        .expect("the fix");
    assert_eq!(
        settled.state,
        FixState::Superseded,
        "the publish settles it"
    );
    assert_eq!(settled.superseded_by, Some(third));
}

#[tokio::test]
async fn reverting_a_repoint_ends_it_and_reverting_a_withdraw_publishes_the_release_again() {
    use oml_app::types::{Bearer, FixAct, FixState};
    let r = rig().await;
    let (first, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let repoint = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseRepoint, first),
        )
        .await
        .expect("re-point")
        .fix()
        .expect("a fix")
        .clone();
    let reverted = r
        .app
        .revert_fix(r.carol.value.as_str(), repoint.fix_id)
        .await
        .expect("reverted");
    assert_eq!(reverted.state, FixState::Reverted);
    let workspace_id = repoint.workspace_id;
    assert_eq!(latest_of(&r, workspace_id).await, Some(second));
    let withdraw = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseWithdraw, second),
        )
        .await
        .expect("withdraw")
        .fix()
        .expect("a fix")
        .clone();
    assert_eq!(latest_of(&r, workspace_id).await, Some(first));
    r.app
        .revert_fix(r.carol.value.as_str(), withdraw.fix_id)
        .await
        .expect("reverted");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.1.0")
        .await
        .expect("1.1.0");
    assert_eq!(
        view.record.state,
        ReleaseState::Published,
        "published again"
    );
    assert!(!view.record.awaits_acknowledgement());
    assert_eq!(latest_of(&r, workspace_id).await, Some(second));
}

#[tokio::test]
async fn reverting_a_withdraw_after_a_later_publish_is_fix_superseded() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let (_, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let withdraw = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseWithdraw, second),
        )
        .await
        .expect("withdraw")
        .fix()
        .expect("a fix")
        .clone();
    r.approved("c", "team", MemoryKind::Memory).await;
    let third = r.cut(&r.alice).await;
    r.publish(&r.bob, third, "2.0.0").await.expect("2.0.0");
    let err = r
        .app
        .revert_fix(r.carol.value.as_str(), withdraw.fix_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::FixSuperseded), "{err:?}");
}

#[tokio::test]
async fn a_repoint_to_a_release_that_is_not_earlier_is_refused_not_earlier() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let (_, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let err = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseRepoint, second),
        )
        .await
        .unwrap_err();
    assert_eq!(refusal(&err), Some(ReleaseRefusal::NotEarlier), "{err:?}");
}

/// A release fix reads the chain head before the release it decides
/// from, so a person's withdrawal committed between the two is seen and
/// the fix is refused `state` (ADR-0097 d2; #539).
#[tokio::test]
async fn an_admin_withdraw_sent_while_a_person_withdraws_is_refused_state() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let (_, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let racing = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let alice = r.alice.value.clone();
    r.store.before_next_head_read(async move {
        racing
            .withdraw_release(alice.as_str(), by_name("team"), second, Some("racing"))
            .await
            .expect("a person's withdrawal between the fix's reads");
    });
    let err = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseWithdraw, second),
        )
        .await
        .unwrap_err();
    assert_eq!(refusal(&err), Some(ReleaseRefusal::State), "{err:?}");
}

#[tokio::test]
async fn an_admin_release_read_needs_a_reason_and_is_journalled_without_an_investigation() {
    use oml_app::ports::JournalStore as _;
    use oml_app::types::Bearer;
    let r = rig().await;
    let (first, _) = two_releases(&r).await;
    let ops = ops(&r).await;
    let err = r
        .app
        .admin_read_release(Bearer::Session(&ops), first, None)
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
    let view = r
        .app
        .admin_read_release(Bearer::Session(&ops), first, Some("ticket 77"))
        .await
        .expect("the admin read");
    assert_eq!(view.record.release_id, first);
    let listed = r
        .app
        .admin_releases(Bearer::Session(&ops), None, None, Some("ticket 77"))
        .await
        .expect("the admin list");
    assert_eq!(listed.len(), 2);
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 100_000)
        .await
        .expect("read");
    let head = events.last().expect("a head");
    assert_eq!(head.envelope.event_type, "memory.admin_read");
    assert_eq!(head.envelope.payload["reason"], "ticket 77");
    assert!(head.envelope.payload["investigation_id"].is_null());
    let err = r
        .app
        .admin_read_release(r.alice.value.as_str(), first, Some("ticket 77"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

// ---- #416: consumers, notes and the change set, and restore --to
// (ADR-0085 d8, d10, d11; decisions 5 and 13 of 2026-11-29).

async fn changed(r: &Rig, idem: &str, target: Uuid, body: &str) -> Uuid {
    let id = r
        .app
        .supersede(
            r.writer.value.as_str(),
            &SupersedeRequest {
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
            },
        )
        .await
        .expect("a supersession")
        .receipt
        .memory_id;
    r.approve(id).await;
    id
}

#[tokio::test]
async fn consumers_names_keys_only_to_an_admin_key() {
    let r = rig().await;
    let person = r
        .app
        .consumers(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("a reviewer person reads the counts");
    assert!(
        person.keys.is_none(),
        "a person is shown counts, never names"
    );
    let total = person.by_binding.tip + person.by_binding.latest + person.by_binding.pin;
    assert_eq!(total, 4, "alice, bob, carol and the writer read team");
    assert_eq!(
        person.via_public,
        oml_app::app::BindingCounts::default(),
        "team is not public"
    );
    let admin = r
        .app
        .consumers(r.admin(), by_name("team"))
        .await
        .expect("the admin reads names");
    let keys = admin.keys.expect("names for an admin");
    assert!(
        keys.iter()
            .any(|k| k.key_id == r.alice.key_id && k.name.is_some()),
        "{keys:?}"
    );
    let err = r
        .app
        .consumers(r.writer.value.as_str(), by_name("team"))
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
}

#[tokio::test]
async fn the_notes_name_each_added_changed_and_dropped_key_with_its_breaking_flag_and_line_diff() {
    use oml_app::domain::release::NoteChange;
    let r = rig().await;
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let g = r.approved("g", "team", MemoryKind::Guardrail).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    changed(&r, "a2", a, "the team keeps a in mind\nand one more line").await;
    r.retire("g-gone", g).await;
    r.approved("b", "team", MemoryKind::Memory).await;
    let second = r.cut(&r.alice).await;
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), &second.to_string())
        .await
        .expect("the candidate");
    let notes = view.notes.expect("notes on read");
    assert_eq!(notes.baseline.map(|b| b.0), Some(first));
    let change = |key: &str| {
        notes
            .items
            .iter()
            .find(|i| i.item.claim_key == format!("claim-{key}"))
            .unwrap_or_else(|| panic!("{key} in the notes"))
            .clone()
    };
    let a = change("a");
    assert_eq!(a.item.change, NoteChange::Changed);
    assert!(!a.item.breaking);
    assert!(
        a.diff.iter().any(|l| l == "+and one more line"),
        "{:?}",
        a.diff
    );
    let g = change("g");
    assert_eq!(g.item.change, NoteChange::Retired);
    assert!(g.item.breaking, "a retired guardrail breaks");
    assert_eq!(change("b").item.change, NoteChange::Added);
}

#[tokio::test]
async fn restore_to_a_label_writes_held_supersessions_and_retirements_only() {
    use oml_app::domain::MemoryStatus;
    use oml_app::ports::JournalStore as _;
    let r = rig().await;
    let dave = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reviewer,
                UsedBy::Person,
                "dave",
                vec![grant("team", Role::Reader), grant("team", Role::Reviewer)],
            ),
            Some("a person's reviewer key, which supersedes others' claims"),
        )
        .await
        .expect("dave");
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    let a2 = changed(&r, "a2", a, "a changed text").await;
    let b = r.approved("b", "team", MemoryKind::Memory).await;
    let done = r
        .app
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("restored");
    assert_eq!(done.len(), 2, "{done:?}");
    for d in &done {
        let id = d.artifact_id.expect("a write");
        let m = r
            .store
            .memory(r.boot.tenant_id, id)
            .await
            .expect("read")
            .expect("held");
        assert_eq!(m.status, MemoryStatus::Held, "{d:?}");
        assert_eq!(m.author_key_id, dave.key_id, "the caller's own write");
        match d.action {
            "superseded" => assert_eq!(m.body, "the team keeps a in mind"),
            "retired" => assert!(m.retirement),
            other => panic!("{other}"),
        }
    }
    for id in [a2, b] {
        let m = r
            .store
            .memory(r.boot.tenant_id, id)
            .await
            .expect("read")
            .expect("held");
        assert_eq!(m.status, MemoryStatus::Promoted, "nothing served changes");
    }
}

// ---- #420: the gates recorded against the digest (ADR-0086 d6; decision 1
// of 2026-11-29).

#[tokio::test]
async fn a_publish_records_tests_and_impact_not_built_against_the_candidate_digest() {
    use oml_app::ports::JournalStore as _;
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    let gates = r
        .store
        .release_gates(r.boot.tenant_id, id)
        .await
        .expect("read");
    let names: Vec<&str> = gates.iter().map(|g| g.gate.as_str()).collect();
    assert_eq!(
        names,
        vec!["scan", "review"],
        "a proposal records gates 1 and 2"
    );
    r.publish(&r.bob, id, "1.0.0").await.expect("1.0.0");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("1.0.0");
    let gates = r
        .store
        .release_gates(r.boot.tenant_id, id)
        .await
        .expect("read");
    assert!(
        gates
            .iter()
            .all(|g| g.manifest_digest == view.record.manifest_digest)
    );
    assert_eq!(view.gates["tests"], "not_built");
    assert_eq!(view.gates["impact"], "not_built");
    assert_eq!(view.gates["publish"], "passed");
}

#[tokio::test]
async fn the_proposer_person_cannot_override_a_gate() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    let err = r
        .app
        .override_gate(r.alice.value.as_str(), by_name("team"), id, "tests")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    let err = r
        .app
        .override_gate(r.writer.value.as_str(), by_name("team"), id, "tests")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    for gate in ["scan", "review", "tests", "impact"] {
        let err = r
            .app
            .override_gate(r.bob.value.as_str(), by_name("team"), id, gate)
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::AdminField { field: "gate", .. }),
            "{gate}: {err:?}"
        );
    }
}

/// A member an admin's edit fix overlays reads `degraded`, as a retire
/// fix's does (ADR-0089 d5; B10 of 2026-11-30).
#[tokio::test]
async fn a_member_an_admin_edit_fix_overlays_reads_degraded() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    let ops = ops(&r).await;
    r.app
        .admin_fix(
            Bearer::Session(&ops),
            &oml_app::app::FixRequest {
                act: FixAct::Edit,
                target: a,
                reason: "ticket 79: the text is wrong".to_owned(),
                body: Some("the team keeps a, corrected".to_owned()),
                title: None,
            },
        )
        .await
        .expect("an edit fix");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("1.0.0");
    assert_eq!(view.degraded, vec![a]);
}

/// The release groups of To do (ADR-0083 d11; A4 of 2026-11-30; #417).
async fn todo_of(r: &Rig, who: &IssuedKey) -> oml_app::app::ReleaseTodo {
    r.app
        .release_todo(who.value.as_str(), None)
        .await
        .expect("the release lists")
}

#[tokio::test]
async fn releases_to_ratify_never_lists_the_person_own_proposal() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    assert!(
        todo_of(&r, &r.alice).await.ratify.is_empty(),
        "the proposer's own candidate is never listed to them"
    );
    let bob = todo_of(&r, &r.bob).await;
    assert_eq!(
        bob.ratify.iter().map(|x| x.release_id).collect::<Vec<_>>(),
        vec![id]
    );
    assert!(bob.paths.get(&bob.ratify[0].workspace_id).is_some());
    r.publish(&r.bob, id, "1.0.0").await.expect("published");
    assert!(todo_of(&r, &r.carol).await.ratify.is_empty(), "published");
}

#[tokio::test]
async fn a_loosening_withdrawal_is_an_alert_to_every_reviewer_but_its_withdrawer() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    r.approved("g", "team", MemoryKind::Guardrail).await;
    let second = r.cut(&r.alice).await;
    r.publish(&r.bob, second, "1.1.0").await.expect("1.1.0");
    r.app
        .withdraw_release(
            r.alice.value.as_str(),
            by_name("team"),
            second,
            Some("a bad rule"),
        )
        .await
        .expect("withdrawn");
    assert!(todo_of(&r, &r.alice).await.withdrawals.is_empty());
    assert_eq!(todo_of(&r, &r.bob).await.withdrawals.len(), 1);
    r.app
        .acknowledge_release_withdrawal(r.bob.value.as_str(), by_name("team"), second)
        .await
        .expect("acknowledged");
    assert!(todo_of(&r, &r.carol).await.withdrawals.is_empty());
}

#[tokio::test]
async fn approved_not_in_a_release_counts_the_tips_no_published_release_or_candidate_carries() {
    let r = rig().await;
    // An open workspace with no release lists nothing (decision 14 lists
    // only the protected or frozen ones without a release).
    r.approved("a", "team", MemoryKind::Memory).await;
    assert!(todo_of(&r, &r.carol).await.unreleased.is_empty());
    let id = r.cut(&r.alice).await;
    r.publish(&r.bob, id, "1.0.0").await.expect("1.0.0");
    assert!(
        todo_of(&r, &r.carol).await.unreleased.is_empty(),
        "all released"
    );
    r.approved("b", "team", MemoryKind::Memory).await;
    r.approved("c", "team", MemoryKind::Memory).await;
    let rows = todo_of(&r, &r.carol).await.unreleased;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].approved_not_released, 2);
    assert!(rows[0].published);
    // A candidate carries them: the row leaves.
    r.cut(&r.alice).await;
    assert!(todo_of(&r, &r.carol).await.unreleased.is_empty());
}

#[tokio::test]
async fn a_protected_workspace_with_approved_content_and_no_release_is_listed_with_every_tip() {
    // Decision 14 of 2026-11-29: its `latest` readers are refused (D2) until
    // someone cuts and publishes.
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    r.approved("b", "team", MemoryKind::Memory).await;
    let proposal = r
        .app
        .propose_transition(
            r.admin(),
            by_name("team"),
            oml_app::domain::WorkspaceStatus::Protected,
        )
        .await
        .expect("propose protected");
    r.app
        .ratify_transition(
            r.alice.value.as_str(),
            by_name("team"),
            proposal.transition_id,
        )
        .await
        .expect("ratify protected");
    let rows = todo_of(&r, &r.carol).await.unreleased;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].approved_not_released, 2);
    assert!(!rows[0].published);
}
