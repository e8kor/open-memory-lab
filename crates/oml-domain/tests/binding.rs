//! A key's binding as pure functions: its stored form, its defaults, which
//! way a change moves it and who may make it, and how one workspace of a read
//! resolves under it (ADR-0085 d5, d6, d7, D2, O2, O3, O7; decisions 2, 3 and
//! 4 of 2026-11-29).

use std::collections::BTreeMap;

use oml_domain::WorkspaceStatus::{Development, Frozen, Protected};
use oml_domain::binding::{
    Binding, BindingActor, BindingRefusal, Direction, KeyBinding, NamedRelease, Reach, ReadKind,
    Resolution, TipMark, WorkspaceFacts, change_check, default_binding, direction, resolve,
    tip_issuance,
};
use oml_domain::model::UsedBy;
use serde_json::json;
use uuid::Uuid;

fn pin(ws: Uuid, label: &str) -> Binding {
    Binding::Pin(BTreeMap::from([(ws, label.to_owned())]))
}

fn facts(status: oml_domain::WorkspaceStatus, reach: Reach) -> WorkspaceFacts {
    WorkspaceFacts {
        status,
        universe: false,
        holds_approved: true,
        reach,
        release: None,
    }
}

const RELEASE: NamedRelease = NamedRelease {
    release_id: Uuid::from_u128(7),
    withdrawn: false,
};

#[test]
fn a_binding_reads_back_as_it_was_written() {
    let ws = Uuid::from_u128(1);
    for binding in [
        KeyBinding::from(Binding::Tip),
        KeyBinding::from(Binding::Latest),
        KeyBinding::from(pin(ws, "1.2.0")),
        KeyBinding {
            binding: Binding::Tip,
            one_person: true,
            reviewer_tip: false,
        },
        KeyBinding {
            binding: Binding::Tip,
            one_person: false,
            reviewer_tip: true,
        },
    ] {
        assert_eq!(KeyBinding::from_json(&binding.to_json()), Ok(binding));
    }
    assert_eq!(
        KeyBinding::default().to_json(),
        json!({"kind": "tip"}),
        "the column default of migration 0081"
    );
}

#[test]
fn a_binding_that_is_not_one_is_refused_by_name() {
    assert_eq!(
        KeyBinding::from_json(&json!({"kind": "candidate"}))
            .unwrap_err()
            .reason(),
        "unknown_kind"
    );
    assert_eq!(
        KeyBinding::from_json(&json!({"kind": "pin", "pins": {}}))
            .unwrap_err()
            .reason(),
        "malformed_pin"
    );
    assert_eq!(
        KeyBinding::from_json(&json!({"kind": "pin", "pins": {"payments": "1.0.0"}}))
            .unwrap_err()
            .reason(),
        "malformed_pin"
    );
}

#[test]
fn a_person_key_and_a_user_root_key_default_to_tip_and_other_agent_keys_to_latest() {
    assert_eq!(default_binding(UsedBy::Person, false), Binding::Tip);
    assert_eq!(default_binding(UsedBy::Agent, true), Binding::Tip);
    assert_eq!(default_binding(UsedBy::Agent, false), Binding::Latest);
    assert_eq!(default_binding(UsedBy::Service, false), Binding::Latest);
}

#[test]
fn widening_is_toward_newer_content() {
    let ws = Uuid::from_u128(1);
    assert_eq!(direction(&Binding::Latest, &Binding::Tip), Direction::Widen);
    assert_eq!(
        direction(&pin(ws, "1.0.0"), &Binding::Latest),
        Direction::Widen
    );
    assert_eq!(
        direction(&pin(ws, "1.0.0"), &pin(ws, "1.10.0")),
        Direction::Widen
    );
    assert_eq!(
        direction(&Binding::Tip, &Binding::Latest),
        Direction::Narrow
    );
    assert_eq!(
        direction(&Binding::Latest, &pin(ws, "2.0.0")),
        Direction::Narrow
    );
    assert_eq!(
        direction(&pin(ws, "2.0.0"), &pin(ws, "1.9.9")),
        Direction::Narrow
    );
    assert_eq!(
        direction(&Binding::Latest, &Binding::Latest),
        Direction::Same
    );
}

#[test]
fn an_admin_key_narrows_a_binding_and_is_refused_widening() {
    assert_eq!(
        change_check(&Binding::Tip, &Binding::Latest, BindingActor::Admin),
        Ok(Direction::Narrow)
    );
    assert_eq!(
        change_check(&Binding::Latest, &Binding::Tip, BindingActor::Admin),
        Err(BindingRefusal::AdminWidens)
    );
}

#[test]
fn a_key_never_changes_its_own_binding() {
    for (from, to) in [
        (Binding::Tip, Binding::Latest),
        (Binding::Latest, Binding::Tip),
    ] {
        assert_eq!(
            change_check(&from, &to, BindingActor::Itself),
            Err(BindingRefusal::OwnBinding)
        );
    }
}

#[test]
fn the_issuer_and_the_own_person_widen_and_any_other_key_is_refused() {
    for actor in [BindingActor::Issuer, BindingActor::OwnPerson] {
        assert_eq!(
            change_check(&Binding::Latest, &Binding::Tip, actor),
            Ok(Direction::Widen)
        );
    }
    assert_eq!(
        change_check(&Binding::Latest, &Binding::Tip, BindingActor::Other),
        Err(BindingRefusal::NotWidener)
    );
}

#[test]
fn a_reviewer_key_moves_a_pin_to_a_newer_label_and_nothing_else() {
    let ws = Uuid::from_u128(1);
    assert_eq!(
        change_check(
            &pin(ws, "1.0.0"),
            &pin(ws, "1.1.0"),
            BindingActor::PinReviewer
        ),
        Ok(Direction::Widen)
    );
    assert_eq!(
        change_check(
            &pin(ws, "1.0.0"),
            &Binding::Latest,
            BindingActor::PinReviewer
        ),
        Err(BindingRefusal::NotPinMove),
        "a pin widens to latest only by the admin issuing a key at latest (O7)"
    );
    assert_eq!(
        change_check(&Binding::Latest, &Binding::Tip, BindingActor::PinReviewer),
        Err(BindingRefusal::NotPinMove)
    );
}

#[test]
fn a_tip_key_reads_the_tip_in_its_scope_whatever_the_place() {
    for status in [Development, Protected, Frozen] {
        assert_eq!(
            resolve(
                &Binding::Tip,
                &facts(status, Reach::Scope),
                ReadKind::Ordinary
            ),
            Resolution::Tip
        );
    }
}

#[test]
fn a_latest_key_reads_the_named_release_where_one_is_published() {
    let f = WorkspaceFacts {
        release: Some(RELEASE),
        ..facts(Protected, Reach::Scope)
    };
    assert_eq!(
        resolve(&Binding::Latest, &f, ReadKind::Ordinary),
        Resolution::Release(RELEASE)
    );
}

#[test]
fn a_latest_key_on_a_protected_workspace_with_no_release_is_refused_none_published() {
    for status in [Protected, Frozen] {
        assert_eq!(
            resolve(
                &Binding::Latest,
                &facts(status, Reach::Scope),
                ReadKind::Ordinary
            ),
            Resolution::Refuse
        );
    }
}

#[test]
fn a_latest_key_with_no_release_in_an_open_workspace_falls_back_to_the_tip() {
    assert_eq!(
        resolve(
            &Binding::Latest,
            &facts(Development, Reach::Scope),
            ReadKind::Ordinary
        ),
        Resolution::Fallback
    );
}

#[test]
fn a_protected_workspace_that_holds_no_approved_claim_is_not_refused() {
    let f = WorkspaceFacts {
        holds_approved: false,
        ..facts(Protected, Reach::Scope)
    };
    assert_eq!(
        resolve(&Binding::Latest, &f, ReadKind::Ordinary),
        Resolution::Fallback
    );
}

#[test]
fn universe_is_read_at_its_promoted_rows_by_every_key() {
    let f = WorkspaceFacts {
        universe: true,
        ..facts(Protected, Reach::Scope)
    };
    for binding in [Binding::Tip, Binding::Latest] {
        assert_eq!(resolve(&binding, &f, ReadKind::Ordinary), Resolution::Tip);
    }
    let source = WorkspaceFacts {
        reach: Reach::Federated,
        ..f
    };
    assert_eq!(
        resolve(&Binding::Tip, &source, ReadKind::Ordinary),
        Resolution::Tip
    );
}

#[test]
fn the_guardrail_set_read_is_served_the_tip_marked_rather_than_refused() {
    assert_eq!(
        resolve(
            &Binding::Latest,
            &facts(Protected, Reach::Scope),
            ReadKind::GuardrailSet
        ),
        Resolution::Fallback
    );
}

#[test]
fn a_public_node_outside_the_scope_with_no_release_is_skipped_for_a_latest_key() {
    assert_eq!(
        resolve(
            &Binding::Latest,
            &facts(Protected, Reach::Public),
            ReadKind::Ordinary
        ),
        Resolution::Skip
    );
    assert_eq!(
        resolve(
            &Binding::Tip,
            &facts(Protected, Reach::Public),
            ReadKind::Ordinary
        ),
        Resolution::Tip,
        "a tip key reads a public node as today"
    );
}

#[test]
fn a_federated_source_is_read_at_its_latest_release_for_every_key() {
    let with = WorkspaceFacts {
        release: Some(RELEASE),
        ..facts(Development, Reach::Federated)
    };
    let without = facts(Protected, Reach::Federated);
    for binding in [Binding::Tip, Binding::Latest] {
        assert_eq!(
            resolve(&binding, &with, ReadKind::Ordinary),
            Resolution::Release(RELEASE)
        );
        assert_eq!(
            resolve(&binding, &without, ReadKind::Ordinary),
            Resolution::Skip
        );
    }
}

#[test]
fn a_pin_resolves_on_the_nearest_pinned_ancestor_and_otherwise_as_latest() {
    let (root, team, child) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let binding = pin(team, "1.0.0");
    assert_eq!(binding.pin_for(&[child, team, root]), Some((team, "1.0.0")));
    assert_eq!(binding.pin_for(&[root]), None);
}

#[test]
fn an_agent_key_at_tip_outside_a_user_root_is_admitted_in_progress_or_in_a_one_person_tenant() {
    assert_eq!(tip_issuance(true, 3, false), Some(TipMark::Unmarked));
    assert_eq!(
        tip_issuance(false, 1, false),
        Some(TipMark::OnePerson),
        "marked one_person"
    );
    assert_eq!(tip_issuance(false, 2, false), None);
    assert_eq!(tip_issuance(false, 0, false), None);
}

/// R1(b) of 2026-12-01: an admin, or a person who reviews the key's
/// workspace, issues it at `tip` whatever the person count, marked
/// `reviewer_tip`; decision 4's one-person path and d7's in-progress
/// audience keep their own marks.
#[test]
fn an_admin_or_a_reviewer_of_the_workspace_issues_an_agent_key_at_tip_marked_reviewer_tip() {
    assert_eq!(tip_issuance(false, 2, true), Some(TipMark::ReviewerTip));
    assert_eq!(tip_issuance(false, 0, true), Some(TipMark::ReviewerTip));
    assert_eq!(tip_issuance(false, 1, true), Some(TipMark::OnePerson));
    assert_eq!(tip_issuance(true, 2, true), Some(TipMark::Unmarked));
}

#[test]
fn an_added_child_pin_that_serves_newer_content_widens() {
    let (parent, child) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let from = pin(parent, "1.0.0");
    let to = Binding::Pin([(parent, "1.0.0".to_owned()), (child, "3.0.0".to_owned())].into());
    assert_eq!(
        oml_domain::binding::direction_over(&from, &to, &[child].into()),
        Direction::Widen
    );
    assert_eq!(
        oml_domain::binding::direction_over(&from, &to, &Default::default()),
        Direction::Narrow,
        "an added entry the application found no newer narrows"
    );
}
