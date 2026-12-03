---
status: Beta
verified: 2026-12-03
answers: "how a workspace moves from development to production, where loose rules turn strict, which key binding reads which stage, where an admin fix enters, how held work is shared vertically and promoted work horizontally, and which parts are built today"
---

# Workspace lifecycle

Two views extend the [four architecture views](views.md) from one memory to one workspace's life. They follow one principle: **frictionless in development, controlled toward production.** Development rules are loose, so a team sees its own work at once. Production rules are strict, so the author's own person never decides what agents receive.

Since v0.9.0 releases, bindings, tests and gates, the impact report and the import completions are built. The figures were drawn before v0.9.0: each draws an element built then solid and an unbuilt one dashed, tagged `designed`, and each caption says what is built now. The records are accepted: [ADR-0080](../adr/ADR-0080-a-skill-is-a-reviewed-claim-the-mcp-server-lists-as-a-prompt-and-serves-as-a-resource-loaded-live-and-never-copied.md) to [ADR-0083](../adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md) for skills, documents, the builder and the cockpit, [ADR-0084](../adr/ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md) to [ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md) for releases, tests, impact, export and import and admin fixes; the [design records](../reference/design-records.md) list them.

## Lifecycle: development to release

<figure markdown="span">
  [![Lifecycle view: a development workspace in progress, tests and an impact report (designed), review per item, then across the boundary a protected or frozen workspace and a release cut by one person and published by another (designed). tip keys read the promoted tip and held work in progress; latest and pinned keys read releases (designed). An admin fix overlays releases at once and is confirmed afterwards (designed).](img/lifecycle-light.svg#only-light)](img/lifecycle.svg)
  [![Lifecycle view: a development workspace in progress, tests and an impact report (designed), review per item, then across the boundary a protected or frozen workspace and a release cut by one person and published by another (designed). tip keys read the promoted tip and held work in progress; latest and pinned keys read releases (designed). An admin fix overlays releases at once and is confirmed afterwards (designed).](img/lifecycle-dark.svg#only-dark)](img/lifecycle.svg)
  <figcaption>Built: development and in-progress workspaces, per-item review with own-root approval marked <code>same_user</code>, the protected and frozen rungs, each moved by two keys, and withdrawal by an author (ADR-0083 d13). Built since v0.8.4: admin fixes and their confirmation or revert, the fix marked on every surface (ADR-0089). Built since v0.9.0, though the figure tags them designed: tests and the impact report (ADR-0086, ADR-0087), releases and the <code>latest</code> and pinned bindings (ADR-0085), and a fix's overlay on a release (ADR-0089 d5).</figcaption>
</figure>

| Scope | Rule | Built |
|---|---|---|
| A `development` workspace, an in-progress subtree | A team reads its held work, marked unreviewed. In a person's own root, that person's review key approves their agents' work, marked `same_user`; the root is capped at `development` and never comes under production rules (ADR-0085 d17). An admin fix there is confirmed by the admin's own person, marked `same_user`, only inside that person's own root; in a shared workspace another person confirms it (ADR-0089, amendment of 2026-11-18). | In-progress sharing inside the subtree and own-root approval: yes. Fixes and their confirmation: yes (ADR-0089 d8). |
| A shared `protected` or `frozen` workspace, a published release, every read of a `latest` or pinned key | A key outside the item's lineage approves, never a key of the author's person; a reviewer crew may approve knowledge, and a person approves instructions. Another person publishes and confirms. Nothing unreviewed is served, except an admin fix's marked overlay. | Protected and frozen: yes. Admin fixes and their confirmation by another person: yes (ADR-0089), with their overlay on a release since v0.9.0. Releases and bindings: yes, since v0.9.0 (ADR-0085). |
| Every scope | An agent never promotes, signs, demotes or deletes. | Yes: no such verb exists on any agent surface ([roles and keys](roles-and-keys.md)). |

**Accepted 2026-11-19: the place carries the rules.** The operator's answers to the lifecycle review of 2026-11-18 are recorded as amendments (ADR-0001 d5, ADR-0085, ADR-0084 d6; #429), and the operator accepted them on 2026-11-19. An open (`development`) workspace is development, a `protected` or `frozen` workspace is production for every reader, and a published release is production wherever its workspace sits. A binding only chooses which version a key reads, so the table's "every read of a `latest` or pinned key" stops being a scope of its own. A `latest` key on a `protected` workspace that holds approved claims and has no published release is refused; in an open one it reads the promoted tip, marked on every hit. `universe` is not release-governed, and a federated source is read at its latest release by every key (`universe` excepted, read at its promoted rows, a reading for the operator's batch), so a source with no published release serves nothing through federation (ADR-0085, decisions of 2026-11-19). A release candidate is named by an id, and its label is bound when it is published. An import may land held in any open or protected workspace, never a frozen one, and in a protected or released workspace each imported version needs a person's verdict from someone other than the importer.

**Bindings.** A key used by a person, and any key scoped in a user root, defaults to `tip`; other agent and service keys default to `latest`; an agent key may be issued at `tip` inside an in-progress root or at an ancestor of one (ADR-0085 d7). An admin, or a person who reviews a workspace, may also issue an agent key at `tip` there, marked `reviewer_tip`, and a key used by such a person reads the workspace's tip, marked `binding_fallback: tip`, release or not (ADR-0085 R1 of 2026-12-01); in a tenant with one person an admin's agent key at `tip` is marked `one_person`. Every key issued before v0.9.0 keeps `tip`. An admin may still ratify a ladder move ([ADR-0009](../adr/ADR-0009-status-ladder.md) d3).

**What a stage costs.** Under a `latest` binding, an approved memory reaches production agents only with the next release (ADR-0085 d5). Teams that want approvals to flow at once keep their agents on `tip` and give up the staging step.

**Rollback.** A person withdraws a release, and `latest` keys read the previous one on their next request (ADR-0085 d9). `oml workspaces restore --to <label>` drafts the inverse change as held versions for review (ADR-0085 d11, decision 13 of 2026-11-29). When that cannot wait, an admin fixes at once, including withdrawing a release or re-pointing `latest` to an earlier one, and a person confirms or reverts afterwards (ADR-0089). Nothing is deleted. The commands are in [cut and publish a release](../guides/releases.md).

## Sharing: vertical and horizontal

<figure markdown="span">
  [![Sharing view: payments.dev is an in-progress root with two children. tip keys inside it read held work, marked; tip keys at the ancestor payments read the subtree's held items too. The sibling payments.ops reads nothing of the subtree until its drafts return to the writing key or a release is published. Another branch, risk, reads promoted rows of protected or frozen workspaces through federation, and a published release of the subtree (designed). A latest key at payments reads the release, never a held item (designed).](img/sharing-light.svg#only-light)](img/sharing.svg)
  [![Sharing view: payments.dev is an in-progress root with two children. tip keys inside it read held work, marked; tip keys at the ancestor payments read the subtree's held items too. The sibling payments.ops reads nothing of the subtree until its drafts return to the writing key or a release is published. Another branch, risk, reads promoted rows of protected or frozen workspaces through federation, and a published release of the subtree (designed). A latest key at payments reads the release, never a held item (designed).](img/sharing-dark.svg#only-dark)](img/sharing.svg)
  <figcaption>Built: held work shared inside the in-progress subtree and up its ancestor chain (ADR-0080 d16), held guardrails and steering below a key's scope as listed and recalled rows only, a sibling that reads nothing of it, and federation over protected and frozen workspaces. Built since v0.9.0, though the figure tags them designed: federation of each source at its latest published release (ADR-0085 d15, O3) and the <code>latest</code> binding (ADR-0085 d6).</figcaption>
</figure>

- **Vertical.** Held items of every kind move only inside an in-progress subtree and up its ancestor chain to `tip` keys (ADR-0080 d16). Skills are offered down as well: a `tip` key at an in-progress root, inside it or at one of its ancestors is offered the subtree's skills below its scope node; on a name clash the nearer skill by tree distance wins, an ancestor winning a tie. Never a held retirement, never a version the scan held or has not scanned. Held guardrails and steering below a key's scope node reach it as listed and recalled rows only: the guardrail set and the steering list read up the key's chain, and offering them down is designed, not built (ADR-0080 d4, d10; #458).
- **Horizontal.** Siblings, other branches, federation and wide sources read promoted rows of protected or frozen workspaces, or a published release. A protected or frozen workspace marked public serves its promoted rows to every reading key of the tenant, in every default recall ([ADR-0098](../adr/ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md)). Held work never crosses.
- **Binding wins.** A key bound to `latest` or a pin reads the release wherever it sits, and never a held item.

The built mechanics are on [workspaces](workspaces.md#in-progress-workspaces) and in the [serving view](views.md#logical-one-agent-key-and-everything-it-is-served).

## Between servers

A release leaves a server as a signed bundle and lands held on the target. The [import and export](../scenarios/import-export.md) page draws it and lists what moves.

## Where each audience meets it

- One person with a root of their own: [individual users](../scenarios/individual.md).
- A team building skills, guardrails and tests toward production: [engineering teams](../scenarios/engineering-teams.md).
- A team preparing documents and vocabulary for production agents: [business-analyst teams](../scenarios/analyst-teams.md).

Who may approve what, by class and scope, and two Euler views of one key's reach are on [producers and reviewers](../concepts/producers-and-reviewers.md).

The figures' sources are `design/diagrams/arch-lifecycle.svg`, `arch-sharing.svg` and `arch-exchange.svg`; `python scripts/gen_design_tokens.py` writes the files this page shows.
