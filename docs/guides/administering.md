---
status: Stable
verified: 2026-12-08
answers: "how an administrator runs an OML server with the oml CLI: the first hour (claim the server, create a workspace, issue an agent key and a reviewer key), where admin credentials live, workspaces, crews, keys by role, denials, ending a connection, reading the journal, disabling a person and passing their keys to a successor, and the rules no admin key bypasses"
---

# Administer an OML server

Administration is the `oml` CLI: each verb is one [HTTP API](../api/http-api.md) request, journaled, and each refusal names its rule. The [CLI reference](../cli/reference.md) holds the contracts; this page gives the order.

## The first hour

An unclaimed server that only the administrator can reach and the `oml` CLI ([install](../start/install.md)) are required.

1. **Read the enrollment token**, `enr_` plus 48 hex digits, which the server prints at every start while no tenant exists; a restart voids the old one. On Kubernetes, read the pod log ([Kubernetes](kubernetes.md)).
2. **Claim the server** before any proxy exposes it; the first to present the token gets the first admin key ([deploy](../operations/deployment.md#claim-the-first-admin-key)).

   ```sh
   printf '%s\n' "$TOKEN" | oml --url https://oml.example.com bootstrap claim ops-admin \
       --token-stdin --tenant-name acme --principal platform/admin \
       --person dana --email dana@example.com
   ```

   `--person` and `--email` are required: every admin key belongs to a person (ADR-0097 d21). The claim makes the administrator's own user root, links the admin key to it, and records the address as their admin sign-in for the console. A claim without them is refused and leaves no tenant. An address an admin adds for that person later waits until the person accepts it.

3. **Check it** with `oml doctor`, which exits `1` on any failure.
4. **Create a crew and a workspace for it.**

   ```sh
   oml crews create metals-crew --charter-uri https://wiki.example.com/metals
   oml workspaces create universe metals --crew metals-crew
   ```

5. **Issue the agent's key into a file:**

   ```sh
   mkdir -p -m 700 ~/.config/oml/keys
   oml keys issue-agent claude-laptop --principal crew/agent-7 --workspace metals \
       --crew metals-crew --out ~/.config/oml/keys/claude-laptop
   ```

   Run the last line it prints, `oml setup claude-code --url ... --key-file ...`, where Claude Code runs ([Claude Code](claude-code.md)); then delete the file.
6. **Issue a reviewer key (role `reviewer`)** under a different principal:

   ```sh
   oml keys issue maya --role reviewer --used-by person --principal crew/maya \
       --default-workspace metals --grant metals:reviewer --grant metals:reader
   ```

Its writes wait as `held` until `maya` approves them with `oml review next` and `oml review approve` ([reviewing](reviewing.md)). Check the result with `oml workspaces tree` and `oml keys show claude-laptop`.

## Where the admin credentials live

The claim stores `url` and `api_key` in `~/.config/oml/credentials` (0600). `OML_CLI_CREDENTIALS` names another file.

The CLI takes its pair from the first source that sets either value: `--url` and `--api-key`, then `OML_URL` and `OML_API_KEY`, then the file. An exported agent pair therefore wins over the stored admin pair, so run admin verbs with both unset. `oml login <url>` replaces the stored pair once `GET /v2/whoami` accepts the key.

Never put an admin key into an agent; issue a contributor key for the agent's use.

## Workspaces and names

A tenant's workspaces form one tree under `universe`; a grant covers its subtree.

Verbs: `oml workspaces create <parent> <name> [--crew <crew>]`, `tree`, `show`, `crew set`.

A new workspace starts in `development` and climbs to `protected` and `frozen` with `oml workspaces status`; one key proposes each step and another ratifies it. An admin key reads every workspace's structure, never a memory, except through the journaled [admin read](../api/http-api.md) routes.

An admin person marks a `protected` or `frozen` workspace public with `oml workspaces public set <workspace> --reason <text>`. Every reader, contributor and reviewer key of the tenant, a person's own keys included, then reads its approved items without a grant and recalls them in every default recall, each hit marked `via: "public"`. The mark covers that workspace alone, never its children, and a `development` workspace or anything in a person's own root is refused. Setting it waits on a second admin person, who confirms it with `oml admin confirm <act>`, unless the tenant has only ever had one admin person; `oml workspaces public clear <workspace>` takes effect at once. A global deny still cuts one key off it. `oml doctor` lists each public workspace with the rows it adds to every recall ([ADR-0098](../adr/ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md)).

Workspaces, crews, keys and tenants carry a **name**: unique in the tenant, never changed or released ([names](../concepts.md)). Every verb accepts a name where it accepts an id.

## Crews

A crew is a record (name, charter URI, external manager) OML stores and does not operate. A workspace names at most one; a key's is fixed at issuance. Verbs: `oml crews create | update | list | show`. `oml tenants create` refuses: a deployment hosts one tenant.

## Issue keys by role

A key's role fixes its grants: `contributor` takes `reader` and `submitter`, at least one of each, `submitter` takes `submitter`, `reviewer` takes `reader` and `reviewer`, `reader` takes `reader`, `admin` takes none ([roles and keys](../architecture/roles-and-keys.md)). The server shows each key value once.

**An agent.** `oml keys issue-agent` issues a contributor key with a submitter and a reader grant on the workspace, or with `--role submitter` a submitter key with the submitter grant alone, and the workspace as default. Give each agent its own principal. With `--out` the CLI creates the file owner-only first, refuses a path that exists, and prints lines that read the file, none carrying the value; without it, the verb prints `export` lines. The `oml-admin` plugin runs this from Claude Code with `--out`.

**A claude.ai or phone connection.** Add `--connect-code`: the key gets no value; the verb prints the connector URL and a single-use code. It needs `oauth.issuer`, else `oauth.connect_refused`. `oml keys connect-code <key>` mints a fresh code, voiding earlier ones; `--ttl 14d` makes it live up to 30 days, for a key confined to one workspace other than the universe ([claude.ai and mobile](claude-ai-and-mobile.md)).

**A reviewer.** `oml keys issue --role reviewer --grant <workspace>:reviewer` with a principal no contributor there uses, plus `--grant <workspace>:reader`, or the reviewer sees a held memory without its sources ([reviewing](reviewing.md)).

**A key for someone outside the team**, such as a reviewer of a demo workspace. Add `--expires <instant>` and `--requests-per-minute <n>` to either issuing verb: from that instant the key, and the connection of a connector key, authenticates nothing, and the request past the rate answers `429` until the next minute. The instant is RFC 3339 with its offset, such as `2026-12-01T17:00:00Z`. Both are for reader, contributor, submitter and reviewer keys: an admin key issued with either is refused, so no admin key is temporary.

**Another admin.** `--role admin --used-by person`, no `--grant`; a reviewer grant is refused as `access.role_exclusive`. **A reader or service:** `--role reader --used-by service --grant <workspace>:reader`.

## Deny, cut off, replace, disconnect

Grants cannot change after issue, and there is no list verb for keys: issue a new key under a new name. `oml keys revoke <key> --reason <why>` ends a key at once, with its OAuth tokens and connect codes, and nothing cascades to the keys it issued ([roles and keys](../architecture/roles-and-keys.md#issuing-keys)). A live key can also take a permanent **denial**, which wins over every grant on that subtree from the key's next request:

```sh
oml deny set <key> <workspace> [--reason <text>]
```

It is journaled as `key.denied`; on an admin key it is refused.

- **Cut off or end every connection:** `oml deny set <key> universe`.
- **Rotate:** `oml keys rotate <key> [--grace <dur>] [--out <file>]` gives the key a new value and keeps its name, grants, denials and limits; with a grace of up to 24 hours the previous value keeps working until then. An admin key rotates itself and a tenant key that names no person at once; another admin person's key or a person's key takes `--reason` and waits on a second admin person, who confirms it with `oml admin confirm <act>`, and the new value works only from then (ADR-0097 d14; since v0.9.1). Inside its grace the previous value still runs memory reads and writes, verdicts, edge proposals and ratifications, settling a fix, withdraw, uploads, imports into an existing workspace and export; it is refused every admin act and every act that creates a credential or changes structure or authority (`access.verb_ceiling`, `details.reason: previous_value`).
- **Read one key:** `oml keys show <key>` shows grants, denials, crew, epoch, expiry, rate and connections, never the value.
- **Move or clear a key's expiry or rate:** `oml keys limit <key> --expires <instant>` or `--no-expiry`, `--requests-per-minute <n>` or `--no-rate-limit`, with an admin key other than the key itself. An admin key takes neither limit, so naming one is refused. An expired key whose date is moved later works again.
- **End one connection:** `oml keys disconnect <key> <connection-id> [--reason <text>]`.

An admin key takes no denial and no expiry; another admin key revokes it with `oml keys revoke`, and that revocation is final. Keep the admin credentials file on one machine. Deny a key whose value is lost and replace it.

A denial on a person's `<user>-web` session key also stops their console issuing a key, minting a connect code and cutting a key off, each refused as `access.verb_ceiling` with `details.reason: session_key_denied`. It ends no session and denies none of the person's agent keys: the person still signs in, sees their keys, signs out, downloads their export and files a deletion request, and their agents keep working. The export holds every memory in the person's root, a workspace the denial names included. The Keys and Start pages draw none of the three forms for that person and say in one sentence that their web session is restricted and that an administrator can do the three for them. To stop the person and their agents together, disable them on the admin page's Quotas view.

There is no way back from that denial. Any denial on `<user>-web` has this effect, on `universe`, inside the person's root or on a workspace outside it where the key holds nothing; no verb lifts a denial; and removing the person's address and adding it back changes nothing, since their next sign-in opens on the same `<user>-web`. From then on an administrator issues the person's keys (`oml keys issue-agent <name> --principal <principal> --user <user>`), mints their connect codes (`oml keys connect-code <key>`) and cuts their keys off (`oml deny set <key> universe`). So deny `<user>-web` only when the person's console is to stop issuing, connecting and cutting off keys for good. To keep one of their agents out of one workspace, deny that agent's key there: `oml deny set <key> <workspace>`. A workspace outside the person's root, `universe` aside, needs no denial on `<user>-web` or on their agents' keys: a key naming their user holds no grant there.

## Disable a person and pass their keys

Disabling a person (the Users view's **Disable**, or `oml web disable <user> --reason <why>`) ends their sign-in and
sessions and cuts off their bearer keys by name. The same act passes the keys they held to a successor, so no key is left
with no one to manage it:

- Their **linked** tenant keys pass to the successor and pause. A paused key authenticates nothing until the successor
  rotates it, so the departed person's copy of the value never acts as the successor.
- The agent and service keys they **issued** keep their value and keep working, with the successor as their issuer
  person. The departed person may still hold those values, so the successor revokes any key that should end.

The successor is the acting admin person unless the form's **Successor for linked keys** or `--successor <person>` names
another. A successor that is the acting admin person takes effect at once. Any other person is a widening: a second admin
person confirms (`oml admin confirm <act>`), and the successor accepts from their own console session, in To do's
**Accept management** item, which a bearer key or an OAuth connection cannot do. A reason is required whenever a key is covered.

A person disabled before v0.9.2, or one whose earlier act was declined or expired, shows **Pass linked keys** on their row, or
`oml keys relink --from <user> --reason <why>`; `oml doctor` names them under `keys.disabled_person_unmanaged`.

**Enable.** **Enable** on a disabled person's row, or `oml web enable <user> --reason <why>`, signs the person in again. It is
a widening act: it waits on a second admin person, except in a tenant that has only had one admin person, where it takes effect at
once and is marked. An admin person, a person whose deletion request closed their account and a person already awaiting an enable are
refused by name. A re-link in force stays with the successor; **Pass the keys back** (`--relink-back`) begins a second re-link
to the person, which they accept from their own console session. The CLI always asks for a reason, where the API asks only
outside a single-admin tenant.

## Read the journal

`oml events [--after-seq <seq>] [--workspace <workspace>] [--limit <n>]` prints one digest-only page of `GET /v2/events` within a reader key's access. `oml audit verify-chain` is refused while the server serves no chain export.

## The admin page

At the overview, `/web/admin/people`, an administrator's session acts through its own keys. **Memories** lists the
memories of the organisation in three views, newest first, 50 a page, filtered by workspace,
origin, author key or text: **Approved**, the default, with the state filter (approved or
superseded); **Held**, under a "Held per workspace" table of the tenant's queue, oldest first,
each workspace a link that filters the rows, its tab carrying the held count ("Held 21"); and
**Rejected**. Each page read is one `memory.admin_read` in the journal, the Atlas view's
included. The admin key never judges: a held row links "Judge as `<user>-review`" to the
Personal side, where the person's own reviewer key gives the verdict if it may, and no admin page
draws a verdict form, Next or a pick box. Bulk review is the command line's, `oml review
list` and `oml review approve|reject --ids` under the person's reviewer key; the old admin Review
address answers a redirect to Memories, Held. Each view filters by kind too. The admin bar carries
a **To do · N** badge linking to the admin To do page, which lists nothing yet: its groups come with
admin fixes
([ADR-0083](../adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md) d5, d7). **Atlas** shows the workspaces as a map sized by their rows, with a table twin.
Each row of **Workspaces** opens the workspace's admin page, `/web/admin/workspace`, which lists
its skills, guardrails and documents by kind with their counts, states and lineage, read-only: an
admin key writes no claim, so it offers no New, Edit or Retire ([ADR-0082](../adr/ADR-0082-a-person-builds-and-edits-a-workspaces-skills-guardrails-and-documents-in-the-console-each-edit-a-held-version-under-the-persons-own-keys.md) d1).
**Workspaces** shows the tree with one dropdown a workspace: status changes as the admin key,
ratified only by a key other than the proposer's; in progress and commit as the reviewer key.
Apply asks for confirmation first ([ADR-0045](../adr/ADR-0045-people-sign-in-to-a-user-page-and-an-admin-page-on-the-servers-own-origin.md) d22–d30).

## Rules no admin key bypasses

An admin key gives no verdict: its verdict is refused, and a verdict from any key in a memory's lineage is refused as `review.author_in_lineage` ([roles and keys](../architecture/roles-and-keys.md#review-independence)). A person who administers and reviews holds two keys.

No verb promotes or deletes a memory, and only an admin fix demotes or erases one. There is no `oml promote` and no `oml delete`: only a different reviewer's verdict approves, a memory otherwise leaves recall only by an approved retirement, and rejected and retired memories keep their bytes. Demotion and erasure are acts of an admin fix, `POST /v2/admin/fixes` with `act: demote` or `erase`, marked and confirmed or reverted by a person afterwards; `act: import_rollback` (`oml admin fix import-rollback <import> --reason`) rolls one import back as one fix, demoting what it promoted, retiring the keys it created, marking what is still held and naming each member it left; an erase demotes at once and shreds only once a second admin person confirms it ([admin limits](../architecture/roles-and-keys.md#admin-limits)). Names are permanent, and the server reads the tenant off the key.

An admin key does read memory text. The [admin read](../architecture/roles-and-keys.md#the-admin-read) serves every memory of the tenant with its text and attribution, held ones included, and journals each read as `memory.admin_read`. Every read names an open investigation, which carries the reason once for all reads made under it: `oml admin investigate --reason "<why>"` prints its id for `oml admin read --investigation <id>`, `oml admin investigate` lists the key's open ones, and `oml admin investigate --close <id>` ends one. The console asks for the reason the first time an admin page shows text, and its admin pages carry a **Close investigation** control.

`--guardrail-scope workspace|ancestors` sets a key's guardrail scope at issuance ([guardrails](../use/guardrails.md)).

Design record: [ADR-0015](../adr/ADR-0015-cli-administration.md), [ADR-0010](../adr/ADR-0010-roles-and-keys.md), [ADR-0026](../adr/ADR-0026-names-are-keys.md).
