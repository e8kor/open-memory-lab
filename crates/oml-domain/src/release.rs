//! Workspace releases (ADR-0085 d1-d4, d9, d10, d13; the amendments of
//! 2026-11-18, D3, and of 2026-11-19, O4): a candidate is a manifest of
//! promoted tips fixed at the cut and named by an id; one person proposes
//! it and another publishes it, binding a semantic-version label; a
//! withdrawal returns `latest` readers to the previous release. This module
//! holds the pure parts: the states, the manifest and its digest, the label
//! rules, the breaking items of d10 and the loosening test of d9.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::envelope::{EventTime, sha256_digest_string};
use crate::jcs::canonical_bytes;
use crate::model::MemoryKind;
use crate::name::Name;

/// A release's state (ADR-0085 d2). `proposed` is a candidate, addressed by
/// its id; `published` holds a label; `withdrawn` keeps its label and stays
/// listed; `refused` keeps its id and never holds a label (D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ReleaseState {
    Proposed,
    Published,
    Withdrawn,
    Refused,
}

impl ReleaseState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ReleaseState::Proposed => "proposed",
            ReleaseState::Published => "published",
            ReleaseState::Withdrawn => "withdrawn",
            ReleaseState::Refused => "refused",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "proposed" => ReleaseState::Proposed,
            "published" => ReleaseState::Published,
            "withdrawn" => ReleaseState::Withdrawn,
            "refused" => ReleaseState::Refused,
            _ => return None,
        })
    }
}

/// Why a cut or a publish is refused, `workspace.release_refused` with
/// `details.reason` (ADR-0085 d1, d3, d4, d10; D3; the `same_user_only`
/// amendment of 2026-11-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseRefusal {
    /// A node of the subtree has an in-progress root other than the
    /// release node's (d3).
    CrossesInProgress,
    /// The node is a user root or lies under one (d4, d17).
    UserRoot,
    /// A member would be a version an unconfirmed admin fix serves (d1).
    UnconfirmedFix,
    /// A member's only approving verdict is marked `same_user`.
    SameUserOnly,
    /// A label that does not raise the major number over the latest
    /// published release, for a candidate with a breaking item (D3).
    LabelNotMajor,
    /// A label that is not `MAJOR.MINOR.PATCH`.
    LabelInvalid,
    /// A label the workspace already published, or one not above the latest
    /// published release's (ADR-0026 d1, d10).
    LabelTaken,
    /// A member draws a veto or a hold on its re-scan under the current
    /// rules: gate 1 of ADR-0086 d6, which has no override.
    Scan,
    /// The release is not in the state the act needs (a publish of a
    /// release no longer proposed, a withdrawal of one not published, an
    /// acknowledgement of one with nothing to acknowledge).
    State,
    /// An admin's re-point names a release that is not earlier than its
    /// workspace's `latest` (ADR-0085 d13; A3 of 2026-11-30).
    NotEarlier,
    /// A gate the workspace's list applies is not cleared for the
    /// candidate's digest: gate 3 or 4 not recorded, failing, or not
    /// overridden in full (ADR-0086 d6 gate 5).
    Gates,
}

impl ReleaseRefusal {
    /// `details.reason`.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            ReleaseRefusal::CrossesInProgress => "crosses_in_progress",
            ReleaseRefusal::UserRoot => "user_root",
            ReleaseRefusal::UnconfirmedFix => "unconfirmed_fix",
            ReleaseRefusal::SameUserOnly => "same_user_only",
            ReleaseRefusal::LabelNotMajor => "label_not_major",
            ReleaseRefusal::LabelInvalid => "label_invalid",
            ReleaseRefusal::LabelTaken => "label_taken",
            ReleaseRefusal::Scan => "scan",
            ReleaseRefusal::State => "state",
            ReleaseRefusal::NotEarlier => "not_earlier",
            ReleaseRefusal::Gates => "gates",
        }
    }
}

/// A semantic-version label, `MAJOR.MINOR.PATCH` with no leading zeros
/// (ADR-0085 d2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Label {
    /// # Errors
    /// [`ReleaseRefusal::LabelInvalid`] for any other shape.
    pub fn parse(s: &str) -> Result<Self, ReleaseRefusal> {
        let part = |p: &str| -> Result<u64, ReleaseRefusal> {
            if p.is_empty()
                || !p.bytes().all(|b| b.is_ascii_digit())
                || (p.len() > 1 && p.starts_with('0'))
            {
                return Err(ReleaseRefusal::LabelInvalid);
            }
            p.parse().map_err(|_| ReleaseRefusal::LabelInvalid)
        };
        let mut parts = s.split('.');
        let (Some(a), Some(b), Some(c), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(ReleaseRefusal::LabelInvalid);
        };
        Ok(Label {
            major: part(a)?,
            minor: part(b)?,
            patch: part(c)?,
        })
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The label check at publish (D3; ADR-0026 d1, d10): a label above every
/// label the workspace ever bound, withdrawn ones included, since a label
/// is never reused, and, for a candidate holding a breaking item, a major
/// number above the latest published release's, the release its breaking
/// items were computed against (the fix-round reading of 2026-12-01;
/// review finding write-8).
///
/// # Errors
/// [`ReleaseRefusal::LabelTaken`] for a label not above `bound`, and
/// [`ReleaseRefusal::LabelNotMajor`] for a breaking candidate whose label
/// keeps `published`'s major number.
pub fn check_label(
    label: Label,
    bound: Option<Label>,
    published: Option<Label>,
    breaking: bool,
) -> Result<(), ReleaseRefusal> {
    if bound.is_some_and(|bound| label <= bound) {
        return Err(ReleaseRefusal::LabelTaken);
    }
    if breaking && published.is_some_and(|published| label.major <= published.major) {
        return Err(ReleaseRefusal::LabelNotMajor);
    }
    Ok(())
}

/// One manifest entry (ADR-0085 d1): the promoted tip of one claim key in
/// the release's subtree at the cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseMember {
    /// The version's id, `artifact_id` on the wire.
    pub memory_id: Uuid,
    pub workspace_id: Uuid,
    pub claim_key: String,
    pub version: u32,
    pub kind: MemoryKind,
    /// The version's plaintext digest, `sha256:<hex>`.
    pub digest: String,
    /// A guardrail's severity (`never`, `must`, `should`), for d9's and
    /// d10's comparisons; `None` on every other kind.
    pub severity: Option<String>,
}

impl ReleaseMember {
    fn manifest_value(&self) -> Value {
        json!({
            "artifact_id": self.memory_id.to_string(),
            "workspace_id": self.workspace_id.to_string(),
            "claim_key": self.claim_key,
            "version": self.version,
            "kind": self.kind.as_str(),
            "digest": self.digest,
            "severity": self.severity,
        })
    }

    /// The member's claim, as d10 compares two manifests.
    #[must_use]
    pub fn claim(&self) -> (Uuid, &str) {
        (self.workspace_id, self.claim_key.as_str())
    }
}

/// Members in the manifest's order: by workspace, claim key and version.
pub fn sort_members(members: &mut [ReleaseMember]) {
    members.sort_by(|a, b| {
        (a.workspace_id, a.claim_key.as_str(), a.version).cmp(&(
            b.workspace_id,
            b.claim_key.as_str(),
            b.version,
        ))
    });
}

/// The manifest's digest, `sha256:<hex>` of the JCS bytes of its members in
/// [`sort_members`] order, as `workspace.release_proposed` signs it (d1).
#[must_use]
pub fn manifest_digest(members: &[ReleaseMember]) -> String {
    let mut sorted = members.to_vec();
    sort_members(&mut sorted);
    let value = Value::Array(sorted.iter().map(ReleaseMember::manifest_value).collect());
    let bytes = canonical_bytes(&value).unwrap_or_default();
    sha256_digest_string(&bytes)
}

/// A breaking item of d10, against the baseline release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakingItem {
    pub workspace_id: Uuid,
    pub claim_key: String,
    pub kind: MemoryKind,
    /// `dropped` (the key is gone: a skill retired, dropped or renamed, a
    /// guardrail retired or dropped, a document key removed) or
    /// `lower_severity` (a guardrail held at a lower severity).
    pub change: &'static str,
}

impl BreakingItem {
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "workspace_id": self.workspace_id.to_string(),
            "claim_key": self.claim_key,
            "kind": self.kind.as_str(),
            "change": self.change,
        })
    }
}

/// How strict a guardrail severity is: `never` above `must` above `should`.
fn strictness(severity: Option<&str>) -> u8 {
    match severity {
        Some("never") => 3,
        Some("must") => 2,
        Some("should") => 1,
        _ => 0,
    }
}

/// The items `next` breaks against `baseline` (ADR-0085 d10): every skill,
/// guardrail and document claim of the baseline that `next` lacks, and
/// every guardrail `next` holds at a lower severity.
#[must_use]
pub fn breaking_items(baseline: &[ReleaseMember], next: &[ReleaseMember]) -> Vec<BreakingItem> {
    let held: BTreeMap<(Uuid, &str), &ReleaseMember> =
        next.iter().map(|m| (m.claim(), m)).collect();
    let mut items = Vec::new();
    for old in baseline {
        if !matches!(
            old.kind,
            MemoryKind::Skill | MemoryKind::Guardrail | MemoryKind::Document
        ) {
            continue;
        }
        let change = match held.get(&old.claim()) {
            None => "dropped",
            Some(new)
                if old.kind == MemoryKind::Guardrail
                    && strictness(new.severity.as_deref())
                        < strictness(old.severity.as_deref()) =>
            {
                "lower_severity"
            }
            Some(_) => continue,
        };
        items.push(BreakingItem {
            workspace_id: old.workspace_id,
            claim_key: old.claim_key.clone(),
            kind: old.kind,
            change,
        });
    }
    items
}

/// Whether serving `previous` in place of `withdrawn` loosens what binds a
/// `latest` reader (ADR-0085 d9): `previous` lacks a guardrail or a skill
/// `withdrawn` holds, or holds a guardrail at a lower severity. A
/// withdrawal with no previous release serves nothing, which lacks every
/// guardrail and skill the withdrawn release held.
#[must_use]
pub fn loosens_guardrail(withdrawn: &[ReleaseMember], previous: &[ReleaseMember]) -> bool {
    breaking_items(withdrawn, previous)
        .iter()
        .any(|i| matches!(i.kind, MemoryKind::Guardrail | MemoryKind::Skill))
}

/// Who set a workspace's `latest` (ADR-0085 d13): a person's publish, or an
/// admin's release rollback, which a person's next publish ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestBy {
    Publish,
    AdminFix,
}

impl LatestBy {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            LatestBy::Publish => "publish",
            LatestBy::AdminFix => "admin_fix",
        }
    }
}

/// One release of a workspace, as the store holds it (ADR-0085 d1-d4, d9;
/// D3). The manifest's members are read on their own
/// (`release_members`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseRecord {
    /// The candidate id the server assigns at the cut (D3).
    pub release_id: Uuid,
    pub tenant_id: Uuid,
    /// The release node; the release covers its subtree (d3).
    pub workspace_id: Uuid,
    pub state: ReleaseState,
    /// Bound at publish; `None` for a candidate and a refused one (D3).
    pub label: Option<String>,
    pub manifest_digest: String,
    pub member_count: u32,
    /// The breaking items the proposer confirmed at the cut, against the
    /// latest published release then (d10), as JSON objects.
    pub breaking: Vec<Value>,
    pub proposer_key_id: Uuid,
    pub proposer_person: Option<Name>,
    pub proposed_at: EventTime,
    pub proposed_seq: u64,
    pub publisher_key_id: Option<Uuid>,
    pub publisher_person: Option<Name>,
    pub published_at: Option<EventTime>,
    pub published_seq: Option<u64>,
    pub withdrawn_by_key_id: Option<Uuid>,
    pub withdrawn_by_person: Option<Name>,
    pub withdrawn_at: Option<EventTime>,
    pub withdraw_reason: Option<String>,
    /// Whether the withdrawal loosened what binds a `latest` reader (d9).
    pub loosens_guardrail: bool,
    pub acknowledged_by_key_id: Option<Uuid>,
    pub acknowledged_by_person: Option<Name>,
    pub acknowledged_at: Option<EventTime>,
}

impl ReleaseRecord {
    /// A loosening withdrawal no other person has acknowledged yet: d9's
    /// doctor alert.
    #[must_use]
    pub fn awaits_acknowledgement(&self) -> bool {
        self.state == ReleaseState::Withdrawn
            && self.loosens_guardrail
            && self.acknowledged_at.is_none()
    }
}

/// An admin's re-point of a workspace's `latest` to an earlier published
/// release (ADR-0085 d13), until a person's next publish there ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestPointer {
    pub workspace_id: Uuid,
    pub release_id: Uuid,
    pub latest_by: LatestBy,
    pub fix_id: Option<Uuid>,
    pub at: EventTime,
}

/// The release `latest` resolves to for a workspace (ADR-0085 d6, d13):
/// over the releases of the node and its ancestors, each node's live
/// re-point if it has one and otherwise its newest published release, and
/// of those the newest published. `releases` carries every release of the
/// chain; `pointers` every live re-point on it.
#[must_use]
pub fn resolve_latest<'a>(
    releases: &'a [ReleaseRecord],
    pointers: &[LatestPointer],
) -> Option<&'a ReleaseRecord> {
    let mut per_node: BTreeMap<Uuid, &'a ReleaseRecord> = BTreeMap::new();
    for r in releases
        .iter()
        .filter(|r| r.state == ReleaseState::Published)
    {
        let seq = r.published_seq.unwrap_or(0);
        per_node
            .entry(r.workspace_id)
            .and_modify(|held| {
                if held.published_seq.unwrap_or(0) < seq {
                    *held = r;
                }
            })
            .or_insert(r);
    }
    for p in pointers {
        if let Some(r) = releases
            .iter()
            .find(|r| r.release_id == p.release_id && r.state == ReleaseState::Published)
        {
            per_node.insert(p.workspace_id, r);
        }
    }
    per_node
        .into_values()
        .max_by_key(|r| (r.published_seq.unwrap_or(0), r.release_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(key: &str, kind: MemoryKind, severity: Option<&str>) -> ReleaseMember {
        ReleaseMember {
            memory_id: Uuid::nil(),
            workspace_id: Uuid::nil(),
            claim_key: key.to_owned(),
            version: 1,
            kind,
            digest: "sha256:00".to_owned(),
            severity: severity.map(str::to_owned),
        }
    }

    #[test]
    fn a_label_is_major_minor_patch_with_no_leading_zero() {
        assert_eq!(
            Label::parse("1.2.3"),
            Ok(Label {
                major: 1,
                minor: 2,
                patch: 3
            })
        );
        for bad in ["1.2", "1.2.3.4", "01.2.3", "v1.2.3", "1.2.x", "", "1..3"] {
            assert_eq!(
                Label::parse(bad),
                Err(ReleaseRefusal::LabelInvalid),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_breaking_candidate_needs_a_major_label_and_any_label_rises() {
        let l = |s| Label::parse(s).expect("label");
        let one = Some(l("1.0.0"));
        assert_eq!(check_label(l("1.0.0"), None, None, true), Ok(()));
        assert_eq!(check_label(l("1.1.0"), one, one, false), Ok(()));
        assert_eq!(
            check_label(l("1.1.0"), one, one, true),
            Err(ReleaseRefusal::LabelNotMajor)
        );
        assert_eq!(check_label(l("2.0.0"), one, one, true), Ok(()));
        assert_eq!(
            check_label(l("1.0.0"), one, one, false),
            Err(ReleaseRefusal::LabelTaken)
        );
    }

    /// A withdrawn release's label is never reused, but the major number a
    /// breaking candidate needs is above the latest published release's,
    /// not a withdrawn one's (review finding write-8).
    #[test]
    fn a_breaking_label_rises_above_the_latest_published_major_not_a_withdrawn_one() {
        let l = |s| Label::parse(s).expect("label");
        let (bound, published) = (Some(l("2.0.0")), Some(l("1.4.0")));
        assert_eq!(check_label(l("2.1.0"), bound, published, true), Ok(()));
        assert_eq!(
            check_label(l("1.5.0"), bound, published, true),
            Err(ReleaseRefusal::LabelTaken)
        );
        assert_eq!(
            check_label(l("1.9.0"), Some(l("1.4.0")), published, true),
            Err(ReleaseRefusal::LabelNotMajor)
        );
    }

    #[test]
    fn a_dropped_skill_or_a_weaker_guardrail_breaks_and_a_dropped_memory_does_not() {
        let base = vec![
            member("skill/a", MemoryKind::Skill, None),
            member("guard/b", MemoryKind::Guardrail, Some("never")),
            member("note/c", MemoryKind::Memory, None),
        ];
        let next = vec![member("guard/b", MemoryKind::Guardrail, Some("should"))];
        let items = breaking_items(&base, &next);
        let changes: Vec<_> = items
            .iter()
            .map(|i| (i.claim_key.as_str(), i.change))
            .collect();
        assert_eq!(
            changes,
            vec![("skill/a", "dropped"), ("guard/b", "lower_severity")]
        );
        assert!(loosens_guardrail(&base, &next));
        assert!(!loosens_guardrail(&next, &base));
    }

    #[test]
    fn the_manifest_digest_ignores_member_order() {
        let a = member("a", MemoryKind::Memory, None);
        let b = member("b", MemoryKind::Memory, None);
        assert_eq!(
            manifest_digest(&[a.clone(), b.clone()]),
            manifest_digest(&[b, a])
        );
    }
}

/// How a claim key moved between the baseline and the next manifest
/// (ADR-0085 d10): added, changed, retired (its tip is a retirement now) or
/// dropped (gone otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteChange {
    Added,
    Changed,
    Retired,
    Dropped,
}

impl NoteChange {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            NoteChange::Added => "added",
            NoteChange::Changed => "changed",
            NoteChange::Retired => "retired",
            NoteChange::Dropped => "dropped",
        }
    }
}

/// One item of a release's notes (ADR-0085 d10): a claim key, by kind, with
/// the version it moved to (none when it left), and whether it breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteItem {
    pub workspace_id: Uuid,
    pub claim_key: String,
    pub kind: MemoryKind,
    pub change: NoteChange,
    /// The next manifest's member, for an added or changed key.
    pub memory_id: Option<Uuid>,
    pub version: Option<u32>,
    /// The baseline's version, for a changed, retired or dropped key.
    pub from_version: Option<u32>,
    /// A skill retired or dropped, a guardrail retired, dropped or of lower
    /// severity, or a document key removed (d10).
    pub breaking: bool,
}

/// The notes of `next` against `baseline` (ADR-0085 d10), by kind and then
/// claim: every claim key added, changed (another version), retired or
/// dropped. `retired` names the claim keys whose tip is a retirement now,
/// which the caller reads; every other key that left is dropped. The
/// breaking flag is [`breaking_items`]'s.
#[must_use]
pub fn release_notes(
    baseline: &[ReleaseMember],
    next: &[ReleaseMember],
    retired: &std::collections::BTreeSet<(Uuid, String)>,
) -> Vec<NoteItem> {
    let breaking: std::collections::BTreeSet<(Uuid, String)> = breaking_items(baseline, next)
        .into_iter()
        .map(|b| (b.workspace_id, b.claim_key))
        .collect();
    let old: BTreeMap<(Uuid, &str), &ReleaseMember> =
        baseline.iter().map(|m| (m.claim(), m)).collect();
    let new: BTreeMap<(Uuid, &str), &ReleaseMember> = next.iter().map(|m| (m.claim(), m)).collect();
    let mut items = Vec::new();
    for (claim, m) in &new {
        let change = match old.get(claim) {
            None => NoteChange::Added,
            Some(o) if o.version != m.version || o.digest != m.digest => NoteChange::Changed,
            Some(_) => continue,
        };
        items.push(NoteItem {
            workspace_id: m.workspace_id,
            claim_key: m.claim_key.clone(),
            kind: m.kind,
            change,
            memory_id: Some(m.memory_id),
            version: Some(m.version),
            from_version: old.get(claim).map(|o| o.version),
            breaking: breaking.contains(&(m.workspace_id, m.claim_key.clone())),
        });
    }
    for (claim, o) in &old {
        if new.contains_key(claim) {
            continue;
        }
        let key = (o.workspace_id, o.claim_key.clone());
        items.push(NoteItem {
            workspace_id: o.workspace_id,
            claim_key: o.claim_key.clone(),
            kind: o.kind,
            change: if retired.contains(&key) {
                NoteChange::Retired
            } else {
                NoteChange::Dropped
            },
            memory_id: None,
            version: None,
            from_version: Some(o.version),
            breaking: breaking.contains(&key),
        });
    }
    items.sort_by(|a, b| {
        (a.kind.as_str(), a.workspace_id, &a.claim_key).cmp(&(
            b.kind.as_str(),
            b.workspace_id,
            &b.claim_key,
        ))
    });
    items
}

/// The most lines a side of [`line_diff`] compares; past it the diff is the
/// whole old text removed and the whole new text added.
pub const LINE_DIFF_MAX_LINES: usize = 2_000;

/// A line diff of `old` against `new` (ADR-0085 d11's change set): each
/// line prefixed `' '` kept, `'-'` removed or `'+'` added, by the longest
/// common subsequence of lines. Computed on read and never stored.
#[must_use]
pub fn line_diff(old: &str, new: &str) -> Vec<String> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a.len() > LINE_DIFF_MAX_LINES || b.len() > LINE_DIFF_MAX_LINES {
        return a
            .iter()
            .map(|l| format!("-{l}"))
            .chain(b.iter().map(|l| format!("+{l}")))
            .collect();
    }
    // lcs[i][j]: the common length of a[i..] and b[j..].
    let mut lcs = vec![vec![0_u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push(format!(" {}", a[i]));
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            out.push(format!("-{}", a[i]));
            i += 1;
        } else {
            out.push(format!("+{}", b[j]));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| format!("-{l}")));
    out.extend(b[j..].iter().map(|l| format!("+{l}")));
    out
}

/// One of ADR-0086 d6's ordered gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Gate {
    Scan,
    Review,
    Tests,
    Impact,
    Publish,
}

impl Gate {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Gate::Scan => "scan",
            Gate::Review => "review",
            Gate::Tests => "tests",
            Gate::Impact => "impact",
            Gate::Publish => "publish",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "scan" => Gate::Scan,
            "review" => Gate::Review,
            "tests" => Gate::Tests,
            "impact" => Gate::Impact,
            "publish" => Gate::Publish,
            _ => return None,
        })
    }

    /// Whether a ratifier may override the gate (d6): only tests and
    /// impact; scan and review have no override and publish is the
    /// person's own act.
    #[must_use]
    pub fn overridable(self) -> bool {
        matches!(self, Gate::Tests | Gate::Impact)
    }
}

/// How a gate stands on a release (ADR-0086 d6; decision 1 of 2026-11-29;
/// lane D's readings of 2026-11-30).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateOutcome {
    Passed,
    /// Gate 3's gate run had a failing case, or gate 4's report a blocking
    /// finding, not yet overridden.
    Failed,
    /// Every failing case or blocking finding is overridden by a ratifier,
    /// each with its reason (d6).
    Overridden,
    /// A gate the server could not run, never one a person waived: a
    /// release published before #419 and #421 (decision 1).
    NotBuilt,
    /// Not applied: the workspace's gate list leaves it out, or gate 3's
    /// default finds no suite (d6).
    Off,
}

impl GateOutcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            GateOutcome::Passed => "passed",
            GateOutcome::Failed => "failed",
            GateOutcome::Overridden => "overridden",
            GateOutcome::NotBuilt => "not_built",
            GateOutcome::Off => "off",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "passed" => Some(GateOutcome::Passed),
            "failed" => Some(GateOutcome::Failed),
            "overridden" => Some(GateOutcome::Overridden),
            "not_built" => Some(GateOutcome::NotBuilt),
            "off" => Some(GateOutcome::Off),
            _ => None,
        }
    }

    /// Whether a publish may follow (d6 gate 5): passed, overridden in
    /// full, or not applied.
    #[must_use]
    pub fn clears(self) -> bool {
        matches!(
            self,
            GateOutcome::Passed | GateOutcome::Overridden | GateOutcome::Off
        )
    }
}

/// A ratifier's override of one failing case or blocking finding (d6): the
/// item it waives, the reason in clear, and the key that gave it. No person
/// is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateOverride {
    /// The case's claim key (gate 3) or the finding's id (gate 4).
    pub item: String,
    pub reason: String,
    pub key_id: Uuid,
    pub at: String,
}

impl GateOverride {
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({ "item": self.item, "reason": self.reason, "key_id": self.key_id, "at": self.at })
    }

    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(GateOverride {
            item: v.get("item")?.as_str()?.to_owned(),
            reason: v.get("reason")?.as_str()?.to_owned(),
            key_id: Uuid::parse_str(v.get("key_id")?.as_str()?).ok()?,
            at: v.get("at")?.as_str()?.to_owned(),
        })
    }
}

/// A gate recorded against a candidate's manifest digest (ADR-0086 d6;
/// migrations 0083 and 0084).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRecord {
    pub gate: Gate,
    pub manifest_digest: String,
    pub outcome: GateOutcome,
    /// The server version that recorded it.
    pub server_version: String,
    /// What the gate rests on: gate 3 `{run_id, scope_digest, failing}`,
    /// gate 4 `{report_digest, scope_digest, blocking}`, an `off` gate
    /// `{reason}`; null for the rest. Ids and keys only, never claim text.
    pub detail: Value,
    /// The overrides given, oldest first (d6).
    pub overrides: Vec<GateOverride>,
}

impl GateRecord {
    /// A record with no detail and no override.
    #[must_use]
    pub fn plain(gate: Gate, digest: &str, outcome: GateOutcome) -> Self {
        GateRecord {
            gate,
            manifest_digest: digest.to_owned(),
            outcome,
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            detail: Value::Null,
            overrides: Vec::new(),
        }
    }

    /// The items the gate lists as failing: gate 3's failing cases, gate
    /// 4's blocking findings.
    #[must_use]
    pub fn failing(&self) -> Vec<String> {
        let field = match self.gate {
            Gate::Tests => "failing",
            Gate::Impact => "blocking",
            _ => return Vec::new(),
        };
        self.detail
            .get(field)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Carries `prior`'s open items into this record when both are of one
    /// manifest digest and were computed under different read scopes: a
    /// recompute under another key's reads never lowers a recorded gate,
    /// and an item one ratifier's report found stays open until a ratifier
    /// overrides it (ADR-0086 d6; ADR-0087 d7; D3 of 2026-11-30). Under the
    /// same scope the new record replaces the old.
    pub fn carry_open(&mut self, prior: Option<&GateRecord>) {
        let Some(prior) = prior else {
            return;
        };
        if prior.gate != self.gate
            || prior.manifest_digest != self.manifest_digest
            || prior.detail.get("scope_digest") == self.detail.get("scope_digest")
        {
            return;
        }
        let field = match self.gate {
            Gate::Tests => "failing",
            Gate::Impact => "blocking",
            _ => return,
        };
        let mut failing = self.failing();
        for item in prior.open_items() {
            if !failing.contains(&item) {
                failing.push(item);
            }
        }
        if let Some(obj) = self.detail.as_object_mut() {
            obj.insert(
                field.to_owned(),
                Value::Array(failing.into_iter().map(Value::String).collect()),
            );
        }
    }

    /// The failing items no override waives yet.
    #[must_use]
    pub fn open_items(&self) -> Vec<String> {
        self.failing()
            .into_iter()
            .filter(|i| !self.overrides.iter().any(|o| &o.item == i))
            .collect()
    }

    /// The outcome the record's failing items and overrides give: passed
    /// with none failing, overridden when every one is waived, else failed.
    #[must_use]
    pub fn settled_outcome(&self) -> GateOutcome {
        if self.failing().is_empty() {
            GateOutcome::Passed
        } else if self.open_items().is_empty() {
            GateOutcome::Overridden
        } else {
            GateOutcome::Failed
        }
    }
}

/// The gates a proposal records (decision 1 of 2026-11-29): gate 1, the
/// re-scan the cut passed, and gate 2, review, which the manifest
/// guarantees.
pub const PROPOSAL_GATES: [(Gate, GateOutcome); 2] = [
    (Gate::Scan, GateOutcome::Passed),
    (Gate::Review, GateOutcome::Passed),
];

/// Which of gates 1, 3 and 4 a workspace's review policy applies (d6;
/// decision 15 of 2026-11-29); gates 2 and 5 always apply. `None` in a
/// workspace that never set one: the default, all three where a suite
/// exists, gates 1 and 4 everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateList {
    pub scan: bool,
    pub tests: bool,
    pub impact: bool,
}

impl GateList {
    /// The default list (d6): every gate, gate 3 applying only where the
    /// candidate holds a suite.
    pub const DEFAULT: GateList = GateList {
        scan: true,
        tests: true,
        impact: true,
    };

    /// A list from the gate names it applies: `scan`, `tests`, `impact`;
    /// `review` and `publish` always apply and are refused here, as is
    /// any other word or a name given twice.
    ///
    /// # Errors
    /// The word refused.
    pub fn from_names(names: &[String]) -> Result<Self, String> {
        let mut list = GateList {
            scan: false,
            tests: false,
            impact: false,
        };
        for n in names {
            let slot = match n.as_str() {
                "scan" => &mut list.scan,
                "tests" => &mut list.tests,
                "impact" => &mut list.impact,
                _ => return Err(n.clone()),
            };
            if *slot {
                return Err(n.clone());
            }
            *slot = true;
        }
        Ok(list)
    }

    /// The names it applies, in gate order.
    #[must_use]
    pub fn names(self) -> Vec<&'static str> {
        [
            (self.scan, "scan"),
            (self.tests, "tests"),
            (self.impact, "impact"),
        ]
        .into_iter()
        .filter_map(|(on, n)| on.then_some(n))
        .collect()
    }

    /// Whether `gate` applies to a candidate, `suite` saying whether it
    /// holds a test case: gate 3 applies only with a suite.
    #[must_use]
    pub fn applies(self, gate: Gate, suite: bool) -> bool {
        match gate {
            Gate::Scan => self.scan,
            Gate::Tests => self.tests && suite,
            Gate::Impact => self.impact,
            Gate::Review | Gate::Publish => true,
        }
    }
}
