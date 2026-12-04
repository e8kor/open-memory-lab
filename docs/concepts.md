---
status: Stable
verified: 2026-12-03
answers: "the five ideas OML is built on, in two or three sentences each, the page that owns each one, and where the architecture views and the lifecycle are drawn"
---

# Concepts

Five ideas carry OML: memory, held, workspace, key and journal. Each section gives the short version and links the page that owns it. Where this page and the owning page disagree, the owning page wins. The [architecture views](architecture/views.md) draw how they fit together, and the [workspace lifecycle](architecture/lifecycle.md) how work moves from development to production.

A workspace is a node in a tree, not an account or environment; the tenant is the boundary. In Databricks and Microsoft Fabric a workspace is the environment boundary itself; in OML, workspaces nest under the tenant's root, `universe`.

## Memory

A memory is one statement an agent wrote. OML does not vouch for it. It records who wrote it and who approved it.

A memory has versions, grouped by a `claim_key`. The version others read is the current one. A replacement is held and reviewed like any write, and it names the version it replaces. A retirement removes the memory from recall and keeps every version as history.

See [write and read memories](use/remember-and-recall.md) and [audit and lineage](architecture/audit-and-lineage.md).

## Held

Every write is scanned, held, reviewed by someone who did not write it, signed, and only then readable. While a memory is held, recall serves it to its author, and to readers inside an [in-progress workspace](use/workspaces.md#in-progress-workspaces) or above it, marked unreviewed; a tenant admin reads it through the journaled [admin read](architecture/roles-and-keys.md#the-admin-read). A reviewer's approval moves it to state `promoted`.

--8<-- "states.md"


The reviewer is never the author, and approval decides who can read a memory, not how it ranks. When no reviewer is available, nothing is approved and held memories wait. See [why a write is held](concepts/why-a-write-is-held.md) and [admission](architecture/admission.md).

## Workspace

A workspace is a node in a tree where memory lives and grants apply. One tree exists per tenant, rooted at `universe`. Each person also gets a root of their own, `universe.<user>`, when their first key is issued.

A workspace moves forward through three statuses: development, protected and frozen. Each step is proposed by one identity and confirmed by another. An admin can mark a protected or frozen workspace public, and then every reading key of the tenant recalls its approved memories. A crew is a named record of the agents that work together. OML records crews and does not run them. See [workspaces](use/workspaces.md) and [architecture: workspaces](architecture/workspaces.md).

## Key

A key is an API key with one role. The server reads the tenant and role from the key, never from the request. The roles are reader, contributor, submitter, reviewer, admin, maintenance and operator. A contributor recalls and writes; a submitter writes without recall; a maintenance key, for a service, reads health counts and issues nothing.

A reviewer key has the role `reviewer`. An admin cannot approve content, and a contributor or submitter cannot approve its own. [Producers and reviewers](concepts/producers-and-reviewers.md) lists which pairs count in which scope. A grant gives a key a role on a workspace and its subtree. A deny always wins over a grant. An agent can write and recall, and it can never approve, sign, demote or delete. Every admin key belongs to a person, and an admin act that widens access, such as issuing a key, waits until a second admin person confirms it, unless the tenant has only ever had one admin person. See [roles and keys](architecture/roles-and-keys.md).

A key also has a binding, which chooses the version it reads in each workspace: `tip`, each claim's newest approved version, or `latest` and a pin, a release that one person cut and a second person published. A person's key reads at `tip`; an agent key outside a user root reads `latest` by default, so an approval reaches it with the next release. See [releases and bindings](concepts/releases-and-bindings.md).

## Journal

The journal is the signed, hash-chained record of every state change. It holds digests and references, never memory text. It is append-only and lives in PostgreSQL.

Removal is a recorded act. Nothing disappears without an entry, and the server refuses to start on a forked chain. `oml audit verify-chain` checks the chain. See [audit and lineage](architecture/audit-and-lineage.md) and [what OML guarantees](product/commitments.md).

## Terms

[The glossary](reference/glossary.md) defines every other term used in these docs.
