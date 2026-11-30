//! An impact report's pure parts (ADR-0087 d4, d5, d7): the names a
//! release newly shadows or is newly shadowed by on a receiving chain, a
//! finding's id, and the report's digest. The report itself is computed by
//! the application under the caller's own reads (d1).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::envelope::sha256_digest_string;
use crate::jcs::canonical_bytes;

/// The sentence every report's header carries (d1).
pub const COVERAGE: &str =
    "computed over the workspaces this key reads; workspaces it does not read are not covered";

/// The sentence the guardrail section carries (d5).
pub const GUARDRAIL_COVERAGE: &str =
    "guardrail overlap is tested against the suite's guardrail cases alone; a rule overlap no case shows is not reported";

/// The kind of a finding (d7): the first three block until a ratifier
/// overrides them; near-copies and document collisions are advisory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FindingKind {
    /// A skill name newly shadowed in a receiving scope (d4).
    Shadowed,
    /// A guardrail case whose decision changes in a receiving scope (d5).
    GuardrailCase,
    /// A breaking item in ADR-0085 d10's sense.
    Breaking,
    /// A near-copy of a changed item in a workspace the caller reads (d3).
    NearCopy,
    /// A document key the release adds that a receiving workspace holds
    /// too (d4).
    DocumentCollision,
}

impl FindingKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            FindingKind::Shadowed => "shadowed",
            FindingKind::GuardrailCase => "guardrail_case",
            FindingKind::Breaking => "breaking",
            FindingKind::NearCopy => "near_copy",
            FindingKind::DocumentCollision => "document_collision",
        }
    }

    /// Whether the finding blocks gate 4 until overridden (d7).
    #[must_use]
    pub fn blocking(self) -> bool {
        matches!(
            self,
            FindingKind::Shadowed | FindingKind::GuardrailCase | FindingKind::Breaking
        )
    }
}

/// A finding's id, which an override names: the kind, the receiving scope
/// and the subject, joined by `:`; stable for one candidate and one read
/// scope.
#[must_use]
pub fn finding_id(kind: FindingKind, scope: &uuid::Uuid, subject: &str) -> String {
    format!("{}:{scope}:{subject}", kind.as_str())
}

/// One offered command at a scope and the places it shadows.
pub type Shadowing = (String, Vec<String>);

/// The `(command, shadowed place)` pairs `after` holds that `before` does
/// not (d4): each name the release would newly shadow, or newly be
/// shadowed by, at one receiving scope.
#[must_use]
pub fn newly_shadowed(before: &[Shadowing], after: &[Shadowing]) -> Vec<(String, String)> {
    let old: BTreeSet<(&str, &str)> = before
        .iter()
        .flat_map(|(c, places)| places.iter().map(move |p| (c.as_str(), p.as_str())))
        .collect();
    let mut out: Vec<(String, String)> = after
        .iter()
        .flat_map(|(c, places)| places.iter().map(move |p| (c.clone(), p.clone())))
        .filter(|(c, p)| !old.contains(&(c.as_str(), p.as_str())))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A report's digest, over its canonical form (d7).
#[must_use]
pub fn report_digest(report: &Value) -> String {
    sha256_digest_string(&canonical_bytes(report).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_shadowing_the_release_adds_is_new() {
        let before = vec![("deploy".to_owned(), vec!["acme/team".to_owned()])];
        let after = vec![
            ("deploy".to_owned(), vec!["acme/team".to_owned()]),
            ("refund".to_owned(), vec!["acme".to_owned()]),
        ];
        assert_eq!(
            newly_shadowed(&before, &after),
            vec![("refund".to_owned(), "acme".to_owned())]
        );
    }

    #[test]
    fn shadowing_guardrail_changes_and_breaking_items_block_and_the_rest_advise() {
        assert!(FindingKind::Shadowed.blocking());
        assert!(FindingKind::GuardrailCase.blocking());
        assert!(FindingKind::Breaking.blocking());
        assert!(!FindingKind::NearCopy.blocking());
        assert!(!FindingKind::DocumentCollision.blocking());
    }
}
