# open-memory-lab-sdk — the TypeScript client

A client for the Open Memory Lab HTTP API: types generated from
[`docs/api/openapi.yaml`](https://e8kor.github.io/open-memory-lab/api/openapi.yaml) by a pinned `openapi-typescript`,
`openapi-fetch` typed by them, and a thin hand-written wrapper. What the wrapper covers, the pins
and the regeneration rule are decided in [docs/engineering/sdks.md](https://e8kor.github.io/open-memory-lab/engineering/sdks/).

From v0.8.3 the client speaks the renamed API (ADR-0091): the `/v2/workspaces` paths and
`Workspace…` schemas, the role `reviewer`, the statuses `protected` and `frozen`, and `used_by`
with `person`. Code written against a v0.7 client that names a workarea type, the `dreamer` role
or `held_by` does not compile against it, and a v0.7 client does not work against a v0.8.3
server: upgrade the client before the server.

From v0.8.4 the role `writer` is gone (ADR-0093): a key that recalls and writes is a
`contributor`, one that writes without recall is a `submitter`, and the grant role that
confers writing is `submitter`. Recall and write work across v0.8.3 and v0.8.4, but a v0.8.4
server refuses the former role from a v0.8.3 client and a v0.8.3 server refuses this client's
`contributor`: upgrade the client in the server's window, and issue or list no key until both
run v0.8.4.

Upgrade this SDK with a v0.8.6 server where it bootstraps, issues or links keys (ADR-0097 d7,
d21, d26). Against v0.8.6, a `POST /v2/bootstrap/claim` without `person` and `email`, which the
v0.8.5 types leave optional, and a `POST /v2/keys/{key}/link`, whose v0.8.5 `KeyLinkRequest` has
no `reason` field, are refused `request.validation`. Its types do not name the `admin_act` an issuance now carries: outside
`sole_admin` an admin issuance answers 201 with `admin_act.state: pending_confirmation`, and the
key authenticates nothing until a second admin person confirms it. Write, read and review calls
work across the two.

Node 24 or later. Each release attaches an npm tarball to its GitHub release; install it from the
file, or build from a checkout of the repository, then install from that directory:

```sh
npm install ./open-memory-lab-sdk-X.Y.Z.tgz      # the tarball from a release's files
cd sdks/typescript && npm ci && npm run build
cd /your/project && npm install /path/to/open-memory-lab/sdks/typescript
```

The package is named `open-memory-lab-sdk` on npm. It is not published there yet; until it is, install from a file or a checkout as above.

```ts
import { OmlClient } from "open-memory-lab-sdk";

// One pair: url and apiKey, else OML_URL and OML_API_KEY; one set alone is refused.
const oml = new OmlClient();
const written = await oml.write({ text: "The canary stage must drain before the next one starts." });
console.log(written.value.state); // held: invisible to other keys until a reviewer's verdict
console.log(written.value.claim_key); // derived by the server when none is sent
console.log(written.idempotencyKey); // the key every retry of this call sent

const { hits } = await oml.read({ query: "canary stage", include_unreviewed: true });
for (const hit of hits) console.log(hit.memory.state, hit.memory.text);

const memory = await oml.read({ artifact_id: written.value.artifact_id }); // own row, any state
console.log(memory.state, memory.text);

// replaces must name the served tip, so a reviewer's approve promotes the version first:
// superseding it while it is held rejects with SubmissionError (submission.tip_conflict).
await oml.write({ text: "Drain, then wait five minutes.", replaces: memory.artifact_id });

for await (const row of oml.memories({ limit: 50 })) {
  console.log(row.artifact_id, row.kind); // the catalog the key reads; follows next_cursor to the end
}
```

Seven verbs: `write`, `read`, `workspace`, `events`, `reviewNext`, `approve` and `reject`.
`write`'s fields choose a submission or, with `replaces`, a supersession; `read`'s fields choose
a fetch (`artifact_id`), a recall (`query`) or the listing (neither), as `oml_write` and
`oml_read` do. Every refusal rejects with `ApiError` carrying the envelope of
[errors.md](https://e8kor.github.io/open-memory-lab/api/errors/) — `code`, `message`, `rule`, `retryable`, `details`,
`requestId` — and `status`, as the subclass of the code's family; a field outside its mode is
refused the same way before anything is sent.

`src/generated/schema.ts` is generated and never edited by hand; `python3 scripts/generate_sdks.py`
regenerates it. The tests run against a real `oml-server-lead` on a throwaway database
(`test/harness.ts` names the environment they read), on Node 24. The harness mints an owner
and a serving role for that database, so its admin URL names a superuser that can mint roles;
under a role that cannot, the server tests skip with `did not run: <role> cannot create roles`:

```sh
cd sdks/typescript && npm ci && npm run check && npm test
```
