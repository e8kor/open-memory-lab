---
status: Stable
verified: 2026-11-06
answers: "which Prometheus metrics the OML server and the lake writer emit, their types, labels and what each counts"
---

# Metrics

The lead serves these metrics on a second listener, and the lake writer serves its own. To turn them on, see [Monitor an OML server](../operations/observability.md).

Every name starts with `oml_`. Counters end in `_total` in the scrape. Every label value comes from a closed set. No label carries a tenant, a key, a principal, an address or a query.

Histograms use bucket bounds that start at 1 ms and double sixteen times, to 32.768 s. `oml_review_wait_seconds` starts at one minute and doubles to about 23 days.

## Lead (`server.metrics_listen`)

### Requests

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_handler_panics_total` | counter | none | Requests whose handler panicked and were answered `500 system.internal` with `details.reason` `handler_panic` by the panic guard inside the traffic layer; the lead's log carries one `handler_panic` line per panic with its request id and text, and the worker serves the next request. Every one is a defect; doctor's `handlers` line warns on any. |
| `oml_http_request_duration_seconds` | histogram | `route`, `status` | API requests. `route` is the matched route template or `unmatched`. Probes answered `200` are not counted. |
| `oml_mcp_call_duration_seconds` | histogram | `tool`, `mode`, `outcome` | Calls on `/mcp`. `outcome` is `result`, `tool_error` or `rpc_error`. `mode` is empty for a tool without modes. |
| `oml_idempotency_replays_total` | counter | none | Responses that carried `Idempotency-Replay: true`. |
| `oml_idempotency_conflicts_total` | counter | none | Requests refused in the idempotency error family. |
| `oml_idempotency_unsettled_total` | counter | none | Web console acts and key issues (`POST /v2/keys`, `POST /v2/keys/{key}/connect-codes`) that left their `Idempotency-Key` claimed and unrecorded: the act committed and its outcome could not be written, a step after its commit failed, it stopped mid-act, or a refused act's claim could not be released. A resubmission under that key answers `409 idempotency.in_progress` and acts nothing. The lead's log carries one `idempotency_unsettled` line per act, naming the act, the key id and the claim id; doctor's `handlers` line warns on any. |
| `oml_usage_recall_counts_lost_total` | counter | none | Recall counts the usage meter lost: dropped by its full queue, refused by the store, or left unwritten by a stop. The month's `recalls` meter reads low by them. No account is a label. |
| `oml_oauth_token_requests_total` | counter | `grant_type`, `outcome` | `POST /oauth/token` calls by RFC outcome. A rise in `invalid_grant` on `refresh_token` means lost refresh answers or stolen tokens. |
| `oml_web_exchanges_failed_total` | counter | `provider`, `reason` | Failed Google or GitHub sign-in exchanges. |

### Review and workspaces

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_review_wait_seconds` | histogram | `verdict` | Time from a memory's submission to its verdict. The count by `verdict` gives the rejection rate. |
| `oml_review_bulk_items_total` | counter | `outcome` | Items in bulk verdicts: `approved`, `rejected` or `skipped`. |
| `oml_memories_withdrawn_total` | counter | none | Held versions their author withdrew ([ADR-0083](../adr/ADR-0083-the-memories-page-is-one-cockpit-with-approved-to-review-and-submitted-views-and-held-rows-never-appear-as-approved.md) d13). A replayed withdrawal is not counted again. |
| `oml_recall_unreviewed_hits_total` | counter | none | Recall hits labeled `unreviewed`. |
| `oml_workspace_mode_changes_total` | counter | `mode` | Workspace modes set by a person's key. `standard` on an in-progress root is its commit. |
| `oml_recall_sources_total` | counter | `mode` | Recalls that searched beyond their scope, by `sources` mode: `wide` or `list` ([ADR-0072](../adr/ADR-0072-recall-searches-the-trusted-workspaces-a-key-already-reads-chosen-per-query-by-reviewed-descriptors-and-never-widens-what-it-may-read.md)). |
| `oml_recall_federated_hits_total` | counter | none | Recall hits served from a federated source, outside the recall's scope. |
| `oml_binding_fallback_total` | counter | none | Release-bound requests served the promoted tip, once a request however many times it resolves its binding (a recall resolves its hits and its skill offer), marked `binding_fallback: tip`, because a workspace they read has no published release ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md) d12, D2). |
| `oml_binding_refused_total` | counter | none | Release-bound reads refused `release.none_published` (ADR-0085 D2). |
| `oml_binding_reviewer_tip_total` | counter | none | Reads by a person's key at `latest` or a pin served a workspace's tip because the person is an admin person or reviews it, marked `binding_fallback: tip`; counted apart from `oml_binding_fallback_total`, since nothing fell back (ADR-0085 R1 of 2026-12-01). |
| `oml_release_read_join_seconds` | histogram | none | The read of a release-bound request's members and their admin-fix overlay, per read that served a release (ADR-0085 d12). |
| `oml_curation_acts_total` | counter | `act` | Acts by curator keys inside in-progress workspaces: `reject`, `retire`, `flag` or `write`. |
| `oml_source_checks_total` | counter | `outcome` | Source checks recorded: `fresh`, `equivalent`, `moved`, `changed` or `removed`. |
| `oml_scan_findings_total` | counter | `class`, `rule`, `action` | Scan findings since start. `action` is `veto` or `hold`. Counts only, never a matched value. |

### Writes

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_remember_duplicates_total` | counter | `relation` | Writes whose text a served memory in the workspace already holds (`same_text`) or does not (`none`). |
| `oml_remember_similar_total` | counter | `relation`, `on_similar` | Writes the similar check ran for. `relation` is `none`, `same_text` or `near_copy`. `on_similar` is `hold` or `refuse`. |
| `oml_remember_similar_duration_seconds` | histogram | none | Time of the similar check. |

### Recall

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_recalls_total` | counter | `pipeline`, `fallback`, `access` | Recalls by the search pipeline that ranked them. `fallback` marks a `match=all` recall that fell back to any word. `access` says whether postings or a scan answered. |
| `oml_recall_answers_total` | counter | `pipeline`, `result` | Recall answers: `hits`, `empty`, or `below_floor` when the relevance floor withheld a row. |
| `oml_recall_duration_seconds` | histogram | `pipeline` | Time the app spent answering a recall. |
| `oml_recall_stage_duration_seconds` | histogram | `pipeline`, `stage` | Time in each stage: `scope`, `retrieve_<retriever>`, `fuse`, `rerank`, `suggest`, `hydrate`, `cut`. Only the stages a served pipeline runs have series. |
| `oml_recall_hits_by_origin_total` | counter | `origin_kind` | Recall hits by the origin kind of the version. |
| `oml_reranks_total` | counter | `outcome`, `reason` | Reranking stages: `applied` or `skipped`, with the reason `none`, `busy`, `timeout` or `failed`. |
| `oml_sparse_encoded_total` | counter | `outcome` | Versions the learned sparse encoder wrote postings for, failed on, or parked as dead letters. |
| `oml_sparse_backlog` | gauge | none | Versions waiting for the sparse encoder, across the deployment. |
| `oml_upload_refusals_total` | counter | `code` | Upload requests refused, by `upload.*` code. |
| `oml_upload_sessions` | gauge | `state` | Upload sessions at the last sweep, by state, across the deployment. |
| `oml_upload_unbound_bytes` | gauge | none | Declared bytes of the open and unbound upload sessions at the last sweep. |
| `oml_upload_stored_bytes` | gauge | none | Bytes the object store held under `uploads/` at the last sweep. |
| `oml_upload_unswept` | gauge | none | Upload sessions whose key is shredded and whose parts remain, at the last sweep. |
| `oml_upload_staging_stale` | gauge | none | Bound upload sessions whose key is still set 24 hours after binding, at the last sweep. |
| `oml_upload_sweep_failures_total` | counter | none | Upload sweep steps that failed since start; the next sweep, 5 minutes on, retries. |
| `oml_upload_store_unavailable` | gauge | `reason` | 1 while the object store at `storage.url` cannot be opened, by the kind of failure: `permission_denied`, `read_only`, `not_a_directory`, `not_found`, `full` or `other`; no series while it opens. The log's `upload_store_unavailable` names the path and the error. |
| `oml_import_refusals_total` | counter | `code` | `POST /v2/imports` refused, by code: a `bundle.*` or `import.*` code, or another the route answered. |
| `oml_import_versions_total` | counter | `outcome` | Claim keys finished imports planned, by outcome: `new`, `changed`, `removed`, `unchanged`, `equivalent`, `conflict` or `refused`. |
| `oml_imports` | gauge | `state` | Imports at the last sweep, by state (`running`, `done`, `failed`), across the deployment. A `running` one stopped with the server. |
| `oml_imports_allow_older` | gauge | none | Imports that admitted an older bundle under `allow_older`, at the last sweep. |
| `oml_imports_stopped` | gauge | none | Imports running for more than an hour that the server is not running, at the last sweep; the sweep ends each `failed`. |
| `oml_imports_unprovenanced` | gauge | none | Versions carrying an import's idempotency key and no `import_provenance`, at the last sweep. |
| `oml_imports_erasure_notices` | gauge | none | Open import erasure notices, each naming an imported version whose source was erased, at the last sweep ([ADR-0084](../adr/ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md) d13). Since v0.9.0. |
| `oml_export_refusals_total` | counter | `code` | `POST /v2/workspaces/{workspace}/exports` refused, by code: `export.busy` (one export per tenant runs), `export.too_large` (a bundle over `uploads.max_bytes`) or another the route answered; `oml doctor` names them under `exports` ([ADR-0084](../adr/ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md) I13). |
| `oml_exports_total` | counter | none | Workspace bundles served by `POST /v2/workspaces/{workspace}/exports`, each journalled as `workspace.exported` ([ADR-0084](../adr/ADR-0084-a-workspace-moves-between-servers-as-a-signed-bundle-that-lands-held-or-in-progress-and-is-reviewed-again-unless-its-source-server-is-pinned.md) d15). |
| `oml_admin_reads_total` | counter | none | Admin reads of claim text served, each journalled as `memory.admin_read` under an investigation ([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md) d10, d15). |
| `oml_admin_fixes_total` | counter | `act`, `loosens_guardrail` | Admin fixes committed, by act (`demote`, `edit`, `retire`, `erase`) and whether each loosens a guardrail (`true`, `false`) ([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md) d6, d15). |
| `oml_admin_fixes_unconfirmed` | gauge | none | Admin fixes no person has confirmed or reverted, across the deployment, at the last upload sweep ([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md) d15). |
| `oml_fix_sweep_failures_total` | counter | none | Tenant reads of the fix and binding gauges that failed at an upload sweep since start; that sweep's `oml_admin_fixes_unconfirmed`, `oml_admin_fix_oldest_unconfirmed_seconds` and `oml_key_bindings` leave the tenant out, the lead logs `fix_sweep_failed` with the tenant and the reason, and the next sweep retries. |
| `oml_key_bindings` | gauge | `binding` | Live reading keys by binding, `tip`, `latest` or `pin`, across the deployment, at the last upload sweep ([ADR-0085](../adr/ADR-0085-a-workspace-publishes-immutable-releases-that-one-person-cuts-and-another-ratifies-and-each-key-binds-to-the-tip-the-latest-release-or-a-pinned-one.md) d12). |
| `oml_admin_fix_oldest_unconfirmed_seconds` | gauge | none | The age of the oldest unconfirmed admin fix, 0 with none, at the last upload sweep ([ADR-0089](../adr/ADR-0089-an-admin-fixes-a-production-workspace-at-once-by-a-marked-break-glass-act-that-a-person-confirms-or-reverts-afterwards.md) d15). |
| `oml_memories_unrecalled` | gauge | `promoted_for` | Served memories no recall in the last 30 days returned, by time since approval (`7d`, `30d`, `90d`, `older`). Refreshed every 10 minutes. |

### Recall telemetry

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_recall_outcomes_total` | counter | `label` | What a recall's reader did next: `get`, `derived`, `superseded`, `feedback_useful`, `feedback_not_useful`, `requery` or `no_use`. |
| `oml_recall_events_total` | counter | `outcome` | Recall events `written`, or dropped as `dropped_queue_full`, `dropped_store_error` or `dropped_no_partition`. A drop never changes a recall's answer. |
| `oml_recall_labels_dropped_total` | counter | `reason` | Labels not stored: `rate_limited`, `queue_full` or `store_error`. |
| `oml_telemetry_queue_depth` | gauge | none | Items waiting for the telemetry writer. |
| `oml_labeller_lag_seconds` | gauge | none | Seconds since the labeller's last completed pass. |
| `oml_telemetry_purge_overdue` | gauge | none | Tenants holding telemetry rows older than 30 days and a minute. |

## Lake writer (`OML_LAKE_METRICS_ADDR`)

The writer listens on `127.0.0.1:9466` by default. See [the lake](../operations/lake.md).

| Metric | Type | Labels | Counts |
|---|---|---|---|
| `oml_lake_frontier_seq` | gauge | none | The outbox sequence the lake has applied through. |
| `oml_lake_horizon_seq` | gauge | none | The outbox sequence of the stable prefix at the last cut. |
| `oml_lake_lag_rows` | gauge | none | Outbox sequences past the frontier. |
| `oml_lake_lag_seconds` | gauge | none | Age of the oldest outbox row past the frontier. |
| `oml_lake_batches_total` | counter | none | Batches committed. |
| `oml_lake_rows_total` | counter | `table` | Rows committed. |
| `oml_lake_commit_failures_total` | counter | `table` | Failed lake commits. |
| `oml_lake_dead_letters_total` | counter | none | Outbox rows a table skipped. |
| `oml_lake_maintenance_runs_total` | counter | `job`, `result` | Maintenance runs. |
| `oml_lake_maintenance_files_total` | counter | `kind` | Files compacted, written and vacuumed. |
| `oml_lake_batch_millis` | gauge | none | Wall time of the last batch, in milliseconds. |
