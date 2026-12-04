//! The impact report (ADR-0087 d1-d8; decision 5 of 2026-11-29): what a
//! candidate release changes for the workspaces that receive it, computed
//! under the caller's own reads and cached per candidate digest and read
//! scope. A report computed under a key that may ratify the candidate is
//! the one gate 4 records (ADR-0086 d6).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::claim_kinds::TestShape;
use oml_domain::guardrail::{CachedRule, Rule, ToolCall, check};
use oml_domain::impact::{
    COVERAGE, FindingKind, GUARDRAIL_COVERAGE, Shadowing, finding_id, newly_shadowed, report_digest,
};
use oml_domain::name::{NamedKind, Reference};
use oml_domain::release::{Gate, GateOutcome, GateRecord, ReleaseRecord, ReleaseState};
use oml_domain::similar::{Fingerprint, MAX_CANDIDATES as SIMILAR_MAX_CANDIDATES, relate};
use oml_domain::skills::{SkillCandidate, offer};
use oml_domain::test_case::{Expect, TestCase, parse_case, scope_digest};
use oml_domain::{MemoryKind, MemoryStatus, Role, UsedBy, event_types};

use super::{App, Caller, require_admissible};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer, WebStore};
use crate::search::CandidateScope;
use crate::types::{AppError, Bearer, ImpactRecord, KindFields, MemoryRecord, SIMILAR_KINDS};

/// The directory a guardrail case's built-in cache rule is checked
/// against, as a test run's is.
const NO_CACHE_DIR: &str = "/nonexistent/oml/impact";

/// One finding of a report (d7).
struct Finding {
    kind: FindingKind,
    scope: Uuid,
    subject: String,
    detail: Value,
}

impl Finding {
    fn id(&self) -> String {
        finding_id(self.kind, &self.scope, &self.subject)
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id(),
            "kind": self.kind.as_str(),
            "workspace_id": self.scope,
            "blocking": self.kind.blocking(),
            "detail": self.detail,
        })
    }
}

/// A member's skill name, from its fields.
fn skill_name(m: &MemoryRecord) -> Option<&str> {
    match m.kind_fields.as_deref() {
        Some(KindFields::Skill { name, .. }) => Some(name.as_str()),
        _ => None,
    }
}

/// The offered commands with the places each shadows, at a scope whose
/// chain, scope first, is `chain`, over `rows` (ADR-0080 d5; d4).
fn shadowing(chain: &[(Uuid, String)], rows: &[&MemoryRecord]) -> Vec<Shadowing> {
    let candidates: Vec<SkillCandidate> = rows
        .iter()
        .filter_map(|m| {
            let at = chain.iter().position(|(id, _)| *id == m.workspace_id)?;
            Some(SkillCandidate {
                artifact_id: m.memory_id,
                name: skill_name(m)?.to_owned(),
                node: m.workspace_id,
                path: chain[at].1.clone(),
                distance: u32::try_from(at).unwrap_or(u32::MAX),
                ancestor: true,
                held: false,
                version: m.version,
                created_at: m.created_at.as_str().to_owned(),
            })
        })
        .collect();
    offer(candidates)
        .offered
        .into_iter()
        .map(|o| (o.command, o.overrides))
        .collect()
}

/// The decision `rows`' guardrails give one case (d5).
fn decide(rows: &[&MemoryRecord], case: &TestCase) -> Option<Expect> {
    let TestCase::Guardrail {
        tool, input, cwd, ..
    } = case
    else {
        return None;
    };
    let rules: Vec<CachedRule> = rows
        .iter()
        .filter(|m| m.kind == MemoryKind::Guardrail)
        .filter_map(|m| {
            let rule = Rule::parse(m.guardrail.as_ref()?.rule.as_ref()?).ok()?;
            Some(CachedRule {
                artifact_id: m.memory_id,
                body: m.body.clone(),
                rule,
            })
        })
        .collect();
    let decision = check(
        &rules,
        &ToolCall {
            tool_name: tool,
            tool_input: input,
            cwd: cwd.as_deref(),
        },
        NO_CACHE_DIR,
    );
    Some(Expect::of(decision.map(|d| d.effect)))
}

/// What changed between two member sets on one chain, by kind (d6).
fn diff_kind(before: &[&MemoryRecord], after: &[&MemoryRecord], kind: MemoryKind) -> Value {
    let key = |m: &MemoryRecord| match kind {
        MemoryKind::Skill => skill_name(m).unwrap_or(&m.claim_key).to_owned(),
        _ => m.claim_key.clone(),
    };
    let old: BTreeMap<String, &MemoryRecord> = before
        .iter()
        .filter(|m| m.kind == kind)
        .map(|m| (key(m), *m))
        .collect();
    let new: BTreeMap<String, &MemoryRecord> = after
        .iter()
        .filter(|m| m.kind == kind)
        .map(|m| (key(m), *m))
        .collect();
    let added: Vec<&String> = new.keys().filter(|k| !old.contains_key(*k)).collect();
    let ended: Vec<&String> = old.keys().filter(|k| !new.contains_key(*k)).collect();
    let changed: Vec<Value> = new
        .iter()
        .filter_map(|(k, m)| {
            let o = old.get(k)?;
            (o.body_digest != m.body_digest).then(|| {
                let severity =
                    |m: &MemoryRecord| m.guardrail.as_ref().map(|g| g.severity.as_str().to_owned());
                json!({ "name": k, "severity": severity(m), "from_severity": severity(o) })
            })
        })
        .collect();
    let lower: Vec<&String> = new
        .iter()
        .filter(|(k, m)| {
            old.get(*k).is_some_and(|o| {
                let s = |m: &MemoryRecord| m.guardrail.as_ref().map(|g| g.severity);
                matches!((s(o), s(m)), (Some(a), Some(b)) if b > a)
            })
        })
        .map(|(k, _)| k)
        .collect();
    match kind {
        MemoryKind::Steering => json!({ "added": added, "ended": ended }),
        MemoryKind::Guardrail => json!({
            "added": added,
            "changed": changed,
            "retired": ended,
            "lower_severity": lower,
        }),
        _ => json!({ "added": added, "changed": changed, "retired": ended }),
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// Every workspace of the tenant `caller` reads, from the release
    /// node's root down (d1, d3).
    async fn readable_tenant(&self, caller: &Caller, node: Uuid) -> Result<Vec<Uuid>, AppError> {
        let tenant_id = caller.key.tenant_id;
        let root = self
            .journal
            .workspace_ancestry(tenant_id, node)
            .await?
            .unwrap_or_default()
            .last()
            .map_or(node, |w| w.workspace_id);
        self.nodes_with(caller, root, Role::Reader).await
    }

    /// The report on `record` under `caller`'s reads, before it is cached
    /// or journalled, with its read-scope digest (d1-d7).
    pub(crate) async fn compute_impact(
        &self,
        caller: &Caller,
        record: &ReleaseRecord,
    ) -> Result<(Value, String), AppError> {
        let started = std::time::Instant::now();
        let key = &caller.key;
        let tenant_id = key.tenant_id;
        let node = record.workspace_id;
        let readable = self.readable_tenant(caller, node).await?;
        let scope = scope_digest(&readable, &format!("candidate:{}", record.release_id));
        let read: BTreeSet<Uuid> = readable.iter().copied().collect();
        let ancestry = self
            .journal
            .workspace_ancestry(tenant_id, node)
            .await?
            .unwrap_or_default();
        let names: BTreeMap<Uuid, String> = ancestry
            .iter()
            .map(|w| (w.workspace_id, w.name.as_str().to_owned()))
            .chain(
                self.journal
                    .workspace_subtree(tenant_id, node)
                    .await?
                    .into_iter()
                    .map(|w| (w.workspace_id, w.name.as_str().to_owned())),
            )
            .collect();
        let subtree = self.journal.workspace_subtree(tenant_id, node).await?;
        // The receiving scopes the caller reads: the release node and its
        // descendants (d2).
        let receiving: Vec<Uuid> = subtree
            .iter()
            .map(|w| w.workspace_id)
            .filter(|w| read.contains(w))
            .collect();
        let in_subtree: Vec<Uuid> = subtree.iter().map(|w| w.workspace_id).collect();
        let candidate = self
            .run_content(tenant_id, &receiving, Some(record))
            .await?
            .rows;
        let baseline_release = self
            .journal
            .latest_published(tenant_id, node)
            .await?
            .filter(|b| b.workspace_id == node && b.release_id != record.release_id);
        let baseline = match &baseline_release {
            Some(b) => self.run_content(tenant_id, &receiving, Some(b)).await?.rows,
            None => Vec::new(),
        };
        // What the release node's readable ancestors serve, the same before
        // and after.
        let above: Vec<Uuid> = ancestry
            .iter()
            .skip(1)
            .map(|w| w.workspace_id)
            .filter(|w| read.contains(w))
            .collect();
        let mut others: Vec<MemoryRecord> = Vec::new();
        for kind in [MemoryKind::Skill, MemoryKind::Guardrail] {
            others.extend(
                self.journal
                    .instruction_rows(tenant_id, kind, &above, key.key_id, &[], true)
                    .await?
                    .into_iter()
                    .filter(|m| m.status == MemoryStatus::Promoted && m.is_tip && !m.retirement),
            );
        }
        let mut findings: Vec<Finding> = Vec::new();
        let mut scopes = Vec::new();
        let cases: Vec<(&MemoryRecord, TestCase)> = candidate
            .iter()
            .filter(|m| m.kind == MemoryKind::Test)
            .filter_map(|m| match m.kind_fields.as_deref() {
                Some(KindFields::Test {
                    shape: TestShape::Guardrail,
                }) => parse_case(TestShape::Guardrail, &m.body)
                    .ok()
                    .map(|c| (m, c)),
                _ => None,
            })
            .collect();
        for scope_node in &receiving {
            let chain: Vec<(Uuid, String)> = self
                .journal
                .workspace_ancestry(tenant_id, *scope_node)
                .await?
                .unwrap_or_default()
                .iter()
                .map(|w| {
                    (
                        w.workspace_id,
                        names.get(&w.workspace_id).cloned().unwrap_or_default(),
                    )
                })
                .collect();
            let on_chain = |rows: &'_ [MemoryRecord]| -> Vec<MemoryRecord> {
                rows.iter()
                    .filter(|m| chain.iter().any(|(id, _)| *id == m.workspace_id))
                    .cloned()
                    .collect()
            };
            let before_rows = on_chain(&baseline);
            let after_rows = on_chain(&candidate);
            let outside = on_chain(&others);
            let before: Vec<&MemoryRecord> = before_rows.iter().chain(&outside).collect();
            let after: Vec<&MemoryRecord> = after_rows.iter().chain(&outside).collect();
            let shadowed = newly_shadowed(&shadowing(&chain, &before), &shadowing(&chain, &after));
            for (command, place) in &shadowed {
                findings.push(Finding {
                    kind: FindingKind::Shadowed,
                    scope: *scope_node,
                    subject: format!("{command}@{place}"),
                    detail: json!({ "skill": command, "shadowed": place }),
                });
            }
            // The guardrail cases of the release node and of this scope
            // (d5).
            for (m, case) in &cases {
                if m.workspace_id != node && m.workspace_id != *scope_node {
                    continue;
                }
                let (Some(was), Some(now)) = (decide(&before, case), decide(&after, case)) else {
                    continue;
                };
                if was != now {
                    findings.push(Finding {
                        kind: FindingKind::GuardrailCase,
                        scope: *scope_node,
                        subject: m.claim_key.clone(),
                        detail: json!({ "case": m.claim_key, "before": was.as_str(), "after": now.as_str() }),
                    });
                }
            }
            let br: Vec<&MemoryRecord> = before_rows.iter().collect();
            let ar: Vec<&MemoryRecord> = after_rows.iter().collect();
            scopes.push(json!({
                "workspace_id": scope_node,
                "skills": {
                    "diff": diff_kind(&br, &ar, MemoryKind::Skill),
                    "shadowed": shadowed.iter().map(|(c, p)| json!({ "skill": c, "shadowed": p })).collect::<Vec<_>>(),
                },
                "guardrails": diff_kind(&br, &ar, MemoryKind::Guardrail),
                "steering": diff_kind(&br, &ar, MemoryKind::Steering),
            }));
        }
        // Document keys the release adds at its node that a receiving
        // workspace below it holds too (d4), advisory.
        let added_docs: Vec<&MemoryRecord> = candidate
            .iter()
            .filter(|m| m.kind == MemoryKind::Document && m.workspace_id == node)
            .filter(|m| {
                !baseline
                    .iter()
                    .any(|b| b.workspace_id == node && b.claim_key == m.claim_key)
            })
            .collect();
        if !added_docs.is_empty() {
            for d in candidate
                .iter()
                .filter(|m| m.kind == MemoryKind::Document && m.workspace_id != node)
            {
                if added_docs.iter().any(|a| a.claim_key == d.claim_key) {
                    findings.push(Finding {
                        kind: FindingKind::DocumentCollision,
                        scope: d.workspace_id,
                        subject: d.claim_key.clone(),
                        detail: json!({ "document": d.claim_key }),
                    });
                }
            }
        }
        // Breaking items in ADR-0085 d10's sense, in workspaces the caller
        // reads (d1, d7).
        for b in &record.breaking {
            let Some(ws) = b
                .get("workspace_id")
                .and_then(Value::as_str)
                .and_then(|w| Uuid::parse_str(w).ok())
            else {
                continue;
            };
            if !read.contains(&ws) {
                continue;
            }
            let claim = b
                .get("claim_key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            findings.push(Finding {
                kind: FindingKind::Breaking,
                scope: ws,
                subject: claim.to_owned(),
                detail: b.clone(),
            });
        }
        // Near-copies of each added or changed item across every workspace
        // the caller reads (d3), advisory; the release's own versions are
        // never named.
        let members: BTreeSet<Uuid> = candidate.iter().map(|m| m.memory_id).collect();
        let changed = candidate.iter().filter(|m| {
            SIMILAR_KINDS.contains(&m.kind)
                && !baseline.iter().any(|b| {
                    b.workspace_id == m.workspace_id
                        && b.claim_key == m.claim_key
                        && b.body_digest == m.body_digest
                })
        });
        for m in changed {
            let written = Fingerprint::of(m.searched());
            let keys: Vec<i64> = written.query_keys().into_iter().map(|(_, k)| k).collect();
            if keys.is_empty() {
                continue;
            }
            let cscope = CandidateScope {
                reference: None,
                promoted_nodes: readable.clone(),
                kinds: SIMILAR_KINDS.to_vec(),
                instructions: Vec::new(),
                counted_kinds: SIMILAR_KINDS.to_vec(),
                own_held: None,
                expired_at: None,
                anchor: Default::default(),
                as_of: None,
            };
            let ids = self
                .journal
                .similar_candidates(tenant_id, &cscope, &keys, SIMILAR_MAX_CANDIDATES)
                .await?;
            for other in self.journal.memories(tenant_id, &ids).await? {
                if members.contains(&other.memory_id)
                    || other.status != MemoryStatus::Promoted
                    || !other.is_tip
                    || other.retirement
                    || !read.contains(&other.workspace_id)
                    || (other.workspace_id == m.workspace_id && other.claim_key == m.claim_key)
                    || (in_subtree.contains(&other.workspace_id)
                        && baseline.iter().any(|b| b.memory_id == other.memory_id))
                {
                    continue;
                }
                if let Some((relation, _)) = relate(&written, &Fingerprint::of(other.searched())) {
                    findings.push(Finding {
                        kind: FindingKind::NearCopy,
                        scope: other.workspace_id,
                        subject: format!("{}~{}", m.claim_key, other.claim_key),
                        detail: json!({
                            "claim_key": m.claim_key,
                            "artifact_id": m.memory_id,
                            "copy_claim_key": other.claim_key,
                            "copy_artifact_id": other.memory_id,
                            "relation": relation.as_str(),
                        }),
                    });
                }
            }
        }
        findings.sort_by_key(Finding::id);
        findings.dedup_by(|a, b| a.id() == b.id());
        let tests = self
            .journal
            .release_gates(tenant_id, record.release_id)
            .await?
            .into_iter()
            .find(|g| g.gate == Gate::Tests && g.manifest_digest == record.manifest_digest)
            .map(|g| json!({ "outcome": g.outcome.as_str(), "detail": g.detail }));
        let blocking: Vec<String> = findings
            .iter()
            .filter(|f| f.kind.blocking())
            .map(Finding::id)
            .collect();
        let report = json!({
            "release_id": record.release_id,
            "workspace_id": node,
            "manifest_digest": record.manifest_digest,
            "baseline": baseline_release.as_ref().map(|b| json!({ "release_id": b.release_id, "label": b.label })),
            "header": {
                "key_id": key.key_id,
                "scope_digest": scope,
                "coverage": COVERAGE,
            },
            "receiving": scopes,
            "guardrail_coverage": GUARDRAIL_COVERAGE,
            "tests": tests,
            "findings": findings.iter().map(Finding::to_json).collect::<Vec<_>>(),
            "blocking": blocking,
        });
        self.observer
            .impact_report_computed(started.elapsed().as_secs_f64(), blocking.len() as u64);
        Ok((report, scope))
    }

    /// Gate 4's record from a report on `record` (ADR-0086 d6): passed with
    /// no blocking finding, else failed listing them.
    pub(crate) fn impact_gate(record: &ReleaseRecord, report: &Value) -> GateRecord {
        let blocking: Vec<Value> = report
            .get("blocking")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut rec = GateRecord::plain(Gate::Impact, &record.manifest_digest, GateOutcome::Passed);
        rec.detail = json!({
            "report_digest": report_digest(report),
            "scope_digest": report["header"]["scope_digest"],
            "blocking": blocking,
        });
        rec.outcome = rec.settled_outcome();
        rec
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore + WebStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `GET /v2/workspaces/{w}/impact?candidate=<id>&baseline=latest`
    /// (ADR-0087 d1-d7): the report on the node's candidate under the
    /// calling key's own reads, served from the cache for its digest and
    /// read scope, else computed and cached, journalled
    /// `workspace.impact_report` with its digests and no claim text. A
    /// report computed under a key that may ratify the candidate records
    /// gate 4 for its digest, the overrides of an earlier record kept for
    /// the findings still blocking (ADR-0086 d6). An agent key never reads
    /// a candidate (absent, ADR-0085 D3), and a key linked to a disabled
    /// person is refused `person_disabled` (N14); a candidate no longer `proposed`
    /// is `workspace.release_refused`, `state`. The chain head is read
    /// before the candidate is read again (ADR-0097 d2).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn impact_report(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        candidate: Uuid,
    ) -> Result<ImpactRecord, AppError> {
        const VERB: &str = "impact_report";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let key = caller.key.clone();
        require_admissible(&key, Role::Reader, VERB)?;
        let tenant_id = key.tenant_id;
        let workspace_id = self.resolve(&key, NamedKind::Workspace, &workspace).await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        if !matches!(key.used_by, UsedBy::Person | UsedBy::Service) {
            return Err(AppError::NotFound);
        }
        super::releases::refuse_disabled_candidate(&key, "candidate")?;
        let record = self
            .journal
            .release(tenant_id, candidate)
            .await?
            .filter(|r| r.workspace_id == workspace_id)
            .ok_or(AppError::NotFound)?;
        if record.state != ReleaseState::Proposed {
            return Err(AppError::ReleaseRefused {
                workspace_id,
                reason: oml_domain::release::ReleaseRefusal::State,
                members: Vec::new(),
            });
        }
        let ratifier = self.may_ratify(&caller, &record).await?;
        let readable = self.readable_tenant(&caller, workspace_id).await?;
        let scope = scope_digest(&readable, &format!("candidate:{}", record.release_id));
        let recorded = self
            .journal
            .release_gates(tenant_id, record.release_id)
            .await?
            .into_iter()
            .find(|g| g.gate == Gate::Impact && g.manifest_digest == record.manifest_digest);
        if let Some(cached) = self
            .journal
            .impact_report(tenant_id, record.release_id, &scope)
            .await?
            && (!ratifier || recorded.is_some())
        {
            // The header names the reading key, never the key that
            // computed the cached report (d1).
            let mut cached = cached;
            cached.report["header"]["key_id"] = json!(key.key_id.to_string());
            cached.key_id = key.key_id;
            return Ok(cached);
        }
        let (mut report, scope) = self.compute_impact(&caller, &record).await?;
        // The keys each binding holds where the release lands, the public
        // reach its own bucket (d2, d6; decision 5 of 2026-11-29).
        let consumers = self.consumers_of(tenant_id, workspace_id, false).await?;
        let counts =
            |c: &super::BindingCounts| json!({ "tip": c.tip, "latest": c.latest, "pin": c.pin });
        report["consumers"] = json!({
            "by_binding": counts(&consumers.by_binding),
            "via_public": counts(&consumers.via_public),
        });
        let digest = report_digest(&report);
        // The head before the candidate is read again, so a publish or an
        // override between the two fails the commit (#539).
        let prev = self.head_event(tenant_id).await?;
        let current = self
            .journal
            .release(tenant_id, record.release_id)
            .await?
            .ok_or(AppError::NotFound)?;
        if current.state != ReleaseState::Proposed
            || current.manifest_digest != record.manifest_digest
        {
            return Err(AppError::ReleaseRefused {
                workspace_id,
                reason: oml_domain::release::ReleaseRefusal::State,
                members: Vec::new(),
            });
        }
        let gate = if ratifier {
            let mut rec = Self::impact_gate(&record, &report);
            let prior = self
                .journal
                .release_gates(tenant_id, record.release_id)
                .await?
                .into_iter()
                .find(|g| g.gate == Gate::Impact);
            // A recompute under another ratifier's reads keeps every finding
            // still open on the recorded gate (D3 of 2026-11-30).
            rec.carry_open(prior.as_ref());
            let blocking = rec.failing();
            rec.overrides = prior
                .map(|g| g.overrides)
                .unwrap_or_default()
                .into_iter()
                .filter(|o| blocking.contains(&o.item))
                .collect();
            rec.outcome = rec.settled_outcome();
            Some(rec)
        } else {
            None
        };
        let blocking = report["blocking"].as_array().map_or(0, Vec::len);
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_IMPACT_REPORT,
            &key.principal,
            Some(key.key_id),
            json!({
                "release_id": record.release_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "manifest_digest": record.manifest_digest,
                "report_digest": digest,
                "scope_digest": scope,
                "blocking": blocking,
                "gate": gate.is_some(),
                // Gate 4's record, ids alone, so a rebuild from the journal
                // folds the outcome and the findings an override names
                // (ADR-0087 Twin parts; ADR-0090 d18).
                "gate_outcome": gate.as_ref().map(|g| g.outcome.as_str()),
                "gate_blocking": gate.as_ref().map(GateRecord::failing),
            }),
        )?;
        let out = ImpactRecord {
            tenant_id,
            release_id: record.release_id,
            workspace_id,
            manifest_digest: record.manifest_digest.clone(),
            scope_digest: scope,
            key_id: key.key_id,
            report,
            report_digest: digest,
            computed_at: event.envelope.at.clone(),
        };
        self.commit(
            event,
            MetadataFold::ImpactReported(Box::new((out.clone(), gate))),
            None,
        )
        .await?;
        Ok(out)
    }
}
