//! A workspace's test runs (ADR-0086 d1-d5; decision 15 of 2026-11-29):
//! the server runs a suite under the caller's key, synthetically, against
//! the tip, a published release or a candidate, records the read scope it
//! ran with, and journals case ids and outcomes only. A run against a
//! candidate whose scope covers its subtree is a gate run and records gate
//! 3 for the candidate's digest (d5, d6).

use std::collections::BTreeSet;

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::claim_kinds::TestShape;
use oml_domain::guardrail::{CachedRule, Rule, ToolCall, check};
use oml_domain::name::{NamedKind, Reference};
use oml_domain::release::{
    Gate, GateRecord, ReleaseRecord, ReleaseState, manifest_digest, sort_members,
};
use oml_domain::test_case::{
    Against, CASES_PER_SUITE_MAX, Expect, Outcome, RUNS_PER_HOUR_MAX, TestCase, doc_links,
    parse_case, recall_passes, scope_digest,
};
use oml_domain::{EventTime, MemoryKind, MemoryStatus, Role, UsedBy, event_types};

use super::releases::member_of;
use super::{App, Caller, require_admissible};
use crate::ports::{Clock, IdGen, JournalStore, MetadataFold, Scanner, Signer};
use crate::search::MatchMode;
use crate::types::{
    AnchorFilter, AppError, Bearer, CaseOutcome, GuardrailRequest, KindFields, MemoryRecord,
    RecallRequest, TestRunRecord,
};

/// The directory a guardrail case's built-in cache rule is checked
/// against: no server path, so only a case naming `oml/guardrails` itself
/// meets it, as the hook would.
const NO_CACHE_DIR: &str = "/nonexistent/oml/test-run";

/// What a run reads, resolved (d2): the release or candidate, if any.
pub(crate) struct RunTarget {
    pub against: Against,
    pub release: Option<ReleaseRecord>,
}

/// The content a run or a report reads in the release subtree: the
/// release's members, or the subtree's promoted tips the caller reads.
pub(crate) struct Content {
    pub rows: Vec<MemoryRecord>,
    pub digest: String,
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// `against` resolved on `workspace_id` (d2, d5): `tip`; a published or
    /// withdrawn release by its label; a candidate by its id, which an
    /// agent key never reads (ADR-0085 D3), nor a key linked to a disabled
    /// person (`person_disabled`; N14). A label or id the node does not
    /// hold is absent; a candidate no longer `proposed` is
    /// `workspace.release_refused`, `state`.
    pub(crate) async fn run_target(
        &self,
        caller: &Caller,
        workspace_id: Uuid,
        against: &str,
    ) -> Result<RunTarget, AppError> {
        let tenant_id = caller.key.tenant_id;
        let against = Against::parse(against).map_err(|r| AppError::AdminField {
            field: "against",
            message: r.reason.to_owned(),
        })?;
        let release = match &against {
            // A release-bound agent key reads the tip only where d7 lets an
            // agent key bind it, inside or above an in-progress root: a tip
            // run elsewhere would read what its binding withholds (ADR-0085
            // d7; ADR-0086 d2, as read 2026-12-01).
            Against::Tip
                if caller.key.used_by == UsedBy::Agent
                    && caller.binding().release_bound()
                    && !self.in_progress_audience(tenant_id, workspace_id).await? =>
            {
                return Err(AppError::AdminField {
                    field: "against",
                    message: "agent_not_at_tip: a latest or pinned agent key runs against a release, never the tip, outside an in-progress workspace".to_owned(),
                });
            }
            // A key linked to a disabled person reads as `latest` and runs
            // no test against the tip, whatever its binding (ADR-0085 R7
            // of 2026-12-03; #563).
            Against::Tip if caller.key.linked_person_disabled => {
                return Err(AppError::AdminField {
                    field: "against",
                    message: "person_disabled: a key linked to a disabled person runs against a release, never the tip".to_owned(),
                });
            }
            Against::Tip => None,
            Against::Release(label) => Some(
                self.journal
                    .releases(tenant_id, Some(workspace_id), None)
                    .await?
                    .into_iter()
                    .find(|r| {
                        r.label.as_deref() == Some(label.as_str())
                            && matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
                    })
                    .ok_or(AppError::NotFound)?,
            ),
            Against::Candidate(id) => {
                if !matches!(caller.key.used_by, UsedBy::Person | UsedBy::Service) {
                    return Err(AppError::NotFound);
                }
                super::releases::refuse_disabled_candidate(&caller.key, "against")?;
                let r = self
                    .journal
                    .release(tenant_id, *id)
                    .await?
                    .filter(|r| r.workspace_id == workspace_id)
                    .ok_or(AppError::NotFound)?;
                if r.state != ReleaseState::Proposed {
                    return Err(AppError::ReleaseRefused {
                        workspace_id,
                        reason: oml_domain::release::ReleaseRefusal::State,
                        members: Vec::new(),
                    });
                }
                Some(r)
            }
        };
        Ok(RunTarget { against, release })
    }

    /// The content in `nodes` a run or a report reads (d2, d5): a release's
    /// members in the nodes, each still held, with its manifest digest;
    /// else the nodes' promoted tips, no retirement, with the digest a cut
    /// of them would carry.
    pub(crate) async fn run_content(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
        release: Option<&ReleaseRecord>,
    ) -> Result<Content, AppError> {
        if let Some(r) = release {
            let ids: Vec<Uuid> = self
                .journal
                .release_members(tenant_id, r.release_id)
                .await?
                .into_iter()
                .filter(|m| nodes.contains(&m.workspace_id))
                .map(|m| m.memory_id)
                .collect();
            let rows = self.journal.memories(tenant_id, &ids).await?;
            return Ok(Content {
                rows,
                digest: r.manifest_digest.clone(),
            });
        }
        let rows: Vec<MemoryRecord> = self
            .journal
            .export_versions(tenant_id, nodes, &[])
            .await?
            .into_iter()
            .filter(|m| m.status == MemoryStatus::Promoted && m.is_tip && !m.retirement)
            .collect();
        let mut members: Vec<_> = rows.iter().map(member_of).collect();
        sort_members(&mut members);
        Ok(Content {
            digest: manifest_digest(&members),
            rows,
        })
    }

    /// `POST /v2/workspaces/{w}/test-runs {against}` (ADR-0086 d2, d3, d5;
    /// decision 15): runs every promoted `test` case of the node's subtree
    /// that the caller reads, under the caller's key and never wider, with
    /// `against` in place of its binding. Each read is synthetic: no recall
    /// event, no rank, no `recalls` meter; the run counts once on the
    /// account's `test_runs` meter and journals `workspace.test_run` with
    /// ids and outcomes alone. Refused before any case runs: a workspace
    /// past [`RUNS_PER_HOUR_MAX`] gate runs, or as many advisory runs, this
    /// hour, the two counted apart (`limit.rate`, `details.runs`), a suite
    /// over [`CASES_PER_SUITE_MAX`] cases (`limit.quota`), and a run
    /// against a candidate whose read scope does not cover every node of
    /// its subtree (`gate.run_scope_insufficient`). A candidate run is a
    /// gate run and records gate 3 for the candidate's digest; every other
    /// run is advisory. The chain head is read after the cases run and
    /// before the candidate's state is read again, so a publish landing in
    /// between fails the commit (ADR-0097 d2).
    ///
    /// # Errors
    /// The refusals above, `against` refused naming the field, the
    /// caller's key and access, and the store's.
    pub async fn run_tests(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        against: &str,
    ) -> Result<TestRunRecord, AppError> {
        self.run_tests_counted(bearer.into(), workspace, against)
            .await
    }

    /// The tenant's test runs this process refused before any case ran,
    /// `(scope, rate, cap)` (the doctor's `gate.run_scope_insufficient` and
    /// `test_run.refused` lines).
    #[must_use]
    pub fn run_refusals(&self, tenant_id: Uuid) -> (u64, u64, u64) {
        self.run_refusals
            .lock()
            .expect("run refusals")
            .get(&tenant_id)
            .copied()
            .unwrap_or_default()
    }

    /// `e`, counted for the doctor.
    fn refusal(&self, tenant_id: Uuid, e: AppError) -> AppError {
        let mut all = self.run_refusals.lock().expect("run refusals");
        let slot = all.entry(tenant_id).or_default();
        match e {
            AppError::GateRunScopeInsufficient { .. } => slot.0 += 1,
            AppError::TestRunsRate { .. } => slot.1 += 1,
            AppError::TestSuiteOverCap { .. } => slot.2 += 1,
            _ => {}
        }
        e
    }

    /// Whether the workspace's pool for this run, gate runs or advisory
    /// runs, has room this hour: each holds [`RUNS_PER_HOUR_MAX`], counted
    /// apart, so advisory runs never refuse a gate run (decision 15 as
    /// F1-2 of 2026-12-01 amends it; finding gates-10).
    async fn runs_admitted(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        hour_ago: &EventTime,
        gate: bool,
    ) -> Result<(), AppError> {
        if self
            .journal
            .test_runs_since(tenant_id, workspace_id, hour_ago, gate)
            .await?
            >= RUNS_PER_HOUR_MAX
        {
            return Err(self.refusal(
                tenant_id,
                AppError::TestRunsRate {
                    limit: RUNS_PER_HOUR_MAX,
                    retry_after_secs: 60,
                    runs: if gate { "gate" } else { "advisory" },
                },
            ));
        }
        Ok(())
    }

    /// Whether a run of `target` is a gate run (ADR-0086 d5 as R2 of
    /// 2026-12-01 amends it): a candidate run by a service key, or by a
    /// person's reviewer key that may ratify the candidate (d6). Any other
    /// run is advisory: it records no gate 3 and counts in the advisory
    /// pool.
    async fn gate_run(&self, caller: &Caller, target: &RunTarget) -> Result<bool, AppError> {
        let Some(release) = target.release.as_ref().filter(|_| target.against.gate()) else {
            return Ok(false);
        };
        Ok(caller.key.used_by == UsedBy::Service || self.may_ratify(caller, release).await?)
    }

    /// [`Self::gate_run`] for `caller`'s key and access read now: a key
    /// revoked or past its expiry since the run began runs no gate.
    async fn gate_run_now(
        &self,
        caller: &Caller,
        target: &RunTarget,
        now: &EventTime,
    ) -> Result<bool, AppError> {
        let key = caller.key();
        match self.journal.key(key.tenant_id, key.key_id).await? {
            Some(key) if key.revoked_at.is_none() && !key.expired_at(now) => {
                let fresh = self.caller_of(key).await?;
                self.gate_run(&fresh, target).await
            }
            _ => Ok(false),
        }
    }

    async fn run_tests_counted(
        &self,
        bearer: Bearer<'_>,
        workspace: Reference,
        against: &str,
    ) -> Result<TestRunRecord, AppError> {
        const VERB: &str = "run_tests";
        let caller = self.authenticate_bearer(bearer).await?;
        let key = caller.key.clone();
        require_admissible(&key, Role::Reader, VERB)?;
        let tenant_id = key.tenant_id;
        let workspace_id = self.resolve(&key, NamedKind::Workspace, &workspace).await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        let target = self.run_target(&caller, workspace_id, against).await?;
        let now = self.clock.now();
        let hour_ago = EventTime::from_unix_micros(now.unix_micros() - 3_600_000_000)
            .unwrap_or_else(|| now.clone());
        // A candidate run is a gate run only for a service key or a person
        // who may ratify the candidate; any other key's is advisory and
        // counts in the advisory pool (ADR-0086 R2 of 2026-12-01).
        let mut gate = self.gate_run(&caller, &target).await?;
        self.runs_admitted(tenant_id, workspace_id, &hour_ago, gate)
            .await?;
        let subtree: Vec<Uuid> = self
            .journal
            .workspace_subtree(tenant_id, workspace_id)
            .await?
            .iter()
            .map(|w| w.workspace_id)
            .collect();
        let readable = self.nodes_with(&caller, workspace_id, Role::Reader).await?;
        if gate && subtree.iter().any(|n| !readable.contains(n)) {
            return Err(self.refusal(
                tenant_id,
                AppError::GateRunScopeInsufficient { workspace_id },
            ));
        }
        let scope = scope_digest(&readable, &target.against.spelled());
        let content = self
            .run_content(tenant_id, &readable, target.release.as_ref())
            .await?;
        let mut suite: Vec<&MemoryRecord> = content
            .rows
            .iter()
            .filter(|m| m.kind == MemoryKind::Test && m.status == MemoryStatus::Promoted)
            .collect();
        suite.sort_by(|a, b| {
            a.claim_key
                .cmp(&b.claim_key)
                .then(a.memory_id.cmp(&b.memory_id))
        });
        if suite.len() > CASES_PER_SUITE_MAX {
            return Err(self.refusal(
                tenant_id,
                AppError::TestSuiteOverCap {
                    limit: CASES_PER_SUITE_MAX,
                    used: suite.len(),
                },
            ));
        }
        let started = std::time::Instant::now();
        let run_caller = caller.for_run(
            target
                .release
                .as_ref()
                .map(|r| (r.workspace_id, r.release_id)),
        );
        let mut cases = Vec::with_capacity(suite.len());
        let mut results = Vec::with_capacity(suite.len());
        for m in suite {
            let shape = match m.kind_fields.as_deref() {
                Some(KindFields::Test { shape }) => Some(*shape),
                _ => None,
            };
            let (outcome, detail) = match shape {
                None => (Outcome::Fail, json!({ "reason": "no_shape" })),
                Some(shape) => match parse_case(shape, &m.body) {
                    Err(r) => (Outcome::Fail, json!({ "reason": "body", "field": r.field })),
                    Ok(case) => {
                        self.run_case(
                            &run_caller,
                            m,
                            &case,
                            &content.rows,
                            target.release.is_some(),
                        )
                        .await?
                    }
                },
            };
            cases.push(CaseOutcome {
                claim_key: m.claim_key.clone(),
                artifact_id: m.memory_id,
                version: m.version,
                outcome,
            });
            results.push(json!({
                "claim_key": m.claim_key,
                "artifact_id": m.memory_id,
                "version": m.version,
                "workspace_id": m.workspace_id,
                "shape": shape.map(TestShape::as_str),
                "outcome": outcome.as_str(),
                "detail": detail,
            }));
        }
        let run_id = self.ids.new_id();
        let mut record = TestRunRecord {
            run_id,
            tenant_id,
            workspace_id,
            key_id: key.key_id,
            user_root: key.user,
            against: target.against.spelled(),
            release_id: target.release.as_ref().map(|r| r.release_id),
            target_digest: content.digest.clone(),
            scope_digest: scope.clone(),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            gate,
            cases,
            results: json!({ "cases": results }),
            created_at: now,
        };
        let failing = record.failing();
        // The head before the candidate is read again, so a publish or a
        // second gate record between the two fails the commit (#539).
        let prev = self.head_event(tenant_id).await?;
        // The run's class read again after the head, from the key and its
        // grants and denials as they stand now, never the snapshot the run
        // authenticated with: a grant revoked, a denial or a proposal
        // changed meanwhile leaves the run advisory (R2; ADR-0070 d8;
        // finding r2-new-1).
        if gate
            && !self
                .gate_run_now(&caller, &target, &record.created_at)
                .await?
        {
            gate = false;
            record.gate = false;
        }
        // The hour's runs counted again after the head: a run committed in
        // between moves the head and fails this commit, so two concurrent
        // runs never both pass the cap (decision 15; gates-10).
        self.runs_admitted(tenant_id, workspace_id, &hour_ago, gate)
            .await?;
        let gate_record = match &target.release {
            Some(r) if gate => {
                let current = self
                    .journal
                    .release(tenant_id, r.release_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                if current.state != ReleaseState::Proposed
                    || current.manifest_digest != r.manifest_digest
                {
                    return Err(AppError::ReleaseRefused {
                        workspace_id,
                        reason: oml_domain::release::ReleaseRefusal::State,
                        members: Vec::new(),
                    });
                }
                let prior = self
                    .journal
                    .release_gates(tenant_id, r.release_id)
                    .await?
                    .into_iter()
                    .find(|g| g.gate == Gate::Tests);
                let mut rec = GateRecord::plain(
                    Gate::Tests,
                    &r.manifest_digest,
                    oml_domain::release::GateOutcome::Passed,
                );
                rec.detail = json!({
                    "run_id": run_id,
                    "scope_digest": scope,
                    "failing": failing,
                });
                // A run under another key's reads keeps every case still
                // open on the recorded gate (ADR-0086 d6; D3 of 2026-11-30).
                rec.carry_open(prior.as_ref());
                let open = rec.failing();
                rec.overrides = prior
                    .map(|g| g.overrides)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|o| open.contains(&o.item))
                    .collect();
                rec.outcome = rec.settled_outcome();
                Some((r.release_id, rec))
            }
            _ => None,
        };
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_TEST_RUN,
            &key.principal,
            Some(key.key_id),
            json!({
                "run_id": run_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "against": record.against,
                "release_id": record.release_id.map(|r| r.to_string()),
                "target_digest": record.target_digest,
                "scope_digest": record.scope_digest,
                "server_version": record.server_version,
                "gate": gate,
                "cases": record.cases.iter().map(CaseOutcome::to_json).collect::<Vec<_>>(),
            }),
        )?;
        record.created_at = event.envelope.at.clone();
        self.commit(
            event,
            MetadataFold::TestRunRecorded(Box::new((record.clone(), gate_record))),
            None,
        )
        .await?;
        self.observer
            .test_run_finished(started.elapsed().as_secs_f64(), failing.len() as u64);
        Ok(record)
    }

    /// One case under the run's caller (d1, d4). A read the case's scope
    /// refuses fails the case, naming the refusal; a store failure fails
    /// the run.
    async fn run_case(
        &self,
        caller: &Caller,
        m: &MemoryRecord,
        case: &TestCase,
        content: &[MemoryRecord],
        release_run: bool,
    ) -> Result<(Outcome, Value), AppError> {
        let workspace: Reference = m.workspace_id.into();
        let pass = |ok: bool| if ok { Outcome::Pass } else { Outcome::Fail };
        match case {
            TestCase::Recall {
                query,
                kinds,
                expected,
                within,
                absent,
            } => {
                let req = RecallRequest {
                    query: query.clone(),
                    k: usize::try_from(*within).unwrap_or(usize::MAX),
                    workspace: Some(workspace),
                    kinds: kinds.clone(),
                    include_text: false,
                    include_unreviewed: release_run.then_some(false),
                    max_tokens: None,
                    search: None,
                    match_mode: MatchMode::Any,
                    timings: false,
                    include_expired: false,
                    now: None,
                    anchor: AnchorFilter::default(),
                    sources: None,
                    as_of: None,
                };
                match self.recall_as(caller, &req).await {
                    Ok(result) => {
                        let served: Vec<String> = result
                            .hits
                            .iter()
                            .map(|h| h.served.memory.claim_key.clone())
                            .collect();
                        let ok = recall_passes(expected, absent, *within, &served);
                        Ok((pass(ok), json!({ "served": served })))
                    }
                    Err(AppError::Store(e)) => Err(AppError::Store(e)),
                    Err(e) => Ok((Outcome::Fail, json!({ "reason": refusal_word(&e) }))),
                }
            }
            TestCase::Guardrail {
                tool,
                input,
                cwd,
                expect,
            } => {
                let set = match self
                    .guardrails_as(
                        caller,
                        &GuardrailRequest {
                            workspace: Some(workspace),
                            include_own_held: false,
                        },
                    )
                    .await
                {
                    Ok(set) => set,
                    Err(AppError::Store(e)) => return Err(AppError::Store(e)),
                    Err(e) => {
                        return Ok((Outcome::Fail, json!({ "reason": refusal_word(&e) })));
                    }
                };
                // The signed effect: a held rule's development-time
                // `effect_inside` is never applied (d4).
                let rules: Vec<CachedRule> = set
                    .guardrails
                    .iter()
                    .filter_map(|g| {
                        let rule = Rule::parse(g.rule.as_ref()?).ok()?;
                        Some(CachedRule {
                            artifact_id: g.artifact_id,
                            body: g.body.clone(),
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
                let got = Expect::of(decision.as_ref().map(|d| d.effect));
                Ok((
                    pass(got == *expect),
                    json!({ "decision": got.as_str(), "expected": expect.as_str() }),
                ))
            }
            TestCase::Skill { skill, shadows } => {
                let (scope, offer, rows) =
                    match self.offered_skills(caller, Some(&workspace), false).await {
                        Ok(found) => found,
                        Err(AppError::Store(e)) => return Err(AppError::Store(e)),
                        Err(e) => {
                            return Ok((Outcome::Fail, json!({ "reason": refusal_word(&e) })));
                        }
                    };
                let own = caller.own_key_ids();
                let found = offer.offered.iter().find(|o| {
                    o.command == *skill
                        && scope.released.admits(
                            o.candidate.node,
                            o.candidate.artifact_id,
                            o.candidate.held
                                && rows
                                    .get(&o.candidate.artifact_id)
                                    .is_some_and(|r| own.contains(&r.author_key_id)),
                        )
                });
                let Some(found) = found else {
                    return Ok((Outcome::Fail, json!({ "reason": "not_offered" })));
                };
                let parses = rows
                    .get(&found.candidate.artifact_id)
                    .is_some_and(|r| oml_domain::claim_kinds::check_skill_body(&r.body).is_ok());
                let shadowed: Vec<String> = found
                    .overrides
                    .iter()
                    .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
                    .collect();
                let unexpected: Vec<&String> =
                    shadowed.iter().filter(|s| !shadows.contains(s)).collect();
                Ok((
                    pass(parses && unexpected.is_empty()),
                    json!({ "parses": parses, "shadows": shadowed }),
                ))
            }
            TestCase::Document { document } => {
                let docs: BTreeSet<&str> = content
                    .iter()
                    .filter(|r| r.kind == MemoryKind::Document)
                    .map(|r| r.claim_key.as_str())
                    .collect();
                let Some(doc) = content.iter().find(|r| {
                    r.kind == MemoryKind::Document
                        && r.claim_key == *document
                        && r.workspace_id == m.workspace_id
                }) else {
                    return Ok((Outcome::Fail, json!({ "reason": "not_found" })));
                };
                let format = if doc.format.media_type == "text/markdown" {
                    oml_passage::Format::Markdown
                } else {
                    oml_passage::Format::Plain
                };
                let fits = oml_passage::passages(&doc.body, format).is_ok();
                let unresolved: Vec<String> = doc_links(&doc.body)
                    .into_iter()
                    .filter(|k| !docs.contains(k.as_str()))
                    .collect();
                Ok((
                    pass(fits && unresolved.is_empty()),
                    json!({ "fits": fits, "unresolved": unresolved }),
                ))
            }
        }
    }

    /// `GET /v2/workspaces/{w}/test-runs/{id}` (d3): a run of the node
    /// within its 90 days, with its full result to the key that ran it, and
    /// its case ids and outcomes alone to a ratifier of its release.
    ///
    /// # Errors
    /// A run the node does not hold, or past its 90 days (absent), the
    /// caller's key and access, and the store's.
    pub async fn read_test_run(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        run_id: Uuid,
    ) -> Result<TestRunRecord, AppError> {
        const VERB: &str = "read_test_run";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        require_admissible(&caller.key, Role::Reader, VERB)?;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        let now = self.clock.now().unix_micros();
        let kept = oml_domain::test_case::RESULT_RETENTION_DAYS * 86_400 * 1_000_000;
        let mut run = self
            .journal
            .test_run(caller.key.tenant_id, run_id)
            .await?
            .filter(|r| r.workspace_id == workspace_id)
            .filter(|r| now - r.created_at.unix_micros() <= kept)
            .ok_or(AppError::NotFound)?;
        // The full result was computed under the running key's reads: it is
        // that key's alone. A ratifier of the run's release reads its ids
        // and outcomes, no detail; any other key reads nothing (d3, R3).
        if caller.own_key_ids().contains(&run.key_id) {
            return Ok(run);
        }
        let ratifier = match run.release_id {
            Some(release_id) => match self
                .journal
                .release(caller.key.tenant_id, release_id)
                .await?
            {
                Some(record) => self.may_ratify(&caller, &record).await?,
                None => false,
            },
            None => false,
        };
        if !ratifier {
            return Err(AppError::NotFound);
        }
        if let Some(cases) = run.results.get_mut("cases").and_then(Value::as_array_mut) {
            for case in cases {
                case["detail"] = Value::Null;
            }
        }
        Ok(run)
    }
}

/// The word a case's refused read is recorded under: never the refusal's
/// text, which may name what the caller reads.
fn refusal_word(e: &AppError) -> &'static str {
    match e {
        AppError::NonePublished { .. } => "none_published",
        AppError::NotFound => "not_found",
        _ => "refused",
    }
}
