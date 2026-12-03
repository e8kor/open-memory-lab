<!--
id: engineering/numbers
tier: engineering
status: process register
answers: which ADR and migration numbers are used or reserved, and by which branch
-->

# Number registry

Every ADR and migration number is used on main or reserved by one branch. Reserve a
number before writing the file or row that uses it:

```sh
python scripts/reserve_number.py adr --branch <branch> --title "<the decision, one sentence>"
git add docs/NUMBERS.md && git commit -m "chore: reserve ADR-nnnn" && git push
```

`scripts/check_numbers.py` fails a pull request that introduces a number the registry assigns
to another branch, or does not list. A reservation pushed on any unmerged remote branch holds its
number, whether or not the branch has a pull request yet; delete a dead branch to release its
numbers. `python scripts/reserve_number.py --rebuild` rescans main and the unmerged remote
branches and keeps the reservations. A number listed for two branches is a collision: the
branch that reserved later renumbers.

| kind | number | branch | PR | title | state |
|---|---|---|---|---|---|
| adr | 0001 | `main` |  | the constitution | used |
| adr | 0002 | `main` |  | postgresql system of record | used |
| adr | 0003 | `main` |  | delta lake derived lakehouse | used |
| adr | 0004 | `main` |  | bodies and attachments | used |
| adr | 0005 | `main` |  | erasure by crypto shredding | used |
| adr | 0006 | `main` |  | pure rust | used |
| adr | 0007 | `main` |  | tenancy first class | used |
| adr | 0008 | `main` |  | workspace algebra | used |
| adr | 0009 | `main` |  | status ladder | used |
| adr | 0010 | `main` |  | roles and keys | used |
| adr | 0011 | `main` |  | simulations | used |
| adr | 0012 | `main` |  | admission and review | used |
| adr | 0013 | `main` |  | reads served from postgres | used |
| adr | 0014 | `main` |  | http api and mcp facade | used |
| adr | 0015 | `main` |  | cli administration | used |
| adr | 0016 | `main` |  | kubernetes workloads | used |
| adr | 0017 | `main` |  | reconciliation | used |
| adr | 0018 | `main` |  | the documentation set | used |
| adr | 0019 | `main` |  | hexagonal architecture and plugins | used |
| adr | 0020 | `main` |  | dataset onboarding | used |
| adr | 0021 | `main` |  | ai human ontologies | used |
| adr | 0022 | `main` |  | two ring api | used |
| adr | 0023 | `main` |  | install profiles and cluster mode | used |
| adr | 0024 | `main` |  | performance foundation | used |
| adr | 0025 | `main` |  | the agent only memory surface | used |
| adr | 0026 | `main` |  | names are keys | used |
| adr | 0028 | `main` |  | agent key issuance | used |
| adr | 0029 | `main` |  | session start hook | used |
| adr | 0030 | `main` |  | an in progress workspace serves unreviewed memories inside it and noth | used |
| adr | 0031 | `main` |  | oauth connections by connect code | used |
| adr | 0033 | `main` |  | interim helm chart | used |
| adr | 0034 | `main` |  | the lead serves as a role that owns nothing | used |
| adr | 0037 | `main` |  | a guardrail is a reviewed rule loaded at session start and checked at  | used |
| adr | 0038 | `main` |  | the agent recalls for itself and a failed command recalls only when op | used |
| adr | 0039 | `main` |  | the api rewritten for v0 4 0 | used |
| adr | 0040 | `main` |  | plugin setup in claude code | used |
| adr | 0041 | `main` |  | a quick start in one command per role | used |
| adr | 0042 | `main` |  | every request logs one line under an id the caller may name and metric | used |
| adr | 0043 | `main` |  | what oml releases defaults to the maintainers public server | used |
| adr | 0044 | `main` |  | every user works under a root of their own and universe serves curated | used |
| adr | 0045 | `main` |  | people sign in to a user page and an admin page on the servers own ori | used |
| adr | 0046 | `main` |  | the lifecycle claim edges and the brief ship in v0 5 2 inside user roo | used |
| adr | 0047 | `main` |  | project knowledge and a code skeleton follow the development lifecycle | used |
| adr | 0048 | `main` |  | search improves in stages any word first meaning last each gated on th | used |
| adr | 0049 | `main` |  | search is a pipeline of retrievers behind a port chosen by name and ga | used |
| adr | 0050 | `main` |  | remembering checks what is already held replaces instead of repeating  | used |
| adr | 0051 | `design/ontology-metadata-r2` | #58 | a memory says what it is about in reviewed terms and recall finds it b | open |
| adr | 0052 | `main` |  | text search reads integer postings that row security lets an index ser | used |
| adr | 0053 | `main` |  | reranking is a local cross encoder stage after fusion off by default u | used |
| adr | 0054 | `main` |  | recall is measured by what readers do next and only other readers use  | used |
| adr | 0055 | `main` |  | a person reviews a listed set of held items in one act each item judge | used |
| adr | 0056 | `feat/claim-formats` | #90 | a claim version names its format the signature covers its source and a | open |
| adr | 0056 | `main` |  | a claim version names its format the signature covers its source and a | used |
| adr | 0057 | `main` |  | a memory carries the source anchor its author declares and oml sync ke | used |
| adr | 0058 | `main` |  | the public server runs to stated slos with an error budget and without | used |
| adr | 0059 | `main` |  | a memory states when it is true recall hides what has ended and search | used |
| adr | 0060 | `main` |  | the lake writer drains the outbox it has seals what it materializes an | used |
| adr | 0061 | `main` |  | oml sync reads a rust workspace as one claim per crate and one per mod | used |
| adr | 0062 | `main` |  | oml sync maps a delta lakes tables into anchored claims from the log a | used |
| adr | 0063 | `main` |  | a chat turn becomes memory only when the agent in it writes the fact a | used |
| adr | 0064 | `design/adr-0064-on-main` | #346 | a repositorys knowledge is captured implicitly by git hooks and agent | open |
| adr | 0064 | `main` |  | a repositorys knowledge is captured implicitly by git hooks and agent  | used |
| adr | 0065 | `main` |  | the scan is a versioned compiled in rule set that vetoes leaked keys a | used |
| adr | 0066 | `main` |  | open work is tracked as github issues and the roadmap fr numbers and d | used |
| adr | 0067 | `main` |  | a directory reviewer reaches a demo workspace through a connect code t | used |
| adr | 0068 | `main` |  | anyone signs in and gets a private root under quotas when the operator | used |
| adr | 0069 | `main` |  | oml s design system is the source of truth for every surface | used |
| adr | 0070 | `main` |  | the web console is a client of the public http api in a crate that can | used |
| adr | 0071 | `main` |  | every account is metered by counters the write updates in its own tran | used |
| adr | 0072 | `main` |  | recall searches the trusted workspaces a key already reads chosen per  | used |
| adr | 0073 | `main` |  | a leader signs every write and nodes serve the workspaces placed on th | used |
| adr | 0074 | `main` |  | the scan names a threat class for every finding refuses only what can  | used |
| adr | 0075 | `main` |  | each approved memory is indexed by the questions it answers generated  | used |
| adr | 0076 | `main` |  | releases ship no default server and setup asks for the server or reads | used |
| adr | 0077 | `main` |  | a served memory says when it was approved and by what kind of reviewer | used |
| adr | 0078 | `design/recall-improvement` |  | better recall combines cross-encoder reranking with an optional learned sparse retrieval stage measured against OML's standing eval | reserved |
| adr | 0079 | `main` |  | a key ends on a date and is held to a request rate both set at issuanc | used |
| adr | 0080 | `main` |  | a skill is a reviewed claim the mcp server lists as a prompt and serve | used |
| adr | 0081 | `main` |  | a document is a reviewed markdown or text claim that recall searches b | used |
| adr | 0082 | `main` |  | a person builds and edits a workspaces skills guardrails and documents | used |
| adr | 0083 | `main` |  | the memories page is one cockpit with approved to review and submitted | used |
| adr | 0084 | `main` |  | a workspace moves between servers as a signed bundle that lands held o | used |
| adr | 0085 | `main` |  | a workspace publishes immutable releases that one person cuts and anot | used |
| adr | 0086 | `main` |  | a workspaces tests are reviewed claims the server runs under the calle | used |
| adr | 0087 | `main` |  | an impact report shows under the callers own reads what a candidate re | used |
| adr | 0088 | `main` |  | an imported version counts as reviewed only from a trusted source a te | used |
| adr | 0089 | `main` |  | an admin fixes a production workspace at once by a marked break glass  | used |
| adr | 0090 | `main` |  | the lake is a replayable twin of postgresql that holds every signed ev | used |
| adr | 0091 | `main` |  | workareas become workspaces and the dreamer role becomes reviewer on e | used |
| adr | 0092 | `main` |  | search filters by every claim kind and ranks skills and guardrails as  | used |
| adr | 0093 | `main` |  | contributor and submitter replace writer | used |
| adr | 0094 | `main` |  | a langchain integration rides the python sdk and its store writes only | used |
| adr | 0095 | `main` |  | an agent creates its own child workspaces writes guardrails and propos | used |
| adr | 0096 | `main` |  | a person builds a key in the console with grants inside the own root a | used |
| adr | 0097 | `main` |  | every admin act is one journalled record narrowing takes effect at onc | used |
| adr | 0098 | `main` |  | a protected or frozen workspace can be marked public and then every re | used |
| migration | 0001 | `main` |  | init | used |
| migration | 0002 | `main` |  | poc adapter | used |
| migration | 0003 | `main` |  | lead startup | used |
| migration | 0004 | `main` |  | grants | used |
| migration | 0005 | `main` |  | claim versions | used |
| migration | 0006 | `main` |  | names | used |
| migration | 0007 | `main` |  | role split | used |
| migration | 0008 | `main` |  | tenant keys | used |
| migration | 0009 | `main` |  | memories partitions | used |
| migration | 0012 | `main` |  | connections | used |
| migration | 0013 | `main` |  | oauth clients | used |
| migration | 0014 | `main` |  | user roots | used |
| migration | 0015 | `main` |  | web | used |
| migration | 0016 | `main` |  | guardrails | used |
| migration | 0017 | `main` |  | workarea transitions | used |
| migration | 0018 | `main` |  | claim edges | used |
| migration | 0019 | `main` |  | brief edges | used |
| migration | 0020 | `main` |  | search | used |
| migration | 0021 | `main` |  | search postings | used |
| migration | 0022 | `main` |  | search sparse queue | used |
| migration | 0023 | `main` |  | recall telemetry | used |
| migration | 0024 | `main` |  | review queue order | used |
| migration | 0025 | `main` |  | source anchors | used |
| migration | 0026 | `main` |  | valid time | used |
| migration | 0027 | `main` |  | similar keys | used |
| migration | 0028 | `main` |  | in progress | used |
| migration | 0029 | `main` |  | origin kind | used |
| migration | 0030 | `main` |  | origin kind validate | used |
| migration | 0031 | `main` |  | lake writer | used |
| migration | 0032 | `main` |  | claim formats | used |
| migration | 0033 | `main` |  | claim formats validate | used |
| migration | 0034 | `main` |  | similar keys search text | used |
| migration | 0036 | `feat/implicit-capture` |  | code parent | reserved |
| migration | 0037 | `main` |  | open signup | used |
| migration | 0038 | `main` |  | scanned under | used |
| migration | 0039 | `main` |  | web session credentials | used |
| migration | 0040 | `main` |  | federated recall | used |
| migration | 0041 | `main` |  | as of tips | used |
| migration | 0042 | `main` |  | idempotency claims | used |
| migration | 0043 | `main` |  | scan findings | used |
| migration | 0044 | `main` |  | memory approval | used |
| migration | 0045 | `main` |  | usage metering | used |
| migration | 0046 | `main` |  | key limits | used |
| migration | 0047 | `main` |  | workspace rename | used |
| migration | 0048 | `feat/claim-kinds-and-withdrawn` | #438 | claim kinds and withdrawn | open |
| migration | 0048 | `main` |  | claim kinds and withdrawn | used |
| migration | 0049 | `feat/claim-kinds-and-withdrawn` | #438 | claim kinds validate | open |
| migration | 0049 | `main` |  | claim kinds validate | used |
| migration | 0050 | `feat/linked-tenant-keys` | #447 | linked tenant keys (ADR-0085 d16) | open |
| migration | 0050 | `main` |  | linked tenant keys | used |
| migration | 0051 | `feat/linked-tenant-keys` | #447 | validate the linked tenant key check | open |
| migration | 0051 | `main` |  | linked tenant keys validate | used |
| migration | 0052 | `main` |  | release stranded lane claims | used |
| migration | 0053 | `main` |  | upload sessions | used |
| migration | 0054 | `main` |  | workspace export policy | used |
| migration | 0055 | `main` |  | workspace imports | used |
| migration | 0056 | `main` |  | serving role destroys erased keys | used |
| migration | 0057 | `main` |  | artifact keys guard | used |
| migration | 0058 | `main` |  | valid until before supersession | used |
| migration | 0059 | `main` |  | document passages search | used |
| migration | 0060 | `main` |  | document passages served index | used |
| migration | 0061 | `main` |  | memories author person | used |
| migration | 0062 | `main` |  | search every hit kind | used |
| migration | 0063 | `main` |  | admin investigations | used |
| migration | 0064 | `main` |  | admin fixes | used |
| migration | 0065 | `main` |  | session key account | used |
| migration | 0066 | `main` |  | contributor and submitter | used |
| migration | 0067 | `main` |  | workspaces meter | used |
| migration | 0068 | `main` |  | imports by importer | used |
| migration | 0069 | `main` |  | key previous hashes | used |
| migration | 0070 | `main` |  | admin acts | used |
| migration | 0071 | `main` |  | grant create flag | used |
| migration | 0072 | `main` |  | workspaces public | used |
| migration | 0073 | `main` |  | admin act undo | used |
| migration | 0074 | `bulk086/integrate` | #527 | admin read counts notices and host verbs | open |
| migration | 0074 | `main` |  | admin read counts notices and host verbs | used |
| migration | 0075 | `main` |  | confirm reason issuer person maintenance and operator | used |
| migration | 0076 | `main` |  | key authentications and operator recoveries | used |
| migration | 0077 | `main` |  | admin backfill under each tenant | used |
| migration | 0078 | `main` |  | sole admin replayed from the admin entry events | used |
| migration | 0079 | `main` |  | sole admin replayed again with sign ups and unseen changes | used |
| migration | 0080 | `bulk090/integrate` |  | releases, release members and withdrawals (L-A; ADR-0085 d1-d4, d9; #414) | reserved |
| migration | 0081 | `bulk090/integrate` |  | key bindings, the release member index and recall_events.release_id (L-B; ADR-0085 d5-d7; #415) | reserved |
| migration | 0082 | `bulk090/integrate` |  | test runs and the test_runs meter (L-D; ADR-0086 d1-d5; #419) | reserved |
| migration | 0083 | `bulk090/integrate` |  | release gates, recorded against the manifest digest (L-A; ADR-0086 d6; #420) | reserved |
| migration | 0084 | `bulk090/integrate` |  | impact report cache, gate lists and running gate records (L-D; ADR-0087; ADR-0086 d6; #421, #420) | reserved |
| migration | 0085 | `bulk090/integrate` |  | import erasure notices (L-C; ADR-0084 d13; #470) | reserved |
| migration | 0086 | `bulk090/integrate` |  | a same-server copy's import row has no upload (L-E; ADR-0084 d14, C1; #471) | reserved |
| migration | 0087 | `bulk090/integrate` |  | an import rollback's member fixes and their held marks (L-E; ADR-0089 d2, decision 7; #472) | reserved |
| migration | 0088 | `bulk090/integrate` |  | an import's ledger and imported keys are per source workspace (fix round; ADR-0084 d8, d14; imports-1) | reserved |
| migration | 0089 | `bulk090/integrate` |  | a pending gate-list proposal or ladder move ends withdrawn or rejected (fix round; ADR-0086 F1-1; gates-6) | reserved |
| migration | 0090 | `bulk091/integrate` | #531 | server heartbeat days, recovery's coverage (B1a; ADR-0097 d19, answer 35) | reserved |
| migration | 0091 | `bulk091/integrate` |  | reserved for v0.9.1 admin acts lane B1a, second | reserved |
| migration | 0092 | `bulk091/integrate` |  | recall_events.kind: an MCP resources/read is logged as kind resource_read (#479) | reserved |
| migration | 0093 | `bulk091/integrate` |  | reserved for v0.9.1 recall and bindings lane B2, second | reserved |
| migration | 0094 | `bulk091/integrate` |  | reserved for v0.9.1 review lane B3 | reserved |
| migration | 0095 | `bulk091/integrate` |  | reserved for v0.9.1 review lane B3, second | reserved |
| migration | 0096 | `bulk091/integrate` |  | reserved for v0.9.1 hygiene lane B4 | reserved |
| migration | 0097 | `bulk091/integrate` |  | reserved for v0.9.1 console lane B1b | reserved |
