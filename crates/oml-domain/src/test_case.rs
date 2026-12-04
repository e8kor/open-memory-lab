//! A workspace's test cases and their runs, as pure parts (ADR-0086 d1-d5;
//! decision 15 of 2026-11-29): the body each of the four shapes carries
//! (lane D's reading of 2026-11-30, for the operator: a JSON object holding
//! the fields d1's table names), the pass rule of each, what a run runs
//! against, the read-scope digest, and the caps. Nothing here reads a
//! store; the run itself is the application's.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::claim_kinds::{FieldRefusal, TestShape, check_document_key, check_skill_name};
use crate::envelope::sha256_digest_string;
use crate::jcs::canonical_bytes;
use crate::model::MemoryKind;
use crate::name::Name;

/// At most this many `test` cases in one suite, a suite being the promoted
/// cases of one release subtree (decision 15 of 2026-11-29; unmeasured).
pub const CASES_PER_SUITE_MAX: usize = 200;

/// At most this many gate runs, and as many advisory runs, per hour per
/// workspace, the two counted apart (decision 15 as F1-2 of 2026-12-01
/// amends it; unmeasured).
pub const RUNS_PER_HOUR_MAX: u32 = 30;

/// A run's full result is kept this many days, then dropped; the journal
/// keeps its ids and outcomes for good (d3; decision 15).
pub const RESULT_RETENTION_DAYS: i64 = 90;

/// A recall case's `within`: 1 to 50, recall's own `k` bound.
pub const RECALL_WITHIN_MAX: u32 = 50;

/// A recall case's query bound, in characters.
pub const RECALL_QUERY_MAX: usize = 1000;

/// At most this many claim keys in a recall case's `expected` and `absent`
/// together.
pub const RECALL_KEYS_MAX: usize = 50;

/// The effect a guardrail case expects (d1): what the decision under the
/// signed `effect` is, `allow` meaning no rule matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Expect {
    Allow,
    Ask,
    Deny,
}

impl Expect {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Expect::Allow => "allow",
            Expect::Ask => "ask",
            Expect::Deny => "deny",
        }
    }

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "allow" => Some(Expect::Allow),
            "ask" => Some(Expect::Ask),
            "deny" => Some(Expect::Deny),
            _ => None,
        }
    }

    /// The decision a guardrail check answers, `None` being no match.
    #[must_use]
    pub fn of(effect: Option<crate::guardrail::Effect>) -> Self {
        match effect {
            None => Expect::Allow,
            Some(crate::guardrail::Effect::Ask) => Expect::Ask,
            Some(crate::guardrail::Effect::Deny) => Expect::Deny,
        }
    }
}

/// A test case's body, parsed (d1).
#[derive(Debug, Clone, PartialEq)]
pub enum TestCase {
    /// Every `expected` key in the top `within` hits of `query`, no
    /// `absent` key among them.
    Recall {
        query: String,
        kinds: Vec<MemoryKind>,
        expected: Vec<String>,
        within: u32,
        absent: Vec<String>,
    },
    /// The decision on one `PreToolUse` payload equals `expect`.
    Guardrail {
        tool: String,
        input: Value,
        cwd: Option<String>,
        expect: Expect,
    },
    /// The skill parses, fits its size, is offered at the case's workspace
    /// and shadows only the workspaces `shadows` names.
    Skill { skill: String, shadows: Vec<String> },
    /// The document parses, fits the passage limits and its `doc/` links
    /// resolve.
    Document { document: String },
}

const fn refused(field: &'static str, reason: &'static str) -> FieldRefusal {
    FieldRefusal { field, reason }
}

fn keys_of(v: Option<&Value>, field: &'static str) -> Result<Vec<String>, FieldRefusal> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let list = v.as_array().ok_or(refused(field, "a list of claim keys"))?;
    list.iter()
        .map(|k| {
            k.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(str::to_owned)
                .ok_or(refused(field, "a claim key is a string of 1 to 128 bytes"))
        })
        .collect()
}

fn only(obj: &Map<String, Value>, allowed: &[&str]) -> Result<(), FieldRefusal> {
    if obj.keys().all(|k| allowed.contains(&k.as_str())) {
        Ok(())
    } else {
        Err(refused(
            "/body",
            "a test case's body holds only the fields of its shape",
        ))
    }
}

/// The body of a case of `shape`, parsed and checked (d1; lane D's reading
/// of 2026-11-30): a JSON object, `recall` `{query, kinds?, expected,
/// within, absent?}`, `guardrail` `{tool, input, cwd?, expect}`, `skill`
/// `{skill, shadows?}`, `document` `{document}`.
///
/// # Errors
/// A [`FieldRefusal`] naming the field under `/body`.
pub fn parse_case(shape: TestShape, body: &str) -> Result<TestCase, FieldRefusal> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| refused("/body", "a test case's body is a JSON object of its shape"))?;
    let obj = value.as_object().ok_or(refused(
        "/body",
        "a test case's body is a JSON object of its shape",
    ))?;
    match shape {
        TestShape::Recall => {
            only(obj, &["query", "kinds", "expected", "within", "absent"])?;
            let query = obj
                .get("query")
                .and_then(Value::as_str)
                .filter(|q| !q.trim().is_empty() && q.chars().count() <= RECALL_QUERY_MAX)
                .ok_or(refused("/body/query", "a query of 1 to 1000 characters"))?
                .to_owned();
            let kinds = match obj.get("kinds") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .ok_or(refused("/body/kinds", "a list of kinds"))?
                    .iter()
                    .map(|k| {
                        k.as_str()
                            .and_then(MemoryKind::parse)
                            .filter(|k| *k != MemoryKind::Test)
                            .ok_or(refused(
                                "/body/kinds",
                                "a kind recall serves; test is never a hit",
                            ))
                    })
                    .collect::<Result<_, _>>()?,
            };
            let expected = keys_of(obj.get("expected"), "/body/expected")?;
            let absent = keys_of(obj.get("absent"), "/body/absent")?;
            if expected.is_empty() && absent.is_empty() {
                return Err(refused(
                    "/body/expected",
                    "a recall case names at least one expected or absent key",
                ));
            }
            if expected.len() + absent.len() > RECALL_KEYS_MAX {
                return Err(refused(
                    "/body/expected",
                    "at most 50 expected and absent keys together",
                ));
            }
            let within = obj
                .get("within")
                .and_then(Value::as_u64)
                .and_then(|w| u32::try_from(w).ok())
                .filter(|w| (1..=RECALL_WITHIN_MAX).contains(w))
                .ok_or(refused("/body/within", "within is an integer from 1 to 50"))?;
            Ok(TestCase::Recall {
                query,
                kinds,
                expected,
                within,
                absent,
            })
        }
        TestShape::Guardrail => {
            only(obj, &["tool", "input", "cwd", "expect"])?;
            let tool = obj
                .get("tool")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty() && t.len() <= 128)
                .ok_or(refused("/body/tool", "a tool name of 1 to 128 bytes"))?
                .to_owned();
            let input = obj
                .get("input")
                .filter(|i| i.is_object())
                .cloned()
                .ok_or(refused("/body/input", "the tool input, an object"))?;
            let cwd = match obj.get("cwd") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_str()
                        .ok_or(refused("/body/cwd", "a directory path"))?
                        .to_owned(),
                ),
            };
            let expect = obj
                .get("expect")
                .and_then(Value::as_str)
                .and_then(Expect::parse)
                .ok_or(refused("/body/expect", "expect is allow, ask or deny"))?;
            Ok(TestCase::Guardrail {
                tool,
                input,
                cwd,
                expect,
            })
        }
        TestShape::Skill => {
            only(obj, &["skill", "shadows"])?;
            let skill = obj
                .get("skill")
                .and_then(Value::as_str)
                .ok_or(refused("/body/skill", "the skill's name"))?;
            check_skill_name(skill).map_err(|r| refused("/body/skill", r.reason))?;
            let shadows = match obj.get("shadows") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .ok_or(refused("/body/shadows", "a list of workspace names"))?
                    .iter()
                    .map(|n| {
                        n.as_str()
                            .filter(|n| Name::parse(n).is_ok())
                            .map(str::to_owned)
                            .ok_or(refused("/body/shadows", "a workspace name"))
                    })
                    .collect::<Result<_, _>>()?,
            };
            Ok(TestCase::Skill {
                skill: skill.to_owned(),
                shadows,
            })
        }
        TestShape::Document => {
            only(obj, &["document"])?;
            let document = obj
                .get("document")
                .and_then(Value::as_str)
                .ok_or(refused("/body/document", "a document key, doc/..."))?;
            check_document_key(document).map_err(|r| refused("/body/document", r.reason))?;
            Ok(TestCase::Document {
                document: document.to_owned(),
            })
        }
    }
}

/// Whether a recall case passes on the claim keys served, in rank order
/// (d1): every expected key among the first `within`, and no absent key.
#[must_use]
pub fn recall_passes(
    expected: &[String],
    absent: &[String],
    within: u32,
    served: &[String],
) -> bool {
    let top: Vec<&String> = served
        .iter()
        .take(usize::try_from(within).unwrap_or(usize::MAX))
        .collect();
    expected.iter().all(|k| top.contains(&k)) && absent.iter().all(|k| !top.contains(&k))
}

/// What a run reads (d2, d5): today's tip, a published release by its
/// label, or a candidate by its id. Only a candidate run is a gate run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Against {
    Tip,
    Release(String),
    Candidate(Uuid),
}

impl Against {
    /// `tip`, `release:<label>` or `candidate:<id>`.
    ///
    /// # Errors
    /// A [`FieldRefusal`] on `/against` for any other spelling.
    pub fn parse(s: &str) -> Result<Self, FieldRefusal> {
        const REASON: &str = "against is tip, release:<label> or candidate:<id>";
        if s == "tip" {
            return Ok(Against::Tip);
        }
        if let Some(label) = s.strip_prefix("release:") {
            return crate::release::Label::parse(label)
                .map(|l| Against::Release(l.to_string()))
                .map_err(|_| refused("/against", REASON));
        }
        if let Some(id) = s.strip_prefix("candidate:") {
            return Uuid::parse_str(id)
                .map(Against::Candidate)
                .map_err(|_| refused("/against", REASON));
        }
        Err(refused("/against", REASON))
    }

    /// The spelling [`Self::parse`] reads.
    #[must_use]
    pub fn spelled(&self) -> String {
        match self {
            Against::Tip => "tip".to_owned(),
            Against::Release(label) => format!("release:{label}"),
            Against::Candidate(id) => format!("candidate:{id}"),
        }
    }

    /// Whether a run against this counts toward gate 3 (d5).
    #[must_use]
    pub fn gate(&self) -> bool {
        matches!(self, Against::Candidate(_))
    }
}

/// A case's outcome (d3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
}

impl Outcome {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pass" => Some(Outcome::Pass),
            "fail" => Some(Outcome::Fail),
            _ => None,
        }
    }
}

/// The digest of the read scope a run or a report ran with (d2; ADR-0087
/// d1): the served node set, sorted, and the binding resolution, here what
/// the run read against.
#[must_use]
pub fn scope_digest(nodes: &[Uuid], resolution: &str) -> String {
    let mut sorted: Vec<String> = nodes.iter().map(Uuid::to_string).collect();
    sorted.sort();
    sorted.dedup();
    let doc = json!({ "nodes": sorted, "resolution": resolution });
    sha256_digest_string(&canonical_bytes(&doc).unwrap_or_default())
}

/// The `doc/` keys a document's body links to (d1): every markdown link
/// target that is a `doc/` key, its fragment dropped, in order of first
/// appearance.
#[must_use]
pub fn doc_links(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("](") {
        rest = &rest[at + 2..];
        let end = rest.find(')').unwrap_or(rest.len());
        let target = rest[..end].trim();
        let target = target.split('#').next().unwrap_or_default();
        if target.starts_with("doc/") && !out.iter().any(|k| k == target) {
            out.push(target.to_owned());
        }
        rest = &rest[end..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recall_case_passes_only_with_every_expected_key_in_the_top_k_and_no_absent_key() {
        let served: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).to_vec();
        let k = |s: &[&str]| s.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(recall_passes(&k(&["b"]), &k(&[]), 3, &served));
        assert!(!recall_passes(&k(&["d"]), &k(&[]), 3, &served));
        assert!(!recall_passes(&k(&["a"]), &k(&["c"]), 3, &served));
        assert!(recall_passes(&k(&["a"]), &k(&["d"]), 3, &served));
    }

    #[test]
    fn each_shape_parses_its_own_body_and_refuses_another_field() {
        assert!(matches!(
            parse_case(
                TestShape::Recall,
                r#"{"query":"refund runbook","expected":["refund-runbook"],"within":3}"#
            ),
            Ok(TestCase::Recall { within: 3, .. })
        ));
        assert_eq!(
            parse_case(TestShape::Recall, r#"{"query":"x","expected":["a"]}"#)
                .unwrap_err()
                .field,
            "/body/within"
        );
        assert!(matches!(
            parse_case(
                TestShape::Guardrail,
                r#"{"tool":"Bash","input":{"command":"git push --force origin main"},"expect":"deny"}"#
            ),
            Ok(TestCase::Guardrail {
                expect: Expect::Deny,
                ..
            })
        ));
        assert!(parse_case(TestShape::Skill, r#"{"skill":"refund-flow"}"#).is_ok());
        assert!(parse_case(TestShape::Document, r#"{"document":"doc/runbook"}"#).is_ok());
        assert_eq!(
            parse_case(TestShape::Document, r#"{"document":"doc/runbook","x":1}"#)
                .unwrap_err()
                .field,
            "/body"
        );
        assert_eq!(
            parse_case(TestShape::Recall, "query: runbook")
                .unwrap_err()
                .field,
            "/body"
        );
    }

    #[test]
    fn against_reads_tip_a_release_label_and_a_candidate_id() {
        assert_eq!(Against::parse("tip"), Ok(Against::Tip));
        assert_eq!(
            Against::parse("release:1.2.0"),
            Ok(Against::Release("1.2.0".to_owned()))
        );
        let id = Uuid::nil();
        assert_eq!(
            Against::parse(&format!("candidate:{id}")),
            Ok(Against::Candidate(id))
        );
        assert!(Against::Candidate(id).gate() && !Against::Tip.gate());
        assert!(Against::parse("latest").is_err());
    }

    #[test]
    fn doc_links_reads_each_doc_target_once_without_its_fragment() {
        assert_eq!(
            doc_links("see [a](doc/a#x) and [b](https://x) and [a2](doc/a) [c](doc/c)"),
            vec!["doc/a".to_owned(), "doc/c".to_owned()]
        );
    }
}
