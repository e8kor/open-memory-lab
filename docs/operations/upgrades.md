---
status: Stable
verified: 2026-12-08
answers: "how to upgrade an OML server: how migrations run, v0.9.2's migrations 0098, 0099 and 0100 with their locks and what a failed one needs, the deployment token file, what a disable now does with a person's keys, the new routes and doctor lines, the journal key's pre-flight and the deployer's rehearsal contract, the upgrade from v0.8.7 to v0.9.0 in order, v0.9.0's export default, federation read at each source's latest release, key bindings and the doctor's tip agent key line, what a tenant with one person must do, the attestation an imported version's approval needs, the import targets and the gates a publish passes, and what migrations 0080 to 0089 cost, the v0.8.7 hotfix that a v0.8.5 server upgrades to with v0.8.6's steps, v0.8.6's migrations 0070 to 0079, the unlinked admin key suspended at the first start, the person a reviewer, ratifier or admin-read key needs, the deployer's admin keys converted to maintenance keys, the confirm and link reasons, the operator token directory and the mail relay, the authentication table recovery reads and its 30 days, the upgrade steps in order, what rollback does and does not mean, the upgrade from a pre-0.3.1 install, the v0.5.4 fix, how to move from v0.3, v0.8.5's migrations 0067, 0068 and 0069, the workspaces quota, the oml_write modes and the Python SDK that upgrades with the server, key rotation and what a previous value runs in its grace, the last admin entry kept on every surface and the read-only counts before v0.8.6, the v0.8.4 role rename that clients take in the server's window, with no key issued or listed until both run v0.8.4, what v0.8.4's migrations 0063, 0064 and 0066 cost, the admin key links, links and sign-in emails that wait on their person, and the reset of a database that ran a draft of 0063 or 0064, the v0.8.3 rename that clients take before the server, what the v0.8.3 migrations cost and what waits during them, and the storage.url to set before v0.8.3's uploads"
---

# Upgrade OML

An upgrade replaces the server binary. The new server applies the schema migrations itself at boot. The operator backs up
first, because rollback restores binaries and never the schema.

## How migrations run

Migrations are numbered `NNNN_name` and run forward only. The server runs them at start under
`postgres.owner_url`, closes that connection pool, and serves under `postgres.url`, the serving role. The
serving role never holds DDL rights. The server refuses to start, with `postgres.role_split`, when the two URLs
log in as one role.

There are no down migrations. A down path on a system of record is untestable, because nothing can
un-happen against a journal. No migration step is run by hand.

## Upgrade in order

A recent backup and the release to move to are required.

1. **Verify the release.** Check the cosign signature of every installed archive
   ([deploy](deployment.md#install-the-server-archive)).
2. **Back up the database and the keyring together** ([Back up and restore](restore.md)). Take the dump
   as a superuser and name it for the version it precedes.
3. **Rehearse on a copy.** Restore the dump into a throwaway PostgreSQL cluster of the same major version.
   Give it the owner and serving roles and a copy of the keyring. Boot the new server against it on another
   loopback port. Check the migrations, `oml doctor` and a recall over the copied data. Delete the copy afterward. A release that fails here
   goes no further.
4. **Set `server.shared` first, on a server other people use.** Set `server.shared = true`
   (`OML_SERVER__SHARED`) before the new binary starts, or in the same deploy ([configuration](configuration.md)).
   A server that does not say it is shared gets no consent prompt from `oml sync`, and nothing warns that
   the setting is missing: a CLI of this release syncs to it with no disclosure to its users until it is set.
   Open sign-up implies it, and a server used by one person leaves it `false`.
5. **Swap and restart.** Keep the running binary as `<name>.v<old>`, install the new one and restart. The
   migrations run at boot. On Kubernetes, follow [Install OML on Kubernetes](../guides/kubernetes.md).
6. **Upgrade the lake writer after the server**, if one runs, so it meets the migrated schema
   ([Run the lake writer](lake.md)).
7. **Check.** `/readyz` names the new version, the log carries `role_split_booted`, and `oml doctor` answers
   `ok` for the agent and admin keys.

One server serves every request, so every upgrade is an outage. The server stops, starts, runs its
migrations and passes the fork check before it answers. The window is not measured.

## Migration 0044 fills each promoted version's approval

Migration 0044 adds `approver_held_by`, `approver_same_user` and `approved_at` to `memories`, then fills them
for every version promoted before it, from the verdict the journal's promotion event names. It runs at boot,
before the server serves, so the window of the outage grows with the number of promoted versions. Measured on a
loaded shared host with PostgreSQL 18:

| Promoted versions | Fill duration |
|---|---|
| 10,000 | 0.84 to 1.5 s |
| 100,000 | 13.4 to 21.6 s |

The fill rewrites each promoted row once, so `memories` grows by about 70% until vacuum reclaims the old row
versions. Rehearse on a copy (step 3) to time it on the data.

A version whose promotion event names no verdict the journal holds keeps `approved_at` null. It stays served,
with `approver` and `approved_at` null. After the upgrade, `oml doctor` run with an admin key names the count
as `approval_unmatched`: the served versions with no approval. A retirement tip is not served, so it is not counted.
Doctor reads it from `promoted_unapproved` on `GET /v2/admin/rescan`, which counts it in the pass that already counts the
scan backlog. It is a count; no command lists which versions they are. To clear one, supersede it with `oml write --replaces`. Once a reviewer approves the successor, it
carries its own approval and the version it replaced is no longer counted. Leaving one as it is changes
nothing else.

## Roll back

Roll back by installing the previous binary only while no migration has run. After a migration, the way back is
the dump from step 2, restored through [Back up and restore](restore.md). The cost is every write since the
dump.

## Install the server, CLI and plugin together

The server, the `oml` CLI and the Claude Code plugin move in one window. An old CLI sends request
spellings that a new server refuses, and each refusal names the new spelling.

Update the plugin with `claude plugin update oml@open-memory-lab`. Then set its `url` and `api_key` with
`/plugin configure oml@open-memory-lab`. The plugin serves no tools until both are set.

## Upgrading to v0.9.2

Three migrations run at the first start, 0098, 0099 and 0100. Each waits at most 5 s for a lock and
fails the start when a wait runs longer; the next start runs it again. These costs are read from the
migration files as they stand when this page was written; check the table against the files at
the installed tag.

| Migration | What it costs a live database |
|---|---|
| 0098 relinked keys | Five nullable columns on `api_keys` (the re-link in force and the window a reversed re-link held a key) and one new notice kind, catalog changes with no row rewritten. Five CHECKs on `api_keys` and `notices` are added or replaced, each `NOT VALID` and then validated by one scan of its table, and three indexes on `api_keys` are built by one scan each, all inside the migration's transaction: the `ACCESS EXCLUSIVE` lock the first `ALTER TABLE` takes on each table is held until the migration commits, so every key lookup and authentication, reads included, waits for the whole migration. Both tables hold a few rows per person and per admin act, so the scans are short. The guard function `api_keys_link_guard` is replaced. No row is filled: no key was re-linked before it. |
| 0099 journal verification checkpoint | Described [below](#migration-0099-the-journal-verification-checkpoint). |
| 0100 proposer person | Runs outside a migration transaction (`-- no-transaction`). Three nullable columns on `workspace_transitions`, `claim_edges` and `brief_edges` are added first, each a catalog change under a short `ACCESS EXCLUSIVE` lock committed before any row is read. Then, per tenant, with that tenant's row security set and one commit per tenant, three UPDATEs fill each proposal row once from the person its proposing key counts as. Each tenant's rows are rewritten under `ROW EXCLUSIVE`, so reads never wait, and the walk reads each tenant's `api_keys` once. A re-run resumes: each column is added only when missing and only rows still `NULL` are filled, so a start that failed on a lock wait is retried by starting again. A row whose key counts as no person stays `NULL`. Each filled value, `NULL` included, is also recorded in a new table, `proposer_person_backfill` (forced row security, owner role only), and the function `oml_restore_proposer_persons()` is added for a rebuild from the lake to restore exactly those values after its replay ([ADR-0090](../adr/ADR-0090-the-lake-is-a-replayable-twin-of-postgresql-that-holds-every-signed-event-with-its-sealed-fold-inputs-and-rebuilds-it-into-an-empty-database.md) d4; the rebuild side is [#618](https://github.com/e8kor/open-memory-lab/issues/618)). |

Rehearse them on the copy of step 3 and time 0100 on the data: it is the one that scales with the rows
of the three proposal tables.

### Migration 0099: the journal verification checkpoint

0099 adds `journal_verified`, one row per tenant naming the prefix of its chain a check last
verified, signed by the lead, and a partial index, `journal_rotations`, on each chain's
`system.signing_key_rotated` events ([ADR-0002](../adr/ADR-0002-postgresql-system-of-record.md)
d7j). Building the index reads `journal` once under a SHARE lock, which holds writes while it
builds; the lead migrates before it serves. No row is rewritten.

The first start on v0.9.2 finds no checkpoint and verifies every chain in full, as every start did
before; it writes each tenant's row, and each later start verifies only the events written since.
The start log has `journal_verify_tenant` per tenant and `journal_verify_done`. A database rebuilt
from the lake has no checkpoint; a dump carries its rows.

### The deployment token

Each start writes a deployment token, `deployment.token`, mode 0600, in `operator.token_dir` beside the
tenants' operator tokens, and replaces it at every start. It authenticates `oml doctor --journal-key`,
run as root on the host, and nothing else: the three routes under `/v2/operator/journal-key` refuse every key and every
tenant's operator token (`access.verb_ceiling`, `deployment_token_only`). A start that could not write
the file admits no caller there, and `oml doctor` warns `operator.deployment_token_unwritten`. Point the
deployer's `--token-dir` at the same directory ([configuration](configuration.md)).

### What a disable now does

Disabling a person, closing their deletion request, or `oml keys relink --from <user>` for a person
already disabled takes one `relink_keys` admin act. The person's linked keys pass to a successor, the
acting admin person unless the disable names another, and pause until the successor rotates them. The
agent and service keys the person issued keep working, with the successor as their issuer person.
A successor that is the acting admin person takes effect at once; any other successor waits on a second
admin person and on the successor's own acceptance in the console. A person disabled before the upgrade
has no re-link: `oml doctor` warns `keys.disabled_person_unmanaged` and names them, and an admin runs
`oml keys relink --from <user> --reason <why>`. The flows are in
[Disable a person and pass their keys](../guides/administering.md#disable-a-person-and-pass-their-keys).

### New routes and doctor lines

Routes: `POST /v2/web/users/{user}/relink-keys` and `/enable`; `POST /v2/admin/acts/{act}/accept`;
`POST /v2/web/notices/{notice}/keys/{key}/keep`; and, authenticated by the deployment token alone,
`POST /v2/operator/journal-key/verify`, `GET /v2/operator/journal-key/verify/{run_id}` and
`GET /v2/operator/journal-key`. The disable and the deletion close take an optional `successor`.
`oml web enable`, `oml web disable --successor`, `oml keys relink`, `oml admin journal-key rotate` and
`oml doctor --journal-key` are the command-line surfaces.

Doctor lines: `admin.relink_pending`, `keys.disabled_person_unmanaged`, `keys.relink_paused`,
`operator.deployment_token_unwritten`, `fork_check`, `journal.chain_unverified`,
`journal.checkpoint_ignored`, `journal.checkpoint_write_failed`, `journal.checkpoint_invalidate_failed`,
`journal.unverified_marker`, `journal.unverified_marker_unknown`, `journal.unverified_marker_unread` and
`journal.unverified_marker_unwritten`.

`oml operator settle` and `oml operator recover` now refuse a server that is neither `https` nor a loopback address
(`insecure_server`) and follow no redirect, as `oml doctor --journal-key` does: name the server by its `https` URL, or
run them on the host against `http://127.0.0.1:<port>` (ADR-0002, the note of 2026-12-08, J7).

### Chain-unverified markers in `operator.token_dir`

A check that finds a break now writes
`<operator.token_dir>/<tenant id>.chain_unverified`, mode 0600, beside `deployment.token`. Every start reads these
markers before it opens writes and keeps writes closed (`chain_unverified`) while any is present; a passing
`oml doctor --journal-key --full` removes those of the tenants it verified, and the start after it opens writes. A
backup or migration of the token directory keeps the markers with it (ADR-0002, the note of 2026-12-08, J6).

### Check a journal key rotation before the restart

`oml doctor --journal-key --rotation <file>`, run as root on the host, reads the deployment token, checks
against the running server what the restart will (the previous key is the running key, the
cross-signature names the new key, and every chain verifies), so a break is found before the restart.
The restart under the new key still verifies each chain whole before its rotation: a checkpoint the old
key signed is trusted only below a rotation that retired it, and the chain holds none yet (ADR-0002, the
note of 2026-12-08, J1). `oml doctor --journal-key --full`
ignores every checkpoint and verifies each chain from its first event, at most once an hour
(`journal.verify_rate_limited` otherwise). The full guide is
[Rotate the journal key](runbooks.md#rotate-the-journal-key).

### The deployer's rehearsal

The deployer's contract (oml-devops #14) is this: every rehearsal restores the dump into its throwaway
cluster, boots the new server on it and runs `oml doctor --journal-key --full` against that copy, and the
live restart waits on its pass. When that run finds a break, the deployer also runs `--full` against the
live server before any restart, so the live server deletes the checkpoints above the break and closes
writes (`chain_unverified`), and alerts. No restart of the live server follows until the break is read
with [Failure modes](failure-modes.md).

## Upgrading to v0.9.1

### Migration 0090: the days the server ran

Migration 0090 adds `server_heartbeat_days`, one row per UTC day the server ran, and fills it with
every day `key_authentications` holds a row for, reading each tenant's rows under its own row
security. From then on each start and the minute sweep write today's day. `oml operator recover`
reads its 30 days from the contiguous run of these days, so a day on which no key authenticated no
longer shortens the coverage; a day the server did not run still does (ADR-0097, answer 35 of
2026-12-03; #531). The migration writes at most 30 rows and rewrites none, under the 5 s lock bound.

### Migrations 0092 to 0097

Each waits at most 5 s for a lock and fails the start when a wait runs longer; the next start runs
it again, and each is safe to rerun. 0092 and 0096 run statement by statement, outside a migration
transaction. These costs are read from the migration files as they stand when this page was
written; a migration the review of #594 restructures is described by its file at the tag.

| Migration | What it costs a live database |
|---|---|
| 0090 server heartbeat days | See above: at most 30 rows written, none rewritten. |
| 0092 recall events kind | A column `kind` with a constant default on `recall_events`, catalog-only, so no row is rewritten. Its two CHECKs are added `NOT VALID` and each is validated in its own statement under `SHARE UPDATE EXCLUSIVE` over at most 30 days of rows, so recalls and writes go on. Every row before the migration reads `recall`. |
| 0094 memory decided at | A nullable column `decided_at` on `memories`, catalog-only; then one UPDATE per tenant under that tenant's row security. It reads the tenant's `review.reject` and `memory.withdrawn` events once and rewrites each rejected or withdrawn row once. A row whose event the journal does not hold keeps `NULL`. |
| 0095 memory approver person | A nullable column `approver_person` on `memories`, catalog-only; then two UPDATEs per tenant under its row security, which read its promotion and approval events once and rewrite each promoted row at most twice. A version with no approval stays `NULL` and is counted by `oml doctor` as before. |
| 0096 claim key state probe | An index on `memories (tenant_id, workspace_id, claim_key)` including `version` and `status`: one entry for every stored version, so each insert and status change writes one more entry. Each tenant partition is built under a `SHARE` lock, in name order and committed after each, so that tenant's writes wait until its build ends and reads never wait. |
| 0097 usage daily test runs | A column `test_runs` with a constant default on `usage_daily`, under an `ACCESS EXCLUSIVE` lock held for the catalog change only; then one UPDATE per tenant joining the ledger rows of the last 62 days to `account_activity`. |

Rehearse them on the copy of step 3 and time 0094, 0095 and 0096 on the data: they are the three
that scale with the rows of `memories`.

0097's fill is the one write to a ledger row that was already appended. Each `usage_daily` row whose
day `account_activity` still holds takes that day's `test_runs`; an older row reads 0, because the
activity table keeps 62 days.

### Bundles are `oml-bundle/2`

v0.9.1 writes `oml-bundle/2`. A server on v0.9.1 refuses an `oml-bundle/1` file, from any earlier
server, with `bundle.format_unknown`. It cannot be converted: re-export the workspace from a source
server that runs v0.9.1, so the source upgrades before the files that move to this server are
exported. A `/1` file kept as an archive stays readable only by the release that wrote it
([Bundle format](../data/bundle-format.md)).

### Set the previous journal key before the restart, when the journal key changed

A server whose keyring holds a different journal key from the one that signed its chains' last
events no longer starts writing under the new key unannounced. It stays not ready and refuses every
write with `journal_key_changed`; `/readyz` reports `checks.journal_key` as `no_previous_key`,
`previous_key_mismatch` or `cross_sig_invalid`, and `oml doctor` shows `journal.key_changed`. Reads
keep flowing.

An operator who rotated the journal key on v0.9.0 or earlier does this before the restart onto v0.9.1:

1. Make the cross-signature with the old key, before it is retired: an Ed25519 signature over
   `oml-signing-key-rotation:<new key fingerprint>:<new public key hex>`. From v0.9.2,
   `oml admin journal-key rotate --old-keyring <file> --new-keyring <file>` makes it on the host
   that holds the old keyring, with no server, and prints both settings of step 2.
2. Set `journal.previous_public_key` to the old public key (64 hex characters) and
   `journal.previous_key_cross_sig` to that signature (128 hex characters)
   ([configuration](configuration.md)). Set both: the signature alone stops the server at start.
3. Start. Each chain whose last event the old key signed gets `system.signing_key_rotated`,
   signed by the new key, before anything else is written on it.

An operator whose journal key did not change sets neither. If the old key is gone, restore the
previous keyring file ([Failure modes](failure-modes.md)).

## Upgrading to v0.9.0

### From v0.8.7, in order

v0.9.0 upgrades from v0.8.7 through [Upgrade in order](#upgrade-in-order), with these steps added. A
server on v0.8.5 upgrades to v0.8.7 first ([Upgrading to v0.8.7](#upgrading-to-v087)) and lets
its `maintenance-key` post-step finish before installing v0.9.0.

1. **Count on v0.8.7, read-only.** Run `scripts/ops/read_only_counts.sh` from the v0.9.0 tag
   against the v0.8.7 database (v0.8.7's copy has no such count; the SQL reads no table that
   v0.9.0 adds) and keep its `federation_sources_without_release`: every source it counts stops
   serving federated recall at the upgrade until a release is published there
   ([below](#federated-recall-reads-each-source-at-its-latest-release)).
2. **Check scripts and integrations against the changed codes.** An import target that is not in
   progress is no longer refused, a frozen one is refused `import.target_frozen`, and an import into
   a new name lands `standard` ([below](#imports-land-in-any-open-or-protected-workspace)). An
   unflagged export of a shared workspace exports its latest release ([below](#an-unflagged-export-of-a-shared-workspace-exports-its-latest-release)).
   A `test` claim's body must be its shape's JSON object, checked at submit
   ([below](#a-test-cases-body-is-its-shapes-json-object)).
3. **Let the deployer install the release.** The v0.9.0 notes carry no `oml-deployer` marker: the
   scanner's rule set stays `oml-scan/1.3` and the `maintenance` role exists at v0.8.7, so a
   deployer that installed v0.8.7 installs v0.9.0 with no post-step and no rescan. Migrations 0080
   to 0089 run at the first start ([below](#migrations-0080-to-0089)); a lock wait longer than 5 s
   fails the start, and the next start runs the migration again.
4. **Upgrade the CLI, the SDKs and the plugins with the server.** Approving an imported version
   needs `--attest-not-source-author` from this release's CLI, or `attests_not_source_author=True`
   from this release's SDKs ([below](#approving-an-imported-version-needs-the-attestation)).
5. **Issue new agent and service keys with a binding in mind.** Keys issued before the upgrade stay
   at `tip`. A new one outside a user root defaults to `latest`; until its protected workspaces
   publish a release, issue it with `--binding tip` ([below](#migration-0081-key-bindings)), and in
   a tenant with one person always ([below](#a-tenant-with-one-person)).
6. **Check.** `/readyz` names 0.9.0 and `oml doctor` answers `ok` for the agent and admin keys;
   its `binding.tenant_persons` line says how many persons the server counts.

### An unflagged export of a shared workspace exports its latest release

`oml workspaces export` on a workspace outside a user root, with neither `--history` nor
`--release`, was refused before v0.9.0. It now exports the workspace's newest published release,
or answers `release.none_published` when it has none; pass `--history` for the record as before
([ADR-0084](../adr/ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md)
d2; #543).

### Federated recall reads each source at its latest release

From v0.9.0 a federated source is read at its latest published release, for every key, whatever its
binding (ADR-0085 O3, decision 20 of 2026-11-29). A source workspace with no published release serves
nothing through federation and is named in the answer's `search.sources.skipped` with
`none_published`. No release exists before the upgrade, so every trusted source stops serving
federated recall until its people publish a release there; `universe` is read at its promoted rows as
before.

Count what a server loses before upgrading. `scripts/ops/read_only_counts.sh` reports
`federation_sources_without_release` per tenant: the protected or frozen workspaces other than
`universe` that hold an approved claim, accept federated reads and lie in no in-progress subtree, in
a tenant whose federation policy is enabled. A tenant with federation off reads 0. A tenant with one
person never publishes, so its loss is for good: see below.

### Migration 0081: key bindings

Migration 0081 adds `api_keys.binding` with the default `{"kind":"tip"}`, so every key issued before
it keeps reading the promoted tip (ADR-0085 d7). Adding the column with a constant default does not
rewrite a row. A new agent or service key outside a user root defaults to `latest`. Such a key is
refused `release.none_published` in a protected or frozen workspace that holds approved content and
has no published release. In an open workspace it is served the tip, and each item is marked
`binding_fallback: "tip"`. Until such a workspace publishes a release, issue the key with
`--binding tip`. The server admits it there in three cases:

- inside or above an in-progress workspace, unmarked (d7);
- in a tenant with one person, marked `one_person` (decision 4);
- when the issuing key's person is an admin person or reviews the key's workspace, release or not,
  marked `reviewer_tip` (R1 of 2026-12-01). An admin key that counts as no person is refused
  `tip_outside_in_progress` and issues nothing: link it first with
  `oml keys link-self --person <name> --reason <why>` (R6 of 2026-12-01).

A key used by a person whose person is an admin person, or holds reviewer on a workspace, reads that
workspace's promoted tip whatever its binding, each item marked `binding_fallback: "tip"` (R1).
`oml doctor`'s `binding.tenant_persons` line says how many persons the server counts.

`oml doctor`'s `binding.tip_agent_key` names an agent or service key at `tip` outside every
in-progress workspace once narrowing it is safe (ADR-0085 d7, F3 as amended 2026-12-01): a node it
reads has a published release, and so does every protected or frozen workspace it reads with
approved content, through its default workspace or any grant, its own release or an ancestor's.
Right after the upgrade it names none: the keys 0081 left at `tip` appear as their people publish
releases in every such workspace they read. A key it names can be narrowed to `latest` with
`oml keys bind <key> latest`, and its reads are not refused `release.none_published` anywhere.
`binding.reviewer_tip_key` names each key marked `reviewer_tip` and still reading at `tip`; narrow
one only once the same holds for it, which `binding.tip_agent_key` then reports.

A `reviewer_tip` key reads through `latest` from the request after its issuer's person stops
qualifying: no longer an admin person, no longer holding reviewer on the key's workspace or an
ancestor, or disabled (ADR-0085 R4 of 2026-12-01). Each item it is served is marked
`reviewer_tip_lapsed: true`, and `binding.reviewer_tip_lapsed` names the key. Its reads in a
protected workspace with approved content and no release are refused `release.none_published`
from that request on, with no warning to the agent. Before disabling or un-flagging an admin, or
revoking a reviewer's grant, check `binding.reviewer_tip_key` for keys that person issued.

### A tenant with one person

Publishing a release needs a second person: the proposer's own person cannot ratify, and no
`sole_admin` relief applies (ADR-0085 D2, d4). A tenant with one person, a single-operator server
such as one person's own, therefore never publishes. Two things follow for good, not until a
release:

- Under O3 every federated source of the tenant stays silent, named `none_published` in
  `search.sources.skipped`; `universe` is still read at its promoted rows.
- A new agent or service key issued outside a user root without `--binding` defaults to `latest`
  and is refused `release.none_published` in every protected or frozen workspace with approved
  content. Issue new agent keys with `--binding tip`. While the tenant has one person, counted by
  its user roots, or as one while it has none and its admin record is `sole_admin` (ADR-0085 F4),
  the key is admitted at `tip` on any workspace and marked `one_person`, and the doctor names it
  once a release exists. The `oml-admin` plugin's key skill asks for `--binding tip` on such a tenant.
- An imported or copied version in a protected workspace, or one with a published or withdrawn
  release, is approved only by a person's reviewer key of a person other than the importer
  (`review.person_required`, `details.reason: imported_needs_person`; ADR-0084 D4, ADR-0085 D2).
  One person's imports into such a workspace stay held for good. Land an import the same person can
  approve in a `development` workspace with no release, or have a second person review the protected
  target.

A tenant with one admin person and other persons who signed up counts more than one person: each
signed-up person holds a user root, so decision 4's path is shut, and no second person may review
the protected workspaces to publish. There the admin issues new agent keys with `--binding tip`
under R1 of 2026-12-01, from an admin key linked to their person (R6): the key is admitted on any
workspace and marked `reviewer_tip`, and the
doctor names it as `binding.reviewer_tip_key`. The cost is that the admin's approval reaches the
agents with no release between them. Granting a second person a reviewer key on the workspace lets
a release be ratified, after which the key can be narrowed.

Keys issued before the upgrade stay at `tip`; leave them there.

### Approving an imported version needs the attestation

Since v0.9.0 an approval of a version an import wrote carries `attests_not_source_author: true`, or
is refused `request.validation` with `details.field: attests_not_source_author` and nothing
journalled (ADR-0084 d4; decision 9 of 2026-11-29). This covers versions a v0.8.x import left held.
On the command line pass `oml review approve --attest-not-source-author`, for one item or with
`--ids`; a bulk approval without it skips each imported item. The SDKs take
`approve(attests_not_source_author=True)`; the console's Judge page shows the checkbox. Upgrade the
CLI and the SDKs with the server.

### Imports land in any open or protected workspace

An import into an existing workspace no longer needs it in progress: a `development` workspace, in
progress or `standard`, or a `protected` one is a target, and a `frozen` one is refused
`import.target_frozen` (409), which replaces `import.target_not_in_progress` (ADR-0084 D4). A script
that matched the old code reads the new one. An import into a new name creates the workspace
`standard`, no longer in progress (I16 superseded): a script that relied on the in-progress landing
marks the workspace with `oml workspaces mode <workspace> in_progress` after the import. In a
`protected` workspace, or one with a published or withdrawn release, an imported version is approved
only by a person's reviewer key of a person other than the importer, else `review.person_required`
with `details.reason: imported_needs_person`.

### A test case's body is its shape's JSON object

Since v0.9.0 a `test` claim's body is its shape's JSON object, checked at submit, and a write
whose body does not parse is refused (ADR-0086 d1). v0.8.7 accepted any body once the claim named
its shape. A script or agent that writes free-form test claims is refused after the upgrade, and
an approved free-form case already in a workspace fails every run with `reason: body`, which keeps
the tests gate from passing until the case is superseded with a JSON body or a ratifier overrides
it. Before upgrading, find the approved `test` claims and plan to rewrite each one in its shape's
JSON object after the upgrade.

### A publish passes its gates

A publish needs the impact gate everywhere and the tests gate where the workspace has a suite: until
each applied gate passed, or a ratifier overrode each failing case or blocking finding with a reason,
a publish is refused `workspace.release_refused` with `details.reason: gates` (ADR-0086 d6, D9).
Run `oml workspaces test` and read `oml workspaces impact` before publishing. No release was
published before v0.9.0, so none carries a gate record.

### Migrations 0080 to 0089

Each takes at most 5 s to wait for a lock and fails the start when a wait runs longer; the next
start runs it again, and each is safe to rerun. Each runs in its own transaction except 0081,
which runs statement by statement. None rewrites an existing row.

| Migration | What it costs a live database |
|---|---|
| 0080 releases | Three new, empty tables; one CHECK replaced and one added on `admin_fixes`, both validated over its rows. |
| 0081 key bindings | Statement by statement: a column with a constant default on `api_keys` and a nullable one on `recall_events`, both catalog-only; the binding CHECK added `NOT VALID`, then validated over `api_keys` in its own statement under `SHARE UPDATE EXCLUSIVE`. |
| 0082 test runs | One new, empty table; a column with a constant default on `account_activity`, and one CHECK added `NOT VALID` and validated over its rows in the same transaction, under the column's `ACCESS EXCLUSIVE` lock, so metered requests wait for that scan (62 days of one row per account a day). |
| 0083 release gates | One new, empty table. |
| 0084 impact reports and gate lists | Two new, empty tables; on `release_gates` one nullable column and two CHECKs replaced, validated over its rows. |
| 0085 import erasure notices | One CHECK replaced on `notices`, validated over its rows. |
| 0086 import copies | A column with a constant default on `imports`; `upload_id` made nullable; one CHECK validated over `imports`. |
| 0087 import rollbacks | Two nullable columns on `admin_fixes`; two CHECKs replaced and two added, all four validated over `admin_fixes`; one partial index built over it. |
| 0088 import ledger per source workspace | A column with a constant default on `imports` and `import_ledger`; `import_ledger`'s primary key rebuilt, one unique index over one row per target and source. |
| 0089 proposals withdrawn or rejected | Five nullable columns, catalog-only. On `gate_lists` one CHECK added; on `workspace_transitions` its state CHECK replaced and one CHECK added. All are validated over their rows. |

Eight tables have CHECKs validated at the start: `api_keys`, `account_activity`, `admin_fixes`,
`notices`, `imports`, `release_gates`, `workspace_transitions` and `gate_lists`. `release_gates`
and `gate_lists` are empty before the upgrade. `api_keys`'s scan runs under `SHARE UPDATE
EXCLUSIVE`, which lets reads and writes go on. `account_activity`'s runs under the lock that blocks
every metered request until it ends. `workspace_transitions` holds a row for every ladder
proposal on every existing tenant. The others hold rows a person's act wrote, so their scans are
short; a busy `notices` table is the one to watch, and a lock wait on `workspace_transitions`
fails the start with 0089 named.

## Upgrading to v0.8.7

v0.8.6 never deployed: `GET /v2/whoami` refused the admin key its first start suspended as
unlinked, so the deployer's `maintenance-key` post-step stopped before `POST /v2/keys/self/convert`.
v0.8.7 fixes that route and adds no migration. From v0.8.5, upgrade straight to v0.8.7 with
[Upgrading to v0.8.6](#upgrading-to-v086), every step in its order and v0.8.7 wherever it names the
release: v0.8.6's migrations 0070 to 0079 run at the first start, and the v0.8.7 notes carry the
`maintenance-key` marker. A server that ran v0.8.6 replaces the binary, and a deployer upgrading
from v0.8.6 runs the `maintenance-key` step again: it converts a deployer key v0.8.6 left suspended,
and answers 200 unchanged for one already converted. None of ADR-0097's deferrals is in this
hotfix: #534, #535, #536 and #537, and the recovery coverage limit #531, wait for v0.8.8.

## Upgrading to v0.8.6

### Upgrade in order: one admin, an unlinked CLI admin key

This is the procedure for a production tenant with one admin person whose CLI admin key, the key
`oml bootstrap claim` stored, has no accepted link to that person. Each step's detail is in the
subsection it names. Do them in this order: the first start of v0.8.6 suspends that key, and
step 5 is the one way back to it ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md), Production migration; the operator's decisions
of 2026-11-28, D27).

1. **On v0.8.5, take the read-only counts.** Run `scripts/ops/read_only_counts.sh` as
   [the v0.8.5 section](#the-last-admin-entry-the-denys-reason-and-the-counts-before-v086) shows.
   `unlinked_admin_keys` is the number of admin keys the first start suspends: bearer keys with
   no accepted link and no link awaiting acceptance, not `used_by: service`.
   `service_admin_keys` is the number of service keys, whose bearer ones the start converts to
   maintenance keys instead. `sole_admin_after_upgrade` is what migration 0079 leaves: 1 when
   the tenant stays in `sole_admin`, 0 when two distinct users ever held accepted, undisabled
   admin entries at the same time. It replays the tenant's admin-entry events in journal order
   exactly as 0079 does (the two texts are asserted identical), so a pending admin invitation
   never accepted, an admin entry renamed to another user, and admins who held the flag one after
   another keep 1. `admin_persons_ever` is the distinct users any admin-flagged allowed, changed
   or accepted event ever named, which 0070 and 0077 counted and 0078 and 0079 correct; it is kept to
   show which tenants 0077 would have moved. A tenant at 0 waits on a second admin person for
   every widening act from the upgrade on. That person must hold a live admin flag accepted seven
   days before the act (d10, d11). A tenant at 0 with only one live admin today cannot widen after
   the upgrade: no new key, grant, admin flag or public set. Before the upgrade, add a second
   admin person and let the flag age seven days. Otherwise expect every widening act to wait, and
   to expire after seven days.

   Also check that no deployer file holds the CLI's admin key. Run `oml whoami` under each admin
   key file, `/etc/oml-deployer/admin.env` (the deployer's `ADMIN_ENV`) and `/etc/oml/admin.env`
   (ADR-0097's migration table names both), and under the CLI's own credentials, and compare the
   `key_id`s. Step 5 converts every key a deployer file holds to
   maintenance, for good, and `link-self` then refuses it. If a file holds the CLI key, issue a
   separate deployer key on v0.8.5 and put that in the file before upgrading.

   Then read `used_by` from `oml whoami` under the CLI's credentials. Step 6 links only a key
   `used_by: person`; `link-self` refuses any other (`details.reason: not_used_by_person`). A
   CLI admin key issued by `oml keys issue --role admin`, whose default is `used_by: agent`, cannot
   be linked. Plan to replace it after the upgrade: issue a new admin key to the operator's person
   from the console's admin key builder (`/web/admin/keys/new`), which in a `sole_admin` tenant
   takes effect at once, put it in the CLI's credentials, and revoke the old key.
2. **Set the operator token directory and the mail relay.** Set `operator.token_dir` (and
   `OML_OPERATOR__TOKEN_DIR` in root's shell), `mail.host` and `mail.from`, as
   [the operator token section](#the-operator-token-the-host-settlement-and-the-mail-relay) says.
   The directory must be writable inside the server unit's sandbox. The server reads them at its
   first start.
3. **Install the deployer that knows the maintenance-key marker, before the server.** The v0.8.6
   release notes carry `<!-- oml-deployer: post-step maintenance-key -->`, and a deployer that
   does not know a marker refuses the release. Upgrade the deployer first, then let it fetch
   v0.8.6.
4. **Upgrade.** Migrations 0070 to 0079 run in one transaction each
   ([below](#migrations-0070-to-0073-and-0077-to-0079-admin-acts-the-create-flag-public-and-suspensions)).
   At the first start the server does two things, both journalled under the tenant's reserved
   server issuer:
    - It converts each admin key `used_by: service` into a maintenance key in place, with the
      same value (`key.converted`, `cause: upgrade`).
    - It suspends each other admin key that has no accepted link (`key.suspended`, `cause:
      unlinked`). A key whose link waits for its person's acceptance is not suspended.

    The CLI admin key is `used_by: person`, so it is suspended. From then on it answers
    `auth.invalid`, `details.reason: suspended`, on every route but three: `GET /v2/whoami`,
    `POST /v2/keys/self/link` and `POST /v2/keys/self/convert`.
5. **Convert each service key that still holds an admin key.** The deployer's post-step runs
   `oml keys convert-self --to maintenance` under the key file it reads. Run `oml whoami` under
   each of `/etc/oml-deployer/admin.env` and `/etc/oml/admin.env` and check that it shows `role:
   maintenance`; under a file the deployer does not read, run `oml keys convert-self --to
   maintenance` by hand. A file left suspended is revoked after 30 days, and whatever reads it
   then fails. A suspended key
   may run it, and the conversion lifts the suspension in the same commit
   (`key.suspension_lifted`, then `key.converted`). The files keep the same value. A key the
   first start already converted answers 200 with its record and journals nothing, so the
   post-step passes on every run. A key whose link awaits acceptance is refused `link_pending`.
   Any other admin key a service holds, `used_by: person` or `used_by: agent` (the CLI's default
   for `oml keys issue --role admin`), is suspended at the start and runs the same command.
   `convert-self` warns on stderr when the key is an admin key used by a person, the one kind
   `link-self` links: converted, it never links to that person, so a person whose only CLI admin
   key it is needs another one first.
6. **Link the CLI admin key to the operator, and accept within 30 days.** Under the CLI key, run
   `oml keys link-self --person <operator> --reason <why>`, then accept the link on the console's
   Keys page as that person
   ([the unlinked admin key section](#the-unlinked-admin-key-suspended-at-the-first-start)). The
   acceptance lifts the suspension. A key still unlinked 30 days after its suspension is revoked
   by the server's minute sweep, and `oml doctor`'s `admin.key_unlinked_suspended` shows the days
   left.
7. **Check.** `oml doctor` under the linked CLI key shows no `admin.key_unlinked_suspended` line.
   It also shows `auth.log_coverage` until the authentication table holds 30 days (migration
   0076). `oml admin rescan --record-held` runs under the maintenance key.
8. **Change provisioning that bootstraps a server.** `oml bootstrap claim` and `oml quickstart`
   now require `--person <name> --email <address>`, the admin key's person and that person's
   sign-in address (d21). A script that calls either without them, such as an `oml-devops`
   provisioning step, is refused `request.validation` and claims nothing.

Two items in ADR-0097's migration table are deferred to v0.8.8 (#537; first to v0.8.7) by the operator's decision of
2026-11-28 (D27). In a multi-admin tenant, the admin-issued keys, grants and connections in
another person's root are not made pending, and the investigations opened by keys that d16 now
refuses stay open. In a one-admin tenant neither changes anything, because there is no second
admin person to confirm. Since v0.9.1 the second item is built: at each start the server closes
every open investigation whose opening key counts as no person or is no admin key, journalled as
`admin.investigation_closed` with `cause: upgrade` under `oml-server`, and prints how many it
closed. The root-reach item is built too: in a tenant that is not `sole_admin`, a grant a key holds
on a node in another person's root from before admin acts is revoked, `grant.revoked {cause:
upgrade}`, into a pending `add_grant` act of the server's that a second admin person confirms to
re-issue it, and a connection opened from a connect code an admin key minted for a key in a person's
root before admin acts is revoked; the start prints both counts (#537).

### The unlinked admin key suspended at the first start

At the first start of v0.8.6, every admin key with a bearer credential and no accepted link to a
person is suspended (`key.suspended`, `cause: unlinked`). The exceptions are a key `used_by:
service`, which the start converts to a maintenance key instead, and a key whose link waits for
acceptance (d21, d22; D27). A suspended key answers `auth.invalid`, `details.reason: suspended`,
everywhere except `GET /v2/whoami`, `POST /v2/keys/self/link` and `POST /v2/keys/self/convert`.
Under such a key every CLI admin act is refused this way, `oml keys issue-agent`, `oml keys
issue`, `oml deny set` and the `oml-admin:issue-agent-key` skill among them. The console's admin
pages are unaffected, because they read through `<user>-admin`.

The key is revoked 30 days after its suspension if it is still unlinked
(`UNLINKED_ADMIN_KEY_WINDOW_SECS`), by the lead's minute sweep, so within a minute of the 30 days
and without a restart. `oml doctor` names it with the days left
(`admin.key_unlinked_suspended`). There are two ways out:

- **Link it.** `oml keys link-self --person <name> --reason <why>` under the key, then that person
  accepts the link on the console's Keys page. `link-self` refuses a key that is not `used_by:
  person` (`key.link_refused`, `details.reason: not_used_by_person`).
- **Convert it.** A service's key runs `oml keys convert-self --to maintenance` and keeps only the
  counts and the rescan.

A key that can do neither is replaced: an admin person issues a new admin key to their own person
from the console's admin key builder (`/web/admin/keys/new`, role admin). In a tenant that has only
ever had one admin person, that issuance takes effect at once, marked `sole_admin`.

### Migrations 0070 to 0073 and 0077 to 0079: admin acts, the create flag, public and suspensions

- **0070** adds `admin_acts`, one row per admin act folded from `admin.act`. It also adds
  `api_keys.pending_act_id`, `web_emails.admin_since` and `tenants.sole_admin` (true by default),
  and backfills the last two from the journal: each admin entry's accepted flag time, and
  `sole_admin` false where two or more users were ever named by an admin-flagged entry event
  (d1, d2, d10, d11). The backfill reads the journal once per admin entry and once per tenant,
  each read a scan of that tenant's allowlist events.
- **0071** adds `grants.may_create`, false for every existing grant (d31). It is a catalog change
  with no row rewritten.
- **0072** adds `workspaces.public`, false for every workspace, `workspaces.public_act_id`, and a
  partial index on public nodes that no existing row meets ([ADR-0098](../adr/ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md) d10). No key's reach
  and no recall changes at the upgrade.
- **0073** adds `grants.revoked_epoch` and the suspension columns on `api_keys`:
  `suspended_cause`, `suspended_act_id` and `suspended_at`, with their constraints (d8, d10, d21).
  Every existing row reads not suspended, until the first start suspends the unlinked admin keys.
- **0077** runs 0070's two backfills again, once per tenant with the tenant bound. On a database
  with forced row-level security, 0070's backfills ran with no tenant bound and changed no row.
  0077 fills `admin_since` where it is still NULL and only turns `sole_admin` false, with the same
  predicate as 0070 and as `admin_persons_ever`, so running it twice changes nothing.
- **0078** replaces that predicate with a replay. Per tenant, it walks the admin-entry events
  (`web.email_allowed`, `web.email_changed`, `web.email_accepted`, `web.email_removed`,
  `web.user_disabled`, `web.user_enabled`) in journal order with the folds' own semantics, and
  sets `sole_admin` false only where two distinct users held accepted, undisabled admin entries at
  the same time, as the live fold reads it; where 0077 cleared it otherwise, it is true again
  (ADR-0097, amendment of 2026-11-28 (third); D29 is unchanged, since no tenant the live fold
  took out of `sole_admin` gets it back). It sets each accepted admin entry's `admin_since` to the
  fold's value, which a later unchanged re-send no longer moves. It reads each tenant's
  admin-entry events once.
- **0079** runs that replay again with the one event 0078 left out, `web.signed_up`, which the
  fold applies as an insert, as it applies `web.email_allowed`; and a `web.email_changed` on an
  entry no earlier event names inserts it rather than being skipped. 0078's claim that no tenant
  the live fold took out of `sole_admin` gets it back was false for one case: a person who signed
  up and was later flagged admin by a change was not counted, so a tenant with two live admin
  persons went back into `sole_admin`. 0079 replaces 0078's result in every tenant, reading each
  tenant's admin-entry events once more. `sole_admin_after_upgrade` in the read-only counts is
  0079's replay.

Each file waits at most five seconds for a lock. While it holds one, reads of the table it
changes wait for the migration's commit.

### Migration 0074, counted persons and the CLI admin key's link

Migration 0074 adds two empty tables, `admin_read_counts` and `notices`, each with its key and
tenant policy; it reads and rewrites no existing row, so it takes its locks only for the catalog
change. The fold fills them from new events: each admin-read page counts against the persons whose
roots it read, and an act against an admin, offensive narrowing or a reach into a person's root
under `sole_admin` writes its notices in its own commit ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d6, d16, d20, d24).

Three rules start at the upgrade and need a person behind a key ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d12, d16, d17):

- An instruction verdict and a status ratification need a key that counts as a person. A tenant
  reviewer key `used_by: person` that no person accepted a link for now approves knowledge only;
  link it to its person from the admin console's Keys page, and that person accepts it, before
  the upgrade, or its next instruction approval answers `review.person_required`,
  `details.reason: counts_as_no_person`.
- A ratifier must be another person than the proposer's. A tenant where one person proposes and
  ratifies through two keys needs a second person to ratify, except in a `sole_admin` tenant.
- The admin read needs a person-linked admin key or a session. Before the upgrade, link the CLI
  admin key that opens investigations. With a second admin person, their console links it and the
  operator accepts. In a one-admin tenant, after v0.8.6 starts, run `oml keys link-self --person
  <operator> --reason <why>` under that key and accept the link from the console (d22). Until
  then the key is suspended: every route but `whoami`, `self/link` and `self/convert` answers
  `auth.invalid`, `details.reason: suspended`, `oml admin read` included. Thirty days after the
  start the key is revoked
  ([the unlinked admin key section](#the-unlinked-admin-key-suspended-at-the-first-start)).
  The console's admin pages read as usual through `<user>-admin`.

### Migration 0075, the maintenance role and the deployer's keys

Migration 0075 adds two nullable columns, `admin_acts.confirm_reason` and `api_keys.issuer_person`,
and replaces `api_keys`'s role check so it admits `maintenance`, validated in the same
transaction: one scan of `api_keys`, which is small, and no row rewritten ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d18, d26).
A key issued before it records no issuer's person, and an act confirmed before it no reason.

No service needs an admin key from v0.8.6 on (d18). The first start converts each admin key
`used_by: service` into a maintenance key itself (`key.converted`, `cause: upgrade`). After the
upgrade, each other admin key a service holds, the deployer's among them, converts itself in
place, even while it is suspended as unlinked. Under that key run

```bash
oml keys convert-self --to maintenance
```

The key keeps its value, so the files that hold it need no change, and from then on it reads the
counts `oml doctor` reads and runs `oml admin rescan --record-held`, and nothing else. The release
notes carry `<!-- oml-deployer: post-step maintenance-key -->` for a deployer that runs the step
itself. Session keys are issued by the tenant's reserved server issuer from the first sign-in
after the upgrade; open sign-up's `signup.issuer` is read and ignored, and `oml doctor` names it
until it is removed.

Three changes that clients send ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d7, d26):

- `POST /v2/admin/acts/{act}/confirm` requires a `reason` (`oml admin confirm <act> --reason`).
- A link of a key to a person requires a `reason`, on `POST /v2/keys/{key}/link` and `POST
  /v2/keys/self/link` (`oml keys link-self --reason`).
- An older CLI or console that sends neither is refused `request.validation` with
  `details.field: /reason`, and nothing is journalled.

### The operator token, the host settlement and the mail relay

From v0.8.6 each server start writes one operator token per tenant to `operator.token_dir`,
`oml-operator` under the server's working directory by default, mode 0600 in a 0700 directory
([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d19; answer 13). Before the upgrade, point it at a directory on the state volume that only
root and the server's user reach, such as `/var/lib/oml/operator`, and set
`OML_OPERATOR__TOKEN_DIR` to the same path in root's shell, so `oml operator settle` finds it.
The server keeps no token across a restart, and needs no step of its own: the first start writes
the files.

The directory must be writable inside the server unit's sandbox. A unit with
`ProtectSystem=strict` and `ReadWritePaths=/var/lib/oml` can write `/var/lib/oml/operator` and
nothing outside `/var/lib/oml`. The default, `oml-operator` under the working directory, is
`/oml-operator` for a unit that sets no `WorkingDirectory`, which such a unit cannot write either. A start that cannot
write the tokens logs `operator_tokens_unwritten` and keeps serving, `oml doctor` warns
`operator.token_unwritten`, and `oml operator settle` and `recover` are refused until the
directory is writable. After the first start, check that doctor shows no
`operator.token_unwritten`.

Configure the mail relay for the settlement notice (d20; answer 14): set `mail.host`, `mail.from`
and, when the relay is not on 25, `mail.port`. The relay is a local one that handles TLS and
authentication; the server holds no mail credential. Without it, `oml doctor` warns
`notice.mail_unconfigured`, and a settlement's notice reaches admins in-product only.

### Migration 0076, the authentication table and the operator's recovery

Migration 0076 adds three tables ([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d19; answer 24 of 2026-11-28):
`key_authentications`, one row per tenant, key and UTC day a key authenticated, with a count;
`key_authentications_installed`, one row holding the time the migration ran; and
`operator_recoveries`, the recoveries `oml operator recover` requests. It reads and rewrites no
existing row, so it takes its locks only for the catalog change.

From the first start of v0.8.6 the server writes a key's row at its first authentication of each
UTC day, an admin person's sign-in included, one upsert per key per day, and a sweep each minute
deletes rows of a day more than 30 days back. This is the one log the server keeps
([ADR-0042](../adr/ADR-0042-every-request-logs-one-line-under-an-id-the-caller-may-name-and-metrics-stay-off-the-public-port.md) d8, as amended on 2026-11-28): ids and a count, never a principal, address or
request id. The request log itself stays stderr JSON lines. A key the upgrade window alone admits, an
admin key suspended as unlinked or one whose link waits on its person, writes no row when it reads
`GET /v2/whoami`, links itself or converts itself, so it never counts as admin activity to recovery
(from v0.8.7).

The table covers nothing on the upgrade's first day, so `oml operator recover` refuses
`log_too_short` for the first 30 days after the upgrade, and `oml doctor` warns
`auth.log_coverage` until then. No step is needed: the coverage grows with traffic. Set
`mail.host` and `mail.from` before a recovery is ever needed, since its email is how a dormant
admin learns of it (d20).

The recovery sweep runs in every server that writes operator tokens, which `oml-server` does at
each start. Its state is the database's: a restart resumes a waiting recovery, and with several
replicas each request completes once.

## Upgrading to v0.8.5

v0.8.5 runs three migrations, 0067 to 0069, lets `oml_write` create a child workspace, write
guardrails and propose status and brief changes, adds the console round's pages and key rotation.
The server, the SDKs and the CLI upgrade in one window.

### `oml_write` writes guardrails, creates a child workspace and proposes status and brief changes

v0.8.5 adds three modes and one object to `oml_write`, and no tool ([ADR-0095](../adr/ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md)). Kind `guardrail`
takes a `guardrail` object, `{severity, rule?}`, and a person approves every version, as on the
HTTP API. `create_workspace` creates a child inside the person's own root, from a contributor key
that names that person and from no other key (`access.verb_ceiling`, `details.reason`
`create_is_own_root_only`). `propose_status` proposes a status move from a reviewer key, and
`propose_brief` proposes a brief member from a contributor or reviewer key; a different identity
ratifies each, never over MCP. `oml_workspace` stays read-only, and `my_effective_verbs` gains
`create_workspace` and `propose_brief` where a key may use them. Every annotation is unchanged, so
a client permission rule that allows `mcp__plugin_oml_oml__oml_write` without a prompt, or
`mcp__plugin_oml_oml` for all three tools, now admits a create and both proposals without one
too. To keep a prompt before them, put `oml_write` under an ask rule.

The HTTP API changes in five places. `POST /v2/edges` with `kind: brief` admits a contributor key
holding submitter on the workspace. Both proposal routes answer `409 proposal.pending`, naming
the live proposal in `details.transition_id` or `details.edge_id`, when one to the same status,
or of the same claim for the same brief, is live: a script that proposed the same move twice now
receives the 409. `limit.quota`'s `details.quota` gains `workspaces`, and the three create and
proposal bodies take an optional `reason`. The pending transitions on `GET /v2/workspaces/{w}`
and the pending brief edges on `GET /v2/edges?kind=brief` gain `proposed_at` and `proposed_by`,
the latter `{id, name}` to a key of the proposer's person and null to every other. The two new
verbs in `my_effective_verbs` are values the v0.8.4 Python SDK's generated model does not know: its
workspace read raises `ValueError` on a v0.8.5 server wherever a key holds either, so the Python
SDK upgrades with the server; the TypeScript SDK reads them as strings. The SDKs also gain a
`ProposalError` class for the new `proposal` error family.

From v0.8.5 on, both SDKs tolerate values a later server adds: the Python SDK keeps an enum value
its spec does not list, such as a new verb or state, as its string instead of raising, and an
error code it has never seen lands in its family's class, as the TypeScript SDK already did. So
this is the last upgrade in which an SDK must move in the server's window for new values alone.

The notice to send to client owners:

> From v0.8.5 `oml_write` also writes guardrails (kind `guardrail` with a `guardrail` object),
> creates a child workspace inside the person's own root (`create_workspace`), and proposes a
> status move or a brief member (`propose_status`, `propose_brief`). Each proposal is ratified by a
> different identity. A client rule that allows `oml_write` without a prompt now admits these too.
>
> Upgrade the Python SDK with the server: the v0.8.4 Python SDK raises `ValueError` on the new
> `my_effective_verbs` values a v0.8.5 server serves. From v0.8.5 on the SDKs keep a value they do
> not know as its string.
>
> A key can now be rotated: `oml keys rotate <key> [--grace <dur>]`, `POST
> /v2/keys/{key}/rotate`, or **Rotate** on the console's Keys tab gives a key a new value, shown
> once, and keeps its name, grants and limits. With a grace of up to 24 hours the previous value
> keeps working until then for memory reads and writes, verdicts, edge proposals and ratifications,
> settling a fix, withdraw, uploads, imports into an existing workspace and export; it is refused
> every admin act and every act that creates a credential or changes structure or authority.
>
> The last admin of a tenant is kept on every surface: `oml web allow` un-flagging, and `oml web
> remove` removing, the last admin entry are now refused (`request.validation` naming `admin`)
> under a bearer admin key too, as the console already refused them.

### Migration 0067 adds the `workspaces` meter

Migration 0067 adds `account_meters.workspaces` and `usage_daily.workspaces`, admits
`workspaces` in `user_quotas`, and fills every account's counter from its tree: the workspaces
below its root, whoever created them. It replaces `oml_account_source` with the same definition
plus that count, so `oml doctor`'s `warn usage: … drift` line covers the meter, and the existing
`warn quota:` line warns at 80% of its limit. What it costs a live database: two columns with a
constant default, added without rewriting a row; one check on `user_quotas` replaced and validated
by a scan of that small table; and one aggregate of `workspaces` and one update of
`account_meters` per tenant. A lock is waited for at most 5 s.

The `default` profile leaves `workspaces` unlimited. A deployment sets a limit with
`quota.workspaces` (`OML_QUOTA__WORKSPACES`) or `quota.profile.<name>.workspaces`, as every
other limit is set ([configuration](configuration.md)); 100 per account is the value ADR-0095
records for an open sign-up deployment, an unmeasured value recalibrated with the other limits under
[#164](https://github.com/e8kor/open-memory-lab/issues/164) ([ADR-0095](../adr/ADR-0095-an-agent-creates-its-own-child-workspaces-writes-guardrails-and-proposes-status-and-brief-changes-through-oml-write-and-every-verdict-and-setting-stays-with-people.md) d11 Q4). Past the limit a create
is `429 limit.quota` and journals nothing.

### Migration 0068 adds the imports index

Migration 0068 adds one index on the imports table (`imports_importer_created`), which the new
imports listing reads; a deployment with few imports builds it at once. Clients read the new
answer fields as optional: `GET /v2/keys` serves each grant's `covers` and an older server's
answer reads as `subtree`; `whoami`'s person block serves `profile`, `period` and
`usage.recalls`. A person's own issuance now takes grants, a default workspace, a guardrail scope,
a rate and the role `submitter` ([ADR-0096](../adr/ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md)).

### Migration 0069 and key rotation

`oml keys rotate <key> [--grace <dur>] [--out <file>]`, `POST /v2/keys/{key}/rotate` and **Rotate**
give a bearer key a new value and keep everything else ([ADR-0096](../adr/ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md) d13). The key rotates
itself; a person rotates their own contributor, reader and submitter keys from the Personal Keys
tab; an admin rotates its own admin key and, from the admin one-key page, a tenant key that names
no person. In v0.8.5 an admin is refused another admin's key (`not_admins_key`) and a key of a
person (`in_persons_root`), and v0.8.6 keeps both refused: rotating them under [ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md)'s confirmation is not built. Migration
0069 adds one empty table, `key_previous_hashes`, which holds a rotated key's previous hash while
its grace lasts; it reads and locks nothing existing. A key value's `whoami` reads one row more,
and serves `rotation_grace_until` while a grace is open, which `oml doctor` prints as `info
key.rotation_grace_open`. During the grace the previous value still runs memory reads and
writes, verdicts, edge proposals and ratifications, settling a fix, withdraw, uploads, imports into
an existing workspace and export. It is refused every admin act and every act that creates a
credential or changes structure or authority: every key act and admin verb, creating a workspace,
its mode and federation, status proposals and ratifications, accepting a key link and every session
key act (`access.verb_ceiling`, `previous_value`). To roll the operator's or a deployer's key, rotate it
with a grace, move each client to the new value, and let the grace end.

### The console's new paths, Grant read, the brief and the CLI's skills

The console serves four new paths: `/web/keys/new` (the key builder), `/web/admin/fixes` (the
Fix tab's act), `/web/workspaces/import` (the import hand-off and list) and `/web/todo/fix` (where
a person confirms or reverts an admin fix). `POST /web/workspace`, the workspace page's status
proposal and brief ratification, is on a path a proxy already routes. A proxy that routes
`oml-web`'s paths by name adds the four, as `deploy/caddy/Caddyfile`, both compose files and the
chart's `web.ingressPaths` do.

Administration, People gains **Grant read** (user, workspace): `POST
/v2/web/users/{user}/capacities` takes `capacity: read`, which gives `<user>-web` a `reader` grant
on the workspace, reached at the person's next sign-in, so their Memories and Catalog list it. The
admin workspace page links **Browse as <user>** where the admin's own person holds that read
([ADR-0096](../adr/ADR-0096-a-person-builds-a-key-in-the-console-with-grants-inside-the-own-root-and-a-rate-and-the-admin-reads-one-key-and-sets-its-limits.md), operator decision of 2026-11-25). `POST /v2/edges` with `kind: brief` and `GET
/v2/edges?kind=brief` accept a person's session. `oml write --kind skill --skill-name <name>
--skill-description <line>` writes a skill, and `oml write --help` lists `skill` and `document`.

### The last admin entry, the deny's reason, and the counts before v0.8.6

The last live admin entry of a tenant is now kept on every surface: `oml web allow` un-flagging it
and `oml web remove` removing it under a bearer admin key are refused, `request.validation` naming
`admin`, as the console already was, and `keep_an_admin` is read and changes nothing
([ADR-0097](../adr/ADR-0097-every-admin-act-is-one-journalled-record-narrowing-takes-effect-at-once-widening-waits-on-a-second-admin-person-and-every-admin-key-belongs-to-a-person.md) d25, d27). A denial's `reason` is scanned and journalled in `key.denied` when
sent.

Before the v0.8.6 upgrade the operator takes the read-only counts ADR-0097 sizes it by, on the
database host, with the owner role's password in `PGPASSFILE` or `~/.pgpass`:

```sh
PGPASSFILE=~/.pgpass \
OML_COUNTS_DATABASE_URL=postgres://<owner role>@<host>/<database> \
  scripts/ops/read_only_counts.sh > counts.csv
```

The URL names the database owner role and carries no password; the script refuses one that does,
so no process listing shows it. The owner role is `NOSUPERUSER NOBYPASSRLS` and every table forces
row-level security, so the script lists the tenants under `oml.startup_check`, which the tenants
table's listing policy admits, and counts each tenant under its own `oml.tenant_id`. It runs one
`READ ONLY` transaction in a read-only session and ends in `ROLLBACK`, so it changes nothing. It
prints `count,tenant,value` for unlinked admin keys, service admin keys, grants in another
person's root, admin-issued user keys and connect codes, open investigations, and
`admin_persons_ever`, 2 or more where a tenant ever had two admin persons, and exits non-zero,
printing no counts, when the role sees no tenant. The HTTP API serves no tenant-wide key or grant
listing, so the counts read the database.

## Upgrading to v0.8.4

v0.8.4 runs three migrations, renames the writer role, folds `oml_withdraw` into `oml_write`, and
makes links and sign-in emails wait on their person.

### Contributor and submitter replace writer: clients upgrade in the server's window

v0.8.4 renames the writer role on every surface in one cut, with no alias
([ADR-0093](../adr/ADR-0093-contributor-and-submitter-replace-writer.md)). A key that recalls and
writes is a `contributor`, a key that writes without recall is a `submitter`, and the grant role
that confers writing is `submitter`. A v0.8.4 server reads `writer` as unknown input: as a role on
HTTP, MCP, the SDKs or the CLI it is `request.validation`, with no `details.renamed_to`, because it
has two successors. `oml keys issue-agent --write-only` is retired; `--role submitter` replaces it.

**Clients upgrade in the same window as the server, and no key is issued or listed until both
run v0.8.4** (ADR-0093 d7 and d8, the operator's decision of 2026-11-24). Recall and write work
across the two versions. Key issuance and key listings do not: a v0.8.4 server refuses a v0.8.3
CLI, plugin or SDK that sends `writer` or `--write-only`, and a v0.8.3 server refuses a v0.8.4
client that sends `contributor` or `submitter`; each issues nothing. The notice to send before
the date:

> OML v0.8.4 renames the writer role. A key that recalls and writes is a **contributor**. A key
> that writes without recall is a **submitter**. The grant that confers writing is `submitter`.
> The server and the CLI, plugins and SDKs upgrade in one window. Recall and write keep working
> while one side runs v0.8.3 and the other v0.8.4. No key is issued or listed until both run
> v0.8.4: a v0.8.4 server refuses a v0.8.3 client's `writer`, and a v0.8.3 server refuses a v0.8.4
> client's `contributor`. Existing writer keys become contributor keys. One issued with
> `--write-only` keeps working, and `oml doctor` names it a contributor without recall. Issue a
> submitter key with `--role submitter` and cut the old one off. Memories, key values, grants and
> names are otherwise unchanged.

### What v0.8.4's migrations cost

The server runs 0063, 0064 and 0066 at boot, in that order, before it serves, as [Upgrade in order](#upgrade-in-order) says. Each waits at most 5 s for a lock. On a v0.8.3 database, which holds 0065 already, 0063 and 0064 run after 0065: sqlx applies every migration the database has not recorded, in number order, so a version lower than the newest applied is expected here and is no error. 0066 runs last.

| Migration | What it does to each tenant | What waits, and for how long |
|---|---|---|
| 0063 | Creates the empty `admin_investigations` table with its policy, its update guard and column grants | Catalog changes only; nothing waits beyond the 5 s lock bound. |
| 0064 | Creates the empty `admin_fixes` table, adds four nullable columns to `memories`, `link_pending_user_id` to `api_keys` and `pending_since` to `web_emails`, all with no default, moves every key's link but the bootstrap admin key's to `link_pending_user_id`, adds the `api_keys_link_guard` insert and update guard, replaces the `api_keys_linked_user` check with a looser one and adds `api_keys_link_pending`, both validated in the same transaction | Every lock 0064 takes is held until it commits. The link move and the two VALIDATE scans of `api_keys`, a row per key, run under the ACCESS EXCLUSIVE lock the check swap takes, so key lookups wait for all three: the fourth review of #498 measured about 400 ms at 1,000,000 keys of which 10,000 are linked. A tenant holds hundreds of keys. `memories` and `web_emails` are locked for catalog changes that rewrite no row, so their reads and sign-ins wait until the commit too. |
| 0066 | Rewrites `api_keys.role` from `writer` to `contributor` and `grants.role` from `writer` to `submitter` under each tenant's row security, and replaces the `api_keys_role_check` and `grants_role_check` checks | Reads two small tables, a row per key and per grant. The upgrade stops the lead, `oml-web` and the lake writer first, so nothing waits on its locks. |

### The upgrade is not rolling

The steps follow ADR-0093 d8 and ADR-0091 d12's runbook:

1. Announce the window with the notice above.
2. Back up and verify that the backup restores ([restore](restore.md)): migration 0066 has no
   reverse.
3. Stop `oml-web`, the lead and the lake writer, and start v0.8.4 of all three from one tag.
   The server runs 0063, 0064 and 0066 as [What v0.8.4's migrations cost](#what-v084s-migrations-cost)
   says.
4. Check `oml doctor`, `oml verify` and migration 0066's law (ADR-0093 d5): no role check names
   `writer`, so no role column can hold it. As the database owner,
   `SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE conname IN
   ('api_keys_role_check', 'grants_role_check');` lists the two checks, and neither names `writer`.
   Signed events keep `writer` and are read through the former-name map's rule 7; a `writer` the
   map does not cover fails `journal_unmapped_former_name`.
5. In the same window, upgrade the operator's own clients. Only once the server and the
   clients run v0.8.4, issue or list keys, and reissue any key `oml doctor` names under
   `key_contributor_without_recall`: issue a submitter key with
   `oml keys issue-agent <name> --role submitter` and cut the old one off.

### `oml_withdraw` is now `oml_write {withdraw}`

v0.8.4 serves three MCP tools, `oml_write`, `oml_read` and `oml_workspace`
([ADR-0083](../adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md),
amendment of d13 of 2026-11-24). A held write is withdrawn with `oml_write` and
`withdraw: <artifact_id>`, an optional `reason` and an `idempotency_key`; the answer carries
`mode: "withdraw"`. `oml_withdraw` is no longer listed, and a call to it is refused as an
unknown tool (JSON-RPC -32602), with no alias. The HTTP route
`POST /v1/memories/{artifact_id}/withdraw`, `oml withdraw` and the console's **Withdraw** are
unchanged. A client that lists tools at each session start, as the plugin and the claude.ai
connector do, finds the new mode without a change to its tool list; a script or an agent prompt
that names `oml_withdraw` changes in the server's window, since a v0.8.3 server refuses the
`withdraw` field, and so do the client's permission rules. A
permission rule that names the old tool, such as a deny or ask rule on
`mcp__plugin_oml_oml__oml_withdraw`, protects nothing after the upgrade: no tool has that name. A
rule that allows `mcp__plugin_oml_oml__oml_write` without a prompt, or `mcp__plugin_oml_oml` for
all three tools, now lets withdraw through without one too. To keep a prompt before a withdrawal,
put `oml_write` under an ask rule. The notice to send with the role-rename notice:

> OML v0.8.4 folds the `oml_withdraw` MCP tool into `oml_write`. Withdraw a held write with
> `oml_write` and `withdraw` set to its artifact id, with an optional `reason` and an
> `idempotency_key`. After the upgrade a call to `oml_withdraw` is refused as an unknown tool.
> A permission rule that names `mcp__plugin_oml_oml__oml_withdraw`, a deny or ask rule included,
> protects nothing, and a rule that allows `oml_write` without a prompt now lets withdraw through
> without one too. The HTTP route, `oml withdraw` and the console's Withdraw are unchanged.

### Admin fixes, links and sign-in emails

**Link the admin key before a fix, and have its person accept the link.** From v0.8.4 an admin fix (ADR-0089) is taken only by an admin key that acts for its person; one with no link, or with a link its person has not accepted, is refused `admin.fix_requires_person` with `details.reason: unlinked`. A new server links its first admin key at setup: `oml bootstrap claim <key-name> --token-stdin --tenant-name <tenant> --principal <name> --person <name> --email <sign-in email>` creates that person's user root, links the key and records the email as the person's accepted admin sign-in, all at once because that person runs the setup. An upgraded server's admin keys are unlinked: a console admin links each on the admin Keys page (`/web/admin/keys`): show the person, then name the key in the **Link key** form; the person is one other than the console admin's own, since a self-link is refused. The link then waits until that person signs in and chooses **Accept link** on their own Keys page (`/web/keys`); any key's link waits the same way (ADR-0085 d16). A console admin session key acts for its own person and needs no link. `oml doctor` (admin key) warns `key.link_pending` with the count of links that wait.

**Links made before v0.8.4 wait on their person.** 0064 moves the link of every linked key to pending, except the bootstrap admin key's, the first admin key the setup issued, which no key issues. Before v0.8.4 only a tenant key that is not an admin key could be linked. Each person accepts their links with **Accept link** on their Keys page before the keys act for them again. Production runs v0.8.3, which links keys from the console (ADR-0085 d16), so it may hold links that 0064 moves. From v0.8.4 the database refuses an update of `api_keys.linked_user_id` that is not an unlink, an acceptance of the pending link, or the setup's link of its own admin key while that key is the tenant's only one, and an insert of a key that carries a link or a pending link. It does not guard who sets `link_pending_user_id`, a key's `hash` or `web_emails.pending_since`: the serving role writes those, as [ADR-0045](../adr/ADR-0045-people-sign-in-to-a-user-page-and-an-admin-page-on-the-servers-own-origin.md)'s limits record.

**An address added for an existing person waits on that person.** From v0.8.4 an email an admin adds with `oml web allow`, `POST /v2/web/emails` or the console's allowlist page, for an existing person, or an entry changed to name one, is pending: it signs in to nothing, refused `auth.invalid` with `details.reason: email_pending`, until that person signs in with an address they already use and chooses **Accept sign-in email** on their Keys page (`/web/keys`), where each pending address shows whether it signs in as an admin and the admin key that added it. An existing person is one a sign-in entry or a session key names, or whose user root a key names: a user key issued in it (`oml keys issue --user`), a key linked to it, or a link to it that waits. The person or an admin removes a pending address. A person no key and no entry names takes a first address at once, as before. The person the setup's `--person` names takes the `--email` the setup sends; an address added for them later waits. `oml doctor` (admin key) warns `web.email_pending` with the count. A person whose root holds keys but who has no sign-in email cannot get console access to that root, and this lasts: an address added for them waits on a session they cannot open, and the old root has no console route of its own. Such a person signs in under a new user name, and the keys issued in the old root count as the issuing admin's person (ADR-0089, the operator's decision of 2026-11-20). To restore console access for an admin who lost every provider account, add the new address under a new user name with `--admin`; an address added for the old person would wait on a session they no longer have.

**A database that applied an earlier draft of 0063 or 0064 needs a reset.** Both were edited in place while #498 was open (v0.8.4). A stage or development database that ran a draft of either records the draft's checksum, and the server refuses to start against it with a checksum mismatch for version 63 or 64. Drop and recreate such a database and let the server migrate it from empty; production at v0.8.3 never ran either and needs nothing.

## Upgrading to v0.8.3

v0.8.0 to v0.8.2 were never released: this section applies to an upgrade from v0.7.3 to v0.8.3.

v0.8.3 is one upgrade with four parts, each below: the rename that clients take in the same window
as the server, the migrations whose time adds to the outage, the `storage.url` to set before uploads
and imports are used (an export writes no file on the server), and the rescan the new scanner rule
set asks for. Read all four before the window is announced.

### Workspaces, reviewer, protected, frozen, used by: clients upgrade with the server

v0.8.3 renames five names on every surface in one cut, with no alias
([ADR-0091](../adr/ADR-0091-workareas-become-workspaces-and-the-dreamer-role-becomes-reviewer-on-every-surface-in-one-cut-and-the-journals-former-names-are-read-through-one-map.md)):
workareas become workspaces, the role `dreamer` becomes `reviewer`, the statuses `committed` and
`validated` become `protected` and `frozen`, and a key's `held_by` becomes `used_by`, its value
`human` becoming `person`. A v0.8.3 server reads a former name as unknown input: a former path
answers 404, a former field or enum value is `request.validation`, and a former query parameter or
environment variable is ignored. A v0.7 client that names its workspace only by the former query
parameter is therefore not refused, and its write lands, held, in its key's default workspace. The
header that v0.4.0 already retired is still refused naming its successor.

**Clients and the server upgrade in one window.** The cut breaks both ways: a v0.7 client fails
against a v0.8.3 server, and a v0.8.3 client fails against a v0.7 server. Announce one window to
every key holder, upgrade the server in it, and have every key holder upgrade the CLI, the plugins
and the SDKs in the same window. The notice to send before the date:

> OML v0.8.3 renames workareas to workspaces. A v0.7 CLI, plugin, SDK or console bookmark stops
> working against a v0.8.3 server, and a v0.8.3 one does not work against a v0.7 server: paths,
> fields, the MCP tool `oml_workarea` (now `oml_workspace`), the CLI noun, `OML_CHAT_WORKAREA` and
> the plugin setting `chat_workarea` all change. Upgrade the CLI, plugins and SDKs in the announced
> window: v0.8.3 ignores an old client's workarea query parameter, so a write it sends can land in
> the key's default workspace. Set `chat_workspace`, and update saved permission rules that name
> `oml_workarea`. Memories, keys, grants and workspace names are unchanged. The role `dreamer` is
> now `reviewer`: `--role reviewer` and grants such as `dev:reviewer`. The statuses `committed`
> and `validated` are now `protected` and `frozen`, and a key's `held_by` is now `used_by`, with
> `human` now `person`. Existing keys, grants and workspaces are converted by the upgrade. A read
> without a query now lists the catalog of what the key reads (`oml_read`'s `own` defaults to
> `false`, so an agent asks for its own work with `own: true`; `oml read` with no flags; the SDKs'
> iterators), `kind` is now `kinds` on recall, the listing and the admin search, `oml read --all`
> and `--kind` are removed, and a recall with no `kinds` also returns skill, guardrail and document
> hits; a test is never a recall hit. The Rust SDK's `RecallResponse.steering` is now an `Option`.

**Before the server.** Take a backup and verify that it restores
([restore](restore.md)): migration 0047 has no reverse, and only that verified dump undoes it.
Check that every function whose body names a former name belongs to the role the migrations run
as, since 0047 re-creates each one:

```sql
SELECT proname, proowner::regrole FROM pg_proc
 WHERE pronamespace = 'public'::regnamespace AND prosrc LIKE '%workarea%';
```

**The server.** The upgrade is not rolling: a v0.7 binary cannot read the renamed schema. Follow
[Upgrade in order](#upgrade-in-order) with every node stopped, the console and the lake writer with
them, since the lake writer reads the renamed tables too. At boot the server applies one migration
that renames the schema and converts the stored roles, statuses and holder values. Then check
`oml doctor`, which names `journal_unmapped_former_name` when a journal event spells a former name
the server cannot map, and `oml verify` for every tenant. The signed journal keeps the former names
in the events written before the upgrade; every reader maps them to the new ones after verifying the
signed bytes, so nothing signed is rewritten. An `Idempotency-Key` retried across the cut replays
the response the v0.7 server recorded, in the former names, for as long as the replay window keeps
it.

**After the server.** Set `chat_workspace` wherever `chat_workarea` was set, update permission
rules that name `mcp__plugin_oml_oml__oml_workarea` to `mcp__plugin_oml_oml__oml_workspace`, and
supersede every reviewed steering, guardrail or skill whose text names a former name, each as a
held version reviewed as usual. Bookmarks of the pages `use/workareas/` and
`architecture/workareas/` answer 404; the pages are now [workspaces](../use/workspaces.md) and
[how workspaces grant access](../architecture/workspaces.md).

### What the migrations cost

The server runs the migrations from 0047 on at boot, before it serves, so their time adds to the
outage of [Upgrade in order](#upgrade-in-order). The rest change the catalog, add empty tables or
columns with constant defaults, or touch a few small tables; the ones below read or write rows in
proportion to the stored data. Each waits at most 5 s for a lock, and 0060, 0061 and 0062 commit
after each step, so a run that fails resumes where it stopped.

- **0047**, the rename ([ADR-0091](../adr/ADR-0091-workareas-become-workspaces-and-the-dreamer-role-becomes-reviewer-on-every-surface-in-one-cut-and-the-journals-former-names-are-read-through-one-map.md)), updates the stored roles, holders and statuses tenant by tenant, every promoted version that carries an approver among them, in one transaction.
- **0049** runs `VALIDATE CONSTRAINT` twice on `memories`, a full scan of every version, under a lock that lets reads and writes run.

| Migration | What it does to each tenant | What waits, and for how long |
|---|---|---|
| 0060 | Builds the postings index that carries a document passage's ordinal on the tenant's partition, then refills the postings and counts of a tenant that holds a document | Reads never wait. Every claim write of that tenant waits for the whole build of its partition: a write, a verdict, a promotion and an erasure alike, because a write's postings are written in the same transaction as the version. The review of PR #475 measured about 5 s per 1.8M postings. Other tenants' writes do not wait. |
| 0061 | Records the author's person on every version written by a key that acts for a person | Reads never wait; writes wait only for the rows the update touches. Not measured. |
| 0062 | Builds the catalog index on the tenant's partition, then, for a tenant that holds a skill, a guardrail or a vocabulary kind, rewrites every posting and count of that tenant, not only the new kinds' | Measured at about 4.5 s for a tenant of 20,000 versions, about 225 s per million versions, during which that tenant's writes wait on the rows the refill rewrites. A tenant with none of those kinds is read by one probe and left as it is. |
| 0065 | Recomputes each account's `text_bytes` from its stored versions, so the proposals a person's review key wrote before the upgrade are charged to that person and the drift report finds none | One transaction for every tenant. It reads every version of each tenant twice, as 0045's fill read them once, which took 550 to 634 ms over 100,000 stored versions; 0065 itself is not measured. No version is rewritten, only one meter row per account. |

On one server nothing else writes while the migrations run, so these waits lengthen the outage
rather than stall requests. The work of 0060 and 0062 grows with each tenant's postings and
versions: rehearse on a copy ([step 3](#upgrade-in-order)) and time both on the data before the
window is announced. Before the window, also read [the rename](#workspaces-reviewer-protected-frozen-used-by-clients-upgrade-with-the-server),
and set `storage.url` before uploads or imports are used:
see [set `storage.url` before using uploads](#set-storageurl-before-using-uploads).

### Set `storage.url` before using uploads

v0.8.3 adds upload sessions, which keep their encrypted parts in the directory `storage.url` names
([ADR-0004](../adr/ADR-0004-bodies-and-attachments.md) d3). The default, `oml-objects`, is relative to
the server's working directory, which a systemd unit or a container often cannot write. The server
starts without it: it logs `upload_store_unavailable` once with the reason, serves every other route,
and refuses each upload and import with `upload.storage_failed` (503) until the directory can be
created. Before uploads or imports are used, set `storage.url` (`OML_STORAGE__URL`) to an absolute
path the server's user can write, for example `/var/lib/oml/objects` under a unit whose
`StateDirectory=oml`. `oml doctor` warns `upload_store_unavailable` while the directory cannot be
opened, and the next sweep, within five minutes, or the next upload opens it once it can. The release image
sets `OML_STORAGE__URL=/var/lib/oml/objects`, and an environment variable wins over the TOML file, so a
`[storage] url` in a configuration file is ignored under the image unless the variable is set too. The
Compose file mounts a writable volume at that directory, and the Helm chart sets
`/var/lib/oml/objects/store`, a directory the server creates below its volume, because the volume's own
root belongs to root and the server never changes the mode of a directory it does not own.

### Rescan held versions under `oml-scan/1.3`

v0.8.3 moves the scanner's rule set from `oml-scan/1.2` to `oml-scan/1.3`, which vetoes an age identity
([ADR-0065](../adr/ADR-0065-the-scan-is-a-versioned-compiled-in-rule-set-that-vetoes-leaked-keys-and-holds-what-a-reviewer-should-judge.md) d1, d2),
so the release notes carry the marker `<!-- oml-deployer: post-step admin-rescan-record-held -->`,
which an installer may read. After the server is up, run
`oml admin rescan --record-held` under an admin key. Until it has run, `oml doctor` warns
`scan_held_unrescanned` and `scan_rescan_due` for the versions scanned under `oml-scan/1.2`; nothing is
demoted or deleted meanwhile.

## Upgrading from v0.3

v0.5.1 removed the eight v0.3 agent tools and the old CLI verbs. A raw MCP client that calls an old tool
name now gets JSON-RPC -32602 `Unknown tool`. An old CLI verb is a usage error with exit code `2`, and
nothing is sent.

| Removed | Use instead |
|---|---|
| MCP `oml_remember`, `oml_learn` | `oml_write`. Set `derives_from` to record what a memory derives from. |
| MCP `oml_supersede` | `oml_write` with `replaces` |
| MCP `oml_recall` | `oml_read` with `query`. `include_unreviewed` replaces `include_own_held`, and `workarea` replaces `scope`. |
| MCP `oml_get` | `oml_read` with `artifact_id` |
| MCP `oml_my_work` | `oml_read` with `own: true` |
| MCP `oml_workarea_info` | `oml_workarea` |
| MCP `oml_events_tail` | `oml_read` with `own: true` and `state` for an agent's own writes. `GET /v2/events` for an audit. |
| `oml submit --claim <text>` | `oml write <text>` |
| `oml recall --query` | `oml read --query` |
| `oml supersede --target <id> --claim <text>` | `oml write <text> --replaces <id>` |
| `oml review verdict --memory <id> --approve\|--reject` | `oml review approve` or `oml review reject` |
| `--server`, `--key`, `OML_CLI_SERVER`, `OML_CLI_KEY` | `--url`, `--api-key`, `OML_URL`, `OML_API_KEY` |

A `permissions.allow` rule that names an old tool allows nothing. Allow `mcp__plugin_oml_oml__oml_read` and
`mcp__plugin_oml_oml__oml_workarea`, or `mcp__plugin_oml_oml` to allow all three tools, the write included.

The CLI reads `url` and `api_key` from its credentials file. Run `oml login <url>` once to rewrite a v0.3
file, which used `server` and `key`. The [changelog](../changelog.md) lists every break.

## Upgrading from v0.5.1 or earlier

Install v0.5.4 or later over a database that a v0.5.1 or earlier server ran. v0.5.3 refuses to start on
a database whose `universe` root stores the status `development`, with `check constraint
"workareas_universe_committed" ... is violated`. The failed start changes nothing, and a v0.5.1 server serves the
database again.

From v0.5.4, the server aligns each workarea's stored status with the status v0.5.1 served, before migration
`0017` runs. Nothing is journalled, because reads always served that status. No extra step is needed. Back up
and start v0.5.4 or later.

## Splitting an install from before v0.3.1

A build before v0.3.1 migrated and served under one PostgreSQL role that owned every table. v0.3.1 and later
refuse that role on both URLs. The split happens once, in one outage. A superuser runs every statement, connected to
the install's database. The old build stays stopped from step 2 to the end, because it cannot run once ownership moves.

1. **Back up as a superuser.** `pg_dump` fails when its role cannot bypass row security.
2. **Stop the old build.**
3. **Create the roles.** Each has `LOGIN` and none of `SUPERUSER`, `CREATEDB`, `CREATEROLE`, `REPLICATION` or
   `BYPASSRLS`. The serving role is a member of no role. The server refuses a privileged serving role at boot,
   with `serving_role_privileged`.

   ```sql
   CREATE ROLE <owner> LOGIN PASSWORD '...';
   -- the kept role, when it holds a refused attribute:
   ALTER ROLE <role> NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
   ```

4. **Move ownership to the owner.** A kept role that is not a superuser keeps its URL and becomes the serving
   role. Check which databases it owns first, because `REASSIGN OWNED` moves every database the role owns:

   ```sql
   SELECT datname FROM pg_database WHERE datdba = '<role>'::regrole;
   REASSIGN OWNED BY <role> TO <owner>;
   GRANT CONNECT ON DATABASE <database> TO <role>;
   REVOKE CREATE ON DATABASE <database> FROM <role>;
   ```

   `REASSIGN OWNED` refuses a superuser. Then run `ALTER ... OWNER TO <owner>` on the database and on each
   table, function and type in `public`, including `ALTER DOMAIN oml_name OWNER TO <owner>`. Skip the members of
   an extension. The `ltree` extension stays the superuser's.
5. **Set both URLs.** `OML_POSTGRES__OWNER_URL` logs in as the owner. `OML_POSTGRES__URL` logs in as the
   serving role. Both name the same database.
6. **Start the new server.** It migrates under the owner URL and then serves. The split worked when the
   log carries `role_split_booted` with `owner_role` and `serving_role`, and `/readyz` answers 200.

Until the new server starts, the move can be reversed with `REASSIGN OWNED BY <owner> TO <role>` and restart
the old build. After it starts, the way back is the backup.
