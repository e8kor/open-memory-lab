---
status: Stable
verified: 2026-11-29
answers: "how two persons cut and publish a workspace release, what refuses a cut or a publish, how a withdrawal returns readers to the previous release, and what the doctor reports about releases"
---

# Cut and publish a release

A release is a fixed list of a workspace's approved versions, its manifest. One person cuts it as a
candidate, and a second person publishes it under a semantic-version label. Publishing is how an
approval reaches the agents that read a workspace's published release rather than its newest
approved versions ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)).
Reading through the `latest` and pinned bindings arrives with key bindings; this page covers the
cut, the publish and the withdrawal.

## Who acts

Each act takes a person's key (`used_by: person`) with `reviewer` on the workspace, and the key
counts as a person. An admin key, an agent key and a service key cut, publish and withdraw
nothing, and are answered `access.verb_ceiling`. The person who publishes a candidate is never
the person who cut it.

## Cut a candidate

```sh
oml workspaces release propose payments
```

The answer names the candidate by its id. Its manifest is the approved tip of every claim in the
workspace and its children, retirements left out, fixed at this moment; a later approval is in
the next cut. The cut is refused `workspace.release_refused`, journalling nothing, when:

| `details.reason` | Why |
|---|---|
| `user_root` | The workspace is a person's own root or lies under one. |
| `crosses_in_progress` | A child workspace is in progress under another in-progress root. |
| `unconfirmed_fix` | A member is a version an admin fix serves that no person has confirmed. |
| `same_user_only` | A member's only approval came from its author's own person. |
| `scan` | A member draws a veto or a hold when the current scan rules check it again. |

`details.members` names the members each refusal is for.

## See who it reaches and what it says

```sh
oml workspaces release consumers payments
```

Before publishing, the ratifier reads how many keys the release reaches, counted by binding:
`tip`, `latest` and pinned. Keys that read the workspace only because it, or an ancestor, is
public are counted apart, as `via_public`, since a publish there reaches every reading key of the
tenant. An admin key is also shown each key's name.

`oml workspaces release show payments <id or label>` answers the release's notes, generated on
read against the newest release published before it. They list, by kind, every claim key added,
changed, retired or dropped, flag the breaking ones (a skill or guardrail gone, a guardrail at a
lower severity, a document key removed), and carry a line diff per key against that baseline:
the change set. The notes never name a reviewer, only the reviewer's kind and `same_user`.

## Publish it

```sh
oml workspaces release publish payments <candidate-id> --label 1.2.0
```

The label is `MAJOR.MINOR.PATCH` and rises above the workspace's latest published label. A
candidate that drops a skill, drops or weakens a guardrail, or removes a document since the latest
published release lists those items as `breaking`, and its label must raise the major number. A
refused publish (`label_invalid`, `label_taken`, `label_not_major`) leaves the candidate proposed
and the label unused. A publish also needs the release's gates cleared for the candidate, as the
next section says.

## Pass the gates

A release passes ordered gates, each recorded against the candidate's manifest digest
([ADR-0086](../adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md) d6). The cut runs gate 1, a re-scan of every member under the server's current
rules, and gate 2, review, which the manifest guarantees. Gates 3 and 4 run on the candidate
before the publish:

```sh
oml workspaces test payments --against candidate:<candidate-id>
oml workspaces impact payments --candidate <candidate-id>
```

The test run evaluates every approved `test` case of the subtree on the server, under the calling
key's own reads, and records the tests gate: `passed`, or `failed` naming each failing case. A
CI service key runs it the same way. A run under a key that cannot read every workspace of the
subtree is refused `gate.run_scope_insufficient`; a run against the tip or a published release is
advisory and records no gate. A workspace runs at most 30 suites an hour, and a suite holds at
most 200 cases.

The impact report shows, over the workspaces the calling key reads, what the candidate changes for
the workspaces that receive it: skills, guardrails and steering added, changed or retired; skill
names newly shadowed; guardrail cases whose decision changes; breaking items; and near-copies in
other workspaces ([ADR-0087](../adr/ADR-0087-an-impact-report-shows-under-the-callers-own-reads-what-a-candidate-release-changes-for-the-workspaces-that-receive-it.md)). A report by a person who may publish the candidate records the
impact gate, `failed` while a shadowed name, a changed guardrail decision or a breaking item is
not acknowledged. A publish with no report recorded computes one under the publisher's key.

A person who may publish the candidate, never the one who cut it, overrides one failing case or
one blocking finding at a time, with a reason stored in clear:

```sh
oml workspaces release override payments <candidate-id> --gate tests --case test/refund-steps --reason "fixed in the next cut"
oml workspaces release override payments <candidate-id> --gate impact --finding <finding-id> --reason "the team keeps its own deploy"
```

The publish is refused `gates` until each gate the workspace applies is passed or overridden in
full. A workspace applies the scan, tests (where a suite exists) and impact gates by default; one
person proposes another list and a second person ratifies it:

```sh
oml workspaces gates propose payments --gate scan --gate impact
oml workspaces gates ratify payments <proposal-id>
```

`GET /v2/review/gates` lists the gates waiting on candidates a person's key would publish, and
the gate lists it would ratify. A release published before the gates were built keeps its tests
and impact records as `not_built`.

## Withdraw it

```sh
oml workspaces release withdraw payments 1.2.0 --reason "a guardrail blocks every deploy"
```

One person withdraws a published release, and its readers return to the previous one. The release
keeps its label and stays listed. When the previous release lacks a guardrail or a skill this one
held, or holds a guardrail at a lower severity, the withdrawal is marked `loosens_guardrail`, and
`oml doctor` reports `release.withdrawal_unacknowledged` until another person acknowledges it:

```sh
oml workspaces release acknowledge payments 1.2.0
```

## Read releases

`oml workspaces release list payments` lists the workspace's releases, and `oml workspaces
release show payments 1.2.0` shows one with its manifest, by id or label. An agent key is shown
published and withdrawn releases only. `degraded` names the members that dropped out since the
cut, by a demotion, an erasure or an admin's retire or edit fix; `oml doctor` counts such releases as
`release.degraded`.

## When an admin rolls a release back

Publishing stays with persons, and an admin key neither cuts nor publishes. When a published
release serves something that must stop now, an admin takes a fix instead
([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)):

```sh
oml admin fix release-withdraw <release-id> --reason "ticket 77: 1.2.0 blocks every deploy"
oml admin fix release-repoint <release-id> --reason "ticket 78: serve 1.1.0 until a fix is cut"
```

- `release-withdraw` withdraws a published release at once, as a person's withdrawal does.
- `release-repoint` names an earlier published release, and the workspace's `latest` serves it at
  once. `oml workspaces release show` marks it `latest by admin fix`, and `oml doctor` counts it as
  `release.repointed`, until a person's next publish there ends the re-point and settles the fix
  `superseded`.

Either fix waits in `oml review fixes` for a person other than the admin's own to confirm or
revert it. Confirming a withdrawal that loosened a guardrail also acknowledges it. A revert ends a
re-point, or publishes a withdrawn release again, and is refused `admin.fix_superseded` once the
workspace's `latest` has moved on.

`oml admin releases --reason <why>` lists every release of the tenant, candidates included, and
`oml admin releases <release-id> --reason <why>` shows one. Each read is journalled with its
reason and needs no investigation, since a release holds manifests and digests, never claim text.

## Restore an earlier release

```sh
oml workspaces restore payments --to 1.1.0
```

`restore --to` writes, as the calling person's own held writes, a supersession back to that
release's text for every claim that has moved since, and a retirement of every claim key the
release did not have. Nothing served changes until each write is reviewed and the next release is
cut and published, as with any change. A claim whose tip is not approved is skipped and named.
