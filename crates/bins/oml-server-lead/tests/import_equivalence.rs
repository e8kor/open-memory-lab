//! The import's equivalence over the compiled formats (ADR-0084 decision
//! 12, ADR-0056 d11; #473): one law per format, and each precondition that
//! keeps two versions apart however alike their sources read.

use serde_json::{Value, json};

use oml_app::app::{ComparedVersion, equivalent_versions};
use oml_app::domain::MemoryKind;
use oml_app::domain::guardrail::Severity;
use oml_app::domain::valid_time::ValidTime;

fn line(format: Option<&str>, text: &str) -> oml_bundle::VersionLine {
    oml_bundle::VersionLine {
        artifact_id: "art-1".to_owned(),
        version: 2,
        claim_key: "config".to_owned(),
        workspace: "universe.ada.notes".to_owned(),
        kind: "memory".to_owned(),
        format: format.map(str::to_owned),
        title: format.map(|_| "The config".to_owned()),
        state: oml_bundle::State::Promoted,
        retirement: false,
        replaces: Some(1),
        simulation_id: None,
        text: Some(text.to_owned()),
        body: None,
        plaintext_digest: oml_bundle::sha256_digest(text.as_bytes()),
        anchor: Value::Null,
        valid_from: None,
        valid_until: None,
        skill: None,
        document: None,
        test: None,
        guardrail: None,
        derives_from: Vec::new(),
        origin: json!({"kind": "manual"}),
        attachments: Vec::new(),
        author: oml_bundle::Author {
            used_by: "person".to_owned(),
            same_user: false,
            pseudonym: "b".repeat(64),
        },
        created_at: "2026-11-01T10:00:00.000000Z".to_owned(),
        promoted_at: Some("2026-11-01T11:00:00.000000Z".to_owned()),
        source_event: None,
    }
}

fn target<'a>(media_type: &'a str, body: &'a str, valid: &'a ValidTime) -> ComparedVersion<'a> {
    ComparedVersion {
        claim_key: "config",
        kind: MemoryKind::Memory,
        media_type,
        title: Some("The config"),
        kind_fields: None,
        guardrail: None,
        anchor: None,
        valid,
        retirement: false,
        body,
    }
}

fn equivalent(v: &oml_bundle::VersionLine, t: &ComparedVersion<'_>) -> bool {
    let formats = oml_format::compiled();
    equivalent_versions(&*formats, v, v.text.as_deref().unwrap_or_default(), t)
}

#[test]
fn a_json_claim_whose_keys_are_reordered_imports_as_equivalent() {
    let open = ValidTime::default();
    let old = "{\"a\":1,\"b\":{\"c\":2}}";
    let new = "{\n \"b\": {\"c\": 2},\n \"a\": 1\n}";
    assert!(equivalent(
        &line(Some("application/json"), new),
        &target("application/json", old, &open)
    ));
    assert!(!equivalent(
        &line(Some("application/json"), "{\"a\":2,\"b\":{\"c\":2}}"),
        &target("application/json", old, &open)
    ));
}

#[test]
fn a_yaml_claim_indented_again_imports_as_equivalent() {
    let open = ValidTime::default();
    assert!(equivalent(
        &line(Some("application/yaml"), "a:\n      b: 1\n"),
        &target("application/yaml", "a:\n  b: 1\n", &open)
    ));
    assert!(!equivalent(
        &line(Some("application/yaml"), "a:\n  b: 2\n"),
        &target("application/yaml", "a:\n  b: 1\n", &open)
    ));
}

#[test]
fn a_mermaid_claim_reflowed_imports_as_equivalent() {
    let open = ValidTime::default();
    let m = "text/vnd.oml.mermaid";
    assert!(equivalent(
        &line(Some(m), "flowchart LR\n\n    A --> B\n"),
        &target(m, "flowchart LR\n A --> B\n", &open)
    ));
    assert!(!equivalent(
        &line(Some(m), "flowchart LR\n  A --> B\n  B --> C\n"),
        &target(m, "flowchart LR\n A --> B\n", &open)
    ));
}

#[test]
fn a_code_claim_whose_indentation_changed_imports_as_equivalent() {
    let open = ValidTime::default();
    let c = "text/vnd.oml.code; lang=rust";
    assert!(equivalent(
        &line(Some(c), "fn a() {\n\t1\n}\n\n"),
        &target(c, "fn a() {\n    1\n}\n", &open)
    ));
    assert!(!equivalent(
        &line(Some(c), "fn a() { 2 }"),
        &target(c, "fn a() { 1 }", &open)
    ));
}

#[test]
fn prose_that_differs_is_never_equivalent() {
    let open = ValidTime::default();
    assert!(!equivalent(
        &line(None, "Deploys go out on Tuesdays. "),
        &target("text/plain", "Deploys go out on Tuesdays.", &open)
    ));
}

#[test]
fn an_equivalent_source_under_another_media_type_title_or_valid_time_is_a_change() {
    let open = ValidTime::default();
    let old = "{\"a\":1}";
    let new = "{ \"a\": 1 }";
    // Another media type.
    assert!(!equivalent(
        &line(Some("application/yaml"), "a: 1\n"),
        &target("application/json", old, &open)
    ));
    // Another title.
    let mut retitled = line(Some("application/json"), new);
    retitled.title = Some("Another".to_owned());
    assert!(!equivalent(
        &retitled,
        &target("application/json", old, &open)
    ));
    // Another valid time.
    let mut dated = line(Some("application/json"), new);
    dated.valid_from = Some("2026-01-01".to_owned());
    assert!(!equivalent(&dated, &target("application/json", old, &open)));
    // Another claim key.
    let mut moved = line(Some("application/json"), new);
    moved.claim_key = "other".to_owned();
    assert!(!equivalent(&moved, &target("application/json", old, &open)));
}

#[test]
fn a_guardrail_whose_severity_changed_is_a_change_though_its_text_is_equivalent() {
    let open = ValidTime::default();
    let rule = json!({"tool": "Bash"});
    let mut v = line(Some("application/json"), "{ \"a\": 1 }");
    v.kind = "guardrail".to_owned();
    v.guardrail = Some(json!({"severity": "must", "rule": rule}));
    let mut t = target("application/json", "{\"a\":1}", &open);
    t.kind = MemoryKind::Guardrail;
    t.guardrail = Some((Severity::Should, Some(&rule)));
    assert!(!equivalent(&v, &t));
    t.guardrail = Some((Severity::Must, Some(&rule)));
    assert!(equivalent(&v, &t));
}
