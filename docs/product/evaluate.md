---
status: Stable
verified: 2026-12-03
answers: "what a team lead needs to decide whether to adopt OML: the experience it aims for and the audiences it serves, why writes are held, how releases reach production agents, how administration is checked, what it costs, its limits, benchmarks and security, each with the page that owns the detail"
---

# Evaluate OML

OML is a memory server for AI agents in which no write is readable by others until a different identity approves it. This page is the short path through the facts a team lead weighs. Each section links to the page that owns the detail.

## The experience

Frictionless in development, controlled toward production. Inside a development workspace whose drafts a person made visible to everyone working there, the team and its agents read each other's held work at once, marked unreviewed, and a person approves their own agents' work in their own root, marked as the same person's. In protected and frozen workspaces the author's own person never approves: a reviewer crew or another person approves knowledge, and only a person approves standing instructions. An admin fixes a production workspace at once and a person confirms or reverts the fix afterwards. Since v0.9.0 production agents read a release: one person cuts a fixed list of a workspace's approved versions, it passes the scan, the workspace's tests and an impact report, and a second person publishes it. An agent key bound to `latest` reads the newest published release, so an approval reaches it only with the next release; a key bound to `tip` reads each approval at once ([releases and bindings](../concepts/releases-and-bindings.md), [workspace lifecycle](../architecture/lifecycle.md)).

| Audience | Scenario |
|---|---|
| One person with their own agents | [Individual users](../scenarios/individual.md) |
| An engineering team and its agent crew | [Engineering teams](../scenarios/engineering-teams.md) |
| A business-analyst team preparing knowledge for production agents | [Business-analyst teams](../scenarios/analyst-teams.md) |

## Releases

- **Two persons per release.** One person cuts a candidate and another publishes it under a semantic-version label; a candidate that drops a skill or weakens a guardrail needs a new major number. The console's Releases view and To do page carry the same acts.
- **Ordered gates.** A publish is refused until the scan, the workspace's `test` cases and the impact report pass, or a person who may publish overrides each failing case with a reason ([cut and publish a release](../guides/releases.md)).
- **Rollback.** One person withdraws a release and `latest` keys read the previous one on their next request; an admin withdraws or re-points at once as a fix that another person confirms; `oml workspaces restore --to <label>` drafts the way back as held writes.
- **Moving a release.** An export carries the latest published release, or `--since` an earlier one only what changed; a same-server copy needs no file. Every imported version lands held and is approved by a key outside the importer's person, and only by another person in a protected workspace or one a release covers; the approver attests not having written it on the source ([import and export](../scenarios/import-export.md)).
- **Where it bends.** An admin, or a person who reviews a workspace, reads its tip and may issue an agent key at `tip` there, marked and named by `oml doctor`; a tenant with one person never publishes, since publishing needs a second person ([what OML guarantees](commitments.md)).

## Why writes are held

An agent's wrong conclusion should not become every agent's fact. A write is stored out of other keys' recall, scanned, and served to them after a reviewer who did not write it approves it. The cost is a delay and reviewer effort. [Why a write is held](../concepts/why-a-write-is-held.md) has the reasoning and the rejected alternatives. [See it in the quickstart](../start/quickstart.md).

## Administration

The rule that a second identity checks a write applies to administration too.

- **Narrowing at once, widening after a second admin person.** Every admin act is one record in the journal. An act that narrows access, such as a denial, a revocation or a lower limit, takes effect at once. An act that widens it, such as issuing a key, adding a grant, minting a connect code, raising a limit or making a person an admin, waits until a second admin person confirms it, and expires as declined after seven days. The confirming person must have been an admin for at least seven days, and a waiting act requires a reason.
- **One admin person, marked.** A tenant that has never had two admin persons acts at once, and every such act is marked `sole_admin`. Once it has had two, it never returns to that state, even after a drop to one. In any tenant, a time-boxed key that expires within 24 hours and reads or writes only in shared workspaces takes effect at once, and a second admin person settles it afterwards.
- **A person behind every admin key.** An admin key is issued to a person and works once that person accepts it. An act against another admin takes effect at once, suspends that admin's keys and can be contested; with fewer than three admin persons it also freezes widening for both until the server's operator settles it on the host with `oml operator settle`. `oml operator recover` hands a tenant in which no admin signed in or used a key for 30 days to a named person; every admin is notified, and any admin sign-in within 72 hours cancels it. Loud acts leave a notice for every admin person in the console, and settlement and recovery notices are also emailed.
- **Services hold no admin key.** A `maintenance` key reads the counts `oml doctor` reads and runs a rescan; it carries no grant and issues nothing, so a deployer or a monitor never holds the power to issue keys.
- **One revoke.** `oml keys revoke` ends a key, its OAuth tokens and its connect codes at once. Nothing cascades to the keys it issued.
- **Public workspaces.** An admin can mark a protected or frozen workspace outside every user root public, as a widening act. Every reader, contributor and reviewer key of the tenant then recalls its approved memories by default, marked public, without a grant there. A submitter key still recalls nothing, and no key of another tenant reads it.

Not built yet: rotating another admin's key or a person's key under a second admin's confirmation; today it is refused, and the admin issues a new key and revokes the old one ([issue #534](https://github.com/e8kor/open-memory-lab/issues/534)). A grant into an in-progress workspace, which is to wait on a second admin person and that subtree's reviewer person, is refused today ([issue #535](https://github.com/e8kor/open-memory-lab/issues/535)). [Roles and keys](../architecture/roles-and-keys.md#admin-acts) has every act and refusal, and [administer a server](../guides/administering.md) the commands.

## What it costs

- **Reviewer time.** The reviewers decide how fast a write becomes readable. No measured figure for review speed exists.
- **Running it.** A self-hosted server needs PostgreSQL 17 or later and backups, and one process serves the API. A server someone else runs removes that work and asks for trust in its operator.
- **No model fees from OML.** OML runs no language model. The scan and the search are deterministic code.

More in [Is OML a fit?](is-oml-for-you.md).

## Limits

One server, one lead: an upgrade or restart stops the API until the new instance is ready. The largest measured recall load is 99,721 readable memories at 25.5 ms p95 at the database. 1,000,000 memories, review throughput and write ceilings are unmeasured. [Limits](../reference/limits.md) lists every bound, the gaps and what is not available in this build.

## Benchmarks

Recall quality is keyword-search grade: nDCG@10 of 0.32 to 0.87 depending on the corpus, against 0.665 and 0.325 for the published BM25 baseline on SciFact and NFCorpus. These are retrieval metrics from the maintainers' runs on one host. They are not the answer-accuracy scores other memory products publish and cannot be compared with them. [Benchmarks](../benchmarks/index.md) has the method and every table.

## Security and guarantees

The tenant comes from the key, never from the request. Row-level security covers every tenant table, and every write, verdict and key issue enters a signed, hash-chained journal. An agent has no approve, sign, demote or delete verb. A tenant admin reads every memory's text, held ones included, through a journaled [admin read](../architecture/roles-and-keys.md#the-admin-read). People sign in with Google or GitHub: against a per-tenant email allowlist, or, where the server's operator opens sign-up to everyone, with any such account. SAML and SCIM are not offered. Erasure is an admin fix: it takes the memory out of recall at once and shreds it once a second admin person confirms; an evidence export is designed and not built ([compliance](compliance.md)). Nobody has penetration-tested these controls. [Security](../architecture/security.md) and [what OML guarantees](commitments.md) list what is enforced, what is bounded and what is not claimed.

## When not to use it

Every write must be visible to every agent at once, or nobody can review. See [when not to use OML](is-oml-for-you.md#when-not-to-use-oml).
