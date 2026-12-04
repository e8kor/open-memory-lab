<!--
id: adr/ADR-0002-postgresql-system-of-record
tier: engineering
status: accepted design
answers: why PostgreSQL is the sole system of record and commit point; why each tenant gets a signed hash chain; what the synchronous journal durability domain covers
-->

# ADR-0002 — PostgreSQL is the system of record: one commit point, per-tenant signed chains, a synchronous journal domain

**Status:** accepted design · 2026-10-29 · [ADR-0023](ADR-0023-install-profiles-and-cluster-mode.md) d13 supersedes d6's every-replica-loads-the-key statement — the signing key is the lead's alone; the attests-the-deployment boundary stands · amended 2026-12-03 by the operator (d7: the fork check reads each event under the key in force at its seq, and the lead journals a key rotation at start; #466), with the build's readings taken autonomously overnight, for operator confirmation (at the end of this record)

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
