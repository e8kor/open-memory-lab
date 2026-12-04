<!--
id: adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates
tier: engineering
status: accepted design · 2026-11-14
answers: what a workspace test case is and how it is reviewed; who runs a suite, under which key and against which content; what a run records and what it must never record or count; how a guardrail case reads a rule served inside an in-progress workspace; which runs count as a gate and which are advisory; the order of the gates before a release is published, who passes each and who may override it; what CI may do; and the questions left for the operator
-->

# ADR-0086 — A workspace's tests are reviewed claims the server runs under the caller's key, and a release is published only through ordered gates

**Status:** accepted design · 2026-11-14, by the operator, before it is built, with its two questions decided at their
recommendations, the override route added (#384), and every other default as drafted · proposed
the same day · amended 2026-11-29 by the operator's decisions on the v0.9.0 build plan (gates 3
and 4 recorded `not_built` while unbuilt; the retention, caps and gate list; the decisions of
2026-11-29 at the end of this record) · amended 2026-11-30 by the operator (A7: lane A's readings
for #420 accepted, and the gate list, `workspace.gates_set`, the gates review list and the Gate
overrides group built with #419 and #421; at the end of this record) · amended 2026-11-30 by the
operator (D1 to D9: lane D's readings for #419 and #420 decided; at the end of this record) ·
amended 2026-12-01 by the operator (lane F1's readings decided; F1-1: a pending gate-list proposal
or ladder move is withdrawn or rejected; F1-2: gate runs counted apart from advisory runs, amending
decision 15; at the end of this record) · amended 2026-12-01 by the operator after the re-review (R2: only a service
key's and a ratifier's candidate runs count in the gate pool; R3: the merge lane's three readings;
at the end of this record)

**Release:** built in v0.9.0 (#419, #420), after ADR-0085; not built: the `test_runs` meter in the usage reads, the ledger and the console

**Twin parts** (ADR-0090 d18, PR #388): test runs, their case results and the gate records, overrides included, are journal or part, never excluded; the build names each column's class under ADR-0090 d4.

**Amends:** ADR-0012 (d3: the review policy object gains the gate list), ADR-0054 (d6: a test run
records no recall event and moves no rank)

## Context

A person building a workspace cannot write down "this query must find the refund runbook in the top
three", "`git push --force origin main` must be denied" or "the `refund-flow` skill must render",
run it before review, or see it fail when a later change breaks it. The recall eval measures its
own 200-memory corpus and does not evaluate what a workspace holds (`eval/recall/run.py:156`,
`docs/operations/recall-eval.md:10`); the real-usage replay is admin only and has no workspace filter
(`crates/oml-app/src/app/usage.rs:257`); the guardrail check runs on the client from a session
cache with no "evaluate this call" command (`crates/oml-guardrail/src/check.rs:118`). The scan, review,
commit and a release proposal (ADR-0085) are separate acts with no order and no record linking them.

Held against R1 (a gate a person must pass is passed by a person), R2 (a test case changes what a
release is held to, so it is reviewed content) and R3 (a run reads only what its caller may read)
([ADR-0001](ADR-0001-the-constitution.md)). Decided, not built.

## Decision

- **d1 — A test case is a claim of kind `test`, claim key `test/<name>`, in one of four shapes.**

  | Shape | Body | Passes when |
  |---|---|---|
  | `recall` | a query, optional filters, expected claim keys, `within` k, optional `absent` keys | every expected key is in the top k and no absent key is |
  | `guardrail` | a tool name and its input, as a PreToolUse payload | the decision under the signed `effect` equals `allow`, `ask` or `deny` (d4) |
  | `skill` | a skill name, optional `shadows` | it parses, fits ADR-0080 d9's size, is offered at its workspace, and shadows only what `shadows` names |
  | `document` | a document key | it parses, its passages fit ADR-0081 d3's limits, and its `doc/` links resolve |

  A case is reviewed like any claim (R2): one written with the change it tests is held with it.
  Inside the author's own user root, which never leaves development (ADR-0085 d17), the author's
  second reviewer key may approve it, marked `same_user` ([ADR-0046](ADR-0046-the-lifecycle-claim-edges-and-the-brief-ship-in-v0-5-2-inside-user-roots-with-no-new-tool.md) d2);
  elsewhere a reviewer outside its lineage that is not a key of the author's person approves it, a
  reviewer crew's agent key included, since a test is knowledge (the operator, 2026-11-14: "Agents approve knowledge"). A test case is never served as a hit, a prompt or a resource.

- **d2 — The server runs a suite under the caller's key and records the caller's read scope.**
  `POST /v2/workspaces/{workspace}/test-runs {against}` evaluates every promoted `test` claim in the
  subtree with the reads the server already has: recall with the workspace's pipeline,
  `oml-guardrail`'s `decide` over the guardrail set, the skill and document checks. It runs under
  the calling key's access, never wider (ADR-0072 d6), and records a digest of the read scope it
  ran with (the served node set and the binding resolution). A run is only as good as the scope it
  saw, and the record says which scope that was. `against` is `release:<label>`,
  `candidate:<proposal>` (d5) or `tip`, and it overrides the calling key's binding for the run;
  access still bounds it. A gate run whose read scope does not cover every node of the release
  subtree is refused as a gate, `gate.run_scope_insufficient`. A run is started from the CLI (`oml workspaces test`), the
  console or CI, all through this route; a result computed on a client is never a gate.

- **d3 — A run is synthetic: it writes no recall event, moves no rank and no meter, and journals
  case ids and outcomes only.** Its reads are marked synthetic, so they enter neither
  `recall_events` nor the outcome labels (ADR-0054 d6), never feed a usage rank (ADR-0054 d7), and
  do not count on the `recalls` meter
  ([ADR-0071](ADR-0071-every-account-is-metered-by-counters-the-write-updates-in-its-own-transaction-and-named-quota-profiles-set-its-limits.md) d2).
  A run counts once on a new `test_runs` meter. Its journal event, `workspace.test_run`, carries the
  run id, the target digest, the read-scope digest, the server version, and per case the claim key,
  the version and `pass` or `fail`. No query text, hit, tool input or decision text goes into the
  journal; the full result is served to the caller and kept for the release page for a retention set at the build.
  *(Set 2026-11-29 by the operator, decision 15 at the end of this record: 90 days.)*

- **d4 — A guardrail case is judged against the signed `effect`, never the in-progress downgrade.**
  Inside an in-progress workspace a held rule is served with `effect_inside: "ask"` (ADR-0080 d10), and a test of it reads the signed `effect`, so a suite passes or fails on what the
  rule will do once published, not on its development-time softening.

- **d5 — Gate runs count only against the candidate manifest; runs on in-progress content are
  advisory.** The candidate is the manifest a release proposal would publish (ADR-0085 d1): promoted
  versions only. A run against it is a gate run, valid for exactly that manifest digest, which is
  fixed at the proposal (ADR-0085 d1). A run under a `tip` key inside an in-progress
  workspace may read held items and is marked advisory, for the developer; it never satisfies a gate.

- **d6 — A release is published only through ordered gates, each recorded against the candidate
  digest.**

  | Gate | Runs | Passes when | Override |
  |---|---|---|---|
  | 1. Scan | at the proposal, a re-scan of every member whose `scanned_under` is older than the server's current rule set ([ADR-0074](ADR-0074-the-scan-names-a-threat-class-for-every-finding-refuses-only-what-can-never-be-safe-holds-or-annotates-the-rest-and-recall-serves-every-hit-as-data-with-its-findings.md); ADR-0065 d15) | no member draws a veto or a hold under the current rules | none: a finding is fixed by a new version, never waived |
  | 2. Review | per-item verdicts ([ADR-0055](ADR-0055-a-person-reviews-a-listed-set-of-held-items-in-one-act-each-item-judged-and-signed-as-one-verdict.md)) | every member promoted, which a manifest guarantees | none: R2 has no override |
  | 3. Tests | a gate run (d5) | every case passes and none regresses against the latest release | the ratifier, per case, with a reason |
  | 4. Impact | ADR-0087's report on the candidate, computed under the ratifier's key; that report is the one that counts | every blocking finding acknowledged | the ratifier, per finding, with a reason |
  | 5. Publish | ADR-0085 d4 | gates 3 and 4 recorded for this digest | not applicable: this is the person's act |

  An override is journalled as `workspace.gate_override {release, gate, case or finding, reason}`
  under the ratifier's key. Its route is
  `POST /v2/workspaces/{w}/releases/{proposal}/gates/{gate}/override {reason, case | finding}`
  (#384), with `gate` `tests` or `impact` and the body naming the one case or finding it waives;
  the reason is required, stored in clear and scanned. Any ratifier may override (the operator,
  2026-11-14): a person's reviewer key (`used_by: person`) that may publish the proposal under
  ADR-0085 d4. The proposer's key, or any key of the proposer's person or principal, is refused
  `gate.override_not_ratifier`, as are agent, admin and service keys. Every override is journalled
  and shown on the release's page and in its gate records, with its key and reason; the publish
  does not require that its own key made the overrides. The scan and review gates answer
  `request.validation`, `details.field: gate`: they have no override. The To do page lists a
  blocking gate on a candidate the person's key would ratify as a Gate overrides row
  (ADR-0083 d11). A workspace's review policy object (ADR-0012 d3) lists which of gates 1,
  3 and 4 apply; gates 2 and 5 always apply. The default is all of them where a suite exists, and
  gates 1 and 4 everywhere. Changing the list is a two-person act: one person's reviewer key on the
  node proposes it and another person's ratifies it, journalled as `workspace.gates_set`.
  *(Read 2026-11-29 by the operator, decision 1 at the end of this record: until gates 3 and 4
  are built, a publish records them `not_built`; decision 15 sets the list's pattern.)*

- **d7 — CI runs tests and attaches results; it never proposes, ratifies or overrides.** A CI
  service key learns of a proposal from the releases listing or the events tail (ADR-0085 d4),
  starts a run `against: candidate:<proposal>`, and attaches it; that is all it does. A service
  key's binding defaults to `latest` (ADR-0085 d7), and `against` sets what the run reads. Proposal
  and publication are two persons' acts (ADR-0085 d4).

- **d8 — Agent-driven scenario tests stay outside the gates.** A session of an agent against the
  workspace, judged afterwards, needs a model and a judge whose agreement is unmeasured. Its evidence
  can come from the release's telemetry (ADR-0085 d12) until a measured judge exists.

## Consequences

- A migration adds test runs and gate records; the kind list gains `test`.
- `oml workspaces test [--against …] [--attach <proposal>]`; a Tests section on the workspace's page;
  the release page shows the gate records.
- Doctor lines: proposals with no gate run, or with one refused for scope; overrides on published
  releases.
- Metrics: `oml_test_run_seconds` (a histogram), `oml_test_cases_failed_total`,
  `oml_gate_overrides_total{gate}`.
- Each run costs one recall per `recall` case and one decision per `guardrail` case; a cap on cases
  per suite and runs per hour is set at the build, unmeasured until then. *(Set 2026-11-29 by the
  operator, decision 15 at the end of this record: 200 cases per suite, 30 runs per hour per
  workspace, both unmeasured. Amended 2026-12-01 by the operator, F1-2: 30 gate runs and 30
  advisory runs per hour per workspace, counted apart; R2 of the same day: a candidate run counts
  as a gate run only for a service key or a person who may ratify the candidate.)*
- The operator's answers of 2026-11-14, each the recommendation: the ratifier overrides a failing
  test or a blocking finding with a reason (d6), through the route d6 names; test cases are
  reviewed claims (d1).

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **Client-side runs reported to the server** | The server cannot check a client's report; a gate would rest on the word of the thing it gates. |
| **Runs under a server identity that reads everything** | Would widen reads beyond the caller's grants and leak, through pass/fail, content the caller cannot read (R3). |
| **Test runs as ordinary recalls** | Would label outcomes, move usage rank and fill the meter with machine traffic, skewing ADR-0054's measurement. |
| **Gate on runs against in-progress content** | A held item could pass a test and then be rejected, so the gate would certify content that is never published. |
| **Test cases as unreviewed configuration** | Whoever writes the cases decides what a release is held to; unreviewed, one author could make any change pass. |
| **The commit as the gate point (ADR-0030 d6)** | The operator decided a release may be cut while in progress (ADR-0085 d3); the publish is the act that changes what agents receive. |

## The operator's decisions of 2026-11-29 (the v0.9.0 build plan)

The v0.9.0 build plan left twenty decisions for the operator, who accepted every recommendation on
2026-11-29; [ADR-0085](ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)'s
section of that date lists where each is recorded. This record holds decisions 1 and 15, each
**decided by the operator, 2026-11-29**. Where a sentence above contradicts one, it stays as
written, marked, and the decision below governs. Nothing here is built.

- **Decision 1 — If the test, impact and gate work misses v0.9.0, publish enforces gates 1, 2 and 5
  and records gates 3 and 4 as `not_built` (a reading of d6; decided by the operator,
  2026-11-29).**
  - The release core (ADR-0085) may ship before test runs (d1 to d5, #419), the impact report
    (ADR-0087, #421) and the gate records (d6, d7, #420), which the milestone marks Stretch.
  - Until they are built, a publish enforces gate 1, the re-scan at the proposal, gate 2, review,
    which the manifest guarantees, and gate 5, the person's publish under ADR-0085 d4.
  - Gates 3 and 4 are written on the release record as `not_built`, with the server version, and
    the release page and the release read say so. No override is recorded for them, because none
    was given: `not_built` names a gate the server could not run, never one a person waived.
  - Once #419 to #421 are built, the release that builds them enforces d6 as written for every
    later proposal. A release published under this reading keeps its `not_built` record.
  - *Rejected:* holding every release until the gates land, which delays the whole release track
    for its Stretch items; skipping the gates silently, which contradicts d6's accepted text and
    leaves no record that a release was published without them.

- **Decision 15 — The build-time values: 90 days of full results, 200 cases per suite, 30 runs per
  hour per workspace, and the gate list in the review policy (d3, d6, Consequences; decided by the
  operator, 2026-11-29).**
  - **Retention.** A run's full result is kept for 90 days and then dropped. The journal's
    `workspace.test_run` keeps the run id, the digests and each case's outcome for good (d3).
  - **Caps.** At most 200 `test` cases per suite, a suite being the promoted cases of one release
    subtree; and at most 30 runs per hour per workspace, gate and advisory runs together. A run
    over either cap is refused by name before any case runs. All three values are unmeasured, and
    each gets a bottleneck row with the build. *(Amended 2026-12-01 by the operator, F1-2 at the
    end of this record: gate runs and advisory runs are counted apart, at most 30 of each per hour
    per workspace.)*
  - **The gate list** lives in the workspace's review policy object (ADR-0012 d3), as d6 says.
    `workspace.gates_set` follows the propose-and-ratify pattern of a ladder move (ADR-0009 d3):
    one person's reviewer key on the node proposes, another person's ratifies. *(Amended
    2026-12-01 by the operator, F1-1 at the end of this record: the proposer's person withdraws a
    pending proposal, and another person's reviewer key rejects it, on the gate list and the
    ladder alike.)*
  - *Rejected:* no caps, which leaves a run-cost denial of service open to any key that may start a
    run; keeping full results for good, which keeps every case's query text and hits beyond the
    release page's use for them.

## Readings lane A takes to build #420 under decision 1 (2026-11-30; decided by the operator, 2026-11-30)

The release write side (v0.9.0 lane A) builds d6's gate records while #419 and #421 are not built.
Each reading follows from decision 1, and the operator accepted them on 2026-11-30 (A7 below).

- **The gate records are stored, against the manifest digest.** Migration 0083 adds
  `release_gates`: a proposal records gates 1 and 2 as `passed`, a publish records gates 3 and 4 as
  `not_built` and gate 5 as `passed`, each row carrying the candidate's manifest digest and the
  server version, and the release reads serve them. A gate not recorded yet reads `pending`.
- **An override is refused while gates 3 and 4 are `not_built`.** The route of d6 is built and
  refuses by name: a key that may not ratify, `gate.override_not_ratifier`; `scan`, `review` and
  `publish`, `request.validation`, `details.field: gate`; `tests` and `impact`, the same with the
  message `not_built`, since decision 1 says no override is recorded for a gate the server could
  not run. Nothing is journalled.
- **Not built here: the gate list and `workspace.gates_set`, `GET /v2/review/gates` and the Gate
  overrides To do group.** No workspace stores a review policy object today (ADR-0012 d3's policy
  is the constant `{k: 1, required_roles: [reviewer]}`), so the list needs a stored policy first,
  and while gates 3 and 4 are `not_built` it could only switch off gate 1, and no gate ever blocks
  a candidate for the To do group to list. The recommendation is to build the three with #419 and
  #421.

- **A7 — The gate list, `workspace.gates_set`, `GET /v2/review/gates` and the Gate overrides To do
  group are built with #419 and #421; until then every override is refused (decided by the
  operator, 2026-11-30).** The readings above are accepted as written. The gate list in the review
  policy object (decision 15), its two-person act `workspace.gates_set`, the gates review list and
  the Gate overrides group wait for the test runs and the impact report, the two gates an override
  could act on. Until they are built, the override route refuses every request by name, as the
  second reading says. *Rejected:* building the list and the act now, when the only gate it could
  switch off is gate 1, the re-scan the default policy applies everywhere.

## Readings lane D takes to build #419 and #420 (2026-11-30), decided by the operator, 2026-11-30

The v0.9.0 lane D builds d1 to d7 with ADR-0087 (#419, #421) and the rest of #420, as decision 1
and A7 of 2026-11-30 say. Each reading below is where the text above is silent. Lane D marked them
for the operator on PR #552, and the operator accepted all of them on 2026-11-30 (D1 to D9, with
ADR-0087's readings): each is **decided by the operator, 2026-11-30**. A7's "until then every
override is refused" ended with this build: an override is recorded against a failing case or a
blocking finding.

- **D1** is the case body below; **D2** gate 4 at the publish; **D3** a breaking item blocking gate
  4 until a ratifier overrides it; **D6** the gate run, refused whole when its scope does not cover
  the subtree, and the empty gate list; **D7** the `test_runs` meter, which the usage reads, the
  ledger and the console do not show yet, a display tracked as an issue of its own; **D8** the
  90-day retention; **D9** the upgrade note: releases published before this build keep their
  `not_built` records (decision 1), and a publish after it needs the impact gate everywhere and
  the tests gate where a suite exists. D4 and D5 are ADR-0087's.

- **A case's body is a JSON object of its shape's fields** (d1's table): `recall` `{query, kinds?,
  expected, within, absent?}`, `within` 1 to 50 and at least one expected or absent key;
  `guardrail` `{tool, input, cwd?, expect}`, `expect` `allow`, `ask` or `deny`; `skill` `{skill,
  shadows?}`, `shadows` naming workspaces; `document` `{document}`, a `doc/` key. A body of any
  other shape is refused at submit, `request.validation` naming the field under `/body`.
- **What a run reads.** `against: release:<label>` names a published or withdrawn release of the
  node; `candidate:<id>` a release still `proposed` there, which an agent key never reads
  (ADR-0085 D3). Inside the release subtree the run reads the release's members; elsewhere it reads
  the tip, never another key's held item. A `tip` run reads as a `tip` key does, held items inside
  an in-progress subtree included, and is advisory. The suite is the promoted `test` cases among
  what the run reads, in the nodes the key reads.
- **A gate run is any key's candidate run whose read scope covers the subtree**, a CI service
  key's included (d7). One whose scope does not is refused whole, `gate.run_scope_insufficient`,
  rather than run as advisory. The run records gate 3 for the candidate's digest, `passed` when
  every case passes, else `failed` listing the failing claim keys. A later gate run replaces the
  record and keeps the overrides already given. "None regresses against the latest release" adds
  nothing to "every case passes", so no regression set is computed.
- **Gate 4 at the publish.** When no report computed under a ratifier's key is recorded for the
  digest, the publish computes one under the publisher's key, itself a ratifier's, and records it
  in the same act when nothing blocks; anything blocking refuses the publish, `gates`, and a
  ratifier reads the report and overrides each finding first. A breaking item in ADR-0085 d10's
  sense blocks as ADR-0087 d7 says, although the proposal confirmed it (A1 of 2026-11-30): the
  proposer confirms it, a ratifier acknowledges it.
- **The gate list** is the newest ratified proposal of the node, in a table of its own (migration
  0084), with d6's default until one is ratified. An empty list is admitted: review and publish
  alone. A gate the list leaves out, and gate 3 on a candidate with no suite, is recorded `off`
  with its reason; gate 1 off skips the re-scan at the proposal. The workspace read serves the list
  in the review policy object as `gates` and `gates_default`.
- **Gate outcomes** add `failed`, `overridden` (every failing item waived) and `off` to `passed`
  and `not_built`; a record keeps ids and digests only in `detail`. An override names one open
  item; any other is `request.validation` naming `case` or `finding`. The reason is at most 1,024
  bytes, as the route's contract says.
- **The meter and the retention.** A run counts once on its account's `test_runs` meter,
  `account_activity.test_runs`, in the run's own commit, for a key with a user root, as recalls are
  counted; the usage reads, the ledger and the console do not show it yet. A run's row is dropped
  by the next run's commit in its tenant once 90 days old, and no read serves one older.
- **The caps** are counted per workspace for runs and per suite for cases, as decision 15 says,
  each refused before any case runs; the doctor counts this process's refusals.
- **A guardrail case** decides over the guardrail set served at its workspace with each rule's
  signed `effect` (d4); the plugin's built-in cache rule is checked against no server path. A
  skill case's `shadows` names the last segment of each place the offered skill shadows. A
  document's `doc/` links are its markdown link targets under `doc/`, resolved among the run's
  documents.

## Readings of the review fix round, 2026-12-01 (lane F1), decided by the operator, 2026-12-01

Each reading below is where d2, d3 and d6 left the reviewed behaviour open. Each was built on PR
#558 and marked for the operator, who accepted every one on 2026-12-01 (F1-3, findings gates-2,
gates-4 and gates-1): each is **decided by the operator, 2026-12-01**.

- **A run's result is the running key's (d3, R3).** A run's full result, the claim keys each
  case served and the decisions, was computed under the running key's reads. `GET
  .../test-runs/{run}` serves it whole to that key alone; a person's reviewer key that may ratify
  the run's release reads each case's ids and outcome with `detail` null; any other key, an
  agent's included, is `access.not_found`. *Rejected:* serving the full result to every reader of
  the node, which hands an agent the claim keys of ancestors, sources and held rows its binding or
  a denial withholds.
- **A release-bound agent key runs no `tip` outside an in-progress audience (d2; ADR-0085 d7).**
  d2 lets `against` override the binding, but ADR-0085 d7 binds an agent key to `tip` only inside
  or above an in-progress root. A `latest` or pinned agent key's `against: tip` elsewhere is
  `request.validation`, `details.field: against`. Service keys keep `tip`, since a CI key already
  reads candidates (d7). *Rejected:* downgrading the run to the key's own binding, which records a
  run as `tip` that did not read the tip.
- **A recompute never lowers a recorded gate (d6; ADR-0087 d7; D3 of 2026-11-30).** A gate 3 or
  gate 4 record computed under another read scope for the same manifest digest keeps every item
  still open on the recorded one, until a ratifier overrides it; under the same scope the new
  record replaces the old, overrides kept for the items still listed. *Rejected:* last writer
  wins, which lets a ratifier with narrower reads wipe a blocking finding no one acknowledged.

**The two questions, decided by the operator, 2026-12-01 (F1-1, F1-2).** Lane F1 asked them on
PR #558; the operator answered both the same day, and both are built with this section.

- **F1-1 — A pending gate-list proposal or ladder move is withdrawn by its proposer's person and
  rejected by another person (d6, decision 15; ADR-0009 d3; finding gates-6).** One unratified
  proposal held every later one on its node (`proposal.pending`), with no act to end it but the
  ratification nobody wanted. Two acts now end a pending proposal, on the gate list and on the
  ladder alike:
  - **Withdraw**, `POST /v2/workspaces/{w}/gates/{proposal}/withdraw` and
    `POST /v2/workspaces/{w}/transitions/{transition_id}/withdraw`: by the proposing key, or by any
    key that counts as the proposer's person. A proposal whose key counts as no person, an agent's
    ladder move (ADR-0095 d5), is withdrawn by its own key alone. Any other key is
    `access.author_only`. Journalled `workspace.gates_withdrawn` or `workspace.transition_withdrawn`.
  - **Reject**, `POST .../gates/{proposal}/reject` and `POST .../transitions/{transition_id}/reject`:
    by a person's reviewer key on the node (used_by person, reviewer effective access) that counts
    as a person other than the proposer's, and, where the proposing key counts as no person, other
    than the person of the admin who issued it, as ratification reads it (ADR-0097 d17). The
    proposer's own key or person is `review.ratifier_is_proposer`, under `sole_admin` too, since
    that person withdraws instead; an admin, agent or service key is `access.verb_ceiling`.
    Journalled `workspace.gates_rejected` or `workspace.transition_rejected`.
  - Each act reads the chain head first, then the proposal, so an act committed in between fails
    the commit and the retry reads it (ADR-0097 d2). A gate-list proposal no longer pending is
    `access.not_found`, as for ratify; a ladder move no longer pending is
    `workspace.transition_refused`, reason `stale`, as for ratify. The proposal keeps its row with
    `state` `withdrawn` or `rejected` and the key that ended it; the list in force and the node's
    status are unchanged, and the next proposal on the node is admitted. The CLI's `oml workspaces
    gates withdraw|reject` and `oml workspaces status withdraw|reject`, and both SDKs, send them.
  - *Rejected:* a new proposal superseding a pending one, which lets any reviewer erase another
    person's proposal without a journalled reason of its own; an expiry, which ends a proposal on
    a timer no person chose.
- **F1-2 — Gate runs are counted apart from advisory runs (decision 15; finding gates-10).** The
  30-an-hour cap was one count per workspace, so any reader key, an agent's included, could use
  the hour up with advisory `tip` runs and leave CI's gate run refused `limit.rate` until the hour
  passed. Gate runs (`against: candidate:<id>`, d5) and advisory runs now each have their own 30
  per hour per workspace, so advisory runs never refuse a gate run. Each count is read again after
  the chain head (finding gates-10, built on PR #558). `limit.rate` names the pool refused in
  `details.runs`, `gate` or `advisory`. *Rejected:* a per-key share of the advisory pool, which a
  holder of several keys multiplies and which needs a key count per workspace the cap does not
  otherwise read.

## The operator's decisions of 2026-12-01 after the re-review (fix round 2)

The re-review of fix round 1 found that F1-2's gate pool still counted every candidate run, so a
reader person could use up the gate hour (finding server-new-1), and lane M (PR #560) left three
readings to the operator. The operator decided them on 2026-12-01; each is **decided by the
operator, 2026-12-01**.

- **R2 — Only a service key's and a ratifier's candidate runs are gate runs (amends d5, F1-2 and
  decision 15; finding server-new-1).** A run `against: candidate:<id>` counts in the gate pool,
  and records gate 3 for the candidate's digest, only when its key is used by a service, or is a
  person's reviewer key that may ratify that candidate (d6: reviewer effective access on the node,
  neither the proposer's key nor a key of the proposer's person). Every other key's candidate run
  is advisory: it reads the candidate as before, records `gate: false` and no gate 3, and counts in
  the advisory pool. The classification is read again after the chain head, so a grant revoked
  meanwhile leaves the run advisory. A gate run still needs the read of the whole subtree
  (`gate.run_scope_insufficient`); an advisory candidate run reads what its key reads. *Rejected:*
  a per-key share of the gate pool, which a holder of several keys multiplies.
- **R3 — The merge lane's three readings are accepted (F1-1; PR #560).**
  - No doctor line names a pending gate-list proposal or ladder move however old: either act now
    ends it, and the review list shows it.
  - An agent's ladder move, whose key counts as no person (ADR-0095 d5), is withdrawn by that key
    alone.
  - Migration 0089's `ended_by_key_id` columns carry no foreign key to `api_keys`. A key row is
    never deleted (a revocation keeps it), the journal event that ended the proposal names the key,
    and the row is derived from that event (ADR-0090 d18), so the column adds no check a foreign
    key would make. `gate_lists.proposer_key_id` carries none either.

## Note of 2026-12-03: the test_runs meter on the usage reads, the ledger and the console (#554; taken autonomously overnight, for operator confirmation)

Taken autonomously overnight on 2026-12-03, for operator confirmation (the operator's "Do things
as autonomously as possible over this night"). The meter decision above left the usage reads, the
ledger and the console without the `test_runs` meter; #554 shows it. Where this record and
[ADR-0071](ADR-0071-every-account-is-metered-by-counters-the-write-updates-in-its-own-transaction-and-named-quota-profiles-set-its-limits.md)
are silent, the readings follow the `recalls` meter, the other flow with no limit:

- **The eighth meter.** `test_runs` is a flow counted in the UTC month, listed last, after
  `workspaces`. It has no quota and no limit, since the runs are already capped per workspace and
  per suite (decision 15); its `limit`, `percent` are null and its state is `ok`.
- **The usage reads** (the person's and the admin's account list) answer it among the meters, as
  the month's sum of `account_activity.test_runs`. The drift report leaves it out, as it leaves
  `recalls` out: no other row counts it for the 62 days `account_activity` keeps.
- **The ledger.** Migration 0097 adds `usage_daily.test_runs`. The day's rollup copies the day's
  `account_activity.test_runs`, and the CSV gains a last column, `test_runs`. The migration fills
  the column, per tenant under its row security, for the ledger rows already appended whose day
  `account_activity` still holds. This is the one write to an appended ledger row, made once by
  the migration: those rows recorded no count because the column did not exist. Older rows read 0.
- **The console.** The usage card of the Start and Keys pages shows the month's test runs as a
  count with no limit, last, from the `usage` that whoami's `person` and the users listing serve,
  which gain `test_runs`. The console draws no ledger: the ledger routes take an admin key, not a
  session (ADR-0070 d2).
