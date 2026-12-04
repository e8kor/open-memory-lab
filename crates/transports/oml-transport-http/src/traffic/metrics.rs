//! The request metrics v0.4.1 builds, served on a listener of their own
//! (ADR-0042 d11, d12). Every label is from a closed set and none carries
//! a tenant, a name, a principal or an address.

use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use std::sync::atomic::AtomicU64;

use oml_app::ports::TelemetryMeter;
use prometheus_client::registry::Registry;

use std::sync::Arc;

/// The histograms' bounds: 1 ms doubling to 32.768 s, sixteen buckets and
/// `+Inf`. The instrument's resolution, not a target (ADR-0042 d12).
fn histogram() -> Histogram {
    Histogram::new(exponential_buckets(0.001, 2.0, 16))
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct HttpLabels {
    route: String,
    status: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct McpLabels {
    tool: String,
    mode: String,
    outcome: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RecallLabels {
    pipeline: String,
    fallback: String,
    access: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RerankLabels {
    outcome: String,
    reason: String,
}

/// The review wait's bounds: one minute doubling fifteen times, to about
/// 22.8 days, and `+Inf` (ADR-0054 d1).
fn review_histogram() -> Histogram {
    Histogram::new(exponential_buckets(60.0, 2.0, 16))
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OriginLabels {
    origin_kind: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct AnswerLabels {
    pipeline: String,
    result: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct PipelineLabels {
    pipeline: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct StageLabels {
    pipeline: String,
    stage: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct SimilarLabels {
    relation: String,
    on_similar: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct LabelLabels {
    label: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OutcomeLabels {
    outcome: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ReasonLabels {
    reason: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct RelationLabels {
    relation: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ModeLabels {
    mode: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ActLabels {
    act: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct FixLabels {
    act: String,
    loosens_guardrail: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct BindingLabels {
    binding: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct WithdrawalLabels {
    loosens_guardrail: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct VerdictLabels {
    verdict: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct AgeLabels {
    promoted_for: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct QuotaLabels {
    quota: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct WebFailureLabels {
    provider: String,
    reason: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct SparseLabels {
    outcome: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct CodeLabels {
    code: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct StateLabels {
    state: String,
}

/// One upload sweep's totals over every tenant, for the `uploads` doctor
/// line (ADR-0004 d3, as amended 2026-11-17). No tenant label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadTotals {
    /// Sessions by state, by the state's spelling.
    pub by_state: std::collections::BTreeMap<String, u64>,
    /// Declared bytes of the open and unbound sessions.
    pub unbound_bytes: u64,
    /// Bytes the object store holds under `uploads/`.
    pub stored_bytes: u64,
    /// Sessions whose key is gone and whose objects remain.
    pub unswept: u64,
    /// Bound sessions whose key is still set 24 hours after binding.
    pub staging_stale: u64,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct BulkLabels {
    outcome: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct TokenLabels {
    grant_type: String,
    outcome: String,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq, EncodeLabelSet)]
struct ScanLabels {
    class: String,
    rule: String,
    action: String,
}

/// Where the scan findings come from: the composition's rule set, read at
/// each scrape (ADR-0065 d11). Counts by class, rule and action, nothing
/// else.
pub type ScanCounts = fn() -> Vec<(&'static str, &'static str, &'static str, u64)>;

/// The four families (ADR-0042 d12).
#[derive(Debug)]
pub struct Metrics {
    registry: Registry,
    http: Family<HttpLabels, Histogram, fn() -> Histogram>,
    mcp: Family<McpLabels, Histogram, fn() -> Histogram>,
    replays: Counter,
    conflicts: Counter,
    oauth_tokens: Family<TokenLabels, Counter>,
    recalls: Family<RecallLabels, Counter>,
    reranks: Family<RerankLabels, Counter>,
    bulk_items: Family<BulkLabels, Counter>,
    unreviewed_hits: Counter,
    recall_sources: Family<ModeLabels, Counter>,
    federated_hits: Counter,
    /// Release-bound reads served the tip, and refused
    /// `release.none_published`; the release members' read (ADR-0085 d12,
    /// D2).
    binding_fallbacks: Counter,
    binding_refusals: Counter,
    /// Person's keys' tip reads under R1(a), no D2 fallback (ADR-0085 R1
    /// of 2026-12-01; finding r2-new-5).
    binding_reviewer_tips: Counter,
    release_read_join: Histogram,
    handler_panics: Counter,
    idempotency_unsettled: Counter,
    recall_counts_lost: Counter,
    mode_changes: Family<ModeLabels, Counter>,
    curation_acts: Family<ActLabels, Counter>,
    source_checks: Family<BulkLabels, Counter>,
    memories_withdrawn: Counter,
    web_failures: Family<WebFailureLabels, Counter>,
    quota_refusals: Family<QuotaLabels, Counter>,
    quality: Quality,
    sparse_encoded: Family<SparseLabels, Counter>,
    sparse_backlog: Gauge,
    upload_refusals: Family<CodeLabels, Counter>,
    upload_sessions: Family<StateLabels, Gauge>,
    upload_unbound_bytes: Gauge,
    upload_stored_bytes: Gauge,
    upload_unswept: Gauge,
    upload_staging_stale: Gauge,
    upload_sweep_failures: Counter,
    fix_sweep_failures: Counter,
    upload_store_unavailable: Family<ReasonLabels, Gauge>,
    import_refusals: Family<CodeLabels, Counter>,
    export_refusals: Family<CodeLabels, Counter>,
    import_versions: Family<OutcomeLabels, Counter>,
    imports: Family<StateLabels, Gauge>,
    imports_allow_older: Gauge,
    imports_stopped: Gauge,
    imports_unprovenanced: Gauge,
    imports_erasure_notices: Gauge,
    exports: Counter,
    admin_reads: Counter,
    admin_fixes: Family<FixLabels, Counter>,
    release_withdrawals: Family<WithdrawalLabels, Counter>,
    key_bindings: Family<BindingLabels, Gauge>,
    admin_fixes_unconfirmed: Gauge,
    admin_fix_oldest_unconfirmed: Gauge,
    scan_findings: Family<ScanLabels, Counter>,
    scan_counts: std::sync::OnceLock<ScanCounts>,
    scan_refresh: std::sync::Mutex<()>,
}

/// The recall and remember quality families (ADR-0054 d1, as accepted):
/// aggregates only, every label from a closed set, no tenant.
#[derive(Debug)]
struct Quality {
    answers: Family<AnswerLabels, Counter>,
    durations: Family<PipelineLabels, Histogram, fn() -> Histogram>,
    outcomes: Family<LabelLabels, Counter>,
    events: Family<OutcomeLabels, Counter>,
    labels_dropped: Family<ReasonLabels, Counter>,
    duplicates: Family<RelationLabels, Counter>,
    review_wait: Family<VerdictLabels, Histogram, fn() -> Histogram>,
    queue_depth: Gauge,
    lag: Gauge<f64, AtomicU64>,
    purge_overdue: Gauge,
    unrecalled: Family<AgeLabels, Gauge>,
    origins: Family<OriginLabels, Counter>,
    stages: Family<StageLabels, Histogram, fn() -> Histogram>,
    similar: Family<SimilarLabels, Counter>,
    similar_duration: Histogram,
}

impl Quality {
    fn register(registry: &mut Registry) -> Self {
        let q = Self {
            answers: Family::default(),
            durations: Family::new_with_constructor(histogram as fn() -> Histogram),
            outcomes: Family::default(),
            events: Family::default(),
            labels_dropped: Family::default(),
            duplicates: Family::default(),
            review_wait: Family::new_with_constructor(review_histogram as fn() -> Histogram),
            queue_depth: Gauge::default(),
            lag: Gauge::default(),
            purge_overdue: Gauge::default(),
            unrecalled: Family::default(),
            origins: Family::default(),
            stages: Family::new_with_constructor(histogram as fn() -> Histogram),
            similar: Family::default(),
            similar_duration: histogram(),
        };
        registry.register(
            "oml_recall_stage_duration_seconds",
            "time a recall spent in each stage, by pipeline and stage: scope, retrieve_<retriever>, fuse, rerank, suggest, hydrate, cut",
            q.stages.clone(),
        );
        registry.register(
            "oml_remember_similar",
            "writes the similar check ran for, by the best relation it named (none, same_text, near_copy) and on_similar (hold, refuse)",
            q.similar.clone(),
        );
        registry.register(
            "oml_remember_similar_duration_seconds",
            "time a write's similar check took",
            q.similar_duration.clone(),
        );
        registry.register(
            "oml_recall_answers",
            "recall answers by pipeline and shape: hits, empty, or below_floor when the relevance floor withheld a row",
            q.answers.clone(),
        );
        registry.register(
            "oml_recall_duration_seconds",
            "time the app spent answering a recall, by pipeline",
            q.durations.clone(),
        );
        registry.register(
            "oml_recall_outcomes",
            "labels of what a recall's reader did next, inferred or sent as feedback",
            q.outcomes.clone(),
        );
        registry.register(
            "oml_recall_events",
            "recall events by outcome: written, or dropped with the reason",
            q.events.clone(),
        );
        registry.register(
            "oml_recall_labels_dropped",
            "labels not stored, by reason",
            q.labels_dropped.clone(),
        );
        registry.register(
            "oml_remember_duplicates",
            "memories written whose text a served memory of the same workspace already holds (same_text) or not (none)",
            q.duplicates.clone(),
        );
        registry.register(
            "oml_review_wait_seconds",
            "time from a memory's submission to its verdict, by verdict; the count by verdict is the rejection rate",
            q.review_wait.clone(),
        );
        registry.register(
            "oml_telemetry_queue_depth",
            "recall telemetry items waiting for the writer",
            q.queue_depth.clone(),
        );
        registry.register(
            "oml_labeller_lag_seconds",
            "seconds since the labeller's last completed pass",
            q.lag.clone(),
        );
        registry.register(
            "oml_telemetry_purge_overdue",
            "organisations holding recall telemetry rows past the 30 days and a minute: the purge is behind",
            q.purge_overdue.clone(),
        );
        registry.register(
            "oml_recall_hits_by_origin",
            "recall hits served, by the origin kind of the version, none for one written before kinds (ADR-0063 d13)",
            q.origins.clone(),
        );
        registry.register(
            "oml_memories_unrecalled",
            "served memories no recall of the last 30 days returned, by how long ago they were promoted",
            q.unrecalled.clone(),
        );
        q
    }
}

impl Default for Metrics {
    fn default() -> Self {
        let mut registry = Registry::default();
        let http = Family::<HttpLabels, Histogram, fn() -> Histogram>::new_with_constructor(
            histogram as fn() -> Histogram,
        );
        let mcp = Family::<McpLabels, Histogram, fn() -> Histogram>::new_with_constructor(
            histogram as fn() -> Histogram,
        );
        let replays = Counter::default();
        let conflicts = Counter::default();
        let oauth_tokens = Family::<TokenLabels, Counter>::default();
        let recalls = Family::<RecallLabels, Counter>::default();
        let reranks = Family::<RerankLabels, Counter>::default();
        let bulk_items = Family::<BulkLabels, Counter>::default();
        let unreviewed_hits = Counter::default();
        let recall_sources = Family::<ModeLabels, Counter>::default();
        let federated_hits = Counter::default();
        let binding_fallbacks = Counter::default();
        let binding_refusals = Counter::default();
        let binding_reviewer_tips = Counter::default();
        let release_read_join = histogram();
        let handler_panics = Counter::default();
        let idempotency_unsettled = Counter::default();
        let recall_counts_lost = Counter::default();
        let mode_changes = Family::<ModeLabels, Counter>::default();
        let curation_acts = Family::<ActLabels, Counter>::default();
        let source_checks = Family::<BulkLabels, Counter>::default();
        let memories_withdrawn = Counter::default();
        let web_failures = Family::<WebFailureLabels, Counter>::default();
        let quota_refusals = Family::<QuotaLabels, Counter>::default();
        let sparse_encoded = Family::<SparseLabels, Counter>::default();
        let sparse_backlog = Gauge::default();
        let upload_refusals = Family::<CodeLabels, Counter>::default();
        let upload_sessions = Family::<StateLabels, Gauge>::default();
        let upload_unbound_bytes = Gauge::default();
        let upload_stored_bytes = Gauge::default();
        let upload_unswept = Gauge::default();
        let upload_staging_stale = Gauge::default();
        let upload_sweep_failures = Counter::default();
        let fix_sweep_failures = Counter::default();
        let upload_store_unavailable = Family::<ReasonLabels, Gauge>::default();
        let import_refusals = Family::<CodeLabels, Counter>::default();
        let export_refusals = Family::<CodeLabels, Counter>::default();
        let import_versions = Family::<OutcomeLabels, Counter>::default();
        let imports = Family::<StateLabels, Gauge>::default();
        let imports_allow_older = Gauge::default();
        let imports_stopped = Gauge::default();
        let imports_unprovenanced = Gauge::default();
        let imports_erasure_notices = Gauge::default();
        let exports = Counter::default();
        let admin_reads = Counter::default();
        let admin_fixes = Family::<FixLabels, Counter>::default();
        let release_withdrawals = Family::<WithdrawalLabels, Counter>::default();
        let key_bindings = Family::<BindingLabels, Gauge>::default();
        let admin_fixes_unconfirmed = Gauge::default();
        let admin_fix_oldest_unconfirmed = Gauge::default();
        registry.register(
            "oml_http_request_duration_seconds",
            "API-listener request duration by route template and status; probes answered 200 are not counted",
            http.clone(),
        );
        registry.register(
            "oml_mcp_call_duration_seconds",
            "/mcp call duration inside the facade by tool, mode and outcome",
            mcp.clone(),
        );
        // The client appends `_total` to a counter's name.
        registry.register(
            "oml_idempotency_replays",
            "responses carrying Idempotency-Replay: true",
            replays.clone(),
        );
        registry.register(
            "oml_idempotency_conflicts",
            "requests refused in the idempotency family",
            conflicts.clone(),
        );
        registry.register(
            "oml_idempotency_unsettled",
            "web console acts whose Idempotency-Key claim was left unsettled: an outcome not recorded after the act committed, or a refused act's claim not released",
            idempotency_unsettled.clone(),
        );
        registry.register(
            "oml_usage_recall_counts_lost",
            "recall counts the usage meter's queue dropped, the store refused, or a stop left unwritten: the month's recalls meter reads low by them",
            recall_counts_lost.clone(),
        );
        registry.register(
            "oml_oauth_token_requests",
            "POST /oauth/token by grant_type and RFC outcome",
            oauth_tokens.clone(),
        );
        // The pipeline label is from the build's closed set of pipeline
        // names (ADR-0049 d4).
        registry.register(
            "oml_recalls",
            "recalls by the search pipeline that ranked them, whether match all fell back, and whether postings or a scan answered",
            recalls.clone(),
        );
        // Both labels are closed sets: applied or skipped, and none, busy,
        // timeout or failed (ADR-0053 d9).
        registry.register(
            "oml_reranks",
            "reranking stages by outcome, and why a skipped one was skipped",
            reranks.clone(),
        );
        // The outcome is a closed set: approved, rejected or skipped
        // (ADR-0055 d13).
        registry.register(
            "oml_review_bulk_items",
            "items of bulk verdicts by outcome",
            bulk_items.clone(),
        );
        // No label: hits served labelled unreviewed inside an in-progress
        // scope, or a key's own held rows (ADR-0030 d5).
        registry.register(
            "oml_recall_unreviewed_hits",
            "recall hits served labelled unreviewed",
            unreviewed_hits.clone(),
        );
        // The mode is a closed set: wide or list; a scope recall does no
        // federation work and counts nothing (ADR-0072 d12).
        registry.register(
            "oml_recall_sources",
            "recalls that searched beyond their scope, by sources mode: wide or list",
            recall_sources.clone(),
        );
        registry.register(
            "oml_recall_federated_hits",
            "recall hits served from a federated source, outside the recall's scope",
            federated_hits.clone(),
        );
        registry.register(
            "oml_binding_fallback",
            "release-bound reads served the promoted tip, marked binding_fallback: tip (ADR-0085 d12, D2)",
            binding_fallbacks.clone(),
        );
        registry.register(
            "oml_binding_refused",
            "release-bound reads refused release.none_published (ADR-0085 D2)",
            binding_refusals.clone(),
        );
        registry.register(
            "oml_binding_reviewer_tip",
            "person's key reads served a workspace's tip because their person is an admin person or reviews it, marked binding_fallback: tip; no fallback (ADR-0085 R1)",
            binding_reviewer_tips.clone(),
        );
        registry.register(
            "oml_release_read_join_seconds",
            "the read of a release-bound request's members and their admin-fix overlay (ADR-0085 d12; B2 of 2026-11-30)",
            release_read_join.clone(),
        );
        // The mode is a closed set: in_progress or standard (ADR-0030 d5).
        registry.register(
            "oml_workspace_mode_changes",
            "workspace modes set by a person's key, by the mode set; standard on an in-progress root is its commit",
            mode_changes.clone(),
        );
        // The act is a closed set: reject, retire, flag or write (ADR-0030
        // d5, d9).
        registry.register(
            "oml_curation_acts",
            "acts committed by curator keys inside in-progress workspaces, by act",
            curation_acts.clone(),
        );
        // The outcome is a closed set: fresh, equivalent, moved, changed or
        // removed (ADR-0057 d17).
        registry.register(
            "oml_source_checks",
            "source checks recorded, by result",
            source_checks.clone(),
        );
        // A held version its author retracted (ADR-0083 d13).
        registry.register(
            "oml_memories_withdrawn",
            "held versions withdrawn by their author",
            memories_withdrawn.clone(),
        );
        // Both labels are closed sets: the provider, and the exchange's
        // failure reason (ADR-0045 d18), moved off /readyz (ADR-0054 d1).
        registry.register(
            "oml_web_exchanges_failed",
            "sign-in provider exchanges that failed, by provider and reason",
            web_failures.clone(),
        );
        // One label, the closed set of the four quotas (ADR-0068 d5).
        registry.register(
            "oml_quota_refused",
            "requests refused by a person's quota or a key's request rate, by quota",
            quota_refusals.clone(),
        );
        let quality = Quality::register(&mut registry);
        // The learned sparse encoder's outbox (ADR-0052 d15): versions
        // written or failed, a closed set, and the entries waiting, summed
        // over every tenant with no tenant label.
        registry.register(
            "oml_sparse_encoded",
            "versions the learned sparse encoder wrote postings for, failed to, or parked as dead letters",
            sparse_encoded.clone(),
        );
        registry.register(
            "oml_sparse_backlog",
            "versions waiting for the learned sparse encoder across the deployment",
            sparse_backlog.clone(),
        );
        // Upload sessions (ADR-0004 d3, as amended 2026-11-17): the
        // refusals by their closed code, and what the last sweep counted
        // over every tenant, with no tenant label.
        registry.register(
            "oml_upload_refusals",
            "upload requests refused, by upload.* code",
            upload_refusals.clone(),
        );
        registry.register(
            "oml_upload_sessions",
            "upload sessions at the last sweep, by state, across the deployment",
            upload_sessions.clone(),
        );
        registry.register(
            "oml_upload_unbound_bytes",
            "declared bytes of open and unbound upload sessions at the last sweep",
            upload_unbound_bytes.clone(),
        );
        registry.register(
            "oml_upload_stored_bytes",
            "bytes the object store held under uploads/ at the last sweep",
            upload_stored_bytes.clone(),
        );
        registry.register(
            "oml_upload_unswept",
            "upload sessions whose key is shredded and whose objects remain, at the last sweep",
            upload_unswept.clone(),
        );
        registry.register(
            "oml_upload_staging_stale",
            "bound upload sessions whose key is still set 24 hours after binding, at the last sweep",
            upload_staging_stale.clone(),
        );
        registry.register(
            "oml_upload_sweep_failures",
            "upload sweeps or object removals that failed since start; the next sweep retries",
            upload_sweep_failures.clone(),
        );
        registry.register(
            "oml_fix_sweep_failures",
            "accounts whose fix and binding gauges failed to read at a sweep since start; that sweep's gauges leave each one out",
            fix_sweep_failures.clone(),
        );
        registry.register(
            "oml_upload_store_unavailable",
            "1 while the object store at storage.url cannot be opened, by the closed kind of its failure",
            upload_store_unavailable.clone(),
        );
        // Workspace imports (ADR-0084 d15): refusals by their closed code,
        // versions by the plan's outcome, and the imports by state at the
        // last sweep, with no tenant label.
        registry.register(
            "oml_import_refusals",
            "imports refused, by bundle.*, import.* or other refusal code",
            import_refusals.clone(),
        );
        registry.register(
            "oml_import_versions",
            "claim keys imports planned, by outcome: new, changed, removed, unchanged, equivalent, conflict or refused",
            import_versions.clone(),
        );
        registry.register(
            "oml_imports",
            "imports at the last sweep, by state; running ones outlive no live request, so they stopped",
            imports.clone(),
        );
        registry.register(
            "oml_imports_allow_older",
            "imports that used allow_older, at the last sweep",
            imports_allow_older.clone(),
        );
        registry.register(
            "oml_imports_stopped",
            "imports running for more than an hour that this process did not run, at the last sweep",
            imports_stopped.clone(),
        );
        registry.register(
            "oml_imports_unprovenanced",
            "versions carrying an import's idempotency key and no import_provenance, at the last sweep",
            imports_unprovenanced.clone(),
        );
        registry.register(
            "oml_imports_erasure_notices",
            "open import erasure notices, each naming an imported version whose source was erased, at the last sweep (ADR-0084 d13)",
            imports_erasure_notices.clone(),
        );
        registry.register(
            "oml_export_refusals",
            "workspace exports refused, by code: export.busy, export.too_large or another the route answered (ADR-0084 I13)",
            export_refusals.clone(),
        );
        registry.register(
            "oml_exports",
            "workspace bundles served, each journalled as workspace.exported (ADR-0084 d15)",
            exports.clone(),
        );
        registry.register(
            "oml_admin_reads",
            "admin reads of claim text served, each journalled as memory.admin_read under an investigation (ADR-0089 d10, d15)",
            admin_reads.clone(),
        );
        // The act is a closed set: demote, edit, retire or erase (ADR-0089
        // d2, d6, d15).
        registry.register(
            "oml_release_withdrawals",
            "release withdrawals, by whether each loosens a guardrail (ADR-0085 d9, d12)",
            release_withdrawals.clone(),
        );
        // The binding is a closed set: tip, latest or pin (ADR-0085 d6).
        registry.register(
            "oml_key_bindings",
            "live reading keys by binding, tip, latest or pin, at the last sweep (ADR-0085 d12)",
            key_bindings.clone(),
        );
        registry.register(
            "oml_admin_fixes",
            "admin fixes committed, by act and whether each loosens a guardrail (ADR-0089 d6, d15)",
            admin_fixes.clone(),
        );
        registry.register(
            "oml_admin_fixes_unconfirmed",
            "admin fixes no person has confirmed or reverted yet, at the last sweep (ADR-0089 d15)",
            admin_fixes_unconfirmed.clone(),
        );
        registry.register(
            "oml_admin_fix_oldest_unconfirmed_seconds",
            "the age of the oldest unconfirmed admin fix, 0 with none, at the last sweep (ADR-0089 d15)",
            admin_fix_oldest_unconfirmed.clone(),
        );
        registry.register(
            "oml_handler_panics",
            "requests whose handler panicked and were answered system.internal by the panic guard; every one is a defect, named in the lead's log under event handler_panic",
            handler_panics.clone(),
        );
        // Every label is from the rule set's closed vocabulary: the finding
        // class, the rule id and veto or hold — never what a rule matched
        // (ADR-0065 d8, d11).
        let scan_findings = Family::<ScanLabels, Counter>::default();
        registry.register(
            "oml_scan_findings",
            "deterministic scan findings since start, by finding class, rule and action",
            scan_findings.clone(),
        );
        Self {
            registry,
            http,
            mcp,
            replays,
            conflicts,
            oauth_tokens,
            recalls,
            reranks,
            bulk_items,
            unreviewed_hits,
            recall_sources,
            federated_hits,
            binding_fallbacks,
            binding_refusals,
            binding_reviewer_tips,
            release_read_join,
            handler_panics,
            idempotency_unsettled,
            recall_counts_lost,
            mode_changes,
            curation_acts,
            source_checks,
            memories_withdrawn,
            web_failures,
            quota_refusals,
            quality,
            sparse_encoded,
            sparse_backlog,
            upload_refusals,
            import_refusals,
            export_refusals,
            import_versions,
            imports,
            imports_allow_older,
            imports_stopped,
            imports_unprovenanced,
            imports_erasure_notices,
            upload_sessions,
            upload_unbound_bytes,
            upload_stored_bytes,
            upload_unswept,
            upload_staging_stale,
            upload_sweep_failures,
            fix_sweep_failures,
            upload_store_unavailable,
            exports,
            admin_reads,
            admin_fixes,
            release_withdrawals,
            key_bindings,
            admin_fixes_unconfirmed,
            admin_fix_oldest_unconfirmed,
            scan_findings,
            scan_counts: std::sync::OnceLock::new(),
            scan_refresh: std::sync::Mutex::new(()),
        }
    }
}

/// `POST /oauth/token`'s `grant_type` as the label takes it.
#[must_use]
pub fn grant_type_label(sent: Option<&str>) -> &'static str {
    match sent {
        Some("authorization_code") => "authorization_code",
        Some("refresh_token") => "refresh_token",
        _ => "other",
    }
}

impl Metrics {
    /// One API-listener request, as the request line saw it.
    pub(crate) fn request(
        &self,
        route: &str,
        status: u16,
        duration: Duration,
        replay: bool,
        error_code: Option<&str>,
        grant_type: Option<&'static str>,
    ) {
        self.http
            .get_or_create(&HttpLabels {
                route: route.to_owned(),
                status: status.to_string(),
            })
            .observe(duration.as_secs_f64());
        if replay {
            self.replays.inc();
        }
        if error_code.is_some_and(|c| c.starts_with("idempotency.")) {
            self.conflicts.inc();
        }
        if let Some(code) = error_code.filter(|c| c.starts_with("upload.")) {
            self.upload_refusals
                .get_or_create(&CodeLabels {
                    code: code.to_owned(),
                })
                .inc();
        }
        if route == "/v2/imports"
            && let Some(code) = error_code
        {
            self.import_refusals
                .get_or_create(&CodeLabels {
                    code: code.to_owned(),
                })
                .inc();
        }
        if route == "/v2/workspaces/{workspace}/exports"
            && let Some(code) = error_code
        {
            self.export_refusals
                .get_or_create(&CodeLabels {
                    code: code.to_owned(),
                })
                .inc();
        }
        if route == "/v2/workspaces/{workspace}/exports" && status == 200 {
            self.exports.inc();
        }
        if matches!(
            route,
            "/v2/admin/memories/search" | "/v2/admin/memories/{artifact_id}"
        ) && status == 200
        {
            self.admin_reads.inc();
        }
        if route == "/oauth/token" {
            self.oauth_tokens
                .get_or_create(&TokenLabels {
                    grant_type: grant_type.unwrap_or("other").to_owned(),
                    outcome: error_code.unwrap_or("ok").to_owned(),
                })
                .inc();
        }
    }

    /// One finished import's planned keys, by outcome (ADR-0084 d15).
    pub(crate) fn import_versions(&self, counts: &std::collections::BTreeMap<String, u64>) {
        for outcome in oml_app::domain::import::OUTCOMES {
            if let Some(&n) = counts.get(outcome) {
                self.import_versions
                    .get_or_create(&OutcomeLabels {
                        outcome: outcome.to_owned(),
                    })
                    .inc_by(n);
            }
        }
    }

    /// The deployment's imports by state and how many used `allow_older`,
    /// at one sweep (ADR-0084 d15).
    pub fn import_sweep(
        &self,
        by_state: &std::collections::BTreeMap<String, u64>,
        allow_older: u64,
        stopped: u64,
        unprovenanced: u64,
        erasure_notices: u64,
    ) {
        for state in oml_app::domain::import::ImportState::ALL {
            self.imports
                .get_or_create(&StateLabels {
                    state: state.as_str().to_owned(),
                })
                .set(
                    i64::try_from(by_state.get(state.as_str()).copied().unwrap_or(0))
                        .unwrap_or(i64::MAX),
                );
        }
        self.imports_allow_older
            .set(i64::try_from(allow_older).unwrap_or(i64::MAX));
        self.imports_stopped
            .set(i64::try_from(stopped).unwrap_or(i64::MAX));
        self.imports_unprovenanced
            .set(i64::try_from(unprovenanced).unwrap_or(i64::MAX));
        self.imports_erasure_notices
            .set(i64::try_from(erasure_notices).unwrap_or(i64::MAX));
    }

    /// One item of a bulk verdict: `approved`, `rejected` or `skipped`
    /// (ADR-0055 d13).
    pub(crate) fn bulk_item(&self, outcome: &'static str) {
        self.bulk_items
            .get_or_create(&BulkLabels {
                outcome: outcome.to_owned(),
            })
            .inc();
    }

    /// `n` recall hits served labelled `unreviewed` (ADR-0030 d5).
    /// One handler panic the panic guard answered.
    pub(crate) fn handler_panicked(&self) {
        self.handler_panics.inc();
    }

    /// `n` recall counts the usage meter lost: dropped by its full queue,
    /// refused by the store, or left unwritten by a stop (ADR-0071 d8). The
    /// lead's teller calls it beside the `usage_recall_counts_lost` event.
    pub fn recall_counts_lost(&self, n: u64) {
        self.recall_counts_lost.inc_by(n);
    }

    /// One web console act whose claim on its `Idempotency-Key` was left
    /// unsettled (#233).
    pub(crate) fn idempotency_unsettled(&self) {
        self.idempotency_unsettled.inc();
    }

    pub(crate) fn unreviewed_hits(&self, n: u64) {
        self.unreviewed_hits.inc_by(n);
    }

    /// One recall of a federated tenant, by its sources mode (ADR-0072
    /// Consequences).
    pub(crate) fn recall_sources(&self, mode: &'static str) {
        self.recall_sources
            .get_or_create(&ModeLabels {
                mode: mode.to_owned(),
            })
            .inc();
    }

    pub(crate) fn federated_hits(&self, n: u64) {
        self.federated_hits.inc_by(n);
    }

    /// Release-bound reads (ADR-0085 d12, D2): fallbacks, refusals, R1(a)'s
    /// tip reads and the members' read.
    pub(crate) fn binding_reads(
        &self,
        fallbacks: u64,
        refusals: u64,
        reviewer_tips: u64,
        joins: &[f64],
    ) {
        if fallbacks > 0 {
            self.binding_fallbacks.inc_by(fallbacks);
        }
        if refusals > 0 {
            self.binding_refusals.inc_by(refusals);
        }
        if reviewer_tips > 0 {
            self.binding_reviewer_tips.inc_by(reviewer_tips);
        }
        for seconds in joins {
            self.release_read_join.observe(*seconds);
        }
    }

    /// One workspace mode set by a person's key (ADR-0030 d5).
    pub(crate) fn mode_set(&self, mode: &'static str) {
        self.mode_changes
            .get_or_create(&ModeLabels {
                mode: mode.to_owned(),
            })
            .inc();
    }

    /// One admin fix committed (ADR-0089 d6, d15).
    pub(crate) fn release_withdrawn(&self, loosens_guardrail: bool) {
        self.release_withdrawals
            .get_or_create(&WithdrawalLabels {
                loosens_guardrail: loosens_guardrail.to_string(),
            })
            .inc();
    }

    pub(crate) fn admin_fix(&self, act: &'static str, loosens_guardrail: bool) {
        self.admin_fixes
            .get_or_create(&FixLabels {
                act: act.to_owned(),
                loosens_guardrail: loosens_guardrail.to_string(),
            })
            .inc();
    }

    /// The deployment's unconfirmed admin fixes and the oldest one's age in
    /// seconds, at one sweep (ADR-0089 d15).
    pub fn fix_sweep(&self, unconfirmed: u64, oldest_seconds: u64) {
        self.admin_fixes_unconfirmed
            .set(i64::try_from(unconfirmed).unwrap_or(i64::MAX));
        self.admin_fix_oldest_unconfirmed
            .set(i64::try_from(oldest_seconds).unwrap_or(i64::MAX));
    }

    /// Tenants whose fix and binding gauges failed to read at one sweep
    /// (finding server-new-2): the lead logs each under `fix_sweep_failed`.
    pub fn fix_sweep_failed(&self, tenants: u64) {
        self.fix_sweep_failures.inc_by(tenants);
    }

    /// The deployment's live reading keys by binding, at one sweep
    /// (ADR-0085 d12).
    pub fn binding_sweep(&self, tip: u64, latest: u64, pin: u64) {
        for (binding, n) in [("tip", tip), ("latest", latest), ("pin", pin)] {
            self.key_bindings
                .get_or_create(&BindingLabels {
                    binding: binding.to_owned(),
                })
                .set(i64::try_from(n).unwrap_or(i64::MAX));
        }
    }

    /// One curator act (ADR-0030 d5, d9).
    pub(crate) fn curation(&self, act: &'static str) {
        self.curation_acts
            .get_or_create(&ActLabels {
                act: act.to_owned(),
            })
            .inc();
    }

    /// One recorded source check, by its result (ADR-0057 d17).
    pub(crate) fn source_check(&self, result: &'static str) {
        self.source_checks
            .get_or_create(&BulkLabels {
                outcome: result.to_owned(),
            })
            .inc();
    }

    /// One withdrawn held version (ADR-0083 d13).
    pub(crate) fn withdrawn(&self) {
        self.memories_withdrawn.inc();
    }

    /// One recall, by the pipeline that ranked it and how its lists were
    /// read (ADR-0049 d4; ADR-0052 d6).
    pub(crate) fn recall(&self, pipeline: &'static str, fallback: bool, access: &'static str) {
        self.recalls
            .get_or_create(&RecallLabels {
                pipeline: pipeline.to_owned(),
                fallback: fallback.to_string(),
                access: access.to_owned(),
            })
            .inc();
    }

    /// One recall's reranking stage: `applied`, or `skipped` with its
    /// reason (ADR-0053 d9).
    pub(crate) fn rerank(&self, outcome: &'static str, reason: Option<&'static str>) {
        self.reranks
            .get_or_create(&RerankLabels {
                outcome: outcome.to_owned(),
                reason: reason.unwrap_or("none").to_owned(),
            })
            .inc();
    }

    /// One request refused by `quota` (ADR-0068 d5).
    pub fn quota_refused(&self, quota: &'static str) {
        self.quota_refusals
            .get_or_create(&QuotaLabels {
                quota: quota.to_owned(),
            })
            .inc();
    }

    /// One sign-in exchange with `provider` failed for `reason` (ADR-0045
    /// d18).
    pub fn web_failed(&self, provider: &'static str, reason: &'static str) {
        self.web_failures
            .get_or_create(&WebFailureLabels {
                provider: provider.to_owned(),
                reason: reason.to_owned(),
            })
            .inc();
    }

    /// One recall answered `result` in `seconds` through `pipeline`
    /// (ADR-0054 d1).
    pub(crate) fn recall_answered(
        &self,
        pipeline: &'static str,
        result: &'static str,
        seconds: f64,
    ) {
        self.quality
            .answers
            .get_or_create(&AnswerLabels {
                pipeline: pipeline.to_owned(),
                result: result.to_owned(),
            })
            .inc();
        self.quality
            .durations
            .get_or_create(&PipelineLabels {
                pipeline: pipeline.to_owned(),
            })
            .observe(seconds);
    }

    /// One recall hit of `origin_kind`, one of eight closed values.
    pub(crate) fn recall_hit_origin(&self, origin_kind: &str) {
        self.quality
            .origins
            .get_or_create(&OriginLabels {
                origin_kind: origin_kind.to_owned(),
            })
            .inc();
    }

    /// One recall stage's seconds (ADR-0049 d14).
    pub(crate) fn recall_stage(&self, pipeline: &'static str, stage: &'static str, seconds: f64) {
        self.quality
            .stages
            .get_or_create(&StageLabels {
                pipeline: pipeline.to_owned(),
                stage: stage.to_owned(),
            })
            .observe(seconds);
    }

    /// One write's similar check (ADR-0050 d1; ADR-0054 d1).
    pub(crate) fn similar_checked(
        &self,
        relation: &'static str,
        on_similar: &'static str,
        seconds: f64,
    ) {
        self.quality
            .similar
            .get_or_create(&SimilarLabels {
                relation: relation.to_owned(),
                on_similar: on_similar.to_owned(),
            })
            .inc();
        self.quality.similar_duration.observe(seconds);
    }

    /// One verdict, `waited` seconds after its memory's submission.
    pub(crate) fn verdict(&self, verdict: &'static str, waited: f64) {
        self.quality
            .review_wait
            .get_or_create(&VerdictLabels {
                verdict: verdict.to_owned(),
            })
            .observe(waited);
    }

    /// One encoder pass's versions: `written`, `failed`, and of those
    /// `parked` at the attempts' ceiling (ADR-0052 d15).
    pub fn sparse_pass(&self, written: u64, failed: u64, parked: u64) {
        for (outcome, n) in [("written", written), ("failed", failed), ("parked", parked)] {
            if n > 0 {
                self.sparse_encoded
                    .get_or_create(&SparseLabels {
                        outcome: outcome.to_owned(),
                    })
                    .inc_by(n);
            }
        }
    }

    /// What the last upload sweep counted over every tenant, and the
    /// removals or tenants it failed (ADR-0004 d3, as amended 2026-11-17).
    /// Every state is set, a state with no session to zero.
    pub fn upload_sweep(&self, totals: &UploadTotals, failures: u64) {
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        for state in oml_app::domain::upload::UploadState::ALL {
            self.upload_sessions
                .get_or_create(&StateLabels {
                    state: state.as_str().to_owned(),
                })
                .set(gauge(
                    totals.by_state.get(state.as_str()).copied().unwrap_or(0),
                ));
        }
        self.upload_unbound_bytes.set(gauge(totals.unbound_bytes));
        self.upload_stored_bytes.set(gauge(totals.stored_bytes));
        self.upload_unswept.set(gauge(totals.unswept));
        self.upload_staging_stale.set(gauge(totals.staging_stale));
        self.upload_sweep_failures.inc_by(failures);
    }

    /// Whether the object store at `storage.url` can be opened: `None`
    /// while it can, else the closed kind of its failure, served at 1
    /// (ADR-0004 d3, note of 2026-11-18).
    pub fn upload_store(&self, unavailable: Option<&str>) {
        self.upload_store_unavailable.clear();
        if let Some(reason) = unavailable {
            self.upload_store_unavailable
                .get_or_create(&ReasonLabels {
                    reason: reason.to_owned(),
                })
                .set(1);
        }
    }

    /// The entries waiting for the encoder (ADR-0052 d15).
    pub fn sparse_backlog(&self, waiting: u64) {
        self.sparse_backlog
            .set(i64::try_from(waiting).unwrap_or(i64::MAX));
    }

    /// One `/mcp` call, by the closed values of its `mcp_call` line.
    pub(crate) fn mcp_call(&self, tool: &str, mode: &str, outcome: &str, seconds: f64) {
        self.mcp
            .get_or_create(&McpLabels {
                tool: tool.to_owned(),
                mode: mode.to_owned(),
                outcome: outcome.to_owned(),
            })
            .observe(seconds);
    }

    /// Read the scan findings from `counts` at every scrape (ADR-0065 d11).
    /// The first source set stays.
    pub fn with_scan_counts(&self, counts: ScanCounts) {
        let _ = self.scan_counts.set(counts);
    }

    /// Bring the findings counters up to the rule set's counts. One refresh
    /// at a time, so two scrapes never add one delta twice.
    fn refresh_scan(&self) {
        let Some(counts) = self.scan_counts.get() else {
            return;
        };
        let Ok(_one) = self.scan_refresh.lock() else {
            return;
        };
        for (class, rule, action, n) in counts() {
            let counter = self.scan_findings.get_or_create(&ScanLabels {
                class: class.to_owned(),
                rule: rule.to_owned(),
                action: action.to_owned(),
            });
            let seen = counter.get();
            if n > seen {
                counter.inc_by(n - seen);
            }
        }
    }

    /// The exposition: OpenMetrics text, which Prometheus scrapes.
    #[must_use]
    pub fn encode(&self) -> String {
        self.refresh_scan();
        let mut out = String::new();
        // Writing into a String cannot fail.
        let _ = prometheus_client::encoding::text::encode(&mut out, &self.registry);
        out
    }
}

/// The recall telemetry writer's counts and gauges (ADR-0054 d1).
impl TelemetryMeter for Metrics {
    fn events(&self, outcome: &'static str, n: u64) {
        self.quality
            .events
            .get_or_create(&OutcomeLabels {
                outcome: outcome.to_owned(),
            })
            .inc_by(n);
    }

    fn labels(&self, label: &'static str, n: u64) {
        self.quality
            .outcomes
            .get_or_create(&LabelLabels {
                label: label.to_owned(),
            })
            .inc_by(n);
    }

    fn labels_dropped(&self, reason: &'static str, n: u64) {
        self.quality
            .labels_dropped
            .get_or_create(&ReasonLabels {
                reason: reason.to_owned(),
            })
            .inc_by(n);
    }

    fn remembered(&self, relation: &'static str) {
        self.quality
            .duplicates
            .get_or_create(&RelationLabels {
                relation: relation.to_owned(),
            })
            .inc();
    }

    fn queue_depth(&self, depth: i64) {
        self.quality.queue_depth.set(depth);
    }

    fn health(&self, purge_overdue: i64) {
        self.quality.purge_overdue.set(purge_overdue);
    }

    fn lag(&self, seconds: f64) {
        self.quality.lag.set(seconds);
    }

    fn unrecalled(&self, by_age: [i64; 4]) {
        for (age, n) in ["7d", "30d", "90d", "older"].into_iter().zip(by_age) {
            self.quality
                .unrecalled
                .get_or_create(&AgeLabels {
                    promoted_for: age.to_owned(),
                })
                .set(n);
        }
    }
}

/// The metrics listener's router: `GET /metrics`, and `404` on every other
/// path. No credential, no request line and no histogram entry: its
/// protection is the address it binds (ADR-0042 d11).
pub fn router(metrics: Arc<Metrics>) -> Router {
    Router::new()
        .route("/metrics", get(scrape))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .with_state(metrics)
}

async fn scrape(State(metrics): State<Arc<Metrics>>) -> Response {
    let mut response = metrics.encode().into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/openmetrics-text; version=1.0.0; charset=utf-8"),
    );
    response
}
