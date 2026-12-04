<!--
id: adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved
tier: engineering
status: accepted design · 2026-11-14
answers: what the views of the Memories cockpit show and which API call serves each; why held rows never appear under Approved; where the person judges and where the count of what waits comes from; what Submitted lists and why the API needs a new filter for it; what the admin side shows instead of Judge; what the To do page lists on each side and which read counts it; where the admin fix acts sit; why bulk review leaves the console; what the two navs hold and where the Guardrails view went; how an author withdraws a held version
-->

# ADR-0083 — The Memories page is one cockpit with Approved and Submitted views, what waits on a person is one To do page, and held rows never appear as approved

**Status:** accepted design · 2026-11-14, by the operator, before it is built, with the screen
choices settled from the approved design system v18 mockups (d2, d3, d5 to d9, d11, d12), the withdraw act (d13) decided the same day, and every
other default as drafted · proposed the same day, tracking #374, with the operator's answers
(d10) · aligned with ADR-0089 (admins fix production at once, a person confirms or reverts) · amended by [ADR-0092](ADR-0092-search-filters-by-every-claim-kind-and-ranks-skills-and-guardrails-as-data-and-a-read-without-a-query-is-the-catalog-of-what-a-key-reads.md) (d12, 2026-11-15) · amendments of d11 and the workspace page of 2026-11-18, from the operator's batch (the "approved, not in a release" row and the stage tabs; #429), accepted 2026-11-19 by the operator · amendment of d13 of 2026-11-24, decided by the operator
  (withdraw is a mode of `oml_write`), accepted 2026-11-24 by the operator · amended by [ADR-0096](ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md) (d9, d11, 2026-11-24, decided by the operator) · amended 2026-11-29 by the operator (the "approved, not in a release" row lists the protected workspaces with no release; the decision of 2026-11-29 at the end of this record)

**Release:** built in v0.8.3; the To do groups for releases, withdrawals, imported versions and unreleased items and the 2026-11-18 amendments are built in v0.9.0 (#417, #469, #491); not built: the Gate overrides group and the rollback acts on the Fix form; the amendment of 2026-11-24 (withdraw as an `oml_write` mode) is built in v0.8.4

**Amends:** ADR-0045 (d9 and d11: the user page's Memories view gains Submitted, and its Review
view becomes the To do page with Judge at `/web/todo/judge`; d10: the admin page's Memories and
Review views become one page with no Judge; the navs, d12), ADR-0070 (d5 and d7: the cockpit's and
To do's calls and pages), ADR-0055 (d10: no console page selects in bulk; admin fixes join the
person's review as a To do group), ADR-0037 (d17: the Personal Guardrails view becomes the
workspace page's In force here panel, d12)

**Depends on:** ADR-0089 (PR #377, branch `design/workarea-lifecycle`): its fix acts, its
confirm and revert routes and its person-side fix read (its d2, d3, d8, d15); ADR-0084, ADR-0085
and ADR-0086 (PR #377) for the To do groups their acts add (d11)

**Twin parts** (ADR-0090 d18, PR #388): the cockpit, the To do page and the counts read store
nothing. A withdrawal (d13) is the journal event `memory.withdrawn`, whose fold sets the version's
state, so it is journal.

## Context

On 2026-11-14 the operator asked to "make memories cockpit out of memories tab" (#374): one tab
replacing the separate Review and Memories pages, with one card, one workspace picker and one
search over three views, Approved (the default), To review (others' held memories the person may
judge, with Judge and a count), and Submitted (the person's own held and rejected writes); held
rows never in Approved; the admin side the same with no Judge, since an admin key gives no verdict
([ADR-0001](ADR-0001-the-constitution.md) R1; ADR-0045 d6). The rules R1 to R4 are ADR-0001's;
this record cites them and restates none. The same day the operator decided that admins fix
production at once, each fix marked, journalled with a reason and then confirmed or reverted by a
person (ADR-0089), and admins already read memory text, each read journalled (ADR-0045
d21).

What serves each part today:

- **Memories** is `GET /web/memories` and `GET /web/admin/memories`, **Review** is
  `GET /web/review` and `GET /web/admin/review` (`crates/shared/oml-page/src/web/mod.rs:67-90`;
  router `crates/clients/oml-web/src/lib.rs:291-302`), each with the one picker (`picker.rs`) and
  the one card (`card.rs`).
- **The user list** is `GET /v1/memories?with_own=true`: the scoped listing at `universe` or the
  picked workspace merged with the rows of every key naming the person, newest first, one cursor
  (`crates/oml-app/src/app/pages.rs:865-942`). It takes `state` as one value of `held`,
  `promoted`, `superseded`, `rejected` or `demoted`, where `promoted` means the promoted tip
  (`pages.rs:881-889`), `author` (one of the person's keys, which drops the scoped part),
  `origin_kinds`, `include_text`, `limit` and `cursor`, and refuses any other parameter, `kind`
  included (`crates/transports/oml-transport-http/src/lib.rs:764-826`). Search is recall, which
  serves promoted rows unless `include_unreviewed` asks for the caller's own held ones
  ([http-api.md](../api/http-api.md), recall).
- **Review** is the served ceremony under `<user>-review`: `POST /v2/review/next`,
  `POST /v2/review/verdicts`, the bulk act and `GET /v2/review/held`, which lists "the held items
  this person's reviewer key may judge" and requires "a reviewer key used_by person" (http-api.md,
  `GET /v2/review/held`; ADR-0055). No call counts them: `GET /v2/review/queue` counts held rows
  per workspace for the admin role only, without content (http-api.md, `GET /v2/review/queue`).
- **The admin read** is `POST /v2/admin/memories/search` with `state` and `workspace` filters,
  every memory of the tenant with text and attribution, journalled per read (ADR-0045 d21, d24).

Two gaps follow: the person's own rows cannot be listed alone across all their keys (the merged
listing always adds the scoped part, and `author` names one key), and To review has no count.

Decided; built in v0.8.3: the withdraw act (d13) in #401, the own listings in #409, and the
cockpit, To do, Judge and the admin pages in #410 to #413. Not built: the To do groups whose
features are not built (d11, d14), and the amendments of 2026-11-18 (the "approved, not in a
release" row and the stage tabs), which wait for releases (ADR-0085).

## Decision

- **d1 — Approved is promoted tips only, and no held row can reach it.** It is
  `GET /v1/memories?with_own=true&state=promoted&include_text=true` at the picked workspace, as
  `<user>-web`, and the search box's recall with `include_unreviewed: false` sent explicitly, so an
  in-progress scope's default of `true` (ADR-0030 d4) does not apply. `state=promoted` reads the
  promoted tip (`pages.rs:884`), so neither the person's own held rows nor, inside an in-progress
  workspace, other authors' unreviewed rows appear; a page test proves both with a held row present.
  The view's facts on each card are the card's, `approved_at` and `approver` among them (ADR-0077
  d1). Approved is the default view.

- **d2 — What the person may judge is the To do page's To review group, judged at
  `/web/todo/judge`, and counted by the To do counts read** (the operator, 2026-11-14, approving
  the design system v18 mockups). The group lists `GET /v2/review/held` under capacity `review`,
  oldest first, every workspace or the one the To do filter picks; each row names the decision
  (New memory, New skill, Edit of v2, Retirement of v1), the kind, the workspace, the author with
  the person or agent glyph and word, `same user` where it applies, the approvals the workspace's
  policy asks for, and the wait. Its act is **Judge**, which opens `/web/todo/judge?memory=<id>`:
  the item at page density, the change against the served version (ADR-0082 d6), Verdict, Reason
  and **Record verdict**, the served ceremony for that item (ADR-0045 d11; the "Open to judge" of
  2026-11-13), moved off the Review page. The verdict posts to the same path; after it the page
  returns to To do with its notice, and **Next** on Judge opens the next To do item without a
  verdict. The breadcrumb is Personal / To do / Judge and the title `Judge · To do · OML`. The
  count is the `review` member of the To do counts read (d11), which counts the rows this list
  would serve up to 1,000 (chosen, not measured) with no content and no claim; the drafted
  `count=true` on `GET /v2/review/held` is not added, since one read serves every group's count.
  Under ADR-0082 d7, what the person wrote in the console inside their own root is theirs to
  judge, and its row and Judge page say the approval will be marked `same_user`; what they wrote
  outside it is not, and is neither listed nor counted here. A person with no `<user>-review`
  grant beyond their root sees their own root's held writes only.

- **d3 — Submitted is every row any of the person's keys wrote that is held, rejected or
  withdrawn, and what they had approved in the last 30 days; it needs a `mine` filter** (the
  operator, 2026-11-14, as the v18 mockups draw it). The API change: `GET /v1/memories` gains
  `mine=true`, admitted for a person's session web key: the rows of every key naming its person
  (the own part of `with_own`, `pages.rs:908-910`) with no scoped part, under the same cursor;
  `state` beside it takes a comma list; and `promoted_since=<instant>` limits the `promoted` rows
  among them to those approved at or after that instant, leaving the other states whole. Submitted
  reads `mine=true&state=held,rejected,withdrawn,promoted&promoted_since=<now minus 30 days>`, its
  State filter defaulting to all of them. `author` keeps meaning one key and narrows `mine`. Each
  row leads with one plain sentence: "Waiting for review. v2 is still served.", "Waiting for 2
  approvals …", "Approved on `<date>` and served as `<command, address or claim>`", "Rejected
  `<date>`", "Withdrawn `<date>`". Each card shows its state, its kind (a skill, a guardrail or a
  document from the builder, ADR-0082), the version it replaces if any, and the held reason the
  API already serves, scan findings and `needs_person` among them (ADR-0074 d17); a held row
  offers Withdraw (d13). A rejected or withdrawn row stays listed forever (ADR-0001 R4); why a
  version was rejected is not served to its author today (d10). Every row in Submitted is the
  caller's person's own, as ADR-0001 R3 requires.

- **d4 — One picker, one search, one card across the views.** The picker's workspace and
  the search query carry across the views. Search runs recall in Approved; in Submitted, which
  recall does not serve, it is not offered, and To do filters by workspace only, since a text search over held
  rows is a read fenced to their author that recall's shared index must never serve (ADR-0025 d5).
  Each view draws the same card (`card.rs`) in its row density.

- **d5 — The admin side has the same frame, three views and no Judge: Approved, Held and
  Rejected** (the operator, 2026-11-14, as drawn). Every admin view reads through `<user>-admin`
  and the journalled admin read (ADR-0045 d21, d24): Approved, the default, is
  `POST /v2/admin/memories/search` with `state` `promoted` (or `superseded` from the filter);
  Held is the same search with `state=held`, under a "Held per workspace" table from
  `GET /v2/review/queue` (workspace, held, oldest since, oldest first), each workspace a link that
  filters the rows; Rejected is the search with `state=rejected`. The current view's tab carries
  its count as a word and a number ("Held 21"), the others none, and the Memories nav item none.
  The capacity line on Held says the admin key never judges and that verdicts are given on the
  Personal side under the person's review key. A held row offers "Judge as `<user>-review`", a
  link to `/web/todo/judge?memory=<id>` on the Personal side, where the person's own review key
  is refused `review.author_in_lineage` if it wrote the row and `access.not_found` without a
  grant. No admin view draws Judge, Review next, a pick box or a verdict form; the only writes on
  the admin side are ADR-0089's fix acts (d9). The search's `kind` filter is an API change shared
  with the Personal side (ADR-0082 d8, item 3).

- **d6 — The routes, and a "To do · N" badge beside the account name on every page in place of
  any nav count** (the operator, 2026-11-14).
    - **Personal Memories** is `GET /web/memories` (Approved) and `GET /web/memories?view=submitted`,
      two links in `nav.oml-views` labelled "Memories views", the current one
      `aria-current="page"`; the views keep the workspace and every active filter.
    - **Administration Memories** is `GET /web/admin/memories` and `?view=held|rejected` (d5).
    - **To do** is `GET /web/todo` and `GET /web/admin/todo`, with `POST /web/todo`
      (`action=next`), `GET|POST /web/todo/judge?memory=` (d2) and `GET|POST /web/todo/fix?id=`
      (d8) (d11).
    - **The old paths redirect for one release, then go** (as the mockups draw it).
      `/web/review`, `/web/memories?view=review` and `/web/memories?view=fixes` answer `308` to
      `/web/todo`, keeping the workspace; `/web/admin/review` answers `308` to
      `/web/admin/memories?view=held`; `/web/guardrails` answers d12's `308`. The redirects ship in
      the release that builds this record and are removed in the next one, after which those paths
      answer the console's not-found page.
    - **The count.** Every page of both sides carries "To do · N" as a badge in the header's right
      corner, beside the account name and before it, a link to `/web/todo` (Personal) or
      `/web/admin/todo` (Administration): a word and a number in a pill outline, no colour
      carrying the count, no popup, no script, "To do · 0" at zero, `aria-current="page"` on the
      To do page itself. At 390px it stays in the header's first row beside the name. No nav item
      carries a count on either side; the Memories tab is plain. The badge covers every workspace
      whatever the page's filter. It is drawn from the To do counts read (d11), one store call per
      page view, which `web_console_reads.rs` records with the reason.
    - Every view stays server-rendered, paged by cursor, with no script (ADR-0045 d22, d26), in
      the neutral voice.

- **d7 — Bulk review leaves the console; the CLI keeps it** (the operator, 2026-11-14). With
  Judge gone from the admin side (d5) the admin page has no review view to hold ADR-0055 d10's
  bulk selection, and the person's To do judges one item per act. Bulk review stays the CLI's,
  `oml review list` and `oml review approve|reject --ids` (ADR-0055 d11), under the person's
  reviewer key. ADR-0055 d10 is amended: no console page selects in bulk.

- **d8 — Admin fixes to confirm is a To do group, with one page per fix** (the operator,
  2026-11-14). ADR-0089 d3 opens a confirmation item for every admin fix in the review queue of
  the persons who hold reviewer on its workspace. The To do group "Admin fixes to confirm" lists,
  for the filtered workspace or every workspace, each unconfirmed fix on a workspace where the
  person's `<user>-review` holds reviewer: the act, its target, `unconfirmed`, `alert` when it
  loosens a guardrail (ADR-0089 d6), the reason and the wait; never which admin (ADR-0089 d7).
  Its act, **Confirm or revert**, opens `/web/todo/fix?id=<fx>`: the target's card as it is served
  now (marked `act: admin_fix`, `confirmed: false`, ADR-0089 d7), the version it replaced where
  there is one, the reason and when, with **Confirm** and **Revert**, each asking for confirmation
  and posting to ADR-0089 d15's `POST /v2/review/fixes/{id}/confirm|revert` as `<user>-review`
  (capacity `review`). The list is `GET /v2/review/fixes` (ADR-0089 d15), which serves a person's
  reviewer key. A fix the person's own admin key took is listed with both acts in a development scope, the
  confirmation marked `same_user`, and without either in a production scope (ADR-0089 d8, d15);
  an erasure offers Confirm and a dispute comment only. A revert refused because a promoted
  version has since superseded the target answers `admin.fix_superseded` (ADR-0089 d8). The
  Memories cockpit has no fixes view. ADR-0055 is amended: the review a person runs covers held
  items and admin fixes, each its own act.

- **d9 — The fix acts sit on the admin workspace page's Releases view** (the operator,
  2026-11-14). `/web/admin/workspace?workspace=<w>&view=releases` carries a **Fix** form with
  ADR-0089's acts (demote, edit, retire, release rollback, import rollback, erase), each with its
  target and the required reason, and a confirmation step
  (`…&view=releases&act=<act>&target=<target>`) that shows what each release binding gets and
  says the fix is served at once and then waits for a person to confirm or revert it; the form
  posts to `/web/admin/fixes`, which calls `POST /v2/admin/fixes` under capacity `admin`. Neither
  the admin one-memory page nor any admin card carries a fix act. An admin's edit of a skill, a
  guardrail or a document is this act, served at once and marked, never a held version of the
  builder (ADR-0082 d1). Rolling back a release or an import is among the acts here; moving a
  status stays a workspace act on the admin Workspaces page (ADR-0045 d28). A ladder move is not a
  fix (ADR-0009 d3).

- **d10 — The operator's answers of 2026-11-14, and what stays open.** To do's counts have their
  own read (d11), not a first page counted to "200+". The screen choices are settled by the
  approved design system v18 mockups (TodoScreen, MemoriesCockpit, AdminMemoriesCockpit,
  AdminFixReview, AdminReleases, WorkspaceScreen, BrandHeader): d3's Submitted, d5's views, d6's
  routes and badge, d7's bulk review in the CLI only, d8's To do group and fix page, d9's Releases
  view, d11's To do page and d12's navs. A held version's author may withdraw it (d13), decided
  and to be built later. Open: serving a rejection's reason to its author with no reviewer named
  (ADR-0077 d2), which an issue tracks and Submitted does not show until then; a read of a shared
  workspace's reviewer count, which the mockups mark as needing an API and this record does not
  add; and `POST /v2/review/next` taking the To do filter's workspace, which the mockups ask for and
  this record does not decide.

- **d11 — One To do page per side lists what waits on its key, and one counts read serves the
  badge.**
    - **Personal, `/web/todo`.** `<h1>` To do, title `To do · OML`, one capacity line, the
      workspace filter (`WorkspaceField`, GET; empty means every workspace), and **Next**, the page's
      one primary: a `POST` (`action=next`) that keeps the workspace and answers `303` to the oldest
      item's page across the groups. The groups, in order, each an `<h2>` "Name · N" with one line
      naming whose items they are and under which key, rows oldest first, an item in one group
      only: **To review** (d2; Judge), **Admin fixes to confirm** (d8; Confirm or revert),
      **Releases to ratify** (ADR-0085; Ratify), **Withdrawal alerts to acknowledge** (ADR-0085
      d9; Acknowledge), **Gate overrides** (ADR-0086; Override, never for the scan or review
      gates), **Imported versions to review** (ADR-0084; Judge with the source-author
      attestation). Empty groups fold into one line; with every group empty the page says
      "Nothing waits for this account." and links to Memories, Submitted.
    - **Administration, `/web/admin/todo`.** Title `Admin · To do · OML`, no filter, admin work
      only: **Admin fixes, unconfirmed** (fixes this admin key took, with their alert), 
      **Guardrail-loosening alerts** (withdrawals that stopped a guardrail, until another
      person acknowledges them; an alert raised by one of the admin's own fixes is
      listed with that fix) and **Open investigations** (ADR-0089 d10; the row opens the
      investigation). No row offers a verdict, a ratification, a confirmation or an
      acknowledgement: those are a person's acts (ADR-0001 R1).
    - **The counts read, an API change decided here.** `GET /v2/todo/counts?workspace=` under a
      person's session web key (capacity `web`) answers `{review, fixes, ratify, withdrawals,
      overrides, imports, truncated}`: for each group, the length the group's own list read below
      would serve to the person's review keys at that workspace and below it, or across every
      workspace without `workspace`, each counted up to 1,000 with `truncated` set past it, with no
      content, no claim key and no name. It widens nothing: every count is computed under the same
      grants, lineage exclusions and author fences as the list it counts, so it reports only items
      those keys could already list, and a workspace they cannot read contributes zero and is not
      named. Its administration counterpart, `GET /v2/admin/todo/counts` under capacity `admin`,
      answers `{fixes, alerts, investigations, truncated}` for the admin key, counted the same way.
      The badge is the sum.
    - **Shared workspaces.** Items in shared workspaces appear only for tenant keys linked to the
      person under ADR-0085 d16; until then To do lists the person's own root alone.
    - **The lists.** Each list is under the person's `<user>-review` key (capacity `review`)
      across the workspaces where it holds reviewer, or the one `workspace` names, oldest first, paged
      by cursor, and never names an admin or another person's key beyond what the act's own record
      serves.
        - To review: `GET /v2/review/held`, as today. Imported versions to review are the same
          read's rows that carry ADR-0084's `import_provenance` (its d4), which the held listing
          serves with each item (an API change decided here), grouped apart by the console.
        - Admin fixes to confirm: `GET /v2/review/fixes` (ADR-0089 d15).
        - Releases to ratify, an API change decided here: `GET /v2/review/releases?workspace=&cursor=`,
          the proposed releases (ADR-0085 d4) the key may publish, that is, whose proposer is a
          person other than the key's own, with workspace, label, proposal id, the proposer's key
          name and a gate summary.
        - Withdrawal alerts to acknowledge, an API change decided here:
          `GET /v2/review/withdrawals?workspace=&cursor=`, the withdrawals that loosened a guardrail
          and wait for acknowledgement by another person (ADR-0085 d9).
        - Gate overrides, an API change decided here: `GET /v2/review/gates?workspace=&cursor=`, the
          blocking tests and impact gates (ADR-0086 d6) of proposals the key may ratify, each with
          its case or finding.
        - Administration: `GET /v2/admin/fixes?state=unconfirmed` (ADR-0089 d15), the doctor's
          guardrail-loosening alerts, and `GET /v2/admin/investigations?state=open` (ADR-0089 d15).
      **Next** picks the oldest first row among the groups the page drew; a held row opens Judge,
      any other row the page of its act.

- **d12 — The Personal Guardrails tab folds into the workspace page, and the navs are fixed**
  (the operator, 2026-11-14).
    - The Personal Guardrails view (ADR-0037 d17) is removed. Its set is the workspace page's
      **In force here** panel (ADR-0082 d1), which lists every guardrail an agent connected to the
      workspace loads at session start: first the inherited ones, each marked "inherited from
      `<workspace>`" and linking there, then this workspace's own, marked "here"; one with a held
      retirement is marked "binding while its retirement waits". One line gives the counts under
      the key's `guardrail_scope` (`ancestors` or `workspace`). It reads `GET /v1/guardrails?workspace=`
      as `<user>-web`, the read the Guardrails page makes today, so no API change.
      `/web/guardrails?workspace=<w>` answers `308` to `/web/workspace?workspace=<w>&kind=guardrail`;
      with no workspace, to the person's root's.
    - **The nav rule.** The Personal nav is Start, Memories, Atlas, Keys, Workspaces; the
      Administration nav is People, Quotas, Memories, Atlas, Keys, Workspaces, Curate. Review leaves
      both, Guardrails leaves the Personal one, and neither carries To do, which is the header
      badge (d6). The switch to the other side stays outside the nav.

- **d13 — The author of a held version may withdraw it** (the operator, 2026-11-14; decided, built
  2026-11-17 in #401). A version's author withdraws it with
  `POST /v1/memories/{artifact_id}/withdraw {reason?}`, and over MCP with the tool
  `oml_withdraw {artifact_id, reason?, idempotency_key}`, which joins the agent-safe catalog
  (amends ADR-0025 d12 and ADR-0039's tool table); since the amendment of 2026-11-24 it is
  `oml_write {withdraw: <artifact_id>, reason?, idempotency_key}`, and `oml_withdraw` is no tool. Who may: the author key itself, an agent's key
  included, on its own held version; and a person's session web key, from the console, for a held
  version any key of that person wrote (read the one way `same_user` reads it, as ADR-0082 d2 reads
  it for supersession) (the operator, 2026-11-14). R1 is untouched: a withdrawal is the author
  retracting its own unreviewed work, never a verdict on anyone's; it promotes nothing, signs
  nothing, demotes no served version and deletes nothing, since the version and its text are kept. It works in any workspace and only on a
  held version; any other state answers `memory.not_held`, and another author's version
  `access.author_only`. The version's state becomes `withdrawn`: it is kept as history with its
  text (ADR-0001 R4), leaves every review queue, the To do page and its counts, is never served
  (not inside an in-progress workspace, not as a skill, guardrail or document, never in a release
  cut), and is listed to its author under Submitted. It is journalled as `memory.withdrawn
  {artifact_id, reason}` under the withdrawing key; no verdict is recorded and no reviewer is
  involved. `state` on the listings admits `withdrawn`. Metrics: `oml_memories_withdrawn_total`.
  Doctor: `memory.withdrawn_in_queue` fails if a withdrawn version is still in a review queue,
  which the act's own transaction rules out. The console offers Withdraw on Submitted's held rows
  and on the workspace page's held rows of the person's own, each with a confirmation, in place of
  the mockups' "Cannot be withdrawn yet". A withdrawn version can be followed by a new one only
  through a fresh write or supersession of the served tip.
  - *Built (2026-11-17, #401; the operator's coordinator, the same day).* Two readings d13 left
    open, decided before the code. **The CLI verb** is `oml withdraw <artifact_id> [--reason]
    [--idempotency-key]`, a top-level verb beside `oml write` and `oml read`, which are top-level
    too; rejected: a new `oml memories` group holding this one verb, since no other verb would sit
    in it. **The console** offers Withdraw, with a confirmation, on the personal Memories page's
    held rows that a key of the signed-in person wrote, until Submitted exists; it moves to
    Submitted when the cockpit lands (#410). Rejected: waiting for #410, which leaves a person no
    console path to a mistaken agent write meanwhile; and a stub Submitted view, which #410 would
    replace whole.

- **d14 — Three readings the build took, 2026-11-18** (proposed for the operator's batch; confirmed
  by the operator's coordinator the same day, #409, #412).
    - **Who may send `mine=true` (d3).** Any key: it lists the key's own set, every key of the
      person for a person's session key and the key alone for any other, as the own part of
      `with_own` does today. Rejected: refusing every key but the session web key, a refusal path
      that protects nothing.
    - **Groups whose feature is not built (d11).** `GET /v2/todo/counts` serves `review` and
      `truncated` only, and each other member joins with its group's feature; To do draws only the
      groups served. `GET /v2/admin/todo/counts` serves `{truncated: false}` until its groups land;
      `/web/admin/todo` exists and says "Nothing waits for this account.", and both sides make the
      one counts call per page, so the read counts do not move when a group lands. Rejected: zeros
      or empty groups for lists that do not exist; leaving the admin To do and its badge out until
      ADR-0089's acts land.
    - **Next (d2, d11).** To do's Next is the console's own act: it reads `GET /v2/review/held`
      oldest first, one row, under the To do filter's workspace, and answers `303` to that row's
      Judge page, or to To do with its "Nothing waits" notice when nothing is held. It does not call
      `POST /v2/review/next`, which d10 leaves undecided for a workspace filter.

- **d15 — Four readings the cockpit's build took, 2026-11-18** (proposed for the operator's batch;
  confirmed by the operator's coordinator the same day, #411, #413).
    - **No date on Rejected or Withdrawn (d3).** The own listing serves its author no instant of
      the rejection or the withdrawal, so Submitted says "Rejected." or "Withdrawn." without a date
      until the author's own read serves that instant, never naming the reviewer (ADR-0077 d2);
      #487 tracks it. *(Built in v0.9.1, #487: migration 0094's `decided_at`, served as
      `rejected_at` or `withdrawn_at` to the author's own key set alone.)* Rejected: the version's `created_at`, which
      dates the write, not the decision.
    - **"Served as" (d3).** An approved skill's sentence names the command its name is published
      as, `/mcp__oml__<name>`, derived in the console from the row's skill name; since a nearer
      workspace's skill of the same name shadows it (ADR-0080 d5, R15), the copy says "published
      as", not what a session runs. A document names its resource address once the listing serves
      it; every other kind names its claim key. Rejected: one more read per row.
    - **Approved's State filter (d1, d5).** Both sides offer "approved" (the promoted tip) and
      "superseded"; a superseded version was approved and is never held, so d1's rule stands.
    - **Counts on the admin tabs (d5).** Held carries the queue's total; Approved and Rejected carry
      no number, current or not, until a count read serves them. Rejected: counting a fetched page,
      wrong past its first page.

- **d16 — Six readings the To do build took, 2026-11-19** (T1 to T6 of #412; confirmed by the
  operator's coordinator 2026-11-19 for the operator's batch).
    - **T1 (d2, To review rows).** No read serves the author's key kind (person or agent) or the
      workspace's approval count, so rows name the author's key alone and leave out "approvals
      asked"; the fix is a later addition to the held listing. Rejected: guessing from
      `provenance`.
    - **T2 (d2, d11).** There is one To review group. A row that only a person may approve says
      "needs a person". The old Review page's split into two lanes (person / any) is gone.
    - **T3 (d6).** A `POST` to the old `/web/review` or `/web/admin/review` gets a `404`, not a
      `308`, because a `308` would carry the verdict form to a page with no such act.
    - **T4 (d6, the badge).** When the counts read fails, or on a refusal page, the badge reads
      "To do" with no number. Past the cap it reads "To do · 1000+". It never shows a number the
      API did not serve.
    - **T5 (d11).** The counts read with an unknown or unreadable workspace answers 0, not a
      refusal. A key other than `<user>-web` gets `access.verb_ceiling` with `details.reason:
      session_key_only`.
    - **T6 (d6, one store call per page).** A To do page filtered to a workspace makes a second
      counts call (with the workspace) for its group number, so that page costs two counts calls;
      every other page makes one. Rejected: drawing the group number unfiltered on a filtered
      page, which would be wrong. When acting as a linked key (`as`), the group number is not
      drawn, since the counts are the person's own. Next on Judge posts with `after=<id>`, so it
      skips the item left unjudged.
    - **The scan's bound (d11; the review of PR #494, L4; proposed 2026-11-19 for the operator's
      batch, not yet confirmed).** A count also stops after reading 2,000 held rows, counted or
      not (twice the cap, chosen, not measured), and answers what it counted with `truncated`
      set, so rows the store answers and the core's own check drops (the listing's checks in
      depth, R2 and R3) cannot make the badge's read unbounded; both stores already leave out
      the person's own writes outside their root, so the bound is a guard, not a path taken. The badge then reads "To do · N+" with the count
      served. Rejected: no bound, where every page view could scan the tenant's whole queue.

## Consequences

- API changes: `mine=true`, `promoted_since` and a comma-list `state` with `withdrawn` on
  `GET /v1/memories` (d3, d13); `POST /v1/memories/{artifact_id}/withdraw` (d13); the three
  `/v2/review/…` list reads and the import marker on the held listing (d11);
  `GET /v2/todo/counts` and `GET /v2/admin/todo/counts` (d11); `kind` on the admin search (d5);
  `openapi.yaml`, `http-api.md` and the Rust SDK's operation table (ADR-0070 d9) follow in the
  serving change.
- `oml-web`'s `memories.rs` keeps Approved and gains Submitted; `review.rs` becomes the To do
  page with Judge and the fix page; `shell` draws the To do badge on both sides; `PAGES`,
  `PERSONAL_TABS`, `ADMIN_TABS` and the route test follow d6 and d12; the `308`s keep every
  existing link working.
- Page tests: a held row present at the workspace never appears under Approved, inside and
  outside an in-progress workspace; Submitted shows the person's held and rejected rows across two
  of their keys and nothing scoped; the badge equals the sum of the counts read and To review's
  group length below the cap; the admin views and the admin To do draw no Judge, no verdict form
  and no confirm; neither nav carries a count.
- Costs, stated: one more store call on every page of both sides for the badge; a person who only
  reviews starts from To do, one click from Memories, and judges one item per act in the console
  (bulk review is the CLI's).

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **Approved as the merged listing with no state filter, held rows badged** | The operator asked that held rows never appear in Approved; a badge still shows them. |
| **Submitted from `with_own=true&state=held` and a second call for `rejected`** | The merged listing adds the scoped part, which inside an in-progress workspace holds other authors' held rows (ADR-0030 d3), so it is not "the person's own"; two calls also break one cursor. |
| **Submitted from `author=<key>` per key** | One call per key the person holds, merged in `oml-web`, with no shared cursor. |
| **Count from `GET /v2/workspaces/{w}/tree?counts=true`** | Its `held` counts the person's own held rows, "as the caller's with_own listing would show them" (http-api.md, tree), not the rows they may judge. |
| **An admin Judge** | An admin key gives no verdict ([ADR-0001](ADR-0001-the-constitution.md) R1; ADR-0045 d6); its changes are ADR-0089's fix acts, which a person confirms. |
| **To review and Fixes to confirm as views of Memories, the count on the nav's Memories item** | The drafted options; the mockups showed the waiting work invisible from every other tab, and what waits is wider than memories (releases, gates, imports). The operator chose one To do page and a header badge on 2026-11-14. |
| **To do as a nav item** | It would lengthen both navs and read as one more page among peers; the operator chose a badge beside the account name. |
| **`count=true` on each listing, read per group** | Six count reads on every page view; one counts read serves the badge. |
| **Fix acts on the admin one-memory page or every admin card** | A fix reaches release-bound keys and bindings (ADR-0089 d5), which the Releases view shows beside the form; one place for a break-glass act. |
| **Bulk review stays on the admin page with Judge removed around it** | A review view on the admin side would hold the one act there that is not an admin's, and the admin side no longer reviews. |
| **Admin fixes confirmed on the admin side** | In a production scope a fix is confirmed by a person other than the admin's own, and in a development scope by any person holding reviewer there, through that person's reviewer key (ADR-0089 d8); the admin side acts as the admin key. |
| **Search over held rows in To review and Submitted by recall** | Recall's shared index never serves another author's held text (ADR-0025 d5); a held row is matched only through a read fenced to its author. |

## Amendments of 2026-11-18 (the lifecycle review; the operator's batch, accepted 2026-11-19, #429)

The lifecycle review's model proposed these with the operator's answers D1 to D4 (ADR-0085 and
ADR-0084, amendments of 2026-11-18), and the operator approved the reviewed proposal. Each was
proposed and marked **[operator batch]**, and the operator accepted every one on 2026-11-19
("Accept all").

- **To do gains "Approved, not in a release · N" (amends d11) [operator batch].** For each
  workspace with at least one published release where the person's reviewer key holds reviewer,
  the Personal To do page lists one row after Releases to ratify: "approved, not in a release · N",
  N the promoted tips in the release's subtree that are members neither of its latest published
  release nor of a proposed candidate. *(Widened 2026-11-29 by the operator, decision 14 at the
  end of this record: the row also lists each `protected` or `frozen` workspace with approved
  content and no published release.)* The row's act, Cut, opens the workspace's Releases view.
  Why: no one is prompted to cut a release, and under ADR-0085's D2 a `protected` workspace's
  `latest` readers are refused until someone does. The counts read gains `unreleased`, computed
  under the same grants as the other groups and counted to 1,000; the badge is still the sum.
- **The workspace page's stage tabs (amends the workspace page's Releases section) [operator
  batch].** Drafts · Candidate · Published, captioned Development / Staging / Production, the
  captions following the place and not the binding; ADR-0085's amendments of 2026-11-18 hold the
  text.

## Amendment of 2026-11-24: withdraw is a mode of `oml_write` (amends d13)

Decided by the operator, 2026-11-24 ("Fold in, inside v0.8.4"), and the text below accepted by the
operator the same day. It is built in v0.8.4.

- **The MCP server serves three tools again: `oml_write`, `oml_read` and `oml_workspace`.** d13's
  `oml_withdraw` becomes `oml_write`'s withdraw mode, so the catalog is ADR-0039 d2's three tools
  and ADR-0039 d8 holds: a new agent capability is a parameter before it is a tool, and d13 gave
  no record of why no parameter of the three carried withdraw. Only the MCP surface changes:
  `POST /v1/memories/{artifact_id}/withdraw`, `oml withdraw <artifact_id>` and the console's
  Withdraw stay as d13 and its build note describe them.
- **The mode.** `oml_write {withdraw: <artifact_id>, reason?, idempotency_key}` is one
  `POST /v1/memories/{withdraw}/withdraw`, exactly the call `oml_withdraw` made, so who may, the
  state it sets, the journal event and the metric are d13's unchanged. `withdraw` chooses the mode
  as `replaces` chooses supersession (ADR-0039 d3), and the rule of every mode holds: a field
  outside the chosen mode is refused with `request.validation` naming it in `details.field`,
  never dropped. In withdraw mode that is every field but `withdraw`, `reason` and
  `idempotency_key`, `text` and `replaces` included; `reason` here is the withdrawal's reason,
  journalled with `memory.withdrawn` and scanned as d13 says.
- **`text` is required in every mode but withdraw.** The input schema lists only
  `idempotency_key` as required and says so on `text`; a submission or a supersession without
  `text` is refused with `request.validation` naming `/text`. The schema stays one flat object, as
  every served tool's is (ADR-0039 d3).
- **The refusals are the ring's, unchanged.** A version in any state but held answers
  `memory.not_held`, another author's version `access.author_only`, and an id the key cannot see
  `access.not_found`; a retry with the same idempotency key and request replays with
  `idempotent_replay: true`. The idempotency key is scoped to the calling key alone, as a
  supersession's is, so one key reused between a supersession and a withdrawal is the typed
  error a changed request is, never a second act; reused between a submission and a withdrawal
  it is a separate act, as between a submission and a supersession.
- **The answer is the write answer with `mode: "withdraw"`:** `{mode, artifact_id, state,
  idempotent_replay}`, `state` being `withdrawn`. Every `oml_write` answer names its mode
  (`submit`, `supersede`), so a client reads one field to know what happened; the fields a
  withdrawal does not produce (`claim_key`, `version`, `workspace`, `retirement`, `replaces`,
  `similar`) are absent, not null.
- **Annotations are unchanged.** `oml_write` stays not read-only and not destructive: a
  withdrawal keeps the version and its text (ADR-0001 R4), as a supersession and a retirement
  proposal keep theirs. R1 is untouched, as d13 says.
- **A hard cut.** `oml_withdraw` is removed from `tools/list` and the dispatcher; calling it
  answers as any unknown tool does, JSON-RPC -32602 with the unknown-tool message, with no alias,
  as ADR-0091 cut its former names before the first release. An MCP client that calls
  `oml_withdraw` moves to `oml_write {withdraw}` when the server is upgraded; the upgrade notes
  carry the notice.

**Rejected alternatives**

| Alternative | Why not |
|---|---|
| **Keep `oml_withdraw` as a separate tool** | A fourth tool for one act a parameter carries: ADR-0039 d8 asks a tool to show that no parameter of the three carries it, and d13 recorded no such reason. Each tool costs every session its listing and description. |
| **Fold it into `replaces` with `retirement`** | A retirement is a proposal a reviewer decides, which leaves the version held and adds another; a withdrawal is the author's own act, no reviewer involved and no verdict recorded (d13). One flag would mean two acts with different authority depending on the target's state. |

## Amendment of 2026-11-24: the Fix tab and the brief group (amends d9 and d11; ADR-0096)

Decided by the operator on 2026-11-24 (D6, D8 of the v0.8.5 console round); recorded in [ADR-0096](ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md).
Decided, not built.

*Note of 2026-12-02:* built in v0.8.5 with ADR-0096: the Fix tab at
`/web/admin/workspace?workspace=<w>&view=fix` with demote, edit, retire and erase, the "Brief
proposals to ratify" group and the admin To do's alerts group. v0.9.0 builds the imported-versions
group (#469) and the release and import rollbacks on the API and the CLI (ADR-0085 d13, ADR-0089
d2); the Fix tab's acts for those two rollbacks are not built (#555).

- **d9: the Fix form is a tab of the admin workspace page until the Releases view exists.**
  `/web/admin/workspace?workspace=<w>&view=fix` carries the form with the acts `POST
  /v2/admin/fixes` builds (demote, edit, retire, erase) and its confirmation step, posting to
  `/web/admin/fixes` as `<user>-admin`. A frozen workspace offers demote and erase alone (ADR-0089 d12). The target comes from an open
  investigation's read (ADR-0089 d10). Release and import rollback wait for ADR-0085; when its
  Releases view lands, the form moves there and the tab goes (ADR-0096 d5).
- **d11: To do gains "Brief proposals to ratify"** after To review, listed by `GET
  /v2/review/briefs` under `<user>-review` and counted by `briefs` on `GET /v2/todo/counts`; its
  act, Ratify, posts `POST /v2/edges/{id}/ratify` after a confirmation, by a key and principal
  other than the proposer's, a same-person ratification marked `same_user`. The admin
  To do's alerts group is built from `loosens_guardrail` on `GET /v2/admin/fixes`, and
  `GET /v2/admin/todo/counts` gains `alerts`. Status proposals get no
  group (ADR-0096 d7).
- **d11, imported versions:** the group and its attestation stay unbuilt this round
  (ADR-0096 d11).

## The operator's decision of 2026-11-29: the unreleased row lists the workspaces D2 refuses (amends the 2026-11-18 amendment of d11)

The v0.9.0 build plan left twenty decisions for the operator, who accepted every recommendation on
2026-11-29; [ADR-0085](ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)'s
section of that date lists where each is recorded. This record holds decision 14, **decided by the
operator, 2026-11-29**. Not built; #491 builds it.

- **Decision 14 — "Approved, not in a release · N" also lists every `protected` or `frozen`
  workspace with approved content and no published release.**
  - The row of 2026-11-18 lists only workspaces with at least one published release, yet its stated
    reason is the `protected` workspace with none, whose `latest` readers ADR-0085's D2 refuses.
  - The row now also lists, for the person's reviewer keys, each `protected` or `frozen` workspace
    that holds an approved claim and has no published, not withdrawn release. Its N is every
    promoted tip in the workspace's subtree, since none is in a published release. The
    `unreleased` count covers both cases, under the same grants, counted to 1,000. `universe` is
    never listed, since no release is cut there (ADR-0085 O2).
  - *Rejected:* the row as written, which never prompts the workspaces whose readers are refused.
