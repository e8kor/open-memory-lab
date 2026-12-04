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
    assert_eq!(read.gates["tests"], "off", "no suite");
    assert_eq!(read.gates["impact"], "passed");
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
    // The breaking item blocks the impact gate until a ratifier
    // acknowledges it (ADR-0087 d7).
    let err = r.publish(&r.bob, id, "2.0.0").await.unwrap_err();
    assert!(matches!(err, AppError::GatesNotCleared { .. }), "{err:?}");
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let finding = report.report["blocking"][0]
        .as_str()
        .expect("the breaking finding")
        .to_owned();
    assert!(finding.starts_with("breaking:"), "{finding}");
    r.app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            id,
            "impact",
            "the guardrail is retired on purpose",
            (None, Some(finding.as_str())),
        )
        .await
        .expect("bob acknowledges it");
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
    let done = without_notes_skip(done);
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

/// A person's reviewer key on `team` that supersedes others' claims.
async fn dave(r: &Rig) -> IssuedKey {
    r.app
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
        .expect("dave")
}

/// The held versions `who` authored in the tenant.
async fn held_writes_of(r: &Rig, who: &IssuedKey) -> usize {
    use oml_app::domain::MemoryStatus;
    use oml_app::ports::JournalStore as _;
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
        .expect("read")
        .iter()
        .filter(|m| m.status == MemoryStatus::Held && m.author_key_id == who.key_id)
        .count()
}

#[tokio::test]
async fn restore_carries_a_guardrails_severity_and_a_skills_object_back_to_the_release() {
    use oml_app::ports::JournalStore as _;
    let r = rig().await;
    let dave = dave(&r).await;
    let g = r.approved("g", "team", MemoryKind::Guardrail).await;
    let s = skill_at(&r, "s", "team", "deploy").await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    // The guardrail loosens to `should` and the skill's text changes.
    let loosened = r
        .app
        .supersede(
            r.writer.value.as_str(),
            &SupersedeRequest {
                idempotency_key: "g-should".to_owned(),
                on_similar: Default::default(),
                target_id: g,
                body: "the team keeps g in mind".to_owned(),
                kind: None,
                retirement: false,
                derives_from: Vec::new(),
                reason: None,
                workspace: None,
                refuse_vocabulary_target: false,
                severity: Some(Severity::Should),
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
        .expect("a loosening")
        .receipt
        .memory_id;
    r.approve(loosened).await;
    let rewritten = r
        .app
        .supersede(
            r.writer.value.as_str(),
            &SupersedeRequest {
                idempotency_key: "s-2".to_owned(),
                on_similar: Default::default(),
                target_id: s,
                body: "Run the deploy script twice.".to_owned(),
                kind: None,
                retirement: false,
                derives_from: Vec::new(),
                reason: None,
                workspace: None,
                refuse_vocabulary_target: false,
                severity: None,
                rule: None,
                kind_fields: Some(oml_app::types::KindFields::Skill {
                    name: "deploy".to_owned(),
                    description: "Deploy the service and check it.".to_owned(),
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
        .expect("a skill change")
        .receipt
        .memory_id;
    r.approve(rewritten).await;
    let done = r
        .app
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("a guardrail and a skill restore");
    let done = without_notes_skip(done);
    assert_eq!(done.len(), 2, "{done:?}");
    for d in &done {
        assert_eq!(d.action, "superseded", "{d:?}");
        let m = r
            .store
            .memory(r.boot.tenant_id, d.artifact_id.expect("a write"))
            .await
            .expect("read")
            .expect("held");
        match m.kind {
            MemoryKind::Guardrail => assert_eq!(
                m.guardrail.as_ref().map(|g| g.severity),
                Some(Severity::Never),
                "the release's severity"
            ),
            MemoryKind::Skill => {
                assert_eq!(m.body, "Run the deploy script.");
                assert!(
                    matches!(m.kind_fields.as_deref(), Some(oml_app::types::KindFields::Skill { name, .. }) if name == "deploy"),
                    "{:?}",
                    m.kind_fields
                );
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_restore_with_one_refused_write_writes_none_of_them() {
    use oml_app::domain::ladder::WorkspaceStatus;
    let r = rig().await;
    let dave = dave(&r).await;
    r.app
        .create_workspace(r.admin(), &name("sub"), Some(by_name("team")), None)
        .await
        .expect("sub");
    // team's supersession is planned before sub's retirement, which the
    // frozen workspace refuses.
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    changed(&r, "a2", a, "a changed text").await;
    r.approved("z", "sub", MemoryKind::Memory).await;
    for to in [WorkspaceStatus::Protected, WorkspaceStatus::Frozen] {
        let proposal = r
            .app
            .propose_transition(r.admin(), by_name("sub"), to)
            .await
            .expect("propose");
        r.app
            .ratify_transition(
                r.alice.value.as_str(),
                by_name("sub"),
                proposal.transition_id,
            )
            .await
            .expect("ratify");
    }
    let err = r
        .app
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::WorkspaceFrozen { .. }), "{err:?}");
    assert_eq!(
        held_writes_of(&r, &dave).await,
        0,
        "team's restore is not written either"
    );
}

// ---- #420: the gates recorded against the digest (ADR-0086 d6; decisions
// 1 and 15 of 2026-11-29; A7 of 2026-11-30).

#[tokio::test]
async fn a_publish_with_no_suite_records_tests_off_and_impact_passed_against_the_digest() {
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
    assert_eq!(view.gates["tests"], "off", "no suite, so gate 3 is off");
    assert_eq!(
        view.gates["impact"], "passed",
        "the publisher's own report found nothing blocking"
    );
    assert_eq!(view.gates["publish"], "passed");
}

#[tokio::test]
async fn the_proposer_person_cannot_override_a_gate() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    let over = |key: &IssuedKey, gate: &'static str| {
        let (app, key) = (&r.app, key.value.clone());
        async move {
            app.override_gate(
                key.as_str(),
                by_name("team"),
                id,
                gate,
                "a reason",
                (Some("test/x"), None),
            )
            .await
            .unwrap_err()
        }
    };
    let err = over(&r.alice, "tests").await;
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    let err = over(&r.writer, "tests").await;
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    for gate in ["scan", "review", "publish", "tests"] {
        let err = over(&r.bob, gate).await;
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

// ---- #419: test cases the server runs under the caller's key (ADR-0086
// d1-d5; decision 15 of 2026-11-29).

fn case_req(idem: &str, node: &str, shape: &str, body: &str) -> SubmitRequest {
    SubmitRequest {
        claim_key: Some(format!("test/{idem}")),
        kind_fields: Some(oml_app::types::KindFields::Test {
            shape: oml_app::domain::claim_kinds::TestShape::parse(shape).expect("a shape"),
        }),
        severity: None,
        ..submit(idem, body, node, MemoryKind::Test)
    }
}

impl Rig {
    /// An approved test case `test/<idem>` of `shape` at `node`.
    async fn case(&self, idem: &str, node: &str, shape: &str, body: &str) -> Uuid {
        let id = self
            .app
            .submit_memory(
                self.writer.value.as_str(),
                &case_req(idem, node, shape, body),
            )
            .await
            .expect("a test case")
            .receipt
            .memory_id;
        self.approve(id).await;
        id
    }

    /// An approved memory under the claim key `key`, with `body`.
    async fn fact(&self, key: &str, node: &str, body: &str) -> Uuid {
        let id = self
            .app
            .submit_memory(
                self.writer.value.as_str(),
                &SubmitRequest {
                    claim_key: Some(key.to_owned()),
                    ..submit(key, body, node, MemoryKind::Memory)
                },
            )
            .await
            .expect("a memory")
            .receipt
            .memory_id;
        self.approve(id).await;
        id
    }

    async fn run(
        &self,
        by: &IssuedKey,
        node: &str,
        against: &str,
    ) -> Result<oml_app::types::TestRunRecord, AppError> {
        self.app
            .run_tests(by.value.as_str(), by_name(node), against)
            .await
    }
}

fn outcome_of<'a>(run: &'a oml_app::types::TestRunRecord, key: &str) -> &'a str {
    run.cases
        .iter()
        .find(|c| c.claim_key == key)
        .map_or("absent", |c| c.outcome.as_str())
}

#[tokio::test]
async fn a_recall_case_passes_and_fails_as_specified() {
    let r = rig().await;
    r.fact(
        "refund-runbook",
        "team",
        "the refund runbook lists each refund step",
    )
    .await;
    r.case(
        "finds-runbook",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#,
    )
    .await;
    r.case(
        "finds-nothing-else",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["no-such-key"],"within":3}"#,
    )
    .await;
    r.case(
        "keeps-it-out",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":[],"absent":["refund-runbook"],"within":3}"#,
    )
    .await;
    let run = r.run(&r.bob, "team", "tip").await.expect("a run");
    assert!(!run.gate, "a tip run is advisory");
    assert_eq!(outcome_of(&run, "test/finds-runbook"), "pass");
    assert_eq!(outcome_of(&run, "test/finds-nothing-else"), "fail");
    assert_eq!(outcome_of(&run, "test/keeps-it-out"), "fail");
    let read = r
        .app
        .read_test_run(r.bob.value.as_str(), by_name("team"), run.run_id)
        .await
        .expect("the run reads back to its own key");
    assert_eq!(read.cases, run.cases);
    assert!(
        matches!(
            r.app
                .read_test_run(r.carol.value.as_str(), by_name("team"), run.run_id)
                .await,
            Err(AppError::NotFound)
        ),
        "a tip run is its own key's alone (ADR-0086 d3)"
    );
}

#[tokio::test]
async fn a_test_case_body_is_its_shapes_json_object() {
    let r = rig().await;
    let err = r
        .app
        .submit_memory(
            r.writer.value.as_str(),
            &case_req("bad", "team", "recall", "query: runbook"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::KindField(f) if f.field == "/body"),
        "{err:?}"
    );
}

/// Counts every item a recall offers the telemetry port.
#[derive(Default)]
struct Offered(std::sync::Mutex<u64>);

impl oml_app::telemetry::Telemetry for Offered {
    fn offer(&self, _item: oml_app::telemetry::TelemetryItem) {
        *self.0.lock().expect("count") += 1;
    }

    fn flush(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }

    fn served(
        &self,
        _: Uuid,
        _: Uuid,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Option<oml_app::telemetry::ServedRecall>> {
        Box::pin(async { Ok(None) })
    }

    fn explicit_labels_today(
        &self,
        _: Uuid,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, u64> {
        Box::pin(async { Ok(0) })
    }

    fn events(
        &self,
        _: Uuid,
        _: Option<(oml_app::domain::EventTime, Uuid)>,
        _: u32,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Vec<oml_app::telemetry::StoredEvent>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn labelled_queries(
        &self,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Vec<oml_app::telemetry::LabelledQuery>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// Records every item the app offers the telemetry port.
#[derive(Default)]
struct Recorded(std::sync::Mutex<Vec<oml_app::telemetry::TelemetryItem>>);

impl oml_app::telemetry::Telemetry for Recorded {
    fn offer(&self, item: oml_app::telemetry::TelemetryItem) {
        self.0.lock().expect("items").push(item);
    }

    fn flush(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }

    fn served(
        &self,
        _: Uuid,
        _: Uuid,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Option<oml_app::telemetry::ServedRecall>> {
        Box::pin(async { Ok(None) })
    }

    fn explicit_labels_today(
        &self,
        _: Uuid,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, u64> {
        Box::pin(async { Ok(0) })
    }

    fn events(
        &self,
        _: Uuid,
        _: Option<(oml_app::domain::EventTime, Uuid)>,
        _: u32,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Vec<oml_app::telemetry::StoredEvent>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn labelled_queries(
        &self,
        _: Uuid,
    ) -> oml_app::telemetry::TelemetryFuture<'_, Vec<oml_app::telemetry::LabelledQuery>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// A restore's staged supersession labels the tip it replaced
/// `superseded` once its chain commits, as a supersession sent alone does
/// (ADR-0054 d5; ADR-0085 F1; the re-review's note on restore_once).
#[tokio::test]
async fn a_restores_staged_supersession_labels_the_tip_it_replaced() {
    let r = rig().await;
    let dave = dave(&r).await;
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    let tip = changed(&r, "a2", a, "a changed text").await;
    let recorded = std::sync::Arc::new(Recorded::default());
    let watched = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_telemetry(recorded.clone());
    let done = watched
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("a restore");
    let done = without_notes_skip(done);
    assert_eq!(done.len(), 1, "{done:?}");
    let items = recorded.0.lock().expect("items");
    assert!(
        items.iter().any(|i| matches!(
            i,
            oml_app::telemetry::TelemetryItem::Act(act)
                if act.artifact_id == tip
                    && act.key_id == dave.key_id
                    && act.label == oml_app::telemetry::Label::Superseded
        )),
        "{items:?}"
    );
}

/// What an observer was told of curator acts (ADR-0030 d5, d9).
#[derive(Default)]
struct Curations(std::sync::Mutex<Vec<&'static str>>);

impl oml_app::ports::RequestObserver for Curations {
    fn credential(&self, _key: Option<&oml_app::types::KeyRecord>, _connection: Option<Uuid>) {}

    fn workspace(&self, _workspace_id: Uuid) {}

    fn curation(&self, act: &'static str) {
        self.0.lock().expect("unpoisoned").push(act);
    }
}

/// A restore counts no curator act on `oml_curator_acts_total`: a person's
/// restore writes as that person, and a curator key, an agent's key (ADR-0030
/// d8), is refused the restore before any write, so the curator branch the
/// restore shares with a supersession sent alone is never reached from it
/// (ADR-0085 F1; ADR-0030 d5, d9; the re-review's note on restore_once).
#[tokio::test]
async fn a_restore_counts_no_curator_act_and_a_curator_key_is_refused_it() {
    use oml_app::domain::in_progress::KeyProfile;
    let r = rig().await;
    let dave = dave(&r).await;
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    changed(&r, "a2", a, "a changed text").await;
    let cora = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &IssueKeyRequest {
                profile: Some(KeyProfile::Curator),
                ..key_req(
                    Role::Reviewer,
                    UsedBy::Agent,
                    "cora",
                    vec![
                        grant("team", Role::Reader),
                        grant("team", Role::Submitter),
                        grant("team", Role::Reviewer),
                    ],
                )
            },
            Some("a curator"),
        )
        .await
        .expect("cora");
    let told = std::sync::Arc::new(Curations::default());
    let watched = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_observer(told.clone());
    let err = watched
        .restore_release(cora.value.as_str(), by_name("team"), "1.0.0")
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let done = watched
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("a person's restore");
    let done = without_notes_skip(done);
    assert_eq!(done.len(), 1, "{done:?}");
    assert!(
        told.0.lock().expect("unpoisoned").is_empty(),
        "no curator act is counted"
    );
}

#[tokio::test]
async fn a_test_run_writes_no_recall_event_and_moves_no_meter() {
    let r = rig().await;
    r.fact(
        "refund-runbook",
        "team",
        "the refund runbook lists each refund step",
    )
    .await;
    r.case(
        "finds-runbook",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#,
    )
    .await;
    let offered = std::sync::Arc::new(Offered::default());
    let watched = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_telemetry(offered.clone());
    let run = watched
        .run_tests(r.bob.value.as_str(), by_name("team"), "tip")
        .await
        .expect("a run");
    assert_eq!(outcome_of(&run, "test/finds-runbook"), "pass");
    assert_eq!(
        *offered.0.lock().expect("count"),
        0,
        "the run's recall is synthetic"
    );
    watched
        .recall(
            r.bob.value.as_str(),
            &oml_app::types::RecallRequest {
                query: "refund runbook".to_owned(),
                k: 3,
                workspace: Some(by_name("team")),
                kinds: Vec::new(),
                include_text: false,
                include_unreviewed: None,
                max_tokens: None,
                search: None,
                match_mode: oml_app::search::MatchMode::Any,
                timings: false,
                include_expired: false,
                now: None,
                anchor: Default::default(),
                sources: None,
                as_of: None,
            },
        )
        .await
        .expect("an ordinary recall");
    assert_eq!(
        *offered.0.lock().expect("count"),
        1,
        "an ordinary recall records its event"
    );
}

#[tokio::test]
async fn a_guardrail_case_reads_the_signed_effect_not_the_in_progress_ask() {
    let r = rig().await;
    r.app
        .create_workspace(r.admin(), &name("lab"), Some(by_name("team")), None)
        .await
        .expect("lab");
    r.app
        .set_workspace_mode(
            r.alice.value.as_str(),
            by_name("lab"),
            WorkspaceMode::InProgress,
        )
        .await
        .expect("lab in progress");
    // A held deny rule, served inside the in-progress workspace with
    // `effect_inside: ask` (ADR-0080 d10).
    r.app
        .submit_memory(
            r.writer.value.as_str(),
            &SubmitRequest {
                rule: Some(serde_json::json!({
                    "rule": "oml-gr/1", "tool": "shell",
                    "command": ["git", "push", "*"], "effect": "deny"
                })),
                ..submit(
                    "no-push",
                    "never push from the lab",
                    "lab",
                    MemoryKind::Guardrail,
                )
            },
        )
        .await
        .expect("a held guardrail");
    r.case(
        "push-denied",
        "lab",
        "guardrail",
        r#"{"tool":"Bash","input":{"command":"git push origin main"},"expect":"deny"}"#,
    )
    .await;
    let run = r.run(&r.bob, "lab", "tip").await.expect("a run");
    assert_eq!(outcome_of(&run, "test/push-denied"), "pass", "{run:?}");
}

#[tokio::test]
async fn a_gate_run_with_insufficient_scope_is_refused() {
    let r = rig().await;
    r.app
        .create_workspace(r.admin(), &name("vault"), Some(by_name("team")), None)
        .await
        .expect("vault");
    r.approved("a", "team", MemoryKind::Memory).await;
    let id = r.cut(&r.alice).await;
    let narrow = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reader,
                UsedBy::Service,
                "ci",
                vec![GrantRequest {
                    covers: Covers::Node,
                    ..grant("team", Role::Reader)
                }],
            ),
            Some("a CI key on the team node alone"),
        )
        .await
        .expect("a CI key");
    let err = r
        .app
        .run_tests(
            narrow.value.as_str(),
            by_name("team"),
            &format!("candidate:{id}"),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::GateRunScopeInsufficient { .. }),
        "{err:?}"
    );
    r.app
        .run_tests(narrow.value.as_str(), by_name("team"), "tip")
        .await
        .expect("an advisory run under the same scope");
}

#[tokio::test]
async fn a_workspace_past_thirty_runs_an_hour_is_refused_before_any_case_runs() {
    let r = rig().await;
    for _ in 0..oml_app::domain::test_case::RUNS_PER_HOUR_MAX {
        r.run(&r.bob, "team", "tip").await.expect("a run");
    }
    let err = r.run(&r.bob, "team", "tip").await.unwrap_err();
    assert!(
        matches!(err, AppError::TestRunsRate { limit: 30, .. }),
        "{err:?}"
    );
}

/// Thirty advisory runs in the hour leave the gate run of a candidate
/// admitted, and the thirty-first advisory run is refused naming the
/// advisory pool: gate runs are counted apart (ADR-0086 F1-2 of
/// 2026-12-01; review finding gates-10).
#[tokio::test]
async fn advisory_runs_never_use_up_the_hour_a_gate_run_needs() {
    let r = rig().await;
    let id = r.cut(&r.alice).await;
    for _ in 0..oml_app::domain::test_case::RUNS_PER_HOUR_MAX {
        r.run(&r.bob, "team", "tip").await.expect("an advisory run");
    }
    let err = r.run(&r.bob, "team", "tip").await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TestRunsRate {
                limit: 30,
                runs: "advisory",
                ..
            }
        ),
        "{err:?}"
    );
    let run = r
        .run(&r.bob, "team", &format!("candidate:{id}"))
        .await
        .expect("the gate run is counted in its own pool");
    assert!(run.gate);
}

/// Thirty gate runs in the hour refuse the next gate run naming the gate
/// pool, and an advisory run is still admitted (ADR-0086 F1-2).
#[tokio::test]
async fn thirty_gate_runs_an_hour_refuse_the_next_gate_run_and_leave_advisory_runs_admitted() {
    let r = rig().await;
    let id = r.cut(&r.alice).await;
    let against = format!("candidate:{id}");
    for _ in 0..oml_app::domain::test_case::RUNS_PER_HOUR_MAX {
        r.run(&r.bob, "team", &against).await.expect("a gate run");
    }
    let err = r.run(&r.bob, "team", &against).await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TestRunsRate {
                limit: 30,
                runs: "gate",
                ..
            }
        ),
        "{err:?}"
    );
    r.run(&r.bob, "team", "tip")
        .await
        .expect("an advisory run in its own pool");
}

/// Thirty candidate runs in the hour by a person's reader key, which may
/// not ratify the candidate, are advisory: each records no gate, they use
/// the advisory pool up, and a service key's gate run is still admitted and
/// records gate 3; the proposer's own candidate run is advisory too
/// (ADR-0086 R2 of 2026-12-01; review finding server-new-1).
#[tokio::test]
async fn candidate_runs_by_a_key_that_may_not_ratify_are_advisory_and_leave_a_service_keys_gate_run_admitted()
 {
    let r = rig().await;
    let id = r.cut(&r.alice).await;
    let against = format!("candidate:{id}");
    let pat = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reader,
                UsedBy::Person,
                "pat",
                vec![grant("team", Role::Reader)],
            ),
            Some("a reader person"),
        )
        .await
        .expect("pat");
    counted::link_to(&r.app, r.admin(), pat.key_id, "pat").await;
    let ci = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reader,
                UsedBy::Service,
                "ci",
                vec![grant("team", Role::Reader)],
            ),
            Some("the CI key"),
        )
        .await
        .expect("ci");
    let own = r
        .run(&r.alice, "team", &against)
        .await
        .expect("the proposer's candidate run");
    assert!(!own.gate, "the proposer may not ratify: advisory");
    for _ in 1..oml_app::domain::test_case::RUNS_PER_HOUR_MAX {
        let run = r
            .run(&pat, "team", &against)
            .await
            .expect("an advisory candidate run");
        assert!(!run.gate, "a reader person may not ratify: advisory");
    }
    let err = r.run(&pat, "team", &against).await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TestRunsRate {
                runs: "advisory",
                ..
            }
        ),
        "{err:?}"
    );
    let run = r
        .run(&ci, "team", &against)
        .await
        .expect("the service key's gate run is counted in its own pool");
    assert!(run.gate, "a service key's candidate run is a gate run");
    let ratifier = r
        .run(&r.bob, "team", &against)
        .await
        .expect("a ratifier's gate run");
    assert!(ratifier.gate, "bob may ratify alice's candidate");
}

/// A run's class is read again after the chain head from the key's access
/// as it stands then, not from the access read when the run began: a
/// ratifier denied the node between the two reads records no gate 3 and
/// counts as advisory (ADR-0086 R2 of 2026-12-01; ADR-0070 d8; finding
/// r2-new-1).
#[tokio::test]
async fn a_candidate_run_whose_ratifier_is_denied_before_its_head_read_records_no_gate() {
    let r = rig().await;
    r.fact(
        "refund-runbook",
        "team",
        "the refund runbook lists each refund step",
    )
    .await;
    r.case(
        "finds-runbook",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    let racing = r.racing();
    let admin = r.admin().to_owned();
    let bob = r.bob.key_id;
    r.store.before_next_head_read(async move {
        racing
            .deny_key(admin.as_str(), Reference::Id(bob), by_name("team"))
            .await
            .expect("bob is denied the node between the run's reads");
    });
    let run = r
        .run(&r.bob, "team", &format!("candidate:{id}"))
        .await
        .expect("the run commits");
    assert!(!run.gate, "bob may no longer ratify: the run is advisory");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), &id.to_string())
        .await
        .expect("read");
    assert_eq!(view.gates["tests"], "pending", "no gate 3 is recorded");
}

// ---- #420 with #419 and #421: gates 3 and 4 run (ADR-0086 d6; ADR-0087
// d7).

fn gates_refused(err: &AppError) -> Vec<(&'static str, &'static str)> {
    match err {
        AppError::GatesNotCleared { gates, .. } => gates.iter().map(|(g, s, _)| (*g, *s)).collect(),
        _ => Vec::new(),
    }
}

#[tokio::test]
async fn publish_is_refused_until_tests_and_impact_are_recorded_for_the_digest() {
    let r = rig().await;
    r.fact(
        "refund-runbook",
        "team",
        "the refund runbook lists each refund step",
    )
    .await;
    r.case(
        "finds-runbook",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    let err = r.publish(&r.bob, id, "1.0.0").await.unwrap_err();
    assert_eq!(gates_refused(&err), vec![("tests", "pending")], "{err:?}");
    // An advisory run records no gate.
    r.run(&r.carol, "team", "tip").await.expect("advisory");
    let err = r.publish(&r.bob, id, "1.0.0").await.unwrap_err();
    assert_eq!(gates_refused(&err), vec![("tests", "pending")], "{err:?}");
    let run = r
        .run(&r.carol, "team", &format!("candidate:{id}"))
        .await
        .expect("a gate run");
    assert!(run.gate);
    r.publish(&r.bob, id, "1.0.0").await.expect("1.0.0");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("read");
    assert_eq!(view.gates["tests"], "passed");
    assert_eq!(view.gates["impact"], "passed");
}

#[tokio::test]
async fn a_failing_case_blocks_publish_until_a_ratifier_overrides_it_with_a_reason() {
    let r = rig().await;
    r.case(
        "finds-nothing",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["no-such-key"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    r.run(&r.carol, "team", &format!("candidate:{id}"))
        .await
        .expect("a gate run");
    let err = r.publish(&r.bob, id, "1.0.0").await.unwrap_err();
    assert_eq!(gates_refused(&err), vec![("tests", "failed")], "{err:?}");
    let err = r
        .app
        .override_gate(
            r.alice.value.as_str(),
            by_name("team"),
            id,
            "tests",
            "known gap",
            (Some("test/finds-nothing"), None),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    let err = r
        .app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            id,
            "tests",
            "",
            (Some("test/finds-nothing"), None),
        )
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
    let record = r
        .app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            id,
            "tests",
            "the runbook lands next release",
            (Some("test/finds-nothing"), None),
        )
        .await
        .expect("bob overrides");
    assert_eq!(record.outcome.as_str(), "overridden");
    // The publish need not be by the key that overrode.
    r.publish(&r.carol, id, "1.0.0").await.expect("1.0.0");
}

/// A skill `name` at `node`, approved by a person.
async fn skill_at(r: &Rig, idem: &str, node: &str, skill: &str) -> Uuid {
    let id = r
        .app
        .submit_memory(
            r.writer.value.as_str(),
            &SubmitRequest {
                claim_key: None,
                kind_fields: Some(oml_app::types::KindFields::Skill {
                    name: skill.to_owned(),
                    description: "Deploy the service and check it.".to_owned(),
                }),
                severity: None,
                ..submit(idem, "Run the deploy script.", node, MemoryKind::Skill)
            },
        )
        .await
        .expect("a skill")
        .receipt
        .memory_id;
    r.approve(id).await;
    id
}

#[tokio::test]
async fn a_newly_shadowed_skill_is_a_blocking_finding() {
    let r = rig().await;
    r.app
        .create_workspace(r.admin(), &name("squad"), Some(by_name("team")), None)
        .await
        .expect("squad");
    skill_at(&r, "s1", "squad", "deploy").await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    // The team node gains a `deploy` its squad's own shadows.
    skill_at(&r, "s2", "team", "deploy").await;
    let id = r.cut(&r.alice).await;
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let blocking: Vec<String> = report.report["blocking"]
        .as_array()
        .expect("blocking")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert_eq!(blocking.len(), 1, "{:#}", report.report);
    assert!(blocking[0].starts_with("shadowed:"), "{blocking:?}");
    let err = r.publish(&r.carol, id, "1.1.0").await.unwrap_err();
    assert_eq!(gates_refused(&err), vec![("impact", "failed")], "{err:?}");
    r.app
        .override_gate(
            r.carol.value.as_str(),
            by_name("team"),
            id,
            "impact",
            "the squad keeps its own deploy on purpose",
            (None, Some(blocking[0].as_str())),
        )
        .await
        .expect("carol acknowledges the finding");
    r.publish(&r.carol, id, "1.1.0").await.expect("1.1.0");
}

#[tokio::test]
async fn the_impact_report_never_counts_work_the_caller_cannot_read() {
    let r = rig().await;
    let hidden = r
        .app
        .create_workspace(r.admin(), &name("hidden"), Some(by_name("team")), None)
        .await
        .expect("hidden")
        .workspace
        .workspace_id;
    skill_at(&r, "s1", "hidden", "deploy").await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    skill_at(&r, "s2", "team", "deploy").await;
    let id = r.cut(&r.alice).await;
    let narrow = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reader,
                UsedBy::Service,
                "ci",
                vec![GrantRequest {
                    covers: Covers::Node,
                    ..grant("team", Role::Reader)
                }],
            ),
            Some("a CI key on the team node alone"),
        )
        .await
        .expect("a CI key");
    let report = r
        .app
        .impact_report(narrow.value.as_str(), by_name("team"), id)
        .await
        .expect("the narrow key's report");
    let text = report.report.to_string();
    assert!(
        !text.contains(&hidden.to_string()),
        "the report names no unreadable workspace: {text}"
    );
    assert_eq!(report.report["blocking"], serde_json::json!([]));
    assert_eq!(
        report.report["header"]["coverage"],
        oml_app::domain::impact::COVERAGE
    );
    let full = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    assert_eq!(
        full.report["blocking"].as_array().map(Vec::len),
        Some(1),
        "a key that reads it sees the finding"
    );
}

#[tokio::test]
async fn a_gate_list_takes_effect_only_when_another_person_ratifies_it() {
    let r = rig().await;
    let p = r
        .app
        .propose_gates(r.alice.value.as_str(), by_name("team"), &[])
        .await
        .expect("alice proposes review and publish alone");
    let err = r
        .app
        .propose_gates(r.bob.value.as_str(), by_name("team"), &["scan".to_owned()])
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::GateListPending { .. }), "{err:?}");
    let err = r
        .app
        .ratify_gates(r.alice.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
    let err = r
        .app
        .propose_gates(r.writer.value.as_str(), by_name("team"), &[])
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let (before, pending) = r
        .app
        .workspace_gates(r.carol.value.as_str(), by_name("team"))
        .await
        .expect("read");
    assert!(
        !before.set && pending.is_some(),
        "the default until ratified"
    );
    r.app
        .ratify_gates(r.bob.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .expect("bob ratifies");
    let (after, pending) = r
        .app
        .workspace_gates(r.carol.value.as_str(), by_name("team"))
        .await
        .expect("read");
    assert!(after.set && pending.is_none());
    assert!(after.gates.names().is_empty());
    // With every optional gate off, a failing suite no longer blocks.
    r.case(
        "finds-nothing",
        "team",
        "recall",
        r#"{"query":"x","expected":["no-such-key"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    r.publish(&r.bob, id, "1.0.0").await.expect("1.0.0");
    let view = r
        .app
        .read_release(r.alice.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("read");
    assert_eq!(view.gates["scan"], "off");
    assert_eq!(view.gates["tests"], "off");
    assert_eq!(view.gates["impact"], "off");
}

#[tokio::test]
async fn review_gates_lists_a_blocking_gate_to_a_ratifier_and_never_to_the_proposer() {
    let r = rig().await;
    r.case(
        "finds-nothing",
        "team",
        "recall",
        r#"{"query":"x","expected":["no-such-key"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    let mine = r
        .app
        .review_gates(r.alice.value.as_str())
        .await
        .expect("read");
    assert!(mine.gates.is_empty(), "the proposer ratifies nothing of it");
    let bobs = r
        .app
        .review_gates(r.bob.value.as_str())
        .await
        .expect("read");
    let found: Vec<(&str, &str)> = bobs
        .gates
        .iter()
        .filter(|g| g.release_id == id)
        .map(|g| (g.gate.as_str(), g.state))
        .collect();
    assert_eq!(found, vec![("tests", "pending"), ("impact", "pending")]);
    let none = r
        .app
        .review_gates(r.writer.value.as_str())
        .await
        .expect("read");
    assert!(none.gates.is_empty() && none.proposals.is_empty());
}

/// An override reads the chain head before the gate record, so another
/// ratifier's override of the same case committed between them leaves it
/// no longer open (ADR-0097 d2; #539).
#[tokio::test]
async fn an_override_sent_while_another_ratifier_overrides_the_same_case_finds_it_closed() {
    let r = rig().await;
    r.case(
        "finds-nothing",
        "team",
        "recall",
        r#"{"query":"x","expected":["no-such-key"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    r.run(&r.carol, "team", &format!("candidate:{id}"))
        .await
        .expect("a gate run");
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
            .override_gate(
                carol.as_str(),
                by_name("team"),
                id,
                "tests",
                "carol's reason",
                (Some("test/finds-nothing"), None),
            )
            .await
            .expect("carol overrides first");
    });
    let err = r
        .app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            id,
            "tests",
            "bob's reason",
            (Some("test/finds-nothing"), None),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::AdminField { field: "case", .. }),
        "{err:?}"
    );
}

/// A ratification of a gate list reads the chain head before the
/// proposal, so one ratified in between is no longer pending (ADR-0097
/// d2).
#[tokio::test]
async fn a_gate_list_ratification_sent_while_another_ratifies_it_finds_it_settled() {
    let r = rig().await;
    let p = r
        .app
        .propose_gates(
            r.alice.value.as_str(),
            by_name("team"),
            &["impact".to_owned()],
        )
        .await
        .expect("proposed");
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
            .ratify_gates(carol.as_str(), by_name("team"), p.proposal_id)
            .await
            .expect("carol ratifies first");
    });
    let err = r
        .app
        .ratify_gates(r.bob.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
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
    assert!(bob.paths.contains_key(&bob.ratify[0].workspace_id));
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

// ---- Review fix round 1 (2026-12-01): the gates (gates-1 to gates-11).

impl Rig {
    /// A key the admin issues, linked to `person` when it is a person's.
    async fn issued(
        &self,
        role: Role,
        used_by: UsedBy,
        principal: &str,
        grants: Vec<GrantRequest>,
        person: Option<&str>,
    ) -> IssuedKey {
        let key = self
            .app
            .issue_key_with_reason(
                self.admin(),
                &key_req(role, used_by, principal, grants),
                Some("a key"),
            )
            .await
            .expect("issued");
        if let Some(person) = person {
            counted::link_to(&self.app, self.admin(), key.key_id, person).await;
        }
        key
    }

    /// The squad's `deploy` published, then the team's own `deploy` cut by
    /// alice: a candidate whose report blocks on the newly shadowed name.
    async fn shadowing_candidate(&self) -> Uuid {
        self.app
            .create_workspace(self.admin(), &name("squad"), Some(by_name("team")), None)
            .await
            .expect("squad");
        skill_at(self, "s1", "squad", "deploy").await;
        let first = self.cut(&self.alice).await;
        self.publish(&self.bob, first, "1.0.0")
            .await
            .expect("1.0.0");
        skill_at(self, "s2", "team", "deploy").await;
        self.cut(&self.alice).await
    }
}

/// A ratifier whose reads leave out the squad computes a report with
/// nothing blocking, and the recorded failed gate 4 stays failed: a
/// recompute never lowers a recorded gate (ADR-0086 d6 gate 4; ADR-0087
/// d7; D3 of 2026-11-30).
#[tokio::test]
async fn a_narrower_ratifiers_report_never_clears_a_recorded_blocking_finding() {
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    r.app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let dave = r
        .issued(
            Role::Reviewer,
            UsedBy::Person,
            "dave",
            vec![
                GrantRequest {
                    deny: vec![by_name("squad")],
                    ..grant("team", Role::Reviewer)
                },
                GrantRequest {
                    deny: vec![by_name("squad")],
                    ..grant("team", Role::Reader)
                },
            ],
            Some("dave"),
        )
        .await;
    let narrow = r
        .app
        .impact_report(dave.value.as_str(), by_name("team"), id)
        .await
        .expect("dave's report");
    assert_eq!(narrow.report["blocking"], serde_json::json!([]));
    let err = r.publish(&r.carol, id, "1.1.0").await.unwrap_err();
    assert_eq!(gates_refused(&err), vec![("impact", "failed")], "{err:?}");
}

/// A run's full result reaches the key that ran it alone; a ratifier of
/// its candidate reads ids and outcomes, no detail; any other key, an
/// agent's included, reads nothing (ADR-0086 d3, R3; ADR-0085 D3).
#[tokio::test]
async fn a_test_runs_result_is_served_in_full_to_its_own_key_alone() {
    let r = rig().await;
    r.fact(
        "refund-runbook",
        "team",
        "the refund runbook lists each refund step",
    )
    .await;
    r.case(
        "finds-runbook",
        "team",
        "recall",
        r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#,
    )
    .await;
    let id = r.cut(&r.alice).await;
    let run = r
        .run(&r.carol, "team", &format!("candidate:{id}"))
        .await
        .expect("a gate run");
    let read = |key: &IssuedKey| {
        let (app, key) = (&r.app, key.value.clone());
        async move {
            app.read_test_run(key.as_str(), by_name("team"), run.run_id)
                .await
        }
    };
    let own = read(&r.carol).await.expect("carol's own run");
    assert_ne!(own.results["cases"][0]["detail"], serde_json::Value::Null);
    let summary = read(&r.bob).await.expect("a ratifier's summary");
    assert_eq!(summary.cases.len(), 1, "ids and outcomes");
    assert_eq!(
        summary.results["cases"][0]["detail"],
        serde_json::Value::Null,
        "no served list for a key other than the run's"
    );
    let agent = r
        .issued(
            Role::Reader,
            UsedBy::Agent,
            "ada",
            vec![grant("team", Role::Reader)],
            None,
        )
        .await;
    assert!(matches!(read(&agent).await, Err(AppError::NotFound)));
    let proposer = read(&r.alice).await;
    assert!(
        matches!(proposer, Err(AppError::NotFound)),
        "the proposer is no ratifier: {proposer:?}"
    );
}

/// A release-bound agent key never runs `against: tip` outside an
/// in-progress audience: a run would read what its binding withholds
/// (ADR-0085 d7; ADR-0086 d2, d5).
#[tokio::test]
async fn a_latest_agent_key_is_refused_a_tip_run() {
    let r = rig().await;
    let agent = r
        .issued(
            Role::Reader,
            UsedBy::Agent,
            "ada",
            vec![grant("team", Role::Reader)],
            None,
        )
        .await;
    let err = r.run(&agent, "team", "tip").await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::AdminField {
                field: "against",
                ..
            }
        ),
        "{err:?}"
    );
}

/// A cached report served to another key names that key in its header,
/// never the key that computed it (ADR-0087 d1).
#[tokio::test]
async fn a_cached_impact_report_names_the_reading_key() {
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    let ci = |principal: &'static str| {
        r.issued(
            Role::Reader,
            UsedBy::Service,
            principal,
            vec![grant("team", Role::Reader)],
            None,
        )
    };
    let first = ci("ci-one").await;
    let second = ci("ci-two").await;
    r.app
        .impact_report(first.value.as_str(), by_name("team"), id)
        .await
        .expect("the first read computes");
    let cached = r
        .app
        .impact_report(second.value.as_str(), by_name("team"), id)
        .await
        .expect("the second read is served the cache");
    assert_eq!(
        cached.report["header"]["key_id"],
        serde_json::json!(second.key_id.to_string())
    );
}

/// A key of the proposer's principal is refused an override, even one
/// that counts as another person (ADR-0086 d6).
#[tokio::test]
async fn a_key_of_the_proposers_principal_is_refused_an_override() {
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let finding = report.report["blocking"][0]
        .as_str()
        .expect("a finding")
        .to_owned();
    let twin = r
        .issued(
            Role::Reviewer,
            UsedBy::Person,
            "alice",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
            Some("alex"),
        )
        .await;
    let err = r
        .app
        .override_gate(
            twin.value.as_str(),
            by_name("team"),
            id,
            "impact",
            "the squad keeps its own deploy",
            (None, Some(finding.as_str())),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
}

/// An admin key and a service key are refused an override (ADR-0086 d6).
#[tokio::test]
async fn an_admin_or_service_key_is_refused_an_override() {
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let finding = report.report["blocking"][0]
        .as_str()
        .expect("a finding")
        .to_owned();
    let ci = r
        .issued(
            Role::Reader,
            UsedBy::Service,
            "ci",
            vec![grant("team", Role::Reader)],
            None,
        )
        .await;
    for key in [r.admin().to_owned(), ci.value.as_str().to_owned()] {
        let err = r
            .app
            .override_gate(
                key.as_str(),
                by_name("team"),
                id,
                "impact",
                "a waiver",
                (None, Some(finding.as_str())),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::GateOverrideNotRatifier), "{err:?}");
    }
}

/// A suite one case over the cap is refused by name before any case runs
/// (decision 15 of 2026-11-29).
#[tokio::test]
async fn a_suite_over_two_hundred_cases_is_refused_before_any_case_runs() {
    let r = rig().await;
    for i in 0..=oml_app::domain::test_case::CASES_PER_SUITE_MAX {
        r.case(
            &format!("c{i}"),
            "team",
            "recall",
            r#"{"query":"refund","expected":["refund-runbook"],"within":3}"#,
        )
        .await;
    }
    let err = r.run(&r.bob, "team", "tip").await.unwrap_err();
    assert!(
        matches!(
            err,
            AppError::TestSuiteOverCap {
                limit: 200,
                used: 201
            }
        ),
        "{err:?}"
    );
}

/// The doctor counts a candidate whose impact report is missing, or older
/// than an approval in the workspaces that receive it (ADR-0087
/// Consequences).
#[tokio::test]
async fn the_doctor_counts_a_candidate_whose_impact_report_is_stale() {
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    let stale = || async {
        r.app
            .fix_stats(r.boot.tenant_id)
            .await
            .expect("stats")
            .proposals_impact_stale
    };
    assert_eq!(stale().await, 1, "no report yet");
    r.app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    assert_eq!(stale().await, 0, "a report newer than every approval");
    r.fact("later", "team", "the team keeps a later fact").await;
    assert_eq!(stale().await, 1, "an approval since the report");
}

/// `workspace.impact_report` journals gate 4's outcome and blocking ids,
/// no claim text, so a rebuild folds the gate an override names (ADR-0087
/// Twin parts; ADR-0090 d18).
#[tokio::test]
async fn the_impact_report_event_carries_gate_fours_outcome_and_blocking_ids() {
    use oml_app::ports::JournalStore as _;
    let r = rig().await;
    let id = r.shadowing_candidate().await;
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), id)
        .await
        .expect("bob's report");
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 100_000)
        .await
        .expect("journal");
    let event = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == "workspace.impact_report")
        .expect("the report event");
    assert_eq!(event.envelope.payload["gate_outcome"], "failed");
    assert_eq!(
        event.envelope.payload["gate_blocking"],
        report.report["blocking"]
    );
}

/// A tenant whose one admin person holds no user root still has one
/// person, so its admin issues an agent key at `tip` on a production
/// workspace, marked `one_person` (decision 4 of 2026-11-29; B4; the
/// fix-round reading F4 of 2026-12-01; review finding docs-8).
#[tokio::test]
async fn a_tenant_with_one_admin_and_no_user_root_issues_a_tip_agent_key_marked_one_person() {
    use oml_app::domain::binding::Binding;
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
            tenant_name: name("solo"),
            admin_key_name: name("root-admin"),
            admin_principal: "solo-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    let admin = boot.admin_key.value.clone();
    app.create_workspace(
        admin.as_str(),
        &name("crew"),
        Some(by_name("universe")),
        None,
    )
    .await
    .expect("crew");
    let key = app
        .issue_key_with_reason(
            admin.as_str(),
            &IssueKeyRequest {
                binding: Some(Binding::Tip),
                ..key_req(
                    Role::Contributor,
                    UsedBy::Agent,
                    "laptop",
                    vec![grant("crew", Role::Reader), grant("crew", Role::Submitter)],
                )
            },
            Some("the one person's laptop"),
        )
        .await
        .expect("one person, no user root: tip admitted");
    let record = {
        use oml_app::ports::JournalStore as _;
        store
            .key(boot.tenant_id, key.key_id)
            .await
            .expect("read")
            .expect("the key")
    };
    assert_eq!(record.binding.binding, Binding::Tip);
    assert!(record.binding.one_person, "marked");
}

/// An unconfirmed admin fix's effect is never cut into a release: a demote,
/// an edit and a retire fix each refuse the cut `unconfirmed_fix`, the
/// retirement that leaves the manifest included (ADR-0085 d1; the
/// operator's decision of 2026-11-14; review findings write-2, write-11).
#[tokio::test]
async fn a_cut_with_an_unconfirmed_fix_member_is_refused_unconfirmed_fix() {
    use oml_app::types::{Bearer, FixAct};
    for act in [FixAct::Demote, FixAct::Edit, FixAct::Retire] {
        let r = rig().await;
        let id = r.approved("a", "team", MemoryKind::Memory).await;
        let ops = ops(&r).await;
        r.app
            .admin_fix(
                Bearer::Session(&ops),
                &oml_app::app::FixRequest {
                    act,
                    target: id,
                    reason: "ticket 91: a wrong fact".to_owned(),
                    body: (act == FixAct::Edit).then(|| "the right fact".to_owned()),
                    title: None,
                },
            )
            .await
            .expect("the fix");
        let err = r
            .app
            .propose_release(r.alice.value.as_str(), by_name("team"))
            .await
            .unwrap_err();
        assert_eq!(
            refusal(&err),
            Some(ReleaseRefusal::UnconfirmedFix),
            "{act:?}: {err:?}"
        );
    }
}

/// A release fix is settled under the strict rule: the admin's own person
/// neither confirms nor reverts it (A6 of 2026-11-30; review finding
/// write-11).
#[tokio::test]
async fn a_release_fix_is_never_settled_by_the_admin_own_person() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let (_, second) = two_releases(&r).await;
    let ops = ops(&r).await;
    let fix = r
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
    let entry = counted::entry_of(&r.app, r.admin(), "ops", true).await;
    let own = counted::session_of(&r.app, &entry, oml_app::app::Capacity::Review).await;
    assert!(
        r.app
            .confirm_fix(Bearer::Session(&own), fix.fix_id)
            .await
            .is_err(),
        "the admin's own person does not confirm"
    );
    assert!(
        r.app
            .revert_fix(Bearer::Session(&own), fix.fix_id)
            .await
            .is_err(),
        "nor revert"
    );
}

/// A scanner that pins a rule-set version, so a member written under
/// another version is scanned again at the cut.
struct Versioned(MarkerScanner, &'static str);

impl oml_app::ports::Scanner for Versioned {
    fn scan(
        &self,
        envelope: &oml_app::ports::AdmissionEnvelope<'_>,
    ) -> oml_app::ports::ScanOutcome {
        self.0.scan(envelope)
    }

    fn version(&self) -> Option<&'static str> {
        Some(self.1)
    }
}

/// Gate 1 scans again a member written under older rules, and a veto
/// under the current ones refuses the cut `scan` (ADR-0086 d6; review
/// finding write-11).
#[tokio::test]
async fn a_cut_whose_member_the_current_rules_veto_is_refused_scan() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let stricter = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        Versioned(
            MarkerScanner {
                veto_marker: "keeps a in mind".to_owned(),
                ..MarkerScanner::default()
            },
            "rules-2",
        ),
    );
    let err = stricter
        .propose_release(r.alice.value.as_str(), by_name("team"))
        .await
        .unwrap_err();
    assert_eq!(refusal(&err), Some(ReleaseRefusal::Scan), "{err:?}");
}

/// What an observer was told of withdrawals: each one's loosening flag.
#[derive(Default)]
struct Withdrawals(std::sync::Mutex<Vec<bool>>);

impl oml_app::ports::RequestObserver for Withdrawals {
    fn credential(&self, _key: Option<&oml_app::types::KeyRecord>, _connection: Option<Uuid>) {}

    fn workspace(&self, _workspace_id: Uuid) {}

    fn release_withdrawn(&self, loosens_guardrail: bool) {
        self.0.lock().expect("unpoisoned").push(loosens_guardrail);
    }
}

/// An admin's `release_withdraw` fix counts as a withdrawal on
/// `oml_release_withdrawals_total`, as a person's does (ADR-0085 d9, d12;
/// review finding write-5).
#[tokio::test]
async fn an_admin_release_withdraw_counts_as_a_withdrawal() {
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let (_, second) = two_releases(&r).await;
    let told = std::sync::Arc::new(Withdrawals::default());
    let app = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_observer(told.clone());
    let ops = ops(&r).await;
    app.admin_fix(
        Bearer::Session(&ops),
        &release_fix(FixAct::ReleaseWithdraw, second),
    )
    .await
    .expect("withdraw");
    assert_eq!(*told.0.lock().expect("unpoisoned"), vec![true]);
}

/// A pinned key with no entry on a node's chain reads that node at
/// `latest`, so the consumers read counts it there as `latest`, not `pin`
/// (ADR-0085 d8; B3 of 2026-11-30; review finding write-9).
#[tokio::test]
async fn consumers_count_a_pin_with_no_entry_on_the_chain_as_latest() {
    use oml_app::domain::binding::Binding;
    let r = rig().await;
    r.app
        .create_workspace(r.admin(), &name("sub"), Some(by_name("team")), None)
        .await
        .expect("sub");
    r.approved("s", "sub", MemoryKind::Memory).await;
    let cut = r
        .app
        .propose_release(r.alice.value.as_str(), by_name("sub"))
        .await
        .expect("a cut of sub")
        .record
        .release_id;
    let sub = r
        .app
        .publish_release(r.bob.value.as_str(), by_name("sub"), cut, "1.0.0")
        .await
        .expect("sub 1.0.0")
        .record
        .workspace_id;
    let before = r
        .app
        .consumers(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("counts")
        .by_binding;
    r.app
        .issue_key_with_reason(
            r.admin(),
            &IssueKeyRequest {
                binding: Some(Binding::Pin(std::collections::BTreeMap::from([(
                    sub,
                    "1.0.0".to_owned(),
                )]))),
                ..key_req(
                    Role::Reader,
                    UsedBy::Agent,
                    "pinned",
                    vec![grant("team", Role::Reader)],
                )
            },
            Some("a key pinned below team"),
        )
        .await
        .expect("a pinned key");
    let after = r
        .app
        .consumers(r.alice.value.as_str(), by_name("team"))
        .await
        .expect("counts")
        .by_binding;
    assert_eq!(after.pin, before.pin, "no pin entry on team's chain");
    assert_eq!(after.latest, before.latest + 1, "it reads team at latest");
}

/// A third published release of `team`, 1.2.0, on [`two_releases`].
async fn third_release(r: &Rig) -> Uuid {
    r.approved("c", "team", MemoryKind::Memory).await;
    let third = r.cut(&r.alice).await;
    r.publish(&r.bob, third, "1.2.0").await.expect("1.2.0");
    third
}

/// Reverting a withdraw fix is refused only when `latest` moved since the
/// fix: a re-point set before it leaves the revert open (ADR-0089 A6;
/// review finding write-3).
#[tokio::test]
async fn reverting_a_withdraw_after_an_earlier_repoint_reinstates_the_release() {
    use oml_app::types::{Bearer, FixAct, FixState};
    let r = rig().await;
    let (first, _) = two_releases(&r).await;
    let third = third_release(&r).await;
    let ops = ops(&r).await;
    r.app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseRepoint, first),
        )
        .await
        .expect("re-point to 1.0.0");
    let withdraw = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseWithdraw, third),
        )
        .await
        .expect("withdraw 1.2.0")
        .fix()
        .expect("a fix")
        .clone();
    let reverted = r
        .app
        .revert_fix(r.carol.value.as_str(), withdraw.fix_id)
        .await
        .expect("latest never moved since the withdraw");
    assert_eq!(reverted.state, FixState::Reverted);
}

/// A second re-point settles the first's unconfirmed fix `superseded`,
/// naming the fix that replaced it, and so does a withdrawal of the release
/// a re-point serves (ADR-0089 A6; review finding write-4).
#[tokio::test]
async fn a_repoint_another_act_ends_is_settled_superseded() {
    use oml_app::types::{Bearer, FixAct, FixState};
    let r = rig().await;
    let (first, second) = two_releases(&r).await;
    third_release(&r).await;
    let ops = ops(&r).await;
    let fix_of = |act, target| {
        let (app, ops) = (&r.app, &ops);
        async move {
            app.admin_fix(Bearer::Session(ops), &release_fix(act, target))
                .await
                .expect("a release fix")
                .fix()
                .expect("a fix")
                .clone()
        }
    };
    let state_of = |fix_id: Uuid| {
        let app = &r.app;
        let admin = r.admin().to_owned();
        async move {
            app.admin_fixes(admin.as_str(), false)
                .await
                .expect("fixes")
                .into_iter()
                .find(|f| f.fix_id == fix_id)
                .expect("the fix")
        }
    };
    let one = fix_of(FixAct::ReleaseRepoint, first).await;
    let two = fix_of(FixAct::ReleaseRepoint, second).await;
    let settled = state_of(one.fix_id).await;
    assert_eq!(settled.state, FixState::Superseded);
    assert_eq!(settled.superseded_by, Some(two.fix_id));
    r.app
        .withdraw_release(r.alice.value.as_str(), by_name("team"), second, Some("bad"))
        .await
        .expect("a person withdraws the re-pointed release");
    let settled = state_of(two.fix_id).await;
    assert_eq!(settled.state, FixState::Superseded);
    assert_eq!(settled.superseded_by, Some(second));
}

/// Reverting a re-point that returns `latest` to a release without a
/// guardrail the re-pointed one held signs `loosens_guardrail` (ADR-0089
/// d6; the fix-round reading F5; review finding write-10).
#[tokio::test]
async fn reverting_a_repoint_back_to_a_looser_release_signs_loosens_guardrail() {
    use oml_app::ports::JournalStore as _;
    use oml_app::types::{Bearer, FixAct};
    let r = rig().await;
    let g = r.approved("g", "team", MemoryKind::Guardrail).await;
    let first = r.cut(&r.alice).await;
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    r.retire("g-gone", g).await;
    let second = r.cut(&r.alice).await;
    let report = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), second)
        .await
        .expect("bob's report");
    let finding = report.report["blocking"][0]
        .as_str()
        .expect("the breaking finding")
        .to_owned();
    r.app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            second,
            "impact",
            "the guardrail is retired on purpose",
            (None, Some(finding.as_str())),
        )
        .await
        .expect("bob acknowledges it");
    r.publish(&r.bob, second, "2.0.0").await.expect("2.0.0");
    let ops = ops(&r).await;
    let repoint = r
        .app
        .admin_fix(
            Bearer::Session(&ops),
            &release_fix(FixAct::ReleaseRepoint, first),
        )
        .await
        .expect("re-point to 1.0.0, which holds g")
        .fix()
        .expect("a fix")
        .clone();
    assert!(!repoint.loosens_guardrail, "1.0.0 holds the guardrail");
    r.app
        .revert_fix(r.carol.value.as_str(), repoint.fix_id)
        .await
        .expect("reverted");
    let events = r
        .store
        .events_range(r.boot.tenant_id, 1, 100_000)
        .await
        .expect("read");
    let repointed = events
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == "workspace.release_repointed")
        .expect("the end of the re-point");
    assert!(repointed.envelope.payload["release_id"].is_null());
    assert_eq!(repointed.envelope.payload["loosens_guardrail"], true);
}

// ---- F1-1 of 2026-12-01: a pending gate list or ladder move is withdrawn
// by its proposer's person and rejected by another person (ADR-0086 F1-1;
// ADR-0009 d3; review finding gates-6).

impl Rig {
    /// A second person's key of alice's, linked to her person.
    async fn alices_other_key(&self) -> IssuedKey {
        self.issued(
            Role::Reviewer,
            UsedBy::Person,
            "alice-laptop",
            vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
            Some("alice"),
        )
        .await
    }

    async fn journalled(&self, event_type: &str) -> usize {
        use oml_app::ports::JournalStore as _;
        self.store
            .events_range(self.boot.tenant_id, 1, 100_000)
            .await
            .expect("journal")
            .iter()
            .filter(|e| e.envelope.event_type == event_type)
            .count()
    }

    fn racing(&self) -> TestApp {
        App::new(
            self.store.clone(),
            MemSigner::new(TEST_SEED),
            FixedClock::new(),
            SeqIdGen::new(),
            MarkerScanner::default(),
        )
    }
}

/// Another person's key is refused a withdrawal `access.author_only`; any
/// key of the proposer's person withdraws it, journalled, the list in
/// force is unchanged, it can no longer be ratified, and the next proposal
/// on the node is admitted.
#[tokio::test]
async fn a_pending_gate_list_is_withdrawn_by_any_key_of_its_proposers_person() {
    let r = rig().await;
    let laptop = r.alices_other_key().await;
    let p = r
        .app
        .propose_gates(r.alice.value.as_str(), by_name("team"), &[])
        .await
        .expect("alice proposes");
    let err = r
        .app
        .withdraw_gates(r.bob.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ProposerOnly { .. }), "{err:?}");
    let withdrawn = r
        .app
        .withdraw_gates(laptop.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .expect("another key of alice's withdraws it");
    assert_eq!(
        withdrawn.ended,
        Some(oml_app::types::ProposalEnd::Withdrawn)
    );
    assert_eq!(withdrawn.ended_by_key_id, Some(laptop.key_id));
    assert_eq!(r.journalled("workspace.gates_withdrawn").await, 1);
    let err = r
        .app
        .ratify_gates(r.bob.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let (list, pending) = r
        .app
        .workspace_gates(r.carol.value.as_str(), by_name("team"))
        .await
        .expect("read");
    assert!(!list.set && pending.is_none(), "{list:?} {pending:?}");
    r.app
        .propose_gates(r.bob.value.as_str(), by_name("team"), &["scan".to_owned()])
        .await
        .expect("the next proposal is admitted");
}

/// Another person's reviewer key rejects a pending gate list, journalled;
/// the proposer's own person is `review.ratifier_is_proposer`, and an
/// admin or agent key is `access.verb_ceiling`.
#[tokio::test]
async fn a_pending_gate_list_is_rejected_by_another_persons_reviewer_key_alone() {
    let r = rig().await;
    let laptop = r.alices_other_key().await;
    let p = r
        .app
        .propose_gates(r.alice.value.as_str(), by_name("team"), &[])
        .await
        .expect("alice proposes");
    let err = r
        .app
        .reject_gates(laptop.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
    for key in [r.admin().to_owned(), r.writer.value.as_str().to_owned()] {
        let err = r
            .app
            .reject_gates(key.as_str(), by_name("team"), p.proposal_id)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    }
    let rejected = r
        .app
        .reject_gates(r.bob.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .expect("bob rejects it");
    assert_eq!(rejected.ended, Some(oml_app::types::ProposalEnd::Rejected));
    assert_eq!(r.journalled("workspace.gates_rejected").await, 1);
    let err = r
        .app
        .withdraw_gates(r.alice.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    let (list, pending) = r
        .app
        .workspace_gates(r.carol.value.as_str(), by_name("team"))
        .await
        .expect("read");
    assert!(!list.set && pending.is_none(), "{list:?} {pending:?}");
}

/// A gate list ratified between a withdrawal's head read and its own is
/// seen ratified: the withdrawal reads the chain head first, is refused,
/// and journals nothing (ADR-0097 d2; the v0.8.6 lesson).
#[tokio::test]
async fn a_withdrawal_sent_while_the_gate_list_is_ratified_is_refused() {
    let r = rig().await;
    let p = r
        .app
        .propose_gates(r.alice.value.as_str(), by_name("team"), &[])
        .await
        .expect("alice proposes");
    let racing = r.racing();
    let bob = r.bob.value.clone();
    let id = p.proposal_id;
    r.store.before_next_head_read(async move {
        racing
            .ratify_gates(bob.as_str(), by_name("team"), id)
            .await
            .expect("bob ratifies between the withdrawal's reads");
    });
    let err = r
        .app
        .withdraw_gates(r.alice.value.as_str(), by_name("team"), id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::NotFound), "{err:?}");
    assert_eq!(r.journalled("workspace.gates_withdrawn").await, 0);
}

/// The ladder alike: another person is refused a withdrawal; a key of the
/// proposer's person withdraws a pending move and it is stale to ratify;
/// the proposer's person is refused a rejection, another person's reviewer
/// key rejects the next one, and the node keeps its status throughout.
#[tokio::test]
async fn a_pending_ladder_move_is_withdrawn_by_its_proposers_person_and_rejected_by_another() {
    use oml_app::domain::WorkspaceStatus;
    let r = rig().await;
    let laptop = r.alices_other_key().await;
    let first = r
        .app
        .propose_transition(
            r.alice.value.as_str(),
            by_name("team"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("alice proposes protected");
    let err = r
        .app
        .withdraw_transition(r.bob.value.as_str(), by_name("team"), first.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ProposerOnly { .. }), "{err:?}");
    let withdrawn = r
        .app
        .withdraw_transition(laptop.value.as_str(), by_name("team"), first.transition_id)
        .await
        .expect("another key of alice's withdraws it");
    assert_eq!(withdrawn.state, oml_app::types::TransitionState::Withdrawn);
    assert_eq!(r.journalled("workspace.transition_withdrawn").await, 1);
    let err = r
        .app
        .ratify_transition(r.bob.value.as_str(), by_name("team"), first.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TransitionRefused { .. }), "{err:?}");
    let second = r
        .app
        .propose_transition(
            r.alice.value.as_str(),
            by_name("team"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("the next proposal is admitted");
    let err = r
        .app
        .reject_transition(laptop.value.as_str(), by_name("team"), second.transition_id)
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::RatifierSamePerson { .. }),
        "{err:?}"
    );
    let err = r
        .app
        .reject_transition(r.admin(), by_name("team"), second.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::VerbCeiling { .. }), "{err:?}");
    let rejected = r
        .app
        .reject_transition(r.bob.value.as_str(), by_name("team"), second.transition_id)
        .await
        .expect("bob rejects it");
    assert_eq!(rejected.state, oml_app::types::TransitionState::Rejected);
    assert_eq!(r.journalled("workspace.transition_rejected").await, 1);
    let view = r
        .app
        .workspace_status(r.carol.value.as_str(), by_name("team"))
        .await
        .expect("the status read");
    assert_eq!(view.status, WorkspaceStatus::Development);
    assert!(view.pending.is_empty(), "{:?}", view.pending);
    r.app
        .propose_transition(
            r.alice.value.as_str(),
            by_name("team"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("a third proposal is admitted");
}

/// A key of the proposing principal is refused a rejection, as it is a
/// ratification, even where it counts as another person: the ladder's two
/// identities compare principals too (ADR-0009 d3; ADR-0010 R2; ADR-0086
/// F1-1; the re-review's note on reject_transition).
#[tokio::test]
async fn a_key_of_the_proposing_principal_is_refused_a_ladder_rejection() {
    use oml_app::domain::WorkspaceStatus;
    let r = rig().await;
    let t = r
        .app
        .propose_transition(
            r.alice.value.as_str(),
            by_name("team"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("alice proposes protected");
    let namesake = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reviewer,
                UsedBy::Person,
                "alice",
                vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
            ),
            Some("a reviewer key under alice's principal"),
        )
        .await
        .expect("issued");
    counted::link_to(&r.app, r.admin(), namesake.key_id, "zed").await;
    let err = r
        .app
        .reject_transition(namesake.value.as_str(), by_name("team"), t.transition_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(r.journalled("workspace.transition_rejected").await, 0);
}

/// A key of the proposing principal is refused a gate list's ratification
/// and its rejection, whichever person it counts as, as the ladder refuses
/// it (ADR-0009 d3; ADR-0010 R2; ADR-0086 d6, F1-1; finding r2-new-6).
#[tokio::test]
async fn a_key_of_the_proposing_principal_is_refused_a_gate_list_ratification_and_rejection() {
    let r = rig().await;
    let p = r
        .app
        .propose_gates(r.alice.value.as_str(), by_name("team"), &[])
        .await
        .expect("alice proposes a gate list");
    let namesake = r
        .app
        .issue_key_with_reason(
            r.admin(),
            &key_req(
                Role::Reviewer,
                UsedBy::Person,
                "alice",
                vec![grant("team", Role::Reviewer), grant("team", Role::Reader)],
            ),
            Some("a reviewer key under alice's principal"),
        )
        .await
        .expect("issued");
    counted::link_to(&r.app, r.admin(), namesake.key_id, "zed").await;
    let err = r
        .app
        .ratify_gates(namesake.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    let err = r
        .app
        .reject_gates(namesake.value.as_str(), by_name("team"), p.proposal_id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RatifierIsProposer), "{err:?}");
    assert_eq!(r.journalled("workspace.gates_set").await, 0);
    assert_eq!(r.journalled("workspace.gates_rejected").await, 0);
}

/// A ladder move ratified between a rejection's head read and its own is
/// seen ratified: the rejection reads the chain head first and is refused
/// `stale`, journalling nothing.
#[tokio::test]
async fn a_rejection_sent_while_the_ladder_move_is_ratified_is_refused_stale() {
    use oml_app::domain::WorkspaceStatus;
    let r = rig().await;
    let t = r
        .app
        .propose_transition(
            r.alice.value.as_str(),
            by_name("team"),
            WorkspaceStatus::Protected,
        )
        .await
        .expect("alice proposes protected");
    let racing = r.racing();
    let bob = r.bob.value.clone();
    let id = t.transition_id;
    r.store.before_next_head_read(async move {
        racing
            .ratify_transition(bob.as_str(), by_name("team"), id)
            .await
            .expect("bob ratifies between the rejection's reads");
    });
    let err = r
        .app
        .reject_transition(r.carol.value.as_str(), by_name("team"), id)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::TransitionRefused { .. }), "{err:?}");
    assert_eq!(r.journalled("workspace.transition_rejected").await, 0);
}

// ---- #551: the notes document written at publish (ADR-0085 O6, A8; N4 to
// N6 of 2026-12-03, taken autonomously overnight, for operator confirmation).

/// A restore's outcome less the one skip of 1.0.0's notes document, which a
/// restore never retires (ADR-0085 N7 of 2026-12-03).
fn without_notes_skip(mut done: Vec<oml_app::app::Restored>) -> Vec<oml_app::app::Restored> {
    let before = done.len();
    done.retain(|d| d.reason != Some("release_notes"));
    assert_eq!(
        before - done.len(),
        1,
        "the notes of 1.0.0 are skipped once"
    );
    done
}

fn notes_doc_submit(idem: &str, key: &str) -> SubmitRequest {
    SubmitRequest {
        claim_key: Some(key.to_owned()),
        ..submit(
            idem,
            "# Notes a person wrote\n\nthe team's own text",
            "team",
            MemoryKind::Document,
        )
    }
}

async fn notes_tip(
    r: &Rig,
    workspace_id: Uuid,
    label: &str,
) -> Option<oml_app::types::MemoryRecord> {
    use oml_app::ports::JournalStore as _;
    r.store
        .claim_tip(
            r.boot.tenant_id,
            workspace_id,
            &format!("doc/releases/{label}"),
        )
        .await
        .expect("read")
}

#[tokio::test]
async fn a_publish_writes_its_notes_as_a_document_the_server_authors_and_the_publisher_approves() {
    use oml_app::domain::MemoryStatus;
    let r = rig().await;
    let a = r.approved("a", "team", MemoryKind::Memory).await;
    let g = r.approved("g", "team", MemoryKind::Guardrail).await;
    let first = r.cut(&r.alice).await;
    let view = r
        .app
        .publish_release(r.bob.value.as_str(), by_name("team"), first, "1.0.0")
        .await
        .expect("1.0.0");
    let team = view.record.workspace_id;
    let doc = notes_tip(&r, team, "1.0.0")
        .await
        .expect("the notes document");
    assert_eq!(doc.status, MemoryStatus::Promoted);
    assert_eq!(doc.kind, MemoryKind::Document);
    assert_eq!(doc.version, 1);
    assert_eq!(doc.format.media_type, "text/markdown");
    assert_eq!(doc.author_principal, "oml:server", "the server authors it");
    assert!(
        !view.members.iter().any(|m| m.memory_id == doc.memory_id),
        "the notes are never a member of the release they describe"
    );
    let approval = doc.approval.as_deref().expect("approved by a verdict");
    assert_eq!(approval.used_by, UsedBy::Person, "the publisher's verdict");
    assert_eq!(approval.same_user, Some(false));
    assert!(approval.fix.is_none());
    assert_eq!(
        doc.body,
        "# Release 1.0.0\n\n- added `claim-g` version 1\n- added `claim-a` version 1\n"
    );
    // The next release lists a changed key, a removed one and the notes
    // document of 1.0.0 as added, like any promoted document.
    changed(&r, "a2", a, "a changed text").await;
    r.retire("g-gone", g).await;
    let second = r.cut(&r.alice).await;
    let breaking = r
        .app
        .impact_report(r.bob.value.as_str(), by_name("team"), second)
        .await
        .expect("bob's report");
    let finding = breaking.report["blocking"][0]
        .as_str()
        .expect("the retired guardrail")
        .to_owned();
    r.app
        .override_gate(
            r.bob.value.as_str(),
            by_name("team"),
            second,
            "impact",
            "the guardrail is retired on purpose",
            (None, Some(finding.as_str())),
        )
        .await
        .expect("bob acknowledges it");
    r.publish(&r.bob, second, "2.0.0").await.expect("2.0.0");
    let doc = notes_tip(&r, team, "2.0.0")
        .await
        .expect("the notes of 2.0.0");
    assert_eq!(
        doc.body,
        "# Release 2.0.0\n\n- added `doc/releases/1.0.0` version 1\n- removed `claim-g` version 1\n- changed `claim-a` version 2\n",
        "one line per item in the notes' order"
    );
}

/// N7 exempts the server's notes document alone: a person's version that
/// supersedes it at `doc/releases/<label>` is counted "approved, not in a
/// release" and retired by a restore like any other claim (ADR-0085 N7, as
/// amended 2026-12-04; review finding export-6).
#[tokio::test]
async fn a_persons_version_at_a_notes_key_is_counted_and_restored_like_any_claim() {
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
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    let view = r
        .app
        .publish_release(r.bob.value.as_str(), by_name("team"), first, "1.0.0")
        .await
        .expect("1.0.0");
    let team = view.record.workspace_id;
    let server_doc = notes_tip(&r, team, "1.0.0").await.expect("the notes");
    assert!(
        todo_of(&r, &r.bob).await.unreleased.is_empty(),
        "the server's notes document is never counted"
    );
    let own = r
        .app
        .supersede(
            dave.value.as_str(),
            &SupersedeRequest {
                idempotency_key: "own-notes".to_owned(),
                on_similar: Default::default(),
                target_id: server_doc.memory_id,
                body: "# Notes a person wrote\n\nthe team's own text".to_owned(),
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
        .expect("dave supersedes the notes")
        .receipt
        .memory_id;
    r.approve(own).await;
    let rows = todo_of(&r, &r.bob).await.unreleased;
    assert_eq!(
        rows.iter()
            .map(|x| (x.workspace_id, x.approved_not_released))
            .collect::<Vec<_>>(),
        vec![(team, 1)],
        "a person's version is approved, not in a release"
    );
    let done = r
        .app
        .restore_release(dave.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("restored");
    assert!(
        done.iter().all(|d| d.reason != Some("release_notes")),
        "{done:?}"
    );
    let notes = done
        .iter()
        .find(|d| d.claim_key == "doc/releases/1.0.0")
        .expect("the notes key is restored");
    assert_eq!(notes.action, "retired", "{done:?}");
}

#[tokio::test]
async fn a_publish_in_a_frozen_workspace_writes_no_notes_document() {
    use oml_app::domain::ladder::WorkspaceStatus;
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    for to in [WorkspaceStatus::Protected, WorkspaceStatus::Frozen] {
        let proposal = r
            .app
            .propose_transition(r.admin(), by_name("team"), to)
            .await
            .expect("propose");
        r.app
            .ratify_transition(
                r.alice.value.as_str(),
                by_name("team"),
                proposal.transition_id,
            )
            .await
            .expect("ratify");
    }
    let first = r.cut(&r.alice).await;
    let view = r
        .app
        .publish_release(r.bob.value.as_str(), by_name("team"), first, "1.0.0")
        .await
        .expect("a frozen workspace still publishes");
    assert_eq!(view.record.state, ReleaseState::Published);
    assert!(
        notes_tip(&r, view.record.workspace_id, "1.0.0")
            .await
            .is_none(),
        "the freeze is never bypassed"
    );
    let read = r
        .app
        .read_release(r.bob.value.as_str(), by_name("team"), "1.0.0")
        .await
        .expect("read");
    assert!(read.notes.is_some(), "the notes stay generated on read");
}

#[tokio::test]
async fn a_publish_whose_notes_key_is_already_a_claim_is_refused_notes_key_taken() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    let held = r
        .app
        .submit_memory(
            r.writer.value.as_str(),
            &notes_doc_submit("doc-taken", "doc/releases/1.0.0"),
        )
        .await
        .expect("a held document at the notes' key")
        .receipt
        .memory_id;
    let err = r.publish(&r.bob, first, "1.0.0").await.unwrap_err();
    assert!(
        matches!(&err, AppError::ReleaseNotesKeyTaken { claim_key, .. } if claim_key == "doc/releases/1.0.0"),
        "{err:?}"
    );
    assert_eq!(r.app.notes_key_taken_refusals(r.boot.tenant_id), 1);
    let still = r
        .app
        .read_release(r.bob.value.as_str(), by_name("team"), &first.to_string())
        .await
        .expect("read");
    assert_eq!(
        still.record.state,
        ReleaseState::Proposed,
        "nothing written"
    );
    assert_eq!(still.record.label, None, "the label stays unused");
    // A rejected version releases the key, and the notes continue its
    // numbering (ADR-0089 d16).
    r.app
        .post_verdict(r.carol.value.as_str(), held, Verdict::Reject, None)
        .await
        .expect("carol rejects it");
    r.publish(&r.bob, first, "1.0.0").await.expect("1.0.0");
    let doc = notes_tip(&r, still.record.workspace_id, "1.0.0")
        .await
        .expect("the notes");
    assert_eq!(doc.version, 2);
    assert_eq!(doc.author_principal, "oml:server");
}

/// A claim at the notes' key written between the publish's head read and
/// its reads is seen, so nothing a person wrote is superseded (ADR-0097 d2;
/// N5 of 2026-12-03).
#[tokio::test]
async fn a_notes_key_taken_while_the_publish_reads_is_refused_notes_key_taken() {
    let r = rig().await;
    r.approved("a", "team", MemoryKind::Memory).await;
    let first = r.cut(&r.alice).await;
    let racing = App::new(
        r.store.clone(),
        MemSigner::new(TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let writer = r.writer.value.clone();
    r.store.before_next_head_read(async move {
        racing
            .submit_memory(
                writer.as_str(),
                &notes_doc_submit("doc-race", "doc/releases/1.0.0"),
            )
            .await
            .expect("a document between the publish's reads");
    });
    let err = r.publish(&r.bob, first, "1.0.0").await.unwrap_err();
    assert!(
        matches!(err, AppError::ReleaseNotesKeyTaken { .. }),
        "{err:?}"
    );
}
