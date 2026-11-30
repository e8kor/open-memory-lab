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

## Publish it

```sh
oml workspaces release publish payments <candidate-id> --label 1.2.0
```

The label is `MAJOR.MINOR.PATCH` and rises above the workspace's latest published label. A
candidate that drops a skill, drops or weakens a guardrail, or removes a document since the latest
published release lists those items as `breaking`, and its label must raise the major number. A
refused publish (`label_invalid`, `label_taken`, `label_not_major`) leaves the candidate proposed
and the label unused. The publish records the release's gates: the scan and review gates are
enforced, and the tests and impact gates read `not_built` until those features ship
([ADR-0086](../adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md)).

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
cut, by a demotion, an erasure or an admin's retire fix; `oml doctor` counts such releases as
`release.degraded`.
