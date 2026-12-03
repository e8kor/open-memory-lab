---
status: Stable
verified: 2026-12-03
answers: "what a workspace release is, how one person cuts it and another publishes it through ordered gates, what each key binding reads, what a release-bound key never reads, how a release is withdrawn, restored or moved, what it costs and what was rejected"
---

# Releases and bindings

**Short answer.** A release is a fixed list of a workspace's approved versions that one person cuts and a second person publishes. Each key reads through a binding: `tip` reads each claim's newest approved version, `latest` reads the newest published release, and a pin reads one release by its label. Production agents bound to `latest` receive an approval only when a second person publishes the release that carries it. The cost is that step: a team that wants approvals to reach its agents at once keeps them on `tip`. Built in v0.9.0 ([ADR-0085](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)).

## How a release is made

1. **Cut.** A person's reviewer key runs `oml workspaces release propose <workspace>`. The candidate's manifest is the approved tip of every claim in the workspace and its children, fixed at that moment. The cut is refused in a person's own root, across a child that is in progress under another in-progress root, over an unconfirmed admin fix, over a member whose only approval came from its author's own person, and over a member the current scan rules hold.
2. **Check.** The candidate passes ordered gates, each recorded against its manifest digest: the scan and review at the cut, then the workspace's `test` cases, which the server runs under the caller's key, and an impact report of what the candidate changes for the workspaces that receive it ([ADR-0086](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md), [ADR-0087](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0087-an-impact-report-shows-under-the-callers-own-reads-what-a-candidate-release-changes-for-the-workspaces-that-receive-it.md)). A person who may publish overrides a failing case or a blocking finding one at a time, with a reason.
3. **Publish.** A person other than the one who cut it publishes it under a `MAJOR.MINOR.PATCH` label with `oml workspaces release publish`. A candidate that drops a skill, drops or weakens a guardrail, or removes a document must raise the major number.

The console draws the same steps on the workspace page's Releases view, Drafts · Candidate · Published, and the To do page lists releases to ratify, withdrawal alerts and approved items no release carries. The commands are in [cut and publish a release](../guides/releases.md).

## What each binding reads

| Binding | Reads | Default for |
|---|---|---|
| `tip` | each claim's newest approved version, plus held work inside an in-progress subtree and on its ancestor chain, marked unreviewed | a key used by a person; any key scoped in a user root; every key issued before v0.9.0 |
| `latest` | for each workspace, the newest published release that is not withdrawn, plus the key's own held writes | every other agent or service key |
| a pin | one published release per workspace, by label; a workspace with no pin entry reads as `latest` | none; set on purpose |

A release governs every kind: memories, steering, terms, guardrails, skills, documents and tests. Recall, get, the listing, the skill and guardrail reads and the MCP prompts and resources all read it. A key's issuer or its own person widens a binding with `oml keys bind`, an admin only narrows one, and a key never changes its own.

## What a release-bound key never reads

- **Another key's held item.** A `latest` or pinned key is served a release's members and its own held writes, never someone else's held work, wherever its scope sits.
- **An unpublished set in production.** A `protected` or `frozen` workspace in the key's own scope that holds approved content and has no published release refuses a `latest` key's read whole, `release.none_published`. A public workspace outside its scope, or a federated source, with no release is left out of the read and named `none_published` in `search.sources.skipped`. In an open workspace with no release, the key reads the promoted tip with each item marked `binding_fallback: "tip"`.

Three paths serve a promoted tip in production without a release, each visible:

- **The guardrail set.** A guardrail only narrows what an agent may do, so a `latest` key's guardrails come from the promoted tip, each marked `binding_fallback: "tip"`, rather than leaving the agent with none.
- **Admins and reviewers.** A key used by a person who is an admin person, or who reviews the workspace, reads its promoted tip, each item marked `binding_fallback: "tip"`. An admin, or a person who reviews the workspace, may issue an agent key at `tip` there; the key, not its items, is marked `reviewer_tip`, and `oml doctor` names each one. The cost: such a reviewer hands agents content the same reviewer can approve, with no release between. The key reads through `latest` again from the first request after its issuer's person stops qualifying.
- **A tenant with one person.** No second person can publish there, so the admin may issue an agent key at `tip`, marked `one_person`.

## Withdraw, roll back, restore

- **Withdraw.** One person withdraws a published release, and `latest` keys read the previous one on their next request. A withdrawal that leaves a guardrail or skill out raises an alert until another person acknowledges it.
- **Admin fix.** When it cannot wait, an admin withdraws a release or re-points `latest` to an earlier one at once, and a person other than the admin's own confirms or reverts it afterwards ([ADR-0089](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)). An admin fix on a member serves release-bound keys its overlay, marked `admin_fix`.
- **Restore.** `oml workspaces restore <workspace> --to <label>` writes, as the calling person's held writes, the supersessions and retirements that take the workspace back to that release's text. Each is reviewed and cut like any change.

Nothing is deleted: a withdrawn release keeps its label and stays listed.

## Moving a release

`oml workspaces export` on a shared workspace carries its latest published release, or one named with `--release`, and `--since <label>` carries only what changed since an earlier release. On one server, `oml workspaces import --from <workspace>@<label>` copies a release into an open workspace with no file between. Either way every version lands held and is reviewed again by a key outside the importer's person, and only by another person in a protected workspace or one a release covers ([import and export](../scenarios/import-export.md)).

## What was rejected

- **`frozen` as the release.** A frozen workspace takes no supersession, so a fact found wrong after release could not be corrected.
- **A frozen child holding copies.** Every member copied doubles review and storage, and a copy could not be demoted without a second path.
- **A release as an `as_of` instant.** An instant names no set two people can check against each other.
- **Releases for guardrails and skills only, memories live.** A production agent would read a memory no release vetted beside instructions a release did.
- **The key chooses its binding per request.** The thing gated would choose its own gating.

## What it costs

- Under `latest`, an approved correction reaches production agents only with the next release; an urgent one goes through an admin fix.
- Every release takes a second person's time, once per release rather than once per item.
- A tenant with one person never publishes, so its production agents read through the marked `tip` paths above ([upgrades](../operations/upgrades.md#upgrading-to-v090)).
