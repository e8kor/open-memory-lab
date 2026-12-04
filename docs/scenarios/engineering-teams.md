---
status: Beta
verified: 2026-11-14
answers: "how an engineering team and its agent crew build in a shared development workspace, author skills and guardrails as reviewed claims, test and gate a release, bind production agents to it, and fix and roll back production; which steps are built and which are designed"
---

# Engineering teams

The payments team, alice and bob, runs a crew of coding agents. They build the crew's working knowledge in one shared workspace, `payments.dev`: runbook memories, standing rules, skills and tests. Production agents read only what the team has reviewed and published.

The controls sit at two points. During development, nothing waits: the crew and the engineers read each other's held work at once, marked unreviewed. Toward production, a key outside each item's lineage approves it, never a key of the author's person: a reviewer crew may approve knowledge, and a person approves every instruction. Once releases are built, a second person publishes each release. The [workspace lifecycle](../architecture/lifecycle.md) draws the stages; [producers and reviewers](../concepts/producers-and-reviewers.md) says which approvals count, and its Euler views draw what each key sees.

## 1. Set up the shared workspace

An admin does this once. Built.

```sh
oml workspaces create universe payments       # the team's root, universe.payments
oml workspaces create payments dev            # universe.payments.dev, written payments.dev below
oml crews create payments-crew
oml keys issue alice-dev --role contributor --used-by person --principal people/alice --grant dev:submitter --grant dev:reader
oml keys issue alice-dev-review --role reviewer --used-by person --principal people/alice \
  --grant dev:reviewer --grant dev:reader
oml keys issue-agent pay-agent-1 --principal crew/payments/agent-1 --workspace dev \
  --crew payments-crew --out keys/pay-agent-1
```

bob gets the same pair. Each agent gets its own key and principal, so review can tell them apart. Team keys are tenant keys, separate from each person's own root ([individual users](individual.md#7-keep-personal-knowledge-apart-from-team-work)).

Designed: in the console, the admin links `alice-dev` and `alice-dev-review` to alice's sign-in, and the console offers them for acts in `payments.dev` ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md) d16). Today the console acts in a person's own root only, and team review runs from the CLI.

## 2. Develop in progress

alice makes the workspace's drafts visible to everyone working here, with the review key
`alice-dev-review`. Built.

```sh
OML_API_KEY=$(cat keys/alice-dev-review) oml workspaces mode dev in_progress
```

- Every key with reader access inside `payments.dev` now recalls the others' held memories, marked `unreviewed`. A version the scan held stays with its author.
- A key with `--profile curator` rejects, proposes retirements and flags contradictions there, and never approves.
- Designed ([ADR-0080](../adr/ADR-0080-a-skill-is-a-reviewed-claim-the-mcp-server-lists-as-a-prompt-and-serves-as-a-resource-loaded-live-and-never-copied.md) d10, d16): held skills, guardrails and steering are served there too, marked, and keys at an ancestor such as `payments` join the audience; such a key is also offered the subtree's skills and guardrails below it, the nearer one winning a name clash. A held guardrail only asks before a tool call and never denies, so an unreviewed rule cannot stop an agent.

## 3. Author skills and guardrails as claims

Instructions are claims: written, held, reviewed and versioned like every memory.

**Guardrails and steering. Built.**

```sh
oml write --kind guardrail --severity never \
  --rule '{"rule":"oml-gr/1","tool":"shell","command":["git","push","*"],"effect":"deny"}' \
  --workspace dev "Never push from an agent session."
oml write --kind steering --workspace dev "Run cargo test -p <crate> before every commit."
```

The plugin loads promoted guardrails at session start and checks each rule before a matching tool call ([give agents rules](../use/guardrails.md)). A change is `oml write --replaces <id> --expected-version <n>`, held until reviewed; until then every session keeps the approved version. The rule shape is in [ADR-0037](../adr/ADR-0037-a-guardrail-is-a-reviewed-rule-loaded-at-session-start-and-checked-at-the-tool-call.md).

**Skills. Designed** (ADR-0080). An agent stores a skill with `oml_write` and `kind: "skill"`: a name, a one-line description and a markdown body of at most 32 KiB. The MCP server offers each promoted skill as a prompt and a resource, loaded live, never copied to disk. The author key is offered its own held skill at once, marked unreviewed; a held edit of an approved skill appears beside it as `<name>-unreviewed`. The plugin asks before writing a file under `.claude/skills/`, since a file reaches one machine.

**Who approves.** One verdict by any `reviewer` key outside the version's lineage approves knowledge and vocabulary, a reviewer crew's agent key included. Steering and guardrails count only a person's verdict, since an agent follows them rather than weighing them: any other key's approval is refused `review.person_required`, and the promotion's recorded policy names the class (ADR-0080 d16). The skill kind follows the same rule once it is built.

**Builder. Designed** ([ADR-0082](../adr/ADR-0082-a-person-builds-and-edits-a-workspaces-skills-guardrails-and-documents-in-the-console-each-edit-a-held-version-under-the-persons-own-keys.md)). The workspace page in the console edits skills, guardrails and documents in forms; each save is a held version under the person's own key, and Preview writes nothing.

**Finding the right skill. Built** ([ADR-0092](../adr/ADR-0092-search-filters-by-every-claim-kind-and-ranks-skills-and-guardrails-as-data-and-a-read-without-a-query-is-the-catalog-of-what-a-key-reads.md)). An agent on `payments.dev` asks
recall "which skill fits a failing migration" and gets skills and guardrails ranked beside
runbook memories, each marked by kind: a skill hit names the skill, its prompt and its resource,
and a guardrail hit shows the rule in force. Only skills offered at its workspace and guardrails
that apply there are hits. `oml_read` without a query lists the workspace's contents by kind with
counts, held drafts marked unreviewed and held instructions marked as needing a person.

## 4. Review

Built. bob reviews what alice and the agents wrote, never bob's own work.

```sh
OML_API_KEY=$(cat keys/bob-dev-review) oml review list --workspace dev
OML_API_KEY=$(cat keys/bob-dev-review) oml review list --workspace dev --author-key pay-agent-1 --ids-only \
  | OML_API_KEY=$(cat keys/bob-dev-review) oml review approve --ids -
```

A bulk act still records one verdict per item. A reviewer crew can judge knowledge over HTTP ([reviewer crews](../api/reviewer-crews.md)).

Designed ([ADR-0083](../adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md)): one To do page lists what waits on a person, in a shared workspace through tenant keys linked to the sign-in (ADR-0083 d11, ADR-0085 d16), and the Memories page becomes one cockpit with Approved and Submitted views, where a held row never appears as approved.

## 5. Test and verify

**Built in v0.9.0** ([ADR-0086](../adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md), [ADR-0087](../adr/ADR-0087-an-impact-report-shows-under-the-callers-own-reads-what-a-candidate-release-changes-for-the-workspaces-that-receive-it.md)).

- A test case is a claim of kind `test`, claim key `test/<name>`, reviewed like any claim. Four shapes: a recall expectation, a guardrail decision on a tool call, a skill check, a document check. Its body is the shape's JSON object, checked when it is written.
- `oml workspaces test dev` runs every approved case of the subtree on the server under the caller's key, against the tip, a published release or a candidate. A run makes no recall event and moves no rank.
- A run against a candidate by a CI service key, or by a person who may publish it, is a gate run; every other run is advisory. A workspace runs 30 gate runs and 30 advisory runs an hour, counted apart.
- A guardrail case reads the rule's signed effect, not its in-progress softening, so a suite tests what production will do.
- `oml workspaces impact dev --candidate <id>` shows, under the caller's own reads, what the candidate changes for every workspace that receives it: near-copies, skill names newly shadowed, guardrail decisions that change, breaking items, and a per-scope diff of skills, guardrails and steering.

Also built: `oml sync --pr <n>` writes a draft pull request's records into `<workspace>-pr-<n>` for review beside the code ([sync](../use/sync.md)), and the [recall eval](../operations/recall-eval.md) measures search on its own corpus.

## 6. Cut and publish a release

**Built in v0.9.0** ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)). The workspace can stay in progress.

```sh
OML_API_KEY=$(cat keys/alice-dev-review) oml workspaces release propose dev
OML_API_KEY=$(cat keys/bob-dev-review)   oml workspaces test dev --against candidate:<id>
OML_API_KEY=$(cat keys/bob-dev-review)   oml workspaces impact dev --candidate <id>
OML_API_KEY=$(cat keys/bob-dev-review)   oml workspaces release publish dev <id> --label 1.4.0
```

- The candidate is a fixed list of promoted versions, named by an id; no held, rejected or simulation row is in it. Its label is bound when bob publishes it, and bob is never the person who cut it.
- Gates run in order: scan and review at the cut, then tests and impact, then publish. Only a person who may publish overrides a failing test case or a blocking impact finding, one at a time, with a reason (`oml workspaces release override`).
- Release notes are generated on read against the previous release, and each publish keeps them as the document `doc/releases/<label>`: a removed skill or a weaker guardrail is flagged breaking and needs a new major label.
- `oml workspaces release consumers dev` counts the keys the release reaches, by binding, before bob publishes.
- The console's workspace page has the same acts on its Releases view, and To do lists the candidate for bob to ratify.

The ladder is separate: one key proposes `protected` and another ratifies it; moving there needs zero held items, and a `frozen` workspace takes no new writes.

```sh
OML_API_KEY=$(cat keys/alice-dev-review) oml workspaces status propose dev --to protected
OML_API_KEY=$(cat keys/bob-dev-review)   oml workspaces status ratify dev <transition-id>
```

## 7. Bind production agents

**Built in v0.9.0** (ADR-0085 d6, d7). Every key has a binding.

| Binding | Reads | Default for |
|---|---|---|
| `tip` | the promoted tip, plus held work in an in-progress subtree, marked | a key used by a person; any key scoped in a user root; every key issued before v0.9.0 |
| `latest` | the newest published release; never another key's held item | every other agent or service key |
| a pin | one release by label, such as `payments.dev@1.3.0` | none; set on purpose |

An agent key outside a user root defaults to `latest`. An admin may issue it at `tip` instead when its scope node lies inside an in-progress root or at an ancestor of one, as the development agents of `payments.dev` are; an admin, or a person who reviews the workspace, may also issue one at `tip` on a workspace with no release yet, marked `reviewer_tip` and named by `oml doctor`.

```sh
oml keys issue-agent payments-prod --principal agents/payments-prod --workspace payments --binding latest --reason "production agent"
oml keys bind payments-prod pin --pin <payments-workspace-id>=1.3.0
```

A production agent bound to `latest` reads 1.4.0 from its next request and loads its guardrails and skills at its next session start. Its own held writes are still served to it. In a protected workspace with approved content and no published release, its read is refused `release.none_published`. Only the key's issuer or its own person widens a binding; an admin only narrows one.

## 8. Fix and roll back production

**Withdraw a release. Built in v0.9.0** (ADR-0085 d9). bob runs `oml workspaces release withdraw dev 1.4.0 --reason "…"`. `latest` keys read 1.3.0 on their next request. One person suffices; if 1.3.0 lacks a guardrail 1.4.0 has, the withdrawal still takes effect and raises an alert until another person acknowledges it with `oml workspaces release acknowledge`.

**Fix forward. Built in v0.9.0** (ADR-0085 d11). `oml workspaces restore dev --to 1.3.0` writes held supersessions back to 1.3.0's text and retirements of keys 1.3.0 did not have, all or nothing, reviewed and cut as 1.4.1.

**Admin fix at once. Built** ([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)). At 03:00, with nobody on the team answering, the tenant's admin demotes the bad skill version:

```sh
oml admin fix demote <artifact_id> --reason "refund-flow step 3 refunds twice"
```

- `tip` keys get the previous promoted version at once. Every release that lists the bad version serves the previous one as a marked overlay, `approver.act: "admin_fix"`, and reads `degraded`.
- No one can cut 1.4.1 over an unconfirmed fix.
- In the morning bob sees the fix with `oml review fixes`, reads the reason, and confirms it with `oml review fixes --confirm <fix_id>` or reverts it with `--revert`. The admin is never named to the reviewer. Outside the admin's own root only another person confirms, never the admin's own.

Admin fixes are demote, edit, retire and erasure, and since v0.9.0 `release-withdraw`, `release-repoint` and `import-rollback` on the CLI and the API; the console's Fix form does not offer the last three yet. Each takes an admin key used by a person and a reason, is marked to every reader, and is journalled. An admin key never reaches an agent surface.

## What the team pays

- Each item needs a reviewer outside its lineage before production agents act on it, a person for every instruction; in development, nothing waits.
- Under `latest`, an approved memory reaches production agents only with the next release. Agents that should see approvals at once stay on `tip` and skip the staging step.
- A production fix that cannot wait is one admin's act, marked until a second person confirms.

Moving `payments.dev`'s release to a separate production server is on [import and export](import-export.md).
