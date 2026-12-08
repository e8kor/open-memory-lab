<!--
id: adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one
tier: engineering
status: accepted design · 2026-11-14
answers: what a workspace release is, when its manifest is fixed and what it may contain; how it is named, cut, published and withdrawn, and by whom; which kinds a release governs and what that costs; what a key binds to, how a binding resolves per workspace, and how it meets an in-progress workspace, a key's own writes and an admin's fix; who may widen or narrow a binding; which keys persons and agents use in a shared development workspace and how the console acts with them; who sees which keys a release reaches; what the release notes say and against which baseline; how a released in-progress workspace is read by federation; how this answers ADR-0047 d10; what it measures; and the questions left for the operator
-->

# ADR-0085 — A workspace publishes immutable releases that one person cuts and another ratifies, and each key binds to the tip, the latest release or a pinned one

**Status:** accepted design · 2026-11-14, by the operator, before it is built, with its three questions decided at their
recommendations and every other default as drafted · proposed the same day · amended 2026-11-17 (d16: how the console acts with a linked key, accepted the same day by the operator, "Session + named key") · amended 2026-11-18 (d16: a version records its author's person at its write, the follow-up d16 left open, built by #448) · amendments of 2026-11-18 (d2, d6, d10: the operator's answers D1 to D3 to the lifecycle review; d1 and the stage tabs from the operator's batch; #429), accepted 2026-11-19 by the operator · amended 2026-11-19 by the operator's decisions on the release plan (D2's reach, federated sources at their latest release, a reviewed retirement at the next cut, the release notes' document, a pin moved by a person's reviewer key; the decisions of 2026-11-19 at the end of this record) · amended 2026-11-19 by the operator (d16: an admin key is linkable to its person, and the bootstrap claim links its first admin key; ADR-0089's decision of that day) · amended 2026-11-19 by the operator after the second review of #498 (d16: a console admin's link of a key takes effect only once the named person accepts it from their own console session; the bootstrap's link is accepted at its creation) · amended by [ADR-0097](ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) (d16, 2026-11-25, decided by the operator) · amended 2026-11-29 by the operator's decisions on the v0.9.0 build plan (the guardrail-set read beside D2, a one-person tenant's agent keys, the public reach in the consumers read, `restore --to`, the upgrade note for O3; the eight readings of 2026-11-19 confirmed; O5 and O9 answered; the decisions of 2026-11-29 at the end of this record) · amended 2026-11-30 by the operator's answers to the read path's build (B1 to B5: the contract suites under O3, the store-side member filter, the nearest pin, the person count, public reach and federated statistics; the decisions of 2026-11-30 at the end of this record) · amended 2026-11-30 by the operator's answers to the read path's second report (B6 to B10: a bound key's history export, the fixture keys, members in BM25's statistics, the recall's release, an edit fix in the degraded count) and lane A's second report (A8: the notes document at publish is follow-up #551); at the end of this record · amended 2026-11-30 by the operator's answers to lane C's report (C2: the console's release routes for a linked key; C4: the unreleased rows inside the releases review list; at the end of this record) · amended 2026-12-01 by the operator (lane F1's readings, and F1 to F7: the v0.9.0 review's fix-round readings decided; at the end of this record) · amended 2026-12-01 by the operator after the re-review (R1: an admin's or a workspace reviewer's keys read its tip, and such a person issues an agent key at `tip` there, marked; at the end of this record) · amended 2026-12-01 by the operator in fix round 3 (R4: a `reviewer_tip` key reads as `latest` once its issuer's person no longer qualifies; at the end of this record) · amended 2026-12-01 by the operator in fix round 4 (R6: R1(b) issues only from an issuer whose person qualifies; r3-new-4 deferred to v0.9.1; at the end of this record) · amended 2026-12-03 by readings N4 to N7 for #551, taken autonomously overnight, for operator confirmation (the notes document at publish: none in a frozen workspace, a taken key refuses the publish, the body, never retired by a restore; at the end of this record; N4 and N5 confirmed by the operator on 2026-12-05) · amended 2026-12-04 by reading N14 and N7's exemption, taken autonomously overnight, for operator confirmation (a disabled person's linked keys read as `latest`; the notes document a restore skips is the server's; at the end of this record) · amended 2026-12-04 by reading N19, taken autonomously overnight, for operator confirmation (a disabled person's linked keys review and approve nothing; at the end of this record) · amended 2026-12-05 by the operator's decision that a disabled person's linked keys pass to a successor, the admin by default (R8, decided by the operator on 2026-12-06; #603; at the end of this record)

**Release:** built in v0.9.0 (#414 to #418, #489, #491): the cut, the publish, the withdrawal and
restore, the bindings and their read path, the consumers read, the release fixes and the Releases
view, with the decisions of 2026-11-29 to 2026-12-01 recorded below; built in v0.9.1: O6's release
notes written as a document at publish (#551, N4 to N7), and the binding shown and changed on the
personal Keys page (#549, the note of 2026-12-03).
The first record of the workspace lifecycle
([review](https://github.com/e8kor/open-memory-lab/blob/main/design/workspace-lifecycle.md)), before
ADR-0086, ADR-0087 and ADR-0084, with ADR-0089

**Twin parts** (ADR-0090 d18, PR #388): release manifests, their members, withdrawals and
acknowledgements, and each key's `binding` are journal or part, never excluded; an admin fix's
overlay on a release is derived from the replayed fix, confirm and revert events, as ADR-0089's
twin note and ADR-0090 d18 class it. The build names each column's class under ADR-0090 d4.

**Amends:**
- ADR-0018 (d4: "published" is the word for a ratified release, and still never for a version).
- ADR-0025 (d8: a claim's served tip is the bound release's member for a `latest` or pinned key).
- ADR-0028 (d1, d2: `issue-agent` and `issue` take `--binding`).
- ADR-0079 (a key's binding, like its date and rate, is set at issuance and changed only as d7
  says, never by the key itself).
- ADR-0026 (d15: admins read a release's manifest, notes and gate records).
- ADR-0030:
  - d2, d3: a release-bound read is served the manifest whatever the marks;
  - d7: a release cut inside an in-progress workspace carries its promoted versions out.
- ADR-0037:
  - d5: the guardrail set is read from the bound release;
  - d10: a withdrawal may stop a ratified guardrail binding, by one person with an alert, d9.
- ADR-0059 (d14: a release read beside `as_of`).
- ADR-0072:
  - d1: a released in-progress workspace is a federation source at its latest release, d15;
  - d5: a federated source is read at its latest release, for every key whatever its binding
    (confirmed 2026-11-19 by the operator, O3 at the end of this record), except `universe`, read
    at its promoted rows **[operator batch; confirmed 2026-11-29]**.
- ADR-0080 (d3: a withdrawal may stop a person-approved skill being offered, d9; d10:
  release-bound keys are not served held skills).
- On its branch: ADR-0047 (d10, proposed).

## Context

Today a promotion is a publication. Once a version is promoted, every key with reader access on its
scope recalls it on the next request
([ADR-0030](ADR-0030-an-in-progress-workspace-serves-unreviewed-memories-inside-it-and-nothing-leaves-until-a-person-commits-it.md)
d6 makes the commit the only boundary, and only for an in-progress workspace). There is no staging
step, no name for "what production agents receive", and no rollback faster than a superseding
version that another person must review.

`frozen` cannot be that name: it freezes the workspace against supersession
([ADR-0009](ADR-0009-status-ladder.md) d5), which ADR-0047 d10 already rejected for living
knowledge. `as_of` reads the past at an instant
([ADR-0059](ADR-0059-a-memory-states-when-it-is-true-recall-hides-what-has-ended-and-searches-the-dates-a-query-names-without-a-model.md)
d14) but names nothing.

The operator decided on 2026-11-14:

1. **Team delivery.** Team work is developed in a shared workspace such as `payments.dev`, written
   by persons' tenant keys, and the team binds to its releases. Personal roots stay personal
   ([ADR-0044](ADR-0044-every-user-works-under-a-root-of-their-own-and-universe-serves-curated-claims-without-their-source.md) d3).
2. **Binding wins over in progress.** A `latest` or pinned key is served the release manifest,
   whatever the marks, and never another key's held item.
3. **A release may be cut while in progress.** It is cut from approved versions while the
   workspace stays in progress.
4. **The admin fixes production.**
   [ADR-0089](ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)
   decides how; this record says how a fix reaches release-bound keys.
5. **Releases govern every kind, memories included.**
6. **An admin's fix reaches release-bound keys as a marked overlay.**
7. **Loosening a guardrail.** An admin's fix or a developer's withdrawal that loosens a guardrail
   is one person's act, with an alert.
8. **Widening a binding.** Only the key's issuer or its own person widens a binding; an admin only
   narrows it; every change is journalled.

This record is held against all four rules of [ADR-0001](ADR-0001-the-constitution.md):

- R2: the proposer and the ratifier differ.
- R3: a release never carries a held row.
- R4: a withdrawal deletes nothing.
- R1: no agent's key cuts, publishes, withdraws or rebinds.

Decided, not built.

## Decision

- **d1 — A release is a manifest of promoted versions, fixed when the cut is proposed.**
  - **What the manifest lists.** For each claim key in the release's subtree (d3), the promoted
    tip at the moment of the proposal: artifact id, version, kind and plaintext digest. Its digest
    is signed in `workspace.release_proposed`, and it never changes afterwards. A later promotion
    is in the next cut.
  - **What it never holds:**
    - a held, rejected, demoted or erased version;
    - a simulation row (ADR-0011 d4).
  - **Unconfirmed fixes block the cut.** A proposal is refused `workspace.release_refused`, reason
    `unconfirmed_fix`, while any member would be a version an unconfirmed admin fix serves (the
    operator, 2026-11-14).
  - **A member can drop out after the cut.** It drops out of every release that lists it when it
    is demoted, erased or retired. A demotion has to reach every reader, as `as_of` already
    behaves (ADR-0059 d15). The release then reads `degraded` and names the member.
    *(Superseded in part 2026-11-19 by the operator, O4 at the end of this record: "or retired"
    holds only for an admin's retire fix; a reviewed retirement takes effect at the next cut.)*

- **d2 — Vocabulary: "cut" in prose, `propose` in the API, `published` once ratified.**
  - A release is named `<workspace path>@<label>`, with a semantic-version label. The name is
    unique per workspace, immutable and never released for reuse
    ([ADR-0026](ADR-0026-names-are-keys.md) d1, d10). *(Superseded in part 2026-11-18, accepted
    2026-11-19, D3 below: a cut makes a candidate named by an id, and the label is bound at publish.)*
  - Its states are `proposed`, `published`, `withdrawn` and `refused`.
  - "Publish" means ratifying a release, and nothing else. A version is promoted, never published.
  - ADR-0018 d4 lists "published" as a word never used for `promoted`. That stays true for a
    version. This record adds one row to that table: **published**, a release a second person
    ratified; never said of a version.

- **d3 — A release covers a workspace and its subtree; a cut is refused across an in-progress
  boundary.**
  - The subtree is one unit, as ADR-0009 d4 treats it for `frozen`.
  - A cut is refused, reason `crosses_in_progress`, when any node of the subtree has an
    in-progress root different from the release node's.
  - Inside one in-progress root, a cut is allowed. Held work, by any author, is not in it. This
    amends ADR-0030 d7: a published release carries its promoted versions out of the in-progress
    boundary before the commit.

- **d4 — One person cuts and another publishes, each with a person's tenant reviewer key.**
  - Both keys are tenant keys `used_by: person` with reviewer on the release node, such as
    `alice-dev-review` and `bob-dev-review`, and they belong to different principals.
  - A published release is a production scope (ADR-0001 d5), so the publisher is a person other
    than the proposer.
  - No release is cut in a user root: a user root and every workspace under it stay `development`
    (d17), and a proposal there is refused `workspace.release_refused`, reason `user_root`. A
    person's own knowledge reaches production by a write in a shared workspace, reviewed there, and
    a release cut there (d17).
  - No agent key, admin key or service key cuts or publishes.
  - A CI service key learns of a proposal from `GET /v2/workspaces/{w}/releases?state=proposed`
    or from the events tail (`workspace.release_proposed`). It runs tests and attaches the runs
    (ADR-0086), and that is all it does with a release.

- **d5 — A release governs every kind, memories included, for the keys bound to it.**
  - A key on `latest` or a pin reads every kind from the manifest: memories, steering, terms,
    guardrails, skills, documents and tests.
  - **The cost:** a memory approved in `payments.dev` on Monday reaches the team's production
    agents only when someone cuts and publishes the next release. A team that wants approvals to
    flow at once binds those agents to `tip` and gives up the staging step.
  - **Read-your-writes holds.** A release-bound key that writes is still served its own held rows,
    marked unreviewed, as ADR-0077 d5 serves a caller's own held rows. It is never served another
    key's.
  - **Writes check against the promoted tip.** `expected_version` and `replaces` check against the
    claim's promoted tip, not the release member, because a write supersedes the living claim.

- **d6 — Every key has a binding, `tip`, `latest` or a pin, resolved per workspace; a release-bound
  read is served the manifest whatever the marks.**
  - **`tip`** is today's behaviour, including ADR-0030 d3's and ADR-0080 d10's serving of held
    items inside an in-progress workspace, and ADR-0080 d16's vertical audience: a `tip` key scoped
    in an in-progress subtree or on its ancestor chain reads its held items, marked. Only a `tip`
    key gets that view; a `latest` or pinned key at an ancestor reads the release and never a held
    item. As in ADR-0001 d5, that view never includes a version the scan held or has not scanned,
    nor a held retirement.
  - **`latest`** reads, for each workspace in the read, the newest published, not withdrawn release
    whose subtree holds it.
  - **A pin** is `{<workspace>: <label>}`. A workspace without an entry resolves as `latest`.
  - **No release yet.** A `latest` key on a workspace with no release is served the promoted tip,
    never another key's held item, and every answer carries `binding_fallback: tip`.
    *(Superseded 2026-11-18, accepted 2026-11-19, D2 below: refused in a `protected` or `frozen`
    workspace, and marked on every hit in an open one; not refused in `universe` or in a workspace
    that holds no approved claim, O2 of 2026-11-19.)*
  - **A pin to a withdrawn release** keeps being served, marked `withdrawn: true`.
  - **Marks do not apply.** For a `latest` or pinned key, ADR-0030 d2's boundary does not hide a
    member, and ADR-0030 d3's and ADR-0080 d10's serving of held items does not apply. This amends
    ADR-0030 d2, d3 and ADR-0080 d10.
  - **What reads the manifest.** Recall, the listing, get, the skill and guardrail reads, and the
    MCP prompts and resources (amends ADR-0037 d5). *(Amended 2026-12-03 by the operator: the workspace
    brief too, member by member; the decision of 2026-12-03 at the end of this record.)*
  - **Served tip.** ADR-0025 d8's served tip is, for a `tip` key, the default or overlay tip as
    today. For a release-bound key it is the bound release's member, with an admin fix overlaid
    (next bullet). A claim with no member is not served to that key.
  - **An admin fix overlays every release that lists its claim, pinned ones included** (ADR-0089
    d5):

    | Fix | What release-bound keys are served instead of the member |
    |---|---|
    | demote | the claim's previous promoted version |
    | edit | the admin's version |
    | retire | nothing |
    | import rollback | each affected member as above |

    The served item is marked `approver.act: "admin_fix"`. The release reads `degraded` and
    `admin_fix` until a person confirms the fix, then `fixed`. A revert removes the overlay.

- **d7 — Binding defaults, issuance and change: widened by the key's issuer or its own person,
  narrowed by an admin, journalled always.**
  - **Defaults** (the operator, 2026-11-14):
    - `tip` for any key whose scope node lies in a user root, and for any key used by a person;
    - `latest` for every other key used by an agent or a service;
    - keys issued before this record keep `tip`.
  - **Development agent keys.** An admin, or the person issuing a key in their own root, may issue
    an agent key at `tip` outside a user root only when the key's scope node lies inside, or at an
    ancestor of, an in-progress root, the audience of ADR-0080 d16. The
    development agents of `payments.dev` are issued that way. *(Widened 2026-11-29 by the
    operator, decision 4 at the end of this record: in a tenant with one person, the admin may
    issue an agent key at `tip` on any workspace, marked, with a doctor warning.)*
  - **Directions.** Widening means toward newer content: `latest` or a pin to `tip`, or a pin to a
    newer label. Narrowing means the reverse.
  - **Who may widen:**
    - the key that issued the key, when it is a person's key;
    - a key of the person the key belongs to (same `user`, or same principal, `used_by: person`)
      that holds reviewer on every workspace the change affects.
    - *(Widened 2026-11-19 by the operator, O7 at the end of this record: a person's reviewer key
      with reviewer on the pinned workspace may also move a pin to a newer published label.)*
  - **Admins only narrow.** An admin key may narrow any key's binding and never widen one after
    issuance.
  - **The key itself** never changes its own binding.
  - Every change is journalled as `key.binding_set {key, from, to, by_kind}`.
  - The doctor names every key on `tip` whose scope node is outside any in-progress root and has a
    published release.

- **d8 — Who a release reaches is a consumers read: counts for the ratifier, key names for
  admins.**
  - `GET /v2/workspaces/{workspace}/consumers` answers the number of keys bound `tip`, `latest` and
    pinned whose scope reaches the node, and the receiving scopes.
  - A person with reviewer on the node reads the counts and scopes. An admin key also reads key
    names.
  - The ratifier is shown the counts before publishing.
  - *(Made precise 2026-11-29 by the operator, decision 5 at the end of this record: the counts
    carry the public reach as a bucket of its own, `via_public`.)*

- **d9 — Withdrawing returns readers to the previous release, deletes nothing, and takes one
  person, with an alert when it loosens a guardrail.**
  - **Who.** One person's reviewer key with reviewer on the node.
  - **The record.** A withdrawal is journalled as `workspace.release_withdrawn {release, reason,
    loosens_guardrail}`. The release stays listed as withdrawn.
  - **Effect.** `latest` keys read the previous published release on their next request, and its
    guardrail and skill sets at their next session start.
  - **When a guardrail loosens.** The previous release may lack a guardrail, or hold it at lower
    severity, or lack a skill. The withdrawal still takes effect at once, and it:
    - raises `oml_release_withdrawals_total{loosens_guardrail="true"}`;
    - raises a doctor alert until another person acknowledges it
      (`workspace.release_withdrawal_acknowledged`).
  - This amends ADR-0037 d10 and ADR-0080 d3, which made every change to what binds a ratified
    act.
  - An admin may also withdraw, as a fix under the same rule (ADR-0089).

- **d10 — Release notes are generated against the latest published release, and breaking changes
  are flagged.**
  - **Baseline.** The latest published release, with a link to the last cut whatever its state.
  - **Contents.** By kind, every claim key added, changed, retired or dropped. Per item: the
    version, the reviewer's kind and `same_user`, never the reviewer's name
    ([ADR-0077](ADR-0077-a-served-memory-says-when-it-was-approved-and-by-what-kind-of-reviewer-and-never-names-the-reviewer.md) d2).
    Then the attached test runs and impact report (ADR-0086, ADR-0087).
  - **Breaking:**
    - a skill retired, dropped or renamed;
    - a guardrail retired, dropped or of lower severity;
    - a document key removed.
  - **Confirming breaking items.** The proposer must confirm each breaking item. The label must
    raise its major number, or the proposal is refused, reason `label_not_major`. *(Superseded in
    part 2026-11-18, accepted 2026-11-19, D3 below: the label, and so this check, comes at publish.)*
  - **Storage.** The notes are stored as the release's own document claim (ADR-0081).
    *(Made precise 2026-11-19 by the operator, O6 at the end of this record: the server writes
    `doc/releases/<label>` at publish, promoted by the publisher's verdict in the same transaction
    **[operator batch; confirmed 2026-11-29]**.)*

- **d11 — The change set is computed review UI, and a revert drafts the inverse.**
  - A change set is the subtree's versions since the latest published release, shown with a line
    diff per claim key against it. It is computed on read and never stored.
  - Review stays per item
    ([ADR-0055](ADR-0055-a-person-reviews-a-listed-set-of-held-items-in-one-act-each-item-judged-and-signed-as-one-verdict.md) d4).
  - `oml workspaces revert --to <label>` writes, as the calling person's writes:
    - held supersessions back to that release's text;
    - held retirements of keys that release did not have.

    They are reviewed and cut like any change. *(Renamed 2026-11-29 by the operator, decision 13
    at the end of this record: the command is `oml workspaces restore --to <label>`.)*

- **d12 — Surfaces, events, doctor lines and metrics.**
  - **HTTP:**
    - `POST /v2/workspaces/{w}/releases` (propose);
    - `.../releases/{label}/ratify` (publish);
    - `.../releases/{label}/withdraw`;
    - `.../releases/{label}/acknowledge`;
    - `GET .../releases[?state=]`;
    - `GET .../releases/{label}` (manifest, notes, gate records, overlays);
    - `GET .../consumers`;
    - `POST /v2/keys/{key}/binding`.
  - **CLI:**
    - `oml workspaces release propose|publish|withdraw|acknowledge|list|show`;
    - `oml workspaces revert` *(renamed `oml workspaces restore` 2026-11-29, decision 13 at the
      end of this record)*;
    - `oml keys bind`.
  - **Console:** a Releases section on a workspace's personal page. No MCP tool (R1).
  - *(Amended 2026-11-18, accepted 2026-11-19, D3 below: until it is published a candidate is
    addressed by its id, not a label; the stage tabs below came from the operator's batch.)*
  - **Events:** `workspace.release_proposed`, `workspace.release_ratified`,
    `workspace.release_withdrawn`, `workspace.release_withdrawal_acknowledged`, `key.binding_set`.
    `recall_events` gains the release a read was served from (ADR-0054).
  - **Doctor:**
    - agent keys on `tip` outside an in-progress root;
    - `latest` keys served `binding_fallback`;
    - pins to withdrawn releases;
    - degraded releases;
    - unacknowledged loosening withdrawals.
  - **Metrics:**
    - `oml_key_bindings{binding}`;
    - `oml_binding_fallback_total`;
    - `oml_release_read_join_seconds` (a histogram of the manifest join per read);
    - `oml_release_withdrawals_total{loosens_guardrail}`.

- **d13 — Publishing stays with persons; the admin view reads every release and rolls one back as
  a fix.**
  - An admin key neither cuts nor publishes (d4).
  - The admin release view reads every release of its tenant: manifest, notes, gate records and
    overlays. Each read is journalled with a reason (ADR-0089; amends ADR-0026 d15).
  - It offers ADR-0089's release rollback: withdraw a release, or re-point a workspace's `latest`
    to an earlier published release.
    - Both are served at once, marked `latest_by: "admin_fix"`, and queued for a person to confirm
      or revert.
    - A person's next publish ends a re-point.

- **d14 — This answers ADR-0047 d10 without a frozen child.**
  - ADR-0047 d10 creates a `<repo>-r-<version>` child that freezes as evidence, because freezing
    the living workspace would make its facts uncorrectable.
  - A manifest gives the same evidence, immutable and signed, without copying content or freezing
    anything. The release's notes document is the record of known issues ADR-0047 d10 wanted.
  - When ADR-0047 is built, its release step cuts a release of the repository workspace under this
    record.

- **d15 — A released in-progress workspace is a federation source, read at its latest release.**
  - ADR-0072 d1 trusts only `protected` and `frozen` nodes outside every in-progress subtree.
  - This record adds: an in-progress node with a published release is a trusted source, and a
    federated read of it serves its latest release's members only (the operator, 2026-11-14).

- **d16 — In a shared workspace, the console acts with a person's tenant key linked to their
  sign-in.**
  - The console's own keys (`<user>-web`, `<user>-review`) hold grants only inside the user's root
    (ADR-0044 d3).
  - An admin links a tenant key `used_by: person` to a signed-in person, journalled as
    `key.linked_person`. The console then offers that key for acts in the workspaces it grants, one
    key per act, named on the page (the operator, 2026-11-14).
  - **How the console acts with it** (amended and accepted 2026-11-17, by the operator: "Session + named key").
    `oml-web` sends `OML-Acting-Key: <key id>` beside the session's capacity credential. The lead's
    session gate honours the header only with a capacity credential, only from `oml-web`'s proven
    identity (ADR-0070 d2), and never on `/mcp`. The named key must be of the session's tenant,
    linked to the session's own user (`api_keys.linked_user_id`), live (not revoked, not past its
    expiry) and `used_by: person`. Then the request's caller is that tenant key, and its grants and
    verb ceilings apply as if it had sent its own bearer value. Any condition that fails answers
    `auth.invalid`, `details.reason: acting_key_not_linked`, and runs nothing; a header sent with
    no capacity credential, or on `/mcp`, answers the same. The request log records the acting key
    beside the session's user. The cost: one more key read and one link check on each such
    request. Rejected: a capacity credential minted per linked key at sign-in (one more
    credential per key to store and expire); a key value pasted into the console (the value would
    travel through the browser). Linking and unlinking are `POST /v2/keys/{key}/link {user}` and
    `POST /v2/keys/{key}/unlink`, a console admin session only, journalled `key.linked_person` and
    `key.unlinked_person`; only a live tenant bearer key `used_by: person` is linked, to a user
    root of its tenant whose person is not disabled; the console admin page is where an admin
    does it (*Console only* below).
  - **Who links, and what a link does** (the operator, 2026-11-17, after the security review of
    the build).
    - *Console only* (the operator, 2026-11-17, after the re-review). Only a signed-in console
      admin, `<user>-admin` through its capacity credential, links or unlinks a key. A bearer
      admin key names no person, so a self-link could not be refused for it: its link and unlink
      are refused `request.validation` with `details.reason: session_admin_only`, and the CLI has
      no link command. The cost: an operator with only a bearer admin key signs in to the console
      to link one.
    - *No self-link.* A console admin links a tenant key to any person of its tenant but its own
      person, its session user. That link is refused `request.validation` with
      `details.reason: self_link` ("No self-link only"). The cost that remains: one admin can
      still link one person's key to another person, so the link is as trustworthy as the
      tenant's admins, and `key.linked_person` names who made it.
    - *One link at a time.* A key already linked is refused `already_linked`; an unlink comes
      first, journalled. An unlink ends the link and nothing else, so a version a linked key
      wrote before it is still read for `same_user` through the key's link as it stands at the
      verdict. Recording the author's person on the version at its write, so an unlink cannot
      clear the mark, is the follow-up this record leaves open. A revoked key may still be
      unlinked.
    - *Admin keys are linkable* (the operator, 2026-11-19, ADR-0089's decision of that day). A
      bearer admin key `used_by: person` is linked to its person through the same console flow,
      console-only, a self-link refused as for any key, so ADR-0089's fix knows whose act it is.
      The tenant's first admin key is linked by the bootstrap ceremony when its claim names a
      `person`. A linked admin key never acts through `OML-Acting-Key`: the console's acting
      routes still refuse an admin key. The `api_keys_linked_user` check drops its `role <> 'admin'`
      clause (migration 0064).
    - *A link waits on its person's acceptance* (the operator, 2026-11-19, after the second
      review of #498; built in v0.8.4). Three attacks followed from one console admin linking any key to any
      other person alone: (A) an admin links their own bearer admin key to another person,
      fixes, and confirms with their own reviewer key as "another person"; (B) after a fair fix
      the admin relinks the admin key to another person and then confirms; (C) an admin links
      their own reviewer key to another person and confirms with it. The decision:
      - A console admin's `POST /v2/keys/{key}/link` journals `key.linked_person` with
        `accepted: false` and leaves the link *pending* (`api_keys.link_pending_user_id`,
        migration 0064). A key with a pending link acts for no one: it is unlinked for every rule
        that reads a key's person (the console's acting key, root writes, R2 by person,
        `same_user`, the author's person recorded at a write, an admin fix, the settlement of
        one).
      - The named person accepts it from their own console session, `POST
        /v2/keys/{key}/accept_link`, the **Accept link** act on the personal Keys page, journalled
        `key.link_accepted` (`key_id`, `user`, `user_root_id`, `accepted_by_key_id`); the key acts
        for them from that commit on. Anyone else is refused `request.validation`, `details.field:
        key`, with `details.reason`: `not_named_person` for another person's session, the linking
        admin's own included; `session_only` for a bearer key or any non-session caller;
        `not_pending` for a key with no link pending; `revoked` or `not_used_by_person` for a key no
        longer one a link may name. A refusal journals nothing.
      - A pending link is withdrawn as a link is ended, `POST /v2/keys/{key}/unlink`, journalled
        `key.unlinked_person`; a key holds a link or a pending one, never both, and a second link
        while one pends is refused `already_linked`.
      - `oml doctor` warns `key.link_pending` with the count of live keys whose link waits, from the
        admin rescan report's `key_links_pending`.
      - *Writer keys too* (the build's reading, recommended for consistency and recorded here for
        the operator): a link of any key waits on acceptance, a writer key's included, since this
        record's original use of a link is to let a key write into the person's root; a reading
        that exempted writer keys would let an admin grant themselves writes into another person's
        root alone. Rejected: acceptance for admin and reviewer keys only, the decision's minimum,
        which keeps that write path open.
      - *The bootstrap's link is accepted at its creation.* `oml bootstrap claim --person` (and the
        quickstart, the PoC demo and the CI stack jobs that pass it) is run by the person it names,
        so its `key.linked_person` carries `accepted: true` and needs no `key.link_accepted`.
      - The cost: one more act per link, by a second person, and one nullable column on
        `api_keys`.
    - *The author's person is recorded at the write* (amended 2026-11-18, #448, closing the
      follow-up above). A version records, when it is written, the person its author key acts
      for, by name as `same_user` compares it: a session key's person, the user root a user key
      names or a linked tenant key is linked to, none for a key that acts for no person
      (`memories.author_person`, migration 0061). Every rule that asks whether a version's author
      is a person reads that record and never the key's link as it stands: the `same_user` mark
      on a claim's approval, R2 by person (the verdict refused outside the person's root, and the
      row left off that person's review listing and queue, ADR-0082 d7) and a person's session
      withdrawal (ADR-0083 d13). An unlink between the write and the verdict therefore changes
      none of them; a link made after the write does not either, so a version an unlinked key
      wrote stays no person's. The reviewer side is read as it stands at the verdict, as before.
      Transitions and claim edges keep reading their proposer key's link at the verdict; they
      record no person. *Backfill:* migration 0061 gives every version written before it the
      person its author key resolves to when the migration runs, read the same way; a key
      unlinked before the migration gives its earlier versions no person, so a mark those versions
      would have carried at their write is not recovered. *Twin part* (ADR-0090 d4): derived,
      computed from the author key's row at the fold as the lineage columns are, so a rebuild that
      replays the link events in order reproduces it; the backfilled values are the exception a
      rebuild recomputes at each version's own seq. The cost: one nullable text column on
      `memories` and one read of the author key's person at each write.
    - *Root writes* ("Yes, allow it"). A linked tenant key is its person's key for writing into
      that person's root wherever its grants allow, with or without the console: the user-root
      write rule reads the person as `same_user` does (ADR-0044 d16).
    - *Where the header is honoured.* Only on the routes the console's Review acts through:
      `GET /v2/whoami`, `GET /v2/review/held` (the listing and the named read, `?ids=`),
      `GET /v1/memories/{artifact_id}` and `POST /v2/review/verdicts/bulk`. On any other route,
      or sent twice, it answers `acting_key_not_linked` and runs nothing. A route joins this
      list with the console act that uses it. *(Extended 2026-11-30 by the operator, C2 at the end
      of this record: the console's release routes.)*
    - *The one-request window.* The link is read once, at the gate, as the session is: an
      unlink or a revocation that commits while a request is in flight takes effect from the
      next request.

- **d17 — A user root never leaves development** (the operator, 2026-11-14: "Cap at
  development"). A user root and every workspace under it stay `development`: a proposal moving
  any of them to `protected` or `frozen` is refused `workspace.transition_refused` with reason
  `user_root`, and no release is cut there (d4). Production work happens in shared workspaces,
  which publish releases. This amends
  ADR-0046 d1 (the ceiling, from `protected` to `development`) and d2 (same-user ratification of
  ladder moves, which has no move left to ratify inside a root). The cost: a person's own
  knowledge reaches a production scope only by a new write in a shared workspace, reviewed there,
  or a release cut there. The `UserRoot` ceiling in `ladder.rs` covered the root alone and
  stopped at `protected`; built in v0.8.3 (#393).

## Consequences

- A migration adds releases, members, overlays, withdrawals and acknowledgements. `api_keys` gains
  `binding`.
- **Read-path cost.** Every read path resolves the binding before its store statement, so a
  release-bound read filters by the manifest before any `LIMIT`, as ADR-0030 d2 requires. The join
  costs latency per read, which is unmeasured. It is a bottleneck row with the build and is
  measured by `oml_release_read_join_seconds`.
- `as_of` and release reads answer different questions, and both stay.
- ADR-0084's `release` mode exports a manifest. ADR-0086's gates and ADR-0087's report attach to a
  proposal.
- Key binding stays in this record rather than its own: a release with no bound reader decides
  nothing, and splitting would put the read rules of d5 and d6 in one record and the object they
  read in another.
- The operator's answers of 2026-11-14, each the recommendation: a cut over an unconfirmed fix is
  refused (d1); a released in-progress workspace federates at its latest release (d15); the console
  acts through linked tenant keys (d16). The To do page lists Releases to ratify and Withdrawal
  alerts to acknowledge for a person's reviewer keys (ADR-0083 d11).

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **`frozen` as the release** | It freezes the workspace against supersession (ADR-0009 d5), so a fact found wrong after release stays uncorrectable. |
| **A frozen release child holding copies (ADR-0047 d10 as written)** | It copies every member and doubles review and storage, and the frozen copies cannot be demoted without a second path. |
| **A release as an `as_of` instant** | An instant names no set two people can check against each other; today's access and retirement change what it returns (ADR-0059 d15), and it cannot exclude `self_signed` or simulation rows. |
| **A manifest recomputed until publication** | The tests and impact report would certify a set that moves under them. |
| **Releases govern guardrails and skills only; memories flow live** | Two bindings per key, and a production agent would read a memory no release vetted beside instructions a release did; the operator chose one rule. |
| **CI cuts releases** | An automated actor would choose what a person is asked to publish. |
| **Release-bound keys still see others' held items inside in progress** | A production key would read unreviewed text whenever its workspace is in progress. |
| **The key chooses its binding per request** | The thing gated would choose its own gating (R1). |
| **Two persons to withdraw a release that loosens a guardrail** | The operator ruled it too slow for a bad publish; an alert and an acknowledgement keep it visible. |
| **Admins publish releases** | Publishing is the reviewed path; the admin's acts are fixes, marked and confirmed afterwards (ADR-0089). |
| **Key binding as its own record** | See Consequences: the read rules and the object they read belong together. |

## The lifecycle review's amendments of 2026-11-18 (accepted 2026-11-19, #429)

The lifecycle review (artifact `E7ysHcU2MxVsF3pWQ644c5`, the plan on PR #397) left four questions
for the operator, who answered them on 2026-11-18. D1 to D3 amend this record; D4 amends ADR-0084
d6. Each was proposed: it records the operator's answer, and the operator accepted the text on
2026-11-19 ("Accept all"). Where a sentence above contradicts an answer, it stays as written,
marked superseded, and the answer below governs. The items marked **[operator batch]** come from
the review's model, which the operator approved with the proposal; they stood as proposed until
the operator confirmed them with the rest of the batch, on 2026-11-19.

- **D1 — The place carries the rules (amends d2, d6; ADR-0001 d5).**
  - An open workspace, a `development` one in progress or not, is development.
  - A `protected` or `frozen` workspace is production for every reader.
  - A published release is production wherever its workspace sits: its members, and an admin
    fix's overlay on them (d6), are held to production rules in an open workspace too.
  - A key's binding, `tip`, `latest` or a pin, only chooses which version the key reads (d6) and
    never relaxes a rule. A binding widened under d7 changes what the key reads, never the rules
    that govern what it reads: a `tip` key in a `protected` workspace reads production content,
    and a `latest` key reads production content from a release in an open workspace.
  - d2 gains one sentence: "production" names a place or a published release, never a binding.
  - **Superseded:** ADR-0001 d5's "everything a key bound to `latest` or a pin reads" as a
    production scope of its own (see that record's amendment of the same day).

- **D2 — A `latest` key on a workspace with no published release (amends d6).**
  - **In a `protected` or `frozen` workspace, refused.** A read whose served workspaces include a
    `protected` or `frozen` one with no published, not withdrawn release whose subtree holds it is
    refused, and nothing is served from it, so a production reader never reads a set no second
    person published. *(Narrowed 2026-11-19 by the operator, O2 below: `universe` is not
    release-governed, and a workspace that holds no approved claim is not refused.)* *(Narrowed again 2026-11-29 by the operator,
    decisions 2 and 3 of 2026-11-29: a public node reached `via: public` is skipped and named
    rather than refused, as ADR-0098 records, and the guardrail-set read is served marked, not
    refused.)* A workspace
    whose every release is withdrawn has none published **[operator batch]**. A pin without an entry for the workspace follows the same rule, since d6
    resolves it as `latest`.
  - **In an open workspace, the tip, marked on every hit.** The key is served the promoted tip,
    never another key's held item, as d6 says, and every hit, not only the answer, is marked as not
    from a release (`binding_fallback: tip` on the hit). A read across several workspaces can then
    mix release members with fallback rows, and each hit says which it is.
  - **The code: `release.none_published`** (409, not retryable; `details.workspace`
    names the first such workspace and `details.binding` the key's binding). The errors page
    groups codes by the subject that refuses: `workspace` for structure and status, `bundle` and
    `import` for imports, `upload` for upload sessions. The act refused here is a key's read
    through its release binding, neither a workspace change nor a cut, so the code opens a
    `release` family. *Rejected:* `workspace.release_refused` with a new reason, since that code
    answers a person's cut and its reasons are the cut's; `access.not_found`, since it would hide
    a fault the doctor must name.
  - **Doctor.** d12's line "`latest` keys served `binding_fallback`" gains its pair: keys refused
    `release.none_published`, by workspace.
  - **A reading for the operator's batch [operator batch].** A read that spans several workspaces,
    one of them `protected` with no published release, is refused whole rather than served
    without that workspace, because a partial answer would look complete. *(Confirmed 2026-11-19,
    and narrowed 2026-11-29 by the operator: the whole-read refusal holds for the workspaces the
    key's own scope serves; a public node outside that scope is skipped and named, decision 2 of
    2026-11-29 in ADR-0098.)*
  - **Superseded:** d6's "No release yet" bullet, for a `protected` or `frozen` workspace.

- **D3 — A candidate has an id, and its label is bound at publish (amends d2, d10; d1 and d12
  follow).**
  - A cut makes a **release candidate** with an internal id the server assigns.
    `workspace.release_proposed` signs the id and the manifest's digest, and no label.
  - The publishing person binds the semantic-version label in the publish act, and
    `workspace.release_ratified` signs it. Only then is the release named
    `<workspace path>@<label>`. A refused candidate keeps its id and never holds a label, so a
    refusal never uses up a label; a published release's label stays unique, immutable and never
    reused (ADR-0026 d1, d10).
  - **What the label promises.** The label promises the manifest, fixed at the cut (d1). The served
    set is the manifest, minus the members that dropped out (d1), plus the marked overlays of
    admin fixes (d6). Every served item can be checked against the manifest the label names: a
    dropped member is named by `degraded`, an overlay by `approver.act: "admin_fix"`.
  - **The major-number check moves to publish (d10).** The proposer still confirms each breaking
    item at the cut. A publish that binds a label not raising the major number over the latest
    published release, for a candidate with a confirmed breaking item, is refused
    `workspace.release_refused`, reason `label_not_major`; the candidate stays `proposed`.
  - **Who reads a candidate [operator batch].** A person's key and a CI service key read a candidate, its manifest
    and members, under staging rules: no second person has published it, so nothing in it is
    production by being in it (D1). A candidate is never a binding for an agent key: no agent
    key's binding names a candidate, and a pin names only a published label.
  - **Surfaces (d12) [operator batch].** A candidate is addressed by its id until it is published:
    `POST /v2/workspaces/{w}/releases` answers the id, `.../releases/{id}/ratify {label}` publishes
    it and binds the label, and `GET .../releases/{id or label}` reads either. The CLI's
    `oml workspaces release publish` takes `--label`.
  - **Superseded:** d2's naming of a release by its label from the cut; d10's "or the proposal is
    refused, reason `label_not_major`"; d12's `{label}` in the routes from proposal to publish.

- **A cut refuses a member whose only verdict is `same_user` (amends d1; ADR-0089 d8)
  [operator batch].** A proposal is refused `workspace.release_refused`, reason
  `same_user_only`, naming each such member, while any member's only approving verdicts are marked
  `same_user`. Such a verdict comes from the author's own person: no cut happens in a user root
  (d4), so outside one it is a fix confirmed under development rules (ADR-0089 d8). A publication
  approves the set, never each item, so without the refusal the next cut would carry into
  production a version no other person judged. The member needs a verdict from another person
  first.

- **The workspace page's stage tabs (amends d12's console; ADR-0083) [operator batch].** The
  workspace page's Releases section shows three tabs, **Drafts · Candidate · Published**, under one
  caption line, **Development / Staging / Production**. Drafts is what a `tip` key reads there;
  Candidate the newest proposed candidate, by its id; Published the latest published release, by
  its label, or "Published, pinned `<label>`" for a pin. Each tab carries the count of keys bound
  to it from d8's consumers read. The captions follow D1, not the binding: in a `protected` or
  `frozen` workspace the Drafts tab is captioned Production, because a `tip` key reads production
  content there. The binding values stay `tip`, `latest` and a pin; the tab names are display
  names, under ADR-0091 d16's rule.

- **Not decided here.** The review's decision 3, its display names, was decided on 2026-11-14 and
  recorded in ADR-0091 d16. Nothing in these amendments is built; the release work builds them
  with this record.

## The operator's decisions of 2026-11-19 (the v0.9.0 release plan)

The release plan for v0.9.0 left nine questions, O1 to O9, for the operator, who answered them on
2026-11-18 and 2026-11-19. O1 accepted the amendments of 2026-11-18 above, every **[operator
batch]** item included. O2, O3, O4, O6 and O7 are this record's, and each records the operator's
decision. Where a sentence above contradicts one, it stays as written, marked superseded, and the
decision below governs. The eight items marked **[operator batch]** were readings this record took
beside a decision, for the operator to confirm or reverse; the operator confirmed all eight on
2026-11-29 (decision 16 at the end of this record), and each now reads **[operator batch;
confirmed 2026-11-29]**.

- **O2 — D2 refuses only a workspace that holds approved content and has no published release
  (amends D2).**
  - **`universe` is not release-governed.** No release is cut there: admins curate it (ADR-0044)
    and no person holds reviewer in it. A release-bound key reads its promoted rows as every key
    reads them, and D2 neither refuses nor marks them. Why: `universe` is `protected`, lies on
    every user root's ancestor chain and is searched by every user-root recall (ADR-0044 d10), so
    D2 as written would refuse every `latest` key's read, and its guardrail load at session start.
  - **A `protected` workspace that holds no approved claim is not refused.** Nothing unpublished
    would be served from it. The test is the workspace's own promoted versions, of any kind; each
    child is judged on its own, as d6 resolves a binding per workspace. A `frozen` workspace that
    holds no approved claim is read the same way **[operator batch; confirmed 2026-11-29]**, since D2 treats the two
    states alike.
  - **What still refuses.** Only a `protected` workspace with approved content and no published,
    not withdrawn release refuses a `latest` read, with `release.none_published`, and a `frozen`
    one with the same reading. D2's whole-read refusal, its doctor line and its code stand.
  - **Superseded:** D2's first bullet, for `universe` and for a workspace that holds no approved
    claim; ADR-0001 d5's sentence citing D2 carries the same note.

- **O3 — A federated source is read at its latest release, for every key (confirms the Amends'
  sentence on ADR-0072 d5, and d15).**
  - The sentence stands as written: a federated source (ADR-0072 d1) is read at its latest
    published, not withdrawn release, whatever the reading key's binding, `tip` keys included.
    The release plan recommended a narrower reading, in which a `tip` key read a source's
    promoted tip as today; the operator chose the sentence as written.
  - **The consequence.** A source with no published release serves nothing through federation, to
    any reader. A source workspace's people must publish a release there before any federated
    reader sees its content. At the upgrade, every trusted source without a published release
    stops serving federated recall until a release is published there.
  - **What the reader gets [operator batch; confirmed 2026-11-29].** Recommended: the source is named in the answer's
    `search.sources` (ADR-0072 d8) with `none_published` and skipped, and the read is served from
    the scope and the other sources. Rejected: refusing the read whole, because the server chooses
    a federated source per query and the key's scope does not name it, so one source without a
    release would fail every federated recall in its tenant. D2's whole-read refusal still holds
    for the workspaces the key's own scope serves.
  - **`universe` as a source **[operator batch; confirmed 2026-11-29]**.** O2 leaves `universe` outside release governance, so where ADR-0072
    d1 makes it a source it is read as today, at its promoted rows.

- **O4 — A reviewed retirement waits for the next cut; only an admin's fix changes a published
  release at once (amends d1; supersedes its "retired").**
  - A retirement written, held and approved like any change takes effect for release-bound keys at
    the next cut, as every promotion does (d5); until then the published release keeps serving the
    member, and the next release's notes list the retirement, as d10's Contents lists every claim
    key retired.
  - Only a demotion, an erasure or an admin's retire fix (ADR-0089 d2, d16) changes a published
    release at once, as a marked overlay: the member is replaced or withheld as d6's table says,
    and, as d6 says beneath that table, the served item is marked `approver.act: "admin_fix"` and
    the release reads `degraded` until a person confirms the fix.
  - Why: under d1 as written a reviewed retirement of a guardrail would loosen production with no
    publish and no alert, past d9's alert on a loosening withdrawal.
  - **Superseded:** d1's "or retired", except for an admin's retire fix.

- **O6 — The release notes are a document the server writes at publish and the publisher's verdict
  promotes (amends d10's storage).**
  - At publish, the server's own identity, the one that authors a revert (ADR-0089 d8), writes the
    notes as the release's document claim `doc/releases/<label>` in the release's workspace
    (ADR-0081). The publisher's verdict promotes it in the same transaction **[operator batch; confirmed 2026-11-29]**. Its author
    is the server and its reviewer the publishing person, so R2 holds **[operator batch; confirmed 2026-11-29]**.
  - Until publish a candidate has no label (D3), so its notes are generated on read and the
    ratifier reads them before publishing **[operator batch; confirmed 2026-11-29]**. The manifest is fixed at the cut (d1), so the notes are
    never a member of the release they describe **[operator batch; confirmed 2026-11-29]**; the next cut lists them like any
    promoted document.
  - A person may edit the notes afterwards. An edit is a held supersession of the document,
    reviewed as any document is in that workspace.

- **O7 — A person's reviewer key on the pinned workspace may move a pin to a newer label (amends
  d7).**
  - A person's reviewer key (`used_by: person`) holding reviewer on a pinned workspace may move
    any key's pin entry for that workspace to a newer published label of it. Two persons already
    vetted that label by cutting and publishing it. The change is journalled `key.binding_set`, as
    d7 says.
  - Why: a team agent key issued by an admin has no issuer person and no own person, so under d7
    as written its pin could never move, and each release would mean a key rotation.
  - Widening a pin to `latest` still needs the admin. Since d7 lets an admin set a binding at
    issuance and never widen one afterwards, the admin does it by issuing a key at `latest`
    **[operator batch; confirmed 2026-11-29]**.
  - Every other widening stays as d7 says.

## Operator decisions of 2026-11-20 (d16, #498 fourth review)

- **A write records the person its key counts as.** The author's person a version records at its
  write is the person the author key counts as: a user key counts as its issuer's person, so a key
  an admin minted in carol's root records the admin's person
  ([ADR-0089](ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md),
  the decision of 2026-11-20, "counts as the issuer"). R2 by person reads both that record and the
  root the author key was issued in, so the `same_user` mark of an ordinary review is unchanged.
- **An inserted key carries no link.** Migration 0064's `api_keys_link_guard` covers inserts: a key
  is inserted with no `linked_user_id` and no `link_pending_user_id`. The ceremony's link of its own
  admin key is admitted only while that key is its tenant's only key, as it is at the ceremony, so
  an admin key no key issued, inserted later beside other keys, never reaches it. What the database still leaves to the serving role, `link_pending_user_id`, a
  key's `hash` and `web_emails.pending_since`, is listed in
  [ADR-0045](ADR-0045-people-sign-in-to-a-user-page-and-an-admin-page-on-the-servers-own-origin.md)'s
  limits table of 2026-11-20.

## Amendment of 2026-11-25: the bootstrap links, and a self-link by possession (amends d16; ADR-0097)

Decided by the operator on 2026-11-25 (the break-glass and key-access questions); recorded in [ADR-0097](ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md).

Links keep their consent: a link takes effect only when its person accepts from their own console
session (ADR-0097 d7). Every admin key belongs to a person, and the bootstrap claim requires one
(ADR-0097 d21). One self-link is admitted in v0.8.6, decided by the operator on 2026-11-25 (ADR-0097 d22): called
under the admin key itself, it names a person and waits on that person's acceptance, so a
one-admin tenant can link its CLI key. Every other link stays console-only with no self-link.

## The operator's decisions of 2026-11-29 (the v0.9.0 build plan)

The v0.9.0 build plan (releases and imports, read at `main` 017145f4) left twenty decisions for the
operator, who accepted every recommendation on 2026-11-29. Each is recorded in the record it
belongs to, marked **decided by the operator, 2026-11-29**, with the alternatives the plan
rejected. This record holds decisions 3, 4, 5, 13, 16 and 20. The others are in
[ADR-0086](ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md)
(1, 15),
[ADR-0098](ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md)
(2),
[ADR-0089](ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)
(6, 7),
[ADR-0084](ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md)
(8, 10, 11, 12, 17),
[ADR-0096](ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md)
(9),
[ADR-0083](ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md)
(14) and
[ADR-0097](ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md)
(19). Decision 18 found that O5 and O9 of the 2026-11-18 release plan are recorded nowhere; the
operator answered both on 2026-11-29, in the note after the decisions. Where a
sentence above contradicts a decision, it stays as written, marked, and the decision below
governs. Nothing here is built; the v0.9.0 lanes build it.

- **Decision 3 — The guardrail-set read is exempt from D2's refusal (amends D2; decided by the
  operator, 2026-11-29).**
  - A `latest` or pinned key whose guardrail set would come from a `protected` or `frozen`
    workspace with approved content and no published release is served that workspace's promoted
    guardrails, each marked `binding_fallback: tip`. The doctor names each such key and workspace,
    beside D2's line of keys refused `release.none_published`.
  - Skills, MCP prompts and resources, the listing, get and recall keep D2's refusal.
  - Why: since #519 (ADR-0037 d9, amended 2026-11-26) a guardrail load that fails lets every tool
    call through, so refusing the load would run the agent with no guardrails. A guardrail only
    narrows what an agent may do, so serving the promoted set is the tighter of the two outcomes.
  - *Rejected:* refusing the guardrail read, which loosens more than serving rules no second
    person published; the hook denying every call on `none_published`, which is the session freeze
    #519 removed.

- **Decision 4 — In a tenant with one person, the admin may issue an agent key at `tip` on any
  workspace (amends d7; decided by the operator, 2026-11-29).**
  - d4 needs two persons to publish, and d7 lets an admin issue an agent key at `tip` outside a user
    root only inside or above an in-progress root. In a tenant with one person, no release can ever
    be published, so under D2 a new agent key on a `protected` workspace with content could never
    be served.
  - While the tenant has exactly one person, the admin may issue an agent key at `tip` on any
    workspace. The key and its `key.binding_set` carry the mark `one_person`, and the doctor warns
    with the key's name for as long as the tenant has one person and the key stays at `tip`. Once a
    second person exists the mark stays on the key, and the doctor line names it as a key to narrow.
  - This mirrors ADR-0097 d10's `sole_admin`: an act a second person would otherwise check is
    taken at once, marked and named.
  - *Rejected:* d7 as written, which leaves production unusable for every new agent key there;
    `tip` for every agent key, which drops d7's staging default for every tenant.

- **Decision 5 — The consumers read and the impact report count the public reach as its own
  bucket (amends d8; ADR-0087 d2; decided by the operator, 2026-11-29).**
  - A publish in a public workspace (ADR-0098) reaches every reading key of the tenant. d8's counts
    and ADR-0087 d2's receiving scopes gain a bucket, `via_public`: the number of the tenant's
    reading keys that read the node only through its public flag, counted by binding as the other
    buckets are. An admin's read names those keys as it names the others.
  - The ratifier is shown the bucket beside the grant counts before publishing.
  - *Rejected:* counting grant scopes only, which understates a tenant-wide widening at the moment
    a person decides it.

- **Decision 13 — The command that drafts the inverse of a release is `restore --to` (amends d11,
  d12; decided by the operator, 2026-11-29).** `oml workspaces restore --to <label>` writes what
  d11 says `revert --to` writes: held supersessions back to that release's text and held
  retirements of keys it did not have, as the calling person's writes, reviewed and cut like any
  change. The console names the act Restore. Why: an admin fix already has a Revert (ADR-0089 d8)
  on the same pages, and the two acts differ in who acts, what they write and whether review comes
  first. *Rejected:* keeping `revert`, which gives two acts one name on one page.

- **Decision 16 — The eight readings of 2026-11-19 are confirmed (decided by the operator,
  2026-11-29).** O2's empty `frozen` workspace, O3's skip-and-name of a source with no release,
  O3's `universe` as a source at its promoted rows, O6's four (the notes promoted in the publish's
  own transaction; the server as author and the publishing person as reviewer; a candidate's notes
  generated on read; the notes never a member of the release they describe) and O7's admin
  widening by issuing a key at `latest`. Each is marked **[operator batch; confirmed 2026-11-29]**
  above.

- **Decision 20 — O3 stands at the upgrade, with a note and a count before it (decided by the
  operator, 2026-11-29).** Every trusted federated source without a published release stops
  serving federated recall at the upgrade to the release that builds d15 and O3, until a release
  is published there. The build adds the change to the upgrade notes
  ([upgrades](../operations/upgrades.md)), and a pre-upgrade count of trusted federation sources
  with approved content and no release to `scripts/ops/read_only_counts.sh`, so an operator knows
  what federated recall a server loses before upgrading. *Rejected:* a grace flag that keeps
  serving sources at their tip, which the operator did not ask for and which would let a source
  with no published release keep reaching readers.

**O5 and O9, asked again and answered.** The release plan of 2026-11-18 (the planning lane's report, which put
O1 to O9 to the coordinator) asked O5 whether recall served `test` claims as hits, which ADR-0086
d1 forbids, and O9 whether v0.9.0 held the release work only, with eleven roadmap issues moved to
Later. Neither was put to the operator with O1 to O4 and O6 to O8. O5 was settled by the
coordinator under ADR-0086 d1 (ADR-0092's note of 2026-11-19; built in v0.8.3, #443), and O9's
moves were made by the triage of 2026-11-27. Both were put to the operator again, who answered on
2026-11-29:

- **O5 — A `test` claim stays out of recall entirely (decided by the operator, 2026-11-29).** It
  is never a hit, a prompt or a resource; `kinds` naming `test` is refused; it gets no postings
  and never counts in the statistics; the catalog still lists it. ADR-0092's note of 2026-11-19
  records the rule, now the operator's decision. *Rejected:* serving tests as hits behind an
  explicit `kinds: test`, which hands an agent the expected answers its suite checks; leaving
  tests out of the catalog too, which hides a workspace's suite from the persons who review it.
- **O9 — v0.9.0 holds the release and import tracks only (decided by the operator, 2026-11-29).**
  Its scope is the sixteen release and import issues and the release-mode export issue of
  ADR-0084's decision 11. The moves of 2026-11-27 are confirmed: the eleven roadmap issues
  (#121 to #125, #138, #142 to #144, #148, #160) left v0.9.0, and #469 and #472 joined it. #419 to
  #421 stay Stretch under ADR-0086's decision 1. The release and binding helpers #427 named,
  unbuilt when #427 closed in v0.8.0, join v0.9.0 and are built with its one SDK regeneration on
  the integration branch, under an issue of their own. *Rejected:* reopening #427, which closed
  with its other half delivered; leaving the helpers to a later release, which ships routes the
  SDKs do not wrap; pulling any of the eleven roadmap issues back into v0.9.0.

## The operator's decisions of 2026-11-30 (v0.9.0 lane A)

The v0.9.0 build's lane A (PR #545) asked five questions on what d10, d12 and d13 leave open, and
the operator answered them on 2026-11-30. This record holds A1, A2, A4 and A5; A3 is in
[ADR-0089](ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md),
with the readings lane A takes to build it. Each is **decided by the operator, 2026-11-30**. Where a
sentence above contradicts one, it stays as written, marked, and the decision below governs.

- **A1 — Proposing a release confirms its breaking items (amends d10's "Confirming breaking
  items"; decided by the operator, 2026-11-30).** The cut computes the breaking items against the
  latest published release, signs the list in `workspace.release_proposed` and shows it in the
  proposal's answer. The proposal is the proposer's confirmation: there is no `confirm_breaking`
  field and no separate act. D3's `label_not_major` at publish reads the signed list. *Rejected:*
  a `confirm_breaking` field the proposer must repeat, which adds a step that confirms nothing the
  signed list does not.
- **A2 — The admin release read is a journalled `memory.admin_read` with a reason, and needs no
  investigation (amends d13; ADR-0089 d10; decided by the operator, 2026-11-30).** d13's admin
  view (`GET /v2/admin/releases`, `GET /v2/admin/releases/{id or label}`) journals each answer as
  the existing `memory.admin_read` event, naming the releases it served (`release_ids`) and the
  admin's required reason, stored in clear and scanned as a fix's reason is. It needs no open
  investigation, because it reads manifests, digests, gate records and overlays, never claim
  text; ADR-0089 d10's investigation still governs every read of claim text. *Rejected:* a new
  event type, which duplicates the admin-read record; requiring an investigation, which d10 ties
  to claim text.
- **A4 — `GET /v2/review/releases` and `GET /v2/review/withdrawals` are built with #417's To do
  groups (decided by the operator, 2026-11-30).** The routes serve ADR-0083 d11's groups Releases
  to ratify and Withdrawal alerts and are built beside them, not with the release write side.
- **A5 — Lane A's other readings are accepted (decided by the operator, 2026-11-30).**
  - Gate 1's refusal reason is `scan` (`workspace.release_refused`).
  - A candidate, and a refused one, is readable by person and service keys only (D3); an agent key
    reads published and withdrawn releases.
  - A release response names no person: it carries key ids and the states, never the proposer's,
    publisher's or withdrawer's person.
  - `same_user_only` reads the tip approval's `same_user`: a member whose served version was
    approved `same_user` is refused at the cut.
  - An empty cut, a subtree with no promoted tip, is allowed; it publishes an empty manifest.

## The operator's decisions of 2026-11-30 (the read path's build)

The read path's build (lane B of v0.9.0) put five questions to the operator, who answered them on
2026-11-30. Each is recorded here, marked **decided by the operator, 2026-11-30**, before the code
that takes it. Where a sentence above contradicts one, it stays as written and the decision below
governs.

- **B1 — The federation and `as_of` port-contract suites publish a release on each source and
  issue their fixture keys at `tip` (applies O3; decided by the operator, 2026-11-30).**
  - O3 reads every federated source at its latest published release, `tip` keys included, so a
    suite that seeds a source and federates from it without a release reads nothing from it. The
    suites meet O3 as written: each source is cut and published with #414's verbs (one person
    proposes, another publishes), and the fixture keys are issued at `tip`, so the scope read
    under test is the tip it was written against.
  - Both suites run on PostgreSQL and on the in-memory store, as every port-contract suite does.
  - A suite adds `a_latest_key_reads_the_published_member_not_the_newer_tip`: a `latest` key reads
    the member a release published, not a newer promoted tip of the same claim.
  - *Rejected:* exempting the suites' sources from O3, which tests a rule the server does not
    follow; issuing the fixture keys at `latest`, which would change what the scope half of each
    suite asserts.

- **B2 — A released workspace's members are filtered on the store side, before `LIMIT` (applies
  ADR-0030 d2 and the Consequences' join; decided by the operator, 2026-11-30).**
  - A read that serves a released workspace sends the store its members' ids with its node list,
    and the store statement admits a row on such a node only when its id is a member, before its
    own `LIMIT`, its cursor and any statistic it scores with. The listing pages members as it pages
    tips, under the same cursor.
  - The cost is unmeasured and gets a row in the bottleneck register (the limits page's "Not
    measured yet").
  - *Rejected:* appending the members to the listing's first page after the other workspaces'
    tips, which breaks the page size and the cursor and serves no member past the first page.

- **B3 — A pin applies from the entry on the nearest pinned ancestor (reads d5 and d6; decided by
  the operator, 2026-11-30).** A workspace with no pin entry of its own reads through the entry of
  its nearest ancestor that has one, which `Binding::pin_for` computes over the workspace's
  ancestry; a workspace with none on its path reads as `latest`. *Rejected:* an exact-node match
  only, which leaves every child of a pinned workspace unpinned.

- **B4 — "A tenant with one person" counts the tenant's user roots (reads decision 4; decided by
  the operator, 2026-11-30).** A person holds exactly one user root (ADR-0044 d2), so the count of
  user roots below `universe` is the count of persons decision 4 reads. *Rejected:* counting
  person keys, which counts a person with two keys twice and a person whose keys are revoked not
  at all.

- **B5 — A public node reached through a grant outside the recall's scope counts as public reach,
  and federated rows still count in BM25's statistics at the tip (reads decision 2 and O3;
  decided by the operator, 2026-11-30).**
  - A public node (ADR-0098) that a recall reaches outside the node list its scope serves is
    resolved as public reach under decision 2 even when one of the key's grants also covers it:
    with no published release it is skipped and named `none_published`, and it never refuses the
    whole read.
  - A federated source's rows count in the reference statistics BM25 scores with (ADR-0072 d4,
    d5) at the source's promoted tip, though its hits are served from its latest release under
    O3. The statistics are taken once, before any selection, over the reference set; resolving
    them per release would read each release's members before scoring. The cost and the skew
    get a row in the bottleneck register.
  - *Rejected:* resolving such a node by the grant, as the key's own scope, which lets one public
    workspace with no release refuse every recall of a key that also holds a grant on it;
    statistics per release, which adds a members read per source to every federated recall.

## The operator's decisions of 2026-11-30 (the read path's second report, and lane A's)

Lane B's second report on PR #546 and lane A's on PR #545 put six more questions, which the
operator answered on 2026-11-30. Each is recorded here, marked **decided by the operator,
2026-11-30**, before the code that takes it.

- **B6 — A release-bound key's `history` export stays as it is today (decided by the operator,
  2026-11-30).** `--history` exports the subtree's approved versions under the key's grants
  whatever the key's binding, as it did before bindings. Release-mode export, the default outside
  a user root, is #543's (ADR-0084 d2, d8). *Rejected:* filtering a `history` export by the
  binding, which gives one mode two meanings.
- **B7 — Fixture keys are person keys at `tip`, and agent keys at `tip` only inside in-progress
  workspaces (applies d7; decided by the operator, 2026-11-30).** A suite's fixture that needs a
  `tip` agent key scopes it to an in-progress workspace, as d7 lets an admin issue one; a fixture
  that needs a key outside in-progress is a person key or a `latest` key. *Rejected:* `tip` agent
  keys outside in-progress in the fixtures, which tests a state the doctor names as a fault
  (`binding.tip_agent_key`).
- **B8 — A released workspace's members count in BM25's statistics through the by-id channel, and
  its tips do not; federated sources stay at the tip (reads B2 and B5; decided by the operator,
  2026-11-30).** The reference statistics of a recall that serves a released workspace count the
  members the store admits by id (B2), not that workspace's newer tips. A federated source's rows
  still count at its promoted tip (B5). *Rejected:* counting the tips, which scores a member
  against text no `latest` key reads.
- **B9 — `recall_events.release_id` records the scope node's release, or else the single release
  that served the read (decided by the operator, 2026-11-30).** It is null when several releases
  served the read, and for a federated source's hits. *Rejected:* an array of release ids, which
  the join that reads the column does not need.
- **B10 — The `degraded` count covers members an admin's edit fix overlays (reads O4 and ADR-0089
  d5; decided by the operator, 2026-11-30).** A member whose served version an admin edit overlays
  reads `degraded`, as a member a retire fix removes does.
- **A8 — O6's notes document written at publish is follow-up #551 (decided by the operator,
  2026-11-30).** v0.9.0 serves a release's notes generated on read (O6's third reading); the
  `doc/releases/<label>` document the publisher's verdict promotes in the publish's transaction is
  built under #551. *Rejected:* holding the publish until the document is built.

## The operator's decisions of 2026-11-30 (lane C's report, PR #553)

This record holds C2 and C4 of lane C's report on PR #553, each **decided by the operator,
2026-11-30**; C1, C3 and C5 are ADR-0084's.

- **C2 — The console's release acts are honoured from a linked key on the routes PR #553 lists
  (amends d16's list; #417; decided by the operator, 2026-11-30).** `OML-Acting-Key` is honoured,
  beside the session's capacity credential, on `GET /v2/review/releases`,
  `GET /v2/review/withdrawals`, `GET /v2/workspaces/{workspace}/releases`,
  `GET /v2/workspaces/{workspace}/releases/{release}`, `GET /v2/workspaces/{workspace}/consumers`,
  `POST /v2/workspaces/{workspace}/releases`, `POST /v2/workspaces/{workspace}/releases/{release}/ratify`,
  `.../withdraw`, `.../acknowledge` and `POST /v2/workspaces/{workspace}/restore`, beside d16's four. Each
  is a person's act, so R2 by person still reads the linked key's accepted link alone. The
  independent review of the bulk checks the list against the console acts that use it.
- **C4 — To do's unreleased rows are served as `unreleased[]` inside `GET /v2/review/releases`
  (A4; decision 14 of 2026-11-29; decided by the operator, 2026-11-30).** The Approved, not in a
  release group reads them there, with no route of its own. *Rejected:* a third review route for
  one group.

## Readings of the review fix round, 2026-12-01 (lane F1), decided by the operator, 2026-12-01

Lane F1 marked these readings for the operator on PR #558 (findings read-5, read-7, read-2,
read-4 and read-9), and the operator accepted them on 2026-12-01 (F1-3): each is **decided by the
operator, 2026-12-01**. An item served from a withdrawn release keeps the mark `withdrawn: true`.

- **A binding change is classed per node by what is served before and after (d7, B3).** An
  added pin entry on a node whose nearest pinned ancestor already pins it replaces that pin there;
  it narrows when the release it names was cut no later than the one the node read before (the
  ancestor's pinned release, or else the node's latest), and widens otherwise, or when the two
  cannot be compared. An admin's widening is refused `admin_widens`. *Rejected:* every added entry
  narrowing, which lets an admin widen a key as an at-once narrowing act.
- **A pin names a published label; a withdrawn one is kept, never newly pinned (D3, d6, O7).** A
  pin a key already holds keeps its withdrawn label, served with each item marked
  `withdrawn: true`; issuance, a person's change and an O7 move to a withdrawn label are refused
  `pin_unpublished`.
- **Nested releases never mix (d6, B3).** A member is served only in a workspace its own release
  resolved to: a child's own release or pin governs the child, and an ancestor's members there are
  not served beside it.
- **At an instant a released workspace serves nothing (ADR-0059 d15, d18).** Recall at `as_of`
  serves a release-bound key nothing from a released workspace, as the listing already did (B2).
- **The doctor names keys on d12's lines.** `binding.pin_withdrawn` names each key pinned to a
  withdrawn release, `binding.guardrail_fallback` each key and workspace decision 3 served, apart
  from D2's `binding.fallback`, and `binding.one_person_key` each `one_person` key still at `tip`,
  as one to narrow once the tenant has a second person; `oml_key_bindings{binding}` is registered.

## Readings of the v0.9.0 review's fix round (2026-12-01), decided by the operator, 2026-12-01

The independent review of PR #557 found places where the text above is silent. Each reading below
was taken to fix a finding and marked for the operator on PR #559; the operator accepted every one
on 2026-12-01 (F2-1): each is **decided by the operator, 2026-12-01**.

- **F1 — `restore --to` is all or nothing (d11, decision 13; findings write-1, console-6).** Each
  supersession re-sends the release version's kind, a guardrail's severity and rule, the kind's
  object, the title, format, anchor and valid time with its text, so a guardrail, skill, document
  or test member restores as written. Every write is planned after one head read and committed in
  one transaction: one refused write (a frozen workspace, a node the key may not write) refuses the
  restore and writes none. Three keys are skipped and named, with `reason`: a tip that is not
  promoted (`not_promoted`), a release version since erased (`erased`), and a key of a vocabulary
  kind the release did not have (`vocabulary`), since a term, mapping or vocabulary release is never
  retired (ADR-0025 d12). *Rejected:* writing each in its own commit and stopping at the first
  refusal, which leaves earlier writes held and unnamed.
- **F2 — The Releases view's place is read as the linked key; one release's read leaves the list
  (d16, C2; findings console-1, console-3).** d16 says a route joins `OML-Acting-Key`'s list with
  the console act that uses it, and C2's list is checked against the console. The Releases view
  draws a workspace it reads, so `GET /v2/workspaces/{workspace}` joins the list, and with `as` the
  view reads its place as the linked key: a shared workspace only that key reads opens and its acts
  run. `GET /v2/workspaces/{workspace}/releases/{release}` leaves the list, since no console view
  reads one release; it joins again with the view that does. *Rejected:* drawing the view from the
  releases read alone, which loses the place's status that captions the tabs.
- **F3 — `binding.tip_agent_key` names a key once its scope has a published release (d7, d12;
  finding docs-4).** d7's doctor line names "every key on `tip` whose scope node is outside any
  in-progress root and has a published release"; the build had dropped the last clause, so every
  agent key migration 0081 left at `tip` was named at the upgrade, and narrowing one there to
  `latest` refuses its reads with `release.none_published` until a release exists. The doctor now
  counts a live agent or service key at `tip`, outside a user root and every in-progress audience,
  whose default workspace, or else one of whose grant nodes, has a published release, the
  `one_person` keys of decision 4 included. Such a key is named as soon as narrowing it is safe.
  *(Amended 2026-12-01 in fix round 2, finding client-new-2: one released scope node is not
  enough, since narrowing then refuses the reads in an unreleased protected one. The doctor names
  the key once a node it reads has a published release and every `protected` or `frozen` node it
  reads with approved content, its default workspace and each node its grants reach, has one, its
  own or an ancestor's.)*
  *Rejected:* counting only keys issued after the upgrade, which needs a mark on every earlier
  key and would never name an old key whose workspace has since published; and counting only keys
  set to `tip` explicitly, which would never name the old keys d7's line exists for.
- **F4 — A tenant whose admin holds no user root has one person (decision 4, B4; finding docs-8).**
  B4 counts the tenant's user roots. A tenant bootstrapped with one admin person whose keys were
  issued without `--user` has none, and so counted no person and could issue no `tip` agent key.
  With no user root, the count reads the admin record instead: one person while the tenant is
  `sole_admin` (it has never had two live admin persons, ADR-0097 d10), else more than one.
  *Rejected:* treating zero as one always, which admits a `tip` key in a tenant whose two admin
  persons hold no user root.
- **F5 — A release fix's revert signs whether it loosens (ADR-0089 d6, A6; finding write-10).** A
  revert returns `latest` to what it served before the fix, which can lack a guardrail the release
  served until then. Both reverts compute d6's `loosens_guardrail` between the release `latest`
  serves before and after the revert, and sign it on `workspace.release_repointed` (the end of a
  re-point), `workspace.release_reinstated` and `admin.fix_reverted`. A revert is a person's act
  that restores what a person's publish chose, so it raises no acknowledgement of its own.
  *Rejected:* signing `false` always, which hides a loosening from the journal.
- **F6 — An act ends the re-point it replaces (ADR-0089 A6; finding write-4).** A6 settles an open
  re-point's fix `superseded` when a person's publish ends it. A second re-point, and a withdrawal
  of the release a re-point serves, end it the same way: its unconfirmed fix is settled `superseded`
  in that act's own commit, naming the fix that replaced it or the withdrawn release. A withdraw
  fix's revert is refused `admin.fix_superseded` only when a re-point was set after the fix, never
  for one set before it, which leaves `latest` where the fix found it (finding write-3).
- **F7 — The label checks read two baselines (D3; finding write-8).** A label rises above every
  label the workspace ever bound, withdrawn ones included (`label_taken`), since a label is never
  reused. A breaking candidate's major number rises above the latest published release's, the
  release its breaking items were computed against (`label_not_major`), not a withdrawn one's.
  `withdraw` and `acknowledge` address a published release by its id or its label, as `ReleaseRef`
  says (finding write-6). The release acts the console sends, ratify, withdraw, acknowledge and
  restore, claim the request's `Idempotency-Key` when one is sent, as the cut does, so a form sent
  twice acts once (ADR-0070 d5; finding console-5); a client that sends none acts at once, as
  before. A candidate names each breaking item its cut confirmed (A1; finding console-4).

## The operator's decision of 2026-12-01 after the re-review (fix round 2)

The re-review of the fix round (finding client-new-1) found that decision 4's one-person rule
leaves no way through for the common single-operator server: one admin person plus people who
signed up, each with a user root, so B4 counts more than one person. A new agent key there is
refused `tip_outside_in_progress` at `tip`, and refused `release.none_published` at `latest`,
since no second person reviews the protected workspace to publish a release. The operator decided
R1 on 2026-12-01; it is **decided by the operator, 2026-12-01**.

- **R1 — An admin, or a person who reviews in a workspace, reads its tip and may issue an agent key
  at `tip` on it, marked (amends d7, D2 and decision 4; decided by the operator, 2026-12-01).**
  - **(a) Reads.** A key used by a person (`used_by: person`) whose person is an admin person, or
    holds reviewer on the workspace through a live person's key of theirs, reads that workspace's
    promoted tip, whether or not it has a published release, never another key's held item, each
    hit marked `binding_fallback: tip`. D2 does not refuse such a key there.
  - **(b) Issuance.** An admin key, or a key whose person is an admin person or holds reviewer on
    the key's scope node (its default workspace), may issue an agent or service key at `tip` scoped
    to that workspace, release or not. No person count is needed. The key and its
    `key.binding_set` carry the mark `reviewer_tip`, and the doctor's `binding.reviewer_tip_key`
    warns with the key's id for as long as it stays at `tip`, as a key to narrow once the
    workspace has a published release.
  - Decision 4's one-person rule stays as an additional path, marked `one_person` as before; an
    issuance that decision 4 admits is marked `one_person` and not `reviewer_tip`. An issuance
    inside or above an in-progress root is marked neither, as d7 says.
  - **Cost.** A reviewer can hand agents unreleased content that the same reviewer can approve, so
    on such a key the release no longer stands between one person's approval and the agents'
    reads. The mark and the doctor line keep that visible, and an admin narrows the key once a
    release exists.
  - **The build's four readings, decided by the operator, 2026-12-01.** (1) The mark on reads applies to a
    release-bound person's key (`latest` or a pin): a person's key at `tip` reads the tip already
    and its hits are not marked, since nothing falls back. (2) "Reviews in that workspace" is read
    as d4 and decision 4 read a person: the person a live person's key counts as (ADR-0097 d12),
    holding reviewer effective access on the workspace or an ancestor. (3) A federated source stays
    at its latest release for every key, as O3 says: R1 governs the key's own scope and public
    reach only. (4) d7's refusal `tip_outside_in_progress` is now reached only by an admin key's
    issuance of a key with no scope node. An admin key always qualifies under R1(b), and no path
    issues an operator key. Every other agent key at `tip` outside an in-progress audience is
    admitted, marked `reviewer_tip` or `one_person`.
  - *Rejected:* counting persons by their reviewer keys rather than their user roots, which still
    refuses the one admin who reviews alone; `tip` for every agent key an admin issues, unmarked,
    which drops d7's staging default and its doctor line.

## The operator's decision of 2026-12-01 in fix round 3

The re-review of fix round 2 (finding r2-new-7) found that R1(b)'s mark stays on a key for its life
whatever later happens to its issuer, so an agent key an admin issued at `tip` keeps reading the
unreleased tip after that admin is disabled or loses the flag. The operator decided R4 on
2026-12-01; it is **decided by the operator, 2026-12-01**. It differs from the re-review's
recommendation, which kept the mark for life as `one_person` is kept.

- **R4 — A `reviewer_tip` key reads as `latest` once its issuer's person no longer qualifies
  (amends R1(b); decided by the operator, 2026-12-01).** An agent or service key marked
  `reviewer_tip` and still at `tip` reads through `latest` while the person its issuer counted as
  at issuance (`issuer_person`) is neither an admin person nor holds reviewer on the key's default
  workspace or an ancestor, as R1's readings (2) read a person. A disabled person qualifies
  through neither, and neither does a removed admin person. The check runs on every read, from that
  person's standing read when the key authenticates, which no stored snapshot replaces. Every item
  served to such a key is marked `reviewer_tip_lapsed: true`, beside `binding_fallback` and
  `withdrawn`, and the doctor's `binding.reviewer_tip_lapsed` warns naming each such key; such a
  key leaves `binding.reviewer_tip_key`, since it no longer reads at `tip`. The stored binding
  stays `tip` with its mark: the key reads at `tip` again if its issuer's person qualifies again,
  and an admin narrows it with `oml keys bind <key> latest` to end it.
  - **Cost.** Agents can lose tip access without warning when their issuer loses standing: a key
    reading a protected workspace with approved content and no published release is refused
    `release.none_published` from the next read, and one whose workspace has a release reads the
    release, which may be older than the tip it read until then. The doctor line names the key,
    and nothing warns the key's holder before the read.
  - *Rejected:* the mark for life, the re-review's recommendation, which keeps the unreleased tip
    flowing to agents after the person whose standing let it through has lost that standing; and
    revoking the key, which ends reads that `latest` still serves.
- **The build's readings, decided by the operator, 2026-12-01.** The operator accepted all four on
  2026-12-01; each is **decided by the operator, 2026-12-01**.
  - (1) An issuer that counted as no person at issuance (`issuer_person` empty, a key issued before
    v0.8.6 or by an admin key with no person) never qualifies, so its `reviewer_tip` key reads as
    `latest`; ADR-0097 links every admin key to a person, so only such keys meet it.
  - (2) "Removed" is read as an admin person's removal, which takes the person out of the admin
    persons. A non-admin person's allowlist entry removed leaves their keys untouched (ADR-0045 d2),
    so a reviewer key they still hold keeps them qualifying until it is revoked or denied there.
    *Rejected:* treating a person with no allowlist entry as removed, which would also disqualify
    every person whose user root came from a key issued with `--user` and never had an entry.
  - (3) R1(a)'s reads and R1(b)'s issuance read a person the same way (finding r2-new-3): a
    disabled admin person is no admin person there, and a disabled person's reviewer key qualifies
    them nowhere; a suspended reviewer key counts as no reviewer key, as a revoked or expired one.
  - (4) R1(a)'s reads are counted apart from D2's fallbacks (finding r2-new-5): such a read is
    marked `binding_fallback: tip` on its items as R1 says, but counts in
    `oml_binding_reviewer_tip_total` and the doctor's info line `binding.reviewer_tip_reads`, and
    never in `oml_binding_fallback_total` or the warning `binding.fallback`, whose advice to publish
    a release or narrow the key does not apply to a read R1 grants.

## The operator's decisions of 2026-12-01 in fix round 4

The re-review of fix round 3 found that R1(b) still admitted an admin key that counts as no person
(finding r3-new-5), though R4's reading (1) makes such an issuer's key read as `latest` from its
first read. The operator decided on 2026-12-01 that the issuance refuses it; it is **decided by the
operator, 2026-12-01**.

- **R6 — R1(b) issues only from an issuer whose person qualifies (amends R1(b) and R1's reading (4);
  decided by the operator, 2026-12-01).** An issuance of an agent or service key at `tip` under
  R1(b) admits the issuing key only when the person it counts as (ADR-0097 d12) passes the test R4
  applies on every read: a live admin person, or a person holding reviewer on the key's scope node
  or an ancestor, and not disabled. An admin key that counts as no person no longer qualifies by its
  role. It is refused `request.validation`, `details.reason: tip_outside_in_progress`, with a message
  naming the key as counting as no person, and nothing is issued. R1's reading (4) holds with that
  exception: such an admin key, and an issuer whose person does not qualify, reach the refusal too.
  - **Cost.** An operator whose admin key is not yet linked to a person runs
    `oml keys link-self --person <name> --reason <why>` (ADR-0097 d22) before issuing an agent key at `tip`; until
    then the issuance is refused, rather than answered with a key that reads as `latest` at once.
  - *Rejected:* issuing the key and letting R4 lapse it on its first read, which answers success for
    a key that never reads at `tip` and leaves the doctor to report it at once.
- **r3-new-4 is deferred to v0.9.1 by the operator, 2026-12-01:** a disabled person's linked tenant keys, and a release-bound person's key's test run against the tip, stay as they are until then.

## The operator's decision of 2026-12-03: a disabled person's linked keys (r3-new-4; #563)

Decided by the operator on 2026-12-03, answering r3-new-4, which fix round 4 deferred. It is
**decided by the operator, 2026-12-03**, and is not the recommendation, which was to suspend the
keys as ADR-0097 does for admin keys.

- **R7 — A tenant key linked to a disabled person reads as `latest` (amends d7, R1 and R4).** A key
  that is not a user key and whose link to a person has been accepted (ADR-0085 d16) reads through
  `latest` while that person is disabled, whatever its stored binding at `tip`: it keeps working
  and loses the tip, as R4 has a lapsed `reviewer_tip` key do. The check runs on every request from
  the person's disabled state read then, so enabling the person gives the tip back; the stored
  binding is not changed. A pinned key keeps its pins, which are not the tip.
  - **Readings, taken by the build and recorded here before the code.** (1) Every item served
    to such a key is marked `reviewer_tip_lapsed: true`, the mark R4 already serves, and the
    doctor's `binding.reviewer_tip_lapsed` names the key, so no new field or line is added.
    (2) Such a key runs no test run against the tip, whatever its binding: `against` is refused
    naming `person_disabled`, as an agent key's tip run outside an in-progress workspace is
    refused `agent_not_at_tip` (ADR-0086 d2). (3) A user key under the person's own root is
    already cut off by the disable (ADR-0068 d8) and is not read here.
  - **Cost.** A linked tenant key's request reads its person's root and disabled state, two store
    reads that only linked keys pay. *Superseded by the note of 2026-12-04 below (#587):* the
    store reads the state with the key, at no call more.
  - *Rejected:* suspending the keys, the recommendation, which ends reads that `latest` still
    serves.
  - *Amended 2026-12-05 by R8 below (#603):* a key re-linked to a successor reads and reviews as
    that successor from the re-link's seq.

## The operator's decision of 2026-12-03 (the workspace brief)

The review of PR #572 (finding pr572-1) found that the workspace brief, served by the workspace
read, `oml_workspace` and the session-start hook, admitted its members by read access alone, so a
`latest` or pinned key read tips outside its release. The operator decided on 2026-12-03; it is
**decided by the operator, 2026-12-03**.

- **B11 — The workspace brief reads the manifest member by member (amends d6's "What reads the
  manifest").** A `latest` or pinned key's brief resolves each member's workspace under its binding,
  as recall does: a released workspace serves the version of the member's claim its release
  serves, an admin fix's overlay in its place, and nothing where the release holds none; an open
  workspace with no published release serves the promoted tip, marked `binding_fallback: tip`; a
  public node outside the key's scope with none is skipped and named `none_published` in
  `brief.skipped`. A `tip` key, a `reviewer_tip` key and R1(a)'s person keys read the tip brief.
  - **Refused, not omitted.** Where a member lies in a `protected` or `frozen` workspace of the
    key's own scope with approved content and no published release, the whole workspace read is
    refused `release.none_published`, as D2 refuses recall there. A brief with no such member
    refuses nothing. *Rejected:* serving the workspace's structure with the brief left out and
    marked, which gives the one read two answers to the same state.
  - **A superseded edge.** A brief edge names a version; for a release-bound key it serves the
    release's version of that claim even after a newer version superseded the one the edge names,
    since the release is that key's view of the claim. A `tip` key's brief drops it, as before.
  - **Metadata is outside the binding.** The claim keys, ids and version numbers of versions a
    key's release does not hold may reach it in the events tail, the claim and brief edge listings
    and a write's `similar` list; never their text or title. The commitments page states that
    bound.
  - **Two text bounds beside it (decided by the operator, 2026-12-03; finding r578-1).** A
    release's notes (d10) show the line diffs between published releases to any key that reads
    the workspace, and a candidate's to the person and service keys D3 admits; a `history`
    export (B6) is a person's act and carries every approved version whatever the key's binding.
    Both stay as built, and the commitments page names both as bounds.

## Readings of 2026-12-03 for #551 (N4 to N7), taken autonomously overnight, for operator confirmation

The operator said on 2026-12-03, about 22:00, "Do things as autonomously as possible over this night".
O6 and A8 leave four things open for the notes document written at publish. The readings below were
taken that night as the conservative ones, and each is **taken autonomously overnight, for operator
confirmation**. The build of #551 follows them. N4 and N5 were confirmed by the operator on
2026-12-05; N6 and N7 still wait.

- **N4 — A frozen workspace gets no notes document (reads O6 beside ADR-0009 d5).** Confirmed by the operator on 2026-12-05. A publish
  in a `frozen` workspace writes no `doc/releases/<label>` document, and its notes stay generated on
  read, as A8's v0.9.0 serves them. The freeze refuses a new claim write there, and the server's own
  identity takes no exception to it.
  - *Rejected:* writing the notes as a server act outside the freeze, the lane's recommendation, which
    opens a write path a frozen workspace refuses everyone else.
- **N5 — A taken `doc/releases/<label>` key refuses the publish (reads O6).** Confirmed by the operator on 2026-12-05. When a held or approved
  version already holds `doc/releases/<label>` in the release's workspace, the publish is refused
  `release.notes_key_taken` (409, `details`: `workspace`, `claim_key`), nothing is written and the
  candidate stays `proposed`. A key whose every version is rejected, demoted or erased is released
  (ADR-0089 d16, O8 of 2026-11-19), and the notes continue its numbering. The refusals since the
  process started are the doctor's `release.notes_key_taken` line.
  - *Rejected:* superseding the key's tip, the lane's recommendation, which replaces what a person
    wrote with no review of that replacement.
- **N6 — The notes body (reads d10 and O6).** Markdown: a level-1 heading `Release <label>`, then one
  line per note item, in the notes' order: `added`, `changed` or `removed` (a retired or dropped key),
  the claim key, and the version (the new version for an added or changed key, the baseline's for a
  removed one). The document's title is the heading's text. Line diffs, reviewer kinds and gate records
  stay generated on read (`GET .../releases/{label}`).
- **N7 — A release's notes document is never retired by a restore, nor counted unreleased (reads
  O6 beside decision 13 and decision 14 of 2026-11-29).** A restore to a label skips the notes
  document of every release that bound a label, named `release_notes`, since that release stays
  listed; and the "approved, not in a release" count leaves such a document out, since a cut made to
  carry it would write notes of its own. The next cut still lists it like any promoted document.
  - *Rejected:* retiring it like any key the release lacks, which proposes to retire the notes of the
    very release restored to; and counting it, which lists every published workspace again at once.
- **How it is written (O6, as built).** In the publish's one commit, after `workspace.release_ratified`:
  the tenant's reserved server key's `key.issued` and `key.revoked` the first time (ADR-0089 d17 c5),
  the document's `submission.remember` by that key (`provenance: release_notes`, `release_id`), the
  publisher's `review.approve`, and `lifecycle.promote`. Its author is the server and its reviewer the
  publishing person, so R2 holds.

## Note of 2026-12-03: the personal Keys page widens and narrows a key's binding (#549; taken autonomously overnight, for operator confirmation)

Taken autonomously overnight on 2026-12-03, for operator confirmation (the operator's "Do things
as autonomously as possible over this night", reading N2). d7 lets the key's issuer or its own
person widen a binding; the console offered no way to. #549 adds one to the Personal Keys page.

- **What the page shows.** Each key's row names what it reads: tip, latest, or its pins. The key
  listing, `GET /v2/keys`, serves each key's `binding` and `issued_by` (the issuing key's id), read
  off the key row the listing already reads, so the page spends no call on them.
- **Who acts.** The act is `POST /v2/keys/{key}/binding`, run as the `<user>-web` session key when
  that key issued the key, and as `<user>-review` otherwise, the person's key that d7 lets widen.
  It is a person's act: no `admin.act`, and no reason is asked.
- **The form.** A key's **Reads** link opens the form: tip, latest, or a pin. A pin is chosen from
  a select of the published labels of each workspace the key is granted, read when the form
  opens; no label is typed. A key on no granted workspace with a published release offers no pin.
- **Confirmation.** A change that is not plainly a narrowing (tip to latest, tip to a pin, latest
  to a pin) is shown first as a confirmation that names the old and the new binding. A move between
  pins is confirmed, since the page does not order labels. The API classifies and refuses as d7
  says; the page decides nothing the API does not.
- **Rejected alternative.** A typed `workspace=label` pin, as the admin narrowing form takes: a
  label no published release holds is refused only after the post.

## Note of 2026-12-04: R7's person state is read with the key (#587)

A build note, no new decision: R7's reading stands, and where it is read moves. The key read that
loads `linked_user` also reads whether that root's person is disabled, and the key record carries
it as `linked_person_disabled`, never stored. Resolving a key by its value, by id or in a listing
therefore costs no store call more than before R7, and the doctor's `binding.reviewer_tip_lapsed`
reads the flag off the one read of the tenant's reading keys. On PostgreSQL the key is resolved
by its hash before the tenant is set, when row security hides the person's root and entry, so a
linked tenant key's state is read again under its tenant inside the same store call.

## Readings of 2026-12-04 for the review of #594 (N14, and N7's exemption), taken autonomously overnight, for operator confirmation

The operator said on 2026-12-03 "Do things as autonomously as possible over this night". The review of
#594 found two paths R7 left open (read-1, read-2) and an exemption of N7 wider than its reason
(export-6). The readings below were taken that night as the conservative ones, and each is **taken
autonomously overnight, for operator confirmation**.

- **N14 — A key linked to a disabled person reads as `latest`: published releases, and the marked
  tip fallback in an open workspace with no published release (reads R7 beside B6 and D3).** R7 has
  such a key keep working and lose the tip. Three reads still served tips no release
  holds, and each now refuses naming `person_disabled` (`request.validation`, `details.field` the
  field refused):
  - a `history` export, and a copy import in `history` mode, which carry every approved version
    (`mode`); B6 stays as it is for a person who is not disabled;
  - a candidate release's read, its notes' line diffs of member bodies included, and its impact
    report (`release`, `candidate`); the release listing leaves its candidates out, as it does
    for an agent key (D3);
  - a test run against a candidate (`against`), beside R7's refusal of a tip run.

  A `release` export, a published or withdrawn release's read and a run against `release:<label>`
  are unchanged. Enabling the person gives every read back, as R7 does.
  - *Rejected:* serving the export in `release` mode in place of `history`, which answers a request
    with a bundle the request did not ask for; and answering the candidate as absent, as an agent
    key is answered, which tells a key that read it yesterday it never existed.
  - *Amended 2026-12-05 by R8 below (#603):* a key re-linked to a successor reads and reviews as
    that successor from the re-link's seq.
- **N7's exemption names the server's document (amends N7).** A restore, and the "approved, not in
  a release" count, exempt a `doc/releases/<label>` tip only when the server's reserved key wrote it
  (ADR-0089 d17 c5), the notes document O6 writes. A person's claim at that key, written in a
  frozen workspace where N4 writes no notes or superseding the server's document later, is restored
  and counted like any other claim.
  - *Rejected:* recording the notes document's id on its release, which adds a column for a
    property the version's author already carries.

## Note of 2026-12-04: the Keys page's binding form, after review round 1 of #594 (console-2, -3, -4, -7; taken autonomously overnight, for operator confirmation)

Taken autonomously overnight on 2026-12-04, for operator confirmation (the operator's "Do things
as autonomously as possible over this night"). It amends the note of 2026-12-03 (#549).

- **An unreported binding is unknown (console-2).** A key the listing serves with no `binding` (a
  server before v0.9.0) reads as unknown, never as `tip`: its row says the binding is not reported,
  it offers no **Reads** link, and a change to it is refused by name (`binding_unknown`) before any
  post. *Rejected:* reading it as `tip`, which let a widening pass as a narrowing with no
  confirmation.
- **The expected binding (console-3).** `POST /v2/keys/{key}/binding` takes an optional
  `expected`, the binding the caller showed. Read after the chain head, as the change is classed, a
  key whose binding differs is refused `request.validation`, `details.field: binding`,
  `details.reason: changed_since`, and nothing is journalled. The Keys page sends the binding its
  form showed, so a change that lands between the page's read and the post never turns into a
  wider move than the one confirmed. Without `expected` the route acts as before. *Rejected:* the
  console's own read before the post alone, which a change between that read and the post passes.
- **The pin's workspace by path (console-7).** The confirmation names a pin's workspace by the path
  the key's grant serves, as the select showed it, never by a shortened id.
- **The labels' reads (console-4).** Opening **Reads** reads `GET /v2/workspaces/{w}/releases?
  state=published` once per workspace the key is granted, deduplicated, as the capacity that will
  act; each is measured in `web_console_reads.rs`, and a key's grants are few. *Rejected:* one read
  of every label by key, a new route for a form a person opens rarely.

## Reading of 2026-12-04 after the re-review of #598 (N19), taken autonomously overnight, for operator confirmation

The re-review of #598 found that R7 and N14 left the review surfaces open (read-8): a reviewer key a
person uses, linked to that person, still listed and judged others' held rows once the person was
disabled. The reading below was taken that night as the conservative one, and is **taken
autonomously overnight, for operator confirmation**.

- **N19 — A key linked to a disabled person reviews nothing (reads R7 beside ADR-0055 d1 and R2).**
  Such a key, even a reviewer key used by a person, is refused `access.verb_ceiling`,
  `details.reason` `person_disabled`, on the held listing, the named read, a bulk verdict and any
  single verdict, before any row is read; its To do counts read none. A disabled person neither
  reads another author's held text nor approves through a linked key. Enabling the person gives the
  review back, as R7 does for the tip.
  - *Rejected:* letting the key review under `latest`, which has no meaning for a held row, and
    narrowing it to rows inside published releases, which a held row never is.
  - *Amended 2026-12-05 by R8 below (#603):* a key re-linked to a successor reads and reviews as
    that successor from the re-link's seq.
  - **Every approval a person counts for (extended 2026-12-04 after the second re-review of #598,
    finding read-10; taken autonomously overnight, for operator confirmation).** The same refusal,
    before anything is read, covers each act that counts the key as a person to widen or approve:
    a release's cut, its publish and a restore; a gate list's proposal and ratification and a gate
    override; a ladder move's proposal and ratification; a claim edge's and a brief edge's
    ratification; an admin fix's confirmation; an admin act's confirmation and settlement; a
    binding widened as the key's issuer or own person, or a pin moved forward as a pinned
    workspace's reviewer (d7, O7); and a loosening withdrawal's acknowledgement as its second
    person (d9; the last two added after the third re-review of #598, finding read-11). A
    binding's narrowing by its issuer or own person stays open, as an admin's does.
    Narrowing acts stay open to the key: a rejection, a withdrawal, a revert, a decline, a contest
    and a revocation, as R7 keeps the key working.
    - *Rejected:* refusing inside the count of a person itself, which other reads use to count a
      row's author, so a disabled author's rows would refuse every reviewer.

## Amendment of 2026-12-05: a disabled person's linked keys pass to a successor (amends R7, N14 and N19; #603; decided by the operator on 2026-12-06)

The operator decided on 2026-12-05 that the management of a disabled person's linked tenant keys
passes to a successor, the admin by default, in one journalled admin act; that the successor may
rotate, narrow, widen or revoke each key and approves through it again; that a key regains `tip`
only if the successor's standing allows; and that N14's and N19's refusals stay until the act takes
effect. The decision is **decided by the operator, 2026-12-05**. The act itself, its class, its
default successor, its events, notice and surfaces, are specified in ADR-0097's amendment of
2026-12-05 (S1 to S11). R8 below is that amendment's effect on this record, written 2026-12-05 and
**decided by the operator on 2026-12-06**.

- **R8 — A re-linked key reads and reviews as its successor (amends R7, N14 and N19; reads R4).**
  The act covers two sets (ADR-0097 S1, revised 2026-12-06 after the review of #605, finding
  605-1, decided by the operator the same day): the person's linked keys, all `used_by: person`
  since d16 links no other, and every live agent or service key the person issued.
  - **A linked key** gets `key.relinked` and pauses until rotated (ADR-0097 S5): it authenticates
    nothing, so it neither reads nor approves before the successor holds its value. From its
    rotation, R7, N14 and N19 read the successor in place of the disabled person: N14's refusals
    (a `history` export, a candidate's read, a run against a candidate) and N19's (the review
    surfaces and every approval a person counts for) lift while the successor is neither disabled
    nor removed, and apply again if the successor is disabled.
  - **An issued key** gets `key.issuer_relinked`, keeps its value and keeps working. R4 reads its
    re-pointed `issuer_person`: it reads at its stored binding where the successor qualifies under
    R4's test (a live admin person, or a person holding reviewer on the key's default workspace or
    an ancestor), and as `latest` where they do not, its items marked `reviewer_tip_lapsed: true`
    as R4 has it.
  - **A user key counted through a linked key** counts as no person from the re-link's seq
    (ADR-0097 S1(c)).

  The successor manages each key as its own person: a binding's narrowing at once and its widening
  as d7 lets a key's own person widen it, a rotation as ADR-0097 S5 says, and a revocation at once
  (ADR-0097 d14). Before the act takes effect, and after a declined or expired act, R7, N14 and N19
  hold unchanged. A reversed disable of an admin person returns the keys (ADR-0097 S11). The
  stored binding is never changed by the re-link.
  - *Rejected:* keeping R4 on the issuer at issuance after the re-link, under which an agent key the
    departed person issued never reads at `tip` again whoever manages it, against the operator's
    "regains tip only if the successor's standing allows".

## Note of 2026-12-08: a proposal keeps its proposer's person (B10 of #603; decided by the operator on 2026-12-08)

R8's successor may ratify, through a key of their own, a ladder move or an edge a re-linked key
proposed before the re-link (ADR-0097 S7). **Decided by the operator, 2026-12-08:** the
proposer's person is recorded at the proposal, as a release candidate's `proposer_person` is
(d12), and every same-person check reads that recorded value, so the successor's own key is not
the departed proposer's person and ratifies, while a key of the proposer's own person is still
refused and the re-linked key itself still settles nothing it started (`own_proposal`). The
columns, events, checks and the backfill of earlier rows are specified in ADR-0097's note of
2026-12-08 (E6, E7).
