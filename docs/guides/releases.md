---
status: Stable
verified: 2026-12-03
answers: "how two persons cut and publish a workspace release, what refuses a cut or a publish, how a withdrawal returns readers to the previous release, how a key is bound to a release, and what the doctor reports about releases"
---

# Cut and publish a release

A release is a fixed list of a workspace's approved versions, its manifest. One person cuts it as a
candidate, and a second person publishes it under a semantic-version label. Publishing is how an
approval reaches the agents that read a workspace's published release rather than its newest
approved versions ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)).
A key reads a release through its binding, `latest` or a pin; [releases and
bindings](../concepts/releases-and-bindings.md) explains what each binding reads, and
[bind a key](#bind-a-key-to-a-release) below has the commands.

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
subtree is refused `gate.run_scope_insufficient`. Only a run against a candidate by a service key or
a person who may publish it is a gate run; every other run, against the tip, a published release or
a candidate, is advisory and records no gate. A workspace runs at most 30 gate runs and 30 advisory
runs an hour, counted apart so advisory runs never use up the gate's, and a suite holds at most
200 cases ([ADR-0086](../adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md)
decision 15, F1-2, R2).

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

A key of the proposer's person withdraws a pending proposal with `oml workspaces gates withdraw`,
and another person's reviewer key rejects it with `oml workspaces gates reject`; either ends it
without a ratification.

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
cut and published, as with any change. A claim whose tip is not approved is skipped and named with
its reason. The writes commit together, so one refusal writes none of them.

## Bind a key to a release

A key reads through its binding ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)
d5 to d7). A new agent or service key outside a user root defaults to `latest`; a person's key, a
key in a user root and every key issued before v0.9.0 read at `tip`.

```sh
oml keys issue-agent payments-prod --principal agents/payments-prod --workspace payments --binding latest
oml keys bind payments-prod pin --pin <workspace-id>=1.1.0
```

The key's issuer or its own person widens a binding, an admin only narrows one, with a reason, and
a key never changes its own; each change is journalled `key.binding_set`. A pin names a published
label and is never set to a withdrawn one; a key already pinned to a release that is later
withdrawn keeps reading it, each item marked `withdrawn: true`, and `oml doctor` names it as
`binding.pin_withdrawn`.

A `latest` key whose read reaches a `protected` or `frozen` workspace of its own scope with
approved content and no published release is refused `release.none_published`; a public or
federated one with no release is left out and named `none_published` in `search.sources.skipped`.
The tip is served there in three cases. The guardrail set and a key used by a person who is an
admin person or reviews the workspace are served it with each item marked
`binding_fallback: "tip"`. An agent key an admin or such a reviewer issued at `tip` reads it as any
`tip` key does: its items are not marked, and the key itself is marked `reviewer_tip` and named by
`oml doctor`. [Upgrades](../operations/upgrades.md#migration-0081-key-bindings) has each case
and its doctor line.
