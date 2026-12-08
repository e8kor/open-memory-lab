<!--
id: adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person
tier: engineering
status: accepted design · 2026-11-25
answers: how every break-glass and key-authority act of an admin is recorded and confirmed; which acts take effect at once and which wait on a second admin person; how a one-admin tenant acts; which verdicts need a counted person; whether a time-boxed widening exists; how an act against another admin takes effect and is settled; how any key is revoked; whether raising a limit waits; how erase shreds; how an admin reaches into a person's own root; who counts as a second admin person; who may use the admin read; who ratifies a ladder move; what services hold instead of admin keys and who issues session keys; how the host recovers a dormant tenant and settles a frozen dispute; how notices are sent; which pieces land in v0.8.5; whether an admin key may exist unlinked; and for each, the events, refusals, doctor lines, bottlenecks, tests and the production migration
-->

# ADR-0097 — Every admin act is one journalled record: narrowing takes effect at once, widening waits on a second admin person, and every admin key belongs to a person

**Status:** accepted design · 2026-11-25, decided by the operator, who answered all seventeen
questions of the break-glass and key-access brief on 2026-11-25. Q9, Q12 and Q17 differ from the
brief's recommendations, and this record re-derives every rule that rested on those
recommendations (marked **re-derived** where it appears). The operator answered the five tensions
those answers created, and three readings, the same day; each answer is recorded where it applies
and marked **decided by the operator, 2026-11-25**. Readings this record takes beyond the answers
were marked **reading, for the operator to confirm**; the operator decided the last two on 2026-11-26. Amended by [ADR-0098](ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md) (d3, d5, 2026-11-26, decided by the operator). Amended 2026-11-29 by the operator (the order of #539 and v0.9.0's two rollbacks; the amendment of 2026-11-29 at the end of this record). Readings of 2026-12-04 for the review of #594 (N15 to N18 and the root-reach row's marker), taken autonomously overnight, for operator confirmation, at the end of this record; N15 and N16 confirmed by the operator on 2026-12-05. Amended 2026-12-05 by the operator's decision that a disabled person's linked keys pass to a successor, the admin by default, with the act specified as S1 to S11, decided by the operator on 2026-12-06 and revised the same day after the review of #605 (#603; at the end of this record). Amended 2026-12-06 by a deployment operator token for the journal-key routes (answer 13; ADR-0002 d7i; taken by the design lane, for operator confirmation; at the end of this record). Noted 2026-12-08: the enable act and the proposer's recorded person (item 7 and B10 of #603; decided by the operator on 2026-12-08, with readings for operator confirmation; at the end of this record).

**Release:** built in v0.8.6; four pieces were built in v0.8.5 (d27). Not built in v0.8.6: the
production migration's root-reach rows (keys, grants and connections in another person's root made
pending, and investigations opened by keys d16 refuses closed), deferred by the
operator's decision of 2026-11-28 (D27) to v0.8.7, and to v0.8.8 once v0.8.7 became a hotfix;
and d14's rotation of another admin's key or a person's key under a confirmation, which stays refused (`not_admins_key`, `in_persons_root`). Both d5's in-progress reviewer confirmation and d14's rotation of another admin's key are built in v0.9.1 (answers 32 and 33 of the amendment of 2026-12-03).

**Amends:** [ADR-0001](ADR-0001-the-constitution.md) (d5, kept: exception 3 reads with two
changes), [ADR-0009](ADR-0009-status-ladder.md) (d3),
[ADR-0010](ADR-0010-roles-and-keys.md) (d1, d3),
[ADR-0031](ADR-0031-oauth-connections-by-connect-code.md) (d7, d8),
[ADR-0042](ADR-0042-every-request-logs-one-line-under-an-id-the-caller-may-name-and-metrics-stay-off-the-public-port.md)
(d8, for authentication counts only, by answer 24 of 2026-11-28),
[ADR-0044](ADR-0044-every-user-works-under-a-root-of-their-own-and-universe-serves-curated-claims-without-their-source.md)
(d3, d7; d6 by d31),
[ADR-0045](ADR-0045-people-sign-in-to-a-user-page-and-an-admin-page-on-the-servers-own-origin.md)
(d6, d10, and the decisions of 2026-11-19 and 2026-11-20),
[ADR-0070](ADR-0070-the-web-console-is-a-client-of-the-public-http-api-in-a-crate-that-cannot-reach-the-application-core.md) (d2: the admin console creates workspaces and issues keys, d29),
[ADR-0079](ADR-0079-a-key-ends-on-a-date-and-is-held-to-a-request-rate-both-set-at-issuance-and-changed-only-by-an-admin-key-that-is-not-the-key-itself.md)
(d5),
[ADR-0085](ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)
(d16),
[ADR-0089](ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md)
(d2, d14, d16, and the decisions of 2026-11-19 and 2026-11-20),
[ADR-0093](ADR-0093-contributor-and-submitter-replace-writer.md) (the key-role set),
[ADR-0095](ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md)
(d5; d3, d4 and the answer Q5 by d30 and d31) and
[ADR-0096](ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md)
(d4, d12; d12's deferral of the admin builder, d29). Each carries an amendment note dated
2026-11-25. It supersedes nothing whole.

**Depends on:** ADR-0001 (R1 to R4), ADR-0068 (open sign-up, proposed, built), ADR-0083 d8 (the
To do flow), ADR-0090 d18 (the lake's twin tables).

## Context

The operator asked on 2026-11-25 to "improve our break the glass strategy, unify approach and make
it in seemless non conflicting with main approach way, lets also align our key strategy, its top
down strategy for who have access where". The brief that answered it (revision 4, reviewed over
three security and consistency rounds and a confirmation) read `origin/main` at `e3a3f252`,
`bulk085/console` at `3928c0e5` and `bulk085/mcp` at `6f1def4d`. Production was not read; the
counts of d27 item 1 come first.

**The inventory.** Today there are fourteen families of break-glass path under six confirmation
rules. ADR-0089's fix is the only one that rides the review flow: another person settles it. Every
act that decides who may act is one admin's act, at once and unsettled: keys, grants, connect
codes, denials, limits, allowlist entries, capacities, quotas and the ladder.

**The top inconsistencies.** Line numbers are `origin/main`'s.

1. **A bearer admin key cannot be ended.** No route denies, expires, rate-limits or revokes one
   (`crates/oml-app/src/app.rs:3947`; `docs/architecture/roles-and-keys.md:84,95`). The deployer
   holds such keys in two files (`oml-devops`, `ops/deployer/README.md:190-202,230`).
2. **Minted key pairs approve anything, instructions included.** An admin issues a contributor and
   a reviewer key `used_by: person`, each with a principal of its choosing, writes with one and
   approves with the other. R2 by person is skipped for a key that counts as no one
   (`app.rs:5171-5178`), which defeats ADR-0001 d5's "another person for instructions".
3. **An admin can act as a person.** It mints `user: alice` keys, a reviewer among them, whose
   writes are approved as alice's own `same_user` work (`app.rs:7453-7460`). It mints a connect
   code for alice's own connector key and holds `/mcp` as her agent (`app.rs:11799-11902`). Neither
   path journals a `memory.admin_read`.
4. **An admin reaches into a person's root alone.** `grant_review` and `grant_curation` grant on any
   workspace through `add_grants`, a private helper with no root check
   (`crates/oml-app/src/app/pages.rs:703-793,815-858`).
5. **The ladder's two identities are two keys, not two persons.** An admin key proposes and ratifies
   (`app.rs:5374,5490`), and `same_user` reads `false` for keys that count as no one
   (`app.rs:5518`). Two keys of one admin freeze a workspace, and frozen is final.
6. **The last-admin guard is a field only the console sends**
   (`crates/transports/oml-transport-http/src/web/emails.rs:257`; `allow_web_email` passes `false`,
   `crates/oml-app/src/app/emails.rs:38-44`).
7. **The second person who settles a fix can be one an admin invented.** The operator accepted this
   on 2026-11-19 and 2026-11-20 (ADR-0089's third decision of 2026-11-19; ADR-0045's limits table of
   2026-11-20).
8. **The runbooks forbid hand edits and prescribe them** (`docs/operations/runbooks.md:11` against
   `154-202`). The deny reason is accepted and dropped
   (`crates/transports/oml-transport-http/src/lib.rs:4246-4253`).

Three models were weighed: patch each hole in place (A), one admin-act record under a fail-closed
rule (B′), and urgent proposals that revert unless ratified within N hours (C). The operator chose
B′ (d1).

**Trust boundary, once.** Anyone with host or database access, or control of the sign-in provider
or the mail domain, can forge consent and settlement under every rule here: the serving role
rotates `api_keys.hash`, sets and accepts a pending link and clears `web_emails.pending_since`
(ADR-0045's limits table). The platform operator is trusted (`docs/architecture/security.md:103`).
In-tenant two-person rules bind tenant admins, never the host. Against the host the controls are
journal tamper evidence and out-of-band notice.

Decided, and built in v0.8.6 except as the Release line says.

## Decision

- **d1 — One model, B′: every act an admin takes outside content review is an admin act under one
  fail-closed rule (Q1).** Narrowing takes effect at once and never reverts by itself. Widening
  takes effect only after a second admin person confirms it, except in a `sole_admin` tenant (d10).
  Erase demotes at once and shreds after a second admin person (d4). An act against another admin
  is contestable (d8). Persons' and agents' own acts are not admin acts and keep their own rules: a
  person's issuance in their own root (ADR-0096 d1), the in-progress mode and commit (ADR-0030),
  `create_workspace` and proposals by agents (ADR-0095), and verdicts. It ships in v0.8.6.
  *Rejected:* model A (patch in place) and model C (urgent proposals with auto-revert), in the
  table at the end; C′, C's fail-closed variant, is B′'s rule under another name.

- **d2 — One envelope, `admin.act`, and the act decides its class.** Every admin act journals
  `admin.act {act_id, act, class, target, reason, actor_person, state, confirmed_by_person,
  sole_admin, cause}` in the commit of its effect. The existing event types (`key.issued`,
  `grant.issued`, `key.denied`, `admin.fix` and the rest) stay as the effect and name the `act_id`;
  ADR-0089 already does this for `admin.fix`. `class` is one of `narrowing`, `erase`, `widening`,
  `consent`, `against_admin`, `neutral` and is fixed per act in code, never sent by the caller; no
  act sits in two classes. `state` is `effective`, `pending_confirmation`, `confirmed`,
  `declined`, `expired`, `contested`, `settled`. `actor_person` is always known, since every admin
  key belongs to a person (d21). `cause` names a non-interactive origin (`upgrade`,
  `deactivation`, `settlement`, `recovery`) and is null for an act an admin took. Settlement rides
  ADR-0083 d8's To do flow: "Admin fixes to confirm" becomes "Admin acts to confirm", judged by
  ADR-0089's predicate (`crates/oml-app/src/app/fixes.rs:1031-1140`). A widening item carries
  "confirm" and "decline" and no revert, because nothing took effect. The lake's twin tables
  (ADR-0090 d18) gain the envelope; older journals replay unchanged. *Rejected:* a class sent by
  the caller, which lets a caller pick the lighter rule; a new event per act with no shared
  envelope, which is today's fourteen paths.

- **d3 — Narrowing takes effect at once and never reverts by itself.** The class: demote, retire,
  release and import rollback (ADR-0089); every deny on any workspace, user roots included
  (ADR-0096 d4, kept); `cut_off`; `disable_user` of a non-admin person; `close_deletion`, where the
  person's request is the consent; key revocation of a non-admin key (d14); connection revocation;
  ending sessions; lowering a limit or quota (d15); narrowing a binding or the federation policy;
  declining a pending or `sole_admin` act; lifting a denial (decided by the operator,
  2026-11-27). Content fixes keep ADR-0089's settlement by another person, unchanged; every other
  narrowing act is listed in the admin's To do as done and counted by doctor. *Rejected:* a timer that reverts narrowing (model C), which re-serves a leaked key the
  moment nobody ratifies its demotion.

- **d4 — Erase demotes at once, and the shred waits on a second admin person (Q8).** Erase becomes
  two effects. The act demotes every version of the claim at once, which contains the leak, as an
  ADR-0089 fix settled as fixes are. The shred runs only after a second admin person who counts
  (d11) confirms it; until then the bytes are kept and `admin.erase_shred_pending` reports the
  oldest. In a `sole_admin` tenant the shred runs at once, marked. A declined shred leaves the
  claim demoted and its bytes kept. This reverses ADR-0089 d2 and d16's erase at once (2026-11-14,
  2026-11-17). The operator's answer names a second **admin** person, where the brief named any
  second person. *Rejected:* shred at once, as today, which lets one admin destroy evidence alone;
  any reviewer person as the shred's confirmer, which the operator did not take.

- **d5 — Widening takes effect only after a second admin person confirms it.** The class:
  - issuing any key or grant that can read, write, approve or ratify, admin and `maintenance` keys
    included;
  - adding a grant anywhere, a person's root included (d6) and an in-progress subtree included,
    where a person holding reviewer in that subtree must also confirm;
  - a capacity (`grant_review`, `grant_curation`), on any workspace;
  - a new admin person, or an admin flag on an existing person (then also d7);
  - minting a connect code for any connector key, one in a person's root included (d6);
  - raising a limit or quota, clearing one, a later expiry, or a looser quota profile (d15);
  - accepting federation for a workspace, or widening the tenant's federation policy;
  - an export allowance, once built (ADR-0084 d10), and loosening the tenant's export policy.
    *(Note of 2026-12-03, decided by the operator, #463: `allow_export` and
    `widen_export_policy` are widening; tightening the export policy, `narrow_export_policy`, is
    narrowing under d3. ADR-0084 I9's note has the routes and events.)*

  A pending act's key value or connect code is printed once at issuance and authenticates or
  redeems nothing until confirmed (d23). Under `sole_admin` it takes effect at once, marked (d10);
  under a time box it takes effect at once for at most 24 hours (d13). *Rejected:* widening at
  once with a later review, which leaves every minted pair live until someone looks.

- **d6 — Reaching into a person's own root is widening: a second admin person confirms it, and the
  person's consent is not asked (Q9, re-derived).** Three acts reach a root: an admin-issued key
  naming `user: alice` in alice's root, any role the issuer ceiling admits (ADR-0044 d3); a grant
  or capacity on a node in alice's root (ADR-0044 d7, ADR-0045 d10); a connect code for a
  connector key in alice's root (ADR-0031 d7, d8). Each is widening under d5 and nothing more. The
  confirm screen names the root's person. A pending connect code is shown once at the mint, voids
  none of the person's own codes and redeems nothing until confirmed; the void that
  `mint_connect_code` performs today (`app.rs:11884-11890`) happens at confirmation, and ADR-0031
  d8's ten-minute life runs from the confirmation (decided by the operator, 2026-11-26: from
  the mint, a code would nearly always expire before a second admin saw it). This reverses ADR-0044 d3 and d7, ADR-0045 d10
  and ADR-0031 d7 and d8 only as far as adding the second admin's confirmation: an admin still
  issues a reviewer user key in another person's root once confirmed, and no consent class covers
  these acts. A person's own issuance and own codes in their own root never wait (ADR-0096 d1).
  - **Under `sole_admin`** (decided by the operator, 2026-11-25): a reach into a person's root
    takes effect at once, marked `sole_admin` (d10), and the root's person is notified in-product,
    as a To do item, in the act's own commit (d20).
  - **What a confirmed reach acts as** (decided by the operator, 2026-11-25, as is): keys a second
    admin confirmed in a person's root act like that person's own keys. Their approvals keep the
    own-root allowance, marked `same_user` (`app.rs:7453-7460`), and their reads are not counted
    as admin reads (d16). The operator accepted this residual; the security analysis states it.
  *Rejected:* the brief's recommendation, the person's acceptance for every reach and no
  admin-issued reviewer key or admin connect code in another's root at all, which the operator did
  not take; consent for grants only; as today.

- **d7 — Consent shrinks to the acts that bind a key or an address to a person (re-derived from
  Q9).** With reach moved to widening (d6), a person's acceptance is still needed only where an
  act makes something act **as** that person, as the operator's decisions of 2026-11-19 already
  require:
  - a link of a key to a person (ADR-0085 d16, as amended 2026-11-19), pending until the person
    accepts from their own console session;
  - a sign-in address for an existing person (ADR-0045's decision of 2026-11-19), pending until
    the person accepts;
  - an admin flag for an existing person: a second admin person confirms first (d5), then the
    person accepts the flag shown (ADR-0045's decision of 2026-11-20).

  Acceptance events record the provider subject and the session's age, so a forged acceptance can
  be told apart afterwards. *Rejected:* the brief's consent class, which also covered `--user` keys,
  grants, capacities and connect codes in a person's root; the operator moved those to d6.

- **d8 — An act against another admin takes effect at once, is contestable, and suspends the
  target's admin keys (Q5).** The class: revoking a key of another admin person; un-flagging,
  removing, disabling, or changing the entry of another admin person. *Amended by answer 2 of
  2026-11-27:* revoking another admin's key is final and suspends, contests and freezes nothing;
  the rest of this decision covers the flag, entry and disable acts.
  - **Revocation is final.** No value comes back, and that is the containment.
  - **Flag, entry and disable acts take effect at once and are contestable** through a
    contest-only sign-in: the target's provider sign-in still opens it when their entry is
    disabled or un-flagged, it matches the entry as it was before the act, and it does nothing
    but contest and read held notices. A contest restores the flag and sign-in only; it never
    restores a revoked key, and ended sessions stay ended.
  - **The target's admin keys are suspended at once** and stay suspended while the act is open; a
    contest does not lift the suspension (the brief's R4-B1 finding). When the act is settled
    confirmed, they are revoked (d21); when it is settled reversed, the suspension lifts.
  - **With three or more admin persons**, a third admin person who counts (d11) settles.
  - **With fewer than three, a freeze:** both parties lose widening; the initiator loses acts
    against an admin; both lose the admin read; both keep the other narrowing acts. The target may
    revoke the initiator's keys and end the initiator's sessions, both final, only from the
    contest-only sign-in, never through an admin key. Doctor raises `critical`. The operator settles
    from the host with `oml operator settle` (d19).
  - **A stolen key.** An attacker holding A's key un-flags B. B contests from the contest-only
    sign-in, regains the flag, revokes A's keys and ends A's sessions; the freeze already took the
    attacker's admin read. An attacker holding B's session who contests a fair act by A gets B's
    flag back and nothing more. The real B recovers the provider account, and the operator settles.

  *Rejected:* acts against an admin only after a second admin confirms (Q5(c)), which leaves a
  two-admin tenant unable to contain the other's stolen key; no operator settlement (Q5(b)), which
  makes a two-admin freeze permanent, since adding a third admin is widening and the freeze
  refuses it.

- **d9 — Neutral acts take effect at once with nothing to settle.** The class: a rescan (it
  triggers the server's scanner and never takes findings as input); doctor and count reads; the
  admin read, under d16's gate; creating a shared workspace; creating a crew; `set_workspace_crew`;
  crew metadata, the manager included while no served check reads it (`satisfies_manager_inequality`
  is called nowhere in `oml-app`); an allowlist entry for a new non-admin person, which reaches only
  that person's new root and the `universe` node, as an open sign-up does. *Rejected:* making a new
  person widening, which would make every open-sign-up-shaped invitation wait.

- **d10 — `sole_admin`: a tenant that has never had two live admin persons acts at once, marked,
  and leaves the state for good once a second admin person exists (Q2, re-derived).**
  - **When.** Computed by the fold from the journal's admin-entry events (`web.email_allowed`,
    `web.email_changed`, `web.email_accepted` with the admin flag), never from the state at
    migration. A bootstrap always names a person (d21), so the zero-person reading of the brief's
    recommendation does not exist: `sole_admin` means exactly one admin person ever.
  - **Effect.** Widening and the shred take effect at once, marked `sole_admin` on the act, the key
    and every grant, with a doctor line naming the tenant; a reach into a person's root also
    notifies that person (d6). A ladder ratification by the proposer's own person is admitted,
    marked (d17). Fixes stay unconfirmed and excluded from cuts, as today.
  - **Sticky.** Once two live admin persons have existed, the tenant never returns to
    `sole_admin`, except after a drop to one that the departing person confirmed, or a drop settled
    under d8. A recovery is not such a drop (d19).
  - **While any act against an admin is open**, widening is confirm-first even with one live admin
    person.
  - **When a second admin person arrives**, every marked act appears in their To do once their
    entry is seven days old (d11). A declined `sole_admin` act is revoked, which is narrowing and
    takes effect at once.

  *Rejected:* no `sole_admin`, which refuses widening until a second admin exists and breaks every
  one-operator server; a zero-person `sole_admin` with an unlinked bootstrap key, which d21 removes.

- **d11 — A second admin person counts only if their entry was accepted at least seven days before
  the act (Q10).** Seven days is a placeholder, chosen, not measured. The age is read from the
  acceptance event of the entry with the admin flag. A person created on the spot cannot confirm.
  The same age rule counts the shred's confirmer (d4), the third admin who settles a contest (d8)
  and the confirmer of a time box (d13). This reverses the acceptance of invented persons recorded
  on 2026-11-19 and 2026-11-20. An invented admin person confirms nothing for seven days, and
  making one is itself widening. An invented non-admin person settles a production fix only
  through a reviewer grant on the fix's workspace, which is widening that a second admin person
  confirms (d5). In a `sole_admin` tenant the founder can still invent a settler, marked (accepted
  by the operator, 2026-11-25). *Rejected:* anyone else (Q10(b)), which lets an invented person confirm; a
  lineage rule, which freezes the founding admin's widening for good.

- **d12 — A counted person is required for instruction verdicts, fix settlements and ladder
  ratifications; knowledge verdicts keep key-level R2 (Q3).** A key that counts as no person takes
  none of the three. Counting does not change: a session key counts as its user, a user key by the
  issuer walk of 2026-11-20, a tenant key only through an accepted link (`counted_walk` stops at a
  tenant key, `app.rs:4970`). A crew's agent reviewer key still approves knowledge in production
  (ADR-0001 d5, "Agents approve knowledge", 2026-11-14). The minted-pair attack is closed twice:
  the instruction verdict refuses a key that counts as no person, and issuing that reviewer key is
  widening. *Rejected:* every production verdict by a person (Q3(b)), which stops one admin's
  agents from reviewing each other; a tenant key counting as its crew (Q3(c)).

- **d13 — A narrow time box admits emergency read and write grants for at most 24 hours (Q4).** An
  admin person may issue, at once, `reader` and `submitter` grants in shared workspaces only, never
  into a user root or an in-progress subtree, with a mandatory `until` of at most 24 hours (a
  placeholder) that anything issued under the grant inherits. The time-boxed authority issues
  nothing. One open time box per actor person per workspace; one renewal, after which renewals are
  refused until a second admin person settles the first. No untimed twin exists, because untimed
  widening is confirm-first. Refused while any act against an admin is open and during a freeze.
  In a `sole_admin` tenant it adds nothing. *Rejected:* no time box (Q4(b)), which leaves a night
  incident in a multi-admin tenant waiting for a second admin to wake.

- **d14 — One plain revoke verb ends any key, and nothing more (Q6).** `POST
  /v2/keys/{key}/revoke {reason}` revokes one key: it authenticates nothing afterwards, on every
  path (bearer, OAuth token and refresh, connect-code redemption), and its open connections close.
  It journals `key.revoked {key_id, revoked_by_key_id, actor_person, reason, act_id, cause}`. No
  cascade: keys the revoked key issued keep working, and session keys come from the server issuer
  (d18), so revoking an admin key breaks no sign-in. The console offers one button on the admin
  one-key page and on the person's Keys page, and nothing else. Who: an admin person (a linked
  admin key or `<user>-admin`) on any key of the tenant, against another admin person's key d8's
  act (final, with no dispute or freeze, by answer 2 of 2026-11-27) and otherwise narrowing; and a person's `<user>-web` on the person's own keys, those that
  count as the person, as a person's own act and not an admin act (decided by the operator,
  2026-11-25).
  Refused: a session key (`session_key`; a session ends with its entry), a reserved key (it
  resolves on no route), an already revoked key (`revoked`). The body admits only `reason`, and
  unknown fields are `request.validation`, so `cascade` and rotation can be added later as new
  members without changing the verb. This reverses ADR-0079 d5 and its answers of 2026-11-12 ("no
  admin key ends another") and ADR-0096 d12's deferral of revocation (2026-11-24). *Rejected:* admin keys only (Q6(b)); no revocation (Q6(c)), which leaves a leaked admin
  key permanent; a cascade, which the operator deferred.
  *Note of 2026-11-25:* rotation is built in v0.8.5 as its own verb, `POST /v2/keys/{key}/rotate
  {grace_seconds?}` ([ADR-0096](ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md) d13), not as a member of this verb. Under this record's model
  rotation is neutral (d9): it grants nothing new, a key keeping exactly the access it held, so it
  takes effect at once and waits on no second admin person. Its refusals stay as built: a session
  key, a connector key, a revoked, cut-off or expired key. *Amended by the operator's decision
  of 2026-11-25 (ADR-0096 d13, the review round):* in v0.8.5 an admin rotates only its own admin
  key and tenant keys that name no person, and is refused another admin's key
  (`not_admins_key`) and a key in a person's root (`in_persons_root`). In v0.8.6 an admin's
  rotation of a key it would then hold the new value of, another admin person's key or a
  person's, falls under d6 and d8: it waits on a second admin person, as revoking another admin
  person's key does, since the rotating admin alone would then hold the key's only working value.

- **d15 — Raising a limit is widening; lowering it takes effect at once (Q7).** A raise, a cleared
  limit, a later expiry (which can revive a cut-off key) or a looser quota profile waits on a
  second admin person, and the console's limits form says "waits on another admin". A lower rate,
  an earlier expiry or a tighter profile is narrowing. This reverses ADR-0096 d4's limits form
  acting at once (2026-11-24) and ADR-0079 d5's "an admin key that is not the key itself" as the
  only condition (2026-11-12). Raising ADR-0095 d4's `workspaces` quota is a raise. *Rejected:*
  limits at once as today (Q7(b)).

- **d16 — The admin read needs a person-linked admin key or a session, counts its reads per
  person, and is suspended in a freeze (Q11).** A person sees on their own page a count of admin
  reads of their root, by month. Doctor warns past N pages per investigation (a placeholder).
  The explicit close of 2026-11-17, with no idle expiry, is kept. A `maintenance` key never reads.
  Reads through keys or connect codes a second admin confirmed in a person's root are that root's
  own reads and are not counted here (d6, decided by the operator, 2026-11-25).
  This reverses ADR-0089 d14's "no `used_by: person` requirement" (2026-11-14). *Rejected:* as
  today, with or without the per-person count (Q11(b), (c)).

- **d17 — Admins stay on the status ladder, and the ratifier must count as a person other than the
  proposer (Q12, re-derived).** ADR-0009 d3's two identities become two persons at ratification:
  the ratifier counts as a person (d12), and that person differs from the proposer's. Proposers
  stay as ADR-0095 d5 has them: an admin, a reviewer, or an agent reviewer key over MCP. **Decided by
  the operator, 2026-11-26:** when the proposing key counts as no person, the ratifier must also
  differ from the `actor_person` of the admin act that issued the proposing key, so one admin
  cannot propose through an agent key they issued and ratify through their own session. A ladder
  move is not an admin act: it keeps its own two-person flow whoever takes it, and ADR-0089 d2's
  "a ladder move is not a fix" stands. **Under `sole_admin`** (decided by the operator,
  2026-11-25), a ratification by the proposer's own person is admitted and marked `sole_admin` on
  the transition, so a one-person tenant still moves the ladder; the ratifier still counts as a
  person (d12). *Rejected:* the brief's recommendation, admins leave the
  ladder (Q12(a)), which the operator did not take; proposers limited to persons (Q12(b)); as
  today (Q12(c)), where two keys of one admin move it.

- **d18 — No service holds an admin key: a `maintenance` key reads counts, and a reserved server
  issuer issues session keys (Q13).**
  - **The server session issuer** is a reserved per-tenant key like ADR-0089 d17's revert key: no
    value, no credential, refused by `authenticate`, resolvable on no route. Its fixed issuable set
    is the four session-key shapes (`<user>-web`, `<user>-review`, `<user>-curate`,
    `<user>-admin`), not an admin role, and it issues them only for an accepted, unpending,
    undisabled entry, `<user>-admin` only for a confirmed admin flag or under `sole_admin`. It
    replaces `entry.added_by` (`crates/transports/oml-transport-http/src/web/auth.rs:372-377`) and
    open sign-up's `signup.issuer` (`auth.rs:626,676-705`), which is read and ignored for one
    release with a doctor note. Doctor flags any `key.issued` by it that is not one of the four
    shapes.
  - **The `maintenance` key role** reaches, in counts-only form, the reads `oml doctor` makes under
    an admin key today (`run_doctor`, `crates/bins/oml-cli/src/main.rs:6132+`): `/v2/web/users`,
    the `/v2/events` head, `/v2/review/queue`, `/v2/search`, `/v2/federation`,
    `/v2/workspaces/universe/tree`, `/v2/admin/usage/drift` and `/v2/admin/rescan`; plus `POST
    /v2/admin/rescan`, `/healthz`, `/readyz` and `/v2/whoami`. It never reaches `/v2/keys*`,
    `/v2/admin/memories/*`, `/v2/admin/investigations*`, `/v2/admin/fixes`, the full `/v2/events`
    tail, `/v1` or `/mcp`, and never serves claim text, key values, emails or key lists. It carries
    a request rate (placeholder 60 a minute). Issuing it is widening; it is revoked by d14. Doctor
    learns the role in the same release, so the drift, sign-up and rescan lines stay alive on the
    deployer; lines that list keys or addresses stay admin-only, run by a person.
  - **Conversion in place.** `POST /v2/keys/self/convert {to: maintenance}` admits only `admin →
    maintenance` under the key itself, keeps the hash, and journals a sealed `key.converted {from:
    admin, to: maintenance}` that the fold and the lake replay; it is never a migration `UPDATE`.

  This reverses ADR-0045 d6 (2026-11-04: session keys issued "by the server under the admin key
  that added the entry") and retires `signup.issuer` from ADR-0068 d1, a proposed record.
  *Rejected:* service admin keys refused only the admin read (Q13(b)); as today (Q13(c)).

- **d19 — Two host verbs, `recover` and `settle`, whose tokens go to files only (Q14).** Both write
  their token to a 0600 root-only file bound to the tenant id and one process start, never to
  stdout or journald, and notify per d20.
  - **`oml operator recover <tenant> --person <name> --email <address>`** runs only when no admin
    person of the tenant has signed in, and no admin key has authenticated, for 30 days (a
    placeholder). Every admin key belongs to a person (d21), so no bearer key outside a person can
    pin the tenant active. A 72-hour waiting period (a placeholder) follows, cancelled by any
    sign-in of an admin person of the tenant. It then revokes every admin key of the tenant,
    creates the named admin person, and journals `operator.recovery` with the window and the
    revoked keys. **It keeps the dormant admin entries' flags** (decided by the operator,
    2026-11-25). The consequence, stated: the recovered tenant has had two admin persons, so it
    leaves `sole_admin` (d10), and the new admin's widening needs the confirmation of a dormant
    admin who counts (d11). If the dormant admins never return, the new admin still narrows, takes
    neutral acts, fixes and reads, but cannot widen alone.
    - **The way out with one dormant admin.** The new admin un-flags the dormant admin, an act
      against an admin (d8). With fewer than three admin persons it freezes, and after 24 hours the
      operator confirms it with `oml operator settle`; the drop is then settled under d8, and the
      tenant is `sole_admin` again for the new admin (d10). The dormant admin is notified, by email
      at the settlement (d20), and may contest from the contest-only sign-in until then.
    - **With two or more dormant admins, an accepted limit.** The tenant then has three or more
      admin persons, so an un-flag is settled by a third admin who counts (d8), and no dormant one
      will; no freeze opens, so `oml operator settle` does not apply, and a second recovery never
      runs while the new admin signs in. The new admin's widening waits until a dormant admin
      returns. The operator accepted this limit on 2026-11-25.
  - **`oml operator settle <tenant> <act> --confirm|--reverse`** runs only on a freeze open for at
    least 24 hours (a placeholder). No sign-in cancels it; both parties are notified. Its only
    effect is to confirm or reverse the contested act; it issues no key and reads no content. It
    journals `operator.settlement`.

  *Rejected:* no host verbs (Q14(b)), which leaves SQL or a restore and drops d8's settlement.

- **d20 — Notices are in-product for everything, and email goes out only for recovery and
  settlement (Q15).** An act against an admin, offensive narrowing (d24), a recovery and a
  settlement each write a To do item and a `critical` doctor line. A reach into a person's root
  under `sole_admin` writes a To do item for that person (d6). A recovery or settlement notice
  is also emailed to every admin person of the tenant, since a dormant admin sees nothing
  in-product. The server sends no mail today, so the build adds settings for one outbound mail
  relay and its sender, one egress host, and the doctor lines `notice.mail_unconfigured` and
  `notice.mail_delivery_failed`. *Rejected:* email for every notice (Q15(b)); in-product only
  (Q15(c)), under which the recovery notice reaches no dormant admin and the waiting period cancels
  nothing.

- **d21 — Every admin key belongs to a person; when the person goes, the keys go (Q17, re-derived;
  stronger than the recommendation).**
  - **Issuance.** An admin key is issued only with `--person`, `used_by: person`, and a link to
    that person pending until the person accepts it (d7); it authenticates nothing until the link
    is accepted and, where widening applies, a second admin person confirms, except `GET /v2/whoami`,
    which answers it with its role and `used_by` and writes no authentication row (v0.8.7, 2026-12-02).
    `used_by: service` and
    an admin key with no person are refused (`admin_key_requires_person`). Services hold
    `maintenance` keys (d18).
  - **Deactivation and removal.** When an admin person deactivates or removes their own account,
    or asks for deletion and it is closed, their admin keys are revoked at once (`cause:
    deactivation`). When another admin disables, removes or un-flags them (d8), the keys are
    suspended at once and revoked when the act is settled confirmed; a reversed act lifts the
    suspension. Un-flagging counts as removal of the admin standing the keys depend on, so an admin
    key never outlives its person's admin flag (accepted by the operator, 2026-11-25); a person's
    own un-flag revokes their admin keys at once. The
    person's non-admin keys keep today's `disable_user` behaviour.
  - **Bootstrap requires a person.** `POST /v2/bootstrap/claim` requires `person` and `email`, and
    `oml bootstrap claim` and `oml quickstart` require `--person` and `--email`; a claim without
    them is `request.validation` naming the missing field and leaves no tenant. `scripts/quickstart.sh`
    and `scripts/poc-demo.sh` already pass both (`quickstart.sh:85`, `poc-demo.sh:153`); `oml
    quickstart` (`crates/bins/oml-cli/src/main.rs:5305-5318`) and the CI stack and compose jobs
    (`.github/workflows/ci.yml:288,330`) gain them. This reverses ADR-0089's decision of 2026-11-19
    that a bootstrap without `--person` yields an unlinked key, and ADR-0010 d3's issuance of any
    role, admin included, by any admin key (2026-10-29).
  - **What it removes.** The brief's rule 5 ("an unlinked bearer admin key keeps deny, revoking
    non-admin keys and neutral acts") has nothing left to govern: unlinked admin keys do not exist.
    `admin.fix_requires_person` stays only for a key whose link is pending.

  *Rejected:* the brief's recommendation, unlinked admin keys kept for narrowing and neutral acts
  (Q17(a)); unlinked keys confirm-first like any admin's (Q17(b)), under which no person could ever
  confirm as their second.

- **d22 — An admin key may be linked to its own holder's person by possession, in v0.8.6 (decided
  by the operator, 2026-11-25; the precondition of d21).** ADR-0085 d16 refuses a self-link (`self_link`,
  the operator, 2026-11-17) and admits links only from a console admin session. A one-admin tenant
  whose CLI key is not the ceremony's linked key then has no way to link it: the only admin is the
  one who would self-link. This record admits one case: `POST /v2/keys/self/link {user}`,
  called under the admin key itself (possession), names a person and sets a pending link that
  takes effect only when that person accepts from their own console session (consent, d7). Both
  proofs together give no reach the holder lacks: the holder already holds the key, and another
  person's acceptance is still theirs to give. It journals `key.linked_person` with
  `actor: self`. Every other link stays console-only with no self-link. It ships in v0.8.6 only,
  not in v0.8.5, so in a one-admin tenant the CLI key is linked in the upgrade window (Production
  migration): a key suspended as unlinked at the upgrade still reaches this route.

- **d23 — Pending widening is final when declined or expired.** A `pending_confirmation` key
  authenticates nothing on any path (bearer, OAuth token and refresh, connect-code redemption). A
  pending key takes no added grant, no limit change and no connect code. Pending grants live in a
  table of their own, so that no recall, review-queue, count or row-security query folds them in by
  forgetting a filter. Declined and expired are terminal; a late confirm never revives the act.
  Unconfirmed widening expires as declined after seven days, a placeholder that must exceed the
  notice escalation hours. The confirm screen shows role, grants, `used_by`, principal, the root's
  person (d6), the issuing person and the reason, and flags a principal equal to an existing
  person's name.

- **d24 — Offensive narrowing is loud.** Four acts raise a notice and doctor `critical` at once: a
  production fix with `loosens_guardrail`; disabling a person; revoking a person's key; denying a
  reviewer person's key. The notice is written in the act's own commit to every admin person and
  every reviewer person of the workspace concerned, so disabling the reviewers first cannot
  suppress it, and a notice to a disabled person waits for their contest-only sign-in. Doctor
  counts all narrowing acts by one actor person over a rolling 24 hours and flags more than N (a
  placeholder). In a `sole_admin` tenant the only admin recipient is the actor; reviewer persons
  alone see the notices, the price of the exception.

- **d25 — The last live admin person cannot be removed, on any surface.** An act that would leave
  the tenant with no live admin person is refused whatever the caller sends
  (`request.validation`, `details.field: admin`, `details.reason: last_admin`). The guard counts
  admin persons, and with d21 an admin key cannot outlive one. `keep_an_admin` stops being a
  field: v0.8.5 makes the guard unconditional over admin entries (d27 item 4), and v0.8.6 counts
  live admin persons. This reverses ADR-0045 d10's "the CLI under an admin key can still do it"
  (2026-11-04).

- **d26 — Every admin act carries a reason, scanned, in one field shape.** The field follows
  `bulk085/mcp`'s "`reason` when sent" shape (`5c4ce974`), scanned as a verdict's reason. In v0.8.6
  the wire takes a missing reason on narrowing and neutral acts as `reason: null`, counted by
  `admin.act_without_reason`. Widening, consent and against-an-admin acts require one, and the CLI
  prompts on a terminal; a `sole_admin` widening act without one is taken as `null`, so the
  quickstart and CI need no flag. The reason becomes required everywhere in a later named release,
  after the `oml-admin:issue-agent-key` skill and `oml-devops` pass one.

- **d27 — Four pieces land in v0.8.5, in this order (Q16).**
  1. **The read-only production counts** (Consequences, "Production migration"). No code; first,
     because they size everything else.
  2. **The deny's reason is stored** in `key.denied`, scanned like other admin reasons, in
     `bulk085/mcp`'s field shape. This completes ADR-0096 d4, which admits the reason without
     journalling it. It lands on `bulk085/console`, or after both lanes merge, since both change
     `crates/transports/oml-transport-http/src/lib.rs` and `bulk085/mcp` changes
     `docs/reference/event-catalog.md`.
  3. **The docs drift is fixed:** `roles-and-keys.md:84` (it means key revocation; connection
     revocation is built) and `:148` (demotion is built by ADR-0089), and a superseded note on
     ADR-0045 d12's demote route. It rebases after `bulk085/mcp`, which edits `roles-and-keys.md`.
  4. **The last-admin guard is unconditional** on every surface (d25), in `app/emails.rs` and
     `web/emails.rs`, in functions neither lane edits.

- **d28 — Kept, with no question.** ADR-0096 d4's deny on any workspace, gaining a stored reason;
  "an unconfirmed fix never expires" (2026-11-14); the explicit close of an investigation with no
  idle expiry (2026-11-17); ADR-0096 d1, whose admissible set (`reader`, `contributor`,
  `submitter`) the build gives `Issuance::PersonsOwn` as its own instead of the admin ceiling it
  borrows today (`app.rs:3624-3626`); ADR-0095 d3, d5, d6 and d7; ADR-0001 d5 as a whole, its
  exception 3 reading with d4's split shred and d16's person gate.

- **d29 — The admin console reaches parity with the CLI for creating workspaces and issuing keys
  in v0.8.6 (decided by the operator, 2026-11-25).** `<user>-admin` may:
  - **create a workspace anywhere in the tenant**, under `universe` included, which the admin
    Workspaces page refuses today. Creating a workspace is neutral (d9): at once, journalled as an
    `admin.act`, nothing to settle.
  - **issue keys with an admin key builder** that mirrors `oml keys issue`: role, grants
    (workspace, role, node or subtree, deny), default workspace, crew, principal, `used_by`, expiry
    and rate. An admin role takes the person d21 requires. Issuing any key or grant that can read,
    write, approve or ratify is widening (d5): it waits on a second admin person's confirmation,
    takes effect at once marked under `sole_admin` (d10), and a pending key answers `auth.invalid`
    with `details.reason: pending_confirmation` until confirmed (d23). The value is shown once on
    the review step's result, as the personal builder shows it.

  The builder reuses the approved personal KeyBuilder flow (template, form, review), adds the
  admin-only fields and a confirm-pending state; its mockups and design are part of the v0.8.6
  build. The CLI does not change: it already covers both. This reverses ADR-0070 d2's "the admin
  capacity mints no plain key" and ADR-0096 d12's deferral of the admin builder. *Rejected:* keep
  the console issuing nothing and send admins to the CLI, which the operator reversed; an admin
  builder that issues at once, which would bypass d5.

- **d30 — A key can start with its workspaces: existing ones picked at issuance, or new ones
  created in the same act (decided by the operator, 2026-11-25; v0.8.6, CLI and console).**
  Issuing a key through `oml keys issue`, `oml keys issue-agent`, the admin builder (d29) or the
  personal builder (ADR-0096 d1) can:
  - **pick existing workspaces**, each with its grant, and the default workspace. The CLI has this
    today; the admin builder gains it, and the personal builder keeps it inside the own root.
  - **create the key's new workspaces in the same step.** `--create-workspace <parent>/<name>`,
    repeatable, creates the workspace and writes on it the grants the key's role takes by default
    (a contributor reader and submitter, a submitter submitter, a reader reader, a reviewer
    reviewer), covering the subtree. The builders offer the same as a "new workspace" row.

  **The rule: the issuance is one act, and its strictest part decides when it applies.** The
  creations, the key and its grants commit together or not at all. Creating a workspace alone is
  neutral (d9), but inside an issuance it takes the issuance's state: when the key or a grant is
  widening (d5), nothing is created until a second admin person confirms, and the confirmation
  creates the workspaces, issues the key and writes the grants in one commit; under `sole_admin`
  it all applies at once, marked. A pending issuance reserves no name; a confirmation that meets a
  taken name answers `409 name.taken`, applies nothing, and the act waits until it is declined or
  expires (d23). A person's own issuance in their own root creates at once, as ADR-0044 d6 allows
  that person's keys, and is no admin act. Each creation journals `workspace.create` naming the
  `act_id`, and counts against the `workspaces` meter as d31 says. *Rejected:* creating at once and
  granting later, which leaves empty nodes behind every declined key; a creation that applies
  while the grant waits, which splits one act in two; a separate confirmation for the creation,
  which asks a second admin about a neutral act.

- **d31 — A grant may carry `create`, which lets its key create child workspaces under that node
  (decided by the operator, 2026-11-25; v0.8.6, CLI, console and MCP).** `--grant
  <workspace>:<role>:create` on the CLI, a checkbox per grant in both builders, and `create: true`
  on the grant in `POST /v2/keys`.
  - **What it admits.** A key whose effective access at the parent comes from a grant carrying
    `create` creates a child there, on HTTP, the CLI, the console and over MCP (`oml_write
    {create_workspace}`), beside ADR-0095 d3's own-root rule, which is unchanged. The child starts
    as ADR-0095 d3 says: `development`, mode `standard`, no crew.
  - **The key's grant on the child.** Under a grant covering the subtree, the child is already
    covered and no grant is written. Under a node grant, the create writes on the child the same
    grant, role, coverage and `create` included, journalled in the create's commit.
  - **Classes.** Granting `create` is widening (d5), whoever's key it is; a person's own issuance
    sets it only inside the own root, as a person's own act. A child created under the flag is
    neutral and needs no confirmation.
  - **Refusals.** Under a `frozen` parent the create is refused, `access.verb_ceiling` with
    `details.reason: parent_frozen`; under a denied node it is refused as any act there is. An
    admin key never carries a grant and so never the flag; the admin keeps its own create (d29).
  - **The quota.** Each child counts against ADR-0095 d4's `workspaces` meter. A child inside a
    person's root counts against that person's account, as today. **Decided by the operator,
    2026-11-25:** a child in the shared tree counts against the account of the person the creating
    key counts as (d12), and, for a key that counts as no person (a tenant agent key belongs to no
    account, ADR-0071 d1), against the account of the admin person whose act granted the flag.
    **Amended by the operator, 2026-11-27 (answer 8 of the second amendment of that date):** a
    flagged child in the shared tree is charged to no account; only the key's request rate bounds
    it, and doctor's `workspace.flagged_creates` counts it.
  - **Rate.** The key's `requests_per_minute` bounds how fast it creates, as for every create.

  This reverses ADR-0095 d3's "own root only" for flagged grants and its answer Q5 (2026-11-24),
  "no key creates a child in a shared workspace in v0.8.5", and ADR-0044 d6's rule that tenant
  keys create nothing. *Rejected:* creation wherever a key holds submitter (ADR-0095's rejected
  alternative to d3), which needs no grant of the right and lets every writer add permanent nodes;
  a role of its own for creating, which would split every grant table; a flag that is neutral to
  grant, which lets one admin hand an agent unbounded structure in shared trees; letting the child
  carry a wider grant than its parent's, which is escalation by creation.

## Consequences

### Answers that go together

- **Q2 with Q17.** A bootstrap names a person, so `sole_admin` starts at one admin person and the
  zero-person case is gone. The quickstart and CI pass a person (d21).
- **Q2's sticky rule and the confirm-first rule while an act against an admin is open** stop an
  un-flag from turning two admins into a `sole_admin` tenant.
- **Q5 needs Q6.** Without revocation, ending a key is impossible, and un-flagging does not stop a
  bearer admin key. With Q17, suspension and revocation follow the person.
- **Q5(a) needs Q14's settlement verb.** Recovery's dormancy gate never opens during a live
  dispute.
- **Q14 needs Q15's recovery and settlement email**; in-product alone reaches no dormant admin.
- **Q8 uses Q10:** the shred's second admin person counts after seven days.
- **Q4 is refused while an act against an admin is open and during a freeze**, and adds nothing
  under `sole_admin`.
- **Q9 with Q2:** in a `sole_admin` tenant, reach into a person's root takes effect at once,
  marked. In an open-sign-up tenant with one admin, ADR-0068 d3's "no second person can read" a
  root holds only against non-admins; the person is notified in-product (d6).
- **Q12 with Q3:** the ladder ratifier is a counted person, so minted pairs cannot ratify; with
  Q2, a one-person tenant ratifies its own proposal, marked (d17).
- **Q17 with Q13:** service admin keys become `maintenance` keys, so dormancy counts persons only.
- **Q17 with ADR-0085 d16's "no self-link":** a one-admin tenant links its CLI key only by d22, in
  the v0.8.6 upgrade window.
- **Q14 with Q17 and Q2:** recovery keeps the dormant flags, so the recovered tenant leaves
  `sole_admin`; with one dormant admin the way out is an un-flag that the operator settles, and
  with two or more it is an accepted limit (d19).

### Security analysis

- **Escalation.** Every widening path needs a second admin person who counts: minted key pairs,
  reach into a root, connect codes, new admins and limit raises. What remains: two colluding admin
  persons; a patient insider who waits out the seven days (bounded, not prevented); `used_by`
  attested by two admins instead of one.
- **Accepted residual: two admins can act as a person inside that person's root.** Once a second
  admin confirms, keys an admin issued in alice's root, or a connect code for her connector key,
  act like alice's own keys: a contributor and reviewer pair writes and approves there, marked
  `same_user` as own-root work, and alice's agents are served it as her reviewed steering. Reads
  through those keys or that code are not admin reads, so the count alice sees (d16) does not
  include them. The operator accepted this on 2026-11-25 and left it as is (d6). What remains
  visible is the confirmed `admin.act` naming both admin persons and the root; under `sole_admin`
  one admin does it alone, and the person gets an in-product notice.
- **A single admin's unilateral power.** Narrowing stays unilateral, since containment cannot
  wait, and d24 makes it loud. Erase alone destroys, and its shred now waits on a second admin
  person. Acts against an admin are contestable and freeze both sides below three admins.
  `sole_admin` is unilateral by definition, marked, and sticky.
- **Audit gaps.** Closed: unreasoned admin acts, dropped deny reasons, unmarked minted approvals,
  unkillable service admin keys. Remaining: host, database and lake reads below the journal
  (`docs/architecture/storage.md:41`; the lake KEK, `security.md:29`), and owner SQL in the
  runbooks until repair verbs replace it.
- **Lockout and recovery.** The last admin person cannot be removed (d25). Recovery needs 30 days
  of dormancy, a 72-hour wait that any admin sign-in cancels, and email notice (d19, d20). A
  recovered tenant keeps the dormant admins' flags, so its new admin cannot widen alone until a
  dormant admin returns or, with one dormant admin, the operator settles an un-flag (d19). A
  two-admin dispute freezes widening until the operator settles it.
- **Creating children (d31).** The escalation bound: a key creates only under nodes where its
  effective access comes from a grant carrying `create`, and the child carries the same grant or
  is covered by the same subtree grant, so the key never gains a wider role than its grant and
  never grants another key anything. Granting the flag is widening, so one admin cannot hand it out
  alone outside `sole_admin`. Flood limits: the `workspaces` quota, which also bounds depth, and
  the key's request rate; a workspace cannot be deleted, so a child stays for good. In-progress
  parents: a child lies inside the in-progress subtree and gains no audience of its own (ADR-0095
  d3), and granting the flag there is widening that a person holding reviewer there also confirms
  (d5). Frozen parents refuse the create; a `protected` parent admits it, and the child starts in
  `development`.
- **Liveness.** In a multi-admin tenant widening waits on a second admin, who counts only after
  seven days; for the first seven days after a second admin arrives, the founder's widening waits.
  A person's own issuance in their own root never waits.

### Production migration

**Read-only counts first** (d27 item 1), against production by the operator, never by a lane:

1. The server's version, whether open sign-up is on, and which key `signup.issuer` names, with its
   `used_by` and link state.
2. Every admin key: `used_by`, link state, credential, issuer, and which file holds it, both
   deployer files included; whether the operator's CLI key is the bootstrap key and linked; which
   admin keys authenticated in the last 30 days, persons and bearer keys apart.
3. Admin persons per tenant now, and whether a tenant has ever had two, from the journal (this
   decides `sole_admin`).
4. Admin-issued keys naming a `user` other than the issuer's person, reviewer role first.
5. Capacity grants by `<user>-admin` onto `<user>-review` or `<user>-curate` on a node in another
   person's root.
6. Connections opened from codes an admin minted for keys in a person's root.
7. Instruction verdicts and ladder ratifications by keys that count as no one; knowledge verdicts
   in `protected` and `frozen` workspaces by tenant agent reviewer keys, by issuer.
8. Open investigations, their ages, page counts and opening keys; unconfirmed fixes.
9. Live ladder proposals by admin keys, and by keys that count as no one.
10. Every caller of `oml keys issue`, `oml deny set`, `oml keys limit`, `oml bootstrap claim`,
    `oml quickstart` and `oml web allow` in `oml-devops`, the scripts, CI and the operator's skills.
11. Who runs `oml web allow`, how often, and how many entries are admin entries.

**Pre-upgrade operator steps**, before the v0.8.6 server reaches production:

1. **Check how the CLI admin key will be linked** (measurement 2). If it is the bootstrap key,
   linked at the ceremony, nothing is needed. If a second admin person exists, their console links
   it before the upgrade and the operator accepts. In a one-admin tenant neither path exists before
   v0.8.6, since ADR-0085 d16 refuses a self-link, so the key is linked in the upgrade window below.
2. **Ship the deployer step first.** The B′ release carries a new marker, `<!-- oml-deployer:
   post-step maintenance-key -->`. `scripts/release_markers.py` gains it beside
   `admin-rescan-record-held`, appended when the server's key-role set (a constant the build adds
   to the domain crate, read as `RULESET` is) differs from the previous stable tag's;
   `scripts/check_release.py` checks the marker rule in the publish job and a unit test reads the
   real constant. A deployer that does not know the name refuses the release (deployer README
   `:149-150`), so the server cannot reach production before `oml-devops` ships the step.
3. **Configure the mail relay** for recovery and settlement notices (d20), or accept
   `notice.mail_unconfigured` as a known warning.

**Upgrade-window step: link the CLI admin key** that the `oml-admin:issue-agent-key` skill uses
(Q17, d22; decided by the operator, 2026-11-25). After v0.8.6 starts, the operator runs `oml keys
link-self --person <operator>` under that key, which the upgrade suspended as unlinked and which
still reaches `POST /v2/keys/self/link`, then signs in to the console and accepts the link. The
step cannot lock the operator out of a one-admin tenant:

- **The console is the way in.** The operator's console sign-in does not depend on any admin key:
  the server issuer issues `<user>-admin` (d18), and an admin entry accepted before the upgrade
  counts as a confirmed admin flag. Every admin act the console serves, the acceptance included,
  works while the CLI key is suspended.
- **The guard counts persons.** Suspending admin keys removes no admin person, so d25 is untouched.
- **The suspended key keeps three routes**, `GET /v2/whoami`, `POST /v2/keys/self/link` and
  `POST /v2/keys/self/convert`, for 30 days (a placeholder), and doctor's
  `admin.key_unlinked_suspended` names it with the days left. Until the link is accepted, the
  issue-agent-key skill answers `auth.invalid` with `details.reason: suspended`, and keys are
  issued from no CLI. A key revoked after the 30 days is replaced by a new admin key issued to the
  operator's own person; that needs a linked admin key, so the 30 days are the window that matters.

**Converted in place, each journalled** at the first start of v0.8.6 or by the deployer's step,
never by a migration `UPDATE` that writes no event:

| What | Becomes | Event | Who writes it |
|---|---|---|---|
| The key in `/etc/oml-deployer/admin.env`, and the key in `/etc/oml/admin.env` | `maintenance`, same hash, so both files keep working through the cut | `key.converted {from: admin, to: maintenance}` | the `maintenance-key` post-step, under each file's key (d18) |
| Any other admin key `used_by: service`, `signup.issuer`'s included | `maintenance`, same hash | `key.converted`, `cause: upgrade` | the server's reserved key at first start |
| An admin key with no accepted link, not converted above | suspended at first start: it authenticates only `/v2/whoami`, `POST /v2/keys/self/link` (d22) and `POST /v2/keys/self/convert` (d18, so the deployer's post-step still converts a file key the first start suspended); revoked after 30 days (a placeholder) if still unlinked | `key.suspended {cause: unlinked}`, then `key.revoked {cause: upgrade}` | the server's reserved key |
| Admin-issued keys in another person's root, capacity grants there, and connections from admin-minted codes for keys there | in a `sole_admin` tenant: `confirmed`, marked `sole_admin`, no change in effect; otherwise `pending_confirmation`, on migration 0064's precedent, until a second admin person confirms (d6) | `admin.act {cause: upgrade}` | the server's reserved key |
| Open investigations opened by a key d16 refuses | closed | `admin.investigation_closed {cause: upgrade}` | the server's reserved key |
| Session keys issued under `entry.added_by` | unchanged until their session ends; the next sign-in issues under the server issuer | none | — |
| Admin entries accepted before the upgrade | count as confirmed admin flags, so the server issuer issues their `<user>-admin` | none | — |
| Live ladder proposals | kept; ratification applies d17 | none | — |
| Earlier `key.denied` events | read with `reason: null` | none | — |

Old journals replay unchanged; the fold computes `sole_admin` from the admin-entry events.

### Doctor lines

`admin.act_pending_confirmation` (count, oldest age); `admin.act_sole_admin` (the tenant and its
marked acts); `admin.act_without_reason` (count); `admin.act_expired` (declined by expiry, last 7
days); `admin.dispute_open` (`critical`, a freeze); `operator.settlement_due` (a freeze open at
least 24 hours); `admin.offensive_narrowing` (`critical`); `admin.narrowing_burst` (more than N
narrowing acts by one person in 24 hours); `admin.key_suspended` (count, by cause);
`admin.key_unlinked_suspended` (from the upgrade, with days left); `admin.erase_shred_pending`
(oldest); `admin.timebox_open` (open boxes and renewals); `admin.investigation_pages` (an
investigation past N pages); `admin.recovery_pending` (`critical`, a waiting period running);
`key.issuer_unexpected_shape` (`critical`, the server issuer issued another shape);
`signup.issuer_ignored` (one release); `notice.mail_unconfigured`; `notice.mail_delivery_failed`.
`oml doctor` learns the `maintenance` role and runs its counts-only reads under it.

### Bottleneck register

Rows the build adds to [limits](../reference/limits.md):

- **`sole_admin`** is folded per tenant from the admin-entry events and kept in a column; a check
  reads one row.
- **To do's "Admin acts to confirm"** reads `admin_acts` by `(tenant, state)`, indexed; one call
  within ADR-0083 d14's counts budget.
- **The narrowing burst** counts by `(tenant, actor_person, at)` over 24 hours, indexed.
- **Authenticate** reads the suspension and pending state from the key row it already reads: no
  added store call.
- **The per-person admin-read count** adds one counter write per admin-read page.
- **The seven-day age** adds one entry read per confirmation.
- **The time box** adds a timer over open boxes, one sweep a minute.

### Tests by sentence

Each red first, named after the sentence it proves:
`every_admin_act_journals_one_envelope_whose_class_the_act_decides`,
`a_widening_act_takes_effect_only_after_a_second_admin_person_confirms_it`,
`a_pending_key_authenticates_on_no_path_until_confirmed`,
`a_declined_or_expired_widening_never_takes_effect`,
`pending_grants_are_served_by_no_recall_review_or_count_query`,
`a_narrowing_act_takes_effect_at_once_and_never_reverts_by_itself`,
`erase_demotes_at_once_and_shreds_only_after_a_second_admin_person`,
`an_admin_key_in_another_persons_root_waits_on_a_second_admin_person`,
`an_admin_connect_code_for_a_key_in_a_persons_root_voids_nothing_until_confirmed`,
`a_link_and_an_address_for_an_existing_person_wait_on_that_person`,
`an_act_against_another_admin_suspends_the_targets_admin_keys_until_settled`,
`a_contest_never_restores_a_revoked_key`,
`below_three_admins_an_act_against_an_admin_freezes_both_sides`,
`the_target_revokes_the_initiator_only_from_the_contest_only_sign_in`,
`a_tenant_that_never_had_two_admin_persons_acts_at_once_marked_sole_admin`,
`a_tenant_that_had_two_admin_persons_never_returns_to_sole_admin_on_an_unflag`,
`a_declined_sole_admin_act_is_revoked_at_once`,
`an_admin_person_accepted_less_than_seven_days_ago_confirms_nothing`,
`an_instruction_verdict_from_a_key_that_counts_as_no_person_is_refused`,
`a_crew_agent_reviewer_key_still_approves_knowledge_in_production`,
`a_time_box_admits_reader_and_submitter_grants_in_shared_workspaces_for_at_most_a_day`,
`a_time_box_is_refused_while_an_act_against_an_admin_is_open`,
`one_revoke_verb_ends_any_key_and_cascades_to_none`,
`revoking_an_admin_key_breaks_no_sign_in`,
`raising_a_limit_waits_on_a_second_admin_and_lowering_it_takes_effect_at_once`,
`the_admin_read_is_refused_to_a_maintenance_key_and_counted_per_person`,
`a_ladder_ratifier_must_count_as_a_person_other_than_the_proposer`,
`an_admin_cannot_ratify_a_proposal_from_an_agent_key_they_issued`,
`the_server_issuer_issues_only_the_four_session_key_shapes`,
`a_maintenance_key_reads_counts_and_never_claim_text_keys_or_emails`,
`an_admin_key_converts_itself_only_to_maintenance_and_keeps_its_hash`,
`recovery_runs_only_after_thirty_days_without_an_admin_person_and_any_sign_in_cancels_it`,
`settlement_confirms_or_reverses_the_contested_act_and_nothing_else`,
`an_admin_key_is_refused_without_a_person`,
`an_admin_persons_own_deactivation_revokes_their_admin_keys`,
`a_bootstrap_claim_without_a_person_is_refused_and_leaves_no_tenant`,
`an_admin_key_links_to_its_holders_person_only_once_that_person_accepts`,
`removing_the_last_live_admin_person_is_refused_on_every_surface`,
`the_maintenance_key_marker_is_appended_when_the_key_role_set_changes`,
`a_reach_into_a_persons_root_under_sole_admin_takes_effect_at_once_and_notifies_the_person`,
`a_sole_admin_ratification_by_the_proposers_own_person_is_admitted_and_marked`,
`a_persons_web_session_revokes_the_persons_own_keys`,
`a_suspended_unlinked_admin_key_still_links_itself_and_converts_itself`,
`an_admin_entry_accepted_before_the_upgrade_still_opens_the_admin_console`,
`recovery_keeps_the_dormant_admins_flags`,
`the_admin_session_creates_a_workspace_under_universe_as_a_neutral_act`,
`a_key_from_the_admin_builder_answers_pending_confirmation_until_a_second_admin_confirms`,
`a_pending_issuance_creates_no_workspace_until_it_is_confirmed`,
`an_issuance_with_new_workspaces_creates_them_and_grants_the_key_in_one_commit_or_not_at_all`,
`a_key_creates_a_child_only_under_a_grant_that_carries_create`,
`a_child_under_a_node_grant_carries_the_same_grant_and_no_wider_role`,
`creating_a_child_under_a_frozen_parent_is_refused`,
`a_flagged_child_in_the_shared_tree_is_charged_to_no_account` (answer 8 of 2026-11-27),
`oml_write_create_workspace_reaches_a_shared_parent_only_through_the_create_flag`.

### The operator's answers of 2026-11-25 to the tensions

The five tensions the first answers created, and three readings, were put to the operator, who
answered each on 2026-11-25. Each answer is recorded where it applies.

1. **Reach into a root under `sole_admin`:** at once, marked `sole_admin`, and the person is
   notified in-product (d6, d10, d20).
2. **Confirmed keys in a person's root:** left as is. They act like the person's own keys, their
   approvals keep the own-root allowance, and their reads are not admin reads; the operator
   accepted the residual (d6, d16, Security analysis).
3. **The ladder under `sole_admin`:** a same-person ratification is admitted and marked (d17).
4. **Self-link:** confirmed, in v0.8.6 only; the CLI key is linked in the upgrade window, and
   Q16's list stays at four items (d22, d27, Production migration).
5. **Recovery keeps the dormant admins' flags:** the recovered tenant leaves `sole_admin`; the way
   out with one dormant admin is a settled un-flag, and with two or more it is an accepted limit
   (d19).
6. **Readings accepted:** un-flagging revokes or suspends that person's admin keys (d21); a person
   revokes their own keys (d14); under `sole_admin` the founder can still invent a fix settler,
   marked (d11).

7. **Readings decided on 2026-11-26:** the connect code's life runs from the confirmation (d6), and
   the ratifier differs from the admin who issued an agent proposer (d17).

### Pages, API and issues

- **OpenAPI:** `issueKey` and `createWorkspace` admit `<user>-admin` (d29); `issueKey` takes
  `create_workspaces[]` and a grant's `create` (d30, d31); the `oml_write` schema's
  `create_workspace` description names the flag (d31); `revokeKey` (d14), `convertSelf` and `linkSelf` (d18, d22), `confirmAdminAct` and
  `declineAdminAct`, `listAdminActs`, `contest` (d8); `issueKey` requires `person` for an admin key
  and answers `pending_confirmation`; `claimBootstrap` requires `person` and `email`;
  `auth.invalid` gains `details.reason: pending_confirmation` and `suspended`. The Rust and Python
  SDKs are regenerated.
- **Pages:** the admin key builder and the admin Workspaces page's create form (d29); both
  builders' workspace picker, "new workspace" rows and per-grant `create` box (d30, d31); To do's
  "Admin acts to confirm" with the confirm screen of d23; the one-key page's
  revoke button and the person's Keys page's; the contest-only sign-in page; the person's To do
  notice of a reach into their root under `sole_admin`; the limits form's "waits on another admin"; the
  person's count of admin reads of their root.
- **Docs:** `docs/architecture/roles-and-keys.md` (the `maintenance` role, the server issuer, the
  classes), `docs/operations/runbooks.md` (the host verbs), `docs/operations/upgrades.md` (the
  migration above), `docs/reference/event-catalog.md` (`admin.act`, `key.revoked`,
  `key.converted`, `key.suspended`, `operator.recovery`, `operator.settlement`).
- **The CLI and the skill:** `oml keys issue` prints the value once and then "waits on another
  admin" for a pending act; `oml bootstrap claim` and `oml quickstart` require `--person` and
  `--email`; `oml keys issue` and `issue-agent` take `--create-workspace <parent>/<name>`, `oml
  keys issue` takes `--grant <workspace>:<role>:create` and `issue-agent` `--create` on its one
  write grant (d30, d31); both take `--reason` and ask for one on a terminal (d26).
- **Issues:** the build is tracked in milestone v0.8.6; the v0.8.5 pieces in milestone v0.8.5.
- **The cost:** a multi-admin tenant's widening waits on a second person, who counts only after
  seven days; erase no longer destroys at once; a recovered tenant whose dormant admins never
  return cannot widen without the operator; every deployer and bootstrap caller changes once.

### Build notes for v0.8.6, from the v0.8.5 review (2026-11-25)

The three reviews of PR #518 found these, each left for the v0.8.6 build since each changes a
rule this record makes:

- **Disabled admin entries count toward the last-admin guard.** The v0.8.5 guard (d25, d27
  item 4) counts every admin entry that is not pending, a disabled one included, so a tenant whose
  other admin is disabled can still un-flag or remove its one working admin. v0.8.6 counts the
  admin persons d25 names, which leaves a disabled entry out.
- **`GET /v2/review/briefs` serves other persons' proposer key names.** Each proposal carries the
  proposing key's name, which tells a reviewer which key of another person proposed it; ADR-0095's
  `proposed_by` serves the key only to the same person. v0.8.6 aligns the two: the listing names
  another person's key no more than `proposed_by` does.
- **A same-person brief ratification outside a user root.** A person may ratify a brief proposal
  their own other key made when the brief lies outside their root, since the ratify route checks
  the key, not the person. d17's ladder makes the ratifier a person; v0.8.6 refuses the same
  person outside the own root, as a verdict's `same_person` does, or marks it under `sole_admin`.
- **Rotation by an admin of another admin's key or a person's** waits on d6 and d8, as d14's note
  says; v0.8.5 refuses both by name.

## Amendment of 2026-11-27: the core lane's questions (decided by the operator)

Decided by the operator on 2026-11-27, answering the questions the v0.8.6 core lane (PR #524)
left. Each answer is recorded here before the code that takes it.

- **(a) Lifting a denial is narrowing (d3).** It takes effect at once and waits on no one, as the
  denial it lifts did. The class table carries it as `lift_denial`; no admin verb lifts a denial
  yet (the start's rule 5 lift of ADR-0026 d15 is the server's, not an admin act).
- **(b) Declining a `sole_admin` widening act undoes it (d10, d23).** The decline is its own
  narrowing act (`decline_act`), and in its commit it applies the matching narrowing effect, each
  event naming the decline's `act_id`: an issued key is revoked (`key.revoked`); an added grant or
  capacity is revoked (`grant.revoked`, new); a connect code is voided (`connection.code_voided`,
  new) unless already redeemed, when the connection it opened is revoked; a raised limit is set
  back to the limits recorded in the act's target at the act (`key.limits_set`); an admin flag is
  taken off the entry (`web.email_changed` with `admin: false`), under the last-admin guard
  (d25). `not_declinable` is gone: every widening act is declinable while pending or taken at once
  under `sole_admin`.
- **(c) The core lane's six readings are accepted:**
  1. a state change re-journals `admin.act` with the same `act_id`, and the `admin_acts` row is
     the one record of the act;
  2. a decline is its own narrowing act, `decline_act`, journalled before the declined act's
     envelope in one commit;
  3. expiry is computed on read (`state_at`) and not journalled;
  4. pending grants live in `admin_acts.effect`, the table of their own d23 asks for;
  5. an admin's issuance (the act, the key, its grants and its connect code) is one atomic chain;
  6. `<user>-curate` acts count as admin acts.

## Amendment of 2026-11-27 (second): the core2 and issue lanes' questions (decided by the operator)

Decided by the operator on 2026-11-27, answering the questions the v0.8.6 core2 lane (PR #524) and
issue lane (PR #526) left. Each answer is recorded here before the code that takes it. Answers 1 to
7 and 9 are the lanes' recommendations; answer 8 is not, and amends d31's quota sentence.

1. **d8's "three or more admin persons" counts the live admin persons plus every open act's
   target.** A person un-flagged, removed or disabled by an act still open counts toward the three,
   so the act against them does not drop the tenant into the freeze by itself.
2. **Revoking another admin's key is final (d8, d14).** It suspends nothing and opens no dispute or
   freeze: the revocation is the containment, and the target keeps their flag, their entry and their
   other keys.
3. **A removed admin entry keeps its identity in the act's effect (d8).** The `remove_admin` act
   records the entry as it was (email digest, user, admin flag) in its effect, and the contest-only
   sign-in looks the act up by the signing-in address's email digest when no entry matches, so a
   removed admin can contest. A contest of a removal restores the entry with its flag and sign-in,
   as a contest of an un-flag or a disable does.
4. **An admin person disabling themselves is still refused (d8, d21).** A person ends their own
   admin standing by un-flagging or removing their own entry, which revokes their admin keys at
   once; a self-disable is refused, as before.
5. **d4's erase of a target that is not a promoted version records only the pending shred act,
   with no fix record.** The demotion half applies only to a promoted version; anything else has
   nothing to demote, and the act waits on its shred alone.
6. **d21: the person on an admin key must hold an admin flag.** An admin issuance names a person
   whose web entry is live and carries the admin flag; any other person is refused
   `request.validation` with `details.reason: admin_key_requires_admin_person`, naming the person.
   This holds at issuance and at the link's acceptance: a person whose flag came off before they
   accept the link cannot accept it, refused as a link is, `details.reason: not_admin_person`.
7. **A pending key whose default is a workspace the act creates gets the default at confirmation
   (d30).** The pending issuance names no default it creates (the key is read with no default
   while it waits). The confirmation's commit journals a new effect, `key.default_set {key_id,
   default_workspace_id, act_id}`, after the creations, so the key starts with the default its
   issuance asked for. A `sole_admin` issuance sets the default in its own commit, as before.
8. **A flagged (d31 `create`) child in the shared tree is not charged to any account's
   `workspaces` meter; only the request rate bounds it (not the lanes' recommendation).** A child
   inside a person's root counts on that person's meter as before. This replaces d31's quota
   sentence of 2026-11-25 for the shared tree. **Cost:** a tenant agent key holding the flag on a
   shared node is bounded only by its `requests_per_minute` (ADR-0079): at the default rate it can
   add a node a request, without limit over time, and the meter that bounds a person's own tree
   does not see it. The admin who grants the flag accepts that bound, and the doctor counts what
   flagged grants created: `workspace.flagged_creates` (info) lists, per creating key, the
   workspaces created in the shared tree under a `create` grant, so an admin sees the growth the
   meter does not.
9. **Every `create_workspaces[]` parent must already exist (d30).** No creation in one request
   nests under another creation of the same request; a parent the tenant does not hold, a
   creation of the same request among them, is refused as any unknown workspace is
   (`access.not_found`), before anything is journalled.

## Amendment of 2026-11-27 (third): the host and finish lanes' questions (decided by the operator)

Decided by the operator on 2026-11-27, answering the questions the v0.8.6 host lane (PR #529) and
finish lane (PR #530) left. Each answer is recorded here before the code that takes it. Answers 13
to 15, 17 and 18 are the lanes' recommendations; 16 and 19 accept every reading those lanes took.

13. **d19's token (decided by the operator, 2026-11-27).** At each start the server writes one
    operator token per tenant to a 0600 file only root reads, bound to the tenant id and that
    process start; a restart replaces it, so a token outlives no process. `oml operator recover`
    and `oml operator settle`, run as root, read the token and call an operator-only route, which
    refuses any bearer key and any other token. No admin key is involved, and the token is never
    printed, logged or journalled.
14. **d20's mail (decided by the operator, 2026-11-27).** Mail is plain SMTP to one local relay
    configured on the host, which handles TLS and authentication; the server holds no mail
    credential. The settings name the relay's host and port and the sender address. With no relay
    set, a recovery or settlement journals its notice and doctor reports
    `notice.mail_unconfigured`; a relay that refuses or cannot be reached is reported as
    `notice.mail_delivery_failed`, and the act it tells about stands.
15. **d7's link is a consent admin act (decided by the operator, 2026-11-27).** In v0.8.6 a link
    of a key to a person is journalled as an `admin.act` of class `consent` with a required
    reason (d26). The console's link form, the HTTP link body and every link caller send a reason;
    a link without one is refused `request.validation` with `details: {field: /reason, reason: required}`, as any admin act missing its reason is.
16. **The host lane's readings are accepted (decided by the operator, 2026-11-27).**
    - d12's check covers approvals only, so any reviewer may still reject an instruction.
    - A d13 renewal allows at most a first box and one renewal per person per workspace.
    - "The workspace concerned" in d24 is the denied node for a denial and the fix's workspace for
      a fix. Disabling a person or revoking a person's key notifies only admin persons.
    - The refusal names are `counts_as_no_person`, `issued_the_proposer`,
      `admin.read_requires_person` and the `/timebox` reasons.
17. **#508 N1: the issuer's person (decided by the operator, 2026-11-27).** At issuance the key
    record keeps the person the issuing key counted as, `issuer_person`, recorded the way
    `author_person` is at a write (#448). A key issued by a linked key counts as that person when
    it settles a fix, so a person cannot confirm a fix through a key their own other key issued.
18. **The confirm reason (decided by the operator, 2026-11-27).** `POST
    /v2/admin/acts/{act}/confirm` requires a reason, stored with the act (d26) as
    `confirm_reason`, so the console's confirm screen requires one too. A confirmation without
    one is refused `request.validation` with `details: {field: /reason, reason: required}`, as any admin act missing its reason is.
19. **The finish lane's readings are accepted (decided by the operator, 2026-11-27).**
    - A pending shred never expires.
    - A federation policy change that both widens and narrows is refused (`request.validation`)
      and must be sent as two acts.
    - Erase demotes every promoted version except a retirement, and a vocabulary claim's erase is
      refused with `lifecycle.demote_kind_unsupported`.
    - A held successor is not demoted while the shred waits.

## Amendment of 2026-11-27 (fourth): the host verbs and mail ship in v0.8.6 (decided by the operator)

Decided by the operator on 2026-11-27, the third batch of that day. Each answer is recorded here
before the code that takes it. Answers 21 and 22 are not the lanes' recommendations.

20. **v0.8.6 ships complete (decided by the operator, 2026-11-27).** d19, the host verbs, and d20,
    the mail, are built before the review.
21. **d19's dormancy is read from the request log (decided by the operator, 2026-11-27; not the
    recommendation, which was a `last_authenticated_at` the key row keeps).** `oml operator
    recover` is admitted only when the request log shows no admin key of the tenant authenticated
    in the last 30 days. Its costs, recorded:
    - The request log keeps 30 days (ADR-0042 d8), so the window equals the retention. The check
      fails closed when the log does not reach back the full 30 days, from a fresh install, purged
      rows or a gap: it refuses with a named reason, `operator.recover_refused` with
      `log_too_short`, and never reads a missing log as dormancy.
    - The log is read tenant-bound. Where its rows carry no tenant, the tenant is derived through
      the key id.
    - Doctor gets a line for the log coverage the check depends on.
22. **d19's completion is a background sweep (decided by the operator, 2026-11-27; not the
    recommendation, which was a second run of the verb).** The server completes a requested
    recovery once 72 hours pass with no admin sign-in, and any admin sign-in in the window cancels
    it. Its costs, recorded: the server holds a timer; the sweep is idempotent across replicas and
    restart-safe through one journalled completion per request; and doctor reports a request past
    its 72 hours that is not completed.
23. **The last lane's readings, all accepted (decided by the operator, 2026-11-27).**
    - A `maintenance` key carries no `used_by` constraint.
    - A conversion keeps the key's person link.
    - The server issuer is a reserved key of its own, apart from the revert key.
    - `link_self` is a consent act and needs a reason.
    - A pending or disabled entry gets no session keys.
    - `check_signup_policy` checks only that the tenant exists.

## Amendment of 2026-11-28: recovery's dormancy is read from a server authentication table (decided by the operator)

Decided by the operator on 2026-11-28, answering the question the v0.8.6 operator lane left on
answer 21: the request log ([ADR-0042](ADR-0042-every-request-logs-one-line-under-an-id-the-caller-may-name-and-metrics-stay-off-the-public-port.md))
is stderr JSON lines the server never stores, so nothing the server holds could show recover's
30 days. Each answer is recorded here before the code that takes it. Answer 24 is the lane's
recommendation; answer 25 accepts every reading that lane took, and answer 26 every reading the
recover lane took.

24. **The request log d19's dormancy reads is a server authentication table (decided by the
    operator, 2026-11-28).** It refines answer 21: "the request log" there is this table.
    - **Rows.** One row per tenant, key and UTC day, with a count: written at most once per key per
      day, the authentications of that day coalesced in memory, so the write costs one upsert per
      key per day. Rows are kept 30 days and a sweep purges older ones.
    - **Coverage** is the oldest retained row, bounded below by the install or migration time.
      `oml operator recover` fails closed with a named reason, `operator.recover_refused` with
      `log_too_short`, when coverage is under 30 days, and never reads a missing row as dormancy.
    - **Doctor** reads the coverage on every deployment.
    - **ADR-0042 d8.** This reverses d8's "the server holds no log" for authentication counts only;
      the request log itself stays stderr JSON lines. ADR-0042 carries the amendment note.
    - **The cost:** a new migration, whose number is reserved; one upsert per key per day, coalesced
      in memory, which joins the bottleneck register; and 30 days of tenant, key and day rows in the
      database.
25. **The operator lane's readings, all accepted (decided by the operator, 2026-11-28).**
    - The operator token files are 0600, owned by the server's user, in a 0700 directory.
    - The host verbs take a tenant id.
    - A tenant created after a start gets its token at the next start.
    - A freeze's 24 hours are measured from the act's `at`.
    - A settlement's recipients are every admin person and both parties, and its email goes to
      their entries' addresses and to a removed target's earlier address.
    - The mail relay's failure count is in memory, so a restart clears it.
26. **The recover lane's nine readings, all accepted (decided by the operator, 2026-11-28).**
    1. **The count.** Each process writes a key's row once a UTC day, at the key's first
       authentication that day, so a row's `count` is the writes that day, one per process that saw
       the key, and not the authentications. Dormancy reads only whether a row exists.
    2. **A row the server could not write.** The request it rode on goes on, the failure is counted
       in memory and the key's next authentication writes the row again. While the process counts
       any such failure since its start, `oml operator recover` is refused by name,
       `operator.recover_refused` with `log_write_failed`, since a missing row would read as
       dormancy. The count is the process's own, so the refusal is per replica: a replica that
       counted no failure admits the request, and a restart clears the count.
    3. **Coverage is deployment wide**, the oldest day any tenant's row holds. A day on which no key
       of any tenant authenticated, at the table's oldest end, shortens the coverage, and recover
       then refuses `log_too_short`. **A known limit, deferred to v0.8.8:** on a quiet deployment
       this can keep recovery refused; the fix, such as gap tracking against the install marker,
       is tracked for v0.8.8 as #531.
    4. **Cancellation.** Any admin authentication of the tenant on the request's day or after, an
       admin person's sign-in or an admin key's, cancels a requested recovery, as d19's dormancy
       reads both.
    5. **A live dispute.** Recover is refused `dispute_open` while an act against an admin is open
       (Consequences: Q5(a) with Q14).
    6. **The emails.** A recovery is emailed, and noticed in To do, at its request and at its
       completion; a cancellation journals `operator.recovery_cancelled` and writes no notice or
       email.
    7. **A completion that cannot add its person.** When the person's name or the address is taken
       while the request waits, the sweep refuses the completion by name (`person_taken`,
       `email_taken`), the request stays requested, and doctor reports it `admin.recovery_overdue`
       once its 72 hours pass.
    8. **The events.** `operator.recovery_requested` at the request, `operator.recovery_cancelled`
       at a cancellation, and `operator.recovery`, with the window and the revoked keys, at the
       completion.
    9. **The tests** arrived with the code rather than committed red before it.

## Amendment of 2026-11-28 (second): the review round's decisions (decided by the operator)

Decided by the operator on 2026-11-28, answering the four independent reviews of PR #527. Each
answer is recorded here before the code that takes it.

27. **The first-start migration rows in v0.8.6 (decided by the operator, 2026-11-28).**
    - **Built.** At the first start, before the unlinked sweep, the server's reserved key converts
      every admin key `used_by: service` to `maintenance` (`key.converted {from: admin, to:
      maintenance, cause: upgrade}`), so `signup.issuer`'s key and every other service key keep
      their hash and keep working as counts-only keys. A conversion lifts a suspension whose cause
      is `unlinked` in its own commit (`key.suspension_lifted {cause: unlinked}`), so a key the
      first start suspended still converts itself with `POST /v2/keys/self/convert` and then reads
      counts; a suspension against an admin (d8) is not lifted and still refuses the conversion.
      A key whose link awaits the person's acceptance (`link_pending`) is not swept: it is neither
      suspended as unlinked nor revoked after the 30 days, since its own pending link already keeps
      it from authenticating.
    - **Deferred to v0.8.8, with this note.** The migration table's rows "admin-issued keys,
      capacity grants and connections in another person's root become `pending_confirmation`"
      and "open investigations opened by a key d16 refuses are closed" are not built in v0.8.6.
      Until then such keys, grants and connections keep serving as they did before the upgrade,
      and such investigations stay open; the production counts (items 4 to 6 and 8) size them.
      Filed for v0.8.8 as #537.
28. **The private ancestors of a public node** are recorded in
    [ADR-0098](ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md),
    answer 4 of 2026-11-28 (decided by the operator, 2026-11-28).
29. **`sole_admin` never returns (decided by the operator, 2026-11-28).** Kept as decided at T5:
    no code sets `sole_admin` back to true. This is an **accepted limit** that narrows d10's
    "sticky" sentence and d19's "the way out with one dormant admin": after a settled drop to one
    admin person, or a departing person's own drop, the tenant stays out of `sole_admin`, and the
    one remaining admin person's widening waits on a second admin person who counts (d11). A
    recovered tenant whose one dormant admin is settled away therefore widens again only once a
    new admin person, flagged by a confirmed act, has counted for seven days.
30. **`sole_admin` acts in To do (decided by the operator, 2026-11-28).** A widening act taken at
    once under `sole_admin` is left out of "Admin acts to confirm" and out of the To do count, for
    every admin person. It stays in the admin acts list (`GET /v2/admin/acts`), where Decline is
    still offered and still undoes it (amendment of 2026-11-27, answer (b)). This narrows d10's
    "every marked act appears in their To do once their entry is seven days old" to the acts
    list.

## Note of 2026-11-28: the review round's deferrals and readings (decided by the operator, 2026-11-28)

The v0.8.6 fix lane A took these readings where the reviews of PR #527 found the build short of
this record and building the whole rule did not fit the round. Each fails closed. The operator
confirmed them all on 2026-11-28. Each deferral is filed for
v0.8.8: the in-progress reviewer confirmation as #535, rotation by another admin as #534, the
restored entry's `admin_since` as #536, answer 27's root-reach and investigation migration rows as
#537, and the one ADR-named test not yet added,
`an_admin_connect_code_for_a_key_in_a_persons_root_voids_nothing_until_confirmed` (d6's connect
code, whose life runs from the confirmation), as #538.

- **d5's in-progress reviewer confirmation is not built; such a grant is refused.** *Built in v0.9.1, answer 33 of the amendment of 2026-12-03, which supersedes this bullet.* An admin's
  grant, or an issuance's grant, on a node inside an in-progress subtree is refused
  `request.validation` with `details.field: /grants` and `details.reason: in_progress_subtree`
  wherever it would wait on a second admin person, instead of being confirmed by that admin
  person alone. A `sole_admin` tenant takes it at once, marked, as every widening act there (d10). The subtree's own people still issue their keys as persons' own acts. The two-party
  confirmation (a second admin person and a person holding reviewer there) is deferred to v0.8.8
  (#535).
- **d14's v0.8.6 rotation by another admin is not built; it stays refused.** *Built in v0.9.1, answer 32 of the amendment of 2026-12-03, which supersedes this bullet.* An admin's rotation
  of another admin person's key or of a person's key is still refused `not_admins_key` and
  `in_persons_root`, as in v0.8.5. The pending rotation, whose confirmation journals `key.rotated`,
  is deferred to v0.8.8 (#534).
- **d8's containment by the target.** From the contest-only sign-in, below three admin persons,
  the target revokes every live admin key of the act's initiator: its bearer keys, its
  `<user>-admin` session keys, which ends its admin sessions, and the act's own key. Each
  revocation is final, is sealed as the target with no key acting, and names the act. It is a form
  on the contest-only page (`POST /web/contest` with `act=contain`), not a route of its own, and
  it is never reached through an admin key. Ending the initiator's other sessions is not built.
- **A limit change that raises one limit and lowers the other is two acts (d15).** It is refused
  `request.validation`, as answer 19 refuses a federation policy change that does both. A
  confirmation applies only the members the act sent, over the key's limits as they stand then,
  and a decline sets back only those members where the key still holds the act's value.
- **A quota change is `raise_limits` or `lower_limits` (d15).** It is classed by the person's
  effective limit before and after, and `POST /v2/web/users/{user}/quota` takes an optional
  `reason`.
- **Declining an accepted `sole_admin` admin flag is an un-flag (d8, d10, d21).** The decline
  journals `unflag_admin` against that person, which is contestable and suspends their admin
  keys, or `unflag_own` for the decliner's own flag, which revokes theirs. It requires a reason.
- **An admin entry does not move to another user with its flag (d5, d8).** That change is refused
  on the `user` field and is sent as an un-flag, then a new admin entry.
- **An unlinked admin key is suspended (d21, d22).** `POST /v2/keys/{key}/unlink` on a bearer
  admin key suspends it as unlinked in the unlink's own commit, as the first start suspends an
  unlinked key. It then reaches only `/v2/whoami`, its self-link and its conversion. An accepted
  link lifts the suspension, and after 30 days the start revokes it. The unlink is not journalled
  as an admin act.
- **A contest restores the entry accepted (d8, answer 3).** The restored entry keeps its pinned
  provider subjects. Its `admin_since` restarts at the restoration, so the restored admin person
  counts as a second admin person again only after seven days. Keeping the original
  `admin_since` is deferred to v0.8.8 (#536).
- **A recovery's completion holds while a sign-in row is unwritten (d19, answer 26).** The sweep
  writes the process's unwritten authentication rows again first. While one is still unwritten it
  refuses the completion `log_write_failed`, and the request stays.

## Amendment of 2026-11-28 (third): the re-review's decision and readings (decided by the operator, 2026-11-28)

The re-reviews of PR #527 at 6d9cebaa found one finding the fix round left per process and nine
places where the build fell short of this record. The operator decided the first (D31); the
coordinator took the readings that follow, each marked **reading**, and each is recorded here
before the code that takes it. The operator accepted every reading on 2026-11-28.

31. **The recovery sweep's guard is per replica, an accepted residual (decided by the operator,
    2026-11-28; D31).** The sweep's refusal of a completion while a sign-in row is unwritten
    (`log_write_failed`, the note above) stays process-local, the same rule answer 26 item 2 sets
    for `oml operator recover`. **The cost:** in a deployment of more than one lead replica, or
    after a restart, another process's sweep may complete a recovery while an admin's sign-in row
    is missing, since that process counted no failure, and the completion then revokes every
    admin key of the tenant though its admin was not dormant. The upgrade guide and the operations
    runbook say to check `auth.log_write_failed` on every replica before trusting a pending
    recovery. A durable marker readable by every replica is not built.

- **`sole_admin` is replayed, not counted (reading; d10, d11, D29).** Migration 0078 recomputes
  `tenants.sole_admin` and each accepted admin entry's `admin_since` by replaying the tenant's
  admin-entry events (`web.email_allowed`, `web.email_changed`, `web.email_accepted`,
  `web.email_removed`, `web.user_disabled`, `web.user_enabled`) in journal order with the folds'
  own semantics: a tenant leaves `sole_admin` only at an allow, change or acceptance after which
  two distinct users hold an admin entry that is accepted and not disabled, as `fold_sole_admin`
  reads the table. A pending admin invitation never accepted, an admin entry moved to another
  user, and admin persons who held the flag one after another therefore keep `sole_admin`, which
  0077's count of every user ever named in an admin event cleared. 0078 sets the flag back to true
  where 0077 cleared it wrongly. This is not `sole_admin` returning (D29): the backfill was wrong,
  and no tenant the live fold took out of `sole_admin` gets it back. An entry's `admin_since` is
  the fold's: kept across a change that leaves it admin, accepted and under the same user.
  `scripts/ops/read_only_counts.sql` carries the identical replay as `sole_admin_after_upgrade`,
  a per-tenant count the operator reads on production before upgrading.
- **A quota is classed against the account's effective base (reading; d15).** Clearing a quota
  override, and assigning or clearing a quota profile, are classed by each quota's effective limit
  before and after: the account's assigned profile with its overrides, the sign-up profile in the
  sign-up tenant, or no limit. A clear that leaves the account under a looser base, or under no
  limit, is `raise_limits`. `PUT` and `DELETE /v2/admin/accounts/{account}/profile` go through the
  admin-act envelope: `raise_limits` when any quota rises, `lower_limits` when none rises, and a
  change that raises one quota and lowers another is refused `request.validation` as two acts. A
  pending assignment waits in the act's effect and applies at confirmation; a decline sets back
  the previous profile and overrides.
- **The in-progress refusal covers an issuance's own workspaces (reading; d5, #535).** An admin
  issuance whose `create_workspaces` names a parent inside an in-progress subtree is refused
  `in_progress_subtree` on `/grants` wherever it would wait on a second admin person, as a grant on
  an existing node there is.
- **A pending quota raise answers 202 (reading; d15, d23, d26).** `POST
  /v2/web/users/{user}/quota` answers 202 with the user's row and `admin_act {act_id, state}` when
  the raise waits on a second admin person, as `POST /v2/keys` does, and 200 when it took effect.
  The console says "The raise waits on another admin person." with a link to the act.
- **A maintenance key converting itself again is answered, not refused (reading; d18, D27).**
  `POST /v2/keys/self/convert` from a current-value bearer key that is already `maintenance`
  answers 200 with the key unchanged and journals nothing, so the deployer's post-step is
  idempotent after the first start converted its key. A key whose link awaits acceptance is
  refused `link_pending`: it converts only once the person has answered the link.
- **The deployer key is not the CLI key (reading; d18, d22).** The upgrade guide checks first that
  no deployer file holds the operator's CLI admin key, and `oml keys convert-self` warns when the
  key is an admin key used by a person, the one kind `link-self` links. Whether it is that person's
  only such key is not read: a suspended key reaches only `whoami`, its link and its conversion,
  and the API serves an admin key no listing of a person's keys.
- **An unlinked admin key is revoked by the minute sweep (reading; d21, d22).** The revocation 30
  days after the first start runs in the lead's periodic sweep as well as at a start, so a key
  past its 30 days is revoked within a minute and doctor's days left read true without a restart.
- **The admin pages read admin acts by filter and page (reading; Bottleneck register).** `GET
  /v2/admin/acts` takes `act`, `to_confirm` and `limit`, and the admin Workspaces page and the
  administration To do read only the acts they show.
- **A contest restores the entry's terms and disabled state (reading; d8, answer 3).** The
  restored entry also keeps its `terms_version` and its `disabled_at` from before the act.

## Amendment of 2026-11-28 (fourth): the final review's readings (decided by the operator, 2026-11-28)

The final re-review of PR #527 at 65cbabbe found that the replay of the third amendment left out
one event, and five smaller gaps; the fourth review round, at 5e1be70c, found that two of the
readings below fell short and that the completeness test kept its own list. The coordinator took
the readings that follow, each marked **reading**, and the operator accepted all of them, those of
the fourth round included, on 2026-11-28.

- **The replay reads every event whose fold writes the allowlist (reading; d10, d11, D29).** The
  third amendment's statement that "no tenant the live fold took out of `sole_admin` gets it back"
  under 0078 is false: 0078's replay left out `web.signed_up`, which the fold applies as an insert
  (`MetadataFold::WebEmailAllowed`), so a person who signed up and was later flagged admin by a
  `web.email_changed` was not counted, and 0078 put a tenant with two live admin persons back in
  `sole_admin`. Migration 0079 replays again with `web.signed_up` as an insert (never admin,
  accepted, not disabled), and a `web.email_changed` on an entry no earlier event names inserts
  that entry, so a history the replay cannot read is counted, not skipped. 0079's result replaces
  0078's. `scripts/ops/read_only_counts.sql` carries 0079's text, and the scripts' tests assert
  that the replay reads every event type the app seals with a fold that writes `web_emails`. The
  tests read which folds write `web_emails` from the match arms of oml-pg's `apply_fold`, those
  whose body, or a function of that file it calls, inserts, updates or deletes `web_emails` rows,
  so a new fold of that kind fails them until the replay reads its event (r3-new-3).
- **A profile raise's confirmation applies exactly what the act showed (reading; d15).** The
  confirmation of a pending `PUT` or `DELETE /v2/admin/accounts/{account}/profile` applies the
  act's `change`, the profile and its overrides whole, and only while the account's profile and
  every override equal the act's recorded `before`. Any other state, a lowering taken while it
  waited included, refuses the confirmation `request.validation`, `details.reason:
  changed_since`; the act stays pending until it is declined or expires, and the admin who wants
  the raise sends it again over the account as it now stands. A per-member merge, which the
  previous reading took after key limits (core-7), is not kept: an override the act restates
  under a new profile is part of what the confirmer reviewed, and clearing it while the act
  waited turned the confirmation into a raise to the new profile's default that nobody reviewed
  (r3-new-1). Comparing the whole state is the simplest rule that closes that class: the
  confirmation either applies what was shown, over the state it was shown against, or nothing.
  **The cost:** an unrelated narrowing taken while a raise waits now voids the raise, which must
  be sent again.
- **The same profile raise sent again answers the pending act (reading; d2, d15).** This record
  is silent on a retry of a pending raise. Read as ADR-0095 d5 reads a second proposal of the same
  move: a profile change identical to a raise that waits answers that act, 202 with its
  `admin_act`, and journals nothing, so a retry adds no second item to confirm. ADR-0095 refuses
  the duplicate `409 proposal.pending`; here the first answer is returned instead, since the
  route takes no Idempotency-Key and a client retrying after a timeout should read what it sent.
  A raise answers the pending act only when its change, its recorded `before` and its acting
  admin person are all the same as the pending act's (r3-new-2); a raise over an account that
  has moved since, or one another admin person sends, is an act of its own, so a resend is never
  answered with an act its confirmation can only refuse, nor credited to another admin. A key
  that counts as no person is never answered with a pending act. Two identical sends that race
  journal one act: the lookup runs after the chain head is read, and the act is sealed on that
  head, so the second of the two fails the chain check and answers `503` chain head contention
  (r4-new-3); its retry reads the pending act and is answered with it. A different raise for the
  same account is an act of its own.
- **The administration To do reads the clears it lists (reading; ADR-0098 d6).** Its "Done:
  public cleared" group reads the newest 20 `workspace_public_clear` acts by kind, since a clear
  takes effect at once and is never among the acts to confirm.
- **The unlinked admin key sweep reads the chain head first (reading; d21, D27).** Each pass reads
  the head before the tenant's admin keys, as the settlement reads it (store-6), so a link
  committed between the two reads fails the pass's chain and the retry reads the keys again.

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **Model A: patch each hole in place** | It leaves about fourteen paths under about six rules. Issuance stays one admin's act at once, so minted key pairs and new admin persons stay unilateral, and the next admin verb is the next hole. |
| **Model C: every emergency act is an urgent proposal that reverts unless ratified within N hours** | The timer fails open for the acts break glass exists for: an unratified demotion of a leaked key re-serves it, erase cannot join, a one-person tenant loses break glass every N hours, and it reverses "an unconfirmed fix never expires" (2026-11-14). It rewrites v0.8.4's fix build. |
| **C′: C with narrowing never reverting** | It is B′'s rule; B′ adds the envelope and the classes. |
| **The person's consent for reach into their root (Q9(a))** | The operator chose a second admin's confirmation instead (d6). |
| **Admins leave the ladder (Q12(a))** | The operator kept them, with a person as ratifier (d17). |
| **Unlinked admin keys kept for narrowing and neutral acts (Q17(a))** | The operator removed unlinked admin keys altogether (d21). |
| **A zero-person `sole_admin` with an unlinked bootstrap key (Q2(a) as recommended)** | A bootstrap now names a person (d21). |
| **Cascading revocation now** | The operator asked for one plain verb with room to add it later (d14). |
| **A timer that settles a two-admin dispute** | It reverts a fair containment when nobody acts; a freeze with host settlement fails closed (d8, d19). |

## Amendment of 2026-11-26: the public flag joins the widening and narrowing lists (amends d3, d5; ADR-0098)

Decided by the operator on 2026-11-26; recorded in [ADR-0098](ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md). Built in v0.8.6.

- **d5.** Marking a `protected` or `frozen` workspace public (`workspace_public_set`) is widening:
  it takes effect only when a second admin person who counts confirms it, and at once, marked,
  under `sole_admin` (ADR-0098 d6).
- **d3.** Clearing the flag (`workspace_public_clear`) is narrowing: at once, never reverting by
  itself, and it declines a pending set.

## Amendment of 2026-11-29: #539 lands before the release and import rollbacks (decided by the operator)

The v0.9.0 build plan left twenty decisions for the operator, who accepted every recommendation on
2026-11-29; [ADR-0085](ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md)'s
section of that date lists where each is recorded. This record holds
decision 19, **decided by the operator, 2026-11-29**.

- **Decision 19 — The two new admin acts of v0.9.0 are built on the corrected envelope.** v0.9.0
  adds two narrowing admin acts under d2's `admin.act` envelope and d3's class: the release
  rollback (ADR-0085 d13, #414) and the import rollback (ADR-0089 d2, #472). #539 corrects admin
  acts that read their state before the chain head, and #537 is the production migration's
  root-reach rows; both touch the code those acts extend.
  - #539 lands before either rollback is built. The rest of v0.8.7 runs after v0.9.0, or in the
    light lane beside it.
  - *Rejected:* adding two admin acts on the pattern #539 fixes, which would copy its fault into
    both.

## Note of 2026-12-03: deferrals built in v0.9.1

Each is built as this record and its amendments already decide it; no rule changes.

- **A contest keeps the restored admin's original `admin_since` (d8, d11; #536).** An un-flag, a
  removal and the decline of an accepted `sole_admin` flag record the target's `admin_since` in
  the act's `before`, and a contest's restoration, or a settlement that reverses the act, puts
  it back with the flag, so the restored admin person counts as a second admin person as before
  the act and the seven-day count does not restart. The restoration's `web.email_allowed` or
  `web.email_changed` carries `admin_since`. An act taken before v0.9.1 recorded none, and its
  restoration still starts the count at the restoration.
- **The ADR-named test of d6's connect code is added (d6, d23; #538).**
  `an_admin_connect_code_for_a_key_in_a_persons_root_voids_nothing_until_confirmed` runs an admin's
  mint for a connector key in a person's root on a tenant with two admin persons, over the
  authorization page: the pending code voids no earlier code and redeems nothing, and once a second
  admin person confirms it twenty minutes after the mint, its ten minutes run from the confirmation.
- **The investigation row of the production migration is built (d16; answer 27; #537, in
  part).** At each start, before the lead serves, the server closes every open investigation whose
  opening key counts as no person, or is no admin key now (a `maintenance` key included), as
  `admin.investigation_closed {cause: upgrade}` sealed by `oml-server` with no key, in the same
  per-tenant chain as the unlinked admin key sweep, its chain head read before the investigations.
  A revoked key's investigation is left as it stands. The root-reach row was deferred here
  until the operator decided it the same day (amendment of 2026-12-03, answer 34).

## Amendment of 2026-12-03: the v0.9.1 lane's questions (decided by the operator)

Decided by the operator on 2026-12-03, answering the questions lane B1a of v0.9.1 left (PR #575).
Each answer is **decided by the operator, 2026-12-03**, and is recorded here before the code that
takes it. Readings the build takes beyond the answers are marked **reading**.

32. **d14's rotation by another admin waits on a second admin person (#534).** An admin's rotation
    of another admin person's key, or of a key in a person's root (a user key, or a key linked or
    with a link pending to a person), is the widening act `rotate_held_key`. The new value is shown
    once at the act and authenticates nothing until a second admin person who counts (d11)
    confirms it; the key's own value keeps working until then.
    - (a) Declining a rotation that took effect under `sole_admin` restores the key's previous
      value: the key's hash is set back, with no grace, while the key still holds the act's new
      hash; otherwise the decline changes no key.
    - (b) The grace runs from the confirmation.
    - (c) The key's person gets a To do notice when the rotation takes effect, at the confirmation
      or at once under `sole_admin`.
    - (d) The target admin may confirm the rotation of their own key when they count (d11).
    - **Readings.** The confirmation applies exactly what the act showed: it is refused
      `request.validation` with `details.reason: changed_since` unless the key still holds the
      hash it held at the act and is still rotatable (not revoked, cut off or expired), and the act
      then waits until it is declined or expires (amendment of 2026-11-28, fourth, as for a profile
      raise). The notice is a `root_reach` notice, the kind a reach into a person's root already
      writes, so no notice kind is added. The rotation answers `admin_act {act_id, state}` beside
      the value, as an issuance does.
33. **d5's in-progress reviewer confirmation (#535).** An admin's grant, or an issuance's grant or
    created workspace, inside an in-progress subtree, outside `sole_admin`, waits on two
    confirmations: a second admin person who counts, and a reviewer person of that subtree. The
    `in_progress_subtree` refusal is removed.
    - The reviewer person is a person a live key of theirs that counts as them holds reviewer
      effective access for, on the node or an ancestor; no seven-day age is required. They must
      differ from the actor and from the second admin person.
    - They confirm from their own To do through the existing confirm route; an admin person who is
      also such a reviewer confirms in one role per act.
    - With no such person, the act waits until it expires.
    - `sole_admin` still takes the act at once, marked, with no reviewer confirmation.
    - **Readings.** The act's target names the in-progress nodes it reaches (`in_progress`), and the
      reviewer person must hold reviewer on every one. The two confirmations come in either order;
      the act stays `pending_confirmation` until both are recorded and applies at the second. The
      first is journalled as `admin.act` with the state unchanged and kept in the act's effect
      (`confirmations`), not as a state. A key that is not an admin key confirms only as such a
      reviewer person, and otherwise is refused `not_admin_person` as before; the reviewer's
      confirmation also carries a reason (answer 18). `GET /v2/admin/acts?to_confirm=true` answers
      such a reviewer person the acts that wait on them, and nothing else.
34. **The root-reach row of the production migration (#537).** At the first start of a tenant
    that is not `sole_admin`, an existing grant or capacity an admin key added on a node in another
    person's root is revoked into a pending `add_grant` act's effect, `grant.revoked` naming the act,
    and re-issued at that act's confirmation. A connection opened from a connect code an admin
    minted for a key in a person's root is revoked, `connection.revoked {cause: upgrade}`.
    - **Readings.** The acts are the server's, sealed under `oml-server` with no key acting and
      `cause: upgrade`; a revoked connection is journalled `connection.revoked` with `cause:
      admin`, naming the act, since its cause column admits no other. The row reads every start
      but touches only what predates admin acts: a grant whose `grant.issued`, or a code whose
      `connection.code_issued`, names an act (one an admin act issued since v0.8.6, this row's
      own re-issue among them) is left as it is, so a later start finds nothing. The re-issued
      grants take new ids. The admin-issued keys of the row are not changed: a key already
      authenticating is not made pending, since the answer names grants and connections only. A
      `sole_admin` tenant changes nothing, as the migration table says.
35. **Recovery coverage counts heartbeat days (#531; amends answer 24).** The server writes one
    heartbeat row per UTC day it runs, deployment wide, and records an install marker. A day with a
    heartbeat counts as covered whether or not any key authenticated that day; coverage is the
    contiguous run of heartbeat days ending today, bounded below by the install marker, and
    `log_too_short` is answered only when that run is under 30 days. A day with no heartbeat, the
    server down all day, is a gap and still shortens coverage, failing closed.
    - **Readings.** The run may end yesterday as well as today, so a read just after midnight,
      before the minute sweep writes the new day, is not a gap. The heartbeat is written at each
      start and at each pass of the minute sweep, an insert that is a no-op once the day is held.
      Migration 0090 fills the table with every day `key_authentications` holds, each tenant's
      rows read under its own row security, since a day a key authenticated was a day the server
      ran. The coverage read takes the newest 64 days, so doctor's `auth.log_coverage` reports at
      most 63 days.

## Note of 2026-12-04: the review of #594's readings (taken autonomously overnight, for operator confirmation)

The operator asked on 2026-12-03 for the backlog to be worked autonomously overnight. The review
of #594 found the defects these readings close. Each reading is **taken autonomously overnight,
for operator confirmation**, and is recorded here before the code that takes it. N15 and N16 were
confirmed by the operator on 2026-12-05; the other readings here still wait.

- **R-34a — The root-reach row reads the issuer (answer 34; review finding admin-1).** Answer 34
  names grants an admin key added. The row takes a grant only when its `grant.issued` names no act
  and was sealed by an admin key, or by a key now `maintenance` that d18 converted, other than the
  key holding the grant, or by no key at all. A child grant that d31 writes in a create's commit
  is sealed by the creating key itself, so no start takes it. A grant a person's own key issued
  is no admin's, and is not taken either. Every admin key's grant names its act since v0.8.6, so
  the issuer is a marker that does not move: a later start finds nothing.
- **N15 — Only the reviewer person's own key confirms (answer 33; review finding admin-2).** Confirmed by the operator on 2026-12-05. A
  reviewer person's confirmation is accepted only from a key `used_by: person` that is in no crew
  and has no profile, presented by its own value or as a web session: the person's web or review
  session key, or a key they use themselves. An agent key the person issued, and any OAuth
  connection's access token, are refused `not_admin_person`. So the key that receives a widened
  grant can never confirm it.
- **N16 — A subtree grant waits on every in-progress subtree it reaches (answer 33; d13; review
  finding admin-3).** Confirmed by the operator on 2026-12-05. A grant covering a subtree reaches each in-progress subtree below its node.
  The act's `in_progress` names the node when it lies inside one, and each in-progress root below
  it when the grant covers the subtree. The reviewer person must review every node named. One
  reach computation serves this and the time-box check of d13, which refuses a box that reaches
  any in-progress node.
- **Answer 33's To do, for an admin person who reviews (review finding admin-4).** An admin person
  who is also the subtree's reviewer person sees, in "Admin acts to confirm" and its To do count,
  an act a second admin person already confirmed that waits on them as its reviewer person. An act
  they already confirmed as its reviewer person is not offered to them again as its admin person.
- **N17 — The in-progress subtrees are read again at the confirmation (answer 33; review finding
  admin-5).** A confirmation of an act that adds grants or creates workspaces reads the in-progress
  nodes its grants reach again, after the chain head. When they differ from the act's
  `in_progress`, it is refused `request.validation` with `details.reason: changed_since`, as
  answer 32's reading refuses a rotation, and the act waits until it is declined or expires.
- **N18 — An export allowance in a person's root names that person (ADR-0084 d10, I9's note of
  2026-12-03; d6; review finding admin-8).** An `allow_export` act on a workspace inside a
  person's root names that person as its target's `root_person`. The confirm screen names them,
  and under `sole_admin` the act at once sends them the d6 `root_reach` notice.

## Note of 2026-12-04: the reviewer's confirmation row, after review round 1 of #594 (console-5, console-6; taken autonomously overnight, for operator confirmation)

Taken autonomously overnight on 2026-12-04, for operator confirmation (the operator's "Do things
as autonomously as possible over this night"). It amends the build of answer 33 of 2026-12-03.

- **What the row names (console-6).** Each act in To do's "Admin acts to confirm as a reviewer"
  names the grants a confirmation applies, role and workspace id each, from the listing's
  `grants`, as the admin Acts page does, beside the key and the reason, so two grants to one key
  are told apart and the reviewer sees the role that widens.
- **The read's cost (console-5).** To do reads `GET /v2/admin/acts?to_confirm=true` as the web
  session key on each Personal render, beside its other reads and concurrently with them, and
  `web_console_reads.rs` measures it with the reason. It stays unconditional: no count the page
  already reads says whether an act waits on this person as a reviewer, and adding one to
  `GET /v2/todo/counts` would move the same walk into the badge read that every page makes.

## Amendment of 2026-12-05: a disabled person's linked keys pass to a successor (#603; recommendations and 605-1, 605-6 decided by the operator on 2026-12-06, other review corrections for operator confirmation)

The operator decided on 2026-12-05, answering N14 and N19 of ADR-0085 ("management should be
passed to successor, for now, by default to admin"; the choice was *re-link + manage*). The
decision is **decided by the operator, 2026-12-05**:

- When a person is disabled, each tenant key linked to them is re-linked to a successor person in
  one journalled admin act. The successor is the admin by default, or another person named at the
  disable.
- The successor may rotate, narrow, widen or revoke the key, and approves through it again. The key
  regains `tip` only if the successor's standing allows (ADR-0085 R1, R4).
- Until the act takes effect, N14's and N19's refusals stay.

Everything below the decision is this record's specification of it, written 2026-12-05 and
**decided by the operator on 2026-12-06** as to the recommendations listed under "Decided by
the operator on 2026-12-06" at the end of this amendment. It was revised on 2026-12-06 after the
independent review of #605 (findings 605-1 to 605-17): the operator decided 605-1 and 605-6 that
day (items 9 and 10 of that list); the other findings (605-7 to 605-17 here) are corrected in the
text by the design lane and are **for operator confirmation**. S1(c) is a **reading** taken to close finding 605-11. ADR-0085 R8 records what the
re-link changes on the read and review paths.

- **S1 — The keys the act covers (605-1, decided by the operator, 2026-12-06; 605-11, reading).**
  At the act's seq, two sets, and a third the act names but does not move:
  - **(a) Linked keys.** Every key whose link to the person is accepted (ADR-0085 d16) and that is
    not revoked or expired. d16 links only a live tenant bearer key with `used_by: person`
    (`linkable_key` refuses `not_used_by_person`), so every linked key is one the person used
    themselves, and every one pauses (S5).
  - **(b) Issued keys.** Every live agent or service key (`used_by: agent` or `service`) whose
    `issuer_person` is the person and that is not a user, admin or session key. Each keeps its
    value and keeps working. Its `issuer_person` is re-pointed to the successor in the same act, so
    ADR-0085 R4 reads the successor and the key reads at `tip` again only where the successor
    qualifies.
  - **(c) Keys counted through a covered key.** A user key counts as the linked person of the
    tenant key that issued it (d12's counted walk). From the re-link's seq, a user key issued
    through an (a) key before that seq counts as no person: the seq of its `key.issued` is compared
    with the re-link's seq recorded on the (a) key's row, and a lower one counts as no person. It
    keeps working for what its grants allow. It counts in no two-person check as anyone; d12's acts
    that need a counted person (instruction verdicts, fix settlements, ratifications) refuse it as
    they refuse any key that counts as no person; and a knowledge verdict by it is refused
    `access.verb_ceiling`, `details.reason: counts_as_no_person`, so it approves nothing. *Reading:* the
    conservative choice, since its value is not the successor's and no one confirmed that it acts
    as the successor; pausing it would stop work its holder, a third party, still does. A user key
    the (a) key issues after the re-link counts as the successor, as any key it issues.

  Not covered: user keys in the person's own root, which the disable already cuts off (ADR-0068
  d8); admin keys, which d21 suspends or revokes with their person; session keys (`<user>-web`,
  `<user>-review`), which end with the person's sessions; and a link still pending to the person,
  which takes effect only when the person accepts it from their own console session, which the
  disable ended.
- **S2 — One act, `relink_keys`, at the disable or on its own.** The act journals `admin.act {act:
  "relink_keys", target: {person, successor, linked, issued, uncounted}}` (d2): `linked` lists
  the (a) keys, all of which pause, `issued` the (b) keys and `uncounted` the (c) keys. It is
  taken:
  - in the commit of the act that disables the person, after it: `disable_user` for a person who
    is not an admin (d3), `disable_admin` for an admin person (d8), and `close_deletion`, which
    disables first;
  - on its own, for a person already disabled (`POST /v2/web/users/{user}/relink-keys`): a person
    disabled before v0.9.2, a person who deactivated their own account with no admin acting, or a
    person whose earlier act was declined or expired.

  A disable that covers no key journals no `relink_keys` act. A pending re-link never holds the
  disable back: the disable is in force from its commit, and N14 and N19 hold until the re-link
  takes effect. The two acts share one commit, so a commit that fails leaves neither, and the
  admin retries both.
- **S3 — The default successor is the acting admin person.** With no `successor` named, the
  successor is the person the acting admin key counts as (d12). That person is accountable for the
  act and present at it, and the act itself carries their consent (S4), so the keys pass in the
  disable's commit with nothing left waiting. In a `sole_admin` tenant the acting admin person is
  the only one. The standalone act (S2) has the same default.
  - *Rejected:* the tenant's longest-standing admin person (the oldest `admin_since`), who must
    then accept separately, may be dormant (d19), and leaves the keys under N14 and N19
    meanwhile; and the key's issuer, most often the disabled person themselves.
- **S4 — The act's class depends on the successor.**
  - **To the acting admin person: `consent`, effective at once (605-7).** d7 asks the consent of
    the person a key will act as. Here that person is the actor, and the act is that consent. This
    is the one exception to ADR-0085 d16's `self_link` refusal and its console-only link: a link
    through `POST /v2/keys/{key}/link` keeps both refusals unchanged, and only `relink_keys` to its
    own actor passes. It is safe because no covered key gives the actor a credential or a reach
    without a second person: every (a) key pauses until a rotation that a second admin person
    confirms (S5), except under `sole_admin`; the (b) keys are agent and service keys, which
    approve only knowledge, at key level (ADR-0001 R2), where the issuer person enters no check, and
    read, inside their own grants, nothing the actor does not read already, since an admin person
    reads every workspace's tip (ADR-0085 R1(a)); and the (c) keys count as
    no person. The act may come from the actor's console session or from their person-linked
    admin key (d21), as every admin act may. From a session it records the provider subject and
    the session's age, as d7's acceptance events do; from a bearer key it records `via: bearer`
    and no session evidence.
  - **To another person: `widening`, then that person's acceptance (605-8).** A second admin
    person who counts (d11) confirms (d5), and the named successor accepts from their own console
    session (their `<user>-web` session key), as `accept_key_link` takes a link's acceptance, with
    the provider subject and the session's age recorded (d7). A bearer key or an OAuth connection
    is refused `access.verb_ceiling`, `details.reason: session_only`; any other person's session,
    the actor's and the confirming admin's included, is refused `details.reason: not_successor`.
    The act takes effect at the later of the two and stays `pending_confirmation` until then, each
    step journalled as `admin.act` with the state unchanged and kept in the act's
    `confirmations`, as answer 33's reading has it. One admin alone does not choose the person a
    key acts as, as d5 has one admin alone not issue it. Under `sole_admin` the confirmation is
    taken at once, marked (d10), and the successor's acceptance is still asked: d7 holds under
    `sole_admin`.
  - **Checked again where it takes effect (605-10).** At the confirmation and at the acceptance,
    after the chain head, the act reads again the person's disabled state, the successor's
    standing and the covered sets. When one changed since the act, the step is refused
    `request.validation`, `details.reason: changed_since`, `details.detail` `target_enabled`,
    `successor_disabled` or `keys_changed`, and the act waits until it is declined or expires.
    Enabling the person declines a pending re-link in the enable's commit.
  - A declined or expired act is final (d23). The keys stay under N14 and N19, and the acting
    admin's To do offers a new act.
- **S5 — A linked key pauses until rotated (605-9, 605-15).** Each (a) key is re-linked and
  suspended in the same commit (`key.suspended {cause: relink, act_id}`), and authenticates nothing
  until it is rotated. Its value is in the departed person's hands, and once re-linked it would
  count as the successor in every check that reads a person, approvals and two-person checks
  included (d12).
  - **The rotation.** The successor asks for it at `POST /v2/keys/{key}/rotate`, from their console
    session or a key of theirs, for a paused key of any role whose linked person is theirs; the
    personal Keys page posts there. It is the act `rotate_held_key` (answer 32), with
    `actor_person` the successor: an admin successor's waits on a second admin person who counts,
    other than the successor; a successor who is not an admin person waits on one admin person who
    counts; under `sole_admin` it takes effect at once, marked, and its value is shown once. A
    caller whose person is no longer the key's linked person is refused `access.verb_ceiling`,
    `details.reason: not_key_manager`.
  - **The pause ends only at the rotation.** The rotation's effect commit journals
    `key.suspension_lifted {cause: relink, act_id}`. No other path lifts a `relink` suspension,
    except the reversal of S11. The suspension cause `relink` is added to the cause enum and to the
    suspensions table's `CHECK`, with its `act_id`.
  - **A decline under answer 32(a) pauses the key again.** Declining a rotation that took effect
    under `sole_admin` and lifted a `relink` pause sets the key's previous hash back, as 32(a)
    says, and journals `key.suspended {cause: relink, act_id}` in the decline's commit, so the
    departed person's value never works again unpaused.
  - The rotation's confirm screen says that the key's held rows, written by the departed person,
    are readable through it as their author.
- **S6 — What the re-link changes, and what it keeps.** In the commit the act takes effect, each
  (a) key gets `key.relinked {key_id, from_user, to_user, act_id, paused: true}` and each (b) key
  `key.issuer_relinked {key_id, from_user, to_user, act_id}`, journal events in ADR-0090 d4's
  class. An (a) key's linked person becomes the successor, and a (b) key's `issuer_person`; each
  row records the re-link's seq. From that seq an (a) key counts as the successor (d12) wherever a
  person is read, ADR-0085 R4 reads a (b) key's re-pointed `issuer_person`, and the counted walk
  stops at an (a) key for the (c) keys. Nothing before it is rewritten: every earlier event, and
  each held row, verdict and proposal, keeps the person in force at its own seq.
- **S7 — Pending acts the key started.** The re-link cancels, re-attributes and settles nothing:
  - held rows the key wrote stay held, authored by the key and counted as the departed person; a
    reviewer person, the successor included, reviews them as before;
  - proposals the key made that wait on another person (a release candidate, a gate-list
    proposal, a ladder move, an edge proposal) stay pending with the departed person as proposer.
    The successor may withdraw or reject them, which narrows, through the key or a key of their
    own. They may ratify or publish one only through a key of their own: a key never settles what
    it started, whatever person it now counts as, and such an attempt is refused
    `access.verb_ceiling`, `details.reason: own_proposal` (605-16);
  - admin acts pending with the key as their target (a grant to it, a raised limit) stay pending,
    and their confirm screen names the key's person now. A confirmation reads the key's linked
    person and `issuer_person` again after the chain head, and refuses `request.validation`,
    `details.reason: changed_since` when either changed since the act, as answer 32's reading
    refuses a rotation. A rotation of the key pending under answer 32 at the re-link is refused
    the same way.
  - S1 leaves admin keys out, so no admin act the key started is pending.
- **S8 — The notice to the successor.** In the commit the re-link takes effect, the successor gets
  a To do item, `relinked_keys`, in-product (d20). It names the departed person and each key with
  its name, role, grants, binding, `used_by`, whether it is paused and when it last authenticated,
  and for an issued key says: "The previous person may still hold this key's value." It offers
  Rotate and Revoke for each paused key, and Reads, Revoke and Keep for each key that is not
  paused (605-17). The item stays until each paused key is rotated or revoked and each other key
  is revoked or kept. A named successor who is not the actor first gets "Accept management of <n>
  keys from <person>", with Accept and Decline. d24's notice for the disable names the successor
  and the number of keys. No mail is sent (d20).
- **S9 — Surfaces.**
  - **API.** `POST /v2/web/users/{user}/disable` and `.../deletion/close` take an optional
    `successor` (a user name; the actor's person when absent) and a `reason` (d26). Each answers
    `relink {act_id, state, successor, linked, issued, uncounted}` beside its fields today, with
    `relink: null` when no key is covered. `POST /v2/web/users/{user}/relink-keys {successor?,
    reason}` is the standalone act. The named successor accepts at a new `POST
    /v2/admin/acts/{act}/accept`, from their console session alone (S4), and declines at `POST
    /v2/admin/acts/{act}/decline`; the second admin person confirms at `POST
    /v2/admin/acts/{act}/confirm`. `GET /v2/keys` serves each re-linked key's `relinked_from`, the
    departed person's user name, and `paused: "relink"` while paused.
  - **CLI.** `oml web disable <user> [--successor <person>] --reason <why>` and `oml keys relink
    --from <user> [--to <person>] --reason <why>`. `oml admin acts` lists the act and `oml admin
    confirm` confirms it. The successor's acceptance stays in the console (S4).
  - **Console.** The admin Users page's disable form gains "Successor for linked keys", a select
    of live persons whose default is "The acting admin". It shows "<n> linked keys pass to the
    successor and pause until rotated; <m> keys issued by this person pass to the successor" before
    the post. A disabled person's row with covered keys and no re-link offers "Pass linked keys".
    The admin Keys page shows "Managed by" and, for a re-linked key, "from <person>". The
    successor's personal Keys page lists the keys under "Passed to this user", each with the
    actions S8 names, and a paused key reads "Paused until rotated". The copy follows the neutral
    voice.
  - **MCP.** No tool: an agent re-links nothing (ADR-0085 R1).
- **S10 — Refusals (605-16).** Each journals nothing:
  - a successor that is unknown, disabled or removed, or is the disabled person:
    `request.validation`, `details.field: successor`, `details.reason` `successor_unknown`,
    `successor_disabled` or `successor_is_target`;
  - the standalone act on a person who is not disabled: `request.validation`, `details.reason:
    person_not_disabled`; on a person with no covered key: `details.reason: no_linked_keys`;
  - a second act while one covering the same person is pending: `request.validation`,
    `details.reason: relink_pending`;
  - an acceptance from a bearer key or an OAuth connection: `access.verb_ceiling`,
    `details.reason: session_only`; from any session but the named successor's:
    `details.reason: not_successor`;
  - a confirmation or acceptance after the target, the successor or the covered sets changed:
    `request.validation`, `details.reason: changed_since` (S4);
  - a rotation by a caller who no longer manages the key: `access.verb_ceiling`,
    `details.reason: not_key_manager` (S5);
  - a settlement through the key of a proposal it made: `access.verb_ceiling`,
    `details.reason: own_proposal` (S7);
  - a knowledge verdict by a key that counts as no person under S1(c): `access.verb_ceiling`,
    `details.reason: counts_as_no_person`.
- **S11 — A reversed disable of an admin person undoes the re-link (605-6, decided by the operator,
  2026-12-06).** A `relink_keys` act taken in the commit of `disable_admin` (d8) takes effect at
  once, as S4 says. When that act against an admin is settled reversed, by a contest's settlement
  under d8 or by `oml operator settle --reverse` (d19), the settlement's commit undoes the re-link,
  each step journalled:
  - each (a) key is re-linked back to the restored admin person (`key.relinked {cause: reversal}`);
    a key never rotated since the re-link has its pause lifted (`key.suspension_lifted {cause:
    relink}`), and a key rotated since stays paused, since its value is now the successor's, until
    the restored person rotates it;
  - each (b) key's `issuer_person` is re-pointed back (`key.issuer_relinked {cause: reversal}`);
  - the (c) keys count again through their (a) key;
  - a key the successor revoked stays revoked, and the restored person gets S8's notice for the
    keys that returned.

**Enabling a person who is not an admin** leaves the re-link in force: the keys stay with the
successor, and the enable form offers a re-link back to the person, which is S4's act to another
person.

**Doctor lines.** `admin.relink_pending` (count and oldest age of re-link acts waiting on a
confirmation or an acceptance); `keys.disabled_person_unmanaged` (warning: keys linked to or issued
by a disabled person with no re-link act in force, with the count and the persons, which read and
review as N14 and N19 say); `keys.relink_paused` (count and oldest age of re-linked keys paused
until rotated). `binding.reviewer_tip_lapsed` keeps naming each key that reads as `latest`.

**Bottleneck register.** The disable's commit reads the person's linked keys by `(tenant,
linked_user)` and their issued keys by `(tenant, issuer_person)`, both indexed, and writes one event
per covered key: a person with many keys makes one commit of that many events, bounded by the
tenant's `keys` quota (ADR-0068). The re-link adds no read to authentication: the linked person,
the issuer person and the re-link's seq are on the key row read today (ADR-0085, note of
2026-12-04, #587).

**Tests by sentence.** Each red first:
`a_disable_relinks_each_linked_key_to_the_acting_admin_in_its_own_commit`,
`a_relink_to_the_acting_admin_takes_effect_at_once_as_consent`,
`a_link_through_the_link_route_still_refuses_a_self_link`,
`a_relink_to_another_person_waits_on_a_second_admin_and_the_successors_acceptance`,
`a_relink_acceptance_from_a_bearer_key_is_refused`,
`the_actor_cannot_accept_for_the_successor`,
`a_relink_under_sole_admin_still_waits_on_the_named_successors_acceptance`,
`a_declined_relink_leaves_the_keys_refused_as_n14_and_n19_say`,
`a_relink_confirmation_refuses_changed_since_after_the_person_is_enabled`,
`a_relink_acceptance_refuses_changed_since_after_the_successor_is_disabled`,
`enabling_the_person_declines_a_pending_relink`,
`a_linked_key_pauses_until_rotated`,
`the_rotation_of_a_paused_key_lifts_the_pause_with_suspension_lifted_cause_relink`,
`the_rotation_of_a_paused_key_waits_on_an_admin_person_other_than_the_successor`,
`a_non_admin_successor_rotates_a_paused_reviewer_key_from_the_keys_page`,
`a_decline_of_a_sole_admin_rotation_pauses_the_key_again`,
`an_issued_agent_key_keeps_its_value_and_reads_at_tip_where_the_successor_qualifies`,
`an_issued_agent_key_reads_as_latest_where_the_successor_does_not_qualify`,
`a_user_key_issued_through_a_relinked_key_counts_as_no_person`,
`a_knowledge_verdict_by_a_user_key_counting_as_no_person_is_refused`,
`a_user_key_issued_through_a_relinked_key_after_the_relink_counts_as_the_successor`,
`a_relinked_key_never_ratifies_a_proposal_it_made_before_the_relink`,
`a_confirmation_refuses_changed_since_when_the_keys_person_changed`,
`a_reversed_disable_of_an_admin_returns_the_keys_and_lifts_only_unrotated_pauses`,
`the_successor_gets_a_relinked_keys_notice_in_the_acts_commit`,
`keep_is_not_offered_for_a_paused_key`,
`admin_and_session_keys_are_not_relinked`,
`a_relink_names_no_unknown_successor`,
`a_relink_names_no_disabled_successor`,
`a_relink_names_no_successor_that_is_the_target`,
`a_standalone_relink_of_a_person_not_disabled_is_refused`,
`a_standalone_relink_of_a_person_with_no_covered_key_is_refused`,
`a_second_relink_while_one_is_pending_is_refused`,
`a_rotation_by_a_caller_who_no_longer_manages_the_key_is_refused`,
`enabling_a_person_who_is_not_an_admin_leaves_the_relink_in_force`,
`doctor_names_keys_of_a_disabled_person_with_no_relink`.

### Decided by the operator on 2026-12-06

The operator accepted each recommendation of 2026-12-05 (items 1 to 8) and answered two findings of
the review of #605 (items 9 and 10); the specification above takes each one.

1. **The class split (S4).** The re-link to the acting admin person is consent, effective at once;
   to another person it is widening, then that person's acceptance.
2. **The default successor (S3)** is the acting admin person.
3. **A linked key pauses until rotated (S5),** so the departed person's copy of its value never
   acts as the successor.
4. **Agent and service keys keep their value (S1(b)),** and the successor's notice (S8) says the
   departed person may still hold it.
5. **No "no successor" option at the disable (S2).** To end a key, the successor revokes it, which
   narrows at once.
6. **A self-deactivation passes nothing until an admin acts (S2),** and
   `keys.disabled_person_unmanaged` names the person meanwhile.
7. **Enabling a person again leaves the re-link in force,** and the enable form offers a re-link
   back to the person; a reversed disable of an admin person is item 10.
8. **The rotation of a paused key by a successor who is not an admin waits on one admin person
   (S5).**
9. **The act covers the linked keys and the issued keys (605-1; S1).** The person's linked keys
   pass to the successor and pause until rotated; every live agent or service key the person
   issued has its issuer person re-pointed to the successor in the same act, keeps its value and
   keeps working, and reads at `tip` again only where the successor qualifies.
10. **A reversed disable of an admin person undoes the re-link (605-6; S11).** The re-link takes
    effect at once, as item 1 says; a reversed settlement undoes it in its own commit: the keys
    return to the restored admin person, a paused key is unpaused only if it was never rotated,
    and every step is journalled.

Not decided by the operator, and **taken by the design lane, for operator confirmation**: the
corrections 605-7 (the consent class at the acting admin person), 605-8 (widening to another
person), 605-10 (the re-check where it takes effect), 605-15 (the pause), 605-16 (`own_proposal`
and the refusals of S10) and 605-17 (the notice that stays until each paused key is rotated or
revoked), each in the text of S4 to S10 above.

## Note of 2026-12-06: a deployment operator token for the journal-key routes (amends answer 13; ADR-0002 d7i; taken by the design lane, for operator confirmation)

Written 2026-12-06 to close finding 605-5 of the review of #605. It amends answer 13 and changes who
may run the pre-flight that ADR-0002 d7i first gave to a `maintenance` or admin key, so it is
**taken by the design lane, for operator confirmation**. The pre-flight and the journal-key status (ADR-0002 d7i) act on
every tenant's chain, so no tenant's key may reach them. At each start the lead writes, beside
answer 13's per-tenant operator tokens, one deployment token under the same rules: a 0600 file only
root reads, bound to that process start, never printed, logged or journalled. The file is
`deployment.token` in `operator.token_dir`, beside the per-tenant `<tenant>.token` files, written
as they are written; the server keeps only its SHA-256 digest in memory, as it keeps the per-tenant
tokens'. The caller presents it in the `OML-Operator-Token` header, the header answer 13's routes
read. Only `/v2/operator/journal-key*` accepts it, and those routes refuse every bearer key and
every per-tenant token. A start that cannot write it logs `deployment_token_write_failed`, and
`oml doctor` warns `operator.deployment_token_unwritten`, as `operator.token_unwritten` warns for
the per-tenant tokens; the journal-key routes then accept no caller until a start writes it. d18's
list of `maintenance` routes is unchanged: a `maintenance` key reaches no journal-key route.

## Note of 2026-12-06: the re-link's build readings (#603; taken by the build lane, for operator confirmation)

The build of the amendment of 2026-12-05 took the readings below where the specification is silent.
Each is the conservative one and is **taken by the build lane, for operator confirmation**; the
operator accepted B1 and B4 as built on 2026-12-08, and B2, B3, B5 to B9 and B11 still await
confirmation. B10 was answered on 2026-12-08 (E6 below).

- **B1 — One act name, its class read from its successor** (accepted as built by the operator, 2026-12-08). d2 gives an act whose class depends on
  its target two names (`revoke_key`, `revoke_admin_key`); S2 and S4 name one act, `relink_keys`,
  whose class depends on its successor. The build keeps the one name: the record's class is consent
  when `target.successor` is the actor person and widening otherwise, and the `class` column and
  `admin.act.class` carry it. *Rejected:* a second name, which S2's journal shape does not have.
- **B2 — No default successor for a key that counts as no person.** An acting admin key that
  counts as no person has no person to default to (S3); the act is refused `successor_unknown` and
  the admin names a successor.
- **B3 — The successor does not confirm the admin step.** The second admin person who confirms is
  neither the actor nor the named successor, refused `own_act`: one admin alone does not choose the
  person a key acts as (S4), and an admin successor accepting and confirming would be one.
- **B4 — A covered key makes the disable's reason required** (accepted as built by the operator, 2026-12-08). The re-link is consent or widening,
  both of which require a reason (d26), so a disable or a closed deletion of a person with a covered
  key without one is refused `AdminActReasonRequired` and journals neither act. The close route
  takes `reason` and `successor` for this.
- **B5 — S11 undoes every re-link in force that was taken in the disable's commit.** The undo
  reads the re-link acts whose target names the disable's act and that are effective or confirmed;
  a re-link still pending at the reversal is declined by the enable, as S4 says.
- **B6 — The ask and the notice are one kind.** A named successor's "Accept management" item is a
  `relinked_keys` notice written in the act's commit with `pending: true`, listed while the act
  waits; the notice the effect writes lists each key with its name, role, `used_by`, binding,
  kind (`linked` or `issued`) and whether it is paused. A key's grants and last authentication are
  not copied into the notice; the Keys page shows the key as it stands.
- **B7 — Keep is an event per key.** Keep journals `notice.key_kept {notice_id, key_id, kept_by}`, where `kept_by` names the person who kept it, and the
  notice is listed while a paused key it names is live and paused, or another key it names is live
  and not kept; it is never dismissed. A paused key is refused Keep, `paused_or_revoked`.
- **B8 — The console counts after the post.** The disable form names the consequence in words and
  the successor; the counts come back in the answer's `relink`. "Pass linked keys" is offered on
  every disabled person's row, and the API refuses a person with no covered key by name. Reading the
  counts before the post would add per-person key reads to the Users page.
- **B9 — A paused key's rotation is its linked person's alone.** Every other caller, another admin
  person included, is refused `not_key_manager` while the key is paused by a re-link (S5).
- **B10 — `own_proposal` names the key itself.** A re-linked key's settlement of a proposal it
  made is refused `own_proposal`. The ladder's and the edges' same-person checks still read the
  proposing key's person now, which after the re-link is the successor, so the successor's own key
  is refused there as the same person; S7's "a key of their own" ratifying such a proposal is
  therefore not open in this build, the conservative side. The release and gate-list checks read
  the proposer person recorded at the proposal and admit it.
- **B11 — S7's `changed_since`** is read as the key's re-link act being newer than the pending act;
  a re-link a reversal has cleared is not seen there. *Superseded by F1 of the note of 2026-12-08
  (the fix lane's readings), which builds S7 as written.*
- **Not built here, built by the note of 2026-12-08 (#609): the enable form's re-link back (item 7); its test, `enabling_a_person_who_is_not_an_admin_leaves_the_relink_in_force`, is built there too.** The product has no route that enables a
  person who is not an admin; only a contest or a reversed settlement enables an admin person. The
  standalone act refuses a person who is not disabled, so a re-link back to an enabled person waits
  on that route. `enabling_a_person_who_is_not_an_admin_leaves_the_relink_in_force` is not built.

## Note of 2026-12-08: the enable act and the proposer's recorded person (item 7 and B10 of #603; decided by the operator on 2026-12-08, with readings taken by the build lane, for operator confirmation)

On 2026-12-08 the operator answered two questions the re-link's build left open (the note of
2026-12-06, "Not built" and B10). **Decided by the operator, 2026-12-08:** (item 7) `POST
/v2/web/users/{user}/enable`, with the console and the CLI, is its own journalled admin act that
re-enables a person who is not an admin; the re-link stays in force, and the enable form offers
the re-link back, which is S4's act to another person; (B10) the proposer's person is recorded
when a ladder move or an edge is proposed, as releases and gate lists already record it, and the
same-person checks read that recorded value. Everything below the two answers is this record's
specification of them; each point marked *reading* is **taken by the build lane, for operator
confirmation**.

- **E1 — `enable_user` is widening (reading).** d2 fixes one class per act and gives no rule for
  an act that undoes a narrowing one. The disable (d3) cut the person's sign-in and sessions;
  enabling gives them back, so it restores reach, which d5 treats as widening wherever an act
  gives a person or a key access it does not hold now. The act is therefore widening: a second
  admin person who counts (d11) confirms it, it takes effect at once marked `sole_admin` in a
  `sole_admin` tenant (d10), it requires a reason except where it takes effect at once under
  `sole_admin` (d26), and unconfirmed it expires as declined after seven days (d23). The API and the
  console take no reason in that one case; `oml web enable` always asks for one (`--reason` is
  required when the command is parsed, as it is for `oml web disable`), the stricter side, so a
  `sole_admin` enable through the CLI carries a reason the API would not have required. Declining an
  enable taken under `sole_admin` disables the person again, in the decline's commit, journalled
  `web.user_disabled` naming the decline's act (d10: a declined `sole_admin` act is revoked, which
  is narrowing). *Rejected:* narrowing, as d3 lists "lifting a denial" (decided 2026-11-27), which
  would let one admin restore a person a second admin disabled, the act d5 exists to stop;
  neutral, which d9 keeps for acts that reach no person.
- **E2 — What it applies.** In the commit it takes effect: `admin.act {act: "enable_user",
  target: {user, relink_back}}`, then `web.user_enabled {user, act_id}`, which clears every
  entry's `disabled_at` so the person signs in again; each pending `relink_keys` act whose
  `person` is the enabled person is declined in the same commit (S4); and, where the enable asked
  for it, the re-link back (E5). Nothing else moves. The re-link in force stays (item 7). The
  `key.denied` on `universe` that the disable journalled for each bearer and connector key in the
  person's root (ADR-0068 d8) stay: each is lifted by its own act (d3). A tenant key still linked to
  the person, never re-linked, reads at its binding again, since R7 reads the person's state at
  each request (ADR-0085 R7). *Reading:* the disable's denials are not lifted by the enable, the
  conservative side, since a key cut off by name is restored by name.
- **E3 — Who and when (refusals).** Each journals nothing:
  - a name no entry holds: `access.not_found`;
  - a person who is not disabled: `request.validation`, `details.reason: person_not_disabled`;
  - an admin person: `request.validation`, `details.reason: admin_person`; an admin person is
    enabled only by a contest or a reversed settlement (d8, d19);
  - a person whose last disable was the close of their own deletion request:
    `request.validation`, `details.reason: deletion_closed`. *Reading:* the person asked to leave
    (ADR-0068 d6), and no admin act brings them back against that request; they sign up again
    under a new root where sign-up is open;
  - a second enable of the person while one is pending: `request.validation`, `details.reason:
    enable_pending`;
  - outside `sole_admin`, no reason: `AdminActReasonRequired` (d26).
- **E4 — Checked again where it takes effect.** The confirmation reads the chain head first
  (lesson (a) of the v0.8.6 reviews), then the person: one enabled since the act, or made an
  admin person since, is refused `request.validation`, `details.reason: changed_since`,
  `details.detail: target_enabled`, and the act waits until it is declined or expires, as S4's
  re-check does.
- **E5 — The re-link back is S4's act to another person (reading of item 7).** The enable takes
  `relink_back: true` (the console's "Pass the keys back" box, `--relink-back` on the CLI). In the
  commit the enable takes effect, after `web.user_enabled`, one `relink_keys` act is begun for
  each person who now holds keys an earlier re-link passed from the enabled person: its `person`
  is that holder, its `successor` the enabled person, its `target.back` `true` and
  `target.enable_act_id` the enable's act. It covers exactly those keys: each linked key live and
  linked to the holder whose re-link in force names the enabled person as `relinked_from`, each
  agent or service key whose `issuer_person` is the holder and whose re-link in force names the
  enabled person, and the user keys counted through such a linked key (S1(c)). The holder is
  read from each effective or confirmed `relink_keys` act whose `person` is the enabled person. The
  act's actor is the key that completed the enable: the acting admin under `sole_admin`, the
  confirming admin otherwise. Its successor is not its actor, so it is widening (S4, B1): a second
  admin person who counts and is not the enabled person confirms it (B3), taken at once and marked
  under `sole_admin`, and the enabled person accepts it from their own console session, now that
  they sign in; each linked key pauses again until the enabled person rotates it (S5), since the
  holder may hold its value. A holder with none of those keys left begins no act. Its re-checks
  (S4) read the successor's sign-in and the covered set, and not the holder's disabled state, which
  a re-link back does not ask. The enable answers `relink_back`, the list of the acts begun, empty
  where none was asked or none was begun, and empty while the enable itself waits. The
  standalone route (S2) is unchanged: it still refuses a person who is not disabled. Declining an
  enable taken under `sole_admin` declines each pending re-link back it began.
  *Rejected:* a separate route for the re-link back, which the operator's answer does not name;
  beginning it at the enable's request while the enable waits, when the enabled person cannot yet
  accept it.
- **E6 — The proposer's person is recorded (B10, decided by the operator, 2026-12-08).** A ladder
  move (`workspace_transitions`), a claim edge (`claim_edges`) and a brief edge (`brief_edges`)
  record `proposer_person`, the person the proposing key counts as at the proposal (d12), null for a
  key that counts as no person, and `workspace.status_proposed`, `claim_edge.proposed` and
  `brief_edge.proposed` carry it, null on the events tail to every key, as the release events'
  persons are (ADR-0085 d12). The same-person checks read the recorded value: d17's ratification
  and the ladder's rejection; the brief edge's R2 by person, which also reads the person whose root
  the proposing key was issued in, fixed for the key's life, as a version's `author_person` is
  read (#448); and the `same_user` marks of a claim edge's and a brief edge's ratification and of
  the brief's proposals list. A withdrawal still reads the proposing key's person now, so the
  successor withdraws a proposal a re-linked key made (S7). With this, S7's "a key of their own"
  ratifies such a proposal, and the 2026-12-06 reading B10 is superseded; a key still never
  settles what it started (`own_proposal`).
- **E7 — Rows written before migration 0100 (reading).** Migration 0100 adds the three columns and
  fills each existing row per tenant, under the owner role with row security forced and
  `oml.tenant_id` set, as 0061 filled `author_person`: the person the proposing key counts as when
  the migration runs, walked up `issued_by` as `counted_person_of` walks it (a session key's user,
  a linked key's person, a user key through the key that issued it, a user key issued through a
  re-linked key before its re-link as no person); where the proposing key, or the linked key its
  walk ends at, carries a re-link whose seq is above the proposal's, the person it was re-linked
  from. A row whose key the walk counts as no person stays null and reads as no person, as today.
- **Doctor lines.** `admin.act_pending_confirmation` already counts a pending enable, and
  `admin.relink_pending` a pending re-link back; no state is new.
- **Tests by sentence.**
  `enabling_a_person_who_is_not_an_admin_leaves_the_relink_in_force`,
  `an_enable_is_widening_and_waits_on_a_second_admin_person`,
  `an_enable_under_sole_admin_takes_effect_at_once_marked`,
  `a_declined_sole_admin_enable_disables_the_person_again`,
  `the_enable_offers_the_relink_back_as_widening_to_the_enabled_person`,
  `the_relink_back_waits_on_the_enabled_persons_acceptance_and_pauses_the_keys`,
  `an_enable_of_a_person_not_disabled_is_refused`,
  `an_enable_of_an_admin_person_is_refused`,
  `an_enable_of_a_person_whose_deletion_was_closed_is_refused`,
  `a_second_enable_while_one_is_pending_is_refused`,
  `an_enable_confirmation_reads_the_person_after_the_chain_head`,
  `a_relinked_keys_proposal_is_ratified_by_the_successors_own_key`,
  `a_same_person_ratification_is_still_refused`,
  `a_brief_edge_reads_the_proposers_recorded_person`,
  `a_proposals_recorded_person_is_journalled_and_withheld_on_the_tail`,
  and, on PostgreSQL, `migration_0100_fills_the_proposer_person_of_rows_written_before_it`.

## Note of 2026-12-08: the fix lane's readings (review round 1 of #594, #611; taken by the fix lane, for operator confirmation)

The independent review of #594 found that the build of the amendment of 2026-12-05 and of the note
of 2026-12-08 read S4, S7 and S11 more narrowly than they are written (findings relink-1 to
relink-7, data-1 to data-6). The fix builds the specification as written. Where it is silent, the
fix takes the conservative reading below; each is **taken by the fix lane, for operator
confirmation**.

- **F1 — S7 as written, replacing B11 (relink-1, relink-2).** A widening act naming a key
  (`target.key_id`: a rotation under answer 32, a raised limit, a connect code, any act) records the
  key's person when it begins, `target.key_person`: the linked person and its root, the issuer
  person, the seq of the re-link in force and the end of a reversed re-link's window (F2). Its
  confirmation reads the key again after the chain head and refuses `request.validation`,
  `details.reason: changed_since`, `details.detail: key_person` when any of these differs, so a
  re-link that began before the act and took effect after it, a re-link back and a reversal are
  each seen. An act begun before this build recorded nothing; it is refused where the key carries a
  re-link in force or a reversed one at all. In the commit where a re-link takes effect, where a
  reversal returns keys (S11), and where F6 undoes a re-link back, every pending `rotate_held_key`
  act naming a key that commit moves is declined, journalled as `admin.act` with state `declined`.
  *Rejected:* comparing the begin time of the key's re-link act (B11), which misses a re-link begun
  first and a reversal; refusing only, with no decline, which leaves the rotation pending a week
  under a person it no longer names.
- **F2 — A returned key keeps the re-link's window (relink-3).** S11 has the (c) keys "count again
  through their (a) key", which is silent on the user keys the successor issued through the key
  while it was theirs. The reversal keeps, on the key's row, the window the re-link held it
  (`relink_window_from`, the re-link's seq, to `relink_window_until`, the reversal's seq; a second
  reversal widens it from the earliest re-link). A user key issued through the key inside that
  window counts as no person, as S1(c)'s keys do: its value is the successor's, and it acted as the
  successor. Keys issued before the re-link count as the restored person again, as S11 says, and
  keys issued after the reversal count as the restored person. *Rejected:* counting them as the
  successor, which the row no longer names after the reversal.
- **F3 — Where a consent re-link records its evidence (relink-4).** S4's session evidence, or `via:
  bearer`, is journalled on the act's `target.consent` (`via: session` with the provider subject
  digests and the session's age, or `{via: bearer}`), since a consent act keeps no `effect` and its
  `admin.act` payload carries the target.
- **F4 — The enable skips a holder whose own re-link is pending (relink-5).** E5's re-link back is
  begun for each holder; a holder with a pending re-link of their own begins none, as a holder with
  none of those keys does, and the enable is not refused. The enable answers the skipped holders,
  `relink_back_skipped`, and `oml doctor` warns `keys.relink_back_skipped` with the count of keys an
  enable in force asked to pass back that a holder still holds with no re-link back begun or in
  force, and the holders. *Rejected:* refusing the enable by a new E3 reason, which keeps the
  person disabled for something that concerns only the re-link back.
- **F5 — The re-check compares only the moved sets (relink-7).** S4's `keys_changed` compares the
  act's `linked` and `issued` lists with the keys covered now; the `uncounted` list is not compared,
  since a user key issued or revoked under a covered key changes it while the act waits, and the
  effect reads it again. *Rejected:* refusing issuance through a key linked to a disabled person,
  which N14 does not ask.
- **F6 — A declined `sole_admin` enable undoes an accepted re-link back (relink-6).** E1 disables
  the person again and E5 declines a pending re-link back; a re-link back the person already
  accepted is undone in the decline's commit, as S11 undoes a re-link: each linked key returns to
  the holder, re-linked from the person by the act that first passed it, so S1(c) and S6 read as
  they did before the re-link back, and each issued key's issuer person returns. A key the re-link
  back paused and that was never rotated since is unpaused, its value the holder's; one rotated
  since is paused, its value the person's; one still paused by the first re-link stays paused. Each
  step is journalled with `cause: enable_declined`, and the holder gets S8's notice for the keys
  that returned. The re-link in force carries the undo's seq, so a user key the holder issued
  through a returned key before the undo counts as no person (the conservative side).
- **F7 — The link guard returns a key only to `relinked_from` (data-1).** Migration 0098's guard
  admits the update that clears a re-link only where the link moves back to the root of
  `relinked_from` and the re-link's act was taken in the commit of a `disable_admin` act settled
  with no confirming person, as a reversed settlement is.
- **F8 — The link guard moves a key only on an act in effect, to its successor (data-2).** The
  guard admits a re-link only on a `relink_keys` act that is `effective` or `confirmed`, folded at
  or before the update's seq, that names the key's old person as `relinked_from`, and only to the
  root of the act's `successor`.
- **F9 — The proposer's recorded person on rows before 0100 is derived in the twin (data-4).** An
  event written before migration 0100 carries no `proposer_person`, so the column on a row it
  proposed is filled by 0100's backfill alone. Its ADR-0090 d4 class is derived: a rebuild replays
  the event, which leaves the column NULL, then runs 0100's backfill over the rebuilt rows, as the
  live upgrade ran it, so d14's equality holds on the same key rows. Rows proposed from v0.9.2 on
  are journal class: their events carry the value. *Rejected:* staging the value as a part, which
  needs the twin's staging table this build does not have.
- **Bottleneck register (data-5).** The disable's walk of the user keys each linked key issued
  reads by `(tenant_id, issued_by)`, indexed since migration 0098, as the two reads above it are.
- **F10 — A settlement records its outcome (data-8, re-review of #614).** An operator's settlement
  names no confirming person either way, so the act's row cannot tell an upheld disable from a
  reversed one by `confirmed_by_person`. Both settlement paths record `effect.outcome`, `upheld` or
  `reversed`, folded onto the row and journalled on the settled `admin.act` as `outcome`; F7's
  return admits only a disable whose outcome is `reversed`.
- **F11 — A re-link act moves only the keys it lists, and never after a reversal (data-9).** A
  `relink_keys` act stays `effective` after a reversal returns its keys. The guard's re-link branch
  admits a move only from the root of the act's `person`, of a key in the act's `linked` list, and
  not where the act was taken with a disable whose outcome is `reversed`.
- **F12 — 0100 records what it filled, and the rebuild restores from that record (data-10; refines
  F9).** Re-running 0100's backfill at a rebuild would read each key's link as of the cut and fill
  rows proposed after 0100, so F9's derived class did not keep d14's equality. 0100 writes one
  `proposer_person_backfill` row per proposal it found, its value NULL included; the table is a twin
  part, and a rebuild, after its replay, runs `oml_restore_proposer_persons()` under each tenant,
  which fills exactly those rows from it and no other. *Not built:* the lake writer's staging of the
  table and the rebuild itself, which ADR-0090 designs and this build does not have; the table is
  what they read. *Rejected:* re-running the backfill at the rebuild (F9), for the reasons above.
- **F13 — A superseded re-link act moves no key (data-11, re-review of #614).** A `relink_keys` act
  stays `effective` after a later act supersedes it: a re-link back (E5) or a second re-link. The
  guard's re-link branch admits only an act begun after the key's last re-link (`relinked_seq`) and
  its last reversal (`relink_window_until`). The one exception is F6's undo: where the key's re-link
  in force is a re-link back whose enable is declined, the update may cite the act that re-link
  back superseded, which names the re-link back's successor as its person and its person as its
  successor.

