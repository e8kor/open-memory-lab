<!--
id: adr/ADR-0002-postgresql-system-of-record
tier: engineering
status: accepted design
answers: why PostgreSQL is the sole system of record and commit point; why each tenant gets a signed hash chain; what the synchronous journal durability domain covers
-->

# ADR-0002 — PostgreSQL is the system of record: one commit point, per-tenant signed chains, a synchronous journal domain

**Status:** accepted design · 2026-10-29 · [ADR-0023](ADR-0023-install-profiles-and-cluster-mode.md) d13 supersedes d6's every-replica-loads-the-key statement — the signing key is the lead's alone; the attests-the-deployment boundary stands · amended 2026-12-03 by the operator (d7: the fork check reads each event under the key in force at its seq, and the lead journals a key rotation at start; #466), with the build's readings taken autonomously overnight, for operator confirmation (at the end of this record) · amended 2026-12-05 by the operator's choice of four pieces for the rotation: a cross-sign helper, a pre-flight, a checkpointed verify and a banner (d7h to d7k, decided by the operator on 2026-12-06; #604; at the end of this record)

**Release:** partly in v0.1.0; the rest not built ([releases](../changelog.md))

Everything this record decides is design — no code exists. Mechanics (schemas, the outbox
protocol, the chain layout) are owned by [architecture/storage.md](../architecture/storage.md);
this record decides and gives the reasons.

## Context

OML's journal is the record of every act — capture, verdict, ratification, promotion, demotion,
erasure, grant, ban — and the metadata beside it (memories, workspaces, grants, idempotency
records) is what locates, indexes, audits and traces every memory. A write the service has
acknowledged must be a write the journal holds, and a write the journal holds must be a write the
metadata and the outbox agree on. That is a statement about a transaction, and only one store can
own it.

The journal is append-only, signed and hash-chained, the single source of truth, with every
projection a rebuildable view. The authority split follows from that: one PostgreSQL transaction
commits the signed event, the authoritative state and the durable outbox work, with Delta Lake as
an asynchronous projection and never a second authority. This record commits to that split and
answers the questions a multi-tenant, replicated service forces: tenancy (one chain per tenant,
not one per deployment), a stated replication guarantee for the journal's durability domain,
digest-only payloads so erasure and the chain can coexist, and an explicit answer to what the
signature attests when the server is N replicas.

A journal also needs a single writer per chain, and the right unit of exclusion is the
authority's own: where the authority is a database, the database serialises its writers, and no
external guard adds anything. OML's authority is PostgreSQL, so exclusion is the database's — a
transaction-scoped advisory lock per tenant chain head — and identity belongs to the deployment
(one signing key per deployment, loaded by every replica), never to a machine, directory or
volume.

## Decision

- **d1 — One PostgreSQL transaction is the commit point.** A write commits the signed journal
  event, its metadata rows, and a durable outbox row in one transaction, and the write is durable
  iff that transaction commits. Nothing downstream — the lake, the indexes, any cache — is part of
  the durability statement; everything downstream is derived from the outbox or rebuilt from the
  journal.

- **d2 — The journal's durability domain is synchronously quorum-replicated.** The guarantee in d1
  holds only when the Postgres cluster runs `synchronous_commit = on` or `remote_apply`
  (`remote_write` does not survive a standby operating-system crash and does not carry this claim)
  with quorum synchronous standbys; the deployment profiles pin this. The local single-node
  profile cannot provide it, and its documentation says so rather than implying the production
  guarantee: on one node, "durable" means one disk. The cost is quorum round-trip latency on every
  write; that latency is unmeasured and is tracked as its own measurement row (#99) on the
  [open issues](https://github.com/e8kor/open-memory-lab/issues?q=label%3Aroadmap).

- **d3 — The hash chain is per tenant.** One chain-head row per `tenant_id`. Chain assignment —
  per-tenant `seq`, `prev_hash`, ed25519 signature — is serialized by
  `pg_advisory_xact_lock` on the tenant's chain head, held to commit, so commit visibility order
  equals `seq` order per tenant. The outbox insert happens inside that same serialized
  transaction, which is what lets the lake writer (ADR-0003) and the reconciler (ADR-0017) treat
  outbox order as journal order **per tenant**. Across tenants nothing is serialized: the global
  outbox `seq` is assigned at insert and becomes visible only at commit, so the global stream has
  no visibility order of its own — the lake writer's stable-prefix cut (ADR-0003 d4) is what makes
  draining it safe. The cost: one tenant's writes serialize on its chain head; writes
  of different tenants do not contend.

- **d4 — The journal table is append-only by mechanism, not convention.** `REVOKE UPDATE/DELETE`
  on the table plus a guard trigger. Corrections are new events; erasure is a journalled act that
  destroys a key, never a row (the erasure boundary is ADR-0005 of this register).

- **d5 — Journal and outbox payloads never carry body plaintext.** An event references content
  only by digest — the plaintext digest (content identity) and the ciphertext digest of the stored
  per-artifact-DEK encrypted object, both computed at admission, where the body is encrypted — and
  the ed25519 signature covers that digest envelope. So chain verification survives
  crypto-shredding: destroying a DEK invalidates no signature and breaks no link. The journalled
  ciphertext digest is also what gives the key-less reconciler (ADR-0017) a journal-side comparand
  for store bytes. Identity metadata in the chain (writer
  identity, principal) is minimized but present — attribution is what reconciliation and evidence
  exports need — and its erasure or pseudonymization is an open issue on the
  [open issues](https://github.com/e8kor/open-memory-lab/issues?q=label%3Aroadmap), stated there rather than implied here.

- **d6 — The signature attests the deployment, and every replica holds the key.** Every
  `oml-server` replica loads the same deployment signing key (Kubernetes Secret or KMS). What is
  single is chain-head assignment inside Postgres (d3), not a signer process. The honest reading
  is stated as the threat model: compromise of any replica is compromise of the key. A unique
  per-process signer would not change that boundary, because every replica must be trusted to
  write anyway; it would only add key distribution and rotation surface.

- **d7 — Startup runs a fork check.** Before accepting writes, `oml-server` verifies that the
  stored chain head verifies against the last signed head. This detects commits lost to a failover
  under reduced synchronous guarantees (and any history rewrite). Detection is the backstop, not
  the guarantee — d2 is the guarantee; a failed fork check refuses service rather than signing on
  top of a fork.

## Consequences

- Every write pays the price of its guarantee: a quorum round trip (d2) and a per-tenant
  serialization point (d3). Both are stated costs with unmeasured magnitudes; the Postgres scale
  ceiling and partition strategy issue on the [open issues](https://github.com/e8kor/open-memory-lab/issues?q=label%3Aroadmap) carries the
  measurement with an exit criterion.
- Chain verification is keyless and erasure-proof: an auditor (or the reconciler, ADR-0017) can
  verify every link from digest/ciphertext envelopes without a DEK and after any shredding (d5).
- The local single-node profile is honest about itself: same code, reduced durability claim, said
  in its own documentation (d2).
- Everything downstream of the commit point is derived. The lake consumes the outbox
  (ADR-0003); a divergence is found and repaired by folding the journal (ADR-0017); no recovery
  path reads anything but the journal to decide what is true.
- The per-tenant chain makes the per-tenant evidence export self-contained: one tenant's chain
  verifies without any other tenant's bytes.

## Rejected alternatives

| Alternative | Why not |
|---|---|
| **Delta Lake as the system of record** | The commit point must atomically bind the journal event, the metadata, and the outbox row; no transaction spans Postgres and a Delta commit, so a Delta authority is a dual write: either the service blocks its write path on object-store commit latency, or the two stores diverge and a reconciler must decide which one is right — which makes the reconciler the authority. Delta as sole canonical body store or operational authority is rejected for the same reason. Delta's job is ADR-0003's. |
| **One global chain per deployment** | Two independent defects. Hot row: every tenant's write serializes on one chain-head lock, so one noisy tenant throttles all of them. Export privacy: a per-tenant evidence export must carry neighbours' event hashes to be verifiable, leaking the existence and timing of other tenants' events. A per-tenant chain is verifiable within the tenant's own export and contends only with itself. |
| **Event sourcing through a broker (Kafka) instead of an in-transaction outbox** | A broker between the commit point and the lake is a third store with its own durability, ordering and retention to operate and reconcile. The outbox row commits in the same transaction as the event (d1, d3), which is the whole exactly-once story; a broker adds a hop that must itself be made exactly-once. Rejected here and again at the lake boundary (ADR-0003). |
| **Per-replica signing keys** | It looks like it attests more — which process signed — but chain assignment is serialized in Postgres regardless, and every replica can reach the chain head, so the trust boundary does not move. It buys key-management burden (N keys to rotate, revoke, and correlate in verification) and no reduction in what a compromised replica can do. d6 states the boundary honestly instead. |
| **A singleton signer service** | Reintroduces a single process on the hot write path with its own liveness and failover story. The database already serializes chain assignment; a signer singleton adds an availability dependency and removes nothing from the threat model while every server still handles plaintext. |
| **Asynchronous replication with fork detection only** | A failover can lose acknowledged signed commits; the fork check (d7) detects the fork but cannot restore the lost suffix, and a journal whose honesty is "we notice when history is gone" is not a system of record. Detection stays as the backstop under d2's quorum guarantee. |
| **Body plaintext in journal payloads** | Erasure (crypto-shredding) would then require rewriting signed bytes, which breaks the chain — or erasure would be impossible, which breaks the product. Digest-only payloads (d5) are what let R4 ("no silent deletion") and erasure coexist. |

## Amendment of 2026-12-03: a journal key rotation is journalled at start, and every chain check reads the key in force (#466)

The operator decided on 2026-12-03 (the third round of lane B3's report): build rotation first. The
lead journals `system.signing_key_rotated` at start when its key differs from the chain's last key,
cross-signed through a `journal.previous_public_key` setting, and the export, the import and every
chain check verify each event under the key in force at its seq. This amends d7. The readings
below the decision were taken the night of 2026-12-03 to build it, after the operator said, about
22:00, "Do things as autonomously as possible over this night"; each is marked **taken
autonomously overnight, for operator confirmation**.

- **d7a — The key in force (decided by the operator, 2026-12-03).** A chain's rotation events bound
  which key signed which seq: the key a rotation names as new is in force from that event's seq,
  and the key it names as old is in force up to the seq before it. The fork check, `oml audit
  verify-chain`, the import and the domain's verification accept each event only under the key in
  force at its seq; trial verification against a key set (chain-format.md step 3) remains how the
  verifier finds the confirmed key, and a chain with no rotation is one key's throughout. A chain
  that mixes keys with no rotation between them no longer verifies.
- **d7b — Where the rotation is journalled (taken autonomously overnight, for operator
  confirmation).** In every tenant's chain whose head the lead's key did not sign, not only in the
  provider tenant's, as chain-format.md had it: each tenant's chain is verified alone (the events
  tail, the export, the fork check), so each must carry its own bound. The event is the first the
  new key signs in that chain, by `oml-server`, its payload `{old_key_id, old_public_key,
  new_key_id, new_public_key, rotation: "planned", cross_sig, ceremony_ref: null}`. `old_public_key`
  is added to the catalog's fields so a verifier that confirmed only the new key can read the events
  before the rotation (chain-format.md: cross-signatures extend the confirmed key in either
  direction).
  - *Rejected:* the provider chain alone, which leaves a tenant's export and its tail with no bound.
- **d7c — The cross-signature is a second setting (taken autonomously overnight, for operator
  confirmation).** The lead holds only its new key, and a public key vouches for nothing, so the old
  key's signature over `oml-signing-key-rotation:<new_key_id>:<new_public_key_hex>` is supplied
  beside `journal.previous_public_key` (64 hex characters) as `journal.previous_key_cross_sig` (128
  hex characters), made with the old key before it is retired. The lead verifies both before it
  writes anything. An unplanned rotation, with no cross-signature, is not journalled by the start:
  trust in such a key restarts out of band, as chain-format.md says, and the start refuses.
  - *Rejected:* a setting naming the old private key's file, which keeps a retired signing key on
    the host; and journalling a rotation with no cross-signature, which a forger could write.
- **d7d — A changed key without its previous key refuses service (taken autonomously overnight, for
  operator confirmation).** When a chain's head verifies under neither the lead's key nor a
  configured previous key, or its head verifies under the previous key and the cross-signature is
  absent or does not verify, the start journals nothing, the fork check fails with the reason
  `journal_key_changed` and the detail naming which (`no_previous_key`, `previous_key_mismatch` or
  `cross_sig_invalid`), every write is refused `system.unavailable`, and `/readyz` answers 503 with
  `checks.journal_key` set to that detail, which `oml doctor` prints as its `journal.key_changed`
  line. Reads keep flowing, as d7 already has it for a failed fork check.
  - *Rejected:* exiting the process, which leaves `oml doctor` nothing to read.
- **d7e — The lake.** No reader in this build replays the lake's bronze events against the journal
  key; a replay that verifies them reads the key in force by the same rule as d7a.


### Note of 2026-12-04: one writes-open state, and the rotation only on a verified chain

Review round 1 of the v0.9.1 bulk found the lead signing on a chain its own start had refused: the
recovery sweep and two journalled admin reads sealed events after `journal_key_changed`, and the
rotation was sealed after checking only the head. Both readings below were **taken autonomously
overnight, for operator confirmation**.

- **d7f — One writes-open state gates every signer.** The start decides once whether the lead may
  sign: the fork check passed and the journal key needs no rotation it could not journal. Every
  event the lead seals reads that one state, whatever asked for it: a request, a journalled read
  (an admin read with its reason is a write), the start's naming and upgrade sweeps, and every
  background task (the recovery sweep's cancellations, completions and suspensions). With writes
  closed the seal is refused `system.unavailable` `fork_check_failed` before anything is written,
  and the recovery sweep skips its signing acts, logging `recovery_sweep_writes_closed` once, so a
  start refused `journal_key_changed` journals nothing and a later start with the settings can
  still rotate.
  - *Rejected:* gating each background task on its own copy of the check, which a new task can
    forget; and stopping the sweep altogether, which also stops the heartbeat and the purge of old
    authentication rows, neither of which signs.
- **d7g — The rotation is sealed only on a chain that verifies.** Before the start seals
  `system.signing_key_rotated`, the whole stored chain verifies against its stored head under the
  previous key and the rotations already in it (d7a). A chain that does not journals nothing and
  the start refuses `journal_key_changed` with the detail `previous_chain_unverified`, so the new
  key never endorses a forked or tampered head (d7: the lead never signs on top of a fork).
  - *Rejected:* journalling the rotation first and letting the fork check fail after it, which
    leaves the new key's signature on the forged head and an extra event in the state an operator
    restores from.

### Note of 2026-12-05: the rotation is made, checked and explained in four pieces (#604; recommendations decided by the operator on 2026-12-06, review corrections for operator confirmation)

The operator answered N20 and N21 on 2026-12-05 by asking that the rotation be performant and
easy to run, and chose all four pieces: a CLI helper that makes the cross-signature, so the old key
never leaves the operator's host; a pre-flight, `oml doctor --journal-key` plus the deployer's
rehearsal, that checks the chain and the settings before the restart; a checkpointed full-chain
verify that reports progress per tenant; and a console banner while writes are closed, with the
same remedy text in API errors. That choice is **decided by the operator, 2026-12-05**. d7h to d7k
specify the four pieces, written 2026-12-05 and **decided by the operator on 2026-12-06**, who
accepted each recommendation listed under "Decided by the operator on 2026-12-06" at the end of
this note. It was revised on 2026-12-06 after the independent review of #605 (findings
605-2 to 605-5 and 605-12 to 605-14): the operator answered none of those findings, so each
correction in the text is **taken by the design lane, for operator confirmation**, and the
operator's six decisions below are the only part decided.

- **d7h — The cross-sign helper, `oml admin journal-key rotate`.** It runs on the host that holds
  the old keyring, with no server: it reads no setting, no `OML_URL` and no API key, and opens no
  connection.
  - **Inputs.** `--old-keyring <file>`, required: the keyring file whose key signed the chains.
    Exactly one of `--new-keyring <file>` and `--new-public-key <hex>`: a `--new-keyring` path that
    does not exist is created as the lead creates a keyring (32 random bytes as hex, mode 0600,
    created new and never overwritten), and one that exists is read; `--new-public-key` takes the
    new key's 64 hex characters when the new private key lives on another host. `--format
    env|toml|json`, `env` by default.
  - **What it does.** It signs `oml-signing-key-rotation:<new_key_id>:<new_public_key_hex>`, d7c's
    message, with the old key, and verifies that signature under the old public key before it
    prints anything.
  - **Outputs.** On stdout, in `env` form, three lines an `EnvironmentFile` reads as they stand:

    ```
    # journal key rotation: old <old key id> -> new <new key id> <new public key hex>
    OML_JOURNAL__PREVIOUS_PUBLIC_KEY=<64 hex>
    OML_JOURNAL__PREVIOUS_KEY_CROSS_SIG=<128 hex>
    ```

    `toml` prints the same comment and a `[journal]` table with `previous_public_key` and
    `previous_key_cross_sig`; `json` prints `{old_key_id, old_public_key, new_key_id,
    new_public_key, previous_public_key, previous_key_cross_sig}`. On stderr, one line names the
    next step: "Set both settings for the server, run oml doctor --journal-key --rotation <file>
    against the running server, then install the new keyring and restart."
  - **What it never prints.** A private key, old or new, on any stream, in any format or error. An
    error names the file and the fault, never the file's content. The only file it writes is a new
    keyring that did not exist.
  - **What it refuses**, exiting 1 with the reason on stderr and nothing on stdout:
    `keyring_unreadable` (a keyring file missing or unreadable); `keyring_permissions` (a keyring
    file group or others can read, as the lead refuses one, ADR-0023 d4); `keyring_corrupt` (not
    64 hex characters); `new_key_ambiguous` (both or neither of `--new-keyring` and
    `--new-public-key`); `public_key_invalid` (not 64 hex characters, or not an Ed25519 point);
    `same_key` (the new key is the old one). A usage error exits 2.
  - *Rejected:* a server route that signs with the old key, which needs the old private key on the
    server (d7c's rejected alternative); and output that omits the new public key, which leaves
    the pre-flight unable to check that the cross-signature names it.
- **d7i — The pre-flight: `oml doctor --journal-key` and the rehearsal.**
  - **Who may run it (605-5).** The pre-flight verifies, and writes checkpoints for, every tenant's
    chain, so it is a deployment's act, never a tenant's. Its routes, `POST
    /v2/operator/journal-key/verify {rotation?, full}`, `GET
    /v2/operator/journal-key/verify/{run_id}` and `GET /v2/operator/journal-key`, take the
    deployment's operator token alone: at each start the lead writes one deployment token beside
    ADR-0097 answer 13's per-tenant operator tokens, to a 0600 file only root reads, bound to that
    process start and never printed, logged or journalled. `oml doctor --journal-key`, run as root
    on the host, reads it. Every bearer key, the `maintenance` and admin keys of every tenant
    included, and every per-tenant operator token are refused `access.verb_ceiling`, so no tenant
    learns the deployment's tenant count or another tenant's chain state. This amends ADR-0097
    answer 13 (a second token, deployment-wide; its note of 2026-12-06, taken by the design lane,
    for operator confirmation) and leaves d18's list of `maintenance` routes as it is.
  - **What it is.** Not an admin act: it seals nothing on any chain, journals nothing, and runs
    while writes are closed. `POST` answers 202 `{run_id}`, and the run's `GET` answers `{state:
    running | passed | failed, chains: {total, verified}, events_verified, detail}`; tenant ids go
    to the lead's log alone. One run at a time per deployment: a second is refused
    `journal.verify_running` (409, retryable). A `full` run starts at most once an hour per
    process (a placeholder): an earlier one is refused `journal.verify_rate_limited` (429, with
    `Retry-After`). `oml doctor --journal-key` starts a run, polls it once a second, and prints a
    progress line and the result.
  - **Before the restart, against the running server.** `--rotation <file>` reads d7h's output in
    any of its three forms (605-13): `json` directly, `toml` by its `[journal]` table, and `env` by
    its two `OML_JOURNAL__` lines; in `toml` and `env` the new key id and public key are read from
    the comment line. A file it cannot parse, or one with no new public key, is refused by the
    doctor before any call, naming the line. The run sends `rotation {new_public_key,
    previous_public_key, previous_key_cross_sig}`. The running lead holds the old key and checks
    what the restart will: `previous_public_key` is its own key, else `previous_key_mismatch`; the
    cross-signature verifies under it over the new key's message, else `cross_sig_invalid`; the new
    key is not its own, else `same_key`; and every tenant's chain verifies from its checkpoint
    (d7j) to its head under the key in force, else `previous_chain_unverified`. Each tenant it
    verifies gets its checkpoint written, signed by the running key, so the restart verifies only
    what was written after the pre-flight. (*The note of 2026-12-08, J1:* the restart no longer
    trusts those rows, which the old key signed on chains that hold no rotation yet, and verifies
    each chain whole before its rotation.)
  - **After the restart, against the rehearsal.** With no `--rotation`, the run verifies every
    chain under the key in force, and `GET /v2/operator/journal-key` answers `{key_id,
    public_key, writes_open, chains: {current, rotated_at_start, refused}, detail}`. The doctor
    passes when writes are open and no chain is refused. `--full` sends `full: true`, which
    ignores every checkpoint and verifies each chain from seq 1.
  - **The deployer's rehearsal (605-3).** Every rehearsal of ADR-0058 d6 restores the dump into a
    throwaway cluster, boots the new lead on it, runs `oml doctor --journal-key --full` against it,
    and the live restart waits on its pass. When that check finds a break, the deployer runs `oml
    doctor --journal-key --full` against the live server too, so the live lead deletes its rows
    above the break and closes writes (d7j); no restart of the live lead, by the deployer or by
    hand, comes before that run, since a restart would trust the live row above the break. When
    the deploy changes the journal key, the rehearsal
    boots with the new keyring and the two settings the live restart will use, and the pre-flight
    against the running server runs before the dump, so the dump carries fresh checkpoints. The
    deployer lives in the operator's repository; this record names its contract.
  - *Rejected:* a route open to each tenant's `maintenance` or admin key, which exposes the
    deployment's tenant count and lets any tenant load the lead with full runs; a pre-flight in the
    CLI that reads the database itself, since the CLI is an HTTP client holding no database
    credential; and loading the new keyring into the running lead to check it, which puts a second
    signing key in a running process.
- **d7j — The verification checkpoint.** It amends d7: every start's chain check, the fork check,
  d7g's check before a rotation and ADR-0091 d4's former-name read, is one pass per tenant that
  resumes from the tenant's checkpoint, so its time follows the events written since.
  - **What is recorded, and where.** One row per tenant in a new table, `journal_verified
    (tenant_id, seq, head_hash, names_map, signer_key_id, sig, verified_at)`: the chain verified
    from seq 1 to `seq`, ending at `head_hash`, under the key in force at each seq (d7a), with no
    former name unmapped by the map whose digest is `names_map`. `sig` is the lead's Ed25519
    signature, by the key it holds, over `oml-chain-verified/1:<tenant_id>:<seq>:<head_hash
    hex>:<names_map>`, a message no event and no rotation signs. The lead writes the row when a
    tenant's check passes, every 100 000 events during a long check (a placeholder for the build
    to measure), and at each tenant d7i verifies. The write never lowers `seq`, except to replace a
    row the start ignored or a run invalidated. The row is not an event and seals nothing on a
    chain, so d7f's writes-open state does not gate it: it records only a prefix just verified, and
    a start refused after verifying part of a chain keeps that part for the next start.
  - **How it is trusted (605-2, 605-12).** A start uses a row only when all three hold:
    - its `sig` verifies under the lead's key, at any `seq`; or under the configured
      `journal.previous_public_key`, and then only when `seq` is below the seq of the tenant's
      `system.signing_key_rotated` that names that key as old, and the stored event at `seq`
      verifies under that key; a chain that holds no such rotation trusts no row that key signed
      (the note of 2026-12-08, J1, which withdraws "or when the chain holds no such rotation
      yet"). A retired key vouches for nothing it did not sign;
    - its `seq` is at most the stored head's;
    - the stored event at `seq` hashes to `head_hash`, recomputed from its bytes.

    The start then verifies from `seq + 1` to the head, and after the tenant passes rewrites the
    row under the lead's key. A row trusted by those three checks whose `names_map` is not the
    running map's still spares the prefix its signature and hash checks, and the prefix is read for
    former names only. Any other row is ignored: the tenant is verified from seq 1, and the log
    names the reason (`journal_checkpoint_ignored`, `signature_unknown`, `retired_key`,
    `beyond_head` or `hash_mismatch`). An ignored row refuses nothing by itself; it costs a full
    check.
  - **A detected break invalidates the rows above it, and closes writes (605-4).** A start, a
    pre-flight or a `--full` run that finds tenant T's chain failing at seq `s` deletes T's row
    when its `seq` is `s` or above, in the same transaction as the finding, and writes a row only
    below `s`. On the running server the run closes writes through d7f's one state, with cause
    `fork_check_failed` and the detail `chain_unverified`, so the lead never signs on top of a chain
    it knows fails (d7); the doctor's `journal.chain_unverified` is `critical`, and writes reopen
    only at a start whose check passes.
  - **What it does not catch.** An in-place change to an event below the checkpoint, by a role
    that passes `journal_guard` (the owner role), is no longer read by the start. The `--full` run
    on every rehearsal (d7i) and `oml audit verify-chain` over an export find it, and finding it
    invalidates the row as above.
  - **Resume and progress.** A start stopped during a check resumes from the last row written, in
    that tenant and every other. The start log has `journal_verify_progress {tenant, from_seq,
    verified_seq, head_seq}` every 10 seconds of a tenant's check (a placeholder),
    `journal_verify_tenant {tenant, from_seq, head_seq, events, ms, checkpoint: used | none |
    ignored}` per tenant, and `journal_verify_done {tenants, events, ms}`.
  - **What failure looks like.** A chain that fails from its checkpoint fails as d7, d7d and d7g
    say. A row that cannot be written logs `journal_checkpoint_write_failed` and changes nothing
    else; the next start verifies more.
  - **Twin and restore.** The table is excluded from the twin (ADR-0090 d4): a rebuilt database has
    no checkpoint, and its first start verifies every chain in full. A dump carries its rows, and
    they still verify against the restored events.
  - *Rejected:* unsigned resume points, which let anyone who writes the database skip a tampered
    prefix; a checkpoint journalled as an event, which grows every chain at every start and needs
    writes open, which a refused start does not have; and checkpoints at a rotation's start only,
    which leaves every other start reading every chain in full.
- **d7k — The banner and the remedy text.** While writes are closed:
  - every answer the lead serves, authenticated or not, carries the header `OML-Writes-Closed:
    <cause>; detail=<detail>`, following the `OML-` casing of `OML-Acting-Key`, with `; detail=…`
    left out when the detail is null (605-14). The state is public on `/readyz` already. The
    console reads the header off the reads it makes already, so no page spends a call on it;
  - each refused write's `system.unavailable` keeps `details.reason: fork_check_failed` and adds
    `details.cause` (`fork_check_failed` or `journal_key_changed`), `details.detail` (d7d's, d7g's
    or d7j's detail, or null) and `details.remedy`, the sentence below; an MCP tool error carries
    the same `details`;
  - every console page that reads the API, personal and administration, shows a banner above the
    header bars, rendered by the server with no script, `role="status"`, in the existing warning
    notice style: the heading "Writes are paused on this server", the sentence below, and the
    detail code. The sign-in and sign-out pages read nothing from the API and show no banner; a
    refused sign-in or form post shows the sentence from the error;
  - `oml doctor` prints the same sentence under `fork_check` and `journal.key_changed`.

  | Cause and detail | The sentence |
  |---|---|
  | `fork_check_failed` | Writes are paused: the stored journal does not match its last signed head. Reading continues. The operator follows the runbook "Fork check failing" before any restart. |
  | `fork_check_failed`, `chain_unverified` | Writes are paused: a check of the journal found an event that does not verify. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it. |
  | `journal_key_changed`, `no_previous_key` | Writes are paused: the journal signing key changed and the previous key is not set. Reading continues. The operator runs `oml admin journal-key rotate` with the old keyring, sets the two settings it prints, and restarts the server. |
  | `journal_key_changed`, `previous_key_mismatch` | Writes are paused: the previous journal key that is set did not sign this journal. Reading continues. The operator sets `journal.previous_public_key` to the key that signed it, or restores that keyring, and restarts the server. |
  | `journal_key_changed`, `cross_sig_invalid` | Writes are paused: the previous journal key's cross-signature is missing or does not name the current key. Reading continues. The operator runs `oml admin journal-key rotate` again for the current keyring, sets both settings it prints, and restarts the server. |
  | `journal_key_changed`, `previous_chain_unverified` | Writes are paused: the journal does not verify under the previous key, so the new key does not sign on it. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it. |

  - *Rejected:* a banner read from `/readyz` on each page, which adds a call to every render; and
    replacing `details.reason`, which changes a field clients read today for no gain.

**Doctor lines.** `journal.key_changed` (as today, with d7k's sentence); `journal.verify` (the
last run's result and counts, from d7i); `journal.chain_unverified` (`critical`: a run found a
failing event and closed writes, d7j); `journal.checkpoint_ignored` (warning: rows ignored at the
last start, by reason); `journal.checkpoint_behind` (information: the most events any tenant's
chain holds past its checkpoint); `journal.checkpoint_write_failed` (warning). The journal lines
that read the operator routes print only when the doctor runs as root on the host.

**Bottleneck register.** A start's chain check costs the events written since each tenant's
checkpoint, and the whole chain for a tenant with none, after a rebuild, or when a row is ignored or
invalidated. The checkpoint costs one row write per tenant per start, and one per 100 000 events
during a long check. A changed former-name map reads every prefix once, for names only. d7i's run
reads what a start reads, on the running server, while it serves; a `full` run is held to one an
hour.

**Tests by sentence.** Each red first:
`the_rotate_helper_prints_both_settings_and_never_a_private_key`,
`the_rotate_helpers_cross_signature_is_the_one_the_lead_verifies`,
`the_rotate_helper_refuses_a_keyring_others_can_read`,
`the_rotate_helper_refuses_the_old_key_as_the_new_one`,
`the_rotate_helper_never_overwrites_an_existing_new_keyring`,
`the_doctor_reads_each_of_the_helpers_three_forms_with_the_env_forms_new_key_from_its_comment`,
`the_preflight_refuses_every_tenants_bearer_keys_and_per_tenant_operator_tokens`,
`a_second_full_run_within_the_hour_is_refused_rate_limited`,
`the_preflight_runs_while_writes_are_closed_and_journals_nothing`,
`the_preflight_refuses_a_previous_key_that_is_not_the_running_key`,
`the_preflight_names_previous_chain_unverified_on_a_tampered_chain_and_journals_nothing`,
`the_preflight_writes_each_verified_tenants_checkpoint`,
`a_start_verifies_only_the_events_after_a_trusted_checkpoint`,
`a_checkpoint_signed_by_an_unknown_key_is_ignored_and_the_chain_is_verified_in_full`,
`a_checkpoint_signed_by_the_previous_key_past_its_rotation_is_ignored`,
`a_checkpoint_whose_event_hash_differs_is_ignored`,
`a_checkpoint_with_another_names_map_is_still_checked_for_signature_and_hash`,
`a_run_that_finds_a_failing_event_deletes_the_checkpoint_above_it`,
`a_run_on_the_running_server_that_finds_a_failing_event_closes_writes`,
`a_rehearsal_break_runs_the_full_check_against_the_live_server_before_any_restart`,
`a_start_stopped_mid_check_resumes_from_its_last_checkpoint`,
`a_changed_former_name_map_reads_the_prefix_for_names_without_verifying_signatures`,
`a_full_verify_ignores_every_checkpoint`,
`every_answer_carries_the_writes_closed_header_while_writes_are_closed`,
`the_writes_closed_header_leaves_out_a_null_detail`,
`a_refused_write_carries_the_remedy_for_its_detail`,
`every_console_page_that_reads_the_api_shows_the_writes_paused_banner_with_the_remedy`.

#### Decided by the operator on 2026-12-06

The operator accepted each recommendation of 2026-12-05; d7h to d7k take each one. Nothing else in
this note is decided: the review corrections below are not.

1. **The checkpoint serves every start (d7j),** not only a rotation's, which amends d7's full check
   at each start; `--full` runs on each rehearsal. The cost stands: an owner-role edit below a
   checkpoint goes unseen until the next full check.
2. **The helper keeps the name `oml admin journal-key rotate`,** though it needs no admin key and
   contacts no server.
3. **The helper creates the new keyring when it does not exist (d7h);** `--new-public-key` covers
   a key made elsewhere.
4. **The pre-flight writes checkpoints on the running server, signed by the old key (d7i),** so
   the restart verifies only what was written since.
5. **A full check runs on each rehearsal (`--full` on the copy) and on demand,** with no scheduled
   full check on the running server; a `full` run on demand is held to one an hour.
6. **The banner shows to every person, not only to admins (d7k).**

#### Review corrections of 2026-12-06, taken by the design lane, for operator confirmation

These come from the review of #605 and the operator has not answered them. Each is in the text of
d7i to d7k above, and each changes what a doctor run can do:

- **605-2, 605-12 (d7j).** How a checkpoint is trusted: its signature, its rotation bound and its
  event's hash.
- **605-3 (d7i).** Every rehearsal runs `oml doctor --journal-key --full`; on a break, the deployer
  runs it against the live server before any restart.
- **605-4 (d7j).** A check that finds a break deletes the rows above it and, on the running server,
  closes writes with `chain_unverified`.
- **605-5 (d7i).** The pre-flight takes a deployment token, not a tenant's operator token (ADR-0097,
  note of 2026-12-06).
- **605-13, 605-14 (d7h, d7k).** The helper's three output forms and the banner's omitted null detail.

#### Note of 2026-12-06: the build's readings of d7i and d7j (taken by the build lane, for operator confirmation)

The checkpoint, the pre-flight's server half and the deployment token were built from d7i, d7j and
ADR-0097's note of 2026-12-06 (#604). Where those were silent the build took the readings below,
each **taken by the build lane, for operator confirmation**.

- **B1 — `names_map` is a digest of the map's rules.** The former-name map is code, so its digest
  is SHA-256 over a text naming the rules it reads (`oml-former-names: ADR-0091 d4 rules 1-6;
  ADR-0093 d4 rule 7`) and each former event type with its successor; a change to the map's rules
  changes that text. *Alternative:* the build's version, which would read every prefix for names
  at every upgrade.
- **B2 — A row claims no unmapped name.** A tenant whose chain holds a former name the map does
  not cover gets its row with `names_map` `unmapped:<digest>`, never the running digest, so the
  next start reads its prefix for names again and the start's former-names check keeps failing
  until the map covers it.
- **B3 — The key in force is read from the chain's rotations alone.** 0099 adds a partial index,
  `journal_rotations`, on each chain's `system.signing_key_rotated` events, so a check that
  resumes reads the key in force at each seq without reading the prefix. Building it reads
  `journal` once under a SHARE lock at the migration. *Alternative:* reading every prefix for its
  rotations, which d7j's cost rules out.
- **B4 — The checkpoint's event is verified again.** A check that resumes verifies the event at
  the row's `seq` under the key in force there as well as every event after it, so a chain that
  mixes keys at the checkpoint with no rotation between still fails (d7a).
- **B5 — A start refused `journal_key_changed` touches no checkpoint.** It reads every chain whole,
  as before d7j, and neither writes nor deletes a row, so the rows a pre-flight wrote under the
  previous key still serve the start that has the settings. *Amended by J4 of the note of 2026-12-08:* such a start
  writes no row, and deletes only a row at or above a break it found.
- **B6 — The journal-key routes' refusals.** A request that sends any `Authorization` header, a
  key sent beside the deployment token included, or a tenant's operator token, is
  `access.verb_ceiling` with `details.reason` `deployment_token_only`; no token is `auth.missing`;
  a start that wrote no deployment token admits no caller, `auth.invalid`
  `deployment_token_unwritten`; any other token is `auth.invalid` `operator_token`.
- **B7 — What the status route and the run add.** `GET /v2/operator/journal-key` also answers
  `checkpoints {ignored, behind, write_failed}`, the start's counts the doctor's
  `journal.checkpoint_*` lines read, and `last_run`; `detail` is `chain_unverified` after a run
  closed writes, else the start's journal key refusal, else null. A run's `detail` is
  `previous_key_mismatch`, `cross_sig_invalid`, `same_key`, `previous_chain_unverified` (a break
  found with `rotation`), `chain_unverified` (one found without) or `journal_unread` (the store
  could not be read, which closes nothing). A tenants row with no chain counts as a break. The
  lead answers its last 16 runs. A `full` run's hour counts from its start, whatever it finds.
- **B8 — `oml doctor --journal-key` runs the journal check alone.** It reads the deployment token
  from `--token-dir` or `OML_OPERATOR__TOKEN_DIR`, prints a progress line when the counts move,
  and exits 1 unless the run passed and, with no `--rotation`, writes are open and no chain is
  refused; the rest of doctor runs without the flag, which now warns
  `operator.deployment_token_unwritten` from `/readyz`'s `deployment_token`.
- **B9 — `/readyz` names a run's break.** A run that closes writes closes them through the one
  writes-open state with cause `fork_check_failed` and detail `chain_unverified`, and `/readyz`
  adds `checks.journal_chain`, `ok` or `chain_unverified`, beside `fork_check` (still `failed`), so
  plain `oml doctor`'s `fork_check` line prints d7k's `chain_unverified` sentence.

Built by another lane (#606): d7h's helper and d7k's banner and remedy text. Not built here: the
deployer's rehearsal of d7i (605-3), which lives in the operator's repository; the test
`a_rehearsal_break_runs_the_full_check_against_the_live_server_before_any_restart` belongs there.

#### Readings of 2026-12-06, taken by the build lane, for operator confirmation

The build of d7h and d7k (#604) took these readings where the text is silent:

1. **The banner's style (d7k).** No warning variant of the notice style existed, so the banner is
   the notice style with the held colour as its rule (`.notice.paused`). Where the detail is null,
   its code is the cause.
2. **The refusal's message is the remedy (d7k).** A refused write's `message` is
   `details.remedy`, so every page that shows a refusal (the sign-in page, the console's refusal
   page) shows the sentence with no code of its own.
3. **The helper's refusal order (d7h).** `new_key_ambiguous` is decided before any file is read,
   then the old keyring, then the new key, then `same_key`. A `--new-keyring` path that cannot be
   created is refused `keyring_unreadable`, naming the file and the fault, since d7h names no
   refusal of its own for it.
4. **The doctor's sentence (d7k).** `oml doctor` prints the sentence under `journal.key_changed`
   and under a new `fork_check` line read from `/readyz`. *Superseded by reading B9 of the note
   above:* `/readyz` names d7j's `chain_unverified` as `checks.journal_chain`, so the `fork_check`
   line gives that sentence; the header and the errors carry it too.
5. **One table.** The six sentences live in `oml-page`, which the lead and `oml-web` link, so
   the error and the banner cannot differ. `oml-cli`, whose default dependency tree is held
   fixed, keeps its own copy, and a test holds it equal to `oml-page`'s.

#### Note of 2026-12-08: the review of #594, journal-1 to journal-5 (taken by the fix lane, for operator confirmation)

An independent review of #594 found five defects in the build of d7i and d7j. The fix lane (#611)
took the readings below, each **taken by the fix lane, for operator confirmation**.

- **J1 — A previous-key row is trusted only below the rotation that retired its key (journal-1).**
  It amends d7j's first trust check. A row whose `sig` verifies under
  `journal.previous_public_key` is used only when all three hold: the chain holds a
  `system.signing_key_rotated` naming that key as old, the row's `seq` is below that rotation's,
  and the stored event at the row's `seq` verifies under the previous key. The words "or when the
  chain holds no such rotation yet" are withdrawn: a tenant created after the rotation holds no
  such rotation, and an edited `event_type` column hides one from the rotations index (B3), so the
  absence of a rotation proves nothing, and a holder of the retired key could vouch for a chain it
  never signed. A row on a chain with no such rotation is ignored `retired_key`.
  *Cost:* d7g's check before a rotation, at the restart after a pre-flight, finds the pre-flight's
  rows signed by the old key on chains that hold no rotation yet, so it ignores them and verifies
  each chain whole; decision 4's saving at that restart is lost, though the pre-flight still finds
  a break before the restart. *Alternative, not taken:* trust such a row in d7g's check alone,
  where the head verifies under the previous key and the cross-signature names the lead. A holder
  of the retired key can re-sign a post-rotation tenant's tail and head with it, which makes d7g's
  check run, and from such a row it would verify only the re-signed tail.
- **J2 — A run closes writes at the finding (journal-2).** The running server's run closes writes
  through d7f's one state the moment a tenant's check finds a failing event, before it deletes the
  row above the break and before it checks the next tenant, so the lead signs nothing on top of a
  chain it knows fails while the rest of the run goes on.
- **J3 — "In the same transaction as the finding" (journal-3).** The finding is made in memory
  over reads that span many transactions, so there is no transaction to share. The delete runs at
  the finding, before the check returns, and is tried three times. A delete that still fails logs
  `journal_checkpoint_invalidate_failed` (error) naming the tenant and seq; the check's failure
  stands and writes stay closed; the run answers `checkpoint_invalidate_failed` with the count, and
  the status route's `checkpoints.invalidate_failed` gives the start's. The doctor prints
  `journal.checkpoint_invalidate_failed` as `critical`: the row above the break survives, so the
  next start would trust it and skip the break; the operator does not restart, fixes the database
  fault, and runs `oml doctor --journal-key --full` again, which deletes it.
- **J4 — B5 amended (journal-4).** Deferring every effect of d7g's check is unsafe: a row kept at
  or above a break that check found would be trusted by the next start with the same settings,
  which would then skip the break. So the check's writes wait until the start's refusal is known,
  and a refused start writes none; its deletes do not wait. B5 now reads: a start refused
  `journal_key_changed` writes no checkpoint, and deletes only a row at or above a break it found
  (d7j).
- **J5 — The doctor's token goes only to the server named (journal-5).** `oml doctor
  --journal-key` refuses, before any call, a server URL that is not `https` unless its host is a
  loopback address (`localhost`, `127.0.0.0/8`, `::1`), naming `insecure_server`; and it follows no
  redirect: a `3xx` answer is refused naming the redirect, and the host it names is never called.

#### Note of 2026-12-08: a break's undeleted checkpoint survives a restart, and the operator token goes only to the server named (taken by the fix lane, for operator confirmation)

The re-verification of #613 found two more defects (journal-6, #615; journal-7, #616). The fix
lane took the readings below, each **taken by the fix lane, for operator confirmation**.

- **J6 — A marker outside the database keeps writes closed across a restart (journal-6).** J3's
  state lived in process memory only: a crash, an OOM kill, a systemd restart, the deployer or a
  reboot erased it, and the next start trusted the surviving row and reopened writes over the
  break; a database writer restoring a deleted row had the same effect, even after a delete that
  succeeded, since the deleted row is validly signed by the lead (journal-8). Now every check that
  finds a break, at a start, in d7g's check before a rotation or in a run on the running server,
  writes one marker for that tenant outside the database before it deletes the row above the
  break, whether or not that delete then succeeds, `<operator.token_dir>/<tenant
  id>.chain_unverified`, mode 0600 in the 0700 directory beside `deployment.token`, holding the
  tenant id and the break's seq; the log names the tenant alone (`journal_unverified_marker_written`),
  never the path or the file's text.
  - **Every start reads the markers before it opens writes.** Any marker keeps writes closed
    through d7f's one state with cause `fork_check_failed` and detail `chain_unverified`, so the
    header, the refusals, the banner and `/readyz`'s `journal_chain` give d7k's `chain_unverified`
    sentence; the start's fork check fails naming the markers, and it signs no name. A marker
    whose tenant the start does not find, as a removed `tenants` row leaves it, is named
    (`journal_unverified_marker`, `known: false`) and closes writes like any other: the absence of
    the tenant proves nothing (J1's reasoning). A directory the start cannot read closes writes
    too, named `journal_unverified_markers_unread`. A start with no `operator.token_dir` writes
    and reads no marker.
  - **Only a passing full run removes them.** A run with `full: true` that passes, `oml doctor
    --journal-key --full`'s, removes the marker of every tenant whose chain it verified; a run
    that is not full, or that fails, removes none. A marker naming no tenant the run verified
    stays: the operator removes it by hand once the tenant's removal is known to be intended. The
    run reopens no writes: they reopen at the next start, which finds no marker, as d7j says.
  - **A marker that cannot be written** is logged `journal_unverified_marker_unwritten` (error,
    the tenant and the I/O error's kind) and counted on the status route; one d7g's check could not
    write is logged alone, since that start is refused and closed already. Writes are closed already for the process,
    by the break; the restart would forget it, so the operator does not restart, fixes
    `operator.token_dir`, and runs `oml doctor --journal-key --full` again.
  - **Doctor.** The status route's `checkpoints` gains `markers` (on disk now), `markers_unknown`
    (of those, naming no tenant the server holds), `markers_unread` and `marker_unwritten` (this
    process). `oml doctor --journal-key` prints `critical journal.unverified_marker`, `critical
    journal.unverified_marker_unknown`, `critical journal.unverified_marker_unread` and `critical
    journal.unverified_marker_unwritten`, and fails while any is non-zero.
  - *Alternative, not taken:* a marker row in the database, which the database fault that made
    the delete fail, or a writer restoring the row, would defeat; and a forced full check at each
    start with a marker in place of closed writes, which reopens writes when the stored chain has
    been restored around the break by the same writer.
- **J7 — Every operator token goes only to the server named (journal-7).** J5 held the deployment
  token to `Client::operator`; `oml operator settle` and `oml operator recover` sent the
  per-tenant operator token through the default client, which follows redirects with the header
  attached and allows plain `http` to a remote host. Every CLI call that carries an operator
  token now goes through `Client::operator`: no redirect is followed, and a server that is not
  `https` and not loopback is refused `insecure_server` before any call. The client's operator
  calls refuse to send a token from any other client.
