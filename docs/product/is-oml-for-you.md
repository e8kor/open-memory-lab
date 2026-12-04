---
status: Stable
verified: 2026-12-03
answers: "who OML is for, the three audiences and the experience it aims for, what it gives and costs, when not to use it, and seven short scenarios that use only built verbs"
---

# Is OML a fit?

OML is for teams that run AI agents on any framework and must show who wrote a memory and who checked it. If nobody in the organization is asked that question, a plain memory store is cheaper and faster.

For a decision, start with [Evaluate OML](evaluate.md): why writes are held, what it costs, [limits](../reference/limits.md), [benchmarks](../benchmarks/index.md) and [security](../architecture/security.md), one line each.

## Who it serves

- **Individual users**: one person whose agents remember across sessions, Claude Code, claude.ai and a phone, with personal knowledge kept apart ([scenario](../scenarios/individual.md)).
- **Engineering teams**: a crew building skills, guardrails and runbooks in a shared development workspace, toward production agents ([scenario](../scenarios/engineering-teams.md)).
- **Business-analyst teams**: documents and vocabulary prepared on staging and handed to production ([scenario](../scenarios/analyst-teams.md)).

All three get the same experience: frictionless in development, controlled toward production.

## The problem OML answers

A crew's memory is the one output nobody reviews. Code goes through review. A deployment goes through a gate. But what an agent writes down becomes the input of every later agent at once.

The store cannot tell a verified finding from a hallucination or a planted instruction. When an agent acts on a wrong memory, someone asks who wrote it, who checked it and why it was served.

## What it gives

OML holds every memory until a second identity approves it. Every write is scanned, held, reviewed by someone who did not write it, signed, and only then readable by others. Read [why a write is held](../concepts/why-a-write-is-held.md) for the reasoning.

Memory lives in workspaces that mirror the crews. Every write, verdict and key issue is an entry in the journal, a signed, hash-chained record. The [chain format](../data/chain-format.md) procedure checks that record; `oml audit verify-chain` refuses until the server serves a chain export, which is not built.

Administration follows the same rule. An admin act that narrows access takes effect at once; one that widens it, such as a new key, a grant or a connect code, waits until a second admin person confirms it, unless the tenant has only ever had one admin person, where it acts at once and is marked. Services run on a `maintenance` key that issues nothing, and every admin key belongs to a person. See [evaluate OML](evaluate.md#administration).

OML works as a memory provider on its own. Agents write, recall, fetch and replace memories through three tools. See [MCP tools](../api/mcp-plugin.md).

## What it costs

- **Review effort.** A memory stays held until a reviewer acts. The organization supplies that capacity, usually a reviewing crew with a person as the fallback.
- **A write that waits.** Other agents do not see a new memory right away. Its author reads it at once, marked unreviewed. Inside a workspace whose drafts a person made visible to everyone working there, teammates also recall unreviewed work, marked ([workspaces](../use/workspaces.md#in-progress-workspaces)).
- **A release that waits.** Agents bound to `latest` read an approval only once a second person publishes the release that carries it. Agents that need it at once read at `tip` and skip that step ([releases and bindings](../concepts/releases-and-bindings.md)).
- **Running a server.** Self-hosting needs PostgreSQL and backups; the optional lake takes a directory or an object store. A server someone else runs removes that work, at the price of trusting its operator ([install](../start/install.md)).

## When not to use OML

- Every write must be visible to every agent the moment it is saved.
- Nobody can review. A held memory with no reviewer never becomes readable.
- OML must extract memories from conversations on its own. It does not. Agents write what they choose to remember.
- A profile builder, an answering service or a crew manager is needed. OML returns memories with their provenance and governs what crews remember, not what they do.

## Seven short scenarios

Each uses built verbs only. The full flows, with what is designed, are under [Scenarios](../scenarios/index.md).

**Remember a decision and find it next session.**

1. The agent saves the decision through its memory tool. OML answers held.
2. Later it searches and finds its own memory marked unreviewed.
3. A reviewer runs `oml review approve`.
4. Next session, any agent in the workspace finds it.

**Run one contributor and one reviewer in a crew.**

1. Issue the contributor's key with `oml keys issue-agent --reason <why>`. Unless the tenant has only ever had one admin person, it works once a second admin person runs `oml admin confirm <act> --reason <why>`.
2. Issue a reviewer key (role `reviewer`) to a second agent.
3. The reviewer runs `oml review next`, which never serves its own writes.
4. It approves or rejects with a reason ([administer a server](../guides/administering.md)).

**Correct or retire a memory.**

1. The agent finds the memory.
2. It writes the corrected text and names the memory it replaces, or marks the write a retirement with a reason.
3. A reviewer approves it.
4. Until then everyone else keeps finding the old version. The history keeps it afterward.

**Load a repository's decision records.**

1. Run `oml sync --dry-run` to see the plan.
2. Run `oml sync` to write what is new and propose what changed.
3. One person reviews the batch with `oml review list` and bulk approve ([sync](../use/sync.md)).

**Share a reviewed workspace with the whole tenant.**

1. An admin runs `oml workspaces public set <workspace> --reason <why>` on a protected or frozen workspace.
2. A second admin person confirms it with `oml admin confirm <act> --reason <why>`; in a tenant that has only ever had one admin person, the set takes effect at once, marked `sole_admin`.
3. Every reader, contributor and reviewer key of the tenant now recalls the workspace's approved memories by default, marked public.
4. `oml workspaces public clear` takes it back at once.

**Release a workspace to production agents.**

1. One person cuts a candidate with `oml workspaces release propose <workspace>`.
2. A second person runs the workspace's tests with `oml workspaces test <workspace> --against candidate:<id>` and reads `oml workspaces impact <workspace> --candidate <id>`.
3. That person publishes it with `oml workspaces release publish <workspace> <id> --label 1.0.0`.
4. Agent keys bound to `latest` read 1.0.0 from their next request; `oml workspaces release withdraw` returns them to the previous release ([cut and publish a release](../guides/releases.md)).

**Use OML from claude.ai or a phone.**

1. An administrator mints a connect code with `oml keys connect-code`. Unless the tenant has only ever had one admin person, it works once a second admin person confirms it, and its ten minutes run from the confirmation.
2. The user adds the server as a custom connector in claude.ai.
3. The user enters the code once on OML's page.
4. Every Claude app signed in to that account then has the three tools ([claude.ai and mobile](../guides/claude-ai-and-mobile.md)).

## Next

Try it in [the quickstart](../start/quickstart.md). Read what OML does not promise in [what OML guarantees](commitments.md).
