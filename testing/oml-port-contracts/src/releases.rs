//! The release ports (migration 0080; ADR-0085 d1, d2, d6, d9, d13; D3),
//! stated over raw folds and run identically over every store: a candidate
//! holds no label and its manifest is read back in order; a publish binds a
//! label once per workspace; `latest` resolves over the node's ancestors,
//! skips a withdrawn release and follows an admin's re-point until a
//! person's next publish; `has_release` counts published and withdrawn
//! releases alone; a fold over the wrong state writes nothing.

use serde_json::json;
use uuid::Uuid;

use oml_app::domain::release::{
    LatestBy, LatestPointer, ReleaseMember, ReleaseRecord, ReleaseState, manifest_digest,
};
use oml_app::domain::{EventTime, MemoryKind};
use oml_app::ports::{JournalStore, MetadataFold};

use crate::{ChainRig, workspace_record};

struct Tree {
    rig: ChainRig,
    tenant_id: Uuid,
    root: Uuid,
    team: Uuid,
    child: Uuid,
    other: Uuid,
}

async fn tree<S: JournalStore>(store: &S, seed: u64) -> Tree {
    let mut rig = ChainRig::new(seed);
    rig.seed_chain(store, 0).await;
    let t = rig.tenant_id;
    let id = |n: u128| Uuid::from_u128((u128::from(seed) << 32) | n);
    let (root, team, child, other) = (id(1), id(2), id(3), id(4));
    rig.create_workspace(store, workspace_record(t, root, None, "universe"))
        .await;
    rig.create_workspace(store, workspace_record(t, team, Some(root), "team"))
        .await;
    rig.create_workspace(store, workspace_record(t, child, Some(team), "child"))
        .await;
    rig.create_workspace(store, workspace_record(t, other, Some(root), "other"))
        .await;
    Tree {
        rig,
        tenant_id: t,
        root,
        team,
        child,
        other,
    }
}

fn member(workspace_id: Uuid, key: &str, n: u128) -> ReleaseMember {
    ReleaseMember {
        memory_id: Uuid::from_u128(0x5EED_0000 + n),
        workspace_id,
        claim_key: key.to_owned(),
        version: 1,
        kind: MemoryKind::Memory,
        digest: format!("sha256:{n:064x}"),
        severity: None,
    }
}

fn candidate(
    tenant_id: Uuid,
    workspace_id: Uuid,
    id: u128,
    members: &[ReleaseMember],
) -> ReleaseRecord {
    ReleaseRecord {
        release_id: Uuid::from_u128(0xBE1E_0000 + id),
        tenant_id,
        workspace_id,
        state: ReleaseState::Proposed,
        label: None,
        manifest_digest: manifest_digest(members),
        member_count: u32::try_from(members.len()).expect("few members"),
        breaking: Vec::new(),
        proposer_key_id: Uuid::from_u128(0xA1),
        proposer_person: None,
        proposed_at: EventTime::parse("2026-11-29T00:00:00.000000Z").expect("time"),
        proposed_seq: 0,
        publisher_key_id: None,
        publisher_person: None,
        published_at: None,
        published_seq: None,
        withdrawn_by_key_id: None,
        withdrawn_by_person: None,
        withdrawn_at: None,
        withdraw_reason: None,
        loosens_guardrail: false,
        acknowledged_by_key_id: None,
        acknowledged_by_person: None,
        acknowledged_at: None,
    }
}

impl Tree {
    async fn propose<S: JournalStore>(
        &mut self,
        store: &S,
        workspace_id: Uuid,
        id: u128,
        members: Vec<ReleaseMember>,
    ) -> Uuid {
        let record = candidate(self.tenant_id, workspace_id, id, &members);
        let release_id = record.release_id;
        self.rig
            .commit(
                store,
                oml_app::domain::event_types::WORKSPACE_RELEASE_PROPOSED,
                json!({ "release_id": release_id.to_string() }),
                MetadataFold::ReleaseProposed(Box::new((record, members, Vec::new()))),
                None,
            )
            .await
            .expect("a proposal");
        release_id
    }

    async fn publish<S: JournalStore>(
        &mut self,
        store: &S,
        release_id: Uuid,
        label: &str,
    ) -> Result<(), oml_app::ports::StoreError> {
        self.publish_ending(store, release_id, label, None).await
    }

    /// A publish naming the re-point fix it ends (d13).
    async fn publish_ending<S: JournalStore>(
        &mut self,
        store: &S,
        release_id: Uuid,
        label: &str,
        ends_repoint: Option<Uuid>,
    ) -> Result<(), oml_app::ports::StoreError> {
        self.rig
            .commit(
                store,
                oml_app::domain::event_types::WORKSPACE_RELEASE_RATIFIED,
                json!({ "release_id": release_id.to_string(), "label": label }),
                MetadataFold::ReleaseRatified {
                    release_id,
                    label: label.to_owned(),
                    publisher_key_id: Uuid::from_u128(0xB0),
                    publisher_person: None,
                    ends_repoint,
                    gates: Vec::new(),
                },
                None,
            )
            .await
            .map(|_| ())
    }

    async fn withdraw<S: JournalStore>(
        &mut self,
        store: &S,
        release_id: Uuid,
        loosens_guardrail: bool,
    ) -> Result<(), oml_app::ports::StoreError> {
        self.rig
            .commit(
                store,
                oml_app::domain::event_types::WORKSPACE_RELEASE_WITHDRAWN,
                json!({ "release_id": release_id.to_string() }),
                MetadataFold::ReleaseWithdrawn {
                    release_id,
                    by_key_id: Uuid::from_u128(0xB0),
                    by_person: None,
                    reason: Some("a bad cut".to_owned()),
                    loosens_guardrail,
                },
                None,
            )
            .await
            .map(|_| ())
    }
}

/// A candidate holds no label and reads back with its manifest in order; a
/// publish binds the label once per workspace and a second publish of the
/// label is refused, writing nothing (D3; ADR-0026 d10).
pub async fn a_candidate_holds_no_label_and_a_label_is_bound_once_per_workspace<S: JournalStore>(
    store: S,
) {
    let mut t = tree(&store, 8001).await;
    let members = vec![member(t.team, "b", 2), member(t.child, "a", 1)];
    let first = t.propose(&store, t.team, 1, members.clone()).await;
    let read = store
        .release(t.tenant_id, first)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(read.state, ReleaseState::Proposed);
    assert_eq!(read.label, None);
    assert!(read.proposed_seq > 0, "the commit's seq");
    let mut ordered = members.clone();
    oml_app::domain::release::sort_members(&mut ordered);
    assert_eq!(
        store
            .release_members(t.tenant_id, first)
            .await
            .expect("members"),
        ordered
    );
    assert_eq!(read.manifest_digest, manifest_digest(&members));
    t.publish(&store, first, "1.0.0").await.expect("published");
    let read = store
        .release(t.tenant_id, first)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(read.state, ReleaseState::Published);
    assert_eq!(read.label.as_deref(), Some("1.0.0"));
    assert!(read.published_seq > Some(read.proposed_seq));
    let second = t.propose(&store, t.team, 2, members.clone()).await;
    assert!(
        t.publish(&store, second, "1.0.0").await.is_err(),
        "a label is never bound twice on one workspace"
    );
    let still = store
        .release(t.tenant_id, second)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(
        still.state,
        ReleaseState::Proposed,
        "the refusal wrote nothing"
    );
    assert!(
        t.publish(&store, first, "1.1.0").await.is_err(),
        "a published release is published once"
    );
    let elsewhere = t
        .propose(&store, t.other, 3, vec![member(t.other, "c", 3)])
        .await;
    t.publish(&store, elsewhere, "1.0.0")
        .await
        .expect("another workspace binds its own 1.0.0");
    let listed: Vec<Uuid> = store
        .releases(t.tenant_id, Some(t.team), None)
        .await
        .expect("list")
        .iter()
        .map(|r| r.release_id)
        .collect();
    assert_eq!(listed, vec![first, second]);
    let proposed: Vec<Uuid> = store
        .releases(t.tenant_id, None, Some(ReleaseState::Proposed))
        .await
        .expect("list")
        .iter()
        .map(|r| r.release_id)
        .collect();
    assert_eq!(proposed, vec![second]);
}

/// `latest` resolves over the node and its ancestors to the newest
/// published release, skips a withdrawn one, follows an admin's re-point
/// until a person's next publish there, and `has_release` counts only
/// published and withdrawn releases (ADR-0085 d6, d9, d13; ADR-0084 D4).
pub async fn latest_resolves_over_ancestors_skips_withdrawn_and_follows_a_re_point<
    S: JournalStore,
>(
    store: S,
) {
    let mut t = tree(&store, 8002).await;
    let candidate = t
        .propose(&store, t.team, 1, vec![member(t.team, "a", 1)])
        .await;
    assert_eq!(
        latest(&store, t.tenant_id, t.child).await,
        None,
        "a candidate is not latest"
    );
    assert!(!store.has_release(t.tenant_id, t.child).await.expect("read"));
    t.publish(&store, candidate, "1.0.0")
        .await
        .expect("published");
    assert_eq!(
        latest(&store, t.tenant_id, t.child).await,
        Some(candidate),
        "a child reads its ancestor's"
    );
    assert_eq!(latest(&store, t.tenant_id, t.team).await, Some(candidate));
    assert_eq!(
        latest(&store, t.tenant_id, t.other).await,
        None,
        "a sibling is not covered"
    );
    assert!(store.has_release(t.tenant_id, t.child).await.expect("read"));
    assert!(!store.has_release(t.tenant_id, t.other).await.expect("read"));
    let second = t
        .propose(&store, t.team, 2, vec![member(t.team, "a", 2)])
        .await;
    t.publish(&store, second, "1.1.0").await.expect("published");
    assert_eq!(latest(&store, t.tenant_id, t.child).await, Some(second));
    let pointer = LatestPointer {
        workspace_id: t.team,
        release_id: candidate,
        latest_by: LatestBy::AdminFix,
        fix_id: Some(Uuid::from_u128(0xAC)),
        at: EventTime::parse("2026-11-29T01:00:00.000000Z").expect("time"),
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::ADMIN_ACT,
            json!({}),
            MetadataFold::ReleasePointerSet(pointer.clone()),
            None,
        )
        .await
        .expect("a re-point");
    assert_eq!(
        latest(&store, t.tenant_id, t.child).await,
        Some(candidate),
        "the re-point serves"
    );
    assert_eq!(
        store
            .release_pointer(t.tenant_id, t.team)
            .await
            .expect("read")
            .map(|p| p.release_id),
        Some(candidate)
    );
    let third = t
        .propose(&store, t.team, 3, vec![member(t.team, "a", 3)])
        .await;
    assert!(
        t.publish(&store, third, "1.2.0").await.is_err(),
        "a publish that does not name the re-point it ends commits nothing"
    );
    t.publish_ending(&store, third, "1.2.0", pointer.fix_id)
        .await
        .expect("published");
    assert_eq!(
        latest(&store, t.tenant_id, t.child).await,
        Some(third),
        "a publish ends the re-point"
    );
    assert_eq!(
        store
            .release_pointer(t.tenant_id, t.team)
            .await
            .expect("read"),
        None
    );
    t.withdraw(&store, third, true).await.expect("withdrawn");
    assert_eq!(
        latest(&store, t.tenant_id, t.child).await,
        Some(second),
        "back to the previous"
    );
    let withdrawn = store
        .release(t.tenant_id, third)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(withdrawn.state, ReleaseState::Withdrawn);
    assert_eq!(
        withdrawn.label.as_deref(),
        Some("1.2.0"),
        "it keeps its label"
    );
    assert!(withdrawn.awaits_acknowledgement());
    assert!(
        t.withdraw(&store, third, false).await.is_err(),
        "a withdrawn release is withdrawn once"
    );
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_WITHDRAWAL_ACKNOWLEDGED,
            json!({}),
            MetadataFold::ReleaseAcknowledged {
                release_id: third,
                by_key_id: Uuid::from_u128(0xC0),
                by_person: None,
            },
            None,
        )
        .await
        .expect("acknowledged");
    let acknowledged = store
        .release(t.tenant_id, third)
        .await
        .expect("read")
        .expect("held");
    assert!(!acknowledged.awaits_acknowledgement());
    assert!(acknowledged.acknowledged_at.is_some());
    let _ = t.root;
}

/// A release fix's row, unconfirmed, naming release `target` and no claim
/// (ADR-0089 A3 of 2026-11-30).
fn release_fix(
    t: &Tree,
    fix_id: Uuid,
    act: oml_app::types::FixAct,
    target: Uuid,
) -> oml_app::types::FixRecord {
    let at = EventTime::parse("2026-11-30T01:00:00.000000Z").expect("time");
    oml_app::types::FixRecord {
        fix_id,
        act,
        target_id: target,
        workspace_id: t.team,
        claim_key: String::new(),
        replaced_id: None,
        served_id: None,
        reason: "a bad release".to_owned(),
        loosens_guardrail: false,
        admin_key_id: Uuid::from_u128(0xAD),
        admin_person: oml_app::domain::name::Name::parse("ops").expect("a name"),
        lifecycle_event_id: Uuid::from_u128(0xE0),
        state: oml_app::types::FixState::Unconfirmed,
        fixed_at: at,
        settled_by_key_id: None,
        settled_same_user: None,
        settled_at: None,
        restored_id: None,
        superseded_by: None,
        parent_id: None,
        members: Vec::new(),
    }
}

/// A release fix's folds (ADR-0089 d8; lane A's readings of 2026-11-30):
/// a re-point is cleared only by the fix that set it; a publish that ends a
/// re-point settles its unconfirmed fix `superseded`, naming the release; a
/// withdrawn release is reinstated `published` once, its withdrawal
/// cleared from the row.
pub async fn a_re_point_clears_by_its_own_fix_and_a_publish_supersedes_it<S: JournalStore>(
    store: S,
) {
    use oml_app::types::{FixAct, FixState};
    let mut t = tree(&store, 0x3D).await;
    let first = t
        .propose(&store, t.team, 1, vec![member(t.team, "a", 1)])
        .await;
    t.publish(&store, first, "1.0.0").await.expect("1.0.0");
    let second = t
        .propose(&store, t.team, 2, vec![member(t.team, "a", 2)])
        .await;
    t.publish(&store, second, "1.1.0").await.expect("1.1.0");
    let point = |fix_id: Uuid| LatestPointer {
        workspace_id: t.team,
        release_id: first,
        latest_by: LatestBy::AdminFix,
        fix_id: Some(fix_id),
        at: EventTime::parse("2026-11-30T01:00:00.000000Z").expect("time"),
    };
    let (f1, f2) = (Uuid::from_u128(0xF1), Uuid::from_u128(0xF2));
    for (fix_id, label) in [(f1, "one"), (f2, "two")] {
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::ADMIN_FIX,
                json!({ "fix": label }),
                MetadataFold::AdminFixRecorded(Box::new(release_fix(
                    &t,
                    fix_id,
                    FixAct::ReleaseRepoint,
                    first,
                ))),
                None,
            )
            .await
            .expect("a release fix's row");
    }
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_REPOINTED,
            json!({}),
            MetadataFold::ReleasePointerSet(point(f1)),
            None,
        )
        .await
        .expect("re-pointed");
    assert!(
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_RELEASE_REPOINTED,
                json!({}),
                MetadataFold::ReleasePointerCleared {
                    workspace_id: t.team,
                    fix_id: f2,
                },
                None,
            )
            .await
            .is_err(),
        "another fix's revert clears nothing"
    );
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_REPOINTED,
            json!({}),
            MetadataFold::ReleasePointerCleared {
                workspace_id: t.team,
                fix_id: f1,
            },
            None,
        )
        .await
        .expect("cleared by its own fix");
    assert_eq!(latest(&store, t.tenant_id, t.team).await, Some(second));
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_REPOINTED,
            json!({}),
            MetadataFold::ReleasePointerSet(point(f2)),
            None,
        )
        .await
        .expect("re-pointed again");
    let third = t
        .propose(&store, t.team, 3, vec![member(t.team, "a", 3)])
        .await;
    t.publish_ending(&store, third, "1.2.0", Some(f2))
        .await
        .expect("published");
    let settled = store
        .fix(t.tenant_id, f2)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(settled.state, FixState::Superseded);
    assert_eq!(settled.superseded_by, Some(third));
    t.withdraw(&store, third, true).await.expect("withdrawn");
    let reinstate = MetadataFold::ReleaseReinstated { release_id: third };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_REINSTATED,
            json!({}),
            reinstate.clone(),
            None,
        )
        .await
        .expect("reinstated");
    let row = store
        .release(t.tenant_id, third)
        .await
        .expect("read")
        .expect("held");
    assert_eq!(row.state, ReleaseState::Published);
    assert!(row.withdrawn_at.is_none() && !row.awaits_acknowledgement());
    assert_eq!(latest(&store, t.tenant_id, t.team).await, Some(third));
    assert!(
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_RELEASE_REINSTATED,
                json!({}),
                reinstate,
                None,
            )
            .await
            .is_err(),
        "a published release is reinstated never"
    );
}

async fn latest<S: JournalStore>(store: &S, tenant_id: Uuid, w: Uuid) -> Option<Uuid> {
    store
        .latest_published(tenant_id, w)
        .await
        .expect("read")
        .map(|r| r.release_id)
}

/// Gate records upsert one per gate, a gate run's record and the run read
/// back together, an override replaces only a gate that is recorded, an
/// impact report caches per read scope, and a gate list is pending until
/// one ratification (migrations 0082, 0084; ADR-0086 d3, d6; ADR-0087 d3).
pub async fn gate_records_runs_reports_and_gate_lists_read_back<S: JournalStore>(store: S) {
    use oml_app::domain::release::{Gate, GateList, GateOutcome, GateOverride, GateRecord};
    use oml_app::domain::test_case::Outcome;
    use oml_app::types::{CaseOutcome, GateListProposal, ImpactRecord, TestRunRecord};
    let mut t = tree(&store, 0x6A7E).await;
    let (tenant_id, team) = (t.tenant_id, t.team);
    let members = vec![member(team, "a", 1)];
    let digest = manifest_digest(&members);
    let record = candidate(tenant_id, team, 1, &members);
    let release_id = record.release_id;
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_RELEASE_PROPOSED,
            json!({}),
            MetadataFold::ReleaseProposed(Box::new((
                record,
                members,
                vec![
                    GateRecord::plain(Gate::Scan, &digest, GateOutcome::Passed),
                    GateRecord::plain(Gate::Review, &digest, GateOutcome::Passed),
                ],
            ))),
            None,
        )
        .await
        .expect("a proposal");
    let at = EventTime::parse("2026-11-30T00:00:00.000000Z").expect("time");
    let run_id = Uuid::from_u128(0x7E57);
    let mut tests = GateRecord::plain(Gate::Tests, &digest, GateOutcome::Failed);
    tests.detail = json!({ "run_id": run_id, "scope_digest": "sha256:00", "failing": ["test/a"] });
    let run = TestRunRecord {
        run_id,
        tenant_id,
        workspace_id: team,
        key_id: Uuid::from_u128(0xC1),
        user_root: None,
        against: format!("candidate:{release_id}"),
        release_id: Some(release_id),
        target_digest: digest.clone(),
        scope_digest: "sha256:00".to_owned(),
        server_version: "0.9.0".to_owned(),
        gate: true,
        cases: vec![CaseOutcome {
            claim_key: "test/a".to_owned(),
            artifact_id: Uuid::from_u128(0xCA5E),
            version: 1,
            outcome: Outcome::Fail,
        }],
        results: json!({ "cases": [] }),
        created_at: at.clone(),
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_TEST_RUN,
            json!({}),
            MetadataFold::TestRunRecorded(Box::new((
                run.clone(),
                Some((release_id, tests.clone())),
            ))),
            None,
        )
        .await
        .expect("a gate run");
    let read = store
        .test_run(tenant_id, run_id)
        .await
        .expect("read")
        .expect("the run");
    assert_eq!(read.cases, run.cases);
    assert!(read.gate);
    let since = EventTime::parse("2000-01-01T00:00:00.000000Z").expect("time");
    assert_eq!(
        store
            .test_runs_since(tenant_id, team, &since, true)
            .await
            .expect("count"),
        1,
        "the gate run counts in the gate pool"
    );
    assert_eq!(
        store
            .test_runs_since(tenant_id, team, &since, false)
            .await
            .expect("count"),
        0,
        "and not in the advisory pool (ADR-0086 F1-2)"
    );
    let gates = store
        .release_gates(tenant_id, release_id)
        .await
        .expect("gates");
    let names: Vec<(&str, &str)> = gates
        .iter()
        .map(|g| (g.gate.as_str(), g.outcome.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("scan", "passed"),
            ("review", "passed"),
            ("tests", "failed")
        ]
    );
    assert_eq!(gates[2].failing(), vec!["test/a".to_owned()]);
    let mut overridden = tests.clone();
    overridden.overrides.push(GateOverride {
        item: "test/a".to_owned(),
        reason: "known".to_owned(),
        key_id: Uuid::from_u128(0xB0),
        at: at.as_str().to_owned(),
    });
    overridden.outcome = overridden.settled_outcome();
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_GATE_OVERRIDE,
            json!({}),
            MetadataFold::GateOverridden {
                release_id,
                record: overridden.clone(),
            },
            None,
        )
        .await
        .expect("an override");
    let tests_now = store
        .release_gates(tenant_id, release_id)
        .await
        .expect("gates")
        .into_iter()
        .find(|g| g.gate == Gate::Tests)
        .expect("tests");
    assert_eq!(tests_now.outcome, GateOutcome::Overridden);
    assert_eq!(tests_now.overrides, overridden.overrides);
    let impact = GateRecord::plain(Gate::Impact, &digest, GateOutcome::Failed);
    assert!(
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_GATE_OVERRIDE,
                json!({}),
                MetadataFold::GateOverridden {
                    release_id,
                    record: impact.clone(),
                },
                None,
            )
            .await
            .is_err(),
        "an override of a gate with no record writes nothing"
    );
    let report = |body: &str| ImpactRecord {
        tenant_id,
        release_id,
        workspace_id: team,
        manifest_digest: digest.clone(),
        scope_digest: "sha256:11".to_owned(),
        key_id: Uuid::from_u128(0xB0),
        report: json!({ "body": body }),
        report_digest: format!("sha256:{body}"),
        computed_at: at.clone(),
    };
    for body in ["first", "second"] {
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_IMPACT_REPORT,
                json!({}),
                MetadataFold::ImpactReported(Box::new((
                    report(body),
                    Some(GateRecord::plain(
                        Gate::Impact,
                        &digest,
                        GateOutcome::Passed,
                    )),
                ))),
                None,
            )
            .await
            .expect("a report");
    }
    let cached = store
        .impact_report(tenant_id, release_id, "sha256:11")
        .await
        .expect("read")
        .expect("cached");
    assert_eq!(
        cached.report,
        json!({ "body": "second" }),
        "a later report replaces it"
    );
    assert!(
        store
            .impact_report(tenant_id, release_id, "sha256:22")
            .await
            .expect("read")
            .is_none(),
        "another read scope has its own"
    );
    let proposal = GateListProposal {
        proposal_id: Uuid::from_u128(0x6A7E_1157),
        tenant_id,
        workspace_id: team,
        gates: GateList::from_names(&["impact".to_owned()]).expect("a list"),
        ratified: false,
        proposer_key_id: Uuid::from_u128(0xA1),
        proposer_person: None,
        ratifier_key_id: None,
        proposed_at: at.clone(),
        ratified_at: None,
        ended: None,
        ended_by_key_id: None,
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_GATES_PROPOSED,
            json!({}),
            MetadataFold::GatesProposed(proposal.clone()),
            None,
        )
        .await
        .expect("a proposal");
    let lists = store
        .gate_lists(tenant_id, Some(team))
        .await
        .expect("lists");
    assert_eq!(lists.len(), 1);
    assert!(!lists[0].ratified);
    assert_eq!(lists[0].gates.names(), vec!["impact"]);
    let set = MetadataFold::GatesSet {
        proposal_id: proposal.proposal_id,
        ratifier_key_id: Uuid::from_u128(0xB0),
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_GATES_SET,
            json!({}),
            set,
            None,
        )
        .await
        .expect("a ratification");
    let lists = store.gate_lists(tenant_id, None).await.expect("lists");
    assert!(lists[0].ratified && lists[0].ratifier_key_id == Some(Uuid::from_u128(0xB0)));
    assert!(
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_GATES_SET,
                json!({}),
                MetadataFold::GatesSet {
                    proposal_id: proposal.proposal_id,
                    ratifier_key_id: Uuid::from_u128(0xB1),
                },
                None,
            )
            .await
            .is_err(),
        "a proposal is ratified once"
    );
    // F1-1: a pending proposal ends withdrawn, once, and is then neither
    // ratified nor ended again; a ratified one is never ended.
    let second = GateListProposal {
        proposal_id: Uuid::from_u128(0x6A7E_1158),
        ..proposal.clone()
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_GATES_PROPOSED,
            json!({}),
            MetadataFold::GatesProposed(second.clone()),
            None,
        )
        .await
        .expect("a second proposal");
    let end = |proposal_id| MetadataFold::GatesEnded {
        proposal_id,
        end: oml_app::types::ProposalEnd::Withdrawn,
        key_id: Uuid::from_u128(0xA1),
    };
    t.rig
        .commit(
            &store,
            oml_app::domain::event_types::WORKSPACE_GATES_WITHDRAWN,
            json!({}),
            end(second.proposal_id),
            None,
        )
        .await
        .expect("a withdrawal");
    let lists = store
        .gate_lists(tenant_id, Some(team))
        .await
        .expect("lists");
    let ended = lists
        .iter()
        .find(|p| p.proposal_id == second.proposal_id)
        .expect("the ended row is kept");
    assert_eq!(ended.ended, Some(oml_app::types::ProposalEnd::Withdrawn));
    assert_eq!(ended.ended_by_key_id, Some(Uuid::from_u128(0xA1)));
    assert!(!ended.pending() && !ended.ratified);
    for (event_type, fold) in [
        (
            oml_app::domain::event_types::WORKSPACE_GATES_WITHDRAWN,
            end(second.proposal_id),
        ),
        (
            oml_app::domain::event_types::WORKSPACE_GATES_SET,
            MetadataFold::GatesSet {
                proposal_id: second.proposal_id,
                ratifier_key_id: Uuid::from_u128(0xB0),
            },
        ),
        (
            oml_app::domain::event_types::WORKSPACE_GATES_WITHDRAWN,
            end(proposal.proposal_id),
        ),
    ] {
        assert!(
            t.rig
                .commit(&store, event_type, json!({}), fold, None)
                .await
                .is_err(),
            "{event_type}: only a pending proposal ends or is ratified"
        );
    }
}

/// One member is read by its claim, the same row the whole manifest
/// holds for it; a claim, a workspace or a release the manifest does not
/// hold reads none (ADR-0085 d6; #550).
pub async fn one_member_is_read_by_its_claim_as_the_manifest_holds_it<S: JournalStore>(store: S) {
    let mut t = tree(&store, 8005).await;
    let members = vec![member(t.team, "b", 2), member(t.child, "a", 1)];
    let release = t.propose(&store, t.team, 1, members.clone()).await;
    let whole = store
        .release_members(t.tenant_id, release)
        .await
        .expect("members");
    for m in &whole {
        assert_eq!(
            store
                .release_member(t.tenant_id, release, m.workspace_id, &m.claim_key)
                .await
                .expect("a member"),
            Some(m.clone()),
            "{}",
            m.claim_key
        );
    }
    for (workspace, key, release_id) in [
        (t.team, "a", release),
        (t.child, "b", release),
        (t.other, "b", release),
        (t.team, "b", Uuid::from_u128(0xBE1E_FFFF)),
    ] {
        assert_eq!(
            store
                .release_member(t.tenant_id, release_id, workspace, key)
                .await
                .expect("a read"),
            None,
            "{key} in {workspace}"
        );
    }
    assert_eq!(
        store
            .release_member(Uuid::from_u128(0xDEAD), release, t.team, "b")
            .await
            .expect("a read"),
        None,
        "another tenant reads none"
    );
}

/// Every release port law, each over a fresh store from `make`.
/// An advisory run by a key of an account counts once on that account's
/// `test_runs` meter, which the account's usage read answers for the UTC
/// month of the run; a run by a key of no account counts on none (ADR-0086
/// d5, note of 2026-12-03; #554).
pub async fn a_test_run_counts_on_its_accounts_usage_in_its_month<S: JournalStore>(store: S) {
    use oml_app::domain::test_case::Outcome;
    use oml_app::types::{CaseOutcome, TestRunRecord};
    let mut t = tree(&store, 0x7E55).await;
    let (tenant_id, team) = (t.tenant_id, t.team);
    let account = Uuid::from_u128(0xACC0_7E55);
    let run = |n: u128, user_root: Option<Uuid>| TestRunRecord {
        run_id: Uuid::from_u128(0x7E55_0000 + n),
        tenant_id,
        workspace_id: team,
        key_id: Uuid::from_u128(0xC2),
        user_root,
        against: "tip".to_owned(),
        release_id: None,
        target_digest: "sha256:00".to_owned(),
        scope_digest: "sha256:00".to_owned(),
        server_version: "0.9.1".to_owned(),
        gate: false,
        cases: vec![CaseOutcome {
            claim_key: "test/a".to_owned(),
            artifact_id: Uuid::from_u128(0xCA5E),
            version: 1,
            outcome: Outcome::Pass,
        }],
        results: json!({ "cases": [] }),
        created_at: EventTime::parse("2026-10-29T13:00:00.000000Z").expect("time"),
    };
    for (n, user_root) in [(1, Some(account)), (2, Some(account)), (3, None)] {
        t.rig
            .commit(
                &store,
                oml_app::domain::event_types::WORKSPACE_TEST_RUN,
                json!({}),
                MetadataFold::TestRunRecorded(Box::new((run(n, user_root), None))),
                None,
            )
            .await
            .expect("an advisory run");
    }
    // The rig's clock: every event of this chain is on 2026-10-29.
    let october = EventTime::parse("2026-10-31T23:59:59.000000Z").expect("time");
    let usage = store
        .user_usage(tenant_id, account, &october)
        .await
        .expect("usage");
    assert_eq!(
        usage.test_runs, 2,
        "the account's two runs, the third is no one's"
    );
    assert_eq!(
        usage.meter(oml_app::domain::usage::Meter::TestRuns),
        2,
        "the meter reads the same count"
    );
    let november = EventTime::parse("2026-11-01T00:00:00.000000Z").expect("time");
    assert_eq!(
        store
            .user_usage(tenant_id, account, &november)
            .await
            .expect("usage")
            .test_runs,
        0,
        "a flow counts in its own month alone"
    );
}

pub async fn run_release_suite<S, F, Fut>(make: F)
where
    S: JournalStore,
    F: Fn() -> Fut,
    Fut: core::future::Future<Output = S>,
{
    Box::pin(a_candidate_holds_no_label_and_a_label_is_bound_once_per_workspace(make().await))
        .await;
    Box::pin(latest_resolves_over_ancestors_skips_withdrawn_and_follows_a_re_point(make().await))
        .await;
    Box::pin(a_re_point_clears_by_its_own_fix_and_a_publish_supersedes_it(make().await)).await;
    Box::pin(one_member_is_read_by_its_claim_as_the_manifest_holds_it(
        make().await,
    ))
    .await;
    Box::pin(gate_records_runs_reports_and_gate_lists_read_back(
        make().await,
    ))
    .await;
    Box::pin(a_test_run_counts_on_its_accounts_usage_in_its_month(
        make().await,
    ))
    .await;
}
