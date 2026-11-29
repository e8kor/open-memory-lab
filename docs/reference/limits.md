---
status: Stable
verified: 2026-11-18
answers: "the size, rate, page and capacity bounds OML enforces or has measured, with units, who sets them and what error is returned"
---

# Limits

Every number has a unit and a source. Where no figure exists, the page says so in a sentence and lists the gap under [not measured](#not-measured-yet).

## Enforced bounds

| Limit | Value | Set by | Error | What to do |
|---|---|---|---|---|
| Memory text size | 1 MiB of UTF-8 bytes after NFC normalization | build constant (`submission.max_body_size` shipped default) | `413 request.payload_too_large` | Split the text into several memories |
| List page size | 1 to 200; default 50 | build constant | `request.validation` | Page with the cursor |
| Recall `k` (MCP) | 1 to 100 | tool schema | `request.validation` | Ask for fewer hits |
| Unused OAuth client registrations | 10,000 | build constant | `429 limit.rate`, with `Retry-After` | Retry after the delay |
| Recall feedback labels | 1,000 a UTC day | build constant | `429 limit.rate`, with `Retry-After` | Retry after the delay |
| A key's own request rate | 1 to 1,000,000 requests a UTC minute; none unless set, and never on an admin key | `oml keys issue --requests-per-minute`, `oml keys limit` | `429 limit.rate`, with `Retry-After` | Retry in the next minute, or have an admin raise it |
| A key's expiry | an instant later than now; none unless set, and never on an admin key | `oml keys issue --expires`, `oml keys limit`; a person's own key, the Keys page's date at issuance | `401 auth.invalid`, `details.reason: expired` | An admin moves the date with `oml keys limit`, or issues another key |
| Workspaces one issuance creates | 16, each with its key's default grants, in one commit with the key; a pending issuance creates them in its confirmation's commit | build constant, chosen, not measured ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d30) | `request.validation`, `details.field: /create_workspaces`, `details.reason: too_many` | Issue the key, then create the rest |
| Brief size | 400 tokens | `brief.max_tokens` | none; the brief is cut | Raise the setting |
| Rerank concurrency | 2 at a time; 1,000 ms deadline | `search.rerank.max_concurrent`, `search.rerank.timeout_ms` | none; recall serves the unreranked order | Raise concurrency or the deadline |
| Web session life | 8 hours | build constant | sign in again | none |
| Upload size | 1 GiB | `uploads.max_bytes` | `413 upload.too_large` | Raise the setting |
| Upload part | 8 MiB exactly, the last part the remainder | build constant | `422 upload.part_size` | Send the length the part number takes |
| Upload sessions a key holds open or unbound | 4 | build constant | `409 upload.session_limit` | Complete, abandon or let one expire |
| Upload bytes a tenant holds open or unbound | 4 GiB | `uploads.tenant_max_bytes` | `409 upload.tenant_limit` | Raise the setting, or abandon sessions |
| Upload parts a Helm-installed lead holds | 8 GiB, the objects emptyDir's `sizeLimit`; the kubelet evicts the lead past it | `objects.sizeLimit`, or `objects.persistence` for a claim | the pod is evicted and replaced, and the parts in flight are named `409 upload.incomplete` at completion | Raise the value, or send the named parts again |
| Upload session life | 24 hours after the last part, at most 72 hours after opening; 24 hours after an unbound completion | build constant | `410 upload.expired` | Open another session |
| Workspace exports running at once | 1 a tenant, 2 in the process | build constant | `409 export.busy`, retryable | Retry once the running export ends |
| Workspace export bundle size | `uploads.max_bytes`, 1 GiB by default | `uploads.max_bytes` | `413 export.too_large` | Export a smaller subtree, or raise the setting |
| Workspace imports and dry runs running at once | 1 a tenant, 2 in the process | build constant | `409 import.busy`, retryable | Retry once a running import ends |
| Workspaces below an account's root | unlimited in the `default` profile; 100 where a deployment sets ADR-0095's value | `quota.workspaces`, or a profile's | `429 limit.quota`, `details.quota: workspaces` | An admin raises the limit; a workspace is never deleted ([ADR-0095](../adr/ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md) d4) |
| Live proposals | one per workspace and target status, one per claim and brief | build rule | `409 proposal.pending`, naming the live one | A different identity ratifies the live one ([ADR-0095](../adr/ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md) d5, d6) |
| Workspace import bundle size | `uploads.max_bytes`, 1 GiB by default | `uploads.max_bytes` | `413 upload.too_large` | Split the export, or raise the setting |
| Grants a person's web session issues on one key | 16 grants, each with at most 16 denials; chosen, not measured; a bearer admin key keeps no cap | build constant | `request.validation`, `details.reason: too_many` | Issue the key from the command line with an admin key |
| Imports one page of `GET /v2/imports` serves | 1 to 50; default 50 | build constant | `request.validation`, `details.field: limit` | Page with the cursor |
| A second admin person's counted age | 7 days between the flag's acceptance and the act; a placeholder, chosen, not measured ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d11) | build constant `SECOND_ADMIN_AGE_SECS` | `request.validation`, `details.reason: too_new` | Confirm once the flag is 7 days older than the act, or by another admin person |
| A pending admin act's life | 7 days, then it expires as declined; a pending shred never expires (d4, d23) | build constant `PENDING_LIFE_SECS` | `request.validation`, `details.reason: expired` | Take the act again |
| A time-boxed key | at most 24 hours; one box and one renewal per admin person and workspace (d13) | build constant `TIMEBOX_MAX_SECS` | `request.validation` naming `/timebox` | Issue a plain key, which waits on a second admin person |
| A frozen dispute before the operator settles it | 24 hours from the act (d19) | build rule | `request.validation`, `details.reason: freeze_too_recent` | Settle after 24 hours |
| An unlinked admin key after the v0.8.6 start | 30 days suspended, then revoked by the lead's minute sweep or at a start, whichever comes first (d21, d22) | build constant `UNLINKED_ADMIN_KEY_WINDOW_SECS` | `auth.invalid`, `details.reason: suspended` | `oml keys link-self` and accept, or `oml keys convert-self` ([upgrade](../operations/upgrades.md#the-unlinked-admin-key-suspended-at-the-first-start)) |
| Dormancy before the operator's recovery | 30 days with no admin key's authentication in the table (d19, answer 21) | build constant `RECOVERY_DORMANCY_DAYS` | `409 operator.recover_refused`, `log_too_short` or `admin_active` | Wait until the table covers 30 days |
| A requested recovery's wait | 72 hours with no admin sign-in, then the sweep completes it (d19, answer 22) | build constant `RECOVERY_WAIT_US` | none; an admin sign-in cancels it | Sign in as an admin to cancel |
| A maintenance key's request rate | 60 a UTC minute unless its issuance sets one; a placeholder, chosen, not measured (d18) | build constant `MAINTENANCE_REQUESTS_PER_MINUTE` | `429 limit.rate`, with `Retry-After` | Retry after the delay |
| Investigation pages before doctor warns | 50 admin-read pages under one open investigation (d16) | build constant `INVESTIGATION_PAGES_WARN` | none; `oml doctor` warns `admin.investigation_pages` | Close the investigation and open a new one with its reason |

Settings are on the [settings page](../operations/configuration.md). The request and error shapes are in the [HTTP API](../api/http-api.md) and [error codes](../api/errors.md).

## Availability

- One lead, no follower. Every upgrade or restart stops the API until the new instance is ready. A single-lead deployment's worked availability target is 99.5% over 30 days, an error budget of 3 h 36 min ([capacity and SLOs](../operations/operating.md)).
- Writes are signed one after another on a single chain per tenant, so write throughput has a ceiling that has not been measured.

## Measured capacity

From the maintainers' own runs on one 8-vCPU host with PostgreSQL:

- Recall at 99,721 readable memories, universe scope, default pipeline `bm25-postings`: p95 25.5 ms measured at the database. The run held 165,000 memories in all, of which 99,721 were readable in that scope. Source: `bench/scale/REPORT.md`.
- Reranking: a recall that waits longer than `search.rerank.timeout_ms` for one of the `search.rerank.max_concurrent` slots serves the unreranked order and says why.
- Details and method: [benchmarks](../benchmarks/index.md).

## Not measured yet

- A person's key issuance at 16 grants (ADR-0096 d1): the issuer ceiling, a node lookup and a deny-containment check per grant in one transaction, bounded by the cap and not timed.
- The imports listing (`GET /v2/imports`, ADR-0096 d6): one range per key of the person on the index `imports_importer_created` (migration 0068), growing with the person's keys, not the tenant's imports.
- The brief proposals read (`GET /v2/review/briefs` and the `briefs` count, ADR-0096 d7): one read of the pending brief edges on the reviewer key's nodes, then per listed edge its claim, its proposer, its workspace and the person check; the count's one read does not grow with the workspaces (measured: 10 store calls at 6 and at 48).
- Public workspaces ([ADR-0098](../adr/ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md), bottleneck register): effective access reads the tenant's public workspace ids once per request, from the partial index `workspaces_public` (migration 0072), with no cache; a key with a global deny also reads each public workspace's ancestry on a recall. Every default recall searches every public workspace the key reads, so its candidate work and its statistics grow with their rows, for every key and every recall, and a recall that searches one also reads the reference counts its `search.sources` report needs. No cap bounds the number of public workspaces; doctor's `workspace.public` reports the rows they add. Unmeasured. A recall's `search.sources` report reads the ancestry of each public workspace it searched once more, so a placeholder stands for each private ancestor the key cannot read (ADR-0098, answer 4 of 2026-11-28); a private source reuses the path the walk gave and reads nothing more.
- The operator's settlement and its email ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d19, d20): one settlement reads the act, the tenant's open acts against an admin and its admin standing, then pages the tenant's sign-in entries 200 at a time to address the email, so the address read grows with the tenant's entries. The email waits on the relay for at most 10 s, chosen, not measured, after the commit.
- Doctor's server-issuer check (`key.issuer_unexpected_shape`, ADR-0097 d18): each `GET /v2/admin/rescan` reads every key the tenant's server issuer issued, revoked ones included, by `api_keys.issued_by` with no index of its own, so it grows with the tenant's session keys, three or four per person.
- Doctor's `operator.settlement_due` (ADR-0097 d19): each `GET /v2/admin/rescan` reads the tenant's effective and contested admin acts and its admin standing, the reads `admin.dispute_open` already makes.
- Doctor's `release.degraded` and `release.withdrawal_unacknowledged` ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md) d12): each `GET /v2/admin/rescan` reads every release of the tenant, and for each published one its manifest and each member's row and claim tip, so its cost grows with the published releases and their members. Unmeasured. A cut reads the subtree's every promoted version through the export read and re-scans the members scanned under older rules, so its cost grows with the subtree. Unmeasured.
- The server authentication table's write ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d19, answer 24; migration 0076): one upsert per key per UTC day, at the key's first authentication of the day in each process, an admin person's sign-in included, the day's later authentications coalesced in an in-memory map of one entry per key that has authenticated since the start. A restart, and each replica, writes a key's day once more, so a row's `count` is the writes, not the authentications. The first request of each key each day waits on the upsert; a write that fails is counted for doctor (`auth.log_write_failed`) and the request goes on. Neither the upsert's time nor the map's size at a deployment's key count is measured.
- The table's reads: doctor's `auth.log_coverage` and every `oml operator recover` read the deployment-wide oldest day, a `min(day)` over every tenant's rows on the index `key_authentications_oldest`, and recover reads the tenant's admin keys with a row since the window's first day, joined to `api_keys` by key id. The purge deletes a tenant's rows before its cutoff on the index `key_authentications_day`. The table holds at most 31 days of rows per key that authenticated. Coverage is the deployment's oldest held day, so a day on which no key of any tenant authenticated, at the oldest end, shortens it and recover refuses `log_too_short`: a known limit on a quiet deployment, tracked for v0.8.7 (ADR-0097, answer 26 reading 3).
- The recovery sweep (d19, answer 22): once a minute, every tenant enumerated, its old authentication rows purged and its requested recovery read; a tenant with a recovery adds one read of its admin keys' rows, and a completion reads the tenant's admin persons, their keys and its unlinked admin keys, and pages its sign-in entries 200 at a time. Each pass also reads every tenant's live admin keys once, to revoke an unlinked one past its 30 days (d21, d22). Its cost with the tenant count is not measured.
- The `sole_admin` check ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md), bottleneck register): one column of the tenant's row, folded from the admin-entry events; no read grows with the tenant.
- To do's "Admin acts to confirm" (d2, d11): `GET /v2/admin/acts?to_confirm=true`, two reads of `admin_acts` by `(tenant, state)` on its index, the pending acts and the effective time boxes (the second reads every effective act of the tenant and keeps the time boxes, with no index of its own), then the seven-day age check; within ADR-0083 d14's counts budget, not timed. Its "Done: public cleared" group is one more read, `GET /v2/admin/acts?state=all&act=workspace_public_clear&limit=20`, by act with no index on the act, scanning the tenant's acts newest first until it holds 20 clears; not timed.
- The admin Workspaces page's public acts (ADR-0098 d9): `GET /v2/admin/acts?state=all&act=workspace_public_set,workspace_public_clear&limit=500`, one read of the tenant's `admin_acts` filtered by act in the query, with no index on the act, so it scans the tenant's acts newest first until it holds 500, and the page reads only the newest 500 public acts. The admin acts page (`/web/admin/acts`) still reads every act of the tenant, unpaged, on each load (`state=all`). Neither is timed.
- The narrowing burst (`admin.narrowing_burst`, d3): a count of the tenant's narrowing acts by `(tenant, actor_person, at)` over 24 hours, on its index.
- The per-person admin-read count (d16): one counter upsert per admin-read page for each person whose root the page read.
- The seven-day age (d11): one entry read per confirmation.
- The time-box sweep (d13): one pass a minute over the open boxes, which a tenant holds at most one per admin person and workspace.
- 1,000,000 memories.
- Cold caches and an idle host.
- Review throughput.
- Per-tenant write ceiling under the chain lock.
- Upload storage: part write and completion throughput at `storage.url`, and the disk 4 GiB of unbound uploads per tenant takes across tenants. A completion reads every part back and hashes it, so it takes time in step with the upload's size.
- Workspace export and import (ADR-0084 I13, d15): an export refuses `export.too_large` before it reads a body when the stored bytes of what it would carry pass `uploads.max_bytes`, but that sum leaves out the lines, verdicts and events, so the bundle is measured again once built; an export that passes the estimate builds its whole bundle in memory before it is encrypted, and memory is bounded only by that final check, up to the tar and the age file together. Two exports and two imports run in the process at most; an import holds the verified bundle, every body included, in memory. An export walks the tenant's whole journal once for its versions' submissions and verdicts, so its time grows with the chain, not with the subtree. The per-day export limit of d15 is not built: one export per tenant at a time is the only bound on how often a tenant exports. The busy gates, and the list of imports the upload sweep leaves running, are held in the lead's process: they bound one lead, and two leads serving one database would each admit their own (as ADR-0072 d12 says of its counters).
- A workspace create's quota check and the two proposal checks ([ADR-0095](../adr/ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md), Consequences): a create below a user root reads and moves one counter row under the tenant's chain lock, as every metered write does, and each proposal reads the workspace's pending transitions or the brief's edges once before it commits. A pending transition or brief edge another key proposed costs the workspace read and the brief's listing one key read and one root read each, to name the proposer to its own person.
- Lake writer lag under sustained load ([run the lake writer](../operations/lake.md)).
- The admin queue read's person-reviewer count (`GET /v2/review/queue`, #435): one pass over the tenant's held rows, one over its person's reviewer keys with their grants and denials, then a match per workspace and key, so it grows with workspaces holding rows times those keys.
- The offered skill set (`GET /v1/skills`, and every MCP `prompts/list`, `prompts/get`, `resources/list` and `resources/read`): each call recomputes the whole set at the key's scope, one ancestry read, a walk of the in-progress subtree below it and one read of every skill row on those workspaces, without bodies, and nothing is cached between calls, so its cost grows with the skill rows in scope and is paid again by each prompt or resource read ([ADR-0080](../adr/ADR-0080-a-skill-is-a-reviewed-claim-the-mcp-server-lists-as-a-prompt-and-serves-as-a-resource-loaded-live-and-never-copied.md) d11).

## Not verified against a live client

The Claude Code plugin, installed from the plugin marketplace with its URL and key set in the plugin's options, is in daily use against a single-lead production server. The CI suites run the rest against test servers only. As of 2026-11-06 no run of these has been completed against a live client, so their steps follow the vendor's documentation:

- the `oml setup claude-code` command, which writes the same plugin options;
- the claude.ai and mobile connector flow: the operator verified it up to connecting and listing the three tools (operator, 2026-11-06), with Claude Code and claude.ai connected through a connect code. A remember and recall round trip from claude.ai has not been reported yet, so the steps after the connection follow Anthropic's documentation;
- the agent kit's configuration for Codex CLI, Cursor, Gemini CLI, VS Code and Claude Desktop, where the kit's README marks what a tool's documentation does not settle.

[Connect Claude Code](../guides/claude-code.md), [claude.ai and the phone](../guides/claude-ai-and-mobile.md) and [other agent tools](../guides/other-harnesses.md) link here.

## Not available in this build

macOS server builds, read followers and cluster mode, a key revoke verb, attachments and simulations. Install and platform support is on the [install page](../start/install.md).
