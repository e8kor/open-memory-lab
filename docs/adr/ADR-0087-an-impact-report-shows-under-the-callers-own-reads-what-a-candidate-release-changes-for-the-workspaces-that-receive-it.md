<!--
id: adr/ADR-0087-an-impact-report-shows-under-the-callers-own-reads-what-a-candidate-release-changes-for-the-workspaces-that-receive-it
tier: engineering
status: accepted design · 2026-11-14
answers: what a person sees before publishing a release about its effect on other workspaces; whose reads the report runs under and what it says about that; how near-copies, skill and document name collisions and guardrail overlaps are found and in which scopes; what the per-scope diff of skills, guardrails and steering holds; which findings block; what it costs; and what it never reports
-->

# ADR-0087 — An impact report shows, under the caller's own reads, what a candidate release changes for the workspaces that receive it

**Status:** accepted design · 2026-11-14, by the operator, before it is built, every default as drafted · proposed the same
day · amended 2026-11-30 by the operator (D4, D5: lane D's readings for #421 decided, and the Twin parts
line; at the end of this record) · amended 2026-12-01 by the operator (F1-3: the Twin parts line's
correction decided; on that line)

**Release:** built in v0.9.0 (#421), after ADR-0085, beside ADR-0086

**Twin parts** (ADR-0090 d18, PR #388): the impact report cache, `impact_reports` (migration 0084), is folded from the `workspace.impact_report` events, so a rebuild restores it from the journal, as it does the gate record ADR-0086 keeps. *(Amended 2026-11-30 by the operator, D4: the report is computed on its first read and cached; until then this line said the report stores nothing.)* *(Read 2026-12-01 by lane F1, decided by the operator, 2026-12-01 (F1-3): `workspace.impact_report` carries digests and gate 4's outcome and blocking finding ids, never the report body, so a rebuild folds gate 4 and the overrides that name its findings, and the cache itself is not rebuilt: the next read computes the report again.)*

**Amends:** ADR-0050 (d1: the near-copy check may run over every workspace the caller reads, for this
report only)

## Context

Publishing a release changes what agents elsewhere receive. A release can add skills that shadow a
child workspace's skill of the same name (ADR-0080 d5, proposed), add guardrails that every
descendant scope under `guardrail_scope = ancestors` obeys
([ADR-0037](ADR-0037-a-guardrail-is-a-reviewed-rule-loaded-at-session-start-and-checked-at-the-tool-call.md)
d4), or repeat a memory another workspace already holds. Today nothing reports any of this.

- The near-copy check reads only the target workspace's recall scope, `universe`, and the writer's
  own held rows (`crates/oml-app/src/app.rs:5040`;
  [ADR-0050](ADR-0050-remembering-checks-what-is-already-held-replaces-instead-of-repeating-and-says-how-the-memory-will-be-found.md) d1).
- Guardrail conflicts are flagged only when two rules share a claim key
  (`crates/oml-domain/src/guardrail/mod.rs:190`); ADR-0037 :124 says a contradiction under
  different keys is not detectable.

Held against R3: a report run by one person may show only what that person's key reads
([ADR-0001](ADR-0001-the-constitution.md) d3; [ADR-0072](ADR-0072-recall-searches-the-trusted-workspaces-a-key-already-reads-chosen-per-query-by-reviewed-descriptors-and-never-widens-what-it-may-read.md) d6).
Decided, not built.

## Decision

- **d1 — The report runs under the caller's key, and its header says so.**
  `GET /v2/workspaces/{workspace}/impact?candidate=<proposal>&baseline=latest` computes every section
  under the calling key's access. The header names the key, the read-scope digest (as ADR-0086 d2
  records it) and the sentence "computed over the workspaces this key reads; workspaces it does not
  read are not covered". The report never mentions another person's held or in-progress work, not
  even as a count: a count of overlapping keys would tell the caller that unreadable work exists
  and what it touches.

- **d2 — Receiving scopes are the workspaces whose reads would serve the release, among those the
  caller reads.** These are the release node's descendants (a skill, guardrail or steering row
  reaches them through the ancestor chain), the workspaces whose keys may federate to it
  (ADR-0072 d4), and the release node itself. ADR-0085 d8's consumers read gives the count of keys
  per scope.

- **d3 — Near-copies of each changed item across every workspace the caller reads.** ADR-0050's
  measure is unchanged: the same word sequence, or MinHash with an exact Jaccard of at least 0.9
  (ADR-0050 d17). Only the node set widens, to every workspace the caller reads, trusted or in
  progress, for this report only. Remembering keeps its own scope. The cost grows with the number
  of workspaces and rows read; the MinHash index is per workspace today, so each changed item costs a
  band lookup in each. That is a bottleneck row with the build, unmeasured until then, and the
  report is computed off the request path and cached per candidate digest.

- **d4 — Name collisions are computed per receiving chain the caller can read.** For each receiving
  scope, the skill names offered along its chain after publication are compared with today's
  (ADR-0080 d5's nearest-wins rule). The report names every name the release would newly shadow,
  or newly be shadowed by. Document keys are compared within each receiving workspace. A chain is
  computed over the nodes the caller reads, and nothing per chain says whether it held others:
  the header's sentence (d1) is the only statement of coverage, so the report never discloses
  that an unreadable node exists on a particular chain.

- **d5 — Guardrail overlap is tested only against the suite's guardrail cases.** For each
  `guardrail` test case of the workspace and of each receiving scope the caller reads (ADR-0086 d1),
  the report decides the case under today's set and under the set after publication, and lists
  every case whose decision changes. ADR-0037's same-key check is kept. No pattern analysis beyond
  the cases is attempted: a rule overlap with no case to show it is not reported, and the report
  says so.

- **d6 — A per-scope diff says what changes for agents there.** For each receiving scope: skills
  added, changed, retired or shadowed; guardrails added, changed (with their effect), retired or
  of lower severity; steering added or ended; the count of keys bound `tip`, `latest` and pinned;
  and the regression result of ADR-0086's gate run where one is attached.

- **d7 — Blocking findings and the record.** These findings block until acknowledged
  (ADR-0086 d6 gate 4):
  - a newly shadowed skill name in a receiving scope;
  - a guardrail case whose decision changes in a receiving scope;
  - any breaking change in ADR-0085 d10's sense.

  Near-copies are advisory. The report is journalled as `workspace.impact_report` with its digest,
  the candidate digest and the read-scope digest, and with no claim text.

- **d8 — Contradictions between claims are out of scope until measured.** Detecting that two claims
  disagree needs a model; ADR-0074 d13 keeps the model tier off the write path, and no detector's
  precision has been measured. A later record may add an advisory section.

## Consequences

- A cached report per candidate digest; the release page links it.
- The CLI gains `oml workspaces impact <workspace> --candidate <proposal>`.
- Metrics: `oml_impact_report_seconds` (a histogram) and `oml_impact_blocking_findings_total`.
- A doctor line names proposals whose report is older than their candidate.
- Two people with different reads see different reports of one candidate. That is intended, and the
  ratifier's report is the one recorded for the gate.

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **A report under a server identity that reads the whole tenant** | Would show the caller content and structure its key cannot read (R3), and an admin's content reads are single, reasoned and journalled (ADR-0089 d10), never a tenant-wide computation for someone else. |
| **A count of overlapping keys in other people's in-progress work** | The count itself discloses that unreadable work exists and what it touches. |
| **Pattern-level guardrail conflict analysis** | Rules are shell-token patterns; proving two never overlap is undecidable in general, and a heuristic without cases produces findings nobody can check. |
| **Model-based contradiction detection now** | Off the write path by ADR-0074 d13 and unmeasured; a blocking gate on an unmeasured detector would stop releases on noise. |
| **Widen the remembering near-copy scope too** | Every write would pay a tenant-wide search; the cost belongs to the publish, which happens rarely. |

## Readings lane D takes to build #421 (2026-11-30), decided by the operator, 2026-11-30

Lane D marked these readings for the operator on PR #552, and the operator accepted them on
2026-11-30 with ADR-0086's: each is **decided by the operator, 2026-11-30**. **D4** is the first
reading, the report computed on first read and cached, which amends the Twin parts line above;
**D5** is the second, the receiving scopes.

- **Off the request path, read as cached.** The first read of a candidate under a read scope
  computes the report on that request and caches it for the candidate's digest and the scope
  (migration 0084); later reads serve the cache. A key that may publish the candidate and whose
  report is not yet recorded for gate 4 computes afresh, so its own report is the one recorded
  (Consequences). No background worker computes reports. The cost is a bottleneck row.
- **Receiving scopes** are the release node and its descendants the caller reads. Keys that
  federate to the node are counted through the release node's consumers (ADR-0085 d8; decision 5,
  the public reach its own bucket) at the report's level, not per scope; federation sources read a
  release only once it is published (O3), so no federating scope is listed. The operator may
  extend this.
- **Near-copies** compare each added or changed member against the promoted tips of every
  workspace the caller reads, never a held row of anyone, the caller's included, and never a member
  of the candidate or of the baseline.
- **Name collisions.** A shadowing is a `(command, place)` pair the offered set at a receiving scope
  holds after publication and not before, over the members on that scope's chain and the
  promoted skills of the node's readable ancestors; both directions of d4 are findings of kind
  `shadowed`. A document key the release adds at its node that a receiving workspace below holds
  too is an advisory `document_collision`.
- **Finding ids** are `<kind>:<workspace_id>:<subject>`, stable for one candidate and read scope;
  an impact override names one. A breaking item is counted only in a workspace the caller reads.
- **`baseline`** takes `latest` alone: the node's latest published release, or none.
