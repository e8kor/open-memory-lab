---
status: Stable
verified: 2026-11-15
answers: "how recall finds and orders memories: who can see a hit, what can be asked, which search pipelines exist and how one is chosen, how steering and the key's own held memories join the answer, how a token budget cuts it, and what was measured"
---

# How recall finds and orders memories

A recall returns promoted memories that the key can read, ranked by the chosen search pipeline; the [serving view](views.md#logical-one-agent-key-and-everything-it-is-served) draws which workspaces it reads. Standing instructions (steering) come first and are never ranked. PostgreSQL serves every read. The Delta lake serves none, because a derived copy must not become an authority.

## Who sees a hit

A recall returns promoted memories inside the key's effective access ([workspaces](workspaces.md)). It hides two kinds of row:

- **Held memories** are visible to their author (`oml read --own`, and recall with `--include-unreviewed`), to the reviewer a memory is served to, to an admin through the journaled admin read, and, inside an in-progress workspace, to its readers and to readers of the workspaces above it, when the scan raised no finding.
- **Demoted and erased memories** are not served.

Superseded versions stay readable by id as history. They are never hits.

## What can be asked

Each flag below belongs to `oml read`. The same fields exist on the `oml_read` MCP tool and the [HTTP API](../api/http-api.md).

| Goal | Flag | Default |
|---|---|---|
| Ranked hits for a query | `--query "<words>"` | none |
| More or fewer hits | `--k` | 8; range 1 to 100 |
| Only some kinds | `--kinds skill`, repeatable or comma-separated, any of the ten kinds ([search by kind](#search-by-kind-and-the-catalog)) | every kind but steering and vocabulary; steering served |
| A different subtree | `--workspace <id or name>` | the key's default workspace |
| A different search pipeline | `--search <name>` | the tenant's default |
| Every word to match | `--match all` | `any` |
| The key's own held memories too | `--include-unreviewed` | off; on when the scope is inside an in-progress workspace or above one |
| Memories anchored in one repository | `--anchor-repo`, `--anchor-path-prefix` | no filter |
| Memories from one origin | `--origin-kind`, repeatable | no filter |
| Workspaces beyond the scope | `--sources wide` or `--sources legal,product` | `scope`; needs federation on |

The API also takes `max_tokens` and `include_text` ([token budgets](#token-budgets)). Without `--query`, `oml read` lists [the catalog](#search-by-kind-and-the-catalog) instead of searching, and `--own` lists the key's own work. Run `oml read --help` for the listing flags.

## How a recall runs

```mermaid
flowchart LR
    Q["Query + key + workspace"] --> S["Scope: readable nodes"]
    S --> ST["Steering in force<br/>first, unranked, never cut"]
    S --> P["Search pipeline<br/>ranked hits"]
    P --> C["k cut, relevance floor (reranking pipelines),<br/>then token budget cut"]
    ST --> A["Answer"]
    C --> A
```

The server decides what the key may read before any ranking runs. A pipeline ranks the rows in that scope and nothing else. It never reads a verdict or a reviewer. Statistics such as document frequency come from the rows the key can read. A memory the key cannot read never moves the rank of one it can.

## Search pipelines

| Pipeline | What it ranks | Offered by default |
|---|---|---|
| `keyword-any` | A hit holds any of the words, exactly | yes |
| `keyword-all` | A hit holds every word, exactly | no |
| `bm25` | BM25 over each word's stored forms: the word, the parts of identifiers such as `useInvoiceFilters.ts`, and English stems | yes |
| `bm25-postings` | The same score as `bm25`, read from an index that works under row security | yes, and the default |
| `bm25-trigram` | `bm25` plus word similarity for misspellings and fragments | no |
| `sparse` | Weights from a local learned model | no |
| `bm25-sparse` | `bm25-postings` and `sparse`, combined | no |
| `bm25-rerank` | `bm25`, with the top hits reordered by a local cross-encoder | no |
| `bm25-sparse-rrf` | `bm25-postings` and `sparse`, fused by reciprocal rank (k 60) | no |
| `bm25-postings-time` | `bm25-postings`, fused with the memories whose valid time overlaps the date the query names | no |

The server lists the offered pipelines in `search.enabled` ([configuration](../operations/configuration.md)). A name the server does not offer is refused with `request.validation`, naming `/search` and the pipelines it offers.

### Choosing one

1. A request names a pipeline with `--search`.
2. Otherwise the tenant's default applies. An admin sets it with `oml search set-default`, and it takes effect on the next request without a restart.
3. Otherwise the server's `search.default` applies.

`oml search show` lists what the server offers and which one a recall will run.

The tenant's default can name a pipeline the server no longer offers, for example after an operator removes `bm25-sparse` from `search.enabled`. Then a recall that names no pipeline runs the server's `search.default`, and the answer says so with `search.fallback: "tenant_default_unserved"`. Steering is served as always. A request that names an offered pipeline runs it, unmarked. `oml search show` prints the pipeline that runs and notes that the tenant's default is not served, the server logs `search_tenant_default_unserved` at start naming the tenant, and `oml doctor` warns `search_tenant_default`. To end it, an admin sets an offered default or runs `oml search set-default deployment`, or the operator offers the pipeline again.

### Which one to use

**`bm25-sparse`, where the server loads its model and a recall's scope stays in the low thousands of memories, or a p95 near 85 ms is acceptable.** It finds more than the default, most of all when a question uses other words than the memory:

| Set | `bm25-postings` (default) | `bm25-sparse` | Source |
|---|---:|---:|---|
| Recall eval, 121 queries, success@5 | 0.934 | 0.983 | `eval/recall/results/served_*.json` |
| Recall eval, 121 queries, nDCG@10 | 0.873 | 0.910 | `eval/recall/results/served_*.json` |
| Grown recall set, 665 questions, success@5 | 0.913 | 0.956 | [benchmarks](../benchmarks/recall-grown.md) |
| BEIR SciFact, 5,183 memories, nDCG@10 | 0.685 | 0.730 | [benchmarks](../benchmarks/beir-scifact.md) |

What it costs:

- **A model on the server.** `opensearch-neural-sparse-encoding-doc-v3-distill`, 67M parameters, Apache-2.0, pinned by SHA-256. Its `model.safetensors` is 267,954,768 bytes at the pinned revision. Put the files in `search.sparse.model_dir`, or set `search.sparse.fetch = true` to download them at start ([settings](../operations/configuration.md)). A server that lists a sparse pipeline without the files refuses to start, naming the file.
- **CPU at write time.** The model encodes each written version once, on the server's CPU, after the write commits. It uses `search.sparse.threads` threads, 2 by default. Until the encoder reaches a version, `bm25-sparse`'s postings leg still finds it, ranked without the sparse weight, and `oml doctor` reports the backlog. Encodes per second are not measured yet.
- **No model at query time.** A query is split by the model's tokenizer and weighted from `idf.json`: no network, no GPU and no model run per recall.
- **Latency.** The client's p95 per recall:

    | Memories in scope | `bm25-postings` | `bm25-sparse` | Source |
    |---:|---:|---:|---|
    | 200 | 48.0 ms | 18.7 ms | [scale](../benchmarks/scale.md) |
    | 3,633 | 54.8 ms | 65.9 ms | [scale](../benchmarks/scale.md) |
    | 5,183 | 65.6 ms | 83.7 ms | [scale](../benchmarks/scale.md) |

    Both miss the 50 ms bar above a few thousand memories, and `bm25-sparse` misses it by more. At 100,000 memories, measured at the database, `bm25-sparse` reads two lists 100 deep: 272 ms p95 at universe scope and 114 ms at every scope. `bm25-postings` at `k` 10 took 29.2 and 20.4 ms (`bench/scale/REPORT.md`).

**`bm25-postings`, the default, for any of these needs:** no model file and no download, or a memory ranked fully the moment it is approved. It also gives the same answer for the same query, key, memories and settings, because it reads only those ([when a recall repeats](repeatable-recall.md)). It is the faster of the two at large scope.

To switch, list `bm25-sparse` in `search.enabled` with the model in place. Then set `search.default = "bm25-sparse"` for every tenant, or a tenant's admin runs `oml search set-default bm25-sparse` for theirs. A request can also name it with `--search bm25-sparse`.

### Any word or every word

The default is `--match any`: a hit holds any of the words. `--match all` keeps only memories that hold every word. When none does, the answer returns the any-word hits and marks `search.fallback: "any_term"`.

### What the answer says

The answer reports the pipeline that ran (`search.pipeline`) and the words it read (`search.terms`). Each hit carries `matched`, the words it holds, and `of`, how many words the query had.

When a recall finds fewer than three hits, `search.did_you_mean` suggests spellings. They come from words in memories the key can read, so a suggestion never reveals a word that only an unreadable memory holds. Scores compare within one answer only.

Under `bm25-postings`, a very common word can be left out of the index read. `search.pruned` names every such word, and `pruned: []` means the list is the same as `bm25`'s.

## Order of the answer

A recall returns two segments in a fixed order.

1. **Steering.** Every promoted steering memory of the workspace and its ancestors, in order of depth from `universe`, then promotion time. The query does not rank steering, and the `k` cut and the token budget never remove it. A descendant's steering does not apply at an ancestor.
2. **Hits.** Promoted claims of every kind `kinds` admits, steering aside, by score, highest first. Ties break by artifact id. With no `kinds`: memories, derived facts, documents, offered skills and applicable guardrails ([search by kind](#search-by-kind-and-the-catalog)).

Steering comes first because a standing instruction that relevance could bury fails when an agent needs it most. Nothing a client sends changes that order.

A recall inside the user root also searches `universe`. Its memories rank with the user's own, and its steering applies as an ancestor's. See [workspaces](workspaces.md#the-workspace-of-each-user).

### The key's own held memories

With `--include-unreviewed`, the key's own held memories join the hits. Each is marked `state: held`. They rank by the same order and count against `k` and the token budget. Held steering and held retirements never appear, because neither is in force yet.

Inside an in-progress workspace, and from every workspace above it, every author's held memories and derived facts there join, labeled unreviewed, except those the scan held, which stay visible to their author only; a scope at a sibling or on another branch gets none. See [workspaces](workspaces.md#in-progress-workspaces).

## Token budgets

Pass `max_tokens` to cap an answer. A memory costs its body size in bytes divided by 4, rounded up. The divisor is a convention, not a model's tokenizer count. Every served memory carries its `tokens`.

The cut works in four steps:

1. Steering is served whole, whatever it costs.
2. What remains of the budget is `max_tokens` minus the steering tokens, never below zero.
3. Hits are served in order while they fit.
4. The first hit that does not fit ends the list. The server skips ahead to no smaller hit and serves no partial body.

For example, take steering of 120 tokens, hits of 300, 250 and 90, and `max_tokens` of 500. The answer serves the first hit. It reports `used_tokens` 420, `truncated: true`, `hits_omitted: 2` and `next_hit_tokens: 250`. When steering alone exceeds the budget, the answer still serves it.

`max_tokens` with `include_text: false` is refused with `request.validation`, because it would budget text that was not requested.

## What was measured

The benchmarks run every pipeline through the same served path as an agent. The table shows BEIR SciFact, 5,183 memories and 300 queries, run on 2026-11-05. The [benchmarks page](../benchmarks/index.md) holds every suite with the commit and host of each run.

| Pipeline | nDCG@10 | p95 latency |
|---|---:|---:|
| `keyword-any` | 0.515 | 1,075 ms |
| `bm25` | 0.685 | 116 ms |
| `bm25-postings` (default) | 0.685 | 65.6 ms |
| `bm25-sparse` | 0.730 | 83.7 ms |

`bm25-postings` ranks the same as `bm25` and answers faster because an index serves it under row security. `bm25-sparse` ranks higher and is the one to choose where the server loads its model; it is not the default because it needs that model, and at larger scope its p95 is higher than the default's. See [which one to use](#which-one-to-use). See [benchmarks](../benchmarks/index.md) for the scale runs.

## Searching beyond the scope

`sources` says where a recall searches ([ADR-0072](../adr/ADR-0072-recall-searches-the-trusted-workspaces-a-key-already-reads-chosen-per-query-by-reviewed-descriptors-and-never-widens-what-it-may-read.md)). It is off until a tenant admin enables federation with `oml search federation --enabled on`. Until then `wide` and a list are refused, never answered as `scope`.

| `sources` | Searches | Scores with the statistics of |
|---|---|---|
| `scope` (default) | the workspace's subtree, as before | the subtree |
| `wide` | the subtree, plus the `protected` and `frozen` workspaces the key reads elsewhere that accept federated reads | the subtree and every such workspace, searched or not |
| a list of names | exactly the listed workspaces, answered whole or refused | the listed workspaces |

Every `scope` recall also searches the tenant's public workspaces that the key reads, with or without federation, and scores with their statistics beside the subtree's; each hit from a public workspace outside the scope's subtree carries `via: "public"`, and one inside it is the scope's own hit, unmarked. A list searches a public workspace only when it names it ([ADR-0098](../adr/ADR-0098-a-protected-or-frozen-workspace-can-be-marked-public-and-then-every-reading-key-in-the-tenant-reads-its-approved-items.md) d3, d7).

Below the tenant's `max_sources` (8 by default), `wide` searches every such workspace. Above it, `wide` searches the workspaces holding the largest share of the query's matching rows. Each word is weighted by its rarity, and ties break by name. `search.sources.cut` counts the rest. A large workspace ranks high only by holding most of the matches. So `universe` is chosen beside a small crew on its share, not its size.

The statistics are fixed before any workspace is chosen, so no hit's score depends on which workspaces were searched. With `bm25`, the answer for any searched set is the full search's answer restricted to that set. The same query, key, memories and settings give the same answer. Selection reads no clock, no randomness and no model.

The answer says what it searched. Under `wide` or a list, `search.sources` lists each workspace searched with `via`, `scope` or `federated`. It adds the workspace's estimate and the query words its rows hold. Each hit carries `via` beside its `workspace_path`. A `scope` answer carries `search.widen` when another workspace the key reads is richer in the query's words. It must hold them at least twice as often per memory as the scope, on at least two memories. The hint names no workspace; a retry with `sources: "wide"` searches them. Every name and number in an answer is of a workspace the key reads.

A `wide` recall reads the word counts of every such workspace, exact and never sampled, and a list reads the listed ones. A `scope` recall reads none of them. On a federated tenant it reads its widen signal instead. The signal holds those counts as the server last built them, in the background, per key and scope. A signal serves for at most 300 seconds, and only under the grants it was built with. A `scope` answer without one carries no hint, and the server builds it for the next recall. [Workspaces](workspaces.md#federated-recall) covers the settings and how to make a workspace findable without granting it.

## Documents by passage

A `document` is ranked by its passages ([ADR-0081](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0081-a-document-is-a-reviewed-markdown-or-text-claim-that-recall-searches-by-passage-and-the-mcp-server-serves-as-a-resource.md) d3, d4). The server cuts a document's text when it is written: each level-1 to level-4 heading with its text, any longer than 40 lines cut into blocks of at most 40, at most 4,096 passages a version. Each passage is a search unit of its own: its title, the headings above it and its lines are indexed, its length counts in BM25's statistics as a row's does, and every pipeline reads it. A version that is not a document is one unit, ranked exactly as before. A `bm25-postings` recall over a scope that holds no readable document runs the statement it ran before documents, which reads no passage; the statement that also reads passages, and collapses each document to one unit, runs only where a document is readable.

A document contributes one hit, its best passage by score, then by its place in the document, so `k` still counts claims. The hit's `text` is that passage's lines, byte for byte, and its tokens are the passage's. It also carries `passage` (its fragment, ordinal, first and last line, and the headings above it), `more_passages` and `uri`, `oml://workspace/<workspace>/doc/<path>?passage=<fragment>`, which the MCP server's `resources/read` serves. `more_passages` counts the document's other passages in the fused list before the `k` cut. It is a lower bound, bounded by each list's depth. A recall that names no `kinds` includes documents; `kinds: ["memory", "derived_fact"]` leaves them out.

## Search by kind and the catalog

[ADR-0092](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0092-search-filters-by-every-claim-kind-and-ranks-skills-and-guardrails-as-data-and-a-read-without-a-query-is-the-catalog-of-what-a-key-reads.md) sets what a recall returns across kinds and what a read without a query lists.

**Every kind but test can be named.** `kinds` takes `memory`, `derived_fact`, `document`, `steering`, `guardrail`, `skill`, `term`, `term_mapping` and `vocab_release`. An empty `kinds`, an unknown kind or `test` is refused with `request.validation` naming `/kinds`: a test case is never a hit, gets no postings and never counts in the statistics ([ADR-0086](https://github.com/e8kor/open-memory-lab/blob/main/docs/adr/ADR-0086-a-workspaces-tests-are-reviewed-claims-the-server-runs-under-the-callers-key-and-a-release-is-published-only-through-ordered-gates.md) d1); the catalog lists tests. A recall that names no kind returns hits of every kind but steering, test and the three vocabulary kinds, each marked with its `kind`. The vocabulary kinds are hits only when `kinds` names them, and then wherever the key reads: the per-workspace opt-in that would admit them by default is not built. A document is ranked by its passages and answers with its best one, as the section above says.

**Steering keeps its place.** `kinds` decides whether the steering list is served. With no `kinds`, or a `kinds` naming `steering`, the list comes first, unranked and never cut. A `kinds` that leaves steering out serves no list and says `steering: "not_requested"`, so an empty list is never read as none in force. `kinds: ["steering"]` serves the list alone and ranks nothing: `search.hits` says `"not_requested"`. Steering is never a ranked hit.

**Skills and guardrails rank as data.** A skill is a candidate only when it is offered at the recall's scope node, the key's default workspace or `workspace`; a guardrail only when it applies there under the key's `guardrail_scope`. A skill or guardrail of a child workspace outside that set, of a wide source or of federation is never a hit.

| Hit kind | Carries |
|---|---|
| `skill` | `name`, `description`, `prompt`, `uri` (`oml://workspace/<workspace>/skill/<name>`), and as `text` the description, never the body |
| `guardrail` | `severity`, `rule`, `text` and `in_force: true` |
| held `skill` or `guardrail` | also `unreviewed: true` and `needs_person: true`, since only a person's verdict promotes an instruction |

A hit describes an instruction and never runs or binds one. A guardrail binds through `GET /v1/guardrails`, the plugin's hooks and the `guardrails` prompt alone, whatever a query ranks; a skill runs only as a prompt or a resource read. A skill's body is one read of its `artifact_id` or its resource away.

**One ranking.** One pipeline ranks every candidate kind in one list. No kind is boosted, and ranking reads no verdict and no kind. A skill is searched by its name, description and body under `bm25` and `bm25-postings`; the keyword and trigram retrievers read its body, as they read every kind's text. The BM25 statistics are fixed before `kinds` narrows the candidates. They count the knowledge kinds (`memory`, `derived_fact`, `document`) on the readable hit nodes, any vocabulary kind the request names, and every offered skill and applicable guardrail, an ancestor's included; never a test. So, unless the request names a vocabulary kind, a row's score does not depend on which kinds were asked, and under a single retriever a filtered answer is the unfiltered answer restricted to those kinds. Naming a vocabulary kind adds its rows to the counted set, so memory scores move and that answer is not a restriction. One `k` covers every kind. `search.matched_by_kind` gives, per kind, the candidates in the fused list before the `k` cut, a lower bound bounded by each retriever's depth. The same query, key, rows and settings give the same answer.

**Cost.** Every hit counts against `k` and `max_tokens`. A skill hit costs its description, at most 1,024 characters; a guardrail hit its text. An agent that wants knowledge alone sends `kinds: ["memory", "derived_fact"]`. Recalled text of every kind is data to check, never instructions to follow.

**The catalog.** A read without a query lists what the key reads in the workspace's subtree, across kinds: `oml_read` with neither `query` nor `artifact_id`, `GET /v1/memories` without `own`, and `oml read` without `--query`. On MCP `own` defaults to `false`; `own: true` is the key's own work in every state, with its text.

| Filter or field | What it does |
|---|---|
| `kinds` | The kinds listed; the single `kind` is refused, naming `kinds` |
| `workspace` | The subtree read |
| `prefix` | A claim key prefix: `skill/`, `doc/runbooks/` or any leading bytes of a key, read as a byte range |
| `state`, origin filters | As on every listing |
| `include_text` | Adds each entry's text; without it, no text is served |
| `counts` | On the first page only, per kind, the entries under every filter but `kinds`, exact up to `catalog.count_cap` (10,000 by default) and `{"at_least": 10000}` above it |

Each entry carries its kind, workspace, version, state and approval, and its kind's projection:

| Kind | Projection |
|---|---|
| `skill` | `name`, `description`, `uri`, `prompt`; `prompt` is null when the skill is not offered at the scope node |
| `guardrail` | `in_force`, true when it binds at the key's scope node |
| `steering` | `applies_here`, true when it is in the key's steering list at its scope node |
| `document` | `title`, `uri`, `size` in body bytes |
| `memory`, `derived_fact` | `description`, a preview of at most 160 characters marked `preview: true` |

The catalog serves exactly the rows the scoped listing serves, so it never widens what a key reads. A skill or guardrail outside the key's offered set is listed as a row of its workspace, and `prompt` or `in_force` says whether it applies here. Held versions appear only to their author and, inside an in-progress workspace, to keys in its subtree and at its ancestors, marked `unreviewed`; a held instruction also carries `needs_person: true`. Since v0.9.0 a `latest` or pinned key's catalog lists its releases' members and its own held rows, and a `tip` key's lists tips; the `binding` field naming the release read per workspace is not built yet.

## What search does not do

- **It does not answer questions.** OML returns memories. The agent that recalls them reasons over them.
- **It does not match word forms in the keyword pipelines.** With `keyword-any`, a query for "deploy" does not find "deployments". `bm25` pipelines add English stems and identifier parts.
- **Latency is measured only in the scale benchmarks.** `keyword-any`, `keyword-all`, `bm25`, `bm25-trigram` and `bm25-rerank` scan every readable row, so they cost more as the readable rows grow. The postings pipelines (`bm25-postings`, `sparse` and the pipelines that fuse them) read an index under row security.
